use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use futures::StreamExt;
use gpui::{
    div, image_cache, prelude::*, px, size, App, Application, Bounds, ClipboardItem, Context,
    Entity, ExternalPaths, FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, NavigationDirection, Pixels, Point, Render, RenderImage, ScrollEvent,
    ScrollHandle, TitlebarOptions, WeakEntity, Window, WindowBackgroundAppearance, WindowBounds,
    WindowOptions,
};

use crate::api::discover::{
    fetch_concept_discover_for_query, fetch_imdb_advanced_discover,
    fetch_personalized_recommendations, resolve_concept_keywords, AdvancedDiscoverQuery,
    DiscoverTheme,
};
use crate::api::person::{
    fetch_person_filmography, get_cached_person_filmography, PersonCredit, PersonProfile,
};
use crate::api::reviews::{
    fetch_title_reviews_raw, get_cached_reviews, has_pending_review_translations,
    translate_reviews_priority, translate_reviews_remaining, TitleReviewsBundle,
    REVIEWS_DEFAULT_LIMIT,
};
use crate::api::stremio::{
    cached_stage1_search, curated_featured_addons, extract_imdb_id, fetch_imdb_suggestions,
    filter_and_sort_metas, merge_addon_catalog_bundle, metahub_background_url, metahub_poster_url,
    pick_random_recommendation, reset_addon_circuit_breaker, search_cinemeta_fast,
    search_stage2_addons, seed_global_catalog_cache, session_file_path, store_stage1_search,
    AddonCatalogBundle, AddonCatalogCategory, AddonCatalogTab, AddonHealthResult,
    AddonStreamFetchReport, CastMember, CatalogCache, CloudLibraryPutItem, DiscoverFilter,
    DiscoverSort, DiscoverYearRange, EpisodeInfo, HomeCatalogBundle, ImdbSuggestionResult,
    LinkPollStatus, MetaDetail, MetaSummary, RawAddonStream, SearchPersonHit, StremioClient,
    StremioLinkCode, StremioSession, CINEMETA_PAGE_SIZE,
};
use crate::api::trailer::{best_trailer_watch_url, resolve_trailer_stream, ResolvedTrailer};
use crate::core::ai_subtitles::{
    ai_subtitle_pooled_client, detect_ollama_models, discover_ffmpeg_path,
    extract_embedded_subtitle_cues, extract_embedded_subtitle_windows, is_text_subtitle_codec,
    pick_best_ollama_model, resolve_active_backend_with_preset, test_ai_connection_with_preset,
    translate_cues_with_resolved_backend, AiSubtitleError, AiTranslateHints, AiTranslationProgress,
    MediaSubtitleContext,
};
use crate::core::calendar::{
    hydrate_calendar_schedule, load_cached_calendar_schedule, CalendarEpisodeItem,
    CalendarSchedule,
};
use crate::core::config::{
    app_data_dir, config_file_path, select_auto_shader_profile, AiSubtitleConfig,
    AiSubtitleProvider, AppConfig, HoverDelayMode, LocalAiModelPreset, PreferredLang,
    StreamProfile, ThemeId, UiScale,
};
use crate::core::local_ai::{
    inspect_local_ai_status, install_builtin_local_ai, stop_builtin_local_ai,
    LocalAiDownloadProgress, LocalAiInstallStatus, BUILTIN_LOCAL_AI_ENDPOINT,
};
use crate::core::library::{
    count_portable_snapshots, export_library_csv_to_file, import_backup_from_file,
    mirror_portable_backup, portable_backup_dir, portable_csv_export_path,
    portable_latest_backup_path, LibraryCounts, LibraryEntry, LibraryFilter, LibraryFilterTab,
    LibrarySort, LibraryStore, WatchStatus,
};
use crate::core::runtime_bootstrap::{
    bootstrap_component, probe_runtime_health, BootstrapProgress, RuntimeComponent,
    RuntimeHealthSnapshot,
};
use crate::core::stream_ranker::{
    filter_and_sort_streams, rank_streams_with_context, stream_blacklist_key, RankContext,
    RankedStream, Resolution, StreamFilter, StreamFilterOptions, StreamRankResult,
};
use crate::core::subtitles::{
    active_skip_segment, apply_affine_sync, check_duration_mismatch, compute_anchor_alignment,
    compute_two_point_affine, cues_to_srt, cues_to_vtt, detect_fps_mismatch,
    detect_subtitle_language_from_cues, download_and_validate_subtitle_to_vtt, fetch_skip_segments,
    is_fake_error_subtitle_url, normalize_lang, parse_subtitle_cues,
    rescale_cues_fps, rescore_subtitles_for_fps, save_manual_subtitle_vtt,
    search_subtitles_with_context, subtitle_cache_dir, validate_and_convert_subtitle_bytes_manual,
    AnchorSyncResult, MatchTier, SkipSegment, SkipSegmentKind, SubEpisodePref, SubPrefsStore,
    SubtitleCandidate, SubtitleCue, SubtitleSearchOptions, ValidatedSubtitle, VideoMatchContext,
    MAX_SUBTITLE_RAW_BYTES,
};
use crate::core::taste::{
    compute_taste_profile_with_dismissed, compute_watch_stats, filter_out_dismissed,
    LibraryWatchStats, TasteProfile,
};
use crate::core::translate::{
    get_cached_turkish, get_cached_turkish_map, is_likely_turkish,
    normalize_text_preserving_paragraphs, prewarm_turkish_batch, translate_batch_to_turkish,
};
use crate::core::updater::{
    apply_staged_update_and_spawn, can_self_update_in_place, check_latest_github_release,
    detect_valid_staged_update, download_and_stage_update, ReleaseInfo, StagedUpdate,
    UpdateCheckOutcome, UpdateProgress, APP_VERSION, GITHUB_RELEASES_URL,
};
use crate::core::win_integration::{
    bring_hwnd_to_foreground, create_desktop_and_start_menu_shortcuts, inspect_shortcuts_status,
    inspect_stremio_protocol, parse_stremio_deep_link, register_stremio_protocol,
    release_single_instance_mutex, unregister_stremio_protocol, DeepLinkTarget, IpcCommand,
    ProtocolHandlerStatus, ShortcutStatus,
};
use crate::player::mpv_ffi::{
    build_screenshot_path, chapter_at_time, MpvPlaybackEvent, ScreenshotMode,
    FAILOVER_MAX_CANDIDATES, SUB_DELAY_MAX_SECS,
};
use crate::player::video_host::{
    begin_pip_window_drag, enter_pip_mode, exit_pip_mode, open_subtitle_file_dialog_async,
    sanitize_srt_default_filename, save_srt_file_dialog_async, PipRestoreState,
};
use crate::player::{
    discover_libmpv_path, discover_local_streaming_server, normalize_render_size,
    resolve_magnet_info_hash, shutdown_managed_streaming_server, MpvChapter, MpvController,
    MpvState, MpvTrack, PreviewTrailerPlayer, PreviewTrailerState, ServerHealth, ShaderProfile,
    StreamKind, StreamingBridge, SubStylePreset, VideoFrame,
};
use crate::ui::addons_settings::{render_addons, render_settings};
use crate::ui::cinema_player::{
    effective_cinema_timeline, format_cinema_timestamp, render_cinema_player,
};
use crate::ui::command_palette::{
    build_palette_items, execute_palette_action, render_command_palette,
};
use crate::ui::detail::render_detail;
use crate::ui::discover::render_discover;
use crate::ui::home::{render_home, QUICK_GENRES};
use crate::ui::hover_stage::render_hover_trailer_stage;
use crate::ui::image_cache::BoundedLruImageCache;
use crate::ui::library::{render_library, render_stremio_email_modal};
use crate::ui::player_panel::render_player_companion;
use crate::ui::preview_drawer::render_preview_drawer;
use crate::ui::scroll::{RailDragState, SmoothScrollState, HORIZONTAL_RAIL_IDS};
use crate::ui::search::render_search;
use crate::ui::shell::{next_scale, next_theme, render_sidebar, render_toast, render_topbar};
use crate::ui::theme::ThemeTokens;
use crate::ui::{render_dropdown_backdrop, sanitize_synopsis_source};

/// Embedded 128x128 RGBA brand logo decoded once at startup into BGRA `RenderImage`.
const BRAND_LOGO_PNG: &[u8] = include_bytes!("../assets/brand/aether_logo_128.png");

/// Decodes the embedded brand logo PNG once into a D3D11-native BGRA `gpui::RenderImage`.
pub fn decode_brand_logo_bgra() -> Option<Arc<RenderImage>> {
    let mut bgra = image::load_from_memory(BRAND_LOGO_PNG).ok()?.to_rgba8();
    if bgra.width() == 0 || bgra.height() == 0 {
        return None;
    }
    for px in bgra.pixels_mut() {
        px.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(smallvec::smallvec![
        image::Frame::new(bgra)
    ])))
}

/// Post-scroll cooldown suppressing auto-hover while the user is browsing at 120fps.
pub const HOVER_POST_SCROLL_COOLDOWN_MS: u64 = 450;

/// Cursor movement radius (logical px) beyond which a pending stillness-dwell timer restarts.
pub const HOVER_STILLNESS_MOVE_THRESHOLD_PX: f32 = 10.0;

/// Lightweight silent Turkish pre-warm delay on poster touch (ZERO popup, ZERO video decode).
pub const HOVER_SILENT_PREWARM_DELAY_MS: u64 = 120;

/// Smooth cubic ease-out fade-in duration (ms) when the Big Hover Trailer Stage opens.
pub const HOVER_STAGE_FADE_IN_MS: f32 = 160.0;

/// Brief delay (ms) before spinning up `libmpv` preview decoding after an auto-opened Hover Stage.
pub const HOVER_TRAILER_DECODE_DELAY_MS: u64 = 150;

/// Returns `true` when the pointer moved farther than `HOVER_STILLNESS_MOVE_THRESHOLD_PX` (`10px`)
/// from the dwell anchor, resetting the stillness-dwell timer so cursor sweeps never pop previews.
pub fn exceeds_hover_stillness_threshold(anchor: (f32, f32), current: (f32, f32)) -> bool {
    let dx = current.0 - anchor.0;
    let dy = current.1 - anchor.1;
    (dx * dx + dy * dy) > (HOVER_STILLNESS_MOVE_THRESHOLD_PX * HOVER_STILLNESS_MOVE_THRESHOLD_PX)
}

/// Returns `true` when automatic hover previews MUST be suppressed (ManualOnly mode,
/// active smooth scroll animation, or within `450ms` of any scroll interaction).
pub fn should_suppress_auto_hover(
    delay_mode: HoverDelayMode,
    since_scroll: Duration,
    scroll_animating: bool,
) -> bool {
    delay_mode.delay_ms().is_none()
        || scroll_animating
        || since_scroll < Duration::from_millis(HOVER_POST_SCROLL_COOLDOWN_MS)
}

/// Computes cubic ease-out opacity `0.0..=1.0` over `160ms` for the Hover Stage (`1.0` immediately when pinned).
pub fn hover_fade_opacity_for_elapsed(elapsed: Duration, pinned: bool) -> f32 {
    if pinned {
        return 1.0;
    }
    let t = (elapsed.as_secs_f32() * 1000.0 / HOVER_STAGE_FADE_IN_MS).clamp(0.0, 1.0);
    let inv = 1.0 - t;
    1.0 - (inv * inv * inv)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiscoverCacheSig {
    discover_data_version: u64,
    home_data_version: u64,
    library_version: u64,
    discover_type: String,
    discover_genre: String,
    discover_theme: Option<DiscoverTheme>,
    discover_custom_topic: String,
    year_range: DiscoverYearRange,
    min_imdb_bits: Option<u32>,
    hide_completed: bool,
    sort: DiscoverSort,
    query: String,
    server_filtered: bool,
    discover_loading: bool,
    items_empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SearchCacheSig {
    search_data_version: u64,
    library_version: u64,
    query: String,
    media_type: Option<String>,
    min_imdb_bits: Option<u32>,
    sort: DiscoverSort,
}

/// Official SourceForge Windows `libmpv-2.dll` download directory for fresh-PC onboarding.
pub const LIBMPV_DOWNLOAD_URL: &str =
    "https://sourceforge.net/projects/mpv-player-windows/files/libmpv/";

/// Trusted GitHub repository URL prefix for in-app release downloads.
const GITHUB_RELEASE_URL_PREFIX: &str = "https://github.com/TReaperTR/aether-player/";

/// TTL for silently prefetched next-episode stream results (protects signed Debrid URLs).
const NEXT_EPISODE_PREFETCH_TTL: Duration = Duration::from_secs(15 * 60);

/// TTL for the in-memory Detail/Episode stream cache (5 minutes).
const STREAM_RAM_CACHE_TTL: Duration = Duration::from_secs(300);

/// Hard entry ceiling for the in-memory Detail/Episode stream cache (oldest entry evicted).
const STREAM_RAM_CACHE_MAX_ENTRIES: usize = 40;

/// Session TTL for failed/timed-out streams before they are eligible again (30 minutes).
const SESSION_STREAM_BLACKLIST_TTL: Duration = Duration::from_secs(30 * 60);

/// Silent background refresh threshold when returning to `Route::Home` (45 minutes).
const HOME_STALE_REFRESH_TTL: Duration = Duration::from_secs(45 * 60);

/// Bounded RAM ceiling for in-memory Turkish synopsis/overview translations.
const TR_CACHE_MAX_ENTRIES: usize = 800;

/// Bounded RAM ceiling for in-memory IMDb review bundles.
const REVIEWS_CACHE_MAX_ENTRIES: usize = 80;

/// Rail ID routed directly to `AetherApp::taste_rail_scroll`.
pub const TASTE_RAIL_ID: &str = "row-taste-recs";

struct PreloadedStartupData {
    config: Option<AppConfig>,
    session: StremioSession,
    library: LibraryStore,
    catalog_cache: CatalogCache,
    sub_prefs: SubPrefsStore,
    demo_showcase: bool,
}

impl PreloadedStartupData {
    /// Builds a guaranteed zero-PII guest startup snapshot for `--demo-showcase`:
    /// guest session (no auth/email/username), empty library & collections, public
    /// catalog cache only, and default `AppConfig` (zero API keys, `Fusion` theme).
    pub(crate) fn demo_showcase() -> Self {
        Self {
            config: Some(AppConfig::default()),
            session: StremioSession::guest(),
            library: LibraryStore {
                version: 1,
                entries: HashMap::new(),
                collections: Vec::new(),
                watch_history: Vec::new(),
            },
            catalog_cache: CatalogCache::load(),
            sub_prefs: SubPrefsStore::default(),
            demo_showcase: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct StreamCacheKey {
    pub media_type: String,
    pub video_id: String,
    pub has_debrid: bool,
    pub stream_profile: StreamProfile,
    pub preferred_lang: PreferredLang,
}

pub(crate) struct CachedStreamEntry {
    pub fetched_at: Instant,
    pub report: AddonStreamFetchReport,
    pub rank: StreamRankResult,
}

pub(crate) fn stream_ram_cache_get(
    cache: &mut HashMap<StreamCacheKey, CachedStreamEntry>,
    key: &StreamCacheKey,
    now: Instant,
) -> Option<(AddonStreamFetchReport, StreamRankResult)> {
    let expired = cache
        .get(key)
        .map(|entry| now.saturating_duration_since(entry.fetched_at) >= STREAM_RAM_CACHE_TTL)
        .unwrap_or(false);
    if expired {
        cache.remove(key);
        return None;
    }
    cache
        .get(key)
        .map(|entry| (entry.report.clone(), entry.rank.clone()))
}

pub(crate) fn stream_ram_cache_insert(
    cache: &mut HashMap<StreamCacheKey, CachedStreamEntry>,
    key: StreamCacheKey,
    report: AddonStreamFetchReport,
    rank: StreamRankResult,
    now: Instant,
) {
    cache.insert(
        key,
        CachedStreamEntry {
            fetched_at: now,
            report,
            rank,
        },
    );
    while cache.len() > STREAM_RAM_CACHE_MAX_ENTRIES {
        let oldest_key = cache
            .iter()
            .min_by_key(|(_, entry)| entry.fetched_at)
            .map(|(k, _)| k.clone());
        if let Some(old_k) = oldest_key {
            cache.remove(&old_k);
        } else {
            break;
        }
    }
}

/// Computes a T=0 speculative `(season, selected_episode, video_id)` before `MetaDetail` returns.
pub(crate) fn compute_speculative_video_id(
    media_type: &str,
    id: &str,
    target_episode: Option<&(u32, u32, String)>,
    library: &LibraryStore,
) -> (u32, Option<(u32, u32)>, String) {
    if let Some((s, e, ep_id)) = target_episode {
        let vid = if ep_id.trim().is_empty() {
            format!("{id}:{s}:{e}")
        } else {
            ep_id.clone()
        };
        return (*s, Some((*s, *e)), vid);
    }
    if media_type.eq_ignore_ascii_case("series") {
        if let Some(saved) = library.get(id) {
            if let (Some(s), Some(e)) = (saved.last_season, saved.last_episode_num) {
                if s > 0 && e > 0 {
                    return (s, Some((s, e)), format!("{id}:{s}:{e}"));
                }
            }
        }
        return (1, Some((1, 1)), format!("{id}:1:1"));
    }
    (1, None, id.to_string())
}

/// Deletes the previous word from an editable string (Ctrl+Backspace semantics):
/// trims trailing whitespace first, then pops non-whitespace characters until whitespace.
pub(crate) fn delete_prev_word(s: &mut String) {
    while s.chars().last().is_some_and(|c| c.is_whitespace()) {
        s.pop();
    }
    while s.chars().last().is_some_and(|c| !c.is_whitespace()) {
        s.pop();
    }
}

/// Deduplicates and merges two search result lists by canonical ID, keeping primary order
/// while enriching missing metadata (poster, backdrop, IMDb rating, release year, synopsis)
/// from matching entries in `secondary`.
pub(crate) fn merge_search_items_dedup(
    primary: &[MetaSummary],
    secondary: &[MetaSummary],
) -> Vec<MetaSummary> {
    let mut out: Vec<MetaSummary> = Vec::with_capacity(primary.len() + secondary.len());
    let mut index_by_id: HashMap<String, usize> = HashMap::new();

    for item in primary.iter().chain(secondary.iter()) {
        let key = item.id.to_ascii_lowercase();
        if let Some(&idx) = index_by_id.get(&key) {
            let dst = &mut out[idx];
            if dst.poster.is_none() && item.poster.is_some() {
                dst.poster = item.poster.clone();
            }
            if dst.background.is_none() && item.background.is_some() {
                dst.background = item.background.clone();
            }
            if dst.logo.is_none() && item.logo.is_some() {
                dst.logo = item.logo.clone();
            }
            if dst.description.is_none() && item.description.is_some() {
                dst.description = item.description.clone();
            }
            if dst.release_info.is_none() && item.release_info.is_some() {
                dst.release_info = item.release_info.clone();
            }
            if dst.imdb_rating.is_none() && item.imdb_rating.is_some() {
                dst.imdb_rating = item.imdb_rating.clone();
            }
            if dst.genres.is_empty() && !item.genres.is_empty() {
                dst.genres = item.genres.clone();
            }
            if dst.runtime.is_none() && item.runtime.is_some() {
                dst.runtime = item.runtime.clone();
            }
        } else {
            let idx = out.len();
            index_by_id.insert(key, idx);
            out.push(item.clone());
        }
    }

    out
}

fn fold_search_text(raw: &str) -> String {
    raw.chars()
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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct NextEpisodePrefetchKey {
    pub meta_id: String,
    pub season: u32,
    pub episode: u32,
    pub video_id: String,
    pub has_debrid: bool,
    pub stream_profile: StreamProfile,
    pub preferred_lang: PreferredLang,
}

pub(crate) struct PrefetchedEpisodeStreams {
    pub key: NextEpisodePrefetchKey,
    pub report: AddonStreamFetchReport,
    pub rank: StreamRankResult,
    pub sub_candidates: Vec<SubtitleCandidate>,
    pub prefetched_tr_vtt: Option<(SubtitleCandidate, ValidatedSubtitle)>,
    pub skip_segments: Option<Vec<SkipSegment>>,
    pub fetched_at: Instant,
}

/// Pure helper extracting `(season, episode)` from a canonical Stremio `video_id` (`"tt1234567:1:2"`).
pub(crate) fn parse_season_episode_from_video_id(video_id: &str) -> (Option<u32>, Option<u32>) {
    let mut parts = video_id.trim().split(':');
    let _id = parts.next();
    let s = parts.next().and_then(|p| p.parse::<u32>().ok()).filter(|&n| n > 0);
    let e = parts.next().and_then(|p| p.parse::<u32>().ok()).filter(|&n| n > 0);
    match (s, e) {
        (Some(sv), Some(ev)) => (Some(sv), Some(ev)),
        _ => (None, None),
    }
}

/// Pure helper computing a valid saved resume position in seconds for `(id, season, episode)`.
/// Requires `resume_position_sec > 15.0`, `duration_sec > 60.0`, and `ratio in (0.02, 0.94)`.
pub(crate) fn compute_library_resume_pos(
    library: &LibraryStore,
    id: &str,
    season: Option<u32>,
    episode: Option<u32>,
) -> Option<f64> {
    let entry = library.get(id)?;
    if season.is_some() || episode.is_some() {
        if entry.last_season != season || entry.last_episode_num != episode {
            return None;
        }
    }
    if entry.resume_position_sec > 15.0 && entry.duration_sec > 60.0 {
        let ratio = entry.resume_position_sec / entry.duration_sec;
        if ratio > 0.02 && ratio < 0.94 {
            return Some(entry.resume_position_sec);
        }
    }
    None
}

/// Pure helper selecting the initial episode on Detail / Continue Watching for a series:
/// if the user's saved last episode has `ratio >= 0.92`, auto-advances to `next_episode(s, e)`
/// (falling back to the saved episode on a season/series finale).
pub(crate) fn pick_initial_series_episode<'a>(
    detail: &'a MetaDetail,
    library: &LibraryStore,
) -> Option<&'a EpisodeInfo> {
    if let Some(saved) = library.get(&detail.id) {
        if let (Some(saved_s), Some(saved_e)) = (saved.last_season, saved.last_episode_num) {
            let ratio = if saved.duration_sec > 60.0 {
                saved.resume_position_sec / saved.duration_sec
            } else {
                0.0
            };
            if ratio >= 0.92 {
                if let Some(next) = detail.next_episode(saved_s, saved_e) {
                    return Some(next);
                }
            }
            if let Some(exact) = detail
                .episodes
                .iter()
                .find(|ep| ep.season == saved_s && ep.episode == saved_e)
            {
                return Some(exact);
            }
        }
    }
    detail
        .episodes
        .iter()
        .find(|ep| ep.season > 0 && ep.episode > 0)
        .or_else(|| detail.episodes.first())
}

/// Builds a prioritized up-to-5 candidate failover queue starting with `clicked`,
/// followed by diverse non-blacklisted backups from `failover_queue` / `ranked`
/// (falling back to blacklisted backups only if every single backup is blacklisted).
pub(crate) fn build_failover_candidate_list(
    clicked: &RankedStream,
    failover_queue: &[RankedStream],
    ranked: &[RankedStream],
    blacklisted_keys: &HashSet<String>,
    include_backups: bool,
) -> Vec<RankedStream> {
    let mut out = Vec::with_capacity(FAILOVER_MAX_CANDIDATES);
    out.push(clicked.clone());
    if !include_backups {
        return out;
    }

    let mut seen_keys: HashSet<String> = HashSet::with_capacity(FAILOVER_MAX_CANDIDATES * 2);
    seen_keys.insert(stream_blacklist_key(&clicked.stream));

    for cand in failover_queue.iter().chain(ranked.iter()) {
        if out.len() >= FAILOVER_MAX_CANDIDATES {
            break;
        }
        if !cand.meta.is_playable || cand.meta.is_junk {
            continue;
        }
        let key = stream_blacklist_key(&cand.stream);
        if blacklisted_keys.contains(&key) || !seen_keys.insert(key) {
            continue;
        }
        out.push(cand.clone());
    }

    // Fallback pass ONLY if all other candidates are blacklisted
    if out.len() == 1 {
        for cand in failover_queue.iter().chain(ranked.iter()) {
            if out.len() >= FAILOVER_MAX_CANDIDATES {
                break;
            }
            if !cand.meta.is_playable || cand.meta.is_junk {
                continue;
            }
            let key = stream_blacklist_key(&cand.stream);
            if !seen_keys.insert(key) {
                continue;
            }
            out.push(cand.clone());
        }
    }

    out
}

/// Returns `true` when `base_url` points to a local loopback endpoint (`127.0.0.1` / `localhost` / `::1`).
pub(crate) fn is_localhost_ai_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        if let Some(host) = parsed.host_str() {
            let h = host.to_ascii_lowercase();
            return h == "localhost" || h == "127.0.0.1" || h == "::1" || h == "[::1]";
        }
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("https://localhost")
}

/// Returns `true` when the configured AI subtitle engine can execute automatic EN->TR translation
/// without prompting the user for an API key.
pub(crate) fn is_ai_ready_for_auto(ai: &AiSubtitleConfig, local_ready: bool) -> bool {
    match ai.provider {
        AiSubtitleProvider::Auto
        | AiSubtitleProvider::FreeCloud
        | AiSubtitleProvider::GoogleTranslate
        | AiSubtitleProvider::Ollama => true,
        AiSubtitleProvider::BuiltinLocal => local_ready,
        AiSubtitleProvider::OpenAiCompatible => {
            ai.has_explicit_or_env_key() || is_localhost_ai_url(&ai.base_url)
        }
        AiSubtitleProvider::Gemini
        | AiSubtitleProvider::Groq
        | AiSubtitleProvider::OpenRouter => ai.has_explicit_or_env_key(),
    }
}

/// Inserts into a bounded FIFO/LRU map + order queue, evicting oldest entries above `max_entries`.
pub(crate) fn bounded_cache_insert<V>(
    map: &mut HashMap<String, V>,
    order: &mut VecDeque<String>,
    key: String,
    val: V,
    max_entries: usize,
) {
    if max_entries == 0 {
        map.clear();
        order.clear();
        return;
    }
    let already_present = map.contains_key(&key);
    map.insert(key.clone(), val);
    if !already_present {
        order.push_back(key);
    }
    while map.len() > max_entries {
        if let Some(oldest) = order.pop_front() {
            map.remove(&oldest);
        } else {
            break;
        }
    }
}

/// Returns `true` when an embedded subtitle track title looks like a Forced / Signs & Songs track.
pub(crate) fn is_forced_or_signs_title(title: Option<&str>) -> bool {
    let low = title.unwrap_or("").to_ascii_lowercase();
    low.contains("forced") || low.contains("signs") || low.contains("songs")
}

/// Returns `true` when a dropped file path carries a supported subtitle or archive extension.
pub(crate) fn is_supported_subtitle_drop_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "srt" | "vtt" | "ass" | "ssa" | "sub" | "zip" | "gz"
            )
        })
        .unwrap_or(false)
}

/// Clamps open-ended `Credits` skip segments (and any segment extending beyond live duration)
/// once `libmpv` reports a valid `duration > 30.0` seconds.
pub(crate) fn clamp_open_ended_credits_segments(segments: &mut [SkipSegment], duration: f64) {
    if !duration.is_finite() || duration <= 30.0 {
        return;
    }
    for seg in segments.iter_mut() {
        if seg.kind == SkipSegmentKind::Credits && seg.is_end_credits {
            if duration > seg.start_sec + 1.0 {
                seg.end_sec = duration;
            }
        } else if seg.end_sec > duration {
            seg.end_sec = duration;
        }
    }
}

/// Returns `true` ONLY for segment kinds eligible for automatic skipping:
/// `Intro` (when `auto_skip_intro`), `Recap` (when `auto_skip_recap`), NEVER `Credits` or `Preview`.
pub(crate) fn should_auto_skip_segment(
    kind: SkipSegmentKind,
    auto_skip_intro: bool,
    auto_skip_recap: bool,
) -> bool {
    match kind {
        SkipSegmentKind::Intro => auto_skip_intro,
        SkipSegmentKind::Recap => auto_skip_recap,
        SkipSegmentKind::Credits | SkipSegmentKind::Preview => false,
    }
}

/// Selects up to 5 subtitle cues centered around `target_time_sec` (in displayed cue timeline
/// after applying `affine = (a, b)`), returning `(original_index, displayed_cue)` pairs.
pub(crate) fn select_nearby_cues(
    raw_cues: &[SubtitleCue],
    target_time_sec: f64,
    affine: (f64, f64),
) -> Vec<(usize, SubtitleCue)> {
    if raw_cues.is_empty() {
        return Vec::new();
    }
    let (a, b) = affine;
    let is_identity = (a - 1.0).abs() <= 1e-6 && b.abs() <= 1e-4;
    let t = if target_time_sec.is_finite() {
        target_time_sec.max(0.0)
    } else {
        0.0
    };
    let map_cue = |c: &SubtitleCue| -> SubtitleCue {
        if is_identity {
            c.clone()
        } else {
            let safe_a = if a.is_finite() { a.clamp(0.85, 1.18) } else { 1.0 };
            let safe_b = if b.is_finite() { b } else { 0.0 };
            let start = (c.start_sec * safe_a + safe_b).max(0.0);
            let end = (c.end_sec * safe_a + safe_b).max(start + 0.2);
            SubtitleCue {
                start_sec: start,
                end_sec: end,
                text: c.text.clone(),
            }
        }
    };

    let center = raw_cues
        .iter()
        .position(|c| map_cue(c).end_sec >= t)
        .unwrap_or(raw_cues.len().saturating_sub(1));
    let window_len = raw_cues.len().min(5);
    let start = center
        .saturating_sub(2)
        .min(raw_cues.len().saturating_sub(window_len));
    (start..(start + window_len))
        .map(|idx| (idx, map_cue(&raw_cues[idx])))
        .collect()
}

/// Finds the best embedded non-forced, non-external subtitle track matching `lang_code`
/// (excluding any SIDs the user has rejected via `blacklisted_sids`).
pub(crate) fn find_embedded_non_forced_sub_track<'a>(
    tracks: &'a [MpvTrack],
    lang_code: &str,
    blacklisted_sids: &HashSet<i64>,
) -> Option<&'a MpvTrack> {
    let mut fallback: Option<&MpvTrack> = None;
    for tr in tracks {
        if tr.track_type != "sub" || tr.external || tr.forced || blacklisted_sids.contains(&tr.id) {
            continue;
        }
        if normalize_lang(tr.lang.as_deref().unwrap_or("")) != lang_code {
            continue;
        }
        if !is_forced_or_signs_title(tr.title.as_deref()) {
            return Some(tr);
        }
        if fallback.is_none() {
            fallback = Some(tr);
        }
    }
    fallback
}

/// Builds the ordered EN->TR AI fallback source list:
/// 1. High-confidence Online non-forced EN (`match_score >= 85`, non-blacklisted)
/// 2. Embedded MKV non-forced text EN tracks (when `ffmpeg_available`, non-blacklisted, excluding Forced/Signs titles)
/// 3. Remaining Online non-forced EN (`match_score < 85`, non-blacklisted)
pub(crate) fn build_ordered_english_ai_sources(
    candidates: &[SubtitleCandidate],
    tracks: &[MpvTrack],
    ffmpeg_available: bool,
    blacklisted_urls: &HashSet<String>,
    blacklisted_sids: &HashSet<i64>,
) -> Vec<AiSubSource> {
    let mut out = Vec::new();
    let mut high_online = Vec::new();
    let mut rest_online = Vec::new();

    for (index, cand) in candidates.iter().enumerate() {
        if cand.lang_code != "en"
            || cand.is_forced
            || is_fake_error_subtitle_url(&cand.url)
            || blacklisted_urls.contains(&cand.url)
        {
            continue;
        }
        let src = AiSubSource::Online {
            index,
            candidate: cand.clone(),
        };
        if cand.match_score >= 85 {
            high_online.push(src);
        } else {
            rest_online.push(src);
        }
    }

    out.extend(high_online);

    if ffmpeg_available {
        let mut rel_sub_idx = 0usize;
        for tr in tracks {
            if tr.track_type != "sub" || tr.external {
                continue;
            }
            let current_rel = rel_sub_idx;
            rel_sub_idx += 1;

            if tr.forced
                || is_forced_or_signs_title(tr.title.as_deref())
                || blacklisted_sids.contains(&tr.id)
            {
                continue;
            }
            if normalize_lang(tr.lang.as_deref().unwrap_or("")) == "en"
                && is_text_subtitle_codec(tr.codec.as_deref())
            {
                let label = tr
                    .title
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| tr.lang.as_deref().map(|l| l.to_uppercase()))
                    .unwrap_or_else(|| format!("Parça #{}", tr.id));
                out.push(AiSubSource::Embedded {
                    mpv_sid: tr.id,
                    ff_index: tr.ff_index,
                    rel_sub_idx: current_rel,
                    label,
                    codec: tr.codec.clone(),
                });
            }
        }
    }

    out.extend(rest_online);
    out
}

fn library_entry_to_meta_summary(entry: &LibraryEntry) -> MetaSummary {
    MetaSummary {
        id: entry.id.clone(),
        media_type: entry.media_type.clone(),
        name: entry.title.clone(),
        poster: entry.poster.clone(),
        background: entry.background.clone(),
        logo: None,
        description: None,
        release_info: entry.year.clone(),
        imdb_rating: entry.imdb_rating.clone(),
        genres: entry.genres.clone(),
        runtime: entry.runtime_min.map(|m| format!("{m} min")),
    }
}

/// Pure gate determining when the single-flight next-episode prefetcher should fire.
pub(crate) fn should_trigger_next_ep_prefetch(
    playing_trailer: bool,
    playing: bool,
    time_pos: f64,
    duration: f64,
) -> bool {
    if playing_trailer || !playing || !duration.is_finite() || duration < 120.0 {
        return false;
    }
    let pos = time_pos.max(0.0);
    let remaining = duration - pos;
    remaining <= 180.0 || (pos / duration) >= 0.85
}

/// Pure TTL & key freshness check for prefetched next-episode streams.
pub(crate) fn is_prefetched_streams_usable(
    cached: &PrefetchedEpisodeStreams,
    key: &NextEpisodePrefetchKey,
    now: Instant,
) -> bool {
    cached.key == *key
        && now.saturating_duration_since(cached.fetched_at) < NEXT_EPISODE_PREFETCH_TTL
        && cached.rank.best.is_some()
}

/// Filter tabs inside the Clickable Person Filmography slide-over drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PersonCreditsFilter {
    #[default]
    All,
    Movies,
    Series,
}

impl PersonCreditsFilter {
    pub const ALL: &'static [PersonCreditsFilter] = &[
        PersonCreditsFilter::All,
        PersonCreditsFilter::Movies,
        PersonCreditsFilter::Series,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            Self::All => "Tümü",
            Self::Movies => "Filmler",
            Self::Series => "Diziler",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    Home,
    Discover,
    Calendar,
    Search,
    Detail { media_type: String, id: String },
    Player,
    Library,
    Addons,
    Settings,
}

impl Route {
    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Home => "Ana Sayfa",
            Self::Discover => "Keşfet",
            Self::Calendar => "Takvim",
            Self::Search => "Arama",
            Self::Detail { .. } => "Detay",
            Self::Player => "Oynatıcı",
            Self::Library => "Kütüphane",
            Self::Addons => "Eklentiler",
            Self::Settings => "Ayarlar",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoverCatalogSource {
    ImdbAdvanced,
    Cinemeta(String),
    Addon {
        addon_base_url: String,
        addon_name: String,
        catalog_id: String,
        catalog_name: String,
        catalog_type: String,
    },
}

impl Default for DiscoverCatalogSource {
    fn default() -> Self {
        Self::Cinemeta("top".to_string())
    }
}

impl DiscoverCatalogSource {
    pub fn label_tr(&self) -> String {
        match self {
            Self::ImdbAdvanced => "IMDb Gelişmiş".to_string(),
            Self::Cinemeta(id) => match id.as_str() {
                "imdbRating" => "Cinemeta · IMDb En İyiler".to_string(),
                "year" => "Cinemeta · Yeni Çıkanlar".to_string(),
                _ => "Cinemeta · Popüler".to_string(),
            },
            Self::Addon {
                addon_name,
                catalog_name,
                ..
            } => format!("{addon_name} · {catalog_name}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoZoomMode {
    #[default]
    Fit,
    Fill,
    Ultrawide21_9,
    Aspect16_9,
    Aspect4_3,
}

impl VideoZoomMode {
    pub const ALL: &'static [VideoZoomMode] = &[
        Self::Fit,
        Self::Fill,
        Self::Ultrawide21_9,
        Self::Aspect16_9,
        Self::Aspect4_3,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            VideoZoomMode::Fit => "Sığdır",
            VideoZoomMode::Fill => "Doldur",
            VideoZoomMode::Ultrawide21_9 => "21:9",
            VideoZoomMode::Aspect16_9 => "16:9",
            VideoZoomMode::Aspect4_3 => "4:3",
        }
    }

    pub fn next(self) -> Self {
        match self {
            VideoZoomMode::Fit => VideoZoomMode::Fill,
            VideoZoomMode::Fill => VideoZoomMode::Ultrawide21_9,
            VideoZoomMode::Ultrawide21_9 => VideoZoomMode::Aspect16_9,
            VideoZoomMode::Aspect16_9 => VideoZoomMode::Aspect4_3,
            VideoZoomMode::Aspect4_3 => VideoZoomMode::Fit,
        }
    }

    pub fn panscan(self) -> f64 {
        match self {
            VideoZoomMode::Fit => 0.0,
            VideoZoomMode::Fill => 1.0,
            VideoZoomMode::Ultrawide21_9 => 0.55,
            VideoZoomMode::Aspect16_9 => 0.0,
            VideoZoomMode::Aspect4_3 => 0.0,
        }
    }

    pub fn aspect_override(self) -> &'static str {
        match self {
            VideoZoomMode::Aspect16_9 => "16:9",
            VideoZoomMode::Aspect4_3 => "4:3",
            VideoZoomMode::Fit | VideoZoomMode::Fill | VideoZoomMode::Ultrawide21_9 => "-1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SleepTimerMode {
    #[default]
    Off,
    Minutes(u32),
    EndOfEpisode,
}

impl SleepTimerMode {
    pub fn label_tr(self) -> String {
        match self {
            Self::Off => "Kapalı".to_string(),
            Self::Minutes(m) => format!("{m} dk"),
            Self::EndOfEpisode => "Bölüm Sonu".to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerSettingsPage {
    #[default]
    Root,
    Speed,
    Audio,
    Shader,
    Display,
}

impl PlayerSettingsPage {
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Root => "Ayarlar",
            Self::Speed => "Hız",
            Self::Audio => "Ses Kanalı",
            Self::Shader => "GPU Shader",
            Self::Display => "Görüntü & Bilgi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoPlayerMode {
    Default,
    Subtitles,
    AiSub,
    XRay,
    Shaders,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DemoPlayerPopover {
    Episodes,
    Sources,
    Shortcuts,
    Settings,
    Display,
    Audio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    Appearance,
    PlaybackGpu,
    AiSubtitles,
    BackupSystem,
}

impl SettingsTab {
    pub const ALL: &'static [SettingsTab] = &[
        SettingsTab::Appearance,
        SettingsTab::PlaybackGpu,
        SettingsTab::AiSubtitles,
        SettingsTab::BackupSystem,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "Görünüm",
            SettingsTab::PlaybackGpu => "Oynatma & GPU",
            SettingsTab::AiSubtitles => "AI Altyazı",
            SettingsTab::BackupSystem => "Yedek & Sistem",
        }
    }

    pub fn from_cli(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "appearance" | "gorunum" | "görünüm" | "theme" | "tema" => {
                Some(SettingsTab::Appearance)
            }
            "playback" | "playback-gpu" | "playback_gpu" | "gpu" | "oynatma" => {
                Some(SettingsTab::PlaybackGpu)
            }
            "ai" | "ai-sub" | "ai-subtitles" | "ai_subtitles" | "altyazi" | "altyazı" => {
                Some(SettingsTab::AiSubtitles)
            }
            "backup" | "system" | "backup-system" | "backup_system" | "yedek" | "sistem" => {
                Some(SettingsTab::BackupSystem)
            }
            _ => None,
        }
    }
}

/// Pure route history stack helper (max 20 entries) for Back/Forward navigation.
pub(crate) fn push_route_history(
    history: &mut Vec<Route>,
    forward_history: &mut Vec<Route>,
    current: Route,
) {
    forward_history.clear();
    if !matches!(current, Route::Player) {
        history.push(current);
        if history.len() > 20 {
            history.remove(0);
        }
    }
}

/// Pure Back navigation helper updating `history` and `forward_history`.
pub(crate) fn step_route_back(
    current: &Route,
    history: &mut Vec<Route>,
    forward_history: &mut Vec<Route>,
) -> Option<Route> {
    if matches!(current, Route::Player) {
        return None;
    }
    let target = if let Some(prev) = history.pop() {
        prev
    } else if !matches!(current, Route::Home) {
        Route::Home
    } else {
        return None;
    };
    forward_history.push(current.clone());
    if forward_history.len() > 20 {
        forward_history.remove(0);
    }
    Some(target)
}

/// Pure Forward navigation helper updating `history` and `forward_history`.
pub(crate) fn step_route_forward(
    current: &Route,
    history: &mut Vec<Route>,
    forward_history: &mut Vec<Route>,
) -> Option<Route> {
    if matches!(current, Route::Player) {
        return None;
    }
    let next = forward_history.pop()?;
    history.push(current.clone());
    if history.len() > 20 {
        history.remove(0);
    }
    Some(next)
}

/// Computes the exact OS titlebar string for the current route and playback state.
pub(crate) fn compute_window_title(
    route: &Route,
    now_playing_meta: Option<&MetaDetail>,
    now_playing_episode: Option<&EpisodeInfo>,
    media_title: Option<&str>,
) -> String {
    if !matches!(route, Route::Player) {
        return "AetherPlayer".to_string();
    }
    if let Some(meta) = now_playing_meta {
        if let Some(ep) = now_playing_episode {
            return format!("{} · S{} E{} — AetherPlayer", meta.name, ep.season, ep.episode);
        }
        return format!("{} — AetherPlayer", meta.name);
    }
    if let Some(title) = media_title.map(str::trim).filter(|s| !s.is_empty()) {
        return format!("{title} — AetherPlayer");
    }
    "AetherPlayer".to_string()
}

/// Pure gate determining whether an `on_mpv_state_update` snapshot requires a GPUI redraw.
/// Returns `false` during idle fullscreen D3D11 playback with HUD hidden and no overlay/state changes,
/// gating Up-Next and Sleep countdown updates to whole-second changes only and avoiding 6Hz wakeups
/// solely for `sub_translating` (AI progress pushes call `cx.notify()` directly).
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_notify_mpv_update(
    in_player_route: bool,
    gpu_direct_active: bool,
    hud_visible_before_or_after: bool,
    any_overlay_open: bool,
    state_changed: bool,
    skip_segment_changed: bool,
    countdown_whole_sec_changed: bool,
    up_next_window_changed: bool,
    osd_active_or_changed: bool,
    sub_translating_changed: bool,
) -> bool {
    if !in_player_route || !gpu_direct_active {
        return true;
    }
    hud_visible_before_or_after
        || any_overlay_open
        || state_changed
        || skip_segment_changed
        || countdown_whole_sec_changed
        || up_next_window_changed
        || osd_active_or_changed
        || sub_translating_changed
}

/// Pure synchronization state for the unified Apple x Vidstack Cinema Player settings popover
/// (`player_settings_open` / `player_settings_page`) and legacy shader/audio popover flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PlayerSettingsSyncState {
    pub player_settings_open: bool,
    pub player_settings_page: PlayerSettingsPage,
    pub shader_popover_open: bool,
    pub audio_popover_open: bool,
}

impl PlayerSettingsSyncState {
    pub(crate) fn toggle_root(&mut self) -> bool {
        if self.player_settings_open {
            self.close();
            false
        } else {
            self.player_settings_open = true;
            self.player_settings_page = PlayerSettingsPage::Root;
            self.shader_popover_open = false;
            self.audio_popover_open = false;
            true
        }
    }

    pub(crate) fn open_page(&mut self, page: PlayerSettingsPage) {
        self.player_settings_open = true;
        self.player_settings_page = page;
        self.shader_popover_open = matches!(page, PlayerSettingsPage::Shader);
        self.audio_popover_open = matches!(page, PlayerSettingsPage::Audio);
    }

    pub(crate) fn set_page(&mut self, page: PlayerSettingsPage) {
        self.open_page(page);
    }

    pub(crate) fn toggle_shader(&mut self) -> bool {
        if (self.player_settings_open && self.player_settings_page == PlayerSettingsPage::Shader)
            || self.shader_popover_open
        {
            self.close();
            false
        } else {
            self.open_page(PlayerSettingsPage::Shader);
            true
        }
    }

    pub(crate) fn toggle_audio(&mut self) -> bool {
        if (self.player_settings_open && self.player_settings_page == PlayerSettingsPage::Audio)
            || self.audio_popover_open
        {
            self.close();
            false
        } else {
            self.open_page(PlayerSettingsPage::Audio);
            true
        }
    }

    pub(crate) fn close(&mut self) {
        self.player_settings_open = false;
        self.player_settings_page = PlayerSettingsPage::Root;
        self.shader_popover_open = false;
        self.audio_popover_open = false;
    }
}

/// Pure Escape-key precedence on `Route::Detail` (dropdown -> `Kaynaklar` sheet -> `go_back`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetailEscapeAction {
    CloseDropdown,
    CloseSourcesSheet,
    GoBack,
    None,
}

pub(crate) fn resolve_detail_escape_action(
    route: &Route,
    open_dropdown: OpenDropdown,
    detail_sources_open: bool,
) -> DetailEscapeAction {
    if open_dropdown != OpenDropdown::None {
        return DetailEscapeAction::CloseDropdown;
    }
    if matches!(route, Route::Detail { .. }) {
        if detail_sources_open {
            DetailEscapeAction::CloseSourcesSheet
        } else {
            DetailEscapeAction::GoBack
        }
    } else {
        DetailEscapeAction::None
    }
}

/// Pure player shortcut resolver for Subtitle Studio (`S` / `Shift+S`),
/// subtitle delay (`G` / `H` unmodified), and GPU Shader cycling (`Shift+G`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlayerSubShaderShortcut {
    ToggleSubStudio,
    SubDelayMinus,
    SubDelayPlus,
    CycleShaderProfile,
}

pub(crate) fn resolve_player_sub_shader_shortcut(
    key: &str,
    shift: bool,
    in_player: bool,
) -> Option<PlayerSubShaderShortcut> {
    if !in_player {
        return None;
    }
    match key.to_ascii_lowercase().as_str() {
        "s" => Some(PlayerSubShaderShortcut::ToggleSubStudio),
        "g" if shift => Some(PlayerSubShaderShortcut::CycleShaderProfile),
        "g" => Some(PlayerSubShaderShortcut::SubDelayMinus),
        "h" if !shift => Some(PlayerSubShaderShortcut::SubDelayPlus),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveInput {
    None,
    TopSearch,
    DiscoverTopic,
    CommandPalette,
    NewCollection,
    LoginEmail,
    LoginPassword,
    CustomAddonUrl,
    AddonsCatalogSearch,
    LibrarySearch,
    AiApiKey,
    AiModel,
    AiBaseUrl,
}

#[derive(Debug, Clone)]
pub enum AiSubSource {
    Online {
        index: usize,
        candidate: SubtitleCandidate,
    },
    Embedded {
        mpv_sid: i64,
        ff_index: Option<i64>,
        rel_sub_idx: usize,
        label: String,
        codec: Option<String>,
    },
    LocalFile {
        path: PathBuf,
        label: String,
    },
}

impl AiSubSource {
    pub fn display_label(&self) -> String {
        match self {
            Self::Online { candidate, .. } => {
                let name = candidate
                    .movie_release_name
                    .as_deref()
                    .or(candidate.subtitle_file_name.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(candidate.label.as_str());
                format!("{} · {}", candidate.source, name)
            }
            Self::Embedded { label, codec, .. } => {
                if let Some(c) = codec.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("Gömülü: {label} ({})", c.to_uppercase())
                } else {
                    format!("Gömülü: {label}")
                }
            }
            Self::LocalFile { label, .. } => format!("Yerel: {label}"),
        }
    }

    pub fn source_key(&self) -> String {
        match self {
            Self::Online { candidate, .. } => format!("online:{}", candidate.url),
            Self::Embedded {
                mpv_sid,
                ff_index,
                rel_sub_idx,
                label,
                ..
            } => format!(
                "embedded:sid={mpv_sid}:ff={:?}:rel={rel_sub_idx}:{}",
                ff_index, label
            ),
            Self::LocalFile { path, .. } => format!("local:{}", path.display()),
        }
    }
}

/// Pure helper checking whether a Turkish subtitle exists in online candidates or embedded MPV tracks.
pub fn has_turkish_subtitle_in(candidates: &[SubtitleCandidate], tracks: &[MpvTrack]) -> bool {
    if candidates.iter().any(|c| c.lang_code == "tr") {
        return true;
    }
    tracks.iter().any(|t| {
        t.track_type == "sub"
            && !t.external
            && normalize_lang(t.lang.as_deref().unwrap_or("")) == "tr"
    })
}

/// Pure helper selecting the best English subtitle source for AI translation:
/// 1. Highest-ranked online English subtitle candidate (`lang_code == "en"`).
/// 2. Else if `ffmpeg_available`, first embedded non-external non-forced text English MPV track.
pub fn best_english_subtitle_source_in(
    candidates: &[SubtitleCandidate],
    tracks: &[MpvTrack],
    ffmpeg_available: bool,
) -> Option<AiSubSource> {
    if let Some((index, candidate)) = candidates
        .iter()
        .enumerate()
        .find(|(_, cand)| cand.lang_code == "en" && !cand.is_forced)
    {
        return Some(AiSubSource::Online {
            index,
            candidate: candidate.clone(),
        });
    }

    if !ffmpeg_available {
        return None;
    }

    let mut rel_sub_idx = 0usize;
    for tr in tracks {
        if tr.track_type != "sub" || tr.external {
            continue;
        }
        let current_rel = rel_sub_idx;
        rel_sub_idx += 1;

        if tr.forced || is_forced_or_signs_title(tr.title.as_deref()) {
            continue;
        }

        if normalize_lang(tr.lang.as_deref().unwrap_or("")) == "en"
            && is_text_subtitle_codec(tr.codec.as_deref())
        {
            let label = tr
                .title
                .clone()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| tr.lang.as_deref().map(|l| l.to_uppercase()))
                .unwrap_or_else(|| format!("Parça #{}", tr.id));
            return Some(AiSubSource::Embedded {
                mpv_sid: tr.id,
                ff_index: tr.ff_index,
                rel_sub_idx: current_rel,
                label,
                codec: tr.codec.clone(),
            });
        }
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubStudioTab {
    Subtitles,
    Sync,
    Appearance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewTab {
    #[default]
    Episodes,
    Reviews,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OpenDropdown {
    #[default]
    None,
    DiscoverTheme,
    DiscoverGenre,
    DiscoverCatalog,
    DiscoverFilters,
    DiscoverSort,
    SearchType,
    SearchImdb,
    SearchSort,
    LibraryType,
    LibraryCollection,
    LibrarySort,
    LibraryStatsModal,
    DetailStreamFilter,
    DetailWatchMenu,
    StremioEmailModal,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstRunBootstrapState {
    Idle,
    Probing,
    Running {
        active: RuntimeComponent,
        completed_steps: u8,
        total_steps: u8,
        percent: u8,
        label: String,
        blocks_playback: bool,
    },
    Ready,
    Failed {
        component: RuntimeComponent,
        message: String,
    },
}

#[derive(Debug, Clone)]
pub enum PendingPlaybackAction {
    ResumeContinueWatching(MetaSummary),
    PlayMetaSmart {
        media_type: String,
        id: String,
    },
    PlayBestStream,
    PlayRankedStream {
        ranked: RankedStream,
        use_failover: bool,
        resume_pos: Option<f64>,
    },
}

pub(crate) fn is_smoke_test_process() -> bool {
    std::env::args().any(|a| a == "--smoke-test")
}

/// Promotes an actively running runtime bootstrap for `target` into a playback-blocking state
/// without cancelling or restarting the in-flight download. Returns `true` when promoted.
pub(crate) fn promote_running_bootstrap_for_component(
    state: &mut FirstRunBootstrapState,
    target: RuntimeComponent,
    label_override: Option<&str>,
) -> bool {
    if let FirstRunBootstrapState::Running {
        active,
        label,
        blocks_playback,
        ..
    } = state
    {
        if *active == target {
            *blocks_playback = true;
            if let Some(custom) = label_override {
                *label = custom.to_string();
            }
            return true;
        }
    }
    false
}

/// Synthesizes a clean `ReleaseInfo` banner model for a cryptographically verified `StagedUpdate`
/// detected on disk from a previous session so `<1 sn` instant restart update is immediately offered.
pub(crate) fn synthesize_staged_release_info(staged: &StagedUpdate) -> ReleaseInfo {
    let tag_url = format!("{GITHUB_RELEASES_URL}/tag/v{}", staged.version);
    ReleaseInfo {
        version: staged.version.clone(),
        tag_name: format!("v{}", staged.version),
        html_url: tag_url.clone(),
        name: Some(format!("AetherPlayer v{}", staged.version)),
        published_at: None,
        body: Some(
            "Güncelleme arka planda indirildi ve SHA-256 ile doğrulandı. Yeniden başlatılarak anında uygulanmaya hazır."
                .to_string(),
        ),
        zip_asset_name: Some(format!("AetherPlayer-v{}-windows-x64.zip", staged.version)),
        zip_asset_url: Some(tag_url.clone()),
        zip_asset_size: None,
        sha256sums_url: Some(tag_url),
    }
}

/// Pure decision gate controlling whether silent background pre-staging should start when an
/// update is discovered at startup.
#[allow(clippy::too_many_arguments)]
pub(crate) fn should_trigger_silent_update_staging(
    demo_showcase: bool,
    auto_download_updates: bool,
    has_auto_update_assets: bool,
    writable_in_place: bool,
    dismissed_version: Option<&str>,
    staged_version: Option<&str>,
    has_active_playback: bool,
    already_busy: bool,
    candidate_version: &str,
) -> bool {
    !demo_showcase
        && auto_download_updates
        && has_auto_update_assets
        && writable_in_place
        && dismissed_version != Some(candidate_version)
        && staged_version != Some(candidate_version)
        && !has_active_playback
        && !already_busy
}

pub struct AetherApp {
    focus_handle: FocusHandle,
    image_cache: Entity<BoundedLruImageCache>,
    client: StremioClient,
    mpv: MpvController,
    streaming_bridge: StreamingBridge,
    gpui_hwnd: Option<isize>,
    last_window_title: String,

    pub brand_logo: Option<Arc<RenderImage>>,
    pub disk_cache_stats: Option<crate::DiskImageCacheStats>,
    pub cache_clear_msg: Option<String>,

    pub route: Route,
    pub history: Vec<Route>,
    pub forward_history: Vec<Route>,
    pub active_input: ActiveInput,
    pub input_select_all: bool,
    pub open_dropdown: OpenDropdown,
    pub demo_showcase: bool,
    showcase_cinema_overlay: Option<DemoPlayerMode>,
    showcase_trailer_seek_sec: f64,

    // Responsive Full-Viewport Tracking (1440px / 1920px / 2560px)
    pub viewport_width_px: f32,
    pub viewport_height_px: f32,
    pub window_active: bool,

    // Quick-Preview Cinema Sheet (Apple TV+ x Stremio right-side sheet)
    pub preview_meta: Option<MetaDetail>,
    pub preview_summary: Option<MetaSummary>,
    pub preview_loading: bool,
    pub preview_season: u32,
    pub preview_is_random: bool,
    preview_gen: u64,

    // In-App 60fps GPU Trailer Mode
    pub playing_trailer: bool,
    pub trailer_loading: bool,
    pub trailer_source_label: Option<String>,
    trailer_gen: u64,
    trailer_gen_atomic: Arc<AtomicU64>,

    // Automatic Turkish Synopses & Episode Overviews Cache (bounded at 800 entries)
    pub tr_cache: HashMap<String, String>,
    tr_cache_order: VecDeque<String>,
    tr_in_flight: HashSet<String>,
    pub show_original_text: bool,

    // Real IMDb User Reviews (Auto-Translated to Turkish via Progressive Pipeline; bounded at 80)
    pub reviews_cache: HashMap<String, TitleReviewsBundle>,
    reviews_cache_order: VecDeque<String>,
    pub reviews_loading_id: Option<String>,
    reviews_in_flight: HashSet<String>,
    reviews_translating_ids: HashSet<String>,
    pub preview_tab: PreviewTab,
    pub expanded_reviews: HashSet<String>,
    pub revealed_spoilers: HashSet<String>,
    pub original_reviews: HashSet<String>,

    // 120fps / 185Hz Smooth Damped Scrolling & Mouse-Draggable Horizontal Rails
    pub home_scroll: SmoothScrollState,
    pub discover_scroll: SmoothScrollState,
    pub calendar_scroll: SmoothScrollState,
    pub search_scroll: SmoothScrollState,
    pub library_scroll: SmoothScrollState,
    pub detail_scroll: SmoothScrollState,
    pub detail_sources_scroll: SmoothScrollState,
    pub detail_similar_scroll: SmoothScrollState,
    pub addons_scroll: SmoothScrollState,
    pub settings_scroll: SmoothScrollState,
    pub hover_reviews_scroll: SmoothScrollState,
    pub preview_drawer_scroll: SmoothScrollState,
    pub person_drawer_scroll: SmoothScrollState,
    pub taste_rail_scroll: SmoothScrollState,
    rail_scrolls: HashMap<String, SmoothScrollState>,
    active_rail_drag: Option<RailDragState>,
    last_rail_drag_ended: Option<Instant>,

    // Memoized O(1) Home / Discover / Search / Detail / Library Caches (0 allocs/frame!)
    library_version: u64,
    cached_library_version: u64,
    cached_library_counts: LibraryCounts,
    cached_watch_stats: LibraryWatchStats,
    cached_continue_watching: Vec<LibraryEntry>,
    cached_stremio_shelf: Vec<LibraryEntry>,
    cached_completed_ids: HashSet<String>,
    cached_in_library_ids: Arc<HashSet<String>>,
    cached_filtered_library_sig: Option<(
        u64,
        LibraryFilterTab,
        Option<String>,
        Option<String>,
        String,
        LibrarySort,
    )>,
    cached_filtered_library: Vec<LibraryEntry>,
    cached_filtered_library_summaries: Vec<MetaSummary>,
    pub library_visible_limit: usize,

    home_data_version: u64,
    cached_home_version: u64,
    cached_home_hero_slides: Vec<MetaSummary>,
    cached_home_top_rated_mixed: Vec<MetaSummary>,
    cached_home_new_releases_mixed: Vec<MetaSummary>,

    discover_data_version: u64,
    cached_discover_sig: Option<DiscoverCacheSig>,
    cached_discover_filtered: Vec<MetaSummary>,

    search_data_version: u64,
    cached_search_sig: Option<SearchCacheSig>,
    cached_search_filtered: Vec<MetaSummary>,
    cached_search_movies: Vec<MetaSummary>,
    cached_search_series: Vec<MetaSummary>,
    cached_search_local: Vec<LibraryEntry>,

    stream_data_version: u64,
    cached_streams_sig: Option<(u64, StreamFilter, bool, bool)>,
    cached_filtered_streams: Vec<RankedStream>,

    // Non-Blocking Coalesced Atomic Disk Persistence (0 UI-thread fs::write stalls!)
    library_save_gen: Arc<AtomicU64>,
    library_save_lock: Arc<Mutex<()>>,
    last_portable_mirror: Arc<Mutex<Option<Instant>>>,
    config_save_gen: Arc<AtomicU64>,
    config_save_lock: Arc<Mutex<()>>,
    session_save_gen: Arc<AtomicU64>,
    session_save_lock: Arc<Mutex<()>>,
    sub_prefs_save_gen: Arc<AtomicU64>,
    sub_prefs_save_lock: Arc<Mutex<()>>,

    // Live Lightweight Inline Hover Trailer Engine + Balanced Stillness-Dwell Hover Stage
    preview_trailer: PreviewTrailerPlayer,
    pub preview_trailer_state: PreviewTrailerState,
    pub active_preview_frame: Option<VideoFrame>,
    pub active_preview_key: Option<String>,
    pub active_preview_source_label: Option<String>,
    active_preview_resolved: Option<ResolvedTrailer>,
    preview_trailer_gen: u64,
    pub hover_stage_summary: Option<MetaSummary>,
    pub hover_stage_detail: Option<MetaDetail>,
    pub hover_stage_pinned: bool,
    pub hover_stage_opacity: f32,
    hover_stage_opened_at: Option<Instant>,
    hover_trailer_delay_gen: u64,
    last_scroll_activity: Instant,
    last_mouse_pos: Option<Point<Pixels>>,
    hover_candidate_anchor: Option<Point<Pixels>>,
    hover_candidate_moved_at: Instant,
    hover_candidate_summary: Option<MetaSummary>,
    hover_prewarm_gen: u64,
    hover_armed_on_route: bool,
    route_mouse_anchor: Option<Point<Pixels>>,
    hover_stage_gen: u64,
    hover_poster_id: Option<String>,
    hover_stage_hovered: bool,
    hover_open_gen: u64,
    hover_leave_gen: u64,
    hero_hover_gen: u64,
    banner_hover_gen: u64,

    pub config: AppConfig,
    pub session: StremioSession,
    pub library: LibraryStore,

    pub mpv_state: MpvState,
    pub server_health: Option<crate::player::ServerHealth>,
    server_health_checked_at: Option<Instant>,
    pub server_starting: bool,
    pub libmpv_available: bool,
    pub libmpv_path: Option<String>,
    video_host_visible: bool,

    // Home, Discover Pro & Search Hub
    pub home_bundle: HomeCatalogBundle,
    pub home_loading: bool,
    pub home_error: Option<String>,
    home_last_refreshed: Instant,
    pub hero_slide_index: usize,
    pub home_genre: String,
    pub home_genre_items: Vec<MetaSummary>,
    pub genre_loading: bool,

    pub discover_type: String,
    pub discover_genre: String,
    pub discover_theme: Option<DiscoverTheme>,
    pub discover_custom_topic: String,
    pub discover_catalog_source: DiscoverCatalogSource,
    pub discover_filter: DiscoverFilter,
    pub discover_mood: Option<String>,
    pub discover_items: Vec<MetaSummary>,
    pub discover_total: Option<u64>,
    pub discover_next_cursor: Option<String>,
    pub discover_source_label: String,
    pub discover_error: Option<String>,
    discover_server_filtered: bool,
    pub discover_loading: bool,
    pub discover_loading_more: bool,
    pub discover_skip: usize,
    pub discover_has_more: bool,
    discover_gen: u64,
    pub discover_random_pick: Option<MetaSummary>,
    discover_random_seed: u64,

    pub search_query: String,
    pub search_results: Vec<MetaSummary>,
    pub search_people: Vec<SearchPersonHit>,
    pub search_concept_label: Option<String>,
    pub search_concept_theme: Option<DiscoverTheme>,
    search_last_auto_type: Option<String>,
    pub search_loading: bool,
    pub search_stage2_loading: bool,
    pub search_selected_idx: Option<usize>,
    search_gen_atomic: Arc<AtomicU64>,
    search_task: Option<gpui::Task<()>>,
    pub search_type_filter: Option<String>,
    pub search_min_imdb: Option<f32>,
    pub search_sort: DiscoverSort,

    // Detail & Smart Streams
    pub detail_meta: Option<MetaDetail>,
    pub detail_loading: bool,
    pub detail_error: Option<String>,
    detail_gen: u64,
    pub detail_sources_open: bool,
    pub detail_similar_for_id: Option<String>,
    pub detail_similar_items: Vec<MetaSummary>,
    pub detail_similar_loading: bool,
    detail_similar_gen: u64,
    pub selected_season: u32,
    pub selected_episode: Option<(u32, u32)>,
    pub selected_video_id: Option<String>,

    pub detail_play_preparing: bool,
    pub stream_report: AddonStreamFetchReport,
    pub stream_rank: StreamRankResult,
    pub streams_loading: bool,
    stream_gen: u64,
    pub stream_filter: StreamFilterOptions,
    stream_ram_cache: HashMap<StreamCacheKey, CachedStreamEntry>,
    active_failover_streams: Vec<RankedStream>,
    last_failover_osd_idx: Option<usize>,
    pub session_failed_streams: HashMap<String, Instant>,
    pub pending_resume_pos: Option<f64>,
    pub player_recovery_open: bool,
    pub player_zero_streams: bool,

    // Full-Window Cinema Player, Companion Studio, X-Ray & Skip Intro
    pub pre_player_route: Route,
    pub active_video_frame: Option<VideoFrame>,
    last_synced_render_size: (u32, u32),
    pub now_playing_meta: Option<MetaDetail>,
    pub now_playing_episode: Option<EpisodeInfo>,
    pub now_playing_stream: Option<RankedStream>,
    pub player_bar_expanded: bool,
    pub sub_studio_open: bool,
    pub sub_studio_tab: SubStudioTab,
    pub audio_popover_open: bool,
    pub xray_open: bool,
    pub shader_popover_open: bool,
    pub player_settings_open: bool,
    pub player_settings_page: PlayerSettingsPage,
    pub player_episodes_open: bool,
    pub player_episodes_season: u32,
    pub player_sources_open: bool,
    pub player_shortcuts_open: bool,
    pub always_on_top: bool,
    pub pip_mode: bool,
    pip_restore: Option<PipRestoreState>,
    pub sleep_timer_mode: SleepTimerMode,
    pub sleep_timer_deadline: Option<Instant>,
    sleep_timer_gen: u64,
    last_sleep_countdown_sec: Option<u64>,
    temp_sub_gen: u64,
    temp_sub_restore_hidden: bool,
    pending_arrow_seek_delta: f64,
    pending_arrow_seek_gen: u64,
    pub up_next_countdown_started_at: Option<Instant>,
    last_up_next_countdown_sec: Option<u64>,
    pub player_episodes_scroll: ScrollHandle,
    pub player_sources_scroll: ScrollHandle,
    pub video_zoom_mode: VideoZoomMode,
    window_bg_transparent: bool,

    // Auto-Hiding Cinema HUD, Drag-to-Seek, Drag-to-Volume & OSD Capsule
    pub hud_visible: bool,
    hud_hide_gen: u64,
    hud_pinned_for_demo: bool,
    last_mouse_hud_wake: Instant,
    pause_xray_gen: u64,
    pub seekbar_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub volume_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub dragging_seek: bool,
    pub seek_preview_ratio: Option<f64>,
    pub seek_hover_ratio: Option<f64>,
    pub dragging_volume: bool,
    last_drag_seek_dispatch: Instant,
    pub player_osd: Option<String>,
    player_osd_gen: u64,
    pub up_next_dismissed: bool,
    pub demo_player_mode: Option<DemoPlayerMode>,
    pending_autoplay_streams: bool,
    play_gen: u64,
    canvas_first_click_toggled_pause: bool,

    pub sub_prefs: SubPrefsStore,
    pub active_sub_raw_cues: Vec<SubtitleCue>,
    pub active_sub_vtt_path: Option<PathBuf>,
    pub active_sub_lang: Option<String>,
    pub sub_sync_point_a: Option<(f64, f64)>,
    pub sub_fps_mismatch_hint: Option<(f64, f64)>,
    pub sub_duration_warning: Option<String>,
    pub sub_anchor_sync_busy: bool,
    pub sub_anchor_sync_result: Option<AnchorSyncResult>,
    pub sub_managed_ext_sid: Option<i64>,
    active_sub_affine: (f64, f64),
    active_sub_fingerprint: String,
    active_sub_is_manual: bool,
    active_sub_manual_label: Option<String>,
    sub_dual_secondary_sid: Option<i64>,
    sub_single_tr_vtt_path: Option<PathBuf>,
    sub_anchor_gen: u64,

    pub sub_candidates: Vec<SubtitleCandidate>,
    pub sub_loading: bool,
    pub sub_active_index: Option<usize>,
    pub sub_translating: bool,
    pub sub_status_msg: Option<String>,
    pub sub_online_mpv_sid: Option<i64>,
    pub sub_blacklisted_urls: HashSet<String>,
    pub sub_blacklisted_sids: HashSet<i64>,
    pub sub_pending_auto_apply: bool,
    pub sub_active_online_url: Option<String>,
    pub sub_active_source_label: Option<String>,
    sub_search_gen: u64,
    pub ai_sub_job_id: u64,
    pub ai_sub_cancel: Option<Arc<AtomicBool>>,
    pub ai_sub_progress: Option<AiTranslationProgress>,
    pub ai_sub_error: Option<String>,
    pub ai_sub_needs_setup: bool,
    pub ai_sub_mpv_sid: Option<i64>,
    pub ai_sub_source_label: Option<String>,
    pub ai_ollama_models: Vec<String>,
    pub ai_ollama_scanning: bool,
    pub ai_test_busy: bool,
    pub ai_test_status: Option<(bool, String)>,
    pub local_ai_status: LocalAiInstallStatus,
    local_ai_status_gen: u64,
    pub local_ai_installing: bool,
    pub local_ai_install_progress: Option<LocalAiDownloadProgress>,
    pub local_ai_install_error: Option<String>,
    local_ai_install_cancel: Option<Arc<AtomicBool>>,
    local_ai_install_gen: u64,
    pub ai_advanced_expanded: bool,
    pub ffmpeg_available: bool,
    pub skip_segments: Vec<SkipSegment>,
    last_progress_save: Instant,
    last_auto_skip_id: Option<String>,

    // Library
    pub library_filter: LibraryFilter,
    pub new_collection_input: String,
    pub creating_collection: bool,

    // Addons & Settings
    pub addons_tab: AddonCatalogTab,
    pub addons_category: AddonCatalogCategory,
    pub addons_catalog_search: String,
    pub addons_catalog_bundle: AddonCatalogBundle,
    pub addons_catalog_loading: bool,
    pub addons_installing_urls: HashSet<String>,
    pub starter_pack_installing: bool,
    addons_catalog_gen: u64,
    pub settings_tab: SettingsTab,
    pub health_results: Vec<AddonHealthResult>,
    pub health_scanning: bool,
    pub health_only_errors: bool,
    pub login_email: String,
    pub login_password: String,
    pub login_busy: bool,
    pub login_message: Option<String>,
    pub link_code: Option<StremioLinkCode>,
    pub link_polling: bool,
    pub link_status_msg: Option<String>,
    link_poll_gen: u64,
    pub stremio_sync_busy: bool,
    pub stremio_enrich_busy: bool,
    pub custom_addon_url: String,
    pub addon_install_busy: bool,
    pub backup_status: Option<String>,
    pub pending_cloud_push_ids: HashSet<String>,
    pending_cloud_push_items: HashMap<String, CloudLibraryPutItem>,
    pub cloud_push_busy: bool,
    pub last_cloud_push_status: Option<String>,
    pub portable_backup_snapshot_count: usize,

    // Command Palette (Ctrl+K)
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_selected: usize,

    // Release Calendar (`Route::Calendar`)
    pub calendar_schedule: Option<CalendarSchedule>,
    pub calendar_loading: bool,
    pub calendar_hide_watched: bool,
    pub calendar_selected_day: Option<chrono::NaiveDate>,
    calendar_gen: u64,

    // Clickable Person Filmography Slide-Over Drawer
    pub person_drawer_open: bool,
    pub person_drawer_query: String,
    pub person_drawer_profile: Option<PersonProfile>,
    pub person_drawer_loading: bool,
    pub person_drawer_error: Option<String>,
    pub person_drawer_filter: PersonCreditsFilter,
    pub person_drawer_bio_expanded: bool,
    person_drawer_gen: u64,

    // Local "Senin Zevkine Göre" Taste Engine & Dismiss Undo
    pub taste_profile: Option<TasteProfile>,
    pub taste_recs: Vec<MetaSummary>,
    pub taste_recs_loading: bool,
    pub taste_recs_sig: Option<u64>,
    pub last_dismissed_title: Option<(String, String)>,
    taste_gen: u64,

    // Single-Flight Next-Episode Background Stream Prefetcher (0 UI wakeups, 15m TTL)
    prefetched_next_episode: Option<PrefetchedEpisodeStreams>,
    prefetch_in_flight_key: Option<NextEpisodePrefetchKey>,
    prefetch_attempted_key: Option<NextEpisodePrefetchKey>,
    next_ep_p2p_warmed_key: Option<NextEpisodePrefetchKey>,
    pending_prefetched_video_id: Option<String>,
    pending_prefetched_sub_candidates: Vec<SubtitleCandidate>,
    pending_prefetched_tr_vtt: Option<(SubtitleCandidate, ValidatedSubtitle)>,
    pending_prefetched_skip_segments: Option<Vec<SkipSegment>>,
    demo_chapters_override: Option<Vec<MpvChapter>>,

    // Zero-Touch Runtime Bootstrap & Pure Win32 OS Integration (v0.6.0)
    pub runtime_health: RuntimeHealthSnapshot,
    pub bootstrap_state: FirstRunBootstrapState,
    pub pending_playback_after_bootstrap: Option<PendingPlaybackAction>,
    pub protocol_status: ProtocolHandlerStatus,
    pub shortcut_status: ShortcutStatus,
    bootstrap_gen: u64,
    bootstrap_cancel: Option<Arc<AtomicBool>>,
    bootstrap_progress: Option<Arc<BootstrapProgress>>,
    last_server_bootstrap_ok_at: Option<Instant>,

    // Fresh-PC `libmpv-2.dll` Setup Guide & 1-Click GitHub Auto-Updater
    pub libmpv_guide_open: bool,
    pub update_check_busy: bool,
    pub update_check_outcome: Option<UpdateCheckOutcome>,
    pub update_available: Option<ReleaseInfo>,
    pub update_notes_expanded: bool,
    pub update_downloading: bool,
    pub update_progress: Option<Arc<UpdateProgress>>,
    pub update_cancel: Option<Arc<AtomicBool>>,
    pub update_error: Option<String>,
    pub update_staged: Option<StagedUpdate>,
    pub update_silent_staging: bool,
    pub update_auto_apply_on_finish: bool,
    update_download_gen: u64,

    // Quiet Apple OSD Toast
    pub toast_message: Option<String>,
    pub toast_is_error: bool,
    toast_gen: u64,
}

impl AetherApp {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_preloaded(AppConfig::load(), None, window, cx)
    }

    fn new_with_preloaded(
        config: AppConfig,
        preloaded: Option<PreloadedStartupData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let PreloadedStartupData {
            config: preloaded_config,
            session,
            mut library,
            catalog_cache,
            sub_prefs,
            demo_showcase,
        } = preloaded.unwrap_or_else(|| PreloadedStartupData {
            config: None,
            session: StremioSession::load(),
            library: LibraryStore::load(),
            catalog_cache: CatalogCache::load(),
            sub_prefs: SubPrefsStore::load(),
            demo_showcase: false,
        });
        let mut config = if demo_showcase {
            preloaded_config.unwrap_or(config)
        } else {
            config
        };
        if demo_showcase {
            config.ai_sub.api_key.clear();
        }
        // Seed global CatalogCache from PreloadedStartupData (zero double disk read!)
        seed_global_catalog_cache(catalog_cache.clone());
        // Initialize local AI status cleanly without blocking UI thread; refresh asynchronously via spawn_blocking
        let local_ai_status = Self::clean_demo_local_ai_status(config.ai_sub_local_preset);
        let ai_advanced_expanded = if demo_showcase {
            false
        } else {
            !config.ai_sub.api_key.trim().is_empty()
                || matches!(
                    config.ai_sub.provider,
                    AiSubtitleProvider::Ollama
                        | AiSubtitleProvider::Gemini
                        | AiSubtitleProvider::Groq
                        | AiSubtitleProvider::OpenRouter
                        | AiSubtitleProvider::OpenAiCompatible
                )
        };
        let backfilled_meta_count = library.backfill_metadata_from_catalog_cache(&catalog_cache);
        let initial_calendar_schedule = if demo_showcase {
            None
        } else {
            load_cached_calendar_schedule(&library)
        };
        let initial_watch_stats = compute_watch_stats(&library);
        let cached_home = catalog_cache.home_bundle.unwrap_or_default();
        let has_cached_home = !cached_home.trending_movies.is_empty()
            || !cached_home.popular_series.is_empty();
        let client = StremioClient::new();
        let mpv = MpvController::new();
        // Attach behind-GPUI D3D11 VideoHost HWND on UI thread for 60fps+ GPU shaders
        let gpui_hwnd = mpv
            .attach_gpui_window()
            .ok()
            .or_else(crate::player::discover_gpui_hwnd_on_current_thread);
        if let Some(hwnd) = gpui_hwnd {
            crate::player::video_host::apply_window_icon_to_gpui_hwnd(hwnd);
        }
        let brand_logo = decode_brand_logo_bgra();
        let streaming_bridge = StreamingBridge::with_base_url(&config.streaming_server_url);
        let mpv_state = mpv.state();
        let preview_trailer = PreviewTrailerPlayer::new();
        let preview_trailer_state = preview_trailer.state();
        // Reuse MpvController::new()'s discovered DLL path (avoids duplicate synchronous PATH scan!)
        let libmpv_path = mpv_state.dll_path.clone();
        let libmpv_available = libmpv_path.is_some();
        let ffmpeg_available = false;

        let default_lib_tab = if library.counts().stremio_library > 0 {
            LibraryFilterTab::StremioLibrary
        } else {
            LibraryFilterTab::All
        };

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let init_vp = window.viewport_size();
        let viewport_width_px = if init_vp.width.as_f32() > 100.0 {
            init_vp.width.as_f32()
        } else {
            1440.0
        };
        let viewport_height_px = if init_vp.height.as_f32() > 100.0 {
            init_vp.height.as_f32()
        } else {
            900.0
        };
        let window_active = window.is_window_active();
        let cooled_instant = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(Instant::now);

        let image_cache = BoundedLruImageCache::with_default_capacity(cx);
        let mut rail_scrolls = HashMap::with_capacity(HORIZONTAL_RAIL_IDS.len());
        for &rail_id in HORIZONTAL_RAIL_IDS {
            rail_scrolls.insert(rail_id.to_string(), SmoothScrollState::new());
        }

        let mut app = Self {
            focus_handle,
            image_cache,
            client,
            mpv,
            streaming_bridge,
            gpui_hwnd,
            last_window_title: String::new(),
            brand_logo,
            disk_cache_stats: None,
            cache_clear_msg: None,
            route: Route::Home,
            history: Vec::new(),
            forward_history: Vec::new(),
            active_input: ActiveInput::None,
            input_select_all: false,
            open_dropdown: OpenDropdown::None,
            demo_showcase,
            showcase_cinema_overlay: None,
            showcase_trailer_seek_sec: 0.0,
            viewport_width_px,
            viewport_height_px,
            window_active,
            preview_meta: None,
            preview_summary: None,
            preview_loading: false,
            preview_season: 1,
            preview_is_random: false,
            preview_gen: 0,
            playing_trailer: false,
            trailer_loading: false,
            trailer_source_label: None,
            trailer_gen: 0,
            trailer_gen_atomic: Arc::new(AtomicU64::new(0)),
            tr_cache: HashMap::new(),
            tr_cache_order: VecDeque::new(),
            tr_in_flight: HashSet::new(),
            show_original_text: false,
            reviews_cache: HashMap::new(),
            reviews_cache_order: VecDeque::new(),
            reviews_loading_id: None,
            reviews_in_flight: HashSet::new(),
            reviews_translating_ids: HashSet::new(),
            preview_tab: PreviewTab::Episodes,
            expanded_reviews: HashSet::new(),
            revealed_spoilers: HashSet::new(),
            original_reviews: HashSet::new(),
            home_scroll: SmoothScrollState::new(),
            discover_scroll: SmoothScrollState::new(),
            calendar_scroll: SmoothScrollState::new(),
            search_scroll: SmoothScrollState::new(),
            library_scroll: SmoothScrollState::new(),
            detail_scroll: SmoothScrollState::new(),
            detail_sources_scroll: SmoothScrollState::new(),
            detail_similar_scroll: SmoothScrollState::new(),
            addons_scroll: SmoothScrollState::new(),
            settings_scroll: SmoothScrollState::new(),
            hover_reviews_scroll: SmoothScrollState::new(),
            preview_drawer_scroll: SmoothScrollState::new(),
            person_drawer_scroll: SmoothScrollState::new(),
            taste_rail_scroll: SmoothScrollState::new(),
            rail_scrolls,
            active_rail_drag: None,
            last_rail_drag_ended: None,
            library_version: 1,
            cached_library_version: 0,
            cached_library_counts: LibraryCounts::default(),
            cached_watch_stats: initial_watch_stats,
            cached_continue_watching: Vec::new(),
            cached_stremio_shelf: Vec::new(),
            cached_completed_ids: HashSet::new(),
            cached_in_library_ids: Arc::new(HashSet::new()),
            cached_filtered_library_sig: None,
            cached_filtered_library: Vec::new(),
            cached_filtered_library_summaries: Vec::new(),
            library_visible_limit: 60,
            home_data_version: 1,
            cached_home_version: 0,
            cached_home_hero_slides: Vec::new(),
            cached_home_top_rated_mixed: Vec::new(),
            cached_home_new_releases_mixed: Vec::new(),
            discover_data_version: 1,
            cached_discover_sig: None,
            cached_discover_filtered: Vec::new(),
            search_data_version: 1,
            cached_search_sig: None,
            cached_search_filtered: Vec::new(),
            cached_search_movies: Vec::new(),
            cached_search_series: Vec::new(),
            cached_search_local: Vec::new(),
            stream_data_version: 1,
            cached_streams_sig: None,
            cached_filtered_streams: Vec::new(),
            library_save_gen: Arc::new(AtomicU64::new(0)),
            library_save_lock: Arc::new(Mutex::new(())),
            last_portable_mirror: Arc::new(Mutex::new(None)),
            config_save_gen: Arc::new(AtomicU64::new(0)),
            config_save_lock: Arc::new(Mutex::new(())),
            session_save_gen: Arc::new(AtomicU64::new(0)),
            session_save_lock: Arc::new(Mutex::new(())),
            sub_prefs_save_gen: Arc::new(AtomicU64::new(0)),
            sub_prefs_save_lock: Arc::new(Mutex::new(())),
            preview_trailer,
            preview_trailer_state,
            active_preview_frame: None,
            active_preview_key: None,
            active_preview_source_label: None,
            active_preview_resolved: None,
            preview_trailer_gen: 0,
            hover_stage_summary: None,
            hover_stage_detail: None,
            hover_stage_pinned: false,
            hover_stage_opacity: 1.0,
            hover_stage_opened_at: None,
            hover_trailer_delay_gen: 0,
            last_scroll_activity: cooled_instant,
            last_mouse_pos: None,
            hover_candidate_anchor: None,
            hover_candidate_moved_at: cooled_instant,
            hover_candidate_summary: None,
            hover_prewarm_gen: 0,
            hover_armed_on_route: false,
            route_mouse_anchor: None,
            hover_stage_gen: 0,
            hover_poster_id: None,
            hover_stage_hovered: false,
            hover_open_gen: 0,
            hover_leave_gen: 0,
            hero_hover_gen: 0,
            banner_hover_gen: 0,
            config,
            session,
            library,
            mpv_state,
            server_health: None,
            server_health_checked_at: None,
            server_starting: false,
            libmpv_available,
            libmpv_path: libmpv_path.clone(),
            video_host_visible: false,
            home_bundle: cached_home,
            home_loading: !has_cached_home,
            home_error: None,
            home_last_refreshed: Instant::now(),
            hero_slide_index: 0,
            home_genre: "Tümü".to_string(),
            home_genre_items: Vec::new(),
            genre_loading: false,
            discover_type: "movie".to_string(),
            discover_genre: String::new(),
            discover_theme: None,
            discover_custom_topic: String::new(),
            discover_catalog_source: DiscoverCatalogSource::default(),
            discover_filter: DiscoverFilter::default(),
            discover_mood: None,
            discover_items: Vec::new(),
            discover_total: None,
            discover_next_cursor: None,
            discover_source_label: DiscoverCatalogSource::default().label_tr(),
            discover_error: None,
            discover_server_filtered: false,
            discover_loading: false,
            discover_loading_more: false,
            discover_skip: 0,
            discover_has_more: true,
            discover_gen: 0,
            discover_random_pick: None,
            discover_random_seed: Utc::now().timestamp_millis() as u64,
            search_query: String::new(),
            search_results: Vec::new(),
            search_people: Vec::new(),
            search_concept_label: None,
            search_concept_theme: None,
            search_last_auto_type: None,
            search_loading: false,
            search_stage2_loading: false,
            search_selected_idx: None,
            search_gen_atomic: Arc::new(AtomicU64::new(0)),
            search_task: None,
            search_type_filter: None,
            search_min_imdb: None,
            search_sort: DiscoverSort::Recommended,
            detail_meta: None,
            detail_loading: false,
            detail_error: None,
            detail_gen: 0,
            detail_sources_open: false,
            detail_similar_for_id: None,
            detail_similar_items: Vec::new(),
            detail_similar_loading: false,
            detail_similar_gen: 0,
            selected_season: 1,
            selected_episode: None,
            selected_video_id: None,
            detail_play_preparing: false,
            stream_report: AddonStreamFetchReport::default(),
            stream_rank: StreamRankResult::default(),
            streams_loading: false,
            stream_gen: 0,
            stream_filter: StreamFilterOptions::default(),
            stream_ram_cache: HashMap::new(),
            active_failover_streams: Vec::new(),
            last_failover_osd_idx: None,
            session_failed_streams: HashMap::new(),
            pending_resume_pos: None,
            player_recovery_open: false,
            player_zero_streams: false,
            pre_player_route: Route::Home,
            active_video_frame: None,
            last_synced_render_size: (0, 0),
            now_playing_meta: None,
            now_playing_episode: None,
            now_playing_stream: None,
            player_bar_expanded: false,
            sub_studio_open: false,
            sub_studio_tab: SubStudioTab::Subtitles,
            audio_popover_open: false,
            xray_open: false,
            shader_popover_open: false,
            player_settings_open: false,
            player_settings_page: PlayerSettingsPage::Root,
            player_episodes_open: false,
            player_episodes_season: 1,
            player_sources_open: false,
            player_shortcuts_open: false,
            always_on_top: false,
            pip_mode: false,
            pip_restore: None,
            sleep_timer_mode: SleepTimerMode::Off,
            sleep_timer_deadline: None,
            sleep_timer_gen: 0,
            last_sleep_countdown_sec: None,
            temp_sub_gen: 0,
            temp_sub_restore_hidden: false,
            pending_arrow_seek_delta: 0.0,
            pending_arrow_seek_gen: 0,
            up_next_countdown_started_at: None,
            last_up_next_countdown_sec: None,
            player_episodes_scroll: ScrollHandle::new(),
            player_sources_scroll: ScrollHandle::new(),
            video_zoom_mode: VideoZoomMode::Fit,
            window_bg_transparent: false,
            hud_visible: true,
            hud_hide_gen: 0,
            hud_pinned_for_demo: false,
            last_mouse_hud_wake: Instant::now(),
            pause_xray_gen: 0,
            seekbar_bounds: Rc::new(Cell::new(None)),
            volume_bounds: Rc::new(Cell::new(None)),
            dragging_seek: false,
            seek_preview_ratio: None,
            seek_hover_ratio: None,
            dragging_volume: false,
            last_drag_seek_dispatch: Instant::now(),
            player_osd: None,
            player_osd_gen: 0,
            up_next_dismissed: false,
            demo_player_mode: None,
            pending_autoplay_streams: false,
            play_gen: 0,
            canvas_first_click_toggled_pause: false,
            sub_prefs,
            active_sub_raw_cues: Vec::new(),
            active_sub_vtt_path: None,
            active_sub_lang: None,
            sub_sync_point_a: None,
            sub_fps_mismatch_hint: None,
            sub_duration_warning: None,
            sub_anchor_sync_busy: false,
            sub_anchor_sync_result: None,
            sub_managed_ext_sid: None,
            active_sub_affine: (1.0, 0.0),
            active_sub_fingerprint: String::new(),
            active_sub_is_manual: false,
            active_sub_manual_label: None,
            sub_dual_secondary_sid: None,
            sub_single_tr_vtt_path: None,
            sub_anchor_gen: 0,
            sub_candidates: Vec::new(),
            sub_loading: false,
            sub_active_index: None,
            sub_translating: false,
            sub_status_msg: None,
            sub_online_mpv_sid: None,
            sub_blacklisted_urls: HashSet::new(),
            sub_blacklisted_sids: HashSet::new(),
            sub_pending_auto_apply: false,
            sub_active_online_url: None,
            sub_active_source_label: None,
            sub_search_gen: 0,
            ai_sub_job_id: 0,
            ai_sub_cancel: None,
            ai_sub_progress: None,
            ai_sub_error: None,
            ai_sub_needs_setup: false,
            ai_sub_mpv_sid: None,
            ai_sub_source_label: None,
            ai_ollama_models: Vec::new(),
            ai_ollama_scanning: false,
            ai_test_busy: false,
            ai_test_status: None,
            local_ai_status,
            local_ai_status_gen: 0,
            local_ai_installing: false,
            local_ai_install_progress: None,
            local_ai_install_error: None,
            local_ai_install_cancel: None,
            local_ai_install_gen: 0,
            ai_advanced_expanded,
            ffmpeg_available,
            skip_segments: Vec::new(),
            last_progress_save: Instant::now(),
            last_auto_skip_id: None,
            library_filter: LibraryFilter {
                tab: default_lib_tab,
                ..Default::default()
            },
            new_collection_input: String::new(),
            creating_collection: false,
            addons_tab: AddonCatalogTab::default(),
            addons_category: AddonCatalogCategory::default(),
            addons_catalog_search: String::new(),
            addons_catalog_bundle: merge_addon_catalog_bundle(Vec::new(), Vec::new(), None),
            addons_catalog_loading: false,
            addons_installing_urls: HashSet::new(),
            starter_pack_installing: false,
            addons_catalog_gen: 0,
            settings_tab: SettingsTab::Appearance,
            health_results: Vec::new(),
            health_scanning: false,
            health_only_errors: false,
            login_email: String::new(),
            login_password: String::new(),
            login_busy: false,
            login_message: None,
            link_code: None,
            link_polling: false,
            link_status_msg: None,
            link_poll_gen: 0,
            stremio_sync_busy: false,
            stremio_enrich_busy: false,
            custom_addon_url: String::new(),
            addon_install_busy: false,
            backup_status: None,
            pending_cloud_push_ids: HashSet::new(),
            pending_cloud_push_items: HashMap::new(),
            cloud_push_busy: false,
            last_cloud_push_status: None,
            portable_backup_snapshot_count: 0,
            palette_open: false,
            palette_query: String::new(),
            palette_selected: 0,
            calendar_schedule: initial_calendar_schedule,
            calendar_loading: false,
            calendar_hide_watched: false,
            calendar_selected_day: None,
            calendar_gen: 0,
            person_drawer_open: false,
            person_drawer_query: String::new(),
            person_drawer_profile: None,
            person_drawer_loading: false,
            person_drawer_error: None,
            person_drawer_filter: PersonCreditsFilter::All,
            person_drawer_bio_expanded: false,
            person_drawer_gen: 0,
            taste_profile: None,
            taste_recs: Vec::new(),
            taste_recs_loading: false,
            taste_recs_sig: None,
            last_dismissed_title: None,
            taste_gen: 0,
            prefetched_next_episode: None,
            prefetch_in_flight_key: None,
            prefetch_attempted_key: None,
            next_ep_p2p_warmed_key: None,
            pending_prefetched_video_id: None,
            pending_prefetched_sub_candidates: Vec::new(),
            pending_prefetched_tr_vtt: None,
            pending_prefetched_skip_segments: None,
            demo_chapters_override: None,
            runtime_health: if demo_showcase {
                RuntimeHealthSnapshot {
                    libmpv_ready: true,
                    libmpv_source: "Sistem kurulumu".to_string(),
                    libmpv_path: None,
                    server_binary_ready: true,
                    server_source: "Yerel P2P akış motoru".to_string(),
                    ffmpeg_ready: true,
                    ffmpeg_source: "Sistem / PATH".to_string(),
                    ffmpeg_path: None,
                    starter_addons_installed: 8,
                    starter_addons_total: 8,
                }
            } else {
                RuntimeHealthSnapshot {
                    libmpv_ready: libmpv_available,
                    libmpv_source: if libmpv_available {
                        "Hazır".to_string()
                    } else {
                        "Eksik".to_string()
                    },
                    libmpv_path: libmpv_path.as_ref().map(PathBuf::from),
                    server_binary_ready: false,
                    server_source: "Kontrol ediliyor...".to_string(),
                    ffmpeg_ready: ffmpeg_available,
                    ffmpeg_source: "Kontrol ediliyor...".to_string(),
                    ffmpeg_path: None,
                    starter_addons_installed: 0,
                    starter_addons_total: 8,
                }
            },
            bootstrap_state: if demo_showcase {
                FirstRunBootstrapState::Ready
            } else {
                FirstRunBootstrapState::Idle
            },
            pending_playback_after_bootstrap: None,
            protocol_status: if demo_showcase {
                ProtocolHandlerStatus::RegisteredToSelf
            } else {
                ProtocolHandlerStatus::NotRegistered
            },
            shortcut_status: if demo_showcase {
                ShortcutStatus {
                    desktop_exists: true,
                    start_menu_exists: true,
                }
            } else {
                ShortcutStatus::default()
            },
            bootstrap_gen: 0,
            bootstrap_cancel: None,
            bootstrap_progress: None,
            last_server_bootstrap_ok_at: None,
            libmpv_guide_open: false,
            update_check_busy: false,
            update_check_outcome: None,
            update_available: None,
            update_notes_expanded: false,
            update_downloading: false,
            update_progress: None,
            update_cancel: None,
            update_error: None,
            update_staged: None,
            update_silent_staging: false,
            update_auto_apply_on_finish: false,
            update_download_gen: 0,
            toast_message: None,
            toast_is_error: false,
            toast_gen: 0,
        };

        if backfilled_meta_count > 0 {
            app.persist_library_async();
        }
        app.ensure_view_caches();
        app.probe_ffmpeg_async(cx);
        if !app.demo_showcase {
            app.refresh_local_ai_status_async(cx);
        }
        app.load_home_catalog(cx);
        if has_cached_home {
            app.queue_home_hero_translations(cx);
            app.prewarm_home_turkish(cx);
            app.prewarm_home_hero_reviews(cx);
            app.prefetch_adjacent_hero_backdrops();
        }
        app.refresh_taste_recommendations(cx);
        app.ensure_streaming_server_ready(cx);
        app.start_mpv_state_observer(cx);
        app.start_mpv_event_observer(cx);
        app.start_mpv_frame_observer(cx);
        app.start_preview_trailer_observer(cx);

        // Auto-sync Stremio Cloud Library + Addons on startup if authenticated, then lazily enrich metadata
        if app.session.is_authenticated() && app.config.auto_sync_stremio {
            app.sync_stremio_account(cx);
        } else if !app.library.entries_needing_enrichment(12).is_empty() {
            app.enrich_missing_library_metadata(cx);
        }

        // Post-update welcome toast, pre-staged update detection, silent runtime provisioning,
        // and `stremio://` deep-link / single-instance IPC listener (skipped in demo & smoke modes)
        if !app.demo_showcase {
            if crate::cli_updated_from_version().is_some() {
                app.show_toast(
                    format!("AetherPlayer v{APP_VERSION} sürümüne güncellendi!"),
                    false,
                    cx,
                );
            }
            if !is_smoke_test_process() {
                app.detect_staged_update_on_startup(cx);
                app.schedule_first_run_bootstrap(cx);
                app.start_deep_link_and_ipc_listeners(cx);
            }
            app.schedule_startup_update_check(cx);
        }
        app
    }

    pub fn route_label(&self) -> &'static str {
        self.route.label_tr()
    }

    fn probe_ffmpeg_async(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let found = crate::tokio_handle()
                .spawn_blocking(discover_ffmpeg_path)
                .await
                .ok()
                .flatten()
                .is_some();
            if found {
                let _ = this.update(cx, |app, cx| {
                    if !app.ffmpeg_available {
                        app.ffmpeg_available = true;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn is_gpu_direct_surface(&self) -> bool {
        self.mpv.is_gpu_direct_surface()
    }

    pub fn has_active_player_video(&self) -> bool {
        if self.mpv.is_gpu_direct_surface() {
            self.mpv_state.window_open
                && self.mpv_state.first_frame_ready
                && !self.mpv_state.idle
        } else {
            self.active_video_frame.is_some()
                && self.mpv_state.window_open
                && self.mpv_state.first_frame_ready
                && !self.mpv_state.idle
        }
    }

    /// Returns `true` only when a stream/media item is actively loaded or playing
    /// (false when `libmpv` is merely pre-warmed in the background or stopped/idle).
    pub fn has_active_playback_session(&self) -> bool {
        self.mpv_state.active_url.is_some() || self.has_active_player_video()
    }

    pub fn theme(&self) -> ThemeTokens {
        ThemeTokens::from_config(self.config.theme, self.config.scale)
    }

    // ========================================================================
    // MEMOIZED O(1) LIBRARY CACHES & NON-BLOCKING ATOMIC DISK PERSISTENCE
    // ========================================================================

    fn mark_library_dirty(&mut self) {
        self.library_version = self.library_version.wrapping_add(1);
    }

    /// Rebuilds memoized library views ONLY when `library_version` or `library_filter` changes.
    /// Keeps 839+ library entries at O(1) with ZERO allocations on normal 120/185fps render frames!
    fn ensure_library_caches(&mut self) {
        if self.cached_library_version != self.library_version {
            self.cached_library_counts = self.library.counts();
            self.cached_watch_stats = compute_watch_stats(&self.library);
            self.cached_continue_watching = self.library.continue_watching(12);
            self.cached_stremio_shelf = self.library.stremio_library_items(18);
            self.cached_completed_ids = self.library.completed_id_set();
            self.cached_in_library_ids = Arc::new(
                self.library
                    .entries
                    .values()
                    .filter(|e| e.in_stremio_library || e.status.is_some())
                    .map(|e| e.id.clone())
                    .collect(),
            );
            self.cached_library_version = self.library_version;
        }

        let sig = (
            self.library_version,
            self.library_filter.tab,
            self.library_filter.collection_id.clone(),
            self.library_filter.media_type.clone(),
            self.library_filter.query.clone(),
            self.library_filter.sort,
        );

        if self.cached_filtered_library_sig.as_ref() != Some(&sig) {
            let filter_criteria_changed = self
                .cached_filtered_library_sig
                .as_ref()
                .map(|prev| {
                    prev.1 != sig.1
                        || prev.2 != sig.2
                        || prev.3 != sig.3
                        || prev.4 != sig.4
                        || prev.5 != sig.5
                })
                .unwrap_or(false);
            self.cached_filtered_library = self.library.list(&self.library_filter);
            self.cached_filtered_library_summaries = self
                .cached_filtered_library
                .iter()
                .map(library_entry_to_meta_summary)
                .collect();
            self.cached_filtered_library_sig = Some(sig);
            if filter_criteria_changed {
                self.library_visible_limit = 60;
                self.library_scroll.reset();
            }
        }
    }

    /// Ensures the memoized filtered Library summary cache is fresh and returns it
    /// without re-allocating/sorting 800+ `MetaSummary` items per frame.
    pub fn library_filtered_summaries(&mut self) -> &[MetaSummary] {
        self.ensure_library_caches();
        &self.cached_filtered_library_summaries
    }

    #[inline]
    pub fn filtered_library_summaries(&self) -> &[MetaSummary] {
        &self.cached_filtered_library_summaries
    }

    #[inline]
    pub fn library_counts(&self) -> LibraryCounts {
        self.cached_library_counts
    }

    #[inline]
    pub fn library_watch_stats(&self) -> &LibraryWatchStats {
        &self.cached_watch_stats
    }

    #[inline]
    pub fn home_continue_watching(&self) -> &[LibraryEntry] {
        &self.cached_continue_watching
    }

    #[inline]
    pub fn home_stremio_shelf(&self) -> &[LibraryEntry] {
        &self.cached_stremio_shelf
    }

    #[inline]
    pub fn library_completed_ids(&self) -> &HashSet<String> {
        &self.cached_completed_ids
    }

    #[inline]
    pub fn filtered_library_entries(&self) -> &[LibraryEntry] {
        &self.cached_filtered_library
    }

    #[inline]
    pub fn home_top_rated_mixed(&self) -> &[MetaSummary] {
        &self.cached_home_top_rated_mixed
    }

    #[inline]
    pub fn home_new_releases_mixed(&self) -> &[MetaSummary] {
        &self.cached_home_new_releases_mixed
    }

    #[inline]
    pub fn filtered_discover_items(&self) -> &[MetaSummary] {
        &self.cached_discover_filtered
    }

    #[inline]
    pub fn filtered_search_items(&self) -> &[MetaSummary] {
        &self.cached_search_filtered
    }

    #[inline]
    pub fn filtered_search_movies(&self) -> &[MetaSummary] {
        &self.cached_search_movies
    }

    #[inline]
    pub fn filtered_search_series(&self) -> &[MetaSummary] {
        &self.cached_search_series
    }

    #[inline]
    pub fn search_local_matches(&self) -> &[LibraryEntry] {
        &self.cached_search_local
    }

    #[inline]
    pub fn filtered_detail_streams(&self) -> &[RankedStream] {
        &self.cached_filtered_streams
    }

    fn rebuild_home_caches(&mut self) {
        self.cached_home_hero_slides = if !self.home_bundle.hero_slides.is_empty() {
            self.home_bundle
                .hero_slides
                .iter()
                .take(5)
                .map(|d| d.to_summary())
                .collect()
        } else {
            let mut out = Vec::new();
            let mut seen = HashSet::new();
            if let Some(ref h) = self.home_bundle.hero {
                seen.insert(h.id.clone());
                out.push(h.to_summary());
            }
            for item in self
                .home_bundle
                .trending_movies
                .iter()
                .chain(self.home_bundle.popular_series.iter())
            {
                if out.len() >= 5 {
                    break;
                }
                if seen.insert(item.id.clone()) {
                    out.push(item.clone());
                }
            }
            out
        };
        self.cached_home_top_rated_mixed = filter_out_dismissed(
            interleave_metas_dedup(
                &self.home_bundle.top_rated_movies,
                &self.home_bundle.top_rated_series,
                32,
            ),
            &self.config.dismissed_ids,
        )
        .into_iter()
        .take(24)
        .collect();
        self.cached_home_new_releases_mixed = filter_out_dismissed(
            interleave_metas_dedup(
                &self.home_bundle.new_releases_movies,
                &self.home_bundle.new_releases_series,
                32,
            ),
            &self.config.dismissed_ids,
        )
        .into_iter()
        .take(24)
        .collect();
        self.cached_home_version = self.home_data_version;
    }

    /// Rebuilds ALL O(1) memoized Home / Discover / Search / Detail / Library view caches ONLY
    /// when underlying data version or filter criteria change (0 per-frame allocations at 120fps!).
    fn ensure_view_caches(&mut self) {
        self.ensure_library_caches();

        // 1. Home hero slides & interleaved rails cache
        if self.cached_home_version != self.home_data_version {
            self.rebuild_home_caches();
        }

        // 2. Discover filtered & sorted cache
        let disc_sig = DiscoverCacheSig {
            discover_data_version: self.discover_data_version,
            home_data_version: self.home_data_version,
            library_version: self.library_version,
            discover_type: self.discover_type.clone(),
            discover_genre: self.discover_genre.clone(),
            discover_theme: self.discover_theme,
            discover_custom_topic: self.discover_custom_topic.clone(),
            year_range: self.discover_filter.year_range,
            min_imdb_bits: self.discover_filter.min_imdb.map(f32::to_bits),
            hide_completed: self.discover_filter.hide_completed,
            sort: self.discover_filter.sort,
            query: self.discover_filter.query.clone(),
            server_filtered: self.discover_server_filtered,
            discover_loading: self.discover_loading,
            items_empty: self.discover_items.is_empty(),
        };
        if self.cached_discover_sig.as_ref() != Some(&disc_sig) {
            let has_topic_or_smart = self.discover_theme.is_some()
                || !self.discover_custom_topic.trim().is_empty()
                || self.discover_filter.year_range != DiscoverYearRange::All
                || self.discover_filter.min_imdb.is_some();

            if !self.discover_items.is_empty() {
                if self.discover_server_filtered {
                    let hide_done = self.discover_filter.hide_completed;
                    let mt_req = if self.discover_type == "all" {
                        None
                    } else {
                        Some(self.discover_type.as_str())
                    };
                    self.cached_discover_filtered = self
                        .discover_items
                        .iter()
                        .filter(|item| {
                            if let Some(mt) = mt_req {
                                if !item.media_type.eq_ignore_ascii_case(mt) {
                                    return false;
                                }
                            }
                            if hide_done && self.cached_completed_ids.contains(&item.id) {
                                return false;
                            }
                            true
                        })
                        .cloned()
                        .collect();
                } else {
                    let mut effective_filter = self.discover_filter.clone();
                    effective_filter.media_type = if self.discover_type == "all" {
                        None
                    } else {
                        Some(self.discover_type.clone())
                    };
                    effective_filter.genre = None;
                    self.cached_discover_filtered = filter_and_sort_metas(
                        &self.discover_items,
                        &effective_filter,
                        Some(&self.cached_completed_ids),
                    );
                }
            } else if has_topic_or_smart || self.discover_loading {
                self.cached_discover_filtered.clear();
            } else {
                let fallback_all: Vec<MetaSummary>;
                let raw_slice: &[MetaSummary] = if self.discover_type == "all" {
                    fallback_all = interleave_metas_dedup(
                        &self.home_bundle.trending_movies,
                        &self.home_bundle.popular_series,
                        40,
                    );
                    &fallback_all
                } else if self.discover_type == "series" {
                    &self.home_bundle.popular_series
                } else {
                    &self.home_bundle.trending_movies
                };
                let mut effective_filter = self.discover_filter.clone();
                effective_filter.media_type = if self.discover_type == "all" {
                    None
                } else {
                    Some(self.discover_type.clone())
                };
                effective_filter.genre = if !self.discover_genre.is_empty() {
                    Some(self.discover_genre.clone())
                } else {
                    None
                };
                self.cached_discover_filtered = filter_and_sort_metas(
                    raw_slice,
                    &effective_filter,
                    Some(&self.cached_completed_ids),
                );
            }
            self.cached_discover_sig = Some(disc_sig);
        }

        // 3. Search filtered, movie/series split & local library matches cache
        let trimmed_q = self.search_query.trim().to_string();
        let search_sig = SearchCacheSig {
            search_data_version: self.search_data_version,
            library_version: self.library_version,
            query: trimmed_q.clone(),
            media_type: self.search_type_filter.clone(),
            min_imdb_bits: self.search_min_imdb.map(f32::to_bits),
            sort: self.search_sort,
        };
        if self.cached_search_sig.as_ref() != Some(&search_sig) {
            if trimmed_q.is_empty() {
                self.cached_search_filtered.clear();
                self.cached_search_movies.clear();
                self.cached_search_series.clear();
                self.cached_search_local.clear();
            } else {
                let filter = DiscoverFilter {
                    media_type: self.search_type_filter.clone(),
                    genre: None,
                    year_range: DiscoverYearRange::All,
                    min_imdb: self.search_min_imdb,
                    hide_completed: false,
                    sort: self.search_sort,
                    query: String::new(),
                };
                let filtered = filter_and_sort_metas(&self.search_results, &filter, None);
                let spotlight_id = filtered.first().map(|s| s.id.clone());
                let keep_spotlight_in_grid = filtered.len() <= 2;

                self.cached_search_movies = filtered
                    .iter()
                    .filter(|m| !m.media_type.eq_ignore_ascii_case("series"))
                    .filter(|m| {
                        keep_spotlight_in_grid
                            || spotlight_id.as_deref() != Some(m.id.as_str())
                    })
                    .cloned()
                    .collect();
                self.cached_search_series = filtered
                    .iter()
                    .filter(|m| m.media_type.eq_ignore_ascii_case("series"))
                    .filter(|m| {
                        keep_spotlight_in_grid
                            || spotlight_id.as_deref() != Some(m.id.as_str())
                    })
                    .cloned()
                    .collect();
                self.cached_search_filtered = filtered;
                self.cached_search_local = self.library.search_local(&trimmed_q, 10);
            }
            self.cached_search_sig = Some(search_sig);
        }

        // 4. Detail ranked stream filter cache
        let streams_sig = (
            self.stream_data_version,
            self.stream_filter.filter,
            self.stream_filter.clean_only,
            self.config.has_debrid,
        );
        if self.cached_streams_sig.as_ref() != Some(&streams_sig) {
            let mut effective = self.stream_filter.clone();
            if !self.config.has_debrid && effective.filter == StreamFilter::CachedInstant {
                effective.filter = StreamFilter::All;
            }
            self.cached_filtered_streams = filter_and_sort_streams(&self.stream_rank, &effective);
            self.cached_streams_sig = Some(streams_sig);
        }
    }

    pub fn load_more_library_items(&mut self, cx: &mut Context<Self>) {
        let total = self.cached_filtered_library.len();
        if self.library_visible_limit < total {
            self.library_visible_limit = (self.library_visible_limit + 60).min(total);
            cx.notify();
        }
    }

    pub fn maybe_expand_library_visible_limit(&mut self, cx: &mut Context<Self>) {
        let total = self.cached_filtered_library.len();
        if self.library_visible_limit < total && self.library_scroll.near_bottom(520.0) {
            self.library_visible_limit = (self.library_visible_limit + 60).min(total);
            cx.notify();
        }
    }

    /// Coalesced non-blocking atomic disk write for `library.json` (with `.bak` rotation,
    /// throttled 60s portable mirror to `Documents\AetherPlayer`, and O(1) cache invalidation).
    fn persist_library_async(&mut self) {
        self.mark_library_dirty();
        if self.demo_showcase {
            return;
        }
        let gen = self.library_save_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot = self.library.clone();
        let config_snapshot = self.config.clone();
        let gen_arc = self.library_save_gen.clone();
        let lock = self.library_save_lock.clone();
        let last_mirror = self.last_portable_mirror.clone();
        crate::tokio_handle().spawn_blocking(move || {
            let _guard = lock.lock();
            if gen_arc.load(Ordering::SeqCst) != gen {
                return;
            }
            let _ = snapshot.save();
            if !snapshot.entries.is_empty() {
                let should_mirror = {
                    let mut guard = last_mirror.lock().unwrap_or_else(|e| e.into_inner());
                    let due = guard
                        .map(|t| t.elapsed() >= Duration::from_secs(60))
                        .unwrap_or(true);
                    if due {
                        *guard = Some(Instant::now());
                        true
                    } else {
                        false
                    }
                };
                if should_mirror {
                    let _ = mirror_portable_backup(&config_snapshot, &snapshot);
                }
            }
        });
    }

    /// Synchronous zero-loss shutdown flush (called inside `Drop for AetherApp`):
    /// 1. Captures active non-trailer playback progress before exit.
    /// 2. Synchronously saves `library.json` (atomic + `.bak` rotation) and `config.json`.
    /// 3. Mirrors non-empty library & redacted config to `Documents\AetherPlayer` + daily snapshot.
    /// Strictly a no-op in `--demo-showcase` mode so demo sessions never write user files.
    pub fn flush_user_data_sync(&mut self) {
        if self.demo_showcase {
            return;
        }
        if !self.playing_trailer
            && self.mpv_state.first_frame_ready
            && self.pending_resume_pos.is_none()
            && self.mpv_state.duration > 30.0
            && self.mpv_state.time_pos > 2.0
        {
            if let Some(meta) = self.now_playing_meta.clone() {
                let (s, e) = self
                    .now_playing_episode
                    .as_ref()
                    .map(|ep| (Some(ep.season), Some(ep.episode)))
                    .unwrap_or((None, None));
                let _ = self.library.update_playback_progress(
                    &meta.id,
                    &meta.media_type,
                    &meta.name,
                    meta.poster.clone(),
                    meta.background.clone(),
                    s,
                    e,
                    self.mpv_state.time_pos,
                    self.mpv_state.duration,
                );
            }
        }
        self.library_save_gen.fetch_add(1, Ordering::SeqCst);
        self.config_save_gen.fetch_add(1, Ordering::SeqCst);
        self.session_save_gen.fetch_add(1, Ordering::SeqCst);
        self.sub_prefs_save_gen.fetch_add(1, Ordering::SeqCst);
        {
            let _lib_guard = self.library_save_lock.lock();
            let _ = self.library.save();
        }
        {
            let _cfg_guard = self.config_save_lock.lock();
            let _ = self.config.save();
        }
        {
            let _sess_guard = self.session_save_lock.lock();
            let _ = self.session.save();
        }
        {
            let _sub_guard = self.sub_prefs_save_lock.lock();
            let _ = self.sub_prefs.save();
        }
        if !self.library.entries.is_empty() {
            let _ = mirror_portable_backup(&self.config, &self.library);
        }
    }

    /// Coalesced non-blocking atomic disk write for `sub_prefs.json`.
    fn persist_sub_prefs_async(&self) {
        if self.demo_showcase {
            return;
        }
        let gen = self.sub_prefs_save_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot = self.sub_prefs.clone();
        let gen_arc = self.sub_prefs_save_gen.clone();
        let lock = self.sub_prefs_save_lock.clone();
        crate::tokio_handle().spawn_blocking(move || {
            let _guard = lock.lock();
            if gen_arc.load(Ordering::SeqCst) != gen {
                return;
            }
            let _ = snapshot.save();
        });
    }

    /// Coalesced non-blocking atomic disk write for `config.json`.
    fn persist_config_async(&self) {
        if self.demo_showcase {
            return;
        }
        let gen = self.config_save_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot = self.config.clone();
        let gen_arc = self.config_save_gen.clone();
        let lock = self.config_save_lock.clone();
        crate::tokio_handle().spawn_blocking(move || {
            let _guard = lock.lock();
            if gen_arc.load(Ordering::SeqCst) != gen {
                return;
            }
            let path = config_file_path();
            write_atomic_json(&path, |tmp| snapshot.save_to(tmp));
        });
    }

    /// Coalesced non-blocking atomic disk write for `session.json`.
    fn persist_session_async(&self) {
        if self.demo_showcase {
            return;
        }
        let gen = self.session_save_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let snapshot = self.session.clone();
        let gen_arc = self.session_save_gen.clone();
        let lock = self.session_save_lock.clone();
        crate::tokio_handle().spawn_blocking(move || {
            let _guard = lock.lock();
            if gen_arc.load(Ordering::SeqCst) != gen {
                return;
            }
            let path = session_file_path();
            write_atomic_json(&path, |tmp| snapshot.save_to(tmp));
        });
    }

    // ========================================================================
    // 120FPS / 185HZ SMOOTH SCROLL & MOUSE-DRAGGABLE HORIZONTAL RAIL ENGINE
    // ========================================================================

    pub fn rail_scroll(&self, rail_id: &str) -> Option<&SmoothScrollState> {
        if rail_id == TASTE_RAIL_ID {
            return Some(&self.taste_rail_scroll);
        }
        self.rail_scrolls.get(rail_id)
    }

    fn rail_scroll_mut(&mut self, rail_id: &str) -> &mut SmoothScrollState {
        if rail_id == TASTE_RAIL_ID {
            return &mut self.taste_rail_scroll;
        }
        self.rail_scrolls
            .entry(rail_id.to_string())
            .or_insert_with(SmoothScrollState::new)
    }

    pub fn scroll_rail_by(&mut self, rail_id: &str, delta_x: f32, cx: &mut Context<Self>) {
        self.dismiss_hover_stage_if_unpinned(cx);
        self.rail_scroll_mut(rail_id).scroll_x_by(delta_x);
        cx.notify();
    }

    pub fn on_rail_wheel(
        &mut self,
        rail_id: &str,
        ev: &ScrollEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.rail_scroll_mut(rail_id).on_horizontal_wheel(ev) {
            self.dismiss_hover_stage_if_unpinned(cx);
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn note_scroll_activity(&mut self) {
        self.last_scroll_activity = Instant::now();
        self.cancel_pending_hover_dwell();
    }

    fn cancel_pending_hover_dwell(&mut self) {
        self.hover_open_gen = self.hover_open_gen.wrapping_add(1);
        self.hero_hover_gen = self.hero_hover_gen.wrapping_add(1);
        self.hover_prewarm_gen = self.hover_prewarm_gen.wrapping_add(1);
        self.hover_candidate_summary = None;
        self.hover_candidate_anchor = None;
    }

    pub fn any_scroll_animating(&self) -> bool {
        self.is_rail_dragging()
            || self.home_scroll.is_animating()
            || self.discover_scroll.is_animating()
            || self.calendar_scroll.is_animating()
            || self.search_scroll.is_animating()
            || self.library_scroll.is_animating()
            || self.detail_scroll.is_animating()
            || self.detail_sources_scroll.is_animating()
            || self.detail_similar_scroll.is_animating()
            || self.addons_scroll.is_animating()
            || self.settings_scroll.is_animating()
            || self.hover_reviews_scroll.is_animating()
            || self.preview_drawer_scroll.is_animating()
            || self.person_drawer_scroll.is_animating()
            || self.taste_rail_scroll.is_animating()
            || self.rail_scrolls.values().any(|s| s.is_animating())
    }

    pub fn begin_rail_drag(&mut self, rail_id: &str, x: Pixels) {
        if rail_id != TASTE_RAIL_ID {
            self.rail_scrolls
                .entry(rail_id.to_string())
                .or_insert_with(SmoothScrollState::new);
        }
        self.active_rail_drag = Some(RailDragState::begin(rail_id, x));
    }

    pub fn is_rail_dragging(&self) -> bool {
        self.active_rail_drag
            .as_ref()
            .map(|d| d.dragged)
            .unwrap_or(false)
    }

    pub fn should_suppress_rail_click(&self) -> bool {
        self.is_rail_dragging()
            || self
                .last_rail_drag_ended
                .map(|t| t.elapsed() < Duration::from_millis(140))
                .unwrap_or(false)
    }

    fn disarm_hover_for_route(&mut self) {
        self.hover_armed_on_route = false;
        self.route_mouse_anchor = None;
        self.cancel_pending_hover_dwell();
    }

    fn on_root_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.last_mouse_pos = Some(ev.position);
        let active = window.is_window_active();
        self.window_active = active;

        if !active {
            self.hover_armed_on_route = false;
            self.route_mouse_anchor = None;
            self.cancel_pending_hover_dwell();
            if self.active_rail_drag.is_some() && !ev.dragging() {
                self.on_root_mouse_up(cx);
            }
            return;
        }

        if !self.hover_armed_on_route {
            match self.route_mouse_anchor {
                None => {
                    self.route_mouse_anchor = Some(ev.position);
                }
                Some(anchor) => {
                    let dist = (ev.position.x - anchor.x).as_f32().abs()
                        + (ev.position.y - anchor.y).as_f32().abs();
                    if dist >= 8.0 {
                        self.hover_armed_on_route = true;
                    }
                }
            }
        }

        // True Stillness-Dwell: if mouse moves > 10px while waiting on a poster candidate,
        // reset the anchor & restart the full dwell timer so sweeping across posters NEVER pops!
        if self.hover_stage_summary.is_none()
            && self.hover_candidate_summary.is_some()
            && self.hover_poster_id.is_some()
        {
            match self.hover_candidate_anchor {
                None => {
                    self.hover_candidate_anchor = Some(ev.position);
                }
                Some(anchor) => {
                    if exceeds_hover_stillness_threshold(
                        (anchor.x.as_f32(), anchor.y.as_f32()),
                        (ev.position.x.as_f32(), ev.position.y.as_f32()),
                    ) {
                        self.hover_candidate_anchor = Some(ev.position);
                        self.hover_candidate_moved_at = Instant::now();
                        if let Some(delay_ms) = self.config.hover_delay_mode.delay_ms() {
                            if !should_suppress_auto_hover(
                                self.config.hover_delay_mode,
                                self.last_scroll_activity.elapsed(),
                                self.any_scroll_animating(),
                            ) {
                                self.schedule_hover_stillness_dwell(delay_ms, cx);
                            } else {
                                self.hover_open_gen = self.hover_open_gen.wrapping_add(1);
                            }
                        } else {
                            self.hover_open_gen = self.hover_open_gen.wrapping_add(1);
                        }
                    }
                }
            }
        }

        if self.active_rail_drag.is_none() {
            return;
        }
        if !ev.dragging() {
            self.on_root_mouse_up(cx);
            return;
        }
        let Some(drag) = self.active_rail_drag.as_mut() else {
            return;
        };
        let was_dragging = drag.dragged;
        let Some(dx) = drag.update(ev.position.x) else {
            return;
        };
        let rail_id = drag.rail_id.clone();
        if !was_dragging {
            self.dismiss_hover_stage_if_unpinned(cx);
        } else {
            self.last_scroll_activity = Instant::now();
        }
        if rail_id == TASTE_RAIL_ID {
            self.taste_rail_scroll.drag_x_by(dx);
        } else if let Some(state) = self.rail_scrolls.get_mut(&rail_id) {
            state.drag_x_by(dx);
        }
        cx.notify();
    }

    fn on_root_mouse_up(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.active_rail_drag.take() else {
            return;
        };
        let was_dragged = drag.dragged;
        let rail_id = drag.rail_id.clone();
        let release_vel = drag.finish();
        if was_dragged {
            self.last_rail_drag_ended = Some(Instant::now());
            if let Some(vel) = release_vel {
                if rail_id == TASTE_RAIL_ID {
                    self.taste_rail_scroll.release_drag_inertia_x(vel);
                } else if let Some(state) = self.rail_scrolls.get_mut(&rail_id) {
                    state.release_drag_inertia_x(vel);
                }
            }
            cx.notify();
        }
    }

    fn step_smooth_scrolls(&mut self, window: &Window) -> bool {
        let mut any = false;
        any |= self.home_scroll.step(window);
        any |= self.discover_scroll.step(window);
        any |= self.calendar_scroll.step(window);
        any |= self.search_scroll.step(window);
        any |= self.library_scroll.step(window);
        any |= self.detail_scroll.step(window);
        any |= self.detail_sources_scroll.step(window);
        any |= self.detail_similar_scroll.step(window);
        any |= self.addons_scroll.step(window);
        any |= self.settings_scroll.step(window);
        any |= self.hover_reviews_scroll.step(window);
        any |= self.preview_drawer_scroll.step(window);
        any |= self.person_drawer_scroll.step(window);
        any |= self.taste_rail_scroll.step(window);
        for rail in self.rail_scrolls.values_mut() {
            any |= rail.step(window);
        }
        if matches!(self.route, Route::Library)
            && self.library_visible_limit < self.cached_filtered_library.len()
            && self.library_scroll.near_bottom(520.0)
        {
            self.library_visible_limit =
                (self.library_visible_limit + 60).min(self.cached_filtered_library.len());
            any = true;
        }
        any
    }

    fn step_hover_stage_fade(&mut self) -> bool {
        if self.hover_stage_summary.is_none() {
            self.hover_stage_opacity = 1.0;
            self.hover_stage_opened_at = None;
            return false;
        }
        if self.hover_stage_pinned {
            self.hover_stage_opacity = 1.0;
            self.hover_stage_opened_at = None;
            return false;
        }
        let Some(opened_at) = self.hover_stage_opened_at else {
            self.hover_stage_opacity = 1.0;
            return false;
        };
        let next = hover_fade_opacity_for_elapsed(opened_at.elapsed(), false);
        self.hover_stage_opacity = next;
        if next >= 0.999 {
            self.hover_stage_opacity = 1.0;
            self.hover_stage_opened_at = None;
            false
        } else {
            true
        }
    }

    // ========================================================================
    // BACKGROUND OBSERVERS & BOOTSTRAP LOADS
    // ========================================================================

    fn start_mpv_state_observer(&self, cx: &mut Context<Self>) {
        let mut watch_rx = self.mpv.subscribe();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<MpvState>();

        crate::tokio_handle().spawn(async move {
            while watch_rx.changed().await.is_ok() {
                let snapshot = watch_rx.borrow().clone();
                if tx.unbounded_send(snapshot).is_err() {
                    break;
                }
            }
        });

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            while let Some(snapshot) = rx.next().await {
                let updated = this.update(cx, |app, cx| {
                    app.on_mpv_state_update(snapshot, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_mpv_event_observer(&self, cx: &mut Context<Self>) {
        let mut events_rx = self.mpv.subscribe_events();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<MpvPlaybackEvent>();

        crate::tokio_handle().spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(ev) => {
                        if tx.unbounded_send(ev).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            while let Some(ev) = rx.next().await {
                let updated = this.update(cx, |app, cx| {
                    app.on_mpv_playback_event(ev, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn record_failed_stream(&mut self, ranked: &RankedStream) {
        let key = stream_blacklist_key(&ranked.stream);
        self.session_failed_streams.insert(key, Instant::now());
    }

    /// Prunes expired (> 30 min) failed stream entries and returns active blacklisted keys.
    pub fn active_blacklisted_stream_keys(&mut self) -> HashSet<String> {
        let now = Instant::now();
        self.session_failed_streams
            .retain(|_, failed_at| now.saturating_duration_since(*failed_at) < SESSION_STREAM_BLACKLIST_TTL);
        self.session_failed_streams.keys().cloned().collect()
    }

    /// Read-only check indicating whether `stream` is currently blacklisted in this session.
    pub fn is_stream_blacklisted(&self, stream: &RawAddonStream) -> bool {
        let key = stream_blacklist_key(stream);
        self.session_failed_streams
            .get(&key)
            .map(|failed_at| failed_at.elapsed() < SESSION_STREAM_BLACKLIST_TTL)
            .unwrap_or(false)
    }

    fn sync_video_host_visible(&mut self, desired: bool) {
        if self.video_host_visible != desired {
            self.video_host_visible = desired;
            self.mpv.set_video_host_visible(desired);
        }
    }

    fn bump_trailer_gen(&mut self) -> u64 {
        self.trailer_gen = self.trailer_gen.wrapping_add(1);
        self.trailer_gen_atomic
            .store(self.trailer_gen, Ordering::SeqCst);
        self.trailer_gen
    }

    fn on_mpv_playback_event(&mut self, ev: MpvPlaybackEvent, cx: &mut Context<Self>) {
        match ev {
            MpvPlaybackEvent::FailoverSwitching {
                from_index,
                to_index,
                ..
            } => {
                if let Some(failed) = self.active_failover_streams.get(from_index).cloned() {
                    self.record_failed_stream(&failed);
                }
                if let Some(next_cand) = self.active_failover_streams.get(to_index).cloned() {
                    self.now_playing_stream = Some(next_cand);
                }
                self.last_failover_osd_idx = Some(to_index);
                self.reset_subtitle_state_for_stream_switch(cx);
                cx.notify();
            }
            MpvPlaybackEvent::FailoverExhausted { .. } => {
                let idx = self.mpv_state.failover.current_index;
                if let Some(failed) = self
                    .active_failover_streams
                    .get(idx)
                    .cloned()
                    .or_else(|| self.now_playing_stream.clone())
                {
                    self.record_failed_stream(&failed);
                }
                if matches!(self.route, Route::Player) && !self.playing_trailer {
                    self.player_recovery_open = true;
                    self.detail_play_preparing = false;
                    self.hud_visible = true;
                }
                cx.notify();
            }
            MpvPlaybackEvent::PlaybackError { .. } => {
                if !self.mpv_state.first_frame_ready {
                    let idx = self.mpv_state.failover.current_index;
                    if let Some(failed) = self
                        .active_failover_streams
                        .get(idx)
                        .cloned()
                        .or_else(|| self.now_playing_stream.clone())
                    {
                        self.record_failed_stream(&failed);
                    }
                    if matches!(self.route, Route::Player)
                        && !self.playing_trailer
                        && !self.mpv_state.failover.active
                    {
                        self.player_recovery_open = true;
                        self.detail_play_preparing = false;
                        self.hud_visible = true;
                        cx.notify();
                    }
                }
            }
            MpvPlaybackEvent::FileLoaded { .. } => {
                // P0 #4: Immediately pull live tracks/fps/duration from libmpv BEFORE auto-subtitle selection!
                self.mpv_state = self.mpv.state();
                if self.mpv_state.duration > 30.0 && !self.skip_segments.is_empty() {
                    clamp_open_ended_credits_segments(
                        &mut self.skip_segments,
                        self.mpv_state.duration,
                    );
                }
                if !self.playing_trailer && self.sub_pending_auto_apply && !self.sub_loading {
                    self.sub_pending_auto_apply = false;
                    self.run_auto_subtitle_selection(cx);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn start_mpv_frame_observer(&self, cx: &mut Context<Self>) {
        let mut frame_rx = self.mpv.subscribe_frames();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<u64>();

        crate::tokio_handle().spawn(async move {
            while frame_rx.changed().await.is_ok() {
                let seq = *frame_rx.borrow();
                if tx.unbounded_send(seq).is_err() {
                    break;
                }
            }
        });

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            while rx.next().await.is_some() {
                let updated = this.update(cx, |app, cx| {
                    app.sync_latest_video_frame(None, true, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Swaps in the latest `vo=libmpv` BGRA `VideoFrame` and deterministically evicts the
    /// replaced `Arc<RenderImage>` from GPUI's `DirectXAtlas` via `drop_image` (ZERO VRAM leaks!).
    fn sync_latest_video_frame(
        &mut self,
        window: Option<&mut Window>,
        notify: bool,
        cx: &mut Context<Self>,
    ) {
        let latest = self.mpv.latest_frame();
        let next_seq = latest.as_ref().map(|f| f.seq);
        let curr_seq = self.active_video_frame.as_ref().map(|f| f.seq);
        if next_seq == curr_seq {
            return;
        }
        let prev = std::mem::replace(&mut self.active_video_frame, latest);
        if let Some(old_frame) = prev {
            if let Some(w) = window {
                let _ = w.drop_image(old_frame.image);
            } else {
                cx.drop_image(old_frame.image, None);
            }
        }
        if notify {
            cx.notify();
        }
    }

    /// Drops the currently held `VideoFrame` immediately and evicts its D3D11 atlas texture.
    fn evict_active_video_frame(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(old_frame) = self.active_video_frame.take() {
            if let Some(w) = window {
                let _ = w.drop_image(old_frame.image);
            } else {
                cx.drop_image(old_frame.image, None);
            }
        }
    }

    // ========================================================================
    // INLINE HOVER TRAILER ENGINE OBSERVER & ZERO-LEAK VRAM EVICTION
    // ========================================================================

    fn start_preview_trailer_observer(&self, cx: &mut Context<Self>) {
        // 1. State watch observer
        let mut state_rx = self.preview_trailer.subscribe_state();
        let (st_tx, mut st_rx) = futures::channel::mpsc::unbounded::<PreviewTrailerState>();
        crate::tokio_handle().spawn(async move {
            while state_rx.changed().await.is_ok() {
                let snapshot = state_rx.borrow().clone();
                if st_tx.unbounded_send(snapshot).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            while let Some(snapshot) = st_rx.next().await {
                let updated = this.update(cx, |app, cx| {
                    let cleared = snapshot.active_key.is_none();
                    app.preview_trailer_state = snapshot;
                    if cleared {
                        app.evict_active_preview_frame(None, cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        // 2. Frame watch observer
        let mut frame_rx = self.preview_trailer.subscribe_frames();
        let (fr_tx, mut fr_rx) = futures::channel::mpsc::unbounded::<u64>();
        crate::tokio_handle().spawn(async move {
            while frame_rx.changed().await.is_ok() {
                let seq = *frame_rx.borrow();
                if fr_tx.unbounded_send(seq).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            while fr_rx.next().await.is_some() {
                let updated = this.update(cx, |app, cx| {
                    app.sync_latest_preview_frame(None, true, cx);
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// Swaps in the latest `PreviewTrailerPlayer` BGRA `VideoFrame` and deterministically
    /// evicts the replaced `Arc<RenderImage>` from GPUI's `DirectXAtlas` via `drop_image` (ZERO VRAM leak!).
    fn sync_latest_preview_frame(
        &mut self,
        window: Option<&mut Window>,
        notify: bool,
        cx: &mut Context<Self>,
    ) {
        let latest = self.preview_trailer.latest_frame();
        let next_seq = latest.as_ref().map(|f| f.seq);
        let curr_seq = self.active_preview_frame.as_ref().map(|f| f.seq);
        if next_seq == curr_seq {
            return;
        }
        let prev = std::mem::replace(&mut self.active_preview_frame, latest);
        if let Some(old_frame) = prev {
            if let Some(w) = window {
                let _ = w.drop_image(old_frame.image);
            } else {
                cx.drop_image(old_frame.image, None);
            }
        }
        if notify {
            cx.notify();
        }
    }

    /// Drops the currently held hover-preview `VideoFrame` immediately and evicts its D3D11 texture.
    fn evict_active_preview_frame(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(old_frame) = self.active_preview_frame.take() {
            if let Some(w) = window {
                let _ = w.drop_image(old_frame.image);
            } else {
                cx.drop_image(old_frame.image, None);
            }
        }
    }

    /// Immediately halts inline hover trailer decoding and deterministically evicts its GPU frame.
    pub fn stop_preview_trailer(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.preview_trailer_gen = self.preview_trailer_gen.wrapping_add(1);
        self.hero_hover_gen = self.hero_hover_gen.wrapping_add(1);
        self.banner_hover_gen = self.banner_hover_gen.wrapping_add(1);
        let had_active = self.active_preview_key.is_some()
            || self.active_preview_frame.is_some()
            || self.preview_trailer_state.playing
            || self.preview_trailer_state.loading;
        self.preview_trailer.stop();
        self.evict_active_preview_frame(window, cx);
        self.active_preview_key = None;
        self.active_preview_source_label = None;
        self.active_preview_resolved = None;
        self.preview_trailer_state = self.preview_trailer.state();
        if had_active {
            cx.notify();
        }
    }

    pub fn active_preview_frame_for(&self, key: &str) -> Option<&VideoFrame> {
        if self.active_preview_key.as_deref() == Some(key) {
            self.active_preview_frame.as_ref()
        } else {
            None
        }
    }

    pub fn is_preview_loading_for(&self, key: &str) -> bool {
        self.active_preview_key.as_deref() == Some(key)
            && self.active_preview_frame.is_none()
            && self.preview_trailer_state.error.is_none()
    }

    pub fn is_preview_active_for(&self, key: &str) -> bool {
        self.active_preview_key.as_deref() == Some(key)
            && (self.active_preview_frame.is_some()
                || self.preview_trailer_state.loading
                || self.preview_trailer_state.playing)
    }

    pub fn is_preview_muted(&self) -> bool {
        self.preview_trailer.is_muted()
    }

    /// Returns normalized playback progress `0.0..=1.0` for an active inline hover trailer
    /// once video frames are decoding and duration is known.
    pub fn preview_progress_ratio_for(&self, key: &str) -> Option<f32> {
        if self.active_preview_key.as_deref() != Some(key) || self.active_preview_frame.is_none() {
            return None;
        }
        let dur = self.preview_trailer_state.duration;
        if !dur.is_finite() || dur <= 0.5 {
            return None;
        }
        let pos = self
            .preview_trailer
            .current_time_pos()
            .max(self.preview_trailer_state.time_pos);
        Some((pos / dur).clamp(0.0, 1.0) as f32)
    }

    pub fn toggle_preview_trailer_mute(&mut self, cx: &mut Context<Self>) {
        let muted = self.preview_trailer.toggle_mute();
        self.preview_trailer_state.muted = muted;
        cx.notify();
    }

    fn start_inline_preview_trailer(
        &mut self,
        key: String,
        imdb_id: String,
        yt_ids: Vec<String>,
        title: String,
        is_demo: bool,
        cx: &mut Context<Self>,
    ) {
        if !is_demo && !self.libmpv_available {
            return;
        }
        if self.active_preview_key.as_deref() == Some(key.as_str())
            && (self.active_preview_frame.is_some()
                || self.preview_trailer_state.loading
                || self.preview_trailer_state.playing)
        {
            return;
        }

        self.preview_trailer_gen = self.preview_trailer_gen.wrapping_add(1);
        let gen = self.preview_trailer_gen;
        self.preview_trailer.stop();
        self.evict_active_preview_frame(None, cx);

        self.active_preview_key = Some(key.clone());
        self.active_preview_source_label = None;
        self.active_preview_resolved = None;
        self.preview_trailer_state.active_key = Some(key.clone());
        self.preview_trailer_state.loading = true;
        self.preview_trailer_state.playing = false;
        self.preview_trailer_state.error = None;
        cx.notify();

        let player = self.preview_trailer.clone();
        if is_demo {
            let key_play = key.clone();
            self.active_preview_source_label = Some("Demo · 848x480".to_string());
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let res = crate::tokio_handle()
                    .spawn_blocking(move || player.play_test_pattern(key_play))
                    .await;
                if let Ok(Err(err)) = res {
                    let _ = this.update(cx, |app, cx| {
                        if app.preview_trailer_gen == gen {
                            app.preview_trailer_state.loading = false;
                            app.preview_trailer_state.error = Some(err.to_string());
                            cx.notify();
                        }
                    });
                }
            })
            .detach();
            return;
        }

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let resolve_res = crate::tokio_handle()
                .spawn(async move { resolve_trailer_stream(&imdb_id, &yt_ids, &title).await })
                .await;

            match resolve_res {
                Ok(Ok(resolved)) => {
                    let still_current = this
                        .update(cx, |app, cx| {
                            if app.preview_trailer_gen != gen {
                                return false;
                            }
                            app.active_preview_source_label = Some(resolved.source_label.clone());
                            app.active_preview_resolved = Some(resolved.clone());
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !still_current {
                        return;
                    }

                    let stream_url = resolved.stream_url.clone();
                    let headers = resolved.http_headers.clone();
                    let key_play = key.clone();
                    let play_res = crate::tokio_handle()
                        .spawn_blocking(move || {
                            player.play_url_with_headers(key_play, stream_url, &headers)
                        })
                        .await;
                    if let Ok(Err(err)) = play_res {
                        let _ = this.update(cx, |app, cx| {
                            if app.preview_trailer_gen == gen {
                                app.preview_trailer_state.loading = false;
                                app.preview_trailer_state.error = Some(err.to_string());
                                cx.notify();
                            }
                        });
                    }
                }
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.preview_trailer_gen == gen {
                            app.preview_trailer_state.loading = false;
                            app.preview_trailer_state.playing = false;
                            app.preview_trailer_state.error = Some(err.to_string());
                            cx.notify();
                        }
                    });
                }
                Err(err) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.preview_trailer_gen == gen {
                            app.preview_trailer_state.loading = false;
                            app.preview_trailer_state.playing = false;
                            app.preview_trailer_state.error = Some(err.to_string());
                            cx.notify();
                        }
                    });
                }
            }
        })
        .detach();
    }

    // ========================================================================
    // AUTOMATIC TURKISH TRANSLATION & PROACTIVE PAGE-WIDE PRE-WARM ENGINE
    // ========================================================================

    /// Returns cached Turkish translation when `config.auto_translate_tr && !show_original_text`.
    /// O(1) zero-allocation fast-path on `tr_cache` hits before normalizing or touching disk cache!
    pub fn display_text_tr(&self, original: &str) -> String {
        if !self.config.auto_translate_tr || self.show_original_text {
            return original.to_string();
        }
        if let Some(hit) = self.tr_cache.get(original) {
            return hit.clone();
        }
        let norm = normalize_text_preserving_paragraphs(original);
        if norm.is_empty() || is_likely_turkish(&norm) {
            return original.to_string();
        }
        if let Some(hit) = self.tr_cache.get(&norm) {
            return hit.clone();
        }
        if let Some(hit) = get_cached_turkish(&norm) {
            return hit;
        }
        original.to_string()
    }

    pub fn has_turkish_translation(&self, original: &str) -> bool {
        if !self.config.auto_translate_tr {
            return false;
        }
        if self.tr_cache.contains_key(original) {
            return true;
        }
        let norm = normalize_text_preserving_paragraphs(original);
        if norm.is_empty() || is_likely_turkish(&norm) {
            return false;
        }
        self.tr_cache.contains_key(&norm) || get_cached_turkish(&norm).is_some()
    }

    pub fn toggle_show_original_text(&mut self, cx: &mut Context<Self>) {
        self.show_original_text = !self.show_original_text;
        cx.notify();
    }

    fn insert_tr_cache(&mut self, key: String, val: String) {
        bounded_cache_insert(
            &mut self.tr_cache,
            &mut self.tr_cache_order,
            key,
            val,
            TR_CACHE_MAX_ENTRIES,
        );
    }

    fn insert_reviews_cache(&mut self, key: String, val: TitleReviewsBundle) {
        bounded_cache_insert(
            &mut self.reviews_cache,
            &mut self.reviews_cache_order,
            key,
            val,
            REVIEWS_CACHE_MAX_ENTRIES,
        );
    }

    /// Proactive background page-wide Turkish pre-translation for visible `MetaSummary` batches:
    /// 1. Synchronously hydrates `self.tr_cache` via a single-lock `get_cached_turkish_map` (`0ms` disk hits!)
    /// 2. Spawns ONE polite background `prewarm_turkish_batch` task for up to `max_items` missing items
    ///    so hovering any poster on Home, Discover, Search, or Library has instant `0ms` Turkish text!
    pub fn prewarm_turkish_for_summaries(
        &mut self,
        items: &[MetaSummary],
        max_items: usize,
        cx: &mut Context<Self>,
    ) {
        if !self.config.auto_translate_tr || items.is_empty() || max_items == 0 {
            return;
        }

        let mut candidates: Vec<(String, String)> = Vec::new();
        let mut seen_norms: HashSet<String> = HashSet::new();
        for item in items {
            if candidates.len() >= max_items {
                break;
            }
            let Some(raw_desc) = item.description.as_deref() else {
                continue;
            };
            let sanitized = sanitize_synopsis_source(raw_desc);
            if sanitized.is_empty() {
                continue;
            }
            let norm = normalize_text_preserving_paragraphs(&sanitized);
            if norm.is_empty() || is_likely_turkish(&norm) {
                continue;
            }
            if self.tr_cache.contains_key(&norm) {
                if sanitized != norm && !self.tr_cache.contains_key(&sanitized) {
                    if let Some(existing) = self.tr_cache.get(&norm).cloned() {
                        self.insert_tr_cache(sanitized, existing);
                    }
                }
                continue;
            }
            if seen_norms.insert(norm.clone()) {
                candidates.push((sanitized, norm));
            }
        }

        if candidates.is_empty() {
            return;
        }

        // Step 1: 0ms synchronous bulk lookup from RAM/disk `tr_cache.json` (single read lock!)
        let lookup_keys: Vec<String> = candidates.iter().map(|(_, n)| n.clone()).collect();
        let cached_map = get_cached_turkish_map(&lookup_keys);
        let mut hydrated = false;
        let mut missing_pairs: Vec<(String, String)> = Vec::new();
        for (sanitized, norm) in candidates {
            if let Some(tr) = cached_map.get(&norm) {
                self.insert_tr_cache(norm.clone(), tr.clone());
                if sanitized != norm {
                    self.insert_tr_cache(sanitized, tr.clone());
                }
                hydrated = true;
            } else if !self.tr_in_flight.contains(&norm) {
                self.tr_in_flight.insert(norm.clone());
                missing_pairs.push((sanitized, norm));
            }
        }

        if hydrated {
            cx.notify();
        }
        if missing_pairs.is_empty() {
            return;
        }

        // Step 2: ONE polite background pre-warm task (Semaphore(1) rate-limited in core::translate)
        let missing_norms: Vec<String> = missing_pairs.iter().map(|(_, n)| n.clone()).collect();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { prewarm_turkish_batch(missing_norms).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                let mut changed = false;
                if let Ok(translated_map) = res {
                    for (sanitized, norm) in missing_pairs {
                        app.tr_in_flight.remove(&norm);
                        if let Some(tr) = translated_map.get(&norm) {
                            if !tr.trim().is_empty() {
                                app.insert_tr_cache(norm.clone(), tr.clone());
                                if sanitized != norm {
                                    app.insert_tr_cache(sanitized, tr.clone());
                                }
                                changed = true;
                            }
                        }
                    }
                } else {
                    for (_, norm) in missing_pairs {
                        app.tr_in_flight.remove(&norm);
                    }
                }
                if changed {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn prewarm_home_turkish(&mut self, cx: &mut Context<Self>) {
        let mut batch = self.hero_slides().to_vec();
        batch.extend(self.home_bundle.trending_movies.iter().take(12).cloned());
        batch.extend(self.home_bundle.popular_series.iter().take(12).cloned());
        batch.extend(self.home_bundle.top_rated_movies.iter().take(6).cloned());
        batch.extend(self.home_bundle.top_rated_series.iter().take(6).cloned());
        self.prewarm_turkish_for_summaries(&batch, 30, cx);
    }

    fn prewarm_library_turkish(&mut self, cx: &mut Context<Self>) {
        self.ensure_library_caches();
        let mut batch: Vec<MetaSummary> = Vec::new();
        for entry in self.cached_filtered_library.iter().take(24) {
            if let Some(detail) = StremioClient::cached_meta_detail(&entry.media_type, &entry.id) {
                if detail
                    .description
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                {
                    batch.push(detail.to_summary());
                }
            } else if let Some(found) = self.find_summary_by_id(&entry.id) {
                if found
                    .description
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                {
                    batch.push(found);
                }
            }
        }
        if !batch.is_empty() {
            self.prewarm_turkish_for_summaries(&batch, 16, cx);
        }
    }

    /// Deduplicated async batch translation of English/foreign synopses & episode overviews
    /// via `core::translate::translate_batch_to_turkish` -> inserts into `tr_cache` -> `cx.notify()`.
    pub fn ensure_turkish_translations(&mut self, texts: Vec<String>, cx: &mut Context<Self>) {
        if !self.config.auto_translate_tr || texts.is_empty() {
            return;
        }
        let mut hydrated = false;
        let mut pending = Vec::new();
        for raw in texts {
            let norm = normalize_text_preserving_paragraphs(&sanitize_synopsis_source(&raw));
            if norm.is_empty() || is_likely_turkish(&norm) {
                continue;
            }
            if self.tr_cache.contains_key(&norm) || self.tr_in_flight.contains(&norm) {
                continue;
            }
            if let Some(cached) = get_cached_turkish(&norm) {
                self.insert_tr_cache(norm, cached);
                hydrated = true;
                continue;
            }
            self.tr_in_flight.insert(norm.clone());
            pending.push(norm);
        }

        if pending.is_empty() {
            if hydrated {
                cx.notify();
            }
            return;
        }
        if hydrated {
            cx.notify();
        }

        let batch = pending.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { translate_batch_to_turkish(&batch).await })
                .await;

            if let Ok(translated) = res {
                let _ = this.update(cx, |app, cx| {
                    let mut changed = false;
                    for (orig, tr_opt) in pending.into_iter().zip(translated.into_iter()) {
                        app.tr_in_flight.remove(&orig);
                        if let Some(tr) = tr_opt {
                            if !tr.trim().is_empty() {
                                app.insert_tr_cache(orig, tr);
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        cx.notify();
                    }
                });
            } else {
                let _ = this.update(cx, |app, _| {
                    for orig in pending {
                        app.tr_in_flight.remove(&orig);
                    }
                });
            }
        })
        .detach();
    }

    fn queue_home_hero_translations(&mut self, cx: &mut Context<Self>) {
        let mut texts = Vec::new();
        for slide in self.hero_slides() {
            if let Some(ref desc) = slide.description {
                if !desc.trim().is_empty() {
                    texts.push(desc.clone());
                }
            }
        }
        self.ensure_turkish_translations(texts, cx);
    }

    fn queue_detail_translations(&mut self, detail: &MetaDetail, season: u32, cx: &mut Context<Self>) {
        let mut texts = Vec::new();
        if let Some(ref desc) = detail.description {
            if !desc.trim().is_empty() {
                texts.push(desc.clone());
            }
        }
        for ep in detail.episodes_for_season(season).into_iter().take(24) {
            if let Some(ref ov) = ep.overview {
                if !ov.trim().is_empty() {
                    texts.push(ov.clone());
                }
            }
        }
        self.ensure_turkish_translations(texts, cx);
    }

    fn queue_search_spotlight_translation(&mut self, cx: &mut Context<Self>) {
        let Some(first) = self.search_results.first() else {
            return;
        };
        let desc = first
            .description
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                self.home_bundle
                    .hero_slides
                    .iter()
                    .find(|h| h.id == first.id)
                    .and_then(|h| h.description.clone())
            })
            .or_else(|| {
                self.home_bundle
                    .trending_movies
                    .iter()
                    .chain(self.home_bundle.popular_series.iter())
                    .chain(self.discover_items.iter())
                    .find(|m| m.id == first.id)
                    .and_then(|m| m.description.clone())
            });
        if let Some(d) = desc {
            self.ensure_turkish_translations(vec![d], cx);
        }
    }

    // ========================================================================
    // REAL IMDB USER REVIEWS WITH AUTOMATIC TURKISH TRANSLATION
    // ========================================================================

    pub fn reviews_for_id(&self, raw_id: &str) -> Option<&TitleReviewsBundle> {
        let tt = extract_imdb_id(raw_id)?;
        self.reviews_cache.get(&tt)
    }

    pub fn is_reviews_loading_for(&self, raw_id: &str) -> bool {
        let Some(tt) = extract_imdb_id(raw_id) else {
            return false;
        };
        self.reviews_loading_id.as_deref() == Some(tt.as_str())
            || self.reviews_in_flight.contains(&tt)
    }

    pub fn is_reviews_translating_for(&self, raw_id: &str) -> bool {
        let Some(tt) = extract_imdb_id(raw_id) else {
            return false;
        };
        self.reviews_translating_ids.contains(&tt)
    }

    pub fn set_preview_tab(&mut self, tab: PreviewTab, cx: &mut Context<Self>) {
        self.preview_tab = tab;
        if tab == PreviewTab::Reviews {
            if let Some(id) = self
                .preview_meta
                .as_ref()
                .map(|m| m.id.clone())
                .or_else(|| self.preview_summary.as_ref().map(|s| s.id.clone()))
            {
                self.fetch_reviews_for_id(id, cx);
            }
        }
        cx.notify();
    }

    pub fn toggle_review_expanded(&mut self, review_id: String, cx: &mut Context<Self>) {
        if !self.expanded_reviews.remove(&review_id) {
            self.expanded_reviews.insert(review_id);
        }
        cx.notify();
    }

    pub fn reveal_review_spoiler(&mut self, review_id: String, cx: &mut Context<Self>) {
        self.revealed_spoilers.insert(review_id);
        cx.notify();
    }

    pub fn toggle_review_original(&mut self, review_id: String, cx: &mut Context<Self>) {
        if !self.original_reviews.remove(&review_id) {
            self.original_reviews.insert(review_id);
        }
        cx.notify();
    }

    /// Progressive 4-step Turkish IMDb reviews loader:
    /// - Step 0 (0ms): RAM / disk-backed `get_cached_reviews` -> instant Turkish reviews!
    /// - Step 1 (~350-600ms): `fetch_title_reviews_raw` -> immediately paint IMDb score, votes & cards!
    /// - Step 2 (~180-250ms): `translate_reviews_priority(&mut bundle, 3)` -> paint top 3 Turkish reviews!
    /// - Step 3 (background): `translate_reviews_remaining(&mut bundle, 3)` + async disk save (`reviews_cache.json`)!
    pub fn fetch_reviews_for_id(&mut self, imdb_id: String, cx: &mut Context<Self>) {
        let Some(tt) = extract_imdb_id(&imdb_id) else {
            return;
        };
        let translate_tr = self.config.auto_translate_tr;

        // Step 0 (0ms): Check RAM cache first, then disk-hydrated `reviews_cache.json`
        let mut seed_bundle: Option<TitleReviewsBundle> = None;
        if let Some(existing) = self.reviews_cache.get(&tt) {
            if !translate_tr || !has_pending_review_translations(existing) {
                return;
            }
            seed_bundle = Some(existing.clone());
        } else if let Some(cached) = get_cached_reviews(&tt) {
            let pending_tr = translate_tr && has_pending_review_translations(&cached);
            self.insert_reviews_cache(tt.clone(), cached.clone());
            cx.notify();
            if !pending_tr {
                return;
            }
            seed_bundle = Some(cached);
        }

        if self.reviews_in_flight.contains(&tt) {
            self.reviews_loading_id = Some(tt);
            return;
        }

        self.reviews_in_flight.insert(tt.clone());
        self.reviews_loading_id = Some(tt.clone());
        if seed_bundle.is_some() && translate_tr {
            self.reviews_translating_ids.insert(tt.clone());
        }
        cx.notify();

        let tt_req = tt.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            // Step 1: Fast raw IMDb GraphQL fetch (skipped if already hydrated from cache)
            let mut bundle = if let Some(existing) = seed_bundle {
                existing
            } else {
                let raw_res = crate::tokio_handle()
                    .spawn(async move {
                        fetch_title_reviews_raw(&tt_req, REVIEWS_DEFAULT_LIMIT).await
                    })
                    .await;
                match raw_res {
                    Ok(Ok(fetched)) => {
                        let needs_tr = translate_tr && has_pending_review_translations(&fetched);
                        let snapshot = fetched.clone();
                        let _ = this.update(cx, |app, cx| {
                            app.insert_reviews_cache(tt.clone(), snapshot);
                            if needs_tr {
                                app.reviews_translating_ids.insert(tt.clone());
                            } else {
                                app.reviews_in_flight.remove(&tt);
                                app.reviews_translating_ids.remove(&tt);
                                if app.reviews_loading_id.as_deref() == Some(tt.as_str()) {
                                    app.reviews_loading_id = None;
                                }
                            }
                            cx.notify();
                        });
                        if !needs_tr {
                            return;
                        }
                        fetched
                    }
                    _ => {
                        let _ = this.update(cx, |app, cx| {
                            app.reviews_in_flight.remove(&tt);
                            app.reviews_translating_ids.remove(&tt);
                            if app.reviews_loading_id.as_deref() == Some(tt.as_str()) {
                                app.reviews_loading_id = None;
                            }
                            cx.notify();
                        });
                        return;
                    }
                }
            };

            // Step 2: Priority translation of top 3 visible non-spoiler reviews (1 compact GTX POST)
            if translate_tr && has_pending_review_translations(&bundle) {
                let mut priority_bundle = bundle;
                let prio_res = crate::tokio_handle()
                    .spawn(async move {
                        translate_reviews_priority(&mut priority_bundle, 3).await;
                        priority_bundle
                    })
                    .await;
                let Ok(updated) = prio_res else {
                    let _ = this.update(cx, |app, cx| {
                        app.reviews_in_flight.remove(&tt);
                        app.reviews_translating_ids.remove(&tt);
                        if app.reviews_loading_id.as_deref() == Some(tt.as_str()) {
                            app.reviews_loading_id = None;
                        }
                        cx.notify();
                    });
                    return;
                };
                bundle = updated;
                let more_pending = has_pending_review_translations(&bundle);
                let snapshot = bundle.clone();
                let _ = this.update(cx, |app, cx| {
                    app.insert_reviews_cache(tt.clone(), snapshot);
                    if !more_pending {
                        app.reviews_in_flight.remove(&tt);
                        app.reviews_translating_ids.remove(&tt);
                        if app.reviews_loading_id.as_deref() == Some(tt.as_str()) {
                            app.reviews_loading_id = None;
                        }
                    }
                    cx.notify();
                });

                // Step 3: Background translation of remaining reviews + full bodies + disk cache save
                if more_pending {
                    let mut rem_bundle = bundle;
                    let rem_res = crate::tokio_handle()
                        .spawn(async move {
                            translate_reviews_remaining(&mut rem_bundle, 3).await;
                            rem_bundle
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        app.reviews_in_flight.remove(&tt);
                        app.reviews_translating_ids.remove(&tt);
                        if app.reviews_loading_id.as_deref() == Some(tt.as_str()) {
                            app.reviews_loading_id = None;
                        }
                        if let Ok(final_bundle) = rem_res {
                            app.insert_reviews_cache(tt.clone(), final_bundle);
                        }
                        cx.notify();
                    });
                }
            } else {
                let _ = this.update(cx, |app, cx| {
                    app.reviews_in_flight.remove(&tt);
                    app.reviews_translating_ids.remove(&tt);
                    if app.reviews_loading_id.as_deref() == Some(tt.as_str()) {
                        app.reviews_loading_id = None;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Quietly pre-warms Turkish reviews for the first 2 Home Hero items in background after Home loads.
    fn prewarm_home_hero_reviews(&mut self, cx: &mut Context<Self>) {
        let hero_ids: Vec<String> = self
            .hero_slides()
            .iter()
            .take(2)
            .filter_map(|s| extract_imdb_id(&s.id))
            .collect();
        if hero_ids.is_empty() {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async {
                    tokio::time::sleep(Duration::from_millis(550)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                for id in hero_ids {
                    app.fetch_reviews_for_id(id, cx);
                }
            });
        })
        .detach();
    }

    // ========================================================================
    // BALANCED STILLNESS-DWELL HOVER TRAILER STAGE, HERO HOVER & BANNER HOVER
    // ========================================================================

    pub fn on_poster_card_hover_enter(&mut self, item: MetaSummary, cx: &mut Context<Self>) {
        if matches!(self.route, Route::Player)
            || self.palette_open
            || self.open_dropdown != OpenDropdown::None
            || self.detail_sources_open
            || self.preview_meta.is_some()
            || self.preview_summary.is_some()
            || self.preview_loading
        {
            return;
        }

        // Step 1: Lightweight 120ms silent TR pre-warm on poster touch (ZERO popup, ZERO libmpv!)
        if self.config.auto_translate_tr {
            self.hover_prewarm_gen = self.hover_prewarm_gen.wrapping_add(1);
            let prewarm_gen = self.hover_prewarm_gen;
            let prewarm_item = item.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _ = crate::tokio_handle()
                    .spawn(async {
                        tokio::time::sleep(Duration::from_millis(HOVER_SILENT_PREWARM_DELAY_MS))
                            .await;
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.hover_prewarm_gen != prewarm_gen || !app.config.auto_translate_tr {
                        return;
                    }
                    let summary_with_desc = if prewarm_item
                        .description
                        .as_deref()
                        .map(|s| !s.trim().is_empty())
                        .unwrap_or(false)
                    {
                        Some(prewarm_item)
                    } else {
                        StremioClient::cached_meta_detail(
                            &prewarm_item.media_type,
                            &prewarm_item.id,
                        )
                        .map(|d| d.to_summary())
                        .or_else(|| app.find_summary_by_id(&prewarm_item.id))
                    };
                    if let Some(summary) = summary_with_desc {
                        app.prewarm_turkish_for_summaries(&[summary], 1, cx);
                    }
                });
            })
            .detach();
        }

        // Step 2: True Stillness-Dwell auto-hover gating (respects active window, ManualOnly & 450ms scroll cooldown!)
        if !self.window_active
            || !self.config.hover_trailer_preview
            || !self.hover_armed_on_route
            || self.hover_stage_pinned
        {
            return;
        }

        let Some(delay_ms) = self.config.hover_delay_mode.delay_ms() else {
            return;
        };
        if should_suppress_auto_hover(
            self.config.hover_delay_mode,
            self.last_scroll_activity.elapsed(),
            self.any_scroll_animating(),
        ) {
            return;
        }

        let target_id = item.id.clone();
        self.hover_poster_id = Some(target_id.clone());
        self.hover_leave_gen = self.hover_leave_gen.wrapping_add(1);

        if self
            .hover_stage_summary
            .as_ref()
            .map(|s| s.id == target_id)
            .unwrap_or(false)
        {
            return;
        }

        self.hover_candidate_summary = Some(item);
        self.hover_candidate_anchor = self.last_mouse_pos;
        self.hover_candidate_moved_at = Instant::now();
        self.schedule_hover_stillness_dwell(delay_ms, cx);
    }

    fn schedule_hover_stillness_dwell(&mut self, delay_ms: u64, cx: &mut Context<Self>) {
        if !self.window_active || !self.hover_armed_on_route {
            return;
        }
        let Some(candidate) = self.hover_candidate_summary.clone() else {
            return;
        };
        let target_id = candidate.id.clone();
        self.hover_open_gen = self.hover_open_gen.wrapping_add(1);
        let gen = self.hover_open_gen;

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.hover_open_gen != gen
                    || !app.window_active
                    || !app.hover_armed_on_route
                    || app.hover_poster_id.as_deref() != Some(target_id.as_str())
                    || !app.config.hover_trailer_preview
                    || app.hover_stage_pinned
                    || should_suppress_auto_hover(
                        app.config.hover_delay_mode,
                        app.last_scroll_activity.elapsed(),
                        app.any_scroll_animating(),
                    )
                    || app.hover_candidate_moved_at.elapsed() + Duration::from_millis(25)
                        < Duration::from_millis(delay_ms)
                    || matches!(app.route, Route::Player)
                    || app.palette_open
                    || app.open_dropdown != OpenDropdown::None
                    || app.detail_sources_open
                    || app.preview_meta.is_some()
                    || app.preview_summary.is_some()
                    || app.preview_loading
                {
                    return;
                }
                app.open_hover_stage(candidate, false, false, cx);
            });
        })
        .detach();
    }

    /// Explicit 1-click micro-icon trigger on poster cards: opens Big Hover Stage immediately
    /// and pinned (works even under `HoverDelayMode::ManualOnly`!).
    pub fn open_hover_stage_immediate(&mut self, item: MetaSummary, cx: &mut Context<Self>) {
        self.open_dropdown = OpenDropdown::None;
        self.cancel_pending_hover_dwell();
        self.open_hover_stage(item, true, false, cx);
    }

    pub fn on_poster_card_hover_leave(&mut self, id: String, cx: &mut Context<Self>) {
        if self.hover_poster_id.as_deref() == Some(id.as_str()) {
            self.hover_poster_id = None;
            self.hover_candidate_summary = None;
            self.hover_candidate_anchor = None;
        }
        self.hover_open_gen = self.hover_open_gen.wrapping_add(1);
        self.hover_prewarm_gen = self.hover_prewarm_gen.wrapping_add(1);
        if self.hover_stage_summary.is_some() && !self.hover_stage_pinned {
            self.schedule_hover_stage_leave(cx);
        }
    }

    pub fn on_hover_stage_card_hover(&mut self, hovered: bool, cx: &mut Context<Self>) {
        self.hover_stage_hovered = hovered;
        if hovered {
            self.hover_leave_gen = self.hover_leave_gen.wrapping_add(1);
        } else if !self.hover_stage_pinned {
            self.schedule_hover_stage_leave(cx);
        }
    }

    fn schedule_hover_stage_leave(&mut self, cx: &mut Context<Self>) {
        self.hover_leave_gen = self.hover_leave_gen.wrapping_add(1);
        let gen = self.hover_leave_gen;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.hover_leave_gen == gen
                    && !app.hover_stage_pinned
                    && !app.hover_stage_hovered
                    && app.hover_poster_id.is_none()
                {
                    app.close_hover_stage(cx);
                }
            });
        })
        .detach();
    }

    pub fn open_hover_stage(
        &mut self,
        summary: MetaSummary,
        pinned: bool,
        is_demo: bool,
        cx: &mut Context<Self>,
    ) {
        self.hover_leave_gen = self.hover_leave_gen.wrapping_add(1);
        self.hover_stage_gen = self.hover_stage_gen.wrapping_add(1);
        self.hover_trailer_delay_gen = self.hover_trailer_delay_gen.wrapping_add(1);
        self.hover_candidate_summary = None;
        self.hover_candidate_anchor = None;
        let stage_gen = self.hover_stage_gen;
        let delay_gen = self.hover_trailer_delay_gen;

        let id = summary.id.clone();
        let mt = summary.media_type.clone();
        let title = summary.name.clone();
        self.hover_stage_pinned = pinned;

        if pinned || is_demo {
            self.hover_stage_opacity = 1.0;
            self.hover_stage_opened_at = None;
        } else {
            self.hover_stage_opacity = 0.0;
            self.hover_stage_opened_at = Some(Instant::now());
        }

        let cached_detail = StremioClient::cached_meta_detail(&mt, &id).or_else(|| {
            self.home_bundle
                .hero_slides
                .iter()
                .find(|h| h.id == id)
                .cloned()
        });

        let yt_ids = cached_detail
            .as_ref()
            .map(|d| d.trailer_yt_ids())
            .unwrap_or_default();

        if let Some(ref desc) = cached_detail
            .as_ref()
            .and_then(|d| d.description.clone())
            .or_else(|| summary.description.clone())
        {
            self.ensure_turkish_translations(vec![desc.clone()], cx);
        }

        self.hover_stage_summary = Some(summary.clone());
        self.hover_stage_detail = cached_detail.clone();
        self.hover_reviews_scroll.reset();

        // Trigger fast progressive Turkish reviews IMMEDIATELY inside the Big Hover Stage!
        self.fetch_reviews_for_id(id.clone(), cx);

        // Start live inline trailer immediately when pinned/demo, or after a calm 150ms delay
        // on auto-hover so accidental edge brushes NEVER wake `libmpv`!
        let stage_key = format!("stage:{id}");
        if pinned || is_demo {
            self.start_inline_preview_trailer(stage_key, id.clone(), yt_ids, title, is_demo, cx);
        } else {
            let id_delay = id.clone();
            let title_delay = title;
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _ = crate::tokio_handle()
                    .spawn(async {
                        tokio::time::sleep(Duration::from_millis(HOVER_TRAILER_DECODE_DELAY_MS))
                            .await;
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.hover_stage_gen != stage_gen
                        || app.hover_trailer_delay_gen != delay_gen
                        || app
                            .hover_stage_summary
                            .as_ref()
                            .map(|s| s.id.as_str())
                            != Some(id_delay.as_str())
                    {
                        return;
                    }
                    let latest_yt = app
                        .hover_stage_detail
                        .as_ref()
                        .map(|d| d.trailer_yt_ids())
                        .filter(|v| !v.is_empty())
                        .unwrap_or(yt_ids);
                    app.start_inline_preview_trailer(
                        stage_key,
                        id_delay,
                        latest_yt,
                        title_delay,
                        false,
                        cx,
                    );
                });
            })
            .detach();
        }

        // Lazily hydrate rich metadata (Turkish synopsis, runtime, genres, trailers)
        // Always refresh in background when cache is missing OR stale!
        let needs_hydration =
            cached_detail.is_none() || StremioClient::is_meta_detail_stale(&mt, &id);
        if needs_hydration && !is_demo {
            let client = self.client.clone();
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let res = crate::tokio_handle()
                    .spawn(async move { client.fetch_meta_detail_fast(&mt, &id).await })
                    .await;
                if let Ok(Ok(detail)) = res {
                    let _ = this.update(cx, |app, cx| {
                        if app.hover_stage_gen != stage_gen {
                            return;
                        }
                        if let Some(ref desc) = detail.description {
                            app.ensure_turkish_translations(vec![desc.clone()], cx);
                        }
                        app.fetch_reviews_for_id(detail.id.clone(), cx);
                        app.hover_stage_summary = Some(detail.to_summary());
                        app.hover_stage_detail = Some(detail);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        cx.notify();
    }

    pub fn open_hover_stage_by_id(
        &mut self,
        media_type: String,
        id: String,
        pinned: bool,
        is_demo: bool,
        cx: &mut Context<Self>,
    ) {
        let summary = if is_demo {
            MetaSummary {
                id: "tt15239678".to_string(),
                media_type: "movie".to_string(),
                name: "Dune: Part Two".to_string(),
                poster: metahub_poster_url("tt15239678"),
                background: metahub_background_url("tt15239678"),
                logo: None,
                description: Some(
                    "Paul Atreides unites with Chani and the Fremen while seeking revenge against the conspirators who destroyed his family, facing a choice between the love of his life and the fate of the universe."
                        .to_string(),
                ),
                release_info: Some("2024".to_string()),
                imdb_rating: Some("8.5".to_string()),
                genres: vec!["Sci-Fi".to_string(), "Adventure".to_string()],
                runtime: Some("166 min".to_string()),
            }
        } else {
            self.find_summary_by_id(&id).unwrap_or_else(|| MetaSummary {
                id: id.clone(),
                media_type: media_type.clone(),
                name: id.clone(),
                poster: metahub_poster_url(&id),
                background: metahub_background_url(&id),
                logo: None,
                description: None,
                release_info: None,
                imdb_rating: None,
                genres: Vec::new(),
                runtime: None,
            })
        };
        self.open_hover_stage(summary, pinned, is_demo, cx);
    }

    pub fn close_hover_stage(&mut self, cx: &mut Context<Self>) {
        self.hover_open_gen = self.hover_open_gen.wrapping_add(1);
        self.hover_leave_gen = self.hover_leave_gen.wrapping_add(1);
        self.hover_stage_gen = self.hover_stage_gen.wrapping_add(1);
        self.hover_trailer_delay_gen = self.hover_trailer_delay_gen.wrapping_add(1);
        self.hover_candidate_summary = None;
        self.hover_candidate_anchor = None;
        self.hover_stage_opacity = 1.0;
        self.hover_stage_opened_at = None;
        let was_open = self.hover_stage_summary.is_some() || self.hover_stage_detail.is_some();
        self.hover_stage_summary = None;
        self.hover_stage_detail = None;
        self.hover_stage_pinned = false;
        self.hover_poster_id = None;
        self.hover_stage_hovered = false;
        if self
            .active_preview_key
            .as_deref()
            .map(|k| k.starts_with("stage:"))
            .unwrap_or(false)
        {
            self.stop_preview_trailer(None, cx);
        } else if was_open {
            cx.notify();
        }
    }

    pub fn dismiss_hover_stage_if_unpinned(&mut self, cx: &mut Context<Self>) {
        self.last_scroll_activity = Instant::now();
        self.cancel_pending_hover_dwell();
        if self.hover_stage_summary.is_some() && !self.hover_stage_pinned {
            self.close_hover_stage(cx);
        }
    }

    pub fn on_home_hero_hover(&mut self, hovered: bool, hero: MetaSummary, cx: &mut Context<Self>) {
        self.hero_hover_gen = self.hero_hover_gen.wrapping_add(1);
        let gen = self.hero_hover_gen;

        if !hovered {
            if self
                .active_preview_key
                .as_deref()
                .map(|k| k.starts_with("hero:"))
                .unwrap_or(false)
            {
                self.stop_preview_trailer(None, cx);
            }
            return;
        }

        let Some(delay_ms) = self.config.hover_delay_mode.delay_ms() else {
            return;
        };

        if !self.window_active
            || !self.config.hover_trailer_preview
            || !self.hover_armed_on_route
            || should_suppress_auto_hover(
                self.config.hover_delay_mode,
                self.last_scroll_activity.elapsed(),
                self.any_scroll_animating(),
            )
            || !matches!(self.route, Route::Home)
            || self.palette_open
            || self.open_dropdown != OpenDropdown::None
            || self.preview_meta.is_some()
            || self.preview_summary.is_some()
            || self.hover_stage_summary.is_some()
        {
            return;
        }

        let hero_id = hero.id.clone();
        let hero_title = hero.name.clone();
        let yt_ids = self
            .home_bundle
            .hero_slides
            .iter()
            .find(|d| d.id == hero_id)
            .map(|d| d.trailer_yt_ids())
            .unwrap_or_default();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.hero_hover_gen != gen
                    || !app.window_active
                    || !app.hover_armed_on_route
                    || !app.config.hover_trailer_preview
                    || should_suppress_auto_hover(
                        app.config.hover_delay_mode,
                        app.last_scroll_activity.elapsed(),
                        app.any_scroll_animating(),
                    )
                    || !matches!(app.route, Route::Home)
                    || app.palette_open
                    || app.open_dropdown != OpenDropdown::None
                    || app.preview_meta.is_some()
                    || app.preview_summary.is_some()
                    || app.hover_stage_summary.is_some()
                {
                    return;
                }
                let slides = app.hero_slides();
                let current_id = slides
                    .get(app.hero_slide_index % slides.len().max(1))
                    .map(|s| s.id.as_str());
                if current_id != Some(hero_id.as_str()) {
                    return;
                }
                app.start_inline_preview_trailer(
                    format!("hero:{hero_id}"),
                    hero_id,
                    yt_ids,
                    hero_title,
                    false,
                    cx,
                );
            });
        })
        .detach();
    }

    pub fn on_preview_banner_hover(
        &mut self,
        hovered: bool,
        _media_type: String,
        id: String,
        title: String,
        yt_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.banner_hover_gen = self.banner_hover_gen.wrapping_add(1);
        let gen = self.banner_hover_gen;

        if !hovered {
            if self
                .active_preview_key
                .as_deref()
                .map(|k| k.starts_with("drawer:"))
                .unwrap_or(false)
            {
                self.stop_preview_trailer(None, cx);
            }
            return;
        }

        let Some(mode_delay) = self.config.hover_delay_mode.delay_ms() else {
            return;
        };
        let banner_delay_ms = mode_delay.min(750);

        if !self.window_active
            || !self.config.hover_trailer_preview
            || id.is_empty()
            || matches!(self.route, Route::Player)
        {
            return;
        }

        let yt_ids = self
            .preview_meta
            .as_ref()
            .filter(|m| m.id == id)
            .map(|m| m.trailer_yt_ids())
            .unwrap_or_else(|| yt_id.into_iter().collect());

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async move {
                    tokio::time::sleep(Duration::from_millis(banner_delay_ms)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.banner_hover_gen != gen
                    || !app.window_active
                    || !app.config.hover_trailer_preview
                    || matches!(app.route, Route::Player)
                {
                    return;
                }
                let open_id = app
                    .preview_meta
                    .as_ref()
                    .map(|m| m.id.as_str())
                    .or_else(|| app.preview_summary.as_ref().map(|s| s.id.as_str()));
                if open_id != Some(id.as_str()) {
                    return;
                }
                app.start_inline_preview_trailer(
                    format!("drawer:{id}"),
                    id,
                    yt_ids,
                    title,
                    false,
                    cx,
                );
            });
        })
        .detach();
    }

    /// Hands off an active inline hover trailer directly to the full-window 60fps `vo=gpu-next`
    /// Cinema Player, resuming at `preview_trailer.current_time_pos()`.
    pub fn handoff_preview_trailer_to_fullscreen(
        &mut self,
        media_type: String,
        id: String,
        title: String,
        trailer_yt_id: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if !self.libmpv_available {
            self.close_hover_stage(cx);
            self.stop_preview_trailer(None, cx);
            let yt_ids: Vec<String> = trailer_yt_id.into_iter().collect();
            let fallback_url = best_trailer_watch_url(&id, &yt_ids, &title);
            open_url_in_browser(&fallback_url);
            self.show_toast(
                "libmpv-2.dll bulunamadı — fragman tarayıcıda açılıyor",
                false,
                cx,
            );
            return;
        }
        let resume_pos = self.preview_trailer.current_time_pos();
        let resolved_opt = self.active_preview_resolved.clone();

        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);

        let Some(resolved) = resolved_opt else {
            self.play_trailer_by_id(media_type, id, title, trailer_yt_id, window, cx);
            return;
        };

        let meta = StremioClient::cached_meta_detail(&media_type, &id)
            .or_else(|| {
                self.preview_meta
                    .as_ref()
                    .filter(|m| m.id == id)
                    .cloned()
            })
            .unwrap_or_else(|| {
                let summary = self.find_summary_by_id(&id);
                MetaDetail {
                    id: id.clone(),
                    media_type,
                    name: title,
                    poster: summary
                        .as_ref()
                        .and_then(|s| s.poster.clone())
                        .or_else(|| metahub_poster_url(&id)),
                    background: summary
                        .as_ref()
                        .and_then(|s| s.background.clone())
                        .or_else(|| metahub_background_url(&id)),
                    logo: None,
                    description: summary.as_ref().and_then(|s| s.description.clone()),
                    release_info: summary.as_ref().and_then(|s| s.release_info.clone()),
                    year: summary.as_ref().and_then(|s| s.release_info.clone()),
                    runtime: summary.as_ref().and_then(|s| s.runtime.clone()),
                    imdb_rating: summary.as_ref().and_then(|s| s.imdb_rating.clone()),
                    genres: summary
                        .as_ref()
                        .map(|s| s.genres.clone())
                        .unwrap_or_default(),
                    director: Vec::new(),
                    writer: Vec::new(),
                    cast: Vec::new(),
                    episodes: Vec::new(),
                    seasons: Vec::new(),
                    trailer_yt_id,
                    trailers: Vec::new(),
                }
            });

        self.open_dropdown = OpenDropdown::None;
        let gen = self.bump_trailer_gen();
        let trailer_gen_atomic = self.trailer_gen_atomic.clone();
        self.trailer_loading = false;
        self.now_playing_meta = Some(meta);
        self.now_playing_episode = None;
        self.now_playing_stream = None;
        self.playing_trailer = true;
        self.trailer_source_label = Some(resolved.source_label.clone());
        self.player_bar_expanded = true;
        self.demo_player_mode = None;
        self.demo_chapters_override = None;
        self.hud_pinned_for_demo = false;
        self.up_next_dismissed = true;
        self.up_next_countdown_started_at = None;
        self.last_auto_skip_id = None;
        self.skip_segments.clear();
        self.sub_candidates.clear();
        self.sub_active_index = None;
        self.close_player_popovers(cx);
        self.enter_player_route(window, cx);

        let mpv = self.mpv.clone();
        let stream_url = resolved.stream_url.clone();
        let trailer_title = resolved.title.clone();
        let headers = resolved.http_headers.clone();
        let watch_url = resolved.watch_url.clone();
        let source_label = resolved.source_label.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let play_res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<()> {
                    if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                        return Ok(());
                    }
                    mpv.play_url_with_headers(&stream_url, Some(&trailer_title), &headers)?;
                    if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                        return Ok(());
                    }
                    let _ = mpv.apply_shader_profile(ShaderProfile::Off);
                    if resume_pos > 1.5 {
                        for _ in 0..24 {
                            if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                                return Ok(());
                            }
                            std::thread::sleep(Duration::from_millis(90));
                            if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                                return Ok(());
                            }
                            let st = mpv.state();
                            if st.duration > 1.0 && !st.idle {
                                let target = resume_pos.min((st.duration - 2.0).max(0.0));
                                if target > 1.0 && trailer_gen_atomic.load(Ordering::SeqCst) == gen {
                                    let _ = mpv.seek_absolute(target);
                                }
                                break;
                            }
                        }
                    }
                    Ok(())
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.trailer_gen != gen {
                    return;
                }
                match play_res {
                    Ok(Ok(())) => {
                        app.show_player_osd(format!("Tam Ekran Fragman · {source_label}"), cx);
                    }
                    Ok(Err(err)) => {
                        app.playing_trailer = false;
                        app.trailer_source_label = None;
                        app.exit_player_to_previous(None, false, cx);
                        open_url_in_browser(&watch_url);
                        app.show_toast(
                            format!("Oynatıcı başlatılamadı ({err}) — tarayıcıda açılıyor"),
                            false,
                            cx,
                        );
                    }
                    Err(err) => {
                        app.playing_trailer = false;
                        app.trailer_source_label = None;
                        app.exit_player_to_previous(None, false, cx);
                        open_url_in_browser(&watch_url);
                        app.show_toast(
                            format!("Fragman görevi başarısız ({err}) — tarayıcıda açılıyor"),
                            false,
                            cx,
                        );
                    }
                }
            });
        })
        .detach();
    }

    pub fn toggle_auto_translate_tr(&mut self, cx: &mut Context<Self>) {
        let next = !self.config.auto_translate_tr;
        self.update_config(|c| c.auto_translate_tr = next, cx);
        if next {
            self.queue_home_hero_translations(cx);
            self.prewarm_home_turkish(cx);
            if !self.discover_items.is_empty() {
                let items = self.discover_items.clone();
                self.prewarm_turkish_for_summaries(&items, 20, cx);
            }
            if !self.search_results.is_empty() {
                let items = self.search_results.clone();
                self.prewarm_turkish_for_summaries(&items, 14, cx);
            }
            if let Some(detail) = self.detail_meta.clone() {
                self.queue_detail_translations(&detail, self.selected_season, cx);
                self.fetch_reviews_for_id(detail.id, cx);
            }
            if let Some(detail) = self.preview_meta.clone() {
                self.queue_detail_translations(&detail, self.preview_season, cx);
                self.fetch_reviews_for_id(detail.id, cx);
            }
        }
    }

    pub fn toggle_hover_trailer_preview(&mut self, cx: &mut Context<Self>) {
        let next = !self.config.hover_trailer_preview;
        self.update_config(|c| c.hover_trailer_preview = next, cx);
        if !next {
            self.close_hover_stage(cx);
            self.stop_preview_trailer(None, cx);
        }
    }

    pub fn is_in_up_next_window(&self, time_pos: f64, duration: f64) -> bool {
        if self.playing_trailer
            || self.up_next_dismissed
            || duration <= 60.0
            || self.next_episode_info().is_none()
            || self.sleep_timer_mode == SleepTimerMode::EndOfEpisode
        {
            return false;
        }
        let in_end_credits = active_skip_segment(&self.skip_segments, time_pos)
            .map(|seg| seg.is_end_credits)
            .unwrap_or(false);
        if in_end_credits {
            return true;
        }
        let remaining = duration - time_pos.max(0.0);
        remaining > 0.0 && remaining <= 20.0
    }

    pub fn up_next_countdown_remaining_secs(&self) -> Option<u64> {
        if !self.config.auto_play_next_episode
            || self.sleep_timer_mode == SleepTimerMode::EndOfEpisode
            || self.up_next_dismissed
        {
            return None;
        }
        let started = self.up_next_countdown_started_at?;
        let elapsed = started.elapsed().as_secs();
        let rem = 10u64.saturating_sub(elapsed);
        let ep_rem = (self.mpv_state.duration - self.mpv_state.time_pos.max(0.0))
            .max(0.0)
            .ceil() as u64;
        Some(rem.min(ep_rem))
    }

    fn trigger_sleep_timer_expiry(&mut self, reason_msg: &str, cx: &mut Context<Self>) {
        self.sleep_timer_mode = SleepTimerMode::Off;
        self.sleep_timer_deadline = None;
        self.last_sleep_countdown_sec = None;
        self.sleep_timer_gen = self.sleep_timer_gen.wrapping_add(1);
        self.up_next_dismissed = true;
        self.up_next_countdown_started_at = None;
        if !self.mpv_state.paused {
            let _ = self.mpv.set_paused(true);
            self.mpv_state.paused = true;
            self.mpv_state.playing = false;
        }
        self.show_feedback(reason_msg, false, cx);
    }

    fn on_mpv_state_update(&mut self, snapshot: MpvState, cx: &mut Context<Self>) {
        let was_paused = self.mpv_state.paused;
        let was_eof = self.mpv_state.eof_reached;
        let was_buffering = self.mpv_state.buffering;
        let was_playing = self.mpv_state.playing;
        let was_first_frame_ready = self.mpv_state.first_frame_ready;
        let was_idle = self.mpv_state.idle;
        let was_window_open = self.mpv_state.window_open;
        let was_error = self.mpv_state.error.clone();
        let was_failover = self.mpv_state.failover.clone();
        let was_failover_exhausted = self.mpv_state.failover.exhausted;
        let was_failover_attempt = self.mpv_state.failover.current_index;
        let was_failover_active = self.mpv_state.failover.active;
        let was_player_recovery_open = self.player_recovery_open;
        let was_tracks_len = self.mpv_state.tracks.len();
        let was_active_aid = self.mpv_state.active_aid;
        let was_active_sid = self.mpv_state.active_sid;
        let was_sub_vis = self.mpv_state.sub_visibility;
        let was_width = self.mpv_state.width;
        let was_height = self.mpv_state.height;
        let was_duration = self.mpv_state.duration;
        let was_video_fps = self.mpv_state.video_fps;
        let was_shader = self.mpv_state.shader_profile;
        let was_media_title = self.mpv_state.media_title.clone();
        let was_night_mode = self.mpv_state.night_mode_audio;
        let was_audio_delay = self.mpv_state.audio_delay;
        let was_chapters_len = self.mpv_state.chapters.len();
        let was_current_chapter = self.mpv_state.current_chapter;
        let was_skip_id = active_skip_segment(&self.skip_segments, self.mpv_state.time_pos)
            .map(|s| s.id.clone());
        let was_up_next_window =
            self.is_in_up_next_window(self.mpv_state.time_pos, self.mpv_state.duration);
        let was_hud_visible = self.is_hud_effectively_visible();
        let was_osd_some = self.player_osd.is_some();
        let was_xray_open = self.xray_open;
        let was_sub_translating = self.sub_translating;
        let was_sleep_mode = self.sleep_timer_mode;

        let preserved_demo_chapter = if self.demo_chapters_override.is_some() {
            self.mpv_state.current_chapter
        } else {
            None
        };
        self.mpv_state = snapshot;
        if let Some(ref demo_chapters) = self.demo_chapters_override {
            if self.mpv_state.chapters.is_empty() {
                self.mpv_state.chapters = demo_chapters.clone();
                if self.mpv_state.current_chapter.is_none() {
                    self.mpv_state.current_chapter = preserved_demo_chapter;
                }
            }
        }

        // Clamp open-ended Credits segments once live duration > 30s is known
        if self.mpv_state.duration > 30.0
            && !self.skip_segments.is_empty()
            && (was_duration <= 30.0 || (was_duration - self.mpv_state.duration).abs() > 1.0)
        {
            clamp_open_ended_credits_segments(&mut self.skip_segments, self.mpv_state.duration);
        }

        // Refresh subtitle FPS / duration diagnostics once live duration or video_fps arrives
        if !self.active_sub_raw_cues.is_empty()
            && ((was_duration <= 300.0 && self.mpv_state.duration > 300.0)
                || (was_video_fps <= 1.0 && self.mpv_state.video_fps > 1.0))
        {
            let last_end = self
                .active_sub_raw_cues
                .last()
                .map(|c| c.end_sec)
                .unwrap_or(0.0);
            let sub_fps_milli = self
                .sub_active_index
                .and_then(|idx| self.sub_candidates.get(idx))
                .and_then(|c| c.fps_milli());
            self.update_sub_diagnostics(sub_fps_milli, last_end);
        }

        // Sync active failover stream metadata & blacklist failed candidates (NO duplicate OSD while Connecting Strip is active!)
        if self.mpv_state.failover.active {
            let idx = self.mpv_state.failover.current_index;
            let entered_switch = (!was_failover.switching && self.mpv_state.failover.switching)
                || (was_failover.current_index != idx && idx > 0);
            if entered_switch {
                if was_failover.current_index < idx {
                    for failed_i in was_failover.current_index..idx {
                        if let Some(failed_cand) =
                            self.active_failover_streams.get(failed_i).cloned()
                        {
                            self.record_failed_stream(&failed_cand);
                        }
                    }
                }
                if let Some(cand) = self.active_failover_streams.get(idx).cloned() {
                    self.now_playing_stream = Some(cand);
                }
                if self.last_failover_osd_idx != Some(idx) {
                    self.last_failover_osd_idx = Some(idx);
                    self.reset_subtitle_state_for_stream_switch(cx);
                }
            }
        } else if was_failover.active {
            let idx = self.mpv_state.failover.current_index;
            if let Some(cand) = self.active_failover_streams.get(idx).cloned() {
                self.now_playing_stream = Some(cand);
            }
        }

        // Record failed candidate and open interactive Recovery overlay on exhaustion or pre-frame error
        let became_exhausted = !was_failover_exhausted && self.mpv_state.failover.exhausted;
        let pre_frame_error = !self.mpv_state.first_frame_ready
            && self.mpv_state.error.is_some()
            && !self.mpv_state.failover.active;
        if became_exhausted || (pre_frame_error && was_error != self.mpv_state.error) {
            let idx = self.mpv_state.failover.current_index;
            if let Some(failed) = self
                .active_failover_streams
                .get(idx)
                .cloned()
                .or_else(|| self.now_playing_stream.clone())
            {
                self.record_failed_stream(&failed);
            }
        }
        if matches!(self.route, Route::Player)
            && !self.playing_trailer
            && (self.mpv_state.failover.exhausted || pre_frame_error || self.player_zero_streams)
        {
            self.player_recovery_open = true;
            self.detail_play_preparing = false;
            self.hud_visible = true;
        }

        // First-frame readiness gate: clear recovery, apply saved resume position & trigger auto-subtitles
        if self.mpv_state.first_frame_ready {
            if !was_first_frame_ready {
                self.player_recovery_open = false;
                self.player_zero_streams = false;
                self.detail_play_preparing = false;
            }
            if !self.playing_trailer && self.mpv_state.duration > 30.0 {
                if let Some(pos) = self.pending_resume_pos.take() {
                    let target = pos.min((self.mpv_state.duration - 5.0).max(0.0));
                    if target > 3.0 {
                        let _ = self.mpv.seek_absolute(target);
                        self.last_progress_save = Instant::now();
                        self.show_player_osd("Kaldığınız yerden devam ediliyor", cx);
                    }
                }
            }
            if !self.playing_trailer && self.sub_pending_auto_apply && !self.sub_loading {
                self.sub_pending_auto_apply = false;
                self.run_auto_subtitle_selection(cx);
            }
        }

        // Sleep Timer (Minutes) expiry check
        if matches!(self.sleep_timer_mode, SleepTimerMode::Minutes(_)) {
            if let Some(deadline) = self.sleep_timer_deadline {
                if Instant::now() >= deadline {
                    self.trigger_sleep_timer_expiry(
                        "Uyku zamanlayıcısı doldu — oynatma duraklatıldı",
                        cx,
                    );
                    return;
                }
            }
        }

        // Track playback progress into LibraryStore every 10s ONLY after first_frame_ready & resume seek!
        let reached_new_eof = !was_eof && self.mpv_state.eof_reached;
        if !self.demo_showcase
            && !self.playing_trailer
            && self.mpv_state.first_frame_ready
            && self.pending_resume_pos.is_none()
            && self.mpv_state.duration > 30.0
            && (self.mpv_state.time_pos > 2.0 || reached_new_eof)
            && (reached_new_eof || self.last_progress_save.elapsed() >= Duration::from_secs(10))
        {
            if let Some(meta) = self.now_playing_meta.clone() {
                let (s, e) = self
                    .now_playing_episode
                    .as_ref()
                    .map(|ep| (Some(ep.season), Some(ep.episode)))
                    .unwrap_or((None, None));
                let saved_pos = if reached_new_eof {
                    self.mpv_state.duration
                } else {
                    self.mpv_state.time_pos
                };
                if let Some(entry) = self.library.update_playback_progress(
                    &meta.id,
                    &meta.media_type,
                    &meta.name,
                    meta.poster.clone(),
                    meta.background.clone(),
                    s,
                    e,
                    saved_pos,
                    self.mpv_state.duration,
                ) {
                    self.persist_library_async();
                    self.push_entry_to_stremio_cloud(&entry, false, cx);
                }
                self.last_progress_save = Instant::now();
            }
        }

        // End-of-Episode Sleep Timer suppresses Up-Next auto-play cleanly
        if reached_new_eof && self.sleep_timer_mode == SleepTimerMode::EndOfEpisode {
            self.trigger_sleep_timer_expiry(
                "Bölüm sonu — uyku zamanlayıcısı oynatmayı duraklattı",
                cx,
            );
            return;
        }

        // True EOF Up-Next auto-advance for series episodes (honors config.auto_play_next_episode)
        if reached_new_eof
            && self.config.auto_play_next_episode
            && !self.up_next_dismissed
            && !self.playing_trailer
            && self.next_episode_info().is_some()
        {
            self.play_next_episode(cx);
            return;
        }

        // Prime Video X-Ray auto-open 2.0s after Pause (in full-window Cinema Player)
        if !self.playing_trailer
            && self.config.xray_enabled
            && !was_paused
            && self.mpv_state.paused
            && !self.any_player_popover_open()
            && self.now_playing_meta.is_some()
            && self.demo_player_mode.is_none()
        {
            if matches!(self.route, Route::Player) {
                self.pause_xray_gen = self.pause_xray_gen.wrapping_add(1);
                let gen = self.pause_xray_gen;
                cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                    let _ = crate::tokio_handle()
                        .spawn(async {
                            tokio::time::sleep(Duration::from_secs(2)).await;
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        if app.pause_xray_gen == gen
                            && matches!(app.route, Route::Player)
                            && app.mpv_state.paused
                            && !app.any_player_popover_open()
                            && !app.dragging_seek
                        {
                            app.xray_open = true;
                            cx.notify();
                        }
                    });
                })
                .detach();
            } else if self.has_active_playback_session() {
                self.xray_open = true;
            }
        } else if was_paused && !self.mpv_state.paused {
            self.pause_xray_gen = self.pause_xray_gen.wrapping_add(1);
            if self.xray_open && self.demo_player_mode.is_none() {
                self.xray_open = false;
            }
            if matches!(self.route, Route::Player) {
                self.wake_player_hud(cx);
            }
        }

        // Optional Auto-Skip Intro (and Recap if config.auto_skip_recap); NEVER auto-skips Credits/Preview!
        if !self.playing_trailer && self.config.skip_intro_enabled && self.mpv_state.playing {
            if let Some(seg) = active_skip_segment(&self.skip_segments, self.mpv_state.time_pos) {
                if should_auto_skip_segment(
                    seg.kind,
                    self.config.auto_skip_intro,
                    self.config.auto_skip_recap,
                ) && self.last_auto_skip_id.as_deref() != Some(seg.id.as_str())
                {
                    let target = seg.end_sec;
                    let label = seg.kind.label_tr().to_string();
                    self.last_auto_skip_id = Some(seg.id.clone());
                    let _ = self.mpv.seek_absolute(target);
                    self.show_feedback(format!("{label} uygulandı"), false, cx);
                }
            }
        }

        // Silent single-flight Next-Episode stream prefetcher + <=60s P2P torrent pre-warmup
        self.maybe_prefetch_next_episode_streams(cx);
        self.maybe_warm_next_episode_p2p();

        let now_skip_id = active_skip_segment(&self.skip_segments, self.mpv_state.time_pos)
            .map(|s| s.id.clone());
        let now_up_next_window =
            self.is_in_up_next_window(self.mpv_state.time_pos, self.mpv_state.duration);

        // Manage 10-second Up-Next auto-countdown when entering Up-Next window
        if now_up_next_window && self.config.auto_play_next_episode && !self.mpv_state.paused {
            if self.up_next_countdown_started_at.is_none() {
                self.up_next_countdown_started_at = Some(Instant::now());
            }
            if self.up_next_countdown_remaining_secs() == Some(0) {
                self.play_next_episode(cx);
                return;
            }
        } else if !now_up_next_window || !self.config.auto_play_next_episode {
            self.up_next_countdown_started_at = None;
        }

        let up_next_sec_now = if now_up_next_window {
            self.up_next_countdown_remaining_secs().or_else(|| {
                Some(
                    (self.mpv_state.duration - self.mpv_state.time_pos.max(0.0))
                        .max(0.0)
                        .ceil() as u64,
                )
            })
        } else {
            None
        };
        let up_next_sec_changed = up_next_sec_now != self.last_up_next_countdown_sec;
        self.last_up_next_countdown_sec = up_next_sec_now;

        let sleep_countdown_now = self
            .sleep_timer_remaining_secs()
            .filter(|&s| s <= 15);
        let sleep_sec_changed = sleep_countdown_now != self.last_sleep_countdown_sec;
        self.last_sleep_countdown_sec = sleep_countdown_now;

        let now_hud_visible = self.is_hud_effectively_visible();

        let state_changed = was_paused != self.mpv_state.paused
            || was_eof != self.mpv_state.eof_reached
            || was_buffering != self.mpv_state.buffering
            || was_playing != self.mpv_state.playing
            || was_first_frame_ready != self.mpv_state.first_frame_ready
            || was_idle != self.mpv_state.idle
            || was_window_open != self.mpv_state.window_open
            || was_error != self.mpv_state.error
            || was_failover != self.mpv_state.failover
            || was_failover_exhausted != self.mpv_state.failover.exhausted
            || was_failover_attempt != self.mpv_state.failover.current_index
            || was_failover_active != self.mpv_state.failover.active
            || was_player_recovery_open != self.player_recovery_open
            || was_tracks_len != self.mpv_state.tracks.len()
            || was_active_aid != self.mpv_state.active_aid
            || was_active_sid != self.mpv_state.active_sid
            || was_sub_vis != self.mpv_state.sub_visibility
            || was_width != self.mpv_state.width
            || was_height != self.mpv_state.height
            || was_shader != self.mpv_state.shader_profile
            || was_media_title != self.mpv_state.media_title
            || was_night_mode != self.mpv_state.night_mode_audio
            || (was_audio_delay - self.mpv_state.audio_delay).abs() > 0.001
            || was_chapters_len != self.mpv_state.chapters.len()
            || was_current_chapter != self.mpv_state.current_chapter
            || was_xray_open != self.xray_open
            || was_sleep_mode != self.sleep_timer_mode;

        let should_notify = should_notify_mpv_update(
            matches!(self.route, Route::Player),
            self.is_gpu_direct_surface(),
            was_hud_visible || now_hud_visible,
            self.any_player_popover_open()
                || self.player_recovery_open
                || self.player_zero_streams
                || self.xray_open
                || self.palette_open
                || self.person_drawer_open
                || self.libmpv_guide_open
                || matches!(
                    self.bootstrap_state,
                    FirstRunBootstrapState::Running {
                        blocks_playback: true,
                        ..
                    }
                ),
            state_changed,
            was_skip_id != now_skip_id,
            up_next_sec_changed || sleep_sec_changed,
            was_up_next_window != now_up_next_window,
            was_osd_some || self.player_osd.is_some(),
            was_sub_translating != self.sub_translating,
        );

        if should_notify {
            cx.notify();
        }
    }

    pub fn load_home_catalog(&mut self, cx: &mut Context<Self>) {
        if self.home_bundle.trending_movies.is_empty()
            && self.home_bundle.popular_series.is_empty()
        {
            self.home_loading = true;
        }
        self.home_error = None;
        let client = self.client.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_home_bundle().await })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.home_loading = false;
                match res {
                    Ok(Ok(bundle)) => {
                        if !bundle.trending_movies.is_empty()
                            || !bundle.popular_series.is_empty()
                        {
                            app.home_bundle = bundle;
                            app.home_last_refreshed = Instant::now();
                            app.home_data_version = app.home_data_version.wrapping_add(1);
                            app.rebuild_home_caches();
                            app.queue_home_hero_translations(cx);
                            app.prewarm_home_turkish(cx);
                            app.prewarm_home_hero_reviews(cx);
                            app.prefetch_adjacent_hero_backdrops();
                        }
                        app.home_error = None;
                    }
                    Ok(Err(err)) => {
                        if app.home_bundle.trending_movies.is_empty() {
                            app.home_error = Some(err.to_string());
                        }
                    }
                    Err(join_err) => {
                        if app.home_bundle.trending_movies.is_empty() {
                            app.home_error = Some(join_err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_server_health(&mut self, cx: &mut Context<Self>) {
        let bridge = self.streaming_bridge.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { bridge.check_health_async().await })
                .await;
            if let Ok(health) = res {
                let _ = this.update(cx, |app, cx| {
                    app.server_health_checked_at = Some(Instant::now());
                    app.server_health = Some(health);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// Silently checks `127.0.0.1:11470` and auto-launches the discovered local Stremio runtime
    /// in the background (with `CREATE_NO_WINDOW`, single-flight locked) if offline.
    pub fn ensure_streaming_server_ready(&mut self, cx: &mut Context<Self>) {
        self.ensure_streaming_server_ready_inner(false, cx);
    }

    /// Interactive 1-click trigger (from `Eklentiler` header pill): refreshes health if already
    /// online, or launches the local streaming server and reports status via toast.
    pub fn ensure_streaming_server_ready_interactive(&mut self, cx: &mut Context<Self>) {
        if self.server_health.as_ref().map(|h| h.online).unwrap_or(false) {
            self.refresh_server_health(cx);
            return;
        }
        self.ensure_streaming_server_ready_inner(true, cx);
    }

    fn ensure_streaming_server_ready_inner(
        &mut self,
        show_feedback: bool,
        cx: &mut Context<Self>,
    ) {
        if self.server_starting {
            return;
        }
        self.server_starting = true;
        if show_feedback {
            self.show_toast("Akış sunucusu başlatılıyor...", false, cx);
        } else {
            cx.notify();
        }

        let bridge = self.streaming_bridge.clone();
        let base_url = bridge.base_url().to_string();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { bridge.ensure_server_running_async().await })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.server_starting = false;
                match res {
                    Ok(Ok(health)) => {
                        let ver = health
                            .server_version
                            .clone()
                            .unwrap_or_else(|| "?".to_string());
                        app.server_health_checked_at = Some(Instant::now());
                        app.server_health = Some(health);
                        if show_feedback {
                            app.show_toast(format!("Akış sunucusu çevrimiçi (v{ver})"), false, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Ok(Err(err)) => {
                        let msg = err.to_string();
                        app.server_health_checked_at = Some(Instant::now());
                        app.server_health = Some(ServerHealth {
                            online: false,
                            base_url,
                            server_version: None,
                            advertised_base_url: None,
                            cache_size_bytes: None,
                            transcode_profiles: Vec::new(),
                            latency_ms: 0,
                            error: Some(msg.clone()),
                        });
                        if show_feedback {
                            app.show_toast(msg, true, cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Err(err) => {
                        if show_feedback {
                            app.show_toast(format!("Sunucu başlatma hatası: {err}"), true, cx);
                        } else {
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    // ========================================================================
    // NAVIGATION, GENRES & INSTANT SEARCH
    // ========================================================================

    fn reset_detail_sources_state(&mut self) {
        self.detail_sources_open = false;
        self.detail_sources_scroll.reset();
    }

    fn clear_top_search_focus(&mut self) {
        if self.active_input == ActiveInput::TopSearch {
            self.active_input = ActiveInput::None;
            self.input_select_all = false;
        }
    }

    /// Clears every `.occlude()` overlay and arms Search Hub typing cleanly whenever entering
    /// or returning to `Route::Search`.
    fn prepare_enter_search_route(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.creating_collection = false;
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.preview_meta = None;
        self.preview_summary = None;
        self.preview_loading = false;
        self.preview_is_random = false;
        self.person_drawer_open = false;
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.active_input = ActiveInput::TopSearch;
        self.input_select_all = false;
        if let Some(w) = window {
            w.focus(&self.focus_handle, cx);
        }
    }

    fn cancel_pending_playback_and_subtitle_tasks(&mut self) {
        self.play_gen = self.play_gen.wrapping_add(1);
        self.bump_trailer_gen();
        self.sub_search_gen = self.sub_search_gen.wrapping_add(1);
        self.sub_anchor_gen = self.sub_anchor_gen.wrapping_add(1);
        self.sub_anchor_sync_busy = false;
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        self.pending_arrow_seek_gen = self.pending_arrow_seek_gen.wrapping_add(1);
        self.pending_arrow_seek_delta = 0.0;
        self.pending_autoplay_streams = false;
        self.detail_play_preparing = false;
        self.player_recovery_open = false;
        self.player_zero_streams = false;
        self.sub_pending_auto_apply = false;
        self.clear_pending_playback_after_bootstrap();
    }

    fn clear_pending_playback_after_bootstrap(&mut self) {
        self.pending_playback_after_bootstrap = None;
        if let FirstRunBootstrapState::Running {
            blocks_playback, ..
        } = &mut self.bootstrap_state
        {
            *blocks_playback = false;
        }
    }

    fn maybe_refresh_stale_home(&mut self, cx: &mut Context<Self>) {
        if !self.home_loading && self.home_last_refreshed.elapsed() >= HOME_STALE_REFRESH_TTL {
            self.load_home_catalog(cx);
        }
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if matches!(route, Route::Search) {
            self.prepare_enter_search_route(None, cx);
        } else {
            self.open_dropdown = OpenDropdown::None;
            self.reset_detail_sources_state();
            self.creating_collection = false;
            self.close_hover_stage(cx);
            self.stop_preview_trailer(None, cx);
            self.preview_gen = self.preview_gen.wrapping_add(1);
            self.preview_meta = None;
            self.preview_summary = None;
            self.preview_loading = false;
            self.preview_is_random = false;
            self.clear_top_search_focus();
        }
        if self.route != route {
            self.clear_pending_playback_after_bootstrap();
            if matches!(self.route, Route::Detail { .. } | Route::Player) {
                self.cancel_pending_playback_and_subtitle_tasks();
            }
            self.disarm_hover_for_route();
            self.forward_history.clear();
            if !matches!(self.route, Route::Player) {
                self.history.push(self.route.clone());
                if self.history.len() > 20 {
                    self.history.remove(0);
                }
            }
            self.route = route.clone();
            if matches!(route, Route::Home) {
                self.maybe_refresh_stale_home(cx);
            }
            if matches!(route, Route::Discover) && self.discover_items.is_empty() {
                self.reload_discover_smart(true, cx);
                return;
            }
            if matches!(route, Route::Calendar) {
                self.refresh_calendar_schedule(false, cx);
            }
            if matches!(route, Route::Library) {
                self.prewarm_library_turkish(cx);
            }
            if matches!(route, Route::Addons) {
                if self.health_results.is_empty() {
                    self.refresh_server_health(cx);
                }
                if self.addons_catalog_bundle.fetched_at.is_none() && !self.addons_catalog_loading {
                    self.refresh_addon_catalog(false, cx);
                }
            }
            if matches!(route, Route::Settings) {
                self.refresh_local_ai_status_async(cx);
                self.refresh_portable_backup_stats(cx);
                if !self.demo_showcase {
                    self.refresh_runtime_health_async(cx);
                }
                if self.settings_tab == SettingsTab::BackupSystem || self.disk_cache_stats.is_none()
                {
                    self.refresh_disk_cache_stats(cx);
                }
            }
        }
        cx.notify();
    }

    pub fn toggle_dropdown(&mut self, which: OpenDropdown, cx: &mut Context<Self>) {
        if self.open_dropdown == which {
            self.close_dropdown(cx);
        } else {
            self.dismiss_hover_stage_if_unpinned(cx);
            self.open_dropdown = which;
            cx.notify();
        }
    }

    pub fn close_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.open_dropdown != OpenDropdown::None {
            if self.open_dropdown == OpenDropdown::StremioEmailModal
                && matches!(
                    self.active_input,
                    ActiveInput::LoginEmail | ActiveInput::LoginPassword
                )
            {
                self.active_input = ActiveInput::None;
                self.input_select_all = false;
            }
            if self.open_dropdown == OpenDropdown::LibraryCollection {
                self.creating_collection = false;
                if self.active_input == ActiveInput::NewCollection {
                    self.active_input = ActiveInput::None;
                    self.input_select_all = false;
                }
            }
            if self.open_dropdown == OpenDropdown::DiscoverTheme
                && self.active_input == ActiveInput::DiscoverTopic
            {
                self.active_input = ActiveInput::None;
                self.input_select_all = false;
            }
            self.open_dropdown = OpenDropdown::None;
            cx.notify();
        }
    }

    pub fn open_stremio_email_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_dropdown = OpenDropdown::StremioEmailModal;
        self.active_input = ActiveInput::LoginEmail;
        self.input_select_all = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn find_summary_by_id(&self, id: &str) -> Option<MetaSummary> {
        if let Some(found) = self.discover_items.iter().find(|m| m.id == id) {
            return Some(found.clone());
        }
        if let Some(found) = self.search_results.iter().find(|m| m.id == id) {
            return Some(found.clone());
        }
        if let Some(found) = self.home_genre_items.iter().find(|m| m.id == id) {
            return Some(found.clone());
        }
        for slide in &self.home_bundle.hero_slides {
            if slide.id == id {
                return Some(slide.to_summary());
            }
        }
        if let Some(ref hero) = self.home_bundle.hero {
            if hero.id == id {
                return Some(hero.to_summary());
            }
        }
        let all_home = self
            .home_bundle
            .trending_movies
            .iter()
            .chain(self.home_bundle.popular_series.iter())
            .chain(self.home_bundle.top_rated_movies.iter())
            .chain(self.home_bundle.top_rated_series.iter())
            .chain(self.home_bundle.new_releases_movies.iter())
            .chain(self.home_bundle.new_releases_series.iter())
            .chain(self.home_bundle.scifi_thriller.iter())
            .chain(self.home_bundle.action_adventure.iter())
            .chain(self.home_bundle.crime_drama.iter())
            .chain(self.home_bundle.animation_picks.iter());
        for item in all_home {
            if item.id == id {
                return Some(item.clone());
            }
        }
        if let Some(entry) = self.library.get(id) {
            return Some(MetaSummary {
                id: entry.id.clone(),
                media_type: entry.media_type.clone(),
                name: entry.title.clone(),
                poster: entry.poster.clone(),
                background: entry.background.clone(),
                logo: None,
                description: None,
                release_info: entry.year.clone(),
                imdb_rating: entry.imdb_rating.clone(),
                genres: Vec::new(),
                runtime: None,
            });
        }
        None
    }

    pub fn open_quick_preview(&mut self, media_type: String, id: String, cx: &mut Context<Self>) {
        self.open_quick_preview_internal(media_type, id, false, PreviewTab::Episodes, cx);
    }

    pub fn open_quick_preview_with_tab(
        &mut self,
        media_type: String,
        id: String,
        tab: PreviewTab,
        cx: &mut Context<Self>,
    ) {
        self.open_quick_preview_internal(media_type, id, false, tab, cx);
    }

    fn open_quick_preview_internal(
        &mut self,
        media_type: String,
        id: String,
        is_random: bool,
        tab: PreviewTab,
        cx: &mut Context<Self>,
    ) {
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.creating_collection = false;
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        self.preview_is_random = is_random;
        self.preview_tab = tab;
        self.preview_drawer_scroll.reset();
        self.preview_summary = self.find_summary_by_id(&id).or_else(|| {
            Some(MetaSummary {
                id: id.clone(),
                media_type: media_type.clone(),
                name: "Yükleniyor...".to_string(),
                poster: metahub_poster_url(&id),
                background: metahub_background_url(&id),
                logo: None,
                description: None,
                release_info: None,
                imdb_rating: None,
                genres: Vec::new(),
                runtime: None,
            })
        });

        if let Some(desc) = self
            .preview_summary
            .as_ref()
            .and_then(|s| s.description.clone())
        {
            self.ensure_turkish_translations(vec![desc], cx);
        }
        self.fetch_reviews_for_id(id.clone(), cx);

        let pick_initial_season = |detail: &MetaDetail, lib: &LibraryStore| -> u32 {
            if let Some(saved_s) = lib.get(&detail.id).and_then(|e| e.last_season) {
                if detail.seasons.contains(&saved_s) {
                    return saved_s;
                }
            }
            detail
                .seasons
                .iter()
                .copied()
                .find(|&s| s > 0)
                .or_else(|| detail.seasons.first().copied())
                .unwrap_or(1)
        };

        // ~0ms instant hit from in-memory / disk CatalogCache when already hydrated;
        // if stale (series > 2h, movie > 24h), keep cached UI instant while refreshing in background!
        let mut stale_refresh = false;
        if let Some(cached) = StremioClient::cached_meta_detail(&media_type, &id) {
            self.preview_gen = self.preview_gen.wrapping_add(1);
            let initial_season = pick_initial_season(&cached, &self.library);
            self.preview_season = initial_season;
            self.preview_summary = Some(cached.to_summary());
            self.queue_detail_translations(&cached, initial_season, cx);
            self.preview_meta = Some(cached);
            self.preview_loading = false;
            cx.notify();
            if !StremioClient::is_meta_detail_stale(&media_type, &id) {
                return;
            }
            stale_refresh = true;
        }

        let gen = if stale_refresh {
            self.preview_gen
        } else {
            self.preview_gen = self.preview_gen.wrapping_add(1);
            self.preview_meta = None;
            self.preview_loading = true;
            self.preview_season = 1;
            cx.notify();
            self.preview_gen
        };

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_meta_detail_fast(&media_type, &id).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.preview_gen != gen {
                    return;
                }
                app.preview_loading = false;
                if let Ok(Ok(detail)) = res {
                    let initial_season = if let Some(saved_s) =
                        app.library.get(&detail.id).and_then(|e| e.last_season)
                    {
                        if detail.seasons.contains(&saved_s) {
                            saved_s
                        } else {
                            detail
                                .seasons
                                .iter()
                                .copied()
                                .find(|&s| s > 0)
                                .or_else(|| detail.seasons.first().copied())
                                .unwrap_or(1)
                        }
                    } else {
                        detail
                            .seasons
                            .iter()
                            .copied()
                            .find(|&s| s > 0)
                            .or_else(|| detail.seasons.first().copied())
                            .unwrap_or(1)
                    };
                    app.preview_season = initial_season;
                    app.preview_summary = Some(detail.to_summary());
                    app.queue_detail_translations(&detail, initial_season, cx);
                    app.fetch_reviews_for_id(detail.id.clone(), cx);
                    app.preview_meta = Some(detail);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_random_preview(&mut self, cx: &mut Context<Self>) {
        self.ensure_view_caches();
        self.discover_random_seed = self.discover_random_seed.wrapping_add(1);
        let mut exclude = self.library.completed_id_set();
        if let Some(ref cur) = self.discover_random_pick {
            exclude.insert(cur.id.clone());
        }
        if let Some(ref cur) = self.preview_meta {
            exclude.insert(cur.id.clone());
        } else if let Some(ref cur) = self.preview_summary {
            exclude.insert(cur.id.clone());
        }
        let pool: Vec<MetaSummary> = if !self.cached_discover_filtered.is_empty() {
            self.cached_discover_filtered.clone()
        } else if !self.discover_items.is_empty() {
            self.discover_items.clone()
        } else {
            let mut combined = self.home_bundle.trending_movies.clone();
            combined.extend(self.home_bundle.popular_series.clone());
            combined.extend(self.home_bundle.top_rated_movies.clone());
            combined.extend(self.home_bundle.top_rated_series.clone());
            combined
        };
        if let Some(pick) = pick_random_recommendation(&pool, &exclude, self.discover_random_seed) {
            self.discover_random_pick = Some(pick.clone());
            self.open_quick_preview_internal(
                pick.media_type,
                pick.id,
                true,
                PreviewTab::Episodes,
                cx,
            );
        } else {
            self.show_toast("Öneri için katalog yükleniyor...", false, cx);
        }
    }

    pub fn close_quick_preview(&mut self, cx: &mut Context<Self>) {
        let was_open = self.preview_meta.is_some()
            || self.preview_summary.is_some()
            || self.preview_loading;
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.preview_meta = None;
        self.preview_summary = None;
        self.preview_loading = false;
        self.preview_is_random = false;
        if self
            .active_preview_key
            .as_deref()
            .map(|k| k.starts_with("drawer:"))
            .unwrap_or(false)
        {
            self.stop_preview_trailer(None, cx);
        } else if was_open {
            cx.notify();
        }
    }

    pub fn select_preview_season(&mut self, season: u32, cx: &mut Context<Self>) {
        self.preview_season = season;
        if let Some(detail) = self.preview_meta.clone() {
            self.queue_detail_translations(&detail, season, cx);
        }
        cx.notify();
    }

    /// Opens the full Movie/Series Detail page cleanly pre-selected to a specific season & episode
    /// (Detail-First navigation: NEVER auto-plays blindly!).
    pub fn open_detail_at_episode(
        &mut self,
        meta: MetaDetail,
        ep: EpisodeInfo,
        cx: &mut Context<Self>,
    ) {
        self.close_quick_preview(cx);
        self.close_hover_stage(cx);
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.clear_top_search_focus();
        if !matches!(self.route, Route::Detail { .. } | Route::Player) {
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
        } else {
            self.forward_history.clear();
        }
        self.disarm_hover_for_route();
        self.route = Route::Detail {
            media_type: meta.media_type.clone(),
            id: meta.id.clone(),
        };
        self.detail_gen = self.detail_gen.wrapping_add(1);
        self.detail_scroll.reset();
        self.selected_season = ep.season;
        self.selected_episode = Some((ep.season, ep.episode));
        self.selected_video_id = Some(ep.id);
        self.stream_report = AddonStreamFetchReport::default();
        self.stream_rank = StreamRankResult::default();
        self.stream_data_version = self.stream_data_version.wrapping_add(1);
        self.stream_filter = StreamFilterOptions::default();
        self.pending_autoplay_streams = false;
        self.detail_loading = false;
        self.detail_error = None;
        self.queue_detail_translations(&meta, ep.season, cx);
        self.fetch_reviews_for_id(meta.id.clone(), cx);
        self.fetch_detail_similar_titles(&meta, cx);
        self.detail_meta = Some(meta);
        self.reload_streams(cx);
    }

    pub fn can_go_back(&self) -> bool {
        !self.history.is_empty() || !matches!(self.route, Route::Home | Route::Player)
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward_history.is_empty()
    }

    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some(prev) = step_route_back(&self.route, &mut self.history, &mut self.forward_history)
        else {
            return;
        };
        self.cancel_pending_playback_and_subtitle_tasks();
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.creating_collection = false;
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        self.disarm_hover_for_route();
        self.apply_history_target_route(prev, cx);
    }

    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let Some(next) =
            step_route_forward(&self.route, &mut self.history, &mut self.forward_history)
        else {
            return;
        };
        self.cancel_pending_playback_and_subtitle_tasks();
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.creating_collection = false;
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        self.disarm_hover_for_route();
        self.apply_history_target_route(next, cx);
    }

    fn apply_history_target_route(&mut self, target: Route, cx: &mut Context<Self>) {
        self.route = target.clone();
        if matches!(target, Route::Search) {
            self.prepare_enter_search_route(None, cx);
            cx.notify();
            return;
        }
        self.clear_top_search_focus();
        match target {
            Route::Home => {
                self.maybe_refresh_stale_home(cx);
            }
            Route::Detail { media_type, id } => {
                let already_loaded = self
                    .detail_meta
                    .as_ref()
                    .map(|m| m.id == id && m.media_type == media_type)
                    .unwrap_or(false);
                if !already_loaded {
                    self.open_detail_internal(media_type, id, false, false, None, cx);
                    return;
                }
            }
            Route::Discover if self.discover_items.is_empty() => {
                self.reload_discover_smart(true, cx);
                return;
            }
            Route::Calendar => {
                self.refresh_calendar_schedule(false, cx);
            }
            Route::Library => {
                self.prewarm_library_turkish(cx);
            }
            Route::Addons if self.health_results.is_empty() => {
                self.refresh_server_health(cx);
            }
            Route::Settings => {
                self.refresh_local_ai_status_async(cx);
                self.refresh_portable_backup_stats(cx);
                if !self.demo_showcase {
                    self.refresh_runtime_health_async(cx);
                }
                if self.settings_tab == SettingsTab::BackupSystem || self.disk_cache_stats.is_none()
                {
                    self.refresh_disk_cache_stats(cx);
                }
            }
            _ => {}
        }
        cx.notify();
    }

    // ========================================================================
    // RELEASE CALENDAR (`Route::Calendar`), PERSON FILMOGRAPHY DRAWER,
    // LOCAL TASTE ENGINE, FRESH-PC LIBMPV GUIDE & GITHUB RELEASE UPDATER
    // ========================================================================

    pub fn refresh_calendar_schedule(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if self.demo_showcase || (self.calendar_loading && !force_refresh) {
            return;
        }
        self.calendar_gen = self.calendar_gen.wrapping_add(1);
        let gen = self.calendar_gen;
        self.calendar_loading = true;
        cx.notify();

        let client = self.client.clone();
        let library = self.library.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    hydrate_calendar_schedule(&client, &library, force_refresh).await
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.calendar_gen != gen {
                    return;
                }
                app.calendar_loading = false;
                if let Ok(schedule) = res {
                    let mut overviews: Vec<String> = Vec::new();
                    for ep in schedule
                        .recent_7d
                        .iter()
                        .chain(schedule.upcoming_60d.iter())
                        .chain(schedule.catchup_30d.iter())
                    {
                        if overviews.len() >= 36 {
                            break;
                        }
                        if let Some(ref ov) = ep.overview {
                            if !ov.trim().is_empty() {
                                overviews.push(ov.clone());
                            }
                        }
                    }
                    app.calendar_schedule = Some(schedule);
                    if !overviews.is_empty() {
                        app.ensure_turkish_translations(overviews, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_calendar_hide_watched(&mut self, cx: &mut Context<Self>) {
        self.calendar_hide_watched = !self.calendar_hide_watched;
        cx.notify();
    }

    pub fn select_calendar_day(
        &mut self,
        day: Option<chrono::NaiveDate>,
        cx: &mut Context<Self>,
    ) {
        self.calendar_selected_day = day;
        cx.notify();
    }

    pub fn calendar_unwatched_recent_count(&self) -> usize {
        self.calendar_schedule
            .as_ref()
            .map(|s| s.unwatched_recent_count)
            .unwrap_or(0)
    }

    /// Opens Detail focused directly on a specific Calendar episode (without auto-playing).
    pub fn open_calendar_episode(
        &mut self,
        item: &MetaSummary,
        season: u32,
        episode: u32,
        ep_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let resolved_ep_id = ep_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{}:{season}:{episode}", item.id));
        self.open_detail_internal(
            item.media_type.clone(),
            item.id.clone(),
            false,
            true,
            Some((season, episode, resolved_ep_id)),
            cx,
        );
    }

    pub fn open_calendar_series_detail(
        &mut self,
        item: &CalendarEpisodeItem,
        cx: &mut Context<Self>,
    ) {
        let ep_id = if item.ep_id.trim().is_empty() {
            format!("{}:{}:{}", item.series_id, item.season, item.episode)
        } else {
            item.ep_id.clone()
        };
        self.open_detail_internal(
            "series".to_string(),
            item.series_id.clone(),
            false,
            true,
            Some((item.season, item.episode, ep_id)),
            cx,
        );
    }

    pub fn play_calendar_episode(
        &mut self,
        item: &CalendarEpisodeItem,
        cx: &mut Context<Self>,
    ) {
        if !self.libmpv_available {
            self.request_libmpv_bootstrap_for_playback(
                PendingPlaybackAction::PlayMetaSmart {
                    media_type: "series".to_string(),
                    id: item.series_id.clone(),
                },
                cx,
            );
            return;
        }
        let already_loaded = self
            .detail_meta
            .as_ref()
            .map(|m| m.id == item.series_id && m.media_type.eq_ignore_ascii_case("series"))
            .unwrap_or(false);
        if already_loaded {
            self.play_episode_smart(item.season, item.episode, item.ep_id.clone(), cx);
            return;
        }
        self.open_detail_internal(
            "series".to_string(),
            item.series_id.clone(),
            true,
            true,
            Some((item.season, item.episode, item.ep_id.clone())),
            cx,
        );
    }

    pub fn open_person_drawer(&mut self, name: String, cx: &mut Context<Self>) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.open_dropdown = OpenDropdown::None;
        self.dismiss_hover_stage_if_unpinned(cx);
        self.person_drawer_gen = self.person_drawer_gen.wrapping_add(1);
        let gen = self.person_drawer_gen;
        self.person_drawer_open = true;
        self.person_drawer_query = trimmed.clone();
        self.person_drawer_filter = PersonCreditsFilter::All;
        self.person_drawer_bio_expanded = false;
        self.person_drawer_error = None;
        self.person_drawer_scroll.reset();

        if let Some(cached) = get_cached_person_filmography(&trimmed) {
            if let Some(ref bio) = cached.bio {
                if !bio.trim().is_empty() {
                    self.ensure_turkish_translations(vec![bio.clone()], cx);
                }
            }
            self.person_drawer_profile = Some(cached);
            self.person_drawer_loading = false;
            cx.notify();
            return;
        }

        self.person_drawer_profile = None;
        self.person_drawer_loading = true;
        cx.notify();

        let query = trimmed;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { fetch_person_filmography(&query).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.person_drawer_gen != gen || !app.person_drawer_open {
                    return;
                }
                app.person_drawer_loading = false;
                match res {
                    Ok(Ok(profile)) => {
                        if let Some(ref bio) = profile.bio {
                            if !bio.trim().is_empty() {
                                app.ensure_turkish_translations(vec![bio.clone()], cx);
                            }
                        }
                        app.person_drawer_profile = Some(profile);
                        app.person_drawer_error = None;
                    }
                    Ok(Err(err)) => {
                        app.person_drawer_error = Some(err.to_string());
                    }
                    Err(err) => {
                        app.person_drawer_error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn close_person_drawer(&mut self, cx: &mut Context<Self>) {
        self.person_drawer_gen = self.person_drawer_gen.wrapping_add(1);
        if self.person_drawer_open || self.person_drawer_loading {
            self.person_drawer_open = false;
            self.person_drawer_loading = false;
            cx.notify();
        }
    }

    pub fn set_person_drawer_filter(
        &mut self,
        filter: PersonCreditsFilter,
        cx: &mut Context<Self>,
    ) {
        if self.person_drawer_filter != filter {
            self.person_drawer_filter = filter;
            self.person_drawer_scroll.reset();
            cx.notify();
        }
    }

    pub fn toggle_person_bio_expanded(&mut self, cx: &mut Context<Self>) {
        self.person_drawer_bio_expanded = !self.person_drawer_bio_expanded;
        cx.notify();
    }

    pub fn open_detail_from_person_credit(
        &mut self,
        credit: &PersonCredit,
        cx: &mut Context<Self>,
    ) {
        self.close_person_drawer(cx);
        if matches!(self.route, Route::Player) {
            self.exit_player_to_previous(None, true, cx);
        }
        self.open_detail(credit.media_type.clone(), credit.id.clone(), cx);
    }

    pub fn refresh_taste_recommendations(&mut self, cx: &mut Context<Self>) {
        let Some(profile) =
            compute_taste_profile_with_dismissed(&self.library, &self.config.dismissed_ids)
        else {
            let had_any = self.taste_profile.is_some()
                || !self.taste_recs.is_empty()
                || self.taste_recs_loading
                || self.taste_recs_sig.is_some();
            self.taste_gen = self.taste_gen.wrapping_add(1);
            self.taste_profile = None;
            self.taste_recs.clear();
            self.taste_recs_loading = false;
            self.taste_recs_sig = None;
            if had_any {
                cx.notify();
            }
            return;
        };

        let sig = profile.signature_hash;
        if self.taste_recs_sig == Some(sig)
            && (!self.taste_recs.is_empty() || self.taste_recs_loading)
        {
            self.taste_profile = Some(profile);
            return;
        }

        let top_genres = profile.top_genres.clone();
        let preferred_era = profile.preferred_era;
        let media_type = profile.media_type.clone();
        let watched_ids = profile.watched_ids.clone();

        self.taste_profile = Some(profile);
        self.taste_recs_sig = Some(sig);
        self.taste_recs_loading = true;
        self.taste_gen = self.taste_gen.wrapping_add(1);
        let gen = self.taste_gen;
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    fetch_personalized_recommendations(
                        &top_genres,
                        preferred_era,
                        &media_type,
                        &watched_ids,
                        24,
                    )
                    .await
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.taste_gen != gen || app.taste_recs_sig != Some(sig) {
                    return;
                }
                app.taste_recs_loading = false;
                if let Ok(Ok(recs)) = res {
                    let filtered = filter_out_dismissed(recs, &app.config.dismissed_ids);
                    let prewarm = filtered.clone();
                    app.taste_recs = filtered;
                    app.prewarm_turkish_for_summaries(&prewarm, 14, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn refresh_libmpv_status(&mut self, cx: &mut Context<Self>) {
        let found = discover_libmpv_path();
        self.libmpv_path = found.as_ref().map(|p| p.display().to_string());
        self.libmpv_available = self.libmpv_path.is_some();
        self.mpv_state.dll_path = self.libmpv_path.clone();
        self.runtime_health.libmpv_ready = self.libmpv_available;
        self.runtime_health.libmpv_path = found;
        if self.libmpv_available {
            self.libmpv_guide_open = false;
            self.refresh_runtime_health_async(cx);
            if self.pending_playback_after_bootstrap.is_some() {
                self.dispatch_pending_playback_after_bootstrap(cx);
            } else {
                self.show_toast("libmpv-2.dll bulundu — video motoru hazır", false, cx);
            }
        } else {
            self.show_toast(
                "libmpv-2.dll henüz bulunamadı — dosyayı uygulama klasörüne kopyalayın",
                true,
                cx,
            );
        }
    }

    pub fn close_libmpv_guide(&mut self, cx: &mut Context<Self>) {
        if self.libmpv_guide_open {
            self.libmpv_guide_open = false;
            cx.notify();
        }
    }

    pub fn open_libmpv_download_page(&mut self, cx: &mut Context<Self>) {
        open_url_in_browser(LIBMPV_DOWNLOAD_URL);
        self.show_toast("libmpv indirme sayfası tarayıcıda açılıyor...", false, cx);
    }

    pub fn open_app_install_dir(&mut self, cx: &mut Context<Self>) {
        let Some(dir) = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
        else {
            self.show_toast("Uygulama klasörü tespit edilemedi", true, cx);
            return;
        };

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("explorer.exe")
                .arg(&dir)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
        }
        self.show_toast("Uygulama klasörü açılıyor...", false, cx);
    }

    // ========================================================================
    // ZERO-TOUCH FIRST-RUN RUNTIME BOOTSTRAP & PLAY-CLICK AUTO-RESUME (v0.6.0)
    // ========================================================================

    fn apply_runtime_health_snapshot(&mut self, health: RuntimeHealthSnapshot) {
        self.libmpv_available = health.libmpv_ready;
        self.libmpv_path = health.libmpv_path.as_ref().map(|p| p.display().to_string());
        self.mpv_state.dll_path = self.libmpv_path.clone();
        self.ffmpeg_available = health.ffmpeg_ready;
        if self.libmpv_available {
            self.libmpv_guide_open = false;
        }
        self.runtime_health = health;
    }

    fn schedule_first_run_bootstrap(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase || is_smoke_test_process() {
            return;
        }
        self.bootstrap_state = FirstRunBootstrapState::Probing;
        let installed_snapshot = self.session.addons.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let probe = crate::tokio_handle()
                .spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    tokio::task::spawn_blocking(move || {
                        let health = probe_runtime_health(&installed_snapshot);
                        let proto = inspect_stremio_protocol();
                        let shortcuts = inspect_shortcuts_status();
                        (health, proto, shortcuts)
                    })
                    .await
                })
                .await;

            let Ok(Ok((health, proto, shortcuts))) = probe else {
                let _ = this.update(cx, |app, cx| {
                    if matches!(app.bootstrap_state, FirstRunBootstrapState::Probing) {
                        app.bootstrap_state = FirstRunBootstrapState::Idle;
                        cx.notify();
                    }
                });
                return;
            };

            let _ = this.update(cx, |app, cx| {
                if app.demo_showcase {
                    return;
                }
                let missing = health.missing_core_runtimes();
                app.apply_runtime_health_snapshot(health);
                app.protocol_status = proto;
                app.shortcut_status = shortcuts;

                if !app.config.first_run_completed {
                    app.config.first_run_completed = true;
                    app.persist_config_async();
                    app.refresh_starter_addon_manifests_background(cx);
                }

                if app.config.auto_bootstrap_runtimes {
                    if matches!(app.bootstrap_state, FirstRunBootstrapState::Running { .. }) {
                        // A user-triggered Play bootstrap already started before 1200ms elapsed; leave it intact!
                        cx.notify();
                    } else if missing.is_empty() {
                        app.bootstrap_state = FirstRunBootstrapState::Ready;
                        cx.notify();
                    } else {
                        app.start_runtime_bootstrap_sequence(missing, false, None, true, cx);
                    }
                } else {
                    if matches!(app.bootstrap_state, FirstRunBootstrapState::Probing) {
                        app.bootstrap_state = if missing.is_empty() {
                            FirstRunBootstrapState::Ready
                        } else {
                            FirstRunBootstrapState::Idle
                        };
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Lazily refreshes installed Starter Pack addon manifests in parallel (`join_all`) on first
    /// launch so catalog-providing addons (TMDB, Streaming Catalogs, Anime Kitsu) populate Discover
    /// immediately without blocking startup or overwriting user-configured URLs.
    fn refresh_starter_addon_manifests_background(&self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            return;
        }
        let norm_url = |raw: &str| -> String {
            crate::api::stremio::normalize_manifest_url(raw)
                .unwrap_or_else(|| raw.trim().to_string())
                .trim_end_matches('/')
                .to_ascii_lowercase()
        };
        let starter_urls: HashSet<String> = curated_featured_addons()
            .into_iter()
            .filter(|e| e.starter_pack)
            .map(|e| norm_url(&e.transport_url))
            .collect();

        let targets: Vec<String> = self
            .session
            .addons
            .iter()
            .filter(|a| starter_urls.contains(&norm_url(&a.transport_url)))
            .map(|a| a.transport_url.clone())
            .collect();
        if targets.is_empty() {
            return;
        }

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let fetched = crate::tokio_handle()
                .spawn(async move {
                    let futs = targets.into_iter().map(|url| {
                        let c = client.clone();
                        async move {
                            let manifest = c.fetch_addon_manifest(&url).await.ok()?;
                            Some((url, manifest))
                        }
                    });
                    futures::future::join_all(futs).await
                })
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |app, cx| {
                let norm = |raw: &str| -> String {
                    crate::api::stremio::normalize_manifest_url(raw)
                        .unwrap_or_else(|| raw.trim().to_string())
                        .trim_end_matches('/')
                        .to_ascii_lowercase()
                };
                let mut updated = 0usize;
                for item in fetched.into_iter().flatten() {
                    let (orig_url, mut refreshed) = item;
                    let orig_key = norm(&orig_url);
                    if let Some(existing) = app
                        .session
                        .addons
                        .iter()
                        .find(|a| norm(&a.transport_url) == orig_key)
                    {
                        refreshed.enabled = existing.enabled;
                        app.upsert_addon_dedup_id_and_url(refreshed);
                        updated += 1;
                    }
                }
                if updated > 0 {
                    app.persist_session_async();
                    app.invalidate_next_episode_prefetch();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn refresh_runtime_health_async(&mut self, cx: &mut Context<Self>) {
        let installed_snapshot = self.session.addons.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || {
                    let health = probe_runtime_health(&installed_snapshot);
                    let proto = inspect_stremio_protocol();
                    let shortcuts = inspect_shortcuts_status();
                    (health, proto, shortcuts)
                })
                .await;

            if let Ok((health, proto, shortcuts)) = res {
                let _ = this.update(cx, |app, cx| {
                    let all_ready = health.all_ready();
                    app.apply_runtime_health_snapshot(health);
                    app.protocol_status = proto;
                    app.shortcut_status = shortcuts;
                    if all_ready
                        && matches!(
                            app.bootstrap_state,
                            FirstRunBootstrapState::Idle
                                | FirstRunBootstrapState::Probing
                                | FirstRunBootstrapState::Failed { .. }
                        )
                    {
                        app.bootstrap_state = FirstRunBootstrapState::Ready;
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn bootstrap_all_missing_runtimes(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.show_toast("Demo modunda bileşen indirilmez", false, cx);
            return;
        }
        if matches!(self.bootstrap_state, FirstRunBootstrapState::Running { .. }) {
            self.show_toast("Bileşen kurulumu zaten devam ediyor", false, cx);
            return;
        }

        let installed_snapshot = self.session.addons.clone();
        self.bootstrap_state = FirstRunBootstrapState::Probing;
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let probe = crate::tokio_handle()
                .spawn_blocking(move || probe_runtime_health(&installed_snapshot))
                .await;

            let _ = this.update(cx, |app, cx| match probe {
                Ok(health) => {
                    let missing = health.missing_core_runtimes();
                    app.apply_runtime_health_snapshot(health);
                    if missing.is_empty() {
                        app.bootstrap_state = FirstRunBootstrapState::Ready;
                        app.show_toast("AetherPlayer motorları hazır", false, cx);
                    } else {
                        app.start_runtime_bootstrap_sequence(missing, false, None, true, cx);
                    }
                }
                Err(err) => {
                    app.bootstrap_state = FirstRunBootstrapState::Idle;
                    app.show_toast(format!("Sistem taraması başarısız: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    pub fn bootstrap_single_runtime(
        &mut self,
        component: RuntimeComponent,
        blocks_playback: bool,
        cx: &mut Context<Self>,
    ) {
        self.bootstrap_single_runtime_with_label(component, blocks_playback, None, cx);
    }

    fn bootstrap_single_runtime_with_label(
        &mut self,
        component: RuntimeComponent,
        blocks_playback: bool,
        initial_label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.demo_showcase {
            self.show_toast("Demo modunda bileşen indirilmez", false, cx);
            return;
        }
        if component == RuntimeComponent::StarterAddons {
            self.install_starter_addon_pack(cx);
            return;
        }
        if promote_running_bootstrap_for_component(
            &mut self.bootstrap_state,
            component,
            initial_label.as_deref(),
        ) {
            if !blocks_playback {
                // Keep existing running task without disturbing its blocking flag.
                if let FirstRunBootstrapState::Running {
                    blocks_playback: bp,
                    ..
                } = &mut self.bootstrap_state
                {
                    *bp = self.pending_playback_after_bootstrap.is_some();
                }
            }
            cx.notify();
            return;
        }
        self.start_runtime_bootstrap_sequence(
            vec![component],
            blocks_playback,
            initial_label,
            true,
            cx,
        );
    }

    fn start_runtime_bootstrap_sequence(
        &mut self,
        components: Vec<RuntimeComponent>,
        blocks_playback: bool,
        initial_label_override: Option<String>,
        announce_completion_toast: bool,
        cx: &mut Context<Self>,
    ) {
        let queue: Vec<RuntimeComponent> = components
            .into_iter()
            .filter(|c| *c != RuntimeComponent::StarterAddons)
            .collect();
        if queue.is_empty() {
            self.bootstrap_state = FirstRunBootstrapState::Ready;
            cx.notify();
            return;
        }

        if let Some(prev) = self.bootstrap_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.bootstrap_gen = self.bootstrap_gen.wrapping_add(1);
        let gen = self.bootstrap_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        let first_comp = queue[0];
        let total_steps = queue.len().min(u8::MAX as usize) as u8;
        let first_label = initial_label_override
            .clone()
            .unwrap_or_else(|| format!("{} hazırlanıyor...", first_comp.label_tr()));
        let progress = Arc::new(BootstrapProgress::with_label(first_label.clone()));

        self.bootstrap_cancel = Some(cancel.clone());
        self.bootstrap_progress = Some(progress.clone());
        self.bootstrap_state = FirstRunBootstrapState::Running {
            active: first_comp,
            completed_steps: 0,
            total_steps,
            percent: 0,
            label: first_label,
            blocks_playback,
        };
        cx.notify();

        let cancel_worker = cancel.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut last_completed_component: Option<RuntimeComponent> = None;

            for (step_idx, comp) in queue.into_iter().enumerate() {
                if cancel_worker.load(Ordering::Relaxed) {
                    return;
                }

                let step_label = if step_idx == 0 {
                    initial_label_override
                        .clone()
                        .unwrap_or_else(|| format!("{} hazırlanıyor...", comp.label_tr()))
                } else {
                    format!("{} hazırlanıyor...", comp.label_tr())
                };
                progress.downloaded_bytes.store(0, Ordering::Relaxed);
                progress.total_bytes.store(0, Ordering::Relaxed);
                progress.percent.store(0, Ordering::Relaxed);
                progress.set_label(step_label.clone());

                let still_current = this
                    .update(cx, |app, cx| {
                        if app.bootstrap_gen != gen {
                            return false;
                        }
                        let cur_blocking = match &app.bootstrap_state {
                            FirstRunBootstrapState::Running {
                                blocks_playback: bp,
                                ..
                            } => *bp,
                            _ => blocks_playback,
                        };
                        app.bootstrap_state = FirstRunBootstrapState::Running {
                            active: comp,
                            completed_steps: step_idx as u8,
                            total_steps,
                            percent: 0,
                            label: step_label.clone(),
                            blocks_playback: cur_blocking,
                        };
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }

                let step_progress = progress.clone();
                let step_cancel = cancel_worker.clone();
                let worker = crate::tokio_handle().spawn(async move {
                    bootstrap_component(comp, step_progress, step_cancel).await
                });

                // Poll atomic download progress every 150ms until the active component finishes.
                while !worker.is_finished() {
                    let _ = crate::tokio_handle()
                        .spawn(async {
                            tokio::time::sleep(Duration::from_millis(150)).await;
                        })
                        .await;
                    let keep_polling = this
                        .update(cx, |app, cx| {
                            if app.bootstrap_gen != gen {
                                return false;
                            }
                            let pct = progress.percent_u8();
                            let lbl = progress.label_text();
                            if let FirstRunBootstrapState::Running {
                                active,
                                completed_steps,
                                total_steps: tot,
                                percent,
                                label,
                                ..
                            } = &mut app.bootstrap_state
                            {
                                *active = comp;
                                *completed_steps = step_idx as u8;
                                *tot = total_steps;
                                *percent = pct;
                                if !lbl.is_empty() {
                                    *label = lbl;
                                }
                            }
                            cx.notify();
                            true
                        })
                        .unwrap_or(false);
                    if !keep_polling {
                        return;
                    }
                }

                let step_res = worker.await;
                if cancel_worker.load(Ordering::Relaxed) {
                    return;
                }

                match step_res {
                    Ok(Ok(_installed_path)) => {
                        last_completed_component = Some(comp);
                        let addons_snapshot = this
                            .update(cx, |app, _| {
                                (app.bootstrap_gen == gen).then(|| app.session.addons.clone())
                            })
                            .ok()
                            .flatten();
                        let Some(addons_snapshot) = addons_snapshot else {
                            return;
                        };
                        let fresh_health = crate::tokio_handle()
                            .spawn_blocking(move || probe_runtime_health(&addons_snapshot))
                            .await
                            .ok();

                        let continue_seq = this
                            .update(cx, |app, cx| {
                                if app.bootstrap_gen != gen {
                                    return false;
                                }
                                if let Some(health) = fresh_health {
                                    app.apply_runtime_health_snapshot(health);
                                }
                                if comp == RuntimeComponent::Libmpv && app.libmpv_available {
                                    if app.pending_playback_after_bootstrap.is_some() {
                                        if let FirstRunBootstrapState::Running {
                                            blocks_playback: bp,
                                            ..
                                        } = &mut app.bootstrap_state
                                        {
                                            *bp = false;
                                        }
                                        app.dispatch_pending_playback_after_bootstrap(cx);
                                    }
                                } else if comp == RuntimeComponent::StreamingServer
                                    && app.runtime_health.server_binary_ready
                                {
                                    app.server_starting = false;
                                    app.last_server_bootstrap_ok_at = Some(Instant::now());
                                    if matches!(
                                        app.pending_playback_after_bootstrap,
                                        Some(PendingPlaybackAction::PlayRankedStream { .. })
                                    ) {
                                        if let FirstRunBootstrapState::Running {
                                            blocks_playback: bp,
                                            ..
                                        } = &mut app.bootstrap_state
                                        {
                                            *bp = false;
                                        }
                                        app.dispatch_pending_playback_after_bootstrap(cx);
                                    } else if !app
                                        .server_health
                                        .as_ref()
                                        .is_some_and(|h| h.online)
                                    {
                                        app.ensure_streaming_server_ready(cx);
                                    }
                                } else if comp == RuntimeComponent::Ffmpeg && app.ffmpeg_available {
                                    if app.sub_status_msg.as_deref()
                                        == Some("FFmpeg otomatik hazırlanıyor...")
                                    {
                                        app.sub_status_msg = Some(
                                            "FFmpeg hazır — tekrar deneyebilirsiniz".to_string(),
                                        );
                                    }
                                }
                                cx.notify();
                                app.bootstrap_gen == gen
                            })
                            .unwrap_or(false);
                        if !continue_seq {
                            return;
                        }
                    }
                    Ok(Err(err)) => {
                        let msg = err.to_string();
                        let _ = this.update(cx, |app, cx| {
                            if app.bootstrap_gen != gen {
                                return;
                            }
                            let was_blocking = matches!(
                                app.bootstrap_state,
                                FirstRunBootstrapState::Running {
                                    blocks_playback: true,
                                    ..
                                }
                            );
                            let had_pending =
                                app.pending_playback_after_bootstrap.take().is_some();
                            app.bootstrap_cancel = None;
                            app.bootstrap_progress = None;
                            app.bootstrap_state = FirstRunBootstrapState::Failed {
                                component: comp,
                                message: msg.clone(),
                            };

                            if comp == RuntimeComponent::Libmpv && (had_pending || was_blocking) {
                                app.pending_autoplay_streams = false;
                                app.detail_play_preparing = false;
                                app.libmpv_guide_open = true;
                                app.show_toast(
                                    format!("Video motoru indirilemedi: {msg}"),
                                    true,
                                    cx,
                                );
                            } else if comp == RuntimeComponent::StreamingServer
                                && (had_pending || was_blocking)
                            {
                                app.server_starting = false;
                                if matches!(app.route, Route::Player)
                                    && !app.has_active_player_video()
                                {
                                    app.player_recovery_open = true;
                                    app.hud_visible = true;
                                }
                                app.show_toast(
                                    format!("P2P akış sunucusu hazırlanamadı: {msg}"),
                                    true,
                                    cx,
                                );
                            } else if announce_completion_toast && (had_pending || was_blocking) {
                                app.show_toast(
                                    format!("{} kurulamadı: {msg}", comp.label_tr()),
                                    true,
                                    cx,
                                );
                            } else {
                                cx.notify();
                            }
                        });
                        return;
                    }
                    Err(join_err) => {
                        let msg = format!("Bileşen kurulum görevi hatası: {join_err}");
                        let _ = this.update(cx, |app, cx| {
                            if app.bootstrap_gen != gen {
                                return;
                            }
                            let was_blocking = matches!(
                                app.bootstrap_state,
                                FirstRunBootstrapState::Running {
                                    blocks_playback: true,
                                    ..
                                }
                            );
                            let had_pending =
                                app.pending_playback_after_bootstrap.take().is_some();
                            app.bootstrap_cancel = None;
                            app.bootstrap_progress = None;
                            app.bootstrap_state = FirstRunBootstrapState::Failed {
                                component: comp,
                                message: msg.clone(),
                            };
                            if comp == RuntimeComponent::Libmpv && (had_pending || was_blocking) {
                                app.libmpv_guide_open = true;
                                app.show_toast(msg, true, cx);
                            } else {
                                cx.notify();
                            }
                        });
                        return;
                    }
                }
            }

            let addons_snapshot = this
                .update(cx, |app, _| {
                    (app.bootstrap_gen == gen).then(|| app.session.addons.clone())
                })
                .ok()
                .flatten();
            let Some(addons_snapshot) = addons_snapshot else {
                return;
            };
            let final_health = crate::tokio_handle()
                .spawn_blocking(move || probe_runtime_health(&addons_snapshot))
                .await
                .ok();

            let _ = this.update(cx, |app, cx| {
                if app.bootstrap_gen != gen {
                    return;
                }
                if let Some(health) = final_health {
                    app.apply_runtime_health_snapshot(health);
                }
                app.bootstrap_cancel = None;
                app.bootstrap_progress = None;
                app.bootstrap_state = FirstRunBootstrapState::Ready;
                if app.pending_playback_after_bootstrap.is_some() && app.libmpv_available {
                    app.dispatch_pending_playback_after_bootstrap(cx);
                }
                if announce_completion_toast {
                    let msg = if app.runtime_health.all_ready() || total_steps > 1 {
                        "AetherPlayer motorları hazır".to_string()
                    } else if let Some(comp) = last_completed_component {
                        format!("{} hazır", comp.label_tr())
                    } else {
                        "AetherPlayer motorları hazır".to_string()
                    };
                    app.show_toast(msg, false, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn cancel_runtime_bootstrap(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.bootstrap_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.bootstrap_gen = self.bootstrap_gen.wrapping_add(1);
        self.bootstrap_progress = None;
        self.pending_playback_after_bootstrap = None;
        self.server_starting = false;
        self.bootstrap_state = if self.runtime_health.all_ready() {
            FirstRunBootstrapState::Ready
        } else {
            FirstRunBootstrapState::Idle
        };
        self.show_toast("Bileşen kurulumu iptal edildi", false, cx);
    }

    fn request_libmpv_bootstrap_for_playback(
        &mut self,
        action: PendingPlaybackAction,
        cx: &mut Context<Self>,
    ) {
        if self.demo_showcase {
            self.pending_autoplay_streams = false;
            self.detail_play_preparing = false;
            self.open_dropdown = OpenDropdown::None;
            self.libmpv_guide_open = true;
            cx.notify();
            return;
        }

        self.open_dropdown = OpenDropdown::None;
        self.libmpv_guide_open = false;
        self.pending_playback_after_bootstrap = Some(action);

        if promote_running_bootstrap_for_component(
            &mut self.bootstrap_state,
            RuntimeComponent::Libmpv,
            None,
        ) {
            self.show_toast(
                "Video motoru hazırlanıyor, tamamlanınca oynatma başlayacak...",
                false,
                cx,
            );
            return;
        }

        self.bootstrap_single_runtime(RuntimeComponent::Libmpv, true, cx);
    }

    fn dispatch_pending_playback_after_bootstrap(&mut self, cx: &mut Context<Self>) {
        let Some(action) = self.pending_playback_after_bootstrap.take() else {
            return;
        };
        match action {
            PendingPlaybackAction::ResumeContinueWatching(item) => {
                self.resume_continue_watching_item(&item, cx);
            }
            PendingPlaybackAction::PlayMetaSmart { media_type, id } => {
                self.play_meta_smart(media_type, id, cx);
            }
            PendingPlaybackAction::PlayBestStream => {
                self.play_best_stream(cx);
            }
            PendingPlaybackAction::PlayRankedStream {
                ranked,
                use_failover,
                resume_pos,
            } => {
                self.play_ranked_stream_internal(ranked, use_failover, resume_pos, cx);
            }
        }
    }

    fn trigger_ffmpeg_auto_bootstrap_if_needed(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            return;
        }
        if matches!(
            self.bootstrap_state,
            FirstRunBootstrapState::Running {
                active: RuntimeComponent::Ffmpeg,
                ..
            }
        ) {
            return;
        }
        if matches!(
            self.bootstrap_state,
            FirstRunBootstrapState::Running {
                blocks_playback: true,
                ..
            }
        ) {
            return;
        }
        self.bootstrap_single_runtime(RuntimeComponent::Ffmpeg, false, cx);
    }

    fn has_embedded_english_text_sub_track(&self) -> bool {
        self.mpv_state.tracks.iter().any(|tr| {
            tr.track_type == "sub"
                && !tr.external
                && !tr.forced
                && !is_forced_or_signs_title(tr.title.as_deref())
                && !self.sub_blacklisted_sids.contains(&tr.id)
                && normalize_lang(tr.lang.as_deref().unwrap_or("")) == "en"
                && is_text_subtitle_codec(tr.codec.as_deref())
        })
    }

    // ========================================================================
    // `stremio://` DEEP-LINK IPC LISTENER & PURE WIN32 OS ACTIONS (v0.6.0)
    // ========================================================================

    fn start_deep_link_and_ipc_listeners(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase || is_smoke_test_process() {
            return;
        }

        if let Some(raw_link) = crate::take_cli_initial_deep_link() {
            self.handle_stremio_deep_link(raw_link, cx);
        }

        if let Some(mut rx) = crate::take_single_instance_ipc_rx() {
            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                while let Some(cmd) = rx.recv().await {
                    let alive = this
                        .update(cx, |app, cx| {
                            if let Some(hwnd) = app
                                .gpui_hwnd
                                .or_else(crate::player::discover_gpui_hwnd_on_current_thread)
                            {
                                bring_hwnd_to_foreground(hwnd);
                            }
                            match cmd {
                                IpcCommand::InstallAddon(url) => {
                                    app.install_addon_from_deep_link(url, cx);
                                }
                                IpcCommand::OpenDetail { media_type, id } => {
                                    if !matches!(app.route, Route::Player) {
                                        app.open_detail(media_type, id, cx);
                                    }
                                }
                                IpcCommand::Activate => {
                                    cx.notify();
                                }
                            }
                        })
                        .is_ok();
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    pub fn handle_stremio_deep_link(&mut self, raw: String, cx: &mut Context<Self>) {
        match parse_stremio_deep_link(&raw) {
            Some(DeepLinkTarget::AddonManifest(url)) => {
                self.install_addon_from_deep_link(url, cx);
            }
            Some(DeepLinkTarget::Detail { media_type, id }) => {
                if !matches!(self.route, Route::Player) {
                    self.open_detail(media_type, id, cx);
                }
            }
            None => {
                self.show_toast("Geçersiz stremio:// bağlantısı", true, cx);
            }
        }
    }

    fn install_addon_from_deep_link(&mut self, url: String, cx: &mut Context<Self>) {
        let normalized = crate::api::stremio::normalize_manifest_url(&url)
            .unwrap_or_else(|| url.trim().to_string());
        if normalized.is_empty() {
            self.show_toast("Geçersiz eklenti adresi", true, cx);
            return;
        }
        let key = normalized.to_ascii_lowercase();
        if !self.addons_installing_urls.insert(key.clone()) {
            return;
        }
        self.show_toast("Eklenti manifesti doğrulanıyor...", false, cx);

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_addon_manifest(&normalized).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.addons_installing_urls.remove(&key);
                match res {
                    Ok(Ok(addon)) => {
                        let name = addon.name.clone();
                        app.upsert_addon_dedup_id_and_url(addon);
                        app.persist_session_async();
                        app.invalidate_next_episode_prefetch();
                        app.refresh_runtime_health_async(cx);
                        if !matches!(app.route, Route::Player) {
                            app.navigate(Route::Addons, cx);
                        }
                        app.show_toast(format!("Eklenti kuruldu: {name}"), false, cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("Eklenti kurulamadı: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Eklenti kurulum hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn toggle_stremio_protocol_handler(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.show_toast("Demo modunda sistem protokol kaydı değiştirilmez", false, cx);
            return;
        }
        let currently_registered = self.protocol_status == ProtocolHandlerStatus::RegisteredToSelf;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || {
                    let op_res = if currently_registered {
                        unregister_stremio_protocol()
                    } else {
                        register_stremio_protocol()
                    };
                    let status = inspect_stremio_protocol();
                    (op_res, status)
                })
                .await;

            let _ = this.update(cx, |app, cx| match res {
                Ok((Ok(()), status)) => {
                    app.protocol_status = status;
                    if currently_registered {
                        app.show_toast("stremio:// protokol kaydı kaldırıldı", false, cx);
                    } else {
                        app.show_toast(
                            "stremio:// bağlantıları artık AetherPlayer ile açılacak",
                            false,
                            cx,
                        );
                    }
                }
                Ok((Err(err), status)) => {
                    app.protocol_status = status;
                    app.show_toast(format!("stremio:// protokol işlemi başarısız: {err}"), true, cx);
                }
                Err(err) => {
                    app.show_toast(format!("Protokol görevi hatası: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    pub fn create_windows_shortcuts_action(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.show_toast("Demo modunda kısayol oluşturulmaz", false, cx);
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(create_desktop_and_start_menu_shortcuts)
                .await;

            let _ = this.update(cx, |app, cx| match res {
                Ok(Ok(status)) => {
                    app.shortcut_status = status;
                    let msg = match (status.desktop_exists, status.start_menu_exists) {
                        (true, true) => "Masaüstü ve Başlat Menüsü kısayolları oluşturuldu",
                        (true, false) => "Masaüstü kısayolu oluşturuldu",
                        (false, true) => "Başlat Menüsü kısayolu oluşturuldu",
                        (false, false) => "Kısayol durumu güncellendi",
                    };
                    app.show_toast(msg, false, cx);
                }
                Ok(Err(err)) => {
                    app.show_toast(format!("Kısayol oluşturulamadı: {err}"), true, cx);
                }
                Err(err) => {
                    app.show_toast(format!("Kısayol görevi hatası: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    // ========================================================================
    // BACKGROUND PRE-STAGED AUTO-UPDATES (<1 sn INSTANT RESTART)
    // ========================================================================

    fn detect_staged_update_on_startup(&self, cx: &mut Context<Self>) {
        if self.demo_showcase || is_smoke_test_process() {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let staged_opt = crate::tokio_handle()
                .spawn_blocking(detect_valid_staged_update)
                .await
                .ok()
                .flatten();

            if let Some(staged) = staged_opt {
                let _ = this.update(cx, |app, cx| {
                    let dismissed = app.config.dismissed_update_version.as_deref()
                        == Some(staged.version.as_str());
                    if app.update_available.is_none() && !dismissed {
                        app.update_available = Some(synthesize_staged_release_info(&staged));
                    }
                    app.update_staged = Some(staged);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn spawn_update_progress_ticker(&self, gen: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            loop {
                let _ = crate::tokio_handle()
                    .spawn(async {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                    })
                    .await;
                let keep_ticking = this
                    .update(cx, |app, cx| {
                        if app.update_download_gen == gen && app.update_downloading {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep_ticking {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_silent_background_update_staging(
        &mut self,
        info: ReleaseInfo,
        target_exe: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !should_trigger_silent_update_staging(
            self.demo_showcase,
            self.config.auto_download_updates,
            info.has_auto_update_assets(),
            true,
            self.config.dismissed_update_version.as_deref(),
            self.update_staged
                .as_ref()
                .filter(|s| s.staged_exe_path.is_file())
                .map(|s| s.version.as_str()),
            self.has_active_playback_session(),
            self.update_downloading || self.update_silent_staging,
            &info.version,
        ) {
            return;
        }

        if let Some(prev) = self.update_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.update_download_gen = self.update_download_gen.wrapping_add(1);
        let gen = self.update_download_gen;
        let progress = Arc::new(UpdateProgress::new(info.zip_asset_size.unwrap_or(0)));
        let cancel = Arc::new(AtomicBool::new(false));

        self.update_silent_staging = true;
        self.update_auto_apply_on_finish = false;
        self.update_downloading = false;
        self.update_error = None;
        self.update_progress = Some(progress.clone());
        self.update_cancel = Some(cancel.clone());

        let cancel_check = cancel.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    download_and_stage_update(&info, &target_exe, progress, cancel).await
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.update_download_gen != gen {
                    return;
                }
                let was_silent = app.update_silent_staging;
                let auto_apply = app.update_auto_apply_on_finish;
                app.update_silent_staging = false;
                app.update_auto_apply_on_finish = false;
                app.update_cancel = None;

                match res {
                    Ok(Ok(staged)) => {
                        app.update_downloading = false;
                        app.update_progress = None;
                        app.update_error = None;
                        app.update_staged = Some(staged);
                        if auto_apply {
                            app.apply_ready_staged_update(cx);
                        } else {
                            cx.notify();
                        }
                    }
                    Ok(Err(err)) => {
                        app.update_downloading = false;
                        app.update_progress = None;
                        if cancel_check.load(Ordering::Relaxed) {
                            app.update_error = None;
                            if !was_silent {
                                app.show_toast("Güncelleme iptal edildi", false, cx);
                            } else {
                                cx.notify();
                            }
                        } else if was_silent && !auto_apply {
                            // Suppress transient network errors quietly during silent pre-staging.
                            app.update_error = None;
                            cx.notify();
                        } else {
                            let msg = format!("Güncelleme indirilemedi: {err}");
                            app.update_error = Some(msg.clone());
                            app.show_toast(msg, true, cx);
                        }
                    }
                    Err(err) => {
                        app.update_downloading = false;
                        app.update_progress = None;
                        if !was_silent || auto_apply {
                            let msg = format!("Güncelleme görevi hatası: {err}");
                            app.update_error = Some(msg.clone());
                            app.show_toast(msg, true, cx);
                        } else {
                            cx.notify();
                        }
                    }
                }
            });
        })
        .detach();
    }

    fn schedule_startup_update_check(&self, cx: &mut Context<Self>) {
        if self.demo_showcase
            || !self.config.auto_check_updates
            || is_smoke_test_process()
        {
            return;
        }
        let http = ai_subtitle_pooled_client().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let (outcome, writable_target) = crate::tokio_handle()
                .spawn(async move {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    let outcome = check_latest_github_release(&http).await;
                    let target = if matches!(outcome, UpdateCheckOutcome::UpdateAvailable(_)) {
                        tokio::task::spawn_blocking(can_self_update_in_place)
                            .await
                            .ok()
                            .and_then(|r| r.ok())
                    } else {
                        None
                    };
                    (outcome, target)
                })
                .await
                .unwrap_or((UpdateCheckOutcome::Unavailable, None));

            let _ = this.update(cx, |app, cx| {
                if let UpdateCheckOutcome::UpdateAvailable(info) = outcome {
                    app.update_check_outcome =
                        Some(UpdateCheckOutcome::UpdateAvailable(info.clone()));
                    let dismissed = app.config.dismissed_update_version.as_deref()
                        == Some(info.version.as_str());
                    if !dismissed {
                        app.update_available = Some(info.clone());
                        if let Some(target_exe) = writable_target {
                            app.start_silent_background_update_staging(info, target_exe, cx);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn check_for_app_updates(&mut self, cx: &mut Context<Self>) {
        if self.update_check_busy {
            return;
        }
        self.update_check_busy = true;
        self.update_error = None;
        cx.notify();

        let http = ai_subtitle_pooled_client().clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { check_latest_github_release(&http).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.update_check_busy = false;
                let outcome = res.unwrap_or(UpdateCheckOutcome::Unavailable);
                if let UpdateCheckOutcome::UpdateAvailable(ref info) = outcome {
                    app.update_available = Some(info.clone());
                    if app.config.dismissed_update_version.as_deref()
                        == Some(info.version.as_str())
                    {
                        app.config.dismissed_update_version = None;
                        app.persist_config_async();
                    }
                }
                app.update_check_outcome = Some(outcome);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn apply_ready_staged_update(&mut self, cx: &mut Context<Self>) {
        let Some(staged) = self.update_staged.clone() else {
            self.start_in_app_update(cx);
            return;
        };
        if !staged.staged_exe_path.exists() {
            self.update_staged = None;
            let has_real_zip = self
                .update_available
                .as_ref()
                .and_then(|info| info.zip_asset_url.as_deref())
                .is_some_and(|u| u.to_ascii_lowercase().ends_with(".zip"));
            if has_real_zip {
                self.start_in_app_update(cx);
            } else {
                self.update_available = None;
                self.check_for_app_updates(cx);
                self.show_toast(
                    "Ön hazırlanan güncelleme dosyası bulunamadı, yeniden denetleniyor...",
                    true,
                    cx,
                );
            }
            return;
        }

        // Full clean shutdown BEFORE atomic Win32 MoveFileExW binary swap & relaunch
        self.flush_user_data_sync();
        if let Some(ai_cancel) = self.local_ai_install_cancel.take() {
            ai_cancel.store(true, Ordering::Relaxed);
        }
        if let Some(boot_cancel) = self.bootstrap_cancel.take() {
            boot_cancel.store(true, Ordering::Relaxed);
        }
        stop_builtin_local_ai();
        self.mpv.close_window();
        shutdown_managed_streaming_server();
        release_single_instance_mutex();

        match apply_staged_update_and_spawn(&staged) {
            Ok(()) => {
                std::process::exit(0);
            }
            Err(err) => {
                self.update_downloading = false;
                self.update_silent_staging = false;
                self.update_auto_apply_on_finish = false;
                self.update_cancel = None;
                let msg = format!("Güncelleme uygulanamadı: {err}");
                self.update_error = Some(msg.clone());
                self.show_toast(msg, true, cx);
            }
        }
    }

    pub fn start_in_app_update(&mut self, cx: &mut Context<Self>) {
        if self.update_downloading {
            return;
        }

        // Instant `<1 sn` restart update when a matching verified binary is already pre-staged!
        if self.update_staged.as_ref().is_some_and(|s| {
            self.update_available
                .as_ref()
                .is_none_or(|a| a.version == s.version)
        }) {
            self.apply_ready_staged_update(cx);
            return;
        }

        // Promote active silent background staging instead of downloading twice!
        if self.update_silent_staging {
            self.update_silent_staging = false;
            self.update_auto_apply_on_finish = true;
            self.update_downloading = true;
            self.update_error = None;
            cx.notify();
            self.spawn_update_progress_ticker(self.update_download_gen, cx);
            return;
        }

        let Some(info) = self.update_available.clone().or_else(|| {
            match &self.update_check_outcome {
                Some(UpdateCheckOutcome::UpdateAvailable(r)) => Some(r.clone()),
                _ => None,
            }
        }) else {
            self.show_toast("Yüklenecek yeni sürüm bulunamadı", true, cx);
            return;
        };

        let target_exe = match can_self_update_in_place() {
            Ok(p) => p,
            Err(reason) => {
                self.update_error = Some(reason.clone());
                self.show_toast(reason, true, cx);
                return;
            }
        };

        if let Some(prev) = self.update_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.update_download_gen = self.update_download_gen.wrapping_add(1);
        let gen = self.update_download_gen;
        let progress = Arc::new(UpdateProgress::new(info.zip_asset_size.unwrap_or(0)));
        let cancel = Arc::new(AtomicBool::new(false));

        self.update_downloading = true;
        self.update_silent_staging = false;
        self.update_auto_apply_on_finish = false;
        self.update_error = None;
        self.update_progress = Some(progress.clone());
        self.update_cancel = Some(cancel.clone());
        cx.notify();

        // Live UI progress ticker while downloading & verifying SHA-256
        self.spawn_update_progress_ticker(gen, cx);

        let cancel_check = cancel.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    download_and_stage_update(&info, &target_exe, progress, cancel).await
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.update_download_gen != gen {
                    return;
                }
                match res {
                    Ok(Ok(staged)) => {
                        app.update_staged = Some(staged.clone());
                        // Full clean shutdown BEFORE atomic Win32 MoveFileExW binary swap & relaunch
                        app.flush_user_data_sync();
                        if let Some(ai_cancel) = app.local_ai_install_cancel.take() {
                            ai_cancel.store(true, Ordering::Relaxed);
                        }
                        if let Some(boot_cancel) = app.bootstrap_cancel.take() {
                            boot_cancel.store(true, Ordering::Relaxed);
                        }
                        stop_builtin_local_ai();
                        app.mpv.close_window();
                        shutdown_managed_streaming_server();
                        crate::core::win_integration::release_single_instance_mutex();

                        match apply_staged_update_and_spawn(&staged) {
                            Ok(()) => {
                                std::process::exit(0);
                            }
                            Err(err) => {
                                app.update_downloading = false;
                                app.update_cancel = None;
                                let msg = format!("Güncelleme uygulanamadı: {err}");
                                app.update_error = Some(msg.clone());
                                app.show_toast(msg, true, cx);
                            }
                        }
                    }
                    Ok(Err(err)) => {
                        app.update_downloading = false;
                        app.update_cancel = None;
                        if cancel_check.load(Ordering::Relaxed) {
                            app.update_error = None;
                            app.show_toast("Güncelleme iptal edildi", false, cx);
                        } else {
                            let msg = format!("Güncelleme indirilemedi: {err}");
                            app.update_error = Some(msg.clone());
                            app.show_toast(msg, true, cx);
                        }
                    }
                    Err(err) => {
                        app.update_downloading = false;
                        app.update_cancel = None;
                        let msg = format!("Güncelleme görevi hatası: {err}");
                        app.update_error = Some(msg.clone());
                        app.show_toast(msg, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn cancel_in_app_update(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.update_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.update_download_gen = self.update_download_gen.wrapping_add(1);
        self.update_downloading = false;
        self.update_silent_staging = false;
        self.update_auto_apply_on_finish = false;
        self.update_progress = None;
        self.update_error = None;
        self.show_toast("Güncelleme iptal edildi", false, cx);
    }

    pub fn dismiss_update_banner(&mut self, cx: &mut Context<Self>) {
        if let Some(info) = self.update_available.take() {
            self.config.dismissed_update_version = Some(info.version);
            self.persist_config_async();
        }
        if self.update_silent_staging {
            if let Some(cancel) = self.update_cancel.take() {
                cancel.store(true, Ordering::Relaxed);
            }
            self.update_download_gen = self.update_download_gen.wrapping_add(1);
            self.update_silent_staging = false;
            self.update_auto_apply_on_finish = false;
            self.update_progress = None;
        }
        self.update_notes_expanded = false;
        cx.notify();
    }

    pub fn toggle_update_notes(&mut self, cx: &mut Context<Self>) {
        self.update_notes_expanded = !self.update_notes_expanded;
        cx.notify();
    }

    pub fn open_release_download_url(&mut self, url: String, cx: &mut Context<Self>) {
        if !is_safe_release_download_url(&url) {
            self.show_toast("Geçersiz sürüm bağlantısı engellendi", true, cx);
            return;
        }
        open_url_in_browser(&url);
        self.show_toast("GitHub sürüm sayfası tarayıcıda açılıyor...", false, cx);
    }

    // ========================================================================
    // HOME HERO CAROUSEL, LIBRARY TOGGLES & QUICK DISCOVER PRESETS
    // ========================================================================

    #[inline]
    pub fn hero_slides(&self) -> &[MetaSummary] {
        &self.cached_home_hero_slides
    }

    fn prefetch_adjacent_hero_backdrops(&self) {
        let len = self.cached_home_hero_slides.len();
        if len <= 1 {
            return;
        }
        let active = self.hero_slide_index % len;
        let next_idx = (active + 1) % len;
        let prev_idx = (active + len - 1) % len;
        for idx in [next_idx, prev_idx] {
            if let Some(slide) = self.cached_home_hero_slides.get(idx) {
                if let Some(url) = slide
                    .background
                    .clone()
                    .or_else(|| metahub_background_url(&slide.id))
                    .or_else(|| slide.poster.clone())
                {
                    crate::prefetch_image_to_disk_cache(url);
                }
            }
        }
    }

    pub fn prev_hero_slide(&mut self, cx: &mut Context<Self>) {
        let len = self.hero_slides().len();
        if len > 1 {
            if self
                .active_preview_key
                .as_deref()
                .map(|k| k.starts_with("hero:"))
                .unwrap_or(false)
            {
                self.stop_preview_trailer(None, cx);
            }
            self.hero_slide_index = if self.hero_slide_index == 0 {
                len - 1
            } else {
                self.hero_slide_index - 1
            };
            self.prefetch_adjacent_hero_backdrops();
            cx.notify();
        }
    }

    pub fn next_hero_slide(&mut self, cx: &mut Context<Self>) {
        let len = self.hero_slides().len();
        if len > 1 {
            if self
                .active_preview_key
                .as_deref()
                .map(|k| k.starts_with("hero:"))
                .unwrap_or(false)
            {
                self.stop_preview_trailer(None, cx);
            }
            self.hero_slide_index = (self.hero_slide_index + 1) % len;
            self.prefetch_adjacent_hero_backdrops();
            cx.notify();
        }
    }

    pub fn set_hero_slide(&mut self, idx: usize, cx: &mut Context<Self>) {
        let len = self.hero_slides().len();
        if len > 0 {
            if self
                .active_preview_key
                .as_deref()
                .map(|k| k.starts_with("hero:"))
                .unwrap_or(false)
            {
                self.stop_preview_trailer(None, cx);
            }
            self.hero_slide_index = idx % len;
            self.prefetch_adjacent_hero_backdrops();
            cx.notify();
        }
    }

    pub fn is_in_library(&self, id: &str) -> bool {
        self.library
            .get(id)
            .map(|e| e.in_stremio_library || e.status.is_some())
            .unwrap_or(false)
    }

    pub fn toggle_summary_in_library(&mut self, meta: &MetaSummary, cx: &mut Context<Self>) {
        let currently_in = self.is_in_library(&meta.id);
        let next_in = !currently_in;
        let updated = self.library.set_in_stremio_library(
            &meta.id,
            &meta.media_type,
            &meta.name,
            meta.poster.clone(),
            meta.background.clone(),
            meta.release_info.clone(),
            meta.imdb_rating.clone(),
            next_in,
        );
        self.persist_library_async();
        if let Some(ref entry) = updated {
            self.push_entry_to_stremio_cloud(entry, !next_in, cx);
        }
        let msg = if next_in {
            format!("{} — Kütüphaneme eklendi", meta.name)
        } else {
            format!("{} — Kütüphanemden çıkarıldı", meta.name)
        };
        self.show_toast(msg, false, cx);
    }

    pub fn toggle_item_in_library(&mut self, item: &MetaSummary, cx: &mut Context<Self>) {
        self.toggle_summary_in_library(item, cx);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn toggle_episode_watched(
        &mut self,
        id: &str,
        media_type: &str,
        title: &str,
        poster: Option<String>,
        season: u32,
        episode: u32,
        cx: &mut Context<Self>,
    ) {
        let watched = self
            .library
            .toggle_episode_watched(id, media_type, title, poster, season, episode);
        self.persist_library_async();
        self.refresh_calendar_schedule(false, cx);
        self.refresh_taste_recommendations(cx);
        let msg = if watched {
            format!("S{season} E{episode} izlendi olarak işaretlendi")
        } else {
            format!("S{season} E{episode} izlenmedi olarak işaretlendi")
        };
        self.show_toast(msg, false, cx);
    }

    pub fn toggle_season_watched(&mut self, season: u32, cx: &mut Context<Self>) {
        let Some(meta) = self
            .detail_meta
            .clone()
            .or_else(|| self.now_playing_meta.clone())
        else {
            return;
        };
        let episodes: Vec<u32> = meta
            .episodes
            .iter()
            .filter(|e| e.season == season)
            .map(|e| e.episode)
            .collect();
        if episodes.is_empty() {
            return;
        }
        let all_watched = self
            .library
            .is_season_all_watched(&meta.id, season, &episodes);
        let next_watched = !all_watched;
        self.library.set_season_watched(
            &meta.id,
            &meta.media_type,
            &meta.name,
            meta.poster.clone(),
            season,
            &episodes,
            next_watched,
        );
        self.persist_library_async();
        self.refresh_calendar_schedule(false, cx);
        self.refresh_taste_recommendations(cx);
        let msg = if next_watched {
            format!("Sezon {season} tamamı izlendi")
        } else {
            format!("Sezon {season} izlendi işaretleri kaldırıldı")
        };
        self.show_toast(msg, false, cx);
    }

    pub fn dismiss_recommendation(&mut self, id: &str, title: &str, cx: &mut Context<Self>) {
        if !self.config.dismiss_title(id) {
            return;
        }
        self.last_dismissed_title = Some((id.to_string(), title.to_string()));
        self.persist_config_async();
        self.taste_recs =
            filter_out_dismissed(std::mem::take(&mut self.taste_recs), &self.config.dismissed_ids);
        self.home_data_version = self.home_data_version.wrapping_add(1);
        self.rebuild_home_caches();
        self.taste_recs_sig = None;
        self.refresh_taste_recommendations(cx);
        self.show_toast(format!("{title} önerilerden gizlendi"), false, cx);
    }

    pub fn undo_last_dismiss(&mut self, cx: &mut Context<Self>) {
        let Some((id, title)) = self.last_dismissed_title.take() else {
            return;
        };
        self.config.undismiss_title(&id);
        self.persist_config_async();
        self.home_data_version = self.home_data_version.wrapping_add(1);
        self.rebuild_home_caches();
        self.taste_recs_sig = None;
        self.refresh_taste_recommendations(cx);
        self.show_toast(format!("{title} tekrar önerilere eklendi"), false, cx);
    }

    pub fn remove_watch_history_item(
        &mut self,
        id: &str,
        season: Option<u32>,
        episode: Option<u32>,
        cx: &mut Context<Self>,
    ) {
        self.library.remove_watch_history_entry(id, season, episode);
        self.persist_library_async();
        self.show_toast("İzleme geçmişi kaydı silindi", false, cx);
    }

    pub fn clear_watch_history(&mut self, cx: &mut Context<Self>) {
        self.library.clear_watch_history();
        self.persist_library_async();
        self.show_toast("İzleme geçmişi temizlendi", false, cx);
    }

    pub fn open_library_tab(&mut self, tab: LibraryFilterTab, cx: &mut Context<Self>) {
        self.library_filter.tab = tab;
        self.library_filter.collection_id = None;
        self.navigate(Route::Library, cx);
    }

    pub fn select_home_genre(&mut self, genre: String, cx: &mut Context<Self>) {
        self.home_genre = genre.clone();
        if matches!(
            genre.as_str(),
            "Tümü" | "Filmler" | "Diziler" | "IMDb 8+" | "Yeni Çıkanlar"
        ) {
            self.genre_loading = false;
            cx.notify();
            return;
        }

        let api_genre = QUICK_GENRES
            .iter()
            .find(|(lbl, _)| *lbl == genre.as_str())
            .map(|(_, api)| (*api).to_string())
            .unwrap_or(genre);

        self.genre_loading = true;
        self.home_genre_items.clear();
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let movies = client
                        .fetch_genre_catalog("movie", &api_genre)
                        .await
                        .unwrap_or_default();
                    let series = client
                        .fetch_genre_catalog("series", &api_genre)
                        .await
                        .unwrap_or_default();
                    let mut merged = Vec::new();
                    let max_len = movies.len().max(series.len());
                    for i in 0..max_len {
                        if let Some(m) = movies.get(i) {
                            merged.push(m.clone());
                        }
                        if let Some(s) = series.get(i) {
                            merged.push(s.clone());
                        }
                    }
                    merged
                })
                .await;

            if let Ok(items) = res {
                let _ = this.update(cx, |app, cx| {
                    app.home_genre_items = items;
                    app.genre_loading = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    // ========================================================================
    // PRO DISCOVER (SERVER-SIDE IMDB THEME/FILTER DISCOVERY + ADDON CATALOGS)
    // ========================================================================

    fn should_use_imdb_advanced_discover(&self) -> bool {
        match self.discover_catalog_source {
            DiscoverCatalogSource::ImdbAdvanced => true,
            DiscoverCatalogSource::Addon { .. } => {
                self.discover_theme.is_some() || !self.discover_custom_topic.trim().is_empty()
            }
            DiscoverCatalogSource::Cinemeta(_) => {
                self.discover_theme.is_some()
                    || !self.discover_custom_topic.trim().is_empty()
                    || self.discover_filter.year_range != DiscoverYearRange::All
                    || self.discover_filter.min_imdb.is_some()
                    || self.discover_filter.sort != DiscoverSort::Recommended
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_discover_preset(
        &mut self,
        media_type: String,
        catalog_id: String,
        genre: String,
        min_imdb: Option<f32>,
        year_range: DiscoverYearRange,
        sort: DiscoverSort,
        mood: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.discover_type = media_type;
        self.discover_catalog_source = DiscoverCatalogSource::Cinemeta(catalog_id);
        self.discover_genre = genre;
        self.discover_theme = None;
        self.discover_custom_topic.clear();
        self.discover_filter.min_imdb = min_imdb;
        self.discover_filter.year_range = year_range;
        self.discover_filter.sort = sort;
        self.discover_mood = mood;
        self.discover_random_pick = None;
        self.reset_detail_sources_state();
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        if !matches!(self.route, Route::Discover) {
            self.disarm_hover_for_route();
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
            self.route = Route::Discover;
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn open_discover_theme_preset(
        &mut self,
        theme: DiscoverTheme,
        media_type: &str,
        cx: &mut Context<Self>,
    ) {
        self.discover_type = media_type.to_string();
        self.discover_theme = Some(theme);
        self.discover_custom_topic.clear();
        self.discover_genre.clear();
        self.discover_catalog_source = DiscoverCatalogSource::ImdbAdvanced;
        self.discover_filter = DiscoverFilter::default();
        self.discover_mood = Some(theme.label_tr().to_string());
        self.discover_random_pick = None;
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        if !matches!(self.route, Route::Discover) {
            self.disarm_hover_for_route();
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
            self.route = Route::Discover;
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn open_discover_custom_topic_preset(
        &mut self,
        topic: String,
        media_type: &str,
        cx: &mut Context<Self>,
    ) {
        let trimmed = topic.trim().to_string();
        if let Some(theme) = DiscoverTheme::from_str_loose(&trimmed) {
            self.open_discover_theme_preset(theme, media_type, cx);
            return;
        }
        self.discover_type = media_type.to_string();
        self.discover_theme = None;
        self.discover_custom_topic = trimmed;
        self.discover_genre.clear();
        self.discover_catalog_source = DiscoverCatalogSource::ImdbAdvanced;
        self.discover_filter = DiscoverFilter::default();
        self.discover_mood = None;
        self.discover_random_pick = None;
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        if !matches!(self.route, Route::Discover) {
            self.disarm_hover_for_route();
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
            self.route = Route::Discover;
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn select_discover_type(&mut self, media_type: String, cx: &mut Context<Self>) {
        self.discover_type = media_type;
        self.discover_mood = None;
        if let DiscoverCatalogSource::Addon { .. } = self.discover_catalog_source {
            self.discover_catalog_source = DiscoverCatalogSource::default();
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn select_discover_catalog(
        &mut self,
        source: DiscoverCatalogSource,
        cx: &mut Context<Self>,
    ) {
        if let DiscoverCatalogSource::Addon {
            ref catalog_type, ..
        } = source
        {
            if catalog_type == "movie" || catalog_type == "series" {
                self.discover_type = catalog_type.clone();
            }
            // Browsing a specific third-party Stremio addon catalog clears theme override
            self.discover_theme = None;
            self.discover_custom_topic.clear();
        }
        self.discover_catalog_source = source;
        self.discover_mood = None;
        self.reload_discover_smart(true, cx);
    }

    pub fn select_discover_genre(&mut self, genre: String, cx: &mut Context<Self>) {
        self.discover_genre = genre;
        self.discover_mood = None;
        // Cinemeta `year` catalog uses year as genre, so selecting a genre switches cleanly to `top`
        if matches!(self.discover_catalog_source, DiscoverCatalogSource::Cinemeta(ref c) if c == "year")
            && !self.discover_genre.is_empty()
        {
            self.discover_catalog_source = DiscoverCatalogSource::Cinemeta("top".to_string());
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn select_discover_theme(
        &mut self,
        theme: Option<DiscoverTheme>,
        cx: &mut Context<Self>,
    ) {
        self.discover_theme = theme;
        self.discover_custom_topic.clear();
        self.discover_mood = theme.map(|th| th.label_tr().to_string());
        if theme.is_some() {
            self.discover_catalog_source = DiscoverCatalogSource::ImdbAdvanced;
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn apply_discover_custom_topic(&mut self, cx: &mut Context<Self>) {
        let trimmed = self.discover_custom_topic.trim().to_string();
        if self.active_input == ActiveInput::DiscoverTopic {
            self.active_input = ActiveInput::None;
        }
        if self.open_dropdown == OpenDropdown::DiscoverTheme {
            self.open_dropdown = OpenDropdown::None;
        }
        if trimmed.is_empty() {
            self.discover_custom_topic.clear();
            self.reload_discover_smart(true, cx);
            return;
        }
        if let Some(matched_theme) = DiscoverTheme::from_str_loose(&trimmed) {
            self.discover_theme = Some(matched_theme);
            self.discover_custom_topic.clear();
            self.discover_mood = Some(matched_theme.label_tr().to_string());
        } else {
            self.discover_theme = None;
            self.discover_custom_topic = trimmed;
            self.discover_mood = None;
        }
        self.discover_catalog_source = DiscoverCatalogSource::ImdbAdvanced;
        self.reload_discover_smart(true, cx);
    }

    pub fn clear_discover_topic(&mut self, cx: &mut Context<Self>) {
        self.discover_theme = None;
        self.discover_custom_topic.clear();
        self.discover_mood = None;
        if self.active_input == ActiveInput::DiscoverTopic {
            self.active_input = ActiveInput::None;
        }
        self.reload_discover_smart(true, cx);
    }

    pub fn select_discover_year_range(
        &mut self,
        yr: DiscoverYearRange,
        cx: &mut Context<Self>,
    ) {
        self.discover_filter.year_range = yr;
        self.discover_mood = None;
        self.reload_discover_smart(true, cx);
    }

    pub fn select_discover_min_imdb(
        &mut self,
        min_imdb: Option<f32>,
        cx: &mut Context<Self>,
    ) {
        self.discover_filter.min_imdb = min_imdb;
        self.discover_mood = None;
        self.reload_discover_smart(true, cx);
    }

    pub fn toggle_discover_hide_completed(&mut self, cx: &mut Context<Self>) {
        self.discover_filter.hide_completed = !self.discover_filter.hide_completed;
        cx.notify();
    }

    pub fn select_discover_sort(&mut self, sort: DiscoverSort, cx: &mut Context<Self>) {
        self.discover_filter.sort = sort;
        self.discover_mood = None;
        self.reload_discover_smart(true, cx);
    }

    pub fn clear_discover_extra_filters(&mut self, cx: &mut Context<Self>) {
        self.discover_filter.year_range = DiscoverYearRange::All;
        self.discover_filter.min_imdb = None;
        self.discover_filter.hide_completed = false;
        self.discover_mood = None;
        self.reload_discover_smart(true, cx);
    }

    pub fn apply_discover_mood(&mut self, mood_id: &str, cx: &mut Context<Self>) {
        match mood_id {
            "imdb8" => self.open_discover_preset(
                "movie".into(),
                "imdbRating".into(),
                String::new(),
                Some(8.0),
                DiscoverYearRange::All,
                DiscoverSort::ImdbDesc,
                Some("IMDb 8+ Başyapıtlar".into()),
                cx,
            ),
            "new" => self.open_discover_preset(
                "movie".into(),
                "year".into(),
                String::new(),
                None,
                DiscoverYearRange::Recent2025_2026,
                DiscoverSort::NewestDesc,
                Some("Yeni Çıkanlar".into()),
                cx,
            ),
            "dark" => self.open_discover_preset(
                "movie".into(),
                "top".into(),
                "Thriller".into(),
                Some(7.0),
                DiscoverYearRange::All,
                DiscoverSort::ImdbDesc,
                Some("Karanlık Gerilim".into()),
                cx,
            ),
            "scifi" => self.open_discover_preset(
                "movie".into(),
                "top".into(),
                "Sci-Fi".into(),
                None,
                DiscoverYearRange::All,
                DiscoverSort::Recommended,
                Some("Uzay & Bilim Kurgu".into()),
                cx,
            ),
            "action" => self.open_discover_preset(
                "movie".into(),
                "top".into(),
                "Action".into(),
                None,
                DiscoverYearRange::All,
                DiscoverSort::Recommended,
                Some("Hızlı Aksiyon".into()),
                cx,
            ),
            "binge" => self.open_discover_preset(
                "series".into(),
                "top".into(),
                String::new(),
                Some(7.5),
                DiscoverYearRange::All,
                DiscoverSort::ImdbDesc,
                Some("Binge-Watch Diziler".into()),
                cx,
            ),
            "anim" => self.open_discover_preset(
                "movie".into(),
                "top".into(),
                "Animation".into(),
                None,
                DiscoverYearRange::All,
                DiscoverSort::Recommended,
                Some("Animasyon".into()),
                cx,
            ),
            _ => self.reset_discover_filters(cx),
        }
    }

    pub fn reset_discover_filters(&mut self, cx: &mut Context<Self>) {
        self.discover_type = "movie".to_string();
        self.discover_genre.clear();
        self.discover_theme = None;
        self.discover_custom_topic.clear();
        self.discover_catalog_source = DiscoverCatalogSource::default();
        self.discover_filter = DiscoverFilter::default();
        self.discover_mood = None;
        self.discover_total = None;
        self.discover_next_cursor = None;
        self.discover_random_pick = None;
        self.reload_discover_smart(true, cx);
    }

    pub fn load_more_discover(&mut self, cx: &mut Context<Self>) {
        if self.discover_loading || self.discover_loading_more || !self.discover_has_more {
            return;
        }
        self.reload_discover_smart(false, cx);
    }

    pub fn fetch_discover_page(&mut self, append: bool, cx: &mut Context<Self>) {
        self.reload_discover_smart(!append, cx);
    }

    pub fn retry_discover_fetch(&mut self, cx: &mut Context<Self>) {
        self.discover_error = None;
        self.reload_discover_smart(true, cx);
    }

    /// Unified Server-Side Smart Discovery Loader:
    /// - Uses `api::discover::fetch_imdb_advanced_discover` whenever a theme, custom topic,
    ///   year range, min IMDb, `ImdbAdvanced` catalog, or non-default IMDb sort is active.
    /// - Falls back gracefully to Cinemeta / third-party Stremio catalog addons when browsing
    ///   specific addons or if IMDb GraphQL is offline.
    /// - Immediately pre-warms Turkish synopses for top 20 arriving items in background!
    pub fn reload_discover_smart(&mut self, reset_cursor: bool, cx: &mut Context<Self>) {
        let use_imdb = self.should_use_imdb_advanced_discover();
        if use_imdb && matches!(self.discover_catalog_source, DiscoverCatalogSource::Cinemeta(_)) {
            self.discover_catalog_source = DiscoverCatalogSource::ImdbAdvanced;
        }

        if use_imdb && !reset_cursor && self.discover_next_cursor.is_none() {
            self.discover_has_more = false;
            cx.notify();
            return;
        }

        self.discover_gen = self.discover_gen.wrapping_add(1);
        let gen = self.discover_gen;
        self.discover_error = None;

        if reset_cursor {
            self.discover_loading = true;
            self.discover_loading_more = false;
            self.discover_skip = 0;
            self.discover_next_cursor = None;
            self.discover_total = None;
            self.discover_has_more = true;
            self.discover_items.clear();
            self.discover_data_version = self.discover_data_version.wrapping_add(1);
            self.discover_scroll.reset();
        } else {
            self.discover_loading_more = true;
        }
        cx.notify();

        if use_imdb {
            let query = AdvancedDiscoverQuery {
                media_type: self.discover_type.clone(),
                genre: (!self.discover_genre.trim().is_empty())
                    .then(|| self.discover_genre.clone()),
                theme: self.discover_theme,
                custom_keyword: (!self.discover_custom_topic.trim().is_empty())
                    .then(|| self.discover_custom_topic.trim().to_string()),
                year_range: self.discover_filter.year_range,
                min_imdb: self.discover_filter.min_imdb,
                sort: self.discover_filter.sort,
                after_cursor: if reset_cursor {
                    None
                } else {
                    self.discover_next_cursor.clone()
                },
                limit: 48,
                ..Default::default()
            };
            let can_fallback_cinemeta =
                reset_cursor && query.theme.is_none() && query.custom_keyword.is_none();

            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let res = crate::tokio_handle()
                    .spawn(async move { fetch_imdb_advanced_discover(&query).await })
                    .await;

                let _ = this.update(cx, |app, cx| {
                    if app.discover_gen != gen {
                        return;
                    }
                    app.discover_loading = false;
                    app.discover_loading_more = false;
                    match res {
                        Ok(Ok(page)) => {
                            let prewarm_slice: Vec<MetaSummary>;
                            if reset_cursor {
                                prewarm_slice = page.items.clone();
                                app.discover_items = page.items;
                            } else {
                                let mut existing_ids: HashSet<String> =
                                    app.discover_items.iter().map(|m| m.id.clone()).collect();
                                let mut newly_added = Vec::new();
                                for item in page.items {
                                    if existing_ids.insert(item.id.clone()) {
                                        newly_added.push(item.clone());
                                        app.discover_items.push(item);
                                    }
                                }
                                prewarm_slice = newly_added;
                            }
                            app.discover_total = page.total;
                            app.discover_next_cursor = page.next_cursor;
                            app.discover_source_label = page.source_label;
                            app.discover_error = None;
                            app.discover_server_filtered = true;
                            app.discover_has_more =
                                page.has_next_page && app.discover_next_cursor.is_some();
                            app.discover_data_version = app.discover_data_version.wrapping_add(1);
                            app.prewarm_turkish_for_summaries(&prewarm_slice, 20, cx);
                            cx.notify();
                        }
                        Ok(Err(err)) => {
                            if can_fallback_cinemeta {
                                app.discover_catalog_source =
                                    DiscoverCatalogSource::Cinemeta("top".to_string());
                                app.fetch_discover_cinemeta_fallback(false, cx);
                            } else {
                                app.discover_has_more = false;
                                if reset_cursor {
                                    app.discover_error =
                                        Some(format!("Keşfet kataloğu yüklenemedi: {err}"));
                                }
                                cx.notify();
                            }
                        }
                        Err(err) => {
                            if can_fallback_cinemeta {
                                app.discover_catalog_source =
                                    DiscoverCatalogSource::Cinemeta("top".to_string());
                                app.fetch_discover_cinemeta_fallback(false, cx);
                            } else {
                                app.discover_has_more = false;
                                if reset_cursor {
                                    app.discover_error =
                                        Some(format!("Keşfet görevi başarısız: {err}"));
                                }
                                cx.notify();
                            }
                        }
                    }
                });
            })
            .detach();
            return;
        }

        self.fetch_discover_cinemeta_fallback(!reset_cursor, cx);
    }

    fn fetch_discover_cinemeta_fallback(&mut self, append: bool, cx: &mut Context<Self>) {
        self.discover_gen = self.discover_gen.wrapping_add(1);
        let gen = self.discover_gen;

        let skip = if append {
            self.discover_skip + CINEMETA_PAGE_SIZE
        } else {
            0
        };
        if append {
            self.discover_loading_more = true;
        } else {
            self.discover_loading = true;
            self.discover_skip = 0;
            self.discover_has_more = true;
        }

        let client = self.client.clone();
        let source = self.discover_catalog_source.clone();
        let source_label = source.label_tr();
        let media_type = self.discover_type.clone();
        let genre = self.discover_genre.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let genre_opt = if genre.trim().is_empty() {
                        None
                    } else {
                        Some(genre.as_str())
                    };
                    match source {
                        DiscoverCatalogSource::ImdbAdvanced => {
                            let cat_id = "top";
                            if media_type == "all" {
                                let (m_res, s_res) = futures::future::join(
                                    client.fetch_cinemeta_catalog("movie", cat_id, genre_opt, skip),
                                    client
                                        .fetch_cinemeta_catalog("series", cat_id, genre_opt, skip),
                                )
                                .await;
                                Ok(interleave_metas_dedup(
                                    &m_res.unwrap_or_default(),
                                    &s_res.unwrap_or_default(),
                                    100,
                                ))
                            } else {
                                client
                                    .fetch_cinemeta_catalog(&media_type, cat_id, genre_opt, skip)
                                    .await
                            }
                        }
                        DiscoverCatalogSource::Cinemeta(cat_id) => {
                            if media_type == "all" {
                                let (m_res, s_res) = futures::future::join(
                                    client.fetch_cinemeta_catalog("movie", &cat_id, genre_opt, skip),
                                    client
                                        .fetch_cinemeta_catalog("series", &cat_id, genre_opt, skip),
                                )
                                .await;
                                Ok(interleave_metas_dedup(
                                    &m_res.unwrap_or_default(),
                                    &s_res.unwrap_or_default(),
                                    100,
                                ))
                            } else {
                                client
                                    .fetch_cinemeta_catalog(&media_type, &cat_id, genre_opt, skip)
                                    .await
                            }
                        }
                        DiscoverCatalogSource::Addon {
                            addon_base_url,
                            catalog_id,
                            catalog_type,
                            ..
                        } => {
                            client
                                .fetch_addon_catalog(
                                    &addon_base_url,
                                    &catalog_type,
                                    &catalog_id,
                                    genre_opt,
                                    skip,
                                )
                                .await
                        }
                    }
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.discover_gen != gen {
                    return;
                }
                app.discover_loading = false;
                app.discover_loading_more = false;
                app.discover_server_filtered = false;
                app.discover_total = None;
                app.discover_next_cursor = None;
                app.discover_source_label = source_label;
                match res {
                    Ok(Ok(fetched)) => {
                        app.discover_error = None;
                        let fetched_len = fetched.len();
                        let prewarm_slice: Vec<MetaSummary>;
                        if append {
                            let mut existing_ids: HashSet<String> =
                                app.discover_items.iter().map(|m| m.id.clone()).collect();
                            let mut newly_added = Vec::new();
                            for item in fetched {
                                if existing_ids.insert(item.id.clone()) {
                                    newly_added.push(item.clone());
                                    app.discover_items.push(item);
                                }
                            }
                            app.discover_skip = skip;
                            app.discover_has_more = !newly_added.is_empty() && fetched_len >= 20;
                            prewarm_slice = newly_added;
                        } else {
                            prewarm_slice = fetched.clone();
                            app.discover_items = fetched;
                            app.discover_skip = 0;
                            app.discover_has_more = fetched_len >= 20;
                        }
                        app.discover_data_version = app.discover_data_version.wrapping_add(1);
                        app.prewarm_turkish_for_summaries(&prewarm_slice, 20, cx);
                    }
                    Ok(Err(err)) => {
                        if append {
                            app.discover_has_more = false;
                        } else {
                            app.discover_error = Some(format!("Katalog yüklenemedi: {err}"));
                        }
                    }
                    Err(err) => {
                        if append {
                            app.discover_has_more = false;
                        } else {
                            app.discover_error = Some(format!("Katalog hatası: {err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn roll_discover_random_pick(&mut self, cx: &mut Context<Self>) {
        self.open_random_preview(cx);
    }

    pub fn dismiss_discover_random_pick(&mut self, cx: &mut Context<Self>) {
        self.discover_random_pick = None;
        cx.notify();
    }

    // ========================================================================
    // DEDICATED SEARCH HUB (`Route::Search`) & 3-STAGE <150MS SEARCH ENGINE
    // ========================================================================

    pub fn open_search_route(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.prepare_enter_search_route(window, cx);
        if !matches!(self.route, Route::Search) {
            self.disarm_hover_for_route();
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
            self.route = Route::Search;
        }
        cx.notify();
    }

    pub fn run_quick_search(&mut self, query: String, cx: &mut Context<Self>) {
        self.prepare_enter_search_route(None, cx);
        self.search_query = query;
        self.search_selected_idx = None;
        if !matches!(self.route, Route::Search) {
            self.disarm_hover_for_route();
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
            self.route = Route::Search;
        }
        self.trigger_search_immediate(cx);
    }

    pub fn remove_recent_search(&mut self, query: impl AsRef<str>, cx: &mut Context<Self>) {
        self.config.remove_recent_search(query.as_ref());
        self.persist_config_async();
        cx.notify();
    }

    pub fn clear_recent_searches(&mut self, cx: &mut Context<Self>) {
        self.config.clear_recent_searches();
        self.persist_config_async();
        cx.notify();
    }

    /// Collects `0ms` synchronous Stage-0 matches from local `LibraryStore` + in-memory
    /// Home/Discover catalogs so typing never flashes a blank skeleton screen.
    fn collect_stage0_instant_matches(&self, query: &str) -> Vec<MetaSummary> {
        let needle = fold_search_text(query.trim());
        if needle.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<MetaSummary> = Vec::with_capacity(16);
        let mut seen: HashSet<String> = HashSet::new();

        for entry in self.library.search_local(query, 10) {
            let key = entry.id.to_ascii_lowercase();
            if seen.insert(key) {
                out.push(MetaSummary {
                    id: entry.id.clone(),
                    media_type: entry.media_type.clone(),
                    name: entry.title.clone(),
                    poster: entry.poster.clone(),
                    background: entry.background.clone(),
                    logo: None,
                    description: None,
                    release_info: entry.year.clone(),
                    imdb_rating: entry.imdb_rating.clone(),
                    genres: entry.genres.clone(),
                    runtime: entry.runtime_min.map(|m| format!("{m} min")),
                });
            }
            if out.len() >= 16 {
                return out;
            }
        }

        let mut try_push = |item: &MetaSummary| -> bool {
            if out.len() >= 16 {
                return true;
            }
            let name_match = fold_search_text(&item.name).contains(&needle);
            let id_match = item.id.eq_ignore_ascii_case(query.trim());
            if name_match || id_match {
                let key = item.id.to_ascii_lowercase();
                if seen.insert(key) {
                    out.push(item.clone());
                }
            }
            out.len() >= 16
        };

        for slide in &self.home_bundle.hero_slides {
            if try_push(&slide.to_summary()) {
                return out;
            }
        }
        if let Some(ref hero) = self.home_bundle.hero {
            if try_push(&hero.to_summary()) {
                return out;
            }
        }
        let ram_iter = self
            .home_bundle
            .trending_movies
            .iter()
            .chain(self.home_bundle.popular_series.iter())
            .chain(self.home_bundle.top_rated_movies.iter())
            .chain(self.home_bundle.top_rated_series.iter())
            .chain(self.home_bundle.new_releases_movies.iter())
            .chain(self.home_bundle.new_releases_series.iter())
            .chain(self.home_bundle.scifi_thriller.iter())
            .chain(self.home_bundle.action_adventure.iter())
            .chain(self.home_bundle.crime_drama.iter())
            .chain(self.home_bundle.animation_picks.iter())
            .chain(self.discover_items.iter())
            .chain(self.home_genre_items.iter());
        for item in ram_iter {
            if try_push(item) {
                break;
            }
        }

        out
    }

    /// Standard keystroke-driven progressive search (`120ms` debounce with strict cancellation).
    pub fn trigger_search(&mut self, cx: &mut Context<Self>) {
        self.start_progressive_search(120, cx);
    }

    /// Immediate `0ms` debounce search for `Enter`, `Ara` submit button, and Recent Searches.
    pub fn trigger_search_immediate(&mut self, cx: &mut Context<Self>) {
        self.start_progressive_search(0, cx);
    }

    fn start_progressive_search(&mut self, debounce_ms: u64, cx: &mut Context<Self>) {
        enum SearchStageEvent {
            ImdbSuggestions(ImdbSuggestionResult),
            CinemetaFast(Vec<MetaSummary>),
            Stage1Done,
            Stage2Concept(Option<(crate::api::discover::ConceptMatch, Vec<MetaSummary>)>),
            Stage2Addons(Vec<MetaSummary>),
        }

        let q = self.search_query.trim().to_string();
        let gen = self.search_gen_atomic.fetch_add(1, Ordering::SeqCst) + 1;
        // Drop any prior GPUI search task immediately (strict monotonic cancellation)
        self.search_task = None;
        self.search_selected_idx = None;
        self.search_scroll.reset();

        if q.is_empty() {
            self.search_results.clear();
            self.search_people.clear();
            self.search_concept_label = None;
            self.search_concept_theme = None;
            if self.search_last_auto_type.is_some()
                && self.search_type_filter == self.search_last_auto_type
            {
                self.search_type_filter = None;
            }
            self.search_last_auto_type = None;
            self.search_data_version = self.search_data_version.wrapping_add(1);
            self.search_loading = false;
            self.search_stage2_loading = false;
            cx.notify();
            return;
        }

        if !matches!(self.route, Route::Search) {
            self.disarm_hover_for_route();
            push_route_history(
                &mut self.history,
                &mut self.forward_history,
                self.route.clone(),
            );
            self.route = Route::Search;
        }
        self.active_input = ActiveInput::TopSearch;

        // Stage 0 (0ms synchronous): concept banner preview + Stage-1 RAM cache OR local/RAM hits
        let sync_concept = resolve_concept_keywords(&q);
        if let Some(ref c) = sync_concept {
            self.search_concept_label = Some(c.label_tr.clone());
            self.search_concept_theme = c.theme;
            if let Some(ref mt) = c.suggested_media_type {
                self.search_type_filter = Some(mt.clone());
                self.search_last_auto_type = Some(mt.clone());
            } else if self.search_last_auto_type.is_some()
                && self.search_type_filter == self.search_last_auto_type
            {
                self.search_type_filter = None;
                self.search_last_auto_type = None;
            }
        } else {
            self.search_concept_label = None;
            self.search_concept_theme = None;
            if self.search_last_auto_type.is_some()
                && self.search_type_filter == self.search_last_auto_type
            {
                self.search_type_filter = None;
                self.search_last_auto_type = None;
            }
        }

        let had_stage1_cache_hit = if let Some(cached) = cached_stage1_search(&q) {
            let prewarm_slice = cached.titles.clone();
            self.search_results = cached.titles;
            self.search_people = cached.people;
            self.search_data_version = self.search_data_version.wrapping_add(1);
            self.search_loading = false;
            self.search_stage2_loading = true;
            if !self.search_results.is_empty() && q.chars().count() >= 2 {
                self.config.record_recent_search(&q);
                self.persist_config_async();
            }
            self.queue_search_spotlight_translation(cx);
            self.prewarm_turkish_for_summaries(&prewarm_slice, 10, cx);
            true
        } else {
            let stage0_hits = self.collect_stage0_instant_matches(&q);
            self.search_results = stage0_hits;
            self.search_people.clear();
            self.search_data_version = self.search_data_version.wrapping_add(1);
            self.search_loading = true;
            self.search_stage2_loading = false;
            false
        };
        cx.notify();

        let gen_arc = Arc::clone(&self.search_gen_atomic);
        let addons = self.session.addons.clone();
        let q_worker = q.clone();
        let q_commit = q;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<SearchStageEvent>();

        crate::tokio_handle().spawn(async move {
            if !had_stage1_cache_hit {
                if debounce_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(debounce_ms)).await;
                }
                // Re-check monotonic generation strictly AFTER debounce BEFORE firing any HTTP!
                if gen_arc.load(Ordering::SeqCst) != gen {
                    return;
                }

                // Stage 1: concurrent IMDb Suggestion (~15-80ms) + pooled Cinemeta Movie/Series
                let q_imdb = q_worker.clone();
                let tx_imdb = tx.clone();
                let gen_imdb = Arc::clone(&gen_arc);
                let imdb_handle = tokio::spawn(async move {
                    let res = fetch_imdb_suggestions(&q_imdb).await;
                    if gen_imdb.load(Ordering::SeqCst) == gen {
                        let _ = tx_imdb.unbounded_send(SearchStageEvent::ImdbSuggestions(res));
                    }
                });

                let q_cm = q_worker.clone();
                let tx_cm = tx.clone();
                let gen_cm = Arc::clone(&gen_arc);
                let cm_handle = tokio::spawn(async move {
                    let res = search_cinemeta_fast(&q_cm).await;
                    if gen_cm.load(Ordering::SeqCst) == gen {
                        let _ = tx_cm.unbounded_send(SearchStageEvent::CinemetaFast(res));
                    }
                });

                let _ = tokio::join!(imdb_handle, cm_handle);
                if gen_arc.load(Ordering::SeqCst) != gen {
                    return;
                }
                let _ = tx.unbounded_send(SearchStageEvent::Stage1Done);
            }

            if gen_arc.load(Ordering::SeqCst) != gen {
                return;
            }

            // Stage 2: non-blocking background enrichment (IMDb GraphQL Concept + non-Cinemeta Addons)
            let q_concept = q_worker.clone();
            let tx_concept = tx.clone();
            let gen_concept = Arc::clone(&gen_arc);
            let concept_handle = tokio::spawn(async move {
                let res = fetch_concept_discover_for_query(&q_concept).await;
                if gen_concept.load(Ordering::SeqCst) == gen {
                    let _ = tx_concept.unbounded_send(SearchStageEvent::Stage2Concept(res));
                }
            });

            let q_addons = q_worker;
            let tx_addons = tx.clone();
            let gen_addons = Arc::clone(&gen_arc);
            let addons_handle = tokio::spawn(async move {
                let res = search_stage2_addons(&addons, &q_addons).await;
                if gen_addons.load(Ordering::SeqCst) == gen {
                    let _ = tx_addons.unbounded_send(SearchStageEvent::Stage2Addons(res));
                }
            });

            let _ = tokio::join!(concept_handle, addons_handle);
        });

        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut stage1_imdb_titles: Vec<MetaSummary> = Vec::new();
            let mut stage1_imdb_people: Vec<SearchPersonHit> = Vec::new();
            let mut stage1_cm_titles: Vec<MetaSummary> = Vec::new();
            let mut got_stage1_titles = had_stage1_cache_hit;

            while let Some(ev) = rx.next().await {
                let keep_going = this
                    .update(cx, |app, cx| {
                        if app.search_gen_atomic.load(Ordering::SeqCst) != gen {
                            return false;
                        }
                        match ev {
                            SearchStageEvent::ImdbSuggestions(imdb) => {
                                stage1_imdb_titles = imdb.titles;
                                stage1_imdb_people = imdb.people;
                                app.search_people = stage1_imdb_people.clone();
                                let merged = merge_search_items_dedup(
                                    &stage1_imdb_titles,
                                    &stage1_cm_titles,
                                );
                                if !merged.is_empty() {
                                    got_stage1_titles = true;
                                    app.search_results = merged;
                                    app.search_data_version =
                                        app.search_data_version.wrapping_add(1);
                                    app.queue_search_spotlight_translation(cx);
                                }
                                cx.notify();
                            }
                            SearchStageEvent::CinemetaFast(cm) => {
                                stage1_cm_titles = cm;
                                let merged = merge_search_items_dedup(
                                    &stage1_imdb_titles,
                                    &stage1_cm_titles,
                                );
                                if !merged.is_empty() {
                                    got_stage1_titles = true;
                                    let prewarm_slice = merged.clone();
                                    app.search_results = merged;
                                    app.search_data_version =
                                        app.search_data_version.wrapping_add(1);
                                    app.queue_search_spotlight_translation(cx);
                                    app.prewarm_turkish_for_summaries(&prewarm_slice, 12, cx);
                                }
                                cx.notify();
                            }
                            SearchStageEvent::Stage1Done => {
                                app.search_loading = false;
                                app.search_stage2_loading = true;
                                let merged = merge_search_items_dedup(
                                    &stage1_imdb_titles,
                                    &stage1_cm_titles,
                                );
                                if !merged.is_empty() || !stage1_imdb_people.is_empty() {
                                    store_stage1_search(
                                        &q_commit,
                                        merged.clone(),
                                        stage1_imdb_people.clone(),
                                    );
                                }
                                if !merged.is_empty() {
                                    app.search_results = merged;
                                    app.search_data_version =
                                        app.search_data_version.wrapping_add(1);
                                } else if !got_stage1_titles && !app.search_results.is_empty() {
                                    // Keep Stage-0 local/RAM matches visible while Stage 2 runs
                                }
                                if !app.search_results.is_empty() && q_commit.chars().count() >= 2 {
                                    app.config.record_recent_search(&q_commit);
                                    app.persist_config_async();
                                }
                                cx.notify();
                            }
                            SearchStageEvent::Stage2Concept(Some((concept, concept_items))) => {
                                app.search_concept_label = Some(concept.label_tr);
                                app.search_concept_theme = concept.theme;
                                if let Some(ref suggested_mt) = concept.suggested_media_type {
                                    app.search_type_filter = Some(suggested_mt.clone());
                                    app.search_last_auto_type = Some(suggested_mt.clone());
                                }
                                // Merge quietly WITHOUT resetting `search_scroll`!
                                let is_pure_concept = concept.cleaned_query.trim().is_empty()
                                    || app.search_results.len() < 3;
                                let merged = if is_pure_concept {
                                    merge_search_items_dedup(&concept_items, &app.search_results)
                                } else {
                                    merge_search_items_dedup(&app.search_results, &concept_items)
                                };
                                let prewarm_slice = concept_items;
                                app.search_results = merged;
                                app.search_data_version = app.search_data_version.wrapping_add(1);
                                app.queue_search_spotlight_translation(cx);
                                app.prewarm_turkish_for_summaries(&prewarm_slice, 10, cx);
                                if !app.search_results.is_empty() && q_commit.chars().count() >= 2 {
                                    app.config.record_recent_search(&q_commit);
                                    app.persist_config_async();
                                }
                                cx.notify();
                            }
                            SearchStageEvent::Stage2Concept(None) => {}
                            SearchStageEvent::Stage2Addons(addon_items) => {
                                if !addon_items.is_empty() {
                                    // Append deduplicated hits quietly WITHOUT resetting `search_scroll`
                                    let merged = merge_search_items_dedup(
                                        &app.search_results,
                                        &addon_items,
                                    );
                                    if merged.len() != app.search_results.len() {
                                        app.search_results = merged;
                                        app.search_data_version =
                                            app.search_data_version.wrapping_add(1);
                                        cx.notify();
                                    }
                                }
                            }
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }

            let _ = this.update(cx, |app, cx| {
                if app.search_gen_atomic.load(Ordering::SeqCst) == gen {
                    app.search_loading = false;
                    app.search_stage2_loading = false;
                    cx.notify();
                }
            });
        });

        self.search_task = Some(task);
    }

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search_gen_atomic.fetch_add(1, Ordering::SeqCst);
        self.search_task = None;
        self.search_query.clear();
        self.search_results.clear();
        self.search_people.clear();
        self.search_selected_idx = None;
        self.input_select_all = false;
        self.search_concept_label = None;
        self.search_concept_theme = None;
        self.search_last_auto_type = None;
        self.search_data_version = self.search_data_version.wrapping_add(1);
        self.search_loading = false;
        self.search_stage2_loading = false;
        self.search_type_filter = None;
        self.search_min_imdb = None;
        self.search_sort = DiscoverSort::Recommended;
        self.search_scroll.reset();
        if matches!(self.route, Route::Search) {
            self.active_input = ActiveInput::TopSearch;
        } else if self.active_input == ActiveInput::TopSearch {
            self.active_input = ActiveInput::None;
        }
        cx.notify();
    }

    // ========================================================================
    // DETAIL VIEW & PARALLEL SMART STREAM AGGREGATION
    // ========================================================================

    /// Always opens the full Movie/Series Detail page cleanly without auto-playing.
    pub fn open_detail(&mut self, media_type: String, id: String, cx: &mut Context<Self>) {
        self.clear_pending_playback_after_bootstrap();
        self.open_detail_internal(media_type, id, false, true, None, cx);
    }

    fn open_detail_internal(
        &mut self,
        media_type: String,
        id: String,
        autoplay: bool,
        record_history: bool,
        target_episode: Option<(u32, u32, String)>,
        cx: &mut Context<Self>,
    ) {
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.creating_collection = false;
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.preview_meta = None;
        self.preview_summary = None;
        self.preview_loading = false;
        self.preview_is_random = false;
        self.clear_top_search_focus();
        if record_history {
            let same_detail = matches!(
                &self.route,
                Route::Detail {
                    media_type: cur_mt,
                    id: cur_id
                } if cur_mt == &media_type && cur_id == &id
            );
            if !same_detail {
                push_route_history(
                    &mut self.history,
                    &mut self.forward_history,
                    self.route.clone(),
                );
            }
        }
        self.disarm_hover_for_route();
        self.route = Route::Detail {
            media_type: media_type.clone(),
            id: id.clone(),
        };
        // Preserve `self.search_query` & `self.search_results` so pressing `Geri` returns seamlessly!
        self.detail_gen = self.detail_gen.wrapping_add(1);
        let gen = self.detail_gen;

        self.detail_scroll.reset();
        self.pending_autoplay_streams = autoplay;
        self.detail_play_preparing = autoplay;
        self.player_zero_streams = false;
        self.detail_error = None;
        if self.detail_similar_for_id.as_deref() != Some(id.as_str()) {
            self.detail_similar_for_id = None;
            self.detail_similar_items.clear();
            self.detail_similar_loading = false;
            self.detail_similar_scroll.reset();
        }
        self.stream_filter = StreamFilterOptions::default();

        // T=0 speculative video_id computation (before MetaDetail network roundtrip)
        let (mut spec_season, mut spec_episode, mut spec_video_id) =
            compute_speculative_video_id(&media_type, &id, target_episode.as_ref(), &self.library);

        // Synchronous 0ms Detail hydration if already cached in memory;
        // if stale (series > 2h, movie > 24h) or missing, still spawn background fetch_meta_detail_fast!
        let mut needs_detail_fetch = true;
        if let Some(cached_detail) = StremioClient::cached_meta_detail(&media_type, &id) {
            needs_detail_fetch = StremioClient::is_meta_detail_stale(&media_type, &id);
            if let Some((s, e, ref ep_id)) = target_episode {
                spec_season = s;
                spec_episode = Some((s, e));
                if ep_id.trim().is_empty() {
                    spec_video_id = cached_detail
                        .episodes
                        .iter()
                        .find(|ep| ep.season == s && ep.episode == e)
                        .map(|ep| ep.id.clone())
                        .unwrap_or_else(|| format!("{}:{}:{}", cached_detail.id, s, e));
                } else {
                    spec_video_id = ep_id.clone();
                }
            } else if cached_detail.media_type == "series" && !cached_detail.episodes.is_empty() {
                if let Some(ep) = pick_initial_series_episode(&cached_detail, &self.library) {
                    spec_season = ep.season;
                    spec_episode = Some((ep.season, ep.episode));
                    spec_video_id = ep.id.clone();
                } else {
                    spec_video_id = cached_detail.id.clone();
                }
            } else {
                spec_video_id = cached_detail.id.clone();
            }

            self.selected_season = spec_season;
            self.selected_episode = spec_episode;
            self.selected_video_id = Some(spec_video_id.clone());
            self.detail_loading = false;
            self.queue_detail_translations(&cached_detail, spec_season, cx);
            self.fetch_detail_similar_titles(&cached_detail, cx);
            self.detail_meta = Some(cached_detail);
        } else {
            self.selected_season = spec_season;
            self.selected_episode = spec_episode;
            self.selected_video_id = Some(spec_video_id.clone());
            self.detail_meta = None;
            self.detail_loading = true;
        }

        // Lazy pre-warm: local streaming server + hidden idle libmpv session (ZERO torrent download)
        if !self
            .server_health
            .as_ref()
            .map(|h| h.online)
            .unwrap_or(false)
        {
            self.ensure_streaming_server_ready(cx);
        }
        if self.libmpv_available && !self.mpv.is_initialized() {
            let mpv_warm = self.mpv.clone();
            crate::tokio_handle().spawn_blocking(move || {
                let _ = mpv_warm.ensure_session();
            });
        }

        self.fetch_reviews_for_id(id.clone(), cx);
        // Fire speculative stream scan IN PARALLEL with `fetch_meta_detail_fast` at T=0!
        let spec_video_id_for_check = spec_video_id.clone();
        self.load_streams_for_target(media_type.clone(), spec_video_id, false, cx);

        if !needs_detail_fetch {
            return;
        }

        let client = self.client.clone();
        let target_id_for_guard = id.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_meta_detail_fast(&media_type, &id).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.detail_gen != gen {
                    return;
                }
                app.detail_loading = false;
                match res {
                    Ok(Ok(detail)) => {
                        if !app.demo_showcase && app.library.upsert_metadata_from_detail(&detail) {
                            app.persist_library_async();
                            app.refresh_taste_recommendations(cx);
                        }
                        let initial_video_id = if let Some((s, e, ep_id)) = target_episode {
                            app.selected_season = s;
                            app.selected_episode = Some((s, e));
                            if ep_id.trim().is_empty() {
                                detail
                                    .episodes
                                    .iter()
                                    .find(|ep| ep.season == s && ep.episode == e)
                                    .map(|ep| ep.id.clone())
                                    .unwrap_or_else(|| format!("{}:{}:{}", detail.id, s, e))
                            } else {
                                ep_id
                            }
                        } else if detail.media_type == "series" && !detail.episodes.is_empty() {
                            // Resume last watched episode or smart auto-advance if >= 92% watched
                            if let Some(ep) = pick_initial_series_episode(&detail, &app.library) {
                                app.selected_season = ep.season;
                                app.selected_episode = Some((ep.season, ep.episode));
                                ep.id.clone()
                            } else {
                                detail.id.clone()
                            }
                        } else {
                            detail.id.clone()
                        };

                        let media_type_canon = detail.media_type.clone();
                        app.selected_video_id = Some(initial_video_id.clone());
                        app.queue_detail_translations(&detail, app.selected_season, cx);
                        app.fetch_reviews_for_id(detail.id.clone(), cx);
                        app.fetch_detail_similar_titles(&detail, cx);
                        app.detail_meta = Some(detail);

                        let on_matching_target = matches!(
                            &app.route,
                            Route::Detail { id: cur_id, .. } if cur_id == &target_id_for_guard
                        );

                        if initial_video_id == spec_video_id_for_check {
                            // Speculative T=0 stream fetch matched canonical video_id — keep it live!
                            if app.pending_autoplay_streams
                                && on_matching_target
                                && (!app.streams_loading || app.stream_report.tier0_complete)
                            {
                                if let Some(best) = app.stream_rank.best.clone() {
                                    app.pending_autoplay_streams = false;
                                    app.detail_play_preparing = false;
                                    app.play_ranked_stream(best, true, cx);
                                    return;
                                } else if !app.streams_loading {
                                    app.handle_zero_playable_streams_on_autoplay(cx);
                                    return;
                                }
                            }
                            cx.notify();
                        } else {
                            // Canonical episode differed from speculative guess — load exact target
                            app.load_streams_for_target(
                                media_type_canon,
                                initial_video_id,
                                false,
                                cx,
                            );
                        }
                    }
                    Ok(Err(err)) => {
                        if app.detail_meta.is_none() {
                            app.detail_error = Some(err.to_string());
                            app.streams_loading = false;
                            app.pending_autoplay_streams = false;
                            app.detail_play_preparing = false;
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        if app.detail_meta.is_none() {
                            app.detail_error = Some(err.to_string());
                            app.streams_loading = false;
                            app.pending_autoplay_streams = false;
                            app.detail_play_preparing = false;
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Lazily fetches up to 12 similar titles for the Detail page `"Benzer Yapımlar"` rail
    /// using IMDb Advanced Discover (primary genre + media_type + min IMDb 6.5, self excluded)
    /// and proactively pre-warms Turkish synopses.
    pub fn fetch_detail_similar_titles(&mut self, meta: &MetaDetail, cx: &mut Context<Self>) {
        if self.detail_similar_for_id.as_deref() == Some(meta.id.as_str())
            && (!self.detail_similar_items.is_empty() || self.detail_similar_loading)
        {
            return;
        }

        let primary_genre = meta
            .genres
            .iter()
            .map(|g| g.trim())
            .find(|g| !g.is_empty())
            .map(str::to_string);

        self.detail_similar_gen = self.detail_similar_gen.wrapping_add(1);
        let gen = self.detail_similar_gen;
        self.detail_similar_for_id = Some(meta.id.clone());
        self.detail_similar_items.clear();
        self.detail_similar_loading = true;
        self.detail_similar_scroll.reset();
        cx.notify();

        let query = AdvancedDiscoverQuery {
            media_type: meta.media_type.clone(),
            genre: primary_genre,
            theme: None,
            custom_keyword: None,
            year_range: DiscoverYearRange::All,
            min_imdb: Some(6.5),
            sort: DiscoverSort::Recommended,
            after_cursor: None,
            limit: 14,
            ..Default::default()
        };
        let exclude_id = meta.id.clone();
        let exclude_imdb = extract_imdb_id(&meta.id);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { fetch_imdb_advanced_discover(&query).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.detail_similar_gen != gen {
                    return;
                }
                app.detail_similar_loading = false;
                if let Ok(Ok(page)) = res {
                    let mut seen = HashSet::new();
                    seen.insert(exclude_id.clone());
                    if let Some(ref imdb) = exclude_imdb {
                        seen.insert(imdb.clone());
                    }
                    let mut similar = Vec::with_capacity(12);
                    for item in page.items {
                        if similar.len() >= 12 {
                            break;
                        }
                        if item.id == exclude_id {
                            continue;
                        }
                        if let Some(ref ex_imdb) = exclude_imdb {
                            if extract_imdb_id(&item.id).as_deref() == Some(ex_imdb.as_str()) {
                                continue;
                            }
                        }
                        if seen.insert(item.id.clone()) {
                            similar.push(item);
                        }
                    }
                    let prewarm_slice = similar.clone();
                    app.detail_similar_items = similar;
                    app.prewarm_turkish_for_summaries(&prewarm_slice, 12, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_season(&mut self, season: u32, cx: &mut Context<Self>) {
        self.selected_season = season;
        if let Some(meta) = self.detail_meta.clone() {
            self.queue_detail_translations(&meta, season, cx);
            if let Some(first_ep) = meta.episodes_for_season(season).first() {
                let s = first_ep.season;
                let e = first_ep.episode;
                let ep_id = first_ep.id.clone();
                self.select_episode(s, e, ep_id, cx);
                return;
            }
        }
        cx.notify();
    }

    fn build_episode_prefetch_key(
        &self,
        meta_id: &str,
        season: u32,
        episode: u32,
        video_id: &str,
    ) -> NextEpisodePrefetchKey {
        NextEpisodePrefetchKey {
            meta_id: meta_id.to_string(),
            season,
            episode,
            video_id: video_id.to_string(),
            has_debrid: self.config.has_debrid,
            stream_profile: self.config.stream_profile,
            preferred_lang: self.config.preferred_lang,
        }
    }

    fn invalidate_next_episode_prefetch(&mut self) {
        self.prefetched_next_episode = None;
        self.prefetch_in_flight_key = None;
        self.prefetch_attempted_key = None;
        self.next_ep_p2p_warmed_key = None;
        self.stream_ram_cache.clear();
    }

    /// Triggers non-blocking P2P torrent tracker registration for the prefetched next episode
    /// once `<= 60s` remain in the current episode so episode transition starts at full swarm speed.
    fn maybe_warm_next_episode_p2p(&mut self) {
        if self.playing_trailer
            || !self.mpv_state.playing
            || !self.mpv_state.duration.is_finite()
            || self.mpv_state.duration < 120.0
        {
            return;
        }
        let remaining = self.mpv_state.duration - self.mpv_state.time_pos.max(0.0);
        if remaining > 60.0 || remaining <= 0.0 {
            return;
        }
        let Some(ref cached) = self.prefetched_next_episode else {
            return;
        };
        if self.next_ep_p2p_warmed_key.as_ref() == Some(&cached.key) {
            return;
        }
        let bridge = self.streaming_bridge.clone();
        let top_p2p = cached
            .rank
            .best
            .iter()
            .chain(cached.rank.ranked.iter())
            .find_map(|cand| {
                let resolved = bridge.resolve_addon_stream(&cand.stream).ok()?;
                if !resolved.requires_server {
                    return None;
                }
                let hash = resolved.info_hash?;
                let mut sources = cand.stream.sources.clone();
                if let Some(raw_url) = cand.stream.url.as_deref() {
                    if raw_url
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("magnet:?")
                    {
                        if let Ok((_, magnet_trackers)) = resolve_magnet_info_hash(raw_url) {
                            sources.extend(magnet_trackers);
                        }
                    }
                }
                Some((hash, sources))
            });

        self.next_ep_p2p_warmed_key = Some(cached.key.clone());
        if let Some((hash, sources)) = top_p2p {
            crate::tokio_handle().spawn(async move {
                let _ = bridge.warm_register_torrent_async(&hash, &sources).await;
            });
        }
    }

    fn build_rank_context_for(
        &mut self,
        video_id: &str,
        prefer_binge_group: Option<String>,
    ) -> RankContext {
        let (parsed_s, parsed_e) = parse_season_episode_from_video_id(video_id);
        let (expected_season, expected_episode) = match (parsed_s, parsed_e) {
            (Some(s), Some(e)) => (Some(s), Some(e)),
            _ => self
                .selected_episode
                .map(|(s, e)| (Some(s), Some(e)))
                .unwrap_or((None, None)),
        };
        let blacklisted_keys = self.active_blacklisted_stream_keys();
        RankContext {
            expected_season,
            expected_episode,
            prefer_binge_group,
            blacklisted_keys,
        }
    }

    fn current_preferred_binge_group(&self, target_meta_id: &str) -> Option<String> {
        let same_title = self
            .now_playing_meta
            .as_ref()
            .map(|m| m.id == target_meta_id)
            .unwrap_or(false);
        if !same_title {
            return None;
        }
        self.now_playing_stream
            .as_ref()
            .and_then(|s| s.stream.binge_group.clone())
            .filter(|bg| !bg.trim().is_empty())
    }

    fn handle_zero_playable_streams_on_autoplay(&mut self, cx: &mut Context<Self>) {
        self.pending_autoplay_streams = false;
        self.detail_play_preparing = false;
        self.player_zero_streams = true;
        if matches!(self.route, Route::Player) {
            self.player_recovery_open = true;
            self.hud_visible = true;
            self.show_toast("Bu içerik için oynatılabilir kaynak bulunamadı", true, cx);
        } else {
            self.detail_sources_open = true;
            self.detail_sources_scroll.reset();
            self.show_toast("Bu içerik için oynatılabilir kaynak bulunamadı", true, cx);
        }
    }

    fn maybe_prefetch_next_episode_streams(&mut self, cx: &mut Context<Self>) {
        if !should_trigger_next_ep_prefetch(
            self.playing_trailer,
            self.mpv_state.playing,
            self.mpv_state.time_pos,
            self.mpv_state.duration,
        ) {
            return;
        }
        let (media_type, meta_id, meta_name, video_id, next_season, next_episode) = {
            let Some(meta) = self.now_playing_meta.as_ref() else {
                return;
            };
            let Some(cur) = self.now_playing_episode.as_ref() else {
                return;
            };
            let Some(next_ep) = meta.next_episode(cur.season, cur.episode) else {
                return;
            };
            (
                meta.media_type.clone(),
                meta.id.clone(),
                meta.name.clone(),
                next_ep.id.clone(),
                next_ep.season,
                next_ep.episode,
            )
        };

        let key = self.build_episode_prefetch_key(&meta_id, next_season, next_episode, &video_id);
        if self.prefetch_in_flight_key.as_ref() == Some(&key)
            || self.prefetch_attempted_key.as_ref() == Some(&key)
        {
            return;
        }
        if let Some(ref cached) = self.prefetched_next_episode {
            if is_prefetched_streams_usable(cached, &key, Instant::now()) {
                return;
            }
        }

        let prefer_binge_group = self
            .now_playing_stream
            .as_ref()
            .and_then(|s| s.stream.binge_group.clone());
        let blacklisted_keys = self.active_blacklisted_stream_keys();
        let rank_ctx = RankContext {
            expected_season: Some(next_season),
            expected_episode: Some(next_episode),
            prefer_binge_group,
            blacklisted_keys,
        };

        self.prefetch_in_flight_key = Some(key.clone());
        self.prefetch_attempted_key = Some(key.clone());

        let client = self.client.clone();
        let http = self.client.http().clone();
        let addons = self.session.stream_addons();
        let sub_addons = self.session.subtitle_addons();
        let profile = key.stream_profile;
        let lang = key.preferred_lang;
        let include_debrid = key.has_debrid;
        let auto_load_sub = self.config.auto_load_sub;
        let skip_intro_enabled = self.config.skip_intro_enabled;
        let key_task = key;

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let report = client
                        .fetch_streams_progressive_filtered(
                            &addons,
                            &media_type,
                            &video_id,
                            include_debrid,
                            |_| {},
                        )
                        .await;
                    let rank = rank_streams_with_context(
                        &report.streams,
                        profile,
                        lang,
                        include_debrid,
                        &rank_ctx,
                    );

                    // Prefetch skip-intro segments + validated Turkish .vtt in parallel (0 UI wakeups!)
                    let skip_fut = async {
                        if skip_intro_enabled {
                            let segs = fetch_skip_segments(
                                &http,
                                Some(meta_id.as_str()),
                                None,
                                Some(next_season),
                                Some(next_episode),
                                None,
                            )
                            .await;
                            Some(segs)
                        } else {
                            None
                        }
                    };

                    let sub_fut = async {
                        if !auto_load_sub || rank.best.is_none() {
                            return (Vec::new(), None);
                        }
                        let release_name = rank
                            .best
                            .as_ref()
                            .map(|b| b.meta.release_title.clone())
                            .unwrap_or_else(|| meta_name.clone());
                        let release_group = rank
                            .best
                            .as_ref()
                            .and_then(|b| b.meta.release_group.clone());
                        let sub_ctx = VideoMatchContext {
                            media_type: media_type.clone(),
                            imdb_id: meta_id.clone(),
                            season: Some(next_season),
                            episode: Some(next_episode),
                            release_name,
                            release_group,
                        };
                        let opts = SubtitleSearchOptions {
                            preferred_lang: lang,
                            video_fps: None,
                            title_hint: Some(meta_name.clone()),
                            bypass_cache: false,
                        };
                        let cands =
                            search_subtitles_with_context(&http, &sub_ctx, &sub_addons, &opts).await;

                        let mut prefetched_tr = None;
                        if lang == PreferredLang::Tr {
                            for cand in cands
                                .iter()
                                .filter(|c| {
                                    c.lang_code == "tr"
                                        && !c.is_forced
                                        && c.match_score >= 25
                                        && !is_fake_error_subtitle_url(&c.url)
                                })
                                .take(3)
                            {
                                if let Ok(validated) = download_and_validate_subtitle_to_vtt(
                                    &http,
                                    &cand.url,
                                    cand.referer().as_deref(),
                                    false,
                                )
                                .await
                                {
                                    if !validated.looks_forced {
                                        prefetched_tr = Some((cand.clone(), validated));
                                        break;
                                    }
                                }
                            }
                        }
                        (cands, prefetched_tr)
                    };

                    let (skip_segments, (sub_candidates, prefetched_tr_vtt)) =
                        tokio::join!(skip_fut, sub_fut);
                    (report, rank, sub_candidates, prefetched_tr_vtt, skip_segments)
                })
                .await;

            // Intentionally ZERO `cx.notify()` and ZERO `stream_gen` bump -> 0 UI wakeups!
            let _ = this.update(cx, |app, _| {
                if app.prefetch_in_flight_key.as_ref() != Some(&key_task) {
                    return;
                }
                app.prefetch_in_flight_key = None;
                match res {
                    Ok((report, rank, sub_candidates, prefetched_tr_vtt, skip_segments))
                        if rank.best.is_some() =>
                    {
                        app.prefetched_next_episode = Some(PrefetchedEpisodeStreams {
                            key: key_task,
                            report,
                            rank,
                            sub_candidates,
                            prefetched_tr_vtt,
                            skip_segments,
                            fetched_at: Instant::now(),
                        });
                    }
                    _ => {
                        // Clear attempted key on transient failure/empty result so prefetch can retry cleanly
                        app.prefetch_attempted_key = None;
                    }
                }
            });
        })
        .detach();
    }

    fn try_consume_prefetched_episode(
        &mut self,
        season: u32,
        episode: u32,
        ep_id: &str,
    ) -> Option<PrefetchedEpisodeStreams> {
        let meta_id = self
            .detail_meta
            .as_ref()
            .or(self.now_playing_meta.as_ref())?
            .id
            .clone();
        let key = self.build_episode_prefetch_key(&meta_id, season, episode, ep_id);
        let usable = self
            .prefetched_next_episode
            .as_ref()
            .map(|c| is_prefetched_streams_usable(c, &key, Instant::now()))
            .unwrap_or(false);
        if usable {
            self.prefetched_next_episode.take()
        } else {
            None
        }
    }

    pub fn select_episode(
        &mut self,
        season: u32,
        episode: u32,
        ep_id: String,
        cx: &mut Context<Self>,
    ) {
        self.selected_season = season;
        self.selected_episode = Some((season, episode));
        self.selected_video_id = Some(ep_id.clone());

        if let Some(prefetched) = self.try_consume_prefetched_episode(season, episode, &ep_id) {
            self.stream_gen = self.stream_gen.wrapping_add(1);
            self.streams_loading = false;
            self.stream_report = prefetched.report;
            let prefer_bg = self.current_preferred_binge_group(&prefetched.key.meta_id);
            let rank_ctx = self.build_rank_context_for(&ep_id, prefer_bg);
            self.stream_rank = rank_streams_with_context(
                &self.stream_report.streams,
                self.config.stream_profile,
                self.config.preferred_lang,
                self.config.has_debrid,
                &rank_ctx,
            );
            self.stream_data_version = self.stream_data_version.wrapping_add(1);
            self.pending_prefetched_video_id = Some(ep_id);
            self.pending_prefetched_sub_candidates = prefetched.sub_candidates;
            self.pending_prefetched_tr_vtt = prefetched.prefetched_tr_vtt;
            self.pending_prefetched_skip_segments = prefetched.skip_segments;
            if self.pending_autoplay_streams {
                self.pending_autoplay_streams = false;
                self.detail_play_preparing = false;
                if let Some(best) = self.stream_rank.best.clone() {
                    self.play_ranked_stream(best, true, cx);
                    return;
                } else {
                    self.handle_zero_playable_streams_on_autoplay(cx);
                    return;
                }
            }
            cx.notify();
            return;
        }

        self.reload_streams(cx);
    }

    pub fn open_detail_sources(&mut self, cx: &mut Context<Self>) {
        self.open_dropdown = OpenDropdown::None;
        self.close_hover_stage(cx);
        self.detail_sources_scroll.reset();
        self.detail_sources_open = true;
        cx.notify();
    }

    pub fn close_detail_sources(&mut self, cx: &mut Context<Self>) {
        if self.open_dropdown == OpenDropdown::DetailStreamFilter {
            self.open_dropdown = OpenDropdown::None;
        }
        if self.detail_sources_open {
            self.detail_sources_open = false;
            cx.notify();
        }
    }

    pub fn toggle_detail_sources(&mut self, cx: &mut Context<Self>) {
        if self.detail_sources_open {
            self.close_detail_sources(cx);
        } else {
            self.open_detail_sources(cx);
        }
    }

    pub fn play_episode_smart(
        &mut self,
        season: u32,
        episode: u32,
        ep_id: String,
        cx: &mut Context<Self>,
    ) {
        self.open_dropdown = OpenDropdown::None;
        self.detail_sources_open = false;
        let same_ep = self.selected_episode == Some((season, episode));
        let tier0_ready = !self.streams_loading || self.stream_report.tier0_complete;
        if same_ep && tier0_ready && self.stream_rank.best.is_some() {
            self.play_best_stream(cx);
        } else {
            self.pending_autoplay_streams = true;
            self.detail_play_preparing = true;
            if same_ep && self.streams_loading {
                cx.notify();
            } else {
                self.select_episode(season, episode, ep_id, cx);
            }
        }
    }

    pub fn open_sources_for_episode(
        &mut self,
        season: u32,
        episode: u32,
        ep_id: String,
        cx: &mut Context<Self>,
    ) {
        self.open_dropdown = OpenDropdown::None;
        self.close_hover_stage(cx);
        self.detail_sources_open = true;
        self.detail_sources_scroll.reset();
        if self.selected_episode != Some((season, episode)) {
            self.select_episode(season, episode, ep_id, cx);
        } else {
            cx.notify();
        }
    }

    /// Manual `Yenile` click: clears session stream blacklist, dead-addon circuit breaker
    /// cooldowns, and RAM stream cache so every addon is freshly retried.
    pub fn reload_streams_manual(&mut self, cx: &mut Context<Self>) {
        self.session_failed_streams.clear();
        self.player_zero_streams = false;
        reset_addon_circuit_breaker();
        self.invalidate_next_episode_prefetch();
        let Some(meta) = self.detail_meta.as_ref() else {
            return;
        };
        let media_type = meta.media_type.clone();
        let video_id = self
            .selected_video_id
            .clone()
            .unwrap_or_else(|| meta.id.clone());
        self.load_streams_for_target(media_type, video_id, true, cx);
    }

    pub fn reload_streams(&mut self, cx: &mut Context<Self>) {
        let Some(meta) = self.detail_meta.as_ref() else {
            return;
        };
        let media_type = meta.media_type.clone();
        let video_id = self
            .selected_video_id
            .clone()
            .unwrap_or_else(|| meta.id.clone());
        self.load_streams_for_target(media_type, video_id, false, cx);
    }

    /// Loads ranked streams for `(media_type, video_id)` with 5-min 40-entry RAM cache,
    /// context-aware ranking (`RankContext`), Two-Wave progressive updates, and Wave-0
    /// (`tier0_complete`) autoplay trigger guarded on matching route & target video ID.
    pub fn load_streams_for_target(
        &mut self,
        media_type: String,
        video_id: String,
        bypass_cache: bool,
        cx: &mut Context<Self>,
    ) {
        let addons = self.session.stream_addons();
        let profile = self.config.stream_profile;
        let lang = self.config.preferred_lang;
        let include_debrid = self.config.has_debrid;
        let target_meta_id = video_id
            .split(':')
            .next()
            .unwrap_or(video_id.as_str())
            .to_string();
        let prefer_binge = self.current_preferred_binge_group(&target_meta_id);
        let rank_ctx = self.build_rank_context_for(&video_id, prefer_binge);
        let cache_key = StreamCacheKey {
            media_type: media_type.clone(),
            video_id: video_id.clone(),
            has_debrid: include_debrid,
            stream_profile: profile,
            preferred_lang: lang,
        };

        if !bypass_cache {
            if let Some((cached_report, _)) =
                stream_ram_cache_get(&mut self.stream_ram_cache, &cache_key, Instant::now())
            {
                let fresh_rank = rank_streams_with_context(
                    &cached_report.streams,
                    profile,
                    lang,
                    include_debrid,
                    &rank_ctx,
                );
                self.stream_gen = self.stream_gen.wrapping_add(1);
                self.streams_loading = false;
                self.stream_report = cached_report;
                self.stream_rank = fresh_rank;
                self.stream_data_version = self.stream_data_version.wrapping_add(1);
                let on_matching_route = matches!(
                    &self.route,
                    Route::Detail { id, .. } if id == &target_meta_id
                ) || (matches!(self.route, Route::Player)
                    && self
                        .now_playing_meta
                        .as_ref()
                        .map(|m| m.id.as_str())
                        == Some(target_meta_id.as_str()));
                if self.pending_autoplay_streams && on_matching_route && self.detail_meta.is_some()
                {
                    if let Some(best) = self.stream_rank.best.clone() {
                        self.pending_autoplay_streams = false;
                        self.detail_play_preparing = false;
                        self.play_ranked_stream(best, true, cx);
                        return;
                    } else {
                        self.handle_zero_playable_streams_on_autoplay(cx);
                        return;
                    }
                }
                cx.notify();
                return;
            }
        }

        self.stream_gen = self.stream_gen.wrapping_add(1);
        let gen = self.stream_gen;
        self.streams_loading = true;
        self.player_zero_streams = false;
        self.stream_report = AddonStreamFetchReport::default();
        self.stream_rank = StreamRankResult::default();
        self.stream_data_version = self.stream_data_version.wrapping_add(1);
        cx.notify();

        let client = self.client.clone();
        let (tx, mut rx) =
            futures::channel::mpsc::unbounded::<(AddonStreamFetchReport, StreamRankResult, bool)>();
        let tx_partial = tx.clone();
        let video_id_for_guard = video_id.clone();
        let rank_ctx_partial = rank_ctx.clone();

        crate::tokio_handle().spawn(async move {
            let final_report = client
                .fetch_streams_progressive_filtered(
                    &addons,
                    &media_type,
                    &video_id,
                    include_debrid,
                    move |partial| {
                        let ranked = rank_streams_with_context(
                            &partial.streams,
                            profile,
                            lang,
                            include_debrid,
                            &rank_ctx_partial,
                        );
                        let _ = tx_partial.unbounded_send((partial, ranked, false));
                    },
                )
                .await;
            let ranked = rank_streams_with_context(
                &final_report.streams,
                profile,
                lang,
                include_debrid,
                &rank_ctx,
            );
            let _ = tx.unbounded_send((final_report, ranked, true));
        });

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            while let Some((report, ranked, is_final)) = rx.next().await {
                let keep_going = this
                    .update(cx, |app, cx| {
                        if app.stream_gen != gen {
                            return false;
                        }
                        let tier0_done = report.tier0_complete;
                        app.stream_report = report;
                        app.stream_rank = ranked;
                        app.stream_data_version = app.stream_data_version.wrapping_add(1);
                        if is_final {
                            app.streams_loading = false;
                            if !app.stream_report.streams.is_empty() {
                                stream_ram_cache_insert(
                                    &mut app.stream_ram_cache,
                                    cache_key.clone(),
                                    app.stream_report.clone(),
                                    app.stream_rank.clone(),
                                    Instant::now(),
                                );
                            }
                        }

                        let on_matching_target = (matches!(
                            &app.route,
                            Route::Detail { id, .. } if id == &target_meta_id
                        ) || (matches!(app.route, Route::Player)
                            && app
                                .now_playing_meta
                                .as_ref()
                                .map(|m| m.id.as_str())
                                == Some(target_meta_id.as_str())))
                            && app.selected_video_id.as_deref() == Some(video_id_for_guard.as_str());

                        // Wave-0 Jet-Start Autoplay: wait for `tier0_complete` (or all addons done)
                        // so Torrentio/Comet/MediaFusion are never skipped, and guard route/target!
                        if app.pending_autoplay_streams && (tier0_done || is_final) {
                            if !on_matching_target {
                                app.pending_autoplay_streams = false;
                                app.detail_play_preparing = false;
                            } else if app.detail_meta.is_some() {
                                if let Some(best) = app.stream_rank.best.clone() {
                                    app.pending_autoplay_streams = false;
                                    app.detail_play_preparing = false;
                                    app.play_ranked_stream(best, true, cx);
                                    // Keep draining Wave-1 quietly to hydrate Sources drawer & RAM cache
                                    return !is_final;
                                } else if is_final {
                                    app.handle_zero_playable_streams_on_autoplay(cx);
                                    return false;
                                }
                            }
                        } else if is_final
                            && app.stream_rank.best.is_none()
                            && matches!(app.route, Route::Player)
                            && app.player_recovery_open
                        {
                            app.player_zero_streams = true;
                        }

                        cx.notify();
                        !is_final
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn set_stream_filter(&mut self, filter: StreamFilter, cx: &mut Context<Self>) {
        self.stream_filter.filter = filter;
        cx.notify();
    }

    pub fn toggle_clean_streams(&mut self, cx: &mut Context<Self>) {
        self.stream_filter.clean_only = !self.stream_filter.clean_only;
        cx.notify();
    }

    pub fn toggle_has_debrid(&mut self, cx: &mut Context<Self>) {
        let next = !self.config.has_debrid;
        self.config.has_debrid = next;
        self.invalidate_next_episode_prefetch();
        if !next && self.stream_filter.filter == StreamFilter::CachedInstant {
            self.stream_filter.filter = StreamFilter::All;
        }
        self.persist_config_async();

        if !self.stream_report.streams.is_empty() {
            let vid = self.selected_video_id.clone().unwrap_or_default();
            let meta_id = self
                .detail_meta
                .as_ref()
                .or(self.now_playing_meta.as_ref())
                .map(|m| m.id.clone())
                .unwrap_or_default();
            let prefer_bg = self.current_preferred_binge_group(&meta_id);
            let rank_ctx = self.build_rank_context_for(&vid, prefer_bg);
            self.stream_rank = rank_streams_with_context(
                &self.stream_report.streams,
                self.config.stream_profile,
                self.config.preferred_lang,
                next,
                &rank_ctx,
            );
            self.stream_data_version = self.stream_data_version.wrapping_add(1);
        }

        self.show_toast(
            if next {
                "Debrid kaynakları (RD+/AD+/TB+) etkinleştirildi"
            } else {
                "Debrid kaynakları gizlendi · Yalnızca ücretsiz P2P/HTTP"
            },
            false,
            cx,
        );

        if matches!(self.route, Route::Detail { .. }) && self.detail_meta.is_some() {
            self.reload_streams(cx);
        }
    }

    // ========================================================================
    // SMART AUTO-PLAY, FAILOVER & NATIVE LIBMPV CONTROL
    // ========================================================================

    /// 1-click Home `"Devam Et"` resume play action:
    /// Opens player/detail flow for the saved episode (or auto-advances to next episode when
    /// `ratio >= 0.92`) and auto-plays with saved `pending_resume_pos`.
    pub fn resume_continue_watching_item(&mut self, item: &MetaSummary, cx: &mut Context<Self>) {
        if !self.libmpv_available {
            self.request_libmpv_bootstrap_for_playback(
                PendingPlaybackAction::ResumeContinueWatching(item.clone()),
                cx,
            );
            return;
        }
        if item.media_type.eq_ignore_ascii_case("series") {
            let cached = StremioClient::cached_meta_detail(&item.media_type, &item.id).or_else(
                || {
                    self.detail_meta
                        .as_ref()
                        .filter(|d| d.id == item.id)
                        .cloned()
                },
            );
            if let Some(detail) = cached {
                if let Some(ep) = pick_initial_series_episode(&detail, &self.library) {
                    let s = ep.season;
                    let e = ep.episode;
                    let ep_id = ep.id.clone();
                    self.pending_resume_pos =
                        compute_library_resume_pos(&self.library, &item.id, Some(s), Some(e));
                    let already_loaded = self
                        .detail_meta
                        .as_ref()
                        .map(|m| m.id == item.id && m.media_type.eq_ignore_ascii_case("series"))
                        .unwrap_or(false);
                    if already_loaded
                        && self.selected_episode == Some((s, e))
                        && (!self.streams_loading || self.stream_report.tier0_complete)
                        && self.stream_rank.best.is_some()
                    {
                        self.play_best_stream(cx);
                        return;
                    }
                    self.open_detail_internal(
                        item.media_type.clone(),
                        item.id.clone(),
                        true,
                        true,
                        Some((s, e, ep_id)),
                        cx,
                    );
                    return;
                }
            }
            self.open_detail_internal(
                item.media_type.clone(),
                item.id.clone(),
                true,
                true,
                None,
                cx,
            );
        } else {
            self.pending_resume_pos =
                compute_library_resume_pos(&self.library, &item.id, None, None);
            self.play_meta_smart(item.media_type.clone(), item.id.clone(), cx);
        }
    }

    pub fn play_meta_smart(&mut self, media_type: String, id: String, cx: &mut Context<Self>) {
        if !self.libmpv_available {
            self.request_libmpv_bootstrap_for_playback(
                PendingPlaybackAction::PlayMetaSmart { media_type, id },
                cx,
            );
            return;
        }
        let already_loaded = self
            .detail_meta
            .as_ref()
            .map(|m| m.id == id && m.media_type == media_type)
            .unwrap_or(false);
        if already_loaded {
            if (!self.streams_loading || self.stream_report.tier0_complete)
                && self.stream_rank.best.is_some()
            {
                if let Some(best) = self.stream_rank.best.clone() {
                    self.detail_play_preparing = false;
                    self.play_ranked_stream(best, true, cx);
                    return;
                }
            }
            self.play_best_stream(cx);
            return;
        }
        self.open_detail_internal(media_type, id, true, true, None, cx);
    }

    pub fn play_best_stream(&mut self, cx: &mut Context<Self>) {
        if !self.libmpv_available {
            self.request_libmpv_bootstrap_for_playback(PendingPlaybackAction::PlayBestStream, cx);
            return;
        }
        // Wait for Wave-0 (`tier0_complete`) while streams are actively scanning so Torrentio/Comet/MediaFusion aren't skipped!
        if self.streams_loading && !self.stream_report.tier0_complete {
            self.pending_autoplay_streams = true;
            self.detail_play_preparing = true;
            cx.notify();
            return;
        }
        if let Some(best) = self.stream_rank.best.clone() {
            self.pending_autoplay_streams = false;
            self.detail_play_preparing = false;
            self.play_ranked_stream(best, true, cx);
        } else if self.streams_loading {
            self.pending_autoplay_streams = true;
            self.detail_play_preparing = true;
            cx.notify();
        } else {
            self.pending_autoplay_streams = true;
            self.detail_play_preparing = true;
            self.reload_streams(cx);
        }
    }

    fn flush_finishing_episode_progress(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase
            || self.playing_trailer
            || !self.mpv_state.first_frame_ready
            || self.pending_resume_pos.is_some()
            || self.mpv_state.duration <= 30.0
        {
            return;
        }
        let Some(meta) = self.now_playing_meta.clone() else {
            return;
        };
        let (s, e) = self
            .now_playing_episode
            .as_ref()
            .map(|ep| (Some(ep.season), Some(ep.episode)))
            .unwrap_or((None, None));
        let ratio = self.mpv_state.time_pos / self.mpv_state.duration;
        let saved_pos = if ratio >= 0.88 || self.mpv_state.eof_reached {
            self.mpv_state.duration
        } else if self.mpv_state.time_pos > 2.0 {
            self.mpv_state.time_pos
        } else {
            return;
        };
        if let Some(entry) = self.library.update_playback_progress(
            &meta.id,
            &meta.media_type,
            &meta.name,
            meta.poster.clone(),
            meta.background.clone(),
            s,
            e,
            saved_pos,
            self.mpv_state.duration,
        ) {
            self.persist_library_async();
            self.push_entry_to_stremio_cloud(&entry, false, cx);
            self.last_progress_save = Instant::now();
        }
    }

    pub fn next_episode_info(&self) -> Option<(u32, u32, String)> {
        let meta = self.now_playing_meta.as_ref()?;
        let cur = self.now_playing_episode.as_ref()?;
        let next = meta.next_episode(cur.season, cur.episode)?;
        Some((next.season, next.episode, next.title.clone()))
    }

    pub fn prev_episode_info(&self) -> Option<(u32, u32, String)> {
        let meta = self.now_playing_meta.as_ref()?;
        let cur = self.now_playing_episode.as_ref()?;
        let prev = meta
            .episodes
            .iter()
            .filter(|e| {
                (e.season == cur.season && e.episode < cur.episode)
                    || (e.season > 0 && e.season < cur.season)
            })
            .max_by_key(|e| (e.season, e.episode))?;
        Some((prev.season, prev.episode, prev.title.clone()))
    }

    pub fn play_next_episode(&mut self, cx: &mut Context<Self>) {
        let next = self.now_playing_meta.as_ref().and_then(|meta| {
            let cur = self.now_playing_episode.as_ref()?;
            meta.next_episode(cur.season, cur.episode).cloned()
        });
        let Some(ep) = next else {
            return;
        };
        self.flush_finishing_episode_progress(cx);
        if let Some(meta) = self.now_playing_meta.clone() {
            self.detail_meta = Some(meta);
        }
        self.reset_episode_subtitle_state();
        self.pending_resume_pos = None;
        self.player_recovery_open = false;
        self.player_zero_streams = false;
        self.up_next_dismissed = false;
        self.pending_autoplay_streams = true;
        self.now_playing_episode = Some(ep.clone());
        self.close_all_player_popovers();
        self.show_player_osd(
            format!("Sıradaki bölüm · S{} E{}", ep.season, ep.episode),
            cx,
        );
        self.select_episode(ep.season, ep.episode, ep.id, cx);
    }

    pub fn play_prev_episode(&mut self, cx: &mut Context<Self>) {
        let Some((season, episode, _)) = self.prev_episode_info() else {
            return;
        };
        self.play_episode_from_player(season, episode, cx);
    }

    /// Public episode switcher inside `Route::Player` for Wave 3 UI.
    pub fn switch_player_episode(&mut self, season: u32, episode: u32, cx: &mut Context<Self>) {
        self.play_episode_from_player(season, episode, cx);
    }

    /// Selects an episode cleanly inside `Route::Player`, closes popovers, fetches streams,
    /// and auto-plays the best ranked source without ever leaving the Cinema Player.
    pub fn play_episode_from_player(
        &mut self,
        season: u32,
        episode: u32,
        cx: &mut Context<Self>,
    ) {
        let meta = self
            .now_playing_meta
            .clone()
            .or_else(|| self.detail_meta.clone());
        let Some(meta) = meta else {
            return;
        };
        let Some(ep) = meta
            .episodes
            .iter()
            .find(|e| e.season == season && e.episode == episode)
            .cloned()
        else {
            return;
        };
        self.flush_finishing_episode_progress(cx);
        self.reset_episode_subtitle_state();
        self.pending_resume_pos = None;
        self.player_recovery_open = false;
        self.player_zero_streams = false;
        self.detail_meta = Some(meta.clone());
        self.now_playing_meta = Some(meta);
        self.now_playing_episode = Some(ep.clone());
        self.playing_trailer = false;
        self.trailer_source_label = None;
        self.up_next_dismissed = false;
        self.pending_autoplay_streams = true;
        self.close_all_player_popovers();
        self.show_player_osd(format!("S{season} E{episode} yükleniyor..."), cx);
        self.select_episode(ep.season, ep.episode, ep.id, cx);
    }

    /// Immediately skips the currently connecting failover candidate or advances to the next
    /// ranked stream candidate when playback is stalled.
    pub fn skip_to_next_stream_candidate(&mut self, cx: &mut Context<Self>) {
        if self.mpv_state.failover.active {
            self.mpv.skip_current_failover_candidate();
            self.wake_player_hud(cx);
            cx.notify();
            return;
        }
        if self.has_next_fallback_stream() {
            self.try_next_fallback_stream(cx);
        } else {
            self.open_player_recovery_overlay(cx);
        }
    }

    pub fn open_player_recovery_overlay(&mut self, cx: &mut Context<Self>) {
        self.close_all_player_popovers();
        self.player_recovery_open = true;
        self.hud_visible = true;
        cx.notify();
    }

    pub fn close_player_recovery_overlay(&mut self, cx: &mut Context<Self>) {
        if self.player_recovery_open {
            self.player_recovery_open = false;
            if matches!(self.route, Route::Player) {
                self.wake_player_hud(cx);
            }
            cx.notify();
        }
    }

    pub fn retry_auto_failover_from_recovery(&mut self, cx: &mut Context<Self>) {
        if self.stream_report.streams.is_empty() {
            self.pending_autoplay_streams = true;
            self.player_recovery_open = false;
            self.refresh_streams_in_player(cx);
            return;
        }
        let vid = self
            .now_playing_episode
            .as_ref()
            .map(|e| e.id.clone())
            .or_else(|| self.selected_video_id.clone())
            .or_else(|| self.now_playing_meta.as_ref().map(|m| m.id.clone()))
            .unwrap_or_default();
        let meta_id = self
            .now_playing_meta
            .as_ref()
            .or(self.detail_meta.as_ref())
            .map(|m| m.id.clone())
            .unwrap_or_default();
        let prefer_bg = self.current_preferred_binge_group(&meta_id);
        let mut rank_ctx = self.build_rank_context_for(&vid, prefer_bg.clone());
        let mut fresh_rank = rank_streams_with_context(
            &self.stream_report.streams,
            self.config.stream_profile,
            self.config.preferred_lang,
            self.config.has_debrid,
            &rank_ctx,
        );
        // If all streams were blacklisted, clear session blacklist and retry fresh
        let all_blacklisted = fresh_rank.best.as_ref().map(|b| {
            rank_ctx
                .blacklisted_keys
                .contains(&stream_blacklist_key(&b.stream))
        });
        if all_blacklisted == Some(true) || fresh_rank.best.is_none() {
            self.session_failed_streams.clear();
            rank_ctx = self.build_rank_context_for(&vid, prefer_bg);
            fresh_rank = rank_streams_with_context(
                &self.stream_report.streams,
                self.config.stream_profile,
                self.config.preferred_lang,
                self.config.has_debrid,
                &rank_ctx,
            );
        }
        self.stream_rank = fresh_rank;
        self.stream_data_version = self.stream_data_version.wrapping_add(1);

        if let Some(best) = self.stream_rank.best.clone() {
            self.player_recovery_open = false;
            self.player_zero_streams = false;
            self.play_ranked_stream(best, true, cx);
        } else {
            self.player_zero_streams = true;
            self.player_recovery_open = true;
            self.show_toast("Yeniden denenecek oynatılabilir kaynak bulunamadı", true, cx);
        }
    }

    pub fn refresh_streams_in_player(&mut self, cx: &mut Context<Self>) {
        self.session_failed_streams.clear();
        self.player_zero_streams = false;
        reset_addon_circuit_breaker();
        self.invalidate_next_episode_prefetch();
        let Some(meta) = self
            .now_playing_meta
            .clone()
            .or_else(|| self.detail_meta.clone())
        else {
            return;
        };
        self.detail_meta = Some(meta.clone());
        let video_id = self
            .now_playing_episode
            .as_ref()
            .map(|e| e.id.clone())
            .or_else(|| self.selected_video_id.clone())
            .unwrap_or_else(|| meta.id.clone());
        self.selected_video_id = Some(video_id.clone());
        self.load_streams_for_target(meta.media_type, video_id, true, cx);
    }

    /// Returns the 0-based index into `self.stream_rank.ranked` matching the currently playing source.
    pub fn active_stream_ranked_index(&self) -> Option<usize> {
        if let Some(active) = self.now_playing_stream.as_ref() {
            if let Some(pos) = self.stream_rank.ranked.iter().position(|cand| {
                let same_url =
                    active.stream.url.is_some() && active.stream.url == cand.stream.url;
                let same_hash = active.stream.info_hash.is_some()
                    && active.stream.info_hash == cand.stream.info_hash
                    && active.stream.file_idx == cand.stream.file_idx
                    && active.stream.addon_id == cand.stream.addon_id;
                same_url || same_hash
            }) {
                return Some(pos);
            }
            if let Some(pos) = self.stream_rank.ranked.iter().position(|cand| {
                cand.index == active.index
                    && cand.stream.addon_id == active.stream.addon_id
                    && cand.meta.release_title == active.meta.release_title
            }) {
                return Some(pos);
            }
        }
        if let Some(url) = self.mpv_state.active_url.as_deref() {
            if let Some(pos) = self
                .stream_rank
                .ranked
                .iter()
                .position(|cand| cand.stream.url.as_deref() == Some(url))
            {
                return Some(pos);
            }
        }
        None
    }

    /// Hot-swaps active playback to `self.stream_rank.ranked[ranked_idx]` without leaving
    /// `Route::Player`, preserving the current resume timestamp when playing the same title.
    pub fn switch_player_stream_index(&mut self, ranked_idx: usize, cx: &mut Context<Self>) {
        let Some(ranked) = self.stream_rank.ranked.get(ranked_idx).cloned() else {
            return;
        };
        if self.detail_meta.is_none() {
            self.detail_meta = self.now_playing_meta.clone();
        }
        let resume_pos = if !self.playing_trailer
            && self.mpv_state.time_pos > 5.0
            && self.mpv_state.duration > 30.0
            && (self.mpv_state.duration - self.mpv_state.time_pos) > 10.0
        {
            Some(self.mpv_state.time_pos)
        } else {
            None
        };
        self.player_sources_open = false;
        self.show_player_osd("Kaynak değiştiriliyor...", cx);
        self.play_ranked_stream_internal(ranked, false, resume_pos, cx);
    }

    pub fn has_next_fallback_stream(&self) -> bool {
        if self.stream_rank.ranked.len() < 2 {
            return false;
        }
        let next_idx = self
            .active_stream_ranked_index()
            .map(|idx| idx + 1)
            .unwrap_or(0);
        next_idx < self.stream_rank.ranked.len()
    }

    pub fn try_next_fallback_stream(&mut self, cx: &mut Context<Self>) {
        if self.stream_rank.ranked.is_empty() {
            self.show_player_osd("Denenebilecek başka kaynak yok", cx);
            return;
        }
        let next_idx = self
            .active_stream_ranked_index()
            .map(|idx| idx + 1)
            .unwrap_or(0);
        if next_idx < self.stream_rank.ranked.len() {
            self.switch_player_stream_index(next_idx, cx);
        } else {
            self.show_player_osd("Tüm kaynaklar denendi", cx);
        }
    }

    pub fn adjust_volume_by_wheel(&mut self, delta_y_px: f32, cx: &mut Context<Self>) {
        if !delta_y_px.is_finite() || delta_y_px.abs() < 0.01 {
            return;
        }
        let step = if delta_y_px > 0.0 { 5.0 } else { -5.0 };
        self.wake_player_hud(cx);
        self.mpv_adjust_volume(step, cx);
    }

    pub fn toggle_always_on_top(&mut self, cx: &mut Context<Self>) {
        let next = !self.always_on_top;
        let hwnd = self
            .gpui_hwnd
            .or_else(crate::player::discover_gpui_hwnd_on_current_thread);
        if let Some(h) = hwnd {
            self.gpui_hwnd = Some(h);
            let _ = crate::player::video_host::set_window_always_on_top(h, next);
        }
        self.always_on_top = next;
        let msg = if next {
            "Her Zaman Üstte: Açık"
        } else {
            "Her Zaman Üstte: Kapalı"
        };
        if matches!(self.route, Route::Player) {
            self.wake_player_hud(cx);
            self.show_player_osd(msg, cx);
        } else {
            self.show_toast(msg, false, cx);
        }
    }

    pub fn toggle_pip_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip_mode {
            self.exit_pip_mode_if_active(Some(window), cx);
            return;
        }
        if !matches!(self.route, Route::Player) && !self.has_active_playback_session() {
            self.show_toast("Mini oynatıcı yalnızca video oynatırken açılır", false, cx);
            return;
        }
        if window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.close_all_player_popovers();
        let hwnd = self
            .gpui_hwnd
            .or_else(crate::player::discover_gpui_hwnd_on_current_thread);
        if let Some(h) = hwnd {
            self.gpui_hwnd = Some(h);
            if let Some(restore) = enter_pip_mode(h, self.always_on_top) {
                self.pip_restore = Some(restore);
                self.pip_mode = true;
                self.always_on_top = true;
                self.show_player_osd("Mini Oynatıcı (PiP)", cx);
                return;
            }
        }
        self.show_toast("Mini oynatıcı penceresi başlatılamadı", true, cx);
    }

    pub fn exit_pip_mode_if_active(
        &mut self,
        _window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if !self.pip_mode {
            return;
        }
        let restore = self.pip_restore.take();
        self.pip_mode = false;
        if let (Some(hwnd), Some(ref state)) = (self.gpui_hwnd, &restore) {
            exit_pip_mode(hwnd, state);
            self.always_on_top = state.was_always_on_top;
        }
        if matches!(self.route, Route::Player) {
            self.wake_player_hud(cx);
            self.show_player_osd("Normal Pencere", cx);
        } else {
            cx.notify();
        }
    }

    pub fn start_pip_window_drag(&self) {
        if self.pip_mode {
            if let Some(hwnd) = self.gpui_hwnd {
                begin_pip_window_drag(hwnd);
            }
        }
    }

    pub fn set_sleep_timer(&mut self, mode: SleepTimerMode, cx: &mut Context<Self>) {
        self.sleep_timer_gen = self.sleep_timer_gen.wrapping_add(1);
        let gen = self.sleep_timer_gen;
        self.last_sleep_countdown_sec = None;
        match mode {
            SleepTimerMode::Off => {
                self.sleep_timer_mode = SleepTimerMode::Off;
                self.sleep_timer_deadline = None;
                self.show_feedback("Uyku zamanlayıcısı kapatıldı", false, cx);
            }
            SleepTimerMode::EndOfEpisode => {
                self.sleep_timer_mode = SleepTimerMode::EndOfEpisode;
                self.sleep_timer_deadline = None;
                self.up_next_countdown_started_at = None;
                self.show_feedback("Uyku zamanlayıcısı: Bölüm sonunda duraklat", false, cx);
            }
            SleepTimerMode::Minutes(mins) => {
                let clamped = mins.clamp(1, 360);
                let total_secs = u64::from(clamped) * 60;
                self.sleep_timer_mode = SleepTimerMode::Minutes(clamped);
                self.sleep_timer_deadline = Some(Instant::now() + Duration::from_secs(total_secs));
                self.show_feedback(format!("Uyku zamanlayıcısı: {clamped} dk"), false, cx);
                self.spawn_sleep_timer_deadline_wakeup(gen, total_secs, cx);
            }
        }
    }

    pub fn extend_sleep_timer_15m(&mut self, cx: &mut Context<Self>) {
        self.sleep_timer_gen = self.sleep_timer_gen.wrapping_add(1);
        let gen = self.sleep_timer_gen;
        let now = Instant::now();
        let base = self
            .sleep_timer_deadline
            .filter(|&dl| dl > now)
            .unwrap_or(now);
        let next_deadline = base + Duration::from_secs(15 * 60);
        let rem_secs = next_deadline.saturating_duration_since(now).as_secs();
        let rem_mins = ((rem_secs + 59) / 60).max(1) as u32;
        self.sleep_timer_mode = SleepTimerMode::Minutes(rem_mins);
        self.sleep_timer_deadline = Some(next_deadline);
        self.last_sleep_countdown_sec = None;
        self.show_feedback("Uyku zamanlayıcısı +15 dk uzatıldı", false, cx);
        self.spawn_sleep_timer_deadline_wakeup(gen, rem_secs, cx);
    }

    fn spawn_sleep_timer_deadline_wakeup(
        &self,
        gen: u64,
        total_secs: u64,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            if total_secs > 15 {
                let wait_until_pill = total_secs - 15;
                let _ = crate::tokio_handle()
                    .spawn(async move {
                        tokio::time::sleep(Duration::from_secs(wait_until_pill)).await;
                    })
                    .await;
                let still_active = this
                    .update(cx, |app, cx| {
                        if app.sleep_timer_gen == gen {
                            cx.notify();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !still_active {
                    return;
                }
            }
            let final_wait = total_secs.min(15);
            for _ in 0..=final_wait {
                let _ = crate::tokio_handle()
                    .spawn(async {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    })
                    .await;
                let done = this
                    .update(cx, |app, cx| {
                        if app.sleep_timer_gen != gen {
                            return true;
                        }
                        if let Some(dl) = app.sleep_timer_deadline {
                            if Instant::now() >= dl {
                                app.trigger_sleep_timer_expiry(
                                    "Uyku zamanlayıcısı doldu — oynatma duraklatıldı",
                                    cx,
                                );
                                return true;
                            }
                            cx.notify();
                            false
                        } else {
                            true
                        }
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn sleep_timer_remaining_secs(&self) -> Option<u64> {
        match self.sleep_timer_mode {
            SleepTimerMode::Off => None,
            SleepTimerMode::Minutes(_) => self
                .sleep_timer_deadline
                .map(|dl| dl.saturating_duration_since(Instant::now()).as_secs()),
            SleepTimerMode::EndOfEpisode => {
                if self.mpv_state.duration > 30.0 {
                    Some(
                        (self.mpv_state.duration - self.mpv_state.time_pos.max(0.0))
                            .max(0.0)
                            .ceil() as u64,
                    )
                } else {
                    None
                }
            }
        }
    }

    /// Apple TV+ "Ne Dedi?" (`R` key): rewinds 10 seconds and, if subtitles are currently
    /// hidden while a subtitle track exists, temporarily turns them on for 15 seconds.
    pub fn what_did_they_say(&mut self, cx: &mut Context<Self>) {
        let _ = self.mpv.seek_relative(-10.0);
        self.wake_player_hud(cx);
        let has_sub_track = self.mpv_state.active_sid.is_some()
            || self
                .mpv_state
                .tracks
                .iter()
                .any(|t| t.track_type == "sub");
        if !self.mpv_state.sub_visibility && has_sub_track {
            let _ = self.mpv.set_sub_visibility(true);
            self.mpv_state.sub_visibility = true;
            self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
            self.temp_sub_restore_hidden = true;
            let gen = self.temp_sub_gen;
            self.show_player_osd("Ne Dedi? -10 sn · Altyazı 15 sn açık", cx);

            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                let _ = crate::tokio_handle()
                    .spawn(async {
                        tokio::time::sleep(Duration::from_secs(15)).await;
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.temp_sub_gen == gen && app.temp_sub_restore_hidden {
                        app.temp_sub_restore_hidden = false;
                        let _ = app.mpv.set_sub_visibility(false);
                        app.mpv_state.sub_visibility = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        } else {
            self.show_player_osd("Ne Dedi? -10 sn", cx);
        }
    }

    // ========================================================================
    // FULL-WINDOW CINEMA PLAYER ROUTE, HUD AUTO-HIDE, DRAG-SEEK & POPOVERS
    // ========================================================================

    pub fn enter_player_route(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let mut window_opt = window;
        self.open_dropdown = OpenDropdown::None;
        self.reset_detail_sources_state();
        self.close_hover_stage(cx);
        self.stop_preview_trailer(window_opt.as_deref_mut(), cx);
        if !matches!(self.route, Route::Player) {
            self.pre_player_route = self.route.clone();
        }
        let _ = self.mpv.attach_gpui_window();
        self.route = Route::Player;
        self.active_input = ActiveInput::None;
        self.input_select_all = false;
        self.up_next_dismissed = false;
        self.up_next_countdown_started_at = None;
        self.hud_visible = true;
        self.wake_player_hud(cx);
        if self.mpv.is_gpu_direct_surface() {
            if let Some(w) = window_opt.as_deref_mut() {
                if !self.window_bg_transparent {
                    w.set_background_appearance(WindowBackgroundAppearance::Transparent);
                    self.window_bg_transparent = true;
                }
            }
            self.sync_video_host_visible(true);
        }
        if let Some(w) = window_opt {
            w.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub fn exit_player_to_previous(
        &mut self,
        window: Option<&mut Window>,
        stop_playback: bool,
        cx: &mut Context<Self>,
    ) {
        // Flush live playback progress BEFORE stopping libmpv so mid-episode exits never lose position
        // (strictly gated on `first_frame_ready && pending_resume_pos.is_none()` so pre-frame exits never zero saved progress!)
        if !self.demo_showcase
            && !self.playing_trailer
            && self.mpv_state.first_frame_ready
            && self.pending_resume_pos.is_none()
            && self.mpv_state.duration > 30.0
            && self.mpv_state.time_pos > 2.0
        {
            if let Some(meta) = self.now_playing_meta.clone() {
                let (s, e) = self
                    .now_playing_episode
                    .as_ref()
                    .map(|ep| (Some(ep.season), Some(ep.episode)))
                    .unwrap_or((None, None));
                if let Some(entry) = self.library.update_playback_progress(
                    &meta.id,
                    &meta.media_type,
                    &meta.name,
                    meta.poster.clone(),
                    meta.background.clone(),
                    s,
                    e,
                    self.mpv_state.time_pos,
                    self.mpv_state.duration,
                ) {
                    self.persist_library_async();
                    self.push_entry_to_stremio_cloud(&entry, false, cx);
                    self.last_progress_save = Instant::now();
                }
            }
        }

        self.cancel_pending_playback_and_subtitle_tasks();
        self.pending_resume_pos = None;

        let mut window_opt = window;
        self.exit_pip_mode_if_active(window_opt.as_deref_mut(), cx);
        if let Some(w) = window_opt.as_deref() {
            if w.is_fullscreen() {
                w.toggle_fullscreen();
            }
        }
        self.close_player_popovers(cx);
        self.dragging_seek = false;
        self.dragging_volume = false;
        self.seek_preview_ratio = None;
        self.seek_hover_ratio = None;
        self.demo_player_mode = None;
        self.demo_chapters_override = None;
        self.hud_pinned_for_demo = false;
        self.playing_trailer = false;
        self.trailer_source_label = None;
        self.player_osd = None;
        self.up_next_countdown_started_at = None;
        self.pause_xray_gen = self.pause_xray_gen.wrapping_add(1);
        self.sync_video_host_visible(false);
        if let Some(w) = window_opt.as_deref_mut() {
            if self.window_bg_transparent {
                w.set_background_appearance(WindowBackgroundAppearance::Opaque);
                self.window_bg_transparent = false;
            }
        }

        if stop_playback {
            self.reset_episode_subtitle_state();
            self.mpv.cancel_failover();
            let _ = self.mpv.stop();
            self.mpv.clear_frame();
            self.active_failover_streams.clear();
            self.last_failover_osd_idx = None;
            self.evict_active_video_frame(window_opt.as_deref_mut(), cx);
            self.player_bar_expanded = false;
        }

        let target = if matches!(self.pre_player_route, Route::Player) {
            Route::Home
        } else {
            self.pre_player_route.clone()
        };
        self.disarm_hover_for_route();
        self.route = target;
        if matches!(self.route, Route::Search) {
            self.prepare_enter_search_route(window_opt, cx);
        } else {
            self.clear_top_search_focus();
        }
        cx.notify();
    }

    fn player_settings_sync_state(&self) -> PlayerSettingsSyncState {
        PlayerSettingsSyncState {
            player_settings_open: self.player_settings_open,
            player_settings_page: self.player_settings_page,
            shader_popover_open: self.shader_popover_open,
            audio_popover_open: self.audio_popover_open,
        }
    }

    fn apply_player_settings_sync_state(&mut self, state: PlayerSettingsSyncState) {
        self.player_settings_open = state.player_settings_open;
        self.player_settings_page = state.player_settings_page;
        self.shader_popover_open = state.shader_popover_open;
        self.audio_popover_open = state.audio_popover_open;
    }

    pub fn any_player_popover_open(&self) -> bool {
        self.sub_studio_open
            || self.audio_popover_open
            || self.shader_popover_open
            || self.player_settings_open
            || self.player_episodes_open
            || self.player_sources_open
            || self.player_shortcuts_open
    }

    pub fn close_all_player_popovers(&mut self) {
        self.sub_studio_open = false;
        self.audio_popover_open = false;
        self.shader_popover_open = false;
        self.player_settings_open = false;
        self.player_settings_page = PlayerSettingsPage::Root;
        self.xray_open = false;
        self.player_episodes_open = false;
        self.player_sources_open = false;
        self.player_shortcuts_open = false;
    }

    pub fn is_hud_effectively_visible(&self) -> bool {
        self.hud_visible
            || self.hud_pinned_for_demo
            || self.mpv_state.paused
            || self.mpv_state.buffering
            || !self.has_active_player_video()
            || !self.mpv_state.playing
            || self.any_player_popover_open()
            || self.player_recovery_open
            || self.player_zero_streams
            || self.xray_open
            || self.dragging_seek
            || self.dragging_volume
            || self.mpv_state.failover.active
    }

    pub fn wake_player_hud(&mut self, cx: &mut Context<Self>) {
        self.hud_visible = true;
        self.last_mouse_hud_wake = Instant::now();
        self.hud_hide_gen = self.hud_hide_gen.wrapping_add(1);
        let gen = self.hud_hide_gen;

        if self.hud_pinned_for_demo {
            return;
        }

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.hud_hide_gen == gen
                    && !app.hud_pinned_for_demo
                    && matches!(app.route, Route::Player)
                    && app.mpv_state.playing
                    && !app.mpv_state.paused
                    && !app.mpv_state.buffering
                    && !app.any_player_popover_open()
                    && !app.xray_open
                    && !app.dragging_seek
                    && !app.dragging_volume
                {
                    app.hud_visible = false;
                    app.seek_hover_ratio = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn show_player_osd(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.player_osd_gen = self.player_osd_gen.wrapping_add(1);
        let gen = self.player_osd_gen;
        self.player_osd = Some(msg.into());
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async {
                    tokio::time::sleep(Duration::from_millis(1800)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.player_osd_gen == gen {
                    app.player_osd = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn show_feedback(&mut self, msg: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        let text = msg.into();
        if matches!(self.route, Route::Player) && !is_error {
            self.show_player_osd(text, cx);
        } else {
            self.show_toast(text, is_error, cx);
        }
    }

    pub fn close_player_popovers(&mut self, cx: &mut Context<Self>) {
        let changed = self.any_player_popover_open() || self.xray_open;
        self.close_all_player_popovers();
        if changed {
            if matches!(self.route, Route::Player) {
                self.wake_player_hud(cx);
            }
            cx.notify();
        }
    }

    pub fn toggle_cinema_xray(&mut self, cx: &mut Context<Self>) {
        let opening = !self.xray_open;
        self.close_all_player_popovers();
        self.xray_open = opening;
        if opening {
            self.hud_visible = true;
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_player_settings_popover(&mut self, cx: &mut Context<Self>) {
        let mut sync = self.player_settings_sync_state();
        let opening = sync.toggle_root();
        if opening {
            self.close_all_player_popovers();
        }
        self.apply_player_settings_sync_state(sync);
        if opening {
            self.hud_visible = true;
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn open_player_settings_page(
        &mut self,
        page: PlayerSettingsPage,
        cx: &mut Context<Self>,
    ) {
        self.close_all_player_popovers();
        let mut sync = self.player_settings_sync_state();
        sync.open_page(page);
        self.apply_player_settings_sync_state(sync);
        self.hud_visible = true;
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn set_player_settings_page(
        &mut self,
        page: PlayerSettingsPage,
        cx: &mut Context<Self>,
    ) {
        if !self.player_settings_open {
            self.open_player_settings_page(page, cx);
            return;
        }
        let mut sync = self.player_settings_sync_state();
        sync.set_page(page);
        self.apply_player_settings_sync_state(sync);
        self.hud_visible = true;
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_cinema_shader_popover(&mut self, cx: &mut Context<Self>) {
        let mut sync = self.player_settings_sync_state();
        let opening = sync.toggle_shader();
        if opening {
            self.close_all_player_popovers();
        }
        self.apply_player_settings_sync_state(sync);
        if opening {
            self.hud_visible = true;
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_cinema_sub_studio(&mut self, cx: &mut Context<Self>) {
        let opening = !self.sub_studio_open;
        self.close_all_player_popovers();
        self.sub_studio_open = opening;
        if opening {
            self.hud_visible = true;
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_sub_studio(&mut self, cx: &mut Context<Self>) {
        self.toggle_cinema_sub_studio(cx);
    }

    pub fn toggle_cinema_audio_popover(&mut self, cx: &mut Context<Self>) {
        let mut sync = self.player_settings_sync_state();
        let opening = sync.toggle_audio();
        if opening {
            self.close_all_player_popovers();
        }
        self.apply_player_settings_sync_state(sync);
        if opening {
            self.hud_visible = true;
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_player_episodes_popover(&mut self, cx: &mut Context<Self>) {
        if self.player_episodes_open {
            self.player_episodes_open = false;
            self.wake_player_hud(cx);
            cx.notify();
            return;
        }
        let meta = self
            .now_playing_meta
            .as_ref()
            .or(self.detail_meta.as_ref());
        let has_episodes = meta.map(|m| !m.episodes.is_empty()).unwrap_or(false);
        if !has_episodes {
            self.show_player_osd("Bölüm listesi yalnızca dizilerde kullanılabilir", cx);
            return;
        }
        let target_season = self
            .now_playing_episode
            .as_ref()
            .map(|ep| ep.season)
            .or_else(|| {
                meta.and_then(|m| {
                    m.seasons
                        .iter()
                        .copied()
                        .find(|&s| s > 0)
                        .or_else(|| m.seasons.first().copied())
                })
            })
            .unwrap_or(1);
        self.close_all_player_popovers();
        self.player_episodes_season = target_season;
        self.player_episodes_open = true;
        self.hud_visible = true;
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn select_player_episodes_season(&mut self, season: u32, cx: &mut Context<Self>) {
        self.player_episodes_season = season;
        self.player_episodes_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
        if let Some(meta) = self.now_playing_meta.clone() {
            self.queue_detail_translations(&meta, season, cx);
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_player_sources_popover(&mut self, cx: &mut Context<Self>) {
        if self.player_sources_open {
            self.player_sources_open = false;
            self.wake_player_hud(cx);
            cx.notify();
            return;
        }
        self.close_all_player_popovers();
        self.player_sources_open = true;
        self.hud_visible = true;
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_player_shortcuts_overlay(&mut self, cx: &mut Context<Self>) {
        if self.player_shortcuts_open {
            self.player_shortcuts_open = false;
            self.wake_player_hud(cx);
            cx.notify();
            return;
        }
        self.close_all_player_popovers();
        self.player_shortcuts_open = true;
        self.hud_visible = true;
        self.wake_player_hud(cx);
        cx.notify();
    }

    pub fn toggle_cinema_fullscreen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pip_mode {
            self.exit_pip_mode_if_active(Some(window), cx);
        }
        let will_be_fs = !window.is_fullscreen();
        window.toggle_fullscreen();
        self.wake_player_hud(cx);
        self.show_player_osd(
            if will_be_fs {
                "Tam Ekran"
            } else {
                "Pencere Modu"
            },
            cx,
        );
    }

    pub fn set_video_zoom_mode(&mut self, mode: VideoZoomMode, cx: &mut Context<Self>) {
        self.video_zoom_mode = mode;
        let panscan = mode.panscan();
        let aspect = mode.aspect_override();
        let _ = self.mpv.set_panscan(panscan);
        let _ = self.mpv.set_video_aspect_override(aspect);
        self.mpv_state.panscan = panscan;
        self.mpv_state.video_aspect_override = aspect.to_string();
        self.wake_player_hud(cx);
        self.show_player_osd(format!("Oran · {}", mode.label_tr()), cx);
    }

    pub fn cycle_video_zoom_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.video_zoom_mode.next();
        self.set_video_zoom_mode(next, cx);
    }

    pub fn cycle_shader_profile(&mut self, cx: &mut Context<Self>) {
        let next = self.mpv_state.shader_profile.next();
        self.wake_player_hud(cx);
        self.mpv_apply_shader(next, cx);
    }

    pub fn on_video_canvas_mouse_down(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        if self.any_player_popover_open() || self.xray_open {
            self.canvas_first_click_toggled_pause = false;
            self.close_player_popovers(cx);
            return;
        }
        if ev.click_count >= 2 {
            // Undo click-1's pause toggle so double-clicking fullscreen keeps playback smooth
            if self.canvas_first_click_toggled_pause {
                self.canvas_first_click_toggled_pause = false;
                if let Ok(paused) = self.mpv.toggle_pause() {
                    self.mpv_state.paused = paused;
                }
            }
            self.toggle_cinema_fullscreen(window, cx);
        } else {
            self.canvas_first_click_toggled_pause = true;
            self.mpv_toggle_pause(cx);
            self.wake_player_hud(cx);
        }
    }

    fn ratio_from_bounds(bounds_cell: &Rc<Cell<Option<Bounds<Pixels>>>>, pos_x: Pixels) -> Option<f64> {
        let b = bounds_cell.get()?;
        let w = b.size.width.as_f32();
        if w <= 1.0 {
            return None;
        }
        Some(((pos_x.as_f32() - b.origin.x.as_f32()) / w).clamp(0.0, 1.0) as f64)
    }

    pub fn start_seek_drag(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(ratio) = Self::ratio_from_bounds(&self.seekbar_bounds, ev.position.x) else {
            return;
        };
        self.dragging_seek = true;
        self.seek_preview_ratio = Some(ratio);
        self.last_drag_seek_dispatch = Instant::now();
        self.wake_player_hud(cx);
        if self.mpv_state.duration > 0.0 {
            let target = ratio * self.mpv_state.duration;
            let _ = self.mpv.seek_absolute(target);
        }
        cx.notify();
    }

    pub fn start_volume_drag(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(ratio) = Self::ratio_from_bounds(&self.volume_bounds, ev.position.x) else {
            return;
        };
        self.dragging_volume = true;
        self.wake_player_hud(cx);
        let vol = (ratio * 200.0).round().clamp(0.0, 200.0);
        self.mpv_set_volume(vol, cx);
    }

    pub fn on_player_mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        // Wake HUD cleanly without spawning timers on every single pixel delta
        if !self.hud_visible
            || self.last_mouse_hud_wake.elapsed() >= Duration::from_millis(250)
        {
            let was_hidden = !self.hud_visible;
            self.wake_player_hud(cx);
            if was_hidden {
                cx.notify();
            }
        }

        // Hover preview tooltip over seekbar
        let mut hover_changed = false;
        if let Some(b) = self.seekbar_bounds.get() {
            let px_x = ev.position.x.as_f32();
            let px_y = ev.position.y.as_f32();
            let in_x = px_x >= b.origin.x.as_f32() && px_x <= b.origin.x.as_f32() + b.size.width.as_f32();
            let in_y = px_y >= b.origin.y.as_f32() - 6.0
                && px_y <= b.origin.y.as_f32() + b.size.height.as_f32() + 6.0;
            if in_x && in_y && self.is_hud_effectively_visible() {
                if let Some(r) = Self::ratio_from_bounds(&self.seekbar_bounds, ev.position.x) {
                    self.seek_hover_ratio = Some(r);
                    hover_changed = true;
                }
            } else if self.seek_hover_ratio.is_some() && !self.dragging_seek {
                self.seek_hover_ratio = None;
                hover_changed = true;
            }
        }

        if self.dragging_seek {
            if ev.dragging() {
                if let Some(ratio) = Self::ratio_from_bounds(&self.seekbar_bounds, ev.position.x) {
                    self.seek_preview_ratio = Some(ratio);
                    if self.mpv_state.duration > 0.0
                        && self.last_drag_seek_dispatch.elapsed() >= Duration::from_millis(120)
                    {
                        self.last_drag_seek_dispatch = Instant::now();
                        let _ = self
                            .mpv
                            .seek_absolute_keyframes(ratio * self.mpv_state.duration);
                    }
                    cx.notify();
                }
            } else {
                self.commit_seek_drag(ev.position.x, cx);
            }
            return;
        }

        if self.dragging_volume {
            if ev.dragging() {
                if let Some(ratio) = Self::ratio_from_bounds(&self.volume_bounds, ev.position.x) {
                    let vol = (ratio * 200.0).round().clamp(0.0, 200.0);
                    self.mpv_set_volume(vol, cx);
                }
            } else {
                self.dragging_volume = false;
                self.wake_player_hud(cx);
                cx.notify();
            }
            return;
        }

        if hover_changed {
            cx.notify();
        }
    }

    pub fn on_player_mouse_up(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        if self.dragging_seek {
            self.commit_seek_drag(ev.position.x, cx);
        }
        if self.dragging_volume {
            self.dragging_volume = false;
            self.wake_player_hud(cx);
            cx.notify();
        }
    }

    fn commit_seek_drag(&mut self, pos_x: Pixels, cx: &mut Context<Self>) {
        let final_ratio = Self::ratio_from_bounds(&self.seekbar_bounds, pos_x)
            .or(self.seek_preview_ratio);
        self.dragging_seek = false;
        self.seek_preview_ratio = None;
        if let Some(ratio) = final_ratio {
            if self.mpv_state.duration > 0.0 {
                let target = ratio * self.mpv_state.duration;
                let _ = self.mpv.seek_absolute(target);
                let ts = format_cinema_timestamp(target, self.mpv_state.duration >= 3600.0);
                self.show_player_osd(format!("Konum {ts}"), cx);
            }
        }
        self.wake_player_hud(cx);
        cx.notify();
    }

    /// Seeds realistic Fallout S01E01 (`"The End"`) metadata + 3 English / 0 Turkish subtitle
    /// candidates for AI Subtitle Studio demos and `--demo-showcase --demo-ai-sub` captures.
    fn seed_demo_ai_sub_fallout_overlay(&mut self) {
        let fallout_ep = EpisodeInfo {
            id: "tt12637874:1:1".to_string(),
            season: 1,
            episode: 1,
            title: "The End".to_string(),
            overview: Some(
                "In a future, post-apocalyptic Los Angeles brought about by nuclear decimation, citizens must live in underground bunkers to protect themselves from radiation, mutants and bandits."
                    .to_string(),
            ),
            thumbnail: Some(
                "https://episodes.metahub.space/tt12637874/1/1/w780.jpg".to_string(),
            ),
            released: Some("2024-04-10".to_string()),
        };
        let demo_meta = MetaDetail {
            id: "tt12637874".to_string(),
            media_type: "series".to_string(),
            name: "Fallout".to_string(),
            poster: Some(
                "https://live.metahub.space/poster/medium/tt12637874/img".to_string(),
            ),
            background: Some(
                "https://live.metahub.space/background/medium/tt12637874/img".to_string(),
            ),
            logo: None,
            description: fallout_ep.overview.clone(),
            release_info: Some("2024".to_string()),
            year: Some("2024".to_string()),
            runtime: Some("74 min".to_string()),
            imdb_rating: Some("8.4".to_string()),
            genres: vec![
                "Sci-Fi".to_string(),
                "Action".to_string(),
                "Adventure".to_string(),
            ],
            director: vec!["Jonathan Nolan".to_string()],
            writer: Vec::new(),
            cast: vec![
                CastMember::from_name("Ella Purnell", Some("Lucy MacLean".to_string())),
                CastMember::from_name("Aaron Moten", Some("Maximus".to_string())),
                CastMember::from_name("Walton Goggins", Some("The Ghoul".to_string())),
            ],
            episodes: vec![fallout_ep.clone()],
            seasons: vec![1],
            trailer_yt_id: None,
            trailers: Vec::new(),
        };
        self.now_playing_meta = Some(demo_meta);
        self.now_playing_episode = Some(fallout_ep);
        self.skip_segments.clear();
        self.sub_candidates = vec![
            SubtitleCandidate {
                id: "demo-ai-en-1".to_string(),
                url: "https://opensubtitles-v3.strem.io/demo-fallout-s01e01-flux.en.srt"
                    .to_string(),
                lang: "eng".to_string(),
                lang_code: "en".to_string(),
                label: "English · WEB-DL.2160p".to_string(),
                source: "OpenSubtitles v3".to_string(),
                movie_release_name: Some(
                    "Fallout.S01E01.2160p.AMZN.WEB-DL.DDP5.1.H.265-FLUX".to_string(),
                ),
                subtitle_file_name: Some(
                    "Fallout.S01E01.2160p.AMZN.WEB-DL.FLUX.en.srt".to_string(),
                ),
                release_group: Some("FLUX".to_string()),
                encoding: Some("UTF-8".to_string()),
                downloads: 64120,
                hearing_impaired: false,
                season: Some(1),
                episode: Some(1),
                match_score: 96,
                match_tier: MatchTier::Exact,
                match_reasons: vec!["Sürüm grubu eşleşmesi (FLUX)".to_string()],
                is_forced: false,
                is_sdh: false,
            },
            SubtitleCandidate {
                id: "demo-ai-en-2".to_string(),
                url: "https://opensubtitles-v3.strem.io/demo-fallout-s01e01-ethel.en.srt"
                    .to_string(),
                lang: "eng".to_string(),
                lang_code: "en".to_string(),
                label: "English · WEB.1080p".to_string(),
                source: "OpenSubtitles v3".to_string(),
                movie_release_name: Some("Fallout.S01E01.1080p.WEB.h264-ETHEL".to_string()),
                subtitle_file_name: Some("Fallout.S01E01.1080p.ETHEL.en.srt".to_string()),
                release_group: Some("ETHEL".to_string()),
                encoding: Some("UTF-8".to_string()),
                downloads: 31850,
                hearing_impaired: false,
                season: Some(1),
                episode: Some(1),
                match_score: 88,
                match_tier: MatchTier::High,
                match_reasons: vec!["Yüksek indirme · S01E01".to_string()],
                is_forced: false,
                is_sdh: false,
            },
            SubtitleCandidate {
                id: "demo-ai-en-3".to_string(),
                url: "https://thesubtitledb.example/demo-fallout-s01e01.en.srt".to_string(),
                lang: "eng".to_string(),
                lang_code: "en".to_string(),
                label: "English · The.End.WEB-DL".to_string(),
                source: "TheSubtitleDB".to_string(),
                movie_release_name: Some("Fallout.S01E01.The.End.WEB-DL".to_string()),
                subtitle_file_name: Some("Fallout.S01E01.The.End.en.srt".to_string()),
                release_group: None,
                encoding: Some("UTF-8".to_string()),
                downloads: 14200,
                hearing_impaired: false,
                season: Some(1),
                episode: Some(1),
                match_score: 82,
                match_tier: MatchTier::Mid,
                match_reasons: vec!["Bölüm eşleşmesi".to_string()],
                is_forced: false,
                is_sdh: false,
            },
        ];
        self.sub_active_index = Some(0);
        self.active_sub_raw_cues = vec![
            SubtitleCue {
                start_sec: 44.0,
                end_sec: 47.5,
                text: "War. War never changes.".to_string(),
            },
            SubtitleCue {
                start_sec: 48.0,
                end_sec: 52.0,
                text: "Okay dokey. Let's see what's out there.".to_string(),
            },
        ];
        self.sub_status_msg =
            Some("Türkçe altyazı yok · 3 İngilizce kaynak AI çeviriye hazır".to_string());
    }

    /// Launches straight into Full-Window `Route::Player` with real live `vo=libmpv` BGRA frames
    /// and realistic cinema metadata for `--demo-player` / `--demo-player=subtitles` / `--demo-player=xray`.
    pub fn start_demo_player(
        &mut self,
        mode: DemoPlayerMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.demo_player_mode = Some(mode);
        self.playing_trailer = false;
        self.trailer_source_label = None;
        self.hud_pinned_for_demo = true;
        self.hud_visible = true;
        self.reset_ai_subtitle_state();

        if matches!(mode, DemoPlayerMode::AiSub) {
            self.seed_demo_ai_sub_fallout_overlay();
        } else {
            // Populate rich cinema metadata (Dune: Part Two) for top scrim & X-Ray overlay
            let demo_meta = MetaDetail {
                id: "tt15239678".to_string(),
                media_type: "movie".to_string(),
                name: "Dune: Part Two".to_string(),
                poster: Some(
                    "https://live.metahub.space/poster/medium/tt15239678/img".to_string(),
                ),
                background: Some(
                    "https://live.metahub.space/background/medium/tt15239678/img".to_string(),
                ),
                logo: None,
                description: Some(
                    "Paul Atreides unites with Chani and the Fremen while seeking revenge against the conspirators who destroyed his family, facing a choice between the love of his life and the fate of the universe."
                        .to_string(),
                ),
                release_info: Some("2024".to_string()),
                year: Some("2024".to_string()),
                runtime: Some("166 min".to_string()),
                imdb_rating: Some("8.5".to_string()),
                genres: vec![
                    "Sci-Fi".to_string(),
                    "Adventure".to_string(),
                    "Drama".to_string(),
                ],
                director: vec!["Denis Villeneuve".to_string()],
                writer: Vec::new(),
                cast: vec![
                    CastMember::from_name("Timothée Chalamet", Some("Paul Atreides".to_string())),
                    CastMember::from_name("Zendaya", Some("Chani".to_string())),
                    CastMember::from_name("Rebecca Ferguson", Some("Lady Jessica".to_string())),
                    CastMember::from_name("Javier Bardem", Some("Stilgar".to_string())),
                    CastMember::from_name("Josh Brolin", Some("Gurney Halleck".to_string())),
                    CastMember::from_name("Austin Butler", Some("Feyd-Rautha".to_string())),
                ],
                episodes: Vec::new(),
                seasons: Vec::new(),
                trailer_yt_id: None,
                trailers: Vec::new(),
            };
            self.now_playing_meta = Some(demo_meta);
            self.now_playing_episode = None;

            // Seed realistic Skip Intro segment covering the projected demo cinema timeline
            self.skip_segments = vec![SkipSegment {
                id: "demo-intro-1".to_string(),
                kind: SkipSegmentKind::Intro,
                start_sec: 0.0,
                end_sec: 1200.0,
                is_end_credits: false,
            }];

            // Seed ranked Turkish/English subtitle candidates for Subtitle Studio showcase
            self.sub_candidates = vec![
                SubtitleCandidate {
                    id: "demo-sub-1".to_string(),
                    url: "https://opensubtitles-v3.strem.io/demo-tr-1.srt".to_string(),
                    lang: "tur".to_string(),
                    lang_code: "tr".to_string(),
                    label: "Türkçe · WEB-DL.2160p".to_string(),
                    source: "OpenSubtitles v3".to_string(),
                    movie_release_name: Some(
                        "Dune.Part.Two.2024.2160p.WEB-DL.DV.H265-FLUX".to_string(),
                    ),
                    subtitle_file_name: Some("Dune.Part.Two.2024.2160p.FLUX.tr.srt".to_string()),
                    release_group: Some("FLUX".to_string()),
                    encoding: Some("UTF-8".to_string()),
                    downloads: 48210,
                    hearing_impaired: false,
                    season: None,
                    episode: None,
                    match_score: 98,
                    match_tier: MatchTier::Exact,
                    match_reasons: vec!["Grup eşleşmesi (FLUX)".to_string()],
                    is_forced: false,
                    is_sdh: false,
                },
                SubtitleCandidate {
                    id: "demo-sub-2".to_string(),
                    url: "https://opensubtitles-v3.strem.io/demo-tr-2.srt".to_string(),
                    lang: "tur".to_string(),
                    lang_code: "tr".to_string(),
                    label: "Türkçe · BluRay.REMUX".to_string(),
                    source: "TheSubtitleDB".to_string(),
                    movie_release_name: Some(
                        "Dune.Part.Two.2024.1080p.BluRay.x264-SPARKS".to_string(),
                    ),
                    subtitle_file_name: Some("Dune.Part.Two.2024.tr.srt".to_string()),
                    release_group: Some("SPARKS".to_string()),
                    encoding: Some("Windows-1254".to_string()),
                    downloads: 19400,
                    hearing_impaired: false,
                    season: None,
                    episode: None,
                    match_score: 91,
                    match_tier: MatchTier::High,
                    match_reasons: vec!["Türkçe yüksek indirme".to_string()],
                    is_forced: false,
                    is_sdh: false,
                },
                SubtitleCandidate {
                    id: "demo-sub-3".to_string(),
                    url: "https://opensubtitles-v3.strem.io/demo-en-1.srt".to_string(),
                    lang: "eng".to_string(),
                    lang_code: "en".to_string(),
                    label: "English · WEB-DL.2160p".to_string(),
                    source: "OpenSubtitles v3".to_string(),
                    movie_release_name: Some(
                        "Dune.Part.Two.2024.2160p.WEB-DL.DV.H265-FLUX".to_string(),
                    ),
                    subtitle_file_name: Some("Dune.Part.Two.2024.2160p.FLUX.en.srt".to_string()),
                    release_group: Some("FLUX".to_string()),
                    encoding: Some("UTF-8".to_string()),
                    downloads: 83920,
                    hearing_impaired: false,
                    season: None,
                    episode: None,
                    match_score: 88,
                    match_tier: MatchTier::High,
                    match_reasons: vec!["EN Çift Altyazı kaynağı".to_string()],
                    is_forced: false,
                    is_sdh: false,
                },
            ];
            self.sub_active_index = Some(0);
            self.sub_status_msg = Some("Aktif: TR · OpenSubtitles v3 (98%)".to_string());
        }

        // Attach behind-GPUI D3D11 GPU VideoHost if available (with seamless SW fallback)
        let _ = self.mpv.attach_gpui_window();
        if self.mpv.is_gpu_direct_surface() {
            window.set_background_appearance(WindowBackgroundAppearance::Transparent);
            self.window_bg_transparent = true;
            self.sync_video_host_visible(true);
        } else {
            let vp = window.viewport_size();
            let sf = window.scale_factor();
            let (nw, nh) = normalize_render_size(
                (vp.width.as_f32() * sf).round().max(64.0) as u32,
                (vp.height.as_f32() * sf).round().max(64.0) as u32,
            );
            self.last_synced_render_size = (nw, nh);
            self.mpv.set_render_size(nw, nh);
        }

        // Start real live GPU (vo=gpu-next D3D11) or SW test pattern playback (ZERO external window!)
        self.demo_chapters_override = None;
        let _ = self.mpv.play_test_pattern();
        let _ = self.mpv.set_night_mode_audio(self.config.night_mode_audio);
        if matches!(mode, DemoPlayerMode::Shaders | DemoPlayerMode::XRay) {
            let _ = self.mpv.apply_shader_profile(ShaderProfile::CinemaClarity);
        }
        self.mpv_state = self.mpv.state();
        if !self.mpv.is_gpu_direct_surface() {
            self.sync_latest_video_frame(Some(window), false, cx);
        }

        self.sub_studio_open = matches!(mode, DemoPlayerMode::Subtitles | DemoPlayerMode::AiSub);
        self.sub_studio_tab = SubStudioTab::Subtitles;
        self.xray_open = matches!(mode, DemoPlayerMode::XRay);
        let demo_shaders = matches!(mode, DemoPlayerMode::Shaders);
        self.shader_popover_open = demo_shaders;
        self.audio_popover_open = false;
        self.player_settings_open = demo_shaders;
        self.player_settings_page = if demo_shaders {
            PlayerSettingsPage::Shader
        } else {
            PlayerSettingsPage::Root
        };
        self.player_episodes_open = false;
        self.player_sources_open = false;
        self.player_shortcuts_open = false;

        self.enter_player_route(Some(window), cx);
    }

    /// Populates realistic Fallout S1 episodes and ranked streams in demo player mode and opens
    /// the requested binge popover (`episodes`, `sources`, or `shortcuts`) for live QA verification.
    pub fn apply_demo_player_popover(
        &mut self,
        popover: DemoPlayerPopover,
        cx: &mut Context<Self>,
    ) {
        let episodes = vec![
            EpisodeInfo {
                id: "tt12637874:1:1".to_string(),
                season: 1,
                episode: 1,
                title: "The End".to_string(),
                overview: Some(
                    "Yeraltı Sığınak 33'te büyüyen Lucy, babasını kurtarmak için yüzeydeki çorak dünyaya çıkmak zorunda kalır."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/1/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:2".to_string(),
                season: 1,
                episode: 2,
                title: "The Target".to_string(),
                overview: Some(
                    "Çorak topraklarda hayatta kalmaya çalışan Lucy, Çelik Kardeşliği yaveri Maximus ve Ghoul ile yollarını kesiştirir."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/2/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:3".to_string(),
                season: 1,
                episode: 3,
                title: "The Head".to_string(),
                overview: Some(
                    "Maximus yeni zırhının getirdiği tehlikelerle yüzleşirken Lucy beklenmedik bir ittifak kurar."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/3/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:4".to_string(),
                season: 1,
                episode: 4,
                title: "The Ghouls".to_string(),
                overview: Some(
                    "Eski bir süpermarketin gölgesinde Lucy'nin kuralları çorak dünyanın acımasız gerçekleriyle sınanır."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/4/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:5".to_string(),
                season: 1,
                episode: 5,
                title: "The Past".to_string(),
                overview: Some(
                    "Maximus ve Lucy, Sığınak 4'te dışarıdan huzurlu görünen ancak karanlık sırlar saklayan bir toplulukla karşılaşır."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/5/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:6".to_string(),
                season: 1,
                episode: 6,
                title: "The Trap".to_string(),
                overview: Some(
                    "Sığınak 4'ün yasak 12. katına inen Lucy, Vault-Tec deneylerinin ardındaki gerçeği keşfeder."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/6/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:7".to_string(),
                season: 1,
                episode: 7,
                title: "The Radio".to_string(),
                overview: Some(
                    "Radyo istasyonunda kritik bir sinyal yakalanırken herkes Griffith Gözlemevi'ne doğru ilerler."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/7/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
            EpisodeInfo {
                id: "tt12637874:1:8".to_string(),
                season: 1,
                episode: 8,
                title: "The Beginning".to_string(),
                overview: Some(
                    "Büyük yüzleşme yaklaşırken Sığınak 31, 32 ve 33'ün gerçek amacı gün yüzüne çıkar."
                        .to_string(),
                ),
                thumbnail: Some(
                    "https://episodes.metahub.space/tt12637874/1/8/w780.jpg".to_string(),
                ),
                released: Some("2024-04-10".to_string()),
            },
        ];
        let current_ep = episodes[0].clone();
        let demo_meta = MetaDetail {
            id: "tt12637874".to_string(),
            media_type: "series".to_string(),
            name: "Fallout".to_string(),
            poster: Some("https://live.metahub.space/poster/medium/tt12637874/img".to_string()),
            background: Some(
                "https://live.metahub.space/background/medium/tt12637874/img".to_string(),
            ),
            logo: None,
            description: current_ep.overview.clone(),
            release_info: Some("2024".to_string()),
            year: Some("2024".to_string()),
            runtime: Some("74 min".to_string()),
            imdb_rating: Some("8.4".to_string()),
            genres: vec![
                "Sci-Fi".to_string(),
                "Action".to_string(),
                "Adventure".to_string(),
            ],
            director: vec!["Jonathan Nolan".to_string()],
            writer: Vec::new(),
            cast: vec![
                CastMember::from_name("Ella Purnell", Some("Lucy MacLean".to_string())),
                CastMember::from_name("Aaron Moten", Some("Maximus".to_string())),
                CastMember::from_name("Walton Goggins", Some("The Ghoul".to_string())),
            ],
            episodes,
            seasons: vec![1],
            trailer_yt_id: None,
            trailers: Vec::new(),
        };

        let demo_raw_streams = vec![
            RawAddonStream {
                addon_id: "com.stremio.torrentio.lite".to_string(),
                addon_name: "Torrentio".to_string(),
                name: "Torrentio\n4k DV HDR10+".to_string(),
                title: "Fallout.S01E01.2160p.AMZN.WEB-DL.DDP5.1.Atmos.DV.HDR10+.H.265-FLUX.mkv\n342 18.4 GB Multi"
                    .to_string(),
                description: "Fallout.S01E01.2160p.AMZN.WEB-DL.DDP5.1.Atmos.DV.HDR10+.H.265-FLUX.mkv · 342 seeds · 18.4 GB · Multi"
                    .to_string(),
                url: None,
                external_url: None,
                info_hash: Some("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_string()),
                file_idx: Some(0),
                sources: Vec::new(),
                filename: Some(
                    "Fallout.S01E01.2160p.AMZN.WEB-DL.DDP5.1.Atmos.DV.HDR10+.H.265-FLUX.mkv"
                        .to_string(),
                ),
                binge_group: Some("fallout-s1-4k-flux".to_string()),
                video_size: Some(19_756_849_561),
                request_headers: Default::default(),
                is_external_hint: false,
            },
            RawAddonStream {
                addon_id: "com.mediafusion.elfhosted".to_string(),
                addon_name: "MediaFusion".to_string(),
                name: "MediaFusion\n1080p HDR".to_string(),
                title: "Fallout.S01E01.1080p.AMZN.WEB-DL.DDP5.1.H.264-FLUX.mkv\n194 6.2 GB TR"
                    .to_string(),
                description: "Fallout.S01E01.1080p.AMZN.WEB-DL.DDP5.1.H.264-FLUX.mkv · 194 seeds · 6.2 GB · TR"
                    .to_string(),
                url: None,
                external_url: None,
                info_hash: Some("b2c3d4e5f60718293a4b5c6d7e8f901234567890".to_string()),
                file_idx: Some(0),
                sources: Vec::new(),
                filename: Some(
                    "Fallout.S01E01.1080p.AMZN.WEB-DL.DDP5.1.H.264-FLUX.mkv".to_string(),
                ),
                binge_group: Some("fallout-s1-1080p-flux".to_string()),
                video_size: Some(6_657_199_308),
                request_headers: Default::default(),
                is_external_hint: false,
            },
            RawAddonStream {
                addon_id: "com.comet.elfhosted".to_string(),
                addon_name: "Comet".to_string(),
                name: "Comet\n4K HEVC".to_string(),
                title: "Fallout.S01E01.2160p.WEB-DL.HDR.x265.10bit-NTb.mkv\n128 14.1 GB"
                    .to_string(),
                description: "Fallout.S01E01.2160p.WEB-DL.HDR.x265.10bit-NTb.mkv · 128 seeds · 14.1 GB"
                    .to_string(),
                url: None,
                external_url: None,
                info_hash: Some("c3d4e5f60718293a4b5c6d7e8f901234567890ab".to_string()),
                file_idx: Some(0),
                sources: Vec::new(),
                filename: Some("Fallout.S01E01.2160p.WEB-DL.HDR.x265.10bit-NTb.mkv".to_string()),
                binge_group: Some("fallout-s1-4k-ntb".to_string()),
                video_size: Some(15_139_759_718),
                request_headers: Default::default(),
                is_external_hint: false,
            },
            RawAddonStream {
                addon_id: "com.stremio.torrentio.lite".to_string(),
                addon_name: "Torrentio".to_string(),
                name: "Torrentio\n720p WEB-DL".to_string(),
                title: "Fallout.S01E01.720p.WEB-DL.H.264-ETHEL.mkv\n88 2.1 GB".to_string(),
                description: "Fallout.S01E01.720p.WEB-DL.H.264-ETHEL.mkv · 88 seeds · 2.1 GB"
                    .to_string(),
                url: None,
                external_url: None,
                info_hash: Some("d4e5f60718293a4b5c6d7e8f901234567890abcd".to_string()),
                file_idx: Some(0),
                sources: Vec::new(),
                filename: Some("Fallout.S01E01.720p.WEB-DL.H.264-ETHEL.mkv".to_string()),
                binge_group: Some("fallout-s1-720p-ethel".to_string()),
                video_size: Some(2_254_857_830),
                request_headers: Default::default(),
                is_external_hint: false,
            },
        ];

        self.stream_rank = rank_streams_with_context(
            &demo_raw_streams,
            self.config.stream_profile,
            self.config.preferred_lang,
            true,
            &RankContext {
                expected_season: Some(1),
                expected_episode: Some(1),
                ..Default::default()
            },
        );
        self.stream_data_version = self.stream_data_version.wrapping_add(1);
        self.now_playing_stream = self.stream_rank.ranked.first().cloned();
        self.now_playing_meta = Some(demo_meta.clone());
        self.detail_meta = Some(demo_meta);
        self.now_playing_episode = Some(current_ep);
        self.selected_season = 1;
        self.selected_episode = Some((1, 1));
        self.selected_video_id = Some("tt12637874:1:1".to_string());
        self.hud_pinned_for_demo = true;
        self.hud_visible = true;

        self.close_all_player_popovers();
        match popover {
            DemoPlayerPopover::Episodes => {
                self.player_episodes_season = 1;
                self.player_episodes_open = true;
            }
            DemoPlayerPopover::Sources => {
                self.player_sources_open = true;
            }
            DemoPlayerPopover::Shortcuts => {
                self.player_shortcuts_open = true;
            }
            DemoPlayerPopover::Settings => {
                self.player_settings_open = true;
                self.player_settings_page = PlayerSettingsPage::Root;
            }
            DemoPlayerPopover::Display => {
                self.player_settings_open = true;
                self.player_settings_page = PlayerSettingsPage::Display;
            }
            DemoPlayerPopover::Audio => {
                self.player_settings_open = true;
                self.player_settings_page = PlayerSettingsPage::Audio;
                self.audio_popover_open = true;
            }
        }
        cx.notify();
    }

    /// Seeds 5 realistic Fallout S1E1 chapters into `mpv_state.chapters` (`current_chapter = Some(1)`)
    /// so QA can inspect the chapter list inside Gear -> `Görüntü & Bilgi` via `--demo-player-chapters`.
    pub fn seed_demo_player_chapters(&mut self, open_display_page: bool, cx: &mut Context<Self>) {
        let chapters = vec![
            MpvChapter {
                title: "Soğuk Açılış · 2077".to_string(),
                time: 0.0,
            },
            MpvChapter {
                title: "Sığınak 33 Düğünü".to_string(),
                time: 420.0,
            },
            MpvChapter {
                title: "Yüzey Baskını".to_string(),
                time: 1180.0,
            },
            MpvChapter {
                title: "Çelik Kardeşliği".to_string(),
                time: 2460.0,
            },
            MpvChapter {
                title: "Ghoul'un Uyanışı".to_string(),
                time: 3540.0,
            },
        ];
        self.demo_chapters_override = Some(chapters.clone());
        self.mpv_state.chapters = chapters;
        self.mpv_state.current_chapter = Some(1);
        if open_display_page {
            self.open_player_settings_page(PlayerSettingsPage::Display, cx);
        } else {
            cx.notify();
        }
    }

    // ========================================================================
    // IN-APP 60FPS GPU TRAILER PLAYBACK (vo=gpu-next D3D11 + IMDb Direct MP4)
    // ========================================================================

    pub fn play_trailer_for_meta(
        &mut self,
        meta: MetaDetail,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let yt_ids = meta.trailer_yt_ids();
        self.start_trailer_resolution(meta, yt_ids, window, cx);
    }

    pub fn play_trailer_by_id(
        &mut self,
        media_type: String,
        id: String,
        title: String,
        trailer_yt_id: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        if let Some(cached) = StremioClient::cached_meta_detail(&media_type, &id) {
            self.play_trailer_for_meta(cached, window, cx);
            return;
        }
        let mut yt_ids = Vec::new();
        if let Some(ref yt) = trailer_yt_id {
            if !yt.trim().is_empty() {
                yt_ids.push(yt.trim().to_string());
            }
        }
        let summary = self.find_summary_by_id(&id);
        let shell_meta = MetaDetail {
            id: id.clone(),
            media_type,
            name: title,
            poster: summary
                .as_ref()
                .and_then(|s| s.poster.clone())
                .or_else(|| metahub_poster_url(&id)),
            background: summary
                .as_ref()
                .and_then(|s| s.background.clone())
                .or_else(|| metahub_background_url(&id)),
            logo: None,
            description: summary.as_ref().and_then(|s| s.description.clone()),
            release_info: summary.as_ref().and_then(|s| s.release_info.clone()),
            year: summary.as_ref().and_then(|s| s.release_info.clone()),
            runtime: summary.as_ref().and_then(|s| s.runtime.clone()),
            imdb_rating: summary.as_ref().and_then(|s| s.imdb_rating.clone()),
            genres: summary
                .as_ref()
                .map(|s| s.genres.clone())
                .unwrap_or_default(),
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: Vec::new(),
            seasons: Vec::new(),
            trailer_yt_id,
            trailers: Vec::new(),
        };
        self.start_trailer_resolution(shell_meta, yt_ids, window, cx);
    }

    fn start_trailer_resolution(
        &mut self,
        meta: MetaDetail,
        yt_ids: Vec<String>,
        _window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.open_dropdown = OpenDropdown::None;
        self.close_hover_stage(cx);
        self.stop_preview_trailer(None, cx);
        if !self.libmpv_available {
            let fallback_url = best_trailer_watch_url(&meta.id, &yt_ids, &meta.name);
            open_url_in_browser(&fallback_url);
            self.show_toast(
                "libmpv-2.dll bulunamadı — fragman tarayıcıda açılıyor",
                false,
                cx,
            );
            return;
        }
        let gen = self.bump_trailer_gen();
        let trailer_gen_atomic = self.trailer_gen_atomic.clone();
        self.trailer_loading = true;
        if !self.demo_showcase {
            self.show_toast(format!("{} — Fragman hazırlanıyor...", meta.name), false, cx);
        }

        let imdb_id = meta.id.clone();
        let title = meta.name.clone();
        let yt_ids_req = yt_ids.clone();
        let mpv = self.mpv.clone();
        let is_demo_showcase = self.demo_showcase;
        let showcase_seek_sec = self.showcase_trailer_seek_sec;

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let resolve_res = crate::tokio_handle()
                .spawn(async move { resolve_trailer_stream(&imdb_id, &yt_ids_req, &title).await })
                .await;

            match resolve_res {
                Ok(Ok(resolved)) => {
                    let still_current = this
                        .update(cx, |app, cx| {
                            if app.trailer_gen != gen {
                                return false;
                            }
                            app.trailer_loading = false;
                            let mut hydrated_meta = meta.clone();
                            if hydrated_meta.name.trim().is_empty()
                                || hydrated_meta.name.eq_ignore_ascii_case(&hydrated_meta.id)
                            {
                                let clean_title = resolved
                                    .title
                                    .split(" — ")
                                    .next()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or(resolved.title.as_str());
                                if !clean_title.is_empty() {
                                    hydrated_meta.name = clean_title.to_string();
                                }
                            }
                            app.now_playing_meta = Some(hydrated_meta);
                            app.now_playing_episode = None;
                            app.now_playing_stream = None;
                            app.player_bar_expanded = true;
                            app.demo_player_mode = None;
                            app.up_next_dismissed = true;
                            app.last_auto_skip_id = None;
                            app.skip_segments.clear();
                            app.sub_candidates.clear();
                            app.sub_active_index = None;
                            app.reset_ai_subtitle_state();
                            app.close_player_popovers(cx);

                            if app.demo_showcase {
                                // Showcase capture mode: real 1080p cinema frame + full Cinema HUD
                                app.hud_pinned_for_demo = true;
                                app.hud_visible = true;
                                app.playing_trailer = false;
                                app.trailer_source_label = None;
                                app.enter_player_route(None, cx);
                                if app.showcase_cinema_overlay == Some(DemoPlayerMode::AiSub) {
                                    app.seed_demo_ai_sub_fallout_overlay();
                                    app.sub_studio_open = true;
                                    app.sub_studio_tab = SubStudioTab::Subtitles;
                                    cx.notify();
                                }
                            } else {
                                app.playing_trailer = true;
                                app.trailer_source_label = Some(resolved.source_label.clone());
                                app.hud_pinned_for_demo = false;
                                app.enter_player_route(None, cx);
                            }
                            true
                        })
                        .unwrap_or(false);

                    if !still_current {
                        return;
                    }

                    let stream_url = resolved.stream_url.clone();
                    let trailer_title = resolved.title.clone();
                    let headers = resolved.http_headers.clone();
                    let watch_url = resolved.watch_url.clone();
                    let source_label = resolved.source_label.clone();

                    let play_res = crate::tokio_handle()
                        .spawn_blocking(move || -> anyhow::Result<()> {
                            if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                                return Ok(());
                            }
                            mpv.play_url_with_headers(&stream_url, Some(&trailer_title), &headers)?;
                            if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                                return Ok(());
                            }
                            let _ = mpv.apply_shader_profile(ShaderProfile::Off);
                            if is_demo_showcase {
                                if !mpv.state().muted {
                                    let _ = mpv.set_muted(true);
                                }
                                if showcase_seek_sec > 0.5 {
                                    for _ in 0..60 {
                                        if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                                            return Ok(());
                                        }
                                        std::thread::sleep(Duration::from_millis(100));
                                        if trailer_gen_atomic.load(Ordering::SeqCst) != gen {
                                            return Ok(());
                                        }
                                        let st = mpv.state();
                                        if !st.idle && st.duration > showcase_seek_sec {
                                            if trailer_gen_atomic.load(Ordering::SeqCst) == gen {
                                                let _ = mpv.seek_absolute(showcase_seek_sec);
                                            }
                                            std::thread::sleep(Duration::from_millis(250));
                                            break;
                                        }
                                    }
                                }
                            }
                            Ok(())
                        })
                        .await;

                    let _ = this.update(cx, |app, cx| {
                        if app.trailer_gen != gen {
                            return;
                        }
                        match play_res {
                            Ok(Ok(())) => {
                                if !app.demo_showcase {
                                    app.show_player_osd(format!("Fragman · {source_label}"), cx);
                                } else {
                                    cx.notify();
                                }
                            }
                            Ok(Err(err)) => {
                                app.playing_trailer = false;
                                app.trailer_source_label = None;
                                app.exit_player_to_previous(None, false, cx);
                                open_url_in_browser(&watch_url);
                                app.show_toast(
                                    format!("Oynatıcı başlatılamadı ({err}) — tarayıcıda açılıyor"),
                                    false,
                                    cx,
                                );
                            }
                            Err(err) => {
                                app.playing_trailer = false;
                                app.trailer_source_label = None;
                                app.exit_player_to_previous(None, false, cx);
                                open_url_in_browser(&watch_url);
                                app.show_toast(
                                    format!("Fragman görevi başarısız ({err}) — tarayıcıda açılıyor"),
                                    false,
                                    cx,
                                );
                            }
                        }
                    });
                }
                Ok(Err(_)) | Err(_) => {
                    let fallback_url = best_trailer_watch_url(&meta.id, &yt_ids, &meta.name);
                    let _ = this.update(cx, |app, cx| {
                        if app.trailer_gen != gen {
                            return;
                        }
                        app.trailer_loading = false;
                        open_url_in_browser(&fallback_url);
                        app.show_toast(
                            format!(
                                "{} — doğrudan akış bulunamadı, fragman tarayıcıda açılıyor",
                                meta.name
                            ),
                            false,
                            cx,
                        );
                    });
                }
            }
        })
        .detach();
    }

    /// Seamless 1-click transition from In-App Trailer Mode straight into the actual movie/series!
    pub fn watch_feature_from_trailer(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        // P1 #4: Immediately invalidate any in-flight trailer seek loop before starting feature playback!
        self.bump_trailer_gen();
        let Some(meta) = self.now_playing_meta.clone() else {
            self.exit_player_to_previous(window, true, cx);
            return;
        };
        let mt = meta.media_type.clone();
        let id = meta.id.clone();
        let name = meta.name.clone();

        self.playing_trailer = false;
        self.trailer_source_label = None;

        // If Detail streams for this exact title are already loaded, jump right into playback!
        let already_ready = self
            .detail_meta
            .as_ref()
            .map(|d| d.id == id && d.media_type == mt)
            .unwrap_or(false);
        if already_ready {
            if let Some(best) = self.stream_rank.best.clone() {
                self.close_quick_preview(cx);
                self.play_ranked_stream(best, true, cx);
                return;
            }
        }

        self.exit_player_to_previous(window, true, cx);
        self.close_quick_preview(cx);
        self.show_toast(format!("{name} — en iyi kaynak hazırlanıyor..."), false, cx);
        self.play_meta_smart(mt, id, cx);
    }

    pub fn play_ranked_stream(
        &mut self,
        ranked: RankedStream,
        use_failover: bool,
        cx: &mut Context<Self>,
    ) {
        self.play_ranked_stream_internal(ranked, use_failover, None, cx);
    }

    fn play_ranked_stream_internal(
        &mut self,
        ranked: RankedStream,
        use_failover: bool,
        resume_pos: Option<f64>,
        cx: &mut Context<Self>,
    ) {
        if !self.libmpv_available {
            self.pending_autoplay_streams = false;
            self.detail_play_preparing = false;
            self.request_libmpv_bootstrap_for_playback(
                PendingPlaybackAction::PlayRankedStream {
                    ranked,
                    use_failover,
                    resume_pos,
                },
                cx,
            );
            return;
        }

        let Some(meta) = self
            .detail_meta
            .clone()
            .or_else(|| self.now_playing_meta.clone())
        else {
            return;
        };

        self.demo_chapters_override = None;
        self.playing_trailer = false;
        self.trailer_source_label = None;
        self.detail_play_preparing = false;
        self.player_recovery_open = false;
        self.player_zero_streams = false;

        let ep_info = self
            .selected_episode
            .and_then(|(s, e)| {
                meta.episodes
                    .iter()
                    .find(|ep| ep.season == s && ep.episode == e)
                    .cloned()
            })
            .or_else(|| {
                self.now_playing_episode
                    .clone()
                    .filter(|_| meta.media_type == "series")
            });
        let playback_title = match &ep_info {
            Some(ep) => format!("{} — S{} E{} · {}", meta.name, ep.season, ep.episode, ep.title),
            None => meta.name.clone(),
        };

        // Preserve saved resume position for `(imdb_id, season, episode)` without overwriting
        // LibraryStore or pushing `time_offset = 0` to Stremio Cloud before `first_frame_ready`!
        let (ep_s, ep_e) = ep_info
            .as_ref()
            .map(|e| (Some(e.season), Some(e.episode)))
            .unwrap_or((None, None));
        let effective_resume = resume_pos
            .filter(|&p| p > 3.0)
            .or_else(|| compute_library_resume_pos(&self.library, &meta.id, ep_s, ep_e));
        self.pending_resume_pos = effective_resume;

        let target_video_id = ep_info
            .as_ref()
            .map(|e| e.id.clone())
            .or_else(|| self.selected_video_id.clone())
            .unwrap_or_else(|| meta.id.clone());
        let matches_prefetched = self
            .pending_prefetched_video_id
            .as_deref()
            == Some(target_video_id.as_str());
        let consumed_prefetched_skip = if matches_prefetched {
            self.pending_prefetched_skip_segments.take()
        } else {
            self.pending_prefetched_skip_segments = None;
            None
        };
        let consumed_prefetched_subs = if matches_prefetched {
            std::mem::take(&mut self.pending_prefetched_sub_candidates)
        } else {
            self.pending_prefetched_sub_candidates.clear();
            Vec::new()
        };
        let consumed_prefetched_tr_vtt = if matches_prefetched {
            self.pending_prefetched_tr_vtt.take()
        } else {
            self.pending_prefetched_tr_vtt = None;
            None
        };
        self.pending_prefetched_video_id = None;

        self.now_playing_meta = Some(meta.clone());
        self.now_playing_episode = ep_info.clone();
        self.now_playing_stream = Some(ranked.clone());
        self.last_failover_osd_idx = None;
        self.player_bar_expanded = true;
        self.demo_player_mode = None;
        self.demo_chapters_override = None;
        self.hud_pinned_for_demo = false;
        self.up_next_dismissed = false;
        self.last_auto_skip_id = None;
        self.skip_segments = consumed_prefetched_skip.clone().unwrap_or_default();
        self.reset_episode_subtitle_state();
        if !consumed_prefetched_subs.is_empty() {
            self.sub_candidates = consumed_prefetched_subs;
        }
        if let Some(tr_vtt) = consumed_prefetched_tr_vtt {
            self.pending_prefetched_video_id = Some(target_video_id.clone());
            self.pending_prefetched_tr_vtt = Some(tr_vtt);
        }
        self.enter_player_route(None, cx);

        let bridge = self.streaming_bridge.clone();
        let mpv = self.mpv.clone();
        let has_debrid = self.config.has_debrid;
        let blacklisted_keys = self.active_blacklisted_stream_keys();
        let include_backups = self.config.auto_play_failover && (use_failover || !self.stream_rank.ranked.is_empty());
        let failover_candidates = build_failover_candidate_list(
            &ranked,
            &self.stream_rank.failover_queue,
            &self.stream_rank.ranked,
            &blacklisted_keys,
            include_backups,
        );

        // Pre-resolve candidates synchronously (pure CPU) so we know immediately whether
        // the local streaming server must be warmed up before entering libmpv.
        let mut prepared_candidates = Vec::with_capacity(failover_candidates.len());
        for cand in &failover_candidates {
            if let Ok(resolved) = bridge.resolve_addon_stream(&cand.stream) {
                if resolved.kind == StreamKind::ExternalUrl {
                    continue;
                }
                let mut tracker_sources = cand.stream.sources.clone();
                if let Some(raw_url) = cand.stream.url.as_deref() {
                    if raw_url.trim_start().to_ascii_lowercase().starts_with("magnet:?") {
                        if let Ok((_, magnet_trackers)) = resolve_magnet_info_hash(raw_url) {
                            tracker_sources.extend(magnet_trackers);
                        }
                    }
                }
                let label = cand.meta.spec_summary(false);
                let display_label = if label.is_empty() {
                    cand.meta.addon_name.clone()
                } else {
                    label
                };
                prepared_candidates.push((cand.clone(), resolved, display_label, tracker_sources));
            }
        }

        if prepared_candidates.is_empty() {
            self.active_failover_streams.clear();
            self.player_recovery_open = true;
            self.player_zero_streams = self.stream_rank.ranked.is_empty();
            self.hud_visible = true;
            self.show_toast("Seçilen kaynak doğrudan oynatılamıyor", true, cx);
            return;
        }

        self.play_gen = self.play_gen.wrapping_add(1);
        self.bump_trailer_gen();
        let gen = self.play_gen;

        let needs_server = prepared_candidates
            .iter()
            .any(|(_, resolved, _, _)| resolved.requires_server);
        let server_known_online = self
            .server_health
            .as_ref()
            .map(|h| h.online)
            .unwrap_or(false);
        let server_recently_verified = server_known_online
            && self
                .server_health_checked_at
                .map(|t| t.elapsed() < Duration::from_secs(30))
                .unwrap_or(false);

        if needs_server && !server_known_online {
            self.server_starting = true;
            self.show_toast("Akış sunucusu başlatılıyor...", false, cx);
        }

        // Determine content-aware GPU shader profile before playback
        let auto_shader = self.config.auto_shader;
        let recommended_shader: ShaderProfile = if auto_shader {
            let (w, h) = match ranked.meta.resolution {
                Resolution::Uhd4k => (3840, 2160),
                Resolution::Fhd1080 => (1920, 1080),
                Resolution::Hd720 => (1280, 720),
                _ => (1280, 720),
            };
            select_auto_shader_profile(
                &meta.media_type,
                &meta.id,
                &meta.genres,
                ranked.meta.resolution.label(),
                w,
                h,
                ranked.meta.is_hdr,
                ranked.meta.is_dv,
            )
            .into()
        } else {
            ShaderProfile::Off
        };
        let sub_style: SubStylePreset = self.config.sub_style.into();
        let sub_scale = self.config.sub_scale;
        let sub_pos = self.config.sub_pos;
        let night_mode_audio = self.config.night_mode_audio;
        let auto_load_sub = self.config.auto_load_sub;
        let skip_enabled = self.config.skip_intro_enabled;
        let has_prefetched_skip = consumed_prefetched_skip.is_some();
        let has_prefetched_sub_vtt = self.pending_prefetched_tr_vtt.is_some();
        let allow_server_auto_bootstrap = !self.demo_showcase
            && self
                .last_server_bootstrap_ok_at
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
        let retry_ranked = ranked.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            // 1. Auto-start / auto-heal local streaming server and warm-register trackers on Tokio.
            //    Skip localhost RTT probe completely when server was confirmed online < 30s ago!
            //    If no local server binary exists yet on a fresh PC, auto-provision `StreamingServer`
            //    seamlessly and resume playback upon completion!
            let mut server_online = true;
            let mut server_start_err: Option<String> = None;

            if needs_server && !server_recently_verified {
                let bridge_probe = bridge.clone();
                let pre_health = crate::tokio_handle()
                    .spawn(async move { bridge_probe.check_health_async().await })
                    .await
                    .ok();

                if let Some(health) = pre_health.filter(|h| h.online) {
                    server_online = true;
                    let _ = this.update(cx, |app, cx| {
                        app.server_starting = false;
                        app.server_health_checked_at = Some(Instant::now());
                        app.server_health = Some(health);
                        cx.notify();
                    });
                } else {
                    let has_local_server = crate::tokio_handle()
                        .spawn_blocking(discover_local_streaming_server)
                        .await
                        .ok()
                        .flatten()
                        .is_some();

                    if !has_local_server && allow_server_auto_bootstrap {
                        let delegated = this
                            .update(cx, |app, cx| {
                                if app.play_gen != gen {
                                    return false;
                                }
                                app.server_starting = true;
                                app.pending_playback_after_bootstrap =
                                    Some(PendingPlaybackAction::PlayRankedStream {
                                        ranked: retry_ranked.clone(),
                                        use_failover,
                                        resume_pos: effective_resume,
                                    });
                                let status_lbl = "P2P akış sunucusu hazırlanıyor...";
                                if !promote_running_bootstrap_for_component(
                                    &mut app.bootstrap_state,
                                    RuntimeComponent::StreamingServer,
                                    Some(status_lbl),
                                ) {
                                    app.bootstrap_single_runtime_with_label(
                                        RuntimeComponent::StreamingServer,
                                        true,
                                        Some(status_lbl.to_string()),
                                        cx,
                                    );
                                }
                                app.show_toast(status_lbl, false, cx);
                                true
                            })
                            .unwrap_or(false);
                        if delegated {
                            return;
                        }
                    }

                    let bridge_start = bridge.clone();
                    let start_res = crate::tokio_handle()
                        .spawn(async move { bridge_start.ensure_server_running_async().await })
                        .await;

                    match start_res {
                        Ok(Ok(health)) => {
                            server_online = health.online;
                            let _ = this.update(cx, |app, cx| {
                                app.server_starting = false;
                                app.server_health_checked_at = Some(Instant::now());
                                app.server_health = Some(health);
                                cx.notify();
                            });
                        }
                        Ok(Err(err)) => {
                            server_online = false;
                            let msg = err.to_string();
                            server_start_err = Some(msg.clone());
                            let base_url = bridge.base_url().to_string();
                            let _ = this.update(cx, |app, cx| {
                                app.server_starting = false;
                                app.server_health_checked_at = Some(Instant::now());
                                app.server_health = Some(ServerHealth {
                                    online: false,
                                    base_url,
                                    server_version: None,
                                    advertised_base_url: None,
                                    cache_size_bytes: None,
                                    transcode_profiles: Vec::new(),
                                    latency_ms: 0,
                                    error: Some(msg),
                                });
                                cx.notify();
                            });
                        }
                        Err(err) => {
                            server_online = false;
                            server_start_err = Some(err.to_string());
                            let _ = this.update(cx, |app, cx| {
                                app.server_starting = false;
                                cx.notify();
                            });
                        }
                    }
                }
            }

            // Bail quietly if the user already started a newer playback while the server booted.
            let still_current = this
                .update(cx, |app, _| app.play_gen == gen)
                .unwrap_or(false);
            if !still_current {
                return;
            }

            // Fire-and-forget non-blocking P2P warmup (0ms wait before launching libmpv!)
            if needs_server && server_online {
                if let Some((_, primary_resolved, _, primary_sources)) = prepared_candidates
                    .iter()
                    .find(|(_, r, _, _)| r.requires_server && r.info_hash.is_some())
                {
                    if let Some(hash) = primary_resolved.info_hash.clone() {
                        let sources_clone = primary_sources.clone();
                        let bridge_warm = bridge.clone();
                        crate::tokio_handle().spawn(async move {
                            let _ = bridge_warm
                                .warm_register_torrent_async(&hash, &sources_clone)
                                .await;
                        });
                    }
                }
            }

            let still_current = this
                .update(cx, |app, _| app.play_gen == gen)
                .unwrap_or(false);
            if !still_current {
                return;
            }

            let mut active_streams: Vec<RankedStream> = Vec::new();
            let mut resolved_list: Vec<(crate::player::ResolvedStream, String)> = Vec::new();
            for (cand, resolved, label, _) in prepared_candidates {
                if !resolved.requires_server || server_online {
                    active_streams.push(cand);
                    resolved_list.push((resolved, label));
                    if resolved_list.len() >= FAILOVER_MAX_CANDIDATES {
                        break;
                    }
                }
            }

            if resolved_list.is_empty() {
                let err_msg = if needs_server && !server_online {
                    let detail = server_start_err
                        .as_deref()
                        .unwrap_or("bağlantı kurulamadı");
                    if has_debrid {
                        format!(
                            "Yerel akış sunucusu ({}) başlatılamadı ({detail}). Stremio kurulu olduğundan emin olun veya [RD+] doğrudan akış seçin.",
                            bridge.base_url()
                        )
                    } else {
                        format!(
                            "Yerel akış sunucusu ({}) başlatılamadı ({detail}). Torrent oynatmak için Stremio veya Stremio Service kurulu olmalıdır.",
                            bridge.base_url()
                        )
                    }
                } else {
                    "Seçilen kaynak doğrudan oynatılamıyor".to_string()
                };

                let _ = this.update(cx, |app, cx| {
                    if app.play_gen != gen {
                        return;
                    }
                    app.active_failover_streams.clear();
                    app.player_recovery_open = true;
                    app.hud_visible = true;
                    app.show_toast(err_msg, true, cx);
                });
                return;
            }

            let _ = this.update(cx, |app, _| {
                if app.play_gen == gen {
                    if let Some(first_stream) = active_streams.first().cloned() {
                        app.now_playing_stream = Some(first_stream);
                    }
                    app.active_failover_streams = active_streams;
                    app.last_failover_osd_idx = None;
                }
            });

            // 2. Apply subtitle style, night-mode audio & content-aware shader UNCONDITIONALLY
            //    BEFORE `loadfile` (fixes P1 #7 stuck shader when `auto_shader` is disabled and
            //    avoids post-load shader pipeline recompilation stalls!), then launch failover.
            let launch_res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<()> {
                    let _ = mpv.apply_sub_style(sub_style);
                    let _ = mpv.set_sub_scale(sub_scale);
                    let _ = mpv.set_sub_pos(sub_pos);
                    let _ = mpv.set_night_mode_audio(night_mode_audio);
                    let _ = mpv.apply_shader_profile(recommended_shader);

                    mpv.start_with_resolved_failover(
                        resolved_list,
                        Some(&playback_title),
                        0,
                    )?;
                    Ok(())
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != gen {
                    return;
                }
                match launch_res {
                    Ok(Ok(())) => {
                        // Fire skip-segments and subtitle auto-match immediately at T=0!
                        if skip_enabled && !has_prefetched_skip {
                            app.load_skip_segments_for_now_playing(cx);
                        }
                        if auto_load_sub {
                            if has_prefetched_sub_vtt {
                                app.sub_pending_auto_apply = true;
                                if app.mpv_state.first_frame_ready {
                                    app.sub_pending_auto_apply = false;
                                    app.run_auto_subtitle_selection(cx);
                                }
                            } else {
                                app.search_and_auto_match_subtitles(true, cx);
                            }
                        }
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        if let Some(failed) = app.now_playing_stream.clone() {
                            app.record_failed_stream(&failed);
                        }
                        app.player_recovery_open = true;
                        app.hud_visible = true;
                        app.show_toast(err.to_string(), true, cx);
                    }
                    Err(err) => {
                        app.player_recovery_open = true;
                        app.hud_visible = true;
                        app.show_toast(format!("Oynatma hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    fn load_skip_segments_for_now_playing(&mut self, cx: &mut Context<Self>) {
        let Some(meta) = self.now_playing_meta.clone() else {
            return;
        };
        let expected_play_gen = self.play_gen;
        let season = self.now_playing_episode.as_ref().map(|e| e.season);
        let episode = self.now_playing_episode.as_ref().map(|e| e.episode);
        let http = self.client.http().clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    fetch_skip_segments(&http, Some(meta.id.as_str()), None, season, episode, None)
                        .await
                })
                .await;
            if let Ok(mut segs) = res {
                let _ = this.update(cx, |app, cx| {
                    if app.play_gen != expected_play_gen {
                        return;
                    }
                    if app.mpv_state.duration > 30.0 {
                        clamp_open_ended_credits_segments(&mut segs, app.mpv_state.duration);
                    }
                    app.skip_segments = segs;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn mpv_toggle_pause(&mut self, cx: &mut Context<Self>) {
        match self.mpv.toggle_pause() {
            Ok(paused) => {
                self.mpv_state.paused = paused;
                if matches!(self.route, Route::Player) {
                    self.wake_player_hud(cx);
                    self.show_player_osd(
                        if paused { "Duraklatıldı" } else { "Oynatılıyor" },
                        cx,
                    );
                } else {
                    cx.notify();
                }
            }
            Err(err) => {
                self.show_toast(format!("Oynatıcı hazır değil: {err}"), true, cx);
            }
        }
    }

    pub fn mpv_seek_rel(&mut self, secs: f64, cx: &mut Context<Self>) {
        match self.mpv.seek_relative(secs) {
            Ok(()) => {
                if matches!(self.route, Route::Player) {
                    self.wake_player_hud(cx);
                    let sign = if secs >= 0.0 { "+" } else { "" };
                    self.show_player_osd(format!("{sign}{:.0} sn", secs), cx);
                }
            }
            Err(err) => {
                self.show_toast(format!("Sarım uygulanamadı: {err}"), true, cx);
            }
        }
    }

    /// Coalesces rapid `Left`/`Right` arrow key repeats over a `120ms` window so holding an
    /// arrow key accumulates a single clean `seek_relative` command with instant OSD preview.
    pub fn mpv_seek_rel_coalesced(&mut self, delta: f64, cx: &mut Context<Self>) {
        self.pending_arrow_seek_delta += delta;
        let total = self.pending_arrow_seek_delta;
        self.pending_arrow_seek_gen = self.pending_arrow_seek_gen.wrapping_add(1);
        let gen = self.pending_arrow_seek_gen;
        if matches!(self.route, Route::Player) {
            self.wake_player_hud(cx);
            let sign = if total >= 0.0 { "+" } else { "" };
            self.show_player_osd(format!("{sign}{:.0} sn", total), cx);
        }

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.pending_arrow_seek_gen != gen {
                    return;
                }
                let seek_delta = std::mem::take(&mut app.pending_arrow_seek_delta);
                if seek_delta.abs() > 0.01 {
                    if let Err(err) = app.mpv.seek_relative(seek_delta) {
                        app.show_toast(format!("Sarım uygulanamadı: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn mpv_seek_abs(&mut self, secs: f64, cx: &mut Context<Self>) {
        if let Err(err) = self.mpv.seek_absolute(secs) {
            self.show_toast(format!("Konuma gidilemedi: {err}"), true, cx);
        }
    }

    pub fn mpv_set_volume(&mut self, volume: f64, cx: &mut Context<Self>) {
        let clamped = volume.clamp(0.0, 200.0);
        if self.mpv_state.muted && clamped > 0.0 {
            let _ = self.mpv.set_muted(false);
            self.mpv_state.muted = false;
        }
        let _ = self.mpv.set_volume(clamped);
        self.mpv_state.volume = clamped;
        if matches!(self.route, Route::Player) {
            self.show_player_osd(format!("Ses %{:.0}", clamped), cx);
        } else {
            cx.notify();
        }
    }

    pub fn mpv_adjust_volume(&mut self, delta: f64, cx: &mut Context<Self>) {
        let next = (self.mpv_state.volume + delta).clamp(0.0, 200.0);
        self.mpv_set_volume(next, cx);
    }

    pub fn mpv_toggle_mute(&mut self, cx: &mut Context<Self>) {
        if let Ok(muted) = self.mpv.toggle_mute() {
            self.mpv_state.muted = muted;
            if matches!(self.route, Route::Player) {
                self.wake_player_hud(cx);
                self.show_player_osd(
                    if muted {
                        "Sessiz".to_string()
                    } else {
                        format!("Ses %{:.0}", self.mpv_state.volume)
                    },
                    cx,
                );
            } else {
                cx.notify();
            }
        }
    }

    pub fn mpv_select_audio_track(&mut self, aid: Option<i64>, cx: &mut Context<Self>) {
        let _ = self.mpv.select_audio_track(aid);
        self.mpv_state.active_aid = aid;
        let label = aid
            .and_then(|id| {
                self.mpv_state
                    .audio_tracks()
                    .into_iter()
                    .find(|tr| tr.id == id)
                    .map(|tr| {
                        tr.title
                            .clone()
                            .or_else(|| tr.lang.as_deref().map(str::to_uppercase))
                            .unwrap_or_else(|| format!("Parça #{id}"))
                    })
            })
            .unwrap_or_else(|| "Sessiz".to_string());
        self.show_feedback(format!("Ses · {label}"), false, cx);
    }

    pub fn mpv_cycle_audio_track(&mut self, cx: &mut Context<Self>) {
        let tracks = self.mpv_state.audio_tracks();
        if tracks.is_empty() {
            self.show_player_osd("Ses parçası bulunamadı", cx);
            return;
        }
        let cur_pos = self
            .mpv_state
            .active_aid
            .and_then(|aid| tracks.iter().position(|t| t.id == aid));
        let next_idx = match cur_pos {
            Some(i) => (i + 1) % tracks.len(),
            None => 0,
        };
        let next_id = tracks[next_idx].id;
        self.wake_player_hud(cx);
        self.mpv_select_audio_track(Some(next_id), cx);
    }

    pub fn mpv_toggle_night_mode_audio(&mut self, cx: &mut Context<Self>) {
        let next = !self.config.night_mode_audio;
        self.config.night_mode_audio = next;
        self.persist_config_async();
        let _ = self.mpv.set_night_mode_audio(next);
        self.mpv_state.night_mode_audio = next;
        let msg = if next {
            "Gece Modu: Açık"
        } else {
            "Gece Modu: Kapalı"
        };
        if matches!(self.route, Route::Player) {
            self.wake_player_hud(cx);
            self.show_player_osd(msg, cx);
        } else {
            self.show_toast(msg, false, cx);
        }
    }

    pub fn mpv_adjust_audio_delay(&mut self, delta_secs: f64, cx: &mut Context<Self>) {
        let next = match self.mpv.adjust_audio_delay(delta_secs) {
            Ok(v) => v,
            Err(_) => (self.mpv_state.audio_delay + delta_secs).clamp(-5.0, 5.0),
        };
        self.mpv_state.audio_delay = next;
        let ms = (next * 1000.0).round() as i64;
        let msg = if ms == 0 {
            "Ses Gecikmesi: 0 ms".to_string()
        } else {
            format!("Ses Gecikmesi: {ms:+} ms")
        };
        if matches!(self.route, Route::Player) {
            self.wake_player_hud(cx);
            self.show_player_osd(msg, cx);
        } else {
            self.show_feedback(msg, false, cx);
        }
    }

    pub fn mpv_reset_audio_delay(&mut self, cx: &mut Context<Self>) {
        let _ = self.mpv.set_audio_delay(0.0);
        self.mpv_state.audio_delay = 0.0;
        if matches!(self.route, Route::Player) {
            self.wake_player_hud(cx);
            self.show_player_osd("Ses Gecikmesi: 0 ms", cx);
        } else {
            self.show_feedback("Ses Gecikmesi: 0 ms", false, cx);
        }
    }

    fn format_chapter_osd(idx: usize, total: usize, title: &str) -> String {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            format!("Sahne {}/{total}", idx + 1)
        } else {
            format!("Sahne {}/{total} · {trimmed}", idx + 1)
        }
    }

    pub fn mpv_prev_chapter(&mut self, cx: &mut Context<Self>) {
        let total = self.mpv_state.chapters.len();
        if total == 0 {
            self.show_feedback("Bu videoda sahne bilgisi yok", false, cx);
            return;
        }
        match self.mpv.prev_chapter() {
            Ok(Some(ch)) => {
                let idx = chapter_at_time(&self.mpv_state.chapters, ch.time)
                    .map(|(i, _)| i)
                    .or_else(|| {
                        self.mpv_state
                            .chapters
                            .iter()
                            .position(|c| (c.time - ch.time).abs() < 0.05 && c.title == ch.title)
                    })
                    .unwrap_or(0);
                self.mpv_state.current_chapter = Some(idx);
                let msg = Self::format_chapter_osd(idx, total, &ch.title);
                self.wake_player_hud(cx);
                self.show_player_osd(msg, cx);
            }
            Ok(None) | Err(_) if self.demo_chapters_override.is_some() => {
                let cur = self.mpv_state.current_chapter.unwrap_or(0);
                let next_idx = cur.saturating_sub(1);
                self.mpv_seek_chapter(next_idx, cx);
            }
            Ok(None) => {
                self.wake_player_hud(cx);
                self.show_player_osd("İlk sahnedesiniz", cx);
            }
            Err(err) => {
                self.show_toast(format!("Önceki sahneye geçilemedi: {err}"), true, cx);
            }
        }
    }

    pub fn mpv_next_chapter(&mut self, cx: &mut Context<Self>) {
        let total = self.mpv_state.chapters.len();
        if total == 0 {
            self.show_feedback("Bu videoda sahne bilgisi yok", false, cx);
            return;
        }
        match self.mpv.next_chapter() {
            Ok(Some(ch)) => {
                let idx = chapter_at_time(&self.mpv_state.chapters, ch.time)
                    .map(|(i, _)| i)
                    .or_else(|| {
                        self.mpv_state
                            .chapters
                            .iter()
                            .position(|c| (c.time - ch.time).abs() < 0.05 && c.title == ch.title)
                    })
                    .unwrap_or(0);
                self.mpv_state.current_chapter = Some(idx);
                let msg = Self::format_chapter_osd(idx, total, &ch.title);
                self.wake_player_hud(cx);
                self.show_player_osd(msg, cx);
            }
            Ok(None) | Err(_) if self.demo_chapters_override.is_some() => {
                let cur = self.mpv_state.current_chapter.unwrap_or(0);
                let next_idx = (cur + 1).min(total.saturating_sub(1));
                self.mpv_seek_chapter(next_idx, cx);
            }
            Ok(None) => {
                self.wake_player_hud(cx);
                self.show_player_osd("Son sahnedesiniz", cx);
            }
            Err(err) => {
                self.show_toast(format!("Sonraki sahneye geçilemedi: {err}"), true, cx);
            }
        }
    }

    pub fn mpv_seek_chapter(&mut self, index: usize, cx: &mut Context<Self>) {
        let total = self.mpv_state.chapters.len();
        let Some(ch) = self.mpv_state.chapters.get(index).cloned() else {
            return;
        };
        let _ = self.mpv.seek_chapter(index);
        self.mpv_state.current_chapter = Some(index);
        let msg = Self::format_chapter_osd(index, total, &ch.title);
        self.wake_player_hud(cx);
        self.show_player_osd(msg, cx);
    }

    pub fn mpv_capture_screenshot(&mut self, mode: ScreenshotMode, cx: &mut Context<Self>) {
        let title = if let Some(meta) = self.now_playing_meta.as_ref() {
            if let Some(ep) = self.now_playing_episode.as_ref() {
                format!("{}_S{:02}E{:02}", meta.name, ep.season, ep.episode)
            } else {
                meta.name.clone()
            }
        } else if let Some(t) = self
            .mpv_state
            .media_title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            t.to_string()
        } else {
            "AetherPlayer".to_string()
        };
        let time_pos = self.mpv_state.time_pos.max(0.0);
        let mpv = self.mpv.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<String> {
                    let path = build_screenshot_path(&title, time_pos);
                    mpv.capture_screenshot(&path, mode)?;
                    let file_name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("screenshot.png")
                        .to_string();
                    Ok(file_name)
                })
                .await;

            let _ = this.update(cx, |app, cx| match res {
                Ok(Ok(file_name)) => {
                    app.show_feedback(
                        format!("Ekran görüntüsü kaydedildi · {file_name}"),
                        false,
                        cx,
                    );
                }
                Ok(Err(err)) => {
                    app.show_toast(format!("Ekran görüntüsü alınamadı: {err}"), true, cx);
                }
                Err(err) => {
                    app.show_toast(format!("Ekran görüntüsü görevi hatası: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    pub fn mpv_toggle_sub_visibility(&mut self, cx: &mut Context<Self>) {
        // Cancel any active "Ne Dedi?" temporary auto-hide timer when user toggles visibility manually
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        let next = match self.mpv.toggle_sub_visibility() {
            Ok(vis) => vis,
            Err(_) => !self.mpv_state.sub_visibility,
        };
        self.mpv_state.sub_visibility = next;
        self.wake_player_hud(cx);
        self.show_player_osd(
            if next {
                "Altyazı: Açık"
            } else {
                "Altyazı: Gizli"
            },
            cx,
        );
    }

    pub fn mpv_set_speed(&mut self, speed: f64, cx: &mut Context<Self>) {
        let _ = self.mpv.set_speed(speed);
        self.mpv_state.speed = speed;
        self.show_feedback(format!("Hız {:.2}x", speed), false, cx);
    }

    pub fn mpv_apply_shader(&mut self, profile: ShaderProfile, cx: &mut Context<Self>) {
        match self.mpv.apply_shader_profile(profile) {
            Ok(res) => {
                self.mpv_state.shader_profile = profile;
                self.mpv_state.active_shader_names = res
                    .used_glsl_files
                    .iter()
                    .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
                    .collect();
                self.show_feedback(format!("Shader · {}", profile.label_tr()), false, cx);
            }
            Err(err) => {
                self.show_toast(format!("Shader uygulanamadı: {err}"), true, cx);
            }
        }
    }

    pub fn mpv_stop(&mut self, cx: &mut Context<Self>) {
        self.reset_ai_subtitle_state();
        self.pending_arrow_seek_gen = self.pending_arrow_seek_gen.wrapping_add(1);
        self.pending_arrow_seek_delta = 0.0;
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        self.up_next_countdown_started_at = None;
        self.mpv.cancel_failover();
        let _ = self.mpv.stop();
        self.mpv.clear_frame();
        self.mpv_state.active_url = None;
        self.mpv_state.first_frame_ready = false;
        self.mpv_state.idle = true;
        self.mpv_state.playing = false;
        self.sync_video_host_visible(false);
        self.active_failover_streams.clear();
        self.last_failover_osd_idx = None;
        self.evict_active_video_frame(None, cx);
        self.xray_open = false;
        self.audio_popover_open = false;
        self.shader_popover_open = false;
        self.player_settings_open = false;
        self.player_settings_page = PlayerSettingsPage::Root;
        self.show_toast("Oynatma durduruldu", false, cx);
    }

    pub fn mpv_cancel_failover(&mut self, cx: &mut Context<Self>) {
        self.mpv.cancel_failover();
        self.show_feedback("Otomatik yedekleme iptal edildi", false, cx);
    }

    pub fn trigger_skip_active_segment(&mut self, cx: &mut Context<Self>) {
        let (effective_pos, _) = effective_cinema_timeline(self);
        if let Some(seg) = active_skip_segment(&self.skip_segments, effective_pos).cloned() {
            if seg.kind == SkipSegmentKind::Credits && self.next_episode_info().is_some() {
                self.play_next_episode(cx);
                return;
            }
            let target = if self.demo_player_mode.is_some() && self.mpv_state.duration < 30.0 {
                (self.mpv_state.duration * 0.75).max(0.0)
            } else {
                seg.end_sec
            };
            let _ = self.mpv.seek_absolute(target);
            self.show_feedback(format!("{} uygulandı", seg.kind.label_tr()), false, cx);
        }
    }

    // ========================================================================
    // 3-TAB APPLE SUBTITLE STUDIO, MANUAL IMPORT, SYNC ENGINE & AI TRANSLATION
    // ========================================================================

    pub fn current_sub_episode_key(&self) -> Option<String> {
        let meta = self
            .now_playing_meta
            .as_ref()
            .or(self.detail_meta.as_ref())?;
        let ep = self
            .now_playing_episode
            .as_ref()
            .map(|e| (e.season, e.episode))
            .or(self.selected_episode);
        match ep {
            Some((s, e)) => Some(format!("{}:{s}:{e}", meta.id)),
            None => Some(meta.id.clone()),
        }
    }

    fn set_managed_ext_sid(&mut self, sid: Option<i64>) {
        self.sub_managed_ext_sid = sid;
        self.sub_online_mpv_sid = sid;
        self.ai_sub_mpv_sid = sid;
    }

    fn remove_managed_ext_subtitle_track(&mut self) {
        if let Some(sid) = self.sub_managed_ext_sid.take() {
            let _ = self.mpv.remove_subtitle_track(sid);
        }
        self.sub_online_mpv_sid = None;
        self.ai_sub_mpv_sid = None;
        if let Some(sec_sid) = self.sub_dual_secondary_sid.take() {
            let _ = self.mpv.set_secondary_sub(None);
            let _ = self.mpv.remove_subtitle_track(sec_sid);
        }
    }

    fn update_sub_diagnostics(&mut self, sub_fps_milli: Option<u32>, last_cue_end_sec: f64) {
        self.sub_fps_mismatch_hint = detect_fps_mismatch(
            sub_fps_milli,
            self.mpv_state.video_fps,
            last_cue_end_sec,
            self.mpv_state.duration,
        );
        self.sub_duration_warning =
            check_duration_mismatch(last_cue_end_sec, self.mpv_state.duration);
    }

    fn persist_current_sub_pref(&mut self) {
        if self.demo_showcase || self.playing_trailer {
            return;
        }
        let Some(ep_key) = self.current_sub_episode_key() else {
            return;
        };
        let existing = self.sub_prefs.get(&ep_key).cloned().unwrap_or_default();
        let (manual_vtt_path, manual_label) = if self.active_sub_is_manual {
            (
                self.active_sub_vtt_path
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string())
                    .or(existing.manual_vtt_path),
                self.active_sub_manual_label
                    .clone()
                    .or(existing.manual_label),
            )
        } else {
            (existing.manual_vtt_path, existing.manual_label)
        };
        let fingerprint = if !self.active_sub_fingerprint.is_empty() {
            self.active_sub_fingerprint.clone()
        } else {
            existing.sub_fingerprint
        };
        self.sub_prefs.upsert(
            ep_key,
            SubEpisodePref {
                sub_fingerprint: fingerprint,
                sub_delay: self.mpv_state.sub_delay,
                affine_a: self.active_sub_affine.0,
                affine_b: self.active_sub_affine.1,
                manual_vtt_path,
                manual_label,
                updated_at: 0,
            },
        );
        self.persist_sub_prefs_async();
    }

    fn reset_episode_subtitle_state(&mut self) {
        self.sub_search_gen = self.sub_search_gen.wrapping_add(1);
        self.sub_anchor_gen = self.sub_anchor_gen.wrapping_add(1);
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        self.remove_managed_ext_subtitle_track();
        self.sub_candidates.clear();
        self.sub_loading = false;
        self.sub_active_index = None;
        self.sub_status_msg = None;
        self.sub_blacklisted_urls.clear();
        self.sub_blacklisted_sids.clear();
        self.sub_pending_auto_apply = false;
        self.sub_active_online_url = None;
        self.sub_active_source_label = None;
        self.active_sub_raw_cues.clear();
        self.active_sub_vtt_path = None;
        self.active_sub_lang = None;
        self.sub_sync_point_a = None;
        self.sub_fps_mismatch_hint = None;
        self.sub_duration_warning = None;
        self.sub_anchor_sync_busy = false;
        self.sub_anchor_sync_result = None;
        self.active_sub_affine = (1.0, 0.0);
        self.active_sub_fingerprint.clear();
        self.active_sub_is_manual = false;
        self.active_sub_manual_label = None;
        self.sub_single_tr_vtt_path = None;
        self.reset_ai_subtitle_state();
    }

    fn reset_subtitle_state_for_stream_switch(&mut self, cx: &mut Context<Self>) {
        self.sub_search_gen = self.sub_search_gen.wrapping_add(1);
        self.sub_anchor_gen = self.sub_anchor_gen.wrapping_add(1);
        self.remove_managed_ext_subtitle_track();
        self.sub_active_index = None;
        self.sub_active_online_url = None;
        self.sub_active_source_label = None;
        self.sub_blacklisted_sids.clear();
        self.sub_pending_auto_apply = false;
        self.pending_prefetched_tr_vtt = None;
        self.active_sub_raw_cues.clear();
        self.active_sub_vtt_path = None;
        self.active_sub_lang = None;
        self.sub_sync_point_a = None;
        self.sub_fps_mismatch_hint = None;
        self.sub_duration_warning = None;
        self.sub_anchor_sync_busy = false;
        self.sub_anchor_sync_result = None;
        self.active_sub_affine = (1.0, 0.0);
        self.active_sub_fingerprint.clear();
        self.active_sub_is_manual = false;
        self.active_sub_manual_label = None;
        self.sub_single_tr_vtt_path = None;
        self.reset_ai_subtitle_state();
        if self.config.auto_load_sub && !self.playing_trailer && self.now_playing_meta.is_some() {
            self.search_subtitles_internal(true, false, cx);
        }
    }

    fn current_video_match_context(&self) -> Option<(VideoMatchContext, String)> {
        let meta = self
            .now_playing_meta
            .as_ref()
            .or(self.detail_meta.as_ref())?;
        let (season, episode) = self
            .now_playing_episode
            .as_ref()
            .map(|e| (Some(e.season), Some(e.episode)))
            .or_else(|| self.selected_episode.map(|(s, e)| (Some(s), Some(e))))
            .unwrap_or((None, None));
        let release_name = self
            .now_playing_stream
            .as_ref()
            .map(|s| s.meta.release_title.clone())
            .unwrap_or_else(|| meta.name.clone());
        let release_group = self
            .now_playing_stream
            .as_ref()
            .and_then(|s| s.meta.release_group.clone());
        Some((
            VideoMatchContext {
                media_type: meta.media_type.clone(),
                imdb_id: meta.id.clone(),
                season,
                episode,
                release_name,
                release_group,
            },
            meta.name.clone(),
        ))
    }

    pub fn ai_ready_for_auto(&self) -> bool {
        is_ai_ready_for_auto(&self.config.ai_sub, self.local_ai_status.ready())
    }

    fn ordered_english_ai_sources(&self) -> Vec<AiSubSource> {
        build_ordered_english_ai_sources(
            &self.sub_candidates,
            &self.mpv_state.tracks,
            self.ffmpeg_available,
            &self.sub_blacklisted_urls,
            &self.sub_blacklisted_sids,
        )
    }

    fn reset_ai_subtitle_state(&mut self) {
        if let Some(cancel) = self.ai_sub_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.ai_sub_job_id = self.ai_sub_job_id.wrapping_add(1);
        self.sub_translating = false;
        self.ai_sub_progress = None;
        self.ai_sub_error = None;
        self.ai_sub_needs_setup = false;
        self.ai_sub_mpv_sid = None;
        self.ai_sub_source_label = None;
    }

    pub fn has_turkish_subtitle(&self) -> bool {
        has_turkish_subtitle_in(&self.sub_candidates, &self.mpv_state.tracks)
    }

    pub fn best_english_subtitle_source(&self) -> Option<AiSubSource> {
        self.ordered_english_ai_sources()
            .into_iter()
            .next()
            .or_else(|| {
                best_english_subtitle_source_in(
                    &self.sub_candidates,
                    &self.mpv_state.tracks,
                    self.ffmpeg_available,
                )
            })
    }

    /// Returns `Some(AiSubSource::Embedded { .. })` when `track` is an embedded non-external
    /// non-forced English text subtitle track extractable by FFmpeg, computing its exact 0-based `rel_sub_idx`.
    pub fn embedded_english_sub_source(&self, track: &MpvTrack) -> Option<AiSubSource> {
        if !self.ffmpeg_available || track.external || track.track_type != "sub" {
            return None;
        }
        if track.forced || is_forced_or_signs_title(track.title.as_deref()) {
            return None;
        }
        if normalize_lang(track.lang.as_deref().unwrap_or("")) != "en" {
            return None;
        }
        if !is_text_subtitle_codec(track.codec.as_deref()) {
            return None;
        }

        let mut rel_sub_idx = 0usize;
        for tr in &self.mpv_state.tracks {
            if tr.track_type != "sub" || tr.external {
                continue;
            }
            if tr.id == track.id {
                let label = track
                    .title
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| track.lang.as_deref().map(|l| l.to_uppercase()))
                    .unwrap_or_else(|| format!("Parça #{}", track.id));
                return Some(AiSubSource::Embedded {
                    mpv_sid: track.id,
                    ff_index: track.ff_index,
                    rel_sub_idx,
                    label,
                    codec: track.codec.clone(),
                });
            }
            rel_sub_idx += 1;
        }
        None
    }

    /// Opens the native zero-CMD Win32 subtitle file picker (`GetOpenFileNameW`) off-thread
    /// and imports the chosen subtitle into the active playback session.
    pub fn open_manual_subtitle_picker(&mut self, cx: &mut Context<Self>) {
        let owner_hwnd = self
            .gpui_hwnd
            .or_else(crate::player::discover_gpui_hwnd_on_current_thread)
            .unwrap_or(0);
        let Some(rx) = open_subtitle_file_dialog_async(owner_hwnd) else {
            self.show_feedback("Dosya seçici zaten açık", false, cx);
            return;
        };
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            if let Ok(Some(path)) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    app.import_manual_subtitle_path(path, cx);
                });
            }
        })
        .detach();
    }

    /// Handles external file drag-and-drop onto `#aether-app-root`, importing the first
    /// supported subtitle/archive file when playing.
    pub fn handle_external_paths_drop(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if paths.is_empty() {
            return;
        }
        if !matches!(self.route, Route::Player) && !self.has_active_playback_session() {
            return;
        }
        if let Some(sub_path) = paths.iter().find(|p| is_supported_subtitle_drop_path(p)) {
            self.import_manual_subtitle_path(sub_path.clone(), cx);
        } else {
            self.show_toast(
                "Desteklenen altyazı biçimleri: .srt, .vtt, .ass, .ssa, .sub, .zip, .gz",
                true,
                cx,
            );
        }
    }

    /// Imports a local subtitle file (`.srt/.vtt/.ass/.ssa/.sub/.zip/.gz`, <= 16 MiB) off-thread,
    /// saves a persistent WebVTT copy, attaches it cleanly into `libmpv`, and persists it as
    /// Priority 0 in `sub_prefs.json`.
    pub fn import_manual_subtitle_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.sub_search_gen = self.sub_search_gen.wrapping_add(1);
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        self.reset_ai_subtitle_state();

        let expected_play_gen = self.play_gen;
        let expected_sub_gen = self.sub_search_gen;
        let ep_key = self
            .current_sub_episode_key()
            .unwrap_or_else(|| format!("manual:{}", path.display()));
        let video_fps = (self.mpv_state.video_fps > 1.0).then_some(self.mpv_state.video_fps);
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("altyazi.srt")
            .to_string();
        let mpv = self.mpv.clone();
        let existing_sid = self.sub_managed_ext_sid;

        self.sub_status_msg = Some(format!("Yerel altyazı yükleniyor ({filename})..."));
        cx.notify();

        let filename_bg = filename.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<(
                    PathBuf,
                    Vec<SubtitleCue>,
                    &'static str,
                    usize,
                    bool,
                    Option<i64>,
                )> {
                    let meta = std::fs::metadata(&path)
                        .map_err(|e| anyhow::anyhow!("Altyazı dosyası okunamadı: {e}"))?;
                    if meta.len() > MAX_SUBTITLE_RAW_BYTES as u64 {
                        anyhow::bail!("Altyazı dosyası 16 MB sınırını aşıyor.");
                    }
                    let raw_bytes = std::fs::read(&path)
                        .map_err(|e| anyhow::anyhow!("Altyazı dosyası okunamadı: {e}"))?;
                    let (vtt_content, cues, cue_count, _span, looks_forced) =
                        validate_and_convert_subtitle_bytes_manual(&raw_bytes, video_fps)?;
                    let saved_vtt = save_manual_subtitle_vtt(&ep_key, &vtt_content)?;
                    let lang_code = detect_subtitle_language_from_cues(&cues);
                    let path_str = saved_vtt.to_string_lossy().to_string();
                    let track_title = format!("Yerel · {filename_bg}");
                    let new_sid = if mpv.state().window_open {
                        let sid = mpv.add_or_reload_subtitle(
                            &path_str,
                            existing_sid,
                            true,
                            Some(&track_title),
                            Some(lang_code),
                        )?;
                        let _ = mpv.set_sub_delay(0.0);
                        sid
                    } else {
                        existing_sid
                    };
                    Ok((saved_vtt, cues, lang_code, cue_count, looks_forced, new_sid))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen || app.sub_search_gen != expected_sub_gen {
                    return;
                }
                match res {
                    Ok(Ok((saved_vtt, cues, lang_code, cue_count, looks_forced, new_sid))) => {
                        let last_end = cues.last().map(|c| c.end_sec).unwrap_or(0.0);
                        app.set_managed_ext_sid(new_sid);
                        app.mpv_state.sub_delay = 0.0;
                        app.mpv_state.sub_visibility = true;
                        app.active_sub_raw_cues = cues;
                        app.active_sub_vtt_path = Some(saved_vtt.clone());
                        app.active_sub_lang = Some(lang_code.to_string());
                        app.active_sub_affine = (1.0, 0.0);
                        app.active_sub_is_manual = true;
                        app.active_sub_manual_label = Some(filename.clone());
                        app.active_sub_fingerprint = format!("manual:{}", saved_vtt.display());
                        app.sub_single_tr_vtt_path = if lang_code == "tr" {
                            Some(saved_vtt.clone())
                        } else {
                            None
                        };
                        app.sub_active_index = None;
                        app.sub_active_online_url = None;
                        app.sub_sync_point_a = None;
                        app.sub_anchor_sync_result = None;
                        app.sub_active_source_label = Some(format!("Yerel · {filename}"));
                        app.sub_status_msg = Some(if looks_forced {
                            format!("Yerel altyazı yüklendi · {filename} ({cue_count} satır · kısa/forced)")
                        } else {
                            format!("Yerel altyazı yüklendi · {filename} ({cue_count} satır)")
                        });
                        app.update_sub_diagnostics(None, last_end);
                        app.persist_current_sub_pref();
                        app.show_feedback(format!("Yerel altyazı yüklendi · {filename}"), false, cx);
                    }
                    Ok(Err(err)) => {
                        app.sub_status_msg = Some(format!("Yerel altyazı yüklenemedi: {err}"));
                        app.show_toast(format!("Altyazı içe aktarma hatası: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Altyazı içe aktarma görevi hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Clears the saved Priority-0 manual subtitle preference for the active episode and
    /// re-runs automatic subtitle selection when playing.
    pub fn clear_manual_subtitle_pref(&mut self, cx: &mut Context<Self>) {
        if let Some(ep_key) = self.current_sub_episode_key() {
            if self.sub_prefs.clear_manual(&ep_key) {
                self.persist_sub_prefs_async();
            }
        }
        self.active_sub_is_manual = false;
        self.active_sub_manual_label = None;
        self.remove_managed_ext_subtitle_track();
        self.active_sub_raw_cues.clear();
        self.active_sub_vtt_path = None;
        self.active_sub_lang = None;
        self.active_sub_affine = (1.0, 0.0);
        self.active_sub_fingerprint.clear();
        self.sub_sync_point_a = None;
        self.sub_fps_mismatch_hint = None;
        self.sub_duration_warning = None;
        self.sub_anchor_sync_result = None;
        self.sub_active_source_label = None;
        self.sub_status_msg = Some("Yerel altyazı tercihi kaldırıldı".to_string());
        self.show_feedback("Yerel altyazı tercihi temizlendi", false, cx);

        if self.has_active_playback_session() && self.config.auto_load_sub && !self.playing_trailer
        {
            if self.sub_candidates.is_empty() {
                self.search_and_auto_match_subtitles(true, cx);
            } else {
                self.run_auto_subtitle_selection(cx);
            }
        }
    }

    /// 1-click AI EN->TR translation directly from the currently loaded local/manual subtitle file.
    pub fn translate_active_manual_subtitle_with_ai(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.active_sub_vtt_path.clone() else {
            self.show_toast("Çevrilecek yerel altyazı dosyası bulunamadı", true, cx);
            return;
        };
        let label = self
            .active_sub_manual_label
            .clone()
            .or_else(|| {
                path.file_name()
                    .and_then(|n| n.to_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Yerel Dosya".to_string());
        self.start_ai_translate_source(AiSubSource::LocalFile { path, label }, self.config.dual_sub, cx);
    }

    /// Opens the native zero-CMD Win32 Save File dialog and exports the active subtitle
    /// (with current affine transform & `sub-delay` baked in) as clean UTF-8 `.srt` off-thread.
    pub fn export_active_subtitle_as_srt(&mut self, cx: &mut Context<Self>) {
        let cues_snapshot = self.active_sub_raw_cues.clone();
        let fallback_vtt = self.active_sub_vtt_path.clone();
        if cues_snapshot.is_empty() && fallback_vtt.is_none() {
            self.show_toast("Dışa aktarılacak harici/AI altyazı bulunamadı", true, cx);
            return;
        }
        let affine = self.active_sub_affine;
        let delay = self.mpv_state.sub_delay;
        let lang_suffix = self.active_sub_lang.as_deref().unwrap_or("tr");
        let raw_default = if let Some(meta) = self.now_playing_meta.as_ref() {
            if let Some(ep) = self.now_playing_episode.as_ref() {
                format!("{}_S{:02}E{:02}_{lang_suffix}.srt", meta.name, ep.season, ep.episode)
            } else {
                format!("{}_{lang_suffix}.srt", meta.name)
            }
        } else {
            format!("aether_subtitle_{lang_suffix}.srt")
        };
        let default_name = sanitize_srt_default_filename(&raw_default);
        let owner_hwnd = self
            .gpui_hwnd
            .or_else(crate::player::discover_gpui_hwnd_on_current_thread)
            .unwrap_or(0);
        let Some(rx) = save_srt_file_dialog_async(owner_hwnd, &default_name) else {
            self.show_feedback("Kayıt penceresi zaten açık", false, cx);
            return;
        };

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let Ok(Some(dest_path)) = rx.await else {
                return;
            };
            let write_res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<String> {
                    let base_cues = if !cues_snapshot.is_empty() {
                        cues_snapshot
                    } else if let Some(vtt_path) = fallback_vtt {
                        let txt = std::fs::read_to_string(&vtt_path)?;
                        parse_subtitle_cues(&txt)
                    } else {
                        Vec::new()
                    };
                    if base_cues.is_empty() {
                        anyhow::bail!("Dışa aktarılacak zamanlı altyazı satırı bulunamadı.");
                    }
                    let effective = apply_affine_sync(&base_cues, affine.0, affine.1 + delay);
                    let srt = cues_to_srt(&effective);
                    if let Some(parent) = dest_path.parent() {
                        if !parent.as_os_str().is_empty() {
                            std::fs::create_dir_all(parent)?;
                        }
                    }
                    let mut file = std::fs::File::create(&dest_path)?;
                    std::io::Write::write_all(&mut file, srt.as_bytes())?;
                    file.sync_all()?;
                    Ok(dest_path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("altyazi.srt")
                        .to_string())
                })
                .await;

            let _ = this.update(cx, |app, cx| match write_res {
                Ok(Ok(fname)) => {
                    app.show_feedback(format!("Altyazı dışa aktarıldı · {fname}"), false, cx);
                }
                Ok(Err(err)) => {
                    app.show_toast(format!("SRT dışa aktarma hatası: {err}"), true, cx);
                }
                Err(err) => {
                    app.show_toast(format!("SRT dışa aktarma görevi hatası: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    fn reload_transformed_cues_in_place(
        &mut self,
        transformed: Vec<SubtitleCue>,
        new_affine: (f64, f64),
        reset_delay: bool,
        feedback_msg: String,
        cx: &mut Context<Self>,
    ) {
        let ep_key = self
            .current_sub_episode_key()
            .unwrap_or_else(|| "active".to_string());
        let vtt_content = cues_to_vtt(&transformed);
        let mpv = self.mpv.clone();
        let existing_sid = self.sub_managed_ext_sid;
        let track_title = self
            .sub_active_source_label
            .clone()
            .unwrap_or_else(|| "Senkronlu Altyazı".to_string());
        let lang_iso = self
            .active_sub_lang
            .clone()
            .unwrap_or_else(|| "tr".to_string());
        let expected_play_gen = self.play_gen;

        self.active_sub_affine = new_affine;
        if reset_delay {
            self.mpv_state.sub_delay = 0.0;
        }
        self.persist_current_sub_pref();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<Option<i64>> {
                    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
                    for &b in ep_key.as_bytes() {
                        hash ^= u64::from(b);
                        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                    let sync_vtt = subtitle_cache_dir().join(format!("sync_{hash:016x}.vtt"));
                    let tmp_vtt = subtitle_cache_dir()
                        .join(format!("sync_{hash:016x}.{}.tmp", std::process::id()));
                    {
                        let mut f = std::fs::File::create(&tmp_vtt)?;
                        std::io::Write::write_all(&mut f, vtt_content.as_bytes())?;
                        f.sync_all()?;
                    }
                    if std::fs::rename(&tmp_vtt, &sync_vtt).is_err() {
                        let _ = std::fs::copy(&tmp_vtt, &sync_vtt);
                        let _ = std::fs::remove_file(&tmp_vtt);
                    }
                    let path_str = sync_vtt.to_string_lossy().to_string();
                    let new_sid = if mpv.state().window_open {
                        let sid = mpv.add_or_reload_subtitle(
                            &path_str,
                            existing_sid,
                            true,
                            Some(&track_title),
                            Some(&lang_iso),
                        )?;
                        if reset_delay {
                            let _ = mpv.set_sub_delay(0.0);
                        }
                        sid
                    } else {
                        existing_sid
                    };
                    Ok(new_sid)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen {
                    return;
                }
                match res {
                    Ok(Ok(new_sid)) => {
                        if new_sid.is_some() {
                            app.set_managed_ext_sid(new_sid);
                        }
                        app.show_feedback(feedback_msg, false, cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("Altyazı yeniden yüklenemedi: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Senkron görevi hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Rescales immutable `active_sub_raw_cues` from `from_fps` to `to_fps`, reloads `.vtt`
    /// in-place, resets `sub-delay` to `0.0`, and persists the affine ratio to `sub_prefs.json`.
    pub fn apply_sub_fps_convert(&mut self, from_fps: f64, to_fps: f64, cx: &mut Context<Self>) {
        if self.active_sub_raw_cues.is_empty() {
            self.show_toast(
                "FPS dönüşümü için önce harici, AI veya yerel altyazı yükleyin",
                true,
                cx,
            );
            return;
        }
        if !from_fps.is_finite() || !to_fps.is_finite() || from_fps <= 1.0 || to_fps <= 1.0 {
            self.show_toast("Geçersiz FPS değeri", true, cx);
            return;
        }
        let transformed = rescale_cues_fps(&self.active_sub_raw_cues, from_fps, to_fps);
        let ratio = (from_fps / to_fps).clamp(0.85, 1.18);
        self.sub_fps_mismatch_hint = None;
        self.sub_sync_point_a = None;
        self.reload_transformed_cues_in_place(
            transformed,
            (ratio, 0.0),
            true,
            format!("FPS dönüştürüldü · {from_fps:.3} -> {to_fps:.3}"),
            cx,
        );
    }

    /// 1-click "Bu satır şimdi söyleniyor" visual cue snap (`sub_delay = time_pos - cue_start`).
    pub fn snap_sub_to_cue_now(&mut self, cue_start_sec: f64, cx: &mut Context<Self>) {
        let delay = (self.mpv_state.time_pos - cue_start_sec)
            .clamp(-SUB_DELAY_MAX_SECS, SUB_DELAY_MAX_SECS);
        let _ = self.mpv.set_sub_delay(delay);
        self.mpv_state.sub_delay = delay;
        self.persist_current_sub_pref();
        self.show_feedback(format!("Satıra senkronlandı · {:+.2} sn", delay), false, cx);
    }

    /// Marks 2-point affine sync anchor A `(cue_start_sec, current_video_time_pos)`.
    pub fn mark_sub_sync_point_a(&mut self, cue_start_sec: f64, cx: &mut Context<Self>) {
        let t_vid = self.mpv_state.time_pos.max(0.0);
        self.sub_sync_point_a = Some((cue_start_sec.max(0.0), t_vid));
        self.show_feedback(
            format!("Nokta A işaretlendi ({:.1} sn -> {:.1} sn)", cue_start_sec, t_vid),
            false,
            cx,
        );
    }

    /// Completes 2-point affine sync using anchor A + anchor B `(cue_start_sec, time_pos)`,
    /// recomputing affine `(a, b)` cleanly on immutable `active_sub_raw_cues` and persisting it.
    pub fn apply_sub_sync_point_b(&mut self, cue_start_sec: f64, cx: &mut Context<Self>) {
        let Some((t_sub1, t_vid1)) = self.sub_sync_point_a else {
            self.show_toast("Önce Nokta A işaretleyin", true, cx);
            return;
        };
        if self.active_sub_raw_cues.is_empty() {
            self.show_toast(
                "2-Nokta senkron için önce harici, AI veya yerel altyazı yükleyin",
                true,
                cx,
            );
            return;
        }
        let t_vid2 = self.mpv_state.time_pos.max(0.0);
        let t_sub2 = cue_start_sec.max(0.0);
        match compute_two_point_affine(t_sub1, t_vid1, t_sub2, t_vid2) {
            Ok((a2, b2)) => {
                // Compose cleanly with any existing affine transform so raw_cues stays immutable
                let (a1, b1) = self.active_sub_affine;
                let a_total = (a2 * a1).clamp(0.85, 1.18);
                let b_total = a2 * b1 + b2;
                let transformed = apply_affine_sync(&self.active_sub_raw_cues, a_total, b_total);
                self.sub_sync_point_a = None;
                self.sub_fps_mismatch_hint = None;
                self.reload_transformed_cues_in_place(
                    transformed,
                    (a_total, b_total),
                    true,
                    format!(
                        "2-Nokta senkron uygulandı ({:.4}x, {:+.2} sn)",
                        a_total, b_total
                    ),
                    cx,
                );
            }
            Err(err) => {
                self.show_toast(format!("2-Nokta senkron hesaplanamadı: {err}"), true, cx);
            }
        }
    }

    pub fn clear_sub_sync_points(&mut self, cx: &mut Context<Self>) {
        self.sub_sync_point_a = None;
        cx.notify();
    }

    /// Resets delay (`0.0s`), 2-point markers, anchor results, and affine transform back to raw cues.
    pub fn reset_sub_sync_all(&mut self, cx: &mut Context<Self>) {
        self.sub_sync_point_a = None;
        self.sub_anchor_sync_result = None;
        let _ = self.mpv.set_sub_delay(0.0);
        self.mpv_state.sub_delay = 0.0;
        let had_affine = (self.active_sub_affine.0 - 1.0).abs() > 1e-5
            || self.active_sub_affine.1.abs() > 1e-3;
        self.active_sub_affine = (1.0, 0.0);
        self.persist_current_sub_pref();

        if had_affine && !self.active_sub_raw_cues.is_empty() {
            let raw_clone = self.active_sub_raw_cues.clone();
            self.reload_transformed_cues_in_place(
                raw_clone,
                (1.0, 0.0),
                true,
                "Tüm altyazı senkron ayarları sıfırlandı".to_string(),
                cx,
            );
        } else {
            self.show_feedback("Tüm altyazı senkron ayarları sıfırlandı", false, cx);
        }
    }

    /// Runs pure-Rust speech-anchor cross-correlation against an embedded MKV/MP4 text subtitle
    /// track (extracted in dual windows via FFmpeg) to compute automatic offset + FPS drift.
    pub fn run_embedded_anchor_auto_sync(&mut self, cx: &mut Context<Self>) {
        if self.sub_anchor_sync_busy {
            return;
        }
        if self.active_sub_raw_cues.is_empty() {
            self.show_toast(
                "Otomatik hizalama için önce harici, AI veya yerel altyazı yükleyin",
                true,
                cx,
            );
            return;
        }
        if !self.ffmpeg_available && discover_ffmpeg_path().is_none() {
            self.sub_status_msg = Some("FFmpeg otomatik hazırlanıyor...".to_string());
            self.show_toast("FFmpeg otomatik hazırlanıyor...", false, cx);
            self.trigger_ffmpeg_auto_bootstrap_if_needed(cx);
            return;
        }
        if !self.ffmpeg_available {
            self.ffmpeg_available = true;
        }
        let Some(media_url) = self
            .mpv
            .state()
            .active_url
            .or_else(|| self.mpv_state.active_url.clone())
        else {
            self.show_toast("Aktif medya adresi bulunamadı", true, cx);
            return;
        };

        // Pick best embedded non-forced text subtitle track as timing anchor (prefer EN, else any text track)
        let mut rel_sub_idx = 0usize;
        let mut chosen_rel: Option<usize> = None;
        let mut fallback_rel: Option<usize> = None;
        for tr in &self.mpv_state.tracks {
            if tr.track_type != "sub" || tr.external {
                continue;
            }
            let cur_rel = rel_sub_idx;
            rel_sub_idx += 1;
            if tr.forced
                || is_forced_or_signs_title(tr.title.as_deref())
                || !is_text_subtitle_codec(tr.codec.as_deref())
            {
                continue;
            }
            if normalize_lang(tr.lang.as_deref().unwrap_or("")) == "en" {
                chosen_rel = Some(cur_rel);
                break;
            }
            if fallback_rel.is_none() {
                fallback_rel = Some(cur_rel);
            }
        }
        let Some(stream_idx) = chosen_rel.or(fallback_rel) else {
            self.show_toast(
                "Videoda referans alınabilecek gömülü metin altyazı parçası yok",
                true,
                cx,
            );
            return;
        };

        self.sub_anchor_gen = self.sub_anchor_gen.wrapping_add(1);
        let gen = self.sub_anchor_gen;
        let expected_play_gen = self.play_gen;
        self.sub_anchor_sync_busy = true;
        self.sub_anchor_sync_result = None;
        let target_cues = self.active_sub_raw_cues.clone();
        let duration_sec = self.mpv_state.duration;
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let ref_cues =
                        extract_embedded_subtitle_windows(&media_url, stream_idx, duration_sec)
                            .await?;
                    let alignment = compute_anchor_alignment(&ref_cues, &target_cues);
                    Ok::<Option<AnchorSyncResult>, AiSubtitleError>(alignment)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen || app.sub_anchor_gen != gen {
                    return;
                }
                app.sub_anchor_sync_busy = false;
                match res {
                    Ok(Ok(Some(alignment))) => {
                        let conf = alignment.confidence_pct;
                        let off = alignment.offset_b;
                        app.sub_anchor_sync_result = Some(alignment);
                        app.show_feedback(
                            format!("Otomatik hizalama hazır (%{conf} güven · {off:+.2} sn)"),
                            false,
                            cx,
                        );
                    }
                    Ok(Ok(None)) => {
                        app.sub_anchor_sync_result = None;
                        app.show_toast(
                            "Gömülü referans parçasıyla güvenilir eşleşme bulunamadı",
                            true,
                            cx,
                        );
                    }
                    Ok(Err(err)) => {
                        app.show_toast(err.user_message_tr(), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Hizalama görevi hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Applies the computed `sub_anchor_sync_result` onto immutable `active_sub_raw_cues`,
    /// reloads `.vtt`, resets `sub-delay = 0.0`, and persists the affine sync.
    pub fn apply_anchor_sync_result(&mut self, cx: &mut Context<Self>) {
        let Some(res) = self.sub_anchor_sync_result.clone() else {
            return;
        };
        if self.active_sub_raw_cues.is_empty() {
            return;
        }
        let transformed = apply_affine_sync(&self.active_sub_raw_cues, res.affine_a, res.offset_b);
        self.sub_fps_mismatch_hint = None;
        self.sub_sync_point_a = None;
        self.reload_transformed_cues_in_place(
            transformed,
            (res.affine_a, res.offset_b),
            true,
            format!(
                "Otomatik senkron uygulandı (%{}, {:+.2} sn)",
                res.confidence_pct, res.offset_b
            ),
            cx,
        );
    }

    /// Returns up to 5 cues around the active playback cursor (`time_pos - sub_delay`)
    /// for the visual cue-snap & 2-point affine sync studio.
    pub fn nearby_active_sub_cues(&self) -> Vec<(usize, SubtitleCue)> {
        let target_t = (self.mpv_state.time_pos - self.mpv_state.sub_delay).max(0.0);
        select_nearby_cues(&self.active_sub_raw_cues, target_t, self.active_sub_affine)
    }

    fn clean_demo_local_ai_status(preset: LocalAiModelPreset) -> LocalAiInstallStatus {
        LocalAiInstallStatus {
            runtime_installed: false,
            model_installed: false,
            installed_presets: Vec::new(),
            active_preset: preset,
            active_model_path: None,
            server_running: false,
            endpoint: BUILTIN_LOCAL_AI_ENDPOINT.to_string(),
        }
    }

    fn refresh_local_ai_status_async(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.local_ai_status = Self::clean_demo_local_ai_status(self.config.ai_sub_local_preset);
            return;
        }
        self.local_ai_status_gen = self.local_ai_status_gen.wrapping_add(1);
        let gen = self.local_ai_status_gen;
        let preset = self.config.ai_sub_local_preset;
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || inspect_local_ai_status(preset))
                .await;
            if let Ok(status) = res {
                let _ = this.update(cx, |app, cx| {
                    if app.local_ai_status_gen == gen && app.config.ai_sub_local_preset == preset {
                        app.local_ai_status = status;
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub fn refresh_local_ai_status(&mut self, cx: &mut Context<Self>) {
        self.refresh_local_ai_status_async(cx);
        cx.notify();
    }

    pub fn set_local_ai_preset(&mut self, preset: LocalAiModelPreset, cx: &mut Context<Self>) {
        if self.config.ai_sub_local_preset == preset {
            self.refresh_local_ai_status(cx);
            return;
        }
        self.config.ai_sub_local_preset = preset;
        stop_builtin_local_ai();
        self.persist_config_async();
        self.ai_test_status = None;
        self.local_ai_install_error = None;
        self.refresh_local_ai_status(cx);
    }

    pub fn start_local_ai_install(&mut self, cx: &mut Context<Self>) {
        if self.local_ai_installing {
            return;
        }
        if let Some(prev) = self.local_ai_install_cancel.take() {
            prev.store(true, Ordering::Relaxed);
        }
        self.local_ai_install_gen = self.local_ai_install_gen.wrapping_add(1);
        let install_gen = self.local_ai_install_gen;
        let preset = self.config.ai_sub_local_preset;
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = cancel.clone();
        let cancel_check = cancel.clone();

        self.local_ai_installing = true;
        self.local_ai_install_error = None;
        self.local_ai_install_cancel = Some(cancel);
        self.local_ai_install_progress = Some(LocalAiDownloadProgress {
            stage: format!("{} indiriliyor...", preset.short_label_tr()),
            downloaded_bytes: 0,
            total_bytes: preset.approx_size_mb().saturating_mul(1024 * 1024),
            speed_mbps: 0.0,
            pct: 0.0,
        });
        cx.notify();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<LocalAiDownloadProgress>();
        let worker_handle = crate::tokio_handle().spawn(async move {
            install_builtin_local_ai(preset, cancel_worker, move |prog| {
                let _ = tx.send(prog);
            })
            .await
        });

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let mut last_ui_push = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
            let mut last_stage = String::new();

            while let Some(prog) = rx.recv().await {
                let now = Instant::now();
                let stage_changed = prog.stage != last_stage;
                let near_done = prog.pct >= 99.5;
                if !stage_changed
                    && !near_done
                    && now.duration_since(last_ui_push) < Duration::from_millis(200)
                {
                    continue;
                }
                last_ui_push = now;
                last_stage = prog.stage.clone();

                let keep_going = this
                    .update(cx, |app, cx| {
                        if app.local_ai_install_gen != install_gen || !app.local_ai_installing {
                            return false;
                        }
                        app.local_ai_install_progress = Some(prog);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }

            let worker_res = worker_handle.await;
            let _ = this.update(cx, |app, cx| {
                if app.local_ai_install_gen != install_gen {
                    return;
                }
                app.local_ai_installing = false;
                app.local_ai_install_cancel = None;
                app.local_ai_install_progress = None;
                app.refresh_local_ai_status_async(cx);

                match worker_res {
                    Ok(Ok(_model_path)) => {
                        app.local_ai_install_error = None;
                        app.ai_sub_needs_setup = false;
                        app.show_toast(
                            format!("Ücretsiz Yerel AI kuruldu ({})", preset.short_label_tr()),
                            false,
                            cx,
                        );
                    }
                    Ok(Err(err)) => {
                        if cancel_check.load(Ordering::Relaxed) {
                            app.local_ai_install_error = None;
                            app.show_toast("Yerel AI kurulumu iptal edildi", false, cx);
                        } else {
                            let msg = format!("Yerel AI kurulumu başarısız: {err}");
                            app.local_ai_install_error = Some(msg.clone());
                            app.show_toast(msg, true, cx);
                        }
                    }
                    Err(err) => {
                        let msg = format!("Yerel AI kurulum görevi hatası: {err}");
                        app.local_ai_install_error = Some(msg.clone());
                        app.show_toast(msg, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn cancel_local_ai_install(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.local_ai_install_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.local_ai_install_gen = self.local_ai_install_gen.wrapping_add(1);
        self.local_ai_installing = false;
        self.local_ai_install_progress = None;
        self.local_ai_install_error = None;
        self.refresh_local_ai_status_async(cx);
        self.show_toast("Yerel AI kurulumu iptal edildi", false, cx);
    }

    pub fn toggle_ai_advanced_panel(&mut self, cx: &mut Context<Self>) {
        self.ai_advanced_expanded = !self.ai_advanced_expanded;
        cx.notify();
    }

    pub fn ai_active_engine_summary_tr(&self) -> String {
        let ai = &self.config.ai_sub;
        match ai.provider {
            AiSubtitleProvider::FreeCloud => "Ücretsiz Bulut (Reverso Nöral · Hazır)".to_string(),
            AiSubtitleProvider::GoogleTranslate => {
                "Google Translate (İndirmesiz · Hazır)".to_string()
            }
            AiSubtitleProvider::BuiltinLocal => {
                if self.local_ai_status.ready() {
                    format!(
                        "Ücretsiz Yerel AI ({} · Hazır)",
                        self.local_ai_status.active_preset.short_label_tr()
                    )
                } else {
                    "Ücretsiz Yerel AI (Kuruluma Hazır)".to_string()
                }
            }
            AiSubtitleProvider::Auto => {
                if !ai.api_key.trim().is_empty() {
                    "Otomatik (Özel API Anahtarı)".to_string()
                } else {
                    "Otomatik · Ücretsiz Bulut (Reverso Nöral · Hazır)".to_string()
                }
            }
            AiSubtitleProvider::Ollama => {
                let model = ai.model.trim();
                if model.is_empty() {
                    "Ollama".to_string()
                } else {
                    format!("Ollama · {model}")
                }
            }
            AiSubtitleProvider::Gemini => {
                let model = ai.model.trim();
                if model.is_empty() {
                    "Gemini".to_string()
                } else {
                    format!("Gemini · {model}")
                }
            }
            AiSubtitleProvider::Groq => {
                let model = ai.model.trim();
                if model.is_empty() {
                    "Groq".to_string()
                } else {
                    format!("Groq · {model}")
                }
            }
            AiSubtitleProvider::OpenRouter => {
                let model = ai.model.trim();
                if model.is_empty() {
                    "OpenRouter".to_string()
                } else {
                    format!("OpenRouter · {model}")
                }
            }
            AiSubtitleProvider::OpenAiCompatible => {
                let model = ai.model.trim();
                if model.is_empty() {
                    "OpenAI Uyumlu".to_string()
                } else {
                    format!("OpenAI Uyumlu · {model}")
                }
            }
        }
    }

    pub fn ai_subtitle_engine_badge(&self) -> String {
        match self.config.ai_sub.provider {
            AiSubtitleProvider::Auto
            | AiSubtitleProvider::FreeCloud
            | AiSubtitleProvider::GoogleTranslate
            | AiSubtitleProvider::BuiltinLocal => self.ai_active_engine_summary_tr(),
            _ => self.config.ai_sub.effective_provider_badge(),
        }
    }

    pub fn search_and_auto_match_subtitles(&mut self, auto_apply: bool, cx: &mut Context<Self>) {
        self.search_subtitles_internal(auto_apply, false, cx);
    }

    /// 1-click forced internet subtitle rescan (`bypass_cache: true`), clearing local subtitle blacklists.
    pub fn force_rescan_subtitles_from_internet(&mut self, cx: &mut Context<Self>) {
        self.sub_blacklisted_urls.clear();
        self.sub_blacklisted_sids.clear();
        self.pending_prefetched_tr_vtt = None;
        self.reset_ai_subtitle_state();
        self.search_subtitles_internal(true, true, cx);
    }

    /// 1-click recovery: rejects the currently active subtitle (online URL or embedded SID)
    /// and tries the next non-forced Turkish track/candidate (falling back to AI if none left).
    pub fn reject_current_and_try_next_turkish(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self.sub_active_online_url.take() {
            self.sub_blacklisted_urls.insert(url);
        } else if let Some(idx) = self.sub_active_index {
            if let Some(cand) = self.sub_candidates.get(idx) {
                self.sub_blacklisted_urls.insert(cand.url.clone());
            }
        } else if let Some(sid) = self.mpv_state.active_sid {
            let is_embedded = self
                .mpv_state
                .tracks
                .iter()
                .any(|t| t.track_type == "sub" && t.id == sid && !t.external);
            if is_embedded {
                self.sub_blacklisted_sids.insert(sid);
            }
        }
        self.sub_active_index = None;
        self.sub_active_source_label = None;
        self.pending_prefetched_tr_vtt = None;
        self.reset_ai_subtitle_state();

        if self.sub_candidates.is_empty() && !self.sub_loading {
            self.search_subtitles_internal(true, false, cx);
            return;
        }
        self.run_turkish_auto_selection_chain(true, cx);
    }

    /// 1-click AI translation action: translates the best available English subtitle into Turkish
    /// anytime (even if a Turkish subtitle is currently active!), using the ordered EN fallback chain.
    pub fn translate_best_english_with_ai(&mut self, cx: &mut Context<Self>) {
        let sources = self.ordered_english_ai_sources();
        if !sources.is_empty() {
            self.start_ai_translate_fallback_chain(sources, self.config.dual_sub, cx);
            return;
        }
        if let Some(fallback) = best_english_subtitle_source_in(
            &self.sub_candidates,
            &self.mpv_state.tracks,
            self.ffmpeg_available,
        ) {
            self.start_ai_translate_fallback_chain(vec![fallback], self.config.dual_sub, cx);
        } else if !self.ffmpeg_available
            && self.has_embedded_english_text_sub_track()
            && discover_ffmpeg_path().is_none()
        {
            self.sub_status_msg = Some("FFmpeg otomatik hazırlanıyor...".to_string());
            self.show_toast("FFmpeg otomatik hazırlanıyor...", false, cx);
            self.trigger_ffmpeg_auto_bootstrap_if_needed(cx);
        } else {
            self.sub_status_msg = Some("Çevrilecek İngilizce altyazı bulunamadı".to_string());
            self.show_toast("Çevrilecek İngilizce altyazı bulunamadı", true, cx);
        }
    }

    fn search_subtitles_internal(
        &mut self,
        auto_apply: bool,
        bypass_cache: bool,
        cx: &mut Context<Self>,
    ) {
        let Some((ctx, title_hint)) = self.current_video_match_context() else {
            self.show_toast("Altyazı aramak için önce bir içerik seçin", true, cx);
            return;
        };

        self.sub_search_gen = self.sub_search_gen.wrapping_add(1);
        let expected_play_gen = self.play_gen;
        let expected_sub_gen = self.sub_search_gen;
        let addons = self.session.subtitle_addons();
        let pref_lang = self.config.preferred_lang;
        let video_fps = (self.mpv_state.video_fps > 1.0).then_some(self.mpv_state.video_fps);
        let opts = SubtitleSearchOptions {
            preferred_lang: pref_lang,
            video_fps,
            title_hint: Some(title_hint),
            bypass_cache,
        };
        let http = self.client.http().clone();

        self.sub_loading = true;
        self.sub_pending_auto_apply = false;
        self.sub_status_msg = Some(if bypass_cache {
            "İnternetten tüm altyazı kaynakları yeniden taranıyor...".to_string()
        } else {
            "Altyazı kaynakları taranıyor (OpenSubtitles, SubtitleDB, YIFY, Gestdown)...".to_string()
        });
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    search_subtitles_with_context(&http, &ctx, &addons, &opts).await
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen || app.sub_search_gen != expected_sub_gen {
                    return;
                }
                app.sub_loading = false;
                let Ok(candidates) = res else {
                    app.sub_status_msg = Some("Altyazı araması tamamlanamadı".to_string());
                    cx.notify();
                    return;
                };
                let count = candidates.len();
                app.sub_candidates = candidates;
                app.sub_status_msg = Some(format!("{count} altyazı sürümü sıralandı"));

                if auto_apply {
                    if app.mpv_state.first_frame_ready {
                        app.sub_pending_auto_apply = false;
                        app.run_auto_subtitle_selection(cx);
                    } else {
                        // Gate auto-apply on `FILE_LOADED` / `first_frame_ready` so live MKV tracks & video_fps are ready!
                        app.sub_pending_auto_apply = true;
                        cx.notify();
                    }
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run_auto_subtitle_selection(&mut self, cx: &mut Context<Self>) {
        // Priority 0: Restore user's persisted manual subtitle + saved delay/affine if present!
        if let Some(ep_key) = self.current_sub_episode_key() {
            if let Some(pref) = self.sub_prefs.get(&ep_key).cloned() {
                if let Some(manual_path_str) = pref.manual_vtt_path.clone() {
                    let manual_path = PathBuf::from(&manual_path_str);
                    if manual_path.is_file() {
                        let expected_play_gen = self.play_gen;
                        let expected_sub_gen = self.sub_search_gen;
                        let mpv = self.mpv.clone();
                        let existing_sid = self.sub_managed_ext_sid;
                        let label = pref
                            .manual_label
                            .clone()
                            .or_else(|| {
                                manual_path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .map(str::to_string)
                            })
                            .unwrap_or_else(|| "Yerel Dosya".to_string());
                        let affine_a = pref.affine_a;
                        let affine_b = pref.affine_b;
                        let saved_delay = pref.sub_delay;
                        let ep_key_clone = ep_key.clone();

                        let label_bg = label.clone();
                        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                            let res = crate::tokio_handle()
                                .spawn_blocking(move || -> anyhow::Result<(
                                    Vec<SubtitleCue>,
                                    &'static str,
                                    Option<i64>,
                                )> {
                                    let txt = std::fs::read_to_string(&manual_path)?;
                                    let raw_cues = parse_subtitle_cues(&txt);
                                    if raw_cues.is_empty() {
                                        anyhow::bail!("Kayıtlı yerel altyazı boş.");
                                    }
                                    let lang_code = detect_subtitle_language_from_cues(&raw_cues);
                                    let has_affine = (affine_a - 1.0).abs() > 1e-5
                                        || affine_b.abs() > 1e-3;
                                    let load_path = if has_affine {
                                        let transformed =
                                            apply_affine_sync(&raw_cues, affine_a, affine_b);
                                        let vtt = cues_to_vtt(&transformed);
                                        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                                        for &b in ep_key_clone.as_bytes() {
                                            h ^= u64::from(b);
                                            h = h.wrapping_mul(0x0000_0100_0000_01b3);
                                        }
                                        let dst = subtitle_cache_dir()
                                            .join(format!("sync_{h:016x}.vtt"));
                                        let _ = std::fs::write(&dst, vtt.as_bytes());
                                        dst
                                    } else {
                                        manual_path.clone()
                                    };
                                    let path_str = load_path.to_string_lossy().to_string();
                                    let track_title = format!("Yerel · {label_bg}");
                                    let new_sid = if mpv.state().window_open {
                                        let sid = mpv.add_or_reload_subtitle(
                                            &path_str,
                                            existing_sid,
                                            true,
                                            Some(&track_title),
                                            Some(lang_code),
                                        )?;
                                        if saved_delay.abs() > 0.001 {
                                            let _ = mpv.set_sub_delay(saved_delay);
                                        }
                                        sid
                                    } else {
                                        existing_sid
                                    };
                                    Ok((raw_cues, lang_code, new_sid))
                                })
                                .await;

                            let _ = this.update(cx, |app, cx| {
                                if app.play_gen != expected_play_gen
                                    || app.sub_search_gen != expected_sub_gen
                                {
                                    return;
                                }
                                if let Ok(Ok((raw_cues, lang_code, new_sid))) = res {
                                    let last_end =
                                        raw_cues.last().map(|c| c.end_sec).unwrap_or(0.0);
                                    app.set_managed_ext_sid(new_sid);
                                    app.mpv_state.sub_delay = saved_delay;
                                    app.mpv_state.sub_visibility = true;
                                    app.active_sub_raw_cues = raw_cues;
                                    app.active_sub_vtt_path = Some(PathBuf::from(&manual_path_str));
                                    app.active_sub_lang = Some(lang_code.to_string());
                                    app.active_sub_affine = (affine_a, affine_b);
                                    app.active_sub_is_manual = true;
                                    app.active_sub_manual_label = Some(label.clone());
                                    app.active_sub_fingerprint =
                                        format!("manual:{manual_path_str}");
                                    app.sub_active_index = None;
                                    app.sub_active_online_url = None;
                                    app.sub_active_source_label = Some(format!("Yerel · {label}"));
                                    app.sub_status_msg =
                                        Some(format!("Kayıtlı yerel altyazı yüklendi · {label}"));
                                    app.update_sub_diagnostics(None, last_end);
                                    app.show_feedback(
                                        format!("Yerel altyazı geri yüklendi · {label}"),
                                        false,
                                        cx,
                                    );
                                } else {
                                    match app.config.preferred_lang {
                                        PreferredLang::Tr => {
                                            app.run_turkish_auto_selection_chain(false, cx)
                                        }
                                        PreferredLang::En => {
                                            app.run_english_auto_selection_chain(cx)
                                        }
                                    }
                                }
                            });
                        })
                        .detach();
                        return;
                    }
                }
            }
        }

        // Rescore candidates with live container/video FPS once FILE_LOADED / first_frame_ready has populated video_fps
        if self.mpv_state.video_fps > 1.0 && !self.sub_candidates.is_empty() {
            if let Some((vctx, _)) = self.current_video_match_context() {
                rescore_subtitles_for_fps(
                    &mut self.sub_candidates,
                    &vctx,
                    self.config.preferred_lang,
                    self.mpv_state.video_fps,
                );
            }
        }

        match self.config.preferred_lang {
            PreferredLang::Tr => self.run_turkish_auto_selection_chain(false, cx),
            PreferredLang::En => self.run_english_auto_selection_chain(cx),
        }
    }

    fn select_embedded_track_as_active(
        &mut self,
        tr: &MpvTrack,
        lang_label: &str,
        cx: &mut Context<Self>,
    ) {
        let track_name = tr
            .title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| tr.lang.as_deref().map(str::to_uppercase))
            .unwrap_or_else(|| format!("Parça #{}", tr.id));
        let _ = self.mpv.select_subtitle(Some(tr.id));
        self.mpv_state.active_sid = Some(tr.id);
        self.mpv_state.sub_visibility = true;
        self.sub_active_index = None;
        self.sub_active_online_url = None;
        self.sub_active_source_label = Some(format!("Gömülü MKV · {track_name}"));
        self.sub_status_msg = Some(format!("Aktif: Gömülü {lang_label} ({track_name})"));
        self.show_feedback(format!("Gömülü {lang_label} altyazı seçildi"), false, cx);
    }

    fn run_turkish_auto_selection_chain(&mut self, user_rejected: bool, cx: &mut Context<Self>) {
        // Priority 1: Embedded non-forced MKV Turkish track (never overwrite with online/EN subs!)
        if let Some(tr_track) = find_embedded_non_forced_sub_track(
            &self.mpv_state.tracks,
            "tr",
            &self.sub_blacklisted_sids,
        )
        .cloned()
        {
            self.pending_prefetched_tr_vtt = None;
            self.select_embedded_track_as_active(&tr_track, "Türkçe", cx);
            return;
        }

        // Fast-path: Zero-lag prefetched validated Turkish .vtt from Next-Episode Prefetcher
        if !user_rejected {
            if let Some((cand, validated)) = self.pending_prefetched_tr_vtt.take() {
                if !self.sub_blacklisted_urls.contains(&cand.url)
                    && !validated.looks_forced
                    && validated.vtt_path.is_file()
                {
                    let expected_play_gen = self.play_gen;
                    let expected_sub_gen = self.sub_search_gen;
                    let mpv = self.mpv.clone();
                    let existing_sid = self.sub_managed_ext_sid;
                    let vtt_path_buf = validated.vtt_path.clone();
                    let last_end_sec = validated.last_cue_end_sec;
                    let path_str = vtt_path_buf.to_string_lossy().to_string();
                    let track_title = format!("Türkçe · {}", cand.source);
                    let cand_idx = self
                        .sub_candidates
                        .iter()
                        .position(|c| c.url == cand.url);
                    let saved_delay = self
                        .current_sub_episode_key()
                        .and_then(|k| self.sub_prefs.get(&k))
                        .map(|p| p.sub_delay)
                        .unwrap_or(0.0);

                    cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let sid_res = crate::tokio_handle()
                            .spawn_blocking(move || -> anyhow::Result<(Option<i64>, Vec<SubtitleCue>)> {
                                let raw_cues = std::fs::read_to_string(&vtt_path_buf)
                                    .map(|s| parse_subtitle_cues(&s))
                                    .unwrap_or_default();
                                let new_sid = if mpv.state().window_open {
                                    let sid = mpv.add_or_reload_subtitle(
                                        &path_str,
                                        existing_sid,
                                        true,
                                        Some(&track_title),
                                        Some("tr"),
                                    )?;
                                    if saved_delay.abs() > 0.001 {
                                        let _ = mpv.set_sub_delay(saved_delay);
                                    }
                                    sid
                                } else {
                                    existing_sid
                                };
                                Ok((new_sid, raw_cues))
                            })
                            .await;
                        let _ = this.update(cx, |app, cx| {
                            if app.play_gen != expected_play_gen
                                || app.sub_search_gen != expected_sub_gen
                            {
                                return;
                            }
                            if let Ok(Ok((new_sid, raw_cues))) = sid_res {
                                if new_sid.is_some() {
                                    app.set_managed_ext_sid(new_sid);
                                }
                                app.mpv_state.sub_delay = saved_delay;
                                app.active_sub_raw_cues = raw_cues;
                                app.active_sub_vtt_path = Some(validated.vtt_path.clone());
                                app.active_sub_lang = Some("tr".to_string());
                                app.active_sub_affine = (1.0, 0.0);
                                app.active_sub_is_manual = false;
                                app.active_sub_fingerprint = format!("online:{}", cand.url);
                                app.sub_single_tr_vtt_path = Some(validated.vtt_path.clone());
                                app.sub_active_index = cand_idx;
                                app.sub_active_online_url = Some(cand.url.clone());
                                app.sub_active_source_label = Some(format!(
                                    "{} · TR ({}%)",
                                    cand.source, cand.match_score
                                ));
                                app.sub_status_msg = Some(format!(
                                    "Aktif: TR · {} ({}%)",
                                    cand.source, cand.match_score
                                ));
                                app.update_sub_diagnostics(cand.fps_milli(), last_end_sec);
                                app.show_feedback("Altyazı hazır · TR", false, cx);
                            } else {
                                app.run_turkish_auto_selection_chain(false, cx);
                            }
                        });
                    })
                    .detach();
                    return;
                }
            }
        }

        // Priority 2: Up to 6 top non-forced, non-blacklisted online Turkish candidates (`score >= 25`)
        let tr_candidates: Vec<(usize, SubtitleCandidate)> = self
            .sub_candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.lang_code == "tr"
                    && !c.is_forced
                    && c.match_score >= 25
                    && !is_fake_error_subtitle_url(&c.url)
                    && !self.sub_blacklisted_urls.contains(&c.url)
            })
            .take(6)
            .map(|(i, c)| (i, c.clone()))
            .collect();

        if !tr_candidates.is_empty() {
            self.try_validate_and_attach_online_chain(tr_candidates, true, user_rejected, cx);
            return;
        }

        if user_rejected {
            self.sub_status_msg = Some(
                "Başka uygun Türkçe altyazı kalmadı — AI Çeviri deneyebilirsiniz".to_string(),
            );
            self.show_feedback(
                "Başka Türkçe altyazı kalmadı · AI Çeviri deneyebilirsiniz",
                false,
                cx,
            );
            return;
        }

        // Priority 3 (Auto-AI EN->TR) -> Priority 4 (Best validated EN)
        self.run_auto_subtitle_english_or_ai_fallback(cx);
    }

    fn run_english_auto_selection_chain(&mut self, cx: &mut Context<Self>) {
        if let Some(en_track) = find_embedded_non_forced_sub_track(
            &self.mpv_state.tracks,
            "en",
            &self.sub_blacklisted_sids,
        )
        .cloned()
        {
            self.select_embedded_track_as_active(&en_track, "İngilizce", cx);
            return;
        }

        let en_candidates: Vec<(usize, SubtitleCandidate)> = self
            .sub_candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.lang_code == "en"
                    && !c.is_forced
                    && c.match_score >= 25
                    && !is_fake_error_subtitle_url(&c.url)
                    && !self.sub_blacklisted_urls.contains(&c.url)
            })
            .take(6)
            .map(|(i, c)| (i, c.clone()))
            .collect();

        if !en_candidates.is_empty() {
            self.try_validate_and_attach_online_chain(en_candidates, false, false, cx);
        } else {
            cx.notify();
        }
    }

    fn run_auto_subtitle_english_or_ai_fallback(&mut self, cx: &mut Context<Self>) {
        // Priority 3: Auto-AI EN->TR fallback chain when TR is missing
        if self.config.auto_translate_sub && self.ai_ready_for_auto() {
            let sources = self.ordered_english_ai_sources();
            if !sources.is_empty() {
                self.start_ai_translate_fallback_chain(sources, self.config.dual_sub, cx);
                return;
            }
        }

        // Priority 4: Best validated English subtitle (embedded EN -> online EN)
        if let Some(en_track) = find_embedded_non_forced_sub_track(
            &self.mpv_state.tracks,
            "en",
            &self.sub_blacklisted_sids,
        )
        .cloned()
        {
            self.select_embedded_track_as_active(&en_track, "İngilizce", cx);
            return;
        }

        let en_candidates: Vec<(usize, SubtitleCandidate)> = self
            .sub_candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| {
                c.lang_code == "en"
                    && !c.is_forced
                    && !is_fake_error_subtitle_url(&c.url)
                    && !self.sub_blacklisted_urls.contains(&c.url)
            })
            .take(4)
            .map(|(i, c)| (i, c.clone()))
            .collect();

        if !en_candidates.is_empty() {
            self.try_validate_and_attach_online_chain(en_candidates, false, false, cx);
        } else {
            self.sub_status_msg = Some("Uygun altyazı bulunamadı".to_string());
            cx.notify();
        }
    }

    fn try_validate_and_attach_online_chain(
        &mut self,
        candidates: Vec<(usize, SubtitleCandidate)>,
        fallback_to_ai_and_en_on_exhaust: bool,
        user_rejected_trigger: bool,
        cx: &mut Context<Self>,
    ) {
        let expected_play_gen = self.play_gen;
        let expected_sub_gen = self.sub_search_gen;
        let http = self.client.http().clone();
        let mpv = self.mpv.clone();
        let existing_online_sid = self.sub_managed_ext_sid;
        let saved_pref = self
            .current_sub_episode_key()
            .and_then(|k| self.sub_prefs.get(&k))
            .cloned();

        self.sub_status_msg = Some("Altyazı doğrulanıyor ve yükleniyor...".to_string());
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let outcome = crate::tokio_handle()
                .spawn(async move {
                    let mut rejected_urls: Vec<String> = Vec::new();
                    for (idx, cand) in candidates {
                        let referer = cand.referer();
                        match download_and_validate_subtitle_to_vtt(
                            &http,
                            &cand.url,
                            referer.as_deref(),
                            false,
                        )
                        .await
                        {
                            Ok(validated) => {
                                if validated.looks_forced {
                                    rejected_urls.push(cand.url.clone());
                                    continue;
                                }
                                let vtt_path = validated.vtt_path.clone();
                                let last_end_sec = validated.last_cue_end_sec;
                                let path_str = vtt_path.to_string_lossy().to_string();
                                let track_title = format!(
                                    "{} · {}",
                                    cand.lang_code.to_uppercase(),
                                    cand.source
                                );
                                let lang_iso = cand.lang_code.clone();
                                let mpv_attach = mpv.clone();
                                let restore_delay = saved_pref
                                    .as_ref()
                                    .filter(|p| {
                                        p.sub_fingerprint == format!("online:{}", cand.url)
                                    })
                                    .map(|p| p.sub_delay)
                                    .unwrap_or(0.0);
                                let attach_res = tokio::task::spawn_blocking(move || -> anyhow::Result<(Option<i64>, Vec<SubtitleCue>)> {
                                    let raw_cues = std::fs::read_to_string(&vtt_path)
                                        .map(|s| parse_subtitle_cues(&s))
                                        .unwrap_or_default();
                                    let sid = if mpv_attach.state().window_open {
                                        let s = mpv_attach.add_or_reload_subtitle(
                                            &path_str,
                                            existing_online_sid,
                                            true,
                                            Some(&track_title),
                                            Some(&lang_iso),
                                        )?;
                                        if restore_delay.abs() > 0.001 {
                                            let _ = mpv_attach.set_sub_delay(restore_delay);
                                        }
                                        s
                                    } else {
                                        existing_online_sid
                                    };
                                    Ok((sid, raw_cues))
                                })
                                .await;

                                match attach_res {
                                    Ok(Ok((new_sid, raw_cues))) => {
                                        return (
                                            Some((
                                                idx,
                                                cand,
                                                new_sid,
                                                validated.vtt_path,
                                                raw_cues,
                                                last_end_sec,
                                                restore_delay,
                                            )),
                                            rejected_urls,
                                        );
                                    }
                                    _ => {
                                        rejected_urls.push(cand.url.clone());
                                    }
                                }
                            }
                            Err(_) => {
                                rejected_urls.push(cand.url.clone());
                            }
                        }
                    }
                    (None, rejected_urls)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen || app.sub_search_gen != expected_sub_gen {
                    return;
                }
                let Ok((attached, rejected_urls)) = outcome else {
                    app.sub_status_msg = Some("Altyazı doğrulama görevi başarısız".to_string());
                    cx.notify();
                    return;
                };
                for bad_url in rejected_urls {
                    app.sub_blacklisted_urls.insert(bad_url);
                }

                if let Some((idx, cand, new_sid, vtt_path, raw_cues, last_end_sec, restore_delay)) =
                    attached
                {
                    if new_sid.is_some() {
                        app.set_managed_ext_sid(new_sid);
                    }
                    app.mpv_state.sub_delay = restore_delay;
                    app.active_sub_raw_cues = raw_cues;
                    app.active_sub_vtt_path = Some(vtt_path.clone());
                    app.active_sub_lang = Some(cand.lang_code.clone());
                    app.active_sub_affine = (1.0, 0.0);
                    app.active_sub_is_manual = false;
                    app.active_sub_fingerprint = format!("online:{}", cand.url);
                    if cand.lang_code == "tr" {
                        app.sub_single_tr_vtt_path = Some(vtt_path);
                    }
                    app.sub_active_index = Some(idx);
                    app.sub_active_online_url = Some(cand.url.clone());
                    app.sub_active_source_label = Some(format!(
                        "{} · {} ({}%)",
                        cand.source,
                        cand.lang_code.to_uppercase(),
                        cand.match_score
                    ));
                    app.sub_status_msg = Some(format!(
                        "Aktif: {} · {} ({}%)",
                        cand.lang_code.to_uppercase(),
                        cand.source,
                        cand.match_score
                    ));
                    app.update_sub_diagnostics(cand.fps_milli(), last_end_sec);
                    app.show_feedback(
                        format!("Altyazı yüklendi · {}", cand.lang_code.to_uppercase()),
                        false,
                        cx,
                    );
                } else if fallback_to_ai_and_en_on_exhaust {
                    if user_rejected_trigger {
                        app.sub_status_msg = Some(
                            "Geçerli başka Türkçe altyazı bulunamadı — AI Çeviri başlatılabilir"
                                .to_string(),
                        );
                        app.show_feedback(
                            "Başka geçerli Türkçe altyazı kalmadı",
                            false,
                            cx,
                        );
                    } else {
                        app.run_auto_subtitle_english_or_ai_fallback(cx);
                    }
                } else {
                    app.sub_status_msg = Some("Doğrulanabilir altyazı bulunamadı".to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn load_subtitle_candidate(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(cand) = self.sub_candidates.get(idx).cloned() else {
            return;
        };
        // P1 #6: Cancel any in-flight AI translation when user manually picks an online candidate!
        self.reset_ai_subtitle_state();
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        self.sub_search_gen = self.sub_search_gen.wrapping_add(1);
        let expected_play_gen = self.play_gen;
        let expected_sub_gen = self.sub_search_gen;
        self.sub_active_index = Some(idx);
        self.sub_status_msg = Some(format!(
            "Yükleniyor: {} ({}%)...",
            cand.lang_code.to_uppercase(),
            cand.match_score
        ));
        cx.notify();

        let http = self.client.http().clone();
        let mpv = self.mpv.clone();
        let existing_online_sid = self.sub_managed_ext_sid;
        let referer = cand.referer();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let validated = download_and_validate_subtitle_to_vtt(
                        &http,
                        &cand.url,
                        referer.as_deref(),
                        false,
                    )
                    .await?;
                    let vtt_path = validated.vtt_path.clone();
                    let last_end_sec = validated.last_cue_end_sec;
                    let path_str = vtt_path.to_string_lossy().to_string();
                    let track_title =
                        format!("{} · {}", cand.lang_code.to_uppercase(), cand.source);
                    let lang_iso = cand.lang_code.clone();
                    let (new_sid, raw_cues) = tokio::task::spawn_blocking(
                        move || -> anyhow::Result<(Option<i64>, Vec<SubtitleCue>)> {
                            let cues = std::fs::read_to_string(&vtt_path)
                                .map(|s| parse_subtitle_cues(&s))
                                .unwrap_or_default();
                            let sid = if mpv.state().window_open {
                                mpv.add_or_reload_subtitle(
                                    &path_str,
                                    existing_online_sid,
                                    true,
                                    Some(&track_title),
                                    Some(&lang_iso),
                                )?
                            } else {
                                existing_online_sid
                            };
                            Ok((sid, cues))
                        },
                    )
                    .await??;
                    Ok::<
                        (
                            Option<i64>,
                            SubtitleCandidate,
                            PathBuf,
                            Vec<SubtitleCue>,
                            f64,
                        ),
                        anyhow::Error,
                    >((new_sid, cand, validated.vtt_path, raw_cues, last_end_sec))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen || app.sub_search_gen != expected_sub_gen {
                    return;
                }
                match res {
                    Ok(Ok((new_sid, cand, vtt_path, raw_cues, last_end_sec))) => {
                        // P2 #18: Remove from blacklist once manual selection succeeds!
                        app.sub_blacklisted_urls.remove(&cand.url);
                        if new_sid.is_some() {
                            app.set_managed_ext_sid(new_sid);
                        }
                        app.active_sub_raw_cues = raw_cues;
                        app.active_sub_vtt_path = Some(vtt_path.clone());
                        app.active_sub_lang = Some(cand.lang_code.clone());
                        app.active_sub_affine = (1.0, 0.0);
                        app.active_sub_is_manual = false;
                        app.active_sub_fingerprint = format!("online:{}", cand.url);
                        if cand.lang_code == "tr" {
                            app.sub_single_tr_vtt_path = Some(vtt_path);
                        }
                        app.sub_sync_point_a = None;
                        app.sub_anchor_sync_result = None;
                        app.sub_active_index = Some(idx);
                        app.sub_active_online_url = Some(cand.url.clone());
                        app.sub_active_source_label = Some(format!(
                            "{} · {} ({}%)",
                            cand.source,
                            cand.lang_code.to_uppercase(),
                            cand.match_score
                        ));
                        app.sub_status_msg = Some(format!(
                            "Aktif: {} · {} ({}%)",
                            cand.lang_code.to_uppercase(),
                            cand.source,
                            cand.match_score
                        ));
                        app.update_sub_diagnostics(cand.fps_milli(), last_end_sec);
                        app.show_feedback(
                            format!("Altyazı yüklendi · {}", cand.lang_code.to_uppercase()),
                            false,
                            cx,
                        );
                    }
                    Ok(Err(err)) => {
                        app.sub_blacklisted_urls.insert(
                            app.sub_candidates
                                .get(idx)
                                .map(|c| c.url.clone())
                                .unwrap_or_default(),
                        );
                        app.sub_status_msg = Some(format!("Altyazı yüklenemedi: {err}"));
                        app.show_toast(format!("Altyazı hatası: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Altyazı görev hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn try_next_subtitle_candidate(&mut self, cx: &mut Context<Self>) {
        if self.sub_candidates.is_empty() {
            self.search_and_auto_match_subtitles(true, cx);
            return;
        }
        let next_idx = match self.sub_active_index {
            Some(i) => (i + 1) % self.sub_candidates.len(),
            None => 0,
        };
        self.load_subtitle_candidate(next_idx, cx);
    }

    /// Starts progressive context-aware LLM subtitle translation for either an online English
    /// candidate or an embedded MKV/MP4 English text subtitle track, hot-reloading into `libmpv`
    /// in place as each chunk completes (Batch 0 = 15 cues -> screen in ~2-4s).
    pub fn start_ai_translate_source(
        &mut self,
        source: AiSubSource,
        dual: bool,
        cx: &mut Context<Self>,
    ) {
        self.start_ai_translate_fallback_chain(vec![source], dual, cx);
    }

    fn start_ai_translate_fallback_chain(
        &mut self,
        sources: Vec<AiSubSource>,
        dual: bool,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() {
            self.sub_status_msg = Some("Çevrilecek İngilizce altyazı bulunamadı".to_string());
            self.show_toast("Çevrilecek İngilizce altyazı bulunamadı", true, cx);
            return;
        }
        if !self.ffmpeg_available
            && sources
                .iter()
                .all(|s| matches!(s, AiSubSource::Embedded { .. }))
            && discover_ffmpeg_path().is_none()
        {
            self.sub_status_msg = Some("FFmpeg otomatik hazırlanıyor...".to_string());
            self.show_toast("FFmpeg otomatik hazırlanıyor...", false, cx);
            self.trigger_ffmpeg_auto_bootstrap_if_needed(cx);
            return;
        }
        if let Some(prev_cancel) = self.ai_sub_cancel.take() {
            prev_cancel.store(true, Ordering::Relaxed);
        }
        self.ai_sub_job_id = self.ai_sub_job_id.wrapping_add(1);
        let job_id = self.ai_sub_job_id;
        let expected_play_gen = self.play_gen;
        let cancel = Arc::new(AtomicBool::new(false));
        self.ai_sub_cancel = Some(cancel.clone());
        self.sub_translating = true;
        self.ai_sub_progress = None;
        self.ai_sub_error = None;
        self.ai_sub_needs_setup = false;
        let first_label = sources[0].display_label();
        self.ai_sub_source_label = Some(first_label.clone());
        self.sub_status_msg = Some(format!("AI çeviri başlatılıyor ({first_label})..."));
        cx.notify();

        let meta_opt = self
            .now_playing_meta
            .as_ref()
            .or(self.detail_meta.as_ref());
        let (season, episode, ep_title) = if let Some(ref ep) = self.now_playing_episode {
            (Some(ep.season), Some(ep.episode), Some(ep.title.clone()))
        } else if let Some((s, e)) = self.selected_episode {
            (Some(s), Some(e), None)
        } else {
            (None, None, None)
        };
        let media_ctx = MediaSubtitleContext {
            title: meta_opt
                .map(|m| m.name.clone())
                .or_else(|| self.mpv_state.media_title.clone())
                .unwrap_or_default(),
            media_type: meta_opt
                .map(|m| m.media_type.clone())
                .unwrap_or_else(|| "movie".to_string()),
            season,
            episode,
            extra_note: ep_title,
        };

        let mut ai_cfg = self.config.ai_sub.clone();
        ai_cfg.sanitize();
        let ai_hints = AiTranslateHints {
            title: meta_opt.map(|m| m.name.clone()),
            cast_names: meta_opt
                .map(|m| m.cast.iter().map(|c| c.name.clone()).collect())
                .unwrap_or_default(),
            strip_sdh: ai_cfg.strip_sdh,
        };
        let local_preset = self.config.ai_sub_local_preset;
        let video_fps = (self.mpv_state.video_fps > 1.0).then_some(self.mpv_state.video_fps);
        let mpv = self.mpv.clone();
        let active_stream_url = self
            .mpv
            .state()
            .active_url
            .or_else(|| self.mpv_state.active_url.clone());
        // Prioritize translation cursor around saved resume pos or current playback timestamp!
        let priority_sec = self
            .pending_resume_pos
            .or_else(|| (self.mpv_state.time_pos > 1.0).then_some(self.mpv_state.time_pos));
        let http = ai_subtitle_pooled_client().clone();
        let sub_http = self.client.http().clone();
        let fallback_sources: Vec<AiSubSource> = sources.into_iter().take(4).collect();
        let multiple_sources = fallback_sources.len() > 1;

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<AiTranslationProgress>();
        let worker_handle = crate::tokio_handle().spawn(async move {
            // 1. P1 #11: Resolve & verify AI backend ONCE and pass resolved backend directly
            //    to `translate_cues_with_resolved_backend` (zero double localhost probes!).
            let backend = resolve_active_backend_with_preset(&ai_cfg, local_preset, &http)
                .await
                .map_err(|e| (e, Vec::new(), Vec::new()))?;
            if cancel.load(Ordering::Relaxed) {
                return Err((AiSubtitleError::Cancelled, Vec::new(), Vec::new()));
            }

            // 2. Ordered EN fallback chain: try each source until one validates cleanly
            let mut failed_urls: Vec<String> = Vec::new();
            let mut failed_sids: Vec<i64> = Vec::new();
            let mut resolved_cues: Option<(Vec<SubtitleCue>, String, String)> = None;
            let mut last_err: Option<AiSubtitleError> = None;

            for src in fallback_sources {
                if cancel.load(Ordering::Relaxed) {
                    return Err((AiSubtitleError::Cancelled, failed_urls, failed_sids));
                }
                let src_label = src.display_label();
                let base_key = src.source_key();
                match src {
                    AiSubSource::Online { candidate, .. } => {
                        let referer = candidate.referer();
                        match download_and_validate_subtitle_to_vtt(
                            &sub_http,
                            &candidate.url,
                            referer.as_deref(),
                            false,
                        )
                        .await
                        {
                            Ok(validated) => {
                                if validated.looks_forced && multiple_sources {
                                    failed_urls.push(candidate.url.clone());
                                    continue;
                                }
                                let vtt_text = std::fs::read_to_string(&validated.vtt_path)
                                    .unwrap_or_default();
                                let cues = parse_subtitle_cues(&vtt_text);
                                if cues.is_empty() {
                                    failed_urls.push(candidate.url.clone());
                                    last_err = Some(AiSubtitleError::EmptySubtitles);
                                    continue;
                                }
                                resolved_cues = Some((cues, base_key, src_label));
                                break;
                            }
                            Err(e) => {
                                failed_urls.push(candidate.url.clone());
                                last_err = Some(AiSubtitleError::Network(format!(
                                    "İngilizce altyazı indirilemedi: {e}"
                                )));
                            }
                        }
                    }
                    AiSubSource::Embedded {
                        mpv_sid,
                        ff_index,
                        rel_sub_idx,
                        ..
                    } => {
                        let Some(ffmpeg) = discover_ffmpeg_path() else {
                            last_err = Some(AiSubtitleError::FfmpegUnavailable(
                                "FFmpeg bulunamadı; gömülü altyazı çıkarılamıyor.".to_string(),
                            ));
                            continue;
                        };
                        let Some(ref media_url) = active_stream_url else {
                            last_err = Some(AiSubtitleError::FfmpegUnavailable(
                                "Aktif medya adresi bulunamadı.".to_string(),
                            ));
                            continue;
                        };
                        match extract_embedded_subtitle_cues(
                            &ffmpeg,
                            media_url,
                            ff_index,
                            rel_sub_idx,
                        )
                        .await
                        {
                            Ok(cues) if !cues.is_empty() => {
                                resolved_cues = Some((
                                    cues,
                                    format!("{media_url}|{base_key}"),
                                    src_label,
                                ));
                                break;
                            }
                            Ok(_) => {
                                failed_sids.push(mpv_sid);
                                last_err = Some(AiSubtitleError::EmptySubtitles);
                            }
                            Err(e) => {
                                failed_sids.push(mpv_sid);
                                last_err = Some(e);
                            }
                        }
                    }
                    AiSubSource::LocalFile { path, .. } => {
                        let read_res = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<SubtitleCue>> {
                            let raw = std::fs::read(&path)?;
                            if raw.len() > MAX_SUBTITLE_RAW_BYTES {
                                anyhow::bail!("Yerel altyazı dosyası 16 MB sınırını aşıyor.");
                            }
                            let (_, cues, _, _, _) =
                                validate_and_convert_subtitle_bytes_manual(&raw, video_fps)?;
                            Ok(cues)
                        })
                        .await;
                        match read_res {
                            Ok(Ok(cues)) if !cues.is_empty() => {
                                resolved_cues = Some((cues, base_key, src_label));
                                break;
                            }
                            Ok(Ok(_)) => {
                                last_err = Some(AiSubtitleError::EmptySubtitles);
                            }
                            Ok(Err(e)) => {
                                last_err = Some(AiSubtitleError::Parse(format!(
                                    "Yerel altyazı okunamadı: {e}"
                                )));
                            }
                            Err(e) => {
                                last_err = Some(AiSubtitleError::Parse(format!(
                                    "Yerel altyazı görevi hatası: {e}"
                                )));
                            }
                        }
                    }
                }
            }

            let Some((cues_en, effective_source_key, winning_label)) = resolved_cues else {
                return Err((
                    last_err.unwrap_or(AiSubtitleError::EmptySubtitles),
                    failed_urls,
                    failed_sids,
                ));
            };

            if cancel.load(Ordering::Relaxed) {
                return Err((AiSubtitleError::Cancelled, failed_urls, failed_sids));
            }

            // 3. Progressive priority-cursor parallel batch translation with pre-resolved backend & hints
            match translate_cues_with_resolved_backend(
                &http,
                backend,
                &ai_cfg,
                job_id,
                &cues_en,
                &media_ctx,
                &ai_hints,
                &effective_source_key,
                dual,
                priority_sec,
                cancel,
                |prog| {
                    let _ = tx.send(prog);
                },
            )
            .await
            {
                Ok(final_prog) => {
                    let active_path = if dual {
                        final_prog
                            .dual_vtt_path
                            .clone()
                            .unwrap_or_else(|| final_prog.vtt_path.clone())
                    } else {
                        final_prog.vtt_path.clone()
                    };
                    let final_cues = std::fs::read_to_string(&active_path)
                        .map(|s| parse_subtitle_cues(&s))
                        .unwrap_or_default();
                    Ok((
                        final_prog,
                        winning_label,
                        final_cues,
                        failed_urls,
                        failed_sids,
                    ))
                }
                Err(err) => Err((err, failed_urls, failed_sids)),
            }
        });

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let track_title = if dual {
                "Türkçe + EN (AI)"
            } else {
                "Türkçe (AI)"
            };

            while let Some(prog) = rx.recv().await {
                let (still_active, existing_sid) = this
                    .update(cx, |app, _| {
                        (
                            app.play_gen == expected_play_gen && app.ai_sub_job_id == job_id,
                            app.sub_managed_ext_sid,
                        )
                    })
                    .unwrap_or((false, None));
                if !still_active {
                    break;
                }

                let target_path = if dual {
                    prog.dual_vtt_path.as_ref().unwrap_or(&prog.vtt_path)
                } else {
                    &prog.vtt_path
                };
                let path_str = target_path.to_string_lossy().to_string();
                let mpv_reload = mpv.clone();
                let reload_sid = crate::tokio_handle()
                    .spawn_blocking(move || {
                        if mpv_reload.state().window_open {
                            mpv_reload
                                .add_or_reload_subtitle(
                                    &path_str,
                                    existing_sid,
                                    true,
                                    Some(track_title),
                                    Some("tr"),
                                )
                                .ok()
                                .flatten()
                        } else {
                            existing_sid
                        }
                    })
                    .await
                    .ok()
                    .flatten();

                let _ = this.update(cx, |app, cx| {
                    if app.play_gen != expected_play_gen || app.ai_sub_job_id != job_id {
                        return;
                    }
                    if let Some(sid) = reload_sid {
                        app.set_managed_ext_sid(Some(sid));
                    }
                    app.ai_sub_progress = Some(prog.clone());
                    app.sub_single_tr_vtt_path = Some(prog.vtt_path.clone());
                    app.sub_active_source_label = Some(format!("AI Çeviri · {}", prog.model));
                    app.sub_status_msg = Some(if prog.from_cache {
                        "AI Türkçe altyazı önbellekten yüklendi".to_string()
                    } else if prog.is_partial {
                        format!(
                            "AI Çeviri · %{} ({}/{}) · {}",
                            prog.percent, prog.translated_cues, prog.total_cues, prog.model
                        )
                    } else {
                        format!(
                            "AI Türkçe altyazı hazır ({} satır · {})",
                            prog.total_cues, prog.model
                        )
                    });
                    cx.notify();
                });
            }

            let worker_res = worker_handle.await;
            let _ = this.update(cx, |app, cx| {
                if app.play_gen != expected_play_gen || app.ai_sub_job_id != job_id {
                    return;
                }
                app.sub_translating = false;
                app.ai_sub_cancel = None;
                app.refresh_local_ai_status_async(cx);

                match worker_res {
                    Ok(Ok((final_prog, winning_label, final_cues, failed_urls, failed_sids))) => {
                        for u in failed_urls {
                            app.sub_blacklisted_urls.insert(u);
                        }
                        for s in failed_sids {
                            app.sub_blacklisted_sids.insert(s);
                        }
                        let active_path = if dual {
                            final_prog
                                .dual_vtt_path
                                .clone()
                                .unwrap_or_else(|| final_prog.vtt_path.clone())
                        } else {
                            final_prog.vtt_path.clone()
                        };
                        let last_end = final_cues.last().map(|c| c.end_sec).unwrap_or(0.0);
                        app.active_sub_raw_cues = final_cues;
                        app.active_sub_vtt_path = Some(active_path);
                        app.active_sub_lang = Some("tr".to_string());
                        app.active_sub_affine = (1.0, 0.0);
                        app.active_sub_is_manual = false;
                        app.active_sub_fingerprint = format!("ai:{}", final_prog.model);
                        app.sub_single_tr_vtt_path = Some(final_prog.vtt_path.clone());
                        app.ai_sub_source_label = Some(winning_label);
                        app.ai_sub_progress = Some(final_prog.clone());
                        app.ai_sub_error = None;
                        app.ai_sub_needs_setup = false;
                        app.sub_active_source_label =
                            Some(format!("AI Çeviri · {}", final_prog.model));
                        app.sub_status_msg = Some(if final_prog.from_cache {
                            "AI Türkçe altyazı önbellekten yüklendi".to_string()
                        } else {
                            format!(
                                "AI Türkçe altyazı hazır ({} satır · {})",
                                final_prog.total_cues, final_prog.model
                            )
                        });
                        app.update_sub_diagnostics(None, last_end);
                        let mode_lbl = if dual {
                            "AI Çift Altyazı (TR+EN)"
                        } else {
                            "AI Türkçe altyazı"
                        };
                        app.show_feedback(
                            format!("{mode_lbl} hazır ({} satır)", final_prog.total_cues),
                            false,
                            cx,
                        );
                    }
                    Ok(Err((err, failed_urls, failed_sids))) => {
                        for u in failed_urls {
                            app.sub_blacklisted_urls.insert(u);
                        }
                        for s in failed_sids {
                            app.sub_blacklisted_sids.insert(s);
                        }
                        if err.is_cancelled() {
                            app.ai_sub_error = None;
                            app.ai_sub_needs_setup = false;
                            app.sub_status_msg = Some("AI çeviri iptal edildi".to_string());
                            cx.notify();
                        } else if matches!(err, AiSubtitleError::FfmpegUnavailable(_))
                            && discover_ffmpeg_path().is_none()
                        {
                            app.ai_sub_error = None;
                            app.ai_sub_needs_setup = false;
                            app.sub_status_msg =
                                Some("FFmpeg otomatik hazırlanıyor...".to_string());
                            app.show_toast("FFmpeg otomatik hazırlanıyor...", false, cx);
                            app.trigger_ffmpeg_auto_bootstrap_if_needed(cx);
                        } else {
                            let msg = err.user_message_tr();
                            app.ai_sub_needs_setup = err.is_not_configured();
                            app.ai_sub_error = Some(msg.clone());
                            app.sub_status_msg = Some(msg.clone());
                            if !app.sub_studio_open || !err.is_not_configured() {
                                app.show_toast(msg, true, cx);
                            } else {
                                cx.notify();
                            }
                        }
                    }
                    Err(err) => {
                        let msg = format!("AI çeviri görevi hatası: {err}");
                        app.ai_sub_error = Some(msg.clone());
                        app.sub_status_msg = Some(msg.clone());
                        app.show_toast(msg, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn start_ai_translate_best_english(&mut self, dual: bool, cx: &mut Context<Self>) {
        let sources = self.ordered_english_ai_sources();
        if !sources.is_empty() {
            self.start_ai_translate_fallback_chain(sources, dual, cx);
        } else if let Some(source) = self.best_english_subtitle_source() {
            self.start_ai_translate_source(source, dual, cx);
        } else if !self.ffmpeg_available
            && self.has_embedded_english_text_sub_track()
            && discover_ffmpeg_path().is_none()
        {
            self.sub_status_msg = Some("FFmpeg otomatik hazırlanıyor...".to_string());
            self.show_toast("FFmpeg otomatik hazırlanıyor...", false, cx);
            self.trigger_ffmpeg_auto_bootstrap_if_needed(cx);
        } else {
            self.sub_status_msg = Some("Çevrilecek İngilizce altyazı bulunamadı".to_string());
            self.show_toast("Çevrilecek İngilizce altyazı bulunamadı", true, cx);
        }
    }

    pub fn cancel_ai_subtitle_translation(&mut self, cx: &mut Context<Self>) {
        if let Some(cancel) = self.ai_sub_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.ai_sub_job_id = self.ai_sub_job_id.wrapping_add(1);
        self.sub_translating = false;
        self.ai_sub_error = None;
        self.ai_sub_needs_setup = false;
        if let Some(ai_sid) = self.ai_sub_mpv_sid.take() {
            if self.sub_managed_ext_sid == Some(ai_sid) && self.sub_active_online_url.is_none() && !self.active_sub_is_manual {
                let _ = self.mpv.remove_subtitle_track(ai_sid);
                self.set_managed_ext_sid(None);
            }
        }
        self.sub_status_msg = Some("AI çeviri iptal edildi".to_string());
        self.show_feedback("AI çeviri iptal edildi", false, cx);
    }

    pub fn open_ai_settings_from_player(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ai_sub_needs_setup = false;
        self.sub_studio_open = false;
        if matches!(self.route, Route::Player) {
            self.exit_player_to_previous(Some(window), true, cx);
        }
        self.open_settings_tab(SettingsTab::AiSubtitles, cx);
    }

    pub fn detect_ollama_models_action(&mut self, cx: &mut Context<Self>) {
        if self.ai_ollama_scanning {
            return;
        }
        self.ai_ollama_scanning = true;
        self.ai_test_status = None;
        cx.notify();

        let base_url = if self.config.ai_sub.base_url.trim().is_empty() {
            AiSubtitleProvider::Ollama.default_base_url().to_string()
        } else {
            self.config
                .ai_sub
                .base_url
                .trim()
                .trim_end_matches('/')
                .to_string()
        };
        let http = ai_subtitle_pooled_client().clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { detect_ollama_models(&http, &base_url).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.ai_ollama_scanning = false;
                match res {
                    Ok(Ok(models)) => {
                        let count = models.len();
                        if app.config.ai_sub.model.trim().is_empty() {
                            if let Some(best) = pick_best_ollama_model(&models) {
                                app.config.ai_sub.model = best;
                                app.config.ai_sub.sanitize();
                                app.persist_config_async();
                            }
                        }
                        app.ai_ollama_models = models;
                        if count == 0 {
                            app.ai_test_status = Some((
                                false,
                                "Ollama çalışıyor ancak yüklü model bulunamadı (ör: ollama pull qwen2.5:14b)."
                                    .to_string(),
                            ));
                            app.show_toast("Ollama üzerinde yüklü model bulunamadı", true, cx);
                        } else {
                            app.ai_sub_needs_setup = false;
                            app.ai_test_status =
                                Some((true, format!("{count} yerel Ollama modeli bulundu")));
                            app.show_toast(format!("{count} Ollama modeli bulundu"), false, cx);
                        }
                    }
                    Ok(Err(err)) => {
                        app.ai_ollama_models.clear();
                        let msg = err.user_message_tr();
                        app.ai_test_status = Some((false, msg.clone()));
                        app.show_toast(msg, true, cx);
                    }
                    Err(err) => {
                        let msg = format!("Ollama tarama hatası: {err}");
                        app.ai_test_status = Some((false, msg.clone()));
                        app.show_toast(msg, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn test_ai_subtitle_connection(&mut self, cx: &mut Context<Self>) {
        if self.ai_test_busy {
            return;
        }
        self.config.ai_sub.sanitize();
        self.persist_config_async();
        self.ai_test_busy = true;
        self.ai_test_status = None;
        cx.notify();

        let ai_cfg = self.config.ai_sub.clone();
        let local_preset = self.config.ai_sub_local_preset;
        let http = ai_subtitle_pooled_client().clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    test_ai_connection_with_preset(&http, &ai_cfg, local_preset).await
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.ai_test_busy = false;
                app.refresh_local_ai_status_async(cx);
                match res {
                    Ok(Ok(check)) => {
                        app.ai_sub_needs_setup = false;
                        app.ai_sub_error = None;
                        let msg = format!(
                            "Bağlandı: {} · {} ({} ms) — \"{}\"",
                            check.provider_label,
                            check.model,
                            check.latency_ms,
                            check.sample_translation
                        );
                        app.ai_test_status = Some((true, msg));
                        app.show_toast("AI altyazı motoru doğrulandı", false, cx);
                    }
                    Ok(Err(err)) => {
                        let msg = err.user_message_tr();
                        app.ai_test_status = Some((false, msg.clone()));
                        app.show_toast(msg, true, cx);
                    }
                    Err(err) => {
                        let msg = format!("AI test görevi hatası: {err}");
                        app.ai_test_status = Some((false, msg.clone()));
                        app.show_toast(msg, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn toggle_dual_subtitle(&mut self, cx: &mut Context<Self>) {
        let next = !self.config.dual_sub;
        self.config.dual_sub = next;
        self.persist_config_async();

        if self.has_active_playback_session() {
            if !next {
                // P1 #8 OFF: remove secondary-sid AND switch away from *_dual.vtt to clean single TR .vtt!
                let _ = self.mpv.set_secondary_sub(None);
                if let Some(sec_sid) = self.sub_dual_secondary_sid.take() {
                    let _ = self.mpv.remove_subtitle_track(sec_sid);
                }
                let currently_dual_vtt = self
                    .active_sub_vtt_path
                    .as_ref()
                    .and_then(|p| p.file_name().and_then(|n| n.to_str()))
                    .map(|n| n.ends_with("_dual.vtt"))
                    .unwrap_or(false);
                if currently_dual_vtt {
                    if let Some(single_path) = self.sub_single_tr_vtt_path.clone() {
                        if single_path.is_file() {
                            let mpv = self.mpv.clone();
                            let existing_sid = self.sub_managed_ext_sid;
                            let expected_play_gen = self.play_gen;
                            let path_str = single_path.to_string_lossy().to_string();
                            cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                                let res = crate::tokio_handle()
                                    .spawn_blocking(move || -> anyhow::Result<(Option<i64>, Vec<SubtitleCue>)> {
                                        let cues = std::fs::read_to_string(&single_path)
                                            .map(|s| parse_subtitle_cues(&s))
                                            .unwrap_or_default();
                                        let sid = mpv.add_or_reload_subtitle(
                                            &path_str,
                                            existing_sid,
                                            true,
                                            Some("Türkçe (AI)"),
                                            Some("tr"),
                                        )?;
                                        Ok((sid, cues))
                                    })
                                    .await;
                                let _ = this.update(cx, |app, cx| {
                                    if app.play_gen != expected_play_gen {
                                        return;
                                    }
                                    if let Ok(Ok((new_sid, cues))) = res {
                                        if new_sid.is_some() {
                                            app.set_managed_ext_sid(new_sid);
                                        }
                                        app.active_sub_raw_cues = cues;
                                        app.active_sub_vtt_path =
                                            app.sub_single_tr_vtt_path.clone();
                                    }
                                    app.show_feedback("Çift Altyazı kapatıldı", false, cx);
                                });
                            })
                            .detach();
                            return;
                        }
                    }
                }
                self.show_feedback("Çift Altyazı kapatıldı", false, cx);
                return;
            }

            // P1 #8 ON: If TR is already active, attach an EN track via secondary-sid without launching AI!
            let tr_already_active = self.active_sub_lang.as_deref() == Some("tr")
                || self
                    .mpv_state
                    .active_sid
                    .and_then(|sid| {
                        self.mpv_state
                            .tracks
                            .iter()
                            .find(|t| t.track_type == "sub" && t.id == sid)
                    })
                    .map(|t| normalize_lang(t.lang.as_deref().unwrap_or("")) == "tr")
                    .unwrap_or(false);

            if tr_already_active {
                // 1. Embedded non-forced EN track directly via `secondary-sid`
                if let Some(en_tr) = find_embedded_non_forced_sub_track(
                    &self.mpv_state.tracks,
                    "en",
                    &self.sub_blacklisted_sids,
                )
                .cloned()
                {
                    let _ = self.mpv.set_secondary_sub(Some(en_tr.id));
                    self.sub_dual_secondary_sid = None;
                    self.show_feedback("Çift Altyazı (TR + Gömülü EN) etkinleştirildi", false, cx);
                    return;
                }
                // 2. Online non-forced EN candidate via `mpv.add_secondary_subtitle`
                if let Some(en_cand) = self
                    .sub_candidates
                    .iter()
                    .find(|c| {
                        c.lang_code == "en"
                            && !c.is_forced
                            && !is_fake_error_subtitle_url(&c.url)
                            && !self.sub_blacklisted_urls.contains(&c.url)
                    })
                    .cloned()
                {
                    let http = self.client.http().clone();
                    let mpv = self.mpv.clone();
                    let expected_play_gen = self.play_gen;
                    let referer = en_cand.referer();
                    cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
                        let res = crate::tokio_handle()
                            .spawn(async move {
                                let validated = download_and_validate_subtitle_to_vtt(
                                    &http,
                                    &en_cand.url,
                                    referer.as_deref(),
                                    false,
                                )
                                .await?;
                                let path_str = validated.vtt_path.to_string_lossy().to_string();
                                let sec_sid = tokio::task::spawn_blocking(move || {
                                    mpv.add_secondary_subtitle(&path_str)
                                })
                                .await??;
                                Ok::<Option<i64>, anyhow::Error>(sec_sid)
                            })
                            .await;
                        let _ = this.update(cx, |app, cx| {
                            if app.play_gen != expected_play_gen || !app.config.dual_sub {
                                return;
                            }
                            match res {
                                Ok(Ok(sec_sid)) => {
                                    app.sub_dual_secondary_sid = sec_sid;
                                    app.show_feedback(
                                        "Çift Altyazı (TR + EN) etkinleştirildi",
                                        false,
                                        cx,
                                    );
                                }
                                _ => {
                                    app.show_toast("İkincil EN altyazı eklenemedi", true, cx);
                                }
                            }
                        });
                    })
                    .detach();
                    return;
                }
            }

            // TR is missing (or no separate EN track attached): generate AI dual TR+EN
            let sources = self.ordered_english_ai_sources();
            if !sources.is_empty() {
                self.start_ai_translate_fallback_chain(sources, true, cx);
                return;
            } else if let Some(src) = self.best_english_subtitle_source() {
                self.start_ai_translate_source(src, true, cx);
                return;
            }
        }
        self.show_toast(
            if next {
                "Çift Altyazı (TR+EN) etkinleştirildi"
            } else {
                "Çift Altyazı kapatıldı"
            },
            false,
            cx,
        );
    }

    pub fn mpv_select_sub_track(&mut self, sid: Option<i64>, cx: &mut Context<Self>) {
        // P1 #6: Cancel in-flight AI translation & temp-sub auto-hide when user picks a track manually
        self.reset_ai_subtitle_state();
        self.temp_sub_gen = self.temp_sub_gen.wrapping_add(1);
        self.temp_sub_restore_hidden = false;
        let _ = self.mpv.select_subtitle(sid);
        self.mpv_state.active_sid = sid;
        self.sub_active_index = None;
        self.sub_active_online_url = None;
        match sid {
            None => {
                self.sub_active_source_label = None;
                self.sub_status_msg = Some("Altyazı kapatıldı".to_string());
                self.show_feedback("Altyazı kapalı", false, cx);
            }
            Some(id) => {
                if self.sub_managed_ext_sid != Some(id) {
                    self.active_sub_raw_cues.clear();
                    self.active_sub_vtt_path = None;
                    self.sub_fps_mismatch_hint = None;
                    self.sub_duration_warning = None;
                    self.sub_sync_point_a = None;
                    self.sub_anchor_sync_result = None;
                    self.active_sub_is_manual = false;
                }
                let tr_opt = self
                    .mpv_state
                    .tracks
                    .iter()
                    .find(|t| t.track_type == "sub" && t.id == id)
                    .cloned();
                if let Some(tr) = tr_opt {
                    let track_name = tr
                        .title
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .or_else(|| tr.lang.as_deref().map(str::to_uppercase))
                        .unwrap_or_else(|| format!("Parça #{id}"));
                    let lang_norm = normalize_lang(tr.lang.as_deref().unwrap_or(""));
                    self.active_sub_lang = Some(lang_norm);
                    self.active_sub_fingerprint = format!("embedded:{id}");
                    let prefix = if tr.external { "Harici" } else { "Gömülü MKV" };
                    self.sub_active_source_label = Some(format!("{prefix} · {track_name}"));
                    self.sub_status_msg = Some(format!("Aktif: {prefix} ({track_name})"));
                    self.show_feedback(format!("Altyazı · {track_name}"), false, cx);
                } else {
                    self.sub_active_source_label = Some(format!("Parça #{id}"));
                    cx.notify();
                }
            }
        }
    }

    pub fn mpv_adjust_sub_delay(&mut self, delta: f64, cx: &mut Context<Self>) {
        if let Ok(val) = self.mpv.adjust_sub_delay(delta) {
            self.mpv_state.sub_delay = val;
        } else {
            self.mpv_state.sub_delay =
                (self.mpv_state.sub_delay + delta).clamp(-SUB_DELAY_MAX_SECS, SUB_DELAY_MAX_SECS);
        }
        self.persist_current_sub_pref();
        self.show_feedback(format!("Gecikme {:+.2} sn", self.mpv_state.sub_delay), false, cx);
    }

    pub fn mpv_reset_sub_delay(&mut self, cx: &mut Context<Self>) {
        let _ = self.mpv.set_sub_delay(0.0);
        self.mpv_state.sub_delay = 0.0;
        self.persist_current_sub_pref();
        self.show_feedback("Gecikme 0.00 sn", false, cx);
    }

    pub fn mpv_apply_sub_style(&mut self, preset: SubStylePreset, cx: &mut Context<Self>) {
        let _ = self.mpv.apply_sub_style(preset);
        self.mpv_state.sub_style = preset;
        self.config.sub_style = preset.into();
        self.persist_config_async();
        self.show_toast(format!("Altyazı stili: {}", preset.label_tr()), false, cx);
    }

    pub fn mpv_adjust_sub_scale(&mut self, delta: f64, cx: &mut Context<Self>) {
        self.config.sub_scale = (self.config.sub_scale + delta).clamp(0.6, 2.0);
        self.persist_config_async();
        let _ = self.mpv.set_sub_scale(self.config.sub_scale);
        cx.notify();
    }

    pub fn mpv_adjust_sub_pos(&mut self, delta: i64, cx: &mut Context<Self>) {
        self.config.sub_pos = (self.config.sub_pos + delta).clamp(70, 100);
        self.persist_config_async();
        let _ = self.mpv.set_sub_pos(self.config.sub_pos);
        cx.notify();
    }

    // ========================================================================
    // LIBRARY WATCH-STATUS & CUSTOM COLLECTIONS
    // ========================================================================

    pub fn set_detail_watch_status(
        &mut self,
        status: Option<WatchStatus>,
        cx: &mut Context<Self>,
    ) {
        let Some(meta) = self.detail_meta.as_ref() else {
            return;
        };
        let meta_name = meta.name.clone();
        let summary = meta.to_summary();
        let prev_entry = self.library.get(&meta.id).cloned();
        let updated = self.library.set_status_from_summary(&summary, status);
        self.persist_library_async();
        if let Some(ref entry) = updated {
            self.push_entry_to_stremio_cloud(entry, status.is_none(), cx);
        } else if let Some(ref prev) = prev_entry {
            self.push_entry_to_stremio_cloud(prev, true, cx);
        }
        let msg = match status {
            Some(st) => format!("{meta_name} — {}", st.label_tr()),
            None => format!("{meta_name} — izleme durumu kaldırıldı"),
        };
        self.refresh_taste_recommendations(cx);
        self.show_toast(msg, false, cx);
    }

    pub fn toggle_detail_favorite(&mut self, cx: &mut Context<Self>) {
        let Some(meta) = self.detail_meta.as_ref() else {
            return;
        };
        let meta_name = meta.name.clone();
        let updated = self.library.toggle_favorite(
            &meta.id,
            &meta.media_type,
            &meta.name,
            meta.poster.clone(),
            meta.background.clone(),
        );
        self.persist_library_async();
        self.refresh_taste_recommendations(cx);
        let is_fav = updated.map(|e| e.favorite).unwrap_or(false);
        self.show_toast(
            if is_fav {
                format!("{meta_name} — Favorilere eklendi")
            } else {
                format!("{meta_name} — Favorilerden çıkarıldı")
            },
            false,
            cx,
        );
    }

    pub fn set_detail_rating(&mut self, rating: Option<u8>, cx: &mut Context<Self>) {
        let Some(meta) = self.detail_meta.as_ref() else {
            return;
        };
        self.library
            .set_rating(&meta.id, &meta.media_type, &meta.name, rating);
        self.persist_library_async();
        self.refresh_taste_recommendations(cx);
        cx.notify();
    }

    pub fn toggle_detail_collection(&mut self, col_id: String, cx: &mut Context<Self>) {
        let Some(meta) = self.detail_meta.as_ref() else {
            return;
        };
        self.library.toggle_collection(
            &meta.id,
            &meta.media_type,
            &meta.name,
            meta.poster.clone(),
            &col_id,
        );
        self.persist_library_async();
        cx.notify();
    }

    pub fn create_library_collection(&mut self, cx: &mut Context<Self>) {
        let name = self.new_collection_input.trim().to_string();
        if name.is_empty() {
            self.creating_collection = false;
            self.active_input = ActiveInput::None;
            cx.notify();
            return;
        }
        if let Some(col) = self.library.create_collection(&name) {
            self.persist_library_async();
            self.library_filter.collection_id = Some(col.id);
            self.new_collection_input.clear();
            self.creating_collection = false;
            self.active_input = ActiveInput::None;
            if self.open_dropdown == OpenDropdown::LibraryCollection {
                self.open_dropdown = OpenDropdown::None;
            }
            self.show_toast(format!("Koleksiyon oluşturuldu: {}", col.name), false, cx);
        }
    }

    pub fn delete_library_collection(&mut self, col_id: String, cx: &mut Context<Self>) {
        if self.library.delete_collection(&col_id) {
            if self.library_filter.collection_id.as_deref() == Some(col_id.as_str()) {
                self.library_filter.collection_id = None;
            }
            self.persist_library_async();
            self.show_toast("Koleksiyon silindi", false, cx);
        }
    }

    // ========================================================================
    // ADDONS, HEALTH SCANNER, STREMIO ACCOUNT & BACKUP
    // ========================================================================

    pub fn run_addon_health_scan(&mut self, cx: &mut Context<Self>) {
        if self.health_scanning {
            return;
        }
        self.health_scanning = true;
        cx.notify();

        let client = self.client.clone();
        let addons = self.session.addons.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.scan_addons_health(&addons).await })
                .await;
            if let Ok(results) = res {
                let _ = this.update(cx, |app, cx| {
                    app.health_scanning = false;
                    let total = results.len();
                    let errs = results
                        .iter()
                        .filter(|r| {
                            r.status == crate::api::stremio::AddonHealthStatus::Error
                        })
                        .count();
                    app.health_results = results;
                    app.show_toast(
                        format!("Sağlık taraması tamamlandı ({total} eklenti · {errs} hatalı)"),
                        false,
                        cx,
                    );
                });
            }
        })
        .detach();
    }

    pub fn submit_stremio_login(&mut self, cx: &mut Context<Self>) {
        let email = self.login_email.trim().to_string();
        let password = self.login_password.clone();
        if email.is_empty() || password.is_empty() {
            self.login_message = Some("Lütfen e-posta ve şifre girin.".to_string());
            cx.notify();
            return;
        }

        self.login_busy = true;
        self.login_message = Some("Stremio API ile kimlik doğrulanıyor...".to_string());
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let session = client.login(&email, &password).await?;
                    let cloud = client
                        .fetch_cloud_library(&session.auth_key)
                        .await
                        .unwrap_or_default();
                    Ok::<(StremioSession, Vec<crate::api::stremio::CloudLibraryItem>), anyhow::Error>(
                        (session, cloud),
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.login_busy = false;
                match res {
                    Ok(Ok((mut session, cloud_items))) => {
                        let prev_addons = std::mem::take(&mut app.session.addons);
                        let remote_addons = std::mem::take(&mut session.addons);
                        session.addons = prev_addons;
                        session.merge_synced_addons(remote_addons);
                        let addon_count = session.addons.len();
                        let stats = app.library.merge_cloud_items(&cloud_items);
                        app.persist_library_async();
                        app.ensure_library_caches();
                        app.session = session;
                        app.persist_session_async();
                        app.config.mark_stremio_synced();
                        app.persist_config_async();
                        app.login_email.clear();
                        app.login_password.clear();
                        app.link_code = None;
                        app.link_polling = false;
                        app.active_input = ActiveInput::None;
                        if app.open_dropdown == OpenDropdown::StremioEmailModal {
                            app.open_dropdown = OpenDropdown::None;
                        }
                        if app.library_counts().stremio_library > 0 {
                            app.library_filter.tab = LibraryFilterTab::StremioLibrary;
                        }
                        app.login_message = Some(format!(
                            "Bağlandı · {addon_count} eklenti · {} Stremio kaydı eşitlendi",
                            stats.total_synced()
                        ));
                        app.show_toast(
                            format!(
                                "Stremio hesabı eşitlendi ({addon_count} eklenti · {} öğe)",
                                stats.total_synced()
                            ),
                            false,
                            cx,
                        );
                        app.invalidate_next_episode_prefetch();
                        app.refresh_calendar_schedule(false, cx);
                        app.refresh_taste_recommendations(cx);
                        app.enrich_missing_library_metadata(cx);
                    }
                    Ok(Err(err)) => {
                        app.login_message = Some(format!("Giriş hatası: {err}"));
                        app.show_toast(format!("Giriş başarısız: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.login_message = Some(format!("Bağlantı hatası: {err}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn sync_stremio_account(&mut self, cx: &mut Context<Self>) {
        if !self.session.is_authenticated() || self.login_busy || self.stremio_sync_busy {
            return;
        }
        self.login_busy = true;
        self.stremio_sync_busy = true;
        cx.notify();

        let auth_key = self.session.auth_key.clone();
        let needs_profile = self.session.username.is_none();
        let client = self.client.clone();
        let pending_retry_items = self.collect_pending_cloud_put_items();
        let pending_retry_ids: Vec<String> =
            pending_retry_items.iter().map(|i| i.id.clone()).collect();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    let mut flushed_pending = false;
                    if !pending_retry_items.is_empty() {
                        let mut all_ok = true;
                        for chunk in pending_retry_items.chunks(40) {
                            if client.push_cloud_library_items(&auth_key, chunk).await.is_err() {
                                all_ok = false;
                                break;
                            }
                        }
                        flushed_pending = all_ok;
                    }
                    let profile_fut = async {
                        if needs_profile {
                            client.fetch_user_profile(&auth_key).await.ok()
                        } else {
                            None
                        }
                    };
                    let (addons_res, cloud_res, profile_opt) = tokio::join!(
                        client.fetch_addon_collection(&auth_key),
                        client.fetch_cloud_library(&auth_key),
                        profile_fut,
                    );
                    let addons = addons_res?;
                    let cloud = cloud_res.unwrap_or_default();
                    Ok::<_, anyhow::Error>((addons, cloud, profile_opt, flushed_pending))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.login_busy = false;
                app.stremio_sync_busy = false;
                match res {
                    Ok(Ok((addons, cloud, profile_opt, flushed_pending))) => {
                        if flushed_pending {
                            for id in &pending_retry_ids {
                                app.pending_cloud_push_ids.remove(id);
                                app.pending_cloud_push_items.remove(id);
                            }
                            if !pending_retry_ids.is_empty() {
                                app.last_cloud_push_status = Some(format!(
                                    "Bekleyen {} kayıt Stremio Bulutuna aktarıldı",
                                    pending_retry_ids.len()
                                ));
                            }
                        }
                        app.session.merge_synced_addons(addons);
                        let count = app.session.addons.len();
                        if let Some((email, user_id, username)) = profile_opt {
                            if app.session.email.trim().is_empty() && !email.trim().is_empty() {
                                app.session.email = email;
                            }
                            if app.session.user_id.is_none() {
                                app.session.user_id = user_id;
                            }
                            if username.is_some() {
                                app.session.username = username;
                            }
                        }
                        app.session.updated_at = Utc::now();
                        app.persist_session_async();
                        let stats = app.library.merge_cloud_items(&cloud);
                        app.persist_library_async();
                        app.config.mark_stremio_synced();
                        app.persist_config_async();
                        app.show_toast(
                            format!(
                                "Stremio eşitlendi · {count} eklenti · {} kütüphane · {} devam et",
                                stats.library_items, stats.continue_watching_items
                            ),
                            false,
                            cx,
                        );
                        app.invalidate_next_episode_prefetch();
                        app.refresh_calendar_schedule(false, cx);
                        app.refresh_taste_recommendations(cx);
                        app.enrich_missing_library_metadata(cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("Eşitleme hatası: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Eşitleme görevi hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Official 1-Click Stremio Link / Browser Login (Google / Facebook / Email):
    /// Creates `link.stremio.com` code, opens browser, and automatically polls until approved.
    pub fn start_stremio_link_login(&mut self, cx: &mut Context<Self>) {
        if self.link_polling {
            return;
        }
        self.link_poll_gen = self.link_poll_gen.wrapping_add(1);
        let gen = self.link_poll_gen;
        self.link_polling = true;
        self.link_status_msg = Some("link.stremio.com bağlantı kodu alınıyor...".to_string());
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let create_res = crate::tokio_handle()
                .spawn(async move { client.create_link_code().await })
                .await;

            let code_info = match create_res {
                Ok(Ok(info)) => info,
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.link_poll_gen == gen {
                            app.link_polling = false;
                            app.link_status_msg = Some(format!("Kod alınamadı: {err}"));
                            app.show_toast(format!("Stremio link kodu alınamadı: {err}"), true, cx);
                        }
                    });
                    return;
                }
                Err(err) => {
                    let _ = this.update(cx, |app, cx| {
                        if app.link_poll_gen == gen {
                            app.link_polling = false;
                            app.link_status_msg = Some(format!("Bağlantı hatası: {err}"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };

            open_url_in_browser(&code_info.link);
            let poll_code = code_info.code.clone();
            let poll_client = {
                let mut c_opt = None;
                let _ = this.update(cx, |app, cx| {
                    if app.link_poll_gen == gen {
                        app.link_code = Some(code_info.clone());
                        app.link_status_msg =
                            Some("Tarayıcı açıldı — Stremio onayınız bekleniyor...".to_string());
                        c_opt = Some(app.client.clone());
                        cx.notify();
                    }
                });
                match c_opt {
                    Some(c) => c,
                    None => return,
                }
            };

            // Poll every 3 seconds up to ~5 minutes (100 attempts)
            for _ in 0..100 {
                let still_active = this
                    .update(cx, |app, _| app.link_poll_gen == gen && app.link_polling)
                    .unwrap_or(false);
                if !still_active {
                    return;
                }

                let c_step = poll_client.clone();
                let code_step = poll_code.clone();
                let poll_res = crate::tokio_handle()
                    .spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        c_step.poll_link_code(&code_step).await
                    })
                    .await;

                match poll_res {
                    Ok(Ok(LinkPollStatus::Pending)) => continue,
                    Ok(Ok(LinkPollStatus::Authorized { auth_key })) => {
                        let c_fin = poll_client.clone();
                        let fin_res = crate::tokio_handle()
                            .spawn(async move {
                                let session = c_fin.complete_link_login(&auth_key).await?;
                                let cloud = c_fin
                                    .fetch_cloud_library(&session.auth_key)
                                    .await
                                    .unwrap_or_default();
                                Ok::<_, anyhow::Error>((session, cloud))
                            })
                            .await;

                        let _ = this.update(cx, |app, cx| {
                            if app.link_poll_gen != gen {
                                return;
                            }
                            app.link_polling = false;
                            app.link_code = None;
                            match fin_res {
                                Ok(Ok((mut session, cloud))) => {
                                    let prev_addons = std::mem::take(&mut app.session.addons);
                                    let remote_addons = std::mem::take(&mut session.addons);
                                    session.addons = prev_addons;
                                    session.merge_synced_addons(remote_addons);
                                    let addon_count = session.addons.len();
                                    let stats = app.library.merge_cloud_items(&cloud);
                                    app.persist_library_async();
                                    app.ensure_library_caches();
                                    app.session = session;
                                    app.persist_session_async();
                                    app.config.mark_stremio_synced();
                                    app.persist_config_async();
                                    if app.library_counts().stremio_library > 0 {
                                        app.library_filter.tab = LibraryFilterTab::StremioLibrary;
                                    }
                                    app.link_status_msg = None;
                                    app.show_toast(
                                        format!(
                                            "Stremio bağlandı · {addon_count} eklenti · {} kütüphane öğesi",
                                            stats.total_synced()
                                        ),
                                        false,
                                        cx,
                                    );
                                    app.invalidate_next_episode_prefetch();
                                    app.refresh_calendar_schedule(false, cx);
                                    app.refresh_taste_recommendations(cx);
                                    app.enrich_missing_library_metadata(cx);
                                }
                                Ok(Err(err)) => {
                                    app.link_status_msg =
                                        Some(format!("Hesap çekilemedi: {err}"));
                                    app.show_toast(format!("Stremio hesap hatası: {err}"), true, cx);
                                }
                                Err(err) => {
                                    app.link_status_msg = Some(format!("Görev hatası: {err}"));
                                    cx.notify();
                                }
                            }
                        });
                        return;
                    }
                    Ok(Ok(LinkPollStatus::Expired(msg))) => {
                        let _ = this.update(cx, |app, cx| {
                            if app.link_poll_gen == gen {
                                app.link_polling = false;
                                app.link_code = None;
                                app.link_status_msg =
                                    Some(format!("Kod süresi doldu: {msg}"));
                                app.show_toast("Bağlantı kodunun süresi doldu", true, cx);
                            }
                        });
                        return;
                    }
                    _ => continue,
                }
            }

            let _ = this.update(cx, |app, cx| {
                if app.link_poll_gen == gen {
                    app.link_polling = false;
                    app.link_code = None;
                    app.link_status_msg = Some("Onay zaman aşımına uğradı.".to_string());
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn cancel_stremio_link_login(&mut self, cx: &mut Context<Self>) {
        self.link_poll_gen = self.link_poll_gen.wrapping_add(1);
        self.link_polling = false;
        self.link_code = None;
        self.link_status_msg = None;
        cx.notify();
    }

    pub fn open_stremio_link_browser(&mut self, cx: &mut Context<Self>) {
        if let Some(ref code) = self.link_code {
            open_url_in_browser(&code.link);
            self.show_toast(format!("Tarayıcıda açılıyor: {}", code.link), false, cx);
        }
    }

    pub fn copy_stremio_link_code(&mut self, cx: &mut Context<Self>) {
        if let Some(ref code) = self.link_code {
            cx.write_to_clipboard(ClipboardItem::new_string(code.link.clone()));
            self.show_toast(format!("Bağlantı kopyalandı: {}", code.code), false, cx);
        }
    }

    fn collect_pending_cloud_put_items(&self) -> Vec<CloudLibraryPutItem> {
        let mut items = Vec::new();
        for id in &self.pending_cloud_push_ids {
            if let Some(entry) = self.library.get(id) {
                items.push(entry.to_cloud_put_item(false));
            } else if let Some(cached) = self.pending_cloud_push_items.get(id) {
                items.push(cached.clone());
            }
        }
        items
    }

    /// Resilient Two-Way Sync helper: pushes a library add/remove/progress change (plus any
    /// previously failed retries queued in `pending_cloud_push_ids`) to Stremio Cloud
    /// (`datastorePut`) in the background, keeping IDs queued if a transient network error occurs.
    fn push_entry_to_stremio_cloud(
        &mut self,
        entry: &LibraryEntry,
        removed: bool,
        cx: &mut Context<Self>,
    ) {
        if self.demo_showcase || !self.session.is_authenticated() {
            return;
        }
        let auth_key = self.session.auth_key.clone();
        let client = self.client.clone();
        let primary_item = entry.to_cloud_put_item(removed);
        let primary_id = primary_item.id.clone();

        let mut batch_map: HashMap<String, CloudLibraryPutItem> = HashMap::new();
        for item in self.collect_pending_cloud_put_items() {
            batch_map.insert(item.id.clone(), item);
        }
        batch_map.insert(primary_id, primary_item);
        let batch: Vec<CloudLibraryPutItem> = batch_map.into_values().collect();
        let batch_for_retry = batch.clone();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let push_res = crate::tokio_handle()
                .spawn(async move {
                    for chunk in batch.chunks(40) {
                        client.push_cloud_library_items(&auth_key, chunk).await?;
                    }
                    Ok::<(), anyhow::Error>(())
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                match push_res {
                    Ok(Ok(())) => {
                        for item in &batch_for_retry {
                            app.pending_cloud_push_ids.remove(&item.id);
                            app.pending_cloud_push_items.remove(&item.id);
                        }
                        let ts = chrono::Local::now().format("%H:%M").to_string();
                        app.last_cloud_push_status =
                            Some(format!("Buluta kaydedildi ({ts})"));
                    }
                    Ok(Err(_)) | Err(_) => {
                        for item in batch_for_retry {
                            let id = item.id.clone();
                            app.pending_cloud_push_ids.insert(id.clone());
                            app.pending_cloud_push_items.insert(id, item);
                        }
                        app.last_cloud_push_status = Some(format!(
                            "{} değişiklik kuyrukta (yeniden denenecek)",
                            app.pending_cloud_push_ids.len()
                        ));
                    }
                }
                if matches!(app.route, Route::Settings) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Bulk-pushes every non-empty library entry (and any queued removals) to Stremio Cloud
    /// in chunks of 40 via `datastorePut`, clearing `pending_cloud_push_ids` on success.
    pub fn push_all_to_stremio_cloud(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.show_toast("Demo modunda bulut yazımı devre dışı", false, cx);
            return;
        }
        if !self.session.is_authenticated() {
            self.show_toast("Önce Stremio hesabınıza giriş yapın", true, cx);
            return;
        }
        if self.cloud_push_busy {
            return;
        }

        let mut items_map: HashMap<String, CloudLibraryPutItem> = HashMap::new();
        for (id, item) in &self.pending_cloud_push_items {
            if self.pending_cloud_push_ids.contains(id) {
                items_map.insert(id.clone(), item.clone());
            }
        }
        for entry in self.library.entries.values() {
            if !entry.id.trim().is_empty() {
                let put = entry.to_cloud_put_item(false);
                items_map.insert(put.id.clone(), put);
            }
        }
        let items: Vec<CloudLibraryPutItem> = items_map.into_values().collect();
        let total = items.len();
        if total == 0 {
            self.pending_cloud_push_ids.clear();
            self.pending_cloud_push_items.clear();
            self.last_cloud_push_status = Some("Gönderilecek kütüphane kaydı yok".to_string());
            self.show_toast("Stremio Bulutuna yedeklendi (0 kayıt)", false, cx);
            return;
        }

        self.cloud_push_busy = true;
        self.last_cloud_push_status =
            Some(format!("Stremio Bulutuna gönderiliyor ({total} kayıt)..."));
        cx.notify();

        let auth_key = self.session.auth_key.clone();
        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move {
                    for chunk in items.chunks(40) {
                        client.push_cloud_library_items(&auth_key, chunk).await?;
                    }
                    Ok::<usize, anyhow::Error>(total)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.cloud_push_busy = false;
                match res {
                    Ok(Ok(count)) => {
                        app.pending_cloud_push_ids.clear();
                        app.pending_cloud_push_items.clear();
                        app.config.mark_stremio_synced();
                        app.persist_config_async();
                        let msg = format!("Stremio Bulutuna yedeklendi ({count} kayıt)");
                        app.last_cloud_push_status = Some(msg.clone());
                        app.show_toast(msg, false, cx);
                    }
                    Ok(Err(err)) => {
                        let msg = format!("Bulut yedekleme hatası: {err}");
                        app.last_cloud_push_status = Some(msg.clone());
                        app.show_toast(msg, true, cx);
                    }
                    Err(err) => {
                        let msg = format!("Bulut yedekleme görevi hatası: {err}");
                        app.last_cloud_push_status = Some(msg.clone());
                        app.show_toast(msg, true, cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Lazily enriches missing `year`, `imdb_rating`, and `background` for synced Stremio items
    /// via Cinemeta in bounded chunks so the network is never flooded.
    pub fn enrich_missing_library_metadata(&mut self, cx: &mut Context<Self>) {
        if self.stremio_enrich_busy {
            return;
        }
        let targets = self.library.entries_needing_enrichment(20);
        if targets.is_empty() {
            return;
        }
        self.stremio_enrich_busy = true;
        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.enrich_missing_library_meta(&targets, 20).await })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.stremio_enrich_busy = false;
                if let Ok(patches) = res {
                    let count = app.library.apply_enrichment_patches(&patches);
                    if count > 0 {
                        app.persist_library_async();
                        app.refresh_taste_recommendations(cx);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub fn logout_stremio(&mut self, cx: &mut Context<Self>) {
        self.session.logout_to_guest();
        self.persist_session_async();
        self.invalidate_next_episode_prefetch();
        self.health_results.clear();
        self.pending_cloud_push_ids.clear();
        self.pending_cloud_push_items.clear();
        self.cloud_push_busy = false;
        self.last_cloud_push_status = None;
        self.login_message = Some("Misafir Moduna geçildi.".to_string());
        self.show_toast("Hesaptan çıkıldı · Misafir Modu aktif", false, cx);
    }

    fn upsert_addon_dedup_id_and_url(&mut self, addon: crate::api::stremio::InstalledAddon) {
        let new_id = addon.id.trim().to_ascii_lowercase();
        let new_url = addon.transport_url.trim().trim_end_matches('/').to_ascii_lowercase();
        if !new_id.is_empty() {
            // Upgrade cleanly without duplicates (e.g. Torrentio Lite -> Torrentio sharing manifest id)
            self.session.addons.retain(|existing| {
                let ex_url = existing
                    .transport_url
                    .trim()
                    .trim_end_matches('/')
                    .to_ascii_lowercase();
                if ex_url == new_url {
                    return true;
                }
                !existing.id.trim().eq_ignore_ascii_case(&new_id)
            });
        }
        self.session.add_or_update_addon(addon);
    }

    pub fn set_addons_tab(&mut self, tab: AddonCatalogTab, cx: &mut Context<Self>) {
        self.addons_tab = tab;
        self.addons_scroll.reset();
        if tab != AddonCatalogTab::Installed
            && self.addons_catalog_bundle.fetched_at.is_none()
            && !self.addons_catalog_loading
        {
            self.refresh_addon_catalog(false, cx);
        } else {
            cx.notify();
        }
    }

    pub fn set_addons_category(&mut self, category: AddonCatalogCategory, cx: &mut Context<Self>) {
        self.addons_category = category;
        self.addons_scroll.reset();
        cx.notify();
    }

    pub fn refresh_addon_catalog(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        if self.addons_catalog_loading && !force_refresh {
            return;
        }
        self.addons_catalog_gen = self.addons_catalog_gen.wrapping_add(1);
        let gen = self.addons_catalog_gen;
        self.addons_catalog_loading = true;
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_addon_catalog_bundle(force_refresh).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.addons_catalog_gen != gen {
                    return;
                }
                app.addons_catalog_loading = false;
                if let Ok(Ok(bundle)) = res {
                    app.addons_catalog_bundle = bundle;
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install_catalog_addon(&mut self, transport_url: String, cx: &mut Context<Self>) {
        let trimmed = transport_url.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let key = trimmed.to_ascii_lowercase();
        if !self.addons_installing_urls.insert(key.clone()) {
            return;
        }
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_addon_manifest(&trimmed).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.addons_installing_urls.remove(&key);
                match res {
                    Ok(Ok(addon)) => {
                        let name = addon.name.clone();
                        app.upsert_addon_dedup_id_and_url(addon);
                        app.persist_session_async();
                        app.invalidate_next_episode_prefetch();
                        app.show_toast(format!("Eklenti kuruldu: {name}"), false, cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("Eklenti kurulamadı: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Kurulum görevi hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn uninstall_addon_by_url(&mut self, transport_url: String, cx: &mut Context<Self>) {
        let target_norm = transport_url
            .trim()
            .trim_end_matches('/')
            .to_ascii_lowercase();
        let matched_exact = self
            .session
            .addons
            .iter()
            .find(|a| {
                a.transport_url
                    .trim()
                    .trim_end_matches('/')
                    .to_ascii_lowercase()
                    == target_norm
            })
            .map(|a| a.transport_url.clone())
            .unwrap_or(transport_url);
        self.remove_addon(matched_exact, cx);
    }

    pub fn open_addon_configure_page(&mut self, configure_url: String, cx: &mut Context<Self>) {
        if !is_safe_browser_url(&configure_url) {
            self.show_toast("Geçersiz eklenti yapılandırma bağlantısı", true, cx);
            return;
        }
        open_url_in_browser(&configure_url);
        self.show_toast(
            "Eklenti yapılandırma sayfası tarayıcıda açılıyor...",
            false,
            cx,
        );
    }

    /// Installs all 8 verified zero-config Starter Pack addons in parallel, upgrading any
    /// `Torrentio Lite` entry to full `Torrentio` cleanly with zero duplicates.
    pub fn install_starter_addon_pack(&mut self, cx: &mut Context<Self>) {
        if self.starter_pack_installing {
            return;
        }
        let starter_entries: Vec<crate::api::stremio::AddonCatalogEntry> = curated_featured_addons()
            .into_iter()
            .filter(|e| e.starter_pack)
            .collect();
        if starter_entries.is_empty() {
            return;
        }
        let total = starter_entries.len();
        self.starter_pack_installing = true;
        for entry in &starter_entries {
            self.addons_installing_urls
                .insert(entry.transport_url.trim().to_ascii_lowercase());
        }
        self.show_toast(
            format!("Başlangıç Paketi kuruluyor ({total} eklenti)..."),
            false,
            cx,
        );

        let client = self.client.clone();
        let urls_to_clear: Vec<String> = starter_entries
            .iter()
            .map(|e| e.transport_url.trim().to_ascii_lowercase())
            .collect();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let fetched = crate::tokio_handle()
                .spawn(async move {
                    let futs = starter_entries.into_iter().map(|entry| {
                        let c = client.clone();
                        async move { c.fetch_addon_manifest(&entry.transport_url).await.ok() }
                    });
                    futures::future::join_all(futs).await
                })
                .await
                .unwrap_or_default();

            let _ = this.update(cx, |app, cx| {
                app.starter_pack_installing = false;
                for k in urls_to_clear {
                    app.addons_installing_urls.remove(&k);
                }
                let mut ok_count = 0usize;
                for addon_opt in fetched {
                    if let Some(addon) = addon_opt {
                        app.upsert_addon_dedup_id_and_url(addon);
                        ok_count += 1;
                    }
                }
                if ok_count > 0 {
                    app.persist_session_async();
                    app.invalidate_next_episode_prefetch();
                    app.show_toast(
                        format!("Başlangıç Paketi kuruldu ({ok_count}/{total} eklenti)"),
                        false,
                        cx,
                    );
                } else {
                    app.show_toast(
                        "Başlangıç Paketi eklentilerine erişilemedi",
                        true,
                        cx,
                    );
                }
            });
        })
        .detach();
    }

    pub fn install_custom_addon(&mut self, cx: &mut Context<Self>) {
        let raw_url = self.custom_addon_url.trim().to_string();
        if raw_url.is_empty() || self.addon_install_busy {
            return;
        }
        self.addon_install_busy = true;
        cx.notify();

        let client = self.client.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn(async move { client.fetch_addon_manifest(&raw_url).await })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.addon_install_busy = false;
                match res {
                    Ok(Ok(addon)) => {
                        let name = addon.name.clone();
                        app.session.add_or_update_addon(addon);
                        app.persist_session_async();
                        app.invalidate_next_episode_prefetch();
                        app.custom_addon_url.clear();
                        app.active_input = ActiveInput::None;
                        app.show_toast(format!("Eklenti kuruldu: {name}"), false, cx);
                    }
                    Ok(Err(err)) => {
                        app.show_toast(format!("Manifest doğrulanamadı: {err}"), true, cx);
                    }
                    Err(err) => {
                        app.show_toast(format!("Kurulum hatası: {err}"), true, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn toggle_addon_enabled(&mut self, transport_url: String, cx: &mut Context<Self>) {
        if let Some(addon) = self
            .session
            .addons
            .iter_mut()
            .find(|a| a.transport_url.eq_ignore_ascii_case(&transport_url))
        {
            addon.enabled = !addon.enabled;
            self.persist_session_async();
            self.invalidate_next_episode_prefetch();
            cx.notify();
        }
    }

    pub fn remove_addon(&mut self, transport_url: String, cx: &mut Context<Self>) {
        if self.session.remove_addon(&transport_url) {
            self.persist_session_async();
            self.invalidate_next_episode_prefetch();
            self.health_results
                .retain(|r| !r.transport_url.eq_ignore_ascii_case(&transport_url));
            self.show_toast("Eklenti kaldırıldı", false, cx);
        }
    }

    // ========================================================================
    // SETTINGS, LIVE THEMES, SCALES, DISK CACHE STATS & JSON BACKUP
    // ========================================================================

    pub fn select_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.settings_tab = tab;
        self.settings_scroll.reset();
        if tab == SettingsTab::AiSubtitles {
            self.refresh_local_ai_status_async(cx);
        } else if tab == SettingsTab::BackupSystem {
            self.refresh_disk_cache_stats(cx);
            self.refresh_portable_backup_stats(cx);
            if !self.demo_showcase {
                self.refresh_runtime_health_async(cx);
            }
        }
        cx.notify();
    }

    pub fn open_settings_tab(&mut self, tab: SettingsTab, cx: &mut Context<Self>) {
        self.navigate(Route::Settings, cx);
        self.select_settings_tab(tab, cx);
    }

    pub fn ram_image_cache_len(&self, cx: &App) -> usize {
        self.image_cache.read(cx).len()
    }

    pub fn refresh_disk_cache_stats(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(crate::disk_image_cache_stats)
                .await;
            if let Ok(stats) = res {
                let _ = this.update(cx, |app, cx| {
                    app.disk_cache_stats = Some(stats);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn clear_all_image_caches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ram_evicted = self.image_cache.update(cx, |cache, cx| {
            let before = cache.len();
            cache.clear_all(window, cx);
            before
        });
        self.cache_clear_msg = Some("Önbellek temizleniyor...".to_string());
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(|| {
                    let cleared = crate::clear_disk_image_cache();
                    let stats = crate::disk_image_cache_stats();
                    (cleared, stats)
                })
                .await;

            let _ = this.update(cx, |app, cx| match res {
                Ok((Ok((files, bytes)), stats)) => {
                    app.disk_cache_stats = Some(stats);
                    let mb = bytes as f64 / (1024.0 * 1024.0);
                    let msg = format!(
                        "Önbellek temizlendi ({files} dosya · {mb:.1} MB disk · {ram_evicted} GPU)"
                    );
                    app.cache_clear_msg = Some(msg.clone());
                    app.show_toast(msg, false, cx);
                }
                Ok((Err(err), stats)) => {
                    app.disk_cache_stats = Some(stats);
                    let msg = format!("Önbellek temizlenemedi: {err}");
                    app.cache_clear_msg = Some(msg.clone());
                    app.show_toast(msg, true, cx);
                }
                Err(err) => {
                    let msg = format!("Önbellek temizleme hatası: {err}");
                    app.cache_clear_msg = Some(msg.clone());
                    app.show_toast(msg, true, cx);
                }
            });
        })
        .detach();
    }

    pub fn set_theme(&mut self, theme: ThemeId, cx: &mut Context<Self>) {
        self.config.theme = theme;
        self.persist_config_async();
        self.show_toast(format!("Tema: {}", theme.label_tr()), false, cx);
    }

    pub fn set_scale(&mut self, scale: UiScale, cx: &mut Context<Self>) {
        self.config.scale = scale;
        self.persist_config_async();
        self.show_toast(format!("Arayüz Ölçeği: {}", scale.label_tr()), false, cx);
    }

    pub fn cycle_theme(&mut self, cx: &mut Context<Self>) {
        let next = next_theme(self.config.theme);
        self.set_theme(next, cx);
    }

    pub fn cycle_scale(&mut self, cx: &mut Context<Self>) {
        let next = next_scale(self.config.scale);
        self.set_scale(next, cx);
    }

    pub fn update_config(&mut self, f: impl FnOnce(&mut AppConfig), cx: &mut Context<Self>) {
        let prev_profile = self.config.stream_profile;
        let prev_lang = self.config.preferred_lang;
        let prev_debrid = self.config.has_debrid;
        let prev_server_url = self.config.streaming_server_url.clone();
        f(&mut self.config);
        self.config.sanitize();
        // P2 #11: Rebuild StreamingBridge immediately whenever streaming_server_url changes!
        if self.config.streaming_server_url != prev_server_url {
            self.streaming_bridge =
                StreamingBridge::with_base_url(&self.config.streaming_server_url);
            self.server_health = None;
            self.server_health_checked_at = None;
        }
        let stream_prefs_changed = self.config.stream_profile != prev_profile
            || self.config.preferred_lang != prev_lang
            || self.config.has_debrid != prev_debrid;
        if stream_prefs_changed {
            self.invalidate_next_episode_prefetch();
        }
        if stream_prefs_changed && !self.stream_report.streams.is_empty() {
            let vid = self.selected_video_id.clone().unwrap_or_default();
            let meta_id = self
                .detail_meta
                .as_ref()
                .or(self.now_playing_meta.as_ref())
                .map(|m| m.id.clone())
                .unwrap_or_default();
            let prefer_bg = self.current_preferred_binge_group(&meta_id);
            let rank_ctx = self.build_rank_context_for(&vid, prefer_bg);
            self.stream_rank = rank_streams_with_context(
                &self.stream_report.streams,
                self.config.stream_profile,
                self.config.preferred_lang,
                self.config.has_debrid,
                &rank_ctx,
            );
            self.stream_data_version = self.stream_data_version.wrapping_add(1);
        }
        self.persist_config_async();
        cx.notify();
    }

    pub fn refresh_portable_backup_stats(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.portable_backup_snapshot_count = 0;
            return;
        }
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let count = crate::tokio_handle()
                .spawn_blocking(|| count_portable_snapshots(&portable_backup_dir()))
                .await
                .unwrap_or(0);
            let _ = this.update(cx, |app, cx| {
                if app.portable_backup_snapshot_count != count {
                    app.portable_backup_snapshot_count = count;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn export_backup(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.show_toast("Demo modunda yerel yedek yazılmaz", false, cx);
            return;
        }
        let cfg_snapshot = self.config.clone();
        let lib_snapshot = self.library.clone();
        let count = lib_snapshot.entries.len();
        self.backup_status = Some("JSON + CSV yedeği dışa aktarılıyor...".to_string());
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(move || -> anyhow::Result<(std::path::PathBuf, usize)> {
                    let csv_path = portable_csv_export_path();
                    let json_path = mirror_portable_backup(&cfg_snapshot, &lib_snapshot)?;
                    export_library_csv_to_file(&csv_path, &lib_snapshot)?;
                    let snap_count = count_portable_snapshots(&portable_backup_dir());
                    Ok((json_path, snap_count))
                })
                .await;

            let _ = this.update(cx, |app, cx| match res {
                Ok(Ok((json_path, snap_count))) => {
                    app.portable_backup_snapshot_count = snap_count;
                    let msg = format!(
                        "Yedeklendi: {} + CSV ({count} kayıt · {snap_count} anlık görüntü)",
                        json_path.display()
                    );
                    app.backup_status = Some(msg);
                    app.show_toast(
                        format!("JSON + CSV yedeği Belgeler\\AetherPlayer klasörüne kaydedildi ({count} kayıt)"),
                        false,
                        cx,
                    );
                }
                Ok(Err(err)) => {
                    app.backup_status = Some(format!("Yedekleme hatası: {err}"));
                    app.show_toast(format!("Yedekleme hatası: {err}"), true, cx);
                }
                Err(err) => {
                    app.backup_status = Some(format!("Yedekleme görevi hatası: {err}"));
                    app.show_toast(format!("Yedekleme görevi hatası: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    pub fn import_latest_backup(&mut self, cx: &mut Context<Self>) {
        self.backup_status = Some("En güncel yedek okunuyor...".to_string());
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let res = crate::tokio_handle()
                .spawn_blocking(|| {
                    let portable_path = portable_latest_backup_path();
                    let legacy_path = app_data_dir().join("aether-backup-latest.json");
                    let path = if portable_path.is_file() {
                        portable_path
                    } else {
                        legacy_path
                    };
                    let backup = import_backup_from_file(&path)?;
                    Ok::<(std::path::PathBuf, crate::core::library::AetherBackup), anyhow::Error>(
                        (path, backup),
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| match res {
                Ok(Ok((path, backup))) => {
                    let prev_api_key = app.config.ai_sub.api_key.clone();
                    let prev_sync = app.config.last_stremio_sync;
                    let prev_server_url = app.config.streaming_server_url.clone();
                    app.config = backup.config;
                    if app.config.ai_sub.api_key.trim().is_empty() && !prev_api_key.trim().is_empty()
                    {
                        app.config.ai_sub.api_key = prev_api_key;
                    }
                    app.config.last_stremio_sync = match (prev_sync, app.config.last_stremio_sync) {
                        (Some(a), Some(b)) => Some(a.max(b)),
                        (a, b) => a.or(b),
                    };
                    app.config.sanitize();
                    if app.config.streaming_server_url != prev_server_url {
                        app.streaming_bridge =
                            StreamingBridge::with_base_url(&app.config.streaming_server_url);
                        app.server_health = None;
                        app.server_health_checked_at = None;
                    }
                    app.persist_config_async();

                    let merged = app.library.merge_from_backup(backup.library);
                    app.persist_library_async();
                    app.refresh_taste_recommendations(cx);
                    app.refresh_calendar_schedule(false, cx);

                    let total = app.library.entries.len();
                    app.backup_status = Some(format!(
                        "Akıllı geri yükleme tamamlandı: {} ({merged} birleştirildi · toplam {total} kayıt)",
                        path.display()
                    ));
                    app.show_toast(
                        format!("Yedek akıllı olarak birleştirildi ({merged} kayıt · toplam {total})"),
                        false,
                        cx,
                    );
                    if app.session.is_authenticated() && !app.demo_showcase {
                        app.push_all_to_stremio_cloud(cx);
                    }
                }
                Ok(Err(err)) => {
                    app.backup_status = Some(format!("İçe aktarma hatası: {err}"));
                    app.show_toast(format!("Yedek bulunamadı veya geçersiz: {err}"), true, cx);
                }
                Err(err) => {
                    app.backup_status = Some(format!("İçe aktarma görevi hatası: {err}"));
                    app.show_toast(format!("İçe aktarma görevi hatası: {err}"), true, cx);
                }
            });
        })
        .detach();
    }

    pub fn open_backup_folder(&mut self, cx: &mut Context<Self>) {
        if self.demo_showcase {
            self.show_toast("Demo modunda yedek klasörü açılmaz", false, cx);
            return;
        }
        let dir = portable_backup_dir();
        if let Err(err) = std::fs::create_dir_all(&dir) {
            self.show_toast(format!("Yedek klasörü oluşturulamadı: {err}"), true, cx);
            return;
        }

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            let _ = std::process::Command::new("explorer.exe")
                .arg(&dir)
                .creation_flags(CREATE_NO_WINDOW)
                .spawn();
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&dir).spawn();
        }
        self.show_toast("Yedek klasörü açılıyor...", false, cx);
    }

    // ========================================================================
    // COMMAND PALETTE, KEYBOARD INPUT & QUIET APPLE OSD TOAST
    // ========================================================================

    fn is_ai_config_input(input: ActiveInput) -> bool {
        matches!(
            input,
            ActiveInput::AiApiKey | ActiveInput::AiModel | ActiveInput::AiBaseUrl
        )
    }

    fn sync_ai_config_after_edit(&mut self, sanitize_url: bool) {
        if sanitize_url || self.active_input != ActiveInput::AiBaseUrl {
            self.config.ai_sub.sanitize();
        } else {
            self.config.ai_sub.api_key = self.config.ai_sub.api_key.trim().to_string();
            self.config.ai_sub.model = self.config.ai_sub.model.trim().to_string();
        }
        self.ai_sub_needs_setup = false;
        self.ai_test_status = None;
        self.persist_config_async();
    }

    pub fn focus_input(
        &mut self,
        target: ActiveInput,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if Self::is_ai_config_input(self.active_input) && self.active_input != target {
            self.config.ai_sub.sanitize();
            self.persist_config_async();
        }
        self.active_input = target;
        self.input_select_all = false;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Clears the text field for `target` while keeping focus on that field (used by
    /// `render_pro_text_input`'s circular `X` button).
    pub fn clear_input_field(
        &mut self,
        target: ActiveInput,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.input_select_all = false;
        match target {
            ActiveInput::TopSearch => {
                self.clear_search(cx);
                self.active_input = ActiveInput::TopSearch;
                if let Some(w) = window {
                    w.focus(&self.focus_handle, cx);
                }
                cx.notify();
                return;
            }
            ActiveInput::DiscoverTopic => self.discover_custom_topic.clear(),
            ActiveInput::CommandPalette => {
                self.palette_query.clear();
                self.palette_selected = 0;
            }
            ActiveInput::NewCollection => self.new_collection_input.clear(),
            ActiveInput::LoginEmail => self.login_email.clear(),
            ActiveInput::LoginPassword => self.login_password.clear(),
            ActiveInput::CustomAddonUrl => self.custom_addon_url.clear(),
            ActiveInput::AddonsCatalogSearch => self.addons_catalog_search.clear(),
            ActiveInput::LibrarySearch => self.library_filter.query.clear(),
            ActiveInput::AiApiKey => {
                self.config.ai_sub.api_key.clear();
                self.sync_ai_config_after_edit(false);
            }
            ActiveInput::AiModel => {
                self.config.ai_sub.model.clear();
                self.sync_ai_config_after_edit(false);
            }
            ActiveInput::AiBaseUrl => {
                self.config.ai_sub.base_url.clear();
                self.sync_ai_config_after_edit(false);
            }
            ActiveInput::None => return,
        }
        self.active_input = target;
        if let Some(w) = window {
            w.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.close_palette(cx);
        } else {
            self.close_hover_stage(cx);
            self.stop_preview_trailer(Some(window), cx);
            self.palette_open = true;
            self.palette_query.clear();
            self.palette_selected = 0;
            self.active_input = ActiveInput::CommandPalette;
            self.input_select_all = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub fn close_palette(&mut self, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.input_select_all = false;
        if self.active_input == ActiveInput::CommandPalette {
            self.active_input = ActiveInput::None;
        }
        cx.notify();
    }

    pub fn show_toast(&mut self, msg: impl Into<String>, is_error: bool, cx: &mut Context<Self>) {
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let gen = self.toast_gen;
        self.toast_message = Some(msg.into());
        self.toast_is_error = is_error;
        cx.notify();

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut gpui::AsyncApp| {
            let _ = crate::tokio_handle()
                .spawn(async {
                    tokio::time::sleep(Duration::from_millis(3400)).await;
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.toast_gen == gen {
                    app.toast_message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_active_input_edited(&mut self, sanitize_ai_url: bool, cx: &mut Context<Self>) {
        if Self::is_ai_config_input(self.active_input) {
            self.sync_ai_config_after_edit(sanitize_ai_url);
        }
        if self.active_input == ActiveInput::TopSearch {
            self.search_selected_idx = None;
            self.trigger_search(cx);
        } else {
            cx.notify();
        }
    }

    fn handle_active_text_input_key(
        &mut self,
        event: &KeyDownEvent,
        ctrl_shortcut: bool,
        allow_printable: bool,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();

        if key == "tab" {
            self.input_select_all = false;
            if Self::is_ai_config_input(self.active_input) {
                self.config.ai_sub.sanitize();
                self.persist_config_async();
            }
            match self.active_input {
                ActiveInput::LoginEmail => self.active_input = ActiveInput::LoginPassword,
                ActiveInput::LoginPassword => self.active_input = ActiveInput::LoginEmail,
                ActiveInput::AiModel => {
                    self.active_input =
                        if self.config.ai_sub.provider == AiSubtitleProvider::Ollama {
                            ActiveInput::AiBaseUrl
                        } else {
                            ActiveInput::AiApiKey
                        };
                }
                ActiveInput::AiApiKey => {
                    self.active_input = if matches!(
                        self.config.ai_sub.provider,
                        AiSubtitleProvider::Ollama
                            | AiSubtitleProvider::OpenAiCompatible
                            | AiSubtitleProvider::Auto
                    ) {
                        ActiveInput::AiBaseUrl
                    } else {
                        ActiveInput::AiModel
                    };
                }
                ActiveInput::AiBaseUrl => self.active_input = ActiveInput::AiModel,
                _ => {}
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Keyboard result navigation on `Route::Search` (`Up` / `Down`)
        if self.active_input == ActiveInput::TopSearch
            && matches!(self.route, Route::Search)
            && !ctrl_shortcut
            && (key == "down" || key == "up")
        {
            self.ensure_view_caches();
            let len = self.cached_search_filtered.len();
            if len > 0 {
                self.search_selected_idx = Some(match (key, self.search_selected_idx) {
                    ("down", None) => 0,
                    ("down", Some(i)) => (i + 1) % len,
                    ("up", None) | ("up", Some(0)) => len - 1,
                    ("up", Some(i)) => i - 1,
                    _ => 0,
                });
                self.input_select_all = false;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }

        if key == "enter" {
            self.input_select_all = false;
            match self.active_input {
                ActiveInput::TopSearch => {
                    self.ensure_view_caches();
                    if let Some(idx) = self.search_selected_idx {
                        if let Some(item) = self.cached_search_filtered.get(idx).cloned() {
                            self.search_selected_idx = None;
                            self.open_detail(item.media_type, item.id, cx);
                            cx.stop_propagation();
                            return;
                        }
                    }
                    self.trigger_search_immediate(cx);
                }
                ActiveInput::DiscoverTopic => self.apply_discover_custom_topic(cx),
                ActiveInput::NewCollection => self.create_library_collection(cx),
                ActiveInput::LoginEmail => {
                    self.active_input = ActiveInput::LoginPassword;
                    cx.notify();
                }
                ActiveInput::LoginPassword => self.submit_stremio_login(cx),
                ActiveInput::CustomAddonUrl => self.install_custom_addon(cx),
                ActiveInput::AddonsCatalogSearch => {
                    self.active_input = ActiveInput::None;
                    cx.notify();
                }
                ActiveInput::LibrarySearch => {
                    self.active_input = ActiveInput::None;
                    cx.notify();
                }
                ActiveInput::AiApiKey | ActiveInput::AiModel | ActiveInput::AiBaseUrl => {
                    self.sync_ai_config_after_edit(true);
                    self.active_input = ActiveInput::None;
                    cx.notify();
                }
                _ => {}
            }
            cx.stop_propagation();
            return;
        }

        if ctrl_shortcut && key.eq_ignore_ascii_case("a") {
            if !self.active_input_text().is_empty() {
                self.input_select_all = true;
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }

        if ctrl_shortcut && key.eq_ignore_ascii_case("c") {
            let text = self.active_input_text().to_string();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            cx.stop_propagation();
            return;
        }

        if ctrl_shortcut && key.eq_ignore_ascii_case("x") {
            let text = self.active_input_text().to_string();
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.active_input_mut().clear();
                self.input_select_all = false;
                self.on_active_input_edited(true, cx);
            }
            cx.stop_propagation();
            return;
        }

        if ctrl_shortcut && key.eq_ignore_ascii_case("v") {
            if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                if self.input_select_all {
                    self.active_input_mut().clear();
                    self.input_select_all = false;
                }
                self.active_input_mut().push_str(&clean);
                self.on_active_input_edited(true, cx);
            }
            cx.stop_propagation();
            return;
        }

        if key == "backspace" {
            if self.input_select_all {
                self.active_input_mut().clear();
                self.input_select_all = false;
            } else if ctrl_shortcut {
                delete_prev_word(self.active_input_mut());
            } else {
                self.active_input_mut().pop();
            }
            self.on_active_input_edited(false, cx);
            cx.stop_propagation();
            return;
        }

        if key == "delete" {
            if self.input_select_all {
                self.active_input_mut().clear();
                self.input_select_all = false;
                self.on_active_input_edited(false, cx);
            }
            cx.stop_propagation();
            return;
        }

        if allow_printable {
            if let Some(ch) = extract_printable_input(ks) {
                if self.input_select_all {
                    self.active_input_mut().clear();
                    self.input_select_all = false;
                }
                self.active_input_mut().push_str(&ch);
                self.on_active_input_edited(false, cx);
                cx.stop_propagation();
            }
        }
    }

    fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &event.keystroke;
        let key = ks.key.as_str();
        // Turkish / European Windows AltGr sends `control && alt && !platform`.
        // Separate AltGr from genuine Ctrl shortcuts so `@, #, $, ₺, €, [, ], {, }, \, |, ~` always type!
        let is_altgr = ks.modifiers.control && ks.modifiers.alt && !ks.modifiers.platform;
        let ctrl_shortcut = (ks.modifiers.control && !ks.modifiers.alt) || ks.modifiers.platform;
        let allow_printable = event.prefer_character_input || is_altgr || !ctrl_shortcut;

        // Global Ctrl+K Command Palette toggle
        if ctrl_shortcut && key.eq_ignore_ascii_case("k") {
            self.toggle_palette(window, cx);
            cx.stop_propagation();
            return;
        }

        // Escape dismisses pending bootstrap -> person drawer -> libmpv guide -> palette -> dropdowns -> inputs -> hover -> preview -> popovers -> Fullscreen/Player -> Detail
        if key == "escape" {
            let had_blocking_bootstrap = self.pending_playback_after_bootstrap.is_some()
                || matches!(
                    self.bootstrap_state,
                    FirstRunBootstrapState::Running {
                        blocks_playback: true,
                        ..
                    }
                );
            if had_blocking_bootstrap {
                self.clear_pending_playback_after_bootstrap();
                if matches!(self.route, Route::Player) && !self.has_active_player_video() {
                    self.exit_player_to_previous(Some(window), true, cx);
                } else {
                    cx.notify();
                }
                return;
            }
            if self.person_drawer_open {
                self.close_person_drawer(cx);
            } else if self.libmpv_guide_open {
                self.close_libmpv_guide(cx);
            } else if self.palette_open {
                self.close_palette(cx);
            } else if self.open_dropdown != OpenDropdown::None {
                self.close_dropdown(cx);
            } else if self.active_input != ActiveInput::None {
                if self.active_input == ActiveInput::TopSearch
                    && matches!(self.route, Route::Search)
                    && !self.search_query.is_empty()
                {
                    // First Escape clears the search query while keeping Search input ready!
                    self.clear_search(cx);
                    cx.stop_propagation();
                    return;
                }
                if Self::is_ai_config_input(self.active_input) {
                    self.config.ai_sub.sanitize();
                    self.persist_config_async();
                }
                self.active_input = ActiveInput::None;
                self.input_select_all = false;
                self.creating_collection = false;
                cx.stop_propagation();
                cx.notify();
            } else if self.hover_stage_summary.is_some() || self.hover_stage_detail.is_some() {
                self.close_hover_stage(cx);
            } else if self.preview_meta.is_some()
                || self.preview_summary.is_some()
                || self.preview_loading
            {
                self.close_quick_preview(cx);
            } else if self.any_player_popover_open() || self.xray_open {
                self.close_player_popovers(cx);
            } else if self.player_recovery_open && self.has_active_player_video() {
                self.close_player_recovery_overlay(cx);
            } else if matches!(self.route, Route::Player) {
                if self.pip_mode {
                    self.exit_pip_mode_if_active(Some(window), cx);
                } else if window.is_fullscreen() {
                    window.toggle_fullscreen();
                    self.wake_player_hud(cx);
                    self.show_player_osd("Pencere Modu", cx);
                } else {
                    self.exit_player_to_previous(Some(window), true, cx);
                }
            } else {
                match resolve_detail_escape_action(
                    &self.route,
                    self.open_dropdown,
                    self.detail_sources_open,
                ) {
                    DetailEscapeAction::CloseSourcesSheet => {
                        self.close_detail_sources(cx);
                    }
                    DetailEscapeAction::GoBack => {
                        self.go_back(cx);
                    }
                    DetailEscapeAction::CloseDropdown | DetailEscapeAction::None => {}
                }
            }
            return;
        }

        // Alt+Left / Alt+Right browser-style Back / Forward history on browse routes
        if ks.modifiers.alt && !ks.modifiers.control && !ks.modifiers.platform && !matches!(self.route, Route::Player) {
            if key == "left" {
                self.go_back(cx);
                return;
            } else if key == "right" {
                self.go_forward(cx);
                return;
            }
        }

        // Command Palette keyboard navigation & typing
        if self.palette_open {
            let items = build_palette_items(self);
            match key {
                "up" => {
                    if !items.is_empty() {
                        self.palette_selected = if self.palette_selected == 0 {
                            items.len() - 1
                        } else {
                            self.palette_selected - 1
                        };
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    if !items.is_empty() {
                        self.palette_selected = (self.palette_selected + 1) % items.len();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    if let Some(item) = items
                        .get(self.palette_selected)
                        .or_else(|| items.first())
                        .cloned()
                    {
                        execute_palette_action(self, item.action, cx);
                        if matches!(self.route, Route::Search) {
                            window.focus(&self.focus_handle, cx);
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if ctrl_shortcut {
                        delete_prev_word(&mut self.palette_query);
                    } else {
                        self.palette_query.pop();
                    }
                    self.palette_selected = 0;
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }

            if ctrl_shortcut && key.eq_ignore_ascii_case("v") {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                    self.palette_query.push_str(&clean);
                    self.palette_selected = 0;
                    cx.notify();
                }
                cx.stop_propagation();
                return;
            }

            if allow_printable {
                if let Some(ch) = extract_printable_input(ks) {
                    self.palette_query.push_str(&ch);
                    self.palette_selected = 0;
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            return;
        }

        // Active text field input handling
        if self.active_input != ActiveInput::None {
            self.handle_active_text_input_key(event, ctrl_shortcut, allow_printable, cx);
            return;
        }

        // Quick `/` shortcut opens Search Hub cleanly on browse routes
        if !ctrl_shortcut
            && !ks.modifiers.alt
            && !matches!(self.route, Route::Player)
            && (key == "/" || ks.key_char.as_deref() == Some("/"))
        {
            self.open_search_route(Some(window), cx);
            cx.stop_propagation();
            return;
        }

        // Auto-capture typing on `Route::Search` whenever no modal blocks input (zero dead-keyboard states!)
        let modal_blocking_search = self.palette_open
            || self.person_drawer_open
            || self.libmpv_guide_open
            || self.open_dropdown == OpenDropdown::StremioEmailModal
            || self.open_dropdown == OpenDropdown::LibraryStatsModal
            || self.creating_collection;
        if matches!(self.route, Route::Search)
            && self.active_input == ActiveInput::None
            && !modal_blocking_search
        {
            let should_capture = (allow_printable && extract_printable_input(ks).is_some())
                || (key == "backspace" && !self.search_query.is_empty())
                || (ctrl_shortcut && key.eq_ignore_ascii_case("v"))
                || ((key == "down" || key == "up") && !self.search_results.is_empty())
                || (key == "enter" && !self.search_query.trim().is_empty());
            if should_capture {
                self.open_dropdown = OpenDropdown::None;
                self.active_input = ActiveInput::TopSearch;
                self.input_select_all = false;
                window.focus(&self.focus_handle, cx);
                self.handle_active_text_input_key(event, ctrl_shortcut, allow_printable, cx);
                return;
            }
        }

        // Ctrl-modified Cinema Player shortcuts (MUST sit BEFORE the `!ctrl_shortcut` block!)
        if matches!(self.route, Route::Player) && ctrl_shortcut && !ks.modifiers.alt {
            if ks.modifiers.shift && key.eq_ignore_ascii_case("s") {
                self.mpv_capture_screenshot(ScreenshotMode::Video, cx);
                return;
            }
            if !ks.modifiers.shift && key == "left" {
                self.mpv_prev_chapter(cx);
                return;
            }
            if !ks.modifiers.shift && key == "right" {
                self.mpv_next_chapter(cx);
                return;
            }
        }

        // Full Player Keyboard Shortcuts (Route::Player or active playback)
        if !ctrl_shortcut
            && !ks.modifiers.alt
            && (matches!(self.route, Route::Player)
                || self.has_active_playback_session()
                || self.player_bar_expanded)
        {
            let lower_key = key.to_ascii_lowercase();
            let key_char = ks.key_char.as_deref();
            let in_player = matches!(self.route, Route::Player);

            if in_player && (key_char == Some("?") || key == "?" || (key == "/" && ks.modifiers.shift)) {
                self.toggle_player_shortcuts_overlay(cx);
                return;
            }
            if in_player && (key_char == Some("[") || key == "[") {
                let next = (((self.mpv_state.speed - 0.25) * 4.0).round() / 4.0).clamp(0.5, 2.5);
                self.wake_player_hud(cx);
                self.mpv_set_speed(next, cx);
                return;
            }
            if in_player && (key_char == Some("]") || key == "]") {
                let next = (((self.mpv_state.speed + 0.25) * 4.0).round() / 4.0).clamp(0.5, 2.5);
                self.wake_player_hud(cx);
                self.mpv_set_speed(next, cx);
                return;
            }
            if in_player && !ks.modifiers.shift && lower_key.len() == 1 {
                if let Some(digit) = lower_key.chars().next().and_then(|c| c.to_digit(10)) {
                    if self.mpv_state.duration > 0.0 {
                        let pct = digit * 10;
                        let target = (pct as f64 / 100.0) * self.mpv_state.duration;
                        self.mpv_seek_abs(target, cx);
                        self.wake_player_hud(cx);
                        let ts =
                            format_cinema_timestamp(target, self.mpv_state.duration >= 3600.0);
                        self.show_player_osd(format!("%{pct} · {ts}"), cx);
                    }
                    return;
                }
            }

            match lower_key.as_str() {
                "space" => self.mpv_toggle_pause(cx),
                "left" if ks.modifiers.shift && in_player => self.mpv_seek_rel_coalesced(-30.0, cx),
                "right" if ks.modifiers.shift && in_player => self.mpv_seek_rel_coalesced(30.0, cx),
                "left" => self.mpv_seek_rel_coalesced(-10.0, cx),
                "right" => self.mpv_seek_rel_coalesced(10.0, cx),
                "up" if in_player => {
                    self.wake_player_hud(cx);
                    self.mpv_adjust_volume(10.0, cx);
                }
                "down" if in_player => {
                    self.wake_player_hud(cx);
                    self.mpv_adjust_volume(-10.0, cx);
                }
                "f" if in_player => {
                    self.toggle_cinema_fullscreen(window, cx);
                }
                "p" if ks.modifiers.shift && in_player => {
                    if self.prev_episode_info().is_some() {
                        self.play_prev_episode(cx);
                    }
                }
                "p" if !ks.modifiers.shift && in_player => {
                    self.toggle_pip_mode(window, cx);
                }
                "r" if !ks.modifiers.shift && in_player => {
                    self.what_did_they_say(cx);
                }
                "m" if in_player => {
                    self.mpv_toggle_mute(cx);
                }
                "a" if in_player => {
                    self.mpv_cycle_audio_track(cx);
                }
                "v" if in_player => {
                    self.mpv_toggle_sub_visibility(cx);
                }
                "z" if in_player => {
                    self.cycle_video_zoom_mode(cx);
                }
                "backspace" if in_player => {
                    self.wake_player_hud(cx);
                    self.mpv_set_speed(1.0, cx);
                }
                "e" if in_player => {
                    self.toggle_player_episodes_popover(cx);
                }
                "q" if in_player => {
                    self.toggle_player_sources_popover(cx);
                }
                "n" if in_player => {
                    if self.next_episode_info().is_some() {
                        self.play_next_episode(cx);
                    }
                }
                "t" if in_player => {
                    self.toggle_always_on_top(cx);
                }
                "d" if in_player && ks.modifiers.shift => {
                    self.mpv_toggle_night_mode_audio(cx);
                }
                "f12" if in_player && ks.modifiers.shift => {
                    self.mpv_capture_screenshot(ScreenshotMode::Subtitles, cx);
                }
                "f12" if in_player => {
                    self.mpv_capture_screenshot(ScreenshotMode::Video, cx);
                }
                "pageup" | "page_up" if in_player => {
                    self.mpv_prev_chapter(cx);
                }
                "pagedown" | "page_down" if in_player => {
                    self.mpv_next_chapter(cx);
                }
                "x" => {
                    self.toggle_cinema_xray(cx);
                }
                _ => {
                    if let Some(action) = resolve_player_sub_shader_shortcut(
                        &lower_key,
                        ks.modifiers.shift,
                        in_player,
                    ) {
                        match action {
                            PlayerSubShaderShortcut::ToggleSubStudio => {
                                self.toggle_sub_studio(cx);
                            }
                            PlayerSubShaderShortcut::CycleShaderProfile => {
                                self.cycle_shader_profile(cx);
                            }
                            PlayerSubShaderShortcut::SubDelayMinus => {
                                self.wake_player_hud(cx);
                                self.mpv_adjust_sub_delay(-0.25, cx);
                            }
                            PlayerSubShaderShortcut::SubDelayPlus => {
                                self.wake_player_hud(cx);
                                self.mpv_adjust_sub_delay(0.25, cx);
                            }
                        }
                    }
                }
            }
        }
    }

    fn active_input_text(&self) -> &str {
        match self.active_input {
            ActiveInput::TopSearch => &self.search_query,
            ActiveInput::DiscoverTopic => &self.discover_custom_topic,
            ActiveInput::CommandPalette => &self.palette_query,
            ActiveInput::NewCollection => &self.new_collection_input,
            ActiveInput::LoginEmail => &self.login_email,
            ActiveInput::LoginPassword => &self.login_password,
            ActiveInput::CustomAddonUrl => &self.custom_addon_url,
            ActiveInput::AddonsCatalogSearch => &self.addons_catalog_search,
            ActiveInput::LibrarySearch => &self.library_filter.query,
            ActiveInput::AiApiKey => &self.config.ai_sub.api_key,
            ActiveInput::AiModel => &self.config.ai_sub.model,
            ActiveInput::AiBaseUrl => &self.config.ai_sub.base_url,
            ActiveInput::None => "",
        }
    }

    fn active_input_mut(&mut self) -> &mut String {
        match self.active_input {
            ActiveInput::TopSearch => &mut self.search_query,
            ActiveInput::DiscoverTopic => &mut self.discover_custom_topic,
            ActiveInput::CommandPalette => &mut self.palette_query,
            ActiveInput::NewCollection => &mut self.new_collection_input,
            ActiveInput::LoginEmail => &mut self.login_email,
            ActiveInput::LoginPassword => &mut self.login_password,
            ActiveInput::CustomAddonUrl => &mut self.custom_addon_url,
            ActiveInput::AddonsCatalogSearch => &mut self.addons_catalog_search,
            ActiveInput::LibrarySearch => &mut self.library_filter.query,
            ActiveInput::AiApiKey => &mut self.config.ai_sub.api_key,
            ActiveInput::AiModel => &mut self.config.ai_sub.model,
            ActiveInput::AiBaseUrl => &mut self.config.ai_sub.base_url,
            ActiveInput::None => &mut self.search_query,
        }
    }
}

fn interleave_metas_dedup(
    a: &[MetaSummary],
    b: &[MetaSummary],
    limit: usize,
) -> Vec<MetaSummary> {
    let mut out = Vec::with_capacity(limit.min(a.len() + b.len()));
    let mut seen = HashSet::new();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        if out.len() >= limit {
            break;
        }
        if let Some(item) = a.get(i) {
            if seen.insert(item.id.clone()) {
                out.push(item.clone());
            }
        }
        if out.len() >= limit {
            break;
        }
        if let Some(item) = b.get(i) {
            if seen.insert(item.id.clone()) {
                out.push(item.clone());
            }
        }
    }
    out
}

fn extract_printable_input(ks: &gpui::Keystroke) -> Option<String> {
    if let Some(ref kc) = ks.key_char {
        if !kc.is_empty() && !kc.chars().all(|c| c.is_control()) {
            return Some(kc.clone());
        }
    }
    // Never synthesize raw key names when Alt / AltGr produced no character
    if ks.modifiers.alt {
        return None;
    }
    if ks.key == "space" {
        return Some(" ".to_string());
    }
    if ks.key.chars().count() == 1 {
        let ch = ks.key.chars().next()?;
        if !ch.is_control() {
            if ks.modifiers.shift {
                return Some(ch.to_uppercase().to_string());
            }
            return Some(ch.to_string());
        }
    }
    None
}

impl Render for AetherApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        let vp_w = vp.width.as_f32();
        let vp_h = vp.height.as_f32();
        if vp_w > 100.0 {
            self.viewport_width_px = vp_w;
        }
        if vp_h > 100.0 {
            self.viewport_height_px = vp_h;
        }

        let win_active = window.is_window_active();
        if !win_active && self.window_active {
            self.hover_armed_on_route = false;
            self.route_mouse_anchor = None;
            self.cancel_pending_hover_dwell();
        }
        self.window_active = win_active;
        // GPUI root dispatch focus recovery (guards against Alt-Tab / OS dialog focus drops)
        if win_active && !self.focus_handle.is_focused(window) {
            window.focus(&self.focus_handle, cx);
        }

        let desired_title = compute_window_title(
            &self.route,
            self.now_playing_meta.as_ref(),
            self.now_playing_episode.as_ref(),
            self.mpv_state.media_title.as_deref(),
        );
        if self.last_window_title != desired_title {
            window.set_window_title(&desired_title);
            self.last_window_title = desired_title;
        }

        let t = self.theme();
        let palette_overlay = render_command_palette(self, &t, cx);

        if matches!(self.route, Route::Player) {
            let gpu_direct = self.mpv.is_gpu_direct_surface();
            if gpu_direct {
                if !self.window_bg_transparent {
                    window.set_background_appearance(WindowBackgroundAppearance::Transparent);
                    self.window_bg_transparent = true;
                }
                // Zero-spam transition-only visibility + fixes P2 #8 `mpv_stop()` black HWND bug!
                let desired_host_visible = self.has_active_playback_session()
                    || self.mpv_state.failover.active
                    || self.trailer_loading
                    || self.detail_play_preparing;
                self.sync_video_host_visible(desired_host_visible);
            } else {
                // SW fallback: dynamically sync embedded vo=libmpv render target resolution
                let vp = window.viewport_size();
                let sf = window.scale_factor();
                let req_w = (vp.width.as_f32() * sf).round().max(64.0) as u32;
                let req_h = (vp.height.as_f32() * sf).round().max(64.0) as u32;
                let normalized = normalize_render_size(req_w, req_h);
                if normalized != self.last_synced_render_size {
                    self.last_synced_render_size = normalized;
                    self.mpv.set_render_size(normalized.0, normalized.1);
                }
                self.sync_latest_video_frame(Some(window), false, cx);
            }

            if self.person_drawer_open && self.person_drawer_scroll.step(window) {
                window.request_animation_frame();
            }
            let cinema_stage = render_cinema_player(self, &t, window, cx);
            let person_drawer_overlay = crate::ui::person_drawer::render_person_drawer(self, &t, cx);
            let error_toast = if self.toast_is_error {
                render_toast(self, &t)
            } else {
                None
            };

            return image_cache(self.image_cache.clone()).size_full().child(
                div()
                    .id("aether-app-root")
                    .track_focus(&self.focus_handle)
                    .on_key_down(cx.listener(Self::handle_key_down))
                    .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        this.handle_external_paths_drop(paths.paths(), cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Navigate(NavigationDirection::Back),
                        cx.listener(|this, _, window, cx| {
                            this.exit_player_to_previous(Some(window), true, cx);
                        }),
                    )
                    .relative()
                    .size_full()
                    .bg(if gpu_direct {
                        gpui::rgba(0x00000000)
                    } else {
                        gpui::rgb(0x000000).into()
                    })
                    .text_color(t.text_primary)
                    .overflow_hidden()
                    .child(cinema_stage)
                    .when_some(person_drawer_overlay, |el, drawer| el.child(drawer))
                    .when_some(palette_overlay, |el, overlay| el.child(overlay))
                    .when_some(error_toast, |el, toast| el.child(toast)),
            );
        }

        // Restore crisp opaque ClearType presentation on browse routes
        if self.window_bg_transparent {
            window.set_background_appearance(WindowBackgroundAppearance::Opaque);
            self.window_bg_transparent = false;
        }
        self.sync_video_host_visible(false);

        // Refresh O(1) memoized Home/Discover/Search/Detail/Library caches only when dirty
        // & advance active 120fps smooth scrolls + 160ms Hover Stage fade-in
        self.ensure_view_caches();
        crate::ui::sync_poster_card_library_ids(self.cached_in_library_ids.clone());
        let scrolls_active = self.step_smooth_scrolls(window);
        let fade_active = self.step_hover_stage_fade();
        if scrolls_active || fade_active {
            window.request_animation_frame();
        }

        // Sync inline hover trailer frame on active Window so old textures drop via window.drop_image()
        self.sync_latest_preview_frame(Some(window), false, cx);

        let main_view = match self.route {
            Route::Home => render_home(self, &t, cx),
            Route::Discover => render_discover(self, &t, cx),
            Route::Calendar => crate::ui::calendar::render_calendar(self, &t, cx),
            Route::Search => render_search(self, &t, cx),
            Route::Detail { .. } => render_detail(self, &t, cx),
            Route::Player => unreachable!("handled above"),
            Route::Library => render_library(self, &t, cx),
            Route::Addons => render_addons(self, &t, cx),
            Route::Settings => render_settings(self, &t, cx),
        };

        let companion_bar = render_player_companion(self, &t, cx);
        let dropdown_backdrop = render_dropdown_backdrop(self, cx);
        let hover_stage_overlay = render_hover_trailer_stage(self, &t, cx);
        let preview_overlay = render_preview_drawer(self, &t, cx);
        let person_drawer_overlay = crate::ui::person_drawer::render_person_drawer(self, &t, cx);
        let stremio_email_modal = render_stremio_email_modal(self, &t, cx);
        let libmpv_guide_modal = render_libmpv_guide_modal(self, &t, cx);
        let toast_overlay = render_toast(self, &t);

        image_cache(self.image_cache.clone()).size_full().child(
            div()
                .id("aether-app-root")
                .track_focus(&self.focus_handle)
                .on_key_down(cx.listener(Self::handle_key_down))
                .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    this.handle_external_paths_drop(paths.paths(), cx);
                }))
                .on_mouse_down(
                    MouseButton::Navigate(NavigationDirection::Back),
                    cx.listener(|this, _, _, cx| {
                        this.go_back(cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Navigate(NavigationDirection::Forward),
                    cx.listener(|this, _, _, cx| {
                        this.go_forward(cx);
                    }),
                )
                .on_mouse_move(cx.listener(|this, ev, window, cx| {
                    this.on_root_mouse_move(ev, window, cx);
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.on_root_mouse_up(cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.on_root_mouse_up(cx);
                    }),
                )
                .relative()
                .size_full()
                .flex()
                .flex_col()
                .bg(t.bg_base)
                .text_color(t.text_primary)
                .overflow_hidden()
                // Upper Workspace: Apple Left Sidebar + (Topbar + Main View)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .flex_row()
                        .overflow_hidden()
                        .child(render_sidebar(self, &t, cx))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .min_h_0()
                                .h_full()
                                .flex()
                                .flex_col()
                                .overflow_hidden()
                                .child(render_topbar(self, &t, cx))
                                .child(main_view),
                        ),
                )
                // Live Native libmpv Companion Bar + 3-Tab Subtitle Studio + X-Ray
                .when_some(companion_bar, |el, bar| el.child(bar))
                // Transparent light-dismiss backdrop for open floating dropdown menus (priority 1)
                .when_some(dropdown_backdrop, |el, backdrop| el.child(backdrop))
                // Big 16:9 Cinema Hover Trailer Stage overlay (760x428 live trailer + Turkish synopsis)
                .when_some(hover_stage_overlay, |el, stage| el.child(stage))
                // Apple TV+ x Stremio Quick-Preview Cinema Sheet overlay
                .when_some(preview_overlay, |el, sheet| el.child(sheet))
                // Clickable Person Filmography Slide-Over Sheet overlay
                .when_some(person_drawer_overlay, |el, drawer| el.child(drawer))
                // Centered Apple Stremio Email/Password Modal Popover
                .when_some(stremio_email_modal, |el, modal| el.child(modal))
                // Fresh-PC `libmpv-2.dll` 2-Step Setup Guide Modal
                .when_some(libmpv_guide_modal, |el, modal| el.child(modal))
                // Floating Ctrl+K Command Palette overlay
                .when_some(palette_overlay, |el, overlay| el.child(overlay))
                // Quiet bottom-center Apple OSD Toast
                .when_some(toast_overlay, |el, toast| el.child(toast)),
        )
    }
}

/// Renders the frosted `libmpv-2.dll` onboarding guide modal when video playback is
/// requested without `libmpv-2.dll` (or via `--demo-libmpv-missing`), featuring 1-click
/// automatic verified download alongside the manual offline fallback.
fn render_libmpv_guide_modal(
    app: &AetherApp,
    t: &ThemeTokens,
    cx: &mut Context<AetherApp>,
) -> Option<gpui::AnyElement> {
    if !app.libmpv_guide_open {
        return None;
    }

    let cta_hover = t.cta_bg_hover;
    let hover_control = t.bg_control_hover;

    Some(
        div()
            .id("libmpv-guide-backdrop")
            .absolute()
            .inset_0()
            .bg(t.bg_scrim)
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.close_libmpv_guide(cx);
            }))
            .child(
                div()
                    .id("libmpv-guide-card")
                    .w(t.s(660.0))
                    .max_w(gpui::relative(0.92))
                    .rounded(px(16.0))
                    .bg(t.bg_popover)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow(t.modal_shadow())
                    .p(t.s(24.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(16.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_start()
                            .justify_between()
                            .gap(t.s(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .text_size(t.s(16.5))
                                            .font_weight(gpui::FontWeight::BOLD)
                                            .text_color(t.text_primary)
                                            .child("libmpv-2.dll Kurulumu Gerekli"),
                                    )
                                    .child(
                                        div()
                                            .text_size(t.s(12.5))
                                            .text_color(t.text_secondary)
                                            .child("Donanım hızlandırmalı video oynatma için libmpv motoru tek tıkla kurulabilir."),
                                    ),
                            )
                            .child(
                                div()
                                    .id("libmpv-guide-close-btn")
                                    .w(t.s(28.0))
                                    .h(t.s(28.0))
                                    .rounded(px(7.0))
                                    .bg(t.bg_control)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_control))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.close_libmpv_guide(cx);
                                    }))
                                    .child(crate::ui::icon_close(t.s(11.0), t.text_secondary)),
                            ),
                    )
                    .child(
                        div()
                            .p(t.s(14.0))
                            .rounded(px(10.0))
                            .bg(t.bg_surface)
                            .border_1()
                            .border_color(t.border_hairline)
                            .flex()
                            .flex_col()
                            .gap(t.s(8.0))
                            .child(
                                div()
                                    .text_size(t.s(12.5))
                                    .text_color(t.text_primary)
                                    .child("1. Önerilen: 'Otomatik İndir ve Kur (~54 MB)' ile resmi SHA-256 doğrulamalı libmpv-2.dll otomatik kurulur."),
                            )
                            .child(
                                div()
                                    .text_size(t.s(12.5))
                                    .text_color(t.text_secondary)
                                    .child("2. Çevrimdışı manuel kurulum: libmpv-2.dll dosyasını uygulama klasörüne kopyalayıp Yeniden Tara'ya tıklayın."),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .flex_wrap()
                            .gap(t.s(8.0))
                            .child(
                                div()
                                    .id("libmpv-guide-auto-bootstrap-btn")
                                    .h(t.s(34.0))
                                    .px(t.s(13.0))
                                    .rounded(px(8.0))
                                    .bg(t.cta_bg)
                                    .text_color(t.cta_text)
                                    .flex()
                                    .items_center()
                                    .text_size(t.s(12.5))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(cta_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.libmpv_guide_open = false;
                                        this.bootstrap_single_runtime(
                                            RuntimeComponent::Libmpv,
                                            true,
                                            cx,
                                        );
                                    }))
                                    .child("Otomatik İndir ve Kur (~54 MB)"),
                            )
                            .child(
                                div()
                                    .id("libmpv-guide-download-btn")
                                    .h(t.s(34.0))
                                    .px(t.s(11.0))
                                    .rounded(px(8.0))
                                    .bg(t.bg_control)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .items_center()
                                    .text_size(t.s(12.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_control))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_libmpv_download_page(cx);
                                    }))
                                    .child("Manuel İndir"),
                            )
                            .child(
                                div()
                                    .id("libmpv-guide-open-dir-btn")
                                    .h(t.s(34.0))
                                    .px(t.s(11.0))
                                    .rounded(px(8.0))
                                    .bg(t.bg_control)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .items_center()
                                    .text_size(t.s(12.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_primary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_control))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.open_app_install_dir(cx);
                                    }))
                                    .child("Klasörü Aç"),
                            )
                            .child(
                                div()
                                    .id("libmpv-guide-rescan-btn")
                                    .h(t.s(34.0))
                                    .px(t.s(11.0))
                                    .rounded(px(8.0))
                                    .bg(t.bg_control)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .flex()
                                    .items_center()
                                    .text_size(t.s(12.5))
                                    .font_weight(gpui::FontWeight::MEDIUM)
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_control))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.refresh_libmpv_status(cx);
                                    }))
                                    .child("Yeniden Tara"),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

/// Writes a JSON file atomically via a unique PID+nanos sibling `.tmp`, `sync_all()`, and rename
/// so crashes or concurrent saves never truncate user data (P2 #12).
fn write_atomic_json(path: &Path, write_fn: impl FnOnce(&Path) -> anyhow::Result<()>) {
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let base_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("data.json");
    let tmp = path.with_file_name(format!(
        "{base_name}.tmp.{}.{nanos}.{seq}",
        std::process::id()
    ));
    if write_fn(&tmp).is_ok() {
        if let Ok(file) = std::fs::OpenOptions::new().read(true).write(true).open(&tmp) {
            let _ = file.sync_all();
        }
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::copy(&tmp, path);
            let _ = std::fs::remove_file(&tmp);
        }
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Validates that an external browser URL uses HTTP(S) and contains zero shell metacharacters
/// (`&`, `|`, `<`, `>`, `^`, `"`, `\r`, `\n`, or control characters) before invoking `ShellExecuteW`.
pub(crate) fn is_safe_browser_url(url: &str) -> bool {
    let trimmed = url.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    !trimmed.chars().any(|c| {
        matches!(c, '&' | '|' | '<' | '>' | '^' | '"' | '\r' | '\n' | '\0') || c.is_control()
    })
}

/// Validates that an in-app GitHub Release download URL belongs strictly to AetherPlayer's repository.
pub(crate) fn is_safe_release_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    trimmed.starts_with(GITHUB_RELEASE_URL_PREFIX) && is_safe_browser_url(trimmed)
}

/// Opens an external HTTP(S) URL safely in the OS default browser via native Win32 `ShellExecuteW`
/// without ever spawning a command interpreter or flashing a console window.
fn open_url_in_browser(url: &str) {
    let trimmed = url.trim();
    if !is_safe_browser_url(trimmed) {
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::{c_void, OsStr};
        use std::os::windows::ffi::OsStrExt;

        const SW_SHOWNORMAL: i32 = 1;

        #[link(name = "shell32")]
        extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }

        let op: Vec<u16> = OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let target: Vec<u16> = OsStr::new(trimmed)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new("xdg-open").arg(trimmed).spawn();
    }
}

/// Entrypoint invoked by `src/main.rs` with the D3D11 GPUI `Application` and Schannel HTTP client.
pub fn launch(app: Application) {
    let args: Vec<String> = std::env::args().collect();
    let smoke_test = args.iter().any(|a| a == "--smoke-test");
    let windowed = args.iter().any(|a| a == "--windowed");
    let demo_showcase = args.iter().any(|a| a == "--demo-showcase");
    let trailer_seek_arg = args
        .iter()
        .find_map(|a| a.strip_prefix("--trailer-seek="))
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0);
    let start_route = args
        .iter()
        .find_map(|a| a.strip_prefix("--route="))
        .map(str::to_string);
    let start_discover_theme = args
        .iter()
        .find_map(|a| a.strip_prefix("--discover-theme="))
        .map(str::to_string);
    let start_theme = args
        .iter()
        .find_map(|a| a.strip_prefix("--theme="))
        .map(str::to_string);
    let start_detail = args
        .iter()
        .find_map(|a| a.strip_prefix("--detail="))
        .map(str::to_string);
    let start_search = args
        .iter()
        .find_map(|a| a.strip_prefix("--search="))
        .map(str::to_string);
    let demo_player = args.iter().find_map(|a| {
        if a == "--demo-ai-sub" {
            Some(DemoPlayerMode::AiSub)
        } else if a == "--demo-player" {
            Some(DemoPlayerMode::Default)
        } else if let Some(val) = a.strip_prefix("--demo-player=") {
            match val.to_ascii_lowercase().as_str() {
                "subtitles" | "subs" | "sub" => Some(DemoPlayerMode::Subtitles),
                "ai-sub" | "aisub" | "ai-subtitles" => Some(DemoPlayerMode::AiSub),
                "xray" | "x-ray" => Some(DemoPlayerMode::XRay),
                "shaders" | "shader" => Some(DemoPlayerMode::Shaders),
                _ => Some(DemoPlayerMode::Default),
            }
        } else {
            None
        }
    });
    let demo_player_popover = args
        .iter()
        .find_map(|a| a.strip_prefix("--demo-player-popover="))
        .and_then(|val| match val.trim().to_lowercase().as_str() {
            "episodes" | "bolumler" | "bölümler" => Some(DemoPlayerPopover::Episodes),
            "sources" | "kaynaklar" | "streams" => Some(DemoPlayerPopover::Sources),
            "shortcuts" | "kisayollar" | "kısayollar" | "help" => {
                Some(DemoPlayerPopover::Shortcuts)
            }
            "settings" | "ayarlar" | "gear" => Some(DemoPlayerPopover::Settings),
            "display" | "goruntu" | "görüntü" | "chapters" | "bolumler-sahne" => {
                Some(DemoPlayerPopover::Display)
            }
            "audio" | "ses" => Some(DemoPlayerPopover::Audio),
            _ => None,
        });
    let demo_player_chapters = args.iter().any(|a| a == "--demo-player-chapters");
    let demo_libmpv_missing = args.iter().any(|a| a == "--demo-libmpv-missing");
    let start_person = args
        .iter()
        .find_map(|a| a.strip_prefix("--person="))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let start_settings_tab = args
        .iter()
        .find_map(|a| a.strip_prefix("--settings-tab="))
        .and_then(SettingsTab::from_cli);
    let start_addons_tab = args
        .iter()
        .find_map(|a| a.strip_prefix("--addons-tab="))
        .and_then(|val| match val.trim().to_ascii_lowercase().as_str() {
            "installed" | "yuklu" | "yüklü" => Some(AddonCatalogTab::Installed),
            "community" | "topluluk" => Some(AddonCatalogTab::Community),
            "official" | "resmi" => Some(AddonCatalogTab::Official),
            _ => None,
        });
    let open_studio = args.iter().any(|a| a == "--open-studio");
    let open_palette = args.iter().any(|a| a == "--open-palette");
    let open_detail_sources = args.iter().any(|a| a == "--open-detail-sources");
    let start_preview = args
        .iter()
        .find_map(|a| a.strip_prefix("--preview="))
        .map(str::to_string);
    let start_preview_tab = args
        .iter()
        .find_map(|a| a.strip_prefix("--preview-tab="))
        .map(str::to_string);
    let start_hover_preview = args
        .iter()
        .find_map(|a| a.strip_prefix("--hover-preview="))
        .map(str::to_string);
    let start_dropdown = args
        .iter()
        .find_map(|a| a.strip_prefix("--open-dropdown="))
        .map(str::to_string);
    let start_trailer = args
        .iter()
        .find_map(|a| a.strip_prefix("--trailer="))
        .map(str::to_string);
    let start_scroll_y = args
        .iter()
        .find_map(|a| a.strip_prefix("--scroll-y="))
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite() && *v > 0.0);

    // Load AppConfig ONCE (or use zero-PII default in `--demo-showcase` mode) and pre-load
    // disk stores + translation/reviews caches in parallel BEFORE `app.run(...)` initializes D3D11.
    let initial_config = if demo_showcase {
        AppConfig::default()
    } else {
        AppConfig::load()
    };
    let launch_maximized = initial_config.start_maximized && !windowed && !smoke_test;
    let preload_handle = std::thread::Builder::new()
        .name("aether-startup-preload".to_string())
        .spawn(move || {
            let tr_h = std::thread::spawn(crate::core::translate::warm_cache);
            let rev_h = std::thread::spawn(crate::api::reviews::warm_cache);
            let data = if demo_showcase {
                PreloadedStartupData::demo_showcase()
            } else {
                let session_h = std::thread::spawn(StremioSession::load);
                let library_h = std::thread::spawn(LibraryStore::load);
                let catalog_h = std::thread::spawn(CatalogCache::load);
                let sub_prefs_h = std::thread::spawn(SubPrefsStore::load);

                let session = session_h.join().unwrap_or_else(|_| StremioSession::load());
                let library = library_h.join().unwrap_or_else(|_| LibraryStore::load());
                let catalog_cache = catalog_h.join().unwrap_or_else(|_| CatalogCache::load());
                let sub_prefs = sub_prefs_h.join().unwrap_or_else(|_| SubPrefsStore::load());
                PreloadedStartupData {
                    config: None,
                    session,
                    library,
                    catalog_cache,
                    sub_prefs,
                    demo_showcase: false,
                }
            };
            let _ = tr_h.join();
            let _ = rev_h.join();
            data
        })
        .ok();

    app.run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1440.0), px(900.0)), cx);
        let window_bounds = if launch_maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
                titlebar: Some(TitlebarOptions {
                    title: Some("AetherPlayer".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                focus: true,
                show: true,
                ..Default::default()
            },
            move |window, cx| {
                if smoke_test {
                    window.on_next_frame(|window, _| {
                        window.on_next_frame(|window, _| {
                            println!("GPUI_SMOKE_OK: frame 2 presented on D3D11");
                            window.remove_window();
                        });
                    });
                }
                let preloaded = preload_handle.and_then(|h| h.join().ok());
                cx.new(|cx| {
                    let mut view =
                        AetherApp::new_with_preloaded(initial_config, preloaded, window, cx);
                    if let Some(ref theme_arg) = start_theme {
                        let parsed = match theme_arg.to_ascii_lowercase().as_str() {
                            "fusion" => Some(ThemeId::Fusion),
                            "netflix" => Some(ThemeId::Netflix),
                            "prime" => Some(ThemeId::Prime),
                            "apple" | "apple_glass" | "liquid" => Some(ThemeId::AppleGlass),
                            "amoled" => Some(ThemeId::Amoled),
                            _ => None,
                        };
                        if let Some(tid) = parsed {
                            view.config.theme = tid;
                        }
                    }
                    let showcase_live_trailer = demo_showcase && start_trailer.is_some();
                    if showcase_live_trailer {
                        view.showcase_cinema_overlay =
                            demo_player.or(Some(DemoPlayerMode::Default));
                        view.showcase_trailer_seek_sec = trailer_seek_arg.unwrap_or(22.0);
                    } else if let Some(seek_s) = trailer_seek_arg {
                        view.showcase_trailer_seek_sec = seek_s;
                    }

                    let effective_demo_player = if showcase_live_trailer {
                        None
                    } else {
                        demo_player.or_else(|| {
                            if demo_player_popover.is_some() || demo_player_chapters {
                                Some(DemoPlayerMode::Default)
                            } else {
                                None
                            }
                        })
                    };
                    if let Some(demo_mode) = effective_demo_player {
                        view.start_demo_player(demo_mode, window, cx);
                        if let Some(pop) = demo_player_popover {
                            view.apply_demo_player_popover(pop, cx);
                        }
                        if demo_player_chapters {
                            if demo_player_popover.is_none() {
                                view.apply_demo_player_popover(DemoPlayerPopover::Display, cx);
                            }
                            view.seed_demo_player_chapters(demo_player_popover.is_none(), cx);
                        }
                    } else if let Some(ref search_arg) = start_search {
                        view.run_quick_search(search_arg.clone(), cx);
                    } else if let Some(ref detail_arg) = start_detail {
                        if let Some((mt, id)) = detail_arg.split_once(':') {
                            view.open_detail(mt.to_string(), id.to_string(), cx);
                        }
                    } else if let Some(ref topic_arg) = start_discover_theme {
                        if let Some(theme) = DiscoverTheme::from_str_loose(topic_arg) {
                            view.open_discover_theme_preset(theme, "all", cx);
                        } else {
                            view.open_discover_custom_topic_preset(topic_arg.clone(), "all", cx);
                        }
                    } else if let Some(tab) = start_settings_tab {
                        view.open_settings_tab(tab, cx);
                    } else if let Some(tab) = start_addons_tab {
                        view.navigate(Route::Addons, cx);
                        view.set_addons_tab(tab, cx);
                    } else if let Some(ref route_arg) = start_route {
                        match route_arg.to_ascii_lowercase().as_str() {
                            "discover" => view.navigate(Route::Discover, cx),
                            "calendar" | "takvim" => view.navigate(Route::Calendar, cx),
                            "search" => view.open_search_route(Some(window), cx),
                            "library" => view.navigate(Route::Library, cx),
                            "addons" => view.navigate(Route::Addons, cx),
                            "settings" => view.navigate(Route::Settings, cx),
                            "player" => view.enter_player_route(Some(window), cx),
                            _ => {}
                        }
                    }
                    if demo_libmpv_missing {
                        view.libmpv_available = false;
                        view.libmpv_path = None;
                        view.runtime_health.libmpv_ready = false;
                        view.runtime_health.libmpv_source = "Eksik".to_string();
                        view.mpv_state.dll_path = None;
                        view.libmpv_guide_open = true;
                    }
                    if let Some(ref person_name) = start_person {
                        view.open_person_drawer(person_name.clone(), cx);
                    }
                    if effective_demo_player.is_none() && open_studio {
                        view.player_bar_expanded = true;
                        view.sub_studio_open = true;
                    }
                    if effective_demo_player.is_none()
                        && open_detail_sources
                        && matches!(view.route, Route::Detail { .. })
                    {
                        view.open_detail_sources(cx);
                    }
                    if effective_demo_player.is_none() {
                        if let Some(ref trailer_arg) = start_trailer {
                            if let Some((mt, id)) = trailer_arg.split_once(':') {
                                view.play_trailer_by_id(
                                    mt.to_string(),
                                    id.to_string(),
                                    id.to_string(),
                                    None,
                                    Some(window),
                                    cx,
                                );
                            }
                        } else if let Some(ref hover_arg) = start_hover_preview {
                            if hover_arg.eq_ignore_ascii_case("demo") {
                                view.open_hover_stage_by_id(
                                    "movie".to_string(),
                                    "tt15239678".to_string(),
                                    true,
                                    true,
                                    cx,
                                );
                            } else if let Some((mt, id)) = hover_arg.split_once(':') {
                                view.open_hover_stage_by_id(
                                    mt.to_string(),
                                    id.to_string(),
                                    true,
                                    false,
                                    cx,
                                );
                            }
                        } else if let Some(ref preview_arg) = start_preview {
                            let initial_tab = match start_preview_tab
                                .as_deref()
                                .map(|s| s.to_ascii_lowercase())
                                .as_deref()
                            {
                                Some("reviews") | Some("yorumlar") => PreviewTab::Reviews,
                                _ => PreviewTab::Episodes,
                            };
                            if let Some((mt, id)) = preview_arg.split_once(':') {
                                view.open_quick_preview_with_tab(
                                    mt.to_string(),
                                    id.to_string(),
                                    initial_tab,
                                    cx,
                                );
                            }
                        } else if let Some(ref dd_arg) = start_dropdown {
                            let parsed_dd = match dd_arg.to_ascii_lowercase().as_str() {
                                "theme" | "discover-theme" | "tema" => OpenDropdown::DiscoverTheme,
                                "genre" | "discover-genre" => OpenDropdown::DiscoverGenre,
                                "catalog" | "discover-catalog" => OpenDropdown::DiscoverCatalog,
                                "filters" | "filter" | "discover-filters" => {
                                    OpenDropdown::DiscoverFilters
                                }
                                "sort" | "discover-sort" => OpenDropdown::DiscoverSort,
                                "search-type" => OpenDropdown::SearchType,
                                "search-imdb" => OpenDropdown::SearchImdb,
                                "search-sort" => OpenDropdown::SearchSort,
                                "library-type" => OpenDropdown::LibraryType,
                                "library-collection" => OpenDropdown::LibraryCollection,
                                "library-sort" => OpenDropdown::LibrarySort,
                                "stats" | "library-stats" | "istatistikler" => {
                                    OpenDropdown::LibraryStatsModal
                                }
                                "detail-filter" => OpenDropdown::DetailStreamFilter,
                                "watch" | "detail-watch" | "detail-watch-menu" => {
                                    OpenDropdown::DetailWatchMenu
                                }
                                "stremio-email" | "email-modal" => OpenDropdown::StremioEmailModal,
                                _ => OpenDropdown::None,
                            };
                            if parsed_dd == OpenDropdown::LibraryStatsModal
                                && matches!(view.route, Route::Home)
                            {
                                view.navigate(Route::Library, cx);
                            }
                            if parsed_dd != OpenDropdown::None {
                                view.open_dropdown = parsed_dd;
                            }
                        }
                    }
                    if open_palette {
                        view.toggle_palette(window, cx);
                    }
                    if let Some(scroll_y) = start_scroll_y {
                        match view.route {
                            Route::Home => view.home_scroll.set_immediate_offset(0.0, -scroll_y),
                            Route::Discover => {
                                view.discover_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            Route::Calendar => {
                                view.calendar_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            Route::Search => {
                                view.search_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            Route::Library => {
                                view.library_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            Route::Detail { .. } => {
                                view.detail_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            Route::Addons => {
                                view.addons_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            Route::Settings => {
                                view.settings_scroll.set_immediate_offset(0.0, -scroll_y)
                            }
                            _ => {}
                        }
                    }
                    view
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
    stop_builtin_local_ai();
    shutdown_managed_streaming_server();
}

impl Drop for AetherApp {
    fn drop(&mut self) {
        if self.pip_mode {
            if let (Some(hwnd), Some(restore)) = (self.gpui_hwnd, self.pip_restore.take()) {
                exit_pip_mode(hwnd, &restore);
            }
            self.pip_mode = false;
        }
        self.flush_user_data_sync();
        if let Some(cancel) = self.local_ai_install_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(cancel) = self.bootstrap_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        if let Some(cancel) = self.update_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        stop_builtin_local_ai();
        self.mpv.close_window();
        shutdown_managed_streaming_server();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn hover_stillness_threshold_rejects_small_jitter_and_resets_on_sweeps() {
        assert!(!exceeds_hover_stillness_threshold((100.0, 100.0), (106.0, 107.0)));
        assert!(!exceeds_hover_stillness_threshold((100.0, 100.0), (110.0, 100.0)));
        assert!(exceeds_hover_stillness_threshold((100.0, 100.0), (110.5, 100.0)));
        assert!(exceeds_hover_stillness_threshold((100.0, 100.0), (108.0, 108.0)));
    }

    #[test]
    fn hover_auto_suppression_enforces_manual_only_scroll_cooldown_and_animation() {
        // ManualOnly never auto-opens even when completely idle
        assert!(should_suppress_auto_hover(
            HoverDelayMode::ManualOnly,
            Duration::from_secs(10),
            false
        ));
        // Within 450ms of scroll -> suppressed
        assert!(should_suppress_auto_hover(
            HoverDelayMode::Balanced1200ms,
            Duration::from_millis(200),
            false
        ));
        // Active smooth scroll animation -> suppressed
        assert!(should_suppress_auto_hover(
            HoverDelayMode::Balanced1200ms,
            Duration::from_secs(2),
            true
        ));
        // Settled >= 450ms and idle -> allowed
        assert!(!should_suppress_auto_hover(
            HoverDelayMode::Balanced1200ms,
            Duration::from_millis(450),
            false
        ));
    }

    #[test]
    fn hover_fade_in_cubic_ease_out_and_instant_pinned() {
        assert_eq!(hover_fade_opacity_for_elapsed(Duration::ZERO, true), 1.0);
        assert_eq!(hover_fade_opacity_for_elapsed(Duration::ZERO, false), 0.0);
        let mid = hover_fade_opacity_for_elapsed(Duration::from_millis(80), false);
        assert!((mid - 0.875).abs() < 0.01, "expected 0.875 cubic ease-out, got {mid}");
        assert_eq!(
            hover_fade_opacity_for_elapsed(Duration::from_millis(160), false),
            1.0
        );
    }

    #[test]
    fn interleave_metas_deduplicates_and_caps_cleanly() {
        let make = |id: &str| MetaSummary {
            id: id.to_string(),
            media_type: "movie".to_string(),
            name: id.to_string(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: None,
            imdb_rating: None,
            genres: Vec::new(),
            runtime: None,
        };
        let a = vec![make("tt1"), make("tt2"), make("tt3")];
        let b = vec![make("tt2"), make("tt4"), make("tt5")];
        let merged = interleave_metas_dedup(&a, &b, 4);
        let ids: Vec<&str> = merged.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["tt1", "tt2", "tt4", "tt3"]);
    }

    fn sample_sub_cand(id: &str, lang_code: &str, score: u8) -> SubtitleCandidate {
        SubtitleCandidate {
            id: id.to_string(),
            url: format!("https://subs.example/{id}.srt"),
            lang: lang_code.to_string(),
            lang_code: lang_code.to_string(),
            label: format!("Label {id}"),
            source: "OpenSubtitles v3".to_string(),
            movie_release_name: Some(format!("Release.{id}")),
            subtitle_file_name: None,
            release_group: None,
            encoding: Some("UTF-8".to_string()),
            downloads: 1000,
            hearing_impaired: false,
            season: None,
            episode: None,
            match_score: score,
            match_tier: MatchTier::High,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: false,
        }
    }

    fn sample_mpv_sub_track(
        id: i64,
        lang: Option<&str>,
        codec: Option<&str>,
        external: bool,
        ff_index: Option<i64>,
    ) -> MpvTrack {
        MpvTrack {
            id,
            track_type: "sub".to_string(),
            title: lang.map(|l| format!("Track {l}")),
            lang: lang.map(str::to_string),
            codec: codec.map(str::to_string),
            selected: false,
            external,
            external_filename: None,
            default_track: false,
            forced: false,
            ff_index,
        }
    }

    #[test]
    fn has_turkish_subtitle_detects_online_and_embedded_non_external_tracks() {
        let en_cand = vec![sample_sub_cand("en1", "en", 95)];
        let tr_cand = vec![sample_sub_cand("tr1", "tr", 90)];
        let embedded_tr = vec![sample_mpv_sub_track(1, Some("tur"), Some("subrip"), false, Some(2))];
        let external_tr = vec![sample_mpv_sub_track(2, Some("tr"), Some("webvtt"), true, None)];
        let embedded_en = vec![sample_mpv_sub_track(1, Some("eng"), Some("ass"), false, Some(2))];

        assert!(has_turkish_subtitle_in(&tr_cand, &[]));
        assert!(has_turkish_subtitle_in(&en_cand, &embedded_tr));
        assert!(!has_turkish_subtitle_in(&en_cand, &external_tr));
        assert!(!has_turkish_subtitle_in(&en_cand, &embedded_en));
        assert!(!has_turkish_subtitle_in(&[], &[]));
    }

    #[test]
    fn best_english_subtitle_source_prefers_online_then_embedded_text_fallback() {
        let online_en = vec![
            sample_sub_cand("de1", "de", 99),
            sample_sub_cand("en1", "en", 92),
            sample_sub_cand("en2", "en", 80),
        ];
        let embedded_tracks = vec![
            sample_mpv_sub_track(1, Some("fre"), Some("subrip"), false, Some(2)),
            sample_mpv_sub_track(2, Some("eng"), Some("hdmv_pgs_subtitle"), false, Some(3)),
            sample_mpv_sub_track(3, Some("eng"), Some("subrip"), false, Some(4)),
        ];

        // 1. Online EN preferred over embedded EN
        match best_english_subtitle_source_in(&online_en, &embedded_tracks, true) {
            Some(AiSubSource::Online { index, candidate }) => {
                assert_eq!(index, 1);
                assert_eq!(candidate.id, "en1");
            }
            other => panic!("expected Online EN source, got {other:?}"),
        }

        // 2. Embedded EN text fallback skips bitmap PGS track and computes accurate rel_sub_idx=2
        match best_english_subtitle_source_in(&[], &embedded_tracks, true) {
            Some(AiSubSource::Embedded {
                mpv_sid,
                ff_index,
                rel_sub_idx,
                ..
            }) => {
                assert_eq!(mpv_sid, 3);
                assert_eq!(ff_index, Some(4));
                assert_eq!(rel_sub_idx, 2);
            }
            other => panic!("expected Embedded EN text source, got {other:?}"),
        }

        // 3. No embedded fallback when FFmpeg unavailable
        assert!(best_english_subtitle_source_in(&[], &embedded_tracks, false).is_none());

        // 4. Returns None when no English source exists anywhere
        let only_de = vec![sample_sub_cand("de1", "de", 90)];
        let only_fr_track = vec![sample_mpv_sub_track(1, Some("fre"), Some("srt"), false, Some(2))];
        assert!(best_english_subtitle_source_in(&only_de, &only_fr_track, true).is_none());
    }

    #[test]
    fn subtitle_ui_files_contain_zero_legacy_google_translate_references() {
        // Verify GoogleTranslate is an explicit opt-in zero-API-key provider alongside Auto,
        // FreeCloud, and BuiltinLocal (default remains Auto; API key stays optional).
        assert_eq!(AppConfig::default().ai_sub.provider, AiSubtitleProvider::Auto);
        for free_provider in [
            AiSubtitleProvider::Auto,
            AiSubtitleProvider::FreeCloud,
            AiSubtitleProvider::GoogleTranslate,
            AiSubtitleProvider::BuiltinLocal,
        ] {
            assert!(
                !free_provider.needs_api_key(),
                "{free_provider:?} must never force an API key"
            );
            assert!(AiSubtitleProvider::ALL.contains(&free_provider));
        }

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let settings_src = std::fs::read_to_string(root.join("src/ui/addons_settings.rs"))
            .expect("failed to read addons_settings.rs");
        for token in [
            "Otomatik (Ücretsiz)",
            "Ücretsiz Bulut (Reverso)",
            "Google Translate",
            "Ücretsiz Yerel AI (GPU)",
            "İsteğe Bağlı",
        ] {
            assert!(
                settings_src.contains(token),
                "addons_settings.rs must offer '{token}'"
            );
        }
        for rel in ["src/ui/cinema_player.rs", "src/ui/player_panel.rs"] {
            let content = std::fs::read_to_string(root.join(rel))
                .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
            assert!(
                !content.to_ascii_lowercase().contains("translate.googleapis.com"),
                "{rel} must not hardcode translate.googleapis.com directly"
            );
        }
    }

    #[test]
    fn settings_tab_from_cli_parses_all_canonical_and_turkish_aliases() {
        assert_eq!(SettingsTab::ALL.len(), 4);
        assert_eq!(SettingsTab::Appearance.label_tr(), "Görünüm");
        assert_eq!(SettingsTab::PlaybackGpu.label_tr(), "Oynatma & GPU");
        assert_eq!(SettingsTab::AiSubtitles.label_tr(), "AI Altyazı");
        assert_eq!(SettingsTab::BackupSystem.label_tr(), "Yedek & Sistem");

        assert_eq!(SettingsTab::from_cli("appearance"), Some(SettingsTab::Appearance));
        assert_eq!(SettingsTab::from_cli("GÖRÜNÜM"), Some(SettingsTab::Appearance));
        assert_eq!(SettingsTab::from_cli("playback"), Some(SettingsTab::PlaybackGpu));
        assert_eq!(SettingsTab::from_cli("gpu"), Some(SettingsTab::PlaybackGpu));
        assert_eq!(SettingsTab::from_cli("ai"), Some(SettingsTab::AiSubtitles));
        assert_eq!(SettingsTab::from_cli("ai-subtitles"), Some(SettingsTab::AiSubtitles));
        assert_eq!(SettingsTab::from_cli("backup"), Some(SettingsTab::BackupSystem));
        assert_eq!(SettingsTab::from_cli("system"), Some(SettingsTab::BackupSystem));
        assert_eq!(SettingsTab::from_cli("unknown"), None);
    }

    #[test]
    fn forward_history_back_and_forward_stack_roundtrips_and_clears_on_fresh_nav() {
        let mut history = Vec::new();
        let mut forward = Vec::new();
        let mut route = Route::Home;

        // Home -> Discover -> Detail
        push_route_history(&mut history, &mut forward, route.clone());
        route = Route::Discover;
        push_route_history(&mut history, &mut forward, route.clone());
        route = Route::Detail {
            media_type: "movie".into(),
            id: "tt15239678".into(),
        };
        assert_eq!(history.len(), 2);
        assert!(forward.is_empty());

        // Back -> Discover -> Back -> Home
        route = step_route_back(&route, &mut history, &mut forward).expect("back to Discover");
        assert_eq!(route, Route::Discover);
        assert_eq!(forward.len(), 1);
        route = step_route_back(&route, &mut history, &mut forward).expect("back to Home");
        assert_eq!(route, Route::Home);
        assert_eq!(forward.len(), 2);
        // Back on Home with empty history is a clean no-op
        assert!(step_route_back(&route, &mut history, &mut forward).is_none());

        // Forward -> Discover -> Forward -> Detail
        route = step_route_forward(&route, &mut history, &mut forward).expect("fwd to Discover");
        assert_eq!(route, Route::Discover);
        route = step_route_forward(&route, &mut history, &mut forward).expect("fwd to Detail");
        assert_eq!(
            route,
            Route::Detail {
                media_type: "movie".into(),
                id: "tt15239678".into()
            }
        );
        assert!(forward.is_empty());

        // Back once, then fresh navigation clears forward stack
        route = step_route_back(&route, &mut history, &mut forward).expect("back to Discover");
        assert_eq!(forward.len(), 1);
        push_route_history(&mut history, &mut forward, route.clone());
        route = Route::Settings;
        assert!(forward.is_empty());
        assert_eq!(route, Route::Settings);
    }

    #[test]
    fn brand_logo_bgra_decodes_non_empty_128x128_image() {
        let logo = decode_brand_logo_bgra().expect("embedded brand logo must decode");
        let sz = logo.size(0);
        assert_eq!(sz.width.0, 128);
        assert_eq!(sz.height.0, 128);
    }

    #[test]
    fn bounded_lru_image_cache_default_capacity_is_260() {
        assert_eq!(crate::ui::image_cache::DEFAULT_MAX_IMAGES, 260);
        // Verify app.rs no longer references RetainAllImageCache or unpooled reqwest::Client::new
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let app_src = std::fs::read_to_string(root.join("src/app.rs")).unwrap();
        let prod_src = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
        assert!(
            !prod_src.contains("RetainAllImageCache"),
            "app.rs must use BoundedLruImageCache instead of RetainAllImageCache"
        );
        assert!(
            !prod_src.contains("reqwest::Client::new()"),
            "app.rs must use ai_subtitle_pooled_client() instead of reqwest::Client::new()"
        );
    }

    #[test]
    fn window_title_and_zero_wakeup_mpv_gate_behave_accurately() {
        let ep = EpisodeInfo {
            id: "tt12637874:1:2".into(),
            season: 1,
            episode: 2,
            title: "The Target".into(),
            thumbnail: None,
            overview: None,
            released: None,
        };
        let meta = MetaDetail {
            id: "tt12637874".into(),
            media_type: "series".into(),
            name: "Fallout".into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: None,
            year: None,
            runtime: None,
            imdb_rating: None,
            genres: Vec::new(),
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: vec![ep.clone()],
            seasons: vec![1],
            trailer_yt_id: None,
            trailers: Vec::new(),
        };
        assert_eq!(
            compute_window_title(&Route::Home, Some(&meta), Some(&ep), None),
            "AetherPlayer"
        );
        assert_eq!(
            compute_window_title(&Route::Player, Some(&meta), Some(&ep), None),
            "Fallout · S1 E2 — AetherPlayer"
        );
        assert_eq!(
            compute_window_title(&Route::Player, Some(&meta), None, None),
            "Fallout — AetherPlayer"
        );

        // Idle fullscreen D3D11 playback with HUD hidden & no overlays/changes -> 0 wakeups
        assert!(!should_notify_mpv_update(
            true, true, false, false, false, false, false, false, false, false
        ));
        // Visible HUD, active popover, state change, skip change, or Up-Next window -> notify
        assert!(should_notify_mpv_update(
            true, true, true, false, false, false, false, false, false, false
        ));
        assert!(should_notify_mpv_update(
            true, true, false, true, false, false, false, false, false, false
        ));
        assert!(should_notify_mpv_update(
            true, true, false, false, true, false, false, false, false, false
        ));
        assert!(should_notify_mpv_update(
            true, true, false, false, false, false, true, false, false, false
        ));
        // Non-GPU SW mode always notifies
        assert!(should_notify_mpv_update(
            true, false, false, false, false, false, false, false, false, false
        ));
    }

    #[test]
    fn player_settings_page_transitions_and_popover_sync() {
        assert_eq!(PlayerSettingsPage::default(), PlayerSettingsPage::Root);
        assert_eq!(PlayerSettingsPage::Root.label_tr(), "Ayarlar");
        assert_eq!(PlayerSettingsPage::Speed.label_tr(), "Hız");
        assert_eq!(PlayerSettingsPage::Audio.label_tr(), "Ses Kanalı");
        assert_eq!(PlayerSettingsPage::Shader.label_tr(), "GPU Shader");
        assert_eq!(PlayerSettingsPage::Display.label_tr(), "Görüntü & Bilgi");
        assert_eq!(
            VideoZoomMode::ALL,
            &[
                VideoZoomMode::Fit,
                VideoZoomMode::Fill,
                VideoZoomMode::Ultrawide21_9,
                VideoZoomMode::Aspect16_9,
                VideoZoomMode::Aspect4_3,
            ]
        );

        let mut st = PlayerSettingsSyncState::default();
        assert!(!st.player_settings_open);

        // Toggle open starts at Root with sibling flags false
        assert!(st.toggle_root());
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Root);
        assert!(!st.shader_popover_open);
        assert!(!st.audio_popover_open);

        // Navigating sub-pages keeps shader/audio legacy flags in sync
        st.set_page(PlayerSettingsPage::Speed);
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Speed);
        assert!(!st.shader_popover_open && !st.audio_popover_open);

        st.set_page(PlayerSettingsPage::Shader);
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Shader);
        assert!(st.shader_popover_open && !st.audio_popover_open);

        st.set_page(PlayerSettingsPage::Audio);
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Audio);
        assert!(!st.shader_popover_open && st.audio_popover_open);

        st.set_page(PlayerSettingsPage::Display);
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Display);
        assert!(!st.shader_popover_open && !st.audio_popover_open);

        // Toggle while open closes and resets page back to Root
        assert!(!st.toggle_root());
        assert!(!st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Root);

        // Shader shortcut opens Shader page, second call closes cleanly
        assert!(st.toggle_shader());
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Shader);
        assert!(st.shader_popover_open);
        assert!(!st.toggle_shader());
        assert!(!st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Root);
        assert!(!st.shader_popover_open);

        // Audio shortcut opens Audio page; switching directly to Shader switches page cleanly
        assert!(st.toggle_audio());
        assert!(st.player_settings_open);
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Audio);
        assert!(st.audio_popover_open);
        assert!(st.toggle_shader());
        assert_eq!(st.player_settings_page, PlayerSettingsPage::Shader);
        assert!(st.shader_popover_open && !st.audio_popover_open);
    }

    #[test]
    fn detail_escape_dismisses_dropdown_then_sources_sheet_before_go_back() {
        let detail = Route::Detail {
            media_type: "series".into(),
            id: "tt12637874".into(),
        };

        // 1. Open dropdown (e.g. DetailStreamFilter inside sheet or DetailWatchMenu) closes first
        assert_eq!(
            resolve_detail_escape_action(&detail, OpenDropdown::DetailStreamFilter, true),
            DetailEscapeAction::CloseDropdown
        );
        assert_eq!(
            resolve_detail_escape_action(&detail, OpenDropdown::DetailWatchMenu, false),
            DetailEscapeAction::CloseDropdown
        );

        // 2. With no dropdown open, open Kaynaklar sheet closes before go_back
        assert_eq!(
            resolve_detail_escape_action(&detail, OpenDropdown::None, true),
            DetailEscapeAction::CloseSourcesSheet
        );

        // 3. With sheet closed, Escape navigates back from Detail
        assert_eq!(
            resolve_detail_escape_action(&detail, OpenDropdown::None, false),
            DetailEscapeAction::GoBack
        );

        // 4. Non-Detail route without dropdown is a no-op for Detail Escape handler
        assert_eq!(
            resolve_detail_escape_action(&Route::Home, OpenDropdown::None, true),
            DetailEscapeAction::None
        );
    }

    #[test]
    fn player_shortcuts_resolve_s_shift_s_g_h_and_shift_g_without_conflict() {
        // Unmodified `s` and `Shift+S` both toggle Subtitle Studio
        assert_eq!(
            resolve_player_sub_shader_shortcut("s", false, true),
            Some(PlayerSubShaderShortcut::ToggleSubStudio)
        );
        assert_eq!(
            resolve_player_sub_shader_shortcut("S", true, true),
            Some(PlayerSubShaderShortcut::ToggleSubStudio)
        );

        // Unmodified `g` / `h` control subtitle delay (-0.25s / +0.25s)
        assert_eq!(
            resolve_player_sub_shader_shortcut("g", false, true),
            Some(PlayerSubShaderShortcut::SubDelayMinus)
        );
        assert_eq!(
            resolve_player_sub_shader_shortcut("h", false, true),
            Some(PlayerSubShaderShortcut::SubDelayPlus)
        );
        assert_eq!(resolve_player_sub_shader_shortcut("h", true, true), None);

        // `Shift+G` cycles GPU Shader profile cleanly with zero conflict against `g`
        assert_eq!(
            resolve_player_sub_shader_shortcut("g", true, true),
            Some(PlayerSubShaderShortcut::CycleShaderProfile)
        );
        assert_eq!(
            resolve_player_sub_shader_shortcut("G", true, true),
            Some(PlayerSubShaderShortcut::CycleShaderProfile)
        );

        // Outside Route::Player, these shortcuts do not trigger
        assert_eq!(resolve_player_sub_shader_shortcut("s", false, false), None);
        assert_eq!(resolve_player_sub_shader_shortcut("g", true, false), None);
        assert_eq!(resolve_player_sub_shader_shortcut("g", false, false), None);
    }

    #[test]
    fn person_credits_filter_variants_and_turkish_labels() {
        assert_eq!(PersonCreditsFilter::default(), PersonCreditsFilter::All);
        assert_eq!(
            PersonCreditsFilter::ALL,
            &[
                PersonCreditsFilter::All,
                PersonCreditsFilter::Movies,
                PersonCreditsFilter::Series,
            ]
        );
        assert_eq!(PersonCreditsFilter::All.label_tr(), "Tümü");
        assert_eq!(PersonCreditsFilter::Movies.label_tr(), "Filmler");
        assert_eq!(PersonCreditsFilter::Series.label_tr(), "Diziler");
    }

    #[test]
    fn route_calendar_labels_window_title_and_history_navigation() {
        assert_eq!(Route::Calendar.label_tr(), "Takvim");
        assert_eq!(Route::Home.label_tr(), "Ana Sayfa");
        assert_eq!(Route::Player.label_tr(), "Oynatıcı");
        assert_eq!(
            compute_window_title(&Route::Calendar, None, None, None),
            "AetherPlayer"
        );

        let mut history = Vec::new();
        let mut forward = Vec::new();
        let mut route = Route::Home;
        push_route_history(&mut history, &mut forward, route.clone());
        route = Route::Calendar;
        assert_eq!(
            step_route_back(&route, &mut history, &mut forward),
            Some(Route::Home)
        );
        route = Route::Home;
        assert_eq!(
            step_route_forward(&route, &mut history, &mut forward),
            Some(Route::Calendar)
        );
    }

    #[test]
    fn next_episode_prefetch_trigger_key_and_ttl_invalidation() {
        // Trigger gate: requires !trailer, playing, duration >= 120s, and <=180s left OR >=85%
        assert!(!should_trigger_next_ep_prefetch(true, true, 1700.0, 1800.0));
        assert!(!should_trigger_next_ep_prefetch(false, false, 1700.0, 1800.0));
        assert!(!should_trigger_next_ep_prefetch(false, true, 100.0, 110.0));
        assert!(!should_trigger_next_ep_prefetch(false, true, 1200.0, 3600.0));
        assert!(should_trigger_next_ep_prefetch(false, true, 3420.0, 3600.0));
        assert!(should_trigger_next_ep_prefetch(false, true, 3100.0, 3600.0));

        let key = NextEpisodePrefetchKey {
            meta_id: "tt12637874".to_string(),
            season: 1,
            episode: 2,
            video_id: "tt12637874:1:2".to_string(),
            has_debrid: true,
            stream_profile: StreamProfile::Balanced,
            preferred_lang: PreferredLang::Tr,
        };
        let raw_stream = RawAddonStream {
            addon_id: "com.test.addon".to_string(),
            addon_name: "TestAddon".to_string(),
            name: "1080p".to_string(),
            title: "Fallout.S01E02.1080p.WEB-DL.mkv".to_string(),
            description: String::new(),
            url: Some("https://cdn.example/fallout-s1e2.mkv".to_string()),
            external_url: None,
            info_hash: None,
            file_idx: None,
            sources: Vec::new(),
            filename: Some("Fallout.S01E02.1080p.WEB-DL.mkv".to_string()),
            binge_group: None,
            video_size: None,
            request_headers: Default::default(),
            is_external_hint: false,
        };
        let rank = rank_streams_with_context(
            &[raw_stream],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            true,
            &RankContext {
                expected_season: Some(1),
                expected_episode: Some(2),
                ..Default::default()
            },
        );
        assert!(rank.best.is_some());

        let now = Instant::now();
        let cached = PrefetchedEpisodeStreams {
            key: key.clone(),
            report: AddonStreamFetchReport::default(),
            rank,
            sub_candidates: Vec::new(),
            prefetched_tr_vtt: None,
            skip_segments: None,
            fetched_at: now,
        };

        assert!(is_prefetched_streams_usable(&cached, &key, now));
        assert!(is_prefetched_streams_usable(
            &cached,
            &key,
            now + Duration::from_secs(14 * 60)
        ));
        // Expired after 15-min TTL
        assert!(!is_prefetched_streams_usable(
            &cached,
            &key,
            now + Duration::from_secs(15 * 60 + 1)
        ));
        // Debrid/profile/language mismatch invalidates hit
        let mut no_debrid = key.clone();
        no_debrid.has_debrid = false;
        assert!(!is_prefetched_streams_usable(&cached, &no_debrid, now));
        let mut diff_profile = key.clone();
        diff_profile.stream_profile = StreamProfile::Max4k;
        assert!(!is_prefetched_streams_usable(&cached, &diff_profile, now));
        // Empty rank.best is never usable
        let empty_cached = PrefetchedEpisodeStreams {
            key: key.clone(),
            report: AddonStreamFetchReport::default(),
            rank: StreamRankResult::default(),
            sub_candidates: Vec::new(),
            prefetched_tr_vtt: None,
            skip_segments: None,
            fetched_at: now,
        };
        assert!(!is_prefetched_streams_usable(&empty_cached, &key, now));
    }

    #[test]
    fn browser_url_and_release_url_guards_reject_shell_metacharacters() {
        assert!(is_safe_browser_url("https://github.com/TReaperTR/aether-player/releases"));
        assert!(is_safe_browser_url(LIBMPV_DOWNLOAD_URL));
        assert!(is_safe_browser_url("http://127.0.0.1:11470/stats.json"));

        // Non-HTTP(S) schemes rejected
        assert!(!is_safe_browser_url("file:///C:/Windows/System32/calc.exe"));
        assert!(!is_safe_browser_url("javascript:alert(1)"));
        assert!(!is_safe_browser_url("https://"));
        assert!(!is_safe_browser_url(""));

        // Shell metacharacters (& | < > ^ " \r \n) strictly rejected
        for bad in [
            "https://example.com/?a=1&calc.exe",
            "https://example.com/|whoami",
            "https://example.com/<script>",
            "https://example.com/>out.txt",
            "https://example.com/^cmd",
            "https://example.com/\"&calc",
            "https://example.com/\rcalc",
            "https://example.com/\ncalc",
        ] {
            assert!(
                !is_safe_browser_url(bad),
                "expected shell-unsafe URL to be rejected: {bad:?}"
            );
        }

        // Release URL must match exact GitHub repo prefix AND pass metacharacter guard
        assert!(is_safe_release_download_url(
            "https://github.com/TReaperTR/aether-player/releases/tag/v0.2.0"
        ));
        assert!(!is_safe_release_download_url(
            "https://github.com/evil/repo/releases/tag/v0.2.0"
        ));
        assert!(!is_safe_release_download_url(
            "https://github.com/TReaperTR/aether-player/releases&calc"
        ));
    }

    #[test]
    fn demo_showcase_startup_data_is_strictly_zero_pii() {
        let data = PreloadedStartupData::demo_showcase();
        assert!(data.demo_showcase);
        assert!(
            !data.session.is_authenticated(),
            "demo_showcase must never be authenticated"
        );
        assert!(data.session.email.is_empty());
        assert!(data.session.username.is_none());
        assert!(data.session.user_id.is_none());
        assert!(data.library.entries.is_empty());
        assert!(data.library.collections.is_empty());
        let cfg = data
            .config
            .as_ref()
            .expect("demo_showcase must provide default AppConfig");
        assert!(cfg.ai_sub.api_key.is_empty());
        assert_eq!(cfg.theme, ThemeId::Fusion);
    }

    #[test]
    fn delete_prev_word_handles_spaces_and_unicode() {
        let mut s = "Breaking Bad   ".to_string();
        delete_prev_word(&mut s);
        assert_eq!(s, "Breaking ");
        delete_prev_word(&mut s);
        assert_eq!(s, "");
        delete_prev_word(&mut s);
        assert_eq!(s, "");

        let mut tr = "kış uykusu".to_string();
        delete_prev_word(&mut tr);
        assert_eq!(tr, "kış ");
    }

    #[test]
    fn turkish_windows_altgr_extracts_printable_and_does_not_trigger_ctrl_shortcut() {
        let ks = gpui::Keystroke {
            modifiers: gpui::Modifiers {
                control: true,
                alt: true,
                shift: false,
                platform: false,
                function: false,
            },
            key: "q".to_string(),
            key_char: Some("@".to_string()),
        };
        let is_altgr = ks.modifiers.control && ks.modifiers.alt && !ks.modifiers.platform;
        let ctrl_shortcut = (ks.modifiers.control && !ks.modifiers.alt) || ks.modifiers.platform;
        assert!(is_altgr);
        assert!(!ctrl_shortcut);
        assert_eq!(extract_printable_input(&ks).as_deref(), Some("@"));

        // Plain Alt+q with no key_char must NOT synthesize a raw letter
        let plain_alt = gpui::Keystroke {
            modifiers: gpui::Modifiers {
                control: false,
                alt: true,
                shift: false,
                platform: false,
                function: false,
            },
            key: "q".to_string(),
            key_char: None,
        };
        assert_eq!(extract_printable_input(&plain_alt), None);
    }

    #[test]
    fn stream_ram_cache_enforces_300s_ttl_and_40_entry_oldest_eviction() {
        let mut cache: HashMap<StreamCacheKey, CachedStreamEntry> = HashMap::new();
        let base = Instant::now();
        let mk_key = |i: usize| StreamCacheKey {
            media_type: "movie".to_string(),
            video_id: format!("tt{i:07}"),
            has_debrid: false,
            stream_profile: StreamProfile::Balanced,
            preferred_lang: PreferredLang::default(),
        };

        for i in 0..45 {
            stream_ram_cache_insert(
                &mut cache,
                mk_key(i),
                AddonStreamFetchReport::default(),
                StreamRankResult::default(),
                base + Duration::from_secs(i as u64),
            );
        }
        assert_eq!(cache.len(), STREAM_RAM_CACHE_MAX_ENTRIES);
        // Oldest 5 entries (0..5) must have been evicted
        for i in 0..5 {
            assert!(stream_ram_cache_get(&mut cache, &mk_key(i), base + Duration::from_secs(60)).is_none());
        }
        // Recent entry hits within TTL
        assert!(stream_ram_cache_get(&mut cache, &mk_key(44), base + Duration::from_secs(100)).is_some());
        // Expires at >= 300s
        assert!(stream_ram_cache_get(&mut cache, &mk_key(44), base + Duration::from_secs(344)).is_none());
    }

    #[test]
    fn speculative_video_id_matches_movie_resume_and_s1e1_defaults() {
        let mut lib = LibraryStore {
            version: 1,
            entries: HashMap::new(),
            collections: Vec::new(),
            watch_history: Vec::new(),
        };
        assert_eq!(
            compute_speculative_video_id("movie", "tt15239678", None, &lib),
            (1, None, "tt15239678".to_string())
        );
        assert_eq!(
            compute_speculative_video_id("series", "tt12637874", None, &lib),
            (1, Some((1, 1)), "tt12637874:1:1".to_string())
        );
        lib.update_playback_progress(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            Some(1),
            Some(4),
            120.0,
            3600.0,
        );
        assert_eq!(
            compute_speculative_video_id("series", "tt12637874", None, &lib),
            (1, Some((1, 4)), "tt12637874:1:4".to_string())
        );
        assert_eq!(
            compute_speculative_video_id(
                "series",
                "tt12637874",
                Some(&(2, 3, "tt12637874:2:3".to_string())),
                &lib
            ),
            (2, Some((2, 3)), "tt12637874:2:3".to_string())
        );
    }

    #[test]
    fn merge_search_items_dedup_enriches_primary_hits_without_duplicates() {
        let primary = vec![MetaSummary {
            id: "tt15239678".to_string(),
            media_type: "movie".to_string(),
            name: "Dune: Part Two".to_string(),
            poster: Some("https://imdb.example/poster.jpg".to_string()),
            background: None,
            logo: None,
            description: None,
            release_info: Some("2024".to_string()),
            imdb_rating: None,
            genres: Vec::new(),
            runtime: None,
        }];
        let secondary = vec![
            MetaSummary {
                id: "tt15239678".to_string(),
                media_type: "movie".to_string(),
                name: "Dune: Part Two".to_string(),
                poster: Some("https://cm.example/poster.jpg".to_string()),
                background: Some("https://cm.example/bg.jpg".to_string()),
                logo: None,
                description: Some("Epic sci-fi".to_string()),
                release_info: Some("2024".to_string()),
                imdb_rating: Some("8.5".to_string()),
                genres: vec!["Sci-Fi".to_string()],
                runtime: Some("166 min".to_string()),
            },
            MetaSummary {
                id: "tt1160419".to_string(),
                media_type: "movie".to_string(),
                name: "Dune".to_string(),
                poster: None,
                background: None,
                logo: None,
                description: None,
                release_info: Some("2021".to_string()),
                imdb_rating: Some("8.0".to_string()),
                genres: Vec::new(),
                runtime: None,
            },
        ];
        let merged = merge_search_items_dedup(&primary, &secondary);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "tt15239678");
        assert_eq!(
            merged[0].poster.as_deref(),
            Some("https://imdb.example/poster.jpg")
        );
        assert_eq!(merged[0].imdb_rating.as_deref(), Some("8.5"));
        assert_eq!(merged[0].description.as_deref(), Some("Epic sci-fi"));
        assert_eq!(merged[1].id, "tt1160419");
    }

    #[test]
    fn library_resume_pos_and_smart_series_auto_advance() {
        let mut lib = LibraryStore {
            version: 1,
            entries: HashMap::new(),
            collections: Vec::new(),
            watch_history: Vec::new(),
        };
        // Saved movie mid-watch -> resumes at exact second
        lib.update_playback_progress(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            None,
            None,
            1800.0,
            9960.0,
        );
        assert_eq!(
            compute_library_resume_pos(&lib, "tt15239678", None, None),
            Some(1800.0)
        );
        // Too early (< 15s) or nearly done (>= 94%) -> None
        lib.update_playback_progress(
            "tt0000001",
            "movie",
            "Short Start",
            None,
            None,
            None,
            None,
            10.0,
            3600.0,
        );
        assert_eq!(compute_library_resume_pos(&lib, "tt0000001", None, None), None);
        lib.update_playback_progress(
            "tt0000002",
            "movie",
            "Almost Done",
            None,
            None,
            None,
            None,
            3500.0,
            3600.0,
        );
        assert_eq!(compute_library_resume_pos(&lib, "tt0000002", None, None), None);

        // Series episode >= 92% watched auto-advances to next episode; finale falls back to saved
        let ep1 = EpisodeInfo {
            id: "tt12637874:1:1".into(),
            season: 1,
            episode: 1,
            title: "The End".into(),
            thumbnail: None,
            overview: None,
            released: None,
        };
        let ep2 = EpisodeInfo {
            id: "tt12637874:1:2".into(),
            season: 1,
            episode: 2,
            title: "The Target".into(),
            thumbnail: None,
            overview: None,
            released: None,
        };
        let detail = MetaDetail {
            id: "tt12637874".into(),
            media_type: "series".into(),
            name: "Fallout".into(),
            poster: None,
            background: None,
            logo: None,
            description: None,
            release_info: None,
            year: None,
            runtime: None,
            imdb_rating: None,
            genres: Vec::new(),
            director: Vec::new(),
            writer: Vec::new(),
            cast: Vec::new(),
            episodes: vec![ep1.clone(), ep2.clone()],
            seasons: vec![1],
            trailer_yt_id: None,
            trailers: Vec::new(),
        };
        lib.update_playback_progress(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            Some(1),
            Some(1),
            3350.0,
            3600.0,
        );
        let picked = pick_initial_series_episode(&detail, &lib).expect("picked next ep");
        assert_eq!((picked.season, picked.episode), (1, 2));
        // Resume pos for ep2 is None since saved pos belonged to ep1
        assert_eq!(
            compute_library_resume_pos(&lib, "tt12637874", Some(1), Some(2)),
            None
        );

        // Finale >= 92% falls back cleanly to saved finale episode
        lib.update_playback_progress(
            "tt12637874",
            "series",
            "Fallout",
            None,
            None,
            Some(1),
            Some(2),
            3400.0,
            3600.0,
        );
        let picked_finale = pick_initial_series_episode(&detail, &lib).expect("picked finale");
        assert_eq!((picked_finale.season, picked_finale.episode), (1, 2));
    }

    #[test]
    fn build_failover_candidate_list_prioritizes_clicked_and_excludes_blacklisted() {
        let mk_stream = |idx: usize, addon: &str, hash: &str| RawAddonStream {
            addon_id: format!("com.test.{addon}"),
            addon_name: addon.to_string(),
            name: format!("{addon}\n1080p"),
            title: format!("Movie.2024.1080p.WEB-DL-GRP{idx}.mkv\n150 4.0 GB"),
            description: String::new(),
            url: None,
            external_url: None,
            info_hash: Some(hash.to_string()),
            file_idx: Some(0),
            sources: Vec::new(),
            filename: Some(format!("Movie.2024.1080p.WEB-DL-GRP{idx}.mkv")),
            binge_group: None,
            video_size: Some(4_294_967_296),
            request_headers: Default::default(),
            is_external_hint: false,
        };
        let raw = vec![
            mk_stream(0, "Torrentio", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            mk_stream(1, "Comet", "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            mk_stream(2, "MediaFusion", "cccccccccccccccccccccccccccccccccccccccc"),
            mk_stream(3, "Jacketio", "dddddddddddddddddddddddddddddddddddddddd"),
            mk_stream(4, "KnightCrawler", "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee"),
            mk_stream(5, "Peerflix", "ffffffffffffffffffffffffffffffffffffffff"),
        ];
        let rank = rank_streams_with_context(
            &raw,
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
            &RankContext::default(),
        );
        let clicked = rank.ranked[2].clone();
        let mut bl = HashSet::new();
        bl.insert(stream_blacklist_key(&rank.ranked[0].stream));

        let list = build_failover_candidate_list(
            &clicked,
            &rank.failover_queue,
            &rank.ranked,
            &bl,
            true,
        );
        assert_eq!(list.len(), FAILOVER_MAX_CANDIDATES);
        assert_eq!(
            stream_blacklist_key(&list[0].stream),
            stream_blacklist_key(&clicked.stream)
        );
        assert!(
            !list
                .iter()
                .any(|c| stream_blacklist_key(&c.stream) == stream_blacklist_key(&rank.ranked[0].stream)),
            "blacklisted stream must be excluded when non-blacklisted backups exist"
        );
    }

    #[test]
    fn ai_ready_for_auto_supports_free_ollama_local_and_localhost_openai_compatible() {
        let mut cfg = AiSubtitleConfig::default();
        for p in [
            AiSubtitleProvider::Auto,
            AiSubtitleProvider::FreeCloud,
            AiSubtitleProvider::GoogleTranslate,
            AiSubtitleProvider::Ollama,
        ] {
            cfg.provider = p;
            assert!(is_ai_ready_for_auto(&cfg, false));
        }

        cfg.provider = AiSubtitleProvider::BuiltinLocal;
        assert!(!is_ai_ready_for_auto(&cfg, false));
        assert!(is_ai_ready_for_auto(&cfg, true));

        cfg.provider = AiSubtitleProvider::OpenAiCompatible;
        cfg.api_key.clear();
        cfg.base_url = "https://api.openai.com/v1".to_string();
        if !cfg.has_explicit_or_env_key() {
            assert!(!is_ai_ready_for_auto(&cfg, false));
        }
        cfg.base_url = "http://127.0.0.1:1234/v1".to_string();
        assert!(is_ai_ready_for_auto(&cfg, false));
        cfg.base_url = "http://localhost:8080/v1".to_string();
        assert!(is_ai_ready_for_auto(&cfg, false));
    }

    #[test]
    fn ordered_english_ai_sources_and_embedded_non_forced_track_priority() {
        let mut forced_tr = sample_mpv_sub_track(1, Some("tur"), Some("subrip"), false, Some(2));
        forced_tr.forced = true;
        let full_tr = sample_mpv_sub_track(2, Some("tur"), Some("subrip"), false, Some(3));
        let emb_en = sample_mpv_sub_track(3, Some("eng"), Some("subrip"), false, Some(4));
        let tracks = vec![forced_tr, full_tr, emb_en];

        let bl_sids = HashSet::new();
        let chosen_tr = find_embedded_non_forced_sub_track(&tracks, "tr", &bl_sids)
            .expect("must pick non-forced embedded TR track");
        assert_eq!(chosen_tr.id, 2);

        let mut bl_tr = HashSet::new();
        bl_tr.insert(2);
        assert!(find_embedded_non_forced_sub_track(&tracks, "tr", &bl_tr).is_none());

        let cands = vec![
            sample_sub_cand("en_high", "en", 92),
            sample_sub_cand("en_low", "en", 70),
        ];
        let ordered = build_ordered_english_ai_sources(
            &cands,
            &tracks,
            true,
            &HashSet::new(),
            &HashSet::new(),
        );
        assert_eq!(ordered.len(), 3);
        assert!(matches!(ordered[0], AiSubSource::Online { index: 0, .. }));
        assert!(matches!(ordered[1], AiSubSource::Embedded { mpv_sid: 3, .. }));
        assert!(matches!(ordered[2], AiSubSource::Online { index: 1, .. }));
    }

    #[test]
    fn bounded_cache_insert_caps_tr_and_reviews_caches_deterministically() {
        let mut map = HashMap::new();
        let mut order = VecDeque::new();
        for i in 0..850 {
            bounded_cache_insert(
                &mut map,
                &mut order,
                format!("k{i}"),
                format!("v{i}"),
                TR_CACHE_MAX_ENTRIES,
            );
        }
        assert_eq!(map.len(), TR_CACHE_MAX_ENTRIES);
        assert!(!map.contains_key("k0"));
        assert!(!map.contains_key("k49"));
        assert!(map.contains_key("k50"));
        assert!(map.contains_key("k849"));
    }

    #[test]
    fn v5_zoom_modes_sleep_timer_skip_guards_and_nearby_cues_behave_accurately() {
        // Extended 5-mode VideoZoomMode cycle + mutually exclusive panscan & aspect_override
        let mut mode = VideoZoomMode::Fit;
        let mut visited = Vec::new();
        for _ in 0..5 {
            visited.push(mode);
            mode = mode.next();
        }
        assert_eq!(visited, VideoZoomMode::ALL);
        assert_eq!(mode, VideoZoomMode::Fit);
        assert_eq!(VideoZoomMode::Aspect16_9.panscan(), 0.0);
        assert_eq!(VideoZoomMode::Aspect16_9.aspect_override(), "16:9");
        assert_eq!(VideoZoomMode::Aspect4_3.panscan(), 0.0);
        assert_eq!(VideoZoomMode::Aspect4_3.aspect_override(), "4:3");
        assert_eq!(VideoZoomMode::Fill.panscan(), 1.0);
        assert_eq!(VideoZoomMode::Fill.aspect_override(), "-1");

        // SleepTimerMode defaults & labels
        assert_eq!(SleepTimerMode::default(), SleepTimerMode::Off);
        assert_eq!(SleepTimerMode::Off.label_tr(), "Kapalı");
        assert_eq!(SleepTimerMode::Minutes(30).label_tr(), "30 dk");
        assert_eq!(SleepTimerMode::EndOfEpisode.label_tr(), "Bölüm Sonu");

        // LocalFile AiSubSource formatting
        let local = AiSubSource::LocalFile {
            path: PathBuf::from("C:/subs/ep1.srt"),
            label: "ep1.srt".to_string(),
        };
        assert_eq!(local.display_label(), "Yerel: ep1.srt");
        assert!(local.source_key().starts_with("local:"));

        // Supported subtitle drag-drop extensions
        for ok in [
            "movie.srt",
            "MOVIE.VTT",
            "anime.ass",
            "old.ssa",
            "microdvd.sub",
            "pack.zip",
            "compressed.gz",
        ] {
            assert!(is_supported_subtitle_drop_path(Path::new(ok)), "should accept {ok}");
        }
        for bad in ["video.mkv", "video.mp4", "notes.txt", "setup.exe", "noext"] {
            assert!(!is_supported_subtitle_drop_path(Path::new(bad)), "should reject {bad}");
        }

        // Open-ended Credits clamping + auto-skip segment guard
        let mut segs = vec![
            SkipSegment {
                id: "intro-1".into(),
                kind: SkipSegmentKind::Intro,
                start_sec: 10.0,
                end_sec: 95.0,
                is_end_credits: false,
            },
            SkipSegment {
                id: "credits-1".into(),
                kind: SkipSegmentKind::Credits,
                start_sec: 2300.0,
                end_sec: 2480.0,
                is_end_credits: true,
            },
        ];
        clamp_open_ended_credits_segments(&mut segs, 2550.0);
        assert_eq!(segs[1].end_sec, 2550.0);
        clamp_open_ended_credits_segments(&mut segs, 2360.0);
        assert_eq!(segs[1].end_sec, 2360.0);

        assert!(should_auto_skip_segment(SkipSegmentKind::Intro, true, false));
        assert!(!should_auto_skip_segment(SkipSegmentKind::Intro, false, true));
        assert!(should_auto_skip_segment(SkipSegmentKind::Recap, false, true));
        assert!(!should_auto_skip_segment(SkipSegmentKind::Recap, true, false));
        assert!(!should_auto_skip_segment(SkipSegmentKind::Credits, true, true));
        assert!(!should_auto_skip_segment(SkipSegmentKind::Preview, true, true));

        // P2 #17: Forced / Signs / Songs embedded EN tracks excluded from AI sources
        let mut signs_en = sample_mpv_sub_track(10, Some("eng"), Some("ass"), false, Some(2));
        signs_en.title = Some("English (Signs & Songs)".to_string());
        let mut forced_en = sample_mpv_sub_track(11, Some("eng"), Some("subrip"), false, Some(3));
        forced_en.title = Some("English Forced".to_string());
        let mut full_en = sample_mpv_sub_track(12, Some("eng"), Some("subrip"), false, Some(4));
        full_en.title = Some("English Full".to_string());
        let tracks = vec![signs_en, forced_en, full_en];
        let ordered = build_ordered_english_ai_sources(
            &[],
            &tracks,
            true,
            &HashSet::new(),
            &HashSet::new(),
        );
        assert_eq!(ordered.len(), 1);
        assert!(matches!(ordered[0], AiSubSource::Embedded { mpv_sid: 12, .. }));
        let best = best_english_subtitle_source_in(&[], &tracks, true);
        assert!(matches!(best, Some(AiSubSource::Embedded { mpv_sid: 12, .. })));

        // Nearby 5 cues around playback cursor
        let cues: Vec<SubtitleCue> = (0..10)
            .map(|i| SubtitleCue {
                start_sec: (i * 10) as f64,
                end_sec: (i * 10 + 4) as f64,
                text: format!("Line {i}"),
            })
            .collect();
        let near = select_nearby_cues(&cues, 52.0, (1.0, 0.0));
        assert_eq!(near.len(), 5);
        assert_eq!(near[0].0, 3);
        assert_eq!(near[2].0, 5);
        assert_eq!(near[4].0, 7);

        // P2 #12: write_atomic_json leaves zero leftover .tmp files
        let dir = std::env::temp_dir().join(format!(
            "aether-atomic-json-test-{}",
            uuid::Uuid::new_v4()
        ));
        let target = dir.join("config.json");
        write_atomic_json(&target, |tmp| {
            std::fs::write(tmp, b"{\"ok\":true}")?;
            Ok(())
        });
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"ok\":true}");
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["config.json".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn app_and_ui_mod_contain_zero_unicode_emojis() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        for rel in [
            "src/app.rs",
            "src/ui/mod.rs",
            "src/ui/command_palette.rs",
            "src/ui/calendar.rs",
            "src/ui/person_drawer.rs",
        ] {
            let content = std::fs::read_to_string(root.join(rel))
                .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
            for (line_idx, line) in content.lines().enumerate() {
                for ch in line.chars() {
                    let cp = ch as u32;
                    let is_emoji = (0x1F000..=0x1FFFF).contains(&cp)
                        || (0x2600..=0x27BF).contains(&cp)
                        || (0x231A..=0x23FA).contains(&cp)
                        || cp == 0xFE0F;
                    assert!(
                        !is_emoji,
                        "{rel}:{} contains forbidden Unicode emoji U+{cp:04X} ({ch})",
                        line_idx + 1
                    );
                }
            }
        }
    }

    #[test]
    fn v6_bootstrap_promotion_and_staged_update_helpers_behave_accurately() {
        // 1. Promoting a running background Libmpv bootstrap flips blocks_playback without restarting
        let mut state = FirstRunBootstrapState::Running {
            active: RuntimeComponent::Libmpv,
            completed_steps: 0,
            total_steps: 3,
            percent: 42,
            label: "Video motoru indiriliyor...".to_string(),
            blocks_playback: false,
        };
        assert!(!promote_running_bootstrap_for_component(
            &mut state,
            RuntimeComponent::StreamingServer,
            None,
        ));
        assert!(promote_running_bootstrap_for_component(
            &mut state,
            RuntimeComponent::Libmpv,
            Some("Video motoru hazırlanıyor..."),
        ));
        assert_eq!(
            state,
            FirstRunBootstrapState::Running {
                active: RuntimeComponent::Libmpv,
                completed_steps: 0,
                total_steps: 3,
                percent: 42,
                label: "Video motoru hazırlanıyor...".to_string(),
                blocks_playback: true,
            }
        );

        // Non-running states are never promoted
        let mut idle = FirstRunBootstrapState::Idle;
        assert!(!promote_running_bootstrap_for_component(
            &mut idle,
            RuntimeComponent::Libmpv,
            None,
        ));

        // 2. Synthesizing ReleaseInfo from a restart-persistent StagedUpdate
        let staged = StagedUpdate {
            version: "0.7.0".to_string(),
            staged_exe_path: PathBuf::from("aether-gpui.new.exe"),
            target_exe_path: PathBuf::from("aether-gpui.exe"),
        };
        let info = synthesize_staged_release_info(&staged);
        assert_eq!(info.version, "0.7.0");
        assert_eq!(info.tag_name, "v0.7.0");
        assert!(is_safe_release_download_url(&info.html_url));
        assert!(info.has_auto_update_assets());

        // 3. Silent background pre-staging decision gate
        assert!(should_trigger_silent_update_staging(
            false,
            true,
            true,
            true,
            None,
            None,
            false,
            false,
            "0.7.0",
        ));
        // Blocked in demo mode, when auto_download_updates is false, during playback, or already staged/dismissed
        assert!(!should_trigger_silent_update_staging(
            true, true, true, true, None, None, false, false, "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false, false, true, true, None, None, false, false, "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false, true, false, true, None, None, false, false, "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false, true, true, false, None, None, false, false, "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false,
            true,
            true,
            true,
            Some("0.7.0"),
            None,
            false,
            false,
            "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false,
            true,
            true,
            true,
            None,
            Some("0.7.0"),
            false,
            false,
            "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false, true, true, true, None, None, true, false, "0.7.0",
        ));
        assert!(!should_trigger_silent_update_staging(
            false, true, true, true, None, None, false, true, "0.7.0",
        ));
    }
}
