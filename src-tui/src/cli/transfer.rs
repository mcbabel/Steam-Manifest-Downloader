use super::*;

pub async fn download(dir: PathBuf, args: DownloadArgs) -> i32 {
    let _ = tokio::fs::create_dir_all(&dir).await;
    let settings = settings_service::seed_defaults_if_needed(&dir).await;
    let core = AppState::new();
    if !args.json {
        print_notices(&core, &dir).await;
    }
    let from_account = args.uses_account() && is_numeric(&args.source);
    let planned = tokio::select! {
        r = async {
            if from_account {
                plan_from_account(&core, &dir, &args).await.map(|(p, s)| (p, Some(s)))
            } else {
                plan_from_source(&core, &dir, &args).await.map(|p| (p, None))
            }
        } => r,
        _ = stopped() => return 130,
    };
    let (mut plan, account_session) = match planned {
        Ok(p) => p,
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    smd_core::services::depot_select::unique_depots(&mut plan.depots, |d| &d.0);
    let meta_session = account_session.unwrap_or_else(|| core.steam_session.clone());
    if !args.json {
        let info = smd_core::services::steam_store_api::get_game_info(&core.http_client, &core.steam_cache, &plan.app_id)
            .await
            .ok()
            .flatten();
        if info.is_some_and(|i| i.denuvo) {
            cli_emit("denuvo_notice", serde_json::json!({ "where": "cli" })).await;
            errln!("! {}: {}", t("select.denuvoTitle"), t("select.denuvoText"));
        }
    }
    if plan.game_name.is_none() {
        let info = tokio::select! {
            r = smd_core::services::steam_store_api::get_game_info(
                &core.http_client,
                &core.steam_cache,
                &plan.app_id,
            ) => r,
            _ = stopped() => return 130,
        };
        if let Ok(Some(info)) = info {
            plan.game_name = info.name;
            plan.header_image = info.header_image;
        }
    }
    let wanted: Vec<String> = args
        .depots
        .iter()
        .map(|d| d.trim().to_string())
        .filter(|d| !d.is_empty())
        .collect();
    let mut pins: HashMap<String, String> = args
        .manifests
        .iter()
        .filter_map(|m| {
            m.split_once('=')
                .map(|(d, id)| (d.trim().to_string(), id.trim().to_string()))
        })
        .collect();
    let mut wanted = wanted;
    if args.repair {
        let dir = args.update.clone().unwrap_or_default();
        let installed = smd_core::services::install_state::installed(&dir);
        if wanted.is_empty() {
            wanted = installed.iter().map(|d| d.depot_id.clone()).collect();
        }
        for d in installed {
            pins.entry(d.depot_id).or_insert(d.manifest_id);
        }
    }
    if !args.repair && (args.latest || settings.latest_manifests || args.update.is_some()) {
        let latest = tokio::select! {
            r = smd_core::ops::search::fetch_latest_manifest_ids(&core, &dir, &plan.app_id) => r,
            _ = stopped() => return 130,
        };
        let origin = if args.latest { "cli" } else if args.update.is_some() { "update" } else { "setting" };
        match latest {
            Ok(l) => {
                let current: Vec<(String, String)> = plan
                    .depots
                    .iter()
                    .map(|(id, manifest, ..)| (id.clone(), manifest.clone().unwrap_or_default()))
                    .collect();
                let newer = smd_core::ops::search::newer_manifests(&current, &l.manifests);
                let mut changed = 0;
                for (depot, gid) in newer {
                    if !pins.contains_key(&depot) {
                        pins.insert(depot, gid);
                        changed += 1;
                    }
                }
                let matched = current.iter().filter(|(id, _)| l.manifests.contains_key(id)).count();
                cli_emit("manifest_tool", smd_core::services::diag::manifest_refresh(origin, &l.source, matched, current.len(), changed)).await;
                if !args.json {
                    let none = if matched == 0 { "select.latestNoMatch" } else { "select.latestNone" };
                    errln!("{}", if changed > 0 { tf("select.latestApplied", &[("count", &changed)]) } else { t(none) });
                }
            }
            Err(e) => {
                let key = crate::i18n::error_key(&e).unwrap_or_else(|| "unmatched".into());
                cli_emit("manifest_tool", serde_json::json!({"action":"fetch_latest_all","origin":origin,"ok":false,"key":key})).await;
                if args.latest {
                    errln!("{}", tf("depots.fetchLatestError", &[("message", &crate::i18n::localize_error(&e))]));
                }
            }
        }
    }
    for file in &args.keys {
        let path = crate::ui::file_browser::expand_tilde(&file.to_string_lossy());
        match smd_core::ops::files::read_key_file(&path.to_string_lossy()).await {
            Ok(keys) => {
                let found = fill_missing_keys(&mut plan.depots, &keys);
                cli_emit("key_file_used", serde_json::json!({ "found": found, "where": "cli" })).await;
                if !args.json {
                    errln!("{}", tf("tui.cli.keyFileUsed", &[("found", &found)]));
                }
            }
            Err(e) => {
                errln!("{}", tf("tui.cli.error", &[("message", &crate::i18n::localize_error(&e))]));
                return 1;
            }
        }
    }
    if let Some(keys) = &plan.key_vdf {
        fill_missing_keys(&mut plan.depots, keys);
    }
    let like_steam = args.like_steam || (settings.auto_select_depots && !args.all_depots);
    let selection = if !args.depots.is_empty() {
        "manual"
    } else if like_steam && args.update.is_none() {
        "like_steam"
    } else {
        "default"
    };
    let mut redist_ids: Vec<String> = Vec::new();
    if wanted.is_empty() && args.update.is_none() && like_steam {
        let meta = match plan.app_id.parse::<u32>() {
            Ok(n) => tokio::select! {
                r = smd_core::services::depot_info::selection_metadata(&core, meta_session.clone(), &dir, n) => r,
                _ = stopped() => return 130,
            },
            Err(_) => Err("invalid app id".to_string()),
        };
        match meta {
            Ok(meta) if !meta.is_empty() => {
                redist_ids = meta
                    .iter()
                    .filter(|m| m.role == smd_core::services::steam_pics::DepotRole::Redistributable)
                    .map(|m| m.depot_id.clone())
                    .collect();
                let mut prefs_settings = settings.clone();
                if let Some(p) = &args.platform {
                    prefs_settings.target_platform = p.clone();
                }
                if let Some(l) = &args.language {
                    prefs_settings.game_language = l.clone();
                }
                if args.dlc {
                    prefs_settings.include_dlc = true;
                }
                let prefs = smd_core::services::depot_select::prefs_from_settings(
                    &prefs_settings,
                    crate::i18n::language(),
                );
                let candidates: Vec<String> = plan.depots.iter().map(|(id, ..)| id.clone()).collect();
                let choice = smd_core::services::depot_select::recommend_keyed(
                    &meta,
                    &candidates,
                    |id| {
                        args.uses_account()
                            || plan.depots.iter().any(|(d, _, key, _)| d == id && key.as_deref().is_some_and(|k| !k.trim().is_empty()))
                            || plan.key_vdf.as_ref().and_then(|keys| keys.get(id)).is_some_and(|k| !k.trim().is_empty())
                    },
                    &prefs,
                );
                if choice.review_package {
                    if !args.list {
                        errln!("{}", t("tui.cli.autoSelectFailed"));
                        return 1;
                    }
                } else if choice.known {
                    if !args.json {
                        outln!("{}", auto_choice_line(&choice, candidates.len()));
                    }
                    if choice.selected.is_empty() {
                        errln!("{}", tf("tui.cli.error", &[("message", &t("tui.cli.emptySelection"))]));
                        return 1;
                    }
                    wanted = choice.selected;
                } else if plan.depots.len() > 1 && !args.list {
                    errln!("{}", t("tui.cli.autoSelectFailed"));
                    return 1;
                }
            }
            _ if plan.depots.len() > 1 && !args.list => {
                errln!("{}", t("tui.cli.autoSelectFailed"));
                return 1;
            }
            _ => {}
        }
    }
    let mut chosen: Vec<_> = plan
        .depots
        .iter()
        .filter(|(id, ..)| wanted.is_empty() || wanted.contains(id))
        .cloned()
        .collect();
    let mut keyless: Vec<String> = chosen
        .iter()
        .filter(|(_, _, key, _)| key.as_deref().is_none_or(|k| k.trim().is_empty()))
        .filter(|(id, ..)| !redist_ids.contains(id))
        .map(|(id, ..)| id.clone())
        .collect();
    if args.steam_keys && !keyless.is_empty() {
        let local = smd_core::services::steam_local_keys::read(&keyless).await;
        fill_missing_keys(&mut chosen, &local.keys);
        cli_emit("steam_keys_used", serde_json::json!({ "found": local.keys.len(), "missing": keyless.len() - local.keys.len() })).await;
        if !args.json {
            let msg = if local.steam_found {
                tf("select.steamKeysFound", &[("found", &local.keys.len()), ("count", &keyless.len())])
            } else {
                t("select.steamKeysNoSteam")
            };
            errln!("{}", msg);
        }
        keyless.retain(|id| !local.keys.contains_key(id));
    }
    if !keyless.is_empty() && !args.uses_account() && !args.json && !args.list {
        let ids = keyless.iter().map(String::as_str).collect::<Vec<_>>();
        let preview = smd_core::ops::download::depot_list_preview(&ids);
        errln!("{}", tf("tui.cli.missingKeys", &[("ids", &preview)]));
    }

    let title = match &plan.game_name {
        Some(name) => format!("{} (App {})", name, plan.app_id),
        None => format!("App {}", plan.app_id),
    };
    if args.json {
        let depots: Vec<Value> = chosen
            .iter()
            .map(|(id, manifest, key, size)| {
                serde_json::json!({
                    "depotId": id,
                    "manifestId": pins.get(id).or(manifest.as_ref()),
                    "sizeBytes": size,
                    "hasKey": key.as_deref().is_some_and(|k| !k.trim().is_empty()),
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({
                "type": "plan",
                "appId": plan.app_id,
                "gameName": plan.game_name,
                "totalDepots": plan.depots.len(),
                "depots": depots,
            })
        );
    } else {
        outln!(
            "{}",
            tf(
                "tui.cli.plan",
                &[
                    ("title", &title),
                    ("count", &chosen.len()),
                    ("total", &plan.depots.len()),
                ],
            )
        );
    }
    for (id, manifest, key, size) in chosen.iter().filter(|_| !args.json) {
        outln!(
            "  {:>10}  {} {}{}{}",
            id,
            t("tui.cli.manifest"),
            pins.get(id)
                .or(manifest.as_ref())
                .map(String::as_str)
                .unwrap_or("N/A"),
            size.map(|s| format!("  {}", fmt_bytes(s)))
                .unwrap_or_default(),
            if key.as_deref().is_none_or(|k| k.trim().is_empty()) && !args.uses_account() && !redist_ids.contains(id) {
                format!("  {}", t("tui.cli.noKeyInFile"))
            } else {
                String::new()
            }
        );
    }
    if args.list {
        return 0;
    }
    if chosen.is_empty() {
        errln!(
            "{}",
            tf("tui.cli.error", &[("message", &t("tui.cli.noDepots"))])
        );
        return 1;
    }

    let mut config = DownloadConfig {
        telemetry_job: None,
        app_id: plan.app_id.clone(),
        game_name: plan.game_name.clone(),
        depots: chosen
            .iter()
            .map(|(id, manifest, key, _)| DepotConfig {
                depot_id: id.clone(),
                manifest_id: manifest.clone().unwrap_or_else(|| "N/A".into()),
                custom_manifest_id: pins.get(id).cloned(),
                depot_key: key.clone(),
                uploaded_manifest_path: None,
                display_name: None,
            })
            .collect(),
        mode: Some(
            if plan.repo.is_some() {
                "search"
            } else {
                "upload"
            }
            .into(),
        ),
        key_vdf_keys: plan.key_vdf.clone(),
        download_location: Some(
            args.out
                .clone()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or(settings.download_location.clone()),
        ),
        manifest_hub_api_key: args.mh_key.clone().filter(|k| !k.is_empty()),
        header_image: plan.header_image.clone(),
        source_type: plan.source_type.clone(),
        update_dir: args
            .update
            .as_ref()
            .map(|p| p.to_string_lossy().to_string()),
        speed_limit: args.speed_limit.clone(),
        resume_mode: None,
        repair: args.repair,
        like_steam: Some(like_steam),
        folder_style: args
            .folder_style
            .as_deref()
            .map(|s| if s == "default" { String::new() } else { s.to_string() }),
        download_server: args.server.clone(),
        all_app_ids: Some(plan.all_app_ids.clone()),
        include_dlc: args.dlc.then_some(true),
        branch: args.branch.clone(),
        branch_password: args.branch_password.clone(),
        use_account: args.uses_account(),
    };
    if let Err(error) = config.validate_manifests(config.uses_account()) {
        let key = crate::i18n::error_key(&error).unwrap_or_else(|| "unmatched".into());
        cli_emit("error_shown", serde_json::json!({"area":"select","key":key})).await;
        errln!("{}", tf("tui.cli.error", &[("message", &crate::i18n::localize_error(&error))]));
        return 1;
    }
    if let Some(server) = config.download_server.as_deref() {
        if let Err(e) = smd_core::services::cdn_servers::parse_override(server) {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    }
    if let Some(limit) = config.speed_limit.as_deref() {
        if let Err(e) = smd_core::services::speed_limit::parse_speed_limit(limit) {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    }
    if !args.ignore_space && config.update_dir.is_none() {
        let needed: u64 = chosen.iter().filter_map(|(_, _, _, size)| *size).sum();
        let base = smd_core::ops::download::base_download_dir(config.download_location.as_deref());
        let check = smd_core::services::disk_space::check(&base, needed);
        if let Some(free) = check.free.filter(|_| needed > 0 && !check.enough) {
            errln!(
                "{}",
                tf(
                    "tui.cli.error",
                    &[(
                        "message",
                        &tf(
                            "tui.cli.noSpace",
                            &[
                                ("needed", &fmt_bytes(needed)),
                                ("free", &fmt_bytes(free)),
                                ("path", &check.path),
                            ],
                        )
                    )]
                )
            );
            return 1;
        }
    }
    let depot_ids: Vec<String> = config.depots.iter().map(|d| d.depot_id.clone()).collect();
    let job_tag: String = uuid::Uuid::new_v4().simple().to_string().chars().take(16).collect();
    config.telemetry_job = Some(job_tag.clone());
    let mut ctx = serde_json::Map::new();
    for (k, v) in [
        ("job", serde_json::json!(job_tag)),
        ("keyless", serde_json::json!(config.keyless_bucket())),
        ("account", serde_json::json!(config.uses_account())),
        ("engine", serde_json::json!(if settings.use_native_downloader { "native" } else { "ddm" })),
        ("source_count", serde_json::json!(settings.depot_sources.len())),
        ("had_mh_key", serde_json::json!(config.manifest_hub_api_key.is_some())),
        ("mode", serde_json::json!(if config.repair { "repair" } else if config.update_dir.is_some() { "update" } else { "new" })),
        ("selection", serde_json::json!(selection)),
        ("source", serde_json::json!(plan.source_type.clone().unwrap_or_else(|| if is_numeric(&args.source) { "search".into() } else { "upload".into() }))),
        ("queue", serde_json::json!(false)),
        ("dlc", serde_json::json!(config.include_dlc)),
        ("custom_manifest", serde_json::json!(!args.manifests.is_empty())),
    ] {
        ctx.insert(k.to_string(), v);
    }
    cli_emit("download_started", merged(&ctx, serde_json::json!({ "depot_count": depot_ids.len(), "json": args.json, "shutdown": args.shutdown }))).await;

    let (tx, mut rx) = unbounded_channel();
    let sink: smd_core::services::events::Sink = Arc::new(ChannelSink(tx));
    let core = Arc::new(core);
    let started_at = chrono::Utc::now().to_rfc3339();
    let timer = Instant::now();
    let started =
        match smd_core::ops::download::start_download(sink.clone(), &core, &dir, config).await {
            Ok(v) => v,
            Err(e) => {
                let mut props = smd_core::services::diag::start_failure(&e);
                props["err_key"] = serde_json::json!(crate::i18n::error_key(&e).unwrap_or_else(|| "unmatched".into()));
                cli_emit("download_completed", merged(&ctx, props)).await;
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                return 1;
            }
        };
    let job = started["jobId"].as_str().unwrap_or_default().to_string();
    let work_dir = started["downloadDir"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if args.json {
        println!(
            "{}",
            serde_json::json!({ "type": "started", "jobId": job, "downloadDir": work_dir })
        );
    } else {
        outln!("→ {}", work_dir);
    }

    let tty = std::io::stdout().is_terminal() && !args.json;
    let mut printer = Printer::new(tty);
    let mut stop = Box::pin(stopped());
    let mut interrupted = None;
    let code = loop {
        tokio::select! {
            ev = rx.recv() => {
                let Some(ev) = ev else { break 1 };
                if args.json {
                    println!("{}", ev);
                    let _ = std::io::stdout().flush();
                } else {
                    printer.event(&ev);
                }
                match ev["type"].as_str() {
                    Some("complete") => {
                        let outcome = ev["diag"]["outcome"].as_str().unwrap_or("complete");
                        let mut props = merged(&ctx, ev["diag"].clone());
                        props["success"] = serde_json::json!(outcome == "complete");
                        cli_emit("download_completed", props).await;
                        let results = ev["results"].as_array().cloned().unwrap_or_default();
                        record_history(&dir, &plan, &work_dir, &started_at, &results, &depot_ids).await;
                        break match outcome {
                            "complete" => 0,
                            "partial" => 2,
                            _ => 1,
                        };
                    }
                    Some("error") if ev.get("depotId").is_none() => {
                        let mut props = merged(&ctx, ev["diag"].clone());
                        props["success"] = serde_json::json!(false);
                        props["err_key"] = serde_json::json!(ev["key"].as_str().map(String::from)
                            .or_else(|| crate::i18n::error_key(ev["message"].as_str().unwrap_or("")))
                            .unwrap_or_else(|| "unmatched".into()));
                        cli_emit("download_completed", props).await;
                        break 1;
                    }
                    Some("cancelled") => {
                        let props = cancellation_props(&ev, interrupted, timer.elapsed());
                        cli_emit("download_completed", merged(&ctx, props)).await;
                        break if interrupted.is_some() { 130 } else { 1 };
                    }
                    _ => {}
                }
            }
            _ = &mut stop, if interrupted.is_none() => {
                interrupted = STOP.get().copied();
                printer.clear();
                errln!("\n{}", t("tui.cli.interrupted"));
                let result = if interrupted == Some("terminate") {
                    smd_core::ops::download::interrupt_download(&sink, &core, &dir, job.clone()).await
                } else {
                    smd_core::ops::download::cancel_before_exit(&sink, &core, &dir, job.clone()).await
                };
                if let Err(error) = result {
                    errln!("{}", tf("tui.cli.error", &[("message", &error)]));
                    cli_emit("download_abandoned", merged(&ctx, serde_json::json!({
                        "outcome":"abandoned", "via":interrupted, "fail_class":"cancel_failed"
                    }))).await;
                    break 130;
                }
            }
        }
    };
    printer.clear();
    if interrupted.is_some() {
        return code;
    }
    if args.shutdown {
        shutdown_after_download().await;
    }
    code
}

fn cancellation_props(event: &Value, signal: Option<&str>, elapsed: Duration) -> Value {
    let diag = event["diag"].as_object().cloned().unwrap_or_default();
    merged(&diag, serde_json::json!({
        "success": false,
        "outcome": "cancelled",
        "via": signal.unwrap_or("command"),
        "keep_files": event["diag"]["keep_files"].as_bool(),
        "duration_bucket": smd_core::services::diag::duration_bucket(elapsed.as_secs()),
    }))
}

async fn shutdown_after_download() {
    errln!("{}", t("tui.cli.shutdownIn"));
    cli_emit("shutdown_after", serde_json::json!({ "action": "countdown" })).await;
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(60)) => {}
        _ = stopped() => {
            cli_emit("shutdown_after", serde_json::json!({ "action": "aborted" })).await;
            errln!("{}", t("tui.cli.shutdownAborted"));
            return;
        }
    }
    cli_emit("shutdown_after", serde_json::json!({ "action": "powered_off", "followup": false })).await;
    telemetry_finish().await;
    let result = tokio::task::spawn_blocking(smd_core::ops::system::power_off)
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r);
    if let Err(e) = result {
        errln!(
            "{}",
            tf(
                "tui.cli.error",
                &[("message", &tf("tui.cli.shutdownFailed", &[("message", &e)]))]
            )
        );
    }
}

async fn record_history(
    dir: &std::path::Path,
    plan: &Plan,
    work_dir: &str,
    started_at: &str,
    results: &[Value],
    ids: &[String],
) {
    let total = if results.is_empty() {
        ids.len()
    } else {
        results.len()
    };
    let ok = if results.is_empty() {
        total
    } else {
        results
            .iter()
            .filter(|r| r["success"].as_bool() == Some(true))
            .count()
    };
    if ok == 0 {
        return;
    }
    let entry = HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        app_id: plan.app_id.clone(),
        game_name: plan.game_name.clone(),
        header_image: plan.header_image.clone(),
        depot_count: total,
        depots_downloaded: ok,
        status: if ok == total { "complete" } else { "partial" }.into(),
        download_dir: work_dir.to_string(),
        started_at: started_at.to_string(),
        completed_at: Some(chrono::Utc::now().to_rfc3339()),
        source_repo: plan.repo.clone(),
        depot_ids: if results.is_empty() {
            ids.to_vec()
        } else {
            results
                .iter()
                .filter_map(|r| r["depotId"].as_str().map(String::from))
                .collect()
        },
        resume_payload: None,
        size_bytes: None,
    };
    let _ = smd_core::services::history::add_entry(dir, entry).await;
}

struct Printer {
    tty: bool,
    live: bool,
    last_line: Instant,
    samples: std::collections::VecDeque<(Instant, u64)>,
}

impl Printer {
    fn new(tty: bool) -> Self {
        Printer {
            tty,
            live: false,
            last_line: Instant::now() - Duration::from_secs(60),
            samples: Default::default(),
        }
    }

    fn clear(&mut self) {
        if self.live {
            print!("\r\x1b[2K");
            self.live = false;
        }
    }

    fn line(&mut self, s: &str) {
        self.clear();
        outln!("{}", s);
    }

    fn event(&mut self, ev: &Value) {
        let depot = ev["depotId"].as_str().unwrap_or("");
        match ev["type"].as_str().unwrap_or("") {
            "status" => match ev["step"].as_str().unwrap_or("") {
                "disk_space" => self.line(&format!(
                    "  {}",
                    tf(
                        "tui.cli.diskSpace",
                        &[
                            ("gb", &ev["freeGB"]),
                            ("drive", &ev["drive"].as_str().unwrap_or("")),
                        ],
                    )
                )),
                "running_downloader" => {
                    self.samples.clear();
                    if let (Some(c), Some(t)) = (ev["current"].as_u64(), ev["total"].as_u64()) {
                        self.line(&tf(
                            "tui.cli.depotHeader",
                            &[("current", &c), ("total", &t), ("depot", &depot)],
                        ));
                    }
                }
                "keys_generated" => self.line(&format!(
                    "  {}",
                    tf("tui.progress.keysGenerated", &[("count", &ev["depotCount"])])
                )),
                "branch_found" => {
                    let text = if ev.get("key").is_some() {
                        crate::i18n::event_text(ev)
                    } else {
                        ev["lastUpdated"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| t("tui.cli.sourceFound"))
                    };
                    self.line(&format!("  {}", text));
                }
                "manifest_hub_rate_limited" | "retrying_depot" | "depot_up_to_date" | "removed_stale_files" => {
                    self.line(&format!("  {}", crate::i18n::event_text(ev)))
                }
                _ => {}
            },
            "manifest_source" => {
                let source = ev["source"].as_str().unwrap_or("");
                let label_key = format!("events.src.label.{}", source);
                let label = match t(&label_key) {
                    l if l == label_key => source.to_string(),
                    l => l,
                };
                self.line(&format!(
                    "  {}",
                    tf(
                        "events.line",
                        &[
                            ("label", &label),
                            ("depot", &depot),
                            ("text", &crate::i18n::event_text(ev)),
                        ],
                    )
                ));
                if source == "manifesthub_unavailable" {
                    self.line(&format!("  {}", t("tui.cli.mhHint")));
                }
            }
            "output" => {
                if let (Some(done), Some(total)) =
                    (ev["completedBytes"].as_u64(), ev["totalBytes"].as_u64())
                {
                    let net = ev["networkBytes"].as_u64().unwrap_or(done);
                    let now = Instant::now();
                    self.samples.push_back((now, net));
                    while self.samples.len() > 2
                        && self
                            .samples
                            .front()
                            .is_some_and(|s| now.duration_since(s.0) > Duration::from_secs(3))
                    {
                        self.samples.pop_front();
                    }
                    let speed = match (self.samples.front(), self.samples.back()) {
                        (Some(a), Some(b)) if b.0 > a.0 => {
                            let bps = b.1.saturating_sub(a.1) as f64
                                / b.0.duration_since(a.0).as_secs_f64();
                            format!("  {}/s", fmt_bytes(bps as u64))
                        }
                        _ => String::new(),
                    };
                    let pct = ev["percent"].as_f64().unwrap_or(0.0);
                    let text = format!(
                        "  {}  {:5.1}%  {} / {}{}",
                        tf("tui.cli.depotProgress", &[("depot", &depot)]),
                        pct,
                        fmt_bytes(done),
                        fmt_bytes(total),
                        speed
                    );
                    if self.tty {
                        print!("\r\x1b[2K{}", crate::ui::glyphs::text(&text));
                        let _ = std::io::stdout().flush();
                        self.live = true;
                    } else if self.last_line.elapsed() > Duration::from_secs(5) {
                        self.last_line = Instant::now();
                        outln!("{}", text);
                    }
                } else if let Some(out) = ev["output"].as_str() {
                    for l in out.lines() {
                        self.line(&format!("  {}", l));
                    }
                }
            }
            "depot_complete" => self.line(&format!(
                "  {}",
                tf("tui.cli.depotDone", &[("depot", &depot)])
            )),
            "error" => self.line(&format!("  ✗ {}", crate::i18n::event_text(ev))),
            "cancelled" => {
                let text = match ev["step"].as_str() {
                    Some("cancelled_kept") => t("progress.cancelledKept"),
                    Some("cancelled_cleanup") => t("progress.cancelledCleanup"),
                    _ => crate::i18n::event_text(ev),
                };
                self.line(&text)
            }
            "complete" => self.line(&crate::i18n::event_text(ev)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmed_signals_count_as_cancellations_and_retain_job_context() {
        let ctx = serde_json::json!({"job":"0123456789abcdef","mode":"repair"});
        for signal in [Some("interrupt"), Some("terminate"), None] {
            let event = serde_json::json!({"diag":{"keep_files":true,"network_stalls":"1"},"message":"private"});
            let props = merged(ctx.as_object().unwrap(), cancellation_props(&event, signal, Duration::from_secs(12)));
            assert_eq!(props["job"], ctx["job"]);
            assert_eq!(props["outcome"], "cancelled");
            assert_eq!(props["via"], signal.unwrap_or("command"));
            assert_eq!(props["keep_files"], true);
            assert_eq!(props["network_stalls"], "1");
            assert_eq!(props["duration_bucket"], "5-30s");
            assert!(!props.to_string().contains("private"));
        }
    }
}
