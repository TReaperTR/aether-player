//! True LLM-powered & Free Neural/Cloud Subtitle Translation Engine for AetherPlayer GPUI.
//!
//! Supports 8 user-selectable translation backends (all free options require zero API keys):
//! - `Auto` (optional API key / env var -> built-in free local AI -> Ollama / LM Studio -> FreeCloud Reverso)
//! - `FreeCloud` (100% free, zero-download, zero-API-key Reverso Neural Context API)
//! - `GoogleTranslate` (opt-in 100% free, zero-download, zero-API-key GTX batch translation)
//! - `BuiltinLocal` (100% free, zero-API-key managed `llama.cpp` Vulkan + Hugging Face GGUF)
//! - `Ollama` (local free GPU/CPU models via `/api/chat` & `/api/tags`)
//! - `Gemini` (`generativelanguage.googleapis.com/v1beta/models/{model}:generateContent`)
//! - `Groq` (`api.groq.com/openai/v1/chat/completions`)
//! - `OpenRouter` (`openrouter.ai/api/v1/chat/completions`)
//! - `OpenAiCompatible` (OpenAI, DeepSeek, LM Studio, llama-server, custom gateways)
//!
//! Features:
//! - Context-aware cinema Turkish prompting with compact `id|text` cloud protocol (~45-50% fewer output tokens)
//! - Gemini zero-overhead `thinkingConfig` tuning with automatic HTTP 400 fallback for legacy/custom models
//! - Whole-episode exact-string deduplication with instant multi-timestamp fan-out
//! - Playback-cursor priority batch ordering (first subtitles at current scene in ~1s, ripple forward, then backfill)
//! - True bounded-concurrency parallel waves (`FuturesUnordered`) with adaptive 429 AIMD backoff
//! - Multi-stage compact/JSON/fallback line parser with 1-time targeted missing-ID retry
//! - Reverso Neural Context & Google GTX 1-to-1 cue alignment with recursive bisection fallback on line mismatch
//! - Cooperative cancellation via `Arc<AtomicBool>`
//! - Online subtitle fetcher (gzip/zip/UTF-8/UTF-16/Windows-1254/1252)
//! - Embedded MKV/MP4 English text subtitle extraction via FFmpeg (`CREATE_NO_WINDOW`)

use futures::stream::{FuturesUnordered, StreamExt};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

pub use crate::core::config::{
    AiSubtitleConfig, AiSubtitleProvider, AiSubtitleTone, LocalAiModelPreset,
};
use crate::core::config::app_data_dir;
use crate::core::local_ai::{
    ensure_builtin_local_ai_running, inspect_local_ai_status, touch_local_ai_activity,
    LocalAiInstallStatus, BUILTIN_LOCAL_AI_ENDPOINT,
};
use crate::core::subtitles::{
    cues_to_dual_vtt, cues_to_vtt, decode_subtitle_bytes, download_and_validate_subtitle_to_vtt,
    hash_subtitle_key, infer_subtitle_referer, is_fake_error_subtitle_url,
    looks_like_html_or_error_page, parse_subtitle_cues, shift_cues,
    unpack_subtitle_archive_bytes, write_file_atomic_win32, MAX_SUBTITLE_RAW_BYTES, SubtitleCue,
};

pub const FAST_START_BATCH_SIZE: usize = 15;
pub const MULTILINE_SENTINEL: &str = " \u{23CE} ";
const MULTILINE_SENTINEL_CHAR: char = '\u{23CE}';
pub const BUILTIN_LOCAL_FIRST_BATCH_SIZE: usize = 8;
pub const BUILTIN_LOCAL_STEADY_BATCH_SIZE: usize = 14;
pub const BUILTIN_LOCAL_TEMPERATURE: f64 = 0.25;
pub const FREE_CLOUD_REVERSO_URL: &str = "https://api.reverso.net/translate/v1/translation";
pub const FREE_CLOUD_MODEL_ID: &str = "reverso-neural-context";
pub const FREE_CLOUD_FIRST_BATCH_SIZE: usize = 12;
pub const FREE_CLOUD_STEADY_BATCH_SIZE: usize = 24;
pub const GOOGLE_TRANSLATE_GTX_URL: &str = "https://translate.googleapis.com/translate_a/single";
pub const GOOGLE_TRANSLATE_MODEL_ID: &str = "google-gtx";
pub const GOOGLE_TRANSLATE_FIRST_BATCH_SIZE: usize = 15;
pub const GOOGLE_TRANSLATE_STEADY_BATCH_SIZE: usize = 35;
const FREE_CLOUD_DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/134.0.0.0 Safari/537.36";
const FFMPEG_TIMEOUT_SECS: u64 = 30;
const FFMPEG_WINDOW_TIMEOUT_SECS: u64 = 15;
pub const AI_CACHE_MAX_FILES: usize = 200;
pub const AI_CACHE_MAX_BYTES: u64 = 64 * 1024 * 1024;
const AI_SUBTITLE_USER_AGENT: &str = concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"));

/// Process-wide pooled HTTP client for AI subtitle translation, Ollama model discovery,
/// provider health checks, and online subtitle downloads.
///
/// Shares TCP keep-alive connections and TLS sessions across parallel waves and user actions
/// instead of constructing an unpooled `reqwest::Client::new()` per request.
pub fn ai_subtitle_pooled_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .tcp_nodelay(true)
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(90))
            .connect_timeout(Duration::from_secs(10))
            .user_agent(AI_SUBTITLE_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

// ============================================================================
// TYPED ERRORS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AiSubtitleError {
    NotConfigured(String),
    Cancelled,
    HttpStatus { status: u16, message: String },
    Network(String),
    Parse(String),
    FfmpegUnavailable(String),
    EmptySubtitles,
}

impl AiSubtitleError {
    pub fn is_not_configured(&self) -> bool {
        matches!(self, Self::NotConfigured(_))
    }

    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Cancelled)
    }

    pub fn user_message_tr(&self) -> String {
        match self {
            Self::NotConfigured(msg) => {
                let clean = msg.trim();
                if clean.is_empty() {
                    "AI motoru yapılandırılmadı. API anahtarı gerekmeden Ayarlar veya Altyazı Stüdyosu'ndan \"Ücretsiz Yerel AI'ı Kur (Tek Tık)\" butonuna tıklayın (veya isterseniz Ollama / Gemini / Groq anahtarı ekleyin).".to_string()
                } else {
                    clean.to_string()
                }
            }
            Self::Cancelled => "AI altyazı çevirisi iptal edildi.".to_string(),
            Self::HttpStatus { status: 401 | 403, message } => {
                if message.trim().is_empty() {
                    "API anahtarı geçersiz veya yetkisiz. Ayarlar'dan anahtarınızı kontrol edin."
                        .to_string()
                } else {
                    format!(
                        "API anahtarı geçersiz veya yetkisiz: {}",
                        truncate_err(message, 160)
                    )
                }
            }
            Self::HttpStatus { status: 429, message } => {
                if message.trim().is_empty() {
                    "AI hız limitine ulaşıldı (HTTP 429). Kısa süre bekleyin veya başka bir model seçin."
                        .to_string()
                } else {
                    format!(
                        "AI hız limitine ulaşıldı (HTTP 429): {}",
                        truncate_err(message, 160)
                    )
                }
            }
            Self::HttpStatus { status, message } => {
                if message.trim().is_empty() {
                    format!("AI sunucusu HTTP {status} hatası döndürdü.")
                } else {
                    format!(
                        "AI sunucusu HTTP {status} hatası döndürdü: {}",
                        truncate_err(message, 180)
                    )
                }
            }
            Self::Network(msg) => {
                format!("AI sunucusuna bağlanılamadı: {}", truncate_err(msg, 180))
            }
            Self::Parse(msg) => {
                format!("AI yanıtı ayrıştırılamadı: {}", truncate_err(msg, 180))
            }
            Self::FfmpegUnavailable(msg) => {
                format!("Gömülü altyazı çıkarılamadı: {}", truncate_err(msg, 180))
            }
            Self::EmptySubtitles => "Çevrilecek geçerli altyazı satırı bulunamadı.".to_string(),
        }
    }
}

impl fmt::Display for AiSubtitleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message_tr())
    }
}

impl std::error::Error for AiSubtitleError {}

fn truncate_err(s: &str, max_chars: usize) -> String {
    let compact: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = compact.chars().take(max_chars).collect();
    if compact.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

// ============================================================================
// PUBLIC MODELS
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAiBackend {
    pub provider: AiSubtitleProvider,
    pub base_url: String,
    pub api_key: Option<String>,
    pub model: String,
    pub provider_label: String,
}

impl ResolvedAiBackend {
    pub fn cache_tag(&self) -> String {
        format!(
            "{:?}|{}|{}",
            self.provider,
            self.base_url.trim().trim_end_matches('/'),
            self.model.trim()
        )
    }

    pub fn display_badge(&self) -> String {
        if self.model.trim().is_empty() {
            self.provider_label.clone()
        } else {
            format!("{} · {}", self.provider_label, self.model)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaSubtitleContext {
    pub title: String,
    pub media_type: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub extra_note: Option<String>,
}

impl MediaSubtitleContext {
    pub fn prompt_header(&self) -> String {
        let mut parts = Vec::new();
        let title = self.title.trim();
        if !title.is_empty() {
            parts.push(title.to_string());
        }
        if let (Some(s), Some(e)) = (self.season, self.episode) {
            if s > 0 && e > 0 {
                parts.push(format!("S{s:02}E{e:02}"));
            }
        }
        let mt = self.media_type.trim().to_ascii_lowercase();
        if mt == "series" {
            parts.push("Dizi".to_string());
        } else if mt == "movie" {
            parts.push("Film".to_string());
        } else if mt == "anime" {
            parts.push("Anime".to_string());
        }
        let mut header = parts.join(" · ");
        if let Some(note) = self.extra_note.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            if !header.is_empty() {
                header.push_str(" — ");
            }
            header.push_str(note);
        }
        header
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexedCue {
    pub id: usize,
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTranslationProgress {
    pub job_id: u64,
    pub translated_cues: usize,
    pub total_cues: usize,
    pub percent: u8,
    pub provider_label: String,
    pub model: String,
    pub vtt_path: PathBuf,
    pub dual_vtt_path: Option<PathBuf>,
    pub is_partial: bool,
    pub from_cache: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiHealthCheckResult {
    pub provider_label: String,
    pub model: String,
    pub latency_ms: u64,
    pub sample_translation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiTranslateHints {
    pub title: Option<String>,
    pub cast_names: Vec<String>,
    pub strip_sdh: bool,
}

impl Default for AiTranslateHints {
    fn default() -> Self {
        Self {
            title: None,
            cast_names: Vec::new(),
            strip_sdh: true,
        }
    }
}

/// Stable 64-bit FNV-1a hex hash of subtitle cue content (cue count, millisecond timestamps,
/// and trimmed text) — completely independent of volatile Debrid / CDN stream URLs.
pub fn hash_cues_content(cues: &[SubtitleCue]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
    };
    feed(&(cues.len() as u64).to_le_bytes());
    for cue in cues {
        let s_ms = if cue.start_sec.is_finite() && cue.start_sec > 0.0 {
            (cue.start_sec * 1000.0).round() as u64
        } else {
            0
        };
        let e_ms = if cue.end_sec.is_finite() && cue.end_sec > 0.0 {
            (cue.end_sec * 1000.0).round() as u64
        } else {
            0
        };
        feed(&s_ms.to_le_bytes());
        feed(&e_ms.to_le_bytes());
        feed(cue.text.trim().as_bytes());
        feed(&[0x1F]);
    }
    format!("{h:016x}")
}

/// Smart HI/SDH cleaner stripping `[music]`, `(sighs)`, musical-note spans (`\u{266A}`/`\u{266B}`), and ALL-CAPS
/// speaker prefixes (`MAN: `, `OLD WOMAN: `, `- GUARD 1: `) while preserving dialogue and
/// formatting tags cleanly. Returns empty string for pure-SDH cues so callers can skip
/// LLM tokens while keeping 1-to-1 cue index alignment intact (with empty-file fallback safety).
pub fn clean_sdh_text(text: &str) -> String {
    struct SdhRegexes {
        brackets: Regex,
        parens: Regex,
        music_span: Regex,
        speaker_prefix: Regex,
        empty_tags: Regex,
        multi_space: Regex,
    }
    static SDH_RE: OnceLock<SdhRegexes> = OnceLock::new();
    let re = SDH_RE.get_or_init(|| SdhRegexes {
        brackets: Regex::new(r"\[[^\]]{1,120}\]").unwrap(),
        parens: Regex::new(r"\([^)]{1,120}\)").unwrap(),
        music_span: Regex::new(r"[\u{266A}\u{266B}][^\u{266A}\u{266B}\n]*[\u{266A}\u{266B}]").unwrap(),
        speaker_prefix: Regex::new(r"^([A-Z][A-Z0-9 .'\-#]{1,28})\s*:\s*").unwrap(),
        empty_tags: Regex::new(r"(?i)<i>\s*</i>|<b>\s*</b>|<u>\s*</u>").unwrap(),
        multi_space: Regex::new(r"[ \t]{2,}").unwrap(),
    });

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let no_music = re.music_span.replace_all(&normalized, "");
    let no_notes = no_music.replace(['\u{266A}', '\u{266B}'], "");
    let no_brackets = re.brackets.replace_all(&no_notes, "");
    let no_parens = re.parens.replace_all(&no_brackets, "");
    let pre_clean = re.empty_tags.replace_all(&no_parens, "");

    let mut cleaned_lines: Vec<String> = Vec::new();
    for raw_line in pre_clean.lines() {
        let mut line = raw_line.trim().to_string();
        if line.is_empty() {
            continue;
        }

        // Preserve optional leading dialogue dash (`- ` / `— ` / `– `)
        let mut dash_prefix = "";
        for dp in ["- ", "— ", "– "] {
            if let Some(rest) = line.strip_prefix(dp) {
                dash_prefix = dp;
                line = rest.trim_start().to_string();
                break;
            }
        }
        // Preserve optional leading `<i>` / `<b>` opening tag while stripping speaker prefix
        let mut open_tag = "";
        for tag in ["<i>", "<I>", "<b>", "<B>"] {
            if let Some(rest) = line.strip_prefix(tag) {
                open_tag = tag;
                line = rest.trim_start().to_string();
                break;
            }
        }

        if let Some(caps) = re.speaker_prefix.captures(&line) {
            let label = &caps[1];
            let upper_count = label.chars().filter(|c| c.is_ascii_uppercase()).count();
            if upper_count >= 2 {
                let m = caps.get(0).unwrap();
                line = line[m.end()..].trim_start().to_string();
            }
        }

        let mut rebuilt = String::with_capacity(dash_prefix.len() + open_tag.len() + line.len());
        rebuilt.push_str(dash_prefix);
        rebuilt.push_str(open_tag);
        rebuilt.push_str(&line);

        let no_empty_tags = re.empty_tags.replace_all(&rebuilt, "");
        let collapsed = re.multi_space.replace_all(no_empty_tags.trim(), " ");
        let final_line = collapsed.trim();
        if final_line.is_empty()
            || matches!(
                final_line,
                "-" | "—" | "–" | "<i></i>" | "<b></b>" | "<i>" | "</i>" | "<b>" | "</b>"
            )
        {
            continue;
        }
        cleaned_lines.push(final_line.to_string());
    }

    cleaned_lines.join("\n")
}

/// Fast `< 1ms` pure-Rust glossary pre-pass extracting recurring mid-sentence capitalized proper
/// nouns (`freq >= 3`) from `cues` plus `title` and `cast_names`, capped at 18 concise terms.
pub fn extract_proper_noun_glossary(
    cues: &[SubtitleCue],
    title: Option<&str>,
    cast_names: &[String],
) -> Vec<String> {
    const MAX_GLOSSARY_TERMS: usize = 18;
    const STOPWORDS: &[&str] = &[
        "the", "and", "but", "for", "not", "you", "all", "can", "had", "her", "was", "one", "our",
        "out", "day", "get", "has", "him", "his", "how", "man", "new", "now", "old", "see", "two",
        "way", "who", "did", "its", "let", "put", "say", "she", "too", "use", "yes", "hey", "well",
        "okay", "yeah", "god", "lord", "sir", "ma'am", "mrs", "miss", "doctor", "captain",
        "general", "professor", "president", "please", "sorry", "thanks", "thank", "wait", "what",
        "where", "when", "why", "which", "that", "this", "there", "here", "then", "than", "just",
        "like", "know", "come", "look", "good", "great", "right", "never", "always", "maybe",
        "really", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
        "january", "february", "march", "april", "may", "june", "july", "august", "september",
        "october", "november", "december", "english", "french", "spanish", "german", "turkish",
        "american", "british", "christmas", "easter", "earth", "hell", "heaven", "chief", "boss",
        "mom", "dad", "mother", "father", "brother", "sister", "uncle", "aunt", "son", "honey",
        "baby", "dude", "pal", "mate",
    ];

    static RE_STRIP: OnceLock<Regex> = OnceLock::new();
    let re_strip =
        RE_STRIP.get_or_init(|| Regex::new(r"(?s)<[^>]+>|\[[^\]]*\]|\([^)]*\)").unwrap());

    let mut freq: HashMap<String, (usize, String)> = HashMap::new();

    for cue in cues {
        let clean = re_strip.replace_all(&cue.text, " ");
        for line in clean.lines() {
            let mut at_sentence_start = true;
            for raw_tok in line.split_whitespace() {
                if matches!(raw_tok, "-" | "—" | "–") {
                    at_sentence_start = true;
                    continue;
                }
                let trimmed_start =
                    raw_tok.trim_start_matches(['"', '\'', '“', '‘', '«', '-', '—', '–']);
                if raw_tok.starts_with('-') || raw_tok.starts_with('—') {
                    at_sentence_start = true;
                }
                let ends_sentence = trimmed_start.ends_with('.')
                    || trimmed_start.ends_with('!')
                    || trimmed_start.ends_with('?')
                    || trimmed_start.ends_with(':')
                    || trimmed_start.ends_with('…')
                    || trimmed_start.ends_with(".\"")
                    || trimmed_start.ends_with("!\"")
                    || trimmed_start.ends_with("?\"");

                let core = trimmed_start.trim_end_matches([
                    '.', ',', '!', '?', ';', ':', '"', '\'', '”', '’', '»', '…',
                ]);
                let base = core
                    .strip_suffix("'s")
                    .or_else(|| core.strip_suffix("’s"))
                    .unwrap_or(core);

                if !at_sentence_start {
                    let mut chars = base.chars();
                    if let Some(first) = chars.next() {
                        let char_len = 1 + chars.clone().count();
                        let has_lower = chars.clone().any(|c| c.is_lowercase());
                        let valid_chars = base
                            .chars()
                            .all(|c| c.is_alphabetic() || c == '\'' || c == '’' || c == '-');
                        if first.is_uppercase()
                            && has_lower
                            && valid_chars
                            && (3..=28).contains(&char_len)
                        {
                            let key = base.to_lowercase();
                            if !STOPWORDS.contains(&key.as_str()) {
                                freq.entry(key)
                                    .and_modify(|(cnt, _)| *cnt += 1)
                                    .or_insert_with(|| (1, base.to_string()));
                            }
                        }
                    }
                }

                at_sentence_start = ends_sentence;
            }
        }
    }

    let mut recurring: Vec<(usize, String)> = freq
        .into_values()
        .filter(|(cnt, _)| *cnt >= 3)
        .collect();
    recurring.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut out = Vec::with_capacity(MAX_GLOSSARY_TERMS);
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_unique = |term: &str| {
        if out.len() >= MAX_GLOSSARY_TERMS {
            return;
        }
        let clean = term.trim();
        let len = clean.chars().count();
        if !(2..=32).contains(&len) {
            return;
        }
        let low = clean.to_lowercase();
        if STOPWORDS.contains(&low.as_str()) {
            return;
        }
        if seen.insert(low) {
            out.push(clean.to_string());
        }
    };

    if let Some(t) = title {
        push_unique(t);
    }
    // Give recurring dialogue proper nouns priority (up to 12 slots) before filling remaining slots with cast names.
    for (_, term) in recurring.iter().take(12) {
        push_unique(term);
    }
    for name in cast_names {
        push_unique(name);
    }
    for (_, term) in recurring.iter().skip(12) {
        push_unique(term);
    }

    out
}

/// Returns `%APPDATA%\aether-gpui\ai-subs\` (created automatically) for persistent AI VTT caching.
pub fn ai_subtitle_cache_dir() -> PathBuf {
    let dir = app_data_dir().join("ai-subs");
    let _ = fs::create_dir_all(&dir);
    dir
}

// ============================================================================
// BACKEND DISCOVERY & RESOLUTION
// ============================================================================

fn is_localhost_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.starts_with("http://127.0.0.1")
        || low.starts_with("http://localhost")
        || low.starts_with("http://[::1]")
        || low.starts_with("https://127.0.0.1")
        || low.starts_with("https://localhost")
}

/// Picks the strongest installed Ollama model for cinema Turkish translation:
/// `qwen2.5` > `gemma4`/`gemma3` > `llama3` > first non-embedding model > first installed.
pub fn pick_best_ollama_model(models: &[String]) -> Option<String> {
    if models.is_empty() {
        return None;
    }
    let is_embedding = |m: &str| {
        let l = m.to_ascii_lowercase();
        l.contains("embed") || l.contains("minilm") || l.contains("bge-") || l.contains("rerank")
    };

    let priority_score = |m: &str| -> u32 {
        let l = m.to_ascii_lowercase();
        if is_embedding(&l) {
            return 1;
        }
        if l.contains("qwen2.5") || l.contains("qwen25") {
            if l.contains("14b") {
                100
            } else if l.contains("32b") || l.contains("72b") {
                98
            } else if l.contains("7b") {
                95
            } else {
                92
            }
        } else if l.contains("qwen3") {
            90
        } else if l.contains("gemma4") || l.contains("gemma-4") {
            85
        } else if l.contains("gemma3") || l.contains("gemma-3") {
            82
        } else if l.contains("llama3") || l.contains("llama-3") {
            75
        } else if l.contains("mistral") || l.contains("deepseek") || l.contains("phi") {
            60
        } else {
            40
        }
    };

    models
        .iter()
        .enumerate()
        .max_by(|(idx_a, a), (idx_b, b)| {
            priority_score(a)
                .cmp(&priority_score(b))
                .then_with(|| idx_b.cmp(idx_a))
        })
        .map(|(_, m)| m.clone())
}

async fn detect_ollama_models_timeout(
    http: &reqwest::Client,
    base_url: &str,
    timeout: Duration,
) -> Result<Vec<String>, AiSubtitleError> {
    let clean = base_url.trim().trim_end_matches('/');
    let endpoint = if clean.is_empty() {
        "http://127.0.0.1:11434/api/tags".to_string()
    } else {
        format!("{clean}/api/tags")
    };

    let resp = http
        .get(&endpoint)
        .timeout(timeout)
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: extract_error_message(&body),
        });
    }

    let json: Value = resp
        .json()
        .await
        .map_err(|e| AiSubtitleError::Parse(format!("Ollama /api/tags JSON hatası: {e}")))?;

    let mut models = Vec::new();
    let mut seen = HashSet::new();
    if let Some(arr) = json.get("models").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(name) = item
                .get("name")
                .or_else(|| item.get("model"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if seen.insert(name.to_string()) {
                    models.push(name.to_string());
                }
            }
        }
    }
    Ok(models)
}

/// Discovers installed local Ollama models via `GET {base_url}/api/tags`.
pub async fn detect_ollama_models(
    http: &reqwest::Client,
    base_url: &str,
) -> Result<Vec<String>, AiSubtitleError> {
    detect_ollama_models_timeout(http, base_url, Duration::from_secs(3)).await
}

async fn probe_openai_local_models(
    http: &reqwest::Client,
    base_url: &str,
    timeout: Duration,
) -> Option<String> {
    let clean = base_url.trim().trim_end_matches('/');
    let endpoint = if clean.ends_with("/v1") {
        format!("{clean}/models")
    } else {
        format!("{clean}/v1/models")
    };
    let resp = http.get(&endpoint).timeout(timeout).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let json: Value = resp.json().await.ok()?;
    let arr = json.get("data").and_then(|v| v.as_array())?;
    let mut candidates = Vec::new();
    for item in arr {
        if let Some(id) = item
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            candidates.push(id.to_string());
        }
    }
    pick_best_ollama_model(&candidates)
}

fn system_env_lookup(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn first_non_empty_env<'a, F>(names: &'a [&'a str], env_lookup: &F) -> Option<(&'a str, String)>
where
    F: Fn(&str) -> Option<String>,
{
    for &name in names {
        if let Some(val) = env_lookup(name).filter(|v| !v.trim().is_empty()) {
            return Some((name, val));
        }
    }
    None
}

fn infer_local_preset_from_cfg(cfg: &AiSubtitleConfig) -> LocalAiModelPreset {
    LocalAiModelPreset::from_id_or_filename(&cfg.model).unwrap_or_default()
}

fn resolve_optional_cloud_backend<F>(
    explicit_key: Option<String>,
    explicit_url: Option<String>,
    explicit_model: Option<String>,
    env_lookup: &F,
) -> Option<ResolvedAiBackend>
where
    F: Fn(&str) -> Option<String>,
{
    // 1. Infer provider from optional explicit cfg.api_key prefix
    if let Some(key) = explicit_key {
        let inferred = AiSubtitleConfig::infer_provider_from_key(&key)
            .unwrap_or(AiSubtitleProvider::OpenAiCompatible);
        let base_url = match inferred {
            AiSubtitleProvider::OpenAiCompatible => explicit_url
                .unwrap_or_else(|| inferred.default_base_url().to_string()),
            _ => inferred.default_base_url().to_string(),
        };
        let model = explicit_model.unwrap_or_else(|| inferred.default_model().to_string());
        return Some(ResolvedAiBackend {
            provider: inferred,
            base_url,
            api_key: Some(key),
            model,
            provider_label: inferred.label_tr().to_string(),
        });
    }

    // 2. Check optional cloud environment variables in strict priority order
    if let Some((_, key)) =
        first_non_empty_env(&["GEMINI_API_KEY", "GOOGLE_API_KEY"], env_lookup)
    {
        return Some(ResolvedAiBackend {
            provider: AiSubtitleProvider::Gemini,
            base_url: AiSubtitleProvider::Gemini.default_base_url().to_string(),
            api_key: Some(key),
            model: explicit_model
                .unwrap_or_else(|| AiSubtitleProvider::Gemini.default_model().to_string()),
            provider_label: "Google Gemini".to_string(),
        });
    }
    if let Some((_, key)) = first_non_empty_env(&["GROQ_API_KEY"], env_lookup) {
        return Some(ResolvedAiBackend {
            provider: AiSubtitleProvider::Groq,
            base_url: AiSubtitleProvider::Groq.default_base_url().to_string(),
            api_key: Some(key),
            model: explicit_model
                .unwrap_or_else(|| AiSubtitleProvider::Groq.default_model().to_string()),
            provider_label: "Groq".to_string(),
        });
    }
    if let Some((_, key)) = first_non_empty_env(&["OPENROUTER_API_KEY"], env_lookup) {
        return Some(ResolvedAiBackend {
            provider: AiSubtitleProvider::OpenRouter,
            base_url: AiSubtitleProvider::OpenRouter.default_base_url().to_string(),
            api_key: Some(key),
            model: explicit_model
                .unwrap_or_else(|| AiSubtitleProvider::OpenRouter.default_model().to_string()),
            provider_label: "OpenRouter".to_string(),
        });
    }
    if let Some((_, key)) = first_non_empty_env(&["OPENAI_API_KEY"], env_lookup) {
        return Some(ResolvedAiBackend {
            provider: AiSubtitleProvider::OpenAiCompatible,
            base_url: AiSubtitleProvider::OpenAiCompatible
                .default_base_url()
                .to_string(),
            api_key: Some(key),
            model: explicit_model.unwrap_or_else(|| {
                AiSubtitleProvider::OpenAiCompatible
                    .default_model()
                    .to_string()
            }),
            provider_label: "OpenAI".to_string(),
        });
    }
    if let Some((_, key)) = first_non_empty_env(&["DEEPSEEK_API_KEY"], env_lookup) {
        return Some(ResolvedAiBackend {
            provider: AiSubtitleProvider::OpenAiCompatible,
            base_url: "https://api.deepseek.com/v1".to_string(),
            api_key: Some(key),
            model: explicit_model.unwrap_or_else(|| "deepseek-chat".to_string()),
            provider_label: "DeepSeek".to_string(),
        });
    }

    None
}

#[allow(clippy::too_many_arguments)]
async fn resolve_active_backend_with_probes<F>(
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
    http: &reqwest::Client,
    default_ollama_url: &str,
    default_lmstudio_url: &str,
    default_llama_url: &str,
    local_ai_status: Option<LocalAiInstallStatus>,
    local_ai_endpoint_override: Option<String>,
    env_lookup: F,
) -> Result<ResolvedAiBackend, AiSubtitleError>
where
    F: Fn(&str) -> Option<String>,
{
    let explicit_key = {
        let k = cfg.api_key.trim();
        if k.is_empty() {
            None
        } else {
            Some(k.to_string())
        }
    };
    let explicit_model = {
        let m = cfg.model.trim();
        if m.is_empty() {
            None
        } else {
            Some(m.to_string())
        }
    };
    let explicit_url = {
        let u = cfg.base_url.trim().trim_end_matches('/');
        if u.is_empty() {
            None
        } else {
            Some(u.to_string())
        }
    };

    match cfg.provider {
        AiSubtitleProvider::FreeCloud => Ok(ResolvedAiBackend {
            provider: AiSubtitleProvider::FreeCloud,
            base_url: explicit_url.unwrap_or_else(|| FREE_CLOUD_REVERSO_URL.to_string()),
            api_key: None,
            model: explicit_model.unwrap_or_else(|| FREE_CLOUD_MODEL_ID.to_string()),
            provider_label: "Ücretsiz Bulut".to_string(),
        }),

        AiSubtitleProvider::GoogleTranslate => Ok(ResolvedAiBackend {
            provider: AiSubtitleProvider::GoogleTranslate,
            base_url: explicit_url.unwrap_or_else(|| GOOGLE_TRANSLATE_GTX_URL.to_string()),
            api_key: None,
            model: explicit_model.unwrap_or_else(|| GOOGLE_TRANSLATE_MODEL_ID.to_string()),
            provider_label: "Google Translate".to_string(),
        }),

        AiSubtitleProvider::BuiltinLocal => {
            let status = local_ai_status
                .unwrap_or_else(|| inspect_local_ai_status(preferred_local_preset));
            if !status.ready() {
                return Err(AiSubtitleError::NotConfigured(
                    "Ücretsiz Yerel AI henüz kurulu değil. Ayarlar veya Altyazı Stüdyosu'ndan \"Ücretsiz Yerel AI'ı Kur (Tek Tık)\" butonuna tıklayarak API anahtarı olmadan anında kurabilirsiniz."
                        .to_string(),
                ));
            }

            let endpoint_v1 = if let Some(ep) = local_ai_endpoint_override {
                ep
            } else if let Some(custom) = explicit_url
                .as_deref()
                .filter(|u| *u != BUILTIN_LOCAL_AI_ENDPOINT && *u != format!("{BUILTIN_LOCAL_AI_ENDPOINT}/v1"))
            {
                custom.to_string()
            } else {
                ensure_builtin_local_ai_running(status.active_preset)
                    .await
                    .map_err(|e| {
                        AiSubtitleError::Network(format!("Ücretsiz Yerel AI başlatılamadı: {e}"))
                    })?
            };

            let model = explicit_model.unwrap_or_else(|| status.active_preset.id().to_string());
            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::BuiltinLocal,
                base_url: endpoint_v1,
                api_key: None,
                model,
                provider_label: "Ücretsiz Yerel AI".to_string(),
            })
        }

        AiSubtitleProvider::Ollama => {
            let base_url = explicit_url.unwrap_or_else(|| default_ollama_url.to_string());
            let models = detect_ollama_models_timeout(http, &base_url, Duration::from_secs(2))
                .await
                .map_err(|_| {
                    AiSubtitleError::NotConfigured(format!(
                        "Ollama sunucusuna ({base_url}) ulaşılamıyor. Ollama uygulamasının çalıştığından emin olun."
                    ))
                })?;

            let model = match explicit_model {
                Some(m) => m,
                None => pick_best_ollama_model(&models).ok_or_else(|| {
                    AiSubtitleError::NotConfigured(
                        "Ollama çalışıyor ancak yüklü model bulunamadı. Örnek: 'ollama pull qwen2.5:14b'"
                            .to_string(),
                    )
                })?,
            };

            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::Ollama,
                base_url,
                api_key: None,
                model,
                provider_label: "Ollama (Yerel)".to_string(),
            })
        }

        AiSubtitleProvider::Gemini => {
            let key = explicit_key
                .or_else(|| {
                    first_non_empty_env(AiSubtitleProvider::Gemini.env_var_names(), &env_lookup)
                        .map(|(_, v)| v)
                })
                .ok_or_else(|| {
                    AiSubtitleError::NotConfigured(
                        "Google Gemini için API anahtarı gerekli. Ayarlar'dan anahtarınızı girin veya GEMINI_API_KEY tanımlayın."
                            .to_string(),
                    )
                })?;
            let base_url = explicit_url
                .unwrap_or_else(|| AiSubtitleProvider::Gemini.default_base_url().to_string());
            let model = explicit_model
                .unwrap_or_else(|| AiSubtitleProvider::Gemini.default_model().to_string());
            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::Gemini,
                base_url,
                api_key: Some(key),
                model,
                provider_label: "Google Gemini".to_string(),
            })
        }

        AiSubtitleProvider::Groq => {
            let key = explicit_key
                .or_else(|| {
                    first_non_empty_env(AiSubtitleProvider::Groq.env_var_names(), &env_lookup)
                        .map(|(_, v)| v)
                })
                .ok_or_else(|| {
                    AiSubtitleError::NotConfigured(
                        "Groq için API anahtarı gerekli. Ayarlar'dan anahtarınızı girin veya GROQ_API_KEY tanımlayın."
                            .to_string(),
                    )
                })?;
            let base_url = explicit_url
                .unwrap_or_else(|| AiSubtitleProvider::Groq.default_base_url().to_string());
            let model = explicit_model
                .unwrap_or_else(|| AiSubtitleProvider::Groq.default_model().to_string());
            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::Groq,
                base_url,
                api_key: Some(key),
                model,
                provider_label: "Groq".to_string(),
            })
        }

        AiSubtitleProvider::OpenRouter => {
            let key = explicit_key
                .or_else(|| {
                    first_non_empty_env(AiSubtitleProvider::OpenRouter.env_var_names(), &env_lookup)
                        .map(|(_, v)| v)
                })
                .ok_or_else(|| {
                    AiSubtitleError::NotConfigured(
                        "OpenRouter için API anahtarı gerekli. Ayarlar'dan anahtarınızı girin veya OPENROUTER_API_KEY tanımlayın."
                            .to_string(),
                    )
                })?;
            let base_url = explicit_url
                .unwrap_or_else(|| AiSubtitleProvider::OpenRouter.default_base_url().to_string());
            let model = explicit_model
                .unwrap_or_else(|| AiSubtitleProvider::OpenRouter.default_model().to_string());
            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::OpenRouter,
                base_url,
                api_key: Some(key),
                model,
                provider_label: "OpenRouter".to_string(),
            })
        }

        AiSubtitleProvider::OpenAiCompatible => {
            let base_url = explicit_url.unwrap_or_else(|| {
                AiSubtitleProvider::OpenAiCompatible
                    .default_base_url()
                    .to_string()
            });
            let is_deepseek = base_url.to_ascii_lowercase().contains("deepseek");
            let is_local = is_localhost_url(&base_url);

            let key = explicit_key.or_else(|| {
                let order: &[&str] = if is_deepseek {
                    &["DEEPSEEK_API_KEY", "OPENAI_API_KEY"]
                } else {
                    &["OPENAI_API_KEY", "DEEPSEEK_API_KEY"]
                };
                first_non_empty_env(order, &env_lookup).map(|(_, v)| v)
            });

            if key.is_none() && !is_local {
                return Err(AiSubtitleError::NotConfigured(
                    "OpenAI uyumlu sağlayıcı için API anahtarı gerekli. Yerel sunucu (LM Studio / llama-server) için http://127.0.0.1:1234/v1 adresini kullanabilirsiniz."
                        .to_string(),
                ));
            }

            let model = match explicit_model {
                Some(m) => m,
                None if is_local => {
                    probe_openai_local_models(http, &base_url, Duration::from_millis(1200))
                        .await
                        .unwrap_or_else(|| "local-model".to_string())
                }
                None if is_deepseek => "deepseek-chat".to_string(),
                None => AiSubtitleProvider::OpenAiCompatible
                    .default_model()
                    .to_string(),
            };

            let provider_label = if is_local {
                "Yerel OpenAI Sunucusu".to_string()
            } else if is_deepseek {
                "DeepSeek".to_string()
            } else {
                "OpenAI Uyumlu".to_string()
            };

            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::OpenAiCompatible,
                base_url,
                api_key: key,
                model,
                provider_label,
            })
        }

        AiSubtitleProvider::Auto => {
            // 1. Optional user-supplied cloud API key or cloud environment variable (highest priority when explicitly set)
            if let Some(cloud) = resolve_optional_cloud_backend(
                explicit_key,
                explicit_url.clone(),
                explicit_model.clone(),
                &env_lookup,
            ) {
                return Ok(cloud);
            }

            // 2. Probe external local runtimes concurrently (Ollama > LM Studio > llama-server)
            // so users actively running a large 14B/32B Ollama/LM Studio server get it automatically.
            let ollama_url = explicit_url.as_deref().unwrap_or(default_ollama_url);
            let ollama_fut = async {
                if ollama_url.is_empty() {
                    None
                } else {
                    detect_ollama_models_timeout(http, ollama_url, Duration::from_millis(1200))
                        .await
                        .ok()
                }
            };
            let lm_fut = async {
                if default_lmstudio_url.is_empty() {
                    None
                } else {
                    probe_openai_local_models(http, default_lmstudio_url, Duration::from_millis(800))
                        .await
                }
            };
            let llama_fut = async {
                if default_llama_url.is_empty() {
                    None
                } else {
                    probe_openai_local_models(http, default_llama_url, Duration::from_millis(800))
                        .await
                }
            };

            let (ollama_models, lm_model, llama_model) = tokio::join!(ollama_fut, lm_fut, llama_fut);

            if let Some(models) = ollama_models {
                if let Some(model) = explicit_model
                    .clone()
                    .or_else(|| pick_best_ollama_model(&models))
                {
                    return Ok(ResolvedAiBackend {
                        provider: AiSubtitleProvider::Ollama,
                        base_url: ollama_url.trim_end_matches('/').to_string(),
                        api_key: None,
                        model,
                        provider_label: "Ollama (Yerel)".to_string(),
                    });
                }
            }

            if let Some(lm_model) = lm_model {
                let base = format!("{}/v1", default_lmstudio_url.trim_end_matches('/'));
                return Ok(ResolvedAiBackend {
                    provider: AiSubtitleProvider::OpenAiCompatible,
                    base_url: base,
                    api_key: None,
                    model: explicit_model.unwrap_or(lm_model),
                    provider_label: "LM Studio (Yerel)".to_string(),
                });
            }

            if let Some(llama_model) = llama_model {
                let base = format!("{}/v1", default_llama_url.trim_end_matches('/'));
                return Ok(ResolvedAiBackend {
                    provider: AiSubtitleProvider::OpenAiCompatible,
                    base_url: base,
                    api_key: None,
                    model: explicit_model.unwrap_or(llama_model),
                    provider_label: "llama-server (Yerel)".to_string(),
                });
            }

            // 3. Instant zero-download, zero-VRAM, high-fluency FreeCloud (Reverso Neural Context)
            // primary in Auto mode (~0.25s/batch, automatic failover to Google client=at -> BuiltinLocal
            // if offline!). Users who want dedicated offline GPU LLM can pick BuiltinLocal directly.
            let _ = (local_ai_status, local_ai_endpoint_override);
            Ok(ResolvedAiBackend {
                provider: AiSubtitleProvider::FreeCloud,
                base_url: FREE_CLOUD_REVERSO_URL.to_string(),
                api_key: None,
                model: FREE_CLOUD_MODEL_ID.to_string(),
                provider_label: "Ücretsiz Bulut".to_string(),
            })
        }
    }
}

/// Resolves the active real LLM backend according to `cfg` and `preferred_local_preset`.
pub async fn resolve_active_backend_with_preset(
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
    http: &reqwest::Client,
) -> Result<ResolvedAiBackend, AiSubtitleError> {
    let local_status = inspect_local_ai_status(preferred_local_preset);
    resolve_active_backend_with_probes(
        cfg,
        preferred_local_preset,
        http,
        "http://127.0.0.1:11434",
        "http://127.0.0.1:1234",
        "http://127.0.0.1:8080",
        Some(local_status),
        None,
        system_env_lookup,
    )
    .await
}

/// Resolves the active real LLM backend according to `cfg` (probing built-in local AI & external runtimes in `Auto` mode).
pub async fn resolve_active_backend(
    cfg: &AiSubtitleConfig,
    http: &reqwest::Client,
) -> Result<ResolvedAiBackend, AiSubtitleError> {
    resolve_active_backend_with_preset(cfg, infer_local_preset_from_cfg(cfg), http).await
}

// ============================================================================
// TURBO TUNING: THINKING CONFIG, COMPACT PROTOCOL & MULTI-STAGE ROBUST PARSER
// ============================================================================

/// Returns zero-overhead `thinkingConfig` JSON for Gemini reasoning-capable models:
/// - `gemini-2.5-flash*` -> `{"thinkingBudget": 0}` (disables hidden thinking tokens -> 4x-6x faster)
/// - `gemini-2.5-pro*` -> `{"thinkingBudget": 128}` (minimum allowed budget)
/// - `gemini-3*` -> `{"thinkingLevel": "minimal"}`
/// - Other/legacy models (e.g. `gemini-2.0-flash`, `gemini-1.5-*`) -> `None`
pub fn gemini_thinking_config_for_model(model: &str) -> Option<Value> {
    let lower = model.trim().to_ascii_lowercase();
    let normalized = lower.strip_prefix("models/").unwrap_or(&lower);
    if normalized.starts_with("gemini-2.5-flash") {
        Some(json!({ "thinkingBudget": 0 }))
    } else if normalized.starts_with("gemini-2.5-pro") {
        Some(json!({ "thinkingBudget": 128 }))
    } else if normalized.starts_with("gemini-3") {
        Some(json!({ "thinkingLevel": "minimal" }))
    } else {
        None
    }
}

/// Returns `true` for cloud LLM backends that benefit from the compact `<id>|<text>` line protocol
/// (cutting output tokens by ~45-50% and avoiding constrained-JSON decoder slowdown).
pub fn uses_compact_line_protocol(provider: AiSubtitleProvider) -> bool {
    matches!(
        provider,
        AiSubtitleProvider::Gemini
            | AiSubtitleProvider::OpenRouter
            | AiSubtitleProvider::OpenAiCompatible
            | AiSubtitleProvider::Groq
    )
}

fn encode_compact_cue_text(raw: &str) -> String {
    raw.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', MULTILINE_SENTINEL)
}

fn restore_multiline_sentinel(raw: &str) -> String {
    if !raw.contains(MULTILINE_SENTINEL_CHAR) {
        return raw.to_string();
    }
    static RE_SENTINEL: OnceLock<Regex> = OnceLock::new();
    let re = RE_SENTINEL.get_or_init(|| Regex::new(r"[ \t]*\u{23CE}[ \t]*").unwrap());
    re.replace_all(raw, "\n").into_owned()
}

pub fn build_compact_system_prompt(tone: AiSubtitleTone) -> String {
    format!(
        "Sen profesyonel bir film/dizi Türkçe altyazı çevirmenisin.\n\
         Ton: {tone_rule}\n\
         Kurallar:\n\
         1. Her giriş satırı `<id>|<İngilizce>` biçimindedir. Yanıt olarak SADECE `<id>|<Türkçe çeviri>` satırları döndür.\n\
         2. Her id numarasını birebir koru; satır atlama, birleştirme, bölme, açıklama, markdown veya JSON ekleme.\n\
         3. Biçim etiketlerini (`<i>`, `</i>`, `<b>`, `</b>`) ve satır sonu işaretini (`{sentinel}`) aynen koru.\n\
         4. Özel isimleri yerleşik Türkçe karşılığı yoksa çevirme; kısa ve doğal sinema Türkçesi kur.",
        tone_rule = tone.prompt_instruction(),
        sentinel = MULTILINE_SENTINEL,
    )
}

pub fn build_compact_user_prompt(
    batch: &[IndexedCue],
    media_ctx: &MediaSubtitleContext,
    prev_en_context: &[String],
) -> String {
    build_compact_user_prompt_with_glossary(batch, media_ctx, prev_en_context, &[])
}

pub fn build_compact_user_prompt_with_glossary(
    batch: &[IndexedCue],
    media_ctx: &MediaSubtitleContext,
    prev_en_context: &[String],
    glossary: &[String],
) -> String {
    let mut out = String::with_capacity(batch.len() * 48 + 160);
    let header = media_ctx.prompt_header();
    if !header.is_empty() {
        out.push_str("Yapım: ");
        out.push_str(&header);
        out.push('\n');
    }
    if !glossary.is_empty() {
        out.push_str("Korunacak özel isimler: ");
        out.push_str(&glossary.join(", "));
        out.push('\n');
    }
    if !prev_en_context.is_empty() {
        out.push_str("Önceki bağlam (çevirme):\n");
        for line in prev_en_context {
            let clean = line
                .replace("\r\n", " ")
                .replace(['\r', '\n'], " ")
                .trim()
                .to_string();
            if !clean.is_empty() {
                out.push_str("- ");
                out.push_str(&clean);
                out.push('\n');
            }
        }
    }
    out.push_str("Satırlar:\n");
    for cue in batch {
        out.push_str(&cue.id.to_string());
        out.push('|');
        out.push_str(&encode_compact_cue_text(&cue.text));
        out.push('\n');
    }
    out
}

pub fn build_system_prompt(tone: AiSubtitleTone) -> String {
    format!(
        "Sen profesyonel bir film ve dizi Türkçe altyazı çevirmenisin.\n\
         Görevin: Verilen İngilizce altyazı satırlarını Türkçeye çevirmek.\n\
         Ton kuralı: {tone_rule}\n\
         Zorunlu kurallar:\n\
         1. Her satırın \"id\" tamsayısını birebir koru; hiçbir satırı atlama, birleştirme veya bölme.\n\
         2. Satır içi biçim etiketlerini (<i>, </i>, <b>, </b>) ve satır sonlarını (\\n) aynen koru.\n\
         3. Özel isimleri (karakter adları, yer ve marka adları) yerleşik Türkçe karşılığı yoksa çevirme.\n\
         4. Altyazı okuma hızına uygun, kısa ve doğal cümleler kur.\n\
         5. Yanıt olarak SADECE geçerli bir JSON nesnesi döndür; başka açıklama veya markdown ekleme.\n\
         Zorunlu JSON şeması: {{\"items\":[{{\"id\":1,\"tr\":\"Türkçe çeviri\"}}]}}",
        tone_rule = tone.prompt_instruction()
    )
}

pub fn build_user_prompt(
    batch: &[IndexedCue],
    media_ctx: &MediaSubtitleContext,
    rolling_context: &[(String, String)],
) -> String {
    build_user_prompt_with_glossary(batch, media_ctx, rolling_context, &[])
}

pub fn build_user_prompt_with_glossary(
    batch: &[IndexedCue],
    media_ctx: &MediaSubtitleContext,
    rolling_context: &[(String, String)],
    glossary: &[String],
) -> String {
    let mut out = String::new();
    let header = media_ctx.prompt_header();
    if !header.is_empty() {
        out.push_str("Yapım bilgisi: ");
        out.push_str(&header);
        out.push_str("\n\n");
    }
    if !glossary.is_empty() {
        out.push_str("Korunacak özel isimler: ");
        out.push_str(&glossary.join(", "));
        out.push_str("\n\n");
    }
    if !rolling_context.is_empty() {
        out.push_str(
            "Önceki diyalog bağlamı (ton ve zamir sürekliliği içindir, çıktı JSON'una ekleme):\n",
        );
        for (en, tr) in rolling_context {
            out.push_str("- EN: ");
            out.push_str(&en.replace('\n', " / "));
            out.push_str(" => TR: ");
            out.push_str(&tr.replace('\n', " / "));
            out.push('\n');
        }
        out.push('\n');
    }

    let items: Vec<Value> = batch
        .iter()
        .map(|c| json!({ "id": c.id, "en": c.text }))
        .collect();
    let payload = serde_json::to_string(&json!({ "items": items })).unwrap_or_default();
    out.push_str("Çevrilecek satırlar (JSON):\n");
    out.push_str(&payload);
    out
}

fn strip_think_and_fences(raw: &str) -> String {
    static RE_THINK: OnceLock<Regex> = OnceLock::new();
    let re_think = RE_THINK.get_or_init(|| Regex::new(r"(?is)<think>.*?</think>").unwrap());
    let without_think = re_think.replace_all(raw, "");
    let trimmed = without_think.trim();

    static RE_FENCE: OnceLock<Regex> = OnceLock::new();
    let re_fence = RE_FENCE
        .get_or_init(|| Regex::new(r"(?is)```[a-zA-Z0-9_-]*\s*(.*?)\s*```").unwrap());
    if let Some(caps) = re_fence.captures(trimmed) {
        if let Some(inner) = caps.get(1) {
            return inner.as_str().trim().to_string();
        }
    }
    trimmed.to_string()
}

fn parse_id_value(v: &Value) -> Option<usize> {
    if let Some(n) = v.as_u64() {
        return usize::try_from(n).ok();
    }
    if let Some(s) = v.as_str() {
        let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return digits.parse::<usize>().ok();
        }
    }
    None
}

fn parse_translated_text_field(obj: &serde_json::Map<String, Value>) -> Option<String> {
    for key in ["tr", "t", "text", "translation", "translated", "turkish"] {
        if let Some(s) = obj.get(key).and_then(|v| v.as_str()) {
            let restored = restore_multiline_sentinel(s);
            let clean = normalize_translated_line(&restored);
            if !clean.is_empty() {
                return Some(clean);
            }
        }
    }
    None
}

fn normalize_translated_line(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed.replace("\r\n", "\n").replace('\r', "\n")
}

fn extract_items_from_json_value(
    val: &Value,
    expected: &HashSet<usize>,
    out: &mut HashMap<usize, String>,
) {
    let mut consume_array = |arr: &[Value]| {
        for entry in arr {
            if let Some(obj) = entry.as_object() {
                let id = obj
                    .get("id")
                    .or_else(|| obj.get("index"))
                    .or_else(|| obj.get("i"))
                    .and_then(parse_id_value);
                if let (Some(id), Some(tr)) = (id, parse_translated_text_field(obj)) {
                    if expected.contains(&id) {
                        out.insert(id, tr);
                    }
                }
            }
        }
    };

    match val {
        Value::Array(arr) => consume_array(arr),
        Value::Object(map) => {
            for key in ["items", "translations", "subtitles", "cues", "lines", "results"] {
                if let Some(arr) = map.get(key).and_then(|v| v.as_array()) {
                    consume_array(arr);
                }
            }
            if out.is_empty() {
                for (k, v) in map {
                    if let (Ok(id), Some(s)) = (k.trim().parse::<usize>(), v.as_str()) {
                        let restored = restore_multiline_sentinel(s);
                        let clean = normalize_translated_line(&restored);
                        if expected.contains(&id) && !clean.is_empty() {
                            out.insert(id, clean);
                        }
                    }
                }
            }
        }
        _ => {}
    }
}

fn parse_compact_pipe_lines(
    cleaned: &str,
    expected: &HashSet<usize>,
    parsed: &mut HashMap<usize, String>,
) {
    static RE_PIPE: OnceLock<Regex> = OnceLock::new();
    let re_pipe = RE_PIPE.get_or_init(|| Regex::new(r"^\s*(\d+)\s*\|\s*(.+?)\s*$").unwrap());

    for line in cleaned.lines() {
        if let Some(caps) = re_pipe.captures(line) {
            if let Ok(id) = caps[1].parse::<usize>() {
                if expected.contains(&id) && !parsed.contains_key(&id) {
                    let restored = restore_multiline_sentinel(caps[2].trim()).replace("\\n", "\n");
                    let clean = normalize_translated_line(&restored);
                    if !clean.is_empty() {
                        parsed.insert(id, clean);
                    }
                }
            }
        }
    }
}

fn parse_json_stages(
    cleaned: &str,
    expected: &HashSet<usize>,
    parsed: &mut HashMap<usize, String>,
) {
    // Stage 1a: Direct JSON parse
    if let Ok(val) = serde_json::from_str::<Value>(cleaned) {
        extract_items_from_json_value(&val, expected, parsed);
    }

    // Stage 1b: Extract outermost `{ ... }` object slice
    if parsed.len() < expected.len() {
        if let (Some(start), Some(end)) = (cleaned.find('{'), cleaned.rfind('}')) {
            if start < end {
                if let Ok(val) = serde_json::from_str::<Value>(&cleaned[start..=end]) {
                    extract_items_from_json_value(&val, expected, parsed);
                }
            }
        }
    }

    // Stage 1c: Extract outermost `[ ... ]` array slice
    if parsed.len() < expected.len() {
        if let (Some(start), Some(end)) = (cleaned.find('['), cleaned.rfind(']')) {
            if start < end {
                if let Ok(val) = serde_json::from_str::<Value>(&cleaned[start..=end]) {
                    extract_items_from_json_value(&val, expected, parsed);
                }
            }
        }
    }
}

/// Multi-stage LLM response parser:
/// 1. Strips optional `<think>...</think>` blocks and markdown code fences
/// 2. Parses compact `<id>|<text>` lines (restoring `MULTILINE_SENTINEL` back to `\n`) AND/OR JSON
///    `{"items":[{"id":1,"tr":"..."}]}` (accepting bare arrays, `"t"`/`"text"` keys, string IDs,
///    and `{"1":"..."}` object maps)
/// 3. Falls back to numbered line regex (`[1] ...`, `1. ...`, `1: ...`) for any unparsed IDs.
pub fn parse_ai_batch_response(raw: &str, expected_ids: &[usize]) -> HashMap<usize, String> {
    let expected: HashSet<usize> = expected_ids.iter().copied().collect();
    let mut parsed: HashMap<usize, String> = HashMap::new();
    if expected.is_empty() || raw.trim().is_empty() {
        return parsed;
    }

    let cleaned = strip_think_and_fences(raw);
    let looks_like_json = cleaned.starts_with('{') || cleaned.starts_with('[');

    if looks_like_json {
        parse_json_stages(&cleaned, &expected, &mut parsed);
        if parsed.len() < expected.len() {
            parse_compact_pipe_lines(&cleaned, &expected, &mut parsed);
        }
    } else {
        parse_compact_pipe_lines(&cleaned, &expected, &mut parsed);
        if parsed.len() < expected.len() {
            parse_json_stages(&cleaned, &expected, &mut parsed);
        }
    }

    // Stage 2: Fallback numbered line parser (`[1] ...`, `1. ...`, `1: ...`, `1) ...`)
    if parsed.len() < expected.len() {
        static RE_LINE: OnceLock<Regex> = OnceLock::new();
        let re_line = RE_LINE.get_or_init(|| {
            Regex::new(r"^\s*\[?(\d+)\]?\s*(?:[:.)\-–—]|=>|->|\|)?\s+(.+?)\s*$").unwrap()
        });
        for line in cleaned.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty()
                || trimmed.starts_with('{')
                || trimmed.starts_with('}')
                || trimmed.starts_with('[')
                || trimmed.starts_with(']')
            {
                // Allow `[1] text` which starts with `[` + digit!
                let starts_bracket_id = trimmed.starts_with('[')
                    && trimmed.as_bytes().get(1).map(|b| b.is_ascii_digit()).unwrap_or(false);
                if !starts_bracket_id {
                    continue;
                }
            }
            if let Some(caps) = re_line.captures(trimmed) {
                if let Ok(id) = caps[1].parse::<usize>() {
                    if expected.contains(&id) && !parsed.contains_key(&id) {
                        let mut text = caps[2].trim().to_string();
                        if text.len() >= 2
                            && ((text.starts_with('"') && text.ends_with('"'))
                                || (text.starts_with('\'') && text.ends_with('\'')))
                        {
                            text = text[1..text.len() - 1].trim().to_string();
                        }
                        let text = restore_multiline_sentinel(&text).replace("\\n", "\n");
                        let clean = normalize_translated_line(&text);
                        if !clean.is_empty() {
                            parsed.insert(id, clean);
                        }
                    }
                }
            }
        }
    }

    parsed
}

// ============================================================================
// PROVIDER HTTP ADAPTERS + EXPONENTIAL BACKOFF RETRY
// ============================================================================

fn extract_error_message(body: &str) -> String {
    if let Ok(json) = serde_json::from_str::<Value>(body) {
        if let Some(msg) = json
            .get("error")
            .and_then(|e| e.get("message").or(Some(e)))
            .and_then(|m| m.as_str())
        {
            return truncate_err(msg, 200);
        }
        if let Some(msg) = json.get("message").and_then(|m| m.as_str()) {
            return truncate_err(msg, 200);
        }
    }
    let trimmed = body.trim();
    let lower = trimmed.to_ascii_lowercase();
    if trimmed.starts_with('<')
        || lower.contains("<html")
        || lower.contains("<!doctype")
        || lower.contains("<head")
    {
        if lower.contains("sorry")
            || lower.contains("unusual traffic")
            || lower.contains("captcha")
            || lower.contains("too many requests")
        {
            return "Geçici hız limitine ulaşıldı — kısa süre sonra tekrar deneyin veya Ücretsiz Bulut (Reverso) / Yerel AI seçin.".to_string();
        }
        return "Sunucu geçici HTML hata sayfası döndürdü.".to_string();
    }
    truncate_err(body, 200)
}

async fn sleep_cancellable(duration: Duration, cancel: &AtomicBool) -> Result<(), AiSubtitleError> {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        tokio::time::sleep(rem.min(Duration::from_millis(50))).await;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(AiSubtitleError::Cancelled);
    }
    Ok(())
}

async fn call_ollama_chat(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, AiSubtitleError> {
    let url = format!("{}/api/chat", backend.base_url.trim_end_matches('/'));
    let payload = json!({
        "model": backend.model,
        "stream": false,
        "format": "json",
        "options": { "temperature": 0.2 },
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });

    let resp = http
        .post(&url)
        .timeout(Duration::from_secs(90))
        .json(&payload)
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: extract_error_message(&body),
        });
    }

    let json: Value = serde_json::from_str(&body)
        .map_err(|e| AiSubtitleError::Parse(format!("Ollama JSON hatası: {e}")))?;
    json.get("message")
        .and_then(|m| m.get("content"))
        .and_then(|c| c.as_str())
        .or_else(|| json.get("response").and_then(|r| r.as_str()))
        .map(String::from)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AiSubtitleError::Parse("Ollama boş yanıt döndürdü.".to_string()))
}

fn drop_concurrency_aimd(limit: &AtomicUsize) {
    let mut cur = limit.load(Ordering::Relaxed);
    loop {
        let next = (cur / 2).max(1);
        match limit.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => cur = observed,
        }
    }
}

fn raise_concurrency_aimd(limit: &AtomicUsize, max_concurrency: usize) {
    let mut cur = limit.load(Ordering::Relaxed);
    while cur < max_concurrency {
        match limit.compare_exchange_weak(cur, cur + 1, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => cur = observed,
        }
    }
}

async fn call_gemini_generate_once(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    system_prompt: &str,
    user_prompt: &str,
    use_json_mime: bool,
    include_thinking_config: bool,
) -> Result<String, (u16, String, AiSubtitleError)> {
    let api_key = backend
        .api_key
        .as_deref()
        .filter(|k| !k.trim().is_empty())
        .ok_or_else(|| {
            (
                0,
                String::new(),
                AiSubtitleError::NotConfigured("Google Gemini API anahtarı eksik.".to_string()),
            )
        })?;

    let base = backend.base_url.trim_end_matches('/');
    let url = format!("{base}/models/{}:generateContent", backend.model.trim());

    let mut generation_config = json!({
        "temperature": 0.2
    });
    if use_json_mime {
        generation_config["responseMimeType"] = json!("application/json");
    }
    if include_thinking_config {
        if let Some(thinking_cfg) = gemini_thinking_config_for_model(&backend.model) {
            generation_config["thinkingConfig"] = thinking_cfg;
        }
    }

    let payload = json!({
        "systemInstruction": {
            "parts": [{ "text": system_prompt }]
        },
        "contents": [{
            "role": "user",
            "parts": [{ "text": user_prompt }]
        }],
        "generationConfig": generation_config
    });

    let resp = http
        .post(&url)
        .header("x-goog-api-key", api_key)
        .timeout(Duration::from_secs(60))
        .json(&payload)
        .send()
        .await
        .map_err(|e| (0, String::new(), AiSubtitleError::Network(e.to_string())))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let code = status.as_u16();
        let err = AiSubtitleError::HttpStatus {
            status: code,
            message: extract_error_message(&body),
        };
        return Err((code, body, err));
    }

    let json: Value = serde_json::from_str(&body).map_err(|e| {
        (
            200,
            body.clone(),
            AiSubtitleError::Parse(format!("Gemini JSON hatası: {e}")),
        )
    })?;

    let mut combined = String::new();
    if let Some(parts) = json
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|cand| cand.get("content"))
        .and_then(|content| content.get("parts"))
        .and_then(|p| p.as_array())
    {
        for part in parts {
            if let Some(t) = part.get("text").and_then(|v| v.as_str()) {
                combined.push_str(t);
            }
        }
    }

    if combined.trim().is_empty() {
        if let Some(reason) = json
            .get("promptFeedback")
            .and_then(|f| f.get("blockReason"))
            .and_then(|r| r.as_str())
        {
            return Err((
                200,
                body,
                AiSubtitleError::Parse(format!(
                    "Gemini güvenlik filtresi yanıtı engelledi ({reason})."
                )),
            ));
        }
        return Err((
            200,
            body,
            AiSubtitleError::Parse("Gemini boş yanıt döndürdü.".to_string()),
        ));
    }

    Ok(combined)
}

async fn call_gemini_generate(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    system_prompt: &str,
    user_prompt: &str,
    use_json_mime: bool,
) -> Result<String, AiSubtitleError> {
    let has_thinking = gemini_thinking_config_for_model(&backend.model).is_some();
    match call_gemini_generate_once(
        http,
        backend,
        system_prompt,
        user_prompt,
        use_json_mime,
        has_thinking,
    )
    .await
    {
        Ok(text) => Ok(text),
        Err((status, raw_body, _err))
            if has_thinking
                && status == 400
                && raw_body.to_ascii_lowercase().contains("thinking") =>
        {
            call_gemini_generate_once(http, backend, system_prompt, user_prompt, use_json_mime, false)
                .await
                .map_err(|(_, _, e)| e)
        }
        Err((_, _, err)) => Err(err),
    }
}

/// Normalizes an OpenAI-compatible base URL into a `/v1/chat/completions` endpoint:
/// - `.../chat/completions` -> unchanged
/// - `.../v1` -> `.../v1/chat/completions`
/// - root host (`http://127.0.0.1:1234`, `https://api.deepseek.com`) -> `<base>/v1/chat/completions`
pub fn normalize_openai_chat_completions_url(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    let low = base.to_ascii_lowercase();
    if low.ends_with("/chat/completions") {
        base.to_string()
    } else if low.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else {
        format!("{base}/v1/chat/completions")
    }
}

async fn call_openai_compatible_chat(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    system_prompt: &str,
    user_prompt: &str,
    include_response_format: bool,
) -> Result<String, AiSubtitleError> {
    let url = normalize_openai_chat_completions_url(&backend.base_url);

    let temperature = if backend.provider == AiSubtitleProvider::BuiltinLocal {
        BUILTIN_LOCAL_TEMPERATURE
    } else {
        0.2
    };
    let timeout = if backend.provider == AiSubtitleProvider::BuiltinLocal {
        Duration::from_secs(120)
    } else {
        Duration::from_secs(60)
    };

    let mut payload = json!({
        "model": backend.model,
        "temperature": temperature,
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });
    if include_response_format {
        payload["response_format"] = json!({ "type": "json_object" });
    }

    let mut req = http
        .post(&url)
        .timeout(timeout)
        .json(&payload);

    if let Some(key) = backend.api_key.as_deref().filter(|k| !k.trim().is_empty()) {
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    if backend.provider == AiSubtitleProvider::OpenRouter {
        req = req
            .header("HTTP-Referer", "https://github.com/TReaperTR/aether-player")
            .header("X-Title", "AetherPlayer GPUI");
    }

    let resp = req
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: extract_error_message(&body),
        });
    }

    let json: Value = serde_json::from_str(&body)
        .map_err(|e| AiSubtitleError::Parse(format!("Chat completions JSON hatası: {e}")))?;

    let message = json
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|choice| choice.get("message"));

    let content = message.and_then(|m| {
        if let Some(s) = m.get("content").and_then(|v| v.as_str()) {
            Some(s.to_string())
        } else if let Some(arr) = m.get("content").and_then(|v| v.as_array()) {
            let joined: String = arr
                .iter()
                .filter_map(|part| part.get("text").and_then(|t| t.as_str()))
                .collect();
            if joined.is_empty() {
                None
            } else {
                Some(joined)
            }
        } else {
            None
        }
    });

    content
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| AiSubtitleError::Parse("AI yanıtında metin içeriği bulunamadı.".to_string()))
}

/// Collapses any internal newlines inside a single subtitle cue to a space so each cue
/// occupies strictly 1 line when batch-translating via Reverso Neural Context API.
fn prepare_reverso_single_line(raw: &str) -> String {
    raw.replace("\r\n", " ")
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn line_starts_with_speaker_dash(trimmed_line: &str) -> bool {
    let mut s = trimmed_line;
    while let Some(rest) = s.strip_prefix('<') {
        if let Some(close) = rest.find('>') {
            s = rest[close + 1..].trim_start();
        } else {
            break;
        }
    }
    s.starts_with('-') || s.starts_with('—') || s.starts_with('–')
}

/// Splits a subtitle cue into speaker turns for line-aligned translation engines (Reverso / Google GTX):
/// - Single-speaker wrapped cues (`"Line one\nline two"`) collapse into 1 line (`["Line one line two"]`).
/// - Multi-speaker dialogue breaks (`"- Hello\n- Hi"`, `"Wait.\n- Who?"`, `"— Yes\n— No"`) keep each
///   speaker turn as a separate line so `\n- ` breaks are preserved after translation.
pub(crate) fn split_cue_speaker_turns(raw: &str) -> Vec<String> {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let raw_lines: Vec<&str> = normalized
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if raw_lines.is_empty() {
        return Vec::new();
    }

    let has_subsequent_speaker_dash = raw_lines
        .iter()
        .skip(1)
        .any(|line| line_starts_with_speaker_dash(line));

    if !has_subsequent_speaker_dash {
        let single = prepare_reverso_single_line(&normalized);
        return if single.is_empty() {
            Vec::new()
        } else {
            vec![single]
        };
    }

    let mut turns: Vec<String> = Vec::with_capacity(raw_lines.len());
    for line in raw_lines {
        let compact = prepare_reverso_single_line(line);
        if compact.is_empty() {
            continue;
        }
        if turns.is_empty() || line_starts_with_speaker_dash(&compact) {
            turns.push(compact);
        } else if let Some(last) = turns.last_mut() {
            last.push(' ');
            last.push_str(&compact);
        }
    }
    turns
}

fn ensure_speaker_dash_preserved(original_turn: &str, translated_turn: &str) -> String {
    let tr = translated_turn.trim();
    if tr.is_empty() {
        return String::new();
    }
    if line_starts_with_speaker_dash(original_turn.trim()) && !line_starts_with_speaker_dash(tr) {
        format!("- {tr}")
    } else {
        tr.to_string()
    }
}

fn reassemble_speaker_turns(
    slots: HashMap<usize, Vec<(String, Option<String>)>>,
    out: &mut HashMap<usize, String>,
) {
    for (cue_id, pairs) in slots {
        if pairs.len() == 1 {
            if let Some(tr) = pairs.into_iter().next().and_then(|(_, tr)| tr) {
                if !tr.is_empty() {
                    out.insert(cue_id, tr);
                }
            }
            continue;
        }

        let mut merged_lines = Vec::with_capacity(pairs.len());
        let mut any_translated = false;
        for (orig, tr_opt) in pairs {
            if let Some(tr) = tr_opt {
                let restored = ensure_speaker_dash_preserved(&orig, &tr);
                if !restored.is_empty() {
                    any_translated = true;
                    merged_lines.push(restored);
                    continue;
                }
            }
            merged_lines.push(orig);
        }
        if any_translated && !merged_lines.is_empty() {
            out.insert(cue_id, merged_lines.join("\n"));
        }
    }
}

/// Parses a Reverso Neural Context JSON response (`{"translation": ["..."]}`) into normalized text.
pub fn parse_reverso_translation_json(body: &str) -> Result<String, AiSubtitleError> {
    let val: Value = serde_json::from_str(body)
        .map_err(|e| AiSubtitleError::Parse(format!("Reverso JSON hatası: {e}")))?;

    let text = match val.get("translation") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::String(s)) => s.clone(),
        _ => {
            return Err(AiSubtitleError::Parse(
                "Reverso yanıtında 'translation' alanı bulunamadı.".to_string(),
            ));
        }
    };

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.trim().is_empty() {
        return Err(AiSubtitleError::Parse(
            "Reverso boş çeviri döndürdü.".to_string(),
        ));
    }
    Ok(normalized)
}

/// Splits Reverso's translated output into exact 1-to-1 aligned lines matching `expected_count`.
/// Returns `None` if Reverso merged/split any line so the caller can bisect cleanly.
fn split_reverso_aligned_lines(translated: &str, expected_count: usize) -> Option<Vec<String>> {
    if expected_count == 0 {
        return Some(Vec::new());
    }
    let normalized = translated.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = normalized
        .split('\n')
        .map(|s| s.trim().to_string())
        .collect();
    while lines.len() > expected_count && lines.last().map(|s| s.is_empty()).unwrap_or(false) {
        lines.pop();
    }
    while lines.len() > expected_count && lines.first().map(|s| s.is_empty()).unwrap_or(false) {
        lines.remove(0);
    }
    if lines.len() == expected_count && lines.iter().all(|l| !l.is_empty()) {
        Some(lines)
    } else {
        None
    }
}

async fn call_free_cloud_reverso_once(
    http: &reqwest::Client,
    endpoint: &str,
    input: &str,
) -> Result<String, AiSubtitleError> {
    let payload = json!({
        "format": "text",
        "from": "eng",
        "to": "tur",
        "input": input,
        "options": {
            "sentenceSplitter": false,
            "origin": "translation.web",
            "contextResults": false,
            "languageDetection": false
        }
    });

    let resp = http
        .post(endpoint)
        .header("User-Agent", FREE_CLOUD_DESKTOP_USER_AGENT)
        .header("Origin", "https://www.reverso.net")
        .header("Referer", "https://www.reverso.net/")
        .header("Accept", "application/json, text/plain, */*")
        .timeout(Duration::from_secs(25))
        .json(&payload)
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: extract_error_message(&body),
        });
    }

    parse_reverso_translation_json(&body)
}

async fn call_free_cloud_reverso_with_retry(
    http: &reqwest::Client,
    endpoint: &str,
    input: &str,
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<String, AiSubtitleError> {
    let mut attempt: u32 = 0;
    let max_retries: u32 = 3;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        match call_free_cloud_reverso_once(http, endpoint, input).await {
            Ok(text) => return Ok(text),
            Err(AiSubtitleError::HttpStatus {
                status: status @ (429 | 502 | 503 | 504),
                ..
            }) if attempt < max_retries => {
                if status == 429 {
                    if let Some(cap) = rate_limit_cap {
                        drop_concurrency_aimd(cap);
                    }
                    if let Some(hits) = rate_limit_hits {
                        hits.fetch_add(1, Ordering::Relaxed);
                    }
                }
                attempt += 1;
                let backoff_ms = 400u64 * (1u64 << (attempt - 1));
                sleep_cancellable(Duration::from_millis(backoff_ms), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}

/// Translates a batch of cues via FreeCloud (Reverso Neural Context API) with rock-solid 1-to-1
/// alignment. If Reverso ever returns a mismatched line count on a multi-cue batch, automatically
/// bisects the batch in half (down to 1 cue) so zero subtitle timestamps can ever shift.
async fn translate_batch_free_cloud_reverso_with_cap(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    batch: &[IndexedCue],
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<HashMap<usize, String>, AiSubtitleError> {
    let endpoint = {
        let trimmed = backend.base_url.trim();
        if trimmed.is_empty() {
            FREE_CLOUD_REVERSO_URL
        } else {
            trimmed
        }
    };

    let mut out = HashMap::with_capacity(batch.len());
    let mut slots: HashMap<usize, Vec<(String, Option<String>)>> =
        HashMap::with_capacity(batch.len());
    let mut flat_items: Vec<(usize, usize, String)> = Vec::with_capacity(batch.len());
    for cue in batch {
        let turns = split_cue_speaker_turns(&cue.text);
        if turns.is_empty() {
            out.insert(cue.id, cue.text.clone());
        } else {
            let mut turn_slots = Vec::with_capacity(turns.len());
            for (turn_idx, turn_text) in turns.into_iter().enumerate() {
                turn_slots.push((turn_text.clone(), None));
                flat_items.push((cue.id, turn_idx, turn_text));
            }
            slots.insert(cue.id, turn_slots);
        }
    }

    if flat_items.is_empty() {
        return Ok(out);
    }

    let mut work_stack: Vec<&[(usize, usize, String)]> = vec![&flat_items[..]];
    while let Some(slice) = work_stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        if slice.is_empty() {
            continue;
        }

        let joined = slice
            .iter()
            .map(|(_, _, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let translated = call_free_cloud_reverso_with_retry(
            http,
            endpoint,
            &joined,
            cancel,
            rate_limit_cap,
            rate_limit_hits,
        )
        .await?;

        if slice.len() == 1 {
            let clean = normalize_translated_line(&translated);
            if !clean.is_empty() {
                if let Some(cue_slots) = slots.get_mut(&slice[0].0) {
                    if let Some(slot) = cue_slots.get_mut(slice[0].1) {
                        slot.1 = Some(clean);
                    }
                }
            }
            continue;
        }

        if let Some(aligned) = split_reverso_aligned_lines(&translated, slice.len()) {
            for ((cue_id, turn_idx, _), tr) in slice.iter().zip(aligned) {
                if let Some(cue_slots) = slots.get_mut(cue_id) {
                    if let Some(slot) = cue_slots.get_mut(*turn_idx) {
                        slot.1 = Some(tr);
                    }
                }
            }
        } else {
            // Line-count mismatch -> bisect cleanly into left & right halves (down to 1 line)
            let mid = slice.len() / 2;
            let (left, right) = slice.split_at(mid);
            work_stack.push(right);
            work_stack.push(left);
            sleep_cancellable(Duration::from_millis(60), cancel).await?;
        }
    }

    reassemble_speaker_turns(slots, &mut out);
    Ok(out)
}

#[cfg(test)]
async fn translate_batch_free_cloud_reverso(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    batch: &[IndexedCue],
    cancel: &AtomicBool,
) -> Result<HashMap<usize, String>, AiSubtitleError> {
    translate_batch_free_cloud_reverso_with_cap(http, backend, batch, cancel, None, None).await
}

/// Parses a Google Translate GTX JSON payload (`[[["translated", "orig", ...], ...], ...]`)
/// into normalized translated text while preserving `\n` line boundaries.
pub fn parse_google_gtx_translation_json(body: &str) -> Result<String, AiSubtitleError> {
    let val: Value = serde_json::from_str(body)
        .map_err(|e| AiSubtitleError::Parse(format!("Google Translate JSON hatası: {e}")))?;

    let segments = val
        .get(0)
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            AiSubtitleError::Parse("Google Translate yanıtında çeviri segmenti bulunamadı.".into())
        })?;

    let mut combined = String::new();
    for seg in segments {
        if let Some(piece) = seg.get(0).and_then(|v| v.as_str()) {
            combined.push_str(piece);
        }
    }

    let normalized = combined.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.trim().is_empty() {
        return Err(AiSubtitleError::Parse(
            "Google Translate boş çeviri döndürdü.".to_string(),
        ));
    }
    Ok(normalized)
}

const MOZHI_GOOGLE_FALLBACK_URL: &str = "https://mozhi.adminforge.de/api/translate";

/// Parses a Mozhi Google-proxy JSON payload (`{"translated-text": "..."}`) into normalized text.
pub fn parse_mozhi_translation_json(body: &str) -> Result<String, AiSubtitleError> {
    let val: Value = serde_json::from_str(body)
        .map_err(|e| AiSubtitleError::Parse(format!("Mozhi JSON hatası: {e}")))?;
    let text = val
        .get("translated-text")
        .or_else(|| val.get("translatedText"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    if text.trim().is_empty() {
        return Err(AiSubtitleError::Parse(
            "Yedek çeviri sunucusu boş yanıt döndürdü.".to_string(),
        ));
    }
    Ok(text)
}

async fn post_google_single_endpoint(
    http: &reqwest::Client,
    endpoint: &str,
    input: &str,
) -> Result<String, AiSubtitleError> {
    let form_body = format!("q={}", urlencoding::encode(input));
    let resp = http
        .post(endpoint)
        .header("User-Agent", FREE_CLOUD_DESKTOP_USER_AGENT)
        .header(
            "Content-Type",
            "application/x-www-form-urlencoded;charset=UTF-8",
        )
        .header("Accept", "application/json, text/plain, */*")
        .timeout(Duration::from_secs(15))
        .body(form_body)
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: extract_error_message(&body),
        });
    }

    parse_google_gtx_translation_json(&body)
}

async fn call_mozhi_google_fallback(
    http: &reqwest::Client,
    input: &str,
) -> Result<String, AiSubtitleError> {
    let url = format!(
        "{MOZHI_GOOGLE_FALLBACK_URL}?engine=google&from=en&to=tr&text={}",
        urlencoding::encode(input)
    );
    let resp = http
        .get(&url)
        .header("User-Agent", FREE_CLOUD_DESKTOP_USER_AGENT)
        .header("Accept", "application/json")
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;

    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: extract_error_message(&body),
        });
    }
    parse_mozhi_translation_json(&body)
}

async fn call_google_translate_gtx_once(
    http: &reqwest::Client,
    base_url: &str,
    input: &str,
) -> Result<String, AiSubtitleError> {
    let base = {
        let trimmed = base_url.trim();
        if trimmed.is_empty() {
            GOOGLE_TRANSLATE_GTX_URL
        } else {
            trimmed
        }
    };

    // Custom / mock localhost URL (used in offline unit tests) -> hit directly, no mirror hijack.
    let is_default_google = base == GOOGLE_TRANSLATE_GTX_URL
        || base.starts_with("https://translate.googleapis.com/translate_a/single");
    if !is_default_google {
        let endpoint = if base.contains("client=") {
            base.to_string()
        } else if base.contains('?') {
            format!("{base}&client=gtx&sl=en&tl=tr&dt=t")
        } else {
            format!("{base}?client=gtx&sl=en&tl=tr&dt=t")
        };
        return post_google_single_endpoint(http, &endpoint, input).await;
    }

    // Live Google Translate multi-mirror chain:
    // 1) client=at (separate quota bucket from synopsis client=gtx -> avoids IP HTTP 429!)
    // 2) client=gtx (classic fallback)
    // 3) mozhi.adminforge.de Google proxy (clean zero-429 mirror)
    // 4) Reverso Neural safety net if all Google mirrors are rate-limited on this IP
    let at_endpoint = format!("{GOOGLE_TRANSLATE_GTX_URL}?client=at&sl=en&tl=tr&dt=t");
    let first_err = match post_google_single_endpoint(http, &at_endpoint, input).await {
        Ok(ok) => return Ok(ok),
        Err(err) => err,
    };

    let gtx_endpoint = format!("{GOOGLE_TRANSLATE_GTX_URL}?client=gtx&sl=en&tl=tr&dt=t");
    if let Ok(ok) = post_google_single_endpoint(http, &gtx_endpoint, input).await {
        return Ok(ok);
    }

    if input.len() <= 2400 {
        if let Ok(ok) = call_mozhi_google_fallback(http, input).await {
            return Ok(ok);
        }
    }

    if let Ok(ok) = call_free_cloud_reverso_once(http, FREE_CLOUD_REVERSO_URL, input).await {
        return Ok(ok);
    }

    Err(first_err)
}

async fn call_google_translate_gtx_with_retry(
    http: &reqwest::Client,
    base_url: &str,
    input: &str,
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<String, AiSubtitleError> {
    let mut attempt: u32 = 0;
    let max_retries: u32 = 3;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        match call_google_translate_gtx_once(http, base_url, input).await {
            Ok(text) => return Ok(text),
            Err(AiSubtitleError::HttpStatus {
                status: status @ (429 | 502 | 503 | 504),
                ..
            }) if attempt < max_retries => {
                if status == 429 {
                    if let Some(cap) = rate_limit_cap {
                        drop_concurrency_aimd(cap);
                    }
                    if let Some(hits) = rate_limit_hits {
                        hits.fetch_add(1, Ordering::Relaxed);
                    }
                }
                attempt += 1;
                let backoff_ms = 300u64 * (1u64 << (attempt - 1));
                sleep_cancellable(Duration::from_millis(backoff_ms), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}

async fn translate_batch_google_translate_with_cap(
    http: &reqwest::Client,
    cues: &[IndexedCue],
    base_url_override: Option<&str>,
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<HashMap<usize, String>, AiSubtitleError> {
    let base_url = base_url_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(GOOGLE_TRANSLATE_GTX_URL);

    let mut out = HashMap::with_capacity(cues.len());
    let mut slots: HashMap<usize, Vec<(String, Option<String>)>> =
        HashMap::with_capacity(cues.len());
    let mut flat_items: Vec<(usize, usize, String)> = Vec::with_capacity(cues.len());
    for cue in cues {
        let turns = split_cue_speaker_turns(&cue.text);
        if turns.is_empty() {
            out.insert(cue.id, cue.text.clone());
        } else {
            let mut turn_slots = Vec::with_capacity(turns.len());
            for (turn_idx, turn_text) in turns.into_iter().enumerate() {
                turn_slots.push((turn_text.clone(), None));
                flat_items.push((cue.id, turn_idx, turn_text));
            }
            slots.insert(cue.id, turn_slots);
        }
    }

    if flat_items.is_empty() {
        return Ok(out);
    }

    let mut work_stack: Vec<&[(usize, usize, String)]> = vec![&flat_items[..]];
    while let Some(slice) = work_stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        if slice.is_empty() {
            continue;
        }

        let joined = slice
            .iter()
            .map(|(_, _, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("\n");

        let translated = call_google_translate_gtx_with_retry(
            http,
            base_url,
            &joined,
            cancel,
            rate_limit_cap,
            rate_limit_hits,
        )
        .await?;

        if slice.len() == 1 {
            let clean = normalize_translated_line(&translated);
            if !clean.is_empty() {
                if let Some(cue_slots) = slots.get_mut(&slice[0].0) {
                    if let Some(slot) = cue_slots.get_mut(slice[0].1) {
                        slot.1 = Some(clean);
                    }
                }
            }
            continue;
        }

        if let Some(aligned) = split_reverso_aligned_lines(&translated, slice.len()) {
            for ((cue_id, turn_idx, _), tr) in slice.iter().zip(aligned) {
                if let Some(cue_slots) = slots.get_mut(cue_id) {
                    if let Some(slot) = cue_slots.get_mut(*turn_idx) {
                        slot.1 = Some(tr);
                    }
                }
            }
        } else {
            let mid = slice.len() / 2;
            let (left, right) = slice.split_at(mid);
            work_stack.push(right);
            work_stack.push(left);
            sleep_cancellable(Duration::from_millis(50), cancel).await?;
        }
    }

    reassemble_speaker_turns(slots, &mut out);
    Ok(out)
}

/// Translates a batch of subtitle cues via opt-in Google Translate GTX with strict 1-to-1 cue
/// alignment: collapses internal cue newlines before joining with `\n` and automatically bisects
/// on any line-count mismatch so subtitle timestamps never drift.
pub async fn translate_batch_google_translate(
    http: &reqwest::Client,
    cues: &[IndexedCue],
    base_url_override: Option<&str>,
    cancel: &AtomicBool,
) -> Result<HashMap<usize, String>, AiSubtitleError> {
    translate_batch_google_translate_with_cap(http, cues, base_url_override, cancel, None, None)
        .await
}

async fn invoke_llm_raw(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    system_prompt: &str,
    user_prompt: &str,
    use_json_mode: bool,
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<String, AiSubtitleError> {
    let mut attempt: u32 = 0;
    let max_retries: u32 = 3;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }

        if backend.provider == AiSubtitleProvider::BuiltinLocal {
            touch_local_ai_activity();
        }

        let res = match backend.provider {
            AiSubtitleProvider::FreeCloud => {
                call_free_cloud_reverso_once(http, &backend.base_url, user_prompt).await
            }
            AiSubtitleProvider::GoogleTranslate => {
                call_google_translate_gtx_once(http, &backend.base_url, user_prompt).await
            }
            AiSubtitleProvider::Ollama => {
                call_ollama_chat(http, backend, system_prompt, user_prompt).await
            }
            AiSubtitleProvider::Gemini => {
                call_gemini_generate(http, backend, system_prompt, user_prompt, use_json_mode).await
            }
            AiSubtitleProvider::BuiltinLocal
            | AiSubtitleProvider::Groq
            | AiSubtitleProvider::OpenRouter
            | AiSubtitleProvider::OpenAiCompatible
            | AiSubtitleProvider::Auto => {
                if use_json_mode {
                    match call_openai_compatible_chat(
                        http,
                        backend,
                        system_prompt,
                        user_prompt,
                        true,
                    )
                    .await
                    {
                        Err(AiSubtitleError::HttpStatus { status: 400, .. }) => {
                            // Automatic single retry without response_format for servers/models that reject json_object
                            call_openai_compatible_chat(
                                http,
                                backend,
                                system_prompt,
                                user_prompt,
                                false,
                            )
                            .await
                        }
                        other => other,
                    }
                } else {
                    call_openai_compatible_chat(http, backend, system_prompt, user_prompt, false)
                        .await
                }
            }
        };

        if backend.provider == AiSubtitleProvider::BuiltinLocal {
            touch_local_ai_activity();
        }

        match res {
            Ok(text) => return Ok(text),
            Err(AiSubtitleError::HttpStatus {
                status: status @ (429 | 502 | 503 | 504),
                message,
            }) if attempt < max_retries => {
                if status == 429 {
                    if let Some(cap) = rate_limit_cap {
                        drop_concurrency_aimd(cap);
                    }
                    if let Some(hits) = rate_limit_hits {
                        hits.fetch_add(1, Ordering::Relaxed);
                    }
                }
                attempt += 1;
                let backoff_ms = 400u64 * (1u64 << (attempt - 1));
                let _ = message;
                sleep_cancellable(Duration::from_millis(backoff_ms), cancel).await?;
            }
            Err(err) => return Err(err),
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn translate_batch_with_retry(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    batch: &[IndexedCue],
    media_ctx: &MediaSubtitleContext,
    glossary: &[String],
    prev_en_context: &[String],
    rolling_context: &[(String, String)],
    tone: AiSubtitleTone,
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<HashMap<usize, String>, AiSubtitleError> {
    if backend.provider == AiSubtitleProvider::FreeCloud {
        return translate_batch_free_cloud_reverso_with_cap(
            http,
            backend,
            batch,
            cancel,
            rate_limit_cap,
            rate_limit_hits,
        )
        .await;
    }
    if backend.provider == AiSubtitleProvider::GoogleTranslate {
        let base_override = {
            let trimmed = backend.base_url.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed)
            }
        };
        return translate_batch_google_translate_with_cap(
            http,
            batch,
            base_override,
            cancel,
            rate_limit_cap,
            rate_limit_hits,
        )
        .await;
    }

    let expected_ids: Vec<usize> = batch.iter().map(|c| c.id).collect();
    let compact_mode = uses_compact_line_protocol(backend.provider);
    let (system_prompt, user_prompt, use_json_mode) = if compact_mode {
        (
            build_compact_system_prompt(tone),
            build_compact_user_prompt_with_glossary(batch, media_ctx, prev_en_context, glossary),
            false,
        )
    } else {
        (
            build_system_prompt(tone),
            build_user_prompt_with_glossary(batch, media_ctx, rolling_context, glossary),
            true,
        )
    };

    let raw = invoke_llm_raw(
        http,
        backend,
        &system_prompt,
        &user_prompt,
        use_json_mode,
        cancel,
        rate_limit_cap,
        rate_limit_hits,
    )
    .await?;
    let mut mapped = parse_ai_batch_response(&raw, &expected_ids);

    // Targeted 1-time retry for any missing/empty cue IDs in this batch
    let missing: Vec<IndexedCue> = batch
        .iter()
        .filter(|c| {
            mapped
                .get(&c.id)
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
        })
        .cloned()
        .collect();

    if !missing.is_empty() && !cancel.load(Ordering::Relaxed) {
        let missing_ids: Vec<usize> = missing.iter().map(|c| c.id).collect();
        let retry_prompt = if compact_mode {
            build_compact_user_prompt_with_glossary(&missing, media_ctx, prev_en_context, glossary)
        } else {
            build_user_prompt_with_glossary(&missing, media_ctx, rolling_context, glossary)
        };
        if let Ok(retry_raw) = invoke_llm_raw(
            http,
            backend,
            &system_prompt,
            &retry_prompt,
            use_json_mode,
            cancel,
            rate_limit_cap,
            rate_limit_hits,
        )
        .await
        {
            let recovered = parse_ai_batch_response(&retry_raw, &missing_ids);
            for (id, tr) in recovered {
                if !tr.trim().is_empty() {
                    mapped.insert(id, tr);
                }
            }
        }
    }

    Ok(mapped)
}

// ============================================================================
// DEDUPLICATION, PRIORITY BATCHING, PARALLEL PIPELINE & ATOMIC DISK CACHE
// ============================================================================

/// Collapses identical non-empty trimmed cue texts across the entire episode into unique
/// representative `IndexedCue`s, choosing as representative the earliest occurrence whose
/// `end_sec >= priority_time_sec` (or the earliest occurrence overall if none are at/after the
/// cursor) so repeated lines like `"Yes."` / `"Wait."` translate immediately in Batch 0 when
/// resuming mid-episode.
pub fn deduplicate_cues_for_translation_with_priority(
    cues: &[SubtitleCue],
    priority_time_sec: Option<f64>,
) -> (Vec<IndexedCue>, HashMap<usize, Vec<usize>>) {
    let cursor = priority_time_sec.filter(|t| t.is_finite() && *t > 1.0);
    let mut groups: Vec<(String, Vec<(usize, &SubtitleCue)>)> = Vec::new();
    let mut text_to_group: HashMap<String, usize> = HashMap::new();

    for (idx, cue) in cues.iter().enumerate() {
        let trimmed = cue.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cue_id = idx + 1;
        if let Some(&g_idx) = text_to_group.get(trimmed) {
            groups[g_idx].1.push((cue_id, cue));
        } else {
            let g_idx = groups.len();
            text_to_group.insert(trimmed.to_string(), g_idx);
            groups.push((trimmed.to_string(), vec![(cue_id, cue)]));
        }
    }

    let mut unique_cues = Vec::with_capacity(groups.len());
    let mut fanout_map: HashMap<usize, Vec<usize>> = HashMap::with_capacity(groups.len());

    for (_, occurrences) in groups {
        let (rep_id, rep_cue) = match cursor {
            Some(t) => occurrences
                .iter()
                .find(|(_, c)| c.end_sec >= t)
                .copied()
                .unwrap_or(occurrences[0]),
            None => occurrences[0],
        };
        let all_ids: Vec<usize> = occurrences.iter().map(|(id, _)| *id).collect();
        unique_cues.push(IndexedCue {
            id: rep_id,
            start_sec: rep_cue.start_sec,
            end_sec: rep_cue.end_sec,
            text: rep_cue.text.clone(),
        });
        fanout_map.insert(rep_id, all_ids);
    }

    unique_cues.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec).then_with(|| a.id.cmp(&b.id)));
    (unique_cues, fanout_map)
}

/// Collapses identical non-empty trimmed cue texts across the entire episode into unique
/// representative `IndexedCue`s, returning `(unique_cues, fanout_map)` where
/// `fanout_map[representative_id]` holds EVERY `1-based` cue ID sharing that exact trimmed text.
pub fn deduplicate_cues_for_translation(
    cues: &[SubtitleCue],
) -> (Vec<IndexedCue>, HashMap<usize, Vec<usize>>) {
    deduplicate_cues_for_translation_with_priority(cues, None)
}

/// Orders unique cues around the user's playback cursor (`priority_time_sec`):
/// - Finds the first cue whose `end_sec >= priority_time_sec` (defaults to index 0 when `None` or `<= 1.0`).
/// - **Batch 0 (`<= first_batch_size`)**: starts immediately at that scene for ~1s first subtitles.
/// - **Batches `1..K`**: ripple forward from `priority_time_sec` to the end of the episode.
/// - **Batches `K+1..N`**: backfill earlier cues (`00:00..priority_time_sec`).
pub fn build_priority_batches(
    unique_cues: &[IndexedCue],
    priority_time_sec: Option<f64>,
    first_batch_size: usize,
    steady_batch_size: usize,
) -> Vec<Vec<IndexedCue>> {
    if unique_cues.is_empty() {
        return Vec::new();
    }

    let steady = steady_batch_size.max(1);
    let first_cap = first_batch_size.max(1).min(steady);

    let pivot = match priority_time_sec {
        Some(t) if t.is_finite() && t > 1.0 => unique_cues
            .iter()
            .position(|c| c.end_sec >= t)
            .unwrap_or(0),
        _ => 0,
    };

    let mut batches = Vec::new();

    // Forward wave starting at playback cursor (Batch 0 fast-start + steady forward chunks)
    let forward = &unique_cues[pivot..];
    if !forward.is_empty() {
        let split_at = first_cap.min(forward.len());
        batches.push(forward[..split_at].to_vec());
        let mut pos = split_at;
        while pos < forward.len() {
            let end = (pos + steady).min(forward.len());
            batches.push(forward[pos..end].to_vec());
            pos = end;
        }
    }

    // Backfill earlier cues (0..pivot) in steady chunks
    let earlier = &unique_cues[..pivot];
    let mut pos = 0usize;
    while pos < earlier.len() {
        let end = (pos + steady).min(earlier.len());
        batches.push(earlier[pos..end].to_vec());
        pos = end;
    }

    batches
}

/// Returns `(first_batch_size, steady_batch_size)` tuned per backend for fast-start + high throughput.
pub fn provider_batch_caps(
    provider: AiSubtitleProvider,
    cfg_batch_size: usize,
) -> (usize, usize) {
    match provider {
        AiSubtitleProvider::Gemini => (12, 80),
        AiSubtitleProvider::OpenRouter | AiSubtitleProvider::OpenAiCompatible => (12, 70),
        AiSubtitleProvider::Groq => (12, 50),
        AiSubtitleProvider::GoogleTranslate => (
            GOOGLE_TRANSLATE_FIRST_BATCH_SIZE,
            GOOGLE_TRANSLATE_STEADY_BATCH_SIZE,
        ),
        AiSubtitleProvider::FreeCloud => (
            FREE_CLOUD_FIRST_BATCH_SIZE,
            FREE_CLOUD_STEADY_BATCH_SIZE,
        ),
        AiSubtitleProvider::BuiltinLocal => (
            BUILTIN_LOCAL_FIRST_BATCH_SIZE,
            BUILTIN_LOCAL_STEADY_BATCH_SIZE,
        ),
        AiSubtitleProvider::Ollama | AiSubtitleProvider::Auto => (12, cfg_batch_size.clamp(15, 60)),
    }
}

/// Returns the bounded parallel wave concurrency cap per backend.
pub fn provider_max_concurrency(provider: AiSubtitleProvider) -> usize {
    match provider {
        AiSubtitleProvider::Gemini => 5,
        AiSubtitleProvider::OpenRouter | AiSubtitleProvider::OpenAiCompatible => 5,
        AiSubtitleProvider::FreeCloud | AiSubtitleProvider::GoogleTranslate => 4,
        AiSubtitleProvider::Groq => 3,
        AiSubtitleProvider::BuiltinLocal | AiSubtitleProvider::Ollama => 2,
        AiSubtitleProvider::Auto => 4,
    }
}

fn preceding_en_context(
    cues_en: &[SubtitleCue],
    batch: &[IndexedCue],
    max_lines: usize,
) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let Some(first) = batch.first() else {
        return Vec::new();
    };
    let first_idx = first.id.saturating_sub(1);
    if first_idx == 0 {
        return Vec::new();
    }
    let start = first_idx.saturating_sub(max_lines);
    cues_en[start..first_idx]
        .iter()
        .map(|c| c.text.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

async fn await_next_or_cancel<Fut>(
    in_flight: &mut FuturesUnordered<Fut>,
    cancel: &AtomicBool,
) -> Result<Option<Fut::Output>, AiSubtitleError>
where
    Fut: std::future::Future,
{
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        tokio::select! {
            biased;
            item = in_flight.next() => return Ok(item),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_single_batch_with_failover(
    http: &reqwest::Client,
    primary_backend: &ResolvedAiBackend,
    google_fallback: &ResolvedAiBackend,
    allow_auto_google_fallback: bool,
    google_failover_active: &AtomicBool,
    batch: &[IndexedCue],
    media_ctx: &MediaSubtitleContext,
    glossary: &[String],
    prev_en_context: &[String],
    rolling_ctx: &[(String, String)],
    tone: AiSubtitleTone,
    cancel: &AtomicBool,
    rate_limit_cap: Option<&AtomicUsize>,
    rate_limit_hits: Option<&AtomicUsize>,
) -> Result<HashMap<usize, String>, AiSubtitleError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(AiSubtitleError::Cancelled);
    }

    let using_fallback = google_failover_active.load(Ordering::Relaxed);
    let backend = if using_fallback {
        google_fallback
    } else {
        primary_backend
    };

    if backend.provider == AiSubtitleProvider::BuiltinLocal {
        touch_local_ai_activity();
    }

    match translate_batch_with_retry(
        http,
        backend,
        batch,
        media_ctx,
        glossary,
        prev_en_context,
        rolling_ctx,
        tone,
        cancel,
        rate_limit_cap,
        rate_limit_hits,
    )
    .await
    {
        Ok(map) => Ok(map),
        Err(err)
            if !err.is_cancelled()
                && allow_auto_google_fallback
                && !using_fallback
                && primary_backend.provider == AiSubtitleProvider::FreeCloud =>
        {
            log::warn!(
                "Auto FreeCloud (Reverso) batch failed ({err}); seamlessly switching parallel workers to Google Translate GTX"
            );
            google_failover_active.store(true, Ordering::Relaxed);
            translate_batch_with_retry(
                http,
                google_fallback,
                batch,
                media_ctx,
                glossary,
                prev_en_context,
                rolling_ctx,
                tone,
                cancel,
                rate_limit_cap,
                rate_limit_hits,
            )
            .await
        }
        Err(err) => Err(err),
    }
}

/// Splits cues into a fast-start Batch 0 (`<= first_batch_size` cues) followed by steady
/// batches of `steady_batch_size` cues.
pub fn build_fast_start_batches_with_caps(
    cues: &[SubtitleCue],
    first_batch_size: usize,
    steady_batch_size: usize,
) -> Vec<Vec<IndexedCue>> {
    if cues.is_empty() {
        return Vec::new();
    }
    let steady = steady_batch_size.clamp(1, 60);
    let first_cap = first_batch_size.clamp(1, 60).min(steady);

    let indexed: Vec<IndexedCue> = cues
        .iter()
        .enumerate()
        .map(|(i, c)| IndexedCue {
            id: i + 1,
            start_sec: c.start_sec,
            end_sec: c.end_sec,
            text: c.text.clone(),
        })
        .collect();

    let mut batches = Vec::new();
    let split_at = first_cap.min(indexed.len());
    batches.push(indexed[..split_at].to_vec());

    let mut pos = split_at;
    while pos < indexed.len() {
        let end = (pos + steady).min(indexed.len());
        batches.push(indexed[pos..end].to_vec());
        pos = end;
    }
    batches
}

/// Splits cues into a fast-start Batch 0 (`<= 15` cues so Turkish subtitles hit screen in ~2-4s)
/// followed by steady batches of `steady_batch_size.clamp(10, 60)` cues.
pub fn build_fast_start_batches(
    cues: &[SubtitleCue],
    steady_batch_size: usize,
) -> Vec<Vec<IndexedCue>> {
    let steady = steady_batch_size.clamp(10, 60);
    build_fast_start_batches_with_caps(cues, FAST_START_BATCH_SIZE.min(steady), steady)
}

fn write_file_atomic(path: &Path, content: &str) -> Result<(), AiSubtitleError> {
    write_file_atomic_win32(path, content.as_bytes())
        .map_err(|e| AiSubtitleError::Network(format!("Altyazı dosyası atomik yazılamadı: {e}")))
}

/// Enforces bounded LRU disk cache caps (`max_files` & `max_bytes`) in `cache_dir`, evicting
/// oldest-modified `.vtt` files first while protecting `keep_paths`.
pub fn enforce_ai_cache_limits(
    cache_dir: &Path,
    max_files: usize,
    max_bytes: u64,
    keep_paths: &[&Path],
) {
    let Ok(rd) = fs::read_dir(cache_dir) else {
        return;
    };
    let mut entries: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for entry in rd.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_vtt = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("vtt"))
            .unwrap_or(false);
        if !is_vtt {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            let size = meta.len();
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(size);
            entries.push((path, modified, size));
        }
    }

    if entries.len() <= max_files && total_bytes <= max_bytes {
        return;
    }

    // Oldest modified first for LRU eviction.
    entries.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let mut remaining_files = entries.len();
    for (path, _, size) in entries {
        if remaining_files <= max_files && total_bytes <= max_bytes {
            break;
        }
        if keep_paths.iter().any(|kp| *kp == path.as_path()) {
            continue;
        }
        if fs::remove_file(&path).is_ok() {
            remaining_files = remaining_files.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

struct PartialCleanupGuard {
    paths: Vec<PathBuf>,
}

impl Drop for PartialCleanupGuard {
    fn drop(&mut self) {
        for p in &self.paths {
            let _ = fs::remove_file(p);
        }
    }
}

fn live_rolling_context_for_batch(
    completed: &BTreeMap<usize, (String, String)>,
    batch: &[IndexedCue],
    ctx_window: usize,
) -> Vec<(String, String)> {
    if ctx_window == 0 || completed.is_empty() {
        return Vec::new();
    }
    let first_id = batch.first().map(|c| c.id).unwrap_or(0);
    let mut prev: Vec<(String, String)> = completed
        .range(..first_id)
        .rev()
        .take(ctx_window)
        .map(|(_, pair)| pair.clone())
        .collect();
    if prev.is_empty() {
        prev = completed
            .iter()
            .rev()
            .take(ctx_window)
            .map(|(_, pair)| pair.clone())
            .collect();
    }
    prev.reverse();
    prev
}

#[allow(clippy::too_many_arguments)]
async fn translate_cues_with_resolved_backend_in_dir_with_hints<F>(
    http: &reqwest::Client,
    backend: ResolvedAiBackend,
    cfg: &AiSubtitleConfig,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    hints: &AiTranslateHints,
    _source_key: &str,
    generate_dual: bool,
    priority_time_sec: Option<f64>,
    cancel: Arc<AtomicBool>,
    cache_dir: &Path,
    mut on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    if cues_en.is_empty() {
        return Err(AiSubtitleError::EmptySubtitles);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(AiSubtitleError::Cancelled);
    }

    let total_cues = cues_en.len();
    let content_hash = hash_cues_content(cues_en);
    let sdh_tag = if hints.strip_sdh { "nosdh" } else { "raw" };
    let make_cache_hash = |backend_tag: &str| -> String {
        hash_subtitle_key(&format!(
            "v2|{}|{}|{}|{}",
            content_hash,
            backend_tag,
            cfg.tone.id_str(),
            sdh_tag
        ))
    };

    let allow_auto_google_fallback = cfg.provider == AiSubtitleProvider::Auto
        && backend.provider == AiSubtitleProvider::FreeCloud
        && backend.base_url.trim() == FREE_CLOUD_REVERSO_URL;
    let google_fallback = Arc::new(ResolvedAiBackend {
        provider: AiSubtitleProvider::GoogleTranslate,
        base_url: GOOGLE_TRANSLATE_GTX_URL.to_string(),
        api_key: None,
        model: GOOGLE_TRANSLATE_MODEL_ID.to_string(),
        provider_label: "Google Translate".to_string(),
    });

    // Check persistent content-hashed disk cache (primary backend, plus Google fallback if Auto)
    let mut cache_probe_backends: Vec<&ResolvedAiBackend> = vec![&backend];
    if allow_auto_google_fallback {
        cache_probe_backends.push(google_fallback.as_ref());
    }
    for cand_backend in cache_probe_backends {
        let ch = make_cache_hash(&cand_backend.cache_tag());
        let tr_path = cache_dir.join(format!("{ch}_tr.vtt"));
        let dual_path = cache_dir.join(format!("{ch}_dual.vtt"));
        if tr_path.is_file() {
            if let Ok(existing_raw) = fs::read_to_string(&tr_path) {
                let parsed_tr = parse_subtitle_cues(&existing_raw);
                if !parsed_tr.is_empty() {
                    let dual_opt = if generate_dual {
                        if !dual_path.is_file() {
                            let _ = write_file_atomic(
                                &dual_path,
                                &cues_to_dual_vtt(&parsed_tr, cues_en),
                            );
                        }
                        Some(dual_path)
                    } else {
                        None
                    };
                    let progress = AiTranslationProgress {
                        job_id,
                        translated_cues: total_cues,
                        total_cues,
                        percent: 100,
                        provider_label: cand_backend.provider_label.clone(),
                        model: cand_backend.model.clone(),
                        vtt_path: tr_path,
                        dual_vtt_path: dual_opt,
                        is_partial: false,
                        from_cache: true,
                    };
                    on_progress(progress.clone());
                    return Ok(progress);
                }
            }
        }
    }

    let primary_cache_hash = make_cache_hash(&backend.cache_tag());
    let partial_tr_path = cache_dir.join(format!("{primary_cache_hash}_partial_{job_id}_tr.vtt"));
    let partial_dual_path =
        cache_dir.join(format!("{primary_cache_hash}_partial_{job_id}_dual.vtt"));
    let _partial_cleanup = PartialCleanupGuard {
        paths: vec![partial_tr_path.clone(), partial_dual_path.clone()],
    };

    // 0. Smart SDH pre-cleanup (with whole-file empty-after-strip fallback safety!)
    let prepared_cues: Vec<SubtitleCue> = if hints.strip_sdh {
        let cleaned: Vec<SubtitleCue> = cues_en
            .iter()
            .map(|c| SubtitleCue {
                start_sec: c.start_sec,
                end_sec: c.end_sec,
                text: clean_sdh_text(&c.text),
            })
            .collect();
        let has_any_non_empty = cleaned.iter().any(|c| !c.text.trim().is_empty());
        if has_any_non_empty {
            cleaned
        } else {
            cues_en.to_vec()
        }
    } else {
        cues_en.to_vec()
    };

    // Zero-latency proper-noun glossary pre-pass (< 1ms)
    let title_for_glossary = hints
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let t = media_ctx.title.trim();
            if t.is_empty() {
                None
            } else {
                Some(t)
            }
        });
    let glossary = Arc::new(extract_proper_noun_glossary(
        &prepared_cues,
        title_for_glossary,
        &hints.cast_names,
    ));

    // 1. Whole-episode exact-string deduplication with playback-cursor representative priority
    let (unique_cues, fanout_map) =
        deduplicate_cues_for_translation_with_priority(&prepared_cues, priority_time_sec);
    if unique_cues.is_empty() {
        let final_tr_path = cache_dir.join(format!("{primary_cache_hash}_tr.vtt"));
        let final_dual_path = cache_dir.join(format!("{primary_cache_hash}_dual.vtt"));
        let tr_vtt = cues_to_vtt(cues_en);
        write_file_atomic(&final_tr_path, &tr_vtt)?;
        let dual_opt = if generate_dual {
            let dual_vtt = cues_to_dual_vtt(cues_en, cues_en);
            write_file_atomic(&final_dual_path, &dual_vtt)?;
            Some(final_dual_path)
        } else {
            None
        };
        let done = AiTranslationProgress {
            job_id,
            translated_cues: total_cues,
            total_cues,
            percent: 100,
            provider_label: backend.provider_label,
            model: backend.model,
            vtt_path: final_tr_path,
            dual_vtt_path: dual_opt,
            is_partial: false,
            from_cache: false,
        };
        on_progress(done.clone());
        return Ok(done);
    }

    // 2. Playback-cursor priority batch ordering + smart steady batch sizes
    let (first_cap, steady_cap) = provider_batch_caps(backend.provider, cfg.batch_size);
    let batches = build_priority_batches(&unique_cues, priority_time_sec, first_cap, steady_cap);
    let total_batches = batches.len();

    let fanout_total: usize = fanout_map.values().map(Vec::len).sum();
    let mut translated_so_far: usize = total_cues.saturating_sub(fanout_total);
    let mut working_cues: Vec<SubtitleCue> = prepared_cues.clone();
    let ctx_window = cfg.context_window.clamp(0, 6);

    let max_concurrency = provider_max_concurrency(backend.provider);
    let active_limit = Arc::new(AtomicUsize::new(max_concurrency));
    let rate_limit_hits = Arc::new(AtomicUsize::new(0));

    let google_failover_active = Arc::new(AtomicBool::new(false));
    let primary_backend = Arc::new(backend);

    // Live completed-cue context map so every newly spawned Phase 2 batch gets the closest
    // already-translated preceding dialogue pairs (never frozen at Batch 0!).
    let mut completed_ctx: BTreeMap<usize, (String, String)> = BTreeMap::new();
    let mut fallback_batches: usize = 0;

    let apply_and_fanout = |working: &mut [SubtitleCue],
                            translated_count: &mut usize,
                            completed_map: &mut BTreeMap<usize, (String, String)>,
                            batch: &[IndexedCue],
                            translated_map: &HashMap<usize, String>|
     -> bool {
        let mut translated_in_batch = 0usize;
        for cue in batch {
            let translated_opt = translated_map
                .get(&cue.id)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty());
            let final_text = if let Some(tr) = translated_opt {
                translated_in_batch += 1;
                completed_map.insert(cue.id, (cue.text.clone(), tr.to_string()));
                tr.to_string()
            } else {
                cue.text.clone()
            };

            if let Some(ids) = fanout_map.get(&cue.id) {
                for &target_id in ids {
                    if let Some(slot) = working.get_mut(target_id.saturating_sub(1)) {
                        slot.text = final_text.clone();
                    }
                }
                *translated_count = (*translated_count + ids.len()).min(total_cues);
            } else {
                if let Some(slot) = working.get_mut(cue.id.saturating_sub(1)) {
                    slot.text = final_text;
                }
                *translated_count = (*translated_count + 1).min(total_cues);
            }
        }
        // Returns true if this batch fell back to untranslated raw English (>50% missing).
        !batch.is_empty() && translated_in_batch * 2 < batch.len()
    };

    let current_backend = || -> &ResolvedAiBackend {
        if google_failover_active.load(Ordering::Relaxed) {
            google_fallback.as_ref()
        } else {
            primary_backend.as_ref()
        }
    };

    let finalize_output = |working: &[SubtitleCue],
                           winning_backend: &ResolvedAiBackend,
                           fallback_cnt: usize,
                           total_b: usize|
     -> Result<AiTranslationProgress, AiSubtitleError> {
        let tr_vtt = cues_to_vtt(working);
        let dual_vtt = if generate_dual {
            Some(cues_to_dual_vtt(working, cues_en))
        } else {
            None
        };

        let winning_hash = make_cache_hash(&winning_backend.cache_tag());
        let too_many_fallbacks = fallback_cnt * 10 > total_b;

        let (out_tr_path, out_dual_path) = if too_many_fallbacks {
            // NEVER pollute persistent final cache when >10% of batches fell back to raw English!
            let eph_tr = cache_dir.join(format!("{winning_hash}_uncached_{job_id}_tr.vtt"));
            write_file_atomic(&eph_tr, &tr_vtt)?;
            let eph_dual = if let Some(ref dual_content) = dual_vtt {
                let p = cache_dir.join(format!("{winning_hash}_uncached_{job_id}_dual.vtt"));
                write_file_atomic(&p, dual_content)?;
                Some(p)
            } else {
                None
            };
            (eph_tr, eph_dual)
        } else {
            let final_tr = cache_dir.join(format!("{winning_hash}_tr.vtt"));
            write_file_atomic(&final_tr, &tr_vtt)?;
            let final_dual = if let Some(ref dual_content) = dual_vtt {
                let p = cache_dir.join(format!("{winning_hash}_dual.vtt"));
                write_file_atomic(&p, dual_content)?;
                Some(p)
            } else {
                None
            };
            let mut keep: Vec<&Path> = vec![final_tr.as_path()];
            if let Some(ref dp) = final_dual {
                keep.push(dp.as_path());
            }
            enforce_ai_cache_limits(cache_dir, AI_CACHE_MAX_FILES, AI_CACHE_MAX_BYTES, &keep);
            (final_tr, final_dual)
        };

        Ok(AiTranslationProgress {
            job_id,
            translated_cues: total_cues,
            total_cues,
            percent: 100,
            provider_label: winning_backend.provider_label.clone(),
            model: winning_backend.model.clone(),
            vtt_path: out_tr_path,
            dual_vtt_path: out_dual_path,
            is_partial: false,
            from_cache: false,
        })
    };

    // 3. Phase 1: Fast-Start Batch 0 (current playback cursor -> first subtitles in ~0.8-1.2s!)
    let mut batch_iter = batches.into_iter();
    let Some(batch0) = batch_iter.next() else {
        return Err(AiSubtitleError::EmptySubtitles);
    };
    let prev_en_0 = preceding_en_context(&prepared_cues, &batch0, 2);
    let translated_map_0 = run_single_batch_with_failover(
        http,
        &primary_backend,
        &google_fallback,
        allow_auto_google_fallback,
        &google_failover_active,
        &batch0,
        media_ctx,
        &glossary,
        &prev_en_0,
        &[],
        cfg.tone,
        &cancel,
        Some(&active_limit),
        Some(&rate_limit_hits),
    )
    .await?;

    if cancel.load(Ordering::Relaxed) {
        return Err(AiSubtitleError::Cancelled);
    }

    if apply_and_fanout(
        &mut working_cues,
        &mut translated_so_far,
        &mut completed_ctx,
        &batch0,
        &translated_map_0,
    ) {
        fallback_batches += 1;
    }
    let mut completed_batches = 1usize;

    {
        let is_last = completed_batches == total_batches;
        if is_last {
            let final_progress = finalize_output(
                &working_cues,
                current_backend(),
                fallback_batches,
                total_batches,
            )?;
            on_progress(final_progress.clone());
            return Ok(final_progress);
        }

        let percent = ((translated_so_far * 100) / total_cues).clamp(1, 99) as u8;
        let active_b = current_backend();
        let tr_vtt = cues_to_vtt(&working_cues);
        let dual_vtt = if generate_dual {
            Some(cues_to_dual_vtt(&working_cues, cues_en))
        } else {
            None
        };

        write_file_atomic(&partial_tr_path, &tr_vtt)?;
        let dual_path_opt = if let Some(ref dual_content) = dual_vtt {
            write_file_atomic(&partial_dual_path, dual_content)?;
            Some(partial_dual_path.clone())
        } else {
            None
        };
        on_progress(AiTranslationProgress {
            job_id,
            translated_cues: translated_so_far,
            total_cues,
            percent,
            provider_label: active_b.provider_label.clone(),
            model: active_b.model.clone(),
            vtt_path: partial_tr_path.clone(),
            dual_vtt_path: dual_path_opt,
            is_partial: true,
            from_cache: false,
        });
    }

    // 4. Phase 2: Bounded-Concurrency Parallel Waves (FuturesUnordered + Adaptive 429 AIMD)
    let mut in_flight = FuturesUnordered::new();
    let mut last_seen_429_hits = rate_limit_hits.load(Ordering::Relaxed);
    let mut clean_streak = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }

        let limit = active_limit.load(Ordering::Relaxed).max(1);
        while in_flight.len() < limit {
            let Some(batch) = batch_iter.next() else {
                break;
            };
            if cancel.load(Ordering::Relaxed) {
                return Err(AiSubtitleError::Cancelled);
            }
            let prev_en = preceding_en_context(&prepared_cues, &batch, 2);
            let rolling_c = if ctx_window > 0 && !uses_compact_line_protocol(primary_backend.provider)
            {
                live_rolling_context_for_batch(&completed_ctx, &batch, ctx_window)
            } else {
                Vec::new()
            };
            let http_c = http.clone();
            let primary_c = Arc::clone(&primary_backend);
            let fallback_c = Arc::clone(&google_fallback);
            let failover_c = Arc::clone(&google_failover_active);
            let media_c = media_ctx.clone();
            let glossary_c = Arc::clone(&glossary);
            let cancel_c = Arc::clone(&cancel);
            let limit_c = Arc::clone(&active_limit);
            let hits_c = Arc::clone(&rate_limit_hits);
            let tone = cfg.tone;

            in_flight.push(async move {
                let res = run_single_batch_with_failover(
                    &http_c,
                    &primary_c,
                    &fallback_c,
                    allow_auto_google_fallback,
                    &failover_c,
                    &batch,
                    &media_c,
                    &glossary_c,
                    &prev_en,
                    &rolling_c,
                    tone,
                    &cancel_c,
                    Some(&limit_c),
                    Some(&hits_c),
                )
                .await;
                (batch, res)
            });
        }

        let Some((batch, batch_res)) = await_next_or_cancel(&mut in_flight, &cancel).await? else {
            break;
        };

        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }

        let translated_map = batch_res?;

        // AIMD Additive Increase: after 3 consecutive clean completions without 429, recover +1 up to max_concurrency
        let cur_hits = rate_limit_hits.load(Ordering::Relaxed);
        if cur_hits > last_seen_429_hits {
            last_seen_429_hits = cur_hits;
            clean_streak = 0;
        } else {
            clean_streak += 1;
            if clean_streak >= 3 {
                raise_concurrency_aimd(&active_limit, max_concurrency);
                clean_streak = 0;
            }
        }

        if apply_and_fanout(
            &mut working_cues,
            &mut translated_so_far,
            &mut completed_ctx,
            &batch,
            &translated_map,
        ) {
            fallback_batches += 1;
        }
        completed_batches += 1;

        let is_last = completed_batches == total_batches;
        if !is_last {
            let percent = ((translated_so_far * 100) / total_cues).clamp(1, 99) as u8;
            let active_b = current_backend();
            let tr_vtt = cues_to_vtt(&working_cues);
            let dual_vtt = if generate_dual {
                Some(cues_to_dual_vtt(&working_cues, cues_en))
            } else {
                None
            };
            write_file_atomic(&partial_tr_path, &tr_vtt)?;
            let dual_path_opt = if let Some(ref dual_content) = dual_vtt {
                write_file_atomic(&partial_dual_path, dual_content)?;
                Some(partial_dual_path.clone())
            } else {
                None
            };
            on_progress(AiTranslationProgress {
                job_id,
                translated_cues: translated_so_far,
                total_cues,
                percent,
                provider_label: active_b.provider_label.clone(),
                model: active_b.model.clone(),
                vtt_path: partial_tr_path.clone(),
                dual_vtt_path: dual_path_opt,
                is_partial: true,
                from_cache: false,
            });
        } else {
            let final_progress = finalize_output(
                &working_cues,
                current_backend(),
                fallback_batches,
                total_batches,
            )?;
            on_progress(final_progress.clone());
            return Ok(final_progress);
        }
    }

    Err(AiSubtitleError::EmptySubtitles)
}

#[allow(clippy::too_many_arguments)]
async fn translate_cues_with_resolved_backend_in_dir<F>(
    http: &reqwest::Client,
    backend: ResolvedAiBackend,
    cfg: &AiSubtitleConfig,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    source_key: &str,
    generate_dual: bool,
    priority_time_sec: Option<f64>,
    cancel: Arc<AtomicBool>,
    cache_dir: &Path,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    translate_cues_with_resolved_backend_in_dir_with_hints(
        http,
        backend,
        cfg,
        job_id,
        cues_en,
        media_ctx,
        &AiTranslateHints::default(),
        source_key,
        generate_dual,
        priority_time_sec,
        cancel,
        cache_dir,
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn translate_cues_with_ai_progressive_in_dir<F>(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    source_key: &str,
    generate_dual: bool,
    priority_time_sec: Option<f64>,
    cancel: Arc<AtomicBool>,
    cache_dir: &Path,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    if cues_en.is_empty() {
        return Err(AiSubtitleError::EmptySubtitles);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(AiSubtitleError::Cancelled);
    }

    let backend = resolve_active_backend_with_preset(cfg, preferred_local_preset, http).await?;
    translate_cues_with_resolved_backend_in_dir(
        http,
        backend,
        cfg,
        job_id,
        cues_en,
        media_ctx,
        source_key,
        generate_dual,
        priority_time_sec,
        cancel,
        cache_dir,
        on_progress,
    )
    .await
}

/// Progressively translates English cues using a PRE-RESOLVED `ResolvedAiBackend` (zero double
/// localhost probing) + `AiTranslateHints` (proper-noun glossary lock & smart SDH cleanup).
#[allow(clippy::too_many_arguments)]
pub async fn translate_cues_with_resolved_backend<F>(
    http: &reqwest::Client,
    backend: ResolvedAiBackend,
    cfg: &AiSubtitleConfig,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    hints: &AiTranslateHints,
    source_key: &str,
    generate_dual: bool,
    priority_time_sec: Option<f64>,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    let cache_dir = ai_subtitle_cache_dir();
    translate_cues_with_resolved_backend_in_dir_with_hints(
        http,
        backend,
        cfg,
        job_id,
        cues_en,
        media_ctx,
        hints,
        source_key,
        generate_dual,
        priority_time_sec,
        cancel,
        &cache_dir,
        on_progress,
    )
    .await
}

/// Progressively translates English cues with explicit `AiTranslateHints`, resolving the active
/// backend automatically if the caller has not already resolved it.
#[allow(clippy::too_many_arguments)]
pub async fn translate_cues_with_ai_progressive_with_hints<F>(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    hints: &AiTranslateHints,
    source_key: &str,
    generate_dual: bool,
    priority_time_sec: Option<f64>,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    if cues_en.is_empty() {
        return Err(AiSubtitleError::EmptySubtitles);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(AiSubtitleError::Cancelled);
    }
    let backend = resolve_active_backend_with_preset(cfg, preferred_local_preset, http).await?;
    translate_cues_with_resolved_backend(
        http,
        backend,
        cfg,
        job_id,
        cues_en,
        media_ctx,
        hints,
        source_key,
        generate_dual,
        priority_time_sec,
        cancel,
        on_progress,
    )
    .await
}

/// Progressively translates English cues to Turkish using the configured/discovered real LLM,
/// prioritizing the user's current playback cursor (`priority_time_sec`) so Batch 0 appears on
/// screen in ~1 second before rippling forward and backfilling earlier cues in parallel waves.
#[allow(clippy::too_many_arguments)]
pub async fn translate_cues_with_ai_progressive_with_priority<F>(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    source_key: &str,
    generate_dual: bool,
    priority_time_sec: Option<f64>,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    let cache_dir = ai_subtitle_cache_dir();
    translate_cues_with_ai_progressive_in_dir(
        http,
        cfg,
        preferred_local_preset,
        job_id,
        cues_en,
        media_ctx,
        source_key,
        generate_dual,
        priority_time_sec,
        cancel,
        &cache_dir,
        on_progress,
    )
    .await
}

/// Progressively translates English cues to Turkish using the configured/discovered real LLM
/// with an explicit `preferred_local_preset` (from `AppConfig::ai_sub_local_preset`).
#[allow(clippy::too_many_arguments)]
pub async fn translate_cues_with_ai_progressive_with_preset<F>(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    source_key: &str,
    generate_dual: bool,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    translate_cues_with_ai_progressive_with_priority(
        http,
        cfg,
        preferred_local_preset,
        job_id,
        cues_en,
        media_ctx,
        source_key,
        generate_dual,
        None,
        cancel,
        on_progress,
    )
    .await
}

/// Progressively translates English cues to Turkish using the configured/discovered real LLM,
/// persisting atomic `.vtt` chunks to `%APPDATA%\aether-gpui\ai-subs\` and invoking `on_progress`
/// after every chunk (Batch 0 = 8 cues for BuiltinLocal, 15 cues for cloud).
#[allow(clippy::too_many_arguments)]
pub async fn translate_cues_with_ai_progressive<F>(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
    job_id: u64,
    cues_en: &[SubtitleCue],
    media_ctx: &MediaSubtitleContext,
    source_key: &str,
    generate_dual: bool,
    cancel: Arc<AtomicBool>,
    on_progress: F,
) -> Result<AiTranslationProgress, AiSubtitleError>
where
    F: FnMut(AiTranslationProgress),
{
    translate_cues_with_ai_progressive_with_preset(
        http,
        cfg,
        infer_local_preset_from_cfg(cfg),
        job_id,
        cues_en,
        media_ctx,
        source_key,
        generate_dual,
        cancel,
        on_progress,
    )
    .await
}

// ============================================================================
// ONLINE SUBTITLE DOWNLOADER (DELEGATES TO `crate::core::subtitles`)
// ============================================================================

/// Downloads and strictly validates an online subtitle URL via `crate::core::subtitles::download_and_validate_subtitle_to_vtt`,
/// returning its parsed cues.
pub async fn download_and_validate_subtitle_cues(
    http: &reqwest::Client,
    url: &str,
    referer: Option<&str>,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    let validated = download_and_validate_subtitle_to_vtt(http, url, referer, false)
        .await
        .map_err(|e| AiSubtitleError::Network(e.to_string()))?;
    let vtt_raw = fs::read_to_string(&validated.vtt_path)
        .map_err(|e| AiSubtitleError::Network(format!("Önbellekteki altyazı okunamadı: {e}")))?;
    let cues = parse_subtitle_cues(&vtt_raw);
    if cues.is_empty() {
        return Err(AiSubtitleError::EmptySubtitles);
    }
    Ok(cues)
}

/// Downloads an online subtitle URL, inferring required `Referer` headers (e.g. YIFY ZIPs),
/// unpacking `.gz`/`.zip` via `crate::core::subtitles::unpack_subtitle_archive_bytes`, rejecting
/// HTML error pages via `looks_like_html_or_error_page`, decoding UTF-8/UTF-16/CP1254 + mojibake
/// repair, and parsing SRT/VTT/ASS/SSA/MicroDVD/SubViewer cues.
pub async fn download_and_parse_subtitle_cues(
    http: &reqwest::Client,
    url: &str,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    let trimmed = url.trim();
    if is_fake_error_subtitle_url(trimmed) {
        return Err(AiSubtitleError::Parse(
            "Geçersiz veya hatalı eklenti altyazı bağlantısı.".into(),
        ));
    }

    let mut req = http.get(trimmed).timeout(Duration::from_secs(15));
    if let Some(referer) = infer_subtitle_referer(trimmed) {
        req = req.header(reqwest::header::REFERER, referer);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| AiSubtitleError::Network(format!("Altyazı indirilemedi: {e}")))?;

    let status = resp.status();
    if !status.is_success() {
        return Err(AiSubtitleError::HttpStatus {
            status: status.as_u16(),
            message: format!("Altyazı sunucusu HTTP {} döndürdü.", status.as_u16()),
        });
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_SUBTITLE_RAW_BYTES as u64 {
            return Err(AiSubtitleError::Parse(
                "Altyazı yanıtı 16 MiB sınırını aşıyor.".into(),
            ));
        }
    }

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AiSubtitleError::Network(format!("Altyazı gövdesi okunamadı: {e}")))?;

    let raw = unpack_subtitle_archive_bytes(&bytes)
        .map_err(|e| AiSubtitleError::Parse(e.to_string()))?;
    let decoded = decode_subtitle_bytes(&raw);
    if looks_like_html_or_error_page(&decoded) {
        return Err(AiSubtitleError::Parse(
            "Altyazı yerine HTML hata sayfası döndürüldü.".into(),
        ));
    }
    let cues = parse_subtitle_cues(&decoded);
    if cues.is_empty() {
        return Err(AiSubtitleError::EmptySubtitles);
    }
    Ok(cues)
}

// ============================================================================
// EMBEDDED FFMPEG SUBTITLE DISCOVERY & EXTRACTION
// ============================================================================

/// Discovers `ffmpeg.exe` (`ffmpeg` on Unix) in priority order:
/// 1. `AETHER_FFMPEG_PATH` env var
/// 2. `<exe_dir>/ffmpeg.exe`
/// 3. `%LOCALAPPDATA%\Programs\Stremio\ffmpeg.exe`
/// 4. `%LOCALAPPDATA%\Programs\stremio-enhanced\ffmpeg.exe`
/// 5. `PATH`
/// 6. `%APPDATA%\aether-gpui\runtime\ffmpeg.exe` (AetherPlayer managed runtime)
pub fn discover_ffmpeg_path() -> Option<PathBuf> {
    let explicit = std::env::var_os("AETHER_FFMPEG_PATH");
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let local_app_data =
        dirs::data_local_dir().or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from));
    let path_var = std::env::var_os("PATH");
    let managed_runtime_dir = app_data_dir().join("runtime");

    discover_ffmpeg_path_in(
        explicit.as_deref(),
        exe_dir.as_deref(),
        local_app_data.as_deref(),
        path_var.as_deref(),
        Some(&managed_runtime_dir),
    )
}

fn discover_ffmpeg_path_in(
    explicit_env: Option<&std::ffi::OsStr>,
    exe_dir: Option<&Path>,
    local_app_data: Option<&Path>,
    path_var: Option<&std::ffi::OsStr>,
    managed_runtime_dir: Option<&Path>,
) -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    if let Some(explicit) = explicit_env {
        let s = explicit.to_string_lossy();
        let trimmed = s.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Some(dir) = exe_dir {
        let p = dir.join(exe_name);
        if p.is_file() {
            return Some(p);
        }
    }

    if let Some(local) = local_app_data {
        for folder in ["Stremio", "stremio-enhanced"] {
            let p = local.join("Programs").join(folder).join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Some(pv) = path_var {
        for dir in std::env::split_paths(pv) {
            if !dir.as_os_str().is_empty() {
                let p = dir.join(exe_name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }

    if let Some(managed_dir) = managed_runtime_dir {
        let p = managed_dir.join(exe_name);
        if p.is_file() {
            return Some(p);
        }
    }

    None
}

/// Returns true only for text-based embedded subtitle codecs extractable to WebVTT by FFmpeg.
/// Explicitly rejects bitmap codecs (`pgs`, `hdmv_pgs_subtitle`, `dvd_subtitle`, `vobsub`, `dvbsub`).
pub fn is_text_subtitle_codec(codec: Option<&str>) -> bool {
    let Some(raw) = codec.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let low = raw.to_ascii_lowercase();
    if matches!(
        low.as_str(),
        "pgs"
            | "hdmv_pgs_subtitle"
            | "dvd_subtitle"
            | "dvdsub"
            | "vobsub"
            | "dvbsub"
            | "dvb_subtitle"
            | "xsub"
    ) {
        return false;
    }
    matches!(
        low.as_str(),
        "subrip"
            | "srt"
            | "ass"
            | "ssa"
            | "webvtt"
            | "vtt"
            | "mov_text"
            | "tx3g"
            | "text"
            | "utf8"
            | "utf-8"
            | "ttml"
            | "sami"
            | "microdvd"
            | "subviewer"
            | "subviewer1"
    )
}

/// Extracts an embedded text subtitle stream from `media_url` as parsed `SubtitleCue`s via FFmpeg.
/// Runs with `CREATE_NO_WINDOW` on Windows and a strict 30-second timeout.
pub async fn extract_embedded_subtitle_cues(
    ffmpeg_path: &Path,
    media_url: &str,
    ff_index: Option<i64>,
    rel_sub_idx: usize,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    if !ffmpeg_path.is_file() {
        return Err(AiSubtitleError::FfmpegUnavailable(format!(
            "FFmpeg bulunamadı: {}",
            ffmpeg_path.display()
        )));
    }
    let url = media_url.trim().to_string();
    if url.is_empty() {
        return Err(AiSubtitleError::FfmpegUnavailable(
            "Medya adresi boş.".to_string(),
        ));
    }

    let ff_bin = ffmpeg_path.to_path_buf();
    let map_spec = match ff_index {
        Some(idx) if idx >= 0 => format!("0:{idx}"),
        _ => format!("0:s:{rel_sub_idx}"),
    };

    tokio::task::spawn_blocking(move || -> Result<Vec<SubtitleCue>, AiSubtitleError> {
        let mut cmd = Command::new(&ff_bin);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-i",
            &url,
            "-map",
            &map_spec,
            "-f",
            "webvtt",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            AiSubtitleError::FfmpegUnavailable(format!("FFmpeg başlatılamadı: {e}"))
        })?;

        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();

        let stdout_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut pipe) = stdout_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut pipe) = stderr_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + Duration::from_secs(FFMPEG_TIMEOUT_SECS);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = stdout_handle.join();
                        let _ = stderr_handle.join();
                        return Err(AiSubtitleError::FfmpegUnavailable(
                            "FFmpeg 30 saniye içinde yanıt vermedi (zaman aşımı).".to_string(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(e) => {
                    let _ = child.kill();
                    return Err(AiSubtitleError::FfmpegUnavailable(format!(
                        "FFmpeg işlem hatası: {e}"
                    )));
                }
            }
        };

        let stdout_bytes = stdout_handle.join().unwrap_or_default();
        let stderr_bytes = stderr_handle.join().unwrap_or_default();

        if !status.success() {
            let err_txt = String::from_utf8_lossy(&stderr_bytes);
            return Err(AiSubtitleError::FfmpegUnavailable(format!(
                "FFmpeg çıkış kodu {:?}: {}",
                status.code(),
                truncate_err(&err_txt, 160)
            )));
        }

        let decoded = decode_subtitle_bytes(&stdout_bytes);
        let cues = parse_subtitle_cues(&decoded);
        if cues.is_empty() {
            return Err(AiSubtitleError::EmptySubtitles);
        }
        Ok(cues)
    })
    .await
    .map_err(|e| AiSubtitleError::FfmpegUnavailable(format!("FFmpeg görevi başarısız: {e}")))?
}

async fn extract_single_ffmpeg_window(
    ffmpeg_path: PathBuf,
    url: String,
    subtitle_stream_index: usize,
    start_sec: f64,
    window_dur_sec: f64,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    let map_spec = format!("0:s:{subtitle_stream_index}");
    let start_arg = format!("{:.3}", start_sec.max(0.0));
    let dur_arg = format!("{:.3}", window_dur_sec.max(1.0));

    tokio::task::spawn_blocking(move || -> Result<Vec<SubtitleCue>, AiSubtitleError> {
        let mut cmd = Command::new(&ffmpeg_path);
        cmd.args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-ss",
            &start_arg,
            "-t",
            &dur_arg,
            "-i",
            &url,
            "-vn",
            "-an",
            "-map",
            &map_spec,
            "-f",
            "webvtt",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|e| {
            AiSubtitleError::FfmpegUnavailable(format!("FFmpeg başlatılamadı: {e}"))
        })?;

        let mut stdout_pipe = child.stdout.take();
        let mut stderr_pipe = child.stderr.take();

        let stdout_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut pipe) = stdout_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });
        let stderr_handle = std::thread::spawn(move || {
            let mut buf = Vec::new();
            if let Some(ref mut pipe) = stderr_pipe {
                let _ = pipe.read_to_end(&mut buf);
            }
            buf
        });

        let deadline = Instant::now() + Duration::from_secs(FFMPEG_WINDOW_TIMEOUT_SECS);
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = stdout_handle.join();
                        let _ = stderr_handle.join();
                        return Err(AiSubtitleError::FfmpegUnavailable(
                            "FFmpeg pencere çıkarma zaman aşımına uğradı.".to_string(),
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(e) => {
                    let _ = child.kill();
                    return Err(AiSubtitleError::FfmpegUnavailable(format!(
                        "FFmpeg işlem hatası: {e}"
                    )));
                }
            }
        };

        let stdout_bytes = stdout_handle.join().unwrap_or_default();
        let stderr_bytes = stderr_handle.join().unwrap_or_default();

        if !status.success() {
            let err_txt = String::from_utf8_lossy(&stderr_bytes);
            return Err(AiSubtitleError::FfmpegUnavailable(format!(
                "FFmpeg çıkış kodu {:?}: {}",
                status.code(),
                truncate_err(&err_txt, 160)
            )));
        }

        let decoded = decode_subtitle_bytes(&stdout_bytes);
        let raw_cues = parse_subtitle_cues(&decoded);
        if raw_cues.is_empty() {
            return Ok(Vec::new());
        }
        // Input seeking (`-ss` before `-i`) emits timestamps relative to `start_sec`;
        // restore absolute media timestamps cleanly.
        if start_sec > 0.0 {
            let shifted = raw_cues
                .into_iter()
                .map(|c| SubtitleCue {
                    start_sec: ((c.start_sec + start_sec) * 1000.0).round() / 1000.0,
                    end_sec: ((c.end_sec + start_sec) * 1000.0).round() / 1000.0,
                    text: c.text,
                })
                .collect();
            Ok(shifted)
        } else {
            Ok(shift_cues(&raw_cues, 0.0))
        }
    })
    .await
    .map_err(|e| AiSubtitleError::FfmpegUnavailable(format!("FFmpeg görevi başarısız: {e}")))?
}

/// Fast dual-window embedded subtitle extractor using an explicit `ffmpeg` binary path.
/// Runs 2 parallel fast input-seek calls (`-ss 120 -t 180` and `-ss (dur*0.72) -t 180` BEFORE `-i`,
/// `-vn -an`, `CREATE_NO_WINDOW`) returning timestamp-adjusted anchor cues in ~1–2.5s!
pub async fn extract_embedded_subtitle_windows_with_ffmpeg(
    ffmpeg_path: &Path,
    url: &str,
    subtitle_stream_index: usize,
    video_duration_sec: f64,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    if !ffmpeg_path.is_file() {
        return Err(AiSubtitleError::FfmpegUnavailable(format!(
            "FFmpeg bulunamadı: {}",
            ffmpeg_path.display()
        )));
    }
    let clean_url = url.trim().to_string();
    if clean_url.is_empty() {
        return Err(AiSubtitleError::FfmpegUnavailable(
            "Medya adresi boş.".to_string(),
        ));
    }

    let windows: Vec<(f64, f64)> = if video_duration_sec.is_finite() && video_duration_sec > 420.0 {
        let w1_start = 120.0f64;
        let w2_start = (video_duration_sec * 0.72)
            .max(w1_start + 180.0)
            .min((video_duration_sec - 60.0).max(w1_start + 180.0));
        vec![(w1_start, 180.0), (w2_start, 180.0)]
    } else if video_duration_sec.is_finite() && video_duration_sec > 120.0 {
        let w1_start = 10.0f64;
        let w2_start = (video_duration_sec * 0.65).max(w1_start + 50.0);
        vec![(w1_start, 50.0), (w2_start, 50.0)]
    } else {
        let dur = if video_duration_sec.is_finite() && video_duration_sec > 1.0 {
            video_duration_sec.min(180.0)
        } else {
            180.0
        };
        vec![(0.0, dur)]
    };

    let mut merged: Vec<SubtitleCue> = Vec::new();
    let mut last_err: Option<AiSubtitleError> = None;

    if windows.len() == 2 {
        let (r1, r2) = tokio::join!(
            extract_single_ffmpeg_window(
                ffmpeg_path.to_path_buf(),
                clean_url.clone(),
                subtitle_stream_index,
                windows[0].0,
                windows[0].1,
            ),
            extract_single_ffmpeg_window(
                ffmpeg_path.to_path_buf(),
                clean_url,
                subtitle_stream_index,
                windows[1].0,
                windows[1].1,
            )
        );
        match r1 {
            Ok(c) => merged.extend(c),
            Err(e) => last_err = Some(e),
        }
        match r2 {
            Ok(c) => merged.extend(c),
            Err(e) => last_err = Some(e),
        }
    } else {
        match extract_single_ffmpeg_window(
            ffmpeg_path.to_path_buf(),
            clean_url,
            subtitle_stream_index,
            windows[0].0,
            windows[0].1,
        )
        .await
        {
            Ok(c) => merged.extend(c),
            Err(e) => last_err = Some(e),
        }
    }

    if merged.is_empty() {
        return Err(last_err.unwrap_or(AiSubtitleError::EmptySubtitles));
    }

    merged.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    // Deduplicate identical (start_ms, text) cues across overlapping windows.
    let mut deduped: Vec<SubtitleCue> = Vec::with_capacity(merged.len());
    let mut seen: HashSet<(u64, String)> = HashSet::with_capacity(merged.len());
    for cue in merged {
        let key = ((cue.start_sec * 1000.0).round() as u64, cue.text.clone());
        if seen.insert(key) {
            deduped.push(cue);
        }
    }
    Ok(deduped)
}

/// Fast dual-window embedded subtitle extractor discovering `ffmpeg` automatically.
/// Extracts 2 parallel 3-minute anchor windows (`-ss 120 -t 180` and `-ss (dur*0.72) -t 180`)
/// via fast input seeking (`-vn -an`, `CREATE_NO_WINDOW`) for `< 2.5s` anchor auto-sync.
pub async fn extract_embedded_subtitle_windows(
    url: &str,
    subtitle_stream_index: usize,
    video_duration_sec: f64,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    let ffmpeg = discover_ffmpeg_path().ok_or_else(|| {
        AiSubtitleError::FfmpegUnavailable(
            "FFmpeg bulunamadı; gömülü altyazı pencereleri çıkarılamıyor.".to_string(),
        )
    })?;
    extract_embedded_subtitle_windows_with_ffmpeg(
        &ffmpeg,
        url,
        subtitle_stream_index,
        video_duration_sec,
    )
    .await
}

// ============================================================================
// HEALTH CHECK
// ============================================================================

async fn test_resolved_ai_backend(
    http: &reqwest::Client,
    backend: ResolvedAiBackend,
    tone: AiSubtitleTone,
) -> Result<AiHealthCheckResult, AiSubtitleError> {
    let started = Instant::now();
    let sample_text = match backend.provider {
        AiSubtitleProvider::FreeCloud | AiSubtitleProvider::GoogleTranslate => {
            "Don't push your luck, pal."
        }
        AiSubtitleProvider::BuiltinLocal => {
            touch_local_ai_activity();
            "May the Force be with you."
        }
        _ => "We need to leave before dark.",
    };
    let sample_batch = vec![IndexedCue {
        id: 1,
        start_sec: 0.0,
        end_sec: 3.0,
        text: sample_text.to_string(),
    }];
    let media_ctx = MediaSubtitleContext {
        title: "Connection Check".to_string(),
        media_type: "movie".to_string(),
        ..Default::default()
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let mapped = translate_batch_with_retry(
        http,
        &backend,
        &sample_batch,
        &media_ctx,
        &[],
        &[],
        &[],
        tone,
        &cancel,
        None,
        None,
    )
    .await?;

    let sample_translation = mapped
        .get(&1)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AiSubtitleError::Parse(
                "AI test cümlesi için geçerli bir Türkçe çeviri döndürmedi.".into(),
            )
        })?;

    Ok(AiHealthCheckResult {
        provider_label: backend.provider_label,
        model: backend.model,
        latency_ms: started.elapsed().as_millis() as u64,
        sample_translation,
    })
}

/// Resolves the active backend (using `preferred_local_preset` for built-in local AI) and translates
/// a 1-cue cinema sentence to verify end-to-end connectivity, model readiness, JSON compliance, and latency.
pub async fn test_ai_connection_with_preset(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
    preferred_local_preset: LocalAiModelPreset,
) -> Result<AiHealthCheckResult, AiSubtitleError> {
    let started = Instant::now();
    let backend = resolve_active_backend_with_preset(cfg, preferred_local_preset, http).await?;
    let allow_auto_google_fallback = cfg.provider == AiSubtitleProvider::Auto
        && backend.provider == AiSubtitleProvider::FreeCloud
        && backend.base_url.trim() == FREE_CLOUD_REVERSO_URL;
    let mut res = match test_resolved_ai_backend(http, backend, cfg.tone).await {
        Ok(ok) => ok,
        Err(err) if !err.is_cancelled() && allow_auto_google_fallback => {
            let google_backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::GoogleTranslate,
                base_url: GOOGLE_TRANSLATE_GTX_URL.to_string(),
                api_key: None,
                model: GOOGLE_TRANSLATE_MODEL_ID.to_string(),
                provider_label: "Google Translate".to_string(),
            };
            test_resolved_ai_backend(http, google_backend, cfg.tone).await?
        }
        Err(err) => return Err(err),
    };
    res.latency_ms = started.elapsed().as_millis() as u64;
    Ok(res)
}

/// Resolves the active backend and translates a 1-cue cinema sentence to verify end-to-end
/// connectivity, model readiness, JSON compliance, and latency.
pub async fn test_ai_connection(
    http: &reqwest::Client,
    cfg: &AiSubtitleConfig,
) -> Result<AiHealthCheckResult, AiSubtitleError> {
    test_ai_connection_with_preset(http, cfg, infer_local_preset_from_cfg(cfg)).await
}

// ============================================================================
// COMPREHENSIVE UNIT & REAL LOCAL MOCK HTTP SERVER TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Tiny local HTTP/1.1 mock server reading complete headers + Content-Length body.
    async fn spawn_mock_http_server<F>(handler: F) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(String, String, String) -> (u16, String) + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock listener");
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;

                    loop {
                        let Ok(n) = socket.read(&mut tmp).await else {
                            return;
                        };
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

                    let Some(he) = header_end else { return };
                    let hdr_str = String::from_utf8_lossy(&buf[..he - 4]).to_string();
                    let req_line = hdr_str.lines().next().unwrap_or("");
                    let path = req_line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .to_string();
                    let body = String::from_utf8_lossy(&buf[he..he + content_len]).to_string();

                    let (status, resp_body) = handler(path, hdr_str, body);
                    let status_text = match status {
                        200 => "OK",
                        400 => "Bad Request",
                        401 => "Unauthorized",
                        429 => "Too Many Requests",
                        503 => "Service Unavailable",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    /// Async-handler local HTTP/1.1 mock server for testing real parallel concurrency & latency.
    async fn spawn_async_mock_http_server<F, Fut>(
        handler: F,
    ) -> (String, tokio::task::JoinHandle<()>)
    where
        F: Fn(String, String, String) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = (u16, String)> + Send + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind async mock listener");
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);

        let handle = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;

                    loop {
                        let Ok(n) = socket.read(&mut tmp).await else {
                            return;
                        };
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

                    let Some(he) = header_end else { return };
                    let hdr_str = String::from_utf8_lossy(&buf[..he - 4]).to_string();
                    let req_line = hdr_str.lines().next().unwrap_or("");
                    let path = req_line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or("/")
                        .to_string();
                    let body = String::from_utf8_lossy(&buf[he..he + content_len]).to_string();

                    let (status, resp_body) = handler(path, hdr_str, body).await;
                    let status_text = match status {
                        200 => "OK",
                        400 => "Bad Request",
                        401 => "Unauthorized",
                        429 => "Too Many Requests",
                        503 => "Service Unavailable",
                        _ => "Error",
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {status_text}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = socket.write_all(resp.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });

        (format!("http://127.0.0.1:{}", addr.port()), handle)
    }

    fn extract_ids_and_en_from_prompt(prompt: &str) -> Vec<(usize, String)> {
        let json_marker = "Çevrilecek satırlar (JSON):\n";
        if let Some(pos) = prompt.find(json_marker) {
            let slice = &prompt[pos + json_marker.len()..];
            if let Ok(v) = serde_json::from_str::<Value>(slice) {
                return v
                    .get("items")
                    .and_then(|i| i.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                let id = item.get("id")?.as_u64()? as usize;
                                let en = item.get("en")?.as_str()?.to_string();
                                Some((id, en))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
        }

        let compact_marker = "Satırlar:\n";
        if let Some(pos) = prompt.find(compact_marker) {
            return prompt[pos + compact_marker.len()..]
                .lines()
                .filter_map(|line| {
                    let (id_str, text) = line.split_once('|')?;
                    let id = id_str.trim().parse::<usize>().ok()?;
                    Some((id, text.trim().to_string()))
                })
                .collect();
        }

        Vec::new()
    }

    #[test]
    fn google_translate_is_opt_in_and_default_is_auto() {
        assert_eq!(AiSubtitleProvider::default(), AiSubtitleProvider::Auto);
        assert!(!AiSubtitleProvider::Auto.needs_api_key());
        assert!(!AiSubtitleProvider::FreeCloud.needs_api_key());
        assert!(!AiSubtitleProvider::GoogleTranslate.needs_api_key());
        assert!(!AiSubtitleProvider::BuiltinLocal.needs_api_key());
        assert!(AiSubtitleProvider::GoogleTranslate
            .env_var_names()
            .is_empty());
        assert_eq!(
            AiSubtitleProvider::GoogleTranslate.label_tr(),
            "Google Translate"
        );
        assert_eq!(
            AiSubtitleProvider::GoogleTranslate.default_model(),
            GOOGLE_TRANSLATE_MODEL_ID
        );

        let subtitles_src = include_str!("subtitles.rs");
        let local_ai_src = include_str!("local_ai.rs");
        let gtx_host = ["translate", "googleapis", "com"].join(".");
        assert!(
            !subtitles_src.contains(gtx_host.as_str()),
            "subtitles.rs must not hardcode Google GTX host directly"
        );
        assert!(
            !local_ai_src.contains(gtx_host.as_str()),
            "local_ai.rs must not reference Google GTX host"
        );
    }

    #[test]
    fn codec_filter_and_ffmpeg_discovery_on_machine() {
        for ok in [
            "subrip", "srt", "ass", "ssa", "webvtt", "mov_text", "text", "utf8", "ASS",
        ] {
            assert!(
                is_text_subtitle_codec(Some(ok)),
                "expected text codec allowed: {ok}"
            );
        }
        for bad in [
            "pgs",
            "hdmv_pgs_subtitle",
            "dvd_subtitle",
            "vobsub",
            "dvbsub",
            "",
        ] {
            assert!(
                !is_text_subtitle_codec(Some(bad)),
                "expected bitmap/empty codec rejected: {bad}"
            );
        }
        assert!(!is_text_subtitle_codec(None));

        // On Windows dev machines with Stremio installed, discover_ffmpeg_path finds Stremio's ffmpeg.exe
        if let Some(stremio_ff) = dirs::data_local_dir()
            .map(|d| d.join("Programs").join("Stremio").join("ffmpeg.exe"))
            .filter(|p| p.is_file())
        {
            let found = discover_ffmpeg_path().expect("expected Stremio ffmpeg.exe discovered");
            assert!(found.is_file());
            assert_eq!(found, stremio_ff);
        }
    }

    #[test]
    fn parser_handles_fenced_json_bare_array_alternate_keys_and_numbered_fallback() {
        let expected = vec![1, 2, 3];

        // 1. Markdown fenced JSON + <think> tag + HTML tag preservation
        let fenced = "<think>reasoning here</think>\n```json\n{\"items\":[{\"id\":1,\"tr\":\"<i>Fırtına</i> geliyor.\"},{\"id\":\"2\",\"t\":\"<b>Hemen</b> gitmeliyiz.\"},{\"id\":3,\"text\":\"Satır 1\\nSatır 2\"}]}\n```";
        let p1 = parse_ai_batch_response(fenced, &expected);
        assert_eq!(p1.get(&1).map(String::as_str), Some("<i>Fırtına</i> geliyor."));
        assert_eq!(p1.get(&2).map(String::as_str), Some("<b>Hemen</b> gitmeliyiz."));
        assert_eq!(p1.get(&3).map(String::as_str), Some("Satır 1\nSatır 2"));

        // 2. Bare JSON array
        let bare = r#"[{"id":1,"tr":"Merhaba"},{"id":2,"tr":"Dünya"},{"id":3,"tr":"Sinema"}]"#;
        let p2 = parse_ai_batch_response(bare, &expected);
        assert_eq!(p2.len(), 3);
        assert_eq!(p2.get(&3).map(String::as_str), Some("Sinema"));

        // 3. Fallback numbered line format
        let fallback = "[1] Karanlık çökmeden gitmeliyiz.\n2. Bunu unutma.\n3: Hazır mısın?";
        let p3 = parse_ai_batch_response(fallback, &expected);
        assert_eq!(
            p3.get(&1).map(String::as_str),
            Some("Karanlık çökmeden gitmeliyiz.")
        );
        assert_eq!(p3.get(&2).map(String::as_str), Some("Bunu unutma."));
        assert_eq!(p3.get(&3).map(String::as_str), Some("Hazır mısın?"));
    }

    #[test]
    fn mock_http_openai_progressive_fast_start_retry_tags_cache_and_cancel() {
        crate::tokio_runtime().block_on(async {
            let call_count = Arc::new(AtomicUsize::new(0));
            let call_count_srv = Arc::clone(&call_count);

            let (base_url, server_handle) = spawn_mock_http_server(move |path, headers, body| {
                assert!(
                    path.ends_with("/chat/completions"),
                    "unexpected path: {path}"
                );
                assert!(
                    headers.to_ascii_lowercase().contains("authorization: bearer sk-test-mock"),
                    "missing Bearer auth header"
                );
                let n = call_count_srv.fetch_add(1, Ordering::SeqCst);
                let req: Value = serde_json::from_str(&body).unwrap();
                assert!(
                    req.get("response_format").is_none(),
                    "OpenAiCompatible compact mode must omit response_format"
                );
                let user_msg = req["messages"][1]["content"].as_str().unwrap_or("");
                let items = extract_ids_and_en_from_prompt(user_msg);

                // On first call (Batch 0 of 12 cues), intentionally omit ID 12 to verify missing-ID retry!
                let mut out_lines = Vec::new();
                for (id, en) in items {
                    if n == 0 && id == 12 {
                        continue;
                    }
                    let tr = if en.contains("<i>") {
                        format!("<i>Türkçe {id}</i>")
                    } else {
                        format!("Türkçe satır {id}")
                    };
                    out_lines.push(format!("{id}|{tr}"));
                }
                let content = out_lines.join("\n");
                (
                    200,
                    serde_json::to_string(&json!({
                        "choices": [{ "message": { "content": content } }]
                    }))
                    .unwrap(),
                )
            })
            .await;

            // 32 cues on OpenAiCompatible (first=12, steady=70) -> Batch 0 = 12 cues, Batch 1 = 20 cues
            let cues_en: Vec<SubtitleCue> = (1..=32)
                .map(|i| SubtitleCue {
                    start_sec: i as f64 * 2.0,
                    end_sec: i as f64 * 2.0 + 1.8,
                    text: if i == 3 {
                        "<i>Whispered line</i>".to_string()
                    } else {
                        format!("English dialogue line {i}.")
                    },
                })
                .collect();

            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::OpenAiCompatible,
                api_key: "sk-test-mock".into(),
                base_url: format!("{base_url}/v1"),
                model: "gpt-4o-mini".into(),
                batch_size: 20,
                context_window: 3,
                ..Default::default()
            };
            let media_ctx = MediaSubtitleContext {
                title: "Breaking Bad".into(),
                media_type: "series".into(),
                season: Some(1),
                episode: Some(6),
                extra_note: None,
            };

            let cache_dir = std::env::temp_dir().join(format!(
                "aether-ai-sub-test-{}",
                uuid::Uuid::new_v4()
            ));
            let http = reqwest::Client::new();
            let cancel = Arc::new(AtomicBool::new(false));
            let mut events = Vec::new();
            let mut partial_existed_during_callback = false;

            let final_res = translate_cues_with_ai_progressive_in_dir(
                &http,
                &cfg,
                LocalAiModelPreset::default(),
                42,
                &cues_en,
                &media_ctx,
                "mock://bb-s01e06.srt",
                true,
                None,
                Arc::clone(&cancel),
                &cache_dir,
                |p| {
                    if p.is_partial && p.vtt_path.is_file() {
                        partial_existed_during_callback = true;
                    }
                    events.push(p);
                },
            )
            .await
            .expect("progressive translation succeeds");

            // Batch 0 (12 cues) -> partial progress, then Batch 1 (20 cues) -> final 100%
            assert_eq!(events.len(), 2);
            assert!(events[0].is_partial);
            assert_eq!(events[0].translated_cues, 12);
            assert_eq!(events[0].total_cues, 32);
            assert!(
                partial_existed_during_callback,
                "partial VTT must exist on disk when partial progress callback fires"
            );
            assert!(
                !events[0].vtt_path.exists(),
                "partial VTT must be cleaned up automatically after final completion"
            );

            assert!(!final_res.is_partial);
            assert!(!final_res.from_cache);
            assert_eq!(final_res.percent, 100);
            assert_eq!(final_res.job_id, 42);
            assert!(final_res.vtt_path.is_file());
            assert!(final_res.dual_vtt_path.as_ref().unwrap().is_file());

            // 3 HTTP calls: Batch 0 + targeted retry for missing ID 12 + Batch 1!
            assert_eq!(call_count.load(Ordering::SeqCst), 3);

            let final_vtt = fs::read_to_string(&final_res.vtt_path).unwrap();
            assert!(final_vtt.contains("<i>Türkçe 3</i>"), "must preserve <i> tags");
            assert!(
                final_vtt.contains("Türkçe satır 12"),
                "missing ID 12 must be recovered by targeted retry"
            );
            assert!(final_vtt.contains("Türkçe satır 32"));

            // Cache hit returns immediately with 0 extra HTTP requests!
            let calls_before_cache = call_count.load(Ordering::SeqCst);
            let cached_res = translate_cues_with_ai_progressive_in_dir(
                &http,
                &cfg,
                LocalAiModelPreset::default(),
                43,
                &cues_en,
                &media_ctx,
                "mock://bb-s01e06.srt",
                true,
                None,
                Arc::clone(&cancel),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("cache hit");
            assert!(cached_res.from_cache);
            assert_eq!(call_count.load(Ordering::SeqCst), calls_before_cache);

            // Cancellation aborts cleanly via AtomicBool
            let pre_cancelled = Arc::new(AtomicBool::new(true));
            let err = translate_cues_with_ai_progressive_in_dir(
                &http,
                &cfg,
                LocalAiModelPreset::default(),
                44,
                &cues_en,
                &media_ctx,
                "mock://uncached.srt",
                false,
                None,
                pre_cancelled,
                &cache_dir,
                |_| {},
            )
            .await
            .unwrap_err();
            assert!(err.is_cancelled());

            server_handle.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn mock_http_ollama_auto_detection_and_gemini_adapter_and_not_configured() {
        crate::tokio_runtime().block_on(async {
            // 1. Mock local Ollama server (`/api/tags` + `/api/chat`)
            let (ollama_url, ollama_srv) = spawn_mock_http_server(|path, _hdrs, body| {
                if path == "/api/tags" {
                    return (
                        200,
                        json!({
                            "models": [
                                { "name": "nomic-embed-text:latest" },
                                { "name": "llama3.1:8b" },
                                { "name": "qwen2.5:14b" }
                            ]
                        })
                        .to_string(),
                    );
                }
                if path == "/api/chat" {
                    let req: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(req["model"].as_str(), Some("qwen2.5:14b"));
                    assert_eq!(req["format"].as_str(), Some("json"));
                    return (
                        200,
                        json!({
                            "message": {
                                "role": "assistant",
                                "content": "{\"items\":[{\"id\":1,\"tr\":\"Karanlık çökmeden gitmeliyiz.\"}]}"
                            }
                        })
                        .to_string(),
                    );
                }
                (404, "{}".to_string())
            })
            .await;

            let http = reqwest::Client::new();
            let models = detect_ollama_models(&http, &ollama_url)
                .await
                .expect("detect ollama models");
            assert_eq!(models.len(), 3);
            assert_eq!(
                pick_best_ollama_model(&models).as_deref(),
                Some("qwen2.5:14b")
            );

            // Auto mode resolves mock Ollama and prefers qwen2.5:14b when BuiltinLocal is not installed
            let auto_backend = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::default(),
                &http,
                &ollama_url,
                "",
                "",
                None,
                None,
                |_| None,
            )
            .await
            .expect("Auto resolves local Ollama");
            assert_eq!(auto_backend.provider, AiSubtitleProvider::Ollama);
            assert_eq!(auto_backend.model, "qwen2.5:14b");

            // End-to-end Ollama health check
            let ollama_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::Ollama,
                base_url: ollama_url.clone(),
                ..Default::default()
            };
            let health = test_ai_connection(&http, &ollama_cfg)
                .await
                .expect("Ollama health check");
            assert_eq!(health.model, "qwen2.5:14b");
            assert_eq!(health.sample_translation, "Karanlık çökmeden gitmeliyiz.");

            // 2. Mock Gemini server (`/models/gemini-2.5-flash:generateContent`)
            let (gemini_url, gemini_srv) = spawn_mock_http_server(|path, hdrs, body| {
                assert!(
                    path.ends_with("/models/gemini-2.5-flash:generateContent"),
                    "unexpected Gemini path: {path}"
                );
                assert!(
                    hdrs.to_ascii_lowercase()
                        .contains("x-goog-api-key: aiza-mock-gemini-key"),
                    "missing x-goog-api-key header"
                );
                let req: Value = serde_json::from_str(&body).unwrap();
                assert!(
                    req["generationConfig"].get("responseMimeType").is_none(),
                    "Gemini compact mode must omit responseMimeType"
                );
                assert_eq!(
                    req["generationConfig"]["thinkingConfig"]["thinkingBudget"].as_u64(),
                    Some(0),
                    "gemini-2.5-flash must disable thinking tokens with thinkingBudget=0"
                );
                (
                    200,
                    json!({
                        "candidates": [{
                            "content": {
                                "parts": [{
                                    "text": "1|Hava kararmadan çıkmamız lazım."
                                }]
                            }
                        }]
                    })
                    .to_string(),
                )
            })
            .await;

            let gemini_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: "AIza-mock-gemini-key".into(),
                base_url: gemini_url.clone(),
                model: "gemini-2.5-flash".into(),
                ..Default::default()
            };
            let gemini_health = test_ai_connection(&http, &gemini_cfg)
                .await
                .expect("Gemini health check");
            assert_eq!(gemini_health.provider_label, "Google Gemini");
            assert_eq!(
                gemini_health.sample_translation,
                "Hava kararmadan çıkmamız lazım."
            );

            // 3. Auto with no local server, no key, and no env vars -> falls back cleanly to FreeCloud (zero-config!)
            let free_fallback = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::default(),
                &http,
                "",
                "",
                "",
                None,
                None,
                |_| None,
            )
            .await
            .expect("Auto falls back cleanly to FreeCloud on fresh PCs");
            assert_eq!(free_fallback.provider, AiSubtitleProvider::FreeCloud);
            assert_eq!(free_fallback.provider_label, "Ücretsiz Bulut");
            assert_eq!(free_fallback.base_url, FREE_CLOUD_REVERSO_URL);
            assert!(free_fallback.api_key.is_none());

            // Explicit Gemini without API key still returns typed NotConfigured error
            let explicit_gem_err = resolve_active_backend_with_probes(
                &AiSubtitleConfig {
                    provider: AiSubtitleProvider::Gemini,
                    ..Default::default()
                },
                LocalAiModelPreset::default(),
                &http,
                "",
                "",
                "",
                None,
                None,
                |_| None,
            )
            .await
            .unwrap_err();
            assert!(explicit_gem_err.is_not_configured());

            ollama_srv.abort();
            gemini_srv.abort();
        });
    }

    #[test]
    fn unpacks_stored_zip_and_fixed_deflate_gzip_subtitles() {
        // Minimal valid GZIP with stored RFC 1951 block containing SRT subtitle text
        let srt = b"1\n00:00:01,000 --> 00:00:03,000\nHello from gzip.\n";
        let len = srt.len() as u16;
        let mut gz = vec![0x1F, 0x8B, 0x08, 0x00, 0, 0, 0, 0, 0, 0xFF];
        gz.push(0x01); // BFINAL=1, BTYPE=00 (stored)
        gz.extend_from_slice(&len.to_le_bytes());
        gz.extend_from_slice(&(!len).to_le_bytes());
        gz.extend_from_slice(srt);
        gz.extend_from_slice(&[0u8; 8]); // trailer

        let unpacked = unpack_subtitle_archive_bytes(&gz).expect("gunzip stored block");
        assert_eq!(unpacked, srt);

        // Minimal valid ZIP (method 0 stored) containing `movie.srt`
        let fname = b"movie.srt";
        let mut zip = Vec::new();
        zip.extend_from_slice(b"PK\x03\x04");
        zip.extend_from_slice(&20u16.to_le_bytes()); // version
        zip.extend_from_slice(&0u16.to_le_bytes()); // flags
        zip.extend_from_slice(&0u16.to_le_bytes()); // method = stored
        zip.extend_from_slice(&0u32.to_le_bytes()); // time/date
        zip.extend_from_slice(&0u32.to_le_bytes()); // crc
        zip.extend_from_slice(&(srt.len() as u32).to_le_bytes()); // comp size
        zip.extend_from_slice(&(srt.len() as u32).to_le_bytes()); // uncomp size
        zip.extend_from_slice(&(fname.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes()); // extra len
        zip.extend_from_slice(fname);
        zip.extend_from_slice(srt);

        let unpacked_zip = unpack_subtitle_archive_bytes(&zip).expect("unzip stored srt");
        assert_eq!(unpacked_zip, srt);
    }

    #[test]
    fn mock_http_openrouter_400_response_format_fallback_and_429_retry() {
        crate::tokio_runtime().block_on(async {
            // Part A: OpenRouter compact mode (no response_format) + HTTP 429 retry + canonical headers
            let compact_step = Arc::new(AtomicUsize::new(0));
            let compact_step_srv = Arc::clone(&compact_step);

            let (base_url, srv) = spawn_mock_http_server(move |path, hdrs, body| {
                assert!(path.ends_with("/chat/completions"));
                let hdrs_low = hdrs.to_ascii_lowercase();
                assert!(
                    hdrs_low.contains("http-referer: https://github.com/treapertr/aether-player")
                        && hdrs_low.contains("x-title: aetherplayer gpui"),
                    "OpenRouter must send canonical HTTP-Referer and X-Title headers"
                );
                let n = compact_step_srv.fetch_add(1, Ordering::SeqCst);
                let req: Value = serde_json::from_str(&body).unwrap();
                assert!(
                    req.get("response_format").is_none(),
                    "OpenRouter compact mode must omit response_format"
                );
                if n == 0 {
                    (429, json!({"error":{"message":"rate limit"}}).to_string())
                } else {
                    (
                        200,
                        json!({
                            "choices": [{
                                "message": {
                                    "content": "1|Karanlık çökmeden yola çıkmalıyız."
                                }
                            }]
                        })
                        .to_string(),
                    )
                }
            })
            .await;

            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::OpenRouter,
                api_key: "sk-or-v1-mock".into(),
                base_url: format!("{base_url}/v1"),
                model: "google/gemma-4-31b-it:free".into(),
                ..Default::default()
            };
            let http = reqwest::Client::new();
            let health = test_ai_connection(&http, &cfg)
                .await
                .expect("OpenRouter compact 429 recovery succeeds");
            assert_eq!(health.provider_label, "OpenRouter");
            assert_eq!(
                health.sample_translation,
                "Karanlık çökmeden yola çıkmalıyız."
            );
            assert_eq!(compact_step.load(Ordering::SeqCst), 2);
            srv.abort();

            // Part B: JSON-mode HTTP 400 response_format fallback + 429 retry (used by BuiltinLocal/JSON callers)
            let json_step = Arc::new(AtomicUsize::new(0));
            let json_step_srv = Arc::clone(&json_step);
            let (json_url, json_srv) = spawn_mock_http_server(move |path, _hdrs, body| {
                assert!(path.ends_with("/chat/completions"));
                let n = json_step_srv.fetch_add(1, Ordering::SeqCst);
                let req: Value = serde_json::from_str(&body).unwrap();
                match n {
                    0 => {
                        assert!(req.get("response_format").is_some());
                        (
                            400,
                            json!({"error":{"message":"response_format json_object not supported"}})
                                .to_string(),
                        )
                    }
                    1 => {
                        assert!(req.get("response_format").is_none());
                        (429, json!({"error":{"message":"rate limit"}}).to_string())
                    }
                    2 => (
                        400,
                        json!({"error":{"message":"still no json_object"}}).to_string(),
                    ),
                    _ => {
                        assert!(req.get("response_format").is_none());
                        (
                            200,
                            json!({
                                "choices": [{
                                    "message": {
                                        "content": "{\"items\":[{\"id\":1,\"tr\":\"JSON yedek çalıştı.\"}]}"
                                    }
                                }]
                            })
                            .to_string(),
                        )
                    }
                }
            })
            .await;

            let json_backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::OpenRouter,
                base_url: format!("{json_url}/v1"),
                api_key: Some("sk-or-v1-mock".into()),
                model: "google/gemma-4-31b-it:free".into(),
                provider_label: "OpenRouter".into(),
            };
            let raw = invoke_llm_raw(
                &http,
                &json_backend,
                "sys",
                "user",
                true,
                &AtomicBool::new(false),
                None,
                None,
            )
            .await
            .expect("JSON-mode 400+429 fallback succeeds");
            assert!(raw.contains("JSON yedek çalıştı."));
            assert!(json_step.load(Ordering::SeqCst) >= 4);
            json_srv.abort();
        });
    }

    #[test]
    fn mock_http_auto_detection_lmstudio_key_prefix_and_env_priority() {
        crate::tokio_runtime().block_on(async {
            // Mock LM Studio server at /v1/models
            let (lm_url, lm_srv) = spawn_mock_http_server(|path, _, _| {
                if path == "/v1/models" {
                    return (
                        200,
                        json!({ "data": [{ "id": "qwen2.5-14b-instruct" }] }).to_string(),
                    );
                }
                (404, "{}".to_string())
            })
            .await;

            let http = reqwest::Client::new();

            // 1. Auto detects LM Studio when BuiltinLocal & Ollama unavailable
            let lm = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::default(),
                &http,
                "",
                &lm_url,
                "",
                None,
                None,
                |_| None,
            )
            .await
            .expect("Auto resolves LM Studio");
            assert_eq!(lm.provider, AiSubtitleProvider::OpenAiCompatible);
            assert_eq!(lm.provider_label, "LM Studio (Yerel)");
            assert_eq!(lm.model, "qwen2.5-14b-instruct");

            // 2. Prefix inference on cfg.api_key
            for (key, expected_provider) in [
                ("AIzaSyTest", AiSubtitleProvider::Gemini),
                ("gsk_test123", AiSubtitleProvider::Groq),
                ("sk-or-v1-test", AiSubtitleProvider::OpenRouter),
                ("sk-proj-test", AiSubtitleProvider::OpenAiCompatible),
            ] {
                let cfg = AiSubtitleConfig {
                    provider: AiSubtitleProvider::Auto,
                    api_key: key.into(),
                    ..Default::default()
                };
                let b = resolve_active_backend_with_probes(
                    &cfg,
                    LocalAiModelPreset::default(),
                    &http,
                    "",
                    "",
                    "",
                    None,
                    None,
                    |_| None,
                )
                .await
                .expect("prefix resolution");
                assert_eq!(b.provider, expected_provider);
            }

            // 3. Env var priority: GEMINI > GROQ > OPENROUTER > OPENAI > DEEPSEEK
            let b_gem = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::default(),
                &http,
                "",
                "",
                "",
                None,
                None,
                |name| match name {
                    "GEMINI_API_KEY" => Some("AIzaEnv".into()),
                    "GROQ_API_KEY" => Some("gsk_env".into()),
                    _ => None,
                },
            )
            .await
            .unwrap();
            assert_eq!(b_gem.provider, AiSubtitleProvider::Gemini);

            let b_ds = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::default(),
                &http,
                "",
                "",
                "",
                None,
                None,
                |name| {
                    if name == "DEEPSEEK_API_KEY" {
                        Some("sk-ds".into())
                    } else {
                        None
                    }
                },
            )
            .await
            .unwrap();
            assert_eq!(b_ds.provider, AiSubtitleProvider::OpenAiCompatible);
            assert_eq!(b_ds.provider_label, "DeepSeek");
            assert_eq!(b_ds.model, "deepseek-chat");

            lm_srv.abort();
        });
    }

    #[test]
    fn mock_http_download_and_parse_subtitle_cues_over_http() {
        crate::tokio_runtime().block_on(async {
            let (base_url, srv) = spawn_mock_http_server(|path, _, _| {
                if path == "/sub.srt" {
                    return (
                        200,
                        "1\r\n00:00:01,000 --> 00:00:03,500\r\nWe need to leave.\r\n\r\n2\r\n00:00:04,000 --> 00:00:06,250\r\n<i>Right now!</i>\r\n".to_string(),
                    );
                }
                (404, "not found".to_string())
            })
            .await;

            let http = ai_subtitle_pooled_client();
            let cues = download_and_parse_subtitle_cues(http, &format!("{base_url}/sub.srt"))
                .await
                .expect("download & parse SRT");
            assert_eq!(cues.len(), 2);
            assert_eq!(cues[0].text, "We need to leave.");
            assert_eq!(cues[1].text, "<i>Right now!</i>");

            srv.abort();
        });
    }

    #[test]
    fn pooled_client_returns_singleton_instance() {
        let c1 = ai_subtitle_pooled_client();
        let c2 = ai_subtitle_pooled_client();
        assert!(std::ptr::eq(c1, c2));
    }

    #[test]
    fn extract_error_message_scrubs_html_sorry_pages_and_parses_mozhi() {
        let sorry_html = "<html><head><meta http-equiv=\"content-type\" content=\"text/html; charset=utf-8\"/><title>Sorry...</title><style>body { font-family: verdana; }</style></head></html>";
        let clean = extract_error_message(sorry_html);
        assert!(!clean.contains("<html") && !clean.contains("<head"), "raw HTML must never leak: {clean}");
        assert!(clean.contains("hız limiti"), "got: {clean}");

        let mozhi = parse_mozhi_translation_json(
            r#"{"engine":"google","translated-text":"Şansını zorlama dostum."}"#,
        )
        .expect("mozhi json parses");
        assert_eq!(mozhi, "Şansını zorlama dostum.");
    }

    #[test]
    fn auto_resolution_prefers_fast_free_cloud_and_honors_optional_api_key_and_explicit_builtin_local() {
        crate::tokio_runtime().block_on(async {
            let http = reqwest::Client::new();
            let ready_status = LocalAiInstallStatus {
                runtime_installed: true,
                model_installed: true,
                installed_presets: vec![LocalAiModelPreset::Gemma3_4B],
                active_preset: LocalAiModelPreset::Gemma3_4B,
                active_model_path: Some(PathBuf::from("C:\\ai-runtime\\models\\gemma-3-4b-it-Q4_K_M.gguf")),
                server_running: true,
                endpoint: BUILTIN_LOCAL_AI_ENDPOINT.to_string(),
            };
            let not_ready_status = LocalAiInstallStatus {
                runtime_installed: false,
                model_installed: false,
                installed_presets: Vec::new(),
                active_preset: LocalAiModelPreset::Gemma3_4B,
                active_model_path: None,
                server_running: false,
                endpoint: BUILTIN_LOCAL_AI_ENDPOINT.to_string(),
            };

            // 1. Auto with empty api_key & no Ollama -> chooses fast 0.25s FreeCloud (Reverso) by default!
            let b_auto = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::Gemma3_4B,
                &http,
                "",
                "",
                "",
                Some(ready_status.clone()),
                Some("http://127.0.0.1:11435/v1".to_string()),
                |_| None,
            )
            .await
            .expect("Auto resolves fast FreeCloud automatically");
            assert_eq!(b_auto.provider, AiSubtitleProvider::FreeCloud);
            assert!(b_auto.api_key.is_none());

            // 1b. Explicit BuiltinLocal -> resolves local Vulkan llama-server cleanly!
            let explicit_local_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::BuiltinLocal,
                ..Default::default()
            };
            let b_local = resolve_active_backend_with_probes(
                &explicit_local_cfg,
                LocalAiModelPreset::Gemma3_4B,
                &http,
                "",
                "",
                "",
                Some(ready_status.clone()),
                Some("http://127.0.0.1:11435/v1".to_string()),
                |_| None,
            )
            .await
            .expect("Explicit BuiltinLocal resolves cleanly");
            assert_eq!(b_local.provider, AiSubtitleProvider::BuiltinLocal);
            assert_eq!(b_local.model, "gemma-3-4b");
            assert_eq!(b_local.base_url, "http://127.0.0.1:11435/v1");
            assert!(b_local.api_key.is_none());
            assert_eq!(b_local.provider_label, "Ücretsiz Yerel AI");

            // 2. Auto with optional explicit api_key -> honors cloud provider even when BuiltinLocal is installed!
            let cfg_with_key = AiSubtitleConfig {
                provider: AiSubtitleProvider::Auto,
                api_key: "AIzaOptionalCloudKey".into(),
                ..Default::default()
            };
            let b_cloud = resolve_active_backend_with_probes(
                &cfg_with_key,
                LocalAiModelPreset::Gemma3_4B,
                &http,
                "",
                "",
                "",
                Some(ready_status.clone()),
                Some("http://127.0.0.1:11435/v1".to_string()),
                |_| None,
            )
            .await
            .expect("Auto honors optional cloud key");
            assert_eq!(b_cloud.provider, AiSubtitleProvider::Gemini);
            assert_eq!(b_cloud.api_key.as_deref(), Some("AIzaOptionalCloudKey"));

            // 3. Auto with optional cloud env var -> honors env var even when BuiltinLocal is installed!
            let b_env = resolve_active_backend_with_probes(
                &AiSubtitleConfig::default(),
                LocalAiModelPreset::Gemma3_4B,
                &http,
                "",
                "",
                "",
                Some(ready_status.clone()),
                Some("http://127.0.0.1:11435/v1".to_string()),
                |name| (name == "GROQ_API_KEY").then(|| "gsk_env_key".to_string()),
            )
            .await
            .expect("Auto honors cloud env var");
            assert_eq!(b_env.provider, AiSubtitleProvider::Groq);

            // 4. Explicit BuiltinLocal when NOT installed -> clear NotConfigured message
            let explicit_local_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::BuiltinLocal,
                ..Default::default()
            };
            let err = resolve_active_backend_with_probes(
                &explicit_local_cfg,
                LocalAiModelPreset::Gemma3_4B,
                &http,
                "",
                "",
                "",
                Some(not_ready_status),
                None,
                |_| None,
            )
            .await
            .unwrap_err();
            assert!(err.is_not_configured());
            assert!(err.user_message_tr().contains("Ücretsiz Yerel AI'ı Kur"));

            // 5. Explicit BuiltinLocal when installed -> resolves with preset id and zero api_key
            let b_explicit = resolve_active_backend_with_probes(
                &explicit_local_cfg,
                LocalAiModelPreset::Gemma3_4B,
                &http,
                "",
                "",
                "",
                Some(ready_status),
                Some("http://127.0.0.1:11435/v1".to_string()),
                |_| None,
            )
            .await
            .expect("Explicit BuiltinLocal resolves");
            assert_eq!(b_explicit.provider, AiSubtitleProvider::BuiltinLocal);
            assert_eq!(b_explicit.model, "gemma-3-4b");
            assert!(b_explicit.api_key.is_none());
        });
    }

    #[test]
    fn mock_http_builtin_local_snappy_batching_temperature_and_health_check() {
        crate::tokio_runtime().block_on(async {
            let batch_sizes = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
            let batch_sizes_srv = Arc::clone(&batch_sizes);

            let (base_url, srv) = spawn_mock_http_server(move |path, hdrs, body| {
                assert!(
                    path.ends_with("/v1/chat/completions"),
                    "BuiltinLocal must hit /v1/chat/completions, got {path}"
                );
                assert!(
                    !hdrs.to_ascii_lowercase().contains("authorization:"),
                    "BuiltinLocal must NOT send Authorization header"
                );
                let req: Value = serde_json::from_str(&body).unwrap();
                let temp = req["temperature"].as_f64().unwrap_or(0.0);
                assert!(
                    (temp - BUILTIN_LOCAL_TEMPERATURE).abs() < 1e-6,
                    "BuiltinLocal must send temperature={BUILTIN_LOCAL_TEMPERATURE}, got {temp}"
                );

                let user_msg = req["messages"][1]["content"].as_str().unwrap_or("");
                let items = extract_ids_and_en_from_prompt(user_msg);
                batch_sizes_srv.lock().unwrap().push(items.len());

                let out_items: Vec<Value> = items
                    .into_iter()
                    .map(|(id, en)| {
                        let tr = if en == "May the Force be with you." {
                            "Güç seninle olsun.".to_string()
                        } else {
                            format!("Yerel AI satır {id}")
                        };
                        json!({ "id": id, "tr": tr })
                    })
                    .collect();

                let content = serde_json::to_string(&json!({ "items": out_items })).unwrap();
                (
                    200,
                    serde_json::to_string(&json!({
                        "choices": [{ "message": { "content": content } }]
                    }))
                    .unwrap(),
                )
            })
            .await;

            let http = reqwest::Client::new();
            let backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::BuiltinLocal,
                base_url: format!("{base_url}/v1"),
                api_key: None,
                model: LocalAiModelPreset::Gemma3_4B.id().to_string(),
                provider_label: "Ücretsiz Yerel AI".to_string(),
            };

            // 1. Health check sends "May the Force be with you." and returns Turkish translation
            let health = test_resolved_ai_backend(&http, backend.clone(), AiSubtitleTone::NaturalCinema)
                .await
                .expect("BuiltinLocal health check succeeds");
            assert_eq!(health.provider_label, "Ücretsiz Yerel AI");
            assert_eq!(health.model, "gemma-3-4b");
            assert_eq!(health.sample_translation, "Güç seninle olsun.");

            // 2. Progressive batching uses 8 -> 14 -> remainder (25 cues => [8, 14, 3])!
            batch_sizes.lock().unwrap().clear();
            let cues_en: Vec<SubtitleCue> = (1..=25)
                .map(|i| SubtitleCue {
                    start_sec: i as f64,
                    end_sec: i as f64 + 0.8,
                    text: format!("Line {i}"),
                })
                .collect();
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-builtin-local-test-{}",
                uuid::Uuid::new_v4()
            ));
            let mut progress_cues = Vec::new();
            let final_res = translate_cues_with_resolved_backend_in_dir(
                &http,
                backend,
                &AiSubtitleConfig::default(),
                77,
                &cues_en,
                &MediaSubtitleContext::default(),
                "mock://builtin-local.srt",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |p| progress_cues.push((p.translated_cues, p.is_partial)),
            )
            .await
            .expect("BuiltinLocal progressive translation succeeds");

            let recorded_sizes = batch_sizes.lock().unwrap().clone();
            assert_eq!(recorded_sizes.len(), 3);
            assert_eq!(recorded_sizes[0], 8, "Phase 1 Batch 0 must be 8 cues");
            let mut phase2_sizes = recorded_sizes[1..].to_vec();
            phase2_sizes.sort_unstable();
            assert_eq!(phase2_sizes, vec![3, 14]);
            assert_eq!(progress_cues.len(), 3);
            assert_eq!(progress_cues[0], (8, true));
            assert!(progress_cues[1] == (22, true) || progress_cues[1] == (11, true));
            assert_eq!(progress_cues[2], (25, false));
            assert_eq!(final_res.provider_label, "Ücretsiz Yerel AI");
            assert_eq!(final_res.model, "gemma-3-4b");

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn mock_http_free_cloud_reverso_alignment_bisection_pacing_and_health_check() {
        crate::tokio_runtime().block_on(async {
            let received_line_counts = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
            let counts_srv = Arc::clone(&received_line_counts);

            let (base_url, srv) = spawn_mock_http_server(move |path, hdrs, body| {
                assert_eq!(path, "/translate/v1/translation");
                let hdrs_low = hdrs.to_ascii_lowercase();
                assert!(
                    hdrs_low.contains("origin: https://www.reverso.net")
                        && hdrs_low.contains("referer: https://www.reverso.net/"),
                    "FreeCloud Reverso must send Origin & Referer headers"
                );
                let req: Value = serde_json::from_str(&body).unwrap();
                assert_eq!(req["format"].as_str(), Some("text"));
                assert_eq!(req["from"].as_str(), Some("eng"));
                assert_eq!(req["to"].as_str(), Some("tur"));
                assert_eq!(req["options"]["sentenceSplitter"].as_bool(), Some(false));
                assert_eq!(req["options"]["origin"].as_str(), Some("translation.web"));

                let input = req["input"].as_str().unwrap_or("");
                let lines: Vec<&str> = input.split('\n').collect();
                counts_srv.lock().unwrap().push(lines.len());

                // Health check exact test phrase
                if lines.len() == 1 && lines[0] == "Don't push your luck, pal." {
                    return (
                        200,
                        json!({ "translation": ["Şansını zorlama, dostum."] }).to_string(),
                    );
                }

                // Intentionally return a mismatched line count when batch has 6 lines (to exercise bisection!)
                if lines.len() == 6 {
                    return (
                        200,
                        json!({ "translation": ["Tekleştirilmiş hatalı satır 1\nTekleştirilmiş hatalı satır 2"] })
                            .to_string(),
                    );
                }

                let translated = lines
                    .iter()
                    .map(|l| format!("TR::{l}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                (200, json!({ "translation": [translated] }).to_string())
            })
            .await;

            let endpoint = format!("{base_url}/translate/v1/translation");
            let http = reqwest::Client::new();
            let free_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::FreeCloud,
                base_url: endpoint.clone(),
                ..Default::default()
            };

            // 1. Health check translates "Don't push your luck, pal."
            let health = test_ai_connection(&http, &free_cfg)
                .await
                .expect("FreeCloud health check succeeds");
            assert_eq!(health.provider_label, "Ücretsiz Bulut");
            assert_eq!(health.model, FREE_CLOUD_MODEL_ID);
            assert_eq!(health.sample_translation, "Şansını zorlama, dostum.");

            // 2. Recursive bisection recovers 100% of cue IDs when 6-line batch returns 2 lines!
            received_line_counts.lock().unwrap().clear();
            let backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::FreeCloud,
                base_url: endpoint.clone(),
                api_key: None,
                model: FREE_CLOUD_MODEL_ID.to_string(),
                provider_label: "Ücretsiz Bulut".to_string(),
            };
            let six_cues: Vec<IndexedCue> = (1..=6)
                .map(|i| IndexedCue {
                    id: i,
                    start_sec: i as f64,
                    end_sec: i as f64 + 0.9,
                    text: if i == 2 {
                        "Line two\nsecond part".to_string()
                    } else {
                        format!("Cue {i}")
                    },
                })
                .collect();
            let aligned_map = translate_batch_free_cloud_reverso(
                &http,
                &backend,
                &six_cues,
                &AtomicBool::new(false),
            )
            .await
            .expect("bisection alignment succeeds");
            assert_eq!(aligned_map.len(), 6);
            assert_eq!(
                aligned_map.get(&2).map(String::as_str),
                Some("TR::Line two second part")
            );
            assert_eq!(aligned_map.get(&6).map(String::as_str), Some("TR::Cue 6"));
            // Requested 6 (mismatched) -> bisected into 3 + 3!
            assert_eq!(*received_line_counts.lock().unwrap(), vec![6, 3, 3]);

            // 3. Progressive batching on 40 cues uses 12 -> 24 -> 4!
            received_line_counts.lock().unwrap().clear();
            let cues_40: Vec<SubtitleCue> = (1..=40)
                .map(|i| SubtitleCue {
                    start_sec: i as f64 * 2.0,
                    end_sec: i as f64 * 2.0 + 1.5,
                    text: format!("Subtitle line {i}"),
                })
                .collect();
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-free-cloud-test-{}",
                uuid::Uuid::new_v4()
            ));
            let mut progress_steps = Vec::new();
            let final_res = translate_cues_with_resolved_backend_in_dir(
                &http,
                backend,
                &free_cfg,
                99,
                &cues_40,
                &MediaSubtitleContext::default(),
                "mock://free-cloud.srt",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |p| progress_steps.push((p.translated_cues, p.is_partial)),
            )
            .await
            .expect("FreeCloud progressive translation succeeds");

            let recorded = received_line_counts.lock().unwrap().clone();
            assert_eq!(recorded.len(), 3);
            assert_eq!(recorded[0], 12);
            let mut phase2 = recorded[1..].to_vec();
            phase2.sort_unstable();
            assert_eq!(phase2, vec![4, 24]);
            assert_eq!(progress_steps.len(), 3);
            assert_eq!(progress_steps[0], (12, true));
            assert!(progress_steps[1] == (36, true) || progress_steps[1] == (16, true));
            assert_eq!(progress_steps[2], (40, false));
            assert_eq!(final_res.provider_label, "Ücretsiz Bulut");
            let vtt = fs::read_to_string(&final_res.vtt_path).unwrap();
            assert!(vtt.contains("TR::Subtitle line 1"));
            assert!(vtt.contains("TR::Subtitle line 40"));

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn mock_http_google_translate_alignment_bisection_batching_and_health_check() {
        crate::tokio_runtime().block_on(async {
            let received_line_counts = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
            let counts_srv = Arc::clone(&received_line_counts);

            let (base_url, srv) = spawn_mock_http_server(move |path, _hdrs, body| {
                assert!(
                    path.starts_with("/translate_a/single")
                        && path.contains("client=gtx")
                        && path.contains("sl=en")
                        && path.contains("tl=tr")
                        && path.contains("dt=t"),
                    "unexpected Google GTX path: {path}"
                );
                let encoded = body.strip_prefix("q=").unwrap_or(&body);
                let decoded = urlencoding::decode(encoded)
                    .map(|c| c.into_owned())
                    .unwrap_or_default();
                let lines: Vec<&str> = decoded.split('\n').collect();
                counts_srv.lock().unwrap().push(lines.len());

                if lines.len() == 1 && lines[0] == "Don't push your luck, pal." {
                    return (
                        200,
                        json!([[["Şansını zorlama, dostum.", "Don't push your luck, pal.", null, null, 10]], null, "en"])
                            .to_string(),
                    );
                }

                // Intentionally return mismatched line count on 6-line batch to verify bisection!
                if lines.len() == 6 {
                    return (
                        200,
                        json!([[["Tek satır 1\n", "orig"], ["Tek satır 2", "orig"]]]).to_string(),
                    );
                }

                let segments: Vec<Value> = lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| {
                        let suffix = if i + 1 < lines.len() { "\n" } else { "" };
                        json!([format!("GTR::{l}{suffix}"), l, null, null, 10])
                    })
                    .collect();
                (200, json!([segments, null, "en"]).to_string())
            })
            .await;

            let endpoint = format!("{base_url}/translate_a/single");
            let http = reqwest::Client::new();
            let google_cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::GoogleTranslate,
                base_url: endpoint.clone(),
                ..Default::default()
            };

            // 1. Health check translates "Don't push your luck, pal."
            let health = test_ai_connection(&http, &google_cfg)
                .await
                .expect("GoogleTranslate health check succeeds");
            assert_eq!(health.provider_label, "Google Translate");
            assert_eq!(health.model, GOOGLE_TRANSLATE_MODEL_ID);
            assert_eq!(health.sample_translation, "Şansını zorlama, dostum.");

            // 2. Recursive bisection recovers 100% of cue IDs when 6-line batch returns 2 lines
            received_line_counts.lock().unwrap().clear();
            let six_cues: Vec<IndexedCue> = (1..=6)
                .map(|i| IndexedCue {
                    id: i,
                    start_sec: i as f64,
                    end_sec: i as f64 + 0.9,
                    text: if i == 3 {
                        "Multi line\nthird cue".to_string()
                    } else {
                        format!("Cue {i}")
                    },
                })
                .collect();
            let aligned = translate_batch_google_translate(
                &http,
                &six_cues,
                Some(&endpoint),
                &AtomicBool::new(false),
            )
            .await
            .expect("GoogleTranslate bisection alignment succeeds");
            assert_eq!(aligned.len(), 6);
            assert_eq!(
                aligned.get(&3).map(String::as_str),
                Some("GTR::Multi line third cue")
            );
            assert_eq!(aligned.get(&6).map(String::as_str), Some("GTR::Cue 6"));
            assert_eq!(*received_line_counts.lock().unwrap(), vec![6, 3, 3]);

            // 3. Progressive batching on 60 cues uses 15 -> 35 -> 10!
            received_line_counts.lock().unwrap().clear();
            let backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::GoogleTranslate,
                base_url: endpoint,
                api_key: None,
                model: GOOGLE_TRANSLATE_MODEL_ID.to_string(),
                provider_label: "Google Translate".to_string(),
            };
            let cues_60: Vec<SubtitleCue> = (1..=60)
                .map(|i| SubtitleCue {
                    start_sec: i as f64 * 2.0,
                    end_sec: i as f64 * 2.0 + 1.5,
                    text: format!("Google line {i}"),
                })
                .collect();
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-google-gtx-test-{}",
                uuid::Uuid::new_v4()
            ));
            let mut progress_steps = Vec::new();
            let final_res = translate_cues_with_resolved_backend_in_dir(
                &http,
                backend,
                &google_cfg,
                101,
                &cues_60,
                &MediaSubtitleContext::default(),
                "mock://google-gtx.srt",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |p| progress_steps.push((p.translated_cues, p.is_partial)),
            )
            .await
            .expect("GoogleTranslate progressive translation succeeds");

            let recorded = received_line_counts.lock().unwrap().clone();
            assert_eq!(recorded.len(), 3);
            assert_eq!(recorded[0], 15);
            let mut phase2 = recorded[1..].to_vec();
            phase2.sort_unstable();
            assert_eq!(phase2, vec![10, 35]);
            assert_eq!(progress_steps.len(), 3);
            assert_eq!(progress_steps[0], (15, true));
            assert!(progress_steps[1] == (50, true) || progress_steps[1] == (25, true));
            assert_eq!(progress_steps[2], (60, false));
            assert_eq!(final_res.provider_label, "Google Translate");
            assert_eq!(final_res.model, GOOGLE_TRANSLATE_MODEL_ID);
            let vtt = fs::read_to_string(&final_res.vtt_path).unwrap();
            assert!(vtt.contains("GTR::Google line 1"));
            assert!(vtt.contains("GTR::Google line 60"));

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn live_ffmpeg_extracts_embedded_mkv_subtitle_cues_when_available() {
        let Some(ffmpeg) = discover_ffmpeg_path() else {
            return;
        };

        let dir = std::env::temp_dir().join(format!(
            "aether-ffmpeg-sub-test-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = fs::create_dir_all(&dir);
        let srt_path = dir.join("en.srt");
        let mkv_path = dir.join("sample.mkv");

        fs::write(
            &srt_path,
            "1\n00:00:00,200 --> 00:00:01,500\nWe need to leave before dark.\n\n2\n00:00:01,600 --> 00:00:02,800\nStay quiet and follow me.\n",
        )
        .unwrap();

        let mut mux = Command::new(&ffmpeg);
        mux.args([
            "-y",
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x90:d=3:r=5",
            "-i",
        ])
        .arg(&srt_path)
        .args([
            "-c:v",
            "mpeg4",
            "-c:s",
            "srt",
            "-metadata:s:s:0",
            "language=eng",
        ])
        .arg(&mkv_path);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            mux.creation_flags(0x0800_0000);
        }

        let status = mux.status().expect("spawn ffmpeg mux");
        assert!(status.success(), "ffmpeg mux sample.mkv failed");

        crate::tokio_runtime().block_on(async {
            let mkv_str = mkv_path.to_string_lossy().to_string();
            let cues = extract_embedded_subtitle_cues(&ffmpeg, &mkv_str, None, 0)
                .await
                .expect("extract embedded subtitle by rel index");
            assert_eq!(cues.len(), 2);
            assert_eq!(cues[0].text, "We need to leave before dark.");
            assert_eq!(cues[1].text, "Stay quiet and follow me.");

            let cues_by_ff = extract_embedded_subtitle_cues(&ffmpeg, &mkv_str, Some(1), 0)
                .await
                .expect("extract embedded subtitle by ff_index=1");
            assert_eq!(cues_by_ff.len(), 2);
            assert_eq!(cues_by_ff[0].text, "We need to leave before dark.");
        });

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gemini_thinking_config_mapping_and_http_400_fallback() {
        assert_eq!(
            gemini_thinking_config_for_model("gemini-2.5-flash"),
            Some(json!({ "thinkingBudget": 0 }))
        );
        assert_eq!(
            gemini_thinking_config_for_model("gemini-2.5-flash-lite"),
            Some(json!({ "thinkingBudget": 0 }))
        );
        assert_eq!(
            gemini_thinking_config_for_model("GEMINI-2.5-FLASH-preview-05-20"),
            Some(json!({ "thinkingBudget": 0 }))
        );
        assert_eq!(
            gemini_thinking_config_for_model("gemini-2.5-pro"),
            Some(json!({ "thinkingBudget": 128 }))
        );
        assert_eq!(
            gemini_thinking_config_for_model("gemini-3-flash"),
            Some(json!({ "thinkingLevel": "minimal" }))
        );
        assert_eq!(
            gemini_thinking_config_for_model("gemini-3.0-pro"),
            Some(json!({ "thinkingLevel": "minimal" }))
        );
        assert_eq!(gemini_thinking_config_for_model("gemini-2.0-flash"), None);
        assert_eq!(gemini_thinking_config_for_model("gemini-1.5-pro"), None);
        assert_eq!(gemini_thinking_config_for_model("custom-model"), None);

        // Mock Gemini server returns HTTP 400 mentioning "thinking" on first request -> retries once without thinkingConfig
        crate::tokio_runtime().block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_srv = Arc::clone(&calls);

            let (base_url, srv) = spawn_mock_http_server(move |path, _hdrs, body| {
                assert!(path.ends_with("/models/gemini-2.5-flash-custom:generateContent"));
                let n = calls_srv.fetch_add(1, Ordering::SeqCst);
                let req: Value = serde_json::from_str(&body).unwrap();
                if n == 0 {
                    assert_eq!(
                        req["generationConfig"]["thinkingConfig"]["thinkingBudget"].as_u64(),
                        Some(0)
                    );
                    (
                        400,
                        json!({
                            "error": {
                                "message": "Invalid JSON payload: unknown field thinkingConfig"
                            }
                        })
                        .to_string(),
                    )
                } else {
                    assert!(
                        req["generationConfig"].get("thinkingConfig").is_none(),
                        "retry must omit thinkingConfig after HTTP 400 thinking error"
                    );
                    (
                        200,
                        json!({
                            "candidates": [{
                                "content": {
                                    "parts": [{ "text": "1|Karanlık çökmeden çıkmalıyız." }]
                                }
                            }]
                        })
                        .to_string(),
                    )
                }
            })
            .await;

            let http = reqwest::Client::new();
            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: "AIza-test-400-fallback".into(),
                base_url,
                model: "gemini-2.5-flash-custom".into(),
                ..Default::default()
            };
            let res = test_ai_connection(&http, &cfg)
                .await
                .expect("Gemini HTTP 400 thinkingConfig fallback succeeds");
            assert_eq!(res.sample_translation, "Karanlık çökmeden çıkmalıyız.");
            assert_eq!(calls.load(Ordering::SeqCst), 2);
            srv.abort();
        });
    }

    #[test]
    fn compact_protocol_prompt_and_parser_multiline_sentinel_and_html_tags() {
        assert_eq!(MULTILINE_SENTINEL, " \u{23CE} ");

        let sys = build_compact_system_prompt(AiSubtitleTone::NaturalCinema);
        assert!(sys.contains("<id>|"));
        assert!(sys.contains(MULTILINE_SENTINEL));

        let batch = vec![
            IndexedCue {
                id: 1,
                start_sec: 1.0,
                end_sec: 3.0,
                text: "<i>First line</i>\n<b>Second line</b>".to_string(),
            },
            IndexedCue {
                id: 2,
                start_sec: 4.0,
                end_sec: 6.0,
                text: "Wait for me!".to_string(),
            },
            IndexedCue {
                id: 3,
                start_sec: 7.0,
                end_sec: 9.0,
                text: "[Door slams]".to_string(),
            },
        ];
        let media = MediaSubtitleContext {
            title: "Severance".into(),
            media_type: "series".into(),
            season: Some(2),
            episode: Some(1),
            extra_note: None,
        };
        let prompt = build_compact_user_prompt(&batch, &media, &["Previously on the floor.".into()]);
        assert!(prompt.contains("Severance"));
        assert!(prompt.contains("Previously on the floor."));
        assert!(prompt.contains(&format!(
            "1|<i>First line</i>{MULTILINE_SENTINEL}<b>Second line</b>"
        )));
        assert!(prompt.contains("2|Wait for me!"));

        // Roundtrip with spaces around sentinel, tight sentinel without spaces, brackets, and fences
        let raw_response = format!(
            "<think>ignored</think>\n```text\n1|<i>İlk satır</i>{MULTILINE_SENTINEL}<b>İkinci satır</b>\n2|Beni bekle!\u{23CE}Hemen geliyorum.\n3|[Kapı çarpar] | Sessizlik\n```"
        );
        let parsed = parse_ai_batch_response(&raw_response, &[1, 2, 3]);
        assert_eq!(
            parsed.get(&1).map(String::as_str),
            Some("<i>İlk satır</i>\n<b>İkinci satır</b>")
        );
        assert_eq!(
            parsed.get(&2).map(String::as_str),
            Some("Beni bekle!\nHemen geliyorum.")
        );
        assert_eq!(
            parsed.get(&3).map(String::as_str),
            Some("[Kapı çarpar] | Sessizlik")
        );
    }

    #[test]
    fn deduplication_collapses_identical_cues_and_fans_out_to_all_timestamps() {
        let cues = vec![
            SubtitleCue { start_sec: 1.0, end_sec: 2.0, text: "Okay.".into() },
            SubtitleCue { start_sec: 3.0, end_sec: 4.0, text: "Let's go.".into() },
            SubtitleCue { start_sec: 5.0, end_sec: 6.0, text: "  Okay.  ".into() },
            SubtitleCue { start_sec: 7.0, end_sec: 8.0, text: "   ".into() },
            SubtitleCue { start_sec: 9.0, end_sec: 10.0, text: "Okay.".into() },
            SubtitleCue { start_sec: 11.0, end_sec: 12.0, text: "Let's go.".into() },
        ];

        let (unique, fanout) = deduplicate_cues_for_translation(&cues);
        assert_eq!(unique.len(), 2);
        assert_eq!(unique[0].id, 1);
        assert_eq!(unique[1].id, 2);
        assert_eq!(fanout.get(&1), Some(&vec![1, 3, 5]));
        assert_eq!(fanout.get(&2), Some(&vec![2, 6]));

        // End-to-end mock translation: server ONLY sees 2 unique cues, yet all 5 non-empty timestamps get Turkish!
        crate::tokio_runtime().block_on(async {
            let received_ids = Arc::new(std::sync::Mutex::new(Vec::<usize>::new()));
            let received_srv = Arc::clone(&received_ids);

            let (base_url, srv) = spawn_mock_http_server(move |_path, _hdrs, body| {
                let req: Value = serde_json::from_str(&body).unwrap();
                let user_text = req["contents"][0]["parts"][0]["text"].as_str().unwrap_or("");
                let items = extract_ids_and_en_from_prompt(user_text);
                let mut lines = Vec::new();
                for (id, en) in items {
                    received_srv.lock().unwrap().push(id);
                    let tr = match en.trim() {
                        "Okay." => "Tamam.",
                        "Let's go." => "Hadi gidelim.",
                        other => other,
                    };
                    lines.push(format!("{id}|{tr}"));
                }
                (
                    200,
                    json!({
                        "candidates": [{
                            "content": { "parts": [{ "text": lines.join("\n") }] }
                        }]
                    })
                    .to_string(),
                )
            })
            .await;

            let http = reqwest::Client::new();
            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: "AIza-dedup-test".into(),
                base_url,
                model: "gemini-2.5-flash".into(),
                ..Default::default()
            };
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-dedup-test-{}",
                uuid::Uuid::new_v4()
            ));
            let res = translate_cues_with_ai_progressive_in_dir(
                &http,
                &cfg,
                LocalAiModelPreset::default(),
                501,
                &cues,
                &MediaSubtitleContext::default(),
                "mock://dedup.srt",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("dedup translation succeeds");

            assert_eq!(*received_ids.lock().unwrap(), vec![1, 2]);
            let vtt = fs::read_to_string(&res.vtt_path).unwrap();
            assert_eq!(vtt.matches("Tamam.").count(), 3);
            assert_eq!(vtt.matches("Hadi gidelim.").count(), 2);

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn priority_batches_start_at_playback_cursor_ripple_forward_then_backfill() {
        // 50 unique cues spanning 2s..102s (cue i covers [2*i, 2*i + 1.5])
        let unique: Vec<IndexedCue> = (1..=50)
            .map(|i| IndexedCue {
                id: i,
                start_sec: i as f64 * 2.0,
                end_sec: i as f64 * 2.0 + 1.5,
                text: format!("Cue {i}"),
            })
            .collect();

        // Playback cursor at 50.0s -> cue 25 has start=50.0, end=51.5 (first cue with end_sec >= 50.0)
        let batches = build_priority_batches(&unique, Some(50.0), 6, 15);
        // Forward from cue 25..=50 (26 cues): Batch 0 = 25..=30 (6), Batch 1 = 31..=45 (15), Batch 2 = 46..=50 (5)
        // Backfill cue 1..=24 (24 cues): Batch 3 = 1..=15 (15), Batch 4 = 16..=24 (9)
        assert_eq!(batches.len(), 5);
        assert_eq!(batches[0].first().unwrap().id, 25);
        assert_eq!(batches[0].last().unwrap().id, 30);
        assert_eq!(batches[1].first().unwrap().id, 31);
        assert_eq!(batches[1].last().unwrap().id, 45);
        assert_eq!(batches[2].first().unwrap().id, 46);
        assert_eq!(batches[2].last().unwrap().id, 50);
        assert_eq!(batches[3].first().unwrap().id, 1);
        assert_eq!(batches[3].last().unwrap().id, 15);
        assert_eq!(batches[4].first().unwrap().id, 16);
        assert_eq!(batches[4].last().unwrap().id, 24);

        // Total coverage: every cue ID 1..=50 appears exactly once
        let mut all_ids: Vec<usize> = batches
            .iter()
            .flat_map(|b| b.iter().map(|c| c.id))
            .collect();
        all_ids.sort_unstable();
        assert_eq!(all_ids, (1..=50).collect::<Vec<_>>());

        // None or <= 1.0 starts from cue 1
        let from_start = build_priority_batches(&unique, Some(0.5), 6, 15);
        assert_eq!(from_start[0].first().unwrap().id, 1);
        assert_eq!(from_start[0].len(), 6);

        // Past-end timestamp safely falls back to cue 1 (never drops cues)
        let past_end = build_priority_batches(&unique, Some(9999.0), 6, 15);
        assert_eq!(past_end[0].first().unwrap().id, 1);
        assert_eq!(past_end.iter().map(Vec::len).sum::<usize>(), 50);

        // Live pipeline check: Batch 0 partial VTT immediately translates scene at priority_time_sec!
        crate::tokio_runtime().block_on(async {
            let (base_url, srv) = spawn_mock_http_server(move |_path, _hdrs, body| {
                let req: Value = serde_json::from_str(&body).unwrap();
                let user_text = req["contents"][0]["parts"][0]["text"].as_str().unwrap_or("");
                let items = extract_ids_and_en_from_prompt(user_text);
                let lines: Vec<String> = items
                    .into_iter()
                    .map(|(id, _)| format!("{id}|SahneTR-{id}"))
                    .collect();
                (
                    200,
                    json!({
                        "candidates": [{
                            "content": { "parts": [{ "text": lines.join("\n") }] }
                        }]
                    })
                    .to_string(),
                )
            })
            .await;

            let cues_en: Vec<SubtitleCue> = (1..=40)
                .map(|i| SubtitleCue {
                    start_sec: i as f64 * 2.0,
                    end_sec: i as f64 * 2.0 + 1.5,
                    text: format!("Scene EN {i}"),
                })
                .collect();
            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: "AIza-priority-test".into(),
                base_url,
                model: "gemini-2.5-flash".into(),
                ..Default::default()
            };
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-priority-test-{}",
                uuid::Uuid::new_v4()
            ));
            let http = reqwest::Client::new();
            let mut batch0_vtt: Option<String> = None;
            let final_res = translate_cues_with_ai_progressive_in_dir(
                &http,
                &cfg,
                LocalAiModelPreset::default(),
                502,
                &cues_en,
                &MediaSubtitleContext::default(),
                "mock://priority.srt",
                false,
                Some(50.0),
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |p| {
                    if batch0_vtt.is_none() && p.is_partial {
                        batch0_vtt = fs::read_to_string(&p.vtt_path).ok();
                    }
                },
            )
            .await
            .expect("priority translation succeeds");

            let partial = batch0_vtt.expect("must emit partial VTT right after Batch 0");
            assert!(
                partial.contains("SahneTR-25") && partial.contains("SahneTR-36"),
                "Batch 0 partial VTT must immediately translate playback cursor cues 25..=36"
            );
            assert!(
                partial.contains("Scene EN 1"),
                "Earlier cues must remain untranslated until backfill runs"
            );
            let final_vtt = fs::read_to_string(&final_res.vtt_path).unwrap();
            assert!(final_vtt.contains("SahneTR-1") && final_vtt.contains("SahneTR-40"));

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn mock_http_parallel_bounded_concurrency_and_aimd_429_backoff() {
        // Pure AIMD multiplicative decrease check
        let limit = AtomicUsize::new(provider_max_concurrency(AiSubtitleProvider::Gemini));
        assert_eq!(limit.load(Ordering::Relaxed), 5);
        drop_concurrency_aimd(&limit);
        assert_eq!(limit.load(Ordering::Relaxed), 2);
        drop_concurrency_aimd(&limit);
        assert_eq!(limit.load(Ordering::Relaxed), 1);
        drop_concurrency_aimd(&limit);
        assert_eq!(limit.load(Ordering::Relaxed), 1);

        // Real parallel HTTP concurrency verification:
        // 412 unique cues on Gemini (first=12, steady=80, max_concurrency=5) => 6 batches (12 + 5x80).
        // Each mock HTTP request sleeps 80ms asynchronously:
        // - Serial would take >= 6 * 80ms = 480ms with peak_in_flight == 1.
        // - Parallel Phase 1 (80ms) + Phase 2 (5 concurrent = 80ms) takes ~170-260ms with peak_in_flight >= 3!
        crate::tokio_runtime().block_on(async {
            let in_flight = Arc::new(AtomicUsize::new(0));
            let peak_in_flight = Arc::new(AtomicUsize::new(0));
            let total_requests = Arc::new(AtomicUsize::new(0));

            let in_flight_srv = Arc::clone(&in_flight);
            let peak_srv = Arc::clone(&peak_in_flight);
            let reqs_srv = Arc::clone(&total_requests);

            let (base_url, srv) = spawn_async_mock_http_server(move |_path, _hdrs, body| {
                let in_flight_c = Arc::clone(&in_flight_srv);
                let peak_c = Arc::clone(&peak_srv);
                let reqs_c = Arc::clone(&reqs_srv);
                async move {
                    reqs_c.fetch_add(1, Ordering::SeqCst);
                    let cur = in_flight_c.fetch_add(1, Ordering::SeqCst) + 1;
                    peak_c.fetch_max(cur, Ordering::SeqCst);

                    tokio::time::sleep(Duration::from_millis(80)).await;

                    in_flight_c.fetch_sub(1, Ordering::SeqCst);

                    let req: Value = serde_json::from_str(&body).unwrap();
                    let user_text = req["contents"][0]["parts"][0]["text"]
                        .as_str()
                        .unwrap_or("");
                    let items = extract_ids_and_en_from_prompt(user_text);
                    let lines: Vec<String> = items
                        .into_iter()
                        .map(|(id, _)| format!("{id}|TurboTR-{id}"))
                        .collect();
                    (
                        200,
                        json!({
                            "candidates": [{
                                "content": { "parts": [{ "text": lines.join("\n") }] }
                            }]
                        })
                        .to_string(),
                    )
                }
            })
            .await;

            let cues_en: Vec<SubtitleCue> = (1..=412)
                .map(|i| SubtitleCue {
                    start_sec: i as f64 * 2.0,
                    end_sec: i as f64 * 2.0 + 1.5,
                    text: format!("Unique episode dialogue line #{i}"),
                })
                .collect();

            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::Gemini,
                api_key: "AIza-turbo-parallel".into(),
                base_url,
                model: "gemini-2.5-flash-lite".into(),
                ..Default::default()
            };
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-parallel-test-{}",
                uuid::Uuid::new_v4()
            ));
            let http = reqwest::Client::builder()
                .pool_max_idle_per_host(12)
                .build()
                .unwrap();

            let started = Instant::now();
            let mut progress_events = 0usize;
            let final_res = translate_cues_with_ai_progressive_in_dir(
                &http,
                &cfg,
                LocalAiModelPreset::default(),
                503,
                &cues_en,
                &MediaSubtitleContext::default(),
                "mock://turbo-parallel.srt",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| progress_events += 1,
            )
            .await
            .expect("parallel wave translation succeeds");
            let elapsed = started.elapsed();

            let peak = peak_in_flight.load(Ordering::SeqCst);
            assert_eq!(total_requests.load(Ordering::SeqCst), 6);
            assert_eq!(progress_events, 6);
            assert!(
                peak >= 3,
                "expected true parallel Phase 2 concurrency (peak_in_flight >= 3), got {peak}"
            );
            assert!(
                elapsed < Duration::from_millis(430),
                "expected parallel execution significantly faster than serial 6x80ms (480ms), took {:?}",
                elapsed
            );

            let vtt = fs::read_to_string(&final_res.vtt_path).unwrap();
            let parsed_vtt = parse_subtitle_cues(&vtt);
            assert_eq!(parsed_vtt.len(), 412);
            for i in 1..=412 {
                assert_eq!(
                    parsed_vtt[i - 1].text,
                    format!("TurboTR-{i}"),
                    "cue #{i} mismatch after parallel merge"
                );
            }

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn glossary_extraction_sdh_cleanup_and_content_hash() {
        // 1. Smart SDH pre-cleanup
        assert_eq!(clean_sdh_text("[music playing]"), "");
        assert_eq!(clean_sdh_text("\u{266A} Dancing in the dark \u{266A}"), "");
        assert_eq!(clean_sdh_text("(sighs) We have to move."), "We have to move.");
        assert_eq!(
            clean_sdh_text("MAN: Look out!\n- OLD WOMAN: Behind you!"),
            "Look out!\n- Behind you!"
        );
        assert_eq!(
            clean_sdh_text("<i>[whispering]</i> DR. HOUSE: It's never lupus."),
            "It's never lupus."
        );
        assert_eq!(
            clean_sdh_text("<i>DR. HOUSE: It's never lupus.</i>"),
            "<i>It's never lupus.</i>"
        );
        // Must NOT strip mixed-case dialogue colons or timestamps!
        assert_eq!(
            clean_sdh_text("Wait: meet me at 10:30 sharp."),
            "Wait: meet me at 10:30 sharp."
        );
        assert_eq!(clean_sdh_text("- [groans]\n- I'm fine."), "- I'm fine.");

        // 2. Zero-latency proper-noun glossary pre-pass
        let cues = vec![
            SubtitleCue { start_sec: 1.0, end_sec: 3.0, text: "Tell Heisenberg we need more product in Albuquerque.".into() },
            SubtitleCue { start_sec: 4.0, end_sec: 6.0, text: "I saw Skyler and Heisenberg leave Albuquerque yesterday.".into() },
            SubtitleCue { start_sec: 7.0, end_sec: 9.0, text: "Nobody crosses Heisenberg in Albuquerque, understand?".into() },
            SubtitleCue { start_sec: 10.0, end_sec: 12.0, text: "Maybe we call Skyler before dark.".into() },
            SubtitleCue { start_sec: 13.0, end_sec: 15.0, text: "Tell Skyler it's over. WAIT!".into() },
        ];
        let cast = vec!["Bryan Cranston".to_string(), "Anna Gunn".to_string()];
        let started = Instant::now();
        let glossary = extract_proper_noun_glossary(&cues, Some("Breaking Bad"), &cast);
        assert!(started.elapsed() < Duration::from_millis(20));
        assert!(glossary.contains(&"Breaking Bad".to_string()));
        assert!(glossary.contains(&"Heisenberg".to_string()));
        assert!(glossary.contains(&"Albuquerque".to_string()));
        assert!(glossary.contains(&"Skyler".to_string()));
        assert!(glossary.contains(&"Bryan Cranston".to_string()));
        assert!(!glossary.iter().any(|g| g.eq_ignore_ascii_case("Tell") || g.eq_ignore_ascii_case("Maybe") || g.eq_ignore_ascii_case("WAIT")));
        assert!(glossary.len() <= 18);

        // Prompt injection includes compact glossary line
        let batch = vec![IndexedCue {
            id: 1,
            start_sec: 1.0,
            end_sec: 3.0,
            text: "Call Heisenberg.".into(),
        }];
        let compact_p = build_compact_user_prompt_with_glossary(
            &batch,
            &MediaSubtitleContext::default(),
            &[],
            &glossary,
        );
        assert!(compact_p.contains("Korunacak özel isimler: "));
        assert!(compact_p.contains("Heisenberg"));
        let json_p = build_user_prompt_with_glossary(
            &batch,
            &MediaSubtitleContext::default(),
            &[],
            &glossary,
        );
        assert!(json_p.contains("Korunacak özel isimler: "));
        assert!(json_p.contains("Albuquerque"));

        // 3. Content hash is deterministic and sensitive to content/timing changes
        let h1 = hash_cues_content(&cues);
        let h2 = hash_cues_content(&cues);
        assert_eq!(h1, h2);
        let mut modified = cues.clone();
        modified[0].text.push('!');
        assert_ne!(h1, hash_cues_content(&modified));
    }

    #[test]
    fn dedup_playback_cursor_priority_translates_repeated_cues_in_batch0() {
        // "Yes." appears at 10s (id=1), 1502s (id=26), and 2400s (id=40).
        // When resuming at 1500s, rep MUST be id=26 so "Yes." translates in Batch 0!
        let mut cues: Vec<SubtitleCue> = Vec::new();
        for i in 1..=40usize {
            let t = if i <= 25 {
                i as f64 * 10.0
            } else {
                1500.0 + (i - 25) as f64 * 2.0
            };
            let text = match i {
                1 | 26 | 40 => "Yes.".to_string(),
                2 | 27 => "Wait.".to_string(),
                _ => format!("Unique line #{i}"),
            };
            cues.push(SubtitleCue {
                start_sec: t,
                end_sec: t + 1.5,
                text,
            });
        }

        let (unique, fanout) = deduplicate_cues_for_translation_with_priority(&cues, Some(1500.0));
        let yes_cue = unique.iter().find(|c| c.text == "Yes.").unwrap();
        assert_eq!(
            yes_cue.id, 26,
            "representative for 'Yes.' must be occurrence #26 (>= 1500s), got #{}",
            yes_cue.id
        );
        assert_eq!(fanout.get(&26), Some(&vec![1, 26, 40]));

        let wait_cue = unique.iter().find(|c| c.text == "Wait.").unwrap();
        assert_eq!(wait_cue.id, 27);
        assert_eq!(fanout.get(&27), Some(&vec![2, 27]));

        let batches = build_priority_batches(&unique, Some(1500.0), 6, 15);
        let batch0_ids: Vec<usize> = batches[0].iter().map(|c| c.id).collect();
        assert!(
            batch0_ids.contains(&26) && batch0_ids.contains(&27),
            "Batch 0 at cursor 1500s must immediately include repeated 'Yes.' (#26) and 'Wait.' (#27): {:?}",
            batch0_ids
        );
    }

    #[test]
    fn live_btreemap_rolling_context_updates_across_phase2_waves() {
        crate::tokio_runtime().block_on(async {
            let seen_prompts = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
            let prompts_srv = Arc::clone(&seen_prompts);

            let (base_url, srv) = spawn_mock_http_server(move |_path, _hdrs, body| {
                let req: Value = serde_json::from_str(&body).unwrap();
                let user_msg = req["messages"][1]["content"].as_str().unwrap_or("").to_string();
                prompts_srv.lock().unwrap().push(user_msg.clone());
                let items = extract_ids_and_en_from_prompt(&user_msg);
                let out_items: Vec<Value> = items
                    .into_iter()
                    .map(|(id, _)| json!({ "id": id, "tr": format!("CanliBaglamTR-{id}") }))
                    .collect();
                let content = serde_json::to_string(&json!({ "items": out_items })).unwrap();
                (
                    200,
                    serde_json::to_string(&json!({
                        "choices": [{ "message": { "content": content } }]
                    }))
                    .unwrap(),
                )
            })
            .await;

            // BuiltinLocal (JSON mode, first=8, steady=14, concurrency=2): 50 cues -> 4 batches:
            // Batch 0: 1..=8, Batch 1: 9..=22, Batch 2: 23..=36, Batch 3: 37..=50.
            // Because concurrency=2, Batch 3 spawns AFTER Batch 1 or 2 finishes, so Batch 3 MUST see
            // freshly translated Phase 2 rolling context (id > 8), NOT frozen Batch 0 context!
            let cues_en: Vec<SubtitleCue> = (1..=50)
                .map(|i| SubtitleCue {
                    start_sec: i as f64 * 2.0,
                    end_sec: i as f64 * 2.0 + 1.5,
                    text: format!("Dialogue cue number {i}."),
                })
                .collect();

            let backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::BuiltinLocal,
                base_url: format!("{base_url}/v1"),
                api_key: None,
                model: "gemma-3-4b".into(),
                provider_label: "Ücretsiz Yerel AI".into(),
            };
            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::BuiltinLocal,
                context_window: 3,
                ..Default::default()
            };
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-live-ctx-test-{}",
                uuid::Uuid::new_v4()
            ));
            let http = reqwest::Client::new();
            let _ = translate_cues_with_resolved_backend_in_dir_with_hints(
                &http,
                backend,
                &cfg,
                801,
                &cues_en,
                &MediaSubtitleContext::default(),
                &AiTranslateHints::default(),
                "mock://live-ctx",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("live rolling context translation succeeds");

            let prompts = seen_prompts.lock().unwrap().clone();
            assert_eq!(prompts.len(), 4);
            let last_prompt = prompts.last().unwrap();
            assert!(
                last_prompt.contains("CanliBaglamTR-22")
                    || last_prompt.contains("CanliBaglamTR-36"),
                "later Phase 2 batch must receive live updated rolling context (not frozen Batch 0!): {last_prompt}"
            );

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
        });
    }

    #[test]
    fn content_hashed_cache_fallback_guard_lru_eviction_and_sdh_pipeline() {
        crate::tokio_runtime().block_on(async {
            let calls = Arc::new(AtomicUsize::new(0));
            let calls_srv = Arc::clone(&calls);
            let fail_parse = Arc::new(AtomicBool::new(false));
            let fail_srv = Arc::clone(&fail_parse);

            let (base_url, srv) = spawn_mock_http_server(move |_path, _hdrs, body| {
                calls_srv.fetch_add(1, Ordering::SeqCst);
                if fail_srv.load(Ordering::SeqCst) {
                    // Return unparseable garbage so batch falls back to raw English!
                    return (
                        200,
                        json!({ "choices": [{ "message": { "content": "totally unparseable gibberish" } }] })
                            .to_string(),
                    );
                }
                let req: Value = serde_json::from_str(&body).unwrap();
                let user_msg = req["messages"][1]["content"].as_str().unwrap_or("");
                let items = extract_ids_and_en_from_prompt(user_msg);
                let lines: Vec<String> = items
                    .into_iter()
                    .map(|(id, en)| format!("{id}|TR({en})"))
                    .collect();
                (
                    200,
                    json!({ "choices": [{ "message": { "content": lines.join("\n") } }] })
                        .to_string(),
                )
            })
            .await;

            let cues = vec![
                SubtitleCue { start_sec: 1.0, end_sec: 2.0, text: "[music playing]".into() },
                SubtitleCue { start_sec: 3.0, end_sec: 4.5, text: "MAN: Hello Heisenberg.".into() },
                SubtitleCue { start_sec: 5.0, end_sec: 6.5, text: "(sighs) Let's go.".into() },
            ];
            let backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::OpenAiCompatible,
                base_url: format!("{base_url}/v1"),
                api_key: Some("sk-test".into()),
                model: "gpt-4o-mini".into(),
                provider_label: "OpenAI Uyumlu".into(),
            };
            let cfg = AiSubtitleConfig {
                provider: AiSubtitleProvider::OpenAiCompatible,
                api_key: "sk-test".into(),
                ..Default::default()
            };
            let hints = AiTranslateHints {
                title: Some("Breaking Bad".into()),
                cast_names: vec!["Bryan Cranston".into()],
                strip_sdh: true,
            };
            let cache_dir = std::env::temp_dir().join(format!(
                "aether-cache-guard-test-{}",
                uuid::Uuid::new_v4()
            ));
            let http = reqwest::Client::new();

            // 1. >10% fallback batch MUST NOT pollute persistent final_tr_path!
            fail_parse.store(true, Ordering::SeqCst);
            let bad_res = translate_cues_with_resolved_backend_in_dir_with_hints(
                &http,
                backend.clone(),
                &cfg,
                901,
                &cues,
                &MediaSubtitleContext::default(),
                &hints,
                "https://debrid-1.example/token-aaa/movie.mkv|embedded:0",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("fallback run still returns ephemeral output");
            assert!(bad_res.vtt_path.to_string_lossy().contains("_uncached_"));
            assert!(!bad_res.from_cache);

            // 2. Subsequent healthy run does NOT hit poisoned cache and translates cleanly (skipping [music playing]!)
            fail_parse.store(false, Ordering::SeqCst);
            let calls_before = calls.load(Ordering::SeqCst);
            let good_res = translate_cues_with_resolved_backend_in_dir_with_hints(
                &http,
                backend.clone(),
                &cfg,
                902,
                &cues,
                &MediaSubtitleContext::default(),
                &hints,
                "https://debrid-1.example/token-aaa/movie.mkv|embedded:0",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("healthy translation succeeds");
            assert!(!good_res.from_cache);
            assert!(calls.load(Ordering::SeqCst) > calls_before);
            let good_vtt = fs::read_to_string(&good_res.vtt_path).unwrap();
            assert!(!good_vtt.contains("[music playing]"), "pure SDH cue must be stripped");
            assert!(good_vtt.contains("TR(Hello Heisenberg.)"));
            assert!(good_vtt.contains("TR(Let's go.)"));

            // 3. Re-watching via a COMPLETELY DIFFERENT volatile Debrid URL hits 0ms content-hashed cache!
            let calls_after_good = calls.load(Ordering::SeqCst);
            let rewatched = translate_cues_with_resolved_backend_in_dir_with_hints(
                &http,
                backend.clone(),
                &cfg,
                903,
                &cues,
                &MediaSubtitleContext::default(),
                &hints,
                "https://debrid-99.example/brand-new-volatile-token/movie.mkv|embedded:0",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("volatile Debrid URL re-watch must hit content-hashed cache");
            assert!(rewatched.from_cache);
            assert_eq!(calls.load(Ordering::SeqCst), calls_after_good);

            // 4. All-SDH edge case falls back safely to original cues instead of empty output
            let all_sdh = vec![
                SubtitleCue { start_sec: 1.0, end_sec: 2.0, text: "(applause)".into() },
                SubtitleCue { start_sec: 3.0, end_sec: 4.0, text: "[cheering]".into() },
            ];
            let sdh_fallback = translate_cues_with_resolved_backend_in_dir_with_hints(
                &http,
                backend,
                &cfg,
                904,
                &all_sdh,
                &MediaSubtitleContext::default(),
                &hints,
                "mock://all-sdh",
                false,
                None,
                Arc::new(AtomicBool::new(false)),
                &cache_dir,
                |_| {},
            )
            .await
            .expect("all-SDH fallback must not fail or produce empty VTT");
            let sdh_vtt = fs::read_to_string(&sdh_fallback.vtt_path).unwrap();
            assert!(sdh_vtt.contains("TR((applause))"));

            // 5. LRU eviction enforces max_files & max_bytes while keeping protected files
            let lru_dir = std::env::temp_dir().join(format!(
                "aether-lru-cache-test-{}",
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&lru_dir).unwrap();
            let mut paths = Vec::new();
            for i in 0..8usize {
                let p = lru_dir.join(format!("entry_{i:02}_tr.vtt"));
                write_file_atomic(&p, &"A".repeat(1024)).unwrap();
                std::thread::sleep(Duration::from_millis(15));
                paths.push(p);
            }
            // Also test repeated atomic overwrite of an existing file via MoveFileExW
            for round in 0..5 {
                write_file_atomic(&paths[7], &format!("WEBVTT\n\nround-{round}\n")).unwrap();
            }
            assert!(fs::read_to_string(&paths[7]).unwrap().contains("round-4"));

            enforce_ai_cache_limits(&lru_dir, 4, 1024 * 1024, &[paths[0].as_path()]);
            let remaining: Vec<PathBuf> = fs::read_dir(&lru_dir)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .collect();
            assert_eq!(remaining.len(), 4);
            assert!(paths[0].is_file(), "protected keep_path must never be evicted");
            assert!(paths[7].is_file(), "newest entry must remain");

            srv.abort();
            let _ = fs::remove_dir_all(&cache_dir);
            let _ = fs::remove_dir_all(&lru_dir);
        });
    }

    #[test]
    fn downloader_reuses_subtitles_rs_rejecting_html_and_filtering_zip_junk() {
        crate::tokio_runtime().block_on(async {
            let (base_url, srv) = spawn_mock_http_server(|path, _hdrs, _| {
                if path == "/error.html" {
                    return (
                        200,
                        "<!DOCTYPE html><html><head><title>403 Forbidden</title></head><body>Cloudflare</body></html>".into(),
                    );
                }
                (404, "not found".into())
            })
            .await;

            let http = ai_subtitle_pooled_client();
            let html_err = download_and_parse_subtitle_cues(http, &format!("{base_url}/error.html"))
                .await
                .unwrap_err();
            assert!(matches!(html_err, AiSubtitleError::Parse(_)));

            let fake_err = download_and_parse_subtitle_cues(
                http,
                "https://subsource.strem.top/error-subtitle/error_api_key_missing.srt",
            )
            .await
            .unwrap_err();
            assert!(matches!(fake_err, AiSubtitleError::Parse(_)));

            srv.abort();
        });
    }

    #[test]
    fn live_ffmpeg_dual_window_extraction_and_anchor_sync() {
        let Some(ffmpeg) = discover_ffmpeg_path() else {
            return;
        };

        let dir = std::env::temp_dir().join(format!(
            "aether-ffmpeg-win-test-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = fs::create_dir_all(&dir);
        let srt_path = dir.join("en.srt");
        let mkv_path = dir.join("windowed.mkv");

        // Build a 16-second clip with 12 cues and verify dual/single window extraction restores timestamps cleanly.
        let mut srt = String::new();
        for i in 0..12 {
            let s = i as f64 * 1.2 + 0.5;
            let e = s + 0.9;
            srt.push_str(&format!(
                "{}\n00:00:{:02},{:03} --> 00:00:{:02},{:03}\nEmbedded anchor line #{i}.\n\n",
                i + 1,
                s as u32,
                ((s.fract()) * 1000.0).round() as u32,
                e as u32,
                ((e.fract()) * 1000.0).round() as u32,
            ));
        }
        fs::write(&srt_path, &srt).unwrap();

        let mut mux = Command::new(&ffmpeg);
        mux.args([
            "-y",
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=c=black:s=160x90:d=16:r=5",
            "-i",
        ])
        .arg(&srt_path)
        .args(["-c:v", "mpeg4", "-c:s", "srt"])
        .arg(&mkv_path);

        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            mux.creation_flags(0x0800_0000);
        }

        let status = mux.status().expect("spawn ffmpeg mux");
        assert!(status.success(), "ffmpeg mux windowed.mkv failed");

        crate::tokio_runtime().block_on(async {
            let mkv_str = mkv_path.to_string_lossy().to_string();
            let extracted = extract_embedded_subtitle_windows_with_ffmpeg(&ffmpeg, &mkv_str, 0, 16.0)
                .await
                .expect("window extraction succeeds");
            assert_eq!(extracted.len(), 12);
            assert!((extracted[0].start_sec - 0.5).abs() < 0.15);
            assert!((extracted[11].start_sec - 13.7).abs() < 0.15);

            // Feed extracted embedded cues into pure-Rust anchor sync against +3.4s shifted online cues!
            let shifted_online: Vec<SubtitleCue> = extracted
                .iter()
                .map(|c| SubtitleCue {
                    start_sec: c.start_sec + 3.4,
                    end_sec: c.end_sec + 3.4,
                    text: format!("TR: {}", c.text),
                })
                .collect();
            let sync = crate::core::subtitles::compute_anchor_alignment(&extracted, &shifted_online)
                .expect("anchor alignment must lock onto shifted online subtitle");
            assert!((sync.affine_a - 1.0).abs() < 0.005);
            assert!((sync.offset_b - (-3.4)).abs() < 0.25);
        });

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn discover_ffmpeg_path_checks_managed_runtime_as_priority_6() {
        let root = std::env::temp_dir().join(format!(
            "aether-ffmpeg-discover-test-{}",
            uuid::Uuid::new_v4()
        ));
        let exe_dir = root.join("exe");
        let local = root.join("local");
        let path_dir = root.join("path");
        let managed_dir = root.join("roaming").join("aether-gpui").join("runtime");
        fs::create_dir_all(&exe_dir).unwrap();
        fs::create_dir_all(&path_dir).unwrap();
        fs::create_dir_all(&managed_dir).unwrap();

        let exe_name = if cfg!(target_os = "windows") {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };

        // Empty -> None
        assert!(discover_ffmpeg_path_in(
            None,
            Some(&exe_dir),
            Some(&local),
            Some(path_dir.as_os_str()),
            Some(&managed_dir),
        )
        .is_none());

        // Priority 6: managed runtime ffmpeg.exe discovered when Priorities 1..5 are absent
        let managed_ff = managed_dir.join(exe_name);
        fs::write(&managed_ff, b"stub-managed").unwrap();
        assert_eq!(
            discover_ffmpeg_path_in(
                None,
                Some(&exe_dir),
                Some(&local),
                Some(path_dir.as_os_str()),
                Some(&managed_dir),
            ),
            Some(managed_ff.clone())
        );

        // Priority 5 (PATH) beats Priority 6
        let path_ff = path_dir.join(exe_name);
        fs::write(&path_ff, b"stub-path").unwrap();
        assert_eq!(
            discover_ffmpeg_path_in(
                None,
                Some(&exe_dir),
                Some(&local),
                Some(path_dir.as_os_str()),
                Some(&managed_dir),
            ),
            Some(path_ff)
        );

        // Priority 3 (Programs\Stremio) beats PATH & managed
        let stremio_dir = local.join("Programs").join("Stremio");
        fs::create_dir_all(&stremio_dir).unwrap();
        let stremio_ff = stremio_dir.join(exe_name);
        fs::write(&stremio_ff, b"stub-stremio").unwrap();
        assert_eq!(
            discover_ffmpeg_path_in(
                None,
                Some(&exe_dir),
                Some(&local),
                Some(path_dir.as_os_str()),
                Some(&managed_dir),
            ),
            Some(stremio_ff)
        );

        // Priority 1 (explicit env override) wins over all
        let explicit_ff = root.join("explicit-ffmpeg.exe");
        fs::write(&explicit_ff, b"stub-explicit").unwrap();
        assert_eq!(
            discover_ffmpeg_path_in(
                Some(explicit_ff.as_os_str()),
                Some(&exe_dir),
                Some(&local),
                Some(path_dir.as_os_str()),
                Some(&managed_dir),
            ),
            Some(explicit_ff)
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn openai_compatible_base_url_normalizes_root_v1_and_full_endpoints() {
        assert_eq!(
            normalize_openai_chat_completions_url("http://127.0.0.1:1234"),
            "http://127.0.0.1:1234/v1/chat/completions"
        );
        assert_eq!(
            normalize_openai_chat_completions_url("http://127.0.0.1:1234/"),
            "http://127.0.0.1:1234/v1/chat/completions"
        );
        assert_eq!(
            normalize_openai_chat_completions_url("https://api.deepseek.com"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_openai_chat_completions_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_openai_chat_completions_url("https://api.groq.com/openai/v1/"),
            "https://api.groq.com/openai/v1/chat/completions"
        );
        assert_eq!(
            normalize_openai_chat_completions_url("https://openrouter.ai/api/v1/chat/completions"),
            "https://openrouter.ai/api/v1/chat/completions"
        );

        // Live mock verification: root URL without /v1 hits /v1/chat/completions
        crate::tokio_runtime().block_on(async {
            let seen_path = Arc::new(std::sync::Mutex::new(String::new()));
            let seen_srv = Arc::clone(&seen_path);
            let (base_url, srv) = spawn_mock_http_server(move |path, _hdrs, _body| {
                *seen_srv.lock().unwrap() = path;
                (
                    200,
                    json!({
                        "choices": [{ "message": { "content": "1|Merhaba" } }]
                    })
                    .to_string(),
                )
            })
            .await;

            let backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::OpenAiCompatible,
                base_url,
                api_key: None,
                model: "local-qwen".into(),
                provider_label: "Yerel OpenAI Sunucusu".into(),
            };
            let res = call_openai_compatible_chat(
                ai_subtitle_pooled_client(),
                &backend,
                "sys",
                "1|Hello",
                false,
            )
            .await
            .expect("root base_url must succeed via /v1/chat/completions");
            assert_eq!(res, "1|Merhaba");
            assert_eq!(seen_path.lock().unwrap().as_str(), "/v1/chat/completions");
            srv.abort();
        });
    }

    #[test]
    fn reverso_and_google_preserve_two_speaker_dialogue_line_breaks() {
        assert_eq!(
            split_cue_speaker_turns("We need to leave\nbefore dark."),
            vec!["We need to leave before dark.".to_string()]
        );
        assert_eq!(
            split_cue_speaker_turns("- Hello\n- Hi"),
            vec!["- Hello".to_string(), "- Hi".to_string()]
        );
        assert_eq!(
            split_cue_speaker_turns("- We need to\nleave now.\n- Okay!"),
            vec!["- We need to leave now.".to_string(), "- Okay!".to_string()]
        );

        crate::tokio_runtime().block_on(async {
            // Mock Reverso server: translates "- Hello" -> "- Merhaba" and strips dash on "- Hi" -> "Selam"
            // to prove both dash preservation AND dash restoration on multi-speaker turns.
            let (reverso_url, rev_srv) = spawn_mock_http_server(move |_path, _hdrs, body| {
                let req: Value = serde_json::from_str(&body).unwrap();
                let input = req["input"].as_str().unwrap_or("");
                let lines: Vec<String> = input
                    .lines()
                    .map(|l| match l {
                        "- Hello" => "- Merhaba".to_string(),
                        "- Hi" => "Selam".to_string(),
                        "Single wrapped sentence." => "Tek sarılmış cümle.".to_string(),
                        other => format!("TR {other}"),
                    })
                    .collect();
                (200, json!({ "translation": [lines.join("\n")] }).to_string())
            })
            .await;

            // Mock Google GTX server returning separate lines cleanly
            let (google_url, goo_srv) = spawn_mock_http_server(move |_path, _hdrs, body| {
                let q_raw = body.strip_prefix("q=").unwrap_or(&body);
                let decoded = urlencoding::decode(q_raw).unwrap_or_default();
                let lines: Vec<String> = decoded
                    .lines()
                    .map(|l| match l {
                        "- Hello" => "- Merhaba".to_string(),
                        "- Hi" => "- Selam".to_string(),
                        "Single wrapped sentence." => "Tek sarılmış cümle.".to_string(),
                        other => format!("GTR {other}"),
                    })
                    .collect();
                (
                    200,
                    json!([[[lines.join("\n"), decoded, null, null, 10]], null, "en"]).to_string(),
                )
            })
            .await;

            let cues = vec![
                IndexedCue {
                    id: 1,
                    start_sec: 1.0,
                    end_sec: 3.0,
                    text: "- Hello\n- Hi".to_string(),
                },
                IndexedCue {
                    id: 2,
                    start_sec: 4.0,
                    end_sec: 6.0,
                    text: "Single wrapped\nsentence.".to_string(),
                },
            ];

            let http = ai_subtitle_pooled_client();
            let rev_backend = ResolvedAiBackend {
                provider: AiSubtitleProvider::FreeCloud,
                base_url: reverso_url,
                api_key: None,
                model: FREE_CLOUD_MODEL_ID.to_string(),
                provider_label: "Ücretsiz Bulut".to_string(),
            };
            let rev_map = translate_batch_free_cloud_reverso(
                http,
                &rev_backend,
                &cues,
                &AtomicBool::new(false),
            )
            .await
            .expect("Reverso multi-speaker translation must succeed");
            assert_eq!(rev_map.get(&1).map(String::as_str), Some("- Merhaba\n- Selam"));
            assert_eq!(
                rev_map.get(&2).map(String::as_str),
                Some("Tek sarılmış cümle.")
            );

            let goo_map = translate_batch_google_translate(
                http,
                &cues,
                Some(&google_url),
                &AtomicBool::new(false),
            )
            .await
            .expect("Google multi-speaker translation must succeed");
            assert_eq!(goo_map.get(&1).map(String::as_str), Some("- Merhaba\n- Selam"));
            assert_eq!(
                goo_map.get(&2).map(String::as_str),
                Some("Tek sarılmış cümle.")
            );

            rev_srv.abort();
            goo_srv.abort();
        });
    }
}
