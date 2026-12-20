use super::*;

impl App {
    pub(in crate::app) fn on_emu_download_event(&mut self, v: Value) {
        let Some(e) = self.emu.as_mut() else { return };
        let platform = match v["platform"].as_str() {
            Some("windows") => "Windows",
            Some("linux") => "Linux",
            _ => "",
        };
        let done = v["downloaded"].as_u64().unwrap_or(0);
        let total = v["total"].as_u64().unwrap_or(0);
        let msg = if total > 0 && done >= total {
            tf(
                "emulator.emuExtracting",
                &[(
                    "platform",
                    &if platform.is_empty() {
                        String::new()
                    } else {
                        format!(" ({})", platform)
                    },
                )],
            )
        } else {
            let progress = match (done * 100).checked_div(total) {
                Some(pct) => format!(
                    "{}% · {}/{}",
                    pct,
                    widgets::fmt_bytes(done),
                    widgets::fmt_bytes(total)
                ),
                None => widgets::fmt_bytes(done),
            };
            tf(
                "emulator.emuDownloading",
                &[(
                    "progress",
                    &format!("{} {}", platform, progress).trim().to_string(),
                )],
            )
        };
        e.status = Some((Tone::Busy, msg));
    }

    pub(in crate::app) fn dispatch_emulator(&mut self, a: &Action) -> bool {
        match a {
            Action::EmuToggleFile(i) => {
                if let Some(e) = self.emu.as_mut() {
                    if let Some(f) = e.scan.get(*i) {
                        let p = f.path.clone();
                        if e.selected.is_empty() && !e.selection_explicit {
                            e.selected = default_selection(&e.scan);
                        }
                        e.selection_explicit = true;
                        if !e.selected.remove(&p) {
                            e.selected.insert(p);
                        }
                    }
                }
            }
            Action::EmuSelectAllFiles => {
                if let Some(e) = self.emu.as_mut() {
                    e.selection_explicit = true;
                    if e.selected.len() == e.scan.len() {
                        e.selected.clear();
                    } else {
                        e.selected = e.scan.iter().map(|f| f.path.clone()).collect();
                    }
                }
            }
            Action::EmuVariant(experimental) => {
                if let Some(e) = self.emu.as_mut() {
                    e.experimental = *experimental;
                }
            }
            Action::EmuToggleBypass => {
                if let Some(e) = self.emu.as_mut() {
                    if e.scan.iter().any(|f| f.platform == Platform::Windows) {
                        e.bypass = !e.bypass;
                    }
                }
            }
            Action::EmuSection(i) => {
                if let Some(e) = self.emu.as_mut() {
                    e.section = *i;
                    e.settings_search.set(String::new());
                    e.settings_changed_only = false;
                    e.search_changed_at = None;
                }
                if *i >= crate::app::emu_extras::EXTRA_SAVES {
                    self.load_extra_section(*i);
                }
            }
            Action::EmuToggleGameData => {
                self.prefs.emu_game_data_off = !self.prefs.emu_game_data_off;
                self.save_prefs();
            }
            Action::EmuWriteGameData => {
                let Some(e) = self.emu.as_mut() else { return true };
                if e.busy {
                    return true;
                }
                let targets = e.selected_targets();
                if targets.is_empty() || e.app_id.is_empty() {
                    e.status = Some((Tone::Error, t("emulator.applyNoSelection")));
                    return true;
                }
                e.status = Some((Tone::Busy, t("emulator.gameData.busy")));
                let language = e.gather().and_then(|g| g.language);
                let app_id = e.app_id.clone();
                let paths = targets.iter().map(|t| t.path.clone()).collect();
                self.emu_write_game_data(paths, app_id, language);
            }
            Action::EmuToggleField(i) => {
                if let (Some(e), Some(f)) = (self.emu.as_mut(), BOOL_FIELDS.get(*i)) {
                    let v = e.bools.get(f.key).copied().unwrap_or(false);
                    e.bools.insert(f.key, !v);
                }
            }
            Action::EmuHardwareType(i) => {
                if let (Some(e), Some((value, _))) = (self.emu.as_mut(), HARDWARE_TYPES.get(*i)) {
                    e.hardware_type = value.to_string();
                }
            }
            Action::EmuSettingsChangedOnly => {
                let on = self.emu.as_mut().map(|e| {
                    e.settings_changed_only = !e.settings_changed_only;
                    e.settings_changed_only
                });
                if on == Some(true) {
                    self.emit("emu_settings_view", Some(serde_json::json!({ "action": "changed_only" })));
                }
            }
            Action::EmuSettingsReset => {
                if let Some(e) = self.emu.as_mut() {
                    e.reset_settings();
                }
                self.toast(Tone::Success, t("emulator.settingsResetDone"));
            }
            Action::EmuToggleController => {
                if let Some(e) = self.emu.as_mut() {
                    e.controller = !e.controller;
                    e.pick_experimental_for_controller();
                }
            }
            Action::EmuControllerType(i) => {
                if let (Some(e), Some((value, _))) = (self.emu.as_mut(), CONTROLLER_TYPES.get(*i)) {
                    e.controller_type = value.to_string();
                }
            }
            a if self.dispatch_emu_extras(a) => {}
            Action::EmuMethod(cold) => {
                if let Some(e) = self.emu.as_mut() {
                    e.cold = *cold && !e.cold_exes.is_empty();
                }
            }
            Action::EmuColdExe(i) => {
                if let Some(e) = self.emu.as_mut() {
                    e.cold_idx = *i;
                }
            }
            Action::EmuColdSteam => self.cold_steam(),
            Action::EmuUseLocal => {
                self.close_modal();
                if let Some(e) = self.emu.as_mut() {
                    e.prefer_local = true;
                }
                self.emu_apply();
            }
            Action::EmuApply => self.emu_apply(),
            Action::EmuDownloadConfirmed => {
                self.close_modal();
                if let Some(e) = self.emu.as_mut() {
                    e.allow_download = true;
                    e.status = Some((
                        Tone::Busy,
                        tf("emulator.emuDownloading", &[("progress", &"0%")]),
                    ));
                }
                self.emu_apply();
            }
            Action::EmuDownloadCancelled => {
                self.close_modal();
                let targets = self
                    .emu
                    .as_ref()
                    .map(|e| e.selected_targets())
                    .unwrap_or_default();
                let variant = if self.emu.as_ref().is_some_and(|e| e.experimental) {
                    "experimental"
                } else {
                    "regular"
                };
                self.emit(
                    "patch_applied",
                    Some(serde_json::json!({
                        "entry": self.emu_entry(), "outcome": "cancelled", "variant": variant,
                        "platforms": platform_mix(&targets), "targets": count_bucket(targets.len()),
                        "failures": "0", "fail_class": null,
                    })),
                );
                if let Some(e) = self.emu.as_mut() {
                    e.status = Some((Tone::Error, t("emulator.applyCancelled")));
                }
            }
            Action::EmuSave => self.emu_save(),
            Action::AskEmuRevert => {
                let count = self.emu.as_ref().map(|e| e.edit_targets.len()).unwrap_or(0);
                let mut m = Modal::confirm(
                    t("modals.emuRevert.title"),
                    t("modals.emuRevert.body"),
                    t("modals.emuRevert.yes"),
                    t("modals.emuRevert.no"),
                    true,
                    Action::EmuRevertConfirmed,
                );
                let loader = self.emu.as_ref().is_some_and(|e| e.edit_targets.iter().any(|t| t.loader.is_some()));
                if let Modal::Confirm(c) = &mut m {
                    let mut note = tf("modals.emuRevert.scope", &[("count", &count)]);
                    if loader {
                        note.push(' ');
                        note.push_str(&t("modals.emuRevert.loader"));
                    }
                    c.note = Some(note);
                }
                self.queue_modal(m);
            }
            Action::EmuRevertConfirmed => {
                self.close_modal();
                self.emu_revert();
            }
            Action::EmuMergeDlc => self.emu_merge(),
            Action::EmuRemoveDrm => self.emu_remove_drm(),
            Action::EmuRestoreDrm(i) => self.restore_drm(*i),
            Action::EmuUpdateGbe => self.emu_update_gbe(),
            Action::EmuDone => self.reset_wizard(),
            _ => return false,
        }
        true
    }

    pub(super) fn emu_apply(&mut self) {
        let Some(e) = self.emu.as_mut() else { return };
        if e.apply_complete {
            self.reset_wizard();
            return;
        }
        let cold_exe = if e.cold && !e.edit_mode { e.cold_exes.get(e.cold_idx).cloned() } else { None };
        let mut targets = e.selected_targets();
        if cold_exe.is_some() {
            targets.retain(|t| t.platform != Platform::Windows || t.loader.is_some());
        }
        if targets.is_empty() && cold_exe.is_none() {
            e.status = Some((Tone::Error, t("emulator.applyNoSelection")));
            return;
        }
        if e.app_id.is_empty() {
            e.status = Some((
                Tone::Error,
                tf("emulator.applyError", &[("message", &t("tui.errors.noAppId"))]),
            ));
            return;
        }
        e.busy = true;
        e.av_blocked = false;
        if !e.allow_download {
            e.status = Some((Tone::Busy, t("emulator.applying")));
        }
        let variant = if e.experimental {
            Variant::Experimental
        } else {
            Variant::Regular
        };
        let variant_name = if e.experimental {
            "experimental"
        } else {
            "regular"
        };
        let gathered = e.gather();
        let app_id = e.app_id.clone();
        let allow = e.allow_download;
        e.allow_download = false;
        let prefer_local = std::mem::take(&mut e.prefer_local);
        let fresh_cold = cold_exe.is_some();
        let installed: Vec<String> = self
            .wiz
            .parsed
            .as_ref()
            .map(|p| {
                p.all_app_ids
                    .iter()
                    .filter(|id| **id != app_id)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let core = self.core.clone();
        let sink = self.sink.clone();
        let data = self.data_dir.clone();
        let tgt = targets.clone();
        let settings = gathered.clone().unwrap_or_default();
        self.spawn(async move {
            let r = smd_core::ops::emulator::apply_replacement(
                &sink,
                &core,
                &data,
                tgt,
                variant,
                app_id,
                installed,
                Some(settings),
                allow,
                prefer_local,
                cold_exe,
            )
            .await;
            apply(move |app| {
                if let Ok(results) = &r {
                    app.note_coldclient(results, fresh_cold);
                }
                app.on_emu_applied(r, targets, variant_name, gathered)
            })
        });
    }

    fn on_emu_applied(
        &mut self,
        r: Result<Vec<ReplaceResult>, String>,
        targets: Vec<ScannedFile>,
        variant: &'static str,
        gathered: Option<smd_core::services::emulator::EmuSettings>,
    ) {
        let entry = self.emu_entry();
        match r {
            Ok(results) => {
                let total = results.len();
                let success = results.iter().filter(|r| r.success).count();
                let failed = total - success;
                let fail_class = results
                    .iter()
                    .find(|r| !r.success)
                    .map(|r| r.fail_class.clone().unwrap_or_else(|| "unknown".into()));
                self.emit(
                    "patch_applied",
                    Some(serde_json::json!({
                        "entry": entry, "outcome": outcome(success, total), "variant": variant,
                        "platforms": platform_mix(&targets), "targets": count_bucket(total),
                        "failures": count_bucket(failed), "fail_class": fail_class,
                        "fail_stage": if failed > 0 { Some("target") } else { None },
                    })),
                );
                if failed == 0 {
                    let game_language = gathered.as_ref().and_then(|g| g.language.clone());
                    self.prefs.last_emu_settings = Some(gathered.unwrap_or_default());
                    self.save_prefs();
                    let dlc_note = results.iter().find_map(|r| r.dlc_count).map(|n| {
                        if n == 0 {
                            t("emulator.dlcNone")
                        } else {
                            tf("emulator.dlcActivated", &[("count", &n)])
                        }
                    });
                    let targets_c = targets.clone();
                    let game_paths: Vec<String> = targets.iter().map(|t| t.path.clone()).collect();
                    self.sync_bypass(targets_c, move |app, extra| {
                        let Some(e) = app.emu.as_mut() else { return };
                        e.busy = false;
                        let mut msg = tf(
                            "emulator.applySuccess",
                            &[("count", &success), ("total", &total)],
                        );
                        if let Some(note) = &dlc_note {
                            msg.push('\n');
                            msg.push_str(note);
                        }
                        if !extra.is_empty() {
                            msg.push_str("\n\n");
                            msg.push_str(&extra);
                        }
                        e.status = Some((Tone::Success, msg));
                        let app_id = e.app_id.clone();
                        if e.edit_mode {
                            app.refresh_emu_scan();
                        } else if e.standalone {
                            app.refresh_emu_scan();
                        } else {
                            e.apply_complete = true;
                            app.focus = Some(Fid::new("emu.apply"));
                        }
                        if !app.prefs.emu_game_data_off {
                            app.emu_write_game_data(game_paths.clone(), app_id, game_language);
                        }
                        app.emu_write_controller(game_paths);
                    });
                } else {
                    let details = results
                        .iter()
                        .filter(|r| !r.success)
                        .map(|r| {
                            format!(
                                "{}\n    {}",
                                file_label(&r.path),
                                r.error
                                    .clone()
                                    .unwrap_or_else(|| t("emulator.applyReasonUnknown"))
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(e) = self.emu.as_mut() {
                        e.busy = false;
                        e.status = Some((
                            Tone::Error,
                            format!(
                                "{}{}\n\n{}",
                                tf(
                                    "emulator.applyPartial",
                                    &[("success", &success), ("failed", &failed)]
                                ),
                                emu_error_hint(&details),
                                details
                            ),
                        ));
                        if e.standalone {
                            self.refresh_emu_scan();
                        }
                    }
                }
            }
            Err(err) => {
                if let Some(rest) = err.strip_prefix(DOWNLOAD_CONFIRM_PREFIX) {
                    if let Some(e) = self.emu.as_mut() {
                        e.busy = false;
                        e.status = None;
                    }
                    let info: Value = serde_json::from_str(rest).unwrap_or_default();
                    let tag = info["tag"].as_str().unwrap_or_default().to_string();
                    let items: Vec<String> = info["platforms"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .map(|p| {
                            let name = match p["platform"].as_str() {
                                Some("windows") => "Windows".to_string(),
                                Some("linux") => "Linux".to_string(),
                                other => other.unwrap_or_default().to_string(),
                            };
                            match p["size"].as_u64().filter(|s| *s > 0) {
                                Some(sz) => format!("{} (~{})", name, widgets::fmt_bytes(sz)),
                                None => name,
                            }
                        })
                        .collect();
                    let cold = self.emu.as_ref().is_some_and(|e| e.cold);
                    let local = match self.emu.as_ref().and_then(|e| e.release.as_ref()) {
                        Some(Ok(info)) => info.local_tag.clone().filter(|l| *l != tag),
                        _ => None,
                    };
                    let mut body = format!(
                        "{}\nhttps://github.com/Detanup01/gbe_fork/releases/tag/{}",
                        crate::i18n::strip_html(&t("modals.emuDownload.body")),
                        tag
                    );
                    if cold {
                        body.push_str("\n\n");
                        body.push_str(&t("modals.emuDownload.coldNote"));
                    }
                    let no = match &local {
                        Some(l) => tf("modals.emuDownload.keepLocal", &[("tag", l)]),
                        None => t("modals.emuDownload.no"),
                    };
                    let mut m = Modal::confirm(
                        t("modals.emuDownload.title"),
                        body,
                        t("modals.emuDownload.yes"),
                        no,
                        false,
                        Action::EmuDownloadConfirmed,
                    );
                    if let Modal::Confirm(c) = &mut m {
                        c.on_no = Some(if local.is_some() { Action::EmuUseLocal } else { Action::EmuDownloadCancelled });
                        c.note = Some(tf(
                            "modals.emuDownload.scope",
                            &[("tag", &tag), ("items", &items.join(", "))],
                        ));
                    }
                    self.queue_modal(m);
                    return;
                }
                let class = smd_core::services::emulator::patch_error_class(&err);
                self.emit(
                    "patch_applied",
                    Some(serde_json::json!({
                        "entry": entry, "outcome": "failed", "variant": variant,
                        "platforms": platform_mix(&targets), "targets": count_bucket(targets.len()),
                        "failures": count_bucket(targets.len()), "fail_class": class, "fail_stage": "command",
                    })),
                );
                if let Some(e) = self.emu.as_mut() {
                    e.busy = false;
                    if class == "av_blocked" {
                        e.av_blocked = true;
                        e.status = Some((
                            Tone::Error,
                            format!(
                                "{}\n{}",
                                t("emulator.avBlockedTitle"),
                                t("emulator.avBlockedHint")
                            ),
                        ));
                    } else {
                        e.status = Some((
                            Tone::Error,
                            tf("emulator.applyError", &[("message", &err)]) + &emu_error_hint(&err),
                        ));
                    }
                }
            }
        }
    }
}
