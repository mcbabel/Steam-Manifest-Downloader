use super::*;

impl App {
    pub(in crate::app) fn render_progress(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let shutdown_after = self.shutdown_after;
        let tick = self.tick;
        let Some(p) = self.wiz.progress.as_mut() else {
            return;
        };
        let mut rest = area;

        let (icon, style) = match p.finished.as_ref().map(|f| f.tone) {
            Some(Tone::Success) => ("✓".to_string(), theme::success()),
            Some(Tone::Warning) => ("!".to_string(), theme::warning()),
            Some(_) => ("✗".to_string(), theme::error()),
            None if p.paused => ("‖".to_string(), theme::warning()),
            None => (widgets::spinner(tick).to_string(), theme::accent()),
        };
        let status = if p.paused {
            format!("{} — {}", p.status, t("progress.pausedLine"))
        } else {
            p.status.clone()
        };
        widgets::line(
            buf,
            take_top(&mut rest, 1),
            Line::from(vec![
                Span::styled(format!("{} ", icon), style.add_modifier(Modifier::BOLD)),
                Span::styled(status, theme::text().add_modifier(Modifier::BOLD)),
                Span::styled(
                    format!("   {}", format_elapsed(p.started.elapsed().as_secs())),
                    theme::muted(),
                ),
            ]),
        );
        let _ = take_top(&mut rest, 1);

        let label_w = 10u16;
        let pct_w = 6u16;
        let bar_row = |buf: &mut Buffer, row: Rect, label: &str, ratio: f64, right: &str| {
            widgets::text(
                buf,
                Rect::new(row.x, row.y, label_w, 1),
                label,
                theme::dim(),
            );
            let right_w = (widgets::width(right) + 1).max(pct_w).min(row.width / 2);
            let bar = Rect::new(
                row.x + label_w,
                row.y,
                row.width.saturating_sub(label_w + right_w + 1),
                1,
            );
            widgets::gauge(buf, bar, ratio);
            widgets::text(
                buf,
                Rect::new(bar.right() + 1, row.y, right_w, 1),
                right,
                theme::text(),
            );
        };
        let overall = p.overall;
        bar_row(
            buf,
            take_top(&mut rest, 1),
            &t("tui.progress.overall"),
            overall,
            &format!("{:.0}%", overall * 100.0),
        );
        let depot_label = p
            .current_depot
            .clone()
            .map(|d| format!("{} {}", t("tui.progress.depot"), d))
            .unwrap_or_else(|| t("tui.progress.depot"));
        bar_row(
            buf,
            take_top(&mut rest, 1),
            &widgets::truncate(&depot_label, label_w - 1),
            p.depot_ratio,
            &p.depot_text,
        );

        let row = take_top(&mut rest, 2);
        let mut info: Vec<Span> = Vec::new();
        if let Some(sp) = &p.speed {
            info.push(Span::styled(sp.clone(), theme::accent_bold()));
        }
        if let Some(eta) = &p.eta {
            info.push(Span::styled(format!("   {}", eta), theme::dim()));
        }
        widgets::line(
            buf,
            Rect::new(row.x + label_w, row.y, row.width.saturating_sub(label_w), 1),
            Line::from(info),
        );
        if let Some((free, drive)) = &p.disk {
            let (txt, st) = if *free < 2.0 {
                (
                    tf(
                        "tui.progress.diskCritical",
                        &[("free", free), ("drive", drive)],
                    ),
                    theme::error(),
                )
            } else if *free < 10.0 {
                (
                    tf("tui.progress.diskLow", &[("free", free), ("drive", drive)]),
                    theme::warning(),
                )
            } else {
                (
                    tf("tui.progress.disk", &[("free", free), ("drive", drive)]),
                    theme::muted(),
                )
            };
            widgets::text(
                buf,
                Rect::new(
                    row.x + label_w,
                    row.y + 1,
                    row.width.saturating_sub(label_w),
                    1,
                ),
                &txt,
                st,
            );
        }
        if row.width > 90 && !p.speed_history.is_empty() {
            let w = (row.width / 4).min(40);
            let spark_rect = Rect::new(row.right().saturating_sub(w), row.y, w, 2);
            let data: Vec<u64> = p
                .speed_history
                .iter()
                .rev()
                .take(w as usize)
                .rev()
                .copied()
                .collect();
            Sparkline::default()
                .data(data)
                .style(Style::default().fg(theme::get().purple))
                .render(spark_rect, buf);
        }
        let _ = take_top(&mut rest, 1);

        let footer = take_bottom(&mut rest, 1);
        let _ = take_bottom(&mut rest, 1);
        if let Some((id, actions)) = p.finished.as_ref().and_then(|f| f.advice.clone()) {
            let specs: Vec<ButtonSpec> = actions
                .iter()
                .enumerate()
                .map(|(i, action)| {
                    ButtonSpec::new(
                        t(&format!("advice.actions.{}", action)),
                        Fid::idx("progress.advice", i),
                        Action::Advice(id, action),
                        if i == 0 { Btn::Primary } else { Btn::Secondary },
                    )
                })
                .collect();
            if !specs.is_empty() {
                let r = take_bottom(&mut rest, 1);
                widgets::buttons(buf, ctx, Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), 1), &specs, false);
            }
            let text = t(&format!("advice.{}.text", id));
            let h = widgets::wrap_height(&text, rest.width.saturating_sub(2)).min(4);
            let r = take_bottom(&mut rest, h);
            widgets::paragraph(buf, Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), r.height), &text, theme::dim());
            let r = take_bottom(&mut rest, 1);
            widgets::text(buf, Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), 1), &t(&format!("advice.{}.title", id)), theme::text().add_modifier(Modifier::BOLD));
            let _ = take_bottom(&mut rest, 1);
        }
        if p.finished.as_ref().is_some_and(|f| f.feedback) {
            let line = tf("feedback.tui", &[("url", &REPO_URL)]);
            let h = widgets::wrap_height(&line, rest.width.saturating_sub(2)).min(2);
            let r = take_bottom(&mut rest, h);
            widgets::paragraph(buf, Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), r.height), &line, theme::accent());
        }
        if let Some(f) = &p.finished {
            let h = widgets::status_height(&f.message, rest.width).min(4);
            let r = take_bottom(&mut rest, h);
            widgets::status(buf, r, f.tone, &f.message, tick);
            let _ = take_bottom(&mut rest, 1);
        } else if p.engine_native {
            let note = t("tui.progress.nativeNote");
            let r = take_bottom(&mut rest, 1);
            widgets::text(buf, r, &note, theme::muted());
        }

        let (left, right) = if rest.width >= 80 {
            split_h(rest, 34, 1)
        } else {
            (Rect::new(rest.x, rest.y, 0, 0), rest)
        };
        if left.width > 0 {
            let inner = widgets::card(
                buf,
                left,
                Some(&t("tui.progress.depots")),
                ctx.is_focused(Fid::new("progress.depots")),
            );
            let range = widgets::list_window(
                p.selected_depot,
                &mut p.depot_offset,
                p.depots.len(),
                inner.height as usize,
            );
            for (row, i) in range.enumerate() {
                let d = &p.depots[i];
                let (icon, st) = match d.state {
                    DepotState::Pending => ("●", theme::muted()),
                    DepotState::Active => (widgets::spinner(tick), theme::accent()),
                    DepotState::Done => ("✓", theme::success()),
                    DepotState::Error => ("✗", theme::error()),
                };
                let r = Rect::new(
                    inner.x + 1,
                    inner.y + row as u16,
                    inner.width.saturating_sub(2),
                    1,
                );
                buf.set_string(r.x, r.y, icon, st);
                let text = if d.text.is_empty() {
                    t("tui.progress.waitingDepot")
                } else {
                    d.text.clone()
                };
                widgets::line(
                    buf,
                    Rect::new(r.x + 2, r.y, r.width.saturating_sub(2), 1),
                    Line::from(vec![
                        Span::styled(d.depot_id.clone(), theme::text()),
                        Span::styled(format!("  {}", text), theme::muted()),
                    ]),
                );
            }
            widgets::scrollbar(
                buf,
                inner,
                p.depots.len(),
                inner.height as usize,
                p.depot_offset,
            );
            ctx.focusable(
                Fid::new("progress.depots"),
                left,
                Kind::List(ListId::DepotProgress),
                None,
            );
            ctx.scroll_region(left, ScrollTarget::List(ListId::DepotProgress));
        }

        let log_fid = Fid::new("progress.log");
        let follow = if p.log_follow { "" } else { "  ⇣ End" };
        let title = format!("{}{}", t("progress.terminalTitle"), follow);
        let inner = widgets::card(buf, right, Some(&title), ctx.is_focused(log_fid));
        let inner = Rect::new(
            inner.x + 1,
            inner.y,
            inner.width.saturating_sub(2),
            inner.height,
        );
        let mut y = inner.bottom();
        let end = p.log.len().saturating_sub(p.log_offset);
        for line in p.log[..end].iter().rev() {
            let st = match line.kind {
                LogKind::Stdout => theme::text(),
                LogKind::Stderr => theme::warning(),
                LogKind::Info => theme::accent(),
                LogKind::Success => theme::success(),
                LogKind::Warn => theme::warning(),
                LogKind::Error => theme::error(),
            };
            let wrapped = widgets::wrap(&line.text, inner.width);
            for l in wrapped.iter().rev() {
                if y <= inner.y {
                    break;
                }
                y -= 1;
                buf.set_stringn(inner.x, y, l, inner.width as usize, st);
            }
            if y <= inner.y {
                break;
            }
        }
        widgets::scrollbar(
            buf,
            Rect::new(inner.x, inner.y, inner.width + 1, inner.height),
            p.log.len().max(1),
            (inner.height as usize).min(p.log.len().max(1)),
            p.log
                .len()
                .saturating_sub(p.log_offset + inner.height as usize),
        );
        ctx.focusable(log_fid, right, Kind::List(ListId::Log), None);
        ctx.scroll_region(right, ScrollTarget::List(ListId::Log));

        let mut specs = Vec::new();
        match &p.finished {
            None => {
                if p.engine_native {
                    let label = if p.paused {
                        t("progress.resume")
                    } else {
                        t("progress.pause")
                    };
                    specs.push(
                        ButtonSpec::new(
                            label,
                            Fid::new("progress.pause"),
                            Action::PauseResume,
                            Btn::Secondary,
                        )
                        .enabled(!p.cancelling),
                    );
                }
                specs.push(ButtonSpec::new(
                    t(if shutdown_after {
                        "tui.progress.shutdownOn"
                    } else {
                        "tui.progress.shutdownOff"
                    }),
                    Fid::new("progress.shutdown"),
                    Action::ToggleShutdownAfter,
                    Btn::Secondary,
                ));
                let label = if p.cancelling {
                    t("progress.cancelling")
                } else {
                    t("progress.cancel")
                };
                specs.push(
                    ButtonSpec::new(
                        label,
                        Fid::new("progress.cancel"),
                        Action::AskCancel,
                        Btn::Danger,
                    )
                    .enabled(!p.cancelling),
                );
                ctx.prefer(Fid::new("progress.cancel"));
            }
            Some(f) => {
                let has_next = self.shortcut_supported
                    || self.steam_install.is_some()
                    || self.emulator_available;
                let label = if !f.success {
                    t("progress.backToSelection")
                } else if has_next {
                    t("common.next")
                } else {
                    t("emulator.goToHome")
                };
                if f.success && self.wiz.result_dir.is_some() {
                    specs.push(ButtonSpec::new(
                        t("tui.history.openFolder"),
                        Fid::new("progress.open"),
                        Action::HistoryOpenFolder(usize::MAX),
                        Btn::Secondary,
                    ));
                }
                specs.push(ButtonSpec::new(
                    t("emulator.startNewDownload"),
                    Fid::new("progress.home"),
                    Action::Home,
                    Btn::Secondary,
                ));
                specs.push(ButtonSpec::new(
                    label,
                    Fid::new("progress.next"),
                    Action::ProgressNext,
                    Btn::Primary,
                ));
                ctx.prefer(Fid::new("progress.next"));
            }
        }
        widgets::buttons(buf, ctx, footer, &specs, true);
    }
}
