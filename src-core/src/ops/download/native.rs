use super::*;

pub(super) fn prepare_native_depot(
    depot: &DepotRunConfig,
    depot_infos: &[DepotInfo],
) -> Result<(u32, u64, [u8; 32]), String> {
    let depot_id_u: u32 = depot
        .depot_id
        .parse()
        .map_err(|_| format!("invalid depot id '{}'", depot.depot_id))?;
    let manifest_id_u = depot
        .manifest_id
        .trim()
        .parse::<std::num::NonZeroU64>()
        .map_err(|_| format!("invalid manifest id '{}'", depot.manifest_id))?
        .get();
    let info = depot_infos
        .iter()
        .find(|d| d.depot_id.to_string() == depot.depot_id)
        .ok_or_else(|| format!("depot {} missing DepotInfo / key", depot.depot_id))?;
    let key_hex = info
        .depot_key
        .as_ref()
        .ok_or_else(|| format!("depot {} has no key", depot.depot_id))?;
    let key_bytes = hex::decode(key_hex.trim())
        .map_err(|e| format!("depot {} key hex invalid: {}", depot.depot_id, e))?;
    if key_bytes.len() != 32 {
        return Err(format!("depot {} key length != 32 bytes", depot.depot_id));
    }
    let mut depot_key = [0u8; 32];
    depot_key.copy_from_slice(&key_bytes);
    Ok((depot_id_u, manifest_id_u, depot_key))
}

pub(super) fn manifest_can_help(error: &str) -> bool {
    let (stage, class) = diag::classify_pipeline_error(error);
    !crate::services::net::is_connection_problem(error)
        && matches!(
            (stage, class),
            (diag::Stage::ManifestCode | diag::Stage::ManifestFetch, diag::NOT_FOUND)
                | (diag::Stage::ManifestDecode, diag::DECODE)
                | (diag::Stage::SourceProbe, diag::NO_SOURCES)
        )
}

pub(super) fn retryable_depot_error(error: &str) -> bool {
    let (stage, class) = diag::classify_pipeline_error(error);
    if matches!(class, diag::RATE_LIMITED | diag::UNAUTHORIZED | diag::CANCELLED)
        || matches!(stage, diag::Stage::Disk | diag::Stage::DepotKey)
    {
        return false;
    }
    crate::services::net::is_connection_problem(error)
        || matches!((stage, class),
            (diag::Stage::ManifestFetch, diag::SERVER_ERROR | diag::TIMEOUT)
            | (diag::Stage::CdnToken, diag::DISCOVERY | diag::NOT_FOUND | diag::TIMEOUT))
}

pub(super) async fn run_native_pipeline(
    sink: &Sink,
    state: &AppState,
    app_id: &str,
    run_depots: &[DepotRunConfig],
    depot_infos: &[DepotInfo],
    work_dir: &Path,
    job_id: &str,
    mh_api_key: Option<&str>,
    depot_sources_list: &[String],
    is_hubcap: bool,
    source_first: bool,
    app_data_dir: &Path,
    chunk_concurrency: u32,
    update_mode: bool,
    trust_checkpoint: bool,
    repair: bool,
    merged: bool,
    max_retries: u32,
) -> Result<Vec<serde_json::Value>, String> {
    let app_id_u: u32 = app_id
        .parse()
        .map_err(|_| format!("invalid app id '{}'", app_id))?;
    let session = state.steam_session.clone();
    let mut results: Vec<serde_json::Value> = Vec::with_capacity(run_depots.len());

    let (cancel_flag, pause_flag) = {
        let mut jobs = state.active_jobs.lock().await;
        match jobs.get_mut(job_id) {
            Some(j) => {
                for depot in run_depots.iter().filter(|_| !merged) {
                    let folder = depot
                        .display_name
                        .as_deref()
                        .filter(|n| !n.trim().is_empty())
                        .map(|n| format!("{} - {}", sanitize_folder_segment(n), depot.depot_id))
                        .unwrap_or_else(|| depot.depot_id.clone());
                    let p = work_dir
                        .join("depots")
                        .join(&folder)
                        .to_string_lossy()
                        .to_string();
                    if !j.depot_dirs.contains(&p) {
                        j.depot_dirs.push(p);
                    }
                }
                (j.cancel_flag.clone(), j.pause_flag.clone())
            }
            None => (
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
                Arc::new(std::sync::atomic::AtomicBool::new(false)),
            ),
        }
    };

    let mut rewritten: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut any_success = false;
    let mut connection_failures = 0usize;
    let max_retries = max_retries.min(10);
    for (idx, depot) in run_depots.iter().enumerate() {
        if check_cancelled(state, job_id).await {
            return Ok(results);
        }

        let (depot_id_u, manifest_id_u, depot_key) = match prepare_native_depot(depot, depot_infos) {
            Ok(prepared) => prepared,
            Err(e) => {
                let e = match session.key_error(&depot.depot_id) {
                    Some(reason) => account_key_error(&depot.depot_id, &reason),
                    None => e,
                };
                let mut err_event = ProgressEvent::new("error", job_id);
                err_event.localized(
                    format!(
                        "Native download failed for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.nativeFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e }),
                );
                err_event.depot_id = Some(depot.depot_id.clone());
                emit_progress(sink, &err_event);
                results.push(serde_json::json!({
                    "depotId": depot.depot_id,
                    "success": false,
                    "error": e,
                    "sourcesTried": Vec::<&str>::new(),
                }));
                continue;
            }
        };

        let installed = install_state::load(work_dir, &depot.depot_id);
        let overwritten_by_earlier = merged
            && installed.as_ref().is_some_and(|i| {
                i.files
                    .iter()
                    .any(|f| rewritten.contains(&install_state::normalize(f).to_lowercase()))
            });
        if update_mode
            && !repair
            && !overwritten_by_earlier
            && installed
                .as_ref()
                .is_some_and(|i| i.manifest_id == depot.manifest_id)
        {
            let mut event = ProgressEvent::new("status", job_id);
            event.step = Some("depot_up_to_date".to_string());
            event.depot_id = Some(depot.depot_id.clone());
            event.manifest_id = Some(depot.manifest_id.clone());
            event.localized(
                format!(
                    "Depot {} is already up to date (manifest {})",
                    depot.depot_id, depot.manifest_id
                ),
                "events.depotUpToDate",
                serde_json::json!({ "depot": depot.depot_id, "manifest": depot.manifest_id }),
            );
            emit_progress(sink, &event);
            let mut done = ProgressEvent::new("depot_complete", job_id);
            done.depot_id = Some(depot.depot_id.clone());
            done.current = Some(idx + 1);
            done.total = Some(run_depots.len());
            emit_progress(sink, &done);
            results.push(serde_json::json!({
                "depotId": depot.depot_id,
                "success": true,
                "filesWritten": 0,
                "bytesWritten": 0,
                "downloadedBytes": 0,
                "upToDate": true,
                "sourcesTried": Vec::<&str>::new(),
            }));
            any_success = true;
            continue;
        }

        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("running_downloader".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.current = Some(idx + 1);
        event.total = Some(run_depots.len());
        event.command = Some(format!(
            "[native] depot {} manifest {}",
            depot.depot_id, depot.manifest_id
        ));
        event.key = Some("events.nativeStart".to_string());
        event.params = Some(serde_json::json!({ "depot": depot.depot_id, "manifest": depot.manifest_id }));
        emit_progress(sink, &event);

        let sink_cb = sink.clone();
        let depot_id_str = depot.depot_id.clone();
        let job_id_owned = job_id.to_string();
        let progress_cb = move |p: NativeDownloadProgress| {
            sink_cb.emit(
                DOWNLOAD_PROGRESS,
                serde_json::json!({
                    "type": "output",
                    "jobId": job_id_owned,
                    "depotId": depot_id_str,
                    "output": format!("{:.2}% depots/{}/", p.percent, p.depot_id),
                    "stream": "stdout",
                    "completedBytes": p.completed_bytes,
                    "totalBytes": p.total_bytes,
                    "networkBytes": p.network_bytes,
                    "skippedChunks": p.skipped_chunks,
                    "skippedBytes": p.skipped_bytes,
                    "completedChunks": p.completed_chunks,
                    "totalChunks": p.total_chunks,
                    "percent": p.percent,
                }),
            );
        };

        let depot_folder_name = depot
            .display_name
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .map(|n| format!("{} - {}", sanitize_folder_segment(n), depot.depot_id))
            .unwrap_or_else(|| depot.depot_id.clone());
        let depot_out = if merged {
            work_dir.to_path_buf()
        } else {
            work_dir.join("depots").join(&depot_folder_name)
        };
        if !merged {
            let mut jobs = state.active_jobs.lock().await;
            if let Some(job) = jobs.get_mut(job_id) {
                let p = depot_out.to_string_lossy().to_string();
                if !job.depot_dirs.contains(&p) {
                    job.depot_dirs.push(p);
                }
            }
        }

        let resume_opts = ResumeOptions {
            checkpoint: Some(work_dir.join(format!(".smd-depot-{}.resume.json", depot.depot_id))),
            manifest_id: depot.manifest_id.clone(),
            trust_checkpoint: trust_checkpoint && !update_mode,
        };
        let mut sources_tried: Vec<&'static str> = Vec::new();
        let mut no_fallback_left: Option<&'static str>;

        let mut attempt_no: u32 = 0;
        let attempt_outcome = loop {
        if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(results);
        }
        attempt_no += 1;
        no_fallback_left = None;
        let manifest_already_on_disk = work_dir
            .join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id))
            .exists();
        let outcome = if manifest_already_on_disk {
            sources_tried.push(diag::SourceKind::Cached.as_str());
            emit_manifest_source(
                sink,
                job_id,
                &depot.depot_id,
                "cached",
                "Using cached manifest already on disk",
                "events.src.cached",
                serde_json::json!({}),
            );
            let path = work_dir.join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id));
            match tokio::fs::read(&path).await {
                Ok(bytes) => {
                    download_depot_from_local_manifest(
                        state.http_client.clone(),
                        session.clone(),
                        app_id_u,
                        depot_id_u,
                        depot_key,
                        bytes,
                        depot_out.clone(),
                        cancel_flag.clone(),
                        pause_flag.clone(),
                        progress_cb.clone(),
                        chunk_concurrency,
                        resume_opts.clone(),
                    )
                    .await
                }
                Err(e) => Err(format!("read cached manifest failed: {}", e)),
            }
        } else {
            let mut first_result = None;
            if source_first {
                let path = work_dir.join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id));
                let fetched = if is_hubcap {
                    sources_tried.push(diag::SourceKind::Hubcap.as_str());
                    emit_manifest_source(sink, job_id, &depot.depot_id, "hubcap_fallback", "Using the manifest from the Hubcap cache", "events.src.hubcapFirst", serde_json::json!({}));
                    hubcap_api::copy_cached_manifest(app_data_dir, app_id, &depot.depot_id, &depot.manifest_id, work_dir)
                        .await
                        .map(|_| path)
                } else {
                    sources_tried.push(diag::SourceKind::DepotSource.as_str());
                    emit_manifest_source(sink, job_id, &depot.depot_id, "depot_source_fallback", "Loading the manifest from the depot source", "events.src.depotSourceFirst", serde_json::json!({}));
                    depot_sources::download_manifest_file(&state.http_client, depot_sources_list, app_id, &depot.depot_id, &depot.manifest_id, work_dir).await
                };
                match fetched.and_then(|p| std::fs::read(&p).map_err(|e| format!("read manifest from disk failed: {}", e))) {
                    Ok(bytes) => {
                        let r = download_depot_from_local_manifest(
                            state.http_client.clone(),
                            session.clone(),
                            app_id_u,
                            depot_id_u,
                            depot_key,
                            bytes,
                            depot_out.clone(),
                            cancel_flag.clone(),
                            pause_flag.clone(),
                            progress_cb.clone(),
                            chunk_concurrency,
                            resume_opts.clone(),
                        )
                        .await;
                        let decided = !r.as_ref().is_err_and(|error| manifest_can_help(error));
                        if decided {
                            first_result = Some(r);
                        } else if let Err(e) = r {
                            emit_manifest_source(sink, job_id, &depot.depot_id, "steam", &format!("The source manifest did not work ({}). Fetching it directly from Steam.", e), "events.src.steamAfterSource", serde_json::json!({ "manifest": depot.manifest_id, "error": e }));
                        }
                    }
                    Err(e) => {
                        emit_manifest_source(sink, job_id, &depot.depot_id, "steam", &format!("The source has no manifest {} ({}). Fetching it directly from Steam.", depot.manifest_id, e), "events.src.steamAfterSource", serde_json::json!({ "manifest": depot.manifest_id, "error": e }));
                    }
                }
            }
            let mut steam_result = match first_result {
                Some(r) => r,
                None => {
                    sources_tried.push(diag::SourceKind::SteamDirect.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "steam",
                        "Fetching manifest directly from Steam CDN",
                        "events.src.steam",
                        serde_json::json!({}),
                    );
                    download_depot_native(
                        state.http_client.clone(),
                        session.clone(),
                        app_id_u,
                        depot_id_u,
                        manifest_id_u,
                        depot_key,
                        depot_out.clone(),
                        cancel_flag.clone(),
                        pause_flag.clone(),
                        progress_cb.clone(),
                        chunk_concurrency,
                        resume_opts.clone(),
                    )
                    .await
                }
            };

            if let Some(steam_err) = steam_result.as_ref().err().filter(|e| !source_first && manifest_can_help(e)).cloned() {
                let mut source_attempt: Option<Result<std::path::PathBuf, String>> = None;

                if is_hubcap {
                    sources_tried.push(diag::SourceKind::Hubcap.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "hubcap_fallback",
                        &format!("Steam direct failed ({}). Trying Hubcap cache.", steam_err),
                        "events.src.hubcap",
                        serde_json::json!({ "error": steam_err }),
                    );
                    let path =
                        work_dir.join(format!("{}_{}.manifest", depot.depot_id, depot.manifest_id));
                    source_attempt = Some(
                        hubcap_api::copy_cached_manifest(
                            app_data_dir,
                            app_id,
                            &depot.depot_id,
                            &depot.manifest_id,
                            work_dir,
                        )
                        .await
                        .map(|_| path),
                    );
                } else if !depot_sources_list.is_empty() {
                    sources_tried.push(diag::SourceKind::DepotSource.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "depot_source_fallback",
                        &format!(
                            "Steam direct failed ({}). Falling back to configured manifest source.",
                            steam_err
                        ),
                        "events.src.depotSource",
                        serde_json::json!({ "error": steam_err }),
                    );
                    source_attempt = Some(
                        depot_sources::download_manifest_file(
                            &state.http_client,
                            depot_sources_list,
                            app_id,
                            &depot.depot_id,
                            &depot.manifest_id,
                            work_dir,
                        )
                        .await,
                    );
                }

                if let Some(result) = source_attempt {
                    match result {
                        Ok(path) => match tokio::fs::read(&path).await {
                            Ok(bytes) => {
                                let sink_cb3 = sink.clone();
                                let depot_id_str3 = depot.depot_id.clone();
                                let job_id_owned3 = job_id.to_string();
                                let progress_cb3 = move |p: NativeDownloadProgress| {
                                    sink_cb3.emit(
                                        DOWNLOAD_PROGRESS,
                                        serde_json::json!({
                                            "type": "output",
                                            "jobId": job_id_owned3,
                                            "depotId": depot_id_str3,
                                            "output": format!("{:.2}% depots/{}/", p.percent, p.depot_id),
                                            "stream": "stdout",
                                            "completedBytes": p.completed_bytes,
                                            "totalBytes": p.total_bytes,
                                            "networkBytes": p.network_bytes,
                                            "skippedChunks": p.skipped_chunks,
                                            "skippedBytes": p.skipped_bytes,
                                            "completedChunks": p.completed_chunks,
                                            "totalChunks": p.total_chunks,
                                            "percent": p.percent,
                                        }),
                                    );
                                };
                                steam_result = download_depot_from_local_manifest(
                                    state.http_client.clone(),
                                    session.clone(),
                                    app_id_u,
                                    depot_id_u,
                                    depot_key,
                                    bytes,
                                    depot_out.clone(),
                                    cancel_flag.clone(),
                                    pause_flag.clone(),
                                    progress_cb3,
                                    chunk_concurrency,
                                    resume_opts.clone(),
                                )
                                .await;
                            }
                            Err(e) => {
                                steam_result =
                                    Err(format!("read manifest from disk failed: {}", e));
                            }
                        },
                        Err(e) => {
                            steam_result = Err(format!("configured source failed: {}", e));
                        }
                    }
                }
            }

            if let Some(steam_err) = steam_result.as_ref().err().filter(|e| manifest_can_help(e)) {
                let key_opt = mh_api_key.filter(|k| !k.trim().is_empty());
                if key_opt.is_none() {
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "manifesthub_unavailable",
                        &format!(
                            "Manifest unavailable ({}). The optional ManifestHub fallback is not configured.",
                            steam_err
                        ),
                        "events.src.noKey",
                        serde_json::json!({ "error": steam_err }),
                    );
                    no_fallback_left = Some(if depot_sources_list.is_empty() {
                        "no manifest sources configured and No ManifestHub API key"
                    } else {
                        "No ManifestHub API key"
                    });
                }
                if let Some(key) = key_opt {
                    sources_tried.push(diag::SourceKind::ManifestHub.as_str());
                    emit_manifest_source(
                        sink,
                        job_id,
                        &depot.depot_id,
                        "manifesthub_fallback",
                        &format!(
                            "Previous sources failed ({}). Falling back to ManifestHub.",
                            steam_err
                        ),
                        "events.src.manifestHub",
                        serde_json::json!({ "error": steam_err }),
                    );
                    match manifest_hub_api::download_from_manifest_hub(
                        &state.http_client,
                        app_id,
                        &depot.depot_id,
                        &depot.manifest_id,
                        work_dir,
                        key,
                    )
                    .await
                    {
                        Ok(path) => match tokio::fs::read(&path).await {
                            Ok(bytes) => {
                                let sink_cb2 = sink.clone();
                                let depot_id_str2 = depot.depot_id.clone();
                                let job_id_owned2 = job_id.to_string();
                                let progress_cb2 = move |p: NativeDownloadProgress| {
                                    sink_cb2.emit(
                                        DOWNLOAD_PROGRESS,
                                        serde_json::json!({
                                            "type": "output",
                                            "jobId": job_id_owned2,
                                            "depotId": depot_id_str2,
                                            "output": format!("{:.2}% depots/{}/", p.percent, p.depot_id),
                                            "stream": "stdout",
                                            "completedBytes": p.completed_bytes,
                                            "totalBytes": p.total_bytes,
                                            "networkBytes": p.network_bytes,
                                            "skippedChunks": p.skipped_chunks,
                                            "skippedBytes": p.skipped_bytes,
                                            "completedChunks": p.completed_chunks,
                                            "totalChunks": p.total_chunks,
                                            "percent": p.percent,
                                        }),
                                    );
                                };
                                steam_result = download_depot_from_local_manifest(
                                    state.http_client.clone(),
                                    session.clone(),
                                    app_id_u,
                                    depot_id_u,
                                    depot_key,
                                    bytes,
                                    depot_out.clone(),
                                    cancel_flag.clone(),
                                    pause_flag.clone(),
                                    progress_cb2,
                                    chunk_concurrency,
                                    resume_opts.clone(),
                                )
                                .await;
                            }
                            Err(e) => {
                                steam_result =
                                    Err(format!("read MH manifest from disk failed: {}", e));
                            }
                        },
                        Err(e) => {
                            steam_result = Err(format!("ManifestHub fallback failed: {}", e));
                        }
                    }
                }
            }
            steam_result
        };
        let retry = match &outcome {
            Err(e) => attempt_no <= max_retries && retryable_depot_error(e),
            Ok(_) => false,
        };
        if !retry || check_cancelled(state, job_id).await {
            break outcome;
        }
        let mut event = ProgressEvent::new("status", job_id);
        event.step = Some("retrying_depot".to_string());
        event.depot_id = Some(depot.depot_id.clone());
        event.localized(
            format!(
                "Connection problem with depot {}, trying again ({}/{})",
                depot.depot_id, attempt_no, max_retries
            ),
            "events.depotRetry",
            serde_json::json!({ "depot": depot.depot_id, "attempt": attempt_no, "max": max_retries }),
        );
        emit_progress(sink, &event);
        for _ in 0..attempt_no * 10 {
            if cancel_flag.load(std::sync::atomic::Ordering::SeqCst) {
                return Ok(results);
            }
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
        };
        sources_tried.dedup();

        match attempt_outcome {
            Ok(outcome) => {
                let removed = finish_depot_install(
                    work_dir,
                    &depot_out,
                    &depot.depot_id,
                    &depot.manifest_id,
                    &depot_key,
                    installed.as_ref(),
                    &outcome.manifest_files,
                    update_mode,
                    merged,
                );
                if merged && outcome.files_written > 0 {
                    rewritten.extend(install_state::lower_set(&outcome.manifest_files));
                }
                if removed > 0 {
                    let mut event = ProgressEvent::new("status", job_id);
                    event.step = Some("removed_stale_files".to_string());
                    event.depot_id = Some(depot.depot_id.clone());
                    event.localized(
                        format!(
                            "Removed {} file(s) that are no longer part of depot {}",
                            removed, depot.depot_id
                        ),
                        "events.removedStale",
                        serde_json::json!({ "count": removed, "depot": depot.depot_id }),
                    );
                    emit_progress(sink, &event);
                }
                let mut done = ProgressEvent::new("depot_complete", job_id);
                done.depot_id = Some(depot.depot_id.clone());
                done.current = Some(idx + 1);
                done.total = Some(run_depots.len());
                emit_progress(sink, &done);
                any_success = true;
                connection_failures = 0;
                results.push(serde_json::json!({
                    "depotId": depot.depot_id,
                    "success": true,
                    "filesWritten": outcome.files_written,
                    "bytesWritten": outcome.bytes_written,
                    "downloadedBytes": outcome.downloaded_bytes,
                    "sourcesTried": sources_tried,
                }));
            }
            Err(e) => {
                let mut err_event = ProgressEvent::new("error", job_id);
                err_event.localized(
                    format!(
                        "Native download failed for depot {}: {}",
                        depot.depot_id, e
                    ),
                    "events.nativeFailed",
                    serde_json::json!({ "depot": depot.depot_id, "error": e.to_string() }),
                );
                err_event.depot_id = Some(depot.depot_id.clone());
                emit_progress(sink, &err_event);
                let connection_problem = crate::services::net::is_connection_problem(&e);
                let reported = match no_fallback_left {
                    Some(reason) => format!("{} ({})", reason, e),
                    None => e,
                };
                results.push(serde_json::json!({
                    "depotId": depot.depot_id,
                    "success": false,
                    "error": reported,
                    "sourcesTried": sources_tried,
                }));
                connection_failures = if connection_problem { connection_failures + 1 } else { 0 };
                let remaining = &run_depots[idx + 1..];
                if !any_success && connection_failures >= 2 && !remaining.is_empty() {
                    let mut event = ProgressEvent::new("error", job_id);
                    event.localized(
                        format!(
                            "No connection to Steam or any manifest source ({}). The remaining {} depot(s) were skipped. Check your internet connection, firewall, antivirus web protection, VPN or the proxy in the settings.",
                            reported,
                            remaining.len()
                        ),
                        "events.networkUnreachable",
                        serde_json::json!({ "reason": reported, "count": remaining.len() }),
                    );
                    emit_progress(sink, &event);
                    for skipped in remaining {
                        results.push(serde_json::json!({
                            "depotId": skipped.depot_id,
                            "success": false,
                            "error": "skipped: no connection",
                            "sourcesTried": Vec::<&str>::new(),
                        }));
                    }
                    break;
                }
            }
        }
    }

    Ok(results)
}
