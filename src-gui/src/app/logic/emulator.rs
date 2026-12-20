mod dlc;
mod drm;
mod game_data;
mod patch;

use dlc::{perform_dlc_merge, scan_for_dlc_merge};
pub use drm::scan_for_drm;
use drm::{apply_bypass_availability, copy_drm_log, remove_drm};
pub use game_data::{emu_controller_on, load_emu_controller_info, sync_emu_game_data_key};
use game_data::{
    choose_controller_file, init_emu_game_data, pick_emu_experimental_if_needed,
    render_emu_controller_state, run_game_data, save_setting, set_emu_game_media, toast_result,
    write_emu_controller, write_emu_game_data,
};
pub use patch::{
    apply_emu_replacement, refresh_emu_drm_restore, refresh_emu_patch_version, resolve_url,
    show_emu_download_confirm, show_emu_download_progress,
};
use patch::{
    cancel_emu_download, confirm_emu_download, confirm_emu_revert, decline_emu_download,
    restore_one_drm, save_emu_settings,
    show_emu_revert_confirm, update_emu_in_place,
};

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};

use super::emulator_extras as extras;
use super::emulator_settings as fields;
use super::util::{escape_html, format_bytes, opt_str, str_of};
use super::{history, progress, select, steps, telemetry, ui};
use crate::app::state::ParsedData;
use crate::app::tasks::Tasks;
use crate::app::App;
use crate::dom::{el, Dom};
use crate::platform::FileFilter;
use crate::style::selector::{CHECKED, HAS_CHECKED};
use crate::i18n::{no_text, shared, I18n, Localized, SharedText};
use crate::{t, tr};

pub const SECTIONS: [&str; 9] = ["files", "gamedata", "controller", "emulator", "saves", "profile", "network", "mods", "extras"];
const DOWNLOAD_CONFIRM: &str = "EMU_DOWNLOAD_CONFIRM_REQUIRED:";
const RELEASES: &str = "https://github.com/Detanup01/gbe_fork/releases/";

#[derive(Default)]
pub struct EmuState {
    pub scan: Vec<Value>,
    pub selected_files: BTreeSet<String>,
    pub selection_explicit: bool,
    pub edit_targets: Vec<Value>,
    pub patched_paths: HashSet<String>,
    pub settings_prefill_path: Option<String>,
    pub busy: bool,
    pub apply_complete: bool,
    pub allow_download: bool,
    pub prefer_local: bool,
    pub pending_download: Option<(Vec<Value>, String)>,
    pub lobby_retry: bool,
    pub download_listening: bool,
    pub download_tag: Option<String>,
    pub bypass_initial_state: bool,
    pub release_info: Option<Value>,
    pub drm_targets: Vec<Value>,
    pub drm_shown: Vec<Value>,
    pub drm_success: HashSet<usize>,
    pub drm_backups: Vec<Value>,
    pub dlc_merge_plan: Option<Value>,
    pub controller_info: Option<Value>,
    pub controller_checking: bool,
    pub controller_file: Option<String>,
    pub controller_variant_set: bool,
    pub patch_info: Option<Value>,
    pub settings_group: Option<&'static str>,
    pub reported_sections: HashSet<String>,
    pub search_timer: u64,
    pub copy_timer: u64,
    pub save_folder: Option<Value>,
    pub save_folders: Vec<Value>,
    pub achievements: Vec<Value>,
    pub overlay_assets: Value,
    pub system_fonts: Option<Vec<Value>>,
    pub fonts_loading: bool,
    pub mods: Vec<Value>,
    pub cold_dir: Option<String>,
    pub armed: HashMap<&'static str, u64>,
    pub pictures: HashMap<String, String>,
}

fn truthy(value: &Value) -> bool {
    !matches!(value, Value::Null | Value::Bool(false)) && value != "" && value != 0
}

fn paths_of(targets: &[Value]) -> Vec<String> {
    targets.iter().map(|t| str_of(t, "path")).filter(|p| !p.is_empty()).collect()
}

pub fn check_emulator_support(app: &mut App) {
    check_emulator_support_then(app, |_| {});
}

pub fn check_emulator_support_then(app: &mut App, then: impl FnOnce(&mut App) + Send + 'static) {
    app.state.emu.selection_explicit = false;
    let Some(dir) = app.state.download_dir.clone() else {
        app.state.emulator_available = false;
        return then(app);
    };
    app.tasks.call("emu_scan_game_dir", json!({ "gameDir": dir }), move |app, scanned: Result<Vec<Value>, String>| {
        app.state.emu.scan = scanned.unwrap_or_default();
        app.state.emu.selected_files.clear();
        app.state.emulator_available = !app.state.emu.scan.is_empty();
        update_next_button_text(app);
        then(app);
    });
}

pub fn update_next_button_text(app: &mut App) {
    let has_next = app.state.shortcut_supported || app.state.steam_library_supported || app.state.emulator_available;
    let key = if has_next { "common.next" } else { "emulator.goToHome" };
    app.ui.set_text_with(&app.i18n, "btn-next-step", move |i18n| tr!(i18n, key));
}

pub fn go_to_emulator_step(app: &mut App, prefill: bool) {
    app.state.emu.edit_targets.clear();
    app.state.emu.patched_paths.clear();
    app.state.emu.settings_prefill_path = None;
    app.state.emu.busy = false;
    app.state.emu.bypass_initial_state = false;
    hide_emu_already_patched_notice(app);
    apply_emu_settings_hint(app);
    if app.state.emu_edit_mode {
        set_emu_edit_mode(app, false);
    }
    app.state.emu.apply_complete = false;
    app.ui.set_text_with(&app.i18n, "btn-emu-apply", |i18n| tr!(i18n, "emulator.apply"));
    apply_emu_start_over_visibility(app);
    steps::go_to_step(app, 5);
    let enter = move |app: &mut App| {
        render_emu_file_list(app);
        update_emu_action_buttons(app);
        extras::reset_emu_extras_view(app);
        extras::refresh_emu_method(app);
        if prefill {
            let last = fields::load_last(app).unwrap_or_else(|| json!({}));
            fields::populate(app, &last);
        }
        apply_bypass_availability(app);
        scan_for_dlc_merge(app);
        scan_for_drm(app);
        load_emu_controller_info(app);
        refresh_emu_drm_restore(app);
        refresh_emu_denuvo(app);
        load_emu_release_info(app);
    };
    if app.state.emu.scan.is_empty() {
        check_emulator_support_then(app, enter);
    } else {
        enter(app);
    }
}

pub fn start_standalone(app: &mut App, game_dir: String, app_id: String, scanned: Vec<Value>) {
    let unpatched: Vec<String> = scanned.iter().filter(|f| !truthy(&f["is_patched"])).map(|f| str_of(f, "path")).collect();
    app.state.emu.selection_explicit = true;
    app.state.emu_standalone = true;
    app.state.download_dir = Some(game_dir);
    app.state.set_parsed(Some(ParsedData { main_app_id: app_id, ..Default::default() }));
    app.state.emu.scan = scanned.clone();
    app.state.emu.selected_files = unpatched.iter().cloned().collect();
    app.state.emulator_available = true;
    go_to_emulator_step(app, unpatched.len() == scanned.len());
    refresh_emu_patched_state(app, scanned);
    hydrate_emu_patched_context(app);
}

fn extract_depot_folder(path: &str) -> String {
    let normal = path.replace('\\', "/");
    let Some(index) = normal.find("/depots/") else { return String::new() };
    let rest = &normal[index + "/depots/".len()..];
    rest.split('/').next().unwrap_or("").to_string()
}

fn pick_default_emu_depot(files: &[Value]) -> Option<String> {
    let host_linux = cfg!(target_os = "linux");
    let mut groups: Vec<(String, Vec<&Value>)> = Vec::new();
    for file in files {
        let folder = extract_depot_folder(&str_of(file, "path"));
        let key = if folder.is_empty() { "__root__".to_string() } else { folder };
        match groups.iter_mut().find(|(name, _)| *name == key) {
            Some((_, group)) => group.push(file),
            None => groups.push((key, vec![file])),
        }
    }
    let mut best: Option<(i64, String)> = None;
    for (key, group) in groups {
        let mut score = group.len() as i64;
        if group.iter().any(|f| (f["platform"] == "linux") == host_linux) {
            score += 1000;
        }
        if group.iter().any(|f| f["arch"] == "x64") {
            score += 100;
        }
        if best.as_ref().is_none_or(|(top, _)| score > *top) {
            best = Some((score, key));
        }
    }
    best.map(|(_, key)| key)
}

fn apply_emu_settings_hint(app: &mut App) {
    let key = if !app.state.emu.edit_targets.is_empty() {
        "emulator.settingsHintPatched"
    } else if app.state.emu_standalone {
        "emulator.settingsHintStandalone"
    } else {
        "emulator.settingsHint"
    };
    app.ui.set_text_with(&app.i18n, "emu-settings-hint", move |i18n| tr!(i18n, key));
}

fn update_emu_patched_notice(app: &mut App) {
    let patched = app.state.emu.edit_targets.len();
    let total = app.state.emu.scan.len();
    if app.state.emu_edit_mode || patched == 0 {
        return hide_emu_already_patched_notice(app);
    }
    app.ui.set_text_with(&app.i18n, "emu-already-patched", move |i18n| if patched == total { tr!(i18n, "emulator.patchedNoticeAll") } else { tr!(i18n, "emulator.patchedNoticeSome", patched = patched, total = total) });
    app.ui.show("emu-already-patched");
}

fn hide_emu_already_patched_notice(app: &mut App) {
    app.ui.hide("emu-already-patched");
}

pub fn render_emu_file_list(app: &mut App) {
    let files = app.state.emu.scan.clone();
    if files.is_empty() {
        app.ui.show("emu-file-empty");
        app.state.emu.selected_files.clear();
        return update_emu_action_buttons(app);
    }
    app.ui.hide("emu-file-empty");
    if !app.state.emu.selection_explicit && app.state.emu.selected_files.is_empty() {
        let folders: HashSet<String> = files.iter().map(|f| extract_depot_folder(&str_of(f, "path"))).filter(|f| !f.is_empty()).collect();
        let default_depot = if folders.len() > 1 { pick_default_emu_depot(&files) } else { None };
        app.state.emu.selected_files = files
            .iter()
            .filter(|f| default_depot.as_ref().is_none_or(|depot| extract_depot_folder(&str_of(f, "path")) == *depot))
            .map(|f| str_of(f, "path"))
            .collect();
    }
    update_emu_action_buttons(app);
}

pub fn set_emu_busy(app: &mut App, on: bool) {
    app.state.emu.busy = on;
    update_emu_action_buttons(app);
}

pub fn update_emu_action_buttons(app: &mut App) {
    let selected = get_selected_emu_targets(app);
    let patched = app.state.emu.edit_targets.len();
    let busy = app.state.emu.busy;
    app.ui.set_hidden("btn-emu-apply", app.state.emu_edit_mode);
    app.ui.set_disabled("btn-emu-apply", busy || selected.is_empty());
    if !app.state.emu.apply_complete {
        let all_patched = !selected.is_empty() && selected.iter().all(|t| app.state.emu.patched_paths.contains(&str_of(t, "path")));
        let label = if all_patched { "emulator.reapply" } else { "emulator.apply" };
        app.ui.set_text_with(&app.i18n, "btn-emu-apply", move |i18n| tr!(i18n, label));
    }
    app.ui.set_hidden("btn-emu-save-settings", patched == 0);
    app.ui.set_disabled("btn-emu-save-settings", busy || app.state.emu.settings_prefill_path.is_none());
    let primary = app.state.emu_edit_mode || selected.is_empty();
    app.ui.set_class("btn-emu-save-settings", "btn--primary", primary);
    app.ui.set_class("btn-emu-save-settings", "btn--outline", !primary);
    app.ui.set_hidden("btn-emu-revert", patched == 0);
    app.ui.set_disabled("btn-emu-revert", busy);
    update_emu_overview(app);
}

pub fn select_emu_tab(app: &mut App, section: &str) {
    for name in SECTIONS {
        app.ui.set_class(&format!("emu-tab-{name}"), "is-active", name == section);
        app.ui.set_class(&format!("emu-panel-{name}"), "is-active", name == section);
    }
    extras::refresh_emu_extra_tab(app, section);
}

pub fn set_emu_badge(app: &mut App, section: &str, text: &str, tone: &str) {
    let text = text.to_string();
    set_emu_badge_with(app, section, move |_| text.clone(), tone);
}

fn set_emu_badge_with(app: &mut App, section: &str, text: impl Fn(&I18n) -> String + 'static, tone: &str) {
    let key = format!("emu-badge-{section}");
    app.ui.set_text_with(&app.i18n, &key, text);
    let empty = app.ui.text(&key).is_none_or(str::is_empty);
    app.ui.set_hidden(&key, empty);
    app.ui.set_class(&key, "emu-nav__badge--on", tone == "on");
    app.ui.set_class(&key, "emu-nav__badge--warn", tone == "warn");
}

pub fn update_emu_overview(app: &mut App) {
    let total = app.state.emu.scan.len();
    let selected = get_selected_emu_targets(app).len();
    let drm_visible = !app.ui.hidden("emu-drm-section");
    let drm_done = drm_visible && app.ui.has_class("emu-drm-section", "emu-drm-section--done");
    let drm_shown = drm_visible && !drm_done;
    let merge_shown = !app.ui.hidden("emu-dlc-merge-section");
    let game_data_on = app.ui.checked("emu-gamedata-toggle");
    let bypass_on = app.ui.checked("emu-bypass-toggle");
    let controller_on = emu_controller_on(app);
    let variant = selected_emu_variant(app);
    let custom = fields::custom_count(app);
    let on_off = |on: bool| move |i18n: &I18n| tr!(i18n, if on { "emulator.summary.on" } else { "emulator.summary.off" });

    let files = if drm_shown { "!".to_string() } else if total > 0 { format!("{selected}/{total}") } else { String::new() };
    set_emu_badge(app, "files", &files, if drm_shown { "warn" } else { "" });
    set_emu_badge_with(app, "gamedata", on_off(game_data_on), if game_data_on { "on" } else { "" });
    set_emu_badge_with(app, "controller", on_off(controller_on), if controller_on { "on" } else { "" });
    set_emu_badge(app, "emulator", &if custom > 0 { custom.to_string() } else { String::new() }, "");
    if merge_shown {
        set_emu_badge(app, "extras", "!", "warn");
    } else if bypass_on {
        set_emu_badge_with(app, "extras", on_off(true), "on");
    } else {
        set_emu_badge(app, "extras", "", "");
    }

    let game_name = app.state.game_name.clone();
    app.ui.set_html_with(&app.i18n, "emu-summary", move |i18n| {
        let mut chips = String::new();
        let mut chip = |text: String, tone: &str| {
            let class = if tone.is_empty() { String::new() } else { format!(" emu-summary__chip--{tone}") };
            chips.push_str(&format!(r#"<span class="emu-summary__chip{class}">{text}</span>"#));
        };
        if let Some(name) = &game_name {
            chip(format!("<strong>{}</strong>", escape_html(name)), "");
        }
        if total > 0 {
            chip(escape_html(&tr!(i18n, "emulator.summary.files", selected = selected, total = total)), "");
        }
        chip(escape_html(i18n.t(if variant == "experimental" { "emulator.variantExperimental" } else { "emulator.variantRegular" })), "");
        chip(escape_html(i18n.t("emulator.tabs.gameData")), if game_data_on { "on" } else { "off" });
        chip(escape_html(i18n.t("emulator.summary.controller")), if controller_on { "on" } else { "off" });
        if bypass_on {
            chip(escape_html(i18n.t("emulator.bypassLabel")), "on");
        }
        if custom > 0 {
            chip(escape_html(&tr!(i18n, "emulator.summary.custom", count = custom)), "");
        }
        if drm_shown {
            chip(escape_html(i18n.t("emulator.drmTitle")), "warn");
        }
        if drm_done {
            chip(escape_html(i18n.t("emulator.drmDoneTitle")), "on");
        }
        if merge_shown {
            chip(escape_html(i18n.t("emulator.dlcMergeLabel")), "warn");
        }
        chips
    });
}

fn report_emu_section(app: &mut App, section: &str) {
    if app.state.emu.reported_sections.insert(section.to_string()) {
        app.emit_event("emu_section_viewed", json!({ "section": section }));
    }
}

pub fn refresh_emu_patched_state(app: &mut App, scanned: Vec<Value>) {
    app.state.emu.edit_targets = scanned.iter().filter(|f| truthy(&f["is_patched"])).cloned().collect();
    app.state.emu.patched_paths = app.state.emu.edit_targets.iter().map(|f| str_of(f, "path")).collect();
    app.state.emu.scan = scanned;
}

pub fn hydrate_emu_patched_context(app: &mut App) {
    hydrate_then(app, |_| {});
}

fn finish_hydrate(app: &mut App) {
    apply_emu_settings_hint(app);
    update_emu_patched_notice(app);
    render_emu_file_list(app);
}

fn hydrate_then(app: &mut App, then: impl FnOnce(&mut App) + Send + 'static) {
    let Some(first) = app.state.emu.edit_targets.first().map(|t| str_of(t, "path")) else {
        app.state.emu.settings_prefill_path = None;
        app.state.emu.bypass_initial_state = false;
        if !app.ui.disabled("emu-bypass-toggle") {
            app.ui.set_checked("emu-bypass-toggle", false);
        }
        finish_hydrate(app);
        return then(app);
    };
    let targets = paths_of(&app.state.emu.edit_targets);
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        let initial = tasks.invoke::<Value>("emu_read_emu_settings", json!({ "targetPath": first })).await;
        let installed = tasks.invoke::<bool>("steam_api_bypass_status", json!({ "targets": targets })).await.unwrap_or(false);
        tasks.post(move |app| {
            match initial {
                Ok(initial) => {
                    fields::populate(app, &initial);
                    app.state.emu.settings_prefill_path = Some(first);
                }
                Err(error) => {
                    app.state.emu.settings_prefill_path = None;
                    set_emu_apply_status(app, "error", move |i18n| tr!(i18n, "emulator.settingsReadError", message = i18n.localize_error(&error)), None);
                }
            }
            app.state.emu.bypass_initial_state = installed;
            if !app.ui.disabled("emu-bypass-toggle") {
                app.ui.set_checked("emu-bypass-toggle", installed);
            }
            finish_hydrate(app);
            then(app);
        });
    });
}

async fn refresh_emu_scan_in_place(tasks: &Tasks) {
    let Some(Some(dir)) = tasks.ask(|app| app.state.download_dir.clone()).await else { return };
    let Ok(scanned) = tasks.invoke::<Vec<Value>>("emu_scan_game_dir", json!({ "gameDir": dir })).await else { return };
    tasks
        .ask(move |app| {
            refresh_emu_patched_state(app, scanned);
            app.state.emu.settings_prefill_path = app.state.emu.edit_targets.first().map(|t| str_of(t, "path"));
            finish_hydrate(app);
        })
        .await;
}

pub fn get_selected_emu_targets(app: &App) -> Vec<Value> {
    let emu = &app.state.emu;
    if !emu.selection_explicit && emu.selected_files.is_empty() {
        return emu.scan.clone();
    }
    emu.scan.iter().filter(|f| emu.selected_files.contains(&str_of(f, "path"))).cloned().collect()
}

pub fn relativize_emu_path(app: &App, path: &str) -> String {
    match app.state.download_dir.as_deref().and_then(|dir| path.strip_prefix(dir)) {
        Some(rest) => rest.trim_start_matches(['\\', '/']).to_string(),
        None => path.to_string(),
    }
}

fn load_emu_release_info(app: &mut App) {
    app.ui.remove_class("emu-release-status", "emu-release-status--ready");
    app.ui.add_class("emu-release-status", "emu-release-status--busy");
    app.ui.set_text_with(&app.i18n, "emu-release-status", |i18n| tr!(i18n, "emulator.releaseLoading"));
    app.tasks.call("emu_release_info", Value::Null, |app, info: Result<Value, String>| {
        app.ui.remove_class("emu-release-status", "emu-release-status--busy");
        match info {
            Ok(info) => {
                app.ui.add_class("emu-release-status", "emu-release-status--ready");
                let (tag, local) = (str_of(&info, "tag"), str_of(&info, "local_tag"));
                app.ui.set_text_with(&app.i18n, "emu-release-status", move |i18n| {
                    if !local.is_empty() && local != tag {
                        tr!(i18n, "emulator.releaseNewer", tag = tag, local = local)
                    } else {
                        tr!(i18n, "emulator.releaseReady", tag = tag)
                    }
                });
                app.state.emu.release_info = Some(info);
                refresh_emu_patch_version(app);
            }
            Err(error) => {
                app.ui.remove_class("emu-release-status", "emu-release-status--ready");
                app.ui.set_text_with(&app.i18n, "emu-release-status", move |i18n| i18n.localize_error(&error));
            }
        }
    });
}

pub fn current_app_id_for_emu(app: &App) -> String {
    app.state.parsed_data.as_ref().map(|d| d.main_app_id.clone()).filter(|id| !id.is_empty()).or_else(|| app.state.search_app_id.map(|id| id.to_string())).unwrap_or_default()
}

pub fn selected_emu_variant(app: &App) -> &'static str {
    if app.ui.checked("emu-variant-experimental") {
        "experimental"
    } else {
        "regular"
    }
}

fn set_variant(app: &mut App, variant: &str) {
    let experimental = variant == "experimental";
    if app.ui.checked("emu-variant-experimental") != experimental || app.ui.checked("emu-variant-regular") == experimental {
        app.ui.set_checked("emu-variant-experimental", experimental);
        app.ui.set_checked("emu-variant-regular", !experimental);
        render_emu_controller_state(app);
    }
}

async fn sync_emu_bypass(tasks: &Tasks, targets: Vec<Value>) -> SharedText {
    let Some(Some((want, initial))) = tasks.ask(|app| (!app.ui.disabled("emu-bypass-toggle")).then(|| (app.ui.checked("emu-bypass-toggle"), app.state.emu.bypass_initial_state))).await else {
        return no_text();
    };
    if want == initial {
        return no_text();
    }
    let (ok, message, event) = if want {
        let windows: Vec<Value> = targets.iter().filter(|t| t["platform"] == "windows").cloned().collect();
        if windows.is_empty() {
            (true, String::new(), None)
        } else {
            match tasks.invoke::<Vec<Value>>("steam_api_bypass_apply", json!({ "targets": windows })).await {
                Ok(results) => {
                    let success = results.iter().filter(|r| truthy(&r["success"])).count();
                    let failed = results.len() - success;
                    let event = json!({ "action": "apply", "ok": failed == 0, "targets": telemetry::count_bucket(results.len()) });
                    let detail = results.iter().find(|r| !truthy(&r["success"])).and_then(|r| opt_str(r, "error")).map(|e| format!("\n{e}")).unwrap_or_default();
                    (failed == 0, format!("{success}|{failed}|{detail}"), Some(event))
                }
                Err(error) => (false, format!("!{error}"), None),
            }
        }
    } else {
        match tasks.invoke_raw("steam_api_bypass_revert", json!({ "targets": paths_of(&targets) })).await {
            Ok(_) => (true, String::new(), Some(json!({ "action": "revert", "ok": true }))),
            Err(error) => (false, format!("!{error}"), None),
        }
    };
    tasks
        .ask(move |app| {
            if let Some(event) = event {
                app.emit_event("api_bypass", event);
            }
            if ok {
                app.state.emu.bypass_initial_state = want;
            }
        })
        .await;
    shared(move |i18n| bypass_note(i18n, &message))
}

fn bypass_note(i18n: &I18n, message: &str) -> String {
    if let Some(error) = message.strip_prefix('!') {
        return tr!(i18n, "emulator.bypassError", message = i18n.localize_error(error));
    }
    let mut parts = message.splitn(3, '|');
    match (parts.next().and_then(|v| v.parse::<usize>().ok()), parts.next().and_then(|v| v.parse::<usize>().ok())) {
        (Some(success), Some(0)) => tr!(i18n, "emulator.bypassSuccess", count = success),
        (Some(success), Some(failed)) => format!("{}{}", tr!(i18n, "emulator.bypassPartial", success = success, failed = failed), parts.next().unwrap_or("")),
        _ => String::new(),
    }
}

fn apply_emu_start_over_visibility(app: &mut App) {
    let hidden = app.state.emu_edit_mode || app.state.emu_standalone;
    app.ui.set_hidden("btn-emu-start-over", hidden);
}

fn refresh_emu_denuvo(app: &mut App) {
    app.ui.hide("emu-denuvo-note");
    let app_id = current_app_id_for_emu(app);
    if app_id.is_empty() {
        return;
    }
    let asked = app_id.clone();
    app.tasks.call("get_steam_app_info", json!({ "appId": app_id }), move |app, info: Result<Value, String>| {
        let denuvo = info.is_ok_and(|info| truthy(&info["denuvo"]));
        if current_app_id_for_emu(app) != asked {
            return;
        }
        app.ui.set_hidden("emu-denuvo-note", !denuvo);
        if denuvo {
            select::report_denuvo(app, "emulator", &asked);
        }
    });
}

pub fn set_emu_edit_mode(app: &mut App, on: bool) {
    app.state.emu_edit_mode = on;
    app.ui.set_hidden("emu-release-status", on);
    if on {
        app.ui.hide("emu-drm-section");
    }
    apply_emu_start_over_visibility(app);
    let (title, description, home) = if on {
        ("emulator.editTitle", "emulator.editDescription", "emulator.backToHome")
    } else {
        ("emulator.title", "emulator.description", "emulator.goToHome")
    };
    app.ui.set_text_with(&app.i18n, "emu-header", move |i18n| tr!(i18n, title));
    app.ui.set_text_with(&app.i18n, "emu-description", move |i18n| tr!(i18n, description));
    app.ui.set_text_with(&app.i18n, "btn-emu-new", move |i18n| tr!(i18n, home));
    update_emu_action_buttons(app);
}

pub fn open_emu_edit_from_history(app: &mut App, entry: Value) {
    let Some(dir) = opt_str(&entry, "download_dir") else { return };
    app.state.emu_standalone = false;
    app.state.download_dir = Some(dir.clone());
    app.state.game_name = opt_str(&entry, "game_name");
    app.state.header_image = opt_str(&entry, "header_image");
    let app_id = str_of(&entry, "app_id");
    match app.state.parsed_data.as_mut() {
        Some(data) => data.main_app_id = app_id,
        None => app.state.set_parsed(Some(ParsedData { main_app_id: app_id, ..Default::default() })),
    }
    app.tasks.call("emu_scan_game_dir", json!({ "gameDir": dir }), |app, scanned: Result<Vec<Value>, String>| {
        let Ok(scanned) = scanned else { return history::show_folder_missing(app) };
        let patched: Vec<Value> = scanned.into_iter().filter(|f| truthy(&f["is_patched"])).collect();
        if patched.is_empty() {
            return history::show_history_banner(app, |i18n| i18n.t("emulator.editNoPatches").to_string(), 6000, "error");
        }
        app.state.emulator_available = true;
        app.state.emu.apply_complete = false;
        app.state.emu.selection_explicit = true;
        app.state.emu.selected_files.clear();
        history::close_history(app);
        refresh_emu_patched_state(app, patched);
        hide_emu_already_patched_notice(app);
        set_emu_edit_mode(app, true);
        steps::go_to_step(app, 5);
        app.ui.hide("emu-apply-status");
        hydrate_then(app, |app| {
            load_emu_controller_info(app);
            refresh_emu_drm_restore(app);
            extras::reset_emu_extras_view(app);
            extras::refresh_emu_method(app);
            refresh_emu_denuvo(app);
            load_emu_release_info(app);
        });
    });
}

pub fn set_emu_apply_status(app: &mut App, kind: &str, text: impl Fn(&I18n) -> String + 'static, details: Option<Localized>) {
    let mut classes: Vec<&'static str> = vec!["completion-message"];
    match kind {
        "success" => classes.push("completion-message--success"),
        "error" => classes.push("completion-message--error"),
        _ => {}
    }
    let details = details.filter(|details| !details(&app.i18n).is_empty());
    if details.is_some() {
        classes.push("completion-message--details");
    }
    app.ui.set_classes("emu-apply-status", &classes);
    app.ui.set_text_with(&app.i18n, "emu-apply-status", move |i18n| match &details {
        Some(details) => format!("{}\n\n{}", text(i18n), details(i18n)),
        None => text(i18n),
    });
}

fn emu_file_label(path: &str) -> String {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    if parts.is_empty() {
        return path.to_string();
    }
    parts[parts.len().saturating_sub(2)..].join("/")
}

pub fn reset_state(app: &mut App) {
    let emu = &mut app.state.emu;
    emu.scan.clear();
    emu.selected_files.clear();
    emu.edit_targets.clear();
    emu.patched_paths.clear();
    emu.settings_prefill_path = None;
    emu.busy = false;
    emu.apply_complete = false;
    emu.selection_explicit = false;
    emu.bypass_initial_state = false;
    emu.drm_targets.clear();
    app.state.emu_standalone = false;
    app.ui.hide("emu-drm-section");
    app.ui.hide("emu-drm-status-wrap");
    app.ui.set_checked("emu-bypass-toggle", false);
    set_emu_edit_mode(app, false);
    app.ui.hide("emu-apply-status");
    fields::populate(app, &Value::Null);
}

pub fn init(app: &mut App) {
    init_emu_game_data(app);
    render_emu_controller_state(app);
}

pub fn event(app: &mut App, channel: &str, payload: &Value) -> bool {
    if channel == "emu-download-progress" {
        show_emu_download_progress(app, payload);
        return true;
    }
    false
}

pub fn click(app: &mut App, id: &str) -> bool {
    match id {
        "btn-emu-apply" => apply_emu_replacement(app),
        "btn-emu-save-settings" => save_emu_settings(app),
        "btn-emu-merge-dlcs" => perform_dlc_merge(app),
        "btn-emu-drm-remove" => remove_drm(app),
        "btn-emu-drm-copy" => copy_drm_log(app),
        "btn-emu-new" => progress::reset_app(app),
        "btn-emu-start-over" => steps::go_to_step(app, 2),
        "btn-emu-revert" => show_emu_revert_confirm(app),
        "btn-emu-revert-yes" => confirm_emu_revert(app),
        "btn-emu-revert-no" | "emu-revert-modal>modal__backdrop" => app.ui.hide("emu-revert-modal"),
        "btn-emu-download-yes" => confirm_emu_download(app),
        "btn-emu-download-no" => decline_emu_download(app),
        "emu-download-modal>modal__backdrop" => cancel_emu_download(app),
        "btn-emu-update-gbe" => update_emu_in_place(app),
        "btn-av-retry" => {
            set_emu_apply_status(app, "busy", |i18n| tr!(i18n, "emulator.applying"), None);
            apply_emu_replacement(app);
        }
        "btn-emu-webapi-save" => {
            let key = app.ui.value("emu-webapi-key").trim().to_string();
            let tasks = app.tasks.clone();
            app.tasks.spawn(async move {
                let result = save_setting(&tasks, "steam_web_api_key", key).await;
                tasks.post(move |app| toast_result(app, result, Some("emulator.gameData.keySaved")));
            });
        }
        "btn-emu-gamedata" => run_game_data(app),
        "btn-emu-controller-file" => choose_controller_file(app),
        "btn-emu-controller-clear" => {
            app.state.emu.controller_file = None;
            render_emu_controller_state(app);
        }
        _ => {
            if let Some(section) = id.strip_prefix("emu-tab-") {
                select_emu_tab(app, section);
                report_emu_section(app, section);
            } else if let Some(value) = id.strip_prefix("emu-gamedata-media:") {
                set_emu_game_media(app, value);
                let value = value.to_string();
                let tasks = app.tasks.clone();
                app.tasks.spawn(async move {
                    let result = save_setting(&tasks, "game_data_media", value).await;
                    tasks.post(move |app| toast_result(app, result, None));
                });
            } else if let Some(path) = id.strip_prefix("drm-restore:") {
                restore_one_drm(app, path.to_string());
            } else {
                return fields::click(app, id) || extras::click(app, id);
            }
        }
    }
    true
}

pub fn changed(app: &mut App, id: &str) -> bool {
    match id {
        "emu-gamedata-toggle" => {
            let on = app.ui.checked(id);
            app.ui.set_class("emu-gamedata-section", "is-off", !on);
            app.store.set("emuGameData", if on { "1" } else { "0" });
        }
        "emu-controller-toggle" => {
            if app.ui.checked(id) {
                pick_emu_experimental_if_needed(app);
            }
            render_emu_controller_state(app);
        }
        "emu-variant-regular" | "emu-variant-experimental" => render_emu_controller_state(app),
        "emu-bypass-toggle" => {}
        _ => return fields::changed(app, id) || extras::changed(app, id),
    }
    true
}

pub fn input(app: &mut App, id: &str) -> bool {
    matches!(id, "emu-webapi-key" | "emu-controller-file") || fields::input(app, id) || extras::input(app, id)
}

fn fill_file_list(app: &mut App, dom: &mut Dom<'_>) {
    let files = app.state.emu.scan.clone();
    let mut toggled: Option<String> = None;
    for file in &files {
        let path = str_of(file, "path");
        let loader = opt_str(file, "loader");
        let shown = match &loader {
            Some(exe) => t!(app, "emulator.method.loaderRow", exe = relativize_emu_path(app, exe)),
            None => relativize_emu_path(app, &path),
        };
        let linux = file["platform"] == "linux";
        let mut tags = format!(
            r#"<span class="emu-file-tag {}">{}</span><span class="emu-file-tag">{}</span>"#,
            if linux { "emu-file-tag--linux" } else { "emu-file-tag--windows" },
            escape_html(app.i18n.t(if linux { "emulator.platformLinux" } else { "emulator.platformWindows" })),
            escape_html(app.i18n.t(if file["arch"] == "x64" { "emulator.archX64" } else { "emulator.archX32" })),
        );
        if loader.is_some() {
            tags.push_str(&format!(r#"<span class="emu-file-tag">{}</span>"#, escape_html(app.i18n.t("emulator.method.coldclient"))));
        }
        if app.state.emu.patched_paths.contains(&path) {
            tags.push_str(&format!(r#"<span class="emu-file-tag emu-file-tag--patched">{}</span>"#, escape_html(app.i18n.t("emulator.patchedBadge"))));
        }
        let markup = format!(r#"<span class="emu-file-item__path" title="{}">{}</span><span class="emu-file-item__tags">{tags}</span>"#, escape_html(&path), escape_html(&shown));
        let checked = app.state.emu.selected_files.contains(&path);
        let clicked = dom
            .button(el("label.emu-file-item").state(HAS_CHECKED, checked).key(&path), |dom| {
                dom.empty(el("input.emu-file-item__check[type=checkbox]").state(CHECKED, checked));
                dom.markup(&markup);
            })
            .clicked();
        if clicked {
            toggled = Some(path);
        }
    }
    if let Some(path) = toggled {
        app.state.emu.selection_explicit = true;
        if !app.state.emu.selected_files.remove(&path) {
            app.state.emu.selected_files.insert(path);
        }
        update_emu_action_buttons(app);
    }
}

pub fn fill(app: &mut App, id: &'static str, dom: &mut Dom<'_>) -> bool {
    let markup: String = match id {
        "emu-file-list" => {
            fill_file_list(app, dom);
            return true;
        }
        "emu-drm-list" => app
            .state
            .emu
            .drm_shown
            .iter()
            .enumerate()
            .map(|(index, target)| {
                let path = str_of(target, "path");
                format!(
                    r#"<div class="emu-drm-item{}"><span class="emu-drm-item__path" title="{}">{}</span><span class="emu-drm-item__size">{}</span></div>"#,
                    if app.state.emu.drm_success.contains(&index) { " emu-drm-item--success" } else { "" },
                    escape_html(&path),
                    escape_html(&relativize_emu_path(app, &path)),
                    escape_html(&target["size_bytes"].as_f64().and_then(format_bytes).unwrap_or_default()),
                )
            })
            .collect(),
        "emu-drm-restore-list" => app
            .state
            .emu
            .drm_backups
            .iter()
            .map(|backup| {
                let path = str_of(backup, "path");
                format!(
                    r#"<div class="emu-drm-restore__row"><span class="emu-drm-restore__path">{}</span><button class="btn btn--small btn--outline" data-click="drm-restore:{}">{}</button></div>"#,
                    escape_html(&relativize_emu_path(app, &path)),
                    escape_html(&path),
                    escape_html(app.i18n.t("emulator.drmRestore.restore")),
                )
            })
            .collect(),
        _ => return fields::fill(app, id, dom) || extras::fill(app, id, dom),
    };
    if let Some(action) = dom.markup(markup) {
        app.click(&action);
    }
    true
}

pub fn frame(app: &mut App, _ctx: &egui::Context) {
    if app.state.current_step == 5 {
        update_emu_overview(app);
    }
}

#[cfg(test)]
mod tests {
    use super::patch::{emu_settings_dir_of, parse_emu_download_confirm};
    use super::*;

    #[test]
    fn reads_paths_and_download_requests() {
        assert_eq!(extract_depot_folder("C:\\dl\\depots\\481\\bin\\steam_api.dll"), "481");
        assert_eq!(extract_depot_folder("/dl/game/steam_api.dll"), "");
        assert_eq!(emu_file_label("/a/b/c/steam_api64.dll"), "c/steam_api64.dll");
        assert_eq!(emu_settings_dir_of("/a/b/steam_api.dll"), "/a/b");
        let info = parse_emu_download_confirm(r#"EMU_DOWNLOAD_CONFIRM_REQUIRED:{"tag":"v1","platforms":[{"platform":"windows","size":10}]}"#).expect("confirm");
        assert_eq!(info["tag"], "v1");
        assert!(parse_emu_download_confirm("other error").is_none());
        let files = vec![json!({ "path": "/d/depots/1/a.dll", "platform": "windows", "arch": "x64" }), json!({ "path": "/d/depots/2/b.so", "platform": "linux", "arch": "x64" })];
        assert_eq!(pick_default_emu_depot(&files).as_deref(), Some(if cfg!(target_os = "linux") { "2" } else { "1" }));
    }
}
