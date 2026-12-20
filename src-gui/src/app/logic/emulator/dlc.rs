use super::*;

pub(super) fn scan_for_dlc_merge(app: &mut App) {
    app.ui.hide("emu-dlc-merge-section");
    app.ui.hide("emu-dlc-merge-status");
    let Some(dir) = app.state.download_dir.clone().filter(|_| !app.state.emu_standalone) else { return };
    let app_id = current_app_id_for_emu(app);
    app.tasks.call("emu_scan_for_dlc_merge", json!({ "gameDir": dir, "appId": app_id }), |app, plan: Result<Value, String>| {
        let Ok(plan) = plan else { return };
        if plan["toMerge"].as_array().is_none_or(|list| list.is_empty()) {
            return;
        }
        let shown = plan.clone();
        app.state.emu.dlc_merge_plan = Some(plan);
        app.ui.show("emu-dlc-merge-section");
        app.ui.set_html_with(&app.i18n, "emu-dlc-merge-hint", move |i18n| render_merge_plan_hint(i18n, &shown));
        app.ui.set_disabled("btn-emu-merge-dlcs", false);
    });
}

fn role_label(i18n: &I18n, role: &str) -> String {
    let key = format!("depots.role_{role}");
    if i18n.has(&key) {
        i18n.t(&key).to_string()
    } else {
        role.to_string()
    }
}

fn render_merge_plan_hint(i18n: &I18n, plan: &Value) -> String {
    let main_id = str_of(plan, "mainDepotId");
    let main = match opt_str(plan, "mainLabel") {
        Some(label) => format!("{label} ({main_id})"),
        None => main_id,
    };
    let row = |d: &Value, skipped: bool| {
        let label = opt_str(d, "label").map(|l| format!("— {}", escape_html(&l))).unwrap_or_default();
        let role = str_of(d, "role");
        let (class, text) = if skipped {
            ("skipped".to_string(), format!("{} ({})", escape_html(&role_label(i18n, &role)), escape_html(i18n.t("emulator.dlcMergeSkippedTag"))))
        } else {
            (escape_html(&role), escape_html(&role_label(i18n, &role)))
        };
        format!(r#"<li><strong>{}</strong> {label} <span class="depot-role-pill depot-role-pill--{class}">{text}</span></li>"#, escape_html(&str_of(d, "depotId")))
    };
    let to_merge: String = plan["toMerge"].as_array().into_iter().flatten().map(|d| row(d, false)).collect();
    let skipped: String = plan["skipped"].as_array().into_iter().flatten().map(|d| row(d, true)).collect();
    let count = plan["toMerge"].as_array().map(Vec::len).unwrap_or(0);
    let intro = tr!(i18n, "emulator.dlcMergeHintDetail", count = count, main = escape_html(&main));
    let skipped_block =
        if skipped.is_empty() { String::new() } else { format!(r#"<p class="dd-path__hint">{}</p><ul class="emu-dlc-merge-list">{skipped}</ul>"#, i18n.t("emulator.dlcMergeSkippedNote")) };
    format!(r#"{intro}<ul class="emu-dlc-merge-list">{to_merge}</ul>{skipped_block}"#)
}

pub(super) fn perform_dlc_merge(app: &mut App) {
    let Some(plan) = app.state.emu.dlc_merge_plan.clone() else { return };
    app.ui.set_disabled("btn-emu-merge-dlcs", true);
    app.ui.set_text_with(&app.i18n, "btn-emu-merge-dlcs", |i18n| tr!(i18n, "emulator.dlcMergeBusy"));
    app.ui.show("emu-dlc-merge-status");
    app.ui.set_text_with(&app.i18n, "emu-dlc-merge-status", |i18n| tr!(i18n, "emulator.dlcMergeBusy"));
    let count = plan["dlcDepotDirs"].as_array().map(Vec::len).unwrap_or(0);
    let args = json!({ "mainDepotDir": plan["mainDepotDir"], "dlcDepotDirs": plan["dlcDepotDirs"] });
    app.tasks.call("emu_merge_dlc_depots", args, move |app, result: Result<Value, String>| match result {
        Ok(_) => {
            app.emit_event("dlc_merged", json!({ "ok": true, "depots": telemetry::count_bucket(count) }));
            app.state.emu.dlc_merge_plan = None;
            app.ui.set_text_with(&app.i18n, "emu-dlc-merge-status", move |i18n| tr!(i18n, "emulator.dlcMergeDone", count = count));
            app.ui.set_text_with(&app.i18n, "btn-emu-merge-dlcs", |i18n| tr!(i18n, "emulator.dlcMergeDoneShort"));
            let tasks = app.tasks.clone();
            app.tasks.spawn(async move {
                tasks.sleep(4000).await;
                tasks.post(|app| app.ui.hide("emu-dlc-merge-section"));
            });
        }
        Err(error) => {
            app.ui.set_text_with(&app.i18n, "emu-dlc-merge-status", move |i18n| tr!(i18n, "emulator.dlcMergeError", message = i18n.localize_error(&error)));
            app.ui.set_disabled("btn-emu-merge-dlcs", false);
            app.ui.set_text_with(&app.i18n, "btn-emu-merge-dlcs", |i18n| tr!(i18n, "emulator.dlcMergeButton"));
        }
    });
}
