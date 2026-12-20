mod view;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use smd_core::services::{depot_select, embedded_tools};
use smd_core::services::settings::{self as settings_service, TelemetryConsent};

use super::action::{Action, BrowsePurpose, InputId, ListId, ScrollTarget, SettingToggle};
use super::state::*;
use super::{apply, hint, App, Modal, VERSION};
use crate::i18n::{self, t, tf};
use crate::term;
use crate::theme::{self, ThemeMode};
use crate::ui::widgets::{self, Btn, ButtonSpec, InputSpec, Tone};
use crate::ui::{take_bottom, take_top, Ctx, Fid, Kind, ScrollView};

const TABS: [&str; 6] = [
    "tui.settings.tabGeneral",
    "tui.settings.tabDownloads",
    "settings.depotSources",
    "tui.settings.tabKeys",
    "account.title",
    "tui.settings.tabAbout",
];

pub fn build_info(settings: &settings_service::Settings) -> Vec<(String, String)> {
    let channel = option_env!("SMD_BUILD_CHANNEL").unwrap_or("dev-local");
    let channel_label = match channel {
        "stable" => t("settings.channelStable"),
        "dev" => t("settings.channelDev"),
        "dev-local" => t("settings.channelDevLocal"),
        other => other.to_string(),
    };
    vec![
        (t("settings.debugInfoChannel"), channel_label),
        (t("settings.debugInfoVersion"), VERSION.to_string()),
        (
            t("settings.debugInfoCommit"),
            option_env!("SMD_GIT_SHA").unwrap_or("unknown").to_string(),
        ),
        (
            t("settings.debugInfoBuildDate"),
            option_env!("SMD_BUILD_DATE")
                .unwrap_or("unknown")
                .to_string(),
        ),
        (
            t("settings.debugInfoProfile"),
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
            .to_string(),
        ),
        (
            t("settings.debugInfoPlatform"),
            format!(
                "{} / {} (TUI) · {}",
                std::env::consts::OS,
                std::env::consts::ARCH,
                smd_core::services::telemetry::package_kind()
            ),
        ),
        (
            t("settings.debugInfoDiagnosticId"),
            if settings.telemetry_consent == TelemetryConsent::Accepted {
                smd_core::services::telemetry::diagnostic_id(&settings.installation_id)
            } else {
                t("settings.diagnosticIdOff")
            },
        ),
    ]
}

const ISSUE_URL: &str = "https://github.com/MCbabel/Steam-Manifest-Downloader/issues/new";

fn query_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

pub fn bug_report_url(settings: &settings_service::Settings) -> String {
    let os = match std::env::consts::OS {
        "windows" => "Windows",
        "linux" => "Linux",
        "macos" => "macOS",
        other => other,
    };
    let engine = if settings.use_native_downloader {
        "native"
    } else {
        "ddm"
    };
    let diagnostic = if settings.telemetry_consent == TelemetryConsent::Accepted {
        smd_core::services::telemetry::diagnostic_id(&settings.installation_id)
    } else {
        "statistics off".to_string()
    };
    let environment = [
        format!(
            "App version: {} ({}, {})",
            VERSION,
            option_env!("SMD_BUILD_CHANNEL").unwrap_or("dev-local"),
            option_env!("SMD_GIT_SHA").unwrap_or("unknown")
        ),
        format!(
            "Platform: {}/{}, {} (terminal)",
            std::env::consts::OS,
            std::env::consts::ARCH,
            smd_core::services::telemetry::package_kind()
        ),
        format!("Engine: {}", engine),
        format!("Language: {}", i18n::language()),
        format!("Diagnostic ID: {}", diagnostic),
    ]
    .join("\n");
    let fields = [
        ("template", "bug_report.yml".to_string()),
        ("title", "[Bug] ".to_string()),
        ("version", VERSION.to_string()),
        ("os", os.to_string()),
        ("environment", environment),
        ("extra", "Sent from the terminal version.".to_string()),
    ];
    let query = fields
        .iter()
        .map(|(k, v)| format!("{}={}", k, query_escape(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{}", ISSUE_URL, query)
}

impl App {
    pub(super) fn dispatch_settings(&mut self, a: &Action) -> bool {
        match a {
            Action::SettingsTab(i) => {
                self.set.tab = *i;
                self.set.scroll = 0;
                self.focus = Some(Fid::idx("settings.tab", *i));
            }
            Action::SettingsToggle(which) => {
                let d = &mut self.set.draft;
                match which {
                    SettingToggle::AutoUpdate => d.auto_update = !d.auto_update,
                    SettingToggle::NativeDownloader => {
                        d.use_native_downloader = !d.use_native_downloader
                            || !embedded_tools::AVAILABLE
                    }
                    SettingToggle::CancelKeepFiles => d.cancel_keep_files = !d.cancel_keep_files,
                    SettingToggle::AutoSelectDepots => {
                        d.auto_select_depots = !d.auto_select_depots
                    }
                    SettingToggle::AutoStartDownload => {
                        d.auto_start_download = !d.auto_start_download
                    }
                    SettingToggle::IncludeDlc => d.include_dlc = !d.include_dlc,
                    SettingToggle::LatestManifests => d.latest_manifests = !d.latest_manifests,
                    SettingToggle::RemoteUpdates => d.remote_updates = !d.remote_updates,
                    SettingToggle::Behavior => {
                        if self.settings.telemetry_consent != TelemetryConsent::Accepted {
                            self.toast(Tone::Info, t("tui.settings.behaviorNeedsTelemetry"));
                            return true;
                        }
                        let accept = self.settings.telemetry_behavior != TelemetryConsent::Accepted;
                        self.dispatch(Action::BehaviorAnswer(accept));
                        return true;
                    }
                    SettingToggle::Telemetry => {
                        let accept = self.settings.telemetry_consent != TelemetryConsent::Accepted;
                        let dir = self.data_dir.clone();
                        self.spawn(async move {
                            let r =
                                smd_core::ops::consent::set_telemetry_consent(&dir, accept).await;
                            let s = settings_service::load_settings(&dir).await;
                            apply(move |app| {
                                if let Err(e) = r {
                                    app.toast(Tone::Error, e);
                                }
                                if accept {
                                    app.emit("consent_accepted", None);
                                }
                                app.settings.telemetry_consent = s.telemetry_consent.clone();
                                app.settings.installation_id = s.installation_id.clone();
                                app.set.draft.telemetry_consent = s.telemetry_consent;
                                app.set.draft.installation_id = s.installation_id;
                            })
                        });
                        return true;
                    }
                }
                self.set.dirty = true;
            }
            Action::SettingsLanguage(code) => self.set_language(code),
            Action::SettingsPlatform(p) => {
                let mut list = depot_select::parse_platforms(&self.set.draft.target_platform);
                if p.is_empty() {
                    list.clear();
                } else if let Some(i) = list.iter().position(|x| x == p) {
                    list.remove(i);
                } else {
                    list.push(p.to_string());
                }
                self.set.draft.target_platform = depot_select::parse_platforms(&list.join(",")).join(",");
                self.set.dirty = true;
            }
            Action::SettingsServer(step) => {
                let regions = smd_core::services::cdn_servers::REGIONS;
                let n = regions.len() as i32 + 2;
                let cur = if self.set.server_custom {
                    n - 1
                } else {
                    regions.iter().position(|(c, _)| *c == self.set.draft.download_region).map(|i| i as i32 + 1).unwrap_or(0)
                };
                let next = (cur + step).rem_euclid(n);
                self.set.server_custom = next == n - 1;
                self.set.draft.download_region = if next == 0 || next == n - 1 { 0 } else { regions[(next - 1) as usize].0 };
                self.set.dirty = true;
            }
            Action::SettingsFolderStyle(style) => {
                self.set.draft.folder_style = style.to_string();
                self.set.dirty = true;
            }
            Action::SettingsGameMedia(m) => {
                self.set.draft.game_data_media = m.to_string();
                self.set.dirty = true;
            }
            Action::SettingsGameLanguage(step) => {
                let list = depot_select::STEAM_LANGUAGES;
                let n = list.len() as i32 + 1;
                let cur = list
                    .iter()
                    .position(|l| *l == self.set.draft.game_language)
                    .map(|i| i as i32 + 1)
                    .unwrap_or(0);
                let next = (cur + step).rem_euclid(n);
                self.set.draft.game_language = if next == 0 {
                    String::new()
                } else {
                    list[(next - 1) as usize].to_string()
                };
                self.set.dirty = true;
            }
            Action::SettingsTheme(mode) => {
                if self.prefs.theme != *mode {
                    self.emit("theme_toggled", Some(serde_json::json!({ "to": format!("{:?}", mode).to_lowercase() })));
                }
                self.prefs.theme = *mode;
                theme::apply(*mode);
                self.save_prefs();
            }
            Action::SettingsAddSource => {
                let raw = self.set.source_add.trimmed();
                match self.validate_source(&raw, &self.settings.depot_sources) {
                    Err(e) => self.set.source_error = Some(e),
                    Ok(()) => {
                        self.set.source_error = None;
                        self.set.source_add.clear();
                        let mut s = self.settings.clone();
                        s.depot_sources.push(raw);
                        self.persist_settings(s);
                    }
                }
            }
            Action::SettingsRemoveSource(i) => {
                let Some(url) = self.settings.depot_sources.get(*i).cloned() else {
                    return true;
                };
                if self.settings.pristine_default_sources.contains(&url) {
                    self.queue_modal(Modal::confirm(
                        t("modals.removeDefaultSource.title"),
                        t("modals.removeDefaultSource.body"),
                        t("modals.removeDefaultSource.yes"),
                        t("modals.removeDefaultSource.no"),
                        true,
                        Action::SettingsRemoveSourceConfirmed(*i),
                    ));
                } else {
                    self.remove_source_now(*i);
                }
            }
            Action::SettingsRemoveSourceConfirmed(i) => {
                self.close_modal();
                self.remove_source_now(*i);
            }
            Action::SettingsSave => self.save_settings_page(),
            Action::SettingsRevert => {
                let s = self.settings.clone();
                let mh = self.prefs.mh_api_key.clone();
                self.set.load(&s, &mh);
                self.set.status = None;
            }
            Action::CopyBuildInfo => {
                let text = build_info(&self.settings)
                    .into_iter()
                    .map(|(k, v)| format!("{}: {}", k, v))
                    .collect::<Vec<_>>()
                    .join("\n");
                term::copy_to_clipboard(&text);
                if self.settings.telemetry_consent == TelemetryConsent::Accepted {
                    self.emit("diagnostics_copied", None);
                }
                self.toast(Tone::Success, t("tui.settings.copied"));
            }
            Action::ReportBug => {
                let url = bug_report_url(&self.settings);
                super::modal::open_url(&url);
                term::copy_to_clipboard(&url);
                self.emit("bug_report_opened", Some(serde_json::json!({ "source": "tui", "diag": true, "log": false })));
                self.toast(Tone::Info, tf("tui.settings.reportBugOpened", &[("url", &url)]));
            }
            Action::CheckUpdates => self.check_updates(true),
            Action::CheckSteamDir => {
                let path = self.set.inputs[SETTING_STEAM].trimmed();
                self.set.steam_status = Some((Tone::Busy, t("steamLibrary.detecting")));
                self.spawn(async move {
                    let probe = path.clone();
                    let r = tokio::task::spawn_blocking(move || {
                        if probe.is_empty() {
                            smd_core::services::steam_library::detect_steam()
                        } else {
                            smd_core::services::steam_library::check_steam_dir(&probe)
                        }
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
                    apply(move |app| {
                        app.set.steam_status = Some(match r {
                            Ok(inst) => (
                                Tone::Success,
                                tf(
                                    if path.is_empty() { "settings.steamPathAuto" } else { "settings.steamPathFound" },
                                    &[
                                        ("dir", &inst.steam_dir),
                                        ("name", &inst.persona_name.clone().unwrap_or(inst.user_id3.clone())),
                                    ],
                                ),
                            ),
                            Err(e) => (Tone::Error, i18n::localize_error(&e)),
                        });
                    })
                });
            }
            Action::TestProxy => {
                let proxy = self.set.inputs[SETTING_PROXY].trimmed();
                let key = if proxy.is_empty() { "settings.proxyTestingDirect" } else { "settings.proxyTesting" };
                self.set.proxy_status = Some((Tone::Busy, t(key)));
                self.spawn(async move {
                    let r = smd_core::services::net::test_proxy(&proxy).await;
                    apply(move |app| {
                        let kind = smd_core::services::telemetry::proxy_kind(&proxy);
                        app.emit("proxy_tested", Some(match &r {
                            Ok(_) => serde_json::json!({ "proxy": kind, "ok": true }),
                            Err(e) => serde_json::json!({ "proxy": kind, "ok": false, "key": i18n::error_key(e).unwrap_or_else(|| "unmatched".into()) }),
                        }));
                        app.set.proxy_status = Some(match r {
                            Ok(res) => (
                                Tone::Success,
                                tf(
                                    if res.proxy.is_some() { "settings.proxyOk" } else { "settings.proxyOkDirect" },
                                    &[("ms", &res.millis)],
                                ),
                            ),
                            Err(e) => (
                                Tone::Error,
                                tf(
                                    if proxy.is_empty() { "settings.proxyFailedDirect" } else { "settings.proxyFailed" },
                                    &[("error", &e)],
                                ),
                            ),
                        });
                    })
                });
            }
            _ => return false,
        }
        true
    }

    fn remove_source_now(&mut self, idx: usize) {
        if idx >= self.settings.depot_sources.len() {
            return;
        }
        let mut s = self.settings.clone();
        s.depot_sources.remove(idx);
        self.persist_settings(s);
        let n = self.settings.depot_sources.len();
        if self.set.source_selected >= n {
            self.set.source_selected = n.saturating_sub(1);
        }
    }

    fn save_settings_page(&mut self) {
        let inputs: Vec<String> = self.set.inputs.iter().map(|i| i.trimmed()).collect();
        if smd_core::services::speed_limit::parse_speed_limit(&inputs[SETTING_SPEED]).is_err() {
            self.set.status = Some((Tone::Error, t("settings.speedLimitInvalid")));
            return;
        }
        let server_custom = self.set.server_custom;
        if server_custom {
            if let Err(e) = smd_core::services::cdn_servers::parse_custom(&inputs[SETTING_SERVER]) {
                self.set.status = Some((Tone::Error, i18n::localize_error(&e)));
                return;
            }
        }
        let draft = self.set.draft.clone();
        let sources = self.settings.depot_sources.clone();
        let old_default = self.settings.download_location.clone();
        self.prefs.mh_api_key = inputs[SETTING_MH].clone();
        self.wiz.mh_key.set(inputs[SETTING_MH].clone());
        self.save_prefs();
        let dir = self.data_dir.clone();
        self.spawn(async move {
            let mut s = settings_service::load_settings(&dir).await;
            let before = serde_json::to_value(&s).unwrap_or_default();
            if !inputs[SETTING_DOWNLOAD_DIR].is_empty() {
                s.download_location = inputs[SETTING_DOWNLOAD_DIR].clone();
            }
            s.native_chunk_concurrency = inputs[SETTING_CHUNKS]
                .parse()
                .ok()
                .filter(|n| *n > 0)
                .unwrap_or(16);
            s.max_retries = inputs[SETTING_RETRIES].parse().unwrap_or(3);
            s.dd_extra_args = if inputs[SETTING_DD_ARGS].is_empty() {
                vec!["-max-downloads".into(), "8".into(), "-verify-all".into()]
            } else {
                inputs[SETTING_DD_ARGS]
                    .split_whitespace()
                    .map(String::from)
                    .collect()
            };
            s.download_speed_limit = inputs[SETTING_SPEED].clone();
            s.proxy = inputs[SETTING_PROXY].clone();
            s.steam_path = inputs[SETTING_STEAM].clone();
            s.hubcap_api_key = inputs[SETTING_HUBCAP].clone();
            s.ryuu_api_key = inputs[SETTING_RYUU].clone();
            s.steam_web_api_key = inputs[SETTING_WEBAPI].clone();
            s.download_region = if server_custom { 0 } else { draft.download_region };
            s.download_server = if server_custom { inputs[SETTING_SERVER].clone() } else { String::new() };
            s.game_data_media = draft.game_data_media.clone();
            s.auto_update = draft.auto_update;
            s.use_native_downloader = draft.use_native_downloader;
            s.cancel_keep_files = draft.cancel_keep_files;
            s.folder_style = draft.folder_style.clone();
            s.auto_select_depots = draft.auto_select_depots;
            s.auto_start_download = draft.auto_start_download;
            s.latest_manifests = draft.latest_manifests;
            s.include_dlc = draft.include_dlc;
            s.target_platform = draft.target_platform.clone();
            s.game_language = draft.game_language.clone();
            s.depot_sources = sources;
            let r = settings_service::save_settings(&dir, &s).await;
            let after = serde_json::to_value(&s).unwrap_or_default();
            let changed: Vec<String> = after
                .as_object()
                .map(|m| m.iter().filter(|(k, v)| before.get(k.as_str()) != Some(v)).map(|(k, _)| k.clone()).collect())
                .unwrap_or_default();
            apply(move |app| match r {
                Ok(()) => {
                    if !changed.is_empty() {
                        app.emit("settings_saved", Some(serde_json::json!({ "keys": changed })));
                    }
                    if app.wiz.download_dir.trimmed() == old_default {
                        app.wiz.download_dir.set(s.download_location.clone());
                    }
                    app.settings = s.clone();
                    if !s.auto_select_depots || !s.auto_start_download {
                        app.wiz.auto_start_at = None;
                    }
                    if !s.auto_select_depots {
                        app.wiz.depot_choice = None;
                    } else if !app.wiz.depot_touched && app.wiz.step == super::action::Step::Select
                        && changed.iter().any(|key| matches!(key.as_str(), "auto_select_depots" | "target_platform" | "game_language" | "include_dlc"))
                    {
                        app.wiz.depot_include_dlc = None;
                        app.apply_auto_selection(true);
                    }
                    let mh = app.prefs.mh_api_key.clone();
                    app.set.load(&s, &mh);
                    app.set.status = Some((Tone::Success, t("tui.settings.saved")));
                    app.redetect_steam();
                }
                Err(e) => app.set.status = Some((Tone::Error, i18n::localize_error(&e))),
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bug_report_url_fills_the_issue_form() {
        let url = bug_report_url(&settings_service::Settings::default());
        assert!(url.starts_with("https://github.com/MCbabel/Steam-Manifest-Downloader/issues/new?template=bug_report.yml&title=%5BBug%5D+&version="));
        assert!(url.contains("&environment="));
        assert!(!url.contains(' '));
        assert!(!url.contains('\n'));
        assert_eq!(query_escape("a b/ü\n"), "a+b%2F%C3%BC%0A");
    }
}
