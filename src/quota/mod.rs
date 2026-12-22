pub mod cache;
pub mod refresh;

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

pub const GO_ZERO_TIME_MS: i64 = -62_135_596_800_000;
pub const WINDOW_RESET_DRIFT_MS: i64 = 60 * 1000;
const FRESH_CACHE_MS: i64 = 5 * 60 * 1000;
const ARGON_WEEKLY_KEY: &str = "gemini-argon-wtu-weekly";
const GEMINI_PLAN_KEYS: &[&str] = &["gemini-5h", "gemini-weekly", ARGON_WEEKLY_KEY];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CachedQuotaBucket {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_amount: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct OfficialQuotaBucket {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_amount: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_time: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_in_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct QuotaCache {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default)]
    pub quota: BTreeMap<String, CachedQuotaBucket>,
}

#[derive(Debug, Clone)]
pub struct QuotaWindowDisplay {
    pub label: String,
    pub reset: String,
    pub usage_pct: Option<i32>,
    pub remaining_amount: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct QuotaDisplay {
    pub selected: Option<QuotaWindowDisplay>,
    pub windows: Vec<QuotaWindowDisplay>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn valid_fraction(f: Option<f64>) -> Option<f64> {
    f.filter(|v| v.is_finite() && *v >= 0.0 && *v <= 1.0)
}

pub fn valid_amount(a: Option<f64>) -> Option<f64> {
    a.filter(|v| v.is_finite() && *v >= 0.0)
}

pub fn is_unset_reset_time(reset_ms: i64) -> bool {
    reset_ms == 0 || reset_ms == GO_ZERO_TIME_MS
}

pub fn usage_percent_from_fraction(remaining: f64) -> i32 {
    let clamped = remaining.clamp(0.0, 1.0);
    ((1.0 - clamped) * 100.0 + 0.5).trunc() as i32
}

pub fn format_quota_amount(amount: f64) -> String {
    if amount > 0.0 && amount < 0.01 {
        return "<0.01".to_string();
    }
    let units = [(1.0, "", 1e6), (1e6, "M", 1000.0), (1e9, "B", 1000.0), (1e12, "T", 1000.0)];
    for (size, suffix, limit) in units {
        let rounded = ((amount / size) * 100.0).round() / 100.0;
        if rounded < limit {
            let s = format_trimmed_2(rounded);
            return format!("{s}{suffix}");
        }
    }
    ">999T".to_string()
}

fn format_trimmed_2(val: f64) -> String {
    let s = format!("{val:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".to_string()
    } else {
        s.to_string()
    }
}

pub fn format_reset_duration(seconds: f64) -> String {
    let mut total_minutes = (seconds / 60.0).trunc().max(0.0) as i64;
    let days = total_minutes / (24 * 60);
    total_minutes -= days * 24 * 60;
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

/// Parses an RFC3339 timestamp string into Unix epoch milliseconds.
pub fn parse_rfc3339_ms(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.len() < 20 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b't' && bytes[10] != b' ') {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let hour: i64 = s[11..13].parse().ok()?;
    let minute: i64 = s[14..16].parse().ok()?;
    let second: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }

    let mut idx = 19;
    let mut millis: i64 = 0;
    if idx < bytes.len() && bytes[idx] == b'.' {
        idx += 1;
        let frac_start = idx;
        while idx < bytes.len() && bytes[idx].is_ascii_digit() {
            idx += 1;
        }
        let frac = &s[frac_start..idx];
        let mut mul = 100i64;
        for b in frac.bytes().take(3) {
            millis += (b - b'0') as i64 * mul;
            mul /= 10;
        }
    }

    let tz_rest = &s[idx..];
    let offset_sec: i64 = if tz_rest == "Z" || tz_rest == "z" {
        0
    } else if tz_rest.len() == 6 && (tz_rest.starts_with('+') || tz_rest.starts_with('-')) {
        let sign = if tz_rest.starts_with('+') { 1i64 } else { -1i64 };
        if tz_rest.as_bytes()[3] != b':' {
            return None;
        }
        let oh: i64 = tz_rest[1..3].parse().ok()?;
        let om: i64 = tz_rest[4..6].parse().ok()?;
        sign * (oh * 3600 + om * 60)
    } else {
        return None;
    };

    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second - offset_sec;
    Some(secs * 1000 + millis)
}

/// Howard Hinnant's civil-from-days inverse algorithm.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let m = m as i64;
    let d = d as i64;
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn format_unix_rfc3339(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m as u32, d as u32)
}

fn format_reset_clock(reset: Option<&str>) -> String {
    let Some(s) = reset else { return String::new() };
    let Some(ms) = parse_rfc3339_ms(s) else {
        return String::new();
    };
    if ms <= 0 {
        return String::new();
    }
    let secs = ms.div_euclid(1000) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let res = unsafe { libc::localtime_r(&secs, &mut tm) };
    if res.is_null() {
        return String::new();
    }
    format!("{:02}:{:02}", tm.tm_hour, tm.tm_min)
}

fn format_official_reset(bucket: &OfficialQuotaBucket) -> String {
    if let Some(secs) = bucket.reset_in_seconds
        && secs.is_finite()
        && secs > 0.0
    {
        return format_reset_duration(secs);
    }
    format_reset_clock(bucket.reset_time.as_deref())
}

pub fn cache_is_fresh(cache: Option<&QuotaCache>, now: i64) -> bool {
    let Some(ts) = cache.and_then(|c| c.timestamp.as_deref()) else {
        return false;
    };
    let Some(cache_ms) = parse_rfc3339_ms(ts) else {
        return false;
    };
    let age = now - cache_ms;
    (0..=FRESH_CACHE_MS).contains(&age)
}

fn live_cached_buckets(
    cache: Option<&QuotaCache>,
    now: i64,
) -> Option<BTreeMap<String, OfficialQuotaBucket>> {
    let cache = cache?;
    let mut live = BTreeMap::new();
    let fresh = cache_is_fresh(Some(cache), now);
    for (key, bucket) in &cache.quota {
        if bucket.disabled == Some(true) {
            if fresh {
                live.insert(
                    key.clone(),
                    OfficialQuotaBucket {
                        disabled: Some(true),
                        ..Default::default()
                    },
                );
            }
            continue;
        }
        let frac = valid_fraction(bucket.remaining_fraction);
        let amt = valid_amount(bucket.remaining_amount);
        if frac.is_none() && amt.is_none() {
            continue;
        }
        let Some(reset_ms) = bucket.reset_time.as_deref().and_then(parse_rfc3339_ms) else {
            continue;
        };
        if is_unset_reset_time(reset_ms) {
            if frac == Some(1.0) || (frac.is_none() && fresh) {
                live.insert(
                    key.clone(),
                    OfficialQuotaBucket {
                        remaining_fraction: frac,
                        remaining_amount: if frac.is_none() { amt } else { None },
                        reset_time: bucket.reset_time.clone(),
                        ..Default::default()
                    },
                );
            }
            continue;
        }
        if reset_ms <= now {
            continue;
        }
        live.insert(
            key.clone(),
            OfficialQuotaBucket {
                remaining_fraction: frac,
                remaining_amount: if frac.is_none() { amt } else { None },
                reset_time: bucket.reset_time.clone(),
                reset_in_seconds: Some(((reset_ms - now) / 1000) as f64),
                disabled: None,
            },
        );
    }
    if live.is_empty() { None } else { Some(live) }
}

fn absolute_reading(bucket: Option<&OfficialQuotaBucket>) -> Option<f64> {
    let b = bucket?;
    if valid_fraction(b.remaining_fraction).is_some() {
        return None;
    }
    valid_amount(b.remaining_amount)
}

pub fn merge_quota_buckets(
    official: &BTreeMap<String, OfficialQuotaBucket>,
    cached: &BTreeMap<String, OfficialQuotaBucket>,
    now: i64,
    cache_timestamp: Option<&str>,
) -> BTreeMap<String, OfficialQuotaBucket> {
    let mut merged = official.clone();
    for (key, from_cache) in cached {
        let from_payload = official.get(key);
        if let Some(p) = from_payload
            && (p.disabled == Some(true) || from_cache.disabled == Some(true))
        {
            continue;
        }
        let payload_amt = absolute_reading(from_payload);
        let cache_amt = absolute_reading(Some(from_cache));
        let payload_frac = from_payload.and_then(|p| valid_fraction(p.remaining_fraction));
        if from_payload.is_none() || (payload_frac.is_none() && payload_amt.is_none()) {
            merged.insert(key.clone(), from_cache.clone());
            continue;
        }
        let p = from_payload.unwrap();
        let percentages = payload_amt.is_none() && cache_amt.is_none();
        let payload_rem = payload_amt.or(payload_frac).unwrap_or(1.0);
        let cache_rem = cache_amt
            .or_else(|| valid_fraction(from_cache.remaining_fraction))
            .unwrap_or(1.0);
        let payload_reset = p.reset_time.as_deref().and_then(parse_rfc3339_ms);
        let cache_reset = from_cache.reset_time.as_deref().and_then(parse_rfc3339_ms);
        let payload_unset = payload_reset.map(is_unset_reset_time).unwrap_or(false);
        let payload_has_live_sec = p.reset_in_seconds.is_some_and(|s| s.is_finite() && s > 0.0);
        let payload_has_reset = payload_reset.is_some_and(|r| r > 0);
        let cache_has_reset = cache_reset.is_some_and(|r| r > 0);

        if percentages && payload_rem < 1.0 && payload_unset && !payload_has_live_sec {
            if cache_has_reset {
                merged.insert(key.clone(), from_cache.clone());
            }
            continue;
        }

        if let Some(pr) = payload_reset
            && pr > 0
            && pr <= now
        {
            if cache_has_reset {
                merged.insert(key.clone(), from_cache.clone());
            } else if let Some(ts_ms) = cache_timestamp.and_then(parse_rfc3339_ms)
                && ts_ms >= pr
                && ts_ms <= now
            {
                merged.insert(key.clone(), from_cache.clone());
            }
            continue;
        }

        if payload_amt.is_some() != cache_amt.is_some() {
            continue;
        }
        if !percentages && !cache_has_reset && (payload_has_reset || payload_has_live_sec) {
            continue;
        }
        let compare_resets = !percentages || (payload_rem < 1.0 && cache_rem < 1.0);
        if compare_resets
            && let (Some(pr), Some(cr)) = (payload_reset, cache_reset)
            && pr > 0
            && cr > 0
            && (pr - cr).abs() > WINDOW_RESET_DRIFT_MS
        {
            continue;
        }
        if cache_rem <= payload_rem {
            merged.insert(key.clone(), from_cache.clone());
        }
    }
    merged
}

fn official_quota_keys(
    model_display: &str,
    plan: &BTreeMap<String, OfficialQuotaBucket>,
) -> Vec<(&'static str, &'static str)> {
    let lower = model_display.to_ascii_lowercase();
    if lower.contains("claude") || lower.contains("gpt") || lower.contains("oss") {
        return vec![("3p-5h", "5h"), ("3p-weekly", "W")];
    }
    if lower.contains("argon")
        && !lower.contains("orchestrator")
        && plan.contains_key(ARGON_WEEKLY_KEY)
    {
        return vec![(ARGON_WEEKLY_KEY, "W")];
    }
    vec![("gemini-5h", "5h"), ("gemini-weekly", "W")]
}

pub fn quota_info(
    cache: Option<&QuotaCache>,
    model_display: &str,
    official: Option<&BTreeMap<String, OfficialQuotaBucket>>,
    now: i64,
) -> QuotaDisplay {
    if let Some(cached_buckets) = live_cached_buckets(cache, now) {
        let empty = BTreeMap::new();
        let off = official.unwrap_or(&empty);
        let merged = merge_quota_buckets(
            off,
            &cached_buckets,
            now,
            cache.and_then(|c| c.timestamp.as_deref()),
        );
        let has_gemini_plan = GEMINI_PLAN_KEYS.iter().any(|k| off.contains_key(*k));
        let plan = if has_gemini_plan { off } else { &merged };
        if let Some(info) = official_quota_info(&merged, model_display, now, plan) {
            return info;
        }
    }
    if let Some(off) = official
        && let Some(info) = official_quota_info(off, model_display, now, off)
    {
        return info;
    }
    QuotaDisplay::default()
}

fn official_quota_info(
    buckets_map: &BTreeMap<String, OfficialQuotaBucket>,
    model_display: &str,
    now: i64,
    plan: &BTreeMap<String, OfficialQuotaBucket>,
) -> Option<QuotaDisplay> {
    let keys = official_quota_keys(model_display, plan);
    let mut windows = Vec::new();
    let mut saw_known = false;

    for (key, label) in keys {
        let Some(bucket) = buckets_map.get(key) else {
            continue;
        };
        saw_known = true;
        if bucket.disabled == Some(true) {
            continue;
        }
        if let Some(deadline) = bucket.reset_time.as_deref().and_then(parse_rfc3339_ms)
            && deadline > 0
            && deadline <= now
        {
            continue;
        }
        if let Some(frac) = valid_fraction(bucket.remaining_fraction) {
            let pct = usage_percent_from_fraction(frac);
            let reset = if pct > 0 {
                format_official_reset(bucket)
            } else {
                String::new()
            };
            windows.push(QuotaWindowDisplay {
                label: label.to_string(),
                reset,
                usage_pct: Some(pct),
                remaining_amount: None,
            });
        } else if let Some(amt) = valid_amount(bucket.remaining_amount) {
            windows.push(QuotaWindowDisplay {
                label: label.to_string(),
                reset: format_official_reset(bucket),
                usage_pct: None,
                remaining_amount: Some(amt),
            });
        }
    }

    if windows.is_empty() {
        return if saw_known {
            Some(QuotaDisplay::default())
        } else {
            None
        };
    }

    let used_score = |w: &QuotaWindowDisplay| {
        if w.remaining_amount == Some(0.0) {
            100
        } else {
            w.usage_pct.unwrap_or(-1)
        }
    };
    let mut selected = windows[0].clone();
    for w in &windows[1..] {
        if used_score(w) > used_score(&selected) {
            selected = w.clone();
        }
    }
    Some(QuotaDisplay {
        selected: Some(selected),
        windows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_rfc3339_roundtrip_and_sentinels() {
        assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_ms("0001-01-01T00:00:00Z"), Some(GO_ZERO_TIME_MS));
        assert!(is_unset_reset_time(0));
        assert!(is_unset_reset_time(GO_ZERO_TIME_MS));
        let ms = parse_rfc3339_ms("2026-12-22T08:00:00Z").unwrap();
        assert_eq!(format_unix_rfc3339(ms), "2026-12-22T08:00:00Z");
    }

    #[test]
    fn test_format_quota_amount() {
        assert_eq!(format_quota_amount(0.0), "0");
        assert_eq!(format_quota_amount(0.004), "<0.01");
        assert_eq!(format_quota_amount(12.5), "12.5");
        assert_eq!(format_quota_amount(999_999.999), "1M");
        assert_eq!(format_quota_amount(2_500_000_000.0), "2.5B");
    }

    #[test]
    fn test_merge_lower_remaining_same_window_and_drift_rule() {
        let now = parse_rfc3339_ms("2026-12-22T08:00:00Z").unwrap();
        let mut official = BTreeMap::new();
        official.insert(
            "gemini-5h".to_string(),
            OfficialQuotaBucket {
                remaining_fraction: Some(0.8),
                reset_time: Some("2026-12-22T10:00:00Z".to_string()),
                ..Default::default()
            },
        );
        let mut cached = BTreeMap::new();
        cached.insert(
            "gemini-5h".to_string(),
            OfficialQuotaBucket {
                remaining_fraction: Some(0.5),
                reset_time: Some("2026-12-22T10:00:30Z".to_string()),
                ..Default::default()
            },
        );
        let merged = merge_quota_buckets(&official, &cached, now, None);
        assert_eq!(merged["gemini-5h"].remaining_fraction, Some(0.5));

        // > 60s drift: payload wins.
        cached.get_mut("gemini-5h").unwrap().reset_time = Some("2026-12-22T10:05:00Z".to_string());
        let merged2 = merge_quota_buckets(&official, &cached, now, None);
        assert_eq!(merged2["gemini-5h"].remaining_fraction, Some(0.8));
    }
}
