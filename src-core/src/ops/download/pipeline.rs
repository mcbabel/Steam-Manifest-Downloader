use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_download_pipeline_inner(
    sink: &Sink,
    state: &AppState,
    job_id: &str,
    config: &DownloadConfig,
    base_dir: &Path,
    folder_name: &str,
    _game_name: Option<&str>,
    _header_image: Option<&str>,
    app_data_dir: &Path,
) -> Result<(), String> {
    let _started_at = chrono::Utc::now();
    let started = std::time::Instant::now();
    let work_dir = base_dir.join(folder_name);
    let loaded_settings = settings_service::load_settings(app_data_dir).await;
    let depot_sources_list = loaded_settings.depot_sources.clone();
    let use_native = loaded_settings.use_native_downloader || config.uses_account();
    let merged = install_state::use_merged_layout(
        &work_dir,
        config.like_steam.unwrap_or(loaded_settings.auto_select_depots),
    );
    let engine_label: &'static str = if use_native { "native" } else { "ddm" };
    let mode = if config.repair {
        "repair"
    } else if config.update_target().is_some() {
        "update"
    } else {
        "new"
    };
    let mut active = crate::services::telemetry::ActiveDownload::start(
        app_data_dir,
        job_id,
        serde_json::json!({
            "engine": engine_label,
            "job": config.telemetry_job.as_deref().filter(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())),
            "depot_bucket": diag::count_bucket(config.depots.len()),
            "mode": mode,
            "resumed": config.resume_mode.is_some(),
            "merged": merged,
            "account": config.uses_account(),
            "branch": branch_kind(config),
            "step": "manifests",
        }),
    );
    let is_hubcap = config.source_type.as_deref() == Some("hubcap");
    let is_ryuu = config.source_type.as_deref() == Some("ryuu");
    let is_cached_manifest_source = is_hubcap || is_ryuu;
    let cached_source_label = if is_ryuu {
        Some("Ryuu")
    } else if is_hubcap {
        Some("Hubcap")
    } else {
        None
    };

    if let Some(disk_info) = disk_space::info(base_dir) {
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("disk_space".to_string());
        event.free_gb = Some(disk_info.free_gb);
        event.drive = Some(disk_info.drive);
        emit_progress(sink, &event);
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let uploaded_depots: Vec<&DepotConfig> = config
        .depots
        .iter()
        .filter(|d| d.uploaded_manifest_path.is_some())
        .collect();
    let custom_depots: Vec<&DepotConfig> = config
        .depots
        .iter()
        .filter(|d| d.uploaded_manifest_path.is_none() && d.custom_manifest_id.is_some())
        .collect();
    let standard_depots: Vec<&DepotConfig> = config
        .depots
        .iter()
        .filter(|d| d.uploaded_manifest_path.is_none() && d.custom_manifest_id.is_none())
        .collect();

    if !standard_depots.is_empty() && !use_native {
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("checking_branch".to_string());
        event.app_id = Some(config.app_id.clone());
        emit_progress(sink, &event);

        if check_cancelled(state, job_id).await {
            return Ok(());
        }

        if let Some(source_label) = cached_source_label {
            let mut event = ProgressEvent::new("status", job_id);
            event.step = Some("branch_found".to_string());
            event.app_id = Some(config.app_id.clone());
            event.last_updated = Some(format!("Source: {}", source_label));
            event.key = Some("events.branchFoundIn".to_string());
            event.params = Some(serde_json::json!({ "source": source_label }));
            emit_progress(sink, &event);
        } else {
            if depot_sources_list.is_empty() {
                let mut event = ProgressEvent::new("error", job_id);
                event.localized(
                    "No manifest sources configured. Add one in Settings → Sources & network → Depot Sources."
                        .to_string(),
                    "events.noSources",
                    serde_json::json!({}),
                );
                event.diag = Some(diag::failure("no manifest sources configured", diag::Stage::SourceProbe));
                emit_progress(sink, &event);
                return Ok(());
            }

            match depot_sources::probe_app(&state.http_client, &depot_sources_list, &config.app_id)
                .await
            {
                depot_sources::ProbeOutcome::Found => {
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("branch_found".to_string());
                    event.app_id = Some(config.app_id.clone());
                    event.last_updated = Some("Source: configured manifest source".to_string());
                    event.key = Some("events.branchFoundSources".to_string());
                    emit_progress(sink, &event);
                }
                depot_sources::ProbeOutcome::Missing => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        format!(
                            "App {} is not present in any configured manifest source.",
                            config.app_id
                        ),
                        "events.appMissing",
                        serde_json::json!({ "app": config.app_id }),
                    );
                    event.diag = Some(diag::summarize(
                        &[diag::DepotDiag::failed_at(
                            diag::Stage::SourceProbe,
                            diag::NOT_FOUND,
                            diag::SourceKind::DepotSource,
                        )],
                        &[],
                        started.elapsed().as_secs(),
                        engine_label,
                    ));
                    emit_progress(sink, &event);
                    return Ok(());
                }
                depot_sources::ProbeOutcome::Inconclusive(class) => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        format!(
                            "Could not reach your manifest sources to check for app {} ({}). \
                             This is a problem with the source, not with the app — try again shortly.",
                            config.app_id, class
                        ),
                        "events.sourcesUnreachable",
                        serde_json::json!({ "app": config.app_id, "reason": class }),
                    );
                    event.diag = Some(diag::summarize(
                        &[diag::DepotDiag::failed_at(
                            diag::Stage::SourceProbe,
                            class,
                            diag::SourceKind::DepotSource,
                        )],
                        &[],
                        started.elapsed().as_secs(),
                        engine_label,
                    ));
                    emit_progress(sink, &event);
                    return Ok(());
                }
                depot_sources::ProbeOutcome::NoSources => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        "No usable manifest sources configured. Add one in Settings → Sources & network → Depot Sources."
                            .to_string(),
                        "events.noUsableSources",
                        serde_json::json!({}),
                    );
                    event.diag = Some(diag::summarize(
                        &[diag::DepotDiag::failed(
                            diag::Stage::SourceProbe,
                            diag::NO_SOURCES,
                        )],
                        &[],
                        started.elapsed().as_secs(),
                        engine_label,
                    ));
                    emit_progress(sink, &event);
                    return Ok(());
                }
            }
        }
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let total_manifests = config.depots.len();
    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("downloading_manifests".to_string());
    event.total = Some(total_manifests);
    emit_progress(sink, &event);

    let mut manifest_results: Vec<(String, bool)> = Vec::new();
    let mut manifest_diags: Vec<diag::DepotDiag> = Vec::new();

    let manifest_source_kind = if is_ryuu {
        diag::SourceKind::Ryuu
    } else if is_hubcap {
        diag::SourceKind::Hubcap
    } else {
        diag::SourceKind::DepotSource
    };

    for depot in &uploaded_depots {
        if let Some(ref uploaded_path) = depot.uploaded_manifest_path {
            let manifest_id = depot
                .custom_manifest_id
                .as_deref()
                .unwrap_or(&depot.manifest_id);
            let filename = format!("{}_{}.manifest", depot.depot_id, manifest_id);
            let dest_path = work_dir.join(&filename);

            match tokio::fs::copy(uploaded_path, &dest_path).await {
                Ok(_) => {
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("downloading_manifest".to_string());
                    event.depot_id = Some(depot.depot_id.clone());
                    event.manifest_id = Some(manifest_id.to_string());
                    event.filename = Some(filename);
                    event.localized(
                        "Using uploaded manifest file".to_string(),
                        "events.usingUploaded",
                        serde_json::json!({}),
                    );
                    emit_progress(sink, &event);
                    manifest_results.push((depot.depot_id.clone(), true));
                    manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::Uploaded));
                }
                Err(e) => {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.depot_id = Some(depot.depot_id.clone());
                    event.localized(
                        format!(
                            "Failed to use uploaded manifest for depot {}: {}",
                            depot.depot_id, e
                        ),
                        "events.uploadedFailed",
                        serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                    );
                    emit_progress(sink, &event);
                    manifest_results.push((depot.depot_id.clone(), false));
                    manifest_diags.push(diag::DepotDiag::failed_at(
                        diag::Stage::Disk,
                        diag::IO,
                        diag::SourceKind::Uploaded,
                    ));
                }
            }
        }
    }

    for depot in &standard_depots {
        if use_native {
            manifest_results.push((depot.depot_id.clone(), true));
            manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::SteamDirect));
            continue;
        }
        if check_cancelled(state, job_id).await {
            return Ok(());
        }

        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("downloading_manifest".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.manifest_id = Some(depot.manifest_id.clone());
        emit_progress(sink, &event);

        let manifest_result = if is_ryuu {
            ryuu_api::copy_cached_manifest(
                app_data_dir,
                &config.app_id,
                &depot.depot_id,
                &depot.manifest_id,
                &work_dir,
            )
            .await
        } else if is_hubcap {
            hubcap_api::copy_cached_manifest(
                app_data_dir,
                &config.app_id,
                &depot.depot_id,
                &depot.manifest_id,
                &work_dir,
            )
            .await
        } else {
            depot_sources::download_manifest_file(
                &state.http_client,
                &depot_sources_list,
                &config.app_id,
                &depot.depot_id,
                &depot.manifest_id,
                &work_dir,
            )
            .await
        };

        match manifest_result {
            Ok(_) => {
                manifest_results.push((depot.depot_id.clone(), true));
                manifest_diags.push(diag::DepotDiag::ok(manifest_source_kind));
            }
            Err(e) => {
                let mut event = ProgressEvent::new("error", job_id);
                event.depot_id = Some(depot.depot_id.clone());
                event.localized(
                    format!(
                        "Failed to download manifest for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.manifestFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                );
                emit_progress(sink, &event);
                manifest_results.push((depot.depot_id.clone(), false));
                let (stage, class) = diag::classify_pipeline_error(&e);
                manifest_diags.push(diag::DepotDiag::failed_at(
                    stage,
                    class,
                    manifest_source_kind,
                ));
            }
        }
    }

    const MANIFEST_HUB_SPACING_MS: u64 = 2000;
    for (idx, depot) in custom_depots.iter().enumerate() {
        if use_native {
            manifest_results.push((depot.depot_id.clone(), true));
            manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::SteamDirect));
            continue;
        }
        if check_cancelled(state, job_id).await {
            return Ok(());
        }

        if idx > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(MANIFEST_HUB_SPACING_MS)).await;
            if check_cancelled(state, job_id).await {
                return Ok(());
            }
        }

        let manifest_id = depot
            .custom_manifest_id
            .as_deref()
            .unwrap_or(&depot.manifest_id);

        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("downloading_manifest_hub".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.manifest_id = Some(manifest_id.to_string());
        emit_progress(sink, &event);

        let api_key = config.manifest_hub_api_key.as_deref().unwrap_or_default();

        let mut last_err: Option<String> = None;
        for attempt in 0..3 {
            match manifest_hub_api::download_from_manifest_hub(
                &state.http_client,
                &config.app_id,
                &depot.depot_id,
                manifest_id,
                &work_dir,
                api_key,
            )
            .await
            {
                Ok(_) => {
                    last_err = None;
                    break;
                }
                Err(e) => {
                    let is_rate_limited = e.contains("429")
                        || e.to_lowercase().contains("too many requests")
                        || e.contains("error code: 1015");
                    last_err = Some(e);
                    if !is_rate_limited || attempt == 2 {
                        break;
                    }
                    let backoff_ms = 4000u64 << attempt;
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("manifest_hub_rate_limited".to_string());
                    event.depot_id = Some(depot.depot_id.clone());
                    event.localized(
                        format!(
                            "ManifestHub rate-limited depot {} — backing off {}s before retry",
                            depot.depot_id,
                            backoff_ms / 1000
                        ),
                        "events.rateLimited",
                        serde_json::json!({ "depot": depot.depot_id, "secs": backoff_ms / 1000 }),
                    );
                    emit_progress(sink, &event);
                    tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                    if check_cancelled(state, job_id).await {
                        return Ok(());
                    }
                }
            }
        }

        match last_err {
            None => {
                manifest_results.push((depot.depot_id.clone(), true));
                manifest_diags.push(diag::DepotDiag::ok(diag::SourceKind::ManifestHub));
            }
            Some(e) => {
                let mut event = ProgressEvent::new("error", job_id);
                event.depot_id = Some(depot.depot_id.clone());
                event.localized(
                    format!(
                        "Failed to download custom manifest for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.customManifestFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                );
                emit_progress(sink, &event);
                manifest_results.push((depot.depot_id.clone(), false));
                let class = if e.contains("429")
                    || e.to_lowercase().contains("too many requests")
                    || e.contains("error code: 1015")
                {
                    diag::RATE_LIMITED
                } else {
                    diag::classify_pipeline_error(&e).1
                };
                manifest_diags.push(diag::DepotDiag::failed_at(
                    diag::Stage::ManifestFetch,
                    class,
                    diag::SourceKind::ManifestHub,
                ));
            }
        }
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let success_count = manifest_results.iter().filter(|(_, s)| *s).count();
    if success_count == 0 && !manifest_results.is_empty() {
        let error_msg = "All manifest downloads failed".to_string();
        let mut event = ProgressEvent::new("error", job_id);
        event.localized(
            error_msg.clone(),
            "events.allManifestsFailed",
            serde_json::json!({}),
        );
        event.diag = Some(diag::summarize(
            &manifest_diags,
            &diag::tried_from_diags(&manifest_diags),
            started.elapsed().as_secs(),
            engine_label,
        ));
        emit_progress(sink, &event);

        let entry = history::HistoryEntry {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: config.app_id.clone(),
            game_name: _game_name.map(|s| s.to_string()),
            header_image: _header_image.map(|s| s.to_string()),
            depot_count: config.depots.len(),
            depots_downloaded: 0,
            status: "failed".to_string(),
            download_dir: work_dir.to_string_lossy().to_string(),
            started_at: _started_at.to_rfc3339(),
            completed_at: Some(chrono::Utc::now().to_rfc3339()),
            source_repo: None,
            depot_ids: config.depots.iter().map(|d| d.depot_id.clone()).collect(),
            resume_payload: None,
            size_bytes: None,
        };
        if let Err(err) = history::add_entry(app_data_dir, entry).await {
            eprintln!(
                "[Download] Failed to record failed download in history: {}",
                err
            );
        }

        return Ok(());
    }

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    active.step("keys");
    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("generating_keys".to_string());
    emit_progress(sink, &event);

    let mut depot_infos: Vec<DepotInfo> = config
        .depots
        .iter()
        .map(|d| {
            let key = d.input_key(config.key_vdf_keys.as_ref()).map(str::to_owned);
            DepotInfo {
                depot_id: d
                    .depot_id
                    .parse()
                    .expect("depot IDs are validated at entry"),
                depot_key: key,
                manifest_id: Some(
                    d.custom_manifest_id
                        .as_deref()
                        .unwrap_or(&d.manifest_id)
                        .to_string(),
                ),
                size_bytes: None,
            }
        })
        .collect();

    if !is_cached_manifest_source && depot_infos.iter().any(|d| d.depot_key.is_none()) {
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("downloading_keyvdf".to_string());
        emit_progress(sink, &event);

        match depot_sources::download_text_file(
            &state.http_client,
            &depot_sources_list,
            &config.app_id,
            "key.vdf",
        )
        .await
        {
            Ok(vdf_content) => {
                let vdf_keys = crate::services::vdf_parser::parse_key_vdf(&vdf_content, None);
                for depot in &mut depot_infos {
                    if depot.depot_key.is_none() {
                        if let Some(key) = vdf_keys.get(&depot.depot_id.to_string()) {
                            depot.depot_key = Some(key.clone());
                        }
                    }
                }
            }
            Err(e) => {
                eprintln!("[Download] Key.vdf download/parse skipped: {}", e);
            }
        }
    }

    let keys_result = depot_keys_generator::generate_depot_keys(
        config.app_id.parse().expect("app_id is validated at entry"),
        &depot_infos,
        Some(folder_name),
        base_dir,
    )
    .await?;

    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("keys_generated".to_string());
    event.depot_count = Some(keys_result.depot_count);
    emit_progress(sink, &event);

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    let successful_depot_ids: Vec<String> = manifest_results
        .iter()
        .filter(|(_, s)| *s)
        .map(|(id, _)| id.clone())
        .collect();

    let mut run_depots: Vec<DepotRunConfig> = config
        .depots
        .iter()
        .filter(|d| successful_depot_ids.contains(&d.depot_id))
        .map(|d| DepotRunConfig {
            depot_id: d.depot_id.clone(),
            manifest_id: d
                .custom_manifest_id
                .as_deref()
                .unwrap_or(&d.manifest_id)
                .to_string(),
            display_name: d.display_name.clone(),
        })
        .collect();
    if merged {
        run_depots.sort_by_key(|d| d.depot_id.parse::<u64>().unwrap_or(u64::MAX));
    }

    active.step("download");
    let mut event = ProgressEvent::new("status", job_id);
    event.step = Some("starting_downloader".to_string());
    event.total = Some(run_depots.len());
    emit_progress(sink, &event);

    let settings = crate::services::settings::load_settings(app_data_dir).await;
    let speed_limit_text = config
        .speed_limit
        .as_deref()
        .unwrap_or(&settings.download_speed_limit);
    let speed_limit = crate::services::speed_limit::parse_speed_limit(speed_limit_text)?;
    crate::services::speed_limit::set_limit(speed_limit);
    let server_choice = match config.download_server.as_deref() {
        Some(v) => crate::services::cdn_servers::parse_override(v)?,
        None => crate::services::cdn_servers::ServerChoice::from_settings(settings.download_region, &settings.download_server),
    };
    crate::services::cdn_servers::set_choice(server_choice.clone());
    let mut extra_args = if settings.dd_extra_args.is_empty() {
        vec![
            "-max-downloads".to_string(),
            "8".to_string(),
            "-verify-all".to_string(),
        ]
    } else {
        settings.dd_extra_args.clone()
    };
    if let Some(cell) = server_choice.cell() {
        if !extra_args.iter().any(|a| a.eq_ignore_ascii_case("-cellid")) {
            extra_args.push("-cellid".to_string());
            extra_args.push(cell.to_string());
        }
    }

    let download_results = if use_native {
        run_native_pipeline(
            sink,
            state,
            &config.app_id,
            &run_depots,
            &depot_infos,
            &work_dir,
            job_id,
            config.manifest_hub_api_key.as_deref(),
            &depot_sources_list,
            is_hubcap,
            is_hubcap
                || (config.mode.as_deref() == Some("search")
                    && config.source_type.as_deref() != Some("ryuu")
                    && !depot_sources_list.is_empty()),
            app_data_dir,
            settings.native_chunk_concurrency,
            config.update_target().is_some(),
            config.resume_mode.as_deref() == Some("fast") && !config.repair,
            config.repair,
            merged,
            settings.max_retries,
        )
        .await?
    } else {
        if !merged {
            let mut jobs = state.active_jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                for depot in run_depots.iter() {
                    let p = work_dir
                        .join("depots")
                        .join(&depot.depot_id)
                        .to_string_lossy()
                        .to_string();
                    if !job.depot_dirs.contains(&p) {
                        job.depot_dirs.push(p);
                    }
                }
                let p = work_dir
                    .join("depots")
                    .join(".DepotDownloader")
                    .to_string_lossy()
                    .to_string();
                if !job.depot_dirs.contains(&p) {
                    job.depot_dirs.push(p);
                }
            }
        }
        let exe_path = depot_runner::get_exe_path_async().await?;
        depot_runner::run_all_depots(
            sink,
            &exe_path,
            &config.app_id,
            &run_depots,
            &work_dir,
            &extra_args,
            job_id,
            state,
            merged,
            settings.max_retries,
        )
        .await?
    };

    if check_cancelled(state, job_id).await {
        return Ok(());
    }

    for dd_cache in [work_dir.join("depots").join(".DepotDownloader"), work_dir.join(".DepotDownloader")] {
        if dd_cache.exists() {
            if let Err(e) = tokio::fs::remove_dir_all(&dd_cache).await {
                eprintln!("[Cleanup] Failed to remove .DepotDownloader cache: {}", e);
            }
        }
    }

    let dl_success_count = download_results
        .iter()
        .filter(|r| r["success"].as_bool().unwrap_or(false))
        .count();
    let selected_total = config.depots.len();
    let outcome = diag::Outcome::from_counts(dl_success_count, selected_total);
    if dl_success_count > 0 {
        let succeeded: Vec<String> = download_results
            .iter()
            .filter(|r| r["success"].as_bool().unwrap_or(false))
            .filter_map(|r| r["depotId"].as_str().map(String::from))
            .collect();
        if merged {
            record_dlc_choice(state, config, &work_dir, &succeeded).await;
        }
    }

    let mut all_diags = diag::from_download_results(
        &download_results,
        if use_native {
            diag::SourceKind::SteamDirect
        } else {
            manifest_source_kind
        },
    );
    all_diags.extend(manifest_diags.iter().filter(|d| !d.ok).copied());

    let mut event = ProgressEvent::new("complete", job_id);
    let complete_ok = matches!(outcome, diag::Outcome::Complete);
    event.localized(
        if complete_ok {
            format!(
                "Download complete. {}/{} depots downloaded successfully.",
                dl_success_count, selected_total
            )
        } else {
            format!(
                "Download incomplete — {}/{} depots downloaded. The rest could not be fetched.",
                dl_success_count, selected_total
            )
        },
        if complete_ok {
            "events.downloadComplete"
        } else {
            "events.downloadIncomplete"
        },
        serde_json::json!({ "ok": dl_success_count, "total": selected_total }),
    );
    let elapsed = started.elapsed();
    let mut summary = diag::summarize(
        &all_diags,
        &diag::tried_from_results(&download_results),
        elapsed.as_secs(),
        engine_label,
    );
    if let Some(job) = state.active_jobs.lock().await.get(job_id) {
        job.transfer.append(&mut summary);
    }
    if use_native && summary["speed_limited"] != true && complete_ok && speed_limit.is_none() && crate::services::speed_limit::current_limit().is_none() {
        if let Some(bucket) = diag::write_rate_bucket(&download_results, elapsed) {
            summary["write_mib_s"] = serde_json::json!(bucket);
        }
    }
    event.results = Some(serde_json::Value::Array(download_results));
    event.diag = Some(summary);
    emit_progress(sink, &event);

    let status = outcome.as_str();
    if status == "failed" {
        let entry = history::HistoryEntry {
            id: uuid::Uuid::new_v4().to_string(),
            app_id: config.app_id.clone(),
            game_name: _game_name.map(|s| s.to_string()),
            header_image: _header_image.map(|s| s.to_string()),
            depot_count: run_depots.len(),
            depots_downloaded: dl_success_count,
            status: status.to_string(),
            download_dir: work_dir.to_string_lossy().to_string(),
            started_at: _started_at.to_rfc3339(),
            completed_at: Some(chrono::Utc::now().to_rfc3339()),
            source_repo: None,
            depot_ids: run_depots.iter().map(|d| d.depot_id.clone()).collect(),
            resume_payload: None,
            size_bytes: None,
        };
        if let Err(err) = history::add_entry(app_data_dir, entry).await {
            eprintln!("[Download] Failed to record failed job in history: {}", err);
        }
    }

    {
        let mut jobs = state.active_jobs.lock().await;
        if let Some(job) = jobs.get_mut(job_id) {
            job.status = "complete".to_string();
        }
    }

    Ok(())
}
