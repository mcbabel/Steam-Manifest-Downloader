use super::*;

pub(super) fn apply_bypass_availability(app: &mut App) {
    let windows = app.state.emu.scan.iter().any(|t| t["platform"] == "windows");
    app.ui.set_class("emu-bypass-section", "emu-bypass-section--disabled", !windows);
    if !windows {
        app.ui.set_checked("emu-bypass-toggle", false);
    }
    app.ui.set_disabled("emu-bypass-toggle", !windows);
    let hint = if windows { "emulator.bypassHint" } else { "emulator.bypassLinuxNote" };
    app.ui.set_html_with(&app.i18n, "emu-bypass-hint", move |i18n| tr!(i18n, hint));
}

pub fn scan_for_drm(app: &mut App) {
    let Some(dir) = app.state.download_dir.clone() else { return };
    app.tasks.call("steamless_scan", json!({ "gameDir": dir }), |app, entries: Result<Vec<Value>, String>| match entries {
        Ok(entries) => {
            app.state.emu.drm_targets = entries;
            render_drm_section(app);
        }
        Err(_) => {
            app.state.emu.drm_targets.clear();
            app.ui.hide("emu-drm-section");
        }
    });
}

fn render_drm_section(app: &mut App) {
    if app.state.emu.drm_targets.is_empty() {
        return app.ui.hide("emu-drm-section");
    }
    set_drm_done(app, false);
    app.ui.show("emu-drm-section");
    app.state.emu.drm_shown = app.state.emu.drm_targets.clone();
    app.state.emu.drm_success.clear();
    app.ui.hide("emu-drm-status-wrap");
    app.ui.set_disabled("btn-emu-drm-remove", false);
    app.ui.set_text_with(&app.i18n, "btn-emu-drm-remove", |i18n| tr!(i18n, "emulator.drmRemove"));
}

fn set_drm_done(app: &mut App, done: bool) {
    app.ui.set_class("emu-drm-section", "emu-drm-section--done", done);
    let (title, description) = if done { ("emulator.drmDoneTitle", "emulator.drmDoneDescription") } else { ("emulator.drmTitle", "emulator.drmDescription") };
    app.ui.set_text_with(&app.i18n, "emu-drm-title", move |i18n| tr!(i18n, title));
    app.ui.set_text_with(&app.i18n, "emu-drm-description", move |i18n| tr!(i18n, description));
}

fn set_drm_status(app: &mut App, kind: &str, text: impl Fn(&I18n) -> String + 'static) {
    let classes: &[&'static str] = match kind {
        "busy" => &["emu-drm-status", "emu-drm-status--busy"],
        "success" => &["emu-drm-status", "emu-drm-status--success"],
        "error" => &["emu-drm-status", "emu-drm-status--error"],
        _ => &["emu-drm-status"],
    };
    app.ui.set_classes("emu-drm-status", classes);
    app.ui.set_text_with(&app.i18n, "emu-drm-status", text);
    app.ui.show("emu-drm-status-wrap");
}

pub(super) fn copy_drm_log(app: &mut App) {
    let text = app.ui.text("emu-drm-status").unwrap_or("").to_string();
    app.ctx.copy_text(text);
    app.ui.add_class("btn-emu-drm-copy", "emu-drm-copy-btn--copied");
    app.ui.set_html("btn-emu-drm-copy", r#"<svg data-icon="check" data-stroke="2.5" width="14" height="14"></svg>"#);
    app.ui.set_attr_with(&app.i18n, "btn-emu-drm-copy", "title", |i18n| tr!(i18n, "emulator.drmCopyLogCopied"));
    app.state.emu.copy_timer += 1;
    let token = app.state.emu.copy_timer;
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        tasks.sleep(1500).await;
        tasks.post(move |app| {
            if app.state.emu.copy_timer != token {
                return;
            }
            app.ui.remove_class("btn-emu-drm-copy", "emu-drm-copy-btn--copied");
            app.ui.clear_content("btn-emu-drm-copy");
            app.ui.remove_attr("btn-emu-drm-copy", "title");
        });
    });
}

fn mono_hint(i18n: &I18n, error: &str) -> String {
    let lower = error.to_lowercase();
    let missing = ["command not found", "no such file", "cannot run", "exec format"].iter().any(|needle| lower.contains(needle));
    if missing && lower.contains("mono") {
        format!("\n\n{}", i18n.t("emulator.drmMonoHint"))
    } else {
        String::new()
    }
}

pub(super) fn remove_drm(app: &mut App) {
    if app.state.emu.drm_targets.is_empty() {
        return;
    }
    let paths = paths_of(&app.state.emu.drm_targets);
    app.ui.set_disabled("btn-emu-drm-remove", true);
    set_drm_status(app, "busy", |i18n| tr!(i18n, "emulator.drmRemoving"));
    app.tasks.call("steamless_unpack", json!({ "targets": paths }), |app, results: Result<Vec<Value>, String>| {
        app.ui.set_disabled("btn-emu-drm-remove", false);
        match results {
            Ok(results) => {
                let success = results.iter().filter(|r| truthy(&r["success"])).count();
                let failed = results.len() - success;
                let outcome = if failed == 0 { "complete" } else if success > 0 { "partial" } else { "failed" };
                app.emit_event("steamless_used", json!({ "outcome": outcome, "targets": telemetry::count_bucket(results.len()) }));
                if failed == 0 {
                    set_drm_status(app, "success", move |i18n| tr!(i18n, "emulator.drmRemoveSuccess", count = success));
                    app.state.emu.drm_success = (0..results.len()).collect();
                    app.state.emu.drm_targets.clear();
                    set_drm_done(app, true);
                } else {
                    let error = results.iter().find(|r| !truthy(&r["success"])).and_then(|r| opt_str(r, "error")).unwrap_or_else(|| "unknown error".to_string());
                    set_drm_status(app, "error", move |i18n| {
                        let summary = tr!(i18n, "emulator.drmRemovePartial", success = success, failed = failed);
                        telemetry::with_emu_hint(i18n, &format!("{summary}\n\n{error}{}", mono_hint(i18n, &error)), &[&error])
                    });
                }
            }
            Err(error) => {
                set_drm_status(app, "error", move |i18n| {
                    let base = tr!(i18n, "emulator.drmRemoveError", message = i18n.localize_error(&error));
                    telemetry::with_emu_hint(i18n, &format!("{base}{}", mono_hint(i18n, &error)), &[&error])
                });
            }
        }
    });
}
