use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::api::stremio::{
    format_stremio_episode_tag, metahub_background_url, metahub_poster_url, parse_runtime_minutes,
    parse_stremio_video_id, CatalogCache, CloudLibraryItem, CloudLibraryPutItem,
    CloudLibraryPutState, EnrichedMetaPatch, MetaDetail, MetaSummary,
};
use crate::core::config::{app_data_dir, AppConfig};

/// Maximum number of daily rolling JSON snapshots retained in `Documents\AetherPlayer\snapshots`.
pub const MAX_PORTABLE_SNAPSHOTS: usize = 14;

/// Maximum number of chronological watch history entries retained in `LibraryStore`.
pub const MAX_WATCH_HISTORY: usize = 200;

/// Maximum number of scene bookmarks retained per title in `LibraryEntry::bookmarks`.
pub const MAX_SCENE_BOOKMARKS_PER_TITLE: usize = 20;

/// Deduplication window (seconds) for scene bookmarks on the same `(season, episode)`.
pub const SCENE_BOOKMARK_DEDUP_WINDOW_SEC: f64 = 3.0;

/// Canonical per-episode key stored inside `LibraryEntry::watched_episodes` (e.g. `"S2E4"`).
pub fn episode_key(season: u32, episode: u32) -> String {
    format!("S{season}E{episode}")
}

/// Returns `%APPDATA%\aether-gpui\library.json`.
pub fn library_file_path() -> PathBuf {
    app_data_dir().join("library.json")
}

/// Returns `%APPDATA%\aether-gpui\library.bak.json`.
pub fn library_backup_file_path() -> PathBuf {
    app_data_dir().join("library.bak.json")
}

/// Returns the user-visible portable backup folder (`Documents\AetherPlayer`),
/// falling back to `app_data_dir().join("AetherPlayer")` if Documents is unavailable.
pub fn portable_backup_dir() -> PathBuf {
    dirs::document_dir()
        .unwrap_or_else(app_data_dir)
        .join("AetherPlayer")
}

/// Returns `Documents\AetherPlayer\aether-backup-latest.json`.
pub fn portable_latest_backup_path() -> PathBuf {
    portable_backup_dir().join("aether-backup-latest.json")
}

/// Returns `Documents\AetherPlayer\snapshots`.
pub fn portable_snapshots_dir() -> PathBuf {
    portable_backup_dir().join("snapshots")
}

/// Returns `Documents\AetherPlayer\aether-library-export.csv`.
pub fn portable_csv_export_path() -> PathBuf {
    portable_backup_dir().join("aether-library-export.csv")
}

fn sibling_tmp_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }
    }
    let tmp_path = sibling_tmp_path(path);
    {
        let mut file = fs::File::create(&tmp_path)
            .with_context(|| format!("failed to create temp file {}", tmp_path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("failed to write temp file {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("failed to flush temp file {}", tmp_path.display()))?;
    }
    if let Err(rename_err) = fs::rename(&tmp_path, path) {
        if let Err(copy_err) = fs::copy(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(anyhow!(
                "failed to atomically replace {} (rename: {rename_err}; copy: {copy_err})",
                path.display()
            ));
        }
        let _ = fs::remove_file(&tmp_path);
    }
    Ok(())
}

fn is_daily_snapshot_filename(name: &str) -> bool {
    name.starts_with("aether-backup-")
        && name.ends_with(".json")
        && name != "aether-backup-latest.json"
}

fn resolve_snapshots_dir(dir: &Path) -> PathBuf {
    let nested = dir.join("snapshots");
    if nested.is_dir() {
        nested
    } else {
        dir.to_path_buf()
    }
}

fn list_portable_snapshots_ascending(dir: &Path) -> Vec<PathBuf> {
    let target = resolve_snapshots_dir(dir);
    let Ok(rd) = fs::read_dir(&target) else {
        return Vec::new();
    };
    let mut snaps: Vec<(String, PathBuf)> = rd
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if is_daily_snapshot_filename(&name) {
                Some((name, path))
            } else {
                None
            }
        })
        .collect();
    snaps.sort_by(|a, b| a.0.cmp(&b.0));
    snaps.into_iter().map(|(_, p)| p).collect()
}

fn parse_library_store_str(raw: &str, allow_backup_wrapper: bool) -> Option<LibraryStore> {
    if raw.trim().is_empty() {
        return None;
    }
    let val: serde_json::Value = serde_json::from_str(raw).ok()?;
    let obj = val.as_object()?;
    if allow_backup_wrapper && obj.contains_key("library") {
        if let Ok(backup) = import_backup_json(raw) {
            return Some(backup.library);
        }
    }
    if !obj.contains_key("entries") {
        return None;
    }
    let mut store: LibraryStore = serde_json::from_value(val).ok()?;
    if store.collections.is_empty() {
        store.collections = default_collections();
    }
    Some(store)
}

fn watch_status_richness(status: Option<WatchStatus>) -> u8 {
    match status {
        Some(WatchStatus::Completed) => 4,
        Some(WatchStatus::Watching) => 3,
        Some(WatchStatus::Planned) => 2,
        Some(WatchStatus::Dropped) => 1,
        None => 0,
    }
}

fn csv_escape_field(val: &str) -> String {
    if val.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", val.replace('"', "\"\""))
    } else {
        val.to_string()
    }
}

// ============================================================================
// PUBLIC MODELS
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WatchStatus {
    Watching,
    Completed,
    Planned,
    Dropped,
}

impl WatchStatus {
    pub const ALL: &'static [WatchStatus] = &[
        WatchStatus::Watching,
        WatchStatus::Completed,
        WatchStatus::Planned,
        WatchStatus::Dropped,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            WatchStatus::Watching => "İzliyorum",
            WatchStatus::Completed => "İzledim",
            WatchStatus::Planned => "İzleyeceğim",
            WatchStatus::Dropped => "Bıraktım",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            WatchStatus::Watching => "Watching",
            WatchStatus::Completed => "Watched",
            WatchStatus::Planned => "Plan to Watch",
            WatchStatus::Dropped => "Dropped",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LibraryFilterTab {
    #[default]
    All,
    StremioLibrary,
    ContinueWatching,
    Watching,
    Completed,
    Planned,
    Dropped,
    Favorites,
    History,
}

impl LibraryFilterTab {
    pub const ALL: &'static [LibraryFilterTab] = &[
        LibraryFilterTab::StremioLibrary,
        LibraryFilterTab::ContinueWatching,
        LibraryFilterTab::All,
        LibraryFilterTab::Watching,
        LibraryFilterTab::Completed,
        LibraryFilterTab::Planned,
        LibraryFilterTab::Dropped,
        LibraryFilterTab::Favorites,
        LibraryFilterTab::History,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            LibraryFilterTab::All => "Tümü",
            LibraryFilterTab::StremioLibrary => "Stremio Kütüphanem",
            LibraryFilterTab::ContinueWatching => "Devam Et",
            LibraryFilterTab::Watching => "İzliyorum",
            LibraryFilterTab::Completed => "İzledim",
            LibraryFilterTab::Planned => "İzleyeceğim",
            LibraryFilterTab::Dropped => "Bıraktım",
            LibraryFilterTab::Favorites => "Favoriler",
            LibraryFilterTab::History => "Geçmiş",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            LibraryFilterTab::All => "All",
            LibraryFilterTab::StremioLibrary => "Stremio Library",
            LibraryFilterTab::ContinueWatching => "Continue Watching",
            LibraryFilterTab::Watching => "Watching",
            LibraryFilterTab::Completed => "Watched",
            LibraryFilterTab::Planned => "Plan to Watch",
            LibraryFilterTab::Dropped => "Dropped",
            LibraryFilterTab::Favorites => "Favorites",
            LibraryFilterTab::History => "History",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySort {
    #[default]
    #[serde(alias = "updated_desc")]
    LastWatchedDesc,
    AddedDesc,
    UnwatchedFirst,
    WatchedFirst,
    ImdbDesc,
    YearDesc,
    TitleAsc,
}

impl LibrarySort {
    pub const ALL: &'static [LibrarySort] = &[
        LibrarySort::LastWatchedDesc,
        LibrarySort::AddedDesc,
        LibrarySort::UnwatchedFirst,
        LibrarySort::WatchedFirst,
        LibrarySort::ImdbDesc,
        LibrarySort::YearDesc,
        LibrarySort::TitleAsc,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            LibrarySort::LastWatchedDesc => "Son İzlenen",
            LibrarySort::AddedDesc => "Son Eklenen",
            LibrarySort::UnwatchedFirst => "İzlenmeyenler",
            LibrarySort::WatchedFirst => "İzlenenler",
            LibrarySort::ImdbDesc => "IMDb ↓",
            LibrarySort::YearDesc => "Yıl ↓",
            LibrarySort::TitleAsc => "A–Z",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            LibrarySort::LastWatchedDesc => "Last Watched",
            LibrarySort::AddedDesc => "Recently Added",
            LibrarySort::UnwatchedFirst => "Unwatched First",
            LibrarySort::WatchedFirst => "Watched First",
            LibrarySort::ImdbDesc => "IMDb ↓",
            LibrarySort::YearDesc => "Year ↓",
            LibrarySort::TitleAsc => "Title A–Z",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryCollection {
    pub id: String,
    pub name: String,
    pub created_at: DateTime<Utc>,
}

pub fn default_collections() -> Vec<LibraryCollection> {
    vec![
        LibraryCollection {
            id: "col-weekend".to_string(),
            name: "Hafta Sonu".to_string(),
            created_at: DateTime::from_timestamp(1, 0).unwrap_or_else(Utc::now),
        },
        LibraryCollection {
            id: "col-classics".to_string(),
            name: "Favori Klasikler".to_string(),
            created_at: DateTime::from_timestamp(2, 0).unwrap_or_else(Utc::now),
        },
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WatchHistoryEntry {
    pub id: String,
    pub media_type: String,
    pub title: String,
    pub poster: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub episode_title: Option<String>,
    pub position_sec: f64,
    pub duration_sec: f64,
    pub watched_at: DateTime<Utc>,
}

/// Snapshot of prior Continue Watching state captured by `LibraryStore::remove_from_continue_watching`
/// for exact 1-click Undo via `LibraryStore::restore_to_continue_watching`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemovedContinueSnapshot {
    pub resume_position_sec: f64,
    pub duration_sec: f64,
    pub status: Option<WatchStatus>,
    pub stremio_temp: bool,
    pub last_watched_at: Option<DateTime<Utc>>,
    pub hidden_from_continue_at: Option<DateTime<Utc>>,
    pub updated_at: DateTime<Utc>,
}

/// User-created timestamped scene bookmark ("Sahne İşareti") persisted on a `LibraryEntry`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SceneBookmark {
    pub id: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub position_sec: f64,
    pub label: String,
    pub created_at: DateTime<Utc>,
}

fn format_bookmark_fallback_label(position_sec: f64) -> String {
    let total = if position_sec.is_finite() {
        position_sec.max(0.0).round() as u64
    } else {
        0
    };
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("Sahne · {hours}:{mins:02}:{secs:02}")
    } else {
        format!("Sahne · {mins:02}:{secs:02}")
    }
}

fn sort_scene_bookmarks(bookmarks: &mut [SceneBookmark]) {
    bookmarks.sort_by(|a, b| {
        a.season
            .cmp(&b.season)
            .then_with(|| a.episode.cmp(&b.episode))
            .then_with(|| a.position_sec.total_cmp(&b.position_sec))
            .then_with(|| a.created_at.cmp(&b.created_at))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn trim_scene_bookmarks_to_cap(bookmarks: &mut Vec<SceneBookmark>) {
    while bookmarks.len() > MAX_SCENE_BOOKMARKS_PER_TITLE {
        if let Some((oldest_idx, _)) = bookmarks.iter().enumerate().min_by(|(_, a), (_, b)| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.season.cmp(&b.season))
                .then_with(|| a.episode.cmp(&b.episode))
                .then_with(|| a.position_sec.total_cmp(&b.position_sec))
        }) {
            bookmarks.remove(oldest_idx);
        } else {
            break;
        }
    }
    sort_scene_bookmarks(bookmarks);
}

fn merge_scene_bookmarks(existing: &mut Vec<SceneBookmark>, incoming: Vec<SceneBookmark>) {
    for mut bm in incoming {
        bm.season = bm.season.filter(|&s| s > 0);
        bm.episode = bm.episode.filter(|&e| e > 0);
        bm.position_sec = if bm.position_sec.is_finite() {
            bm.position_sec.max(0.0)
        } else {
            0.0
        };
        let clean_label: String = bm.label.trim().chars().take(80).collect();
        bm.label = if clean_label.is_empty() {
            format_bookmark_fallback_label(bm.position_sec)
        } else {
            clean_label
        };

        if let Some(cur) = existing.iter_mut().find(|cur| {
            cur.id == bm.id
                || (cur.season == bm.season
                    && cur.episode == bm.episode
                    && (cur.position_sec - bm.position_sec).abs()
                        <= SCENE_BOOKMARK_DEDUP_WINDOW_SEC)
        }) {
            if bm.created_at > cur.created_at {
                cur.position_sec = bm.position_sec;
                cur.label = bm.label;
                cur.created_at = bm.created_at;
            }
        } else {
            existing.push(bm);
        }
    }
    trim_scene_bookmarks_to_cap(existing);
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryEntry {
    pub id: String,
    pub media_type: String,
    pub title: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub year: Option<String>,
    pub imdb_rating: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub runtime_min: Option<u32>,
    pub status: Option<WatchStatus>,
    #[serde(default)]
    pub favorite: bool,
    pub rating: Option<u8>,
    #[serde(default)]
    pub collections: Vec<String>,
    pub last_episode: Option<String>,
    pub last_season: Option<u32>,
    pub last_episode_num: Option<u32>,
    #[serde(default)]
    pub resume_position_sec: f64,
    #[serde(default)]
    pub duration_sec: f64,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub in_stremio_library: bool,
    #[serde(default)]
    pub stremio_temp: bool,
    #[serde(default = "Utc::now")]
    pub added_at: DateTime<Utc>,
    #[serde(default)]
    pub last_watched_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub times_watched: u32,
    #[serde(default)]
    pub flagged_watched: bool,
    #[serde(default)]
    pub time_watched_ms: u64,
    #[serde(default)]
    pub overall_time_watched_ms: u64,
    #[serde(default)]
    pub stremio_watched_bitfield: Option<String>,
    #[serde(default)]
    pub stremio_video_id: Option<String>,
    #[serde(default)]
    pub stremio_poster_shape: Option<String>,
    #[serde(default)]
    pub stremio_no_notif: bool,
    #[serde(default)]
    pub synced_from_stremio: bool,
    #[serde(default)]
    pub watched_episodes: HashSet<String>,
    #[serde(default)]
    pub hidden_from_continue_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub bookmarks: Vec<SceneBookmark>,
}

impl LibraryEntry {
    pub fn progress_ratio(&self) -> f32 {
        if self.duration_sec > 1.0 && self.resume_position_sec > 0.0 {
            (self.resume_position_sec / self.duration_sec).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    pub fn is_watched(&self) -> bool {
        self.status == Some(WatchStatus::Completed)
            || self.flagged_watched
            || self.times_watched > 0
    }

    pub fn is_completed(&self) -> bool {
        self.status == Some(WatchStatus::Completed)
            || self.flagged_watched
            || (!self.media_type.eq_ignore_ascii_case("series") && self.times_watched > 0)
    }

    /// Returns whether a specific series episode `(season, episode)` has been watched:
    /// - Consults `watched_episodes` first when non-empty.
    /// - When `watched_episodes` is empty, falls back to the legacy `(last_season, last_episode_num)`
    ///   watermark ONLY for strictly earlier episodes OR a genuinely completed current episode
    ///   (`duration_sec > 30.0 && progress_ratio() >= 0.90`, `flagged_watched`, or `Completed`).
    pub fn is_episode_watched(&self, season: u32, episode: u32) -> bool {
        if season == 0 || episode == 0 {
            return false;
        }
        if !self.watched_episodes.is_empty() {
            return self.watched_episodes.contains(&episode_key(season, episode));
        }
        if let (Some(ls), Some(le)) = (self.last_season, self.last_episode_num) {
            if (season, episode) < (ls, le) {
                return true;
            }
            if (season, episode) == (ls, le) {
                return (self.duration_sec > 30.0 && self.progress_ratio() >= 0.90)
                    || self.flagged_watched
                    || self.status == Some(WatchStatus::Completed);
            }
            return false;
        }
        false
    }

    pub fn is_continue_watching(&self) -> bool {
        if self.status == Some(WatchStatus::Dropped) {
            return false;
        }
        if let Some(hidden_at) = self.hidden_from_continue_at {
            match self.last_watched_at {
                None => return false,
                Some(last_watched) if hidden_at >= last_watched => return false,
                Some(_) => {}
            }
        }
        let is_series = self.media_type.eq_ignore_ascii_case("series");
        if !is_series && (self.is_completed() || self.progress_ratio() >= 0.90) {
            return false;
        }
        self.status == Some(WatchStatus::Watching)
            || self.resume_position_sec > 5.0
            || (self.stremio_temp && self.last_watched_at.is_some() && !self.is_completed())
    }

    pub fn effective_last_watched(&self) -> DateTime<Utc> {
        self.last_watched_at.unwrap_or(self.updated_at)
    }

    pub fn has_local_only_metadata(&self) -> bool {
        self.favorite
            || self.rating.is_some()
            || !self.collections.is_empty()
            || !self.bookmarks.is_empty()
    }

    /// Converts this library entry into a lossless Stremio `datastorePut` `libraryItem` payload
    /// for Two-Way Cloud Sync (`removed = true` removes it from Stremio Cloud Library).
    pub fn to_cloud_put_item(&self, removed: bool) -> CloudLibraryPutItem {
        let is_series = self.media_type.eq_ignore_ascii_case("series");
        let video_id = self.stremio_video_id.clone().or_else(|| {
            if is_series {
                match (self.last_season, self.last_episode_num) {
                    (Some(s), Some(e)) if s > 0 && e > 0 => Some(format!("{}:{s}:{e}", self.id)),
                    _ => None,
                }
            } else if self.resume_position_sec > 0.0 || self.is_watched() {
                Some(self.id.clone())
            } else {
                None
            }
        });
        let time_offset = (self.resume_position_sec.max(0.0) * 1000.0).round() as u64;
        let duration = (self.duration_sec.max(0.0) * 1000.0).round() as u64;
        let flagged_watched = if self.flagged_watched || self.status == Some(WatchStatus::Completed)
        {
            1
        } else {
            0
        };
        let temp = if removed {
            self.stremio_temp
        } else {
            !self.in_stremio_library && self.stremio_temp
        };

        CloudLibraryPutItem {
            id: self.id.clone(),
            name: self.title.clone(),
            media_type: self.media_type.clone(),
            poster: self.poster.clone(),
            poster_shape: self
                .stremio_poster_shape
                .clone()
                .unwrap_or_else(|| "poster".to_string()),
            removed,
            temp,
            ctime: Some(self.added_at),
            mtime: Utc::now(),
            state: CloudLibraryPutState {
                last_watched: self.last_watched_at.or(Some(self.updated_at)),
                time_offset,
                duration,
                time_watched: self.time_watched_ms.max(time_offset),
                overall_time_watched: self.overall_time_watched_ms.max(time_offset),
                times_watched: self.times_watched,
                flagged_watched,
                video_id,
                watched: self.stremio_watched_bitfield.clone(),
                no_notif: self.stremio_no_notif,
            },
            behavior_hints: serde_json::Map::new(),
        }
    }

    fn is_empty_record(&self) -> bool {
        self.status.is_none()
            && !self.favorite
            && self.rating.is_none()
            && self.collections.is_empty()
            && self.resume_position_sec <= 0.0
            && !self.in_stremio_library
            && !self.stremio_temp
            && !self.flagged_watched
            && self.times_watched == 0
            && self.watched_episodes.is_empty()
            && self.hidden_from_continue_at.is_none()
            && self.bookmarks.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LibraryCounts {
    pub all: usize,
    pub stremio_library: usize,
    pub continue_watching: usize,
    pub watching: usize,
    pub completed: usize,
    pub planned: usize,
    pub dropped: usize,
    pub favorites: usize,
    pub history: usize,
    pub movies: usize,
    pub series: usize,
}

impl LibraryCounts {
    pub fn count_for_tab(&self, tab: LibraryFilterTab) -> usize {
        match tab {
            LibraryFilterTab::All => self.all,
            LibraryFilterTab::StremioLibrary => self.stremio_library,
            LibraryFilterTab::ContinueWatching => self.continue_watching,
            LibraryFilterTab::Watching => self.watching,
            LibraryFilterTab::Completed => self.completed,
            LibraryFilterTab::Planned => self.planned,
            LibraryFilterTab::Dropped => self.dropped,
            LibraryFilterTab::Favorites => self.favorites,
            LibraryFilterTab::History => self.history,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CloudSyncStats {
    pub total_received: usize,
    pub library_items: usize,
    pub continue_watching_items: usize,
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
}

impl CloudSyncStats {
    pub fn total_synced(&self) -> usize {
        self.added + self.updated
    }
}

impl fmt::Display for CloudSyncStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.total_synced())
    }
}

#[derive(Debug, Clone, Default)]
pub struct LibraryFilter {
    pub tab: LibraryFilterTab,
    pub collection_id: Option<String>,
    pub media_type: Option<String>,
    pub query: String,
    pub sort: LibrarySort,
}

// ============================================================================
// NORMALIZATION HELPERS
// ============================================================================

pub fn normalize_media_id(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let stripped = trimmed
        .strip_prefix("movie:")
        .or_else(|| trimmed.strip_prefix("series:"))
        .or_else(|| trimmed.strip_prefix("channel:"))
        .or_else(|| trimmed.strip_prefix("tv:"))
        .unwrap_or(trimmed);

    if let Some(base) = stripped.split(':').next() {
        if base.starts_with("tt") && base.len() >= 7 && base[2..].chars().all(|c| c.is_ascii_digit()) {
            return base.to_string();
        }
    }
    stripped.to_string()
}

fn fold_turkish_lower(s: &str) -> String {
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

fn extract_year_num(val: Option<&str>) -> u32 {
    let Some(s) = val else { return 0 };
    for chunk in s.split(|c: char| !c.is_ascii_digit()) {
        if chunk.len() == 4 {
            if let Ok(y) = chunk.parse::<u32>() {
                if (1900..=2100).contains(&y) {
                    return y;
                }
            }
        }
    }
    0
}

fn format_episode_tag(season: Option<u32>, episode: Option<u32>) -> Option<String> {
    match (season, episode) {
        (Some(s), Some(e)) if s > 0 && e > 0 => Some(format!("S{s} E{e}")),
        _ => None,
    }
}

fn clean_genres(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for g in raw {
        let trimmed = g.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn apply_missing_metadata(
    entry: &mut LibraryEntry,
    genres: &[String],
    runtime_min: Option<u32>,
    year: Option<&str>,
    imdb_rating: Option<&str>,
    poster: Option<&str>,
    background: Option<&str>,
) -> bool {
    let mut touched = false;
    if entry.genres.is_empty() && !genres.is_empty() {
        let cleaned = clean_genres(genres);
        if !cleaned.is_empty() {
            entry.genres = cleaned;
            touched = true;
        }
    }
    if entry.runtime_min.is_none() {
        if let Some(mins) = runtime_min.filter(|&m| m > 0) {
            entry.runtime_min = Some(mins);
            touched = true;
        }
    }
    if entry.year.is_none() {
        if let Some(y) = year.map(str::trim).filter(|s| !s.is_empty()) {
            entry.year = Some(y.to_string());
            touched = true;
        }
    }
    if entry.imdb_rating.is_none() {
        if let Some(r) = imdb_rating.map(str::trim).filter(|s| !s.is_empty()) {
            entry.imdb_rating = Some(r.to_string());
            touched = true;
        }
    }
    if entry.poster.is_none() {
        if let Some(p) = poster.map(str::trim).filter(|s| !s.is_empty()) {
            entry.poster = Some(p.to_string());
            touched = true;
        }
    }
    if entry.background.is_none() {
        if let Some(bg) = background.map(str::trim).filter(|s| !s.is_empty()) {
            entry.background = Some(bg.to_string());
            touched = true;
        }
    }
    touched
}

// ============================================================================
// PERSISTENT LIBRARY STORE
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: HashMap<String, LibraryEntry>,
    #[serde(default = "default_collections")]
    pub collections: Vec<LibraryCollection>,
    #[serde(default)]
    pub watch_history: Vec<WatchHistoryEntry>,
}

fn default_version() -> u32 {
    1
}

impl Default for LibraryStore {
    fn default() -> Self {
        Self {
            version: 1,
            entries: HashMap::new(),
            collections: default_collections(),
            watch_history: Vec::new(),
        }
    }
}

impl LibraryStore {
    pub fn load() -> Self {
        let primary = library_file_path();
        let mut fallbacks = vec![library_backup_file_path(), portable_latest_backup_path()];
        let mut newest_snapshots = list_portable_snapshots_ascending(&portable_snapshots_dir());
        newest_snapshots.reverse();
        fallbacks.extend(newest_snapshots);

        let (store, recovered_from) = Self::load_with_fallbacks(&primary, &fallbacks);
        if recovered_from.is_some() && !store.entries.is_empty() {
            let _ = store.save_atomic_to(&primary, None);
        }
        store
    }

    /// Loads the library from `primary` when valid, or transparently self-heals from the first
    /// valid fallback in `fallbacks` (supporting both raw `LibraryStore` JSON such as
    /// `library.bak.json` and redacted `AetherBackup` files such as `aether-backup-latest.json`
    /// and rolling daily snapshots).
    pub fn load_with_fallbacks(primary: &Path, fallbacks: &[PathBuf]) -> (Self, Option<PathBuf>) {
        if let Ok(raw) = fs::read_to_string(primary) {
            if let Some(store) = parse_library_store_str(&raw, false) {
                return (store, None);
            }
        }

        let mut empty_fallback: Option<(Self, PathBuf)> = None;
        for fb in fallbacks {
            let Ok(raw) = fs::read_to_string(fb) else {
                continue;
            };
            let Some(store) = parse_library_store_str(&raw, true) else {
                continue;
            };
            if !store.entries.is_empty() {
                return (store, Some(fb.clone()));
            }
            if empty_fallback.is_none() {
                empty_fallback = Some((store, fb.clone()));
            }
        }

        if let Some((store, fb)) = empty_fallback {
            return (store, Some(fb));
        }
        (Self::default(), None)
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<LibraryStore>(&raw) {
                Ok(mut store) => {
                    if store.collections.is_empty() {
                        store.collections = default_collections();
                    }
                    store
                }
                Err(_) => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_atomic_to(&library_file_path(), Some(&library_backup_file_path()))
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        self.save_atomic_to(path, None)
    }

    /// Crash-safe atomic JSON persistence with optional `.bak` rotation:
    /// 1. Serializes JSON.
    /// 2. Writes and `sync_all()`s `<path>.tmp`.
    /// 3. If `backup_path` is `Some(bak)` and `path` exists as valid non-empty `LibraryStore`
    ///    JSON, atomically copies `path` -> `bak` (protecting a non-empty `bak` from being
    ///    overwritten by corrupt or empty files).
    /// 4. Atomically renames `<path>.tmp` -> `path` (copy + remove fallback on Windows).
    pub fn save_atomic_to(&self, path: &Path, backup_path: Option<&Path>) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create library dir {}", parent.display())
                })?;
            }
        }

        let json = serde_json::to_string_pretty(self)?;
        let tmp_path = sibling_tmp_path(path);
        {
            let mut file = fs::File::create(&tmp_path)
                .with_context(|| format!("failed to create temp library {}", tmp_path.display()))?;
            file.write_all(json.as_bytes())
                .with_context(|| format!("failed to write temp library {}", tmp_path.display()))?;
            file.sync_all()
                .with_context(|| format!("failed to sync temp library {}", tmp_path.display()))?;
        }

        if let Some(bak) = backup_path {
            if path.is_file() {
                if let Ok(existing_raw) = fs::read_to_string(path) {
                    if let Some(existing_store) = parse_library_store_str(&existing_raw, false) {
                        let bak_has_entries = fs::read_to_string(bak)
                            .ok()
                            .and_then(|s| parse_library_store_str(&s, false))
                            .map(|b| !b.entries.is_empty())
                            .unwrap_or(false);
                        if !existing_store.entries.is_empty() || !bak_has_entries {
                            let _ = write_bytes_atomic(bak, existing_raw.as_bytes());
                        }
                    }
                }
            }
        }

        if let Err(rename_err) = fs::rename(&tmp_path, path) {
            if let Err(copy_err) = fs::copy(&tmp_path, path) {
                let _ = fs::remove_file(&tmp_path);
                return Err(anyhow!(
                    "failed to write library {} (rename: {rename_err}; copy: {copy_err})",
                    path.display()
                ));
            }
            let _ = fs::remove_file(&tmp_path);
        }

        Ok(())
    }

    /// Non-destructively merges an incoming backup `LibraryStore` into `self`:
    /// - Unions custom `LibraryCollection` entries (deduplicated by `id`).
    /// - Inserts missing entries cleanly without deleting existing local entries.
    /// - For colliding entries, retains newer timestamps, maximum watch counters/progress,
    ///   logical OR of watched/favorite/library flags, existing or incoming rating, union of
    ///   collections, and the richest `WatchStatus` (`Completed` > `Watching` > `Planned`).
    /// Returns the total number of entries added or merged from `incoming`.
    pub fn merge_from_backup(&mut self, incoming: LibraryStore) -> usize {
        for col in incoming.collections {
            if !self.collections.iter().any(|c| c.id == col.id) {
                self.collections.push(col);
            }
        }

        let mut merged_count = 0usize;
        for (raw_key, mut inc) in incoming.entries {
            let id = {
                let norm = normalize_media_id(&inc.id);
                if norm.is_empty() {
                    normalize_media_id(&raw_key)
                } else {
                    norm
                }
            };
            if id.is_empty() {
                continue;
            }
            inc.id = id.clone();

            if let Some(existing) = self.entries.get_mut(&id) {
                let local_hidden = existing.hidden_from_continue_at;
                let inc_hidden = inc.hidden_from_continue_at;
                let local_lw = existing.last_watched_at;
                let inc_lw = inc.last_watched_at;

                let merged_hidden_candidate = match (local_hidden, inc_hidden) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                let merged_lw = match (local_lw, inc_lw) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
                // Respect hidden_from_continue_at unless a watch timestamp is strictly newer!
                let active_hidden = merged_hidden_candidate.filter(|&h| match merged_lw {
                    Some(lw) => lw <= h,
                    None => true,
                });

                let inc_newer = inc.updated_at > existing.updated_at
                    || inc.effective_last_watched() > existing.effective_last_watched();

                existing.updated_at = existing.updated_at.max(inc.updated_at);
                existing.added_at = existing.added_at.min(inc.added_at);
                existing.last_watched_at = merged_lw;
                existing.hidden_from_continue_at = active_hidden;

                // Compare (season, episode) FIRST so merging an older episode's resume
                // position NEVER overwrites a newer episode's resume position!
                let cur_ep = match (existing.last_season, existing.last_episode_num) {
                    (Some(s), Some(e)) => Some((s, e)),
                    _ => None,
                };
                let inc_ep = match (inc.last_season, inc.last_episode_num) {
                    (Some(s), Some(e)) => Some((s, e)),
                    _ => None,
                };
                let inc_advances_ep = match (cur_ep, inc_ep) {
                    (None, Some(_)) => true,
                    (Some(c), Some(i)) if i > c => true,
                    _ => false,
                };
                let cur_ahead_ep = match (cur_ep, inc_ep) {
                    (Some(_), None) => true,
                    (Some(c), Some(i)) if c > i => true,
                    _ => false,
                };

                if active_hidden.is_some() {
                    if inc_advances_ep {
                        existing.last_season = inc.last_season;
                        existing.last_episode_num = inc.last_episode_num;
                        existing.last_episode = inc.last_episode.or_else(|| {
                            format_episode_tag(existing.last_season, existing.last_episode_num)
                        });
                        if inc.stremio_video_id.is_some() {
                            existing.stremio_video_id = inc.stremio_video_id;
                        }
                    } else if existing.stremio_video_id.is_none() && inc.stremio_video_id.is_some()
                    {
                        existing.stremio_video_id = inc.stremio_video_id;
                    }
                    existing.resume_position_sec = 0.0;
                    if inc.duration_sec.is_finite() {
                        existing.duration_sec = existing.duration_sec.max(inc.duration_sec);
                    }
                } else if inc_advances_ep {
                    existing.last_season = inc.last_season;
                    existing.last_episode_num = inc.last_episode_num;
                    existing.last_episode = inc.last_episode.or_else(|| {
                        format_episode_tag(existing.last_season, existing.last_episode_num)
                    });
                    if inc.resume_position_sec.is_finite() {
                        existing.resume_position_sec = inc.resume_position_sec;
                    }
                    if inc.duration_sec.is_finite() {
                        existing.duration_sec = inc.duration_sec;
                    }
                    if inc.stremio_video_id.is_some() {
                        existing.stremio_video_id = inc.stremio_video_id;
                    }
                } else if cur_ahead_ep {
                    if existing.stremio_video_id.is_none() && inc.stremio_video_id.is_some() {
                        existing.stremio_video_id = inc.stremio_video_id;
                    }
                } else {
                    if inc.resume_position_sec.is_finite() {
                        existing.resume_position_sec =
                            existing.resume_position_sec.max(inc.resume_position_sec);
                    }
                    if inc.duration_sec.is_finite() {
                        existing.duration_sec = existing.duration_sec.max(inc.duration_sec);
                    }
                    if inc_newer && inc.stremio_video_id.is_some() {
                        existing.stremio_video_id = inc.stremio_video_id;
                    } else if existing.stremio_video_id.is_none() && inc.stremio_video_id.is_some()
                    {
                        existing.stremio_video_id = inc.stremio_video_id;
                    }
                }

                existing.times_watched = existing.times_watched.max(inc.times_watched);
                existing.time_watched_ms = existing.time_watched_ms.max(inc.time_watched_ms);
                existing.overall_time_watched_ms = existing
                    .overall_time_watched_ms
                    .max(inc.overall_time_watched_ms);

                existing.flagged_watched |= inc.flagged_watched;
                existing.favorite |= inc.favorite;
                existing.in_stremio_library |= inc.in_stremio_library;
                existing.stremio_temp = active_hidden.is_none()
                    && !existing.in_stremio_library
                    && (existing.stremio_temp || inc.stremio_temp);
                existing.synced_from_stremio |= inc.synced_from_stremio;

                for ep_key in inc.watched_episodes {
                    existing.watched_episodes.insert(ep_key);
                }

                merge_scene_bookmarks(&mut existing.bookmarks, inc.bookmarks);

                if existing.rating.is_none() {
                    existing.rating = inc.rating;
                }

                for cid in inc.collections {
                    if !existing.collections.iter().any(|c| c == &cid) {
                        existing.collections.push(cid);
                    }
                }

                if active_hidden.is_some() {
                    if inc.status == Some(WatchStatus::Completed) {
                        existing.status = Some(WatchStatus::Completed);
                    } else if existing.status == Some(WatchStatus::Watching) {
                        existing.status = if existing.in_stremio_library {
                            Some(WatchStatus::Planned)
                        } else {
                            None
                        };
                    } else if inc.status != Some(WatchStatus::Watching)
                        && watch_status_richness(inc.status) > watch_status_richness(existing.status)
                    {
                        existing.status = inc.status;
                    }
                } else if watch_status_richness(inc.status) > watch_status_richness(existing.status)
                {
                    existing.status = inc.status;
                }

                if existing.title.trim().is_empty() || existing.title == existing.id {
                    if !inc.title.trim().is_empty() {
                        existing.title = inc.title;
                    }
                }
                apply_missing_metadata(
                    existing,
                    &inc.genres,
                    inc.runtime_min,
                    inc.year.as_deref(),
                    inc.imdb_rating.as_deref(),
                    inc.poster.as_deref(),
                    inc.background.as_deref(),
                );
                if existing.stremio_watched_bitfield.is_none()
                    && inc.stremio_watched_bitfield.is_some()
                {
                    existing.stremio_watched_bitfield = inc.stremio_watched_bitfield;
                }
                if existing.stremio_poster_shape.is_none() && inc.stremio_poster_shape.is_some() {
                    existing.stremio_poster_shape = inc.stremio_poster_shape;
                }
            } else {
                if !inc.bookmarks.is_empty() {
                    let raw = std::mem::take(&mut inc.bookmarks);
                    merge_scene_bookmarks(&mut inc.bookmarks, raw);
                }
                self.entries.insert(id, inc);
            }
            merged_count += 1;
        }

        if !incoming.watch_history.is_empty() {
            let mut merged_history: HashMap<(String, Option<u32>, Option<u32>), WatchHistoryEntry> =
                HashMap::with_capacity(self.watch_history.len() + incoming.watch_history.len());
            for mut h in self.watch_history.drain(..).chain(incoming.watch_history) {
                let norm_id = normalize_media_id(&h.id);
                if norm_id.is_empty() {
                    continue;
                }
                h.id = norm_id.clone();
                let key = (norm_id, h.season, h.episode);
                if let Some(cur) = merged_history.get_mut(&key) {
                    let h_is_newer = h.watched_at > cur.watched_at
                        || (h.watched_at == cur.watched_at && h.position_sec > cur.position_sec);
                    if h_is_newer {
                        if h.episode_title.is_none() {
                            h.episode_title = cur.episode_title.clone();
                        }
                        if h.poster.is_none() {
                            h.poster = cur.poster.clone();
                        }
                        *cur = h;
                    } else {
                        if cur.episode_title.is_none() && h.episode_title.is_some() {
                            cur.episode_title = h.episode_title;
                        }
                        if cur.poster.is_none() && h.poster.is_some() {
                            cur.poster = h.poster;
                        }
                    }
                } else {
                    merged_history.insert(key, h);
                }
            }
            let mut combined: Vec<WatchHistoryEntry> = merged_history.into_values().collect();
            combined.sort_by(|a, b| {
                b.watched_at
                    .cmp(&a.watched_at)
                    .then_with(|| a.id.cmp(&b.id))
                    .then_with(|| a.season.cmp(&b.season))
                    .then_with(|| a.episode.cmp(&b.episode))
            });
            combined.truncate(MAX_WATCH_HISTORY);
            self.watch_history = combined;
        }

        merged_count
    }

    pub fn get(&self, raw_id: &str) -> Option<&LibraryEntry> {
        let id = normalize_media_id(raw_id);
        self.entries.get(&id)
    }

    pub fn remove_entry(&mut self, raw_id: &str) -> bool {
        let id = normalize_media_id(raw_id);
        self.entries.remove(&id).is_some()
    }

    fn ensure_entry_mut(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        background: Option<String>,
        year: Option<String>,
        imdb_rating: Option<String>,
    ) -> Option<&mut LibraryEntry> {
        let id = normalize_media_id(raw_id);
        if id.is_empty() {
            return None;
        }
        let now = Utc::now();
        let entry = self.entries.entry(id.clone()).or_insert_with(|| LibraryEntry {
            id: id.clone(),
            media_type: if media_type.is_empty() {
                "movie".to_string()
            } else {
                media_type.to_ascii_lowercase()
            },
            title: title.trim().to_string(),
            poster: poster.clone().or_else(|| metahub_poster_url(&id)),
            background: background.clone().or_else(|| metahub_background_url(&id)),
            year: year.clone(),
            imdb_rating: imdb_rating.clone(),
            genres: Vec::new(),
            runtime_min: None,
            status: None,
            favorite: false,
            rating: None,
            collections: Vec::new(),
            last_episode: None,
            last_season: None,
            last_episode_num: None,
            resume_position_sec: 0.0,
            duration_sec: 0.0,
            updated_at: now,
            in_stremio_library: false,
            stremio_temp: false,
            added_at: now,
            last_watched_at: None,
            times_watched: 0,
            flagged_watched: false,
            time_watched_ms: 0,
            overall_time_watched_ms: 0,
            stremio_watched_bitfield: None,
            stremio_video_id: None,
            stremio_poster_shape: None,
            stremio_no_notif: false,
            synced_from_stremio: false,
            watched_episodes: HashSet::new(),
            hidden_from_continue_at: None,
            bookmarks: Vec::new(),
        });

        if !title.trim().is_empty() {
            entry.title = title.trim().to_string();
        }
        if !media_type.trim().is_empty() {
            entry.media_type = media_type.trim().to_ascii_lowercase();
        }
        if poster.is_some() {
            entry.poster = poster;
        }
        if background.is_some() {
            entry.background = background;
        } else if entry.background.is_none() {
            entry.background = metahub_background_url(&id);
        }
        if year.is_some() {
            entry.year = year;
        }
        if imdb_rating.is_some() {
            entry.imdb_rating = imdb_rating;
        }
        Some(entry)
    }

    pub fn set_status(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        background: Option<String>,
        year: Option<String>,
        imdb_rating: Option<String>,
        status: Option<WatchStatus>,
    ) -> Option<LibraryEntry> {
        let id = normalize_media_id(raw_id);
        if id.is_empty() {
            return None;
        }
        if status.is_none() {
            if let Some(existing) = self.entries.get_mut(&id) {
                existing.status = None;
                existing.in_stremio_library = false;
                existing.updated_at = Utc::now();
                if existing.is_empty_record() {
                    self.entries.remove(&id);
                    return None;
                }
                return Some(existing.clone());
            }
            return None;
        }

        let entry = self.ensure_entry_mut(
            &id,
            media_type,
            title,
            poster,
            background,
            year,
            imdb_rating,
        )?;
        entry.status = status;
        entry.in_stremio_library = true;
        entry.stremio_temp = false;
        if status == Some(WatchStatus::Completed) {
            entry.flagged_watched = true;
            if entry.times_watched == 0 {
                entry.times_watched = 1;
            }
        } else if matches!(status, Some(WatchStatus::Planned) | Some(WatchStatus::Watching)) {
            entry.flagged_watched = false;
        }
        entry.updated_at = Utc::now();
        Some(entry.clone())
    }

    /// Explicitly adds or removes an item from the user's Stremio Library (`in_stremio_library`),
    /// returning the updated entry so callers can push `entry.to_cloud_put_item(!in_library)`
    /// via Two-Way Sync (`datastorePut`).
    #[allow(clippy::too_many_arguments)]
    pub fn set_in_stremio_library(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        background: Option<String>,
        year: Option<String>,
        imdb_rating: Option<String>,
        in_library: bool,
    ) -> Option<LibraryEntry> {
        let id = normalize_media_id(raw_id);
        if id.is_empty() {
            return None;
        }
        if !in_library {
            if let Some(existing) = self.entries.get_mut(&id) {
                existing.in_stremio_library = false;
                if existing.status == Some(WatchStatus::Planned)
                    && existing.resume_position_sec < 1.0
                    && existing.watched_episodes.is_empty()
                {
                    existing.status = None;
                }
                existing.updated_at = Utc::now();
                let snapshot = existing.clone();
                if existing.is_empty_record() {
                    self.entries.remove(&id);
                }
                return Some(snapshot);
            }
            return None;
        }
        let entry = self.ensure_entry_mut(
            &id,
            media_type,
            title,
            poster,
            background,
            year,
            imdb_rating,
        )?;
        entry.in_stremio_library = true;
        entry.stremio_temp = false;
        if entry.status.is_none() {
            entry.status = Some(WatchStatus::Planned);
        }
        entry.updated_at = Utc::now();
        Some(entry.clone())
    }

    pub fn set_status_from_summary(
        &mut self,
        meta: &MetaSummary,
        status: Option<WatchStatus>,
    ) -> Option<LibraryEntry> {
        let updated = self.set_status(
            &meta.id,
            &meta.media_type,
            &meta.name,
            meta.poster.clone(),
            meta.background.clone(),
            meta.release_info.clone(),
            meta.imdb_rating.clone(),
            status,
        )?;
        let id = normalize_media_id(&meta.id);
        if let Some(entry) = self.entries.get_mut(&id) {
            let runtime_min = parse_runtime_minutes(meta.runtime.as_deref());
            apply_missing_metadata(
                entry,
                &meta.genres,
                runtime_min,
                meta.release_info.as_deref(),
                meta.imdb_rating.as_deref(),
                meta.poster.as_deref(),
                meta.background.as_deref(),
            );
            return Some(entry.clone());
        }
        Some(updated)
    }

    /// Upserts missing genre/runtime/media metadata onto an existing library entry from a `MetaSummary`
    /// without altering watch status, ratings, collections, or timestamps.
    pub fn upsert_metadata_from_summary(&mut self, meta: &MetaSummary) -> bool {
        let id = normalize_media_id(&meta.id);
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        let runtime_min = parse_runtime_minutes(meta.runtime.as_deref());
        apply_missing_metadata(
            entry,
            &meta.genres,
            runtime_min,
            meta.release_info.as_deref(),
            meta.imdb_rating.as_deref(),
            meta.poster.as_deref(),
            meta.background.as_deref(),
        )
    }

    /// Upserts missing genre/runtime/media metadata onto an existing library entry from a `MetaDetail`
    /// without altering watch status, ratings, collections, or timestamps.
    pub fn upsert_metadata_from_detail(&mut self, detail: &MetaDetail) -> bool {
        let id = normalize_media_id(&detail.id);
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        let runtime_min = parse_runtime_minutes(detail.runtime.as_deref());
        let year = detail.year.as_deref().or(detail.release_info.as_deref());
        apply_missing_metadata(
            entry,
            &detail.genres,
            runtime_min,
            year,
            detail.imdb_rating.as_deref(),
            detail.poster.as_deref(),
            detail.background.as_deref(),
        )
    }

    pub fn toggle_favorite(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        background: Option<String>,
    ) -> Option<LibraryEntry> {
        let id = normalize_media_id(raw_id);
        let entry = self.ensure_entry_mut(&id, media_type, title, poster, background, None, None)?;
        entry.favorite = !entry.favorite;
        entry.updated_at = Utc::now();
        if entry.is_empty_record() {
            self.entries.remove(&id);
            None
        } else {
            Some(entry.clone())
        }
    }

    pub fn set_rating(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        rating: Option<u8>,
    ) -> Option<LibraryEntry> {
        let id = normalize_media_id(raw_id);
        let clean = rating.filter(|r| *r > 0).map(|r| r.clamp(1, 10));
        if clean.is_none() {
            if let Some(existing) = self.entries.get_mut(&id) {
                existing.rating = None;
                existing.updated_at = Utc::now();
                if existing.is_empty_record() {
                    self.entries.remove(&id);
                    return None;
                }
                return Some(existing.clone());
            }
            return None;
        }
        let entry = self.ensure_entry_mut(&id, media_type, title, None, None, None, None)?;
        entry.rating = clean;
        entry.updated_at = Utc::now();
        Some(entry.clone())
    }

    /// Tracks playback progress: marks title as `Watching`, records episode, Stremio `video_id`,
    /// `last_watched_at`, & resume seconds, and auto-promotes movies to `Completed` once >= 90% watched!
    pub fn update_playback_progress(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        background: Option<String>,
        season: Option<u32>,
        episode: Option<u32>,
        position_sec: f64,
        duration_sec: f64,
    ) -> Option<LibraryEntry> {
        let id = normalize_media_id(raw_id);
        let parsed_from_raw = parse_stremio_video_id(raw_id);
        let eff_season = season.or_else(|| parsed_from_raw.map(|(s, _)| s));
        let eff_episode = episode.or_else(|| parsed_from_raw.map(|(_, e)| e));
        let existed_same_target = self.entries.get(&id).is_some_and(|existing| {
            existing.last_season == eff_season && existing.last_episode_num == eff_episode
        });
        let entry = self.ensure_entry_mut(&id, media_type, title, poster, background, None, None)?;
        let fresh_playback = position_sec.is_finite() && position_sec >= 5.0;
        if fresh_playback {
            entry.hidden_from_continue_at = None;
        }
        let still_hidden = entry.hidden_from_continue_at.is_some();
        if let Some(tag) = format_episode_tag(eff_season, eff_episode) {
            entry.last_episode = Some(tag);
            entry.last_season = eff_season;
            entry.last_episode_num = eff_episode;
            if let (Some(s), Some(e)) = (eff_season, eff_episode) {
                entry.stremio_video_id = Some(format!("{id}:{s}:{e}"));
            }
        } else if !entry.media_type.eq_ignore_ascii_case("series") {
            entry.stremio_video_id = Some(id.clone());
        }
        let is_pre_connect_probe = (!position_sec.is_finite() || position_sec <= 0.5)
            && (!duration_sec.is_finite() || duration_sec <= 0.5);
        let preserve_existing_resume = existed_same_target
            && is_pre_connect_probe
            && entry.resume_position_sec > 2.0
            && entry.duration_sec > 30.0;
        if !preserve_existing_resume && !still_hidden {
            if position_sec.is_finite() && position_sec >= 0.0 {
                let pos_ms = (position_sec * 1000.0).round() as u64;
                entry.resume_position_sec = position_sec;
                entry.time_watched_ms = entry.time_watched_ms.max(pos_ms);
                entry.overall_time_watched_ms = entry.overall_time_watched_ms.max(pos_ms);
            }
            if duration_sec.is_finite() && duration_sec > 0.0 {
                entry.duration_sec = duration_sec;
            }
            if let (Some(s), Some(e)) = (eff_season, eff_episode) {
                if s > 0
                    && e > 0
                    && entry.duration_sec > 30.0
                    && (entry.resume_position_sec / entry.duration_sec) >= 0.90
                {
                    entry.watched_episodes.insert(episode_key(s, e));
                }
            }
        }
        let now = Utc::now();
        if !still_hidden {
            let ratio = entry.progress_ratio();
            if entry.media_type == "movie" && ratio >= 0.90 {
                entry.status = Some(WatchStatus::Completed);
                entry.flagged_watched = true;
                if entry.times_watched == 0 {
                    entry.times_watched = 1;
                }
            } else if entry.status.is_none() || entry.status == Some(WatchStatus::Planned) {
                entry.status = Some(WatchStatus::Watching);
            }
            if !entry.in_stremio_library {
                entry.stremio_temp = true;
            }
            entry.last_watched_at = Some(now);
        }
        entry.updated_at = now;
        let snapshot = entry.clone();

        if !preserve_existing_resume && position_sec.is_finite() && position_sec >= 15.0 {
            self.record_watch_history_entry(WatchHistoryEntry {
                id: snapshot.id.clone(),
                media_type: snapshot.media_type.clone(),
                title: snapshot.title.clone(),
                poster: snapshot.poster.clone(),
                season: eff_season,
                episode: eff_episode,
                episode_title: None,
                position_sec,
                duration_sec: snapshot.duration_sec,
                watched_at: now,
            });
        }

        Some(snapshot)
    }

    /// Netflix-style "Devam Et'ten Kaldır": hides the title from Continue Watching, zeroes
    /// `resume_position_sec`, clears `stremio_temp`, and demotes `Watching` -> `Planned`
    /// (if `in_stremio_library`) or `None`, while preserving `in_stremio_library`, `favorite`,
    /// `rating`, `collections`, `watched_episodes`, and `bookmarks`.
    /// Returns a `RemovedContinueSnapshot` for exact 1-click Undo.
    pub fn remove_from_continue_watching(&mut self, id: &str) -> Option<RemovedContinueSnapshot> {
        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() {
            return None;
        }
        let entry = self.entries.get_mut(&norm_id)?;
        let snapshot = RemovedContinueSnapshot {
            resume_position_sec: entry.resume_position_sec,
            duration_sec: entry.duration_sec,
            status: entry.status,
            stremio_temp: entry.stremio_temp,
            last_watched_at: entry.last_watched_at,
            hidden_from_continue_at: entry.hidden_from_continue_at,
            updated_at: entry.updated_at,
        };

        let now = Utc::now();
        let hide_ts = now.max(entry.effective_last_watched());
        entry.hidden_from_continue_at = Some(hide_ts);
        entry.resume_position_sec = 0.0;
        entry.stremio_temp = false;
        if entry.status == Some(WatchStatus::Watching) {
            entry.status = if entry.in_stremio_library {
                Some(WatchStatus::Planned)
            } else {
                None
            };
        }
        entry.updated_at = now;
        Some(snapshot)
    }

    /// Exact 1-click Undo for `remove_from_continue_watching`.
    pub fn restore_to_continue_watching(
        &mut self,
        id: &str,
        snap: RemovedContinueSnapshot,
    ) -> bool {
        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() {
            return false;
        }
        let Some(entry) = self.entries.get_mut(&norm_id) else {
            return false;
        };
        entry.resume_position_sec = snap.resume_position_sec;
        entry.duration_sec = snap.duration_sec;
        entry.status = snap.status;
        entry.stremio_temp = snap.stremio_temp;
        entry.last_watched_at = snap.last_watched_at;
        entry.hidden_from_continue_at = snap.hidden_from_continue_at;
        entry.updated_at = snap.updated_at;
        true
    }

    /// Adds or updates a scene bookmark ("Sahne İşareti") on the entry for `id`:
    /// - Deduplicates within `±3.0s` on the same `(season, episode)`.
    /// - Caps at `MAX_SCENE_BOOKMARKS_PER_TITLE = 20` per title (evicting the oldest `created_at`).
    /// - Keeps `LibraryEntry::bookmarks` sorted ascending by `(season, episode, position_sec)`.
    #[allow(clippy::too_many_arguments)]
    pub fn add_scene_bookmark(
        &mut self,
        id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        season: Option<u32>,
        episode: Option<u32>,
        position_sec: f64,
        label: String,
    ) -> SceneBookmark {
        let norm_season = season.filter(|&s| s > 0);
        let norm_episode = episode.filter(|&e| e > 0);
        let pos = if position_sec.is_finite() {
            position_sec.max(0.0)
        } else {
            0.0
        };
        let clean_label: String = label.trim().chars().take(80).collect();
        let final_label = if clean_label.is_empty() {
            format_bookmark_fallback_label(pos)
        } else {
            clean_label
        };
        let now = Utc::now();
        let created = SceneBookmark {
            id: uuid::Uuid::new_v4().to_string(),
            season: norm_season,
            episode: norm_episode,
            position_sec: pos,
            label: final_label.clone(),
            created_at: now,
        };

        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() {
            return created;
        }
        let Some(entry) =
            self.ensure_entry_mut(&norm_id, media_type, title, poster, None, None, None)
        else {
            return created;
        };

        let stored = if let Some(existing) = entry.bookmarks.iter_mut().find(|b| {
            b.season == norm_season
                && b.episode == norm_episode
                && (b.position_sec - pos).abs() <= SCENE_BOOKMARK_DEDUP_WINDOW_SEC
        }) {
            existing.position_sec = pos;
            existing.label = final_label;
            existing.created_at = now;
            existing.clone()
        } else {
            if entry.bookmarks.len() >= MAX_SCENE_BOOKMARKS_PER_TITLE {
                if let Some((oldest_idx, _)) =
                    entry.bookmarks.iter().enumerate().min_by(|(_, a), (_, b)| {
                        a.created_at
                            .cmp(&b.created_at)
                            .then_with(|| a.season.cmp(&b.season))
                            .then_with(|| a.episode.cmp(&b.episode))
                            .then_with(|| a.position_sec.total_cmp(&b.position_sec))
                    })
                {
                    entry.bookmarks.remove(oldest_idx);
                }
            }
            entry.bookmarks.push(created.clone());
            created
        };

        sort_scene_bookmarks(&mut entry.bookmarks);
        entry.updated_at = now;
        stored
    }

    /// Removes a single scene bookmark by `bookmark_id` from `id`, cleaning up an otherwise empty record.
    pub fn remove_scene_bookmark(&mut self, id: &str, bookmark_id: &str) -> bool {
        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() || bookmark_id.trim().is_empty() {
            return false;
        }
        let Some(entry) = self.entries.get_mut(&norm_id) else {
            return false;
        };
        let before = entry.bookmarks.len();
        entry.bookmarks.retain(|b| b.id != bookmark_id);
        if entry.bookmarks.len() == before {
            return false;
        }
        entry.updated_at = Utc::now();
        if entry.is_empty_record() {
            self.entries.remove(&norm_id);
        }
        true
    }

    /// Returns all scene bookmarks for `(id, season, episode)` sorted ascending by `position_sec`.
    pub fn bookmarks_for_video(
        &self,
        id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Vec<SceneBookmark> {
        let Some(entry) = self.get(id) else {
            return Vec::new();
        };
        let norm_season = season.filter(|&s| s > 0);
        let norm_episode = episode.filter(|&e| e > 0);
        let mut out: Vec<SceneBookmark> = entry
            .bookmarks
            .iter()
            .filter(|b| b.season == norm_season && b.episode == norm_episode)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.position_sec
                .total_cmp(&b.position_sec)
                .then_with(|| a.created_at.cmp(&b.created_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        out
    }

    pub fn is_episode_watched(&self, id: &str, season: u32, episode: u32) -> bool {
        self.get(id)
            .map(|e| e.is_episode_watched(season, episode))
            .unwrap_or(false)
    }

    /// Toggles per-episode watched state for `(season, episode)` and returns the new watched state.
    pub fn toggle_episode_watched(
        &mut self,
        id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        season: u32,
        episode: u32,
    ) -> bool {
        if season == 0 || episode == 0 {
            return false;
        }
        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() {
            return false;
        }
        let currently_watched = self.is_episode_watched(&norm_id, season, episode);
        let key = episode_key(season, episode);

        if !currently_watched {
            let Some(entry) =
                self.ensure_entry_mut(&norm_id, media_type, title, poster, None, None, None)
            else {
                return false;
            };
            if entry.watched_episodes.is_empty() {
                if let (Some(ls), Some(le)) = (entry.last_season, entry.last_episode_num) {
                    if ls == season {
                        for prev in 1..le {
                            entry.watched_episodes.insert(episode_key(ls, prev));
                        }
                        if (entry.duration_sec > 30.0 && entry.progress_ratio() >= 0.90)
                            || entry.flagged_watched
                            || entry.status == Some(WatchStatus::Completed)
                        {
                            entry.watched_episodes.insert(episode_key(ls, le));
                        }
                    }
                }
            }
            entry.watched_episodes.insert(key);
            if entry.status.is_none() || entry.status == Some(WatchStatus::Planned) {
                entry.status = Some(WatchStatus::Watching);
            }
            entry.updated_at = Utc::now();
            return true;
        }

        if let Some(entry) = self.entries.get_mut(&norm_id) {
            if entry.watched_episodes.is_empty() {
                if let (Some(ls), Some(le)) = (entry.last_season, entry.last_episode_num) {
                    if ls == season && episode < le {
                        for prev in 1..le {
                            if prev != episode {
                                entry.watched_episodes.insert(episode_key(ls, prev));
                            }
                        }
                        if (entry.duration_sec > 30.0 && entry.progress_ratio() >= 0.90)
                            || entry.flagged_watched
                            || entry.status == Some(WatchStatus::Completed)
                        {
                            entry.watched_episodes.insert(episode_key(ls, le));
                        }
                    }
                }
            }
            entry.watched_episodes.remove(&key);
            if entry.is_episode_watched(season, episode) {
                if entry.last_season == Some(season) && entry.last_episode_num == Some(episode) {
                    entry.resume_position_sec = 0.0;
                    entry.flagged_watched = false;
                    if entry.status == Some(WatchStatus::Completed) {
                        entry.status = Some(WatchStatus::Watching);
                    }
                } else {
                    entry.last_season = None;
                    entry.last_episode_num = None;
                    entry.last_episode = None;
                }
            }
            entry.updated_at = Utc::now();
            if entry.is_empty_record() {
                self.entries.remove(&norm_id);
            }
        }
        false
    }

    /// Marks every episode in `episodes` for `season` as watched or unwatched in one operation.
    #[allow(clippy::too_many_arguments)]
    pub fn set_season_watched(
        &mut self,
        id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        season: u32,
        episodes: &[u32],
        watched: bool,
    ) {
        if season == 0 || episodes.is_empty() {
            return;
        }
        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() {
            return;
        }
        if watched {
            let Some(entry) =
                self.ensure_entry_mut(&norm_id, media_type, title, poster, None, None, None)
            else {
                return;
            };
            let mut inserted_any = false;
            for &ep in episodes {
                if ep > 0 {
                    entry.watched_episodes.insert(episode_key(season, ep));
                    inserted_any = true;
                }
            }
            if inserted_any {
                if entry.status.is_none() || entry.status == Some(WatchStatus::Planned) {
                    entry.status = Some(WatchStatus::Watching);
                }
                entry.updated_at = Utc::now();
            }
            return;
        }

        if let Some(entry) = self.entries.get_mut(&norm_id) {
            for &ep in episodes {
                if ep > 0 {
                    entry.watched_episodes.remove(&episode_key(season, ep));
                }
            }
            if entry.watched_episodes.is_empty() {
                if let (Some(ls), Some(le)) = (entry.last_season, entry.last_episode_num) {
                    let touches_current = ls == season && episodes.contains(&le);
                    let touches_earlier = episodes
                        .iter()
                        .copied()
                        .any(|ep| ep > 0 && (season, ep) < (ls, le));
                    if touches_current {
                        entry.resume_position_sec = 0.0;
                        entry.flagged_watched = false;
                        if entry.status == Some(WatchStatus::Completed) {
                            entry.status = Some(WatchStatus::Watching);
                        }
                    }
                    if touches_earlier {
                        entry.last_season = None;
                        entry.last_episode_num = None;
                        entry.last_episode = None;
                    }
                }
            }
            entry.updated_at = Utc::now();
            if entry.is_empty_record() {
                self.entries.remove(&norm_id);
            }
        }
    }

    pub fn is_season_all_watched(&self, id: &str, season: u32, episodes: &[u32]) -> bool {
        if season == 0 || episodes.is_empty() {
            return false;
        }
        let Some(entry) = self.get(id) else {
            return false;
        };
        let mut saw_valid = false;
        for &ep in episodes {
            if ep == 0 {
                continue;
            }
            saw_valid = true;
            if !entry.is_episode_watched(season, ep) {
                return false;
            }
        }
        saw_valid
    }

    /// Inserts or updates a chronological watch history entry (deduped by `(id, season, episode)`,
    /// newest-first, capped at `MAX_WATCH_HISTORY = 200`).
    pub fn record_watch_history_entry(&mut self, mut entry: WatchHistoryEntry) {
        let norm_id = normalize_media_id(&entry.id);
        if norm_id.is_empty() {
            return;
        }
        entry.id = norm_id.clone();

        let mut preserved_ep_title = None;
        let mut preserved_poster = None;
        self.watch_history.retain(|existing| {
            let same = normalize_media_id(&existing.id) == norm_id
                && existing.season == entry.season
                && existing.episode == entry.episode;
            if same {
                if preserved_ep_title.is_none() {
                    preserved_ep_title = existing.episode_title.clone();
                }
                if preserved_poster.is_none() {
                    preserved_poster = existing.poster.clone();
                }
            }
            !same
        });
        if entry.episode_title.is_none() {
            entry.episode_title = preserved_ep_title;
        }
        if entry.poster.is_none() {
            entry.poster = preserved_poster;
        }

        let needs_sort = self
            .watch_history
            .first()
            .is_some_and(|head| entry.watched_at < head.watched_at);
        self.watch_history.insert(0, entry);
        if needs_sort {
            self.watch_history.sort_by(|a, b| {
                b.watched_at
                    .cmp(&a.watched_at)
                    .then_with(|| a.id.cmp(&b.id))
                    .then_with(|| a.season.cmp(&b.season))
                    .then_with(|| a.episode.cmp(&b.episode))
            });
        }
        self.watch_history.truncate(MAX_WATCH_HISTORY);
    }

    pub fn remove_watch_history_entry(
        &mut self,
        id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) {
        let norm_id = normalize_media_id(id);
        if norm_id.is_empty() {
            return;
        }
        self.watch_history.retain(|h| {
            !(normalize_media_id(&h.id) == norm_id && h.season == season && h.episode == episode)
        });
    }

    pub fn clear_watch_history(&mut self) {
        self.watch_history.clear();
    }

    pub fn create_collection(&mut self, name: &str) -> Option<LibraryCollection> {
        let clean: String = name.trim().chars().take(48).collect();
        if clean.is_empty() {
            return None;
        }
        let folded = fold_turkish_lower(&clean);
        if let Some(existing) = self
            .collections
            .iter()
            .find(|c| fold_turkish_lower(&c.name) == folded)
        {
            return Some(existing.clone());
        }
        let slug: String = folded
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let slug = slug.trim_matches('-');
        let base_slug = if slug.is_empty() { "list" } else { slug };
        let mut col_id = format!("col-{base_slug}");
        let mut suffix = 2u32;
        while self.collections.iter().any(|c| c.id == col_id) {
            col_id = format!("col-{base_slug}-{suffix}");
            suffix += 1;
        }
        let col = LibraryCollection {
            id: col_id,
            name: clean,
            created_at: Utc::now(),
        };
        self.collections.push(col.clone());
        Some(col)
    }

    pub fn delete_collection(&mut self, col_id: &str) -> bool {
        let before = self.collections.len();
        self.collections.retain(|c| c.id != col_id);
        if self.collections.len() == before {
            return false;
        }
        let mut to_remove = Vec::new();
        for (id, entry) in &mut self.entries {
            entry.collections.retain(|c| c != col_id);
            if entry.is_empty_record() {
                to_remove.push(id.clone());
            }
        }
        for id in to_remove {
            self.entries.remove(&id);
        }
        true
    }

    pub fn toggle_collection(
        &mut self,
        raw_id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        col_id: &str,
    ) -> Option<LibraryEntry> {
        let id = normalize_media_id(raw_id);
        if id.is_empty() || col_id.trim().is_empty() {
            return None;
        }
        let entry = self.ensure_entry_mut(&id, media_type, title, poster, None, None, None)?;
        if let Some(pos) = entry.collections.iter().position(|c| c == col_id) {
            entry.collections.remove(pos);
        } else {
            entry.collections.push(col_id.to_string());
        }
        entry.updated_at = Utc::now();
        if entry.is_empty_record() {
            self.entries.remove(&id);
            None
        } else {
            Some(entry.clone())
        }
    }

    pub fn counts(&self) -> LibraryCounts {
        let mut counts = LibraryCounts {
            all: self.entries.len(),
            history: self.watch_history.len(),
            ..Default::default()
        };
        for e in self.entries.values() {
            if e.in_stremio_library {
                counts.stremio_library += 1;
            }
            if e.is_continue_watching() {
                counts.continue_watching += 1;
            }
            match e.status {
                Some(WatchStatus::Watching) => counts.watching += 1,
                Some(WatchStatus::Completed) => counts.completed += 1,
                Some(WatchStatus::Planned) => counts.planned += 1,
                Some(WatchStatus::Dropped) => counts.dropped += 1,
                None => {}
            }
            if e.favorite {
                counts.favorites += 1;
            }
            if e.media_type.eq_ignore_ascii_case("series") {
                counts.series += 1;
            } else {
                counts.movies += 1;
            }
        }
        counts
    }

    pub fn list(&self, filter: &LibraryFilter) -> Vec<LibraryEntry> {
        let history_ids: Option<HashSet<String>> = if filter.tab == LibraryFilterTab::History {
            Some(
                self.watch_history
                    .iter()
                    .map(|h| normalize_media_id(&h.id))
                    .collect(),
            )
        } else {
            None
        };
        let mut items: Vec<LibraryEntry> = self
            .entries
            .values()
            .filter(|e| match filter.tab {
                LibraryFilterTab::All => true,
                LibraryFilterTab::StremioLibrary => e.in_stremio_library,
                LibraryFilterTab::ContinueWatching => e.is_continue_watching(),
                LibraryFilterTab::Watching => e.status == Some(WatchStatus::Watching),
                LibraryFilterTab::Completed => e.status == Some(WatchStatus::Completed),
                LibraryFilterTab::Planned => e.status == Some(WatchStatus::Planned),
                LibraryFilterTab::Dropped => e.status == Some(WatchStatus::Dropped),
                LibraryFilterTab::Favorites => e.favorite,
                LibraryFilterTab::History => history_ids
                    .as_ref()
                    .is_some_and(|set| set.contains(&e.id)),
            })
            .filter(|e| {
                filter
                    .collection_id
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|cid| e.collections.iter().any(|c| c == cid))
                    .unwrap_or(true)
            })
            .filter(|e| {
                filter
                    .media_type
                    .as_deref()
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
                    .map(|mt| e.media_type.eq_ignore_ascii_case(mt))
                    .unwrap_or(true)
            })
            .filter(|e| {
                let q = fold_turkish_lower(filter.query.trim());
                if q.is_empty() {
                    return true;
                }
                let hay = fold_turkish_lower(&format!(
                    "{} {} {} {}",
                    e.title,
                    e.id,
                    e.year.as_deref().unwrap_or(""),
                    e.last_episode.as_deref().unwrap_or("")
                ));
                hay.contains(&q)
            })
            .cloned()
            .collect();

        match filter.sort {
            LibrarySort::LastWatchedDesc => {
                items.sort_by(|a, b| {
                    b.effective_last_watched()
                        .cmp(&a.effective_last_watched())
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
            }
            LibrarySort::AddedDesc => {
                items.sort_by(|a, b| {
                    b.added_at
                        .cmp(&a.added_at)
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
            }
            LibrarySort::UnwatchedFirst => {
                items.sort_by(|a, b| {
                    a.is_watched()
                        .cmp(&b.is_watched())
                        .then_with(|| b.added_at.cmp(&a.added_at))
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
            }
            LibrarySort::WatchedFirst => {
                items.sort_by(|a, b| {
                    b.is_watched()
                        .cmp(&a.is_watched())
                        .then_with(|| b.effective_last_watched().cmp(&a.effective_last_watched()))
                });
            }
            LibrarySort::ImdbDesc => {
                items.sort_by(|a, b| {
                    let ra = a
                        .imdb_rating
                        .as_deref()
                        .and_then(|s| s.parse::<f32>().ok())
                        .unwrap_or(0.0);
                    let rb = b
                        .imdb_rating
                        .as_deref()
                        .and_then(|s| s.parse::<f32>().ok())
                        .unwrap_or(0.0);
                    rb.total_cmp(&ra)
                        .then_with(|| b.effective_last_watched().cmp(&a.effective_last_watched()))
                });
            }
            LibrarySort::YearDesc => {
                items.sort_by(|a, b| {
                    extract_year_num(b.year.as_deref())
                        .cmp(&extract_year_num(a.year.as_deref()))
                        .then_with(|| b.effective_last_watched().cmp(&a.effective_last_watched()))
                });
            }
            LibrarySort::TitleAsc => {
                items.sort_by(|a, b| {
                    fold_turkish_lower(&a.title).cmp(&fold_turkish_lower(&b.title))
                });
            }
        }

        items
    }

    /// Returns items actively being watched or with saved resume progress (for Home's 16:9
    /// `İzlemeye Devam Et` row and Stremio Continue Watching parity).
    pub fn continue_watching(&self, limit: usize) -> Vec<LibraryEntry> {
        let mut items: Vec<LibraryEntry> = self
            .entries
            .values()
            .filter(|e| e.is_continue_watching())
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            b.effective_last_watched()
                .cmp(&a.effective_last_watched())
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        items.truncate(limit);
        items
    }

    /// Returns the user's synced Stremio Library titles (`in_stremio_library == true`) sorted
    /// by last watched / most recently added (for Home's `Stremio Kütüphanem` rail).
    pub fn stremio_library_items(&self, limit: usize) -> Vec<LibraryEntry> {
        let mut items: Vec<LibraryEntry> = self
            .entries
            .values()
            .filter(|e| e.in_stremio_library)
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            b.effective_last_watched()
                .cmp(&a.effective_last_watched())
                .then_with(|| b.added_at.cmp(&a.added_at))
        });
        items.truncate(limit);
        items
    }

    /// Returns the set of normalized media IDs marked as completed/watched (for `DiscoverFilter.hide_completed`).
    pub fn completed_id_set(&self) -> HashSet<String> {
        self.entries
            .values()
            .filter(|e| e.is_completed())
            .map(|e| e.id.clone())
            .collect()
    }

    /// Zero-latency instant local search across the user's library (for Search Hub's
    /// `Kütüphanemde Bulunanlar` section).
    pub fn search_local(&self, query: &str, limit: usize) -> Vec<LibraryEntry> {
        let q = fold_turkish_lower(query.trim());
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut matches: Vec<LibraryEntry> = self
            .entries
            .values()
            .filter(|e| {
                let hay = fold_turkish_lower(&format!(
                    "{} {} {} {}",
                    e.title,
                    e.id,
                    e.year.as_deref().unwrap_or(""),
                    e.last_episode.as_deref().unwrap_or("")
                ));
                hay.contains(&q)
            })
            .cloned()
            .collect();
        matches.sort_by(|a, b| {
            let a_exact = fold_turkish_lower(&a.title).starts_with(&q);
            let b_exact = fold_turkish_lower(&b.title).starts_with(&q);
            b_exact
                .cmp(&a_exact)
                .then_with(|| b.in_stremio_library.cmp(&a.in_stremio_library))
                .then_with(|| b.effective_last_watched().cmp(&a.effective_last_watched()))
        });
        matches.truncate(limit);
        matches
    }

    /// Returns up to `limit` library entries missing `year`, `imdb_rating`, `background`, or `genres`
    /// so `StremioClient::enrich_missing_library_meta` can hydrate them lazily in the background.
    pub fn entries_needing_enrichment(&self, limit: usize) -> Vec<(String, String)> {
        let mut candidates: Vec<&LibraryEntry> = self
            .entries
            .values()
            .filter(|e| {
                e.year.is_none()
                    || e.imdb_rating.is_none()
                    || e.background.is_none()
                    || e.genres.is_empty()
            })
            .collect();
        candidates.sort_by(|a, b| {
            b.in_stremio_library
                .cmp(&a.in_stremio_library)
                .then_with(|| b.is_continue_watching().cmp(&a.is_continue_watching()))
                .then_with(|| b.effective_last_watched().cmp(&a.effective_last_watched()))
        });
        candidates
            .into_iter()
            .take(limit)
            .map(|e| (e.id.clone(), e.media_type.clone()))
            .collect()
    }

    /// Instant `0ms` startup backfill of `genres`, `runtime_min`, and missing visual/year metadata
    /// from already-cached `CatalogCache` (`details` + `home_bundle`) so the Local Taste Engine
    /// and Sinefil Watch Stats work immediately on first launch without waiting for network I/O.
    pub fn backfill_metadata_from_catalog_cache(&mut self, cache: &CatalogCache) -> usize {
        if self.entries.is_empty() {
            return 0;
        }
        let mut touched_ids: HashSet<String> = HashSet::new();

        for detail in cache.details.values() {
            let id = normalize_media_id(&detail.id);
            if let Some(entry) = self.entries.get_mut(&id) {
                let runtime_min = parse_runtime_minutes(detail.runtime.as_deref());
                let year = detail.year.as_deref().or(detail.release_info.as_deref());
                if apply_missing_metadata(
                    entry,
                    &detail.genres,
                    runtime_min,
                    year,
                    detail.imdb_rating.as_deref(),
                    detail.poster.as_deref(),
                    detail.background.as_deref(),
                ) {
                    touched_ids.insert(id);
                }
            }
        }

        if let Some(ref bundle) = cache.home_bundle {
            let detail_iter = bundle.hero.iter().chain(bundle.hero_slides.iter());
            for detail in detail_iter {
                let id = normalize_media_id(&detail.id);
                if let Some(entry) = self.entries.get_mut(&id) {
                    let runtime_min = parse_runtime_minutes(detail.runtime.as_deref());
                    let year = detail.year.as_deref().or(detail.release_info.as_deref());
                    if apply_missing_metadata(
                        entry,
                        &detail.genres,
                        runtime_min,
                        year,
                        detail.imdb_rating.as_deref(),
                        detail.poster.as_deref(),
                        detail.background.as_deref(),
                    ) {
                        touched_ids.insert(id);
                    }
                }
            }

            let summary_slices: [&[MetaSummary]; 10] = [
                &bundle.trending_movies,
                &bundle.popular_series,
                &bundle.top_rated_movies,
                &bundle.top_rated_series,
                &bundle.new_releases_movies,
                &bundle.new_releases_series,
                &bundle.scifi_thriller,
                &bundle.action_adventure,
                &bundle.crime_drama,
                &bundle.animation_picks,
            ];
            for slice in summary_slices {
                for meta in slice {
                    let id = normalize_media_id(&meta.id);
                    if let Some(entry) = self.entries.get_mut(&id) {
                        let runtime_min = parse_runtime_minutes(meta.runtime.as_deref());
                        if apply_missing_metadata(
                            entry,
                            &meta.genres,
                            runtime_min,
                            meta.release_info.as_deref(),
                            meta.imdb_rating.as_deref(),
                            meta.poster.as_deref(),
                            meta.background.as_deref(),
                        ) {
                            touched_ids.insert(id);
                        }
                    }
                }
            }
        }

        touched_ids.len()
    }

    /// Returns up to `limit` active tracked `series` entries for the Live Release Calendar,
    /// excluding `WatchStatus::Dropped` and `stremio_no_notif == true`, prioritizing
    /// `Watching` > `Planned` > `in_stremio_library` by `effective_last_watched()` descending.
    pub fn active_calendar_series(&self, limit: usize) -> Vec<LibraryEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let tier = |e: &LibraryEntry| -> u8 {
            if e.status == Some(WatchStatus::Watching) {
                3
            } else if e.status == Some(WatchStatus::Planned) {
                2
            } else if e.in_stremio_library {
                1
            } else {
                0
            }
        };

        let mut series: Vec<LibraryEntry> = self
            .entries
            .values()
            .filter(|e| {
                e.media_type.eq_ignore_ascii_case("series")
                    && e.status != Some(WatchStatus::Dropped)
                    && !e.stremio_no_notif
            })
            .cloned()
            .collect();

        series.sort_by(|a, b| {
            tier(b)
                .cmp(&tier(a))
                .then_with(|| b.in_stremio_library.cmp(&a.in_stremio_library))
                .then_with(|| b.effective_last_watched().cmp(&a.effective_last_watched()))
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        series.truncate(limit);
        series
    }

    /// Applies Cinemeta enrichment patches cleanly without altering watch status, ratings, or timestamps.
    pub fn apply_enrichment_patches(&mut self, patches: &[EnrichedMetaPatch]) -> usize {
        let mut updated = 0usize;
        for patch in patches {
            let id = normalize_media_id(&patch.id);
            let Some(entry) = self.entries.get_mut(&id) else {
                continue;
            };
            let mut touched = apply_missing_metadata(
                entry,
                &patch.genres,
                patch.runtime_min,
                patch.year.as_deref(),
                patch.imdb_rating.as_deref(),
                patch.poster.as_deref(),
                patch.background.as_deref(),
            );
            if entry.title.trim().is_empty() || entry.title == entry.id {
                if let Some(ref t) = patch.title {
                    entry.title = t.clone();
                    touched = true;
                }
            }
            if touched {
                updated += 1;
            }
        }
        updated
    }

    /// 1-to-1 Stremio Cloud Library Sync (`datastoreGet` `libraryItem`):
    /// - Imports ALL saved Stremio library items (`!removed && !temp`) AND Stremio Continue Watching
    ///   items (`temp == true` with `timeOffset > 0` or `lastWatched`, even when `removed == true`!).
    /// - Parses `state.video_id` (`tt16358384:4:8` -> `S4 E8`), preserves Stremio timestamps
    ///   (`_ctime`, `_mtime`, `lastWatched`), `watched` bitfield, and full watch counters.
    /// - Removes stale `synced_from_stremio` entries when Stremio cloud marks `removed == true`,
    ///   while preserving local-only ratings, favorites, and custom collections!
    pub fn merge_cloud_items(&mut self, cloud: &[CloudLibraryItem]) -> CloudSyncStats {
        let mut stats = CloudSyncStats {
            total_received: cloud.len(),
            ..Default::default()
        };

        for item in cloud {
            let id = normalize_media_id(&item.id);
            if id.is_empty() {
                continue;
            }

            let is_saved_library = !item.removed && !item.temp;
            let is_active_temp = item.temp
                && (item.state.time_offset > 0 || item.state.last_watched.is_some());

            // Case 1: Removed from Stremio (and NOT an active Continue Watching temp record)
            if !is_saved_library && !is_active_temp {
                if let Some(existing) = self.entries.get_mut(&id) {
                    existing.in_stremio_library = false;
                    existing.stremio_temp = false;
                    if existing.synced_from_stremio && !existing.has_local_only_metadata() {
                        self.entries.remove(&id);
                        stats.removed += 1;
                    } else if existing.synced_from_stremio {
                        existing.synced_from_stremio = false;
                    }
                }
                continue;
            }

            let pos_sec = (item.state.time_offset as f64) / 1000.0;
            let dur_sec = (item.state.duration as f64) / 1000.0;
            let progress = if dur_sec > 1.0 && pos_sec > 0.0 {
                (pos_sec / dur_sec).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let is_series = item.media_type.eq_ignore_ascii_case("series");
            let parsed_ep = item
                .state
                .video_id
                .as_deref()
                .and_then(parse_stremio_video_id);

            let cloud_status = if pos_sec > 15.0 && (is_series || progress < 0.90) {
                WatchStatus::Watching
            } else if !is_series
                && (item.state.times_watched > 0
                    || item.state.flagged_watched
                    || progress >= 0.90)
            {
                WatchStatus::Completed
            } else if is_series && item.state.flagged_watched {
                WatchStatus::Completed
            } else if is_series
                && (item.state.times_watched > 0 || item.state.last_watched.is_some())
            {
                WatchStatus::Watching
            } else if !item.temp {
                WatchStatus::Planned
            } else {
                WatchStatus::Watching
            };

            let added_at = item
                .ctime
                .or(item.mtime)
                .or(item.state.last_watched)
                .unwrap_or_else(Utc::now);
            let cloud_updated = item
                .state
                .last_watched
                .or(item.mtime)
                .or(item.ctime)
                .unwrap_or_else(Utc::now);
            let last_ep_tag = parsed_ep.map(|(s, e)| format_stremio_episode_tag(s, e));
            let poster = item.poster.clone().or_else(|| metahub_poster_url(&id));
            let background = item
                .background
                .clone()
                .or_else(|| metahub_background_url(&id));

            if let Some(existing) = self.entries.get_mut(&id) {
                let cloud_is_newer = cloud_updated >= existing.updated_at;

                if !item.name.trim().is_empty() && item.name != id {
                    existing.title = item.name.clone();
                }
                if !item.media_type.trim().is_empty() {
                    existing.media_type = item.media_type.to_ascii_lowercase();
                }
                if existing.poster.is_none() {
                    existing.poster = poster;
                }
                if existing.background.is_none() {
                    existing.background = background;
                }
                if existing.year.is_none() && item.year.is_some() {
                    existing.year = item.year.clone();
                }

                let cloud_watch_ts = item.state.last_watched;
                let hidden_blocks_cloud_cw = if let Some(hidden_at) = existing.hidden_from_continue_at
                {
                    match cloud_watch_ts {
                        Some(cw_ts) if cw_ts > hidden_at => {
                            existing.hidden_from_continue_at = None;
                            false
                        }
                        _ => true,
                    }
                } else {
                    false
                };

                existing.in_stremio_library = is_saved_library;
                existing.stremio_temp = !hidden_blocks_cloud_cw && is_active_temp && !is_saved_library;
                existing.synced_from_stremio = true;
                existing.times_watched = existing.times_watched.max(item.state.times_watched);
                existing.flagged_watched = existing.flagged_watched || item.state.flagged_watched;
                existing.time_watched_ms = existing.time_watched_ms.max(item.state.time_watched);
                existing.overall_time_watched_ms = existing
                    .overall_time_watched_ms
                    .max(item.state.overall_time_watched);
                existing.stremio_no_notif = item.state.no_notif;
                if item.state.watched.is_some() {
                    existing.stremio_watched_bitfield = item.state.watched.clone();
                }
                if item.poster_shape.is_some() {
                    existing.stremio_poster_shape = item.poster_shape.clone();
                }
                if let Some(c) = item.ctime {
                    if c < existing.added_at {
                        existing.added_at = c;
                    }
                }
                if !hidden_blocks_cloud_cw {
                    existing.last_watched_at =
                        match (existing.last_watched_at, item.state.last_watched) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        };
                }

                if (!hidden_blocks_cloud_cw && cloud_is_newer) || existing.stremio_video_id.is_none()
                {
                    if item.state.video_id.is_some() {
                        existing.stremio_video_id = item.state.video_id.clone();
                    }
                    if let Some((s, e)) = parsed_ep {
                        existing.last_season = Some(s);
                        existing.last_episode_num = Some(e);
                        existing.last_episode = last_ep_tag;
                    }
                }

                if hidden_blocks_cloud_cw {
                    if dur_sec > existing.duration_sec {
                        existing.duration_sec = dur_sec;
                    }
                    if cloud_status == WatchStatus::Completed
                        && existing.status != Some(WatchStatus::Dropped)
                    {
                        existing.status = Some(WatchStatus::Completed);
                    } else if existing.status.is_none() && is_saved_library {
                        existing.status = Some(WatchStatus::Planned);
                    }
                } else if cloud_is_newer {
                    existing.resume_position_sec = pos_sec;
                    if dur_sec > 0.0 {
                        existing.duration_sec = dur_sec;
                    }
                    if existing.status.is_none()
                        || existing.status != Some(WatchStatus::Dropped)
                    {
                        existing.status = Some(cloud_status);
                    }
                    existing.updated_at = cloud_updated;
                } else {
                    if pos_sec > existing.resume_position_sec {
                        existing.resume_position_sec = pos_sec;
                    }
                    if dur_sec > existing.duration_sec {
                        existing.duration_sec = dur_sec;
                    }
                    if existing.status.is_none() {
                        existing.status = Some(cloud_status);
                    }
                }

                if existing.in_stremio_library {
                    stats.library_items += 1;
                }
                if existing.is_continue_watching() {
                    stats.continue_watching_items += 1;
                }
                stats.updated += 1;
            } else {
                let entry = LibraryEntry {
                    id: id.clone(),
                    media_type: item.media_type.to_ascii_lowercase(),
                    title: item.name.clone(),
                    poster,
                    background,
                    year: item.year.clone(),
                    imdb_rating: None,
                    genres: Vec::new(),
                    runtime_min: None,
                    status: Some(cloud_status),
                    favorite: false,
                    rating: None,
                    collections: Vec::new(),
                    last_episode: last_ep_tag,
                    last_season: parsed_ep.map(|(s, _)| s),
                    last_episode_num: parsed_ep.map(|(_, e)| e),
                    resume_position_sec: pos_sec,
                    duration_sec: dur_sec,
                    updated_at: cloud_updated,
                    in_stremio_library: is_saved_library,
                    stremio_temp: is_active_temp && !is_saved_library,
                    added_at,
                    last_watched_at: item.state.last_watched,
                    times_watched: item.state.times_watched,
                    flagged_watched: item.state.flagged_watched,
                    time_watched_ms: item.state.time_watched,
                    overall_time_watched_ms: item.state.overall_time_watched,
                    stremio_watched_bitfield: item.state.watched.clone(),
                    stremio_video_id: item.state.video_id.clone(),
                    stremio_poster_shape: item.poster_shape.clone(),
                    stremio_no_notif: item.state.no_notif,
                    synced_from_stremio: true,
                    watched_episodes: HashSet::new(),
                    hidden_from_continue_at: None,
                    bookmarks: Vec::new(),
                };
                if entry.in_stremio_library {
                    stats.library_items += 1;
                }
                if entry.is_continue_watching() {
                    stats.continue_watching_items += 1;
                }
                self.entries.insert(id, entry);
                stats.added += 1;
            }
        }

        stats
    }
}

// ============================================================================
// FULL BACKUP EXPORT / IMPORT (PRIVACY-SAFE: NEVER CONTAINS AUTH TOKENS!)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AetherBackup {
    pub app: String,
    pub version: u32,
    pub exported_at: DateTime<Utc>,
    pub config: AppConfig,
    pub library: LibraryStore,
}

pub fn export_backup_json(config: &AppConfig, library: &LibraryStore) -> Result<String> {
    let mut cfg = config.clone();
    cfg.sanitize();
    // Privacy & security: never export AI subtitle API keys into backup files.
    cfg.ai_sub.api_key.clear();
    let payload = AetherBackup {
        app: "AetherPlayer GPUI".to_string(),
        version: 1,
        exported_at: Utc::now(),
        config: cfg,
        library: library.clone(),
    };
    Ok(serde_json::to_string_pretty(&payload)?)
}

pub fn import_backup_json(raw_json: &str) -> Result<AetherBackup> {
    let mut backup: AetherBackup =
        serde_json::from_str(raw_json).context("invalid AetherPlayer backup JSON")?;
    if backup.version == 0 || backup.version > 10 {
        return Err(anyhow!("unsupported backup version {}", backup.version));
    }
    backup.config.sanitize();
    if backup.library.collections.is_empty() {
        backup.library.collections = default_collections();
    }
    Ok(backup)
}

pub fn export_backup_to_file(
    path: &Path,
    config: &AppConfig,
    library: &LibraryStore,
) -> Result<()> {
    let json = export_backup_json(config, library)?;
    write_bytes_atomic(path, json.as_bytes())
}

pub fn import_backup_from_file(path: &Path) -> Result<AetherBackup> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read backup file {}", path.display()))?;
    import_backup_json(&raw)
}

/// Writes a redacted portable JSON backup atomically to `dir/aether-backup-latest.json`
/// and maintains up to 14 daily rolling snapshots in `dir/snapshots/aether-backup-YYYY-MM-DD.json`.
pub fn mirror_portable_backup_to_dir(
    dir: &Path,
    config: &AppConfig,
    library: &LibraryStore,
) -> Result<PathBuf> {
    let json = export_backup_json(config, library)?;
    let latest_path = dir.join("aether-backup-latest.json");
    write_bytes_atomic(&latest_path, json.as_bytes())?;

    let snap_dir = dir.join("snapshots");
    let today = Utc::now().format("%Y-%m-%d").to_string();
    let today_path = snap_dir.join(format!("aether-backup-{today}.json"));
    write_bytes_atomic(&today_path, json.as_bytes())?;

    let mut snaps = list_portable_snapshots_ascending(&snap_dir);
    while snaps.len() > MAX_PORTABLE_SNAPSHOTS {
        let oldest = snaps.remove(0);
        let _ = fs::remove_file(oldest);
    }

    Ok(latest_path)
}

/// Mirrors the redacted portable backup + rolling 14-day snapshots into `Documents\AetherPlayer`.
pub fn mirror_portable_backup(config: &AppConfig, library: &LibraryStore) -> Result<PathBuf> {
    mirror_portable_backup_to_dir(&portable_backup_dir(), config, library)
}

/// Counts daily rolling snapshots inside `dir` (accepting either the portable root directory
/// containing `snapshots/` or the `snapshots/` directory itself).
pub fn count_portable_snapshots(dir: &Path) -> usize {
    list_portable_snapshots_ascending(dir).len()
}

/// Exports the library to an Excel / Google Sheets / Trakt / Letterboxd friendly UTF-8 BOM
/// RFC-4180 CSV sorted by `effective_last_watched` descending.
pub fn export_library_csv(library: &LibraryStore) -> String {
    let col_names: HashMap<&str, &str> = library
        .collections
        .iter()
        .map(|c| (c.id.as_str(), c.name.as_str()))
        .collect();

    let mut entries: Vec<&LibraryEntry> = library.entries.values().collect();
    entries.sort_by(|a, b| {
        b.effective_last_watched()
            .cmp(&a.effective_last_watched())
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.id.cmp(&b.id))
    });

    let mut out = String::with_capacity(entries.len() * 128 + 128);
    out.push('\u{FEFF}');
    out.push_str(
        "imdb_id,title,media_type,year,status,rating,favorite,season,episode,progress_pct,last_watched,collections\n",
    );

    for entry in entries {
        let status = match entry.status {
            Some(WatchStatus::Watching) => "watching",
            Some(WatchStatus::Completed) => "completed",
            Some(WatchStatus::Planned) => "planned",
            Some(WatchStatus::Dropped) => "dropped",
            None => "",
        };
        let rating = entry.rating.map(|r| r.to_string()).unwrap_or_default();
        let favorite = if entry.favorite { "true" } else { "false" };
        let season = entry.last_season.map(|s| s.to_string()).unwrap_or_default();
        let episode = entry
            .last_episode_num
            .map(|e| e.to_string())
            .unwrap_or_default();
        let progress_pct = format!("{}", (entry.progress_ratio() * 100.0).round() as u32);
        let last_watched = entry.effective_last_watched().to_rfc3339();
        let collections_joined = entry
            .collections
            .iter()
            .map(|cid| col_names.get(cid.as_str()).copied().unwrap_or(cid.as_str()))
            .collect::<Vec<_>>()
            .join("; ");

        let fields = [
            csv_escape_field(&entry.id),
            csv_escape_field(&entry.title),
            csv_escape_field(&entry.media_type),
            csv_escape_field(entry.year.as_deref().unwrap_or("")),
            csv_escape_field(status),
            csv_escape_field(&rating),
            csv_escape_field(favorite),
            csv_escape_field(&season),
            csv_escape_field(&episode),
            csv_escape_field(&progress_pct),
            csv_escape_field(&last_watched),
            csv_escape_field(&collections_joined),
        ];
        out.push_str(&fields.join(","));
        out.push('\n');
    }

    out
}

/// Atomically writes the open-format UTF-8 BOM CSV export to `path`.
pub fn export_library_csv_to_file(path: &Path, library: &LibraryStore) -> Result<()> {
    let csv = export_library_csv(library);
    write_bytes_atomic(path, csv.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::ThemeId;

    #[test]
    fn library_crud_collections_progress_and_backup_roundtrip() {
        let dir = std::env::temp_dir().join(format!("aether-gpui-lib-test-{}", uuid::Uuid::new_v4()));
        let lib_path = dir.join("library.json");
        let backup_path = dir.join("backup.json");

        let mut store = LibraryStore::default();
        assert_eq!(store.collections.len(), 2);
        assert_eq!(store.collections[0].name, "Hafta Sonu");
        assert_eq!(store.collections[1].name, "Favori Klasikler");

        store.set_status(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            Some("2024".into()),
            Some("8.5".into()),
            Some(WatchStatus::Watching),
        );
        store.toggle_favorite("tt15239678", "movie", "Dune: Part Two", None, None);
        store.set_rating("tt15239678", "movie", "Dune: Part Two", Some(10));

        let custom = store.create_collection("Bilim Kurgu Gecesi").unwrap();
        store.toggle_collection("tt15239678", "movie", "Dune: Part Two", None, &custom.id);

        // Movie auto-completes at >= 90%
        store.update_playback_progress(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            None,
            9200.0,
            10000.0,
        );
        let dune = store.get("tt15239678").unwrap();
        assert_eq!(dune.status, Some(WatchStatus::Completed));
        assert!(dune.favorite);
        assert_eq!(dune.rating, Some(10));

        // Series episode progress stays Watching with last_episode tag
        store.update_playback_progress(
            "tt16358384:4:8",
            "series",
            "Tulsa King",
            None,
            None,
            Some(4),
            Some(8),
            1240.0,
            2400.0,
        );
        let tulsa = store.get("tt16358384").unwrap();
        assert_eq!(tulsa.status, Some(WatchStatus::Watching));
        assert_eq!(tulsa.last_episode.as_deref(), Some("S4 E8"));

        let counts = store.counts();
        assert_eq!(counts.all, 2);
        assert_eq!(counts.watching, 1);
        assert_eq!(counts.completed, 1);
        assert_eq!(counts.favorites, 1);

        // Save & reload
        store.save_to(&lib_path).unwrap();
        let reloaded = LibraryStore::load_from(&lib_path);
        assert_eq!(reloaded.entries.len(), 2);

        // Backup export & import
        let cfg = AppConfig {
            theme: ThemeId::Prime,
            ..Default::default()
        };
        export_backup_to_file(&backup_path, &cfg, &reloaded).unwrap();
        let imported = import_backup_from_file(&backup_path).unwrap();
        assert_eq!(imported.config.theme, ThemeId::Prime);
        assert_eq!(imported.library.entries.len(), 2);
        assert!(imported.library.get("tt15239678").unwrap().favorite);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cloud_library_merge_and_filter_sort() {
        use crate::api::stremio::{parse_rfc3339_utc, CloudWatchState};

        let t1 = parse_rfc3339_utc("2025-01-10T10:00:00Z").unwrap();
        let t2 = parse_rfc3339_utc("2025-02-05T14:00:00Z").unwrap();
        let t3 = parse_rfc3339_utc("2025-02-12T20:30:00Z").unwrap();

        let mut store = LibraryStore::default();
        store.set_status(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            Some("2024".into()),
            Some("8.5".into()),
            Some(WatchStatus::Completed),
        );
        store.set_rating("tt15239678", "movie", "Dune: Part Two", Some(9));

        // Pre-seed a previously synced Stremio item that will be marked removed=true
        let initial_stale = vec![CloudLibraryItem {
            id: "tt8888888".into(),
            name: "Old Stremio Movie".into(),
            media_type: "movie".into(),
            poster: None,
            poster_shape: None,
            background: None,
            year: None,
            removed: false,
            temp: false,
            ctime: Some(t1),
            mtime: Some(t1),
            state: CloudWatchState::default(),
        }];
        assert_eq!(store.merge_cloud_items(&initial_stale).added, 1);
        assert!(store.get("tt8888888").is_some());

        let cloud = vec![
            // Saved Stremio library movie (completed)
            CloudLibraryItem {
                id: "tt15239678".into(),
                name: "Dune: Part Two".into(),
                media_type: "movie".into(),
                poster: None,
                poster_shape: Some("poster".into()),
                background: None,
                year: Some("2024".into()),
                removed: false,
                temp: false,
                ctime: Some(t1),
                mtime: Some(t2),
                state: CloudWatchState {
                    last_watched: Some(t2),
                    video_id: Some("tt15239678".into()),
                    time_offset: 600_000,
                    duration: 9_000_000,
                    time_watched: 9_000_000,
                    overall_time_watched: 9_000_000,
                    times_watched: 1,
                    flagged_watched: true,
                    watched: None,
                    no_notif: false,
                },
            },
            // Saved Stremio library series actively mid-episode S4 E8
            CloudLibraryItem {
                id: "tt16358384".into(),
                name: "Tulsa King".into(),
                media_type: "series".into(),
                poster: None,
                poster_shape: Some("poster".into()),
                background: None,
                year: Some("2022".into()),
                removed: false,
                temp: false,
                ctime: Some(t2),
                mtime: Some(t3),
                state: CloudWatchState {
                    last_watched: Some(t3),
                    video_id: Some("tt16358384:4:8".into()),
                    time_offset: 1_200_000,
                    duration: 3_000_000,
                    time_watched: 1_200_000,
                    overall_time_watched: 4_800_000,
                    times_watched: 0,
                    flagged_watched: false,
                    watched: Some("tt16358384:4:7:1:eJwLAA==".into()),
                    no_notif: false,
                },
            },
            // Stremio Continue Watching temp item (removed=true, temp=true, timeOffset > 0!)
            CloudLibraryItem {
                id: "tt0903747".into(),
                name: "Breaking Bad".into(),
                media_type: "series".into(),
                poster: None,
                poster_shape: None,
                background: None,
                year: None,
                removed: true,
                temp: true,
                ctime: Some(t1),
                mtime: Some(t2),
                state: CloudWatchState {
                    last_watched: Some(t2),
                    video_id: Some("tt0903747:2:5".into()),
                    time_offset: 900_000,
                    duration: 2_800_000,
                    time_watched: 900_000,
                    overall_time_watched: 900_000,
                    times_watched: 0,
                    flagged_watched: false,
                    watched: None,
                    no_notif: false,
                },
            },
            // Saved Stremio library unwatched movie -> Planned
            CloudLibraryItem {
                id: "tt0133093".into(),
                name: "The Matrix".into(),
                media_type: "movie".into(),
                poster: None,
                poster_shape: None,
                background: None,
                year: Some("1999".into()),
                removed: false,
                temp: false,
                ctime: Some(t3),
                mtime: Some(t3),
                state: CloudWatchState::default(),
            },
            // Explicitly removed from Stremio -> cleans up stale synced item!
            CloudLibraryItem {
                id: "tt8888888".into(),
                name: "Old Stremio Movie".into(),
                media_type: "movie".into(),
                poster: None,
                poster_shape: None,
                background: None,
                year: None,
                removed: true,
                temp: false,
                ctime: Some(t1),
                mtime: Some(t3),
                state: CloudWatchState::default(),
            },
        ];

        let stats = store.merge_cloud_items(&cloud);
        assert_eq!(stats.total_received, 5);
        assert_eq!(stats.added, 3); // Tulsa King, Breaking Bad (temp CW), Matrix
        assert_eq!(stats.updated, 1); // Dune
        assert_eq!(stats.removed, 1); // Old Stremio Movie cleaned up!
        assert_eq!(stats.library_items, 3); // Dune, Tulsa King, Matrix
        assert!(store.get("tt8888888").is_none());

        // Existing local rating preserved
        assert_eq!(store.get("tt15239678").unwrap().rating, Some(9));
        // Tulsa King parsed S4 E8 + exact watched bitfield + background fallback
        let tulsa = store.get("tt16358384").unwrap();
        assert_eq!(tulsa.status, Some(WatchStatus::Watching));
        assert_eq!(tulsa.last_episode.as_deref(), Some("S4 E8"));
        assert_eq!(tulsa.last_season, Some(4));
        assert_eq!(tulsa.last_episode_num, Some(8));
        assert_eq!(
            tulsa.stremio_watched_bitfield.as_deref(),
            Some("tt16358384:4:7:1:eJwLAA==")
        );
        assert!(tulsa.background.as_deref().unwrap().contains("tt16358384"));
        assert_eq!(tulsa.last_watched_at, Some(t3));

        // Breaking Bad temp item is Continue Watching, NOT Stremio Library
        let bb = store.get("tt0903747").unwrap();
        assert!(!bb.in_stremio_library);
        assert!(bb.stremio_temp);
        assert!(bb.is_continue_watching());
        assert_eq!(bb.last_episode.as_deref(), Some("S2 E5"));

        // Matrix unwatched saved item is Planned
        let matrix = store.get("tt0133093").unwrap();
        assert!(matrix.in_stremio_library);
        assert_eq!(matrix.status, Some(WatchStatus::Planned));

        // Counts & tabs match Stremio 1-to-1
        let counts = store.counts();
        assert_eq!(counts.stremio_library, 3);
        assert_eq!(counts.continue_watching, 2); // Tulsa King + Breaking Bad
        assert_eq!(counts.movies, 2);
        assert_eq!(counts.series, 2);
        assert_eq!(counts.count_for_tab(LibraryFilterTab::StremioLibrary), 3);
        assert_eq!(counts.count_for_tab(LibraryFilterTab::ContinueWatching), 2);

        // Continue Watching sorted by exact Stremio lastWatched desc -> Tulsa King (t3) before Breaking Bad (t2)
        let cw = store.continue_watching(5);
        assert_eq!(cw[0].id, "tt16358384");
        assert_eq!(cw[1].id, "tt0903747");

        // Sort by AddedDesc puts Matrix (ctime t3) first among Stremio Library items
        let by_added = store.list(&LibraryFilter {
            tab: LibraryFilterTab::StremioLibrary,
            collection_id: None,
            media_type: None,
            query: String::new(),
            sort: LibrarySort::AddedDesc,
        });
        assert_eq!(by_added[0].id, "tt0133093");

        // Sort UnwatchedFirst puts Matrix/Tulsa ahead of completed Dune
        let unwatched_first = store.list(&LibraryFilter {
            tab: LibraryFilterTab::StremioLibrary,
            collection_id: None,
            media_type: None,
            query: String::new(),
            sort: LibrarySort::UnwatchedFirst,
        });
        assert_eq!(unwatched_first.last().unwrap().id, "tt15239678");

        // Two-way sync payload roundtrip preserves video_id & watched bitfield
        let put = tulsa.to_cloud_put_item(false);
        assert_eq!(put.id, "tt16358384");
        assert!(!put.removed && !put.temp);
        assert_eq!(put.state.video_id.as_deref(), Some("tt16358384:4:8"));
        assert_eq!(
            put.state.watched.as_deref(),
            Some("tt16358384:4:7:1:eJwLAA==")
        );

        // Enrichment helper identifies entries missing year/imdb/genres and applies patches cleanly
        let need = store.entries_needing_enrichment(10);
        assert!(need.iter().any(|(id, _)| id == "tt16358384"));
        let patched = store.apply_enrichment_patches(&[EnrichedMetaPatch {
            id: "tt16358384".into(),
            media_type: "series".into(),
            title: Some("Tulsa King".into()),
            poster: None,
            background: None,
            year: Some("2022–".into()),
            imdb_rating: Some("8.0".into()),
            genres: vec!["Crime".into(), "Drama".into()],
            runtime_min: Some(42),
        }]);
        assert_eq!(patched, 1);
        let tulsa_after = store.get("tt16358384").unwrap();
        assert_eq!(tulsa_after.imdb_rating.as_deref(), Some("8.0"));
        assert_eq!(tulsa_after.genres, vec!["Crime", "Drama"]);
        assert_eq!(tulsa_after.runtime_min, Some(42));

        // Local search & completed_id_set
        assert_eq!(store.search_local("breaking", 5).len(), 1);
        assert!(store.completed_id_set().contains("tt15239678"));
        assert!(!store.completed_id_set().contains("tt16358384"));
    }

    #[test]
    fn legacy_library_json_deserializes_with_new_defaults() {
        let legacy = serde_json::json!({
            "version": 1,
            "entries": {
                "tt15239678": {
                    "id": "tt15239678",
                    "media_type": "movie",
                    "title": "Dune: Part Two",
                    "poster": null,
                    "background": null,
                    "year": "2024",
                    "imdb_rating": "8.5",
                    "status": "planned",
                    "favorite": false,
                    "rating": null,
                    "collections": [],
                    "last_episode": null,
                    "last_season": null,
                    "last_episode_num": null,
                    "resume_position_sec": 0.0,
                    "duration_sec": 0.0,
                    "updated_at": "2025-01-01T00:00:00Z"
                }
            },
            "collections": []
        });
        let store: LibraryStore = serde_json::from_value(legacy).unwrap();
        let entry = store.get("tt15239678").unwrap();
        assert!(!entry.in_stremio_library);
        assert!(!entry.synced_from_stremio);
        assert_eq!(entry.times_watched, 0);
        assert!(entry.last_watched_at.is_none());
        assert!(entry.genres.is_empty());
        assert!(entry.runtime_min.is_none());
        assert!(entry.watched_episodes.is_empty());
        assert!(entry.hidden_from_continue_at.is_none());
        assert!(entry.bookmarks.is_empty());
        assert!(store.watch_history.is_empty());
    }

    #[test]
    fn backfill_metadata_from_catalog_cache_and_summary_populate_genres_runtime() {
        use crate::api::stremio::HomeCatalogBundle;

        let mut store = LibraryStore::default();
        store.set_status(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            Some("2024".into()),
            Some("8.5".into()),
            Some(WatchStatus::Completed),
        );
        store.set_status(
            "tt11280740",
            "series",
            "Severance",
            None,
            None,
            Some("2022".into()),
            Some("8.7".into()),
            Some(WatchStatus::Watching),
        );
        // Entry with year/imdb/background already present but missing genres should still need enrichment
        let need_before = store.entries_needing_enrichment(10);
        assert!(need_before.iter().any(|(id, _)| id == "tt15239678"));
        assert!(need_before.iter().any(|(id, _)| id == "tt11280740"));

        let dune_detail = MetaDetail {
            id: "tt15239678".into(),
            media_type: "movie".into(),
            name: "Dune: Part Two".into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: Some("2024".into()),
            year: Some("2024".into()),
            runtime: Some("2h 46m".into()),
            imdb_rating: Some("8.5".into()),
            genres: vec!["Sci-Fi".into(), "Adventure".into(), "Sci-Fi".into()],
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
        let severance_summary = MetaSummary {
            id: "tt11280740".into(),
            media_type: "series".into(),
            name: "Severance".into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: Some("2022".into()),
            imdb_rating: Some("8.7".into()),
            genres: vec!["Sci-Fi".into(), "Thriller".into(), "Drama".into()],
            runtime: Some("52 min".into()),
        };

        let mut cache = CatalogCache::default();
        cache.put_detail(dune_detail);
        cache.home_bundle = Some(HomeCatalogBundle {
            popular_series: vec![severance_summary.clone()],
            ..Default::default()
        });

        let updated = store.backfill_metadata_from_catalog_cache(&cache);
        assert_eq!(updated, 2);

        let dune = store.get("tt15239678").unwrap();
        assert_eq!(dune.genres, vec!["Sci-Fi", "Adventure"]);
        assert_eq!(dune.runtime_min, Some(166));

        let sev = store.get("tt11280740").unwrap();
        assert_eq!(sev.genres, vec!["Sci-Fi", "Thriller", "Drama"]);
        assert_eq!(sev.runtime_min, Some(52));

        // Second backfill is a clean no-op
        assert_eq!(store.backfill_metadata_from_catalog_cache(&cache), 0);
        // Neither entry needs enrichment anymore once genres are populated
        assert!(store.entries_needing_enrichment(10).is_empty());

        // set_status_from_summary populates genres + runtime directly on insert
        let blade = MetaSummary {
            id: "tt1856101".into(),
            media_type: "movie".into(),
            name: "Blade Runner 2049".into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: Some("2017".into()),
            imdb_rating: Some("8.0".into()),
            genres: vec!["Sci-Fi".into(), "Drama".into()],
            runtime: Some("164 min".into()),
        };
        let inserted = store
            .set_status_from_summary(&blade, Some(WatchStatus::Completed))
            .unwrap();
        assert_eq!(inserted.genres, vec!["Sci-Fi", "Drama"]);
        assert_eq!(inserted.runtime_min, Some(164));
    }

    #[test]
    fn active_calendar_series_filters_and_prioritizes_correctly() {
        use crate::api::stremio::parse_rfc3339_utc;

        let t1 = parse_rfc3339_utc("2026-01-10T10:00:00Z").unwrap();
        let t2 = parse_rfc3339_utc("2026-02-01T10:00:00Z").unwrap();
        let t3 = parse_rfc3339_utc("2026-02-20T10:00:00Z").unwrap();

        let mut store = LibraryStore::default();
        // Movie should be excluded
        store.set_status(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Watching),
        );
        // Dropped series should be excluded
        store.set_status(
            "tt0000001",
            "series",
            "Dropped Show",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Dropped),
        );
        // Watching series with no_notif should be excluded
        store.set_status(
            "tt0000002",
            "series",
            "Muted Show",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Watching),
        );
        store.entries.get_mut("tt0000002").unwrap().stremio_no_notif = true;

        // Watching older vs Watching newer
        store.set_status(
            "tt0000003",
            "series",
            "Watching Older",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Watching),
        );
        store.entries.get_mut("tt0000003").unwrap().last_watched_at = Some(t1);

        store.set_status(
            "tt0000004",
            "series",
            "Watching Newer",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Watching),
        );
        store.entries.get_mut("tt0000004").unwrap().last_watched_at = Some(t3);

        // Planned (even with recent timestamp, ranks below Watching)
        store.set_status(
            "tt0000005",
            "series",
            "Planned Show",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Planned),
        );
        store.entries.get_mut("tt0000005").unwrap().last_watched_at = Some(t3);

        // Completed in Stremio library (ranks below Planned)
        store.set_status(
            "tt0000006",
            "series",
            "Completed Stremio Show",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Completed),
        );
        store.entries.get_mut("tt0000006").unwrap().last_watched_at = Some(t2);

        let all = store.active_calendar_series(30);
        let ids: Vec<&str> = all.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["tt0000004", "tt0000003", "tt0000005", "tt0000006"]
        );

        let capped = store.active_calendar_series(2);
        assert_eq!(capped.len(), 2);
        assert_eq!(capped[0].id, "tt0000004");
        assert_eq!(capped[1].id, "tt0000003");
    }

    #[test]
    fn export_backup_json_redacts_ai_sub_api_key() {
        use crate::core::config::{AiSubtitleConfig, AiSubtitleProvider, AiSubtitleTone};

        let secret = "AIzaSySuperSecretApiKey987654321";
        let cfg = AppConfig {
            ai_sub: AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: secret.to_string(),
                base_url: String::new(),
                model: "gemini-2.5-flash".to_string(),
                batch_size: 35,
                context_window: 3,
                tone: AiSubtitleTone::NaturalCinema,
                strip_sdh: true,
            },
            ..Default::default()
        };
        let exported = export_backup_json(&cfg, &LibraryStore::default()).expect("export backup");
        assert!(
            !exported.contains(secret),
            "exported backup JSON must never contain ai_sub.api_key"
        );

        let imported = import_backup_json(&exported).expect("import redacted backup");
        assert!(imported.config.ai_sub.api_key.is_empty());
        assert_eq!(imported.config.ai_sub.provider, AiSubtitleProvider::Gemini);
        assert_eq!(imported.config.ai_sub.model, "gemini-2.5-flash");
        assert_eq!(imported.config.ai_sub.tone, AiSubtitleTone::NaturalCinema);
    }

    #[test]
    fn atomic_save_rotates_bak_and_protects_against_corrupt_primary() {
        let dir = std::env::temp_dir().join(format!("aether-gpui-bak-test-{}", uuid::Uuid::new_v4()));
        let primary = dir.join("library.json");
        let bak = dir.join("library.bak.json");

        // Save 1: creates primary (no bak yet)
        let mut store1 = LibraryStore::default();
        store1.set_status(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            Some("2024".into()),
            Some("8.5".into()),
            Some(WatchStatus::Completed),
        );
        store1.save_atomic_to(&primary, Some(&bak)).unwrap();
        assert!(primary.is_file());
        assert!(!bak.exists());
        assert!(!sibling_tmp_path(&primary).exists());

        // Save 2: rotates store1 -> bak, writes store2 -> primary
        let mut store2 = store1.clone();
        store2.set_status(
            "tt11280740",
            "series",
            "Severance",
            None,
            None,
            Some("2022".into()),
            Some("8.7".into()),
            Some(WatchStatus::Watching),
        );
        store2.save_atomic_to(&primary, Some(&bak)).unwrap();
        assert!(bak.is_file());
        assert_eq!(LibraryStore::load_from(&primary).entries.len(), 2);
        assert_eq!(LibraryStore::load_from(&bak).entries.len(), 1);
        assert!(LibraryStore::load_from(&bak).get("tt15239678").is_some());

        // Corrupt primary, then verify load_with_fallbacks auto-recovers from bak
        fs::write(&primary, "{corrupted json truncated").unwrap();
        let (recovered, used_fb) =
            LibraryStore::load_with_fallbacks(&primary, std::slice::from_ref(&bak));
        assert_eq!(used_fb.as_deref(), Some(bak.as_path()));
        assert_eq!(recovered.entries.len(), 1);
        assert!(recovered.get("tt15239678").is_some());

        // Saving while primary is corrupt must NOT overwrite valid bak with corrupt data
        let mut store3 = store2.clone();
        store3.set_rating("tt11280740", "series", "Severance", Some(9));
        store3.save_atomic_to(&primary, Some(&bak)).unwrap();
        assert_eq!(LibraryStore::load_from(&bak).entries.len(), 1);
        assert_eq!(LibraryStore::load_from(&primary).entries.len(), 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn wiped_appdata_recovers_from_portable_aether_backup_and_prunes_14_snapshots() {
        use crate::core::config::{AiSubtitleConfig, AiSubtitleProvider};

        let dir = std::env::temp_dir().join(format!(
            "aether-gpui-portable-test-{}",
            uuid::Uuid::new_v4()
        ));
        let appdata_primary = dir.join("appdata").join("library.json");
        let appdata_bak = dir.join("appdata").join("library.bak.json");
        let portable_dir = dir.join("Documents").join("AetherPlayer");
        let snaps_dir = portable_dir.join("snapshots");
        fs::create_dir_all(&snaps_dir).unwrap();

        // Seed 17 older daily snapshots so mirroring today triggers pruning to 14
        for day in 1..=17u32 {
            let path = snaps_dir.join(format!("aether-backup-2025-01-{day:02}.json"));
            fs::write(&path, "{}").unwrap();
        }
        assert_eq!(count_portable_snapshots(&portable_dir), 17);

        let mut store = LibraryStore::default();
        store.set_status(
            "tt0133093",
            "movie",
            "The Matrix",
            None,
            None,
            Some("1999".into()),
            Some("8.7".into()),
            Some(WatchStatus::Completed),
        );
        let cfg = AppConfig {
            ai_sub: AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: "AIzaSecretNeverMirrorToDocs123".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };

        let latest_path = mirror_portable_backup_to_dir(&portable_dir, &cfg, &store).unwrap();
        assert!(latest_path.is_file());
        let raw_latest = fs::read_to_string(&latest_path).unwrap();
        assert!(
            !raw_latest.contains("AIzaSecretNeverMirrorToDocs123"),
            "portable mirror must redact API keys"
        );
        assert_eq!(
            count_portable_snapshots(&portable_dir),
            MAX_PORTABLE_SNAPSHOTS,
            "daily snapshots must prune oldest files beyond 14"
        );
        assert!(
            !snaps_dir.join("aether-backup-2025-01-01.json").exists(),
            "oldest snapshot must be pruned"
        );

        // Simulate wiped AppData (both primary and bak missing) -> recover from portable AetherBackup!
        let (recovered, used_fb) = LibraryStore::load_with_fallbacks(
            &appdata_primary,
            &[appdata_bak, latest_path.clone()],
        );
        assert_eq!(used_fb.as_deref(), Some(latest_path.as_path()));
        assert_eq!(recovered.entries.len(), 1);
        assert_eq!(
            recovered.get("tt0133093").unwrap().title,
            "The Matrix"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_library_csv_bom_rfc4180_and_sorting() {
        use crate::api::stremio::parse_rfc3339_utc;

        let dir = std::env::temp_dir().join(format!("aether-gpui-csv-test-{}", uuid::Uuid::new_v4()));
        let csv_path = dir.join("aether-library-export.csv");

        let mut store = LibraryStore::default();
        let col = store.create_collection("Bilim, \"Kurgu\" Listesi").unwrap();

        store.set_status(
            "tt15239678",
            "movie",
            "Dune, \"Part Two\"",
            None,
            None,
            Some("2024".into()),
            Some("8.5".into()),
            Some(WatchStatus::Completed),
        );
        store.toggle_favorite("tt15239678", "movie", "Dune, \"Part Two\"", None, None);
        store.set_rating("tt15239678", "movie", "Dune, \"Part Two\"", Some(10));
        store.toggle_collection("tt15239678", "movie", "Dune, \"Part Two\"", None, &col.id);
        let t_old = parse_rfc3339_utc("2026-01-01T10:00:00Z").unwrap();
        let e1 = store.entries.get_mut("tt15239678").unwrap();
        e1.resume_position_sec = 950.0;
        e1.duration_sec = 1000.0;
        e1.last_watched_at = Some(t_old);
        e1.updated_at = t_old;

        store.update_playback_progress(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            None,
            Some(2),
            Some(4),
            1200.0,
            2400.0,
        );
        let t_new = parse_rfc3339_utc("2026-02-15T20:00:00Z").unwrap();
        let e2 = store.entries.get_mut("tt16358384").unwrap();
        e2.last_watched_at = Some(t_new);
        e2.updated_at = t_new;

        let csv = export_library_csv(&store);
        assert!(csv.starts_with('\u{FEFF}'), "CSV must begin with UTF-8 BOM");
        let lines: Vec<&str> = csv.trim_start_matches('\u{FEFF}').lines().collect();
        assert_eq!(
            lines[0],
            "imdb_id,title,media_type,year,status,rating,favorite,season,episode,progress_pct,last_watched,collections"
        );
        assert_eq!(lines.len(), 3);
        // Newer Tulsa King must come first
        assert!(lines[1].starts_with("tt16358384,Tulsa King,series,,watching,,false,2,4,50,"));
        // RFC-4180 quoted title & collection for Dune
        assert!(lines[2].contains("\"Dune, \"\"Part Two\"\"\""));
        assert!(lines[2].contains(",movie,2024,completed,10,true,,,95,"));
        assert!(lines[2].ends_with("\"Bilim, \"\"Kurgu\"\" Listesi\""));

        export_library_csv_to_file(&csv_path, &store).unwrap();
        let on_disk = fs::read_to_string(&csv_path).unwrap();
        assert_eq!(on_disk, csv);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_from_backup_is_non_destructive_and_preserves_richest_state() {
        use crate::api::stremio::parse_rfc3339_utc;

        let t1 = parse_rfc3339_utc("2026-01-05T12:00:00Z").unwrap();
        let t2 = parse_rfc3339_utc("2026-02-20T18:30:00Z").unwrap();

        let mut local = LibraryStore::default();
        let local_col = local.create_collection("Yerel Liste").unwrap();
        local.set_status(
            "tt1111111",
            "movie",
            "Local Only Movie",
            None,
            None,
            Some("2023".into()),
            None,
            Some(WatchStatus::Completed),
        );
        local.set_status(
            "tt2222222",
            "series",
            "Shared Show",
            None,
            None,
            Some("2022".into()),
            None,
            Some(WatchStatus::Planned),
        );
        local.set_rating("tt2222222", "series", "Shared Show", Some(8));
        local.toggle_collection("tt2222222", "series", "Shared Show", None, &local_col.id);
        {
            let shared = local.entries.get_mut("tt2222222").unwrap();
            shared.resume_position_sec = 300.0;
            shared.times_watched = 1;
            shared.time_watched_ms = 300_000;
            shared.overall_time_watched_ms = 300_000;
            shared.updated_at = t1;
            shared.last_watched_at = Some(t1);
        }

        let mut incoming = LibraryStore::default();
        let inc_col = incoming.create_collection("Yedek Liste").unwrap();
        incoming.set_status(
            "tt2222222",
            "series",
            "Shared Show",
            None,
            None,
            Some("2022".into()),
            Some("8.9".into()),
            Some(WatchStatus::Completed),
        );
        incoming.toggle_favorite("tt2222222", "series", "Shared Show", None, None);
        incoming.set_rating("tt2222222", "series", "Shared Show", Some(10));
        incoming.toggle_collection("tt2222222", "series", "Shared Show", None, &inc_col.id);
        {
            let shared = incoming.entries.get_mut("tt2222222").unwrap();
            shared.resume_position_sec = 1450.0;
            shared.times_watched = 2;
            shared.time_watched_ms = 1_450_000;
            shared.overall_time_watched_ms = 2_900_000;
            shared.flagged_watched = true;
            shared.updated_at = t2;
            shared.last_watched_at = Some(t2);
            shared.last_season = Some(2);
            shared.last_episode_num = Some(6);
            shared.last_episode = Some("S2 E6".into());
        }
        incoming.set_status(
            "tt3333333",
            "movie",
            "Restored From Backup",
            None,
            None,
            Some("2020".into()),
            None,
            Some(WatchStatus::Watching),
        );

        let merged = local.merge_from_backup(incoming);
        assert_eq!(merged, 2);
        // Existing local-only movie MUST NOT be deleted
        assert!(local.get("tt1111111").is_some());
        // Missing incoming entry added
        assert!(local.get("tt3333333").is_some());
        // Collections unioned
        assert!(local.collections.iter().any(|c| c.id == local_col.id));
        assert!(local.collections.iter().any(|c| c.id == inc_col.id));

        // Shared entry merged non-destructively
        let shared = local.get("tt2222222").unwrap();
        assert_eq!(shared.status, Some(WatchStatus::Completed));
        assert_eq!(shared.rating, Some(8), "existing local rating must be preserved");
        assert!(shared.favorite, "favorite flags must OR");
        assert!(shared.flagged_watched, "flagged_watched must OR");
        assert!(shared.in_stremio_library);
        assert_eq!(shared.resume_position_sec, 1450.0);
        assert_eq!(shared.times_watched, 2);
        assert_eq!(shared.time_watched_ms, 1_450_000);
        assert_eq!(shared.overall_time_watched_ms, 2_900_000);
        assert_eq!(shared.updated_at, t2);
        assert_eq!(shared.last_watched_at, Some(t2));
        assert_eq!(shared.last_episode.as_deref(), Some("S2 E6"));
        assert!(shared.collections.contains(&local_col.id));
        assert!(shared.collections.contains(&inc_col.id));
    }

    #[test]
    fn update_playback_progress_preserves_saved_resume_on_pre_connect_calls() {
        let mut store = LibraryStore::default();

        // 1. Movie with real saved resume progress
        store.update_playback_progress(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            None,
            2450.0,
            9960.0,
        );
        // Pre-connect (0.0, 0.0) on same movie MUST preserve saved resume & duration
        let preserved_movie = store
            .update_playback_progress(
                "tt15239678",
                "movie",
                "Dune: Part Two",
                None,
                None,
                None,
                None,
                0.0,
                0.0,
            )
            .expect("preserved movie entry");
        assert!((preserved_movie.resume_position_sec - 2450.0).abs() < 0.01);
        assert!((preserved_movie.duration_sec - 9960.0).abs() < 0.01);

        // Pre-connect small jitter (0.4, 0.5) MUST also preserve saved resume & duration
        let preserved_jitter = store
            .update_playback_progress(
                "tt15239678",
                "movie",
                "Dune: Part Two",
                None,
                None,
                None,
                None,
                0.4,
                0.5,
            )
            .expect("preserved movie jitter");
        assert!((preserved_jitter.resume_position_sec - 2450.0).abs() < 0.01);
        assert!((preserved_jitter.duration_sec - 9960.0).abs() < 0.01);

        // Real seek back to 0.0 once duration is loaded (duration > 0.5) MUST update position
        let seeked_zero = store
            .update_playback_progress(
                "tt15239678",
                "movie",
                "Dune: Part Two",
                None,
                None,
                None,
                None,
                0.0,
                9960.0,
            )
            .expect("seeked to 0.0 with known duration");
        assert!((seeked_zero.resume_position_sec - 0.0).abs() < 0.01);
        assert!((seeked_zero.duration_sec - 9960.0).abs() < 0.01);

        // 2. Series episode with saved resume progress
        store.update_playback_progress(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            None,
            Some(2),
            Some(4),
            1180.0,
            2400.0,
        );
        // Pre-connect (0.0, 0.0) on SAME (id, season, episode) — including via "id:s:e" — preserves resume!
        let preserved_ep = store
            .update_playback_progress(
                "tt16358384:2:4",
                "series",
                "Tulsa King",
                None,
                None,
                None,
                None,
                0.0,
                0.0,
            )
            .expect("preserved same episode");
        assert_eq!(preserved_ep.last_season, Some(2));
        assert_eq!(preserved_ep.last_episode_num, Some(4));
        assert!((preserved_ep.resume_position_sec - 1180.0).abs() < 0.01);
        assert!((preserved_ep.duration_sec - 2400.0).abs() < 0.01);

        // Switching to a DIFFERENT episode (S2 E5) with (0.0, 0.0) MUST reset resume_position_sec to 0.0
        let next_ep = store
            .update_playback_progress(
                "tt16358384",
                "series",
                "Tulsa King",
                None,
                None,
                Some(2),
                Some(5),
                0.0,
                0.0,
            )
            .expect("switched to next episode");
        assert_eq!(next_ep.last_season, Some(2));
        assert_eq!(next_ep.last_episode_num, Some(5));
        assert!((next_ep.resume_position_sec - 0.0).abs() < 0.01);
    }

    #[test]
    fn watchlist_add_and_remove_toggle_clears_planned_cleanly() {
        let mut store = LibraryStore::default();

        // 1. Add fresh movie to library -> Planned + in_stremio_library
        let added = store
            .set_in_stremio_library(
                "tt15239678",
                "movie",
                "Dune: Part Two",
                None,
                None,
                Some("2024".into()),
                Some("8.5".into()),
                true,
            )
            .expect("added");
        assert!(added.in_stremio_library);
        assert_eq!(added.status, Some(WatchStatus::Planned));

        // Remove immediately -> clears Planned and removes empty record so is_in_library() flips false!
        let removed = store
            .set_in_stremio_library(
                "tt15239678",
                "movie",
                "Dune: Part Two",
                None,
                None,
                None,
                None,
                false,
            )
            .expect("removed snapshot");
        assert!(!removed.in_stremio_library);
        assert_eq!(removed.status, None);
        assert!(store.get("tt15239678").is_none());

        // 2. Planned + Favorite -> removing from library clears Planned but keeps Favorite record
        store.set_in_stremio_library(
            "tt0133093",
            "movie",
            "The Matrix",
            None,
            None,
            None,
            None,
            true,
        );
        store.toggle_favorite("tt0133093", "movie", "The Matrix", None, None);
        store.set_in_stremio_library(
            "tt0133093",
            "movie",
            "The Matrix",
            None,
            None,
            None,
            None,
            false,
        );
        let kept_fav = store.get("tt0133093").expect("favorite entry retained");
        assert!(!kept_fav.in_stremio_library);
        assert_eq!(kept_fav.status, None);
        assert!(kept_fav.favorite);

        // 3. Planned with real resume progress (>= 1.0s) or watched episodes preserves Planned status
        store.set_in_stremio_library(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            None,
            None,
            true,
        );
        store
            .entries
            .get_mut("tt12637874")
            .unwrap()
            .watched_episodes
            .insert(episode_key(1, 1));
        store.set_in_stremio_library(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            None,
            None,
            false,
        );
        let with_eps = store.get("tt12637874").expect("entry with watched_episodes retained");
        assert!(!with_eps.in_stremio_library);
        assert_eq!(with_eps.status, Some(WatchStatus::Planned));
    }

    #[test]
    fn backup_merge_preserves_newer_episode_resume_unions_watched_and_merges_history() {
        use crate::api::stremio::parse_rfc3339_utc;

        let t1 = parse_rfc3339_utc("2026-02-01T10:00:00Z").unwrap();
        let t2 = parse_rfc3339_utc("2026-02-02T10:00:00Z").unwrap();
        let t3 = parse_rfc3339_utc("2026-02-03T10:00:00Z").unwrap();

        // Case A: local at S1E3 (45:00 / 50:00), incoming advances to S1E4 (05:00 / 46:40)
        let mut local = LibraryStore::default();
        local.update_playback_progress(
            "tt11280740",
            "series",
            "Severance",
            None,
            None,
            Some(1),
            Some(3),
            2700.0,
            3000.0,
        );
        {
            let e = local.entries.get_mut("tt11280740").unwrap();
            e.watched_episodes.insert(episode_key(1, 1));
            e.watched_episodes.insert(episode_key(1, 2));
            e.updated_at = t1;
            e.last_watched_at = Some(t1);
        }

        let mut incoming = LibraryStore::default();
        incoming.update_playback_progress(
            "tt11280740",
            "series",
            "Severance",
            None,
            None,
            Some(1),
            Some(4),
            300.0,
            2800.0,
        );
        {
            let e = incoming.entries.get_mut("tt11280740").unwrap();
            e.watched_episodes.insert(episode_key(1, 3));
            e.updated_at = t2;
            e.last_watched_at = Some(t2);
        }

        // Case B: local already ahead on S2E2 (04:00), incoming older backup on S2E1 (42:00)
        local.update_playback_progress(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            Some(2),
            Some(2),
            240.0,
            3200.0,
        );
        incoming.update_playback_progress(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            Some(2),
            Some(1),
            2520.0,
            3100.0,
        );

        // Case C: same episode S1E5 -> should take .max() resume position
        local.update_playback_progress(
            "tt0903747",
            "series",
            "Breaking Bad",
            None,
            None,
            Some(1),
            Some(5),
            600.0,
            2900.0,
        );
        incoming.update_playback_progress(
            "tt0903747",
            "series",
            "Breaking Bad",
            None,
            None,
            Some(1),
            Some(5),
            1500.0,
            2950.0,
        );

        // Seed colliding & distinct watch_history entries
        local.clear_watch_history();
        incoming.clear_watch_history();
        local.record_watch_history_entry(WatchHistoryEntry {
            id: "tt11280740".into(),
            media_type: "series".into(),
            title: "Severance".into(),
            poster: None,
            season: Some(1),
            episode: Some(3),
            episode_title: Some("In Perpetuity".into()),
            position_sec: 1200.0,
            duration_sec: 3000.0,
            watched_at: t1,
        });
        incoming.record_watch_history_entry(WatchHistoryEntry {
            id: "tt11280740".into(),
            media_type: "series".into(),
            title: "Severance".into(),
            poster: None,
            season: Some(1),
            episode: Some(3),
            episode_title: None,
            position_sec: 2700.0,
            duration_sec: 3000.0,
            watched_at: t2,
        });
        incoming.record_watch_history_entry(WatchHistoryEntry {
            id: "tt15239678".into(),
            media_type: "movie".into(),
            title: "Dune: Part Two".into(),
            poster: None,
            season: None,
            episode: None,
            episode_title: None,
            position_sec: 4200.0,
            duration_sec: 9960.0,
            watched_at: t3,
        });

        local.merge_from_backup(incoming);

        let sev = local.get("tt11280740").unwrap();
        assert_eq!(sev.last_season, Some(1));
        assert_eq!(sev.last_episode_num, Some(4));
        assert!((sev.resume_position_sec - 300.0).abs() < 0.01);
        assert!((sev.duration_sec - 2800.0).abs() < 0.01);
        assert!(sev.watched_episodes.contains("S1E1"));
        assert!(sev.watched_episodes.contains("S1E2"));
        assert!(sev.watched_episodes.contains("S1E3"));

        let fallout = local.get("tt12637874").unwrap();
        assert_eq!(fallout.last_season, Some(2));
        assert_eq!(fallout.last_episode_num, Some(2));
        assert!((fallout.resume_position_sec - 240.0).abs() < 0.01);
        assert!((fallout.duration_sec - 3200.0).abs() < 0.01);

        let bb = local.get("tt0903747").unwrap();
        assert!((bb.resume_position_sec - 1500.0).abs() < 0.01);
        assert!((bb.duration_sec - 2950.0).abs() < 0.01);

        // Merged watch_history is deduped, newest-first, and preserves episode_title!
        assert_eq!(local.watch_history.len(), 2);
        assert_eq!(local.watch_history[0].id, "tt15239678");
        assert_eq!(local.watch_history[1].id, "tt11280740");
        assert!((local.watch_history[1].position_sec - 2700.0).abs() < 0.01);
        assert_eq!(
            local.watch_history[1].episode_title.as_deref(),
            Some("In Perpetuity")
        );
    }

    #[test]
    fn per_episode_whole_season_watched_toggle_auto_mark_and_legacy_fallback() {
        let mut store = LibraryStore::default();

        // 1. Auto-mark on >= 90% with duration > 30s
        store.update_playback_progress(
            "tt11280740",
            "series",
            "Severance",
            None,
            None,
            Some(1),
            Some(1),
            2750.0,
            3000.0,
        );
        assert!(store.is_episode_watched("tt11280740", 1, 1));
        assert!(!store.is_episode_watched("tt11280740", 1, 2));

        // Mid-episode (< 90%) does NOT auto-mark S1E2
        store.update_playback_progress(
            "tt11280740",
            "series",
            "Severance",
            None,
            None,
            Some(1),
            Some(2),
            1200.0,
            3000.0,
        );
        assert!(!store.is_episode_watched("tt11280740", 1, 2));

        // Manual toggle S1E2 ON -> returns true, OFF -> returns false
        assert!(store.toggle_episode_watched("tt11280740", "series", "Severance", None, 1, 2));
        assert!(store.is_episode_watched("tt11280740", 1, 2));
        assert!(!store.toggle_episode_watched("tt11280740", "series", "Severance", None, 1, 2));
        assert!(!store.is_episode_watched("tt11280740", 1, 2));

        // Whole-season mark watched & unwatched
        let season1 = [1, 2, 3, 4];
        assert!(!store.is_season_all_watched("tt11280740", 1, &season1));
        assert!(!store.is_season_all_watched("tt11280740", 1, &[]));
        store.set_season_watched("tt11280740", "series", "Severance", None, 1, &season1, true);
        assert!(store.is_season_all_watched("tt11280740", 1, &season1));
        for ep in season1 {
            assert!(store.is_episode_watched("tt11280740", 1, ep));
        }
        store.set_season_watched("tt11280740", "series", "Severance", None, 1, &season1, false);
        assert!(!store.is_season_all_watched("tt11280740", 1, &season1));

        // 2. Legacy entry (watched_episodes empty) with (last_season=2, last_episode_num=3)
        store.set_status(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Watching),
        );
        {
            let e = store.entries.get_mut("tt12637874").unwrap();
            e.last_season = Some(2);
            e.last_episode_num = Some(3);
            e.resume_position_sec = 3.0; // 3-second accidental open!
            e.duration_sec = 3000.0;
        }
        // Strictly earlier episodes watched via legacy fallback; 3s current ep NOT watched!
        assert!(store.is_episode_watched("tt12637874", 1, 8));
        assert!(store.is_episode_watched("tt12637874", 2, 1));
        assert!(store.is_episode_watched("tt12637874", 2, 2));
        assert!(!store.is_episode_watched("tt12637874", 2, 3));
        assert!(!store.is_episode_watched("tt12637874", 2, 4));

        // Toggling S2E2 off on legacy entry cleanly flips S2E2 false while preserving S2E1!
        assert!(!store.toggle_episode_watched("tt12637874", "series", "Fallout", None, 2, 2));
        assert!(!store.is_episode_watched("tt12637874", 2, 2));
        assert!(store.is_episode_watched("tt12637874", 2, 1));
    }

    #[test]
    fn watch_history_records_dedups_caps_at_200_and_persists_in_backup() {
        let mut store = LibraryStore::default();

        // < 15s playback is ignored for watch_history
        store.update_playback_progress(
            "tt0000001",
            "movie",
            "Too Short",
            None,
            None,
            None,
            None,
            10.0,
            3600.0,
        );
        assert!(store.watch_history.is_empty());

        // >= 15s playback records chronological history
        for i in 1..=210u32 {
            let id = format!("tt{:07}", 1000 + i);
            store.update_playback_progress(
                &id,
                "movie",
                &format!("Movie {i}"),
                None,
                None,
                None,
                None,
                120.0,
                5400.0,
            );
        }
        assert_eq!(store.watch_history.len(), MAX_WATCH_HISTORY);
        assert_eq!(store.watch_history[0].id, "tt0001210");
        assert_eq!(
            store.counts().count_for_tab(LibraryFilterTab::History),
            MAX_WATCH_HISTORY
        );
        assert_eq!(LibraryFilterTab::History.label_tr(), "Geçmiş");

        // Re-watching an older entry moves it back to index 0 without duplicating
        store.update_playback_progress(
            "tt0001100",
            "movie",
            "Movie 100",
            None,
            None,
            None,
            None,
            900.0,
            5400.0,
        );
        assert_eq!(store.watch_history.len(), MAX_WATCH_HISTORY);
        assert_eq!(store.watch_history[0].id, "tt0001100");
        assert!((store.watch_history[0].position_sec - 900.0).abs() < 0.01);
        assert_eq!(
            store
                .watch_history
                .iter()
                .filter(|h| h.id == "tt0001100")
                .count(),
            1
        );

        // Backup export + import preserves watch_history losslessly
        let exported = export_backup_json(&AppConfig::default(), &store).expect("export");
        let imported = import_backup_json(&exported).expect("import");
        assert_eq!(imported.library.watch_history.len(), MAX_WATCH_HISTORY);
        assert_eq!(imported.library.watch_history[0].id, "tt0001100");

        // Remove single entry & clear all
        store.remove_watch_history_entry("tt0001100", None, None);
        assert_eq!(store.watch_history.len(), MAX_WATCH_HISTORY - 1);
        assert!(!store.watch_history.iter().any(|h| h.id == "tt0001100"));

        store.clear_watch_history();
        assert!(store.watch_history.is_empty());
        assert_eq!(store.counts().history, 0);
    }

    #[test]
    fn remove_and_restore_continue_watching_preserves_metadata_clears_on_fresh_play_and_respects_cloud_and_backup()
    {
        use crate::api::stremio::{parse_rfc3339_utc, CloudWatchState};

        let t_old = parse_rfc3339_utc("2026-01-10T10:00:00Z").unwrap();
        let t_hide = parse_rfc3339_utc("2026-02-01T12:00:00Z").unwrap();
        let t_newer = parse_rfc3339_utc("2026-02-15T18:00:00Z").unwrap();

        let mut store = LibraryStore::default();
        let col = store.create_collection("Favori Diziler").unwrap();

        // 1. Saved Stremio library series with favorite, rating, collection, watched_episodes & bookmark
        store.set_in_stremio_library(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            None,
            Some("2022".into()),
            Some("8.0".into()),
            true,
        );
        store.toggle_favorite("tt16358384", "series", "Tulsa King", None, None);
        store.set_rating("tt16358384", "series", "Tulsa King", Some(9));
        store.toggle_collection("tt16358384", "series", "Tulsa King", None, &col.id);
        store.update_playback_progress(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            None,
            Some(1),
            Some(1),
            2800.0,
            3000.0,
        );
        store.update_playback_progress(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            None,
            Some(1),
            Some(2),
            900.0,
            3000.0,
        );
        let bm = store.add_scene_bookmark(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            Some(1),
            Some(2),
            615.0,
            "Harika Sahne".into(),
        );
        assert!(store.get("tt16358384").unwrap().is_continue_watching());

        // Remove from Continue Watching
        let snap = store
            .remove_from_continue_watching("tt16358384")
            .expect("snapshot captured");
        assert!((snap.resume_position_sec - 900.0).abs() < 0.01);
        assert_eq!(snap.status, Some(WatchStatus::Watching));

        let hidden = store.get("tt16358384").unwrap();
        assert!(!hidden.is_continue_watching());
        assert!(hidden.hidden_from_continue_at.is_some());
        assert!((hidden.resume_position_sec - 0.0).abs() < f64::EPSILON);
        assert!(!hidden.stremio_temp);
        assert_eq!(
            hidden.status,
            Some(WatchStatus::Planned),
            "in_stremio_library Watching entry must demote to Planned"
        );
        // Preserved metadata
        assert!(hidden.in_stremio_library);
        assert!(hidden.favorite);
        assert_eq!(hidden.rating, Some(9));
        assert!(hidden.collections.contains(&col.id));
        assert!(hidden.watched_episodes.contains("S1E1"));
        assert_eq!(hidden.bookmarks.len(), 1);
        assert_eq!(hidden.bookmarks[0].id, bm.id);
        assert_eq!(hidden.to_cloud_put_item(false).state.time_offset, 0);

        // 1-click Undo restores exact prior Continue Watching state
        assert!(store.restore_to_continue_watching("tt16358384", snap.clone()));
        let restored = store.get("tt16358384").unwrap();
        assert!(restored.is_continue_watching());
        assert!(restored.hidden_from_continue_at.is_none());
        assert!((restored.resume_position_sec - 900.0).abs() < 0.01);
        assert_eq!(restored.status, Some(WatchStatus::Watching));

        // 2. Non-library stremio_temp item demotes Watching -> None and stays hidden
        store.update_playback_progress(
            "tt0903747",
            "series",
            "Breaking Bad",
            None,
            None,
            Some(2),
            Some(3),
            1200.0,
            2800.0,
        );
        assert!(store.get("tt0903747").unwrap().stremio_temp);
        let bb_snap = store
            .remove_from_continue_watching("tt0903747")
            .expect("bb snapshot");
        let bb_hidden = store.get("tt0903747").unwrap();
        assert!(!bb_hidden.is_continue_watching());
        assert!(!bb_hidden.stremio_temp);
        assert_eq!(bb_hidden.status, None);

        // Accidental < 5s playback probe does NOT clear hidden_from_continue_at
        store.update_playback_progress(
            "tt0903747",
            "series",
            "Breaking Bad",
            None,
            None,
            Some(2),
            Some(3),
            2.5,
            2800.0,
        );
        assert!(!store.get("tt0903747").unwrap().is_continue_watching());
        assert!(store.get("tt0903747").unwrap().hidden_from_continue_at.is_some());

        // Genuine fresh playback (>= 5.0s) clears hidden_from_continue_at and re-enters CW!
        store.update_playback_progress(
            "tt0903747",
            "series",
            "Breaking Bad",
            None,
            None,
            Some(2),
            Some(3),
            35.0,
            2800.0,
        );
        let bb_resumed = store.get("tt0903747").unwrap();
        assert!(bb_resumed.hidden_from_continue_at.is_none());
        assert!(bb_resumed.is_continue_watching());
        assert!((bb_resumed.resume_position_sec - 35.0).abs() < 0.01);
        assert!(store.restore_to_continue_watching("tt0903747", bb_snap));

        // 3. Cloud sync merge respects hidden_from_continue_at unless cloud last_watched is strictly newer
        store.remove_from_continue_watching("tt16358384");
        {
            let e = store.entries.get_mut("tt16358384").unwrap();
            e.hidden_from_continue_at = Some(t_hide);
            e.last_watched_at = Some(t_old);
            e.updated_at = t_hide;
        }
        let stale_cloud = vec![CloudLibraryItem {
            id: "tt16358384".into(),
            name: "Tulsa King".into(),
            media_type: "series".into(),
            poster: None,
            poster_shape: None,
            background: None,
            year: Some("2022".into()),
            removed: false,
            temp: false,
            ctime: Some(t_old),
            mtime: Some(t_hide),
            state: CloudWatchState {
                last_watched: Some(t_old),
                video_id: Some("tt16358384:1:2".into()),
                time_offset: 900_000,
                duration: 3_000_000,
                time_watched: 900_000,
                overall_time_watched: 900_000,
                times_watched: 0,
                flagged_watched: false,
                watched: None,
                no_notif: false,
            },
        }];
        store.merge_cloud_items(&stale_cloud);
        let after_stale = store.get("tt16358384").unwrap();
        assert!(!after_stale.is_continue_watching());
        assert_eq!(after_stale.hidden_from_continue_at, Some(t_hide));
        assert!((after_stale.resume_position_sec - 0.0).abs() < f64::EPSILON);

        // Stale backup merge ALSO respects hidden_from_continue_at
        let mut stale_backup = LibraryStore::default();
        stale_backup.update_playback_progress(
            "tt16358384",
            "series",
            "Tulsa King",
            None,
            None,
            Some(1),
            Some(2),
            1100.0,
            3000.0,
        );
        {
            let e = stale_backup.entries.get_mut("tt16358384").unwrap();
            e.last_watched_at = Some(t_old);
            e.updated_at = t_old;
        }
        store.merge_from_backup(stale_backup);
        let after_stale_backup = store.get("tt16358384").unwrap();
        assert!(!after_stale_backup.is_continue_watching());
        assert_eq!(after_stale_backup.hidden_from_continue_at, Some(t_hide));
        assert!((after_stale_backup.resume_position_sec - 0.0).abs() < f64::EPSILON);

        // Strictly newer cloud last_watched (> hidden_from_continue_at) un-hides Continue Watching!
        let newer_cloud = vec![CloudLibraryItem {
            id: "tt16358384".into(),
            name: "Tulsa King".into(),
            media_type: "series".into(),
            poster: None,
            poster_shape: None,
            background: None,
            year: Some("2022".into()),
            removed: false,
            temp: false,
            ctime: Some(t_old),
            mtime: Some(t_newer),
            state: CloudWatchState {
                last_watched: Some(t_newer),
                video_id: Some("tt16358384:1:3".into()),
                time_offset: 750_000,
                duration: 3_000_000,
                time_watched: 750_000,
                overall_time_watched: 1_650_000,
                times_watched: 0,
                flagged_watched: false,
                watched: None,
                no_notif: false,
            },
        }];
        store.merge_cloud_items(&newer_cloud);
        let after_newer = store.get("tt16358384").unwrap();
        assert!(after_newer.hidden_from_continue_at.is_none());
        assert!(after_newer.is_continue_watching());
        assert!((after_newer.resume_position_sec - 750.0).abs() < 0.01);
        assert_eq!(after_newer.last_episode.as_deref(), Some("S1 E3"));

        // Hidden entry with last_watched_at == None stays hidden even after updated_at changes
        let mut no_lw_store = LibraryStore::default();
        no_lw_store.set_status(
            "tt0133093",
            "movie",
            "The Matrix",
            None,
            None,
            None,
            None,
            Some(WatchStatus::Watching),
        );
        no_lw_store.entries.get_mut("tt0133093").unwrap().last_watched_at = None;
        no_lw_store.remove_from_continue_watching("tt0133093");
        no_lw_store.toggle_favorite("tt0133093", "movie", "The Matrix", None, None);
        assert!(!no_lw_store.get("tt0133093").unwrap().is_continue_watching());
    }

    #[test]
    fn scene_bookmarks_add_dedup_cap_remove_filter_and_backup_merge() {
        use crate::api::stremio::parse_rfc3339_utc;

        let mut store = LibraryStore::default();

        // 1. Add movie bookmarks (unsorted order) + empty label fallback
        let b1 = store.add_scene_bookmark(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            2538.0,
            "".into(),
        );
        assert_eq!(b1.label, "Sahne · 42:18");

        let b2 = store.add_scene_bookmark(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            310.0,
            "Solucan Sürüşü".into(),
        );
        assert_eq!(b2.label, "Solucan Sürüşü");

        // 2. Dedup within +-3.0s on same (season, episode) updates existing bookmark
        let b2_dedup = store.add_scene_bookmark(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            312.8,
            "Solucan Sürüşü (Güncel)".into(),
        );
        assert_eq!(b2_dedup.id, b2.id);
        let movie_bms = store.bookmarks_for_video("tt15239678", None, None);
        assert_eq!(movie_bms.len(), 2);
        assert!((movie_bms[0].position_sec - 312.8).abs() < 0.01);
        assert_eq!(movie_bms[0].label, "Solucan Sürüşü (Güncel)");
        assert!((movie_bms[1].position_sec - 2538.0).abs() < 0.01);

        // 3. Separate series episodes stay isolated in bookmarks_for_video and sorted by (season, episode, position_sec)
        store.add_scene_bookmark(
            "tt11280740",
            "series",
            "Severance",
            None,
            Some(2),
            Some(1),
            120.0,
            "S2E1 Intro".into(),
        );
        store.add_scene_bookmark(
            "tt11280740",
            "series",
            "Severance",
            None,
            Some(1),
            Some(9),
            1800.0,
            "Final".into(),
        );
        store.add_scene_bookmark(
            "tt11280740",
            "series",
            "Severance",
            None,
            Some(1),
            Some(9),
            400.0,
            "Başlangıç".into(),
        );
        let s1e9 = store.bookmarks_for_video("tt11280740", Some(1), Some(9));
        assert_eq!(s1e9.len(), 2);
        assert!((s1e9[0].position_sec - 400.0).abs() < 0.01);
        assert!((s1e9[1].position_sec - 1800.0).abs() < 0.01);
        let s2e1 = store.bookmarks_for_video("tt11280740", Some(2), Some(1));
        assert_eq!(s2e1.len(), 1);
        // Entry-level bookmarks sorted by (season, episode, position_sec)
        let all_sev = &store.get("tt11280740").unwrap().bookmarks;
        assert_eq!(all_sev[0].season, Some(1));
        assert_eq!(all_sev[0].episode, Some(9));
        assert!((all_sev[0].position_sec - 400.0).abs() < 0.01);
        assert_eq!(all_sev[2].season, Some(2));

        // 4. Cap at MAX_SCENE_BOOKMARKS_PER_TITLE = 20 per title
        for i in 0..25u32 {
            let pos = (i as f64) * 30.0 + 10.0;
            store.add_scene_bookmark(
                "tt0133093",
                "movie",
                "The Matrix",
                None,
                None,
                None,
                pos,
                format!("Sahne {i}"),
            );
        }
        let matrix_bms = store.bookmarks_for_video("tt0133093", None, None);
        assert_eq!(matrix_bms.len(), MAX_SCENE_BOOKMARKS_PER_TITLE);
        for w in matrix_bms.windows(2) {
            assert!(w[0].position_sec <= w[1].position_sec);
        }

        // 5. Remove bookmark (and cleanup when record becomes empty)
        assert!(store.remove_scene_bookmark("tt15239678", &b1.id));
        assert!(!store.remove_scene_bookmark("tt15239678", "nonexistent"));
        assert_eq!(store.bookmarks_for_video("tt15239678", None, None).len(), 1);
        assert!(store.remove_scene_bookmark("tt15239678", &b2.id));
        assert!(
            store.get("tt15239678").is_none(),
            "removing last bookmark on empty record cleans up entry"
        );

        // 6. merge_from_backup unions bookmarks, dedups +-3s, caps at 20, and sorts
        let t1 = parse_rfc3339_utc("2026-01-01T10:00:00Z").unwrap();
        let t2 = parse_rfc3339_utc("2026-02-01T10:00:00Z").unwrap();
        let mut local = LibraryStore::default();
        let mut incoming = LibraryStore::default();

        local.add_scene_bookmark(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            500.0,
            "Eski Etiket".into(),
        );
        local.entries.get_mut("tt15239678").unwrap().bookmarks[0].created_at = t1;

        incoming.add_scene_bookmark(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            502.0, // within +-3s -> dedup & newer wins
            "Yeni Etiket".into(),
        );
        incoming.add_scene_bookmark(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            120.0,
            "Açılış".into(),
        );
        for b in &mut incoming.entries.get_mut("tt15239678").unwrap().bookmarks {
            b.created_at = t2;
        }

        local.merge_from_backup(incoming);
        let merged_bms = local.bookmarks_for_video("tt15239678", None, None);
        assert_eq!(merged_bms.len(), 2);
        assert!((merged_bms[0].position_sec - 120.0).abs() < 0.01);
        assert_eq!(merged_bms[0].label, "Açılış");
        assert!((merged_bms[1].position_sec - 502.0).abs() < 0.01);
        assert_eq!(merged_bms[1].label, "Yeni Etiket");
    }
}
