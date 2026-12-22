pub mod config;
pub mod doctor;
pub mod git;
pub mod orchestrator;
pub mod quota;
pub mod render;
pub mod stdin;
pub mod title;
pub mod tokens;

use crate::config::{Config, TitleSource, homedir};
use crate::git::{git_branch, sanitized_branch};
use crate::orchestrator::{is_orchestrator, read_orchestrator_settings};
use crate::quota::QuotaCache;
use crate::render::{Payload, RenderOptions, render};
use crate::title::{get_custom_title, read_first_user_prompt, resolve_title, sanitize_title_text, titles_dir};
use crate::tokens::collect_token_metrics;
use std::env;
use std::path::Path;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const STDIN_TIMEOUT_MS: u64 = 1000;

/// Renders a single status-line JSON payload with the given config and optional cache.
pub fn render_statusline_payload(
    input: &str,
    cfg: &Config,
    cache: Option<&QuotaCache>,
) -> (String, Option<Payload>) {
    if input.trim().is_empty() {
        return ("agy-hud-rs".to_string(), None);
    }
    let Ok(payload) = serde_json::from_str::<Payload>(input) else {
        return ("agy-hud-rs".to_string(), None);
    };

    let branch = if cfg.show_git_branch {
        let mut b = git_branch_from_payload(&payload);
        if b.is_empty()
            && let Some(vb) = payload.vcs.as_ref().and_then(|v| v.branch.as_deref())
        {
            b = sanitized_branch(vb);
        }
        if b.is_empty()
            && let Ok(env_b) = env::var("AGY_HUD_RS_GIT_BRANCH")
        {
            b = sanitized_branch(&env_b);
        }
        b
    } else {
        String::new()
    };

    let home = homedir();
    let resolved_title = if cfg.show_title {
        let env_title = env::var("AGY_HUD_RS_TITLE")
            .map(|s| sanitize_title_text(&s))
            .unwrap_or_default();
        let mut custom_title = String::new();
        if env_title.is_empty()
            && let Some(cid) = payload.conversation_id.as_deref()
            && let Some(tdir) = titles_dir()
        {
            custom_title = get_custom_title(cid, &tdir).unwrap_or_default();
        }
        let needs_prompt = env_title.is_empty()
            && custom_title.is_empty()
            && cfg.title_source != TitleSource::Title
            && (cfg.title_source != TitleSource::Auto
                || payload
                    .conversation_title
                    .as_deref()
                    .map(sanitize_title_text)
                    .unwrap_or_default()
                    .is_empty());
        let first_prompt = if needs_prompt && let Some(cid) = payload.conversation_id.as_deref() {
            read_first_user_prompt(cid, home.as_deref(), None)
        } else {
            String::new()
        };
        Some(resolve_title(
            payload.conversation_title.as_deref(),
            &first_prompt,
            &custom_title,
            &env_title,
            cfg.title_source,
        ))
    } else {
        None
    };

    let token_metrics = if cfg.show_tokens || cfg.show_token_speed {
        collect_token_metrics(
            payload.conversation_id.as_deref(),
            cfg.show_tokens,
            cfg.show_token_speed,
            home.as_deref(),
            None,
        )
    } else {
        None
    };

    let orchestrator = if cfg.show_model
        && is_orchestrator(
            payload.model.as_ref().and_then(|m| m.display_name.as_deref()),
            payload.model.as_ref().and_then(|m| m.id.as_deref()),
        )
    {
        home.as_deref().and_then(read_orchestrator_settings)
    } else {
        None
    };

    let rendered = render(
        &payload,
        &RenderOptions {
            config: cfg,
            quota: cache,
            token_metrics: token_metrics.as_ref(),
            git_branch: &branch,
            resolved_title: resolved_title.as_deref(),
            orchestrator: orchestrator.as_ref(),
            now_ms: None,
        },
    );
    (rendered, Some(payload))
}

fn git_branch_from_payload(payload: &Payload) -> String {
    let candidates = [
        payload.workspace.as_ref().and_then(|w| w.current_dir.as_deref()),
        payload.cwd.as_deref(),
        payload.vcs.as_ref().and_then(|v| v.root.as_deref()),
        payload.workspace.as_ref().and_then(|w| w.project_dir.as_deref()),
    ];
    for c in candidates.into_iter().flatten() {
        let trimmed = c.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_dir() {
            let found = git_branch(trimmed);
            if !found.is_empty() {
                return found;
            }
        }
    }
    String::new()
}
