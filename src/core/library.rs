use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::api::stremio::{
    format_stremio_episode_tag, metahub_background_url, metahub_poster_url, parse_runtime_minutes,
    parse_stremio_video_id, CatalogCache, CloudLibraryItem, CloudLibraryPutItem,
    CloudLibraryPutState, EnrichedMetaPatch, MetaDetail, MetaSummary,
};
use crate::core::config::{app_data_dir, AppConfig};

/// Returns `%APPDATA%\aether-gpui\library.json`.
pub fn library_file_path() -> PathBuf {
    app_data_dir().join("library.json")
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

    pub fn is_continue_watching(&self) -> bool {
        if self.status == Some(WatchStatus::Dropped) {
            return false;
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
        self.favorite || self.rating.is_some() || !self.collections.is_empty()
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
        }
    }
}

impl LibraryStore {
    pub fn load() -> Self {
        Self::load_from(&library_file_path())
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
        self.save_to(&library_file_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create library dir {}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)
            .with_context(|| format!("failed to write library {}", path.display()))?;
        Ok(())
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
        let entry = self.ensure_entry_mut(&id, media_type, title, poster, background, None, None)?;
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
        if position_sec.is_finite() && position_sec >= 0.0 {
            let pos_ms = (position_sec * 1000.0).round() as u64;
            entry.resume_position_sec = position_sec;
            entry.time_watched_ms = entry.time_watched_ms.max(pos_ms);
            entry.overall_time_watched_ms = entry.overall_time_watched_ms.max(pos_ms);
        }
        if duration_sec.is_finite() && duration_sec > 0.0 {
            entry.duration_sec = duration_sec;
        }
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
        let now = Utc::now();
        entry.last_watched_at = Some(now);
        entry.updated_at = now;
        Some(entry.clone())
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

                existing.in_stremio_library = is_saved_library;
                existing.stremio_temp = is_active_temp && !is_saved_library;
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
                existing.last_watched_at = match (existing.last_watched_at, item.state.last_watched)
                {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };

                if cloud_is_newer || existing.stremio_video_id.is_none() {
                    if item.state.video_id.is_some() {
                        existing.stremio_video_id = item.state.video_id.clone();
                    }
                    if let Some((s, e)) = parsed_ep {
                        existing.last_season = Some(s);
                        existing.last_episode_num = Some(e);
                        existing.last_episode = last_ep_tag;
                    }
                }

                if cloud_is_newer {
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
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = export_backup_json(config, library)?;
    fs::write(path, json)?;
    Ok(())
}

pub fn import_backup_from_file(path: &Path) -> Result<AetherBackup> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read backup file {}", path.display()))?;
    import_backup_json(&raw)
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
}
