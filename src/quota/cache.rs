use crate::config::homedir;
use crate::quota::{QuotaCache, now_ms};
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub const LOCK_STALE_MS: i64 = 2 * 60 * 1000;
pub const ACTIVE_INTERVAL_MS: i64 = 60 * 1000;
pub const IDLE_INTERVAL_MS: i64 = 5 * 60 * 1000;
pub const MIN_BACKOFF_MS: i64 = 60 * 1000;
pub const MAX_BACKOFF_MS: i64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LockRecord {
    pub owner: String,
    pub pid: u32,
    pub created_ms: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RefreshState {
    pub last_attempt_ms: i64,
    pub last_success_ms: i64,
    pub failures: u32,
    pub next_retry_ms: i64,
}

pub fn quota_cache_path() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("AGY_HUD_RS_QUOTA_CACHE")
        && !explicit.is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    if let Some(xdg) = env::var_os("XDG_CACHE_HOME")
        && !xdg.is_empty()
    {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("agy-hud-rs").join("quota_cache.json"));
        }
    }
    homedir().map(|h| h.join(".cache").join("agy-hud-rs").join("quota_cache.json"))
}

pub fn sidecar_path(cache_path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", cache_path.display()))
}

pub fn load_cache(path: &Path) -> Option<QuotaCache> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

pub fn save_json_atomic<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let data = serde_json::to_vec_pretty(value)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = PathBuf::from(format!(
        "{}.{}.{}.tmp",
        path.display(),
        std::process::id(),
        now_ms()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let res = file.write_all(&data).and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub fn load_state(cache_path: &Path) -> RefreshState {
    let p = sidecar_path(cache_path, ".state.json");
    fs::read_to_string(p)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_state(cache_path: &Path, state: &RefreshState) {
    let p = sidecar_path(cache_path, ".state.json");
    let _ = save_json_atomic(&p, state);
}

pub fn should_refresh(cache_path: &Path, is_active: bool, now: i64) -> bool {
    let state = load_state(cache_path);
    if state.next_retry_ms > now {
        return false;
    }
    let interval = if is_active {
        ACTIVE_INTERVAL_MS
    } else {
        IDLE_INTERVAL_MS
    };
    if now - state.last_attempt_ms < interval {
        return false;
    }
    !is_lock_held(cache_path, now)
}

pub fn record_failure(cache_path: &Path, now: i64) {
    let mut state = load_state(cache_path);
    state.last_attempt_ms = now;
    state.failures = state.failures.saturating_add(1);
    let shift = state.failures.saturating_sub(1).min(4);
    let backoff = (MIN_BACKOFF_MS * (1i64 << shift)).min(MAX_BACKOFF_MS);
    state.next_retry_ms = now + backoff;
    save_state(cache_path, &state);
}

pub fn record_success(cache_path: &Path, now: i64) {
    let state = RefreshState {
        last_attempt_ms: now,
        last_success_ms: now,
        failures: 0,
        next_retry_ms: 0,
    };
    save_state(cache_path, &state);
}

pub fn is_lock_held(cache_path: &Path, now: i64) -> bool {
    let lock_path = sidecar_path(cache_path, ".lock.json");
    let Ok(raw) = fs::read_to_string(lock_path) else {
        return false;
    };
    let Ok(rec) = serde_json::from_str::<LockRecord>(&raw) else {
        return false;
    };
    now - rec.created_ms < LOCK_STALE_MS
}

pub fn try_acquire_lock(cache_path: &Path, owner: &str, now: i64) -> bool {
    let lock_path = sidecar_path(cache_path, ".lock.json");
    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(raw) = fs::read_to_string(&lock_path)
        && let Ok(existing) = serde_json::from_str::<LockRecord>(&raw)
        && now - existing.created_ms < LOCK_STALE_MS
    {
        return false;
    }
    let rec = LockRecord {
        owner: owner.to_string(),
        pid: std::process::id(),
        created_ms: now,
    };
    save_json_atomic(&lock_path, &rec).is_ok()
        && lock_owned_by(cache_path, owner)
}

pub fn lock_owned_by(cache_path: &Path, owner: &str) -> bool {
    let lock_path = sidecar_path(cache_path, ".lock.json");
    fs::read_to_string(lock_path)
        .ok()
        .and_then(|raw| serde_json::from_str::<LockRecord>(&raw).ok())
        .map(|rec| rec.owner == owner)
        .unwrap_or(false)
}

pub fn renew_lock(cache_path: &Path, owner: &str, now: i64) -> bool {
    if !lock_owned_by(cache_path, owner) {
        return false;
    }
    let lock_path = sidecar_path(cache_path, ".lock.json");
    let rec = LockRecord {
        owner: owner.to_string(),
        pid: std::process::id(),
        created_ms: now,
    };
    save_json_atomic(&lock_path, &rec).is_ok()
}

pub fn release_lock(cache_path: &Path, owner: &str) {
    if lock_owned_by(cache_path, owner) {
        let _ = fs::remove_file(sidecar_path(cache_path, ".lock.json"));
    }
}
