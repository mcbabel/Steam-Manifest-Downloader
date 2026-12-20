use serde::{Deserialize, Serialize};

use crate::services::settings::Settings;
use crate::services::steam_pics::{DepotMetadata, DepotRole};

pub const STEAM_LANGUAGES: &[&str] = &[
    "english",
    "german",
    "french",
    "italian",
    "spanish",
    "latam",
    "schinese",
    "tchinese",
    "japanese",
    "koreana",
    "russian",
    "polish",
    "brazilian",
    "portuguese",
    "turkish",
    "ukrainian",
    "czech",
    "dutch",
    "danish",
    "finnish",
    "norwegian",
    "swedish",
    "hungarian",
    "romanian",
    "thai",
    "vietnamese",
    "greek",
    "bulgarian",
    "arabic",
    "indonesian",
];

pub const PLATFORMS: &[&str] = &["windows", "linux", "macos"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prefs {
    pub platforms: Vec<String>,
    pub language: String,
    pub include_dlc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    OtherPlatform,
    Arch32,
    OtherLanguage,
    RegionalVariant,
    LowViolence,
    Dlc,
    OptionalDlc,
    Redistributable,
    NoKey,
}

impl SkipReason {
    pub fn key(self) -> &'static str {
        match self {
            SkipReason::OtherPlatform => "other_platform",
            SkipReason::Arch32 => "arch32",
            SkipReason::OtherLanguage => "other_language",
            SkipReason::RegionalVariant => "regional_variant",
            SkipReason::LowViolence => "low_violence",
            SkipReason::Dlc => "dlc",
            SkipReason::OptionalDlc => "optional_dlc",
            SkipReason::Redistributable => "redistributable",
            SkipReason::NoKey => "no_key",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skipped {
    #[serde(rename = "depotId")]
    pub depot_id: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Selection {
    pub selected: Vec<String>,
    pub skipped: Vec<Skipped>,
    pub platform: String,
    pub language: String,
    pub known: bool,
    #[serde(default)]
    pub fallback: bool,
}

pub fn host_platform() -> &'static str {
    if cfg!(target_os = "linux") {
        "linux"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "windows"
    }
}

pub fn steam_language(code: &str) -> &'static str {
    let lower = code.trim().to_ascii_lowercase();
    if let Some(found) = STEAM_LANGUAGES.iter().find(|l| **l == lower) {
        return found;
    }
    match lower.split(['_', '-', '.']).next().unwrap_or("") {
        "de" => "german",
        "fr" => "french",
        "it" => "italian",
        "es" => "spanish",
        "ja" => "japanese",
        "ko" => "koreana",
        "ru" => "russian",
        "pl" => "polish",
        "pt" => "portuguese",
        "tr" => "turkish",
        "uk" => "ukrainian",
        "cs" => "czech",
        "nl" => "dutch",
        "zh" => "schinese",
        _ => "english",
    }
}

pub fn parse_platforms(raw: &str) -> Vec<String> {
    let wanted: Vec<String> = raw
        .split(',')
        .map(|p| match p.trim().to_ascii_lowercase().as_str() {
            "mac" | "osx" => "macos".to_string(),
            other => other.to_string(),
        })
        .collect();
    PLATFORMS
        .iter()
        .filter(|p| wanted.iter().any(|w| w == *p))
        .map(|p| p.to_string())
        .collect()
}

pub fn platform_label(platforms: &[String]) -> String {
    if platforms.is_empty() {
        "auto".to_string()
    } else {
        platforms.join(",")
    }
}

pub fn prefs_from_settings(settings: &Settings, ui_language: &str) -> Prefs {
    let mut platforms = parse_platforms(&settings.target_platform);
    if platforms.is_empty() {
        platforms.push(host_platform().to_string());
    }
    let language = if settings.game_language.trim().is_empty() {
        let ui = if settings.language.is_empty() {
            ui_language
        } else {
            &settings.language
        };
        steam_language(ui).to_string()
    } else {
        steam_language(&settings.game_language).to_string()
    };
    Prefs {
        platforms,
        language,
        include_dlc: settings.include_dlc,
    }
}

fn os_list(meta: &DepotMetadata) -> Vec<String> {
    meta.oslist
        .as_deref()
        .unwrap_or("")
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .map(|s| {
            if s == "mac" || s == "osx" {
                "macos".to_string()
            } else {
                s
            }
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn language_of(meta: &DepotMetadata) -> Option<String> {
    meta.language
        .as_deref()
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| !l.is_empty())
}

pub fn unique_depots<T>(items: &mut Vec<T>, id: impl Fn(&T) -> &str) {
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    items.retain(|d| seen.insert(id(d).to_owned()));
}

fn regional_alternatives(candidates: &[String]) -> Vec<&'static str> {
    const INTERNATIONAL: [&str; 2] = ["2054971", "2054973"];
    const JAPAN: [&str; 2] = ["2054972", "2054974"];
    let has = |id: &str| candidates.iter().any(|candidate| candidate == id);
    if INTERNATIONAL.iter().all(|id| has(id)) {
        return JAPAN.to_vec();
    }
    if JAPAN.iter().all(|id| has(id)) {
        return INTERNATIONAL.to_vec();
    }
    INTERNATIONAL.into_iter().zip(JAPAN)
        .filter_map(|(intl, jp)| (has(intl) && has(jp)).then_some(jp))
        .collect()
}

pub fn recommend(meta: &[DepotMetadata], candidates: &[String], prefs: &Prefs) -> Selection {
    let index: std::collections::HashMap<_, _> = meta.iter().map(|m| (m.depot_id.as_str(), m)).collect();
    let find = |id: &str| index.get(id).copied();
    let alternatives = regional_alternatives(candidates);
    let eligible = |m: &DepotMetadata| {
        !m.shared_install && !m.low_violence
            && (m.role != DepotRole::Dlc || (prefs.include_dlc && !m.optional_dlc))
            && !alternatives.contains(&m.depot_id.as_str())
    };
    let known: Vec<(&String, &DepotMetadata)> = candidates
        .iter()
        .filter_map(|id| find(id).filter(|m| eligible(m)).map(|m| (id, m)))
        .collect();

    let available: Vec<String> = PLATFORMS
        .iter()
        .filter(|p| known.iter().any(|(_, m)| os_list(m).iter().any(|o| o == *p)))
        .map(|p| p.to_string())
        .collect();
    let mut chosen: Vec<String> = prefs.platforms.iter().filter(|p| available.contains(p)).cloned().collect();
    let fallback = chosen.is_empty() && !available.is_empty();
    if chosen.is_empty() {
        let pick = if available.iter().any(|p| p == "windows") {
            "windows".to_string()
        } else {
            available
                .first()
                .cloned()
                .or_else(|| prefs.platforms.first().cloned())
                .unwrap_or_else(|| host_platform().to_string())
        };
        chosen.push(pick);
    }
    let platform = chosen.join(",");

    let on_platform = |m: &DepotMetadata| {
        let list = os_list(m);
        list.is_empty() || list.iter().any(|o| chosen.contains(o))
    };
    let has_64 = |p: &str| {
        known.iter().any(|(_, m)| {
            m.osarch.as_deref() == Some("64") && {
                let list = os_list(m);
                list.is_empty() || list.iter().any(|o| o == p)
            }
        })
    };
    let only_32_where_64 = |m: &DepotMetadata| {
        if m.osarch.as_deref() != Some("32") {
            return false;
        }
        let list = os_list(m);
        let covered: Vec<&String> = if list.is_empty() {
            chosen.iter().collect()
        } else {
            chosen.iter().filter(|p| list.contains(p)).collect()
        };
        !covered.is_empty() && covered.iter().all(|p| has_64(p))
    };
    let languages: Vec<String> = known
        .iter()
        .filter(|(_, m)| on_platform(m))
        .filter_map(|(_, m)| language_of(m))
        .collect();
    let has_neutral = known.iter().any(|(_, m)| on_platform(m) && language_of(m).is_none());
    let language = if languages.contains(&prefs.language) {
        prefs.language.clone()
    } else if languages.iter().any(|l| l == "english") {
        "english".to_string()
    } else if has_neutral || languages.is_empty() {
        prefs.language.clone()
    } else {
        languages[0].clone()
    };

    let mut selected = Vec::new();
    let mut skipped = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for id in candidates {
        if !seen.insert(id) {
            continue;
        }
        if alternatives.contains(&id.as_str()) {
            skipped.push(Skipped { depot_id: id.clone(), reason: SkipReason::RegionalVariant });
            continue;
        }
        let Some(m) = find(id) else {
            selected.push(id.clone());
            continue;
        };
        let reason = if m.shared_install {
            Some(SkipReason::Redistributable)
        } else if !on_platform(m) {
            Some(SkipReason::OtherPlatform)
        } else if only_32_where_64(m) {
            Some(SkipReason::Arch32)
        } else if language_of(m).is_some_and(|l| l != language) {
            Some(SkipReason::OtherLanguage)
        } else if m.low_violence {
            Some(SkipReason::LowViolence)
        } else if m.role == DepotRole::Dlc && m.optional_dlc {
            Some(SkipReason::OptionalDlc)
        } else if m.role == DepotRole::Dlc && !prefs.include_dlc {
            Some(SkipReason::Dlc)
        } else {
            None
        };
        match reason {
            Some(reason) => skipped.push(Skipped {
                depot_id: id.clone(),
                reason,
            }),
            None => selected.push(id.clone()),
        }
    }

    Selection {
        selected,
        skipped,
        platform,
        language,
        known: candidates.iter().any(|id| find(id).is_some()),
        fallback,
    }
}

pub fn recommend_keyed(
    meta: &[DepotMetadata],
    candidates: &[String],
    has_key: impl Fn(&str) -> bool,
    prefs: &Prefs,
) -> Selection {
    let redist: std::collections::HashSet<_> = meta.iter().filter(|m| m.shared_install).map(|m| m.depot_id.as_str()).collect();
    let mut unique = candidates.to_vec();
    unique_depots(&mut unique, String::as_str);
    let (keyed, keyless): (Vec<String>, Vec<String>) =
        unique.into_iter().partition(|id| has_key(id) || redist.contains(id.as_str()));
    if keyed.iter().all(|id| redist.contains(id.as_str())) || keyless.is_empty() {
        return recommend(meta, candidates, prefs);
    }
    let mut selection = recommend(meta, &keyed, prefs);
    selection
        .skipped
        .extend(keyless.into_iter().map(|depot_id| Skipped {
            depot_id,
            reason: SkipReason::NoKey,
        }));
    selection
}

pub fn chosen_dlcs(
    meta: &[DepotMetadata],
    main_app_id: &str,
    all_app_ids: &[String],
    selected_depots: &[String],
    include_dlc: Option<bool>,
) -> Vec<String> {
    let mut chosen: Vec<String> = meta
        .iter()
        .filter(|m| selected_depots.contains(&m.depot_id))
        .filter_map(|m| m.dlc_app_id)
        .map(|id| id.to_string())
        .filter(|id| id != main_app_id)
        .collect();
    if include_dlc.unwrap_or(!chosen.is_empty()) {
        let with_depots: Vec<String> = meta
            .iter()
            .filter_map(|m| m.dlc_app_id)
            .map(|id| id.to_string())
            .collect();
        chosen.extend(
            all_app_ids
                .iter()
                .filter(|id| *id != main_app_id)
                .filter(|id| !with_depots.contains(id))
                .filter(|id| !selected_depots.contains(id))
                .cloned(),
        );
    }
    chosen.sort_by_key(|id| id.parse::<u64>().unwrap_or(u64::MAX));
    chosen.dedup();
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depot(id: &str, role: DepotRole) -> DepotMetadata {
        DepotMetadata {
            depot_id: id.to_string(),
            name: None,
            dlc_app_id: None,
            oslist: None,
            osarch: None,
            language: None,
            manifest_gid: None,
            manifest_size: None,
            role,
            low_violence: false,
            optional_dlc: false,
            shared_install: false,
        }
    }

    fn platform(id: &str, os: &str, arch: Option<&str>) -> DepotMetadata {
        let mut d = depot(id, DepotRole::Platform);
        d.oslist = Some(os.to_string());
        d.osarch = arch.map(str::to_string);
        d
    }

    fn language(id: &str, lang: &str) -> DepotMetadata {
        let mut d = depot(id, DepotRole::Language);
        d.language = Some(lang.to_string());
        d
    }

    fn prefs(platform: &str, language: &str) -> Prefs {
        Prefs {
            platforms: parse_platforms(platform),
            language: language.to_string(),
            include_dlc: true,
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn reason(sel: &Selection, id: &str) -> Option<SkipReason> {
        sel.skipped
            .iter()
            .find(|s| s.depot_id == id)
            .map(|s| s.reason)
    }

    #[test]
    fn picks_host_platform_and_language_like_steam() {
        let meta = vec![
            depot("11", DepotRole::SharedContent),
            platform("12", "windows", Some("64")),
            platform("13", "windows", Some("32")),
            platform("14", "linux", None),
            language("15", "german"),
            language("16", "french"),
        ];
        let sel = recommend(
            &meta,
            &ids(&["11", "12", "13", "14", "15", "16"]),
            &prefs("windows", "german"),
        );
        assert_eq!(sel.selected, ids(&["11", "12", "15"]));
        assert_eq!(reason(&sel, "13"), Some(SkipReason::Arch32));
        assert_eq!(reason(&sel, "14"), Some(SkipReason::OtherPlatform));
        assert_eq!(reason(&sel, "16"), Some(SkipReason::OtherLanguage));
        assert_eq!(sel.platform, "windows");
        assert_eq!(sel.language, "german");
    }

    #[test]
    fn several_platforms_keep_the_right_arch_on_each() {
        let meta = vec![
            depot("11", DepotRole::SharedContent),
            platform("12", "windows", Some("64")),
            platform("13", "windows", Some("32")),
            platform("14", "linux", Some("32")),
            platform("15", "macos", None),
        ];
        let sel = recommend(&meta, &ids(&["11", "12", "13", "14", "15"]), &prefs("windows,linux", "english"));
        assert_eq!(sel.selected, ids(&["11", "12", "14"]));
        assert_eq!(reason(&sel, "13"), Some(SkipReason::Arch32));
        assert_eq!(reason(&sel, "15"), Some(SkipReason::OtherPlatform));
        assert_eq!(sel.platform, "windows,linux");
        assert!(!sel.fallback);
    }

    #[test]
    fn falls_back_when_no_wanted_platform_exists() {
        let meta = vec![platform("2", "windows", None), platform("3", "macos", None)];
        let sel = recommend(&meta, &ids(&["2", "3"]), &prefs("linux", "english"));
        assert_eq!(sel.selected, ids(&["2"]));
        assert_eq!(sel.platform, "windows");
        assert!(sel.fallback);
        assert_eq!(parse_platforms(" Linux, mac ,bogus,windows"), ids(&["windows", "linux", "macos"]));
        assert_eq!(platform_label(&[]), "auto");
    }

    #[test]
    fn skips_depots_without_a_key() {
        let meta = vec![
            depot("1", DepotRole::SharedContent),
            platform("2", "windows", Some("64")),
            platform("3", "windows", Some("64")),
        ];
        let sel = recommend_keyed(
            &meta,
            &ids(&["1", "2", "3"]),
            |id| id != "3",
            &prefs("windows", "english"),
        );
        assert_eq!(sel.selected, ids(&["1", "2"]));
        assert_eq!(reason(&sel, "3"), Some(SkipReason::NoKey));
    }

    #[test]
    fn keeps_all_depots_when_none_has_a_key() {
        let meta = vec![
            depot("1", DepotRole::SharedContent),
            platform("2", "windows", None),
        ];
        let sel = recommend_keyed(&meta, &ids(&["1", "2"]), |_| false, &prefs("windows", "english"));
        assert_eq!(sel.selected, ids(&["1", "2"]));
        assert!(sel.skipped.is_empty());
    }

    #[test]
    fn linux_without_native_build_falls_back_to_windows() {
        let meta = vec![
            depot("1", DepotRole::SharedContent),
            platform("2", "windows", None),
            platform("3", "macos", None),
        ];
        let sel = recommend(&meta, &ids(&["1", "2", "3"]), &prefs("linux", "english"));
        assert_eq!(sel.platform, "windows");
        assert_eq!(sel.selected, ids(&["1", "2"]));
    }

    #[test]
    fn linux_build_is_preferred_on_linux() {
        let meta = vec![platform("2", "windows", None), platform("3", "linux", None)];
        let sel = recommend(&meta, &ids(&["2", "3"]), &prefs("linux", "english"));
        assert_eq!(sel.selected, ids(&["3"]));
    }

    #[test]
    fn missing_language_falls_back_to_english() {
        let meta = vec![language("5", "english"), language("6", "french")];
        let sel = recommend(&meta, &ids(&["5", "6"]), &prefs("windows", "german"));
        assert_eq!(sel.language, "english");
        assert_eq!(sel.selected, ids(&["5"]));
    }

    #[test]
    fn a_redistributable_without_key_is_not_counted_as_missing_key() {
        let mut redist = depot("3", DepotRole::Redistributable);
        redist.shared_install = true;
        let meta = vec![depot("1", DepotRole::SharedContent), redist];
        let all = ids(&["1", "3"]);
        let sel = recommend_keyed(&meta, &all, |id| id == "1", &prefs("windows", "english"));
        assert_eq!(sel.selected, ids(&["1"]));
        assert_eq!(reason(&sel, "3"), Some(SkipReason::Redistributable));
    }

    #[test]
    fn dlc_rules_and_special_depots() {
        let mut dlc = depot("20", DepotRole::Dlc);
        dlc.dlc_app_id = Some(99);
        let mut optional = dlc.clone();
        optional.depot_id = "21".to_string();
        optional.optional_dlc = true;
        let mut gore = depot("22", DepotRole::SharedContent);
        gore.low_violence = true;
        let mut redist = depot("23", DepotRole::SharedContent);
        redist.shared_install = true;
        let meta = vec![
            depot("1", DepotRole::SharedContent),
            dlc,
            optional,
            gore,
            redist,
        ];
        let all = ids(&["1", "20", "21", "22", "23", "77"]);
        let sel = recommend(&meta, &all, &prefs("windows", "english"));
        assert_eq!(sel.selected, ids(&["1", "20", "77"]));
        assert_eq!(reason(&sel, "21"), Some(SkipReason::OptionalDlc));
        assert_eq!(reason(&sel, "22"), Some(SkipReason::LowViolence));
        assert_eq!(reason(&sel, "23"), Some(SkipReason::Redistributable));
        let mut no_dlc = prefs("windows", "english");
        no_dlc.include_dlc = false;
        let sel = recommend(&meta, &all, &no_dlc);
        assert_eq!(reason(&sel, "20"), Some(SkipReason::Dlc));
    }

    #[test]
    fn unknown_metadata_keeps_everything() {
        let sel = recommend(&[], &ids(&["1", "2"]), &prefs("windows", "english"));
        assert_eq!(sel.selected, ids(&["1", "2"]));
        assert!(!sel.known);
    }

    #[test]
    fn dragons_dogma_2_uses_the_international_pair_from_package_941848() {
        let all = ids(&["2054974", "2054971", "2054973", "2054972", "2054971", "2054974"]);
        let meta: Vec<_> = all.iter().map(|id| depot(id, DepotRole::SharedContent)).collect();
        for language in ["german", "english", "japanese"] {
            let choice = recommend_keyed(&meta, &all, |_| true, &prefs("linux", language));
            assert_eq!(choice.selected, ids(&["2054971", "2054973"]));
            assert_eq!(choice.skipped.len(), 2);
            for id in ["2054972", "2054974"] {
                assert_eq!(reason(&choice, id), Some(SkipReason::RegionalVariant));
            }
        }
        let jp = ids(&["2054972", "2054974"]);
        let wanted = prefs("windows", "english");
        assert_eq!(recommend(&meta, &jp, &wanted).selected, jp);
        let jp_only = recommend_keyed(&meta, &all, |id| id != "2054973", &wanted);
        assert_eq!(jp_only.selected, ids(&["2054974", "2054972"]));
    }

    #[test]
    fn unrelated_same_size_depots_are_kept_and_excluded_content_cannot_steer_the_base_game() {
        let mut a = depot("11", DepotRole::SharedContent);
        a.manifest_size = Some(1024);
        let mut b = a.clone();
        b.depot_id = "12".into();
        let mut runtime = platform("99", "linux", Some("64"));
        runtime.shared_install = true;
        let mut dlc = platform("14", "linux", None);
        dlc.role = DepotRole::Dlc;
        let meta = vec![a, b, platform("13", "windows", Some("64")), dlc, runtime, language("15", "japanese")];
        let mut wanted = prefs("linux", "german");
        wanted.include_dlc = false;
        let choice = recommend(&meta, &ids(&["11","12","12","13","14","99","15"]), &wanted);
        assert_eq!(choice.selected, ids(&["11","12","13"]));
        assert!(choice.fallback);
        assert_eq!(reason(&choice, "15"), Some(SkipReason::OtherLanguage));
        assert!(recommend(&meta, &ids(&["14","99"]), &wanted).selected.is_empty());
    }

    #[test]
    fn maps_ui_languages() {
        assert_eq!(steam_language("de"), "german");
        assert_eq!(steam_language("en-US"), "english");
        assert_eq!(steam_language("schinese"), "schinese");
        assert_eq!(steam_language(""), "english");
    }

    #[test]
    fn dlcs_follow_the_selection() {
        let mut dlc_a = depot("31", DepotRole::Dlc);
        dlc_a.dlc_app_id = Some(300);
        let mut dlc_b = depot("41", DepotRole::Dlc);
        dlc_b.dlc_app_id = Some(400);
        let meta = vec![depot("11", DepotRole::SharedContent), dlc_a, dlc_b];
        let all = ids(&["10", "300", "400", "500", "600"]);
        assert!(chosen_dlcs(&meta, "10", &all, &ids(&["11"]), None).is_empty());
        assert!(chosen_dlcs(&meta, "10", &all, &ids(&["11"]), Some(false)).is_empty());
        assert_eq!(
            chosen_dlcs(&meta, "10", &all, &ids(&["11", "31"]), None),
            ids(&["300", "500", "600"])
        );
        assert_eq!(
            chosen_dlcs(&meta, "10", &all, &ids(&["11", "31", "41"]), Some(true)),
            ids(&["300", "400", "500", "600"])
        );
        assert_eq!(chosen_dlcs(&meta, "10", &all, &ids(&["11", "31"]), Some(false)), ids(&["300"]));
    }
}
