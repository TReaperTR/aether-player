use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, NaiveDate, Utc, Weekday};
use futures::future::join_all;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;

use crate::api::stremio::{MetaDetail, StremioClient};
use crate::core::config::app_data_dir;
use crate::core::library::{LibraryEntry, LibraryStore, WatchStatus};

pub const CALENDAR_CACHE_TTL_HOURS: i64 = 6;
pub const CALENDAR_MAX_SERIES: usize = 30;
pub const CALENDAR_MAX_CONCURRENCY: usize = 8;
pub const CALENDAR_SERIES_TIMEOUT_SECS: u64 = 6;
pub const CALENDAR_RECENT_DAYS: i64 = 7;
pub const CALENDAR_UPCOMING_MAX_DAYS: i64 = 60;
pub const CALENDAR_CATCHUP_DAYS: i64 = 30;

const CACHE_WINDOW_PAST_DAYS: i64 = 35;
const CACHE_WINDOW_FUTURE_DAYS: i64 = 90;
const CACHE_PRUNE_AGE_DAYS: i64 = 7;

/// Returns `%APPDATA%\aether-gpui\calendar_cache.json`.
pub fn calendar_cache_path() -> PathBuf {
    app_data_dir().join("calendar_cache.json")
}

// ============================================================================
// PUBLIC MODELS
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalendarBucket {
    Recent7Days,
    Upcoming60Days,
    Catchup30Days,
}

impl CalendarBucket {
    pub fn label_tr(self) -> &'static str {
        match self {
            CalendarBucket::Recent7Days => "Yeni Yayınlandı (Son 7 Gün)",
            CalendarBucket::Upcoming60Days => "Bu Hafta & Yaklaşanlar",
            CalendarBucket::Catchup30Days => "Son Yayınlananlar (Son 30 Gün)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarEpisodeItem {
    pub series_id: String,
    pub series_title: String,
    pub poster: Option<String>,
    pub background: Option<String>,
    pub season: u32,
    pub episode: u32,
    pub ep_id: String,
    pub ep_title: String,
    pub overview: Option<String>,
    pub thumbnail: Option<String>,
    pub air_date: NaiveDate,
    pub days_delta: i64,
    pub bucket: CalendarBucket,
    pub countdown_tr: String,
    pub is_watched: bool,
}

impl CalendarEpisodeItem {
    pub fn episode_tag(&self) -> String {
        format!("S{} E{}", self.season, self.episode)
    }

    pub fn effective_still(&self) -> Option<&str> {
        self.thumbnail
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.background.as_deref().filter(|s| !s.trim().is_empty()))
            .or_else(|| self.poster.as_deref().filter(|s| !s.trim().is_empty()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CalendarDaySummary {
    pub date: NaiveDate,
    pub weekday_short_tr: &'static str,
    pub day_num: u32,
    pub count: usize,
    pub has_unwatched: bool,
    pub is_today: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarSchedule {
    pub recent_7d: Vec<CalendarEpisodeItem>,
    pub upcoming_60d: Vec<CalendarEpisodeItem>,
    pub catchup_30d: Vec<CalendarEpisodeItem>,
    pub week_strip: Vec<CalendarDaySummary>,
    pub unwatched_recent_count: usize,
    pub far_future_count: usize,
    pub tracked_series_count: usize,
    pub updated_at: DateTime<Utc>,
}

impl Default for CalendarSchedule {
    fn default() -> Self {
        let today = Local::now().date_naive();
        Self {
            recent_7d: Vec::new(),
            upcoming_60d: Vec::new(),
            catchup_30d: Vec::new(),
            week_strip: build_week_strip(today, &[], &[]),
            unwatched_recent_count: 0,
            far_future_count: 0,
            tracked_series_count: 0,
            updated_at: Utc::now(),
        }
    }
}

impl CalendarSchedule {
    pub fn is_empty(&self) -> bool {
        self.recent_7d.is_empty() && self.upcoming_60d.is_empty() && self.catchup_30d.is_empty()
    }

    pub fn total_episode_count(&self) -> usize {
        self.recent_7d.len() + self.upcoming_60d.len() + self.catchup_30d.len()
    }

    pub fn episodes_on_date(
        &self,
        date: NaiveDate,
        hide_watched: bool,
    ) -> Vec<&CalendarEpisodeItem> {
        self.recent_7d
            .iter()
            .chain(self.upcoming_60d.iter())
            .chain(self.catchup_30d.iter())
            .filter(|ep| ep.air_date == date && (!hide_watched || !ep.is_watched))
            .collect()
    }
}

// ============================================================================
// PERSISTENT 6-HOUR SERIES SCHEDULE CACHE
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedEpisodeSlot {
    pub id: String,
    pub season: u32,
    pub episode: u32,
    pub title: String,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub thumbnail: Option<String>,
    pub air_date: NaiveDate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSeriesSchedule {
    pub fetched_at: DateTime<Utc>,
    pub series_id: String,
    pub title: String,
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub background: Option<String>,
    #[serde(default)]
    pub episodes: Vec<CachedEpisodeSlot>,
    #[serde(default)]
    pub beyond_window_future_count: usize,
}

impl CachedSeriesSchedule {
    /// Extracts a lightweight schedule snapshot from a Cinemeta `MetaDetail`:
    /// - Strictly filters `ep.season > 0 && ep.episode > 0` (blocks Season 0 promo specials flood!).
    /// - Retains only episodes within `-35d..=+90d` so `calendar_cache.json` stays tiny (~30KB).
    /// - Counts episodes beyond `+90d` into `beyond_window_future_count`.
    pub fn from_meta_detail(detail: &MetaDetail, today: NaiveDate, now: DateTime<Utc>) -> Self {
        let mut episodes = Vec::new();
        let mut beyond_window_future_count = 0usize;
        let mut seen = HashSet::new();

        for ep in &detail.episodes {
            if ep.season == 0 || ep.episode == 0 {
                continue;
            }
            let Some(air_date) = ep.released.as_deref().and_then(parse_episode_air_date) else {
                continue;
            };
            if !seen.insert((ep.season, ep.episode)) {
                continue;
            }
            let delta = (air_date - today).num_days();
            if (-CACHE_WINDOW_PAST_DAYS..=CACHE_WINDOW_FUTURE_DAYS).contains(&delta) {
                let ep_id = if ep.id.trim().is_empty() {
                    format!("{}:{}:{}", detail.id, ep.season, ep.episode)
                } else {
                    ep.id.clone()
                };
                episodes.push(CachedEpisodeSlot {
                    id: ep_id,
                    season: ep.season,
                    episode: ep.episode,
                    title: ep.title.trim().to_string(),
                    overview: ep.overview.clone(),
                    thumbnail: ep.thumbnail.clone(),
                    air_date,
                });
            } else if delta > CACHE_WINDOW_FUTURE_DAYS {
                beyond_window_future_count += 1;
            }
        }

        Self {
            fetched_at: now,
            series_id: detail.id.clone(),
            title: detail.name.clone(),
            poster: detail.poster.clone(),
            background: detail.background.clone(),
            episodes,
            beyond_window_future_count,
        }
    }

    pub fn is_fresh_at(&self, now: DateTime<Utc>) -> bool {
        let age = now.signed_duration_since(self.fetched_at);
        age >= ChronoDuration::zero() && age < ChronoDuration::hours(CALENDAR_CACHE_TTL_HOURS)
    }
}

fn default_calendar_cache_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CalendarCacheDisk {
    #[serde(default = "default_calendar_cache_version")]
    pub version: u32,
    #[serde(default)]
    pub series: HashMap<String, CachedSeriesSchedule>,
}

impl Default for CalendarCacheDisk {
    fn default() -> Self {
        Self {
            version: default_calendar_cache_version(),
            series: HashMap::new(),
        }
    }
}

impl CalendarCacheDisk {
    pub fn load() -> Self {
        Self::load_from(&calendar_cache_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str::<CalendarCacheDisk>(&raw).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&calendar_cache_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create calendar cache dir {}", parent.display()))?;
        }
        let json = serde_json::to_string(self)?;
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp);
        fs::write(path, json)
            .with_context(|| format!("failed to write calendar cache {}", path.display()))?;
        Ok(())
    }
}

// ============================================================================
// DATE PARSING & TURKISH FORMATTING HELPERS
// ============================================================================

/// Parses a Cinemeta episode release timestamp (RFC3339 UTC converted to local `NaiveDate`,
/// with `"YYYY-MM-DD"` fallback).
pub fn parse_episode_air_date(raw: &str) -> Option<NaiveDate> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Local).date_naive());
    }
    if let Ok(date) = NaiveDate::parse_from_str(trimmed, "%Y-%m-%d") {
        return Some(date);
    }
    if trimmed.len() >= 10 {
        if let Some(prefix) = trimmed.get(..10) {
            if let Ok(date) = NaiveDate::parse_from_str(prefix, "%Y-%m-%d") {
                return Some(date);
            }
        }
    }
    None
}

pub fn turkish_weekday_short(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Mon => "Pzt",
        Weekday::Tue => "Sal",
        Weekday::Wed => "Çar",
        Weekday::Thu => "Per",
        Weekday::Fri => "Cum",
        Weekday::Sat => "Cmt",
        Weekday::Sun => "Paz",
    }
}

pub fn turkish_month_short(month: u32) -> &'static str {
    match month {
        1 => "Oca",
        2 => "Şub",
        3 => "Mar",
        4 => "Nis",
        5 => "May",
        6 => "Haz",
        7 => "Tem",
        8 => "Ağu",
        9 => "Eyl",
        10 => "Eki",
        11 => "Kas",
        12 => "Ara",
        _ => "",
    }
}

/// Formats relative Turkish countdown/date labels:
/// `"Bugün"`, `"Dün"`, `"3 gün önce"`, `"Yarın"`, `"3 gün sonra"`, `"14 Oca"`, `"28 Şub"`.
pub fn format_countdown_tr(air_date: NaiveDate, today: NaiveDate) -> String {
    let delta = (air_date - today).num_days();
    match delta {
        0 => "Bugün".to_string(),
        -1 => "Dün".to_string(),
        -7..=-2 => format!("{} gün önce", -delta),
        1 => "Yarın".to_string(),
        2..=7 => format!("{delta} gün sonra"),
        _ => format!("{} {}", air_date.day(), turkish_month_short(air_date.month())),
    }
}

/// Determines whether a calendar episode has already been watched by consulting
/// `LibraryEntry::is_episode_watched(season, episode)` (per-episode `watched_episodes` set,
/// or legacy `(last_season, last_episode_num)` watermark with `>= 90%` / `flagged_watched` /
/// `Completed` guard — never marking a <=5s accidental open as watched).
pub fn is_calendar_episode_watched(
    entry: &LibraryEntry,
    season: u32,
    episode: u32,
    air_date: NaiveDate,
    today: NaiveDate,
) -> bool {
    if (air_date - today).num_days() > 0 {
        return false;
    }

    if entry.is_episode_watched(season, episode) {
        return true;
    }

    if !entry.watched_episodes.is_empty() {
        return false;
    }

    if entry.last_season.is_some() && entry.last_episode_num.is_some() {
        if (entry.status == Some(WatchStatus::Completed) || entry.flagged_watched)
            && entry.effective_last_watched().date_naive() >= air_date
        {
            return true;
        }
        return false;
    }

    entry.status == Some(WatchStatus::Completed) || entry.flagged_watched
}

fn build_week_strip(
    today: NaiveDate,
    recent_7d: &[CalendarEpisodeItem],
    upcoming_60d: &[CalendarEpisodeItem],
) -> Vec<CalendarDaySummary> {
    let monday = today - ChronoDuration::days(i64::from(today.weekday().num_days_from_monday()));
    let mut strip = Vec::with_capacity(7);

    for offset in 0..7i64 {
        let date = monday + ChronoDuration::days(offset);
        let mut count = 0usize;
        let mut has_unwatched = false;
        for ep in recent_7d.iter().chain(upcoming_60d.iter()) {
            if ep.air_date == date {
                count += 1;
                if !ep.is_watched {
                    has_unwatched = true;
                }
            }
        }
        strip.push(CalendarDaySummary {
            date,
            weekday_short_tr: turkish_weekday_short(date.weekday()),
            day_num: date.day(),
            count,
            has_unwatched,
            is_today: date == today,
        });
    }

    strip
}

// ============================================================================
// PURE SCHEDULE BUILDER (100% DETERMINISTIC OFFLINE)
// ============================================================================

/// Pure deterministic builder that merges tracked `LibraryEntry` series with cached episode slots
/// relative to `today`, producing all 3 buckets, the 7-day `Mon..Sun` week strip, unwatched badge
/// count, and quiet far-future (`> +60d`) counter.
pub fn build_calendar_schedule_from_cached(
    today: NaiveDate,
    entries: &[LibraryEntry],
    cached: &HashMap<String, CachedSeriesSchedule>,
) -> CalendarSchedule {
    let mut recent_7d = Vec::new();
    let mut upcoming_60d = Vec::new();
    let mut catchup_30d = Vec::new();
    let mut far_future_count = 0usize;
    let mut seen_episode_keys: HashSet<(String, u32, u32)> = HashSet::new();

    for entry in entries {
        if !entry.media_type.eq_ignore_ascii_case("series")
            || entry.status == Some(WatchStatus::Dropped)
            || entry.stremio_no_notif
        {
            continue;
        }
        let Some(sched) = cached.get(&entry.id) else {
            continue;
        };

        far_future_count += sched.beyond_window_future_count;

        let series_title = if !entry.title.trim().is_empty() && entry.title != entry.id {
            entry.title.clone()
        } else {
            sched.title.clone()
        };
        let poster = entry.poster.clone().or_else(|| sched.poster.clone());
        let background = entry.background.clone().or_else(|| sched.background.clone());

        for slot in &sched.episodes {
            // Strictly block Season 0 promo specials & malformed Episode 0 entries!
            if slot.season == 0 || slot.episode == 0 {
                continue;
            }
            if !seen_episode_keys.insert((entry.id.clone(), slot.season, slot.episode)) {
                continue;
            }

            let days_delta = (slot.air_date - today).num_days();
            let bucket = if (-CALENDAR_RECENT_DAYS..=0).contains(&days_delta) {
                CalendarBucket::Recent7Days
            } else if (1..=CALENDAR_UPCOMING_MAX_DAYS).contains(&days_delta) {
                CalendarBucket::Upcoming60Days
            } else if (-CALENDAR_CATCHUP_DAYS..=-CALENDAR_RECENT_DAYS - 1).contains(&days_delta) {
                CalendarBucket::Catchup30Days
            } else if days_delta > CALENDAR_UPCOMING_MAX_DAYS {
                far_future_count += 1;
                continue;
            } else {
                continue;
            };

            let is_watched =
                is_calendar_episode_watched(entry, slot.season, slot.episode, slot.air_date, today);
            let ep_id = if slot.id.trim().is_empty() {
                format!("{}:{}:{}", entry.id, slot.season, slot.episode)
            } else {
                slot.id.clone()
            };
            let ep_title = if slot.title.trim().is_empty() {
                format!("{}. Bölüm", slot.episode)
            } else {
                slot.title.clone()
            };

            let item = CalendarEpisodeItem {
                series_id: entry.id.clone(),
                series_title: series_title.clone(),
                poster: poster.clone(),
                background: background.clone(),
                season: slot.season,
                episode: slot.episode,
                ep_id,
                ep_title,
                overview: slot.overview.clone(),
                thumbnail: slot.thumbnail.clone(),
                air_date: slot.air_date,
                days_delta,
                bucket,
                countdown_tr: format_countdown_tr(slot.air_date, today),
                is_watched,
            };

            match bucket {
                CalendarBucket::Recent7Days => recent_7d.push(item),
                CalendarBucket::Upcoming60Days => upcoming_60d.push(item),
                CalendarBucket::Catchup30Days => catchup_30d.push(item),
            }
        }
    }

    // Recent 7d: newest first, unwatched surfaced ahead of watched on the same day
    recent_7d.sort_by(|a, b| {
        b.air_date
            .cmp(&a.air_date)
            .then_with(|| a.is_watched.cmp(&b.is_watched))
            .then_with(|| a.series_title.cmp(&b.series_title))
            .then_with(|| b.season.cmp(&a.season))
            .then_with(|| b.episode.cmp(&a.episode))
    });

    // Upcoming 60d: soonest first
    upcoming_60d.sort_by(|a, b| {
        a.air_date
            .cmp(&b.air_date)
            .then_with(|| a.series_title.cmp(&b.series_title))
            .then_with(|| a.season.cmp(&b.season))
            .then_with(|| a.episode.cmp(&b.episode))
    });

    // Catchup 30d: newest first
    catchup_30d.sort_by(|a, b| {
        b.air_date
            .cmp(&a.air_date)
            .then_with(|| a.is_watched.cmp(&b.is_watched))
            .then_with(|| a.series_title.cmp(&b.series_title))
            .then_with(|| b.season.cmp(&a.season))
            .then_with(|| b.episode.cmp(&a.episode))
    });

    let unwatched_recent_count = recent_7d.iter().filter(|e| !e.is_watched).count();
    let week_strip = build_week_strip(today, &recent_7d, &upcoming_60d);

    CalendarSchedule {
        recent_7d,
        upcoming_60d,
        catchup_30d,
        week_strip,
        unwatched_recent_count,
        far_future_count,
        tracked_series_count: entries.len(),
        updated_at: Utc::now(),
    }
}

// ============================================================================
// INSTANT CACHE LOADER & BOUNDED PARALLEL CINEMETA HYDRATION
// ============================================================================

/// Loads an instant offline `CalendarSchedule` from `%APPDATA%\aether-gpui\calendar_cache.json`
/// without hitting the network (returns `None` when the disk cache has no matching series yet).
pub fn load_cached_calendar_schedule(library: &LibraryStore) -> Option<CalendarSchedule> {
    let entries = library.active_calendar_series(CALENDAR_MAX_SERIES);
    if entries.is_empty() {
        return None;
    }
    let disk = CalendarCacheDisk::load();
    let has_any = entries.iter().any(|e| disk.series.contains_key(&e.id));
    if !has_any {
        return None;
    }
    let today = Local::now().date_naive();
    Some(build_calendar_schedule_from_cached(
        today,
        &entries,
        &disk.series,
    ))
}

/// Hydrates the user's Live Series Release Calendar using the 6-hour persistent disk cache
/// (`calendar_cache.json`) and bounded parallel Cinemeta metadata fetches (`Semaphore(8)`,
/// `6s` per-series timeout). Partial network errors gracefully retain cached entries.
pub async fn hydrate_calendar_schedule(
    client: &StremioClient,
    library: &LibraryStore,
    force_refresh: bool,
) -> CalendarSchedule {
    let entries = library.active_calendar_series(CALENDAR_MAX_SERIES);
    let today = Local::now().date_naive();
    let now = Utc::now();

    if entries.is_empty() {
        return CalendarSchedule {
            recent_7d: Vec::new(),
            upcoming_60d: Vec::new(),
            catchup_30d: Vec::new(),
            week_strip: build_week_strip(today, &[], &[]),
            unwatched_recent_count: 0,
            far_future_count: 0,
            tracked_series_count: 0,
            updated_at: now,
        };
    }

    let mut disk = CalendarCacheDisk::load();
    let stale_ids: Vec<String> = entries
        .iter()
        .filter(|entry| {
            if entry.id.trim().is_empty() {
                return false;
            }
            if force_refresh {
                return true;
            }
            match disk.series.get(&entry.id) {
                Some(cached) => !cached.is_fresh_at(now),
                None => true,
            }
        })
        .map(|entry| entry.id.clone())
        .collect();

    if !stale_ids.is_empty() {
        let semaphore = Arc::new(Semaphore::new(CALENDAR_MAX_CONCURRENCY));
        let futs = stale_ids.into_iter().map(|series_id| {
            let sem = Arc::clone(&semaphore);
            async move {
                let _permit = sem.acquire_owned().await.ok()?;
                let res = tokio::time::timeout(
                    Duration::from_secs(CALENDAR_SERIES_TIMEOUT_SECS),
                    client.fetch_meta_detail("series", &series_id),
                )
                .await;
                match res {
                    Ok(Ok(detail)) => {
                        let sched = CachedSeriesSchedule::from_meta_detail(&detail, today, Utc::now());
                        Some((series_id, sched))
                    }
                    _ => None,
                }
            }
        });

        let fetched = join_all(futs).await;
        let mut cache_dirty = false;
        for (series_id, sched) in fetched.into_iter().flatten() {
            disk.series.insert(series_id, sched);
            cache_dirty = true;
        }

        // Prune very old unreferenced cache entries so calendar_cache.json stays compact
        let active_set: HashSet<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        let before = disk.series.len();
        disk.series.retain(|id, sched| {
            active_set.contains(id.as_str())
                || now.signed_duration_since(sched.fetched_at)
                    < ChronoDuration::days(CACHE_PRUNE_AGE_DAYS)
        });
        if disk.series.len() != before {
            cache_dirty = true;
        }

        if cache_dirty {
            let _ = disk.save();
        }
    }

    build_calendar_schedule_from_cached(today, &entries, &disk.series)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::stremio::EpisodeInfo;

    fn sample_series_entry(id: &str, title: &str, status: WatchStatus) -> LibraryEntry {
        LibraryEntry {
            id: id.to_string(),
            media_type: "series".to_string(),
            title: title.to_string(),
            poster: Some(format!("https://example.com/{id}/poster.jpg")),
            background: Some(format!("https://example.com/{id}/bg.jpg")),
            year: Some("2024".to_string()),
            imdb_rating: Some("8.5".to_string()),
            genres: vec!["Sci-Fi".to_string()],
            runtime_min: Some(50),
            status: Some(status),
            favorite: false,
            rating: None,
            collections: Vec::new(),
            last_episode: None,
            last_season: None,
            last_episode_num: None,
            resume_position_sec: 0.0,
            duration_sec: 0.0,
            updated_at: Utc::now(),
            in_stremio_library: true,
            stremio_temp: false,
            added_at: Utc::now(),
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
        }
    }

    #[test]
    fn season_zero_specials_blocked_and_far_future_capped() {
        let today = NaiveDate::from_ymd_opt(2026, 2, 11).unwrap(); // Wednesday
        let now = Utc::now();

        let detail = MetaDetail {
            id: "tt1190634".into(),
            media_type: "series".into(),
            name: "The Boys".into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: Some("2019–".into()),
            year: Some("2019".into()),
            runtime: Some("60 min".into()),
            imdb_rating: Some("8.7".into()),
            genres: vec!["Action".into(), "Sci-Fi".into()],
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: vec![
                // Season 0 promo clip airing today -> MUST BE BLOCKED!
                EpisodeInfo {
                    id: "tt1190634:0:127".into(),
                    season: 0,
                    episode: 127,
                    title: "Promo Special".into(),
                    thumbnail: None,
                    overview: None,
                    released: Some("2026-02-11".into()),
                },
                // Episode 0 malformed entry -> MUST BE BLOCKED!
                EpisodeInfo {
                    id: "tt1190634:5:0".into(),
                    season: 5,
                    episode: 0,
                    title: "Zero Ep".into(),
                    thumbnail: None,
                    overview: None,
                    released: Some("2026-02-12".into()),
                },
                // Valid recent episode (today)
                EpisodeInfo {
                    id: "tt1190634:5:1".into(),
                    season: 5,
                    episode: 1,
                    title: "Premiere".into(),
                    thumbnail: Some("https://example.com/thumb1.jpg".into()),
                    overview: Some("Season premiere".into()),
                    released: Some("2026-02-11T12:00:00.000Z".into()),
                },
                // Valid upcoming episode (+3 days)
                EpisodeInfo {
                    id: "tt1190634:5:2".into(),
                    season: 5,
                    episode: 2,
                    title: "Episode Two".into(),
                    thumbnail: None,
                    overview: None,
                    released: Some("2026-02-14".into()),
                },
                // Within 90d cache window but > 60d upcoming cap (+75 days)
                EpisodeInfo {
                    id: "tt1190634:5:3".into(),
                    season: 5,
                    episode: 3,
                    title: "Late Spring".into(),
                    thumbnail: None,
                    overview: None,
                    released: Some("2026-04-27".into()),
                },
                // Far-future placeholder (+500 days, like Silo S4) -> beyond cache window
                EpisodeInfo {
                    id: "tt1190634:6:1".into(),
                    season: 6,
                    episode: 1,
                    title: "Placeholder".into(),
                    thumbnail: None,
                    overview: None,
                    released: Some("2027-09-10T12:00:00.000Z".into()),
                },
            ],
            seasons: vec![5, 6],
            trailer_yt_id: None,
            trailers: Vec::new(),
            awards: None,
            country: None,
        };

        let cached_sched = CachedSeriesSchedule::from_meta_detail(&detail, today, now);
        assert_eq!(cached_sched.episodes.len(), 3); // S5E1, S5E2, S5E3 (no S0, no E0, no +500d)
        assert_eq!(cached_sched.beyond_window_future_count, 1);

        let entry = sample_series_entry("tt1190634", "The Boys", WatchStatus::Watching);
        let mut map = HashMap::new();
        map.insert(entry.id.clone(), cached_sched);

        let schedule = build_calendar_schedule_from_cached(today, &[entry], &map);
        assert_eq!(schedule.recent_7d.len(), 1);
        assert_eq!(schedule.recent_7d[0].season, 5);
        assert_eq!(schedule.recent_7d[0].episode, 1);
        assert_eq!(schedule.recent_7d[0].countdown_tr, "Bugün");
        assert_eq!(schedule.upcoming_60d.len(), 1);
        assert_eq!(schedule.upcoming_60d[0].episode, 2);
        assert_eq!(schedule.upcoming_60d[0].countdown_tr, "3 gün sonra");
        assert_eq!(schedule.far_future_count, 2); // +75d and +500d
        assert_eq!(schedule.unwatched_recent_count, 1);
        assert_eq!(schedule.tracked_series_count, 1);
    }

    #[test]
    fn turkish_relative_labels_and_date_parsing() {
        let today = NaiveDate::from_ymd_opt(2026, 1, 10).unwrap();

        assert_eq!(format_countdown_tr(today, today), "Bugün");
        assert_eq!(
            format_countdown_tr(NaiveDate::from_ymd_opt(2026, 1, 9).unwrap(), today),
            "Dün"
        );
        assert_eq!(
            format_countdown_tr(NaiveDate::from_ymd_opt(2026, 1, 7).unwrap(), today),
            "3 gün önce"
        );
        assert_eq!(
            format_countdown_tr(NaiveDate::from_ymd_opt(2026, 1, 11).unwrap(), today),
            "Yarın"
        );
        assert_eq!(
            format_countdown_tr(NaiveDate::from_ymd_opt(2026, 1, 13).unwrap(), today),
            "3 gün sonra"
        );
        assert_eq!(
            format_countdown_tr(NaiveDate::from_ymd_opt(2026, 1, 24).unwrap(), today),
            "24 Oca"
        );
        assert_eq!(
            format_countdown_tr(NaiveDate::from_ymd_opt(2026, 2, 28).unwrap(), today),
            "28 Şub"
        );
        assert_eq!(
            format_countdown_tr(
                NaiveDate::from_ymd_opt(2026, 1, 14).unwrap(),
                NaiveDate::from_ymd_opt(2026, 1, 1).unwrap()
            ),
            "14 Oca"
        );

        assert_eq!(
            parse_episode_air_date("2026-02-03"),
            Some(NaiveDate::from_ymd_opt(2026, 2, 3).unwrap())
        );
        assert_eq!(
            parse_episode_air_date("2026-02-03T12:00:00.000Z"),
            Some(NaiveDate::from_ymd_opt(2026, 2, 3).unwrap())
        );
        assert_eq!(parse_episode_air_date("not-a-date"), None);
    }

    #[test]
    fn week_strip_buckets_and_watched_detection() {
        // 2026-02-11 is Wednesday -> ISO week is Mon Feb 9 .. Sun Feb 15
        let today = NaiveDate::from_ymd_opt(2026, 2, 11).unwrap();

        let mut watching_entry =
            sample_series_entry("tt11280740", "Severance", WatchStatus::Watching);
        watching_entry.last_season = Some(2);
        watching_entry.last_episode_num = Some(4);
        // Finished S2E4 (progress >= 90%)
        watching_entry.resume_position_sec = 2900.0;
        watching_entry.duration_sec = 3000.0;

        let mut mid_entry = sample_series_entry("tt12637874", "Fallout", WatchStatus::Watching);
        mid_entry.last_season = Some(2);
        mid_entry.last_episode_num = Some(2);
        // Mid-way through S2E2 (40% -> not watched yet)
        mid_entry.resume_position_sec = 1200.0;
        mid_entry.duration_sec = 3000.0;

        let completed_entry = sample_series_entry("tt0903747", "Classic", WatchStatus::Completed);

        let mut cached = HashMap::new();
        cached.insert(
            "tt11280740".to_string(),
            CachedSeriesSchedule {
                fetched_at: Utc::now(),
                series_id: "tt11280740".into(),
                title: "Severance".into(),
                poster: None,
                background: None,
                episodes: vec![
                    // Catchup (-15d): S2E3 -> watched
                    CachedEpisodeSlot {
                        id: "tt11280740:2:3".into(),
                        season: 2,
                        episode: 3,
                        title: "Ep 3".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: NaiveDate::from_ymd_opt(2026, 1, 27).unwrap(),
                    },
                    // Recent (-2d, Mon Feb 9): S2E4 -> watched!
                    CachedEpisodeSlot {
                        id: "tt11280740:2:4".into(),
                        season: 2,
                        episode: 4,
                        title: "Ep 4".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: NaiveDate::from_ymd_opt(2026, 2, 9).unwrap(),
                    },
                    // Upcoming (+2d, Fri Feb 13): S2E5 -> unwatched!
                    CachedEpisodeSlot {
                        id: "tt11280740:2:5".into(),
                        season: 2,
                        episode: 5,
                        title: "Ep 5".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: NaiveDate::from_ymd_opt(2026, 2, 13).unwrap(),
                    },
                    // Too old (-40d): excluded!
                    CachedEpisodeSlot {
                        id: "tt11280740:2:1".into(),
                        season: 2,
                        episode: 1,
                        title: "Old Ep".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: NaiveDate::from_ymd_opt(2026, 1, 2).unwrap(),
                    },
                ],
                beyond_window_future_count: 0,
            },
        );
        cached.insert(
            "tt12637874".to_string(),
            CachedSeriesSchedule {
                fetched_at: Utc::now(),
                series_id: "tt12637874".into(),
                title: "Fallout".into(),
                poster: None,
                background: None,
                episodes: vec![
                    // Recent (today, Wed Feb 11): S2E2 mid-episode -> NOT watched!
                    CachedEpisodeSlot {
                        id: "tt12637874:2:2".into(),
                        season: 2,
                        episode: 2,
                        title: "Mid Ep".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: today,
                    },
                ],
                beyond_window_future_count: 0,
            },
        );
        cached.insert(
            "tt0903747".to_string(),
            CachedSeriesSchedule {
                fetched_at: Utc::now(),
                series_id: "tt0903747".into(),
                title: "Classic".into(),
                poster: None,
                background: None,
                episodes: vec![
                    // Completed show with past episode -> watched
                    CachedEpisodeSlot {
                        id: "tt0903747:1:1".into(),
                        season: 1,
                        episode: 1,
                        title: "Past".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: NaiveDate::from_ymd_opt(2026, 2, 10).unwrap(),
                    },
                    // Completed show with future episode -> NOT watched
                    CachedEpisodeSlot {
                        id: "tt0903747:2:1".into(),
                        season: 2,
                        episode: 1,
                        title: "Future Revival".into(),
                        overview: None,
                        thumbnail: None,
                        air_date: NaiveDate::from_ymd_opt(2026, 2, 20).unwrap(),
                    },
                ],
                beyond_window_future_count: 0,
            },
        );

        let schedule = build_calendar_schedule_from_cached(
            today,
            &[watching_entry, mid_entry, completed_entry],
            &cached,
        );

        assert_eq!(schedule.recent_7d.len(), 3);
        // Newest first: Feb 11 (Fallout, unwatched), Feb 10 (Classic, watched), Feb 9 (Severance, watched)
        assert_eq!(schedule.recent_7d[0].series_id, "tt12637874");
        assert!(!schedule.recent_7d[0].is_watched);
        assert_eq!(schedule.recent_7d[1].series_id, "tt0903747");
        assert!(schedule.recent_7d[1].is_watched);
        assert_eq!(schedule.recent_7d[2].series_id, "tt11280740");
        assert!(schedule.recent_7d[2].is_watched);
        assert_eq!(schedule.unwatched_recent_count, 1);

        // Upcoming soonest first: Feb 13 (Severance), Feb 20 (Classic revival, unwatched)
        assert_eq!(schedule.upcoming_60d.len(), 2);
        assert_eq!(schedule.upcoming_60d[0].air_date, NaiveDate::from_ymd_opt(2026, 2, 13).unwrap());
        assert_eq!(schedule.upcoming_60d[1].series_id, "tt0903747");
        assert!(!schedule.upcoming_60d[1].is_watched);

        // Catchup (-30..-8): Severance S2E3
        assert_eq!(schedule.catchup_30d.len(), 1);
        assert!(schedule.catchup_30d[0].is_watched);

        // Week strip: Mon Feb 9 .. Sun Feb 15
        assert_eq!(schedule.week_strip.len(), 7);
        assert_eq!(schedule.week_strip[0].weekday_short_tr, "Pzt");
        assert_eq!(schedule.week_strip[0].day_num, 9);
        assert_eq!(schedule.week_strip[0].count, 1);
        assert!(!schedule.week_strip[0].has_unwatched);
        assert!(!schedule.week_strip[0].is_today);

        assert_eq!(schedule.week_strip[2].weekday_short_tr, "Çar");
        assert_eq!(schedule.week_strip[2].day_num, 11);
        assert_eq!(schedule.week_strip[2].count, 1);
        assert!(schedule.week_strip[2].has_unwatched);
        assert!(schedule.week_strip[2].is_today);

        assert_eq!(schedule.week_strip[4].weekday_short_tr, "Cum");
        assert_eq!(schedule.week_strip[4].count, 1);
        assert!(schedule.week_strip[4].has_unwatched);

        assert_eq!(schedule.week_strip[6].weekday_short_tr, "Paz");
        assert_eq!(schedule.week_strip[6].count, 0);
    }

    #[test]
    fn calendar_cache_disk_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "aether-gpui-cal-cache-test-{}",
            uuid::Uuid::new_v4()
        ));
        let path = dir.join("calendar_cache.json");

        let mut disk = CalendarCacheDisk::default();
        disk.series.insert(
            "tt11280740".into(),
            CachedSeriesSchedule {
                fetched_at: Utc::now(),
                series_id: "tt11280740".into(),
                title: "Severance".into(),
                poster: None,
                background: None,
                episodes: vec![CachedEpisodeSlot {
                    id: "tt11280740:2:5".into(),
                    season: 2,
                    episode: 5,
                    title: "Trojan's Horse".into(),
                    overview: Some("Overview".into()),
                    thumbnail: None,
                    air_date: NaiveDate::from_ymd_opt(2026, 2, 14).unwrap(),
                }],
                beyond_window_future_count: 1,
            },
        );
        disk.save_to(&path).unwrap();

        let reloaded = CalendarCacheDisk::load_from(&path);
        assert_eq!(reloaded.series.len(), 1);
        let sched = reloaded.series.get("tt11280740").unwrap();
        assert_eq!(sched.episodes.len(), 1);
        assert_eq!(sched.beyond_window_future_count, 1);
        assert!(sched.is_fresh_at(Utc::now()));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn calendar_three_second_accidental_play_is_not_marked_watched() {
        use crate::core::library::episode_key;

        let today = NaiveDate::from_ymd_opt(2026, 2, 11).unwrap();
        let yesterday = NaiveDate::from_ymd_opt(2026, 2, 10).unwrap();
        let tomorrow = NaiveDate::from_ymd_opt(2026, 2, 12).unwrap();

        // 1. 3-second accidental open on current episode -> MUST NOT be watched!
        let mut accidental =
            sample_series_entry("tt12637874", "Fallout", WatchStatus::Watching);
        accidental.last_season = Some(2);
        accidental.last_episode_num = Some(4);
        accidental.resume_position_sec = 3.0;
        accidental.duration_sec = 3000.0;
        assert!(
            !is_calendar_episode_watched(&accidental, 2, 4, today, today),
            "3-second accidental open must NOT be marked watched"
        );
        // Strictly earlier episode still treated as watched via legacy fallback
        assert!(is_calendar_episode_watched(&accidental, 2, 3, yesterday, today));

        // 2. Zero-second Stremio cloud timeOffset == 0 -> MUST NOT be watched!
        let mut zero_offset =
            sample_series_entry("tt12637874", "Fallout", WatchStatus::Watching);
        zero_offset.last_season = Some(2);
        zero_offset.last_episode_num = Some(4);
        zero_offset.resume_position_sec = 0.0;
        zero_offset.duration_sec = 0.0;
        assert!(!is_calendar_episode_watched(&zero_offset, 2, 4, today, today));

        // 3. Explicit watched_episodes hit IS marked watched (except future air dates!)
        let mut explicit =
            sample_series_entry("tt11280740", "Severance", WatchStatus::Watching);
        explicit.watched_episodes.insert(episode_key(2, 4));
        assert!(is_calendar_episode_watched(&explicit, 2, 4, today, today));
        assert!(!is_calendar_episode_watched(&explicit, 2, 3, yesterday, today));
        assert!(!is_calendar_episode_watched(&explicit, 2, 4, tomorrow, today));
    }
}
