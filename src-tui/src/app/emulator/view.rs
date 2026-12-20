use super::*;

impl App {
    pub(in crate::app) fn render_emulator(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let tick = self.tick;
        let Some(e) = self.emu.as_mut() else {
            widgets::status(buf, area, Tone::Busy, &t("common.loading"), tick);
            return;
        };
        let mut rest = area;

        let footer = take_bottom(&mut rest, 1);
        let _ = take_bottom(&mut rest, 1);
        if let Some((tone, msg)) = &e.status {
            let h = widgets::status_height(msg, rest.width).min(8);
            let r = take_bottom(&mut rest, h);
            widgets::status(buf, r, *tone, msg, tick);
            let _ = take_bottom(&mut rest, 1);
        }

        let selected = e.selected_targets();
        let patched_count = e.edit_targets.len();
        let mut specs = Vec::new();
        let home_label = if e.edit_mode {
            t("emulator.backToHome")
        } else {
            t("emulator.goToHome")
        };
        specs.push(ButtonSpec::new(
            home_label,
            Fid::new("emu.home"),
            Action::EmuDone,
            Btn::Secondary,
        ));
        if patched_count > 0 {
            specs.push(
                ButtonSpec::new(
                    t("emulator.revert"),
                    Fid::new("emu.revert"),
                    Action::AskEmuRevert,
                    Btn::Danger,
                )
                .enabled(!e.busy),
            );
            let primary = e.edit_mode || selected.is_empty();
            specs.push(
                ButtonSpec::new(
                    t("emulator.saveSettings"),
                    Fid::new("emu.save"),
                    Action::EmuSave,
                    if primary {
                        Btn::Primary
                    } else {
                        Btn::Secondary
                    },
                )
                .enabled(!e.busy && e.settings_prefill_path.is_some()),
            );
        }
        if !e.edit_mode {
            let label = if e.apply_complete {
                t("emulator.goBackHome")
            } else if !selected.is_empty() && selected.iter().all(|t| e.patched.contains(&t.path)) {
                t("emulator.reapply")
            } else if e.av_blocked {
                t("emulator.avBlockedRetry")
            } else {
                t("emulator.apply")
            };
            specs.push(
                ButtonSpec::new(label, Fid::new("emu.apply"), Action::EmuApply, Btn::Primary)
                    .enabled(!e.busy && (!selected.is_empty() || e.apply_complete)),
            );
        }
        widgets::buttons(buf, ctx, footer, &specs, true);
        ctx.prefer(Fid::new(if e.edit_mode { "emu.save" } else { "emu.apply" }));

        let mut sv = ScrollView::begin(ctx, rest, 200, e.scroll);
        let full_w = sv.width();
        let x0 = sv.x();
        let two_col = full_w >= 110;
        let (lw, rw) = if two_col {
            (full_w * 52 / 100, full_w - full_w * 52 / 100 - 3)
        } else {
            (full_w, full_w)
        };

        let (title, desc) = if e.edit_mode {
            (t("emulator.editTitle"), t("emulator.editDescription"))
        } else {
            (t("emulator.title"), t("emulator.description"))
        };
        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &title);
        let h = widgets::wrap_height(&desc, full_w);
        let r = sv.next(h);
        widgets::paragraph(&mut sv.buf, r, &desc, theme::dim());
        if !e.edit_mode {
            let (tone, msg) = match &e.release {
                None => (Tone::Busy, t("emulator.releaseLoading")),
                Some(Ok(info)) => (
                    Tone::Success,
                    tf("emulator.releaseReady", &[("tag", &info.tag)]),
                ),
                Some(Err(err)) => (Tone::Warning, err.clone()),
            };
            let r = sv.next(1);
            widgets::status(&mut sv.buf, r, tone, &msg, tick);
        }
        if !e.edit_mode && patched_count > 0 {
            let msg = if patched_count == e.scan.len() {
                t("emulator.patchedNoticeAll")
            } else {
                tf(
                    "emulator.patchedNoticeSome",
                    &[("patched", &patched_count), ("total", &e.scan.len())],
                )
            };
            let h = widgets::status_height(&msg, full_w);
            let r = sv.next(h);
            widgets::status(&mut sv.buf, r, Tone::Info, &msg, tick);
        }
        sv.gap(1);
        let top = sv.used();

        let mut col = Col {
            x: x0,
            w: lw,
            y: top,
        };
        if e.denuvo {
            let msg = format!("{}: {}", t("select.denuvoTitle"), t("emulator.denuvoNote"));
            let h = widgets::wrap_height(&msg, lw);
            let r = col.next(h);
            widgets::paragraph(&mut sv.buf, r, &msg, theme::warning());
            col.gap(1);
        }
        if let Some(info) = e.patch_info.as_ref() {
            let variant = match info.variant.as_deref() {
                Some("experimental") => format!(" ({})", t("emulator.variantExperimental")),
                Some("regular") => format!(" ({})", t("emulator.variantRegular")),
                _ => String::new(),
            };
            let text = match &info.tag {
                Some(tag) => tf("emulator.patchedWith", &[("tag", tag), ("variant", &variant)]),
                None => t("emulator.patchedWithUnknown"),
            };
            let h = widgets::wrap_height(&text, lw);
            let r = col.next(h);
            widgets::paragraph(&mut sv.buf, r, &text, theme::dim());
            let latest = match &e.release {
                Some(Ok(rel)) => Some(rel.tag.clone()),
                _ => None,
            };
            if let Some(latest) = latest.filter(|l| info.tag.as_deref() != Some(l.as_str())) {
                let r = col.next(1);
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    r.x,
                    r.y,
                    r.width,
                    &ButtonSpec::new(
                        tf("emulator.updateGbe", &[("tag", &latest)]),
                        Fid::new("emu.updateGbe"),
                        Action::EmuUpdateGbe,
                        Btn::Primary,
                    )
                    .enabled(!e.busy),
                );
            }
            col.gap(1);
        }
        let r = col.next(1);
        widgets::heading(&mut sv.buf, r, &t("emulator.detectedLabel"));
        if e.scan.is_empty() {
            let r = col.next(1);
            widgets::text(&mut sv.buf, r, &t("emulator.noFiles"), theme::muted());
        } else {
            if !e.selection_explicit && e.selected.is_empty() {
                e.selected = default_selection(&e.scan);
                e.selection_explicit = true;
            }
            let dir = e.game_dir.clone();
            for (i, f) in e.scan.iter().enumerate() {
                let r = col.next(1);
                let rel = f
                    .path
                    .strip_prefix(&dir)
                    .unwrap_or(&f.path)
                    .trim_start_matches(['/', '\\'])
                    .to_string();
                let rel = match &f.loader {
                    Some(exe) => tf(
                        "emulator.method.loaderRow",
                        &[("exe", &exe.strip_prefix(&dir).unwrap_or(exe).trim_start_matches(['/', '\\']).to_string())],
                    ),
                    None => rel,
                };
                let checked = e.selected.contains(&f.path);
                let mut tags = vec![
                    widgets::badge(
                        &t(if f.platform == Platform::Linux {
                            "emulator.platformLinux"
                        } else {
                            "emulator.platformWindows"
                        }),
                        theme::get().accent,
                    ),
                    Span::raw(" "),
                    widgets::badge(
                        &t(if f.arch == "x64" {
                            "emulator.archX64"
                        } else {
                            "emulator.archX32"
                        }),
                        theme::get().text_dim,
                    ),
                ];
                if e.patched.contains(&f.path) {
                    tags.push(Span::raw(" "));
                    tags.push(widgets::badge(
                        &t("emulator.patchedBadge"),
                        theme::get().success,
                    ));
                }
                let tags_w: u16 = tags.iter().map(|s| widgets::width(&s.content)).sum();
                let cb_w = r.width.saturating_sub(tags_w + 1);
                widgets::checkbox(
                    &mut sv.buf,
                    ctx,
                    Rect::new(r.x, r.y, cb_w, 1),
                    checked,
                    &widgets::truncate_left(&rel, cb_w.saturating_sub(4)),
                    Fid::idx("emu.file", i),
                    Action::EmuToggleFile(i),
                    !e.edit_mode,
                );
                widgets::line(
                    &mut sv.buf,
                    Rect::new(r.right().saturating_sub(tags_w), r.y, tags_w, 1),
                    Line::from(tags),
                );
            }
            if e.scan.len() > 1 && !e.edit_mode {
                let r = col.next(1);
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    r.x,
                    r.y,
                    r.width,
                    &ButtonSpec::new(
                        t("tui.emu.toggleAll"),
                        Fid::new("emu.allFiles"),
                        Action::EmuSelectAllFiles,
                        Btn::Secondary,
                    ),
                );
            }
        }

        if !e.drm.is_empty() || e.drm_status.is_some() {
            col.gap(1);
            let done = e.drm.is_empty() && matches!(e.drm_status, Some((Tone::Success, _)));
            let r = col.next(1);
            widgets::heading(&mut sv.buf, r, &t(if done { "emulator.drmDoneTitle" } else { "emulator.drmTitle" }));
            if done {
                let d = t("emulator.drmDoneDescription");
                let h = widgets::wrap_height(&d, lw);
                let r = col.next(h);
                widgets::paragraph(&mut sv.buf, r, &d, theme::success());
            }
            if !e.drm.is_empty() {
                let d = t("emulator.drmDescription");
                let h = widgets::wrap_height(&d, lw);
                let r = col.next(h);
                widgets::paragraph(&mut sv.buf, r, &d, theme::dim());
                let dir = e.game_dir.clone();
                for d in &e.drm {
                    let r = col.next(1);
                    let rel = d
                        .path
                        .strip_prefix(&dir)
                        .unwrap_or(&d.path)
                        .trim_start_matches(['/', '\\'])
                        .to_string();
                    let size = widgets::fmt_bytes(d.size_bytes);
                    widgets::text(
                        &mut sv.buf,
                        Rect::new(
                            r.x + 2,
                            r.y,
                            r.width.saturating_sub(widgets::width(&size) + 3),
                            1,
                        ),
                        &rel,
                        theme::warning(),
                    );
                    widgets::text_right(&mut sv.buf, r, &size, theme::muted());
                }
                let r = col.next(1);
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    r.x,
                    r.y,
                    r.width,
                    &ButtonSpec::new(
                        t("emulator.drmRemove"),
                        Fid::new("emu.drm"),
                        Action::EmuRemoveDrm,
                        Btn::Primary,
                    )
                    .enabled(!e.drm_busy),
                );
                let r = col.next(1);
                widgets::text(
                    &mut sv.buf,
                    r,
                    &t("emulator.drmAttribution"),
                    theme::muted(),
                );
            }
            if let Some((tone, msg)) = &e.drm_status {
                let h = widgets::status_height(msg, lw).min(10);
                let r = col.next(h);
                widgets::status(&mut sv.buf, r, *tone, msg, tick);
            }
        }

        if !e.drm_backups.is_empty() {
            col.gap(1);
            let r = col.next(1);
            widgets::heading(&mut sv.buf, r, &t("emulator.drmRestore.title"));
            let d = t("emulator.drmRestore.hint");
            let h = widgets::wrap_height(&d, lw);
            let r = col.next(h);
            widgets::paragraph(&mut sv.buf, r, &d, theme::dim());
            let dir = e.game_dir.clone();
            let label = t("emulator.drmRestore.restore");
            let bw = widgets::width(&label) + 4;
            for (i, b) in e.drm_backups.iter().enumerate() {
                let r = col.next(1);
                let rel = b.path.strip_prefix(&dir).unwrap_or(&b.path).trim_start_matches(['/', '\\']).to_string();
                widgets::text(&mut sv.buf, Rect::new(r.x + 2, r.y, r.width.saturating_sub(bw + 3), 1), &rel, theme::text());
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    r.x + r.width.saturating_sub(bw),
                    r.y,
                    bw,
                    &ButtonSpec::new(label.clone(), Fid::idx("emu.drmRestore", i), Action::EmuRestoreDrm(i), Btn::Secondary),
                );
            }
        }

        if e.merge_plan.is_some() || e.merge_status.is_some() {
            col.gap(1);
            let r = col.next(1);
            widgets::heading(&mut sv.buf, r, &t("emulator.dlcMergeLabel"));
            if let Some(plan) = &e.merge_plan {
                let main = match &plan.main_label {
                    Some(l) => format!("{} ({})", l, plan.main_depot_id),
                    None => plan.main_depot_id.clone(),
                };
                let d = tf(
                    "emulator.dlcMergeHintDetail",
                    &[("count", &plan.to_merge.len()), ("main", &main)],
                );
                let h = widgets::wrap_height(&d, lw);
                let r = col.next(h);
                widgets::paragraph(&mut sv.buf, r, &d, theme::dim());
                for c in &plan.to_merge {
                    let r = col.next(1);
                    let label = c
                        .label
                        .clone()
                        .map(|l| format!(" — {}", l))
                        .unwrap_or_default();
                    widgets::line(
                        &mut sv.buf,
                        r,
                        Line::from(vec![
                            Span::styled(
                                format!("  • {}", c.depot_id),
                                theme::text().add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(label, theme::dim()),
                            Span::raw(" "),
                            widgets::badge(&role_label(&c.role), theme::get().purple),
                        ]),
                    );
                }
                if !plan.skipped.is_empty() {
                    let note = t("emulator.dlcMergeSkippedNote");
                    let h = widgets::wrap_height(&note, lw);
                    let r = col.next(h);
                    hint(&mut sv.buf, r, &note);
                    for c in &plan.skipped {
                        let r = col.next(1);
                        widgets::text(
                            &mut sv.buf,
                            r,
                            &format!(
                                "  • {} ({}, {})",
                                c.depot_id,
                                role_label(&c.role),
                                t("emulator.dlcMergeSkippedTag")
                            ),
                            theme::muted(),
                        );
                    }
                }
                let r = col.next(1);
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    r.x,
                    r.y,
                    r.width,
                    &ButtonSpec::new(
                        t("emulator.dlcMergeButton"),
                        Fid::new("emu.merge"),
                        Action::EmuMergeDlc,
                        Btn::Primary,
                    )
                    .enabled(!e.merge_busy),
                );
            }
            if let Some((tone, msg)) = &e.merge_status {
                let h = widgets::status_height(msg, lw);
                let r = col.next(h);
                widgets::status(&mut sv.buf, r, *tone, msg, tick);
            }
        }

        let plain_windows = e.scan.iter().any(|f| f.platform == Platform::Windows && f.loader.is_none());
        if !e.edit_mode && plain_windows {
            col.gap(1);
            let r = col.next(1);
            widgets::heading(&mut sv.buf, r, &t("emulator.method.label"));
            let r = col.next(1);
            widgets::radio(&mut sv.buf, ctx, r, !e.cold, &format!("{} — {}", t("emulator.method.replace"), t("emulator.method.replaceHint")), Fid::new("emu.methodReplace"), Action::EmuMethod(false));
            let r = col.next(1);
            if e.cold_exes.is_empty() {
                widgets::text(&mut sv.buf, r, &format!("  {} — {}", t("emulator.method.coldclient"), t("emulator.method.coldclientHint")), theme::muted());
            } else {
                widgets::radio(&mut sv.buf, ctx, r, e.cold, &format!("{} — {}", t("emulator.method.coldclient"), t("emulator.method.coldclientHint")), Fid::new("emu.methodCold"), Action::EmuMethod(true));
            }
            if e.cold {
                let r = col.next(1);
                widgets::text(&mut sv.buf, Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), 1), &t("emulator.method.exe"), theme::text());
                let dir = e.game_dir.clone();
                for (i, exe) in e.cold_exes.iter().enumerate().take(12) {
                    let r = col.next(1);
                    let rel = exe.strip_prefix(&dir).unwrap_or(exe).trim_start_matches(['/', '\\']).to_string();
                    widgets::radio(&mut sv.buf, ctx, Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), 1), e.cold_idx == i, &rel, Fid::idx("emu.coldExe", i), Action::EmuColdExe(i));
                }
                let h = widgets::wrap_height(&t("emulator.method.exeHint"), lw.saturating_sub(4));
                let r = col.next(h);
                hint(&mut sv.buf, Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), r.height), &t("emulator.method.exeHint"));
            }
        }
        if e.cold_steam_running {
            col.gap(1);
            let msg = t("emulator.method.steamRunning");
            let h = widgets::wrap_height(&msg, lw);
            let r = col.next(h);
            widgets::paragraph(&mut sv.buf, r, &msg, theme::warning());
            let r = col.next(1);
            widgets::button(&mut sv.buf, ctx, r.x, r.y, r.width, &ButtonSpec::new(t("emulator.method.closeSteam"), Fid::new("emu.coldSteam"), Action::EmuColdSteam, Btn::Primary));
        }
        if !e.edit_mode && !e.cold {
            col.gap(1);
            let r = col.next(1);
            widgets::heading(&mut sv.buf, r, &t("emulator.variantLabel"));
            let r = col.next(1);
            widgets::radio(
                &mut sv.buf,
                ctx,
                r,
                !e.experimental,
                &format!(
                    "{} — {}",
                    t("emulator.variantRegular"),
                    t("emulator.variantRegularHint")
                ),
                Fid::new("emu.regular"),
                Action::EmuVariant(false),
            );
            let r = col.next(1);
            widgets::radio(
                &mut sv.buf,
                ctx,
                r,
                e.experimental,
                &format!(
                    "{} — {}",
                    t("emulator.variantExperimental"),
                    t("emulator.variantExperimentalHint")
                ),
                Fid::new("emu.experimental"),
                Action::EmuVariant(true),
            );
        }
        col.gap(1);
        let has_windows = e.scan.iter().any(|f| f.platform == Platform::Windows);
        let r = col.next(1);
        widgets::checkbox(
            &mut sv.buf,
            ctx,
            r,
            e.bypass && has_windows,
            &t("emulator.bypassLabel"),
            Fid::new("emu.bypass"),
            Action::EmuToggleBypass,
            has_windows,
        );
        let bh = if has_windows {
            t("emulator.bypassHint")
        } else {
            t("emulator.bypassLinuxNote")
        };
        let h = widgets::wrap_height(&bh, lw.saturating_sub(4));
        let r = col.next(h);
        hint(
            &mut sv.buf,
            Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), r.height),
            &bh,
        );
        col.gap(1);
        let game_data_on = !self.prefs.emu_game_data_off;
        let r = col.next(1);
        widgets::checkbox(
            &mut sv.buf,
            ctx,
            r,
            game_data_on,
            &t("emulator.gameData.label"),
            Fid::new("emu.gameData"),
            Action::EmuToggleGameData,
            true,
        );
        let gh = t("emulator.gameData.hint");
        let h = widgets::wrap_height(&gh, lw.saturating_sub(4));
        let r = col.next(h);
        hint(
            &mut sv.buf,
            Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), r.height),
            &gh,
        );
        let r = col.next(1);
        widgets::button(
            &mut sv.buf,
            ctx,
            r.x + 4,
            r.y,
            r.width.saturating_sub(4),
            &ButtonSpec::new(
                t("emulator.gameData.generate"),
                Fid::new("emu.gameDataNow"),
                Action::EmuWriteGameData,
                Btn::Secondary,
            ),
        );
        let left_end = col.y;

        let mut col = if two_col {
            Col {
                x: x0 + lw + 3,
                w: rw,
                y: top,
            }
        } else {
            Col {
                x: x0,
                w: lw,
                y: left_end + 1,
            }
        };
        let r = col.next(1);
        widgets::heading(
            &mut sv.buf,
            r,
            &format!(
                "{} ({})",
                t("emulator.settingsLabel"),
                t("emulator.settingsOptional")
            ),
        );
        let hint_text = if !e.edit_targets.is_empty() {
            t("emulator.settingsHintPatched")
        } else if e.standalone {
            t("emulator.settingsHintStandalone")
        } else {
            t("emulator.settingsHint")
        };
        let h = widgets::wrap_height(&hint_text, col.w);
        let r = col.next(h);
        hint(&mut sv.buf, r, &hint_text);
        col.gap(1);
        let watcher = t("tui.emu.achievementWatcher");
        let h = widgets::wrap_height(&watcher, col.w);
        let r = col.next(h);
        hint(&mut sv.buf, r, &watcher);
        col.gap(1);
        let query = e.settings_search.trimmed().to_lowercase();
        let changed_only = e.settings_changed_only;
        let filtering = !query.is_empty() || changed_only;
        let r = col.next(3);
        let search_label = t("emulator.settingsSearch");
        widgets::input(
            &mut sv.buf,
            ctx,
            r,
            &mut e.settings_search,
            InputSpec {
                label: &search_label,
                placeholder: "",
                fid: Fid::new("emu.settingsSearch"),
                id: InputId::EmuSettingsSearch,
                error: false,
            },
        );
        let r = col.next(1);
        widgets::checkbox(
            &mut sv.buf,
            ctx,
            r,
            changed_only,
            &t("emulator.settingsOnlyChanged"),
            Fid::new("emu.settingsChanged"),
            Action::EmuSettingsChangedOnly,
            true,
        );
        let r = col.next(1);
        widgets::button(
            &mut sv.buf,
            ctx,
            r.x,
            r.y,
            r.width,
            &ButtonSpec::new(
                t("emulator.settingsReset"),
                Fid::new("emu.settingsReset"),
                Action::EmuSettingsReset,
                Btn::Secondary,
            ),
        );
        col.gap(1);
        let has_target = e.extra_target().is_some();
        let patched = e.game_patched();
        if e.section >= crate::app::emu_extras::EXTRA_SAVES && (!has_target || (e.section == crate::app::emu_extras::EXTRA_SAVES && !patched)) {
            e.section = 0;
        }
        let tabs: Vec<ButtonSpec> = SECTIONS
            .iter()
            .enumerate()
            .filter(|(i, _)| *i < crate::app::emu_extras::EXTRA_SAVES || (has_target && (*i != crate::app::emu_extras::EXTRA_SAVES || patched)))
            .map(|(i, key)| {
                let kind = if e.section == i && !filtering {
                    Btn::Primary
                } else {
                    Btn::Secondary
                };
                let count = e.changed_in_section(i);
                let label = if count > 0 { format!("{} ({})", t(key), count) } else { t(key) };
                ButtonSpec::new(
                    label,
                    Fid::idx("emu.section", i),
                    Action::EmuSection(i),
                    kind,
                )
            })
            .collect();
        let rows = widgets::button_rows(&tabs, col.w);
        let r = col.next(rows);
        widgets::buttons_wrapped(&mut sv.buf, ctx, r, &tabs);
        col.gap(1);
        let mut shown = 0usize;
        for (i, f) in TEXT_FIELDS.iter().enumerate() {
            let changed = !e.fields[i].trimmed().is_empty();
            if !e.setting_visible(f.section, f.key, f.label, changed, &query) {
                continue;
            }
            shown += 1;
            let r = col.next(3);
            let label = t(&field_text(f.label));
            widgets::input(
                &mut sv.buf,
                ctx,
                r,
                &mut e.fields[i],
                InputSpec {
                    label: &label,
                    placeholder: &placeholder(f.placeholder),
                    fid: Fid::idx("emu.field", i),
                    id: InputId::EmuField(i),
                    error: false,
                },
            );
            let hk = t(&format!("{}Hint", field_text(f.label)));
            let h = widgets::wrap_height(&hk, col.w);
            let r = col.next(h);
            hint(&mut sv.buf, r, &hk);
        }
        if e.setting_visible(SYSTEM_SECTION, "steam_hardware_type", "steamHardwareType", !e.hardware_type.is_empty(), &query) {
            shown += 1;
            let r = col.next(1);
            widgets::paragraph(&mut sv.buf, r, &t("emulator.fields.steamHardwareType"), theme::text());
            for (i, (value, label)) in HARDWARE_TYPES.iter().enumerate() {
                let r = col.next(1);
                widgets::radio(
                    &mut sv.buf,
                    ctx,
                    r,
                    e.hardware_type == *value,
                    &t(&format!("emulator.fields.{}", label)),
                    Fid::idx("emu.hardware", i),
                    Action::EmuHardwareType(i),
                );
            }
            let hk = t("emulator.fields.steamHardwareTypeHint");
            let h = widgets::wrap_height(&hk, col.w);
            let r = col.next(h);
            hint(&mut sv.buf, r, &hk);
            col.gap(1);
        }
        if !filtering && e.section >= crate::app::emu_extras::EXTRA_SAVES {
            render_extras(e, &mut sv.buf, ctx, &mut col, tick);
        }
        let show_controller = !filtering && e.section == CONTROLLER_SECTION;
        if show_controller {
            let r = col.next(1);
            widgets::checkbox(
                &mut sv.buf,
                ctx,
                r,
                e.controller,
                &t("emulator.controller.label"),
                Fid::new("emu.controller"),
                Action::EmuToggleController,
                true,
            );
            let ch = crate::i18n::strip_html(&t("emulator.controller.hint"));
            let h = widgets::wrap_height(&ch, col.w.saturating_sub(4));
            let r = col.next(h);
            hint(&mut sv.buf, Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), r.height), &ch);
            col.gap(1);
            let status_key = if e.controller_checking {
                "checking"
            } else {
                match &e.controller_info {
                    Some(i) if i.layout => "statusLayout",
                    Some(i) if matches!(i.support.as_deref(), Some("full") | Some("partial")) => "statusSupport",
                    Some(_) => "statusNone",
                    None => "statusUnknown",
                }
            };
            let st = t(&format!("emulator.controller.{}", status_key));
            let h = widgets::wrap_height(&st, col.w);
            let r = col.next(h);
            hint(&mut sv.buf, r, &st);
            if e.controller_needs_experimental() {
                let (text, style) = if e.experimental {
                    (t("emulator.controller.experimentalNote"), theme::dim())
                } else {
                    (t("emulator.controller.regularWarning"), theme::warning())
                };
                let h = widgets::wrap_height(&text, col.w);
                let r = col.next(h);
                widgets::paragraph(&mut sv.buf, r, &text, style);
            }
            col.gap(1);
            let r = col.next(3);
            let label = t("emulator.controller.layoutFile");
            widgets::input(
                &mut sv.buf,
                ctx,
                r,
                &mut e.controller_file,
                InputSpec {
                    label: &label,
                    placeholder: &t("emulator.controller.noFile"),
                    fid: Fid::new("emu.controllerFile"),
                    id: InputId::EmuControllerFile,
                    error: false,
                },
            );
            let lh = crate::i18n::strip_html(&t("emulator.controller.layoutFileHint"));
            let h = widgets::wrap_height(&lh, col.w);
            let r = col.next(h);
            hint(&mut sv.buf, r, &lh);
            col.gap(1);
            let r = col.next(1);
            widgets::paragraph(&mut sv.buf, r, &t("emulator.fields.controllerType"), theme::text());
            for (i, (value, name)) in CONTROLLER_TYPES.iter().enumerate() {
                let r = col.next(1);
                widgets::radio(
                    &mut sv.buf,
                    ctx,
                    r,
                    e.controller_type.eq_ignore_ascii_case(value),
                    &placeholder(name),
                    Fid::idx("emu.controllerType", i),
                    Action::EmuControllerType(i),
                );
            }
            let th = t("emulator.fields.controllerTypeHint");
            let h = widgets::wrap_height(&th, col.w);
            let r = col.next(h);
            hint(&mut sv.buf, r, &th);
            let xh = t("emulator.controller.xinputHint");
            let h = widgets::wrap_height(&xh, col.w);
            let r = col.next(h);
            hint(&mut sv.buf, r, &xh);
            col.gap(1);
        }
        for (i, f) in BOOL_FIELDS.iter().enumerate() {
            let on = e.bools.get(f.key).copied().unwrap_or(false);
            if !e.setting_visible(f.section, f.key, f.label, on, &query) {
                continue;
            }
            shown += 1;
            let r = col.next(1);
            widgets::checkbox(
                &mut sv.buf,
                ctx,
                r,
                on,
                &t(&field_text(f.label)),
                Fid::idx("emu.bool", i),
                Action::EmuToggleField(i),
                true,
            );
            let hk = t(&format!("{}Hint", field_text(f.label)));
            let h = widgets::wrap_height(&hk, col.w.saturating_sub(4));
            let r = col.next(h);
            hint(
                &mut sv.buf,
                Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), r.height),
                &hk,
            );
        }
        if filtering && shown == 0 {
            let r = col.next(1);
            hint(&mut sv.buf, r, &t("emulator.settingsNoMatch"));
        }
        let right_end = col.y;
        sv.advance_to(left_end.max(right_end));

        let mut scroll = e.scroll;
        sv.finish(buf, ctx, &mut scroll, ScrollTarget::Page);
        if let Some(e) = self.emu.as_mut() {
            e.scroll = scroll;
        }
    }
}
