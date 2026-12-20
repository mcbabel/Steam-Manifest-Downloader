use super::*;

fn frame(buf: &mut Buffer, area: Rect, width: u16, height: u16, title: &str) -> Rect {
    let w = width.min(area.width.saturating_sub(4));
    let h = height.min(area.height.saturating_sub(2));
    let rect = centered(area, w, h);
    widgets::fill(buf, rect, theme::surface());
    let inner = widgets::card(buf, rect, Some(title), true);
    let t = theme::get();
    if t.truecolor {
        widgets::fill(buf, inner, theme::surface());
    }
    Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(2),
        inner.height,
    )
}

pub(super) fn render_confirm(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, c: &Confirm) {
    let width = 64u16;
    let inner_w = width.saturating_sub(4);
    let mut h = widgets::wrap_height(&c.body, inner_w) + 4;
    if let Some(n) = &c.note {
        h += widgets::wrap_height(n, inner_w) + 1;
    }
    if c.check.is_some() {
        h += 2;
    }
    let inner = frame(buf, area, width, h + 2, &c.title);
    let mut y = inner.y + 1;
    y += widgets::paragraph(
        buf,
        Rect::new(inner.x, y, inner.width, inner.height),
        &c.body,
        theme::text(),
    );
    if let Some(n) = &c.note {
        y += 1;
        y += widgets::paragraph(
            buf,
            Rect::new(inner.x, y, inner.width, 6),
            n,
            theme::warning(),
        );
    }
    if let Some((label, on)) = &c.check {
        y += 1;
        widgets::checkbox(
            buf,
            ctx,
            Rect::new(inner.x, y, inner.width, 1),
            *on,
            label,
            f("modal.check"),
            Action::ModalToggleCheck,
            true,
        );
    }
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    let yes = ButtonSpec::new(
        c.yes.clone(),
        f("modal.yes"),
        c.on_yes.clone(),
        if c.danger { Btn::Danger } else { Btn::Primary },
    );
    let no = ButtonSpec::new(
        c.no.clone(),
        f("modal.no"),
        c.on_no.clone().unwrap_or(Action::CloseModal),
        Btn::Secondary,
    );
    widgets::buttons(buf, ctx, row, &[no, yes], true);
    ctx.prefer(f("modal.no"));
}

pub(super) fn render_browser(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, fb: &mut FileBrowser) {
    let w = area.width.saturating_sub(8).clamp(50, 110);
    let h = area.height.saturating_sub(4).clamp(14, 40);
    let inner = frame(buf, area, w, h, &fb.title.clone());
    let mut rest = inner;
    rest.y += 1;
    rest.height = rest.height.saturating_sub(1);
    let path_area = crate::ui::take_top(&mut rest, 3);
    widgets::input(
        buf,
        ctx,
        path_area,
        &mut fb.path_input,
        InputSpec {
            label: &t("tui.browse.path"),
            placeholder: &t("tui.browse.drives"),
            fid: f("modal.browser.path"),
            id: InputId::BrowserPath,
            error: false,
        },
    );
    let buttons_row = crate::ui::take_bottom(&mut rest, 1);
    let _ = crate::ui::take_bottom(&mut rest, 1);
    if let Some(err) = &fb.error {
        let e = crate::ui::take_bottom(&mut rest, 1);
        widgets::status(buf, e, Tone::Error, err, 0);
    }

    let list_fid = f("modal.browser.list");
    let list_rect = rest;
    let len = fb.entries.len();
    let range = widgets::list_window(fb.selected, &mut fb.offset, len, list_rect.height as usize);
    for (row, i) in range.clone().enumerate() {
        let e = &fb.entries[i];
        let r = Rect::new(
            list_rect.x,
            list_rect.y + row as u16,
            list_rect.width.saturating_sub(1),
            1,
        );
        let selected = i == fb.selected;
        if selected {
            widgets::fill(buf, r, theme::selection());
        } else if ctx.is_hovered(r) {
            widgets::fill(buf, r, theme::surface());
        }
        let (icon, style) = if e.parent {
            ("↰", theme::accent())
        } else if e.is_dir {
            ("▸", theme::accent())
        } else {
            ("•", theme::dim())
        };
        let name = if e.is_dir && !e.parent {
            format!("{}/", e.name)
        } else {
            e.name.clone()
        };
        let size = if e.is_dir {
            String::new()
        } else {
            widgets::fmt_bytes(e.size)
        };
        let name_w = r.width.saturating_sub(widgets::width(&size) + 5);
        let mut name_style = if e.is_dir {
            theme::accent()
        } else {
            theme::text()
        };
        if selected {
            name_style = name_style.add_modifier(Modifier::BOLD);
        }
        buf.set_string(r.x + 1, r.y, icon, style);
        buf.set_string(r.x + 3, r.y, widgets::truncate(&name, name_w), name_style);
        widgets::text_right(
            buf,
            Rect::new(r.x, r.y, r.width.saturating_sub(1), 1),
            &size,
            theme::muted(),
        );
        ctx.row(
            r,
            list_fid,
            Action::ListSelect(ListId::Browser, i),
            Action::ListActivate(ListId::Browser, i),
        );
    }
    if len == 0 {
        widgets::text(buf, list_rect, &t("tui.browse.empty"), theme::muted());
    }
    widgets::scrollbar(buf, list_rect, len, list_rect.height as usize, fb.offset);
    ctx.focusable(list_fid, list_rect, Kind::List(ListId::Browser), None);
    ctx.scroll_region(list_rect, ScrollTarget::List(ListId::Browser));
    ctx.prefer(list_fid);

    let choose_label = if fb.is_dir_mode() {
        t("tui.browse.chooseFolder")
    } else {
        t("tui.browse.open")
    };
    let hidden_label = if fb.show_hidden {
        t("tui.browse.hideHidden")
    } else {
        t("tui.browse.showHidden")
    };
    let specs = [
        ButtonSpec::new(
            t("tui.browse.up"),
            f("modal.browser.up"),
            Action::BrowserUp,
            Btn::Secondary,
        ),
        ButtonSpec::new(
            t("tui.browse.home"),
            f("modal.browser.home"),
            Action::BrowserHome,
            Btn::Secondary,
        ),
        ButtonSpec::new(
            hidden_label,
            f("modal.browser.hidden"),
            Action::BrowserToggleHidden,
            Btn::Secondary,
        ),
        ButtonSpec::new(
            t("common.cancel"),
            f("modal.browser.cancel"),
            Action::CloseModal,
            Btn::Secondary,
        ),
        ButtonSpec::new(
            choose_label,
            f("modal.browser.choose"),
            Action::BrowserChoose,
            Btn::Primary,
        ),
    ];
    widgets::buttons(buf, ctx, buttons_row, &specs, true);
}

pub(super) fn render_telemetry(buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
    let width = 72u16;
    let iw = width - 4;
    let lead = t("modals.telemetry.lead");
    let hint = t("modals.telemetry.hint");
    let collect: Vec<String> = (1..=5)
        .map(|i| t(&format!("modals.telemetry.collectItem{}", i)))
        .collect();
    let never: Vec<String> = (1..=4)
        .map(|i| t(&format!("modals.telemetry.neverItem{}", i)))
        .collect();
    let list_h = |items: &[String]| {
        items
            .iter()
            .map(|s| widgets::wrap_height(s, iw - 4))
            .sum::<u16>()
    };
    let h = widgets::wrap_height(&lead, iw)
        + list_h(&collect)
        + list_h(&never)
        + widgets::wrap_height(&hint, iw)
        + 10;
    let inner = frame(buf, area, width, h, &t("modals.telemetry.title"));
    let mut y = inner.y + 1;
    let w = inner.width;
    y += widgets::paragraph(buf, Rect::new(inner.x, y, w, 6), &lead, theme::text()) + 1;
    let list = |buf: &mut Buffer, y: &mut u16, title: &str, items: &[String], ok: bool| {
        buf.set_string(
            inner.x,
            *y,
            title,
            theme::text().add_modifier(Modifier::BOLD),
        );
        *y += 1;
        for item in items {
            let (mark, st) = if ok {
                ("✓", theme::success())
            } else {
                ("✗", theme::error())
            };
            buf.set_string(inner.x + 1, *y, mark, st);
            *y += widgets::paragraph(
                buf,
                Rect::new(inner.x + 3, *y, w.saturating_sub(3), 3),
                item,
                theme::dim(),
            );
        }
    };
    list(
        buf,
        &mut y,
        &t("modals.telemetry.collectTitle"),
        &collect,
        true,
    );
    list(
        buf,
        &mut y,
        &t("modals.telemetry.neverTitle"),
        &never,
        false,
    );
    y += 1;
    widgets::paragraph(buf, Rect::new(inner.x, y, w, 4), &hint, theme::muted());
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    let specs = [
        ButtonSpec::new(
            t("modals.telemetry.decline"),
            f("modal.no"),
            Action::TelemetryAnswer(false, false),
            Btn::Secondary,
        ),
        ButtonSpec::new(
            t("modals.telemetry.basic"),
            f("modal.basic"),
            Action::TelemetryAnswer(true, false),
            Btn::Secondary,
        ),
        ButtonSpec::new(
            t("modals.telemetry.accept"),
            f("modal.yes"),
            Action::TelemetryAnswer(true, true),
            Btn::Primary,
        ),
    ];
    widgets::buttons(buf, ctx, row, &specs, true);
    ctx.prefer(f("modal.yes"));
}

pub(super) fn render_behavior(buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
    let width = 72u16;
    let iw = width - 4;
    let lead = t("modals.behavior.lead");
    let hint = t("modals.behavior.hint");
    let collect: Vec<String> = (1..=4).map(|i| t(&format!("modals.behavior.item{}", i))).collect();
    let never: Vec<String> = (1..=2).map(|i| t(&format!("modals.behavior.never{}", i))).collect();
    let list_h = |items: &[String]| items.iter().map(|s| widgets::wrap_height(s, iw - 4)).sum::<u16>();
    let h = widgets::wrap_height(&lead, iw) + list_h(&collect) + list_h(&never) + widgets::wrap_height(&hint, iw) + 10;
    let inner = frame(buf, area, width, h, &t("modals.behavior.title"));
    let mut y = inner.y + 1;
    let w = inner.width;
    y += widgets::paragraph(buf, Rect::new(inner.x, y, w, 6), &lead, theme::text()) + 1;
    for (title, items, ok) in [
        (t("modals.telemetry.collectTitle"), &collect, true),
        (t("modals.telemetry.neverTitle"), &never, false),
    ] {
        buf.set_string(inner.x, y, &title, theme::text().add_modifier(Modifier::BOLD));
        y += 1;
        for item in items {
            let (mark, st) = if ok { ("✓", theme::success()) } else { ("✗", theme::error()) };
            buf.set_string(inner.x + 1, y, mark, st);
            y += widgets::paragraph(buf, Rect::new(inner.x + 3, y, w.saturating_sub(3), 3), item, theme::dim());
        }
    }
    y += 1;
    widgets::paragraph(buf, Rect::new(inner.x, y, w, 4), &hint, theme::muted());
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    let specs = [
        ButtonSpec::new(t("modals.behavior.decline"), f("modal.no"), Action::BehaviorAnswer(false), Btn::Secondary),
        ButtonSpec::new(t("modals.behavior.accept"), f("modal.yes"), Action::BehaviorAnswer(true), Btn::Primary),
    ];
    widgets::buttons(buf, ctx, row, &specs, true);
    ctx.prefer(f("modal.yes"));
}

pub(super) fn render_language(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, current: &mut &'static str) {
    let h = i18n::LANGUAGES.len() as u16 + 7;
    let inner = frame(buf, area, 50, h, &t("languagePicker.title"));
    let mut y = inner.y + 1;
    widgets::paragraph(
        buf,
        Rect::new(inner.x, y, inner.width, 2),
        &t("languagePicker.subtitle"),
        theme::dim(),
    );
    y += 2;
    for (i, (code, name)) in i18n::LANGUAGES.iter().enumerate() {
        widgets::radio(
            buf,
            ctx,
            Rect::new(inner.x + 2, y, inner.width - 2, 1),
            *current == *code,
            name,
            Fid::idx("modal.lang", i),
            Action::LanguageChosen(code),
        );
        if *current == *code {
            ctx.prefer(Fid::idx("modal.lang", i));
        }
        y += 1;
    }
}

pub(super) fn render_welcome(buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
    let width = 72u16;
    let iw = width - 4;
    let lead = t("welcome.lead");
    let choices = [
        ("upload", "welcome.uploadTitle", "welcome.uploadHint"),
        ("search", "welcome.searchTitle", "welcome.searchHint"),
        ("patch", "welcome.patchTitle", "welcome.patchHint"),
    ];
    let h = widgets::wrap_height(&lead, iw) + choices.len() as u16 * 3 + 6;
    let inner = frame(buf, area, width, h, &t("welcome.title"));
    let mut y = inner.y + 1;
    y += widgets::paragraph(buf, Rect::new(inner.x, y, inner.width, 4), &lead, theme::dim()) + 1;
    for (i, (choice, title, hint)) in choices.iter().enumerate() {
        let fid = Fid::idx("modal.welcome", i);
        widgets::button(
            buf,
            ctx,
            inner.x,
            y,
            inner.width,
            &ButtonSpec::new(t(title), fid, Action::WelcomeChoice(choice), if i == 0 { Btn::Primary } else { Btn::Secondary }),
        );
        if i == 0 {
            ctx.prefer(fid);
        }
        widgets::text(
            buf,
            Rect::new(inner.x + 2, y + 1, inner.width.saturating_sub(2), 1),
            &t(hint),
            theme::dim(),
        );
        y += 3;
    }
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    widgets::buttons(
        buf,
        ctx,
        row,
        &[ButtonSpec::new(t("welcome.later"), f("modal.welcome.later"), Action::WelcomeChoice("closed"), Btn::Secondary)],
        true,
    );
}

pub(super) fn render_update(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, u: &UpdateInfo) {
    let width = 76u16;
    let notes = markdown_to_text(&u.notes);
    let max_notes = area.height.saturating_sub(16).max(3);
    let notes_h = widgets::wrap_height(&notes, width - 4).min(max_notes);
    let managed = u.method != "self";
    let extra = if managed { 4 } else { 0 };
    let inner = frame(
        buf,
        area,
        width,
        notes_h + 9 + extra,
        &t("modals.update.title"),
    );
    let mut y = inner.y + 1;
    let mut line = format!(
        "{} v{}   {}",
        t("modals.update.newVersion"),
        u.version,
        tf("tui.update.current", &[("version", &crate::app::VERSION)])
    );
    if let Some(d) = &u.date {
        line.push_str(&format!("   {} {}", t("modals.update.released"), d));
    }
    buf.set_string(inner.x, y, &line, theme::accent_bold());
    y += 2;
    y += widgets::paragraph(
        buf,
        Rect::new(inner.x, y, inner.width, notes_h),
        &notes,
        theme::text(),
    );
    if managed {
        y += 1;
        widgets::paragraph(
            buf,
            Rect::new(inner.x, y, inner.width, 1),
            &t("modals.update.systemText"),
            theme::dim(),
        );
        let cmd = match u.method.as_str() {
            "flatpak" => "flatpak update de.mcbabel.SteamManifestDownloader",
            "snap" => "sudo snap refresh steam-manifest-downloader",
            "scoop" => "scoop update steam-manifest-downloader",
            _ => "paru -Syu steam-manifest-downloader-bin",
        };
        buf.set_string(inner.x + 2, y + 1, cmd, theme::accent());
    }
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    let specs = [
        ButtonSpec::new(
            t("modals.update.skip"),
            f("modal.update.skip"),
            Action::UpdateSkip,
            Btn::Secondary,
        ),
        ButtonSpec::new(
            t("modals.update.later"),
            f("modal.no"),
            Action::UpdateLater,
            Btn::Secondary,
        ),
        ButtonSpec::new(
            t("tui.update.openRelease"),
            f("modal.yes"),
            Action::UpdateOpen,
            Btn::Primary,
        )
        .enabled(u.url.is_some()),
    ];
    widgets::buttons(buf, ctx, row, &specs, true);
    ctx.prefer(f("modal.yes"));
}

pub(super) fn render_whats_new(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, u: &UpdateInfo) {
    let width = 76u16;
    let notes = markdown_to_text(&u.notes);
    let max_notes = area.height.saturating_sub(10).max(3);
    let notes_h = widgets::wrap_height(&notes, width - 4).min(max_notes);
    let title = tf("whatsNew.title", &[("version", &format!("v{}", u.version))]);
    let inner = frame(buf, area, width, notes_h + 6, &title);
    let mut y = inner.y + 1;
    if let Some(d) = &u.date {
        buf.set_string(inner.x, y, d, theme::dim());
        y += 2;
    }
    widgets::paragraph(buf, Rect::new(inner.x, y, inner.width, notes_h), &notes, theme::text());
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    let specs = [
        ButtonSpec::new(
            t("tui.update.openRelease"),
            f("modal.whatsNew.open"),
            Action::WhatsNewOpen,
            Btn::Secondary,
        )
        .enabled(u.url.is_some()),
        ButtonSpec::new(t("whatsNew.close"), f("modal.yes"), Action::CloseModal, Btn::Primary),
    ];
    widgets::buttons(buf, ctx, row, &specs, true);
    ctx.prefer(f("modal.yes"));
}

pub(super) fn render_help(buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
    let rows: Vec<(&str, String)> = vec![
        ("Tab / Shift+Tab", t("tui.help.focus")),
        ("↑ ↓ ← →", t("tui.help.arrows")),
        ("Enter / Space", t("tui.help.activate")),
        ("Esc", t("tui.help.back")),
        ("F2 F3 F4", t("tui.help.pages")),
        ("PgUp / PgDn", t("tui.help.scroll")),
        ("Ctrl+A/E/U/K/W", t("tui.help.editing")),
        ("a / n  /  d", t("tui.help.select")),
        ("p / c", t("tui.help.progress")),
        ("p r d u v o e x", t("tui.help.history")),
        ("Ctrl+Q / F10", t("tui.help.quit")),
    ];
    let mouse = t("tui.help.mouse");
    let drop = t("tui.help.drop");
    let width = area.width.saturating_sub(4).min(100);
    let h = rows.len() as u16
        + widgets::wrap_height(&mouse, width - 4)
        + widgets::wrap_height(&drop, width - 4)
        + 7;
    let inner = frame(buf, area, width, h, &t("tui.help.title"));
    let mut y = inner.y + 1;
    for (keys, what) in rows {
        buf.set_string(inner.x, y, keys, theme::accent_bold());
        widgets::text(
            buf,
            Rect::new(inner.x + 18, y, inner.width.saturating_sub(18), 1),
            &what,
            theme::text(),
        );
        y += 1;
    }
    y += 1;
    y += widgets::paragraph(
        buf,
        Rect::new(inner.x, y, inner.width, 3),
        &mouse,
        theme::dim(),
    );
    widgets::paragraph(
        buf,
        Rect::new(inner.x, y, inner.width, 3),
        &drop,
        theme::dim(),
    );
    let row = Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1);
    widgets::buttons(
        buf,
        ctx,
        row,
        &[ButtonSpec::new(
            t("common.close"),
            f("modal.yes"),
            Action::CloseModal,
            Btn::Primary,
        )],
        true,
    );
}
