use super::*;

impl App {
    pub(in crate::app) fn render_settings(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        let tabs = take_top(&mut rest, 1);
        let mut x = tabs.x;
        for (i, key) in TABS.iter().enumerate() {
            let label = t(key);
            let kind = if self.set.tab == i {
                Btn::Primary
            } else {
                Btn::Secondary
            };
            let room = tabs.right().saturating_sub(x);
            if room < 6 {
                break;
            }
            x += widgets::button(
                buf,
                ctx,
                x,
                tabs.y,
                room,
                &ButtonSpec::new(
                    label,
                    Fid::idx("settings.tab", i),
                    Action::SettingsTab(i),
                    kind,
                ),
            ) + 1;
        }
        let _ = take_top(&mut rest, 1);

        let footer = take_bottom(&mut rest, 1);
        let _ = take_bottom(&mut rest, 1);
        if let Some((tone, msg)) = &self.set.status {
            let r = take_bottom(&mut rest, 1);
            widgets::status(buf, r, *tone, msg, self.tick);
        }
        let dirty = self.set.dirty;
        let mut save = t("settings.save");
        if dirty {
            save.push_str(" •");
        }
        let specs = [
            ButtonSpec::new(
                t("tui.settings.revert"),
                Fid::new("settings.revert"),
                Action::SettingsRevert,
                Btn::Secondary,
            )
            .enabled(dirty),
            ButtonSpec::new(
                save,
                Fid::new("settings.save"),
                Action::SettingsSave,
                Btn::Primary,
            ),
        ];
        widgets::buttons(buf, ctx, footer, &specs, true);

        if self.set.tab == 2 {
            self.render_sources_tab(buf, rest, ctx);
            return;
        }
        let mut sv = ScrollView::begin(ctx, rest, 120, self.set.scroll);
        let w = sv.width();
        match self.set.tab {
            0 => self.render_general(&mut sv, ctx, w),
            1 => self.render_downloads(&mut sv, ctx, w),
            3 => self.render_keys(&mut sv, ctx, w),
            4 => self.render_account_tab(&mut sv, ctx, w),
            _ => self.render_about(&mut sv, ctx, w),
        }
        let mut scroll = self.set.scroll;
        sv.finish(buf, ctx, &mut scroll, ScrollTarget::Page);
        self.set.scroll = scroll;
        ctx.prefer(Fid::idx("settings.tab", self.set.tab));
    }

    #[allow(clippy::too_many_arguments)]
    fn toggle_row(
        &self,
        sv: &mut ScrollView,
        ctx: &mut Ctx,
        w: u16,
        on: bool,
        label: &str,
        hint_text: &str,
        fid: Fid,
        action: Action,
    ) {
        let r = sv.next(1);
        widgets::checkbox(&mut sv.buf, ctx, r, on, label, fid, action, true);
        let h = widgets::wrap_height(hint_text, w.saturating_sub(4));
        let r = sv.next(h);
        hint(
            &mut sv.buf,
            Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), r.height),
            hint_text,
        );
        sv.gap(1);
    }

    fn render_general(&mut self, sv: &mut ScrollView, ctx: &mut Ctx, w: u16) {
        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("settings.language"));
        let current = i18n::language();
        for (i, (code, name)) in i18n::LANGUAGES.iter().enumerate() {
            let r = sv.next(1);
            widgets::radio(
                &mut sv.buf,
                ctx,
                r,
                current == *code,
                name,
                Fid::idx("settings.lang", i),
                Action::SettingsLanguage(code),
            );
        }
        let r = sv.next(1);
        hint(&mut sv.buf, r, &t("tui.settings.languageHint"));
        sv.gap(1);

        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("tui.settings.theme"));
        for (i, mode) in ThemeMode::ALL.iter().enumerate() {
            let r = sv.next(1);
            widgets::radio(
                &mut sv.buf,
                ctx,
                r,
                self.prefs.theme == *mode,
                &t(mode.label_key()),
                Fid::idx("settings.theme", i),
                Action::SettingsTheme(*mode),
            );
        }
        let note = if theme::no_color() {
            t("tui.settings.noColor")
        } else if !theme::supports_truecolor() {
            t("tui.settings.noTruecolor")
        } else {
            String::new()
        };
        if !note.is_empty() {
            let h = widgets::wrap_height(&note, w);
            let r = sv.next(h);
            hint(&mut sv.buf, r, &note);
        }
        sv.gap(1);

        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("tui.settings.behaviour"));
        let d = self.set.draft.clone();
        self.toggle_row(
            sv,
            ctx,
            w,
            d.auto_update,
            &t("settings.autoUpdateToggle"),
            &t("tui.settings.autoUpdateHint"),
            Fid::new("settings.autoUpdate"),
            Action::SettingsToggle(SettingToggle::AutoUpdate),
        );
        let r = sv.next(1);
        widgets::button(
            &mut sv.buf,
            ctx,
            r.x + 4,
            r.y,
            r.width,
            &ButtonSpec::new(
                t("tui.settings.checkNow"),
                Fid::new("settings.checkUpdates"),
                Action::CheckUpdates,
                Btn::Secondary,
            ),
        );
        sv.gap(1);
        let accepted = self.settings.telemetry_consent == TelemetryConsent::Accepted;
        self.toggle_row(
            sv,
            ctx,
            w,
            accepted,
            &t("settings.telemetryToggle"),
            &t("settings.telemetryHint"),
            Fid::new("settings.telemetry"),
            Action::SettingsToggle(SettingToggle::Telemetry),
        );
        self.toggle_row(
            sv,
            ctx,
            w,
            accepted && self.settings.telemetry_behavior == TelemetryConsent::Accepted,
            &t("settings.telemetryBehavior"),
            &t("settings.telemetryBehaviorHint"),
            Fid::new("settings.behavior"),
            Action::SettingsToggle(SettingToggle::Behavior),
        );
        let remote = self.set.draft.remote_updates;
        self.toggle_row(
            sv,
            ctx,
            w,
            remote,
            &t("settings.remoteUpdates"),
            &t("settings.remoteUpdatesHint"),
            Fid::new("settings.remoteUpdates"),
            Action::SettingsToggle(SettingToggle::RemoteUpdates),
        );
    }

    fn render_downloads(&mut self, sv: &mut ScrollView, ctx: &mut Ctx, w: u16) {
        let browse = ButtonSpec::new(
            t("tui.browse.button"),
            Fid::new("settings.browseDir"),
            Action::Browse(BrowsePurpose::SettingsDownloadDir),
            Btn::Secondary,
        );
        let r = sv.next(3);
        crate::app::source::input_with_button(
            &mut sv.buf,
            ctx,
            r,
            &mut self.set.inputs[SETTING_DOWNLOAD_DIR],
            InputSpec {
                label: &t("select.downloadLocation"),
                placeholder: "",
                fid: Fid::idx("settings.input", SETTING_DOWNLOAD_DIR),
                id: InputId::Setting(SETTING_DOWNLOAD_DIR),
                error: false,
            },
            &browse,
        );
        sv.gap(1);
        let check = ButtonSpec::new(
            t("tui.settings.steamPathCheck"),
            Fid::new("settings.steamCheck"),
            Action::CheckSteamDir,
            Btn::Secondary,
        );
        let r = sv.next(3);
        crate::app::source::input_with_button(
            &mut sv.buf,
            ctx,
            r,
            &mut self.set.inputs[SETTING_STEAM],
            InputSpec {
                label: &t("settings.steamPath"),
                placeholder: &t("settings.steamPathPlaceholder"),
                fid: Fid::idx("settings.input", SETTING_STEAM),
                id: InputId::Setting(SETTING_STEAM),
                error: false,
            },
            &check,
        );
        if let Some((tone, msg)) = self.set.steam_status.clone() {
            let r = sv.next(widgets::status_height(&msg, w));
            widgets::status(&mut sv.buf, r, tone, &msg, self.tick);
        }
        let ht = t("settings.steamPathHint");
        let r = sv.next(widgets::wrap_height(&ht, w));
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
        let d = self.set.draft.clone();
        if embedded_tools::AVAILABLE {
            self.toggle_row(
                sv,
                ctx,
                w,
                d.use_native_downloader,
                &t("settings.nativeDownloaderToggle"),
                &t("settings.nativeDownloaderHint"),
                Fid::new("settings.native"),
                Action::SettingsToggle(SettingToggle::NativeDownloader),
            );
        } else {
            let text = t("settings.nativeDownloaderOnly");
            let r = sv.next(widgets::wrap_height(&text, w));
            hint(&mut sv.buf, r, &text);
            sv.gap(1);
        }
        self.toggle_row(
            sv,
            ctx,
            w,
            d.cancel_keep_files,
            &t("settings.cancelKeepFilesToggle"),
            &t("settings.cancelKeepFilesHint"),
            Fid::new("settings.keepFiles"),
            Action::SettingsToggle(SettingToggle::CancelKeepFiles),
        );
        let r = sv.next(1);
        let label = format!("{}: ", t("settings.folderStyle"));
        widgets::text(&mut sv.buf, r, &label, theme::text());
        let mut x = r.x + widgets::width(&label);
        let styles: [(&'static str, &str); 3] =
            [("", "220 - Half-Life 2"), ("underscore", "220_Half-Life_2"), ("dash", "220-Half-Life-2")];
        for (i, (value, example)) in styles.iter().enumerate() {
            let cell = Rect::new(x, r.y, r.right().saturating_sub(x), 1);
            x += widgets::radio(
                &mut sv.buf,
                ctx,
                cell,
                d.folder_style == *value,
                example,
                Fid::idx("settings.folderStyle", i),
                Action::SettingsFolderStyle(value),
            ) + 2;
        }
        let ht = t("settings.folderStyleHint");
        let r = sv.next(widgets::wrap_height(&ht, w));
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
        self.render_depot_selection(sv, ctx, w, &d);

        let fields: [(usize, &str, &str, &str); 5] = [
            (
                SETTING_CHUNKS,
                "settings.chunkConcurrency",
                "settings.chunkConcurrencyHint",
                "16",
            ),
            (
                SETTING_RETRIES,
                "settings.maxRetries",
                "settings.maxRetriesHint",
                "3",
            ),
            (
                SETTING_DD_ARGS,
                "settings.ddExtraArgs",
                "settings.ddExtraArgsHint",
                "-max-downloads 8 -verify-all",
            ),
            (
                SETTING_SPEED,
                "settings.speedLimit",
                "settings.speedLimitHint",
                "@settings.speedLimitExample",
            ),
            (
                SETTING_PROXY,
                "settings.proxy",
                "settings.proxyHint",
                "@settings.proxyPlaceholder",
            ),
        ];
        for (idx, label, hint_key, ph) in fields {
            if idx == SETTING_DD_ARGS && !embedded_tools::AVAILABLE {
                continue;
            }
            let placeholder = match ph.strip_prefix('@') {
                Some(k) => t(k),
                None => ph.to_string(),
            };
            let r = sv.next(3);
            widgets::input(
                &mut sv.buf,
                ctx,
                r,
                &mut self.set.inputs[idx],
                InputSpec {
                    label: &t(label),
                    placeholder: &placeholder,
                    fid: Fid::idx("settings.input", idx),
                    id: InputId::Setting(idx),
                    error: false,
                },
            );
            if idx == SETTING_PROXY {
                let r = sv.next(1);
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    r.x,
                    r.y,
                    r.width,
                    &ButtonSpec::new(
                        t("settings.proxyTest"),
                        Fid::new("settings.proxyTest"),
                        Action::TestProxy,
                        Btn::Secondary,
                    ),
                );
                if let Some((tone, msg)) = self.set.proxy_status.clone() {
                    let r = sv.next(widgets::status_height(&msg, w));
                    widgets::status(&mut sv.buf, r, tone, &msg, self.tick);
                }
                let ht = t(hint_key);
                let r = sv.next(widgets::wrap_height(&ht, w));
                hint(&mut sv.buf, r, &ht);
                sv.gap(1);
                self.render_download_server(sv, ctx, w);
                continue;
            }
            let ht = t(hint_key);
            let h = widgets::wrap_height(&ht, w);
            let r = sv.next(h);
            hint(&mut sv.buf, r, &ht);
            sv.gap(1);
        }
    }

    fn render_download_server(&mut self, sv: &mut ScrollView, ctx: &mut Ctx, w: u16) {
        let r = sv.next(1);
        let label = format!("{}: ", t("settings.downloadServer"));
        widgets::text(&mut sv.buf, r, &label, theme::text());
        let mut x = r.x + widgets::width(&label);
        let current = if self.set.server_custom {
            t("settings.downloadServerCustom")
        } else {
            match smd_core::services::cdn_servers::region_name(self.set.draft.download_region) {
                Some(name) => {
                    let key = format!("settings.regions.{}", self.set.draft.download_region);
                    let local = t(&key);
                    tf("settings.downloadServerRegion", &[("name", &if local == key { name.to_string() } else { local })])
                }
                None => t("settings.downloadServerAuto"),
            }
        };
        x += widgets::button(
            &mut sv.buf,
            ctx,
            x,
            r.y,
            r.right().saturating_sub(x),
            &ButtonSpec::new("◂", Fid::new("settings.serverPrev"), Action::SettingsServer(-1), Btn::Secondary),
        ) + 1;
        let cw = widgets::width(&current) + 2;
        widgets::text(
            &mut sv.buf,
            Rect::new(x, r.y, cw.min(r.right().saturating_sub(x)), 1),
            &format!(" {} ", current),
            theme::accent(),
        );
        x += cw + 1;
        widgets::button(
            &mut sv.buf,
            ctx,
            x,
            r.y,
            r.right().saturating_sub(x),
            &ButtonSpec::new("▸", Fid::new("settings.serverNext"), Action::SettingsServer(1), Btn::Secondary),
        );
        if self.set.server_custom {
            let r = sv.next(3);
            let ph = t("settings.downloadServerPlaceholder");
            let label = t("settings.downloadServerCustom");
            widgets::input(
                &mut sv.buf,
                ctx,
                r,
                &mut self.set.inputs[SETTING_SERVER],
                InputSpec {
                    label: &label,
                    placeholder: &ph,
                    fid: Fid::idx("settings.input", SETTING_SERVER),
                    id: InputId::Setting(SETTING_SERVER),
                    error: false,
                },
            );
            let ht = t("settings.downloadServerCustomHint");
            let r = sv.next(widgets::wrap_height(&ht, w));
            hint(&mut sv.buf, r, &ht);
        }
        let ht = t("settings.downloadServerHint");
        let r = sv.next(widgets::wrap_height(&ht, w));
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
    }

    fn render_depot_selection(
        &mut self,
        sv: &mut ScrollView,
        ctx: &mut Ctx,
        w: u16,
        d: &smd_core::services::settings::Settings,
    ) {
        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("settings.depotSelection"));
        self.toggle_row(
            sv,
            ctx,
            w,
            d.auto_select_depots,
            &t("settings.autoSelectDepots"),
            &t("settings.autoSelectDepotsHint"),
            Fid::new("settings.autoSelect"),
            Action::SettingsToggle(SettingToggle::AutoSelectDepots),
        );
        let r = sv.next(1);
        let r = Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), 1);
        widgets::checkbox(
            &mut sv.buf,
            ctx,
            r,
            d.auto_start_download,
            &t("settings.autoStartDownload"),
            Fid::new("settings.autoStart"),
            Action::SettingsToggle(SettingToggle::AutoStartDownload),
            d.auto_select_depots,
        );
        let r = sv.next(1);
        let r = Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), 1);
        widgets::checkbox(
            &mut sv.buf,
            ctx,
            r,
            d.include_dlc,
            &t("settings.includeDlc"),
            Fid::new("settings.includeDlc"),
            Action::SettingsToggle(SettingToggle::IncludeDlc),
            d.auto_select_depots,
        );
        sv.gap(1);
        self.toggle_row(
            sv,
            ctx,
            w,
            d.latest_manifests,
            &t("settings.latestManifests"),
            &t("settings.latestManifestsHint"),
            Fid::new("settings.latestManifests"),
            Action::SettingsToggle(SettingToggle::LatestManifests),
        );
        let r = sv.next(1);
        let label = format!("{}: ", t("settings.targetPlatform"));
        widgets::text(&mut sv.buf, r, &label, theme::text());
        let mut x = r.x + widgets::width(&label);
        let options: [(&'static str, String); 4] = [
            ("", t("settings.auto")),
            ("windows", "Windows".into()),
            ("linux", "Linux".into()),
            ("macos", "macOS".into()),
        ];
        let chosen = depot_select::parse_platforms(&d.target_platform);
        for (i, (value, name)) in options.iter().enumerate() {
            let room = r.right().saturating_sub(x);
            let cell = Rect::new(x, r.y, room, 1);
            x += if value.is_empty() {
                widgets::radio(
                    &mut sv.buf,
                    ctx,
                    cell,
                    chosen.is_empty(),
                    name,
                    Fid::idx("settings.platform", i),
                    Action::SettingsPlatform(value),
                )
            } else {
                widgets::checkbox(
                    &mut sv.buf,
                    ctx,
                    cell,
                    chosen.iter().any(|c| c == value),
                    name,
                    Fid::idx("settings.platform", i),
                    Action::SettingsPlatform(value),
                    true,
                )
            } + 2;
        }
        let r = sv.next(1);
        let label = format!("{}: ", t("settings.gameLanguage"));
        widgets::text(&mut sv.buf, r, &label, theme::text());
        let mut x = r.x + widgets::width(&label);
        let current = if d.game_language.is_empty() {
            t("settings.gameLanguageAuto")
        } else {
            let key = format!("steamLanguages.{}", d.game_language);
            let name = t(&key);
            if name == key { d.game_language.clone() } else { name }
        };
        x += widgets::button(
            &mut sv.buf,
            ctx,
            x,
            r.y,
            r.right().saturating_sub(x),
            &ButtonSpec::new("◂", Fid::new("settings.gameLangPrev"), Action::SettingsGameLanguage(-1), Btn::Secondary),
        ) + 1;
        let cw = widgets::width(&current) + 2;
        widgets::text(
            &mut sv.buf,
            Rect::new(x, r.y, cw.min(r.right().saturating_sub(x)), 1),
            &format!(" {} ", current),
            theme::accent(),
        );
        x += cw + 1;
        widgets::button(
            &mut sv.buf,
            ctx,
            x,
            r.y,
            r.right().saturating_sub(x),
            &ButtonSpec::new("▸", Fid::new("settings.gameLangNext"), Action::SettingsGameLanguage(1), Btn::Secondary),
        );
        let ht = t("settings.targetPlatformHint");
        let h = widgets::wrap_height(&ht, w);
        let r = sv.next(h);
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
    }

    fn render_keys(&mut self, sv: &mut ScrollView, ctx: &mut Ctx, w: u16) {
        let fields: [(usize, &str, &str, &str); 4] = [
            (
                SETTING_MH,
                "select.manifestHubLabel",
                "select.manifestHubPlaceholder",
                "select.manifestHubHint",
            ),
            (
                SETTING_HUBCAP,
                "settings.hubcapApiKey",
                "settings.hubcapApiKeyPlaceholder",
                "settings.hubcapApiKeyHint",
            ),
            (
                SETTING_RYUU,
                "settings.ryuuApiKey",
                "settings.ryuuApiKeyPlaceholder",
                "settings.ryuuApiKeyHint",
            ),
            (
                SETTING_WEBAPI,
                "settings.steamWebApiKey",
                "settings.steamWebApiKeyPlaceholder",
                "settings.steamWebApiKeyHint",
            ),
        ];
        for (idx, label, ph, hint_key) in fields {
            let mask_label = if self.set.inputs[idx].masked {
                t("tui.show")
            } else {
                t("tui.hide")
            };
            let mask = ButtonSpec::new(
                mask_label,
                Fid::idx("settings.mask", idx),
                Action::ToggleMask(InputId::Setting(idx)),
                Btn::Secondary,
            );
            let r = sv.next(3);
            crate::app::source::input_with_button(
                &mut sv.buf,
                ctx,
                r,
                &mut self.set.inputs[idx],
                InputSpec {
                    label: &t(label),
                    placeholder: &t(ph),
                    fid: Fid::idx("settings.input", idx),
                    id: InputId::Setting(idx),
                    error: false,
                },
                &mask,
            );
            let ht = t(hint_key);
            let h = widgets::wrap_height(&ht, w);
            let r = sv.next(h);
            hint(&mut sv.buf, r, &ht);
            sv.gap(1);
        }
        let r = sv.next(1);
        let label = format!("{}: ", t("emulator.gameData.media"));
        widgets::text(&mut sv.buf, r, &label, theme::text());
        let mut x = r.x + widgets::width(&label);
        let current = smd_core::services::game_data::MediaLevel::parse(&self.set.draft.game_data_media);
        let options: [(&'static str, &str); 3] = [
            ("off", "emulator.gameData.mediaOff"),
            ("images", "emulator.gameData.mediaImages"),
            ("all", "emulator.gameData.mediaAll"),
        ];
        for (i, (value, key)) in options.iter().enumerate() {
            let room = r.right().saturating_sub(x);
            x += widgets::radio(
                &mut sv.buf,
                ctx,
                Rect::new(x, r.y, room, 1),
                current.as_str() == *value,
                &t(key),
                Fid::idx("settings.gameMedia", i),
                Action::SettingsGameMedia(value),
            ) + 2;
        }
        let ht = t("emulator.gameData.mediaHint");
        let h = widgets::wrap_height(&ht, w);
        let r = sv.next(h);
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
        let note = t("tui.settings.mhStoredLocally");
        let h = widgets::wrap_height(&note, w);
        let r = sv.next(h);
        hint(&mut sv.buf, r, &note);
    }

    fn render_about(&mut self, sv: &mut ScrollView, ctx: &mut Ctx, w: u16) {
        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("settings.debugInfo"));
        for (k, v) in build_info(&self.settings) {
            let r = sv.next(1);
            widgets::line(
                &mut sv.buf,
                r,
                Line::from(vec![
                    Span::styled(format!("{:<14}", k), theme::dim()),
                    Span::styled(v, theme::text()),
                ]),
            );
        }
        let r = sv.next(1);
        widgets::button(
            &mut sv.buf,
            ctx,
            r.x,
            r.y,
            r.width,
            &ButtonSpec::new(
                t("settings.copyDebugInfo"),
                Fid::new("settings.copyInfo"),
                Action::CopyBuildInfo,
                Btn::Secondary,
            ),
        );
        let ht = t("settings.debugInfoHint");
        let h = widgets::wrap_height(&ht, w);
        let r = sv.next(h);
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("tui.settings.feedback"));
        let r = sv.next(1);
        widgets::button(
            &mut sv.buf,
            ctx,
            r.x,
            r.y,
            r.width,
            &ButtonSpec::new(
                t("tui.settings.reportBug"),
                Fid::new("settings.reportBug"),
                Action::ReportBug,
                Btn::Secondary,
            ),
        );
        let ht = t("tui.settings.reportBugHint");
        let h = widgets::wrap_height(&ht, w);
        let r = sv.next(h);
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
        let r = sv.next(1);
        widgets::heading(&mut sv.buf, r, &t("tui.settings.paths"));
        let paths = [
            (
                t("tui.settings.dataDir"),
                self.data_dir.to_string_lossy().to_string(),
            ),
            (
                t("tui.settings.debugLog"),
                smd_core::services::debug_log::log_path()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ),
            (
                t("tui.settings.stderrLog"),
                crate::term::stderr_log_path()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
            ),
        ];
        for (k, v) in paths {
            let r = sv.next(1);
            widgets::text(&mut sv.buf, r, &k, theme::dim());
            let r = sv.next(1);
            widgets::text(
                &mut sv.buf,
                Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), 1),
                &v,
                theme::text(),
            );
        }
        let ht = tf(
            "tui.settings.dataDirHint",
            &[("env", &smd_core::paths::DATA_DIR_ENV)],
        );
        let h = widgets::wrap_height(&ht, w);
        let r = sv.next(h);
        hint(&mut sv.buf, r, &ht);
        sv.gap(1);
        let r = sv.next(1);
        widgets::text(
            &mut sv.buf,
            r,
            "https://github.com/MCbabel/Steam-Manifest-Downloader",
            theme::accent(),
        );
    }

    fn render_sources_tab(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        let ht = t("settings.depotSourcesHint");
        let h = widgets::wrap_height(&ht, rest.width).min(4);
        hint(buf, take_top(&mut rest, h), &ht);
        let _ = take_top(&mut rest, 1);
        let add = ButtonSpec::new(
            t("settings.add"),
            Fid::new("settings.addSource"),
            Action::SettingsAddSource,
            Btn::Primary,
        );
        crate::app::source::input_with_button(
            buf,
            ctx,
            take_top(&mut rest, 3),
            &mut self.set.source_add,
            InputSpec {
                label: &t("tui.settings.newSource"),
                placeholder: &t("settings.depotSourcePlaceholder"),
                fid: Fid::new("settings.sourceInput"),
                id: InputId::SettingsSourceAdd,
                error: self.set.source_error.is_some(),
            },
            &add,
        );
        if let Some(e) = &self.set.source_error {
            widgets::status(buf, take_top(&mut rest, 1), Tone::Error, e, 0);
        }
        let _ = take_top(&mut rest, 1);
        let sources = self.settings.depot_sources.clone();
        let list_fid = Fid::new("settings.sources");
        let focused = ctx.is_focused(list_fid);
        let card = widgets::card(
            buf,
            rest,
            Some(&tf(
                "tui.settings.sourceCount",
                &[("count", &sources.len())],
            )),
            focused,
        );
        if sources.is_empty() {
            widgets::text(
                buf,
                Rect::new(card.x + 1, card.y, card.width.saturating_sub(2), 1),
                &t("search.noSourceTitle"),
                theme::muted(),
            );
            return;
        }
        if self.set.source_selected >= sources.len() {
            self.set.source_selected = sources.len() - 1;
        }
        let range = widgets::list_window(
            self.set.source_selected,
            &mut self.set.source_offset,
            sources.len(),
            card.height as usize,
        );
        let remove_label = format!("✕ {}", t("settings.removeSource"));
        let rw = widgets::button_width(&remove_label);
        for (row, i) in range.enumerate() {
            let r = Rect::new(card.x, card.y + row as u16, card.width.saturating_sub(1), 1);
            let cursor = i == self.set.source_selected;
            if cursor {
                widgets::fill(
                    buf,
                    r,
                    if focused {
                        theme::selection()
                    } else {
                        theme::surface()
                    },
                );
            }
            let default = self.settings.pristine_default_sources.contains(&sources[i]);
            let mut spans = vec![Span::styled(
                if cursor { " ▸ " } else { "   " },
                theme::accent(),
            )];
            spans.push(Span::styled(
                widgets::truncate(&sources[i], r.width.saturating_sub(rw + 14)),
                theme::text(),
            ));
            if default {
                spans.push(Span::raw(" "));
                spans.push(widgets::badge(
                    &t("tui.settings.defaultSource"),
                    theme::get().purple,
                ));
            }
            widgets::line(buf, r, Line::from(spans));
            ctx.row(
                r,
                list_fid,
                Action::ListSelect(ListId::SettingsSources, i),
                Action::ListSelect(ListId::SettingsSources, i),
            );
            widgets::button(
                buf,
                ctx,
                r.right().saturating_sub(rw),
                r.y,
                rw,
                &ButtonSpec::new(
                    remove_label.clone(),
                    Fid::idx("settings.removeSource", i),
                    Action::SettingsRemoveSource(i),
                    Btn::Danger,
                ),
            );
        }
        widgets::scrollbar(
            buf,
            card,
            sources.len(),
            card.height as usize,
            self.set.source_offset,
        );
        ctx.focusable(list_fid, rest, Kind::List(ListId::SettingsSources), None);
        ctx.scroll_region(rest, ScrollTarget::List(ListId::SettingsSources));
    }
}
