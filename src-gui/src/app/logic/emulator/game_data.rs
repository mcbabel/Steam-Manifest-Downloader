use super::*;

pub fn sync_emu_game_data_key(app: &mut App) {
    app.tasks.call("get_settings", Value::Null, |app, settings: Result<Value, String>| {
        let Ok(settings) = settings else { return };
        app.ui.set_value("emu-webapi-key", str_of(&settings, "steam_web_api_key"));
        let media = opt_str(&settings, "game_data_media").unwrap_or_else(|| "off".to_string());
        set_emu_game_media(app, &media);
    });
}

pub(super) async fn save_setting(tasks: &Tasks, key: &'static str, value: String) -> Result<(), String> {
    let mut settings = tasks.invoke::<Value>("get_settings", Value::Null).await?;
    let current = match &settings[key] {
        Value::String(text) => text.clone(),
        _ if key == "game_data_media" => "off".to_string(),
        _ => String::new(),
    };
    if current == value {
        return Ok(());
    }
    settings[key] = json!(value);
    tasks.invoke_raw("save_settings", json!({ "settings": settings })).await?;
    tasks.invoke_raw("emit_telemetry_event", json!({ "kind": "settings_saved", "props": { "keys": [key], "from": "emulator" } })).await.ok();
    Ok(())
}

fn set_emu_game_data_status(app: &mut App, kind: &str, text: impl Fn(&I18n) -> String + 'static) {
    app.ui.set_text_with(&app.i18n, "emu-gamedata-status", text);
    let empty = app.ui.text("emu-gamedata-status").is_none_or(str::is_empty);
    app.ui.set_hidden("emu-gamedata-status", empty);
    app.ui.set_class("emu-gamedata-status", "dd-path__hint--error", kind == "error");
}

fn game_data_summary(i18n: &I18n, r: &Value) -> String {
    let count = |key: &str| r[key].as_u64().unwrap_or(0);
    let label = |key: &str, n: u64| i18n.tp(&format!("emulator.gameData.{key}"), &[("count", &n)]);
    let mut parts = Vec::new();
    for (field, key) in [("languages", "languages"), ("depots", "depots"), ("branches", "branches")] {
        if count(field) > 0 {
            parts.push(label(key, count(field)));
        }
    }
    if count("achievements") > 0 {
        let (n, languages, icons) = (count("achievements"), count("achievement_languages"), count("icons"));
        parts.push(if languages > 1 {
            i18n.tp("emulator.gameData.achievementLanguages", &[("count", &n), ("languages", &languages), ("icons", &icons)])
        } else {
            i18n.tp("emulator.gameData.achievements", &[("count", &n), ("icons", &icons)])
        });
    }
    for (field, key) in [("stats", "stats"), ("leaderboards", "leaderboards"), ("items", "items"), ("cloud_dirs", "cloud"), ("watcher_schemas", "watcher"), ("media_files", "mediaFiles")] {
        if count(field) > 0 {
            parts.push(label(key, count(field)));
        }
    }
    let mut lines = vec![if parts.is_empty() { i18n.t("emulator.gameData.nothing").to_string() } else { i18n.tp("emulator.gameData.written", &[("list", &parts.join(", "))]) }];
    for note in r["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(i18n.t(&format!("emulator.{note}")).to_string());
    }
    lines.join("\n")
}

pub(super) async fn write_emu_game_data(tasks: &Tasks, targets: Vec<Value>, app_id: String, language: Option<String>) -> SharedText {
    let paths = paths_of(&targets);
    if paths.is_empty() || app_id.is_empty() {
        return no_text();
    }
    tasks
        .ask(|app| {
            set_emu_game_data_status(app, "busy", |i18n| tr!(i18n, "emulator.gameData.busy"));
        })
        .await;
    let result = tasks.invoke::<Value>("emu_generate_game_data", json!({ "targets": paths, "appId": app_id, "language": language })).await;
    tasks
        .ask(move |app| match result {
            Ok(r) => {
                let bucket = |key: &str| telemetry::count_bucket(r[key].as_u64().unwrap_or(0) as usize);
                let notes: Vec<String> = r["notes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|n| n.replace("gameData.", "")).collect();
                let achievements = r["achievements"].as_u64().unwrap_or(0);
                app.emit_event(
                    "game_data_written",
                    json!({
                        "source": r["source"],
                        "achievements": bucket("achievements"),
                        "achievement_languages": bucket("achievement_languages"),
                        "stats": bucket("stats"),
                        "languages": bucket("languages"),
                        "depots": bucket("depots"),
                        "branches": bucket("branches"),
                        "leaderboards": bucket("leaderboards"),
                        "items": bucket("items"),
                        "cloud_dirs": bucket("cloud_dirs"),
                        "watcher": r["watcher_schemas"].as_u64().unwrap_or(0) > 0,
                        "media": current_emu_game_media(app),
                        "icons": (achievements > 0).then(|| r["icons"].as_u64().unwrap_or(0) >= achievements),
                        "notes": if notes.is_empty() { vec!["none".to_string()] } else { notes },
                    }),
                );
                let ok = achievements > 0 || r["languages"].as_u64().unwrap_or(0) > 0;
                let text = shared(move |i18n| game_data_summary(i18n, &r));
                let shown = text.clone();
                set_emu_game_data_status(app, if ok { "ok" } else { "error" }, move |i18n| shown(i18n));
                text
            }
            Err(error) => {
                telemetry::report_error(app, "game_data", Some(&error), None);
                let text = shared(move |i18n| tr!(i18n, "emulator.gameData.failed", message = i18n.localize_error(&error)));
                let shown = text.clone();
                set_emu_game_data_status(app, "error", move |i18n| shown(i18n));
                text
            }
        })
        .await
        .unwrap_or_else(no_text)
}

fn current_emu_game_media(app: &App) -> &'static str {
    ["images", "all"].into_iter().find(|value| app.ui.has_class(&format!("emu-gamedata-media-{value}"), "is-active")).unwrap_or("off")
}

pub(super) fn set_emu_game_media(app: &mut App, value: &str) {
    for option in ["off", "images", "all"] {
        app.ui.set_class(&format!("emu-gamedata-media-{option}"), "is-active", option == value);
    }
}

pub(super) fn init_emu_game_data(app: &mut App) {
    if app.store.get("emuGameData").as_deref() == Some("0") {
        app.ui.set_checked("emu-gamedata-toggle", false);
    }
    let off = !app.ui.checked("emu-gamedata-toggle");
    app.ui.set_class("emu-gamedata-section", "is-off", off);
}

pub(super) fn toast_result(app: &mut App, result: Result<(), String>, success_key: Option<&str>) {
    match result {
        Ok(()) => {
            if let Some(key) = success_key {
                let text = t!(app, key);
                ui::show_toast(app, text, "success", 4000);
            }
        }
        Err(error) => {
            let text = app.i18n.localize_error(&error);
            ui::show_toast(app, text, "error", 4000);
        }
    }
}

pub(super) fn run_game_data(app: &mut App) {
    let targets = get_selected_emu_targets(app);
    let app_id = current_app_id_for_emu(app);
    if targets.is_empty() || app_id.is_empty() {
        return set_emu_game_data_status(app, "error", |i18n| tr!(i18n, "emulator.applyNoSelection"));
    }
    let key = app.ui.value("emu-webapi-key").trim().to_string();
    let language = fields::gather(app).and_then(|g| opt_str(&g, "language"));
    app.ui.set_disabled("btn-emu-gamedata", true);
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        if !key.is_empty() {
            let _ = save_setting(&tasks, "steam_web_api_key", key).await;
        }
        write_emu_game_data(&tasks, targets, app_id, language).await;
        tasks.post(|app| app.ui.set_disabled("btn-emu-gamedata", false));
    });
}

fn emu_has_windows_targets(app: &App) -> bool {
    app.state.emu.scan.iter().any(|f| str_of(f, "path").to_lowercase().ends_with(".dll"))
}

pub fn emu_controller_on(app: &App) -> bool {
    app.ui.checked("emu-controller-toggle")
}

fn emu_controller_needs_experimental(app: &App) -> bool {
    if !emu_controller_on(app) || !emu_has_windows_targets(app) {
        return false;
    }
    app.state.emu.controller_file.is_some() || app.state.emu.controller_info.as_ref().is_none_or(|info| truthy(&info["layout"]))
}

pub(super) fn render_emu_controller_state(app: &mut App) {
    let on = emu_controller_on(app);
    app.ui.set_class("emu-controller-section", "is-off", !on);
    let key = match &app.state.emu.controller_info {
        _ if app.state.emu.controller_checking => "checking",
        Some(info) if truthy(&info["layout"]) => "statusLayout",
        Some(info) if matches!(info["support"].as_str(), Some("full" | "partial")) => "statusSupport",
        Some(_) => "statusNone",
        None => "statusUnknown",
    };
    let status = format!("emulator.controller.{key}");
    app.ui.set_text_with(&app.i18n, "emu-controller-status", move |i18n| tr!(i18n, &status));
    let build = emu_controller_needs_experimental(app).then(|| if selected_emu_variant(app) == "experimental" { "emulator.controller.experimentalNote" } else { "emulator.controller.regularWarning" });
    app.ui.set_hidden("emu-controller-build", build.is_none());
    app.ui.set_class("emu-controller-build", "dd-path__hint--error", build == Some("emulator.controller.regularWarning"));
    app.ui.set_text_with(&app.i18n, "emu-controller-build", move |i18n| build.map(|key| tr!(i18n, key)).unwrap_or_default());
    let file = app.state.emu.controller_file.clone().unwrap_or_default();
    app.ui.set_hidden("btn-emu-controller-clear", file.is_empty());
    app.ui.set_value("emu-controller-file", file);
}

pub(super) fn pick_emu_experimental_if_needed(app: &mut App) {
    if !emu_controller_needs_experimental(app) || app.state.emu.controller_variant_set {
        return;
    }
    set_variant(app, "experimental");
    app.state.emu.controller_variant_set = true;
}

pub fn load_emu_controller_info(app: &mut App) {
    app.state.emu.controller_info = None;
    app.state.emu.controller_variant_set = false;
    let app_id = current_app_id_for_emu(app);
    if app_id.is_empty() {
        return render_emu_controller_state(app);
    }
    app.state.emu.controller_checking = true;
    render_emu_controller_state(app);
    let asked = app_id.clone();
    app.tasks.call("emu_controller_info", json!({ "appId": app_id }), move |app, info: Result<Value, String>| {
        if let Ok(info) = info {
            if current_app_id_for_emu(app) == asked {
                app.state.emu.controller_info = Some(info);
            }
        }
        app.state.emu.controller_checking = false;
        pick_emu_experimental_if_needed(app);
        render_emu_controller_state(app);
    });
}

fn set_emu_controller_result(app: &mut App, kind: &str, text: impl Fn(&I18n) -> String + 'static) {
    app.ui.set_text_with(&app.i18n, "emu-controller-result", text);
    let empty = app.ui.text("emu-controller-result").is_none_or(str::is_empty);
    app.ui.set_hidden("emu-controller-result", empty);
    app.ui.set_class("emu-controller-result", "dd-path__hint--error", kind == "error");
}

fn controller_summary(i18n: &I18n, r: &Value) -> String {
    let (sets, glyphs) = (r["sets"].as_u64().unwrap_or(0), r["glyphs"].as_u64().unwrap_or(0));
    let line = if sets == 0 {
        i18n.t("emulator.controller.nothing").to_string()
    } else if r["source"] == "file" {
        i18n.tp("emulator.controller.writtenFile", &[("count", &sets)])
    } else if glyphs > 0 {
        i18n.tp("emulator.controller.written", &[("count", &sets), ("glyphs", &glyphs)])
    } else {
        i18n.tp("emulator.controller.writtenNoGlyphs", &[("count", &sets)])
    };
    let mut lines = vec![line];
    for note in r["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        lines.push(i18n.t(&format!("emulator.{note}")).to_string());
    }
    lines.join("\n")
}

pub(super) async fn write_emu_controller(tasks: &Tasks, targets: Vec<Value>) -> SharedText {
    let paths = paths_of(&targets);
    let Some((app_id, file)) = tasks
        .ask(|app| {
            set_emu_controller_result(app, "busy", |i18n| tr!(i18n, "emulator.controller.busy"));
            (current_app_id_for_emu(app), app.state.emu.controller_file.clone())
        })
        .await
    else {
        return no_text();
    };
    if paths.is_empty() || app_id.is_empty() {
        return no_text();
    }
    let result = tasks.invoke::<Value>("emu_write_controller", json!({ "targets": paths, "appId": app_id, "layoutFile": file })).await;
    tasks
        .ask(move |app| match result {
            Ok(r) => {
                let notes: Vec<String> = r["notes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|n| n.split_once('.').map(|(_, rest)| rest.to_string()).unwrap_or_else(|| n.to_string())).collect();
                app.emit_event(
                    "controller_applied",
                    json!({
                        "source": r["source"],
                        "sets": telemetry::count_bucket(r["sets"].as_u64().unwrap_or(0) as usize),
                        "glyphs": r["glyphs"].as_u64().unwrap_or(0) > 0,
                        "variant": selected_emu_variant(app),
                        "steam_input": app.ui.checked("emu-set-disable_steamoverlaygameid_env_var"),
                        "notes": if notes.is_empty() { vec!["none".to_string()] } else { notes },
                    }),
                );
                let text = shared(move |i18n| controller_summary(i18n, &r));
                let shown = text.clone();
                set_emu_controller_result(app, "success", move |i18n| shown(i18n));
                text
            }
            Err(error) => {
                let text = shared(move |i18n| tr!(i18n, "emulator.controller.failed", message = i18n.localize_error(&error)));
                let shown = text.clone();
                set_emu_controller_result(app, "error", move |i18n| shown(i18n));
                text
            }
        })
        .await
        .unwrap_or_else(no_text)
}

pub(super) fn choose_controller_file(app: &mut App) {
    let filters = vec![FileFilter { name: t!(app, "emulator.controller.filterName"), extensions: vec!["vdf".to_string(), "txt".to_string()] }];
    let platform = app.platform.clone();
    let tasks = app.tasks.clone();
    app.tasks.spawn(async move {
        let Some(path) = platform.pick_file(None, filters).await else { return };
        let path = path.to_string_lossy().to_string();
        tasks.post(move |app| {
            app.state.emu.controller_file = Some(path);
            app.state.emu.controller_variant_set = false;
            pick_emu_experimental_if_needed(app);
            render_emu_controller_state(app);
        });
    });
}
