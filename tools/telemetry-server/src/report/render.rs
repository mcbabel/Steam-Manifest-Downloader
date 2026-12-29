use super::*;

fn render_behaviour(out: &mut String, events: &[Ev]) {
    let b = behaviour(events);
    out.push_str("<h2>Usage behaviour</h2><p class=\"muted\">From installs that allowed usage behaviour. One record per visited screen: time spent, time to the first action, the longest pause, and what was clicked there. Controls appear by their internal id or class.</p>");
    if b.screens.is_empty() {
        out.push_str("<p class=\"muted\">No usage behaviour in this period.</p>");
        return;
    }
    out.push_str("<h3>Funnel per session</h3>");
    let top = b.funnel.first().map_or(0, |f| f.1);
    let rows: Vec<Vec<String>> = b
        .funnel
        .iter()
        .map(|(label, n)| vec![esc(label), format!("{} {}", n, bar(*n, top)), pct(*n, top)])
        .collect();
    table(out, &["Stage", "Sessions", "Of first stage"], &rows);

    out.push_str("<h3>Screens</h3><p class=\"muted\">Left without acting: visits with no click or key at all. Long pause: at least 30 seconds without input, a hint that something is unclear. Back: the next screen was an earlier step.</p>");
    let rows: Vec<Vec<String>> = b
        .screens
        .iter()
        .map(|r| {
            vec![
                format!("<code>{}</code>", esc(&r.screen)),
                esc(&r.frontend),
                r.visits.to_string(),
                r.installs.to_string(),
                format!("{} s", r.median_dwell),
                r.median_first_action.map_or("-".into(), |f| format!("{} s", f)),
                format!("{} ({})", r.no_action, pct(r.no_action, r.visits)),
                format!("{} ({})", r.long_pause, pct(r.long_pause, r.visits)),
                format!("{} ({})", r.back, pct(r.back, r.visits)),
            ]
        })
        .collect();
    table(out, &["Screen", "Frontend", "Visits", "Installs", "Median time", "First action", "Left without acting", "Long pause", "Back"], &rows);

    for (title, hint, head, list) in [
        ("Clicks on things that are not clickable", "Often a sign that something looks clickable or that people look for help there.", "Area", &b.dead),
        ("Rapid repeated clicks", "Three or more clicks on the same thing within a moment, usually because nothing seemed to happen.", "Target", &b.rage),
        ("Keys without a function", "Terminal interface: keys pressed on a screen where they do nothing.", "Key", &b.keys),
        ("Hovered hints", "Tooltips people stopped on for a moment.", "Element", &b.hovers),
        ("Paths", "Which screen people went to next.", "Next", &b.paths),
        ("Most used controls", "Clicked controls and terminal actions per screen.", "Control", &b.clicks),
    ] {
        let _ = write!(out, "<h3>{}</h3><p class=\"muted\">{}</p>", esc(title), esc(hint));
        table(out, &["Screen", head, "Count", "Installs"], &counted_rows(list));
    }
}

pub fn render(events: &[Ev], today: NaiveDate, days: i64) -> String {
    let act = activity(events, today);
    let vers = versions(events);
    let mut out = String::new();
    let _ = write!(
        out,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>SMD telemetry report</title><style>{}</style></head><body><main>",
        CSS
    );
    let _ = write!(
        out,
        "<h1>SMD telemetry report</h1><p class=\"muted\">Last {} days up to {} · {} events · {} installs · {} sessions</p>",
        days,
        today,
        events.len(),
        act.installs,
        act.sessions
    );

    out.push_str("<section class=\"cards\">");
    for (label, value) in [
        ("Daily active (30 day avg)", format!("{:.1}", act.dau)),
        ("Weekly active (30 day avg)", format!("{:.1}", act.wau)),
        (
            "Monthly active (latest)",
            act.months.last().map_or("-".into(), |m| m.1.to_string()),
        ),
    ] {
        let _ = write!(out, "<div class=\"card\"><b>{}</b><span>{}</span></div>", esc(&value), esc(label));
    }
    out.push_str("</section>");

    out.push_str("<h2>Monthly active installs</h2>");
    let max = act.months.iter().map(|m| m.1).max().unwrap_or(0);
    let rows: Vec<Vec<String>> = act
        .months
        .iter()
        .map(|(m, n)| vec![esc(m), format!("{} {}", n, bar(*n, max))])
        .collect();
    table(&mut out, &["Month", "Installs"], &rows);

    out.push_str("<h2>Frontends</h2><p class=\"muted\">Installs per frontend in the period, and how many were active in the last 7 and 30 days. The CLI only reports when statistics were switched on with <code>smd telemetry on</code> or <code>SMD_TELEMETRY=on</code>.</p>");
    let rows: Vec<Vec<String>> = frontends(events, today)
        .into_iter()
        .map(|f| vec![esc(&f.name), f.installs.to_string(), f.active_7d.to_string(), f.active_30d.to_string(), f.sessions.to_string(), f.downloads.to_string()])
        .collect();
    table(&mut out, &["Frontend", "Installs", "Active 7d", "Active 30d", "Sessions", "Downloads"], &rows);

    out.push_str("<h2>Time in the app</h2><p class=\"muted\">Session length comes from heartbeats and session ends where the app sends them, otherwise from the first and last event of the session, which undercounts. Background is the share of open time while the window was not in front. Sessions with a download count a download that ran during the session.</p>");
    let stats = sessions(events);
    let rows: Vec<Vec<String>> = stats
        .iter()
        .map(|s| {
            vec![
                esc(&s.frontend),
                s.sessions.to_string(),
                format!("{} ({})", s.measured, pct(s.measured, s.sessions)),
                minutes(s.avg_min),
                minutes(s.median_min),
                minutes(s.p90_min),
                s.avg_active_min.map_or("-".into(), minutes),
                s.background_share.map_or("-".into(), |b| format!("{:.0}%", b * 100.0)),
                format!("{:.0}%", s.downloading_share * 100.0),
            ]
        })
        .collect();
    table(&mut out, &["Frontend", "Sessions", "Measured", "Average", "Median", "90th pct", "Avg in front", "Background", "With download"], &rows);
    if let Some(all) = stats.iter().find(|s| s.frontend == "All") {
        let max = all.buckets.iter().map(|b| b.1).max().unwrap_or(0);
        let rows: Vec<Vec<String>> = all
            .buckets
            .iter()
            .map(|(label, n)| vec![esc(label), format!("{} {}", n, bar(*n, max)), pct(*n, all.sessions)])
            .collect();
        out.push_str("<h3>Session length, all frontends</h3>");
        table(&mut out, &["Length", "Sessions", "Share"], &rows);
    }

    out.push_str("<h2>Versions</h2><p class=\"muted\">Success counts complete downloads against complete, partial and failed ones. No end and No start count jobs with only one side of the download recorded in this period. A job may still be running or may have started before the period. Interrupted counts unfinished downloads detected at a later launch.</p>");
    let rows: Vec<Vec<String>> = vers
        .iter()
        .map(|(v, s)| {
            vec![
                esc(v),
                s.installs.to_string(),
                s.started.to_string(),
                s.complete.to_string(),
                s.partial.to_string(),
                s.failed.to_string(),
                s.cancelled.to_string(),
                s.success_rate().map_or("-".into(), |r| format!("{:.0}%", r * 100.0)),
                s.lost.to_string(),
                s.missing_start.to_string(),
                s.interrupted.to_string(),
                s.crashes.to_string(),
            ]
        })
        .collect();
    table(
        &mut out,
        &["Version", "Installs", "Started", "Complete", "Partial", "Failed", "Cancelled", "Success", "No end", "No start", "Interrupted", "Crashes"],
        &rows,
    );

    out.push_str("<h2>Native download throughput</h2>");
    out.push_str("<p class=\"muted\">Newly downloaded, uncompressed MiB per second over the entire pipeline, including verification and pauses. Only successful jobs of at least 16 MiB and two seconds with no speed limit at start or finish qualify. Cached bytes are excluded.</p>");
    let rates = group(events, "download_completed", |e| e.props["write_mib_s"].is_string(),
        &["$os", "$frontend", "mode", "write_mib_s"]);
    table(&mut out, &["OS", "Client", "Mode", "MiB/s", "Count", "Installs", "Versions"], &group_rows(&rates, 50));

    let transfers = group(events, "download_completed", |e| e.props["network_stalls"].is_string(),
        &["$os", "outcome", "speed_limited", "network_mib_s", "network_stalls", "network_idle_max"]);
    if !transfers.is_empty() {
        out.push_str("<h3>Native network activity</h3>");
        out.push_str("<p class=\"muted\">Received chunk data per second during transfers, including retries. Pauses and file verification are excluded. A stall means at least 10 seconds without incoming bytes while a request is outstanding.</p>");
        table(&mut out, &["OS", "Outcome", "Limited", "MiB/s", "Stalls", "Longest gap", "Count", "Installs", "Versions"], &group_rows(&transfers, 60));
        let retries = group(events, "download_completed", |e| e.props["chunk_retries"].is_string(),
            &["$os", "outcome", "chunk_retries", "chunk_timeouts"]);
        table(&mut out, &["OS", "Outcome", "Retries", "Timeouts", "Count", "Installs", "Versions"], &group_rows(&retries, 40));
    }

    out.push_str("<h2>Download failures</h2>");
    let failures = group(
        events,
        "download_completed",
        |e| matches!(outcome(e).as_str(), "failed" | "partial"),
        &["fail_stage", "fail_class"],
    );
    table(&mut out, &["Stage", "Class", "Count", "Installs", "Versions"], &group_rows(&failures, 25));

    out.push_str("<h3>Failure context</h3>");
    let context = group(
        events,
        "download_completed",
        |e| matches!(outcome(e).as_str(), "failed" | "partial"),
        &["$os", "$frontend", "engine", "source", "duration_bucket", "fail_stage", "fail_class"],
    );
    table(&mut out, &["OS", "Client", "Engine", "Source", "Duration", "Stage", "Class", "Count", "Installs", "Versions"], &group_rows(&context, 40));

    out.push_str("<h3>Source checks for searches without results</h3>");
    let empty = group(
        events, "search_performed",
        |e| e.props["found"] == false && e.props["by"] != "name",
        &["source_probe", "probe_class"],
    );
    table(&mut out, &["Source check", "Reason", "Count", "Installs", "Versions"], &group_rows(&empty, 25));

    out.push_str("<h3>Error keys of failed downloads</h3>");
    let keys = group(
        events,
        "download_completed",
        |e| e.props.get("err_key").is_some(),
        &["err_key", "fail_stage"],
    );
    table(&mut out, &["Error key", "Stage", "Count", "Installs", "Versions"], &group_rows(&keys, 25));

    out.push_str("<h3>Update check failures</h3>");
    let updates = group(events, "update_checked", |e| e.props["failed"] == true, &["$frontend", "fail_class"]);
    table(&mut out, &["Client", "Reason", "Count", "Installs", "Versions"], &group_rows(&updates, 20));

    out.push_str("<h3>Notification sound imports</h3>");
    let sounds = group(events, "emu_profile", |e| {
        matches!(e.props["asset"].as_str(), Some("achievement" | "friend")) && e.props["action"] != "remove"
    }, &["$frontend", "asset", "action", "format", "ok", "fail_class"]);
    table(&mut out, &["Client", "Sound", "Action", "Format", "Success", "Reason", "Count", "Installs", "Versions"], &group_rows(&sounds, 25));

    out.push_str("<h3>Cancelled downloads</h3>");
    let cancelled = group(events, "download_completed", |e| outcome(e) == "cancelled", &["$frontend", "via", "keep_files", "duration_bucket"]);
    table(&mut out, &["Client", "Trigger", "Files kept", "Duration", "Count", "Installs", "Versions"], &group_rows(&cancelled, 25));

    let reasons = group(events, "download_completed", |e| outcome(e) == "cancelled" && e.props["cancel_reason"].is_string(),
        &["cancel_reason", "depot_progress", "network_mib_s", "network_stalls", "speed_limited"]);
    if !reasons.is_empty() {
        out.push_str("<h3>Voluntary cancellation feedback</h3>");
        table(&mut out, &["Reason", "Depot %", "MiB/s", "Stalls", "Limited", "Count", "Installs", "Versions"], &group_rows(&reasons, 40));
    }

    out.push_str("<h3>Downloads left open on exit</h3>");
    let abandoned = group(events, "download_abandoned", |_| true, &["$frontend", "via", "last_stage"]);
    table(&mut out, &["Client", "Trigger", "Stage", "Count", "Installs", "Versions"], &group_rows(&abandoned, 25));

    for (kind, title) in [
        ("crash", "Crashes"),
        ("renderer_recovered", "Renderer recoveries"),
        ("worker_panic", "Background task panics"),
        ("legacy_panic", "Panics with unknown origin"),
    ] {
        let rows = group(events, kind, |_| true, &["source", "location", "message"]);
        if kind == "crash" || !rows.is_empty() {
            out.push_str(&format!("<h2>{title}</h2>"));
            table(&mut out, &["Source", "Location", "Message", "Count", "Installs", "Versions"], &group_rows(&rows, 40));
        }
    }

    out.push_str("<h2>Errors shown</h2>");
    let shown = group(events, "error_shown", |_| true, &["area", "key"]);
    table(&mut out, &["Area", "Key", "Count", "Installs", "Versions"], &group_rows(&shown, 40));

    out.push_str("<h2>Interrupted downloads</h2>");
    let interrupted = group(events, "download_interrupted", |_| true, &["step", "engine", "mode"]);
    table(&mut out, &["Step", "Engine", "Mode", "Count", "Installs", "Versions"], &group_rows(&interrupted, 20));

    out.push_str("<h2>Steam library</h2><p class=\"muted\">A request to close Steam is a prompt. Only a completed or failed attempt has a final result.</p>");
    let library = group(events, "library_added", |_| true, &["$os", "$frontend", "from", "$library_outcome", "fail_class", "close_requested"]);
    table(&mut out, &["OS", "Client", "From", "Outcome", "Failure", "Close requested", "Count", "Installs", "Versions"], &group_rows(&library, 40));

    out.push_str("<h2>Depot keys at download start</h2><p class=\"muted\">Counts refer to the initial selection. Steam or a configured source can still supply a key during the download.</p>");
    let keys = group(events, "download_completed", |e| e.props["keyless"].is_string(), &["$frontend", "mode", "keyless", "account", "outcome", "fail_stage"]);
    table(&mut out, &["Client", "Mode", "Missing keys", "Account", "Outcome", "Failure stage", "Count", "Installs", "Versions"], &group_rows(&keys, 40));

    out.push_str("<h2>Emulator patching</h2>");
    let patches = group(events, "patch_applied", |_| true, &["$os", "$frontend", "entry", "outcome", "fail_stage", "fail_class"]);
    table(&mut out, &["OS", "Client", "Entry", "Outcome", "Failure stage", "Failure class", "Count", "Installs", "Versions"], &group_rows(&patches, 40));

    out.push_str("<h2>How downloads are started</h2>");
    let starts = group(events, "download_started", |_| true, &["mode", "selection", "source", "engine"]);
    table(&mut out, &["Mode", "Selection", "Source", "Engine", "Count", "Installs", "Versions"], &group_rows(&starts, 25));

    out.push_str("<h2>Feature usage</h2><p class=\"muted\">Every feature that reports an event, with the installs that used it, split by frontend. A count of 0 means nobody used it in the period, or the feature is newer than the installs.</p>");
    let usage = feature_usage(events);
    let max = usage.iter().map(|r| r.installs).max().unwrap_or(0);
    let rows: Vec<Vec<String>> = usage
        .iter()
        .map(|r| {
            vec![
                esc(r.feature),
                format!("<code>{}</code>", esc(&r.detail)),
                r.count.to_string(),
                format!("{} {}", r.installs, bar(r.installs, max)),
                pct(r.installs, act.installs),
                r.by_frontend[0].to_string(),
                r.by_frontend[1].to_string(),
                r.by_frontend[2].to_string(),
            ]
        })
        .collect();
    table(&mut out, &["Feature", "Detail", "Uses", "Installs", "Share", "GUI", "TUI", "CLI"], &rows);

    render_behaviour(&mut out, events);

    out.push_str("<h2>Settings in use</h2><p class=\"muted\">From the newest app_start of each install that sends schema 3.</p>");
    let rows: Vec<Vec<String>> = settings_share(events)
        .into_iter()
        .map(|(k, n, total)| vec![format!("<code>{}</code>", esc(&k)), n.to_string(), pct(n, total)])
        .collect();
    table(&mut out, &["Setting", "Installs", "Share"], &rows);

    out.push_str("<h2>Languages</h2><p class=\"muted\">The language the app is shown in, from installs that send schema 3, and the game language picked for Like Steam downloads.</p><div class=\"grid\">");
    let with_locale: Vec<Ev> = events.iter().filter(|e| e.locale != "unknown").cloned().collect();
    let starts: Vec<Ev> = events
        .iter()
        .filter(|e| e.kind == "app_start" && e.props["settings"]["game_language"].is_string())
        .cloned()
        .collect();
    for (title, list) in [
        ("App language", share(&with_locale, |e| e.locale.clone())),
        ("Game language", share(&starts, |e| e.props["settings"]["game_language"].as_str().unwrap_or("-").to_string())),
    ] {
        render_share(&mut out, title, &list);
    }
    out.push_str("</div>");

    out.push_str("<h2>Platforms</h2><div class=\"grid\">");
    for (title, list) in [
        ("Version", share(events, |e| e.version.clone())),
        ("OS", share(events, |e| e.os.clone())),
        ("Frontend", share(events, |e| e.frontend.clone())),
        ("Desktop interface", share(&desktop_starts(events), |e| e.props["ui"].as_str().unwrap_or("web view").to_string())),
        ("Package", share(events, |e| e.package.clone())),
    ] {
        render_share(&mut out, title, &list);
    }
    out.push_str("</div></main></body></html>");
    out
}

fn render_share(out: &mut String, title: &str, list: &[(String, usize)]) {
    let total: usize = list.iter().map(|x| x.1).sum();
    let max = list.first().map_or(0, |x| x.1);
    let rows: Vec<Vec<String>> = list
        .iter()
        .take(12)
        .map(|(k, n)| vec![esc(k), format!("{} {}", n, bar(*n, max)), pct(*n, total)])
        .collect();
    out.push_str("<div>");
    let _ = write!(out, "<h3>{}</h3>", esc(title));
    table(out, &[title, "Installs", "Share"], &rows);
    out.push_str("</div>");
}

const CSS: &str = ":root{--bg:#f6f7f9;--fg:#1d2330;--muted:#667085;--card:#fff;--line:#e4e7ec;--accent:#3b82f6}@media (prefers-color-scheme:dark){:root{--bg:#0f1117;--fg:#e6e8ee;--muted:#98a2b3;--card:#171a22;--line:#262b36;--accent:#60a5fa}}*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:14px/1.5 system-ui,sans-serif}main{max-width:1100px;margin:0 auto;padding:24px 16px}h1{margin:0 0 4px}h2{margin:32px 0 8px}h3{margin:16px 0 6px;font-size:15px}.muted{color:var(--muted)}.cards{display:grid;grid-template-columns:repeat(auto-fit,minmax(200px,1fr));gap:12px;margin-top:16px}.card{background:var(--card);border:1px solid var(--line);border-radius:10px;padding:14px}.card b{display:block;font-size:26px}.card span{color:var(--muted)}table{width:100%;border-collapse:collapse;background:var(--card);border:1px solid var(--line);border-radius:10px;overflow:hidden;display:block;overflow-x:auto}th,td{padding:6px 10px;border-bottom:1px solid var(--line);text-align:left;vertical-align:top;white-space:nowrap}th{color:var(--muted);font-weight:600}code{font-size:12px}.bar{display:inline-block;width:80px;height:6px;background:var(--line);border-radius:3px;margin-left:6px;vertical-align:middle}.bar span{display:block;height:100%;background:var(--accent);border-radius:3px}.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(260px,1fr));gap:12px}";
