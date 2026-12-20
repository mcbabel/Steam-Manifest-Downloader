use super::*;

pub fn collect_depot_configs(app: &mut App, selected: &[Depot], repair: Option<&Value>) -> Option<Vec<Value>> {
    let from_account = account::uses_account(app);
    selected
        .iter()
        .map(|depot| {
            let custom = app.state.depot_custom.get(&depot.depot_id).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
            let mut result = json!({
                "depotId": depot.depot_id,
                "manifestId": depot.manifest_id,
                "depotKey": depot.depot_key,
                "sizeBytes": depot.size_bytes,
                "customManifestId": custom,
                "displayName": app.state.depot_names.get(&depot.depot_id),
            });
            if let Some(manifest) = repair.and_then(|repair| repair[depot.depot_id.as_str()].as_str()) {
                result["customManifestId"] = json!(manifest);
            }
            if let Some((original, stored)) = app.state.depot_manifests.get(&depot.depot_id) {
                result["uploadedManifestPath"] = json!(stored);
                if result["customManifestId"].is_null() {
                    if let Some(id) = manifest_id_from_name(original) {
                        result["customManifestId"] = json!(id);
                    }
                }
            }
            if let Err(error) = smd_core::ops::download::validate_manifest_id(
                &depot.depot_id, &depot.manifest_id, result["customManifestId"].as_str(),
                from_account && result["uploadedManifestPath"].is_null(),
            ) {
                app.ui.set_value("depotSearch", depot.depot_id.clone());
                app.ui.scroll_into_view("depot-list");
                telemetry::report_error(app, "select", Some(&error), None);
                let text = app.i18n.localize_error(&error);
                ui::show_toast(app, text, "error", 8000);
                return None;
            }
            Some(result)
        })
        .collect()
}

fn manifest_id_from_name(name: &str) -> Option<String> {
    let stem = name.strip_suffix(".manifest")?;
    let (depot, manifest) = stem.split_once('_')?;
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    (digits(depot) && digits(manifest)).then(|| manifest.to_string())
}

pub fn build_download_config(app: &App, data: &ParsedData, depots: &[Value], mh_api_key: &str, repair: Option<&Value>) -> Value {
    let download_dir = get_download_dir(app);
    let mut config = json!({
        "mainAppId": data.main_app_id,
        "selectedDepots": depots,
        "manifestHubApiKey": (!mh_api_key.is_empty()).then_some(mh_api_key),
        "downloadDir": (!download_dir.is_empty()).then_some(download_dir),
        "gameName": app.state.game_name,
        "headerImage": app.state.header_image,
        "updateDir": progress::active_update_dir(app, &data.main_app_id),
        "repair": repair.is_some(),
        "allAppIds": data.all_app_ids,
        "includeDlc": app.state.depot_include_dlc,
        "mode": if app.state.mode == "search" { "search" } else { "upload" },
    });
    telemetry::merge(&mut config, account::account_download_fields(app));
    if app.state.mode == "search" {
        if let Some(repo) = &app.state.search_repo {
            config["repo"] = json!(repo);
        }
        if let Some(sha) = &app.state.search_sha {
            config["sha"] = json!(sha);
        }
        if let Some(keys) = &app.state.search_key_vdf_keys {
            config["keyVdfKeys"] = keys.clone();
        }
        if let Some(kind) = app.state.selected_repo.and_then(|index| app.state.search_repos.get(index)).map(|repo| repo.kind.clone()).filter(|kind| !kind.is_empty()) {
            config["sourceType"] = json!(kind);
        }
    }
    config
}

pub fn remember_download_inputs(app: &mut App) -> String {
    let key = app.ui.value("mh-apikey").trim().to_string();
    progress::hide_mh_key_required_hint(app);
    if key.is_empty() {
        app.store.remove(MH_APIKEY_STORAGE_KEY);
    } else {
        app.store.set(MH_APIKEY_STORAGE_KEY, &key);
    }
    save_download_dir(app);
    key
}

pub(in crate::app::logic) fn confirm_selection(
    app: &mut App,
    selected: Vec<Depot>,
    needed: u64,
    updating: bool,
    then: impl FnOnce(&mut App, Vec<Depot>) + Send + 'static,
) {
    cancel_auto_start(app);
    let serial = app.state.parsed_serial;
    let missing: Vec<_> = selected.iter()
        .filter(|d| !is_redist_depot(app, &d.depot_id) && !depot_has_key(app, d))
        .map(|d| d.depot_id.as_str()).collect();
    let count = missing.len();
    let ids = smd_core::ops::download::depot_list_preview(&missing);
    let total = selected.len();
    let proceed = move |app: &mut App, ok: bool| {
        if ok && app.state.parsed_serial == serial {
            then(app, selected);
        }
    };
    if count == 0 {
        return download_control::confirm_free_space(app, needed, updating, proceed);
    }
    let confirm = download_control::Confirm {
        title: Text::new(&app.i18n, move |i| tr!(i, "select.selectedMissingKeys", missing = count, selected = total)),
        body: Text::new(&app.i18n, move |i| tr!(i, "select.missingKeyBody", ids = ids)),
        confirm: Text::new(&app.i18n, |i| tr!(i, "select.continueWithMissingKeys")),
        cancel: Some(Text::new(&app.i18n, |i| tr!(i, "advice.actions.review_selection"))),
        danger: false,
    };
    download_control::ask_confirm(app, confirm, move |app, ok| {
        if ok && app.state.parsed_serial == serial {
            download_control::confirm_free_space(app, needed, updating, proceed);
        }
    });
}

pub fn start_download(app: &mut App) {
    let Some(data) = app.state.parsed_data.clone() else { return };
    let selected: Vec<Depot> = data.depots.iter().filter(|d| app.state.selected_depots.contains(&d.depot_id)).cloned().collect();
    if selected.is_empty() {
        return;
    }
    if let Some(problem) = account::branch_start_problem(app) {
        let text = t!(app, problem);
        return ui::show_toast(app, text, "error", 6000);
    }
    let update_dir = progress::active_update_dir(app, &data.main_app_id);
    let needed: u64 = selected.iter().filter_map(|d| d.size_bytes).sum();
    confirm_selection(app, selected, needed, update_dir.is_some(), move |app, selected| {
        let repair = progress::active_repair(app, &data.main_app_id);
        let Some(depots) = collect_depot_configs(app, &selected, repair.as_ref()) else { return };
        app.state.repair_running = repair.is_some();
        let key = remember_download_inputs(app);
        let config = build_download_config(app, &data, &depots, &key, repair.as_ref());
        run_download(app, config, depots, false);
    });
}

fn download_context(app: &App, config: &Value, depots: &[Value], from_queue: bool) -> Value {
    let keys = &config["keyVdfKeys"];
    let selection = if from_queue {
        "queued"
    } else if app.state.depot_selection_touched {
        "manual"
    } else if app.state.steam_mode {
        "like_steam"
    } else {
        "default"
    };
    let keyless = depots.iter().filter(|d| {
        let id = d["depotId"].as_str().unwrap_or("");
        [&d["depotKey"], &keys[id]].iter().all(|v| v.as_str().is_none_or(|k| k.trim().is_empty()))
    }).count();
    json!({
        "mode": if config["repair"].as_bool().unwrap_or(false) { "repair" } else if !config["updateDir"].is_null() { "update" } else { "new" },
        "selection": selection,
        "source": config["sourceType"].as_str().unwrap_or(if app.state.mode == "search" { "search" } else { "upload" }),
        "queue": from_queue,
        "dlc": config["includeDlc"].as_bool(),
        "keyless": smd_core::services::diag::count_bucket(keyless),
        "custom_manifest": depots.iter().any(|d| !d["customManifestId"].is_null()),
        "account": config["useAccount"].as_bool().unwrap_or(false),
        "branch": if config["branch"].is_null() || config["branch"] == "" { "public" } else if !config["branchPassword"].is_null() && config["branchPassword"] != "" { "password" } else { "other" },
    })
}

pub fn run_download(app: &mut App, config: Value, depots: Vec<Value>, from_queue: bool) {
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        let settings = tasks.invoke::<Value>("get_settings", Value::Null).await;
        let pending = tasks.ask(|app| app.state.pending_history_entry.take()).await.flatten();
        if let Some(entry) = pending {
            let _ = tasks.invoke_raw("record_history_entry", json!({ "entry": entry })).await;
        }
        let mut start_config = config.clone();
        let started = tasks
            .ask(move |app| {
                let (engine, source_count) = match &settings {
                    Ok(s) => (if s["use_native_downloader"].as_bool() != Some(false) { "native" } else { "ddm" }, s["depot_sources"].as_array().map(Vec::len)),
                    Err(_) => ("native", None),
                };
                app.state.current_engine = Some(engine.to_string());
                app.state.dl_nonce = Some(telemetry::telemetry_nonce());
                app.state.dl_source_count = source_count;
                app.state.dl_had_mh_key = !config["manifestHubApiKey"].is_null();
                app.state.dl_context = Some(download_context(app, &config, &depots, from_queue));
                let props = telemetry::merged([
                    json!({ "job": app.state.dl_nonce, "depot_count": depots.len(), "engine": engine, "source_count": source_count, "had_mh_key": app.state.dl_had_mh_key }),
                    app.state.dl_context.clone().unwrap_or(Value::Null),
                ]);
                app.emit_event("download_started", props);
                app.ui.hide("btn-report-failure");
                steps::go_to_step(app, 3);
                progress::init_progress_ui(app, &depots);
                app.state.download_started_at = Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
                app.state.dl_started_at = Some(std::time::Instant::now());
                app.state.dl_stage = Some("starting".to_string());
                app.state.dl_depot_count = Some(depots.len());
                progress::connect_progress_listener(app);
                app.state.dl_nonce.clone()
            })
            .await;
        let Some(nonce) = started else { return };
        start_config["telemetryJob"] = json!(nonce);
        let result = tasks.invoke::<Value>("start_download", json!({ "config": start_config })).await;
        tasks.post(move |app| match result {
            Ok(result) => {
                if app.state.progress_listening && app.state.job_id.is_none() {
                    app.state.job_id = opt_str(&result, "jobId");
                }
                app.state.download_dir = opt_str(&result, "downloadDir");
            }
            Err(error) => {
                let shown = error.clone();
                progress::append_terminal_text(app, "error", move |i18n| tr!(i18n, "progress.errorLine", message = i18n.localize_error(&shown)));
                let props = telemetry::start_failure(app, &error);
                let advice = smd_core::services::diag::advice_for_diag(&props);
                app.emit_event("download_completed", props);
                progress::show_completion(app, false, move |i18n| i18n.localize_error(&error));
                if let Some(advice) = advice {
                    progress::show_failure_advice(app, &advice.to_json());
                }
                progress::cleanup_progress_listener(app);
                queue::queue_after_download(app, "failed");
            }
        });
    });
}
