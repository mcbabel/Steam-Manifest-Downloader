mod scan;
mod actions;
mod configuration;
mod view;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use serde_json::Value;
use smd_core::ops::emulator::DOWNLOAD_CONFIRM_PREFIX;
use smd_core::services::emulator::{Platform, ReplaceResult, ScannedFile, Variant};

use super::action::{Action, InputId, ScrollTarget, Step};
use super::state::EmuState;
use super::{apply, hint, App, Modal};
use crate::i18n::{t, tf};
use crate::theme;
use crate::ui::widgets::{self, Btn, ButtonSpec, InputSpec, Tone};
use crate::ui::{take_bottom, Ctx, Fid, ScrollView};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NumKind {
    Text,
    Int,
    Float,
}

pub struct TextField {
    pub key: &'static str,
    pub label: &'static str,
    pub placeholder: &'static str,
    pub section: usize,
    pub kind: NumKind,
}

pub struct BoolField {
    pub key: &'static str,
    pub label: &'static str,
    pub section: usize,
    pub invert: bool,
}

pub const SECTIONS: [&str; 12] = [
    "emulator.sections.account",
    "emulator.sections.saves",
    "emulator.sections.system",
    "emulator.sections.network",
    "emulator.sections.stats",
    "emulator.sections.overlay",
    "emulator.sections.compat",
    "emulator.sections.controller",
    "emulator.tabs.saves",
    "emulator.tabs.profile",
    "emulator.tabs.network",
    "emulator.tabs.mods",
];

pub const SYSTEM_SECTION: usize = 2;
pub const CONTROLLER_SECTION: usize = 7;

pub const HARDWARE_TYPES: [(&str, &str); 5] = [
    ("", "hwDefault"),
    ("0", "hwNone"),
    ("1", "hwDeck"),
    ("2", "hwMachine"),
    ("3", "hwFrame"),
];

const CONTROLLER_TYPES: [(&str, &str); 7] = [
    ("", "@emulator.fields.controllerDefault"),
    ("XBOX360", "Xbox 360"),
    ("XBOXONE", "Xbox One"),
    ("PS3", "PlayStation 3"),
    ("PS4", "PlayStation 4"),
    ("PS5", "PlayStation 5"),
    ("SWITCH", "Nintendo Switch"),
];

pub const TEXT_FIELDS: &[TextField] = &[
    TextField {
        key: "account_name",
        label: "accountName",
        placeholder: "@emulator.fields.accountNamePlaceholder",
        section: 0,
        kind: NumKind::Text,
    },
    TextField {
        key: "account_steamid",
        label: "accountSteamId",
        placeholder: "76561198000000000",
        section: 0,
        kind: NumKind::Text,
    },
    TextField {
        key: "language",
        label: "language",
        placeholder: "english",
        section: 0,
        kind: NumKind::Text,
    },
    TextField {
        key: "ip_country",
        label: "ipCountry",
        placeholder: "US",
        section: 0,
        kind: NumKind::Text,
    },
    TextField {
        key: "local_save_path",
        label: "localSavePath",
        placeholder: "@emulator.fields.localSavePathPlaceholder",
        section: 1,
        kind: NumKind::Text,
    },
    TextField {
        key: "saves_folder_name",
        label: "savesFolderName",
        placeholder: "GSE Saves",
        section: 1,
        kind: NumKind::Text,
    },
    TextField {
        key: "listen_port",
        label: "listenPort",
        placeholder: "47584",
        section: 3,
        kind: NumKind::Int,
    },
    TextField {
        key: "hook_delay_sec",
        label: "hookDelay",
        placeholder: "0",
        section: 5,
        kind: NumKind::Int,
    },
    TextField {
        key: "key_combo",
        label: "keyCombo",
        placeholder: "shift + tab",
        section: 5,
        kind: NumKind::Text,
    },
    TextField {
        key: "screenshot_combo",
        label: "screenshotCombo",
        placeholder: "f12",
        section: 5,
        kind: NumKind::Text,
    },
    TextField {
        key: "font_size",
        label: "fontSize",
        placeholder: "16",
        section: 5,
        kind: NumKind::Float,
    },
    TextField {
        key: "notification_duration_achievement",
        label: "notificationDuration",
        placeholder: "7",
        section: 5,
        kind: NumKind::Float,
    },
];

pub const BOOL_FIELDS: &[BoolField] = &[
    BoolField {
        key: "is_under_proton",
        label: "isUnderProton",
        section: 2,
        invert: false,
    },
    BoolField {
        key: "offline",
        label: "offline",
        section: 2,
        invert: false,
    },
    BoolField {
        key: "enable_account_avatar",
        label: "enableAccountAvatar",
        section: 2,
        invert: false,
    },
    BoolField {
        key: "new_app_ticket",
        label: "oldAppTicket",
        section: 2,
        invert: true,
    },
    BoolField {
        key: "disable_networking",
        label: "disableNetworking",
        section: 3,
        invert: false,
    },
    BoolField {
        key: "disable_lan_only",
        label: "disableLanOnly",
        section: 3,
        invert: false,
    },
    BoolField {
        key: "disable_lobby_creation",
        label: "disableLobbyCreation",
        section: 3,
        invert: false,
    },
    BoolField {
        key: "share_leaderboards_over_network",
        label: "shareLeaderboards",
        section: 3,
        invert: false,
    },
    BoolField {
        key: "record_playtime",
        label: "recordPlaytime",
        section: 4,
        invert: false,
    },
    BoolField {
        key: "pause_total_when_unfocused",
        label: "pauseTotal",
        section: 4,
        invert: false,
    },
    BoolField {
        key: "pause_session_when_unfocused",
        label: "pauseSession",
        section: 4,
        invert: false,
    },
    BoolField {
        key: "achievements_bypass",
        label: "achievementsBypass",
        section: 4,
        invert: false,
    },
    BoolField {
        key: "allow_unknown_stats",
        label: "allowUnknownStats",
        section: 4,
        invert: false,
    },
    BoolField {
        key: "enable_experimental_overlay",
        label: "enableExperimentalOverlay",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "enable_screenshot",
        label: "disableScreenshot",
        section: 5,
        invert: true,
    },
    BoolField {
        key: "overlay_always_show_fps",
        label: "overlayAlwaysShowFps",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "overlay_always_show_frametime",
        label: "overlayAlwaysShowFrametime",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "overlay_always_show_playtime",
        label: "overlayAlwaysShowPlaytime",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "overlay_always_show_user_info",
        label: "overlayAlwaysShowUserInfo",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "disable_achievement_notification",
        label: "disableAchievementNotification",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "disable_achievement_progress",
        label: "showAchievementProgress",
        section: 5,
        invert: true,
    },
    BoolField {
        key: "disable_friend_notification",
        label: "disableFriendNotification",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "disable_warning_any",
        label: "disableWarnings",
        section: 5,
        invert: false,
    },
    BoolField {
        key: "force_steamhttp_success",
        label: "forceSteamhttpSuccess",
        section: 6,
        invert: false,
    },
    BoolField {
        key: "enable_steam_preowned_ids",
        label: "enableSteamPreownedIds",
        section: 6,
        invert: false,
    },
    BoolField {
        key: "free_weekend",
        label: "freeWeekend",
        section: 6,
        invert: false,
    },
    BoolField {
        key: "disable_steamoverlaygameid_env_var",
        label: "controller.steamInput",
        section: CONTROLLER_SECTION,
        invert: false,
    },
];

pub fn field_text(label: &str) -> String {
    if label.contains('.') {
        format!("emulator.{}", label)
    } else {
        format!("emulator.fields.{}", label)
    }
}

fn controller_summary(r: &smd_core::services::game_data::controller::ControllerResult) -> String {
    let line = if r.sets == 0 {
        t("emulator.controller.nothing")
    } else if r.source == "file" {
        tf("emulator.controller.writtenFile", &[("count", &r.sets)])
    } else if r.glyphs > 0 {
        tf("emulator.controller.written", &[("count", &r.sets), ("glyphs", &r.glyphs)])
    } else {
        tf("emulator.controller.writtenNoGlyphs", &[("count", &r.sets)])
    };
    let mut lines = vec![line];
    for note in &r.notes {
        lines.push(t(&format!("emulator.{}", note)));
    }
    lines.join("\n")
}

fn placeholder(p: &str) -> String {
    match p.strip_prefix('@') {
        Some(key) => t(key),
        None => p.to_string(),
    }
}

pub fn depot_folder(path: &str) -> String {
    let norm = path.replace('\\', "/");
    match norm.find("/depots/") {
        Some(i) => {
            let rest = &norm[i + "/depots/".len()..];
            rest.split('/').next().unwrap_or("").to_string()
        }
        None => String::new(),
    }
}

pub fn pick_default_depot(files: &[ScannedFile]) -> Option<String> {
    let host_linux = cfg!(target_os = "linux");
    let mut groups: Vec<(String, Vec<&ScannedFile>)> = Vec::new();
    for f in files {
        let key = Some(depot_folder(&f.path))
            .filter(|k| !k.is_empty())
            .unwrap_or_else(|| "__root__".into());
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, g)) => g.push(f),
            None => groups.push((key, vec![f])),
        }
    }
    let mut best: Option<(String, i64)> = None;
    for (key, group) in groups {
        let mut score = group.len() as i64;
        if group
            .iter()
            .any(|f| (f.platform == Platform::Linux) == host_linux)
        {
            score += 1000;
        }
        if group.iter().any(|f| f.arch == "x64") {
            score += 100;
        }
        if best.as_ref().map(|(_, s)| score > *s).unwrap_or(true) {
            best = Some((key, score));
        }
    }
    best.map(|(k, _)| k)
}

fn file_label(path: &str) -> String {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let n = parts.len();
    if n >= 2 {
        format!("{}/{}", parts[n - 2], parts[n - 1])
    } else {
        path.to_string()
    }
}

fn outcome(success: usize, total: usize) -> &'static str {
    if total == 0 {
        "failed"
    } else if success == total {
        "complete"
    } else if success > 0 {
        "partial"
    } else {
        "failed"
    }
}

fn game_data_summary(r: &smd_core::services::game_data::GameDataResult) -> String {
    let mut parts = Vec::new();
    let mut add = |n: usize, key: &str| {
        if n > 0 {
            parts.push(tf(&format!("emulator.gameData.{}", key), &[("count", &n)]));
        }
    };
    add(r.languages, "languages");
    add(r.depots, "depots");
    add(r.branches, "branches");
    if r.achievements > 0 {
        parts.push(if r.achievement_languages > 1 {
            tf(
                "emulator.gameData.achievementLanguages",
                &[("count", &r.achievements), ("languages", &r.achievement_languages), ("icons", &r.icons)],
            )
        } else {
            tf("emulator.gameData.achievements", &[("count", &r.achievements), ("icons", &r.icons)])
        });
    }
    let mut add = |n: usize, key: &str| {
        if n > 0 {
            parts.push(tf(&format!("emulator.gameData.{}", key), &[("count", &n)]));
        }
    };
    add(r.stats, "stats");
    add(r.leaderboards, "leaderboards");
    add(r.items, "items");
    add(r.cloud_dirs, "cloud");
    add(r.watcher_schemas, "watcher");
    add(r.media_files, "mediaFiles");
    let mut lines = vec![if parts.is_empty() {
        t("emulator.gameData.nothing")
    } else {
        tf("emulator.gameData.written", &[("list", &parts.join(", "))])
    }];
    for note in &r.notes {
        lines.push(t(&format!("emulator.{}", note)));
    }
    lines.join("\n")
}

pub(super) fn count_bucket(n: usize) -> &'static str {
    match n {
        0 => "0",
        1 => "1",
        2..=3 => "2-3",
        4..=10 => "4-10",
        _ => ">10",
    }
}

fn platform_mix(targets: &[ScannedFile]) -> &'static str {
    let win = targets.iter().any(|t| t.platform == Platform::Windows);
    let linux = targets.iter().any(|t| t.platform == Platform::Linux);
    match (win, linux) {
        (true, true) => "mixed",
        (false, true) => "linux",
        (true, false) => "windows",
        _ => "none",
    }
}

impl App {
    fn emu_entry(&self) -> &'static str {
        match &self.emu {
            Some(e) if e.standalone => "standalone",
            Some(e) if e.edit_mode => "history",
            _ => "download",
        }
    }

    pub(super) fn enter_emulator(
        &mut self,
        mut emu: EmuState,
        scan: Vec<ScannedFile>,
        prefill: bool,
    ) {
        if prefill && !emu.edit_mode {
            if let Some(s) = self.prefs.last_emu_settings.clone() {
                emu.populate(&s);
            }
        }
        emu.refresh_patched(scan);
        self.emu = Some(emu);
        self.wiz.step = Step::Emulator;
        self.page = super::action::Page::Wizard;
        self.focus = None;
        self.emu_side_scans();
        self.hydrate_emu();
    }

    pub(super) fn go_to_emulator_step(&mut self) {
        let Some(dir) = self.wiz.result_dir.clone() else {
            return;
        };
        let app_id = self.wiz.main_app_id().unwrap_or_default();
        let emu = EmuState::new(dir.clone(), app_id);
        self.spawn(async move {
            let r = smd_core::ops::emulator::scan_game_dir(&dir).await;
            apply(move |app| {
                let scan = r.unwrap_or_default();
                app.enter_emulator(emu, scan, true);
            })
        });
    }
}

fn extra_button(buf: &mut Buffer, ctx: &mut Ctx, col: &mut Col, label: String, fid: Fid, action: Action) {
    let r = col.next(1);
    let w = (widgets::width(&label) + 4).min(r.width);
    widgets::button(buf, ctx, r.x, r.y, w, &ButtonSpec::new(label, fid, action, Btn::Secondary));
}

fn extra_buttons(buf: &mut Buffer, ctx: &mut Ctx, col: &mut Col, specs: Vec<ButtonSpec>) {
    let rows = widgets::button_rows(&specs, col.w);
    let r = col.next(rows);
    widgets::buttons_wrapped(buf, ctx, r, &specs);
}

fn extra_hint(buf: &mut Buffer, col: &mut Col, text: &str) {
    let text = crate::i18n::strip_html(text);
    let h = widgets::wrap_height(&text, col.w);
    let r = col.next(h);
    hint(buf, r, &text);
}

fn extra_input(buf: &mut Buffer, ctx: &mut Ctx, col: &mut Col, input: &mut crate::ui::input::TextInput, label: &str, placeholder: &str, fid: Fid, id: InputId) {
    let r = col.next(3);
    widgets::input(buf, ctx, r, input, InputSpec { label, placeholder, fid, id, error: false });
}

fn render_extras(e: &mut EmuState, buf: &mut Buffer, ctx: &mut Ctx, col: &mut Col, tick: u64) {
    use super::emu_extras::{EXTRA_MODS, EXTRA_NETWORK, EXTRA_PROFILE, EXTRA_SAVES};
    let x = &mut e.extras;
    match e.section {
        EXTRA_SAVES => {
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.saves.folder"));
            if x.saves.is_empty() {
                extra_hint(buf, col, &t("emulator.saves.none"));
            }
            for (i, f) in x.saves.iter().enumerate() {
                let meta = if f.exists {
                    tf("emulator.saves.meta", &[("files", &f.files), ("size", &widgets::fmt_bytes(f.size_bytes)), ("date", &f.modified.and_then(|m| chrono::DateTime::from_timestamp(m as i64, 0)).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_else(|| "-".into()))])
                } else {
                    t("emulator.saves.empty")
                };
                let place = t(&format!("emulator.saves.place.{}", if f.portable { "portable" } else { f.place.as_str() }));
                let r = col.next(1);
                widgets::radio(buf, ctx, r, x.save_idx == i, &format!("{} [{}]", f.path, place), Fid::idx("emu.save", i), Action::EmuSaveSelect(i));
                let r = col.next(1);
                widgets::text(buf, Rect::new(r.x + 4, r.y, r.width.saturating_sub(4), 1), &meta, theme::muted());
            }
            extra_hint(buf, col, &t("emulator.saves.hint"));
            let zip_label = t("tui.emu.extras.zipPath");
            extra_input(buf, ctx, col, &mut x.zip_path, &zip_label, "~/saves-backup.zip", Fid::new("emu.extraZip"), InputId::EmuExtraZip);
            let exists = x.saves.get(x.save_idx).is_some_and(|f| f.exists);
            extra_buttons(buf, ctx, col, vec![
                ButtonSpec::new(t("emulator.saves.open"), Fid::new("emu.savesOpen"), Action::EmuSavesOpen, Btn::Secondary).enabled(exists),
                ButtonSpec::new(t("tui.emu.extras.backup"), Fid::new("emu.savesBackup"), Action::EmuSavesBackup, Btn::Secondary).enabled(exists),
                ButtonSpec::new(t("tui.emu.extras.restore"), Fid::new("emu.savesRestore"), Action::EmuSavesRestore, Btn::Secondary).enabled(!x.saves.is_empty()),
            ]);
            col.gap(1);
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.achievements.title"));
            let rows = x.ach.as_ref().map(|a| a.rows.clone()).unwrap_or_default();
            let stats = x.ach.as_ref().map(|a| a.stats_files).unwrap_or(0);
            if rows.is_empty() {
                extra_hint(buf, col, &t("emulator.achievements.none"));
            } else {
                let earned = rows.iter().filter(|r| r.earned).count();
                extra_hint(buf, col, &tf("emulator.achievements.count", &[("earned", &earned), ("total", &rows.len())]));
                for a in rows.iter().take(200) {
                    let r = col.next(1);
                    let mark = if a.earned { "✓" } else { "·" };
                    let name = if a.hidden && !a.earned { t("emulator.achievements.hidden") } else { a.display_name.clone() };
                    widgets::text(buf, r, &format!("{} {}", crate::ui::glyphs::text(mark), name), if a.earned { theme::success() } else { theme::dim() });
                }
            }
            extra_buttons(buf, ctx, col, vec![
                ButtonSpec::new(t("emulator.achievements.resetAll"), Fid::new("emu.achReset"), Action::EmuAchResetAll, Btn::Secondary).enabled(rows.iter().any(|r| r.earned)),
                ButtonSpec::new(t("emulator.achievements.resetStats"), Fid::new("emu.statsReset"), Action::EmuStatsReset, Btn::Secondary).enabled(stats > 0),
            ]);
        }
        EXTRA_PROFILE => {
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.profile.title"));
            let file_label = t("tui.emu.extras.filePath");
            extra_input(buf, ctx, col, &mut x.asset_path, &file_label, "~/picture.png", Fid::new("emu.extraAsset"), InputId::EmuExtraAsset);
            extra_hint(buf, col, &t("tui.emu.extras.fileHint"));
            let rows: [(&'static str, String, Option<String>, String); 4] = [
                ("avatar", t("emulator.profile.avatar"), x.assets.avatar.clone(), t("emulator.profile.avatarHint")),
                ("font", t("emulator.profile.font"), x.assets.font.clone(), t("emulator.profile.overlayHint")),
                ("achievement", t("emulator.profile.achievementSound"), x.assets.achievement_sound.as_ref().map(|_| t("emulator.profile.ownSound")), String::new()),
                ("friend", t("emulator.profile.friendSound"), x.assets.friend_sound.as_ref().map(|_| t("emulator.profile.ownSound")), String::new()),
            ];
            for (ri, (kind, label, value, hint_text)) in rows.into_iter().enumerate() {
                col.gap(1);
                let r = col.next(1);
                let current = value.clone().unwrap_or_else(|| {
                    if kind == "font" { t("emulator.profile.defaultFont") } else if kind == "avatar" { "-".into() } else { t("emulator.profile.noSound") }
                });
                widgets::text(buf, r, &format!("{}: {}", label, current), theme::text());
                if !hint_text.is_empty() {
                    extra_hint(buf, col, &hint_text);
                }
                let mut specs = vec![ButtonSpec::new(t("tui.emu.extras.useFile"), Fid::idx("emu.assetSet", ri), Action::EmuAssetSet(kind), Btn::Secondary).enabled(!x.sound_busy)];
                if value.is_some() {
                    specs.push(ButtonSpec::new(t("emulator.profile.remove"), Fid::idx("emu.assetClear", ri), Action::EmuAssetClear(kind), Btn::Secondary).enabled(!x.sound_busy));
                }
                extra_buttons(buf, ctx, col, specs);
            }
        }
        EXTRA_NETWORK => {
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.network.title"));
            let label = t("emulator.network.broadcasts");
            extra_input(buf, ctx, col, &mut x.broadcasts, &label, "100.64.0.2, 100.64.0.3", Fid::new("emu.broadcasts"), InputId::EmuBroadcasts);
            extra_hint(buf, col, &t("emulator.network.broadcastsHint"));
            extra_button(buf, ctx, col, t("emulator.network.save"), Fid::new("emu.broadcastsSave"), Action::EmuBroadcastsSave);
            col.gap(1);
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.network.lobbyTitle"));
            if e.edit_mode || e.apply_complete || e.scan.iter().any(|f| f.is_patched) {
                extra_hint(buf, col, &t("emulator.network.lobbyHint"));
                extra_button(buf, ctx, col, t("emulator.network.lobbyStart"), Fid::new("emu.lobby"), Action::EmuLobbyConnect(false));
            } else {
                extra_hint(buf, col, &t("emulator.network.lobbyLater"));
            }
        }
        EXTRA_MODS => {
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.mods.title"));
            if x.mods.is_empty() {
                extra_hint(buf, col, &t("emulator.mods.empty"));
            }
            let label = t("emulator.mods.remove");
            let bw = widgets::width(&label) + 4;
            for (i, m) in x.mods.iter().enumerate() {
                let r = col.next(1);
                let meta = tf("emulator.mods.meta", &[("id", &m.id), ("files", &m.files), ("size", &widgets::fmt_bytes(m.size_bytes))]);
                widgets::text(buf, Rect::new(r.x, r.y, r.width.saturating_sub(bw + 2), 1), &format!("{} · {}", m.title, meta), theme::text());
                widgets::button(buf, ctx, r.x + r.width.saturating_sub(bw), r.y, bw, &ButtonSpec::new(label.clone(), Fid::idx("emu.modRemove", i), Action::EmuModRemove(i), Btn::Secondary));
            }
            col.gap(1);
            let r = col.next(1);
            widgets::heading(buf, r, &t("emulator.mods.add"));
            let id_label = t("emulator.mods.idPlaceholder");
            extra_input(buf, ctx, col, &mut x.mod_id, &id_label, "123456789", Fid::new("emu.modId"), InputId::EmuModId);
            let path_label = t("tui.emu.extras.modPath");
            extra_input(buf, ctx, col, &mut x.mod_path, &path_label, "~/mods/my_mod", Fid::new("emu.modPath"), InputId::EmuModPath);
            extra_hint(buf, col, &t("emulator.mods.hint"));
            extra_button(buf, ctx, col, t("tui.emu.extras.addMod"), Fid::new("emu.modAdd"), Action::EmuModAdd);
        }
        _ => {}
    }
    if let Some((tone, msg)) = &x.status {
        col.gap(1);
        let h = widgets::status_height(msg, col.w).min(8);
        let r = col.next(h);
        widgets::status(buf, r, *tone, msg, tick);
    }
    col.gap(1);
}

struct Col {
    x: u16,
    w: u16,
    y: u16,
}

impl Col {
    fn next(&mut self, h: u16) -> Rect {
        let r = Rect::new(self.x, self.y, self.w, h);
        self.y += h;
        r
    }

    fn gap(&mut self, h: u16) {
        self.y += h;
    }
}

fn default_selection(scan: &[ScannedFile]) -> std::collections::HashSet<String> {
    let depots: std::collections::HashSet<String> = scan
        .iter()
        .map(|f| depot_folder(&f.path))
        .filter(|d| !d.is_empty())
        .collect();
    if depots.len() > 1 {
        let best = pick_default_depot(scan);
        scan.iter()
            .filter(|f| Some(depot_folder(&f.path)) == best)
            .map(|f| f.path.clone())
            .collect()
    } else {
        scan.iter().map(|f| f.path.clone()).collect()
    }
}

fn role_label(role: &str) -> String {
    let key = format!("depots.role_{}", role);
    let s = t(&key);
    if s == key {
        role.to_string()
    } else {
        s
    }
}

fn emu_error_hint(err: &str) -> String {
    let lower = err.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    let key = if has(&[
        "os error 225",
        "virus",
        "unwanted software",
        "unerwünschte software",
    ]) {
        "emulator.hintAntivirusFile"
    } else if has(&[
        "os error 5)",
        "os error 13)",
        "access is denied",
        "zugriff verweigert",
        "permission denied",
    ]) {
        "emulator.hintPermission"
    } else if has(&[
        "github fetch failed",
        "github returned http",
        "download returned http",
        "error sending request",
        "steamless download",
        "not present in release",
    ]) {
        "emulator.hintDownload"
    } else {
        return String::new();
    };
    format!("\n\n{}", t(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emu_error_hints_match_common_failures() {
        crate::i18n::set_language("en");
        assert!(
            emu_error_hint("copy emulator binary: Access is denied. (os error 5)")
                .contains("protected place")
        );
        assert!(emu_error_hint("Operation did not complete successfully because the file contains a virus (os error 225)")
            .contains("antivirus"));
        assert!(
            emu_error_hint("GitHub fetch failed: error sending request for url").contains("GitHub")
        );
        assert!(emu_error_hint("generate_interfaces failed: bad file").is_empty());
    }

    fn file(path: &str, platform: Platform, arch: &str) -> ScannedFile {
        ScannedFile {
            path: path.into(),
            platform,
            arch: arch.into(),
            is_patched: false,
            loader: None,
        }
    }

    #[test]
    fn extracts_depot_folder() {
        assert_eq!(
            depot_folder("/dl/220 - HL2/depots/221 - Content/bin/steam_api.dll"),
            "221 - Content"
        );
        assert_eq!(depot_folder("C:\\dl\\depots\\5\\steam_api64.dll"), "5");
        assert_eq!(depot_folder("/games/x/steam_api.dll"), "");
    }

    #[test]
    fn prefers_host_platform_depot() {
        let files = vec![
            file("/d/depots/1/steam_api.dll", Platform::Windows, "x32"),
            file("/d/depots/2/libsteam_api.so", Platform::Linux, "x64"),
            file("/d/depots/3/steam_api64.dll", Platform::Windows, "x64"),
        ];
        let best = pick_default_depot(&files).unwrap();
        if cfg!(target_os = "linux") {
            assert_eq!(best, "2");
        } else {
            assert_eq!(best, "3");
        }
    }

    #[test]
    fn single_depot_selects_everything() {
        let files = vec![
            file("/d/depots/1/steam_api.dll", Platform::Windows, "x32"),
            file("/d/depots/1/steam_api64.dll", Platform::Windows, "x64"),
        ];
        assert_eq!(default_selection(&files).len(), 2);
    }
}
