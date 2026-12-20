use super::*;

impl App {
    pub(in crate::app) fn render_select(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let Some(parsed) = &self.wiz.parsed else {
            return;
        };
        let app_id = parsed.main_app_id.clone();
        let depot_count = parsed.depots.len();
        let mut rest = area;

        let name = self
            .wiz
            .game_name
            .clone()
            .unwrap_or_else(|| format!("App {}", app_id));
        let mut spans = vec![
            Span::styled(name, theme::text().add_modifier(Modifier::BOLD)),
            Span::styled(
                format!("  ·  {} {}", t("select.appIdLabel"), app_id),
                theme::accent(),
            ),
            Span::styled(
                format!(
                    "  ·  {}",
                    tf("tui.select.depotsFound", &[("count", &depot_count)])
                ),
                theme::muted(),
            ),
        ];
        if self.wiz.game_info_loading {
            spans.push(Span::styled(
                format!("  {}", widgets::spinner(self.tick)),
                theme::accent(),
            ));
        }
        widgets::line(buf, take_top(&mut rest, 1), Line::from(spans));
        if let Some(d) = &self.wiz.short_description {
            widgets::text(buf, take_top(&mut rest, 1), d, theme::dim());
        }
        if self.wiz.game_denuvo {
            let msg = format!("{}: {}", t("select.denuvoTitle"), t("select.denuvoText"));
            let h = widgets::wrap_height(&msg, rest.width).min(4);
            let r = take_top(&mut rest, h);
            widgets::paragraph(buf, r, &msg, theme::warning());
        }
        if self.wiz.depot_choice.as_ref().is_some_and(|c| c.known) {
            let row = take_top(&mut rest, 1);
            self.render_auto_note(buf, row, ctx);
        }
        let _ = take_top(&mut rest, 1);
        let Some(parsed) = &self.wiz.parsed else {
            return;
        };

        let footer = take_bottom(&mut rest, 1);
        let warning = take_bottom(&mut rest, 1);
        let missing = self.selected_missing_keys().len();
        if missing > 0 {
            let text = tf("select.selectedMissingKeys", &[("missing", &missing), ("selected", &self.wiz.selected.len())]);
            widgets::text(buf, warning, &text, theme::warning());
        }
        let total: u64 = parsed
            .depots
            .iter()
            .filter(|d| self.wiz.selected.contains(&d.depot_id))
            .filter_map(|d| d.size_bytes)
            .sum();
        let n = self.wiz.selected.len();
        let mut label = if n > 0 {
            format!("{} ({})", t("tui.select.download"), n)
        } else {
            t("tui.select.download")
        };
        if total > 0 {
            label.push_str(&format!(" — ~{}", widgets::fmt_bytes(total)));
        }
        let back = ButtonSpec::new(
            format!("← {}", t("common.back")),
            Fid::new("select.back"),
            Action::BackToSource,
            Btn::Secondary,
        );
        let go = ButtonSpec::new(
            label,
            Fid::new("select.download"),
            Action::StartDownload,
            Btn::Primary,
        )
        .enabled(n > 0);
        widgets::buttons(buf, ctx, footer, &[back], false);
        let gw = widgets::button_width(&go.label);
        widgets::button(
            buf,
            ctx,
            footer.right().saturating_sub(gw),
            footer.y,
            gw,
            &go,
        );
        let queue = ButtonSpec::new(
            format!("+ {}", t("queue.add")),
            Fid::new("select.queue"),
            Action::QueueAdd,
            Btn::Secondary,
        )
        .enabled(n > 0);
        let qw = widgets::button_width(&queue.label);
        widgets::button(
            buf,
            ctx,
            footer.right().saturating_sub(gw + qw + 2),
            footer.y,
            qw,
            &queue,
        );

        if rest.width >= 100 {
            let (left, right) = split_h(rest, rest.width * 48 / 100, 2);
            self.render_depot_list(buf, left, ctx);
            self.render_select_panel(buf, right, ctx);
        } else {
            let list_h = (rest.height / 2).max(8).min(rest.height);
            let left = take_top(&mut rest, list_h);
            let _ = take_top(&mut rest, 1);
            self.render_depot_list(buf, left, ctx);
            self.render_select_panel(buf, rest, ctx);
        }
    }

    fn render_depot_list(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        widgets::input(
            buf,
            ctx,
            take_top(&mut rest, 3),
            &mut self.wiz.depot_filter,
            InputSpec {
                label: &t("tui.select.filter"),
                placeholder: &t("select.depotSearchPlaceholder"),
                fid: Fid::new("select.filter"),
                id: InputId::DepotFilter,
                error: false,
            },
        );
        let row = take_top(&mut rest, 1);
        let mut x = row.x;
        if self.settings.auto_select_depots {
            x += widgets::button(
                buf,
                ctx,
                x,
                row.y,
                row.width,
                &ButtonSpec::new(
                    t("select.autoSelect"),
                    Fid::new("select.auto"),
                    Action::AutoSelectDepots,
                    Btn::Secondary,
                )
                .enabled(!self.wiz.depot_pics.is_empty()),
            ) + 1;
        }
        if self.settings.auto_select_depots && self.has_dlc_depots() {
            let on = self.wiz.depot_include_dlc.unwrap_or(self.settings.include_dlc);
            x += widgets::button(
                buf,
                ctx,
                x,
                row.y,
                row.right().saturating_sub(x),
                &ButtonSpec::new(
                    t(if on { "select.autoSelectNoDlc" } else { "select.autoSelectDlc" }),
                    Fid::new("select.dlc"),
                    Action::ToggleDlcSelection,
                    Btn::Secondary,
                ),
            ) + 1;
        }
        x += widgets::button(
            buf,
            ctx,
            x,
            row.y,
            row.right().saturating_sub(x),
            &ButtonSpec::new(
                t("select.latestAll"),
                Fid::new("select.latest"),
                Action::FetchLatestManifests,
                Btn::Secondary,
            )
            .enabled(!self.wiz.latest_busy),
        ) + 1;
        x += widgets::button(
            buf,
            ctx,
            x,
            row.y,
            row.right().saturating_sub(x),
            &ButtonSpec::new(
                t("select.selectAll"),
                Fid::new("select.all"),
                Action::SelectAll,
                Btn::Secondary,
            ),
        ) + 1;
        x += widgets::button(
            buf,
            ctx,
            x,
            row.y,
            row.right().saturating_sub(x),
            &ButtonSpec::new(
                t("select.deselectAll"),
                Fid::new("select.none"),
                Action::DeselectAll,
                Btn::Secondary,
            ),
        ) + 2;
        widgets::checkbox(
            buf,
            ctx,
            Rect::new(x, row.y, row.right().saturating_sub(x), 1),
            self.wiz.show_selected_only,
            &t("select.showSelectedOnly"),
            Fid::new("select.onlySelected"),
            Action::ToggleShowSelected,
            true,
        );
        if let Some(note) = self.wiz.latest_note.clone() {
            let r = take_top(&mut rest, 1);
            widgets::text(buf, r, &widgets::truncate(&note, r.width), theme::dim());
        }
        let _ = take_top(&mut rest, 1);

        let list_fid = Fid::new("select.depots");
        let vis = self.wiz.visible_depots();
        if self.wiz.depot_cursor >= vis.len() {
            self.wiz.depot_cursor = vis.len().saturating_sub(1);
        }
        let focused = ctx.is_focused(list_fid);
        let card = widgets::card(buf, rest, None, focused);
        let range = widgets::list_window(
            self.wiz.depot_cursor,
            &mut self.wiz.depot_offset,
            vis.len(),
            card.height as usize,
        );
        let Some(parsed) = &self.wiz.parsed else {
            return;
        };
        let skip_reasons: Vec<(String, depot_select::SkipReason)> = self
            .wiz
            .depot_choice
            .as_ref()
            .map(|c| c.skipped.iter().map(|x| (x.depot_id.clone(), x.reason)).collect())
            .unwrap_or_default();
        for (row, pos) in range.enumerate() {
            let d = &parsed.depots[vis[pos]];
            let r = Rect::new(card.x, card.y + row as u16, card.width.saturating_sub(1), 1);
            let cursor = pos == self.wiz.depot_cursor;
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
            } else if ctx.is_hovered(r) {
                widgets::fill(buf, r, theme::surface());
            }
            let checked = self.wiz.selected.contains(&d.depot_id);
            let pics = self.wiz.depot_pics.get(&d.depot_id);
            let meta = self.wiz.depot_meta.get(&d.depot_id);
            let mut spans = vec![
                Span::styled(
                    if checked { " [✓] " } else { " [ ] " },
                    if checked {
                        theme::success()
                    } else {
                        theme::dim()
                    },
                ),
                Span::styled(
                    d.depot_id.clone(),
                    if checked {
                        theme::text().add_modifier(Modifier::BOLD)
                    } else {
                        theme::text()
                    },
                ),
            ];
            if let Some(name) = pics
                .and_then(|p| p.name.clone())
                .filter(|n| !n.trim().is_empty())
            {
                spans.push(Span::styled(format!(" — {}", name.trim()), theme::dim()));
            }
            if let Some(p) = pics {
                if let Some((label, color)) = role_badge(p.role, p.language.as_deref()) {
                    spans.push(Span::raw(" "));
                    spans.push(widgets::badge(&label, color));
                }
            }
            for (tag, color) in os_tags(
                meta.and_then(|m| m.oslist.clone())
                    .or_else(|| pics.and_then(|p| p.oslist.clone())),
                meta.and_then(|m| m.osarch.clone()),
            ) {
                spans.push(Span::raw(" "));
                spans.push(widgets::badge(&tag, color));
            }
            if let Some(reason) = skip_reasons.iter().find(|(id, _)| *id == d.depot_id).map(|(_, r)| *r) {
                spans.push(Span::raw(" "));
                spans.push(widgets::badge(
                    &t(&format!("select.skipReason.{}", reason.key())),
                    theme::get().text_muted,
                ));
            }
            widgets::line(buf, r, Line::from(spans));
            if let Some(sz) = d.size_bytes {
                let s = widgets::fmt_bytes(sz);
                let sw = widgets::width(&s) + 1;
                let sr = Rect::new(r.right().saturating_sub(sw), r.y, sw, 1);
                widgets::fill(
                    buf,
                    sr,
                    if cursor && focused {
                        theme::selection()
                    } else {
                        theme::base()
                    },
                );
                widgets::text(buf, sr, &s, theme::muted());
            }
            bind_depot_row(ctx, r, list_fid, pos);
        }
        if vis.is_empty() {
            widgets::text(
                buf,
                Rect::new(card.x + 1, card.y, card.width.saturating_sub(2), 1),
                &t("tui.select.noMatch"),
                theme::muted(),
            );
        }
        widgets::scrollbar(
            buf,
            card,
            vis.len(),
            card.height as usize,
            self.wiz.depot_offset,
        );
        ctx.focusable(list_fid, rest, Kind::List(ListId::Depots), None);
        ctx.scroll_region(rest, ScrollTarget::List(ListId::Depots));
        ctx.prefer(list_fid);
    }

    fn render_select_panel(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut sv = ScrollView::begin(ctx, area, 80, self.wiz.select_scroll);
        let w = sv.width();
        let vis = self.wiz.visible_depots();
        let cur = vis.get(self.wiz.depot_cursor).copied();
        let tick = self.tick;

        let update_dir = self
            .wiz
            .parsed
            .as_ref()
            .and_then(|p| self.wiz.active_update_dir(&p.main_app_id));
        if let Some(dir) = update_dir {
            let repair = self
                .wiz
                .parsed
                .as_ref()
                .is_some_and(|p| self.wiz.active_repair(&p.main_app_id).is_some());
            let key = if repair {
                "select.repairNotice"
            } else {
                "tui.select.updateNotice"
            };
            let msg = tf(key, &[("path", &dir)]);
            let h = widgets::status_height(&msg, w);
            let r_ = sv.next(h);
            widgets::status(&mut sv.buf, r_, Tone::Info, &msg, tick);
            sv.gap(1);
        }
        self.render_steam_keys_offer(&mut sv, w, ctx);

        let has_key = cur.and_then(|i| self.wiz.parsed.as_ref()?.depots.get(i))
            .is_some_and(|depot| self.has_depot_key(depot));
        if let Some((i, d)) = cur.and_then(|i| Some((i, self.wiz.parsed.as_mut()?.depots.get_mut(i)?))) {
            let pics = self.wiz.depot_pics.get(&d.depot_id);
            let meta = self.wiz.depot_meta.get(&d.depot_id);
            let mut title = format!("Depot {}", d.depot_id);
            if let Some(n) = pics
                .and_then(|p| p.name.clone())
                .filter(|n| !n.trim().is_empty())
            {
                title.push_str(&format!(" — {}", n.trim()));
            }
            let r_ = sv.next(1);
            widgets::heading(&mut sv.buf, r_, &title);
            let mut info = vec![Span::styled(
                format!("{} {}", t("tui.select.manifest"), d.manifest_id),
                theme::dim(),
            )];
            if let Some(sz) = d.size_bytes.or_else(|| meta.and_then(|m| m.size_bytes)) {
                info.push(Span::styled(
                    format!("   {} {}", t("tui.select.size"), widgets::fmt_bytes(sz)),
                    theme::dim(),
                ));
            }
            if !has_key
                && !self.acct.uses_account()
                && !pics.is_some_and(|p| p.role == DepotRole::Redistributable)
            {
                info.push(Span::styled(
                    format!("   {}", t("tui.select.noKey")),
                    theme::warning(),
                ));
            }
            let r_ = sv.next(1);
            widgets::line(&mut sv.buf, r_, Line::from(info));
            let empty = pics.is_some_and(|p| {
                p.manifest_size == Some(0) && p.manifest_gid.as_deref() == Some(d.manifest_id.as_str())
            });
            if empty && d.custom_manifest.is_empty() {
                let msg = t("select.emptyManifest");
                let h = widgets::status_height(&msg, w);
                let r_ = sv.next(h);
                widgets::status(&mut sv.buf, r_, Tone::Warning, &msg, tick);
            }
            let mut tags: Vec<Span> = Vec::new();
            if let Some(p) = pics {
                if let Some((label, color)) = role_badge(p.role, p.language.as_deref()) {
                    tags.push(widgets::badge(&label, color));
                    tags.push(Span::raw(" "));
                }
            }
            for (tag, color) in os_tags(
                meta.and_then(|m| m.oslist.clone())
                    .or_else(|| pics.and_then(|p| p.oslist.clone())),
                meta.and_then(|m| m.osarch.clone()),
            ) {
                tags.push(widgets::badge(&tag, color));
                tags.push(Span::raw(" "));
            }
            if let Some(lang) = meta
                .and_then(|m| m.language.clone())
                .filter(|l| !l.is_empty())
            {
                tags.push(widgets::badge(&capitalize(&lang), theme::get().warning));
            }
            if !tags.is_empty() {
                let r_ = sv.next(1);
                widgets::line(&mut sv.buf, r_, Line::from(tags));
            }
            sv.gap(1);

            let fetch = ButtonSpec::new(
                t("tui.select.fetchLatest"),
                Fid::idx("select.fetch", i),
                Action::FetchLatest(i),
                Btn::Secondary,
            )
            .enabled(!d.fetching);
            let row = sv.next(3);
            crate::app::source::input_with_button(
                &mut sv.buf,
                ctx,
                row,
                &mut d.custom_manifest,
                InputSpec {
                    label: &t("tui.select.customManifest"),
                    placeholder: &t("tui.select.customManifestPlaceholder"),
                    fid: Fid::idx("select.custom", i),
                    id: InputId::DepotManifest(i),
                    error: false,
                },
                &fetch,
            );
            let row = sv.next(1);
            let mut x = row.x;
            x += widgets::button(
                &mut sv.buf,
                ctx,
                x,
                row.y,
                w,
                &ButtonSpec::new(
                    t("tui.select.pickManifest"),
                    Fid::idx("select.pick", i),
                    Action::Browse(BrowsePurpose::DepotManifest(i)),
                    Btn::Secondary,
                ),
            ) + 2;
            if d.uploaded_manifest.is_some() {
                widgets::button(
                    &mut sv.buf,
                    ctx,
                    x,
                    row.y,
                    w.saturating_sub(x - row.x),
                    &ButtonSpec::new(
                        t("tui.select.clearManifest"),
                        Fid::idx("select.clear", i),
                        Action::ClearDepotManifest(i),
                        Btn::Danger,
                    ),
                );
            }
            if let Some((tone, msg)) = &d.status {
                let h = widgets::status_height(msg, w);
                let r_ = sv.next(h);
                widgets::status(&mut sv.buf, r_, *tone, msg, tick);
            }
            sv.gap(1);
        }

        let r_ = sv.next(1);
        widgets::heading(&mut sv.buf, r_, &t("tui.select.options"));
        sv.gap(1);
        self.render_branch_options(&mut sv, ctx, w);
        let browse = ButtonSpec::new(
            t("tui.browse.button"),
            Fid::new("select.browseDir"),
            Action::Browse(BrowsePurpose::DownloadDir),
            Btn::Secondary,
        );
        let row = sv.next(3);
        crate::app::source::input_with_button(
            &mut sv.buf,
            ctx,
            row,
            &mut self.wiz.download_dir,
            InputSpec {
                label: &t("select.downloadLocation"),
                placeholder: &t("select.downloadLocationPlaceholder"),
                fid: Fid::new("select.dir"),
                id: InputId::DownloadDir,
                error: false,
            },
            &browse,
        );
        let h = widgets::wrap_height(&t("select.downloadLocationHint"), w);
        let r_ = sv.next(h);
        hint(&mut sv.buf, r_, &t("select.downloadLocationHint"));
        sv.gap(1);

        let mask_label = if self.wiz.mh_key.masked {
            t("tui.show")
        } else {
            t("tui.hide")
        };
        let mask = ButtonSpec::new(
            mask_label,
            Fid::new("select.mhMask"),
            Action::ToggleMask(InputId::MhKey),
            Btn::Secondary,
        );
        let row = sv.next(3);
        crate::app::source::input_with_button(
            &mut sv.buf,
            ctx,
            row,
            &mut self.wiz.mh_key,
            InputSpec {
                label: &t("select.manifestHubLabel"),
                placeholder: &t("select.manifestHubPlaceholder"),
                fid: Fid::new("select.mh"),
                id: InputId::MhKey,
                error: self.wiz.mh_hint.is_some(),
            },
            &mask,
        );
        if let Some(h_) = &self.wiz.mh_hint {
            let h = widgets::status_height(h_, w);
            let r_ = sv.next(h);
            widgets::status(&mut sv.buf, r_, Tone::Warning, h_, tick);
        }
        let mh_hint = t("select.manifestHubHint");
        let h = widgets::wrap_height(&mh_hint, w);
        let r_ = sv.next(h);
        hint(&mut sv.buf, r_, &mh_hint);
        sv.gap(1);

        let engine = if self.settings.use_native_downloader {
            t("tui.select.engineNative")
        } else {
            t("tui.select.engineDdm")
        };
        let h = widgets::wrap_height(&engine, w);
        let r_ = sv.next(h);
        widgets::paragraph(&mut sv.buf, r_, &engine, theme::muted());
        if !self.settings.use_native_downloader {
            static DOTNET: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            let installed = *DOTNET.get_or_init(|| smd_core::ops::system::check_dotnet().installed);
            if !installed {
                let msg = t("dotnetWarning.text");
                let h = widgets::status_height(&msg, w);
                let r_ = sv.next(h);
                widgets::status(&mut sv.buf, r_, Tone::Warning, &msg, tick);
            }
        }

        let mut scroll = self.wiz.select_scroll;
        sv.finish(buf, ctx, &mut scroll, ScrollTarget::Page);
        self.wiz.select_scroll = scroll;
    }
}
