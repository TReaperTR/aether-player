use once_cell_or_std::OnceLock;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use url::Url;

use crate::api::stremio::RawAddonStream;
use crate::core::config::{PreferredLang, StreamProfile};

mod once_cell_or_std {
    pub use std::sync::OnceLock;
}

// ============================================================================
// PUBLIC TYPES
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    #[default]
    Unknown,
    Sd480,
    Hd720,
    Fhd1080,
    Uhd4k,
}

impl Resolution {
    pub fn rank(self) -> u8 {
        match self {
            Resolution::Unknown => 0,
            Resolution::Sd480 => 1,
            Resolution::Hd720 => 2,
            Resolution::Fhd1080 => 3,
            Resolution::Uhd4k => 4,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Resolution::Uhd4k => "4K",
            Resolution::Fhd1080 => "1080p",
            Resolution::Hd720 => "720p",
            Resolution::Sd480 => "480p",
            Resolution::Unknown => "SD",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SourceType {
    #[default]
    Unknown,
    CamTs,
    Hdtv,
    WebRip,
    WebDl,
    BluRay,
    Remux,
}

impl SourceType {
    pub fn label(self) -> &'static str {
        match self {
            SourceType::Remux => "REMUX",
            SourceType::BluRay => "BluRay",
            SourceType::WebDl => "WEB-DL",
            SourceType::WebRip => "WEBRip",
            SourceType::Hdtv => "HDTV",
            SourceType::CamTs => "CAM/TS",
            SourceType::Unknown => "",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScoreTier {
    High,
    Mid,
    Low,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeedTier {
    InstantHttp,
    Jet,
    Fast,
    Moderate,
    Slow,
    #[default]
    Unknown,
}

/// Classifies the startup / playback speed tier of a non-Debrid stream.
pub fn classify_speed_tier(
    is_verified_free_http: bool,
    seeders: Option<u32>,
    size_mb: Option<f64>,
) -> SpeedTier {
    if is_verified_free_http {
        return SpeedTier::InstantHttp;
    }
    let Some(s) = seeders else {
        return SpeedTier::Unknown;
    };
    if s == 0 {
        return SpeedTier::Unknown;
    }
    let size_gb = size_mb.map(|mb| mb / 1024.0).unwrap_or(2.0).max(0.5);
    let ratio = (s as f64) / size_gb;
    if s >= 250 || (s >= 120 && ratio >= 60.0) {
        SpeedTier::Jet
    } else if s >= 60 && ratio >= 15.0 {
        SpeedTier::Fast
    } else if s >= 20 && ratio >= 5.0 {
        SpeedTier::Moderate
    } else {
        SpeedTier::Slow
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickKind {
    Best,
    Fastest,
    MaxQuality,
}

impl PickKind {
    pub fn label_tr(self) -> &'static str {
        match self {
            PickKind::Best => "Önerilen",
            PickKind::Fastest => "En Hızlı",
            PickKind::MaxQuality => "Maks Kalite",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            PickKind::Best => "Recommended",
            PickKind::Fastest => "Fastest",
            PickKind::MaxQuality => "Max Quality",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StreamFilter {
    #[default]
    All,
    Uhd4k,
    Fhd1080,
    HdrDv,
    TrMulti,
    Fast50Plus,
    CachedInstant,
}

impl StreamFilter {
    pub const ALL: &'static [StreamFilter] = &[
        StreamFilter::All,
        StreamFilter::Uhd4k,
        StreamFilter::Fhd1080,
        StreamFilter::HdrDv,
        StreamFilter::TrMulti,
        StreamFilter::Fast50Plus,
        StreamFilter::CachedInstant,
    ];

    pub fn label_tr(self) -> &'static str {
        match self {
            StreamFilter::All => "Tümü",
            StreamFilter::Uhd4k => "4K",
            StreamFilter::Fhd1080 => "1080p",
            StreamFilter::HdrDv => "HDR / DV",
            StreamFilter::TrMulti => "TR / Multi",
            StreamFilter::Fast50Plus => "Hızlı (50+)",
            StreamFilter::CachedInstant => "Anında",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            StreamFilter::All => "All",
            StreamFilter::Uhd4k => "4K",
            StreamFilter::Fhd1080 => "1080p",
            StreamFilter::HdrDv => "HDR / DV",
            StreamFilter::TrMulti => "TR / Multi",
            StreamFilter::Fast50Plus => "Fast (50+)",
            StreamFilter::CachedInstant => "Instant",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum StreamSort {
    #[default]
    Score,
    Default,
    Seeders,
    Quality,
    SizeAsc,
}

#[derive(Debug, Clone, Default)]
pub struct StreamFilterOptions {
    pub filter: StreamFilter,
    pub clean_only: bool,
    pub query: String,
    pub sort: StreamSort,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct StreamMetadata {
    pub addon_name: String,
    pub stream_name: String,
    pub description: String,
    pub raw_text: String,
    pub release_title: String,
    pub release_group: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub resolution: Resolution,
    pub is_dv: bool,
    #[serde(default)]
    pub is_dv_hybrid: bool,
    #[serde(default)]
    pub is_dv_only: bool,
    pub is_hdr: bool,
    pub is_hdr10_plus: bool,
    pub is_10bit: bool,
    pub codec: Option<String>,
    pub audio_label: Option<String>,
    pub is_atmos: bool,
    pub is_truehd: bool,
    pub is_dts_hd: bool,
    pub is_ddp: bool,
    pub is_surround: bool,
    pub source: SourceType,
    pub streaming_service: Option<String>,
    pub is_junk: bool,
    pub is_cached: bool,
    pub debrid_provider: Option<String>,
    pub size_mb: Option<f64>,
    pub size_label: Option<String>,
    pub seeders: Option<u32>,
    pub has_tr: bool,
    pub has_en: bool,
    pub is_multi: bool,
    pub foreign_langs: Vec<String>,
    pub is_foreign_only: bool,
    pub is_foreign_primary: bool,
    pub is_external: bool,
    pub is_playable: bool,
    #[serde(default)]
    pub speed_tier: SpeedTier,
}

impl StreamMetadata {
    /// Compact Turkish speed tier badge for non-Debrid stream cards & smart pick pills.
    pub fn speed_tag_tr(&self) -> Option<String> {
        match self.speed_tier {
            SpeedTier::InstantHttp => Some("Anında HTTP".to_string()),
            SpeedTier::Jet => Some(match self.seeders {
                Some(s) => format!("Jet · {s} seed"),
                None => "Jet".to_string(),
            }),
            SpeedTier::Fast => Some(match self.seeders {
                Some(s) => format!("Hızlı · {s} seed"),
                None => "Hızlı".to_string(),
            }),
            SpeedTier::Moderate => Some(match self.seeders {
                Some(s) => format!("Orta · {s} seed"),
                None => "Orta".to_string(),
            }),
            SpeedTier::Slow => match self.seeders {
                Some(s) if s > 0 => Some(format!("Yavaş · {s} seed")),
                None => Some("Yavaş".to_string()),
                _ => None,
            },
            SpeedTier::Unknown => None,
        }
    }

    /// Clean monochrome technical spec line (zero emojis) for GPUI stream cards.
    pub fn spec_summary(&self, lang_en: bool) -> String {
        if self.is_external {
            return if lang_en {
                "External Helper".to_string()
            } else {
                "Harici Bağlantı".to_string()
            };
        }
        let mut parts: Vec<String> = Vec::new();
        if self.resolution != Resolution::Unknown {
            parts.push(self.resolution.label().to_string());
        }
        if self.is_dv {
            parts.push("DV".to_string());
        } else if self.is_hdr10_plus {
            parts.push("HDR10+".to_string());
        } else if self.is_hdr {
            parts.push("HDR".to_string());
        }
        let src_lbl = self.source.label();
        if !src_lbl.is_empty() {
            if let Some(ref svc) = self.streaming_service {
                parts.push(format!("{svc} {src_lbl}"));
            } else {
                parts.push(src_lbl.to_string());
            }
        }
        if let Some(ref audio) = self.audio_label {
            parts.push(audio.clone());
        }
        if let Some(ref codec) = self.codec {
            parts.push(codec.clone());
        }
        if self.is_cached {
            if let Some(ref prov) = self.debrid_provider {
                parts.push(format!("{prov}+"));
            } else {
                parts.push(if lang_en { "Instant" } else { "Anında" }.to_string());
            }
        } else if let Some(s) = self.seeders {
            parts.push(if lang_en {
                format!("{s} seeds")
            } else {
                format!("{s} kaynak")
            });
        }
        if let Some(ref sz) = self.size_label {
            parts.push(sz.clone());
        }
        if self.has_tr {
            parts.push("TR".to_string());
        } else if self.is_multi && !self.is_foreign_primary {
            parts.push("Multi".to_string());
        } else if self.is_foreign_primary {
            if let Some(first) = self.foreign_langs.first() {
                parts.push(if lang_en {
                    format!("Foreign: {first}")
                } else {
                    format!("Farklı dil: {first}")
                });
            }
        }
        parts.join(" · ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ScoreBreakdown {
    pub base: i32,
    pub resolution: i32,
    pub hdr_codec: i32,
    pub source_audio: i32,
    pub availability: i32,
    pub language: i32,
    pub size_fit: i32,
    pub group: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RankedStream {
    pub index: usize,
    pub stream: RawAddonStream,
    pub meta: StreamMetadata,
    pub score: u8,
    pub tier: ScoreTier,
    pub reasons: Vec<String>,
    pub breakdown: ScoreBreakdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpotlightPick {
    pub kind: PickKind,
    pub stream: RankedStream,
}

/// Maximum number of diverse candidates selected for automatic failover.
pub const FAILOVER_MAX_CANDIDATES: usize = 5;
/// Maximum number of diverse candidates selected for offline downloads.
pub const OFFLINE_DOWNLOAD_MAX_CANDIDATES: usize = 3;

/// Contextual hints passed to [`rank_streams_with_context`] for episode-accurate,
/// binge-aware, session-blacklist-safe smart source selection.
#[derive(Debug, Clone, Default)]
pub struct RankContext {
    pub expected_season: Option<u32>,
    pub expected_episode: Option<u32>,
    pub prefer_binge_group: Option<String>,
    pub blacklisted_keys: HashSet<String>,
}

/// Returns a canonical session-blacklist key for a stream:
/// `hash:<lowercase_info_hash>:<file_idx_or_auto>` for torrents, or
/// `url:<normalized_url>` for HTTP/magnet streams.
pub fn stream_blacklist_key(stream: &RawAddonStream) -> String {
    if let Some(hash) = stream
        .info_hash
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        let lower = hash.to_ascii_lowercase();
        return match stream.file_idx {
            Some(idx) => format!("hash:{lower}:{idx}"),
            None => format!("hash:{lower}:auto"),
        };
    }
    if let Some(raw_url) = stream
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        return format!("url:{}", normalize_canonical_url(raw_url));
    }
    format!(
        "addon:{}:{}:{}",
        stream.addon_id.trim().to_ascii_lowercase(),
        stream.name.trim().to_ascii_lowercase(),
        stream.title.trim().to_ascii_lowercase()
    )
}

#[derive(Debug, Clone, Default)]
pub struct StreamRankResult {
    pub ranked: Vec<RankedStream>,
    pub external: Vec<RankedStream>,
    pub best: Option<RankedStream>,
    pub fastest: Option<RankedStream>,
    pub max_quality: Option<RankedStream>,
    pub spotlight: Vec<SpotlightPick>,
    pub failover_queue: Vec<RankedStream>,
    pub hidden_debrid_count: usize,
}

// ============================================================================
// CONSTANTS & COMPILED REGEXES (NO LOOKAHEADS)
// ============================================================================

const FOREIGN_ISO_CODES: &[&str] = &[
    "CZ", "CS", "SK", "PL", "RU", "UA", "UK", "FR", "ES", "MX", "LA", "IT", "DE", "AT", "CH", "PT",
    "BR", "HI", "IN", "HU", "RO", "BG", "NL", "BE", "AR", "FA", "IR", "SV", "SE", "NO", "DA", "DK",
    "FI", "EL", "GR", "ZH", "CN", "TW", "JA", "JP", "KO", "KR", "VI", "VN", "TH", "ID", "HR", "SR",
    "RS", "SL", "SI", "LT", "LV", "ET", "EE", "HE", "IL", "TA", "TE", "ML", "KN", "BN", "PA", "MR",
];

const NON_RELEASE_GROUP_TOKENS: &[&str] = &[
    "DL", "RIP", "HD", "FHD", "UHD", "SD", "MA", "HDR", "HDR10", "DV", "DOVI", "HLG", "SDR",
    "X264", "X265", "H264", "H265", "HEVC", "AVC", "AV1", "XVID", "DIVX", "10BIT", "8BIT", "AAC",
    "AC3", "EAC3", "DDP", "DD", "DTS", "TRUEHD", "ATMOS", "FLAC", "OPUS", "MP3", "WEB", "WEBDL",
    "WEBRIP", "BLURAY", "BDRIP", "BRRIP", "REMUX", "HDTV", "DVDRIP", "CAM", "TS", "MULTI", "DUAL",
    "AUDIO", "DUB", "SUB", "SUBS", "ENG", "TUR", "CZE", "POL", "RUS", "FRE", "GER", "2160P",
    "1080P", "720P", "480P", "576P", "4K", "GB", "MB", "TB", "KB", "MKV", "MP4", "AVI", "AMZN",
    "NF", "NETFLIX", "ATVP", "DSNP", "HMAX", "HULU", "PMTP", "EXT", "EZTV", "1337X", "PROPER",
    "REPACK", "EXTENDED", "UNRATED", "IMAX", "DC", "INTERNAL", "READNFO", "COMPLETE",
];

const SAFE_SINGLE_ENCLOSED_FOREIGN_ISO: &[&str] = &[
    "CZ", "CS", "SK", "PL", "RU", "UA", "FR", "ES", "IT", "DE", "PT", "BR", "HU", "RO", "BG",
    "NL", "AR", "FA", "JP", "KR", "CN", "GR", "VI", "TH", "HR", "SR", "SL", "LT", "LV", "EE",
];

fn is_foreign_iso(code: &str) -> bool {
    FOREIGN_ISO_CODES.contains(&code)
}

fn is_safe_single_enclosed_foreign_iso(code: &str) -> bool {
    if SAFE_SINGLE_ENCLOSED_FOREIGN_ISO.contains(&code) {
        return true;
    }
    if code.len() == 3 {
        let mapped = country_to_lang(code);
        return mapped != code && mapped != "EN" && mapped != "TR" && is_foreign_iso(mapped);
    }
    false
}

fn is_non_group_token(token: &str) -> bool {
    let up = token.to_ascii_uppercase();
    NON_RELEASE_GROUP_TOKENS.contains(&up.as_str())
}

fn country_to_lang(code: &str) -> &str {
    match code {
        "GB" | "US" | "AU" | "CA" | "NZ" | "IE" | "ENG" => "EN",
        "TR" | "TUR" => "TR",
        "CS" | "CZE" | "CES" => "CZ",
        "SLO" | "SLK" => "SK",
        "RUS" => "RU",
        "UKR" => "UA",
        "FRE" | "FRA" => "FR",
        "MX" | "ESP" | "SPA" | "LAT" => "ES",
        "ITA" => "IT",
        "AT" | "GER" | "DEU" => "DE",
        "POL" => "PL",
        "HUN" => "HU",
        "BR" | "POR" => "PT",
        "IN" | "HIN" => "HI",
        "NLD" | "DUT" => "NL",
        "RUM" | "RON" => "RO",
        "BUL" => "BG",
        "SE" | "SWE" => "SV",
        "NOR" => "NO",
        "DK" | "DAN" => "DA",
        "FIN" => "FI",
        "GR" | "GRE" | "ELL" => "EL",
        "CN" | "TW" | "CHI" | "ZHO" => "ZH",
        "JP" | "JPN" => "JA",
        "KR" | "KOR" => "KO",
        "VN" | "VIE" => "VI",
        "THA" => "TH",
        "IND" => "ID",
        "HRV" => "HR",
        "RS" | "SRP" => "SR",
        "SI" | "SLV" => "SL",
        "IL" | "HEB" => "HE",
        "IR" | "PER" | "FAS" => "FA",
        "SA" | "AE" | "EG" | "ARA" => "AR",
        other => other,
    }
}

struct CompiledRegexes {
    url: Regex,
    file_size: Regex,
    seeder_emoji: Regex,
    seeder_pre: Regex,
    seeder_post: Regex,
    se_tag: Regex,
    se_range_tag: Regex,
    standalone_season: Regex,
    multi_season_range: Regex,
    season_pack: Regex,
    magnet_btih: Regex,
    x_tag: Regex,
    file_ext_group: Regex,
    dash_group: Regex,
    bracket_group: Regex,
    paren_group: Regex,
    trailing_meta: Regex,
    trailing_size: Regex,
    media_ext_end: Regex,
    media_ext_line: Regex,
    debrid: Regex,
    debrid_text_indicator: Regex,
    debrid_url_indicator: Regex,
    debrid_addon_code: Regex,
    service: Regex,
    slash_paren: Regex,
    slash_bracket: Regex,
    slash_line: Regex,
    multi_lang: Regex,
    tr_kw: Regex,
    named_foreign: Vec<(&'static str, Regex)>,
    video_signals: Regex,
    res_4k: Regex,
    res_1080: Regex,
    res_720: Regex,
    res_480: Regex,
    dv: Regex,
    dv_p5: Regex,
    hdr10_plus: Regex,
    hdr: Regex,
    ten_bit: Regex,
    codec_av1: Regex,
    codec_hevc: Regex,
    codec_x264: Regex,
    codec_xvid: Regex,
    audio_atmos: Regex,
    audio_truehd: Regex,
    audio_dts_hd: Regex,
    audio_ddp: Regex,
    audio_surround: Regex,
    audio_eac3: Regex,
    audio_dts: Regex,
    junk_kw: Regex,
    junk_delim: Regex,
    remux: Regex,
    bluray: Regex,
    webdl: Regex,
    web_hint: Regex,
    webrip: Regex,
    hdtv: Regex,
    cached_kw: Regex,
}

fn regexes() -> &'static CompiledRegexes {
    static RE: OnceLock<CompiledRegexes> = OnceLock::new();
    RE.get_or_init(|| CompiledRegexes {
        url: Regex::new(r"(?i)https?://\S+").unwrap(),
        file_size: Regex::new(r"(?i)(\d+(?:[.,]\d+)?)\s*(TB|TiB|GB|GiB|MB|MiB)\b").unwrap(),
        seeder_emoji: Regex::new(r"(?:👤|👥|🌱|🧑|🤝|⚡?\s*S:)\s*(\d[\d.,]*)\s*([kK])?").unwrap(),
        seeder_pre: Regex::new(r"(?i)(?:\b(?:seeders?|seeds?)\s*[:=]?\s*|\bS\s*[:=]\s*)(\d[\d.,]*)\s*([kK])?").unwrap(),
        seeder_post: Regex::new(r"(?i)\b(\d[\d.,]*)\s*([kK])?\s*(?:seeders?|seeds?)\b").unwrap(),
        se_tag: Regex::new(r"(?i)\bS(\d{1,2})\s*E(\d{1,3})\b").unwrap(),
        se_range_tag: Regex::new(r"(?i)\bS(\d{1,2})\s*E(\d{1,3})\s*[-–~]\s*E?(\d{1,3})\b").unwrap(),
        standalone_season: Regex::new(r"(?i)(?:\bS(\d{1,2})\b|\bSeason[\s._-]+(\d{1,2})\b)").unwrap(),
        multi_season_range: Regex::new(
            r"(?i)(?:\bS\d{1,2}\s*(?:[-–~]|to)\s*S?\d{1,2}\b|\bSeasons?[\s._-]+\d{1,2}\s*(?:[-–~]|to)\s*\d{1,2}\b)",
        )
        .unwrap(),
        season_pack: Regex::new(
            r"(?i)(?:\bS\d{1,2}\s*(?:[-–~]|to)\s*S?\d{1,2}\b|\bS\d{1,2}\s*E\d{1,3}\s*[-–~]\s*E?\d{1,3}\b|\bE\d{1,3}\s*[-–~]\s*E?\d{1,3}\b|(?:^|[\s._\(\[])\d{2,3}\s*[-–~]\s*\d{2,3}(?:[\s._\)\]]|$)|\b(?:batch|all[\s._-]+seasons?|complete[\s._-]+(?:series|season)|seasons?[\s._-]+\d{1,2}[\s._-]+complete|s\d{1,2}[\s._-]+complete|seasons?[\s._-]+\d{1,2}\s*(?:[-–~]|to)\s*\d{1,2}|season[\s._-]+pack|full[\s._-]+season)\b)",
        )
        .unwrap(),
        magnet_btih: Regex::new(r"(?i)xt=urn:btih:([0-9a-f]{40}|[a-z2-7]{32})(?:[&#\s]|$)").unwrap(),
        x_tag: Regex::new(r"\b(\d{1,2})x(\d{2,3})\b").unwrap(),
        file_ext_group: Regex::new(r"(?i)[-–—]([A-Za-z0-9][A-Za-z0-9._]{1,20})(?:\s*\[[^\]]*\])?\.(?:mkv|mp4|avi|m4v|mov|webm|ts)\b").unwrap(),
        dash_group: Regex::new(r"[-–—]([A-Za-z0-9][A-Za-z0-9._]{1,20})(?:\s*\[[^\]]*\])?\s*$").unwrap(),
        bracket_group: Regex::new(r"\[([A-Za-z0-9][A-Za-z0-9._-]{1,18})\]").unwrap(),
        paren_group: Regex::new(r"\(([^()]{8,})\)").unwrap(),
        trailing_meta: Regex::new(r"\s*(?:👤|👥|💾|⚙️|⚙|⚡).*$").unwrap(),
        trailing_size: Regex::new(r"(?i)\s*(?:[—–|•·]\s*)?\d+(?:[.,]\d+)?\s*(?:TB|TiB|GB|GiB|MB|MiB)\b.*$").unwrap(),
        media_ext_end: Regex::new(r"(?i)\.(?:mkv|mp4|avi|m4v|mov|webm|ts)\s*$").unwrap(),
        media_ext_line: Regex::new(r"(?im)\.(?:mkv|mp4|avi|m4v|mov|webm|ts)\s*$").unwrap(),
        debrid: Regex::new(r"(?i)\[(RD|AD|TB|PM|DL|ED|OC|PK|DB)\+\]|\b(RD|AD|TB|PM|DL|ED|OC)\+").unwrap(),
        debrid_text_indicator: Regex::new(
            r"(?i)(?:\[(?:rd|ad|pm|tb|ed|dl|oc|pk|db)\s*(?:\+|⚡|⏳|⬇|✓|✔|✅)[^\]]*\]|\[(?:rd|ad)\]|\[(?:rd|ad|pm|tb|ed|dl|oc)\s+download\]|\b(?:rd|ad|tb|pm|ed|dl|oc|pk)\+|\b(?:torrentio|comet|mediafusion|jackettio|knightcrawler|annatar|stremthru|aiostreams|orion)\s*(?:[|\-/]\s*)?(?:rd|ad|tb|pm|ed|dl|oc)\b|(?:⚡|⏳)\s*(?:rd|ad|tb|pm|ed|dl|oc)\b|\b(?:rd|ad|tb|pm|ed|dl|oc)\s*(?:⚡|⏳)|\b(?:real[\s-]?debrid|all[\s-]?debrid|premiumize|torbox|debrid[\s-]?link|easy[\s-]?debrid|offcloud|debridio|debrid)\b)",
        )
        .unwrap(),
        debrid_url_indicator: Regex::new(
            r"(?i)(?:/resolve/(?:realdebrid|alldebrid|torbox|premiumize|debridlink|easydebrid|offcloud|pikpak)\b|(?:realdebrid|alldebrid|premiumize|torbox|debridlink|easydebrid|offcloud|pikpak|debrid)(?:=|%3d)|\b(?:real-?debrid|all-?debrid|premiumize|torbox|debrid-?link|easy-?debrid|offcloud|debridio|rdeb\.io|debrid)\b)",
        )
        .unwrap(),
        debrid_addon_code: Regex::new(
            r"(?i)(?:[\s|\-/(\[](?:rd|ad|tb|pm|ed|dl|oc)\+?[\)\]]?\s*$|\((?:rd|ad|tb|pm|ed|dl|oc)\+?\)|\[(?:rd|ad|tb|pm|ed|dl|oc)\+?\])",
        )
        .unwrap(),
        service: Regex::new(r"(?i)\b(AMZN|NF|NETFLIX|ATVP|DSNP|HMAX|PMTP|HULU|PCOK)\b").unwrap(),
        slash_paren: Regex::new(r"\(([A-Z]{2,3}(?:\s*[/|+]\s*[A-Z]{2,3})*)\)").unwrap(),
        slash_bracket: Regex::new(r"\[([A-Z]{2,3}(?:\s*[/|+]\s*[A-Z]{2,3})*)\]").unwrap(),
        slash_line: Regex::new(r"(?m)^\s*(?:Multi\s*Audio\s*/\s*)?([A-Z]{2}(?:\s*/\s*[A-Z]{2})*)\s*$").unwrap(),
        multi_lang: Regex::new(r"(?i)\b(multi[\s.-]?audio|multi[\s.-]?lang|multi|dual[\s.-]?audio|dual)\b").unwrap(),
        tr_kw: Regex::new(r"(?i)\b(turkish|türkçe|turkce|tr[\s.-]?dub(laj)?|tr[\s.-]?alt(yaz[ıi])?|tur[\s.-]?dub)\b").unwrap(),
        named_foreign: vec![
            ("CZ", Regex::new(r"(?i)\b(czech|česk[ýáé]|cz[\s.-]?dub|czdub)\b").unwrap()),
            ("SK", Regex::new(r"(?i)\b(slovak|sk[\s.-]?dub|skdub)\b").unwrap()),
            ("PL", Regex::new(r"(?i)\b(polish|polski|lektor|pl[\s.-]?dub|dubbing\s*pl)\b").unwrap()),
            ("RU", Regex::new(r"(?i)\b(russian|rus[\s.-]?dub|rusdub|lostfilm|hdrezka|kubik|newstudio|baibako|alexfilm|jaskier|megapeer|rutor|nnmclub|kinozal|redheadsound|coldfilm|kerob)\b").unwrap()),
            ("UA", Regex::new(r"(?i)\b(ukrainian|ukr[\s.-]?dub)\b").unwrap()),
            ("FR", Regex::new(r"(?i)\b(french|truefrench|subfrench|vff|vfq|vf2|vfi|vostfr|fr[\s.-]?dub)\b").unwrap()),
            ("ES", Regex::new(r"(?i)\b(spanish|castellano|latino|español|esp[\s.-]?lat)\b").unwrap()),
            ("IT", Regex::new(r"(?i)\b(italian|italiano|ita[\s.-]?dub|sub[\s.-]?ita)\b").unwrap()),
            ("DE", Regex::new(r"(?i)\b(german|deutsch|ger[\s.-]?dub)\b").unwrap()),
            ("PT", Regex::new(r"(?i)\b(portuguese|português|dublado|pt[\s.-]?br)\b").unwrap()),
            ("HI", Regex::new(r"(?i)\b(hindi|tamil|telugu|malayalam|kannada|punjabi|bengali|hin[\s.-]?dub)\b").unwrap()),
            ("HU", Regex::new(r"(?i)\b(hungarian|magyar|hun[\s.-]?dub)\b").unwrap()),
            ("RO", Regex::new(r"(?i)\b(romanian|ro[\s.-]?dub)\b").unwrap()),
            ("AR", Regex::new(r"(?i)\b(arabic|arab[\s.-]?dub)\b").unwrap()),
            ("NL", Regex::new(r"(?i)\b(dutch|flemish|nl[\s.-]?dub)\b").unwrap()),
        ],
        video_signals: Regex::new(r"(?i)\b(2160p|1080p|720p|480p|4k|uhd|remux|bluray|web-?dl|webrip|hevc|x265|x264)\b").unwrap(),
        res_4k: Regex::new(r"(?i)\b(2160p|4k|uhd|3840x2160)\b").unwrap(),
        res_1080: Regex::new(r"(?i)\b(1080p|1080i|fhd|full\s*hd|1920x1080)\b").unwrap(),
        res_720: Regex::new(r"(?i)\b(720p|1280x720)\b").unwrap(),
        res_480: Regex::new(r"(?i)\b(480p|576p|360p|dvdrip)\b").unwrap(),
        dv: Regex::new(r"(?i)\b(dolby\s*vision|dovi|dv)\b").unwrap(),
        dv_p5: Regex::new(r"(?i)\b(?:dv[\s._-]?p5|dovi[\s._-]?p5|profile[\s._-]?5)\b").unwrap(),
        hdr10_plus: Regex::new(r"(?i)\bhdr10\+").unwrap(),
        hdr: Regex::new(r"(?i)\b(hdr10|hdr|hlg)\b").unwrap(),
        ten_bit: Regex::new(r"(?i)\b(10[\s.-]?bit|hi10p?)\b").unwrap(),
        codec_av1: Regex::new(r"(?i)\bav1\b").unwrap(),
        codec_hevc: Regex::new(r"(?i)\b(hevc|x265|h\.?265)\b").unwrap(),
        codec_x264: Regex::new(r"(?i)\b(x264|h\.?264|avc)\b").unwrap(),
        codec_xvid: Regex::new(r"(?i)\b(xvid|divx)\b").unwrap(),
        audio_atmos: Regex::new(r"(?i)\b(atmos|ddpa)\b").unwrap(),
        audio_truehd: Regex::new(r"(?i)\b(true-?hd)\b").unwrap(),
        audio_dts_hd: Regex::new(r"(?i)\b(dts[\s.-]?hd(?:\s*ma)?|dts[\s.-]?x)\b").unwrap(),
        audio_ddp: Regex::new(r"(?i)\b(ddp[\s.-]?[57]\.1|ddp|dd\+|e-?ac-?3)\b").unwrap(),
        audio_surround: Regex::new(r"(?i)\b(dts|ac-?3|dd\s*5\.1|5\.1|7\.1)\b").unwrap(),
        audio_eac3: Regex::new(r"(?i)\be-?ac-?3\b").unwrap(),
        audio_dts: Regex::new(r"(?i)\bdts\b").unwrap(),
        junk_kw: Regex::new(r"(?i)\b(hd-?cam|cam-?rip|cam-?ts|cam|hd-?ts|hd-?tc|ts-?rip|tsrip|web-?ts|web-?cam|telesync|telecine|dvdscr|screener|hqcam|predvd|pdvd|workprint|hc[\s.-]?hdrip|hc-?sub|hardsub|korsub|r[56]|1xbet|slotlights|clean[\s._-]?audio)\b").unwrap(),
        junk_delim: Regex::new(r"(?:^|[\s.\-_(\[])(TS|TC|SCR)(?:[\s.\-_)\]]|$)").unwrap(),
        remux: Regex::new(r"(?i)\b(bd)?remux\b").unwrap(),
        bluray: Regex::new(r"(?i)\b(blu-?ray|bdrip|brrip|uhd[\s.-]?bd)\b").unwrap(),
        webdl: Regex::new(r"(?i)\b(web-?dl|webdl)\b").unwrap(),
        web_hint: Regex::new(r"(?i)\bweb[\s.-]+(h\.?26[45]|x26[45]|hevc|av1|ddp|eac3|aac|1080p|2160p|720p)").unwrap(),
        webrip: Regex::new(r"(?i)\bweb-?rip\b").unwrap(),
        hdtv: Regex::new(r"(?i)\b(hdtv|pdtv|tvrip)\b").unwrap(),
        cached_kw: Regex::new(r"(?i)\b(cached|instant|direct\s*stream)\b").unwrap(),
    })
}

// ============================================================================
// PURE PARSERS
// ============================================================================

fn extract_regional_flags(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut codes = Vec::new();
    let mut i = 0;
    while i + 1 < chars.len() {
        let cp1 = chars[i] as u32;
        let cp2 = chars[i + 1] as u32;
        if (0x1F1E6..=0x1F1FF).contains(&cp1) && (0x1F1E6..=0x1F1FF).contains(&cp2) {
            let c1 = (b'A' + (cp1 - 0x1F1E6) as u8) as char;
            let c2 = (b'A' + (cp2 - 0x1F1E6) as u8) as char;
            codes.push(format!("{c1}{c2}"));
            i += 2;
        } else {
            i += 1;
        }
    }
    codes
}

fn format_size_label(size_mb: f64) -> String {
    if size_mb >= 1024.0 {
        let gb = size_mb / 1024.0;
        if gb >= 10.0 {
            format!("{gb:.1} GB")
        } else {
            let s = format!("{gb:.2}");
            let trimmed = s.trim_end_matches('0').trim_end_matches('.');
            format!("{trimmed} GB")
        }
    } else {
        format!("{} MB", size_mb.round() as u64)
    }
}

pub fn parse_file_size_mb(text: &str) -> (Option<f64>, Option<String>) {
    let Some(caps) = regexes().file_size.captures(text) else {
        return (None, None);
    };
    let num_str = caps[1].replace(',', ".");
    let Ok(num) = num_str.parse::<f64>() else {
        return (None, None);
    };
    if !num.is_finite() || num <= 0.0 {
        return (None, None);
    }
    let unit = caps[2].to_ascii_uppercase();
    let raw_mb = if unit.starts_with('T') {
        num * 1024.0 * 1024.0
    } else if unit.starts_with('G') {
        num * 1024.0
    } else {
        num
    };
    let size_mb = (raw_mb * 10.0).round() / 10.0;
    let label = format_size_label(size_mb);
    (Some(size_mb), Some(label))
}

fn parse_count_token(num_str: &str, has_k: bool) -> Option<u32> {
    let trimmed = num_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    if has_k {
        let f = trimmed.replace(',', ".").parse::<f64>().ok()?;
        if f.is_finite() && f >= 0.0 {
            return Some((f * 1000.0).round() as u32);
        }
        return None;
    }
    // Strip thousands separators when formatted like "1,258" or "1.258"
    let cleaned = if (trimmed.contains(',') || trimmed.contains('.'))
        && trimmed
            .rsplit(|c| c == ',' || c == '.')
            .next()
            .map(|tail| tail.len() == 3 && tail.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false)
    {
        trimmed.replace([',', '.'], "")
    } else {
        trimmed.to_string()
    };
    cleaned.parse::<u32>().ok()
}

pub fn parse_seeders(text: &str) -> Option<u32> {
    let re = regexes();
    for caps in re.seeder_emoji.captures_iter(text) {
        let full = caps.get(0)?;
        let tail = text[full.end()..].trim_start();
        let tail_up: String = tail.chars().take(4).collect::<String>().to_ascii_uppercase();
        if tail_up.starts_with("GB")
            || tail_up.starts_with("MB")
            || tail_up.starts_with("TB")
            || tail_up.starts_with("GIB")
            || tail_up.starts_with("MIB")
            || (tail_up.starts_with('P')
                && !tail_up
                    .chars()
                    .nth(1)
                    .map(|c| c.is_ascii_alphanumeric())
                    .unwrap_or(false))
        {
            continue;
        }
        if let Some(cnt) = parse_count_token(&caps[1], caps.get(2).is_some()) {
            return Some(cnt);
        }
    }

    if let Some(caps) = re.seeder_pre.captures(text) {
        if let Some(cnt) = parse_count_token(&caps[1], caps.get(2).is_some()) {
            return Some(cnt);
        }
    }

    if let Some(caps) = re.seeder_post.captures(text) {
        if let Some(cnt) = parse_count_token(&caps[1], caps.get(2).is_some()) {
            return Some(cnt);
        }
    }

    None
}

fn is_pure_lang_line(line: &str) -> bool {
    let trimmed = line.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("multi audio /") || lower.starts_with("dual audio /") {
        return true;
    }
    let parts: Vec<&str> = trimmed.split('/').map(|p| p.trim()).collect();
    !parts.is_empty()
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_alphabetic()))
}

fn extract_release_lines(raw_text: &str) -> (Vec<&str>, Vec<&str>) {
    let mut media_file_lines = Vec::new();
    let mut title_lines = Vec::new();

    for line in raw_text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if line.starts_with('👤')
            || line.starts_with('👥')
            || line.starts_with('💾')
            || line.starts_with('⚙')
            || line.starts_with('🔗')
            || line.starts_with('🌐')
            || line.starts_with('🔥')
            || line.starts_with('⚡')
        {
            continue;
        }
        if is_pure_lang_line(line) {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            continue;
        }
        let has_flag = !extract_regional_flags(line).is_empty();
        if has_flag
            && line.len() < 60
            && !lower.contains(".mkv")
            && !lower.contains(".mp4")
            && !lower.contains(".avi")
        {
            continue;
        }
        if line.len() < 36
            && [
                "torrentio",
                "mediafusion",
                "comet",
                "knightcrawler",
                "annatar",
                "jackettio",
                "stremthru",
                "orion",
                "tpb+",
                "peario",
            ]
            .iter()
            .any(|p| lower.starts_with(p))
        {
            continue;
        }

        if regexes().media_ext_end.is_match(line) {
            media_file_lines.push(line);
        } else {
            title_lines.push(line);
        }
    }

    (media_file_lines, title_lines)
}

fn is_valid_release_group(cand: &str) -> bool {
    let clean = cand.trim().trim_end_matches('.');
    if clean.len() < 2 || clean.len() > 22 {
        return false;
    }
    if clean.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if !clean.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    !is_non_group_token(clean)
}

pub fn extract_release_group(raw_text: &str) -> Option<String> {
    let re = regexes();
    let (media_lines, title_lines) = extract_release_lines(raw_text);
    let ordered = media_lines.into_iter().chain(title_lines);

    for line in ordered {
        if let Some(caps) = re.file_ext_group.captures(line) {
            let tok = caps[1].trim_end_matches('.');
            if is_valid_release_group(tok) {
                return Some(tok.to_string());
            }
        }

        let s1 = re.trailing_meta.replace(line, "");
        let s2 = re.trailing_size.replace(&s1, "");
        let stripped = re.media_ext_end.replace(&s2, "").trim().to_string();

        if let Some(caps) = re.dash_group.captures(&stripped) {
            let tok = caps[1].trim_end_matches('.');
            if is_valid_release_group(tok) {
                return Some(tok.to_string());
            }
        }

        let brackets: Vec<&str> = re
            .bracket_group
            .captures_iter(&stripped)
            .filter_map(|c| c.get(1).map(|m| m.as_str()))
            .collect();
        for tok in brackets.into_iter().rev() {
            if is_valid_release_group(tok) {
                return Some(tok.to_string());
            }
        }

        let parens: Vec<&str> = re
            .paren_group
            .captures_iter(&stripped)
            .filter_map(|c| c.get(1).map(|m| m.as_str()))
            .collect();
        for inner in parens.into_iter().rev() {
            let il = inner.to_ascii_lowercase();
            if il.contains("2160p")
                || il.contains("1080p")
                || il.contains("720p")
                || il.contains("web-dl")
                || il.contains("bluray")
                || il.contains("hevc")
                || il.contains("x265")
                || il.contains("x264")
            {
                if let Some(last_word) = inner.split(|c: char| c.is_whitespace() || c == ',').last() {
                    if is_valid_release_group(last_word) {
                        return Some(last_word.to_string());
                    }
                }
            }
        }
    }

    None
}

struct LangDetection {
    has_tr: bool,
    has_en: bool,
    is_multi: bool,
    foreign_langs: Vec<String>,
    is_foreign_only: bool,
    is_foreign_primary: bool,
}

fn is_token_left_delim(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b'\r' | b'.' | b'-' | b'_' | b'(' | b'[' | b'/' | b'|' | b':' | b','
    )
}

fn is_token_right_delim(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b'\r' | b'.' | b'-' | b'_' | b')' | b']' | b'/' | b'|' | b':' | b','
    )
}

fn contains_delimited_upper_token(text: &str, targets: &[&str]) -> bool {
    let bytes = text.as_bytes();
    for tok in targets {
        let tb = tok.as_bytes();
        let mut start = 0;
        while let Some(pos) = text[start..].find(tok) {
            let abs = start + pos;
            let end = abs + tb.len();
            let left_ok = abs == 0 || is_token_left_delim(bytes[abs - 1]);
            let right_ok = end == bytes.len() || is_token_right_delim(bytes[end]);
            if left_ok && right_ok {
                return true;
            }
            start = abs + 1;
        }
    }
    false
}

fn contains_delimited_ci_token(text_lower: &str, targets_lower: &[&str]) -> bool {
    let bytes = text_lower.as_bytes();
    for tok in targets_lower {
        let tb = tok.as_bytes();
        let mut start = 0;
        while let Some(pos) = text_lower[start..].find(tok) {
            let abs = start + pos;
            let end = abs + tb.len();
            let left_ok = abs == 0 || is_token_left_delim(bytes[abs - 1]);
            let right_ok = end == bytes.len() || is_token_right_delim(bytes[end]);
            if left_ok && right_ok {
                return true;
            }
            start = abs + 1;
        }
    }
    false
}

const DELIMITED_FOREIGN_UPPER_TAGS: &[(&str, &str)] = &[
    // Safe uppercase 2-letter foreign ISO codes (excludes IT, PT, UK, IN, AT, NO, HI, BE, HE, LA, etc.)
    ("CZ", "CZ"),
    ("RU", "RU"),
    ("FR", "FR"),
    ("DE", "DE"),
    ("ES", "ES"),
    ("PL", "PL"),
    ("HU", "HU"),
    ("UA", "UA"),
    ("SK", "SK"),
    // Explicit 3-letter foreign ISO & dub tags
    ("CZE", "CZ"),
    ("RUS", "RU"),
    ("FRE", "FR"),
    ("FRA", "FR"),
    ("GER", "DE"),
    ("DEU", "DE"),
    ("ITA", "IT"),
    ("ESP", "ES"),
    ("SPA", "ES"),
    ("POL", "PL"),
    ("HUN", "HU"),
    ("UKR", "UA"),
    ("LAT", "ES"),
    ("POR", "PT"),
    ("JPN", "JA"),
    ("KOR", "KO"),
    ("HIN", "HI"),
    ("ARA", "AR"),
    ("VFF", "FR"),
    ("VFQ", "FR"),
    ("VF2", "FR"),
    ("VFI", "FR"),
    ("VOSTFR", "FR"),
    ("SUBFRENCH", "FR"),
    ("MVO", "RU"),
    ("DVO", "RU"),
    ("AVO", "RU"),
];

const DELIMITED_FOREIGN_CI_TAGS: &[(&str, &[&str])] = &[
    ("CZ", &["cze", "czdub"]),
    (
        "RU",
        &[
            "rus",
            "mvo",
            "dvo",
            "avo",
            "megapeer",
            "rutor",
            "nnmclub",
            "kinozal",
            "redheadsound",
            "coldfilm",
            "kerob",
        ],
    ),
    (
        "FR",
        &["fre", "vff", "vfq", "vf2", "vfi", "vostfr", "subfrench", "truefrench"],
    ),
    ("DE", &["deu"]),
    ("IT", &["ita"]),
    ("UA", &["ukr"]),
    ("JA", &["jpn"]),
    ("KO", &["kor"]),
];

fn detect_languages(raw_text: &str) -> LangDetection {
    let re = regexes();
    let flag_codes = extract_regional_flags(raw_text);

    // Strip URLs, file sizes ("1.66 GB", "248 MB"), and media extensions (".ts", ".mkv")
    // so CDN TLDs, "GB", or ".ts" NEVER false-trigger language detection!
    let lang_no_url = re.url.replace_all(raw_text, " ");
    let lang_no_ext = re.media_ext_line.replace_all(&lang_no_url, "");
    let lang_src = re.file_size.replace_all(&lang_no_ext, " ").into_owned();
    let lang_lower = lang_src.to_ascii_lowercase();

    let mut has_tr = false;
    let mut has_en = false;
    let is_multi = re.multi_lang.is_match(&lang_src);

    let mut foreign_order: Vec<String> = Vec::new();
    let mut foreign_seen: HashSet<String> = HashSet::new();

    fn record_code(
        raw_code: &str,
        has_tr: &mut bool,
        has_en: &mut bool,
        foreign_seen: &mut HashSet<String>,
        foreign_order: &mut Vec<String>,
    ) {
        let up = raw_code.trim().to_ascii_uppercase();
        let mapped = country_to_lang(&up);
        if mapped == "TR" {
            *has_tr = true;
        } else if mapped == "EN" {
            *has_en = true;
        } else if is_foreign_iso(&up) || is_foreign_iso(mapped) {
            let m_str = mapped.to_string();
            if foreign_seen.insert(m_str.clone()) {
                foreign_order.push(m_str);
            }
        }
    }

    for code in &flag_codes {
        record_code(code, &mut has_tr, &mut has_en, &mut foreign_seen, &mut foreign_order);
    }

    if re.tr_kw.is_match(&lang_src) || contains_delimited_upper_token(&lang_src, &["TR", "TUR"]) {
        has_tr = true;
    }

    if lang_lower.contains("english") || contains_delimited_upper_token(&lang_src, &["ENG", "EN"]) {
        has_en = true;
    }

    let mut first_pair_foreign_before_en = false;
    for pattern in [&re.slash_paren, &re.slash_bracket, &re.slash_line] {
        for caps in pattern.captures_iter(&lang_src) {
            let group = &caps[1];
            let tokens: Vec<String> = group
                .split(|c| c == '/' || c == '|' || c == '+')
                .map(|s| s.trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .collect();
            let is_single = tokens.len() == 1;
            let valid: Vec<String> = tokens
                .into_iter()
                .filter(|t| {
                    if matches!(t.as_str(), "EN" | "ENG" | "GB" | "US" | "TR" | "TUR") {
                        return true;
                    }
                    if is_single {
                        is_safe_single_enclosed_foreign_iso(t)
                    } else {
                        let mapped = country_to_lang(t);
                        is_foreign_iso(t) || is_foreign_iso(mapped)
                    }
                })
                .collect();
            if valid.is_empty() {
                continue;
            }
            let mapped: Vec<String> = valid
                .iter()
                .map(|t| country_to_lang(t).to_string())
                .collect();

            if mapped.len() >= 2
                && mapped[0] != "EN"
                && mapped[0] != "TR"
                && is_foreign_iso(&mapped[0])
            {
                first_pair_foreign_before_en = true;
            }
            for tok in &mapped {
                record_code(tok, &mut has_tr, &mut has_en, &mut foreign_seen, &mut foreign_order);
            }
        }
    }

    let mut has_explicit_foreign_dub_tag = false;
    for (code, pat) in &re.named_foreign {
        if pat.is_match(&lang_src) {
            let c = (*code).to_string();
            if foreign_seen.insert(c.clone()) {
                foreign_order.push(c);
            }
            has_explicit_foreign_dub_tag = true;
        }
    }

    for &(tok, lang_code) in DELIMITED_FOREIGN_UPPER_TAGS {
        if contains_delimited_upper_token(&lang_src, &[tok]) {
            let c = lang_code.to_string();
            if foreign_seen.insert(c.clone()) {
                foreign_order.push(c);
            }
            has_explicit_foreign_dub_tag = true;
        }
    }

    for &(lang_code, toks) in DELIMITED_FOREIGN_CI_TAGS {
        if contains_delimited_ci_token(&lang_lower, toks) {
            let c = lang_code.to_string();
            if foreign_seen.insert(c.clone()) {
                foreign_order.push(c);
            }
            has_explicit_foreign_dub_tag = true;
        }
    }

    let (media_lines, title_lines) = extract_release_lines(raw_text);
    let mut title_text = String::new();
    for l in media_lines.iter().chain(title_lines.iter()) {
        title_text.push_str(l);
        title_text.push(' ');
    }

    let mut has_localized_foreign_title = false;
    if title_text.chars().any(|c| ('\u{0400}'..='\u{04FF}').contains(&c)) {
        if foreign_seen.insert("RU".to_string()) {
            foreign_order.push("RU".to_string());
        }
        has_localized_foreign_title = true;
    }
    if title_text.chars().any(|c| ('\u{0900}'..='\u{097F}').contains(&c)) {
        if foreign_seen.insert("HI".to_string()) {
            foreign_order.push("HI".to_string());
        }
        has_localized_foreign_title = true;
    }
    if title_text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) {
        if foreign_seen.insert("AR".to_string()) {
            foreign_order.push("AR".to_string());
        }
        has_localized_foreign_title = true;
    }
    // Slavic / Czech / Polish / Hungarian diacritics (never English or Turkish!)
    const SLAVIC_CHARS: &str = "ěščřžýůňťďłźżćńąęőűĚŠČŘŽÝŮŇŤĎŁŹŻĆŃĄĘŐŰ";
    if title_text.chars().any(|c| SLAVIC_CHARS.contains(c)) {
        has_localized_foreign_title = true;
        if foreign_order.is_empty() {
            foreign_seen.insert("CZ".to_string());
            foreign_order.push("CZ".to_string());
        }
    }

    let title_lower = title_text.to_lowercase();
    if title_lower.contains("série")
        || title_lower.contains("saison ")
        || title_lower.contains("temporada ")
        || title_lower.contains("stagione ")
        || title_lower.contains("staffel ")
        || title_lower.contains("odcinek")
        || title_lower.contains("epizoda")
        || title_lower.contains("čekání")
        || title_lower.contains("král")
    {
        has_localized_foreign_title = true;
    }

    if !is_multi
        && !foreign_order.is_empty()
        && !has_tr
        && title_lines
            .first()
            .map(|first| first.contains(" / "))
            .unwrap_or(false)
    {
        has_localized_foreign_title = true;
    }

    let multi_confirmed_en_or_tr = is_multi && (has_en || has_tr);
    let is_foreign_only = !foreign_order.is_empty() && !has_en && !has_tr && !is_multi;
    let is_foreign_primary = is_foreign_only
        || (!foreign_order.is_empty()
            && !has_tr
            && (!has_en
                || has_localized_foreign_title
                || first_pair_foreign_before_en
                || (has_explicit_foreign_dub_tag && !multi_confirmed_en_or_tr)));

    LangDetection {
        has_tr,
        has_en,
        is_multi,
        foreign_langs: foreign_order,
        is_foreign_only,
        is_foreign_primary,
    }
}

const NON_MEDIA_NOTICE_PATTERNS: &[&str] = &[
    "please reinstall",
    "invalid user api key",
    "deprecated",
    "error!",
    "reinstall",
    "upgrade",
    "configure",
    "expired",
    "api key",
    "subscription required",
    "not configured",
    "unauthorized",
    "forbidden",
    "rate limit",
    "login required",
    "debrid required",
    "invalid token",
    "uncached",
];

const NON_MEDIA_NOTICE_HOSTS: &[&str] = &[
    "github.com",
    "raw.githubusercontent.com",
    "reddit.com",
    "discord.gg",
    "discord.com",
    "t.me",
    "twitter.com",
    "x.com",
    "youtube.com",
    "youtu.be",
    "t.co",
    "bit.ly",
    "stremio.com",
    "patreon.com",
];

const NON_MEDIA_ERROR_PATHS: &[&str] = &[
    "error.mp4",
    "invalid_key.mp4",
    "not_cached.mp4",
    "access_denied.mp4",
    "rate_limit.mp4",
];

const NON_MEDIA_PAGE_EXTENSIONS: &[&str] = &[".html", ".htm", ".php"];

const MEDIA_URL_EXTENSIONS: &[&str] = &[
    ".mkv", ".mp4", ".m3u8", ".mpd", ".webm", ".avi", ".mov", ".m4v", ".ts", ".flv",
];

fn has_http_stream_url(stream: &RawAddonStream) -> bool {
    stream.url.as_deref().map(str::trim).is_some_and(|u| {
        let lower = u.to_ascii_lowercase();
        lower.starts_with("http://") || lower.starts_with("https://")
    })
}

fn has_magnet_url(stream: &RawAddonStream) -> bool {
    stream.url.as_deref().map(str::trim).is_some_and(|u| {
        u.get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("magnet:"))
    })
}

fn extract_magnet_info_hash(stream: &RawAddonStream) -> Option<String> {
    let url = stream.url.as_deref()?.trim();
    if !url
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("magnet:"))
    {
        return None;
    }
    regexes()
        .magnet_btih
        .captures(url)
        .map(|c| c[1].to_ascii_lowercase())
}

fn effective_info_hash(stream: &RawAddonStream) -> Option<String> {
    if let Some(hash) = stream
        .info_hash
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
    {
        return Some(hash.to_ascii_lowercase());
    }
    extract_magnet_info_hash(stream)
}

fn has_info_hash(stream: &RawAddonStream) -> bool {
    effective_info_hash(stream).is_some()
}

fn has_playable_source(stream: &RawAddonStream) -> bool {
    has_http_stream_url(stream) || has_info_hash(stream) || has_magnet_url(stream)
}

/// Detects fake-HTTP error, deprecation, reinstall, API-key, or social/root-path notice
/// entries (such as unconfigured Shluflix/Orion notices) so they are isolated as external
/// and never pollute playable streams or win Direct HTTP scoring.
pub fn is_non_media_notice_stream(stream: &RawAddonStream, raw_text: &str) -> bool {
    if has_info_hash(stream) {
        return false;
    }

    if let Some(url_str) = stream.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if url_str.to_ascii_lowercase().starts_with("magnet:") {
            return false;
        }
        if let Ok(parsed) = Url::parse(url_str) {
            if matches!(parsed.scheme(), "http" | "https") {
                if let Some(host) = parsed.host_str() {
                    let host_low = host.to_ascii_lowercase();
                    if NON_MEDIA_NOTICE_HOSTS.iter().any(|blocked| {
                        host_low == *blocked
                            || (host_low.len() > blocked.len()
                                && host_low.ends_with(blocked)
                                && host_low.as_bytes()[host_low.len() - blocked.len() - 1] == b'.')
                    }) {
                        return true;
                    }
                }
                let path = parsed.path();
                let last_seg_low = path
                    .rsplit('/')
                    .next()
                    .map(str::to_ascii_lowercase)
                    .unwrap_or_default();
                if NON_MEDIA_ERROR_PATHS.iter().any(|p| last_seg_low == *p)
                    || NON_MEDIA_PAGE_EXTENSIONS
                        .iter()
                        .any(|ext| last_seg_low.ends_with(ext))
                {
                    return true;
                }
                let has_media_ext = MEDIA_URL_EXTENSIONS
                    .iter()
                    .any(|ext| last_seg_low.ends_with(ext));
                if (path.is_empty() || path == "/") && !has_media_ext && parsed.query().is_none() {
                    return true;
                }
            }
        }
    }

    let hay = format!(
        "{} {} {} {} {}",
        raw_text, stream.addon_name, stream.name, stream.title, stream.description
    )
    .to_ascii_lowercase();
    NON_MEDIA_NOTICE_PATTERNS
        .iter()
        .any(|pattern| hay.contains(pattern))
}

pub fn is_external_stream(stream: &RawAddonStream, raw_text: &str) -> bool {
    if is_non_media_notice_stream(stream, raw_text) {
        return true;
    }

    let header = format!("{} {} {}", stream.addon_name, stream.name, stream.description)
        .to_ascii_lowercase();

    if header.contains("peario")
        || header.contains("watch together")
        || header.contains("teleparty")
        || header.contains("rave.io")
        || header.contains("watch with your friends")
        || header.contains("peario.xyz")
        || header.contains("configure addon")
        || header.contains("install addon")
        || header.contains("open in browser")
        || header.contains("buy or rent")
    {
        return true;
    }

    let has_video_signals = regexes().video_signals.is_match(raw_text)
        || parse_seeders(raw_text).is_some()
        || parse_file_size_mb(raw_text).0.is_some()
        || regexes().debrid.is_match(raw_text)
        || raw_text.contains('⚡')
        || stream.info_hash.is_some();

    if stream.is_external_hint && !has_video_signals {
        return true;
    }

    if let Some(ref ext) = stream.external_url {
        if stream.url.is_none() && stream.info_hash.is_none() && !ext.trim().is_empty() {
            return true;
        }
    }

    false
}

/// Returns `true` when a stream belongs to a paid Debrid service (Real-Debrid, AllDebrid,
/// TorBox, Premiumize, Debrid-Link, EasyDebrid, Offcloud, etc.) rather than a free P2P torrent
/// or direct public HTTP stream.
pub fn is_debrid_stream(stream: &RawAddonStream, meta: &StreamMetadata) -> bool {
    if meta.debrid_provider.is_some() {
        return true;
    }

    let re = regexes();

    if !stream.addon_name.trim().is_empty()
        && (re.debrid_text_indicator.is_match(&stream.addon_name)
            || re.debrid_addon_code.is_match(&stream.addon_name))
    {
        return true;
    }

    for field in [&stream.name, &stream.title, &stream.description] {
        if !field.trim().is_empty() && re.debrid_text_indicator.is_match(field) {
            return true;
        }
    }

    if let Some(ref url) = stream.url {
        if !url.trim().is_empty() && re.debrid_url_indicator.is_match(url) {
            return true;
        }
    }

    false
}

pub fn parse_stream_metadata(stream: &RawAddonStream) -> StreamMetadata {
    let re = regexes();
    let raw_text = stream.combined_text();
    let external = is_external_stream(stream, &raw_text);
    let text_no_urls = re.url.replace_all(&raw_text, " ").into_owned();

    // Resolution
    let is_4k = re.res_4k.is_match(&text_no_urls);
    let is_1080 = !is_4k && re.res_1080.is_match(&text_no_urls);
    let is_720 = !is_4k && !is_1080 && re.res_720.is_match(&text_no_urls);
    let is_480 = !is_4k && !is_1080 && !is_720 && re.res_480.is_match(&text_no_urls);

    let resolution = if is_4k {
        Resolution::Uhd4k
    } else if is_1080 {
        Resolution::Fhd1080
    } else if is_720 {
        Resolution::Hd720
    } else if is_480 {
        Resolution::Sd480
    } else {
        Resolution::Unknown
    };

    // HDR / DV / 10-bit (distinguish DV+HDR10 hybrid from DV-only / Profile 5 ICtCp)
    let is_explicit_dv_p5 = re.dv_p5.is_match(&text_no_urls);
    let is_dv = is_explicit_dv_p5 || re.dv.is_match(&text_no_urls);
    let is_hdr10_plus = re.hdr10_plus.is_match(&text_no_urls);
    let is_hdr = is_hdr10_plus || re.hdr.is_match(&text_no_urls);
    let is_dv_hybrid = is_dv && !is_explicit_dv_p5 && (is_hdr || is_hdr10_plus);
    let is_dv_only = is_dv && (is_explicit_dv_p5 || (!is_hdr && !is_hdr10_plus));
    let is_10bit = re.ten_bit.is_match(&text_no_urls);

    // Codec
    let codec = if re.codec_av1.is_match(&text_no_urls) {
        Some("AV1".to_string())
    } else if re.codec_hevc.is_match(&text_no_urls) {
        Some("HEVC".to_string())
    } else if re.codec_x264.is_match(&text_no_urls) {
        Some("x264".to_string())
    } else if re.codec_xvid.is_match(&text_no_urls) {
        Some("XviD".to_string())
    } else {
        None
    };

    // Audio
    let is_atmos = re.audio_atmos.is_match(&text_no_urls);
    let is_truehd = re.audio_truehd.is_match(&text_no_urls);
    let is_dts_hd = re.audio_dts_hd.is_match(&text_no_urls);
    let is_ddp = re.audio_ddp.is_match(&text_no_urls);
    let is_surround =
        is_atmos || is_truehd || is_dts_hd || is_ddp || re.audio_surround.is_match(&text_no_urls);

    let audio_label = if is_atmos {
        Some("Atmos".to_string())
    } else if is_truehd {
        Some("TrueHD".to_string())
    } else if is_dts_hd {
        Some("DTS-HD".to_string())
    } else if re.audio_eac3.is_match(&text_no_urls) {
        Some("EAC3".to_string())
    } else if is_ddp {
        if text_no_urls.contains("7.1") {
            Some("DDP 7.1".to_string())
        } else {
            Some("DDP 5.1".to_string())
        }
    } else if text_no_urls.contains("7.1") {
        Some("7.1".to_string())
    } else if text_no_urls.contains("5.1") {
        Some("5.1".to_string())
    } else if re.audio_dts.is_match(&text_no_urls) {
        Some("DTS".to_string())
    } else {
        None
    };

    // Source & Junk (strip trailing media extensions like `.ts` before `junk_delim` check)
    let text_no_ext = re.media_ext_line.replace_all(&text_no_urls, "");
    let is_junk = re.junk_kw.is_match(&text_no_ext) || re.junk_delim.is_match(&text_no_ext);
    let is_remux = !is_junk && re.remux.is_match(&text_no_urls);
    let is_bluray = !is_junk && !is_remux && re.bluray.is_match(&text_no_urls);
    let is_webdl = !is_junk
        && !is_remux
        && !is_bluray
        && (re.webdl.is_match(&text_no_urls) || re.web_hint.is_match(&text_no_urls));
    let is_webrip = !is_junk && !is_remux && !is_bluray && !is_webdl && re.webrip.is_match(&text_no_urls);
    let is_hdtv =
        !is_junk && !is_remux && !is_bluray && !is_webdl && !is_webrip && re.hdtv.is_match(&text_no_urls);

    let source = if is_junk {
        SourceType::CamTs
    } else if is_remux {
        SourceType::Remux
    } else if is_bluray {
        SourceType::BluRay
    } else if is_webdl {
        SourceType::WebDl
    } else if is_webrip {
        SourceType::WebRip
    } else if is_hdtv {
        SourceType::Hdtv
    } else {
        SourceType::Unknown
    };

    let streaming_service = re.service.captures(&text_no_urls).map(|c| {
        let s = c[1].to_ascii_uppercase();
        if s == "NETFLIX" {
            "NF".to_string()
        } else {
            s
        }
    });

    // Debrid / Cached
    let debrid_provider = re.debrid.captures(&raw_text).map(|c| {
        c.get(1)
            .or_else(|| c.get(2))
            .map(|m| m.as_str().to_ascii_uppercase())
            .unwrap_or_default()
    });
    let is_cached =
        debrid_provider.is_some() || raw_text.contains('⚡') || re.cached_kw.is_match(&text_no_urls);

    // Size & Seeders
    let (mut size_mb, mut size_label) = parse_file_size_mb(&raw_text);
    if size_mb.is_none() {
        if let Some(bytes) = stream.video_size {
            if bytes > 0 {
                let mb = ((bytes as f64) / (1024.0 * 1024.0) * 10.0).round() / 10.0;
                size_mb = Some(mb);
                size_label = Some(format_size_label(mb));
            }
        }
    }
    let seeders = if external {
        None
    } else {
        parse_seeders(&raw_text)
    };

    let (media_lines, title_lines) = extract_release_lines(&raw_text);
    let release_title = media_lines
        .first()
        .or_else(|| title_lines.first())
        .map(|s| (*s).to_string())
        .unwrap_or_else(|| stream.name.clone());
    let release_group = if external {
        None
    } else {
        extract_release_group(&raw_text)
    };

    let extract_single_se = |src: &str| -> Option<(Option<u32>, Option<u32>)> {
        let stripped = re.se_range_tag.replace_all(src, " ");
        if let Some(c) = re.se_tag.captures(&stripped) {
            return Some((c[1].parse().ok(), c[2].parse().ok()));
        }
        if let Some(c) = re.x_tag.captures(&stripped) {
            return Some((c[1].parse().ok(), c[2].parse().ok()));
        }
        None
    };

    let extract_standalone_season = |src: &str| -> Option<(Option<u32>, Option<u32>)> {
        if re.multi_season_range.is_match(src) {
            return None;
        }
        re.standalone_season.captures(src).and_then(|c| {
            let s = c
                .get(1)
                .or_else(|| c.get(2))
                .and_then(|m| m.as_str().parse::<u32>().ok())?;
            Some((Some(s), None))
        })
    };

    let (season, episode) = stream
        .filename
        .as_deref()
        .and_then(extract_single_se)
        .or_else(|| media_lines.iter().find_map(|line| extract_single_se(line)))
        .or_else(|| extract_single_se(&raw_text))
        .or_else(|| {
            re.se_range_tag
                .captures(&raw_text)
                .map(|c| (c[1].parse().ok(), None))
        })
        .or_else(|| stream.filename.as_deref().and_then(extract_standalone_season))
        .or_else(|| {
            media_lines
                .iter()
                .find_map(|line| extract_standalone_season(line))
        })
        .or_else(|| extract_standalone_season(&raw_text))
        .unwrap_or((None, None));

    let lang = if external {
        LangDetection {
            has_tr: false,
            has_en: false,
            is_multi: false,
            foreign_langs: Vec::new(),
            is_foreign_only: false,
            is_foreign_primary: false,
        }
    } else {
        detect_languages(&raw_text)
    };

    let playable = !external && has_playable_source(stream);

    let mut meta = StreamMetadata {
        addon_name: stream.addon_name.clone(),
        stream_name: stream.name.clone(),
        description: stream.description.clone(),
        raw_text,
        release_title,
        release_group,
        season,
        episode,
        resolution,
        is_dv,
        is_dv_hybrid,
        is_dv_only,
        is_hdr,
        is_hdr10_plus,
        is_10bit,
        codec,
        audio_label,
        is_atmos,
        is_truehd,
        is_dts_hd,
        is_ddp,
        is_surround,
        source,
        streaming_service,
        is_junk,
        is_cached,
        debrid_provider,
        size_mb,
        size_label,
        seeders,
        has_tr: lang.has_tr,
        has_en: lang.has_en,
        is_multi: lang.is_multi,
        foreign_langs: lang.foreign_langs,
        is_foreign_only: lang.is_foreign_only,
        is_foreign_primary: lang.is_foreign_primary,
        is_external: external,
        is_playable: playable,
        speed_tier: SpeedTier::Unknown,
    };

    if playable {
        let is_debrid = is_debrid_stream(stream, &meta);
        if !is_debrid {
            let is_free_http = has_http_stream_url(stream) && !has_info_hash(stream);
            meta.speed_tier = classify_speed_tier(is_free_http, meta.seeders, meta.size_mb);
        }
    }

    meta
}

fn is_episode_like(meta: &StreamMetadata) -> bool {
    if meta.season.is_some() || meta.episode.is_some() {
        return true;
    }
    let lower = meta.raw_text.to_ascii_lowercase();
    lower.contains("episode ")
        || lower.contains("bölüm")
        || lower.contains("season ")
        || lower.contains("saison ")
        || lower.contains("temporada ")
        || lower.contains("staffel ")
}

// ============================================================================
// 0-100 SMART SCORER, RECOMMENDER & FAILOVER QUEUE
// ============================================================================

fn is_unindexed_season_pack(
    stream: &RawAddonStream,
    meta: &StreamMetadata,
    ctx: &RankContext,
) -> bool {
    if ctx.expected_episode.is_none() {
        return false;
    }
    if !(has_info_hash(stream) || has_magnet_url(stream)) || stream.file_idx.is_some() {
        return false;
    }
    let size_gb = meta.size_mb.map(|mb| mb / 1024.0).unwrap_or(0.0);
    regexes().season_pack.is_match(&meta.raw_text) || meta.episode.is_none() || size_gb > 12.0
}

fn is_wrong_episode_for_context(meta: &StreamMetadata, ctx: &RankContext) -> bool {
    if let (Some(exp_ep), Some(actual_ep)) = (ctx.expected_episode, meta.episode) {
        if actual_ep != exp_ep {
            return true;
        }
    }
    if let (Some(exp_s), Some(actual_s)) = (ctx.expected_season, meta.season) {
        if actual_s != exp_s {
            return true;
        }
    }
    false
}

fn matches_binge_group(stream: &RawAddonStream, ctx: &RankContext) -> bool {
    match (
        ctx.prefer_binge_group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        stream
            .binge_group
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        (Some(pref), Some(cur)) => pref.eq_ignore_ascii_case(cur),
        _ => false,
    }
}

/// Scores a single stream with explicit Debrid visibility (`include_debrid`) and
/// contextual ranking hints (`ctx`).
pub fn score_stream_with_context(
    index: usize,
    stream: &RawAddonStream,
    profile: StreamProfile,
    preferred_lang: PreferredLang,
    include_debrid: bool,
    ctx: &RankContext,
) -> RankedStream {
    let mut meta = parse_stream_metadata(stream);
    if meta.is_external || !meta.is_playable {
        return RankedStream {
            index,
            stream: stream.clone(),
            meta,
            score: 0,
            tier: ScoreTier::External,
            reasons: vec!["External".to_string()],
            breakdown: ScoreBreakdown::default(),
        };
    }

    let is_debrid = is_debrid_stream(stream, &meta);
    let is_verified_free_http =
        !include_debrid && has_http_stream_url(stream) && !has_info_hash(stream) && !is_debrid && !meta.is_external;
    if is_verified_free_http {
        meta.speed_tier = SpeedTier::InstantHttp;
    }

    let mut bd = ScoreBreakdown {
        base: 12,
        ..Default::default()
    };

    // 1. Resolution
    bd.resolution = if !include_debrid {
        match (profile, meta.resolution) {
            (StreamProfile::Max4k, Resolution::Uhd4k) => 36,
            (StreamProfile::Max4k, Resolution::Fhd1080) => 18,
            (StreamProfile::Max4k, Resolution::Hd720) => 8,
            (StreamProfile::Max4k, Resolution::Sd480) => 2,
            (StreamProfile::Max4k, Resolution::Unknown) => 8,

            (StreamProfile::Fastest, Resolution::Uhd4k) => 12,
            (StreamProfile::Fastest, Resolution::Fhd1080) => 22,
            (StreamProfile::Fastest, Resolution::Hd720) => 16,
            (StreamProfile::Fastest, Resolution::Sd480) => 6,
            (StreamProfile::Fastest, Resolution::Unknown) => 10,

            (StreamProfile::Balanced, Resolution::Uhd4k) => 24,
            (StreamProfile::Balanced, Resolution::Fhd1080) => 24,
            (StreamProfile::Balanced, Resolution::Hd720) => 14,
            (StreamProfile::Balanced, Resolution::Sd480) => 4,
            (StreamProfile::Balanced, Resolution::Unknown) => 10,
        }
    } else {
        match (profile, meta.resolution) {
            (StreamProfile::Max4k, Resolution::Uhd4k) => 36,
            (StreamProfile::Max4k, Resolution::Fhd1080) => 18,
            (StreamProfile::Max4k, Resolution::Hd720) => 8,
            (StreamProfile::Max4k, Resolution::Sd480) => 2,
            (StreamProfile::Max4k, Resolution::Unknown) => 8,

            (StreamProfile::Fastest, Resolution::Uhd4k) => 14,
            (StreamProfile::Fastest, Resolution::Fhd1080) => 20,
            (StreamProfile::Fastest, Resolution::Hd720) => 16,
            (StreamProfile::Fastest, Resolution::Sd480) => 6,
            (StreamProfile::Fastest, Resolution::Unknown) => 10,

            (StreamProfile::Balanced, Resolution::Uhd4k) => 26,
            (StreamProfile::Balanced, Resolution::Fhd1080) => 22,
            (StreamProfile::Balanced, Resolution::Hd720) => 12,
            (StreamProfile::Balanced, Resolution::Sd480) => 4,
            (StreamProfile::Balanced, Resolution::Unknown) => 10,
        }
    };

    // 2. HDR / DV & modern codec
    // Prefer DV+HDR10 hybrid > HDR10+/HDR10 > DV-only (avoids purple/green Profile 5 traps!).
    // Check `is_dv_only` ahead of `is_hdr` so explicit `DV.P5` releases never inherit HDR10 points.
    let mut hdr_pts = match profile {
        StreamProfile::Max4k => {
            if meta.is_dv_hybrid {
                if meta.is_hdr10_plus { 9 } else { 8 }
            } else if meta.is_dv_only {
                2
            } else if meta.is_hdr10_plus {
                6
            } else if meta.is_hdr {
                5
            } else {
                0
            }
        }
        StreamProfile::Fastest => {
            if meta.is_dv_hybrid {
                2
            } else if meta.is_dv_only {
                0
            } else if meta.is_hdr10_plus || meta.is_hdr {
                1
            } else {
                0
            }
        }
        StreamProfile::Balanced => {
            if meta.is_dv_hybrid {
                if meta.is_hdr10_plus { 6 } else { 5 }
            } else if meta.is_dv_only {
                1
            } else if meta.is_hdr10_plus {
                4
            } else if meta.is_hdr {
                3
            } else {
                0
            }
        }
    };

    // Codec preference: HEVC (+2) > H264/x264 (+1) > AV1 (+1 Max4k, 0 Balanced/Fastest), XviD/DivX (-3)
    hdr_pts += match meta.codec.as_deref() {
        Some("HEVC") => 2,
        Some("x264") => 1,
        Some("AV1") => if profile == StreamProfile::Max4k { 1 } else { 0 },
        Some("XviD") => -3,
        _ => if meta.is_10bit { 1 } else { 0 },
    };
    bd.hdr_codec = hdr_pts;

    // 3. Source authenticity & Audio
    let mut sa_pts = match meta.source {
        SourceType::CamTs => -48,
        SourceType::Remux => {
            if !include_debrid && profile != StreamProfile::Max4k {
                0
            } else {
                match profile {
                    StreamProfile::Max4k => 14,
                    StreamProfile::Fastest => 2,
                    StreamProfile::Balanced => 10,
                }
            }
        }
        SourceType::BluRay => match profile {
            StreamProfile::Max4k => 11,
            StreamProfile::Fastest => 6,
            StreamProfile::Balanced => 10,
        },
        SourceType::WebDl => match profile {
            StreamProfile::Max4k => 10,
            StreamProfile::Fastest => 9,
            StreamProfile::Balanced => 11,
        },
        SourceType::WebRip => 7,
        SourceType::Hdtv => 3,
        SourceType::Unknown => 0,
    };
    if meta.streaming_service.is_some() {
        sa_pts += 3;
    }
    if meta.is_atmos || meta.is_truehd || meta.is_dts_hd {
        sa_pts += if profile == StreamProfile::Fastest { 2 } else { 5 };
    } else if meta.is_ddp || meta.is_surround {
        sa_pts += if profile == StreamProfile::Fastest { 1 } else { 3 };
    }
    bd.source_audio = sa_pts;

    // 4. Availability / Speed (Verified Free Direct HTTP, Cached Debrid, or P2P Seeder Curve)
    let avail_pts = if is_verified_free_http {
        match profile {
            StreamProfile::Balanced => 36,
            StreamProfile::Fastest => 48,
            StreamProfile::Max4k => 24,
        }
    } else if meta.is_cached {
        match profile {
            StreamProfile::Fastest => 46,
            StreamProfile::Max4k => 22,
            StreamProfile::Balanced => 30,
        }
    } else if let Some(s) = meta.seeders {
        if !include_debrid {
            let norm = (((s as f64) + 1.0).log10() / 2.85).min(1.0);
            match profile {
                StreamProfile::Balanced => {
                    let mut p = (norm * 32.0).round() as i32;
                    if s == 0 {
                        p -= 50;
                    } else if s < 5 {
                        p -= 22;
                    } else if s < 15 {
                        p -= 12;
                    } else if s < 35 {
                        p -= 5;
                    } else if s >= 400 {
                        p += 7;
                    } else if s >= 150 {
                        p += 4;
                    }
                    p
                }
                StreamProfile::Fastest => {
                    let mut p = (norm * 44.0).round() as i32;
                    if s == 0 {
                        p -= 50;
                    } else if s < 5 {
                        p -= 26;
                    } else if s < 15 {
                        p -= 14;
                    } else if s < 35 {
                        p -= 6;
                    } else if s >= 400 {
                        p += 8;
                    } else if s >= 150 {
                        p += 4;
                    }
                    p
                }
                StreamProfile::Max4k => {
                    let mut p = (norm * 20.0).round() as i32;
                    if s == 0 {
                        p -= 35;
                    } else if s < 3 {
                        p -= 14;
                    } else if s < 10 {
                        p -= 5;
                    }
                    p
                }
            }
        } else {
            let norm = (((s as f64) + 1.0).log10() / 3.15).min(1.0);
            match profile {
                StreamProfile::Fastest => {
                    let mut p = (norm * 46.0).round() as i32;
                    if s == 0 {
                        p -= 25;
                    } else if s < 5 {
                        p -= 14;
                    } else if s < 20 {
                        p -= 5;
                    }
                    p
                }
                StreamProfile::Max4k => {
                    let mut p = (norm * 20.0).round() as i32;
                    if s == 0 {
                        p -= 18;
                    } else if s < 3 {
                        p -= 10;
                    }
                    p
                }
                StreamProfile::Balanced => {
                    let mut p = (norm * 28.0).round() as i32;
                    if s == 0 {
                        p -= 22;
                    } else if s < 3 {
                        p -= 12;
                    } else if s < 10 {
                        p -= 4;
                    }
                    p
                }
            }
        }
    } else if !include_debrid {
        match profile {
            StreamProfile::Max4k => 10,
            StreamProfile::Fastest => 6,
            StreamProfile::Balanced => 8,
        }
    } else if profile == StreamProfile::Max4k {
        12
    } else {
        14
    };
    bd.availability = avail_pts;

    // 5. Language Match & Foreign-Dub Guard
    let mut lang_pts = 0;
    let is_clean_original = !meta.is_foreign_primary && meta.foreign_langs.is_empty();
    if is_clean_original {
        lang_pts += 8;
    }
    match preferred_lang {
        PreferredLang::Tr => {
            if meta.has_tr {
                lang_pts += 14;
            } else if meta.is_multi && meta.has_en && !meta.is_foreign_primary {
                lang_pts += 5;
            }
        }
        PreferredLang::En => {
            if meta.has_en && !meta.is_foreign_primary {
                lang_pts += 3;
            }
            if meta.is_multi && meta.has_en && !meta.is_foreign_primary {
                lang_pts += 2;
            }
        }
    }
    if meta.is_foreign_only {
        lang_pts -= 60;
    } else if meta.is_foreign_primary {
        lang_pts -= 20;
    } else if !meta.foreign_langs.is_empty() {
        lang_pts -= 2;
    }
    bd.language = lang_pts;

    let season_pack_unindexed = is_unindexed_season_pack(stream, &meta, ctx);
    let wrong_episode = is_wrong_episode_for_context(&meta, ctx);

    // 6. File size sanity, No-Debrid Seeder-to-GB Ratio & Sweet-Spot
    let mut size_pts = 0;
    if season_pack_unindexed {
        size_pts -= 55;
    }
    if let Some(mb) = meta.size_mb {
        if meta.resolution == Resolution::Uhd4k && mb < 400.0 {
            size_pts -= 12;
        }
        if meta.resolution == Resolution::Fhd1080 && mb < 150.0 {
            size_pts -= 8;
        }
    }

    if !include_debrid && profile != StreamProfile::Max4k && !is_verified_free_http {
        let episode_like = ctx.expected_episode.is_some() || is_episode_like(&meta);

        // 4K P2P seeder gate
        if meta.resolution == Resolution::Uhd4k {
            if let Some(s) = meta.seeders {
                if s < 60 {
                    size_pts -= 22;
                } else if s < 120 {
                    size_pts -= 12;
                }
            }
        }

        if let Some(mb) = meta.size_mb {
            let size_gb = mb / 1024.0;
            // Size wall
            if size_gb > 45.0 {
                size_pts -= 32;
            } else if size_gb > 30.0 {
                size_pts -= 22;
            } else if episode_like && size_gb > 8.0 {
                size_pts -= 18;
            } else if size_gb > 18.0 {
                size_pts -= 12;
            }

            if let Some(s) = meta.seeders {
                let ratio = (s as f64) / size_gb.max(0.5);
                if ratio < 5.0 {
                    size_pts -= 14;
                } else if ratio < 15.0 {
                    size_pts -= 6;
                } else if ratio >= 80.0 {
                    size_pts += 4;
                }

                // Size sweet-spot bonus
                if episode_like {
                    if (0.5..=4.5).contains(&size_gb) {
                        if s >= 150 {
                            size_pts += 8;
                        } else if s >= 50 {
                            size_pts += 6;
                        }
                    }
                } else if (1.2..=10.0).contains(&size_gb) {
                    if s >= 250 {
                        size_pts += 8;
                    } else if s >= 80 {
                        size_pts += 6;
                    }
                }
            }
        }
    } else if let Some(mb) = meta.size_mb {
        if !meta.is_cached && mb > 45000.0 && meta.seeders.map(|s| s < 30).unwrap_or(true) {
            size_pts -= 10;
        }
        if profile == StreamProfile::Fastest {
            if mb <= 3500.0 {
                size_pts += 5;
            } else if !meta.is_cached && mb > 18000.0 {
                size_pts -= 8;
            }
        }
    }
    bd.size_fit = size_pts;

    // 7. Clean release group bonus, binge-group affinity & wrong-episode guard
    if meta.release_group.is_some() && !meta.is_junk {
        bd.group = 2;
    }
    if wrong_episode {
        bd.group -= 60;
    } else if !season_pack_unindexed
        && !meta.is_junk
        && !meta.is_foreign_only
        && matches_binge_group(stream, ctx)
    {
        bd.group += 10;
    }

    let raw_score = bd.base
        + bd.resolution
        + bd.hdr_codec
        + bd.source_audio
        + bd.availability
        + bd.language
        + bd.size_fit
        + bd.group;
    let mut score = raw_score.clamp(0, 100) as u8;
    if meta.is_foreign_only || wrong_episode || season_pack_unindexed {
        score = score.min(35);
    }
    let tier = if score >= 75 {
        ScoreTier::High
    } else if score >= 50 {
        ScoreTier::Mid
    } else {
        ScoreTier::Low
    };

    let mut reasons = Vec::new();
    if meta.resolution != Resolution::Unknown {
        reasons.push(meta.resolution.label().to_string());
    }
    if meta.is_dv {
        reasons.push("DV".to_string());
    } else if meta.is_hdr10_plus {
        reasons.push("HDR10+".to_string());
    } else if meta.is_hdr {
        reasons.push("HDR".to_string());
    }
    if !meta.is_junk && meta.source != SourceType::Unknown {
        reasons.push(meta.source.label().to_string());
    }
    if is_verified_free_http {
        reasons.push("Anında HTTP".to_string());
    } else if meta.is_cached {
        if let Some(ref prov) = meta.debrid_provider {
            reasons.push(format!("{prov}+"));
        } else {
            reasons.push("Anında".to_string());
        }
    } else if let Some(s) = meta.seeders {
        reasons.push(format!("{s} kaynak"));
    }
    if let Some(ref sz) = meta.size_label {
        reasons.push(sz.clone());
    }
    if meta.has_tr {
        reasons.push("TR".to_string());
    } else if meta.is_multi && !meta.is_foreign_primary {
        reasons.push("Multi".to_string());
    } else if !meta.is_foreign_primary && !meta.is_foreign_only {
        reasons.push("EN".to_string());
    } else if let Some(first) = meta.foreign_langs.first() {
        reasons.push(format!("Farklı dil: {first}"));
    }
    reasons.truncate(5);

    RankedStream {
        index,
        stream: stream.clone(),
        meta,
        score,
        tier,
        reasons,
        breakdown: bd,
    }
}

/// Scores a single stream with explicit Debrid visibility (`include_debrid`).
/// When `include_debrid == false`, activates the No-Debrid Jet-Start scoring curve
/// (1080p/4K parity, verified free HTTP priority, seeder-to-GB ratio & size sweet-spot,
/// Remux suppression outside `Max4k`, and 4K P2P seeder gate).
pub fn score_stream_with_options(
    index: usize,
    stream: &RawAddonStream,
    profile: StreamProfile,
    preferred_lang: PreferredLang,
    include_debrid: bool,
) -> RankedStream {
    score_stream_with_context(
        index,
        stream,
        profile,
        preferred_lang,
        include_debrid,
        &RankContext::default(),
    )
}

pub fn score_stream_with_index(
    index: usize,
    stream: &RawAddonStream,
    profile: StreamProfile,
    preferred_lang: PreferredLang,
) -> RankedStream {
    score_stream_with_options(index, stream, profile, preferred_lang, true)
}

pub fn score_stream(
    stream: &RawAddonStream,
    profile: StreamProfile,
    preferred_lang: PreferredLang,
) -> RankedStream {
    score_stream_with_options(0, stream, profile, preferred_lang, true)
}

fn fast_rank_metric(item: &RankedStream) -> i64 {
    let m = &item.meta;
    let mut v: i64 = 0;
    if m.is_cached {
        v += 100_000;
        if let Some(mb) = m.size_mb {
            if mb <= 8500.0 {
                v += 600;
            } else if mb <= 25000.0 {
                v += 250;
            } else if mb > 45000.0 {
                v -= 500;
            }
        }
        v += (m.resolution.rank() as i64) * 40 + (item.score as i64);
    } else if m.speed_tier == SpeedTier::InstantHttp {
        v += 90_000;
        v += (m.resolution.rank() as i64) * 40 + (item.score as i64);
    } else {
        v += (m.seeders.unwrap_or(0) as i64) * 10;
        if m.size_mb.map(|mb| mb <= 4500.0).unwrap_or(false) {
            v += 150;
        }
        v += item.score as i64;
    }
    v
}

fn quality_rank_metric(item: &RankedStream) -> i64 {
    let m = &item.meta;
    let mut q: i64 = (m.resolution.rank() as i64) * 350;
    if m.is_dv_hybrid {
        q += 120;
    } else if m.is_dv_only {
        q += 30;
    } else if m.is_dv {
        q += 90;
    }
    if !m.is_dv_only {
        if m.is_hdr10_plus {
            q += 80;
        } else if m.is_hdr {
            q += 60;
        }
    }
    q += match m.source {
        SourceType::Remux => 140,
        SourceType::BluRay => 100,
        SourceType::WebDl => 90,
        _ => 0,
    };
    if m.streaming_service.is_some() {
        q += 30;
    }
    if m.is_atmos || m.is_truehd || m.is_dts_hd {
        q += 60;
    } else if m.is_ddp || m.is_surround {
        q += 30;
    }
    if m.is_cached {
        q += 80;
    } else if m.seeders == Some(0) {
        q -= 300;
    } else if m.seeders.map(|s| s >= 20).unwrap_or(false) {
        q += 50;
    }
    if m.is_foreign_primary {
        q -= 450;
    }
    if m.is_foreign_only {
        q -= 650;
    }
    q + (item.score as i64) * 2
}

/// Ranks all streams from all addons, isolates external helpers (e.g. Peario), selects top
/// **Best Pick (`Önerilen`)**, **Fastest (`En Hızlı`)**, **Max Quality (`Maks Kalite`)**, and
/// builds a clean 3-item **Failover Queue `[#1, #2, #3]`**.
///
/// Backwards-compatible wrapper that keeps Debrid streams enabled (`include_debrid = true`).
pub fn rank_streams(
    streams: &[RawAddonStream],
    profile: StreamProfile,
    preferred_lang: PreferredLang,
) -> StreamRankResult {
    rank_streams_with_options(streams, profile, preferred_lang, true)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum CanonicalStreamKey {
    Torrent(String, Option<u32>),
    Url(String),
    Unique(usize),
}

fn normalize_canonical_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if let Ok(mut parsed) = Url::parse(trimmed) {
        parsed.set_fragment(None);
        let s = parsed.to_string();
        if parsed.path().len() > 1 && s.ends_with('/') {
            return s.trim_end_matches('/').to_string();
        }
        return s;
    }
    trimmed.trim_end_matches('/').to_ascii_lowercase()
}

fn canonical_stream_key(stream: &RawAddonStream, fallback_idx: usize) -> CanonicalStreamKey {
    if let Some(hash) = effective_info_hash(stream) {
        return CanonicalStreamKey::Torrent(hash, stream.file_idx);
    }
    if let Some(raw_url) = stream
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        return CanonicalStreamKey::Url(normalize_canonical_url(raw_url));
    }
    CanonicalStreamKey::Unique(fallback_idx)
}

fn metadata_richness(r: &RankedStream) -> u32 {
    let m = &r.meta;
    let mut pts = 0u32;
    if m.seeders.is_some() {
        pts += 4;
    }
    if m.size_mb.is_some() {
        pts += 3;
    }
    if m.resolution != Resolution::Unknown {
        pts += 2;
    }
    if m.source != SourceType::Unknown {
        pts += 2;
    }
    if m.codec.is_some() {
        pts += 1;
    }
    if m.audio_label.is_some() {
        pts += 1;
    }
    if m.release_group.is_some() {
        pts += 1;
    }
    if m.is_dv || m.is_hdr {
        pts += 1;
    }
    if m.has_tr || m.has_en || m.is_multi {
        pts += 1;
    }
    if !r.stream.sources.is_empty() {
        pts += 2;
    }
    if r.stream.filename.is_some() {
        pts += 1;
    }
    if !r.stream.description.trim().is_empty() {
        pts += 1;
    }
    pts
}

fn union_stream_sources(target: &mut Vec<String>, extra: &[String]) {
    for src in extra {
        let trimmed = src.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !target
            .iter()
            .any(|existing| existing.trim().eq_ignore_ascii_case(trimmed))
        {
            target.push(trimmed.to_string());
        }
    }
}

fn merge_auxiliary_stream_fields(target: &mut RawAddonStream, donor: &RawAddonStream) {
    union_stream_sources(&mut target.sources, &donor.sources);
    if target.filename.is_none() {
        target.filename = donor.filename.clone();
    }
    if target.video_size.is_none() {
        target.video_size = donor.video_size;
    }
    if target.binge_group.is_none() {
        target.binge_group = donor.binge_group.clone();
    }
}

fn deduplicate_ranked_streams(
    items: Vec<RankedStream>,
    prefer_indexed_torrent: bool,
) -> Vec<RankedStream> {
    let mut out: Vec<RankedStream> = Vec::with_capacity(items.len());
    let mut key_to_pos: HashMap<CanonicalStreamKey, usize> = HashMap::with_capacity(items.len());

    for mut candidate in items {
        let key = canonical_stream_key(&candidate.stream, candidate.index);
        if let Some(&pos) = key_to_pos.get(&key) {
            let existing = &mut out[pos];
            let ex_rank = (
                existing.meta.seeders.unwrap_or(0),
                metadata_richness(existing),
                existing.score,
                existing.stream.sources.len(),
            );
            let ca_rank = (
                candidate.meta.seeders.unwrap_or(0),
                metadata_richness(&candidate),
                candidate.score,
                candidate.stream.sources.len(),
            );

            if ca_rank > ex_rank {
                merge_auxiliary_stream_fields(&mut candidate.stream, &existing.stream);
                *existing = candidate;
            } else {
                merge_auxiliary_stream_fields(&mut existing.stream, &candidate.stream);
            }
        } else {
            let pos = out.len();
            key_to_pos.insert(key, pos);
            out.push(candidate);
        }
    }

    if prefer_indexed_torrent {
        // When ranking a specific series episode, collapse any `(hash, None)` duplicate
        // into the highest-ranked `(hash, Some(file_idx))` entry for the same `info_hash`.
        let mut best_indexed_by_hash: HashMap<String, usize> = HashMap::new();
        for (pos, item) in out.iter().enumerate() {
            if item.stream.file_idx.is_some() {
                if let Some(h) = stream_hash_lower(item) {
                    best_indexed_by_hash
                        .entry(h)
                        .and_modify(|cur_pos| {
                            if item.score > out[*cur_pos].score
                                || (item.score == out[*cur_pos].score
                                    && item.meta.seeders.unwrap_or(0)
                                        > out[*cur_pos].meta.seeders.unwrap_or(0))
                            {
                                *cur_pos = pos;
                            }
                        })
                        .or_insert(pos);
                }
            }
        }

        if !best_indexed_by_hash.is_empty() {
            let mut to_merge: Vec<(usize, RawAddonStream)> = Vec::new();
            let mut drop_positions: HashSet<usize> = HashSet::new();
            for (pos, item) in out.iter().enumerate() {
                if item.stream.file_idx.is_none() {
                    if let Some(h) = stream_hash_lower(item) {
                        if let Some(&target_pos) = best_indexed_by_hash.get(&h) {
                            to_merge.push((target_pos, item.stream.clone()));
                            drop_positions.insert(pos);
                        }
                    }
                }
            }
            for (target_pos, donor) in to_merge {
                merge_auxiliary_stream_fields(&mut out[target_pos].stream, &donor);
            }
            if !drop_positions.is_empty() {
                let mut idx = 0usize;
                out.retain(|_| {
                    let keep = !drop_positions.contains(&idx);
                    idx += 1;
                    keep
                });
            }
        }
    }

    out
}

fn is_dead_p2p_torrent(item: &RankedStream) -> bool {
    item.meta.seeders == Some(0)
        && !item.meta.is_cached
        && (has_info_hash(&item.stream) || !has_http_stream_url(&item.stream))
}

fn is_http_transport(item: &RankedStream) -> bool {
    has_http_stream_url(&item.stream) && !has_info_hash(&item.stream)
}

fn stream_host_lower(item: &RankedStream) -> Option<String> {
    item.stream
        .url
        .as_deref()
        .and_then(|u| Url::parse(u.trim()).ok())
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
}

fn stream_hash_lower(item: &RankedStream) -> Option<String> {
    effective_info_hash(&item.stream)
}

fn stream_addon_key(item: &RankedStream) -> String {
    let id = item.stream.addon_id.trim();
    if !id.is_empty() {
        id.to_ascii_lowercase()
    } else {
        item.stream.addon_name.trim().to_ascii_lowercase()
    }
}

struct FailoverBuilder {
    queue: Vec<RankedStream>,
    used_indices: HashSet<usize>,
    used_hashes: HashSet<String>,
    used_hosts: HashSet<String>,
    used_groups: HashSet<String>,
}

impl FailoverBuilder {
    fn new() -> Self {
        Self {
            queue: Vec::with_capacity(FAILOVER_MAX_CANDIDATES),
            used_indices: HashSet::new(),
            used_hashes: HashSet::new(),
            used_hosts: HashSet::new(),
            used_groups: HashSet::new(),
        }
    }

    fn push(&mut self, item: &RankedStream) {
        if self.used_indices.insert(item.index) {
            if let Some(h) = stream_hash_lower(item) {
                self.used_hashes.insert(h);
            }
            if let Some(host) = stream_host_lower(item) {
                self.used_hosts.insert(host);
            }
            if let Some(grp) = item
                .meta
                .release_group
                .as_deref()
                .map(str::trim)
                .filter(|g| !g.is_empty())
            {
                self.used_groups.insert(grp.to_ascii_lowercase());
            }
            self.queue.push(item.clone());
        }
    }
}

fn build_diverse_failover_queue(
    pool: &[&RankedStream],
    ctx: &RankContext,
) -> Vec<RankedStream> {
    let mut b = FailoverBuilder::new();
    if pool.is_empty() {
        return b.queue;
    }

    // Slot #1: Best overall
    let slot1 = pool[0];
    b.push(slot1);

    if pool.len() == 1 || b.queue.len() >= FAILOVER_MAX_CANDIDATES {
        return b.queue;
    }

    // Slot #2: Different addon OR alternate transport (HTTP <-> P2P) from Slot #1
    let slot1_http = is_http_transport(slot1);
    let slot1_addon = stream_addon_key(slot1);
    let slot2 = pool
        .iter()
        .copied()
        .find(|c| {
            !b.used_indices.contains(&c.index)
                && (is_http_transport(c) != slot1_http || stream_addon_key(c) != slot1_addon)
                && stream_hash_lower(c)
                    .map(|h| !b.used_hashes.contains(&h))
                    .unwrap_or(true)
        })
        .or_else(|| {
            pool.iter().copied().find(|c| {
                !b.used_indices.contains(&c.index)
                    && (is_http_transport(c) != slot1_http || stream_addon_key(c) != slot1_addon)
            })
        });
    if let Some(c) = slot2 {
        b.push(c);
    }

    if b.queue.len() >= FAILOVER_MAX_CANDIDATES {
        return b.queue;
    }

    // Slot #3: Fastest lightweight 1080p/720p Jet safety pick (<= 4.5GB ep / <= 10GB movie)
    let is_ep = ctx.expected_episode.is_some() || is_episode_like(&slot1.meta);
    let max_light_mb = if is_ep { 4.5 * 1024.0 } else { 10.0 * 1024.0 };
    let mut light_candidates: Vec<&RankedStream> = pool
        .iter()
        .copied()
        .filter(|c| {
            !b.used_indices.contains(&c.index)
                && matches!(c.meta.resolution, Resolution::Fhd1080 | Resolution::Hd720)
                && c.meta.size_mb.map(|mb| mb <= max_light_mb).unwrap_or(true)
        })
        .collect();
    light_candidates.sort_by(|a, b_item| {
        let a_jet = matches!(
            a.meta.speed_tier,
            SpeedTier::InstantHttp | SpeedTier::Jet
        ) || a.meta.is_cached;
        let b_jet = matches!(
            b_item.meta.speed_tier,
            SpeedTier::InstantHttp | SpeedTier::Jet
        ) || b_item.meta.is_cached;
        b_jet
            .cmp(&a_jet)
            .then_with(|| fast_rank_metric(b_item).cmp(&fast_rank_metric(a)))
            .then_with(|| b_item.score.cmp(&a.score))
    });
    if let Some(c) = light_candidates.first().copied() {
        b.push(c);
    }

    // Slots #4 & #5 (and any unfilled earlier slots): next distinct infoHash / host / release_group
    for &c in pool {
        if b.queue.len() >= FAILOVER_MAX_CANDIDATES {
            break;
        }
        if b.used_indices.contains(&c.index) {
            continue;
        }
        let hash_distinct = stream_hash_lower(c)
            .map(|h| !b.used_hashes.contains(&h))
            .unwrap_or(true);
        let host_distinct = stream_host_lower(c)
            .map(|h| !b.used_hosts.contains(&h))
            .unwrap_or(true);
        let group_distinct = c
            .meta
            .release_group
            .as_deref()
            .map(str::trim)
            .filter(|g| !g.is_empty())
            .map(|g| !b.used_groups.contains(&g.to_ascii_lowercase()))
            .unwrap_or(true);
        if hash_distinct && host_distinct && group_distinct {
            b.push(c);
        }
    }

    // Relax host/release-group uniqueness while preserving distinct infoHash
    for &c in pool {
        if b.queue.len() >= FAILOVER_MAX_CANDIDATES {
            break;
        }
        if b.used_indices.contains(&c.index) {
            continue;
        }
        let hash_distinct = stream_hash_lower(c)
            .map(|h| !b.used_hashes.contains(&h))
            .unwrap_or(true);
        if hash_distinct {
            b.push(c);
        }
    }

    // Final backfill from remaining clean candidates in `pool` (never junk/foreign_only if clean exist)
    for &c in pool {
        if b.queue.len() >= FAILOVER_MAX_CANDIDATES {
            break;
        }
        if !b.used_indices.contains(&c.index) {
            b.push(c);
        }
    }

    b.queue
}

/// Ranks streams with explicit Debrid visibility control (`include_debrid`) and
/// contextual ranking hints (`ctx`: expected episode, binge group affinity, and
/// session-blacklisted stream keys).
pub fn rank_streams_with_context(
    streams: &[RawAddonStream],
    profile: StreamProfile,
    preferred_lang: PreferredLang,
    include_debrid: bool,
    ctx: &RankContext,
) -> StreamRankResult {
    let mut playable = Vec::new();
    let mut external = Vec::new();
    let mut hidden_debrid_count = 0usize;

    for (idx, s) in streams.iter().enumerate() {
        let evaluated =
            score_stream_with_context(idx, s, profile, preferred_lang, include_debrid, ctx);
        if evaluated.meta.is_playable {
            if !include_debrid && is_debrid_stream(s, &evaluated.meta) {
                hidden_debrid_count += 1;
                continue;
            }
            playable.push(evaluated);
        } else if evaluated.meta.is_external {
            external.push(evaluated);
        }
    }

    if playable.is_empty() {
        return StreamRankResult {
            external,
            hidden_debrid_count,
            ..Default::default()
        };
    }

    let mut ranked = deduplicate_ranked_streams(playable, ctx.expected_episode.is_some());

    ranked.sort_by(|a, b| {
        let a_binge = matches_binge_group(&a.stream, ctx)
            && !a.meta.is_junk
            && !a.meta.is_foreign_only
            && !is_wrong_episode_for_context(&a.meta, ctx)
            && !is_unindexed_season_pack(&a.stream, &a.meta, ctx);
        let b_binge = matches_binge_group(&b.stream, ctx)
            && !b.meta.is_junk
            && !b.meta.is_foreign_only
            && !is_wrong_episode_for_context(&b.meta, ctx)
            && !is_unindexed_season_pack(&b.stream, &b.meta, ctx);
        b.score
            .cmp(&a.score)
            .then_with(|| b_binge.cmp(&a_binge))
            .then_with(|| b.meta.seeders.unwrap_or(0).cmp(&a.meta.seeders.unwrap_or(0)))
            .then_with(|| a.index.cmp(&b.index))
    });

    // Dead-torrent exclusion: exclude 0-seed P2P streams unless 100% of playable streams are 0-seed.
    let live_pool: Vec<&RankedStream> = ranked
        .iter()
        .filter(|x| !is_dead_p2p_torrent(x))
        .collect();
    let live_base: Vec<&RankedStream> = if !live_pool.is_empty() {
        live_pool
    } else {
        ranked.iter().collect()
    };

    // Session blacklist exclusion: exclude failed keys unless 100% of live streams are blacklisted.
    let non_blacklisted: Vec<&RankedStream> = if ctx.blacklisted_keys.is_empty() {
        live_base.clone()
    } else {
        live_base
            .iter()
            .copied()
            .filter(|x| !ctx.blacklisted_keys.contains(&stream_blacklist_key(&x.stream)))
            .collect()
    };
    let base_pool: Vec<&RankedStream> = if !non_blacklisted.is_empty() {
        non_blacklisted
    } else {
        live_base
    };

    let valid_episode_pool: Vec<&RankedStream> = base_pool
        .iter()
        .copied()
        .filter(|x| {
            !is_wrong_episode_for_context(&x.meta, ctx)
                && !is_unindexed_season_pack(&x.stream, &x.meta, ctx)
        })
        .collect();

    let clean_pool: Vec<&RankedStream> = valid_episode_pool
        .iter()
        .copied()
        .filter(|x| !x.meta.is_junk && !x.meta.is_foreign_only)
        .collect();

    let non_foreign_primary_pool: Vec<&RankedStream> = clean_pool
        .iter()
        .copied()
        .filter(|x| !x.meta.is_foreign_primary)
        .collect();

    let best = non_foreign_primary_pool
        .first()
        .copied()
        .or_else(|| clean_pool.first().copied())
        .or_else(|| valid_episode_pool.first().copied())
        .or_else(|| base_pool.first().copied())
        .cloned();

    let active_pool: Vec<&RankedStream> = if !non_foreign_primary_pool.is_empty() {
        non_foreign_primary_pool.clone()
    } else if !clean_pool.is_empty() {
        clean_pool.clone()
    } else if !valid_episode_pool.is_empty() {
        valid_episode_pool.clone()
    } else {
        base_pool.clone()
    };

    let mut fast_sorted = active_pool.clone();
    fast_sorted.sort_by(|a, b| fast_rank_metric(b).cmp(&fast_rank_metric(a)));
    let fastest = fast_sorted.first().copied().cloned();

    let mut quality_sorted = active_pool.clone();
    quality_sorted.sort_by(|a, b| quality_rank_metric(b).cmp(&quality_rank_metric(a)));
    let max_quality = quality_sorted.first().copied().cloned();

    let mut spotlight = Vec::new();
    let mut used_indices = HashSet::new();

    if let Some(ref b) = best {
        spotlight.push(SpotlightPick {
            kind: PickKind::Best,
            stream: b.clone(),
        });
        used_indices.insert(b.index);
    }

    if let Some(ref f) = fastest {
        if !used_indices.contains(&f.index) {
            let best_seeders = best.as_ref().and_then(|b| b.meta.seeders).unwrap_or(0);
            let f_seeders = f.meta.seeders.unwrap_or(0);
            let is_genuinely_fast = f.meta.is_cached
                || f.meta.speed_tier == SpeedTier::InstantHttp
                || f_seeders >= 30
                || (f_seeders as f64) > (best_seeders as f64) * 1.5;
            if is_genuinely_fast {
                spotlight.push(SpotlightPick {
                    kind: PickKind::Fastest,
                    stream: f.clone(),
                });
                used_indices.insert(f.index);
            }
        } else if let Some(ref b) = best {
            if b.meta.is_cached && b.meta.size_mb.map(|mb| mb > 25000.0).unwrap_or(false) {
                if let Some(lighter) = fast_sorted.iter().find(|c| {
                    !used_indices.contains(&c.index)
                        && c.meta.is_cached
                        && c.meta.size_mb.map(|mb| mb <= 15000.0).unwrap_or(false)
                }) {
                    spotlight.push(SpotlightPick {
                        kind: PickKind::Fastest,
                        stream: (*lighter).clone(),
                    });
                    used_indices.insert(lighter.index);
                }
            }
        }
    }

    if let Some(ref mq) = max_quality {
        if !used_indices.contains(&mq.index)
            && (mq.meta.resolution == Resolution::Uhd4k || mq.meta.is_hdr || mq.meta.is_dv)
        {
            spotlight.push(SpotlightPick {
                kind: PickKind::MaxQuality,
                stream: mq.clone(),
            });
            used_indices.insert(mq.index);
        }
    }

    // Diverse 5-candidate failover queue strictly from the highest clean tier
    // (never backfills `is_junk`, `is_foreign_only`, wrong-episode, or unindexed season packs
    // when clean candidates exist!).
    let failover_queue = build_diverse_failover_queue(&active_pool, ctx);

    StreamRankResult {
        ranked,
        external,
        best,
        fastest,
        max_quality,
        spotlight,
        failover_queue,
        hidden_debrid_count,
    }
}

fn offline_download_score(item: &RankedStream, is_episode: bool) -> i32 {
    let m = &item.meta;
    let mut pts: i32 = 0;

    // Resolution: prefer compact 1080p / compact 4K for local storage
    pts += match m.resolution {
        Resolution::Fhd1080 => 28,
        Resolution::Uhd4k => 26,
        Resolution::Hd720 => 14,
        Resolution::Sd480 => 2,
        Resolution::Unknown => 8,
    };

    // Source type: suppress huge Remux unless explicitly picked by the user
    pts += match m.source {
        SourceType::Remux => -45,
        SourceType::CamTs => -60,
        SourceType::WebDl => 8,
        SourceType::BluRay | SourceType::WebRip => 4,
        SourceType::Hdtv => 1,
        SourceType::Unknown => 0,
    };

    // Storage size sweet spot
    if let Some(mb) = m.size_mb {
        let gb = mb / 1024.0;
        if is_episode {
            if (0.4..=2.5).contains(&gb) {
                pts += 14;
            } else if gb > 2.5 && gb <= 4.5 {
                pts += 4;
            } else if gb > 12.0 {
                pts -= 48;
            } else if gb > 6.0 {
                pts -= 25;
            }
        } else if (1.5..=8.0).contains(&gb) {
            pts += 14;
        } else if gb > 8.0 && gb <= 15.0 {
            pts += 4;
        } else if gb > 35.0 {
            pts -= 50;
        } else if gb > 20.0 {
            pts -= 28;
        }
    }

    // Modern efficient codecs save ~50% disk space
    pts += match m.codec.as_deref() {
        Some("HEVC") | Some("AV1") => 6,
        Some("x264") => 2,
        Some("XviD") => -10,
        _ => 0,
    };

    // Avoid DV-only Profile 5 traps in offline picks
    if m.is_dv_only {
        pts -= 10;
    }

    // Availability & download speed
    if m.speed_tier == SpeedTier::InstantHttp || m.is_cached {
        pts += 36;
    } else if let Some(s) = m.seeders {
        if s == 0 {
            pts -= 60;
        } else if s >= 100 {
            pts += 26;
        } else if s >= 40 {
            pts += 18;
        } else if s >= 15 {
            pts += 8;
        } else {
            pts -= 18;
        }
    }

    // Language safety
    if m.has_tr {
        pts += 14;
    }
    if !m.is_foreign_primary && m.foreign_langs.is_empty() {
        pts += 8;
    }
    if m.is_foreign_only {
        pts -= 60;
    } else if m.is_foreign_primary {
        pts -= 24;
    }

    pts
}

/// Selects up to 3 diverse offline download candidates from a [`StreamRankResult`].
///
/// - If `preferred_explicit` is `Some(stream)`, pins it as Candidate #1 (honoring explicit
///   4K / Remux choices) and appends up to 2 compact, distinct-source failover backups.
/// - Otherwise prefers compact 1080p / compact 4K with high seeders or direct HTTP while
///   penalizing oversized files (`> 20 GB` movie / `> 6 GB` episode) and `Remux` releases.
pub fn select_offline_download_candidates(
    rank: &StreamRankResult,
    is_episode: bool,
    preferred_explicit: Option<RankedStream>,
) -> Vec<RankedStream> {
    let playable_clean: Vec<&RankedStream> = rank
        .ranked
        .iter()
        .filter(|x| {
            x.meta.is_playable
                && !x.meta.is_external
                && !x.meta.is_junk
                && !x.meta.is_foreign_only
                && !is_dead_p2p_torrent(x)
        })
        .collect();

    let non_foreign_primary: Vec<&RankedStream> = playable_clean
        .iter()
        .copied()
        .filter(|x| !x.meta.is_foreign_primary)
        .collect();

    let mut pool: Vec<&RankedStream> = if !non_foreign_primary.is_empty() {
        non_foreign_primary
    } else if !playable_clean.is_empty() {
        playable_clean
    } else {
        rank.ranked
            .iter()
            .filter(|x| x.meta.is_playable && !x.meta.is_external)
            .collect()
    };

    pool.sort_by(|a, b| {
        offline_download_score(b, is_episode)
            .cmp(&offline_download_score(a, is_episode))
            .then_with(|| b.score.cmp(&a.score))
            .then_with(|| b.meta.seeders.unwrap_or(0).cmp(&a.meta.seeders.unwrap_or(0)))
            .then_with(|| a.index.cmp(&b.index))
    });

    let mut out: Vec<RankedStream> = Vec::with_capacity(OFFLINE_DOWNLOAD_MAX_CANDIDATES);
    let mut used_keys: HashSet<String> = HashSet::new();
    let mut used_hashes: HashSet<String> = HashSet::new();
    let mut used_hosts: HashSet<String> = HashSet::new();
    let mut used_addons: HashSet<String> = HashSet::new();

    let record_item = |item: &RankedStream,
                       out: &mut Vec<RankedStream>,
                       used_keys: &mut HashSet<String>,
                       used_hashes: &mut HashSet<String>,
                       used_hosts: &mut HashSet<String>,
                       used_addons: &mut HashSet<String>| {
        let key = stream_blacklist_key(&item.stream);
        if used_keys.insert(key) {
            if let Some(h) = stream_hash_lower(item) {
                used_hashes.insert(h);
            }
            if let Some(host) = stream_host_lower(item) {
                used_hosts.insert(host);
            }
            used_addons.insert(stream_addon_key(item));
            out.push(item.clone());
        }
    };

    if let Some(explicit) = preferred_explicit {
        record_item(
            &explicit,
            &mut out,
            &mut used_keys,
            &mut used_hashes,
            &mut used_hosts,
            &mut used_addons,
        );
    }

    if out.is_empty() {
        if let Some(&first) = pool.first() {
            record_item(
                first,
                &mut out,
                &mut used_keys,
                &mut used_hashes,
                &mut used_hosts,
                &mut used_addons,
            );
        }
    }

    // Slot #2: highest offline-scored candidate with distinct hash AND distinct host/addon
    if out.len() < OFFLINE_DOWNLOAD_MAX_CANDIDATES {
        let next = pool
            .iter()
            .copied()
            .find(|c| {
                !used_keys.contains(&stream_blacklist_key(&c.stream))
                    && stream_hash_lower(c).is_none_or(|h| !used_hashes.contains(&h))
                    && (stream_host_lower(c).is_some_and(|h| !used_hosts.contains(&h))
                        || !used_addons.contains(&stream_addon_key(c)))
            })
            .or_else(|| {
                pool.iter().copied().find(|c| {
                    !used_keys.contains(&stream_blacklist_key(&c.stream))
                        && stream_hash_lower(c).is_none_or(|h| !used_hashes.contains(&h))
                })
            });
        if let Some(c) = next {
            record_item(
                c,
                &mut out,
                &mut used_keys,
                &mut used_hashes,
                &mut used_hosts,
                &mut used_addons,
            );
        }
    }

    // Slot #3: fast 1080p/720p safety fallback with distinct hash/host
    if out.len() < OFFLINE_DOWNLOAD_MAX_CANDIDATES {
        let mut fast_fallback: Vec<&RankedStream> = pool
            .iter()
            .copied()
            .filter(|c| {
                !used_keys.contains(&stream_blacklist_key(&c.stream))
                    && matches!(c.meta.resolution, Resolution::Fhd1080 | Resolution::Hd720)
                    && stream_hash_lower(c).is_none_or(|h| !used_hashes.contains(&h))
            })
            .collect();
        fast_fallback.sort_by(|a, b| {
            let a_distinct_host = stream_host_lower(a).is_none_or(|h| !used_hosts.contains(&h));
            let b_distinct_host = stream_host_lower(b).is_none_or(|h| !used_hosts.contains(&h));
            b_distinct_host
                .cmp(&a_distinct_host)
                .then_with(|| fast_rank_metric(b).cmp(&fast_rank_metric(a)))
                .then_with(|| {
                    offline_download_score(b, is_episode)
                        .cmp(&offline_download_score(a, is_episode))
                })
        });
        if let Some(&c) = fast_fallback.first() {
            record_item(
                c,
                &mut out,
                &mut used_keys,
                &mut used_hashes,
                &mut used_hosts,
                &mut used_addons,
            );
        }
    }

    // Backfill up to 3 from distinct hashes, then remaining distinct keys
    for &c in &pool {
        if out.len() >= OFFLINE_DOWNLOAD_MAX_CANDIDATES {
            break;
        }
        if !used_keys.contains(&stream_blacklist_key(&c.stream))
            && stream_hash_lower(c).is_none_or(|h| !used_hashes.contains(&h))
        {
            record_item(
                c,
                &mut out,
                &mut used_keys,
                &mut used_hashes,
                &mut used_hosts,
                &mut used_addons,
            );
        }
    }
    for &c in &pool {
        if out.len() >= OFFLINE_DOWNLOAD_MAX_CANDIDATES {
            break;
        }
        if !used_keys.contains(&stream_blacklist_key(&c.stream)) {
            record_item(
                c,
                &mut out,
                &mut used_keys,
                &mut used_hashes,
                &mut used_hosts,
                &mut used_addons,
            );
        }
    }

    out
}

/// Ranks streams with explicit Debrid visibility control (`include_debrid`).
/// When `include_debrid == false`, every paid Debrid stream matching [`is_debrid_stream`] is
/// excluded from `ranked`, `best`, `fastest`, `max_quality`, `spotlight`, and `failover_queue`,
/// and counted in [`StreamRankResult::hidden_debrid_count`].
pub fn rank_streams_with_options(
    streams: &[RawAddonStream],
    profile: StreamProfile,
    preferred_lang: PreferredLang,
    include_debrid: bool,
) -> StreamRankResult {
    rank_streams_with_context(
        streams,
        profile,
        preferred_lang,
        include_debrid,
        &RankContext::default(),
    )
}

pub fn matches_stream_filter(meta: &StreamMetadata, opts: &StreamFilterOptions) -> bool {
    let query = opts.query.trim().to_ascii_lowercase();
    if meta.is_external {
        if query.is_empty() {
            return true;
        }
        return meta.raw_text.to_ascii_lowercase().contains(&query);
    }

    if opts.clean_only && (meta.is_junk || meta.is_foreign_only || meta.is_foreign_primary) {
        return false;
    }

    match opts.filter {
        StreamFilter::All => {}
        StreamFilter::Uhd4k => {
            if meta.resolution != Resolution::Uhd4k {
                return false;
            }
        }
        StreamFilter::Fhd1080 => {
            if meta.resolution != Resolution::Fhd1080 {
                return false;
            }
        }
        StreamFilter::HdrDv => {
            if !meta.is_dv && !meta.is_hdr {
                return false;
            }
        }
        StreamFilter::TrMulti => {
            if !meta.has_tr && !(meta.is_multi && !meta.is_foreign_primary) {
                return false;
            }
        }
        StreamFilter::Fast50Plus => {
            if !meta.is_cached && meta.seeders.unwrap_or(0) < 50 {
                return false;
            }
        }
        StreamFilter::CachedInstant => {
            if !meta.is_cached {
                return false;
            }
        }
    }

    if !query.is_empty() {
        let hay = format!(
            "{} {} {} {} {} {}",
            meta.raw_text,
            meta.release_group.as_deref().unwrap_or(""),
            meta.source.label(),
            meta.codec.as_deref().unwrap_or(""),
            meta.audio_label.as_deref().unwrap_or(""),
            meta.foreign_langs.join(" ")
        )
        .to_ascii_lowercase();
        if !query.split_whitespace().all(|term| hay.contains(term)) {
            return false;
        }
    }

    true
}

pub fn filter_and_sort_streams(
    result: &StreamRankResult,
    opts: &StreamFilterOptions,
) -> Vec<RankedStream> {
    let mut list: Vec<RankedStream> = result
        .ranked
        .iter()
        .filter(|s| matches_stream_filter(&s.meta, opts))
        .cloned()
        .collect();

    match opts.sort {
        StreamSort::Score => {
            list.sort_by(|a, b| {
                b.score
                    .cmp(&a.score)
                    .then_with(|| b.meta.seeders.unwrap_or(0).cmp(&a.meta.seeders.unwrap_or(0)))
            });
        }
        StreamSort::Default => {
            list.sort_by_key(|a| a.index);
        }
        StreamSort::Seeders => {
            list.sort_by(|a, b| {
                let sa: i64 = if a.meta.is_cached {
                    999_999
                } else {
                    a.meta.seeders.map(i64::from).unwrap_or(-1)
                };
                let sb: i64 = if b.meta.is_cached {
                    999_999
                } else {
                    b.meta.seeders.map(i64::from).unwrap_or(-1)
                };
                sb.cmp(&sa).then_with(|| b.score.cmp(&a.score))
            });
        }
        StreamSort::Quality => {
            list.sort_by(|a, b| {
                b.meta
                    .resolution
                    .rank()
                    .cmp(&a.meta.resolution.rank())
                    .then_with(|| quality_rank_metric(b).cmp(&quality_rank_metric(a)))
                    .then_with(|| b.score.cmp(&a.score))
            });
        }
        StreamSort::SizeAsc => {
            list.sort_by(|a, b| {
                let za = a.meta.size_mb.unwrap_or(f64::INFINITY);
                let zb = b.meta.size_mb.unwrap_or(f64::INFINITY);
                za.partial_cmp(&zb)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.score.cmp(&a.score))
            });
        }
    }

    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tulsa_king_s4e8_fixture() -> Vec<RawAddonStream> {
        vec![
            RawAddonStream {
                addon_id: "peario".into(),
                addon_name: "Peario".into(),
                name: "Peario".into(),
                description: "Watch with your friends\nhttps://peario.xyz".into(),
                external_url: Some("https://peario.xyz".into()),
                is_external_hint: true,
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "czech-4k".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 4k DV | HDR10+".into(),
                description: concat!(
                    "Král Tulsy / Tulsa King 4. série (2026)(CZ/EN)[2160p][HDR10+/DV][HEVC]\n",
                    "Král Tulsy S04E08 Čekání na bouři.mkv\n",
                    "👤 112 💾 1.55 GB ⚙️ EXT\n",
                    "GB / CZ"
                )
                .into(),
                info_hash: Some("1111111111111111111111111111111111111111".into()),
                file_idx: Some(0),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "clean-en-4k".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 4k".into(),
                description: concat!(
                    "Tulsa King (2022) Season 4 S04 (2160p AMZN WEB-DL x265 HEVC 10bit DDP 5.1 Vyndros)\n",
                    "Tulsa.King.S04E08.Storm.Front.2160p.10bit.AMZN.WEB-DL.DDP5.1.HEVC-Vyndros.mkv\n",
                    "👤 154 💾 1.66 GB ⚙️ 1337x"
                )
                .into(),
                info_hash: Some("2222222222222222222222222222222222222222".into()),
                file_idx: Some(0),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "hdr-1080p".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 1080p HDR".into(),
                description: concat!(
                    "Tulsa.King.S04E08.Storm.Front.MULTI.1080p.AMZN.WEB-DL.HLG.HDR.SDR.H264.EAC3-MAXX.mkv\n",
                    "👤 38 💾 1.48 GB ⚙️ EXT\n",
                    "Multi Audio / GB / PL"
                )
                .into(),
                info_hash: Some("3333333333333333333333333333333333333333".into()),
                file_idx: Some(0),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "fastest-1080p".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 1080p".into(),
                description: "Tulsa King S04E08 1080p WEB H264-CAKES\n👤 1258 💾 1.3 GB ⚙️ EZTV".into(),
                info_hash: Some("4444444444444444444444444444444444444444".into()),
                file_idx: Some(0),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "eztv-720p".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 720p".into(),
                description: "Tulsa King S04E08 720p HEVC x265-MeGusta\n👤 245 💾 248.1 MB ⚙️ EZTV".into(),
                info_hash: Some("5555555555555555555555555555555555555555".into()),
                file_idx: Some(0),
                ..Default::default()
            },
        ]
    }

    #[test]
    fn tulsa_king_s4e8_clean_en_4k_beats_czech_4k_and_cakes_wins_fastest() {
        let streams = tulsa_king_s4e8_fixture();
        let res = rank_streams(&streams, StreamProfile::Balanced, PreferredLang::Tr);

        // Peario isolated into external, never ranked or in failover queue
        assert_eq!(res.external.len(), 1);
        assert_eq!(res.external[0].stream.addon_id, "peario");
        assert_eq!(res.external[0].score, 0);
        assert!(res.ranked.iter().all(|r| r.stream.addon_id != "peario"));

        // Verify metadata extraction accuracy (1.66 GB != UK GB!)
        let vyndros = res.ranked.iter().find(|r| r.stream.addon_id == "clean-en-4k").unwrap();
        assert_eq!(vyndros.meta.resolution, Resolution::Uhd4k);
        assert_eq!(vyndros.meta.source, SourceType::WebDl);
        assert_eq!(vyndros.meta.streaming_service.as_deref(), Some("AMZN"));
        assert_eq!(vyndros.meta.release_group.as_deref(), Some("Vyndros"));
        assert_eq!(vyndros.meta.seeders, Some(154));
        assert!(!vyndros.meta.is_foreign_primary);

        let czech = res.ranked.iter().find(|r| r.stream.addon_id == "czech-4k").unwrap();
        assert!(czech.meta.is_dv);
        assert!(czech.meta.is_hdr10_plus);
        assert!(czech.meta.is_foreign_primary);

        let cakes = res.ranked.iter().find(|r| r.stream.addon_id == "fastest-1080p").unwrap();
        assert_eq!(cakes.meta.seeders, Some(1258));
        assert_eq!(cakes.meta.release_group.as_deref(), Some("CAKES"));

        // Clean EN 4K Vyndros MUST beat Czech 4K Král Tulsy by >20 pts & win Best Pick
        assert_eq!(res.best.as_ref().unwrap().stream.addon_id, "clean-en-4k");
        assert!(
            vyndros.score > czech.score + 20,
            "Vyndros ({}) should decisively beat Král Tulsy ({})",
            vyndros.score,
            czech.score
        );

        // 1258-seeder 1080p CAKES MUST win Fastest Pick
        assert_eq!(res.fastest.as_ref().unwrap().stream.addon_id, "fastest-1080p");

        // Fastest profile promotes CAKES to Best Pick
        let fastest_res = rank_streams(&streams, StreamProfile::Fastest, PreferredLang::Tr);
        assert_eq!(fastest_res.best.as_ref().unwrap().stream.addon_id, "fastest-1080p");

        // Failover Queue has all 4 clean non-foreign-primary candidates (cap 5) with Vyndros #1 and zero Czech trap
        assert_eq!(res.failover_queue.len(), 4);
        assert_eq!(res.failover_queue[0].stream.addon_id, "clean-en-4k");
        assert!(res.failover_queue.iter().all(|c| !c.meta.is_foreign_primary));
    }

    #[test]
    fn cached_debrid_tr_and_cam_junk_penalties() {
        let rd_tr = RawAddonStream {
            addon_name: "Torrentio".into(),
            name: "Torrentio [RD+] 4K".into(),
            description: "Movie.2024.2160p.WEB-DL.DDP5.1.Atmos.TURKISH.TR.MULTI-FLUX.mkv\n👤 50 💾 18.2 GB ⚡".into(),
            url: Some("https://rd.example/movie.mkv".into()),
            ..Default::default()
        };
        let cam = RawAddonStream {
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie.2024.1080p.HDCAM.TS.x264.mkv\n👤 900 💾 1.4 GB".into(),
            info_hash: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            ..Default::default()
        };

        let s_rd = score_stream(&rd_tr, StreamProfile::Balanced, PreferredLang::Tr);
        let s_cam = score_stream(&cam, StreamProfile::Balanced, PreferredLang::Tr);
        assert!(s_rd.meta.is_cached);
        assert!(s_rd.meta.has_tr);
        assert!(s_rd.score >= 90, "expected >= 90, got {}", s_rd.score);
        assert!(s_cam.meta.is_junk);
        assert!(s_cam.score <= 35, "expected <= 35, got {}", s_cam.score);
    }

    #[test]
    fn filters_and_sorting_work_accurately() {
        let streams = tulsa_king_s4e8_fixture();
        let res = rank_streams(&streams, StreamProfile::Balanced, PreferredLang::Tr);

        // Clean Only hides Czech Král Tulsy
        let clean_4k = filter_and_sort_streams(
            &res,
            &StreamFilterOptions {
                filter: StreamFilter::Uhd4k,
                clean_only: true,
                query: String::new(),
                sort: StreamSort::Score,
            },
        );
        assert_eq!(clean_4k.len(), 1);
        assert_eq!(clean_4k[0].stream.addon_id, "clean-en-4k");

        // Sort by seeders puts 1258-seeder CAKES first
        let by_seeders = filter_and_sort_streams(
            &res,
            &StreamFilterOptions {
                filter: StreamFilter::All,
                clean_only: false,
                query: String::new(),
                sort: StreamSort::Seeders,
            },
        );
        assert_eq!(by_seeders[0].stream.addon_id, "fastest-1080p");

        // Sort by smallest size puts 248.1 MB MeGusta first
        let by_size = filter_and_sort_streams(
            &res,
            &StreamFilterOptions {
                filter: StreamFilter::All,
                clean_only: false,
                query: String::new(),
                sort: StreamSort::SizeAsc,
            },
        );
        assert_eq!(by_size[0].stream.addon_id, "eztv-720p");
    }

    #[test]
    fn is_debrid_stream_detects_paid_debrid_without_false_positives() {
        let cases_debrid = [
            RawAddonStream {
                addon_name: "Torrentio RD".into(),
                name: "Torrentio 4k".into(),
                description: "Movie.2024.2160p.REMUX.HEVC.mkv\n💾 46.4 GB".into(),
                url: Some("https://torrentio.strem.fun/resolve/realdebrid/KEY/HASH/0/file.mkv".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Torrentio".into(),
                name: "[RD+] Torrentio 4k".into(),
                description: "Movie.2024.2160p.DV.HDR.HEVC.mkv\n💾 18.2 GB".into(),
                url: Some("https://cdn.example/video.mkv".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Torrentio".into(),
                name: "[RD download] Torrentio 1080p".into(),
                description: "Movie.2024.1080p.WEB-DL.mkv\n👤 40 💾 3.1 GB".into(),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Comet".into(),
                name: "[AD+] Comet 1080p".into(),
                description: "Movie.2024.1080p.BluRay.mkv\n💾 10 GB".into(),
                url: Some("https://comet.example/resolve/alldebrid/abc".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "MediaFusion".into(),
                name: "TB+ 4K HDR".into(),
                description: "Movie.2024.2160p.mkv\n💾 14 GB".into(),
                url: Some("https://torbox.app/dl/xyz".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Jackettio".into(),
                name: "[PM+] 1080p".into(),
                description: "Movie.2024.1080p.mkv".into(),
                url: Some("https://jackettio.example/resolve/premiumize/xyz".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "AIOStreams".into(),
                name: "[ED+] 1080p".into(),
                description: "EasyDebrid stream".into(),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "AIOStreams".into(),
                name: "[DL+] 1080p".into(),
                description: "Debrid-Link stream".into(),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "AIOStreams".into(),
                name: "[OC+] 1080p".into(),
                description: "Offcloud stream".into(),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Debrid Search".into(),
                name: "1080p".into(),
                description: "Movie.2024.1080p.mkv".into(),
                url: Some("https://cdn.example/file.mkv".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Comet | ElfHosted".into(),
                name: "[RD⚡] Comet 4K".into(),
                description: "Movie.2024.2160p.DV.HEVC.mkv".into(),
                url: Some("https://comet.elfhosted.com/playback/xyz".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "MediaFusion | ElfHosted".into(),
                name: "MediaFusion\n⏳ TB 1080p".into(),
                description: "Movie.2024.1080p.WEB-DL.mkv".into(),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Debridio".into(),
                name: "4K HDR".into(),
                description: "Movie.2024.2160p.mkv".into(),
                ..Default::default()
            },
        ];

        for s in &cases_debrid {
            let meta = parse_stream_metadata(s);
            assert!(
                is_debrid_stream(s, &meta),
                "Expected debrid detection for addon='{}' name='{}' desc='{}'",
                s.addon_name,
                s.name,
                s.description
            );
        }

        let cases_free = [
            RawAddonStream {
                addon_name: "Torrentio".into(),
                name: "Torrentio 4k".into(),
                description: "The.Lord.of.the.Rings.2001.Extended.2160p.AMZN.WEB-DL.DDP5.1.HDR10+.HEVC-FLUX.mkv\n👤 320 💾 22.4 GB ⚙️ 1337x".into(),
                info_hash: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 1080p".into(),
                description: "Tulsa.King.S04E08.1080p.WEB-DL.DD+5.1.x264-CAKES.mkv\n👤 950 💾 1.3 GB ⚙️ EZTV".into(),
                info_hash: Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "ThePirateBay+".into(),
                name: "TPB+ 1080p".into(),
                description: "Movie.2024.1080p.BluRay.x265-ED.mkv\n👤 140 💾 2.8 GB".into(),
                info_hash: Some("cccccccccccccccccccccccccccccccccccccccc".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "WebStreamr".into(),
                name: "WebStreamr 1080p Direct Stream".into(),
                description: "Movie 2024 1080p MP4".into(),
                url: Some("https://cdn.webstreamr.example/stream/movie-1080p.mp4".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_name: "Nuvio".into(),
                name: "Nuvio 1080p".into(),
                description: "Direct HLS 1080p".into(),
                url: Some("https://nuvio.example/hls/master.m3u8".into()),
                ..Default::default()
            },
        ];

        for s in &cases_free {
            let meta = parse_stream_metadata(s);
            assert!(
                !is_debrid_stream(s, &meta),
                "False positive debrid detection for free stream addon='{}' name='{}'",
                s.addon_name,
                s.name
            );
        }
    }

    #[test]
    fn rank_streams_without_debrid_excludes_rd_ad_tb_and_picks_best_free_p2p() {
        let streams = vec![
            RawAddonStream {
                addon_id: "rd-remux".into(),
                addon_name: "Torrentio RD".into(),
                name: "Torrentio [RD+] 4k".into(),
                description: "Movie.2024.2160p.DV.REMUX.Atmos.HEVC.mkv\n👤 12 💾 46.4 GB".into(),
                url: Some("https://torrentio.strem.fun/resolve/realdebrid/tok/hash/0/m.mkv".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "ad-4k".into(),
                addon_name: "Comet AD".into(),
                name: "[AD+] 4K HDR".into(),
                description: "Movie.2024.2160p.HDR.5.1.HEVC.Multi.mkv\n💾 8.27 GB".into(),
                url: Some("https://comet.example/resolve/alldebrid/tok".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "tb-1080".into(),
                addon_name: "MediaFusion TB".into(),
                name: "TB+ 1080p".into(),
                description: "Movie.2024.1080p.WEB-DL.mkv\n💾 4.1 GB".into(),
                url: Some("https://torbox.app/dl/abc".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "free-p2p-4k".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 4k".into(),
                description: "Movie.2024.2160p.AMZN.WEB-DL.HDR.DDP5.1.HEVC-FLUX.mkv\n👤 240 💾 14.2 GB ⚙️ 1337x".into(),
                info_hash: Some("1111111111111111111111111111111111111111".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "free-p2p-fast".into(),
                addon_name: "Torrentio Lite".into(),
                name: "Torrentio 1080p".into(),
                description: "Movie.2024.1080p.WEB-DL.x264-CAKES.mkv\n👤 1450 💾 2.1 GB ⚙️ YTS".into(),
                info_hash: Some("2222222222222222222222222222222222222222".into()),
                ..Default::default()
            },
            RawAddonStream {
                addon_id: "free-http".into(),
                addon_name: "WebStreamr".into(),
                name: "WebStreamr 1080p".into(),
                description: "Movie 2024 1080p MP4".into(),
                url: Some("https://cdn.webstreamr.example/movie.mp4".into()),
                ..Default::default()
            },
        ];

        // With Debrid enabled (backwards compatible default for rank_streams): RD+ wins Best!
        let with_debrid = rank_streams(&streams, StreamProfile::Balanced, PreferredLang::Tr);
        assert_eq!(with_debrid.hidden_debrid_count, 0);
        assert_eq!(with_debrid.ranked.len(), 6);
        assert_eq!(with_debrid.best.as_ref().unwrap().stream.addon_id, "rd-remux");

        // With Debrid disabled: ALL 3 Debrid items excluded from every output collection!
        // Under Jet-Start Balanced curve, 1450-seed 2.1 GB 1080p beats 240-seed 14.2 GB 4K,
        // while 4K still wins Max4k & max_quality and verified free HTTP wins fastest!
        let free_only =
            rank_streams_with_options(&streams, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert_eq!(free_only.hidden_debrid_count, 3);
        assert_eq!(free_only.ranked.len(), 3);
        assert!(free_only
            .ranked
            .iter()
            .all(|r| !is_debrid_stream(&r.stream, &r.meta)));
        assert_eq!(
            free_only.best.as_ref().unwrap().stream.addon_id,
            "free-p2p-fast"
        );
        assert_eq!(
            free_only.fastest.as_ref().unwrap().stream.addon_id,
            "free-http"
        );
        assert_eq!(
            free_only.max_quality.as_ref().unwrap().stream.addon_id,
            "free-p2p-4k"
        );
        let free_max4k =
            rank_streams_with_options(&streams, StreamProfile::Max4k, PreferredLang::Tr, false);
        assert_eq!(
            free_max4k.best.as_ref().unwrap().stream.addon_id,
            "free-p2p-4k"
        );
        assert!(free_only
            .spotlight
            .iter()
            .all(|p| !is_debrid_stream(&p.stream.stream, &p.stream.meta)));
        assert!(free_only
            .failover_queue
            .iter()
            .all(|f| !is_debrid_stream(&f.stream, &f.meta)));
        assert_eq!(free_only.failover_queue.len(), 3);
    }

    #[test]
    fn fake_http_notices_are_isolated_as_external_and_never_win_direct_http() {
        let shluflix_notice = RawAddonStream {
            addon_id: "shluflix".into(),
            addon_name: "Shluflix".into(),
            name: "Shluflix 1080p".into(),
            description: "Please reinstall Shluflix from the new manifest".into(),
            url: Some("https://shluflix.elfhosted.com/".into()),
            ..Default::default()
        };
        let orion_notice = RawAddonStream {
            addon_id: "orion".into(),
            addon_name: "Orion".into(),
            name: "Orion".into(),
            description: "⚠️ ERROR! Invalid User API Key".into(),
            url: Some("https://github.com/orionoid/stremio-addon".into()),
            ..Default::default()
        };
        let discord_notice = RawAddonStream {
            addon_id: "discord".into(),
            addon_name: "AddonInfo".into(),
            name: "1080p".into(),
            description: "Join our server for updates".into(),
            url: Some("https://discord.gg/aether".into()),
            ..Default::default()
        };
        let bare_root_notice = RawAddonStream {
            addon_id: "root-only".into(),
            addon_name: "WebAddon".into(),
            name: "1080p".into(),
            description: "Movie 2024 1080p".into(),
            url: Some("https://example-addon.org/".into()),
            ..Default::default()
        };
        let real_http = RawAddonStream {
            addon_id: "real-http".into(),
            addon_name: "WebStreamr".into(),
            name: "WebStreamr 1080p".into(),
            description: "Movie 2024 1080p WEB-DL".into(),
            url: Some("https://cdn.webstreamr.example/stream/movie.mp4".into()),
            ..Default::default()
        };

        assert!(is_non_media_notice_stream(
            &shluflix_notice,
            &shluflix_notice.combined_text()
        ));
        assert!(is_non_media_notice_stream(
            &orion_notice,
            &orion_notice.combined_text()
        ));
        assert!(is_non_media_notice_stream(
            &discord_notice,
            &discord_notice.combined_text()
        ));
        assert!(is_non_media_notice_stream(
            &bare_root_notice,
            &bare_root_notice.combined_text()
        ));
        assert!(!is_non_media_notice_stream(
            &real_http,
            &real_http.combined_text()
        ));

        let res = rank_streams_with_options(
            &[
                shluflix_notice,
                orion_notice,
                discord_notice,
                bare_root_notice,
                real_http,
            ],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
        );
        assert_eq!(res.external.len(), 4);
        assert!(res.external.iter().all(|e| e.tier == ScoreTier::External && e.meta.is_external));
        assert_eq!(res.ranked.len(), 1);
        assert_eq!(res.best.as_ref().unwrap().stream.addon_id, "real-http");
        assert_eq!(res.best.as_ref().unwrap().meta.speed_tier, SpeedTier::InstantHttp);
        assert_eq!(
            res.best.as_ref().unwrap().meta.speed_tag_tr().as_deref(),
            Some("Anında HTTP")
        );
    }

    #[test]
    fn canonical_dedup_unions_trackers_and_excludes_dead_zero_seed_torrents() {
        let hash = "abcdef0123456789abcdef0123456789abcdef01";
        let dup_lite = RawAddonStream {
            addon_id: "torrentio-lite".into(),
            addon_name: "Torrentio Lite".into(),
            name: "Torrentio 1080p".into(),
            description: "Show.S01E01.1080p.mkv\n👤 180 💾 1.5 GB".into(),
            info_hash: Some(hash.to_uppercase()),
            file_idx: Some(0),
            sources: vec!["tracker:udp://lite.tracker:6969/announce".into()],
            ..Default::default()
        };
        let dup_full = RawAddonStream {
            addon_id: "torrentio".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Show.S01E01.1080p.AMZN.WEB-DL.DDP5.1.HEVC-FLUX.mkv\n👤 220 💾 1.5 GB ⚙️ 1337x".into(),
            info_hash: Some(hash.to_string()),
            file_idx: Some(0),
            sources: vec![
                "tracker:udp://main.tracker:1337/announce".into(),
                "tracker:udp://lite.tracker:6969/announce".into(),
            ],
            ..Default::default()
        };
        let dead_4k = RawAddonStream {
            addon_id: "dead-4k".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K DV HDR".into(),
            description: "Show.S01E01.2160p.DV.HDR.WEB-DL.Atmos.HEVC-FLUX.mkv\n👤 0 💾 3.5 GB".into(),
            info_hash: Some("9999999999999999999999999999999999999999".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        let res = rank_streams_with_options(
            &[dup_lite, dup_full, dead_4k.clone()],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
        );
        // Duplicates collapsed into 1, dead torrent remains in ranked but excluded from pools/failover
        assert_eq!(res.ranked.len(), 2);
        let winner = res.best.as_ref().expect("best pick");
        assert_eq!(winner.stream.addon_id, "torrentio");
        assert_eq!(winner.meta.seeders, Some(220));
        assert_eq!(winner.stream.sources.len(), 2);
        assert!(winner
            .stream
            .sources
            .iter()
            .any(|s| s.contains("main.tracker")));
        assert!(winner
            .stream
            .sources
            .iter()
            .any(|s| s.contains("lite.tracker")));
        assert_eq!(res.failover_queue.len(), 1);
        assert_eq!(res.failover_queue[0].stream.addon_id, "torrentio");
        assert_ne!(res.max_quality.as_ref().unwrap().stream.addon_id, "dead-4k");

        // Fallback when 100% of playable streams have 0 seeders
        let all_dead = rank_streams_with_options(
            &[dead_4k],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
        );
        assert_eq!(all_dead.best.as_ref().unwrap().stream.addon_id, "dead-4k");
        assert_eq!(all_dead.failover_queue.len(), 1);
    }

    #[test]
    fn no_debrid_jet_start_crushes_4k_remux_low_seed_below_fast_1080p_and_classifies_speed_tiers() {
        let slow_remux = RawAddonStream {
            addon_id: "remux-trap".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K DV HDR".into(),
            description: "Movie.2024.2160p.UHD.BluRay.REMUX.DV.HDR.TrueHD.Atmos.HEVC-FraMeSToR.mkv\n👤 12 💾 42.0 GB".into(),
            info_hash: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let fast_1080p = RawAddonStream {
            addon_id: "jet-1080p".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie.2024.1080p.WEB-DL.DDP5.1.H264-FLUX.mkv\n👤 400 💾 1.5 GB".into(),
            info_hash: Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        let balanced = rank_streams_with_options(
            &[slow_remux.clone(), fast_1080p.clone()],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
        );
        let fast_scored = balanced
            .ranked
            .iter()
            .find(|r| r.stream.addon_id == "jet-1080p")
            .unwrap();
        let remux_scored = balanced
            .ranked
            .iter()
            .find(|r| r.stream.addon_id == "remux-trap")
            .unwrap();

        assert!(
            fast_scored.score >= 95,
            "1080p WEB-DL 1.5 GB 400 seeds should score near 100, got {}",
            fast_scored.score
        );
        assert!(
            remux_scored.score <= 15,
            "4K Remux 42 GB 12 seeds must be crushed under Balanced no-debrid, got {}",
            remux_scored.score
        );
        assert_eq!(balanced.best.as_ref().unwrap().stream.addon_id, "jet-1080p");
        assert_eq!(fast_scored.meta.speed_tier, SpeedTier::Jet);
        assert_eq!(fast_scored.meta.speed_tag_tr().as_deref(), Some("Jet · 400 seed"));
        assert_eq!(remux_scored.meta.speed_tier, SpeedTier::Slow);
        assert_eq!(remux_scored.meta.speed_tag_tr().as_deref(), Some("Yavaş · 12 seed"));

        // Max4k profile still prioritizes the 4K Remux over 1080p
        let max4k = rank_streams_with_options(
            &[slow_remux, fast_1080p],
            StreamProfile::Max4k,
            PreferredLang::Tr,
            false,
        );
        assert_eq!(max4k.best.as_ref().unwrap().stream.addon_id, "remux-trap");

        // Verify all SpeedTier boundaries & Turkish labels
        assert_eq!(classify_speed_tier(true, None, None), SpeedTier::InstantHttp);
        assert_eq!(classify_speed_tier(false, Some(250), Some(10240.0)), SpeedTier::Jet);
        assert_eq!(classify_speed_tier(false, Some(120), Some(2048.0)), SpeedTier::Jet);
        assert_eq!(classify_speed_tier(false, Some(60), Some(4096.0)), SpeedTier::Fast);
        assert_eq!(classify_speed_tier(false, Some(20), Some(4096.0)), SpeedTier::Moderate);
        assert_eq!(classify_speed_tier(false, Some(12), Some(4096.0)), SpeedTier::Slow);
        assert_eq!(classify_speed_tier(false, Some(0), Some(4096.0)), SpeedTier::Unknown);

        let fast_meta = StreamMetadata {
            seeders: Some(85),
            speed_tier: SpeedTier::Fast,
            ..Default::default()
        };
        assert_eq!(fast_meta.speed_tag_tr().as_deref(), Some("Hızlı · 85 seed"));

        let mod_meta = StreamMetadata {
            seeders: Some(30),
            speed_tier: SpeedTier::Moderate,
            ..Default::default()
        };
        assert_eq!(mod_meta.speed_tag_tr().as_deref(), Some("Orta · 30 seed"));

        let unk_meta = StreamMetadata::default();
        assert_eq!(unk_meta.speed_tag_tr(), None);
    }

    #[test]
    fn dot_delimited_foreign_tags_single_parens_multi_trap_and_best_pool_alignment() {
        let dot_rus = RawAddonStream {
            addon_id: "dot-rus".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Movie.2024.2160p.WEB-DL.RUS.MVO.HEVC.mkv\n👤 500 💾 4.2 GB ⚙️ MegaPeer".into(),
            info_hash: Some("1000000000000000000000000000000000000001".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let dot_cz = RawAddonStream {
            addon_id: "dot-cz".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie.2024.1080p.CZ.WEB-DL.x264.mkv\n👤 400 💾 2.1 GB".into(),
            info_hash: Some("1000000000000000000000000000000000000002".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let single_paren_fr = RawAddonStream {
            addon_id: "paren-fr".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie (2024) (FR) 1080p VFF WEB-DL.mkv\n👤 350 💾 2.0 GB".into(),
            info_hash: Some("1000000000000000000000000000000000000003".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let bracket_rus = RawAddonStream {
            addon_id: "bracket-rus".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie 2024 [RUS] 1080p WEB-DL.mkv\n👤 300 💾 2.0 GB ⚙️ RuTor".into(),
            info_hash: Some("1000000000000000000000000000000000000004".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let multi_fr_no_en = RawAddonStream {
            addon_id: "multi-fr".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Movie.2024.MULTI.2160p.WEB-DL.HEVC.mkv\n🇫🇷\n👤 600 💾 4.0 GB".into(),
            info_hash: Some("1000000000000000000000000000000000000005".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let clean_720p_en = RawAddonStream {
            addon_id: "clean-720".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 720p".into(),
            description: "The.Office.UK.2024.720p.WEB-DL.x264-FLUX.ts\n👤 80 💾 900 MB".into(),
            info_hash: Some("1000000000000000000000000000000000000006".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let safe_uk_title = RawAddonStream {
            addon_id: "office-uk".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "The Office (UK) S01E01 1080p WEB-DL x264.mkv\n👤 120 💾 1.4 GB".into(),
            info_hash: Some("1000000000000000000000000000000000000007".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        let s_rus = score_stream_with_options(0, &dot_rus, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(s_rus.meta.is_foreign_only);
        assert!(s_rus.meta.foreign_langs.contains(&"RU".to_string()));
        assert!(s_rus.score <= 35, "foreign-only must be capped <= 35, got {}", s_rus.score);

        let s_cz = score_stream_with_options(1, &dot_cz, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(s_cz.meta.is_foreign_only);
        assert!(s_cz.meta.foreign_langs.contains(&"CZ".to_string()));
        assert!(s_cz.score <= 35);

        let s_fr = score_stream_with_options(2, &single_paren_fr, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(s_fr.meta.is_foreign_only);
        assert!(s_fr.meta.foreign_langs.contains(&"FR".to_string()));

        let s_br = score_stream_with_options(3, &bracket_rus, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(s_br.meta.is_foreign_only);
        assert!(s_br.meta.foreign_langs.contains(&"RU".to_string()));

        // MULTI without EN/TR MUST remain is_foreign_primary == true!
        let s_mfr = score_stream_with_options(4, &multi_fr_no_en, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(s_mfr.meta.is_multi);
        assert!(s_mfr.meta.is_foreign_primary);

        // `.ts` extension and `(UK)` title MUST NOT false-trigger junk or foreign!
        let s_720 = score_stream_with_options(5, &clean_720p_en, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(!s_720.meta.is_junk, ".ts extension must not false-trigger TS junk");
        assert!(!s_720.meta.is_foreign_primary);
        let s_uk = score_stream_with_options(6, &safe_uk_title, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert!(!s_uk.meta.is_foreign_primary, "(UK) title must not false-trigger Ukrainian");
        assert!(s_uk.meta.foreign_langs.is_empty());

        // `best` MUST pick clean stream over `MULTI 🇫🇷` foreign-primary & match `failover_queue[0]`
        let res = rank_streams_with_options(
            &[dot_rus, dot_cz, single_paren_fr, bracket_rus, multi_fr_no_en, clean_720p_en],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
        );
        assert_eq!(res.best.as_ref().unwrap().stream.addon_id, "clean-720");
        assert_eq!(res.failover_queue.len(), 1);
        assert_eq!(res.failover_queue[0].stream.addon_id, "clean-720");
    }

    #[test]
    fn season_pack_unindexed_wrong_episode_dedup_and_binge_group_affinity() {
        let shared_hash = "2000000000000000000000000000000000000001";
        let unindexed_pack = RawAddonStream {
            addon_id: "pack-none".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Severance.S02.COMPLETE.2160p.ATVP.WEB-DL.DDP5.1.DV.HEVC-FLUX\n👤 900 💾 38.0 GB".into(),
            info_hash: Some("2000000000000000000000000000000000000099".into()),
            file_idx: None,
            ..Default::default()
        };
        let wrong_ep = RawAddonStream {
            addon_id: "wrong-ep".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Severance.S02E03.1080p.ATVP.WEB-DL.DDP5.1.HEVC-FLUX.mkv\n👤 1200 💾 2.0 GB".into(),
            info_hash: Some("2000000000000000000000000000000000000088".into()),
            file_idx: Some(2),
            ..Default::default()
        };
        let dup_unindexed = RawAddonStream {
            addon_id: "dup-none".into(),
            addon_name: "Comet".into(),
            name: "Comet 1080p".into(),
            description: "Severance.S02E04.1080p.WEB-DL.x264-NTb.mkv\n👤 250 💾 1.8 GB".into(),
            info_hash: Some(shared_hash.into()),
            file_idx: None,
            sources: vec!["tracker:udp://extra.tracker:6969".into()],
            ..Default::default()
        };
        let dup_indexed = RawAddonStream {
            addon_id: "dup-idx".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Severance.S02E01-E10.1080p.WEB-DL\nSeverance.S02E04.1080p.WEB-DL.x264-NTb.mkv\n👤 210 💾 1.8 GB".into(),
            info_hash: Some(shared_hash.into()),
            file_idx: Some(3),
            binge_group: Some("torrentio|1080p|NTb".into()),
            sources: vec!["tracker:udp://main.tracker:1337".into()],
            ..Default::default()
        };
        let peer_ep = RawAddonStream {
            addon_id: "peer-ep".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Severance.S02E04.1080p.WEB-DL.x264-CAKES.mkv\n👤 240 💾 1.8 GB".into(),
            info_hash: Some("2000000000000000000000000000000000000002".into()),
            file_idx: Some(0),
            binge_group: Some("torrentio|1080p|CAKES".into()),
            ..Default::default()
        };

        let ctx = RankContext {
            expected_season: Some(2),
            expected_episode: Some(4),
            prefer_binge_group: Some("torrentio|1080p|NTb".into()),
            blacklisted_keys: HashSet::new(),
        };

        let res = rank_streams_with_context(
            &[unindexed_pack, wrong_ep, dup_unindexed, dup_indexed, peer_ep],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
            &ctx,
        );

        // Same-hash dedup collapsed `dup_unindexed` into `dup_indexed` keeping `file_idx == Some(3)` and unioning trackers
        let indexed_entry = res
            .ranked
            .iter()
            .find(|r| r.stream.addon_id == "dup-idx")
            .expect("indexed duplicate survived");
        assert_eq!(indexed_entry.stream.file_idx, Some(3));
        assert!(res.ranked.iter().all(|r| r.stream.addon_id != "dup-none"));
        assert_eq!(indexed_entry.stream.sources.len(), 2);

        // Binge-group affinity (+10) promotes `dup-idx` (210 seeds) over `peer-ep` (240 seeds)
        assert_eq!(res.best.as_ref().unwrap().stream.addon_id, "dup-idx");

        // Unindexed season pack & wrong episode are heavily penalized and excluded from failover_queue
        let pack_scored = res.ranked.iter().find(|r| r.stream.addon_id == "pack-none").unwrap();
        let wrong_scored = res.ranked.iter().find(|r| r.stream.addon_id == "wrong-ep").unwrap();
        assert!(pack_scored.score <= 35, "unindexed season pack score={}", pack_scored.score);
        assert!(wrong_scored.score <= 35, "wrong episode score={}", wrong_scored.score);
        assert_eq!(res.failover_queue.len(), 2);
        assert!(res
            .failover_queue
            .iter()
            .all(|f| f.stream.addon_id != "pack-none" && f.stream.addon_id != "wrong-ep"));
    }

    #[test]
    fn empty_streams_fake_http_error_videos_and_expanded_cam_junk_are_blocked() {
        let empty_stream = RawAddonStream {
            addon_id: "empty".into(),
            addon_name: "BrokenAddon".into(),
            name: "1080p".into(),
            description: "Dropped ytId stream".into(),
            ..Default::default()
        };
        let error_mp4 = RawAddonStream {
            addon_id: "err-mp4".into(),
            addon_name: "Addon".into(),
            name: "1080p".into(),
            description: "Movie 2024 1080p".into(),
            url: Some("https://cdn.example/static/invalid_key.mp4?x=1".into()),
            ..Default::default()
        };
        let php_page = RawAddonStream {
            addon_id: "php".into(),
            addon_name: "Addon".into(),
            name: "1080p".into(),
            description: "Movie 2024 1080p".into(),
            url: Some("https://stream.example/watch.php?id=55".into()),
            ..Default::default()
        };
        let yt_host = RawAddonStream {
            addon_id: "yt".into(),
            addon_name: "Trailers".into(),
            name: "1080p".into(),
            description: "Movie 2024 Trailer".into(),
            url: Some("https://youtu.be/dQw4w9WgXcQ".into()),
            ..Default::default()
        };
        let rate_limited = RawAddonStream {
            addon_id: "rl".into(),
            addon_name: "WebAddon".into(),
            name: "1080p".into(),
            description: "Rate limit exceeded, please wait".into(),
            url: Some("https://cdn.example/video/12345.mp4".into()),
            ..Default::default()
        };
        let junk_1xbet = RawAddonStream {
            addon_id: "junk-bet".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie.2024.1080p.WEB-TS.1XBET.Clean.Audio.mkv\n👤 800 💾 1.9 GB".into(),
            info_hash: Some("3000000000000000000000000000000000000001".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let clean_stream = RawAddonStream {
            addon_id: "good".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Movie.2024.1080p.WEB-DL.DDP5.1.HEVC-FLUX.mkv\n👤 200 💾 2.4 GB".into(),
            info_hash: Some("3000000000000000000000000000000000000002".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        assert!(!parse_stream_metadata(&empty_stream).is_playable);
        assert!(is_non_media_notice_stream(&error_mp4, &error_mp4.combined_text()));
        assert!(is_non_media_notice_stream(&php_page, &php_page.combined_text()));
        assert!(is_non_media_notice_stream(&yt_host, &yt_host.combined_text()));
        assert!(is_non_media_notice_stream(&rate_limited, &rate_limited.combined_text()));
        assert!(parse_stream_metadata(&junk_1xbet).is_junk);

        let res = rank_streams_with_options(
            &[
                empty_stream,
                error_mp4,
                php_page,
                yt_host,
                rate_limited,
                junk_1xbet,
                clean_stream,
            ],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
        );
        assert_eq!(res.best.as_ref().unwrap().stream.addon_id, "good");
        // NEVER backfill `is_junk` into failover_queue when clean streams exist!
        assert_eq!(res.failover_queue.len(), 1);
        assert_eq!(res.failover_queue[0].stream.addon_id, "good");
    }

    #[test]
    fn diverse_five_candidate_failover_and_session_blacklist_exclusion() {
        let s1_tio_4k = RawAddonStream {
            addon_id: "torrentio".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Dune.2024.2160p.AMZN.WEB-DL.DV.HDR.Atmos.HEVC-FLUX.mkv\n👤 420 💾 8.5 GB".into(),
            info_hash: Some("4000000000000000000000000000000000000001".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let s2_tio_4k_b = RawAddonStream {
            addon_id: "torrentio".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Dune.2024.2160p.WEB-DL.HDR.DDP5.1.HEVC-NTb.mkv\n👤 310 💾 9.0 GB".into(),
            info_hash: Some("4000000000000000000000000000000000000002".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let s3_web_http = RawAddonStream {
            addon_id: "webstreamr".into(),
            addon_name: "WebStreamr".into(),
            name: "WebStreamr 1080p".into(),
            description: "Dune 2024 1080p WEB-DL".into(),
            url: Some("https://cdn1.webstreamr.example/dune-1080p.mp4".into()),
            ..Default::default()
        };
        let s4_jet_1080 = RawAddonStream {
            addon_id: "torrentio".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Dune.2024.1080p.WEB-DL.x264-CAKES.mkv\n👤 1600 💾 2.2 GB".into(),
            info_hash: Some("4000000000000000000000000000000000000004".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let s5_comet_1080 = RawAddonStream {
            addon_id: "comet".into(),
            addon_name: "Comet".into(),
            name: "Comet 1080p".into(),
            description: "Dune.2024.1080p.BluRay.x265-SYNCOPY.mkv\n👤 350 💾 3.8 GB".into(),
            info_hash: Some("4000000000000000000000000000000000000005".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let s6_mf_720 = RawAddonStream {
            addon_id: "mediafusion".into(),
            addon_name: "MediaFusion".into(),
            name: "MediaFusion 720p".into(),
            description: "Dune.2024.720p.WEB-DL.x264-SPARKS.mkv\n👤 280 💾 1.1 GB".into(),
            info_hash: Some("4000000000000000000000000000000000000006".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        // Verify canonical stream_blacklist_key formatting
        assert_eq!(
            stream_blacklist_key(&s1_tio_4k),
            "hash:4000000000000000000000000000000000000001:0"
        );
        assert_eq!(
            stream_blacklist_key(&s3_web_http),
            "url:https://cdn1.webstreamr.example/dune-1080p.mp4"
        );
        let mut auto_idx_stream = s1_tio_4k.clone();
        auto_idx_stream.file_idx = None;
        assert_eq!(
            stream_blacklist_key(&auto_idx_stream),
            "hash:4000000000000000000000000000000000000001:auto"
        );

        let all = vec![s1_tio_4k.clone(), s2_tio_4k_b, s3_web_http.clone(), s4_jet_1080, s5_comet_1080, s6_mf_720];
        let res = rank_streams_with_options(&all, StreamProfile::Balanced, PreferredLang::Tr, false);
        assert_eq!(res.failover_queue.len(), FAILOVER_MAX_CANDIDATES);
        assert_eq!(res.failover_queue.len(), 5);
        // Slot #1 matches `best`, and Slot #2 is a different addon or alternate transport from Slot #1!
        assert_eq!(
            stream_blacklist_key(&res.failover_queue[0].stream),
            stream_blacklist_key(&res.best.as_ref().unwrap().stream)
        );
        assert!(
            is_http_transport(&res.failover_queue[1]) != is_http_transport(&res.failover_queue[0])
                || stream_addon_key(&res.failover_queue[1]) != stream_addon_key(&res.failover_queue[0]),
            "slot #2 must diversify addon or transport from slot #1"
        );

        // Session blacklist excludes the previously winning stream from best & failover_queue
        let mut bl = HashSet::new();
        let failed_key = stream_blacklist_key(&res.best.as_ref().unwrap().stream);
        bl.insert(failed_key.clone());
        let ctx_bl = RankContext {
            blacklisted_keys: bl,
            ..Default::default()
        };
        let res_bl = rank_streams_with_context(
            &all,
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
            &ctx_bl,
        );
        assert_ne!(
            stream_blacklist_key(&res_bl.best.as_ref().unwrap().stream),
            failed_key
        );
        assert!(res_bl
            .failover_queue
            .iter()
            .all(|f| stream_blacklist_key(&f.stream) != failed_key));
        assert_eq!(res_bl.failover_queue.len(), 5);

        // If 100% of streams are blacklisted, falls back gracefully instead of returning None
        let all_keys: HashSet<String> = all.iter().map(stream_blacklist_key).collect();
        let res_all_bl = rank_streams_with_context(
            &all,
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
            &RankContext {
                blacklisted_keys: all_keys,
                ..Default::default()
            },
        );
        assert!(res_all_bl.best.is_some());
        assert_eq!(res_all_bl.failover_queue.len(), 5);
    }

    #[test]
    fn has_magnet_url_handles_non_ascii_utf8_without_panicking() {
        // Multi-byte UTF-8 where byte index 7 falls inside a 2-byte Turkish char ('ğ' at bytes 6..8)
        let turkish_url = RawAddonStream {
            url: Some("Şöhreğ://stream.example/film.mkv".into()),
            ..Default::default()
        };
        assert!(!has_magnet_url(&turkish_url));

        let emoji_url = RawAddonStream {
            url: Some("🎬🔥📺test".into()),
            ..Default::default()
        };
        assert!(!has_magnet_url(&emoji_url));

        let valid_magnet = RawAddonStream {
            url: Some("  MAGNET:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567".into()),
            ..Default::default()
        };
        assert!(has_magnet_url(&valid_magnet));

        let short_url = RawAddonStream {
            url: Some("şık".into()),
            ..Default::default()
        };
        assert!(!has_magnet_url(&short_url));
    }

    #[test]
    fn select_offline_download_candidates_prefers_compact_penalizes_remux_and_pins_explicit() {
        let huge_remux = RawAddonStream {
            addon_id: "tio-remux".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Dune.2024.2160p.UHD.BluRay.REMUX.HDR.Atmos.HEVC-FraMeSToR.mkv\n220 seeds 62.0 GB".into(),
            info_hash: Some("5000000000000000000000000000000000000001".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let huge_4k = RawAddonStream {
            addon_id: "tio-huge-4k".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Dune.2024.2160p.WEB-DL.HDR.HEVC-FLUX.mkv\n190 seeds 26.0 GB".into(),
            info_hash: Some("5000000000000000000000000000000000000002".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let compact_1080 = RawAddonStream {
            addon_id: "tio-1080".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Dune.2024.1080p.WEB-DL.DDP5.1.HEVC-NTb.mkv\n320 seeds 3.2 GB".into(),
            info_hash: Some("5000000000000000000000000000000000000003".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let direct_http = RawAddonStream {
            addon_id: "webstreamr".into(),
            addon_name: "WebStreamr".into(),
            name: "WebStreamr 1080p".into(),
            description: "Dune 2024 1080p WEB-DL HEVC\n2.8 GB".into(),
            url: Some("https://cdn.webstreamr.example/dune-1080p.mp4".into()),
            ..Default::default()
        };
        let compact_720 = RawAddonStream {
            addon_id: "comet-720".into(),
            addon_name: "Comet".into(),
            name: "Comet 720p".into(),
            description: "Dune.2024.720p.WEB-DL.HEVC-CAKES.mkv\n410 seeds 1.6 GB".into(),
            info_hash: Some("5000000000000000000000000000000000000005".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        let rank = rank_streams_with_options(
            &[huge_remux, huge_4k, compact_1080, direct_http, compact_720],
            StreamProfile::Max4k,
            PreferredLang::Tr,
            false,
        );

        // Auto-select for movie: skips 62 GB Remux & 26 GB 4K, returns 3 diverse compact picks!
        let picks = select_offline_download_candidates(&rank, false, None);
        assert_eq!(picks.len(), 3);
        assert!(
            picks.iter().all(|p| p.stream.addon_id != "tio-remux"),
            "62 GB Remux must not be auto-selected when compact streams exist: {:?}",
            picks.iter().map(|p| &p.stream.addon_id).collect::<Vec<_>>()
        );
        assert_eq!(picks[0].stream.addon_id, "webstreamr");
        assert_eq!(picks[1].stream.addon_id, "tio-1080");

        // Explicit user pick pins Remux as #1 and still supplies 2 compact backups
        let remux_ranked = rank
            .ranked
            .iter()
            .find(|r| r.stream.addon_id == "tio-remux")
            .cloned()
            .expect("remux present");
        let explicit_picks =
            select_offline_download_candidates(&rank, false, Some(remux_ranked));
        assert_eq!(explicit_picks.len(), 3);
        assert_eq!(explicit_picks[0].stream.addon_id, "tio-remux");
        assert_ne!(explicit_picks[1].stream.addon_id, "tio-remux");
        assert_ne!(explicit_picks[2].stream.addon_id, "tio-remux");

        // Episode check: > 6 GB episode penalized vs compact 1.4 GB 1080p episode
        let bloated_ep = RawAddonStream {
            addon_id: "ep-8gb".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: "Show.S01E01.2160p.WEB-DL.HEVC.mkv\n200 seeds 8.2 GB".into(),
            info_hash: Some("5000000000000000000000000000000000000011".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let compact_ep = RawAddonStream {
            addon_id: "ep-1gb".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 1080p".into(),
            description: "Show.S01E01.1080p.WEB-DL.HEVC.mkv\n180 seeds 1.4 GB".into(),
            info_hash: Some("5000000000000000000000000000000000000012".into()),
            file_idx: Some(0),
            ..Default::default()
        };
        let ep_rank = rank_streams_with_options(
            &[bloated_ep, compact_ep],
            StreamProfile::Max4k,
            PreferredLang::Tr,
            false,
        );
        let ep_picks = select_offline_download_candidates(&ep_rank, true, None);
        assert_eq!(ep_picks[0].stream.addon_id, "ep-1gb");
    }

    #[test]
    fn dv_profile5_vs_hybrid_and_codec_hevc_h264_av1_xvid_scoring() {
        let mk_stream = |id: &str, desc: &str, hash: &str| RawAddonStream {
            addon_id: id.into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            description: desc.into(),
            info_hash: Some(hash.into()),
            file_idx: Some(0),
            ..Default::default()
        };

        let dv_hybrid = mk_stream(
            "dv-hybrid",
            "Movie.2024.2160p.WEB-DL.DV.HDR10.HEVC-FLUX.mkv\n200 seeds 8.0 GB",
            "6000000000000000000000000000000000000001",
        );
        let hdr10 = mk_stream(
            "hdr10",
            "Movie.2024.2160p.WEB-DL.HDR10.HEVC-FLUX.mkv\n200 seeds 8.0 GB",
            "6000000000000000000000000000000000000002",
        );
        let dv_only = mk_stream(
            "dv-only",
            "Movie.2024.2160p.WEB-DL.DV.HEVC-FLUX.mkv\n200 seeds 8.0 GB",
            "6000000000000000000000000000000000000003",
        );
        let dv_p5_explicit = mk_stream(
            "dv-p5",
            "Movie.2024.2160p.WEB-DL.DV.P5.HDR.HEVC-FLUX.mkv\n200 seeds 8.0 GB",
            "6000000000000000000000000000000000000004",
        );

        for profile in [StreamProfile::Balanced, StreamProfile::Fastest] {
            let s_hyb = score_stream_with_options(0, &dv_hybrid, profile, PreferredLang::Tr, false);
            let s_hdr = score_stream_with_options(1, &hdr10, profile, PreferredLang::Tr, false);
            let s_dvo = score_stream_with_options(2, &dv_only, profile, PreferredLang::Tr, false);
            let s_p5 = score_stream_with_options(3, &dv_p5_explicit, profile, PreferredLang::Tr, false);

            assert!(s_hyb.meta.is_dv_hybrid && !s_hyb.meta.is_dv_only);
            assert!(!s_hdr.meta.is_dv_hybrid && !s_hdr.meta.is_dv_only);
            assert!(s_dvo.meta.is_dv_only && !s_dvo.meta.is_dv_hybrid);
            assert!(s_p5.meta.is_dv_only && !s_p5.meta.is_dv_hybrid);

            assert!(
                s_hyb.breakdown.hdr_codec > s_hdr.breakdown.hdr_codec
                    && s_hdr.breakdown.hdr_codec > s_dvo.breakdown.hdr_codec
                    && s_hdr.breakdown.hdr_codec > s_p5.breakdown.hdr_codec,
                "expected DV+HDR10 ({}) > HDR10 ({}) > DV-only ({}) / P5 ({}) on {profile:?}",
                s_hyb.breakdown.hdr_codec,
                s_hdr.breakdown.hdr_codec,
                s_dvo.breakdown.hdr_codec,
                s_p5.breakdown.hdr_codec
            );
        }

        // Codec ordering: HEVC (+2) > H264 (+1) > AV1 (+1 Max4k, 0 Fastest/Balanced) > XviD (-3)
        let hevc = mk_stream(
            "hevc",
            "Movie.2024.1080p.WEB-DL.HEVC.mkv\n100 seeds 2.0 GB",
            "6000000000000000000000000000000000000010",
        );
        let h264 = mk_stream(
            "h264",
            "Movie.2024.1080p.WEB-DL.H264.mkv\n100 seeds 2.0 GB",
            "6000000000000000000000000000000000000011",
        );
        let av1 = mk_stream(
            "av1",
            "Movie.2024.1080p.WEB-DL.AV1.10bit.mkv\n100 seeds 2.0 GB",
            "6000000000000000000000000000000000000012",
        );
        let xvid = mk_stream(
            "xvid",
            "Movie.2024.1080p.WEB-DL.XviD.avi\n100 seeds 2.0 GB",
            "6000000000000000000000000000000000000013",
        );

        let f_hevc = score_stream_with_options(0, &hevc, StreamProfile::Fastest, PreferredLang::Tr, false);
        let f_h264 = score_stream_with_options(1, &h264, StreamProfile::Fastest, PreferredLang::Tr, false);
        let f_av1 = score_stream_with_options(2, &av1, StreamProfile::Fastest, PreferredLang::Tr, false);
        let f_xvid = score_stream_with_options(3, &xvid, StreamProfile::Fastest, PreferredLang::Tr, false);
        assert_eq!(f_hevc.breakdown.hdr_codec, 2);
        assert_eq!(f_h264.breakdown.hdr_codec, 1);
        assert_eq!(f_av1.breakdown.hdr_codec, 0);
        assert_eq!(f_xvid.breakdown.hdr_codec, -3);

        let m_av1 = score_stream_with_options(2, &av1, StreamProfile::Max4k, PreferredLang::Tr, false);
        assert_eq!(m_av1.breakdown.hdr_codec, 1);
    }

    #[test]
    fn magnet_info_hash_anime_batch_packs_and_wrong_season_standalone_packs_are_rejected() {
        let magnet_batch = RawAddonStream {
            addon_id: "mag-batch".into(),
            addon_name: "Nyaa".into(),
            name: "1080p".into(),
            description: "Frieren [Batch] 01-28 1080p HEVC\n900 seeds 18.0 GB".into(),
            url: Some(
                "magnet:?xt=urn:btih:7000000000000000000000000000000000000001&dn=Frieren".into(),
            ),
            file_idx: None,
            ..Default::default()
        };
        let magnet_tilde_batch = RawAddonStream {
            addon_id: "mag-tilde".into(),
            addon_name: "Nyaa".into(),
            name: "1080p".into(),
            description: "Anime (01~24) E01-E24 1080p WEB-DL\n600 seeds 9.5 GB".into(),
            url: Some(
                "magnet:?xt=urn:btih:7000000000000000000000000000000000000002&dn=Anime".into(),
            ),
            file_idx: None,
            ..Default::default()
        };
        let all_seasons_pack = RawAddonStream {
            addon_id: "all-seasons".into(),
            addon_name: "Torrentio".into(),
            name: "1080p".into(),
            description: "Show S01 to S05 All Seasons 1080p WEB-DL\n700 seeds 45.0 GB".into(),
            info_hash: Some("7000000000000000000000000000000000000003".into()),
            file_idx: None,
            ..Default::default()
        };
        // Indexed pack (`file_idx: Some(2)`) but WRONG season (`S01` when requesting `S02E03`)!
        let wrong_season_indexed = RawAddonStream {
            addon_id: "wrong-s01".into(),
            addon_name: "Torrentio".into(),
            name: "1080p".into(),
            description: "Severance.S01.Complete.1080p.ATVP.WEB-DL.HEVC\n850 seeds 11.0 GB".into(),
            info_hash: Some("7000000000000000000000000000000000000004".into()),
            file_idx: Some(2),
            ..Default::default()
        };
        let correct_ep = RawAddonStream {
            addon_id: "good-s02e03".into(),
            addon_name: "Torrentio".into(),
            name: "1080p".into(),
            description: "Severance.S02E03.1080p.ATVP.WEB-DL.HEVC-FLUX.mkv\n160 seeds 1.8 GB".into(),
            info_hash: Some("7000000000000000000000000000000000000005".into()),
            file_idx: Some(0),
            ..Default::default()
        };

        assert!(has_info_hash(&magnet_batch));
        assert!(has_info_hash(&magnet_tilde_batch));
        let wrong_meta = parse_stream_metadata(&wrong_season_indexed);
        assert_eq!(wrong_meta.season, Some(1));
        assert_eq!(wrong_meta.episode, None);

        let ctx = RankContext {
            expected_season: Some(2),
            expected_episode: Some(3),
            prefer_binge_group: None,
            blacklisted_keys: HashSet::new(),
        };

        let res = rank_streams_with_context(
            &[
                magnet_batch,
                magnet_tilde_batch,
                all_seasons_pack,
                wrong_season_indexed,
                correct_ep,
            ],
            StreamProfile::Balanced,
            PreferredLang::Tr,
            false,
            &ctx,
        );

        assert_eq!(res.best.as_ref().unwrap().stream.addon_id, "good-s02e03");
        assert_eq!(res.failover_queue.len(), 1);
        assert_eq!(res.failover_queue[0].stream.addon_id, "good-s02e03");
        for rejected_id in ["mag-batch", "mag-tilde", "all-seasons", "wrong-s01"] {
            let item = res
                .ranked
                .iter()
                .find(|r| r.stream.addon_id == rejected_id)
                .expect("rejected stream present in ranked");
            assert!(
                item.score <= 35,
                "{rejected_id} must be rejected with score <= 35, got {}",
                item.score
            );
        }
    }
}
