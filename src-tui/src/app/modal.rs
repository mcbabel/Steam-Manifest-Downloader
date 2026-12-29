mod view;

use view::{
    render_browser, render_confirm, render_help, render_language, render_consent,
    render_update, render_welcome, render_whats_new,
};

use std::path::PathBuf;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;

use super::action::SourceTab;
use super::action::{Action, BrowsePurpose, InputId, ListId, ScrollTarget};
use super::{apply, App};
use crate::i18n::{self, t, tf};
use crate::term;
use crate::theme;
use crate::ui::file_browser::{BrowseMode, FileBrowser};
use crate::ui::widgets::{self, Btn, ButtonSpec, InputSpec, Tone};
use crate::ui::{centered, Ctx, Fid, Kind};

pub struct Confirm {
    pub title: String,
    pub body: String,
    pub yes: String,
    pub no: String,
    pub danger: bool,
    pub on_yes: Action,
    pub on_no: Option<Action>,
    pub check: Option<(String, bool)>,
    pub note: Option<String>,
}

pub struct UpdateInfo {
    pub version: String,
    pub date: Option<String>,
    pub notes: String,
    pub url: Option<String>,
    pub method: String,
}

pub enum Modal {
    Confirm(Confirm),
    Browser(FileBrowser),
    Telemetry,
    Behavior,
    Language(&'static str),
    Update(UpdateInfo),
    Help,
    Welcome,
    WhatsNew(UpdateInfo),
}

impl Modal {
    pub fn confirm(
        title: String,
        body: String,
        yes: String,
        no: String,
        danger: bool,
        on_yes: Action,
    ) -> Self {
        Modal::Confirm(Confirm {
            title,
            body,
            yes,
            no,
            danger,
            on_yes,
            on_no: None,
            check: None,
            note: None,
        })
    }

    pub fn telemetry() -> Self {
        Modal::Telemetry
    }

    pub fn language(current: &'static str) -> Self {
        Modal::Language(current)
    }

    pub fn whats_new(info: &serde_json::Value) -> Self {
        match Modal::update(info) {
            Modal::Update(u) => Modal::WhatsNew(u),
            other => other,
        }
    }

    pub fn update(info: &serde_json::Value) -> Self {
        let date = info["date"]
            .as_str()
            .map(|d| d.split('T').next().unwrap_or(d).to_string());
        Modal::Update(UpdateInfo {
            version: info["version"].as_str().unwrap_or_default().to_string(),
            date,
            notes: info["body"].as_str().unwrap_or_default().to_string(),
            url: info["releaseUrl"].as_str().map(String::from),
            method: info["installMethod"].as_str().unwrap_or("self").to_string(),
        })
    }

    pub fn shortcut(&self, c: char) -> Option<Action> {
        match self {
            Modal::Confirm(c_) => match c {
                'y' | 'j' => Some(c_.on_yes.clone()),
                'n' => Some(c_.on_no.clone().unwrap_or(Action::CloseModal)),
                _ => None,
            },
            Modal::Telemetry => match c {
                'y' | 'j' | 'a' => Some(Action::TelemetryAnswer(true, true)),
                's' => Some(Action::TelemetryAnswer(true, false)),
                'n' => Some(Action::TelemetryAnswer(false, false)),
                _ => None,
            },
            Modal::Behavior => match c {
                'y' | 'j' => Some(Action::BehaviorAnswer(true)),
                'n' => Some(Action::BehaviorAnswer(false)),
                _ => None,
            },
            Modal::Browser(_) => match c {
                '.' => Some(Action::BrowserToggleHidden),
                '~' => Some(Action::BrowserHome),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn cancel_action(&self) -> Option<Action> {
        match self {
            Modal::Confirm(c) => Some(c.on_no.clone().unwrap_or(Action::CloseModal)),
            Modal::Telemetry => Some(Action::TelemetryAnswer(false, false)),
            Modal::Behavior => Some(Action::BehaviorAnswer(false)),
            Modal::Language(code) => Some(Action::LanguageChosen(code)),
            Modal::Welcome => Some(Action::WelcomeChoice("closed")),
            _ => Some(Action::CloseModal),
        }
    }
}

const fn f(name: &'static str) -> Fid {
    Fid::new(name)
}

impl App {
    pub fn open_browser(&mut self, purpose: BrowsePurpose) {
        let (mode, title, start): (BrowseMode, String, Option<PathBuf>) = match purpose {
            BrowsePurpose::UploadFile => (
                BrowseMode::File {
                    exts: vec!["lua", "st", "json", "csv", "vdf", "txt"],
                },
                t("tui.browse.luaTitle"),
                non_empty(self.wiz.upload_path.value()),
            ),
            BrowsePurpose::KeyFile => (
                BrowseMode::File {
                    exts: vec!["json", "csv", "vdf", "txt"],
                },
                t("select.keyFilesFilter"),
                None,
            ),
            BrowsePurpose::PatchDir => (
                BrowseMode::Dir,
                t("patchOnly.folderDialogTitle"),
                non_empty(self.wiz.patch_dir.value()),
            ),
            BrowsePurpose::DownloadDir => (
                BrowseMode::Dir,
                t("tui.browse.downloadTitle"),
                non_empty(self.wiz.download_dir.value()),
            ),
            BrowsePurpose::SettingsDownloadDir => (
                BrowseMode::Dir,
                t("tui.browse.downloadTitle"),
                non_empty(self.set.inputs[super::state::SETTING_DOWNLOAD_DIR].value()),
            ),
            BrowsePurpose::DepotManifest(_) => (
                BrowseMode::File {
                    exts: vec!["manifest"],
                },
                t("depots.uploadManifest"),
                None,
            ),
            BrowsePurpose::ShortcutExe | BrowsePurpose::SteamExe => (
                BrowseMode::File {
                    exts: if self.shortcut_supported {
                        vec!["exe"]
                    } else {
                        vec![]
                    },
                },
                t("tui.browse.exeTitle"),
                self.wiz.result_dir.as_deref().and_then(non_empty),
            ),
        };
        let fb = FileBrowser::open(purpose, mode, title, start.as_deref());
        self.show_modal(Modal::Browser(fb));
    }

    pub fn browser_activate(&mut self, idx: usize) {
        let picked = match self.modal.as_mut() {
            Some(Modal::Browser(fb)) => {
                fb.selected = idx;
                let p = fb.activate(idx);
                p.map(|p| (fb.purpose, p))
            }
            _ => None,
        };
        if let Some((purpose, path)) = picked {
            self.close_modal();
            self.on_browsed(purpose, path);
        }
    }

    fn on_browsed(&mut self, purpose: BrowsePurpose, path: PathBuf) {
        let s = path.to_string_lossy().to_string();
        match purpose {
            BrowsePurpose::UploadFile => {
                self.wiz.upload_path.set(s);
                self.dispatch(Action::LoadUpload);
            }
            BrowsePurpose::KeyFile => self.apply_key_file(s),
            BrowsePurpose::PatchDir => {
                self.wiz.patch_dir.set(s);
                self.wiz.patch_error = None;
            }
            BrowsePurpose::DownloadDir => self.wiz.download_dir.set(s),
            BrowsePurpose::SettingsDownloadDir => {
                self.set.inputs[super::state::SETTING_DOWNLOAD_DIR].set(s);
                self.set.dirty = true;
            }
            BrowsePurpose::DepotManifest(i) => self.set_depot_manifest(i, path),
            BrowsePurpose::ShortcutExe => self.wiz.shortcut_exe.set(s),
            BrowsePurpose::SteamExe => self.wiz.steam_exe.set(s),
        }
    }

    pub(super) fn dispatch_modal(&mut self, action: Action) {
        match action {
            Action::ModalToggleCheck => {
                if let Some(Modal::Confirm(c)) = self.modal.as_mut() {
                    if let Some((_, v)) = c.check.as_mut() {
                        *v = !*v;
                    }
                }
            }
            Action::BrowserUp => {
                if let Some(Modal::Browser(fb)) = self.modal.as_mut() {
                    fb.up();
                }
            }
            Action::BrowserHome => {
                if let Some(Modal::Browser(fb)) = self.modal.as_mut() {
                    fb.home();
                }
            }
            Action::BrowserToggleHidden => {
                if let Some(Modal::Browser(fb)) = self.modal.as_mut() {
                    fb.toggle_hidden();
                }
            }
            Action::BrowserChoose => {
                let in_path = self.focus == Some(f("modal.browser.path"));
                let picked = match self.modal.as_mut() {
                    Some(Modal::Browser(fb)) => {
                        let p = if in_path {
                            fb.submit_path()
                        } else {
                            fb.choose()
                        };
                        p.map(|p| (fb.purpose, p))
                    }
                    _ => None,
                };
                if let Some((purpose, path)) = picked {
                    self.close_modal();
                    self.on_browsed(purpose, path);
                }
            }
            Action::TelemetryAnswer(accept, behavior) => {
                self.close_modal();
                let dir = self.data_dir.clone();
                self.spawn(async move {
                    let r = smd_core::ops::consent::set_telemetry_consent(&dir, accept).await;
                    if accept {
                        let _ = smd_core::ops::consent::set_behavior_consent(&dir, behavior).await;
                    }
                    apply(move |app| {
                        if r.is_ok() && accept {
                            app.emit("consent_accepted", None);
                            app.emit("app_start", Some(serde_json::json!({ "locale": crate::i18n::language() })));
                            app.toast(Tone::Success, t("modals.behavior.thanks"));
                        }
                        app.reload_settings();
                    })
                });
            }
            Action::BehaviorAnswer(accept) => {
                self.close_modal();
                let dir = self.data_dir.clone();
                self.spawn(async move {
                    let _ = smd_core::ops::consent::set_behavior_consent(&dir, accept).await;
                    apply(move |app| {
                        app.emit("behavior_consent", Some(serde_json::json!({ "accept": accept })));
                        if accept {
                            app.toast(Tone::Success, t("modals.behavior.thanks"));
                        }
                        app.reload_settings();
                    })
                });
            }
            Action::WelcomeChoice(choice) => {
                self.close_modal();
                self.emit("welcome_choice", Some(serde_json::json!({ "choice": choice })));
                let tab = match choice {
                    "upload" => Some(SourceTab::Upload),
                    "search" => Some(SourceTab::Search),
                    "patch" => Some(SourceTab::PatchOnly),
                    _ => None,
                };
                if let Some(tab) = tab {
                    self.dispatch(Action::SourceTab(tab));
                }
            }
            Action::LanguageChosen(code) => {
                self.close_modal();
                self.set_language(code);
            }
            Action::UpdateSkip => {
                if let Some(Modal::Update(u)) = &self.modal {
                    self.prefs.skipped_update = Some(u.version.clone());
                    self.save_prefs();
                }
                self.emit("update_dismissed", Some(serde_json::json!({ "action": "skip" })));
                self.close_modal();
            }
            Action::WhatsNewOpen => {
                if let Some(Modal::WhatsNew(u)) = &self.modal {
                    if let Some(url) = &u.url {
                        open_url(url);
                        term::copy_to_clipboard(url);
                        self.toast(Tone::Info, tf("tui.update.opened", &[("url", url)]));
                    }
                }
                self.close_modal();
            }
            Action::UpdateLater => {
                self.emit("update_dismissed", Some(serde_json::json!({ "action": "later" })));
                self.close_modal();
            }
            Action::UpdateOpen => {
                if let Some(Modal::Update(u)) = &self.modal {
                    if let Some(url) = &u.url {
                        self.emit("update_installed", Some(serde_json::json!({ "via": "release_page" })));
                        open_url(url);
                        term::copy_to_clipboard(url);
                        self.toast(Tone::Info, tf("tui.update.opened", &[("url", url)]));
                    }
                }
                self.close_modal();
            }
            _ => {}
        }
    }

    pub fn set_language(&mut self, code: &'static str) {
        i18n::set_language(code);
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let mut s = smd_core::services::settings::load_settings(&dir).await;
            s.language = code.to_string();
            let _ = smd_core::services::settings::save_settings(&dir, &s).await;
            apply(move |app| {
                app.settings.language = code.to_string();
                app.set.draft.language = code.to_string();
            })
        });
    }

    pub(super) fn render_modal(&mut self, buf: &mut Buffer, area: Rect, ctx: &mut Ctx) {
        let Some(modal) = self.modal.as_mut() else {
            return;
        };
        let scroll = &mut self.modal_scroll;
        match modal {
            Modal::Confirm(c) => render_confirm(buf, area, ctx, c, scroll),
            Modal::Browser(fb) => render_browser(buf, area, ctx, fb),
            Modal::Telemetry => render_consent(buf, area, ctx, false, scroll, i18n::language()),
            Modal::Behavior => render_consent(buf, area, ctx, true, scroll, i18n::language()),
            Modal::Language(code) => render_language(buf, area, ctx, code),
            Modal::Update(u) => render_update(buf, area, ctx, u),
            Modal::Help => render_help(buf, area, ctx, scroll),
            Modal::Welcome => render_welcome(buf, area, ctx),
            Modal::WhatsNew(u) => render_whats_new(buf, area, ctx, u),
        }
    }
}

fn non_empty(s: &str) -> Option<PathBuf> {
    let s = s.trim();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

pub fn open_url(url: &str) {
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", url]);
        c
    };
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    let _ = cmd
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn release_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let image = c == '!' && chars.get(i + 1) == Some(&'[');
        if c == '[' || image {
            let start = if image { i + 2 } else { i + 1 };
            let mut depth = 1;
            let mut k = start;
            while k < chars.len() && depth > 0 {
                match chars[k] {
                    '[' => depth += 1,
                    ']' => depth -= 1,
                    _ => {}
                }
                k += 1;
            }
            if depth == 0 && chars.get(k) == Some(&'(') {
                if let Some(close) = chars[k..].iter().position(|&ch| ch == ')') {
                    let label: String = chars[start..k - 1].iter().collect();
                    if !image {
                        out.push_str(&release_inline(&label));
                    }
                    i = k + close + 1;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out.replace(['*', '`'], "")
}

fn markdown_to_text(md: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut skip_level = 0usize;
    for raw in md.lines() {
        let trimmed = raw.trim();
        let level = trimmed.chars().take_while(|&c| c == '#').count();
        let is_heading = level > 0 && trimmed[level..].starts_with(' ');
        if is_heading && skip_level > 0 && level <= skip_level {
            skip_level = 0;
        }
        if skip_level > 0 {
            continue;
        }
        if is_heading {
            let title = trimmed[level..].trim();
            let plain: String = title
                .chars()
                .filter(|c| c.is_alphanumeric() || c.is_whitespace())
                .collect();
            let plain = plain.trim().to_lowercase();
            if level >= 2 && (plain.ends_with("downloads") || plain.ends_with("download")) {
                skip_level = level;
                continue;
            }
            lines.push(release_inline(title));
            continue;
        }
        if trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-' || c == '*' || c == '_') {
            lines.push(String::new());
            continue;
        }
        if trimmed.starts_with('|') {
            continue;
        }
        let text = if let Some(rest) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")) {
            format!("• {}", release_inline(rest))
        } else {
            release_inline(trimmed)
        };
        if text.trim().is_empty() && !trimmed.is_empty() {
            continue;
        }
        lines.push(text.trim_end().to_string());
    }
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        if l.is_empty() && out.last().is_none_or(|p: &String| p.is_empty()) {
            continue;
        }
        out.push(l);
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_notes_drop_badges_links_and_downloads() {
        let md = "## It's here 🎉\n\nSee [the docs](https://x.y/docs) and **this** *now*.\n\n---\n\n### 🖥️ New\n\n- `smd` in the terminal, by @a in #3\n\n---\n\n### 📦 Downloads\n\n[![Win](https://img/b.svg)](https://x/setup.exe) [![Linux](https://img/c.svg)](https://x/a)\n\n| File | What |\n|---|---|\n| a | b |\n\nOn Arch: paru\n";
        let text = markdown_to_text(md);
        assert_eq!(
            text,
            "It's here 🎉\n\nSee the docs and this now.\n\n🖥️ New\n\n• smd in the terminal, by @a in #3"
        );
    }
}
