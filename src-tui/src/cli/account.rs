use super::*;

fn print_qr(url: &str) {
    use std::io::IsTerminal;
    let tty = std::io::stdout().is_terminal();
    match smd_core::services::steam_auth::qr_text(url, !tty) {
        Ok(lines) => {
            for line in lines {
                if tty {
                    outln!("  \x1b[30;47m{}\x1b[0m", line);
                } else {
                    outln!("  {}", line);
                }
            }
        }
        Err(e) => errln!("{}", tf("tui.cli.error", &[("message", &e)])),
    }
    outln!("  {}", url);
}

fn storage_line(info: &smd_core::services::steam_account::AccountInfo, dir: &std::path::Path) -> String {
    use smd_core::services::steam_account::Storage;
    match info.storage {
        Storage::Keychain => t("tui.cli.loginStoredKeychain"),
        Storage::File => tf(
            "tui.cli.loginStoredFile",
            &[("path", &dir.join("steam-login.json").display())],
        ),
        Storage::Session => t("tui.cli.loginStoredSession"),
    }
}

pub async fn login(dir: PathBuf, args: LoginArgs) -> i32 {
    use smd_core::ops::account::{self, QrStatus};
    let _ = tokio::fs::create_dir_all(&dir).await;
    let core = AppState::new();
    if let Some(info) = account::status(&core, &dir).await {
        outln!("{}", tf("tui.cli.loginReplacing", &[("name", &info.account_name)]));
    }
    outln!("{}", t("tui.cli.loginIntro"));
    outln!("{}", t("tui.cli.loginRisk"));
    outln!();
    let mut restarts = 0;
    let qr = match account::start_qr(&core).await {
        Ok(q) => q,
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    print_qr(&qr.challenge_url);
    let mut interval = qr.interval_secs;
    let mut told_scanned = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
    loop {
        tokio::time::sleep(std::time::Duration::from_secs_f32(interval)).await;
        if tokio::time::Instant::now() > deadline {
            account::cancel_qr(&core).await;
            errln!("{}", tf("tui.cli.error", &[("message", &t("tui.cli.loginTimeout"))]));
            return 1;
        }
        match account::poll_qr(&core, &dir, args.store_file).await {
            Ok(QrStatus::Waiting { scanned, qr }) => {
                if scanned && !told_scanned {
                    told_scanned = true;
                    outln!("{}", t("tui.cli.loginScanned"));
                }
                if let Some(q) = qr {
                    outln!("{}", t("tui.cli.loginNewCode"));
                    print_qr(&q.challenge_url);
                    interval = q.interval_secs;
                }
            }
            Ok(QrStatus::Done { account: info }) => {
                outln!("{}", tf("tui.cli.loginDone", &[("name", &info.account_name)]));
                outln!("{}", storage_line(&info, &dir));
                if info.storage == smd_core::services::steam_account::Storage::Session {
                    account::logout(&core, &dir).await;
                    return 1;
                }
                return 0;
            }
            Ok(QrStatus::Expired) if restarts < 3 => {
                restarts += 1;
                match account::start_qr(&core).await {
                    Ok(q) => {
                        outln!("{}", t("tui.cli.loginNewCode"));
                        print_qr(&q.challenge_url);
                        interval = q.interval_secs;
                        told_scanned = false;
                    }
                    Err(e) => {
                        errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                        return 1;
                    }
                }
            }
            Ok(QrStatus::Expired) | Ok(QrStatus::Idle) => {
                errln!("{}", tf("tui.cli.error", &[("message", &t("tui.cli.loginTimeout"))]));
                return 1;
            }
            Err(e) => {
                account::cancel_qr(&core).await;
                errln!("{}", tf("tui.cli.error", &[("message", &e)]));
                return 1;
            }
        }
    }
}

pub async fn logout(dir: PathBuf) -> i32 {
    let core = AppState::new();
    match smd_core::ops::account::status(&core, &dir).await {
        Some(info) => {
            smd_core::ops::account::logout(&core, &dir).await;
            outln!("{}", tf("tui.cli.logoutDone", &[("name", &info.account_name)]));
        }
        None => outln!("{}", t("tui.cli.accountNone")),
    }
    0
}

pub async fn account(dir: PathBuf, args: AccountArgs) -> i32 {
    let core = AppState::new();
    let result = if args.check {
        smd_core::ops::account::check(&core, &dir).await
    } else {
        Ok(smd_core::ops::account::status(&core, &dir).await)
    };
    match result {
        Ok(info) if args.json => {
            println!("{}", serde_json::json!({ "signedIn": info.is_some(), "account": info }));
            0
        }
        Ok(Some(info)) => {
            outln!("{}", tf("tui.cli.accountSignedIn", &[("name", &info.account_name), ("id", &info.steam_id)]));
            outln!("{}", storage_line(&info, &dir));
            if let Some(exp) = info.expires_at.and_then(|e| chrono::DateTime::from_timestamp(e, 0)) {
                outln!("{}", tf("tui.cli.accountExpires", &[("date", &exp.format("%Y-%m-%d"))]));
            }
            if args.check {
                outln!("{}", t("tui.cli.accountCheckOk"));
            }
            0
        }
        Ok(None) => {
            outln!("{}", t("tui.cli.accountNone"));
            0
        }
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            1
        }
    }
}

pub async fn branches(dir: PathBuf, args: BranchesArgs) -> i32 {
    let core = AppState::new();
    let (signed_in, list) = match smd_core::ops::account::branches(&core, &dir, args.app_id).await {
        Ok(l) => (l.signed_in, l.branches),
        Err(e) => {
            errln!("{}", tf("tui.cli.error", &[("message", &e)]));
            return 1;
        }
    };
    if args.json {
        println!("{}", serde_json::json!({ "appId": args.app_id, "signedIn": signed_in, "branches": list }));
        return 0;
    }
    outln!("{}", tf("tui.cli.branchesTitle", &[("app", &args.app_id)]));
    for b in &list {
        let mut tags = Vec::new();
        if b.password_required {
            tags.push(t("tui.cli.branchesPassword"));
        }
        tags.push(t(if b.available { "tui.cli.branchesAvailable" } else { "tui.cli.branchesLocked" }));
        let updated = chrono::DateTime::from_timestamp(b.time_updated as i64, 0)
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_default();
        outln!(
            "  {:<24} {:>10}  {}  [{}]{}",
            b.name,
            b.build_id,
            updated,
            tags.join(", "),
            if b.description.is_empty() { String::new() } else { format!("  {}", b.description) }
        );
    }
    if !signed_in {
        outln!("{}", t("tui.cli.branchesHintLogin"));
    }
    0
}
