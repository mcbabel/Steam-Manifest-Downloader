use std::sync::Arc;

use egui::{pos2, vec2, Context, FullOutput, RawInput, Rect, Shape};
use serde_json::{json, Value};
use smd_gui::app::{logic, App, Boot};
use smd_gui::backend::{Backend, BoxFuture, Events, Reply};
use smd_gui::platform::Native;
use smd_gui::store::LocalStore;

struct Offline;

impl Backend for Offline {
    fn invoke(&self, _: &str, _: Value) -> BoxFuture<Reply> {
        Box::pin(std::future::pending())
    }
}

fn app(ctx: &Context) -> App {
    app_with_backend(ctx, Arc::new(Offline))
}

fn app_with_backend(ctx: &Context, backend: Arc<dyn Backend>) -> App {
    let runtime = tokio::runtime::Handle::current();
    App::new(
        ctx,
        Boot {
            backend,
            events: Events::channel().1,
            settings: json!({"language":"de", "telemetry_consent":"declined"}),
            store: LocalStore::memory(),
            system_locale: "de".into(),
            platform: Arc::new(Native::new(None, runtime.clone())),
            runtime,
        },
    )
}

fn frame(ctx: &Context, app: &mut App, width: f32) -> FullOutput {
    frame_at(ctx, app, width, 760.0)
}

fn frame_at(ctx: &Context, app: &mut App, width: f32, height: f32) -> FullOutput {
    let input = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(width, height))),
        time: Some(ctx.cumulative_frame_nr() as f64 / 60.0),
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| app.ui(ui));
    output.textures_delta.clear();
    output
}

#[tokio::test]
async fn notifications_stay_centered_from_the_first_painted_frame() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    for _ in 0..5 {
        frame(&ctx, &mut app, 900.0);
    }
    let saved = app.t("settings.saved").to_owned();
    for (kind, label, width) in [
        ("success", saved.as_str(), 900.0),
        ("error", "Download failed. Please try again.", 900.0),
        ("info", "Downloads", 1024.0),
    ] {
        logic::ui::show_toast(&mut app, label, kind, 4000);
        let mut centers = Vec::new();
        for _ in 0..5 {
            let output = frame(&ctx, &mut app, width);
            for shape in output.shapes {
                if let Shape::Text(text) = shape.shape {
                    if text.galley.text() == label {
                        centers.push(text.pos.x + text.galley.size().x * 0.5);
                    }
                }
            }
        }
        assert!(!centers.is_empty());
        assert!(
            centers.iter().all(|x| (x - width / 2.0).abs() < 1.0),
            "{label} {centers:?}"
        );
    }
}

#[tokio::test]
async fn release_notes_render_color_emoji_and_keep_the_dialog_corners_clear() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    let notes = logic::updater::render_release_notes(
        "## 🔄 Updates\n## ⚡ Speed\n## 🖥️ Desktop\n## 🛠️ Fixes\n## ❤️ Thanks",
    );
    for (id, body) in [
        ("whats-new-modal", "whats-new-notes"),
        ("update-modal", "update-notes"),
    ] {
        app.ui.set_html(body, notes.clone());
        app.ui.show(id);
        for _ in 0..22 {
            frame(&ctx, &mut app, 900.0);
        }
        let output = frame(&ctx, &mut app, 900.0);
        let mut colors = String::new();
        let mut panels = Vec::new();
        for clipped in &output.shapes {
            match &clipped.shape {
                Shape::Text(text) => {
                    for glyph in text.galley.rows.iter().flat_map(|row| &row.glyphs) {
                        if glyph.is_color {
                            colors.push(glyph.chr);
                        }
                    }
                }
                Shape::Rect(rect)
                    if (750.0..=761.0).contains(&rect.rect.width()) && rect.fill.is_opaque() =>
                {
                    panels.push(rect.corner_radius);
                }
                _ => {}
            }
        }
        assert!(!panels.is_empty());
        assert!(
            panels.iter().all(|radius| radius.sw > 0 && radius.se > 0),
            "{id} {panels:?}"
        );
        assert_eq!(colors, "🔄⚡🖥🛠❤");
        app.ui.hide(id);
    }
}

#[tokio::test]
async fn long_notifications_fit_inside_the_window() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    for _ in 0..4 {
        frame(&ctx, &mut app, 800.0);
    }
    let label = "A download could not be completed for the selected configuration. Check the destination and try downloading again.";
    logic::ui::show_toast(&mut app, label, "warning", 4000);
    let mut found = false;
    for _ in 0..4 {
        for clipped in frame(&ctx, &mut app, 800.0).shapes {
            if let Shape::Text(text) = clipped.shape {
                if text.galley.text().contains("completed for") {
                    found = true;
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    assert!(
                        clipped.clip_rect.contains_rect(rect),
                        "{rect:?} {:?}",
                        clipped.clip_rect
                    );
                }
            }
        }
    }
    assert!(found);
}

#[tokio::test]
async fn filtered_settings_round_both_ends_of_a_single_result() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    let query = app.t("settings.notificationSound").to_owned();
    app.ui.set_value("settings-search", &query);
    logic::settings::input(&mut app, "settings-search");
    let row = "settings-row-5";
    assert!(!app.ui.has_class(row, "is-filtered"));
    assert!(app.ui.has_class(row, "is-first-visible"));
    assert!(app.ui.has_class(row, "is-last-visible"));
    logic::settings::key(&mut app, "settings-search", egui::Key::Escape);
    assert!(!app.ui.has_class(row, "is-first-visible"));
    assert!(app.ui.has_class(row, "is-last-visible"));
    assert!(app.ui.has_class("settings-row-3", "is-first-visible"));
}

#[tokio::test]
async fn scroll_thumb_stays_below_the_rounded_corner_on_small_windows() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    app.ui.show("bug-report-modal");
    for _ in 0..22 {
        frame_at(&ctx, &mut app, 800.0, 600.0);
    }
    let output = frame_at(&ctx, &mut app, 800.0, 600.0);
    let rects: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            Shape::Rect(rect) => Some(rect),
            _ => None,
        })
        .collect();
    let panel = rects
        .iter()
        .find(|r| r.fill.is_opaque() && r.rect.width() == 640.0)
        .expect("report dialog");
    let thumb = rects
        .iter()
        .find(|r| {
            r.rect.width() <= 8.0
                && r.rect.height() > 40.0
                && (r.rect.right() - panel.rect.right()).abs() <= 1.0
        })
        .expect("report scrollbar");
    assert!(thumb.rect.top() >= panel.rect.top() + f32::from(panel.corner_radius.ne));
}

#[tokio::test]
async fn working_input_and_depot_clicks_are_not_reported_as_dead() {
    use egui::{Event, PointerButton};
    use smd_gui::app::state::{Depot, ParsedData};
    use std::sync::Mutex;

    #[derive(Default)]
    struct Capture(Mutex<Vec<Value>>);
    impl Backend for Capture {
        fn invoke(&self, name: &str, args: Value) -> BoxFuture<Reply> {
            if name == "emit_telemetry_event" && args["kind"] == "ui_screen" {
                self.0.lock().unwrap().push(args["props"].clone());
            }
            Box::pin(std::future::pending())
        }
    }

    let ctx = Context::default();
    let runtime = tokio::runtime::Handle::current();
    let capture = Arc::new(Capture::default());
    let mut app = App::new(
        &ctx,
        Boot {
            backend: capture.clone(),
            events: Events::channel().1,
            settings: json!({"language":"en","telemetry_consent":"accepted","telemetry_behavior":"accepted"}),
            store: LocalStore::memory(),
            system_locale: "en".into(),
            platform: Arc::new(Native::new(None, runtime.clone())),
            runtime,
        },
    );
    let click = |app: &mut App, pos: egui::Pos2| {
        for pressed in [true, false] {
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 1000.0))),
                time: Some(ctx.cumulative_frame_nr() as f64 / 60.0),
                events: vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
                ..Default::default()
            };
            ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
        }
    };
    app.record_layout = true;
    logic::steps::switch_tab(&mut app, "search");
    app.ui.show("search-input-block");
    logic::journey::start_journey(&mut app);
    for _ in 0..22 {
        frame_at(&ctx, &mut app, 1000.0, 1000.0);
    }
    let input = app.rects["search-appid-input"].center();
    click(&mut app, input);
    app.state.set_parsed(Some(ParsedData {
        main_app_id: "480".into(),
        depots: vec![Depot {
            depot_id: "1234567".into(),
            manifest_id: "1234567890".into(),
            ..Default::default()
        }],
        ..Default::default()
    }));
    app.state.depot_order = vec!["1234567".into()];
    logic::steps::go_to_step(&mut app, 2);
    for _ in 0..22 {
        frame_at(&ctx, &mut app, 1000.0, 1000.0);
    }
    let manifest = app
        .layout
        .iter()
        .find(|r| r.path.ends_with(".custom-manifest-input"))
        .unwrap()
        .rect
        .center();
    click(&mut app, manifest);
    assert!(app.state.selected_depots.is_empty());
    let checkbox = app
        .layout
        .iter()
        .find(|r| r.path.ends_with(".depot-item__checkbox"))
        .unwrap()
        .rect
        .center();
    click(&mut app, checkbox);
    assert!(app.state.selected_depots.contains("1234567"));
    logic::journey::stop_journey(&mut app);
    tokio::task::yield_now().await;
    let data = capture.0.lock().unwrap();
    for label in ["search-appid-input", "depot-manifest-input", "depot-toggle"] {
        assert!(data.iter().any(|e| e["clicks"][label] == 1), "{data:?}");
    }
    assert!(
        data.iter()
            .all(|e| e["dead"].as_object().unwrap().is_empty()),
        "{data:?}"
    );
    assert!(!format!("{data:?}").contains("1234567"));
}

#[tokio::test]
async fn a_failed_search_clears_automatic_history_selection() {
    struct Missing;
    impl Backend for Missing {
        fn invoke(&self, name: &str, _: Value) -> BoxFuture<Reply> {
            match name {
                "get_settings" => {
                    Box::pin(async { Ok(json!({"depot_sources":[], "hubcap_api_key":"fixture"})) })
                }
                "search_repos" => Box::pin(async {
                    Ok(json!({"repos":[], "sourceProbe":"unreachable:rate_limited"}))
                }),
                _ => Box::pin(std::future::pending()),
            }
        }
    }
    let ctx = Context::default();
    let runtime = tokio::runtime::Handle::current();
    let mut app = App::new(
        &ctx,
        Boot {
            backend: Arc::new(Missing),
            events: Events::channel().1,
            settings: json!({"language":"en","telemetry_consent":"declined"}),
            store: LocalStore::memory(),
            system_locale: "en".into(),
            platform: Arc::new(Native::new(None, runtime.clone())),
            runtime,
        },
    );
    logic::steps::switch_tab(&mut app, "search");
    app.state.auto_redownload_pending = true;
    app.state.auto_select_all_on_step2 = true;
    app.state.auto_select_depot_ids = Some(vec!["481".into()]);
    app.ui.set_value("search-appid-input", "480");
    app.record_layout = true;
    logic::search::perform_search(&mut app);
    for _ in 0..15 {
        tokio::task::yield_now().await;
        frame(&ctx, &mut app, 950.0);
    }
    assert!(!app.ui.hidden("search-input-block"));
    assert!(!app.state.auto_redownload_pending);
    assert!(!app.state.auto_select_all_on_step2);
    assert!(app.state.auto_select_depot_ids.is_none());
    assert!(app
        .layout
        .iter()
        .any(|r| r.text.as_deref() == Some(app.t("advice.rate_limited.title"))));
    let buttons = &app.state.next_steps["search-next-steps"].actions;
    assert_eq!(buttons.len(), 3);
    assert_eq!(buttons[0].0.as_str(), app.t("advice.actions.retry"));
    let retry = buttons[0].1.clone();
    retry(&mut app);
    assert_eq!(app.ui.value("search-appid-input"), "480");
    assert!(app.ui.hidden("search-next-steps"));
    assert!(!app.ui.hidden("search-loading"));
}

#[tokio::test]
async fn manifest_refresh_preserves_manual_choices_and_ignores_stale_replies() {
    use logic::select::{
        collect_depot_configs, fetch_latest_manifest_for_depot, fetch_latest_manifests_for_all,
    };
    use smd_gui::app::state::{Depot, ParsedData};

    struct Refresh;
    impl Backend for Refresh {
        fn invoke(&self, name: &str, _: Value) -> BoxFuture<Reply> {
            match name {
                "fetch_latest_manifest_ids" => Box::pin(async {
                    Ok(json!({"source":"steam","manifests":{"11":"123","12":"456","13":"789"}}))
                }),
                "fetch_latest_manifest_id" => {
                    Box::pin(async { Ok(json!({"source":"steam","manifestId":"999"})) })
                }
                _ => Box::pin(std::future::pending()),
            }
        }
    }

    let ctx = Context::default();
    let mut app = app_with_backend(&ctx, Arc::new(Refresh));
    let mut data = ParsedData {
        main_app_id: "10".into(),
        depots: ["11", "12", "13"]
            .map(|id| Depot {
                depot_id: id.into(),
                manifest_id: "N/A".into(),
                ..Default::default()
            })
            .to_vec(),
        ..Default::default()
    };
    app.state.set_parsed(Some(data.clone()));
    app.ui.set_value("depotSearch", "13");
    assert!(collect_depot_configs(&mut app, &data.depots, None).is_none());
    assert_eq!(app.ui.value("depotSearch"), "11");
    app.state.depot_custom.insert("12".into(), "321".into());
    app.state
        .depot_manifests
        .insert("13".into(), ("13_333.manifest".into(), "local".into()));
    fetch_latest_manifests_for_all(&mut app);
    tokio::task::yield_now().await;
    frame(&ctx, &mut app, 950.0);
    let list = collect_depot_configs(&mut app, &data.depots, None).unwrap();
    assert_eq!(list[0]["customManifestId"], "123");
    assert_eq!(list[1]["customManifestId"], "321");
    assert_eq!(list[2]["customManifestId"], "333");

    fetch_latest_manifests_for_all(&mut app);
    tokio::task::yield_now().await;
    frame(&ctx, &mut app, 950.0);
    assert_eq!(
        app.ui.text("latest-manifests-note"),
        Some(app.t("select.latestNone"))
    );
    fetch_latest_manifest_for_depot(&mut app, "11".into());
    app.state.depot_custom.insert("11".into(), "111".into());
    tokio::task::yield_now().await;
    frame(&ctx, &mut app, 950.0);
    assert_eq!(app.state.depot_custom["11"], "111");
    assert!(!app.state.depot_fetching.contains("11"));

    app.state.depot_custom.clear();
    fetch_latest_manifests_for_all(&mut app);
    data.depots.truncate(1);
    app.state.set_parsed(Some(data.clone()));
    tokio::task::yield_now().await;
    frame(&ctx, &mut app, 950.0);
    assert!(app.state.depot_custom.is_empty());
    data.depots[0].depot_id = "14".into();
    app.state.set_parsed(Some(data));
    fetch_latest_manifests_for_all(&mut app);
    tokio::task::yield_now().await;
    frame(&ctx, &mut app, 950.0);
    assert_eq!(
        app.ui.text("latest-manifests-note"),
        Some(app.t("select.latestNoMatch"))
    );
}

#[tokio::test]
async fn shortcut_flow_waits_for_steam_and_retries_only_the_library_entry() {
    use std::sync::Mutex;
    #[derive(Default)]
    struct Steam(Mutex<Vec<(String, Value)>>);
    impl Backend for Steam {
        fn invoke(&self, name: &str, args: Value) -> BoxFuture<Reply> {
            let mut calls = self.0.lock().unwrap();
            match name {
                "create_shortcuts" => {
                    calls.push((name.into(), args));
                    Box::pin(async { Ok(json!({"desktop":true,"startMenu":false,"errors":[]})) })
                }
                "steam_library_add" => {
                    calls.push((name.into(), args));
                    let attempt = calls.len();
                    Box::pin(async move {
                        match attempt {
                            2 => Err("STEAM_RUNNING".into()),
                            3 => Err("write shortcuts.vdf: denied".into()),
                            _ => Ok(json!({
                                "shortcut_appid":1, "steam_dir":"test", "user_id3":"1",
                                "grid_files":[], "steam_restarted":false
                            })),
                        }
                    })
                }
                _ => Box::pin(std::future::pending()),
            }
        }
    }
    let ctx = Context::default();
    let steam = Arc::new(Steam::default());
    let mut app = app_with_backend(&ctx, steam.clone());
    app.record_layout = true;
    app.state.shortcut_supported = true;
    app.state.steam_library_supported = true;
    app.state.search_app_id = Some(480);
    app.state.steam_library_user = Some(json!({"persona_name":"test"}));
    logic::steps::go_to_step(&mut app, 4);
    app.ui.set_checked("shortcut-desktop", true);
    app.ui.set_checked("shortcut-startmenu", false);
    app.ui.set_checked("shortcut-steam-library", true);
    app.ui.set_value("shortcut-exe-path", "C:\\Games\\Test App\\chosen.exe");
    for (button, expected) in [
        ("btn-create-shortcuts", "prompt"),
        ("steam-close-and-add", "error"),
        ("btn-steam-add", "success"),
    ] {
        logic::shortcuts::click(&mut app, button);
        for _ in 0..10 {
            tokio::task::yield_now().await;
            frame_at(&ctx, &mut app, 1000.0, 900.0);
        }
        assert_eq!(app.state.current_step, 6);
        assert_eq!(app.state.steam_running_prompt, expected == "prompt");
        if expected == "prompt" {
            assert!(app.layout.iter().any(|r| r.text.as_deref() == Some(app.t("steamLibrary.closeAndAdd"))));
        }
        assert_eq!(app.ui.attr("btn-steam-add","data-mode")==Some("next"), expected == "success");
        assert_eq!(app.ui.has_class("steam-library-result","completion-message--success"), expected == "success");
        assert_eq!(app.ui.hidden("btn-steam-skip"), expected == "success");
        assert!(!app.state.shortcuts_created);
    }
    let calls = steam.0.lock().unwrap();
    assert_eq!(calls.len(),4);
    for ((name,args),close) in calls[1..].iter().zip([false,true,false]) {
        assert_eq!(name,"steam_library_add");
        assert_eq!(args["closeSteam"],close);
        assert_eq!(args["exePath"],"C:\\Games\\Test App\\chosen.exe");
    }
}

#[tokio::test]
async fn missing_keys_pause_updates_and_queue_without_changing_the_selection() {
    use smd_gui::app::state::{Depot, ParsedData};
    let ctx = Context::default();
    let mut app = app(&ctx);
    let data = ParsedData {
        main_app_id: "480".into(),
        depots: ["481","482","483"].map(|id| Depot {
            depot_id: id.into(), manifest_id:"123".into(), ..Default::default()
        }).to_vec(),
        ..Default::default()
    };
    app.state.set_parsed(Some(data.clone()));
    app.state.selected_depots = ["481","482","483"].map(str::to_string).into();
    app.state.depot_pics_info.insert("482".into(),json!({"role":"redistributable"}));
    app.state.mode = "search".into();
    app.state.search_key_vdf_keys = Some(json!({"483":"ab"}));
    app.state.update_dir = Some("/test".into());
    app.state.update_app_id = Some("480".into());
    logic::steps::go_to_step(&mut app, 2);
    for lang in ["de","en"] {
        app.set_language(lang);
        app.state.auto_start_timer = Some(1);
        logic::select::start_download(&mut app);
        assert!(app.state.auto_start_timer.is_none());
        assert!(!app.ui.hidden("confirm-modal"));
        let body = app.ui.text("confirm-modal-body").unwrap();
        assert!(body.contains("481") && !body.contains("482") && !body.contains("483"),"{body}");
        assert_eq!(app.ui.text("btn-confirm-no"),Some(app.t("advice.actions.review_selection")));
        logic::ui::answer(&mut app,"confirm-modal",false);
        assert_eq!(app.state.selected_depots.len(),3);
        assert!(app.state.job_id.is_none());
    }
    logic::queue::add_to_queue(&mut app);
    assert!(!app.ui.hidden("confirm-modal"));
    app.state.set_parsed(Some(data));
    logic::ui::answer(&mut app,"confirm-modal",true);
    assert!(app.state.queue.is_empty());
    assert!(app.state.job_id.is_none());
}

#[tokio::test]
async fn settings_keep_readable_text_and_all_tabs_in_small_windows() {
    for lang in ["de", "en"] {
        let ctx = Context::default();
        let mut app = app(&ctx);
        app.set_language(lang);
        app.record_layout = true;
        app.ui.show("settings-modal");
        for (width, height) in [(534., 400.), (640., 480.), (800., 600.), (900., 700.), (1200., 800.)] {
            for (section, control) in [
                ("downloads", "#folder-style-options."),
                ("depots", "#target-platform-options."),
                ("steam", ".account-actions"),
            ] {
                logic::settings::show_settings_section(&mut app, section);
                for _ in 0..6 {
                    frame_at(&ctx, &mut app, width, height);
                }
                let index = app
                    .layout
                    .iter()
                    .position(|r| r.path.split_whitespace().last().unwrap().contains(control))
                    .unwrap();
                let text = app.layout[..index]
                    .iter()
                    .rev()
                    .find(|r| r.path.ends_with(".settings-row__text"))
                    .unwrap()
                    .rect;
                let options = app.layout[index].rect;
                assert!(text.width() >= 290., "{lang} {width} {section}: {text:?}");
                assert!(
                    text.bottom() <= options.top() || text.right() <= options.left(),
                    "{text:?} {options:?}"
                );
                assert!(options.right() <= width && options.left() >= 0.);
                let nav = app
                    .layout
                    .iter()
                    .find(|r| r.path.ends_with(".settings__nav"))
                    .unwrap()
                    .rect;
                let tabs: Vec<_> = app
                    .layout
                    .iter()
                    .filter(|r| r.path.split_whitespace().last().unwrap().contains(".settings__tab"))
                    .collect();
                assert_eq!(tabs.len(), 6);
                for tab in tabs {
                    assert!(
                        nav.expand(1.).contains_rect(tab.rect),
                        "{width} {lang} {nav:?} {:?}",
                        tab.rect
                    );
                }
                assert!(app.rects["btn-settings-save"].bottom() <= height);
                let panel = app
                    .layout
                    .iter()
                    .find(|r| r.path.ends_with(".settings__panels"))
                    .unwrap()
                    .rect;
                assert!(
                    panel.height() > 120. && panel.width() > 320.,
                    "{width} {lang} {panel:?}"
                );
            }
        }
    }
}

#[tokio::test]
async fn selection_and_key_warning_actions_fit_in_compact_windows() {
    use smd_gui::app::state::{Depot, ParsedData};
    for lang in ["de", "en"] {
        let ctx = Context::default();
        let mut app = app(&ctx);
        app.set_language(lang);
        app.record_layout = true;
        app.state.set_parsed(Some(ParsedData {
            main_app_id: "1234567".into(),
            depots: vec![Depot {
                depot_id: "1234568".into(),
                manifest_id: "18446744073709551615".into(),
                size_bytes: Some(23_000_000_000),
                ..Default::default()
            }],
            ..Default::default()
        }));
        app.state.depot_order = vec!["1234568".into()];
        app.state.selected_depots.insert("1234568".into());
        logic::steps::go_to_step(&mut app, 2);
        logic::select::update_download_button(&mut app);
        for id in ["btn-auto-select", "btn-auto-select-dlc"] {
            app.ui.show(id);
        }
        for (width, height) in [(534., 400.), (640., 480.), (800., 600.), (900., 700.)] {
            for _ in 0..7 {
                frame_at(&ctx, &mut app, width, height);
            }
            for id in [
                "btn-back",
                "btn-queue-add",
                "btn-download",
                "btn-select-all",
                "btn-latest-manifests",
                "btn-deselect-all",
                "depotSearch",
            ] {
                let r = app.rects[id];
                assert!(
                    r.left() >= 0. && r.right() <= width && r.width() > 0.,
                    "{lang} {width} {id} {r:?}"
                );
            }
            assert!(app.rects["depotSearch"].width() >= 260.);
            assert!(!app.rects["btn-download"].intersects(app.rects["btn-queue-add"]));
            logic::select::start_download(&mut app);
            for _ in 0..7 {
                frame_at(&ctx, &mut app, width, height);
            }
            for id in ["btn-confirm-yes", "btn-confirm-no", "confirm-modal-body"] {
                let r = app.rects[id];
                assert!(
                    r.left() >= 0. && r.right() <= width && r.bottom() <= height && r.top() >= 0.,
                    "{id} {r:?}"
                );
            }
            assert!(!app.rects["btn-confirm-yes"].intersects(app.rects["btn-confirm-no"]));
            logic::ui::answer(&mut app, "confirm-modal", false);
        }
    }
}

#[tokio::test]
async fn file_drops_use_the_upload_flow_and_leave_open_dialogs_alone() {
    use std::path::Path;
    #[derive(Debug)]
    struct DropFile;
    impl egui::DroppedFile for DropFile {
        fn path(&self) -> &Path {
            Path::new("/test/Spiel mit Ä.LUA")
        }
        fn bytes(&self) -> Result<Vec<u8>, String> {
            unreachable!()
        }
    }

    struct Import;
    impl Backend for Import {
        fn invoke(&self, name: &str, args: Value) -> BoxFuture<Reply> {
            if name == "parse_lua_file" {
                assert_eq!(args["path"], "/test/Spiel mit Ä.LUA");
                return Box::pin(async {
                    Ok(json!({"main_app_id":480,"depots":[{"depot_id":481,"manifest_id":"123"}]}))
                });
            }
            Box::pin(std::future::pending())
        }
    }

    let ctx = Context::default();
    let mut app = app_with_backend(&ctx, Arc::new(Import));
    let drop_file = |app: &mut App| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(800., 600.))),
            dropped_files: vec![Arc::new(DropFile)],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
    };
    logic::steps::switch_tab(&mut app, "search");
    app.ui.show("settings-modal");
    drop_file(&mut app);
    assert_eq!(app.state.mode, "search");
    assert!(app.ui.hidden("upload-loading"));
    app.ui.hide("settings-modal");
    drop_file(&mut app);
    for _ in 0..6 {
        tokio::task::yield_now().await;
        frame(&ctx, &mut app, 800.);
    }
    assert_eq!(app.state.current_step, 2);
    assert_eq!(app.state.mode, "upload");
    assert_eq!(app.state.depot_order, ["481"]);
    let serial = app.state.parsed_serial;
    drop_file(&mut app);
    tokio::task::yield_now().await;
    frame(&ctx, &mut app, 800.);
    assert_eq!(app.state.parsed_serial, serial);
}

#[tokio::test]
async fn fractional_zoom_keeps_settings_aligned() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    app.ui.show("settings-modal");
    logic::settings::show_settings_section(&mut app, "downloads");
    for zoom in [1.2, 1.25, 1.5] {
        ctx.set_zoom_factor(zoom);
        for _ in 0..7 {
            frame_at(&ctx, &mut app, 900. / zoom, 700. / zoom);
        }
        let output = frame_at(&ctx, &mut app, 900. / zoom, 700. / zoom);
        let unaligned = output.shapes.iter().filter(|s| matches!(&s.shape, Shape::Text(t) if t.galley.text() == "Unaligned")).count();
        assert_eq!(unaligned, 0, "zoom {zoom}");
        assert!(app.rects["btn-settings-save"].bottom() <= 700. / zoom);
    }
}

#[tokio::test]
async fn steam_selection_respects_package_membership_and_later_manual_changes() {
    use smd_core::services::depot_select;
    use smd_gui::app::state::{Depot, ParsedData};
    struct Depots;
    impl Backend for Depots {
        fn invoke(&self, name: &str, args: Value) -> BoxFuture<Reply> {
            let value = match name {
                "get_settings" => json!({}),
                "fetch_depot_metadata_steam" => json!([
                    {"depotId":"51", "role":"shared_content"},
                    {"depotId":"97", "role":"shared_content", "packageExclusion":"other"},
                    {"depotId":"32", "role":"shared_content"},
                ]),
                "recommend_depots" => {
                    let meta = serde_json::from_value::<Vec<_>>(args["depots"].clone()).unwrap();
                    let ids = serde_json::from_value::<Vec<String>>(args["candidates"].clone()).unwrap();
                    let prefs = depot_select::prefs_from_settings(&Default::default(), "de");
                    json!(depot_select::recommend(&meta, &ids, &prefs))
                }
                _ => return Box::pin(std::future::pending()),
            };
            Box::pin(async move { Ok(value) })
        }
    }
    let ctx = Context::default();
    let mut app = app_with_backend(&ctx, Arc::new(Depots));
    app.state.set_parsed(Some(ParsedData {
        main_app_id: "19".into(),
        depots: ["97","32","51","32"].map(|id| Depot {
            depot_id: id.into(),
            manifest_id: "123".into(),
            depot_key: Some("ab".repeat(32)),
            ..Default::default()
        }).to_vec(),
        ..Default::default()
    }));
    logic::select::show_selection_step(&mut app);
    for _ in 0..15 {
        tokio::task::yield_now().await;
        frame(&ctx, &mut app, 900.0);
    }
    assert!(app.state.steam_mode);
    assert_eq!(app.state.depot_order.len(), 3);
    assert_eq!(app.state.selected_depots, ["32".into(), "51".into()].into());
    assert_eq!(app.state.depot_skip_reasons["97"], "other_package");
    logic::select::click(&mut app, "btn-auto-select");
    logic::select::click(&mut app, "btn-deselect-all");
    for _ in 0..4 {
        tokio::task::yield_now().await;
        frame(&ctx, &mut app, 900.0);
    }
    assert!(app.state.selected_depots.is_empty());
}

#[tokio::test]
async fn cancel_reason_is_optional_and_stays_with_the_cancelled_job() {
    #[derive(Default)]
    struct Capture(std::sync::Mutex<Vec<Value>>);
    impl Backend for Capture {
        fn invoke(&self, name: &str, args: Value) -> BoxFuture<Reply> {
            if name == "emit_telemetry_event" && args["kind"] == "download_completed" {
                self.0.lock().unwrap().push(args["props"].clone());
            }
            Box::pin(std::future::pending())
        }
    }

    let ctx = Context::default();
    let backend = Arc::new(Capture::default());
    let mut app = app_with_backend(&ctx, backend.clone());
    app.record_layout = true;
    for choice in [Some("stalled"), Some(""), None] {
        app.state.job_id = Some("fixture".into());
        app.state.dl_nonce = Some("0123456789abcdef".into());
        logic::progress::init_progress_ui(&mut app, &[]);
        logic::progress::connect_progress_listener(&mut app);
        app.ui.show("cancel-modal");
        app.ui.set_hidden("cancel-reason", choice.is_none());
        app.ui.set_value("cancel-reason", choice.unwrap_or("other"));
        for _ in 0..6 {
            frame_at(&ctx, &mut app, 800.0, 600.0);
        }
        let yes = app.rects["btn-cancel-yes"];
        let no = app.rects["btn-cancel-no"];
        assert!(yes.bottom() <= 600.0 && !yes.intersects(no));
        if choice.is_some() {
            let field = app.rects["cancel-reason"];
            assert!(field.is_positive() && field.bottom() <= yes.top() + 1.0, "{field:?} {yes:?}");
        }
        logic::download_control::cancel_download(&mut app);
        logic::progress::handle_progress_message(&mut app, json!({
            "type":"cancelled", "jobId":"fixture", "step":"cancelled_kept",
            "diag":{"outcome":"cancelled","network_stalls":"1","keep_files":true}
        }));
        tokio::task::yield_now().await;
        let event = backend.0.lock().unwrap().pop().unwrap();
        assert_eq!(event["job"], "0123456789abcdef");
        assert_eq!(event["cancel_reason"].as_str(), choice.filter(|s| !s.is_empty()));
        assert_eq!(event["network_stalls"], "1");
        assert_eq!(event["keep_files"], true);
    }
}

#[tokio::test]
async fn cancellation_picker_is_usable_in_a_compact_window() {
    let ctx = Context::default();
    let mut app = app(&ctx);
    app.record_layout = true;
    app.ui.show("cancel-modal");
    app.ui.show("cancel-reason");
    let draw = |app: &mut App, events| {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(640.0, 480.0))),
            time: Some(ctx.cumulative_frame_nr() as f64 / 60.0),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.ui(ui)).textures_delta.clear();
    };
    let click = |app: &mut App, pos: egui::Pos2| {
        for pressed in [true, false] {
            draw(app, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default(),
            }]);
        }
    };
    for _ in 0..8 { draw(&mut app, vec![]); }
    let field = app.rects["cancel-reason"];
    click(&mut app, field.center());
    for _ in 0..5 { draw(&mut app, vec![]); }
    assert_eq!(app.state.open_select.as_deref(), Some("cancel-reason"));
    let items = app.layout.iter().filter(|r| r.path.contains("li.history-sort__option") && r.rect.height() > 25.0).map(|r| r.rect).collect::<Vec<_>>();
    assert_eq!(items.len(), 6, "{items:?}");
    assert!(items[0].top() >= 0.0 && items.last().unwrap().bottom() <= field.top(), "{items:?} {field:?}");
    click(&mut app, items[2].center());
    assert_eq!(app.ui.value("cancel-reason"), "stalled");
    assert!(!app.ui.hidden("cancel-modal"));
    assert!(app.state.open_select.is_none());
}
