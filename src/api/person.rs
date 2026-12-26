use anyhow::{anyhow, Result};
use futures::future::select_ok;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::discover::resize_imdb_poster_url;
use super::stremio::{is_imdb_id, metahub_background_url, metahub_poster_url, MetaSummary};
use crate::core::translate::decode_html_entities;

pub const IMDB_PERSON_GRAPHQL_PRIMARY_URL: &str = "https://caching.graphql.imdb.com/";
pub const IMDB_PERSON_GRAPHQL_FALLBACK_URL: &str = "https://api.graphql.imdb.com/";
pub const IMDB_PERSON_TIMEOUT_SECS: u64 = 6;
pub const IMDB_PERSON_CACHE_TTL_SECS: u64 = 30 * 60;
const IMDB_PERSON_CACHE_MAX_ENTRIES: usize = 128;

/// Browser User-Agent paired with mandatory `x-imdb-client-name: imdb-web-next` header
/// (omitting `x-imdb-client-name` triggers CloudFront HTTP 403).
const IMDB_PERSON_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Single-round-trip IMDb GraphQL query (`mainSearch(NAME)`) fetching portrait, bio,
/// professions, `knownFor`, and full `credits` (with `episodeCredits` inside `Cast`/`Crew`
/// inline fragments as required by IMDb's GraphQL schema).
const IMDB_PERSON_FILMOGRAPHY_QUERY: &str = r#"query PersonFilmography($term: String!) {
  mainSearch(first: 1, options: { searchTerm: $term, type: NAME }) {
    edges {
      node {
        entity {
          ... on Name {
            id
            nameText { text }
            primaryImage { url }
            primaryProfessions { category { text } }
            bio { text { plainText } }
            birthDate { date }
            knownFor(first: 10) {
              edges {
                node {
                  credit {
                    category { id text }
                    ... on Cast { characters { name } }
                  }
                  title {
                    id titleText { text } titleType { id }
                    releaseYear { year endYear }
                    primaryImage { url }
                    ratingsSummary { aggregateRating voteCount }
                  }
                }
              }
            }
            credits(first: 35, filter: { categories: ["actor", "actress", "director", "writer", "producer"] }) {
              edges {
                node {
                  category { id text }
                  ... on Cast { characters { name } episodeCredits(first: 0) { total } }
                  ... on Crew { episodeCredits(first: 0) { total } }
                  title {
                    id titleText { text } titleType { id }
                    releaseYear { year endYear }
                    primaryImage { url }
                    ratingsSummary { aggregateRating voteCount }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}"#;

// ============================================================================
// PUBLIC DATA MODELS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonCredit {
    pub id: String,
    pub title: String,
    pub media_type: String,
    pub poster: Option<String>,
    pub release_info: Option<String>,
    pub imdb_rating: Option<String>,
    pub vote_count: u64,
    pub role_tr: String,
    pub character: Option<String>,
    pub episode_count: Option<u32>,
}

impl PersonCredit {
    /// Converts a person filmography credit into a [`MetaSummary`] ready for Detail navigation.
    pub fn to_meta_summary(&self) -> MetaSummary {
        MetaSummary {
            id: self.id.clone(),
            media_type: self.media_type.clone(),
            name: self.title.clone(),
            poster: self.poster.clone().or_else(|| metahub_poster_url(&self.id)),
            background: metahub_background_url(&self.id),
            logo: None,
            description: None,
            release_info: self.release_info.clone(),
            imdb_rating: self.imdb_rating.clone(),
            genres: Vec::new(),
            runtime: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersonProfile {
    pub id: String,
    pub name: String,
    pub portrait: Option<String>,
    pub professions_tr: Vec<String>,
    pub birth_year: Option<String>,
    pub bio: Option<String>,
    pub credits: Vec<PersonCredit>,
}

impl PersonProfile {
    /// Computes 2-letter uppercase monogram initials (e.g. `"Jun'ya Enoki"` -> `"JE"`)
    /// for graceful fallback when IMDb returns `primaryImage: null`.
    pub fn initials(&self) -> String {
        let parts: Vec<&str> = self.name.split_whitespace().collect();
        match parts.as_slice() {
            [] => "?".to_string(),
            [single] => single.chars().take(2).collect::<String>().to_uppercase(),
            [first, .., last] => {
                let mut out = String::new();
                if let Some(c) = first.chars().find(|c| c.is_alphanumeric()) {
                    out.push(c);
                }
                if let Some(c) = last.chars().find(|c| c.is_alphanumeric()) {
                    out.push(c);
                }
                if out.is_empty() {
                    "?".to_string()
                } else {
                    out.to_uppercase()
                }
            }
        }
    }
}

// ============================================================================
// URL RESIZING & TURKISH LOCALIZATION HELPERS
// ============================================================================

/// Rewrites raw 800KB+ IMDb person `primaryImage.url` (`._V1_.jpg`) into crisp ~13KB
/// `._V1_QL75_UX280_.jpg` circular portraits (63× bandwidth reduction verified live).
pub fn resize_imdb_portrait_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.contains("._V1_.") && !trimmed.contains("_UX") {
        trimmed.replacen("._V1_.", "._V1_QL75_UX280_.", 1)
    } else {
        trimmed.to_string()
    }
}

/// Localizes IMDb profession / credit category names and IDs to crisp Turkish labels.
pub fn localize_profession_tr(raw: &str) -> String {
    let decoded = decode_html_entities(raw);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let key = trimmed
        .to_ascii_lowercase()
        .replace(['-', ' '], "_");
    match key.as_str() {
        "actor" | "actress" | "voice" | "voice_actor" => "Oyuncu".to_string(),
        "director" => "Yönetmen".to_string(),
        "writer" | "screenwriter" => "Senarist".to_string(),
        "producer" | "executive_producer" => "Yapımcı".to_string(),
        "composer" | "music_department" => "Besteci".to_string(),
        "soundtrack" => "Müzik".to_string(),
        "cinematographer" | "director_of_photography" => "Görüntü Yönetmeni".to_string(),
        "editor" => "Kurgucu".to_string(),
        "creator" | "showrunner" => "Yaratıcı".to_string(),
        "animator" | "animation_department" => "Animatör".to_string(),
        "stunts" | "stunt" => "Dublör".to_string(),
        "sound_department" => "Ses".to_string(),
        "art_department" | "art_director" | "production_designer" => "Sanat Yönetmeni".to_string(),
        "costume_designer" | "costume_department" => "Kostüm Tasarımı".to_string(),
        "visual_effects" | "special_effects" => "Görsel Efekt".to_string(),
        "casting_director" | "casting_department" => "Oyuncu Seçimi".to_string(),
        "self" => "Kendisi".to_string(),
        "archive_footage" | "archive_sound" => "Arşiv".to_string(),
        "miscellaneous" | "miscellaneous_crew" | "additional_crew" => "Ekip".to_string(),
        "thanks" => "Teşekkür".to_string(),
        _ => trimmed.to_string(),
    }
}

fn is_minor_primary_profession(raw: &str) -> bool {
    let key = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
    matches!(
        key.as_str(),
        "soundtrack"
            | "self"
            | "archive_footage"
            | "archive_sound"
            | "miscellaneous"
            | "miscellaneous_crew"
            | "additional_crew"
            | "thanks"
    )
}

fn is_excluded_credit_category(category_id: Option<&str>, category_text: Option<&str>) -> bool {
    let check = |raw: &str| {
        let key = raw.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        matches!(
            key.as_str(),
            "miscellaneous"
                | "additional_crew"
                | "self"
                | "archive_footage"
                | "archive_sound"
                | "thanks"
                | "soundtrack"
                | "stunts"
                | "casting_department"
                | "editorial_department"
                | "camera_department"
                | "visual_effects"
                | "special_effects"
                | "make_up_department"
                | "costume_department"
                | "art_department"
                | "production_manager"
                | "assistant_director"
                | "location_management"
                | "transportation_department"
                | "script_department"
        )
    };
    category_id.is_some_and(check) || category_text.is_some_and(check)
}

fn map_person_title_type(raw_type: Option<&str>) -> Option<&'static str> {
    match raw_type.map(str::trim) {
        Some("movie" | "tvMovie") => Some("movie"),
        Some("tvSeries" | "tvMiniSeries") => Some("series"),
        None | Some("") => Some("movie"),
        _ => None,
    }
}

fn canonical_role_key(category_id: Option<&str>, category_text: Option<&str>) -> String {
    category_id
        .or(category_text)
        .map(|s| s.trim().to_ascii_lowercase().replace(['-', ' '], "_"))
        .unwrap_or_default()
}

fn role_priority(role_key: &str, director_primary: bool) -> u8 {
    if director_primary {
        match role_key {
            "director" => 5,
            "writer" | "screenwriter" => 4,
            "actor" | "actress" => 3,
            "producer" | "executive_producer" => 2,
            "composer" => 2,
            "" => 0,
            _ => 1,
        }
    } else {
        match role_key {
            "actor" | "actress" => 5,
            "director" => 4,
            "writer" | "screenwriter" => 3,
            "producer" | "executive_producer" => 2,
            "composer" => 2,
            "" => 0,
            _ => 1,
        }
    }
}

fn extract_birth_year(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.len() >= 4 && trimmed.as_bytes()[..4].iter().all(|b| b.is_ascii_digit()) {
        Some(trimmed[..4].to_string())
    } else {
        None
    }
}

fn clean_decoded_text(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let decoded = decode_html_entities(raw);
    let trimmed = decoded.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_characters(obj: &Value) -> Option<String> {
    let arr = obj.get("characters").and_then(|c| c.as_array())?;
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for entry in arr {
        if let Some(name) = clean_decoded_text(entry.get("name").and_then(|v| v.as_str())) {
            let key = name.to_ascii_lowercase();
            if seen.insert(key) {
                names.push(name);
                if names.len() >= 2 {
                    break;
                }
            }
        }
    }
    if names.is_empty() {
        None
    } else {
        Some(names.join(" / "))
    }
}

// ============================================================================
// 30-MIN THREAD-SAFE IN-MEMORY PERSON CACHE
// ============================================================================

#[derive(Debug, Clone)]
struct CachedPersonProfile {
    profile: PersonProfile,
    cached_at: Instant,
}

fn person_cache() -> &'static RwLock<HashMap<String, CachedPersonProfile>> {
    static CACHE: OnceLock<RwLock<HashMap<String, CachedPersonProfile>>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

fn normalized_person_cache_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Clears the 30-minute in-memory IMDb person filmography cache (primarily for tests / refresh).
pub fn clear_person_cache() {
    person_cache().write().clear();
}

/// Returns a fresh cached [`PersonProfile`] synchronously (`0ms`) if available within the 30-min TTL.
pub fn get_cached_person_filmography(name: &str) -> Option<PersonProfile> {
    let key = normalized_person_cache_key(name);
    if key.is_empty() {
        return None;
    }
    let ttl = Duration::from_secs(IMDB_PERSON_CACHE_TTL_SECS);
    let guard = person_cache().read();
    let entry = guard.get(&key)?;
    if entry.cached_at.elapsed() < ttl {
        Some(entry.profile.clone())
    } else {
        None
    }
}

fn put_cached_person_profile(key: String, profile: PersonProfile) {
    let ttl = Duration::from_secs(IMDB_PERSON_CACHE_TTL_SECS);
    let mut guard = person_cache().write();
    guard.retain(|_, v| v.cached_at.elapsed() < ttl);
    if guard.len() >= IMDB_PERSON_CACHE_MAX_ENTRIES && !guard.contains_key(&key) {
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
        CachedPersonProfile {
            profile,
            cached_at: Instant::now(),
        },
    );
}

// ============================================================================
// POOLED HTTP/2 + IPv4 IMDB GRAPHQL CLIENT (SIMULTANEOUS MIRROR RACE)
// ============================================================================

fn person_pooled_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(IMDB_PERSON_TIMEOUT_SECS))
            .user_agent(IMDB_PERSON_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn person_pooled_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .http1_only()
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(IMDB_PERSON_TIMEOUT_SECS))
            .user_agent(IMDB_PERSON_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

async fn post_single_person_graphql(
    client: &'static reqwest::Client,
    url: &'static str,
    body_bytes: Vec<u8>,
) -> Result<Value> {
    let resp = client
        .post(url)
        .timeout(Duration::from_secs(IMDB_PERSON_TIMEOUT_SECS))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .header("x-imdb-client-name", "imdb-web-next")
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| anyhow!("IMDb PersonFilmography POST {url} failed: {e:#}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!(
            "HTTP {} from IMDb PersonFilmography {url}",
            status.as_u16()
        ));
    }
    let val: Value = resp.json().await?;
    // Ignore `extensions.entitlements.inUse: true` whenever `data.mainSearch` is populated!
    if val
        .get("data")
        .and_then(|d| d.get("mainSearch"))
        .is_none()
    {
        if let Some(msg) = val
            .get("errors")
            .and_then(|e| e.as_array())
            .and_then(|arr| arr.first())
            .and_then(|err| err.get("message"))
            .and_then(|m| m.as_str())
        {
            return Err(anyhow!("IMDb PersonFilmography GraphQL error: {msg}"));
        }
        return Err(anyhow!(
            "missing data.mainSearch in PersonFilmography response from {url}"
        ));
    }
    Ok(val)
}

async fn post_imdb_person_fast(name: &str) -> Result<Value> {
    let payload = json!({
        "operationName": "PersonFilmography",
        "query": IMDB_PERSON_FILMOGRAPHY_QUERY,
        "variables": { "term": name.trim() },
    });
    let body_bytes = serde_json::to_vec(&payload)?;

    let plan: [(&'static str, &'static reqwest::Client, u64); 4] = [
        (
            IMDB_PERSON_GRAPHQL_PRIMARY_URL,
            person_pooled_http2_client(),
            0,
        ),
        (
            IMDB_PERSON_GRAPHQL_FALLBACK_URL,
            person_pooled_http2_client(),
            0,
        ),
        (
            IMDB_PERSON_GRAPHQL_PRIMARY_URL,
            person_pooled_http1_client(),
            950,
        ),
        (
            IMDB_PERSON_GRAPHQL_FALLBACK_URL,
            person_pooled_http1_client(),
            1000,
        ),
    ];

    let probes: Vec<_> = plan
        .into_iter()
        .map(|(url, client, delay_ms)| {
            let bytes = body_bytes.clone();
            Box::pin(async move {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                post_single_person_graphql(client, url, bytes).await
            })
        })
        .collect();

    tokio::time::timeout(Duration::from_secs(IMDB_PERSON_TIMEOUT_SECS), async move {
        match select_ok(probes).await {
            Ok((val, _remaining)) => Ok(val),
            Err(last_err) => Err(anyhow!(
                "all IMDb PersonFilmography mirrors failed: {last_err}"
            )),
        }
    })
    .await
    .map_err(|_| anyhow!("IMDb PersonFilmography timed out after {IMDB_PERSON_TIMEOUT_SECS}s"))?
}

// ============================================================================
// PURE OFFLINE PARSER, FILTERING, DEDUPLICATION & RANKING
// ============================================================================

#[derive(Debug, Clone)]
struct CreditCandidate {
    credit: PersonCredit,
    role_prio: u8,
    rating_num: Option<f64>,
    is_known_for: bool,
    known_for_rank: Option<usize>,
}

fn parse_title_credit(
    title_obj: &Value,
    category_id: Option<&str>,
    category_text: Option<&str>,
    character: Option<String>,
    episode_count: Option<u32>,
    fallback_role_tr: &str,
    director_primary: bool,
    is_known_for: bool,
    known_for_rank: Option<usize>,
) -> Option<CreditCandidate> {
    if is_excluded_credit_category(category_id, category_text) {
        return None;
    }

    let id = title_obj
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| is_imdb_id(s))?
        .to_string();

    let title = clean_decoded_text(
        title_obj
            .get("titleText")
            .and_then(|t| t.get("text"))
            .and_then(|v| v.as_str()),
    )?;

    let raw_type = title_obj
        .get("titleType")
        .and_then(|t| t.get("id"))
        .and_then(|v| v.as_str());
    let media_type = map_person_title_type(raw_type)?.to_string();

    let poster = title_obj
        .get("primaryImage")
        .and_then(|p| p.get("url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(resize_imdb_poster_url)
        .or_else(|| metahub_poster_url(&id));

    let release_year_obj = title_obj.get("releaseYear");
    let year_opt = release_year_obj
        .and_then(|ry| ry.get("year"))
        .and_then(|v| v.as_u64());
    let end_year_opt = release_year_obj
        .and_then(|ry| ry.get("endYear"))
        .and_then(|v| v.as_u64());
    let release_info = match (year_opt, end_year_opt) {
        (Some(y), Some(ey)) if ey > y => Some(format!("{y}–{ey}")),
        (Some(y), _) if media_type == "series" => Some(format!("{y}–")),
        (Some(y), _) => Some(y.to_string()),
        _ => None,
    };

    let ratings = title_obj.get("ratingsSummary");
    let rating_num = ratings
        .and_then(|r| r.get("aggregateRating"))
        .and_then(|v| v.as_f64())
        .filter(|f| f.is_finite() && *f > 0.0);
    let imdb_rating = rating_num.map(|f| format!("{f:.1}"));
    let vote_count = ratings
        .and_then(|r| r.get("voteCount"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let role_key = canonical_role_key(category_id, category_text);
    let role_prio = role_priority(&role_key, director_primary);
    let role_tr = category_id
        .or(category_text)
        .map(localize_profession_tr)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_role_tr.to_string());

    // Normalize 0 episodes to None (IMDb uses 0 when episodeCredits is absent/uncounted)
    let clean_ep_count = episode_count.filter(|&n| n > 0);

    Some(CreditCandidate {
        credit: PersonCredit {
            id,
            title,
            media_type,
            poster,
            release_info,
            imdb_rating,
            vote_count,
            role_tr,
            character,
            episode_count: clean_ep_count,
        },
        role_prio,
        rating_num,
        is_known_for,
        known_for_rank,
    })
}

fn merge_credit_candidate(existing: &mut CreditCandidate, incoming: CreditCandidate) {
    existing.is_known_for |= incoming.is_known_for;
    existing.known_for_rank = match (existing.known_for_rank, incoming.known_for_rank) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    if incoming.credit.vote_count > existing.credit.vote_count {
        existing.credit.vote_count = incoming.credit.vote_count;
    }
    if existing.credit.imdb_rating.is_none() && incoming.credit.imdb_rating.is_some() {
        existing.credit.imdb_rating = incoming.credit.imdb_rating;
        existing.rating_num = incoming.rating_num;
    }
    if existing.credit.poster.is_none() && incoming.credit.poster.is_some() {
        existing.credit.poster = incoming.credit.poster;
    }
    if existing.credit.release_info.is_none() && incoming.credit.release_info.is_some() {
        existing.credit.release_info = incoming.credit.release_info;
    }
    existing.credit.episode_count = match (existing.credit.episode_count, incoming.credit.episode_count)
    {
        (Some(a), Some(b)) => Some(a.max(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    };

    let incoming_has_char = incoming.credit.character.is_some();
    let existing_has_char = existing.credit.character.is_some();

    if incoming.role_prio > existing.role_prio
        || (incoming.role_prio == existing.role_prio && incoming_has_char && !existing_has_char)
    {
        existing.role_prio = incoming.role_prio;
        existing.credit.role_tr = incoming.credit.role_tr;
        if incoming.credit.character.is_some() {
            existing.credit.character = incoming.credit.character;
        }
    } else if !existing_has_char && incoming_has_char {
        existing.credit.character = incoming.credit.character;
    }
}

fn score_credit_candidate(c: &CreditCandidate) -> f64 {
    let votes = c.credit.vote_count;
    let rating = c.rating_num.unwrap_or(6.5);
    let is_series = c.credit.media_type == "series";
    let eps = c.credit.episode_count;
    let is_tv_cameo = is_series && matches!(eps, Some(1..=2));

    let votes_score = ((votes as f64) + 1.0).ln();
    let mut score = votes_score * 2.2 + rating * 2.0;

    // Authentic (non-miscellaneous) knownFor highlights stay pinned near the top
    if c.is_known_for && !is_tv_cameo {
        let rank_decay = (c.known_for_rank.unwrap_or(9) as f64) * 0.6;
        score += 18.0 - rank_decay;
    }

    // Major breakout role bonus (votes >= 100k, rating >= 7.8, eps > 2 for series)
    let eps_ok_for_breakout = !is_series || eps.map(|n| n > 2).unwrap_or(true);
    if votes >= 100_000 && rating >= 7.8 && eps_ok_for_breakout {
        score += 14.0;
        if is_series && eps.is_some_and(|n| n >= 6) {
            score += 4.0;
        }
    }

    // Multi-episode series regularity boost (surfaces main voice/series roles over brief guest spots)
    if is_series && eps.is_some_and(|n| n >= 8) {
        score += 3.5;
    }

    // Penalize 1–2 episode TV cameos (e.g. 1-ep guest role on a mega-popular sitcom)
    if is_tv_cameo {
        score -= 28.0;
    }

    // Mildly dampen completely unrated/unvoted upcoming projects unless highlighted in knownFor
    if votes == 0 && c.rating_num.is_none() && !c.is_known_for {
        score -= 6.0;
    }

    score
}

/// Pure offline parser for IMDb `mainSearch(NAME)` GraphQL JSON responses.
///
/// Ignores `extensions.entitlements` telemetry whenever `data.mainSearch` is populated,
/// filters `miscellaneous`/`self`/`archive_footage` clutter, penalizes 1–2 ep TV cameos,
/// boosts major breakout roles, deduplicates by IMDb `tt...` ID keeping the best role/character,
/// decodes HTML entities, resizes portrait (`UX280`) and poster (`UX380`) URLs, and localizes
/// professions to Turkish.
pub fn parse_imdb_person_response(val: &Value) -> Result<PersonProfile> {
    let main_search = val
        .get("data")
        .and_then(|d| d.get("mainSearch"))
        .filter(|v| v.is_object())
        .ok_or_else(|| {
            if let Some(msg) = val
                .get("errors")
                .and_then(|e| e.as_array())
                .and_then(|arr| arr.first())
                .and_then(|err| err.get("message"))
                .and_then(|m| m.as_str())
            {
                anyhow!("IMDb PersonFilmography error: {msg}")
            } else {
                anyhow!("missing data.mainSearch in IMDb person response")
            }
        })?;

    let entity = main_search
        .get("edges")
        .and_then(|e| e.as_array())
        .and_then(|arr| arr.first())
        .and_then(|edge| edge.get("node"))
        .and_then(|node| node.get("entity"))
        .filter(|e| e.is_object())
        .ok_or_else(|| anyhow!("no person entity found in IMDb mainSearch response"))?;

    let id = entity
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("missing person id in IMDb entity"))?
        .to_string();

    let name = clean_decoded_text(
        entity
            .get("nameText")
            .and_then(|n| n.get("text"))
            .and_then(|v| v.as_str()),
    )
    .ok_or_else(|| anyhow!("missing person nameText in IMDb entity"))?;

    let portrait = entity
        .get("primaryImage")
        .and_then(|p| p.get("url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(resize_imdb_portrait_url);

    let mut primary_profs_tr = Vec::new();
    let mut seen_primary_profs = HashSet::new();
    let mut minor_profs_tr = Vec::new();
    let mut seen_minor_profs = HashSet::new();
    if let Some(arr) = entity.get("primaryProfessions").and_then(|p| p.as_array()) {
        for item in arr {
            if let Some(raw_prof) = item
                .get("category")
                .and_then(|c| c.get("text"))
                .and_then(|v| v.as_str())
            {
                let localized = localize_profession_tr(raw_prof);
                if localized.is_empty() {
                    continue;
                }
                if is_minor_primary_profession(raw_prof) {
                    if seen_minor_profs.insert(localized.clone()) {
                        minor_profs_tr.push(localized);
                    }
                } else if seen_primary_profs.insert(localized.clone()) {
                    primary_profs_tr.push(localized);
                }
            }
        }
    }
    let professions_tr = if !primary_profs_tr.is_empty() {
        primary_profs_tr
    } else {
        minor_profs_tr
    };

    let director_primary = professions_tr
        .first()
        .is_some_and(|p| p == "Yönetmen");
    let fallback_role_tr = professions_tr
        .first()
        .cloned()
        .unwrap_or_else(|| "Oyuncu".to_string());

    let birth_year = extract_birth_year(
        entity
            .get("birthDate")
            .and_then(|b| b.get("date"))
            .and_then(|v| v.as_str()),
    );

    let bio = clean_decoded_text(
        entity
            .get("bio")
            .and_then(|b| b.get("text"))
            .and_then(|t| t.get("plainText"))
            .and_then(|v| v.as_str()),
    );

    let mut by_title_id: HashMap<String, CreditCandidate> = HashMap::new();

    // 1. Parse `knownFor` highlights
    if let Some(edges) = entity
        .get("knownFor")
        .and_then(|kf| kf.get("edges"))
        .and_then(|e| e.as_array())
    {
        for (rank_idx, edge) in edges.iter().enumerate() {
            let Some(node) = edge.get("node") else {
                continue;
            };
            let Some(title_obj) = node.get("title") else {
                continue;
            };
            let credit_obj = node.get("credit");
            let cat_id = credit_obj
                .and_then(|c| c.get("category"))
                .and_then(|cat| cat.get("id"))
                .and_then(|v| v.as_str());
            let cat_text = credit_obj
                .and_then(|c| c.get("category"))
                .and_then(|cat| cat.get("text"))
                .and_then(|v| v.as_str());
            let character = credit_obj.and_then(extract_characters);

            if let Some(candidate) = parse_title_credit(
                title_obj,
                cat_id,
                cat_text,
                character,
                None,
                &fallback_role_tr,
                director_primary,
                true,
                Some(rank_idx),
            ) {
                let tid = candidate.credit.id.clone();
                if let Some(existing) = by_title_id.get_mut(&tid) {
                    merge_credit_candidate(existing, candidate);
                } else {
                    by_title_id.insert(tid, candidate);
                }
            }
        }
    }

    // 2. Parse full `credits` (with `episodeCredits.total` + `characters`)
    if let Some(edges) = entity
        .get("credits")
        .and_then(|c| c.get("edges"))
        .and_then(|e| e.as_array())
    {
        for edge in edges {
            let Some(node) = edge.get("node") else {
                continue;
            };
            let Some(title_obj) = node.get("title") else {
                continue;
            };
            let cat_id = node
                .get("category")
                .and_then(|cat| cat.get("id"))
                .and_then(|v| v.as_str());
            let cat_text = node
                .get("category")
                .and_then(|cat| cat.get("text"))
                .and_then(|v| v.as_str());
            let character = extract_characters(node);
            let episode_count = node
                .get("episodeCredits")
                .and_then(|ec| ec.get("total"))
                .and_then(|v| v.as_u64())
                .and_then(|n| u32::try_from(n).ok());

            if let Some(candidate) = parse_title_credit(
                title_obj,
                cat_id,
                cat_text,
                character,
                episode_count,
                &fallback_role_tr,
                director_primary,
                false,
                None,
            ) {
                let tid = candidate.credit.id.clone();
                if let Some(existing) = by_title_id.get_mut(&tid) {
                    merge_credit_candidate(existing, candidate);
                } else {
                    by_title_id.insert(tid, candidate);
                }
            }
        }
    }

    let mut ranked: Vec<(f64, CreditCandidate)> = by_title_id
        .into_values()
        .map(|cand| (score_credit_candidate(&cand), cand))
        .collect();

    ranked.sort_by(|(sa, a), (sb, b)| {
        sb.total_cmp(sa)
            .then_with(|| b.credit.vote_count.cmp(&a.credit.vote_count))
            .then_with(|| a.credit.title.cmp(&b.credit.title))
    });

    let credits = ranked.into_iter().map(|(_, c)| c.credit).collect();

    Ok(PersonProfile {
        id,
        name,
        portrait,
        professions_tr,
        birth_year,
        bio,
        credits,
    })
}

// ============================================================================
// PUBLIC ASYNC API
// ============================================================================

/// Fetches a live IMDb actor/director/writer filmography profile by name in a single GraphQL RTT.
///
/// Uses a 30-minute thread-safe in-memory cache keyed by normalized lowercase name and races
/// `caching.graphql.imdb.com` + `api.graphql.imdb.com` over HTTP/2+IPv4 with a 6s ceiling.
pub async fn fetch_person_filmography(name: &str) -> Result<PersonProfile> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("person name must not be empty"));
    }

    let cache_key = normalized_person_cache_key(trimmed);
    if let Some(cached) = get_cached_person_filmography(&cache_key) {
        return Ok(cached);
    }

    let body = post_imdb_person_fast(trimmed).await?;
    let profile = parse_imdb_person_response(&body)?;
    put_cached_person_profile(cache_key, profile.clone());
    Ok(profile)
}

// ============================================================================
// UNIT TESTS + LIVE IMDB PERSON SMOKE TEST
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_resize_and_turkish_profession_localization() {
        assert_eq!(
            resize_imdb_portrait_url(
                "https://m.media-amazon.com/images/M/MV5BTestPortrait._V1_.jpg"
            ),
            "https://m.media-amazon.com/images/M/MV5BTestPortrait._V1_QL75_UX280_.jpg"
        );
        // Already resized URLs remain untouched
        assert_eq!(
            resize_imdb_portrait_url(
                "https://m.media-amazon.com/images/M/MV5BTestPortrait._V1_QL75_UX280_.jpg"
            ),
            "https://m.media-amazon.com/images/M/MV5BTestPortrait._V1_QL75_UX280_.jpg"
        );

        assert_eq!(localize_profession_tr("Actor"), "Oyuncu");
        assert_eq!(localize_profession_tr("actress"), "Oyuncu");
        assert_eq!(localize_profession_tr("Director"), "Yönetmen");
        assert_eq!(localize_profession_tr("Writer"), "Senarist");
        assert_eq!(localize_profession_tr("Producer"), "Yapımcı");
        assert_eq!(localize_profession_tr("Composer"), "Besteci");
        assert_eq!(localize_profession_tr("Soundtrack"), "Müzik");
        assert_eq!(localize_profession_tr("soundtrack"), "Müzik");
    }

    #[test]
    fn parse_filters_miscellaneous_penalizes_cameos_boosts_breakouts_and_decodes_entities() {
        let sample = json!({
            "data": {
                "mainSearch": {
                    "edges": [
                        {
                            "node": {
                                "entity": {
                                    "id": "nm0324658",
                                    "nameText": { "text": "Walton Goggins" },
                                    "primaryImage": {
                                        "url": "https://m.media-amazon.com/images/M/MV5BPortrait._V1_.jpg"
                                    },
                                    "primaryProfessions": [
                                        { "category": { "text": "Actor" } },
                                        { "category": { "text": "Producer" } },
                                        { "category": { "text": "Soundtrack" } },
                                        { "category": { "text": "Self" } },
                                        { "category": { "text": "Archive Footage" } },
                                        { "category": { "text": "Miscellaneous" } },
                                        { "category": { "text": "Thanks" } },
                                        { "category": { "text": "Actor" } }
                                    ],
                                    "bio": {
                                        "text": {
                                            "plainText": "Walton Goggins starred in &quot;Justified&quot; &amp; Tarantino&#39;s Westerns."
                                        }
                                    },
                                    "birthDate": { "date": "1971-11-10" },
                                    "knownFor": {
                                        "edges": [
                                            {
                                                "node": {
                                                    "credit": {
                                                        "category": { "id": "actor", "text": "Actor" },
                                                        "characters": [{ "name": "Boyd Crowder" }]
                                                    },
                                                    "title": {
                                                        "id": "tt1489428",
                                                        "titleText": { "text": "Justified" },
                                                        "titleType": { "id": "tvSeries" },
                                                        "releaseYear": { "year": 2010, "endYear": 2015 },
                                                        "primaryImage": { "url": "https://m.media-amazon.com/images/M/MV5BJustified._V1_.jpg" },
                                                        "ratingsSummary": { "aggregateRating": 8.6, "voteCount": 120000 }
                                                    }
                                                }
                                            },
                                            {
                                                "node": {
                                                    "credit": {
                                                        "category": { "id": "miscellaneous", "text": "Miscellaneous Crew" },
                                                        "characters": []
                                                    },
                                                    "title": {
                                                        "id": "tt9990001",
                                                        "titleText": { "text": "Dubbing Clutter Title" },
                                                        "titleType": { "id": "movie" },
                                                        "releaseYear": { "year": 2020, "endYear": null },
                                                        "primaryImage": null,
                                                        "ratingsSummary": { "aggregateRating": 8.8, "voteCount": 900000 }
                                                    }
                                                }
                                            }
                                        ]
                                    },
                                    "credits": {
                                        "edges": [
                                            {
                                                "node": {
                                                    "category": { "id": "producer", "text": "Producer" },
                                                    "episodeCredits": { "total": 78 },
                                                    "title": {
                                                        "id": "tt1489428",
                                                        "titleText": { "text": "Justified" },
                                                        "titleType": { "id": "tvSeries" },
                                                        "releaseYear": { "year": 2010, "endYear": 2015 },
                                                        "primaryImage": null,
                                                        "ratingsSummary": { "aggregateRating": 8.6, "voteCount": 120000 }
                                                    }
                                                }
                                            },
                                            {
                                                "node": {
                                                    "category": { "id": "actor", "text": "Actor" },
                                                    "characters": [{ "name": "Cooper Howard" }, { "name": "The Ghoul" }],
                                                    "episodeCredits": { "total": 17 },
                                                    "title": {
                                                        "id": "tt12637874",
                                                        "titleText": { "text": "Fallout" },
                                                        "titleType": { "id": "tvSeries" },
                                                        "releaseYear": { "year": 2024, "endYear": null },
                                                        "primaryImage": null,
                                                        "ratingsSummary": { "aggregateRating": 8.3, "voteCount": 310000 }
                                                    }
                                                }
                                            },
                                            {
                                                "node": {
                                                    "category": { "id": "actor", "text": "Actor" },
                                                    "characters": [{ "name": "Oliver" }],
                                                    "episodeCredits": { "total": 1 },
                                                    "title": {
                                                        "id": "tt0898266",
                                                        "titleText": { "text": "The Big Bang Theory" },
                                                        "titleType": { "id": "tvSeries" },
                                                        "releaseYear": { "year": 2007, "endYear": 2019 },
                                                        "primaryImage": null,
                                                        "ratingsSummary": { "aggregateRating": 8.1, "voteCount": 890000 }
                                                    }
                                                }
                                            },
                                            {
                                                "node": {
                                                    "category": { "id": "self", "text": "Self" },
                                                    "episodeCredits": { "total": 2 },
                                                    "title": {
                                                        "id": "tt9990002",
                                                        "titleText": { "text": "Late Night Talk Show" },
                                                        "titleType": { "id": "tvSeries" },
                                                        "releaseYear": { "year": 2023, "endYear": null },
                                                        "primaryImage": null,
                                                        "ratingsSummary": { "aggregateRating": 7.5, "voteCount": 50000 }
                                                    }
                                                }
                                            },
                                            {
                                                "node": {
                                                    "category": { "id": "archive_footage", "text": "Archive Footage" },
                                                    "title": {
                                                        "id": "tt9990003",
                                                        "titleText": { "text": "Archive Clip Special" },
                                                        "titleType": { "id": "movie" },
                                                        "releaseYear": { "year": 2021, "endYear": null },
                                                        "primaryImage": null,
                                                        "ratingsSummary": { "aggregateRating": 7.9, "voteCount": 40000 }
                                                    }
                                                }
                                            },
                                            {
                                                "node": {
                                                    "category": { "id": "actor", "text": "Actor" },
                                                    "characters": [{ "name": "Sonny Burch" }],
                                                    "title": {
                                                        "id": "tt5095030",
                                                        "titleText": { "text": "Ant-Man &amp; the Wasp" },
                                                        "titleType": { "id": "movie" },
                                                        "releaseYear": { "year": 2018, "endYear": null },
                                                        "primaryImage": { "url": "https://m.media-amazon.com/images/M/MV5BAntMan._V1_.jpg" },
                                                        "ratingsSummary": { "aggregateRating": 7.0, "voteCount": 460000 }
                                                    }
                                                }
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    ]
                }
            },
            "extensions": {
                "entitlements": { "inUse": true }
            }
        });

        let profile = parse_imdb_person_response(&sample).expect("parse person response");
        assert_eq!(profile.id, "nm0324658");
        assert_eq!(profile.name, "Walton Goggins");
        assert_eq!(profile.initials(), "WG");
        assert_eq!(
            profile.portrait.as_deref(),
            Some("https://m.media-amazon.com/images/M/MV5BPortrait._V1_QL75_UX280_.jpg")
        );
        assert_eq!(profile.professions_tr, vec!["Oyuncu", "Yapımcı"]);
        assert_eq!(profile.birth_year.as_deref(), Some("1971"));
        assert_eq!(
            profile.bio.as_deref(),
            Some("Walton Goggins starred in \"Justified\" & Tarantino's Westerns.")
        );

        // Filtered out: miscellaneous, self, archive_footage -> 4 valid deduplicated titles remain
        let ids: Vec<&str> = profile.credits.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids.len(), 4);
        assert!(!ids.contains(&"tt9990001"));
        assert!(!ids.contains(&"tt9990002"));
        assert!(!ids.contains(&"tt9990003"));

        // Justified deduplicated: kept "Oyuncu" + "Boyd Crowder" from knownFor AND 78 episodes from credits!
        let justified = profile
            .credits
            .iter()
            .find(|c| c.id == "tt1489428")
            .expect("justified");
        assert_eq!(justified.role_tr, "Oyuncu");
        assert_eq!(justified.character.as_deref(), Some("Boyd Crowder"));
        assert_eq!(justified.episode_count, Some(78));
        assert_eq!(justified.release_info.as_deref(), Some("2010–2015"));
        assert_eq!(
            justified.poster.as_deref(),
            Some("https://m.media-amazon.com/images/M/MV5BJustified._V1_QL75_UX380_.jpg")
        );

        // Fallout (breakout 17 ep, 310k votes, 8.3) has Metahub poster fallback and ranks ABOVE 1-ep Big Bang cameo!
        let fallout_pos = profile
            .credits
            .iter()
            .position(|c| c.id == "tt12637874")
            .expect("fallout pos");
        let antman_pos = profile
            .credits
            .iter()
            .position(|c| c.id == "tt5095030")
            .expect("antman pos");
        let bbt_pos = profile
            .credits
            .iter()
            .position(|c| c.id == "tt0898266")
            .expect("bbt pos");
        assert!(
            fallout_pos < antman_pos && antman_pos < bbt_pos,
            "expected Fallout ({fallout_pos}) < Ant-Man ({antman_pos}) < 1-ep cameo BBT ({bbt_pos})"
        );

        let fallout = &profile.credits[fallout_pos];
        assert_eq!(
            fallout.character.as_deref(),
            Some("Cooper Howard / The Ghoul")
        );
        assert_eq!(
            fallout.poster.as_deref(),
            Some("https://live.metahub.space/poster/medium/tt12637874/img")
        );
        let summary = fallout.to_meta_summary();
        assert_eq!(summary.id, "tt12637874");
        assert_eq!(summary.media_type, "series");
        assert_eq!(summary.name, "Fallout");
        assert_eq!(
            summary.background.as_deref(),
            Some("https://live.metahub.space/background/medium/tt12637874/img")
        );

        // HTML entities decoded in movie title
        let antman = &profile.credits[antman_pos];
        assert_eq!(antman.title, "Ant-Man & the Wasp");
    }

    #[test]
    fn initials_handles_apostrophes_and_single_names() {
        let p1 = PersonProfile {
            id: "nm7121595".into(),
            name: "Jun'ya Enoki".into(),
            portrait: None,
            professions_tr: vec!["Oyuncu".into()],
            birth_year: None,
            bio: None,
            credits: Vec::new(),
        };
        assert_eq!(p1.initials(), "JE");

        let p2 = PersonProfile {
            name: "Zendaya".into(),
            ..p1
        };
        assert_eq!(p2.initials(), "ZE");
    }

    #[test]
    fn primary_professions_falls_back_to_localized_minor_when_only_minor_present() {
        let sample = json!({
            "data": {
                "mainSearch": {
                    "edges": [
                        {
                            "node": {
                                "entity": {
                                    "id": "nm9999999",
                                    "nameText": { "text": "Soundtrack Specialist" },
                                    "primaryImage": null,
                                    "primaryProfessions": [
                                        { "category": { "text": "Soundtrack" } }
                                    ],
                                    "bio": null,
                                    "birthDate": null,
                                    "knownFor": { "edges": [] },
                                    "credits": { "edges": [] }
                                }
                            }
                        }
                    ]
                }
            }
        });
        let profile = parse_imdb_person_response(&sample).expect("parse fallback professions");
        assert_eq!(profile.professions_tr, vec!["Müzik"]);
    }

    #[test]
    #[ignore = "live network smoke test for IMDb PersonFilmography GraphQL API"]
    fn live_imdb_person_filmography_smoke() {
        let rt = crate::tokio_runtime();
        clear_person_cache();

        let t0 = Instant::now();
        let goggins = rt
            .block_on(fetch_person_filmography("Walton Goggins"))
            .expect("live fetch Walton Goggins");
        let elapsed_ms = t0.elapsed().as_millis();
        assert_eq!(goggins.id, "nm0324658");
        assert!(goggins
            .portrait
            .as_deref()
            .is_some_and(|u| u.contains("_UX280_")));
        assert!(goggins.credits.len() >= 10);
        let top10_goggins: Vec<&str> = goggins
            .credits
            .iter()
            .take(10)
            .map(|c| c.title.as_str())
            .collect();
        assert!(
            top10_goggins.iter().any(|t| t.eq_ignore_ascii_case("Fallout")),
            "expected Fallout in Walton Goggins top 10, got {top10_goggins:?}"
        );

        // Instant cache hit check
        let t_cache = Instant::now();
        let cached = rt
            .block_on(fetch_person_filmography("  walton   goggins "))
            .expect("cached fetch Walton Goggins");
        assert_eq!(cached.id, goggins.id);
        assert!(t_cache.elapsed() < Duration::from_millis(20));

        let villeneuve = rt
            .block_on(fetch_person_filmography("Denis Villeneuve"))
            .expect("live fetch Denis Villeneuve");
        assert_eq!(villeneuve.id, "nm0898288");
        assert!(villeneuve.professions_tr.iter().any(|p| p == "Yönetmen"));
        assert!(villeneuve.credits.len() >= 8);

        let enoki = rt
            .block_on(fetch_person_filmography("Jun'ya Enoki"))
            .expect("live fetch Jun'ya Enoki");
        assert_eq!(enoki.id, "nm7121595");
        assert!(
            enoki
                .credits
                .iter()
                .take(5)
                .any(|c| c.title.contains("Jujutsu Kaisen")),
            "expected Jujutsu Kaisen in Jun'ya Enoki top 5"
        );

        println!("LIVE_PERSON_GOGGINS ({elapsed_ms}ms): {top10_goggins:?}");
    }
}
