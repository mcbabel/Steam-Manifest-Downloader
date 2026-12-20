use super::*;

pub fn refresh_emu_patch_version(app: &mut App) {
    let Some(target) = app.state.emu.edit_targets.first().map(|t| str_of(t, "path")) else { return app.ui.hide("emu-patch-version") };
    app.tasks.call("emu_patch_info", json!({ "target": target }), |app, info: Result<Value, String>| {
        let info = info.ok().filter(|i| i.is_object()).unwrap_or_else(|| json!({}));
        if let Some(variant) = info["variant"].as_str().filter(|v| matches!(*v, "regular" | "experimental")) {
            set_variant(app, variant);
        }
        let variant_key = match info["variant"].as_str() {
            Some("experimental") => Some("emulator.variantExperimental"),
            Some("regular") => Some("emulator.variantRegular"),
            _ => None,
        };
        let tag = str_of(&info, "tag");
        let shown_tag = tag.clone();
        app.ui.set_text_with(&app.i18n, "emu-patch-version-text", move |i18n| {
            if shown_tag.is_empty() {
                tr!(i18n, "emulator.patchedWithUnknown")
            } else {
                let variant = variant_key.map(|key| format!(" ({})", i18n.t(key))).unwrap_or_default();
                tr!(i18n, "emulator.patchedWith", tag = shown_tag, variant = variant)
            }
        });
        let latest = app.state.emu.release_info.as_ref().map(|i| str_of(i, "tag")).unwrap_or_default();
        let shown_latest = latest.clone();
        app.ui.set_text_with(&app.i18n, "btn-emu-update-gbe", move |i18n| tr!(i18n, "emulator.updateGbe", tag = shown_latest));
        app.ui.set_hidden("btn-emu-update-gbe", latest.is_empty() || latest == tag);
        app.ui.show("emu-patch-version");
        app.state.emu.patch_info = Some(info);
    });
}

pub(super) fn update_emu_in_place(app: &mut App) {
    if app.state.emu.edit_targets.is_empty() || app.state.emu.busy {
        return;
    }
    app.state.emu.selected_files = app.state.emu.edit_targets.iter().map(|t| str_of(t, "path")).collect();
    app.state.emu.selection_explicit = true;
    let known = app.state.emu.patch_info.as_ref().is_some_and(|i| !str_of(i, "tag").is_empty());
    app.emit_event("emu_gbe_updated", json!({ "from": if known { "known" } else { "unknown" } }));
    apply_emu_replacement(app);
}

pub fn refresh_emu_drm_restore(app: &mut App) {
    let Some(dir) = app.state.download_dir.clone() else { return };
    app.tasks.call("emu_drm_backups", json!({ "gameDir": dir }), |app, backups: Result<Vec<Value>, String>| {
        app.state.emu.drm_backups = backups.unwrap_or_default();
        app.ui.set_hidden("emu-drm-restore", app.state.emu.drm_backups.is_empty());
    });
}

pub(super) fn restore_one_drm(app: &mut App, path: String) {
    app.tasks.call("emu_restore_drm", json!({ "exe": path }), |app, result: Result<Value, String>| {
        match result {
            Ok(_) => {
                app.emit_event("drm_restored", json!({ "where": "single" }));
                let done = t!(app, "emulator.drmRestore.done");
                ui::show_toast(app, done, "success", 4000);
            }
            Err(error) => {
                let text = app.i18n.localize_error(&error);
                ui::show_toast(app, text, "error", 4000);
            }
        }
        refresh_emu_drm_restore(app);
        scan_for_drm(app);
    });
}

async fn restore_all_drm(tasks: &Tasks, dir: Option<String>) {
    let Some(dir) = dir else { return };
    let backups = tasks.invoke::<Vec<Value>>("emu_drm_backups", json!({ "gameDir": dir })).await.unwrap_or_default();
    let mut restored = 0;
    for backup in backups {
        if tasks.invoke_raw("emu_restore_drm", json!({ "exe": backup["path"] })).await.is_ok() {
            restored += 1;
        }
    }
    if restored > 0 {
        tasks.invoke_raw("emit_telemetry_event", json!({ "kind": "drm_restored", "props": { "where": "revert" } })).await.ok();
    }
}

fn collect_installed_app_ids(app: &App, main: &str) -> Vec<String> {
    app.state.parsed_data.as_ref().map(|d| d.all_app_ids.iter().filter(|id| !id.is_empty() && id.as_str() != main).cloned().collect()).unwrap_or_default()
}

pub(super) fn parse_emu_download_confirm(error: &str) -> Option<Value> {
    let info: Value = serde_json::from_str(error.strip_prefix(DOWNLOAD_CONFIRM)?).ok()?;
    info["platforms"].as_array().is_some_and(|list| !list.is_empty()).then_some(info)
}

fn patch_event(app: &App, outcome: &str, variant: &str, targets: &[Value], failures: usize, fail_class: Value) -> Value {
    json!({
        "entry": telemetry::emu_entry_point(app),
        "outcome": outcome,
        "variant": variant,
        "platforms": telemetry::emu_platform_mix(targets),
        "targets": telemetry::count_bucket(targets.len()),
        "failures": telemetry::count_bucket(failures),
        "fail_stage": if failures > 0 { Some("target") } else { None },
        "fail_class": fail_class,
    })
}

pub fn apply_emu_replacement(app: &mut App) {
    if app.state.emu.apply_complete {
        return progress::reset_app(app);
    }
    let cold_exe = extras::emu_cold_client_exe(app);
    let selected: Vec<Value> = get_selected_emu_targets(app).into_iter().filter(|t| cold_exe.is_none() || t["platform"] != "windows" || truthy(&t["loader"])).collect();
    if selected.is_empty() && cold_exe.is_none() {
        return set_emu_apply_status(app, "error", |i18n| tr!(i18n, "emulator.applyNoSelection"), None);
    }
    let app_id = current_app_id_for_emu(app);
    if app_id.is_empty() {
        return set_emu_apply_status(app, "error", |i18n| tr!(i18n, "emulator.applyError", message = "missing app id"), None);
    }
    set_emu_busy(app, true);
    set_emu_apply_status(app, "busy", |i18n| tr!(i18n, "emulator.applying"), None);
    let variant = selected_emu_variant(app);
    let gathered = fields::gather(app);
    let args = json!({
        "targets": selected,
        "variant": variant,
        "appId": app_id,
        "installedAppIds": collect_installed_app_ids(app, &app_id),
        "emuSettings": gathered.clone().unwrap_or_else(|| json!({})),
        "allowDownload": app.state.emu.allow_download,
        "preferLocal": app.state.emu.prefer_local,
        "coldclientExe": cold_exe,
    });
    let cold = cold_exe.is_some();
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        let outcome = tasks.invoke::<Vec<Value>>("emu_apply_replacement", args).await;
        match outcome {
            Ok(results) => {
                let total = results.len();
                let success = results.iter().filter(|r| truthy(&r["success"])).count();
                let failed = total - success;
                let done: Vec<Value> = results
                    .iter()
                    .filter(|r| truthy(&r["success"]))
                    .map(|r| selected.iter().find(|t| t["path"] == r["path"]).cloned().unwrap_or_else(|| json!({ "path": r["path"], "platform": "windows", "arch": "x64", "loader": true })))
                    .collect();
                let noted = results.clone();
                let picked = selected.clone();
                tasks
                    .ask(move |app| {
                        app.state.emu.allow_download = false;
                        app.state.emu.prefer_local = false;
                        if cold || noted.iter().any(|r| truthy(&r["shortcut"])) {
                            extras::note_emu_cold_client(app, &noted, cold);
                        }
                        let class = telemetry::emu_fail_class(&noted).map(Value::from).unwrap_or(Value::Null);
                        let event = patch_event(app, telemetry::emu_outcome(success, total), variant, &picked, failed, class);
                        app.emit_event("patch_applied", event);
                    })
                    .await;
                if failed == 0 {
                    let plain: Vec<Value> = done.iter().filter(|t| !truthy(&t["loader"])).cloned().collect();
                    let bypass = sync_emu_bypass(&tasks, plain).await;
                    let (key, game_data, controller) = tasks.ask(|app| (app.ui.value("emu-webapi-key").trim().to_string(), app.ui.checked("emu-gamedata-toggle"), emu_controller_on(app))).await.unwrap_or_default();
                    if !key.is_empty() {
                        let _ = save_setting(&tasks, "steam_web_api_key", key).await;
                    }
                    let language = gathered.as_ref().and_then(|g| opt_str(g, "language"));
                    let game_note = if game_data { Some(write_emu_game_data(&tasks, done.clone(), app_id.clone(), language).await) } else { None };
                    let controller_note = if controller { Some(write_emu_controller(&tasks, done.clone()).await) } else { None };
                    let dlc = results.iter().find_map(|r| r["dlcCount"].as_u64());
                    let standalone = tasks
                        .ask(move |app| {
                            let text = move |i18n: &I18n| {
                                let dlc_note = match dlc {
                                    Some(0) => format!("\n{}", i18n.t("emulator.dlcNone")),
                                    Some(count) => format!("\n{}", tr!(i18n, "emulator.dlcActivated", count = count)),
                                    None => String::new(),
                                };
                                let bypass = bypass(i18n);
                                let extra = if bypass.is_empty() { String::new() } else { format!("\n\n{bypass}") };
                                let game_note = game_note.as_ref().map(|note| format!("\n\n{}", note(i18n))).unwrap_or_default();
                                let controller_note = controller_note.as_ref().map(|note| format!("\n\n{}", note(i18n))).unwrap_or_default();
                                format!("{}{dlc_note}{extra}{game_note}{controller_note}", tr!(i18n, "emulator.applySuccess", count = success, total = total))
                            };
                            set_emu_apply_status(app, "success", text, None);
                            fields::save_last(app, gathered.as_ref());
                            if app.state.emu_edit_mode {
                                refresh_emu_patch_version(app);
                            } else if !app.state.emu_standalone {
                                app.state.emu.apply_complete = true;
                                app.ui.set_text_with(&app.i18n, "btn-emu-apply", |i18n| tr!(i18n, "emulator.goBackHome"));
                            }
                            app.state.emu_standalone && !app.state.emu_edit_mode
                        })
                        .await
                        .unwrap_or(false);
                    if standalone {
                        refresh_emu_scan_in_place(&tasks).await;
                    }
                    tasks.ask(extras::sync_emu_after_patch).await;
                } else {
                    let standalone = tasks
                        .ask(move |app| {
                            let failures: Vec<Value> = results.iter().filter(|r| !truthy(&r["success"])).cloned().collect();
                            let listed = failures.clone();
                            let details: Localized = std::rc::Rc::new(move |i18n: &I18n| {
                                listed
                                    .iter()
                                    .map(|r| format!("{}\n    {}", emu_file_label(&str_of(r, "path")), opt_str(r, "error").unwrap_or_else(|| i18n.t("emulator.applyReasonUnknown").to_string())))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            });
                            let errors: Vec<String> = failures.iter().map(|r| str_of(r, "error")).collect();
                            let summary = move |i18n: &I18n| {
                                let sources: Vec<&str> = errors.iter().map(String::as_str).collect();
                                telemetry::with_emu_hint(i18n, &tr!(i18n, "emulator.applyPartial", success = success, failed = failed), &sources)
                            };
                            set_emu_apply_status(app, "error", summary, Some(details));
                            app.state.emu_standalone
                        })
                        .await
                        .unwrap_or(false);
                    if standalone {
                        refresh_emu_scan_in_place(&tasks).await;
                    }
                }
            }
            Err(error) => {
                tasks
                    .ask(move |app| {
                        if let Some(info) = parse_emu_download_confirm(&error) {
                            app.state.emu.pending_download = Some((selected, variant.to_string()));
                            return show_emu_download_confirm(app, &info);
                        }
                        app.state.emu.allow_download = false;
                        let class = telemetry::classify_emu_command_error(&error);
                        let mut event = patch_event(app, "failed", selected_emu_variant(app), &selected, selected.len(), json!(class));
                        event["fail_stage"] = json!("command");
                        app.emit_event("patch_applied", event);
                        if class == "av_blocked" {
                            set_emu_apply_antivirus_blocked(app);
                        } else {
                            set_emu_apply_status(app, "error", move |i18n| telemetry::with_emu_hint(i18n, &tr!(i18n, "emulator.applyError", message = i18n.localize_error(&error)), &[&error]), None);
                        }
                    })
                    .await;
            }
        }
        tasks.post(|app| {
            set_emu_busy(app, false);
            app.state.emu.download_listening = false;
        });
    });
}

fn set_emu_apply_antivirus_blocked(app: &mut App) {
    app.ui.set_classes("emu-apply-status", &["completion-message", "completion-message--error"]);
    app.ui.set_html_with(&app.i18n, "emu-apply-status", |i18n| {
        format!(
            r#"<div class="av-blocked"><div class="av-blocked__title">{}</div><p class="av-blocked__hint">{}</p><button id="btn-av-retry" class="btn btn--primary av-blocked__retry" data-click="btn-av-retry">{}</button></div>"#,
            escape_html(i18n.t("emulator.avBlockedTitle")),
            escape_html(i18n.t("emulator.avBlockedHint")),
            escape_html(i18n.t("emulator.avBlockedRetry")),
        )
    });
}

pub(super) fn emu_settings_dir_of(path: &str) -> &str {
    path.rfind(['\\', '/']).map(|index| &path[..index]).unwrap_or(path)
}

async fn folder_gone(tasks: &Tasks, dir: Option<String>) -> bool {
    match dir {
        Some(dir) => tasks.invoke_raw("emu_scan_game_dir", json!({ "gameDir": dir })).await.is_err(),
        None => false,
    }
}

fn leave_for_missing_folder(app: &mut App) {
    set_emu_busy(app, false);
    progress::reset_app(app);
    history::show_folder_missing(app);
}

pub(super) fn save_emu_settings(app: &mut App) {
    if app.state.emu.edit_targets.is_empty() || app.state.emu.busy {
        return;
    }
    set_emu_busy(app, true);
    let dir = app.state.download_dir.clone();
    let targets = app.state.emu.edit_targets.clone();
    let settings = fields::gather(app).unwrap_or_else(|| json!({}));
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        if folder_gone(&tasks, dir).await {
            return tasks.post(leave_for_missing_folder);
        }
        tasks
            .ask(|app| {
                set_emu_apply_status(app, "busy", |i18n| tr!(i18n, "emulator.savingSettings"), None);
            })
            .await;
        let mut seen = HashSet::new();
        let (mut success, mut failed) = (0usize, 0usize);
        for target in &targets {
            let path = str_of(target, "path");
            if !seen.insert(emu_settings_dir_of(&path).to_string()) {
                continue;
            }
            match tasks.invoke_raw("emu_write_emu_settings", json!({ "targetPath": path, "settings": settings })).await {
                Ok(_) => success += 1,
                Err(_) => failed += 1,
            }
        }
        let listed = targets.clone();
        let proceed = tasks
            .ask(move |app| {
                app.emit_event(
                    "patch_settings_saved",
                    json!({
                        "entry": telemetry::emu_entry_point(app),
                        "outcome": telemetry::emu_outcome(success, success + failed),
                        "platforms": telemetry::emu_platform_mix(&listed),
                        "targets": telemetry::count_bucket(success + failed),
                        "failures": telemetry::count_bucket(failed),
                    }),
                );
                if failed > 0 {
                    set_emu_busy(app, false);
                    set_emu_apply_status(app, "error", move |i18n| tr!(i18n, "emulator.savePartial", success = success, failed = failed), None);
                }
                (failed == 0).then(|| emu_controller_on(app) && !current_app_id_for_emu(app).is_empty())
            })
            .await
            .flatten();
        let Some(controller) = proceed else { return };
        let bypass = sync_emu_bypass(&tasks, targets.clone()).await;
        let controller_note = if controller { write_emu_controller(&tasks, targets).await } else { no_text() };
        tasks.post(move |app| {
            set_emu_busy(app, false);
            if !app.state.emu_standalone {
                return progress::reset_app(app);
            }
            let text = move |i18n: &I18n| {
                let extra: String = [bypass(i18n), controller_note(i18n)].iter().filter(|m| !m.is_empty()).map(|m| format!("\n\n{m}")).collect();
                format!("{}{extra}", tr!(i18n, "emulator.saveSuccess", count = success))
            };
            set_emu_apply_status(app, "success", text, None);
        });
    });
}

fn platform_display_name(platform: &str) -> &str {
    match platform {
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    }
}

pub fn show_emu_download_confirm(app: &mut App, info: &Value) {
    let items: Vec<String> = info["platforms"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| {
            let size = p["size"].as_f64().and_then(format_bytes).map(|size| format!(" (~{size})")).unwrap_or_default();
            format!("{}{size}", platform_display_name(&str_of(p, "platform")))
        })
        .collect();
    let tag = str_of(info, "tag");
    let cold = app.ui.checked("emu-method-coldclient");
    let shown_tag = tag.clone();
    app.ui.set_text_with(&app.i18n, "emu-download-scope", move |i18n| {
        let mut scope = tr!(i18n, "modals.emuDownload.scope", tag = shown_tag, items = items.join(", "));
        if cold {
            scope.push(' ');
            scope.push_str(i18n.t("modals.emuDownload.coldNote"));
        }
        scope
    });
    let local = app.state.emu.release_info.as_ref().map(|i| str_of(i, "local_tag")).unwrap_or_default();
    let keep = !local.is_empty() && local != tag;
    app.ui.set_text_with(&app.i18n, "btn-emu-download-no", move |i18n| if keep { tr!(i18n, "modals.emuDownload.keepLocal", tag = local) } else { tr!(i18n, "modals.emuDownload.no") });
    app.state.emu.download_tag = (!tag.is_empty()).then_some(tag);
    app.ui.show("emu-download-modal");
}

pub fn resolve_url(app: &App, url: &str) -> String {
    match (&app.state.emu.download_tag, url.strip_prefix(RELEASES)) {
        (Some(tag), Some(_)) if !app.ui.hidden("emu-download-modal") => format!("{RELEASES}tag/{tag}"),
        _ => url.to_string(),
    }
}

pub(super) fn confirm_emu_download(app: &mut App) {
    app.ui.hide("emu-download-modal");
    app.state.emu.allow_download = true;
    app.state.emu.pending_download = None;
    app.state.emu.download_listening = true;
    if std::mem::take(&mut app.state.emu.lobby_retry) {
        return extras::start_emu_lobby_connect(app, true);
    }
    set_emu_apply_status(app, "busy", |i18n| tr!(i18n, "emulator.emuDownloading", progress = "0%"), None);
    apply_emu_replacement(app);
}

pub fn show_emu_download_progress(app: &mut App, info: &Value) {
    if !app.state.emu.download_listening {
        return;
    }
    let label = platform_display_name(&str_of(info, "platform")).to_string();
    let (downloaded, total) = (info["downloaded"].as_f64().unwrap_or(0.0), info["total"].as_f64().unwrap_or(0.0));
    if total > 0.0 && downloaded >= total {
        let platform = if label.is_empty() { String::new() } else { format!(" ({label})") };
        return set_emu_apply_status(app, "busy", move |i18n| tr!(i18n, "emulator.emuExtracting", platform = platform), None);
    }
    let done = format_bytes(downloaded).unwrap_or_default();
    let progress = if total > 0.0 { format!("{}% · {done}/{}", (downloaded / total * 100.0).floor(), format_bytes(total).unwrap_or_default()) } else { done };
    let progress = if label.is_empty() { progress } else { format!("{label} {progress}") };
    set_emu_apply_status(app, "busy", move |i18n| tr!(i18n, "emulator.emuDownloading", progress = progress), None);
}

pub(super) fn decline_emu_download(app: &mut App) {
    let local = app.state.emu.release_info.as_ref().map(|i| str_of(i, "local_tag")).unwrap_or_default();
    if app.state.emu.lobby_retry || local.is_empty() || app.state.emu.pending_download.is_none() {
        return cancel_emu_download(app);
    }
    app.ui.hide("emu-download-modal");
    app.state.emu.pending_download = None;
    app.state.emu.prefer_local = true;
    apply_emu_replacement(app);
}

pub(super) fn cancel_emu_download(app: &mut App) {
    app.ui.hide("emu-download-modal");
    app.state.emu.download_listening = false;
    app.state.emu.lobby_retry = false;
    let Some((targets, variant)) = app.state.emu.pending_download.take() else { return };
    let event = patch_event(app, "cancelled", &variant, &targets, 0, Value::Null);
    app.emit_event("patch_applied", event);
    set_emu_apply_status(app, "error", |i18n| tr!(i18n, "emulator.applyCancelled"), None);
}

pub(super) fn show_emu_revert_confirm(app: &mut App) {
    let loader = app.state.emu.edit_targets.iter().any(|t| truthy(&t["loader"]));
    let count = app.state.emu.edit_targets.len();
    app.ui.set_text_with(&app.i18n, "emu-revert-scope", move |i18n| {
        let mut scope = tr!(i18n, "modals.emuRevert.scope", count = count);
        if loader {
            scope.push(' ');
            scope.push_str(i18n.t("modals.emuRevert.loader"));
        }
        scope
    });
    app.ui.show("emu-revert-modal");
}

pub(super) fn confirm_emu_revert(app: &mut App) {
    app.ui.hide("emu-revert-modal");
    if app.state.emu.edit_targets.is_empty() || app.state.emu.busy {
        return;
    }
    set_emu_busy(app, true);
    let dir = app.state.download_dir.clone();
    let targets = app.state.emu.edit_targets.clone();
    let entry = telemetry::emu_entry_point(app);
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        if folder_gone(&tasks, dir.clone()).await {
            return tasks.post(leave_for_missing_folder);
        }
        tasks
            .ask(|app| {
                set_emu_apply_status(app, "busy", |i18n| tr!(i18n, "emulator.reverting"), None);
            })
            .await;
        let results = match tasks.invoke::<Vec<Value>>("emu_revert_replacement", json!({ "targets": paths_of(&targets), "closeSteam": true })).await {
            Ok(results) => results,
            Err(error) => {
                return tasks.post(move |app| {
                    let event = json!({ "entry": entry, "outcome": "failed", "platforms": telemetry::emu_platform_mix(&targets), "targets": telemetry::count_bucket(targets.len()), "failures": telemetry::count_bucket(targets.len()), "fail_class": telemetry::classify_emu_command_error(&error) });
                    app.emit_event("patch_reverted", event);
                    set_emu_busy(app, false);
                    set_emu_apply_status(app, "error", move |i18n| tr!(i18n, "emulator.revertError", message = i18n.localize_error(&error)), None);
                });
            }
        };
        let plain: Vec<String> = targets.iter().filter(|t| !truthy(&t["loader"])).map(|t| str_of(t, "path")).collect();
        if !plain.is_empty() {
            tasks.invoke_raw("steam_api_bypass_revert", json!({ "targets": plain })).await.ok();
        }
        restore_all_drm(&tasks, dir).await;
        let success = results.iter().filter(|r| truthy(&r["success"])).count();
        let failed = results.len() - success;
        let standalone = tasks
            .ask(move |app| {
                let failures: Vec<Value> = results.iter().filter(|r| !truthy(&r["success"])).cloned().collect();
                let details = shared(move |i18n| {
                    failures
                        .iter()
                        .map(|r| {
                            let reason = if r["failClass"] == "steam_running" { i18n.t("emulator.method.steamRunning").to_string() } else { opt_str(r, "error").unwrap_or_else(|| i18n.t("emulator.applyReasonUnknown").to_string()) };
                            format!("{}\n    {reason}", emu_file_label(&str_of(r, "path")))
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                });
                if targets.iter().any(|t| truthy(&t["loader"])) {
                    let links: u64 = results.iter().map(|r| r["links"].as_u64().unwrap_or(0)).sum();
                    if links > 0 {
                        let text = t!(app, "emulator.method.linksBack", count = links);
                        ui::show_toast(app, text, "success", 4000);
                    }
                    app.emit_event("coldclient_used", json!({ "action": "removed", "ok": failed == 0, "links": links > 0 }));
                }
                let class = telemetry::emu_fail_class(&results).map(Value::from).unwrap_or(Value::Null);
                app.emit_event(
                    "patch_reverted",
                    json!({ "entry": entry, "outcome": telemetry::emu_outcome(success, results.len()), "platforms": telemetry::emu_platform_mix(&targets), "targets": telemetry::count_bucket(results.len()), "failures": telemetry::count_bucket(failed), "fail_class": class }),
                );
                if !app.state.emu_standalone {
                    set_emu_busy(app, false);
                    if failed > 0 {
                        let shown: Localized = std::rc::Rc::new(move |i18n: &I18n| details(i18n));
                        set_emu_apply_status(app, "error", move |i18n| tr!(i18n, "emulator.revertPartial", success = success, failed = failed), Some(shown));
                    } else {
                        progress::reset_app(app);
                    }
                    return None;
                }
                app.state.emu.bypass_initial_state = false;
                if !app.ui.disabled("emu-bypass-toggle") {
                    app.ui.set_checked("emu-bypass-toggle", false);
                }
                Some(details)
            })
            .await
            .flatten();
        let Some(details) = standalone else { return };
        refresh_emu_scan_in_place(&tasks).await;
        tasks.post(move |app| {
            app.state.emu.selected_files = app.state.emu.scan.iter().filter(|f| !truthy(&f["is_patched"])).map(|f| str_of(f, "path")).collect();
            app.state.emu.settings_prefill_path = app.state.emu.edit_targets.first().map(|t| str_of(t, "path"));
            render_emu_file_list(app);
            set_emu_busy(app, false);
            if failed > 0 {
                let shown: Localized = std::rc::Rc::new(move |i18n: &I18n| details(i18n));
                set_emu_apply_status(app, "error", move |i18n| tr!(i18n, "emulator.revertPartial", success = success, failed = failed), Some(shown));
            } else {
                set_emu_apply_status(app, "success", move |i18n| tr!(i18n, "emulator.revertSuccess", count = success), None);
            }
        });
    });
}
