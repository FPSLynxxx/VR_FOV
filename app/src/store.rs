//! Results and settings, as JSON files next to the executable.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::fov::{
    Eyes, Gaze, POINT_COUNT, Payload, PerEye, PointSet, StereoOverlap, combine, outline,
    sphere_coverage,
};
use crate::frustum::TheoreticalMax;
use crate::render::Background;

/// Results files live in `results/VR_FOV_<suffix>.json` next to the executable (with
/// automatic migration from legacy top-level `VR_FOV_<suffix>.json` files).
pub const RESULTS_DIR: &str = "results";
pub const RESULTS_PREFIX: &str = "VR_FOV_";
pub const CONFIG_FILE: &str = "vr_fov_config.json";

/// Database endpoint receiving a session's payloads as a JSON POST. Must be `https://`.
/// Configurable at build time via `VR_FOV_SUBMIT_ENDPOINT`; while empty, the menu reports
/// that submitting is not available.
pub const SUBMIT_ENDPOINT: &str = match option_env!("VR_FOV_SUBMIT_ENDPOINT") {
    Some(url) => url,
    None => "",
};
/// Page opened by the menu's "Open webpage". Must be `https://`. Configurable at build time
/// via `VR_FOV_WEBPAGE_URL`.
pub const WEBPAGE_URL: &str = match option_env!("VR_FOV_WEBPAGE_URL") {
    Some(url) => url,
    None => "",
};

const MAX_URL_LEN: usize = 2048;
const MAX_RESPONSE_BYTES: u64 = 16 * 1024;
const MAX_REMOTE_ID_LEN: usize = 128;
const MAX_ERROR_LEN: usize = 160;
const USER_AGENT: &str = concat!("vr-fov/", env!("CARGO_PKG_VERSION"));
const RETRY_BACKOFFS: [Duration; 2] = [Duration::from_millis(500), Duration::from_millis(1500)];

/// User settings; "Reset all settings" restores the defaults.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub background: Background,
    /// Points measured per eye; the fast sets estimate the rest. A former boolean
    /// `fastMeasure` is ignored (unknown fields are skipped).
    pub measure_points: PointSet,
    /// Optional mapping from SteamVR's reported model name to a preferred headset name
    /// (e.g. `"Oculus Quest2" -> "Meta Quest 3"`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_aliases: BTreeMap<String, String>,
    /// Optional personal upload token from the website (after Discord sign-in) so submitted
    /// sessions are linked to your account for management/deletion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_token: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Not sent. Older files call this `pending` (queued by the removed automatic opt-in).
    #[serde(alias = "pending")]
    Local,
    Submitted,
    /// Last attempt errored; submit again from the menu.
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Submission {
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    /// RFC 3339 time of measurement.
    pub created_at: String,
    /// Left, right, then both; both is `fov::combine` of the other two.
    pub payloads: Vec<Payload>,
    /// From the left and right payloads' center horizontal values.
    pub stereo_overlap: StereoOverlap,
    /// Percent of the full sphere inside each measured outline.
    pub sphere_coverage: PerEye<f64>,
    /// Render frustum reach from the headset's SteamVR configuration; absent for sessions
    /// imported from WIMFOV.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theoretical_max: Option<TheoreticalMax>,
    /// Free text added in the viewer, at most 100 characters; empty for new sessions.
    #[serde(default)]
    pub notes: String,
    /// SteamVR's model when the payloads' `model` was renamed in the viewer; absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_model: Option<String>,
    pub submission: Submission,
}

impl Record {
    /// `values` per `fov::PHASES` (left, right), measured with `gaze` from `points` measured
    /// points each; the both-eyes payload is their `fov::combine`.
    pub fn new(
        values: &[[u32; POINT_COUNT]; 2],
        gaze: Gaze,
        points: u32,
        model: &str,
        ipd_meters: f32,
        theoretical_max: Option<TheoreticalMax>,
    ) -> Self {
        let now_ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        // Guarantee strictly monotonic IDs even when straight-ahead and angular records are
        // saved in the same millisecond.
        static LAST_ID_MS: AtomicU64 = AtomicU64::new(0);
        let id_ms = LAST_ID_MS
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
                Some(now_ms.max(last.saturating_add(1)))
            })
            .map(|last| now_ms.max(last.saturating_add(1)))
            .unwrap_or(now_ms);
        let [left, right] = values;
        let both = combine(left, right);
        Record {
            id: id_ms.to_string(),
            created_at: now_rfc3339(),
            payloads: [
                (left, Eyes::Left),
                (right, Eyes::Right),
                (&both, Eyes::Both),
            ]
            .into_iter()
            .map(|(v, eye)| Payload::new(v, model, ipd_meters, eye, gaze, points))
            .collect(),
            stereo_overlap: StereoOverlap::new(left, right),
            sphere_coverage: PerEye {
                left: sphere_coverage(&outline(left)),
                right: sphere_coverage(&outline(right)),
                both: sphere_coverage(&outline(&both)),
            },
            theoretical_max,
            notes: String::new(),
            reported_model: None,
            submission: Submission {
                status: Status::Local,
                updated_at: None,
                error: None,
                remote_id: None,
            },
        }
    }
}

pub fn now_rfc3339() -> String {
    humantime::format_rfc3339_seconds(SystemTime::now()).to_string()
}

pub fn exe_dir_file(name: &str) -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default()
        .join(name)
}

/// Reads a JSON file; a missing file yields the default, a malformed one an error.
fn load<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> Result<T, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value).expect("serializable");
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

pub fn load_config() -> Result<Config, String> {
    let path = exe_dir_file(CONFIG_FILE);
    let config = load(&path)?;
    if !path.exists() {
        save(&path, &config)?;
    }
    Ok(config)
}

pub fn save_config(config: &Config) -> Result<(), String> {
    save(&exe_dir_file(CONFIG_FILE), config)
}

/// `VR_FOV_<model>.json`, with every run of characters other than ASCII letters, digits and
/// `-` turned into one `_`, e.g. "Oculus Quest2" -> `VR_FOV_Oculus_Quest2.json`.
pub fn results_file_name(model: &str) -> String {
    let mut suffix = String::new();
    for c in model.chars() {
        if c.is_ascii_alphanumeric() || c == '-' {
            suffix.push(c);
        } else if !suffix.is_empty() && !suffix.ends_with('_') {
            suffix.push('_');
        }
    }
    let suffix = suffix.trim_end_matches('_');
    format!(
        "{RESULTS_PREFIX}{}.json",
        if suffix.is_empty() { "Unknown" } else { suffix }
    )
}

pub fn load_results(path: &Path) -> Result<Vec<Record>, String> {
    load(path)
}

pub fn save_results(path: &Path, records: &[Record]) -> Result<(), String> {
    save(path, &records)
}

/// Resolves the per-headset results file under `<exe_dir>/results/VR_FOV_<model>.json`.
///
/// Resolution order:
/// 1. Explicit `config.model_aliases[reported_model]` if configured.
/// 2. Existing file in `results/VR_FOV_*.json` whose records carry `reportedModel == reported_model`
///    (when uniquely matched, e.g. after renaming a headset in the viewer).
/// 3. Default `results/VR_FOV_<reported_model>.json`.
///
/// If a legacy `<exe_dir>/VR_FOV_<file>.json` exists and the `results/` target does not yet
/// exist, it is migrated into `results/` automatically.
pub fn resolve_results_path(reported_model: &str, config: &Config) -> (PathBuf, Option<String>) {
    let base_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    resolve_results_path_in(&base_dir, reported_model, config)
}

pub fn resolve_results_path_in(
    base_dir: &Path,
    reported_model: &str,
    config: &Config,
) -> (PathBuf, Option<String>) {
    let results_dir = base_dir.join(RESULTS_DIR);

    // 1. Explicit alias in vr_fov_config.json
    if let Some(alias) = config
        .model_aliases
        .get(reported_model)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let file_name = results_file_name(alias);
        let target = results_dir.join(&file_name);
        migrate_legacy_file(base_dir, &file_name, &target);
        return (target, Some(alias.to_owned()));
    }

    // 2. Auto-detect a uniquely matching renamed file in results/ (e.g. VR_FOV_Meta_Quest_3.json
    //    carrying reportedModel == "Oculus Quest2").
    if !reported_model.is_empty()
        && let Ok(entries) = std::fs::read_dir(&results_dir)
    {
        let mut matches: Vec<(PathBuf, String)> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with(RESULTS_PREFIX) || !name.ends_with(".json") {
                continue;
            }
            if let Ok(records) = load_results(&path)
                && let Some(renamed) = records
                    .iter()
                    .rev()
                    .find(|r| r.reported_model.as_deref() == Some(reported_model))
                    .and_then(|r| r.payloads.first())
                    .map(|p| p.model.clone())
            {
                matches.push((path, renamed));
            }
        }
        if matches.len() == 1 {
            let (path, renamed) = matches.pop().unwrap();
            return (path, Some(renamed));
        }
    }

    // 3. Default per-headset file under results/, migrating legacy top-level file if present.
    let file_name = results_file_name(reported_model);
    let target = results_dir.join(&file_name);
    migrate_legacy_file(base_dir, &file_name, &target);
    (target, None)
}

fn migrate_legacy_file(base_dir: &Path, file_name: &str, target: &Path) {
    if target.exists() {
        return;
    }
    let legacy = base_dir.join(file_name);
    if !legacy.is_file() {
        return;
    }
    if let Some(parent) = target.parent()
        && std::fs::create_dir_all(parent).is_ok()
    {
        let _ = std::fs::rename(&legacy, target);
    }
}

/// Validates that `url` is a well-formed `https://` URL with a non-empty host, no embedded
/// credentials, and no control characters or whitespace.
pub fn validate_https_url(url: &str) -> Result<(), String> {
    if url.is_empty() {
        return Err("URL is empty".into());
    }
    if url.len() > MAX_URL_LEN {
        return Err("URL exceeds maximum length".into());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL contains invalid whitespace or control characters".into());
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "URL must use https://".to_string())?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err("URL is missing a host".into());
    }
    if authority.contains('@') {
        return Err("URL must not contain embedded credentials".into());
    }
    let host = if let Some(after_bracket) = authority.strip_prefix('[') {
        after_bracket.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err("URL is missing a host".into());
    }
    Ok(())
}

/// Validates a session's payloads before sending them to the remote database.
pub fn validate_payloads(payloads: &[Payload]) -> Result<(), String> {
    if payloads.len() != 3 {
        return Err(format!("expected 3 eye payloads, found {}", payloads.len()));
    }
    let (mut has_left, mut has_right, mut has_both) = (false, false, false);
    for p in payloads {
        match p.eye {
            Eyes::Left => has_left = true,
            Eyes::Right => has_right = true,
            Eyes::Both => has_both = true,
        }
        if p.model.len() > 128 {
            return Err("headset model name exceeds 128 bytes".into());
        }
        if p.zoom == 0 {
            return Err("invalid payload zoom (0)".into());
        }
        let mut count = 0usize;
        for part in p.values.split(',') {
            let v: u32 = part
                .trim()
                .parse()
                .map_err(|_| "payload contains non-numeric FOV value".to_string())?;
            if v > 180 {
                return Err(format!("payload angle {v} out of range 0..=180"));
            }
            count += 1;
        }
        if count != POINT_COUNT {
            return Err(format!("expected {POINT_COUNT} FOV values, found {count}"));
        }
    }
    if !(has_left && has_right && has_both) {
        return Err("payloads must include left, right, and both eyes".into());
    }
    Ok(())
}

fn sanitize_id_token(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_REMOTE_ID_LEN {
        return None;
    }
    if trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b':'))
    {
        Some(trimmed.to_owned())
    } else {
        None
    }
}

fn sanitize_error(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.chars().count() <= MAX_ERROR_LEN {
        collapsed
    } else {
        let mut out: String = collapsed.chars().take(MAX_ERROR_LEN - 3).collect();
        out.push_str("...");
        out
    }
}

fn format_http_status(code: u16) -> String {
    let label = match code {
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        422 => "Unprocessable Entity",
        429 => "Rate limited",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "HTTP error",
    };
    format!("HTTP {code} ({label})")
}

/// POSTs a session's payloads as one JSON array over HTTPS with strict TLS verification,
/// disabled redirects, bounded response reads, `Idempotency-Key`, optional Bearer upload token,
/// and bounded retries on transient network/5xx/429 failures. Any 2xx is accepted; a validated
/// JSON string `id` is returned.
pub fn submit(
    endpoint: &str,
    record_id: &str,
    payloads: &[Payload],
    upload_token: Option<&str>,
) -> Result<Option<String>, String> {
    validate_https_url(endpoint)?;
    validate_payloads(payloads)?;
    submit_with_policy(
        endpoint,
        record_id,
        payloads,
        upload_token,
        true,
        &RETRY_BACKOFFS,
    )
}

fn submit_with_policy(
    endpoint: &str,
    record_id: &str,
    payloads: &[Payload],
    upload_token: Option<&str>,
    https_only: bool,
    backoffs: &[Duration],
) -> Result<Option<String>, String> {
    let config = ureq::Agent::config_builder()
        .https_only(https_only)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(5)))
        .timeout_send_request(Some(Duration::from_secs(5)))
        .timeout_recv_response(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent(USER_AGENT)
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let safe_record_id = sanitize_id_token(record_id).unwrap_or_else(|| "unknown".into());
    let idempotency_key = format!("vr-fov-{safe_record_id}");
    let auth_header = upload_token
        .and_then(sanitize_id_token)
        .map(|tok| format!("Bearer {tok}"));

    let mut attempt = 0usize;
    loop {
        let mut req = agent
            .post(endpoint)
            .header("Accept", "application/json")
            .header("Idempotency-Key", &idempotency_key)
            .header("X-VR-FOV-Record-Id", &safe_record_id);
        if let Some(auth) = &auth_header {
            req = req.header("Authorization", auth);
        }

        match req.send_json(payloads) {
            Ok(mut response) => {
                let status = response.status().as_u16();
                if (200..300).contains(&status) {
                    let body: serde_json::Value = response
                        .body_mut()
                        .with_config()
                        .limit(MAX_RESPONSE_BYTES)
                        .read_json()
                        .unwrap_or(serde_json::Value::Null);
                    let remote_id = body
                        .get("id")
                        .and_then(|v| v.as_str())
                        .and_then(sanitize_id_token);
                    return Ok(remote_id);
                }
                if (300..400).contains(&status) {
                    return Err("Server attempted a redirect (blocked for security)".into());
                }
                let retryable = matches!(status, 408 | 429 | 500 | 502 | 503 | 504);
                if retryable && attempt < backoffs.len() {
                    std::thread::sleep(backoffs[attempt]);
                    attempt += 1;
                    continue;
                }
                return Err(format_http_status(status));
            }
            Err(err) => {
                let retryable = matches!(
                    err,
                    ureq::Error::Timeout(_)
                        | ureq::Error::Io(_)
                        | ureq::Error::ConnectionFailed
                );
                if retryable && attempt < backoffs.len() {
                    std::thread::sleep(backoffs[attempt]);
                    attempt += 1;
                    continue;
                }
                return Err(sanitize_error(&err.to_string()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_records_have_unique_ids() {
        let vals = [[45; POINT_COUNT]; 2];
        let a = Record::new(&vals, Gaze::Fixed, 16, "Index", 0.063, None);
        let b = Record::new(&vals, Gaze::Follow, 16, "Index", 0.063, None);
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn validate_https_url_rejects_unsafe_urls() {
        assert!(validate_https_url("https://db.example.com/api/fov").is_ok());
        assert!(validate_https_url("https://db.example.com:8443/submit?v=1").is_ok());
        assert!(validate_https_url("").is_err());
        assert!(validate_https_url("http://db.example.com/api/fov").is_err());
        assert!(validate_https_url("file:///C:/Windows/calc.exe").is_err());
        assert!(validate_https_url("https://user:pass@db.example.com/api").is_err());
        assert!(validate_https_url("https://db.example.com/api\r\nX-Injected: 1").is_err());
        assert!(validate_https_url("https:///no-host").is_err());
    }

    #[test]
    fn validate_payloads_checks_integrity() {
        let vals = [[45; POINT_COUNT]; 2];
        let rec = Record::new(&vals, Gaze::Fixed, 16, "Index", 0.063, None);
        assert!(validate_payloads(&rec.payloads).is_ok());

        // Missing eye
        assert!(validate_payloads(&rec.payloads[..2]).is_err());

        // Angle out of range (> 180)
        let mut bad_angle = rec.payloads.clone();
        bad_angle[0].values = "181,45,45,45,45,45,45,45,45,45,45,45,45,45,45,45".into();
        assert!(validate_payloads(&bad_angle).is_err());

        // Zero zoom
        let mut bad_zoom = rec.payloads.clone();
        bad_zoom[0].zoom = 0;
        assert!(validate_payloads(&bad_zoom).is_err());
    }

    #[test]
    fn submit_rejects_plaintext_http_before_network() {
        let vals = [[45; POINT_COUNT]; 2];
        let rec = Record::new(&vals, Gaze::Fixed, 16, "Index", 0.063, None);
        let err = submit("http://127.0.0.1:9/submit", &rec.id, &rec.payloads, None).unwrap_err();
        assert!(err.contains("https://"), "unexpected error: {err}");
    }

    fn read_http_request(stream: &mut std::net::TcpStream) -> String {
        use std::io::Read;
        let mut data = Vec::new();
        let mut chunk = [0u8; 1024];
        let mut header_end = None;
        let mut content_len = 0usize;
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    data.extend_from_slice(&chunk[..n]);
                    if header_end.is_none()
                        && let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n")
                    {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&data[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':')
                                && k.eq_ignore_ascii_case("content-length")
                            {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                    if let Some(end) = header_end
                        && data.len() >= end + content_len
                    {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&data).into_owned()
    }

    fn spawn_mock_server(
        responses: Vec<&'static str>,
    ) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::Write;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for resp in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                seen.push(read_http_request(&mut stream));
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Write);
            }
            seen
        });
        (format!("http://{addr}/submit"), handle)
    }

    #[test]
    fn submit_retries_503_with_consistent_idempotency_key() {
        let vals = [[45; POINT_COUNT]; 2];
        let rec = Record::new(&vals, Gaze::Fixed, 16, "Index", 0.063, None);
        let (url, handle) = spawn_mock_server(vec![
            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"id\":\"srv_42\"}",
        ]);
        let res = submit_with_policy(
            &url,
            "rec123",
            &rec.payloads,
            Some("vrfov_testtoken123"),
            false,
            &[Duration::from_millis(10), Duration::from_millis(10)],
        );
        assert_eq!(res, Ok(Some("srv_42".into())));
        let requests = handle.join().unwrap();
        assert_eq!(requests.len(), 2);
        for req in requests {
            assert!(
                req.to_ascii_lowercase().contains("idempotency-key: vr-fov-rec123"),
                "missing Idempotency-Key header in:\n{req}"
            );
            assert!(
                req.to_ascii_lowercase().contains("authorization: bearer vrfov_testtoken123"),
                "missing Authorization Bearer header in:\n{req}"
            );
        }
    }

    #[test]
    fn submit_blocks_redirects_and_does_not_retry_400() {
        let vals = [[45; POINT_COUNT]; 2];
        let rec = Record::new(&vals, Gaze::Fixed, 16, "Index", 0.063, None);

        // 302 redirect must be blocked immediately without following.
        let (url, handle) = spawn_mock_server(vec![
            "HTTP/1.1 302 Found\r\nLocation: http://evil.example/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ]);
        let err = submit_with_policy(&url, "r1", &rec.payloads, None, false, &[Duration::from_millis(5)])
            .unwrap_err();
        assert!(err.to_ascii_lowercase().contains("redirect"), "unexpected: {err}");
        assert_eq!(handle.join().unwrap().len(), 1);

        // 400 Bad Request must not retry.
        let (url, handle) = spawn_mock_server(vec![
            "HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ]);
        let err = submit_with_policy(&url, "r2", &rec.payloads, None, false, &[Duration::from_millis(5)])
            .unwrap_err();
        assert!(err.contains("400"), "unexpected: {err}");
        assert_eq!(handle.join().unwrap().len(), 1);
    }

    #[test]
    fn submit_sanitizes_remote_id_and_bounds_response_size() {
        let vals = [[45; POINT_COUNT]; 2];
        let rec = Record::new(&vals, Gaze::Fixed, 16, "Index", 0.063, None);

        // Malicious remote_id with control chars / spaces is dropped, and malformed upload_token
        // with CRLF is ignored rather than injected into HTTP headers.
        let (url, handle) = spawn_mock_server(vec![
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 26\r\nConnection: close\r\n\r\n{\"id\":\"bad id\\r\\ninject\"}",
        ]);
        let res = submit_with_policy(&url, "r3", &rec.payloads, Some("bad\r\nX-Evil: 1"), false, &[]);
        assert_eq!(res, Ok(None));
        let reqs = handle.join().unwrap();
        assert!(!reqs[0].to_ascii_lowercase().contains("x-evil"));
        assert!(!reqs[0].to_ascii_lowercase().contains("authorization:"));
    }

    #[test]
    fn resolve_results_path_handles_legacy_migration_aliases_and_renamed_files() {
        let tmp = std::env::temp_dir().join(format!(
            "vr-fov-store-test-{}",
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        // 1. Legacy file directly next to exe migrates automatically into results/.
        let legacy = tmp.join("VR_FOV_Index.json");
        std::fs::write(&legacy, "[]").unwrap();
        let (resolved, alias) = resolve_results_path_in(&tmp, "Index", &Config::default());
        assert_eq!(resolved, tmp.join("results").join("VR_FOV_Index.json"));
        assert_eq!(alias, None);
        assert!(resolved.exists());
        assert!(!legacy.exists());

        // 2. Renamed file in results/ with reportedModel == "Oculus Quest2" is auto-detected.
        let vals = [[45; POINT_COUNT]; 2];
        let mut q3 = Record::new(&vals, Gaze::Fixed, 16, "Meta Quest 3", 0.063, None);
        q3.reported_model = Some("Oculus Quest2".into());
        let q3_path = tmp.join("results").join("VR_FOV_Meta_Quest_3.json");
        save_results(&q3_path, &[q3]).unwrap();
        let (resolved, alias) = resolve_results_path_in(&tmp, "Oculus Quest2", &Config::default());
        assert_eq!(resolved, q3_path);
        assert_eq!(alias.as_deref(), Some("Meta Quest 3"));

        // 3. Explicit config.model_aliases overrides reported model.
        let mut cfg = Config::default();
        cfg.model_aliases
            .insert("Oculus Quest2".into(), "Quest Pro".into());
        let (resolved, alias) = resolve_results_path_in(&tmp, "Oculus Quest2", &cfg);
        assert_eq!(resolved, tmp.join("results").join("VR_FOV_Quest_Pro.json"));
        assert_eq!(alias.as_deref(), Some("Quest Pro"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn results_file_names() {
        assert_eq!(
            results_file_name("Oculus Quest2"),
            "VR_FOV_Oculus_Quest2.json"
        );
        assert_eq!(
            results_file_name("Vive MV / Pro"),
            "VR_FOV_Vive_MV_Pro.json"
        );
        assert_eq!(results_file_name("  "), "VR_FOV_Unknown.json");
    }

    /// Every sample and imported results file holds one headset's sessions under that
    /// headset's file name, with derived fields as the app computes them, and round-trips
    /// unchanged. Imported WIMFOV sessions have no theoretical max.
    #[test]
    fn reads_results_files() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = 0;
        for (dir, with_max) in [("tests/fixtures", true), ("imports/wimfov", false)] {
            for entry in std::fs::read_dir(root.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                let records: Vec<Record> = serde_json::from_str(&text).unwrap();
                for record in &records {
                    assert_eq!(record.payloads.len(), 3);
                    let values = |i: usize| -> [u32; POINT_COUNT] {
                        let v: Vec<u32> = record.payloads[i]
                            .values
                            .split(',')
                            .map(|s| s.parse().unwrap())
                            .collect();
                        v.try_into().unwrap()
                    };
                    // Derived fields match what the app computes from the payload values.
                    let first = &record.payloads[0];
                    let mut rebuilt = Record::new(
                        &[values(0), values(1)],
                        first.gaze,
                        first.points,
                        &first.model,
                        first.ipd as f32 / 100_000.0,
                        record.theoretical_max.clone(),
                    );
                    // The app always records OpenVR; WIMFOV imports keep their unknown platform.
                    for (p, original) in rebuilt.payloads.iter_mut().zip(&record.payloads) {
                        p.family.clone_from(&original.family);
                    }
                    assert_eq!(rebuilt.payloads, record.payloads);
                    assert_eq!(rebuilt.stereo_overlap, record.stereo_overlap);
                    assert_eq!(rebuilt.sphere_coverage, record.sphere_coverage);
                    assert_eq!(
                        record.theoretical_max.as_ref().map(|m| m.left.len()),
                        with_max.then_some(72)
                    );
                    for p in &record.payloads {
                        assert_eq!(
                            results_file_name(&p.model),
                            path.file_name().unwrap().to_str().unwrap()
                        );
                    }
                }
                let original: serde_json::Value = serde_json::from_str(&text).unwrap();
                assert_eq!(serde_json::to_value(&records).unwrap(), original);
                files += 1;
            }
        }
        assert_eq!(files, 11);
    }
}
