use crate::config::{Config, cli_at_least};
use crate::quota::{QuotaDisplay, QuotaWindowDisplay, format_quota_amount};
use crate::render::Payload;
use crate::render::ansi::{
    CYAN, GREEN, MUTED, ORANGE, RED, TITLE_HIGHLIGHT, YELLOW, colorize,
    progress_bar_with_color, truncate_columns, visible_len,
};
use crate::title::sanitize_title_text;
use crate::tokens::TokenMetrics;

const DEFAULT_TITLE_COLUMNS: usize = 24;

pub fn with_icon<'a>(cfg: &Config, icon: &'a str, fallback: &'a str) -> &'a str {
    if cfg.show_icons { icon } else { fallback }
}

pub fn title_case_word(raw: &str) -> String {
    let words: Vec<String> = raw
        .split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => {
                    let mut out = first.to_ascii_uppercase().to_string();
                    out.push_str(&chars.as_str().to_ascii_lowercase());
                    out
                }
            }
        })
        .collect();
    if words.is_empty() {
        "Active".to_string()
    } else {
        words.join(" ")
    }
}

fn normalize_model_name(display: &str) -> String {
    display
        .replace("Gemini", "")
        .replace("Claude", "")
        .replace("Thinking", "")
        .replace("Orchestrator", "Orch")
        .replace(['(', ')'], "")
        .replace("Medium", "Med")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_effort_suffix(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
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
    suffixes.iter().any(|suf| {
        if lower == *suf {
            return true;
        }
        if lower.ends_with(suf) {
            let cut = lower.len() - suf.len();
            matches!(lower.as_bytes()[cut - 1], b' ' | b'_' | b'-')
        } else {
            false
        }
    })
}

pub fn short_model_name(display: &str, effort: Option<&str>) -> String {
    let mut short = normalize_model_name(display);
    let suffix = if !short.is_empty() && !has_effort_suffix(&short) {
        match effort.map(|e| e.to_ascii_lowercase()).as_deref() {
            Some("low") => Some("Low"),
            Some("medium") => Some("Med"),
            Some("high") => Some("High"),
            Some("xhigh") => Some("XHigh"),
            Some("max") => Some("Max"),
            _ => None,
        }
    } else {
        None
    };
    let name_width = match suffix {
        None => 18,
        Some(s) => 17usize.saturating_sub(s.len()),
    };
    if visible_len(&short) > name_width {
        short = format!("{}...", truncate_columns(&short, name_width.saturating_sub(3)));
    }
    match suffix {
        None => short,
        Some(s) => format!("{short} {s}"),
    }
}

pub fn render_model_segment(short_model: &str, raw_plan: &str, cfg: &Config) -> String {
    let trimmed = raw_plan.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower
        .strip_prefix("google ai ")
        .unwrap_or(&lower)
        .trim();
    let plan = match stripped {
        "pro" => "Pro",
        "ultra" => "Ultra",
        "free" => "Free",
        _ => "Plan ?",
    };
    let icon = with_icon(cfg, " ", "");
    let plan_rendered = if plan == "Pro" {
        format!("{}Pro", with_icon(cfg, " ", ""))
    } else {
        plan.to_string()
    };
    if cfg.show_model && !short_model.is_empty() {
        format!("{icon}{short_model} | {plan_rendered}")
    } else if plan == "Pro" {
        format!("{icon}{plan_rendered} Tier")
    } else {
        format!("{icon}{plan_rendered}")
    }
}

pub fn render_mode(raw: Option<&str>, cfg: &Config) -> String {
    if !cfg.show_mode {
        return String::new();
    }
    let Some(raw) = raw else {
        return String::new();
    };
    let mode = raw.to_ascii_lowercase();
    if mode.is_empty() || mode == "default" {
        return String::new();
    }
    let (label, color) = match mode.as_str() {
        "plan" => ("Plan".to_string(), CYAN),
        "accept-edits" => ("Accept Edits".to_string(), YELLOW),
        "auto" => ("Auto".to_string(), ORANGE),
        _ => {
            let bytes = mode.as_bytes();
            let valid = bytes.len() <= 24
                && bytes[0].is_ascii_lowercase()
                && bytes
                    .iter()
                    .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
            if !valid {
                return String::new();
            }
            let lbl = mode
                .split('-')
                .filter(|s| !s.is_empty())
                .map(title_case_word)
                .collect::<Vec<_>>()
                .join(" ");
            (lbl, YELLOW)
        }
    };
    format!(" | {}", colorize(&label, color, cfg.color))
}

pub fn render_git_segment(branch: &str, cfg: &Config) -> String {
    format!("{}{branch}", with_icon(cfg, " ", ""))
}

pub fn render_title(raw: Option<&str>, cfg: &Config, max_cols_override: Option<usize>) -> String {
    if !cfg.show_title {
        return String::new();
    }
    let Some(raw) = raw else {
        return String::new();
    };
    let text = sanitize_title_text(raw);
    if visible_len(&text) == 0 {
        return String::new();
    }
    let high = cfg.title_priority == crate::config::TitlePriority::High;
    let prefix = if high { with_icon(cfg, " ", "") } else { "" };
    let prefix_len = visible_len(prefix);
    let max_cols = max_cols_override.unwrap_or(if cfg.title_max_columns > 0 {
        cfg.title_max_columns
    } else {
        DEFAULT_TITLE_COLUMNS
    });
    let limit = max_cols.saturating_sub(prefix_len).max(2);
    let clipped = if visible_len(&text) > limit {
        format!("{}…", truncate_columns(&text, limit.saturating_sub(1).max(1)))
    } else {
        text
    };
    let color = if high { TITLE_HIGHLIGHT } else { MUTED };
    colorize(&format!("{prefix}{clipped}"), color, cfg.color)
}

pub fn format_cost(usd: f64) -> String {
    if !usd.is_finite() || usd <= 0.0 {
        "$0.00".to_string()
    } else if usd >= 0.01 {
        format!("${usd:.2}")
    } else if usd >= 0.001 {
        format!("${usd:.3}")
    } else {
        "<$0.001".to_string()
    }
}

pub fn render_cost(payload: &Payload, cfg: &Config) -> String {
    if !cfg.show_cost {
        return String::new();
    }
    let Some(cost) = payload.cost.as_ref() else {
        return String::new();
    };
    let Some(usd) = cost.total_usd else {
        return String::new();
    };
    if !usd.is_finite() || usd < 0.0 {
        return String::new();
    }
    let prefix = if cost.estimated == Some(true) { "~" } else { "" };
    colorize(&format!("{prefix}{}", format_cost(usd)), CYAN, cfg.color)
}

pub fn state_label(raw: Option<&str>) -> String {
    match raw.unwrap_or("").to_ascii_lowercase().as_str() {
        "" | "idle" => "Idle".to_string(),
        "thinking" => "Thinking".to_string(),
        "working" => "Working".to_string(),
        "tool_use" => "Tool".to_string(),
        "reviewing" => "Reviewing".to_string(),
        "initializing" => "Initializing".to_string(),
        "authenticating" => "Auth".to_string(),
        "error" => "Error".to_string(),
        other => title_case_word(&other.replace('_', " ")),
    }
}

pub fn state_color(label: &str) -> &'static str {
    match label {
        "Idle" => GREEN,
        "Thinking" | "Working" | "Tool" | "Reviewing" => YELLOW,
        "Error" => RED,
        _ => CYAN,
    }
}

pub fn format_tokens(n: u64) -> String {
    if n >= 999_500 {
        if n.is_multiple_of(1_000_000) {
            format!("{}M", n / 1_000_000)
        } else {
            let v = ((n as f64 / 1_000_000.0) * 10.0).round() / 10.0;
            let s = format!("{v:.1}");
            format!("{}M", s.trim_end_matches(".0"))
        }
    } else if n >= 1000 {
        format!("{}k", (n + 500) / 1000)
    } else {
        n.to_string()
    }
}

pub fn compaction_percent(payload: &Payload) -> Option<i32> {
    let pct = payload.context_window.as_ref()?.used_percentage?;
    if (0.0..=100.0).contains(&pct) && cli_at_least(payload.version.as_deref(), 1, 5, 30) {
        Some(pct.round() as i32)
    } else {
        None
    }
}

pub fn context_percent(payload: &Payload) -> i32 {
    if let Some(eff) = compaction_percent(payload) {
        return eff;
    }
    let Some(ctx) = payload.context_window.as_ref() else {
        return 0;
    };
    let input = ctx.total_input_tokens.unwrap_or(0.0);
    let win = ctx.context_window_size.unwrap_or(0.0);
    if input.is_finite() && win.is_finite() && input > 0.0 && win > 0.0 {
        return (((input / win) * 100.0 + 0.5).trunc() as i32).clamp(0, 100);
    }
    let upstream = ctx.used_percentage.unwrap_or(0.0);
    if !upstream.is_finite() {
        return 0;
    }
    ((upstream + 0.5).trunc() as i32).clamp(0, 100)
}

pub fn token_detail(payload: &Payload) -> String {
    let Some(ctx) = payload.context_window.as_ref() else {
        return String::new();
    };
    let (Some(total), Some(win)) = (ctx.total_input_tokens, ctx.context_window_size) else {
        return String::new();
    };
    if !total.is_finite() || !win.is_finite() || total <= 0.0 || win <= 0.0 {
        return String::new();
    }
    let suffix = if compaction_percent(payload).is_some() {
        " raw"
    } else {
        ""
    };
    format!("({}/{}{})", format_tokens(total as u64), format_tokens(win as u64), suffix)
}

pub fn context_value(cfg: &Config, payload: &Payload, pct: i32) -> String {
    let detail = token_detail(payload);
    match cfg.context_value.as_str() {
        "tokens" if !detail.is_empty() => detail
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(&detail)
            .to_string(),
        "both" if !detail.is_empty() => format!("{pct}% {detail}"),
        _ => format!("{pct}%"),
    }
}

pub fn usage_value_str(cfg: &Config, w: &QuotaWindowDisplay, inline: bool) -> String {
    if let Some(amt) = w.remaining_amount {
        return format!("{} left", format_quota_amount(amt));
    }
    let pct = w.usage_pct.unwrap_or(0);
    if cfg.usage_value == "remaining" {
        format!("{}%{}", 100 - pct, if inline { "" } else { " left" })
    } else {
        format!("{pct}%")
    }
}

fn quota_bar(cfg: &Config, w: &QuotaWindowDisplay, with_bar: bool, width: usize) -> String {
    if with_bar && cfg.show_progress_bar && let Some(pct) = w.usage_pct {
        let fill = if cfg.usage_value == "remaining" {
            100 - pct
        } else {
            pct
        };
        format!("{} ", progress_bar_with_color(fill, pct, width, cfg.color))
    } else {
        String::new()
    }
}

fn quota_window_prefix(w: &QuotaWindowDisplay, enabled: bool) -> String {
    if !enabled || w.label.is_empty() {
        return String::new();
    }
    let lbl = if w.label == "W" { "7d" } else { &w.label };
    format!("{lbl} ")
}

pub fn usage_label(cfg: &Config, quota: &QuotaDisplay, with_bar: bool, with_labels: bool) -> String {
    if quota.windows.len() > 1 {
        let sep = if with_labels { " | " } else { " |  " };
        let items: Vec<String> = quota
            .windows
            .iter()
            .map(|w| {
                let reset = if w.reset.is_empty() {
                    String::new()
                } else {
                    format!(" ({}{})", with_icon(cfg, "↻ ", ""), w.reset)
                };
                format!(
                    "{}{}{}{}",
                    quota_window_prefix(w, with_labels),
                    quota_bar(cfg, w, with_bar, 10),
                    usage_value_str(cfg, w, true),
                    reset
                )
            })
            .collect();
        return format!("Usage {}", items.join(sep));
    }
    let Some(w) = quota.selected.as_ref() else {
        return String::new();
    };
    let reset = if w.reset.is_empty() {
        String::new()
    } else {
        format!(" {}Reset {}", with_icon(cfg, "↻ ", ""), w.reset)
    };
    format!(
        "Usage {}{}{}{}",
        quota_window_prefix(w, with_labels),
        quota_bar(cfg, w, with_bar, 8),
        usage_value_str(cfg, w, false),
        reset
    )
}

pub struct TokenLineParts {
    pub full: String,
    pub short: String,
    pub bare: String,
    pub single: String,
    pub ttft: String,
    pub speed: String,
}

fn hit_color(pct: i32) -> &'static str {
    if pct >= 70 {
        GREEN
    } else if pct >= 30 {
        YELLOW
    } else {
        MUTED
    }
}

pub fn token_parts(metrics: Option<&TokenMetrics>, cfg: &Config) -> TokenLineParts {
    let mut full = String::new();
    let mut short = String::new();
    let mut bare = String::new();
    let mut single = String::new();
    let mut ttft = String::new();
    let mut speed = String::new();

    if let Some(m) = metrics {
        if cfg.show_tokens && m.input_tokens + m.output_tokens > 0 {
            let total = m.input_tokens + m.output_tokens;
            bare = format!("Tokens {}", format_tokens(total));
            let pct_opt = m
                .cache_hit_ratio
                .filter(|r| r.is_finite())
                .map(|r| ((r * 100.0 + 0.5).trunc() as i32).clamp(0, 100));
            let paint = |label: &str| match pct_opt {
                Some(p) => format!(" {}", colorize(&format!("({p}% {label})"), hit_color(p), cfg.color)),
                None => String::new(),
            };
            full = format!(
                "{bare} [in {}{} · out {}]",
                format_tokens(m.input_tokens),
                paint("cached"),
                format_tokens(m.output_tokens)
            );
            short = format!("{bare}{}", paint("hit"));
            let single_raw = match pct_opt {
                Some(p) => format!("{bare} ({p}% hit)"),
                None => bare.clone(),
            };
            single = colorize(&single_raw, MUTED, cfg.color);
        }
        if cfg.show_token_speed {
            if let Some(t) = m.ttft_seconds
                && t.is_finite()
                && t > 0.0
            {
                ttft = colorize(&format!("TTFT {t:.1}s"), MUTED, cfg.color);
            }
            if let Some(tps) = m.tokens_per_second
                && tps.is_finite()
                && tps > 0.0
            {
                let s = if tps >= 10.0 {
                    format!("{} tok/s", tps.round() as u64)
                } else {
                    format!("{tps:.1} tok/s")
                };
                speed = colorize(&s, CYAN, cfg.color);
            }
        }
    }

    TokenLineParts {
        full,
        short,
        bare,
        single,
        ttft,
        speed,
    }
}
