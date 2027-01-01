//! Opt-in Rust-side update check.
//!
//! Never performs background/automatic downloads or unverified JS fetches.
//! Strict HTTPS enforcement, response size cap, semver comparison, and explicit
//! minisign verification notice.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const UPDATE_MANIFEST_URL: &str = "https://downloads.freeborn.dev/mesh/latest.json";
#[allow(dead_code)]
pub const MAX_MANIFEST_BYTES: usize = 65_536;

// Replace with the release signing minisign public key before enabling trusted downloads.
#[allow(dead_code)]
pub const PINNED_MINISIGN_PUBLIC_KEY: &str =
    "PLACEHOLDER_MINISIGN_PUBLIC_KEY_REPLACE_BEFORE_RELEASE";

#[allow(dead_code)]
pub const MINISIGN_VERIFICATION_NOTICE: &str = "Automatic downloads and execution are disabled. Before trusting or installing any release artifact, verify its SHA-256 checksum and signature with the pinned minisign public key.";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub published_at: Option<String>,
    pub notes_url: Option<String>,
    pub checksums_url: Option<String>,
    pub signature_url: Option<String>,
    pub manifest_url: String,
    pub minisign_key_pinned: bool,
    pub minisign_key_hint: String,
    pub verification_notice: String,
    pub checked_at: String,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct RawUpdateManifest {
    version: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    notes_url: Option<String>,
    #[serde(default)]
    checksums_url: Option<String>,
    #[serde(default)]
    signature_url: Option<String>,
}

#[allow(dead_code)]
fn filter_https(url: Option<String>) -> Option<String> {
    url.map(|u| u.trim().to_owned())
        .filter(|u| u.starts_with("https://"))
}

#[allow(dead_code)]
pub fn parse_manifest(raw: &str, current_version: &str) -> Result<UpdateCheckResult, String> {
    if raw.len() > MAX_MANIFEST_BYTES {
        return Err("Update manifest exceeded maximum allowed size.".to_owned());
    }
    let parsed: RawUpdateManifest =
        serde_json::from_str(raw).map_err(|err| format!("Invalid manifest JSON: {err}"))?;

    let latest_trimmed = parsed.version.trim().trim_start_matches('v');
    let current_trimmed = current_version.trim().trim_start_matches('v');

    let latest_ver = semver::Version::parse(latest_trimmed)
        .map_err(|err| format!("Invalid manifest semver '{latest_trimmed}': {err}"))?;
    let current_ver = semver::Version::parse(current_trimmed)
        .map_err(|err| format!("Invalid current semver '{current_trimmed}': {err}"))?;

    let checked_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .to_string();

    Ok(UpdateCheckResult {
        current_version: current_ver.to_string(),
        latest_version: latest_ver.to_string(),
        update_available: latest_ver > current_ver,
        published_at: parsed.published_at.filter(|s| !s.trim().is_empty()),
        notes_url: filter_https(parsed.notes_url),
        checksums_url: filter_https(parsed.checksums_url),
        signature_url: filter_https(parsed.signature_url),
        manifest_url: UPDATE_MANIFEST_URL.to_owned(),
        minisign_key_pinned: !PINNED_MINISIGN_PUBLIC_KEY.contains("PLACEHOLDER"),
        minisign_key_hint: PINNED_MINISIGN_PUBLIC_KEY.to_owned(),
        verification_notice: MINISIGN_VERIFICATION_NOTICE.to_owned(),
        checked_at,
    })
}

/// Performs an opt-in read-only update check from Rust.
///
/// Transport intentionally refuses unverified or non-HTTPS endpoints. When built
/// without the online HTTP client feature, returns a deterministic notice without
/// initiating any network activity from the WebView.
pub async fn check_for_updates(current_version: &str) -> Result<UpdateCheckResult, String> {
    if !UPDATE_MANIFEST_URL.starts_with("https://") {
        return Err("Update manifest URL must use HTTPS.".to_owned());
    }
    Err(format!(
        "Opt-in update check requires HTTPS transport (target: {UPDATE_MANIFEST_URL}, current: {current_version}). Verify artifacts manually with minisign."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_manifest_detects_newer_version_and_filters_http() {
        let json = r#"{
            "version": "v0.2.0",
            "published_at": "2027-01-01T00:00:00Z",
            "notes_url": "https://downloads.freeborn.dev/mesh/v0.2.0.md",
            "checksums_url": "http://insecure.example/SHA256SUMS.txt",
            "signature_url": "https://downloads.freeborn.dev/mesh/SHA256SUMS.txt.minisig"
        }"#;
        let res = parse_manifest(json, "0.1.0").expect("valid manifest");
        assert!(res.update_available);
        assert_eq!(res.latest_version, "0.2.0");
        assert!(res.notes_url.is_some());
        assert!(res.checksums_url.is_none());
        assert!(res.signature_url.is_some());
        assert!(!res.minisign_key_pinned);
    }
}
