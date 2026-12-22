use agy_hud_rs::config::{is_nested, load_config};
use agy_hud_rs::doctor::{collect_doctor_report, format_doctor_report};
use agy_hud_rs::quota::cache::{load_cache, quota_cache_path};
use agy_hud_rs::quota::refresh::{maybe_spawn_background_refresh, refresh_quota};
use agy_hud_rs::stdin::read_stdin_json;
use agy_hud_rs::title::{
    clear_custom_title, get_custom_title, list_custom_titles, set_custom_title, titles_dir,
};
use agy_hud_rs::{STDIN_TIMEOUT_MS, VERSION, render_statusline_payload};
use std::env;
use std::process::ExitCode;

fn print_usage() {
    eprintln!(
        "usage: agy-hud-rs [statusline | quota refresh [--background] | title <set|get|clear|list> | doctor [--json] | version]"
    );
}

fn main() -> ExitCode {
    if is_nested() {
        return ExitCode::SUCCESS;
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("statusline");

    match cmd {
        "statusline" => run_statusline(),
        "quota" => run_quota(&args[1..]),
        "title" => run_title(&args[1..]),
        "doctor" => run_doctor(&args[1..]),
        "version" | "--version" | "-v" => {
            println!("agy-hud-rs {VERSION}");
            ExitCode::SUCCESS
        }
        "help" | "--help" | "-h" => {
            print_usage();
            ExitCode::SUCCESS
        }
        _ => {
            print_usage();
            ExitCode::from(1)
        }
    }
}

fn run_statusline() -> ExitCode {
    let cfg = load_config();
    let Some(raw) = read_stdin_json(STDIN_TIMEOUT_MS) else {
        if cfg.debug {
            eprintln!("agy-hud-rs: no valid JSON object on stdin");
        }
        println!("agy-hud-rs");
        return ExitCode::SUCCESS;
    };

    let cache_path = quota_cache_path();
    let cache = cache_path.as_deref().and_then(load_cache);
    let (rendered, payload_opt) = render_statusline_payload(&raw, &cfg, cache.as_ref());
    println!("{rendered}");

    if let Some(ref cpath) = cache_path {
        let is_active = payload_opt
            .as_ref()
            .and_then(|p| p.agent_state.as_deref())
            .map(|s| !s.is_empty() && !s.eq_ignore_ascii_case("idle"))
            .unwrap_or(false);
        maybe_spawn_background_refresh(cpath, is_active);
    }

    ExitCode::SUCCESS
}

fn run_quota(args: &[String]) -> ExitCode {
    let sub = args.first().map(String::as_str).unwrap_or("");
    if sub != "refresh" {
        eprintln!("usage: agy-hud-rs quota refresh [--background]");
        return ExitCode::from(1);
    }
    let background = args.iter().any(|a| a == "--background");
    let Some(cpath) = quota_cache_path() else {
        if !background {
            eprintln!("agy-hud-rs: could not determine quota cache path");
        }
        return ExitCode::from(1);
    };
    match refresh_quota(&cpath) {
        Ok(cache) => {
            if !background {
                println!(
                    "Quota refreshed ({} buckets) -> {}",
                    cache.quota.len(),
                    cpath.display()
                );
            }
            ExitCode::SUCCESS
        }
        Err(msg) => {
            if !background {
                eprintln!("{msg}");
            }
            ExitCode::from(1)
        }
    }
}

fn parse_title_id(args: &[String]) -> (Option<String>, Vec<String>) {
    let mut id = None;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--id" && i + 1 < args.len() {
            id = Some(args[i + 1].clone());
            i += 2;
        } else if let Some(v) = args[i].strip_prefix("--id=") {
            id = Some(v.to_string());
            i += 1;
        } else {
            rest.push(args[i].clone());
            i += 1;
        }
    }
    if id.is_none() {
        id = env::var("ANTIGRAVITY_CONVERSATION_ID")
            .ok()
            .filter(|s| !s.is_empty());
    }
    (id, rest)
}

fn run_title(args: &[String]) -> ExitCode {
    let Some(dir) = titles_dir() else {
        eprintln!("agy-hud-rs: could not determine titles directory");
        return ExitCode::from(1);
    };
    let sub = args.first().map(String::as_str).unwrap_or("");
    let (id_opt, rest) = parse_title_id(&args[1..args.len()]);

    match sub {
        "set" => {
            let Some(id) = id_opt else {
                eprintln!("agy-hud-rs: missing conversation ID (pass --id <id>)");
                return ExitCode::from(1);
            };
            let text = rest.join(" ");
            match set_custom_title(&id, &text, &dir) {
                Ok(clean) => {
                    println!("{clean}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("agy-hud-rs: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "get" => {
            let Some(id) = id_opt else {
                eprintln!("agy-hud-rs: missing conversation ID (pass --id <id>)");
                return ExitCode::from(1);
            };
            match get_custom_title(&id, &dir) {
                Ok(t) => {
                    if !t.is_empty() {
                        println!("{t}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("agy-hud-rs: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "clear" => {
            let Some(id) = id_opt else {
                eprintln!("agy-hud-rs: missing conversation ID (pass --id <id>)");
                return ExitCode::from(1);
            };
            match clear_custom_title(&id, &dir) {
                Ok(_) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("agy-hud-rs: {e}");
                    ExitCode::from(1)
                }
            }
        }
        "list" => match list_custom_titles(&dir) {
            Ok(items) => {
                for (id, t) in items {
                    println!("{id}\t{t}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("agy-hud-rs: {e}");
                ExitCode::from(1)
            }
        },
        _ => {
            eprintln!("usage: agy-hud-rs title <set|get|clear|list> [--id <id>] [text]");
            ExitCode::from(1)
        }
    }
}

fn run_doctor(args: &[String]) -> ExitCode {
    let as_json = args.iter().any(|a| a == "--json");
    let report = collect_doctor_report(VERSION);
    if as_json {
        match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("agy-hud-rs: {e}");
                return ExitCode::from(1);
            }
        }
    } else {
        print!("{}", format_doctor_report(&report));
    }
    ExitCode::SUCCESS
}
