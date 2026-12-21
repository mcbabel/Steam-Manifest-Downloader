use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use steam_vent::ConnectionTrait;
use steam_vent_proto::steammessages_clientserver_appinfo::{
    cmsg_client_picsproduct_info_request::PackageInfo, CMsgClientPICSProductInfoRequest,
    CMsgClientPICSProductInfoResponse,
};

use super::binary_kv::{parse_binary_kv, Kv};
use super::steam_pics::{DepotMetadata, DepotRole, PackageExclusion};
use super::steam_session::SteamSession;
use super::{steam_store_api, AppState};

fn ids(table: &Kv, key: &str) -> Option<HashSet<u32>> {
    let Kv::Table(values) = table.get(key)? else {
        return None;
    };
    values
        .iter()
        .map(|(_, v)| v.text()?.parse::<u32>().ok().filter(|&id| id != 0))
        .collect()
}

fn package_depots(bytes: &[u8], package: u32, app: u32) -> Option<HashSet<u32>> {
    let body = bytes.strip_prefix(&1u32.to_le_bytes())?;
    if !body.ends_with(&[8, 8]) {
        return None;
    }
    let root = parse_binary_kv(body)?;
    let table = root.get(&package.to_string())?;
    if table.get("packageid")?.text()?.parse::<u32>().ok()? != package || !ids(table, "appids")?.contains(&app) {
        return None;
    }
    ids(table, "depotids").filter(|list| !list.is_empty())
}

fn base_depot(m: &DepotMetadata) -> bool {
    !m.shared_install && m.dlc_app_id.is_none() && !matches!(m.role, DepotRole::Dlc | DepotRole::Redistributable)
}

fn comparable_groups(depots: &[DepotMetadata]) -> Vec<Vec<usize>> {
    let mut groups = std::collections::HashMap::<_, Vec<usize>>::new();
    for (i, depot) in depots.iter().enumerate().filter(|(_, depot)| base_depot(depot)) {
        let target = (&depot.oslist, &depot.osarch, &depot.language, depot.low_violence);
        groups.entry(target).or_default().push(i);
    }
    groups.into_values().filter(|group| group.len() > 1).collect()
}

fn apply_packages(depots: &mut [DepotMetadata], groups: &[Vec<usize>], packages: &[HashSet<u32>]) {
    if packages.is_empty() {
        return;
    }
    for group in groups {
        let mut counts = vec![0; group.len()];
        let covered = packages.iter().all(|package| {
            let mut found = false;
            for (count, &i) in counts.iter_mut().zip(group) {
                if depots[i].depot_id.parse::<u32>().is_ok_and(|id| package.contains(&id)) {
                    *count += 1;
                    found = true;
                }
            }
            found
        });
        if !covered {
            continue;
        }
        for (&i, count) in group.iter().zip(counts) {
            depots[i].package_exclusion = if count == 0 {
                Some(PackageExclusion::Other)
            } else if count < packages.len() {
                Some(PackageExclusion::Review)
            } else {
                None
            };
        }
    }
}

async fn fetch(state: &AppState, session: &SteamSession, app: u32) -> Option<Vec<HashSet<u32>>> {
    let info = steam_store_api::get_game_info(&state.http_client, &state.steam_cache, &app.to_string())
        .await
        .ok()??;
    if info.packages.is_empty() || info.packages.len() > 64 {
        return None;
    }
    let conn = session.connection().await.ok()?;
    let request = CMsgClientPICSProductInfoRequest {
        packages: info
            .packages
            .iter()
            .map(|&id| PackageInfo {
                packageid: Some(id),
                ..Default::default()
            })
            .collect(),
        single_response: Some(true),
        meta_data_only: Some(false),
        ..Default::default()
    };
    let reply: CMsgClientPICSProductInfoResponse = conn.job(request).await.ok()?;
    if reply.response_pending() || !reply.unknown_packageids.is_empty() {
        return None;
    }
    info.packages
        .iter()
        .map(|&id| {
            let item = reply
                .packages
                .iter()
                .find(|p| p.packageid == Some(id) && !p.missing_token())?;
            package_depots(item.buffer(), id, app)
        })
        .collect()
}

pub(super) async fn annotate(state: &AppState, session: Arc<SteamSession>, app: u32, depots: &mut [DepotMetadata]) {
    let groups = comparable_groups(depots);
    if groups.is_empty() {
        return;
    }
    if let Ok(Some(packages)) = tokio::time::timeout(Duration::from_secs(5), fetch(state, &session, app)).await {
        apply_packages(depots, &groups, &packages);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::depot_select::{prefs_from_settings, recommend, SkipReason};
    use serde_json::json;

    fn package(id: u32, app: u32, depots: &[u32]) -> Vec<u8> {
        fn number(b: &mut Vec<u8>, name: &str, value: u32) {
            b.push(2);
            b.extend_from_slice(name.as_bytes());
            b.push(0);
            b.extend_from_slice(&value.to_le_bytes());
        }
        let mut b = 1u32.to_le_bytes().to_vec();
        b.extend_from_slice(format!("\0{id}\0").as_bytes());
        number(&mut b, "packageid", id);
        b.extend_from_slice(b"\0appids\0");
        number(&mut b, "0", app);
        b.extend_from_slice(b"\x08\0depotids\0");
        for (i, depot) in depots.iter().enumerate() {
            number(&mut b, &i.to_string(), *depot);
        }
        b.extend_from_slice(&[8, 8, 8]);
        b
    }

    fn classify(depots: &mut [DepotMetadata], packages: &[HashSet<u32>]) {
        let groups = comparable_groups(depots);
        apply_packages(depots, &groups, packages);
    }

    fn base(id: u32) -> DepotMetadata {
        serde_json::from_value(json!({"depotId":id.to_string(),"role":"shared_content"})).unwrap()
    }

    #[test]
    fn uses_only_complete_package_records_for_the_requested_app() {
        let bytes = package(7, 11, &[75, 38, 22]);
        assert_eq!(package_depots(&bytes, 7, 11), Some(HashSet::from([75, 38, 22])));
        assert!(package_depots(&bytes, 999, 11).is_none());
        assert!(package_depots(&bytes, 7, 999).is_none());
        assert!(package_depots(&package(7, 11, &[]), 7, 11).is_none());
        for len in 0..bytes.len() - 1 {
            assert!(package_depots(&bytes[..len], 7, 11).is_none());
        }
    }

    #[test]
    fn membership_follows_package_data_for_any_number_or_order_of_depots() {
        for first in [11, 130, 800_001] {
            let ids = [first + 19, first, first + 31, first + 8, first + 6];
            let mut meta = ids.map(base);
            let candidates = ids.map(|id| id.to_string());
            let wanted = [ids[0], ids[3], ids[4]];
            let data = package_depots(&package(81, 92, &wanted), 81, 92).unwrap();
            classify(&mut meta, &[data]);
            let selected = recommend(&meta, &candidates, &prefs_from_settings(&Default::default(), "de"));
            assert_eq!(selected.selected, wanted.map(|id| id.to_string()));
            assert!(!selected.review_package);
            assert!(selected.skipped.iter().all(|d| d.reason == SkipReason::OtherPackage));
        }
    }

    #[test]
    fn shared_installers_and_dlc_are_not_inferred_from_edition_membership() {
        let mut meta = [base(12), base(44), base(86), base(21)];
        meta[2].shared_install = true;
        meta[3].role = DepotRole::Dlc;
        meta[3].dlc_app_id = Some(70);
        classify(&mut meta, &[HashSet::from([44, 21]), HashSet::from([44, 86])]);
        assert_eq!(meta[0].package_exclusion, Some(PackageExclusion::Other));
        assert!(meta[1..].iter().all(|d| d.package_exclusion.is_none()));
    }

    #[test]
    fn platform_only_package_lists_cannot_exclude_shared_files_or_languages() {
        let mut meta = [base(12), base(44), base(86), base(21)];
        meta[0].oslist = Some("linux".into());
        meta[1].language = Some("german".into());
        classify(&mut meta, &[HashSet::from([12])]);
        assert!(meta.iter().all(|d| d.package_exclusion.is_none()));
    }

    #[test]
    fn conflicting_packages_require_review_instead_of_joining_variants() {
        let mut meta = [base(82), base(93), base(46)];
        classify(&mut meta, &[HashSet::from([82, 93]), HashSet::from([93, 46])]);
        let selected = recommend(
            &meta,
            &["46".into(), "82".into(), "93".into()],
            &prefs_from_settings(&Default::default(), "de"),
        );
        assert_eq!(selected.selected, ["93"]);
        assert!(selected.review_package);
        assert!(selected.skipped.iter().all(|d| d.reason == SkipReason::PackageChoice));
    }

    #[test]
    fn missing_or_unrelated_packages_do_not_remove_base_content() {
        let mut meta = [base(12), base(66)];
        classify(&mut meta, &[]);
        classify(&mut meta, &[HashSet::from([12]), HashSet::from([23])]);
        assert!(meta.iter().all(|d| d.package_exclusion.is_none()));
    }
}
