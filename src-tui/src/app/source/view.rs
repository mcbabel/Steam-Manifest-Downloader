use super::*;

impl App {
    pub(in crate::app) fn render_source(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        let tabs_row = take_top(&mut rest, 1);
        let tabs = [
            (SourceTab::Upload, t("tabs.upload")),
            (SourceTab::Search, t("tabs.search")),
            (SourceTab::PatchOnly, t("tabs.patchOnly")),
        ];
        let mut x = tabs_row.x;
        for (tab, label) in tabs {
            let active = self.wiz.tab == tab;
            let fid = Fid::idx("source.tab", tab_index(tab));
            let w = widgets::width(&label) + 4;
            let rect = Rect::new(x, tabs_row.y, w.min(tabs_row.right().saturating_sub(x)), 1);
            let focused = ctx.is_focused(fid);
            let hovered = ctx.is_hovered(rect);
            let t_ = theme::get();
            let style = if active {
                if t_.truecolor {
                    ratatui::style::Style::default()
                        .bg(t_.surface_hi)
                        .fg(t_.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    theme::accent_bold().add_modifier(Modifier::UNDERLINED)
                }
            } else if focused || hovered {
                theme::text().add_modifier(Modifier::BOLD)
            } else {
                theme::dim()
            };
            let mark = if focused { "▸" } else { " " };
            buf.set_stringn(
                x,
                tabs_row.y,
                format!("{} {}  ", mark, label),
                rect.width as usize,
                style,
            );
            ctx.focusable(fid, rect, Kind::Button, Some(Action::SourceTab(tab)));
            x += w + 1;
        }
        let rule_row = take_top(&mut rest, 1);
        buf.set_string(
            rule_row.x,
            rule_row.y,
            "─".repeat(rule_row.width as usize),
            theme::border(false),
        );
        let _ = take_top(&mut rest, 1);

        match self.wiz.tab {
            SourceTab::Upload => self.render_upload_tab(buf, rest, ctx),
            SourceTab::Search => self.render_search_tab(buf, rest, ctx),
            SourceTab::PatchOnly => self.render_patch_tab(buf, rest, ctx),
        }
    }

    fn render_upload_tab(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        let lead = format!("{} {}", t("upload.dropText"), t("tui.upload.dropHint"));
        let h = widgets::wrap_height(&lead, rest.width);
        widgets::paragraph(buf, take_top(&mut rest, h), &lead, theme::text());
        let _ = take_top(&mut rest, 1);
        let browse = ButtonSpec::new(
            t("tui.browse.button"),
            Fid::new("upload.browse"),
            Action::Browse(BrowsePurpose::UploadFile),
            Btn::Secondary,
        );
        input_with_button(
            buf,
            ctx,
            take_top(&mut rest, 3),
            &mut self.wiz.upload_path,
            InputSpec {
                label: &t("tui.upload.pathLabel"),
                placeholder: &t("tui.upload.pathPlaceholder"),
                fid: Fid::new("upload.path"),
                id: InputId::UploadPath,
                error: self.wiz.upload_error.is_some(),
            },
            &browse,
        );
        let _ = take_top(&mut rest, 1);
        let load = ButtonSpec::new(
            t("tui.upload.load"),
            Fid::new("upload.load"),
            Action::LoadUpload,
            Btn::Primary,
        )
        .enabled(!self.wiz.upload_path.is_empty() && !self.wiz.upload_loading);
        widgets::buttons(buf, ctx, take_top(&mut rest, 1), &[load], false);
        let _ = take_top(&mut rest, 1);
        if self.wiz.upload_loading {
            widgets::status(
                buf,
                take_top(&mut rest, 1),
                Tone::Busy,
                &t("upload.parsing"),
                self.tick,
            );
        } else if let Some(e) = &self.wiz.upload_error {
            let h = widgets::status_height(e, rest.width);
            widgets::status(buf, take_top(&mut rest, h), Tone::Error, e, self.tick);
        } else if !self.wiz.upload_apps.is_empty() {
            widgets::heading(buf, take_top(&mut rest, 1), &t("upload.chooseGame"));
            let text = tf("upload.chooseGameText", &[("count", &self.wiz.upload_apps.len())]);
            let h = widgets::wrap_height(&text, rest.width);
            widgets::paragraph(buf, take_top(&mut rest, h), &text, theme::dim());
            for (i, a) in self.wiz.upload_apps.iter().take(12).enumerate() {
                let label = match &a.name {
                    Some(n) => format!("{} ({})", n, a.app_id),
                    None => a.app_id.to_string(),
                };
                widgets::buttons(
                    buf,
                    ctx,
                    take_top(&mut rest, 1),
                    &[ButtonSpec::new(label, Fid::idx("upload.app", i), Action::UploadPickApp(a.app_id), Btn::Secondary)],
                    false,
                );
            }
        }
        ctx.prefer(Fid::new("upload.path"));
    }

    fn render_search_tab(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        let has_source = !self.settings.depot_sources.is_empty()
            || !self.settings.hubcap_api_key.is_empty()
            || !self.settings.ryuu_api_key.is_empty();
        if !has_source {
            widgets::heading(buf, take_top(&mut rest, 1), &t("search.noSourceTitle"));
            let lead = t("search.noSourceLead");
            let h = widgets::wrap_height(&lead, rest.width);
            widgets::paragraph(buf, take_top(&mut rest, h), &lead, theme::dim());
            let _ = take_top(&mut rest, 1);
            let add = ButtonSpec::new(
                t("search.addSource"),
                Fid::new("search.addSource"),
                Action::AddSource,
                Btn::Primary,
            );
            input_with_button(
                buf,
                ctx,
                take_top(&mut rest, 3),
                &mut self.wiz.source_add,
                InputSpec {
                    label: &t("settings.depotSources"),
                    placeholder: &t("search.sourcePlaceholder"),
                    fid: Fid::new("search.sourceInput"),
                    id: InputId::SourceAdd,
                    error: self.wiz.source_error.is_some(),
                },
                &add,
            );
            if let Some(e) = &self.wiz.source_error {
                widgets::status(buf, take_top(&mut rest, 1), Tone::Error, e, 0);
            }
            ctx.prefer(Fid::new("search.sourceInput"));
            return;
        }

        let submit = ButtonSpec::new(
            t("search.submit"),
            Fid::new("search.submit"),
            Action::SearchSubmit,
            Btn::Primary,
        )
        .enabled(!self.wiz.search_loading);
        let input_area = take_top(&mut rest, 3);
        input_with_button(
            buf,
            ctx,
            input_area,
            &mut self.wiz.search_input,
            InputSpec {
                label: &t("tabs.search"),
                placeholder: &t("search.inputPlaceholder"),
                fid: Fid::new("search.input"),
                id: InputId::Search,
                error: false,
            },
            &submit,
        );
        ctx.prefer(Fid::new("search.input"));

        if let Some(name) = &self.wiz.game_name {
            let _ = take_top(&mut rest, 1);
            let id = self.wiz.search_app_id.clone().unwrap_or_default();
            widgets::line(
                buf,
                take_top(&mut rest, 1),
                Line::from(vec![
                    Span::styled(name.clone(), theme::text().add_modifier(Modifier::BOLD)),
                    Span::styled(format!("  ·  App {}", id), theme::muted()),
                ]),
            );
            if let Some(d) = &self.wiz.short_description {
                let lines = widgets::wrap(d, rest.width);
                for l in lines.iter().take(2) {
                    widgets::text(buf, take_top(&mut rest, 1), l, theme::dim());
                }
            }
        }
        let _ = take_top(&mut rest, 1);

        if self.wiz.search_loading {
            widgets::status(
                buf,
                take_top(&mut rest, 1),
                Tone::Busy,
                &t("search.loading"),
                self.tick,
            );
        } else if self.wiz.manifests_loading {
            widgets::status(
                buf,
                take_top(&mut rest, 1),
                Tone::Busy,
                &t("search.manifestLoading"),
                self.tick,
            );
        }
        if let Some(e) = &self.wiz.search_error {
            let h = widgets::status_height(e, rest.width).min(3);
            widgets::status(buf, take_top(&mut rest, h), Tone::Error, e, 0);
        }
        if let Some(issue) = self.wiz.search_issue {
            let app_id = self.wiz.search_app_id.clone().unwrap_or_default();
            let title = tf(issue.title, &[("appId", &app_id)]);
            let h = widgets::status_height(&title, rest.width).min(2);
            widgets::status(buf, take_top(&mut rest, h), Tone::Warning, &title, 0);
            let text = t(issue.detail);
            let h = widgets::wrap_height(&text, rest.width.saturating_sub(2)).min(4);
            let r = take_top(&mut rest, h);
            widgets::paragraph(buf, Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), r.height), &text, theme::dim());
            let _ = take_top(&mut rest, 1);
            let buttons: Vec<_> = issue.actions().iter().enumerate().map(|(i, &(action, label))| {
                ButtonSpec::new(t(label), Fid::idx("search.hint", i), Action::SearchHint(action),
                    if i == 0 { Btn::Primary } else { Btn::Secondary })
            }).collect();
            let rows = widgets::button_rows(&buttons, rest.width.saturating_sub(2));
            let row = take_top(&mut rest, rows);
            widgets::buttons_wrapped(buf, ctx, Rect::new(row.x + 2, row.y, row.width.saturating_sub(2), row.height), &buttons);
            let _ = take_top(&mut rest, 1);
        }
        for p in self.wiz.playtests.iter().take(3) {
            let text = tf("search.playtestFound", &[("name", &p.name), ("appId", &p.app_id)]);
            let h = widgets::wrap_height(&text, rest.width).min(3);
            widgets::paragraph(buf, take_top(&mut rest, h), &text, theme::dim());
            let row = take_top(&mut rest, 1);
            widgets::buttons(
                buf,
                ctx,
                row,
                &[ButtonSpec::new(
                    t("search.openPlaytest"),
                    Fid::idx("search.playtest", p.app_id as usize),
                    Action::OpenPlaytest(p.app_id),
                    Btn::Secondary,
                )],
                false,
            );
            let _ = take_top(&mut rest, 1);
        }
        if self.acct.info.is_some() && self.wiz.search_app_id.is_some() && !self.wiz.search_loading {
            let text = t("account.searchHint");
            let row = take_top(&mut rest, 1);
            widgets::text(buf, row, &format!("{} ", text), theme::dim());
            let x = row.x + widgets::width(&text) + 1;
            widgets::button(
                buf,
                ctx,
                x,
                row.y,
                row.right().saturating_sub(x),
                &ButtonSpec::new(
                    t("account.loadFromAccount"),
                    Fid::new("search.fromAccount"),
                    Action::LoadFromAccount,
                    Btn::Secondary,
                )
                .enabled(!self.acct.loading_depots),
            );
            let _ = take_top(&mut rest, 1);
        }

        if !self.wiz.repos.is_empty() {
            let footer = crate::ui::take_bottom(&mut rest, 1);
            let _ = crate::ui::take_bottom(&mut rest, 1);
            widgets::heading(
                buf,
                take_top(&mut rest, 1),
                &tf("tui.search.results", &[("count", &self.wiz.repos.len())]),
            );
            self.render_repo_list(buf, rest, ctx);
            let next = ButtonSpec::new(
                t("search.next"),
                Fid::new("search.next"),
                Action::SearchNext,
                Btn::Primary,
            )
            .enabled(self.wiz.repo_chosen.is_some() && !self.wiz.manifests_loading);
            widgets::buttons(buf, ctx, footer, &[next], true);
        } else {
            let n = self.settings.depot_sources.len();
            let note = tf("tui.search.sourcesNote", &[("count", &n)]);
            hint(buf, take_top(&mut rest, 2), &note);
        }

        if self.wiz.ac.target == Some(AcTarget::Search) {
            render_autocomplete(
                buf,
                ctx,
                input_area,
                &self.wiz.ac,
                AcTarget::Search,
                self.tick,
            );
        }
    }

    fn render_repo_list(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let fid = Fid::new("source.repos");
        let len = self.wiz.repos.len();
        let range = widgets::list_window(
            self.wiz.repo_selected,
            &mut self.wiz.repo_offset,
            len,
            area.height as usize,
        );
        let focused = ctx.is_focused(fid);
        for (row, i) in range.enumerate() {
            let repo = &self.wiz.repos[i];
            let r = Rect::new(area.x, area.y + row as u16, area.width.saturating_sub(1), 1);
            let cursor = i == self.wiz.repo_selected;
            if cursor && focused {
                widgets::fill(buf, r, theme::selection());
            } else if ctx.is_hovered(r) {
                widgets::fill(buf, r, theme::surface());
            }
            let chosen = self.wiz.repo_chosen == Some(i);
            let (name, badge) = match repo.source_type.as_str() {
                "hubcap" => (t("search.repoNameHubcap"), t("search.repoBadgeHubcap")),
                "remote" => (t("search.repoNameRemote"), t("search.repoBadgeRemote")),
                other => (
                    repo.repo.clone(),
                    repo.source.clone().unwrap_or_else(|| other.to_string()),
                ),
            };
            let mut spans = vec![
                Span::styled(
                    if chosen { " (●) " } else { " ( ) " },
                    if chosen {
                        theme::accent_bold()
                    } else {
                        theme::dim()
                    },
                ),
                Span::styled(
                    name,
                    if chosen {
                        theme::text().add_modifier(Modifier::BOLD)
                    } else {
                        theme::text()
                    },
                ),
                Span::raw("  "),
                widgets::badge(&badge, theme::get().purple),
            ];
            if let Some(d) = &repo.date {
                spans.push(Span::styled(
                    format!(
                        "  {}: {}",
                        t("search.repoUpdated"),
                        d.replace('T', " ").trim_end_matches('Z')
                    ),
                    theme::muted(),
                ));
            }
            widgets::line(buf, r, Line::from(spans));
            ctx.row(
                r,
                fid,
                Action::SelectRepo(i),
                Action::ListActivate(ListId::Repos, i),
            );
        }
        widgets::scrollbar(buf, area, len, area.height as usize, self.wiz.repo_offset);
        ctx.focusable(fid, area, Kind::List(ListId::Repos), None);
        ctx.scroll_region(area, ScrollTarget::List(ListId::Repos));
    }

    fn render_patch_tab(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let mut rest = area;
        let lead = t("patchOnly.lead");
        let h = widgets::wrap_height(&lead, rest.width).min(4);
        widgets::paragraph(buf, take_top(&mut rest, h), &lead, theme::dim());
        let _ = take_top(&mut rest, 1);
        let browse = ButtonSpec::new(
            t("tui.browse.button"),
            Fid::new("patch.browse"),
            Action::Browse(BrowsePurpose::PatchDir),
            Btn::Secondary,
        );
        input_with_button(
            buf,
            ctx,
            take_top(&mut rest, 3),
            &mut self.wiz.patch_dir,
            InputSpec {
                label: &t("patchOnly.folderLabel"),
                placeholder: &t("patchOnly.folderPlaceholder"),
                fid: Fid::new("patch.dir"),
                id: InputId::PatchDir,
                error: false,
            },
            &browse,
        );
        let h1 = widgets::wrap_height(&t("patchOnly.folderHint"), rest.width).min(2);
        hint(buf, take_top(&mut rest, h1), &t("patchOnly.folderHint"));
        let _ = take_top(&mut rest, 1);
        let id_area = take_top(&mut rest, 3);
        widgets::input(
            buf,
            ctx,
            id_area,
            &mut self.wiz.patch_app_id,
            InputSpec {
                label: &t("patchOnly.appIdLabel"),
                placeholder: &t("patchOnly.appIdPlaceholder"),
                fid: Fid::new("patch.appid"),
                id: InputId::PatchAppId,
                error: false,
            },
        );
        let h2 = widgets::wrap_height(&t("patchOnly.appIdHint"), rest.width).min(2);
        hint(buf, take_top(&mut rest, h2), &t("patchOnly.appIdHint"));
        let _ = take_top(&mut rest, 1);
        let start = ButtonSpec::new(
            t("patchOnly.submit"),
            Fid::new("patch.start"),
            Action::PatchStart,
            Btn::Primary,
        )
        .enabled(!self.wiz.patch_loading);
        widgets::buttons(buf, ctx, take_top(&mut rest, 1), &[start], false);
        let _ = take_top(&mut rest, 1);
        if self.wiz.patch_loading {
            widgets::status(
                buf,
                take_top(&mut rest, 1),
                Tone::Busy,
                &t("patchOnly.scanning"),
                self.tick,
            );
        } else if let Some(e) = &self.wiz.patch_error {
            let h = widgets::status_height(e, rest.width).min(3);
            widgets::status(buf, take_top(&mut rest, h), Tone::Error, e, 0);
        }
        ctx.prefer(Fid::new("patch.dir"));
        if self.wiz.ac.target == Some(AcTarget::PatchOnly) {
            render_autocomplete(
                buf,
                ctx,
                id_area,
                &self.wiz.ac,
                AcTarget::PatchOnly,
                self.tick,
            );
        }
    }
}
