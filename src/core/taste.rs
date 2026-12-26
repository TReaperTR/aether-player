use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};

use crate::api::stremio::{parse_meta_year, DiscoverYearRange, MetaSummary};
use crate::core::library::{normalize_media_id, LibraryEntry, LibraryStore, WatchStatus};

const MIN_MEANINGFUL_TASTE_ENTRIES: usize = 3;
const RECENCY_BOOST_DAYS: i64 = 90;
const RECENCY_MULTIPLIER: f32 = 1.2;
const DRAMA_IDF_DAMPING: f32 = 0.75;
const PREFERRED_ERA_THRESHOLD: f32 = 0.55;
const MEDIA_TYPE_DOMINANCE_THRESHOLD: f32 = 0.70;
const TOP_GENRE_STATS_LIMIT: usize = 6;
const DEFAULT_MOVIE_FALLBACK_MINUTES: u32 = 112;
const DEFAULT_SERIES_EP_FALLBACK_MINUTES: u32 = 45;

// ============================================================================
// PUBLIC MODELS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TasteProfile {
    pub top_genres: Vec<String>,
    pub preferred_era: Option<DiscoverYearRange>,
    pub media_type: String,
    pub watched_ids: HashSet<String>,
    pub subtitle_tr: String,
    pub signature_hash: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GenreStat {
    pub genre_en: String,
    pub genre_tr: String,
    pub count: usize,
    pub ratio: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LibraryWatchStats {
    pub total_watch_minutes: u64,
    pub watch_time_primary_tr: String,
    pub watch_time_secondary_tr: String,
    pub total_items: usize,
    pub movies_count: usize,
    pub series_count: usize,
    pub completed_count: usize,
    pub watching_count: usize,
    pub planned_count: usize,
    pub dropped_count: usize,
    pub favorites_count: usize,
    pub rated_count: usize,
    pub avg_rating: Option<f32>,
    pub top_genres: Vec<GenreStat>,
    pub rating_histogram: [usize; 10],
}

// ============================================================================
// CANONICAL IMDB GENRE & TURKISH FORMATTING HELPERS
// ============================================================================

/// Normalizes Cinemeta / IMDb / localized genre strings into canonical IMDb genre IDs
/// (e.g. `"Science Fiction"` -> `"Sci-Fi"`).
pub fn canonicalize_imdb_genre(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_lowercase();
    let canonical = match lower.as_str() {
        "action" | "aksiyon" => "Action",
        "adventure" | "macera" => "Adventure",
        "animation" | "animasyon" => "Animation",
        "biography" | "biyografi" => "Biography",
        "comedy" | "komedi" => "Comedy",
        "crime" | "suc" | "suç" => "Crime",
        "documentary" | "belgesel" => "Documentary",
        "drama" | "dram" => "Drama",
        "family" | "aile" => "Family",
        "fantasy" | "fantastik" => "Fantasy",
        "film-noir" | "film noir" => "Film-Noir",
        "history" | "tarih" => "History",
        "horror" | "korku" => "Horror",
        "music" => "Music",
        "musical" | "muzikal" | "müzikal" => "Musical",
        "mystery" | "gizem" => "Mystery",
        "reality-tv" | "reality" => "Reality-TV",
        "romance" | "romantik" => "Romance",
        "sci-fi" | "science fiction" | "scifi" | "bilim kurgu" => "Sci-Fi",
        "short" => "Short",
        "sport" | "sports" | "spor" => "Sport",
        "thriller" | "gerilim" => "Thriller",
        "war" | "savas" | "savaş" => "War",
        "western" => "Western",
        _ => return Some(trimmed.to_string()),
    };
    Some(canonical.to_string())
}

/// Localizes canonical English Cinemeta/IMDb genres into clean Turkish display labels.
pub fn localize_genre_label_tr(genre: &str) -> String {
    match genre.trim() {
        "Action" => "Aksiyon".to_string(),
        "Adventure" => "Macera".to_string(),
        "Drama" => "Dram".to_string(),
        "Sci-Fi" | "Science Fiction" => "Bilim Kurgu".to_string(),
        "Crime" => "Suç".to_string(),
        "Thriller" => "Gerilim".to_string(),
        "Comedy" => "Komedi".to_string(),
        "Horror" => "Korku".to_string(),
        "Fantasy" => "Fantastik".to_string(),
        "Animation" => "Animasyon".to_string(),
        "Mystery" => "Gizem".to_string(),
        "Romance" => "Romantik".to_string(),
        "Documentary" => "Belgesel".to_string(),
        "War" => "Savaş".to_string(),
        "History" => "Tarih".to_string(),
        "Family" => "Aile".to_string(),
        "Biography" => "Biyografi".to_string(),
        "Music" | "Musical" => "Müzikal".to_string(),
        "Sport" => "Spor".to_string(),
        "Western" => "Western".to_string(),
        "Reality-TV" => "Reality".to_string(),
        other => other.to_string(),
    }
}

/// Formats total watch minutes into `(primary, secondary)` Turkish KPI strings:
/// - `>= 48h`: `("342 saat", "14 gün")`
/// - `1h..48h`: `("18 sa 40 dk", "1120 dk")` or `("25 saat", "1 gün")`
/// - `< 1h`: `("45 dk", "")` or `("0 dk", "")`
pub fn format_watch_time_tr(total_minutes: u64) -> (String, String) {
    if total_minutes == 0 {
        return ("0 dk".to_string(), String::new());
    }
    if total_minutes < 60 {
        return (format!("{total_minutes} dk"), String::new());
    }
    let hours = total_minutes / 60;
    let rem_minutes = total_minutes % 60;
    if hours >= 48 {
        let days = hours / 24;
        (format!("{hours} saat"), format!("{days} gün"))
    } else {
        let primary = if rem_minutes == 0 {
            format!("{hours} saat")
        } else {
            format!("{hours} sa {rem_minutes} dk")
        };
        let secondary = if hours >= 24 {
            format!("{} gün", hours / 24)
        } else {
            format!("{total_minutes} dk")
        };
        (primary, secondary)
    }
}

fn canonical_dedup_genres(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    for g in raw {
        if let Some(canon) = canonicalize_imdb_genre(g) {
            if !out.iter().any(|existing| existing == &canon) {
                out.push(canon);
            }
        }
    }
    out
}

fn era_bucket_for_year(year: u32) -> DiscoverYearRange {
    if year >= 2020 {
        DiscoverYearRange::Decade2020s
    } else if year >= 2010 {
        DiscoverYearRange::Decade2010s
    } else if year >= 2000 {
        DiscoverYearRange::Decade2000s
    } else {
        DiscoverYearRange::Classics
    }
}

fn is_meaningful_taste_entry(entry: &LibraryEntry, clean_genres: &[String]) -> bool {
    if clean_genres.is_empty() {
        return false;
    }
    entry.status == Some(WatchStatus::Completed)
        || entry.status == Some(WatchStatus::Watching)
        || entry.favorite
        || entry.rating.is_some_and(|r| r >= 7)
}

fn fnv1a_update(mut hash: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01B3;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn compute_profile_signature(
    top_genres: &[String],
    preferred_era: Option<DiscoverYearRange>,
    media_type: &str,
    watched_ids: &HashSet<String>,
) -> u64 {
    let mut hash: u64 = 0xCBF2_9CE4_8422_2325;
    for g in top_genres {
        hash = fnv1a_update(hash, g.as_bytes());
        hash = fnv1a_update(hash, b"|");
    }
    let era_tag: u8 = match preferred_era {
        None => 0,
        Some(DiscoverYearRange::All) => 1,
        Some(DiscoverYearRange::Recent2025_2026) => 2,
        Some(DiscoverYearRange::Years2023_2024) => 3,
        Some(DiscoverYearRange::Decade2020s) => 4,
        Some(DiscoverYearRange::Decade2010s) => 5,
        Some(DiscoverYearRange::Decade2000s) => 6,
        Some(DiscoverYearRange::Classics) => 7,
    };
    hash = fnv1a_update(hash, &[era_tag]);
    hash = fnv1a_update(hash, media_type.as_bytes());
    hash = fnv1a_update(hash, b"#");

    let mut sorted_ids: Vec<&str> = watched_ids.iter().map(String::as_str).collect();
    sorted_ids.sort_unstable();
    hash = fnv1a_update(hash, &(sorted_ids.len() as u64).to_le_bytes());
    for id in sorted_ids {
        hash = fnv1a_update(hash, id.as_bytes());
        hash = fnv1a_update(hash, b",");
    }
    hash
}

// ============================================================================
// 100% LOCAL TASTE PROFILER (O(N), ZERO TRACKING)
// ============================================================================

/// Filters out titles the user explicitly marked `"İlgilenmiyorum / Önerme"`.
pub fn filter_out_dismissed(
    items: Vec<MetaSummary>,
    dismissed_ids: &HashSet<String>,
) -> Vec<MetaSummary> {
    if dismissed_ids.is_empty() {
        return items;
    }
    let normalized_dismissed: HashSet<String> = dismissed_ids
        .iter()
        .flat_map(|raw| {
            let trimmed = raw.trim();
            let norm = normalize_media_id(trimmed);
            let mut keys = Vec::with_capacity(2);
            if !trimmed.is_empty() {
                keys.push(trimmed.to_string());
            }
            if !norm.is_empty() && norm != trimmed {
                keys.push(norm);
            }
            keys
        })
        .collect();
    if normalized_dismissed.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|item| {
            let trimmed = item.id.trim();
            let norm = normalize_media_id(trimmed);
            !normalized_dismissed.contains(trimmed) && !normalized_dismissed.contains(&norm)
        })
        .collect()
}

/// Computes a deterministic local `TasteProfile` from the user's `LibraryStore`.
/// Returns `None` for guests or sparse libraries with fewer than 3 meaningful genre-tagged entries.
pub fn compute_taste_profile(library: &LibraryStore) -> Option<TasteProfile> {
    let empty = HashSet::new();
    compute_taste_profile_at_with_dismissed(library, &empty, Utc::now())
}

/// Computes a deterministic local `TasteProfile` while also excluding explicitly dismissed titles
/// (`"İlgilenmiyorum / Önerme"`) from both recommendation candidates (`watched_ids`) and positive
/// taste signal weighting.
pub fn compute_taste_profile_with_dismissed(
    store: &LibraryStore,
    dismissed_ids: &HashSet<String>,
) -> Option<TasteProfile> {
    compute_taste_profile_at_with_dismissed(store, dismissed_ids, Utc::now())
}

/// Time-parameterized version of `compute_taste_profile` for 100% deterministic offline tests.
pub fn compute_taste_profile_at(
    library: &LibraryStore,
    now: DateTime<Utc>,
) -> Option<TasteProfile> {
    let empty = HashSet::new();
    compute_taste_profile_at_with_dismissed(library, &empty, now)
}

/// Time-parameterized version of `compute_taste_profile_with_dismissed` for deterministic tests.
pub fn compute_taste_profile_at_with_dismissed(
    library: &LibraryStore,
    dismissed_ids: &HashSet<String>,
    now: DateTime<Utc>,
) -> Option<TasteProfile> {
    if library.entries.is_empty() {
        return None;
    }

    let normalized_dismissed: HashSet<String> = dismissed_ids
        .iter()
        .map(|raw| normalize_media_id(raw))
        .filter(|id| !id.is_empty())
        .collect();

    let mut meaningful_count = 0usize;
    let mut watched_ids =
        HashSet::with_capacity(library.entries.len() + normalized_dismissed.len());
    for id in &normalized_dismissed {
        watched_ids.insert(id.clone());
    }
    let mut genre_scores: HashMap<String, f32> = HashMap::new();
    let mut movie_weight = 0.0f32;
    let mut series_weight = 0.0f32;
    let mut era_weights: [f32; 4] = [0.0; 4];
    let mut total_era_weight = 0.0f32;

    for entry in library.entries.values() {
        let norm_id = normalize_media_id(&entry.id);
        watched_ids.insert(entry.id.clone());
        if !norm_id.is_empty() && norm_id != entry.id {
            watched_ids.insert(norm_id.clone());
        }
        if normalized_dismissed.contains(&norm_id) || dismissed_ids.contains(&entry.id) {
            continue;
        }

        let clean_genres = canonical_dedup_genres(&entry.genres);
        if is_meaningful_taste_entry(entry, &clean_genres) {
            meaningful_count += 1;
        }

        let mut weight = match entry.status {
            Some(WatchStatus::Completed) => 2.0,
            Some(WatchStatus::Watching) => 1.6,
            Some(WatchStatus::Planned) => 0.4,
            Some(WatchStatus::Dropped) => -1.5,
            None => 0.0,
        };

        if let Some(r) = entry.rating {
            if r >= 9 {
                weight += 3.0;
            } else if r == 8 {
                weight += 2.0;
            } else if r == 7 {
                weight += 1.0;
            } else if r <= 4 {
                weight -= 1.5;
            }
        }

        if entry.favorite {
            weight += 2.5;
        }

        // Recency boost: positive taste signals watched in the last 90 days get ×1.2
        let activity_dt = entry.last_watched_at.or_else(|| {
            matches!(
                entry.status,
                Some(WatchStatus::Completed | WatchStatus::Watching)
            )
            .then_some(entry.updated_at)
        });
        if weight > 0.0 {
            if let Some(dt) = activity_dt {
                let age_days = now.signed_duration_since(dt).num_days();
                if (0..=RECENCY_BOOST_DAYS).contains(&age_days) {
                    weight *= RECENCY_MULTIPLIER;
                }
            }
        }

        if !clean_genres.is_empty() && weight.abs() > f32::EPSILON {
            let per_genre = weight / (clean_genres.len().max(1) as f32).sqrt();
            for genre in &clean_genres {
                *genre_scores.entry(genre.clone()).or_insert(0.0) += per_genre;
            }
        }

        if weight > 0.0 {
            if entry.media_type.eq_ignore_ascii_case("series") {
                series_weight += weight;
            } else {
                movie_weight += weight;
            }
            if let Some(year) = parse_meta_year(entry.year.as_deref()) {
                let era = era_bucket_for_year(year);
                let idx = match era {
                    DiscoverYearRange::Decade2020s => 0,
                    DiscoverYearRange::Decade2010s => 1,
                    DiscoverYearRange::Decade2000s => 2,
                    _ => 3,
                };
                era_weights[idx] += weight;
                total_era_weight += weight;
            }
        }
    }

    if meaningful_count < MIN_MEANINGFUL_TASTE_ENTRIES {
        return None;
    }

    // Apply gentle 0.75 IDF damping to ubiquitous "Drama" when another strong genre exists
    let has_other_strong_genre = genre_scores
        .iter()
        .any(|(g, &score)| g != "Drama" && score > 0.0);
    if has_other_strong_genre {
        if let Some(drama_score) = genre_scores.get_mut("Drama") {
            if *drama_score > 0.0 {
                *drama_score *= DRAMA_IDF_DAMPING;
            }
        }
    }

    let mut ranked_genres: Vec<(String, f32)> = genre_scores
        .into_iter()
        .filter(|(_, score)| *score > 0.0)
        .collect();
    if ranked_genres.is_empty() {
        return None;
    }
    ranked_genres.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let top_score = ranked_genres[0].1;
    let mut top_genres = Vec::with_capacity(3);
    for (idx, (genre, score)) in ranked_genres.into_iter().take(3).enumerate() {
        if idx < 2 || score >= top_score * 0.30 {
            top_genres.push(genre);
        }
    }

    let total_media_w = movie_weight + series_weight;
    let media_type = if total_media_w > 0.0 {
        if movie_weight / total_media_w >= MEDIA_TYPE_DOMINANCE_THRESHOLD {
            "movie".to_string()
        } else if series_weight / total_media_w >= MEDIA_TYPE_DOMINANCE_THRESHOLD {
            "series".to_string()
        } else {
            "all".to_string()
        }
    } else {
        "all".to_string()
    };

    let preferred_era = if total_era_weight > 0.0 {
        let eras = [
            DiscoverYearRange::Decade2020s,
            DiscoverYearRange::Decade2010s,
            DiscoverYearRange::Decade2000s,
            DiscoverYearRange::Classics,
        ];
        let (best_idx, &best_w) = era_weights
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        if best_w / total_era_weight >= PREFERRED_ERA_THRESHOLD {
            Some(eras[best_idx])
        } else {
            None
        }
    } else {
        None
    };

    let subtitle_tr = match top_genres.as_slice() {
        [g1] => format!("{} zevkine göre", localize_genre_label_tr(g1)),
        [g1, g2, ..] => format!(
            "{} & {} zevkine göre",
            localize_genre_label_tr(g1),
            localize_genre_label_tr(g2)
        ),
        [] => "Kütüphane zevkine göre".to_string(),
    };

    let signature_hash =
        compute_profile_signature(&top_genres, preferred_era, &media_type, &watched_ids);

    Some(TasteProfile {
        top_genres,
        preferred_era,
        media_type,
        watched_ids,
        subtitle_tr,
        signature_hash,
    })
}

// ============================================================================
// SINEFIL WATCH STATS (SINGLE O(N) PASS)
// ============================================================================

fn estimate_entry_watch_ms(entry: &LibraryEntry) -> u64 {
    let recorded_ms = entry.overall_time_watched_ms.max(entry.time_watched_ms);
    if recorded_ms > 0 {
        return recorded_ms;
    }

    let is_series = entry.media_type.eq_ignore_ascii_case("series");
    if is_series {
        let ep_min = u64::from(
            entry
                .runtime_min
                .filter(|&m| m > 0)
                .unwrap_or(DEFAULT_SERIES_EP_FALLBACK_MINUTES),
        );
        if entry.last_season.is_some() || entry.last_episode_num.is_some() {
            let s = u64::from(entry.last_season.unwrap_or(1).max(1));
            let e = u64::from(entry.last_episode_num.unwrap_or(1).max(1));
            let est_eps = s.saturating_sub(1).saturating_mul(10).saturating_add(e).min(500);
            return est_eps.saturating_mul(ep_min).saturating_mul(60_000);
        }
        if entry.is_completed() {
            let watches = u64::from(entry.times_watched.max(1));
            return watches
                .saturating_mul(8)
                .saturating_mul(ep_min)
                .saturating_mul(60_000);
        }
    } else if entry.is_completed() {
        let mov_min = u64::from(
            entry
                .runtime_min
                .filter(|&m| m > 0)
                .unwrap_or(DEFAULT_MOVIE_FALLBACK_MINUTES),
        );
        let watches = u64::from(entry.times_watched.max(1));
        return watches.saturating_mul(mov_min).saturating_mul(60_000);
    }

    if entry.resume_position_sec.is_finite() && entry.resume_position_sec > 0.0 {
        return (entry.resume_position_sec * 1000.0).round() as u64;
    }
    0
}

/// Computes minimalist Letterboxd × Apple Health Sinefil Watch Stats in a single O(N) pass.
pub fn compute_watch_stats(library: &LibraryStore) -> LibraryWatchStats {
    let total_items = library.entries.len();
    let mut total_watch_ms: u64 = 0;
    let mut movies_count = 0usize;
    let mut series_count = 0usize;
    let mut completed_count = 0usize;
    let mut watching_count = 0usize;
    let mut planned_count = 0usize;
    let mut dropped_count = 0usize;
    let mut favorites_count = 0usize;
    let mut rated_count = 0usize;
    let mut rating_sum: u32 = 0;
    let mut rating_histogram = [0usize; 10];
    let mut genre_counts: HashMap<String, usize> = HashMap::new();
    let mut entries_with_genres = 0usize;

    for entry in library.entries.values() {
        total_watch_ms = total_watch_ms.saturating_add(estimate_entry_watch_ms(entry));

        if entry.media_type.eq_ignore_ascii_case("series") {
            series_count += 1;
        } else {
            movies_count += 1;
        }

        match entry.status {
            Some(WatchStatus::Completed) => completed_count += 1,
            Some(WatchStatus::Watching) => watching_count += 1,
            Some(WatchStatus::Planned) => planned_count += 1,
            Some(WatchStatus::Dropped) => dropped_count += 1,
            None => {}
        }

        if entry.favorite {
            favorites_count += 1;
        }

        if let Some(r) = entry.rating {
            if (1..=10).contains(&r) {
                rated_count += 1;
                rating_sum += u32::from(r);
                rating_histogram[(r - 1) as usize] += 1;
            }
        }

        let clean_genres = canonical_dedup_genres(&entry.genres);
        if !clean_genres.is_empty() {
            entries_with_genres += 1;
            for g in clean_genres {
                *genre_counts.entry(g).or_insert(0) += 1;
            }
        }
    }

    let total_watch_minutes = total_watch_ms / 60_000;
    let (watch_time_primary_tr, watch_time_secondary_tr) = format_watch_time_tr(total_watch_minutes);

    let avg_rating = if rated_count > 0 {
        Some((rating_sum as f32) / (rated_count as f32))
    } else {
        None
    };

    let denom = entries_with_genres.max(1) as f32;
    let mut top_genres: Vec<GenreStat> = genre_counts
        .into_iter()
        .map(|(genre_en, count)| {
            let genre_tr = localize_genre_label_tr(&genre_en);
            GenreStat {
                genre_en,
                genre_tr,
                count,
                ratio: ((count as f32) / denom).clamp(0.0, 1.0),
            }
        })
        .collect();
    top_genres.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| a.genre_en.cmp(&b.genre_en))
    });
    top_genres.truncate(TOP_GENRE_STATS_LIMIT);

    LibraryWatchStats {
        total_watch_minutes,
        watch_time_primary_tr,
        watch_time_secondary_tr,
        total_items,
        movies_count,
        series_count,
        completed_count,
        watching_count,
        planned_count,
        dropped_count,
        favorites_count,
        rated_count,
        avg_rating,
        top_genres,
        rating_histogram,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration as ChronoDuration;

    fn make_entry(
        id: &str,
        media_type: &str,
        status: Option<WatchStatus>,
        genres: &[&str],
        year: Option<&str>,
    ) -> LibraryEntry {
        LibraryEntry {
            id: id.to_string(),
            media_type: media_type.to_string(),
            title: format!("Title {id}"),
            poster: None,
            background: None,
            year: year.map(String::from),
            imdb_rating: Some("8.2".into()),
            genres: genres.iter().map(|s| (*s).to_string()).collect(),
            runtime_min: None,
            status,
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
            flagged_watched: status == Some(WatchStatus::Completed),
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
    fn guest_and_sparse_libraries_return_none() {
        let empty = LibraryStore::default();
        assert!(compute_taste_profile(&empty).is_none());

        // 5 Planned entries alone are NOT meaningful -> still None
        let mut planned_only = LibraryStore::default();
        for i in 1..=5 {
            let id = format!("tt000000{i}");
            planned_only.entries.insert(
                id.clone(),
                make_entry(
                    &id,
                    "movie",
                    Some(WatchStatus::Planned),
                    &["Sci-Fi", "Thriller"],
                    Some("2024"),
                ),
            );
        }
        assert!(compute_taste_profile(&planned_only).is_none());

        // 2 Completed + 1 Completed without genres -> still only 2 meaningful -> None
        let mut two_meaningful = LibraryStore::default();
        two_meaningful.entries.insert(
            "tt0000001".into(),
            make_entry(
                "tt0000001",
                "movie",
                Some(WatchStatus::Completed),
                &["Sci-Fi"],
                Some("2024"),
            ),
        );
        two_meaningful.entries.insert(
            "tt0000002".into(),
            make_entry(
                "tt0000002",
                "movie",
                Some(WatchStatus::Watching),
                &["Thriller"],
                Some("2023"),
            ),
        );
        two_meaningful.entries.insert(
            "tt0000003".into(),
            make_entry(
                "tt0000003",
                "movie",
                Some(WatchStatus::Completed),
                &[],
                Some("2022"),
            ),
        );
        assert!(compute_taste_profile(&two_meaningful).is_none());
    }

    #[test]
    fn weighting_drama_idf_damping_era_media_type_and_watched_exclusion() {
        let now = Utc::now();
        let old = now - ChronoDuration::days(200);
        let recent = now - ChronoDuration::days(10);

        let mut store = LibraryStore::default();

        // 3 Sci-Fi + Drama + Thriller movies from 2020s, high ratings & favorites
        let mut e1 = make_entry(
            "tt15239678",
            "movie",
            Some(WatchStatus::Completed),
            &["Science Fiction", "Drama"],
            Some("2024"),
        );
        e1.rating = Some(9);
        e1.favorite = true;
        e1.last_watched_at = Some(recent);
        store.entries.insert(e1.id.clone(), e1);

        let mut e2 = make_entry(
            "tt11280740",
            "movie",
            Some(WatchStatus::Completed),
            &["Sci-Fi", "Thriller", "Drama"],
            Some("2022"),
        );
        e2.rating = Some(8);
        e2.last_watched_at = Some(recent);
        store.entries.insert(e2.id.clone(), e2);

        let mut e3 = make_entry(
            "tt1856101",
            "movie",
            Some(WatchStatus::Watching),
            &["Thriller", "Drama"],
            Some("2021"),
        );
        e3.rating = Some(8);
        e3.last_watched_at = Some(old);
        store.entries.insert(e3.id.clone(), e3);

        // Dropped low-rated Comedy -> negative weight pushes Comedy out!
        let mut e4 = make_entry(
            "tt9999999",
            "movie",
            Some(WatchStatus::Dropped),
            &["Comedy"],
            Some("2005"),
        );
        e4.rating = Some(3);
        store.entries.insert(e4.id.clone(), e4);

        let profile = compute_taste_profile_at(&store, now).expect("should compute taste profile");
        // Without 0.75 Drama IDF damping, Drama (present on all 3) would beat Sci-Fi/Thriller;
        // WITH damping, Sci-Fi leads and Thriller follows!
        assert_eq!(profile.top_genres[0], "Sci-Fi");
        assert!(profile.top_genres.contains(&"Thriller".to_string()));
        assert!(!profile.top_genres.contains(&"Comedy".to_string()));
        assert_eq!(profile.media_type, "movie");
        assert_eq!(profile.preferred_era, Some(DiscoverYearRange::Decade2020s));
        assert_eq!(profile.watched_ids.len(), 4);
        assert!(profile.watched_ids.contains("tt15239678"));
        assert!(profile.watched_ids.contains("tt9999999"));
        assert!(
            profile.subtitle_tr.contains("Bilim Kurgu")
                && profile.subtitle_tr.ends_with("zevkine göre")
        );

        // Signature hash is deterministic and updates when library changes
        let profile_same = compute_taste_profile_at(&store, now).unwrap();
        assert_eq!(profile.signature_hash, profile_same.signature_hash);

        store.entries.insert(
            "tt7777777".into(),
            make_entry(
                "tt7777777",
                "series",
                Some(WatchStatus::Planned),
                &["Sci-Fi"],
                Some("2025"),
            ),
        );
        let profile_changed = compute_taste_profile_at(&store, now).unwrap();
        assert_ne!(profile.signature_hash, profile_changed.signature_hash);
    }

    #[test]
    fn mixed_media_and_mixed_eras_produce_all_and_none_era() {
        let now = Utc::now();
        let mut store = LibraryStore::default();
        store.entries.insert(
            "tt0000011".into(),
            make_entry(
                "tt0000011",
                "movie",
                Some(WatchStatus::Completed),
                &["Crime"],
                Some("1994"),
            ),
        );
        store.entries.insert(
            "tt0000012".into(),
            make_entry(
                "tt0000012",
                "series",
                Some(WatchStatus::Completed),
                &["Crime"],
                Some("2008"),
            ),
        );
        store.entries.insert(
            "tt0000013".into(),
            make_entry(
                "tt0000013",
                "series",
                Some(WatchStatus::Completed),
                &["Crime"],
                Some("2023"),
            ),
        );

        let profile = compute_taste_profile_at(&store, now).unwrap();
        assert_eq!(profile.media_type, "all");
        assert_eq!(profile.preferred_era, None);
        assert_eq!(profile.top_genres, vec!["Crime"]);
        assert_eq!(profile.subtitle_tr, "Suç zevkine göre");
    }

    #[test]
    fn watch_time_formatting_and_library_watch_stats() {
        assert_eq!(format_watch_time_tr(0), ("0 dk".into(), "".into()));
        assert_eq!(format_watch_time_tr(45), ("45 dk".into(), "".into()));
        assert_eq!(
            format_watch_time_tr(18 * 60 + 40),
            ("18 sa 40 dk".into(), "1120 dk".into())
        );
        assert_eq!(
            format_watch_time_tr(342 * 60),
            ("342 saat".into(), "14 gün".into())
        );

        let mut store = LibraryStore::default();

        // 1) Movie with explicit recorded overall_time_watched_ms (150 min)
        let mut m1 = make_entry(
            "tt0000101",
            "movie",
            Some(WatchStatus::Completed),
            &["Sci-Fi", "Action"],
            Some("2024"),
        );
        m1.overall_time_watched_ms = 150 * 60_000;
        m1.favorite = true;
        m1.rating = Some(9);
        store.entries.insert(m1.id.clone(), m1);

        // 2) Completed movie with 0 ms recorded -> falls back to runtime_min (120 min)
        let mut m2 = make_entry(
            "tt0000102",
            "movie",
            Some(WatchStatus::Completed),
            &["Sci-Fi", "Thriller"],
            Some("2023"),
        );
        m2.runtime_min = Some(120);
        m2.rating = Some(8);
        store.entries.insert(m2.id.clone(), m2);

        // 3) Watching series at S2 E4 with 0 ms recorded, runtime_min = 50 -> (1*10 + 4) * 50 = 700 min
        let mut s1 = make_entry(
            "tt0000103",
            "series",
            Some(WatchStatus::Watching),
            &["Sci-Fi", "Drama"],
            Some("2022"),
        );
        s1.last_season = Some(2);
        s1.last_episode_num = Some(4);
        s1.runtime_min = Some(50);
        s1.rating = Some(10);
        store.entries.insert(s1.id.clone(), s1);

        // 4) Planned movie (0 min watched)
        let p1 = make_entry(
            "tt0000104",
            "movie",
            Some(WatchStatus::Planned),
            &["Comedy"],
            Some("2025"),
        );
        store.entries.insert(p1.id.clone(), p1);

        // 5) Dropped series rated 3
        let mut d1 = make_entry(
            "tt0000105",
            "series",
            Some(WatchStatus::Dropped),
            &["Horror"],
            Some("2020"),
        );
        d1.rating = Some(3);
        store.entries.insert(d1.id.clone(), d1);

        let stats = compute_watch_stats(&store);
        assert_eq!(stats.total_items, 5);
        assert_eq!(stats.movies_count, 3);
        assert_eq!(stats.series_count, 2);
        assert_eq!(stats.completed_count, 2);
        assert_eq!(stats.watching_count, 1);
        assert_eq!(stats.planned_count, 1);
        assert_eq!(stats.dropped_count, 1);
        assert_eq!(stats.favorites_count, 1);
        assert_eq!(stats.rated_count, 4);
        // (9 + 8 + 10 + 3) / 4 = 7.5
        assert!((stats.avg_rating.unwrap() - 7.5).abs() < 0.001);
        // Total watch minutes = 150 + 120 + 700 = 970 min = 16 sa 10 dk
        assert_eq!(stats.total_watch_minutes, 970);
        assert_eq!(stats.watch_time_primary_tr, "16 sa 10 dk");
        assert_eq!(stats.watch_time_secondary_tr, "970 dk");

        // Rating histogram (1..=10 -> indices 0..10)
        assert_eq!(stats.rating_histogram[2], 1); // rating 3
        assert_eq!(stats.rating_histogram[7], 1); // rating 8
        assert_eq!(stats.rating_histogram[8], 1); // rating 9
        assert_eq!(stats.rating_histogram[9], 1); // rating 10
        assert_eq!(stats.rating_histogram.iter().sum::<usize>(), 4);

        // Top genres: Sci-Fi leads with count 3 / 5 entries = 0.60
        assert_eq!(stats.top_genres[0].genre_en, "Sci-Fi");
        assert_eq!(stats.top_genres[0].genre_tr, "Bilim Kurgu");
        assert_eq!(stats.top_genres[0].count, 3);
        assert!((stats.top_genres[0].ratio - 0.6).abs() < 0.001);
        assert!(stats.top_genres.len() <= 6);
    }

    #[test]
    fn dismissed_ids_filtered_from_candidates_and_taste_profile() {
        let now = Utc::now();
        let mut store = LibraryStore::default();
        store.entries.insert(
            "tt0001001".into(),
            make_entry(
                "tt0001001",
                "movie",
                Some(WatchStatus::Completed),
                &["Sci-Fi", "Thriller"],
                Some("2024"),
            ),
        );
        store.entries.insert(
            "tt0001002".into(),
            make_entry(
                "tt0001002",
                "movie",
                Some(WatchStatus::Completed),
                &["Sci-Fi"],
                Some("2023"),
            ),
        );
        store.entries.insert(
            "tt0001003".into(),
            make_entry(
                "tt0001003",
                "movie",
                Some(WatchStatus::Completed),
                &["Thriller"],
                Some("2022"),
            ),
        );
        let mut dismissed_in_lib = make_entry(
            "tt0001004",
            "movie",
            Some(WatchStatus::Completed),
            &["Horror"],
            Some("2024"),
        );
        dismissed_in_lib.favorite = true;
        dismissed_in_lib.rating = Some(10);
        store
            .entries
            .insert(dismissed_in_lib.id.clone(), dismissed_in_lib);

        let base_profile = compute_taste_profile_at(&store, now).expect("base profile");
        let mut dismissed = HashSet::new();
        dismissed.insert("movie:tt0001004".to_string());
        dismissed.insert("tt9990001".to_string());

        let filtered_profile = compute_taste_profile_at_with_dismissed(&store, &dismissed, now)
            .expect("profile with dismissed");
        // Dismissed IDs are added into watched_ids exclusion set & invalidate signature_hash
        assert!(filtered_profile.watched_ids.contains("tt9990001"));
        assert!(filtered_profile.watched_ids.contains("tt0001004"));
        assert_ne!(base_profile.signature_hash, filtered_profile.signature_hash);
        // Dismissed library entry's Horror genre no longer skews top_genres
        assert!(!filtered_profile.top_genres.contains(&"Horror".to_string()));
        assert_eq!(filtered_profile.top_genres[0], "Sci-Fi");

        // filter_out_dismissed removes both exact and prefixed IDs while preserving order
        let mk_meta = |id: &str, name: &str| MetaSummary {
            id: id.to_string(),
            media_type: "movie".to_string(),
            name: name.to_string(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: Some("2024".to_string()),
            imdb_rating: Some("8.0".to_string()),
            genres: vec!["Sci-Fi".to_string()],
            runtime: None,
        };
        let candidates = vec![
            mk_meta("tt5550001", "Keep First"),
            mk_meta("tt9990001", "Dismissed Exact"),
            mk_meta("movie:tt0001004", "Dismissed Prefixed"),
            mk_meta("tt5550002", "Keep Second"),
        ];
        let kept = filter_out_dismissed(candidates, &dismissed);
        let kept_ids: Vec<&str> = kept.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(kept_ids, vec!["tt5550001", "tt5550002"]);
    }
}
