use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TitleSource {
    #[default]
    Title,
    Auto,
    FirstPrompt,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TitlePriority {
    #[default]
    Low,
    High,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub show_model: bool,
    pub show_progress_bar: bool,
    pub multiline: bool,
    pub color: bool,
    pub show_git_branch: bool,
    pub show_cwd: bool,
    pub show_agent_state: bool,
    pub show_cost: bool,
    pub show_title: bool,
    pub title_source: TitleSource,
    pub title_max_columns: usize,
    pub title_priority: TitlePriority,
    pub show_mode: bool,
    pub show_icons: bool,
    pub show_tokens: bool,
    pub show_token_speed: bool,
    pub context_value: String,
    pub usage_value: String,
    pub show_quota_labels: bool,
    pub debug: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            show_model: true,
            show_progress_bar: true,
            multiline: true,
            color: true,
            show_git_branch: true,
            show_cwd: true,
            show_agent_state: true,
            show_cost: true,
            show_title: false,
            title_source: TitleSource::Title,
            title_max_columns: 24,
            title_priority: TitlePriority::Low,
            show_mode: true,
            show_icons: true,
            show_tokens: false,
            show_token_speed: false,
            context_value: "percent".to_string(),
            usage_value: "remaining".to_string(),
            show_quota_labels: false,
            debug: false,
        }
    }
}

pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{FEFF}').unwrap_or(text)
}

/// Parses JSON or JSONC (line `//` and block `/* */` comments outside strings,
/// plus trailing commas before `}` or `]`).
pub fn parse_jsonc(text: &str) -> Result<Value, serde_json::Error> {
    let raw = strip_bom(text);
    if let Ok(val) = serde_json::from_str::<Value>(raw) {
        return Ok(val);
    }
    let no_comments = blank_comments(raw);
    let cleaned = drop_trailing_commas(&no_comments);
    serde_json::from_str::<Value>(&cleaned)
}

fn blank_comments(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let end = string_end(bytes, i);
                if let Ok(s) = std::str::from_utf8(&bytes[i..end]) {
                    out.push_str(s);
                }
                i = end;
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                let mut closed = false;
                while i + 1 < bytes.len() {
                    if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        i += 2;
                        closed = true;
                        break;
                    }
                    i += 1;
                }
                if !closed {
                    // Leave invalid comment marker so serde_json reports an error.
                    out.push_str("/*");
                    break;
                }
                out.push(' ');
            }
            _ => {
                let ch_start = i;
                i += 1;
                while i < bytes.len() && (bytes[i] & 0xC0) == 0x80 {
                    i += 1;
                }
                if let Ok(s) = std::str::from_utf8(&bytes[ch_start..i]) {
                    out.push_str(s);
                }
            }
        }
    }
    out
}

fn drop_trailing_commas(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut last_non_ws: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            let end = string_end(bytes, i);
            if let Ok(s) = std::str::from_utf8(&bytes[i..end]) {
                out.push_str(s);
            }
            last_non_ws = Some(b'"');
            i = end;
            continue;
        }
        if b == b','
            && let Some(prev) = last_non_ws
            && !matches!(prev, b'{' | b'[' | b',')
        {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && matches!(bytes[j], b'}' | b']') {
                i = j;
                continue;
            }
        }
        let ch_start = i;
        i += 1;
        while i < bytes.len() && (bytes[i] & 0xC0) == 0x80 {
            i += 1;
        }
        if let Ok(s) = std::str::from_utf8(&bytes[ch_start..i]) {
            out.push_str(s);
        }
        if !b.is_ascii_whitespace() {
            last_non_ws = Some(b);
        }
    }
    out
}

fn string_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = (i + 2).min(bytes.len());
        } else if bytes[i] == b'"' {
            return i + 1;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

pub fn parse_config(raw: &str) -> Config {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(strip_bom(raw)) else {
        return Config::default();
    };
    let mut cfg = Config::default();

    if let Some(v) = map.get("show_model").and_then(Value::as_bool) {
        cfg.show_model = v;
    }
    if let Some(v) = map.get("show_progress_bar").and_then(Value::as_bool) {
        cfg.show_progress_bar = v;
    }
    if let Some(v) = map.get("multiline").and_then(Value::as_bool) {
        cfg.multiline = v;
    }
    if let Some(v) = map.get("color").and_then(Value::as_bool) {
        cfg.color = v;
    }
    if let Some(v) = map.get("show_git_branch").and_then(Value::as_bool) {
        cfg.show_git_branch = v;
    }
    if let Some(v) = map.get("show_cwd").and_then(Value::as_bool) {
        cfg.show_cwd = v;
    }
    if let Some(v) = map.get("show_agent_state").and_then(Value::as_bool) {
        cfg.show_agent_state = v;
    }
    if let Some(v) = map.get("show_cost").and_then(Value::as_bool) {
        cfg.show_cost = v;
    }
    if let Some(v) = map.get("show_title").and_then(Value::as_bool) {
        cfg.show_title = v;
    }
    if let Some(s) = map.get("title_source").and_then(Value::as_str) {
        match s {
            "title" => cfg.title_source = TitleSource::Title,
            "auto" => cfg.title_source = TitleSource::Auto,
            "first_prompt" => cfg.title_source = TitleSource::FirstPrompt,
            "both" => cfg.title_source = TitleSource::Both,
            _ => {}
        }
    }
    if let Some(n) = map.get("title_max_columns").and_then(Value::as_f64)
        && n.is_finite()
        && n >= 8.0
    {
        cfg.title_max_columns = (n.trunc() as usize).min(200);
    }
    if let Some(s) = map.get("title_priority").and_then(Value::as_str) {
        match s {
            "low" => cfg.title_priority = TitlePriority::Low,
            "high" => cfg.title_priority = TitlePriority::High,
            _ => {}
        }
    }
    if let Some(v) = map.get("show_mode").and_then(Value::as_bool) {
        cfg.show_mode = v;
    }
    if let Some(v) = map.get("show_icons").and_then(Value::as_bool) {
        cfg.show_icons = v;
    }
    if let Some(v) = map.get("show_tokens").and_then(Value::as_bool) {
        cfg.show_tokens = v;
    }
    if let Some(v) = map.get("show_token_speed").and_then(Value::as_bool) {
        cfg.show_token_speed = v;
    }
    if let Some(s) = map.get("context_value").and_then(Value::as_str)
        && !s.is_empty()
    {
        cfg.context_value = s.to_string();
    }
    if let Some(s) = map.get("usage_value").and_then(Value::as_str)
        && !s.is_empty()
    {
        cfg.usage_value = s.to_string();
    }
    if let Some(v) = map.get("show_quota_labels").and_then(Value::as_bool) {
        cfg.show_quota_labels = v;
    }
    if let Some(v) = map.get("debug").and_then(Value::as_bool) {
        cfg.debug = v;
    }

    cfg
}

pub fn load_from_paths(paths: &[PathBuf]) -> Config {
    for path in paths {
        if let Ok(raw) = fs::read_to_string(path) {
            return parse_config(&raw);
        }
    }
    Config::default()
}

pub fn homedir() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub fn plugin_config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        paths.push(dir.join("config.json"));
        if let Some(parent) = dir.parent() {
            paths.push(parent.join("config.json"));
        }
    }
    paths
}

pub fn user_config_path() -> Option<PathBuf> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("agy-hud-rs").join("config.json"));
        }
    }
    homedir().map(|h| h.join(".config").join("agy-hud-rs").join("config.json"))
}

pub fn config_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(explicit) = env::var_os("AGY_HUD_RS_CONFIG")
        && !explicit.is_empty()
    {
        paths.push(PathBuf::from(explicit));
    }
    paths.extend(plugin_config_paths());
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            paths.push(p.join("agy-hud-rs").join("config.json"));
        }
    }
    if let Some(home) = homedir() {
        paths.push(home.join(".config").join("agy-hud-rs").join("config.json"));
    }
    paths
}

pub fn load_config() -> Config {
    load_from_paths(&config_paths())
}

pub fn is_nested() -> bool {
    env::var("AGY_HUD_RS_NESTED").as_deref() == Ok("1")
}

/// Checks whether a version string like `1.5.22` or `v1.6.0` is >= `major.minor.patch`.
/// Unknown and prerelease formats return `false`.
pub fn cli_at_least(version: Option<&str>, major: u32, minor: u32, patch: u32) -> bool {
    let Some(raw) = version else { return false };
    let v = raw.strip_prefix('v').unwrap_or(raw);
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    let mut nums = [0u32; 3];
    for (idx, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 5 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(n) = part.parse::<u32>() else {
            return false;
        };
        nums[idx] = n;
    }
    (nums[0], nums[1], nums[2]) >= (major, minor, patch)
}

pub fn path_is_regular_file(path: &Path) -> bool {
    fs::metadata(path).map(|m| m.is_file()).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_config_merges_over_defaults() {
        let raw = r#"{"show_icons": false, "title_max_columns": 500, "title_source": "auto", "title_priority": "high", "show_tokens": true}"#;
        let cfg = parse_config(raw);
        assert!(!cfg.show_icons);
        assert_eq!(cfg.title_max_columns, 200);
        assert_eq!(cfg.title_source, TitleSource::Auto);
        assert_eq!(cfg.title_priority, TitlePriority::High);
        assert!(cfg.show_tokens);
        assert!(cfg.show_model);
    }

    #[test]
    fn test_parse_config_with_bom_and_invalid_fields() {
        let raw = "\u{FEFF}{\"title_max_columns\": 2, \"context_value\": \"\", \"multiline\": false}";
        let cfg = parse_config(raw);
        assert_eq!(cfg.title_max_columns, 24);
        assert_eq!(cfg.context_value, "percent");
        assert!(!cfg.multiline);
    }

    #[test]
    fn test_parse_jsonc_comments_and_trailing_commas() {
        let raw = r#"{
            // line comment
            "url": "https://example.com//not-comment", /* block */
            "arr": [1, 2, ],
            "obj": { "a": true, },
        }"#;
        let val = parse_jsonc(raw).expect("should parse jsonc");
        assert_eq!(val["url"], "https://example.com//not-comment");
        assert_eq!(val["arr"][1], 2);
        assert_eq!(val["obj"]["a"], true);
    }

    #[test]
    fn test_cli_at_least() {
        assert!(cli_at_least(Some("1.5.22"), 1, 5, 22));
        assert!(cli_at_least(Some("v1.6.2"), 1, 5, 22));
        assert!(cli_at_least(Some("2.0.0"), 1, 9, 9));
        assert!(!cli_at_least(Some("1.5.21"), 1, 5, 22));
        assert!(!cli_at_least(Some("1.5.22-rc1"), 1, 5, 22));
        assert!(!cli_at_least(None, 1, 5, 22));
    }
}
