use super::*;

fn record(day: &str, install: &str, version: &str, events: Value) -> Value {
    serde_json::json!({
        "received_at": format!("{}T12:00:00Z", day),
        "payload": {
            "channel": "stable",
            "installation_id": install,
            "session_id": format!("{}-s", install),
            "app_version": version,
            "os": "windows",
            "events": events,
        }
    })
}

fn day(s: &str) -> NaiveDate {
    NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
}

fn ts(s: &str) -> i64 {
    day(s).and_hms_opt(11, 0, 0).unwrap().and_utc().timestamp()
}

#[test]
fn summarises_usage_behaviour() {
    let since = day("2026-01-01");
    let screen = |screen: &str, next: &str, first: Value, pause: u64, dead: Value| {
        serde_json::json!({ "kind": "ui_screen", "ts": ts("2026-03-02"), "props": {
            "screen": screen, "next": next, "dwell_s": 10, "first_action_s": first,
            "longest_pause_s": pause, "back": 0, "clicks": { "btn-search": 1 }, "dead": dead,
        } })
    };
    let events = parse_record(
        &record(
            "2026-03-02",
            "a",
            "1.5.0",
            serde_json::json!([
                screen("source.search", "select", serde_json::json!(2), 5, serde_json::json!({ "header__subtitle": 2 })),
                screen("select", "exit", Value::Null, 45, serde_json::json!({})),
            ]),
        ),
        since,
        true,
    );
    let b = behaviour(&events);
    assert_eq!(b.funnel[0], ("Opened a source", 1));
    assert_eq!(b.funnel[1], ("Picked depots", 1));
    assert_eq!(b.funnel[2], ("Started a download", 0));
    let select = b.screens.iter().find(|r| r.screen == "select").unwrap();
    assert_eq!((select.no_action, select.long_pause), (1, 1));
    assert_eq!(b.dead[0].key, vec!["source.search".to_string(), "header__subtitle".to_string()]);
    assert_eq!(b.dead[0].count, 2);
    assert!(render(&events, day("2026-03-03"), 90).contains("Usage behaviour"));
}

#[test]
fn interrupted_jobs_are_matched_only_within_the_same_installation() {
    let since = day("2026-01-01");
    let mut events = Vec::new();
    for install in ["first", "second"] {
        events.extend(parse_record(&record("2026-03-02", install, "2.0.0", serde_json::json!([
            {"kind":"download_started", "props":{"job":"abc"}}
        ])), since, false));
    }
    events.extend(parse_record(&record("2026-03-03", "first", "2.0.1", serde_json::json!([
        {"kind":"download_interrupted", "props":{"job":"abc","step":"download"}}
    ])), since, false));
    let stats = versions(&events);
    assert_eq!(stats.iter().map(|(_, v)| v.interrupted).sum::<usize>(), 1);
    assert_eq!(stats.iter().map(|(_, v)| v.lost).sum::<usize>(), 1);
    assert_eq!(stats.iter().map(|(_, v)| v.failed).sum::<usize>(), 0);
}

#[test]
fn counts_outcomes_and_lost_downloads_per_version() {
    let since = day("2026-01-01");
    let mut events = parse_record(
        &record(
            "2026-03-02",
            "a",
            "1.5.0",
            serde_json::json!([
                { "kind": "download_started", "ts": ts("2026-03-02"), "props": { "job": "1" } },
                { "kind": "download_completed", "ts": ts("2026-03-02"), "props": { "job": "1", "outcome": "complete" } },
                { "kind": "download_started", "ts": ts("2026-03-02"), "props": { "job": "2" } },
            ]),
        ),
        since,
        false,
    );
    events.extend(parse_record(
        &record(
            "2026-03-03",
            "b",
            "1.5.0",
            serde_json::json!([
                { "kind": "download_completed", "ts": ts("2026-03-03"), "props": { "outcome": "failed", "fail_stage": "depot_key" } },
                { "kind": "download_completed", "ts": ts("2026-03-03"), "props": { "success": true } }
            ]),
        ),
        since,
        false,
    ));
    let list = versions(&events);
    let (v, s) = &list[0];
    assert_eq!(v, "1.5.0");
    assert_eq!((s.started, s.complete, s.failed, s.lost, s.installs), (2, 2, 1, 1, 2));
    assert_eq!(s.success_rate(), Some(2.0 / 3.0));
}

#[test]
fn dev_builds_are_left_out_unless_asked() {
    let mut r = record("2026-03-02", "a", "1.5.0", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-02") }]));
    r["payload"]["channel"] = serde_json::json!("dev-local");
    assert!(parse_record(&r, day("2026-01-01"), false).is_empty());
    assert_eq!(parse_record(&r, day("2026-01-01"), true).len(), 1);
}

#[test]
fn daily_active_is_an_average_over_thirty_days() {
    let events: Vec<Ev> = (1..=30)
        .flat_map(|i| {
            let d = day("2026-04-01") - Duration::days(i);
            parse_record(
                &record(&d.to_string(), if i % 2 == 0 { "a" } else { "b" }, "1.5.0", serde_json::json!([{ "kind": "app_start", "ts": d.and_hms_opt(1, 0, 0).unwrap().and_utc().timestamp() }])),
                day("2026-01-01"),
                false,
            )
        })
        .collect();
    let act = activity(&events, day("2026-04-01"));
    assert!((act.dau - 1.0).abs() < 1e-9);
    assert!((act.wau - 2.0).abs() < 0.3);
}

#[test]
fn languages_count_the_newest_locale_per_install() {
    let mut a = record("2026-03-02", "a", "1.5.1", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-02"), "props": { "settings": { "game_language": "german" } } }]));
    a["payload"]["locale"] = serde_json::json!("de");
    let mut b = record("2026-03-03", "b", "1.5.1", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-03") }]));
    b["payload"]["locale"] = serde_json::json!("en");
    let old = record("2026-03-01", "c", "1.4.3", serde_json::json!([{ "kind": "app_start", "ts": ts("2026-03-01") }]));
    let mut events = parse_record(&a, day("2026-01-01"), false);
    events.extend(parse_record(&b, day("2026-01-01"), false));
    events.extend(parse_record(&old, day("2026-01-01"), false));
    let html = render(&events, day("2026-03-10"), 30);
    let section = &html[html.find("<h2>Languages").unwrap()..html.find("<h2>Platforms").unwrap()];
    assert!(section.contains("<td>de</td>"));
    assert!(section.contains("<td>en</td>"));
    assert!(section.contains("<td>german</td>"));
    assert!(!section.contains("<td>unknown</td>"));
}

#[test]
fn sessions_use_heartbeats_and_fall_back_to_event_span() {
    let start = ts("2026-03-02");
    let mut tui = record("2026-03-02", "a", "1.5.1", serde_json::json!([
        { "kind": "app_start", "ts": start },
        { "kind": "heartbeat", "ts": start + 900, "props": { "uptime_min": 15, "active_min": 5, "downloading": true } },
        { "kind": "session_end", "ts": start + 1800, "props": { "uptime_min": 30, "active_min": 10 } },
    ]));
    tui["payload"]["frontend"] = serde_json::json!("tui");
    let old = record("2026-03-02", "b", "1.4.3", serde_json::json!([
        { "kind": "app_start", "ts": start },
        { "kind": "search_performed", "ts": start + 600 },
    ]));
    let mut events = parse_record(&tui, day("2026-01-01"), false);
    events.extend(parse_record(&old, day("2026-01-01"), false));
    let stats = sessions(&events);
    let tui = stats.iter().find(|s| s.frontend == "TUI").unwrap();
    assert_eq!(tui.avg_min, 30.0);
    assert_eq!(tui.avg_active_min, Some(10.0));
    assert!((tui.background_share.unwrap() - 2.0 / 3.0).abs() < 1e-9);
    assert_eq!(tui.downloading_share, 1.0);
    let gui = stats.iter().find(|s| s.frontend == "GUI").unwrap();
    assert_eq!((gui.measured, gui.avg_min), (0, 10.0));
    let all = stats.iter().find(|s| s.frontend == "All").unwrap();
    assert_eq!(all.sessions, 2);
}

#[test]
fn feature_usage_splits_by_frontend_and_lists_unused_features() {
    let mut cli = record("2026-03-02", "a", "1.5.1", serde_json::json!([
        { "kind": "cli_command", "ts": ts("2026-03-02"), "props": { "command": "download" } },
        { "kind": "settings_saved", "ts": ts("2026-03-02"), "props": { "keys": ["proxy", "max_retries"] } },
        { "kind": "game_data_written", "ts": ts("2026-03-02"), "props": { "source": "keyless", "media": "images", "notes": ["needsKey", "leaderboardsFailed"] } },
        { "kind": "controller_applied", "ts": ts("2026-03-02"), "props": { "source": "steam", "sets": "2-5", "glyphs": true, "variant": "experimental", "steam_input": false, "notes": ["none"] } },
    ]));
    cli["payload"]["frontend"] = serde_json::json!("cli");
    cli["payload"]["package"] = serde_json::json!("docker");
    let events = parse_record(&cli, day("2026-01-01"), false);
    let usage = feature_usage(&events);
    let row = usage.iter().find(|r| r.feature == "CLI command").unwrap();
    assert_eq!((row.detail.as_str(), row.count, row.by_frontend), ("download", 1, [0, 0, 1]));
    assert!(usage.iter().any(|r| r.feature == "Settings changed" && r.detail == "proxy"));
    assert!(usage.iter().any(|r| r.feature == "Steamless" && r.count == 0));
    assert!(usage.iter().any(|r| r.feature == "Controller layout" && r.detail == "steam"));
    assert!(usage.iter().any(|r| r.feature == "Controller: button icons" && r.detail == "true"));
    assert!(usage.iter().any(|r| r.feature == "Game data: media" && r.detail == "images"));
    let problems: Vec<&str> = usage.iter().filter(|r| r.feature == "Game data: problems").map(|r| r.detail.as_str()).collect();
    assert_eq!(problems.len(), 2);
    assert!(problems.contains(&"needsKey") && problems.contains(&"leaderboardsFailed"));
    let fronts = frontends(&events, day("2026-03-05"));
    assert_eq!(fronts.iter().find(|f| f.name.starts_with("Docker")).unwrap().installs, 1);
}

#[test]
fn report_keeps_legacy_results_and_separates_confirmation_requests() {
    let events = parse_record(&record("2026-03-02", "a", "2.0.1", serde_json::json!([
        {"kind":"library_added","props":{"ok":false}},
        {"kind":"library_added","props":{"ok":true}},
        {"kind":"library_added","props":{"outcome":"needs_confirmation"}},
        {"kind":"patch_applied","props":{"fail_stage":"command","fail_class":"cache_write_failed"}},
        {"kind":"download_completed","props":{"outcome":"partial","keyless":"3-4","fail_stage":"depot_key"}}
    ])), day("2026-01-01"), false);
    let results = group(&events, "library_added", |_| true, &["$library_outcome"]);
    assert_eq!(results.len(), 3);
    assert!(results.iter().all(|row| row.count == 1));
    let html = render(&events, day("2026-03-10"), 30);
    for label in ["needs_confirmation", "cache_write_failed", "3-4", "depot_key"] {
        assert!(html.contains(label), "{label}");
    }
}

#[test]
fn render_escapes_reported_text() {
    let events = parse_record(
        &record(
            "2026-03-02",
            "a",
            "1.5.0",
            serde_json::json!([{ "kind": "crash", "ts": ts("2026-03-02"), "props": { "source": "js", "location": "app.js:1", "message": "<script>" } }]),
        ),
        day("2026-01-01"),
        false,
    );
    let html = render(&events, day("2026-03-10"), 30);
    assert!(html.contains("&lt;script&gt;"));
    assert!(!html.contains("<script>"));
}

#[test]
fn separates_signal_cancellations_from_abandonment_and_groups_import_and_update_failures() {
    let when = day("2026-03-02");
    let events = parse_record(&record("2026-03-02", "one", "2.0.2", serde_json::json!([
        {"kind":"download_started","props":{"job":"a"}},
        {"kind":"download_completed","props":{"job":"a","outcome":"cancelled","via":"interrupt","keep_files":true}},
        {"kind":"download_started","props":{"job":"b"}},
        {"kind":"download_abandoned","props":{"job":"b","via":"quit","last_stage":"starting"}},
        {"kind":"emu_profile","props":{"action":"set","asset":"friend","format":"mp3","ok":false,"fail_class":"output_too_large"}},
        {"kind":"update_checked","props":{"failed":true,"fail_class":"rate_limited"}}
    ])), when, false);
    let list = versions(&events);
    let stats = &list[0].1;
    assert_eq!((stats.lost, stats.cancelled, stats.failed), (0, 1, 0));
    let html = render(&events, when, 1);
    for value in ["interrupt", "starting", "mp3", "output_too_large", "rate_limited"] {
        assert!(html.contains(value), "{value}");
    }
}

#[test]
fn matches_late_starts_and_ignores_duplicate_results_and_unkeyed_legacy_events() {
    let when = day("2026-03-02");
    let events = parse_record(&record("2026-03-02", "one", "2.0.2", serde_json::json!([
        {"kind":"download_completed","props":{"job":"a","outcome":"complete"}},
        {"kind":"download_started","props":{"job":"a"}},
        {"kind":"download_started","props":{"job":"a"}},
        {"kind":"download_completed","props":{"job":"a","outcome":"complete"}},
        {"kind":"download_abandoned","props":{"job":"b","via":"signal"}},
        {"kind":"download_completed","props":{"outcome":"cancelled"}}
    ])), when, false);
    let list = versions(&events);
    let stats = &list[0].1;
    assert_eq!((stats.started, stats.complete, stats.cancelled), (1, 1, 1));
    assert_eq!((stats.missing_start, stats.lost), (1, 0));
}

#[test]
fn separates_recovered_and_unattributed_panics_from_crashes() {
    let when = day("2026-03-02");
    let events = parse_record(&record("2026-03-02", "one", "2.0.3", serde_json::json!([
        {"kind":"crash"},
        {"kind":"worker_panic"},
        {"kind":"legacy_panic"},
        {"kind":"renderer_recovered"}
    ])), when, false);
    assert_eq!(versions(&events)[0].1.crashes, 1);
    let html = render(&events, when, 1);
    for title in ["Renderer recoveries", "Background task panics", "Panics with unknown origin"] {
        assert!(html.contains(title), "{title}");
    }
}

#[test]
fn download_report_separates_measured_stalls_and_optional_feedback() {
    let when = day("2026-03-02");
    let events = parse_record(&record("2026-03-02", "one", "2.0.3", serde_json::json!([
        {"kind":"download_completed","props":{"outcome":"cancelled","cancel_reason":"selection","network_mib_s":"0.25-1","chunk_retries":"3-4","network_stalls":"1","network_idle_max":"10-15s","depot_progress":"25-49","speed_limited":true}},
        {"kind":"download_completed","props":{"outcome":"complete","cancel_reason":"invalid_example"}},
        {"kind":"download_completed","props":{"outcome":"cancelled"}}
    ])), when, false);
    let html = render(&events, when, 1);
    for value in ["Voluntary cancellation feedback", "selection", "0.25-1", "3-4", "10-15s", "25-49"] {
        assert!(html.contains(value), "{value}");
    }
    assert!(!html.contains("invalid_example"));
    assert_eq!(versions(&events)[0].1.cancelled, 2);
}
