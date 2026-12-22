use crate::config::parse_jsonc;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const MAX_SETTINGS_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, Default)]
pub struct OrchestratorConfig {
    pub planner: Option<String>,
    pub executor: Option<String>,
}

/// Reads `orchestrator.planner` and `orchestrator.executor` from
/// `<home>/.gemini/antigravity-cli/settings.json` with a single non-blocking open,
/// regular-file check, and 256 KiB cap.
pub fn read_orchestrator_settings(home: &Path) -> Option<OrchestratorConfig> {
    if !home.is_absolute() {
        return None;
    }
    let path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json");
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len().min(MAX_SETTINGS_BYTES as u64 + 1) as usize);
    let mut limited = (&mut file).take(MAX_SETTINGS_BYTES as u64 + 1);
    limited.read_to_end(&mut buf).ok()?;
    if buf.len() > MAX_SETTINGS_BYTES {
        return None;
    }
    let text = String::from_utf8(buf).ok()?;
    let value = parse_jsonc(&text).ok()?;
    let orch = value.get("orchestrator")?.as_object()?;
    Some(OrchestratorConfig {
        planner: orch.get("planner").and_then(|v| v.as_str()).map(str::to_string),
        executor: orch.get("executor").and_then(|v| v.as_str()).map(str::to_string),
    })
}

pub fn is_orchestrator(display_name: Option<&str>, id: Option<&str>) -> bool {
    let name = [display_name, id]
        .into_iter()
        .flatten()
        .find(|s| !s.is_empty());
    name.map(|s| s.to_ascii_lowercase().contains("orchestrator"))
        .unwrap_or(false)
}

/// Normalizes a model name, CLI ID, or `gemini-api://.../models/<id>` URI into
/// `(family_key, display_label)`, dropping effort suffixes.
pub fn model_family(raw: Option<&str>) -> Option<(String, String)> {
    let raw = raw?;
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let trimmed = raw.trim();
    let name = strip_gemini_api_prefix(trimmed);
    if !is_valid_model_name(name) {
        return None;
    }
    let dotted = dot_digit_hyphens(name);
    let spaced = dotted.replace(['-', '_', '(', ')'], " ");
    let titled_base = normalize_model_base(&title_case(&spaced));
    let titled = strip_effort_suffix(&titled_base);
    if titled.is_empty() {
        return None;
    }
    let key = titled.to_lowercase();
    let has_space_or_upper = name.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_uppercase());
    if !has_space_or_upper {
        return Some((key, titled));
    }
    let filtered: Vec<&str> = dotted
        .split(|c: char| c == '(' || c == ')' || c.is_ascii_whitespace())
        .filter(|w| {
            !w.is_empty()
                && !matches!(
                    w.to_ascii_lowercase().as_str(),
                    "gemini" | "claude" | "thinking"
                )
        })
        .collect();
    let label_raw = filtered.join(" ");
    let label = strip_effort_suffix(&label_raw);
    Some((key, if label.is_empty() { titled } else { label }))
}

/// Returns `(badge, role)` for an Orchestrator session.
/// `badge` is e.g. `Orch (Neon/Hydro)` or `Orch (3.1 Pro/3.5 Pro)`.
/// `role` is `"Plan"` or `"Exec"` when the answering model matches one side.
pub fn orchestrator_roles(
    model_display: Option<&str>,
    model_id: Option<&str>,
    cfg: Option<&OrchestratorConfig>,
    answered_model: Option<&str>,
) -> (String, String) {
    if !is_orchestrator(model_display, model_id) {
        return (String::new(), String::new());
    }
    let Some(cfg) = cfg else {
        return (String::new(), String::new());
    };
    let Some((planner_key, planner_label)) = model_family(cfg.planner.as_deref()) else {
        return (String::new(), String::new());
    };
    let Some((executor_key, executor_label)) = model_family(cfg.executor.as_deref()) else {
        return (String::new(), String::new());
    };
    if planner_key == executor_key {
        return (String::new(), String::new());
    }
    let bare_p = strip_leading_version(&planner_label);
    let bare_e = strip_leading_version(&executor_label);
    let collide = bare_p.eq_ignore_ascii_case(bare_e);
    let short_side = |label: &str| {
        let s = if collide {
            label
        } else {
            strip_leading_version(label)
        };
        shorten_hydrogen(s)
    };
    let role = match model_family(answered_model).map(|(k, _)| k) {
        Some(ref k) if k == &planner_key => "Plan".to_string(),
        Some(ref k) if k == &executor_key => "Exec".to_string(),
        _ => String::new(),
    };
    (
        format!("Orch ({}/{})", short_side(&planner_label), short_side(&executor_label)),
        role,
    )
}

fn strip_gemini_api_prefix(s: &str) -> &str {
    let lower = s.to_ascii_lowercase();
    if !lower.starts_with("gemini-api://") {
        return s;
    }
    if let Some(pos) = lower.find("/models/") {
        let prefix = &s[..pos];
        if !prefix.chars().any(|c| c.is_ascii_whitespace() || c == '?' || c == '#') {
            return &s[pos + "/models/".len()..];
        }
    }
    s
}

fn is_valid_model_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if !bytes[0].is_ascii_alphanumeric() {
        return false;
    }
    bytes.iter().all(|&b| {
        b.is_ascii_alphanumeric() || matches!(b, b' ' | b'.' | b'_' | b'(' | b')' | b'-')
    })
}

fn dot_digit_hyphens(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    for i in 0..bytes.len() {
        if bytes[i] == b'-'
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            out.push('.');
        } else {
            out.push(bytes[i] as char);
        }
    }
    out
}

fn normalize_model_base(display: &str) -> String {
    let s = display
        .replace("Gemini", "")
        .replace("Claude", "")
        .replace("Thinking", "")
        .replace("Orchestrator", "Orch")
        .replace(['(', ')'], "")
        .replace("Medium", "Med");
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn title_case(raw: &str) -> String {
    let words: Vec<String> = raw
        .split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    let mut s = first.to_ascii_uppercase().to_string();
                    s.push_str(&chars.as_str().to_ascii_lowercase());
                    s
                }
            }
        })
        .collect();
    if words.is_empty() {
        String::new()
    } else {
        words.join(" ")
    }
}

fn strip_effort_suffix(s: &str) -> String {
    let trimmed = s.trim();
    let lower = trimmed.to_ascii_lowercase();
    let suffixes = [
        "extra high",
        "extra-high",
        "x high",
        "x-high",
        "xhigh",
        "medium",
        "high",
        "med",
        "low",
        "max",
        "extra",
    ];
    for suf in suffixes {
        if lower == suf {
            return String::new();
        }
        if lower.ends_with(suf) {
            let cut = lower.len() - suf.len();
            let prev = trimmed.as_bytes()[cut - 1];
            if matches!(prev, b' ' | b'_' | b'-') {
                return trimmed[..cut - 1].trim().to_string();
            }
        }
    }
    trimmed.to_string()
}

fn strip_leading_version(label: &str) -> &str {
    let bytes = label.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_digit() {
        return label;
    }
    let mut i = 0;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b' ' {
        label[i..].trim_start()
    } else {
        label
    }
}

fn shorten_hydrogen(label: &str) -> String {
    let words: Vec<&str> = label
        .split_whitespace()
        .map(|w| {
            if w.eq_ignore_ascii_case("hydrogen") {
                "Hydro"
            } else {
                w
            }
        })
        .collect();
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_model_family_equivalence() {
        assert_eq!(
            model_family(Some("Gemini 4 Neon (Low)")),
            Some(("4 neon".to_string(), "4 Neon".to_string()))
        );
        assert_eq!(
            model_family(Some("gemini-4-neon-high")),
            Some(("4 neon".to_string(), "4 Neon".to_string()))
        );
        assert_eq!(
            model_family(Some("gemini-api://host/models/gemini-4-neon-high")),
            Some(("4 neon".to_string(), "4 Neon".to_string()))
        );
        assert_eq!(
            model_family(Some("GPT-OSS 20B")),
            Some(("gpt oss 20b".to_string(), "GPT-OSS 20B".to_string()))
        );
        assert_eq!(model_family(Some("user@example.com")), None);
        assert_eq!(model_family(Some("/etc/passwd")), None);
    }

    #[test]
    fn test_orchestrator_roles_and_collision() {
        let cfg = OrchestratorConfig {
            planner: Some("Gemini 4 Neon (Low)".to_string()),
            executor: Some("gemini-4-hydrogen-high".to_string()),
        };
        let (badge, role) = orchestrator_roles(
            Some("Orchestrator (Neon)"),
            None,
            Some(&cfg),
            Some("4 Neon High"),
        );
        assert_eq!(badge, "Orch (Neon/Hydro)");
        assert_eq!(role, "Plan");

        let (_, role2) = orchestrator_roles(
            Some("Orchestrator (Neon)"),
            None,
            Some(&cfg),
            Some("Gemini 4 Hydrogen (Medium)"),
        );
        assert_eq!(role2, "Exec");

        let collide_cfg = OrchestratorConfig {
            planner: Some("gemini-3-1-pro".to_string()),
            executor: Some("gemini-3-5-pro".to_string()),
        };
        let (badge2, _) = orchestrator_roles(
            Some("Orchestrator"),
            None,
            Some(&collide_cfg),
            None,
        );
        assert_eq!(badge2, "Orch (3.1 Pro/3.5 Pro)");
    }
}
