use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_RECENT_SEARCHES: usize = 10;

/// Returns the persistent application data directory (`%APPDATA%\aether-gpui` on Windows).
pub fn app_data_dir() -> PathBuf {
    if let Some(cfg) = dirs::config_dir() {
        return cfg.join("aether-gpui");
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.trim().is_empty() {
            return PathBuf::from(appdata).join("aether-gpui");
        }
    }
    std::env::temp_dir().join("aether-gpui")
}

/// Returns `%APPDATA%\aether-gpui\config.json`.
pub fn config_file_path() -> PathBuf {
    app_data_dir().join("config.json")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ThemeId {
    #[default]
    Fusion,
    Netflix,
    Prime,
    AppleGlass,
    Amoled,
}

impl ThemeId {
    pub const ALL: &'static [ThemeId] = &[
        ThemeId::Fusion,
        ThemeId::Netflix,
        ThemeId::Prime,
        ThemeId::AppleGlass,
        ThemeId::Amoled,
    ];

    pub fn id_str(self) -> &'static str {
        match self {
            ThemeId::Fusion => "fusion",
            ThemeId::Netflix => "netflix",
            ThemeId::Prime => "prime",
            ThemeId::AppleGlass => "apple_glass",
            ThemeId::Amoled => "amoled",
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            ThemeId::Fusion => "Cinema Fusion",
            ThemeId::Netflix => "Netflix Obsidian",
            ThemeId::Prime => "Prime Sapphire",
            ThemeId::AppleGlass => "Apple Liquid",
            ThemeId::Amoled => "AMOLED Pure",
        }
    }

    pub fn label_en(self) -> &'static str {
        self.label_tr()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum UiScale {
    Compact,
    #[default]
    Standard,
    Large,
    Tv4k,
}

impl UiScale {
    pub const ALL: &'static [UiScale] = &[
        UiScale::Compact,
        UiScale::Standard,
        UiScale::Large,
        UiScale::Tv4k,
    ];

    pub fn factor(self) -> f32 {
        match self {
            UiScale::Compact => 0.90,
            UiScale::Standard => 1.00,
            UiScale::Large => 1.12,
            UiScale::Tv4k => 1.28,
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            UiScale::Compact => "Kompakt",
            UiScale::Standard => "Standart",
            UiScale::Large => "Büyük",
            UiScale::Tv4k => "4K TV",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            UiScale::Compact => "Compact",
            UiScale::Standard => "Standard",
            UiScale::Large => "Large",
            UiScale::Tv4k => "4K TV",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StreamProfile {
    #[default]
    Balanced,
    Max4k,
    Fastest,
}

impl StreamProfile {
    pub const ALL: &'static [StreamProfile] = &[
        StreamProfile::Balanced,
        StreamProfile::Max4k,
        StreamProfile::Fastest,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            StreamProfile::Balanced => "Dengeli",
            StreamProfile::Max4k => "Maks 4K",
            StreamProfile::Fastest => "En Hızlı",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            StreamProfile::Balanced => "Balanced",
            StreamProfile::Max4k => "Max 4K",
            StreamProfile::Fastest => "Fastest",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PreferredLang {
    #[default]
    Tr,
    En,
}

impl PreferredLang {
    pub fn iso2(self) -> &'static str {
        match self {
            PreferredLang::Tr => "tr",
            PreferredLang::En => "en",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PreferredLang::Tr => "Türkçe",
            PreferredLang::En => "English",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleStylePreset {
    #[default]
    Netflix,
    AppleGlass,
    PrimeYellow,
    Cinema,
}

impl SubtitleStylePreset {
    pub const ALL: &'static [SubtitleStylePreset] = &[
        SubtitleStylePreset::Netflix,
        SubtitleStylePreset::AppleGlass,
        SubtitleStylePreset::PrimeYellow,
        SubtitleStylePreset::Cinema,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            SubtitleStylePreset::Netflix => "Netflix",
            SubtitleStylePreset::AppleGlass => "Apple Cam",
            SubtitleStylePreset::PrimeYellow => "Sarı",
            SubtitleStylePreset::Cinema => "Sinema",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            SubtitleStylePreset::Netflix => "Netflix",
            SubtitleStylePreset::AppleGlass => "Apple Glass",
            SubtitleStylePreset::PrimeYellow => "Yellow",
            SubtitleStylePreset::Cinema => "Cinema",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum HoverDelayMode {
    Fast800ms,
    #[default]
    Balanced1200ms,
    Slow1800ms,
    ManualOnly,
}

impl HoverDelayMode {
    pub const ALL: &'static [HoverDelayMode] = &[
        HoverDelayMode::Fast800ms,
        HoverDelayMode::Balanced1200ms,
        HoverDelayMode::Slow1800ms,
        HoverDelayMode::ManualOnly,
    ];

    pub fn delay_ms(self) -> Option<u64> {
        match self {
            HoverDelayMode::Fast800ms => Some(800),
            HoverDelayMode::Balanced1200ms => Some(1150),
            HoverDelayMode::Slow1800ms => Some(1750),
            HoverDelayMode::ManualOnly => None,
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            HoverDelayMode::Fast800ms => "Hızlı (0.8s)",
            HoverDelayMode::Balanced1200ms => "Dengeli (1.2s)",
            HoverDelayMode::Slow1800ms => "Yavaş (1.8s)",
            HoverDelayMode::ManualOnly => "Sadece Manuel",
        }
    }

    pub fn short_label_tr(self) -> &'static str {
        match self {
            HoverDelayMode::Fast800ms => "Hızlı 0.8s",
            HoverDelayMode::Balanced1200ms => "Dengeli 1.2s",
            HoverDelayMode::Slow1800ms => "Yavaş 1.8s",
            HoverDelayMode::ManualOnly => "Sadece Manuel",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            HoverDelayMode::Fast800ms => "Fast (0.8s)",
            HoverDelayMode::Balanced1200ms => "Balanced (1.2s)",
            HoverDelayMode::Slow1800ms => "Slow (1.8s)",
            HoverDelayMode::ManualOnly => "Manual Only",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShaderProfile {
    #[default]
    #[serde(alias = "Off")]
    Off,
    #[serde(rename = "pure_4k_hdr", alias = "pure4k_hdr", alias = "Pure4kHdr")]
    Pure4kHdr,
    #[serde(alias = "Cas", alias = "cinema_clarity", alias = "CinemaClarity")]
    Cas,
    #[serde(
        alias = "Anime4kFast",
        alias = "Anime4K",
        alias = "anime_crisp",
        alias = "AnimeCrisp"
    )]
    Anime4kFast,
    #[serde(rename = "fast_1080p", alias = "fast1080p", alias = "Fast1080p")]
    Fast1080p,
}

impl ShaderProfile {
    pub const ALL: &'static [ShaderProfile] = &[
        ShaderProfile::Off,
        ShaderProfile::Pure4kHdr,
        ShaderProfile::Cas,
        ShaderProfile::Anime4kFast,
        ShaderProfile::Fast1080p,
    ];

    /// Canonical config string key for lossless persistence of all 5 shader profiles.
    pub fn as_config_key(self) -> &'static str {
        match self {
            ShaderProfile::Off => "off",
            ShaderProfile::Pure4kHdr => "pure_4k_hdr",
            ShaderProfile::Cas => "cinema_clarity",
            ShaderProfile::Anime4kFast => "anime_crisp",
            ShaderProfile::Fast1080p => "fast_1080p",
        }
    }

    /// Parses any canonical or legacy config string key losslessly into a `ShaderProfile`.
    pub fn from_config_key(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Self::Off),
            "pure_4k_hdr" | "pure4k_hdr" | "pure4khdr" | "hdr" | "4k" => Some(Self::Pure4kHdr),
            "cas" | "cinema_clarity" | "cinemaclarity" => Some(Self::Cas),
            "anime4k_fast" | "anime4kfast" | "anime4k" | "anime_crisp" | "animecrisp" => {
                Some(Self::Anime4kFast)
            }
            "fast_1080p" | "fast1080p" | "fast" => Some(Self::Fast1080p),
            _ => None,
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            ShaderProfile::Off => "Kapalı",
            ShaderProfile::Pure4kHdr => "Saf 4K / HDR",
            ShaderProfile::Cas => "AMD CAS Netleştirme",
            ShaderProfile::Anime4kFast => "Anime4K Hızlı",
            ShaderProfile::Fast1080p => "Hızlı 1080p · CAS",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            ShaderProfile::Off => "Off",
            ShaderProfile::Pure4kHdr => "Pure Native 4K / HDR",
            ShaderProfile::Cas => "AMD CAS Sharpen",
            ShaderProfile::Anime4kFast => "Anime4K Fast",
            ShaderProfile::Fast1080p => "Fast 1080p · CAS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LocalAiModelPreset {
    #[default]
    #[serde(rename = "gemma-3-4b", alias = "Gemma3_4B", alias = "gemma3_4b")]
    Gemma3_4B,
    #[serde(rename = "qwen2.5-3b", alias = "Qwen25_3B", alias = "qwen25_3b")]
    Qwen25_3B,
    #[serde(rename = "qwen2.5-7b", alias = "Qwen25_7B", alias = "qwen25_7b")]
    Qwen25_7B,
}

impl LocalAiModelPreset {
    pub const ALL: &'static [LocalAiModelPreset] = &[
        LocalAiModelPreset::Gemma3_4B,
        LocalAiModelPreset::Qwen25_3B,
        LocalAiModelPreset::Qwen25_7B,
    ];

    pub fn id(&self) -> &'static str {
        match self {
            LocalAiModelPreset::Gemma3_4B => "gemma-3-4b",
            LocalAiModelPreset::Qwen25_3B => "qwen2.5-3b",
            LocalAiModelPreset::Qwen25_7B => "qwen2.5-7b",
        }
    }

    pub fn display_name_tr(&self) -> &'static str {
        match self {
            LocalAiModelPreset::Gemma3_4B => "Gemma 3 4B (Önerilen · Sinema Türkçesi)",
            LocalAiModelPreset::Qwen25_3B => "Qwen 2.5 3B (Hızlı · Hafif)",
            LocalAiModelPreset::Qwen25_7B => "Qwen 2.5 7B (Stüdyo Kalite)",
        }
    }

    pub fn short_label_tr(&self) -> &'static str {
        match self {
            LocalAiModelPreset::Gemma3_4B => "Gemma 3 4B · 2.4 GB",
            LocalAiModelPreset::Qwen25_3B => "Qwen 2.5 3B · 2.0 GB",
            LocalAiModelPreset::Qwen25_7B => "Qwen 2.5 7B · 4.5 GB",
        }
    }

    pub fn filename(&self) -> &'static str {
        match self {
            LocalAiModelPreset::Gemma3_4B => "gemma-3-4b-it-Q4_K_M.gguf",
            LocalAiModelPreset::Qwen25_3B => "qwen2.5-3b-instruct-q4_k_m.gguf",
            LocalAiModelPreset::Qwen25_7B => "Qwen2.5-7B-Instruct-Q4_K_M.gguf",
        }
    }

    pub fn download_url(&self) -> &'static str {
        match self {
            LocalAiModelPreset::Gemma3_4B => {
                "https://huggingface.co/unsloth/gemma-3-4b-it-GGUF/resolve/main/gemma-3-4b-it-Q4_K_M.gguf"
            }
            LocalAiModelPreset::Qwen25_3B => {
                "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf"
            }
            LocalAiModelPreset::Qwen25_7B => {
                "https://huggingface.co/bartowski/Qwen2.5-7B-Instruct-GGUF/resolve/main/Qwen2.5-7B-Instruct-Q4_K_M.gguf"
            }
        }
    }

    pub fn approx_size_mb(&self) -> u64 {
        match self {
            LocalAiModelPreset::Gemma3_4B => 2375,
            LocalAiModelPreset::Qwen25_3B => 2007,
            LocalAiModelPreset::Qwen25_7B => 4466,
        }
    }

    pub fn from_id_or_filename(hint: &str) -> Option<Self> {
        let trimmed = hint.trim();
        if trimmed.is_empty() {
            return None;
        }
        Self::ALL.iter().copied().find(|p| {
            trimmed.eq_ignore_ascii_case(p.id()) || trimmed.eq_ignore_ascii_case(p.filename())
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiSubtitleProvider {
    #[default]
    Auto,
    #[serde(alias = "free_cloud", alias = "reverso")]
    FreeCloud,
    #[serde(alias = "google_translate", alias = "google")]
    GoogleTranslate,
    #[serde(alias = "builtin_local", alias = "local_ai")]
    BuiltinLocal,
    Ollama,
    Gemini,
    Groq,
    OpenRouter,
    OpenAiCompatible,
}

impl AiSubtitleProvider {
    pub const ALL: &'static [AiSubtitleProvider] = &[
        AiSubtitleProvider::Auto,
        AiSubtitleProvider::FreeCloud,
        AiSubtitleProvider::GoogleTranslate,
        AiSubtitleProvider::BuiltinLocal,
        AiSubtitleProvider::Ollama,
        AiSubtitleProvider::Gemini,
        AiSubtitleProvider::Groq,
        AiSubtitleProvider::OpenRouter,
        AiSubtitleProvider::OpenAiCompatible,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            AiSubtitleProvider::Auto => "Otomatik",
            AiSubtitleProvider::FreeCloud => "Ücretsiz Bulut",
            AiSubtitleProvider::GoogleTranslate => "Google Translate",
            AiSubtitleProvider::BuiltinLocal => "Ücretsiz Yerel AI",
            AiSubtitleProvider::Ollama => "Ollama (Yerel)",
            AiSubtitleProvider::Gemini => "Google Gemini",
            AiSubtitleProvider::Groq => "Groq",
            AiSubtitleProvider::OpenRouter => "OpenRouter",
            AiSubtitleProvider::OpenAiCompatible => "OpenAI Uyumlu",
        }
    }

    pub fn short_label_tr(self) -> &'static str {
        match self {
            AiSubtitleProvider::Auto => "Otomatik",
            AiSubtitleProvider::FreeCloud => "Ücretsiz Bulut",
            AiSubtitleProvider::GoogleTranslate => "Google Translate",
            AiSubtitleProvider::BuiltinLocal => "Ücretsiz Yerel AI",
            AiSubtitleProvider::Ollama => "Ollama",
            AiSubtitleProvider::Gemini => "Gemini",
            AiSubtitleProvider::Groq => "Groq",
            AiSubtitleProvider::OpenRouter => "OpenRouter",
            AiSubtitleProvider::OpenAiCompatible => "OpenAI",
        }
    }

    pub fn default_model(self) -> &'static str {
        match self {
            AiSubtitleProvider::Auto => "",
            AiSubtitleProvider::FreeCloud => "reverso-neural-context",
            AiSubtitleProvider::GoogleTranslate => "google-gtx",
            AiSubtitleProvider::BuiltinLocal => "gemma-3-4b",
            AiSubtitleProvider::Ollama => "qwen2.5:14b",
            AiSubtitleProvider::Gemini => "gemini-2.5-flash",
            AiSubtitleProvider::Groq => "llama-3.3-70b-versatile",
            AiSubtitleProvider::OpenRouter => "google/gemma-4-31b-it:free",
            AiSubtitleProvider::OpenAiCompatible => "gpt-4o-mini",
        }
    }

    pub fn default_base_url(self) -> &'static str {
        match self {
            AiSubtitleProvider::Auto => "https://api.reverso.net/translate/v1/translation",
            AiSubtitleProvider::FreeCloud => "https://api.reverso.net/translate/v1/translation",
            AiSubtitleProvider::GoogleTranslate => {
                "https://translate.googleapis.com/translate_a/single"
            }
            AiSubtitleProvider::BuiltinLocal => "http://127.0.0.1:11435",
            AiSubtitleProvider::Ollama => "http://127.0.0.1:11434",
            AiSubtitleProvider::Gemini => "https://generativelanguage.googleapis.com/v1beta",
            AiSubtitleProvider::Groq => "https://api.groq.com/openai/v1",
            AiSubtitleProvider::OpenRouter => "https://openrouter.ai/api/v1",
            AiSubtitleProvider::OpenAiCompatible => "https://api.openai.com/v1",
        }
    }

    pub fn needs_api_key(self) -> bool {
        matches!(
            self,
            AiSubtitleProvider::Gemini
                | AiSubtitleProvider::Groq
                | AiSubtitleProvider::OpenRouter
                | AiSubtitleProvider::OpenAiCompatible
        )
    }

    pub fn env_var_names(self) -> &'static [&'static str] {
        match self {
            AiSubtitleProvider::Auto => &[
                "GEMINI_API_KEY",
                "GOOGLE_API_KEY",
                "GROQ_API_KEY",
                "OPENROUTER_API_KEY",
                "OPENAI_API_KEY",
                "DEEPSEEK_API_KEY",
            ],
            AiSubtitleProvider::FreeCloud => &[],
            AiSubtitleProvider::GoogleTranslate => &[],
            AiSubtitleProvider::BuiltinLocal => &[],
            AiSubtitleProvider::Ollama => &[],
            AiSubtitleProvider::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            AiSubtitleProvider::Groq => &["GROQ_API_KEY"],
            AiSubtitleProvider::OpenRouter => &["OPENROUTER_API_KEY"],
            AiSubtitleProvider::OpenAiCompatible => &["OPENAI_API_KEY", "DEEPSEEK_API_KEY"],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiSubtitleTone {
    #[default]
    NaturalCinema,
    Literal,
    Casual,
}

impl AiSubtitleTone {
    pub const ALL: &'static [AiSubtitleTone] = &[
        AiSubtitleTone::NaturalCinema,
        AiSubtitleTone::Literal,
        AiSubtitleTone::Casual,
    ];

    pub fn id_str(self) -> &'static str {
        match self {
            AiSubtitleTone::NaturalCinema => "natural_cinema",
            AiSubtitleTone::Literal => "literal",
            AiSubtitleTone::Casual => "casual",
        }
    }

    pub fn label_tr(self) -> &'static str {
        match self {
            AiSubtitleTone::NaturalCinema => "Doğal Sinema",
            AiSubtitleTone::Literal => "Birebir",
            AiSubtitleTone::Casual => "Günlük",
        }
    }

    pub fn prompt_instruction(self) -> &'static str {
        match self {
            AiSubtitleTone::NaturalCinema => {
                "Doğal, akıcı ve sinematik Türkçe konuşma dili kullan. Deyimleri, argo ifadeleri ve kültürel göndermeleri Türkçedeki gerçek karşılıklarıyla aktar; robotik kelime kelime çeviriden kaçın."
            }
            AiSubtitleTone::Literal => {
                "İngilizce orijinal anlama ve cümle yapısına olabildiğince sadık, net ve eksiksiz bir Türkçe çeviri yap; gereksiz yorum veya ekleme yapma."
            }
            AiSubtitleTone::Casual => {
                "Samimi, modern ve günlük konuşma Türkçesi kullan; kısa, doğal ve ekranda hızla okunabilir diyaloglar üret."
            }
        }
    }
}

fn default_ai_sub_batch_size() -> usize {
    35
}

fn default_ai_sub_context_window() -> usize {
    3
}

/// Persistent settings for true LLM-powered AI subtitle translation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiSubtitleConfig {
    pub provider: AiSubtitleProvider,
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    #[serde(default = "default_ai_sub_batch_size")]
    pub batch_size: usize,
    #[serde(default = "default_ai_sub_context_window")]
    pub context_window: usize,
    pub tone: AiSubtitleTone,
    #[serde(default = "default_true")]
    pub strip_sdh: bool,
}

impl Default for AiSubtitleConfig {
    fn default() -> Self {
        Self {
            provider: AiSubtitleProvider::Auto,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            batch_size: default_ai_sub_batch_size(),
            context_window: default_ai_sub_context_window(),
            tone: AiSubtitleTone::NaturalCinema,
            strip_sdh: true,
        }
    }
}

impl AiSubtitleConfig {
    pub fn sanitize(&mut self) {
        self.batch_size = self.batch_size.clamp(10, 60);
        self.context_window = self.context_window.clamp(0, 6);
        self.api_key = self.api_key.trim().to_string();
        self.base_url = self.base_url.trim().trim_end_matches('/').to_string();
        self.model = self.model.trim().to_string();
    }

    pub fn detected_env_var_label(&self) -> Option<&'static str> {
        self.provider
            .env_var_names()
            .iter()
            .copied()
            .find(|name| {
                std::env::var(name)
                    .ok()
                    .map(|v| !v.trim().is_empty())
                    .unwrap_or(false)
            })
    }

    pub fn has_explicit_or_env_key(&self) -> bool {
        !self.api_key.trim().is_empty() || self.detected_env_var_label().is_some()
    }

    pub fn effective_base_url(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            self.provider.default_base_url().to_string()
        } else {
            trimmed.to_string()
        }
    }

    pub fn infer_provider_from_key(key: &str) -> Option<AiSubtitleProvider> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return None;
        }
        if trimmed.starts_with("AIza") {
            Some(AiSubtitleProvider::Gemini)
        } else if trimmed.starts_with("gsk_") {
            Some(AiSubtitleProvider::Groq)
        } else if trimmed.starts_with("sk-or-") {
            Some(AiSubtitleProvider::OpenRouter)
        } else {
            Some(AiSubtitleProvider::OpenAiCompatible)
        }
    }

    pub fn effective_provider_badge(&self) -> String {
        let model_override = self.model.trim();
        match self.provider {
            AiSubtitleProvider::Auto => {
                if let Some(inferred) = Self::infer_provider_from_key(&self.api_key) {
                    let model = if !model_override.is_empty() {
                        model_override
                    } else {
                        inferred.default_model()
                    };
                    if model.is_empty() {
                        inferred.short_label_tr().to_string()
                    } else {
                        format!("{} · {model}", inferred.short_label_tr())
                    }
                } else if let Some(env_var) = self.detected_env_var_label() {
                    let (label, default_m) = match env_var {
                        "GEMINI_API_KEY" | "GOOGLE_API_KEY" => {
                            ("Gemini", AiSubtitleProvider::Gemini.default_model())
                        }
                        "GROQ_API_KEY" => ("Groq", AiSubtitleProvider::Groq.default_model()),
                        "OPENROUTER_API_KEY" => {
                            ("OpenRouter", AiSubtitleProvider::OpenRouter.default_model())
                        }
                        "DEEPSEEK_API_KEY" => ("DeepSeek", "deepseek-chat"),
                        _ => (
                            "OpenAI",
                            AiSubtitleProvider::OpenAiCompatible.default_model(),
                        ),
                    };
                    let model = if !model_override.is_empty() {
                        model_override
                    } else {
                        default_m
                    };
                    format!("{label} · {model}")
                } else {
                    "Otomatik (Ücretsiz AI)".to_string()
                }
            }
            provider => {
                let model = if !model_override.is_empty() {
                    model_override
                } else {
                    provider.default_model()
                };
                if model.is_empty() {
                    provider.short_label_tr().to_string()
                } else {
                    format!("{} · {model}", provider.short_label_tr())
                }
            }
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_sub_scale() -> f64 {
    1.0
}

fn default_sub_pos() -> i64 {
    95
}

fn default_streaming_server_url() -> String {
    "http://127.0.0.1:11470".to_string()
}

/// Persistent AetherPlayer GPUI configuration (`%APPDATA%\aether-gpui\config.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme: ThemeId,
    pub scale: UiScale,
    pub stream_profile: StreamProfile,
    pub preferred_lang: PreferredLang,
    pub ui_lang: PreferredLang,
    #[serde(default = "default_true")]
    pub auto_play_failover: bool,
    #[serde(default = "default_true")]
    pub auto_load_sub: bool,
    #[serde(default = "default_true")]
    pub auto_translate_sub: bool,
    pub dual_sub: bool,
    #[serde(default = "default_true")]
    pub auto_shader: bool,
    #[serde(default = "default_true")]
    pub xray_enabled: bool,
    #[serde(default = "default_true")]
    pub skip_intro_enabled: bool,
    pub auto_skip_intro: bool,
    pub sub_style: SubtitleStylePreset,
    #[serde(default = "default_sub_scale")]
    pub sub_scale: f64,
    #[serde(default = "default_sub_pos")]
    pub sub_pos: i64,
    #[serde(default = "default_streaming_server_url")]
    pub streaming_server_url: String,
    #[serde(default = "default_true")]
    pub hide_broken_addons: bool,
    #[serde(default)]
    pub recent_searches: Vec<String>,
    #[serde(default)]
    pub last_stremio_sync: Option<DateTime<Utc>>,
    #[serde(default = "default_true")]
    pub auto_sync_stremio: bool,
    #[serde(default = "default_true")]
    pub auto_translate_tr: bool,
    #[serde(default = "default_true")]
    pub hover_trailer_preview: bool,
    #[serde(default)]
    pub hover_delay_mode: HoverDelayMode,
    #[serde(default = "default_true")]
    pub start_maximized: bool,
    #[serde(default)]
    pub has_debrid: bool,
    #[serde(default)]
    pub night_mode_audio: bool,
    #[serde(default)]
    pub ai_sub: AiSubtitleConfig,
    #[serde(default)]
    pub ai_sub_local_preset: LocalAiModelPreset,
    #[serde(default = "default_true")]
    pub auto_play_next_episode: bool,
    #[serde(default)]
    pub auto_skip_recap: bool,
    #[serde(default = "default_true")]
    pub auto_check_updates: bool,
    #[serde(default)]
    pub first_run_completed: bool,
    #[serde(default = "default_true")]
    pub auto_bootstrap_runtimes: bool,
    #[serde(default = "default_true")]
    pub auto_download_updates: bool,
    #[serde(default)]
    pub dismissed_update_version: Option<String>,
    #[serde(default)]
    pub dismissed_ids: HashSet<String>,
    #[serde(default)]
    pub download_dir: Option<String>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeId::Fusion,
            scale: UiScale::Standard,
            stream_profile: StreamProfile::Balanced,
            preferred_lang: PreferredLang::Tr,
            ui_lang: PreferredLang::Tr,
            auto_play_failover: true,
            auto_load_sub: true,
            auto_translate_sub: true,
            dual_sub: false,
            auto_shader: true,
            xray_enabled: true,
            skip_intro_enabled: true,
            auto_skip_intro: false,
            sub_style: SubtitleStylePreset::Netflix,
            sub_scale: default_sub_scale(),
            sub_pos: default_sub_pos(),
            streaming_server_url: default_streaming_server_url(),
            hide_broken_addons: true,
            recent_searches: Vec::new(),
            last_stremio_sync: None,
            auto_sync_stremio: true,
            auto_translate_tr: true,
            hover_trailer_preview: true,
            hover_delay_mode: HoverDelayMode::Balanced1200ms,
            start_maximized: true,
            has_debrid: false,
            night_mode_audio: false,
            ai_sub: AiSubtitleConfig::default(),
            ai_sub_local_preset: LocalAiModelPreset::default(),
            auto_play_next_episode: true,
            auto_skip_recap: false,
            auto_check_updates: true,
            first_run_completed: false,
            auto_bootstrap_runtimes: true,
            auto_download_updates: true,
            dismissed_update_version: None,
            dismissed_ids: HashSet::new(),
            download_dir: None,
        }
    }
}

impl AppConfig {
    /// Clamps numeric preferences to safe MPV / UI bounds.
    pub fn sanitize(&mut self) {
        self.ai_sub.sanitize();
        if !self.sub_scale.is_finite() {
            self.sub_scale = 1.0;
        }
        self.sub_scale = self.sub_scale.clamp(0.6, 2.0);
        self.sub_pos = self.sub_pos.clamp(70, 100);
        let trimmed = self.streaming_server_url.trim().trim_end_matches('/');
        if trimmed.is_empty() || (!trimmed.starts_with("http://") && !trimmed.starts_with("https://")) {
            self.streaming_server_url = default_streaming_server_url();
        } else {
            self.streaming_server_url = trimmed.to_string();
        }

        let mut deduped: Vec<String> = Vec::with_capacity(self.recent_searches.len().min(MAX_RECENT_SEARCHES));
        for raw in &self.recent_searches {
            let clean = raw.trim();
            if clean.is_empty() {
                continue;
            }
            if !deduped.iter().any(|existing| existing.eq_ignore_ascii_case(clean)) {
                deduped.push(clean.chars().take(80).collect());
                if deduped.len() >= MAX_RECENT_SEARCHES {
                    break;
                }
            }
        }
        self.recent_searches = deduped;

        if let Some(ref ver) = self.dismissed_update_version {
            let clean = ver.trim();
            if clean.is_empty() {
                self.dismissed_update_version = None;
            } else if clean.len() != ver.len() {
                self.dismissed_update_version = Some(clean.to_string());
            }
        }
        self.dismissed_ids = self
            .dismissed_ids
            .iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();

        if let Some(ref dir) = self.download_dir {
            let clean = dir.trim();
            if clean.is_empty() {
                self.download_dir = None;
            } else if clean.len() != dir.len() {
                self.download_dir = Some(clean.to_string());
            }
        }
    }

    pub fn dismiss_title(&mut self, id: &str) -> bool {
        let clean = id.trim();
        if clean.is_empty() {
            return false;
        }
        self.dismissed_ids.insert(clean.to_string())
    }

    pub fn undismiss_title(&mut self, id: &str) -> bool {
        let clean = id.trim();
        if clean.is_empty() {
            return false;
        }
        self.dismissed_ids.remove(clean)
    }

    pub fn is_title_dismissed(&self, id: &str) -> bool {
        let clean = id.trim();
        !clean.is_empty() && self.dismissed_ids.contains(clean)
    }

    /// Prepends a query to `recent_searches` (deduplicated case-insensitively, capped at 10).
    pub fn record_recent_search(&mut self, query: &str) {
        let clean: String = query.trim().chars().take(80).collect();
        if clean.is_empty() {
            return;
        }
        self.recent_searches
            .retain(|existing| !existing.eq_ignore_ascii_case(&clean));
        self.recent_searches.insert(0, clean);
        self.recent_searches.truncate(MAX_RECENT_SEARCHES);
    }

    pub fn remove_recent_search(&mut self, query: &str) {
        let clean = query.trim();
        self.recent_searches
            .retain(|existing| !existing.eq_ignore_ascii_case(clean));
    }

    pub fn clear_recent_searches(&mut self) {
        self.recent_searches.clear();
    }

    pub fn mark_stremio_synced(&mut self) {
        self.last_stremio_sync = Some(Utc::now());
    }

    pub fn load() -> Self {
        Self::load_from(&config_file_path())
    }

    pub fn load_from(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<AppConfig>(&raw) {
                Ok(mut cfg) => {
                    cfg.sanitize();
                    cfg
                }
                Err(_) => Self::default(),
            },
            Err(_) => Self::default(),
        }
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&config_file_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create config dir {}", parent.display()))?;
        }
        let mut copy = self.clone();
        copy.sanitize();
        let json = serde_json::to_string_pretty(&copy)?;
        fs::write(path, json)
            .with_context(|| format!("failed to write config {}", path.display()))?;
        Ok(())
    }
}

/// Content-aware automatic MPV shader profile selector:
/// - Native 4K / UHD / HDR / Dolby Vision (including 4K HDR/DV animation & anime) -> `ShaderProfile::Pure4kHdr`
/// - SDR Anime / Animation (<= 1080p) -> `ShaderProfile::Anime4kFast`
/// - SDR 1080p / 720p live-action -> `ShaderProfile::Cas`
pub fn select_auto_shader_profile(
    media_type: &str,
    imdb_or_id: &str,
    genres: &[String],
    resolution: &str,
    width: u32,
    height: u32,
    is_hdr: bool,
    is_dv: bool,
) -> ShaderProfile {
    let res = resolution.to_ascii_lowercase();
    let is_4k = matches!(res.as_str(), "4k" | "2160p" | "uhd") || width >= 3000 || height >= 1600;
    if is_4k || is_hdr || is_dv {
        return ShaderProfile::Pure4kHdr;
    }

    let mt = media_type.to_ascii_lowercase();
    let id_lower = imdb_or_id.to_ascii_lowercase();
    let is_anime = id_lower.starts_with("kitsu:")
        || id_lower.starts_with("mal:")
        || mt == "anime"
        || genres.iter().any(|g| {
            let gl = g.to_ascii_lowercase();
            gl.contains("anime") || gl.contains("animation")
        });

    if is_anime {
        return ShaderProfile::Anime4kFast;
    }

    ShaderProfile::Cas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_sanitization() {
        let dir = std::env::temp_dir().join(format!("aether-gpui-cfg-test-{}", uuid::Uuid::new_v4()));
        let path = dir.join("config.json");

        let cfg = AppConfig {
            theme: ThemeId::AppleGlass,
            scale: UiScale::Large,
            stream_profile: StreamProfile::Max4k,
            preferred_lang: PreferredLang::En,
            dual_sub: true,
            sub_scale: 9.5,
            sub_pos: 20,
            streaming_server_url: "invalid-url".to_string(),
            auto_translate_tr: false,
            hover_trailer_preview: false,
            hover_delay_mode: HoverDelayMode::ManualOnly,
            start_maximized: false,
            has_debrid: true,
            night_mode_audio: true,
            ..Default::default()
        };
        cfg.save_to(&path).expect("save config");

        let loaded = AppConfig::load_from(&path);
        assert_eq!(loaded.theme, ThemeId::AppleGlass);
        assert_eq!(loaded.scale, UiScale::Large);
        assert_eq!(loaded.stream_profile, StreamProfile::Max4k);
        assert_eq!(loaded.preferred_lang, PreferredLang::En);
        assert!(loaded.dual_sub);
        assert!(!loaded.auto_translate_tr);
        assert!(!loaded.hover_trailer_preview);
        assert_eq!(loaded.hover_delay_mode, HoverDelayMode::ManualOnly);
        assert!(!loaded.start_maximized);
        assert!(loaded.has_debrid);
        assert!(loaded.night_mode_audio);
        assert!((loaded.sub_scale - 2.0).abs() < f64::EPSILON);
        assert_eq!(loaded.sub_pos, 70);
        assert_eq!(loaded.streaming_server_url, "http://127.0.0.1:11470");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_json_fills_defaults() {
        let parsed: AppConfig = serde_json::from_str(r#"{"theme":"amoled"}"#).unwrap();
        assert_eq!(parsed.theme, ThemeId::Amoled);
        assert!(parsed.auto_play_failover);
        assert!(parsed.auto_load_sub);
        assert!(parsed.auto_translate_sub);
        assert!(parsed.xray_enabled);
        assert!(parsed.skip_intro_enabled);
        assert!(parsed.auto_sync_stremio);
        assert!(parsed.auto_translate_tr);
        assert!(parsed.hover_trailer_preview);
        assert_eq!(parsed.hover_delay_mode, HoverDelayMode::Balanced1200ms);
        assert!(parsed.start_maximized);
        assert!(AppConfig::default().start_maximized);
        assert_eq!(
            AppConfig::default().hover_delay_mode,
            HoverDelayMode::Balanced1200ms
        );
        assert!(!parsed.has_debrid);
        assert!(!AppConfig::default().has_debrid);
        assert!(!parsed.night_mode_audio);
        assert!(!AppConfig::default().night_mode_audio);
        assert!(parsed.recent_searches.is_empty());
        assert!(parsed.last_stremio_sync.is_none());
        assert_eq!(parsed.scale, UiScale::Standard);
    }

    #[test]
    fn hover_delay_mode_variants_and_serde() {
        assert_eq!(HoverDelayMode::ALL.len(), 4);
        assert_eq!(HoverDelayMode::Fast800ms.delay_ms(), Some(800));
        assert_eq!(HoverDelayMode::Balanced1200ms.delay_ms(), Some(1150));
        assert_eq!(HoverDelayMode::Slow1800ms.delay_ms(), Some(1750));
        assert_eq!(HoverDelayMode::ManualOnly.delay_ms(), None);
        assert_eq!(HoverDelayMode::default(), HoverDelayMode::Balanced1200ms);
        for &mode in HoverDelayMode::ALL {
            assert!(!mode.label_tr().is_empty());
            assert!(!mode.short_label_tr().is_empty());
            assert!(!mode.label_en().is_empty());
            let encoded = serde_json::to_string(&mode).expect("serialize HoverDelayMode");
            let decoded: HoverDelayMode =
                serde_json::from_str(&encoded).expect("deserialize HoverDelayMode");
            assert_eq!(decoded, mode);
        }
    }

    #[test]
    fn recent_searches_dedup_cap_and_sync_timestamp() {
        let mut cfg = AppConfig::default();
        for i in 1..=12 {
            cfg.record_recent_search(&format!("Query {i}"));
        }
        assert_eq!(cfg.recent_searches.len(), MAX_RECENT_SEARCHES);
        assert_eq!(cfg.recent_searches[0], "Query 12");
        assert_eq!(cfg.recent_searches[9], "Query 3");

        // Case-insensitive dedup moves existing query to front
        cfg.record_recent_search("  query 5  ");
        assert_eq!(cfg.recent_searches.len(), MAX_RECENT_SEARCHES);
        assert_eq!(cfg.recent_searches[0], "query 5");

        cfg.remove_recent_search("QUERY 5");
        assert_eq!(cfg.recent_searches.len(), MAX_RECENT_SEARCHES - 1);
        assert_ne!(cfg.recent_searches[0], "query 5");

        cfg.mark_stremio_synced();
        assert!(cfg.last_stremio_sync.is_some());

        cfg.clear_recent_searches();
        assert!(cfg.recent_searches.is_empty());
    }

    #[test]
    fn auto_shader_classification() {
        // SDR 1080p Animation/Anime -> Anime4kFast
        assert_eq!(
            select_auto_shader_profile("series", "tt1", &["Animation".into()], "1080p", 1920, 1080, false, false),
            ShaderProfile::Anime4kFast
        );
        assert_eq!(
            select_auto_shader_profile("anime", "kitsu:1234", &[], "1080p", 1920, 1080, false, false),
            ShaderProfile::Anime4kFast
        );
        // 4K / HDR / DV live-action -> Pure4kHdr
        assert_eq!(
            select_auto_shader_profile("movie", "tt1", &["Sci-Fi".into()], "4k", 3840, 2160, true, false),
            ShaderProfile::Pure4kHdr
        );
        // 4K HDR/DV Animation/Anime (e.g. Pixar, Spider-Verse, Arcane) MUST select Pure4kHdr AHEAD of is_anime!
        assert_eq!(
            select_auto_shader_profile("movie", "tt9362722", &["Animation".into(), "Action".into()], "4k", 3840, 2160, true, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            select_auto_shader_profile("series", "tt11126994", &["Animation".into()], "1080p", 1920, 1080, true, false),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            select_auto_shader_profile("series", "tt11126994", &["Animation".into()], "1080p", 1920, 1080, false, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            select_auto_shader_profile("movie", "mal:5114", &["Anime".into()], "2160p", 3840, 2160, false, false),
            ShaderProfile::Pure4kHdr
        );
        // SDR 1080p live-action -> Cas
        assert_eq!(
            select_auto_shader_profile("series", "tt1", &["Crime".into()], "1080p", 1920, 1080, false, false),
            ShaderProfile::Cas
        );
    }

    #[test]
    fn shader_profile_lossless_config_roundtrip_and_download_dir_compat() {
        assert_eq!(ShaderProfile::ALL.len(), 5);
        for &profile in ShaderProfile::ALL {
            let key = profile.as_config_key();
            assert_eq!(
                ShaderProfile::from_config_key(key),
                Some(profile),
                "config key roundtrip failed for {profile:?}"
            );
            let encoded = serde_json::to_string(&profile).expect("serialize ShaderProfile");
            let decoded: ShaderProfile =
                serde_json::from_str(&encoded).expect("deserialize ShaderProfile");
            assert_eq!(decoded, profile, "serde roundtrip failed for {profile:?}");

            // Canonical config key must also deserialize directly via serde
            let from_key_json: ShaderProfile =
                serde_json::from_str(&format!("\"{key}\"")).expect("deserialize config key");
            assert_eq!(from_key_json, profile);
        }

        // Specifically verify Off and Fast1080p are never coerced to Pure4kHdr or Cas
        assert_eq!(ShaderProfile::from_config_key("off"), Some(ShaderProfile::Off));
        assert_eq!(
            ShaderProfile::from_config_key("fast_1080p"),
            Some(ShaderProfile::Fast1080p)
        );
        assert_eq!(
            ShaderProfile::from_config_key("pure_4k_hdr"),
            Some(ShaderProfile::Pure4kHdr)
        );
        assert_eq!(ShaderProfile::from_config_key("cas"), Some(ShaderProfile::Cas));
        assert_eq!(
            ShaderProfile::from_config_key("anime4k_fast"),
            Some(ShaderProfile::Anime4kFast)
        );
        assert_eq!(ShaderProfile::from_config_key("unknown_mode"), None);

        // Legacy v0.6.0 config.json omitting download_dir loads cleanly as None
        let legacy: AppConfig = serde_json::from_str(r#"{"theme":"fusion"}"#).unwrap();
        assert!(legacy.download_dir.is_none());
        assert!(AppConfig::default().download_dir.is_none());

        // download_dir roundtrip + whitespace sanitization
        let mut cfg = AppConfig {
            download_dir: Some("  D:\\Media\\AetherDownloads  ".to_string()),
            ..Default::default()
        };
        cfg.sanitize();
        assert_eq!(
            cfg.download_dir.as_deref(),
            Some("D:\\Media\\AetherDownloads")
        );
        let json = serde_json::to_string(&cfg).expect("serialize AppConfig with download_dir");
        let parsed: AppConfig =
            serde_json::from_str(&json).expect("deserialize AppConfig with download_dir");
        assert_eq!(
            parsed.download_dir.as_deref(),
            Some("D:\\Media\\AetherDownloads")
        );

        let mut blank = AppConfig {
            download_dir: Some("   ".to_string()),
            ..Default::default()
        };
        blank.sanitize();
        assert!(blank.download_dir.is_none());
    }

    #[test]
    fn ai_subtitle_config_defaults_clamping_and_serde() {
        assert_eq!(AiSubtitleProvider::ALL.len(), 9);
        assert_eq!(AiSubtitleProvider::default(), AiSubtitleProvider::Auto);
        assert_eq!(AiSubtitleProvider::FreeCloud.label_tr(), "Ücretsiz Bulut");
        assert_eq!(
            AiSubtitleProvider::FreeCloud.default_model(),
            "reverso-neural-context"
        );
        assert_eq!(
            AiSubtitleProvider::FreeCloud.default_base_url(),
            "https://api.reverso.net/translate/v1/translation"
        );
        assert!(!AiSubtitleProvider::FreeCloud.needs_api_key());
        assert!(AiSubtitleProvider::FreeCloud.env_var_names().is_empty());
        assert_eq!(
            serde_json::to_string(&AiSubtitleProvider::FreeCloud).unwrap(),
            "\"free_cloud\""
        );
        assert_eq!(
            serde_json::from_str::<AiSubtitleProvider>("\"free_cloud\"").unwrap(),
            AiSubtitleProvider::FreeCloud
        );
        assert_eq!(
            serde_json::from_str::<AiSubtitleProvider>("\"reverso\"").unwrap(),
            AiSubtitleProvider::FreeCloud
        );

        assert_eq!(
            AiSubtitleProvider::GoogleTranslate.label_tr(),
            "Google Translate"
        );
        assert_eq!(
            AiSubtitleProvider::GoogleTranslate.default_model(),
            "google-gtx"
        );
        assert_eq!(
            AiSubtitleProvider::GoogleTranslate.default_base_url(),
            "https://translate.googleapis.com/translate_a/single"
        );
        assert!(!AiSubtitleProvider::GoogleTranslate.needs_api_key());
        assert!(AiSubtitleProvider::GoogleTranslate.env_var_names().is_empty());
        assert_eq!(
            serde_json::to_string(&AiSubtitleProvider::GoogleTranslate).unwrap(),
            "\"google_translate\""
        );
        assert_eq!(
            serde_json::from_str::<AiSubtitleProvider>("\"google_translate\"").unwrap(),
            AiSubtitleProvider::GoogleTranslate
        );
        assert_eq!(
            serde_json::from_str::<AiSubtitleProvider>("\"google\"").unwrap(),
            AiSubtitleProvider::GoogleTranslate
        );

        assert_eq!(
            AiSubtitleProvider::BuiltinLocal.label_tr(),
            "Ücretsiz Yerel AI"
        );
        assert_eq!(AiSubtitleProvider::BuiltinLocal.default_model(), "gemma-3-4b");
        assert_eq!(
            AiSubtitleProvider::BuiltinLocal.default_base_url(),
            "http://127.0.0.1:11435"
        );
        assert!(!AiSubtitleProvider::BuiltinLocal.needs_api_key());
        assert!(AiSubtitleProvider::BuiltinLocal.env_var_names().is_empty());
        assert_eq!(
            serde_json::to_string(&AiSubtitleProvider::BuiltinLocal).unwrap(),
            "\"builtin_local\""
        );
        assert_eq!(
            serde_json::from_str::<AiSubtitleProvider>("\"builtin_local\"").unwrap(),
            AiSubtitleProvider::BuiltinLocal
        );

        assert_eq!(AiSubtitleProvider::Ollama.default_model(), "qwen2.5:14b");
        assert_eq!(AiSubtitleProvider::Ollama.default_base_url(), "http://127.0.0.1:11434");
        assert_eq!(AiSubtitleProvider::Gemini.default_model(), "gemini-2.5-flash");
        assert_eq!(AiSubtitleProvider::Groq.default_model(), "llama-3.3-70b-versatile");
        assert_eq!(
            AiSubtitleProvider::OpenRouter.default_model(),
            "google/gemma-4-31b-it:free"
        );
        assert_eq!(AiSubtitleProvider::OpenAiCompatible.default_model(), "gpt-4o-mini");
        assert_eq!(
            AiSubtitleProvider::OpenAiCompatible.default_base_url(),
            "https://api.openai.com/v1"
        );
        assert!(!AiSubtitleProvider::Ollama.needs_api_key());
        assert!(AiSubtitleProvider::Gemini.needs_api_key());
        assert!(AiSubtitleProvider::Groq.needs_api_key());
        assert!(AiSubtitleProvider::OpenRouter.needs_api_key());
        assert!(AiSubtitleProvider::OpenAiCompatible.needs_api_key());
        assert!(AiSubtitleProvider::Gemini.env_var_names().contains(&"GEMINI_API_KEY"));

        assert_eq!(AiSubtitleTone::ALL.len(), 3);
        assert_eq!(AiSubtitleTone::default(), AiSubtitleTone::NaturalCinema);
        for &tone in AiSubtitleTone::ALL {
            assert!(!tone.label_tr().is_empty());
            assert!(!tone.prompt_instruction().is_empty());
        }

        let mut cfg = AiSubtitleConfig {
            provider: AiSubtitleProvider::Auto,
            api_key: "  AIzaTestKey123  ".into(),
            base_url: " http://127.0.0.1:11434/ ".into(),
            model: "  gemini-2.5-flash  ".into(),
            batch_size: 999,
            context_window: 99,
            tone: AiSubtitleTone::Casual,
            strip_sdh: true,
        };
        cfg.sanitize();
        assert_eq!(cfg.api_key, "AIzaTestKey123");
        assert_eq!(cfg.base_url, "http://127.0.0.1:11434");
        assert_eq!(cfg.model, "gemini-2.5-flash");
        assert_eq!(cfg.batch_size, 60);
        assert_eq!(cfg.context_window, 6);
        assert!(cfg.has_explicit_or_env_key());
        assert_eq!(cfg.effective_provider_badge(), "Gemini · gemini-2.5-flash");

        // Legacy AppConfig JSON without ai_sub or ai_sub_local_preset fills safe defaults
        let legacy: AppConfig = serde_json::from_str(r#"{"theme":"fusion"}"#).unwrap();
        assert_eq!(legacy.ai_sub.provider, AiSubtitleProvider::Auto);
        assert_eq!(legacy.ai_sub.batch_size, 35);
        assert_eq!(legacy.ai_sub.context_window, 3);
        assert_eq!(legacy.ai_sub.tone, AiSubtitleTone::NaturalCinema);
        assert_eq!(legacy.ai_sub_local_preset, LocalAiModelPreset::Gemma3_4B);
    }

    #[test]
    fn local_ai_model_preset_metadata_urls_and_serde_backward_compat() {
        assert_eq!(LocalAiModelPreset::ALL.len(), 3);
        assert_eq!(LocalAiModelPreset::default(), LocalAiModelPreset::Gemma3_4B);

        assert_eq!(LocalAiModelPreset::Gemma3_4B.id(), "gemma-3-4b");
        assert_eq!(
            LocalAiModelPreset::Gemma3_4B.display_name_tr(),
            "Gemma 3 4B (Önerilen · Sinema Türkçesi)"
        );
        assert_eq!(
            LocalAiModelPreset::Gemma3_4B.short_label_tr(),
            "Gemma 3 4B · 2.4 GB"
        );
        assert_eq!(
            LocalAiModelPreset::Gemma3_4B.filename(),
            "gemma-3-4b-it-Q4_K_M.gguf"
        );
        assert_eq!(
            LocalAiModelPreset::Gemma3_4B.download_url(),
            "https://huggingface.co/unsloth/gemma-3-4b-it-GGUF/resolve/main/gemma-3-4b-it-Q4_K_M.gguf"
        );
        assert_eq!(LocalAiModelPreset::Gemma3_4B.approx_size_mb(), 2375);

        assert_eq!(LocalAiModelPreset::Qwen25_3B.id(), "qwen2.5-3b");
        assert_eq!(
            LocalAiModelPreset::Qwen25_3B.display_name_tr(),
            "Qwen 2.5 3B (Hızlı · Hafif)"
        );
        assert_eq!(
            LocalAiModelPreset::Qwen25_3B.short_label_tr(),
            "Qwen 2.5 3B · 2.0 GB"
        );
        assert_eq!(
            LocalAiModelPreset::Qwen25_3B.filename(),
            "qwen2.5-3b-instruct-q4_k_m.gguf"
        );
        assert_eq!(
            LocalAiModelPreset::Qwen25_3B.download_url(),
            "https://huggingface.co/Qwen/Qwen2.5-3B-Instruct-GGUF/resolve/main/qwen2.5-3b-instruct-q4_k_m.gguf"
        );
        assert_eq!(LocalAiModelPreset::Qwen25_3B.approx_size_mb(), 2007);

        assert_eq!(LocalAiModelPreset::Qwen25_7B.id(), "qwen2.5-7b");
        assert_eq!(
            LocalAiModelPreset::Qwen25_7B.display_name_tr(),
            "Qwen 2.5 7B (Stüdyo Kalite)"
        );
        assert_eq!(
            LocalAiModelPreset::Qwen25_7B.short_label_tr(),
            "Qwen 2.5 7B · 4.5 GB"
        );
        assert_eq!(
            LocalAiModelPreset::Qwen25_7B.filename(),
            "Qwen2.5-7B-Instruct-Q4_K_M.gguf"
        );
        assert_eq!(
            LocalAiModelPreset::Qwen25_7B.download_url(),
            "https://huggingface.co/bartowski/Qwen2.5-7B-Instruct-GGUF/resolve/main/Qwen2.5-7B-Instruct-Q4_K_M.gguf"
        );
        assert_eq!(LocalAiModelPreset::Qwen25_7B.approx_size_mb(), 4466);

        for &preset in LocalAiModelPreset::ALL {
            assert!(preset.download_url().starts_with("https://huggingface.co/"));
            assert!(preset.filename().ends_with(".gguf"));
            assert_eq!(
                LocalAiModelPreset::from_id_or_filename(preset.id()),
                Some(preset)
            );
            assert_eq!(
                LocalAiModelPreset::from_id_or_filename(preset.filename()),
                Some(preset)
            );
            let encoded = serde_json::to_string(&preset).expect("serialize preset");
            let decoded: LocalAiModelPreset =
                serde_json::from_str(&encoded).expect("deserialize preset");
            assert_eq!(decoded, preset);
        }

        // Alias compatibility
        assert_eq!(
            serde_json::from_str::<LocalAiModelPreset>("\"Qwen25_7B\"").unwrap(),
            LocalAiModelPreset::Qwen25_7B
        );
        assert_eq!(
            serde_json::from_str::<LocalAiModelPreset>("\"qwen25_3b\"").unwrap(),
            LocalAiModelPreset::Qwen25_3B
        );

        // AppConfig roundtrip preserves ai_sub_local_preset & BuiltinLocal provider
        let mut cfg = AppConfig::default();
        cfg.ai_sub.provider = AiSubtitleProvider::BuiltinLocal;
        cfg.ai_sub_local_preset = LocalAiModelPreset::Qwen25_7B;
        let json = serde_json::to_string(&cfg).expect("serialize AppConfig");
        let parsed: AppConfig = serde_json::from_str(&json).expect("deserialize AppConfig");
        assert_eq!(parsed.ai_sub.provider, AiSubtitleProvider::BuiltinLocal);
        assert_eq!(parsed.ai_sub_local_preset, LocalAiModelPreset::Qwen25_7B);
    }

    #[test]
    fn v050_preferences_legacy_deserialization_and_sanitization() {
        // Legacy config.json from v0.4.0 omitting all v0.5.0 fields & ai_sub.strip_sdh
        let legacy_json = r#"{
            "theme": "netflix",
            "ai_sub": {
                "provider": "gemini",
                "api_key": "",
                "base_url": "",
                "model": "gemini-2.5-flash",
                "batch_size": 35,
                "context_window": 3,
                "tone": "natural_cinema"
            }
        }"#;
        let legacy: AppConfig =
            serde_json::from_str(legacy_json).expect("deserialize legacy v0.4.0 config.json");
        assert_eq!(legacy.theme, ThemeId::Netflix);
        assert!(legacy.auto_play_next_episode);
        assert!(!legacy.auto_skip_recap);
        assert!(legacy.auto_check_updates);
        assert!(legacy.dismissed_update_version.is_none());
        assert!(legacy.dismissed_ids.is_empty());
        assert!(legacy.ai_sub.strip_sdh);

        // AppConfig::default() matches exact v0.5.0 defaults
        let defaults = AppConfig::default();
        assert!(defaults.auto_play_next_episode);
        assert!(!defaults.auto_skip_recap);
        assert!(defaults.auto_check_updates);
        assert!(defaults.dismissed_update_version.is_none());
        assert!(defaults.dismissed_ids.is_empty());
        assert!(defaults.ai_sub.strip_sdh);

        // Roundtrip + sanitize + dismiss helpers
        let mut cfg = AppConfig::default();
        cfg.auto_play_next_episode = false;
        cfg.auto_skip_recap = true;
        cfg.auto_check_updates = false;
        cfg.ai_sub.strip_sdh = false;
        cfg.dismissed_update_version = Some("  v0.5.1  ".to_string());
        cfg.dismissed_ids.insert("  ".to_string());
        cfg.dismissed_ids.insert("  tt1234567  ".to_string());
        assert!(cfg.dismiss_title("tt7654321"));
        assert!(!cfg.dismiss_title("tt7654321"));
        assert!(cfg.is_title_dismissed("tt7654321"));
        cfg.sanitize();
        assert_eq!(cfg.dismissed_update_version.as_deref(), Some("v0.5.1"));
        assert_eq!(cfg.dismissed_ids.len(), 2);
        assert!(cfg.is_title_dismissed("tt1234567"));

        let json = serde_json::to_string(&cfg).expect("serialize v0.5.0 config");
        let mut roundtrip: AppConfig =
            serde_json::from_str(&json).expect("deserialize v0.5.0 config");
        assert!(!roundtrip.auto_play_next_episode);
        assert!(roundtrip.auto_skip_recap);
        assert!(!roundtrip.auto_check_updates);
        assert!(!roundtrip.ai_sub.strip_sdh);
        assert_eq!(roundtrip.dismissed_update_version.as_deref(), Some("v0.5.1"));
        assert!(roundtrip.undismiss_title("tt1234567"));
        assert!(!roundtrip.is_title_dismissed("tt1234567"));

        roundtrip.dismissed_update_version = Some("   ".to_string());
        roundtrip.sanitize();
        assert!(roundtrip.dismissed_update_version.is_none());
    }

    #[test]
    fn v060_zero_touch_defaults_legacy_deserialization_and_roundtrip() {
        // AppConfig::default() initializes all three v0.6.0 zero-touch fields cleanly
        let defaults = AppConfig::default();
        assert!(!defaults.first_run_completed);
        assert!(defaults.auto_bootstrap_runtimes);
        assert!(defaults.auto_download_updates);

        // Legacy v0.5.0 config.json omitting all v0.6.0 fields deserializes cleanly
        let legacy_v050_json = r#"{
            "theme": "prime",
            "auto_check_updates": true,
            "auto_play_next_episode": true,
            "auto_skip_recap": false
        }"#;
        let legacy: AppConfig =
            serde_json::from_str(legacy_v050_json).expect("deserialize legacy v0.5.0 config.json");
        assert_eq!(legacy.theme, ThemeId::Prime);
        assert!(!legacy.first_run_completed);
        assert!(legacy.auto_bootstrap_runtimes);
        assert!(legacy.auto_download_updates);

        // Explicit non-default values survive JSON serialization + disk roundtrip
        let mut cfg = AppConfig::default();
        cfg.first_run_completed = true;
        cfg.auto_bootstrap_runtimes = false;
        cfg.auto_download_updates = false;

        let encoded = serde_json::to_string(&cfg).expect("serialize v0.6.0 config");
        let decoded: AppConfig =
            serde_json::from_str(&encoded).expect("deserialize v0.6.0 config");
        assert!(decoded.first_run_completed);
        assert!(!decoded.auto_bootstrap_runtimes);
        assert!(!decoded.auto_download_updates);
    }
}
