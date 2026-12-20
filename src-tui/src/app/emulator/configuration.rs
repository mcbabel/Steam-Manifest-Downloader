use super::*;

impl App {
    pub(super) fn emu_write_game_data(&mut self, paths: Vec<String>, app_id: String, language: Option<String>) {
        if paths.is_empty() || app_id.is_empty() {
            return;
        }
        let core = self.core.clone();
        let data = self.data_dir.clone();
        self.spawn(async move {
            let r = smd_core::ops::emulator::generate_game_data(&core, &data, paths, app_id, language).await;
            apply(move |app| {
                let line = match &r {
                    Ok(res) => {
                        app.emit("game_data_written", Some(serde_json::json!({
                            "source": res.source,
                            "achievements": count_bucket(res.achievements),
                            "achievement_languages": count_bucket(res.achievement_languages),
                            "stats": count_bucket(res.stats),
                            "languages": count_bucket(res.languages),
                            "depots": count_bucket(res.depots),
                            "branches": count_bucket(res.branches),
                            "leaderboards": count_bucket(res.leaderboards),
                            "items": count_bucket(res.items),
                            "cloud_dirs": count_bucket(res.cloud_dirs),
                            "watcher": res.watcher_schemas > 0,
                            "media": smd_core::services::game_data::MediaLevel::parse(&app.settings.game_data_media).as_str(),
                            "icons": if res.achievements > 0 { Some(res.icons >= res.achievements) } else { None },
                            "notes": if res.notes.is_empty() { vec!["none"] } else { res.notes.iter().map(|n| n.trim_start_matches("gameData.")).collect::<Vec<_>>() },
                        })));
                        game_data_summary(res)
                    }
                    Err(err) => {
                        let key = crate::i18n::error_key(err).unwrap_or_else(|| "unmatched".to_string());
                        if app.reported_errors.len() < 40 && app.reported_errors.insert(format!("game_data:{}", key)) {
                            app.emit("error_shown", Some(serde_json::json!({ "area": "game_data", "key": key })));
                        }
                        tf("emulator.gameData.failed", &[("message", err)])
                    }
                };
                if let Some(e) = app.emu.as_mut() {
                    match e.status.as_mut() {
                        Some((tone, msg)) if *tone != Tone::Busy => {
                            msg.push_str("\n\n");
                            msg.push_str(&line);
                        }
                        _ => {
                            let found = r.as_ref().is_ok_and(|res| res.achievements > 0 || res.languages > 0);
                            e.status = Some((if found { Tone::Success } else { Tone::Error }, line));
                        }
                    }
                }
            })
        });
    }

    pub(super) fn sync_bypass(
        &mut self,
        targets: Vec<ScannedFile>,
        done: impl FnOnce(&mut App, String) + Send + 'static,
    ) {
        let Some(e) = self.emu.as_ref() else { return };
        let has_windows = e.scan.iter().any(|f| f.platform == Platform::Windows);
        let want = e.bypass;
        if !has_windows || want == e.bypass_initial {
            done(self, String::new());
            return;
        }
        let core = self.core.clone();
        let data = self.data_dir.clone();
        self.spawn(async move {
            let (ok, msg) = if want {
                let windows: Vec<ScannedFile> = targets
                    .into_iter()
                    .filter(|t| t.platform == Platform::Windows)
                    .collect();
                if windows.is_empty() {
                    (true, String::new())
                } else {
                    let mut results = Vec::new();
                    for t in &windows {
                        results.push(
                            smd_core::services::steam_api_bypass::apply_to_target(
                                &core.http_client,
                                &data,
                                std::path::Path::new(&t.path),
                                t.arch == "x64",
                            )
                            .await,
                        );
                    }
                    let success = results.iter().filter(|r| r.success).count();
                    let failed = results.len() - success;
                    if failed == 0 {
                        (true, tf("emulator.bypassSuccess", &[("count", &success)]))
                    } else {
                        let detail = results
                            .iter()
                            .find(|r| !r.success)
                            .and_then(|r| r.error.clone())
                            .map(|e| format!("\n{}", e))
                            .unwrap_or_default();
                        (
                            false,
                            tf(
                                "emulator.bypassPartial",
                                &[("success", &success), ("failed", &failed)],
                            ) + &detail,
                        )
                    }
                }
            } else {
                for t in &targets {
                    let _ = smd_core::services::steam_api_bypass::revert_for_target(
                        std::path::Path::new(&t.path),
                    );
                }
                (true, String::new())
            };
            apply(move |app| {
                app.emit("api_bypass", Some(serde_json::json!({ "action": if want { "apply" } else { "revert" }, "ok": ok })));
                if ok {
                    if let Some(e) = app.emu.as_mut() {
                        e.bypass_initial = want;
                    }
                }
                done(app, msg);
            })
        });
    }

    pub(super) fn emu_save(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        if e.edit_targets.is_empty() || e.busy {
            return;
        }
        if !std::path::Path::new(&e.game_dir).exists() {
            self.reset_wizard();
            self.folder_missing();
            return;
        }
        e.busy = true;
        e.status = Some((Tone::Busy, t("emulator.savingSettings")));
        let settings = e.gather().unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        let (mut success, mut failed) = (0usize, 0usize);
        for target in &e.edit_targets {
            let dir = std::path::Path::new(&target.path)
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_default();
            if !seen.insert(dir) {
                continue;
            }
            match smd_core::ops::emulator::write_emu_settings(&target.path, &settings) {
                Ok(()) => success += 1,
                Err(_) => failed += 1,
            }
        }
        let targets = e.edit_targets.clone();
        let controller_paths: Vec<String> = targets.iter().map(|t| t.path.clone()).collect();
        let entry = self.emu_entry();
        self.emit(
            "patch_settings_saved",
            Some(serde_json::json!({
                "entry": entry, "outcome": outcome(success, success + failed),
                "platforms": platform_mix(&targets), "targets": count_bucket(success + failed),
                "failures": count_bucket(failed),
            })),
        );
        if failed > 0 {
            if let Some(e) = self.emu.as_mut() {
                e.busy = false;
                e.status = Some((
                    Tone::Error,
                    tf(
                        "emulator.savePartial",
                        &[("success", &success), ("failed", &failed)],
                    ),
                ));
            }
            return;
        }
        self.sync_bypass(targets, move |app, extra| {
            app.emu_write_controller(controller_paths);
            let Some(e) = app.emu.as_mut() else { return };
            e.busy = false;
            if !e.standalone {
                app.reset_wizard();
                app.toast(
                    Tone::Success,
                    tf("emulator.saveSuccess", &[("count", &success)]),
                );
                return;
            }
            let mut msg = tf("emulator.saveSuccess", &[("count", &success)]);
            if !extra.is_empty() {
                msg.push_str("\n\n");
                msg.push_str(&extra);
            }
            e.status = Some((Tone::Success, msg));
        });
    }

    pub(super) fn emu_revert(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        if e.edit_targets.is_empty() || e.busy {
            return;
        }
        if !std::path::Path::new(&e.game_dir).exists() {
            self.reset_wizard();
            self.folder_missing();
            return;
        }
        e.busy = true;
        e.status = Some((Tone::Busy, t("emulator.reverting")));
        let targets = e.edit_targets.clone();
        let paths: Vec<String> = targets.iter().map(|t| t.path.clone()).collect();
        let game_dir = e.game_dir.clone();
        let entry = self.emu_entry();
        self.spawn(async move {
            let r = smd_core::ops::emulator::revert_replacement(paths.clone(), true).await;
            for p in &paths {
                let _ = smd_core::services::steam_api_bypass::revert_for_target(std::path::Path::new(p));
            }
            let mut drm_restored = 0;
            for b in smd_core::ops::emulator::drm_backups(game_dir).await {
                if smd_core::ops::emulator::restore_drm(&b.path).is_ok() {
                    drm_restored += 1;
                }
            }
            apply(move |app| {
                if drm_restored > 0 {
                    app.emit("drm_restored", Some(serde_json::json!({ "where": "revert" })));
                }
                let results = match r {
                    Ok(r) => r,
                    Err(err) => {
                        if let Some(e) = app.emu.as_mut() {
                            e.busy = false;
                            e.status = Some((Tone::Error, tf("emulator.revertError", &[("message", &err)])));
                        }
                        return;
                    }
                };
                let success = results.iter().filter(|r| r.success).count();
                let failed = results.len() - success;
                let details = results
                    .iter()
                    .filter(|r| !r.success)
                    .map(|r| {
                        let why = if r.fail_class.as_deref() == Some("steam_running") {
                            t("emulator.method.steamRunning")
                        } else {
                            r.error.clone().unwrap_or_else(|| t("emulator.applyReasonUnknown"))
                        };
                        format!("{}\n    {}", file_label(&r.path), why)
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if targets.iter().any(|t| t.loader.is_some()) {
                    let links: usize = results.iter().map(|r| r.links).sum();
                    if links > 0 {
                        app.toast(Tone::Success, tf("emulator.method.linksBack", &[("count", &links)]));
                    }
                    app.emit("coldclient_used", Some(serde_json::json!({ "action": "removed", "ok": failed == 0, "links": links > 0 })));
                }
                app.emit("patch_reverted", Some(serde_json::json!({
                    "entry": entry, "outcome": outcome(success, results.len()),
                    "platforms": platform_mix(&targets), "targets": count_bucket(results.len()),
                    "failures": count_bucket(failed),
                    "fail_class": results.iter().find(|r| !r.success).map(|r| r.fail_class.clone().unwrap_or_else(|| "unknown".into())),
                })));
                let Some(e) = app.emu.as_mut() else { return };
                e.busy = false;
                if !e.standalone {
                    if failed > 0 {
                        e.status = Some((Tone::Error, format!("{}\n\n{}", tf("emulator.revertPartial", &[("success", &success), ("failed", &failed)]), details)));
                        return;
                    }
                    app.reset_wizard();
                    app.toast(Tone::Success, tf("emulator.revertSuccess", &[("count", &success)]));
                    return;
                }
                e.bypass_initial = false;
                e.bypass = false;
                e.status = Some(if failed > 0 {
                    (Tone::Error, format!("{}\n\n{}", tf("emulator.revertPartial", &[("success", &success), ("failed", &failed)]), details))
                } else {
                    (Tone::Success, tf("emulator.revertSuccess", &[("count", &success)]))
                });
                let dir = e.game_dir.clone();
                app.spawn(async move {
                    let r = smd_core::ops::emulator::scan_game_dir(&dir).await;
                    apply(move |app| {
                        if let (Some(e), Ok(scan)) = (app.emu.as_mut(), r) {
                            e.refresh_patched(scan);
                            e.selected = e.scan.iter().filter(|f| !f.is_patched).map(|f| f.path.clone()).collect();
                            e.selection_explicit = true;
                            e.settings_prefill_path = e.edit_targets.first().map(|t| t.path.clone());
                        }
                    })
                });
            })
        });
    }

    pub(super) fn emu_merge(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        let Some(plan) = e.merge_plan.clone() else {
            return;
        };
        e.merge_busy = true;
        e.merge_status = Some((Tone::Busy, t("emulator.dlcMergeBusy")));
        self.spawn(async move {
            let r = smd_core::ops::emulator::merge_dlc_depots(
                plan.main_depot_dir.clone(),
                plan.dlc_depot_dirs.clone(),
            )
            .await;
            apply(move |app| {
                app.emit("dlc_merged", Some(serde_json::json!({ "ok": r.is_ok(), "depots": count_bucket(plan.dlc_depot_dirs.len()) })));
                let Some(e) = app.emu.as_mut() else { return };
                e.merge_busy = false;
                match r {
                    Ok(_) => {
                        e.merge_plan = None;
                        e.merge_status = Some((
                            Tone::Success,
                            tf(
                                "emulator.dlcMergeDone",
                                &[("count", &plan.dlc_depot_dirs.len())],
                            ),
                        ));
                        app.refresh_emu_scan();
                    }
                    Err(err) => {
                        e.merge_status = Some((
                            Tone::Error,
                            tf("emulator.dlcMergeError", &[("message", &err)]),
                        ))
                    }
                }
            })
        });
    }

    pub(super) fn emu_remove_drm(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        if e.drm.is_empty() || e.drm_busy {
            return;
        }
        e.drm_busy = true;
        e.drm_status = Some((Tone::Busy, t("emulator.drmRemoving")));
        let paths: Vec<String> = e.drm.iter().map(|d| d.path.clone()).collect();
        let core = self.core.clone();
        let data = self.data_dir.clone();
        self.spawn(async move {
            let mut results = Vec::new();
            let mut fatal = None;
            for p in &paths {
                match smd_core::services::steamless::unpack_with_steamless(
                    &core.http_client,
                    &data,
                    std::path::Path::new(p),
                )
                .await
                {
                    Ok(r) => results.push(r),
                    Err(e) => {
                        fatal = Some(e);
                        break;
                    }
                }
            }
            apply(move |app| {
                let ok = results.iter().filter(|r| r.success).count();
                let outcome = if fatal.is_some() || ok == 0 {
                    "failed"
                } else if ok == results.len() {
                    "complete"
                } else {
                    "partial"
                };
                app.emit("steamless_used", Some(serde_json::json!({ "outcome": outcome, "targets": count_bucket(paths.len()) })));
                let Some(e) = app.emu.as_mut() else { return };
                e.drm_busy = false;
                let mono_hint = |msg: &str| {
                    let lower = msg.to_lowercase();
                    let needs = [
                        "command not found",
                        "no such file",
                        "cannot run",
                        "exec format",
                    ]
                    .iter()
                    .any(|n| lower.contains(n))
                        && lower.contains("mono");
                    if needs {
                        format!("\n\n{}", t("emulator.drmMonoHint"))
                    } else {
                        String::new()
                    }
                };
                if let Some(err) = fatal {
                    let h = mono_hint(&err);
                    e.drm_status = Some((
                        Tone::Error,
                        tf("emulator.drmRemoveError", &[("message", &err)])
                            + &h
                            + &emu_error_hint(&err),
                    ));
                    return;
                }
                let success = results.iter().filter(|r| r.success).count();
                let failed = results.len() - success;
                if failed == 0 {
                    e.drm_status = Some((
                        Tone::Success,
                        tf("emulator.drmRemoveSuccess", &[("count", &success)]),
                    ));
                    e.drm.clear();
                    app.load_drm_backups();
                } else {
                    let msg = results
                        .iter()
                        .find(|r| !r.success)
                        .and_then(|r| r.error.clone())
                        .unwrap_or_else(|| t("tui.errors.unknown"));
                    let h = mono_hint(&msg);
                    e.drm_status = Some((
                        Tone::Error,
                        format!(
                            "{}\n\n{}{}{}",
                            tf(
                                "emulator.drmRemovePartial",
                                &[("success", &success), ("failed", &failed)]
                            ),
                            msg,
                            h,
                            emu_error_hint(&msg)
                        ),
                    ));
                }
            })
        });
    }

    pub(in crate::app) fn folder_missing(&mut self) {
        self.dispatch(Action::Nav(crate::app::action::Page::History));
        self.hist.banner = Some((
            Tone::Error,
            t("modals.folderMissing.body"),
            std::time::Instant::now(),
        ));
    }
}
