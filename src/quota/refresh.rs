use crate::config::cli_at_least;
use crate::quota::cache::{
    lock_owned_by, record_failure, record_success, release_lock, renew_lock, save_json_atomic,
    should_refresh, try_acquire_lock,
};
use crate::quota::{CachedQuotaBucket, QuotaCache, format_unix_rfc3339, now_ms, parse_rfc3339_ms, valid_amount, valid_fraction};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SCRATCH_PREFIX: &str = "agy-hud-rs-usage-";
const STALE_SCRATCH_SECS: u64 = 60 * 60;
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const VERSION_TIMEOUT_MS: u64 = 2_000;
const USAGE_TIMEOUT_MS: u64 = 45_000;

/// Spawns a detached background refresh process if pacing and lock permit.
pub fn maybe_spawn_background_refresh(cache_path: &Path, is_active: bool) {
    let now = now_ms();
    if !should_refresh(cache_path, is_active, now) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut cmd = Command::new(exe);
    cmd.args(["quota", "refresh", "--background"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("AGY_HUD_RS_NESTED", "1")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let _ = cmd.spawn();
}

pub fn refresh_quota(cache_path: &Path) -> Result<QuotaCache, String> {
    let now = now_ms();
    let owner = format!("{}-{now}", std::process::id());
    if !try_acquire_lock(cache_path, &owner, now) {
        return Err("quota refresh already in progress".to_string());
    }
    let outcome = (|| -> Result<QuotaCache, String> {
        renew_lock(cache_path, &owner, now_ms());
        let quota = query_usage()?;
        if !lock_owned_by(cache_path, &owner) {
            return Err("quota refresh lock superseded".to_string());
        }
        let cache = QuotaCache {
            timestamp: Some(format_unix_rfc3339(now_ms())),
            source: Some("usage".to_string()),
            quota,
        };
        save_json_atomic(cache_path, &cache).map_err(|e| format!("failed to write cache: {e}"))?;
        record_success(cache_path, now_ms());
        Ok(cache)
    })();

    if outcome.is_err() && lock_owned_by(cache_path, &owner) {
        record_failure(cache_path, now_ms());
    }
    release_lock(cache_path, &owner);
    outcome
}

pub fn query_usage() -> Result<BTreeMap<String, CachedQuotaBucket>, String> {
    let probe = run_agy(&["--version"], VERSION_TIMEOUT_MS, 1024);
    let modern = match probe {
        Ok(out) => cli_at_least(Some(out.trim()), 1, 5, 22),
        Err(_) => false,
    };
    let args: &[&str] = if modern {
        &["usage", "--json"]
    } else {
        &["-p", "/usage", "--output-format", "json", "--print-timeout", "30s"]
    };
    let stdout = run_agy(args, USAGE_TIMEOUT_MS, MAX_OUTPUT_BYTES)?;
    parse_usage_output(&stdout).ok_or_else(|| "agy /usage failed: unreadable output.".to_string())
}

pub fn parse_usage_output(stdout: &str) -> Option<BTreeMap<String, CachedQuotaBucket>> {
    let parsed: Value = serde_json::from_str(stdout).ok()?;
    let groups = parsed
        .get("command")?
        .get("data")?
        .get("groups")?
        .as_array()?;
    let mut quota = BTreeMap::new();
    for group in groups {
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            let Some(id) = bucket.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !is_valid_bucket_id(id) {
                continue;
            }
            if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                quota.insert(
                    id.to_string(),
                    CachedQuotaBucket {
                        disabled: Some(true),
                        ..Default::default()
                    },
                );
                continue;
            }
            let reset_time = match bucket.get("reset_time") {
                None => None,
                Some(Value::String(s)) if parse_rfc3339_ms(s).is_some() => Some(s.clone()),
                _ => continue,
            };
            if let Some(frac) = valid_fraction(bucket.get("remaining_fraction").and_then(Value::as_f64)) {
                quota.insert(
                    id.to_string(),
                    CachedQuotaBucket {
                        remaining_fraction: Some(frac),
                        remaining_amount: None,
                        reset_time,
                        disabled: None,
                    },
                );
            } else if let Some(amt) = valid_amount(bucket.get("remaining_amount").and_then(Value::as_f64)) {
                quota.insert(
                    id.to_string(),
                    CachedQuotaBucket {
                        remaining_fraction: None,
                        remaining_amount: Some(amt),
                        reset_time,
                        disabled: None,
                    },
                );
            }
        }
    }
    if quota.is_empty() { None } else { Some(quota) }
}

fn is_valid_bucket_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 40 {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn run_agy(args: &[&str], timeout_ms: u64, max_bytes: usize) -> Result<String, String> {
    let tmp = std::env::temp_dir();
    sweep_stale_scratch(&tmp);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let scratch = tmp.join(format!("{SCRATCH_PREFIX}{}-{nanos}", std::process::id()));
    fs::create_dir_all(&scratch).map_err(|_| "agy /usage failed: could not start agy.".to_string())?;

    let mut cmd = Command::new("agy");
    cmd.args(args)
        .current_dir(&scratch)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .env("AGY_HUD_RS_NESTED", "1")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
    unsafe {
        cmd.pre_exec(|| {
            libc::setpgid(0, 0);
            Ok(())
        });
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(_) => {
            let _ = fs::remove_dir_all(&scratch);
            return Err("agy /usage failed: could not start agy.".to_string());
        }
    };

    let pid = child.id() as i32;
    let mut stdout = child.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let take = n.min(max_bytes.saturating_sub(buf.len()));
                    buf.extend_from_slice(&chunk[..take]);
                    if buf.len() >= max_bytes {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        buf
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => {
                if Instant::now() >= deadline {
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                    let _ = child.wait();
                    break Err("agy /usage failed: timed out.".to_string());
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(_) => break Err("agy /usage failed: wait error.".to_string()),
        }
    };

    let bytes = reader.join().unwrap_or_default();
    let _ = fs::remove_dir_all(&scratch);

    let st = status?;
    if !st.success() {
        return Err(format!(
            "agy /usage failed: exit {}.",
            st.code().map(|c| c.to_string()).unwrap_or_else(|| "signal".to_string())
        ));
    }
    String::from_utf8(bytes).map_err(|_| "agy /usage failed: invalid utf-8 output.".to_string())
}

fn sweep_stale_scratch(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(s) = name.to_str() else { continue };
        if !s.starts_with(SCRATCH_PREFIX) {
            continue;
        }
        let path: PathBuf = entry.path();
        if let Ok(meta) = fs::symlink_metadata(&path)
            && meta.is_dir()
            && let Ok(mtime) = meta.modified()
            && now.duration_since(mtime).map(|d| d.as_secs()).unwrap_or(0) >= STALE_SCRATCH_SECS
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_usage_output() {
        let sample = r#"{
            "command": {
                "data": {
                    "groups": [
                        {
                            "buckets": [
                                {"id": "gemini-5h", "remaining_fraction": 0.75, "reset_time": "2026-12-22T12:00:00Z"},
                                {"id": "disabled-bucket", "disabled": true},
                                {"id": "bad id!", "remaining_fraction": 0.5}
                            ]
                        }
                    ]
                }
            }
        }"#;
        let q = parse_usage_output(sample).expect("should parse");
        assert_eq!(q.len(), 2);
        assert_eq!(q["gemini-5h"].remaining_fraction, Some(0.75));
        assert_eq!(q["disabled-bucket"].disabled, Some(true));
    }
}
