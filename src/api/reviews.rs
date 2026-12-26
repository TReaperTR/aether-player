use anyhow::{anyhow, Context, Result};
use futures::future::select_ok;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::stremio::extract_imdb_id;
use crate::core::config::app_data_dir;
use crate::core::translate::{
    decode_html_entities, get_cached_turkish, is_likely_turkish,
    normalize_text_preserving_paragraphs, translate_batch_to_turkish,
};

pub const REVIEWS_GRAPHQL_PRIMARY_URL: &str = "https://caching.graphql.imdb.com/";
pub const REVIEWS_GRAPHQL_FALLBACK_URL: &str = "https://api.graphql.imdb.com/";
pub const REVIEWS_FETCH_TIMEOUT_SECS: u64 = 5;
/// Persistent disk + RAM reviews TTL: 7 days.
pub const REVIEWS_CACHE_TTL_SECS: u64 = 7 * 24 * 3600;
pub const REVIEWS_CACHE_MAX_ENTRIES: usize = 300;
pub const REVIEWS_DEFAULT_LIMIT: usize = 6;
/// Compact body cap used during phase-1 priority translation (`<= 520` chars, safely within
/// both Google GTX single-batch limits and MyMemory 500-char fallback); phase-2 upgrades
/// oversized essays in background.
pub const REVIEWS_PRIORITY_BODY_CAP_CHARS: usize = 450;
pub const MAX_REVIEW_BODY_CHARS: usize = 1400;
const REVIEWS_CACHE_DISK_DEBOUNCE_MS: u64 = 180;

/// Returns `%APPDATA%\aether-gpui\reviews_cache.json`.
pub fn reviews_cache_path() -> PathBuf {
    app_data_dir().join("reviews_cache.json")
}

const IMDB_TITLE_REVIEWS_QUERY: &str = r#"query TitleReviews($id: ID!, $first: Int!) {
  title(id: $id) {
    id
    titleText { text }
    ratingsSummary { aggregateRating voteCount }
    reviews(first: $first, sort: { by: HELPFULNESS_SCORE, order: DESC }) {
      total
      edges {
        node {
          id
          author { nickName }
          authorRating
          summary { originalText }
          text { originalText { plainText } }
          submissionDate
          spoiler
          helpfulness { upVotes downVotes }
        }
      }
    }
  }
}"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserReview {
    pub id: String,
    pub author: String,
    pub rating: Option<u8>,
    pub title_original: String,
    pub title_tr: Option<String>,
    pub body_original: String,
    pub body_tr: Option<String>,
    pub date: Option<String>,
    pub spoiler: bool,
    pub up_votes: u32,
    pub down_votes: u32,
    pub translated: bool,
}

impl UserReview {
    /// Returns the Turkish headline when available and `show_original == false`, else original.
    pub fn display_title(&self, show_original: bool) -> &str {
        if !show_original {
            if let Some(ref tr) = self.title_tr {
                if !tr.trim().is_empty() {
                    return tr.as_str();
                }
            }
        }
        self.title_original.as_str()
    }

    /// Returns the Turkish body when available and `show_original == false`, else original.
    pub fn display_body(&self, show_original: bool) -> &str {
        if !show_original {
            if let Some(ref tr) = self.body_tr {
                if !tr.trim().is_empty() {
                    return tr.as_str();
                }
            }
        }
        self.body_original.as_str()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TitleReviewsBundle {
    pub imdb_id: String,
    pub aggregate_rating: Option<f32>,
    pub vote_count: Option<u64>,
    pub reviews: Vec<UserReview>,
}

/// Formats IMDb vote counts in concise Turkish notation:
/// - `642_000` -> `"642B oy"`
/// - `1_250_000` -> `"1.3M oy"`
/// - `2_500` -> `"2.5B oy"`
/// - `420` -> `"420 oy"`
pub fn format_vote_count_tr(votes: u64) -> String {
    if votes >= 999_500 {
        // Round half-away-from-zero to 1 decimal place so 1_250_000 -> 1.3M oy
        let tenths = (((votes as f64) / 1_000_000.0) * 10.0).round() as u64;
        if tenths % 10 == 0 {
            format!("{}M oy", tenths / 10)
        } else {
            format!("{}.{}M oy", tenths / 10, tenths % 10)
        }
    } else if votes >= 10_000 {
        let thousands = ((votes as f64) / 1_000.0).round() as u64;
        format!("{thousands}B oy")
    } else if votes >= 1_000 {
        let tenths = (((votes as f64) / 1_000.0) * 10.0).round() as u64;
        if tenths >= 100 {
            format!("{}B oy", tenths / 10)
        } else if tenths % 10 == 0 {
            format!("{}B oy", tenths / 10)
        } else {
            format!("{}.{}B oy", tenths / 10, tenths % 10)
        }
    } else {
        format!("{votes} oy")
    }
}

fn truncate_word_boundary(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let slice: String = text.chars().take(max_chars).collect();
    let min_keep = (slice.len() * 3) / 4;
    let cut_pos = slice
        .rfind(char::is_whitespace)
        .filter(|&pos| pos >= min_keep)
        .unwrap_or(slice.len());
    let trimmed = slice[..cut_pos]
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-'));
    format!("{trimmed}…")
}

// ============================================================================
// 7-DAY PERSISTENT DISK + RAM LRU CACHE (%APPDATA%\aether-gpui\reviews_cache.json)
// ============================================================================

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedReviews {
    bundle: TitleReviewsBundle,
    #[serde(default)]
    requested_limit: usize,
    #[serde(default)]
    has_tr_pass: bool,
    #[serde(default)]
    cached_at_unix: u64,
    #[serde(default)]
    last_accessed_unix: u64,
}

impl CachedReviews {
    fn is_fresh(&self, now_unix: u64) -> bool {
        now_unix.saturating_sub(self.cached_at_unix) < REVIEWS_CACHE_TTL_SECS
    }
}

/// Persistent 7-day, LRU-300 IMDb reviews disk store (`%APPDATA%\aether-gpui\reviews_cache.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReviewsCacheStore {
    #[serde(default)]
    entries: HashMap<String, CachedReviews>,
    #[serde(skip)]
    seq: u64,
}

impl ReviewsCacheStore {
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut store: Self = serde_json::from_str(&raw).unwrap_or_default();
        let now = unix_now_secs();
        store.prune_and_enforce_cap(now, REVIEWS_CACHE_MAX_ENTRIES);
        store
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create reviews cache dir {}", parent.display())
            })?;
        }
        let json = serde_json::to_string(self)?;
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp);
        fs::write(path, json)
            .with_context(|| format!("failed to write reviews cache {}", path.display()))?;
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.seq = 0;
    }

    pub fn get(&self, imdb_id: &str) -> Option<TitleReviewsBundle> {
        let key = reviews_cache_key(imdb_id)?;
        let now = unix_now_secs();
        let entry = self.entries.get(&key)?;
        if entry.is_fresh(now) {
            Some(entry.bundle.clone())
        } else {
            None
        }
    }

    fn get_entry(&self, key: &str) -> Option<CachedReviews> {
        let now = unix_now_secs();
        let entry = self.entries.get(key)?;
        if entry.is_fresh(now) {
            Some(entry.clone())
        } else {
            None
        }
    }

    pub fn insert(
        &mut self,
        bundle: TitleReviewsBundle,
        requested_limit: usize,
        has_tr_pass: bool,
    ) -> bool {
        let Some(key) = reviews_cache_key(&bundle.imdb_id) else {
            return false;
        };
        let now = unix_now_secs();
        self.seq = self.seq.saturating_add(1);
        let access_stamp = now
            .saturating_mul(1_000_000)
            .saturating_add(self.seq % 1_000_000);

        let eff_limit = requested_limit.max(bundle.reviews.len());
        self.entries.insert(
            key,
            CachedReviews {
                bundle,
                requested_limit: eff_limit,
                has_tr_pass,
                cached_at_unix: now,
                last_accessed_unix: access_stamp,
            },
        );
        self.prune_and_enforce_cap(now, REVIEWS_CACHE_MAX_ENTRIES);
        true
    }

    fn prune_and_enforce_cap(&mut self, now_unix: u64, max_entries: usize) {
        self.entries.retain(|_, v| v.is_fresh(now_unix));
        if self.entries.len() <= max_entries {
            return;
        }
        let remove_count = self.entries.len() - max_entries;
        let mut by_lru: Vec<(u64, u64, String)> = self
            .entries
            .iter()
            .map(|(k, v)| (v.last_accessed_unix, v.cached_at_unix, k.clone()))
            .collect();
        by_lru.sort_unstable_by_key(|(acc, cat, _)| (*acc, *cat));
        for (_, _, key) in by_lru.into_iter().take(remove_count) {
            self.entries.remove(&key);
        }
    }
}

fn reviews_cache() -> &'static RwLock<ReviewsCacheStore> {
    static CACHE: OnceLock<RwLock<ReviewsCacheStore>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(ReviewsCacheStore::load_from(&reviews_cache_path())))
}

/// Pre-warms the persistent `reviews_cache.json` `OnceLock` store so app startup can load it on a
/// background thread before GPUI initializes Frame 1.
pub fn warm_cache() {
    let _ = reviews_cache();
}

static REVIEWS_CACHE_WRITE_GEN: AtomicU64 = AtomicU64::new(0);
static REVIEWS_CACHE_WRITER_ACTIVE: AtomicBool = AtomicBool::new(false);

fn spawn_reviews_bg_blocking<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(f);
    } else {
        crate::tokio_runtime().spawn_blocking(f);
    }
}

fn schedule_reviews_cache_disk_save() {
    REVIEWS_CACHE_WRITE_GEN.fetch_add(1, Ordering::SeqCst);
    if REVIEWS_CACHE_WRITER_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    spawn_reviews_bg_blocking(|| loop {
        std::thread::sleep(Duration::from_millis(REVIEWS_CACHE_DISK_DEBOUNCE_MS));
        let observed_gen = REVIEWS_CACHE_WRITE_GEN.load(Ordering::Acquire);
        let snapshot = reviews_cache().read().clone();
        let _ = snapshot.save_to(&reviews_cache_path());

        if REVIEWS_CACHE_WRITE_GEN.load(Ordering::Acquire) == observed_gen {
            REVIEWS_CACHE_WRITER_ACTIVE.store(false, Ordering::Release);
            if REVIEWS_CACHE_WRITE_GEN.load(Ordering::Acquire) == observed_gen
                || REVIEWS_CACHE_WRITER_ACTIVE
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                break;
            }
        }
    });
}

fn reviews_cache_key(imdb_id: &str) -> Option<String> {
    extract_imdb_id(imdb_id).map(|tt| tt.to_ascii_lowercase())
}

/// Clears the thread-safe in-memory IMDb reviews cache (primarily for unit tests).
pub fn clear_reviews_cache() {
    reviews_cache().write().clear();
}

/// Synchronously flushes `reviews_cache.json` to disk (primarily for tests / graceful shutdown).
pub fn flush_reviews_cache_sync() -> Result<()> {
    let snapshot = reviews_cache().read().clone();
    snapshot.save_to(&reviews_cache_path())
}

/// Returns a fresh cached `TitleReviewsBundle` synchronously (`0ms`, lazy-hydrated from
/// `%APPDATA%\aether-gpui\reviews_cache.json` on first call) within the 7-day TTL.
pub fn get_cached_reviews(imdb_id: &str) -> Option<TitleReviewsBundle> {
    reviews_cache().read().get(imdb_id)
}

fn get_cached_reviews_entry(key: &str) -> Option<CachedReviews> {
    reviews_cache().read().get_entry(key)
}

fn put_cached_reviews(
    key: String,
    bundle: TitleReviewsBundle,
    requested_limit: usize,
    has_tr_pass: bool,
    persist_disk: bool,
) {
    let changed = {
        let mut guard = reviews_cache().write();
        let mut b = bundle;
        if b.imdb_id.trim().is_empty() {
            b.imdb_id = key;
        }
        guard.insert(b, requested_limit, has_tr_pass)
    };
    if changed && persist_disk {
        schedule_reviews_cache_disk_save();
    }
}

/// Persists a `TitleReviewsBundle` into the RAM cache and schedules an async background
/// `spawn_blocking` write to `%APPDATA%\aether-gpui\reviews_cache.json` (zero UI blocking).
pub fn save_reviews_to_cache(bundle: &TitleReviewsBundle) {
    let Some(key) = reviews_cache_key(&bundle.imdb_id) else {
        return;
    };
    let has_tr_pass = !has_pending_review_translations(bundle);
    put_cached_reviews(key, bundle.clone(), bundle.reviews.len(), has_tr_pass, true);
}

// ============================================================================
// POOLED HTTP/2 + IPv4 IMDB GRAPHQL CLIENT (0ms SIMULTANEOUS MIRROR RACE)
// ============================================================================

fn reviews_pooled_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(REVIEWS_FETCH_TIMEOUT_SECS))
            .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn reviews_pooled_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .http1_only()
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(REVIEWS_FETCH_TIMEOUT_SECS))
            .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

async fn post_single_imdb_graphql(
    client: &'static reqwest::Client,
    url: &'static str,
    body_bytes: Vec<u8>,
) -> Result<Value> {
    let resp = client
        .post(url)
        .timeout(Duration::from_secs(REVIEWS_FETCH_TIMEOUT_SECS))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .header("x-imdb-client-name", "imdb-web-next")
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| anyhow!("IMDb GraphQL POST {url} failed: {e:#}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("HTTP {} from IMDb GraphQL {url}", status.as_u16()));
    }
    let val: Value = resp.json().await?;
    Ok(val)
}

/// Races `caching.graphql.imdb.com` and `api.graphql.imdb.com` simultaneously (`0ms` stagger)
/// on persistent HTTP/2+IPv4 pooled clients with staggered HTTP/1.1 backup probes (`900ms`),
/// strictly bounded by `REVIEWS_FETCH_TIMEOUT_SECS` (5s).
async fn post_imdb_reviews_graphql_fast(clean_imdb: &str, limit: usize) -> Result<Value> {
    let payload = json!({
        "operationName": "TitleReviews",
        "query": IMDB_TITLE_REVIEWS_QUERY,
        "variables": {
            "id": clean_imdb,
            "first": limit as i64,
        },
    });
    let body_bytes = serde_json::to_vec(&payload)?;

    let plan: [(&'static str, &'static reqwest::Client, u64); 4] = [
        (REVIEWS_GRAPHQL_PRIMARY_URL, reviews_pooled_http2_client(), 0),
        (REVIEWS_GRAPHQL_FALLBACK_URL, reviews_pooled_http2_client(), 0),
        (REVIEWS_GRAPHQL_PRIMARY_URL, reviews_pooled_http1_client(), 900),
        (REVIEWS_GRAPHQL_FALLBACK_URL, reviews_pooled_http1_client(), 950),
    ];

    let probes: Vec<_> = plan
        .into_iter()
        .map(|(url, client, delay_ms)| {
            let bytes = body_bytes.clone();
            Box::pin(async move {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                post_single_imdb_graphql(client, url, bytes).await
            })
        })
        .collect();

    tokio::time::timeout(
        Duration::from_secs(REVIEWS_FETCH_TIMEOUT_SECS),
        async move {
            match select_ok(probes).await {
                Ok((val, _remaining)) => Ok(val),
                Err(last_err) => Err(anyhow!("all IMDb GraphQL mirrors failed: {last_err}")),
            }
        },
    )
    .await
    .map_err(|_| anyhow!("IMDb reviews timed out after {REVIEWS_FETCH_TIMEOUT_SECS}s"))?
}

// ============================================================================
// PURE IMDB GRAPHQL PARSER (100% UNIT-TESTABLE OFFLINE)
// ============================================================================

fn trimmed_str(val: &Value) -> Option<String> {
    val.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// Parses an IMDb GraphQL `TitleReviews` JSON response into a `TitleReviewsBundle`.
/// Caps oversized review essays cleanly on word boundary at `MAX_REVIEW_BODY_CHARS` (1,400 chars).
pub fn parse_imdb_reviews_response(
    json: &Value,
    imdb_id: &str,
    max_reviews: usize,
) -> Result<TitleReviewsBundle> {
    let title = json
        .get("data")
        .and_then(|d| d.get("title"))
        .filter(|t| !t.is_null())
        .ok_or_else(|| {
            if let Some(msg) = json
                .get("errors")
                .and_then(|e| e.as_array())
                .and_then(|arr| arr.first())
                .and_then(|err| err.get("message"))
                .and_then(|m| m.as_str())
            {
                anyhow!("IMDb GraphQL reviews error: {msg}")
            } else {
                anyhow!("missing data.title in IMDb reviews response for {imdb_id}")
            }
        })?;

    let resolved_id = title
        .get("id")
        .and_then(trimmed_str)
        .or_else(|| extract_imdb_id(imdb_id))
        .unwrap_or_else(|| imdb_id.trim().to_string());

    let ratings = title.get("ratingsSummary");
    let aggregate_rating = ratings
        .and_then(|r| r.get("aggregateRating"))
        .and_then(|v| v.as_f64())
        .filter(|f| f.is_finite() && *f > 0.0)
        .map(|f| f as f32);
    let vote_count = ratings
        .and_then(|r| r.get("voteCount"))
        .and_then(|v| v.as_u64());

    let edges = title
        .get("reviews")
        .and_then(|r| r.get("edges"))
        .and_then(|e| e.as_array());

    let mut reviews = Vec::new();
    if let Some(edge_list) = edges {
        for (idx, edge) in edge_list.iter().enumerate() {
            if reviews.len() >= max_reviews {
                break;
            }
            let node = edge.get("node").unwrap_or(edge);
            let id = node
                .get("id")
                .and_then(trimmed_str)
                .unwrap_or_else(|| format!("{resolved_id}-rev-{idx}"));

            let author = node
                .get("author")
                .and_then(|a| {
                    a.get("nickName")
                        .and_then(trimmed_str)
                        .or_else(|| a.get("username").and_then(|u| u.get("text")).and_then(trimmed_str))
                })
                .map(|s| decode_html_entities(&s))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "IMDb İzleyici".to_string());

            let rating = node
                .get("authorRating")
                .and_then(|v| v.as_u64())
                .filter(|&r| (1..=10).contains(&r))
                .map(|r| r as u8);

            let title_original = node
                .get("summary")
                .and_then(|s| s.get("originalText").or(Some(s)))
                .and_then(trimmed_str)
                .map(|s| normalize_text_preserving_paragraphs(&decode_html_entities(&s)))
                .unwrap_or_default();

            let raw_body = node
                .get("text")
                .and_then(|t| t.get("originalText"))
                .and_then(|ot| ot.get("plainText").or(Some(ot)))
                .and_then(trimmed_str)
                .map(|s| normalize_text_preserving_paragraphs(&decode_html_entities(&s)))
                .unwrap_or_default();
            let body_original = truncate_word_boundary(&raw_body, MAX_REVIEW_BODY_CHARS);

            if title_original.is_empty() && body_original.is_empty() {
                continue;
            }

            let date = node.get("submissionDate").and_then(trimmed_str);
            let spoiler = node
                .get("spoiler")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let helpfulness = node.get("helpfulness");
            let up_votes = helpfulness
                .and_then(|h| h.get("upVotes"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                .min(u32::MAX as u64) as u32;
            let down_votes = helpfulness
                .and_then(|h| h.get("downVotes"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                .min(u32::MAX as u64) as u32;

            reviews.push(UserReview {
                id,
                author,
                rating,
                title_original,
                title_tr: None,
                body_original,
                body_tr: None,
                date,
                spoiler,
                up_votes,
                down_votes,
                translated: false,
            });
        }
    }

    Ok(TitleReviewsBundle {
        imdb_id: resolved_id,
        aggregate_rating,
        vote_count,
        reviews,
    })
}

/// Returns indices of up to `priority_count` reviews, stably prioritizing spoiler-free reviews
/// ahead of spoiler-tagged reviews (matching `ui/reviews.rs` display ordering).
pub fn select_priority_review_indices(reviews: &[UserReview], priority_count: usize) -> Vec<usize> {
    if priority_count == 0 || reviews.is_empty() {
        return Vec::new();
    }
    let mut selected = Vec::with_capacity(priority_count.min(reviews.len()));
    for (idx, review) in reviews.iter().enumerate() {
        if !review.spoiler {
            selected.push(idx);
            if selected.len() >= priority_count {
                return selected;
            }
        }
    }
    for (idx, review) in reviews.iter().enumerate() {
        if review.spoiler {
            selected.push(idx);
            if selected.len() >= priority_count {
                return selected;
            }
        }
    }
    selected
}

fn review_needs_full_body_upgrade(review: &UserReview) -> bool {
    if review.body_original.chars().count() <= REVIEWS_PRIORITY_BODY_CAP_CHARS
        || is_likely_turkish(&review.body_original)
    {
        return false;
    }
    let Some(ref tr) = review.body_tr else {
        return true;
    };
    if let Some(full_cached) = get_cached_turkish(&review.body_original) {
        return tr.trim() != full_cached.trim();
    }
    // Priority pass capped body at REVIEWS_PRIORITY_BODY_CAP_CHARS (appending '…')
    let orig_trimmed = review.body_original.trim_end();
    let tr_trimmed = tr.trim_end();
    (tr_trimmed.ends_with('…') && !orig_trimmed.ends_with('…'))
        || tr_trimmed.chars().count() <= REVIEWS_PRIORITY_BODY_CAP_CHARS + 90
}

/// Returns `true` if any foreign review in `bundle` still lacks Turkish headline/body translation
/// (or only has a phase-1 priority body snippet awaiting background full-body upgrade).
pub fn has_pending_review_translations(bundle: &TitleReviewsBundle) -> bool {
    bundle.reviews.iter().any(|r| {
        let title_missing = !r.title_original.is_empty()
            && !is_likely_turkish(&r.title_original)
            && r.title_tr.is_none();
        let body_missing = !r.body_original.is_empty()
            && !is_likely_turkish(&r.body_original)
            && (r.body_tr.is_none() || review_needs_full_body_upgrade(r));
        title_missing || body_missing
    })
}

/// Phase-1 fast priority translation: translates the top `priority_count` (e.g., 3)
/// spoiler-free-prioritized reviews FIRST, capping each initial body snippet cleanly on word
/// boundary at `<= 520` chars so ONE tiny ~180ms Google GTX POST translates all 3 headlines +
/// bodies immediately! Updates RAM + async disk cache automatically.
pub async fn translate_reviews_priority(bundle: &mut TitleReviewsBundle, priority_count: usize) {
    let priority_indices = select_priority_review_indices(&bundle.reviews, priority_count);
    if priority_indices.is_empty() {
        return;
    }

    let mut batch_inputs: Vec<String> = Vec::new();
    // (review_idx, is_title)
    let mut slots: Vec<(usize, bool)> = Vec::new();
    let mut hydrated_from_cache = false;

    for idx in priority_indices {
        let Some(review) = bundle.reviews.get_mut(idx) else {
            continue;
        };

        let title_foreign =
            !review.title_original.is_empty() && !is_likely_turkish(&review.title_original);
        if title_foreign && review.title_tr.is_none() {
            if let Some(hit) = get_cached_turkish(&review.title_original) {
                review.title_tr = Some(hit);
                hydrated_from_cache = true;
            } else {
                slots.push((idx, true));
                batch_inputs.push(review.title_original.clone());
            }
        }

        let body_foreign =
            !review.body_original.is_empty() && !is_likely_turkish(&review.body_original);
        if body_foreign && review.body_tr.is_none() {
            // Check full-body cache first (`0ms`) before using the fast <=520-char snippet!
            if let Some(full_hit) = get_cached_turkish(&review.body_original) {
                review.body_tr = Some(full_hit);
                hydrated_from_cache = true;
            } else {
                let compact_body =
                    truncate_word_boundary(&review.body_original, REVIEWS_PRIORITY_BODY_CAP_CHARS);
                if let Some(snippet_hit) = get_cached_turkish(&compact_body) {
                    review.body_tr = Some(snippet_hit);
                    hydrated_from_cache = true;
                } else {
                    slots.push((idx, false));
                    batch_inputs.push(compact_body);
                }
            }
        }
    }

    if !batch_inputs.is_empty() {
        let translated_outputs = translate_batch_to_turkish(&batch_inputs).await;
        for ((rev_idx, is_title), maybe_tr) in slots.into_iter().zip(translated_outputs.into_iter())
        {
            if let Some(tr_text) = maybe_tr {
                let clean = tr_text.trim();
                if clean.is_empty() {
                    continue;
                }
                if let Some(review) = bundle.reviews.get_mut(rev_idx) {
                    if is_title {
                        review.title_tr = Some(clean.to_string());
                    } else {
                        review.body_tr = Some(clean.to_string());
                    }
                }
            }
        }
    }

    for review in &mut bundle.reviews {
        review.translated = review.title_tr.is_some() || review.body_tr.is_some();
    }

    if (!batch_inputs.is_empty() || hydrated_from_cache) && reviews_cache_key(&bundle.imdb_id).is_some()
    {
        save_reviews_to_cache(bundle);
    }
}

/// Phase-2 background completion: translates all remaining foreign reviews (including indices
/// `>= start_idx`, spoiler reviews deferred from Phase 1, and full-length bodies `> 520` chars)
/// and asynchronously persists the completed bundle to `%APPDATA%\aether-gpui\reviews_cache.json`.
pub async fn translate_reviews_remaining(bundle: &mut TitleReviewsBundle, start_idx: usize) {
    let mut batch_inputs: Vec<String> = Vec::new();
    let mut slots: Vec<(usize, bool)> = Vec::new();
    let mut changed_any = false;

    // Visit indices >= start_idx and any earlier untranslated / truncated reviews
    let ordered_indices: Vec<usize> = (start_idx..bundle.reviews.len())
        .chain(0..start_idx.min(bundle.reviews.len()))
        .collect();

    for idx in ordered_indices {
        let Some(review) = bundle.reviews.get_mut(idx) else {
            continue;
        };

        let title_foreign =
            !review.title_original.is_empty() && !is_likely_turkish(&review.title_original);
        if title_foreign && review.title_tr.is_none() {
            if let Some(hit) = get_cached_turkish(&review.title_original) {
                review.title_tr = Some(hit);
                changed_any = true;
            } else {
                slots.push((idx, true));
                batch_inputs.push(review.title_original.clone());
            }
        }

        let body_foreign =
            !review.body_original.is_empty() && !is_likely_turkish(&review.body_original);
        if body_foreign && (review.body_tr.is_none() || review_needs_full_body_upgrade(review)) {
            if let Some(full_hit) = get_cached_turkish(&review.body_original) {
                review.body_tr = Some(full_hit);
                changed_any = true;
            } else {
                slots.push((idx, false));
                batch_inputs.push(review.body_original.clone());
            }
        }
    }

    if !batch_inputs.is_empty() {
        let translated_outputs = translate_batch_to_turkish(&batch_inputs).await;
        for ((rev_idx, is_title), maybe_tr) in slots.into_iter().zip(translated_outputs.into_iter())
        {
            if let Some(tr_text) = maybe_tr {
                let clean = tr_text.trim();
                if clean.is_empty() {
                    continue;
                }
                if let Some(review) = bundle.reviews.get_mut(rev_idx) {
                    if is_title {
                        review.title_tr = Some(clean.to_string());
                    } else {
                        review.body_tr = Some(clean.to_string());
                    }
                    changed_any = true;
                }
            }
        }
    }

    for review in &mut bundle.reviews {
        review.translated = review.title_tr.is_some() || review.body_tr.is_some();
    }

    if changed_any || reviews_cache_key(&bundle.imdb_id).is_some() {
        if let Some(key) = reviews_cache_key(&bundle.imdb_id) {
            put_cached_reviews(key, bundle.clone(), bundle.reviews.len(), true, true);
        }
    }
}

/// Batch-translates all foreign review headlines & bodies in `bundle` into natural Turkish.
/// Already-Turkish reviews are left untouched with `translated = false`.
pub async fn translate_reviews_bundle(bundle: &mut TitleReviewsBundle) {
    let mut batch_inputs: Vec<String> = Vec::new();
    // (review_idx, is_title)
    let mut slots: Vec<(usize, bool)> = Vec::new();

    for (idx, review) in bundle.reviews.iter().enumerate() {
        let title_foreign = !review.title_original.is_empty()
            && !is_likely_turkish(&review.title_original);
        let body_foreign = !review.body_original.is_empty()
            && !is_likely_turkish(&review.body_original);

        if title_foreign && review.title_tr.is_none() {
            slots.push((idx, true));
            batch_inputs.push(review.title_original.clone());
        }
        if body_foreign && (review.body_tr.is_none() || review_needs_full_body_upgrade(review)) {
            slots.push((idx, false));
            batch_inputs.push(review.body_original.clone());
        }
    }

    if batch_inputs.is_empty() {
        return;
    }

    let translated_outputs = translate_batch_to_turkish(&batch_inputs).await;
    for ((rev_idx, is_title), maybe_tr) in slots.into_iter().zip(translated_outputs.into_iter()) {
        if let Some(tr_text) = maybe_tr {
            let clean = tr_text.trim();
            if clean.is_empty() {
                continue;
            }
            if let Some(review) = bundle.reviews.get_mut(rev_idx) {
                if is_title {
                    review.title_tr = Some(clean.to_string());
                } else {
                    review.body_tr = Some(clean.to_string());
                }
            }
        }
    }

    for review in &mut bundle.reviews {
        review.translated = review.title_tr.is_some() || review.body_tr.is_some();
    }
}

/// Fast Phase-0 IMDb reviews fetch (`~350–650ms` fresh via simultaneous `0ms`-stagger HTTP/2
/// mirror race, `0ms` when warm in RAM/disk cache). Returns aggregate IMDb score, vote count,
/// and reviews immediately so UI can paint before Turkish translation runs!
pub async fn fetch_title_reviews_raw(
    imdb_id: &str,
    max_reviews: usize,
) -> Result<TitleReviewsBundle> {
    let clean_imdb = extract_imdb_id(imdb_id)
        .ok_or_else(|| anyhow!("No valid IMDb ID found in '{imdb_id}' for user reviews"))?;
    let limit = max_reviews.clamp(1, 25);
    let cache_key = clean_imdb.to_ascii_lowercase();

    let prior_cached = get_cached_reviews_entry(&cache_key);
    if let Some(ref cached) = prior_cached {
        if cached.requested_limit >= limit || cached.bundle.reviews.len() < cached.requested_limit {
            let mut out = cached.bundle.clone();
            out.reviews.truncate(limit);
            return Ok(out);
        }
    }

    let body = post_imdb_reviews_graphql_fast(&clean_imdb, limit)
        .await
        .map_err(|e| anyhow!("IMDb reviews fetch failed for {clean_imdb}: {e}"))?;

    let mut bundle = parse_imdb_reviews_response(&body, &clean_imdb, limit)?;

    // Preserve any previously cached Turkish translations by review ID when expanding limit
    if let Some(cached) = prior_cached {
        let prev_map: HashMap<String, &UserReview> = cached
            .bundle
            .reviews
            .iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        for rev in &mut bundle.reviews {
            if let Some(prev) = prev_map.get(&rev.id) {
                if rev.title_tr.is_none() {
                    rev.title_tr = prev.title_tr.clone();
                }
                if rev.body_tr.is_none() {
                    rev.body_tr = prev.body_tr.clone();
                }
                rev.translated = rev.title_tr.is_some() || rev.body_tr.is_some();
            }
        }
    }

    let has_tr_pass = !has_pending_review_translations(&bundle);
    put_cached_reviews(cache_key, bundle.clone(), limit, has_tr_pass, true);
    Ok(bundle)
}

/// Fetches real IMDb user reviews via fast pooled simultaneous mirror race (`caching.graphql.imdb.com`
/// + `api.graphql.imdb.com`, `5s` timeout), caches for 7 days on disk (`reviews_cache.json`), and
/// automatically batch-translates foreign headlines & bodies into Turkish when `translate_tr == true`.
pub async fn fetch_title_reviews(
    imdb_id: &str,
    max_reviews: usize,
    translate_tr: bool,
) -> Result<TitleReviewsBundle> {
    let clean_imdb = extract_imdb_id(imdb_id)
        .ok_or_else(|| anyhow!("No valid IMDb ID found in '{imdb_id}' for user reviews"))?;
    let limit = max_reviews.clamp(1, 25);
    let cache_key = clean_imdb.to_ascii_lowercase();

    if let Some(mut cached) = get_cached_reviews_entry(&cache_key) {
        if cached.requested_limit >= limit || cached.bundle.reviews.len() < cached.requested_limit {
            if translate_tr && (!cached.has_tr_pass || has_pending_review_translations(&cached.bundle))
            {
                translate_reviews_bundle(&mut cached.bundle).await;
                put_cached_reviews(
                    cache_key,
                    cached.bundle.clone(),
                    cached.requested_limit,
                    true,
                    true,
                );
            }
            let mut out = cached.bundle;
            out.reviews.truncate(limit);
            return Ok(out);
        }
    }

    let mut bundle = fetch_title_reviews_raw(&clean_imdb, limit).await?;
    if translate_tr && has_pending_review_translations(&bundle) {
        translate_reviews_bundle(&mut bundle).await;
        put_cached_reviews(cache_key, bundle.clone(), limit, true, true);
    }

    Ok(bundle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vote_count_formatting_turkish() {
        assert_eq!(format_vote_count_tr(0), "0 oy");
        assert_eq!(format_vote_count_tr(420), "420 oy");
        assert_eq!(format_vote_count_tr(1_000), "1B oy");
        assert_eq!(format_vote_count_tr(2_500), "2.5B oy");
        assert_eq!(format_vote_count_tr(127_907), "128B oy");
        assert_eq!(format_vote_count_tr(642_000), "642B oy");
        assert_eq!(format_vote_count_tr(832_981), "833B oy");
        assert_eq!(format_vote_count_tr(999_900), "1M oy");
        assert_eq!(format_vote_count_tr(1_250_000), "1.3M oy");
        assert_eq!(format_vote_count_tr(2_000_000), "2M oy");
        assert_eq!(format_vote_count_tr(3_277_886), "3.3M oy");
    }

    #[test]
    fn imdb_graphql_reviews_parser_handles_spoilers_null_ratings_helpfulness_and_truncation() {
        let huge_essay = "cinema ".repeat(400); // 2800 chars -> cleanly word-truncated <= 1400 chars
        let payload = json!({
            "data": {
                "title": {
                    "id": "tt15239678",
                    "titleText": { "text": "Dune: Part Two" },
                    "ratingsSummary": {
                        "aggregateRating": 8.4,
                        "voteCount": 832981
                    },
                    "reviews": {
                        "total": 3061,
                        "edges": [
                            {
                                "node": {
                                    "id": "rw9990001",
                                    "author": { "nickName": "cinema_buff" },
                                    "authorRating": 10,
                                    "summary": { "originalText": "A monumental sci-fi triumph" },
                                    "text": { "originalText": { "plainText": huge_essay } },
                                    "submissionDate": "2024-03-01",
                                    "spoiler": true,
                                    "helpfulness": { "upVotes": 412, "downVotes": 27 }
                                }
                            },
                            {
                                "node": {
                                    "id": "rw9990002",
                                    "author": { "nickName": "tulsa_fan" },
                                    "authorRating": null,
                                    "summary": { "originalText": null },
                                    "text": { "originalText": { "plainText": "Great performances and gorgeous desert cinematography." } },
                                    "submissionDate": "2024-03-04",
                                    "spoiler": false,
                                    "helpfulness": { "upVotes": 89, "downVotes": 4 }
                                }
                            }
                        ]
                    }
                }
            }
        });

        let bundle =
            parse_imdb_reviews_response(&payload, "movie:tt15239678", 8).expect("parse reviews");
        assert_eq!(bundle.imdb_id, "tt15239678");
        assert!((bundle.aggregate_rating.unwrap() - 8.4).abs() < 0.01);
        assert_eq!(bundle.vote_count, Some(832_981));
        assert_eq!(bundle.reviews.len(), 2);

        let r0 = &bundle.reviews[0];
        assert_eq!(r0.id, "rw9990001");
        assert_eq!(r0.author, "cinema_buff");
        assert_eq!(r0.rating, Some(10));
        assert_eq!(r0.title_original, "A monumental sci-fi triumph");
        assert!(r0.body_original.chars().count() <= MAX_REVIEW_BODY_CHARS + 1);
        assert!(r0.body_original.ends_with('…'));
        assert_eq!(r0.date.as_deref(), Some("2024-03-01"));
        assert!(r0.spoiler);
        assert_eq!(r0.up_votes, 412);
        assert_eq!(r0.down_votes, 27);
        assert!(!r0.translated);

        let r1 = &bundle.reviews[1];
        assert_eq!(r1.author, "tulsa_fan");
        assert_eq!(r1.rating, None);
        assert_eq!(r1.title_original, "");
        assert!(!r1.spoiler);
        assert_eq!(r1.up_votes, 89);
        assert_eq!(r1.down_votes, 4);

        // Cache round-trip (RAM-only so unit test never touches user disk)
        clear_reviews_cache();
        put_cached_reviews("tt15239678".to_string(), bundle.clone(), 8, false, false);
        let hit = get_cached_reviews("movie:tt15239678").expect("cache hit");
        assert_eq!(hit.reviews.len(), 2);
        clear_reviews_cache();
    }

    #[test]
    fn imdb_graphql_reviews_parser_decodes_html_entities() {
        let payload = json!({
            "data": {
                "title": {
                    "id": "tt15239678",
                    "ratingsSummary": { "aggregateRating": 8.5, "voteCount": 100000 },
                    "reviews": {
                        "total": 1,
                        "edges": [{
                            "node": {
                                "id": "rw-ent-1",
                                "author": { "nickName": "O&apos;Connor &amp; Co." },
                                "authorRating": 9,
                                "summary": { "originalText": "Jun&apos;ya Enoki &mdash; &ldquo;Law & Order&rdquo;" },
                                "text": {
                                    "originalText": {
                                        "plainText": "Aya End&#244;&rsquo;s role isn&#39;t ordinary&hellip; It&amp;apos;s brilliant &amp; unforgettable."
                                    }
                                },
                                "submissionDate": "2024-03-05",
                                "spoiler": false,
                                "helpfulness": { "upVotes": 12, "downVotes": 1 }
                            }
                        }]
                    }
                }
            }
        });

        let bundle = parse_imdb_reviews_response(&payload, "tt15239678", 5).expect("parse reviews");
        assert_eq!(bundle.reviews.len(), 1);
        let rev = &bundle.reviews[0];
        assert_eq!(rev.author, "O'Connor & Co.");
        assert_eq!(rev.title_original, "Jun'ya Enoki — \"Law & Order\"");
        assert_eq!(
            rev.body_original,
            "Aya Endô's role isn't ordinary… It's brilliant & unforgettable."
        );
    }

    #[test]
    fn reviews_cache_disk_roundtrip_ttl_and_lru_300_cap() {
        let dir = std::env::temp_dir().join(format!(
            "aether-gpui-reviews-cache-test-{}",
            uuid::Uuid::new_v4()
        ));
        let path = dir.join("reviews_cache.json");

        let mk_bundle = |num: usize| TitleReviewsBundle {
            imdb_id: format!("tt{:07}", 1_000_000 + num),
            aggregate_rating: Some(8.4),
            vote_count: Some(120_000),
            reviews: vec![UserReview {
                id: format!("rw-{num}"),
                author: "viewer".to_string(),
                rating: Some(9),
                title_original: "Great film".to_string(),
                title_tr: Some("Harika film".to_string()),
                body_original: "Truly extraordinary cinematography.".to_string(),
                body_tr: Some("Gerçekten olağanüstü bir sinematografi.".to_string()),
                date: Some("2024-03-01".to_string()),
                spoiler: false,
                up_votes: 42,
                down_votes: 1,
                translated: true,
            }],
        };

        let mut store = ReviewsCacheStore::default();
        assert!(store.insert(mk_bundle(1), 6, true));
        store.save_to(&path).expect("save reviews_cache.json");

        let loaded = ReviewsCacheStore::load_from(&path);
        assert_eq!(loaded.len(), 1);
        let hit = loaded.get("movie:tt1000001").expect("disk-hydrated hit");
        assert_eq!(hit.reviews[0].title_tr.as_deref(), Some("Harika film"));

        // LRU cap at REVIEWS_CACHE_MAX_ENTRIES (300)
        let mut capped = ReviewsCacheStore::default();
        for i in 0..(REVIEWS_CACHE_MAX_ENTRIES + 25) {
            capped.insert(mk_bundle(i), 6, true);
        }
        assert_eq!(capped.len(), REVIEWS_CACHE_MAX_ENTRIES);
        assert!(capped.get("tt1000000").is_none(), "oldest title must be evicted");
        assert!(
            capped
                .get(&format!("tt{:07}", 1_000_000 + REVIEWS_CACHE_MAX_ENTRIES + 24))
                .is_some(),
            "newest title must be retained"
        );

        // Expired entry (> 7 days old) is rejected on load & get
        let mut expired = ReviewsCacheStore::default();
        expired.insert(mk_bundle(99), 6, true);
        if let Some(entry) = expired.entries.get_mut("tt1000099") {
            entry.cached_at_unix = unix_now_secs().saturating_sub(REVIEWS_CACHE_TTL_SECS + 60);
        }
        assert!(expired.get("tt1000099").is_none());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn priority_review_selection_puts_non_spoilers_first() {
        let mk_rev = |id: &str, spoiler: bool| UserReview {
            id: id.to_string(),
            author: "a".to_string(),
            rating: Some(8),
            title_original: "Good".to_string(),
            title_tr: None,
            body_original: "Nice movie.".to_string(),
            body_tr: None,
            date: None,
            spoiler,
            up_votes: 10,
            down_votes: 0,
            translated: false,
        };
        let list = vec![
            mk_rev("r0", true),
            mk_rev("r1", false),
            mk_rev("r2", true),
            mk_rev("r3", false),
            mk_rev("r4", false),
            mk_rev("r5", false),
        ];
        assert_eq!(select_priority_review_indices(&list, 3), vec![1, 3, 4]);

        // Falls back to spoilers when fewer than priority_count non-spoilers exist
        let mostly_spoilers = vec![mk_rev("s0", true), mk_rev("n1", false), mk_rev("s2", true)];
        assert_eq!(
            select_priority_review_indices(&mostly_spoilers, 3),
            vec![1, 0, 2]
        );
    }

    #[test]
    fn already_turkish_review_keeps_translated_false() {
        let mut bundle = TitleReviewsBundle {
            imdb_id: "tt15239678".to_string(),
            aggregate_rating: Some(8.4),
            vote_count: Some(832_981),
            reviews: vec![UserReview {
                id: "rw-tr-1".to_string(),
                author: "sinema_sever".to_string(),
                rating: Some(9),
                title_original: "Harika bir bilim kurgu başyapıtı".to_string(),
                title_tr: None,
                body_original: "Bu film gerçekten çok etkileyici, oyunculuk ve sinematografi muhteşemdi.".to_string(),
                body_tr: None,
                date: Some("2024-03-10".to_string()),
                spoiler: false,
                up_votes: 15,
                down_votes: 1,
                translated: false,
            }],
        };

        let rt = crate::tokio_runtime();
        rt.block_on(translate_reviews_bundle(&mut bundle));
        assert!(!bundle.reviews[0].translated);
        assert!(bundle.reviews[0].title_tr.is_none());
        assert!(bundle.reviews[0].body_tr.is_none());
        assert_eq!(
            bundle.reviews[0].display_title(false),
            "Harika bir bilim kurgu başyapıtı"
        );
    }

    #[test]
    #[ignore]
    fn live_imdb_reviews_and_turkish_translation_dune_and_tulsa_king_smoke() {
        clear_reviews_cache();
        let rt = crate::tokio_runtime();

        for (imdb_id, label) in [
            ("tt15239678", "Dune: Part Two"),
            ("tt16358384", "Tulsa King"),
        ] {
            let started = std::time::Instant::now();
            let bundle = rt
                .block_on(fetch_title_reviews(imdb_id, 6, true))
                .unwrap_or_else(|e| panic!("fetch_title_reviews failed for {imdb_id} ({label}): {e}"));
            let elapsed_ms = started.elapsed().as_millis();

            assert_eq!(bundle.imdb_id, imdb_id);
            assert!(
                bundle.aggregate_rating.unwrap_or(0.0) > 5.0,
                "expected valid aggregate_rating for {imdb_id}"
            );
            assert!(
                bundle.vote_count.unwrap_or(0) > 10_000,
                "expected vote_count > 10k for {imdb_id}"
            );
            assert!(
                bundle.reviews.len() >= 4,
                "expected >= 4 reviews for {imdb_id}, got {}",
                bundle.reviews.len()
            );

            let translated_count = bundle.reviews.iter().filter(|r| r.translated).count();
            assert!(
                translated_count >= 4,
                "expected >= 4 translated reviews for {imdb_id}, got {translated_count}"
            );

            for r in &bundle.reviews {
                assert!(!r.author.is_empty());
                assert!(r.body_original.chars().count() <= MAX_REVIEW_BODY_CHARS + 1);
                if r.translated {
                    let tr_body = r.body_tr.as_deref().expect("translated review must have body_tr");
                    assert_ne!(tr_body, r.body_original);
                    assert!(
                        is_likely_turkish(tr_body),
                        "expected Turkish body_tr for {imdb_id}/{}: {tr_body}",
                        r.id
                    );
                }
            }

            // Verify 0ms synchronous cache hit + instant async cache hit
            let sync_hit = get_cached_reviews(imdb_id).expect("sync reviews cache hit");
            assert_eq!(sync_hit.reviews.len(), bundle.reviews.len());
            let cache_start = std::time::Instant::now();
            let async_hit = rt
                .block_on(fetch_title_reviews(imdb_id, 6, true))
                .expect("cached fetch should succeed");
            assert_eq!(async_hit.reviews.len(), bundle.reviews.len());
            assert!(cache_start.elapsed() < Duration::from_millis(20));

            let sample = &bundle.reviews[0];
            println!(
                "[OK] {label} ({imdb_id}) in {elapsed_ms}ms | IMDb {:.1} ({}) | {} reviews | sample TR title: {:?} | sample TR body: {:.120}...",
                bundle.aggregate_rating.unwrap_or(0.0),
                format_vote_count_tr(bundle.vote_count.unwrap_or(0)),
                bundle.reviews.len(),
                sample.title_tr.as_deref().unwrap_or(&sample.title_original),
                sample.body_tr.as_deref().unwrap_or(&sample.body_original)
            );
        }
    }

    #[test]
    #[ignore]
    fn live_progressive_reviews_timing_benchmark() {
        let rt = crate::tokio_runtime();

        for (imdb_id, label) in [
            ("tt15239678", "Dune: Part Two"),
            ("tt16358384", "Tulsa King"),
            ("tt0903747", "Breaking Bad"),
        ] {
            // Clear RAM cache entry to benchmark fresh cold network timing
            clear_reviews_cache();
            let t0 = std::time::Instant::now();
            let mut bundle = rt
                .block_on(fetch_title_reviews_raw(imdb_id, REVIEWS_DEFAULT_LIMIT))
                .unwrap_or_else(|e| panic!("fetch_title_reviews_raw failed for {imdb_id}: {e}"));
            let raw_ms = t0.elapsed().as_millis();

            let t_prio = std::time::Instant::now();
            rt.block_on(translate_reviews_priority(&mut bundle, 3));
            let prio_ms = t_prio.elapsed().as_millis();
            let first_paint_ms = t0.elapsed().as_millis();

            let prio_translated = bundle.reviews.iter().filter(|r| r.translated).count();
            assert!(
                prio_translated >= 3.min(bundle.reviews.len()),
                "expected top 3 priority reviews translated for {imdb_id}, got {prio_translated}"
            );

            let t_rem = std::time::Instant::now();
            rt.block_on(translate_reviews_remaining(&mut bundle, 3));
            let rem_ms = t_rem.elapsed().as_millis();

            // 0ms cached hit check
            let t_warm = std::time::Instant::now();
            let cached = get_cached_reviews(imdb_id).expect("cached hit after progressive run");
            let warm_us = t_warm.elapsed().as_micros();
            assert_eq!(cached.reviews.len(), bundle.reviews.len());

            println!(
                "[BENCH] {label} ({imdb_id}) | raw={raw_ms}ms | prio_3_tr={prio_ms}ms | first_paint_tr={first_paint_ms}ms | bg_rem={rem_ms}ms | warm_hit={warm_us}us"
            );
        }
    }
}
