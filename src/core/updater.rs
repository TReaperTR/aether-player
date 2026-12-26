//! GitHub Releases in-app update checker and hardened 1-click zero-CMD auto-updater
//! for AetherPlayer.
//!
//! Capabilities:
//! - Checks `GET /repos/TReaperTR/aether-player/releases/latest` comparing SemVer 2.0.0 strictly,
//!   skipping drafts/pre-releases, validating repository URLs, and extracting Windows x64 ZIP +
//!   `SHA256SUMS.txt` release assets + release notes markdown (`body`).
//! - Pure-Rust FIPS 180-4 streaming SHA-256 (`Sha256`, `sha256_hex`, `parse_sha256sums`) with zero
//!   external cryptography crates.
//! - Hardened HTTPS download client enforcing host allowlist (`github.com`,
//!   `objects.githubusercontent.com`, `release-assets.githubusercontent.com`) on EVERY redirect hop.
//! - Dual SHA-256 verification (`.zip` archive AND extracted `aether-gpui.exe`) plus strict
//!   Windows x64 GUI PE32+ validation (`MZ`, `PE\0\0`, `0x8664`, `0x020B`, `Subsystem == 2`).
//! - Zero-shell atomic binary swap via Win32 `MoveFileExW` (`MOVEFILE_REPLACE_EXISTING |
//!   MOVEFILE_WRITE_THROUGH`) with immediate rollback on error, clean relaunch with
//!   `--updated-from=<APP_VERSION>`, and background post-update artifact cleanup (`10×250ms`).

use std::cmp::Ordering;
use std::collections::HashMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use parking_lot::RwLock;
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

const ALLOWED_DOWNLOAD_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_REDIRECT_HOPS: usize = 5;
const MAX_SHA256SUMS_BYTES: usize = 64 * 1024;
const MAX_STAGED_META_BYTES: usize = 64 * 1024;
const MAX_UPDATE_ZIP_BYTES: usize = 100 * 1024 * 1024;
const MAX_EXTRACTED_EXE_BYTES: usize = 128 * 1024 * 1024;
const STAGED_EXE_FILENAME: &str = "aether-gpui.new.exe";
const STAGED_EXE_PART_FILENAME: &str = "aether-gpui.new.exe.part";
const STAGED_META_FILENAME: &str = "aether-gpui.new.json";
const STAGED_META_PART_FILENAME: &str = "aether-gpui.new.json.part";
const BACKUP_EXE_FILENAME: &str = "aether-gpui.old.exe";
const TARGET_EXE_ENTRY_NAME: &str = "aether-gpui.exe";

/// Metadata for a newer stable GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub name: Option<String>,
    pub published_at: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub zip_asset_name: Option<String>,
    #[serde(default)]
    pub zip_asset_url: Option<String>,
    #[serde(default)]
    pub zip_asset_size: Option<u64>,
    #[serde(default)]
    pub sha256sums_url: Option<String>,
}

impl ReleaseInfo {
    /// Returns `true` when this release carries all assets required for 1-click verified self-update
    /// (`AetherPlayer-*-windows-x64.zip` and `SHA256SUMS.txt`).
    pub fn has_auto_update_assets(&self) -> bool {
        self.zip_asset_name.is_some()
            && self.zip_asset_url.is_some()
            && self.sha256sums_url.is_some()
    }
}

/// Outcome of an in-app GitHub Releases version check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String, latest: String },
    UpdateAvailable(ReleaseInfo),
    Unavailable,
}

/// Live atomic progress tracker shared between `download_and_stage_update` and the GPUI banner/UI.
#[derive(Debug)]
pub struct UpdateProgress {
    pub downloaded_bytes: AtomicU64,
    pub total_bytes: AtomicU64,
    pub phase: RwLock<String>,
}

impl Default for UpdateProgress {
    fn default() -> Self {
        Self::new(0)
    }
}

impl UpdateProgress {
    pub fn new(total_bytes: u64) -> Self {
        Self {
            downloaded_bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(total_bytes),
            phase: RwLock::new("Hazırlanıyor...".to_string()),
        }
    }

    pub fn set_phase(&self, phase: impl Into<String>) {
        *self.phase.write() = phase.into();
    }

    pub fn phase_text(&self) -> String {
        self.phase.read().clone()
    }

    pub fn downloaded(&self) -> u64 {
        self.downloaded_bytes.load(AtomicOrdering::Relaxed)
    }

    pub fn total(&self) -> u64 {
        self.total_bytes.load(AtomicOrdering::Relaxed)
    }

    pub fn fraction(&self) -> f32 {
        let total = self.total();
        if total == 0 {
            return 0.0;
        }
        (self.downloaded() as f64 / total as f64).clamp(0.0, 1.0) as f32
    }

    pub fn percent(&self) -> u8 {
        (self.fraction() * 100.0).round().clamp(0.0, 100.0) as u8
    }
}

/// Fully verified, PE-checked, SHA-256-validated binary staged next to the running executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub version: String,
    pub staged_exe_path: PathBuf,
    pub target_exe_path: PathBuf,
}

/// Sidecar metadata persisted atomically next to `aether-gpui.new.exe` (`aether-gpui.new.json`)
/// so background pre-staged updates survive app restarts and can be applied instantaneously.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StagedUpdateMeta {
    pub version: String,
    pub sha256: String,
    pub staged_from_version: String,
}

/// Returns the staged update sidecar path (`<exe_dir>\aether-gpui.new.json`) for `target_exe`.
pub fn staged_meta_path_for(target_exe: &Path) -> PathBuf {
    match target_exe.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.join(STAGED_META_FILENAME),
        _ => PathBuf::from(STAGED_META_FILENAME),
    }
}

// ============================================================================
// SEMVER 2.0.0 PARSER & COMPARATOR
// ============================================================================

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

// ============================================================================
// PURE-RUST FIPS 180-4 STREAMING SHA-256 (ZERO EXTERNAL CRYPTO CRATES)
// ============================================================================

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
    0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
    0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
    0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
    0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
    0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
    0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

/// Streaming FIPS 180-4 SHA-256 hasher (pure Rust, zero external dependencies).
#[derive(Debug, Clone)]
pub struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bytes: u64,
}

impl Default for Sha256 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256 {
    pub fn new() -> Self {
        Self {
            state: SHA256_INIT,
            buf: [0u8; 64],
            buf_len: 0,
            total_bytes: 0,
        }
    }

    fn compress(state: &mut [u32; 8], block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            let o = i * 4;
            w[i] = u32::from_be_bytes([block[o], block[o + 1], block[o + 2], block[o + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);

        if self.buf_len > 0 {
            let need = 64 - self.buf_len;
            if data.len() < need {
                self.buf[self.buf_len..self.buf_len + data.len()].copy_from_slice(data);
                self.buf_len += data.len();
                return;
            }
            self.buf[self.buf_len..64].copy_from_slice(&data[..need]);
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
            data = &data[need..];
        }

        let mut chunks = data.chunks_exact(64);
        for chunk in &mut chunks {
            let mut block = [0u8; 64];
            block.copy_from_slice(chunk);
            Self::compress(&mut self.state, &block);
        }

        let rem = chunks.remainder();
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;

        if self.buf_len > 56 {
            self.buf[self.buf_len..64].fill(0);
            let block = self.buf;
            Self::compress(&mut self.state, &block);
            self.buf_len = 0;
        }

        self.buf[self.buf_len..56].fill(0);
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        Self::compress(&mut self.state, &block);

        let mut out = [0u8; 32];
        for (i, word) in self.state.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    pub fn finalize_hex(self) -> String {
        let digest = self.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = fmt::write(&mut hex, format_args!("{b:02x}"));
        }
        hex
    }
}

/// Computes the lowercase 64-character SHA-256 hex digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize_hex()
}

/// Parses a GNU `sha256sum` formatted `SHA256SUMS.txt` file into `filename -> lowercase_hex`.
///
/// Strips optional UTF-8 BOM (`\u{FEFF}`), accepts both `<64-hex>  filename` and
/// `<64-hex> *filename`, strips optional leading `./`, ignores blank lines and `#` comments,
/// and rejects digests that are not strictly 64 hex chars.
pub fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    for raw_line in text.lines() {
        let line = raw_line.trim_start_matches('\u{FEFF}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(split_pos) = line.find(|c: char| c.is_ascii_whitespace()) else {
            continue;
        };
        let digest = &line[..split_pos];
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let rest = line[split_pos..].trim_start();
        let filename = rest
            .strip_prefix('*')
            .unwrap_or(rest)
            .strip_prefix("./")
            .unwrap_or_else(|| rest.strip_prefix('*').unwrap_or(rest))
            .trim();
        if filename.is_empty() {
            continue;
        }
        out.insert(filename.to_string(), digest.to_ascii_lowercase());
    }
    out
}

fn lookup_sha256_entry<'a>(sums: &'a HashMap<String, String>, filename: &str) -> Option<&'a str> {
    if let Some(exact) = sums.get(filename) {
        return Some(exact.as_str());
    }
    sums.iter()
        .find(|(k, _)| {
            let base = k.rsplit(['/', '\\']).next().unwrap_or(k.as_str());
            base.eq_ignore_ascii_case(filename)
        })
        .map(|(_, v)| v.as_str())
}

// ============================================================================
// URL ALLOWLIST & WINDOWS PE32+ GUI BINARY VERIFICATION
// ============================================================================

#[derive(Debug, Deserialize)]
struct GithubReleaseAssetPayload {
    name: Option<String>,
    browser_download_url: Option<String>,
    size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct GithubReleasePayload {
    tag_name: Option<String>,
    html_url: Option<String>,
    name: Option<String>,
    published_at: Option<String>,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GithubReleaseAssetPayload>,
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

fn is_windows_x64_zip_asset(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("aetherplayer-") && lower.ends_with("-windows-x64.zip")
}

/// Validates that `raw_url` uses HTTPS on the strict GitHub release asset allowlist
/// (`github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com`).
pub fn is_allowed_download_url(raw_url: &str) -> bool {
    is_allowed_download_url_with_mode(raw_url, false)
}

fn is_allowed_download_url_with_mode(raw_url: &str, allow_localhost_http: bool) -> bool {
    if raw_url.is_empty()
        || raw_url.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '&' | '|' | '<' | '>' | '^' | '"')
        })
    {
        return false;
    }
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    is_allowed_parsed_download_url(&parsed, allow_localhost_http)
}

fn is_allowed_parsed_download_url(parsed: &url::Url, allow_localhost_http: bool) -> bool {
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if allow_localhost_http
        && parsed.scheme() == "http"
        && (host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost"))
    {
        return true;
    }
    if parsed.scheme() != "https" {
        return false;
    }
    ALLOWED_DOWNLOAD_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

fn is_trusted_asset_download_url(raw_url: &str) -> bool {
    if !is_allowed_download_url(raw_url) {
        return false;
    }
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    if let Some(host) = parsed.host_str() {
        if host.eq_ignore_ascii_case("github.com") {
            return raw_url.starts_with(GITHUB_REPO_URL_PREFIX);
        }
    }
    true
}

/// Verifies that `bytes` is a valid Windows x64 GUI PE32+ executable:
/// - DOS header `MZ` magic
/// - PE signature `PE\0\0` at `e_lfanew`
/// - COFF `Machine == 0x8664` (`IMAGE_FILE_MACHINE_AMD64`)
/// - Optional Header PE32+ magic `0x020B`
/// - `Subsystem == 2` (`IMAGE_SUBSYSTEM_WINDOWS_GUI` — rejects console/CUI binaries)
pub fn verify_windows_gui_pe(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 0x40 {
        bail!("PE ikilisi çok kısa (DOS başlığı eksik).");
    }
    if &bytes[0..2] != b"MZ" {
        bail!("Geçersiz PE dosyası: MZ imzası bulunamadı.");
    }
    let e_lfanew = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    if e_lfanew < 0x40 {
        bail!("Geçersiz PE ofseti (e_lfanew={e_lfanew:#x}).");
    }
    let coff_off = e_lfanew
        .checked_add(4)
        .ok_or_else(|| anyhow!("PE başlık ofseti taşmış."))?;
    let opt_off = coff_off
        .checked_add(20)
        .ok_or_else(|| anyhow!("PE opsiyonel başlık ofseti taşmış."))?;
    let min_end = opt_off
        .checked_add(70)
        .ok_or_else(|| anyhow!("PE alt sistem ofseti taşmış."))?;
    if min_end > bytes.len() {
        bail!("PE ikilisi eksik veya bozuk (başlık sınır dışında).");
    }
    if &bytes[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        bail!("Geçersiz PE dosyası: PE\\0\\0 imzası bulunamadı.");
    }

    let machine = u16::from_le_bytes([bytes[coff_off], bytes[coff_off + 1]]);
    if machine != 0x8664 {
        bail!("Beklenmeyen PE mimarisi: {machine:#06x} (x64 0x8664 bekleniyordu).");
    }

    let size_of_opt = u16::from_le_bytes([bytes[coff_off + 16], bytes[coff_off + 17]]) as usize;
    if size_of_opt < 70 || opt_off.saturating_add(size_of_opt) > bytes.len() {
        bail!("Geçersiz PE opsiyonel başlık boyutu ({size_of_opt}).");
    }

    let opt_magic = u16::from_le_bytes([bytes[opt_off], bytes[opt_off + 1]]);
    if opt_magic != 0x020B {
        bail!("Beklenmeyen PE opsiyonel başlık türü: {opt_magic:#06x} (PE32+ 0x020B bekleniyordu).");
    }

    let subsystem = u16::from_le_bytes([bytes[opt_off + 68], bytes[opt_off + 69]]);
    if subsystem != 2 {
        bail!("Beklenmeyen Windows PE alt sistemi: {subsystem} (GUI=2 bekleniyordu).");
    }

    Ok(())
}

// ============================================================================
// GITHUB RELEASES CHECKER
// ============================================================================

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
        let mut zip_asset_name = None;
        let mut zip_asset_url = None;
        let mut zip_asset_size = None;
        let mut sha256sums_url = None;

        for asset in payload.assets {
            let Some(name) = clean_optional_text(asset.name) else {
                continue;
            };
            let Some(url) = clean_optional_text(asset.browser_download_url) else {
                continue;
            };
            if !is_trusted_asset_download_url(&url) {
                continue;
            }
            if zip_asset_url.is_none() && is_windows_x64_zip_asset(&name) {
                zip_asset_name = Some(name);
                zip_asset_url = Some(url);
                zip_asset_size = asset.size.filter(|&s| s > 0);
            } else if sha256sums_url.is_none() && name.eq_ignore_ascii_case("SHA256SUMS.txt") {
                sha256sums_url = Some(url);
            }
        }

        UpdateCheckOutcome::UpdateAvailable(ReleaseInfo {
            version: latest_ver.to_string(),
            tag_name,
            html_url,
            name: clean_optional_text(payload.name),
            published_at: clean_optional_text(payload.published_at),
            body: clean_optional_text(payload.body),
            zip_asset_name,
            zip_asset_url,
            zip_asset_size,
            sha256sums_url,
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

// ============================================================================
// PRE-FLIGHT WRITABILITY & DEV-BUILD GUARD
// ============================================================================

fn is_cargo_target_build_path(exe_path: &Path) -> bool {
    let comps: Vec<String> = exe_path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
        .collect();
    comps.windows(2).any(|w| {
        w[0] == "target" && matches!(w[1].as_str(), "debug" | "release" | "deps")
    })
}

fn can_self_update_in_place_for_exe(
    exe_path: &Path,
    reject_debug_assertions: bool,
) -> std::result::Result<PathBuf, String> {
    if reject_debug_assertions || is_cargo_target_build_path(exe_path) {
        return Err(
            "Geliştirme (Cargo) derlemesinde yerinde otomatik güncelleme kapalıdır; sürümü tarayıcıdan indirebilirsiniz."
                .to_string(),
        );
    }

    let Some(exe_dir) = exe_path.parent() else {
        return Err("Uygulama klasörü belirlenemedi.".to_string());
    };
    if !exe_dir.is_dir() {
        return Err("Uygulama klasörü erişilebilir değil.".to_string());
    }

    // Probe write permission in exe_dir (cleanly detects Program Files / read-only installs).
    let probe_path = exe_dir.join(format!(
        ".aether-update-probe-{}-{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    match File::create(&probe_path) {
        Ok(mut f) => {
            let write_res = f.write_all(b"ok");
            drop(f);
            let _ = fs::remove_file(&probe_path);
            if write_res.is_err() {
                return Err(
                    "Uygulama klasörüne yazılamıyor (salt okunur konum). Güncellemeyi tarayıcıdan indirebilirsiniz."
                        .to_string(),
                );
            }
            Ok(exe_path.to_path_buf())
        }
        Err(_) => Err(
            "Uygulama klasörü salt okunur (ör. Program Files). Güncellemeyi tarayıcıdan indirip kurabilirsiniz."
                .to_string(),
        ),
    }
}

/// Checks whether the currently running binary can safely self-update in place:
/// - Rejects Cargo `target\debug` / `target\release` and `debug_assertions` builds
/// - Probes real write permissions inside `exe_dir` (cleanly guiding read-only `Program Files`
///   installs to the browser release page with a clear Turkish message).
pub fn can_self_update_in_place() -> std::result::Result<PathBuf, String> {
    let exe_path = std::env::current_exe()
        .map_err(|e| format!("Uygulama yürütülebilir yolu okunamadı: {e}"))?;
    can_self_update_in_place_for_exe(&exe_path, cfg!(debug_assertions))
}

// ============================================================================
// HARDENED STREAMING DOWNLOAD + DUAL SHA-256 + PE CHECK + STAGING
// ============================================================================

fn build_update_download_client(allow_localhost_http: bool) -> Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("Güncelleme indirmesinde çok fazla yönlendirme algılandı.");
        }
        if !is_allowed_parsed_download_url(attempt.url(), allow_localhost_http) {
            let blocked = attempt.url().to_string();
            return attempt.error(format!(
                "İzin verilmeyen yönlendirme adresi engellendi: {blocked}"
            ));
        }
        attempt.follow()
    });

    let mut builder = reqwest::Client::builder()
        .redirect(policy)
        .no_gzip()
        .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(300))
        .tcp_nodelay(true)
        .user_agent(UPDATER_USER_AGENT);

    if allow_localhost_http {
        builder = builder.no_proxy();
    }

    builder
        .build()
        .context("Güncelleme HTTP istemcisi oluşturulamadı")
}

fn pid_scoped_part_filename(base_filename: &str, pid: u32) -> String {
    format!("{base_filename}.part.{pid}")
}

fn is_stale_updater_part_filename(name: &str, current_pid: u32) -> bool {
    let lower = name.to_ascii_lowercase();
    if !lower.starts_with("aether-gpui.") {
        return false;
    }
    if lower.ends_with(".part") {
        return true;
    }
    if let Some((_, pid_str)) = lower.rsplit_once(".part.") {
        if let Ok(pid) = pid_str.parse::<u32>() {
            return pid != current_pid;
        }
    }
    false
}

/// Downloads `SHA256SUMS.txt` and the Windows x64 release `.zip`, validates BOTH SHA-256 digests,
/// extracts `aether-gpui.exe` via the shared pure-Rust DEFLATE/ZIP64 reader, verifies the Windows
/// x64 GUI PE32+ header, and atomically stages `<exe_dir>\aether-gpui.new.exe`.
pub async fn download_and_stage_update(
    info: &ReleaseInfo,
    target_exe: &Path,
    progress: Arc<UpdateProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<StagedUpdate> {
    download_and_stage_update_inner(info, target_exe, progress, cancel, false).await
}

async fn download_and_stage_update_inner(
    info: &ReleaseInfo,
    target_exe: &Path,
    progress: Arc<UpdateProgress>,
    cancel: Arc<AtomicBool>,
    allow_localhost_http: bool,
) -> Result<StagedUpdate> {
    let check_cancel = || -> Result<()> {
        if cancel.load(AtomicOrdering::Relaxed) {
            bail!("Güncelleme kullanıcı tarafından iptal edildi.");
        }
        Ok(())
    };

    check_cancel()?;

    let zip_asset_name = info
        .zip_asset_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Bu sürümde Windows x64 ZIP paketi bulunamadı."))?;
    let zip_asset_url = info
        .zip_asset_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Bu sürümde indirme bağlantısı bulunamadı."))?;
    let sha256sums_url = info
        .sha256sums_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Bu sürümde SHA256SUMS.txt doğrulama dosyası bulunamadı."))?;

    if !is_allowed_download_url_with_mode(sha256sums_url, allow_localhost_http) {
        bail!("Güvenli olmayan SHA256SUMS.txt adresi reddedildi.");
    }
    if !is_allowed_download_url_with_mode(zip_asset_url, allow_localhost_http) {
        bail!("Güvenli olmayan güncelleme paketi adresi reddedildi.");
    }

    let exe_dir = target_exe
        .parent()
        .ok_or_else(|| anyhow!("Hedef uygulama klasörü bulunamadı."))?;
    if !exe_dir.is_dir() {
        bail!("Hedef uygulama klasörü mevcut değil: {}", exe_dir.display());
    }

    let client = build_update_download_client(allow_localhost_http)?;

    // 1. Fetch & parse SHA256SUMS.txt (strict 64 KiB cap)
    progress.set_phase("Doğrulama imzaları indiriliyor...");
    let mut sums_resp = client
        .get(sha256sums_url)
        .send()
        .await
        .context("SHA256SUMS.txt indirilemedi")?;
    if !sums_resp.status().is_success() {
        bail!(
            "SHA256SUMS.txt sunucusu HTTP {} döndürdü.",
            sums_resp.status().as_u16()
        );
    }
    if let Some(len) = sums_resp.content_length() {
        if len > MAX_SHA256SUMS_BYTES as u64 {
            bail!("SHA256SUMS.txt beklenenden büyük ({len} bayt).");
        }
    }
    let mut sums_bytes = Vec::new();
    while let Some(chunk) = sums_resp
        .chunk()
        .await
        .context("SHA256SUMS.txt okunurken bağlantı kesildi")?
    {
        check_cancel()?;
        if sums_bytes.len().saturating_add(chunk.len()) > MAX_SHA256SUMS_BYTES {
            bail!("SHA256SUMS.txt boyut sınırını (64 KiB) aştı.");
        }
        sums_bytes.extend_from_slice(&chunk);
    }
    let sums_text =
        String::from_utf8(sums_bytes).context("SHA256SUMS.txt geçerli UTF-8 değil")?;
    let sums = parse_sha256sums(&sums_text);

    let expected_zip_hash = lookup_sha256_entry(&sums, zip_asset_name)
        .ok_or_else(|| {
            anyhow!("SHA256SUMS.txt içinde '{zip_asset_name}' özeti bulunamadı.")
        })?
        .to_string();
    let expected_exe_hash = lookup_sha256_entry(&sums, TARGET_EXE_ENTRY_NAME)
        .ok_or_else(|| {
            anyhow!("SHA256SUMS.txt içinde '{TARGET_EXE_ENTRY_NAME}' özeti bulunamadı.")
        })?
        .to_string();

    // 2. Stream release .zip (strict 100 MiB cap), updating progress + hashing chunks on the fly
    check_cancel()?;
    progress.downloaded_bytes.store(0, AtomicOrdering::Relaxed);
    progress
        .total_bytes
        .store(info.zip_asset_size.unwrap_or(0), AtomicOrdering::Relaxed);
    progress.set_phase("İndiriliyor...");

    let mut zip_resp = client
        .get(zip_asset_url)
        .send()
        .await
        .context("Güncelleme paketi indirilemedi")?;
    if !zip_resp.status().is_success() {
        bail!(
            "Güncelleme sunucusu HTTP {} döndürdü.",
            zip_resp.status().as_u16()
        );
    }
    if let Some(cl) = zip_resp.content_length() {
        if cl > MAX_UPDATE_ZIP_BYTES as u64 {
            bail!("Güncelleme paketi 100 MiB sınırını aşıyor ({cl} bayt).");
        }
        if cl > 0 {
            progress.total_bytes.store(cl, AtomicOrdering::Relaxed);
        }
    }

    let initial_cap = progress
        .total()
        .min(MAX_UPDATE_ZIP_BYTES as u64) as usize;
    let mut zip_bytes = Vec::with_capacity(initial_cap);

    while let Some(chunk) = zip_resp
        .chunk()
        .await
        .context("Güncelleme paketi indirilirken akış kesildi")?
    {
        check_cancel()?;
        if zip_bytes.len().saturating_add(chunk.len()) > MAX_UPDATE_ZIP_BYTES {
            bail!("Güncelleme paketi izin verilen 100 MiB sınırını aştı.");
        }
        zip_bytes.extend_from_slice(&chunk);
        progress
            .downloaded_bytes
            .store(zip_bytes.len() as u64, AtomicOrdering::Relaxed);
    }
    if progress.total() == 0 {
        progress
            .total_bytes
            .store(zip_bytes.len() as u64, AtomicOrdering::Relaxed);
    }

    check_cancel()?;

    // 3. Offload ZIP SHA-256, DEFLATE extraction, EXE SHA-256, PE validation, sync_all writes,
    //    and Win32 MoveFileExW staging onto Tokio's blocking pool (zero async worker stalls!).
    let exe_dir_owned = exe_dir.to_path_buf();
    let target_exe_owned = target_exe.to_path_buf();
    let version_owned = info.version.clone();
    let progress_blocking = Arc::clone(&progress);
    let cancel_blocking = Arc::clone(&cancel);

    tokio::task::spawn_blocking(move || -> Result<StagedUpdate> {
        let check_blocking_cancel = || -> Result<()> {
            if cancel_blocking.load(AtomicOrdering::Relaxed) {
                bail!("Güncelleme kullanıcı tarafından iptal edildi.");
            }
            Ok(())
        };

        check_blocking_cancel()?;
        progress_blocking.set_phase("SHA-256 doğrulanıyor...");
        let actual_zip_hash = sha256_hex(&zip_bytes);
        if actual_zip_hash != expected_zip_hash {
            bail!(
                "ZIP paketi SHA-256 doğrulaması başarısız (beklenen {expected_zip_hash}, gerçek {actual_zip_hash})."
            );
        }

        check_blocking_cancel()?;
        progress_blocking.set_phase("Paket açılıyor ve doğrulanıyor...");
        let exe_bytes = crate::core::local_ai::extract_zip_entry_bytes(
            &zip_bytes,
            TARGET_EXE_ENTRY_NAME,
            MAX_EXTRACTED_EXE_BYTES,
        )
        .context("aether-gpui.exe güncelleme paketinden çıkartılamadı")?;
        drop(zip_bytes);

        check_blocking_cancel()?;
        let actual_exe_hash = sha256_hex(&exe_bytes);
        if actual_exe_hash != expected_exe_hash {
            bail!(
                "aether-gpui.exe SHA-256 doğrulaması başarısız (beklenen {expected_exe_hash}, gerçek {actual_exe_hash})."
            );
        }

        verify_windows_gui_pe(&exe_bytes)
            .context("İndirilen ikili Windows GUI PE doğrulamasından geçemedi")?;

        // Write <exe_dir>\aether-gpui.new.exe atomically via PID-scoped `.part.<pid>` + sync_all()
        check_blocking_cancel()?;
        progress_blocking.set_phase("Uygulanıyor...");
        let pid = std::process::id();
        let part_path = exe_dir_owned.join(pid_scoped_part_filename(STAGED_EXE_FILENAME, pid));
        let staged_exe_path = exe_dir_owned.join(STAGED_EXE_FILENAME);

        let write_res = (|| -> Result<()> {
            let mut file = File::create(&part_path).with_context(|| {
                format!("Geçici güncelleme dosyası oluşturulamadı: {}", part_path.display())
            })?;
            file.write_all(&exe_bytes)
                .with_context(|| format!("Güncelleme ikilisi yazılamadı: {}", part_path.display()))?;
            file.sync_all()
                .with_context(|| format!("Güncelleme ikilisi diske eşitlenemedi: {}", part_path.display()))?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }

        check_blocking_cancel().inspect_err(|_| {
            let _ = fs::remove_file(&part_path);
        })?;

        if let Err(err) = atomic_replace_file(&part_path, &staged_exe_path) {
            let _ = fs::remove_file(&part_path);
            return Err(err).context("Hazırlanan güncelleme dosyası yerleştirilemedi");
        }

        // Write <exe_dir>\aether-gpui.new.json sidecar atomically via PID-scoped `.part.<pid>`
        let meta = StagedUpdateMeta {
            version: version_owned.clone(),
            sha256: actual_exe_hash,
            staged_from_version: APP_VERSION.to_string(),
        };
        let meta_path = staged_meta_path_for(&target_exe_owned);
        let meta_part_path =
            exe_dir_owned.join(pid_scoped_part_filename(STAGED_META_FILENAME, pid));
        let meta_bytes =
            serde_json::to_vec_pretty(&meta).context("Güncelleme yan verisi serileştirilemedi")?;

        let meta_write_res = (|| -> Result<()> {
            let mut file = File::create(&meta_part_path).with_context(|| {
                format!(
                    "Geçici güncelleme yan verisi oluşturulamadı: {}",
                    meta_part_path.display()
                )
            })?;
            file.write_all(&meta_bytes).with_context(|| {
                format!(
                    "Güncelleme yan verisi yazılamadı: {}",
                    meta_part_path.display()
                )
            })?;
            file.sync_all().with_context(|| {
                format!(
                    "Güncelleme yan verisi diske eşitlenemedi: {}",
                    meta_part_path.display()
                )
            })?;
            Ok(())
        })();
        if let Err(err) = meta_write_res {
            let _ = fs::remove_file(&meta_part_path);
            let _ = fs::remove_file(&staged_exe_path);
            return Err(err);
        }

        if let Err(err) = atomic_replace_file(&meta_part_path, &meta_path) {
            let _ = fs::remove_file(&meta_part_path);
            let _ = fs::remove_file(&staged_exe_path);
            return Err(err).context("Güncelleme yan verisi yerleştirilemedi");
        }

        Ok(StagedUpdate {
            version: version_owned,
            staged_exe_path,
            target_exe_path: target_exe_owned,
        })
    })
    .await
    .context("Güncelleme doğrulama ve yerleştirme görevi başarısız")?
}

/// Inspects `target_exe`'s directory for a valid, restart-persistent pre-staged update
/// (`aether-gpui.new.exe` + `aether-gpui.new.json`).
///
/// Verifies:
/// 1. Both `aether-gpui.new.exe` and `aether-gpui.new.json` exist on disk.
/// 2. Sidecar JSON parses cleanly and reports a SemVer strictly newer than `current_version`.
/// 3. Streaming SHA-256 of `aether-gpui.new.exe` matches `meta.sha256` exactly.
/// 4. `aether-gpui.new.exe` passes Windows x64 GUI PE32+ verification.
pub fn detect_valid_staged_update_in_dir(
    target_exe: &Path,
    current_version: &str,
) -> Option<StagedUpdate> {
    let exe_dir = target_exe.parent()?;
    if exe_dir.as_os_str().is_empty() || !exe_dir.is_dir() {
        return None;
    }

    let staged_exe_path = exe_dir.join(STAGED_EXE_FILENAME);
    let meta_path = staged_meta_path_for(target_exe);
    if !staged_exe_path.is_file() || !meta_path.is_file() {
        return None;
    }

    let meta_len = fs::metadata(&meta_path).ok()?.len();
    if meta_len == 0 || meta_len > MAX_STAGED_META_BYTES as u64 {
        return None;
    }
    let meta_raw = fs::read_to_string(&meta_path).ok()?;
    let meta: StagedUpdateMeta = serde_json::from_str(&meta_raw).ok()?;

    let expected_sha = meta.sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    if !is_newer_version(current_version, &meta.version) {
        return None;
    }
    let normalized_version = parse_semver(&meta.version)?.to_string();

    let mut file = File::open(&staged_exe_path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len == 0 || file_len > MAX_EXTRACTED_EXE_BYTES as u64 {
        return None;
    }

    let mut hasher = Sha256::new();
    let mut chunk_buf = [0u8; 64 * 1024];
    let mut header_buf = Vec::with_capacity((file_len as usize).min(64 * 1024));
    loop {
        let n = file.read(&mut chunk_buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk_buf[..n]);
        if header_buf.len() < 64 * 1024 {
            let take = (64 * 1024 - header_buf.len()).min(n);
            header_buf.extend_from_slice(&chunk_buf[..take]);
        }
    }

    if hasher.finalize_hex() != expected_sha {
        return None;
    }
    verify_windows_gui_pe(&header_buf).ok()?;

    Some(StagedUpdate {
        version: normalized_version,
        staged_exe_path,
        target_exe_path: target_exe.to_path_buf(),
    })
}

/// Detects and cryptographically verifies a restart-persistent pre-staged update waiting next
/// to `current_exe()` for `APP_VERSION`.
pub fn detect_valid_staged_update() -> Option<StagedUpdate> {
    let exe = std::env::current_exe().ok()?;
    detect_valid_staged_update_in_dir(&exe, APP_VERSION)
}

// ============================================================================
// ZERO-CMD WIN32 ATOMIC BINARY SWAP + RELAUNCH + POST-UPDATE CLEANUP
// ============================================================================

#[cfg(target_os = "windows")]
mod win32_fs {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::{anyhow, Result};

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(
            lpExistingFileName: *const u16,
            lpNewFileName: *const u16,
            dwFlags: u32,
        ) -> i32;
    }

    fn to_wide_null(path: &Path) -> Vec<u16> {
        OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn move_file_replace(from: &Path, to: &Path) -> Result<()> {
        let from_w = to_wide_null(from);
        let to_w = to_wide_null(to);
        // SAFETY: Both buffers are valid NUL-terminated UTF-16 slices live for the entire FFI call.
        let ok = unsafe {
            MoveFileExW(
                from_w.as_ptr(),
                to_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return Err(anyhow!(
                "MoveFileExW({} -> {}) başarısız: {err}",
                from.display(),
                to.display()
            ));
        }
        Ok(())
    }
}

fn atomic_replace_file(from: &Path, to: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        win32_fs::move_file_replace(from, to)
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
            .with_context(|| format!("Dosya taşınamadı: {} -> {}", from.display(), to.display()))
    }
}

/// Performs the zero-CMD atomic binary swap:
/// 1. `target_exe` -> `<exe_dir>\aether-gpui.old.exe`
/// 2. `staged_exe` -> `target_exe` (rolling back `old -> target` immediately on any error)
/// Returns the backup `aether-gpui.old.exe` path on success.
fn swap_staged_binary_atomic(staged: &StagedUpdate) -> Result<PathBuf> {
    if !staged.staged_exe_path.is_file() {
        bail!(
            "Hazırlanan güncelleme dosyası bulunamadı: {}",
            staged.staged_exe_path.display()
        );
    }
    if !staged.target_exe_path.is_file() {
        bail!(
            "Hedef uygulama dosyası bulunamadı: {}",
            staged.target_exe_path.display()
        );
    }
    let exe_dir = staged
        .target_exe_path
        .parent()
        .ok_or_else(|| anyhow!("Hedef uygulama klasörü belirlenemedi."))?;
    let old_exe_path = exe_dir.join(BACKUP_EXE_FILENAME);

    let _ = fs::remove_file(&old_exe_path);

    atomic_replace_file(&staged.target_exe_path, &old_exe_path)
        .context("Mevcut uygulama yedeklenemedi (aether-gpui.old.exe)")?;

    if let Err(err) = atomic_replace_file(&staged.staged_exe_path, &staged.target_exe_path) {
        let _ = atomic_replace_file(&old_exe_path, &staged.target_exe_path);
        return Err(err).context("Yeni sürüm yerleştirilemedi; önceki sürüm geri yüklendi");
    }

    Ok(old_exe_path)
}

/// Atomically swaps the staged binary into place using pure Win32 `MoveFileExW` (zero shell helper),
/// rolls back immediately on any error, and launches the updated executable with
/// `--updated-from=<APP_VERSION>` and detached null stdio.
pub fn apply_staged_update_and_spawn(staged: &StagedUpdate) -> Result<()> {
    let old_exe_path = swap_staged_binary_atomic(staged)?;

    let spawn_res = Command::new(&staged.target_exe_path)
        .arg(format!("--updated-from={APP_VERSION}"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    if let Err(err) = spawn_res {
        // Best-effort rollback so the original executable remains intact if relaunch fails
        let _ = atomic_replace_file(&staged.target_exe_path, &staged.staged_exe_path);
        let _ = atomic_replace_file(&old_exe_path, &staged.target_exe_path);
        return Err(anyhow!("Yeni sürüm başlatılamadı (geri alındı): {err}"));
    }

    // Best-effort cleanup of the staged update sidecar right after successful swap & spawn
    let _ = fs::remove_file(staged_meta_path_for(&staged.target_exe_path));

    Ok(())
}

fn has_updated_from_arg<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let s = arg.as_ref().trim();
        if let Some(val) = s.strip_prefix("--updated-from=") {
            if !val.trim().is_empty() {
                return true;
            }
        } else if s == "--updated-from" {
            if let Some(next) = iter.next() {
                if !next.as_ref().trim().is_empty() {
                    return true;
                }
            }
        }
    }
    false
}

fn has_updated_from_cli_arg() -> bool {
    has_updated_from_arg(std::env::args().skip(1))
}

/// Cleans up leftover update artifacts in `target_exe`'s directory:
/// - ALWAYS removes `aether-gpui.old.exe` and stray updater `*.part` temp files.
/// - Removes `aether-gpui.new.exe` and `aether-gpui.new.json` ONLY when `force_clean_staged`
///   is `true` (e.g. `--updated-from` was passed) OR when `detect_valid_staged_update_in_dir`
///   returns `None` (stale, same/older version, or corrupt).
/// - PRESERVES a valid, newer pre-staged update so startup offers instant `<1 sn` apply!
pub fn cleanup_old_update_artifacts_in_dir(
    target_exe: &Path,
    current_version: &str,
    force_clean_staged: bool,
    attempts: usize,
    delay: Duration,
) {
    let Some(dir) = target_exe.parent() else {
        return;
    };
    if dir.as_os_str().is_empty() || !dir.is_dir() {
        return;
    }

    let current_pid = std::process::id();
    let mut targets = vec![
        dir.join(BACKUP_EXE_FILENAME),
        dir.join(STAGED_EXE_PART_FILENAME),
        dir.join(STAGED_META_PART_FILENAME),
    ];

    // Also include legacy `aether-gpui.*.part` and stale PID-scoped `aether-gpui.*.part.<pid>`
    // files from earlier processes, NEVER touching the active process's own `.part.<current_pid>`!
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if is_stale_updater_part_filename(name, current_pid) && !targets.contains(&path) {
                    targets.push(path);
                }
            }
        }
    }

    let preserve_valid_staged = !force_clean_staged
        && detect_valid_staged_update_in_dir(target_exe, current_version).is_some();
    if !preserve_valid_staged {
        targets.push(dir.join(STAGED_EXE_FILENAME));
        targets.push(staged_meta_path_for(target_exe));
    }

    for attempt in 0..attempts.max(1) {
        let mut any_remaining = false;
        for path in &targets {
            if path.exists() && fs::remove_file(path).is_err() {
                any_remaining = true;
            }
        }
        if !any_remaining {
            return;
        }
        if attempt + 1 < attempts {
            std::thread::sleep(delay);
        }
    }
}

/// Spawns a lightweight background thread at startup to silently delete leftover
/// `aether-gpui.old.exe`, stray `.part` files, and stale/corrupt staged files next to
/// `current_exe()`, retrying 10x250ms in case the previous process is still releasing its handle.
///
/// Preserves a valid pre-staged update (`aether-gpui.new.exe` + `aether-gpui.new.json`) whose
/// version is strictly newer than `APP_VERSION`, unless `--updated-from` was passed.
pub fn cleanup_old_update_artifacts_async() {
    let force_clean_staged = has_updated_from_cli_arg();
    let _ = std::thread::Builder::new()
        .name("aether-update-cleanup".to_string())
        .spawn(move || {
            if let Ok(exe) = std::env::current_exe() {
                cleanup_old_update_artifacts_in_dir(
                    &exe,
                    APP_VERSION,
                    force_clean_staged,
                    10,
                    Duration::from_millis(250),
                );
            }
        });
}

// ============================================================================
// OFFLINE UNIT TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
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

        (
            format!("http://{addr}/repos/TReaperTR/aether-player/releases/latest"),
            captured,
            handle,
        )
    }

    /// Synthesizes a minimal valid Windows x64 PE32+ executable with the requested subsystem.
    fn build_minimal_pe(machine: u16, opt_magic: u16, subsystem: u16) -> Vec<u8> {
        let mut buf = vec![0u8; 512];
        buf[0..2].copy_from_slice(b"MZ");
        let e_lfanew: u32 = 0x80;
        buf[0x3C..0x40].copy_from_slice(&e_lfanew.to_le_bytes());

        let pe = e_lfanew as usize;
        buf[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let coff = pe + 4;
        buf[coff..coff + 2].copy_from_slice(&machine.to_le_bytes());
        let size_of_opt: u16 = 240;
        buf[coff + 16..coff + 18].copy_from_slice(&size_of_opt.to_le_bytes());

        let opt = coff + 20;
        buf[opt..opt + 2].copy_from_slice(&opt_magic.to_le_bytes());
        buf[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        buf
    }

    #[test]
    fn constants_match_v0_7_0_repository_contract() {
        assert_eq!(APP_VERSION, env!("CARGO_PKG_VERSION"));
        assert_eq!(APP_VERSION, "0.7.0");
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
        assert_eq!(UPDATER_USER_AGENT, "AetherPlayer/0.7.0");
    }

    #[test]
    fn sha256_matches_nist_fips_180_4_test_vectors_and_streaming_chunks() {
        // NIST empty string
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // NIST "abc"
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // NIST 448-bit / multi-block message
        let msg = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        let expected_multi =
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1";
        assert_eq!(sha256_hex(msg), expected_multi);

        // Streaming 1-byte and 7-byte chunks produce identical digest
        let mut h1 = Sha256::new();
        for b in msg {
            h1.update(&[*b]);
        }
        assert_eq!(h1.finalize_hex(), expected_multi);

        let mut h7 = Sha256::new();
        for chunk in msg.chunks(7) {
            h7.update(chunk);
        }
        assert_eq!(h7.finalize_hex(), expected_multi);

        // NIST 1,000,000 'a' bytes
        let mut h_million = Sha256::new();
        let block = [b'a'; 1000];
        for _ in 0..1000 {
            h_million.update(&block);
        }
        assert_eq!(
            h_million.finalize_hex(),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn parse_sha256sums_handles_gnu_formats_comments_and_rejects_malformed() {
        let zip_hash = "A".repeat(64);
        let exe_hash = "b".repeat(64);
        let raw = format!(
            "# release checksums\r\n\
             {zip_hash}  AetherPlayer-v0.5.0-windows-x64.zip\r\n\
             {exe_hash} *./aether-gpui.exe\n\
             deadbeef  too-short.zip\n\
             {}  bad-hex.zip\n\
             \n",
            "z".repeat(64)
        );

        let parsed = parse_sha256sums(&raw);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed.get("AetherPlayer-v0.5.0-windows-x64.zip").map(String::as_str),
            Some("a".repeat(64).as_str())
        );
        assert_eq!(
            parsed.get("aether-gpui.exe").map(String::as_str),
            Some(exe_hash.as_str())
        );
    }

    #[test]
    fn verify_windows_gui_pe_accepts_x64_gui_and_rejects_console_x86_and_corrupt() {
        let valid_gui = build_minimal_pe(0x8664, 0x020B, 2);
        assert!(verify_windows_gui_pe(&valid_gui).is_ok());

        // Console subsystem (3) rejected
        let console_pe = build_minimal_pe(0x8664, 0x020B, 3);
        assert!(verify_windows_gui_pe(&console_pe).is_err());

        // 32-bit x86 machine (0x014C) rejected
        let x86_pe = build_minimal_pe(0x014C, 0x010B, 2);
        assert!(verify_windows_gui_pe(&x86_pe).is_err());

        // PE32 (0x010B) optional header magic rejected
        let pe32 = build_minimal_pe(0x8664, 0x010B, 2);
        assert!(verify_windows_gui_pe(&pe32).is_err());

        // Non-MZ / truncated rejected
        assert!(verify_windows_gui_pe(b"NOT_A_PE_BINARY").is_err());
        assert!(verify_windows_gui_pe(&valid_gui[..32]).is_err());
    }

    #[test]
    fn release_info_parses_assets_body_and_enforces_https_host_allowlist() {
        let body = serde_json::json!({
            "tag_name": "v0.6.0",
            "name": "AetherPlayer v0.6.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0",
            "published_at": "2026-12-30T18:00:00Z",
            "body": "## Yenilikler\n- 1-click güncelleme\n- Yeni eklenti merkezi",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "AetherPlayer-v0.6.0-windows-x64.zip",
                    "browser_download_url": "https://github.com/TReaperTR/aether-player/releases/download/v0.6.0/AetherPlayer-v0.6.0-windows-x64.zip",
                    "size": 12345678
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/TReaperTR/aether-player/releases/download/v0.6.0/SHA256SUMS.txt",
                    "size": 184
                }
            ]
        })
        .to_string();

        let outcome = parse_github_release_outcome(&body, "0.5.0");
        let UpdateCheckOutcome::UpdateAvailable(info) = outcome else {
            panic!("expected UpdateAvailable");
        };
        assert_eq!(info.version, "0.6.0");
        assert!(info.has_auto_update_assets());
        assert_eq!(
            info.body.as_deref(),
            Some("## Yenilikler\n- 1-click güncelleme\n- Yeni eklenti merkezi")
        );
        assert_eq!(
            info.zip_asset_name.as_deref(),
            Some("AetherPlayer-v0.6.0-windows-x64.zip")
        );
        assert_eq!(info.zip_asset_size, Some(12345678));
        assert!(info.sha256sums_url.as_deref().unwrap().ends_with("SHA256SUMS.txt"));

        // Untrusted asset download host is ignored cleanly
        let spoofed_assets = serde_json::json!({
            "tag_name": "v0.6.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {
                    "name": "AetherPlayer-v0.6.0-windows-x64.zip",
                    "browser_download_url": "https://evil.example.com/AetherPlayer-v0.6.0-windows-x64.zip",
                    "size": 999
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/other-user/other-repo/releases/download/v0.6.0/SHA256SUMS.txt",
                    "size": 184
                }
            ]
        })
        .to_string();
        let UpdateCheckOutcome::UpdateAvailable(info_spoof) =
            parse_github_release_outcome(&spoofed_assets, "0.5.0")
        else {
            panic!("expected UpdateAvailable");
        };
        assert!(!info_spoof.has_auto_update_assets());
        assert!(info_spoof.zip_asset_url.is_none());
        assert!(info_spoof.sha256sums_url.is_none());

        // Host allowlist check
        assert!(is_allowed_download_url(
            "https://github.com/TReaperTR/aether-player/releases/download/v0.5.0/a.zip"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/foo"
        ));
        assert!(is_allowed_download_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset/foo"
        ));
        assert!(!is_allowed_download_url("http://github.com/TReaperTR/aether-player/a.zip"));
        assert!(!is_allowed_download_url("https://evil.com/a.zip"));
        assert!(!is_allowed_download_url(
            "https://github.com.evil.com/TReaperTR/aether-player/a.zip"
        ));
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
            "tag_name": "v0.6.0",
            "name": "AetherPlayer v0.6.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0",
            "published_at": "2026-12-30T18:00:00Z",
            "draft": false,
            "prerelease": false
        })
        .to_string();

        let (url, captured, srv) = spawn_mock_release_server("200 OK", body);
        let client = reqwest::Client::new();
        let outcome = crate::tokio_runtime()
            .block_on(check_latest_github_release_at(&client, &url, "0.5.0"));
        let _ = srv.join();

        assert_eq!(
            outcome,
            UpdateCheckOutcome::UpdateAvailable(ReleaseInfo {
                version: "0.6.0".to_string(),
                tag_name: "v0.6.0".to_string(),
                html_url: "https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0"
                    .to_string(),
                name: Some("AetherPlayer v0.6.0".to_string()),
                published_at: Some("2026-12-30T18:00:00Z".to_string()),
                body: None,
                zip_asset_name: None,
                zip_asset_url: None,
                zip_asset_size: None,
                sha256sums_url: None,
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
            "tag_name": "v0.5.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.5.0",
            "draft": false,
            "prerelease": false
        })
        .to_string();

        let (url, _, srv) = spawn_mock_release_server("200 OK", body);
        let client = reqwest::Client::new();
        let outcome = crate::tokio_runtime()
            .block_on(check_latest_github_release_at(&client, &url, "0.5.0"));
        let _ = srv.join();

        assert_eq!(
            outcome,
            UpdateCheckOutcome::UpToDate {
                current: "0.5.0".to_string(),
                latest: "0.5.0".to_string(),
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
            rt.block_on(check_latest_github_release_at(&client, &url_404, "0.5.0")),
            UpdateCheckOutcome::Unavailable
        );
        let _ = srv_404.join();

        // HTTP 429 rate limit
        let (url_429, _, srv_429) = spawn_mock_release_server(
            "429 Too Many Requests",
            r#"{"message":"API rate limit exceeded"}"#.to_string(),
        );
        assert_eq!(
            rt.block_on(check_latest_github_release_at(&client, &url_429, "0.5.0")),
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
            rt.block_on(check_latest_github_release_at(&client, &url_draft, "0.5.0")),
            UpdateCheckOutcome::Unavailable
        );
        let _ = srv_draft.join();

        // Prerelease skipped
        let pre_body = serde_json::json!({
            "tag_name": "v0.6.0-rc.1",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0-rc.1",
            "draft": false,
            "prerelease": true
        })
        .to_string();
        assert_eq!(
            parse_github_release_outcome(&pre_body, "0.5.0"),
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
            parse_github_release_outcome(&spoofed_body, "0.5.0"),
            UpdateCheckOutcome::Unavailable
        );

        // Unreachable loopback port -> Unavailable (no panic/error)
        assert_eq!(
            rt.block_on(check_latest_github_release_at(
                &client,
                "http://127.0.0.1:1/releases/latest",
                "0.5.0"
            )),
            UpdateCheckOutcome::Unavailable
        );
    }

    #[test]
    fn mock_http_end_to_end_download_stage_tamper_rejection_swap_and_cleanup() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener as AsyncTcpListener;

        crate::tokio_runtime().block_on(async {
            let valid_exe = build_minimal_pe(0x8664, 0x020B, 2);
            let console_exe = build_minimal_pe(0x8664, 0x020B, 3);
            let exe_deflated = crate::core::local_ai::deflate_fixed_huffman_for_crate(&valid_exe);
            let console_deflated =
                crate::core::local_ai::deflate_fixed_huffman_for_crate(&console_exe);

            let valid_zip = Arc::new(crate::core::local_ai::build_test_zip_for_crate(&[
                ("README.md", 0, b"v0.6.0", b"v0.6.0"),
                ("aether-gpui.exe", 8, &valid_exe, &exe_deflated),
            ]));
            let console_zip = Arc::new(crate::core::local_ai::build_test_zip_for_crate(&[(
                "aether-gpui.exe",
                8,
                &console_exe,
                &console_deflated,
            )]));

            let zip_name = "AetherPlayer-v0.6.0-windows-x64.zip";
            let valid_zip_hash = sha256_hex(&valid_zip);
            let valid_exe_hash = sha256_hex(&valid_exe);
            let console_zip_hash = sha256_hex(&console_zip);
            let console_exe_hash = sha256_hex(&console_exe);

            let valid_sums = Arc::new(format!(
                "{valid_zip_hash}  {zip_name}\n{valid_exe_hash}  aether-gpui.exe\n"
            ));
            let tampered_zip_sums = Arc::new(format!(
                "{}  {zip_name}\n{valid_exe_hash}  aether-gpui.exe\n",
                "0".repeat(64)
            ));
            let tampered_exe_sums = Arc::new(format!(
                "{valid_zip_hash}  {zip_name}\n{}  aether-gpui.exe\n",
                "f".repeat(64)
            ));
            let console_sums = Arc::new(format!(
                "{console_zip_hash}  {zip_name}\n{console_exe_hash}  aether-gpui.exe\n"
            ));

            let listener = AsyncTcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let vz = Arc::clone(&valid_zip);
            let cz = Arc::clone(&console_zip);
            let vs = Arc::clone(&valid_sums);
            let tzs = Arc::clone(&tampered_zip_sums);
            let tes = Arc::clone(&tampered_exe_sums);
            let cs = Arc::clone(&console_sums);

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let vz = Arc::clone(&vz);
                    let cz = Arc::clone(&cz);
                    let vs = Arc::clone(&vs);
                    let tzs = Arc::clone(&tzs);
                    let tes = Arc::clone(&tes);
                    let cs = Arc::clone(&cs);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 2048];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");

                        if path == "/redirect-evil" {
                            let resp = "HTTP/1.1 302 Found\r\nLocation: https://evil.example.com/bad.zip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = sock.write_all(resp.as_bytes()).await;
                            let _ = sock.shutdown().await;
                            return;
                        }

                        let body: &[u8] = match path {
                            "/sums-valid.txt" => vs.as_bytes(),
                            "/sums-bad-zip.txt" => tzs.as_bytes(),
                            "/sums-bad-exe.txt" => tes.as_bytes(),
                            "/sums-console.txt" => cs.as_bytes(),
                            "/valid.zip" => &vz,
                            "/console.zip" => &cz,
                            _ => {
                                let _ = sock
                                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                    .await;
                                let _ = sock.shutdown().await;
                                return;
                            }
                        };
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                        let _ = sock.shutdown().await;
                    });
                }
            });

            let dir = std::env::temp_dir().join(format!(
                "aether-updater-e2e-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).unwrap();
            let target_exe = dir.join("aether-gpui.exe");
            let old_exe_bytes = b"OLD-V0.5.0-BINARY".to_vec();
            fs::write(&target_exe, &old_exe_bytes).unwrap();

            let mk_info = |sums_path: &str, zip_path: &str, size: u64| ReleaseInfo {
                version: "0.6.0".to_string(),
                tag_name: "v0.6.0".to_string(),
                html_url: "https://github.com/TReaperTR/aether-player/releases/tag/v0.6.0"
                    .to_string(),
                name: Some("AetherPlayer v0.6.0".to_string()),
                published_at: None,
                body: Some("Changelog".to_string()),
                zip_asset_name: Some(zip_name.to_string()),
                zip_asset_url: Some(format!("http://{addr}{zip_path}")),
                zip_asset_size: Some(size),
                sha256sums_url: Some(format!("http://{addr}{sums_path}")),
            };

            // 1. Valid end-to-end download + dual SHA-256 + PE check + staging
            let progress = Arc::new(UpdateProgress::new(0));
            let cancel = Arc::new(AtomicBool::new(false));
            let staged = download_and_stage_update_inner(
                &mk_info("/sums-valid.txt", "/valid.zip", valid_zip.len() as u64),
                &target_exe,
                Arc::clone(&progress),
                cancel,
                true,
            )
            .await
            .expect("valid update stages cleanly");

            assert_eq!(staged.version, "0.6.0");
            assert_eq!(staged.staged_exe_path, dir.join(STAGED_EXE_FILENAME));
            assert_eq!(fs::read(&staged.staged_exe_path).unwrap(), valid_exe);
            assert_eq!(progress.downloaded(), valid_zip.len() as u64);
            assert_eq!(progress.percent(), 100);

            // Sidecar aether-gpui.new.json was written atomically and validates via detect_valid_staged_update_in_dir
            let meta_path = staged_meta_path_for(&target_exe);
            assert!(meta_path.is_file(), "staged sidecar JSON must exist");
            let meta: StagedUpdateMeta =
                serde_json::from_str(&fs::read_to_string(&meta_path).unwrap())
                    .expect("parse staged sidecar JSON");
            assert_eq!(meta.version, "0.6.0");
            assert_eq!(meta.sha256, valid_exe_hash);
            assert_eq!(meta.staged_from_version, APP_VERSION);
            assert_eq!(
                detect_valid_staged_update_in_dir(&target_exe, "0.5.0"),
                Some(staged.clone())
            );

            // 2. Atomic Win32 MoveFileExW swap replaces target_exe and writes backup .old.exe
            let backup_path = swap_staged_binary_atomic(&staged).expect("atomic swap succeeds");
            assert_eq!(backup_path, dir.join(BACKUP_EXE_FILENAME));
            assert_eq!(fs::read(&target_exe).unwrap(), valid_exe);
            assert_eq!(fs::read(&backup_path).unwrap(), old_exe_bytes);
            assert!(!staged.staged_exe_path.exists());

            // 3. Startup cleanup removes .old.exe / stray invalid .new.exe & sidecar cleanly
            fs::write(dir.join(STAGED_EXE_FILENAME), b"stray").unwrap();
            cleanup_old_update_artifacts_in_dir(
                &target_exe,
                "0.6.0",
                false,
                3,
                Duration::from_millis(10),
            );
            assert!(!dir.join(BACKUP_EXE_FILENAME).exists());
            assert!(!dir.join(STAGED_EXE_FILENAME).exists());
            assert!(!meta_path.exists());

            // 4. Tampered ZIP SHA-256 rejected
            let bad_zip_res = download_and_stage_update_inner(
                &mk_info("/sums-bad-zip.txt", "/valid.zip", valid_zip.len() as u64),
                &target_exe,
                Arc::new(UpdateProgress::new(0)),
                Arc::new(AtomicBool::new(false)),
                true,
            )
            .await;
            assert!(bad_zip_res.is_err(), "tampered ZIP hash must fail");

            // 5. Tampered EXE SHA-256 rejected
            let bad_exe_res = download_and_stage_update_inner(
                &mk_info("/sums-bad-exe.txt", "/valid.zip", valid_zip.len() as u64),
                &target_exe,
                Arc::new(UpdateProgress::new(0)),
                Arc::new(AtomicBool::new(false)),
                true,
            )
            .await;
            assert!(bad_exe_res.is_err(), "tampered EXE hash must fail");

            // 6. Console-subsystem PE binary rejected even with matching SHA-256!
            let console_res = download_and_stage_update_inner(
                &mk_info("/sums-console.txt", "/console.zip", console_zip.len() as u64),
                &target_exe,
                Arc::new(UpdateProgress::new(0)),
                Arc::new(AtomicBool::new(false)),
                true,
            )
            .await;
            assert!(console_res.is_err(), "console PE binary must be rejected");

            // 7. Disallowed redirect to evil.example.com blocked by redirect policy!
            let evil_redir_res = download_and_stage_update_inner(
                &mk_info("/sums-valid.txt", "/redirect-evil", 100),
                &target_exe,
                Arc::new(UpdateProgress::new(0)),
                Arc::new(AtomicBool::new(false)),
                true,
            )
            .await;
            assert!(evil_redir_res.is_err(), "redirect off allowlist must be blocked");

            // 8. Pre-cancelled download aborts cleanly
            let cancel_res = download_and_stage_update_inner(
                &mk_info("/sums-valid.txt", "/valid.zip", valid_zip.len() as u64),
                &target_exe,
                Arc::new(UpdateProgress::new(0)),
                Arc::new(AtomicBool::new(true)),
                true,
            )
            .await;
            assert!(cancel_res.is_err(), "cancelled update must abort");

            // 9. Dev-run / writable pre-flight guard checks
            assert!(can_self_update_in_place_for_exe(
                Path::new("C:\\repo\\target\\release\\aether-gpui.exe"),
                false
            )
            .is_err());
            assert!(can_self_update_in_place_for_exe(&target_exe, true).is_err());
            assert_eq!(
                can_self_update_in_place_for_exe(&target_exe, false).unwrap(),
                target_exe
            );

            srv.abort();
            let _ = fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn parse_sha256sums_handles_utf8_bom_on_line_one_and_subsequent_lines() {
        let zip_hash = "1".repeat(64);
        let exe_hash = "2".repeat(64);
        let bom_crlf = format!(
            "\u{FEFF}{zip_hash}  AetherPlayer-v0.6.0-windows-x64.zip\r\n\
             \u{FEFF}{exe_hash}  aether-gpui.exe\r\n"
        );
        let parsed = parse_sha256sums(&bom_crlf);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed
                .get("AetherPlayer-v0.6.0-windows-x64.zip")
                .map(String::as_str),
            Some(zip_hash.as_str())
        );
        assert_eq!(
            parsed.get("aether-gpui.exe").map(String::as_str),
            Some(exe_hash.as_str())
        );
    }

    #[test]
    fn detect_valid_staged_update_validates_version_sha256_and_gui_pe() {
        let dir = std::env::temp_dir().join(format!(
            "aether-updater-detect-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let target_exe = dir.join("aether-gpui.exe");
        let staged_exe = dir.join(STAGED_EXE_FILENAME);
        let meta_path = staged_meta_path_for(&target_exe);
        assert_eq!(meta_path, dir.join(STAGED_META_FILENAME));
        fs::write(&target_exe, b"CURRENT").unwrap();

        let valid_pe = build_minimal_pe(0x8664, 0x020B, 2);
        let valid_sha = sha256_hex(&valid_pe);
        fs::write(&staged_exe, &valid_pe).unwrap();

        let write_meta = |version: &str, sha: &str| {
            let meta = StagedUpdateMeta {
                version: version.to_string(),
                sha256: sha.to_string(),
                staged_from_version: "0.6.0".to_string(),
            };
            fs::write(&meta_path, serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
        };

        // 1. Valid newer GUI PE + matching SHA-256 -> Some(StagedUpdate)
        write_meta("0.7.0", &valid_sha);
        let detected = detect_valid_staged_update_in_dir(&target_exe, "0.6.0")
            .expect("valid staged update must be detected");
        assert_eq!(detected.version, "0.7.0");
        assert_eq!(detected.staged_exe_path, staged_exe);
        assert_eq!(detected.target_exe_path, target_exe);

        // 2. Same or older version rejected
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.7.0").is_none());
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.8.0").is_none());
        write_meta("0.5.9", &valid_sha);
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.6.0").is_none());

        // 3. Tampered exe rejected even with newer version in sidecar
        write_meta("0.7.0", &valid_sha);
        let mut tampered_pe = valid_pe.clone();
        tampered_pe[500] ^= 0xFF;
        fs::write(&staged_exe, &tampered_pe).unwrap();
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.6.0").is_none());

        // 4. Console-subsystem PE rejected even when SHA-256 matches sidecar
        let console_pe = build_minimal_pe(0x8664, 0x020B, 3);
        let console_sha = sha256_hex(&console_pe);
        fs::write(&staged_exe, &console_pe).unwrap();
        write_meta("0.7.0", &console_sha);
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.6.0").is_none());

        // 5. Missing or malformed sidecar rejected
        fs::write(&staged_exe, &valid_pe).unwrap();
        fs::write(&meta_path, b"{not valid json").unwrap();
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.6.0").is_none());
        let _ = fs::remove_file(&meta_path);
        assert!(detect_valid_staged_update_in_dir(&target_exe, "0.6.0").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleanup_old_update_artifacts_preserves_valid_staged_and_cleans_old_part_stale_or_forced() {
        let dir = std::env::temp_dir().join(format!(
            "aether-updater-cleanup-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&dir).unwrap();
        let target_exe = dir.join("aether-gpui.exe");
        let old_exe = dir.join(BACKUP_EXE_FILENAME);
        let staged_exe = dir.join(STAGED_EXE_FILENAME);
        let meta_path = staged_meta_path_for(&target_exe);
        let exe_part = dir.join(STAGED_EXE_PART_FILENAME);
        let meta_part = dir.join(STAGED_META_PART_FILENAME);
        let extra_part = dir.join("aether-gpui.tmp.part");
        let unrelated_part = dir.join("user-download.mkv.part");

        fs::write(&target_exe, b"RUNNING-V0.6.0").unwrap();
        let valid_pe = build_minimal_pe(0x8664, 0x020B, 2);
        let valid_sha = sha256_hex(&valid_pe);
        let meta = StagedUpdateMeta {
            version: "0.7.0".to_string(),
            sha256: valid_sha,
            staged_from_version: "0.6.0".to_string(),
        };

        // Case A: Valid newer pre-staged update present + normal startup (force_clean_staged = false)
        // -> MUST preserve aether-gpui.new.exe + aether-gpui.new.json while deleting .old.exe & updater .part files!
        fs::write(&old_exe, b"OLD").unwrap();
        fs::write(&staged_exe, &valid_pe).unwrap();
        fs::write(&meta_path, serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
        fs::write(&exe_part, b"PART").unwrap();
        fs::write(&meta_part, b"PART").unwrap();
        fs::write(&extra_part, b"PART").unwrap();
        fs::write(&unrelated_part, b"KEEP-ME").unwrap();

        cleanup_old_update_artifacts_in_dir(
            &target_exe,
            "0.6.0",
            false,
            2,
            Duration::from_millis(5),
        );
        assert!(!old_exe.exists(), ".old.exe must always be deleted");
        assert!(!exe_part.exists(), ".new.exe.part must always be deleted");
        assert!(!meta_part.exists(), ".new.json.part must always be deleted");
        assert!(!extra_part.exists(), "stray aether-gpui.*.part must be deleted");
        assert!(
            unrelated_part.exists(),
            "unrelated user .part file must never be deleted"
        );
        assert!(
            staged_exe.exists() && meta_path.exists(),
            "valid newer pre-staged update must be preserved across restarts"
        );

        // Case B: Stale version (current_version == 0.7.0) -> MUST delete both .new.exe and .new.json
        cleanup_old_update_artifacts_in_dir(
            &target_exe,
            "0.7.0",
            false,
            2,
            Duration::from_millis(5),
        );
        assert!(!staged_exe.exists(), "stale staged exe must be deleted");
        assert!(!meta_path.exists(), "stale staged sidecar must be deleted");

        // Case C: Corrupt/tampered staged update -> MUST delete both .new.exe and .new.json
        fs::write(&staged_exe, b"CORRUPT-BYTES").unwrap();
        fs::write(&meta_path, serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
        cleanup_old_update_artifacts_in_dir(
            &target_exe,
            "0.6.0",
            false,
            2,
            Duration::from_millis(5),
        );
        assert!(!staged_exe.exists(), "corrupt staged exe must be deleted");
        assert!(!meta_path.exists(), "corrupt staged sidecar must be deleted");

        // Case D: Post-update relaunch (--updated-from passed -> force_clean_staged = true)
        // -> MUST delete staged files even if valid
        fs::write(&staged_exe, &valid_pe).unwrap();
        fs::write(&meta_path, serde_json::to_vec_pretty(&meta).unwrap()).unwrap();
        cleanup_old_update_artifacts_in_dir(
            &target_exe,
            "0.6.0",
            true,
            2,
            Duration::from_millis(5),
        );
        assert!(!staged_exe.exists(), "forced cleanup must remove staged exe");
        assert!(!meta_path.exists(), "forced cleanup must remove staged sidecar");

        // Case E: PID-scoped `.part.<pid>` cleanup deletes stale PIDs while preserving active PID
        let my_pid = std::process::id();
        let stale_pid = my_pid.wrapping_add(1).max(1);
        let my_exe_part = dir.join(pid_scoped_part_filename(STAGED_EXE_FILENAME, my_pid));
        let my_meta_part = dir.join(pid_scoped_part_filename(STAGED_META_FILENAME, my_pid));
        let stale_exe_part = dir.join(pid_scoped_part_filename(STAGED_EXE_FILENAME, stale_pid));
        let stale_meta_part = dir.join(pid_scoped_part_filename(STAGED_META_FILENAME, stale_pid));
        fs::write(&my_exe_part, b"IN-FLIGHT-MINE").unwrap();
        fs::write(&my_meta_part, b"IN-FLIGHT-MINE").unwrap();
        fs::write(&stale_exe_part, b"STALE-OLD-PID").unwrap();
        fs::write(&stale_meta_part, b"STALE-OLD-PID").unwrap();

        cleanup_old_update_artifacts_in_dir(
            &target_exe,
            "0.6.0",
            false,
            2,
            Duration::from_millis(5),
        );
        assert!(
            my_exe_part.exists() && my_meta_part.exists(),
            "startup cleanup must NEVER delete the current process's own .part.<pid> files"
        );
        assert!(
            !stale_exe_part.exists() && !stale_meta_part.exists(),
            "startup cleanup must remove stale PIDs' .part.<pid> files"
        );
        assert!(is_stale_updater_part_filename("aether-gpui.new.exe.part", my_pid));
        assert!(is_stale_updater_part_filename(
            &format!("aether-gpui.new.exe.part.{stale_pid}"),
            my_pid
        ));
        assert!(!is_stale_updater_part_filename(
            &format!("aether-gpui.new.exe.part.{my_pid}"),
            my_pid
        ));
        assert!(!is_stale_updater_part_filename(
            &format!("other-app.mkv.part.{stale_pid}"),
            my_pid
        ));

        // CLI flag parser coverage
        assert!(has_updated_from_arg(["--updated-from=0.5.0"]));
        assert!(has_updated_from_arg(["--smoke-test", "--updated-from", "0.5.0"]));
        assert!(!has_updated_from_arg(["--updated-from="]));
        assert!(!has_updated_from_arg(["--updated-from"]));
        assert!(!has_updated_from_arg(["--demo-showcase"]));

        let _ = fs::remove_dir_all(&dir);
    }
}
