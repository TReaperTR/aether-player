//! GitHub Releases in-app update checker for AetherPlayer.
//!
//! Queries `GET /repos/TReaperTR/aether-player/releases/latest` on explicit user request
//! (zero startup network probes or modal interruptions), compares SemVer tags strictly,
//! skips drafts/pre-releases, validates repository URLs, and maps offline / HTTP 404 /
//! rate-limit conditions quietly to [`UpdateCheckOutcome::Unavailable`].

use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Current crate version embedded at compile time (`Cargo.toml`).
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Canonical GitHub repository (`owner/repo`).
pub const GITHUB_REPO: &str = "TReaperTR/aether-player";
/// GitHub Releases REST API endpoint for the latest stable release.
pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/TReaperTR/aether-player/releases/latest";
/// Public GitHub Releases page URL.
pub const GITHUB_RELEASES_URL: &str = "https://github.com/TReaperTR/aether-player/releases";

const GITHUB_REPO_URL_PREFIX: &str = "https://github.com/TReaperTR/aether-player/";
const UPDATER_USER_AGENT: &str = concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"));
const UPDATE_CHECK_TIMEOUT_SECS: u64 = 5;

/// Metadata for a newer stable GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub name: Option<String>,
    pub published_at: Option<String>,
}

/// Outcome of an in-app GitHub Releases version check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String, latest: String },
    UpdateAvailable(ReleaseInfo),
    Unavailable,
}

/// A single dot-separated SemVer 2.0.0 pre-release identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrereleaseIdent {
    Numeric(u64),
    AlphaNumeric(String),
}

impl Ord for PrereleaseIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            // SemVer 2.0.0 §11.4.3: numeric identifiers always have lower precedence than non-numeric.
            (Self::Numeric(_), Self::AlphaNumeric(_)) => Ordering::Less,
            (Self::AlphaNumeric(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNumeric(a), Self::AlphaNumeric(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PrereleaseIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for PrereleaseIdent {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Numeric(n) => write!(f, "{n}"),
            Self::AlphaNumeric(s) => f.write_str(s),
        }
    }
}

/// Parsed SemVer 2.0.0 version (ignoring `+build` metadata for precedence).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Vec<PrereleaseIdent>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        self.major
            .cmp(&other.major)
            .then_with(|| self.minor.cmp(&other.minor))
            .then_with(|| self.patch.cmp(&other.patch))
            .then_with(|| match (self.prerelease.is_empty(), other.prerelease.is_empty()) {
                // Stable release has higher precedence than any pre-release of the same core version.
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.prerelease.cmp(&other.prerelease),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.prerelease.is_empty() {
            f.write_str("-")?;
            for (idx, ident) in self.prerelease.iter().enumerate() {
                if idx > 0 {
                    f.write_str(".")?;
                }
                write!(f, "{ident}")?;
            }
        }
        Ok(())
    }
}

fn parse_strict_u64_ident(seg: &str) -> Option<u64> {
    if seg.is_empty() || !seg.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if seg.len() > 1 && seg.starts_with('0') {
        return None;
    }
    seg.parse::<u64>().ok()
}

fn is_valid_build_metadata(build: &str) -> bool {
    if build.is_empty() {
        return false;
    }
    build.split('.').all(|seg| {
        !seg.is_empty()
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Parses a SemVer 2.0.0 version tag (with optional leading `v`/`V` and `+build` metadata).
///
/// Rejects malformed strings, missing components, invalid characters, and leading-zero numeric
/// components.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);

    let (without_build, build_opt) = match without_v.split_once('+') {
        Some((left, build)) => (left, Some(build)),
        None => (without_v, None),
    };
    if let Some(build) = build_opt {
        if !is_valid_build_metadata(build) {
            return None;
        }
    }

    let (core, pre_opt) = match without_build.split_once('-') {
        Some((left, pre)) => (left, Some(pre)),
        None => (without_build, None),
    };

    let mut core_parts = core.split('.');
    let major = parse_strict_u64_ident(core_parts.next()?)?;
    let minor = parse_strict_u64_ident(core_parts.next()?)?;
    let patch = parse_strict_u64_ident(core_parts.next()?)?;
    if core_parts.next().is_some() {
        return None;
    }

    let mut prerelease = Vec::new();
    if let Some(pre) = pre_opt {
        if pre.is_empty() {
            return None;
        }
        for seg in pre.split('.') {
            if seg.is_empty()
                || !seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            if seg.bytes().all(|b| b.is_ascii_digit()) {
                let n = parse_strict_u64_ident(seg)?;
                prerelease.push(PrereleaseIdent::Numeric(n));
            } else {
                prerelease.push(PrereleaseIdent::AlphaNumeric(seg.to_string()));
            }
        }
    }

    Some(SemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Returns `true` iff both `current` and `candidate` are valid SemVer strings and
/// `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_semver(current), parse_semver(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

#[derive(Debug, Deserialize)]
struct GithubReleasePayload {
    tag_name: Option<String>,
    html_url: Option<String>,
    name: Option<String>,
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

fn clean_optional_text(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn is_trusted_release_url(url: &str) -> bool {
    url.starts_with(GITHUB_REPO_URL_PREFIX)
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '&' | '|' | '<' | '>' | '^' | '"'))
}

/// Parses a GitHub Releases JSON payload against `current_version`.
pub fn parse_github_release_outcome(body: &str, current_version: &str) -> UpdateCheckOutcome {
    let Ok(payload) = serde_json::from_str::<GithubReleasePayload>(body) else {
        return UpdateCheckOutcome::Unavailable;
    };
    if payload.draft || payload.prerelease {
        return UpdateCheckOutcome::Unavailable;
    }

    let Some(tag_name) = clean_optional_text(payload.tag_name) else {
        return UpdateCheckOutcome::Unavailable;
    };
    let Some(latest_ver) = parse_semver(&tag_name) else {
        return UpdateCheckOutcome::Unavailable;
    };
    let Some(cur_ver) = parse_semver(current_version) else {
        return UpdateCheckOutcome::Unavailable;
    };

    let Some(html_url) = clean_optional_text(payload.html_url) else {
        return UpdateCheckOutcome::Unavailable;
    };
    if !is_trusted_release_url(&html_url) {
        return UpdateCheckOutcome::Unavailable;
    }

    if latest_ver > cur_ver {
        UpdateCheckOutcome::UpdateAvailable(ReleaseInfo {
            version: latest_ver.to_string(),
            tag_name,
            html_url,
            name: clean_optional_text(payload.name),
            published_at: clean_optional_text(payload.published_at),
        })
    } else {
        UpdateCheckOutcome::UpToDate {
            current: cur_ver.to_string(),
            latest: latest_ver.to_string(),
        }
    }
}

/// Checks GitHub Releases for a newer stable release of AetherPlayer.
pub async fn check_latest_github_release(http: &reqwest::Client) -> UpdateCheckOutcome {
    check_latest_github_release_at(http, GITHUB_RELEASES_API, APP_VERSION).await
}

/// Checks an explicit GitHub Releases JSON endpoint against `current_version`
/// (supports offline mock-HTTP unit testing).
pub async fn check_latest_github_release_at(
    http: &reqwest::Client,
    url: &str,
    current_version: &str,
) -> UpdateCheckOutcome {
    let resp = match http
        .get(url)
        .timeout(Duration::from_secs(UPDATE_CHECK_TIMEOUT_SECS))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(reqwest::header::USER_AGENT, UPDATER_USER_AGENT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(_) => return UpdateCheckOutcome::Unavailable,
    };

    if !resp.status().is_success() {
        return UpdateCheckOutcome::Unavailable;
    }

    let Ok(body) = resp.text().await else {
        return UpdateCheckOutcome::Unavailable;
    };
    parse_github_release_outcome(&body, current_version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn spawn_mock_release_server(
        status_line: &'static str,
        body: String,
    ) -> (String, Arc<Mutex<String>>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock listener");
        let addr = listener.local_addr().expect("mock listener local_addr");
        let captured = Arc::new(Mutex::new(String::new()));
        let captured_srv = Arc::clone(&captured);

        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req_text = String::from_utf8_lossy(&buf[..n]).into_owned();
                if let Ok(mut guard) = captured_srv.lock() {
                    *guard = req_text;
                }
                let response = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });

        (format!("http://{addr}/repos/TReaperTR/aether-player/releases/latest"), captured, handle)
    }

    #[test]
    fn constants_match_v0_3_0_repository_contract() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        assert_eq!(APP_VERSION, "0.3.1");
        assert_eq!(GITHUB_REPO, "TReaperTR/aether-player");
        assert_eq!(
            GITHUB_RELEASES_API,
            "https://api.github.com/repos/TReaperTR/aether-player/releases/latest"
        );
        assert_eq!(
            GITHUB_RELEASES_URL,
            "https://github.com/TReaperTR/aether-player/releases"
        );
        assert_eq!(
            UPDATER_USER_AGENT,
            concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"))
        );
        assert_eq!(UPDATER_USER_AGENT, "AetherPlayer/0.3.1");
    }

    #[test]
    fn semver_parsing_and_comparison_cover_v_prefix_build_prerelease_and_malformed() {
        let v = parse_semver("v0.2.0+build.42").expect("parse v0.2.0+build.42");
        assert_eq!(v.major, 0);
        assert_eq!(v.minor, 2);
        assert_eq!(v.patch, 0);
        assert!(v.prerelease.is_empty());
        assert_eq!(v.to_string(), "0.2.0");

        let v_upper = parse_semver("V1.10.3-rc.2+sha.abc").expect("parse V1.10.3-rc.2");
        assert_eq!(v_upper.to_string(), "1.10.3-rc.2");

        // Core ordering
        assert!(is_newer_version("0.2.0", "0.2.1"));
        assert!(is_newer_version("0.2.0", "v0.3.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "v0.2.0+build.99"));
        assert!(!is_newer_version("0.2.1", "0.2.0"));

        // Stable > prerelease
        assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0-rc.1"));

        // Numeric vs lexical prerelease segments
        assert!(is_newer_version("0.2.0-rc.2", "0.2.0-rc.10"));
        assert!(is_newer_version("0.2.0-alpha.1", "0.2.0-alpha.beta"));
        assert!(is_newer_version("0.2.0-alpha", "0.2.0-alpha.1"));
        assert!(is_newer_version("0.2.0-alpha", "0.2.0-beta"));

        // Malformed inputs rejected cleanly
        for bad in [
            "",
            "v",
            "0.2",
            "0.2.0.1",
            "01.2.0",
            "0.02.0",
            "0.2.0-",
            "0.2.0+",
            "0.2.0-rc..1",
            "0.2.0-rc.01",
            "vv0.2.0",
            "release-latest",
        ] {
            assert!(
                parse_semver(bad).is_none(),
                "expected malformed SemVer '{bad}' to be rejected"
            );
            assert!(!is_newer_version("0.2.0", bad));
            assert!(!is_newer_version(bad, "0.3.0"));
        }
    }

    #[test]
    fn mock_http_200_update_available_verifies_headers_and_release_info() {
        let body = serde_json::json!({
            "tag_name": "v0.3.0",
            "name": "AetherPlayer v0.3.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0",
            "published_at": "2026-12-30T18:00:00Z",
            "draft": false,
            "prerelease": false
        })
        .to_string();

        let (url, captured, srv) = spawn_mock_release_server("200 OK", body);
        let client = reqwest::Client::new();
        let outcome = crate::tokio_runtime()
            .block_on(check_latest_github_release_at(&client, &url, "0.2.0"));
        let _ = srv.join();

        assert_eq!(
            outcome,
            UpdateCheckOutcome::UpdateAvailable(ReleaseInfo {
                version: "0.3.0".to_string(),
                tag_name: "v0.3.0".to_string(),
                html_url: "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0"
                    .to_string(),
                name: Some("AetherPlayer v0.3.0".to_string()),
                published_at: Some("2026-12-30T18:00:00Z".to_string()),
            })
        );

        let req_raw = captured.lock().unwrap().to_ascii_lowercase();
        assert!(
            req_raw.contains("accept: application/vnd.github+json"),
            "missing GitHub Accept header: {req_raw}"
        );
        assert!(
            req_raw.contains("x-github-api-version: 2022-11-28"),
            "missing X-GitHub-Api-Version header: {req_raw}"
        );
        let expected_ua = format!("user-agent: aetherplayer/{}", APP_VERSION.to_ascii_lowercase());
        assert!(
            req_raw.contains(&expected_ua),
            "missing unified User-Agent header ({expected_ua}): {req_raw}"
        );
    }

    #[test]
    fn mock_http_200_up_to_date_returns_up_to_date() {
        let body = serde_json::json!({
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false
        })
        .to_string();

        let (url, _, srv) = spawn_mock_release_server("200 OK", body);
        let client = reqwest::Client::new();
        let outcome = crate::tokio_runtime()
            .block_on(check_latest_github_release_at(&client, &url, "0.2.0"));
        let _ = srv.join();

        assert_eq!(
            outcome,
            UpdateCheckOutcome::UpToDate {
                current: "0.2.0".to_string(),
                latest: "0.2.0".to_string(),
            }
        );
    }

    #[test]
    fn mock_http_404_429_draft_prerelease_and_untrusted_url_return_unavailable() {
        let client = reqwest::Client::new();
        let rt = crate::tokio_runtime();

        // HTTP 404 (no releases published yet)
        let (url_404, _, srv_404) =
            spawn_mock_release_server("404 Not Found", r#"{"message":"Not Found"}"#.to_string());
        assert_eq!(
            rt.block_on(check_latest_github_release_at(&client, &url_404, "0.2.0")),
            UpdateCheckOutcome::Unavailable
        );
        let _ = srv_404.join();

        // HTTP 429 rate limit
        let (url_429, _, srv_429) = spawn_mock_release_server(
            "429 Too Many Requests",
            r#"{"message":"API rate limit exceeded"}"#.to_string(),
        );
        assert_eq!(
            rt.block_on(check_latest_github_release_at(&client, &url_429, "0.2.0")),
            UpdateCheckOutcome::Unavailable
        );
        let _ = srv_429.join();

        // Draft release skipped
        let draft_body = serde_json::json!({
            "tag_name": "v0.9.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.9.0",
            "draft": true,
            "prerelease": false
        })
        .to_string();
        let (url_draft, _, srv_draft) = spawn_mock_release_server("200 OK", draft_body);
        assert_eq!(
            rt.block_on(check_latest_github_release_at(&client, &url_draft, "0.2.0")),
            UpdateCheckOutcome::Unavailable
        );
        let _ = srv_draft.join();

        // Prerelease skipped
        let pre_body = serde_json::json!({
            "tag_name": "v0.3.0-rc.1",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0-rc.1",
            "draft": false,
            "prerelease": true
        })
        .to_string();
        assert_eq!(
            parse_github_release_outcome(&pre_body, "0.2.0"),
            UpdateCheckOutcome::Unavailable
        );

        // Untrusted / spoofed html_url rejected
        let spoofed_body = serde_json::json!({
            "tag_name": "v0.9.9",
            "html_url": "https://evil.example.com/aether-player/releases/tag/v0.9.9",
            "draft": false,
            "prerelease": false
        })
        .to_string();
        assert_eq!(
            parse_github_release_outcome(&spoofed_body, "0.2.0"),
            UpdateCheckOutcome::Unavailable
        );

        // Unreachable loopback port -> Unavailable (no panic/error)
        assert_eq!(
            rt.block_on(check_latest_github_release_at(
                &client,
                "http://127.0.0.1:1/releases/latest",
                "0.2.0"
            )),
            UpdateCheckOutcome::Unavailable
        );
    }
}
