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
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub use crate::core::config::{
    AiSubtitleConfig, AiSubtitleProvider, AiSubtitleTone, LocalAiModelPreset,
};
use crate::core::config::app_data_dir;
use crate::core::local_ai::{
    ensure_builtin_local_ai_running, inspect_local_ai_status, touch_local_ai_activity,
    LocalAiInstallStatus, BUILTIN_LOCAL_AI_ENDPOINT,
};
use crate::core::subtitles::{
    cues_to_dual_vtt, cues_to_vtt, decode_subtitle_bytes, hash_subtitle_key, parse_subtitle_cues,
    SubtitleCue,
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
const MAX_SUBTITLE_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;
const FFMPEG_TIMEOUT_SECS: u64 = 30;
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
    let mut out = String::with_capacity(batch.len() * 48 + 128);
    let header = media_ctx.prompt_header();
    if !header.is_empty() {
        out.push_str("Yapım: ");
        out.push_str(&header);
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
    let mut out = String::new();
    let header = media_ctx.prompt_header();
    if !header.is_empty() {
        out.push_str("Yapım bilgisi: ");
        out.push_str(&header);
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

async fn call_openai_compatible_chat(
    http: &reqwest::Client,
    backend: &ResolvedAiBackend,
    system_prompt: &str,
    user_prompt: &str,
    include_response_format: bool,
) -> Result<String, AiSubtitleError> {
    let base = backend.base_url.trim_end_matches('/');
    let url = if base.ends_with("/chat/completions") {
        base.to_string()
    } else if base.ends_with("/v1") {
        format!("{base}/chat/completions")
    } else if backend.provider == AiSubtitleProvider::BuiltinLocal {
        format!("{base}/v1/chat/completions")
    } else {
        format!("{base}/chat/completions")
    };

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
    let mut non_empty: Vec<(usize, String)> = Vec::with_capacity(batch.len());
    for cue in batch {
        let single_line = prepare_reverso_single_line(&cue.text);
        if single_line.is_empty() {
            out.insert(cue.id, cue.text.clone());
        } else {
            non_empty.push((cue.id, single_line));
        }
    }

    if non_empty.is_empty() {
        return Ok(out);
    }

    let mut work_stack: Vec<&[(usize, String)]> = vec![&non_empty[..]];
    while let Some(slice) = work_stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        if slice.is_empty() {
            continue;
        }

        let joined = slice
            .iter()
            .map(|(_, line)| line.as_str())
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
                out.insert(slice[0].0, clean);
            }
            continue;
        }

        if let Some(aligned) = split_reverso_aligned_lines(&translated, slice.len()) {
            for ((id, _), tr) in slice.iter().zip(aligned) {
                out.insert(*id, tr);
            }
        } else {
            // Line-count mismatch -> bisect cleanly into left & right halves (down to 1 cue)
            let mid = slice.len() / 2;
            let (left, right) = slice.split_at(mid);
            work_stack.push(right);
            work_stack.push(left);
            sleep_cancellable(Duration::from_millis(60), cancel).await?;
        }
    }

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
    let mut non_empty: Vec<(usize, String)> = Vec::with_capacity(cues.len());
    for cue in cues {
        let single_line = prepare_reverso_single_line(&cue.text);
        if single_line.is_empty() {
            out.insert(cue.id, cue.text.clone());
        } else {
            non_empty.push((cue.id, single_line));
        }
    }

    if non_empty.is_empty() {
        return Ok(out);
    }

    let mut work_stack: Vec<&[(usize, String)]> = vec![&non_empty[..]];
    while let Some(slice) = work_stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(AiSubtitleError::Cancelled);
        }
        if slice.is_empty() {
            continue;
        }

        let joined = slice
            .iter()
            .map(|(_, line)| line.as_str())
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
                out.insert(slice[0].0, clean);
            }
            continue;
        }

        if let Some(aligned) = split_reverso_aligned_lines(&translated, slice.len()) {
            for ((id, _), tr) in slice.iter().zip(aligned) {
                out.insert(*id, tr);
            }
        } else {
            let mid = slice.len() / 2;
            let (left, right) = slice.split_at(mid);
            work_stack.push(right);
            work_stack.push(left);
            sleep_cancellable(Duration::from_millis(50), cancel).await?;
        }
    }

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
            build_compact_user_prompt(batch, media_ctx, prev_en_context),
            false,
        )
    } else {
        (
            build_system_prompt(tone),
            build_user_prompt(batch, media_ctx, rolling_context),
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
            build_compact_user_prompt(&missing, media_ctx, prev_en_context)
        } else {
            build_user_prompt(&missing, media_ctx, rolling_context)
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
/// representative `IndexedCue`s, returning `(unique_cues, fanout_map)` where
/// `fanout_map[representative_id]` holds EVERY `1-based` cue ID sharing that exact trimmed text.
pub fn deduplicate_cues_for_translation(
    cues: &[SubtitleCue],
) -> (Vec<IndexedCue>, HashMap<usize, Vec<usize>>) {
    let mut unique_cues = Vec::with_capacity(cues.len());
    let mut fanout_map: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut text_to_rep: HashMap<String, usize> = HashMap::new();

    for (idx, cue) in cues.iter().enumerate() {
        let trimmed = cue.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cue_id = idx + 1;
        if let Some(&rep_id) = text_to_rep.get(trimmed) {
            fanout_map.entry(rep_id).or_default().push(cue_id);
        } else {
            text_to_rep.insert(trimmed.to_string(), cue_id);
            unique_cues.push(IndexedCue {
                id: cue_id,
                start_sec: cue.start_sec,
                end_sec: cue.end_sec,
                text: cue.text.clone(),
            });
            fanout_map.insert(cue_id, vec![cue_id]);
        }
    }

    (unique_cues, fanout_map)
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
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| AiSubtitleError::Network(format!("Önbellek dizini oluşturulamadı: {e}")))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.tmp.{}.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("ai_sub.vtt"),
        std::process::id(),
        seq
    );
    let tmp_path = path.with_file_name(tmp_name);
    fs::write(&tmp_path, content)
        .map_err(|e| AiSubtitleError::Network(format!("Geçici altyazı yazılamadı: {e}")))?;

    if fs::rename(&tmp_path, path).is_err() {
        let _ = fs::remove_file(&tmp_path);
        fs::write(path, content)
            .map_err(|e| AiSubtitleError::Network(format!("Altyazı dosyası yazılamadı: {e}")))?;
    }
    Ok(())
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

    let cache_hash = hash_subtitle_key(&format!(
        "v1|{}|{}|{}",
        source_key,
        backend.cache_tag(),
        cfg.tone.id_str()
    ));
    let final_tr_path = cache_dir.join(format!("{cache_hash}_tr.vtt"));
    let final_dual_path = cache_dir.join(format!("{cache_hash}_dual.vtt"));
    let partial_tr_path = cache_dir.join(format!("{cache_hash}_partial_tr.vtt"));
    let partial_dual_path = cache_dir.join(format!("{cache_hash}_partial_dual.vtt"));

    // Instant 0ms disk cache hit!
    if final_tr_path.is_file() {
        if let Ok(existing_raw) = fs::read_to_string(&final_tr_path) {
            let parsed_tr = parse_subtitle_cues(&existing_raw);
            if !parsed_tr.is_empty() {
                let dual_opt = if generate_dual {
                    if !final_dual_path.is_file() {
                        let _ = write_file_atomic(
                            &final_dual_path,
                            &cues_to_dual_vtt(&parsed_tr, cues_en),
                        );
                    }
                    Some(final_dual_path)
                } else {
                    None
                };
                let progress = AiTranslationProgress {
                    job_id,
                    translated_cues: total_cues,
                    total_cues,
                    percent: 100,
                    provider_label: backend.provider_label,
                    model: backend.model,
                    vtt_path: final_tr_path,
                    dual_vtt_path: dual_opt,
                    is_partial: false,
                    from_cache: true,
                };
                on_progress(progress.clone());
                return Ok(progress);
            }
        }
    }

    // 1. Whole-episode exact-string deduplication
    let (unique_cues, fanout_map) = deduplicate_cues_for_translation(cues_en);
    if unique_cues.is_empty() {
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
    let mut working_cues: Vec<SubtitleCue> = cues_en.to_vec();
    let ctx_window = cfg.context_window.clamp(0, 6);

    let max_concurrency = provider_max_concurrency(backend.provider);
    let active_limit = Arc::new(AtomicUsize::new(max_concurrency));
    let rate_limit_hits = Arc::new(AtomicUsize::new(0));

    let allow_auto_google_fallback = cfg.provider == AiSubtitleProvider::Auto
        && backend.provider == AiSubtitleProvider::FreeCloud
        && backend.base_url.trim() == FREE_CLOUD_REVERSO_URL;
    let google_failover_active = Arc::new(AtomicBool::new(false));
    let primary_backend = Arc::new(backend);
    let google_fallback = Arc::new(ResolvedAiBackend {
        provider: AiSubtitleProvider::GoogleTranslate,
        base_url: GOOGLE_TRANSLATE_GTX_URL.to_string(),
        api_key: None,
        model: GOOGLE_TRANSLATE_MODEL_ID.to_string(),
        provider_label: "Google Translate".to_string(),
    });

    let apply_and_fanout = |working: &mut [SubtitleCue],
                            translated_count: &mut usize,
                            batch: &[IndexedCue],
                            translated_map: &HashMap<usize, String>| {
        for cue in batch {
            let final_text = translated_map
                .get(&cue.id)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| cue.text.clone());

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
    };

    let current_backend_labels = || -> (String, String) {
        if google_failover_active.load(Ordering::Relaxed) {
            (
                google_fallback.provider_label.clone(),
                google_fallback.model.clone(),
            )
        } else {
            (
                primary_backend.provider_label.clone(),
                primary_backend.model.clone(),
            )
        }
    };

    // 3. Phase 1: Fast-Start Batch 0 (current playback cursor -> first subtitles in ~0.8-1.2s!)
    let mut batch_iter = batches.into_iter();
    let Some(batch0) = batch_iter.next() else {
        return Err(AiSubtitleError::EmptySubtitles);
    };
    let prev_en_0 = preceding_en_context(cues_en, &batch0, 2);
    let translated_map_0 = run_single_batch_with_failover(
        http,
        &primary_backend,
        &google_fallback,
        allow_auto_google_fallback,
        &google_failover_active,
        &batch0,
        media_ctx,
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

    // Seed rolling context for JSON-mode local runtimes (Ollama / BuiltinLocal) without serializing Phase 2
    let mut phase1_rolling_ctx: Vec<(String, String)> = Vec::new();
    if ctx_window > 0 && !uses_compact_line_protocol(primary_backend.provider) {
        for cue in batch0.iter().rev().take(ctx_window).rev() {
            let tr = translated_map_0
                .get(&cue.id)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| cue.text.clone());
            phase1_rolling_ctx.push((cue.text.clone(), tr));
        }
    }

    apply_and_fanout(
        &mut working_cues,
        &mut translated_so_far,
        &batch0,
        &translated_map_0,
    );
    let mut completed_batches = 1usize;

    {
        let is_last = completed_batches == total_batches;
        let percent = if is_last {
            100
        } else {
            ((translated_so_far * 100) / total_cues).clamp(1, 99) as u8
        };
        let (provider_label, model) = current_backend_labels();
        let tr_vtt = cues_to_vtt(&working_cues);
        let dual_vtt = if generate_dual {
            Some(cues_to_dual_vtt(&working_cues, cues_en))
        } else {
            None
        };

        if is_last {
            write_file_atomic(&final_tr_path, &tr_vtt)?;
            if partial_tr_path.is_file() {
                let _ = write_file_atomic(&partial_tr_path, &tr_vtt);
            }
            let dual_path_opt = if let Some(ref dual_content) = dual_vtt {
                write_file_atomic(&final_dual_path, dual_content)?;
                if partial_dual_path.is_file() {
                    let _ = write_file_atomic(&partial_dual_path, dual_content);
                }
                Some(final_dual_path)
            } else {
                None
            };
            let final_progress = AiTranslationProgress {
                job_id,
                translated_cues: total_cues,
                total_cues,
                percent: 100,
                provider_label,
                model,
                vtt_path: final_tr_path,
                dual_vtt_path: dual_path_opt,
                is_partial: false,
                from_cache: false,
            };
            on_progress(final_progress.clone());
            return Ok(final_progress);
        }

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
            provider_label,
            model,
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
            let prev_en = preceding_en_context(cues_en, &batch, 2);
            let http_c = http.clone();
            let primary_c = Arc::clone(&primary_backend);
            let fallback_c = Arc::clone(&google_fallback);
            let failover_c = Arc::clone(&google_failover_active);
            let media_c = media_ctx.clone();
            let rolling_c = phase1_rolling_ctx.clone();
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

        apply_and_fanout(
            &mut working_cues,
            &mut translated_so_far,
            &batch,
            &translated_map,
        );
        completed_batches += 1;

        let is_last = completed_batches == total_batches;
        let percent = if is_last {
            100
        } else {
            ((translated_so_far * 100) / total_cues).clamp(1, 99) as u8
        };
        let (provider_label, model) = current_backend_labels();

        let tr_vtt = cues_to_vtt(&working_cues);
        let dual_vtt = if generate_dual {
            Some(cues_to_dual_vtt(&working_cues, cues_en))
        } else {
            None
        };

        if !is_last {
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
                provider_label,
                model,
                vtt_path: partial_tr_path.clone(),
                dual_vtt_path: dual_path_opt,
                is_partial: true,
                from_cache: false,
            });
        } else {
            write_file_atomic(&final_tr_path, &tr_vtt)?;
            // Keep partial file synchronized too in case MPV is reloading it in-place.
            if partial_tr_path.is_file() {
                let _ = write_file_atomic(&partial_tr_path, &tr_vtt);
            }
            let dual_path_opt = if let Some(ref dual_content) = dual_vtt {
                write_file_atomic(&final_dual_path, dual_content)?;
                if partial_dual_path.is_file() {
                    let _ = write_file_atomic(&partial_dual_path, dual_content);
                }
                Some(final_dual_path.clone())
            } else {
                None
            };

            let final_progress = AiTranslationProgress {
                job_id,
                translated_cues: total_cues,
                total_cues,
                percent: 100,
                provider_label,
                model,
                vtt_path: final_tr_path,
                dual_vtt_path: dual_path_opt,
                is_partial: false,
                from_cache: false,
            };
            on_progress(final_progress.clone());
            return Ok(final_progress);
        }
    }

    Err(AiSubtitleError::EmptySubtitles)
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
// ONLINE SUBTITLE DOWNLOADER (HTTP GZIP + RAW .GZ + .ZIP + UTF-8/16/CP1254/1252)
// ============================================================================

/// Downloads an online subtitle URL, transparently decompressing HTTP gzip, raw `.gz`, or `.zip`
/// archives, decoding UTF-8/UTF-16/Windows-1254/1252, and parsing SRT/VTT/ASS cues.
pub async fn download_and_parse_subtitle_cues(
    http: &reqwest::Client,
    url: &str,
) -> Result<Vec<SubtitleCue>, AiSubtitleError> {
    let resp = http
        .get(url)
        .timeout(Duration::from_secs(15))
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

    let bytes = resp
        .bytes()
        .await
        .map_err(|e| AiSubtitleError::Network(format!("Altyazı gövdesi okunamadı: {e}")))?;

    let raw = unpack_subtitle_archive_bytes(&bytes)?;
    let decoded = decode_subtitle_bytes(&raw);
    let cues = parse_subtitle_cues(&decoded);
    if cues.is_empty() {
        return Err(AiSubtitleError::EmptySubtitles);
    }
    Ok(cues)
}

fn unpack_subtitle_archive_bytes(bytes: &[u8]) -> Result<Vec<u8>, AiSubtitleError> {
    // Raw GZIP stream (`1F 8B 08 ...`)
    if bytes.len() >= 10 && bytes[0] == 0x1F && bytes[1] == 0x8B && bytes[2] == 0x08 {
        return gunzip_bytes(bytes);
    }
    // ZIP archive (`PK\x03\x04`)
    if bytes.len() >= 30 && &bytes[0..4] == b"PK\x03\x04" {
        return extract_subtitle_from_zip(bytes);
    }
    Ok(bytes.to_vec())
}

fn gunzip_bytes(data: &[u8]) -> Result<Vec<u8>, AiSubtitleError> {
    if data.len() < 10 || data[0] != 0x1F || data[1] != 0x8B || data[2] != 0x08 {
        return Err(AiSubtitleError::Parse("Geçersiz gzip altyazı başlığı.".into()));
    }
    let flg = data[3];
    let mut pos = 10usize;
    // FEXTRA
    if (flg & 0x04) != 0 {
        if pos + 2 > data.len() {
            return Err(AiSubtitleError::Parse("Bozuk gzip FEXTRA alanı.".into()));
        }
        let xlen = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos += 2 + xlen;
    }
    // FNAME
    if (flg & 0x08) != 0 {
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    // FCOMMENT
    if (flg & 0x10) != 0 {
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        pos += 1;
    }
    // FHCRC
    if (flg & 0x02) != 0 {
        pos += 2;
    }
    if pos >= data.len() {
        return Err(AiSubtitleError::Parse("Eksik gzip veri akışı.".into()));
    }
    inflate_rfc1951(&data[pos..])
}

fn extract_subtitle_from_zip(data: &[u8]) -> Result<Vec<u8>, AiSubtitleError> {
    struct ZipEntry<'a> {
        name: String,
        method: u16,
        payload: &'a [u8],
    }

    let read_u16 = |buf: &[u8], off: usize| -> Option<u16> {
        buf.get(off..off + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |buf: &[u8], off: usize| -> Option<u32> {
        buf.get(off..off + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };

    let mut entries: Vec<ZipEntry<'_>> = Vec::new();

    // Prefer Central Directory via EOCD (`PK\x05\x06`) so streaming ZIPs with data descriptors work!
    let search_start = data.len().saturating_sub(65_557);
    if let Some(eocd_rel) = data[search_start..]
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
    {
        let eocd = search_start + eocd_rel;
        if let (Some(cd_size), Some(cd_off)) = (read_u32(data, eocd + 12), read_u32(data, eocd + 16))
        {
            let mut pos = cd_off as usize;
            let cd_end = pos.saturating_add(cd_size as usize).min(data.len());
            while pos + 46 <= cd_end && &data[pos..pos + 4] == b"PK\x01\x02" {
                let method = read_u16(data, pos + 10).unwrap_or(0);
                let comp_size = read_u32(data, pos + 20).unwrap_or(0) as usize;
                let name_len = read_u16(data, pos + 28).unwrap_or(0) as usize;
                let extra_len = read_u16(data, pos + 30).unwrap_or(0) as usize;
                let comment_len = read_u16(data, pos + 32).unwrap_or(0) as usize;
                let local_off = read_u32(data, pos + 42).unwrap_or(0) as usize;
                let name = data
                    .get(pos + 46..pos + 46 + name_len)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();

                if local_off + 30 <= data.len() && &data[local_off..local_off + 4] == b"PK\x03\x04" {
                    let l_name_len = read_u16(data, local_off + 26).unwrap_or(0) as usize;
                    let l_extra_len = read_u16(data, local_off + 28).unwrap_or(0) as usize;
                    let data_start = local_off + 30 + l_name_len + l_extra_len;
                    let data_end = data_start.saturating_add(comp_size);
                    if !name.ends_with('/') && data_end <= data.len() {
                        entries.push(ZipEntry {
                            name,
                            method,
                            payload: &data[data_start..data_end],
                        });
                    }
                }
                pos = pos
                    .saturating_add(46)
                    .saturating_add(name_len)
                    .saturating_add(extra_len)
                    .saturating_add(comment_len);
            }
        }
    }

    // Fallback: sequential local file header scan
    if entries.is_empty() {
        let mut pos = 0usize;
        while pos + 30 <= data.len() && &data[pos..pos + 4] == b"PK\x03\x04" {
            let method = read_u16(data, pos + 8).unwrap_or(0);
            let comp_size = read_u32(data, pos + 18).unwrap_or(0) as usize;
            let name_len = read_u16(data, pos + 26).unwrap_or(0) as usize;
            let extra_len = read_u16(data, pos + 28).unwrap_or(0) as usize;
            let name = data
                .get(pos + 30..pos + 30 + name_len)
                .map(|b| String::from_utf8_lossy(b).into_owned())
                .unwrap_or_default();
            let data_start = pos + 30 + name_len + extra_len;
            let data_end = data_start.saturating_add(comp_size);
            if data_end > data.len() {
                break;
            }
            if !name.ends_with('/') && comp_size > 0 {
                entries.push(ZipEntry {
                    name,
                    method,
                    payload: &data[data_start..data_end],
                });
            }
            pos = data_end;
        }
    }

    let is_sub_ext = |name: &str| {
        let l = name.to_ascii_lowercase();
        l.ends_with(".srt")
            || l.ends_with(".vtt")
            || l.ends_with(".ass")
            || l.ends_with(".ssa")
            || l.ends_with(".sub")
            || l.ends_with(".txt")
    };

    let chosen = entries
        .iter()
        .find(|e| is_sub_ext(&e.name))
        .or_else(|| entries.first())
        .ok_or_else(|| AiSubtitleError::Parse("ZIP arşivinde altyazı dosyası bulunamadı.".into()))?;

    match chosen.method {
        0 => Ok(chosen.payload.to_vec()),
        8 => inflate_rfc1951(chosen.payload),
        other => Err(AiSubtitleError::Parse(format!(
            "Desteklenmeyen ZIP sıkıştırma yöntemi ({other})."
        ))),
    }
}

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_buf: u32,
    bit_cnt: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    fn read_bits(&mut self, n: u8) -> Result<u32, AiSubtitleError> {
        while self.bit_cnt < n {
            if self.byte_pos >= self.data.len() {
                return Err(AiSubtitleError::Parse("Sıkıştırılmış akış beklenmeden bitti.".into()));
            }
            self.bit_buf |= u32::from(self.data[self.byte_pos]) << self.bit_cnt;
            self.byte_pos += 1;
            self.bit_cnt += 8;
        }
        let mask = (1u32 << n) - 1;
        let val = self.bit_buf & mask;
        self.bit_buf >>= n;
        self.bit_cnt -= n;
        Ok(val)
    }

    fn align_to_byte(&mut self) {
        let rem = self.bit_cnt % 8;
        if rem > 0 {
            self.bit_buf >>= rem;
            self.bit_cnt -= rem;
        }
        // Return any whole buffered bytes back to byte_pos
        while self.bit_cnt >= 8 {
            self.byte_pos -= 1;
            self.bit_cnt -= 8;
        }
        self.bit_buf = 0;
        self.bit_cnt = 0;
    }

    fn read_u16_le(&mut self) -> Result<u16, AiSubtitleError> {
        if self.byte_pos + 2 > self.data.len() {
            return Err(AiSubtitleError::Parse("Sıkıştırılmış blok uzunluğu eksik.".into()));
        }
        let val = u16::from_le_bytes([self.data[self.byte_pos], self.data[self.byte_pos + 1]]);
        self.byte_pos += 2;
        Ok(val)
    }
}

struct CanonicalHuffman {
    counts: [u16; 16],
    first_code: [u32; 16],
    offsets: [usize; 16],
    symbols: Vec<u16>,
}

impl CanonicalHuffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self, AiSubtitleError> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= counts.len() {
                return Err(AiSubtitleError::Parse("Geçersiz Huffman kod uzunluğu.".into()));
            }
            if len > 0 {
                counts[len as usize] += 1;
            }
        }
        let mut first_code = [0u32; 16];
        let mut offsets = [0usize; 16];
        let mut code = 0u32;
        let mut total = 0usize;
        for bits in 1..=15 {
            code = (code + u32::from(counts[bits - 1])) << 1;
            first_code[bits] = code;
            offsets[bits] = total;
            total += counts[bits] as usize;
        }
        let mut symbols = vec![0u16; total];
        let mut next_slot = offsets;
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = next_slot[len as usize];
                symbols[idx] = sym as u16;
                next_slot[len as usize] += 1;
            }
        }
        Ok(Self {
            counts,
            first_code,
            offsets,
            symbols,
        })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, AiSubtitleError> {
        let mut code = 0u32;
        for bits in 1..=15 {
            code = (code << 1) | reader.read_bits(1)?;
            let cnt = u32::from(self.counts[bits]);
            if cnt > 0 && code >= self.first_code[bits] && code < self.first_code[bits] + cnt {
                let idx = self.offsets[bits] + (code - self.first_code[bits]) as usize;
                return Ok(self.symbols[idx]);
            }
        }
        Err(AiSubtitleError::Parse("Geçersiz Huffman sembolü.".into()))
    }
}

fn inflate_rfc1951(input: &[u8]) -> Result<Vec<u8>, AiSubtitleError> {
    const LEN_BASE: [usize; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [usize; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    let mut reader = BitReader::new(input);
    let mut out = Vec::new();

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;

        match btype {
            0 => {
                reader.align_to_byte();
                let len = reader.read_u16_le()? as usize;
                let nlen = reader.read_u16_le()?;
                if (len as u16) != !nlen {
                    return Err(AiSubtitleError::Parse("Bozuk deflate stored blok.".into()));
                }
                if reader.byte_pos + len > reader.data.len() {
                    return Err(AiSubtitleError::Parse("Eksik deflate stored blok.".into()));
                }
                if out.len() + len > MAX_SUBTITLE_DECOMPRESSED_BYTES {
                    return Err(AiSubtitleError::Parse("Altyazı boyutu sınırı aştı.".into()));
                }
                out.extend_from_slice(&reader.data[reader.byte_pos..reader.byte_pos + len]);
                reader.byte_pos += len;
            }
            1 | 2 => {
                let (litlen_tree, dist_tree) = if btype == 1 {
                    let mut ll = [0u8; 288];
                    ll[..144].fill(8);
                    ll[144..256].fill(9);
                    ll[256..280].fill(7);
                    ll[280..288].fill(8);
                    let dl = [5u8; 32];
                    (
                        CanonicalHuffman::from_lengths(&ll)?,
                        CanonicalHuffman::from_lengths(&dl)?,
                    )
                } else {
                    let hlit = reader.read_bits(5)? as usize + 257;
                    let hdist = reader.read_bits(5)? as usize + 1;
                    let hclen = reader.read_bits(4)? as usize + 4;
                    let mut cl_lengths = [0u8; 19];
                    for i in 0..hclen {
                        cl_lengths[CL_ORDER[i]] = reader.read_bits(3)? as u8;
                    }
                    let cl_tree = CanonicalHuffman::from_lengths(&cl_lengths)?;
                    let total_codes = hlit + hdist;
                    let mut lengths = Vec::with_capacity(total_codes);
                    while lengths.len() < total_codes {
                        let sym = cl_tree.decode(&mut reader)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths.last().ok_or_else(|| {
                                    AiSubtitleError::Parse("Geçersiz Huffman RLE(16).".into())
                                })?;
                                let repeat = reader.read_bits(2)? as usize + 3;
                                lengths.resize((lengths.len() + repeat).min(total_codes), prev);
                            }
                            17 => {
                                let repeat = reader.read_bits(3)? as usize + 3;
                                lengths.resize((lengths.len() + repeat).min(total_codes), 0);
                            }
                            18 => {
                                let repeat = reader.read_bits(7)? as usize + 11;
                                lengths.resize((lengths.len() + repeat).min(total_codes), 0);
                            }
                            _ => {
                                return Err(AiSubtitleError::Parse(
                                    "Geçersiz Huffman kod uzunluğu sembolü.".into(),
                                ))
                            }
                        }
                    }
                    (
                        CanonicalHuffman::from_lengths(&lengths[..hlit])?,
                        CanonicalHuffman::from_lengths(&lengths[hlit..hlit + hdist])?,
                    )
                };

                loop {
                    let sym = litlen_tree.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len() >= MAX_SUBTITLE_DECOMPRESSED_BYTES {
                            return Err(AiSubtitleError::Parse("Altyazı boyutu sınırı aştı.".into()));
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let len_idx = (sym as usize).saturating_sub(257);
                        if len_idx >= LEN_BASE.len() {
                            return Err(AiSubtitleError::Parse("Geçersiz deflate uzunluk kodu.".into()));
                        }
                        let length = LEN_BASE[len_idx] + reader.read_bits(LEN_EXTRA[len_idx])? as usize;
                        let dist_sym = dist_tree.decode(&mut reader)? as usize;
                        if dist_sym >= DIST_BASE.len() {
                            return Err(AiSubtitleError::Parse("Geçersiz deflate mesafe kodu.".into()));
                        }
                        let dist =
                            DIST_BASE[dist_sym] + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err(AiSubtitleError::Parse("Geçersiz deflate geri referansı.".into()));
                        }
                        if out.len() + length > MAX_SUBTITLE_DECOMPRESSED_BYTES {
                            return Err(AiSubtitleError::Parse("Altyazı boyutu sınırı aştı.".into()));
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err(AiSubtitleError::Parse("Geçersiz deflate blok tipi.".into())),
        }

        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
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
pub fn discover_ffmpeg_path() -> Option<PathBuf> {
    let exe_name = if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    if let Ok(explicit) = std::env::var("AETHER_FFMPEG_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let p = dir.join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Some(local_app_data) =
        dirs::data_local_dir().or_else(|| std::env::var_os("LOCALAPPDATA").map(PathBuf::from))
    {
        for folder in ["Stremio", "stremio-enhanced"] {
            let p = local_app_data.join("Programs").join(folder).join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() {
                let p = dir.join(exe_name);
                if p.is_file() {
                    return Some(p);
                }
            }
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
                tone: AiSubtitleTone::NaturalCinema,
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
                |p| events.push(p),
            )
            .await
            .expect("progressive translation succeeds");

            // Batch 0 (12 cues) -> partial progress, then Batch 1 (20 cues) -> final 100%
            assert_eq!(events.len(), 2);
            assert!(events[0].is_partial);
            assert_eq!(events[0].translated_cues, 12);
            assert_eq!(events[0].total_cues, 32);
            assert!(events[0].vtt_path.is_file());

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
}
