use super::*;

impl App {
    fn load_controller_info(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        e.controller_info = None;
        e.controller_variant_set = false;
        if e.app_id.trim().is_empty() {
            return;
        }
        e.controller_checking = true;
        let app_id = e.app_id.clone();
        let core = self.core.clone();
        self.spawn(async move {
            let r = smd_core::ops::emulator::controller_info(&core, app_id.clone()).await;
            apply(move |app| {
                let Some(e) = app.emu.as_mut() else { return };
                if e.app_id != app_id {
                    return;
                }
                e.controller_checking = false;
                e.controller_info = r.ok();
                e.pick_experimental_for_controller();
            })
        });
    }

    pub(super) fn emu_write_controller(&mut self, paths: Vec<String>) {
        let Some(e) = self.emu.as_ref() else { return };
        if !e.controller || paths.is_empty() || e.app_id.is_empty() {
            return;
        }
        let app_id = e.app_id.clone();
        let file = Some(e.controller_file.trimmed()).filter(|f| !f.is_empty());
        let variant = if e.experimental { "experimental" } else { "regular" };
        let steam_input = e.bools.get("disable_steamoverlaygameid_env_var").copied().unwrap_or(false);
        let core = self.core.clone();
        let data = self.data_dir.clone();
        self.spawn(async move {
            let r = smd_core::ops::emulator::write_controller(&core, &data, paths, app_id, file).await;
            apply(move |app| {
                let (tone, line) = match &r {
                    Ok(res) => {
                        app.emit("controller_applied", Some(serde_json::json!({
                            "source": res.source,
                            "sets": count_bucket(res.sets),
                            "glyphs": res.glyphs > 0,
                            "variant": variant,
                            "steam_input": steam_input,
                            "notes": if res.notes.is_empty() { vec!["none".to_string()] } else { res.notes.iter().map(|n| n.split('.').next_back().unwrap_or(n).to_string()).collect::<Vec<_>>() },
                        })));
                        (Tone::Success, controller_summary(res))
                    }
                    Err(err) => (
                        Tone::Error,
                        tf("emulator.controller.failed", &[("message", &crate::i18n::localize_error(err))]),
                    ),
                };
                match app.emu.as_mut().and_then(|e| e.status.as_mut()) {
                    Some((t, msg)) if *t != Tone::Busy => {
                        msg.push_str("\n\n");
                        msg.push_str(&line);
                    }
                    _ => app.toast(tone, line),
                }
            })
        });
    }

    pub(in crate::app) fn emu_search_tick(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        let Some(at) = e.search_changed_at else { return };
        if at.elapsed() < std::time::Duration::from_millis(1500) {
            return;
        }
        e.search_changed_at = None;
        let query = e.settings_search.trimmed().to_lowercase();
        if query.is_empty() {
            return;
        }
        let results = e.matching_settings(&query);
        self.emit(
            "emu_settings_view",
            Some(serde_json::json!({ "action": "search", "results": count_bucket(results) })),
        );
    }

    pub(super) fn load_drm_backups(&mut self) {
        let Some(e) = self.emu.as_ref() else { return };
        let dir = e.game_dir.clone();
        self.spawn(async move {
            let list = smd_core::ops::emulator::drm_backups(dir).await;
            apply(move |app| {
                if let Some(e) = app.emu.as_mut() {
                    e.drm_backups = list;
                }
            })
        });
    }

    fn load_patch_info(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        let Some(first) = e.edit_targets.first() else {
            e.patch_info = None;
            return;
        };
        let info = smd_core::ops::emulator::patch_info(&first.path);
        if let Some(v) = info.variant.as_deref() {
            e.experimental = v == "experimental";
        }
        e.patch_info = Some(info);
    }

    pub(super) fn restore_drm(&mut self, i: usize) {
        let Some(b) = self.emu.as_ref().and_then(|e| e.drm_backups.get(i)).cloned() else { return };
        match smd_core::ops::emulator::restore_drm(&b.path) {
            Ok(()) => {
                self.emit("drm_restored", Some(serde_json::json!({ "where": "single" })));
                self.toast(Tone::Success, t("emulator.drmRestore.done"));
            }
            Err(e) => self.toast(Tone::Error, crate::i18n::localize_error(&e)),
        }
        self.load_drm_backups();
        if let Some(e) = self.emu.as_ref() {
            let d = e.game_dir.clone();
            self.spawn(async move {
                let r = tokio::task::spawn_blocking(move || {
                    smd_core::services::steamless::scan_game_dir_for_drm(std::path::Path::new(&d))
                })
                .await
                .unwrap_or_default();
                apply(move |app| {
                    if let Some(e) = app.emu.as_mut() {
                        e.drm = r;
                    }
                })
            });
        }
    }

    pub(super) fn emu_update_gbe(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        if e.busy || e.edit_targets.is_empty() {
            return;
        }
        e.selected = e.edit_targets.iter().map(|t| t.path.clone()).collect();
        e.selection_explicit = true;
        let from = if e.patch_info.as_ref().is_some_and(|p| p.tag.is_some()) { "known" } else { "unknown" };
        self.emit("emu_gbe_updated", Some(serde_json::json!({ "from": from })));
        self.emu_apply();
    }

    fn load_cold_exes(&mut self) {
        let Some(e) = self.emu.as_ref() else { return };
        if e.edit_mode || !e.scan.iter().any(|f| f.platform == Platform::Windows && f.loader.is_none()) {
            return;
        }
        let dir = e.game_dir.clone();
        self.spawn(async move {
            let list = smd_core::ops::shortcuts::detect_executables(&dir).await.unwrap_or_default();
            apply(move |app| {
                let Some(e) = app.emu.as_mut() else { return };
                let exes: Vec<_> = list
                    .into_iter()
                    .filter(|x| x.platform == "windows" && !x.name.to_ascii_lowercase().starts_with("steamclient_loader"))
                    .collect();
                e.cold_idx = exes.iter().position(|x| x.recommended).unwrap_or(0);
                e.cold_exes = exes.into_iter().map(|x| x.path).collect();
                if e.cold_exes.is_empty() {
                    e.cold = false;
                }
            })
        });
    }

    pub(super) fn note_coldclient(&mut self, results: &[ReplaceResult], fresh: bool) {
        let running = results.iter().any(|r| r.shortcut.as_deref() == Some("steam_running"));
        let links: usize = results.iter().map(|r| r.links).sum();
        if let Some(e) = self.emu.as_mut() {
            e.cold_steam_running = running;
        }
        if links > 0 {
            self.toast(Tone::Success, tf("emulator.method.linksDone", &[("count", &links)]));
        }
        if fresh {
            let ok = results.iter().any(|r| r.success && r.shortcut.is_some()) || results.iter().any(|r| r.success);
            let shortcut = results.iter().find_map(|r| r.shortcut.clone()).unwrap_or_else(|| "none".into());
            self.emit("coldclient_used", Some(serde_json::json!({ "action": "setup", "ok": ok, "shortcut": shortcut, "links": links > 0 })));
        }
    }

    pub(super) fn cold_steam(&mut self) {
        let Some(e) = self.emu.as_ref() else { return };
        let dir = e.game_dir.clone();
        self.spawn(async move {
            let states = smd_core::ops::emulator::coldclient_shortcut(dir, false, true).await;
            apply(move |app| {
                let ok = states.iter().any(|s| s == "updated");
                app.emit("coldclient_used", Some(serde_json::json!({ "action": "shortcut", "ok": ok })));
                if ok {
                    if let Some(e) = app.emu.as_mut() {
                        e.cold_steam_running = false;
                    }
                    app.toast(Tone::Success, t("emulator.method.shortcutDone"));
                } else {
                    app.toast(Tone::Error, t("emulator.method.shortcutFailed"));
                }
            })
        });
    }

    fn load_emu_denuvo(&mut self) {
        let Some(e) = self.emu.as_ref() else { return };
        let app_id = e.app_id.clone();
        if app_id.is_empty() {
            return;
        }
        let core = self.core.clone();
        self.spawn(async move {
            let info = smd_core::services::steam_store_api::get_game_info(&core.http_client, &core.steam_cache, &app_id)
                .await
                .ok()
                .flatten();
            apply(move |app| {
                let denuvo = info.is_some_and(|i| i.denuvo);
                let Some(e) = app.emu.as_mut() else { return };
                if e.app_id != app_id {
                    return;
                }
                e.denuvo = denuvo;
                if denuvo {
                    app.report_denuvo("emulator", &app_id);
                }
            })
        });
    }

    pub(super) fn emu_side_scans(&mut self) {
        self.load_controller_info();
        self.load_emu_denuvo();
        self.load_cold_exes();
        let Some(emu) = &self.emu else { return };
        let dir = emu.game_dir.clone();
        let app_id = emu.app_id.clone();
        let standalone = emu.standalone;
        let edit = emu.edit_mode;
        let core = self.core.clone();
        let data = self.data_dir.clone();
        self.load_drm_backups();
        self.load_patch_info();
        {
            let core = core.clone();
            let data = data.clone();
            self.spawn(async move {
                let r = smd_core::services::emulator::fetch_release_info(&core.http_client, &data)
                    .await;
                apply(move |app| {
                    if let Some(e) = app.emu.as_mut() {
                        e.release = Some(r);
                    }
                })
            });
        }
        if !edit {
            let d = dir.clone();
            self.spawn(async move {
                let r = tokio::task::spawn_blocking(move || {
                    smd_core::services::steamless::scan_game_dir_for_drm(std::path::Path::new(&d))
                })
                .await
                .unwrap_or_default();
                apply(move |app| {
                    if let Some(e) = app.emu.as_mut() {
                        e.drm = r;
                    }
                })
            });
        }
        if !standalone && !edit {
            let core = self.core.clone();
            self.spawn(async move {
                let r = smd_core::ops::emulator::scan_for_dlc_merge(
                    &core,
                    dir,
                    Some(app_id).filter(|s| !s.is_empty()),
                )
                .await;
                apply(move |app| {
                    if let (Some(e), Ok(Some(plan))) = (app.emu.as_mut(), r) {
                        if !plan.to_merge.is_empty() {
                            e.merge_plan = Some(plan);
                        }
                    }
                })
            });
        }
    }

    pub(super) fn hydrate_emu(&mut self) {
        let Some(emu) = self.emu.as_mut() else { return };
        if emu.edit_targets.is_empty() {
            emu.settings_prefill_path = None;
            emu.bypass_initial = false;
            if emu.scan.iter().any(|f| f.platform == Platform::Windows) {
                emu.bypass = false;
            }
            return;
        }
        let first = emu.edit_targets[0].path.clone();
        let paths: Vec<String> = emu.edit_targets.iter().map(|t| t.path.clone()).collect();
        self.spawn(async move {
            let settings = smd_core::ops::emulator::read_emu_settings(&first);
            let installed = paths.iter().any(|p| {
                smd_core::services::steam_api_bypass::is_installed_for_target(std::path::Path::new(
                    p,
                ))
            });
            apply(move |app| {
                let Some(e) = app.emu.as_mut() else { return };
                match settings {
                    Ok(s) => {
                        e.populate(&s);
                        e.settings_prefill_path = Some(first);
                    }
                    Err(err) => {
                        e.settings_prefill_path = None;
                        e.status = Some((
                            Tone::Error,
                            tf("emulator.settingsReadError", &[("message", &err)]),
                        ));
                    }
                }
                e.bypass_initial = installed;
                if e.scan.iter().any(|f| f.platform == Platform::Windows) {
                    e.bypass = installed;
                }
            })
        });
    }

    pub(super) fn refresh_emu_scan(&mut self) {
        let Some(emu) = &self.emu else { return };
        let dir = emu.game_dir.clone();
        self.spawn(async move {
            let r = smd_core::ops::emulator::scan_game_dir(&dir).await;
            apply(move |app| {
                if let (Some(e), Ok(scan)) = (app.emu.as_mut(), r) {
                    e.refresh_patched(scan);
                    e.settings_prefill_path = e.edit_targets.first().map(|t| t.path.clone());
                }
                app.load_patch_info();
                app.load_drm_backups();
            })
        });
    }
}
