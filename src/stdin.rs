use std::time::{Duration, Instant};

/// Incrementally scans incoming bytes for a single complete top-level JSON object
/// so `statusline` can exit immediately without waiting for EOF.
#[derive(Debug, Default)]
pub struct JsonObjectScanner {
    buf: Vec<u8>,
    started: bool,
    depth: usize,
    in_string: bool,
    escape: bool,
    done: bool,
    failed: bool,
}

impl JsonObjectScanner {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a chunk of bytes. Returns `true` when reading should stop
    /// (either a complete top-level object was found or the stream is invalid).
    pub fn push(&mut self, chunk: &[u8]) -> bool {
        if self.done || self.failed {
            return true;
        }
        for &b in chunk {
            if !self.started {
                if b.is_ascii_whitespace() {
                    continue;
                }
                if b == b'{' {
                    self.started = true;
                    self.depth = 1;
                    self.buf.push(b);
                } else {
                    self.failed = true;
                    return true;
                }
                continue;
            }

            self.buf.push(b);
            if self.in_string {
                if self.escape {
                    self.escape = false;
                } else if b == b'\\' {
                    self.escape = true;
                } else if b == b'"' {
                    self.in_string = false;
                }
            } else {
                match b {
                    b'"' => self.in_string = true,
                    b'{' => self.depth += 1,
                    b'}' => {
                        self.depth -= 1;
                        if self.depth == 0 {
                            self.done = true;
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    }

    pub fn into_json(self) -> Option<String> {
        if self.done {
            String::from_utf8(self.buf).ok()
        } else {
            None
        }
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn is_failed(&self) -> bool {
        self.failed
    }
}

const MAX_STDIN_BYTES: usize = 2 * 1024 * 1024;

/// Reads a single JSON object from stdin (fd 0) without waiting for EOF,
/// aborting after `timeout_ms`.
pub fn read_stdin_json(timeout_ms: u64) -> Option<String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut scanner = JsonObjectScanner::new();
    let mut chunk = [0u8; 8192];
    let mut total_bytes = 0usize;

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining_ms = deadline.duration_since(now).as_millis().min(i32::MAX as u128) as i32;

        let mut pfd = libc::pollfd {
            fd: libc::STDIN_FILENO,
            events: libc::POLLIN,
            revents: 0,
        };

        let poll_rc = unsafe { libc::poll(&mut pfd, 1, remaining_ms) };
        if poll_rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if poll_rc == 0 {
            break;
        }

        if (pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) == 0 {
            continue;
        }

        let n = unsafe {
            libc::read(
                libc::STDIN_FILENO,
                chunk.as_mut_ptr().cast::<libc::c_void>(),
                chunk.len(),
            )
        };
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if n == 0 {
            break;
        }

        let n = n as usize;
        total_bytes += n;
        if total_bytes > MAX_STDIN_BYTES {
            return None;
        }
        if scanner.push(&chunk[..n]) {
            break;
        }
    }

    scanner.into_json()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_scanner_chunked_without_eof() {
        let mut s = JsonObjectScanner::new();
        assert!(!s.push(b"  \n{\"model\": {\"id\": "));
        assert!(!s.push(b"\"gemini-4\"}, \"msg\": \"}\\\"{\"" ));
        assert!(s.push(b"} trailing bytes ignored"));
        assert_eq!(
            s.into_json().as_deref(),
            Some("{\"model\": {\"id\": \"gemini-4\"}, \"msg\": \"}\\\"{\"}")
        );
    }

    #[test]
    fn test_scanner_rejects_non_object() {
        let mut s = JsonObjectScanner::new();
        assert!(s.push(b"[1,2,3]"));
        assert!(s.is_failed());
        assert!(s.into_json().is_none());
    }

    #[test]
    fn test_scanner_incomplete_returns_none() {
        let mut s = JsonObjectScanner::new();
        assert!(!s.push(b"{\"a\": {\"b\": 1}"));
        assert!(!s.is_done());
        assert!(s.into_json().is_none());
    }
}
