use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Preparation,
    SourceProbe,
    Login,
    Pics,
    ManifestCode,
    ManifestFetch,
    ManifestDecode,
    DepotKey,
    CdnToken,
    Chunk,
    Disk,
    Ddm,
    Unknown,
}

impl Stage {
    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Preparation => "preparation",
            Stage::SourceProbe => "source_probe",
            Stage::Login => "login",
            Stage::Pics => "pics",
            Stage::ManifestCode => "manifest_code",
            Stage::ManifestFetch => "manifest_fetch",
            Stage::ManifestDecode => "manifest_decode",
            Stage::DepotKey => "depot_key",
            Stage::CdnToken => "cdn_token",
            Stage::Chunk => "chunk",
            Stage::Disk => "disk",
            Stage::Ddm => "ddm",
            Stage::Unknown => "unknown",
        }
    }
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    SteamDirect,
    DepotSource,
    Hubcap,
    Ryuu,
    ManifestHub,
    Uploaded,
    Cached,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::SteamDirect => "steam_direct",
            SourceKind::DepotSource => "depot_source",
            SourceKind::Hubcap => "hubcap",
            SourceKind::Ryuu => "ryuu",
            SourceKind::ManifestHub => "manifesthub",
            SourceKind::Uploaded => "uploaded",
            SourceKind::Cached => "cached",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        match label {
            "steam_direct" => Some(SourceKind::SteamDirect),
            "depot_source" => Some(SourceKind::DepotSource),
            "hubcap" => Some(SourceKind::Hubcap),
            "ryuu" => Some(SourceKind::Ryuu),
            "manifesthub" => Some(SourceKind::ManifestHub),
            "uploaded" => Some(SourceKind::Uploaded),
            "cached" => Some(SourceKind::Cached),
            _ => None,
        }
    }
}

pub const NOT_FOUND: &str = "not_found";
pub const UNAUTHORIZED: &str = "unauthorized";
pub const RATE_LIMITED: &str = "rate_limited";
pub const CLIENT_ERROR: &str = "http_4xx";
pub const SERVER_ERROR: &str = "http_5xx";
pub const DISCOVERY: &str = "server_discovery";
pub const REDIRECT_LOOP: &str = "redirect";
pub const DNS: &str = "dns";
pub const CONNECT: &str = "connect";
pub const TLS: &str = "tls";
pub const TIMEOUT: &str = "timeout";
pub const BODY: &str = "body";
pub const DECODE: &str = "decode";
pub const IO: &str = "io";
pub const CANCELLED: &str = "cancelled";
pub const NO_SOURCES: &str = "no_sources_configured";
pub const NO_KEY: &str = "no_api_key";
pub const INVALID_MANIFEST: &str = "invalid_manifest_id";
pub const INVALID_ID: &str = "invalid_id";
pub const UNKNOWN: &str = "unknown";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Advice {
    pub id: &'static str,
    pub actions: &'static [&'static str],
}

impl Advice {
    pub fn to_json(self) -> serde_json::Value {
        serde_json::json!({ "id": self.id, "actions": self.actions })
    }
}

const NETWORK_CLASSES: &[&str] = &[SERVER_ERROR, CONNECT, DNS, TIMEOUT, TLS, BODY];

pub fn advice(stage: &str, class: &str) -> Advice {
    let a = |id, actions| Advice { id, actions };
    match (stage, class) {
        ("preparation", INVALID_MANIFEST | INVALID_ID) => a("invalid_selection", &["review_selection"]),
        (_, NO_KEY) => a("no_api_key", &["review_selection", "enter_mh_key"]),
        (_, NO_SOURCES) => a("no_sources", &["sources", "upload"]),
        ("source_probe", NOT_FOUND) => a("app_missing", &["sources", "upload"]),
        ("depot_key", NOT_FOUND | DECODE) => a("no_depot_key", &["review_selection"]),
        ("depot_key", UNAUTHORIZED) => a("account_no_depot_key", &["review_selection"]),
        ("chunk", DECODE) => a("chunk_decode", &["retry", "report_bug"]),
        ("cdn_token", DISCOVERY | NOT_FOUND | TIMEOUT | SERVER_ERROR) => {
            a("server_unavailable", &["retry", "server_settings"])
        }
        ("manifest_code", NOT_FOUND) | ("manifest_fetch", NOT_FOUND) => {
            a("manifest_missing", &["review_selection", "sources"])
        }
        (_, RATE_LIMITED) => a("rate_limited", &["retry"]),
        ("disk", _) => a("disk", &[]),
        (_, c) if NETWORK_CLASSES.contains(&c) => a("network", &["retry", "proxy"]),
        _ => a("unknown", &["report_bug"]),
    }
}

pub fn advice_for_diag(diag: &serde_json::Value) -> Option<Advice> {
    let outcome = diag.get("outcome").and_then(|v| v.as_str()).unwrap_or("");
    if outcome == Outcome::Complete.as_str() || outcome == Outcome::Cancelled.as_str() {
        return None;
    }
    let stage = diag.get("fail_stage").and_then(|v| v.as_str()).unwrap_or("unknown");
    let class = diag.get("fail_class").and_then(|v| v.as_str()).unwrap_or(UNKNOWN);
    if stage == "disk" && class == "folder_access" {
        return None;
    }
    Some(advice(stage, class))
}

pub fn classify_status(status: u16) -> &'static str {
    match status {
        401 | 403 => UNAUTHORIZED,
        404 | 410 => NOT_FOUND,
        429 => RATE_LIMITED,
        300..=399 => REDIRECT_LOOP,
        400..=499 => CLIENT_ERROR,
        500..=599 => SERVER_ERROR,
        _ => UNKNOWN,
    }
}

pub fn classify_transport(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        return TIMEOUT;
    }
    if err.is_connect() {
        return CONNECT;
    }
    if err.is_decode() {
        return DECODE;
    }
    if err.is_body() {
        return BODY;
    }
    if err.is_redirect() {
        return REDIRECT_LOOP;
    }
    if err.is_status() {
        return err.status().map(|s| classify_status(s.as_u16())).unwrap_or(UNKNOWN);
    }
    UNKNOWN
}

fn response_code(text: &str) -> Option<u16> {
    let detail = text.split_once("HTTP ").map(|(_, s)| s).unwrap_or(text);
    let code = if detail.starts_with("status ") {
        detail.split_once('(')?.1
    } else {
        detail.trim_start()
    };
    let digits = code.split(|c: char| !c.is_ascii_digit()).next()?;
    digits.parse().ok().filter(|code| (400..600).contains(code))
}

fn rate_limited(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("too many requests")
        || lower.contains("error code: 1015")
        || text.split(": ").any(|part| response_code(part) == Some(429))
}

pub fn classify_pipeline_error(text: &str) -> (Stage, &'static str) {
    if text.starts_with("Download folder ") {
        return (Stage::Disk, "folder_access");
    }
    let lower = text.to_ascii_lowercase();
    if lower.starts_with("invalid manifest id") || lower.starts_with("missing manifest id") {
        return (Stage::Preparation, INVALID_MANIFEST);
    }
    if lower.starts_with("invalid depot id") || lower.starts_with("invalid app id") || lower.starts_with("no depots selected") {
        return (Stage::Preparation, INVALID_ID);
    }
    if rate_limited(text) {
        let stage = if text.contains("chunk") {
            Stage::Chunk
        } else if text.contains("ManifestHub") || text.contains("manifest") {
            Stage::ManifestFetch
        } else {
            Stage::Unknown
        };
        return (stage, RATE_LIMITED);
    }

    if text.starts_with("no manifest sources configured") {
        return (Stage::SourceProbe, NO_SOURCES);
    }
    for (label, stage) in [
        ("chunk CDN returned HTTP error", Stage::Chunk),
        ("manifest CDN returned HTTP error", Stage::ManifestFetch),
        ("ManifestHub API error for depot", Stage::ManifestFetch),
        ("Manifest not found:", Stage::ManifestFetch),
    ] {
        if let Some((_, detail)) = text.split_once(label) {
            let raw = detail.split_once(": ").map_or(detail, |(_, s)| s);
            if let Some(code) = response_code(raw) {
                return (stage, classify_status(code));
            }
        }
    }

    const TABLE: &[(&str, Stage, &str)] = &[
        ("no manifest sources configured", Stage::SourceProbe, NO_SOURCES),
        ("No manifest sources configured", Stage::SourceProbe, NO_SOURCES),
        ("Sign in with your Steam account first", Stage::Login, UNAUTHORIZED),
        ("Your Steam sign-in has expired", Stage::Login, UNAUTHORIZED),
        ("Could not save download recovery data", Stage::Disk, IO),
        ("Cannot create download directory", Stage::Disk, IO),
        ("Folder to update not found", Stage::Disk, NOT_FOUND),
        ("Invalid folder to update", Stage::Disk, IO),
        ("Failed to write steam.keys", Stage::Disk, IO),
        ("Failed to copy cached manifest", Stage::Disk, IO),
        ("Failed to create dir:", Stage::Disk, IO),
        ("file metadata failed", Stage::Disk, IO),
        ("could not invalidate stale checkpoint", Stage::Disk, IO),
        ("file writer failed", Stage::Disk, IO),
        ("missing file handle", Stage::Disk, IO),
        ("read MH manifest from disk failed", Stage::Disk, IO),
        ("Cached Ryuu manifest not found", Stage::ManifestFetch, NOT_FOUND),
        ("Failed to read manifest:", Stage::ManifestFetch, BODY),
        ("missing chunk SHA", Stage::ManifestDecode, DECODE),
        ("chunk decode task failed", Stage::Chunk, "worker_failed"),
        ("file preparation failed", Stage::Preparation, "worker_failed"),
        ("verification task failed", Stage::Chunk, "worker_failed"),
        ("skipped: no connection", Stage::Chunk, CONNECT),
        ("Invalid speed limit", Stage::Preparation, "speed_limit"),
        ("Unknown speed unit", Stage::Preparation, "speed_limit"),
        ("Unknown download region", Stage::Preparation, "region"),
        ("No ManifestHub API key", Stage::ManifestFetch, NO_KEY),
        ("chunk decode failed", Stage::Chunk, DECODE),
        ("chunk size mismatch", Stage::Chunk, DECODE),
        ("chunk SHA mismatch", Stage::Chunk, DECODE),
        ("chunk CRC mismatch", Stage::Chunk, DECODE),
        ("chunk download exhausted retries", Stage::Chunk, TIMEOUT),
        ("chunk CDN returned HTTP error", Stage::Chunk, SERVER_ERROR),
        ("chunk CDN request timed out", Stage::Chunk, TIMEOUT),
        ("chunk CDN body read timed out", Stage::Chunk, TIMEOUT),
        ("chunk CDN request failed", Stage::Chunk, CONNECT),
        ("chunk CDN body read failed", Stage::Chunk, BODY),
        ("chunk task join failed", Stage::Chunk, UNKNOWN),
        ("unrecognised chunk container magic", Stage::Chunk, DECODE),
        ("Unsupported VZ version", Stage::Chunk, DECODE),
        ("VZ blob too short", Stage::Chunk, DECODE),
        ("VSZTD", Stage::Chunk, DECODE),
        ("zstd decode failed", Stage::Chunk, DECODE),
        ("LZMA decompress failed", Stage::Chunk, DECODE),
        ("Anonymous Steam login failed", Stage::Login, UNAUTHORIZED),
        ("Steam server discovery failed", Stage::Login, CONNECT),
        ("Steam session bootstrap failed", Stage::Login, CONNECT),
        ("Steam PICS batch query timed out", Stage::Pics, TIMEOUT),
        ("Steam PICS query timed out", Stage::Pics, TIMEOUT),
        ("PICS request failed", Stage::Pics, CONNECT),
        ("PICS returned no info", Stage::Pics, NOT_FOUND),
        ("PICS info has no", Stage::Pics, NOT_FOUND),
        ("DepotDownloader exited with non-zero code", Stage::Ddm, UNKNOWN),
        ("Failed to start DepotDownloaderMod", Stage::Ddm, IO),
        ("Failed to wait for DepotDownloaderMod", Stage::Ddm, IO),
        ("GetManifestRequestCode failed", Stage::ManifestCode, NOT_FOUND),
        ("no manifest request code", Stage::ManifestCode, NOT_FOUND),
        ("external manifest-code providers failed", Stage::ManifestCode, NOT_FOUND),
        ("Steam CDN server discovery timed out", Stage::CdnToken, TIMEOUT),
        ("GetCDNAuthToken failed: RateLimitExceeded", Stage::CdnToken, RATE_LIMITED),
        ("GetCDNAuthToken failed: Busy", Stage::CdnToken, SERVER_ERROR),
        ("GetCDNAuthToken failed: ServiceUnavailable", Stage::CdnToken, SERVER_ERROR),
        ("GetCDNAuthToken failed: Fail", Stage::CdnToken, SERVER_ERROR),
        ("GetCDNAuthToken failed: InvalidParam", Stage::CdnToken, CLIENT_ERROR),
        ("GetCDNAuthToken failed: FileNotFound", Stage::CdnToken, NOT_FOUND),
        ("GetCDNAuthToken failed: NoMatch", Stage::CdnToken, NOT_FOUND),
        ("GetCDNAuthToken failed", Stage::CdnToken, UNAUTHORIZED),
        ("GetServersForSteamPipe failed", Stage::CdnToken, DISCOVERY),
        ("GetCDNAuthToken timed out", Stage::CdnToken, TIMEOUT),
        ("GetManifestRequestCode timed out", Stage::ManifestCode, TIMEOUT),
        ("no CDN servers returned", Stage::CdnToken, DISCOVERY),
        ("ManifestHub API request failed", Stage::ManifestFetch, CONNECT),
        ("ManifestHub API error for depot", Stage::ManifestFetch, SERVER_ERROR),
        ("Failed to read ManifestHub response body", Stage::ManifestFetch, BODY),
        ("ManifestHub API:", Stage::ManifestFetch, CLIENT_ERROR),
        ("manifest CDN returned HTTP error", Stage::ManifestFetch, SERVER_ERROR),
        ("manifest CDN request failed", Stage::ManifestFetch, CONNECT),
        ("manifest CDN body read failed", Stage::ManifestFetch, BODY),
        ("Manifest not found:", Stage::ManifestFetch, NOT_FOUND),
        ("Cached hubcap manifest not found", Stage::ManifestFetch, NOT_FOUND),
        ("All manifest downloads failed", Stage::ManifestFetch, NOT_FOUND),
        ("manifest zip", Stage::ManifestDecode, DECODE),
        ("protobuf parse failed", Stage::ManifestDecode, DECODE),
        ("magic mismatch: got 0x", Stage::ManifestDecode, DECODE),
        ("symmetric ciphertext too short", Stage::ManifestDecode, DECODE),
        ("AES-256", Stage::ManifestDecode, DECODE),
        ("filename base64 decode failed", Stage::ManifestDecode, DECODE),
        ("filename not valid UTF-8", Stage::ManifestDecode, DECODE),
        ("end-of-manifest read failed", Stage::ManifestDecode, DECODE),
        ("extends past manifest body", Stage::ManifestDecode, DECODE),
        ("header read failed", Stage::ManifestDecode, DECODE),
        ("length read failed", Stage::ManifestDecode, DECODE),
        ("length overflow", Stage::ManifestDecode, DECODE),
        ("gave your account no key", Stage::DepotKey, UNAUTHORIZED),
        ("depot key", Stage::DepotKey, NOT_FOUND),
        ("has no key", Stage::DepotKey, NOT_FOUND),
        ("missing DepotInfo / key", Stage::DepotKey, NOT_FOUND),
        ("key hex invalid", Stage::DepotKey, DECODE),
        ("key length !=", Stage::DepotKey, DECODE),
        ("Invalid depot file path", Stage::ManifestDecode, DECODE),
        ("Failed to write manifest", Stage::Disk, IO),
        ("Failed to create output directory", Stage::Disk, IO),
        ("read cached manifest failed", Stage::Disk, IO),
        ("manifest from disk failed", Stage::Disk, IO),
        ("create parent dir failed", Stage::Disk, IO),
        ("create dir failed", Stage::Disk, IO),
        ("pre-create file failed", Stage::Disk, IO),
        ("open file failed", Stage::Disk, IO),
        ("set_len failed", Stage::Disk, IO),
        ("seek failed", Stage::Disk, IO),
        ("write failed", Stage::Disk, IO),
    ];

    for (needle, stage, class) in TABLE {
        if text.contains(needle) {
            return (*stage, class);
        }
    }

    if lower.contains("timed out") || lower.contains("timeout") {
        return (Stage::Unknown, TIMEOUT);
    }
    if lower.contains("cancel") {
        return (Stage::Unknown, CANCELLED);
    }
    (Stage::Unknown, UNKNOWN)
}

pub fn failure(error: &str, fallback: Stage) -> serde_json::Value {
    let (stage, class) = classify_pipeline_error(error);
    let stage = if stage == Stage::Unknown { fallback } else { stage };
    serde_json::json!({
        "success": false,
        "outcome": "failed",
        "fail_stage": stage.as_str(),
        "fail_class": class,
    })
}

pub fn start_failure(error: &str) -> serde_json::Value {
    failure(error, Stage::Preparation)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Complete,
    Partial,
    Failed,
    Cancelled,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Complete => "complete",
            Outcome::Partial => "partial",
            Outcome::Failed => "failed",
            Outcome::Cancelled => "cancelled",
        }
    }

    pub fn from_counts(ok: usize, total: usize) -> Self {
        if total == 0 {
            Outcome::Failed
        } else if ok == total {
            Outcome::Complete
        } else if ok > 0 {
            Outcome::Partial
        } else {
            Outcome::Failed
        }
    }
}

pub fn write_rate_bucket(results: &[serde_json::Value], elapsed: std::time::Duration) -> Option<&'static str> {
    const MIB: u64 = 1024 * 1024;
    let bytes = results.iter().try_fold(0u64, |sum, result| {
        if result["success"] != true {
            return None;
        }
        sum.checked_add(result["downloadedBytes"].as_u64()?)
    })?;
    if bytes < 16 * MIB || elapsed.as_secs() < 2 {
        return None;
    }
    let rate = bytes as f64 / MIB as f64 / elapsed.as_secs_f64();
    Some(match rate as u64 {
        0 => "<1",
        1..=4 => "1-5",
        5..=19 => "5-20",
        20..=49 => "20-50",
        50..=99 => "50-100",
        _ => "100+",
    })
}

pub fn duration_bucket(secs: u64) -> &'static str {
    match secs {
        0..=4 => "<5s",
        5..=29 => "5-30s",
        30..=119 => "30s-2m",
        120..=599 => "2-10m",
        600..=3599 => "10-60m",
        _ => ">60m",
    }
}

pub fn manifest_refresh(origin: &str, source: &str, matched: usize, total: usize, changed: usize) -> serde_json::Value {
    serde_json::json!({
        "action": "fetch_latest_all",
        "ok": matched > 0,
        "origin": match origin { "button" | "setting" | "update" | "cli" => origin, _ => "unknown" },
        "source": match source { "steam" => "steam", "steamcmd" => "fallback", _ => "unknown" },
        "coverage": if matched == 0 { "none" } else if matched == total { "all" } else { "partial" },
        "changed": count_bucket(changed),
    })
}

pub fn count_bucket(n: usize) -> &'static str {
    match n {
        0 => "0",
        1 => "1",
        2 => "2",
        3..=4 => "3-4",
        5..=8 => "5-8",
        9..=16 => "9-16",
        _ => "17+",
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DepotDiag {
    pub ok: bool,
    pub stage: Option<Stage>,
    pub class: Option<&'static str>,
    pub source: Option<SourceKind>,
}

impl DepotDiag {
    pub fn ok(source: SourceKind) -> Self {
        Self { ok: true, stage: None, class: None, source: Some(source) }
    }

    pub fn failed(stage: Stage, class: &'static str) -> Self {
        Self { ok: false, stage: Some(stage), class: Some(class), source: None }
    }

    pub fn failed_at(stage: Stage, class: &'static str, source: SourceKind) -> Self {
        Self { ok: false, stage: Some(stage), class: Some(class), source: Some(source) }
    }
}

fn served_by(r: &serde_json::Value) -> Option<SourceKind> {
    r["sourcesTried"]
        .as_array()?
        .iter()
        .rev()
        .find_map(|v| v.as_str().and_then(SourceKind::from_label))
}

pub fn from_download_results(results: &[serde_json::Value], source: SourceKind) -> Vec<DepotDiag> {
    results
        .iter()
        .map(|r| {
            if r["success"].as_bool().unwrap_or(false) {
                DepotDiag::ok(served_by(r).unwrap_or(source))
            } else {
                let (stage, class) = classify_pipeline_error(r["error"].as_str().unwrap_or(""));
                let stage = if stage == Stage::Unknown && source == SourceKind::SteamDirect
                    && r["sourcesTried"].as_array().is_some_and(Vec::is_empty)
                {
                    Stage::Preparation
                } else {
                    stage
                };
                DepotDiag::failed_at(stage, class, served_by(r).unwrap_or(source))
            }
        })
        .collect()
}

pub fn tried_from_results(results: &[serde_json::Value]) -> Vec<&'static str> {
    let mut out = Vec::new();
    for r in results {
        if let Some(list) = r["sourcesTried"].as_array() {
            for v in list {
                if let Some(kind) = v.as_str().and_then(SourceKind::from_label) {
                    out.push(kind.as_str());
                }
            }
        }
    }
    out
}

pub fn tried_from_diags(depots: &[DepotDiag]) -> Vec<&'static str> {
    depots
        .iter()
        .filter_map(|d| d.source.map(|s| s.as_str()))
        .collect()
}

pub fn summarize(
    depots: &[DepotDiag],
    tried: &[&'static str],
    elapsed_secs: u64,
    engine: &'static str,
) -> serde_json::Value {
    let total = depots.len();
    let ok = depots.iter().filter(|d| d.ok).count();
    let outcome = Outcome::from_counts(ok, total);

    let mut stages: Vec<&'static str> = Vec::new();
    let mut reasons = Vec::new();
    let mut sources_ok: Vec<&'static str> = Vec::new();
    for d in depots {
        if let Some(s) = d.stage {
            stages.push(s.as_str());
        }
        if let (Some(stage), Some(class)) = (d.stage, d.class) {
            reasons.push((stage.as_str(), class));
        }
        if d.ok {
            if let Some(s) = d.source {
                sources_ok.push(s.as_str());
            }
        }
    }

    let dominant = mode(&reasons);
    serde_json::json!({
        "outcome": outcome.as_str(),
        "depots_total": total,
        "depots_ok": ok,
        "depot_bucket": count_bucket(total),
        "duration_bucket": duration_bucket(elapsed_secs),
        "engine": engine,
        "fail_stage": dominant.map(|pair| pair.0),
        "fail_class": dominant.map(|pair| pair.1),
        "source_ok": mode(&sources_ok),
        "fail_stages": tally(&stages),
        "sources_ok": tally(&sources_ok),
        "sources_tried": tally(tried),
        "server": crate::services::cdn_servers::choice().kind(),
        "server_fallback": crate::services::cdn_servers::fell_back(),
    })
}

fn mode<T: Copy + Eq>(items: &[T]) -> Option<T> {
    let mut best: Option<(T, usize)> = None;
    for it in items {
        let n = items.iter().filter(|o| *o == it).count();
        if best.map_or(true, |(_, bn)| n > bn) {
            best = Some((*it, n));
        }
    }
    best.map(|(s, _)| s)
}

fn tally(items: &[&'static str]) -> serde_json::Value {
    let mut out = serde_json::Map::new();
    for it in items {
        let e = out.entry(it.to_string()).or_insert(serde_json::json!(0));
        if let Some(n) = e.as_u64() {
            *e = serde_json::json!(n + 1);
        }
    }
    serde_json::Value::Object(out)
}

#[cfg(test)]
mod tests {

    #[test]
    fn advice_points_to_the_next_step() {
        assert_eq!(advice("manifest_fetch", NO_KEY).id, "no_api_key");
        assert_eq!(advice("source_probe", NO_SOURCES).actions, &["sources", "upload"]);
        assert_eq!(advice("source_probe", NOT_FOUND).id, "app_missing");
        assert_eq!(advice("depot_key", NOT_FOUND).id, "no_depot_key");
        assert_eq!(advice("depot_key", UNAUTHORIZED).id, "account_no_depot_key");
        assert_eq!(
            classify_pipeline_error("Steam gave your account no key for depot 1001: Steam answered AccessDenied (15)"),
            (Stage::DepotKey, UNAUTHORIZED)
        );
        assert_eq!(advice("manifest_code", NOT_FOUND).id, "manifest_missing");
        assert_eq!(advice("cdn_token", SERVER_ERROR).id, "server_unavailable");
        assert_eq!(advice("login", CONNECT).actions, &["retry", "proxy"]);
        assert_eq!(advice("chunk", RATE_LIMITED).id, "rate_limited");
        assert_eq!(advice("disk", IO).id, "disk");
        assert_eq!(advice("ddm", UNKNOWN).id, "unknown");
        let diag = serde_json::json!({ "outcome": "failed", "fail_stage": "depot_key", "fail_class": "not_found" });
        assert_eq!(advice_for_diag(&diag).map(|a| a.id), Some("no_depot_key"));
        assert!(advice_for_diag(&serde_json::json!({ "outcome": "complete" })).is_none());
        assert!(advice_for_diag(&serde_json::json!({ "outcome": "cancelled" })).is_none());
    }

    use super::*;

    #[test]
    fn missing_and_overloaded_are_distinguishable() {
        assert_eq!(classify_status(404), NOT_FOUND);
        assert_eq!(classify_status(503), SERVER_ERROR);
        assert_eq!(classify_status(429), RATE_LIMITED);
        assert_ne!(classify_status(404), classify_status(503));
    }

    #[test]
    fn partial_is_not_a_success() {
        assert_eq!(Outcome::from_counts(4, 4), Outcome::Complete);
        assert_eq!(Outcome::from_counts(1, 4), Outcome::Partial);
        assert_eq!(Outcome::from_counts(0, 4), Outcome::Failed);
        assert_eq!(Outcome::from_counts(0, 0), Outcome::Failed);
    }

    #[test]
    fn summary_reports_the_dominant_reason_and_the_spread() {
        let depots = vec![
            DepotDiag::ok(SourceKind::SteamDirect),
            DepotDiag::failed(Stage::ManifestCode, NOT_FOUND),
            DepotDiag::failed(Stage::ManifestCode, NOT_FOUND),
            DepotDiag::failed(Stage::Chunk, TIMEOUT),
        ];
        let v = summarize(&depots, &["steam_direct", "steam_direct", "depot_source"], 7, "native");
        assert_eq!(v["outcome"], "partial");
        assert_eq!(v["depots_ok"], 1);
        assert_eq!(v["depots_total"], 4);
        assert_eq!(v["fail_stage"], "manifest_code");
        assert_eq!(v["duration_bucket"], "5-30s");
        assert_eq!(v["fail_stages"]["manifest_code"], 2);
        assert_eq!(v["fail_stages"]["chunk"], 1);
        assert_eq!(v["source_ok"], "steam_direct");
        assert_eq!(v["sources_tried"]["steam_direct"], 2);
        assert_eq!(v["sources_tried"]["depot_source"], 1);
    }

    #[test]
    fn tried_chain_survives_the_round_trip_but_unknown_labels_do_not() {
        let results = vec![
            serde_json::json!({
                "depotId": "731", "success": false, "error": "GetManifestRequestCode failed: 404",
                "sourcesTried": ["steam_direct", "depot_source", "manifesthub"],
            }),
            serde_json::json!({
                "depotId": "732", "success": true,
                "sourcesTried": ["steam_direct", "not_a_real_source", "../../etc/passwd"],
            }),
        ];
        let tried = tried_from_results(&results);
        assert_eq!(tried.iter().filter(|t| **t == "steam_direct").count(), 2);
        assert!(tried.contains(&"manifesthub"));
        assert!(!tried.iter().any(|t| t.contains("passwd")));
        assert_eq!(tried.len(), 4);
    }

    #[test]
    fn tried_counts_one_attempt_per_depot_not_one_per_kind() {
        let depots = vec![
            DepotDiag::failed_at(Stage::ManifestFetch, NOT_FOUND, SourceKind::DepotSource),
            DepotDiag::failed_at(Stage::ManifestFetch, NOT_FOUND, SourceKind::DepotSource),
            DepotDiag::ok(SourceKind::SteamDirect),
        ];
        let tried = tried_from_diags(&depots);
        let v = summarize(&depots, &tried, 3, "ddm");
        assert_eq!(v["sources_tried"]["depot_source"], 2);
        assert_eq!(v["sources_tried"]["steam_direct"], 1);
    }

    #[test]
    fn a_cached_manifest_is_not_reported_as_a_steam_download() {
        let results = vec![serde_json::json!({
            "depotId": "731", "success": true, "sourcesTried": ["cached"],
        })];
        let diags = from_download_results(&results, SourceKind::SteamDirect);
        let v = summarize(&diags, &tried_from_results(&results), 3, "native");
        assert_eq!(v["source_ok"], "cached");
    }

    #[test]
    fn a_fallback_success_is_credited_to_the_source_that_worked() {
        let results = vec![serde_json::json!({
            "depotId": "731", "success": true,
            "sourcesTried": ["steam_direct", "depot_source"],
        })];
        let diags = from_download_results(&results, SourceKind::SteamDirect);
        let v = summarize(&diags, &tried_from_results(&results), 3, "native");
        assert_eq!(v["source_ok"], "depot_source");
        assert_eq!(v["sources_tried"]["steam_direct"], 1);
        assert_eq!(v["sources_tried"]["depot_source"], 1);
    }

    #[test]
    fn without_a_chain_the_engine_default_still_applies() {
        let results = vec![serde_json::json!({ "depotId": "731", "success": true })];
        let diags = from_download_results(&results, SourceKind::SteamDirect);
        let v = summarize(&diags, &[], 3, "native");
        assert_eq!(v["source_ok"], "steam_direct");
    }

    #[test]
    fn results_without_a_tried_list_are_not_an_error() {
        let results = vec![serde_json::json!({ "depotId": "731", "success": true })];
        assert!(tried_from_results(&results).is_empty());
    }

    #[test]
    fn every_stage_label_is_reachable_from_a_real_error_string() {
        let cases = [
            ("Anonymous Steam login failed: bad creds", Stage::Login),
            ("Steam PICS query timed out after 20s", Stage::Pics),
            ("GetManifestRequestCode failed: 404", Stage::ManifestCode),
            ("manifest CDN request failed: reset", Stage::ManifestFetch),
            ("protobuf parse failed: eof", Stage::ManifestDecode),
            ("no depot key for depot 731", Stage::DepotKey),
            ("GetCDNAuthToken failed: denied", Stage::CdnToken),
            ("chunk CDN returned HTTP error: 503", Stage::Chunk),
            ("open file failed: EACCES", Stage::Disk),
            ("DepotDownloader exited with non-zero code for depot 731", Stage::Ddm),
            ("no manifest sources configured", Stage::SourceProbe),
        ];
        for (text, want) in cases {
            assert_eq!(classify_pipeline_error(text).0, want, "for {:?}", text);
        }
    }

    #[test]
    fn chunk_failures_are_not_mistaken_for_manifest_decode() {
        for text in [
            "chunk decode failed: AES-256-CBC decrypt failed: bad padding",
            "chunk decode failed: LZMA decompress failed: eof",
            "chunk decode failed: unrecognised chunk container magic: 5A 5A",
            "chunk size mismatch after decompress: got 10, expected 20",
        ] {
            assert_eq!(
                classify_pipeline_error(text).0,
                Stage::Chunk,
                "for {:?}",
                text
            );
        }
    }

    #[test]
    fn manifest_side_crypto_still_reports_manifest_decode() {
        assert_eq!(
            classify_pipeline_error("AES-256-ECB IV decrypt failed: bad key").0,
            Stage::ManifestDecode
        );
        assert_eq!(
            classify_pipeline_error("magic mismatch: got 0x1234").0,
            Stage::ManifestDecode
        );
    }

    #[test]
    fn missing_fallback_outranks_the_upstream_error_it_wraps() {
        let (stage, class) =
            classify_pipeline_error("No ManifestHub API key (manifest CDN request failed: reset)");
        assert_eq!(class, NO_KEY);
        assert_eq!(stage, Stage::ManifestFetch);

        let (_, class2) = classify_pipeline_error(
            "no manifest sources configured and No ManifestHub API key (chunk CDN request failed)",
        );
        assert_eq!(class2, NO_SOURCES);
    }

    #[test]
    fn manifesthub_rate_limiting_is_visible_on_every_engine() {
        for text in [
            "ManifestHub API error for depot 731: 429",
            "request failed: error code: 1015",
            "Too Many Requests",
        ] {
            assert_eq!(
                classify_pipeline_error(text).1,
                RATE_LIMITED,
                "for {:?}",
                text
            );
        }
    }

    #[test]
    fn a_byte_count_containing_429_is_not_a_rate_limit() {
        for text in [
            "chunk size mismatch after decompress: got 11429, expected 20",
            "write failed: only 4291 of 8192 bytes",
            "depot 429 has no key",
            "ManifestHub API error for depot 429: 503 Service Unavailable",
        ] {
            assert_ne!(
                classify_pipeline_error(text).1,
                RATE_LIMITED,
                "for {:?}",
                text
            );
        }
    }

    #[test]
    fn depot_key_problems_are_their_own_stage() {
        for text in [
            "depot 731 has no key",
            "depot 731 key hex invalid",
            "depot 731 key length != 32 bytes",
        ] {
            assert_eq!(classify_pipeline_error(text).0, Stage::DepotKey, "for {:?}", text);
        }
    }

    #[test]
    fn throughput_excludes_cached_bytes_and_incomplete_or_short_runs() {
        let secs = std::time::Duration::from_secs;
        let cached = serde_json::json!({"success":true,"bytesWritten":999999999,"downloadedBytes":0});
        let downloaded = serde_json::json!({"success":true,"downloadedBytes":20 * 1024 * 1024});
        assert_eq!(write_rate_bucket(std::slice::from_ref(&cached), secs(5)), None);
        assert_eq!(write_rate_bucket(std::slice::from_ref(&downloaded), secs(1)), None);
        assert_eq!(write_rate_bucket(&[cached, downloaded.clone()], secs(4)), Some("5-20"));
        assert_eq!(write_rate_bucket(&[downloaded.clone(), downloaded.clone()], secs(2)), Some("20-50"));
        assert_eq!(write_rate_bucket(&[downloaded, serde_json::json!({"success":false})], secs(10)), None);
    }

    #[test]
    fn refresh_counts_only_report_buckets_and_fixed_labels() {
        let none = manifest_refresh("private", "private", 0, 3, 0);
        assert!(!none.to_string().contains("private"));
        assert_eq!(none["coverage"], "none");
        assert_eq!(none["ok"], false);
        assert_eq!(manifest_refresh("button", "steam", 1, 3, 1)["coverage"], "partial");
        let all = manifest_refresh("cli", "steamcmd", 14, 14, 13);
        assert_eq!(all["coverage"], "all");
        assert_eq!(all["changed"], "9-16");
        assert_eq!(all["source"], "fallback");
    }

    #[test]
    fn startup_errors_are_classified_without_returning_user_data() {
        for (error, stage, class) in [
            ("invalid manifest id 'N/A'", "preparation", INVALID_MANIFEST),
            ("Invalid depot ID 'bad'", "preparation", INVALID_ID),
            ("Cannot create download directory: private-dir", "disk", IO),
            ("Failed to write steam.keys: private-dir", "disk", IO),
            ("file metadata failed: private-dir", "disk", IO),
            ("Your Steam sign-in has expired. Sign in again.", "login", UNAUTHORIZED),
            ("unexpected input from private-dir", "preparation", UNKNOWN),
        ] {
            let value = start_failure(error);
            assert_eq!(value["fail_stage"], stage);
            assert_eq!(value["fail_class"], class);
            assert_eq!(value["outcome"], "failed");
            assert!(!value.to_string().contains("private-dir"));
        }
    }

    #[test]
    fn missing_manifest_before_any_request_points_back_to_selection() {
        let result = serde_json::json!({"success": false, "error":"invalid manifest id 'N/A'", "sourcesTried":[]});
        let depots = from_download_results(&[result], SourceKind::SteamDirect);
        let summary = summarize(&depots, &[], 2, "native");
        assert_eq!(summary["fail_class"], INVALID_MANIFEST);
        assert_eq!(advice_for_diag(&summary).unwrap().actions, &["review_selection"]);
        let unknown = serde_json::json!({"success":false,"error":"unexpected","sourcesTried":[]});
        let depots = from_download_results(&[unknown], SourceKind::SteamDirect);
        assert_eq!(depots[0].stage, Some(Stage::Preparation));
        assert_eq!(depots[0].class, Some(UNKNOWN));
    }

    #[test]
    fn unmapped_errors_report_unknown_rather_than_guessing() {
        let (stage, class) = classify_pipeline_error("something nobody anticipated");
        assert_eq!(stage, Stage::Unknown);
        assert_eq!(class, UNKNOWN);
    }

    #[test]
    fn advice_uses_an_observed_stage_and_class_together() {
        let failures = [
            DepotDiag::failed(Stage::ManifestFetch, NOT_FOUND),
            DepotDiag::failed(Stage::ManifestFetch, NO_KEY),
            DepotDiag::failed(Stage::CdnToken, TIMEOUT),
            DepotDiag::failed(Stage::Chunk, TIMEOUT),
            DepotDiag::failed(Stage::CdnToken, TIMEOUT),
        ];
        let summary = summarize(&failures, &[], 2, "native");
        assert_eq!(summary["fail_stage"], "cdn_token");
        assert_eq!(summary["fail_class"], TIMEOUT);
        assert_eq!(advice_for_diag(&summary).unwrap().id, "server_unavailable");
        assert_eq!(advice("chunk", DECODE).id, "chunk_decode");
        assert_eq!(advice("depot_key", NOT_FOUND).actions, &["review_selection"]);
    }

    #[test]
    fn distinguishes_missing_manifests_from_unavailable_servers() {
        for (msg, expected) in [
            ("manifest CDN returned HTTP error: HTTP status client error (404 Not Found)", NOT_FOUND),
            ("ManifestHub API error for depot 481: 403 Forbidden", UNAUTHORIZED),
            ("ManifestHub API error for depot 429: 503 Service Unavailable", SERVER_ERROR),
            ("Manifest not found: 481_123.manifest (HTTP 502 Bad Gateway)", SERVER_ERROR),
        ] {
            assert_eq!(classify_pipeline_error(msg), (Stage::ManifestFetch, expected));
        }
        assert_eq!(classify_pipeline_error("GetServersForSteamPipe failed: no response"), (Stage::CdnToken, DISCOVERY));
    }

    #[test]
    fn empty_job_has_no_reason_rather_than_a_wrong_one() {
        let v = summarize(&[], &[], 0, "native");
        assert_eq!(v["outcome"], "failed");
        assert!(v["fail_stage"].is_null());
        assert!(v["source_ok"].is_null());
    }
}
