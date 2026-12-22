use agy_hud_rs::config::{Config, TitlePriority};
use agy_hud_rs::orchestrator::OrchestratorConfig;
use agy_hud_rs::quota::parse_rfc3339_ms;
use agy_hud_rs::render::ansi::{strip_ansi, visible_len};
use agy_hud_rs::render::{Payload, RenderOptions, render};
use agy_hud_rs::tokens::TokenMetrics;

const SAMPLE_1_5_14: &str = r#"{
  "cwd": "/tmp/demo-project",
  "version": "1.5.14",
  "model": {
    "id": "Gemini 4 Neon (High)",
    "display_name": "Gemini 4 Neon (High)",
    "effort": "high"
  },
  "context_window": {
    "total_input_tokens": 125000,
    "total_output_tokens": 15000,
    "context_window_size": 1000000,
    "used_percentage": 12.5
  },
  "quota": {
    "gemini-5h": {
      "remaining_fraction": 0.82,
      "reset_time": "2026-11-21T18:48:23Z",
      "reset_in_seconds": 6720
    },
    "gemini-weekly": {
      "remaining_fraction": 0.13,
      "reset_time": "2026-11-28T08:48:23Z",
      "reset_in_seconds": 421200
    }
  },
  "agent_state": "idle",
  "cycle_mode": "auto",
  "plan_tier": "Google AI Ultra",
  "cost": {
    "total_usd": 0.42,
    "estimated": true
  },
  "terminal_width": 140
}"#;

#[test]
fn test_render_multiline_full_and_token_line() {
    let payload: Payload = serde_json::from_str(SAMPLE_1_5_14).unwrap();
    let mut cfg = Config::default();
    cfg.color = false;
    cfg.show_icons = false;
    cfg.context_value = "both".to_string();
    cfg.show_tokens = true;
    cfg.show_token_speed = true;
    cfg.show_quota_labels = true;

    let metrics = TokenMetrics {
        input_tokens: 95_000,
        output_tokens: 19_000,
        cache_hit_ratio: Some(0.96),
        ttft_seconds: Some(3.9),
        tokens_per_second: Some(104.2),
        model: Some("4 Neon High".to_string()),
    };

    let now = parse_rfc3339_ms("2026-11-21T16:56:00Z").unwrap();
    let out = render(
        &payload,
        &RenderOptions {
            config: &cfg,
            quota: None,
            token_metrics: Some(&metrics),
            git_branch: "main",
            resolved_title: None,
            orchestrator: None,
            now_ms: Some(now),
        },
    );

    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 3, "expected 3 lines, got:\n{out}");
    assert!(lines[0].contains("4 Neon High | Ultra | Auto"));
    assert!(lines[0].contains("demo-project"));
    assert!(lines[0].contains("main"));
    assert!(lines[0].contains("~$0.42"));
    assert!(lines[1].contains("Context"));
    assert!(lines[1].contains("13% (125k/1M)"));
    assert!(lines[1].contains("5h "));
    assert!(lines[1].contains("7d "));
    assert!(lines[2].contains("Tokens 114k [in 95k (96% cached) · out 19k]"));
    assert!(lines[2].contains("TTFT 3.9s"));
    assert!(lines[2].contains("104 tok/s"));
}

#[test]
fn test_render_orchestrator_badge_and_role() {
    let payload: Payload = serde_json::from_str(
        r#"{
          "cwd": "/tmp/app",
          "model": { "id": "Orchestrator (Neon)", "display_name": "Orchestrator (Neon)" },
          "plan_tier": "Pro",
          "agent_state": "working",
          "terminal_width": 120
        }"#,
    )
    .unwrap();
    let mut cfg = Config::default();
    cfg.color = false;
    cfg.show_icons = false;
    cfg.show_tokens = true;

    let orch = OrchestratorConfig {
        planner: Some("Gemini 4 Neon (Low)".to_string()),
        executor: Some("gemini-4-hydrogen-high".to_string()),
    };
    let metrics = TokenMetrics {
        input_tokens: 10_000,
        output_tokens: 2_000,
        cache_hit_ratio: Some(0.8),
        ttft_seconds: None,
        tokens_per_second: None,
        model: Some("4 Hydrogen High".to_string()),
    };

    let out = render(
        &payload,
        &RenderOptions {
            config: &cfg,
            quota: None,
            token_metrics: Some(&metrics),
            git_branch: "dev",
            resolved_title: None,
            orchestrator: Some(&orch),
            now_ms: Some(0),
        },
    );
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines[0].contains("Orch (Neon/Hydro)"), "line1: {}", lines[0]);
    assert!(lines[2].contains("↳ Exec · 4 Hydrogen High"), "line3: {}", lines[2]);
}

#[test]
fn test_render_narrow_high_priority_cjk_title() {
    let mut payload: Payload = serde_json::from_str(SAMPLE_1_5_14).unwrap();
    payload.terminal_width = Some(52);
    let mut cfg = Config::default();
    cfg.color = false;
    cfg.show_icons = false;
    cfg.show_title = true;
    cfg.title_priority = TitlePriority::High;
    cfg.title_max_columns = 20;

    let out = render(
        &payload,
        &RenderOptions {
            config: &cfg,
            quota: None,
            token_metrics: None,
            git_branch: "feat/long-branch-name",
            resolved_title: Some("重构状态栏插件实现极速渲染"),
            orchestrator: None,
            now_ms: Some(parse_rfc3339_ms("2026-11-21T16:56:00Z").unwrap()),
        },
    );
    for line in out.lines() {
        assert!(
            visible_len(&strip_ansi(line)) <= 52,
            "line exceeded width 52 ({}): {}",
            visible_len(line),
            line
        );
    }
    assert!(out.contains("重构"), "high-priority title should stay visible: {out}");
}

#[test]
fn test_render_single_line_and_1_5_30_compaction_suffix() {
    let mut payload: Payload = serde_json::from_str(SAMPLE_1_5_14).unwrap();
    payload.version = Some("1.5.30".to_string());
    payload.context_window.as_mut().unwrap().used_percentage = Some(50.0);
    payload.context_window.as_mut().unwrap().total_input_tokens = Some(400_000.0);
    let mut cfg = Config::default();
    cfg.color = false;
    cfg.show_icons = false;
    cfg.multiline = false;
    cfg.context_value = "both".to_string();

    let out = render(
        &payload,
        &RenderOptions {
            config: &cfg,
            quota: None,
            token_metrics: None,
            git_branch: "main",
            resolved_title: None,
            orchestrator: None,
            now_ms: Some(parse_rfc3339_ms("2026-11-21T16:56:00Z").unwrap()),
        },
    );
    assert_eq!(out.lines().count(), 1);
    assert!(out.contains("50% (400k/1M raw)"), "got: {out}");
}
