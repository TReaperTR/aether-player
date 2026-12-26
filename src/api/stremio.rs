use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use futures::future::{join_all, select_ok};
use futures::stream::{FuturesUnordered, StreamExt};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::core::config::app_data_dir;

pub const STREMIO_API_BASE: &str = "https://api.strem.io/api";
pub const STREMIO_LINK_API_BASE: &str = "https://link.stremio.com/api/v2";
pub const STREMIO_OFFICIAL_ADDON_CATALOG_URL: &str =
    "https://v3-cinemeta.strem.io/addon_catalog/all/official.json";
pub const STREMIO_COMMUNITY_ADDON_CATALOG_URL: &str =
    "https://v3-cinemeta.strem.io/addon_catalog/all/community.json";
pub const STREMIO_ADDONS_COLLECTION_FALLBACK_URL: &str =
    "https://api.strem.io/addonscollection.json";
pub const ADDON_CATALOG_CACHE_TTL_SECS: u64 = 30 * 60;
pub const CINEMETA_BASE: &str = "https://v3-cinemeta.strem.io";
pub const CINEMETA_CATALOG_HOST: &str = "https://cinemeta-catalogs.strem.io";
pub const CINEMETA_CATALOGS_BASE: &str = "https://cinemeta-catalogs.strem.io/top";
pub const CINEMETA_LIVE_BASE: &str = "https://cinemeta-live.strem.io";
pub const CINEMETA_PAGE_SIZE: usize = 50;
pub const STREAM_ADDON_TIMEOUT_SECS: u64 = 5;
pub const STREAM_ADDON_TIMEOUT_MS: u64 = 4500;
pub const STREAM_ADDON_MAX_CONCURRENCY: usize = 14;
pub const STREAM_WAVE0_TIMEOUT_MS: u64 = 2500;
pub const STREAM_WAVE0_HTTP1_BACKUP_DELAY_MS: u64 = 750;
pub const STREAM_WAVE0_MAX_CONCURRENCY: usize = 16;
pub const STREAM_WAVE1_TIMEOUT_MS: u64 = 3000;
pub const STREAM_WAVE1_HTTP1_BACKUP_DELAY_MS: u64 = 1200;
pub const STREAM_WAVE1_MAX_CONCURRENCY: usize = 10;
pub const STREAM_WAVE1_DEADLINE_MS: u64 = 3500;
pub const ADDON_CIRCUIT_FAILURE_THRESHOLD: u32 = 2;
pub const ADDON_CIRCUIT_COOLDOWN_SECS: u64 = 10 * 60;
pub const ADDON_CIRCUIT_HARD_COOLDOWN_SECS: u64 = 30 * 60;
pub const ADDON_EMPTY_DEMOTE_THRESHOLD: u32 = 3;
pub const SEARCH_ADDON_TIMEOUT_SECS: u64 = 5;
pub const SEARCH_STAGE2_ADDON_TIMEOUT_MS: u64 = 3000;
pub const STAGE1_SEARCH_CACHE_TTL_SECS: u64 = 15 * 60;
pub const STAGE1_SEARCH_CACHE_MAX_ENTRIES: usize = 64;
pub const META_DETAIL_SERIES_TTL_SECS: i64 = 2 * 60 * 60;
pub const META_DETAIL_MOVIE_TTL_SECS: i64 = 24 * 60 * 60;
const CATALOG_CACHE_MAX_DETAILS: usize = 60;
pub const HEALTH_SCAN_TIMEOUT_SECS: u64 = 6;
pub const HEALTH_SLOW_THRESHOLD_MS: u64 = 1500;
const CATALOG_CACHE_DISK_DEBOUNCE_MS: u64 = 250;
const CIRCUIT_BREAKER_SKIP_REASON: &str = "Devre kesici: geçici olarak atlandı (10 dk)";
const CIRCUIT_BREAKER_SKIP_REASON_HARD: &str = "Devre kesici: geçici olarak atlandı (30 dk)";
const AETHER_HTTP_USER_AGENT: &str = concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"));
const SEARCH_DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Verified Cinemeta v3 movie genres (`v3-cinemeta.strem.io` manifest v3.0.14).
pub const CINEMETA_MOVIE_GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Animation",
    "Biography",
    "Comedy",
    "Crime",
    "Documentary",
    "Drama",
    "Family",
    "Fantasy",
    "History",
    "Horror",
    "Mystery",
    "Romance",
    "Sci-Fi",
    "Sport",
    "Thriller",
    "War",
    "Western",
];

/// Verified Cinemeta v3 series genres (`v3-cinemeta.strem.io` manifest v3.0.14).
pub const CINEMETA_SERIES_GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Animation",
    "Biography",
    "Comedy",
    "Crime",
    "Documentary",
    "Drama",
    "Family",
    "Fantasy",
    "History",
    "Horror",
    "Mystery",
    "Romance",
    "Sci-Fi",
    "Sport",
    "Thriller",
    "War",
    "Western",
    "Reality-TV",
    "Talk-Show",
    "Game-Show",
];

/// Returns `%APPDATA%\aether-gpui\session.json`.
pub fn session_file_path() -> PathBuf {
    app_data_dir().join("session.json")
}

/// Returns `%APPDATA%\aether-gpui\catalog_cache.json`.
pub fn catalog_cache_path() -> PathBuf {
    app_data_dir().join("catalog_cache.json")
}

/// Canonicalizes `live.metahub.space` -> `images.metahub.space` so Metahub posters/backdrops
/// deduplicate cleanly across Cinemeta JSON, local library caches, and GPUI image caches.
pub fn canonicalize_metahub_url(url: &str) -> String {
    let trimmed = url.trim();
    if trimmed.contains("://live.metahub.space/") {
        trimmed.replace("://live.metahub.space/", "://images.metahub.space/")
    } else if let Some(idx) = trimmed.to_ascii_lowercase().find("://live.metahub.space/") {
        let mut out = String::with_capacity(trimmed.len() + 2);
        out.push_str(&trimmed[..idx]);
        out.push_str("://images.metahub.space/");
        out.push_str(&trimmed[idx + "://live.metahub.space/".len()..]);
        out
    } else {
        trimmed.to_string()
    }
}

/// Returns Metahub poster URL fallback (`images.metahub.space`) for standard IMDb IDs (`tt1234567`).
pub fn metahub_poster_url(id: &str) -> Option<String> {
    if is_imdb_id(id) {
        Some(format!("https://images.metahub.space/poster/medium/{id}/img"))
    } else {
        None
    }
}

/// Returns Metahub backdrop URL fallback (`images.metahub.space`) for standard IMDb IDs.
pub fn metahub_background_url(id: &str) -> Option<String> {
    if is_imdb_id(id) {
        Some(format!(
            "https://images.metahub.space/background/medium/{id}/img"
        ))
    } else {
        None
    }
}

/// Returns Metahub transparent ClearLogo PNG URL fallback (`images.metahub.space`) for standard IMDb IDs.
pub fn metahub_logo_url(id: &str) -> Option<String> {
    is_imdb_id(id).then(|| format!("https://images.metahub.space/logo/medium/{id}/img"))
}

pub fn is_imdb_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    bytes.len() >= 7
        && bytes[0] == b't'
        && bytes[1] == b't'
        && bytes[2..].iter().all(|b| b.is_ascii_digit())
}

/// Extracts a clean IMDb ID (`tt1234567`) from raw user input such as `tt15239678`,
/// `movie:tt15239678`, `tt16358384:4:8`, or an IMDb URL `https://www.imdb.com/title/tt15239678/`.
pub fn extract_imdb_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = trimmed
        .strip_prefix("movie:")
        .or_else(|| trimmed.strip_prefix("series:"))
        .unwrap_or(trimmed);
    if let Some(base) = stripped.split(':').next() {
        if is_imdb_id(base) {
            return Some(base.to_string());
        }
    }
    for segment in trimmed.split(|c: char| !c.is_ascii_alphanumeric()) {
        if is_imdb_id(segment) {
            return Some(segment.to_string());
        }
    }
    None
}

/// Parses a Stremio `state.video_id` into `(season, episode)`.
/// Examples:
/// - `"tt16358384:4:8"` -> `Some((4, 8))`
/// - `"tmdb:12345:2:5"` -> `Some((2, 5))`
/// - `"kitsu:43806:12"` -> `Some((1, 12))`
/// - `"tt15239678"` -> `None`
/// - `"tt16358384:0:1"` -> `None` (specials)
pub fn parse_stremio_video_id(video_id: &str) -> Option<(u32, u32)> {
    let trimmed = video_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    match parts.as_slice() {
        [prefix, mid, ep_str]
            if prefix.eq_ignore_ascii_case("kitsu") || prefix.eq_ignore_ascii_case("mal") =>
        {
            let _anime_id = mid.parse::<u64>().ok()?;
            let ep = ep_str.parse::<u32>().ok()?;
            if ep > 0 {
                Some((1, ep))
            } else {
                None
            }
        }
        [_, s_str, e_str] => {
            let season = s_str.parse::<u32>().ok()?;
            let episode = e_str.parse::<u32>().ok()?;
            if season > 0 && episode > 0 {
                Some((season, episode))
            } else {
                None
            }
        }
        [_, _, s_str, e_str] => {
            let season = s_str.parse::<u32>().ok()?;
            let episode = e_str.parse::<u32>().ok()?;
            if season > 0 && episode > 0 {
                Some((season, episode))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Formats a Stremio `(season, episode)` pair into `"S4 E8"`.
pub fn format_stremio_episode_tag(season: u32, episode: u32) -> String {
    format!("S{season} E{episode}")
}

/// Parses RFC3339 / ISO-8601 timestamps returned by Stremio (`_ctime`, `_mtime`, `lastWatched`).
pub fn parse_rfc3339_utc(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(ms) = trimmed.parse::<i64>() {
        if ms > 10_000_000_000 {
            return DateTime::from_timestamp_millis(ms);
        } else if ms > 0 {
            return DateTime::from_timestamp(ms, 0);
        }
    }
    None
}

fn fold_search_text(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'İ' | 'I' | 'ı' => 'i',
            'Ş' | 'ş' => 's',
            'Ğ' | 'ğ' => 'g',
            'Ü' | 'ü' => 'u',
            'Ö' | 'ö' => 'o',
            'Ç' | 'ç' => 'c',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// Normalizes Stremio addon manifest URLs (`stremio://` -> `https://`) safely for all UTF-8 inputs.
pub fn normalize_manifest_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = if trimmed
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("stremio://"))
    {
        format!("https://{}", trimmed.get(10..).unwrap_or(""))
    } else {
        trimmed.to_string()
    };
    if !normalized.starts_with("http://") && !normalized.starts_with("https://") {
        return None;
    }
    Some(normalized)
}

fn normalized_addon_url_key(url: &str) -> String {
    normalize_manifest_url(url)
        .unwrap_or_else(|| url.trim().to_string())
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

fn addon_configure_url_from_transport(transport_url: &str) -> Option<String> {
    let norm = normalize_manifest_url(transport_url)?;
    let no_query = norm.split('?').next().unwrap_or(&norm);
    let lower = no_query.to_ascii_lowercase();
    let base = if let Some(pos) = lower.rfind("/manifest.json") {
        no_query[..pos].trim_end_matches('/')
    } else {
        no_query.trim_end_matches('/')
    };
    if base.is_empty() {
        None
    } else {
        Some(format!("{base}/configure"))
    }
}

/// Extracts host label from a URL without panicking on malformed strings.
pub fn extract_url_host(url_str: &str) -> String {
    if let Ok(parsed) = url::Url::parse(url_str) {
        if let Some(host) = parsed.host_str() {
            return host.to_string();
        }
    }
    url_str
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or(url_str)
        .to_string()
}

// ============================================================================
// SESSION, INSTALLED ADDONS & CLOUD LIBRARY MODELS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AddonCatalogDef {
    pub id: String,
    pub catalog_type: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub supports_search: bool,
    #[serde(default)]
    pub supports_skip: bool,
    #[serde(default)]
    pub has_required_extra: bool,
}

impl AddonCatalogDef {
    /// True when this catalog can be browsed directly in Discover without mandatory extra inputs
    /// (excludes search-only catalogs and Cinemeta `last-videos` / `calendar-videos`).
    pub fn is_browsable(&self) -> bool {
        !self.has_required_extra
    }

    pub fn display_name(&self) -> &str {
        if self.name.trim().is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoverableCatalog {
    pub addon_id: String,
    pub addon_name: String,
    pub addon_base_url: String,
    pub is_cinemeta: bool,
    pub catalog: AddonCatalogDef,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledAddon {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub transport_url: String,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub catalogs: Vec<AddonCatalogDef>,
    #[serde(default)]
    pub official: bool,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub configurable: bool,
    #[serde(default)]
    pub configuration_required: bool,
}

fn default_enabled() -> bool {
    true
}

impl InstalledAddon {
    /// Returns base addon transport URL with trailing `/manifest.json` stripped.
    pub fn base_url(&self) -> String {
        let url = self.transport_url.trim();
        let no_query = url.split('?').next().unwrap_or(url);
        let lower = no_query.to_ascii_lowercase();
        if let Some(pos) = lower.rfind("/manifest.json") {
            no_query[..pos].trim_end_matches('/').to_string()
        } else {
            no_query.trim_end_matches('/').to_string()
        }
    }

    /// Returns the addon's web configuration URL (`.../configure`) when the addon is configurable.
    pub fn configure_url(&self) -> Option<String> {
        if !self.configurable && !self.configuration_required {
            return None;
        }
        addon_configure_url_from_transport(&self.transport_url)
    }

    pub fn supports_resource(&self, resource: &str) -> bool {
        self.resources
            .iter()
            .any(|r| r.eq_ignore_ascii_case(resource))
    }

    pub fn supports_stream(&self) -> bool {
        self.enabled && self.supports_resource("stream")
    }

    pub fn supports_subtitles(&self) -> bool {
        self.enabled && self.supports_resource("subtitles")
    }

    pub fn supports_catalog(&self) -> bool {
        self.enabled && (self.supports_resource("catalog") || !self.catalogs.is_empty())
    }

    pub fn catalog_defs(&self) -> &[AddonCatalogDef] {
        &self.catalogs
    }

    pub fn browsable_catalogs(&self) -> Vec<&AddonCatalogDef> {
        self.catalogs.iter().filter(|c| c.is_browsable()).collect()
    }

    pub fn supports_search_catalog(&self) -> bool {
        self.enabled && self.catalogs.iter().any(|c| c.supports_search)
    }

    pub fn is_cinemeta(&self) -> bool {
        self.id.eq_ignore_ascii_case("com.linvo.cinemeta")
            || self
                .transport_url
                .to_ascii_lowercase()
                .contains("cinemeta.strem.io")
    }

    pub fn supports_type(&self, media_type: &str) -> bool {
        self.types.is_empty()
            || self
                .types
                .iter()
                .any(|t| t.eq_ignore_ascii_case(media_type))
    }

    /// Returns `true` when this addon is configured for a paid Debrid provider
    /// (Real-Debrid, AllDebrid, TorBox, Premiumize, Debrid-Link, EasyDebrid, Offcloud, etc.)
    /// based on its `transport_url`, `name`, or `id`.
    pub fn is_debrid_addon(&self) -> bool {
        let url_lower = self.transport_url.to_ascii_lowercase();
        const URL_DEBRID_TOKENS: &[&str] = &[
            "realdebrid=",
            "realdebrid%3d",
            "realdebrid",
            "real-debrid",
            "alldebrid=",
            "alldebrid%3d",
            "alldebrid",
            "all-debrid",
            "premiumize=",
            "premiumize%3d",
            "premiumize",
            "torbox=",
            "torbox%3d",
            "torbox",
            "debridlink=",
            "debridlink%3d",
            "debridlink",
            "debrid-link",
            "easydebrid=",
            "easydebrid%3d",
            "easydebrid",
            "easy-debrid",
            "offcloud=",
            "offcloud%3d",
            "offcloud",
            "debridio",
            "debrid=",
            "debrid%3d",
            "/resolve/realdebrid",
            "/resolve/alldebrid",
            "/resolve/torbox",
            "/resolve/premiumize",
            "rdeb.io",
        ];
        if URL_DEBRID_TOKENS.iter().any(|tok| url_lower.contains(tok))
            || has_ascii_word(&url_lower, "debrid")
        {
            return true;
        }

        let name_lower = self.name.to_ascii_lowercase();
        const NAME_DEBRID_KEYWORDS: &[&str] = &[
            "real-debrid",
            "realdebrid",
            "alldebrid",
            "all-debrid",
            "torbox",
            "premiumize",
            "debrid-link",
            "debridlink",
            "easydebrid",
            "easy-debrid",
            "offcloud",
            "debridio",
        ];
        if NAME_DEBRID_KEYWORDS
            .iter()
            .any(|kw| name_lower.contains(kw))
            || has_ascii_word(&name_lower, "debrid")
        {
            return true;
        }

        let trimmed_name = name_lower.trim();
        for code in ["rd", "ad", "tb", "pm", "ed", "dl", "oc"] {
            if trimmed_name.ends_with(&format!(" {code}"))
                || trimmed_name.ends_with(&format!("|{code}"))
                || trimmed_name.ends_with(&format!("-{code}"))
                || trimmed_name.ends_with(&format!("/{code}"))
                || trimmed_name.ends_with(&format!(" {code}+"))
                || trimmed_name.ends_with(&format!("({code})"))
                || trimmed_name.ends_with(&format!("({code}+)"))
                || trimmed_name.ends_with(&format!("[{code}]"))
                || trimmed_name.ends_with(&format!("[{code}+]"))
                || name_lower.contains(&format!("({code})"))
                || name_lower.contains(&format!("({code}+)"))
                || name_lower.contains(&format!("[{code}]"))
                || name_lower.contains(&format!("[{code}+]"))
                || name_lower.contains(&format!("| {code} "))
                || name_lower.contains(&format!("| {code}|"))
                || name_lower.contains(&format!("|{code}|"))
                || name_lower.contains(&format!(" - {code} "))
                || has_ascii_word(&name_lower, &format!("{code}+"))
            {
                return true;
            }
        }

        let id_lower = self.id.to_ascii_lowercase();
        if NAME_DEBRID_KEYWORDS.iter().any(|kw| id_lower.contains(kw))
            || has_ascii_word(&id_lower, "debrid")
        {
            return true;
        }

        false
    }
}

fn has_ascii_word(haystack: &str, word: &str) -> bool {
    let bytes = haystack.as_bytes();
    let wb = word.as_bytes();
    let mut start = 0;
    while let Some(pos) = haystack[start..].find(word) {
        let abs = start + pos;
        let end = abs + wb.len();
        let left_ok = abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// Default Cinemeta v3 catalog definitions (matches verified `v3-cinemeta.strem.io/manifest.json`).
pub fn default_cinemeta_catalogs() -> Vec<AddonCatalogDef> {
    let movie_genres: Vec<String> = CINEMETA_MOVIE_GENRES.iter().map(|s| (*s).to_string()).collect();
    let series_genres: Vec<String> = CINEMETA_SERIES_GENRES.iter().map(|s| (*s).to_string()).collect();
    let recent_years: Vec<String> = (1970..=2026).rev().map(|y| y.to_string()).collect();

    vec![
        AddonCatalogDef {
            id: "top".to_string(),
            catalog_type: "movie".to_string(),
            name: "Popüler Filmler".to_string(),
            genres: movie_genres.clone(),
            supports_search: true,
            supports_skip: true,
            has_required_extra: false,
        },
        AddonCatalogDef {
            id: "imdbRating".to_string(),
            catalog_type: "movie".to_string(),
            name: "IMDb En İyi Filmler".to_string(),
            genres: movie_genres,
            supports_search: false,
            supports_skip: true,
            has_required_extra: false,
        },
        AddonCatalogDef {
            id: "year".to_string(),
            catalog_type: "movie".to_string(),
            name: "Yeni Çıkan Filmler".to_string(),
            genres: recent_years.clone(),
            supports_search: false,
            supports_skip: true,
            has_required_extra: false,
        },
        AddonCatalogDef {
            id: "top".to_string(),
            catalog_type: "series".to_string(),
            name: "Popüler Diziler".to_string(),
            genres: series_genres.clone(),
            supports_search: true,
            supports_skip: true,
            has_required_extra: false,
        },
        AddonCatalogDef {
            id: "imdbRating".to_string(),
            catalog_type: "series".to_string(),
            name: "IMDb En İyi Diziler".to_string(),
            genres: series_genres,
            supports_search: false,
            supports_skip: true,
            has_required_extra: false,
        },
        AddonCatalogDef {
            id: "year".to_string(),
            catalog_type: "series".to_string(),
            name: "Yeni Çıkan Diziler".to_string(),
            genres: recent_years,
            supports_search: false,
            supports_skip: true,
            has_required_extra: false,
        },
    ]
}

const LEGACY_GUEST_TORRENTIO_LITE_ID: &str = "com.stremio.torrentio.lite";
const LEGACY_GUEST_TORRENTIO_LITE_URL: &str = "https://torrentio.strem.fun/lite/manifest.json";

/// Public Guest Mode addon defaults: all 8 verified zero-config Starter Pack addons
/// (`Cinemeta`, `OpenSubtitles v3`, `Torrentio`, `Comet`, `MediaFusion`, `TMDB`,
/// `Streaming Catalogs`, and `Anime Kitsu`) so a brand-new user can browse and stream
/// immediately without a Stremio account.
pub fn default_guest_addons() -> Vec<InstalledAddon> {
    curated_featured_addons()
        .into_iter()
        .filter(|entry| entry.starter_pack)
        .map(|entry| {
            let catalogs = if entry.id.eq_ignore_ascii_case("com.linvo.cinemeta") {
                default_cinemeta_catalogs()
            } else {
                Vec::new()
            };
            InstalledAddon {
                id: entry.id,
                name: entry.name,
                version: entry.version,
                description: entry.description,
                transport_url: entry.transport_url,
                logo: entry.logo,
                resources: entry.resources,
                types: entry.types,
                catalogs,
                official: entry.official,
                enabled: true,
                configurable: entry.configurable,
                configuration_required: entry.configuration_required,
            }
        })
        .collect()
}

/// Returns `true` when `addon` is an unconfigured built-in guest default (either one of the 8
/// Starter Pack defaults or legacy v0.5.0 `Torrentio Lite`) so Stremio Cloud login merges cleanly
/// without leaking unconfigured guest defaults while preserving any custom/configured local addons.
pub fn is_default_guest_addon(addon: &InstalledAddon) -> bool {
    let url_key = normalized_addon_url_key(&addon.transport_url);
    let id_low = addon.id.trim().to_ascii_lowercase();

    if url_key == normalized_addon_url_key(LEGACY_GUEST_TORRENTIO_LITE_URL)
        || (!id_low.is_empty() && id_low == LEGACY_GUEST_TORRENTIO_LITE_ID)
    {
        return true;
    }

    default_guest_addons().iter().any(|def| {
        normalized_addon_url_key(&def.transport_url) == url_key
            || (!def.configurable
                && !id_low.is_empty()
                && def.id.eq_ignore_ascii_case(&id_low))
    })
}

// ============================================================================
// 1:1 STREMIO OFFICIAL & COMMUNITY ADDONS DIRECTORY MODELS
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AddonCatalogTab {
    #[default]
    Installed,
    Community,
    Official,
}

impl AddonCatalogTab {
    pub const ALL: &'static [AddonCatalogTab] = &[
        AddonCatalogTab::Installed,
        AddonCatalogTab::Community,
        AddonCatalogTab::Official,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AddonCatalogTab::Installed => "Yüklü",
            AddonCatalogTab::Community => "Topluluk",
            AddonCatalogTab::Official => "Resmi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AddonCatalogCategory {
    #[default]
    All,
    Featured,
    Streams,
    Catalogs,
    Subtitles,
    Movies,
    Series,
    Anime,
}

impl AddonCatalogCategory {
    pub const ALL: &'static [AddonCatalogCategory] = &[
        AddonCatalogCategory::All,
        AddonCatalogCategory::Featured,
        AddonCatalogCategory::Streams,
        AddonCatalogCategory::Catalogs,
        AddonCatalogCategory::Subtitles,
        AddonCatalogCategory::Movies,
        AddonCatalogCategory::Series,
        AddonCatalogCategory::Anime,
    ];

    pub fn label(self) -> &'static str {
        match self {
            AddonCatalogCategory::All => "Tümü",
            AddonCatalogCategory::Featured => "Önerilen",
            AddonCatalogCategory::Streams => "Akış",
            AddonCatalogCategory::Catalogs => "Katalog",
            AddonCatalogCategory::Subtitles => "Altyazı",
            AddonCatalogCategory::Movies => "Filmler",
            AddonCatalogCategory::Series => "Diziler",
            AddonCatalogCategory::Anime => "Anime",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonCatalogEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    pub transport_url: String,
    #[serde(default)]
    pub logo: Option<String>,
    #[serde(default)]
    pub resources: Vec<String>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(default)]
    pub official: bool,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub starter_pack: bool,
    #[serde(default)]
    pub configurable: bool,
    #[serde(default)]
    pub configuration_required: bool,
}

impl AddonCatalogEntry {
    pub fn has_resource(&self, resource: &str) -> bool {
        self.resources
            .iter()
            .any(|r| r.eq_ignore_ascii_case(resource))
    }

    pub fn has_type(&self, media_type: &str) -> bool {
        self.types.iter().any(|t| t.eq_ignore_ascii_case(media_type))
    }

    /// Returns the addon's web configuration URL (`.../configure`) when the addon is configurable.
    pub fn configure_url(&self) -> Option<String> {
        if !self.configurable && !self.configuration_required {
            return None;
        }
        addon_configure_url_from_transport(&self.transport_url)
    }

    pub fn matches_category(&self, cat: AddonCatalogCategory) -> bool {
        match cat {
            AddonCatalogCategory::All => true,
            AddonCatalogCategory::Featured => self.featured || self.starter_pack,
            AddonCatalogCategory::Streams => self.has_resource("stream"),
            AddonCatalogCategory::Catalogs => self.has_resource("catalog"),
            AddonCatalogCategory::Subtitles => self.has_resource("subtitles"),
            AddonCatalogCategory::Movies => self.has_type("movie"),
            AddonCatalogCategory::Series => self.has_type("series"),
            AddonCatalogCategory::Anime => {
                self.has_type("anime")
                    || fold_search_text(&self.name).contains("anime")
                    || fold_search_text(&self.description).contains("anime")
                    || fold_search_text(&self.id).contains("anime")
                    || fold_search_text(&self.id).contains("kitsu")
            }
        }
    }

    /// Matches search text against addon name, description, id, resources, and types using
    /// Turkish-aware case folding (`İ/I/ı`, `Ş/ş`, `Ğ/ğ`, `Ü/ü`, `Ö/ö`, `Ç/ç`).
    pub fn matches_query(&self, query: &str) -> bool {
        let q_folded = fold_search_text(query.trim());
        if q_folded.is_empty() {
            return true;
        }
        let mut hay = String::with_capacity(
            self.name.len() + self.description.len() + self.id.len() + 64,
        );
        hay.push_str(&self.name);
        hay.push(' ');
        hay.push_str(&self.description);
        hay.push(' ');
        hay.push_str(&self.id);
        hay.push(' ');
        for r in &self.resources {
            hay.push_str(r);
            hay.push(' ');
            if r.eq_ignore_ascii_case("stream") {
                hay.push_str("akis ");
            } else if r.eq_ignore_ascii_case("subtitles") {
                hay.push_str("altyazi ");
            } else if r.eq_ignore_ascii_case("catalog") {
                hay.push_str("katalog ");
            }
        }
        for t in &self.types {
            hay.push_str(t);
            hay.push(' ');
            if t.eq_ignore_ascii_case("movie") {
                hay.push_str("film filmler ");
            } else if t.eq_ignore_ascii_case("series") {
                hay.push_str("dizi diziler ");
            }
        }
        let hay_folded = fold_search_text(&hay);
        q_folded
            .split_whitespace()
            .all(|tok| hay_folded.contains(tok))
    }

    /// Returns `true` when this directory entry is already present in `installed` by normalized
    /// `transport_url` or exact manifest `id`.
    pub fn is_installed_in(&self, installed: &[InstalledAddon]) -> bool {
        let url_key = normalized_addon_url_key(&self.transport_url);
        let id_low = self.id.trim().to_ascii_lowercase();
        installed.iter().any(|a| {
            normalized_addon_url_key(&a.transport_url) == url_key
                || (!id_low.is_empty() && a.id.trim().eq_ignore_ascii_case(&id_low))
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct AddonCatalogBundle {
    pub official: Vec<AddonCatalogEntry>,
    pub community: Vec<AddonCatalogEntry>,
    pub featured: Vec<AddonCatalogEntry>,
    pub fetched_at: Option<Instant>,
}

/// 15 live-verified HTTP 200 Stremio addons powering the Curated Featured & 1-Click Starter Pack
/// (including the 8 zero-config-required starter addons).
pub fn curated_featured_addons() -> Vec<AddonCatalogEntry> {
    vec![
        // --- 8 Starter Pack (zero-config-required) ---
        AddonCatalogEntry {
            id: "com.linvo.cinemeta".to_string(),
            name: "Cinemeta".to_string(),
            version: "3.0.14".to_string(),
            description: "Resmi Stremio film ve dizi kataloğu ile zengin meta veri sağlayıcısı."
                .to_string(),
            transport_url: "https://v3-cinemeta.strem.io/manifest.json".to_string(),
            logo: None,
            resources: vec!["catalog".into(), "meta".into(), "addon_catalog".into()],
            types: vec!["movie".into(), "series".into()],
            official: true,
            featured: true,
            starter_pack: true,
            configurable: false,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "org.stremio.opensubtitlesv3".to_string(),
            name: "OpenSubtitles v3".to_string(),
            version: "1.0.0".to_string(),
            description: "Resmi OpenSubtitles v3 çok dilli altyazı eklentisi (Türkçe dahil)."
                .to_string(),
            transport_url: "https://opensubtitles-v3.strem.io/manifest.json".to_string(),
            logo: Some("https://www.strem.io/images/addons/opensubtitles-logo.png".to_string()),
            resources: vec!["subtitles".into()],
            types: vec!["movie".into(), "series".into()],
            official: true,
            featured: true,
            starter_pack: true,
            configurable: false,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "com.stremio.torrentio.addon".to_string(),
            name: "Torrentio".to_string(),
            version: "0.0.15".to_string(),
            description:
                "YTS, EZTV, 1337x, RARBG, Nyaa ve daha fazlası için en popüler ücretsiz torrent akış sağlayıcısı."
                    .to_string(),
            transport_url: "https://torrentio.strem.fun/manifest.json".to_string(),
            logo: Some("https://torrentio.strem.fun/images/logo_v1.png".to_string()),
            resources: vec!["stream".into()],
            types: vec!["movie".into(), "series".into(), "anime".into(), "other".into()],
            official: false,
            featured: true,
            starter_pack: true,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "comet.elfhosted.com".to_string(),
            name: "Comet | ElfHosted".to_string(),
            version: "2.0.0".to_string(),
            description: "Stremio için yüksek hızlı torrent ve Debrid akış arama eklentisi."
                .to_string(),
            transport_url: "https://comet.elfhosted.com/manifest.json".to_string(),
            logo: Some(
                "https://raw.githubusercontent.com/g0ldyy/comet/refs/heads/main/comet/assets/icon.png"
                    .to_string(),
            ),
            resources: vec!["stream".into()],
            types: vec!["movie".into(), "series".into(), "anime".into(), "other".into()],
            official: false,
            featured: true,
            starter_pack: true,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "stremio.addons.mediafusion|elfhosted".to_string(),
            name: "MediaFusion | ElfHosted".to_string(),
            version: "6.3.0".to_string(),
            description:
                "Evrensel torrent, katalog ve Debrid destekli çok yönlü Stremio akış eklentisi."
                    .to_string(),
            transport_url: "https://mediafusion.elfhosted.com/manifest.json".to_string(),
            logo: Some(
                "https://raw.githubusercontent.com/mhdzumair/MediaFusion/main/resources/images/mediafusion_logo.png"
                    .to_string(),
            ),
            resources: vec!["catalog".into(), "stream".into(), "meta".into()],
            types: vec!["movie".into(), "series".into(), "tv".into(), "events".into()],
            official: false,
            featured: true,
            starter_pack: true,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "tmdb-addon".to_string(),
            name: "TMDB Addon (ElfHosted)".to_string(),
            version: "3.1.7".to_string(),
            description:
                "The Movie Database üzerinden çok dilli film/dizi katalogları ve zengin meta veriler."
                    .to_string(),
            transport_url: "https://tmdb.elfhosted.com/manifest.json".to_string(),
            logo: Some("https://tmdb.elfhosted.com/logo.png".to_string()),
            resources: vec!["catalog".into(), "meta".into()],
            types: vec!["movie".into(), "series".into()],
            official: false,
            featured: true,
            starter_pack: true,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "pw.ers.netflix-catalog".to_string(),
            name: "Streaming Catalogs".to_string(),
            version: "1.1.1".to_string(),
            description:
                "Netflix, HBO Max, Disney+, Apple TV+ ve diğer platformlardaki trend film ve diziler."
                    .to_string(),
            transport_url:
                "https://7a82163c306e-stremio-netflix-catalog-addon.baby-beamup.club/manifest.json"
                    .to_string(),
            logo: Some(
                "https://play-lh.googleusercontent.com/TBRwjS_qfJCSj1m7zZB93FnpJM5fSpMA_wUlFDLxWAb45T9RmwBvQd5cWR5viJJOhkI"
                    .to_string(),
            ),
            resources: vec!["catalog".into()],
            types: vec!["movie".into(), "series".into()],
            official: false,
            featured: true,
            starter_pack: true,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "community.anime.kitsu".to_string(),
            name: "Anime Kitsu".to_string(),
            version: "0.0.10".to_string(),
            description: "Kitsu.io tabanlı kapsamlı anime kataloğu, bölüm listeleri ve meta veri."
                .to_string(),
            transport_url: "https://anime-kitsu.strem.fun/manifest.json".to_string(),
            logo: Some("https://i.imgur.com/7N6XGoO.png".to_string()),
            resources: vec!["catalog".into(), "meta".into(), "subtitles".into()],
            types: vec!["anime".into(), "movie".into(), "series".into()],
            official: false,
            featured: true,
            starter_pack: true,
            configurable: false,
            configuration_required: false,
        },
        // --- 7 Additional Curated Featured ---
        AddonCatalogEntry {
            id: "com.stremio.torrentio.lite".to_string(),
            name: "Torrentio Lite".to_string(),
            version: "0.0.15".to_string(),
            description: "Hafif ve hızlı genel Torrentio akış sağlayıcısı (düşük bant genişliği dostu)."
                .to_string(),
            transport_url: "https://torrentio.strem.fun/lite/manifest.json".to_string(),
            logo: Some("https://torrentio.strem.fun/images/logo_v1.png".to_string()),
            resources: vec!["stream".into()],
            types: vec!["movie".into(), "series".into(), "anime".into(), "other".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "community.trakt-tv".to_string(),
            name: "Trakt Tv".to_string(),
            version: "0.2.7".to_string(),
            description:
                "Trakt herkese açık listeleri, kişiye özel öneriler ve izleme listesi katalogları."
                    .to_string(),
            transport_url: "https://2ecbbd610840-trakt.baby-beamup.club/manifest.json".to_string(),
            logo: Some(
                "https://2ecbbd610840-trakt.baby-beamup.club/public/logoPS.png?ver=0.2.7"
                    .to_string(),
            ),
            resources: vec!["catalog".into(), "meta".into()],
            types: vec!["movie".into(), "series".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: false,
        },
        AddonCatalogEntry {
            id: "community.opensubtitlesv3.pro".to_string(),
            name: "opensubtitles PRO".to_string(),
            version: "0.1.0".to_string(),
            description: "Reklamsız ve spam filtrelenmiş gelişmiş OpenSubtitles altyazı eklentisi."
                .to_string(),
            transport_url: "https://opensubtitlesv3-pro.dexter21767.com/manifest.json".to_string(),
            logo: Some("https://i.imgur.com/cGc1DXB.png".to_string()),
            resources: vec!["subtitles".into()],
            types: vec!["movie".into(), "series".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: true,
        },
        AddonCatalogEntry {
            id: "community.subdl.subtitles".to_string(),
            name: "SubDL Subtitles".to_string(),
            version: "1.2.2".to_string(),
            description: "SubDL.com veritabanından film, dizi ve anime altyazıları."
                .to_string(),
            transport_url: "https://subdl.strem.top/manifest.json".to_string(),
            logo: Some(
                "https://raw.githubusercontent.com/nexusdiscord/tv-logo/master/download.jpg"
                    .to_string(),
            ),
            resources: vec!["subtitles".into()],
            types: vec!["movie".into(), "series".into(), "anime".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: true,
        },
        AddonCatalogEntry {
            id: "community.subsource.subtitles".to_string(),
            name: "SubSource Subtitles".to_string(),
            version: "1.4.2".to_string(),
            description: "SubSource.net üzerinden geniş film, dizi ve anime altyazı arşivi."
                .to_string(),
            transport_url: "https://subsource.strem.top/manifest.json".to_string(),
            logo: Some(
                "https://raw.githubusercontent.com/nexusdiscord/tv-logo/master/ss.png".to_string(),
            ),
            resources: vec!["subtitles".into()],
            types: vec!["movie".into(), "series".into(), "anime".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: true,
        },
        AddonCatalogEntry {
            id: "org.community.turkcealtyaziorg".to_string(),
            name: "TurkceAltyazi.Org".to_string(),
            version: "1.1.1".to_string(),
            description:
                "TurkceAltyazi.org üzerindeki tüm Türkçe film ve dizi altyazılarını getirir."
                    .to_string(),
            transport_url:
                "https://5a0d1888fa64-turkcealtyaziorg.baby-beamup.club/manifest.json".to_string(),
            logo: Some(
                "https://raw.githubusercontent.com/gorlev/turkcealtyaziorg-stremio-addon/master/images/logo.png"
                    .to_string(),
            ),
            resources: vec!["subtitles".into()],
            types: vec!["movie".into(), "series".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: true,
        },
        AddonCatalogEntry {
            id: "com.elfhosted.stremthru.torz".to_string(),
            name: "StremThru Torz".to_string(),
            version: "0.106.0".to_string(),
            description:
                "Topluluk kaynaklı hızlı Torz akış ve Debrid entegrasyon eklentisi."
                    .to_string(),
            transport_url: "https://stremthru.elfhosted.com/stremio/torz/manifest.json"
                .to_string(),
            logo: Some("https://emojiapi.dev/api/v1/sparkles/256.png".to_string()),
            resources: vec!["stream".into()],
            types: vec!["movie".into(), "series".into(), "anime".into()],
            official: false,
            featured: true,
            starter_pack: false,
            configurable: true,
            configuration_required: true,
        },
    ]
}

/// Parses Stremio official/community addon catalog JSON payloads:
/// - `{"addons": [...]}` (`v3-cinemeta.strem.io/addon_catalog/all/{official,community}.json`)
/// - Raw JSON array `[...]` (`api.strem.io/addonscollection.json` fallback mirror)
pub fn parse_addon_catalog_json(json: &Value, default_official: bool) -> Vec<AddonCatalogEntry> {
    let raw_items = json
        .get("addons")
        .and_then(|a| a.as_array())
        .or_else(|| json.as_array());
    let Some(items) = raw_items else {
        return Vec::new();
    };

    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut out = Vec::with_capacity(items.len());

    for item in items {
        let Some(transport_url) = item
            .get("transportUrl")
            .and_then(|v| v.as_str())
            .and_then(normalize_manifest_url)
        else {
            continue;
        };
        let url_key = normalized_addon_url_key(&transport_url);
        if !seen_urls.insert(url_key) {
            continue;
        }

        let manifest = item.get("manifest").unwrap_or(item);
        let id = extract_str(manifest, "id").unwrap_or_else(|| extract_url_host(&transport_url));
        let name = extract_decoded_str(manifest, "name")
            .unwrap_or_else(|| extract_url_host(&transport_url));
        let version = extract_str(manifest, "version").unwrap_or_default();
        let description = extract_decoded_str(manifest, "description").unwrap_or_default();
        let logo = extract_str(manifest, "logo");

        let mut resources = Vec::new();
        if let Some(Value::Array(arr)) = manifest.get("resources") {
            for r in arr {
                let name_opt = r
                    .as_str()
                    .map(str::trim)
                    .or_else(|| r.get("name").and_then(|v| v.as_str()).map(str::trim));
                if let Some(res_name) = name_opt.filter(|s| !s.is_empty()) {
                    if !resources.iter().any(|x: &String| x.eq_ignore_ascii_case(res_name)) {
                        resources.push(res_name.to_string());
                    }
                }
            }
        }
        if manifest
            .get("catalogs")
            .and_then(|c| c.as_array())
            .is_some_and(|a| !a.is_empty())
            && !resources.iter().any(|r| r.eq_ignore_ascii_case("catalog"))
        {
            resources.push("catalog".to_string());
        }

        let types = extract_string_vec(manifest, "types", 16);
        let hints = manifest.get("behaviorHints");
        let configuration_required = hints
            .and_then(|h| h.get("configurationRequired"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let configurable = hints
            .and_then(|h| h.get("configurable"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            || configuration_required;

        let official = item
            .get("flags")
            .and_then(|f| f.get("official"))
            .and_then(|v| v.as_bool())
            .unwrap_or(default_official);

        out.push(AddonCatalogEntry {
            id,
            name,
            version,
            description,
            transport_url,
            logo,
            resources,
            types,
            official,
            featured: false,
            starter_pack: false,
            configurable,
            configuration_required,
        });
    }

    out
}

/// Merges live `official.json` and `community.json` entries with [`curated_featured_addons()`],
/// deduplicating cleanly by normalized URL / `id` and guaranteeing `Torrentio`, `Comet`,
/// `MediaFusion`, and `TMDB Addon (ElfHosted)` appear at the top of `community`.
pub fn merge_addon_catalog_bundle(
    remote_official: Vec<AddonCatalogEntry>,
    remote_community: Vec<AddonCatalogEntry>,
    fetched_at: Option<Instant>,
) -> AddonCatalogBundle {
    let curated = curated_featured_addons();

    let curated_by_url: HashMap<String, &AddonCatalogEntry> = curated
        .iter()
        .map(|e| (normalized_addon_url_key(&e.transport_url), e))
        .collect();
    let curated_by_id: HashMap<String, &AddonCatalogEntry> = curated
        .iter()
        .map(|e| (e.id.trim().to_ascii_lowercase(), e))
        .collect();

    // 1. Official catalog: preserve remote order, enrich featured/starter flags, backfill any
    //    missing curated official addons (handles offline fallback seamlessly).
    let mut official = Vec::with_capacity(remote_official.len() + 2);
    let mut seen_off_urls = HashSet::new();
    let mut seen_off_ids = HashSet::new();
    for mut entry in remote_official {
        let ukey = normalized_addon_url_key(&entry.transport_url);
        let ikey = entry.id.trim().to_ascii_lowercase();
        if !seen_off_urls.insert(ukey.clone()) {
            continue;
        }
        entry.official = true;
        if let Some(cur) = curated_by_url.get(&ukey).or_else(|| curated_by_id.get(&ikey)) {
            entry.featured = entry.featured || cur.featured;
            entry.starter_pack = entry.starter_pack || cur.starter_pack;
            if entry.logo.is_none() {
                entry.logo = cur.logo.clone();
            }
        }
        if !ikey.is_empty() {
            seen_off_ids.insert(ikey);
        }
        official.push(entry);
    }
    for cur in curated.iter().filter(|e| e.official) {
        let ukey = normalized_addon_url_key(&cur.transport_url);
        let ikey = cur.id.trim().to_ascii_lowercase();
        if !seen_off_urls.contains(&ukey) && !seen_off_ids.contains(&ikey) {
            seen_off_urls.insert(ukey);
            if !ikey.is_empty() {
                seen_off_ids.insert(ikey);
            }
            official.push(cur.clone());
        }
    }

    // 2. Community catalog: lead with curated non-official Featured/Starter addons (Torrentio,
    //    Comet, MediaFusion, TMDB, Streaming Catalogs, Anime Kitsu, TurkceAltyazi.Org, etc.),
    //    then append all remaining live community addons deduped by normalized URL & id.
    let mut community = Vec::with_capacity(remote_community.len() + curated.len());
    let mut seen_com_urls = HashSet::new();
    let mut seen_com_ids = HashSet::new();
    for cur in curated.iter().filter(|e| !e.official) {
        let ukey = normalized_addon_url_key(&cur.transport_url);
        let ikey = cur.id.trim().to_ascii_lowercase();
        if seen_com_urls.insert(ukey) {
            if !ikey.is_empty() {
                seen_com_ids.insert(ikey);
            }
            community.push(cur.clone());
        }
    }
    for mut entry in remote_community {
        let ukey = normalized_addon_url_key(&entry.transport_url);
        let ikey = entry.id.trim().to_ascii_lowercase();
        if seen_com_urls.contains(&ukey)
            || (!ikey.is_empty() && seen_com_ids.contains(&ikey))
        {
            continue;
        }
        seen_com_urls.insert(ukey);
        if !ikey.is_empty() {
            seen_com_ids.insert(ikey);
        }
        entry.official = false;
        community.push(entry);
    }

    AddonCatalogBundle {
        official,
        community,
        featured: curated,
        fetched_at,
    }
}

fn addon_catalog_bundle_cache() -> &'static RwLock<Option<AddonCatalogBundle>> {
    static CACHE: OnceLock<RwLock<Option<AddonCatalogBundle>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(None))
}

/// Returns the cached 30-minute in-memory [`AddonCatalogBundle`] if still fresh (`0ms` RAM hit).
pub fn cached_addon_catalog_bundle() -> Option<AddonCatalogBundle> {
    let ttl = Duration::from_secs(ADDON_CATALOG_CACHE_TTL_SECS);
    let guard = addon_catalog_bundle_cache().read();
    let bundle = guard.as_ref()?;
    let fetched = bundle.fetched_at?;
    if fetched.elapsed() < ttl {
        Some(bundle.clone())
    } else {
        None
    }
}

/// Clears the in-memory addon directory cache (useful for force-refresh and unit tests).
pub fn clear_addon_catalog_cache() {
    *addon_catalog_bundle_cache().write() = None;
}

/// Persisted Stremio authentication session + installed addons (`%APPDATA%\aether-gpui\session.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StremioSession {
    #[serde(default)]
    pub auth_key: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default = "default_guest_addons")]
    pub addons: Vec<InstalledAddon>,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
}

impl Default for StremioSession {
    fn default() -> Self {
        Self::guest()
    }
}

impl StremioSession {
    pub fn guest() -> Self {
        Self {
            auth_key: String::new(),
            email: String::new(),
            username: None,
            user_id: None,
            addons: default_guest_addons(),
            updated_at: Utc::now(),
        }
    }

    pub fn is_authenticated(&self) -> bool {
        !self.auth_key.trim().is_empty()
    }

    /// Returns a privacy-safe display name for on-screen UI (never exposes email addresses or `@domain`).
    ///
    /// Priority:
    /// 1. Explicit `username` (`fullname` / `username` / `name` from Stremio profile) if non-empty and free of `@`.
    /// 2. Local part of `email` before `@` (e.g. `cinema_fan@example.com` -> `cinema_fan`).
    /// 3. Fallback `"Kullanıcı"`.
    pub fn display_username(&self) -> String {
        if let Some(u) = self.username.as_deref().map(str::trim) {
            if !u.is_empty() && !u.contains('@') {
                return u.to_string();
            }
        }
        let trimmed_email = self.email.trim();
        if let Some(local) = trimmed_email.split('@').next().map(str::trim) {
            if !local.is_empty() {
                return local.to_string();
            }
        }
        "Kullanıcı".to_string()
    }

    pub fn load() -> Self {
        Self::load_from(&session_file_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<StremioSession>(&raw) {
                Ok(mut s) => {
                    if s.addons.is_empty() {
                        s.addons = default_guest_addons();
                    }
                    s
                }
                Err(_) => Self::guest(),
            },
            Err(_) => Self::guest(),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&session_file_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create session dir {}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)
            .with_context(|| format!("failed to write session {}", path.display()))?;
        Ok(())
    }

    pub fn logout_to_guest(&mut self) {
        self.auth_key.clear();
        self.email.clear();
        self.username = None;
        self.user_id = None;
        self.addons = default_guest_addons();
        self.updated_at = Utc::now();
    }

    pub fn add_or_update_addon(&mut self, addon: InstalledAddon) {
        let key = addon.transport_url.to_ascii_lowercase();
        if let Some(existing) = self
            .addons
            .iter_mut()
            .find(|a| a.transport_url.to_ascii_lowercase() == key)
        {
            *existing = addon;
        } else {
            self.addons.push(addon);
        }
        self.updated_at = Utc::now();
    }

    /// Merges remote Stremio Cloud addons into this session without wiping custom local/guest
    /// addons or local enable/disable toggles:
    /// - Preserves remote cloud ordering and manifest metadata
    /// - Preserves local `enabled` flags for matching normalized `transport_url`
    /// - Appends any non-default guest/local addons not already present by normalized URL or `id`
    pub fn merge_synced_addons(&mut self, remote: Vec<InstalledAddon>) {
        if remote.is_empty() {
            if self.addons.is_empty() {
                self.addons = default_guest_addons();
            }
            return;
        }

        let local_enabled: HashMap<String, bool> = self
            .addons
            .iter()
            .map(|a| (normalized_addon_url_key(&a.transport_url), a.enabled))
            .collect();

        let mut merged = Vec::with_capacity(remote.len() + self.addons.len());
        let mut seen_urls = HashSet::new();
        let mut seen_ids = HashSet::new();

        for mut addon in remote {
            let url_key = normalized_addon_url_key(&addon.transport_url);
            if !seen_urls.insert(url_key.clone()) {
                continue;
            }
            if let Some(&was_enabled) = local_enabled.get(&url_key) {
                addon.enabled = was_enabled;
            }
            let id_key = addon.id.trim().to_ascii_lowercase();
            if !id_key.is_empty() {
                seen_ids.insert(id_key);
            }
            merged.push(addon);
        }

        for local in std::mem::take(&mut self.addons) {
            if is_default_guest_addon(&local) {
                continue;
            }
            let url_key = normalized_addon_url_key(&local.transport_url);
            let id_key = local.id.trim().to_ascii_lowercase();
            if seen_urls.contains(&url_key)
                || (!id_key.is_empty() && seen_ids.contains(&id_key))
            {
                continue;
            }
            seen_urls.insert(url_key);
            if !id_key.is_empty() {
                seen_ids.insert(id_key);
            }
            merged.push(local);
        }

        self.addons = merged;
        self.updated_at = Utc::now();
    }

    pub fn remove_addon(&mut self, transport_url: &str) -> bool {
        let key = transport_url.to_ascii_lowercase();
        let before = self.addons.len();
        self.addons
            .retain(|a| a.transport_url.to_ascii_lowercase() != key);
        if self.addons.len() != before {
            self.updated_at = Utc::now();
            true
        } else {
            false
        }
    }

    pub fn stream_addons(&self) -> Vec<InstalledAddon> {
        self.addons
            .iter()
            .filter(|a| a.supports_stream())
            .cloned()
            .collect()
    }

    pub fn subtitle_addons(&self) -> Vec<InstalledAddon> {
        self.addons
            .iter()
            .filter(|a| a.supports_subtitles())
            .cloned()
            .collect()
    }

    pub fn catalog_addons(&self) -> Vec<InstalledAddon> {
        self.addons
            .iter()
            .filter(|a| a.supports_catalog())
            .cloned()
            .collect()
    }

    /// Returns all browsable catalogs across enabled addons (Cinemeta first, followed by
    /// user-installed Stremio catalog addons), optionally filtered by `media_type`.
    pub fn discoverable_catalogs(&self, media_type: Option<&str>) -> Vec<DiscoverableCatalog> {
        let mut cinemeta_out = Vec::new();
        let mut third_party_out = Vec::new();
        let filter_mt = media_type.map(str::trim).filter(|s| !s.is_empty());

        for addon in &self.addons {
            if !addon.supports_catalog() {
                continue;
            }
            let is_cm = addon.is_cinemeta();
            let base = addon.base_url();
            let defs: Vec<AddonCatalogDef> = if is_cm && addon.catalogs.is_empty() {
                default_cinemeta_catalogs()
            } else {
                addon.catalogs.clone()
            };
            for cat in defs {
                if !cat.is_browsable() {
                    continue;
                }
                if let Some(mt) = filter_mt {
                    if !cat.catalog_type.eq_ignore_ascii_case(mt) {
                        continue;
                    }
                }
                let entry = DiscoverableCatalog {
                    addon_id: addon.id.clone(),
                    addon_name: addon.name.clone(),
                    addon_base_url: base.clone(),
                    is_cinemeta: is_cm,
                    catalog: cat,
                };
                if is_cm {
                    cinemeta_out.push(entry);
                } else {
                    third_party_out.push(entry);
                }
            }
        }
        cinemeta_out.extend(third_party_out);
        cinemeta_out
    }
}

/// Official Stremio Link / Browser Login code returned by `GET https://link.stremio.com/api/v2/create?type=Create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StremioLinkCode {
    pub code: String,
    pub link: String,
    #[serde(default)]
    pub qrcode: Option<String>,
}

/// Polling state returned by `GET https://link.stremio.com/api/v2/read?type=Read&code=<code>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkPollStatus {
    Pending,
    Authorized { auth_key: String },
    Expired(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CloudWatchState {
    #[serde(default)]
    pub last_watched: Option<DateTime<Utc>>,
    #[serde(default)]
    pub time_offset: u64,
    #[serde(default)]
    pub duration: u64,
    #[serde(default)]
    pub time_watched: u64,
    #[serde(default)]
    pub overall_time_watched: u64,
    #[serde(default)]
    pub times_watched: u32,
    #[serde(default)]
    pub flagged_watched: bool,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default)]
    pub watched: Option<String>,
    #[serde(default)]
    pub no_notif: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CloudLibraryItem {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub poster: Option<String>,
    #[serde(default)]
    pub poster_shape: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub year: Option<String>,
    #[serde(default)]
    pub removed: bool,
    #[serde(default)]
    pub temp: bool,
    #[serde(default)]
    pub ctime: Option<DateTime<Utc>>,
    #[serde(default)]
    pub mtime: Option<DateTime<Utc>>,
    #[serde(default)]
    pub state: CloudWatchState,
}

/// Exact `stremio-core` wire format for `state` inside `POST /api/datastorePut` (`libraryItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudLibraryPutState {
    #[serde(rename = "lastWatched", skip_serializing_if = "Option::is_none")]
    pub last_watched: Option<DateTime<Utc>>,
    #[serde(rename = "timeOffset")]
    pub time_offset: u64,
    pub duration: u64,
    #[serde(rename = "timeWatched")]
    pub time_watched: u64,
    #[serde(rename = "overallTimeWatched")]
    pub overall_time_watched: u64,
    #[serde(rename = "timesWatched")]
    pub times_watched: u32,
    #[serde(rename = "flaggedWatched")]
    pub flagged_watched: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub watched: Option<String>,
    #[serde(rename = "noNotif")]
    pub no_notif: bool,
}

/// Exact `stremio-core` wire format for `changes[]` inside `POST /api/datastorePut` (`libraryItem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudLibraryPutItem {
    #[serde(rename = "_id")]
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub media_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub poster: Option<String>,
    #[serde(rename = "posterShape")]
    pub poster_shape: String,
    pub removed: bool,
    pub temp: bool,
    #[serde(rename = "_ctime", skip_serializing_if = "Option::is_none")]
    pub ctime: Option<DateTime<Utc>>,
    #[serde(rename = "_mtime")]
    pub mtime: DateTime<Utc>,
    pub state: CloudLibraryPutState,
    #[serde(rename = "behaviorHints")]
    pub behavior_hints: serde_json::Map<String, Value>,
}

/// Builds the exact JSON payload for `POST https://api.strem.io/api/datastorePut`.
pub fn build_datastore_put_payload(auth_key: &str, changes: &[CloudLibraryPutItem]) -> Value {
    json!({
        "type": "DatastorePut",
        "authKey": auth_key,
        "collection": "libraryItem",
        "changes": changes,
    })
}

/// Parses raw Cinemeta / IMDb runtime strings into total minutes (`Option<u32>`).
///
/// Supports common formats including `"56 min"`, `"136 mins"`, `"2h 15m"`, `"2h15m"`,
/// `"1 hr 45 minutes"`, `"2 saat 10 dk"`, `"45-55 min"`, `"1:42"`, `"PT2H15M"`, and bare `"90"`.
/// Returns `None` for empty, zero, or unparseable strings (e.g. `"N/A"`).
pub fn parse_runtime_minutes(raw: Option<&str>) -> Option<u32> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    if matches!(lower.as_str(), "n/a" | "na" | "-" | "—" | "unknown" | "none") {
        return None;
    }

    // Handle "HH:MM" (e.g. "1:42", "2:15")
    if let Some((h_str, m_str)) = lower.split_once(':') {
        if !m_str.contains(':') {
            if let (Ok(h), Ok(m)) = (h_str.trim().parse::<u32>(), m_str.trim().parse::<u32>()) {
                if h <= 48 && m < 60 {
                    let total = h.saturating_mul(60).saturating_add(m);
                    return (total > 0).then_some(total);
                }
            }
        }
    }

    // Tokenize (number, following alphabetic unit, preceded-by-range-dash)
    let chars: Vec<char> = lower.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut parts: Vec<(u32, String, bool)> = Vec::new();
    let mut prev_was_dash = false;

    while i < len {
        if chars[i].is_ascii_digit() {
            let num_start = i;
            while i < len && chars[i].is_ascii_digit() {
                i += 1;
            }
            let num_str: String = chars[num_start..i].iter().collect();
            let Ok(num) = num_str.parse::<u32>() else {
                prev_was_dash = false;
                continue;
            };

            let mut j = i;
            while j < len && chars[j].is_whitespace() {
                j += 1;
            }
            let unit_start = j;
            while j < len && chars[j].is_alphabetic() {
                j += 1;
            }
            let unit: String = chars[unit_start..j].iter().collect();
            parts.push((num, unit, prev_was_dash));
            i = if j > unit_start { j } else { i };
            prev_was_dash = false;
        } else {
            if matches!(chars[i], '-' | '–' | '—') {
                prev_was_dash = true;
            } else if !chars[i].is_whitespace() {
                prev_was_dash = false;
            }
            i += 1;
        }
    }

    if parts.is_empty() {
        return None;
    }

    let is_hour_unit = |u: &str| {
        matches!(
            u,
            "h" | "hr" | "hrs" | "hour" | "hours" | "sa" | "saat" | "st"
        )
    };
    let is_min_unit = |u: &str| {
        matches!(
            u,
            "m" | "min" | "mins" | "minute" | "minutes" | "dk" | "dak" | "dakika"
        )
    };
    let is_sec_unit = |u: &str| {
        matches!(
            u,
            "s" | "sec" | "secs" | "second" | "seconds" | "sn" | "saniye"
        )
    };

    // Range like "45-55 min" or "45–60" -> average of range bounds
    if parts.len() == 2 && parts[0].1.is_empty() && parts[1].2 && (parts[1].1.is_empty() || is_min_unit(&parts[1].1)) {
        let a = parts[0].0;
        let b = parts[1].0;
        let avg = a.saturating_add(b) / 2;
        return (avg > 0 && avg <= 10_000).then_some(avg);
    }

    let mut total_minutes: u32 = 0;
    let mut saw_hours = false;
    let mut saw_valid_unit = false;

    for (num, unit, _) in &parts {
        if is_hour_unit(unit.as_str()) {
            total_minutes = total_minutes.saturating_add(num.saturating_mul(60));
            saw_hours = true;
            saw_valid_unit = true;
        } else if is_min_unit(unit.as_str()) {
            total_minutes = total_minutes.saturating_add(*num);
            saw_valid_unit = true;
        } else if is_sec_unit(unit.as_str()) {
            total_minutes = total_minutes.saturating_add((*num + 30) / 60);
            saw_valid_unit = true;
        } else if unit.is_empty() {
            if saw_hours && *num < 60 {
                total_minutes = total_minutes.saturating_add(*num);
                saw_valid_unit = true;
            } else if !saw_valid_unit && parts.len() == 1 {
                total_minutes = *num;
                saw_valid_unit = true;
            }
        }
    }

    if saw_valid_unit && total_minutes > 0 && total_minutes <= 10_000 {
        Some(total_minutes)
    } else {
        None
    }
}

/// Metadata patch returned by `StremioClient::enrich_missing_library_meta` for lazily hydrating
/// `year`, `imdb_rating`, `background`, `poster`, `genres`, and `runtime_min` on synced Stremio
/// library entries.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnrichedMetaPatch {
    pub id: String,
    pub media_type: String,
    pub title: Option<String>,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub year: Option<String>,
    pub imdb_rating: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub runtime_min: Option<u32>,
}

// ============================================================================
// CINEMETA V3 MODELS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaSummary {
    pub id: String,
    pub media_type: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
    pub genres: Vec<String>,
    pub runtime: Option<String>,
}

/// Alias for [`MetaSummary`] used across fast search and discovery APIs.
pub type CatalogItem = MetaSummary;

/// Person hit returned by IMDb Suggestion (`nm*`) for instant people chips in Search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPersonHit {
    pub id: String,
    pub name: String,
    pub known_for: Option<String>,
    pub portrait: Option<String>,
}

/// Parsed output of `https://v3.sg.media-imdb.com/suggestion/x/{encoded}.json`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImdbSuggestionResult {
    pub titles: Vec<CatalogItem>,
    pub people: Vec<SearchPersonHit>,
    /// Lead cast names parsed from IMDb suggestion's comma-separated `s` field, keyed by title `tt*` ID.
    pub title_casts: HashMap<String, Vec<String>>,
}

/// Cached Stage-1 instant search payload (merged IMDb Suggestion + Cinemeta titles + people).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stage1SearchResult {
    pub titles: Vec<CatalogItem>,
    pub people: Vec<SearchPersonHit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CastMember {
    pub name: String,
    pub character: Option<String>,
    pub initials: String,
}

impl CastMember {
    pub fn from_name(name: impl Into<String>, character: Option<String>) -> Self {
        let name = name.into().trim().to_string();
        let initials = compute_initials(&name);
        Self {
            name,
            character,
            initials,
        }
    }
}

fn compute_initials(name: &str) -> String {
    let parts: Vec<&str> = name.split_whitespace().collect();
    match parts.as_slice() {
        [] => "?".to_string(),
        [single] => single
            .chars()
            .take(2)
            .collect::<String>()
            .to_uppercase(),
        [first, .., last] => {
            let mut s = String::new();
            if let Some(c) = first.chars().next() {
                s.push(c);
            }
            if let Some(c) = last.chars().next() {
                s.push(c);
            }
            s.to_uppercase()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpisodeInfo {
    pub id: String,
    pub season: u32,
    pub episode: u32,
    pub title: String,
    pub thumbnail: Option<String>,
    pub overview: Option<String>,
    pub released: Option<String>,
}

fn default_trailer_type() -> String {
    "Trailer".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrailerInfo {
    pub source: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default = "default_trailer_type")]
    pub trailer_type: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetaDetail {
    pub id: String,
    pub media_type: String,
    pub name: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub logo: Option<String>,
    pub description: Option<String>,
    pub release_info: Option<String>,
    pub year: Option<String>,
    pub runtime: Option<String>,
    pub imdb_rating: Option<String>,
    pub genres: Vec<String>,
    pub director: Vec<String>,
    #[serde(default)]
    pub writer: Vec<String>,
    pub cast: Vec<CastMember>,
    pub episodes: Vec<EpisodeInfo>,
    pub seasons: Vec<u32>,
    pub trailer_yt_id: Option<String>,
    #[serde(default)]
    pub trailers: Vec<TrailerInfo>,
    #[serde(default)]
    pub awards: Option<String>,
    #[serde(default)]
    pub country: Option<String>,
}

/// Formats Cinemeta/OMDb `awards` strings (e.g. `"Won 2 Oscars. 126 wins & 375 nominations total"`)
/// into a concise Turkish highlight suitable for Detail Hero metadata badges/lines.
pub fn format_awards_tr(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("n/a") {
        return None;
    }

    static RE_WON_OSCAR: OnceLock<regex::Regex> = OnceLock::new();
    static RE_NOM_OSCAR: OnceLock<regex::Regex> = OnceLock::new();
    static RE_WON_EMMY: OnceLock<regex::Regex> = OnceLock::new();
    static RE_NOM_EMMY: OnceLock<regex::Regex> = OnceLock::new();
    static RE_WON_BAFTA: OnceLock<regex::Regex> = OnceLock::new();
    static RE_WINS: OnceLock<regex::Regex> = OnceLock::new();
    static RE_NOMS: OnceLock<regex::Regex> = OnceLock::new();

    let won_oscar = RE_WON_OSCAR
        .get_or_init(|| regex::Regex::new(r"(?i)\bwon\s+(\d+)\s+oscars?\b").unwrap())
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);
    let nom_oscar = RE_NOM_OSCAR
        .get_or_init(|| regex::Regex::new(r"(?i)\bnominated\s+for\s+(\d+)\s+oscars?\b").unwrap())
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);
    let won_emmy = RE_WON_EMMY
        .get_or_init(|| {
            regex::Regex::new(r"(?i)\bwon\s+(\d+)\s+(?:primetime\s+)?emmys?\b").unwrap()
        })
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);
    let nom_emmy = RE_NOM_EMMY
        .get_or_init(|| {
            regex::Regex::new(r"(?i)\bnominated\s+for\s+(\d+)\s+(?:primetime\s+)?emmys?\b")
                .unwrap()
        })
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);
    let won_bafta = RE_WON_BAFTA
        .get_or_init(|| regex::Regex::new(r"(?i)\bwon\s+(\d+)\s+bafta").unwrap())
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);
    let total_wins = RE_WINS
        .get_or_init(|| regex::Regex::new(r"(?i)\b(\d+)\s+wins?\b").unwrap())
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);
    let total_noms = RE_NOMS
        .get_or_init(|| regex::Regex::new(r"(?i)\b(\d+)\s+nominations?\b").unwrap())
        .captures(trimmed)
        .and_then(|c| c.get(1)?.as_str().parse::<u32>().ok())
        .filter(|&n| n > 0);

    let mut parts: Vec<String> = Vec::new();
    if let Some(n) = won_oscar {
        parts.push(format!("{n} Oscar"));
    } else if let Some(n) = nom_oscar {
        parts.push(format!("{n} Oscar Adaylığı"));
    }

    if let Some(n) = won_emmy {
        parts.push(format!("{n} Emmy"));
    } else if let Some(n) = nom_emmy {
        parts.push(format!("{n} Emmy Adaylığı"));
    }

    if parts.is_empty() {
        if let Some(n) = won_bafta {
            parts.push(format!("{n} BAFTA"));
        }
    }

    if let Some(w) = total_wins {
        parts.push(format!("{w} Ödül"));
    } else if parts.is_empty() {
        if let Some(n) = total_noms {
            parts.push(format!("{n} Adaylık"));
        }
    }

    if !parts.is_empty() {
        return Some(parts.join(" · "));
    }

    // Fallback: preserve compact custom award text if non-empty and not generic "N/A".
    Some(trimmed.to_string())
}

impl MetaDetail {
    /// Returns deduplicated trailer source IDs in priority order (combining `trailers` and `trailer_yt_id`).
    pub fn trailer_yt_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for t in &self.trailers {
            let trimmed = t.source.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                out.push(trimmed.to_string());
            }
        }
        if let Some(ref yt) = self.trailer_yt_id {
            let trimmed = yt.trim();
            if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    /// True when this title has Cinemeta trailers or an IMDb ID resolvable for in-app trailer playback.
    pub fn has_resolvable_trailer(&self) -> bool {
        !self.trailers.is_empty()
            || self.trailer_yt_id.is_some()
            || extract_imdb_id(&self.id).is_some()
    }
    pub fn to_summary(&self) -> MetaSummary {
        MetaSummary {
            id: self.id.clone(),
            media_type: self.media_type.clone(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            background: self.background.clone(),
            logo: self.logo.clone(),
            description: self.description.clone(),
            release_info: self.release_info.clone().or_else(|| self.year.clone()),
            imdb_rating: self.imdb_rating.clone(),
            genres: self.genres.clone(),
            runtime: self.runtime.clone(),
        }
    }

    pub fn episodes_for_season(&self, season: u32) -> Vec<&EpisodeInfo> {
        self.episodes
            .iter()
            .filter(|e| e.season == season)
            .collect()
    }

    pub fn next_episode(&self, current_season: u32, current_episode: u32) -> Option<&EpisodeInfo> {
        if let Some(exact) = self
            .episodes
            .iter()
            .find(|e| e.season == current_season && e.episode == current_episode + 1)
        {
            return Some(exact);
        }
        if let Some(later) = self
            .episodes
            .iter()
            .find(|e| e.season == current_season && e.episode > current_episode)
        {
            return Some(later);
        }
        if let Some(next_first) = self
            .episodes
            .iter()
            .find(|e| e.season == current_season + 1 && e.episode == 1)
        {
            return Some(next_first);
        }
        self.episodes
            .iter()
            .find(|e| e.season > current_season && e.episode > 0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HomeCatalogBundle {
    #[serde(default)]
    pub hero: Option<MetaDetail>,
    #[serde(default)]
    pub hero_slides: Vec<MetaDetail>,
    #[serde(default)]
    pub trending_movies: Vec<MetaSummary>,
    #[serde(default)]
    pub popular_series: Vec<MetaSummary>,
    #[serde(default)]
    pub top_rated_movies: Vec<MetaSummary>,
    #[serde(default)]
    pub top_rated_series: Vec<MetaSummary>,
    #[serde(default)]
    pub new_releases_movies: Vec<MetaSummary>,
    #[serde(default)]
    pub new_releases_series: Vec<MetaSummary>,
    #[serde(default)]
    pub scifi_thriller: Vec<MetaSummary>,
    #[serde(default)]
    pub action_adventure: Vec<MetaSummary>,
    #[serde(default)]
    pub crime_drama: Vec<MetaSummary>,
    #[serde(default)]
    pub animation_picks: Vec<MetaSummary>,
}

// ============================================================================
// CLIENT-SIDE DISCOVERY FILTERS, MULTI-SOURCE RANKING & "NE İZLESEM?" PICKER
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverYearRange {
    #[default]
    All,
    Recent2025_2026,
    Years2023_2024,
    Decade2020s,
    Decade2010s,
    Decade2000s,
    Classics,
}

impl DiscoverYearRange {
    pub const ALL: &'static [DiscoverYearRange] = &[
        DiscoverYearRange::All,
        DiscoverYearRange::Recent2025_2026,
        DiscoverYearRange::Years2023_2024,
        DiscoverYearRange::Decade2020s,
        DiscoverYearRange::Decade2010s,
        DiscoverYearRange::Decade2000s,
        DiscoverYearRange::Classics,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            DiscoverYearRange::All => "Tüm Yıllar",
            DiscoverYearRange::Recent2025_2026 => "2025–2026",
            DiscoverYearRange::Years2023_2024 => "2023–2024",
            DiscoverYearRange::Decade2020s => "2020'ler",
            DiscoverYearRange::Decade2010s => "2010'lar",
            DiscoverYearRange::Decade2000s => "2000'ler",
            DiscoverYearRange::Classics => "Klasikler",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            DiscoverYearRange::All => "All Years",
            DiscoverYearRange::Recent2025_2026 => "2025–2026",
            DiscoverYearRange::Years2023_2024 => "2023–2024",
            DiscoverYearRange::Decade2020s => "2020s",
            DiscoverYearRange::Decade2010s => "2010s",
            DiscoverYearRange::Decade2000s => "2000s",
            DiscoverYearRange::Classics => "Classics (<2000)",
        }
    }

    pub fn matches_year(self, year: Option<u32>) -> bool {
        if matches!(self, DiscoverYearRange::All) {
            return true;
        }
        let Some(y) = year else { return false };
        let current_year = Utc::now().date_naive().year() as u32;
        match self {
            DiscoverYearRange::All => true,
            DiscoverYearRange::Recent2025_2026 => {
                (2025..=current_year.clamp(2025, 2026)).contains(&y)
            }
            DiscoverYearRange::Years2023_2024 => (2023..=2024).contains(&y),
            DiscoverYearRange::Decade2020s => (2020..=current_year.clamp(2020, 2029)).contains(&y),
            DiscoverYearRange::Decade2010s => (2010..=2019).contains(&y),
            DiscoverYearRange::Decade2000s => (2000..=2009).contains(&y),
            DiscoverYearRange::Classics => y < 2000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DiscoverSort {
    #[default]
    Recommended,
    ImdbDesc,
    NewestDesc,
    TitleAsc,
}

impl DiscoverSort {
    pub const ALL: &'static [DiscoverSort] = &[
        DiscoverSort::Recommended,
        DiscoverSort::ImdbDesc,
        DiscoverSort::NewestDesc,
        DiscoverSort::TitleAsc,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            DiscoverSort::Recommended => "Önerilen",
            DiscoverSort::ImdbDesc => "IMDb ↓",
            DiscoverSort::NewestDesc => "En Yeni",
            DiscoverSort::TitleAsc => "A–Z",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            DiscoverSort::Recommended => "Recommended",
            DiscoverSort::ImdbDesc => "IMDb ↓",
            DiscoverSort::NewestDesc => "Newest",
            DiscoverSort::TitleAsc => "A–Z",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DiscoverFilter {
    #[serde(default)]
    pub media_type: Option<String>,
    #[serde(default)]
    pub genre: Option<String>,
    #[serde(default)]
    pub year_range: DiscoverYearRange,
    #[serde(default)]
    pub min_imdb: Option<f32>,
    #[serde(default)]
    pub hide_completed: bool,
    #[serde(default)]
    pub sort: DiscoverSort,
    #[serde(default)]
    pub query: String,
}

/// Extracts the primary 4-digit release year (`1900..=2100`) from strings like `"2024"` or `"2022–"`.
pub fn parse_meta_year(release_info: Option<&str>) -> Option<u32> {
    let s = release_info?;
    for chunk in s.split(|c: char| !c.is_ascii_digit()) {
        if chunk.len() == 4 {
            if let Ok(y) = chunk.parse::<u32>() {
                if (1900..=2100).contains(&y) {
                    return Some(y);
                }
            }
        }
    }
    None
}

/// Parses an IMDb rating string (e.g. `"8.5"` or `"8,5"`) into `f32`.
pub fn parse_meta_imdb(imdb_rating: Option<&str>) -> Option<f32> {
    let raw = imdb_rating?.trim();
    if raw.is_empty() {
        return None;
    }
    raw.replace(',', ".").parse::<f32>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// Pure client-side multi-dimensional Discovery filter & sort helper.
pub fn filter_and_sort_metas(
    items: &[MetaSummary],
    filter: &DiscoverFilter,
    completed_ids: Option<&HashSet<String>>,
) -> Vec<MetaSummary> {
    let mt_filter = filter
        .media_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let genre_filter = filter
        .genre
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let q_folded = fold_search_text(filter.query.trim());

    let mut indexed: Vec<(usize, MetaSummary)> = items
        .iter()
        .enumerate()
        .filter(|(_, m)| {
            if let Some(mt) = mt_filter {
                if !m.media_type.eq_ignore_ascii_case(mt) {
                    return false;
                }
            }
            if let Some(g) = genre_filter {
                let g_lower = g.to_ascii_lowercase();
                if !m.genres.iter().any(|mg| mg.to_ascii_lowercase() == g_lower) {
                    return false;
                }
            }
            if !filter
                .year_range
                .matches_year(parse_meta_year(m.release_info.as_deref()))
            {
                return false;
            }
            if let Some(min_r) = filter.min_imdb {
                let rating = parse_meta_imdb(m.imdb_rating.as_deref()).unwrap_or(0.0);
                if rating + 0.001 < min_r {
                    return false;
                }
            }
            if filter.hide_completed {
                if let Some(done) = completed_ids {
                    let norm_id = extract_imdb_id(&m.id).unwrap_or_else(|| m.id.clone());
                    if done.contains(&m.id) || done.contains(&norm_id) {
                        return false;
                    }
                }
            }
            if !q_folded.is_empty() {
                let hay = fold_search_text(&format!(
                    "{} {} {} {}",
                    m.name,
                    m.id,
                    m.release_info.as_deref().unwrap_or(""),
                    m.genres.join(" ")
                ));
                if !hay.contains(&q_folded) {
                    return false;
                }
            }
            true
        })
        .map(|(i, m)| (i, m.clone()))
        .collect();

    match filter.sort {
        DiscoverSort::Recommended => {}
        DiscoverSort::ImdbDesc => {
            indexed.sort_by(|(ia, a), (ib, b)| {
                let ra = parse_meta_imdb(a.imdb_rating.as_deref()).unwrap_or(0.0);
                let rb = parse_meta_imdb(b.imdb_rating.as_deref()).unwrap_or(0.0);
                rb.total_cmp(&ra).then_with(|| ia.cmp(ib))
            });
        }
        DiscoverSort::NewestDesc => {
            indexed.sort_by(|(ia, a), (ib, b)| {
                let ya = parse_meta_year(a.release_info.as_deref()).unwrap_or(0);
                let yb = parse_meta_year(b.release_info.as_deref()).unwrap_or(0);
                yb.cmp(&ya).then_with(|| ia.cmp(ib))
            });
        }
        DiscoverSort::TitleAsc => {
            indexed.sort_by(|(ia, a), (ib, b)| {
                fold_search_text(&a.name)
                    .cmp(&fold_search_text(&b.name))
                    .then_with(|| ia.cmp(ib))
            });
        }
    }

    indexed.into_iter().map(|(_, m)| m).collect()
}

/// "Ne İzlesem?" Smart Random Picker:
/// Prefers unwatched items with IMDb >= 7.0 (excluding `exclude_ids`), falling back gracefully
/// to any non-excluded item and finally any item in `items`. Deterministic for a given `seed`.
pub fn pick_random_recommendation(
    items: &[MetaSummary],
    exclude_ids: &HashSet<String>,
    seed: u64,
) -> Option<MetaSummary> {
    if items.is_empty() {
        return None;
    }
    let is_excluded = |m: &MetaSummary| -> bool {
        let norm = extract_imdb_id(&m.id).unwrap_or_else(|| m.id.clone());
        exclude_ids.contains(&m.id) || exclude_ids.contains(&norm)
    };

    let high_rated_unwatched: Vec<&MetaSummary> = items
        .iter()
        .filter(|m| {
            !is_excluded(m) && parse_meta_imdb(m.imdb_rating.as_deref()).unwrap_or(0.0) >= 7.0
        })
        .collect();
    let pool: Vec<&MetaSummary> = if !high_rated_unwatched.is_empty() {
        high_rated_unwatched
    } else {
        let unwatched: Vec<&MetaSummary> = items.iter().filter(|m| !is_excluded(m)).collect();
        if !unwatched.is_empty() {
            unwatched
        } else {
            items.iter().collect()
        }
    };

    // SplitMix64 mixing so sequential seeds (0, 1, 2...) jump unpredictably across the pool
    let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    let idx = (z as usize) % pool.len();
    Some(pool[idx].clone())
}

/// Deduplicates and relevance-ranks multi-source search candidates against `query`.
pub fn rank_search_results(items: Vec<MetaSummary>, query: &str) -> Vec<MetaSummary> {
    let q_trimmed = query.trim();
    let q_folded = fold_search_text(q_trimmed);
    let q_imdb = extract_imdb_id(q_trimmed);
    let q_tokens: Vec<&str> = q_folded
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .collect();

    // Deduplicate by (media_type, id), preferring richer records
    let mut deduped: Vec<(usize, MetaSummary)> = Vec::with_capacity(items.len());
    let mut seen_pos: HashMap<String, usize> = HashMap::new();
    for (orig_idx, item) in items.into_iter().enumerate() {
        let key = format!("{}:{}", item.media_type.to_ascii_lowercase(), item.id.trim());
        if let Some(&pos) = seen_pos.get(&key) {
            let existing = &mut deduped[pos].1;
            if existing.poster.is_none() && item.poster.is_some() {
                existing.poster = item.poster;
            }
            if existing.background.is_none() && item.background.is_some() {
                existing.background = item.background;
            }
            if existing.imdb_rating.is_none() && item.imdb_rating.is_some() {
                existing.imdb_rating = item.imdb_rating;
            }
            if existing.release_info.is_none() && item.release_info.is_some() {
                existing.release_info = item.release_info;
            }
            if existing.description.is_none() && item.description.is_some() {
                existing.description = item.description;
            }
            if existing.genres.is_empty() && !item.genres.is_empty() {
                existing.genres = item.genres;
            }
        } else {
            seen_pos.insert(key, deduped.len());
            deduped.push((orig_idx, item));
        }
    }

    let score_item = |orig_idx: usize, m: &MetaSummary| -> i64 {
        let mut score = 0i64;
        if let Some(ref target_id) = q_imdb {
            if m.id.eq_ignore_ascii_case(target_id) {
                score += 2000;
            }
        }
        let title_folded = fold_search_text(&m.name);
        if !q_folded.is_empty() {
            if title_folded == q_folded {
                score += 1000;
            } else if title_folded.starts_with(&q_folded) {
                score += 550;
            } else if !q_tokens.is_empty() && q_tokens.iter().all(|tok| title_folded.contains(tok))
            {
                score += 320;
            } else if title_folded.contains(&q_folded) {
                score += 180;
            }
        }
        if let Some(imdb) = parse_meta_imdb(m.imdb_rating.as_deref()) {
            score += (imdb * 12.0) as i64;
        }
        if m.poster.is_some() {
            score += 30;
        }
        if m.background.is_some() {
            score += 10;
        }
        // Slight preference for earlier upstream rank (Cinemeta primary order)
        score -= (orig_idx.min(120) as i64) * 2;
        score
    };

    deduped.sort_by(|(ia, a), (ib, b)| {
        score_item(*ib, b)
            .cmp(&score_item(*ia, a))
            .then_with(|| ia.cmp(ib))
    });
    deduped.into_iter().map(|(_, m)| m).collect()
}

impl MetaSummary {
    /// Converts a summary into a lightweight `MetaDetail` fallback when full meta fetch fails.
    pub fn to_fallback_detail(&self) -> MetaDetail {
        MetaDetail {
            id: self.id.clone(),
            media_type: self.media_type.clone(),
            name: self.name.clone(),
            poster: self.poster.clone(),
            background: self.background.clone(),
            logo: self.logo.clone().or_else(|| metahub_logo_url(&self.id)),
            description: self.description.clone(),
            release_info: self.release_info.clone(),
            year: self.release_info.clone(),
            runtime: self.runtime.clone(),
            imdb_rating: self.imdb_rating.clone(),
            genres: self.genres.clone(),
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id: None,
            trailers: Vec::new(),
            awards: None,
            country: None,
        }
    }
}

fn normalize_detail_trailers(detail: &mut MetaDetail) {
    if detail.trailers.is_empty() {
        if let Some(ref yt) = detail.trailer_yt_id {
            let trimmed = yt.trim();
            if !trimmed.is_empty() {
                detail.trailers.push(TrailerInfo {
                    source: trimmed.to_string(),
                    title: None,
                    trailer_type: default_trailer_type(),
                });
            }
        }
    } else if detail.trailer_yt_id.is_none() {
        detail.trailer_yt_id = detail.trailers.first().map(|t| t.source.clone());
    }
}

const META_DETAIL_MEM_CACHE_MAX: usize = 128;

static GLOBAL_CATALOG_CACHE: OnceLock<RwLock<CatalogCache>> = OnceLock::new();
static META_DETAIL_MEM_CACHE: OnceLock<parking_lot::Mutex<MetaDetailMemCache>> = OnceLock::new();

fn global_catalog_cache() -> &'static RwLock<CatalogCache> {
    GLOBAL_CATALOG_CACHE.get_or_init(|| RwLock::new(CatalogCache::load()))
}

fn seed_catalog_cache_slot(slot: &OnceLock<RwLock<CatalogCache>>, cache: CatalogCache) -> bool {
    match slot.set(RwLock::new(cache)) {
        Ok(()) => true,
        Err(rejected) => {
            let replacement = rejected.into_inner();
            if let Some(lock) = slot.get() {
                *lock.write() = replacement;
            }
            false
        }
    }
}

/// Seeds the process-wide `CatalogCache` from already-loaded startup data (e.g. `PreloadedStartupData`)
/// so `catalog_cache.json` is never read and parsed from disk twice at startup.
///
/// If the in-memory `MetaDetail` cache was already initialized, re-hydrates it from `cache`
/// preserving per-entry freshness timestamps.
pub fn seed_global_catalog_cache(cache: CatalogCache) {
    let _ = seed_catalog_cache_slot(&GLOBAL_CATALOG_CACHE, cache);
    if let Some(mem) = META_DETAIL_MEM_CACHE.get() {
        let disk = global_catalog_cache().read();
        let mut guard = mem.lock();
        hydrate_meta_detail_mem_cache_from_catalog(&mut guard, &disk);
    }
}

fn meta_detail_ttl(media_type: &str) -> chrono::Duration {
    if media_type.eq_ignore_ascii_case("series") {
        chrono::Duration::seconds(META_DETAIL_SERIES_TTL_SECS)
    } else {
        chrono::Duration::seconds(META_DETAIL_MOVIE_TTL_SECS)
    }
}

fn is_cached_at_stale(
    media_type: &str,
    cached_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> bool {
    let Some(ts) = cached_at else {
        return true;
    };
    now.signed_duration_since(ts) >= meta_detail_ttl(media_type)
}

static CATALOG_CACHE_WRITE_GEN: AtomicU64 = AtomicU64::new(0);
static CATALOG_CACHE_WRITER_ACTIVE: AtomicBool = AtomicBool::new(false);

fn spawn_stremio_bg_blocking<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(f);
    } else {
        crate::tokio_runtime().spawn_blocking(f);
    }
}

fn schedule_catalog_cache_disk_save() {
    CATALOG_CACHE_WRITE_GEN.fetch_add(1, Ordering::SeqCst);
    if CATALOG_CACHE_WRITER_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    spawn_stremio_bg_blocking(|| loop {
        std::thread::sleep(Duration::from_millis(CATALOG_CACHE_DISK_DEBOUNCE_MS));
        let observed_gen = CATALOG_CACHE_WRITE_GEN.load(Ordering::Acquire);
        let snapshot = global_catalog_cache().read().clone();
        let _ = snapshot.save();

        if CATALOG_CACHE_WRITE_GEN.load(Ordering::Acquire) == observed_gen {
            CATALOG_CACHE_WRITER_ACTIVE.store(false, Ordering::Release);
            if CATALOG_CACHE_WRITE_GEN.load(Ordering::Acquire) == observed_gen
                || CATALOG_CACHE_WRITER_ACTIVE
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                break;
            }
        }
    });
}

#[derive(Debug, Clone)]
struct MetaDetailMemEntry {
    detail: MetaDetail,
    cached_at: Option<DateTime<Utc>>,
    last_access_tick: u64,
}

#[derive(Debug, Default)]
struct MetaDetailMemCache {
    entries: HashMap<String, MetaDetailMemEntry>,
    tick: u64,
}

impl MetaDetailMemCache {
    fn next_tick(&mut self) -> u64 {
        self.tick = self.tick.wrapping_add(1);
        self.tick
    }

    fn insert_with_timestamp(
        &mut self,
        key: String,
        detail: MetaDetail,
        cached_at: Option<DateTime<Utc>>,
    ) {
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= META_DETAIL_MEM_CACHE_MAX {
                let Some(lru_key) = self
                    .entries
                    .iter()
                    .min_by(|(ka, va), (kb, vb)| {
                        va.last_access_tick
                            .cmp(&vb.last_access_tick)
                            .then_with(|| {
                                let ta = va.cached_at.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
                                let tb = vb.cached_at.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
                                ta.cmp(&tb)
                            })
                            .then_with(|| ka.cmp(kb))
                    })
                    .map(|(k, _)| k.clone())
                else {
                    break;
                };
                self.entries.remove(&lru_key);
            }
        }
        let tick = self.next_tick();
        self.entries.insert(
            key,
            MetaDetailMemEntry {
                detail,
                cached_at,
                last_access_tick: tick,
            },
        );
    }

    fn get_and_touch(&mut self, key: &str) -> Option<MetaDetail> {
        if !self.entries.contains_key(key) {
            return None;
        }
        let tick = self.next_tick();
        let entry = self.entries.get_mut(key)?;
        entry.last_access_tick = tick;
        Some(entry.detail.clone())
    }

    fn is_stale_at(&self, media_type: &str, key: &str, now: DateTime<Utc>) -> bool {
        let Some(entry) = self.entries.get(key) else {
            return true;
        };
        is_cached_at_stale(media_type, entry.cached_at, now)
    }
}

fn hydrate_meta_detail_mem_cache_from_catalog(mem: &mut MetaDetailMemCache, disk: &CatalogCache) {
    mem.entries.clear();
    mem.tick = 0;

    if let Some(ref bundle) = disk.home_bundle {
        if let Some(ref hero) = bundle.hero {
            let mut h = hero.clone();
            normalize_detail_trailers(&mut h);
            let key = meta_detail_cache_key(&h.media_type, &h.id);
            let ts = disk.detail_cached_at.get(&key).copied();
            mem.insert_with_timestamp(key, h, ts);
        }
        for slide in &bundle.hero_slides {
            let mut s = slide.clone();
            normalize_detail_trailers(&mut s);
            let key = meta_detail_cache_key(&s.media_type, &s.id);
            let ts = disk.detail_cached_at.get(&key).copied();
            mem.insert_with_timestamp(key, s, ts);
        }
    }

    let mut disk_entries: Vec<(&String, &MetaDetail, Option<DateTime<Utc>>)> = disk
        .details
        .iter()
        .map(|(k, v)| (k, v, disk.detail_cached_at.get(k).copied()))
        .collect();
    // Hydrate oldest first so newer entries receive higher LRU ticks.
    disk_entries.sort_by(|a, b| {
        let ta = a.2.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
        let tb = b.2.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
        ta.cmp(&tb).then_with(|| a.0.cmp(b.0))
    });

    for (k, v, ts) in disk_entries {
        let mut d = v.clone();
        normalize_detail_trailers(&mut d);
        mem.insert_with_timestamp(k.clone(), d, ts);
    }
}

fn meta_detail_mem_cache() -> &'static parking_lot::Mutex<MetaDetailMemCache> {
    META_DETAIL_MEM_CACHE.get_or_init(|| {
        // Hydrate ONCE from disk-backed CatalogCache so `cached_meta_detail()` is strictly
        // O(1) RAM-only (0ms, zero UI-thread disk I/O on misses!).
        let mut mem = MetaDetailMemCache::default();
        let disk = global_catalog_cache().read();
        hydrate_meta_detail_mem_cache_from_catalog(&mut mem, &disk);
        parking_lot::Mutex::new(mem)
    })
}

fn meta_detail_cache_key(media_type: &str, id: &str) -> String {
    let mt = if media_type.eq_ignore_ascii_case("series") {
        "series"
    } else {
        "movie"
    };
    format!("{mt}:{}", id.trim())
}

fn put_meta_detail_mem_cache_at(mut detail: MetaDetail, cached_at: Option<DateTime<Utc>>) {
    normalize_detail_trailers(&mut detail);
    let key = meta_detail_cache_key(&detail.media_type, &detail.id);
    meta_detail_mem_cache()
        .lock()
        .insert_with_timestamp(key, detail, cached_at);
}

fn put_meta_detail_mem_cache(detail: MetaDetail) {
    put_meta_detail_mem_cache_at(detail, Some(Utc::now()));
}

fn get_meta_detail_mem_cache(media_type: &str, id: &str) -> Option<MetaDetail> {
    let key = meta_detail_cache_key(media_type, id);
    meta_detail_mem_cache().lock().get_and_touch(&key)
}

/// Returns `true` when the cached `MetaDetail` for `(media_type, id)` is absent, lacks a
/// per-entry timestamp (legacy disk cache), or has exceeded its freshness TTL
/// (`2 hours` for `series`, `24 hours` for `movie`).
///
/// Note: `StremioClient::cached_meta_detail` still returns stale entries for instant `0ms` UI
/// hydration while callers / `fetch_meta_detail_fast` refresh them from network.
pub fn is_meta_detail_stale(media_type: &str, id: &str) -> bool {
    let key = meta_detail_cache_key(media_type, id);
    meta_detail_mem_cache()
        .lock()
        .is_stale_at(media_type, &key, Utc::now())
}

fn fresh_cached_meta_detail_for_fast(media_type: &str, id: &str) -> Option<MetaDetail> {
    if is_meta_detail_stale(media_type, id) {
        return None;
    }
    let cached = get_meta_detail_mem_cache(media_type, id)?;
    has_rich_preview_metadata(&cached).then_some(cached)
}

fn has_rich_preview_metadata(detail: &MetaDetail) -> bool {
    detail.description.is_some()
        || !detail.cast.is_empty()
        || !detail.director.is_empty()
        || !detail.episodes.is_empty()
        || !detail.trailers.is_empty()
}

/// Clears the process-wide in-memory `MetaDetail` fast preview cache (primarily for tests).
pub fn clear_meta_detail_mem_cache() {
    let mut guard = meta_detail_mem_cache().lock();
    guard.entries.clear();
    guard.tick = 0;
}

/// Persistent local Cinemeta catalog & detail cache (`%APPDATA%\aether-gpui\catalog_cache.json`)
/// ensuring instant resilient startup even when upstream Cloudflare edges are congested.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CatalogCache {
    #[serde(default)]
    pub home_bundle: Option<HomeCatalogBundle>,
    #[serde(default)]
    pub details: HashMap<String, MetaDetail>,
    #[serde(default)]
    pub detail_cached_at: HashMap<String, DateTime<Utc>>,
    #[serde(default = "Utc::now")]
    pub updated_at: DateTime<Utc>,
    #[serde(skip)]
    detail_access_ticks: HashMap<String, u64>,
    #[serde(skip)]
    detail_last_used: HashMap<String, (DateTime<Utc>, u64)>,
    #[serde(skip)]
    access_tick_seq: u64,
}

impl CatalogCache {
    pub fn load() -> Self {
        Self::load_from(&catalog_cache_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str::<CatalogCache>(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&catalog_cache_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string(self)?;
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp);
        fs::write(path, json)?;
        Ok(())
    }

    pub fn put_detail(&mut self, detail: MetaDetail) {
        self.put_detail_at(detail, Utc::now());
    }

    /// Stores `detail` with an explicit freshness timestamp and enforces `CATALOG_CACHE_MAX_DETAILS`
    /// using true oldest-entry / LRU eviction (never arbitrary HashMap key order).
    pub fn put_detail_at(&mut self, mut detail: MetaDetail, cached_at: DateTime<Utc>) {
        normalize_detail_trailers(&mut detail);
        let key = meta_detail_cache_key(&detail.media_type, &detail.id);
        if !self.details.contains_key(&key) {
            while self.details.len() >= CATALOG_CACHE_MAX_DETAILS {
                let Some(evict_key) = self
                    .details
                    .keys()
                    .min_by(|ka, kb| {
                        let rec_a = self.detail_last_used.get(*ka).copied().unwrap_or_else(|| {
                            (
                                self.detail_cached_at
                                    .get(*ka)
                                    .copied()
                                    .unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
                                self.detail_access_ticks.get(*ka).copied().unwrap_or(0),
                            )
                        });
                        let rec_b = self.detail_last_used.get(*kb).copied().unwrap_or_else(|| {
                            (
                                self.detail_cached_at
                                    .get(*kb)
                                    .copied()
                                    .unwrap_or(DateTime::<Utc>::UNIX_EPOCH),
                                self.detail_access_ticks.get(*kb).copied().unwrap_or(0),
                            )
                        });
                        rec_a.cmp(&rec_b).then_with(|| ka.cmp(kb))
                    })
                    .cloned()
                else {
                    break;
                };
                self.details.remove(&evict_key);
                self.detail_cached_at.remove(&evict_key);
                self.detail_access_ticks.remove(&evict_key);
                self.detail_last_used.remove(&evict_key);
            }
        }
        self.access_tick_seq = self.access_tick_seq.wrapping_add(1);
        let tick = self.access_tick_seq;
        self.details.insert(key.clone(), detail);
        self.detail_cached_at.insert(key.clone(), cached_at);
        self.detail_access_ticks.insert(key.clone(), tick);
        self.detail_last_used.remove(&key);
        self.updated_at = Utc::now();
    }

    /// Marks an existing cached entry as recently used for LRU eviction without resetting its
    /// network freshness timestamp (`detail_cached_at`).
    pub fn touch_detail(&mut self, media_type: &str, id: &str) {
        let key = meta_detail_cache_key(media_type, id);
        if self.details.contains_key(&key) {
            self.access_tick_seq = self.access_tick_seq.wrapping_add(1);
            let tick = self.access_tick_seq;
            self.detail_last_used.insert(key, (Utc::now(), tick));
        }
    }

    pub fn detail_cached_at(&self, media_type: &str, id: &str) -> Option<DateTime<Utc>> {
        let key = meta_detail_cache_key(media_type, id);
        self.detail_cached_at.get(&key).copied()
    }

    pub fn is_detail_stale(&self, media_type: &str, id: &str) -> bool {
        self.is_detail_stale_at(media_type, id, Utc::now())
    }

    pub fn is_detail_stale_at(&self, media_type: &str, id: &str, now: DateTime<Utc>) -> bool {
        let key = meta_detail_cache_key(media_type, id);
        if !self.details.contains_key(&key) {
            return true;
        }
        is_cached_at_stale(media_type, self.detail_cached_at.get(&key).copied(), now)
    }

    pub fn get_detail(&self, media_type: &str, id: &str) -> Option<MetaDetail> {
        let key = meta_detail_cache_key(media_type, id);
        if let Some(mut found) = self.details.get(&key).cloned() {
            normalize_detail_trailers(&mut found);
            return Some(found);
        }
        let clean_id = id.trim();
        if let Some(ref bundle) = self.home_bundle {
            for slide in &bundle.hero_slides {
                if slide.id.eq_ignore_ascii_case(clean_id)
                    && slide.media_type.eq_ignore_ascii_case(media_type)
                {
                    let mut found = slide.clone();
                    normalize_detail_trailers(&mut found);
                    return Some(found);
                }
            }
            if let Some(ref hero) = bundle.hero {
                if hero.id.eq_ignore_ascii_case(clean_id)
                    && hero.media_type.eq_ignore_ascii_case(media_type)
                {
                    let mut found = hero.clone();
                    normalize_detail_trailers(&mut found);
                    return Some(found);
                }
            }
        }
        None
    }
}

fn build_home_new_releases_query(media_type: &str) -> super::discover::AdvancedDiscoverQuery {
    let is_series = media_type.eq_ignore_ascii_case("series");
    super::discover::AdvancedDiscoverQuery {
        media_type: if is_series { "series" } else { "movie" }.to_string(),
        genre: None,
        extra_genres: Vec::new(),
        theme: None,
        custom_keyword: None,
        year_range: DiscoverYearRange::Recent2025_2026,
        min_imdb: None,
        min_votes_override: Some(if is_series { 500 } else { 1_000 }),
        sort: DiscoverSort::NewestDesc,
        after_cursor: None,
        limit: 30,
    }
}

fn is_future_release_date(release_info: Option<&str>, today: NaiveDate) -> bool {
    let Some(raw) = release_info.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if let Some(date_prefix) = raw.get(..10) {
        if let Ok(exact_date) = NaiveDate::parse_from_str(date_prefix, "%Y-%m-%d") {
            return exact_date > today;
        }
    }
    if let Some(year) = parse_meta_year(Some(raw)) {
        return (year as i32) > today.year();
    }
    false
}

/// Filters out unreleased future titles from Cinemeta `year` (or legacy cached) "Yeni Çıkanlar" lists:
/// - Drops anything with a release date/year after `today`.
/// - Drops current-year or undated titles with no IMDb rating yet (typical of upcoming unreleased
///   films with 0 streams like Dec 2026 blockbusters).
fn filter_released_new_releases(items: Vec<MetaSummary>, today: NaiveDate) -> Vec<MetaSummary> {
    let cur_year = today.year() as u32;
    items
        .into_iter()
        .filter(|item| {
            if is_future_release_date(item.release_info.as_deref(), today) {
                return false;
            }
            let has_rating = parse_meta_imdb(item.imdb_rating.as_deref()).is_some();
            match parse_meta_year(item.release_info.as_deref()) {
                Some(y) if y >= cur_year => has_rating,
                Some(_) => true,
                None => has_rating,
            }
        })
        .collect()
}

// ============================================================================
// STREAM AGGREGATOR & ADDON HEALTH MODELS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamTarget {
    DirectUrl(String),
    Torrent {
        info_hash: String,
        file_idx: Option<u32>,
        sources: Vec<String>,
        filename: Option<String>,
    },
    ExternalUrl(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct RawAddonStream {
    pub addon_id: String,
    pub addon_name: String,
    pub name: String,
    pub title: String,
    pub description: String,
    pub url: Option<String>,
    pub external_url: Option<String>,
    pub info_hash: Option<String>,
    pub file_idx: Option<u32>,
    #[serde(default)]
    pub sources: Vec<String>,
    pub filename: Option<String>,
    pub binge_group: Option<String>,
    pub video_size: Option<u64>,
    #[serde(default)]
    pub request_headers: BTreeMap<String, String>,
    #[serde(default)]
    pub is_external_hint: bool,
}

impl RawAddonStream {
    pub fn combined_text(&self) -> String {
        let mut parts = Vec::new();
        if !self.addon_name.trim().is_empty() {
            parts.push(self.addon_name.trim());
        }
        if !self.name.trim().is_empty() {
            parts.push(self.name.trim());
        }
        if !self.title.trim().is_empty() && self.title.trim() != self.description.trim() {
            parts.push(self.title.trim());
        }
        if !self.description.trim().is_empty() {
            parts.push(self.description.trim());
        }
        if let Some(ref fn_name) = self.filename {
            let trimmed = fn_name.trim();
            if !trimmed.is_empty()
                && !self.description.contains(trimmed)
                && !self.title.contains(trimmed)
            {
                parts.push(trimmed);
            }
        }
        parts.join("\n")
    }

    pub fn playable_target(&self) -> Option<StreamTarget> {
        if let Some(ref u) = self.url {
            let trimmed = u.trim();
            if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                return Some(StreamTarget::DirectUrl(trimmed.to_string()));
            }
        }
        if let Some(ref hash) = self.info_hash {
            let clean = hash.trim().to_ascii_lowercase();
            if !clean.is_empty() {
                return Some(StreamTarget::Torrent {
                    info_hash: clean,
                    file_idx: self.file_idx,
                    sources: self.sources.clone(),
                    filename: self.filename.clone(),
                });
            }
        }
        if let Some(ref ext) = self.external_url {
            let trimmed = ext.trim();
            if !trimmed.is_empty() {
                return Some(StreamTarget::ExternalUrl(trimmed.to_string()));
            }
        }
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonQueryStatus {
    pub addon_id: String,
    pub addon_name: String,
    pub ok: bool,
    pub stream_count: usize,
    pub latency_ms: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct AddonStreamFetchReport {
    pub streams: Vec<RawAddonStream>,
    pub addon_results: Vec<AddonQueryStatus>,
    pub skipped_debrid_addons: usize,
    pub tier0_complete: bool,
}

impl AddonStreamFetchReport {
    pub fn responded_count(&self) -> usize {
        self.addon_results.len()
    }

    pub fn ok_addon_count(&self) -> usize {
        self.addon_results.iter().filter(|r| r.ok).count()
    }

    pub fn skipped_circuit_count(&self) -> usize {
        self.addon_results
            .iter()
            .filter(|r| {
                !r.ok
                    && r.error.as_deref().is_some_and(|e| {
                        e == CIRCUIT_BREAKER_SKIP_REASON
                            || e == CIRCUIT_BREAKER_SKIP_REASON_HARD
                            || e.starts_with("Devre kesici:")
                    })
            })
            .count()
    }
}

// ============================================================================
// DEAD-ADDON CIRCUIT BREAKER (`FailedAddonTracker`)
// ============================================================================

/// Returns `true` when `url` points to a legacy `*.herokuapp.com` host (excluded from Tier 0
/// and subject to 1-strike 30-minute circuit trip on HTTP 404/503).
pub fn is_heroku_addon_url(url: &str) -> bool {
    url.to_ascii_lowercase().contains("herokuapp.com")
}

/// Detects DNS / NXDOMAIN / host-resolution errors across Windows and Unix error strings.
pub fn is_dns_error_text(err_text: &str) -> bool {
    let lower = err_text.to_ascii_lowercase();
    lower.contains("dns error")
        || lower.contains("failed to lookup")
        || lower.contains("nxdomain")
        || lower.contains("no such host")
        || lower.contains("name or service not known")
        || lower.contains("nodename nor servname")
        || lower.contains("getaddrinfo")
        || lower.contains("could not resolve host")
}

/// Detects HTML error / deprecation pages (`<!doctype ...` / `<html ...`, case-insensitive)
/// returned where JSON was expected.
pub fn is_html_error_body(body: &str) -> bool {
    let trimmed = body.trim_start();
    let prefix: String = trimmed
        .chars()
        .take(32)
        .collect::<String>()
        .to_ascii_lowercase();
    prefix.starts_with("<!doctype") || prefix.starts_with("<html")
}

/// Pure classifier for stream/catalog addon HTTP responses feeding the smarter circuit breaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddonFailureKind {
    /// 1-strike immediate 30-minute cooldown (DNS failure, HTML error body, or Heroku 404/503).
    HardImmediate,
    /// 2-strike 10-minute cooldown (5xx, timeout, connection reset, malformed non-HTML JSON).
    Transient,
    /// Responsive empty or non-Heroku 404 (tracks `consecutive_empty_or_404`, demotes to Tier 3 after 3).
    EmptyOr404,
}

#[derive(Debug, Clone)]
struct AddonCircuitEntry {
    consecutive_failures: u32,
    consecutive_empty_or_404: u32,
    cooldown_until: Option<Instant>,
    last_error: Option<String>,
    hard_trip: bool,
}

/// Thread-safe Dead-Addon Circuit Breaker:
/// - **1-strike (30-min cooldown)**: DNS failure, HTML body (`<!doctype`/`<html`), or
///   `*.herokuapp.com` returning HTTP 404/503.
/// - **2-strike (10-min cooldown)**: HTTP 5xx, timeout, connection reset, malformed JSON.
/// - **Demotion (`consecutive_empty_or_404 >= 3`)**: demotes dead/unconfigured empty/404 addons
///   out of Tier 0/1 to Tier 3 so Wave-0 stays ultra-fast.
/// Call [`reset_addon_circuit_breaker`] on manual `Yenile` to force-retry all addons.
#[derive(Debug, Clone)]
pub struct FailedAddonTracker {
    entries: HashMap<String, AddonCircuitEntry>,
    failure_threshold: u32,
    cooldown: Duration,
    hard_cooldown: Duration,
    empty_demote_threshold: u32,
}

impl Default for FailedAddonTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl FailedAddonTracker {
    pub fn new() -> Self {
        Self::with_policies(
            ADDON_CIRCUIT_FAILURE_THRESHOLD,
            Duration::from_secs(ADDON_CIRCUIT_COOLDOWN_SECS),
            Duration::from_secs(ADDON_CIRCUIT_HARD_COOLDOWN_SECS),
            ADDON_EMPTY_DEMOTE_THRESHOLD,
        )
    }

    pub fn with_policy(failure_threshold: u32, cooldown: Duration) -> Self {
        Self::with_policies(
            failure_threshold,
            cooldown,
            Duration::from_secs(ADDON_CIRCUIT_HARD_COOLDOWN_SECS),
            ADDON_EMPTY_DEMOTE_THRESHOLD,
        )
    }

    pub fn with_policies(
        failure_threshold: u32,
        cooldown: Duration,
        hard_cooldown: Duration,
        empty_demote_threshold: u32,
    ) -> Self {
        Self {
            entries: HashMap::new(),
            failure_threshold: failure_threshold.max(1),
            cooldown,
            hard_cooldown,
            empty_demote_threshold: empty_demote_threshold.max(1),
        }
    }

    pub fn normalize_key(addon_url_or_id: &str) -> String {
        addon_url_or_id
            .trim()
            .trim_end_matches('/')
            .to_ascii_lowercase()
    }

    pub fn key_for_addon(addon: &InstalledAddon) -> String {
        let base = addon.base_url();
        if !base.is_empty() {
            Self::normalize_key(&base)
        } else {
            Self::normalize_key(&addon.id)
        }
    }

    /// Returns `true` when the addon is currently inside its active cooldown window.
    pub fn is_open(&self, key: &str) -> bool {
        let norm = Self::normalize_key(key);
        let Some(entry) = self.entries.get(&norm) else {
            return false;
        };
        entry
            .cooldown_until
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }

    /// Returns `true` when the addon is currently in an active 1-strike 30-minute hard cooldown.
    pub fn is_hard_open(&self, key: &str) -> bool {
        let norm = Self::normalize_key(key);
        let Some(entry) = self.entries.get(&norm) else {
            return false;
        };
        entry.hard_trip
            && entry
                .cooldown_until
                .map(|until| Instant::now() < until)
                .unwrap_or(false)
    }

    pub fn consecutive_failures(&self, key: &str) -> u32 {
        let norm = Self::normalize_key(key);
        self.entries
            .get(&norm)
            .map(|e| e.consecutive_failures)
            .unwrap_or(0)
    }

    pub fn consecutive_empty_or_404(&self, key: &str) -> u32 {
        let norm = Self::normalize_key(key);
        self.entries
            .get(&norm)
            .map(|e| e.consecutive_empty_or_404)
            .unwrap_or(0)
    }

    /// Returns `true` when `key` has returned `>= empty_demote_threshold` (default 3) consecutive
    /// empty or 404 responses and should be demoted out of Tier 0/1 to Tier 3.
    pub fn is_demoted(&self, key: &str) -> bool {
        self.consecutive_empty_or_404(key) >= self.empty_demote_threshold
    }

    pub fn remaining_cooldown_secs(&self, key: &str) -> Option<u64> {
        let norm = Self::normalize_key(key);
        let until = self.entries.get(&norm)?.cooldown_until?;
        let now = Instant::now();
        if now < until {
            Some(until.duration_since(now).as_secs().max(1))
        } else {
            None
        }
    }

    pub fn record_success(&mut self, key: &str) {
        let norm = Self::normalize_key(key);
        self.entries.remove(&norm);
    }

    /// Records a 1-strike hard failure (DNS NXDOMAIN, HTML error body, or `*.herokuapp.com` 404/503)
    /// and immediately opens a 30-minute cooldown circuit.
    pub fn record_hard_failure(&mut self, key: &str, err: Option<String>) -> bool {
        let norm = Self::normalize_key(key);
        let now = Instant::now();
        let entry = self.entries.entry(norm).or_insert(AddonCircuitEntry {
            consecutive_failures: 0,
            consecutive_empty_or_404: 0,
            cooldown_until: None,
            last_error: None,
            hard_trip: false,
        });
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_error = err;
        entry.hard_trip = true;
        entry.cooldown_until = Some(now + self.hard_cooldown);
        true
    }

    /// Records a transport/timeout/5xx failure for `key` (2-strike, 10-minute cooldown).
    /// Returns `true` when the failure trips (or keeps open) the cooldown circuit.
    pub fn record_failure(&mut self, key: &str, err: Option<String>) -> bool {
        let norm = Self::normalize_key(key);
        let now = Instant::now();
        let entry = self.entries.entry(norm).or_insert(AddonCircuitEntry {
            consecutive_failures: 0,
            consecutive_empty_or_404: 0,
            cooldown_until: None,
            last_error: None,
            hard_trip: false,
        });
        // If a previous cooldown elapsed and this probe failed again, keep escalating cleanly
        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.last_error = err;
        if entry.consecutive_failures >= self.failure_threshold {
            entry.hard_trip = false;
            entry.cooldown_until = Some(now + self.cooldown);
            true
        } else {
            false
        }
    }

    /// Records a responsive empty stream array or non-Heroku HTTP 404 lookup.
    /// Does NOT open the cooldown circuit; after `empty_demote_threshold` (default 3) consecutive
    /// empty/404 lookups, returns `true` and marks the addon as demoted to Tier 3.
    pub fn record_empty_or_404(&mut self, key: &str) -> bool {
        let norm = Self::normalize_key(key);
        let entry = self.entries.entry(norm).or_insert(AddonCircuitEntry {
            consecutive_failures: 0,
            consecutive_empty_or_404: 0,
            cooldown_until: None,
            last_error: None,
            hard_trip: false,
        });
        entry.consecutive_failures = 0;
        entry.cooldown_until = None;
        entry.hard_trip = false;
        entry.consecutive_empty_or_404 = entry.consecutive_empty_or_404.saturating_add(1);
        entry.consecutive_empty_or_404 >= self.empty_demote_threshold
    }

    pub fn reset(&mut self) {
        self.entries.clear();
    }

    pub fn open_count(&self) -> usize {
        let now = Instant::now();
        self.entries
            .values()
            .filter(|e| e.cooldown_until.map(|u| now < u).unwrap_or(false))
            .count()
    }
}

/// Process-wide thread-safe Dead-Addon Circuit Breaker.
pub fn global_addon_circuit_breaker() -> &'static RwLock<FailedAddonTracker> {
    static TRACKER: OnceLock<RwLock<FailedAddonTracker>> = OnceLock::new();
    TRACKER.get_or_init(|| RwLock::new(FailedAddonTracker::new()))
}

/// Clears all dead-addon cooldowns so manual `Yenile` clicks can always force-retry every addon.
pub fn reset_addon_circuit_breaker() {
    global_addon_circuit_breaker().write().reset();
}

/// Returns `true` if `addon` is currently cooled down by the global Dead-Addon Circuit Breaker.
pub fn is_addon_circuit_open(addon: &InstalledAddon) -> bool {
    let key = FailedAddonTracker::key_for_addon(addon);
    global_addon_circuit_breaker().read().is_open(&key)
}

/// Returns the number of stream addons currently cooled down in the global circuit breaker.
pub fn open_addon_circuit_count() -> usize {
    global_addon_circuit_breaker().read().open_count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonHealthStatus {
    Healthy,
    Slow,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonHealthCode {
    Ok,
    Slow,
    Timeout,
    NetworkError,
    HttpError,
    InvalidJsonHtml,
    InvalidManifest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddonHealthResult {
    pub addon_id: String,
    pub addon_name: String,
    pub transport_url: String,
    pub status: AddonHealthStatus,
    pub code: AddonHealthCode,
    pub http_status: Option<u16>,
    pub latency_ms: u64,
    pub diagnostic: String,
    pub reason_tr: String,
    pub reason_en: String,
}

impl AddonHealthResult {
    pub fn summary_badge(&self, lang_en: bool) -> String {
        let reason = if lang_en {
            &self.reason_en
        } else {
            &self.reason_tr
        };
        match self.status {
            AddonHealthStatus::Healthy | AddonHealthStatus::Slow => {
                format!("{} ms · {}", self.latency_ms, reason)
            }
            AddonHealthStatus::Error => {
                let err_word = if lang_en { "Error" } else { "Hatalı" };
                format!("{} · {}", reason, err_word)
            }
        }
    }
}

/// Pure manifest health classifier — explicitly detects HTML / Cloudflare / broken JSON
/// (`Env: Failed to fetch`) responses and slow (>1500ms) addons.
pub fn classify_addon_manifest_response(
    addon_id: &str,
    addon_name: &str,
    transport_url: &str,
    http_status: Option<u16>,
    body_text: Option<&str>,
    latency_ms: u64,
    timed_out: bool,
    network_error: Option<&str>,
) -> AddonHealthResult {
    let base = |status: AddonHealthStatus,
                code: AddonHealthCode,
                diagnostic: String,
                reason_tr: &str,
                reason_en: &str| AddonHealthResult {
        addon_id: addon_id.to_string(),
        addon_name: addon_name.to_string(),
        transport_url: transport_url.to_string(),
        status,
        code,
        http_status,
        latency_ms,
        diagnostic,
        reason_tr: reason_tr.to_string(),
        reason_en: reason_en.to_string(),
    };

    if timed_out {
        return base(
            AddonHealthStatus::Error,
            AddonHealthCode::Timeout,
            "Request timed out".to_string(),
            "Zaman Aşımı",
            "Timeout",
        );
    }

    if let Some(err) = network_error {
        return base(
            AddonHealthStatus::Error,
            AddonHealthCode::NetworkError,
            format!("Env: Failed to fetch ({err})"),
            "Bağlantı Hatası",
            "Fetch Failed",
        );
    }

    let status_code = http_status.unwrap_or(500);
    if !(200..400).contains(&status_code) {
        let label = format!("HTTP {status_code}");
        return base(
            AddonHealthStatus::Error,
            AddonHealthCode::HttpError,
            format!("HTTP {status_code} response"),
            &label,
            &label,
        );
    }

    let body = body_text.unwrap_or("").trim();
    let lower_prefix: String = body.chars().take(32).collect::<String>().to_ascii_lowercase();
    let looks_html = lower_prefix.starts_with("<!doctype")
        || lower_prefix.starts_with("<html")
        || lower_prefix.starts_with("<head")
        || lower_prefix.starts_with("<body")
        || lower_prefix.starts_with("<title")
        || lower_prefix.starts_with("<script");

    if body.is_empty() || looks_html {
        return base(
            AddonHealthStatus::Error,
            AddonHealthCode::InvalidJsonHtml,
            "Env: Failed to fetch (HTML/non-JSON response)".to_string(),
            "Bozuk JSON / HTML",
            "Invalid JSON / HTML",
        );
    }

    let parsed: Value = match serde_json::from_str::<Value>(body) {
        Ok(v) if v.is_object() => v,
        Ok(_) => {
            return base(
                AddonHealthStatus::Error,
                AddonHealthCode::InvalidJsonHtml,
                "Env: Failed to fetch (non-object JSON)".to_string(),
                "Bozuk JSON / HTML",
                "Invalid JSON / HTML",
            );
        }
        Err(_) => {
            return base(
                AddonHealthStatus::Error,
                AddonHealthCode::InvalidJsonHtml,
                "Env: Failed to fetch (malformed JSON)".to_string(),
                "Bozuk JSON / HTML",
                "Invalid JSON / HTML",
            );
        }
    };

    let has_id = parsed
        .get("id")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_name = parsed
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);

    if !has_id && !has_name {
        return base(
            AddonHealthStatus::Error,
            AddonHealthCode::InvalidManifest,
            "Missing manifest id/name".to_string(),
            "Geçersiz Manifest",
            "Invalid Manifest",
        );
    }

    if latency_ms >= HEALTH_SLOW_THRESHOLD_MS {
        return base(
            AddonHealthStatus::Slow,
            AddonHealthCode::Slow,
            format!("{latency_ms} ms"),
            "Yavaş",
            "Slow",
        );
    }

    base(
        AddonHealthStatus::Healthy,
        AddonHealthCode::Ok,
        format!("{latency_ms} ms"),
        "Sağlıklı",
        "Healthy",
    )
}

// ============================================================================
// PURE JSON PARSERS (UNIT-TESTABLE WITHOUT NETWORK)
// ============================================================================

fn extract_str(val: &Value, key: &str) -> Option<String> {
    val.get(key).and_then(|v| match v {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn extract_string_vec(val: &Value, key: &str, max_items: usize) -> Vec<String> {
    match val.get(key) {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|item| item.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .take(max_items)
            .collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
        _ => Vec::new(),
    }
}

/// Extracts a human-readable string field and decodes HTML entities.
/// NEVER call this on URLs (`poster`, `background`, `logo`, `thumbnail`, stream/addon URLs).
fn extract_decoded_str(val: &Value, key: &str) -> Option<String> {
    extract_str(val, key).and_then(|s| {
        let decoded = crate::core::translate::decode_html_entities(&s);
        let trimmed = decoded.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

/// Extracts a human-readable string array field and decodes HTML entities on each item.
/// NEVER call this on URL arrays.
fn extract_decoded_string_vec(val: &Value, key: &str, max_items: usize) -> Vec<String> {
    extract_string_vec(val, key, max_items)
        .into_iter()
        .map(|s| crate::core::translate::decode_html_entities(&s).trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn extract_u64(val: &Value, key: &str) -> u64 {
    val.get(key)
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_i64().map(|n| n.max(0) as u64))
                .or_else(|| v.as_f64().filter(|f| f.is_finite()).map(|f| f.max(0.0) as u64))
        })
        .unwrap_or(0)
}

fn extract_bool_or_int_flag(val: &Value, key: &str) -> bool {
    match val.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n
            .as_i64()
            .map(|x| x > 0)
            .or_else(|| n.as_u64().map(|x| x > 0))
            .unwrap_or(false),
        _ => false,
    }
}

fn parse_manifest_catalogs(manifest: &Value) -> Vec<AddonCatalogDef> {
    let Some(arr) = manifest.get("catalogs").and_then(|c| c.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for cat in arr {
        let Some(id) = extract_str(cat, "id") else {
            continue;
        };
        let Some(catalog_type) = extract_str(cat, "type") else {
            continue;
        };
        let name = extract_str(cat, "name").unwrap_or_else(|| id.clone());

        let mut genres = extract_string_vec(cat, "genres", 64);
        let extra_supported = extract_string_vec(cat, "extraSupported", 16);
        let extra_required = extract_string_vec(cat, "extraRequired", 16);

        let mut supports_search = extra_supported
            .iter()
            .any(|s| s.eq_ignore_ascii_case("search"));
        let mut supports_skip = extra_supported
            .iter()
            .any(|s| s.eq_ignore_ascii_case("skip"));
        let mut has_required_extra = !extra_required.is_empty();

        if let Some(Value::Array(extras)) = cat.get("extra") {
            for ex in extras {
                let ex_name = extract_str(ex, "name").unwrap_or_default();
                let is_req = ex
                    .get("isRequired")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if is_req {
                    has_required_extra = true;
                }
                if ex_name.eq_ignore_ascii_case("search") {
                    supports_search = true;
                } else if ex_name.eq_ignore_ascii_case("skip") {
                    supports_skip = true;
                } else if ex_name.eq_ignore_ascii_case("genre") {
                    for opt in extract_string_vec(ex, "options", 128) {
                        if !genres.iter().any(|g| g.eq_ignore_ascii_case(&opt)) {
                            genres.push(opt);
                        }
                    }
                }
            }
        }

        out.push(AddonCatalogDef {
            id,
            catalog_type,
            name,
            genres,
            supports_search,
            supports_skip,
            has_required_extra,
        });
    }
    out
}

pub fn parse_manifest_to_addon(manifest: &Value, transport_url: &str, official: bool) -> Result<InstalledAddon> {
    let norm_url = normalize_manifest_url(transport_url)
        .ok_or_else(|| anyhow!("invalid addon transport URL: {transport_url}"))?;
    let id = extract_str(manifest, "id").unwrap_or_else(|| extract_url_host(&norm_url));
    let name = extract_str(manifest, "name").unwrap_or_else(|| extract_url_host(&norm_url));
    let version = extract_str(manifest, "version").unwrap_or_default();
    let description = extract_str(manifest, "description").unwrap_or_default();
    let logo = extract_str(manifest, "logo");
    let hints = manifest.get("behaviorHints");
    let configuration_required = hints
        .and_then(|h| h.get("configurationRequired"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let configurable = hints
        .and_then(|h| h.get("configurable"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || configuration_required;

    let mut resources = Vec::new();
    if let Some(Value::Array(arr)) = manifest.get("resources") {
        for r in arr {
            if let Some(s) = r.as_str() {
                resources.push(s.to_string());
            } else if let Some(name_str) = r.get("name").and_then(|v| v.as_str()) {
                resources.push(name_str.to_string());
            }
        }
    }

    let types = extract_string_vec(manifest, "types", 16);
    let catalogs = parse_manifest_catalogs(manifest);

    Ok(InstalledAddon {
        id,
        name,
        version,
        description,
        transport_url: norm_url,
        logo,
        resources,
        types,
        catalogs,
        official,
        enabled: true,
        configurable,
        configuration_required,
    })
}

pub fn parse_addon_collection_response(json: &Value) -> Result<Vec<InstalledAddon>> {
    if let Some(err_msg) = json
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(|v| v.as_str())
    {
        return Err(anyhow!("Stremio API error: {err_msg}"));
    }

    let raw_addons = json
        .get("result")
        .and_then(|r| r.get("addons"))
        .and_then(|a| a.as_array())
        .or_else(|| json.get("addons").and_then(|a| a.as_array()))
        .ok_or_else(|| anyhow!("missing addons array in Stremio response"))?;

    let mut seen = HashSet::new();
    let mut addons = Vec::new();
    for item in raw_addons {
        let Some(transport) = item
            .get("transportUrl")
            .and_then(|v| v.as_str())
            .and_then(normalize_manifest_url)
        else {
            continue;
        };
        let dedupe_key = transport.to_ascii_lowercase();
        if !seen.insert(dedupe_key) {
            continue;
        }
        let manifest = item.get("manifest").unwrap_or(item);
        let official = item
            .get("flags")
            .and_then(|f| f.get("official"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if let Ok(addon) = parse_manifest_to_addon(manifest, &transport, official) {
            addons.push(addon);
        }
    }
    Ok(addons)
}

pub fn parse_cloud_library_response(json: &Value) -> Result<Vec<CloudLibraryItem>> {
    if let Some(err_msg) = json
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(|v| v.as_str())
    {
        return Err(anyhow!("Stremio datastore error: {err_msg}"));
    }

    let list = json
        .get("result")
        .and_then(|r| r.as_array())
        .ok_or_else(|| anyhow!("missing result array in datastoreGet response"))?;

    let mut items = Vec::with_capacity(list.len());
    for entry in list {
        let Some(id) = extract_str(entry, "_id").or_else(|| extract_str(entry, "id")) else {
            continue;
        };
        let name = extract_decoded_str(entry, "name").unwrap_or_else(|| id.clone());
        let media_type = extract_str(entry, "type").unwrap_or_else(|| "movie".to_string());
        let poster = extract_str(entry, "poster").or_else(|| metahub_poster_url(&id));
        let poster_shape = extract_str(entry, "posterShape");
        let background = extract_str(entry, "background").or_else(|| metahub_background_url(&id));
        let year = extract_str(entry, "year").or_else(|| extract_str(entry, "releaseInfo"));
        let removed = entry
            .get("removed")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let temp = entry.get("temp").and_then(|v| v.as_bool()).unwrap_or(false);
        // Official stremio-core uses `_ctime` / `_mtime` with leading underscores; accept both forms.
        let ctime = extract_str(entry, "_ctime")
            .or_else(|| extract_str(entry, "ctime"))
            .and_then(|s| parse_rfc3339_utc(&s));
        let mtime = extract_str(entry, "_mtime")
            .or_else(|| extract_str(entry, "mtime"))
            .and_then(|s| parse_rfc3339_utc(&s));

        let st = entry.get("state");
        let state = CloudWatchState {
            last_watched: st
                .and_then(|s| extract_str(s, "lastWatched"))
                .and_then(|raw| parse_rfc3339_utc(&raw)),
            time_offset: st.map(|s| extract_u64(s, "timeOffset")).unwrap_or(0),
            duration: st.map(|s| extract_u64(s, "duration")).unwrap_or(0),
            time_watched: st.map(|s| extract_u64(s, "timeWatched")).unwrap_or(0),
            overall_time_watched: st
                .map(|s| extract_u64(s, "overallTimeWatched"))
                .unwrap_or(0),
            times_watched: st.map(|s| extract_u64(s, "timesWatched") as u32).unwrap_or(0),
            flagged_watched: st
                .map(|s| extract_bool_or_int_flag(s, "flaggedWatched"))
                .unwrap_or(false),
            video_id: st
                .and_then(|s| extract_str(s, "video_id").or_else(|| extract_str(s, "videoId"))),
            watched: st.and_then(|s| extract_str(s, "watched")),
            no_notif: st
                .and_then(|s| s.get("noNotif"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        };
        items.push(CloudLibraryItem {
            id,
            name,
            media_type,
            poster,
            poster_shape,
            background,
            year,
            removed,
            temp,
            ctime,
            mtime,
            state,
        });
    }
    Ok(items)
}

/// Parses `GET https://link.stremio.com/api/v2/create?type=Create` response.
pub fn parse_link_create_response(json: &Value) -> Result<StremioLinkCode> {
    if let Some(err_msg) = json
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(|v| v.as_str())
    {
        return Err(anyhow!("Stremio Link error: {err_msg}"));
    }
    let result = json
        .get("result")
        .ok_or_else(|| anyhow!("missing result in Stremio Link create response"))?;
    let code = extract_str(result, "code")
        .ok_or_else(|| anyhow!("missing code in Stremio Link create response"))?;
    let link = extract_str(result, "link")
        .unwrap_or_else(|| format!("https://link.stremio.com/{code}"));
    let qrcode = extract_str(result, "qrcode");
    Ok(StremioLinkCode { code, link, qrcode })
}

/// Parses `GET https://link.stremio.com/api/v2/read?type=Read&code=<code>` polling response.
/// Per live-verified Stremio Link API v2, error code `101` means waiting for user approval.
pub fn parse_link_poll_response(json: &Value) -> Result<LinkPollStatus> {
    if let Some(auth_key) = json
        .get("result")
        .and_then(|r| extract_str(r, "authKey"))
    {
        return Ok(LinkPollStatus::Authorized { auth_key });
    }
    if let Some(err) = json.get("error") {
        let code = err.get("code").and_then(|v| v.as_i64()).unwrap_or(0);
        let msg = err
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Pending approval")
            .to_string();
        if code == 101 {
            return Ok(LinkPollStatus::Pending);
        }
        return Ok(LinkPollStatus::Expired(msg));
    }
    Ok(LinkPollStatus::Pending)
}

fn extract_clean_username(obj: &Value) -> Option<String> {
    for key in ["fullname", "username", "name"] {
        if let Some(val) = extract_str(obj, key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && !trimmed.contains('@') {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Parses `POST https://api.strem.io/api/getUser` response into `(email, user_id, username)`.
pub fn parse_user_profile_response(
    json: &Value,
) -> Result<(String, Option<String>, Option<String>)> {
    if let Some(err_msg) = json
        .get("error")
        .and_then(|e| e.get("message").or(Some(e)))
        .and_then(|v| v.as_str())
    {
        return Err(anyhow!("Stremio getUser error: {err_msg}"));
    }
    let result = json
        .get("result")
        .ok_or_else(|| anyhow!("missing result in getUser response"))?;
    let user_obj = result.get("user").unwrap_or(result);
    let email = extract_str(user_obj, "email")
        .or_else(|| extract_str(result, "email"))
        .unwrap_or_else(|| "Stremio Hesabı".to_string());
    let user_id = extract_str(user_obj, "_id").or_else(|| extract_str(result, "_id"));
    let username =
        extract_clean_username(user_obj).or_else(|| extract_clean_username(result));
    Ok((email, user_id, username))
}

/// Builds a Stremio Addon Protocol catalog URL with optional `genre` and `skip` extra parameters.
pub fn build_addon_catalog_url(
    addon_base_url: &str,
    media_type: &str,
    catalog_id: &str,
    genre: Option<&str>,
    skip: usize,
) -> String {
    let base = addon_base_url.trim().trim_end_matches('/');
    let mt = urlencoding::encode(media_type.trim());
    let cat = urlencoding::encode(catalog_id.trim());
    let mut extras = Vec::new();
    if let Some(g) = genre.map(str::trim).filter(|s| !s.is_empty()) {
        extras.push(format!("genre={}", urlencoding::encode(g)));
    }
    if skip > 0 {
        extras.push(format!("skip={skip}"));
    }
    if extras.is_empty() {
        format!("{base}/catalog/{mt}/{cat}.json")
    } else {
        format!("{base}/catalog/{mt}/{cat}/{}.json", extras.join("&"))
    }
}

pub fn parse_cinemeta_catalog(json: &Value, default_type: &str) -> Vec<MetaSummary> {
    let Some(metas) = json.get("metas").and_then(|m| m.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(metas.len());
    for m in metas {
        let Some(id) = extract_str(m, "id").or_else(|| extract_str(m, "imdb_id")) else {
            continue;
        };
        let Some(name) = extract_decoded_str(m, "name") else {
            continue;
        };
        let media_type = extract_str(m, "type").unwrap_or_else(|| default_type.to_string());
        let poster = extract_str(m, "poster")
            .map(|u| canonicalize_metahub_url(&u))
            .or_else(|| metahub_poster_url(&id));
        let background = extract_str(m, "background")
            .map(|u| canonicalize_metahub_url(&u))
            .or_else(|| metahub_background_url(&id));
        let logo = extract_str(m, "logo")
            .map(|u| canonicalize_metahub_url(&u))
            .or_else(|| metahub_logo_url(&id));
        let description = extract_decoded_str(m, "description");
        let release_info = extract_str(m, "releaseInfo").or_else(|| extract_str(m, "year"));
        let imdb_rating = extract_str(m, "imdbRating");
        let mut genres = extract_decoded_string_vec(m, "genres", 4);
        if genres.is_empty() {
            genres = extract_decoded_string_vec(m, "genre", 4);
        }
        let runtime = extract_str(m, "runtime");

        out.push(MetaSummary {
            id,
            media_type,
            name,
            poster,
            background,
            logo,
            description,
            release_info,
            imdb_rating,
            genres,
            runtime,
        });
    }
    out
}

pub fn parse_cinemeta_detail(json: &Value, default_type: &str) -> Result<MetaDetail> {
    let m = json
        .get("meta")
        .filter(|v| v.is_object())
        .ok_or_else(|| anyhow!("missing meta object in Cinemeta response"))?;

    let id = extract_str(m, "id")
        .or_else(|| extract_str(m, "imdb_id"))
        .ok_or_else(|| anyhow!("missing meta.id"))?;
    let name = extract_decoded_str(m, "name").unwrap_or_else(|| id.clone());
    let media_type = extract_str(m, "type").unwrap_or_else(|| default_type.to_string());
    let poster = extract_str(m, "poster")
        .map(|u| canonicalize_metahub_url(&u))
        .or_else(|| metahub_poster_url(&id));
    let background = extract_str(m, "background")
        .map(|u| canonicalize_metahub_url(&u))
        .or_else(|| metahub_background_url(&id));
    let logo = extract_str(m, "logo")
        .map(|u| canonicalize_metahub_url(&u))
        .or_else(|| metahub_logo_url(&id));
    let description = extract_decoded_str(m, "description");
    let release_info = extract_str(m, "releaseInfo");
    let year = extract_str(m, "year").or_else(|| release_info.clone());
    let runtime = extract_str(m, "runtime");
    let imdb_rating = extract_str(m, "imdbRating");
    let awards = extract_decoded_str(m, "awards")
        .filter(|s| !s.eq_ignore_ascii_case("n/a"));
    let country = extract_decoded_str(m, "country")
        .filter(|s| !s.eq_ignore_ascii_case("n/a"))
        .or_else(|| {
            let arr = extract_decoded_string_vec(m, "country", 6);
            if arr.is_empty() {
                None
            } else {
                Some(arr.join(", "))
            }
        });
    let mut genres = extract_decoded_string_vec(m, "genres", 6);
    if genres.is_empty() {
        genres = extract_decoded_string_vec(m, "genre", 6);
    }
    let director = extract_decoded_string_vec(m, "director", 4);
    let writer = extract_decoded_string_vec(m, "writer", 4);

    let mut cast = Vec::new();
    if let Some(Value::Array(credits)) = m.get("credits_cast") {
        for c in credits.iter().take(12) {
            if let Some(actor_name) = extract_decoded_str(c, "name") {
                let character = extract_decoded_str(c, "character");
                cast.push(CastMember::from_name(actor_name, character));
            }
        }
    }
    if cast.is_empty() {
        for actor_name in extract_decoded_string_vec(m, "cast", 12) {
            cast.push(CastMember::from_name(actor_name, None));
        }
    }

    let mut episodes = Vec::new();
    let mut season_set = HashSet::new();
    if let Some(Value::Array(videos)) = m.get("videos") {
        for v in videos {
            let season = v
                .get("season")
                .and_then(|n| n.as_u64())
                .unwrap_or(0) as u32;
            let episode = v
                .get("episode")
                .or_else(|| v.get("number"))
                .and_then(|n| n.as_u64())
                .unwrap_or(0) as u32;
            if season == 0 || episode == 0 {
                continue;
            }
            let ep_id = extract_str(v, "id")
                .unwrap_or_else(|| format!("{id}:{season}:{episode}"));
            let title = extract_decoded_str(v, "title")
                .or_else(|| extract_decoded_str(v, "name"))
                .unwrap_or_else(|| format!("Episode {episode}"));
            let thumbnail = extract_str(v, "thumbnail");
            let overview = extract_decoded_str(v, "overview")
                .or_else(|| extract_decoded_str(v, "description"));
            let released = extract_str(v, "released");
            season_set.insert(season);
            episodes.push(EpisodeInfo {
                id: ep_id,
                season,
                episode,
                title,
                thumbnail,
                overview,
                released,
            });
        }
    }
    episodes.sort_by_key(|e| (e.season, e.episode));
    let mut seasons: Vec<u32> = season_set.into_iter().collect();
    seasons.sort_unstable();

    let trailers = parse_cinemeta_trailers(m);
    let trailer_yt_id = trailers.first().map(|t| t.source.clone());

    Ok(MetaDetail {
        id,
        media_type,
        name,
        poster,
        background,
        logo,
        description,
        release_info,
        year,
        runtime,
        imdb_rating,
        genres,
        director,
        writer,
        cast,
        episodes,
        seasons,
        trailer_yt_id,
        trailers,
        awards,
        country,
    })
}

fn clean_trailer_source(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if let Some(host) = parsed.host_str() {
            let h = host.to_ascii_lowercase();
            if h == "youtu.be" || h.ends_with(".youtu.be") {
                if let Some(seg) = parsed.path_segments().and_then(|mut s| s.next()) {
                    let clean = seg.trim();
                    if !clean.is_empty() {
                        return Some(clean.to_string());
                    }
                }
            } else if h == "youtube.com" || h.ends_with(".youtube.com") || h == "youtube-nocookie.com" || h.ends_with(".youtube-nocookie.com") {
                for (k, v) in parsed.query_pairs() {
                    if k == "v" && !v.trim().is_empty() {
                        return Some(v.trim().to_string());
                    }
                }
                let segs: Vec<&str> = parsed
                    .path_segments()
                    .map(|iter| iter.filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                if segs.len() >= 2 && matches!(segs[0], "embed" | "shorts" | "live" | "v") {
                    return Some(segs[1].to_string());
                }
            }
        }
    }
    let stripped = trimmed
        .strip_prefix("yt:")
        .or_else(|| trimmed.strip_prefix("YT:"))
        .unwrap_or(trimmed)
        .trim();
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

/// Parses BOTH `meta.trailers` (`[{ source, type, title? }]`) AND `meta.trailerStreams`
/// (`[{ title, ytId }]`) into a deduplicated, title-enriched list of `TrailerInfo`.
pub fn parse_cinemeta_trailers(meta: &Value) -> Vec<TrailerInfo> {
    let mut stream_entries: Vec<(String, Option<String>)> = Vec::new();
    let mut stream_titles: HashMap<String, String> = HashMap::new();

    if let Some(Value::Array(arr)) = meta.get("trailerStreams") {
        for item in arr {
            let raw_src = extract_str(item, "ytId")
                .or_else(|| extract_str(item, "yt_id"))
                .or_else(|| extract_str(item, "source"))
                .or_else(|| extract_str(item, "url"));
            let Some(source) = raw_src.as_deref().and_then(clean_trailer_source) else {
                continue;
            };
            let title = extract_decoded_str(item, "title")
                .or_else(|| extract_decoded_str(item, "name"));
            if let Some(ref t) = title {
                stream_titles
                    .entry(source.clone())
                    .or_insert_with(|| t.clone());
            }
            stream_entries.push((source, title));
        }
    }

    let mut trailers: Vec<TrailerInfo> = Vec::new();
    let mut seen_idx: HashMap<String, usize> = HashMap::new();

    if let Some(Value::Array(arr)) = meta.get("trailers") {
        for item in arr {
            let raw_src = extract_str(item, "source")
                .or_else(|| extract_str(item, "ytId"))
                .or_else(|| extract_str(item, "yt_id"));
            let Some(source) = raw_src.as_deref().and_then(clean_trailer_source) else {
                continue;
            };
            let trailer_type =
                extract_str(item, "type").unwrap_or_else(default_trailer_type);
            let title = extract_decoded_str(item, "title")
                .or_else(|| extract_decoded_str(item, "name"))
                .or_else(|| stream_titles.get(&source).cloned());

            if let Some(&idx) = seen_idx.get(&source) {
                if trailers[idx].title.is_none() && title.is_some() {
                    trailers[idx].title = title;
                }
            } else {
                seen_idx.insert(source.clone(), trailers.len());
                trailers.push(TrailerInfo {
                    source,
                    title,
                    trailer_type,
                });
            }
        }
    }

    for (source, title) in stream_entries {
        if let Some(&idx) = seen_idx.get(&source) {
            if trailers[idx].title.is_none() && title.is_some() {
                trailers[idx].title = title;
            }
        } else {
            seen_idx.insert(source.clone(), trailers.len());
            trailers.push(TrailerInfo {
                source,
                title,
                trailer_type: default_trailer_type(),
            });
        }
    }

    trailers
}

pub fn parse_addon_streams_response(
    json: &Value,
    addon_id: &str,
    addon_name: &str,
) -> Vec<RawAddonStream> {
    let Some(streams) = json.get("streams").and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(streams.len());
    for s in streams {
        let name = extract_str(s, "name").unwrap_or_default();
        let title = extract_str(s, "title").unwrap_or_default();
        let description = extract_str(s, "description").unwrap_or_else(|| title.clone());
        let url = extract_str(s, "url");
        let external_url = extract_str(s, "externalUrl");
        let info_hash = extract_str(s, "infoHash");
        let file_idx = s
            .get("fileIdx")
            .and_then(|v| v.as_u64())
            .map(|n| n as u32);
        let sources = extract_string_vec(s, "sources", 24);
        let hints = s.get("behaviorHints");
        let filename = hints.and_then(|h| extract_str(h, "filename"));
        let binge_group = hints.and_then(|h| extract_str(h, "bingeGroup"));
        let video_size = hints
            .and_then(|h| h.get("videoSize"))
            .and_then(|v| v.as_u64());
        let mut request_headers = BTreeMap::new();
        if let Some(obj) = hints
            .and_then(|h| h.get("proxyHeaders"))
            .and_then(|p| p.get("request"))
            .and_then(|r| r.as_object())
        {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    request_headers.insert(k.clone(), s.to_string());
                }
            }
        }
        let is_external_hint = external_url.is_some() && url.is_none() && info_hash.is_none();

        out.push(RawAddonStream {
            addon_id: addon_id.to_string(),
            addon_name: addon_name.to_string(),
            name,
            title,
            description,
            url,
            external_url,
            info_hash,
            file_idx,
            sources,
            filename,
            binge_group,
            video_size,
            request_headers,
            is_external_hint,
        });
    }
    out
}

// ============================================================================
// ASYNC HTTP CLIENT (STREMIO CLOUD + CINEMETA V3 + PARALLEL ADDONS)
// ============================================================================

#[derive(Clone)]
pub struct StremioClient {
    http: reqwest::Client,
}

impl Default for StremioClient {
    fn default() -> Self {
        Self::new()
    }
}

const RESILIENT_FALLBACK_STAGGER_MS: u64 = 650;

/// Single shared HTTP/2 + IPv4 pooled client for primary Stremio / Cinemeta / Addon requests.
/// Eliminates throwaway cold-TLS handshake storms across Home, Detail, Addons, and Subtitles.
pub fn shared_stremio_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(12))
            .user_agent(AETHER_HTTP_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Shared pooled HTTP/1.1 + IPv4 fallback client fired only when primary H2 stalls or errors.
fn shared_stremio_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .http1_only()
            .pool_max_idle_per_host(6)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(12))
            .user_agent(AETHER_HTTP_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

async fn resolve_ipv4_addrs_for_url(raw_url: &str) -> Option<(String, Vec<SocketAddr>)> {
    let parsed = url::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?.to_string();
    let port = parsed.port_or_known_default().unwrap_or(443);
    let resolved = tokio::net::lookup_host((host.as_str(), port)).await.ok()?;
    let mut v4_addrs = Vec::new();
    for addr in resolved {
        if addr.is_ipv4() && !v4_addrs.contains(&addr) {
            v4_addrs.push(addr);
            if v4_addrs.len() >= 4 {
                break;
            }
        }
    }
    if v4_addrs.is_empty() {
        None
    } else {
        Some((host, v4_addrs))
    }
}

/// Pooled HTTP/2 primary fetcher with staggered (`+650ms` or immediate-on-error) mirror,
/// HTTP/1.1, and pinned-IPv4 ECMP rescue:
/// - `0ms`: sends `candidate_urls[0]` over the shared warm `pool_max_idle_per_host(12)` H2 pool
///   (zero throwaway client allocations and zero upfront DNS scatter on healthy paths).
/// - If primary stalls past `650ms` or errors early, wakes staggered mirror + pooled HTTP/1.1 +
///   pinned-IPv4 ECMP fallback probes so dropped Cloudflare/ISP edge routes still recover fast.
pub async fn fetch_json_mirrors_resilient(
    candidate_urls: &[String],
    per_probe_timeout_secs: u64,
) -> Result<Value> {
    if candidate_urls.is_empty() {
        return Err(anyhow!("no candidate URLs provided"));
    }

    let timeout = Duration::from_secs(per_probe_timeout_secs.max(1));
    let connect_secs = per_probe_timeout_secs.min(5).max(3);
    let primary_url = candidate_urls[0].clone();
    let extra_mirrors: Vec<String> = candidate_urls[1..].to_vec();
    let primary_failed = Arc::new(tokio::sync::Notify::new());

    let mut probes: Vec<futures::future::BoxFuture<'static, Result<Value>>> = Vec::new();

    // 0ms primary: warm pooled HTTP/2 client
    {
        let u = primary_url.clone();
        let notify = Arc::clone(&primary_failed);
        probes.push(Box::pin(async move {
            let res = async {
                let resp = shared_stremio_http2_client()
                    .get(&u)
                    .timeout(timeout)
                    .send()
                    .await
                    .map_err(|e| anyhow!("pooled H2 GET {u} failed: {e:#}"))?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(anyhow!("HTTP {} from {u}", status.as_u16()));
                }
                let body: Value = resp.json().await?;
                Ok::<Value, anyhow::Error>(body)
            }
            .await;
            if res.is_err() {
                notify.notify_waiters();
            }
            res
        }));
    }

    // Staggered (+650ms or immediate on primary error): secondary mirrors over pooled H2
    for (idx, mirror_url) in extra_mirrors.into_iter().enumerate() {
        let wait = Arc::clone(&primary_failed);
        let extra_delay = (idx as u64) * 120;
        probes.push(Box::pin(async move {
            tokio::select! {
                _ = wait.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS)) => {}
            }
            if extra_delay > 0 {
                tokio::time::sleep(Duration::from_millis(extra_delay)).await;
            }
            let resp = shared_stremio_http2_client()
                .get(&mirror_url)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| anyhow!("pooled H2 mirror GET {mirror_url} failed: {e:#}"))?;
            let status = resp.status();
            if !status.is_success() {
                return Err(anyhow!("HTTP {} from {mirror_url}", status.as_u16()));
            }
            let body: Value = resp.json().await?;
            Ok::<Value, anyhow::Error>(body)
        }));
    }

    // Staggered (+650ms or immediate on primary error): pooled HTTP/1.1 fallback on primary
    {
        let u = primary_url.clone();
        let wait = Arc::clone(&primary_failed);
        probes.push(Box::pin(async move {
            tokio::select! {
                _ = wait.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS)) => {}
            }
            let resp = shared_stremio_http1_client()
                .get(&u)
                .timeout(timeout)
                .send()
                .await
                .map_err(|e| anyhow!("pooled H1 GET {u} failed: {e:#}"))?;
            let status = resp.status();
            if !status.is_success() {
                return Err(anyhow!("HTTP {} from {u}", status.as_u16()));
            }
            let body: Value = resp.json().await?;
            Ok::<Value, anyhow::Error>(body)
        }));
    }

    // Staggered ECMP IPv4 rescue (ONLY resolves DNS & spawns pinned clients if primary+H1 stall)
    {
        let u = primary_url;
        let wait = Arc::clone(&primary_failed);
        probes.push(Box::pin(async move {
            tokio::select! {
                _ = wait.notified() => {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS + 200)) => {}
            }
            let Some((host, v4_addrs)) = resolve_ipv4_addrs_for_url(&u).await else {
                return Err(anyhow!("ECMP IPv4 fallback skipped: no IPv4 records for {u}"));
            };
            let ecmp_probes: Vec<_> = v4_addrs
                .into_iter()
                .enumerate()
                .map(|(ip_idx, addr)| {
                    let target = u.clone();
                    let host_c = host.clone();
                    Box::pin(async move {
                        if ip_idx > 0 {
                            tokio::time::sleep(Duration::from_millis((ip_idx as u64) * 40)).await;
                        }
                        let client = reqwest::Client::builder()
                            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
                            .http1_only()
                            .pool_max_idle_per_host(0)
                            .tcp_nodelay(true)
                            .gzip(true)
                            .connect_timeout(Duration::from_secs(connect_secs))
                            .timeout(timeout)
                            .user_agent(AETHER_HTTP_USER_AGENT)
                            .resolve(&host_c, addr)
                            .build()?;
                        let resp = client
                            .get(&target)
                            .send()
                            .await
                            .map_err(|e| anyhow!("ECMP GET {target} ({addr}) failed: {e:#}"))?;
                        let status = resp.status();
                        if !status.is_success() {
                            return Err(anyhow!("HTTP {} from {target}", status.as_u16()));
                        }
                        let body: Value = resp.json().await?;
                        Ok::<Value, anyhow::Error>(body)
                    })
                })
                .collect();
            match select_ok(ecmp_probes).await {
                Ok((val, _)) => Ok(val),
                Err(err) => Err(err),
            }
        }));
    }

    match select_ok(probes).await {
        Ok((val, _remaining)) => Ok(val),
        Err(last_err) => Err(anyhow!("all endpoints failed: {last_err}")),
    }
}

/// Fetches a single JSON endpoint via the shared pooled HTTP/2 client with staggered HTTP/1.1
/// and IPv4 ECMP rescue, strictly bounded by `timeout_secs`.
pub async fn fetch_json_single_url_resilient(url: &str, timeout_secs: u64) -> Result<Value> {
    let urls = [url.to_string()];
    tokio::time::timeout(
        Duration::from_secs(timeout_secs),
        fetch_json_mirrors_resilient(&urls, timeout_secs),
    )
    .await
    .map_err(|_| anyhow!("Timed out after {timeout_secs}s"))?
}

/// Posts a JSON payload across one or more mirror URLs with optional extra HTTP headers using
/// the shared pooled HTTP/2 client at `0ms` and staggered (`+650ms` or immediate-on-error)
/// mirror / HTTP/1.1 / pinned-IPv4 ECMP fallback, strictly bounded by `timeout_secs`.
pub async fn post_json_mirrors_with_headers_resilient(
    candidate_urls: &[String],
    payload: &Value,
    extra_headers: &[(String, String)],
    timeout_secs: u64,
) -> Result<Value> {
    if candidate_urls.is_empty() {
        return Err(anyhow!("no candidate POST URLs provided"));
    }
    let body_bytes = serde_json::to_vec(payload)?;
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let connect_secs = timeout_secs.min(5).max(3);
    let primary_url = candidate_urls[0].clone();
    let extra_mirrors: Vec<String> = candidate_urls[1..].to_vec();
    let headers_owned: Vec<(String, String)> = extra_headers.to_vec();

    let inner = async move {
        let primary_failed = Arc::new(tokio::sync::Notify::new());
        let mut probes: Vec<futures::future::BoxFuture<'static, Result<Value>>> = Vec::new();

        // 0ms primary: warm pooled HTTP/2 client
        {
            let u = primary_url.clone();
            let bytes = body_bytes.clone();
            let hdrs = headers_owned.clone();
            let notify = Arc::clone(&primary_failed);
            probes.push(Box::pin(async move {
                let res = async {
                    let mut req = shared_stremio_http2_client()
                        .post(&u)
                        .timeout(timeout)
                        .header(reqwest::header::CONTENT_TYPE, "application/json")
                        .body(bytes);
                    for (k, v) in &hdrs {
                        req = req.header(k.as_str(), v.as_str());
                    }
                    let resp = req
                        .send()
                        .await
                        .map_err(|e| anyhow!("pooled H2 POST {u} failed: {e:#}"))?;
                    let status = resp.status();
                    if !status.is_success() {
                        return Err(anyhow!("HTTP {} from POST {u}", status.as_u16()));
                    }
                    let val: Value = resp.json().await?;
                    Ok::<Value, anyhow::Error>(val)
                }
                .await;
                if res.is_err() {
                    notify.notify_waiters();
                }
                res
            }));
        }

        // Staggered secondary mirrors over pooled H2
        for (idx, mirror_url) in extra_mirrors.into_iter().enumerate() {
            let bytes = body_bytes.clone();
            let hdrs = headers_owned.clone();
            let wait = Arc::clone(&primary_failed);
            let extra_delay = (idx as u64) * 150;
            probes.push(Box::pin(async move {
                tokio::select! {
                    _ = wait.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS)) => {}
                }
                if extra_delay > 0 {
                    tokio::time::sleep(Duration::from_millis(extra_delay)).await;
                }
                let mut req = shared_stremio_http2_client()
                    .post(&mirror_url)
                    .timeout(timeout)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(bytes);
                for (k, v) in &hdrs {
                    req = req.header(k.as_str(), v.as_str());
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|e| anyhow!("pooled H2 mirror POST {mirror_url} failed: {e:#}"))?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(anyhow!("HTTP {} from POST {mirror_url}", status.as_u16()));
                }
                let val: Value = resp.json().await?;
                Ok::<Value, anyhow::Error>(val)
            }));
        }

        // Staggered pooled HTTP/1.1 fallback on primary
        {
            let u = primary_url.clone();
            let bytes = body_bytes.clone();
            let hdrs = headers_owned.clone();
            let wait = Arc::clone(&primary_failed);
            probes.push(Box::pin(async move {
                tokio::select! {
                    _ = wait.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS)) => {}
                }
                let mut req = shared_stremio_http1_client()
                    .post(&u)
                    .timeout(timeout)
                    .header(reqwest::header::CONTENT_TYPE, "application/json")
                    .body(bytes);
                for (k, v) in &hdrs {
                    req = req.header(k.as_str(), v.as_str());
                }
                let resp = req
                    .send()
                    .await
                    .map_err(|e| anyhow!("pooled H1 POST {u} failed: {e:#}"))?;
                let status = resp.status();
                if !status.is_success() {
                    return Err(anyhow!("HTTP {} from POST {u}", status.as_u16()));
                }
                let val: Value = resp.json().await?;
                Ok::<Value, anyhow::Error>(val)
            }));
        }

        // Staggered ECMP IPv4 rescue (runs only if primary stalls/errors)
        {
            let u = primary_url;
            let bytes = body_bytes;
            let hdrs = headers_owned;
            let wait = Arc::clone(&primary_failed);
            probes.push(Box::pin(async move {
                tokio::select! {
                    _ = wait.notified() => {
                        tokio::time::sleep(Duration::from_millis(120)).await;
                    }
                    _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS + 200)) => {}
                }
                let Some((host, v4_addrs)) = resolve_ipv4_addrs_for_url(&u).await else {
                    return Err(anyhow!("ECMP IPv4 POST fallback skipped: no IPv4 records for {u}"));
                };
                let ecmp_probes: Vec<_> = v4_addrs
                    .into_iter()
                    .enumerate()
                    .map(|(ip_idx, addr)| {
                        let target = u.clone();
                        let host_c = host.clone();
                        let bytes_c = bytes.clone();
                        let hdrs_c = hdrs.clone();
                        Box::pin(async move {
                            if ip_idx > 0 {
                                tokio::time::sleep(Duration::from_millis((ip_idx as u64) * 40))
                                    .await;
                            }
                            let client = reqwest::Client::builder()
                                .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
                                .http1_only()
                                .pool_max_idle_per_host(0)
                                .tcp_nodelay(true)
                                .gzip(true)
                                .connect_timeout(Duration::from_secs(connect_secs))
                                .timeout(timeout)
                                .user_agent(AETHER_HTTP_USER_AGENT)
                                .resolve(&host_c, addr)
                                .build()?;
                            let mut req = client
                                .post(&target)
                                .header(reqwest::header::CONTENT_TYPE, "application/json")
                                .body(bytes_c);
                            for (k, v) in &hdrs_c {
                                req = req.header(k.as_str(), v.as_str());
                            }
                            let resp = req
                                .send()
                                .await
                                .map_err(|e| anyhow!("ECMP POST {target} ({addr}) failed: {e:#}"))?;
                            let status = resp.status();
                            if !status.is_success() {
                                return Err(anyhow!("HTTP {} from POST {target}", status.as_u16()));
                            }
                            let val: Value = resp.json().await?;
                            Ok::<Value, anyhow::Error>(val)
                        })
                    })
                    .collect();
                match select_ok(ecmp_probes).await {
                    Ok((val, _)) => Ok(val),
                    Err(err) => Err(err),
                }
            }));
        }

        match select_ok(probes).await {
            Ok((val, _)) => Ok(val),
            Err(last_err) => Err(anyhow!("all POST endpoints failed: {last_err}")),
        }
    };

    tokio::time::timeout(timeout, inner)
        .await
        .map_err(|_| anyhow!("Timed out after {timeout_secs}s"))?
}

/// Posts a JSON payload to a single endpoint via the shared pooled HTTP/2 client with staggered
/// HTTP/1.1 and IPv4 ECMP rescue, bounded by `timeout_secs`.
pub async fn post_json_single_url_resilient(
    url: &str,
    payload: &Value,
    timeout_secs: u64,
) -> Result<Value> {
    let urls = [url.to_string()];
    post_json_mirrors_with_headers_resilient(&urls, payload, &[], timeout_secs).await
}

/// Fetches raw `(status_code, body_text)` via the shared pooled HTTP/2 client at `0ms`, firing
/// staggered (`+650ms` or immediate-on-error) HTTP/1.1 + pinned-IPv4 ECMP rescue for Addon Health
/// Manifest scanning.
async fn fetch_text_resilient_for_health(url: &str, timeout_secs: u64) -> Result<(u16, String)> {
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let connect_secs = timeout_secs.min(4).max(2);
    let url_owned = url.to_string();
    let primary_failed = Arc::new(tokio::sync::Notify::new());

    let mut probes: Vec<futures::future::BoxFuture<'static, Result<(u16, String)>>> = Vec::new();

    // 0ms primary: warm pooled H2 client
    {
        let u = url_owned.clone();
        let notify = Arc::clone(&primary_failed);
        probes.push(Box::pin(async move {
            let res = async {
                let resp = shared_stremio_http2_client()
                    .get(&u)
                    .timeout(timeout)
                    .send()
                    .await?;
                let code = resp.status().as_u16();
                let text = resp.text().await.unwrap_or_default();
                Ok::<(u16, String), anyhow::Error>((code, text))
            }
            .await;
            if res.is_err() {
                notify.notify_waiters();
            }
            res
        }));
    }

    // Staggered (+650ms or immediate on primary error): pooled H1 client
    {
        let u = url_owned.clone();
        let wait = Arc::clone(&primary_failed);
        probes.push(Box::pin(async move {
            tokio::select! {
                _ = wait.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS)) => {}
            }
            let resp = shared_stremio_http1_client()
                .get(&u)
                .timeout(timeout)
                .send()
                .await?;
            let code = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            Ok::<(u16, String), anyhow::Error>((code, text))
        }));
    }

    // Staggered ECMP IPv4 rescue
    {
        let u = url_owned;
        let wait = Arc::clone(&primary_failed);
        probes.push(Box::pin(async move {
            tokio::select! {
                _ = wait.notified() => {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
                _ = tokio::time::sleep(Duration::from_millis(RESILIENT_FALLBACK_STAGGER_MS + 200)) => {}
            }
            let Some((host, v4_addrs)) = resolve_ipv4_addrs_for_url(&u).await else {
                return Err(anyhow!("ECMP health fallback skipped: no IPv4 records for {u}"));
            };
            let ecmp_probes: Vec<_> = v4_addrs
                .into_iter()
                .enumerate()
                .map(|(ip_idx, addr)| {
                    let target = u.clone();
                    let host_c = host.clone();
                    Box::pin(async move {
                        if ip_idx > 0 {
                            tokio::time::sleep(Duration::from_millis((ip_idx as u64) * 40)).await;
                        }
                        let client = reqwest::Client::builder()
                            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
                            .http1_only()
                            .pool_max_idle_per_host(0)
                            .tcp_nodelay(true)
                            .gzip(true)
                            .connect_timeout(Duration::from_secs(connect_secs))
                            .timeout(timeout)
                            .user_agent(AETHER_HTTP_USER_AGENT)
                            .resolve(&host_c, addr)
                            .build()?;
                        let resp = client.get(&target).send().await?;
                        let code = resp.status().as_u16();
                        let text = resp.text().await.unwrap_or_default();
                        Ok::<(u16, String), anyhow::Error>((code, text))
                    })
                })
                .collect();
            match select_ok(ecmp_probes).await {
                Ok((res, _)) => Ok(res),
                Err(err) => Err(err),
            }
        }));
    }

    match select_ok(probes).await {
        Ok((res, _)) => Ok(res),
        Err(err) => Err(err),
    }
}

fn stream_addon_pooled_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_millis(1800))
            .timeout(Duration::from_millis(STREAM_ADDON_TIMEOUT_MS))
            .user_agent(AETHER_HTTP_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn stream_addon_pooled_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .http1_only()
            .pool_max_idle_per_host(6)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_millis(1800))
            .timeout(Duration::from_millis(STREAM_ADDON_TIMEOUT_MS))
            .user_agent(AETHER_HTTP_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Shared pooled HTTP/2+IPv4 search client for `<150ms` Stage-1 search (IMDb Suggestion + Cinemeta).
/// Keeps idle keep-alive sockets warm (`pool_max_idle_per_host(8)`, `90s` idle, `tcp_nodelay`, `gzip`).
pub fn pooled_search_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_millis(1500))
            .timeout(Duration::from_millis(2200))
            .user_agent(SEARCH_DESKTOP_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Shared pooled HTTP/2+IPv4 client (`3.5s` timeout) for Stage-2 third-party catalog search addons.
pub fn pooled_stage2_search_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_millis(2000))
            .timeout(Duration::from_millis(3500))
            .user_agent(SEARCH_DESKTOP_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

// ============================================================================
// 64-QUERY 15-MINUTE RAM LRU STAGE-1 SEARCH CACHE
// ============================================================================

#[derive(Debug, Clone)]
struct Stage1CacheEntry {
    result: Stage1SearchResult,
    cached_at: Instant,
    last_access_tick: u64,
}

#[derive(Debug, Default)]
struct Stage1SearchLruCache {
    entries: HashMap<String, Stage1CacheEntry>,
    tick: u64,
}

fn stage1_search_cache() -> &'static parking_lot::Mutex<Stage1SearchLruCache> {
    static CACHE: OnceLock<parking_lot::Mutex<Stage1SearchLruCache>> = OnceLock::new();
    CACHE.get_or_init(|| parking_lot::Mutex::new(Stage1SearchLruCache::default()))
}

fn normalize_stage1_search_key(query: &str) -> String {
    query
        .trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Looks up cached Stage-1 search results (`ttl = 900s`, `max = 64` LRU entries) keyed by
/// normalized lowercase trimmed query (`0ms` RAM hit for backspace/re-entry).
pub fn cached_stage1_search(query: &str) -> Option<Stage1SearchResult> {
    let key = normalize_stage1_search_key(query);
    if key.is_empty() {
        return None;
    }
    let ttl = Duration::from_secs(STAGE1_SEARCH_CACHE_TTL_SECS);
    let mut cache = stage1_search_cache().lock();
    let expired = cache
        .entries
        .get(&key)
        .map(|e| e.cached_at.elapsed() >= ttl)
        .unwrap_or(false);
    if expired {
        cache.entries.remove(&key);
        return None;
    }
    cache.tick = cache.tick.wrapping_add(1);
    let next_tick = cache.tick;
    let entry = cache.entries.get_mut(&key)?;
    entry.last_access_tick = next_tick;
    Some(entry.result.clone())
}

/// Stores Stage-1 search results (`titles` + `people`) in the 64-entry 15-minute RAM LRU cache.
pub fn store_stage1_search(
    query: &str,
    titles: Vec<CatalogItem>,
    people: Vec<SearchPersonHit>,
) {
    let key = normalize_stage1_search_key(query);
    if key.is_empty() {
        return;
    }
    let ttl = Duration::from_secs(STAGE1_SEARCH_CACHE_TTL_SECS);
    let mut cache = stage1_search_cache().lock();
    cache.entries.retain(|_, v| v.cached_at.elapsed() < ttl);
    if cache.entries.len() >= STAGE1_SEARCH_CACHE_MAX_ENTRIES && !cache.entries.contains_key(&key) {
        if let Some(lru_key) = cache
            .entries
            .iter()
            .min_by_key(|(_, v)| v.last_access_tick)
            .map(|(k, _)| k.clone())
        {
            cache.entries.remove(&lru_key);
        }
    }
    cache.tick = cache.tick.wrapping_add(1);
    let tick = cache.tick;
    cache.entries.insert(
        key,
        Stage1CacheEntry {
            result: Stage1SearchResult { titles, people },
            cached_at: Instant::now(),
            last_access_tick: tick,
        },
    );
}

/// Clears the Stage-1 RAM LRU search cache (primarily for tests / manual reset).
pub fn clear_stage1_search_cache() {
    let mut cache = stage1_search_cache().lock();
    cache.entries.clear();
    cache.tick = 0;
}

// ============================================================================
// IMDB SUGGESTION API + POOLED FAST SEARCH (STAGE 1 & STAGE 2)
// ============================================================================

/// Builds the UTF-8 percent-encoded IMDb Suggestion URL (`https://v3.sg.media-imdb.com/suggestion/x/{encoded}.json`),
/// safe for Turkish characters (`ı/İ/ğ/ş/ö/ç/ü`), digits, and spaces.
pub fn build_imdb_suggestion_url(query: &str) -> Option<String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let encoded = urlencoding::encode(trimmed);
    Some(format!(
        "https://v3.sg.media-imdb.com/suggestion/x/{encoded}.json"
    ))
}

/// Pure offline parser for `https://v3.sg.media-imdb.com/suggestion/x/{encoded}.json`:
/// - **Titles**: requires `id.starts_with("tt")` AND `qid` in
///   `["movie", "tvSeries", "tvMiniSeries", "tvMovie", "tvSpecial", "short"]` (strictly drops
///   `/best-of/` editorial cards, `videoGame`, `podcastSeries`, `podcastEpisode`, `musicVideo`, etc.).
///   Maps `tvSeries`/`tvMiniSeries`/`tvSpecial` -> `"series"`, others -> `"movie"`.
///   Resizes `i.imageUrl` to `UX380` via `resize_imdb_poster_url` with `metahub_poster_url` fallback,
///   populates `release_info` from `yr` or `y`, and parses comma-separated `s` cast into `title_casts`.
/// - **People**: requires `id.starts_with("nm")` -> [`SearchPersonHit`] with `UX280` portrait resize.
pub fn parse_imdb_suggestion_json(body: &str) -> ImdbSuggestionResult {
    let Ok(root) = serde_json::from_str::<Value>(body) else {
        return ImdbSuggestionResult::default();
    };
    let Some(items) = root.get("d").and_then(|v| v.as_array()) else {
        return ImdbSuggestionResult::default();
    };

    let mut out = ImdbSuggestionResult::default();
    let mut seen_titles: HashSet<String> = HashSet::new();
    let mut seen_people: HashSet<String> = HashSet::new();

    for entry in items {
        let Some(id) = extract_str(entry, "id") else {
            continue;
        };

        if id.starts_with("tt")
            && id.len() >= 4
            && id[2..].bytes().all(|b| b.is_ascii_digit())
        {
            let Some(qid) = extract_str(entry, "qid") else {
                continue;
            };
            let media_type = match qid.as_str() {
                "tvSeries" | "tvMiniSeries" | "tvSpecial" => "series",
                "movie" | "tvMovie" | "short" => "movie",
                _ => continue,
            };
            let Some(name) = extract_decoded_str(entry, "l") else {
                continue;
            };
            let dedup_key = id.to_ascii_lowercase();
            if !seen_titles.insert(dedup_key) {
                continue;
            }

            let poster = entry
                .get("i")
                .and_then(|img| extract_str(img, "imageUrl"))
                .map(|u| super::discover::resize_imdb_poster_url(&u))
                .or_else(|| metahub_poster_url(&id));
            let background = metahub_background_url(&id);
            let logo = metahub_logo_url(&id);
            let release_info = extract_str(entry, "yr").or_else(|| extract_str(entry, "y"));

            if let Some(raw_cast) = extract_decoded_str(entry, "s") {
                let cast: Vec<String> = raw_cast
                    .split(',')
                    .map(|part| part.trim().to_string())
                    .filter(|part| !part.is_empty())
                    .collect();
                if !cast.is_empty() {
                    out.title_casts.insert(id.clone(), cast);
                }
            }

            out.titles.push(MetaSummary {
                id,
                media_type: media_type.to_string(),
                name,
                poster,
                background,
                logo,
                description: None,
                release_info,
                imdb_rating: None,
                genres: Vec::new(),
                runtime: None,
            });
        } else if id.starts_with("nm")
            && id.len() >= 4
            && id[2..].bytes().all(|b| b.is_ascii_digit())
        {
            let Some(name) = extract_decoded_str(entry, "l") else {
                continue;
            };
            let dedup_key = id.to_ascii_lowercase();
            if !seen_people.insert(dedup_key) {
                continue;
            }
            let known_for = extract_decoded_str(entry, "s");
            let portrait = entry
                .get("i")
                .and_then(|img| extract_str(img, "imageUrl"))
                .map(|u| super::person::resize_imdb_portrait_url(&u));

            out.people.push(SearchPersonHit {
                id,
                name,
                known_for,
                portrait,
            });
        }
    }

    out
}

/// Ultra-fast pooled HTTP/2 fetch against IMDb Suggestion (`1,800ms` strict cap).
/// Returns top matching titles + people (`nm*`) typically in `15–80ms` on a warm socket.
pub async fn fetch_imdb_suggestions(query: &str) -> ImdbSuggestionResult {
    let Some(url) = build_imdb_suggestion_url(query) else {
        return ImdbSuggestionResult::default();
    };
    let timeout = Duration::from_millis(1800);
    let fut = async {
        let resp = pooled_search_client()
            .get(&url)
            .timeout(timeout)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let text = resp.text().await.ok()?;
        if is_html_error_body(&text) {
            return None;
        }
        Some(parse_imdb_suggestion_json(&text))
    };

    tokio::time::timeout(timeout, fut)
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
}

async fn fetch_pooled_search_json(
    primary_url: &str,
    fallback_url: Option<&str>,
    timeout: Duration,
) -> Option<Value> {
    let deadline = tokio::time::Instant::now() + timeout;
    let try_once = |url: String, budget: Duration| async move {
        let fut = async move {
            let resp = pooled_search_client()
                .get(&url)
                .timeout(budget)
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await
                .ok()?;
            if !resp.status().is_success() {
                return None;
            }
            resp.json::<Value>().await.ok()
        };
        tokio::time::timeout(budget, fut).await.ok().flatten()
    };

    if let Some(val) = try_once(primary_url.to_string(), timeout).await {
        return Some(val);
    }
    if let Some(fb) = fallback_url {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining >= Duration::from_millis(250) {
            return try_once(fb.to_string(), remaining).await;
        }
    }
    None
}

/// Pooled `<150ms` Stage-1 Cinemeta search:
/// - If `query` contains a direct IMDb ID (`tt\d+`), resolves movie + series meta directly in parallel.
/// - Otherwise runs pooled Cinemeta Movie + Series catalog searches in parallel (`2,000ms` timeout each
///   via [`pooled_search_client`]), interleaves, deduplicates, and relevance-ranks results.
pub async fn search_cinemeta_fast(query: &str) -> Vec<CatalogItem> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let timeout = Duration::from_millis(2000);

    if let Some(imdb_id) = extract_imdb_id(q) {
        let encoded_id = urlencoding::encode(&imdb_id);
        let movie_primary = format!("{CINEMETA_BASE}/meta/movie/{encoded_id}.json");
        let movie_fallback = format!("{CINEMETA_LIVE_BASE}/meta/movie/{encoded_id}.json");
        let series_primary = format!("{CINEMETA_BASE}/meta/series/{encoded_id}.json");
        let series_fallback = format!("{CINEMETA_LIVE_BASE}/meta/series/{encoded_id}.json");

        let (m_json, s_json) = tokio::join!(
            fetch_pooled_search_json(&movie_primary, Some(&movie_fallback), timeout),
            fetch_pooled_search_json(&series_primary, Some(&series_fallback), timeout),
        );

        let mut hits = Vec::new();
        if let Some(val) = m_json {
            if let Ok(detail) = parse_cinemeta_detail(&val, "movie") {
                put_meta_detail_mem_cache(detail.clone());
                hits.push(detail.to_summary());
            }
        }
        if let Some(val) = s_json {
            if let Ok(detail) = parse_cinemeta_detail(&val, "series") {
                put_meta_detail_mem_cache(detail.clone());
                hits.push(detail.to_summary());
            }
        }
        return rank_search_results(hits, q);
    }

    let encoded = urlencoding::encode(q);
    let movie_primary = format!("{CINEMETA_BASE}/catalog/movie/top/search={encoded}.json");
    let movie_fallback = format!("{CINEMETA_LIVE_BASE}/catalog/movie/top/search={encoded}.json");
    let series_primary = format!("{CINEMETA_BASE}/catalog/series/top/search={encoded}.json");
    let series_fallback = format!("{CINEMETA_LIVE_BASE}/catalog/series/top/search={encoded}.json");

    let (m_json, s_json) = tokio::join!(
        fetch_pooled_search_json(&movie_primary, Some(&movie_fallback), timeout),
        fetch_pooled_search_json(&series_primary, Some(&series_fallback), timeout),
    );

    let movies = m_json
        .map(|v| parse_cinemeta_catalog(&v, "movie"))
        .unwrap_or_default();
    let series = s_json
        .map(|v| parse_cinemeta_catalog(&v, "series"))
        .unwrap_or_default();

    let mut combined = Vec::with_capacity(movies.len() + series.len());
    let max_len = movies.len().max(series.len());
    for i in 0..max_len {
        if let Some(m) = movies.get(i) {
            combined.push(m.clone());
        }
        if let Some(s) = series.get(i) {
            combined.push(s.clone());
        }
    }

    rank_search_results(combined, q)
}

/// Stage-2 non-blocking search across up to 3 enabled non-Cinemeta search-capable addons:
/// - Circuit-breaker aware (skips addons in open cooldown immediately).
/// - Runs concurrently via `FuturesUnordered` on [`pooled_stage2_search_client`] with a strict
///   `3,000ms` timeout per addon.
/// - Returns merged, deduplicated [`CatalogItem`] results.
pub async fn search_stage2_addons(addons: &[InstalledAddon], query: &str) -> Vec<CatalogItem> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let encoded = urlencoding::encode(q).into_owned();

    // Pick up to 3 enabled non-Cinemeta search-capable addons not currently cooled down
    let mut targets: Vec<(bool, String, String, String)> = Vec::new();
    {
        let breaker = global_addon_circuit_breaker().read();
        for addon in addons {
            if !addon.enabled || addon.is_cinemeta() {
                continue;
            }
            let cb_key = FailedAddonTracker::key_for_addon(addon);
            if breaker.is_open(&cb_key) {
                continue;
            }
            if let Some(cat) = addon
                .catalogs
                .iter()
                .find(|c| {
                    c.supports_search && (c.catalog_type == "movie" || c.catalog_type == "series")
                })
                .or_else(|| addon.catalogs.iter().find(|c| c.supports_search))
            {
                let url = format!(
                    "{}/catalog/{}/{}/search={}.json",
                    addon.base_url(),
                    urlencoding::encode(&cat.catalog_type),
                    urlencoding::encode(&cat.id),
                    encoded
                );
                let deprioritized = is_heroku_addon_url(&addon.transport_url) || breaker.is_demoted(&cb_key);
                targets.push((deprioritized, url, cat.catalog_type.clone(), cb_key));
            }
        }
    }
    targets.sort_by_key(|(deprioritized, _, _, _)| *deprioritized);
    targets.truncate(3);

    if targets.is_empty() {
        return Vec::new();
    }

    let timeout = Duration::from_millis(SEARCH_STAGE2_ADDON_TIMEOUT_MS);
    let mut futs = FuturesUnordered::new();
    for (_, url, mt, cb_key) in targets {
        futs.push(async move {
            let fut = async {
                let resp = pooled_stage2_search_client()
                    .get(&url)
                    .timeout(timeout)
                    .header(reqwest::header::ACCEPT, "application/json")
                    .send()
                    .await;
                match resp {
                    Ok(r) => {
                        let status = r.status();
                        let code = status.as_u16();
                        if is_heroku_addon_url(&url) && (code == 404 || code == 503) {
                            global_addon_circuit_breaker()
                                .write()
                                .record_hard_failure(&cb_key, Some(format!("Heroku HTTP {code}")));
                            return Vec::new();
                        }
                        if status.is_server_error() {
                            global_addon_circuit_breaker()
                                .write()
                                .record_failure(&cb_key, Some(format!("HTTP {code}")));
                            return Vec::new();
                        }
                        let body = match r.text().await {
                            Ok(t) => t,
                            Err(e) => {
                                global_addon_circuit_breaker()
                                    .write()
                                    .record_failure(&cb_key, Some(format!("Body error: {e}")));
                                return Vec::new();
                            }
                        };
                        if is_html_error_body(&body) {
                            global_addon_circuit_breaker()
                                .write()
                                .record_hard_failure(&cb_key, Some("HTML error body".to_string()));
                            return Vec::new();
                        }
                        if !status.is_success() {
                            if code == 404 {
                                global_addon_circuit_breaker()
                                    .write()
                                    .record_empty_or_404(&cb_key);
                            }
                            return Vec::new();
                        }
                        match serde_json::from_str::<Value>(&body) {
                            Ok(val) => {
                                let items = parse_cinemeta_catalog(&val, &mt);
                                if !items.is_empty() {
                                    global_addon_circuit_breaker()
                                        .write()
                                        .record_success(&cb_key);
                                }
                                items
                            }
                            Err(e) => {
                                global_addon_circuit_breaker()
                                    .write()
                                    .record_failure(&cb_key, Some(format!("Geçersiz JSON: {e}")));
                                Vec::new()
                            }
                        }
                    }
                    Err(e) => {
                        let err_chain = format!("{e:#}");
                        if is_dns_error_text(&err_chain) {
                            global_addon_circuit_breaker()
                                .write()
                                .record_hard_failure(&cb_key, Some(format!("DNS hatası: {e}")));
                        } else {
                            global_addon_circuit_breaker()
                                .write()
                                .record_failure(&cb_key, Some(format!("Bağlantı hatası: {e}")));
                        }
                        Vec::new()
                    }
                }
            };

            match tokio::time::timeout(timeout, fut).await {
                Ok(items) => items,
                Err(_) => {
                    global_addon_circuit_breaker()
                        .write()
                        .record_failure(&cb_key, Some("Arama zaman aşımı (3000ms)".to_string()));
                    Vec::new()
                }
            }
        });
    }

    let mut combined = Vec::new();
    while let Some(batch) = futs.next().await {
        combined.extend(batch);
    }

    rank_search_results(combined, q)
}

#[derive(Debug)]
enum StreamAddonFetchError {
    /// 1-strike 30-min cooldown: DNS failure, HTML body (`<!doctype`/`<html`), or Heroku 404/503.
    HardCircuitTripping(String),
    /// 2-strike 10-min cooldown: HTTP 5xx, timeout, malformed JSON, or non-DNS transport error.
    CircuitTripping { message: String, retry_http1: bool },
    /// Responsive non-Heroku HTTP 404 (tracks `consecutive_empty_or_404`, demotes after 3).
    EmptyOr404(String),
    /// Other responsive HTTP 4xx (does NOT trip circuit breaker).
    NonTripping(String),
}

impl StreamAddonFetchError {
    fn should_retry_http1(&self) -> bool {
        matches!(self, Self::CircuitTripping { retry_http1: true, .. })
    }

    fn message(&self) -> String {
        match self {
            Self::HardCircuitTripping(m)
            | Self::CircuitTripping { message: m, .. }
            | Self::EmptyOr404(m)
            | Self::NonTripping(m) => m.clone(),
        }
    }
}

/// Pure classifier for stream addon HTTP status + body (unit-tested offline).
pub fn classify_stream_addon_http_response(
    url: &str,
    status_code: u16,
    body: &str,
) -> std::result::Result<Value, AddonFailureKind> {
    if is_heroku_addon_url(url) && (status_code == 404 || status_code == 503) {
        return Err(AddonFailureKind::HardImmediate);
    }
    if (500..600).contains(&status_code) {
        return Err(AddonFailureKind::Transient);
    }
    if is_html_error_body(body) {
        return Err(AddonFailureKind::HardImmediate);
    }
    if status_code == 404 {
        return Err(AddonFailureKind::EmptyOr404);
    }
    if !(200..300).contains(&status_code) {
        return Err(AddonFailureKind::EmptyOr404);
    }
    serde_json::from_str::<Value>(body).map_err(|_| AddonFailureKind::Transient)
}

async fn fetch_single_stream_probe(
    client: &'static reqwest::Client,
    url: &str,
    timeout: Duration,
) -> std::result::Result<Value, StreamAddonFetchError> {
    let resp = client
        .get(url)
        .timeout(timeout)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| {
            let err_chain = format!("{e:#}");
            if is_dns_error_text(&err_chain) {
                StreamAddonFetchError::HardCircuitTripping(format!("DNS hatası: {e}"))
            } else {
                StreamAddonFetchError::CircuitTripping {
                    message: format!("Bağlantı hatası: {e}"),
                    retry_http1: !e.is_timeout(),
                }
            }
        })?;

    let status = resp.status();
    let code = status.as_u16();
    if is_heroku_addon_url(url) && (code == 404 || code == 503) {
        return Err(StreamAddonFetchError::HardCircuitTripping(format!(
            "Heroku HTTP {code}"
        )));
    }
    if status.is_server_error() {
        return Err(StreamAddonFetchError::CircuitTripping {
            message: format!("HTTP {code}"),
            retry_http1: false,
        });
    }

    let body = resp
        .text()
        .await
        .map_err(|e| StreamAddonFetchError::CircuitTripping {
            message: format!("Yanıt okuma hatası: {e}"),
            retry_http1: false,
        })?;

    if is_html_error_body(&body) {
        return Err(StreamAddonFetchError::HardCircuitTripping(
            "HTML hata yanıtı (JSON değil)".to_string(),
        ));
    }

    if code == 404 {
        return Err(StreamAddonFetchError::EmptyOr404("HTTP 404".to_string()));
    }
    if !status.is_success() {
        return Err(StreamAddonFetchError::NonTripping(format!("HTTP {code}")));
    }

    serde_json::from_str::<Value>(&body).map_err(|e| StreamAddonFetchError::CircuitTripping {
        message: format!("Geçersiz JSON: {e}"),
        retry_http1: false,
    })
}

/// Fast pooled stream addon fetch:
/// 1 immediate HTTP/2 socket + 1 staggered HTTP/1.1 backup ONLY if primary stalls beyond
/// `http1_backup_delay` (`750ms` for Wave-0, `1200ms` for Wave-1) or hits a retryable transport
/// error, strictly capped at `timeout`. Deterministic DNS/HTML/404/5xx errors return immediately
/// without waiting for the HTTP/1.1 backup delay.
async fn fetch_stream_addon_json_pooled(
    url: &str,
    timeout: Duration,
    http1_backup_delay: Duration,
) -> std::result::Result<Value, StreamAddonFetchError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let primary = fetch_single_stream_probe(stream_addon_pooled_http2_client(), url, timeout);
    tokio::pin!(primary);

    let backup_delay = http1_backup_delay.min(timeout);
    let backup_sleep = tokio::time::sleep(backup_delay);
    tokio::pin!(backup_sleep);

    let primary_early_err = tokio::select! {
        res = &mut primary => match res {
            Ok(val) => return Ok(val),
            Err(err) if err.should_retry_http1() => Some(err),
            Err(err) => return Err(err),
        },
        _ = &mut backup_sleep => None,
    };

    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining < Duration::from_millis(50) {
        return Err(primary_early_err.unwrap_or_else(|| StreamAddonFetchError::CircuitTripping {
            message: format!("Zaman aşımı ({}ms)", timeout.as_millis()),
            retry_http1: false,
        }));
    }

    if let Some(first_err) = primary_early_err {
        return match tokio::time::timeout(
            remaining,
            fetch_single_stream_probe(stream_addon_pooled_http1_client(), url, remaining),
        )
        .await
        {
            Ok(Ok(val)) => Ok(val),
            Ok(Err(backup_err)) => Err(backup_err),
            Err(_) => Err(first_err),
        };
    }

    let backup = fetch_single_stream_probe(stream_addon_pooled_http1_client(), url, remaining);
    tokio::pin!(backup);

    let timeout_sleep = tokio::time::sleep_until(deadline);
    tokio::pin!(timeout_sleep);

    let mut primary_done = false;
    let mut backup_done = false;
    let mut last_err: Option<StreamAddonFetchError> = None;

    loop {
        if primary_done && backup_done {
            return Err(last_err.unwrap_or_else(|| StreamAddonFetchError::CircuitTripping {
                message: format!("Zaman aşımı ({}ms)", timeout.as_millis()),
                retry_http1: false,
            }));
        }
        tokio::select! {
            res = &mut primary, if !primary_done => {
                primary_done = true;
                match res {
                    Ok(val) => return Ok(val),
                    Err(e) => {
                        if matches!(e, StreamAddonFetchError::HardCircuitTripping(_)) {
                            return Err(e);
                        }
                        last_err = Some(e);
                    }
                }
            }
            res = &mut backup, if !backup_done => {
                backup_done = true;
                match res {
                    Ok(val) => return Ok(val),
                    Err(e) => {
                        if matches!(e, StreamAddonFetchError::HardCircuitTripping(_)) {
                            return Err(e);
                        }
                        last_err = Some(e);
                    }
                }
            }
            _ = &mut timeout_sleep => {
                return Err(StreamAddonFetchError::CircuitTripping {
                    message: format!("Zaman aşımı ({}ms)", timeout.as_millis()),
                    retry_http1: false,
                });
            }
        }
    }
}

/// Prioritizes fast Debrid / Torrentio / Comet / MediaFusion / AIOStreams addons FIRST
/// while excluding legacy `*.herokuapp.com` hosts from Tier 0.
pub fn stream_addon_priority_tier(addon: &InstalledAddon, consecutive_failures: u32) -> u8 {
    stream_addon_priority_tier_full(addon, consecutive_failures, false, true)
}

/// Priority tiering with Debrid-mode awareness:
/// - Explicitly excludes ANY addon whose URL contains `herokuapp.com` from Tier 0.
/// - When `include_debrid == false`: prioritizes Wave-0 Elite Free addons (`torrentio`,
///   `mediafusion`, `comet`, `webstreamr`, `nuvio`, `peerflix`, `yts`, `jackettio`, `thepiratebay`).
/// - When `include_debrid == true`: prioritizes Debrid & core stream addons into Tier 0.
pub fn stream_addon_priority_tier_with_options(
    addon: &InstalledAddon,
    consecutive_failures: u32,
    include_debrid: bool,
) -> u8 {
    stream_addon_priority_tier_full(addon, consecutive_failures, false, include_debrid)
}

/// Full priority tiering including `is_demoted` (after 3 consecutive empty/404 lookups).
pub fn stream_addon_priority_tier_full(
    addon: &InstalledAddon,
    consecutive_failures: u32,
    is_demoted: bool,
    include_debrid: bool,
) -> u8 {
    if consecutive_failures > 0 || is_demoted {
        return 3;
    }
    // Explicitly exclude legacy *.herokuapp.com addons from Tier 0/1 so dead dynos never stall Wave-0
    if is_heroku_addon_url(&addon.transport_url) {
        return 2;
    }

    let hay = format!(
        "{} {} {}",
        addon.id.to_ascii_lowercase(),
        addon.name.to_ascii_lowercase(),
        addon.transport_url.to_ascii_lowercase()
    );
    let is_fast_free_p2p_or_http = hay.contains("torrentio")
        || hay.contains("mediafusion")
        || hay.contains("comet")
        || hay.contains("webstreamr")
        || hay.contains("nuvio")
        || hay.contains("peerflix")
        || has_ascii_word(&hay, "yts")
        || hay.contains("jackettio")
        || hay.contains("thepiratebay")
        || hay.contains("tpb+");

    if !include_debrid {
        if is_fast_free_p2p_or_http {
            return 0;
        }
        let is_secondary_stream = addon.official
            || hay.contains("knightcrawler")
            || hay.contains("stremthru")
            || hay.contains("aiostreams")
            || hay.contains("annatar");
        return if is_secondary_stream { 1 } else { 2 };
    }

    let is_fast_debrid_or_core = is_fast_free_p2p_or_http
        || hay.contains("realdebrid")
        || hay.contains("real-debrid")
        || hay.contains("alldebrid")
        || hay.contains("premiumize")
        || hay.contains("torbox")
        || hay.contains("debrid")
        || hay.contains("aiostreams")
        || hay.contains("stremthru")
        || hay.contains("knightcrawler")
        || hay.contains(" rd")
        || hay.contains("|rd")
        || hay.contains("/rd");
    if is_fast_debrid_or_core {
        0
    } else if addon.official {
        1
    } else {
        2
    }
}

type MetaDetailInFlightTx =
    tokio::sync::broadcast::Sender<std::result::Result<MetaDetail, String>>;

fn meta_detail_in_flight() -> &'static parking_lot::Mutex<HashMap<String, MetaDetailInFlightTx>> {
    static MAP: OnceLock<parking_lot::Mutex<HashMap<String, MetaDetailInFlightTx>>> =
        OnceLock::new();
    MAP.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

struct MetaDetailInFlightGuard(String);
impl Drop for MetaDetailInFlightGuard {
    fn drop(&mut self) {
        meta_detail_in_flight().lock().remove(&self.0);
    }
}

/// Coalesces concurrent `fetch_meta_detail_fast` calls for the same `(media_type, id)` so
/// simultaneous Hover Preview and Detail click events never fire duplicate HTTP requests.
async fn coalesce_meta_detail_flight<F, Fut>(key: String, loader: F) -> Result<MetaDetail>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<MetaDetail>>,
{
    enum FlightSlot {
        Follower(tokio::sync::broadcast::Receiver<std::result::Result<MetaDetail, String>>),
        Leader(MetaDetailInFlightTx),
    }

    let slot = {
        let mut map = meta_detail_in_flight().lock();
        if let Some(existing_tx) = map.get(&key) {
            FlightSlot::Follower(existing_tx.subscribe())
        } else {
            let (tx, _rx) = tokio::sync::broadcast::channel(1);
            map.insert(key.clone(), tx.clone());
            FlightSlot::Leader(tx)
        }
    };

    let leader_tx = match slot {
        FlightSlot::Follower(mut rx) => match rx.recv().await {
            Ok(Ok(detail)) => return Ok(detail),
            Ok(Err(msg)) => return Err(anyhow!("{msg}")),
            Err(_) => {
                // Leader dropped before publishing; fall through and run loader directly.
                None
            }
        },
        FlightSlot::Leader(tx) => Some(tx),
    };
    let _guard = leader_tx
        .as_ref()
        .map(|_| MetaDetailInFlightGuard(key.clone()));

    let outcome = loader().await;
    if let Some(tx) = leader_tx {
        match &outcome {
            Ok(detail) => {
                let _ = tx.send(Ok(detail.clone()));
            }
            Err(err) => {
                let _ = tx.send(Err(err.to_string()));
            }
        }
    }
    outcome
}

impl StremioClient {
    pub fn new() -> Self {
        Self {
            http: shared_stremio_http2_client().clone(),
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    async fn fetch_json_resilient(&self, candidate_urls: &[String]) -> Result<Value> {
        fetch_json_mirrors_resilient(candidate_urls, 10).await
    }

    /// Authenticates against `POST https://api.strem.io/api/login`, syncs installed addons,
    /// and returns a ready-to-save `StremioSession`.
    pub async fn login(&self, email: &str, password: &str) -> Result<StremioSession> {
        let payload = json!({
            "type": "Login",
            "email": email.trim(),
            "password": password,
            "facebook": false
        });
        let body = post_json_single_url_resilient(
            &format!("{STREMIO_API_BASE}/login"),
            &payload,
            10,
        )
        .await
        .context("failed to reach Stremio login endpoint")?;

        if let Some(err_msg) = body
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(|v| v.as_str())
        {
            return Err(anyhow!("{err_msg}"));
        }

        let result = body
            .get("result")
            .ok_or_else(|| anyhow!("missing result in Stremio login response"))?;
        let auth_key = extract_str(result, "authKey")
            .ok_or_else(|| anyhow!("missing authKey in Stremio login response"))?;
        let user_email = result
            .get("user")
            .and_then(|u| extract_str(u, "email"))
            .unwrap_or_else(|| email.trim().to_string());
        let user_id = result.get("user").and_then(|u| extract_str(u, "_id"));
        let username = result
            .get("user")
            .and_then(extract_clean_username)
            .or_else(|| extract_clean_username(result));

        let addons = self
            .fetch_addon_collection(&auth_key)
            .await
            .unwrap_or_else(|_| default_guest_addons());

        let session = StremioSession {
            auth_key,
            email: user_email,
            username,
            user_id,
            addons: if addons.is_empty() {
                default_guest_addons()
            } else {
                addons
            },
            updated_at: Utc::now(),
        };
        Ok(session)
    }

    /// Generates an official Stremio Link / Browser Login code (works for Google, Facebook, and Email
    /// accounts via `https://link.stremio.com/<code>`).
    pub async fn create_link_code(&self) -> Result<StremioLinkCode> {
        let url = format!("{STREMIO_LINK_API_BASE}/create?type=Create");
        let body = fetch_json_single_url_resilient(&url, 8)
            .await
            .context("failed to request Stremio Link code")?;
        parse_link_create_response(&body)
    }

    /// Polls whether the user has approved the Stremio Link code in their browser.
    pub async fn poll_link_code(&self, code: &str) -> Result<LinkPollStatus> {
        let clean = code.trim();
        if clean.is_empty() {
            return Err(anyhow!("empty link code"));
        }
        let encoded = urlencoding::encode(clean);
        let url = format!("{STREMIO_LINK_API_BASE}/read?type=Read&code={encoded}");
        let body = fetch_json_single_url_resilient(&url, 8)
            .await
            .context("failed to poll Stremio Link code")?;
        parse_link_poll_response(&body)
    }

    /// Fetches user email, `_id` & display username for an `authKey` (`POST https://api.strem.io/api/getUser`).
    pub async fn fetch_user_profile(
        &self,
        auth_key: &str,
    ) -> Result<(String, Option<String>, Option<String>)> {
        let payload = json!({
            "type": "GetUser",
            "authKey": auth_key,
        });
        let body = post_json_single_url_resilient(
            &format!("{STREMIO_API_BASE}/getUser"),
            &payload,
            10,
        )
        .await
        .context("failed to fetch Stremio getUser profile")?;
        parse_user_profile_response(&body)
    }

    /// Completes Stremio Link / QR authentication once `poll_link_code` yields `Authorized { auth_key }`:
    /// resolves user profile + syncs all installed addons into a ready-to-save `StremioSession`.
    pub async fn complete_link_login(&self, auth_key: &str) -> Result<StremioSession> {
        let clean_key = auth_key.trim().to_string();
        if clean_key.is_empty() {
            return Err(anyhow!("empty authKey"));
        }
        let (profile_res, addons_res) = tokio::join!(
            self.fetch_user_profile(&clean_key),
            self.fetch_addon_collection(&clean_key)
        );
        let (email, user_id, username) =
            profile_res.unwrap_or_else(|_| ("Stremio Hesabı".to_string(), None, None));
        let addons = addons_res
            .ok()
            .filter(|list| !list.is_empty())
            .unwrap_or_else(default_guest_addons);

        Ok(StremioSession {
            auth_key: clean_key,
            email,
            username,
            user_id,
            addons,
            updated_at: Utc::now(),
        })
    }

    /// Syncs the authenticated user's installed addon collection (`addonCollectionGet`).
    pub async fn fetch_addon_collection(&self, auth_key: &str) -> Result<Vec<InstalledAddon>> {
        let payload = json!({
            "type": "AddonCollectionGet",
            "authKey": auth_key,
            "update": true
        });
        let body = post_json_single_url_resilient(
            &format!("{STREMIO_API_BASE}/addonCollectionGet"),
            &payload,
            10,
        )
        .await
        .context("failed to fetch addonCollectionGet")?;
        parse_addon_collection_response(&body)
    }

    /// Syncs the authenticated user's Stremio cloud library (`datastoreGet`).
    pub async fn fetch_cloud_library(&self, auth_key: &str) -> Result<Vec<CloudLibraryItem>> {
        let payload = json!({
            "type": "DatastoreGet",
            "authKey": auth_key,
            "collection": "libraryItem",
            "ids": [],
            "all": true
        });
        let body = post_json_single_url_resilient(
            &format!("{STREMIO_API_BASE}/datastoreGet"),
            &payload,
            10,
        )
        .await
        .context("failed to fetch datastoreGet")?;
        parse_cloud_library_response(&body)
    }

    /// Two-Way Sync: pushes added, updated, or removed `libraryItem` records back to Stremio Cloud
    /// (`POST https://api.strem.io/api/datastorePut`).
    pub async fn push_cloud_library_items(
        &self,
        auth_key: &str,
        changes: &[CloudLibraryPutItem],
    ) -> Result<()> {
        if auth_key.trim().is_empty() {
            return Err(anyhow!("cannot push to Stremio Cloud without authKey"));
        }
        if changes.is_empty() {
            return Ok(());
        }
        let payload = build_datastore_put_payload(auth_key.trim(), changes);
        let body = post_json_single_url_resilient(
            &format!("{STREMIO_API_BASE}/datastorePut"),
            &payload,
            10,
        )
        .await
        .context("failed to push datastorePut")?;
        if let Some(err_msg) = body
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(|v| v.as_str())
        {
            return Err(anyhow!("Stremio datastorePut error: {err_msg}"));
        }
        Ok(())
    }

    /// Lazily enriches missing `year`, `imdb_rating`, `background`, and `poster` on synced Stremio
    /// library items via local `CatalogCache` first, then bounded Cinemeta batches (chunks of 4,
    /// capped at `max_items.min(20)`) so background enrichment never floods the network.
    pub async fn enrich_missing_library_meta(
        &self,
        targets: &[(String, String)],
        max_items: usize,
    ) -> Vec<EnrichedMetaPatch> {
        let limit = max_items.min(20);
        if limit == 0 || targets.is_empty() {
            return Vec::new();
        }
        let cache = global_catalog_cache().read().clone();
        let mut patches = Vec::new();
        let mut remote_queue: Vec<(String, String)> = Vec::new();

        for (id, media_type) in targets.iter().take(limit) {
            if let Some(cached) = cache.get_detail(media_type, id) {
                let runtime_min = parse_runtime_minutes(cached.runtime.as_deref());
                patches.push(EnrichedMetaPatch {
                    id: id.clone(),
                    media_type: cached.media_type.clone(),
                    title: Some(cached.name),
                    poster: cached.poster,
                    background: cached.background,
                    year: cached.year.or(cached.release_info),
                    imdb_rating: cached.imdb_rating,
                    genres: cached.genres,
                    runtime_min,
                });
            } else if is_imdb_id(id) {
                remote_queue.push((id.clone(), media_type.clone()));
            }
        }

        for chunk in remote_queue.chunks(4) {
            let futs = chunk.iter().map(|(id, mt)| {
                let id_c = id.clone();
                let mt_c = mt.clone();
                async move {
                    let res = tokio::time::timeout(
                        Duration::from_secs(6),
                        self.fetch_meta_detail(&mt_c, &id_c),
                    )
                    .await;
                    match res {
                        Ok(Ok(detail)) => {
                            let runtime_min = parse_runtime_minutes(detail.runtime.as_deref());
                            Some(EnrichedMetaPatch {
                                id: id_c,
                                media_type: detail.media_type,
                                title: Some(detail.name),
                                poster: detail.poster,
                                background: detail.background,
                                year: detail.year.or(detail.release_info),
                                imdb_rating: detail.imdb_rating,
                                genres: detail.genres,
                                runtime_min,
                            })
                        }
                        _ => None,
                    }
                }
            });
            for patch in join_all(futs).await.into_iter().flatten() {
                patches.push(patch);
            }
        }

        patches
    }

    /// Fetches and validates a custom addon manifest URL (`manifest.json`).
    pub async fn fetch_addon_manifest(&self, raw_url: &str) -> Result<InstalledAddon> {
        let mut url = normalize_manifest_url(raw_url)
            .ok_or_else(|| anyhow!("invalid addon URL: {raw_url}"))?;
        if !url.to_ascii_lowercase().contains("manifest.json") {
            url = format!("{}/manifest.json", url.trim_end_matches('/'));
        }
        let body = fetch_json_single_url_resilient(&url, 8)
            .await
            .with_context(|| format!("failed to fetch addon manifest {url}"))?;
        parse_manifest_to_addon(&body, &url, false)
    }

    /// Fetches the 1:1 Stremio Official & Community Addons Directory in parallel
    /// (`official.json` + `community.json`, with `api.strem.io/addonscollection.json` fallback),
    /// merges [`curated_featured_addons()`] cleanly, caches in RAM for 30 minutes, and falls back
    /// gracefully to the 15 curated verified addons when offline.
    pub async fn fetch_addon_catalog_bundle(
        &self,
        force_refresh: bool,
    ) -> Result<AddonCatalogBundle> {
        if !force_refresh {
            if let Some(cached) = cached_addon_catalog_bundle() {
                return Ok(cached);
            }
        }
        let bundle = self
            .fetch_addon_catalog_bundle_from_urls(
                STREMIO_OFFICIAL_ADDON_CATALOG_URL,
                STREMIO_COMMUNITY_ADDON_CATALOG_URL,
                STREMIO_ADDONS_COLLECTION_FALLBACK_URL,
            )
            .await;
        if bundle.fetched_at.is_some() {
            *addon_catalog_bundle_cache().write() = Some(bundle.clone());
        }
        Ok(bundle)
    }

    async fn fetch_addon_catalog_bundle_from_urls(
        &self,
        official_url: &str,
        community_url: &str,
        community_fallback_url: &str,
    ) -> AddonCatalogBundle {
        let official_fut = async {
            fetch_json_single_url_resilient(official_url, 8)
                .await
                .ok()
                .map(|v| parse_addon_catalog_json(&v, true))
        };
        let community_fut = async {
            if let Ok(v) = fetch_json_single_url_resilient(community_url, 8).await {
                let parsed = parse_addon_catalog_json(&v, false);
                if !parsed.is_empty() {
                    return Some(parsed);
                }
            }
            fetch_json_single_url_resilient(community_fallback_url, 8)
                .await
                .ok()
                .map(|v| parse_addon_catalog_json(&v, false))
                .filter(|list| !list.is_empty())
        };

        let (official_opt, community_opt) = tokio::join!(official_fut, community_fut);
        let any_remote_ok = official_opt.is_some() || community_opt.is_some();
        let fetched_at = any_remote_ok.then(Instant::now);

        merge_addon_catalog_bundle(
            official_opt.unwrap_or_default(),
            community_opt.unwrap_or_default(),
            fetched_at,
        )
    }

    // ---------------- Generalized Addon & Cinemeta v3 Catalogs ----------------

    /// Generalized Stremio Addon Protocol catalog fetcher supporting ANY addon base URL,
    /// `catalog_id`, optional `genre`, and `skip` pagination.
    pub async fn fetch_addon_catalog(
        &self,
        addon_base_url: &str,
        media_type: &str,
        catalog_id: &str,
        genre: Option<&str>,
        skip: usize,
    ) -> Result<Vec<MetaSummary>> {
        let base_lower = addon_base_url.to_ascii_lowercase();
        if base_lower.contains("cinemeta.strem.io") || base_lower.contains("cinemeta-catalogs.strem.io") {
            return self
                .fetch_cinemeta_catalog(media_type, catalog_id, genre, skip)
                .await;
        }
        let url = build_addon_catalog_url(addon_base_url, media_type, catalog_id, genre, skip);
        let body = fetch_json_single_url_resilient(&url, 8)
            .await
            .with_context(|| format!("failed to fetch addon catalog {url}"))?;
        Ok(parse_cinemeta_catalog(&body, media_type))
    }

    /// Multi-mirror resilient Cinemeta v3 catalog fetcher supporting `top`, `imdbRating`, and `year`
    /// with optional `genre` and real `skip` pagination (50 items/page).
    pub async fn fetch_cinemeta_catalog(
        &self,
        media_type: &str,
        catalog_id: &str,
        genre: Option<&str>,
        skip: usize,
    ) -> Result<Vec<MetaSummary>> {
        let mt = if media_type.eq_ignore_ascii_case("series") {
            "series"
        } else {
            "movie"
        };
        let cat = catalog_id.trim();
        let cat_dir = format!("{CINEMETA_CATALOG_HOST}/{cat}");
        let mirrors = [
            build_addon_catalog_url(&cat_dir, mt, cat, genre, skip),
            build_addon_catalog_url(CINEMETA_BASE, mt, cat, genre, skip),
        ];
        let body = self.fetch_json_resilient(&mirrors).await?;
        Ok(parse_cinemeta_catalog(&body, mt))
    }

    pub async fn fetch_top_catalog_page(
        &self,
        media_type: &str,
        skip: usize,
    ) -> Result<Vec<MetaSummary>> {
        let items = self
            .fetch_cinemeta_catalog(media_type, "top", None, skip)
            .await?;
        if items.is_empty() && skip == 0 {
            return Err(anyhow!("Cinemeta top catalog returned empty metas for {media_type}"));
        }
        Ok(items)
    }

    pub async fn fetch_top_catalog(&self, media_type: &str) -> Result<Vec<MetaSummary>> {
        self.fetch_top_catalog_page(media_type, 0).await
    }

    pub async fn fetch_top_rated_catalog(
        &self,
        media_type: &str,
        genre: Option<&str>,
        skip: usize,
    ) -> Result<Vec<MetaSummary>> {
        self.fetch_cinemeta_catalog(media_type, "imdbRating", genre, skip)
            .await
    }

    pub async fn fetch_new_releases_catalog(
        &self,
        media_type: &str,
        year_genre: Option<&str>,
        skip: usize,
    ) -> Result<Vec<MetaSummary>> {
        self.fetch_cinemeta_catalog(media_type, "year", year_genre, skip)
            .await
    }

    pub async fn fetch_genre_catalog_page(
        &self,
        media_type: &str,
        genre: &str,
        skip: usize,
    ) -> Result<Vec<MetaSummary>> {
        self.fetch_cinemeta_catalog(media_type, "top", Some(genre), skip)
            .await
    }

    pub async fn fetch_genre_catalog(
        &self,
        media_type: &str,
        genre: &str,
    ) -> Result<Vec<MetaSummary>> {
        self.fetch_genre_catalog_page(media_type, genre, 0).await
    }

    pub async fn search_catalog(
        &self,
        media_type: &str,
        query: &str,
    ) -> Result<Vec<MetaSummary>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let mt = if media_type.eq_ignore_ascii_case("series") {
            "series"
        } else {
            "movie"
        };
        let encoded = urlencoding::encode(q);
        let mirrors = [
            format!("{CINEMETA_BASE}/catalog/{mt}/top/search={encoded}.json"),
            format!("{CINEMETA_LIVE_BASE}/catalog/{mt}/top/search={encoded}.json"),
        ];
        let body = self.fetch_json_resilient(&mirrors).await?;
        Ok(parse_cinemeta_catalog(&body, mt))
    }

    /// Searches Cinemeta Movies & Series concurrently and interleaves top matches.
    pub async fn search_all(&self, query: &str) -> Result<Vec<MetaSummary>> {
        self.search_multi_source(&[], query).await
    }

    /// Multi-source concurrent search:
    /// - Direct IMDb ID (`tt1234567`) exact resolution (movie + series)
    /// - Cinemeta Movies + Cinemeta Series
    /// - Up to 3 enabled non-Cinemeta search-capable user catalog addons (strict 5s timeout each)
    /// Deduplicated and relevance-ranked.
    pub async fn search_multi_source(
        &self,
        addons: &[InstalledAddon],
        query: &str,
    ) -> Result<Vec<MetaSummary>> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let encoded = urlencoding::encode(q).into_owned();
        let direct_imdb = extract_imdb_id(q);

        // Select up to 3 enabled non-Cinemeta search-capable addon catalogs
        let mut extra_targets: Vec<(String, String, String)> = Vec::new();
        for addon in addons {
            if !addon.enabled || addon.is_cinemeta() {
                continue;
            }
            if let Some(cat) = addon
                .catalogs
                .iter()
                .find(|c| c.supports_search && (c.catalog_type == "movie" || c.catalog_type == "series"))
                .or_else(|| addon.catalogs.iter().find(|c| c.supports_search))
            {
                let url = format!(
                    "{}/catalog/{}/{}/search={}.json",
                    addon.base_url(),
                    urlencoding::encode(&cat.catalog_type),
                    urlencoding::encode(&cat.id),
                    encoded
                );
                extra_targets.push((url, cat.catalog_type.clone(), addon.name.clone()));
                if extra_targets.len() >= 3 {
                    break;
                }
            }
        }

        let direct_fut = async {
            let mut hits = Vec::new();
            if let Some(ref imdb_id) = direct_imdb {
                let (m_res, s_res) = tokio::join!(
                    self.fetch_meta_detail("movie", imdb_id),
                    self.fetch_meta_detail("series", imdb_id)
                );
                if let Ok(m) = m_res {
                    hits.push(m.to_summary());
                }
                if let Ok(s) = s_res {
                    hits.push(s.to_summary());
                }
            }
            hits
        };

        let addons_fut = async {
            let futs = extra_targets.into_iter().map(|(url, mt, _name)| async move {
                match fetch_json_single_url_resilient(&url, SEARCH_ADDON_TIMEOUT_SECS).await {
                    Ok(body) => parse_cinemeta_catalog(&body, &mt),
                    Err(_) => Vec::new(),
                }
            });
            let mut out = Vec::new();
            for list in join_all(futs).await {
                out.extend(list);
            }
            out
        };

        let (direct_hits, movies_res, series_res, extra_hits) = tokio::join!(
            direct_fut,
            self.search_catalog("movie", q),
            self.search_catalog("series", q),
            addons_fut
        );

        let movies = movies_res.unwrap_or_default();
        let series = series_res.unwrap_or_default();
        let mut combined = Vec::with_capacity(
            direct_hits.len() + movies.len() + series.len() + extra_hits.len(),
        );
        combined.extend(direct_hits);
        let max_len = movies.len().max(series.len());
        for i in 0..max_len {
            if let Some(m) = movies.get(i) {
                combined.push(m.clone());
            }
            if let Some(s) = series.get(i) {
                combined.push(s.clone());
            }
        }
        combined.extend(extra_hits);

        Ok(rank_search_results(combined, q))
    }

    /// Synchronous `0ms` O(1) RAM lookup into the lazy-hydrated `MetaDetail` cache
    /// (ZERO UI-thread disk I/O on cache misses!).
    ///
    /// Note: returns cached entries even when stale so UI can hydrate instantaneously while
    /// [`fetch_meta_detail_fast`] refreshes stale entries from network in the background.
    pub fn cached_meta_detail(media_type: &str, id: &str) -> Option<MetaDetail> {
        let mt = if media_type.eq_ignore_ascii_case("series") {
            "series"
        } else {
            "movie"
        };
        get_meta_detail_mem_cache(mt, id)
    }

    /// Returns `true` when `(media_type, id)` is absent or stale in the in-memory `MetaDetail`
    /// cache (`2 hours` TTL for `series`, `24 hours` TTL for `movie`).
    pub fn is_meta_detail_stale(media_type: &str, id: &str) -> bool {
        crate::api::stremio::is_meta_detail_stale(media_type, id)
    }

    /// Cache-first Quick-Preview & Detail loader with per-entry freshness TTL enforcement and
    /// single-flight in-flight coalescing (simultaneous Hover + Detail opens share 1 HTTP fetch):
    /// - Fresh in cache (`< 2h` for `series`, `< 24h` for `movie`) with rich metadata -> returns immediately (`0ms`).
    /// - Stale or missing -> coalesces concurrent callers, fetches fresh metadata from Cinemeta,
    ///   and updates both memory & disk caches (gracefully falling back to stale cache if offline).
    pub async fn fetch_meta_detail_fast(&self, media_type: &str, id: &str) -> Result<MetaDetail> {
        if let Some(fresh) = fresh_cached_meta_detail_for_fast(media_type, id) {
            return Ok(fresh);
        }
        let mt = if media_type.eq_ignore_ascii_case("series") {
            "series"
        } else {
            "movie"
        };
        let key = format!("{mt}:{}", id.trim().to_ascii_lowercase());
        coalesce_meta_detail_flight(key, || self.fetch_meta_detail(mt, id)).await
    }

    pub async fn fetch_meta_detail(&self, media_type: &str, id: &str) -> Result<MetaDetail> {
        let mt = if media_type.eq_ignore_ascii_case("series") {
            "series"
        } else {
            "movie"
        };
        let encoded_id = urlencoding::encode(id.trim());
        let mirrors = [
            format!("{CINEMETA_BASE}/meta/{mt}/{encoded_id}.json"),
            format!("{CINEMETA_LIVE_BASE}/meta/{mt}/{encoded_id}.json"),
        ];
        match self.fetch_json_resilient(&mirrors).await {
            Ok(body) => {
                let detail = parse_cinemeta_detail(&body, mt)?;
                put_meta_detail_mem_cache(detail.clone());
                {
                    let mut cache = global_catalog_cache().write();
                    cache.put_detail(detail.clone());
                }
                schedule_catalog_cache_disk_save();
                Ok(detail)
            }
            Err(err) => {
                if let Some(cached) = Self::cached_meta_detail(mt, id) {
                    Ok(cached)
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Fetches released recent movies/series for Home `"Yeni Çıkanlar"`:
    /// - Primary: IMDb Advanced Discover (`Recent2025_2026`, `NewestDesc`, `releaseDateRange.end <= today`,
    ///   `min_votes >= 500`) so unreleased upcoming blockbusters with 0 streams never appear.
    /// - Fallback: Cinemeta `year` catalog filtered cleanly to exclude future/unrated unreleased titles.
    async fn fetch_released_new_releases(&self, media_type: &str) -> Result<Vec<MetaSummary>> {
        let today = Utc::now().date_naive();
        let query = build_home_new_releases_query(media_type);
        if let Ok(page) = super::discover::fetch_imdb_advanced_discover(&query).await {
            let released: Vec<MetaSummary> = page
                .items
                .into_iter()
                .filter(|m| !is_future_release_date(m.release_info.as_deref(), today))
                .collect();
            if !released.is_empty() {
                return Ok(released);
            }
        }

        let raw = self.fetch_new_releases_catalog(media_type, None, 0).await?;
        Ok(filter_released_new_releases(raw, today))
    }

    /// Fetches rich Netflix × Prime Video Home screen catalogs concurrently across Cinemeta mirrors:
    /// - 5 curated Hero Slides with backdrops (`hero_slides` + `hero`)
    /// - Trending Movies & Popular Series (`top`)
    /// - Top Rated Movies & Series (`imdbRating`)
    /// - New Releases Movies & Series (released recent IMDb hits capped at today, Cinemeta fallback)
    /// - Curated Genre Rails (`scifi_thriller`, `action_adventure`, `crime_drama`, `animation_picks`)
    /// Persists to `%APPDATA%\aether-gpui\catalog_cache.json` and falls back per-rail to cache!
    pub async fn fetch_home_bundle(&self) -> Result<HomeCatalogBundle> {
        let today = Utc::now().date_naive();
        // Shared concurrency limiter (8 in-flight max over our pooled H2 client) so the 6
        // independent Cinemeta genre rails overlap directly with Wave 1 & Hero slide enrichment!
        let sem = Arc::new(tokio::sync::Semaphore::new(8));

        let cached_home = global_catalog_cache().read().home_bundle.clone();

        // Branch B: 6 independent Cinemeta genre rails launched immediately at T=0 alongside Wave 1
        let genre_rails_fut = async {
            let fetch_genre_bounded = |mt: &'static str, genre: &'static str| {
                let sem = Arc::clone(&sem);
                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    self.fetch_genre_catalog(mt, genre).await
                }
            };
            tokio::join!(
                fetch_genre_bounded("movie", "Sci-Fi"),
                fetch_genre_bounded("movie", "Thriller"),
                fetch_genre_bounded("movie", "Action"),
                fetch_genre_bounded("series", "Crime"),
                fetch_genre_bounded("movie", "Animation"),
                fetch_genre_bounded("series", "Animation"),
            )
        };

        // Branch A: Primary Wave-1 rails -> 5 Hero Slide enrichments via `fetch_meta_detail_fast`
        let primary_and_hero_fut = async {
            let fetch_top_bounded = |mt: &'static str| {
                let sem = Arc::clone(&sem);
                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    self.fetch_top_catalog(mt).await
                }
            };
            let fetch_top_rated_bounded = |mt: &'static str| {
                let sem = Arc::clone(&sem);
                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    self.fetch_top_rated_catalog(mt, None, 0).await
                }
            };
            let fetch_new_bounded = |mt: &'static str| {
                let sem = Arc::clone(&sem);
                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    self.fetch_released_new_releases(mt).await
                }
            };

            let (
                movies_res,
                series_res,
                top_rated_movies_res,
                top_rated_series_res,
                new_movies_res,
                new_series_res,
            ) = tokio::join!(
                fetch_top_bounded("movie"),
                fetch_top_bounded("series"),
                fetch_top_rated_bounded("movie"),
                fetch_top_rated_bounded("series"),
                fetch_new_bounded("movie"),
                fetch_new_bounded("series"),
            );

            let pick_or_cache = |res: Result<Vec<MetaSummary>>,
                                 fallback: Option<&Vec<MetaSummary>>|
             -> Vec<MetaSummary> {
                match res {
                    Ok(list) if !list.is_empty() => list,
                    _ => fallback.cloned().unwrap_or_default(),
                }
            };

            let trending_movies = pick_or_cache(
                movies_res,
                cached_home.as_ref().map(|c| &c.trending_movies),
            );
            let popular_series = pick_or_cache(
                series_res,
                cached_home.as_ref().map(|c| &c.popular_series),
            );
            let top_rated_movies = pick_or_cache(
                top_rated_movies_res,
                cached_home.as_ref().map(|c| &c.top_rated_movies),
            );
            let top_rated_series = pick_or_cache(
                top_rated_series_res,
                cached_home.as_ref().map(|c| &c.top_rated_series),
            );
            let cached_new_movies = cached_home
                .as_ref()
                .map(|c| filter_released_new_releases(c.new_releases_movies.clone(), today));
            let cached_new_series = cached_home
                .as_ref()
                .map(|c| filter_released_new_releases(c.new_releases_series.clone(), today));
            let new_releases_movies = pick_or_cache(new_movies_res, cached_new_movies.as_ref());
            let new_releases_series = pick_or_cache(new_series_res, cached_new_series.as_ref());

            if trending_movies.is_empty() && popular_series.is_empty() {
                return Err(anyhow!(
                    "Cinemeta kataloguna ulaşılamadı. İnternet bağlantınızı kontrol edip yeniden deneyin."
                ));
            }

            let mut hero_candidates: Vec<MetaSummary> = Vec::new();
            let mut hero_seen: HashSet<String> = HashSet::new();
            for m in trending_movies
                .iter()
                .filter(|m| m.background.is_some() && m.imdb_rating.is_some())
                .take(3)
                .chain(
                    popular_series
                        .iter()
                        .filter(|s| s.background.is_some() && s.imdb_rating.is_some())
                        .take(2),
                )
                .chain(trending_movies.iter().take(5))
                .chain(popular_series.iter().take(3))
            {
                if hero_seen.insert(format!("{}:{}", m.media_type, m.id)) {
                    hero_candidates.push(m.clone());
                    if hero_candidates.len() >= 5 {
                        break;
                    }
                }
            }

            let hero_futs = hero_candidates.iter().map(|cand| {
                let sem = Arc::clone(&sem);
                async move {
                    let _permit = sem.acquire_owned().await.ok();
                    match self.fetch_meta_detail_fast(&cand.media_type, &cand.id).await {
                        Ok(detail) => (detail, true),
                        Err(_) => (cand.to_fallback_detail(), false),
                    }
                }
            });
            let hero_slides_fetched = join_all(hero_futs).await;

            Ok((
                trending_movies,
                popular_series,
                top_rated_movies,
                top_rated_series,
                new_releases_movies,
                new_releases_series,
                hero_slides_fetched,
            ))
        };

        let (
            primary_res,
            (scifi_res, thriller_res, action_res, crime_res, anim_movies_res, anim_series_res),
        ) = tokio::join!(primary_and_hero_fut, genre_rails_fut);

        let (
            trending_movies,
            popular_series,
            top_rated_movies,
            top_rated_series,
            new_releases_movies,
            new_releases_series,
            hero_slides_fetched,
        ) = primary_res?;

        let pick_or_cache = |res: Result<Vec<MetaSummary>>,
                             fallback: Option<&Vec<MetaSummary>>|
         -> Vec<MetaSummary> {
            match res {
                Ok(list) if !list.is_empty() => list,
                _ => fallback.cloned().unwrap_or_default(),
            }
        };

        let interleave_dedup = |a: Vec<MetaSummary>, b: Vec<MetaSummary>| -> Vec<MetaSummary> {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            let max_len = a.len().max(b.len());
            for i in 0..max_len {
                if let Some(x) = a.get(i) {
                    if seen.insert(format!("{}:{}", x.media_type, x.id)) {
                        out.push(x.clone());
                    }
                }
                if let Some(y) = b.get(i) {
                    if seen.insert(format!("{}:{}", y.media_type, y.id)) {
                        out.push(y.clone());
                    }
                }
            }
            out
        };

        let scifi_thriller_live = interleave_dedup(
            scifi_res.unwrap_or_default(),
            thriller_res.unwrap_or_default(),
        );
        let scifi_thriller = if !scifi_thriller_live.is_empty() {
            scifi_thriller_live
        } else {
            cached_home
                .as_ref()
                .map(|c| c.scifi_thriller.clone())
                .unwrap_or_default()
        };

        let action_adventure = pick_or_cache(
            action_res,
            cached_home.as_ref().map(|c| &c.action_adventure),
        );
        let crime_drama = pick_or_cache(
            crime_res,
            cached_home.as_ref().map(|c| &c.crime_drama),
        );
        let anim_live = interleave_dedup(
            anim_movies_res.unwrap_or_default(),
            anim_series_res.unwrap_or_default(),
        );
        let animation_picks = if !anim_live.is_empty() {
            anim_live
        } else {
            cached_home
                .as_ref()
                .map(|c| c.animation_picks.clone())
                .unwrap_or_default()
        };

        let hero_slides = if !hero_slides_fetched.is_empty() {
            let mut out = Vec::with_capacity(hero_slides_fetched.len());
            for (slide, fetched_live) in hero_slides_fetched {
                if fetched_live && has_rich_preview_metadata(&slide) {
                    put_meta_detail_mem_cache(slide.clone());
                }
                out.push(slide);
            }
            out
        } else {
            cached_home
                .as_ref()
                .map(|c| c.hero_slides.clone())
                .unwrap_or_default()
        };
        let hero = hero_slides
            .first()
            .cloned()
            .or_else(|| cached_home.and_then(|c| c.hero));

        let bundle = HomeCatalogBundle {
            hero,
            hero_slides,
            trending_movies,
            popular_series,
            top_rated_movies,
            top_rated_series,
            new_releases_movies,
            new_releases_series,
            scifi_thriller,
            action_adventure,
            crime_drama,
            animation_picks,
        };
        {
            let mut cache = global_catalog_cache().write();
            cache.home_bundle = Some(bundle.clone());
            cache.updated_at = Utc::now();
        }
        schedule_catalog_cache_disk_save();

        Ok(bundle)
    }

    // ---------------- Progressive & Parallel Stream Aggregator ----------------

    /// Fast progressive stream aggregator designed for users with 70+ synced Stremio addons:
    /// - Skips dead addons currently cooling down in [`global_addon_circuit_breaker`] (`0ms`).
    /// - Prioritizes fast Debrid / Torrentio / Comet / MediaFusion / healthy addons FIRST.
    /// - Caps concurrency via `tokio::sync::Semaphore(14)` with a fast `4.5s` per-addon timeout
    ///   over shared pooled HTTP/2+IPv4 sockets (eliminating the 77-addon TLS handshake storm!).
    /// - Emits incremental [`AddonStreamFetchReport`] snapshots through `on_update` as soon as
    ///   the fastest addons reply (`~300–600ms`) so top streams appear nearly instantly!
    ///
    /// Backwards-compatible wrapper that keeps Debrid addons enabled (`include_debrid = true`).
    pub async fn fetch_streams_progressive(
        &self,
        addons: &[InstalledAddon],
        media_type: &str,
        video_id: &str,
        on_update: impl Fn(AddonStreamFetchReport) + Send + Sync + 'static,
    ) -> AddonStreamFetchReport {
        self.fetch_streams_progressive_filtered(addons, media_type, video_id, true, on_update)
            .await
    }

    /// Two-Wave Fast-First Progressive Stream Scheduler with Debrid filtering & smarter circuit breaker:
    /// - **Wave-0 (Tier 0 — Elite Free / Core)**: dedicated `Semaphore(16)` (never starved by Tier 1/2),
    ///   `2,500ms` per-addon timeout, `750ms` staggered HTTP/1.1 backup. Excludes `*.herokuapp.com` and
    ///   addons demoted after 3 consecutive empty/404 lookups.
    /// - Emits a progressive callback on the VERY FIRST non-empty stream batch (`~25–150ms`) AND
    ///   immediately when all Wave-0 tasks finish with `tier0_complete = true` (even while Wave-1 runs!).
    /// - **Wave-1 (Tier 1/2/3)**: separate `Semaphore(10)`, `3,000ms` per-addon timeout, and a hard
    ///   `3,500ms` total Wave-1 deadline after Wave-0 finishes (cancelling remaining stragglers cleanly).
    pub async fn fetch_streams_progressive_filtered(
        &self,
        addons: &[InstalledAddon],
        media_type: &str,
        video_id: &str,
        include_debrid: bool,
        on_update: impl Fn(AddonStreamFetchReport) + Send + Sync + 'static,
    ) -> AddonStreamFetchReport {
        let mut eligible: Vec<InstalledAddon> = Vec::new();
        let mut skipped_debrid_addons = 0usize;
        for addon in addons {
            if !addon.supports_stream() || !addon.supports_type(media_type) {
                continue;
            }
            if !include_debrid && addon.is_debrid_addon() {
                skipped_debrid_addons += 1;
                continue;
            }
            eligible.push(addon.clone());
        }

        let mut report = AddonStreamFetchReport {
            skipped_debrid_addons,
            ..Default::default()
        };

        if eligible.is_empty() {
            report.tier0_complete = true;
            if skipped_debrid_addons > 0 {
                on_update(report.clone());
            }
            return report;
        }

        let mut wave0_targets: Vec<(usize, InstalledAddon)> = Vec::new();
        let mut wave1_targets: Vec<(u8, usize, InstalledAddon)> = Vec::new();

        {
            let breaker = global_addon_circuit_breaker().read();
            for (orig_idx, addon) in eligible.into_iter().enumerate() {
                let key = FailedAddonTracker::key_for_addon(&addon);
                if breaker.is_open(&key) {
                    let reason = if breaker.is_hard_open(&key) {
                        CIRCUIT_BREAKER_SKIP_REASON_HARD
                    } else {
                        CIRCUIT_BREAKER_SKIP_REASON
                    };
                    report.addon_results.push(AddonQueryStatus {
                        addon_id: addon.id,
                        addon_name: addon.name,
                        ok: false,
                        stream_count: 0,
                        latency_ms: 0,
                        error: Some(reason.to_string()),
                    });
                } else {
                    let prior_fails = breaker.consecutive_failures(&key);
                    let is_demoted = breaker.is_demoted(&key);
                    let tier = stream_addon_priority_tier_full(
                        &addon,
                        prior_fails,
                        is_demoted,
                        include_debrid,
                    );
                    if tier == 0 {
                        wave0_targets.push((orig_idx, addon));
                    } else {
                        wave1_targets.push((tier, orig_idx, addon));
                    }
                }
            }
        }

        if wave0_targets.is_empty() && wave1_targets.is_empty() {
            report.tier0_complete = true;
            on_update(report.clone());
            return report;
        }

        wave0_targets.sort_by_key(|(orig_idx, _)| *orig_idx);
        wave1_targets.sort_by_key(|(tier, orig_idx, _)| (*tier, *orig_idx));

        let encoded_id = urlencoding::encode(video_id.trim()).into_owned();
        let mt = media_type.to_ascii_lowercase();

        let wave0_sem = Arc::new(tokio::sync::Semaphore::new(STREAM_WAVE0_MAX_CONCURRENCY));
        let wave1_sem = Arc::new(tokio::sync::Semaphore::new(STREAM_WAVE1_MAX_CONCURRENCY));
        let wave0_timeout = Duration::from_millis(STREAM_WAVE0_TIMEOUT_MS);
        let wave0_backup_delay = Duration::from_millis(STREAM_WAVE0_HTTP1_BACKUP_DELAY_MS);
        let wave1_timeout = Duration::from_millis(STREAM_WAVE1_TIMEOUT_MS);
        let wave1_backup_delay = Duration::from_millis(STREAM_WAVE1_HTTP1_BACKUP_DELAY_MS);

        let build_task = |addon: InstalledAddon,
                          sem: Arc<tokio::sync::Semaphore>,
                          mt: String,
                          encoded_id: String,
                          timeout: Duration,
                          backup_delay: Duration| async move {
            let _permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => {
                    return (
                        Vec::new(),
                        AddonQueryStatus {
                            addon_id: addon.id,
                            addon_name: addon.name,
                            ok: false,
                            stream_count: 0,
                            latency_ms: 0,
                            error: Some("Semaphore closed".to_string()),
                        },
                    );
                }
            };
            let url = format!("{}/stream/{}/{}.json", addon.base_url(), mt, encoded_id);
            let cb_key = FailedAddonTracker::key_for_addon(&addon);
            let started = Instant::now();
            let outcome = fetch_stream_addon_json_pooled(&url, timeout, backup_delay).await;
            let latency_ms = started.elapsed().as_millis() as u64;

            match outcome {
                Ok(json) => {
                    let streams = parse_addon_streams_response(&json, &addon.id, &addon.name);
                    let count = streams.len();
                    if count == 0 {
                        global_addon_circuit_breaker()
                            .write()
                            .record_empty_or_404(&cb_key);
                    } else {
                        global_addon_circuit_breaker()
                            .write()
                            .record_success(&cb_key);
                    }
                    (
                        streams,
                        AddonQueryStatus {
                            addon_id: addon.id,
                            addon_name: addon.name,
                            ok: true,
                            stream_count: count,
                            latency_ms,
                            error: None,
                        },
                    )
                }
                Err(err) => {
                    let msg = err.message();
                    match err {
                        StreamAddonFetchError::HardCircuitTripping(_) => {
                            global_addon_circuit_breaker()
                                .write()
                                .record_hard_failure(&cb_key, Some(msg.clone()));
                        }
                        StreamAddonFetchError::CircuitTripping { .. } => {
                            global_addon_circuit_breaker()
                                .write()
                                .record_failure(&cb_key, Some(msg.clone()));
                        }
                        StreamAddonFetchError::EmptyOr404(_) => {
                            global_addon_circuit_breaker()
                                .write()
                                .record_empty_or_404(&cb_key);
                        }
                        StreamAddonFetchError::NonTripping(_) => {}
                    }
                    (
                        Vec::new(),
                        AddonQueryStatus {
                            addon_id: addon.id,
                            addon_name: addon.name,
                            ok: false,
                            stream_count: 0,
                            latency_ms,
                            error: Some(msg),
                        },
                    )
                }
            }
        };

        let mut wave0_futs = FuturesUnordered::new();
        for (_, addon) in wave0_targets {
            wave0_futs.push(build_task(
                addon,
                Arc::clone(&wave0_sem),
                mt.clone(),
                encoded_id.clone(),
                wave0_timeout,
                wave0_backup_delay,
            ));
        }

        let mut wave1_futs = FuturesUnordered::new();
        for (_, _, addon) in wave1_targets {
            wave1_futs.push(build_task(
                addon,
                Arc::clone(&wave1_sem),
                mt.clone(),
                encoded_id.clone(),
                wave1_timeout,
                wave1_backup_delay,
            ));
        }

        let mut wave0_done = wave0_futs.is_empty();
        report.tier0_complete = wave0_done;
        let mut wave1_released = wave0_done;
        let mut wave1_deadline: Option<tokio::time::Instant> =
            if wave0_done && !wave1_futs.is_empty() {
                Some(tokio::time::Instant::now() + Duration::from_millis(STREAM_WAVE1_DEADLINE_MS))
            } else {
                None
            };

        let headstart_sleep = tokio::time::sleep(Duration::from_millis(40));
        tokio::pin!(headstart_sleep);

        let mut emitted_first_streams = false;
        let mut last_emit = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let mut completed_active = 0usize;
        let mut dirty_since_emit = false;

        loop {
            if wave0_done && wave1_futs.is_empty() {
                break;
            }

            let deadline_fut = async {
                match wave1_deadline {
                    Some(dl) => tokio::time::sleep_until(dl).await,
                    None => std::future::pending::<()>().await,
                }
            };

            tokio::select! {
                biased;

                opt = wave0_futs.next(), if !wave0_done => {
                    match opt {
                        Some((streams, status)) => {
                            completed_active += 1;
                            let got_streams = !streams.is_empty();
                            report.streams.extend(streams);
                            report.addon_results.push(status);
                            dirty_since_emit = true;

                            let just_finished_wave0 = wave0_futs.is_empty();
                            if just_finished_wave0 {
                                wave0_done = true;
                                report.tier0_complete = true;
                                wave1_released = true;
                                if !wave1_futs.is_empty() {
                                    wave1_deadline = Some(
                                        tokio::time::Instant::now()
                                            + Duration::from_millis(STREAM_WAVE1_DEADLINE_MS),
                                    );
                                }
                            }

                            let should_emit = if just_finished_wave0 {
                                if got_streams {
                                    emitted_first_streams = true;
                                }
                                true
                            } else if got_streams && !emitted_first_streams {
                                emitted_first_streams = true;
                                true
                            } else if got_streams && last_emit.elapsed() >= Duration::from_millis(120) {
                                true
                            } else {
                                false
                            };

                            if should_emit {
                                on_update(report.clone());
                                last_emit = Instant::now();
                                dirty_since_emit = false;
                            }
                        }
                        None => {
                            wave0_done = true;
                            report.tier0_complete = true;
                            wave1_released = true;
                            if !wave1_futs.is_empty() {
                                wave1_deadline = Some(
                                    tokio::time::Instant::now()
                                        + Duration::from_millis(STREAM_WAVE1_DEADLINE_MS),
                                );
                            }
                            on_update(report.clone());
                            last_emit = Instant::now();
                            dirty_since_emit = false;
                        }
                    }
                }

                _ = &mut headstart_sleep, if !wave1_released => {
                    wave1_released = true;
                }

                opt = wave1_futs.next(), if wave1_released && !wave1_futs.is_empty() => {
                    if let Some((streams, status)) = opt {
                        completed_active += 1;
                        let got_streams = !streams.is_empty();
                        report.streams.extend(streams);
                        report.addon_results.push(status);
                        dirty_since_emit = true;

                        let should_emit = if got_streams && !emitted_first_streams {
                            emitted_first_streams = true;
                            true
                        } else if got_streams && last_emit.elapsed() >= Duration::from_millis(120) {
                            true
                        } else {
                            completed_active % 8 == 0
                                && last_emit.elapsed() >= Duration::from_millis(250)
                        };

                        if should_emit {
                            on_update(report.clone());
                            last_emit = Instant::now();
                            dirty_since_emit = false;
                        }
                    }
                }

                _ = deadline_fut, if wave1_deadline.is_some() => {
                    // Hard Wave-1 total deadline reached: drop remaining straggler futures cleanly
                    wave1_futs.clear();
                    break;
                }
            }
        }

        report.tier0_complete = true;
        if dirty_since_emit {
            on_update(report.clone());
        }
        report
    }

    /// Queries enabled stream-capable addons concurrently (bounded by `Semaphore(14)`, `4.5s`
    /// per-addon timeout, pooled HTTP/2+IPv4 client, and Dead-Addon Circuit Breaker) and returns
    /// the combined [`AddonStreamFetchReport`]. Backwards-compatible wrapper over
    /// [`Self::fetch_streams_progressive`].
    pub async fn fetch_streams_parallel(
        &self,
        addons: &[InstalledAddon],
        media_type: &str,
        video_id: &str,
    ) -> AddonStreamFetchReport {
        self.fetch_streams_progressive(addons, media_type, video_id, |_| {})
            .await
    }

    // ---------------- Parallel Addon Health & Latency Scanner ----------------

    /// Pings every installed addon's `manifest.json` in parallel with Happy-Eyeballs IPv4 racing,
    /// measuring exact `latency_ms` and verifying strict JSON manifest integrity.
    pub async fn scan_addons_health(&self, addons: &[InstalledAddon]) -> Vec<AddonHealthResult> {
        let futures = addons.iter().cloned().map(|addon| async move {
            let started = Instant::now();
            let outcome = tokio::time::timeout(
                Duration::from_secs(HEALTH_SCAN_TIMEOUT_SECS),
                fetch_text_resilient_for_health(&addon.transport_url, HEALTH_SCAN_TIMEOUT_SECS),
            )
            .await;
            let latency_ms = started.elapsed().as_millis() as u64;

            match outcome {
                Ok(Ok((code, body))) => classify_addon_manifest_response(
                    &addon.id,
                    &addon.name,
                    &addon.transport_url,
                    Some(code),
                    Some(&body),
                    latency_ms,
                    false,
                    None,
                ),
                Ok(Err(err)) => {
                    let msg = err.to_string();
                    let timed_out = msg.to_ascii_lowercase().contains("timed out");
                    classify_addon_manifest_response(
                        &addon.id,
                        &addon.name,
                        &addon.transport_url,
                        None,
                        None,
                        latency_ms,
                        timed_out,
                        if timed_out { None } else { Some("network error") },
                    )
                }
                Err(_) => classify_addon_manifest_response(
                    &addon.id,
                    &addon.name,
                    &addon.transport_url,
                    None,
                    None,
                    latency_ms,
                    true,
                    None,
                ),
            }
        });

        join_all(futures).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes unit tests that mutate the process-global `global_addon_circuit_breaker()`
    /// so parallel `cargo test` threads never clear another test's failure streak mid-run.
    fn circuit_breaker_test_lock() -> parking_lot::MutexGuard<'static, ()> {
        static LOCK: OnceLock<parking_lot::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| parking_lot::Mutex::new(())).lock()
    }

    /// Serializes unit tests that mutate the process-global `CatalogCache` / `meta_detail_mem_cache()`.
    fn catalog_cache_test_lock() -> parking_lot::MutexGuard<'static, ()> {
        static LOCK: OnceLock<parking_lot::Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| parking_lot::Mutex::new(())).lock()
    }

    #[test]
    fn session_guest_and_persistence_roundtrip() {
        let dir = std::env::temp_dir().join(format!("aether-gpui-sess-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("session.json");

        let mut sess = StremioSession::guest();
        assert!(!sess.is_authenticated());
        assert!(sess.addons.iter().any(|a| a.name == "Cinemeta"));
        assert!(!sess.stream_addons().is_empty());

        sess.auth_key = "test-auth-key".to_string();
        sess.email = "cinema@aether.dev".to_string();
        sess.save_to(&path).expect("save session");

        let loaded = StremioSession::load_from(&path);
        assert!(loaded.is_authenticated());
        assert_eq!(loaded.email, "cinema@aether.dev");
        assert_eq!(loaded.addons.len(), sess.addons.len());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cinemeta_catalog_and_detail_parsers() {
        let catalog_json = json!({
            "metas": [
                {
                    "id": "tt15239678",
                    "type": "movie",
                    "name": "Dune: Part Two",
                    "imdbRating": "8.5",
                    "releaseInfo": "2024",
                    "genres": ["Action", "Adventure", "Drama", "Sci-Fi"]
                }
            ]
        });
        let items = parse_cinemeta_catalog(&catalog_json, "movie");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Dune: Part Two");
        assert_eq!(items[0].imdb_rating.as_deref(), Some("8.5"));
        assert!(items[0]
            .poster
            .as_deref()
            .unwrap()
            .contains("tt15239678"));

        let detail_json = json!({
            "meta": {
                "id": "tt16358384",
                "type": "series",
                "name": "Tulsa King",
                "imdbRating": "8.0",
                "releaseInfo": "2022–",
                "genres": ["Crime", "Drama"],
                "director": ["Taylor Sheridan"],
                "cast": ["Sylvester Stallone", "Andrea Savage"],
                "videos": [
                    { "id": "tt16358384:4:8", "season": 4, "episode": 8, "title": "Storm Front" },
                    { "id": "tt16358384:4:9", "season": 4, "episode": 9, "title": "Under New Management" },
                    { "id": "tt16358384:0:1", "season": 0, "episode": 1, "title": "Special" }
                ]
            }
        });
        let detail = parse_cinemeta_detail(&detail_json, "series").unwrap();
        assert_eq!(detail.name, "Tulsa King");
        assert_eq!(detail.seasons, vec![4]);
        assert_eq!(detail.episodes.len(), 2);
        assert_eq!(detail.cast[0].initials, "SS");
        let next = detail.next_episode(4, 8).unwrap();
        assert_eq!(next.episode, 9);
        assert_eq!(next.title, "Under New Management");
        assert_eq!(
            detail.logo.as_deref(),
            Some("https://images.metahub.space/logo/medium/tt16358384/img")
        );
        assert_eq!(
            items[0].logo.as_deref(),
            Some("https://images.metahub.space/logo/medium/tt15239678/img")
        );
    }

    #[test]
    fn metahub_logo_url_and_entity_decoding_preserves_image_urls() {
        // Metahub logo URL helper
        assert_eq!(
            metahub_logo_url("tt1234567").as_deref(),
            Some("https://images.metahub.space/logo/medium/tt1234567/img")
        );
        assert_eq!(metahub_logo_url("kitsu:43806"), None);
        assert_eq!(metahub_logo_url("tmdb:550"), None);
        assert_eq!(metahub_logo_url("tt123"), None);
        assert_eq!(metahub_logo_url(""), None);

        // Catalog decodes text fields while keeping URL `&` query params untouched
        let poster_url = "https://cdn.example.com/img?w=300&copy=1&amp=keep&apos=keep";
        let bg_url = "https://cdn.example.com/bg?w=1920&lt=2&gt=3";
        let logo_url = "https://cdn.example.com/logo?fmt=png&quot=1";
        let thumb_url = "https://cdn.example.com/ep1?w=640&nbsp=1&amp=raw";

        let cat_json = json!({
            "metas": [{
                "id": "tt7654321",
                "type": "series",
                "name": "Jujutsu &amp; Friends &mdash; O&apos;Clock",
                "poster": poster_url,
                "background": bg_url,
                "description": "&ldquo;A bold tale&rdquo; &amp; mystery.",
                "genres": ["Action &amp; Adventure", "Sci&#45;Fi"]
            }]
        });
        let cat = parse_cinemeta_catalog(&cat_json, "series");
        assert_eq!(cat.len(), 1);
        assert_eq!(cat[0].name, "Jujutsu & Friends — O'Clock");
        assert_eq!(cat[0].description.as_deref(), Some("\"A bold tale\" & mystery."));
        assert_eq!(cat[0].genres, vec!["Action & Adventure", "Sci-Fi"]);
        assert_eq!(cat[0].poster.as_deref(), Some(poster_url));
        assert_eq!(cat[0].background.as_deref(), Some(bg_url));
        assert_eq!(
            cat[0].logo.as_deref(),
            Some("https://images.metahub.space/logo/medium/tt7654321/img")
        );

        // Detail decodes cast/director/writer/episodes while leaving URL query params intact
        let detail_json = json!({
            "meta": {
                "id": "tt7654321",
                "type": "series",
                "name": "Law & Order: O&apos;Malley&rsquo;s Case",
                "poster": poster_url,
                "background": bg_url,
                "logo": logo_url,
                "description": "Jun&apos;ya Enoki &amp; Aya End&#244; face &ldquo;the storm&rdquo;&hellip;",
                "genres": ["Crime &amp; Mystery"],
                "director": ["D&apos;Angelo"],
                "writer": ["O&apos;Connor", "Aya End&#244;"],
                "cast": ["Jun&apos;ya Enoki", "Aya End&#244;"],
                "videos": [{
                    "id": "tt7654321:1:1",
                    "season": 1,
                    "episode": 1,
                    "title": "Chapter 1 &mdash; It&#39;s Time",
                    "thumbnail": thumb_url,
                    "overview": "Don&apos;t miss &ldquo;Law & Order&rdquo;."
                }]
            }
        });
        let detail = parse_cinemeta_detail(&detail_json, "series").unwrap();
        assert_eq!(detail.name, "Law & Order: O'Malley's Case");
        assert_eq!(
            detail.description.as_deref(),
            Some("Jun'ya Enoki & Aya Endô face \"the storm\"…")
        );
        assert_eq!(detail.genres, vec!["Crime & Mystery"]);
        assert_eq!(detail.director, vec!["D'Angelo"]);
        assert_eq!(detail.writer, vec!["O'Connor", "Aya Endô"]);
        assert_eq!(detail.cast[0].name, "Jun'ya Enoki");
        assert_eq!(detail.cast[1].name, "Aya Endô");
        assert_eq!(detail.episodes[0].title, "Chapter 1 — It's Time");
        assert_eq!(
            detail.episodes[0].overview.as_deref(),
            Some("Don't miss \"Law & Order\".")
        );
        // CRITICAL: URL query strings MUST stay byte-for-byte intact
        assert_eq!(detail.poster.as_deref(), Some(poster_url));
        assert_eq!(detail.background.as_deref(), Some(bg_url));
        assert_eq!(detail.logo.as_deref(), Some(logo_url));
        assert_eq!(detail.episodes[0].thumbnail.as_deref(), Some(thumb_url));
    }

    #[test]
    fn addon_health_classifier_flags_html_and_slow_and_healthy() {
        let ok = classify_addon_manifest_response(
            "cinemeta",
            "Cinemeta",
            "https://v3-cinemeta.strem.io/manifest.json",
            Some(200),
            Some(r#"{"id":"com.linvo.cinemeta","name":"Cinemeta","version":"3.0.13"}"#),
            42,
            false,
            None,
        );
        assert_eq!(ok.status, AddonHealthStatus::Healthy);
        assert_eq!(ok.code, AddonHealthCode::Ok);

        let slow = classify_addon_manifest_response(
            "slow",
            "SlowAddon",
            "https://slow.example/manifest.json",
            Some(200),
            Some(r#"{"id":"slow","name":"SlowAddon"}"#),
            1820,
            false,
            None,
        );
        assert_eq!(slow.status, AddonHealthStatus::Slow);

        let html_broken = classify_addon_manifest_response(
            "broken",
            "BrokenAddon",
            "https://broken.example/manifest.json",
            Some(200),
            Some("<!DOCTYPE html><html><title>502 Bad Gateway</title></html>"),
            120,
            false,
            None,
        );
        assert_eq!(html_broken.status, AddonHealthStatus::Error);
        assert_eq!(html_broken.code, AddonHealthCode::InvalidJsonHtml);
        assert!(html_broken.diagnostic.contains("Env: Failed to fetch"));

        let timeout = classify_addon_manifest_response(
            "dead",
            "DeadAddon",
            "https://dead.example/manifest.json",
            None,
            None,
            6000,
            true,
            None,
        );
        assert_eq!(timeout.status, AddonHealthStatus::Error);
        assert_eq!(timeout.code, AddonHealthCode::Timeout);
    }

    #[test]
    fn addon_collection_and_stream_parsers() {
        let col_json = json!({
            "result": {
                "addons": [
                    {
                        "transportUrl": "stremio://torrentio.strem.fun/lite/manifest.json",
                        "manifest": {
                            "id": "com.stremio.torrentio.lite",
                            "name": "Torrentio Lite",
                            "version": "0.0.15",
                            "resources": ["stream"],
                            "types": ["movie", "series"]
                        },
                        "flags": { "official": false }
                    }
                ]
            }
        });
        let addons = parse_addon_collection_response(&col_json).unwrap();
        assert_eq!(addons.len(), 1);
        assert_eq!(addons[0].base_url(), "https://torrentio.strem.fun/lite");
        assert!(addons[0].supports_stream());

        let streams_json = json!({
            "streams": [
                {
                    "name": "Torrentio\n4k",
                    "title": "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros.mkv\n👤 154 💾 1.66 GB",
                    "infoHash": "abcdef0123456789abcdef0123456789abcdef01",
                    "fileIdx": 0,
                    "behaviorHints": {
                        "filename": "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros.mkv"
                    }
                }
            ]
        });
        let streams = parse_addon_streams_response(&streams_json, "torrentio", "Torrentio Lite");
        assert_eq!(streams.len(), 1);
        assert!(matches!(
            streams[0].playable_target(),
            Some(StreamTarget::Torrent { file_idx: Some(0), .. })
        ));
    }

    #[test]
    fn catalog_cache_roundtrip_and_singular_genre_field() {
        let dir = std::env::temp_dir().join(format!("aether-gpui-catcache-{}", uuid::Uuid::new_v4()));
        let path = dir.join("catalog_cache.json");

        let detail_json = json!({
            "meta": {
                "imdb_id": "tt15239678",
                "type": "movie",
                "name": "Dune: Part Two",
                "genre": ["Action", "Adventure", "Drama"],
                "imdbRating": "8.4",
                "year": "2024"
            }
        });
        let detail = parse_cinemeta_detail(&detail_json, "movie").unwrap();
        assert_eq!(detail.genres, vec!["Action", "Adventure", "Drama"]);

        let mut cache = CatalogCache::default();
        cache.home_bundle = Some(HomeCatalogBundle {
            hero: Some(detail.clone()),
            hero_slides: vec![detail.clone()],
            trending_movies: vec![detail.to_summary()],
            popular_series: Vec::new(),
            ..Default::default()
        });
        cache.put_detail(detail);
        cache.save_to(&path).unwrap();

        let loaded = CatalogCache::load_from(&path);
        assert_eq!(loaded.home_bundle.as_ref().unwrap().trending_movies.len(), 1);
        assert_eq!(loaded.home_bundle.as_ref().unwrap().hero_slides.len(), 1);
        assert_eq!(loaded.get_detail("movie", "tt15239678").unwrap().name, "Dune: Part Two");

        // Legacy catalog_cache.json without new HomeCatalogBundle fields loads seamlessly
        let legacy_json = json!({
            "home_bundle": {
                "hero": null,
                "trending_movies": [],
                "popular_series": []
            },
            "details": {}
        });
        let legacy: CatalogCache = serde_json::from_value(legacy_json).unwrap();
        let hb = legacy.home_bundle.unwrap();
        assert!(hb.hero_slides.is_empty());
        assert!(hb.top_rated_movies.is_empty());
        assert!(hb.scifi_thriller.is_empty());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn stremio_cloud_library_video_id_and_datastore_put_parsing() {
        assert_eq!(parse_stremio_video_id("tt16358384:4:8"), Some((4, 8)));
        assert_eq!(format_stremio_episode_tag(4, 8), "S4 E8");
        assert_eq!(parse_stremio_video_id("tmdb:12345:2:5"), Some((2, 5)));
        assert_eq!(parse_stremio_video_id("kitsu:43806:12"), Some((1, 12)));
        assert_eq!(parse_stremio_video_id("tt15239678"), None);
        assert_eq!(parse_stremio_video_id("tt16358384:0:1"), None);
        assert_eq!(
            extract_imdb_id("https://www.imdb.com/title/tt15239678/"),
            Some("tt15239678".to_string())
        );

        let raw = json!({
            "result": [
                {
                    "_id": "tt16358384",
                    "name": "Tulsa King",
                    "type": "series",
                    "poster": "https://images.metahub.space/poster/medium/tt16358384/img",
                    "posterShape": "poster",
                    "year": "2022",
                    "removed": false,
                    "temp": false,
                    "_ctime": "2024-11-01T10:00:00.000Z",
                    "_mtime": "2025-02-10T21:15:00.000Z",
                    "state": {
                        "lastWatched": "2025-02-10T21:15:00.000Z",
                        "timeOffset": 1_240_000,
                        "duration": 2_400_000,
                        "timeWatched": 1_240_000,
                        "overallTimeWatched": 5_400_000,
                        "timesWatched": 0,
                        "flaggedWatched": 0,
                        "video_id": "tt16358384:4:8",
                        "watched": "tt16358384:4:7:1:eJwLAA==",
                        "noNotif": false
                    }
                },
                {
                    "_id": "tt15239678",
                    "name": "Dune: Part Two",
                    "type": "movie",
                    "removed": true,
                    "temp": true,
                    "ctime": "2025-01-12T12:00:00Z",
                    "mtime": "2025-02-11T18:30:00Z",
                    "state": {
                        "lastWatched": "2025-02-11T18:30:00Z",
                        "timeOffset": 900_000,
                        "duration": 9_960_000,
                        "timesWatched": 1,
                        "flaggedWatched": 1,
                        "video_id": "tt15239678"
                    }
                }
            ]
        });

        let parsed = parse_cloud_library_response(&raw).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "tt16358384");
        assert_eq!(parsed[0].poster_shape.as_deref(), Some("poster"));
        assert!(parsed[0].background.as_deref().unwrap().contains("tt16358384"));
        assert!(parsed[0].ctime.is_some());
        assert!(parsed[0].mtime.is_some());
        assert_eq!(parsed[0].state.video_id.as_deref(), Some("tt16358384:4:8"));
        assert_eq!(
            parsed[0].state.watched.as_deref(),
            Some("tt16358384:4:7:1:eJwLAA==")
        );
        assert_eq!(parsed[0].state.overall_time_watched, 5_400_000);
        assert!(!parsed[0].state.flagged_watched);

        assert!(parsed[1].removed && parsed[1].temp);
        assert!(parsed[1].state.flagged_watched);
        assert!(parsed[1].ctime.is_some());

        // Verify datastorePut payload serialization
        let put_item = CloudLibraryPutItem {
            id: "tt16358384".into(),
            name: "Tulsa King".into(),
            media_type: "series".into(),
            poster: parsed[0].poster.clone(),
            poster_shape: "poster".into(),
            removed: false,
            temp: false,
            ctime: parsed[0].ctime,
            mtime: parsed[0].mtime.unwrap(),
            state: CloudLibraryPutState {
                last_watched: parsed[0].state.last_watched,
                time_offset: 1_240_000,
                duration: 2_400_000,
                time_watched: 1_240_000,
                overall_time_watched: 5_400_000,
                times_watched: 0,
                flagged_watched: 0,
                video_id: Some("tt16358384:4:8".into()),
                watched: Some("tt16358384:4:7:1:eJwLAA==".into()),
                no_notif: false,
            },
            behavior_hints: serde_json::Map::new(),
        };
        let payload = build_datastore_put_payload("auth-123", &[put_item]);
        assert_eq!(payload["type"], "DatastorePut");
        assert_eq!(payload["collection"], "libraryItem");
        assert_eq!(payload["changes"][0]["_id"], "tt16358384");
        assert_eq!(payload["changes"][0]["state"]["video_id"], "tt16358384:4:8");
        assert_eq!(payload["changes"][0]["state"]["flaggedWatched"], 0);
        assert!(payload["changes"][0]["_ctime"].is_string());
        assert!(payload["changes"][0]["_mtime"].is_string());
    }

    #[test]
    fn stremio_link_api_and_get_user_parsers() {
        let create_json = json!({
            "result": {
                "success": true,
                "code": "Y8VT",
                "link": "https://link.stremio.com/Y8VT",
                "qrcode": "https://link.stremio.com/qr?data=https%3A%2F%2Flink.stremio.com%2FY8VT"
            }
        });
        let created = parse_link_create_response(&create_json).unwrap();
        assert_eq!(created.code, "Y8VT");
        assert_eq!(created.link, "https://link.stremio.com/Y8VT");
        assert!(created.qrcode.is_some());

        let pending_json = json!({
            "error": { "code": 101, "message": "Invalid or expired token" }
        });
        assert_eq!(
            parse_link_poll_response(&pending_json).unwrap(),
            LinkPollStatus::Pending
        );

        let auth_json = json!({ "result": { "authKey": "secret-key-xyz" } });
        assert_eq!(
            parse_link_poll_response(&auth_json).unwrap(),
            LinkPollStatus::Authorized {
                auth_key: "secret-key-xyz".into()
            }
        );

        let user_json = json!({
            "result": { "_id": "u-42", "email": "viewer@stremio.com", "fullname": "CinemaFan" }
        });
        let (email, uid, uname) = parse_user_profile_response(&user_json).unwrap();
        assert_eq!(email, "viewer@stremio.com");
        assert_eq!(uid.as_deref(), Some("u-42"));
        assert_eq!(uname.as_deref(), Some("CinemaFan"));

        let email_as_fullname = json!({
            "result": { "_id": "u-43", "email": "cinema_fan@example.com", "fullname": "cinema_fan@example.com" }
        });
        let (_, _, uname_rejected) = parse_user_profile_response(&email_as_fullname).unwrap();
        assert_eq!(uname_rejected, None);
    }

    #[test]
    fn session_display_username_never_exposes_email_or_at_sign() {
        // 1. Fullname present -> shows fullname
        let mut s = StremioSession::guest();
        s.email = "cinema_fan@example.com".to_string();
        s.username = Some("  CinemaFan  ".to_string());
        assert_eq!(s.display_username(), "CinemaFan");
        assert!(!s.display_username().contains('@'));

        // 2. Fullname absent -> strips @example.com
        s.username = None;
        assert_eq!(s.display_username(), "cinema_fan");
        assert!(!s.display_username().contains('@'));

        // 3. Fullname containing '@' rejected -> falls back to local part of email
        s.username = Some("cinema_fan@example.com".to_string());
        assert_eq!(s.display_username(), "cinema_fan");

        // 4. Blank username & empty email -> fallback "Kullanıcı"
        s.username = Some("   ".to_string());
        s.email.clear();
        assert_eq!(s.display_username(), "Kullanıcı");

        // 5. Email starting with '@' -> fallback "Kullanıcı"
        s.username = None;
        s.email = "@example.com".to_string();
        assert_eq!(s.display_username(), "Kullanıcı");

        // 6. Logout clears username too
        s.username = Some("CinemaFan".to_string());
        s.email = "cinema_fan@example.com".to_string();
        s.auth_key = "tok".to_string();
        s.logout_to_guest();
        assert!(s.username.is_none());
        assert!(s.email.is_empty());
        assert_eq!(s.display_username(), "Kullanıcı");
    }

    #[test]
    fn manifest_catalog_parsing_session_discovery_and_legacy_session_compat() {
        let manifest = json!({
            "id": "org.community.cyberflix",
            "name": "Cyberflix Catalogs",
            "version": "1.4.2",
            "resources": ["catalog", "meta"],
            "types": ["movie", "series"],
            "catalogs": [
                {
                    "type": "movie",
                    "id": "netflix_movies",
                    "name": "Netflix",
                    "extra": [
                        { "name": "genre", "options": ["Action", "Sci-Fi"] },
                        { "name": "skip" },
                        { "name": "search" }
                    ]
                },
                {
                    "type": "series",
                    "id": "search_only",
                    "name": "Search Only",
                    "extra": [
                        { "name": "search", "isRequired": true }
                    ]
                }
            ]
        });

        let addon =
            parse_manifest_to_addon(&manifest, "https://cyber.example/manifest.json", false)
                .unwrap();
        assert_eq!(addon.catalog_defs().len(), 2);
        assert!(addon.catalog_defs()[0].is_browsable());
        assert!(addon.catalog_defs()[0].supports_search);
        assert!(addon.catalog_defs()[0].supports_skip);
        assert_eq!(addon.catalog_defs()[0].genres, vec!["Action", "Sci-Fi"]);
        assert!(!addon.catalog_defs()[1].is_browsable());
        assert!(addon.catalog_defs()[1].supports_search);

        let mut sess = StremioSession::guest();
        sess.add_or_update_addon(addon);
        assert!(sess.catalog_addons().len() >= 2);
        let movie_cats = sess.discoverable_catalogs(Some("movie"));
        assert!(movie_cats[0].is_cinemeta);
        assert!(movie_cats
            .iter()
            .any(|c| c.addon_id == "org.community.cyberflix" && c.catalog.id == "netflix_movies"));
        assert!(!movie_cats.iter().any(|c| c.catalog.id == "search_only"));

        // Catalog URL builder
        assert_eq!(
            build_addon_catalog_url("https://v3-cinemeta.strem.io", "movie", "top", None, 0),
            "https://v3-cinemeta.strem.io/catalog/movie/top.json"
        );
        assert_eq!(
            build_addon_catalog_url(
                "https://v3-cinemeta.strem.io",
                "movie",
                "top",
                Some("Sci-Fi"),
                100
            ),
            "https://v3-cinemeta.strem.io/catalog/movie/top/genre=Sci-Fi&skip=100.json"
        );

        // Legacy session.json without `catalogs` field loads cleanly
        let legacy_sess_json = json!({
            "auth_key": "",
            "email": "",
            "addons": [{
                "id": "com.linvo.cinemeta",
                "name": "Cinemeta",
                "transport_url": "https://v3-cinemeta.strem.io/manifest.json",
                "resources": ["catalog"],
                "types": ["movie", "series"]
            }]
        });
        let legacy_sess: StremioSession = serde_json::from_value(legacy_sess_json).unwrap();
        assert_eq!(legacy_sess.addons.len(), 1);
        assert!(!legacy_sess.discoverable_catalogs(Some("movie")).is_empty());
    }

    #[test]
    fn discover_filter_sort_random_picker_and_search_ranking() {
        let mk = |id: &str, mt: &str, name: &str, year: &str, imdb: &str, genres: &[&str]| {
            MetaSummary {
                id: id.into(),
                media_type: mt.into(),
                name: name.into(),
                poster: metahub_poster_url(id),
                background: metahub_background_url(id),
                logo: None,
                description: None,
                release_info: Some(year.into()),
                imdb_rating: Some(imdb.into()),
                genres: genres.iter().map(|s| (*s).into()).collect(),
                runtime: None,
            }
        };
        let pool = vec![
            mk("tt15239678", "movie", "Dune: Part Two", "2024", "8.5", &["Sci-Fi", "Action"]),
            mk("tt0133093", "movie", "The Matrix", "1999", "8.7", &["Sci-Fi", "Action"]),
            mk("tt16358384", "series", "Tulsa King", "2022–", "8.0", &["Crime", "Drama"]),
            mk("tt9000001", "movie", "Average Flick", "2025", "5.8", &["Comedy"]),
        ];

        let mut completed = HashSet::new();
        completed.insert("tt15239678".to_string());

        let filtered = filter_and_sort_metas(
            &pool,
            &DiscoverFilter {
                media_type: Some("movie".into()),
                genre: Some("Sci-Fi".into()),
                year_range: DiscoverYearRange::Classics,
                min_imdb: Some(8.0),
                hide_completed: true,
                sort: DiscoverSort::ImdbDesc,
                query: String::new(),
            },
            Some(&completed),
        );
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "tt0133093");

        let by_newest = filter_and_sort_metas(
            &pool,
            &DiscoverFilter {
                sort: DiscoverSort::NewestDesc,
                ..Default::default()
            },
            None,
        );
        assert_eq!(by_newest[0].id, "tt9000001");

        // Random picker avoids completed and prefers imdb >= 7.0
        let pick = pick_random_recommendation(&pool, &completed, 42).unwrap();
        assert_ne!(pick.id, "tt15239678");
        assert_ne!(pick.id, "tt9000001");

        // Multi-source search ranking puts exact IMDb ID or exact title first and deduplicates
        let ranked = rank_search_results(
            vec![pool[1].clone(), pool[0].clone(), pool[0].clone()],
            "tt15239678",
        );
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].id, "tt15239678");
    }

    #[test]
    fn cinemeta_trailers_and_trailer_streams_parsing_and_legacy_compat() {
        let dune_json = json!({
            "meta": {
                "id": "tt15239678",
                "type": "movie",
                "name": "Dune: Part Two",
                "description": "Paul Atreides unites with Chani and the Fremen.",
                "trailers": [
                    { "source": "U2Qp5pL3ovA", "type": "Trailer" },
                    { "source": "https://youtu.be/_YUzQa_1RCE?si=abc", "type": "Teaser" },
                    { "source": "U2Qp5pL3ovA", "type": "Trailer" }
                ],
                "trailerStreams": [
                    { "title": "Dune: Part Two — Official Trailer", "ytId": "U2Qp5pL3ovA" },
                    { "title": "Dune: Part Two — Trailer 3", "ytId": "Way9Dexny3w" }
                ]
            }
        });
        let detail = parse_cinemeta_detail(&dune_json, "movie").unwrap();
        assert_eq!(detail.trailer_yt_id.as_deref(), Some("U2Qp5pL3ovA"));
        assert_eq!(detail.trailers.len(), 3);
        assert_eq!(detail.trailers[0].source, "U2Qp5pL3ovA");
        assert_eq!(
            detail.trailers[0].title.as_deref(),
            Some("Dune: Part Two — Official Trailer")
        );
        assert_eq!(detail.trailers[0].trailer_type, "Trailer");
        assert_eq!(detail.trailers[1].source, "_YUzQa_1RCE");
        assert_eq!(detail.trailers[1].trailer_type, "Teaser");
        assert_eq!(detail.trailers[2].source, "Way9Dexny3w");
        assert_eq!(
            detail.trailers[2].title.as_deref(),
            Some("Dune: Part Two — Trailer 3")
        );
        assert_eq!(
            detail.trailer_yt_ids(),
            vec![
                "U2Qp5pL3ovA".to_string(),
                "_YUzQa_1RCE".to_string(),
                "Way9Dexny3w".to_string()
            ]
        );
        assert!(detail.has_resolvable_trailer());

        // Streams-only payload (no `trailers` array) still populates both `trailers` and `trailer_yt_id`
        let streams_only = json!({
            "meta": {
                "id": "tt16358384",
                "type": "series",
                "name": "Tulsa King",
                "trailerStreams": [
                    { "title": "Tulsa King Official Trailer", "ytId": "aaQSScwZPbA" }
                ]
            }
        });
        let tk = parse_cinemeta_detail(&streams_only, "series").unwrap();
        assert_eq!(tk.trailer_yt_id.as_deref(), Some("aaQSScwZPbA"));
        assert_eq!(tk.trailers.len(), 1);
        assert_eq!(
            tk.trailers[0].title.as_deref(),
            Some("Tulsa King Official Trailer")
        );

        // Legacy cached MetaDetail JSON without `trailers` field deserializes cleanly
        let legacy_meta_json = json!({
            "id": "tt0133093",
            "media_type": "movie",
            "name": "The Matrix",
            "poster": null,
            "background": null,
            "logo": null,
            "description": "A hacker learns the truth about reality.",
            "release_info": "1999",
            "year": "1999",
            "runtime": "136 min",
            "imdb_rating": "8.7",
            "genres": ["Action", "Sci-Fi"],
            "director": ["Lana Wachowski"],
            "cast": [],
            "episodes": [],
            "seasons": [],
            "trailer_yt_id": "vKQi3bBA1y8"
        });
        let legacy_detail: MetaDetail = serde_json::from_value(legacy_meta_json).unwrap();
        assert!(legacy_detail.trailers.is_empty());
        assert!(legacy_detail.writer.is_empty());
        assert_eq!(legacy_detail.trailer_yt_ids(), vec!["vKQi3bBA1y8".to_string()]);
    }

    #[test]
    fn fast_meta_detail_cache_first_and_legacy_hydration() {
        let _guard = catalog_cache_test_lock();
        clear_meta_detail_mem_cache();
        let detail = MetaDetail {
            id: "tt9999001".to_string(),
            media_type: "movie".to_string(),
            name: "Cached Preview Movie".to_string(),
            poster: None,
            background: None,
            logo: None,
            description: Some("Instant cached synopsis.".to_string()),
            release_info: Some("2025".to_string()),
            year: Some("2025".to_string()),
            runtime: Some("120 min".to_string()),
            imdb_rating: Some("8.2".to_string()),
            genres: vec!["Sci-Fi".to_string()],
            director: vec!["Jane Doe".to_string()],
            writer: Vec::new(),
            cast: vec![CastMember::from_name("John Smith", Some("Lead".to_string()))],
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id: Some("U2Qp5pL3ovA".to_string()),
            trailers: Vec::new(),
            awards: None,
            country: None,
        };

        // CatalogCache hydrates legacy trailer_yt_id into trailers and checks hero_slides too
        let mut cache = CatalogCache::default();
        cache.home_bundle = Some(HomeCatalogBundle {
            hero_slides: vec![detail.clone()],
            ..Default::default()
        });
        let from_hero = cache.get_detail("movie", "tt9999001").unwrap();
        assert_eq!(from_hero.trailers.len(), 1);
        assert_eq!(from_hero.trailers[0].source, "U2Qp5pL3ovA");

        // In-memory cache serves fetch_meta_detail_fast instantaneously with zero network I/O
        put_meta_detail_mem_cache(detail);
        let client = StremioClient::new();
        let started = Instant::now();
        let fast = crate::tokio_runtime()
            .block_on(client.fetch_meta_detail_fast("movie", "tt9999001"))
            .expect("cached fast detail should succeed");
        assert!(started.elapsed() < Duration::from_millis(50));
        assert_eq!(fast.name, "Cached Preview Movie");
        assert_eq!(fast.trailers.len(), 1);
        assert_eq!(fast.trailers[0].source, "U2Qp5pL3ovA");
        clear_meta_detail_mem_cache();
    }

    #[test]
    #[ignore]
    fn live_cinemeta_home_bundle_smoke() {
        let client = StremioClient::new();
        let started = Instant::now();
        let bundle = crate::tokio_runtime()
            .block_on(client.fetch_home_bundle())
            .expect("live fetch_home_bundle should succeed");
        println!(
            "LIVE_HOME_OK in {}ms: movies={}, series={}, hero={:?}",
            started.elapsed().as_millis(),
            bundle.trending_movies.len(),
            bundle.popular_series.len(),
            bundle.hero.as_ref().map(|h| (&h.name, &h.genres))
        );
        assert!(!bundle.trending_movies.is_empty());
        assert!(!bundle.popular_series.is_empty());
        assert!(bundle.hero.is_some());
    }

    #[test]
    #[ignore]
    fn live_tulsa_king_s1e1_streams_smoke() {
        let client = StremioClient::new();
        let addons = default_guest_addons();
        let started = Instant::now();
        let report = crate::tokio_runtime().block_on(client.fetch_streams_parallel(
            &addons,
            "series",
            "tt16358384:1:1",
        ));
        println!(
            "LIVE_STREAMS_OK in {}ms: count={}, results={:?}",
            started.elapsed().as_millis(),
            report.streams.len(),
            report.addon_results
        );
        assert!(
            !report.streams.is_empty(),
            "Tulsa King S1E1 should return playable streams from Torrentio Lite"
        );
    }

    #[test]
    fn dead_addon_circuit_breaker_policy_and_priority_tier_ordering() {
        let mut tracker = FailedAddonTracker::with_policy(2, Duration::from_secs(600));
        let dead_url = "https://dead-addon.example";

        // 1st failure does NOT open circuit yet
        assert!(!tracker.record_failure(dead_url, Some("timeout".into())));
        assert!(!tracker.is_open(dead_url));
        assert_eq!(tracker.consecutive_failures(dead_url), 1);

        // 2nd consecutive failure OPENS circuit for 10 minutes
        assert!(tracker.record_failure(dead_url, Some("timeout".into())));
        assert!(tracker.is_open(dead_url));
        assert_eq!(tracker.open_count(), 1);
        assert!(tracker.remaining_cooldown_secs(dead_url).unwrap_or(0) > 500);

        // Success clears failure streak & closes circuit immediately
        tracker.record_success(dead_url);
        assert!(!tracker.is_open(dead_url));
        assert_eq!(tracker.open_count(), 0);

        // Reset clears all entries
        tracker.record_failure(dead_url, None);
        tracker.record_failure(dead_url, None);
        assert_eq!(tracker.open_count(), 1);
        tracker.reset();
        assert_eq!(tracker.open_count(), 0);

        // Priority tier places Torrentio / RD addons ahead of generic & flaky addons
        let rd_addon = InstalledAddon {
            id: "com.stremio.torrentio.rd".into(),
            name: "Torrentio RD".into(),
            version: "0.0.15".into(),
            description: String::new(),
            transport_url: "https://torrentio.strem.fun/realdebrid=xyz/manifest.json".into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into()],
            catalogs: Vec::new(),
            official: false,
            enabled: true,
            configurable: true,
            configuration_required: false,
        };
        let generic_addon = InstalledAddon {
            id: "org.generic.streams".into(),
            name: "Random Addon".into(),
            version: "1.0".into(),
            description: String::new(),
            transport_url: "https://random.example/manifest.json".into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into()],
            catalogs: Vec::new(),
            official: false,
            enabled: true,
            configurable: false,
            configuration_required: false,
        };
        assert_eq!(stream_addon_priority_tier(&rd_addon, 0), 0);
        assert_eq!(stream_addon_priority_tier(&generic_addon, 0), 2);
        assert_eq!(stream_addon_priority_tier(&rd_addon, 1), 3);
    }

    #[test]
    fn progressive_stream_aggregator_emits_fast_streams_before_slow_and_trips_circuit_breaker() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let _cb_guard = circuit_breaker_test_lock();
        let rt = crate::tokio_runtime();
        reset_addon_circuit_breaker();

        rt.block_on(async {
            // Spawn 3 local mock Stremio stream addons:
            // 1) Fast Debrid addon (~10ms, returns 2 streams)
            // 2) Slow addon (~350ms, returns 1 stream)
            // 3) Dead 503 addon (fails every time -> trips circuit breaker after 2 calls)
            let fast_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let fast_addr = fast_listener.local_addr().unwrap();
            let fast_srv = tokio::spawn(async move {
                for _ in 0..4 {
                    let Ok((mut sock, _)) = fast_listener.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = r#"{"streams":[{"name":"Torrentio RD+ 4K","title":"Dune.2160p.mkv","url":"https://cdn.example/dune4k.mp4"},{"name":"Torrentio RD+ 1080p","title":"Dune.1080p.mkv","url":"https://cdn.example/dune1080.mp4"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let slow_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let slow_addr = slow_listener.local_addr().unwrap();
            let slow_srv = tokio::spawn(async move {
                for _ in 0..4 {
                    let Ok((mut sock, _)) = slow_listener.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        tokio::time::sleep(Duration::from_millis(350)).await;
                        let body = r#"{"streams":[{"name":"SlowAddon 720p","title":"Dune.720p.mkv","url":"https://cdn.example/dune720.mp4"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let dead_addr = dead_listener.local_addr().unwrap();
            let dead_hits = Arc::new(AtomicU64::new(0));
            let dead_hits_srv = Arc::clone(&dead_hits);
            let dead_srv = tokio::spawn(async move {
                for _ in 0..6 {
                    let Ok((mut sock, _)) = dead_listener.accept().await else { break };
                    dead_hits_srv.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = "503 Service Unavailable";
                        let resp = format!(
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let mk_addon = |id: &str, name: &str, addr: SocketAddr| InstalledAddon {
                id: id.into(),
                name: name.into(),
                version: "1.0".into(),
                description: String::new(),
                transport_url: format!("http://{addr}/manifest.json"),
                logo: None,
                resources: vec!["stream".into()],
                types: vec!["movie".into()],
                catalogs: Vec::new(),
                official: false,
                enabled: true,
                configurable: false,
                configuration_required: false,
            };
            let addons = vec![
                mk_addon("mock.fast.rd", "Torrentio RD", fast_addr),
                mk_addon("mock.slow", "SlowMock", slow_addr),
                mk_addon("mock.dead", "DeadMock", dead_addr),
            ];

            let client = StremioClient::new();
            let started = Instant::now();
            let first_stream_ms = Arc::new(AtomicU64::new(u64::MAX));
            let update_counts = Arc::new(parking_lot::Mutex::new(Vec::<usize>::new()));

            let first_ms_cb = Arc::clone(&first_stream_ms);
            let counts_cb = Arc::clone(&update_counts);
            let report1 = client
                .fetch_streams_progressive(&addons, "movie", "tt15239678", move |partial| {
                    counts_cb.lock().push(partial.streams.len());
                    if !partial.streams.is_empty() {
                        let elapsed = started.elapsed().as_millis() as u64;
                        let _ = first_ms_cb.compare_exchange(
                            u64::MAX,
                            elapsed,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        );
                    }
                })
                .await;

            assert_eq!(report1.streams.len(), 3);
            assert_eq!(report1.ok_addon_count(), 2);
            let first_ms = first_stream_ms.load(Ordering::SeqCst);
            assert!(
                first_ms < 250,
                "Fast RD addon must emit streams progressively (<250ms) BEFORE 350ms slow addon finishes! got {first_ms}ms"
            );
            let seen_counts = update_counts.lock().clone();
            assert!(
                seen_counts.first().copied() == Some(2) && seen_counts.last().copied() == Some(3),
                "Expected progressive stream count growth [2, ..., 3], got {seen_counts:?}"
            );

            // Run 2: dead addon hits its 2nd consecutive 503 failure -> opens circuit breaker!
            let _ = client
                .fetch_streams_parallel(&addons[2..3], "movie", "tt15239678")
                .await;
            assert!(
                is_addon_circuit_open(&addons[2]),
                "Dead addon must open circuit breaker after 2 consecutive 5xx failures"
            );

            // Run 3: dead addon is skipped instantaneously in 0ms with ZERO network hits!
            let hits_before = dead_hits.load(Ordering::SeqCst);
            let skip_start = Instant::now();
            let report3 = client
                .fetch_streams_parallel(&addons[2..3], "movie", "tt15239678")
                .await;
            assert!(skip_start.elapsed() < Duration::from_millis(25));
            assert_eq!(dead_hits.load(Ordering::SeqCst), hits_before);
            assert_eq!(report3.skipped_circuit_count(), 1);

            // Manual Yenile resets circuit breaker cleanly
            reset_addon_circuit_breaker();
            assert!(!is_addon_circuit_open(&addons[2]));

            fast_srv.abort();
            slow_srv.abort();
            dead_srv.abort();
        });
    }

    #[test]
    fn is_debrid_addon_classifies_debrid_vs_free_p2p_and_filtered_fetch_skips_debrid() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let mk = |id: &str, name: &str, url: &str| InstalledAddon {
            id: id.into(),
            name: name.into(),
            version: "1.0".into(),
            description: String::new(),
            transport_url: url.into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into(), "series".into()],
            catalogs: Vec::new(),
            official: false,
            enabled: true,
            configurable: false,
            configuration_required: false,
        };

        // Debrid addons MUST be detected accurately
        let debrid_addons = [
            mk(
                "com.stremio.torrentio.rd",
                "Torrentio RD",
                "https://torrentio.strem.fun/realdebrid=SECRET/manifest.json",
            ),
            mk(
                "com.stremio.torrentio.ad",
                "Torrentio AD",
                "https://torrentio.strem.fun/alldebrid=SECRET/manifest.json",
            ),
            mk(
                "com.stremio.torrentio.tb",
                "Torrentio TB",
                "https://torrentio.strem.fun/torbox=SECRET/manifest.json",
            ),
            mk(
                "com.stremio.torrentio.pm",
                "Torrentio PM",
                "https://torrentio.strem.fun/premiumize=SECRET/manifest.json",
            ),
            mk(
                "com.stremio.torrentio.ed",
                "Torrentio ED",
                "https://torrentio.strem.fun/easydebrid=SECRET/manifest.json",
            ),
            mk(
                "com.stremio.torrentio.dl",
                "Torrentio DL",
                "https://torrentio.strem.fun/debridlink=SECRET/manifest.json",
            ),
            mk(
                "com.comet.elfhosted",
                "Comet | Real-Debrid",
                "https://comet.elfhosted.com/eyJkZWJyaWQiOnRydWV9/manifest.json",
            ),
            mk(
                "com.mediafusion.rd",
                "MediaFusion (RD)",
                "https://mediafusion.elfhosted.com/D-abc/manifest.json",
            ),
            mk(
                "com.debrid.search",
                "Debrid Search",
                "https://search.example/debrid=1/manifest.json",
            ),
            mk(
                "com.comet.mid",
                "Comet | RD | ElfHosted",
                "https://comet.elfhosted.com/cfg/manifest.json",
            ),
            mk(
                "com.debridio",
                "Debridio",
                "https://debridio.adobotec.com/cfg/manifest.json",
            ),
        ];
        for addon in &debrid_addons {
            assert!(
                addon.is_debrid_addon(),
                "Expected is_debrid_addon=true for '{}' ({})",
                addon.name,
                addon.transport_url
            );
        }

        // Free P2P / HTTP Wave-0 Elite addons MUST NOT be flagged as Debrid and MUST get Tier 0
        let free_addons = [
            mk(
                "com.stremio.torrentio",
                "Torrentio",
                "https://torrentio.strem.fun/manifest.json",
            ),
            mk(
                "com.stremio.torrentio.lite",
                "Torrentio Lite",
                "https://torrentio.strem.fun/lite/manifest.json",
            ),
            mk(
                "com.tpb.plus",
                "ThePirateBay+",
                "https://thepiratebay-plus.strem.fun/manifest.json",
            ),
            mk("org.nuvio", "Nuvio", "https://nuvio.example/manifest.json"),
            mk(
                "org.webstreamr",
                "WebStreamr",
                "https://webstreamr.hayd.uk/manifest.json",
            ),
            mk(
                "org.mediafusion",
                "MediaFusion",
                "https://mediafusion.elfhosted.com/manifest.json",
            ),
            mk(
                "org.comet",
                "Comet",
                "https://comet.elfhosted.com/manifest.json",
            ),
            mk(
                "org.peerflix",
                "Peerflix",
                "https://peerflix.mov/manifest.json",
            ),
            mk("org.yts", "YTS", "https://yts.example/manifest.json"),
            mk(
                "org.jackettio",
                "Jackettio",
                "https://jackettio.example/manifest.json",
            ),
        ];
        for addon in &free_addons {
            assert!(
                !addon.is_debrid_addon(),
                "False positive is_debrid_addon for free addon '{}'",
                addon.name
            );
            assert_eq!(
                stream_addon_priority_tier_with_options(addon, 0, false),
                0,
                "Fast free addon '{}' should be Tier 0 when include_debrid=false",
                addon.name
            );
        }

        // Filtered progressive fetch with include_debrid=false MUST skip Debrid addon with 0 hits
        let _cb_guard = circuit_breaker_test_lock();
        let rt = crate::tokio_runtime();
        reset_addon_circuit_breaker();
        rt.block_on(async {
            let rd_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let rd_addr = rd_listener.local_addr().unwrap();
            let rd_hits = Arc::new(AtomicU64::new(0));
            let rd_hits_srv = Arc::clone(&rd_hits);
            let rd_srv = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = rd_listener.accept().await else { break };
                    rd_hits_srv.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 512];
                    let _ = sock.read(&mut buf).await;
                    let body = r#"{"streams":[{"name":"Torrentio [RD+] 4K","title":"Movie.2160p.mkv","url":"https://rd.example/m.mkv"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            });

            let free_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let free_addr = free_listener.local_addr().unwrap();
            let free_srv = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = free_listener.accept().await else { break };
                    let mut buf = [0u8; 512];
                    let _ = sock.read(&mut buf).await;
                    let body = r#"{"streams":[{"name":"Torrentio 1080p","title":"Movie.1080p.WEB-DL.mkv\n👤 400 💾 2.1 GB","infoHash":"1111111111111111111111111111111111111111"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                }
            });

            let test_addons = vec![
                mk(
                    "mock.rd",
                    "Torrentio RD",
                    &format!("http://{rd_addr}/realdebrid=abc/manifest.json"),
                ),
                mk(
                    "mock.free",
                    "Torrentio Lite",
                    &format!("http://{free_addr}/lite/manifest.json"),
                ),
            ];

            let client = StremioClient::new();
            let report = client
                .fetch_streams_progressive_filtered(&test_addons, "movie", "tt15239678", false, |_| {})
                .await;

            assert_eq!(rd_hits.load(Ordering::SeqCst), 0, "Debrid addon must NOT be queried when include_debrid=false");
            assert_eq!(report.skipped_debrid_addons, 1);
            assert_eq!(report.ok_addon_count(), 1);
            assert_eq!(report.streams.len(), 1);
            assert_eq!(report.streams[0].addon_name, "Torrentio Lite");

            rd_srv.abort();
            free_srv.abort();
        });
    }

    #[test]
    fn parse_runtime_minutes_handles_cinemeta_and_iso_variants() {
        assert_eq!(parse_runtime_minutes(None), None);
        assert_eq!(parse_runtime_minutes(Some("")), None);
        assert_eq!(parse_runtime_minutes(Some("N/A")), None);
        assert_eq!(parse_runtime_minutes(Some("0 min")), None);
        assert_eq!(parse_runtime_minutes(Some("56 min")), Some(56));
        assert_eq!(parse_runtime_minutes(Some("136 mins")), Some(136));
        assert_eq!(parse_runtime_minutes(Some("45 dk")), Some(45));
        assert_eq!(parse_runtime_minutes(Some("2h 15m")), Some(135));
        assert_eq!(parse_runtime_minutes(Some("2h15m")), Some(135));
        assert_eq!(parse_runtime_minutes(Some("1 hr 45 minutes")), Some(105));
        assert_eq!(parse_runtime_minutes(Some("2 saat 10 dk")), Some(130));
        assert_eq!(parse_runtime_minutes(Some("2h")), Some(120));
        assert_eq!(parse_runtime_minutes(Some("2h 30")), Some(150));
        assert_eq!(parse_runtime_minutes(Some("1:42")), Some(102));
        assert_eq!(parse_runtime_minutes(Some("PT2H15M")), Some(135));
        assert_eq!(parse_runtime_minutes(Some("45-55 min")), Some(50));
        assert_eq!(parse_runtime_minutes(Some("90")), Some(90));
    }

    #[test]
    fn enriched_meta_patch_populates_genres_and_runtime_from_cache() {
        let _guard = catalog_cache_test_lock();
        assert_eq!(
            AETHER_HTTP_USER_AGENT,
            concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"))
        );

        let detail = MetaDetail {
            id: "tt9876543".to_string(),
            media_type: "movie".to_string(),
            name: "Synthetic Runtime Test".to_string(),
            poster: Some("https://example.invalid/p.jpg".to_string()),
            background: Some("https://example.invalid/b.jpg".to_string()),
            logo: None,
            description: None,
            release_info: Some("2024".to_string()),
            year: Some("2024".to_string()),
            runtime: Some("2h 15m".to_string()),
            imdb_rating: Some("8.4".to_string()),
            genres: vec!["Sci-Fi".to_string(), "Thriller".to_string()],
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id: None,
            trailers: Vec::new(),
            awards: None,
            country: None,
        };

        {
            let mut guard = global_catalog_cache().write();
            guard.put_detail(detail);
        }

        let client = StremioClient::new();
        let patches = crate::tokio_runtime().block_on(
            client.enrich_missing_library_meta(&[("tt9876543".to_string(), "movie".to_string())], 5),
        );
        assert_eq!(patches.len(), 1);
        assert_eq!(patches[0].genres, vec!["Sci-Fi", "Thriller"]);
        assert_eq!(patches[0].runtime_min, Some(135));
    }

    #[test]
    fn parse_imdb_suggestion_json_filters_promos_games_extracts_turkish_and_people() {
        // UTF-8 URL encoding for Turkish characters and spaces
        let tr_url = build_imdb_suggestion_url("  Kış Uykusu  ").expect("valid URL");
        assert!(tr_url.starts_with("https://v3.sg.media-imdb.com/suggestion/x/"));
        assert!(tr_url.ends_with(".json"));
        assert!(tr_url.contains("%C4%B1"));
        assert!(tr_url.contains("%C5%9F"));
        assert!(tr_url.contains("%20"));
        assert_eq!(build_imdb_suggestion_url("   "), None);

        let body = json!({
            "d": [
                {
                    "id": "/best-of/",
                    "l": "Best Of"
                },
                {
                    "i": {
                        "imageUrl": "https://m.media-amazon.com/images/M/MV5BWinter._V1_.jpg"
                    },
                    "id": "tt2758880",
                    "l": "Kış Uykusu",
                    "q": "feature",
                    "qid": "movie",
                    "s": "Haluk Bilginer, Melisa Sözen, Demet Akbağ",
                    "y": 2014
                },
                {
                    "i": {
                        "imageUrl": "https://m.media-amazon.com/images/M/MV5BFallout._V1_.jpg"
                    },
                    "id": "tt12637874",
                    "l": "Fallout",
                    "q": "TV series",
                    "qid": "tvSeries",
                    "s": "Ella Purnell, Aaron Moten",
                    "y": 2024,
                    "yr": "2024-"
                },
                {
                    "id": "tt7366338",
                    "l": "Chernobyl",
                    "qid": "tvMiniSeries",
                    "y": 2019
                },
                {
                    "id": "tt9990001",
                    "l": "Holiday Special",
                    "qid": "tvSpecial",
                    "y": 2023
                },
                {
                    "id": "tt9990002",
                    "l": "TV Film",
                    "qid": "tvMovie",
                    "y": 2021
                },
                {
                    "id": "tt9990003",
                    "l": "Short Film",
                    "qid": "short",
                    "y": 2020
                },
                {
                    "id": "tt8880001",
                    "l": "Fallout 4",
                    "qid": "videoGame",
                    "y": 2015
                },
                {
                    "id": "tt8880002",
                    "l": "Some Podcast",
                    "qid": "podcastSeries",
                    "y": 2022
                },
                {
                    "id": "tt8880003",
                    "l": "Podcast Ep",
                    "qid": "podcastEpisode",
                    "y": 2022
                },
                {
                    "id": "tt8880004",
                    "l": "Music Video",
                    "qid": "musicVideo",
                    "y": 2022
                },
                {
                    "i": {
                        "imageUrl": "https://m.media-amazon.com/images/M/MV5BWalton._V1_.jpg"
                    },
                    "id": "nm0324658",
                    "l": "Walton Goggins",
                    "s": "Actor, Justified (2010-2015)"
                },
                {
                    "id": "nm0634240",
                    "l": "Christopher Nolan",
                    "s": "Writer, Inception (2010)"
                },
                {
                    "id": "nm0324658",
                    "l": "Walton Goggins Duplicate",
                    "s": "Actor"
                }
            ]
        })
        .to_string();

        let parsed = parse_imdb_suggestion_json(&body);

        // Strictly dropped /best-of/, videoGame, podcastSeries, podcastEpisode, musicVideo
        assert_eq!(parsed.titles.len(), 6);
        assert!(parsed.titles.iter().all(|t| t.id.starts_with("tt")));
        assert!(!parsed.titles.iter().any(|t| t.id == "tt8880001"));
        assert!(!parsed.titles.iter().any(|t| t.id == "tt8880002"));
        assert!(!parsed.titles.iter().any(|t| t.id == "tt8880003"));
        assert!(!parsed.titles.iter().any(|t| t.id == "tt8880004"));

        // Turkish title + UX340 poster resize + year + cast parsing
        let winter = &parsed.titles[0];
        assert_eq!(winter.id, "tt2758880");
        assert_eq!(winter.name, "Kış Uykusu");
        assert_eq!(winter.media_type, "movie");
        assert_eq!(winter.release_info.as_deref(), Some("2014"));
        assert_eq!(
            winter.poster.as_deref(),
            Some("https://m.media-amazon.com/images/M/MV5BWinter._V1_QL75_UX340_.jpg")
        );
        assert_eq!(
            parsed.title_casts.get("tt2758880"),
            Some(&vec![
                "Haluk Bilginer".to_string(),
                "Melisa Sözen".to_string(),
                "Demet Akbağ".to_string(),
            ])
        );

        // tvSeries / tvMiniSeries / tvSpecial -> "series"; tvMovie / short -> "movie"
        assert_eq!(parsed.titles[1].media_type, "series");
        assert_eq!(parsed.titles[1].release_info.as_deref(), Some("2024-"));
        assert_eq!(parsed.titles[2].media_type, "series");
        assert_eq!(
            parsed.titles[2].poster.as_deref(),
            Some("https://images.metahub.space/poster/medium/tt7366338/img")
        );
        assert_eq!(parsed.titles[3].media_type, "series");
        assert_eq!(parsed.titles[4].media_type, "movie");
        assert_eq!(parsed.titles[5].media_type, "movie");

        // People extraction + UX280 portrait resize + dedup
        assert_eq!(parsed.people.len(), 2);
        assert_eq!(parsed.people[0].id, "nm0324658");
        assert_eq!(parsed.people[0].name, "Walton Goggins");
        assert_eq!(
            parsed.people[0].known_for.as_deref(),
            Some("Actor, Justified (2010-2015)")
        );
        assert_eq!(
            parsed.people[0].portrait.as_deref(),
            Some("https://m.media-amazon.com/images/M/MV5BWalton._V1_QL75_UX280_.jpg")
        );
        assert_eq!(parsed.people[1].id, "nm0634240");
        assert_eq!(parsed.people[1].portrait, None);

        // Malformed / HTML inputs fail gracefully with empty result
        assert!(parse_imdb_suggestion_json("<!DOCTYPE html><html></html>").titles.is_empty());
        assert!(parse_imdb_suggestion_json("{}").people.is_empty());
    }

    #[test]
    fn heroku_excluded_from_tier0_and_smarter_circuit_breaker_1strike_and_demotion() {
        let mk = |id: &str, name: &str, url: &str| InstalledAddon {
            id: id.into(),
            name: name.into(),
            version: "1.0".into(),
            description: String::new(),
            transport_url: url.into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into(), "series".into()],
            catalogs: Vec::new(),
            official: false,
            enabled: true,
            configurable: false,
            configuration_required: false,
        };

        // Heroku URLs MUST NEVER enter Tier 0 even if name matches an elite provider
        let heroku_addons = [
            mk(
                "com.kickass.heroku",
                "Kickass",
                "https://stremio-kickass.herokuapp.com/manifest.json",
            ),
            mk(
                "com.torrentio.heroku",
                "Torrentio Mirror",
                "https://torrentio-mirror.herokuapp.com/manifest.json",
            ),
            mk(
                "com.yts.heroku",
                "YTS",
                "https://yts-stremio.herokuapp.com/manifest.json",
            ),
            mk(
                "com.mediafusion.heroku",
                "MediaFusion RD",
                "https://mediafusion-rd.herokuapp.com/realdebrid=abc/manifest.json",
            ),
        ];
        for addon in &heroku_addons {
            assert!(is_heroku_addon_url(&addon.transport_url));
            assert_ne!(
                stream_addon_priority_tier_with_options(addon, 0, false),
                0,
                "Heroku addon '{}' must be excluded from Tier 0 (free mode)",
                addon.name
            );
            assert_ne!(
                stream_addon_priority_tier_with_options(addon, 0, true),
                0,
                "Heroku addon '{}' must be excluded from Tier 0 (debrid mode)",
                addon.name
            );
        }

        // Pure DNS & HTML & HTTP classifier tests
        assert!(is_dns_error_text("dns error: failed to lookup address information"));
        assert!(is_dns_error_text("NXDOMAIN for thepiratebay-plus.strem.fun"));
        assert!(is_dns_error_text("No such host is known. (os error 11001)"));
        assert!(!is_dns_error_text("operation timed out"));

        assert!(is_html_error_body("<!DOCTYPE html><html><body>Deprecated</body></html>"));
        assert!(is_html_error_body("   <HTML><head><title>404</title></head>"));
        assert!(!is_html_error_body(r#"{"streams":[]}"#));

        assert_eq!(
            classify_stream_addon_http_response(
                "https://stremio-kickass.herokuapp.com/stream/movie/tt15239678.json",
                404,
                "Not Found",
            ),
            Err(AddonFailureKind::HardImmediate)
        );
        assert_eq!(
            classify_stream_addon_http_response(
                "https://dead.herokuapp.com/stream/movie/tt15239678.json",
                503,
                "Application Error",
            ),
            Err(AddonFailureKind::HardImmediate)
        );
        assert_eq!(
            classify_stream_addon_http_response(
                "https://webstreamr.hayd.uk/stream/movie/tt15239678.json",
                200,
                "<!doctype html><html>Deprecated</html>",
            ),
            Err(AddonFailureKind::HardImmediate)
        );
        assert_eq!(
            classify_stream_addon_http_response(
                "https://other.example/stream/movie/tt15239678.json",
                503,
                "Service Unavailable",
            ),
            Err(AddonFailureKind::Transient)
        );
        assert_eq!(
            classify_stream_addon_http_response(
                "https://other.example/stream/movie/tt15239678.json",
                404,
                "Not Found",
            ),
            Err(AddonFailureKind::EmptyOr404)
        );

        // 1-strike 30-min hard cooldown vs 2-strike 10-min transient vs 3-empty demotion
        let mut tracker = FailedAddonTracker::new();
        let dns_dead = "https://thepiratebay-plus.strem.fun";
        assert!(tracker.record_hard_failure(dns_dead, Some("dns error: NXDOMAIN".into())));
        assert!(tracker.is_open(dns_dead));
        assert!(tracker.is_hard_open(dns_dead));
        assert!(
            tracker.remaining_cooldown_secs(dns_dead).unwrap_or(0) > 1700,
            "1-strike hard cooldown must be ~30 minutes (1800s)"
        );

        let empty_addon = mk(
            "org.mediafusion",
            "MediaFusion",
            "https://mediafusion.elfhosted.com/manifest.json",
        );
        let mf_key = FailedAddonTracker::key_for_addon(&empty_addon);
        assert!(!tracker.record_empty_or_404(&mf_key));
        assert!(!tracker.record_empty_or_404(&mf_key));
        assert!(tracker.record_empty_or_404(&mf_key));
        assert!(!tracker.is_open(&mf_key), "Empty/404 demotion must not open cooldown circuit");
        assert!(tracker.is_demoted(&mf_key));
        assert_eq!(
            stream_addon_priority_tier_full(&empty_addon, 0, tracker.is_demoted(&mf_key), false),
            3,
            "3 consecutive empty/404 lookups must demote addon out of Tier 0 to Tier 3"
        );
        tracker.record_success(&mf_key);
        assert!(!tracker.is_demoted(&mf_key));
        assert_eq!(
            stream_addon_priority_tier_full(&empty_addon, 0, tracker.is_demoted(&mf_key), false),
            0
        );
    }

    #[test]
    fn two_wave_scheduler_emits_tier0_complete_and_1strike_trips_html_addon() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let _cb_guard = circuit_breaker_test_lock();
        let rt = crate::tokio_runtime();
        reset_addon_circuit_breaker();

        rt.block_on(async {
            // Wave-0 fast addon (~10ms, 1 stream)
            let w0_fast = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let w0_fast_addr = w0_fast.local_addr().unwrap();
            let s1 = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = w0_fast.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = r#"{"streams":[{"name":"Torrentio 1080p","title":"Movie.1080p.mkv\n👤 400 💾 2 GB","infoHash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            // Wave-0 HTML-broken addon (~60ms, returns <!DOCTYPE html> -> 1-strike 30m trip!)
            let w0_html = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let w0_html_addr = w0_html.local_addr().unwrap();
            let html_hits = Arc::new(AtomicU64::new(0));
            let html_hits_srv = Arc::clone(&html_hits);
            let s2 = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = w0_html.accept().await else { break };
                    html_hits_srv.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        tokio::time::sleep(Duration::from_millis(60)).await;
                        let body = "<!DOCTYPE html><html><body>Deprecated Addon</body></html>";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            // Wave-1 slow addon (~320ms, 1 stream)
            let w1_slow = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let w1_slow_addr = w1_slow.local_addr().unwrap();
            let s3 = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = w1_slow.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        tokio::time::sleep(Duration::from_millis(320)).await;
                        let body = r#"{"streams":[{"name":"Wave1 720p","title":"Movie.720p.mkv","infoHash":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let mk = |id: &str, name: &str, addr: SocketAddr| InstalledAddon {
                id: id.into(),
                name: name.into(),
                version: "1.0".into(),
                description: String::new(),
                transport_url: format!("http://{addr}/manifest.json"),
                logo: None,
                resources: vec!["stream".into()],
                types: vec!["movie".into()],
                catalogs: Vec::new(),
                official: false,
                enabled: true,
                configurable: false,
                configuration_required: false,
            };

            let addons = vec![
                mk("com.stremio.torrentio", "Torrentio", w0_fast_addr),
                mk("org.webstreamr", "WebStreamr", w0_html_addr),
                mk("org.generic.wave1", "SlowWave1", w1_slow_addr),
            ];

            let snapshots = Arc::new(parking_lot::Mutex::new(Vec::<(usize, bool, u64)>::new()));
            let snaps_cb = Arc::clone(&snapshots);
            let started = Instant::now();
            let client = StremioClient::new();
            let report = client
                .fetch_streams_progressive_filtered(
                    &addons,
                    "movie",
                    "tt15239678",
                    false,
                    move |partial| {
                        snaps_cb.lock().push((
                            partial.streams.len(),
                            partial.tier0_complete,
                            started.elapsed().as_millis() as u64,
                        ));
                    },
                )
                .await;

            assert!(report.tier0_complete);
            assert_eq!(report.streams.len(), 2);

            let log = snapshots.lock().clone();
            // First emit is fast Wave-0 stream (tier0_complete=false), second is Wave-0 done (tier0_complete=true BEFORE 320ms Wave-1!), final includes Wave-1 stream
            assert!(
                log.iter().any(|&(cnt, t0, ms)| cnt == 1 && t0 && ms < 260),
                "Expected tier0_complete=true emit BEFORE 320ms Wave-1 finishes; got {log:?}"
            );
            assert_eq!(log.last().map(|x| (x.0, x.1)), Some((2, true)));

            // HTML addon MUST have tripped 1-strike 30-min circuit breaker on its very first call!
            assert!(is_addon_circuit_open(&addons[1]));
            let html_key = FailedAddonTracker::key_for_addon(&addons[1]);
            assert!(global_addon_circuit_breaker().read().is_hard_open(&html_key));

            // Next fetch skips HTML addon with 0 hits
            let hits_before = html_hits.load(Ordering::SeqCst);
            let report2 = client
                .fetch_streams_progressive_filtered(&addons[1..2], "movie", "tt15239678", false, |_| {})
                .await;
            assert_eq!(html_hits.load(Ordering::SeqCst), hits_before);
            assert_eq!(report2.skipped_circuit_count(), 1);
            assert!(report2.tier0_complete);

            reset_addon_circuit_breaker();
            s1.abort();
            s2.abort();
            s3.abort();
        });
    }

    #[test]
    fn stage1_search_lru_cache_and_stage2_addons_dedup_and_circuit_skip() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        // 1. Stage-1 64-entry LRU cache normalization + eviction
        clear_stage1_search_cache();
        let mk_item = |id: &str, name: &str| CatalogItem {
            id: id.into(),
            media_type: "movie".into(),
            name: name.into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: Some("2024".into()),
            imdb_rating: None,
            genres: Vec::new(),
            runtime: None,
        };
        let mk_person = |id: &str, name: &str| SearchPersonHit {
            id: id.into(),
            name: name.into(),
            known_for: Some("Actor".into()),
            portrait: None,
        };

        store_stage1_search(
            "  Dune   Part Two ",
            vec![mk_item("tt15239678", "Dune: Part Two")],
            vec![mk_person("nm0000001", "Denis Villeneuve")],
        );
        let hit = cached_stage1_search("dune part two").expect("normalized cache hit");
        assert_eq!(hit.titles.len(), 1);
        assert_eq!(hit.people.len(), 1);

        // Fill up to 64 entries and verify LRU eviction keeps touched key #0 and evicts untouched #1
        clear_stage1_search_cache();
        for i in 0..STAGE1_SEARCH_CACHE_MAX_ENTRIES {
            store_stage1_search(
                &format!("query-{i}"),
                vec![mk_item(&format!("tt00000{i:02}"), &format!("Title {i}"))],
                Vec::new(),
            );
        }
        // Touch query-0 so query-1 becomes the least recently used entry
        assert!(cached_stage1_search("query-0").is_some());
        store_stage1_search("query-overflow", vec![mk_item("tt9999999", "New")], Vec::new());
        assert!(cached_stage1_search("query-0").is_some(), "Touched LRU key must stay cached");
        assert!(cached_stage1_search("query-1").is_none(), "Oldest untouched key must be evicted");
        assert!(cached_stage1_search("query-overflow").is_some());
        clear_stage1_search_cache();

        // 2. Stage-2 addons search: skips open-circuit addons, merges & dedups via pooled client
        let _cb_guard = circuit_breaker_test_lock();
        let rt = crate::tokio_runtime();
        reset_addon_circuit_breaker();
        rt.block_on(async {
            let l1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let a1 = l1.local_addr().unwrap();
            let s1 = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = l1.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = r#"{"metas":[{"id":"tt15239678","type":"movie","name":"Dune: Part Two","imdbRating":"8.5"},{"id":"tt0133093","type":"movie","name":"The Matrix"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let a2 = l2.local_addr().unwrap();
            let s2 = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = l2.accept().await else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = r#"{"metas":[{"id":"tt15239678","type":"movie","name":"Dune: Part Two","releaseInfo":"2024"},{"id":"tt12637874","type":"series","name":"Fallout"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let l_open = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let a_open = l_open.local_addr().unwrap();
            let open_hits = Arc::new(AtomicU64::new(0));
            let open_hits_srv = Arc::clone(&open_hits);
            let s_open = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = l_open.accept().await else { break };
                    open_hits_srv.fetch_add(1, Ordering::SeqCst);
                    let mut buf = [0u8; 512];
                    let _ = sock.read(&mut buf).await;
                }
            });

            let mk_cat_addon = |id: &str, name: &str, addr: SocketAddr| InstalledAddon {
                id: id.into(),
                name: name.into(),
                version: "1.0".into(),
                description: String::new(),
                transport_url: format!("http://{addr}/manifest.json"),
                logo: None,
                resources: vec!["catalog".into()],
                types: vec!["movie".into(), "series".into()],
                catalogs: vec![AddonCatalogDef {
                    id: "search_cat".into(),
                    catalog_type: "movie".into(),
                    name: "Search".into(),
                    genres: Vec::new(),
                    supports_search: true,
                    supports_skip: false,
                    has_required_extra: true,
                }],
                official: false,
                enabled: true,
                configurable: false,
                configuration_required: false,
            };

            let open_addon = mk_cat_addon("org.dead.cat", "DeadCat", a_open);
            global_addon_circuit_breaker().write().record_hard_failure(
                &FailedAddonTracker::key_for_addon(&open_addon),
                Some("HTML error".into()),
            );

            let addons = vec![
                open_addon,
                mk_cat_addon("org.cat.one", "CatOne", a1),
                mk_cat_addon("org.cat.two", "CatTwo", a2),
            ];

            let results = search_stage2_addons(&addons, "Dune").await;
            assert_eq!(open_hits.load(Ordering::SeqCst), 0, "Open-circuit addon must be skipped");
            assert_eq!(results.len(), 3, "Duplicate tt15239678 must be merged across addons");
            assert_eq!(results[0].id, "tt15239678");
            assert_eq!(results[0].imdb_rating.as_deref(), Some("8.5"));
            assert_eq!(results[0].release_info.as_deref(), Some("2024"));

            // Verify all new public symbols resolve cleanly from `crate::api::stremio::*`
            let _ = crate::api::stremio::pooled_search_client();
            let _ = crate::api::stremio::pooled_stage2_search_client();
            let _ = crate::api::stremio::parse_imdb_suggestion_json("{}");

            reset_addon_circuit_breaker();
            s1.abort();
            s2.abort();
            s_open.abort();
        });
    }

    #[test]
    fn catalog_cache_true_lru_eviction_ttl_and_legacy_deserialization() {
        let mk_detail = |id: &str, media_type: &str, name: &str| MetaDetail {
            id: id.to_string(),
            media_type: media_type.to_string(),
            name: name.to_string(),
            poster: None,
            background: None,
            logo: None,
            description: Some(format!("Synopsis for {name}")),
            release_info: Some("2025".to_string()),
            year: Some("2025".to_string()),
            runtime: Some("50 min".to_string()),
            imdb_rating: Some("8.4".to_string()),
            genres: vec!["Drama".to_string()],
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id: None,
            trailers: Vec::new(),
            awards: None,
            country: None,
        };

        let base = Utc::now();
        let mut cache = CatalogCache::default();

        // 1. Fill CatalogCache to capacity (60) with increasing timestamps; oldest entry is tt0000000
        for i in 0..CATALOG_CACHE_MAX_DETAILS {
            let ts = base - chrono::Duration::minutes((CATALOG_CACHE_MAX_DETAILS - i) as i64);
            cache.put_detail_at(
                mk_detail(&format!("tt00000{i:02}"), "movie", &format!("Movie {i}")),
                ts,
            );
        }
        assert_eq!(cache.details.len(), CATALOG_CACHE_MAX_DETAILS);
        assert_eq!(cache.detail_cached_at.len(), CATALOG_CACHE_MAX_DETAILS);

        // Touch oldest entry (#0) so #1 becomes LRU; touching MUST NOT reset its freshness timestamp!
        let ts0_before = cache.detail_cached_at("movie", "tt0000000").unwrap();
        cache.touch_detail("movie", "tt0000000");
        assert_eq!(cache.detail_cached_at("movie", "tt0000000"), Some(ts0_before));

        // Inserting #60 must evict #1 (true LRU) while preserving touched #0
        cache.put_detail_at(mk_detail("tt0000060", "movie", "Movie 60"), base);
        assert_eq!(cache.details.len(), CATALOG_CACHE_MAX_DETAILS);
        assert_eq!(cache.detail_cached_at.len(), CATALOG_CACHE_MAX_DETAILS);
        assert!(cache.get_detail("movie", "tt0000000").is_some(), "touched LRU entry #0 must survive");
        assert!(cache.get_detail("movie", "tt0000001").is_none(), "oldest untouched entry #1 must be evicted");
        assert!(cache.detail_cached_at("movie", "tt0000001").is_none(), "evicted timestamp must be cleaned up");
        assert!(cache.get_detail("movie", "tt0000060").is_some());

        // Setting an explicit much-older timestamp on #5 evicts #5 next
        cache
            .detail_cached_at
            .insert("movie:tt0000005".to_string(), base - chrono::Duration::hours(72));
        cache.put_detail_at(mk_detail("tt0000061", "movie", "Movie 61"), base);
        assert!(cache.get_detail("movie", "tt0000005").is_none(), "explicit oldest timestamp #5 must be evicted");

        // 2. Per-entry TTL: 2h for series, 24h for movie
        let mut ttl_cache = CatalogCache::default();
        let now = Utc::now();
        ttl_cache.put_detail_at(
            mk_detail("tt1111111", "series", "Ongoing Weekly Show"),
            now - chrono::Duration::minutes(119),
        );
        ttl_cache.put_detail_at(
            mk_detail("tt2222222", "series", "Stale Weekly Show"),
            now - chrono::Duration::minutes(121),
        );
        ttl_cache.put_detail_at(
            mk_detail("tt3333333", "movie", "Fresh Movie"),
            now - chrono::Duration::hours(23),
        );
        ttl_cache.put_detail_at(
            mk_detail("tt4444444", "movie", "Stale Movie"),
            now - chrono::Duration::hours(25),
        );

        assert!(!ttl_cache.is_detail_stale_at("series", "tt1111111", now));
        assert!(ttl_cache.is_detail_stale_at("series", "tt2222222", now));
        assert!(!ttl_cache.is_detail_stale_at("movie", "tt3333333", now));
        assert!(ttl_cache.is_detail_stale_at("movie", "tt4444444", now));
        assert!(ttl_cache.is_detail_stale_at("movie", "tt9999999", now));

        // 3. Backward-compatible deserialization of legacy JSON without `detail_cached_at`
        let legacy_detail = mk_detail("tt5555555", "series", "Legacy Cached Series");
        let legacy_json = json!({
            "home_bundle": null,
            "details": {
                "series:tt5555555": legacy_detail
            }
        });
        let legacy: CatalogCache =
            serde_json::from_value(legacy_json).expect("legacy CatalogCache without detail_cached_at must deserialize");
        assert!(legacy.detail_cached_at.is_empty());
        assert_eq!(
            legacy.get_detail("series", "tt5555555").unwrap().name,
            "Legacy Cached Series"
        );
        assert!(
            legacy.is_detail_stale("series", "tt5555555"),
            "legacy entries without per-entry timestamp must be treated as stale so they refresh once"
        );
    }

    #[test]
    fn meta_detail_mem_cache_lru_ttl_and_stale_refresh_decision() {
        let _guard = catalog_cache_test_lock();
        clear_meta_detail_mem_cache();

        let mk_detail = |id: &str, media_type: &str, name: &str| MetaDetail {
            id: id.to_string(),
            media_type: media_type.to_string(),
            name: name.to_string(),
            poster: None,
            background: None,
            logo: None,
            description: Some(format!("Rich overview for {name}")),
            release_info: Some("2025".to_string()),
            year: Some("2025".to_string()),
            runtime: Some("60 min".to_string()),
            imdb_rating: Some("8.5".to_string()),
            genres: vec!["Sci-Fi".to_string()],
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id: None,
            trailers: Vec::new(),
            awards: None,
            country: None,
        };

        // 1. Fill to META_DETAIL_MEM_CACHE_MAX (128), touch entry #0 via cached_meta_detail, then overflow
        for i in 0..META_DETAIL_MEM_CACHE_MAX {
            put_meta_detail_mem_cache(mk_detail(
                &format!("tt8000{i:03}"),
                "movie",
                &format!("Mem Movie {i}"),
            ));
        }
        assert!(StremioClient::cached_meta_detail("movie", "tt8000000").is_some());
        put_meta_detail_mem_cache(mk_detail("tt8000999", "movie", "Overflow Movie"));
        assert!(
            StremioClient::cached_meta_detail("movie", "tt8000000").is_some(),
            "touched LRU entry #0 must stay in mem cache"
        );
        assert!(
            StremioClient::cached_meta_detail("movie", "tt8000001").is_none(),
            "least-recently-used entry #1 must be evicted from mem cache"
        );
        assert!(StremioClient::cached_meta_detail("movie", "tt8000999").is_some());

        // 2. TTL staleness: stale entries STILL hydrate cached_meta_detail (0ms) while forcing network refresh!
        clear_meta_detail_mem_cache();
        let now = Utc::now();
        put_meta_detail_mem_cache_at(
            mk_detail("tt7100001", "series", "Fresh Series"),
            Some(now - chrono::Duration::minutes(45)),
        );
        put_meta_detail_mem_cache_at(
            mk_detail("tt7100002", "series", "Stale Series"),
            Some(now - chrono::Duration::hours(3)),
        );
        put_meta_detail_mem_cache_at(
            mk_detail("tt7100003", "movie", "Fresh Movie"),
            Some(now - chrono::Duration::hours(12)),
        );
        put_meta_detail_mem_cache_at(
            mk_detail("tt7100004", "movie", "Stale Movie"),
            Some(now - chrono::Duration::hours(26)),
        );

        assert!(!is_meta_detail_stale("series", "tt7100001"));
        assert!(!StremioClient::is_meta_detail_stale("series", "tt7100001"));
        assert!(is_meta_detail_stale("series", "tt7100002"));
        assert!(!is_meta_detail_stale("movie", "tt7100003"));
        assert!(is_meta_detail_stale("movie", "tt7100004"));
        assert!(is_meta_detail_stale("series", "tt7199999"));

        // Instant UI hydration works even when stale...
        assert_eq!(
            StremioClient::cached_meta_detail("series", "tt7100002").unwrap().name,
            "Stale Series"
        );
        assert_eq!(
            StremioClient::cached_meta_detail("movie", "tt7100004").unwrap().name,
            "Stale Movie"
        );
        // ...and touching a stale entry on read MUST NOT make it fresh!
        assert!(is_meta_detail_stale("series", "tt7100002"));
        assert!(is_meta_detail_stale("movie", "tt7100004"));

        // Fast-path cache decision returns Some ONLY for fresh entries, None for stale (forcing network refresh)
        assert!(fresh_cached_meta_detail_for_fast("series", "tt7100001").is_some());
        assert!(fresh_cached_meta_detail_for_fast("series", "tt7100002").is_none());
        assert!(fresh_cached_meta_detail_for_fast("movie", "tt7100003").is_some());
        assert!(fresh_cached_meta_detail_for_fast("movie", "tt7100004").is_none());

        clear_meta_detail_mem_cache();
    }

    #[test]
    fn seed_global_catalog_cache_hydrates_without_double_disk_read() {
        let _guard = catalog_cache_test_lock();

        let mk_detail = |id: &str, media_type: &str, name: &str| MetaDetail {
            id: id.to_string(),
            media_type: media_type.to_string(),
            name: name.to_string(),
            poster: None,
            background: None,
            logo: None,
            description: Some("Seeded synopsis".to_string()),
            release_info: Some("2025".to_string()),
            year: Some("2025".to_string()),
            runtime: Some("110 min".to_string()),
            imdb_rating: Some("8.1".to_string()),
            genres: vec!["Action".to_string()],
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id: None,
            trailers: Vec::new(),
            awards: None,
            country: None,
        };

        // 1. Isolated OnceLock proof: seeding before first access triggers ZERO fallback disk reads!
        let slot: OnceLock<RwLock<CatalogCache>> = OnceLock::new();
        let disk_loads = AtomicU64::new(0);
        let mut preloaded = CatalogCache::default();
        let now = Utc::now();
        preloaded.put_detail_at(mk_detail("tt6000001", "movie", "Preloaded Movie"), now);
        preloaded.put_detail_at(
            mk_detail("tt6000002", "series", "Stale Preloaded Show"),
            now - chrono::Duration::hours(4),
        );

        assert!(
            seed_catalog_cache_slot(&slot, preloaded.clone()),
            "first seed on uninitialized OnceLock must succeed directly"
        );
        let locked = slot.get_or_init(|| {
            disk_loads.fetch_add(1, Ordering::SeqCst);
            RwLock::new(CatalogCache::default())
        });
        assert_eq!(disk_loads.load(Ordering::SeqCst), 0, "seeded slot must never invoke disk loader");
        assert_eq!(
            locked.read().get_detail("movie", "tt6000001").unwrap().name,
            "Preloaded Movie"
        );

        // 2. Public `seed_global_catalog_cache` hydrates both global catalog cache and mem cache
        seed_global_catalog_cache(preloaded);
        assert_eq!(
            StremioClient::cached_meta_detail("movie", "tt6000001").unwrap().name,
            "Preloaded Movie"
        );
        assert!(!is_meta_detail_stale("movie", "tt6000001"));
        assert_eq!(
            StremioClient::cached_meta_detail("series", "tt6000002").unwrap().name,
            "Stale Preloaded Show"
        );
        assert!(is_meta_detail_stale("series", "tt6000002"));

        clear_meta_detail_mem_cache();
    }

    #[test]
    fn home_new_releases_query_and_unreleased_future_movie_filter() {
        let today = NaiveDate::from_ymd_opt(2026, 4, 20).unwrap();

        // Primary IMDb query for Home "Yeni Çıkanlar" uses Recent2025_2026, NewestDesc, min_votes >= 500, end <= today
        let movie_q = build_home_new_releases_query("movie");
        assert_eq!(movie_q.media_type, "movie");
        assert_eq!(movie_q.year_range, DiscoverYearRange::Recent2025_2026);
        assert_eq!(movie_q.sort, DiscoverSort::NewestDesc);
        assert!(movie_q.min_votes_override.unwrap_or(0) >= 500);

        let series_q = build_home_new_releases_query("series");
        assert_eq!(series_q.media_type, "series");
        assert!(series_q.min_votes_override.unwrap_or(0) >= 500);

        let movie_vars = super::super::discover::build_advanced_discover_variables_as_of(&movie_q, today);
        assert_eq!(
            movie_vars["constraints"]["releaseDateConstraint"]["releaseDateRange"]["end"],
            "2026-04-20"
        );
        assert!(
            movie_vars["constraints"]["userRatingsConstraint"]["ratingsCountRange"]["min"]
                .as_u64()
                .unwrap_or(0)
                >= 500
        );

        // Cinemeta fallback filter strips unreleased Dec 2026 & 2027 titles while keeping released rated hits
        let mk_summary = |id: &str, name: &str, release_info: Option<&str>, imdb: Option<&str>| {
            MetaSummary {
                id: id.to_string(),
                media_type: "movie".to_string(),
                name: name.to_string(),
                poster: None,
                background: None,
                logo: None,
                description: None,
                release_info: release_info.map(String::from),
                imdb_rating: imdb.map(String::from),
                genres: vec!["Action".to_string()],
                runtime: None,
            }
        };

        let raw = vec![
            mk_summary("tt21357150", "Avengers: Doomsday", Some("2026"), None),
            mk_summary("tt29999999", "Dune: Part Three", Some("2026-12-18"), Some("8.9")),
            mk_summary("tt28888888", "Upcoming 2027 Sequel", Some("2027"), Some("7.5")),
            mk_summary("tt27777777", "Released Early 2026 Hit", Some("2026"), Some("7.6")),
            mk_summary("tt26666666", "Released 2025 Hit", Some("2025"), Some("8.0")),
        ];
        let filtered = filter_released_new_releases(raw, today);
        let ids: Vec<&str> = filtered.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["tt27777777", "tt26666666"]);
    }

    #[test]
    fn normalize_manifest_url_is_utf8_safe_for_turkish_and_multibyte_strings() {
        // Multi-byte Turkish characters where byte index 10 splits a UTF-8 codepoint must NEVER panic
        assert_eq!(normalize_manifest_url("ŞölenİçinTürkçe"), None);
        assert_eq!(normalize_manifest_url("ÜçÇiçekÖrücü"), None);
        assert_eq!(normalize_manifest_url("İĞÜŞÖÇığüşöç"), None);
        assert_eq!(
            normalize_manifest_url("STREMIO://torrentio.strem.fun/manifest.json"),
            Some("https://torrentio.strem.fun/manifest.json".to_string())
        );
        assert_eq!(
            normalize_manifest_url("  stremio://comet.elfhosted.com/manifest.json  "),
            Some("https://comet.elfhosted.com/manifest.json".to_string())
        );
    }

    #[test]
    fn installed_addon_parses_logo_configurable_and_builds_configure_url() {
        let manifest = json!({
            "id": "com.stremio.torrentio.addon",
            "name": "Torrentio",
            "version": "0.0.15",
            "description": "Streams",
            "logo": "https://torrentio.strem.fun/images/logo_v1.png",
            "resources": ["stream"],
            "types": ["movie", "series"],
            "behaviorHints": {
                "configurable": true,
                "configurationRequired": false
            }
        });
        let addon = parse_manifest_to_addon(
            &manifest,
            "stremio://torrentio.strem.fun/manifest.json",
            false,
        )
        .expect("parse manifest");

        assert_eq!(
            addon.logo.as_deref(),
            Some("https://torrentio.strem.fun/images/logo_v1.png")
        );
        assert!(addon.configurable);
        assert!(!addon.configuration_required);
        assert_eq!(
            addon.configure_url().as_deref(),
            Some("https://torrentio.strem.fun/configure")
        );

        // Legacy session JSON without new fields deserializes seamlessly (backward-compatible)
        let legacy_json = json!({
            "id": "com.linvo.cinemeta",
            "name": "Cinemeta",
            "transport_url": "https://v3-cinemeta.strem.io/manifest.json"
        });
        let legacy: InstalledAddon =
            serde_json::from_value(legacy_json).expect("legacy InstalledAddon deserializes");
        assert_eq!(legacy.logo, None);
        assert!(!legacy.configurable);
        assert!(!legacy.configuration_required);
        assert_eq!(legacy.configure_url(), None);
        assert!(legacy.enabled);
    }

    #[test]
    fn default_guest_addons_ships_all_eight_starter_pack_addons_with_cinemeta_catalogs_and_logos() {
        let guest = default_guest_addons();
        let curated_starters: Vec<AddonCatalogEntry> = curated_featured_addons()
            .into_iter()
            .filter(|a| a.starter_pack)
            .collect();

        assert_eq!(guest.len(), 8, "guest mode must ship all 8 starter pack addons");
        assert_eq!(guest.len(), curated_starters.len());

        for (installed, expected) in guest.iter().zip(curated_starters.iter()) {
            assert_eq!(installed.id, expected.id);
            assert_eq!(installed.name, expected.name);
            assert_eq!(installed.version, expected.version);
            assert_eq!(installed.transport_url, expected.transport_url);
            assert_eq!(installed.logo, expected.logo);
            assert_eq!(installed.resources, expected.resources);
            assert_eq!(installed.types, expected.types);
            assert_eq!(installed.official, expected.official);
            assert_eq!(installed.configurable, expected.configurable);
            assert_eq!(
                installed.configuration_required,
                expected.configuration_required
            );
            assert!(installed.enabled);
            assert!(!installed.configuration_required);
            assert!(
                is_default_guest_addon(installed),
                "every starter guest addon '{}' must match is_default_guest_addon",
                installed.name
            );
        }

        // Cinemeta retains all 6 default catalogs
        let cinemeta = guest
            .iter()
            .find(|a| a.id == "com.linvo.cinemeta")
            .expect("Cinemeta must be present in guest defaults");
        assert_eq!(cinemeta.catalogs, default_cinemeta_catalogs());
        assert_eq!(cinemeta.catalogs.len(), 6);

        // Non-Cinemeta starter addons carry non-empty logos & configurable flags match curated
        assert!(guest
            .iter()
            .filter(|a| a.id != "com.linvo.cinemeta")
            .all(|a| a.logo.as_deref().is_some_and(|l| l.starts_with("https://"))));
        let torrentio = guest
            .iter()
            .find(|a| a.id == "com.stremio.torrentio.addon")
            .expect("Torrentio must be in guest defaults");
        assert!(torrentio.configurable);
        assert_eq!(
            torrentio.configure_url().as_deref(),
            Some("https://torrentio.strem.fun/configure")
        );

        // Legacy Torrentio Lite still matches is_default_guest_addon
        let legacy_lite = InstalledAddon {
            id: "com.stremio.torrentio.lite".into(),
            name: "Torrentio Lite".into(),
            version: "0.0.15".into(),
            description: String::new(),
            transport_url: "https://torrentio.strem.fun/lite/manifest.json".into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into()],
            catalogs: Vec::new(),
            official: false,
            enabled: true,
            configurable: true,
            configuration_required: false,
        };
        assert!(is_default_guest_addon(&legacy_lite));

        // Custom-configured Comet (different URL) & custom non-starter addon are NOT treated as guest defaults
        let custom_comet = InstalledAddon {
            id: "comet.elfhosted.com".into(),
            name: "Comet RD".into(),
            version: "2.0.0".into(),
            description: String::new(),
            transport_url: "https://comet.elfhosted.com/eyJkZWJyaWQiOiJSRCAifQ==/manifest.json"
                .into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into()],
            catalogs: Vec::new(),
            official: false,
            enabled: true,
            configurable: true,
            configuration_required: false,
        };
        assert!(!is_default_guest_addon(&custom_comet));
    }

    #[test]
    fn stremio_session_merge_synced_addons_preserves_order_enabled_flags_and_guest_addons() {
        let mk = |id: &str, name: &str, url: &str, enabled: bool| InstalledAddon {
            id: id.into(),
            name: name.into(),
            version: "1.0.0".into(),
            description: String::new(),
            transport_url: url.into(),
            logo: None,
            resources: vec!["stream".into()],
            types: vec!["movie".into()],
            catalogs: Vec::new(),
            official: false,
            enabled,
            configurable: false,
            configuration_required: false,
        };

        let mut session = StremioSession::guest();
        assert_eq!(session.addons.len(), 8);
        // User toggled Cinemeta off locally, still had legacy v0.5.0 Torrentio Lite from an upgrade,
        // AND installed custom-configured Comet RD + TurkceAltyazi.Org + custom MediaFusion while in guest mode.
        session.addons[0].enabled = false;
        session.add_or_update_addon(mk(
            "com.stremio.torrentio.lite",
            "Torrentio Lite",
            "https://torrentio.strem.fun/lite/manifest.json",
            true,
        ));
        session.add_or_update_addon(mk(
            "comet.elfhosted.com",
            "Comet | Custom RD",
            "https://comet.elfhosted.com/eyJkZWJyaWQiOiJyZCJ9/manifest.json",
            true,
        ));
        session.add_or_update_addon(mk(
            "org.community.turkcealtyaziorg",
            "TurkceAltyazi.Org",
            "https://5a0d1888fa64-turkcealtyaziorg.baby-beamup.club/manifest.json",
            true,
        ));
        session.add_or_update_addon(mk(
            "stremio.addons.mediafusion|elfhosted",
            "MediaFusion Custom",
            "https://mediafusion.elfhosted.com/D-local/manifest.json",
            true,
        ));

        // Remote Stremio account has Cinemeta, Torrentio RD, and MediaFusion (with custom RD URL)
        let remote = vec![
            mk(
                "com.linvo.cinemeta",
                "Cinemeta",
                "https://v3-cinemeta.strem.io/manifest.json",
                true,
            ),
            mk(
                "com.stremio.torrentio.addon",
                "Torrentio RD",
                "https://torrentio.strem.fun/realdebrid=SECRET/manifest.json",
                true,
            ),
            mk(
                "stremio.addons.mediafusion|elfhosted",
                "MediaFusion RD",
                "https://mediafusion.elfhosted.com/D-token/manifest.json",
                true,
            ),
        ];

        session.merge_synced_addons(remote);

        let ids: Vec<&str> = session.addons.iter().map(|a| a.id.as_str()).collect();
        // Remote order preserved first (Cinemeta, Torrentio RD, MediaFusion RD),
        // then non-default custom local addons not already matched by URL or id (custom Comet RD, TurkceAltyazi.Org).
        // Unconfigured 8 starter pack guest defaults AND legacy Torrentio Lite are NOT leaked;
        // custom local MediaFusion is deduped cleanly by id!
        assert_eq!(
            ids,
            vec![
                "com.linvo.cinemeta",
                "com.stremio.torrentio.addon",
                "stremio.addons.mediafusion|elfhosted",
                "comet.elfhosted.com",
                "org.community.turkcealtyaziorg",
            ]
        );
        // Local `enabled = false` preserved on matching Cinemeta URL
        assert!(!session.addons[0].enabled);
        assert!(session.addons[1].enabled);
    }

    #[test]
    fn addon_catalog_curated_categories_turkish_search_and_configure_urls() {
        let curated = curated_featured_addons();
        assert_eq!(curated.len(), 15);

        let starter_count = curated.iter().filter(|a| a.starter_pack).count();
        assert_eq!(starter_count, 8, "expected 8 zero-config starter pack addons");
        assert!(
            curated
                .iter()
                .filter(|a| a.starter_pack)
                .all(|a| !a.configuration_required),
            "every starter pack addon must be zero-config-required"
        );

        // Tab & Category Turkish labels
        assert_eq!(AddonCatalogTab::Installed.label(), "Yüklü");
        assert_eq!(AddonCatalogTab::Community.label(), "Topluluk");
        assert_eq!(AddonCatalogTab::Official.label(), "Resmi");
        assert_eq!(AddonCatalogCategory::Featured.label(), "Önerilen");
        assert_eq!(AddonCatalogCategory::Subtitles.label(), "Altyazı");

        // Category filters
        let torrentio = curated.iter().find(|a| a.name == "Torrentio").unwrap();
        assert!(torrentio.matches_category(AddonCatalogCategory::All));
        assert!(torrentio.matches_category(AddonCatalogCategory::Featured));
        assert!(torrentio.matches_category(AddonCatalogCategory::Streams));
        assert!(torrentio.matches_category(AddonCatalogCategory::Movies));
        assert!(torrentio.matches_category(AddonCatalogCategory::Series));
        assert!(torrentio.matches_category(AddonCatalogCategory::Anime));
        assert!(!torrentio.matches_category(AddonCatalogCategory::Subtitles));
        assert_eq!(
            torrentio.configure_url().as_deref(),
            Some("https://torrentio.strem.fun/configure")
        );

        let tr_sub = curated
            .iter()
            .find(|a| a.name == "TurkceAltyazi.Org")
            .unwrap();
        assert!(tr_sub.matches_category(AddonCatalogCategory::Subtitles));
        assert!(!tr_sub.matches_category(AddonCatalogCategory::Streams));
        assert!(tr_sub.configuration_required);
        assert_eq!(
            tr_sub.configure_url().as_deref(),
            Some("https://5a0d1888fa64-turkcealtyaziorg.baby-beamup.club/configure")
        );

        // Turkish case-folding search (İ/I/ı/Ş/Ğ/Ü/Ö/Ç)
        assert!(tr_sub.matches_query("TÜRKÇE ALTYAZI"));
        assert!(tr_sub.matches_query("türkçe"));
        assert!(tr_sub.matches_query("altyazı"));
        let kitsu = curated.iter().find(|a| a.name == "Anime Kitsu").unwrap();
        assert!(kitsu.matches_category(AddonCatalogCategory::Anime));
        assert!(kitsu.matches_query("ANİME KİTSU"));
        assert_eq!(kitsu.configure_url(), None);
    }

    #[test]
    fn parse_official_community_fallback_and_mock_http_addon_catalog_bundle() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let official_json = json!({
            "addons": [
                {
                    "transportUrl": "https://v3-cinemeta.strem.io/manifest.json",
                    "manifest": {
                        "id": "com.linvo.cinemeta",
                        "name": "Cinemeta",
                        "version": "3.0.14",
                        "description": "Official catalog",
                        "resources": ["catalog", "meta"],
                        "types": ["movie", "series"]
                    },
                    "flags": { "official": true }
                },
                {
                    "transportUrl": "https://watchhub.strem.io/manifest.json",
                    "manifest": {
                        "id": "com.stremio.watchhub",
                        "name": "WatchHub",
                        "version": "1.0.0",
                        "description": "Find where to watch",
                        "resources": [{"name": "stream", "types": ["movie", "series"]}],
                        "types": ["movie", "series"]
                    },
                    "flags": { "official": true }
                }
            ]
        });

        let community_json = json!({
            "addons": [
                {
                    "transportUrl": "https://api.rwind.app/manifest.json",
                    "manifest": {
                        "id": "app.rwind",
                        "name": "Rwind",
                        "version": "1.14.0",
                        "description": "Up Next & lists",
                        "logo": "https://rwind.app/addon-logo.png",
                        "resources": ["catalog", {"name": "meta"}],
                        "types": ["movie", "series"],
                        "behaviorHints": {
                            "configurable": true,
                            "configurationRequired": true
                        }
                    }
                }
            ]
        });

        // Raw JSON array mirror (api.strem.io/addonscollection.json)
        let fallback_array_json = json!([
            {
                "transportUrl": "https://fallback-community.example/manifest.json",
                "manifest": {
                    "id": "org.fallback.addon",
                    "name": "Fallback Community Addon",
                    "version": "2.0.0",
                    "description": "From addonscollection.json mirror",
                    "resources": ["subtitles"],
                    "types": ["movie"]
                }
            }
        ]);

        let parsed_off = parse_addon_catalog_json(&official_json, true);
        assert_eq!(parsed_off.len(), 2);
        assert!(parsed_off.iter().all(|a| a.official));
        assert_eq!(parsed_off[1].resources, vec!["stream"]);

        let parsed_com = parse_addon_catalog_json(&community_json, false);
        assert_eq!(parsed_com.len(), 1);
        assert!(parsed_com[0].configurable);
        assert!(parsed_com[0].configuration_required);
        assert_eq!(
            parsed_com[0].configure_url().as_deref(),
            Some("https://api.rwind.app/configure")
        );

        let parsed_fb = parse_addon_catalog_json(&fallback_array_json, false);
        assert_eq!(parsed_fb.len(), 1);
        assert_eq!(parsed_fb[0].id, "org.fallback.addon");

        // End-to-end mock HTTP fetch + fallback + offline resilience
        crate::tokio_runtime().block_on(async {
            let off_str = Arc::new(official_json.to_string());
            let com_str = Arc::new(community_json.to_string());
            let fb_str = Arc::new(fallback_array_json.to_string());

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let o = Arc::clone(&off_str);
            let c = Arc::clone(&com_str);
            let f = Arc::clone(&fb_str);

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let o = Arc::clone(&o);
                    let c = Arc::clone(&c);
                    let f = Arc::clone(&f);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        let path = req
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let (status, body) = match path {
                            "/official.json" => ("200 OK", o.as_str()),
                            "/community.json" => ("200 OK", c.as_str()),
                            "/fallback.json" => ("200 OK", f.as_str()),
                            _ => ("500 Internal Server Error", "{}"),
                        };
                        let resp = format!(
                            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            });

            let client = StremioClient::new();

            // 1. Primary official + community merge includes curated Torrentio/Comet/MediaFusion/TMDB + live Rwind
            let b1 = client
                .fetch_addon_catalog_bundle_from_urls(
                    &format!("http://{addr}/official.json"),
                    &format!("http://{addr}/community.json"),
                    &format!("http://{addr}/fallback.json"),
                )
                .await;
            assert!(b1.fetched_at.is_some());
            assert!(b1.official.iter().any(|a| a.id == "com.stremio.watchhub"));
            assert!(b1.community.iter().any(|a| a.id == "com.stremio.torrentio.addon"));
            assert!(b1.community.iter().any(|a| a.id == "comet.elfhosted.com"));
            assert!(b1.community.iter().any(|a| a.id == "stremio.addons.mediafusion|elfhosted"));
            assert!(b1.community.iter().any(|a| a.id == "tmdb-addon"));
            assert!(b1.community.iter().any(|a| a.id == "app.rwind"));

            // 2. When primary community.json returns 500, automatically falls back to addonscollection.json
            let b2 = client
                .fetch_addon_catalog_bundle_from_urls(
                    &format!("http://{addr}/official.json"),
                    &format!("http://{addr}/broken-community.json"),
                    &format!("http://{addr}/fallback.json"),
                )
                .await;
            assert!(b2.fetched_at.is_some());
            assert!(b2.community.iter().any(|a| a.id == "org.fallback.addon"));

            // 3. Offline graceful fallback returns curated addons without error
            let b_offline = client
                .fetch_addon_catalog_bundle_from_urls(
                    &format!("http://{addr}/fail1"),
                    &format!("http://{addr}/fail2"),
                    &format!("http://{addr}/fail3"),
                )
                .await;
            assert!(b_offline.fetched_at.is_none());
            assert_eq!(b_offline.featured.len(), 15);
            assert!(!b_offline.official.is_empty());
            assert!(!b_offline.community.is_empty());

            srv.abort();
        });
    }

    #[test]
    fn canonical_metahub_urls_and_awards_country_parsing() {
        assert_eq!(
            metahub_poster_url("tt15239678").as_deref(),
            Some("https://images.metahub.space/poster/medium/tt15239678/img")
        );
        assert_eq!(
            metahub_background_url("tt15239678").as_deref(),
            Some("https://images.metahub.space/background/medium/tt15239678/img")
        );
        assert_eq!(
            canonicalize_metahub_url("https://live.metahub.space/poster/medium/tt15239678/img"),
            "https://images.metahub.space/poster/medium/tt15239678/img"
        );

        let payload = json!({
            "meta": {
                "id": "tt15239678",
                "type": "movie",
                "name": "Dune: Part Two",
                "poster": "https://live.metahub.space/poster/medium/tt15239678/img",
                "background": "https://live.metahub.space/background/medium/tt15239678/img",
                "awards": "Won 2 Oscars. 126 wins &amp; 375 nominations total",
                "country": "United States, Canada"
            }
        });
        let detail = parse_cinemeta_detail(&payload, "movie").expect("parse detail");
        assert_eq!(
            detail.poster.as_deref(),
            Some("https://images.metahub.space/poster/medium/tt15239678/img")
        );
        assert_eq!(
            detail.background.as_deref(),
            Some("https://images.metahub.space/background/medium/tt15239678/img")
        );
        assert_eq!(
            detail.awards.as_deref(),
            Some("Won 2 Oscars. 126 wins & 375 nominations total")
        );
        assert_eq!(detail.country.as_deref(), Some("United States, Canada"));

        assert_eq!(
            format_awards_tr("Won 2 Oscars. 126 wins & 375 nominations total").as_deref(),
            Some("2 Oscar · 126 Ödül")
        );
        assert_eq!(
            format_awards_tr("Nominated for 5 Oscars. 12 wins & 40 nominations total").as_deref(),
            Some("5 Oscar Adaylığı · 12 Ödül")
        );
        assert_eq!(
            format_awards_tr("Won 16 Primetime Emmys. 155 wins & 247 nominations total").as_deref(),
            Some("16 Emmy · 155 Ödül")
        );
        assert_eq!(
            format_awards_tr("18 wins & 42 nominations total").as_deref(),
            Some("18 Ödül")
        );
        assert_eq!(format_awards_tr("N/A"), None);
        assert_eq!(format_awards_tr("   "), None);
    }

    #[test]
    fn meta_detail_single_flight_coalesces_concurrent_requests() {
        let rt = crate::tokio_runtime();
        let hits = Arc::new(AtomicU64::new(0));

        let (r1, r2) = rt.block_on(async {
            let key = format!("movie:tt_sf_{}", uuid::Uuid::new_v4());
            let h1 = Arc::clone(&hits);
            let h2 = Arc::clone(&hits);
            let k1 = key.clone();
            let k2 = key;
            let f1 = coalesce_meta_detail_flight(k1, || async move {
                h1.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                Ok(MetaSummary {
                    id: "tt15239678".to_string(),
                    media_type: "movie".to_string(),
                    name: "Dune: Part Two".to_string(),
                    poster: None,
                    background: None,
                    logo: None,
                    description: None,
                    release_info: Some("2024".to_string()),
                    imdb_rating: Some("8.5".to_string()),
                    genres: vec!["Sci-Fi".to_string()],
                    runtime: Some("166 min".to_string()),
                }
                .to_fallback_detail())
            });
            let f2 = coalesce_meta_detail_flight(k2, || async move {
                h2.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(60)).await;
                Err(anyhow!("follower must never execute loader"))
            });
            tokio::join!(f1, f2)
        });

        assert_eq!(r1.expect("leader ok").id, "tt15239678");
        assert_eq!(r2.expect("follower ok").id, "tt15239678");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "concurrent callers must coalesce onto a single loader execution"
        );
    }
}
