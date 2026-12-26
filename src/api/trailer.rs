use anyhow::{anyhow, Result};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::imdb_http::post_imdb_graphql;
use super::stremio::{extract_imdb_id, MetaDetail};

pub const IMDB_GRAPHQL_PRIMARY_URL: &str = "https://caching.graphql.imdb.com/";
pub const IMDB_GRAPHQL_FALLBACK_URL: &str = "https://api.graphql.imdb.com/";
pub const TRAILER_RESOLVE_TIMEOUT_SECS: u64 = 8;
/// 6-hour cache TTL — safely within IMDb's 24-hour signed CloudFront stream URL lifetime.
pub const TRAILER_CACHE_TTL_SECS: u64 = 6 * 3600;
const TRAILER_CACHE_MAX_ENTRIES: usize = 128;

const IMDB_TITLE_TRAILERS_QUERY: &str = r#"query TitleTrailers($id: ID!) {
  title(id: $id) {
    id
    titleText { text }
    primaryVideos(first: 8) {
      edges {
        node {
          id
          name { value }
          runtime { value }
          contentType { displayName { value } }
          playbackURLs {
            displayName { value }
            videoDefinition
            videoMimeType
            url
          }
        }
      }
    }
  }
}"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedTrailer {
    pub stream_url: String,
    pub title: String,
    pub source_label: String,
    pub watch_url: String,
    #[serde(default)]
    pub http_headers: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
struct CachedTrailer {
    resolved: ResolvedTrailer,
    cached_at: Instant,
}

fn trailer_cache() -> &'static RwLock<HashMap<String, CachedTrailer>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedTrailer>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn trailer_cache_key(imdb_id: &str, yt_ids: &[String]) -> Option<String> {
    if let Some(tt) = extract_imdb_id(imdb_id) {
        return Some(format!("imdb:{}", tt.to_ascii_lowercase()));
    }
    for yt in yt_ids {
        if let Some(clean) = normalize_youtube_id(yt) {
            return Some(format!("yt:{clean}"));
        }
        let trimmed = yt.trim();
        if is_direct_video_stream_url(trimmed) {
            return Some(format!("url:{trimmed}"));
        }
    }
    None
}

/// Clears the thread-safe in-memory resolved trailer cache (primarily for unit tests).
pub fn clear_trailer_cache() {
    trailer_cache().write().clear();
}

/// Returns a fresh cached `ResolvedTrailer` if one exists within `TRAILER_CACHE_TTL_SECS`.
pub fn get_cached_trailer(imdb_id: &str, yt_ids: &[String]) -> Option<ResolvedTrailer> {
    let key = trailer_cache_key(imdb_id, yt_ids)?;
    get_cached_trailer_by_key(&key, Duration::from_secs(TRAILER_CACHE_TTL_SECS))
}

fn get_cached_trailer_by_key(key: &str, ttl: Duration) -> Option<ResolvedTrailer> {
    let guard = trailer_cache().read();
    let entry = guard.get(key)?;
    if entry.cached_at.elapsed() < ttl {
        Some(entry.resolved.clone())
    } else {
        None
    }
}

fn put_cached_trailer(key: String, resolved: ResolvedTrailer) {
    let ttl = Duration::from_secs(TRAILER_CACHE_TTL_SECS);
    let mut guard = trailer_cache().write();
    guard.retain(|_, v| v.cached_at.elapsed() < ttl);
    if guard.len() >= TRAILER_CACHE_MAX_ENTRIES && !guard.contains_key(&key) {
        if let Some(oldest_key) = guard
            .iter()
            .min_by_key(|(_, v)| v.cached_at)
            .map(|(k, _)| k.clone())
        {
            guard.remove(&oldest_key);
        }
    }
    guard.insert(
        key,
        CachedTrailer {
            resolved,
            cached_at: Instant::now(),
        },
    );
}

/// Extracts and validates a clean YouTube video ID from a raw ID (`U2Qp5pL3ovA`) or URL
/// (`youtube.com/watch?v=...`, `youtu.be/...`, `youtube.com/embed/...`, `youtube.com/shorts/...`).
pub fn normalize_youtube_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let candidate = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let parsed = url::Url::parse(trimmed).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        if host == "youtu.be" || host.ends_with(".youtu.be") {
            parsed
                .path_segments()?
                .find(|s| !s.is_empty())?
                .to_string()
        } else if host == "youtube.com"
            || host.ends_with(".youtube.com")
            || host == "youtube-nocookie.com"
            || host.ends_with(".youtube-nocookie.com")
        {
            if let Some((_, v)) = parsed.query_pairs().find(|(k, _)| k == "v") {
                v.into_owned()
            } else {
                let segs: Vec<&str> = parsed
                    .path_segments()
                    .map(|it| it.filter(|s| !s.is_empty()).collect())
                    .unwrap_or_default();
                if segs.len() >= 2 && matches!(segs[0], "embed" | "shorts" | "live" | "v") {
                    segs[1].to_string()
                } else {
                    return None;
                }
            }
        } else {
            return None;
        }
    } else {
        let stripped = trimmed
            .strip_prefix("yt:")
            .or_else(|| trimmed.strip_prefix("YT:"))
            .unwrap_or(trimmed);
        stripped
            .split(['?', '&', '#', '/'])
            .next()
            .unwrap_or("")
            .trim()
            .to_string()
    };

    if (6..=24).contains(&candidate.len())
        && candidate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        Some(candidate)
    } else {
        None
    }
}

/// Returns a clean browser-openable YouTube watch URL (`https://www.youtube.com/watch?v=<id>`).
pub fn youtube_watch_url(yt_id: &str) -> String {
    if let Some(clean) = normalize_youtube_id(yt_id) {
        return format!("https://www.youtube.com/watch?v={clean}");
    }
    let trimmed = yt_id.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    "https://www.youtube.com/".to_string()
}

/// Returns a clean browser-openable IMDb video gallery / video page URL for an IMDb title (`tt...`)
/// or video (`vi...`) ID.
pub fn imdb_video_page_url(imdb_id: &str) -> String {
    if let Some(tt) = extract_imdb_id(imdb_id) {
        return format!("https://www.imdb.com/title/{tt}/videogallery/");
    }
    let trimmed = imdb_id.trim();
    if trimmed.len() >= 4
        && trimmed.starts_with("vi")
        && trimmed[2..].bytes().all(|b| b.is_ascii_digit())
    {
        return format!("https://www.imdb.com/video/{trimmed}/");
    }
    if !trimmed.is_empty() {
        return format!(
            "https://www.imdb.com/find/?q={}",
            urlencoding::encode(trimmed)
        );
    }
    "https://www.imdb.com/".to_string()
}

/// Computes the cleanest browser fallback URL when no direct playable trailer stream is available.
pub fn best_trailer_watch_url(imdb_id: &str, yt_ids: &[String], title: &str) -> String {
    for yt in yt_ids {
        if let Some(clean) = normalize_youtube_id(yt) {
            return format!("https://www.youtube.com/watch?v={clean}");
        }
    }
    if let Some(tt) = extract_imdb_id(imdb_id) {
        return imdb_video_page_url(&tt);
    }
    let trimmed_title = title.trim();
    if !trimmed_title.is_empty() {
        return format!(
            "https://www.youtube.com/results?search_query={}",
            urlencoding::encode(&format!("{trimmed_title} official trailer"))
        );
    }
    "https://www.imdb.com/".to_string()
}

fn is_direct_video_stream_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let path_part = lower.split('?').next().unwrap_or(&lower);
    path_part.ends_with(".mp4")
        || path_part.ends_with(".m3u8")
        || path_part.ends_with(".webm")
        || path_part.ends_with(".mkv")
}

fn str_field(val: &Value, key: &str) -> Option<String> {
    val.get(key)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn nested_value_str(val: &Value, key: &str) -> Option<String> {
    val.get(key).and_then(|child| {
        child
            .get("value")
            .and_then(|v| v.as_str())
            .or_else(|| child.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    })
}

fn rank_playback_format(definition: &str, mime_type: &str, url: &str) -> Option<(&'static str, i32)> {
    let u = url.trim();
    if !(u.starts_with("http://") || u.starts_with("https://")) {
        return None;
    }
    let def = definition.trim().to_ascii_uppercase();
    let mime = mime_type.trim().to_ascii_uppercase();
    let path_lower = u
        .split('?')
        .next()
        .unwrap_or(u)
        .to_ascii_lowercase();

    let is_mp4 = mime == "MP4" || mime.contains("VIDEO/MP4") || path_lower.ends_with(".mp4");
    let is_m3u8 = mime == "M3U8"
        || mime.contains("MPEGURL")
        || mime.contains("HLS")
        || path_lower.ends_with(".m3u8");
    let is_webm = mime == "WEBM" || mime.contains("WEBM") || path_lower.ends_with(".webm");

    if is_mp4 {
        match def.as_str() {
            "DEF_1080P" => Some(("IMDb · 1080p MP4", 500)),
            "DEF_720P" => Some(("IMDb · 720p MP4", 450)),
            "DEF_480P" => Some(("IMDb · 480p MP4", 350)),
            "DEF_SD" => Some(("IMDb · SD MP4", 300)),
            _ => Some(("IMDb · MP4", 250)),
        }
    } else if is_m3u8 {
        if def == "DEF_AUTO" {
            Some(("IMDb · HLS", 400))
        } else {
            Some(("IMDb · HLS", 220))
        }
    } else if is_webm {
        // Strictly lowest priority so MP4/M3U8 always wins for universal D3D11 H.264 hwdec
        Some(("IMDb · WebM", 50))
    } else {
        None
    }
}

fn score_imdb_video_node(
    idx: usize,
    content_type: &str,
    runtime_secs: u64,
    clip_name: &str,
) -> i32 {
    let mut score = 0i32;

    let ct_lower = content_type.to_ascii_lowercase();
    if ct_lower == "trailer" {
        score += 1000;
    } else if ct_lower.contains("teaser") {
        score += 600;
    }

    if (55..=240).contains(&runtime_secs) {
        score += 300;
    } else if (40..55).contains(&runtime_secs) || (241..=320).contains(&runtime_secs) {
        score += 150;
    } else if runtime_secs > 0 && runtime_secs < 40 {
        score -= 150;
    }

    let name_lower = clip_name.to_ascii_lowercase();
    if name_lower.contains("official trailer") {
        score += 160;
    } else if name_lower.contains("trailer") {
        score += 100;
    } else if name_lower.contains("teaser") {
        score += 50;
    }

    if name_lower.contains("now streaming")
        || name_lower.contains("tv spot")
        || name_lower.contains("commercial")
    {
        score -= 150;
    }
    if name_lower.contains("featurette")
        || name_lower.contains("behind the scenes")
        || name_lower.contains("interview")
    {
        score -= 200;
    }

    // Slight recency preference so newer season trailers win ties
    score -= (idx as i32) * 8;
    score
}

fn format_trailer_display_title(show_title: &str, clip_name: &str) -> String {
    let show = show_title.trim();
    let clip = clip_name.trim();
    match (show.is_empty(), clip.is_empty()) {
        (true, true) => "Fragman".to_string(),
        (true, false) => clip.to_string(),
        (false, true) => format!("{show} — Fragman"),
        (false, false) => {
            if clip.to_ascii_lowercase().contains(&show.to_ascii_lowercase()) {
                clip.to_string()
            } else {
                format!("{show} — {clip}")
            }
        }
    }
}

/// Pure IMDb GraphQL `TitleTrailers` parser & smart trailer ranker (100% unit-testable offline).
/// Ranks full official trailers ahead of 15-30s TV spots/clips and prefers 1080p MP4 -> 720p MP4
/// -> HLS -> 480p MP4 -> SD MP4 (skipping WebM whenever H.264 MP4/HLS is available).
pub fn select_best_imdb_trailer(
    json: &Value,
    imdb_id: &str,
    yt_ids: &[String],
    fallback_title: &str,
) -> Option<ResolvedTrailer> {
    let title_obj = json.get("data")?.get("title")?;
    let graphql_title = title_obj
        .get("titleText")
        .and_then(|t| str_field(t, "text"))
        .unwrap_or_default();
    let show_title = if !fallback_title.trim().is_empty() {
        fallback_title.trim()
    } else if !graphql_title.is_empty() {
        graphql_title.as_str()
    } else {
        imdb_id.trim()
    };

    let edges = title_obj
        .get("primaryVideos")
        .and_then(|pv| pv.get("edges"))
        .and_then(|e| e.as_array())?;

    let mut best: Option<(i32, i32, ResolvedTrailer)> = None;

    for (idx, edge) in edges.iter().enumerate() {
        let node = edge.get("node").unwrap_or(edge);
        let playback_urls = match node.get("playbackURLs").and_then(|p| p.as_array()) {
            Some(arr) if !arr.is_empty() => arr,
            _ => continue,
        };

        let mut best_format: Option<(i32, &'static str, String)> = None;
        for pb in playback_urls {
            let Some(url) = str_field(pb, "url") else {
                continue;
            };
            let def = str_field(pb, "videoDefinition").unwrap_or_default();
            let mime = str_field(pb, "videoMimeType").unwrap_or_default();
            if let Some((label, fmt_score)) = rank_playback_format(&def, &mime, &url) {
                if best_format
                    .as_ref()
                    .map(|(prev_score, _, _)| fmt_score > *prev_score)
                    .unwrap_or(true)
                {
                    best_format = Some((fmt_score, label, url));
                }
            }
        }

        let Some((fmt_score, source_label, stream_url)) = best_format else {
            continue;
        };

        let video_id = str_field(node, "id").unwrap_or_default();
        let clip_name = nested_value_str(node, "name").unwrap_or_default();
        let runtime_secs = node
            .get("runtime")
            .and_then(|r| r.get("value").or(Some(r)))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        let content_type = node
            .get("contentType")
            .and_then(|ct| ct.get("displayName"))
            .and_then(|dn| dn.get("value").or(Some(dn)))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();

        let node_score = score_imdb_video_node(idx, content_type, runtime_secs, &clip_name);
        let watch_url = yt_ids
            .iter()
            .find_map(|yt| normalize_youtube_id(yt).map(|id| format!("https://www.youtube.com/watch?v={id}")))
            .unwrap_or_else(|| {
                if video_id.starts_with("vi") {
                    imdb_video_page_url(&video_id)
                } else {
                    imdb_video_page_url(imdb_id)
                }
            });

        let candidate = ResolvedTrailer {
            stream_url,
            title: format_trailer_display_title(show_title, &clip_name),
            source_label: source_label.to_string(),
            watch_url,
            // Bare libmpv plays imdb-video.media-imdb.com MP4/HLS cleanly with zero custom headers
            http_headers: BTreeMap::new(),
        };

        let replaces = match best {
            None => true,
            Some((prev_node_score, prev_fmt_score, _)) => {
                (node_score, fmt_score) > (prev_node_score, prev_fmt_score)
            }
        };
        if replaces {
            best = Some((node_score, fmt_score, candidate));
        }
    }

    best.map(|(_, _, trailer)| trailer)
}

type TrailerInFlightTx =
    tokio::sync::broadcast::Sender<std::result::Result<ResolvedTrailer, String>>;

fn trailer_in_flight() -> &'static parking_lot::Mutex<HashMap<String, TrailerInFlightTx>> {
    static MAP: OnceLock<parking_lot::Mutex<HashMap<String, TrailerInFlightTx>>> = OnceLock::new();
    MAP.get_or_init(|| parking_lot::Mutex::new(HashMap::new()))
}

struct TrailerInFlightGuard(String);
impl Drop for TrailerInFlightGuard {
    fn drop(&mut self) {
        trailer_in_flight().lock().remove(&self.0);
    }
}

/// Resolves a real, direct-playable 1080p/720p MP4 or HLS trailer stream for in-app `libmpv` playback:
/// 1. Returns immediately from the thread-safe 6-hour in-memory cache when already resolved (~0ms).
/// 2. Coalesces concurrent requests for the same title via single-flight deduplication.
/// 3. Primary engine: shared pooled HTTP/2 IMDb GraphQL (`caching.graphql.imdb.com` with `+380ms`
///    staggered failover to `api.graphql.imdb.com`, strictly bounded to 8s).
/// 4. Fallback: direct `.mp4`/`.m3u8` URL if supplied by an addon in `yt_ids`.
///
/// If all direct stream resolvers fail, callers should fall back to `youtube_watch_url` /
/// `imdb_video_page_url` / `best_trailer_watch_url` in the system browser.
pub async fn resolve_trailer_stream(
    imdb_id: &str,
    yt_ids: &[String],
    title: &str,
) -> Result<ResolvedTrailer> {
    let cache_key = trailer_cache_key(imdb_id, yt_ids);
    if let Some(ref key) = cache_key {
        if let Some(hit) = get_cached_trailer_by_key(key, Duration::from_secs(TRAILER_CACHE_TTL_SECS))
        {
            return Ok(hit);
        }
    }

    // Direct playable video URL pass-through (if a custom Stremio addon supplied a raw MP4/HLS URL)
    if let Some(direct) = yt_ids
        .iter()
        .map(|s| s.trim())
        .find(|s| is_direct_video_stream_url(s))
    {
        let resolved = ResolvedTrailer {
            stream_url: direct.to_string(),
            title: format_trailer_display_title(title, ""),
            source_label: if direct.to_ascii_lowercase().contains(".m3u8") {
                "Addon · HLS".to_string()
            } else {
                "Addon · MP4".to_string()
            },
            watch_url: best_trailer_watch_url(imdb_id, yt_ids, title),
            http_headers: BTreeMap::new(),
        };
        if let Some(key) = cache_key {
            put_cached_trailer(key, resolved.clone());
        }
        return Ok(resolved);
    }

    let clean_imdb = extract_imdb_id(imdb_id).ok_or_else(|| {
        anyhow!("No resolvable IMDb ID for direct trailer playback (fallback browser URL available)")
    })?;

    let flight_key = clean_imdb.to_ascii_lowercase();
    enum FlightSlot {
        Follower(tokio::sync::broadcast::Receiver<std::result::Result<ResolvedTrailer, String>>),
        Leader(TrailerInFlightTx),
    }
    let slot = {
        let mut map = trailer_in_flight().lock();
        if let Some(existing_tx) = map.get(&flight_key) {
            FlightSlot::Follower(existing_tx.subscribe())
        } else {
            let (tx, _rx) = tokio::sync::broadcast::channel(1);
            map.insert(flight_key.clone(), tx.clone());
            FlightSlot::Leader(tx)
        }
    };
    let leader_tx = match slot {
        FlightSlot::Follower(mut rx) => match rx.recv().await {
            Ok(Ok(resolved)) => return Ok(resolved),
            Ok(Err(err_msg)) => return Err(anyhow!("{err_msg}")),
            Err(_) => {
                // Leader dropped; check cache then fall through to fetch directly.
                if let Some(ref key) = cache_key {
                    if let Some(hit) =
                        get_cached_trailer_by_key(key, Duration::from_secs(TRAILER_CACHE_TTL_SECS))
                    {
                        return Ok(hit);
                    }
                }
                None
            }
        },
        FlightSlot::Leader(tx) => Some(tx),
    };
    let _guard = leader_tx
        .as_ref()
        .map(|_| TrailerInFlightGuard(flight_key.clone()));

    let outcome: Result<ResolvedTrailer> = async {
        let body = post_imdb_graphql(
            IMDB_TITLE_TRAILERS_QUERY,
            json!({ "id": clean_imdb }),
            Some("TitleTrailers"),
            TRAILER_RESOLVE_TIMEOUT_SECS,
        )
        .await
        .map_err(|e| anyhow!("IMDb trailer resolver failed for {clean_imdb}: {e}"))?;

        let resolved =
            select_best_imdb_trailer(&body, &clean_imdb, yt_ids, title).ok_or_else(|| {
                anyhow!("No playable IMDb trailer stream found for {clean_imdb}")
            })?;

        if let Some(key) = cache_key {
            put_cached_trailer(key, resolved.clone());
        }
        Ok(resolved)
    }
    .await;

    if let Some(tx) = leader_tx {
        match &outcome {
            Ok(res) => {
                let _ = tx.send(Ok(res.clone()));
            }
            Err(err) => {
                let _ = tx.send(Err(err.to_string()));
            }
        }
    }

    outcome
}

/// Convenience wrapper resolving an in-app trailer directly from a `MetaDetail`.
pub async fn resolve_trailer_for_meta(meta: &MetaDetail) -> Result<ResolvedTrailer> {
    let yt_ids = meta.trailer_yt_ids();
    resolve_trailer_stream(&meta.id, &yt_ids, &meta.name).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_and_imdb_url_normalization() {
        assert_eq!(
            normalize_youtube_id("U2Qp5pL3ovA"),
            Some("U2Qp5pL3ovA".to_string())
        );
        assert_eq!(
            normalize_youtube_id("https://www.youtube.com/watch?v=U2Qp5pL3ovA&t=42s"),
            Some("U2Qp5pL3ovA".to_string())
        );
        assert_eq!(
            normalize_youtube_id("https://youtu.be/aaQSScwZPbA?si=xyz"),
            Some("aaQSScwZPbA".to_string())
        );
        assert_eq!(
            normalize_youtube_id("https://www.youtube.com/embed/Way9Dexny3w"),
            Some("Way9Dexny3w".to_string())
        );
        assert_eq!(
            normalize_youtube_id("yt:_YUzQa_1RCE"),
            Some("_YUzQa_1RCE".to_string())
        );
        assert_eq!(normalize_youtube_id("not a valid id!"), None);

        assert_eq!(
            youtube_watch_url("U2Qp5pL3ovA"),
            "https://www.youtube.com/watch?v=U2Qp5pL3ovA"
        );
        assert_eq!(
            youtube_watch_url("https://youtu.be/U2Qp5pL3ovA"),
            "https://www.youtube.com/watch?v=U2Qp5pL3ovA"
        );
        assert_eq!(
            imdb_video_page_url("tt15239678"),
            "https://www.imdb.com/title/tt15239678/videogallery/"
        );
        assert_eq!(
            imdb_video_page_url("movie:tt15239678"),
            "https://www.imdb.com/title/tt15239678/videogallery/"
        );
        assert_eq!(
            imdb_video_page_url("vi123456789"),
            "https://www.imdb.com/video/vi123456789/"
        );
        assert_eq!(
            best_trailer_watch_url("tt15239678", &["U2Qp5pL3ovA".to_string()], "Dune: Part Two"),
            "https://www.youtube.com/watch?v=U2Qp5pL3ovA"
        );
        assert_eq!(
            best_trailer_watch_url("tt15239678", &[], "Dune: Part Two"),
            "https://www.imdb.com/title/tt15239678/videogallery/"
        );
    }

    #[test]
    fn smart_imdb_trailer_ranking_skips_short_tv_spots_and_prefers_1080p_mp4() {
        let graphql_payload = json!({
            "data": {
                "title": {
                    "id": "tt15239678",
                    "titleText": { "text": "Dune: Part Two" },
                    "primaryVideos": {
                        "edges": [
                            {
                                "node": {
                                    "id": "vi1111111",
                                    "name": { "value": "Final Trailer" },
                                    "runtime": { "value": 31 },
                                    "contentType": { "displayName": { "value": "Trailer" } },
                                    "playbackURLs": [
                                        {
                                            "videoDefinition": "DEF_1080p",
                                            "videoMimeType": "MP4",
                                            "url": "https://imdb-video.media-imdb.com/short-spot.mp4"
                                        }
                                    ]
                                }
                            },
                            {
                                "node": {
                                    "id": "vi2222222",
                                    "name": { "value": "Official Trailer" },
                                    "runtime": { "value": 160 },
                                    "contentType": { "displayName": { "value": "Trailer" } },
                                    "playbackURLs": [
                                        {
                                            "videoDefinition": "DEF_1080p",
                                            "videoMimeType": "WEBM",
                                            "url": "https://imdb-video.media-imdb.com/official.webm"
                                        },
                                        {
                                            "videoDefinition": "DEF_720p",
                                            "videoMimeType": "MP4",
                                            "url": "https://imdb-video.media-imdb.com/official-720.mp4"
                                        },
                                        {
                                            "videoDefinition": "DEF_1080p",
                                            "videoMimeType": "MP4",
                                            "url": "https://imdb-video.media-imdb.com/official-1080.mp4"
                                        }
                                    ]
                                }
                            },
                            {
                                "node": {
                                    "id": "vi3333333",
                                    "name": { "value": "Behind the Scenes Featurette" },
                                    "runtime": { "value": 180 },
                                    "contentType": { "displayName": { "value": "Featurette" } },
                                    "playbackURLs": [
                                        {
                                            "videoDefinition": "DEF_1080p",
                                            "videoMimeType": "MP4",
                                            "url": "https://imdb-video.media-imdb.com/featurette.mp4"
                                        }
                                    ]
                                }
                            }
                        ]
                    }
                }
            }
        });

        let picked = select_best_imdb_trailer(
            &graphql_payload,
            "tt15239678",
            &["U2Qp5pL3ovA".to_string()],
            "Dune: Part Two",
        )
        .expect("should pick full 1080p official trailer");

        assert_eq!(
            picked.stream_url,
            "https://imdb-video.media-imdb.com/official-1080.mp4"
        );
        assert_eq!(picked.source_label, "IMDb · 1080p MP4");
        assert_eq!(picked.title, "Dune: Part Two — Official Trailer");
        assert_eq!(
            picked.watch_url,
            "https://www.youtube.com/watch?v=U2Qp5pL3ovA"
        );
        assert!(picked.http_headers.is_empty());
    }

    #[test]
    fn trailer_cache_stores_and_retrieves_immediately() {
        clear_trailer_cache();
        let sample = ResolvedTrailer {
            stream_url: "https://imdb-video.media-imdb.com/cached-1080.mp4".to_string(),
            title: "Tulsa King — Official Trailer".to_string(),
            source_label: "IMDb · 1080p MP4".to_string(),
            watch_url: "https://www.youtube.com/watch?v=aaQSScwZPbA".to_string(),
            http_headers: BTreeMap::new(),
        };

        assert!(get_cached_trailer("tt16358384", &[]).is_none());
        let key = trailer_cache_key("tt16358384", &[]).unwrap();
        put_cached_trailer(key, sample.clone());

        let hit = get_cached_trailer("series:tt16358384", &[]).expect("cache hit");
        assert_eq!(hit, sample);

        // Async resolver hits cache synchronously without network
        let resolved = crate::tokio_runtime()
            .block_on(resolve_trailer_stream("tt16358384", &[], "Tulsa King"))
            .expect("cached resolve should succeed");
        assert_eq!(resolved, sample);
        clear_trailer_cache();
    }

    #[test]
    #[ignore]
    fn live_trailer_resolution_dune_and_tulsa_king_smoke() {
        use super::super::stremio::{clear_meta_detail_mem_cache, StremioClient};

        clear_trailer_cache();
        clear_meta_detail_mem_cache();
        let rt = crate::tokio_runtime();
        let client = StremioClient::new();
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent("libmpv")
            .build()
            .expect("http client");

        for (media_type, imdb_id, expected_title) in [
            ("movie", "tt15239678", "Dune: Part Two"),
            ("series", "tt16358384", "Tulsa King"),
        ] {
            // 1. Live fresh Cinemeta meta detail (full trailers + trailerStreams) + ~0ms fast cache hit
            let meta_start = Instant::now();
            let meta = rt
                .block_on(client.fetch_meta_detail(media_type, imdb_id))
                .unwrap_or_else(|e| panic!("fetch_meta_detail failed for {imdb_id}: {e}"));
            let meta_ms = meta_start.elapsed().as_millis();
            assert!(!meta.trailers.is_empty(), "expected Cinemeta trailers for {imdb_id}");
            assert!(meta.trailer_yt_id.is_some(), "expected trailer_yt_id for {imdb_id}");
            if media_type == "series" {
                assert!(!meta.seasons.is_empty() && !meta.episodes.is_empty());
            }

            let fast_start = Instant::now();
            let meta_cached = rt
                .block_on(client.fetch_meta_detail_fast(media_type, imdb_id))
                .expect("cached fetch_meta_detail_fast should succeed");
            assert_eq!(meta_cached.id, meta.id);
            assert_eq!(meta_cached.trailers, meta.trailers);
            assert!(fast_start.elapsed() < Duration::from_millis(20));

            // 2. Live IMDb trailer resolution (1080p/720p MP4 or HLS) + in-memory cache
            let started = Instant::now();
            let yt_ids = meta.trailer_yt_ids();
            let resolved = rt
                .block_on(resolve_trailer_stream(imdb_id, &yt_ids, &meta.name))
                .unwrap_or_else(|e| panic!("failed resolving {imdb_id} ({expected_title}): {e}"));
            let resolve_ms = started.elapsed().as_millis();

            let cache_start = Instant::now();
            let cached = rt
                .block_on(resolve_trailer_for_meta(&meta))
                .expect("cached resolve should succeed");
            assert_eq!(cached.stream_url, resolved.stream_url);
            assert!(cache_start.elapsed() < Duration::from_millis(20));

            // 3. Probe actual video stream with bare libmpv UA (HEAD -> 200 + Range -> 200/206)
            let (head_status, range_status, content_type, byte_len) = rt.block_on(async {
                let head_resp = http
                    .head(&resolved.stream_url)
                    .send()
                    .await
                    .expect("video HEAD probe failed");
                let head_status = head_resp.status().as_u16();

                let resp = http
                    .get(&resolved.stream_url)
                    .header(reqwest::header::RANGE, "bytes=0-65535")
                    .send()
                    .await
                    .expect("video Range probe failed");
                let range_status = resp.status().as_u16();
                let ct = resp
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_string();
                let bytes = resp.bytes().await.expect("probe bytes");
                (head_status, range_status, ct, bytes.len())
            });

            println!(
                "LIVE_TRAILER_OK [{imdb_id}] meta={meta_ms}ms (trailers={}) resolve={resolve_ms}ms: title='{}' label='{}' head={head_status} range={range_status} ct='{content_type}' bytes={byte_len}",
                meta.trailers.len(),
                resolved.title,
                resolved.source_label
            );

            assert_eq!(
                head_status, 200,
                "expected HTTP 200 HEAD for {imdb_id}, got {head_status}"
            );
            assert!(
                range_status == 200 || range_status == 206,
                "expected playable HTTP 200/206 Range for {imdb_id}, got {range_status}"
            );
            assert!(
                content_type.contains("video/")
                    || content_type.contains("mpegurl")
                    || content_type.contains("octet-stream"),
                "unexpected content-type '{content_type}' for {imdb_id}"
            );
            assert!(byte_len > 1024, "expected video payload bytes for {imdb_id}");
        }
    }
}
