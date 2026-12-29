use super::*;
use ratatui::text::{Line, Span};
use crate::ui::{take_bottom, take_top};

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

fn text_lines(lines: &mut Vec<Line<'static>>, text: &str, width: u16, style: ratatui::style::Style) {
    lines.extend(widgets::wrap(text, width).into_iter().map(|line| Line::styled(line, style)));
}

fn scroll_text(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, lines: &[Line<'_>], offset: &mut u16) {
    let visible = usize::from(area.height);
    *offset = (*offset).min(lines.len().saturating_sub(visible).min(u16::MAX as usize) as u16);
    for (i, line) in lines.iter().skip(usize::from(*offset)).take(visible).enumerate() {
        widgets::line(buf, Rect::new(area.x, area.y + i as u16, area.width.saturating_sub(1), 1), line.clone());
    }
    if lines.len() > visible {
        ctx.scroll_region(area, ScrollTarget::Page);
        widgets::scrollbar(buf, area, lines.len(), visible, usize::from(*offset));
    }
}

pub(super) fn render_confirm(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, c: &Confirm, scroll: &mut u16) {
    let width = 64u16.min(area.width.saturating_sub(4));
    let mut lines = Vec::new();
    text_lines(&mut lines, &c.body, width.saturating_sub(5), theme::text());
    if let Some(note) = &c.note {
        lines.push(Line::default());
        text_lines(&mut lines, note, width.saturating_sub(5), theme::warning());
    }
    let reason = match &c.on_yes {
        Action::CancelConfirmed(Some(index)) => smd_core::services::telemetry::CANCEL_REASONS.get(*index),
        _ => None,
    };
    let h = lines.len().min(area.height as usize) as u16 + 6
        + 2 * u16::from(c.check.is_some()) + 2 * u16::from(reason.is_some());
    let mut inner = frame(buf, area, width, h, &c.title);
    let row = take_bottom(&mut inner, 1);
    if let Some((_, key, _)) = reason {
        let picker = take_bottom(&mut inner, 2);
        let label = format!("{} · {} ↻", t("modals.cancel.reason"), t(key));
        let button = ButtonSpec::new(label, f("modal.reason"), Action::NextCancelReason, Btn::Secondary);
        widgets::buttons(buf, ctx, picker, &[button], true);
    }
    if let Some((label, on)) = &c.check {
        let check = take_bottom(&mut inner, 2);
        widgets::checkbox(buf, ctx, check, *on, label, f("modal.check"), Action::ModalToggleCheck, true);
    }
    take_top(&mut inner, 1);
    take_bottom(&mut inner, 1);
    scroll_text(buf, inner, ctx, &lines, scroll);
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

pub(super) fn render_consent(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, behavior: bool, scroll: &mut u16, lang: &str) {
    let t = |key: &str| i18n::translate(lang, key);
    let width = 72u16.min(area.width.saturating_sub(4));
    let text_width = width.saturating_sub(5);
    let prefix = if behavior { "modals.behavior" } else { "modals.telemetry" };
    let (collect, never) = if behavior { ("item", "never") } else { ("collectItem", "neverItem") };
    let mut lines = Vec::new();
    text_lines(&mut lines, &t(&format!("{prefix}.lead")), text_width, theme::text());
    for (title, items, count, mark, style) in [
        ("collectTitle", collect, if behavior { 4 } else { 5 }, "✓ ", theme::success()),
        ("neverTitle", never, if behavior { 2 } else { 4 }, "✗ ", theme::error()),
    ] {
        lines.push(Line::default());
        lines.push(Line::styled(t(&format!("modals.telemetry.{title}")), theme::text().add_modifier(Modifier::BOLD)));
        for i in 1..=count {
            let item = t(&format!("{prefix}.{items}{i}"));
            for (n, line) in widgets::wrap(&item, text_width.saturating_sub(2)).into_iter().enumerate() {
                lines.push(Line::from(vec![
                    Span::styled(if n == 0 { mark } else { "  " }, style),
                    Span::styled(line, theme::dim()),
                ]));
            }
        }
    }
    lines.push(Line::default());
    text_lines(&mut lines, &t(&format!("{prefix}.hint")), text_width, theme::muted());
    let mut buttons = vec![ButtonSpec::new(t(&format!("{prefix}.decline")), f("modal.no"),
        if behavior { Action::BehaviorAnswer(false) } else { Action::TelemetryAnswer(false, false) }, Btn::Secondary)];
    if !behavior {
        buttons.push(ButtonSpec::new(t("modals.telemetry.basic"), f("modal.basic"), Action::TelemetryAnswer(true, false), Btn::Secondary));
    }
    buttons.push(ButtonSpec::new(t(&format!("{prefix}.accept")), f("modal.yes"),
        if behavior { Action::BehaviorAnswer(true) } else { Action::TelemetryAnswer(true, true) }, Btn::Primary));
    let rows = widgets::button_rows(&buttons, width.saturating_sub(4));
    let mut body = frame(buf, area, width, lines.len() as u16 + rows + 4, &t(&format!("{prefix}.title")));
    let footer = take_bottom(&mut body, rows);
    let hint = take_bottom(&mut body, 1);
    take_top(&mut body, 1);
    scroll_text(buf, body, ctx, &lines, scroll);
    if lines.len() > usize::from(body.height) {
        widgets::text_right(buf, hint, "PgUp / PgDn", theme::muted());
    }
    if rows == 1 {
        widgets::buttons(buf, ctx, footer, &buttons, true);
    } else {
        widgets::buttons_wrapped(buf, ctx, footer, &buttons);
    }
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

pub(super) fn render_help(buf: &mut Buffer, area: Rect, ctx: &mut Ctx, scroll: &mut u16) {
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
    let mut lines = Vec::new();
    for (keys, what) in rows {
        for (i, line) in widgets::wrap(&what, width.saturating_sub(23)).into_iter().enumerate() {
            let label = if i == 0 { keys } else { "" };
            lines.push(Line::from(vec![
                Span::styled(format!("{label:<18}"), theme::accent_bold()),
                Span::styled(line, theme::text()),
            ]));
        }
    }
    lines.push(Line::default());
    text_lines(&mut lines, &mouse, width.saturating_sub(5), theme::dim());
    text_lines(&mut lines, &drop, width.saturating_sub(5), theme::dim());
    let mut body = frame(buf, area, width, lines.len() as u16 + 5, &t("tui.help.title"));
    let row = take_bottom(&mut body, 1);
    take_top(&mut body, 1);
    take_bottom(&mut body, 1);
    scroll_text(buf, body, ctx, &lines, scroll);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_visible(ctx: &Ctx, area: Rect, button: &'static str) -> Rect {
        let rect = ctx.find(f(button)).unwrap().rect;
        assert_eq!(rect.intersection(area), rect);
        assert!(ctx.scrolls.iter().all(|(body, _)| body.bottom() <= rect.y));
        rect
    }

    #[test]
    fn consent_choices_stay_visible_while_scrolling_and_resizing() {
        for (lang, _) in i18n::LANGUAGES {
            verify_consent_layout(lang);
        }
    }

    fn verify_consent_layout(lang: &str) {
        for behavior in [false, true] {
            for width in [70, 73, 80, 100] {
                for height in 20..=32 {
                    let area = Rect::new(1, 2, width, height);
                    let mut buf = Buffer::empty(area);
                    let mut ctx = Ctx::default();
                    let mut offset = 0;
                    render_consent(&mut buf, area, &mut ctx, behavior, &mut offset, lang);
                    let yes = assert_visible(&ctx, area, "modal.yes");
                    let no = assert_visible(&ctx, area, "modal.no");
                    assert!(!yes.intersects(no));
                    if !behavior {
                        let basic = assert_visible(&ctx, area, "modal.basic");
                        assert!(!basic.intersects(yes) && !basic.intersects(no));
                        if height <= 24 {
                            assert!(!ctx.scrolls.is_empty());
                        }
                    }
                    let mut end = Ctx::default();
                    offset = u16::MAX;
                    render_consent(&mut buf, area, &mut end, behavior, &mut offset, lang);
                    assert_eq!(offset > 0, !ctx.scrolls.is_empty());
                    assert_eq!(yes, assert_visible(&end, area, "modal.yes"));
                    assert_eq!(no, assert_visible(&end, area, "modal.no"));
                }
            }
        }
    }

    #[test]
    fn cancellation_feedback_fits_above_buttons_and_can_be_omitted() {
        let area = Rect::new(0, 0, 70, 20);
        for choice in [None, Some(0), Some(3)] {
            let Modal::Confirm(c) = Modal::confirm(
                t("modals.cancel.title"), t("modals.cancel.bodyKeep"), t("modals.cancel.yesKeep"),
                t("modals.cancel.no"), true, Action::CancelConfirmed(choice),
            ) else { unreachable!() };
            let mut ctx = Ctx::default();
            render_confirm(&mut Buffer::empty(area), area, &mut ctx, &c, &mut 0);
            let yes = assert_visible(&ctx, area, "modal.yes");
            assert_visible(&ctx, area, "modal.no");
            if choice.is_some() {
                assert!(assert_visible(&ctx, area, "modal.reason").bottom() <= yes.y);
            } else {
                assert!(ctx.find(f("modal.reason")).is_none());
            }
        }
    }

    #[test]
    fn long_confirmations_and_help_fit_the_minimum_terminal() {
        let area = Rect::new(0, 0, 70, 20);
        let mut buf = Buffer::empty(area);
        let mut ctx = Ctx::default();
        let confirm = Confirm {
            title: "Test".into(),
            body: "long text ".repeat(500),
            yes: "Yes".into(),
            no: "No".into(),
            danger: true,
            on_yes: Action::CloseModal,
            on_no: None,
            check: Some(("Option".into(), false)),
            note: Some("last line".into()),
        };
        let mut offset = u16::MAX;
        render_confirm(&mut buf, area, &mut ctx, &confirm, &mut offset);
        assert!(offset > 0);
        let check = assert_visible(&ctx, area, "modal.check");
        assert!(check.bottom() <= assert_visible(&ctx, area, "modal.no").y);
        assert_visible(&ctx, area, "modal.yes");
        let mut ctx = Ctx::default();
        render_help(&mut buf, area, &mut ctx, &mut offset);
        assert_visible(&ctx, area, "modal.yes");
    }
}
