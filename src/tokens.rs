use crate::title::is_safe_conversation_id;
use rusqlite::{Connection, OpenFlags};
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

const FIRST_CHUNK_SECONDS: f64 = 1.0;
const MIN_TIMED_SECONDS: f64 = 0.5;
const MAX_SAFE_INT: u64 = (1u64 << 53) - 1;

#[derive(Debug, Clone, Default)]
pub struct TokenMetrics {
    pub input_tokens: u64,
    pub cache_hit_ratio: Option<f64>,
    pub output_tokens: u64,
    pub tokens_per_second: Option<f64>,
    pub ttft_seconds: Option<f64>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DecodedGenMetadata {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub ttft_seconds: Option<f64>,
    pub gen_duration_seconds: Option<f64>,
    pub model: Option<String>,
}

pub fn resolve_conversation_db_path(
    id: &str,
    home: Option<&Path>,
    conversations_dir: Option<&Path>,
) -> Option<PathBuf> {
    if !is_safe_conversation_id(id) {
        return None;
    }
    let dir = match conversations_dir {
        Some(d) => d.to_path_buf(),
        None => home?
            .join(".gemini")
            .join("antigravity-cli")
            .join("conversations"),
    };
    Some(dir.join(format!("{id}.db")))
}

pub fn collect_token_metrics(
    conversation_id: Option<&str>,
    include_counts: bool,
    include_speed: bool,
    home: Option<&Path>,
    conversations_dir: Option<&Path>,
) -> Option<TokenMetrics> {
    if !include_counts && !include_speed {
        return None;
    }
    let id = conversation_id?;
    let db_path = resolve_conversation_db_path(id, home, conversations_dir)?;
    if !db_path.is_file() {
        return None;
    }

    let rows = read_rows(&db_path)?;
    let mut prompt: u64 = 0;
    let mut reply: u64 = 0;
    let mut cache_read: u64 = 0;
    let mut generated: u64 = 0;
    let mut last: Option<DecodedGenMetadata> = None;
    let mut decoded = false;
    let mut model: Option<String> = None;
    let mut speeds: HashMap<String, f64> = HashMap::new();

    for data in rows {
        let Some(d) = decode_gen_metadata(&data) else {
            continue;
        };
        let size = d.input_tokens.checked_add(d.cache_read_tokens)?;
        if size > MAX_SAFE_INT {
            return None;
        }
        if size > 0 {
            if size < prompt / 2 {
                generated = 0;
            }
            generated = generated.checked_add(d.output_tokens)?;
            prompt = size;
            reply = d.output_tokens;
            cache_read = d.cache_read_tokens;
            model = if d.output_tokens > 0 {
                d.model.clone()
            } else {
                None
            };
            decoded = true;
            if d.output_tokens > 0 {
                if let (Some(spd), Some(m)) = (decode_speed(&d), d.model.as_ref()) {
                    speeds.insert(m.clone(), spd);
                }
                last = Some(d);
            }
        }
    }

    let total = prompt.checked_add(reply)?;
    if !decoded || total > MAX_SAFE_INT || generated > MAX_SAFE_INT {
        return None;
    }
    let output_tokens = generated.min(total);
    let input_tokens = total - output_tokens;

    let mut ttft_seconds = None;
    let mut tokens_per_second = None;
    if include_speed && let Some(ref l) = last {
        if let Some(ttft) = l.ttft_seconds
            && ttft > 0.0
            && ttft <= 600.0
        {
            ttft_seconds = Some(ttft);
        }
        tokens_per_second = decode_speed(l)
            .or_else(|| l.model.as_ref().and_then(|m| speeds.get(m).copied()));
    }

    let has_counts = include_counts && total > 0;
    if !has_counts && ttft_seconds.is_none() && tokens_per_second.is_none() {
        return None;
    }

    Some(TokenMetrics {
        input_tokens: if include_counts { input_tokens } else { 0 },
        cache_hit_ratio: if has_counts {
            Some(cache_read as f64 / prompt as f64)
        } else {
            None
        },
        output_tokens: if include_counts { output_tokens } else { 0 },
        tokens_per_second,
        ttft_seconds,
        model,
    })
}

fn decode_speed(d: &DecodedGenMetadata) -> Option<f64> {
    let gen_dur = d.gen_duration_seconds?;
    if gen_dur < MIN_TIMED_SECONDS {
        return None;
    }
    let tps = d.output_tokens as f64 / (gen_dur + FIRST_CHUNK_SECONDS);
    if tps > 0.0 && tps <= 5000.0 {
        Some(tps)
    } else {
        None
    }
}

fn file_stamp(path: &Path) -> Option<(u64, i64, i64, u64)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some((meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ino()))
}

fn immutable_file_uri(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut encoded = String::with_capacity(raw.len() + 24);
    encoded.push_str("file://");
    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(b as char);
            }
            _ => encoded.push_str(&format!("%{b:02X}")),
        }
    }
    encoded.push_str("?immutable=1");
    encoded
}

fn read_rows(db_path: &Path) -> Option<Vec<Vec<u8>>> {
    let before = file_stamp(db_path)?;
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let shm_path = PathBuf::from(format!("{}-shm", db_path.display()));
    let wal_exists = wal_path.is_file();
    let shm_exists = shm_path.is_file();
    if wal_exists != shm_exists {
        return None;
    }

    let conn = if wal_exists {
        Connection::open_with_flags(
            db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?
    } else {
        let uri = immutable_file_uri(db_path);
        Connection::open_with_flags(
            uri,
            OpenFlags::SQLITE_OPEN_READ_ONLY
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?
    };

    let mut stmt = conn
        .prepare("SELECT data FROM gen_metadata ORDER BY idx")
        .ok()?;
    let rows_iter = stmt
        .query_map([], |row| row.get::<_, Vec<u8>>(0))
        .ok()?;
    let mut rows = Vec::new();
    for item in rows_iter {
        rows.push(item.ok()?);
    }
    drop(stmt);
    drop(conn);

    if wal_exists || file_stamp(db_path) == Some(before) {
        Some(rows)
    } else {
        None
    }
}

/// Protobuf wire decoder for `gen_metadata` blobs:
/// `f1 -> f4 (f2=input, f3=output, f5=cache_read), f11 (Duration TTFT), f12 (Duration gen), f21 (model)`.
pub fn decode_gen_metadata(bytes: &[u8]) -> Option<DecodedGenMetadata> {
    if bytes.is_empty() {
        return None;
    }
    let mut inner: Option<&[u8]> = None;
    if !scan_proto(bytes, |f, w, _v, s| {
        if f == 1 && w == 2 {
            inner = s;
        }
    }) {
        return None;
    }
    let inner = inner?;

    let mut usage: Option<&[u8]> = None;
    let mut ttft: Option<&[u8]> = None;
    let mut gen_bytes: Option<&[u8]> = None;
    let mut model_bytes: Option<&[u8]> = None;
    if !scan_proto(inner, |f, w, _v, s| {
        if w != 2 {
            return;
        }
        match f {
            4 => usage = s,
            11 => ttft = s,
            12 => gen_bytes = s,
            21 => model_bytes = s,
            _ => {}
        }
    }) {
        return None;
    }
    let usage = usage?;

    let mut input_tokens = 0u64;
    let mut output_tokens = 0u64;
    let mut cache_read_tokens = 0u64;
    let mut valid = true;
    if !scan_proto(usage, |f, w, v, _s| {
        if !matches!(f, 2 | 3 | 5) {
            return;
        }
        match (w, v) {
            (0, Some(val)) if val <= MAX_SAFE_INT => match f {
                2 => input_tokens = val,
                3 => output_tokens = val,
                _ => cache_read_tokens = val,
            },
            _ => valid = false,
        }
    }) || !valid
    {
        return None;
    }

    let model = model_bytes.and_then(|b| {
        let s = std::str::from_utf8(b).ok()?;
        if !s.is_empty() && s.len() <= 64 && s.bytes().all(|c| (0x20..=0x7e).contains(&c)) {
            Some(s.to_string())
        } else {
            None
        }
    });

    Some(DecodedGenMetadata {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        ttft_seconds: ttft.and_then(decode_duration),
        gen_duration_seconds: gen_bytes.and_then(decode_duration),
        model,
    })
}

fn decode_duration(bytes: &[u8]) -> Option<f64> {
    let mut seconds = 0u64;
    let mut nanos = 0u64;
    let mut valid = true;
    let ok = scan_proto(bytes, |f, w, v, _s| {
        if !matches!(f, 1 | 2) {
            return;
        }
        match (w, v) {
            (0, Some(val)) if val <= MAX_SAFE_INT => {
                if f == 1 {
                    seconds = val;
                } else {
                    nanos = val;
                }
            }
            _ => valid = false,
        }
    });
    if ok && valid && nanos < 1_000_000_000 {
        Some(seconds as f64 + (nanos as f64) / 1e9)
    } else {
        None
    }
}

fn scan_proto<'a>(
    bytes: &'a [u8],
    mut on_field: impl FnMut(u64, u64, Option<u64>, Option<&'a [u8]>),
) -> bool {
    let mut off = 0usize;
    while off < bytes.len() {
        let Some((key, next)) = read_varint(bytes, off) else {
            return false;
        };
        off = next;
        let field = key >> 3;
        let wire = key & 7;
        if field == 0 || field > MAX_SAFE_INT {
            return false;
        }
        match wire {
            0 => {
                let Some((val, next)) = read_varint(bytes, off) else {
                    return false;
                };
                off = next;
                on_field(field, 0, Some(val), None);
            }
            1 => {
                if off + 8 > bytes.len() {
                    return false;
                }
                off += 8;
            }
            5 => {
                if off + 4 > bytes.len() {
                    return false;
                }
                off += 4;
            }
            2 => {
                let Some((len, next)) = read_varint(bytes, off) else {
                    return false;
                };
                if len > MAX_SAFE_INT {
                    return false;
                }
                let size = len as usize;
                if next.checked_add(size).is_none_or(|end| end > bytes.len()) {
                    return false;
                }
                on_field(field, 2, None, Some(&bytes[next..next + size]));
                off = next + size;
            }
            _ => return false,
        }
    }
    true
}

fn read_varint(bytes: &[u8], mut off: usize) -> Option<(u64, usize)> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while off < bytes.len() {
        let b = bytes[off];
        off += 1;
        if shift == 63 && b > 1 {
            return None;
        }
        val |= ((b & 0x7f) as u64) << shift;
        if (b & 0x80) == 0 {
            return Some((val, off));
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn push_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn push_field_varint(out: &mut Vec<u8>, field: u64, val: u64) {
        push_varint(out, (field << 3) | 0);
        push_varint(out, val);
    }

    fn push_field_bytes(out: &mut Vec<u8>, field: u64, data: &[u8]) {
        push_varint(out, (field << 3) | 2);
        push_varint(out, data.len() as u64);
        out.extend_from_slice(data);
    }

    fn make_blob(input: u64, output: u64, cache: u64, ttft_s: u64, gen_s: u64, model: &str) -> Vec<u8> {
        let mut usage = Vec::new();
        push_field_varint(&mut usage, 2, input);
        push_field_varint(&mut usage, 3, output);
        push_field_varint(&mut usage, 5, cache);

        let mut ttft = Vec::new();
        push_field_varint(&mut ttft, 1, ttft_s);
        let mut gen_buf = Vec::new();
        push_field_varint(&mut gen_buf, 1, gen_s);

        let mut inner = Vec::new();
        push_field_bytes(&mut inner, 4, &usage);
        push_field_bytes(&mut inner, 11, &ttft);
        push_field_bytes(&mut inner, 12, &gen_buf);
        push_field_bytes(&mut inner, 21, model.as_bytes());

        let mut outer = Vec::new();
        push_field_bytes(&mut outer, 1, &inner);
        outer
    }

    #[test]
    fn test_decode_gen_metadata_and_sqlite_immutable() {
        let blob = make_blob(1000, 200, 9000, 3, 4, "4 Neon High");
        let d = decode_gen_metadata(&blob).expect("should decode");
        assert_eq!(d.input_tokens, 1000);
        assert_eq!(d.output_tokens, 200);
        assert_eq!(d.cache_read_tokens, 9000);
        assert_eq!(d.ttft_seconds, Some(3.0));
        assert_eq!(d.gen_duration_seconds, Some(4.0));
        assert_eq!(d.model.as_deref(), Some("4 Neon High"));

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("agy-hud-rs-sql-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("conv-test.db");
        let conn = Connection::open(&db_path).unwrap();
        conn.execute(
            "CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB)",
            [],
        )
        .unwrap();
        conn.execute("INSERT INTO gen_metadata (idx, data) VALUES (0, ?1)", [&blob])
            .unwrap();
        drop(conn);

        let metrics = collect_token_metrics(Some("conv-test"), true, true, None, Some(&dir))
            .expect("should collect metrics");
        assert_eq!(metrics.output_tokens, 200);
        assert_eq!(metrics.input_tokens, 10000);
        assert_eq!(metrics.ttft_seconds, Some(3.0));
        assert!((metrics.tokens_per_second.unwrap() - 40.0).abs() < 0.01);
        assert!(!dir.join("conv-test.db-wal").exists());
        assert!(!dir.join("conv-test.db-shm").exists());
        let _ = fs::remove_dir_all(dir);
    }
}
