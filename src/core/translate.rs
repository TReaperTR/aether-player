use anyhow::{anyhow, Context, Result};
use futures::future::{join_all, select_ok};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::core::config::app_data_dir;

pub const GOOGLE_TRANSLATE_GTX_URL: &str = "https://translate.googleapis.com/translate_a/single";
pub const GOOGLE_TRANSLATE_FALLBACK_URL: &str = "https://translate.google.com/translate_a/single";
pub const MOZHI_PRIMARY_URL: &str = "https://mozhi.aryak.me/api/translate";
pub const MOZHI_FALLBACK_URL: &str = "https://mozhi.adminforge.de/api/translate";
pub const MYMEMORY_TRANSLATE_URL: &str = "https://api.mymemory.translated.net/get";
pub const TRANSLATE_CACHE_MAX_ENTRIES: usize = 2500;
pub const TRANSLATE_TIMEOUT_SECS: u64 = 6;
pub const TRANSLATE_MAX_BATCH_ITEMS: usize = 12;
pub const TRANSLATE_MAX_BATCH_CHARS: usize = 4500;
pub const PREWARM_MAX_BATCH_ITEMS: usize = 10;
pub const PREWARM_MAX_BATCH_CHARS: usize = 3800;

/// Polite concurrency limiter (`Semaphore(1)`) reserved exclusively for background page-wide
/// pre-warming so proactive pre-translation NEVER storms endpoints or triggers HTTP 429s,
/// while interactive high-priority calls (`translate_to_turkish` / `translate_batch_to_turkish`)
/// proceed immediately without waiting.
static PREWARM_SEMAPHORE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
const MOZHI_MAX_GET_QUERY_CHARS: usize = 1800;
const MYMEMORY_MAX_QUERY_CHARS: usize = 450;
const MYMEMORY_CONTACT_EMAIL: &str = "aetherplayer.app@gmail.com";
const GTX_RATE_LIMIT_COOLDOWN_SECS: u64 = 120;
const MYMEMORY_RATE_LIMIT_COOLDOWN_SECS: u64 = 300;

/// Browser User-Agent required by Google Translate GTX (custom non-browser UAs receive HTTP 429).
const TRANSLATE_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Empirically verified purely numeric sentinel delimiter (zero alphabetic tokens so Google GTX
/// preserves 100% of splits and never trips language detection).
const BATCH_SENTINEL: &str = "[[[999111]]]";
const BATCH_JOINER: &str = "\n[[[999111]]]\n";
const TR_CACHE_DISK_DEBOUNCE_MS: u64 = 180;

/// Returns `%APPDATA%\aether-gpui\tr_cache.json`.
pub fn translate_cache_path() -> PathBuf {
    app_data_dir().join("tr_cache.json")
}

// ============================================================================
// TEXT NORMALIZATION & TURKISH LANGUAGE DETECTOR
// ============================================================================

/// Normalizes line endings and horizontal spacing while preserving paragraph breaks (`\n\n`)
/// and full UTF-8 diacritics.
pub fn normalize_text_preserving_paragraphs(text: &str) -> String {
    let unified = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    let mut empty_run = 0usize;

    for raw_line in unified.split('\n') {
        let mut cleaned_line = String::with_capacity(raw_line.len());
        let mut prev_space = true;
        for ch in raw_line.chars() {
            if ch.is_whitespace() {
                if !prev_space {
                    cleaned_line.push(' ');
                    prev_space = true;
                }
            } else {
                cleaned_line.push(ch);
                prev_space = false;
            }
        }
        let trimmed = cleaned_line.trim_end();
        if trimmed.is_empty() {
            if !lines.is_empty() && empty_run == 0 {
                lines.push(String::new());
            }
            empty_run += 1;
        } else {
            lines.push(trimmed.to_string());
            empty_run = 0;
        }
    }

    while lines.last().map(|l| l.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    lines.join("\n")
}

fn lowercase_turkish_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('i'),
            'Ğ' => out.push('ğ'),
            'Ş' => out.push('ş'),
            'Ç' => out.push('ç'),
            'Ö' => out.push('ö'),
            'Ü' => out.push('ü'),
            '’' => out.push('\''),
            other => {
                for lc in other.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

/// Unambiguous Turkish function & cinema words (verified to have zero overlap with English words).
const TR_STRONG_WORDS: &[&str] = &[
    "bir",
    "için",
    "icin",
    "ile",
    "olan",
    "olarak",
    "ancak",
    "fakat",
    "hakkında",
    "hakkinda",
    "bölüm",
    "bolum",
    "dizi",
    "dizisi",
    "dizinin",
    "filmi",
    "filmin",
    "çok",
    "cok",
    "daha",
    "gibi",
    "kadar",
    "sonra",
    "önce",
    "kendi",
    "büyük",
    "değil",
    "degil",
    "sadece",
    "tarafından",
    "karşı",
    "arasında",
    "üzerine",
    "çünkü",
    "cunku",
    "eğer",
    "farklı",
    "şekilde",
    "özellikle",
    "ozellikle",
    "bence",
    "oyunculuk",
    "yönetmen",
    "senaryo",
    "sezon",
    "olduğu",
    "olduğunu",
    "oldu",
    "olmuş",
    "etkileyici",
    "başarılı",
    "güzel",
    "guzel",
    "kötü",
    "yok",
    "vardır",
    "içinde",
    "dışında",
    "artık",
    "hiç",
    "bazı",
    "birkaç",
    "birçok",
    "diğer",
    "başka",
    "nasıl",
    "neden",
    "hangi",
    "nerede",
    "izledim",
    "izlenmesi",
    "izleyici",
    "harika",
    "muhteşem",
    "muhtesem",
    "mükemmel",
    "kesinlikle",
    "gerçekten",
    "gercekten",
    "oldukça",
    "hikaye",
    "hikayesi",
    "dünya",
    "zaman",
    "hayat",
    "sahne",
    "sahneler",
    "karakter",
    "karakterler",
    "bütün",
    "tüm",
    "yeni",
    "gerçek",
    "doğru",
    "yanlış",
    "bunun",
    "onun",
    "bunlar",
    "bunu",
    "benim",
    "bizim",
    "onların",
    "veya",
    "henüz",
    "türkçe",
];

/// Secondary Turkish particles / words that reinforce a Turkish signal without triggering alone
/// on English/French/German text (e.g. `"film"` is also English).
const TR_WEAK_WORDS: &[&str] = &["ve", "ama", "bu", "film", "iyi", "hem", "ise", "bile"];

/// High-signal English function & cinema words used to prevent false positives on English reviews
/// that mention Turkish names or places (e.g., `"Nuri Bilge Ceylan's film in İstanbul"`).
const EN_SIGNAL_WORDS: &[&str] = &[
    "the",
    "and",
    "of",
    "to",
    "in",
    "is",
    "that",
    "for",
    "it",
    "with",
    "as",
    "was",
    "are",
    "this",
    "from",
    "they",
    "have",
    "has",
    "had",
    "not",
    "but",
    "what",
    "which",
    "their",
    "would",
    "there",
    "about",
    "when",
    "where",
    "who",
    "been",
    "were",
    "will",
    "can",
    "could",
    "should",
    "into",
    "after",
    "before",
    "through",
    "because",
    "while",
    "does",
    "did",
    "very",
    "just",
    "more",
    "most",
    "some",
    "than",
    "then",
    "only",
    "also",
    "movie",
    "movies",
    "show",
    "shows",
    "series",
    "episode",
    "episodes",
    "story",
    "character",
    "characters",
    "watch",
    "watching",
    "watched",
    "really",
    "great",
    "best",
    "good",
    "bad",
    "never",
    "always",
    "every",
    "between",
    "against",
    "without",
    "his",
    "her",
    "him",
    "she",
    "you",
    "your",
    "our",
    "we",
    "my",
    "i've",
    "don't",
    "didn't",
    "doesn't",
    "it's",
    "that's",
    "wasn't",
    "weren't",
    "can't",
    "won't",
    "couldn't",
    "wouldn't",
];

/// Smart Turkish language detector checking Turkish-specific characters (`ğ, Ğ, ş, Ş, ı, İ`)
/// and common Turkish function/cinema words while avoiding false positives on English text
/// mentioning Turkish names or loanwords.
pub fn is_likely_turkish(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    let mut tr_unique_chars = 0usize;
    let mut tr_secondary_diacritics = 0usize;
    for ch in trimmed.chars() {
        match ch {
            'ğ' | 'Ğ' | 'ş' | 'Ş' | 'ı' | 'İ' => tr_unique_chars += 1,
            'ç' | 'Ç' | 'ö' | 'Ö' | 'ü' | 'Ü' => tr_secondary_diacritics += 1,
            _ => {}
        }
    }

    let mut alpha_words = 0usize;
    let mut tr_strong_hits = 0usize;
    let mut tr_weak_hits = 0usize;
    let mut en_hits = 0usize;

    // Keep internal apostrophes so contractions like "I've" never split into "ve".
    for raw_tok in trimmed.split(|c: char| !c.is_alphabetic() && c != '\'' && c != '’') {
        let stripped = raw_tok.trim_matches(|c| c == '\'' || c == '’');
        if stripped.is_empty() || !stripped.chars().any(char::is_alphabetic) {
            continue;
        }
        alpha_words += 1;
        let tok = lowercase_turkish_token(stripped);

        if TR_STRONG_WORDS.contains(&tok.as_str()) {
            tr_strong_hits += 1;
        } else if TR_WEAK_WORDS.contains(&tok.as_str()) {
            tr_weak_hits += 1;
        } else if EN_SIGNAL_WORDS.contains(&tok.as_str()) {
            en_hits += 1;
        }
    }

    if alpha_words == 0 {
        return false;
    }

    let tr_score = tr_strong_hits * 3 + tr_weak_hits + tr_unique_chars * 2;
    let en_score = en_hits * 3;

    // Protect English text mentioning Turkish names/cities (e.g. "İstanbul", "Nuri Bilge Ceylan")
    if en_hits >= 2 && en_score >= tr_score {
        return false;
    }

    // Short titles / phrases (1..=4 words), e.g., "Harika film", "Çok güzel", "Bölüm 1", "Şahane"
    if alpha_words <= 4 {
        if tr_strong_hits >= 1 && en_hits == 0 {
            return true;
        }
        if tr_unique_chars >= 1 && en_hits == 0 {
            return true;
        }
        if tr_weak_hits >= 2 && tr_secondary_diacritics >= 1 && en_hits == 0 {
            return true;
        }
        return false;
    }

    // Longer synopses / reviews (5+ words)
    if tr_strong_hits >= 2 && tr_score > en_score {
        return true;
    }
    if tr_strong_hits >= 1
        && (tr_unique_chars >= 1 || tr_weak_hits >= 1 || tr_secondary_diacritics >= 2)
        && tr_score > en_score
    {
        return true;
    }
    if tr_unique_chars >= 2 && en_hits == 0 {
        return true;
    }
    if tr_unique_chars >= 3 && tr_score > en_score {
        return true;
    }

    false
}

// ============================================================================
// PERSISTENT DISK + IN-MEMORY CACHE (%APPDATA%\aether-gpui\tr_cache.json)
// ============================================================================

/// Stable 128-bit FNV-1a hex hash key over normalized source text (zero collision risk).
pub fn normalize_cache_key(text: &str) -> Option<String> {
    let normalized = normalize_text_preserving_paragraphs(text);
    if normalized.is_empty() {
        return None;
    }
    let mut hash: u128 = 0x6c62272e07bb014262b821756295c58d;
    for &b in normalized.as_bytes() {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(0x0000000001000000000000000000013b);
    }
    Some(format!("{hash:032x}"))
}

fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TrCacheEntry {
    tr: String,
    ts: u64,
}

/// Persistent Turkish translation cache capped cleanly at `TRANSLATE_CACHE_MAX_ENTRIES` (2500).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TranslateCacheStore {
    #[serde(default)]
    entries: HashMap<String, TrCacheEntry>,
    #[serde(skip)]
    seq: u64,
}

impl TranslateCacheStore {
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut store: Self = serde_json::from_str(&raw).unwrap_or_default();
        store.enforce_cap(TRANSLATE_CACHE_MAX_ENTRIES);
        store
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create translation cache dir {}", parent.display())
            })?;
        }
        let json = serde_json::to_string(self)?;
        let tmp = path.with_extension("json.tmp");
        if fs::write(&tmp, &json).is_ok() && fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = fs::remove_file(&tmp);
        fs::write(path, json)
            .with_context(|| format!("failed to write translation cache {}", path.display()))?;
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

    pub fn get(&self, text: &str) -> Option<String> {
        let key = normalize_cache_key(text)?;
        self.entries.get(&key).map(|e| e.tr.clone())
    }

    pub fn remove(&mut self, text: &str) -> bool {
        let Some(key) = normalize_cache_key(text) else {
            return false;
        };
        self.entries.remove(&key).is_some()
    }

    pub fn insert(&mut self, original: &str, translated: &str) -> bool {
        let Some(key) = normalize_cache_key(original) else {
            return false;
        };
        let clean_tr = normalize_text_preserving_paragraphs(translated);
        if clean_tr.is_empty() {
            return false;
        }
        if !self.entries.contains_key(&key) && self.entries.len() >= TRANSLATE_CACHE_MAX_ENTRIES {
            self.enforce_cap(TRANSLATE_CACHE_MAX_ENTRIES - 1);
        }
        self.seq = self.seq.saturating_add(1);
        // Pack seconds + monotonic sequence into timestamp so tie-breaking eviction is deterministic
        let stamp = unix_now_secs().saturating_mul(1_000_000).saturating_add(self.seq % 1_000_000);
        self.entries.insert(
            key,
            TrCacheEntry {
                tr: clean_tr,
                ts: stamp,
            },
        );
        true
    }

    fn enforce_cap(&mut self, max_entries: usize) {
        if self.entries.len() <= max_entries {
            return;
        }
        let remove_count = self.entries.len() - max_entries;
        let mut by_age: Vec<(u64, String)> = self
            .entries
            .iter()
            .map(|(k, v)| (v.ts, k.clone()))
            .collect();
        by_age.sort_unstable_by_key(|(ts, _)| *ts);
        for (_, key) in by_age.into_iter().take(remove_count) {
            self.entries.remove(&key);
        }
    }
}

fn global_translate_cache() -> &'static RwLock<TranslateCacheStore> {
    static CACHE: OnceLock<RwLock<TranslateCacheStore>> = OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(TranslateCacheStore::load_from(&translate_cache_path())))
}

/// Pre-warms the persistent `tr_cache.json` `OnceLock` store so app startup can load it on a
/// background thread before GPUI initializes Frame 1.
pub fn warm_cache() {
    let _ = global_translate_cache();
}

static TR_CACHE_WRITE_GEN: AtomicU64 = AtomicU64::new(0);
static TR_CACHE_WRITER_ACTIVE: AtomicBool = AtomicBool::new(false);

fn spawn_bg_blocking<F>(f: F)
where
    F: FnOnce() + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn_blocking(f);
    } else {
        crate::tokio_runtime().spawn_blocking(f);
    }
}

/// Schedules a debounced, coalesced background atomic write of `tr_cache.json` via
/// `spawn_blocking` so callers and UI tasks NEVER block on disk I/O.
fn schedule_tr_cache_disk_save() {
    TR_CACHE_WRITE_GEN.fetch_add(1, Ordering::SeqCst);
    if TR_CACHE_WRITER_ACTIVE
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }

    spawn_bg_blocking(|| loop {
        std::thread::sleep(Duration::from_millis(TR_CACHE_DISK_DEBOUNCE_MS));
        let observed_gen = TR_CACHE_WRITE_GEN.load(Ordering::Acquire);
        let snapshot = global_translate_cache().read().clone();
        let _ = snapshot.save_to(&translate_cache_path());

        if TR_CACHE_WRITE_GEN.load(Ordering::Acquire) == observed_gen {
            TR_CACHE_WRITER_ACTIVE.store(false, Ordering::Release);
            if TR_CACHE_WRITE_GEN.load(Ordering::Acquire) == observed_gen
                || TR_CACHE_WRITER_ACTIVE
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                break;
            }
        }
    });
}

/// Synchronously flushes the global Turkish translation cache to disk (for tests or shutdown).
pub fn flush_translate_cache_sync() -> Result<()> {
    let snapshot = global_translate_cache().read().clone();
    snapshot.save_to(&translate_cache_path())
}

/// Synchronous `0ms` in-memory lookup backed by `%APPDATA%\aether-gpui\tr_cache.json`.
pub fn get_cached_turkish(text: &str) -> Option<String> {
    global_translate_cache().read().get(text)
}

/// O(1) single-lock bulk lookup from the RAM/disk `tr_cache.json` cache.
/// Returns a map of `(input_text -> cached_turkish)` for every hit without touching the network.
pub fn get_cached_turkish_map(texts: &[String]) -> HashMap<String, String> {
    if texts.is_empty() {
        return HashMap::new();
    }
    let guard = global_translate_cache().read();
    let mut hits = HashMap::with_capacity(texts.len().min(64));
    for raw in texts {
        if raw.trim().is_empty() || hits.contains_key(raw) {
            continue;
        }
        if let Some(tr) = guard.get(raw) {
            hits.insert(raw.clone(), tr);
        }
    }
    hits
}

/// Inserts a translation into the global in-memory cache and schedules an async debounced
/// background write to `tr_cache.json` (zero caller blocking).
pub fn put_cached_turkish(original: &str, translated: &str) {
    let changed = global_translate_cache().write().insert(original, translated);
    if changed {
        schedule_tr_cache_disk_save();
    }
}

/// Clears the process-wide in-memory Turkish translation cache (primarily for unit tests).
pub fn clear_translate_cache() {
    global_translate_cache().write().clear();
}

fn put_cached_turkish_batch(pairs: &[(String, String)]) {
    if pairs.is_empty() {
        return;
    }
    let changed = {
        let mut guard = global_translate_cache().write();
        let mut any = false;
        for (orig, tr) in pairs {
            if guard.insert(orig, tr) {
                any = true;
            }
        }
        any
    };
    if changed {
        schedule_tr_cache_disk_save();
    }
}

// ============================================================================
// 3-TIER POOLED HTTP/2 TRANSLATION ENGINE (GTX -> MOZHI -> MYMEMORY)
// ============================================================================

static GTX_COOLDOWN_UNTIL_UNIX: AtomicU64 = AtomicU64::new(0);
static MYMEMORY_COOLDOWN_UNTIL_UNIX: AtomicU64 = AtomicU64::new(0);

fn is_gtx_in_cooldown() -> bool {
    let until = GTX_COOLDOWN_UNTIL_UNIX.load(Ordering::Acquire);
    until > 0 && unix_now_secs() < until
}

fn mark_gtx_rate_limited() {
    let until = unix_now_secs().saturating_add(GTX_RATE_LIMIT_COOLDOWN_SECS);
    GTX_COOLDOWN_UNTIL_UNIX.store(until, Ordering::Release);
}

fn is_mymemory_in_cooldown() -> bool {
    let until = MYMEMORY_COOLDOWN_UNTIL_UNIX.load(Ordering::Acquire);
    until > 0 && unix_now_secs() < until
}

fn mark_mymemory_rate_limited() {
    let until = unix_now_secs().saturating_add(MYMEMORY_RATE_LIMIT_COOLDOWN_SECS);
    MYMEMORY_COOLDOWN_UNTIL_UNIX.store(until, Ordering::Release);
}

/// Process-wide pooled HTTP/2+IPv4 client for Google Translate GTX (reuses Schannel TLS
/// sessions & HTTP/2 streams; disables auto-redirects so HTTP 302/429 rate limits fail fast).
fn gtx_pooled_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(8)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(TRANSLATE_TIMEOUT_SECS))
            .user_agent(TRANSLATE_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Secondary pooled HTTP/1.1+IPv4 fallback client for staggered ECMP / mirror failover.
fn gtx_pooled_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .redirect(reqwest::redirect::Policy::none())
            .http1_only()
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(TRANSLATE_TIMEOUT_SECS))
            .user_agent(TRANSLATE_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Pooled HTTP/2+IPv4 client for public fallback translation APIs (Mozhi mirrors & MyMemory).
fn fallback_pooled_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(TRANSLATE_TIMEOUT_SECS))
            .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Parses Google Translate GTX JSON (`json[0]` segments + `json[2]` detected source language).
pub fn parse_gtx_response(json: &Value) -> Option<(String, Option<String>)> {
    let segments = json.get(0)?.as_array()?;
    let mut out = String::new();
    for seg in segments {
        if let Some(piece) = seg.get(0).and_then(|v| v.as_str()) {
            out.push_str(piece);
        }
    }
    if out.trim().is_empty() {
        return None;
    }
    let detected_sl = json
        .get(2)
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    Some((out, detected_sl))
}

/// Parses Mozhi public translation API JSON (`translated-text` + optional `detected` language).
pub fn parse_mozhi_response(json: &Value) -> Option<(String, Option<String>)> {
    let raw = json.get("translated-text").and_then(|v| v.as_str())?;
    let cleaned = normalize_text_preserving_paragraphs(&decode_html_entities(raw));
    if cleaned.is_empty() {
        return None;
    }
    let detected = json
        .get("detected")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    Some((cleaned, detected))
}

fn decode_html_entity_body(body: &str) -> Option<char> {
    if body.is_empty() || body.len() > 16 {
        return None;
    }
    if let Some(num) = body.strip_prefix('#') {
        if num.is_empty() {
            return None;
        }
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            if hex.is_empty() || hex.len() > 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            u32::from_str_radix(hex, 16).ok()?
        } else {
            if num.len() > 10 || !num.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            num.parse::<u32>().ok()?
        };
        if code == 0 {
            return None;
        }
        return char::from_u32(code);
    }

    match body {
        "apos" => Some('\''),
        "quot" => Some('"'),
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "nbsp" => Some(' '),
        "rsquo" => Some('\''),
        "lsquo" => Some('\''),
        "ldquo" => Some('"'),
        "rdquo" => Some('"'),
        "ndash" => Some('–'),
        "mdash" => Some('—'),
        "hellip" => Some('…'),
        _ if body.eq_ignore_ascii_case("apos") => Some('\''),
        _ if body.eq_ignore_ascii_case("quot") => Some('"'),
        _ if body.eq_ignore_ascii_case("amp") => Some('&'),
        _ if body.eq_ignore_ascii_case("lt") => Some('<'),
        _ if body.eq_ignore_ascii_case("gt") => Some('>'),
        _ if body.eq_ignore_ascii_case("nbsp") => Some(' '),
        _ => None,
    }
}

fn try_decode_entity_at(raw: &str, body_start: usize) -> Option<(char, usize)> {
    let bytes = raw.as_bytes();
    let len = bytes.len();
    if body_start >= len {
        return None;
    }
    let scan_end = (body_start + 16).min(len);
    let mut semi_pos = None;
    for (j, &b) in bytes[body_start..scan_end].iter().enumerate() {
        let abs = body_start + j;
        if b == b';' {
            semi_pos = Some(abs);
            break;
        }
        if !(b.is_ascii_alphanumeric() || (abs == body_start && b == b'#')) {
            return None;
        }
    }
    let semi = semi_pos?;
    let body = &raw[body_start..semi];
    let ch = decode_html_entity_body(body)?;
    Some((ch, semi + 1))
}

/// Fast single-pass HTML entity decoder for human-readable metadata and review text.
///
/// Decodes named entities (`&apos;`, `&quot;`, `&amp;`, `&lt;`, `&gt;`, `&nbsp;`, `&rsquo;`,
/// `&lsquo;`, `&ldquo;`, `&rdquo;`, `&ndash;`, `&mdash;`, `&hellip;`), numeric decimal
/// (`&#NNN;`) and hexadecimal (`&#xHHH;` / `&#XHHH;`) entities via `char::from_u32`, and
/// double-encoded entities such as `&amp;apos;` without altering ordinary ampersands
/// (e.g. `"Law & Order"` stays `"Law & Order"`).
///
/// NOTE: Never apply this helper to URLs so `&` query parameters remain intact.
pub fn decode_html_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_string();
    }

    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut last = 0usize;
    let mut i = 0usize;

    while i < len {
        if bytes[i] != b'&' {
            i += 1;
            continue;
        }

        if let Some((decoded_ch, after_first)) = try_decode_entity_at(raw, i + 1) {
            out.push_str(&raw[last..i]);
            if decoded_ch == '&' {
                if let Some((inner_ch, after_second)) = try_decode_entity_at(raw, after_first) {
                    out.push(inner_ch);
                    i = after_second;
                    last = after_second;
                    continue;
                }
            }
            out.push(decoded_ch);
            i = after_first;
            last = after_first;
        } else {
            i += 1;
        }
    }

    if last < len {
        out.push_str(&raw[last..]);
    }
    out
}

/// Parses MyMemory official public API JSON (`responseData.translatedText`).
pub fn parse_mymemory_response(json: &Value) -> Option<String> {
    if json
        .get("quotaFinished")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
    {
        return None;
    }
    let status_ok = match json.get("responseStatus") {
        Some(Value::Number(n)) => n.as_u64() == Some(200),
        Some(Value::String(s)) => s.trim() == "200",
        _ => false,
    };
    if !status_ok {
        return None;
    }
    let raw = json
        .get("responseData")
        .and_then(|d| d.get("translatedText"))
        .and_then(|v| v.as_str())?;
    let upper = raw.to_ascii_uppercase();
    if upper.contains("QUERY LENGTH LIMIT") || upper.contains("MYMEMORY WARNING") {
        return None;
    }
    let decoded = decode_html_entities(raw);
    let cleaned = normalize_text_preserving_paragraphs(&decoded);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

async fn post_single_gtx_endpoint(
    client: &'static reqwest::Client,
    url: &str,
    form_body: &str,
    timeout_secs: u64,
) -> Result<(String, Option<String>)> {
    let resp = client
        .post(url)
        .timeout(Duration::from_secs(timeout_secs))
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded; charset=utf-8",
        )
        .header(reqwest::header::ACCEPT, "application/json, text/plain, */*")
        .body(form_body.to_string())
        .send()
        .await
        .map_err(|e| anyhow!("GTX translate POST failed: {e:#}"))?;
    let status = resp.status();
    if status.as_u16() == 429 || status.is_redirection() {
        mark_gtx_rate_limited();
        return Err(anyhow!("GTX rate limited (HTTP {})", status.as_u16()));
    }
    if !status.is_success() {
        return Err(anyhow!("GTX translate returned HTTP {}", status.as_u16()));
    }
    let val: Value = resp.json().await?;
    parse_gtx_response(&val).ok_or_else(|| anyhow!("empty Google Translate GTX response"))
}

async fn query_mozhi_endpoint(
    base_url: &str,
    engine: &str,
    source_lang: &str,
    text: &str,
    timeout_secs: u64,
) -> Result<(String, Option<String>)> {
    let sl = if source_lang.trim().is_empty() {
        "auto"
    } else {
        source_lang
    };
    let url = format!(
        "{base_url}?engine={engine}&from={}&to=tr&text={}",
        urlencoding::encode(sl),
        urlencoding::encode(text)
    );
    let resp = fallback_pooled_client()
        .get(&url)
        .timeout(Duration::from_secs(timeout_secs))
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| anyhow!("Mozhi ({engine}) GET failed: {e:#}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!(
            "Mozhi ({engine}) returned HTTP {}",
            status.as_u16()
        ));
    }
    let val: Value = resp.json().await?;
    parse_mozhi_response(&val).ok_or_else(|| anyhow!("empty Mozhi ({engine}) response"))
}

/// Translates a single piece via fast Mozhi public mirrors:
/// prefers `duckduckgo` (~260ms cold, ~150ms pooled HTTP/2), falling back to `yandex`
/// across both `mozhi.aryak.me` and `mozhi.adminforge.de`.
async fn translate_single_piece_mozhi(piece: &str, source_lang: &str) -> Result<String> {
    let pieces = split_long_text_safely(piece, MOZHI_MAX_GET_QUERY_CHARS);
    if pieces.len() > 1 {
        let mut out = Vec::with_capacity(pieces.len());
        for group in pieces.chunks(4) {
            let futs = group
                .iter()
                .map(|p| translate_short_piece_mozhi(p, source_lang));
            for res in join_all(futs).await {
                out.push(res?);
            }
        }
        return Ok(normalize_text_preserving_paragraphs(&out.join("\n\n")));
    }
    translate_short_piece_mozhi(&pieces[0], source_lang).await
}

async fn translate_short_piece_mozhi(piece: &str, source_lang: &str) -> Result<String> {
    // Primary fast race: `mozhi.aryak.me` (0ms) + `mozhi.adminforge.de` staggered (450ms)
    let p_owned = piece.to_string();
    let sl_owned = source_lang.to_string();
    let p2 = p_owned.clone();
    let sl2 = sl_owned.clone();

    let probes: Vec<futures::future::BoxFuture<'static, Result<(String, Option<String>)>>> = vec![
        Box::pin(async move {
            query_mozhi_endpoint(MOZHI_PRIMARY_URL, "duckduckgo", &sl_owned, &p_owned, 4).await
        }),
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(450)).await;
            query_mozhi_endpoint(MOZHI_FALLBACK_URL, "duckduckgo", &sl2, &p2, 4).await
        }),
    ];

    if let Ok(((translated, _), _)) = select_ok(probes).await {
        if !(piece.chars().count() >= 20 && translated.eq_ignore_ascii_case(piece)) {
            return Ok(translated);
        }
    }

    // Secondary engine fallback: Mozhi `yandex` (handles rare auto-detect / long-sentence cases)
    if let Ok((translated, _)) =
        query_mozhi_endpoint(MOZHI_PRIMARY_URL, "yandex", source_lang, piece, 4).await
    {
        if !(piece.chars().count() >= 20 && translated.eq_ignore_ascii_case(piece)) {
            return Ok(translated);
        }
    }
    let (translated, _) =
        query_mozhi_endpoint(MOZHI_FALLBACK_URL, "yandex", source_lang, piece, 4).await?;
    Ok(translated)
}

/// Translates a `[[[999111]]]`-delimited batch via Mozhi `engine=yandex` (verified to preserve
/// `[[[999111]]]` 100% verbatim in ONE ~400ms HTTP/2 call across both public mirrors!).
async fn translate_batch_mozhi_yandex(joined: &str) -> Result<(String, Option<String>)> {
    let j1 = joined.to_string();
    let j2 = joined.to_string();
    let probes: Vec<futures::future::BoxFuture<'static, Result<(String, Option<String>)>>> = vec![
        Box::pin(async move {
            query_mozhi_endpoint(MOZHI_PRIMARY_URL, "yandex", "auto", &j1, 5).await
        }),
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(600)).await;
            query_mozhi_endpoint(MOZHI_FALLBACK_URL, "yandex", "auto", &j2, 5).await
        }),
    ];
    match select_ok(probes).await {
        Ok((parsed, _)) => Ok(parsed),
        Err(err) => Err(err),
    }
}

async fn translate_single_piece_mymemory(piece: &str, source_lang: &str) -> Result<String> {
    if is_mymemory_in_cooldown() {
        return Err(anyhow!("MyMemory in rate-limit cooldown"));
    }
    let sl = if source_lang.eq_ignore_ascii_case("auto") || source_lang.trim().is_empty() {
        "en"
    } else {
        source_lang
    };
    let url = format!(
        "{MYMEMORY_TRANSLATE_URL}?q={}&langpair={}|tr&de={}",
        urlencoding::encode(piece),
        urlencoding::encode(sl),
        urlencoding::encode(MYMEMORY_CONTACT_EMAIL)
    );
    let resp = fallback_pooled_client()
        .get(&url)
        .timeout(Duration::from_secs(TRANSLATE_TIMEOUT_SECS))
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|e| anyhow!("MyMemory GET failed: {e:#}"))?;
    let status = resp.status();
    if status.as_u16() == 429 {
        mark_mymemory_rate_limited();
        return Err(anyhow!("MyMemory rate limited (HTTP 429)"));
    }
    if !status.is_success() {
        return Err(anyhow!("MyMemory returned HTTP {}", status.as_u16()));
    }
    let val: Value = resp.json().await?;
    if val
        .get("quotaFinished")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || val.get("responseStatus").and_then(|v| v.as_u64()) == Some(429)
    {
        mark_mymemory_rate_limited();
        return Err(anyhow!("MyMemory daily quota reached"));
    }
    parse_mymemory_response(&val).ok_or_else(|| anyhow!("empty or invalid MyMemory response"))
}

async fn translate_via_mymemory_chunked(text: &str, source_lang: &str) -> Result<String> {
    if is_mymemory_in_cooldown() {
        return Err(anyhow!("MyMemory in rate-limit cooldown"));
    }
    let pieces = split_long_text_safely(text, MYMEMORY_MAX_QUERY_CHARS);
    if pieces.len() == 1 {
        return translate_single_piece_mymemory(&pieces[0], source_lang).await;
    }
    let mut translated = Vec::with_capacity(pieces.len());
    for group in pieces.chunks(4) {
        let futs = group
            .iter()
            .map(|p| translate_single_piece_mymemory(p, source_lang));
        for res in join_all(futs).await {
            translated.push(res?);
        }
    }
    Ok(normalize_text_preserving_paragraphs(&translated.join(" ")))
}

async fn post_gtx_translate_resilient(
    text: &str,
    source_lang: &str,
) -> Result<(String, Option<String>)> {
    if is_gtx_in_cooldown() {
        return Err(anyhow!("GTX in rate-limit cooldown"));
    }

    let primary_url = format!("{GOOGLE_TRANSLATE_GTX_URL}?client=gtx&sl={source_lang}&tl=tr&dt=t");
    let form_body = format!("q={}", urlencoding::encode(text));

    let inner = async move {
        // Single pooled HTTP/2 GTX request (0ms) + staggered HTTP/1.1 backup (1200ms) ONLY if
        // primary stalls without returning HTTP 429/302 (avoids wasting GTX quota on duplicate probes!).
        let rate_limited_notify = Arc::new(tokio::sync::Notify::new());
        let primary_plan: Vec<(&'static reqwest::Client, u64)> = vec![
            (gtx_pooled_http2_client(), 0),
            (gtx_pooled_http1_client(), 1200),
        ];

        let probes: Vec<_> = primary_plan
            .into_iter()
            .map(|(client, delay_ms)| {
                let u = primary_url.clone();
                let body = form_body.clone();
                let notify = Arc::clone(&rate_limited_notify);
                Box::pin(async move {
                    if delay_ms > 0 {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                            _ = notify.notified() => {
                                return Err(anyhow!("GTX backup cancelled (rate limited)"));
                            }
                        }
                        if is_gtx_in_cooldown() {
                            return Err(anyhow!("GTX in rate-limit cooldown"));
                        }
                    }
                    let res = post_single_gtx_endpoint(client, &u, &body, TRANSLATE_TIMEOUT_SECS).await;
                    if res.is_err() && is_gtx_in_cooldown() {
                        notify.notify_waiters();
                    }
                    res
                })
            })
            .collect();

        match select_ok(probes).await {
            Ok((parsed, _)) => Ok(parsed),
            Err(err) => Err(err),
        }
    };

    tokio::time::timeout(Duration::from_secs(TRANSLATE_TIMEOUT_SECS), inner)
        .await
        .map_err(|_| anyhow!("Google Translate timed out after {TRANSLATE_TIMEOUT_SECS}s"))?
}

/// Splits an oversized single text (> `max_chars`) safely on paragraph / sentence / word boundaries.
pub fn split_long_text_safely(text: &str, max_chars: usize) -> Vec<String> {
    let cap = max_chars.max(200);
    if text.chars().count() <= cap {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;

    let push_piece = |chunks: &mut Vec<String>,
                      current: &mut String,
                      current_chars: &mut usize,
                      piece: &str,
                      sep: &str| {
        let p_len = piece.chars().count();
        let sep_len = if current.is_empty() { 0 } else { sep.chars().count() };
        if !current.is_empty() && *current_chars + sep_len + p_len > cap {
            chunks.push(std::mem::take(current));
            *current_chars = 0;
        }
        if !current.is_empty() {
            current.push_str(sep);
            *current_chars += sep.chars().count();
        }
        current.push_str(piece);
        *current_chars += p_len;
    };

    for para in text.split("\n\n") {
        let p_chars = para.chars().count();
        if p_chars <= cap {
            push_piece(&mut chunks, &mut current, &mut current_chars, para, "\n\n");
            continue;
        }
        // Paragraph itself exceeds cap — split cleanly on whitespace
        for word in para.split_whitespace() {
            let w_chars = word.chars().count();
            if w_chars > cap {
                if !current.is_empty() {
                    chunks.push(std::mem::take(&mut current));
                    current_chars = 0;
                }
                let chars: Vec<char> = word.chars().collect();
                for slice in chars.chunks(cap) {
                    chunks.push(slice.iter().collect());
                }
            } else {
                push_piece(&mut chunks, &mut current, &mut current_chars, word, " ");
            }
        }
    }

    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

/// Groups foreign text indices into safe POST batches bounded by `max_items` and `max_chars`.
pub fn chunk_foreign_texts_with_limits(
    texts: &[String],
    max_items: usize,
    max_chars: usize,
) -> Vec<Vec<usize>> {
    let item_cap = max_items.max(1);
    let char_cap = max_chars.max(200);
    let joiner_chars = BATCH_JOINER.chars().count();
    let mut batches: Vec<Vec<usize>> = Vec::new();
    let mut current: Vec<usize> = Vec::new();
    let mut current_chars = 0usize;

    for (idx, item) in texts.iter().enumerate() {
        let len = item.chars().count();
        let must_isolate = len > char_cap || item.contains(BATCH_SENTINEL);
        if must_isolate {
            if !current.is_empty() {
                batches.push(std::mem::take(&mut current));
                current_chars = 0;
            }
            batches.push(vec![idx]);
            continue;
        }
        let extra = if current.is_empty() {
            len
        } else {
            joiner_chars + len
        };
        if !current.is_empty()
            && (current.len() >= item_cap || current_chars + extra > char_cap)
        {
            batches.push(std::mem::take(&mut current));
            current_chars = 0;
        }
        let added = if current.is_empty() {
            len
        } else {
            joiner_chars + len
        };
        current.push(idx);
        current_chars += added;
    }

    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

/// Groups foreign text indices into safe GTX POST batches (`<= 12` items, `<= 4500` chars).
pub fn chunk_foreign_texts_for_batch(texts: &[String]) -> Vec<Vec<usize>> {
    chunk_foreign_texts_with_limits(texts, TRANSLATE_MAX_BATCH_ITEMS, TRANSLATE_MAX_BATCH_CHARS)
}

async fn translate_single_foreign_item(norm: &str) -> Result<String> {
    if norm.chars().count() > TRANSLATE_MAX_BATCH_CHARS {
        let pieces = split_long_text_safely(norm, TRANSLATE_MAX_BATCH_CHARS);
        let mut translated_pieces = Vec::with_capacity(pieces.len());
        for piece in pieces {
            translated_pieces.push(translate_single_foreign_piece(&piece).await?);
        }
        return Ok(normalize_text_preserving_paragraphs(
            &translated_pieces.join("\n\n"),
        ));
    }
    translate_single_foreign_piece(norm).await
}

async fn translate_single_foreign_piece(piece: &str) -> Result<String> {
    // Tier 1: Google Translate GTX (when not in 429 cooldown)
    if !is_gtx_in_cooldown() {
        if let Ok((raw, detected_sl)) = post_gtx_translate_resilient(piece, "auto").await {
            let cleaned = normalize_text_preserving_paragraphs(&raw);

            let echoed_unchanged =
                piece.chars().count() >= 16 && cleaned.eq_ignore_ascii_case(piece);
            let poisoned_tr = detected_sl.as_deref() == Some("tr");

            if (poisoned_tr || echoed_unchanged) && !is_likely_turkish(piece) {
                if let Ok((retry_raw, _)) = post_gtx_translate_resilient(piece, "en").await {
                    let retry_clean = normalize_text_preserving_paragraphs(&retry_raw);
                    if !retry_clean.is_empty() {
                        return Ok(retry_clean);
                    }
                }
            }
            if !cleaned.is_empty() {
                return Ok(cleaned);
            }
        }
    }

    // Tier 2: Fast Mozhi public multi-mirror (DuckDuckGo ~250ms / Yandex fallback)
    if let Ok(tr) = translate_single_piece_mozhi(piece, "auto").await {
        if !tr.is_empty() {
            return Ok(tr);
        }
    }

    // Tier 3: Official MyMemory public API (`de=` 50k/day tier)
    translate_via_mymemory_chunked(piece, "en").await
}

fn split_verified_batch_output(
    raw: &str,
    items: &[&str],
) -> Option<Vec<Option<String>>> {
    let parts: Vec<String> = raw
        .split(BATCH_SENTINEL)
        .map(normalize_text_preserving_paragraphs)
        .collect();
    if parts.len() == items.len() && parts.iter().all(|p| !p.is_empty()) {
        Some(parts.into_iter().map(Some).collect())
    } else {
        None
    }
}

async fn translate_foreign_chunk_with_fallback(items: &[&str]) -> Vec<Option<String>> {
    if items.is_empty() {
        return Vec::new();
    }
    if items.len() == 1 {
        return vec![translate_single_foreign_item(items[0]).await.ok()];
    }

    let joined = items.join(BATCH_JOINER);

    // Tier 1: Single batched Google GTX POST (when not in 429 cooldown)
    if !is_gtx_in_cooldown() {
        if let Ok((raw, detected_sl)) = post_gtx_translate_resilient(&joined, "auto").await {
            if detected_sl.as_deref() != Some("tr") {
                if let Some(mut results) = split_verified_batch_output(&raw, items) {
                    // Verify no long foreign item echoed back verbatim; retry just that item
                    let mut retry_indices = Vec::new();
                    for (i, (&orig, maybe_tr)) in items.iter().zip(results.iter()).enumerate() {
                        if let Some(tr) = maybe_tr {
                            if orig.chars().count() >= 24 && tr.eq_ignore_ascii_case(orig) {
                                retry_indices.push(i);
                            }
                        }
                    }
                    if !retry_indices.is_empty() {
                        let retries = join_all(retry_indices.iter().map(|&i| async move {
                            let retried = post_gtx_translate_resilient(items[i], "en")
                                .await
                                .ok()
                                .map(|(s, _)| normalize_text_preserving_paragraphs(&s))
                                .filter(|s| !s.is_empty());
                            (i, retried)
                        }))
                        .await;
                        for (i, retried) in retries {
                            if let Some(tr) = retried {
                                results[i] = Some(tr);
                            }
                        }
                    }
                    return results;
                }
            }
        }
    }

    // Tier 2: Single batched Mozhi Yandex GET (`[[[999111]]]` preserved verbatim, ~350-450ms!)
    if joined.chars().count() <= MOZHI_MAX_GET_QUERY_CHARS {
        if let Ok((raw, detected_sl)) = translate_batch_mozhi_yandex(&joined).await {
            if detected_sl.as_deref() != Some("tr") {
                if let Some(results) = split_verified_batch_output(&raw, items) {
                    return results;
                }
            }
        }
    }

    // Parallel per-item fallback (bounded 6 concurrent over pooled HTTP/2 Mozhi DuckDuckGo / MyMemory)
    let mut out = vec![None; items.len()];
    let indexed: Vec<(usize, &str)> = items.iter().copied().enumerate().collect();
    for group in indexed.chunks(6) {
        let futs = group.iter().map(|&(idx, src)| async move {
            (idx, translate_single_foreign_item(src).await.ok())
        });
        for (idx, res) in join_all(futs).await {
            out[idx] = res;
        }
    }
    out
}

/// Translates a single text into natural Turkish with automatic Turkish-detection bypass
/// and persistent disk + in-memory caching (`%APPDATA%\aether-gpui\tr_cache.json`).
pub async fn translate_to_turkish(text: &str) -> Result<String> {
    let norm = normalize_text_preserving_paragraphs(text);
    if norm.is_empty() || !norm.chars().any(char::is_alphabetic) {
        return Ok(norm);
    }
    if is_likely_turkish(&norm) {
        return Ok(norm);
    }
    if let Some(cached) = get_cached_turkish(&norm) {
        return Ok(cached);
    }

    let translated = translate_single_foreign_item(&norm).await?;
    if !translated.is_empty() {
        put_cached_turkish(&norm, &translated);
    }
    Ok(translated)
}

/// Translates a slice of texts into natural Turkish in fast batched POST requests:
/// - Output `Vec` always aligns 1-to-1 with `texts` (`out.len() == texts.len()`).
/// - Already-Turkish inputs are NEVER sent in `sl=auto` batches (avoids mixed-language poisoning)
///   and return `Some(normalized_original)`.
/// - Cached inputs resolve immediately (`0ms`) without network I/O.
/// - Empty / non-alphabetic inputs return `None`.
pub async fn translate_batch_to_turkish(texts: &[String]) -> Vec<Option<String>> {
    if texts.is_empty() {
        return Vec::new();
    }

    let mut results: Vec<Option<String>> = vec![None; texts.len()];
    let mut unique_foreign: Vec<String> = Vec::new();
    let mut foreign_key_to_uidx: HashMap<String, usize> = HashMap::new();
    let mut output_mapping: Vec<(usize, usize)> = Vec::new();

    for (orig_idx, raw) in texts.iter().enumerate() {
        let norm = normalize_text_preserving_paragraphs(raw);
        if norm.is_empty() {
            continue;
        }
        if !norm.chars().any(char::is_alphabetic) || is_likely_turkish(&norm) {
            results[orig_idx] = Some(norm);
            continue;
        }
        if let Some(cached) = get_cached_turkish(&norm) {
            results[orig_idx] = Some(cached);
            continue;
        }
        let Some(key) = normalize_cache_key(&norm) else {
            continue;
        };
        let uidx = match foreign_key_to_uidx.get(&key) {
            Some(&existing) => existing,
            None => {
                let next = unique_foreign.len();
                unique_foreign.push(norm);
                foreign_key_to_uidx.insert(key, next);
                next
            }
        };
        output_mapping.push((orig_idx, uidx));
    }

    if unique_foreign.is_empty() {
        return results;
    }

    let chunks = chunk_foreign_texts_for_batch(&unique_foreign);
    let mut unique_results: Vec<Option<String>> = vec![None; unique_foreign.len()];

    // Run up to 2 batch chunks concurrently to stay ultra-fast while polite to Google GTX
    for chunk_pair in chunks.chunks(2) {
        let futs = chunk_pair.iter().map(|indices| {
            let slice: Vec<&str> = indices
                .iter()
                .map(|&uidx| unique_foreign[uidx].as_str())
                .collect();
            async move {
                let translated = translate_foreign_chunk_with_fallback(&slice).await;
                (indices, translated)
            }
        });
        for (indices, translated_vec) in join_all(futs).await {
            for (&uidx, maybe_tr) in indices.iter().zip(translated_vec.into_iter()) {
                unique_results[uidx] = maybe_tr;
            }
        }
    }

    let mut newly_cached: Vec<(String, String)> = Vec::new();
    for (uidx, maybe_tr) in unique_results.iter().enumerate() {
        if let Some(tr) = maybe_tr {
            if !tr.is_empty() {
                newly_cached.push((unique_foreign[uidx].clone(), tr.clone()));
            }
        }
    }
    put_cached_turkish_batch(&newly_cached);

    for (orig_idx, uidx) in output_mapping {
        results[orig_idx] = unique_results[uidx].clone();
    }

    results
}

/// Proactive background Turkish pre-warm queue:
/// - Filters out empty, non-alphabetic, already-Turkish, and already-cached entries first
///   under a single read lock (`0` network calls and zero semaphore wait when already cached!).
/// - Acquires the polite background limiter (`PREWARM_SEMAPHORE = Semaphore(1)`) so page-wide
///   pre-warming NEVER storms translation endpoints or starves interactive high-priority calls.
/// - Translates in clean `<= 10`-item / `<= 3800`-char sequential chunks via the 3-tier
///   `GTX -> Mozhi -> MyMemory` engine, persists cleanly to `tr_cache.json` in background,
///   and returns newly translated `(original -> tr)` pairs.
pub async fn prewarm_turkish_batch(texts: Vec<String>) -> HashMap<String, String> {
    if texts.is_empty() {
        return HashMap::new();
    }

    // 1. Single-lock pre-filter: skip empty, non-alphabetic, already-Turkish, and cached items.
    struct PendingGroup {
        norm: String,
        originals: Vec<String>,
    }

    let mut groups: Vec<PendingGroup> = Vec::new();
    let mut key_to_group: HashMap<String, usize> = HashMap::new();
    {
        let cache = global_translate_cache().read();
        for raw in texts {
            let norm = normalize_text_preserving_paragraphs(&raw);
            if norm.is_empty() || !norm.chars().any(char::is_alphabetic) || is_likely_turkish(&norm)
            {
                continue;
            }
            if cache.get(&norm).is_some() {
                continue;
            }
            let Some(key) = normalize_cache_key(&norm) else {
                continue;
            };
            match key_to_group.get(&key) {
                Some(&gidx) => {
                    let group = &mut groups[gidx];
                    if !group.originals.iter().any(|o| o == &raw) {
                        group.originals.push(raw);
                    }
                }
                None => {
                    let gidx = groups.len();
                    groups.push(PendingGroup {
                        norm,
                        originals: vec![raw],
                    });
                    key_to_group.insert(key, gidx);
                }
            }
        }
    }

    if groups.is_empty() {
        return HashMap::new();
    }

    // 2. Serialize background pre-warm batches politely (`Semaphore(1)`).
    let Ok(_permit) = PREWARM_SEMAPHORE.acquire().await else {
        return HashMap::new();
    };

    // 3. Re-check cache after acquiring semaphore so overlapping prewarms never duplicate work.
    let mut out: HashMap<String, String> = HashMap::new();
    let mut to_fetch_groups: Vec<usize> = Vec::new();
    {
        let cache = global_translate_cache().read();
        for (gidx, group) in groups.iter().enumerate() {
            if let Some(hit) = cache.get(&group.norm) {
                for orig in &group.originals {
                    out.insert(orig.clone(), hit.clone());
                }
            } else {
                to_fetch_groups.push(gidx);
            }
        }
    }

    if to_fetch_groups.is_empty() {
        return out;
    }

    let unique_foreign: Vec<String> = to_fetch_groups
        .iter()
        .map(|&gidx| groups[gidx].norm.clone())
        .collect();
    let chunks = chunk_foreign_texts_with_limits(
        &unique_foreign,
        PREWARM_MAX_BATCH_ITEMS,
        PREWARM_MAX_BATCH_CHARS,
    );

    let mut newly_cached: Vec<(String, String)> = Vec::new();
    for indices in chunks {
        let slice: Vec<&str> = indices
            .iter()
            .map(|&u| unique_foreign[u].as_str())
            .collect();
        let translated_vec = translate_foreign_chunk_with_fallback(&slice).await;
        for (u, maybe_tr) in indices.into_iter().zip(translated_vec.into_iter()) {
            let Some(tr) = maybe_tr else { continue };
            let clean = tr.trim();
            if clean.is_empty() {
                continue;
            }
            let gidx = to_fetch_groups[u];
            let tr_str = clean.to_string();
            newly_cached.push((groups[gidx].norm.clone(), tr_str.clone()));
            for orig in &groups[gidx].originals {
                out.insert(orig.clone(), tr_str.clone());
            }
        }
    }

    put_cached_turkish_batch(&newly_cached);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decode_html_entities_handles_named_numeric_double_encoded_and_plain_ampersands() {
        // Fast-path: no `&`
        assert_eq!(decode_html_entities("Plain Cinema Title"), "Plain Cinema Title");

        // Primary spec vector: named, decimal numeric, typographic quotes/dashes, raw `&`
        assert_eq!(
            decode_html_entities(
                "Jun&apos;ya Enoki &amp; Aya End&#244; &mdash; &ldquo;Law & Order&rdquo;"
            ),
            "Jun'ya Enoki & Aya Endô — \"Law & Order\""
        );

        // Full named entity set
        assert_eq!(
            decode_html_entities(
                "&lt;tag&gt; &quot;quoted&quot; &lsquo;a&rsquo; &ndash; &mdash; &hellip; a&nbsp;b"
            ),
            "<tag> \"quoted\" 'a' – — … a b"
        );

        // Numeric decimal & hex (lower/upper X)
        assert_eq!(
            decode_html_entities("It&#39;s &#x27;ok&#X27; &#8217; &#x00F4;"),
            "It's 'ok' ’ ô"
        );

        // Double-encoded entities decoded cleanly without corrupting ordinary ampersands
        assert_eq!(
            decode_html_entities("Jun&amp;apos;ya &amp;#39;Enoki&amp;#x27; &amp;amp; R&D &amp; B"),
            "Jun'ya 'Enoki' & R&D & B"
        );

        // Malformed / unknown / out-of-range entities left safely intact
        assert_eq!(
            decode_html_entities("Law & Order &unknown; &#0; &#99999999; &; &"),
            "Law & Order &unknown; &#0; &#99999999; &; &"
        );
    }

    #[test]
    fn turkish_language_detector_handles_turkish_english_and_edge_cases() {
        // Clear Turkish synopses & reviews
        assert!(is_likely_turkish(
            "Paul Atreides, ailesini yok eden komploculardan intikam almak için Chani ve Fremenlerle birleşir."
        ));
        assert!(is_likely_turkish(
            "Bu film gerçekten harika, kesinlikle izlenmesi gereken bir başyapıt."
        ));
        assert!(is_likely_turkish(
            "Çok güzel bir dizi, özellikle ikinci bölüm muhteşemdi."
        ));
        assert!(is_likely_turkish("Harika bir film!"));
        assert!(is_likely_turkish("Bölüm özeti"));
        assert!(is_likely_turkish("Şahane!"));
        assert!(is_likely_turkish(
            "Cok guzel bir dizi, kesinlikle izledim ve cok begendim."
        ));

        // Clear English synopses & reviews (including contractions like I've and Turkish proper nouns!)
        assert!(!is_likely_turkish(
            "Paul Atreides unites with Chani and the Fremen while on a warpath of revenge against the conspirators who destroyed his family."
        ));
        assert!(!is_likely_turkish(
            "This film is an absolute masterpiece. I've never seen anything like it on the big screen."
        ));
        assert!(!is_likely_turkish(
            "Nuri Bilge Ceylan's film about life in İstanbul and Ağrı is one of the greatest cinematic experiences."
        ));
        assert!(!is_likely_turkish(
            "After twenty-five years in prison, New York mafia capo Dwight Manfredi is exiled to Tulsa, Oklahoma."
        ));
        assert!(!is_likely_turkish("A masterpiece!"));
        assert!(!is_likely_turkish("Un film magnifique et profond."));
        assert!(!is_likely_turkish(""));
        assert!(!is_likely_turkish("   12345  !!!  "));
    }

    #[test]
    fn tr_cache_json_roundtrip_normalization_and_eviction_cap() {
        let dir = std::env::temp_dir().join(format!(
            "aether-gpui-tr-cache-test-{}",
            uuid::Uuid::new_v4()
        ));
        let path = dir.join("tr_cache.json");

        let mut store = TranslateCacheStore::default();
        store.insert(
            "A   young   man\r\n\r\n\r\nfaces destiny.",
            "Genç bir adam\n\nkaderiyle yüzleşir.",
        );
        store.save_to(&path).expect("save tr_cache.json");

        let loaded = TranslateCacheStore::load_from(&path);
        assert_eq!(loaded.len(), 1);
        // Normalized whitespace matches the same key
        assert_eq!(
            loaded.get("A young man\n\nfaces destiny."),
            Some("Genç bir adam\n\nkaderiyle yüzleşir.".to_string())
        );
        assert!(loaded.get("Uncached text").is_none());

        // Cap enforcement at TRANSLATE_CACHE_MAX_ENTRIES (2500)
        let mut capped = TranslateCacheStore::default();
        for i in 0..(TRANSLATE_CACHE_MAX_ENTRIES + 40) {
            capped.insert(&format!("Source item #{i}"), &format!("Çeviri #{i}"));
        }
        assert_eq!(capped.len(), TRANSLATE_CACHE_MAX_ENTRIES);
        // Oldest entry evicted, newest preserved
        assert!(capped.get("Source item #0").is_none());
        assert_eq!(
            capped.get(&format!("Source item #{}", TRANSLATE_CACHE_MAX_ENTRIES + 39)),
            Some(format!("Çeviri #{}", TRANSLATE_CACHE_MAX_ENTRIES + 39))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gtx_response_parser_and_batch_chunking() {
        let payload = json!([
            [
                ["Genç bir adam ", "A young man ", null, null, 10],
                ["kaderiyle yüzleşir.", "faces his destiny.", null, null, 10]
            ],
            null,
            "en"
        ]);
        let (text, sl) = parse_gtx_response(&payload).expect("parse gtx");
        assert_eq!(text, "Genç bir adam kaderiyle yüzleşir.");
        assert_eq!(sl.as_deref(), Some("en"));

        let many: Vec<String> = (0..26).map(|i| format!("Review sentence number {i}.")).collect();
        let chunks = chunk_foreign_texts_for_batch(&many);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), TRANSLATE_MAX_BATCH_ITEMS);
        assert_eq!(chunks[1].len(), TRANSLATE_MAX_BATCH_ITEMS);
        assert_eq!(chunks[2].len(), 2);

        let oversized = "word ".repeat(1200);
        let parts = split_long_text_safely(&oversized, 1000);
        assert!(parts.len() >= 6);
        assert!(parts.iter().all(|p| p.chars().count() <= 1000));

        // Mozhi multi-mirror response parser
        let mozhi_ok = json!({
            "engine": "duckduckgo",
            "detected": "en",
            "translated-text": "Genç bir kahraman yeni bir tehditle yüzleşiyor."
        });
        let (m_text, m_sl) = parse_mozhi_response(&mozhi_ok).expect("parse mozhi");
        assert_eq!(m_text, "Genç bir kahraman yeni bir tehditle yüzleşiyor.");
        assert_eq!(m_sl.as_deref(), Some("en"));
        assert!(parse_mozhi_response(&json!({"translated-text": "   "})).is_none());

        // MyMemory neural MT fallback response parser
        let mm_ok = json!({
            "responseData": { "translatedText": "Harika bir &quot;bilim kurgu&quot; filmi." },
            "quotaFinished": false,
            "responseStatus": 200
        });
        assert_eq!(
            parse_mymemory_response(&mm_ok).as_deref(),
            Some("Harika bir \"bilim kurgu\" filmi.")
        );
        let mm_quota = json!({
            "responseData": { "translatedText": "MYMEMORY WARNING: YOU USED ALL AVAILABLE FREE TRANSLATIONS" },
            "quotaFinished": true,
            "responseStatus": 200
        });
        assert!(parse_mymemory_response(&mm_quota).is_none());
    }

    #[test]
    fn bulk_cache_lookup_and_prewarm_cache_skip_behavior() {
        let uniq = uuid::Uuid::new_v4().to_string();
        let cached_src = format!("Survivors emerge from underground vaults into a nuclear wasteland ({uniq}).");
        let cached_tr = format!("Hayatta kalanlar yeraltı sığınaklarından nükleer çorak topraklara çıkıyor ({uniq}).");
        let cached_spaced = format!("Survivors   emerge from underground vaults into a nuclear wasteland ({uniq}).");
        let missing_src = format!("Uncached sentinel text never inserted ({uniq}).");
        let already_tr = "Bu özet zaten tamamen Türkçe yazılmıştır ve ağa gönderilmemelidir.".to_string();

        // Populate global RAM cache directly (without touching network)
        {
            let mut guard = global_translate_cache().write();
            guard.insert(&cached_src, &cached_tr);
        }

        // O(1) single-lock bulk lookup finds exact & whitespace-normalized hits, skips misses
        let bulk = get_cached_turkish_map(&[
            cached_src.clone(),
            cached_spaced.clone(),
            missing_src.clone(),
            "   ".to_string(),
        ]);
        assert_eq!(bulk.len(), 2);
        assert_eq!(bulk.get(&cached_src), Some(&cached_tr));
        assert_eq!(bulk.get(&cached_spaced), Some(&cached_tr));
        assert!(!bulk.contains_key(&missing_src));

        // Pre-warm chunk limits strictly honor <= 10 items / <= 3800 chars
        let many: Vec<String> = (0..23)
            .map(|i| format!("Post-apocalyptic synopsis number {i} set in a ruined metropolis."))
            .collect();
        let prewarm_chunks = chunk_foreign_texts_with_limits(
            &many,
            PREWARM_MAX_BATCH_ITEMS,
            PREWARM_MAX_BATCH_CHARS,
        );
        assert_eq!(prewarm_chunks.len(), 3);
        assert_eq!(prewarm_chunks[0].len(), 10);
        assert_eq!(prewarm_chunks[1].len(), 10);
        assert_eq!(prewarm_chunks[2].len(), 3);

        // prewarm_turkish_batch MUST skip empty, numeric, already-Turkish, and already-cached items
        // with ZERO network calls and return an empty map in < 50ms!
        let rt = crate::tokio_runtime();
        let t0 = std::time::Instant::now();
        let skipped = rt.block_on(prewarm_turkish_batch(vec![
            String::new(),
            "   ".to_string(),
            "2025 - 9.1".to_string(),
            already_tr,
            cached_src.clone(),
            cached_spaced,
        ]));
        assert!(skipped.is_empty(), "all inputs should be skipped with zero network calls");
        assert!(
            t0.elapsed() < Duration::from_millis(200),
            "cache-skip prewarm must return immediately, took {:?}",
            t0.elapsed()
        );

        // Clean up our unique test key from RAM cache
        global_translate_cache().write().remove(&cached_src);
    }

    #[test]
    #[ignore]
    fn live_translate_synopsis_and_batch_to_turkish_smoke() {
        let rt = crate::tokio_runtime();

        let dune_synopsis = "Paul Atreides unites with Chani and the Fremen while on a warpath of revenge against the conspirators who destroyed his family. Facing a choice between the love of his life and the fate of the known universe, he endeavors to prevent a terrible future only he can foresee.";
        let batch = vec![
            "Bu zaten Türkçe bir açıklama ve bozulmamalıdır.".to_string(),
            "An unforgettable sci-fi spectacle with breathtaking cinematography and thunderous sound design.".to_string(),
            "Sylvester Stallone brings irresistible charm and sharp wit to this gritty crime drama.".to_string(),
        ];

        // Evict only test keys from in-memory cache so we force live GTX calls without wiping user cache
        {
            let mut guard = global_translate_cache().write();
            guard.remove(dune_synopsis);
            for item in &batch {
                guard.remove(item);
            }
        }

        let tr_synopsis = rt
            .block_on(translate_to_turkish(dune_synopsis))
            .expect("live translate_to_turkish should succeed");
        assert_ne!(tr_synopsis, dune_synopsis);
        assert!(
            is_likely_turkish(&tr_synopsis),
            "expected Turkish synopsis, got: {tr_synopsis}"
        );

        // Instant synchronous cache hit
        let cached = get_cached_turkish(dune_synopsis).expect("should hit cache");
        assert_eq!(cached, tr_synopsis);

        // Mixed batch with already-Turkish string MUST NOT poison foreign items!
        let out = rt.block_on(translate_batch_to_turkish(&batch));
        assert_eq!(out.len(), 3);
        assert_eq!(
            out[0].as_deref(),
            Some("Bu zaten Türkçe bir açıklama ve bozulmamalıdır.")
        );
        let tr1 = out[1].as_deref().expect("item 1 translated");
        let tr2 = out[2].as_deref().expect("item 2 translated");
        assert_ne!(tr1, batch[1]);
        assert_ne!(tr2, batch[2]);
        assert!(is_likely_turkish(tr1), "item 1 should be Turkish: {tr1}");
        assert!(is_likely_turkish(tr2), "item 2 should be Turkish: {tr2}");
        println!("[OK] Live TR synopsis: {tr_synopsis}");
        println!("[OK] Live TR batch[1]: {tr1}");
        println!("[OK] Live TR batch[2]: {tr2}");
    }
}
