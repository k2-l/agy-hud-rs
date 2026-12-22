use crate::config::{
    Config, config_paths, homedir, parse_config, plugin_config_paths, strip_bom, user_config_path,
};
use serde::Serialize;
use serde_json::Value;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const ICON_PROBE: &[(&str, &str)] = &[
    ("", "model"),
    ("", "plan"),
    ("", "branch"),
    ("", "folder"),
];

#[derive(Debug, Clone, Serialize)]
pub struct InstalledPlugin {
    pub version: String,
    pub path: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DoctorReport {
    pub version: String,
    pub homedir: String,
    pub platform: String,
    pub statusline_command: Option<String>,
    pub statusline_enabled: bool,
    pub statusline_wired: bool,
    pub config_path: Option<String>,
    pub suggested_config_path: String,
    pub user_config_path: String,
    pub config_in_plugin_dir: bool,
    pub show_icons: bool,
    pub terminal: String,
    pub remote_session: bool,
    pub nerd_font: String,
    pub nerd_font_matches: Vec<String>,
    pub installed_plugin: Option<InstalledPlugin>,
    pub installed_plugin_status: String,
    pub statusline_runs_installed: Option<bool>,
}

pub fn collect_doctor_report(version: &str) -> DoctorReport {
    let home = homedir().unwrap_or_default();
    let home_str = home.to_string_lossy().to_string();
    let cfg_candidates = config_paths();
    let plugin_cfgs = plugin_config_paths();
    let user_cfg = user_config_path()
        .unwrap_or_else(|| home.join(".config").join("agy-hud-rs").join("config.json"));

    let mut found_cfg: Option<PathBuf> = None;
    let mut cfg = Config::default();
    for p in &cfg_candidates {
        if let Ok(raw) = fs::read_to_string(p) {
            cfg = parse_config(&raw);
            found_cfg = Some(p.clone());
            break;
        }
    }

    let config_in_plugin_dir = found_cfg
        .as_ref()
        .map(|p| plugin_cfgs.iter().any(|pc| pc == p))
        .unwrap_or(false);
    let suggested = found_cfg.as_ref().unwrap_or(&user_cfg).to_string_lossy().to_string();

    let (sl_cmd, sl_enabled, sl_wired) = read_statusline(&home);
    let (plugin_status, plugin) = read_installed_plugin();
    let runs_installed = if sl_wired {
        runs_installed_copy(sl_cmd.as_deref(), plugin.as_ref(), &home_str)
    } else {
        None
    };

    let (nerd_font, nerd_font_matches) = scan_nerd_font(&home);
    let terminal = detect_terminal();
    let remote_session = env::var_os("SSH_CONNECTION").is_some() || env::var_os("SSH_TTY").is_some();

    DoctorReport {
        version: version.to_string(),
        homedir: home_str,
        platform: std::env::consts::OS.to_string(),
        statusline_command: sl_cmd,
        statusline_enabled: sl_enabled,
        statusline_wired: sl_wired,
        config_path: found_cfg.map(|p| p.to_string_lossy().to_string()),
        suggested_config_path: suggested,
        user_config_path: user_cfg.to_string_lossy().to_string(),
        config_in_plugin_dir,
        show_icons: cfg.show_icons,
        terminal,
        remote_session,
        nerd_font,
        nerd_font_matches,
        installed_plugin: plugin,
        installed_plugin_status: plugin_status,
        statusline_runs_installed: runs_installed,
    }
}

fn read_statusline(home: &Path) -> (Option<String>, bool, bool) {
    let path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("settings.json");
    let Ok(raw) = fs::read_to_string(path) else {
        return (None, true, false);
    };
    let Ok(val) = serde_json::from_str::<Value>(strip_bom(&raw)) else {
        return (None, true, false);
    };
    let Some(sl) = val.get("statusLine").and_then(Value::as_object) else {
        return (None, true, false);
    };
    let enabled = sl.get("enabled").and_then(Value::as_bool) != Some(false);
    let cmd = sl
        .get("command")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let wired = enabled && cmd.as_deref().is_some_and(|c| c.contains("agy-hud-rs"));
    (cmd, enabled, wired)
}

fn read_installed_plugin() -> (String, Option<InstalledPlugin>) {
    let Ok(output) = Command::new("agy")
        .args(["plugin", "list", "--json"])
        .current_dir(env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return ("unknown".to_string(), None);
    };
    if !output.status.success() {
        return ("unknown".to_string(), None);
    }
    let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&output.stdout) else {
        return ("unknown".to_string(), None);
    };
    let Some(entry) = items
        .iter()
        .find(|item| item.get("name").and_then(Value::as_str) == Some("agy-hud-rs"))
    else {
        return ("not-installed".to_string(), None);
    };
    let Some(path) = entry.get("path").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
        return ("unknown".to_string(), None);
    };
    let version = entry
        .get("version")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let enabled = entry.get("enabled").and_then(Value::as_bool) != Some(false);
    (
        "found".to_string(),
        Some(InstalledPlugin {
            version,
            path: path.to_string(),
            enabled,
        }),
    )
}

fn runs_installed_copy(
    command: Option<&str>,
    plugin: Option<&InstalledPlugin>,
    home: &str,
) -> Option<bool> {
    let (cmd, plugin) = (command?, plugin?);
    let mut expanded = cmd.to_string();
    if !home.is_empty() && home != "/" {
        let h = home.trim_end_matches('/');
        expanded = expanded.replace("~/", &format!("{h}/"));
        expanded = expanded.replace("$HOME/", &format!("{h}/"));
        expanded = expanded.replace("${HOME}/", &format!("{h}/"));
    }
    let root = plugin.path.trim_end_matches('/');
    let expected = format!("{root}/bin/agy-hud-rs");
    Some(expanded.contains(&expected))
}

fn detect_terminal() -> String {
    if let Ok(tp) = env::var("TERM_PROGRAM")
        && !tp.is_empty()
    {
        return tp;
    }
    if env::var_os("KITTY_WINDOW_ID").is_some() {
        return "kitty".to_string();
    }
    if env::var_os("ALACRITTY_SOCKET").is_some() || env::var_os("ALACRITTY_WINDOW_ID").is_some() {
        return "Alacritty".to_string();
    }
    if let Ok(term) = env::var("TERM") {
        if term.contains("kitty") {
            return "kitty".to_string();
        }
        if term.contains("alacritty") {
            return "Alacritty".to_string();
        }
    }
    "unknown".to_string()
}

fn is_nerd_font_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("nerdfont")
        || lower.contains("nerd font")
        || lower.contains("nerd-font")
        || lower.contains("nerd_font")
        || lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| tok == "nf")
}

fn clip(s: &str) -> String {
    let t = s.trim();
    if t.chars().count() > 30 {
        let head: String = t.chars().take(29).collect();
        format!("{head}…")
    } else {
        t.to_string()
    }
}

fn scan_nerd_font(home: &Path) -> (String, Vec<String>) {
    if cfg!(target_os = "linux") {
        let Ok(out) = Command::new("fc-list")
            .args([":", "family"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            return ("unknown".to_string(), Vec::new());
        };
        if !out.status.success() {
            return ("unknown".to_string(), Vec::new());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let matches: Vec<String> = text
            .lines()
            .filter(|l| is_nerd_font_name(l))
            .take(5)
            .map(clip)
            .collect();
        let status = if matches.is_empty() {
            "not-found"
        } else {
            "found"
        };
        return (status.to_string(), matches);
    }

    let dirs = [
        home.join("Library").join("Fonts"),
        PathBuf::from("/Library/Fonts"),
        PathBuf::from("/System/Library/Fonts"),
    ];
    let mut matches = Vec::new();
    for dir in &dirs {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(s) = name.to_str() else { continue };
            if is_nerd_font_name(s) {
                let c = clip(s);
                if !matches.contains(&c) {
                    matches.push(c);
                }
                if matches.len() >= 5 {
                    break;
                }
            }
        }
        if matches.len() >= 5 {
            break;
        }
    }
    let status = if matches.is_empty() {
        "not-found"
    } else {
        "found"
    };
    (status.to_string(), matches)
}

fn abbreviate_home(text: &str, home: &str) -> String {
    if home.is_empty() || home == "/" {
        return text.to_string();
    }
    let prefix = format!("{}/", home.trim_end_matches('/'));
    text.replace(&prefix, "~/")
}

pub fn format_doctor_report(report: &DoctorReport) -> String {
    let short = |p: &str| abbreviate_home(p, &report.homedir);
    let mut out = String::new();
    out.push_str("agy-hud-rs doctor\n\n");
    out.push_str(&format!("  {:<12}{}\n", "plugin", report.version));
    out.push_str(&format!("  {:<12}{}\n", "platform", report.platform));

    match report.statusline_command.as_deref() {
        Some(cmd) => {
            let suffix = if !report.statusline_enabled {
                " (disabled)"
            } else if !report.statusline_wired {
                " (not pointing at agy-hud-rs)"
            } else {
                ""
            };
            out.push_str(&format!("  {:<12}{}{suffix}\n", "statusline", short(cmd)));
        }
        None => {
            out.push_str(&format!(
                "  {:<12}not configured — run /statusline ~/.gemini/config/plugins/agy-hud-rs/bin/agy-hud-rs statusline\n",
                "statusline"
            ));
        }
    }

    match report.installed_plugin.as_ref() {
        Some(p) => {
            let state = if p.enabled { "enabled" } else { "disabled" };
            out.push_str(&format!(
                "  {:<12}{}, {} — {}\n",
                "installed",
                if p.version.is_empty() { "?" } else { &p.version },
                state,
                short(&p.path)
            ));
        }
        None => {
            out.push_str(&format!("  {:<12}{}\n", "installed", report.installed_plugin_status));
        }
    }

    match report.config_path.as_deref() {
        Some(p) => {
            out.push_str(&format!(
                "  {:<12}{} (show_icons: {})\n",
                "config",
                short(p),
                report.show_icons
            ));
            if report.config_in_plugin_dir {
                out.push_str(&format!(
                    "              warning: inside plugin dir; move to {}\n",
                    short(&report.user_config_path)
                ));
            }
        }
        None => {
            out.push_str(&format!(
                "  {:<12}none found, using defaults (show_icons: {})\n",
                "config", report.show_icons
            ));
        }
    }

    out.push_str(&format!("  {:<12}{}\n", "terminal", report.terminal));
    out.push_str(&format!(
        "  {:<12}{}\n",
        "session",
        if report.remote_session {
            "remote (SSH)"
        } else {
            "local"
        }
    ));
    let nf = if report.nerd_font_matches.is_empty() {
        report.nerd_font.clone()
    } else {
        format!("{} ({})", report.nerd_font, report.nerd_font_matches.join(", "))
    };
    out.push_str(&format!("  {:<12}{nf}\n", "nerd font"));

    out.push_str("\nIcon probe. Each label below must be preceded by its own distinct glyph:\n\n  ");
    let probe: Vec<String> = ICON_PROBE
        .iter()
        .map(|(g, l)| format!("{g} {l}"))
        .collect();
    out.push_str(&probe.join("    "));
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_nerd_font_name() {
        assert!(is_nerd_font_name("MesloLGS NF Regular.ttf"));
        assert!(is_nerd_font_name("JetBrainsMonoNerdFont-Regular.ttf"));
        assert!(is_nerd_font_name("Hack-NF-Regular.ttf"));
        assert!(!is_nerd_font_name("Arial.ttf"));
        assert!(!is_nerd_font_name("NotoSansSC-Regular.otf"));
    }
}
