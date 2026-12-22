use crate::config::{TitleSource, homedir, strip_bom};
use crate::render::ansi::visible_len;
use serde_json::Value;
use std::env;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const TITLE_EXT: &str = ".txt";
const MAX_TRANSCRIPT_BYTES: usize = 16 * 1024;

pub fn is_safe_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub fn is_valid_title_conversation_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 128 {
        return false;
    }
    if !(bytes[0].is_ascii_digit() || bytes[0].is_ascii_lowercase()) {
        return false;
    }
    bytes
        .iter()
        .all(|&b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'_' || b == b'-')
}

fn is_format_char(c: char) -> bool {
    let cp = c as u32;
    matches!(
        cp,
        0x00AD
            | 0x061C
            | 0x200B
            | 0x200E
            | 0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
    )
}

/// Reduces free-form summary text to a single plain terminal line.
pub fn sanitize_title_text(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let cp = ch as u32;
        if ch.is_control() {
            cleaned.push(' ');
        } else if matches!(cp, 0x200C | 0x200D | 0xE0020..=0xE007F) {
            cleaned.push(ch);
        } else if is_format_char(ch) {
            continue;
        } else {
            cleaned.push(ch);
        }
    }
    let normalized = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if visible_len(&normalized) > 0 {
        normalized
    } else {
        String::new()
    }
}

pub fn extract_user_request(content: &str) -> String {
    let body = if let Some(start) = content.find("<USER_REQUEST>") {
        let after = &content[start + "<USER_REQUEST>".len()..];
        if let Some(end) = after.find("</USER_REQUEST>") {
            after[..end].to_string()
        } else {
            after.to_string()
        }
    } else {
        let s = strip_tag_block(content, "<ADDITIONAL_METADATA>", "</ADDITIONAL_METADATA>");
        strip_tag_block(&s, "<USER_SETTINGS_CHANGE>", "</USER_SETTINGS_CHANGE>")
    };
    let no_proto = strip_http_prefix(&body);
    sanitize_title_text(&no_proto)
}

fn strip_tag_block(input: &str, open: &str, close: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find(open) {
        out.push_str(&rest[..start]);
        let after_open = &rest[start + open.len()..];
        if let Some(end) = after_open.find(close) {
            out.push(' ');
            rest = &after_open[end + close.len()..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn strip_http_prefix(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        let rem = &lower[i..];
        let skip = if rem.starts_with("https://www.") {
            "https://www.".len()
        } else if rem.starts_with("http://www.") {
            "http://www.".len()
        } else if rem.starts_with("https://") {
            "https://".len()
        } else if rem.starts_with("http://") {
            "http://".len()
        } else {
            0
        };
        if skip > 0 {
            i += skip;
        } else if let Some(ch) = input[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

pub fn resolve_transcript_path(
    conversation_id: &str,
    home: Option<&Path>,
    brain_dir: Option<&Path>,
) -> Option<PathBuf> {
    if !is_safe_conversation_id(conversation_id) {
        return None;
    }
    let base = match brain_dir {
        Some(dir) => dir.to_path_buf(),
        None => home?
            .join(".gemini")
            .join("antigravity-cli")
            .join("brain"),
    };
    Some(
        base.join(conversation_id)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl"),
    )
}

/// Reads at most the first 16 KB of `transcript.jsonl` to find the first `USER_INPUT`.
pub fn read_first_user_prompt(
    conversation_id: &str,
    home: Option<&Path>,
    brain_dir: Option<&Path>,
) -> String {
    let Some(path) = resolve_transcript_path(conversation_id, home, brain_dir) else {
        return String::new();
    };
    let Ok(mut file) = File::open(path) else {
        return String::new();
    };
    let mut buf = vec![0u8; MAX_TRANSCRIPT_BYTES];
    let mut read_total = 0usize;
    while read_total < MAX_TRANSCRIPT_BYTES {
        match file.read(&mut buf[read_total..]) {
            Ok(0) => break,
            Ok(n) => read_total += n,
            Err(_) => return String::new(),
        }
    }
    if read_total == 0 {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buf[..read_total]);
    let lines: Vec<&str> = text.split('\n').collect();
    for (idx, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(line) {
            if val.get("type").and_then(Value::as_str) == Some("USER_INPUT")
                && let Some(content) = val.get("content").and_then(Value::as_str)
            {
                let extracted = extract_user_request(content);
                if !extracted.is_empty() {
                    return extracted;
                }
            }
        } else if read_total == MAX_TRANSCRIPT_BYTES && idx + 1 == lines.len() {
            return extract_user_request(&decode_cut_content(line));
        }
    }
    String::new()
}

fn decode_cut_content(line: &str) -> String {
    let trimmed = line.trim_start();
    if !trimmed.starts_with('{') {
        return String::new();
    }
    let Some(type_pos) = trimmed.find("\"type\"") else {
        return String::new();
    };
    let is_user_input = trimmed[type_pos..].contains("\"USER_INPUT\"");
    if !is_user_input {
        return String::new();
    }
    let Some(key_pos) = trimmed.find("\"content\"") else {
        return String::new();
    };
    let after_key = &trimmed[key_pos + "\"content\"".len()..];
    let Some(colon) = after_key.find(':') else {
        return String::new();
    };
    let after_colon = after_key[colon + 1..].trim_start();
    let Some(rest) = after_colon.strip_prefix('"') else {
        return String::new();
    };
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            break;
        }
        if c == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some('u') => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() == 4
                        && let Ok(code) = u32::from_str_radix(&hex, 16)
                        && let Some(ch) = char::from_u32(code)
                    {
                        out.push(ch);
                    }
                }
                _ => break,
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn titles_dir() -> Option<PathBuf> {
    if let Some(explicit) = env::var_os("AGY_HUD_RS_TITLES_DIR")
        && !explicit.is_empty()
    {
        return Some(PathBuf::from(explicit));
    }
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        let p = PathBuf::from(xdg);
        if p.is_absolute() {
            return Some(p.join("agy-hud-rs").join("titles"));
        }
    }
    homedir().map(|h| h.join(".config").join("agy-hud-rs").join("titles"))
}

fn title_path(conversation_id: &str, dir: &Path) -> io::Result<PathBuf> {
    if !is_valid_title_conversation_id(conversation_id) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid conversation ID.",
        ));
    }
    Ok(dir.join(format!("{conversation_id}{TITLE_EXT}")))
}

pub fn get_custom_title(conversation_id: &str, dir: &Path) -> io::Result<String> {
    let path = title_path(conversation_id, dir)?;
    match fs::read_to_string(path) {
        Ok(raw) => Ok(sanitize_title_text(strip_bom(&raw))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

pub fn set_custom_title(conversation_id: &str, title: &str, dir: &Path) -> io::Result<String> {
    let file_path = title_path(conversation_id, dir)?;
    let clean = sanitize_title_text(title);
    if clean.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Summary text must not be empty.",
        ));
    }
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp_path = dir.join(format!(
        ".{conversation_id}.{}.{nanos}.tmp",
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp_path)?;
    let write_res = writeln!(file, "{clean}").and_then(|_| file.sync_all());
    drop(file);
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    if let Err(e) = fs::rename(&tmp_path, &file_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    Ok(clean)
}

pub fn clear_custom_title(conversation_id: &str, dir: &Path) -> io::Result<bool> {
    let path = title_path(conversation_id, dir)?;
    match fs::remove_file(path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub fn list_custom_titles(dir: &Path) -> io::Result<Vec<(String, String)>> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut ids = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        if let Some(s) = name.to_str()
            && let Some(id) = s.strip_suffix(TITLE_EXT)
            && is_valid_title_conversation_id(id)
        {
            ids.push(id.to_string());
        }
    }
    ids.sort();
    let mut out = Vec::new();
    for id in ids {
        if let Ok(title) = get_custom_title(&id, dir)
            && !title.is_empty()
        {
            out.push((id, title));
        }
    }
    Ok(out)
}

pub fn resolve_title(
    conversation_title: Option<&str>,
    first_prompt: &str,
    custom_title: &str,
    env_title: &str,
    source: TitleSource,
) -> String {
    let env_text = sanitize_title_text(env_title);
    if !env_text.is_empty() {
        return env_text;
    }
    let custom_text = sanitize_title_text(custom_title);
    if !custom_text.is_empty() {
        return custom_text;
    }
    let title = conversation_title.map(sanitize_title_text).unwrap_or_default();
    let prompt = sanitize_title_text(first_prompt);
    match source {
        TitleSource::FirstPrompt => {
            if !prompt.is_empty() {
                prompt
            } else {
                title
            }
        }
        TitleSource::Auto => {
            if !title.is_empty() {
                title
            } else {
                prompt
            }
        }
        TitleSource::Both => match (title.is_empty(), prompt.is_empty()) {
            (false, false) if title != prompt => format!("{title} · {prompt}"),
            (false, _) => title,
            (_, false) => prompt,
            _ => String::new(),
        },
        TitleSource::Title => title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn test_sanitize_title_text_strips_controls_and_bidi() {
        assert_eq!(
            sanitize_title_text("hello\x1b[31m\n\t\u{202E}world\u{200B}"),
            "hello [31m world"
        );
        assert_eq!(sanitize_title_text("  \n\t  "), "");
    }

    #[test]
    fn test_extract_user_request() {
        let raw = "<USER_REQUEST>\nFix https://www.example.com bug\n</USER_REQUEST>\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>";
        assert_eq!(extract_user_request(raw), "Fix example.com bug");
    }

    #[test]
    fn test_custom_title_crud_and_permissions() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = env::temp_dir().join(format!("agy-hud-rs-titles-{nanos}"));
        let id = "conv-123_abc";
        let saved = set_custom_title(id, "My\nTask", &dir).unwrap();
        assert_eq!(saved, "My Task");
        let mode = fs::metadata(dir.join("conv-123_abc.txt"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert_eq!(get_custom_title(id, &dir).unwrap(), "My Task");
        assert_eq!(list_custom_titles(&dir).unwrap().len(), 1);
        assert!(clear_custom_title(id, &dir).unwrap());
        assert_eq!(get_custom_title(id, &dir).unwrap(), "");
        let _ = fs::remove_dir_all(dir);
    }
}
