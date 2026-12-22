pub mod ansi;
pub mod segments;

use crate::config::{Config, TitlePriority};
use crate::orchestrator::{OrchestratorConfig, is_orchestrator, orchestrator_roles};
use crate::quota::{OfficialQuotaBucket, QuotaCache, QuotaDisplay, now_ms, quota_info};
use crate::render::ansi::{BLUE, MUTED, colorize, progress_bar, truncate_columns, visible_len};
use crate::render::segments::{
    context_percent, context_value, render_cost, render_git_segment, render_mode,
    render_model_segment, render_title, short_model_name, state_color, state_label, token_detail,
    token_parts, usage_label, usage_value_str, with_icon,
};
use crate::tokens::TokenMetrics;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: Option<String>,
    pub display_name: Option<String>,
    pub effort: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ContextWindow {
    pub total_input_tokens: Option<f64>,
    pub total_output_tokens: Option<f64>,
    pub context_window_size: Option<f64>,
    pub used_percentage: Option<f64>,
    pub remaining_percentage: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VcsInfo {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub branch: Option<String>,
    pub root: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub current_dir: Option<String>,
    pub project_dir: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CostInfo {
    pub total_usd: Option<f64>,
    pub subagent_usd: Option<f64>,
    pub estimated: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Payload {
    pub cwd: Option<String>,
    pub session_id: Option<String>,
    pub conversation_id: Option<String>,
    pub conversation_title: Option<String>,
    pub version: Option<String>,
    pub transcript_path: Option<String>,
    pub model: Option<ModelInfo>,
    pub context_window: Option<ContextWindow>,
    pub quota: Option<BTreeMap<String, OfficialQuotaBucket>>,
    pub agent_state: Option<String>,
    pub cycle_mode: Option<String>,
    pub plan_tier: Option<String>,
    pub terminal_width: Option<i64>,
    pub vcs: Option<VcsInfo>,
    pub workspace: Option<WorkspaceInfo>,
    pub cost: Option<CostInfo>,
}

pub struct RenderOptions<'a> {
    pub config: &'a Config,
    pub quota: Option<&'a QuotaCache>,
    pub token_metrics: Option<&'a TokenMetrics>,
    pub git_branch: &'a str,
    pub resolved_title: Option<&'a str>,
    pub orchestrator: Option<&'a OrchestratorConfig>,
    pub now_ms: Option<i64>,
}

pub fn render(payload: &Payload, opts: &RenderOptions<'_>) -> String {
    let cfg = opts.config;
    let width = match payload.terminal_width {
        Some(w) if w > 0 => w as usize,
        _ => 80,
    };
    let model_display = payload
        .model
        .as_ref()
        .and_then(|m| {
            m.display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(m.id.as_deref().filter(|s| !s.is_empty()))
        })
        .unwrap_or("Gemini");
    let model_effort = payload
        .model
        .as_ref()
        .and_then(|m| m.effort.as_deref());
    let model_id = payload.model.as_ref().and_then(|m| m.id.as_deref());
    let model_disp_opt = payload
        .model
        .as_ref()
        .and_then(|m| m.display_name.as_deref());
    let plan_tier = payload.plan_tier.as_deref().unwrap_or("");
    let cycle_mode = payload.cycle_mode.as_deref();

    let make_segment = |name: &str| {
        format!(
            "{}{}",
            render_model_segment(name, plan_tier, cfg),
            render_mode(cycle_mode, cfg)
        )
    };
    let model_segment = make_segment(&short_model_name(model_display, model_effort));
    let (badge, role) = orchestrator_roles(
        model_disp_opt,
        model_id,
        opts.orchestrator,
        opts.token_metrics.and_then(|m| m.model.as_deref()),
    );
    let ctx_pct = context_percent(payload);
    let st_label = state_label(payload.agent_state.as_deref());
    let now = opts.now_ms.unwrap_or_else(now_ms);
    let quota = quota_info(opts.quota, model_display, payload.quota.as_ref(), now);
    let raw_title = opts
        .resolved_title
        .or(payload.conversation_title.as_deref());
    let is_orch = is_orchestrator(model_disp_opt, model_id);

    let out = if cfg.multiline {
        render_multiline(
            payload,
            cfg,
            width,
            &model_segment,
            ctx_pct,
            &quota,
            opts.git_branch,
            &st_label,
            opts.token_metrics,
            raw_title,
            is_orch,
            &role,
        )
    } else {
        render_single_line(
            payload,
            cfg,
            width,
            &model_segment,
            ctx_pct,
            &quota,
            &st_label,
            opts.token_metrics,
            raw_title,
        )
    };

    if badge.is_empty() {
        return out;
    }
    let compact = colorize(&model_segment, BLUE, cfg.color);
    let mut lines = out.splitn(2, '\n');
    let first = lines.next().unwrap_or("");
    let rest = lines.next();
    if let Some(after_compact) = first.strip_prefix(&compact) {
        let expanded = format!("{}{after_compact}", colorize(&make_segment(&badge), BLUE, cfg.color));
        if visible_len(&expanded) <= width {
            return match rest {
                Some(r) => format!("{expanded}\n{r}"),
                None => expanded,
            };
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn render_multiline(
    payload: &Payload,
    cfg: &Config,
    width: usize,
    model_segment: &str,
    ctx_pct: i32,
    quota: &QuotaDisplay,
    branch: &str,
    st_label: &str,
    token_metrics: Option<&TokenMetrics>,
    raw_title: Option<&str>,
    is_orch: bool,
    role: &str,
) -> String {
    let model_part = colorize(model_segment, BLUE, cfg.color);
    let cwd_part = if cfg.show_cwd
        && let Some(cwd) = payload.cwd.as_deref()
        && !cwd.is_empty()
    {
        let base = Path::new(cwd)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(cwd);
        colorize(&format!("{}{base}", with_icon(cfg, " ", "")), ansi::YELLOW, cfg.color)
    } else {
        String::new()
    };
    let git_part = if cfg.show_git_branch && !branch.is_empty() {
        colorize(&render_git_segment(branch, cfg), ansi::MAGENTA, cfg.color)
    } else {
        String::new()
    };
    let state_text = if cfg.show_agent_state {
        colorize(st_label, state_color(st_label), cfg.color)
    } else {
        String::new()
    };
    let title_text = render_title(raw_title, cfg, None);
    let cost_text = render_cost(payload, cfg);

    let mut base_parts: Vec<String> = vec![model_part.clone(), cwd_part, git_part.clone()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();

    let mut line1 = join_header_slices(&base_parts, &[&title_text, &state_text, &cost_text]);
    if cfg.title_priority == TitlePriority::High && !title_text.is_empty() {
        if visible_len(&line1) > width {
            line1 = join_header_slices(&base_parts, &[&title_text, &state_text]);
        }
        if visible_len(&line1) > width
            && let Some(fitted) = fit_title_with_parts(&base_parts, raw_title, cfg, width, &[&state_text], 18)
        {
            line1 = fitted;
        }
        if visible_len(&line1) > width {
            let no_cwd: Vec<String> = [model_part.clone(), git_part.clone()]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            let full_no_cwd = join_header_slices(&no_cwd, &[&title_text, &state_text]);
            if visible_len(&full_no_cwd) <= width {
                line1 = full_no_cwd;
            } else if let Some(fitted) = fit_title_with_parts(&no_cwd, raw_title, cfg, width, &[&state_text], 12) {
                line1 = fitted;
            }
        }
        if visible_len(&line1) > width
            && let Some(fitted) = fit_title_with_parts(std::slice::from_ref(&model_part), raw_title, cfg, width, &[&state_text], 12)
        {
            line1 = fitted;
        }
        if visible_len(&line1) > width
            && let Some(fitted) = fit_title_with_parts(std::slice::from_ref(&model_part), raw_title, cfg, width, &[], 12)
        {
            line1 = fitted;
        }
        if visible_len(&line1) > width {
            line1 = join_header(&[&model_part, &state_text]);
        }
        if visible_len(&line1) > width {
            line1 = model_part.clone();
        }
    } else {
        base_parts.push(state_text.clone());
        if visible_len(&line1) > width {
            line1 = join_header_slices(&base_parts, &[&cost_text]);
        }
        if visible_len(&line1) > width {
            line1 = join_header_slices(&base_parts, &[]);
        }
        if visible_len(&line1) > width {
            line1 = join_header(&[&model_part, &git_part, &state_text]);
        }
        if visible_len(&line1) > width {
            line1 = join_header(&[&model_part, &state_text]);
        }
        if visible_len(&line1) > width {
            line1 = model_part;
        }
    }
    line1 = fit(&line1, width);

    let ctx_val = context_value(cfg, payload, ctx_pct);
    let mut ctx = String::from("Context ");
    if cfg.show_progress_bar {
        ctx.push_str(&progress_bar(ctx_pct, 10, cfg.color));
        ctx.push(' ');
    }
    ctx.push_str(&ctx_val);

    let mut line2 = join_header(&[&ctx, &usage_label(cfg, quota, true, cfg.show_quota_labels)]);
    if cfg.show_quota_labels && visible_len(&line2) > width {
        line2 = join_header(&[&ctx, &usage_label(cfg, quota, true, false)]);
    }
    if visible_len(&line2) > width {
        let u_no_bar = usage_label(cfg, quota, false, cfg.show_quota_labels);
        let u_no_bar_no_lbl = usage_label(cfg, quota, false, false);
        line2 = join_header(&[&format!("Context {ctx_val}"), &u_no_bar]);
        if cfg.show_quota_labels && visible_len(&line2) > width {
            line2 = join_header(&[&format!("Context {ctx_val}"), &u_no_bar_no_lbl]);
        }
        if visible_len(&line2) > width {
            line2 = join_header(&[&format!("Context {ctx_pct}%"), &u_no_bar]);
        }
        if cfg.show_quota_labels && visible_len(&line2) > width {
            line2 = join_header(&[&format!("Context {ctx_pct}%"), &u_no_bar_no_lbl]);
        }
    }
    if visible_len(&line2) > width {
        let core_usage = match quota.selected.as_ref() {
            Some(w) => format!("Use {}", usage_value_str(cfg, w, false)),
            None => String::new(),
        };
        line2 = join_space(&[&format!("Ctx {ctx_pct}%"), &core_usage]);
    }
    if visible_len(&line2) > width {
        line2 = format!("{ctx_pct}%");
    }
    line2 = fit(&line2, width);

    let line3 = render_token_line(token_metrics, cfg, width, is_orch, role);
    if line3.is_empty() {
        format!("{line1}\n{line2}")
    } else {
        format!("{line1}\n{line2}\n{line3}")
    }
}

#[allow(clippy::too_many_arguments)]
fn render_single_line(
    payload: &Payload,
    cfg: &Config,
    width: usize,
    model_segment: &str,
    ctx_pct: i32,
    quota: &QuotaDisplay,
    st_label: &str,
    token_metrics: Option<&TokenMetrics>,
    raw_title: Option<&str>,
) -> String {
    let badge = colorize(model_segment, BLUE, cfg.color);
    let ctx = format!("Ctx {}", context_value(cfg, payload, ctx_pct));
    let tokens_raw = token_detail(payload);
    let tokens = if !tokens_raw.is_empty() && cfg.context_value == "percent" {
        colorize(&tokens_raw, MUTED, cfg.color)
    } else {
        String::new()
    };
    let usage = colorize(&usage_label(cfg, quota, false, false), MUTED, cfg.color);
    let usage_labeled = colorize(&usage_label(cfg, quota, false, true), MUTED, cfg.color);
    let fit_usage = |parts: &[&str]| -> Option<String> {
        let line = join_space(parts);
        if visible_len(&line) > width {
            return None;
        }
        if !cfg.show_quota_labels || usage.is_empty() {
            return Some(line);
        }
        let replaced: Vec<&str> = parts
            .iter()
            .map(|&p| if p == usage.as_str() { usage_labeled.as_str() } else { p })
            .collect();
        let labeled = join_space(&replaced);
        if visible_len(&labeled) <= width {
            Some(labeled)
        } else {
            Some(line)
        }
    };

    let state_text = if cfg.show_agent_state {
        colorize(st_label, state_color(st_label), cfg.color)
    } else {
        String::new()
    };
    let cost_text = render_cost(payload, cfg);
    let title_text = render_title(raw_title, cfg, None);
    let tp = token_parts(token_metrics, cfg);
    let bar = if cfg.show_progress_bar {
        progress_bar(ctx_pct, 10, cfg.color)
    } else {
        String::new()
    };

    if cfg.title_priority == TitlePriority::High && !title_text.is_empty() {
        let natural = visible_len(&title_text);
        let high_levels: &[(usize, &[&str], &[&str])] = &[
            (natural, &[&badge, &ctx, &tokens, &bar, &usage, &tp.single, &tp.speed], &[&state_text, &cost_text]),
            (18, &[&badge, &ctx, &tokens, &bar, &usage, &tp.single, &tp.speed], &[&state_text]),
            (18, &[&badge, &ctx, &tokens, &bar, &usage, &tp.single], &[&state_text]),
            (18, &[&badge, &ctx, &tokens, &bar, &usage], &[&state_text]),
            (18, &[&badge, &ctx, &bar, &usage], &[&state_text]),
            (12, &[&badge, &ctx, &usage], &[&state_text]),
        ];
        for &(min_cols, before, after) in high_levels {
            let mut combined: Vec<&str> = Vec::with_capacity(before.len() + after.len() + 1);
            combined.extend_from_slice(before);
            combined.extend_from_slice(after);
            let avail = width.saturating_sub(visible_len(&join_space(&combined)) + 2);
            if avail < min_cols.min(natural) {
                continue;
            }
            let cap = cfg.title_max_columns.min(avail);
            let t = render_title(raw_title, cfg, Some(cap));
            let mut full_parts = Vec::with_capacity(before.len() + after.len() + 1);
            full_parts.extend_from_slice(before);
            full_parts.push(&t);
            full_parts.extend_from_slice(after);
            if let Some(line) = fit_usage(&full_parts) {
                return line;
            }
        }
    }

    let pct_only = format!("{ctx_pct}%");
    let low_title = if cfg.title_priority == TitlePriority::High {
        ""
    } else {
        title_text.as_str()
    };
    let levels: &[&[&str]] = &[
        &[&badge, &ctx, &tokens, &bar, &usage, &tp.single, &tp.speed, low_title, &state_text, &cost_text],
        &[&badge, &ctx, &tokens, &bar, &usage, &tp.single, &tp.speed, &state_text, &cost_text],
        &[&badge, &ctx, &tokens, &bar, &usage, &tp.single, &state_text, &cost_text],
        &[&badge, &ctx, &tokens, &bar, &usage, &state_text, &cost_text],
        &[&badge, &ctx, &tokens, &bar, &usage, &state_text],
        &[&badge, &ctx, &bar, &usage, &state_text],
        &[&badge, &ctx, &usage, &state_text],
        &[&badge, &ctx, &state_text],
        &[&ctx, &state_text],
        &[&pct_only, st_label],
    ];
    for parts in levels {
        if let Some(line) = fit_usage(parts) {
            return line;
        }
    }
    fit(&format!("{ctx_pct}% {st_label}"), width)
}

fn render_token_line(
    metrics: Option<&TokenMetrics>,
    cfg: &Config,
    width: usize,
    is_orch: bool,
    role: &str,
) -> String {
    let tp = token_parts(metrics, cfg);
    let line = join_header(&[&tp.full, &tp.ttft, &tp.speed]);
    let model_name = if !line.is_empty() && cfg.show_model && is_orch {
        metrics
            .and_then(|m| m.model.as_deref())
            .map(|m| short_model_name(m, None))
            .unwrap_or_default()
    } else {
        String::new()
    };
    let role_label = if !role.is_empty() && !model_name.is_empty() {
        colorize(&format!("↳ {role} · {model_name}"), BLUE, cfg.color)
    } else {
        String::new()
    };
    let role_only = if !role_label.is_empty() {
        colorize(&format!("↳ {role}"), BLUE, cfg.color)
    } else {
        String::new()
    };
    let name_colored = colorize(&model_name, BLUE, cfg.color);

    let candidates = [
        if !role_label.is_empty() {
            join_header(&[&role_label, &line])
        } else {
            String::new()
        },
        if !role_only.is_empty() {
            join_header(&[&role_only, &line])
        } else {
            String::new()
        },
        join_header(&[&name_colored, &line]),
        line,
        join_header(&[&tp.short, &tp.ttft, &tp.speed]),
        join_header(&[&tp.short, &tp.speed]),
        tp.short,
        if !tp.bare.is_empty() {
            tp.bare
        } else {
            join_header(&[&tp.ttft, &tp.speed])
        },
        tp.speed,
    ];
    let non_empty: Vec<&str> = candidates
        .iter()
        .map(String::as_str)
        .filter(|s| !s.is_empty())
        .collect();
    for c in &non_empty {
        if visible_len(c) <= width {
            return (*c).to_string();
        }
    }
    non_empty
        .last()
        .map(|s| fit(s, width))
        .unwrap_or_default()
}

fn fit_title_with_parts(
    base: &[String],
    raw_title: Option<&str>,
    cfg: &Config,
    width: usize,
    trailing: &[&str],
    min_cols: usize,
) -> Option<String> {
    let natural = visible_len(&render_title(raw_title, cfg, None));
    if natural == 0 {
        return None;
    }
    let without = join_header_slices(base, trailing);
    let sep_len = if without.is_empty() { 0 } else { 3 };
    let avail = width.saturating_sub(visible_len(&without) + sep_len);
    if avail < min_cols.min(natural) {
        return None;
    }
    let cap = cfg.title_max_columns.min(avail);
    let rendered = render_title(raw_title, cfg, Some(cap));
    if rendered.is_empty() {
        return None;
    }
    let mut all_trailing = Vec::with_capacity(trailing.len() + 1);
    all_trailing.push(rendered.as_str());
    all_trailing.extend_from_slice(trailing);
    let candidate = join_header_slices(base, &all_trailing);
    if visible_len(&candidate) <= width {
        Some(candidate)
    } else {
        None
    }
}

fn join_space(parts: &[&str]) -> String {
    parts
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("  ")
}

fn join_header(parts: &[&str]) -> String {
    parts
        .iter()
        .copied()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" │ ")
}

fn join_header_slices(base: &[String], trailing: &[&str]) -> String {
    let mut out = Vec::with_capacity(base.len() + trailing.len());
    for s in base {
        if !s.is_empty() {
            out.push(s.as_str());
        }
    }
    for &s in trailing {
        if !s.is_empty() {
            out.push(s);
        }
    }
    out.join(" │ ")
}

fn fit(input: &str, width: usize) -> String {
    if width == 0 || visible_len(input) <= width {
        input.to_string()
    } else {
        truncate_columns(input, width)
    }
}
