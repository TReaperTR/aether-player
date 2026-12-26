//! Resumable offline downloads manager with automatic Turkish/AI subtitle bundling.
//!
//! Architecture:
//! - Fixed manifest at `%APPDATA%\aether-gpui\downloads\downloads.json` (+ `downloads.bak.json` backup),
//!   persisted atomically via sibling temp + `sync_all()` + Win32 `MoveFileExW`.
//! - User-configurable media folder (default `dirs::video_dir().join("AetherPlayer")`, fallback
//!   `%APPDATA%\aether-gpui\downloads\media`). Each `DownloadItem` records its own `storage_dir`
//!   so changing `config.download_dir` never orphans previously downloaded titles.
//! - Lock-free `DownloadLiveMetrics` (`Arc<DownloadLiveMetrics>`) for 250ms GPUI UI polling.
//! - Resumable HTTP/P2P downloader with `206 Partial Content`, `200 OK`, `416 Range Not Satisfiable`
//!   finalization, disk free-space guard, 512 KiB buffered I/O, 3-candidate automatic failover,
//!   mid-stream stall auto-retry, responsive Pause/Cancel, and atomic `.part` -> final rename.
//! - Parallel offline poster (`<id>.jpg`) + TR/EN `.vtt` subtitle + AI EN->TR fallback +
//!   post-download embedded MKV/MP4 FFmpeg subtitle extraction fallback.

use std::fs::{self, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use regex::Regex;
use reqwest::header::{CONTENT_RANGE, CONTENT_TYPE, RANGE};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};

use crate::api::stremio::{InstalledAddon, RawAddonStream};
use crate::core::ai_subtitles::{
    ai_subtitle_pooled_client, discover_ffmpeg_path, extract_embedded_subtitle_cues,
    is_text_subtitle_codec, resolve_active_backend_with_preset,
    translate_cues_with_resolved_backend, AiSubtitleConfig, AiTranslateHints, LocalAiModelPreset,
    MediaSubtitleContext,
};
use crate::core::config::{app_data_dir, PreferredLang};
use crate::core::stream_ranker::{stream_blacklist_key, RankedStream};
use crate::core::subtitles::{
    cues_to_vtt, download_and_validate_subtitle_to_vtt, normalize_lang, parse_subtitle_cues,
    rename_file_atomic_win32, search_subtitles_with_context, write_file_atomic_win32,
    SubtitleCandidate, SubtitleSearchOptions, VideoMatchContext,
};
use crate::core::win_integration::disk_free_space_bytes;
use crate::player::server::{is_localhost_url, StreamKind, StreamingBridge};

/// Maximum concurrent active video downloads (keeps bandwidth + disk I/O responsive).
pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;

/// Minimum required free disk headroom after receiving exact HTTP `Content-Length` (256 MiB).
pub const MIN_DISK_HEADROOM_BYTES: u64 = 256 * 1024 * 1024;

/// Pre-start free disk headroom when candidate size hint is known (512 MiB).
pub const START_DISK_HEADROOM_BYTES: u64 = 512 * 1024 * 1024;

/// Minimum free disk space required when candidate size is unknown (2 GiB).
pub const UNKNOWN_SIZE_MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Minimum valid completed video size in production (1 MiB sanity check against truncated/error bodies).
pub const MIN_VALID_VIDEO_BYTES: u64 = 1024 * 1024;

/// Maximum offline poster/still download size (4 MiB).
pub const MAX_POSTER_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of diverse failover candidates tried per download item.
pub const MAX_DOWNLOAD_CANDIDATES: usize = 3;

const DOWNLOAD_BUF_CAPACITY: usize = 512 * 1024;
const HEADER_WAIT_TIMEOUT: Duration = Duration::from_secs(20);
const P2P_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(25);
const HTTP_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(12);
const MID_STREAM_STALL_TIMEOUT: Duration = Duration::from_secs(45);
const RESPONSIVE_POLL_SLICE: Duration = Duration::from_millis(150);
const MAX_MID_STREAM_STALL_RETRIES: u8 = 2;
const FFMPEG_PROBE_TIMEOUT_SECS: u64 = 10;

// ============================================================================
// STORAGE PATHS & FORMATTING HELPERS
// ============================================================================

/// Returns `%APPDATA%\aether-gpui\downloads\downloads.json`.
pub fn downloads_manifest_path() -> PathBuf {
    app_data_dir().join("downloads").join("downloads.json")
}

/// Returns `%APPDATA%\aether-gpui\downloads\downloads.bak.json`.
pub fn downloads_backup_path() -> PathBuf {
    app_data_dir().join("downloads").join("downloads.bak.json")
}

/// Returns the active media download directory:
/// 1. Explicit `override_dir` (from `AppConfig::download_dir`) when non-empty
/// 2. Windows `FOLDERID_Videos\AetherPlayer` (`dirs::video_dir()`)
/// 3. Fallback `%APPDATA%\aether-gpui\downloads\media`
pub fn default_download_media_dir(override_dir: Option<&str>) -> PathBuf {
    if let Some(custom) = override_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(custom);
    }
    if let Some(videos) = dirs::video_dir() {
        return videos.join("AetherPlayer");
    }
    app_data_dir().join("downloads").join("media")
}

/// Formats byte counts cleanly for UI storage summaries (`"1.85 GB"`, `"420.5 MB"`, `"64 KB"`).
pub fn format_bytes_human(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const TIB: f64 = 1024.0 * 1024.0 * 1024.0 * 1024.0;

    let b = bytes as f64;
    if b >= TIB {
        format!("{:.2} TB", b / TIB)
    } else if b >= GIB {
        format!("{:.2} GB", b / GIB)
    } else if b >= MIB {
        format!("{:.1} MB", b / MIB)
    } else if bytes >= 1024 {
        format!("{} KB", (b / KIB).round() as u64)
    } else {
        format!("{bytes} B")
    }
}

/// Formats transfer speed cleanly for active download rows (`"14.2 MB/s"`, `"720 KB/s"`).
pub fn format_speed_human(bps: u64) -> String {
    if bps == 0 {
        return "0 KB/s".to_string();
    }
    format!("{}/s", format_bytes_human(bps))
}

/// Formats remaining ETA seconds in compact Turkish (`"4 dk 12 sn"`, `"1 sa 15 dk"`, `"Hesaplanıyor..."`).
pub fn format_eta_tr(secs: u64) -> String {
    if secs == u64::MAX {
        return "Hesaplanıyor...".to_string();
    }
    if secs == 0 {
        return "< 1 sn".to_string();
    }
    if secs < 60 {
        return format!("{secs} sn");
    }
    if secs < 3600 {
        let mins = secs / 60;
        let rem_secs = secs % 60;
        if rem_secs == 0 {
            return format!("{mins} dk");
        }
        return format!("{mins} dk {rem_secs} sn");
    }
    let hours = secs / 3600;
    let rem_mins = (secs % 3600) / 60;
    if rem_mins == 0 {
        format!("{hours} sa")
    } else {
        format!("{hours} sa {rem_mins} dk")
    }
}

// ============================================================================
// DATA MODELS (FORWARD-SAFE SERDE)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    #[default]
    Queued,
    Resolving,
    Downloading,
    SubtitlePreparing,
    Paused,
    Completed,
    Failed(String),
}

impl DownloadStatus {
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Resolving | Self::Downloading | Self::SubtitlePreparing
        )
    }

    pub fn is_completed(&self) -> bool {
        matches!(self, Self::Completed)
    }

    pub fn is_paused(&self) -> bool {
        matches!(self, Self::Paused)
    }

    pub fn is_failed(&self) -> bool {
        matches!(self, Self::Failed(_))
    }

    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Queued => "Sırada",
            Self::Resolving => "Kaynak hazırlanıyor...",
            Self::Downloading => "İndiriliyor",
            Self::SubtitlePreparing => "Altyazı hazırlanıyor...",
            Self::Paused => "Duraklatıldı",
            Self::Completed => "Hazır",
            Self::Failed(_) => "Başarısız",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DownloadSubtitleStatus {
    #[default]
    Pending,
    ReadyTr { source: String },
    ReadyAiTr { engine: String },
    ReadyEnOnly,
    Missing,
}

impl DownloadSubtitleStatus {
    pub fn has_turkish(&self) -> bool {
        matches!(self, Self::ReadyTr { .. } | Self::ReadyAiTr { .. })
    }

    pub fn badge_label_tr(&self) -> &'static str {
        match self {
            Self::Pending => "Altyazı Hazırlanıyor",
            Self::ReadyTr { .. } => "TR Altyazı Hazır",
            Self::ReadyAiTr { .. } => "AI TR Altyazı",
            Self::ReadyEnOnly => "Yalnızca EN",
            Self::Missing => "Altyazı Yok",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DownloadCandidateSpec {
    pub stream: RawAddonStream,
    pub quality_label: String,
    pub size_bytes_hint: Option<u64>,
    pub release_name: String,
    pub release_group: Option<String>,
    pub candidate_key: String,
}

impl DownloadCandidateSpec {
    /// Builds a download candidate descriptor from a ranked stream selection.
    pub fn from_ranked(ranked: &RankedStream) -> Self {
        let size_bytes_hint = ranked.stream.video_size.or_else(|| {
            ranked
                .meta
                .size_mb
                .filter(|mb| mb.is_finite() && *mb > 0.0)
                .map(|mb| (mb * 1024.0 * 1024.0).round() as u64)
        });
        let release_name = ranked
            .stream
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| {
                let rel = ranked.meta.release_title.trim();
                if !rel.is_empty() {
                    rel.to_string()
                } else {
                    ranked.stream.title.trim().to_string()
                }
            });
        Self {
            stream: ranked.stream.clone(),
            quality_label: ranked.meta.spec_summary(false),
            size_bytes_hint,
            release_name,
            release_group: ranked.meta.release_group.clone(),
            candidate_key: stream_blacklist_key(&ranked.stream),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadItem {
    pub id: String,
    pub imdb_id: String,
    pub media_type: String,
    pub title: String,
    pub year: Option<String>,
    pub genres: Vec<String>,
    pub overview: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub episode_title: Option<String>,
    pub remote_poster_url: Option<String>,
    pub storage_dir: PathBuf,
    pub video_filename: String,
    pub sub_tr_filename: Option<String>,
    pub sub_en_filename: Option<String>,
    pub poster_filename: Option<String>,
    pub status: DownloadStatus,
    pub subtitle_status: DownloadSubtitleStatus,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub quality_label: String,
    pub release_name: String,
    pub release_group: Option<String>,
    pub active_candidate_idx: usize,
    pub active_candidate_key: Option<String>,
    pub active_info_hash: Option<String>,
    pub candidates: Vec<DownloadCandidateSpec>,
    pub created_at: DateTime<Utc>,
    pub completed_at: Option<DateTime<Utc>>,
}

impl Default for DownloadItem {
    fn default() -> Self {
        Self {
            id: String::new(),
            imdb_id: String::new(),
            media_type: "movie".to_string(),
            title: String::new(),
            year: None,
            genres: Vec::new(),
            overview: None,
            season: None,
            episode: None,
            episode_title: None,
            remote_poster_url: None,
            storage_dir: PathBuf::new(),
            video_filename: String::new(),
            sub_tr_filename: None,
            sub_en_filename: None,
            poster_filename: None,
            status: DownloadStatus::Queued,
            subtitle_status: DownloadSubtitleStatus::Pending,
            downloaded_bytes: 0,
            total_bytes: None,
            quality_label: String::new(),
            release_name: String::new(),
            release_group: None,
            active_candidate_idx: 0,
            active_candidate_key: None,
            active_info_hash: None,
            candidates: Vec::new(),
            created_at: Utc::now(),
            completed_at: None,
        }
    }
}

impl DownloadItem {
    /// Deterministic filesystem-safe item ID (`"tt16358384"` or `"tt16358384_s01e03"`).
    /// Prevents duplicate downloads for the same movie/episode and provides O(1) lookup.
    pub fn canonical_id(imdb_id: &str, season: Option<u32>, episode: Option<u32>) -> String {
        let mut slug = String::with_capacity(imdb_id.len());
        for ch in imdb_id.trim().chars() {
            if ch.is_ascii_alphanumeric() {
                slug.push(ch.to_ascii_lowercase());
            } else if ch == '_' || ch == '-' || ch == ':' {
                if !slug.ends_with('_') {
                    slug.push('_');
                }
            }
        }
        let clean = slug.trim_matches('_');
        let base = if clean.is_empty() { "item" } else { clean };

        match (season, episode) {
            (Some(s), Some(e)) if s > 0 && e > 0 => format!("{base}_s{s:02}e{e:02}"),
            _ => base.to_string(),
        }
    }

    /// Infers a clean video file extension (`"mkv"`, `"mp4"`, `"webm"`, etc.) from an optional
    /// filename hint and HTTP `Content-Type`, defaulting to `"mkv"`.
    pub fn infer_video_extension(
        filename_hint: Option<&str>,
        content_type: Option<&str>,
    ) -> &'static str {
        if let Some(ext) = filename_hint
            .and_then(|f| Path::new(f.trim()).extension())
            .and_then(|e| e.to_str())
        {
            match ext.to_ascii_lowercase().as_str() {
                "mp4" | "m4v" => return "mp4",
                "mkv" => return "mkv",
                "webm" => return "webm",
                "avi" => return "avi",
                "mov" => return "mov",
                "ts" | "m2ts" => return "ts",
                _ => {}
            }
        }
        if let Some(ct) = content_type.map(|s| s.trim().to_ascii_lowercase()) {
            if ct.contains("video/mp4") {
                return "mp4";
            }
            if ct.contains("video/webm") {
                return "webm";
            }
            if ct.contains("matroska") {
                return "mkv";
            }
            if ct.contains("video/mp2t") {
                return "ts";
            }
        }
        "mkv"
    }

    pub fn video_path(&self) -> PathBuf {
        self.storage_dir.join(&self.video_filename)
    }

    pub fn part_path(&self) -> PathBuf {
        self.storage_dir.join(format!("{}.part", self.video_filename))
    }

    pub fn sub_tr_path(&self) -> Option<PathBuf> {
        self.sub_tr_filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|f| self.storage_dir.join(f))
    }

    pub fn sub_en_path(&self) -> Option<PathBuf> {
        self.sub_en_filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|f| self.storage_dir.join(f))
    }

    pub fn poster_path(&self) -> Option<PathBuf> {
        self.poster_filename
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|f| self.storage_dir.join(f))
    }

    pub fn is_series(&self) -> bool {
        self.media_type.eq_ignore_ascii_case("series")
            || (self.season.is_some() && self.episode.is_some())
    }

    pub fn episode_tag(&self) -> Option<String> {
        match (self.season, self.episode) {
            (Some(s), Some(e)) if s > 0 && e > 0 => Some(format!("S{s:02}E{e:02}")),
            _ => None,
        }
    }

    /// Returns normalized download progress in `0.0..=1.0` using live atomic telemetry when active.
    pub fn progress_fraction(&self, live: Option<&DownloadLiveMetrics>) -> f32 {
        if matches!(self.status, DownloadStatus::Completed) {
            return 1.0;
        }
        let (downloaded, total) = if let Some(metrics) = live {
            if self.status.is_active() {
                (
                    metrics.downloaded_bytes(),
                    metrics.total_bytes().or(self.total_bytes),
                )
            } else {
                (
                    self.downloaded_bytes.max(metrics.downloaded_bytes()),
                    metrics.total_bytes().or(self.total_bytes),
                )
            }
        } else {
            (self.downloaded_bytes, self.total_bytes)
        };

        match total {
            Some(t) if t > 0 => (downloaded as f64 / t as f64).clamp(0.0, 1.0) as f32,
            _ => 0.0,
        }
    }
}

// ============================================================================
// LOCK-FREE LIVE TELEMETRY
// ============================================================================

/// Lock-free atomic progress and control block shared between a download worker task and the
/// GPUI 250ms ticker (zero mutex contention, zero idle CPU when no downloads are active).
#[derive(Debug)]
pub struct DownloadLiveMetrics {
    pub downloaded_bytes: AtomicU64,
    pub total_bytes: AtomicU64,
    pub speed_bps: AtomicU64,
    pub eta_secs: AtomicU64,
    pub sub_ai_pct: AtomicU8,
    pub attempt_idx: AtomicU8,
    pub peers: AtomicU32,
    pub pause_requested: AtomicBool,
    pub cancel_requested: AtomicBool,
}

impl Default for DownloadLiveMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl DownloadLiveMetrics {
    pub fn new() -> Self {
        Self {
            downloaded_bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            speed_bps: AtomicU64::new(0),
            eta_secs: AtomicU64::new(u64::MAX),
            sub_ai_pct: AtomicU8::new(0),
            attempt_idx: AtomicU8::new(0),
            peers: AtomicU32::new(0),
            pause_requested: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
        }
    }

    pub fn with_initial(downloaded: u64, total: Option<u64>) -> Self {
        let m = Self::new();
        m.set_downloaded_bytes(downloaded);
        m.set_total_bytes(total);
        m
    }

    pub fn request_pause(&self) {
        self.pause_requested.store(true, Ordering::Release);
    }

    pub fn clear_pause(&self) {
        self.pause_requested.store(false, Ordering::Release);
    }

    pub fn request_cancel(&self) {
        self.cancel_requested.store(true, Ordering::Release);
    }

    pub fn is_paused(&self) -> bool {
        self.pause_requested.load(Ordering::Acquire)
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_requested.load(Ordering::Acquire)
    }

    pub fn downloaded_bytes(&self) -> u64 {
        self.downloaded_bytes.load(Ordering::Relaxed)
    }

    pub fn total_bytes(&self) -> Option<u64> {
        let raw = self.total_bytes.load(Ordering::Relaxed);
        (raw > 0).then_some(raw)
    }

    pub fn speed_bps(&self) -> u64 {
        self.speed_bps.load(Ordering::Relaxed)
    }

    pub fn eta_secs(&self) -> Option<u64> {
        let raw = self.eta_secs.load(Ordering::Relaxed);
        (raw != u64::MAX).then_some(raw)
    }

    pub fn sub_ai_pct(&self) -> u8 {
        self.sub_ai_pct.load(Ordering::Relaxed)
    }

    pub fn attempt_idx(&self) -> u8 {
        self.attempt_idx.load(Ordering::Relaxed)
    }

    pub fn peers(&self) -> u32 {
        self.peers.load(Ordering::Relaxed)
    }

    pub fn set_downloaded_bytes(&self, bytes: u64) {
        self.downloaded_bytes.store(bytes, Ordering::Relaxed);
    }

    pub fn set_total_bytes(&self, total: Option<u64>) {
        self.total_bytes
            .store(total.unwrap_or(0), Ordering::Relaxed);
    }

    pub fn set_speed_bps(&self, bps: u64) {
        self.speed_bps.store(bps, Ordering::Relaxed);
    }

    pub fn set_eta_secs(&self, secs: Option<u64>) {
        self.eta_secs
            .store(secs.unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    pub fn set_sub_ai_pct(&self, pct: u8) {
        self.sub_ai_pct.store(pct.min(100), Ordering::Relaxed);
    }

    pub fn set_attempt_idx(&self, idx: u8) {
        self.attempt_idx.store(idx, Ordering::Relaxed);
    }

    pub fn set_peers(&self, peers: u32) {
        self.peers.store(peers, Ordering::Relaxed);
    }
}

// ============================================================================
// ATOMIC PERSISTENT DOWNLOAD STORE & RESTART RECONCILIATION
// ============================================================================

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadStore {
    pub items: Vec<DownloadItem>,
}

fn backup_path_for(manifest_path: &Path) -> PathBuf {
    manifest_path.with_file_name("downloads.bak.json")
}

fn reconcile_item_sidecars(item: &mut DownloadItem) {
    let default_tr = format!("{}.tr.vtt", item.id);
    let default_en = format!("{}.en.vtt", item.id);
    let default_poster = format!("{}.jpg", item.id);

    let tr_name = item.sub_tr_filename.clone().unwrap_or(default_tr);
    let tr_exists = item.storage_dir.join(&tr_name).is_file();
    if tr_exists {
        item.sub_tr_filename = Some(tr_name);
    } else {
        item.sub_tr_filename = None;
    }

    let en_name = item.sub_en_filename.clone().unwrap_or(default_en);
    let en_exists = item.storage_dir.join(&en_name).is_file();
    if en_exists {
        item.sub_en_filename = Some(en_name);
    } else {
        item.sub_en_filename = None;
    }

    let poster_name = item.poster_filename.clone().unwrap_or(default_poster);
    if item.storage_dir.join(&poster_name).is_file() {
        item.poster_filename = Some(poster_name);
    } else {
        item.poster_filename = None;
    }

    if tr_exists {
        if !item.subtitle_status.has_turkish() {
            item.subtitle_status = DownloadSubtitleStatus::ReadyTr {
                source: "Yerel VTT".to_string(),
            };
        }
    } else if en_exists {
        item.subtitle_status = DownloadSubtitleStatus::ReadyEnOnly;
    } else if !matches!(item.subtitle_status, DownloadSubtitleStatus::Pending) {
        item.subtitle_status = DownloadSubtitleStatus::Missing;
    }
}

fn reconcile_item_with_disk(item: &mut DownloadItem, min_valid_video_bytes: u64) -> bool {
    let mut changed = false;

    if matches!(
        item.status,
        DownloadStatus::Downloading
            | DownloadStatus::Resolving
            | DownloadStatus::SubtitlePreparing
    ) {
        let video_path = item.video_path();
        if let Ok(meta) = fs::metadata(&video_path) {
            if meta.is_file() && meta.len() >= min_valid_video_bytes {
                item.status = DownloadStatus::Completed;
                item.downloaded_bytes = meta.len();
                item.total_bytes = Some(meta.len());
                if item.completed_at.is_none() {
                    item.completed_at = Some(Utc::now());
                }
                reconcile_item_sidecars(item);
                return true;
            }
        }

        let part_path = item.part_path();
        let part_len = fs::metadata(&part_path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .unwrap_or(0);
        item.status = DownloadStatus::Paused;
        item.downloaded_bytes = part_len;
        changed = true;
    } else if matches!(item.status, DownloadStatus::Paused) {
        let part_path = item.part_path();
        if let Ok(meta) = fs::metadata(&part_path) {
            if meta.is_file() && item.downloaded_bytes != meta.len() {
                item.downloaded_bytes = meta.len();
                changed = true;
            }
        }
    }

    changed
}

impl DownloadStore {
    pub fn file_path() -> PathBuf {
        downloads_manifest_path()
    }

    pub fn backup_path() -> PathBuf {
        downloads_backup_path()
    }

    /// Loads `%APPDATA%\aether-gpui\downloads\downloads.json` (falling back to
    /// `downloads.bak.json` if missing or corrupt) and reconciles interrupted items against disk.
    pub fn load_and_reconcile() -> Self {
        let path = Self::file_path();
        let store = Self::load_and_reconcile_from(&path);
        store
    }

    /// Loads and reconciles a `DownloadStore` from an explicit manifest path (ideal for tests).
    pub fn load_and_reconcile_from(manifest_path: &Path) -> Self {
        Self::load_and_reconcile_from_with_min(manifest_path, MIN_VALID_VIDEO_BYTES)
    }

    fn load_and_reconcile_from_with_min(
        manifest_path: &Path,
        min_valid_video_bytes: u64,
    ) -> Self {
        let try_parse = |p: &Path| -> Option<Self> {
            let raw = fs::read_to_string(p).ok()?;
            if raw.trim().is_empty() {
                return None;
            }
            serde_json::from_str::<Self>(&raw).ok()
        };

        let mut store = try_parse(manifest_path)
            .or_else(|| try_parse(&backup_path_for(manifest_path)))
            .unwrap_or_default();

        let mut any_changed = false;
        for item in &mut store.items {
            if reconcile_item_with_disk(item, min_valid_video_bytes) {
                any_changed = true;
            }
        }
        if any_changed && manifest_path.parent().is_some_and(|p| p.exists()) {
            let _ = store.save_to(manifest_path);
        }
        store
    }

    /// Atomically persists the download manifest to `%APPDATA%\aether-gpui\downloads\downloads.json`
    /// with `.bak.json` backup rotation.
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::file_path())
    }

    /// Atomically persists the download manifest to an explicit path with sibling
    /// `downloads.bak.json` rotation via `write_file_atomic_win32` (temp + `sync_all()` + `MoveFileExW`).
    pub fn save_to(&self, manifest_path: &Path) -> Result<()> {
        if let Some(parent) = manifest_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("İndirme dizini oluşturulamadı: {}", parent.display())
                })?;
            }
        }

        if manifest_path.is_file() {
            if let Ok(existing) = fs::read(manifest_path) {
                if !existing.is_empty()
                    && serde_json::from_slice::<Self>(&existing).is_ok()
                {
                    let bak_path = backup_path_for(manifest_path);
                    let _ = write_file_atomic_win32(&bak_path, &existing);
                }
            }
        }

        let json = serde_json::to_vec_pretty(self)
            .context("İndirme listesi JSON olarak serileştirilemedi.")?;
        write_file_atomic_win32(manifest_path, &json)
    }

    pub fn get(&self, id: &str) -> Option<&DownloadItem> {
        self.items.iter().find(|item| item.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut DownloadItem> {
        self.items.iter_mut().find(|item| item.id == id)
    }

    pub fn upsert(&mut self, item: DownloadItem) {
        if let Some(existing) = self.items.iter_mut().find(|i| i.id == item.id) {
            *existing = item;
        } else {
            self.items.insert(0, item);
        }
    }

    /// Looks up any download entry (queued, active, paused, completed, or failed) by canonical media key.
    pub fn find_by_media(
        &self,
        imdb_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Option<&DownloadItem> {
        let key = DownloadItem::canonical_id(imdb_id, season, episode);
        self.get(&key)
    }

    /// Looks up a `Completed` offline download for `(imdb_id, season, episode)`.
    pub fn find_completed(
        &self,
        imdb_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Option<&DownloadItem> {
        let key = DownloadItem::canonical_id(imdb_id, season, episode);
        self.items
            .iter()
            .find(|item| item.id == key && item.status == DownloadStatus::Completed)
    }

    /// Removes the download item from the store and deletes its video, `.part`, `.tr.vtt`,
    /// `.en.vtt`, and `.jpg` files on disk, returning the removed item so callers can also
    /// call `StreamingBridge::remove_torrent_async` if `active_info_hash` is set.
    pub fn delete_item_and_files(&mut self, id: &str) -> Option<DownloadItem> {
        let idx = self.items.iter().position(|item| item.id == id)?;
        let removed = self.items.remove(idx);
        cleanup_item_files(&removed);
        Some(removed)
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|i| i.status.is_active()).count()
    }

    pub fn completed_count(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status.is_completed())
            .count()
    }

    pub fn paused_count(&self) -> usize {
        self.items.iter().filter(|i| i.status.is_paused()).count()
    }

    /// Total bytes used by all tracked downloads (measuring on-disk video, `.part`, subtitle,
    /// and poster files when present, or falling back to persisted `downloaded_bytes`).
    pub fn total_used_bytes(&self) -> u64 {
        self.items.iter().map(Self::item_used_bytes).sum()
    }

    fn item_used_bytes(item: &DownloadItem) -> u64 {
        let mut disk_sum = 0u64;
        let mut saw_any_file = false;

        let mut add_if_file = |p: PathBuf| {
            if let Ok(meta) = fs::metadata(&p) {
                if meta.is_file() {
                    saw_any_file = true;
                    disk_sum = disk_sum.saturating_add(meta.len());
                }
            }
        };

        if !item.video_filename.trim().is_empty() {
            add_if_file(item.video_path());
            add_if_file(item.part_path());
        }
        if let Some(p) = item.sub_tr_path() {
            add_if_file(p);
        }
        if let Some(p) = item.sub_en_path() {
            add_if_file(p);
        }
        if let Some(p) = item.poster_path() {
            add_if_file(p);
        }

        if saw_any_file {
            disk_sum
        } else {
            item.downloaded_bytes
        }
    }

    pub fn format_bytes_human(bytes: u64) -> String {
        format_bytes_human(bytes)
    }

    pub fn format_eta_tr(secs: u64) -> String {
        format_eta_tr(secs)
    }
}

fn cleanup_item_files(item: &DownloadItem) {
    if !item.video_filename.trim().is_empty() {
        let _ = fs::remove_file(item.video_path());
        let _ = fs::remove_file(item.part_path());
    }
    if let Some(p) = item.sub_tr_path() {
        let _ = fs::remove_file(p);
    }
    if let Some(p) = item.sub_en_path() {
        let _ = fs::remove_file(p);
    }
    if let Some(p) = item.poster_path() {
        let _ = fs::remove_file(p);
    }
    // Also clean canonical sidecar filenames in case metadata was not yet updated.
    if !item.id.trim().is_empty() {
        let _ = fs::remove_file(item.storage_dir.join(format!("{}.tr.vtt", item.id)));
        let _ = fs::remove_file(item.storage_dir.join(format!("{}.en.vtt", item.id)));
        let _ = fs::remove_file(item.storage_dir.join(format!("{}.jpg", item.id)));
    }
}

// ============================================================================
// RESUMABLE HTTP/P2P DOWNLOAD WORKER WITH 3-CANDIDATE FAILOVER
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadVideoOutcome {
    Completed {
        video_filename: String,
        final_bytes: u64,
        active_candidate_idx: usize,
        active_candidate_key: Option<String>,
        active_info_hash: Option<String>,
    },
    Paused {
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        active_candidate_idx: usize,
        active_candidate_key: Option<String>,
        active_info_hash: Option<String>,
    },
    Cancelled,
    Failed {
        message: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
        active_candidate_idx: usize,
        active_candidate_key: Option<String>,
    },
}

#[derive(Debug, Clone, Copy)]
struct DownloadWorkerTuning {
    min_valid_video_bytes: u64,
    header_timeout: Duration,
    p2p_first_byte_timeout: Duration,
    http_first_byte_timeout: Duration,
    mid_stream_stall_timeout: Duration,
    poll_slice: Duration,
}

impl DownloadWorkerTuning {
    fn production() -> Self {
        Self {
            min_valid_video_bytes: MIN_VALID_VIDEO_BYTES,
            header_timeout: HEADER_WAIT_TIMEOUT,
            p2p_first_byte_timeout: P2P_FIRST_BYTE_TIMEOUT,
            http_first_byte_timeout: HTTP_FIRST_BYTE_TIMEOUT,
            mid_stream_stall_timeout: MID_STREAM_STALL_TIMEOUT,
            poll_slice: RESPONSIVE_POLL_SLICE,
        }
    }
}

fn download_streaming_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            // Intentionally NO total request timeout so large 4K downloads stream cleanly.
            .tcp_nodelay(true)
            .no_gzip()
            .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn download_localhost_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .tcp_nodelay(true)
            .no_gzip()
            .no_proxy()
            .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Parses an HTTP `Content-Range` header (`bytes start-end/total`, `bytes */total`, `bytes start-end/*`)
/// into `(start, end, total)`.
pub(crate) fn parse_content_range_header(raw: &str) -> Option<(Option<u64>, Option<u64>, Option<u64>)> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("bytes ")
        .or_else(|| trimmed.strip_prefix("BYTES "))
        .or_else(|| {
            trimmed
                .get(..6)
                .filter(|p| p.eq_ignore_ascii_case("bytes "))
                .map(|_| &trimmed[6..])
        })?
        .trim();

    let (range_part, total_part) = rest.split_once('/')?;
    let total = match total_part.trim() {
        "*" => None,
        t => Some(t.parse::<u64>().ok()?),
    };

    let range_trim = range_part.trim();
    if range_trim == "*" {
        return Some((None, None, total));
    }

    let (start_s, end_s) = range_trim.split_once('-')?;
    let start = start_s.trim().parse::<u64>().ok()?;
    let end = end_s.trim().parse::<u64>().ok()?;
    if end < start {
        return None;
    }
    Some((Some(start), Some(end), total))
}

fn is_html_content_type(ct: Option<&str>) -> bool {
    ct.map(|s| s.trim().to_ascii_lowercase())
        .is_some_and(|low| low.starts_with("text/html") || low.starts_with("application/xhtml"))
}

enum ResponsiveSend {
    Response(reqwest::Response),
    Error(String),
    Paused,
    Cancelled,
    TimedOut,
}

async fn send_request_responsive(
    req: reqwest::RequestBuilder,
    timeout: Duration,
    poll_slice: Duration,
    metrics: &DownloadLiveMetrics,
) -> ResponsiveSend {
    let deadline = Instant::now() + timeout;
    let mut fut = std::pin::pin!(req.send());
    loop {
        if metrics.is_cancelled() {
            return ResponsiveSend::Cancelled;
        }
        if metrics.is_paused() {
            return ResponsiveSend::Paused;
        }
        let now = Instant::now();
        if now >= deadline {
            return ResponsiveSend::TimedOut;
        }
        let slice = (deadline - now).min(poll_slice);
        tokio::select! {
            biased;
            res = &mut fut => {
                return match res {
                    Ok(resp) => ResponsiveSend::Response(resp),
                    Err(err) => ResponsiveSend::Error(err.to_string()),
                };
            }
            _ = tokio::time::sleep(slice) => {}
        }
    }
}

enum ChunkStep<B> {
    Data(B),
    Eof,
    Error(String),
    Paused,
    Cancelled,
    TimedOut,
}

/// Executes a resumable video download with automatic P2P/HTTP handling, Range resume (`206`/`200`/`416`),
/// disk free-space guard, 512 KiB buffered I/O, responsive Pause/Cancel, mid-stream stall auto-retry,
/// 3-candidate failover, and atomic `.part` -> final file promotion.
pub async fn execute_download_item(
    item: DownloadItem,
    bridge: StreamingBridge,
    metrics: Arc<DownloadLiveMetrics>,
    skip_free_space_guard: bool,
) -> DownloadVideoOutcome {
    execute_download_item_with_tuning(
        item,
        bridge,
        metrics,
        skip_free_space_guard,
        DownloadWorkerTuning::production(),
    )
    .await
}

async fn execute_download_item_with_tuning(
    item: DownloadItem,
    bridge: StreamingBridge,
    metrics: Arc<DownloadLiveMetrics>,
    skip_free_space_guard: bool,
    tuning: DownloadWorkerTuning,
) -> DownloadVideoOutcome {
    if metrics.is_cancelled() {
        cleanup_item_files(&item);
        return DownloadVideoOutcome::Cancelled;
    }
    if metrics.is_paused() {
        return DownloadVideoOutcome::Paused {
            downloaded_bytes: item.downloaded_bytes,
            total_bytes: item.total_bytes,
            active_candidate_idx: item.active_candidate_idx,
            active_candidate_key: item.active_candidate_key.clone(),
            active_info_hash: item.active_info_hash.clone(),
        };
    }

    if let Err(err) = fs::create_dir_all(&item.storage_dir) {
        return DownloadVideoOutcome::Failed {
            message: format!("İndirme klasörü oluşturulamadı: {err}"),
            downloaded_bytes: item.downloaded_bytes,
            total_bytes: item.total_bytes,
            active_candidate_idx: item.active_candidate_idx,
            active_candidate_key: item.active_candidate_key.clone(),
        };
    }

    if item.candidates.is_empty() {
        return DownloadVideoOutcome::Failed {
            message: "İndirilebilir akış kaynağı bulunamadı.".to_string(),
            downloaded_bytes: item.downloaded_bytes,
            total_bytes: item.total_bytes,
            active_candidate_idx: 0,
            active_candidate_key: item.active_candidate_key.clone(),
        };
    }

    // Pre-start disk headroom check
    if !skip_free_space_guard {
        if let Some(free_bytes) = disk_free_space_bytes(&item.storage_dir) {
            let existing_part_len = fs::metadata(item.part_path())
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .unwrap_or(0);
            let est_total = item
                .total_bytes
                .or_else(|| item.candidates.get(item.active_candidate_idx).and_then(|c| c.size_bytes_hint))
                .or_else(|| item.candidates.first().and_then(|c| c.size_bytes_hint));
            let required = match est_total {
                Some(total) => total
                    .saturating_sub(existing_part_len)
                    .saturating_add(START_DISK_HEADROOM_BYTES),
                None => UNKNOWN_SIZE_MIN_FREE_BYTES,
            };
            if free_bytes < required {
                return DownloadVideoOutcome::Failed {
                    message: format!(
                        "Yetersiz disk alanı (gerekli: {}, kullanılabilir: {}).",
                        format_bytes_human(required),
                        format_bytes_human(free_bytes)
                    ),
                    downloaded_bytes: existing_part_len,
                    total_bytes: est_total,
                    active_candidate_idx: item.active_candidate_idx,
                    active_candidate_key: item.active_candidate_key.clone(),
                };
            }
        }
    }

    let max_idx = item.candidates.len().min(MAX_DOWNLOAD_CANDIDATES);
    let start_idx = item.active_candidate_idx.min(max_idx.saturating_sub(1));

    let mut video_filename = if item.video_filename.trim().is_empty() {
        format!("{}.mkv", item.id)
    } else {
        item.video_filename.clone()
    };
    let mut active_candidate_key = item.active_candidate_key.clone();
    let mut active_info_hash = item.active_info_hash.clone();
    let mut last_error = "Tüm kaynaklar başarısız oldu.".to_string();
    let mut last_downloaded = item.downloaded_bytes;
    let mut last_total = item.total_bytes;

    for cand_idx in start_idx..max_idx {
        if metrics.is_cancelled() {
            cleanup_part_file(&item.storage_dir, &video_filename);
            if let Some(ref hash) = active_info_hash {
                bridge.remove_torrent_async(hash).await;
            }
            return DownloadVideoOutcome::Cancelled;
        }
        if metrics.is_paused() {
            return DownloadVideoOutcome::Paused {
                downloaded_bytes: last_downloaded,
                total_bytes: last_total,
                active_candidate_idx: cand_idx,
                active_candidate_key,
                active_info_hash,
            };
        }

        metrics.set_attempt_idx(cand_idx as u8);
        let cand = &item.candidates[cand_idx];

        let resolved = match bridge.resolve_addon_stream(&cand.stream) {
            Ok(r) if r.kind == StreamKind::DirectHttp || r.kind == StreamKind::TorrentServer => r,
            Ok(_) => {
                last_error = "Desteklenmeyen akış türü atlandı.".to_string();
                continue;
            }
            Err(err) => {
                last_error = format!("Kaynak çözümlenemedi: {err}");
                continue;
            }
        };

        let cand_info_hash = resolved.info_hash.clone();
        if resolved.requires_server {
            if let Err(err) = bridge.ensure_server_running_async().await {
                last_error = format!("Akış sunucusu başlatılamadı: {err}");
                continue;
            }
            if let Some(ref hash) = cand_info_hash {
                let _ = bridge
                    .warm_register_torrent_async(hash, &cand.stream.sources)
                    .await;
            }
        }

        // Preserve `.part` resume offset ONLY when the candidate key matches; truncate on failover!
        let same_candidate = active_candidate_key
            .as_deref()
            .is_some_and(|prev| !prev.is_empty() && prev == cand.candidate_key);

        let mut resume_offset: u64;
        if same_candidate {
            let part_path = item.storage_dir.join(format!("{video_filename}.part"));
            resume_offset = fs::metadata(&part_path)
                .ok()
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .unwrap_or(0);
        } else {
            // Switching candidates: remove old `.part` so incompatible release bytes never mix.
            cleanup_part_file(&item.storage_dir, &video_filename);
            if let Some(prev_hash) = active_info_hash.as_deref() {
                if cand_info_hash.as_deref() != Some(prev_hash) {
                    bridge.remove_torrent_async(prev_hash).await;
                }
            }
            let ext = DownloadItem::infer_video_extension(
                resolved
                    .filename
                    .as_deref()
                    .or(cand.stream.filename.as_deref()),
                None,
            );
            video_filename = format!("{}.{ext}", item.id);
            cleanup_part_file(&item.storage_dir, &video_filename);
            active_candidate_key = Some(cand.candidate_key.clone());
            resume_offset = 0;
        }

        active_info_hash = cand_info_hash.clone();
        let has_explicit_ext = resolved
            .filename
            .as_deref()
            .or(cand.stream.filename.as_deref())
            .and_then(|f| Path::new(f.trim()).extension())
            .is_some();

        metrics.set_downloaded_bytes(resume_offset);
        metrics.set_total_bytes(cand.size_bytes_hint.or(last_total));
        metrics.set_speed_bps(0);
        metrics.set_eta_secs(None);

        let client = if is_localhost_url(&resolved.url) {
            download_localhost_client()
        } else {
            download_streaming_client()
        };

        let mut stall_retries: u8 = 0;
        let mut retried_416 = false;
        let mut total_bytes: Option<u64> = cand.size_bytes_hint.or(last_total);
        let mut made_progress_on_candidate = false;

        'attempt: loop {
            if metrics.is_cancelled() {
                cleanup_part_file(&item.storage_dir, &video_filename);
                if let Some(ref hash) = cand_info_hash {
                    bridge.remove_torrent_async(hash).await;
                }
                return DownloadVideoOutcome::Cancelled;
            }
            if metrics.is_paused() {
                return DownloadVideoOutcome::Paused {
                    downloaded_bytes: resume_offset,
                    total_bytes,
                    active_candidate_idx: cand_idx,
                    active_candidate_key,
                    active_info_hash: cand_info_hash,
                };
            }

            let mut req = client.get(&resolved.url);
            for (k, v) in &resolved.headers {
                let low = k.trim().to_ascii_lowercase();
                if matches!(low.as_str(), "range" | "host" | "content-length") {
                    continue;
                }
                req = req.header(k.as_str(), v.as_str());
            }
            if resume_offset > 0 {
                req = req.header(RANGE, format!("bytes={resume_offset}-"));
            }

            let mut resp = match send_request_responsive(
                req,
                tuning.header_timeout,
                tuning.poll_slice,
                &metrics,
            )
            .await
            {
                ResponsiveSend::Response(r) => r,
                ResponsiveSend::Cancelled => {
                    cleanup_part_file(&item.storage_dir, &video_filename);
                    if let Some(ref hash) = cand_info_hash {
                        bridge.remove_torrent_async(hash).await;
                    }
                    return DownloadVideoOutcome::Cancelled;
                }
                ResponsiveSend::Paused => {
                    return DownloadVideoOutcome::Paused {
                        downloaded_bytes: resume_offset,
                        total_bytes,
                        active_candidate_idx: cand_idx,
                        active_candidate_key,
                        active_info_hash: cand_info_hash,
                    };
                }
                ResponsiveSend::TimedOut => {
                    last_error = "Sunucu yanıt vermedi (zaman aşımı).".to_string();
                    if made_progress_on_candidate && stall_retries < MAX_MID_STREAM_STALL_RETRIES {
                        stall_retries += 1;
                        continue 'attempt;
                    }
                    break 'attempt;
                }
                ResponsiveSend::Error(msg) => {
                    last_error = format!("Bağlantı hatası: {msg}");
                    if made_progress_on_candidate && stall_retries < MAX_MID_STREAM_STALL_RETRIES {
                        stall_retries += 1;
                        continue 'attempt;
                    }
                    break 'attempt;
                }
            };

            let status = resp.status();
            let content_type = resp
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let content_range_raw = resp
                .headers()
                .get(CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);

            // Handle 416 Range Not Satisfiable (critical server.js resume edge case)
            if status == StatusCode::RANGE_NOT_SATISFIABLE {
                let parsed_cr = content_range_raw
                    .as_deref()
                    .and_then(parse_content_range_header);
                if let Some((_, _, Some(total))) = parsed_cr {
                    let part_path = item.storage_dir.join(format!("{video_filename}.part"));
                    let on_disk = fs::metadata(&part_path)
                        .ok()
                        .filter(|m| m.is_file())
                        .map(|m| m.len())
                        .unwrap_or(0);
                    if total > 0
                        && resume_offset == total
                        && on_disk == total
                        && total >= tuning.min_valid_video_bytes
                    {
                        let final_path = item.storage_dir.join(&video_filename);
                        if let Err(err) = rename_file_atomic_win32(&part_path, &final_path) {
                            return DownloadVideoOutcome::Failed {
                                message: format!("Dosya tamamlanamadı: {err}"),
                                downloaded_bytes: on_disk,
                                total_bytes: Some(total),
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                        metrics.set_downloaded_bytes(total);
                        metrics.set_total_bytes(Some(total));
                        metrics.set_speed_bps(0);
                        metrics.set_eta_secs(Some(0));
                        return DownloadVideoOutcome::Completed {
                            video_filename,
                            final_bytes: total,
                            active_candidate_idx: cand_idx,
                            active_candidate_key,
                            active_info_hash: cand_info_hash,
                        };
                    }
                }
                if !retried_416 {
                    cleanup_part_file(&item.storage_dir, &video_filename);
                    resume_offset = 0;
                    metrics.set_downloaded_bytes(0);
                    retried_416 = true;
                    continue 'attempt;
                }
                last_error = "HTTP 416 Range Not Satisfiable".to_string();
                break 'attempt;
            }

            if is_html_content_type(content_type.as_deref()) {
                last_error = "Kaynak video yerine HTML hata sayfası döndürdü.".to_string();
                break 'attempt;
            }

            let file = match status {
                StatusCode::PARTIAL_CONTENT => {
                    if resume_offset == 0 {
                        // Unexpected 206 without Range — treat start offset carefully
                        let parsed = content_range_raw
                            .as_deref()
                            .and_then(parse_content_range_header);
                        if let Some((Some(start), _, cr_total)) = parsed {
                            if start != 0 {
                                last_error = "Geçersiz Content-Range başlangıcı.".to_string();
                                break 'attempt;
                            }
                            total_bytes = cr_total.or(resp.content_length());
                        } else {
                            total_bytes = resp.content_length();
                        }
                        let part_path = item.storage_dir.join(format!("{video_filename}.part"));
                        match OpenOptions::new()
                            .create(true)
                            .write(true)
                            .truncate(true)
                            .open(&part_path)
                        {
                            Ok(f) => f,
                            Err(err) => {
                                return DownloadVideoOutcome::Failed {
                                    message: format!("Geçici dosya açılamadı: {err}"),
                                    downloaded_bytes: 0,
                                    total_bytes,
                                    active_candidate_idx: cand_idx,
                                    active_candidate_key,
                                };
                            }
                        }
                    } else {
                        let parsed = content_range_raw
                            .as_deref()
                            .and_then(parse_content_range_header);
                        if let Some((Some(start), _, cr_total)) = parsed {
                            if start != resume_offset {
                                last_error = format!(
                                    "Sunucu beklenen devam konumunu ({resume_offset}) döndürmedi ({start})."
                                );
                                break 'attempt;
                            }
                            total_bytes = cr_total.or_else(|| {
                                resp.content_length()
                                    .map(|cl| resume_offset.saturating_add(cl))
                            });
                        } else {
                            total_bytes = resp
                                .content_length()
                                .map(|cl| resume_offset.saturating_add(cl));
                        }
                        let part_path = item.storage_dir.join(format!("{video_filename}.part"));
                        let mut f = match OpenOptions::new()
                            .create(true)
                            .write(true)
                            .open(&part_path)
                        {
                            Ok(f) => f,
                            Err(err) => {
                                return DownloadVideoOutcome::Failed {
                                    message: format!("Geçici dosya açılamadı: {err}"),
                                    downloaded_bytes: resume_offset,
                                    total_bytes,
                                    active_candidate_idx: cand_idx,
                                    active_candidate_key,
                                };
                            }
                        };
                        if let Err(err) = f
                            .set_len(resume_offset)
                            .and_then(|_| f.seek(SeekFrom::Start(resume_offset)))
                        {
                            return DownloadVideoOutcome::Failed {
                                message: format!("Geçici dosya konumlandırılamadı: {err}"),
                                downloaded_bytes: resume_offset,
                                total_bytes,
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                        f
                    }
                }
                StatusCode::OK => {
                    // Server ignored Range or this is a fresh download from offset 0
                    if !has_explicit_ext && resume_offset == 0 {
                        let ct_ext =
                            DownloadItem::infer_video_extension(None, content_type.as_deref());
                        let refined = format!("{}.{ct_ext}", item.id);
                        if refined != video_filename {
                            cleanup_part_file(&item.storage_dir, &video_filename);
                            video_filename = refined;
                        }
                    }
                    resume_offset = 0;
                    metrics.set_downloaded_bytes(0);
                    total_bytes = resp.content_length();
                    let part_path = item.storage_dir.join(format!("{video_filename}.part"));
                    match OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(&part_path)
                    {
                        Ok(f) => f,
                        Err(err) => {
                            return DownloadVideoOutcome::Failed {
                                message: format!("Geçici dosya oluşturulamadı: {err}"),
                                downloaded_bytes: 0,
                                total_bytes,
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                    }
                }
                other => {
                    last_error = format!("Kaynak HTTP {} hatası döndürdü.", other.as_u16());
                    break 'attempt;
                }
            };

            metrics.set_total_bytes(total_bytes);
            last_total = total_bytes;

            // Re-check disk free space with exact HTTP Content-Length
            if !skip_free_space_guard {
                if let Some(total) = total_bytes {
                    let remaining = total.saturating_sub(resume_offset);
                    let required = remaining.saturating_add(MIN_DISK_HEADROOM_BYTES);
                    if let Some(free_bytes) = disk_free_space_bytes(&item.storage_dir) {
                        if free_bytes < required {
                            drop(file);
                            return DownloadVideoOutcome::Failed {
                                message: format!(
                                    "Yetersiz disk alanı (kalan dosya + tampon için {} gerekli, {} boş).",
                                    format_bytes_human(required),
                                    format_bytes_human(free_bytes)
                                ),
                                downloaded_bytes: resume_offset,
                                total_bytes: Some(total),
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                    }
                }
            }

            let mut writer = BufWriter::with_capacity(DOWNLOAD_BUF_CAPACITY, file);
            let mut written_total = resume_offset;
            let mut bytes_this_attempt: u64 = 0;
            let mut ewma_bps: f64 = 0.0;
            let mut window_start = Instant::now();
            let mut window_bytes: u64 = 0;

            loop {
                if metrics.is_cancelled() {
                    drop(writer);
                    cleanup_part_file(&item.storage_dir, &video_filename);
                    if let Some(ref hash) = cand_info_hash {
                        bridge.remove_torrent_async(hash).await;
                    }
                    return DownloadVideoOutcome::Cancelled;
                }
                if metrics.is_paused() {
                    let _ = writer.flush();
                    if let Ok(inner) = writer.into_inner() {
                        let _ = inner.sync_data();
                    }
                    metrics.set_speed_bps(0);
                    metrics.set_eta_secs(None);
                    return DownloadVideoOutcome::Paused {
                        downloaded_bytes: written_total,
                        total_bytes,
                        active_candidate_idx: cand_idx,
                        active_candidate_key,
                        active_info_hash: cand_info_hash,
                    };
                }

                let chunk_timeout = if bytes_this_attempt == 0 {
                    if resolved.requires_server {
                        tuning.p2p_first_byte_timeout
                    } else {
                        tuning.http_first_byte_timeout
                    }
                } else {
                    tuning.mid_stream_stall_timeout
                };
                let deadline = Instant::now() + chunk_timeout;

                let step = {
                    let mut fut = std::pin::pin!(resp.chunk());
                    loop {
                        if metrics.is_cancelled() {
                            break ChunkStep::Cancelled;
                        }
                        if metrics.is_paused() {
                            break ChunkStep::Paused;
                        }
                        let now = Instant::now();
                        if now >= deadline {
                            break ChunkStep::TimedOut;
                        }
                        let slice = (deadline - now).min(tuning.poll_slice);
                        tokio::select! {
                            biased;
                            res = &mut fut => {
                                break match res {
                                    Ok(Some(data)) => ChunkStep::Data(data),
                                    Ok(None) => ChunkStep::Eof,
                                    Err(err) => ChunkStep::Error(err.to_string()),
                                };
                            }
                            _ = tokio::time::sleep(slice) => {}
                        }
                    }
                };

                match step {
                    ChunkStep::Data(chunk) => {
                        let data: &[u8] = &chunk;
                        if data.is_empty() {
                            continue;
                        }
                        if let Err(err) = writer.write_all(data) {
                            drop(writer);
                            return DownloadVideoOutcome::Failed {
                                message: format!("Diske yazma hatası: {err}"),
                                downloaded_bytes: written_total,
                                total_bytes,
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                        let len = data.len() as u64;
                        bytes_this_attempt = bytes_this_attempt.saturating_add(len);
                        written_total = written_total.saturating_add(len);
                        last_downloaded = written_total;
                        made_progress_on_candidate = true;
                        window_bytes = window_bytes.saturating_add(len);
                        metrics.set_downloaded_bytes(written_total);

                        let elapsed = window_start.elapsed();
                        if elapsed >= Duration::from_millis(350) {
                            let inst_bps = window_bytes as f64 / elapsed.as_secs_f64();
                            ewma_bps = if ewma_bps <= 0.0 {
                                inst_bps
                            } else {
                                0.35 * inst_bps + 0.65 * ewma_bps
                            };
                            let speed_u64 = ewma_bps.round() as u64;
                            metrics.set_speed_bps(speed_u64);
                            if let Some(total) = total_bytes {
                                if speed_u64 > 0 && total > written_total {
                                    let eta = (total - written_total) / speed_u64;
                                    metrics.set_eta_secs(Some(eta));
                                } else if total <= written_total {
                                    metrics.set_eta_secs(Some(0));
                                }
                            }
                            window_start = Instant::now();
                            window_bytes = 0;
                        }
                    }
                    ChunkStep::Eof => {
                        if let Err(err) = writer.flush() {
                            return DownloadVideoOutcome::Failed {
                                message: format!("Diske aktarım hatası: {err}"),
                                downloaded_bytes: written_total,
                                total_bytes,
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                        let inner_file = match writer.into_inner() {
                            Ok(f) => f,
                            Err(err) => {
                                return DownloadVideoOutcome::Failed {
                                    message: format!("Diske yazma tamponu boşaltılamadı: {err}"),
                                    downloaded_bytes: written_total,
                                    total_bytes,
                                    active_candidate_idx: cand_idx,
                                    active_candidate_key,
                                };
                            }
                        };
                        if let Err(err) = inner_file.sync_all() {
                            return DownloadVideoOutcome::Failed {
                                message: format!("Dosya diske senkronize edilemedi: {err}"),
                                downloaded_bytes: written_total,
                                total_bytes,
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                        drop(inner_file);

                        let expected_met = total_bytes.map_or(true, |t| written_total >= t);
                        if !expected_met
                            && bytes_this_attempt > 0
                            && stall_retries < MAX_MID_STREAM_STALL_RETRIES
                        {
                            resume_offset = written_total;
                            stall_retries += 1;
                            continue 'attempt;
                        }

                        if written_total < tuning.min_valid_video_bytes || !expected_met {
                            last_error = if !expected_met {
                                format!(
                                    "İndirme eksik sonlandı ({} / {}).",
                                    format_bytes_human(written_total),
                                    format_bytes_human(total_bytes.unwrap_or(0))
                                )
                            } else {
                                format!(
                                    "İndirilen video dosyası beklenenden küçük ({}).",
                                    format_bytes_human(written_total)
                                )
                            };
                            if made_progress_on_candidate && !expected_met {
                                return DownloadVideoOutcome::Failed {
                                    message:
                                        "Bağlantı koptu — Devam Et ile sürdürebilirsiniz."
                                            .to_string(),
                                    downloaded_bytes: written_total,
                                    total_bytes,
                                    active_candidate_idx: cand_idx,
                                    active_candidate_key,
                                };
                            }
                            break 'attempt;
                        }

                        let part_path = item.storage_dir.join(format!("{video_filename}.part"));
                        let final_path = item.storage_dir.join(&video_filename);
                        if let Err(err) = rename_file_atomic_win32(&part_path, &final_path) {
                            return DownloadVideoOutcome::Failed {
                                message: format!("Video dosyası kaydedilemedi: {err}"),
                                downloaded_bytes: written_total,
                                total_bytes: Some(written_total),
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }

                        metrics.set_downloaded_bytes(written_total);
                        metrics.set_total_bytes(Some(written_total));
                        metrics.set_speed_bps(0);
                        metrics.set_eta_secs(Some(0));

                        return DownloadVideoOutcome::Completed {
                            video_filename,
                            final_bytes: written_total,
                            active_candidate_idx: cand_idx,
                            active_candidate_key,
                            active_info_hash: cand_info_hash,
                        };
                    }
                    ChunkStep::Paused => {
                        let _ = writer.flush();
                        if let Ok(inner) = writer.into_inner() {
                            let _ = inner.sync_data();
                        }
                        metrics.set_speed_bps(0);
                        metrics.set_eta_secs(None);
                        return DownloadVideoOutcome::Paused {
                            downloaded_bytes: written_total,
                            total_bytes,
                            active_candidate_idx: cand_idx,
                            active_candidate_key,
                            active_info_hash: cand_info_hash,
                        };
                    }
                    ChunkStep::Cancelled => {
                        drop(writer);
                        cleanup_part_file(&item.storage_dir, &video_filename);
                        if let Some(ref hash) = cand_info_hash {
                            bridge.remove_torrent_async(hash).await;
                        }
                        return DownloadVideoOutcome::Cancelled;
                    }
                    ChunkStep::TimedOut | ChunkStep::Error(_) => {
                        let _ = writer.flush();
                        if let Ok(inner) = writer.into_inner() {
                            let _ = inner.sync_data();
                        }
                        if bytes_this_attempt == 0 {
                            // First-byte timeout or immediate stream failure -> failover to next candidate
                            last_error = match step {
                                ChunkStep::TimedOut => {
                                    "İlk veri paketi zaman aşımına uğradı.".to_string()
                                }
                                ChunkStep::Error(e) => format!("Akış okuma hatası: {e}"),
                                _ => "Akış başarısız oldu.".to_string(),
                            };
                            if let Some(ref hash) = cand_info_hash {
                                bridge.remove_torrent_async(hash).await;
                            }
                            break 'attempt;
                        } else if stall_retries < MAX_MID_STREAM_STALL_RETRIES {
                            // Mid-stream stall -> preserve `.part` and auto-retry with Range
                            resume_offset = written_total;
                            stall_retries += 1;
                            continue 'attempt;
                        } else {
                            // Preserve `.part` so the user can resume without losing progress
                            metrics.set_speed_bps(0);
                            metrics.set_eta_secs(None);
                            return DownloadVideoOutcome::Failed {
                                message: "Bağlantı koptu — Devam Et ile sürdürebilirsiniz."
                                    .to_string(),
                                downloaded_bytes: written_total,
                                total_bytes,
                                active_candidate_idx: cand_idx,
                                active_candidate_key,
                            };
                        }
                    }
                }
            }
        }
    }

    metrics.set_speed_bps(0);
    metrics.set_eta_secs(None);
    DownloadVideoOutcome::Failed {
        message: last_error,
        downloaded_bytes: last_downloaded,
        total_bytes: last_total,
        active_candidate_idx: max_idx.saturating_sub(1),
        active_candidate_key,
    }
}

fn cleanup_part_file(storage_dir: &Path, video_filename: &str) {
    if !video_filename.trim().is_empty() {
        let _ = fs::remove_file(storage_dir.join(format!("{video_filename}.part")));
    }
}

// ============================================================================
// GUARANTEED OFFLINE SUBTITLES & POSTER PIPELINE (STAGE 1 + STAGE 2)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfflineSubBundleOutcome {
    pub subtitle_status: DownloadSubtitleStatus,
    pub sub_tr_filename: Option<String>,
    pub sub_en_filename: Option<String>,
    pub poster_filename: Option<String>,
}

/// Validates JPEG / PNG / WebP / GIF magic headers before saving offline artwork.
pub(crate) fn is_valid_image_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return true;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1A\n") {
        return true;
    }
    if &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return true;
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return true;
    }
    false
}

async fn download_offline_poster(
    http: &reqwest::Client,
    item: &DownloadItem,
    bypass_cache: bool,
) -> Option<String> {
    let poster_filename = format!("{}.jpg", item.id);
    let dest = item.storage_dir.join(&poster_filename);
    if !bypass_cache && dest.is_file() {
        return Some(poster_filename);
    }
    let url = item
        .remote_poster_url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with("http://") || u.starts_with("https://"))?;

    let resp = http
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_POSTER_BYTES as u64 {
            return None;
        }
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() > MAX_POSTER_BYTES || !is_valid_image_magic(&bytes) {
        return None;
    }
    write_file_atomic_win32(&dest, &bytes).ok()?;
    Some(poster_filename)
}

async fn bundle_offline_subtitles_from_candidates(
    item: &DownloadItem,
    candidates: &[SubtitleCandidate],
    http: &reqwest::Client,
    ai_cfg: &AiSubtitleConfig,
    local_preset: LocalAiModelPreset,
    auto_translate_sub: bool,
    bypass_cache: bool,
    metrics: &Arc<DownloadLiveMetrics>,
) -> (DownloadSubtitleStatus, Option<String>, Option<String>) {
    let tr_filename = format!("{}.tr.vtt", item.id);
    let en_filename = format!("{}.en.vtt", item.id);
    let tr_dest = item.storage_dir.join(&tr_filename);
    let en_dest = item.storage_dir.join(&en_filename);

    let mut sub_tr_out: Option<String> = None;
    let mut sub_en_out: Option<String> = None;
    let mut sub_status = DownloadSubtitleStatus::Missing;

    // 1. Try top 6 non-forced Turkish candidates (match_score >= 25)
    let mut forced_tr_backup: Option<(PathBuf, String)> = None;
    let tr_cands: Vec<&SubtitleCandidate> = candidates
        .iter()
        .filter(|c| c.lang_code == "tr" && !c.is_forced && c.match_score >= 25)
        .take(6)
        .collect();

    for cand in tr_cands {
        if metrics.is_cancelled() {
            break;
        }
        if let Ok(validated) = download_and_validate_subtitle_to_vtt(
            http,
            &cand.url,
            cand.referer().as_deref(),
            bypass_cache,
        )
        .await
        {
            if validated.looks_forced {
                if forced_tr_backup.is_none() {
                    forced_tr_backup = Some((validated.vtt_path, cand.source.clone()));
                }
                continue;
            }
            if let Ok(bytes) = fs::read(&validated.vtt_path) {
                if write_file_atomic_win32(&tr_dest, &bytes).is_ok() {
                    sub_tr_out = Some(tr_filename.clone());
                    sub_status = DownloadSubtitleStatus::ReadyTr {
                        source: cand.source.clone(),
                    };
                    break;
                }
            }
        }
    }

    if sub_tr_out.is_none() {
        if let Some((backup_path, source)) = forced_tr_backup {
            if let Ok(bytes) = fs::read(&backup_path) {
                if write_file_atomic_win32(&tr_dest, &bytes).is_ok() {
                    sub_tr_out = Some(tr_filename.clone());
                    sub_status = DownloadSubtitleStatus::ReadyTr { source };
                }
            }
        }
    }

    // 2. Always fetch top 4 non-forced English candidates (powers offline Dual Subs + AI fallback)
    let en_cands: Vec<&SubtitleCandidate> = candidates
        .iter()
        .filter(|c| c.lang_code == "en" && !c.is_forced)
        .take(4)
        .collect();

    for cand in en_cands {
        if metrics.is_cancelled() {
            break;
        }
        if let Ok(validated) = download_and_validate_subtitle_to_vtt(
            http,
            &cand.url,
            cand.referer().as_deref(),
            bypass_cache,
        )
        .await
        {
            if validated.looks_forced {
                continue;
            }
            if let Ok(bytes) = fs::read(&validated.vtt_path) {
                if write_file_atomic_win32(&en_dest, &bytes).is_ok() {
                    sub_en_out = Some(en_filename.clone());
                    break;
                }
            }
        }
    }

    // 3. Auto-AI EN -> TR fallback when Turkish was not found online
    if sub_tr_out.is_none() && sub_en_out.is_some() && auto_translate_sub && !metrics.is_cancelled()
    {
        if let Ok(en_raw) = fs::read_to_string(&en_dest) {
            let cues_en = parse_subtitle_cues(&en_raw);
            if !cues_en.is_empty() {
                if let Some((engine, tr_bytes)) = translate_offline_en_cues_to_tr(
                    http,
                    item,
                    &cues_en,
                    ai_cfg,
                    local_preset,
                    metrics,
                )
                .await
                {
                    if write_file_atomic_win32(&tr_dest, &tr_bytes).is_ok() {
                        sub_tr_out = Some(tr_filename);
                        sub_status = DownloadSubtitleStatus::ReadyAiTr { engine };
                    }
                }
            }
        }
    }

    if sub_tr_out.is_none() {
        sub_status = if sub_en_out.is_some() {
            DownloadSubtitleStatus::ReadyEnOnly
        } else {
            DownloadSubtitleStatus::Missing
        };
    }

    (sub_status, sub_tr_out, sub_en_out)
}

async fn translate_offline_en_cues_to_tr(
    http: &reqwest::Client,
    item: &DownloadItem,
    cues_en: &[crate::core::subtitles::SubtitleCue],
    ai_cfg: &AiSubtitleConfig,
    local_preset: LocalAiModelPreset,
    metrics: &Arc<DownloadLiveMetrics>,
) -> Option<(String, Vec<u8>)> {
    let backend = resolve_active_backend_with_preset(ai_cfg, local_preset, http)
        .await
        .ok()?;
    let media_ctx = MediaSubtitleContext {
        title: item.title.clone(),
        media_type: item.media_type.clone(),
        season: item.season,
        episode: item.episode,
        extra_note: item.episode_title.clone(),
    };
    let hints = AiTranslateHints {
        title: Some(item.title.clone()),
        cast_names: Vec::new(),
        strip_sdh: ai_cfg.strip_sdh,
    };

    let cancel_flag = Arc::new(AtomicBool::new(metrics.is_cancelled()));
    let cancel_cb = Arc::clone(&cancel_flag);
    let metrics_cb = Arc::clone(metrics);

    let progress = translate_cues_with_resolved_backend(
        http,
        backend.clone(),
        ai_cfg,
        0,
        cues_en,
        &media_ctx,
        &hints,
        &item.id,
        false,
        None,
        cancel_flag,
        move |prog| {
            metrics_cb.set_sub_ai_pct(prog.percent);
            if metrics_cb.is_cancelled() {
                cancel_cb.store(true, Ordering::Relaxed);
            }
        },
    )
    .await
    .ok()?;

    let bytes = fs::read(&progress.vtt_path).ok()?;
    if bytes.is_empty() {
        return None;
    }
    metrics.set_sub_ai_pct(100);
    let engine = if progress.model.trim().is_empty() {
        progress.provider_label
    } else {
        format!("{} · {}", progress.provider_label, progress.model)
    };
    Some((engine, bytes))
}

/// Stage 1 offline bundler (runs in parallel with the video download):
/// 1. Downloads & magic-byte validates poster/still (`<= 4 MiB`) -> `<id>.jpg`
/// 2. Searches 4+ free subtitle sources + user addons -> validates top 6 TR (`<id>.tr.vtt`) + top 4 EN (`<id>.en.vtt`)
/// 3. Automatically runs AI EN -> TR translation updating `metrics.sub_ai_pct` when no online TR exists
pub async fn prepare_offline_poster_and_subtitles(
    item: &DownloadItem,
    user_addons: &[InstalledAddon],
    ai_cfg: &AiSubtitleConfig,
    local_preset: LocalAiModelPreset,
    auto_translate_sub: bool,
    bypass_cache: bool,
    metrics: Arc<DownloadLiveMetrics>,
) -> OfflineSubBundleOutcome {
    let _ = fs::create_dir_all(&item.storage_dir);
    let http = ai_subtitle_pooled_client();

    let vctx = VideoMatchContext {
        media_type: item.media_type.clone(),
        imdb_id: item.imdb_id.clone(),
        season: item.season,
        episode: item.episode,
        release_name: item.release_name.clone(),
        release_group: item.release_group.clone(),
    };
    let opts = SubtitleSearchOptions {
        preferred_lang: PreferredLang::Tr,
        video_fps: None,
        title_hint: Some(item.title.clone()),
        bypass_cache,
    };

    let (poster_filename, candidates) = tokio::join!(
        download_offline_poster(http, item, bypass_cache),
        search_subtitles_with_context(http, &vctx, user_addons, &opts)
    );

    let (subtitle_status, sub_tr_filename, sub_en_filename) =
        bundle_offline_subtitles_from_candidates(
            item,
            &candidates,
            http,
            ai_cfg,
            local_preset,
            auto_translate_sub,
            bypass_cache,
            &metrics,
        )
        .await;

    OfflineSubBundleOutcome {
        subtitle_status,
        sub_tr_filename,
        sub_en_filename,
        poster_filename,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct EmbeddedSubtitleTrack {
    pub ff_index: i64,
    pub rel_sub_idx: usize,
    pub lang_code: String,
    pub codec: String,
    pub is_text: bool,
    pub is_forced: bool,
}

/// Parses FFmpeg `-hide_banner -i <video>` stderr into structured embedded subtitle tracks.
pub(crate) fn parse_ffmpeg_embedded_subtitle_tracks(stderr: &str) -> Vec<EmbeddedSubtitleTrack> {
    static STREAM_RE: OnceLock<Regex> = OnceLock::new();
    let stream_re = STREAM_RE.get_or_init(|| {
        Regex::new(
            r"(?i)Stream\s+#0:(\d+)(?:\[[^\]]+\])?(?:\(([^)]+)\))?\s*:\s*Subtitle:\s*([A-Za-z0-9_+-]+)(.*)$",
        )
        .unwrap()
    });

    let mut tracks: Vec<EmbeddedSubtitleTrack> = Vec::new();
    let mut rel_sub_idx: usize = 0;
    let mut active_track: Option<usize> = None;

    for raw_line in stderr.lines() {
        let trimmed = raw_line.trim();
        if trimmed.contains("Stream #") {
            active_track = None;
            if let Some(caps) = stream_re.captures(trimmed) {
                let ff_index = caps[1].parse::<i64>().unwrap_or(-1);
                let lang_raw = caps.get(2).map(|m| m.as_str()).unwrap_or("und");
                let codec = caps[3].trim().to_ascii_lowercase();
                let tail = caps.get(4).map(|m| m.as_str()).unwrap_or("");
                let tail_low = tail.to_ascii_lowercase();
                let is_forced = tail_low.contains("(forced)") || tail_low.contains("forced");
                let is_text = is_text_subtitle_codec(Some(&codec));
                let lang_code = normalize_lang(lang_raw);

                tracks.push(EmbeddedSubtitleTrack {
                    ff_index,
                    rel_sub_idx,
                    lang_code,
                    codec,
                    is_text,
                    is_forced,
                });
                active_track = Some(tracks.len() - 1);
                rel_sub_idx += 1;
            }
            continue;
        }

        if let Some(idx) = active_track {
            if !raw_line.starts_with(' ') && !raw_line.starts_with('\t') {
                active_track = None;
                continue;
            }
            let low = trimmed.to_ascii_lowercase();
            if let Some(rest) = low.strip_prefix("title") {
                if let Some((_, val)) = rest.split_once(':') {
                    let v = val.trim();
                    if v.contains("forced")
                        || v.contains("foreign")
                        || v.contains("signs")
                        || v.contains("zorunlu")
                    {
                        tracks[idx].is_forced = true;
                    }
                    if tracks[idx].lang_code == "und" {
                        if v.contains("turkish") || v.contains("türkçe") || v.contains("turkce") {
                            tracks[idx].lang_code = "tr".to_string();
                        } else if v.contains("english") || v.contains("ingilizce") {
                            tracks[idx].lang_code = "en".to_string();
                        }
                    }
                }
            }
        }
    }

    tracks
}

async fn probe_local_video_subtitles(
    ffmpeg_path: &Path,
    video_path: &Path,
) -> Vec<EmbeddedSubtitleTrack> {
    let ff = ffmpeg_path.to_path_buf();
    let vid = video_path.to_path_buf();

    tokio::task::spawn_blocking(move || -> Vec<EmbeddedSubtitleTrack> {
        let mut cmd = Command::new(&ff);
        cmd.args(["-nostdin", "-hide_banner", "-i"])
            .arg(&vid)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let Ok(mut child) = cmd.spawn() else {
            return Vec::new();
        };
        let mut stderr_pipe = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut p) = stderr_pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + Duration::from_secs(FFMPEG_PROBE_TIMEOUT_SECS);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    let _ = child.kill();
                    break;
                }
            }
        }

        let stderr_bytes = reader.join().unwrap_or_default();
        let stderr_str = String::from_utf8_lossy(&stderr_bytes);
        parse_ffmpeg_embedded_subtitle_tracks(&stderr_str)
    })
    .await
    .unwrap_or_default()
}

/// Stage 2 post-download local fallback (only called when Stage 1 online search did not produce
/// a Turkish subtitle): probes the completed local video via `discover_ffmpeg_path()` (`CREATE_NO_WINDOW`),
/// extracts an embedded non-forced TR text track -> `<id>.tr.vtt` (`ReadyTr { source: "Gömülü MKV" }`),
/// or extracts an embedded non-forced EN text track -> `<id>.en.vtt` + runs AI EN -> TR translation!
pub async fn extract_offline_embedded_subtitles_fallback(
    item: &DownloadItem,
    ai_cfg: &AiSubtitleConfig,
    local_preset: LocalAiModelPreset,
    auto_translate_sub: bool,
    metrics: Arc<DownloadLiveMetrics>,
) -> Option<(DownloadSubtitleStatus, Option<String>, Option<String>)> {
    let video_path = item.video_path();
    if !video_path.is_file() {
        return None;
    }
    let ffmpeg = discover_ffmpeg_path()?;
    let tracks = probe_local_video_subtitles(&ffmpeg, &video_path).await;
    if tracks.is_empty() {
        return None;
    }

    let video_str = video_path.to_string_lossy().to_string();
    let tr_filename = format!("{}.tr.vtt", item.id);
    let en_filename = format!("{}.en.vtt", item.id);
    let tr_dest = item.storage_dir.join(&tr_filename);
    let en_dest = item.storage_dir.join(&en_filename);

    let mut existing_en = item
        .sub_en_path()
        .is_some_and(|p| p.is_file())
        .then(|| item.sub_en_filename.clone())
        .flatten();

    // Priority 1: Embedded non-forced Turkish text track
    if let Some(tr_track) = tracks
        .iter()
        .find(|t| t.is_text && !t.is_forced && t.lang_code == "tr")
    {
        if let Ok(cues) = extract_embedded_subtitle_cues(
            &ffmpeg,
            &video_str,
            Some(tr_track.ff_index),
            tr_track.rel_sub_idx,
        )
        .await
        {
            if !cues.is_empty() {
                let vtt = cues_to_vtt(&cues);
                if write_file_atomic_win32(&tr_dest, vtt.as_bytes()).is_ok() {
                    // Bonus: also extract embedded EN for offline Dual Subtitles if missing
                    if existing_en.is_none() {
                        if let Some(en_track) = tracks
                            .iter()
                            .find(|t| t.is_text && !t.is_forced && t.lang_code == "en")
                        {
                            if let Ok(en_cues) = extract_embedded_subtitle_cues(
                                &ffmpeg,
                                &video_str,
                                Some(en_track.ff_index),
                                en_track.rel_sub_idx,
                            )
                            .await
                            {
                                if !en_cues.is_empty()
                                    && write_file_atomic_win32(
                                        &en_dest,
                                        cues_to_vtt(&en_cues).as_bytes(),
                                    )
                                    .is_ok()
                                {
                                    existing_en = Some(en_filename);
                                }
                            }
                        }
                    }
                    return Some((
                        DownloadSubtitleStatus::ReadyTr {
                            source: "Gömülü MKV".to_string(),
                        },
                        Some(tr_filename),
                        existing_en,
                    ));
                }
            }
        }
    }

    // Priority 2: Embedded non-forced English text track -> extract + AI translate to TR
    if let Some(en_track) = tracks
        .iter()
        .find(|t| t.is_text && !t.is_forced && t.lang_code == "en")
    {
        if let Ok(en_cues) = extract_embedded_subtitle_cues(
            &ffmpeg,
            &video_str,
            Some(en_track.ff_index),
            en_track.rel_sub_idx,
        )
        .await
        {
            if !en_cues.is_empty() {
                let en_vtt = cues_to_vtt(&en_cues);
                if write_file_atomic_win32(&en_dest, en_vtt.as_bytes()).is_ok() {
                    existing_en = Some(en_filename);
                    if auto_translate_sub && !metrics.is_cancelled() {
                        let http = ai_subtitle_pooled_client();
                        if let Some((engine, tr_bytes)) = translate_offline_en_cues_to_tr(
                            http,
                            item,
                            &en_cues,
                            ai_cfg,
                            local_preset,
                            &metrics,
                        )
                        .await
                        {
                            if write_file_atomic_win32(&tr_dest, &tr_bytes).is_ok() {
                                return Some((
                                    DownloadSubtitleStatus::ReadyAiTr { engine },
                                    Some(tr_filename),
                                    existing_en,
                                ));
                            }
                        }
                    }
                    return Some((DownloadSubtitleStatus::ReadyEnOnly, None, existing_en));
                }
            }
        }
    }

    None
}

// ============================================================================
// COMPREHENSIVE OFFLINE UNIT & MOCK-HTTP SERVER TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::AiSubtitleProvider;
    use crate::core::subtitles::MatchTier;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_tuning(min_bytes: u64) -> DownloadWorkerTuning {
        DownloadWorkerTuning {
            min_valid_video_bytes: min_bytes,
            header_timeout: Duration::from_secs(3),
            p2p_first_byte_timeout: Duration::from_millis(450),
            http_first_byte_timeout: Duration::from_millis(450),
            mid_stream_stall_timeout: Duration::from_millis(450),
            poll_slice: Duration::from_millis(25),
        }
    }

    fn make_http_candidate(url: &str, filename: &str, key: &str) -> DownloadCandidateSpec {
        DownloadCandidateSpec {
            stream: RawAddonStream {
                addon_id: "mock-http".to_string(),
                addon_name: "MockHTTP".to_string(),
                name: "1080p Mock".to_string(),
                title: filename.to_string(),
                url: Some(url.to_string()),
                filename: Some(filename.to_string()),
                ..Default::default()
            },
            quality_label: "1080p · WEB-DL".to_string(),
            size_bytes_hint: None,
            release_name: filename.to_string(),
            release_group: Some("FLUX".to_string()),
            candidate_key: key.to_string(),
        }
    }

    fn make_test_item(
        storage_dir: &Path,
        id: &str,
        candidates: Vec<DownloadCandidateSpec>,
    ) -> DownloadItem {
        DownloadItem {
            id: id.to_string(),
            imdb_id: "tt16358384".to_string(),
            media_type: "movie".to_string(),
            title: "Mock Film".to_string(),
            year: Some("2025".to_string()),
            genres: vec!["Drama".to_string()],
            overview: Some("Offline test synopsis.".to_string()),
            season: None,
            episode: None,
            episode_title: None,
            remote_poster_url: None,
            storage_dir: storage_dir.to_path_buf(),
            video_filename: format!("{id}.mkv"),
            sub_tr_filename: None,
            sub_en_filename: None,
            poster_filename: None,
            status: DownloadStatus::Downloading,
            subtitle_status: DownloadSubtitleStatus::Pending,
            downloaded_bytes: 0,
            total_bytes: None,
            quality_label: "1080p · WEB-DL".to_string(),
            release_name: "Mock.Film.2025.1080p.WEB-DL-FLUX.mkv".to_string(),
            release_group: Some("FLUX".to_string()),
            active_candidate_idx: 0,
            active_candidate_key: candidates.first().map(|c| c.candidate_key.clone()),
            active_info_hash: None,
            candidates,
            created_at: Utc::now(),
            completed_at: None,
        }
    }

    fn build_valid_srt(prefix: &str, count: usize) -> String {
        let mut out = String::new();
        for i in 1..=count {
            let start = i * 3;
            let end = start + 2;
            out.push_str(&format!(
                "{i}\n00:00:{start:02},000 --> 00:00:{end:02},000\n{prefix} line {i}\n\n"
            ));
        }
        out
    }

    async fn read_http_request(socket: &mut tokio::net::TcpStream) -> Option<(String, String, String)> {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 2048];
        let mut header_end = None;
        let mut content_len = 0usize;
        loop {
            let n = socket.read(&mut tmp).await.ok()?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none() {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                    let hdr = String::from_utf8_lossy(&buf[..pos]);
                    for line in hdr.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.trim().eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            if let Some(he) = header_end {
                if buf.len() >= he + content_len {
                    break;
                }
            }
        }
        let he = header_end?;
        let hdr_str = String::from_utf8_lossy(&buf[..he - 4]).to_string();
        let path = hdr_str
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .unwrap_or("/")
            .to_string();
        let body = String::from_utf8_lossy(&buf[he..buf.len().min(he + content_len)]).to_string();
        Some((path, hdr_str, body))
    }

    fn parse_request_range_start(headers: &str) -> Option<u64> {
        for line in headers.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim().eq_ignore_ascii_case("range") {
                    let rest = v.trim().strip_prefix("bytes=")?;
                    let start = rest.split('-').next()?.trim();
                    return start.parse::<u64>().ok();
                }
            }
        }
        None
    }

    #[test]
    fn canonical_id_formatting_and_helpers_work_cleanly() {
        assert_eq!(DownloadItem::canonical_id("tt16358384", None, None), "tt16358384");
        assert_eq!(
            DownloadItem::canonical_id("tt16358384", Some(1), Some(3)),
            "tt16358384_s01e03"
        );
        assert_eq!(
            DownloadItem::canonical_id("kitsu:43806", Some(1), Some(12)),
            "kitsu_43806_s01e12"
        );
        assert_eq!(
            DownloadItem::infer_video_extension(Some("Movie.2025.mp4"), None),
            "mp4"
        );
        assert_eq!(
            DownloadItem::infer_video_extension(None, Some("video/webm")),
            "webm"
        );
        assert_eq!(DownloadItem::infer_video_extension(None, None), "mkv");

        assert_eq!(format_bytes_human(512), "512 B");
        assert_eq!(format_bytes_human(2048), "2 KB");
        assert_eq!(format_bytes_human(15 * 1024 * 1024), "15.0 MB");
        assert_eq!(format_bytes_human(2 * 1024 * 1024 * 1024), "2.00 GB");

        assert_eq!(format_eta_tr(u64::MAX), "Hesaplanıyor...");
        assert_eq!(format_eta_tr(0), "< 1 sn");
        assert_eq!(format_eta_tr(45), "45 sn");
        assert_eq!(format_eta_tr(125), "2 dk 5 sn");
        assert_eq!(format_eta_tr(3660), "1 sa 1 dk");

        assert_eq!(
            parse_content_range_header("bytes 100-199/500"),
            Some((Some(100), Some(199), Some(500)))
        );
        assert_eq!(
            parse_content_range_header("bytes */500"),
            Some((None, None, Some(500)))
        );
        assert_eq!(
            default_download_media_dir(Some(r"D:\MockProfile\OfflineMedia")),
            PathBuf::from(r"D:\MockProfile\OfflineMedia")
        );
    }

    #[test]
    fn store_atomic_save_backup_reconcile_and_delete_cleanup() {
        let dir = std::env::temp_dir().join(format!(
            "aether-dl-store-test-{}",
            uuid::Uuid::new_v4()
        ));
        let media_dir = dir.join("media");
        let manifest_path = dir.join("downloads.json");
        fs::create_dir_all(&media_dir).unwrap();

        // Item 1: saved as Downloading, final video >= 1 MiB + .tr.vtt + .en.vtt exist -> promotes to Completed
        let mut item_done = make_test_item(&media_dir, "tt0000001", vec![]);
        item_done.imdb_id = "tt0000001".to_string();
        item_done.status = DownloadStatus::Downloading;
        fs::write(item_done.video_path(), vec![0xABu8; 1024 * 1024 + 128]).unwrap();
        fs::write(media_dir.join("tt0000001.tr.vtt"), b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nSelam\n").unwrap();
        fs::write(media_dir.join("tt0000001.en.vtt"), b"WEBVTT\n\n00:00:01.000 --> 00:00:02.000\nHi\n").unwrap();
        fs::write(media_dir.join("tt0000001.jpg"), b"\xFF\xD8\xFF\xE0000000000000").unwrap();

        // Item 2: saved as Downloading with .part on disk -> transitions to Paused with exact part len
        let mut item_part = make_test_item(&media_dir, "tt0000002", vec![]);
        item_part.imdb_id = "tt0000002".to_string();
        item_part.status = DownloadStatus::Resolving;
        fs::write(item_part.part_path(), vec![0xCDu8; 4096]).unwrap();

        // Item 3: saved as SubtitlePreparing without video or .part -> transitions to Paused(0)
        let mut item_empty = make_test_item(&media_dir, "tt0000003", vec![]);
        item_empty.imdb_id = "tt0000003".to_string();
        item_empty.status = DownloadStatus::SubtitlePreparing;
        item_empty.downloaded_bytes = 9999;

        let mut store = DownloadStore::default();
        store.upsert(item_done);
        store.upsert(item_part);
        store.upsert(item_empty);
        store.save_to(&manifest_path).expect("initial save");
        // Second save creates downloads.bak.json backup rotation
        store.save_to(&manifest_path).expect("second save rotates .bak");
        assert!(manifest_path.with_file_name("downloads.bak.json").is_file());

        let mut loaded = DownloadStore::load_and_reconcile_from(&manifest_path);
        let d1 = loaded.get("tt0000001").expect("item 1 exists");
        assert_eq!(d1.status, DownloadStatus::Completed);
        assert_eq!(d1.downloaded_bytes, 1024 * 1024 + 128);
        assert_eq!(d1.sub_tr_filename.as_deref(), Some("tt0000001.tr.vtt"));
        assert_eq!(d1.sub_en_filename.as_deref(), Some("tt0000001.en.vtt"));
        assert_eq!(d1.poster_filename.as_deref(), Some("tt0000001.jpg"));
        assert!(d1.subtitle_status.has_turkish());
        assert!(loaded.find_completed("tt0000001", None, None).is_some());

        let d2 = loaded.get("tt0000002").expect("item 2 exists");
        assert_eq!(d2.status, DownloadStatus::Paused);
        assert_eq!(d2.downloaded_bytes, 4096);

        let d3 = loaded.get("tt0000003").expect("item 3 exists");
        assert_eq!(d3.status, DownloadStatus::Paused);
        assert_eq!(d3.downloaded_bytes, 0);

        assert!(loaded.total_used_bytes() >= 1024 * 1024 + 4096);

        // Corrupt primary manifest -> load_and_reconcile_from recovers from downloads.bak.json!
        fs::write(&manifest_path, b"{not valid json").unwrap();
        let recovered = DownloadStore::load_and_reconcile_from(&manifest_path);
        assert_eq!(recovered.items.len(), 3);

        // Delete item 1 removes video, .tr.vtt, .en.vtt, and .jpg cleanly
        let removed = loaded.delete_item_and_files("tt0000001").expect("removed");
        assert_eq!(removed.id, "tt0000001");
        assert!(!media_dir.join("tt0000001.mkv").exists());
        assert!(!media_dir.join("tt0000001.tr.vtt").exists());
        assert!(!media_dir.join("tt0000001.en.vtt").exists());
        assert!(!media_dir.join("tt0000001.jpg").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mock_http_200_206_resume_and_416_finalize() {
        crate::tokio_runtime().block_on(async {
            let payload: Vec<u8> = (0..16_384u32).map(|i| (i % 251) as u8).collect();
            let payload_srv = Arc::new(payload.clone());

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let data = Arc::clone(&payload_srv);
                    tokio::spawn(async move {
                        let Some((path, hdrs, _)) = read_http_request(&mut socket).await else {
                            return;
                        };
                        let total = data.len() as u64;
                        if path == "/movie.mp4" {
                            if let Some(start) = parse_request_range_start(&hdrs) {
                                if start >= total {
                                    let resp = format!(
                                        "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{total}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                                    );
                                    let _ = socket.write_all(resp.as_bytes()).await;
                                    return;
                                }
                                let slice = &data[start as usize..];
                                let end = total - 1;
                                let head = format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {start}-{end}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    slice.len()
                                );
                                let _ = socket.write_all(head.as_bytes()).await;
                                let _ = socket.write_all(slice).await;
                            } else {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n"
                                );
                                let _ = socket.write_all(head.as_bytes()).await;
                                let _ = socket.write_all(&data).await;
                            }
                        }
                    });
                }
            });

            let dir = std::env::temp_dir().join(format!(
                "aether-dl-http-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).unwrap();
            let bridge = StreamingBridge::with_base_url("http://127.0.0.1:1");
            let url = format!("http://{addr}/movie.mp4");

            // 1. Fresh 200 OK download
            let item200 = make_test_item(
                &dir,
                "tt1000200",
                vec![make_http_candidate(&url, "Movie.200.mp4", "url:200")],
            );
            let metrics200 = Arc::new(DownloadLiveMetrics::new());
            let out200 = execute_download_item_with_tuning(
                item200,
                bridge.clone(),
                Arc::clone(&metrics200),
                true,
                test_tuning(1024),
            )
            .await;
            match out200 {
                DownloadVideoOutcome::Completed {
                    video_filename,
                    final_bytes,
                    ..
                } => {
                    assert_eq!(final_bytes, payload.len() as u64);
                    assert_eq!(fs::read(dir.join(&video_filename)).unwrap(), payload);
                    assert!(!dir.join(format!("{video_filename}.part")).exists());
                }
                other => panic!("expected Completed for 200 OK, got {other:?}"),
            }

            // 2. 206 Partial Content resume from pre-existing first half in .part
            let mut item206 = make_test_item(
                &dir,
                "tt1000206",
                vec![make_http_candidate(&url, "Movie.206.mp4", "url:206")],
            );
            item206.video_filename = "tt1000206.mp4".to_string();
            fs::write(item206.part_path(), &payload[..6000]).unwrap();
            let metrics206 = Arc::new(DownloadLiveMetrics::new());
            let out206 = execute_download_item_with_tuning(
                item206,
                bridge.clone(),
                Arc::clone(&metrics206),
                true,
                test_tuning(1024),
            )
            .await;
            match out206 {
                DownloadVideoOutcome::Completed {
                    video_filename,
                    final_bytes,
                    ..
                } => {
                    assert_eq!(final_bytes, payload.len() as u64);
                    assert_eq!(fs::read(dir.join(&video_filename)).unwrap(), payload);
                }
                other => panic!("expected Completed for 206 resume, got {other:?}"),
            }

            // 3. 416 Range Not Satisfiable when .part already contains 100% of bytes -> immediate finalize!
            let mut item416 = make_test_item(
                &dir,
                "tt1000416",
                vec![make_http_candidate(&url, "Movie.416.mp4", "url:416")],
            );
            item416.video_filename = "tt1000416.mp4".to_string();
            fs::write(item416.part_path(), &payload).unwrap();
            let metrics416 = Arc::new(DownloadLiveMetrics::new());
            let out416 = execute_download_item_with_tuning(
                item416,
                bridge,
                Arc::clone(&metrics416),
                true,
                test_tuning(1024),
            )
            .await;
            match out416 {
                DownloadVideoOutcome::Completed {
                    video_filename,
                    final_bytes,
                    ..
                } => {
                    assert_eq!(final_bytes, payload.len() as u64);
                    assert_eq!(fs::read(dir.join(&video_filename)).unwrap(), payload);
                    assert!(!dir.join(format!("{video_filename}.part")).exists());
                }
                other => panic!("expected Completed for 416 finalize, got {other:?}"),
            }

            srv.abort();
            let _ = fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn mock_http_3_candidate_failover_on_500_html_and_first_byte_stall() {
        crate::tokio_runtime().block_on(async {
            let good_bytes = vec![0x5Au8; 8192];
            let good_srv = Arc::new(good_bytes.clone());

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let data = Arc::clone(&good_srv);
                    tokio::spawn(async move {
                        let Some((path, _hdrs, _)) = read_http_request(&mut socket).await else {
                            return;
                        };
                        match path.as_str() {
                            "/fail-500" => {
                                let _ = socket
                                    .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\nConnection: close\r\n\r\nboom")
                                    .await;
                            }
                            "/fail-html" => {
                                let body = "<html><body>Cloudflare Challenge</body></html>";
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    body.len(),
                                    body
                                );
                                let _ = socket.write_all(resp.as_bytes()).await;
                            }
                            "/fail-stall" => {
                                // Send headers with 200 OK, then hold open without sending first body byte
                                let head = "HTTP/1.1 200 OK\r\nContent-Type: video/x-matroska\r\nContent-Length: 8192\r\n\r\n";
                                let _ = socket.write_all(head.as_bytes()).await;
                                tokio::time::sleep(Duration::from_secs(5)).await;
                            }
                            "/good-cand3.mkv" => {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: video/x-matroska\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    data.len()
                                );
                                let _ = socket.write_all(head.as_bytes()).await;
                                let _ = socket.write_all(&data).await;
                            }
                            _ => {}
                        }
                    });
                }
            });

            let dir = std::env::temp_dir().join(format!(
                "aether-dl-failover-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).unwrap();
            let bridge = StreamingBridge::with_base_url("http://127.0.0.1:1");

            // Case A: Cand 1 -> HTTP 500, Cand 2 -> HTML error page, Cand 3 -> Success!
            // Also seed stale `.part` from Cand 1 to verify failover truncates mismatched bytes!
            let item_a = make_test_item(
                &dir,
                "tt2000001",
                vec![
                    make_http_candidate(&format!("http://{addr}/fail-500"), "c1.mkv", "k1"),
                    make_http_candidate(&format!("http://{addr}/fail-html"), "c2.mkv", "k2"),
                    make_http_candidate(&format!("http://{addr}/good-cand3.mkv"), "c3.mkv", "k3"),
                ],
            );
            fs::write(item_a.part_path(), vec![0xFFu8; 512]).unwrap();
            let metrics_a = Arc::new(DownloadLiveMetrics::new());
            let out_a = execute_download_item_with_tuning(
                item_a,
                bridge.clone(),
                Arc::clone(&metrics_a),
                true,
                test_tuning(1024),
            )
            .await;
            match out_a {
                DownloadVideoOutcome::Completed {
                    video_filename,
                    final_bytes,
                    active_candidate_idx,
                    active_candidate_key,
                    ..
                } => {
                    assert_eq!(active_candidate_idx, 2);
                    assert_eq!(active_candidate_key.as_deref(), Some("k3"));
                    assert_eq!(final_bytes, good_bytes.len() as u64);
                    assert_eq!(fs::read(dir.join(&video_filename)).unwrap(), good_bytes);
                }
                other => panic!("expected failover Completed on cand 3, got {other:?}"),
            }

            // Case B: Cand 1 -> First-byte stall timeout -> fails over cleanly to Cand 2!
            let item_b = make_test_item(
                &dir,
                "tt2000002",
                vec![
                    make_http_candidate(&format!("http://{addr}/fail-stall"), "s1.mkv", "s1"),
                    make_http_candidate(&format!("http://{addr}/good-cand3.mkv"), "s2.mkv", "s2"),
                ],
            );
            let metrics_b = Arc::new(DownloadLiveMetrics::new());
            let out_b = execute_download_item_with_tuning(
                item_b,
                bridge,
                Arc::clone(&metrics_b),
                true,
                test_tuning(1024),
            )
            .await;
            match out_b {
                DownloadVideoOutcome::Completed {
                    active_candidate_idx,
                    final_bytes,
                    ..
                } => {
                    assert_eq!(active_candidate_idx, 1);
                    assert_eq!(final_bytes, good_bytes.len() as u64);
                }
                other => panic!("expected stall failover Completed on cand 2, got {other:?}"),
            }

            srv.abort();
            let _ = fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn mock_http_pause_preserves_part_and_cancel_deletes_part() {
        crate::tokio_runtime().block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    tokio::spawn(async move {
                        let Some((_path, _hdrs, _)) = read_http_request(&mut socket).await else {
                            return;
                        };
                        let head = "HTTP/1.1 200 OK\r\nContent-Type: video/x-matroska\r\nContent-Length: 65536\r\nConnection: close\r\n\r\n";
                        let _ = socket.write_all(head.as_bytes()).await;
                        let chunk = vec![0x33u8; 4096];
                        for _ in 0..16 {
                            if socket.write_all(&chunk).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(80)).await;
                        }
                    });
                }
            });

            let dir = std::env::temp_dir().join(format!(
                "aether-dl-ctrl-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).unwrap();
            let bridge = StreamingBridge::with_base_url("http://127.0.0.1:1");
            let url = format!("http://{addr}/slow.mkv");

            // 1. Pause preserves `.part` with streamed bytes
            let item_pause = make_test_item(
                &dir,
                "tt3000001",
                vec![make_http_candidate(&url, "slow.mkv", "slow1")],
            );
            let pause_part = item_pause.part_path();
            let m_pause = Arc::new(DownloadLiveMetrics::new());
            let m_pause_trigger = Arc::clone(&m_pause);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(180)).await;
                m_pause_trigger.request_pause();
            });
            let out_pause = execute_download_item_with_tuning(
                item_pause,
                bridge.clone(),
                Arc::clone(&m_pause),
                true,
                test_tuning(1024),
            )
            .await;
            match out_pause {
                DownloadVideoOutcome::Paused {
                    downloaded_bytes,
                    total_bytes,
                    ..
                } => {
                    assert!(downloaded_bytes > 0, "pause should retain received bytes");
                    assert_eq!(total_bytes, Some(65536));
                    assert!(pause_part.is_file(), "pause must preserve .part on disk");
                    assert_eq!(fs::metadata(&pause_part).unwrap().len(), downloaded_bytes);
                }
                other => panic!("expected Paused, got {other:?}"),
            }

            // 2. Cancel deletes `.part` cleanly
            let item_cancel = make_test_item(
                &dir,
                "tt3000002",
                vec![make_http_candidate(&url, "slow.mkv", "slow2")],
            );
            let cancel_part = item_cancel.part_path();
            let m_cancel = Arc::new(DownloadLiveMetrics::new());
            let m_cancel_trigger = Arc::clone(&m_cancel);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(180)).await;
                m_cancel_trigger.request_cancel();
            });
            let out_cancel = execute_download_item_with_tuning(
                item_cancel,
                bridge,
                Arc::clone(&m_cancel),
                true,
                test_tuning(1024),
            )
            .await;
            assert_eq!(out_cancel, DownloadVideoOutcome::Cancelled);
            assert!(
                !cancel_part.exists(),
                "cancel must delete .part cleanly from disk"
            );

            srv.abort();
            let _ = fs::remove_dir_all(&dir);
        });
    }

    #[test]
    fn offline_subtitle_bundle_and_ai_fallback_and_ffmpeg_track_parser() {
        // Verify FFmpeg embedded subtitle track parser (text TR, forced skip, bitmap PGS skip, EN)
        let sample_stderr = "\
Input #0, matroska,webm, from 'D:\\MockProfile\\video.mkv':
  Stream #0:0(eng): Video: h264, yuv420p
  Stream #0:1(eng): Audio: eac3, 48000 Hz, 5.1(side)
  Stream #0:2(tur): Subtitle: subrip (forced)
    Metadata:
      title           : Turkish Forced
  Stream #0:3(tur): Subtitle: subrip (default)
    Metadata:
      title           : Turkish Full
  Stream #0:4(eng): Subtitle: ass
    Metadata:
      title           : English
  Stream #0:5(eng): Subtitle: hdmv_pgs_subtitle
";
        let tracks = parse_ffmpeg_embedded_subtitle_tracks(sample_stderr);
        assert_eq!(tracks.len(), 4);
        assert!(tracks[0].is_forced && tracks[0].lang_code == "tr" && tracks[0].is_text);
        assert!(!tracks[1].is_forced && tracks[1].lang_code == "tr" && tracks[1].is_text);
        assert_eq!(tracks[1].ff_index, 3);
        assert_eq!(tracks[1].rel_sub_idx, 1);
        assert!(!tracks[2].is_forced && tracks[2].lang_code == "en" && tracks[2].is_text);
        assert!(!tracks[3].is_text);

        // Verify mock HTTP offline subtitle bundling (direct TR + EN, AND EN -> AI TR fallback + poster magic check)
        crate::tokio_runtime().block_on(async {
            let tr_srt = build_valid_srt("Türkçe diyalog", 18);
            let en_srt = build_valid_srt("English dialogue", 18);
            let jpeg_bytes = b"\xFF\xD8\xFF\xE0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00".to_vec();

            let tr_srv = tr_srt.clone();
            let en_srv = en_srt.clone();
            let jpg_srv = jpeg_bytes.clone();

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let tr_body = tr_srv.clone();
                    let en_body = en_srv.clone();
                    let jpg_body = jpg_srv.clone();
                    tokio::spawn(async move {
                        let Some((path, _hdrs, body)) = read_http_request(&mut socket).await else {
                            return;
                        };
                        match path.as_str() {
                            "/sub_tr.srt" => {
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    tr_body.len(),
                                    tr_body
                                );
                                let _ = socket.write_all(resp.as_bytes()).await;
                            }
                            "/sub_en.srt" => {
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    en_body.len(),
                                    en_body
                                );
                                let _ = socket.write_all(resp.as_bytes()).await;
                            }
                            "/poster.jpg" => {
                                let head = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    jpg_body.len()
                                );
                                let _ = socket.write_all(head.as_bytes()).await;
                                let _ = socket.write_all(&jpg_body).await;
                            }
                            "/reverso" => {
                                let req: serde_json::Value =
                                    serde_json::from_str(&body).unwrap_or_default();
                                let input = req["input"].as_str().unwrap_or("");
                                let translated = input
                                    .lines()
                                    .map(|l| format!("AI_TR::{l}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                let payload = json!({ "translation": [translated] }).to_string();
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                    payload.len(),
                                    payload
                                );
                                let _ = socket.write_all(resp.as_bytes()).await;
                            }
                            _ => {
                                let _ = socket
                                    .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                                    .await;
                            }
                        }
                    });
                }
            });

            let dir = std::env::temp_dir().join(format!(
                "aether-dl-subs-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).unwrap();
            let http = download_localhost_client();

            let make_cand = |id: &str, lang: &str, url: String, source: &str| SubtitleCandidate {
                id: id.to_string(),
                url,
                lang: lang.to_string(),
                lang_code: lang.to_string(),
                label: id.to_string(),
                source: source.to_string(),
                movie_release_name: None,
                subtitle_file_name: None,
                release_group: None,
                encoding: Some("UTF-8".to_string()),
                downloads: 100,
                hearing_impaired: false,
                season: None,
                episode: None,
                match_score: 85,
                match_tier: MatchTier::Exact,
                match_reasons: vec![],
                is_forced: false,
                is_sdh: false,
            };

            // Scenario 1: Direct TR + EN + Poster download
            let mut item1 = make_test_item(&dir, "tt4000001", vec![]);
            item1.remote_poster_url = Some(format!("http://{addr}/poster.jpg"));
            let poster = download_offline_poster(http, &item1, true).await;
            assert_eq!(poster.as_deref(), Some("tt4000001.jpg"));
            assert!(dir.join("tt4000001.jpg").is_file());

            let cands1 = vec![
                make_cand(
                    "tr1",
                    "tr",
                    format!("http://{addr}/sub_tr.srt"),
                    "OpenSubtitles v3",
                ),
                make_cand(
                    "en1",
                    "en",
                    format!("http://{addr}/sub_en.srt"),
                    "OpenSubtitles v3",
                ),
            ];
            let m1 = Arc::new(DownloadLiveMetrics::new());
            let (st1, tr1, en1) = bundle_offline_subtitles_from_candidates(
                &item1,
                &cands1,
                http,
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::Gemma3_4B,
                true,
                true,
                &m1,
            )
            .await;
            assert_eq!(
                st1,
                DownloadSubtitleStatus::ReadyTr {
                    source: "OpenSubtitles v3".to_string()
                }
            );
            assert_eq!(tr1.as_deref(), Some("tt4000001.tr.vtt"));
            assert_eq!(en1.as_deref(), Some("tt4000001.en.vtt"));
            assert!(fs::read_to_string(dir.join("tt4000001.tr.vtt"))
                .unwrap()
                .contains("Türkçe diyalog line 1"));
            assert!(fs::read_to_string(dir.join("tt4000001.en.vtt"))
                .unwrap()
                .contains("English dialogue line 1"));

            // Scenario 2: EN only online -> automatic AI EN->TR translation writes `<id>.tr.vtt` & updates `sub_ai_pct`!
            let item2 = make_test_item(&dir, "tt4000002", vec![]);
            let cands2 = vec![make_cand(
                "en2",
                "en",
                format!("http://{addr}/sub_en.srt"),
                "OpenSubtitles v3",
            )];
            let ai_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::FreeCloud,
                base_url: format!("http://{addr}/reverso"),
                ..Default::default()
            };
            let m2 = Arc::new(DownloadLiveMetrics::new());
            let (st2, tr2, en2) = bundle_offline_subtitles_from_candidates(
                &item2,
                &cands2,
                http,
                &ai_cfg,
                LocalAiModelPreset::Gemma3_4B,
                true,
                true,
                &m2,
            )
            .await;
            assert!(
                matches!(st2, DownloadSubtitleStatus::ReadyAiTr { .. }),
                "expected ReadyAiTr, got {st2:?}"
            );
            assert_eq!(tr2.as_deref(), Some("tt4000002.tr.vtt"));
            assert_eq!(en2.as_deref(), Some("tt4000002.en.vtt"));
            assert_eq!(m2.sub_ai_pct(), 100);
            assert!(fs::read_to_string(dir.join("tt4000002.tr.vtt"))
                .unwrap()
                .contains("AI_TR::English dialogue line 1"));

            srv.abort();
            let _ = fs::remove_dir_all(&dir);
        });
    }
}
