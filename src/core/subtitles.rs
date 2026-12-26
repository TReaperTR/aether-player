use anyhow::{anyhow, Context, Result};
use encoding_rs::WINDOWS_1254;
use futures::future::join_all;
use parking_lot::RwLock;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::api::stremio::{fetch_json_single_url_resilient, InstalledAddon};
use crate::core::config::{app_data_dir, PreferredLang};

pub const OPENSUBTITLES_V3_BASE: &str = "https://opensubtitles-v3.strem.io/subtitles";
pub const SUBTITLEDB_CFG_B64: &str = "eyJsIjpbInRyIiwiZW4iXSwiaCI6ImluY2x1ZGUiLCJuIjo1MH0";
pub const YIFYSUBTITLES_PRIMARY_HOST: &str = "yifysubtitles.ch";
pub const YIFYSUBTITLES_FALLBACK_HOST: &str = "yifysubtitles.org";
pub const GESTDOWN_API_BASE: &str = "https://api.gestdown.info";
pub const THEINTRODB_V4_BASE: &str = "https://api.theintrodb.org/v4/media";
pub const ANISKIP_V2_BASE: &str = "https://api.aniskip.com/v2/skip-times";

pub const MAX_SUBTITLE_RAW_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SUBTITLE_DECOMPRESSED_BYTES: usize = 16 * 1024 * 1024;

const SUB_SEARCH_CACHE_TTL_SECS: u64 = 120;
const SUB_SEARCH_CACHE_MAX_ENTRIES: usize = 64;
const SUB_FPS_MAP_MAX_ENTRIES: usize = 4096;
const USER_SUBTITLE_ADDON_LIMIT: usize = 8;

const BROWSER_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const AETHER_SUB_USER_AGENT: &str = concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"));

/// Returns `%TEMP%\aether-gpui-subs\` (created automatically) where translated / decoded `.vtt`
/// files are stored for direct `libmpv` `sub-add` loading.
pub fn subtitle_cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("aether-gpui-subs");
    let _ = fs::create_dir_all(&dir);
    dir
}

// ============================================================================
// HOISTED COMPILED REGEXES (ZERO PER-CANDIDATE RECOMPILATION)
// ============================================================================

struct SubRegexes {
    ext_strip: Regex,
    bracket_group: Regex,
    strip_bracket: Regex,
    hyphen_group: Regex,
    se_only: Regex,
    group_lang_suffix: Regex,
    res_2160: Regex,
    res_1080: Regex,
    res_720: Regex,
    res_480: Regex,
    src_remux: Regex,
    src_bluray: Regex,
    src_webdl: Regex,
    src_webrip: Regex,
    src_hdtv: Regex,
    src_dvdrip: Regex,
    src_cam: Regex,
    src_web_loose: Regex,
    svc_amzn: Regex,
    svc_nf: Regex,
    svc_dsnp: Regex,
    svc_atvp: Regex,
    svc_hmax: Regex,
    svc_pcok: Regex,
    svc_hulu: Regex,
    svc_pmtp: Regex,
    se_pattern: Regex,
    x_pattern: Regex,
    is_sdh: Regex,
    is_forced: Regex,
    is_repack: Regex,
    ed_directors_cut: Regex,
    ed_final_cut: Regex,
    ed_extended: Regex,
    ed_unrated: Regex,
    ed_uncut: Regex,
    ed_theatrical: Regex,
    ed_imax: Regex,
    ed_remastered: Regex,
    ts_srt_vtt: Regex,
    ts_ass: Regex,
    ass_tag: Regex,
    microdvd_line: Regex,
    microdvd_tag: Regex,
    subviewer_timing: Regex,
    subviewer_br: Regex,
    yify_row: Regex,
    yify_lang: Regex,
    yify_link: Regex,
    yify_rating: Regex,
    html_tag: Regex,
    title_cut: Regex,
    sdb_url_id: Regex,
    trailing_year_paren: Regex,
}

static SUB_RE: OnceLock<SubRegexes> = OnceLock::new();

fn sub_re() -> &'static SubRegexes {
    SUB_RE.get_or_init(|| SubRegexes {
        ext_strip: Regex::new(
            r"(?i)\.(mkv|mp4|avi|mov|m4v|webm|ts|srt|vtt|ass|ssa|sub|idx|zip|gz)$",
        )
        .unwrap(),
        bracket_group: Regex::new(r"\[([A-Za-z0-9._-]{2,20})\]\s*$").unwrap(),
        strip_bracket: Regex::new(r"\s*\[[^\]]*\]\s*$").unwrap(),
        hyphen_group: Regex::new(r"(?i)-([A-Za-z0-9]{2,18})(?:\.(?:srt|vtt|ass|mkv|mp4))?$")
            .unwrap(),
        se_only: Regex::new(r"(?i)^s\d+[eb]\d+$").unwrap(),
        group_lang_suffix: Regex::new(
            r"(?i)(?:[-._\s]+(?:tr|tur|turkish|en|eng|english|forced|hi|sdh|cc))+$",
        )
        .unwrap(),
        res_2160: Regex::new(r"(?i)\b(2160p|4k|uhd)\b").unwrap(),
        res_1080: Regex::new(r"(?i)\b(1080p|fhd)\b").unwrap(),
        res_720: Regex::new(r"(?i)\b720p\b").unwrap(),
        res_480: Regex::new(r"(?i)\b(480p|576p)\b").unwrap(),
        src_remux: Regex::new(r"(?i)\b(remux|bdremux)\b").unwrap(),
        src_bluray: Regex::new(r"(?i)\b(blu-?ray|bdrip|brrip)\b").unwrap(),
        src_webdl: Regex::new(r"(?i)\b(web-?dl|webdl)\b").unwrap(),
        src_webrip: Regex::new(r"(?i)\b(web-?rip|webrip)\b").unwrap(),
        src_hdtv: Regex::new(r"(?i)\b(hdtv|pdtv|sdtv|dsr)\b").unwrap(),
        src_dvdrip: Regex::new(r"(?i)\b(dvdrip|dvd-?rip)\b").unwrap(),
        src_cam: Regex::new(r"(?i)\b(hdcam|cam|telesync|hdts|ts|scr|screener)\b").unwrap(),
        src_web_loose: Regex::new(r"(?i)(?:^|[.\s_-])web(?:[.\s_-]|$)").unwrap(),
        svc_amzn: Regex::new(r"(?i)\b(amzn|amazon)\b").unwrap(),
        svc_nf: Regex::new(r"(?i)\b(nf|netflix)\b").unwrap(),
        svc_dsnp: Regex::new(r"(?i)\b(dsnp|disney\+?|dsny)\b").unwrap(),
        svc_atvp: Regex::new(r"(?i)\b(atvp|appletv\+?|aptv)\b").unwrap(),
        svc_hmax: Regex::new(r"(?i)\b(hmax|hbomax)\b").unwrap(),
        svc_pcok: Regex::new(r"(?i)\b(pcok|peacock)\b").unwrap(),
        svc_hulu: Regex::new(r"(?i)\bhulu\b").unwrap(),
        svc_pmtp: Regex::new(r"(?i)\b(pmtp|paramount\+?)\b").unwrap(),
        se_pattern: Regex::new(r"(?i)(?:^|[^a-z0-9])S(\d{1,2})[ ._-]?[EB](\d{1,3})(?:[^a-z0-9]|$)")
            .unwrap(),
        x_pattern: Regex::new(r"(?i)(?:^|[^a-z0-9])(\d{1,2})x(\d{1,3})(?:[^a-z0-9]|$)").unwrap(),
        is_sdh: Regex::new(
            r"(?i)(?:^|[.\s_\-\[\(])(sdh|hi|hearing[\s._-]?impaired)(?:[.\s_\-\]\)]|$)",
        )
        .unwrap(),
        is_forced: Regex::new(
            r"(?i)(?:^|[.\s_\-\[\(])(forced|foreign[\s._-]?only)(?:[.\s_\-\]\)]|$)",
        )
        .unwrap(),
        is_repack: Regex::new(r"(?i)(?:^|[.\s_\-\[\(])(repack|proper)(?:[.\s_\-\]\)]|$)").unwrap(),
        ed_directors_cut: Regex::new(r"(?i)\bdirector'?s?[\s._-]*cut\b").unwrap(),
        ed_final_cut: Regex::new(r"(?i)\bfinal[\s._-]*cut\b").unwrap(),
        ed_extended: Regex::new(
            r"(?i)\b(?:extended(?:[\s._-]*(?:cut|edition))?|ext[\s._-]*cut)\b",
        )
        .unwrap(),
        ed_unrated: Regex::new(r"(?i)\bunrated\b").unwrap(),
        ed_uncut: Regex::new(r"(?i)\buncut\b").unwrap(),
        ed_theatrical: Regex::new(r"(?i)\btheatrical(?:[\s._-]*(?:cut|edition))?\b").unwrap(),
        ed_imax: Regex::new(r"(?i)\bimax\b").unwrap(),
        ed_remastered: Regex::new(r"(?i)\bremastered\b").unwrap(),
        ts_srt_vtt: Regex::new(r"^(?:(\d{1,2}):)?(\d{1,2}):(\d{1,2})(?:[.,](\d{1,3}))?$").unwrap(),
        ts_ass: Regex::new(r"^(\d+):(\d{1,2}):(\d{1,2})(?:[.,](\d{1,3}))?$").unwrap(),
        ass_tag: Regex::new(r"\{\\[^}]*\}").unwrap(),
        microdvd_line: Regex::new(r"^\{(\d+)\}\{(\d+)\}(.*)$").unwrap(),
        microdvd_tag: Regex::new(r"(?i)\{[a-z]:[^}]*\}").unwrap(),
        subviewer_timing: Regex::new(
            r"^(\d{1,2}:\d{2}:\d{2}[.,]\d{1,3})\s*,\s*(\d{1,2}:\d{2}:\d{2}[.,]\d{1,3})$",
        )
        .unwrap(),
        subviewer_br: Regex::new(r"(?i)\[br\]").unwrap(),
        yify_row: Regex::new(r#"(?is)<tr\s+data-id="([^"]+)"[^>]*>(.*?)</tr>"#).unwrap(),
        yify_lang: Regex::new(r#"(?is)<span\s+class="sub-lang">([^<]+)</span>"#).unwrap(),
        yify_link: Regex::new(r#"(?is)<a\s+href="(/subtitles/([^"]+))"[^>]*>(.*?)</a>"#).unwrap(),
        yify_rating: Regex::new(
            r#"(?is)<td\s+class="rating-cell"[^>]*>.*?<span[^>]*>(-?\d+)</span>"#,
        )
        .unwrap(),
        html_tag: Regex::new(r"(?s)<[^>]+>").unwrap(),
        title_cut: Regex::new(
            r"(?i)(?:^|[.\s_-])(?:S\d{1,2}[ ._-]?[EB]\d{1,3}|\d{1,2}x\d{1,3}|(?:19|20)\d{2}|2160p|1080p|720p|480p|web-?dl|web-?rip|blu-?ray|hdtv|dvdrip|remux)(?:[.\s_-]|$)",
        )
        .unwrap(),
        sdb_url_id: Regex::new(r"(?i)/s/(\d+)\.(?:vtt|srt)").unwrap(),
        trailing_year_paren: Regex::new(r"\s*\((?:19|20)\d{2}\)\s*$").unwrap(),
    })
}

// ============================================================================
// IN-MEMORY METADATA REGISTRIES (FPS & SEARCH CACHE)
// ============================================================================

static SUB_FPS_MILLI_MAP: OnceLock<RwLock<HashMap<String, u32>>> = OnceLock::new();
static SUB_SEARCH_CACHE: OnceLock<RwLock<HashMap<String, (Instant, Vec<SubtitleCandidate>)>>> =
    OnceLock::new();

fn fps_milli_map() -> &'static RwLock<HashMap<String, u32>> {
    SUB_FPS_MILLI_MAP.get_or_init(|| RwLock::new(HashMap::new()))
}

fn search_cache() -> &'static RwLock<HashMap<String, (Instant, Vec<SubtitleCandidate>)>> {
    SUB_SEARCH_CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Registers a parsed subtitle frame rate (in milli-FPS, e.g. `23976`, `24000`, `25000`)
/// against a normalized subtitle URL so scoring & UI badges can query it cleanly.
pub fn register_candidate_fps_milli(url: &str, fps_milli: u32) {
    if !(10_000..=120_000).contains(&fps_milli) {
        return;
    }
    let key = url.trim().to_ascii_lowercase();
    if key.is_empty() {
        return;
    }
    let mut map = fps_milli_map().write();
    if map.len() >= SUB_FPS_MAP_MAX_ENTRIES && !map.contains_key(&key) {
        map.clear();
    }
    map.insert(key, fps_milli);
}

/// Looks up the parsed frame rate (in milli-FPS) associated with a subtitle URL, if known.
pub fn lookup_candidate_fps_milli(url: &str) -> Option<u32> {
    let key = url.trim().to_ascii_lowercase();
    if key.is_empty() {
        return None;
    }
    fps_milli_map().read().get(&key).copied()
}

/// Clears the in-memory subtitle search cache (e.g. for forced internet rescans or tests).
pub fn clear_subtitle_search_cache() {
    search_cache().write().clear();
}

/// Formats a milli-FPS value (e.g. `23976` -> `"23.976 fps"`, `25000` -> `"25 fps"`).
pub fn format_fps_milli_label(fps_milli: u32) -> String {
    if fps_milli % 1000 == 0 {
        format!("{} fps", fps_milli / 1000)
    } else if fps_milli % 10 == 0 {
        format!("{:.2} fps", f64::from(fps_milli) / 1000.0)
    } else {
        format!("{:.3} fps", f64::from(fps_milli) / 1000.0)
    }
}

fn format_fps_milli_reason(fps_milli: u32) -> String {
    if fps_milli % 1000 == 0 {
        format!("{}fps", fps_milli / 1000)
    } else if fps_milli % 10 == 0 {
        format!("{:.2}fps", f64::from(fps_milli) / 1000.0)
    } else {
        format!("{:.3}fps", f64::from(fps_milli) / 1000.0)
    }
}

/// Infers a required HTTP `Referer` header from known subtitle download URLs
/// (for example YIFYSubtitles `/subtitle/{slug}.zip` requires `/subtitles/{slug}`).
pub fn infer_subtitle_referer(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.ends_with("yifysubtitles.ch") || host.ends_with("yifysubtitles.org") {
        let path = parsed.path();
        if let Some(rest) = path.strip_prefix("/subtitle/") {
            let slug = rest.strip_suffix(".zip").unwrap_or(rest).trim_matches('/');
            if !slug.is_empty() {
                return Some(format!("{}://{}/subtitles/{slug}", parsed.scheme(), host));
            }
        }
    }
    None
}

/// Detects fake addon error subtitle URLs (such as misconfigured SubSource `error_api_key_missing`).
pub fn is_fake_error_subtitle_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    low.contains("/error-subtitle/")
        || low.contains("error_api_key_missing")
        || low.contains("error-api-key")
        || low.ends_with("/error.srt")
        || low.ends_with("/error.vtt")
}

// ============================================================================
// PUBLIC MODELS
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchTier {
    Exact,
    High,
    Mid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct VideoMatchContext {
    pub media_type: String,
    pub imdb_id: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub release_name: String,
    pub release_group: Option<String>,
}

impl VideoMatchContext {
    pub fn stremio_sub_path(&self) -> String {
        let is_series = self.media_type.eq_ignore_ascii_case("series")
            && self.season.is_some()
            && self.episode.is_some();
        let encoded_id = urlencoding::encode(self.imdb_id.trim());
        if is_series {
            format!(
                "series/{}:{}:{}.json",
                encoded_id,
                self.season.unwrap(),
                self.episode.unwrap()
            )
        } else {
            format!("movie/{encoded_id}.json")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleCandidate {
    pub id: String,
    pub url: String,
    pub lang: String,
    pub lang_code: String,
    pub label: String,
    pub source: String,
    pub movie_release_name: Option<String>,
    pub subtitle_file_name: Option<String>,
    pub release_group: Option<String>,
    pub encoding: Option<String>,
    pub downloads: u32,
    pub hearing_impaired: bool,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub match_score: u8,
    pub match_tier: MatchTier,
    pub match_reasons: Vec<String>,
    pub is_forced: bool,
    pub is_sdh: bool,
}

impl SubtitleCandidate {
    /// Returns the known subtitle frame rate in milli-FPS (e.g. `23976`, `25000`), if reported.
    pub fn fps_milli(&self) -> Option<u32> {
        lookup_candidate_fps_milli(&self.url)
    }

    /// Returns a compact human-readable FPS badge label (e.g. `"23.976 fps"`), if known.
    pub fn fps_label(&self) -> Option<String> {
        self.fps_milli().map(format_fps_milli_label)
    }

    /// Returns the inferred HTTP `Referer` required for downloading this subtitle, if any.
    pub fn referer(&self) -> Option<String> {
        infer_subtitle_referer(&self.url)
    }
}

#[derive(Debug, Clone)]
pub struct SubtitleSearchOptions {
    pub preferred_lang: PreferredLang,
    pub video_fps: Option<f64>,
    pub title_hint: Option<String>,
    pub bypass_cache: bool,
}

impl Default for SubtitleSearchOptions {
    fn default() -> Self {
        Self {
            preferred_lang: PreferredLang::Tr,
            video_fps: None,
            title_hint: None,
            bypass_cache: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ValidatedSubtitle {
    pub vtt_path: PathBuf,
    pub cue_count: usize,
    pub span_sec: f64,
    pub last_cue_end_sec: f64,
    pub looks_forced: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleCue {
    pub start_sec: f64,
    pub end_sec: f64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct TranslatedSubtitleResult {
    pub vtt_path: PathBuf,
    pub dual_vtt_path: Option<PathBuf>,
    pub cues_tr: Vec<SubtitleCue>,
    pub cues_en: Vec<SubtitleCue>,
    pub from_cache: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipSegmentKind {
    Recap,
    Intro,
    Credits,
    Preview,
}

impl SkipSegmentKind {
    pub fn label_tr(self) -> &'static str {
        match self {
            SkipSegmentKind::Recap => "Özeti Atla",
            SkipSegmentKind::Intro => "İntroyu Atla",
            SkipSegmentKind::Credits => "Jeneriği Atla",
            SkipSegmentKind::Preview => "Fragmanı Atla",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            SkipSegmentKind::Recap => "Skip Recap",
            SkipSegmentKind::Intro => "Skip Intro",
            SkipSegmentKind::Credits => "Skip Credits",
            SkipSegmentKind::Preview => "Skip Preview",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkipSegment {
    pub id: String,
    pub kind: SkipSegmentKind,
    pub start_sec: f64,
    pub end_sec: f64,
    pub is_end_credits: bool,
}

// ============================================================================
// LANGUAGE NORMALIZATION & RELEASE-GROUP MATCH SCORER (0..=100)
// ============================================================================

pub fn normalize_lang(code: &str) -> String {
    let raw = code.trim().to_ascii_lowercase().replace('_', "-");
    if raw.is_empty() {
        return "und".to_string();
    }
    let mapped = |k: &str| -> Option<&'static str> {
        match k {
            "tr" | "tur" | "turkish" | "türkçe" | "turkce" | "tr-tr" => Some("tr"),
            "en" | "eng" | "english" | "ingilizce" | "en-us" | "en-gb" | "en-au" => Some("en"),
            "de" | "ger" | "deu" | "german" => Some("de"),
            "fr" | "fre" | "fra" | "french" => Some("fr"),
            "es" | "spa" | "spanish" | "es-la" | "es-es" => Some("es"),
            "it" | "ita" | "italian" => Some("it"),
            "pt" | "por" | "portuguese" | "pt-br" | "pob" => Some("pt"),
            "ru" | "rus" | "russian" => Some("ru"),
            "ar" | "ara" | "arabic" => Some("ar"),
            "ja" | "jpn" | "japanese" => Some("ja"),
            "ko" | "kor" | "korean" => Some("ko"),
            "zh" | "chi" | "zho" | "chinese" => Some("zh"),
            "nl" | "dut" | "nld" | "dutch" => Some("nl"),
            "pl" | "pol" | "polish" => Some("pl"),
            "cs" | "cze" | "ces" | "czech" => Some("cs"),
            "ro" | "rum" | "ron" | "romanian" => Some("ro"),
            "el" | "gre" | "ell" | "greek" => Some("el"),
            "sv" | "swe" | "swedish" => Some("sv"),
            "hi" | "hin" | "hindi" => Some("hi"),
            "uk" | "ukr" | "ukrainian" => Some("uk"),
            "bg" | "bul" | "bulgarian" => Some("bg"),
            "hu" | "hun" | "hungarian" => Some("hu"),
            _ => None,
        }
    };
    if let Some(m) = mapped(&raw) {
        return m.to_string();
    }
    let prefix = raw.split('-').next().unwrap_or("");
    if let Some(m) = mapped(prefix) {
        return m.to_string();
    }
    if (2..=3).contains(&prefix.len()) && prefix.chars().all(|c| c.is_ascii_alphabetic()) {
        return prefix.to_string();
    }
    "und".to_string()
}

const KNOWN_RELEASE_GROUPS: &[&str] = &[
    "vyndros", "cakes", "megusta", "flux", "ntb", "ntg", "yts", "yify", "psa", "sparks", "rarbg",
    "rartv", "tgx", "galaxytv", "galaxyrg", "eztv", "ethel", "successfulcrab", "syncopy", "glhf",
    "framestor", "epsilon", "cmrg", "monolith", "playweb", "playbd", "noscreens", "fgt", "evo",
    "bamboozle", "cinefeel", "drones", "geckos", "grym", "ion10", "ion265", "kittens", "lama",
    "megapeer", "mteam", "peculate", "qxr", "rmteam", "rovers", "shift", "shortbrehd", "strife",
    "tbs", "tepes", "tigole", "trollhd", "utr", "vxt", "w4f", "worldmkv", "bhdstudio", "hallowed",
    "lol", "dimension", "killers", "fleet", "deflate", "inflate", "ggez", "edith", "phoenix",
    "skgtv", "lazycunts", "nogrp", "d3g", "maxx", "kebab", "edhd", "x0r", "zer0", "asiimov",
    "ctrlhd", "orpheus", "reward",
];

const NON_SUB_GROUP_TOKENS: &[&str] = &[
    "dl", "rip", "hd", "uhd", "fhd", "hdr", "hdr10", "hdr10plus", "dv", "dovi", "264", "265",
    "x264", "x265", "h264", "h265", "hevc", "av1", "avc", "xvid", "10bit", "8bit", "web", "webdl",
    "webrip", "bluray", "bdrip", "brrip", "remux", "hdtv", "pdtv", "dvdrip", "eng", "english",
    "tur", "turkish", "tr", "en", "sdh", "hi", "cc", "forced", "repack", "proper", "ddp", "ddp5",
    "dd5", "dd", "atmos", "aac", "ac3", "eac3", "dts", "dtshd", "truehd", "multi", "dual", "sub",
    "subs", "srt", "vtt", "ass", "mkv", "mp4", "avi", "2160p", "1080p", "720p", "480p", "4k",
    "amzn", "nf", "dsnp", "atvp", "hmax", "pcok", "hulu", "pmtp", "max", "ma", "complete",
    "extended", "uncut", "unrated", "imax", "theatrical", "remastered", "edition", "directors",
    "final",
];

#[derive(Debug, Clone, Default)]
pub struct ReleaseTokens {
    pub tokens: Vec<String>,
    pub group: Option<String>,
    pub source: Option<String>,
    pub service: Option<String>,
    pub resolution: Option<String>,
    pub edition: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub is_sdh: bool,
    pub is_forced: bool,
    pub is_repack: bool,
}

fn sub_extract_group(cleaned: &str, explicit: Option<&str>) -> Option<String> {
    let re = sub_re();
    if let Some(eg) = explicit {
        let trimmed = eg.trim();
        let no_ext = re.ext_strip.replace(trimmed, "");
        let stripped = re.group_lang_suffix.replace(no_ext.trim(), "");
        let norm: String = stripped
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if norm.len() >= 2
            && !NON_SUB_GROUP_TOKENS.contains(&norm.as_str())
            && !norm.chars().all(|c| c.is_ascii_digit())
            && !re.se_only.is_match(&norm)
        {
            return Some(norm);
        }
    }

    if let Some(caps) = re.bracket_group.captures(cleaned) {
        let raw_bracket = re.group_lang_suffix.replace(&caps[1], "");
        let cand: String = raw_bracket
            .to_ascii_lowercase()
            .split('.')
            .next()
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if cand.len() >= 2 && !NON_SUB_GROUP_TOKENS.contains(&cand.as_str()) {
            return Some(cand);
        }
    }

    let without_brackets = re.strip_bracket.replace(cleaned, "");
    let without_suffixes = re
        .group_lang_suffix
        .replace(without_brackets.trim(), "")
        .trim()
        .to_string();

    if let Some(caps) = re.hyphen_group.captures(&without_suffixes) {
        let cand = caps[1].to_ascii_lowercase();
        let is_se = re.se_only.is_match(&cand);
        if !NON_SUB_GROUP_TOKENS.contains(&cand.as_str())
            && !cand.chars().all(|c| c.is_ascii_digit())
            && !is_se
        {
            return Some(cand);
        }
    }

    let lower_tokens: Vec<String> = cleaned
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    for g in KNOWN_RELEASE_GROUPS {
        if lower_tokens.iter().any(|t| t == g) {
            return Some((*g).to_string());
        }
    }
    None
}

pub fn tokenize_release(
    raw: &str,
    explicit_group: Option<&str>,
    explicit_season: Option<u32>,
    explicit_episode: Option<u32>,
) -> ReleaseTokens {
    let re = sub_re();
    let cleaned = re.ext_strip.replace(raw.trim(), "").trim().to_string();

    let resolution = if re.res_2160.is_match(&cleaned) {
        Some("2160p".to_string())
    } else if re.res_1080.is_match(&cleaned) {
        Some("1080p".to_string())
    } else if re.res_720.is_match(&cleaned) {
        Some("720p".to_string())
    } else if re.res_480.is_match(&cleaned) {
        Some("480p".to_string())
    } else {
        None
    };

    let source = if re.src_remux.is_match(&cleaned) {
        Some("remux".to_string())
    } else if re.src_bluray.is_match(&cleaned) {
        Some("bluray".to_string())
    } else if re.src_webdl.is_match(&cleaned) {
        Some("web-dl".to_string())
    } else if re.src_webrip.is_match(&cleaned) {
        Some("webrip".to_string())
    } else if re.src_hdtv.is_match(&cleaned) {
        Some("hdtv".to_string())
    } else if re.src_dvdrip.is_match(&cleaned) {
        Some("dvdrip".to_string())
    } else if re.src_cam.is_match(&cleaned) {
        Some("cam".to_string())
    } else if re.src_web_loose.is_match(&cleaned) {
        Some("web-dl".to_string())
    } else {
        None
    };

    let service = if re.svc_amzn.is_match(&cleaned) {
        Some("amzn".to_string())
    } else if re.svc_nf.is_match(&cleaned) {
        Some("nf".to_string())
    } else if re.svc_dsnp.is_match(&cleaned) {
        Some("dsnp".to_string())
    } else if re.svc_atvp.is_match(&cleaned) {
        Some("atvp".to_string())
    } else if re.svc_hmax.is_match(&cleaned) {
        Some("hmax".to_string())
    } else if re.svc_pcok.is_match(&cleaned) {
        Some("pcok".to_string())
    } else if re.svc_hulu.is_match(&cleaned) {
        Some("hulu".to_string())
    } else if re.svc_pmtp.is_match(&cleaned) {
        Some("pmtp".to_string())
    } else {
        None
    };

    let mut season = explicit_season.filter(|&s| s > 0);
    let mut episode = explicit_episode.filter(|&e| e > 0);
    // ALWAYS parse SxxExx / Turkish SxxBxx / NxNN from filename/release name —
    // filename episode markers override potentially mis-tagged API metadata.
    if let Some(c) = re
        .se_pattern
        .captures(&cleaned)
        .or_else(|| re.x_pattern.captures(&cleaned))
    {
        if let (Some(ps), Some(pe)) = (
            c[1].parse::<u32>().ok().filter(|&v| v > 0),
            c[2].parse::<u32>().ok().filter(|&v| v > 0),
        ) {
            season = Some(ps);
            episode = Some(pe);
        }
    }

    let is_sdh = re.is_sdh.is_match(&cleaned);
    let is_forced = re.is_forced.is_match(&cleaned);
    let is_repack = re.is_repack.is_match(&cleaned);
    let edition = if re.ed_directors_cut.is_match(&cleaned) {
        Some("directors_cut".to_string())
    } else if re.ed_final_cut.is_match(&cleaned) {
        Some("final_cut".to_string())
    } else if re.ed_extended.is_match(&cleaned) {
        Some("extended".to_string())
    } else if re.ed_unrated.is_match(&cleaned) {
        Some("unrated".to_string())
    } else if re.ed_uncut.is_match(&cleaned) {
        Some("uncut".to_string())
    } else if re.ed_theatrical.is_match(&cleaned) {
        Some("theatrical".to_string())
    } else if re.ed_imax.is_match(&cleaned) {
        Some("imax".to_string())
    } else if re.ed_remastered.is_match(&cleaned) {
        Some("remastered".to_string())
    } else {
        None
    };
    let group = sub_extract_group(&cleaned, explicit_group);

    let tokens = cleaned
        .to_ascii_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() >= 2)
        .map(String::from)
        .collect();

    ReleaseTokens {
        tokens,
        group,
        source,
        service,
        resolution,
        edition,
        season,
        episode,
        is_sdh,
        is_forced,
        is_repack,
    }
}

pub fn score_subtitle_candidate(
    video: &VideoMatchContext,
    sub: &mut SubtitleCandidate,
    prefer_sdh: bool,
) {
    score_subtitle_candidate_with_fps(video, sub, prefer_sdh, None, None);
}

/// Scores a `SubtitleCandidate` against `VideoMatchContext` with optional video & subtitle FPS
/// matching (`+8` if `|diff| <= 0.08`, `-28` if `|diff| >= 0.5`).
/// If `sub_fps_milli` is `None`, automatically consults `lookup_candidate_fps_milli(&sub.url)`.
pub fn score_subtitle_candidate_with_fps(
    video: &VideoMatchContext,
    sub: &mut SubtitleCandidate,
    prefer_sdh: bool,
    video_fps: Option<f64>,
    sub_fps_milli: Option<u32>,
) {
    let v_tok = tokenize_release(
        &video.release_name,
        video.release_group.as_deref(),
        video.season,
        video.episode,
    );

    // Put `subtitle_file_name` before `movie_release_name` so episode markers (`S04E07` / `S04B07`)
    // in the actual subtitle file always take precedence over season-level release tags.
    let sub_text = [
        sub.subtitle_file_name.as_deref().unwrap_or(""),
        sub.movie_release_name.as_deref().unwrap_or(""),
        sub.release_group.as_deref().unwrap_or(""),
        &sub.label,
    ]
    .join(" ");
    let s_tok = tokenize_release(
        &sub_text,
        sub.release_group.as_deref(),
        sub.season,
        sub.episode,
    );

    sub.lang_code = normalize_lang(&sub.lang);
    sub.is_sdh = sub.hearing_impaired || s_tok.is_sdh;
    sub.is_forced = s_tok.is_forced;

    let has_sub_signals = s_tok.group.is_some()
        || s_tok.source.is_some()
        || s_tok.service.is_some()
        || s_tok.resolution.is_some()
        || s_tok.edition.is_some();
    let has_video_signals = v_tok.group.is_some()
        || v_tok.source.is_some()
        || v_tok.service.is_some()
        || v_tok.resolution.is_some()
        || v_tok.edition.is_some();

    let mut reasons = Vec::new();
    let mut score: i32;
    let mut wrong_episode = false;

    let v_s = video.season.or(v_tok.season);
    let v_e = video.episode.or(v_tok.episode);

    if !has_sub_signals {
        // Metadata-less candidates (e.g. TheSubtitleDB) must never outrank metadata-rich OSv3
        // candidates when the video has known release metadata.
        score = if has_video_signals { 34 } else { 52 };
        if sub
            .encoding
            .as_deref()
            .map(|e| e.to_ascii_lowercase().contains("utf"))
            .unwrap_or(false)
        {
            score += 3;
        }
        if sub.url.to_ascii_lowercase().contains(".vtt") {
            score += 2;
        }
        if sub.downloads > 0 {
            score += (((sub.downloads as f64) + 1.0).log10() * 1.5).round().min(4.0) as i32;
        }
        // Still detect wrong-episode mismatches even on metadata-less filenames like "Show S04B07.srt"!
        if let (Some(vs), Some(ve)) = (v_s, v_e) {
            if let (Some(ss), Some(se)) = (s_tok.season, s_tok.episode) {
                if ss != vs || se != ve {
                    wrong_episode = true;
                    score -= 55;
                }
            }
        }
        if sub.is_sdh && !prefer_sdh {
            score -= 3;
        }
        if sub.is_forced {
            score -= 25;
        }
        reasons.push(sub.source.clone());
    } else {
        score = if has_video_signals { 20 } else { 42 };
        let mut exact_group = false;

        // 1. Release group (+45)
        match (&v_tok.group, &s_tok.group) {
            (Some(vg), Some(sg)) => {
                if vg == sg {
                    score += 45;
                    exact_group = true;
                    reasons.push(sg.to_ascii_uppercase());
                } else if !(v_tok.source.is_some()
                    && v_tok.source == s_tok.source
                    && v_tok.service.is_some()
                    && v_tok.service == s_tok.service)
                {
                    score -= 6;
                }
            }
            (None, Some(sg)) => {
                score += 6;
                reasons.push(sg.to_ascii_uppercase());
            }
            _ => {}
        }

        // 2. Source type (+20)
        match (&v_tok.source, &s_tok.source) {
            (Some(vs), Some(ss)) => {
                if vs == ss {
                    score += 20;
                    reasons.push(ss.to_ascii_uppercase());
                } else if (vs == "web-dl" && ss == "webrip")
                    || (vs == "webrip" && ss == "web-dl")
                    || (vs == "bluray" && ss == "remux")
                    || (vs == "remux" && ss == "bluray")
                {
                    score += 12;
                    reasons.push(ss.to_ascii_uppercase());
                } else {
                    score -= 14;
                }
            }
            (None, Some(ss)) => {
                if ss == "cam" {
                    score -= 18;
                } else {
                    score += 6;
                    reasons.push(ss.to_ascii_uppercase());
                }
            }
            _ => {}
        }

        // 3. Streaming service (+15)
        match (&v_tok.service, &s_tok.service) {
            (Some(vs), Some(ss)) => {
                if vs == ss {
                    score += 15;
                    reasons.push(ss.to_ascii_uppercase());
                } else {
                    score -= 5;
                }
            }
            (None, Some(ss)) => {
                score += 4;
                reasons.push(ss.to_ascii_uppercase());
            }
            _ => {}
        }

        // 4. Resolution (+10)
        match (&v_tok.resolution, &s_tok.resolution) {
            (Some(vr), Some(sr)) => {
                if vr == sr {
                    score += 10;
                    reasons.push(sr.clone());
                } else if (vr == "2160p" && sr == "1080p") || (vr == "1080p" && sr == "2160p") {
                    score += 5;
                }
            }
            (None, Some(_sr)) => score += 3,
            _ => {}
        }

        // 5. Episode confirmation (+10 / -55 hard cap on wrong episode)
        if let (Some(vs), Some(ve)) = (v_s, v_e) {
            if let (Some(ss), Some(se)) = (s_tok.season, s_tok.episode) {
                if ss == vs && se == ve {
                    score += 10;
                    reasons.push(format!("S{vs:02}E{ve:02}"));
                } else {
                    wrong_episode = true;
                    score -= 55;
                }
            } else {
                score += 5;
            }
        } else if !v_tok.tokens.is_empty() && !s_tok.tokens.is_empty() {
            let v_set: HashSet<&str> = v_tok.tokens.iter().map(String::as_str).collect();
            let overlap = s_tok
                .tokens
                .iter()
                .filter(|t| v_set.contains(t.as_str()))
                .count() as i32;
            score += (overlap * 2).min(8);
        }

        if v_tok.is_repack && s_tok.is_repack {
            score += 4;
        } else if v_tok.is_repack != s_tok.is_repack {
            score -= 3;
        }

        if sub
            .encoding
            .as_deref()
            .map(|e| e.to_ascii_lowercase().contains("utf"))
            .unwrap_or(false)
        {
            score += 2;
        }
        if sub.downloads > 0 {
            score += (((sub.downloads as f64) + 1.0).log10() * 1.4).round().min(4.0) as i32;
        }
        if sub.is_sdh {
            if prefer_sdh {
                score += 4;
            } else if !exact_group {
                score -= 3;
            }
        }
        if sub.is_forced {
            score = (score - 35).min(42);
        }
    }

    // 6. FPS matching (+8 when |diff| <= 0.08, -28 when |diff| >= 0.5 — eliminates PAL/NTSC drift)
    let eff_sub_fps_milli = sub_fps_milli.or_else(|| lookup_candidate_fps_milli(&sub.url));
    if let (Some(v_fps), Some(s_milli)) = (video_fps, eff_sub_fps_milli) {
        let s_fps = f64::from(s_milli) / 1000.0;
        if v_fps.is_finite() && v_fps > 10.0 && v_fps < 120.0 && s_fps > 10.0 && s_fps < 120.0 {
            let diff = (v_fps - s_fps).abs();
            if diff <= 0.08 {
                score += 8;
                reasons.push(format_fps_milli_reason(s_milli));
            } else if diff >= 0.5 {
                score -= 28;
            }
        }
    }

    // 7. Release-cut / edition matching (+12 exact match; -30 & cap <= 64 on explicit cut mismatch)
    let is_alternate_cut = |ed: &str| {
        matches!(
            ed,
            "directors_cut" | "extended" | "unrated" | "uncut" | "final_cut"
        )
    };
    let edition_badge = |ed: &str| -> &'static str {
        match ed {
            "directors_cut" => "DIRECTOR'S CUT",
            "extended" => "EXTENDED",
            "unrated" => "UNRATED",
            "uncut" => "UNCUT",
            "final_cut" => "FINAL CUT",
            "theatrical" => "THEATRICAL",
            "imax" => "IMAX",
            "remastered" => "REMASTERED",
            _ => "EDITION",
        }
    };
    let mut edition_mismatch = false;
    match (v_tok.edition.as_deref(), s_tok.edition.as_deref()) {
        (Some(ve), Some(se)) if ve == se => {
            score += 12;
            reasons.push(edition_badge(se).to_string());
        }
        (Some(ve), Some(se)) if is_alternate_cut(ve) || is_alternate_cut(se) => {
            edition_mismatch = true;
            score -= 30;
        }
        (Some(ve), None) if is_alternate_cut(ve) => {
            edition_mismatch = true;
            score -= 30;
        }
        (None, Some(se)) if is_alternate_cut(se) => {
            edition_mismatch = true;
            score -= 30;
        }
        _ => {}
    }

    if edition_mismatch {
        score = score.min(64);
    }
    if sub.is_forced {
        score = score.min(42);
    }
    if wrong_episode {
        score = score.min(20);
    }

    let final_score = score.clamp(5, 100) as u8;
    sub.match_score = final_score;
    sub.match_tier = if final_score >= 85 {
        MatchTier::Exact
    } else if final_score >= 65 {
        MatchTier::High
    } else {
        MatchTier::Mid
    };
    reasons.truncate(4);
    sub.match_reasons = reasons;
}

fn canonical_os_numeric_id(cand: &SubtitleCandidate) -> Option<String> {
    let mut s = cand.id.trim();
    loop {
        if let Some(rest) = s.strip_prefix("os3-") {
            s = rest;
        } else if let Some(rest) = s.strip_prefix("sdb-") {
            s = rest;
        } else {
            break;
        }
    }
    if s.len() >= 4 && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some(s.to_string());
    }
    if let Some(caps) = sub_re().sdb_url_id.captures(&cand.url) {
        let num = &caps[1];
        if num.len() >= 4 {
            return Some(num.to_string());
        }
    }
    None
}

pub fn rank_subtitles(
    candidates: Vec<SubtitleCandidate>,
    video: &VideoMatchContext,
    preferred_lang: PreferredLang,
) -> Vec<SubtitleCandidate> {
    rank_subtitles_with_fps(candidates, video, preferred_lang, None)
}

/// Scores, deduplicates (including `sdb-<num>` against OSv3 `<num>`), and ranks subtitle
/// candidates with optional `video_fps` matching.
pub fn rank_subtitles_with_fps(
    candidates: Vec<SubtitleCandidate>,
    video: &VideoMatchContext,
    preferred_lang: PreferredLang,
    video_fps: Option<f64>,
) -> Vec<SubtitleCandidate> {
    let pref = preferred_lang.iso2();
    let sec = if pref == "tr" { "en" } else { "tr" };

    // Collect numeric IDs owned by OpenSubtitles v3 so duplicate metadata-less
    // TheSubtitleDB `sdb-<num>` rows are dropped cleanly in favor of OSv3.
    let mut os3_numeric_ids: HashSet<String> = HashSet::new();
    for item in &candidates {
        let is_os3 = item.id.starts_with("os3-")
            || item.source.to_ascii_lowercase().contains("opensubtitles");
        if is_os3 {
            if let Some(num_id) = canonical_os_numeric_id(item) {
                os3_numeric_ids.insert(num_id);
            }
        }
    }

    let mut seen_urls = HashSet::new();
    let mut scored = Vec::with_capacity(candidates.len());
    for mut item in candidates {
        let key = item.url.trim().to_ascii_lowercase();
        if key.is_empty() || is_fake_error_subtitle_url(&key) || !seen_urls.insert(key) {
            continue;
        }
        let is_sdb = item.id.starts_with("sdb-")
            || item.source.to_ascii_lowercase().contains("subtitledb");
        if is_sdb {
            if let Some(num_id) = canonical_os_numeric_id(&item) {
                if os3_numeric_ids.contains(&num_id) {
                    continue;
                }
            }
        }
        score_subtitle_candidate_with_fps(video, &mut item, false, video_fps, None);
        scored.push(item);
    }

    let lang_bucket = |lc: &str| -> u8 {
        if lc == pref {
            0
        } else if lc == sec {
            1
        } else {
            2
        }
    };

    let source_priority = |src: &str| -> u8 {
        let l = src.to_ascii_lowercase();
        if l.contains("opensubtitles") {
            0
        } else if l.contains("gestdown") || l.contains("addic7ed") {
            1
        } else if l.contains("yify") {
            2
        } else if l.contains("subtitledb") {
            3
        } else {
            4
        }
    };

    scored.sort_by(|a, b| {
        lang_bucket(&a.lang_code)
            .cmp(&lang_bucket(&b.lang_code))
            .then_with(|| b.match_score.cmp(&a.match_score))
            .then_with(|| a.is_forced.cmp(&b.is_forced))
            .then_with(|| a.is_sdh.cmp(&b.is_sdh))
            .then_with(|| b.downloads.cmp(&a.downloads))
            .then_with(|| source_priority(&a.source).cmp(&source_priority(&b.source)))
    });

    scored
}

/// Re-scores and re-sorts an existing candidate slice in-place once `mpv_state.video_fps` arrives
/// on `MPV_EVENT_FILE_LOADED`.
pub fn rescore_subtitles_for_fps(
    candidates: &mut Vec<SubtitleCandidate>,
    video: &VideoMatchContext,
    preferred_lang: PreferredLang,
    video_fps: f64,
) {
    let taken = std::mem::take(candidates);
    *candidates = rank_subtitles_with_fps(taken, video, preferred_lang, Some(video_fps));
}

// ============================================================================
// MULTI-SOURCE PARSERS (STREMIO JSON, YIFYSUBTITLES HTML, GESTDOWN/ADDIC7ED)
// ============================================================================

fn parse_pos_u32(val: Option<&Value>) -> Option<u32> {
    let v = val?;
    let n = v
        .as_u64()
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))?;
    if n > 0 && n <= u32::MAX as u64 {
        Some(n as u32)
    } else {
        None
    }
}

fn parse_fps_milli_value(val: Option<&Value>) -> Option<u32> {
    let v = val?;
    if let Some(n) = v.as_u64() {
        if (10_000..=120_000).contains(&n) {
            return Some(n as u32);
        }
        if (10..=120).contains(&n) {
            return Some((n * 1000) as u32);
        }
    }
    if let Some(f) = v.as_f64() {
        if f.is_finite() {
            if (10_000.0..=120_000.0).contains(&f) {
                return Some(f.round() as u32);
            }
            if (10.0..=120.0).contains(&f) {
                return Some((f * 1000.0).round() as u32);
            }
        }
    }
    if let Some(s) = v.as_str() {
        let trimmed = s.trim();
        if let Ok(n) = trimmed.parse::<u64>() {
            if (10_000..=120_000).contains(&n) {
                return Some(n as u32);
            }
        }
        if let Ok(f) = trimmed.parse::<f64>() {
            if f.is_finite() && (10.0..=120.0).contains(&f) {
                return Some((f * 1000.0).round() as u32);
            }
        }
    }
    None
}

pub fn parse_stremio_subtitles_json(
    json: &Value,
    source_name: &str,
    id_prefix: &str,
    _ctx: &VideoMatchContext,
) -> Vec<SubtitleCandidate> {
    let Some(subs) = json.get("subtitles").and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(subs.len());
    for (idx, s) in subs.iter().enumerate() {
        let Some(url) = s.get("url").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if (!url.starts_with("http://") && !url.starts_with("https://"))
            || is_fake_error_subtitle_url(url)
        {
            continue;
        }
        let lang = s
            .get("lang")
            .and_then(|v| v.as_str())
            .unwrap_or("und")
            .to_string();
        let lang_code = normalize_lang(&lang);
        let release_format = s
            .get("releaseFormat")
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty());
        let movie_release_name = s
            .get("movieReleaseName")
            .or_else(|| s.get("release"))
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .or(release_format);
        let subtitle_file_name = s
            .get("subtitleFileName")
            .or_else(|| s.get("filename"))
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty());
        let release_group = s
            .get("releaseGroup")
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty());
        let encoding = s
            .get("SubEncoding")
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty());
        let downloads = s
            .get("downloads")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;
        let hearing_impaired = s
            .get("hearingImpaired")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        // Parse JSON season/episode filtering > 0 (OSv3 emits 0 for movies -> None).
        // NEVER blindly stamp ctx.season/ctx.episode here!
        let season = parse_pos_u32(s.get("season"));
        let episode = parse_pos_u32(s.get("episode"));

        if let Some(fps_milli) = parse_fps_milli_value(s.get("fpsMilli").or_else(|| s.get("fps"))) {
            register_candidate_fps_milli(url, fps_milli);
        }

        let raw_id = s
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(String::from)
            .unwrap_or_else(|| idx.to_string());
        let prefixed_id = if raw_id.starts_with(&format!("{id_prefix}-")) {
            raw_id
        } else {
            format!("{id_prefix}-{raw_id}")
        };
        let label = movie_release_name
            .clone()
            .or_else(|| subtitle_file_name.clone())
            .unwrap_or_else(|| {
                format!("{source_name} · {} #{}", lang_code.to_uppercase(), idx + 1)
            });

        out.push(SubtitleCandidate {
            id: prefixed_id,
            url: url.to_string(),
            lang,
            lang_code,
            label,
            source: source_name.to_string(),
            movie_release_name,
            subtitle_file_name,
            release_group,
            encoding,
            downloads,
            hearing_impaired,
            season,
            episode,
            match_score: 0,
            match_tier: MatchTier::Mid,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: hearing_impaired,
        });
    }
    out
}

fn decode_basic_html_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#039;", "'")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

/// Parses a YIFYSubtitles movie IMDb HTML page (`https://yifysubtitles.ch/movie-imdb/{imdb_id}`)
/// extracting Turkish and English release names and `/subtitle/{slug}.zip` download candidates.
pub fn parse_yifysubtitles_html(html: &str, base_host: &str) -> Vec<SubtitleCandidate> {
    let re = sub_re();
    let host = base_host.trim().trim_end_matches('/');
    let mut rows: Vec<(i32, SubtitleCandidate)> = Vec::new();

    for cap in re.yify_row.captures_iter(html) {
        let data_id = cap[1].trim();
        let row_html = &cap[2];

        let Some(lang_cap) = re.yify_lang.captures(row_html) else {
            continue;
        };
        let lang_raw = lang_cap[1].trim();
        let lang_code = normalize_lang(lang_raw);
        if lang_code != "tr" && lang_code != "en" {
            continue;
        }

        let Some(link_cap) = re.yify_link.captures(row_html) else {
            continue;
        };
        let slug = link_cap[2].trim().trim_matches('/');
        if slug.is_empty() {
            continue;
        }

        let rating = re
            .yify_rating
            .captures(row_html)
            .and_then(|c| c[1].parse::<i32>().ok())
            .unwrap_or(0);
        if rating < -2 {
            continue;
        }

        let inner_html = link_cap[3]
            .replace("<br />", "\n")
            .replace("<br/>", "\n")
            .replace("<br>", "\n")
            .replace("<BR>", "\n");
        let stripped_tags = re.html_tag.replace_all(&inner_html, "");
        let decoded = decode_basic_html_entities(&stripped_tags);
        let release_lines: Vec<String> = decoded
            .lines()
            .map(|l| {
                let t = l.trim();
                if t.eq_ignore_ascii_case("subtitle") {
                    String::new()
                } else if t
                    .get(..9)
                    .map(|p| p.eq_ignore_ascii_case("subtitle "))
                    .unwrap_or(false)
                {
                    t[9..].trim().to_string()
                } else {
                    t.to_string()
                }
            })
            .filter(|l| !l.is_empty())
            .collect();

        let primary_release = release_lines.first().cloned();
        let extra_releases = if release_lines.len() > 1 {
            Some(
                release_lines[1..]
                    .iter()
                    .take(3)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        } else {
            None
        };

        let row_low = row_html.to_ascii_lowercase();
        let hearing_impaired =
            row_low.contains("hi-subtitle") || row_low.contains("hearing impaired");

        let download_url = format!("https://{host}/subtitle/{slug}.zip");
        let label = primary_release
            .clone()
            .unwrap_or_else(|| format!("YIFYSubtitles · {}", lang_code.to_uppercase()));
        let downloads = if rating > 0 { (rating as u32) * 100 } else { 0 };

        rows.push((
            rating,
            SubtitleCandidate {
                id: format!("yify-{data_id}"),
                url: download_url,
                lang: lang_raw.to_string(),
                lang_code,
                label,
                source: "YIFYSubtitles".to_string(),
                movie_release_name: primary_release,
                subtitle_file_name: extra_releases,
                release_group: None,
                encoding: Some("UTF-8".to_string()),
                downloads,
                hearing_impaired,
                season: None,
                episode: None,
                match_score: 0,
                match_tier: MatchTier::Mid,
                match_reasons: Vec::new(),
                is_forced: false,
                is_sdh: hearing_impaired,
            },
        ));
    }

    rows.sort_by(|a, b| b.0.cmp(&a.0));
    let mut tr_count = 0usize;
    let mut en_count = 0usize;
    let mut out = Vec::new();
    for (_, cand) in rows {
        if cand.lang_code == "tr" {
            if tr_count >= 20 {
                continue;
            }
            tr_count += 1;
        } else if cand.lang_code == "en" {
            if en_count >= 20 {
                continue;
            }
            en_count += 1;
        }
        out.push(cand);
    }
    out
}

async fn fetch_yifysubtitles_movie(
    http: &reqwest::Client,
    imdb_id: &str,
) -> Vec<SubtitleCandidate> {
    let trimmed = imdb_id.trim();
    if !trimmed.starts_with("tt") {
        return Vec::new();
    }
    let work = async {
        for host in [YIFYSUBTITLES_PRIMARY_HOST, YIFYSUBTITLES_FALLBACK_HOST] {
            let url = format!("https://{host}/movie-imdb/{}", urlencoding::encode(trimmed));
            let resp = match http
                .get(&url)
                .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
                .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml")
                .timeout(Duration::from_millis(3200))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => r,
                _ => continue,
            };
            if let Ok(html) = resp.text().await {
                let parsed = parse_yifysubtitles_html(&html, host);
                if !parsed.is_empty() {
                    return parsed;
                }
            }
        }
        Vec::new()
    };
    tokio::time::timeout(Duration::from_millis(4000), work)
        .await
        .unwrap_or_default()
}

/// Extracts a clean series/movie title from a release string (e.g.
/// `"Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros.mkv"` -> `"Tulsa King"`).
pub fn extract_show_title_from_release(release_name: &str) -> String {
    let re = sub_re();
    let without_ext = re.ext_strip.replace(release_name.trim(), "");
    let base = if let Some(m) = re.title_cut.find(&without_ext) {
        &without_ext[..m.start()]
    } else {
        without_ext.as_ref()
    };
    let replaced = base
        .replace(['.', '_'], " ")
        .replace(" - ", " ");
    let collapsed: Vec<&str> = replaced
        .split_whitespace()
        .filter(|w| !w.is_empty())
        .collect();
    collapsed.join(" ").trim_matches('-').trim().to_string()
}

fn normalize_show_title(raw: &str) -> String {
    let no_year = sub_re().trailing_year_paren.replace(raw.trim(), "");
    let mut out = String::with_capacity(no_year.len());
    let mut last_space = true;
    for ch in no_year.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    out.trim().to_string()
}

/// Strictly matches a Gestdown `/shows/search/{title}` response against `expected_title`
/// (and optional `season`), rejecting spin-offs / minisodes / partial title matches.
pub fn find_gestdown_show_id(
    search_json: &Value,
    expected_title: &str,
    expected_season: Option<u32>,
) -> Option<String> {
    let expected_norm = normalize_show_title(expected_title);
    if expected_norm.len() < 2 {
        return None;
    }
    let shows = search_json.get("shows").and_then(|v| v.as_array())?;
    for show in shows {
        let Some(name) = show.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(id) = show.get("id").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        if normalize_show_title(name) != expected_norm {
            continue;
        }
        if let Some(season) = expected_season {
            if let Some(seasons) = show.get("seasons").and_then(|v| v.as_array()) {
                if !seasons.is_empty()
                    && !seasons.iter().any(|sv| sv.as_u64() == Some(u64::from(season)))
                {
                    continue;
                }
            }
        }
        return Some(id.to_string());
    }
    None
}

/// Parses a Gestdown `/subtitles/get/{showId}/{season}/{episode}/{lang}` JSON response
/// into `SubtitleCandidate` entries with group & quality signals preserved.
pub fn parse_gestdown_subtitles_json(
    json: &Value,
    fallback_lang: &str,
    expected_season: u32,
    expected_episode: u32,
) -> Vec<SubtitleCandidate> {
    let ep_obj = json.get("episode");
    let ep_season = parse_pos_u32(ep_obj.and_then(|e| e.get("season")));
    let ep_number = parse_pos_u32(ep_obj.and_then(|e| e.get("number")));
    if let (Some(s), Some(e)) = (ep_season, ep_number) {
        if s != expected_season || e != expected_episode {
            return Vec::new();
        }
    }
    let show_name = ep_obj
        .and_then(|e| e.get("show"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");

    let Some(subs) = json.get("matchingSubtitles").and_then(|v| v.as_array()) else {
        return Vec::new();
    };

    let mut out = Vec::with_capacity(subs.len());
    for item in subs {
        if item.get("completed").and_then(|v| v.as_bool()) == Some(false) {
            continue;
        }
        let Some(sub_id) = item
            .get("subtitleId")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };

        let dl_uri = item
            .get("downloadUri")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let url = match dl_uri {
            Some(u) if u.starts_with("http://") || u.starts_with("https://") => u.to_string(),
            Some(u) if u.starts_with('/') => format!("{GESTDOWN_API_BASE}{u}"),
            Some(u) => format!("{GESTDOWN_API_BASE}/{u}"),
            None => format!("{GESTDOWN_API_BASE}/subtitles/download/{sub_id}"),
        };

        let lang_raw = item
            .get("language")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(fallback_lang);
        let lang_code = normalize_lang(lang_raw);
        let version = item
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let release_extra = item
            .get("release")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let qualities: Vec<&str> = item
            .get("qualities")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|q| q.as_str()).collect())
            .unwrap_or_default();
        let hd = item.get("hd").and_then(|v| v.as_bool()).unwrap_or(false);
        let hearing_impaired = item
            .get("hearingImpaired")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let downloads = item
            .get("downloadCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u32;

        let mut parts: Vec<String> = Vec::new();
        if !show_name.is_empty() {
            parts.push(show_name.to_string());
        }
        parts.push(format!("S{expected_season:02}E{expected_episode:02}"));
        if !qualities.is_empty() {
            parts.push(qualities.join(" "));
        } else if hd {
            parts.push("720p".to_string());
        }
        if let Some(rel) = release_extra {
            parts.push(rel.to_string());
        }
        if let Some(ver) = version {
            parts.push(ver.to_string());
        }

        let combined_release = parts.join(" ");
        let explicit_group = version.and_then(|ver| {
            let trimmed = ver.trim();
            if !trimmed.contains(' ')
                && !trimmed.contains('.')
                && trimmed.len() >= 2
                && trimmed.len() <= 18
                && trimmed.chars().all(|c| c.is_ascii_alphanumeric())
            {
                Some(trimmed.to_string())
            } else {
                None
            }
        });
        let label = match version {
            Some(ver) => format!(
                "{} · S{expected_season:02}E{expected_episode:02} · {ver}",
                if show_name.is_empty() {
                    "Addic7ed"
                } else {
                    show_name
                }
            ),
            None => combined_release.clone(),
        };

        out.push(SubtitleCandidate {
            id: format!("gd-{sub_id}"),
            url,
            lang: lang_raw.to_string(),
            lang_code,
            label,
            source: "Gestdown (Addic7ed)".to_string(),
            movie_release_name: Some(combined_release),
            subtitle_file_name: version.map(String::from),
            release_group: explicit_group,
            encoding: Some("UTF-8".to_string()),
            downloads,
            hearing_impaired,
            season: Some(ep_season.unwrap_or(expected_season)),
            episode: Some(ep_number.unwrap_or(expected_episode)),
            match_score: 0,
            match_tier: MatchTier::Mid,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: hearing_impaired,
        });
    }
    out
}

async fn fetch_gestdown_series(
    http: &reqwest::Client,
    ctx: &VideoMatchContext,
    title_hint: Option<&str>,
) -> Vec<SubtitleCandidate> {
    let (Some(season), Some(episode)) = (ctx.season, ctx.episode) else {
        return Vec::new();
    };
    let raw_title = title_hint
        .map(str::trim)
        .filter(|s| s.len() >= 2)
        .map(String::from)
        .unwrap_or_else(|| extract_show_title_from_release(&ctx.release_name));
    if raw_title.len() < 2 {
        return Vec::new();
    }

    let work = async move {
        let search_url = format!(
            "{GESTDOWN_API_BASE}/shows/search/{}",
            urlencoding::encode(&raw_title)
        );
        let search_resp = match http
            .get(&search_url)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, AETHER_SUB_USER_AGENT)
            .timeout(Duration::from_millis(2000))
            .send()
            .await
        {
            Ok(r) if r.status().is_success() => r,
            _ => return Vec::new(),
        };
        let search_json: Value = match search_resp.json().await {
            Ok(j) => j,
            Err(_) => return Vec::new(),
        };
        let Some(show_id) = find_gestdown_show_id(&search_json, &raw_title, Some(season)) else {
            return Vec::new();
        };

        let fetch_lang = |lang_slug: &'static str, fallback_lang: &'static str| {
            let http = http.clone();
            let show_id = show_id.clone();
            async move {
                let url = format!(
                    "{GESTDOWN_API_BASE}/subtitles/get/{show_id}/{season}/{episode}/{lang_slug}"
                );
                let resp = match http
                    .get(&url)
                    .header(reqwest::header::ACCEPT, "application/json")
                    .header(reqwest::header::USER_AGENT, AETHER_SUB_USER_AGENT)
                    .timeout(Duration::from_millis(2200))
                    .send()
                    .await
                {
                    Ok(r) if r.status().is_success() => r,
                    _ => return Vec::new(),
                };
                match resp.json::<Value>().await {
                    Ok(j) => parse_gestdown_subtitles_json(&j, fallback_lang, season, episode),
                    Err(_) => Vec::new(),
                }
            }
        };

        let (tur, eng) = tokio::join!(fetch_lang("tur", "tur"), fetch_lang("eng", "eng"));
        let mut combined = Vec::with_capacity(tur.len() + eng.len());
        combined.extend(tur);
        combined.extend(eng);
        combined
    };

    tokio::time::timeout(Duration::from_millis(3500), work)
        .await
        .unwrap_or_default()
}

// ============================================================================
// PARALLEL MULTI-SOURCE SUBTITLE SEARCH
// (OpenSubtitles v3 + TheSubtitleDB + YIFYSubtitles/Gestdown + User Addons)
// ============================================================================

fn build_search_cache_key(ctx: &VideoMatchContext, addons: &[InstalledAddon]) -> String {
    let mut addon_sig = String::new();
    for a in addons
        .iter()
        .filter(|a| a.supports_subtitles() && a.supports_type(&ctx.media_type))
        .take(USER_SUBTITLE_ADDON_LIMIT)
    {
        addon_sig.push_str(&a.base_url());
        addon_sig.push('|');
    }
    format!(
        "{}:{}:{}:{}:{}",
        ctx.media_type.to_ascii_lowercase(),
        ctx.imdb_id.trim().to_ascii_lowercase(),
        ctx.season.unwrap_or(0),
        ctx.episode.unwrap_or(0),
        hash_subtitle_key(&addon_sig),
    )
}

/// Searches OpenSubtitles v3, TheSubtitleDB, YIFYSubtitles (movies) / Gestdown (series),
/// and up to 8 compatible user subtitle addons in parallel.
pub async fn search_subtitles_parallel(
    http: &reqwest::Client,
    ctx: &VideoMatchContext,
    user_addons: &[InstalledAddon],
    preferred_lang: PreferredLang,
) -> Vec<SubtitleCandidate> {
    search_subtitles_parallel_with_options(http, ctx, user_addons, preferred_lang, false).await
}

/// Parallel multi-source subtitle search with explicit `bypass_cache` support
/// (for `"İnternetten Yeniden Ara"`).
pub async fn search_subtitles_parallel_with_options(
    http: &reqwest::Client,
    ctx: &VideoMatchContext,
    user_addons: &[InstalledAddon],
    preferred_lang: PreferredLang,
    bypass_cache: bool,
) -> Vec<SubtitleCandidate> {
    let opts = SubtitleSearchOptions {
        preferred_lang,
        bypass_cache,
        ..Default::default()
    };
    search_subtitles_with_context(http, ctx, user_addons, &opts).await
}

/// Full-featured parallel multi-source subtitle search supporting `video_fps`,
/// `title_hint` (for strict Gestdown/Addic7ed series lookup), and `bypass_cache`.
pub async fn search_subtitles_with_context(
    http: &reqwest::Client,
    ctx: &VideoMatchContext,
    user_addons: &[InstalledAddon],
    opts: &SubtitleSearchOptions,
) -> Vec<SubtitleCandidate> {
    if ctx.imdb_id.trim().is_empty() {
        return Vec::new();
    }

    let cache_key = build_search_cache_key(ctx, user_addons);
    if !opts.bypass_cache {
        let cached = {
            let guard = search_cache().read();
            guard.get(&cache_key).and_then(|(ts, list)| {
                if ts.elapsed().as_secs() <= SUB_SEARCH_CACHE_TTL_SECS {
                    Some(list.clone())
                } else {
                    None
                }
            })
        };
        if let Some(raw_cached) = cached {
            return rank_subtitles_with_fps(raw_cached, ctx, opts.preferred_lang, opts.video_fps);
        }
    }

    let path = ctx.stremio_sub_path();

    // (source_name, id_prefix, url, timeout_ms)
    let mut stremio_targets: Vec<(String, String, String, u64)> = vec![
        (
            "OpenSubtitles v3".to_string(),
            "os3".to_string(),
            format!("{OPENSUBTITLES_V3_BASE}/{path}"),
            5000,
        ),
        (
            "TheSubtitleDB".to_string(),
            "sdb".to_string(),
            format!(
                "https://api.thesubtitledb.org/integrations/stremio/{SUBTITLEDB_CFG_B64}/subtitles/{path}"
            ),
            3500,
        ),
    ];

    let mut user_added = 0usize;
    for addon in user_addons
        .iter()
        .filter(|a| a.supports_subtitles() && a.supports_type(&ctx.media_type))
    {
        let low = addon.transport_url.to_ascii_lowercase();
        if low.contains("opensubtitles-v3.strem.io") || low.contains("api.thesubtitledb.org") {
            continue;
        }
        let prefix: String = addon
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(8)
            .collect::<String>()
            .to_ascii_lowercase();
        stremio_targets.push((
            addon.name.clone(),
            format!("usr-{prefix}"),
            format!("{}/subtitles/{path}", addon.base_url()),
            3500,
        ));
        user_added += 1;
        if user_added >= USER_SUBTITLE_ADDON_LIMIT {
            break;
        }
    }

    let stremio_futs = stremio_targets
        .into_iter()
        .map(|(source_name, prefix, url, timeout_ms)| {
            let ctx_clone = ctx.clone();
            async move {
                let secs = (timeout_ms.div_ceil(1000)).max(1);
                let res = tokio::time::timeout(
                    Duration::from_millis(timeout_ms),
                    fetch_json_single_url_resilient(&url, secs),
                )
                .await;
                match res {
                    Ok(Ok(json)) => {
                        parse_stremio_subtitles_json(&json, &source_name, &prefix, &ctx_clone)
                    }
                    _ => Vec::new(),
                }
            }
        });

    let is_series = ctx.media_type.eq_ignore_ascii_case("series")
        && ctx.season.is_some()
        && ctx.episode.is_some();

    let extra_fut = async {
        if is_series {
            fetch_gestdown_series(http, ctx, opts.title_hint.as_deref()).await
        } else {
            fetch_yifysubtitles_movie(http, &ctx.imdb_id).await
        }
    };

    let (stremio_batches, extra_subs) = tokio::join!(join_all(stremio_futs), extra_fut);

    let mut combined: Vec<SubtitleCandidate> = stremio_batches.into_iter().flatten().collect();
    combined.extend(extra_subs);

    if !combined.is_empty() {
        let mut guard = search_cache().write();
        if guard.len() >= SUB_SEARCH_CACHE_MAX_ENTRIES && !guard.contains_key(&cache_key) {
            if let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, (ts, _))| *ts)
                .map(|(k, _)| k.clone())
            {
                guard.remove(&oldest_key);
            }
        }
        guard.insert(cache_key, (Instant::now(), combined.clone()));
    }

    rank_subtitles_with_fps(combined, ctx, opts.preferred_lang, opts.video_fps)
}

// ============================================================================
// PURE-RUST ARCHIVE UNPACKER (.GZ + .ZIP, RFC 1951 DEFLATE, 16 MiB CAP)
// ============================================================================

/// Transparently unpacks raw `.gz` (`1F 8B 08`) or `.zip` (`PK\x03\x04`) subtitle archives
/// in pure Rust (zero external decompression crate required, capped at 16 MiB).
pub fn unpack_subtitle_archive_bytes(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.is_empty() {
        return Err(anyhow!("Altyazı verisi boş."));
    }
    if bytes.len() > MAX_SUBTITLE_RAW_BYTES {
        return Err(anyhow!("Altyazı dosyası 16 MiB sınırını aşıyor."));
    }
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

fn gunzip_bytes(data: &[u8]) -> Result<Vec<u8>> {
    if data.len() < 10 || data[0] != 0x1F || data[1] != 0x8B || data[2] != 0x08 {
        return Err(anyhow!("Geçersiz gzip altyazı başlığı."));
    }
    let flg = data[3];
    let mut pos = 10usize;
    if (flg & 0x04) != 0 {
        if pos + 2 > data.len() {
            return Err(anyhow!("Bozuk gzip FEXTRA alanı."));
        }
        let xlen = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos = pos.saturating_add(2).saturating_add(xlen);
    }
    if (flg & 0x08) != 0 {
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        pos = pos.saturating_add(1);
    }
    if (flg & 0x10) != 0 {
        while pos < data.len() && data[pos] != 0 {
            pos += 1;
        }
        pos = pos.saturating_add(1);
    }
    if (flg & 0x02) != 0 {
        pos = pos.saturating_add(2);
    }
    if pos >= data.len() {
        return Err(anyhow!("Eksik gzip veri akışı."));
    }
    inflate_rfc1951(&data[pos..])
}

fn extract_subtitle_from_zip(data: &[u8]) -> Result<Vec<u8>> {
    struct ZipEntry<'a> {
        name: String,
        method: u16,
        uncomp_size: u32,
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

    // Prefer Central Directory via EOCD (`PK\x05\x06`) so streaming ZIPs with data descriptors work.
    let search_start = data.len().saturating_sub(65_557);
    if let Some(eocd_rel) = data[search_start..]
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
    {
        let eocd = search_start + eocd_rel;
        if let (Some(cd_size), Some(cd_off)) =
            (read_u32(data, eocd + 12), read_u32(data, eocd + 16))
        {
            let mut pos = cd_off as usize;
            let cd_end = pos.saturating_add(cd_size as usize).min(data.len());
            while pos + 46 <= cd_end && &data[pos..pos + 4] == b"PK\x01\x02" {
                let method = read_u16(data, pos + 10).unwrap_or(0);
                let comp_size = read_u32(data, pos + 20).unwrap_or(0) as usize;
                let uncomp_size = read_u32(data, pos + 24).unwrap_or(0);
                let name_len = read_u16(data, pos + 28).unwrap_or(0) as usize;
                let extra_len = read_u16(data, pos + 30).unwrap_or(0) as usize;
                let comment_len = read_u16(data, pos + 32).unwrap_or(0) as usize;
                let local_off = read_u32(data, pos + 42).unwrap_or(0) as usize;
                let name = data
                    .get(pos + 46..pos + 46 + name_len)
                    .map(|b| String::from_utf8_lossy(b).into_owned())
                    .unwrap_or_default();

                if local_off + 30 <= data.len() && &data[local_off..local_off + 4] == b"PK\x03\x04"
                {
                    let l_name_len = read_u16(data, local_off + 26).unwrap_or(0) as usize;
                    let l_extra_len = read_u16(data, local_off + 28).unwrap_or(0) as usize;
                    let data_start = local_off + 30 + l_name_len + l_extra_len;
                    let data_end = data_start.saturating_add(comp_size);
                    if !name.ends_with('/') && data_end <= data.len() {
                        entries.push(ZipEntry {
                            name,
                            method,
                            uncomp_size,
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

    // Fallback: sequential local file header scan.
    if entries.is_empty() {
        let mut pos = 0usize;
        while pos + 30 <= data.len() && &data[pos..pos + 4] == b"PK\x03\x04" {
            let method = read_u16(data, pos + 8).unwrap_or(0);
            let comp_size = read_u32(data, pos + 18).unwrap_or(0) as usize;
            let uncomp_size = read_u32(data, pos + 22).unwrap_or(0);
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
                    uncomp_size,
                    payload: &data[data_start..data_end],
                });
            }
            pos = data_end;
        }
    }

    let entry_rank = |name: &str| -> Option<u8> {
        let low = name.to_ascii_lowercase();
        let basename = low.rsplit('/').next().unwrap_or(&low);
        if low.contains("__macosx/") || basename.starts_with("._") {
            return None;
        }
        if low.ends_with(".srt")
            || low.ends_with(".vtt")
            || low.ends_with(".ass")
            || low.ends_with(".ssa")
        {
            Some(0)
        } else if low.ends_with(".sub") {
            Some(1)
        } else if low.ends_with(".txt")
            && !basename.contains("readme")
            && !basename.contains("info")
        {
            Some(2)
        } else {
            None
        }
    };

    let chosen = entries
        .iter()
        .filter_map(|e| entry_rank(&e.name).map(|rank| (rank, e)))
        .min_by(|(r_a, e_a), (r_b, e_b)| {
            r_a.cmp(r_b)
                .then_with(|| e_b.uncomp_size.cmp(&e_a.uncomp_size))
                .then_with(|| e_b.payload.len().cmp(&e_a.payload.len()))
        })
        .map(|(_, e)| e)
        .or_else(|| {
            entries.iter().find(|e| {
                let low = e.name.to_ascii_lowercase();
                !low.contains("__macosx/") && !low.ends_with('/')
            })
        })
        .ok_or_else(|| anyhow!("ZIP arşivinde altyazı dosyası bulunamadı."))?;

    match chosen.method {
        0 => {
            if chosen.payload.len() > MAX_SUBTITLE_DECOMPRESSED_BYTES {
                return Err(anyhow!("Altyazı boyutu 16 MiB sınırını aştı."));
            }
            Ok(chosen.payload.to_vec())
        }
        8 => inflate_rfc1951(chosen.payload),
        other => Err(anyhow!("Desteklenmeyen ZIP sıkıştırma yöntemi ({other}).")),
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

    fn read_bits(&mut self, n: u8) -> Result<u32> {
        while self.bit_cnt < n {
            if self.byte_pos >= self.data.len() {
                return Err(anyhow!("Sıkıştırılmış akış beklenmeden bitti."));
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
        while self.bit_cnt >= 8 {
            self.byte_pos -= 1;
            self.bit_cnt -= 8;
        }
        self.bit_buf = 0;
        self.bit_cnt = 0;
    }

    fn read_u16_le(&mut self) -> Result<u16> {
        if self.byte_pos + 2 > self.data.len() {
            return Err(anyhow!("Sıkıştırılmış blok uzunluğu eksik."));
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
    fn from_lengths(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= counts.len() {
                return Err(anyhow!("Geçersiz Huffman kod uzunluğu."));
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

    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16> {
        let mut code = 0u32;
        for bits in 1..=15 {
            code = (code << 1) | reader.read_bits(1)?;
            let cnt = u32::from(self.counts[bits]);
            if cnt > 0 && code >= self.first_code[bits] && code < self.first_code[bits] + cnt {
                let idx = self.offsets[bits] + (code - self.first_code[bits]) as usize;
                return Ok(self.symbols[idx]);
            }
        }
        Err(anyhow!("Geçersiz Huffman sembolü."))
    }
}

fn inflate_rfc1951(input: &[u8]) -> Result<Vec<u8>> {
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
                    return Err(anyhow!("Bozuk deflate stored blok."));
                }
                if reader.byte_pos + len > reader.data.len() {
                    return Err(anyhow!("Eksik deflate stored blok."));
                }
                if out.len() + len > MAX_SUBTITLE_DECOMPRESSED_BYTES {
                    return Err(anyhow!("Altyazı boyutu 16 MiB sınırını aştı."));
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
                                let prev = *lengths
                                    .last()
                                    .ok_or_else(|| anyhow!("Geçersiz Huffman RLE(16)."))?;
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
                            _ => return Err(anyhow!("Geçersiz Huffman kod uzunluğu sembolü.")),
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
                            return Err(anyhow!("Altyazı boyutu 16 MiB sınırını aştı."));
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let len_idx = (sym as usize).saturating_sub(257);
                        if len_idx >= LEN_BASE.len() {
                            return Err(anyhow!("Geçersiz deflate uzunluk kodu."));
                        }
                        let length =
                            LEN_BASE[len_idx] + reader.read_bits(LEN_EXTRA[len_idx])? as usize;
                        let dist_sym = dist_tree.decode(&mut reader)? as usize;
                        if dist_sym >= DIST_BASE.len() {
                            return Err(anyhow!("Geçersiz deflate mesafe kodu."));
                        }
                        let dist =
                            DIST_BASE[dist_sym] + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            return Err(anyhow!("Geçersiz deflate geri referansı."));
                        }
                        if out.len() + length > MAX_SUBTITLE_DECOMPRESSED_BYTES {
                            return Err(anyhow!("Altyazı boyutu 16 MiB sınırını aştı."));
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return Err(anyhow!("Geçersiz deflate blok tipi.")),
        }

        if bfinal == 1 {
            break;
        }
    }

    Ok(out)
}

// ============================================================================
// UTF-8 + WINDOWS-1254 TURKISH DECODER, MOJIBAKE REPAIR & MULTI-FORMAT PARSER
// ============================================================================

fn looks_like_icelandic_text(input: &str) -> bool {
    const ICELANDIC_WORDS: &[&str] = &[
        "það", "þetta", "þeir", "þær", "þau", "þú", "því", "hvað", "með", "við", "að", "þegar",
        "þess", "þeirra", "veður", "maður", "góðan", "daginn", "mjög", "ekki",
    ];
    for token in input.split(|c: char| !c.is_alphabetic()) {
        if token.len() < 2 {
            continue;
        }
        let low = token.to_lowercase();
        if ICELANDIC_WORDS.contains(&low.as_str()) {
            return true;
        }
    }
    false
}

/// Repairs double-encoded UTF-8 / CP1254 Turkish mojibake sequences
/// (`Ä±` -> `ı`, `ÅŸ` -> `ş`, `ÄŸ` -> `ğ`, `Ã§` -> `ç`, `Ã¶` -> `ö`, `Ã¼` -> `ü`,
/// `Ä°` -> `İ`, `Åž` -> `Ş`, `Äž` -> `Ğ`, `Ã‡` -> `Ç`, `Ã–` -> `Ö`, `Ãœ` -> `Ü`)
/// as well as CP1254-decoded-as-CP1252 (`ý/Ý/þ/Þ/ð/Ð` -> `ı/İ/ş/Ş/ğ/Ğ`) with a safe
/// Turkish heuristic guard that avoids false positives on Icelandic, Czech, or English text.
pub fn repair_turkish_mojibake(input: &str) -> String {
    const MARKERS: &[&str] = &[
        "Ä±",
        "ÅŸ",
        "ÄŸ",
        "Ã§",
        "Ã¶",
        "Ã¼",
        "Ä°",
        "Åž",
        "Äž",
        "Ã‡",
        "Ã–",
        "Ãœ",
        "Ä\u{009f}",
        "Ä\u{009e}",
        "Å\u{009f}",
        "Å\u{009e}",
        "Ã\u{0087}",
        "Ã\u{0096}",
        "Ã\u{009c}",
    ];
    let mut out = if MARKERS.iter().any(|m| input.contains(m)) {
        input
            .replace("Ä±", "ı")
            .replace("Ä°", "İ")
            .replace("ÄŸ", "ğ")
            .replace("Ä\u{009f}", "ğ")
            .replace("Äž", "Ğ")
            .replace("Ä\u{009e}", "Ğ")
            .replace("ÅŸ", "ş")
            .replace("Å\u{009f}", "ş")
            .replace("Åž", "Ş")
            .replace("Å\u{009e}", "Ş")
            .replace("Ã§", "ç")
            .replace("Ã‡", "Ç")
            .replace("Ã\u{0087}", "Ç")
            .replace("Ã¶", "ö")
            .replace("Ã–", "Ö")
            .replace("Ã\u{0096}", "Ö")
            .replace("Ã¼", "ü")
            .replace("Ãœ", "Ü")
            .replace("Ã\u{009c}", "Ü")
            .replace("â€™", "'")
            .replace("â€˜", "'")
            .replace("â€œ", "\"")
            .replace("â€\u{009d}", "\"")
            .replace("â€”", "—")
            .replace("â€“", "–")
            .replace("â€¦", "…")
            .replace("Â ", " ")
    } else {
        input.to_string()
    };

    // Pass 2: CP1254-as-CP1252 mojibake (`ý/Ý/þ/Þ/ð/Ð` -> `ı/İ/ş/Ş/ğ/Ğ`) with safe TR guard.
    let mut cp1254_hits = 0usize;
    let mut y_hits = 0usize;
    let mut tr_exclusive_diacritics = 0usize;
    let mut non_tr_latin_accents = 0usize;

    for ch in out.chars() {
        match ch {
            'ý' | 'Ý' => {
                cp1254_hits += 1;
                y_hits += 1;
            }
            'þ' | 'Þ' | 'ð' | 'Ð' => {
                cp1254_hits += 1;
            }
            'ç' | 'Ç' | 'ü' | 'Ü' | 'ğ' | 'Ğ' | 'ş' | 'Ş' | 'ı' | 'İ' => {
                tr_exclusive_diacritics += 1;
            }
            'á' | 'Á' | 'é' | 'É' | 'í' | 'Í' | 'ó' | 'Ó' | 'ú' | 'Ú' | 'æ' | 'Æ' | 'ě' | 'č'
            | 'ř' | 'ž' | 'ů' | 'ň' | 'ť' | 'ď' => {
                non_tr_latin_accents += 1;
            }
            _ => {}
        }
    }

    let should_repair_cp1254_as_1252 = if cp1254_hits == 0 {
        false
    } else if non_tr_latin_accents > 0
        && (tr_exclusive_diacritics == 0 || non_tr_latin_accents >= cp1254_hits)
    {
        false
    } else if tr_exclusive_diacritics == 0 && y_hits == 0 && looks_like_icelandic_text(&out) {
        false
    } else {
        cp1254_hits >= 2 || (cp1254_hits >= 1 && tr_exclusive_diacritics >= 1)
    };

    if should_repair_cp1254_as_1252 {
        out = out
            .chars()
            .map(|ch| match ch {
                'ý' => 'ı',
                'Ý' => 'İ',
                'þ' => 'ş',
                'Þ' => 'Ş',
                'ð' => 'ğ',
                'Ð' => 'Ğ',
                other => other,
            })
            .collect();
    }

    out
}

/// Detects BOM-less UTF-16LE (`Some(true)`) or UTF-16BE (`Some(false)`) text buffers.
fn detect_bomless_utf16(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 16 || bytes.starts_with(&[0xFF, 0xFE]) || bytes.starts_with(&[0xFE, 0xFF]) {
        return None;
    }
    const MAGIC_SIGS: &[&[u8]] = &[
        b"Rar!",
        b"7z\xBC\xAF",
        b"%PDF-",
        b"\x89PNG\r\n\x1A\n",
        b"\xFF\xD8\xFF",
        b"\x7FELF",
        b"\x1A\x45\xDF\xA3",
        b"PK\x03\x04",
        b"\x1F\x8B\x08",
    ];
    if MAGIC_SIGS.iter().any(|sig| bytes.starts_with(sig)) {
        return None;
    }

    let sample_len = bytes.len().min(4096) & !1;
    let pairs = sample_len / 2;
    if pairs < 8 {
        return None;
    }

    let is_text_ascii = |b: u8| (0x20..=0x7E).contains(&b) || matches!(b, b'\t' | b'\n' | b'\r');
    let mut le_ascii = 0usize;
    let mut be_ascii = 0usize;
    let mut both_zero = 0usize;

    for chunk in bytes[..sample_len].chunks_exact(2) {
        let (b0, b1) = (chunk[0], chunk[1]);
        if b0 == 0 && b1 == 0 {
            both_zero += 1;
        } else if is_text_ascii(b0) && b1 == 0 {
            le_ascii += 1;
        } else if b0 == 0 && is_text_ascii(b1) {
            be_ascii += 1;
        }
    }

    if both_zero > 1 {
        return None;
    }
    if le_ascii * 100 >= pairs * 55 && be_ascii * 20 <= pairs {
        Some(true)
    } else if be_ascii * 100 >= pairs * 55 && le_ascii * 20 <= pairs {
        Some(false)
    } else {
        None
    }
}

/// Decodes raw subtitle bytes cleanly:
/// 1. Handles UTF-8 BOM (with `WINDOWS-1254` fallback if invalid UTF-8) and UTF-16 LE/BE BOMs.
/// 2. Detects BOM-less UTF-16LE / UTF-16BE automatically.
/// 3. Decodes valid UTF-8 directly, otherwise falls back to `WINDOWS-1254` (Turkish ANSI).
/// 4. Repairs double-encoded UTF-8/CP1254 and CP1254-as-CP1252 Turkish mojibake automatically.
pub fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    let raw = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        match std::str::from_utf8(&bytes[3..]) {
            Ok(utf8) => utf8.to_string(),
            Err(_) => {
                let (cow, _, _) = WINDOWS_1254.decode(&bytes[3..]);
                cow.into_owned()
            }
        }
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        cow.into_owned()
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        cow.into_owned()
    } else if let Some(is_le) = detect_bomless_utf16(bytes) {
        let enc = if is_le {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::UTF_16BE
        };
        let (cow, _, _) = enc.decode(bytes);
        cow.into_owned()
    } else if let Ok(utf8) = std::str::from_utf8(bytes) {
        utf8.to_string()
    } else {
        let (cow, _, _) = WINDOWS_1254.decode(bytes);
        cow.into_owned()
    };
    repair_turkish_mojibake(&raw)
}

pub fn clamp_sub_delay(sec: f64) -> f64 {
    if !sec.is_finite() {
        return 0.0;
    }
    (sec.clamp(-600.0, 600.0) * 100.0).round() / 100.0
}

pub fn shift_cues(cues: &[SubtitleCue], delay_sec: f64) -> Vec<SubtitleCue> {
    let d = clamp_sub_delay(delay_sec);
    cues.iter()
        .filter_map(|c| {
            let raw_end = c.end_sec + d;
            if raw_end <= 0.0 {
                return None;
            }
            let start_sec = (((c.start_sec + d).max(0.0)) * 1000.0).round() / 1000.0;
            let end_sec = ((raw_end.max(0.0)) * 1000.0).round() / 1000.0;
            if end_sec <= start_sec {
                return None;
            }
            Some(SubtitleCue {
                start_sec,
                end_sec,
                text: c.text.clone(),
            })
        })
        .collect()
}

// ============================================================================
// LIVE FPS DRIFT, 2-POINT AFFINE RE-TIMING & PURE-RUST ANCHOR AUTO-SYNC
// ============================================================================

/// Applies an affine timestamp transform `t' = a * t + b` to immutable base cues,
/// clamping `a` to `[0.85, 1.18]` and filtering out cues where `end_sec <= 0.0` or
/// `end_sec <= start_sec`.
pub fn apply_affine_sync(cues: &[SubtitleCue], a: f64, b: f64) -> Vec<SubtitleCue> {
    let safe_a = if a.is_finite() {
        a.clamp(0.85, 1.18)
    } else {
        1.0
    };
    let safe_b = if b.is_finite() { b } else { 0.0 };

    cues.iter()
        .filter_map(|c| {
            let raw_start = safe_a * c.start_sec + safe_b;
            let raw_end = safe_a * c.end_sec + safe_b;
            if raw_end <= 0.0 {
                return None;
            }
            let start_sec = (raw_start.max(0.0) * 1000.0).round() / 1000.0;
            let end_sec = (raw_end.max(0.0) * 1000.0).round() / 1000.0;
            if end_sec <= start_sec {
                return None;
            }
            Some(SubtitleCue {
                start_sec,
                end_sec,
                text: c.text.clone(),
            })
        })
        .collect()
}

/// Rescales cue timestamps from `from_fps` to `to_fps` (`t' = t * (from_fps / to_fps)`).
/// For example, converting a 25.0 fps PAL subtitle to a 23.976 fps NTSC video stretches
/// timestamps by `25.0 / 23.976 ≈ 1.04271`.
pub fn rescale_cues_fps(cues: &[SubtitleCue], from_fps: f64, to_fps: f64) -> Vec<SubtitleCue> {
    if !from_fps.is_finite() || !to_fps.is_finite() || from_fps <= 1.0 || to_fps <= 1.0 {
        return cues.to_vec();
    }
    apply_affine_sync(cues, from_fps / to_fps, 0.0)
}

/// Computes a 2-point affine sync `(a, b)` such that `t_vid ≈ a * t_sub + b`.
/// Requires `|t_sub2 - t_sub1| >= 60.0` seconds and a sanity-checked drift ratio
/// `0.85 <= a <= 1.18`.
pub fn compute_two_point_affine(
    t_sub1: f64,
    t_vid1: f64,
    t_sub2: f64,
    t_vid2: f64,
) -> Result<(f64, f64)> {
    if ![t_sub1, t_vid1, t_sub2, t_vid2]
        .iter()
        .all(|v| v.is_finite() && *v >= 0.0)
    {
        return Err(anyhow!("Geçersiz zaman damgası değeri."));
    }
    let dt_sub = t_sub2 - t_sub1;
    if dt_sub.abs() < 60.0 {
        return Err(anyhow!(
            "İki nokta arası en az 60 saniye olmalıdır (mevcut: {:.1} sn).",
            dt_sub.abs()
        ));
    }
    let a = (t_vid2 - t_vid1) / dt_sub;
    if !a.is_finite() || !(0.85..=1.18).contains(&a) {
        return Err(anyhow!(
            "Hesaplanan hız oranı ({a:.4}×) güvenli aralığın (0.85–1.18) dışında."
        ));
    }
    let b = t_vid1 - a * t_sub1;
    Ok((a, b))
}

/// Detects likely FPS mismatch returning `Some((from_fps, to_fps))` when:
/// 1. Explicit `sub_fps_milli` differs from `video_fps` by `>= 0.5`, OR
/// 2. `last_cue_end / video_duration` falls into the PAL↔NTSC ratio bands
///    `0.955..=0.962` (25 → 23.976) or `1.038..=1.046` (23.976 → 25).
pub fn detect_fps_mismatch(
    sub_fps_milli: Option<u32>,
    video_fps: f64,
    last_cue_end: f64,
    video_duration: f64,
) -> Option<(f64, f64)> {
    let valid_vfps = video_fps.is_finite() && (10.0..=120.0).contains(&video_fps);

    if let Some(milli) = sub_fps_milli {
        let sub_fps = f64::from(milli) / 1000.0;
        if (10.0..=120.0).contains(&sub_fps) && valid_vfps {
            if (sub_fps - video_fps).abs() >= 0.5 {
                return Some((sub_fps, video_fps));
            }
            // Explicit FPS metadata matches video FPS cleanly.
            return None;
        }
    }

    if video_duration.is_finite()
        && video_duration > 300.0
        && last_cue_end.is_finite()
        && last_cue_end > 60.0
    {
        let ratio = last_cue_end / video_duration;
        if (0.955..=0.962).contains(&ratio) {
            let to_fps = if valid_vfps && (23.5..=24.5).contains(&video_fps) {
                video_fps
            } else {
                23.976
            };
            return Some((25.0, to_fps));
        }
        if (1.038..=1.046).contains(&ratio) {
            let to_fps = if valid_vfps && (24.5..=25.5).contains(&video_fps) {
                video_fps
            } else {
                25.0
            };
            return Some((23.976, to_fps));
        }
    }

    None
}

/// Returns a Turkish warning string when a subtitle's final cue timestamp diverges
/// significantly from the video's duration (`> 107%` or `< 65%` for videos `> 300s`).
pub fn check_duration_mismatch(last_cue_end_sec: f64, video_duration: f64) -> Option<String> {
    if !video_duration.is_finite()
        || video_duration <= 300.0
        || !last_cue_end_sec.is_finite()
        || last_cue_end_sec <= 0.0
    {
        return None;
    }
    let ratio = last_cue_end_sec / video_duration;
    if ratio > 1.07 {
        Some(format!(
            "Altyazı süresi videodan uzun (%{:.0}) — farklı kurgu veya FPS kayması olabilir.",
            ratio * 100.0
        ))
    } else if ratio < 0.65 {
        Some(format!(
            "Altyazı videonun yalnızca %{:.0}'ini kapsıyor — eksik veya farklı sürüm olabilir.",
            ratio * 100.0
        ))
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnchorSyncResult {
    pub affine_a: f64,
    pub offset_b: f64,
    pub matched_ratio: f64,
    pub peak_snr: f64,
    pub confidence_pct: u8,
    pub suggested_fps_note: Option<String>,
}

fn is_hi_or_music_only_cue(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.contains('\u{266A}') || trimmed.contains('\u{266B}') {
        let non_music: String = trimmed
            .chars()
            .filter(|c| {
                !matches!(c, '\u{266A}' | '\u{266B}' | '[' | ']' | '(' | ')') && !c.is_whitespace()
            })
            .collect();
        if non_music.is_empty()
            || trimmed.starts_with('\u{266A}')
            || trimmed.starts_with('\u{266B}')
        {
            return true;
        }
    }
    let no_html = sub_re().html_tag.replace_all(trimmed, "");
    let s = no_html.trim();
    if s.is_empty() {
        return true;
    }
    (s.starts_with('[') && s.ends_with(']') && !s[1..s.len() - 1].contains('['))
        || (s.starts_with('(') && s.ends_with(')') && !s[1..s.len() - 1].contains('('))
}

fn extract_dialogue_onsets(cues: &[SubtitleCue]) -> Vec<f64> {
    let mut filtered: Vec<f64> = cues
        .iter()
        .filter(|c| c.start_sec.is_finite() && c.end_sec > c.start_sec && !is_hi_or_music_only_cue(&c.text))
        .map(|c| c.start_sec)
        .collect();
    if filtered.len() < 8 {
        filtered = cues
            .iter()
            .filter(|c| c.start_sec.is_finite() && c.end_sec > c.start_sec && !c.text.trim().is_empty())
            .map(|c| c.start_sec)
            .collect();
    }
    filtered.sort_by(f64::total_cmp);
    // Deduplicate near-simultaneous onsets within 150ms.
    let mut deduped: Vec<f64> = Vec::with_capacity(filtered.len());
    for t in filtered {
        if deduped.last().map(|&prev| (t - prev) >= 0.15).unwrap_or(true) {
            deduped.push(t);
        }
    }
    deduped
}

fn nearest_scaled_match(sorted_tgt: &[f64], a: f64, b: f64, ref_t: f64) -> Option<(f64, f64)> {
    if sorted_tgt.is_empty() || a <= 0.0 {
        return None;
    }
    let query_t = (ref_t - b) / a;
    let idx = sorted_tgt.partition_point(|&t| t < query_t);
    let mut best: Option<(f64, f64)> = None;
    for cand_idx in [idx.saturating_sub(1), idx] {
        if let Some(&t) = sorted_tgt.get(cand_idx) {
            let err = (ref_t - (a * t + b)).abs();
            if best.map(|(_, be)| err < be).unwrap_or(true) {
                best = Some((t, err));
            }
        }
    }
    best
}

fn median_f64(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        0.5 * (values[mid - 1] + values[mid])
    }
}

/// Pure-Rust embedded-to-online anchor auto-sync (`< 5ms`).
///
/// Computes an affine transform `(affine_a, offset_b)` aligning `target_cues` onto `ref_cues`
/// (`t_ref ≈ affine_a * t_target + offset_b`) by stripping HI/music cues, cross-correlating
/// onset impulses across standard cinema/TV FPS ratios (`|Δ| <= 90s`, 100ms bins, Gaussian
/// smoothing), refining via robust median / Huber IRLS regression, and enforcing a strict
/// confidence gate (`matched_ratio >= 0.30 && peak_snr >= 2.0`).
pub fn compute_anchor_alignment(
    ref_cues: &[SubtitleCue],
    target_cues: &[SubtitleCue],
) -> Option<AnchorSyncResult> {
    const MAX_LAG_SEC: f64 = 90.0;
    const BINS_PER_SEC: f64 = 10.0; // 100ms bins
    const HALF_BINS: usize = 900; // [-90.0s .. +90.0s]
    const NUM_BINS: usize = HALF_BINS * 2 + 1; // 1801 bins
    const CANDIDATE_RATIOS: &[f64] = &[
        1.0,
        23.976 / 25.0,
        25.0 / 23.976,
        24.0 / 23.976,
        23.976 / 24.0,
        25.0 / 24.0,
        24.0 / 25.0,
    ];
    // Precomputed 1D Gaussian kernel with sigma = 200ms (2 bins), radius = 6 bins.
    const GAUSS_RADIUS: usize = 6;
    const GAUSS_KERNEL: [f64; 13] = [
        0.011_108_997,
        0.043_936_934,
        0.135_335_283,
        0.324_652_467,
        0.606_530_660,
        0.882_496_903,
        1.0,
        0.882_496_903,
        0.606_530_660,
        0.324_652_467,
        0.135_335_283,
        0.043_936_934,
        0.011_108_997,
    ];

    let ref_onsets = extract_dialogue_onsets(ref_cues);
    let tgt_onsets = extract_dialogue_onsets(target_cues);
    if ref_onsets.len() < 8 || tgt_onsets.len() < 8 {
        return None;
    }

    let mut hist = vec![0.0f64; NUM_BINS];
    let mut smooth = vec![0.0f64; NUM_BINS];
    let mut scaled_tgt = vec![0.0f64; tgt_onsets.len()];

    struct CoarseCandidate {
        a: f64,
        b: f64,
        inliers: usize,
        peak_snr: f64,
        score: f64,
    }
    let mut best: Option<CoarseCandidate> = None;

    for &a_cand in CANDIDATE_RATIOS {
        hist.fill(0.0);
        for (dst, &t) in scaled_tgt.iter_mut().zip(tgt_onsets.iter()) {
            *dst = t * a_cand;
        }

        // Two-pointer O(N * window) onset difference accumulation.
        let mut lo = 0usize;
        for &r in &ref_onsets {
            let min_st = r - (MAX_LAG_SEC + 0.05);
            let max_st = r + (MAX_LAG_SEC + 0.05);
            while lo < scaled_tgt.len() && scaled_tgt[lo] < min_st {
                lo += 1;
            }
            let mut j = lo;
            while j < scaled_tgt.len() && scaled_tgt[j] <= max_st {
                let delta = r - scaled_tgt[j];
                let bin = ((delta + MAX_LAG_SEC) * BINS_PER_SEC).round() as isize;
                if (0..NUM_BINS as isize).contains(&bin) {
                    hist[bin as usize] += 1.0;
                }
                j += 1;
            }
        }

        // Gaussian smoothing (sigma = 200ms).
        smooth.fill(0.0);
        for i in 0..NUM_BINS {
            let v = hist[i];
            if v == 0.0 {
                continue;
            }
            let k_start = GAUSS_RADIUS.saturating_sub(i);
            let k_end = (NUM_BINS - 1 + GAUSS_RADIUS - i).min(GAUSS_KERNEL.len() - 1);
            for (k_off, &w) in GAUSS_KERNEL[k_start..=k_end].iter().enumerate() {
                let dst_idx = i + (k_start + k_off) - GAUSS_RADIUS;
                smooth[dst_idx] += v * w;
            }
        }

        // Locate peak bin and compute out-of-peak SNR (excluding +/-1.5s around peak).
        let mut peak_bin = 0usize;
        let mut peak_val = 0.0f64;
        for (idx, &val) in smooth.iter().enumerate() {
            if val > peak_val {
                peak_val = val;
                peak_bin = idx;
            }
        }
        if peak_val <= 0.0 {
            continue;
        }

        let excl_lo = peak_bin.saturating_sub(15);
        let excl_hi = (peak_bin + 15).min(NUM_BINS - 1);
        let mut bg_sum = 0.0f64;
        let mut bg_sq = 0.0f64;
        let mut bg_n = 0usize;
        for (idx, &val) in smooth.iter().enumerate() {
            if idx >= excl_lo && idx <= excl_hi {
                continue;
            }
            bg_sum += val;
            bg_sq += val * val;
            bg_n += 1;
        }
        let bg_mean = if bg_n > 0 {
            bg_sum / (bg_n as f64)
        } else {
            0.0
        };
        let bg_var = if bg_n > 0 {
            ((bg_sq / (bg_n as f64)) - bg_mean * bg_mean).max(0.0)
        } else {
            0.0
        };
        let bg_std = bg_var.sqrt();
        let peak_snr = if bg_std > 1e-6 {
            (peak_val - bg_mean) / bg_std
        } else if peak_val >= 3.0 {
            12.0
        } else {
            0.0
        };

        let coarse_b = (peak_bin as f64 - HALF_BINS as f64) / BINS_PER_SEC;
        let mut inliers = 0usize;
        for &r in &ref_onsets {
            if let Some((_, err)) = nearest_scaled_match(&tgt_onsets, a_cand, coarse_b, r) {
                if err <= 0.65 {
                    inliers += 1;
                }
            }
        }

        // Tiny tie-breaker bonus for identity ratio a=1.0 when matches are indistinguishable.
        let identity_tie = if (a_cand - 1.0).abs() < 1e-9 {
            0.005
        } else {
            0.0
        };
        let score = (inliers as f64 / ref_onsets.len() as f64) + identity_tie + peak_snr * 0.002;
        if best.as_ref().map(|prev| score > prev.score).unwrap_or(true) {
            best = Some(CoarseCandidate {
                a: a_cand,
                b: coarse_b,
                inliers,
                peak_snr,
                score,
            });
        }
    }

    let coarse = best?;
    if coarse.inliers < 4 {
        return None;
    }

    // Collect coarse inlier pairs `(t_tgt, t_ref)` within +/-0.75s.
    let mut pairs: Vec<(f64, f64)> = Vec::with_capacity(coarse.inliers);
    for &r in &ref_onsets {
        if let Some((t, err)) = nearest_scaled_match(&tgt_onsets, coarse.a, coarse.b, r) {
            if err <= 0.75 {
                pairs.push((t, r));
            }
        }
    }
    if pairs.len() < 4 {
        return None;
    }

    // Baseline median-offset refinement at coarse `a`.
    let mut diffs: Vec<f64> = pairs.iter().map(|&(t, r)| r - coarse.a * t).collect();
    let median_b = median_f64(&mut diffs);
    let mut best_a = coarse.a;
    let mut best_b = median_b;

    // Robust Huber IRLS linear refinement when inliers span >= 120s.
    let min_t = pairs
        .iter()
        .map(|&(t, _)| t)
        .fold(f64::INFINITY, f64::min);
    let max_t = pairs
        .iter()
        .map(|&(t, _)| t)
        .fold(f64::NEG_INFINITY, f64::max);

    if pairs.len() >= 6 && (max_t - min_t) >= 120.0 {
        let mut cur_a = best_a;
        let mut cur_b = best_b;
        const HUBER_DELTA: f64 = 0.25;
        for _ in 0..4 {
            let mut sw = 0.0f64;
            let mut swt = 0.0f64;
            let mut swr = 0.0f64;
            let mut swtt = 0.0f64;
            let mut swtr = 0.0f64;
            for &(t, r) in &pairs {
                let res = (r - (cur_a * t + cur_b)).abs();
                let w = if res <= HUBER_DELTA {
                    1.0
                } else {
                    HUBER_DELTA / res
                };
                sw += w;
                swt += w * t;
                swr += w * r;
                swtt += w * t * t;
                swtr += w * t * r;
            }
            let denom = sw * swtt - swt * swt;
            if denom.abs() < 1e-9 || sw <= 0.0 {
                break;
            }
            let next_a = (sw * swtr - swt * swr) / denom;
            let next_b = (swr - next_a * swt) / sw;
            if next_a.is_finite() && next_b.is_finite() && (0.85..=1.18).contains(&next_a) {
                cur_a = next_a;
                cur_b = next_b;
            } else {
                break;
            }
        }

        // Compare Huber-refined (cur_a, cur_b) against coarse (best_a, best_b).
        let huber_loss = |a: f64, b: f64| -> (usize, f64) {
            let mut cnt = 0usize;
            let mut loss = 0.0f64;
            for &r in &ref_onsets {
                if let Some((_, err)) = nearest_scaled_match(&tgt_onsets, a, b, r) {
                    if err <= 0.55 {
                        cnt += 1;
                    }
                    let clamped = err.min(1.0);
                    loss += if clamped <= HUBER_DELTA {
                        0.5 * clamped * clamped
                    } else {
                        HUBER_DELTA * (clamped - 0.5 * HUBER_DELTA)
                    };
                }
            }
            (cnt, loss)
        };

        let (base_cnt, base_loss) = huber_loss(best_a, best_b);
        let (ref_cnt, ref_loss) = huber_loss(cur_a, cur_b);
        if ref_cnt > base_cnt || (ref_cnt == base_cnt && ref_loss < base_loss) {
            best_a = cur_a;
            best_b = cur_b;
        }
    }

    // Snap microscopic drift around 1.0 (< 0.00025) back to clean 1.0 and recompute median b.
    if (best_a - 1.0).abs() < 0.00025 {
        best_a = 1.0;
        let mut r_diffs: Vec<f64> = pairs.iter().map(|&(t, r)| r - t).collect();
        best_b = median_f64(&mut r_diffs);
    }

    if !(0.85..=1.18).contains(&best_a) || !best_b.is_finite() {
        return None;
    }

    // Final matched_ratio check within +/-0.55s.
    let mut final_inliers = 0usize;
    for &r in &ref_onsets {
        if let Some((_, err)) = nearest_scaled_match(&tgt_onsets, best_a, best_b, r) {
            if err <= 0.55 {
                final_inliers += 1;
            }
        }
    }
    let matched_ratio = final_inliers as f64 / ref_onsets.len() as f64;
    if matched_ratio < 0.30 || coarse.peak_snr < 2.0 {
        return None;
    }

    let r_norm = ((matched_ratio - 0.30) / 0.60).clamp(0.0, 1.0);
    let s_norm = ((coarse.peak_snr - 2.0) / 8.0).clamp(0.0, 1.0);
    let confidence_pct = (40.0 + 40.0 * r_norm + 19.0 * s_norm)
        .round()
        .clamp(1.0, 99.0) as u8;

    let suggested_fps_note = if (best_a - 1.0).abs() < 0.0005 {
        None
    } else if (best_a - (24.0 / 23.976)).abs() < 0.0005 {
        Some("24 → 23.976 fps".to_string())
    } else if (best_a - (23.976 / 24.0)).abs() < 0.0005 {
        Some("23.976 → 24 fps".to_string())
    } else if (best_a - (25.0 / 23.976)).abs() < 0.004 {
        Some("25 → 23.976 fps".to_string())
    } else if (best_a - (23.976 / 25.0)).abs() < 0.004 {
        Some("23.976 → 25 fps".to_string())
    } else if (best_a - (25.0 / 24.0)).abs() < 0.004 {
        Some("25 → 24 fps".to_string())
    } else if (best_a - (24.0 / 25.0)).abs() < 0.004 {
        Some("24 → 25 fps".to_string())
    } else if (best_a - 1.0).abs() >= 0.005 {
        Some(format!("Özel oran ({best_a:.4}×)"))
    } else {
        None
    };

    Some(AnchorSyncResult {
        affine_a: (best_a * 1_000_000.0).round() / 1_000_000.0,
        offset_b: (best_b * 1000.0).round() / 1000.0,
        matched_ratio,
        peak_snr: (coarse.peak_snr * 100.0).round() / 100.0,
        confidence_pct,
        suggested_fps_note,
    })
}

fn parse_timestamp_sec(raw: &str) -> Option<f64> {
    let caps = sub_re().ts_srt_vtt.captures(raw.trim())?;
    let hh: f64 = caps
        .get(1)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0.0);
    let mm: f64 = caps[2].parse().ok()?;
    let ss: f64 = caps[3].parse().ok()?;
    let ms_str = caps.get(4).map(|m| m.as_str()).unwrap_or("0");
    let padded = format!("{ms_str:0<3}");
    let ms: f64 = padded.get(..3).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    Some(hh * 3600.0 + mm * 60.0 + ss + ms / 1000.0)
}

fn parse_ass_time_sec(raw: &str) -> Option<f64> {
    let caps = sub_re().ts_ass.captures(raw.trim())?;
    let hh: f64 = caps[1].parse().ok()?;
    let mm: f64 = caps[2].parse().ok()?;
    let ss: f64 = caps[3].parse().ok()?;
    let frac = match caps.get(4).map(|m| m.as_str()) {
        Some(f) if f.len() == 2 => f.parse::<f64>().unwrap_or(0.0) / 100.0,
        Some(f) => {
            let padded = format!("{f:0<3}");
            padded
                .get(..3)
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0)
                / 1000.0
        }
        None => 0.0,
    };
    Some(hh * 3600.0 + mm * 60.0 + ss + frac)
}

pub fn seconds_to_vtt_time(sec: f64) -> String {
    let clamped = if sec.is_finite() && sec > 0.0 {
        sec
    } else {
        0.0
    };
    let total_ms = (clamped * 1000.0).round() as u64;
    let hh = total_ms / 3_600_000;
    let mm = (total_ms % 3_600_000) / 60_000;
    let ss = (total_ms % 60_000) / 1_000;
    let ms = total_ms % 1_000;
    format!("{hh:02}:{mm:02}:{ss:02}.{ms:03}")
}

fn seconds_to_srt_time(sec: f64) -> String {
    let clamped = if sec.is_finite() && sec > 0.0 {
        sec
    } else {
        0.0
    };
    let total_ms = (clamped * 1000.0).round() as u64;
    let hh = total_ms / 3_600_000;
    let mm = (total_ms % 3_600_000) / 60_000;
    let ss = (total_ms % 60_000) / 1_000;
    let ms = total_ms % 1_000;
    format!("{hh:02}:{mm:02}:{ss:02},{ms:03}")
}

fn clean_cue_text(text: &str) -> String {
    sub_re()
        .ass_tag
        .replace_all(text, "")
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .trim()
        .to_string()
}

/// Cleans ASS/SSA dialogue text:
/// - Strips ALL `{...}` override blocks and `{comments}`
/// - Tracks `\p<n>` vector drawing mode (`{\p1}...{\p0}` / `{\p2}...`), discarding vector
///   drawing coordinates completely so raw `m 0 0 l 100 0...` paths never render on screen
/// - Converts `\N`, `\n` -> `\n` and `\h` -> space.
fn clean_ass_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut drawing_mode = false;
    let mut rest = raw;

    while let Some(open) = rest.find('{') {
        if !drawing_mode {
            out.push_str(&rest[..open]);
        }
        let after_open = &rest[open + 1..];
        let Some(close) = after_open.find('}') else {
            // Unclosed `{` -> stop stripping safely.
            break;
        };
        let tag_body = &after_open[..close];

        // Scan `\p<digits>` commands inside `{...}` (distinguishing `\p1`/`\p0` from `\pos`/`\pbo`).
        let bytes = tag_body.as_bytes();
        let mut i = 0usize;
        while i + 2 < bytes.len() {
            if bytes[i] == b'\\'
                && (bytes[i + 1] == b'p' || bytes[i + 1] == b'P')
                && bytes[i + 2].is_ascii_digit()
            {
                let mut j = i + 2;
                let mut val = 0u32;
                while j < bytes.len() && bytes[j].is_ascii_digit() {
                    val = val.saturating_mul(10).saturating_add(u32::from(bytes[j] - b'0'));
                    j += 1;
                }
                drawing_mode = val > 0;
                i = j;
            } else {
                i += 1;
            }
        }

        rest = &after_open[close + 1..];
    }

    if !drawing_mode {
        out.push_str(rest);
    }

    out.replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn looks_like_ass_script(normalized: &str) -> bool {
    for raw_line in normalized.lines().take(60) {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line
            .get(..13)
            .map(|p| p.eq_ignore_ascii_case("[script info]"))
            .unwrap_or(false)
            || line
                .get(..8)
                .map(|p| p.eq_ignore_ascii_case("[events]"))
                .unwrap_or(false)
            || line
                .get(..9)
                .map(|p| p.eq_ignore_ascii_case("dialogue:"))
                .unwrap_or(false)
        {
            return true;
        }
    }
    false
}

fn parse_ass_cues(normalized: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut start_idx = 1usize;
    let mut end_idx = 2usize;
    let mut text_idx = 9usize;
    let mut seen_section = false;
    let mut in_events = false;

    for raw_line in normalized.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            seen_section = true;
            in_events = line.eq_ignore_ascii_case("[events]");
            continue;
        }
        if (in_events || !seen_section)
            && line
                .get(..7)
                .map(|p| p.eq_ignore_ascii_case("format:"))
                .unwrap_or(false)
        {
            let cols: Vec<String> = line[7..]
                .split(',')
                .map(|c| c.trim().to_ascii_lowercase())
                .collect();
            if let Some(i) = cols.iter().position(|c| c == "start") {
                start_idx = i;
            }
            if let Some(i) = cols.iter().position(|c| c == "end") {
                end_idx = i;
            }
            if let Some(i) = cols.iter().position(|c| c == "text") {
                text_idx = i;
            }
            continue;
        }
        if (in_events || !seen_section)
            && line
                .get(..9)
                .map(|p| p.eq_ignore_ascii_case("dialogue:"))
                .unwrap_or(false)
        {
            let body = line[9..].trim();
            let max_col = start_idx.max(end_idx).max(text_idx);
            let split_limit = if text_idx == max_col {
                text_idx + 1
            } else {
                max_col + 1
            };
            let parts: Vec<&str> = body.splitn(split_limit, ',').collect();
            let (Some(start_raw), Some(end_raw), Some(text_raw)) = (
                parts.get(start_idx).copied(),
                parts.get(end_idx).copied(),
                parts.get(text_idx).copied(),
            ) else {
                continue;
            };
            if let (Some(start), Some(end)) =
                (parse_ass_time_sec(start_raw), parse_ass_time_sec(end_raw))
            {
                let text = clean_ass_text(text_raw);
                if end > start && !text.is_empty() {
                    cues.push(SubtitleCue {
                        start_sec: start,
                        end_sec: end,
                        text,
                    });
                }
            }
        }
    }
    cues.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    cues
}

/// Parses MicroDVD `.sub` (`{start_frame}{end_frame}text`, optional `{1}{1}23.976` header FPS,
/// `|` -> `\n`, stripping `{y:*}` / `{f:*}` / `{c:*}` formatting tags).
fn parse_microdvd_cues(normalized: &str, video_fps: Option<f64>) -> Vec<SubtitleCue> {
    let re = sub_re();
    let mut fps = video_fps
        .filter(|f| f.is_finite() && (10.0..=120.0).contains(f))
        .unwrap_or(23.976);
    let mut raw_entries: Vec<(u64, u64, String)> = Vec::new();
    let mut checked_header = false;

    for raw_line in normalized.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Some(caps) = re.microdvd_line.captures(line) else {
            continue;
        };
        let Ok(start_frame) = caps[1].parse::<u64>() else {
            continue;
        };
        let Ok(end_frame) = caps[2].parse::<u64>() else {
            continue;
        };
        let payload = caps[3].trim();

        if !checked_header {
            checked_header = true;
            if start_frame <= 1 && end_frame <= 1 {
                let candidate = payload.replace(',', ".");
                if let Ok(hdr_fps) = candidate.trim().parse::<f64>() {
                    if hdr_fps.is_finite() && (10.0..=120.0).contains(&hdr_fps) {
                        fps = hdr_fps;
                        continue;
                    }
                }
            }
        }

        if end_frame <= start_frame {
            continue;
        }
        let without_tags = re.microdvd_tag.replace_all(payload, "");
        let cleaned = without_tags
            .replace('|', "\n")
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !cleaned.is_empty() {
            raw_entries.push((start_frame, end_frame, cleaned));
        }
    }

    let mut cues: Vec<SubtitleCue> = raw_entries
        .into_iter()
        .filter_map(|(sf, ef, text)| {
            let start_sec = ((sf as f64 / fps) * 1000.0).round() / 1000.0;
            let end_sec = ((ef as f64 / fps) * 1000.0).round() / 1000.0;
            if end_sec > start_sec {
                Some(SubtitleCue {
                    start_sec,
                    end_sec,
                    text,
                })
            } else {
                None
            }
        })
        .collect();
    cues.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    cues
}

/// Parses SubViewer `.sub` (`HH:MM:SS.cc,HH:MM:SS.cc`, `[br]` -> `\n`).
fn parse_subviewer_cues(normalized: &str) -> Vec<SubtitleCue> {
    let re = sub_re();
    let mut cues = Vec::new();
    let mut cur_timing: Option<(f64, f64)> = None;
    let mut lines: Vec<String> = Vec::new();

    let flush_sv = |out: &mut Vec<SubtitleCue>,
                    timing: &mut Option<(f64, f64)>,
                    buf: &mut Vec<String>| {
        if let Some((start_sec, end_sec)) = timing.take() {
            if end_sec > start_sec && !buf.is_empty() {
                let joined = buf.join("\n");
                let replaced = re.subviewer_br.replace_all(&joined, "\n");
                let text = replaced
                    .lines()
                    .map(|l| clean_cue_text(l))
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                if !text.is_empty() {
                    out.push(SubtitleCue {
                        start_sec,
                        end_sec,
                        text,
                    });
                }
            }
        }
        buf.clear();
    };

    for raw_line in normalized.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            flush_sv(&mut cues, &mut cur_timing, &mut lines);
            continue;
        }
        if let Some(caps) = re.subviewer_timing.captures(trimmed) {
            flush_sv(&mut cues, &mut cur_timing, &mut lines);
            if let (Some(s), Some(e)) = (
                parse_ass_time_sec(&caps[1]),
                parse_ass_time_sec(&caps[2]),
            ) {
                cur_timing = Some((s, e));
            }
            continue;
        }
        if cur_timing.is_some() {
            lines.push(trimmed.to_string());
        }
    }
    flush_sv(&mut cues, &mut cur_timing, &mut lines);

    cues.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    cues
}

fn parse_cue_timing_line(line: &str) -> Option<(f64, f64)> {
    let (start_raw, end_raw_full) = line.split_once("-->")?;
    let end_raw = end_raw_full.trim().split_whitespace().next()?;
    let start = parse_timestamp_sec(start_raw)?;
    let end = parse_timestamp_sec(end_raw)?;
    Some((start, end))
}

fn flush_cue(cues: &mut Vec<SubtitleCue>, start_sec: f64, end_sec: f64, lines: &mut Vec<String>) {
    if end_sec > start_sec && !lines.is_empty() {
        let text = lines
            .iter()
            .map(|l| clean_cue_text(l))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            cues.push(SubtitleCue {
                start_sec,
                end_sec,
                text,
            });
        }
    }
    lines.clear();
}

/// Parses SRT, WebVTT, ASS/SSA, MicroDVD (`.sub`), and SubViewer (`.sub`) subtitle text.
/// Accepts optional `video_fps` as fallback framerate for MicroDVD files without a `{1}{1}FPS` header.
pub fn parse_subtitle_cues_with_fps(raw_text: &str, video_fps: Option<f64>) -> Vec<SubtitleCue> {
    let normalized = raw_text
        .trim_start_matches('\u{FEFF}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if looks_like_ass_script(trimmed) {
        let ass_cues = parse_ass_cues(trimmed);
        if !ass_cues.is_empty() {
            return ass_cues;
        }
    }

    enum ParserState {
        Seeking,
        SkippingBlock,
        ReadingText {
            start_sec: f64,
            end_sec: f64,
            lines: Vec<String>,
        },
    }

    let mut cues = Vec::new();
    let mut state = ParserState::Seeking;

    for raw_line in normalized.lines() {
        let trimmed_line = raw_line.trim();
        match &mut state {
            ParserState::Seeking => {
                if trimmed_line.is_empty() {
                    continue;
                }
                if trimmed_line
                    .get(..6)
                    .map(|p| p.eq_ignore_ascii_case("WEBVTT"))
                    .unwrap_or(false)
                {
                    continue;
                }
                if trimmed_line.eq_ignore_ascii_case("STYLE")
                    || trimmed_line.eq_ignore_ascii_case("REGION")
                    || trimmed_line.eq_ignore_ascii_case("NOTE")
                    || trimmed_line
                        .get(..5)
                        .map(|p| p.eq_ignore_ascii_case("NOTE "))
                        .unwrap_or(false)
                    || trimmed_line
                        .get(..5)
                        .map(|p| p.eq_ignore_ascii_case("NOTE\t"))
                        .unwrap_or(false)
                {
                    state = ParserState::SkippingBlock;
                    continue;
                }
                if let Some((start_sec, end_sec)) = parse_cue_timing_line(trimmed_line) {
                    state = ParserState::ReadingText {
                        start_sec,
                        end_sec,
                        lines: Vec::new(),
                    };
                }
            }
            ParserState::SkippingBlock => {
                if trimmed_line.is_empty() {
                    state = ParserState::Seeking;
                }
            }
            ParserState::ReadingText {
                start_sec,
                end_sec,
                lines,
            } => {
                if trimmed_line.is_empty() {
                    let s = *start_sec;
                    let e = *end_sec;
                    flush_cue(&mut cues, s, e, lines);
                    state = ParserState::Seeking;
                } else if let Some((next_start, next_end)) = parse_cue_timing_line(trimmed_line) {
                    // Recover cleanly when an SRT cue is missing a blank line before the next index + timing.
                    if lines
                        .last()
                        .map(|l| {
                            let t = l.trim();
                            !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit())
                        })
                        .unwrap_or(false)
                    {
                        lines.pop();
                    }
                    let s = *start_sec;
                    let e = *end_sec;
                    flush_cue(&mut cues, s, e, lines);
                    state = ParserState::ReadingText {
                        start_sec: next_start,
                        end_sec: next_end,
                        lines: Vec::new(),
                    };
                } else {
                    lines.push(raw_line.trim_end().to_string());
                }
            }
        }
    }

    if let ParserState::ReadingText {
        start_sec,
        end_sec,
        mut lines,
    } = state
    {
        flush_cue(&mut cues, start_sec, end_sec, &mut lines);
    }

    if !cues.is_empty() {
        cues.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
        return cues;
    }

    let mdvd = parse_microdvd_cues(trimmed, video_fps);
    if !mdvd.is_empty() {
        return mdvd;
    }

    parse_subviewer_cues(trimmed)
}

/// Parses SRT, WebVTT, ASS/SSA, MicroDVD, and SubViewer subtitle text (delegating to
/// `parse_subtitle_cues_with_fps` with `video_fps = None`).
pub fn parse_subtitle_cues(raw_text: &str) -> Vec<SubtitleCue> {
    parse_subtitle_cues_with_fps(raw_text, None)
}

/// Sanitizes cue text for WebVTT/SRT output: collapses blank lines (`\n\n` / whitespace-only
/// lines) that would prematurely terminate a WebVTT cue, and escapes `-->` to `—>`.
fn sanitize_cue_body_for_export(text: &str) -> String {
    let normalized = text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace("-->", "—>");
    normalized
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn cues_to_vtt(cues: &[SubtitleCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        let body = sanitize_cue_body_for_export(&cue.text);
        if body.is_empty() {
            continue;
        }
        out.push_str(&seconds_to_vtt_time(cue.start_sec));
        out.push_str(" --> ");
        out.push_str(&seconds_to_vtt_time(cue.end_sec));
        out.push('\n');
        out.push_str(&body);
        out.push_str("\n\n");
    }
    out
}

/// Exports `SubtitleCue` slice to clean UTF-8 SubRip (`.srt`) format with 1-based sequential
/// cue indices, comma milliseconds, and sanitized cue bodies.
pub fn cues_to_srt(cues: &[SubtitleCue]) -> String {
    let mut out = String::with_capacity(cues.len() * 64);
    let mut idx = 1usize;
    for cue in cues {
        let body = sanitize_cue_body_for_export(&cue.text);
        if body.is_empty() {
            continue;
        }
        let end = if cue.end_sec > cue.start_sec {
            cue.end_sec
        } else {
            cue.start_sec + 0.1
        };
        out.push_str(&idx.to_string());
        out.push('\n');
        out.push_str(&seconds_to_srt_time(cue.start_sec));
        out.push_str(" --> ");
        out.push_str(&seconds_to_srt_time(end));
        out.push('\n');
        out.push_str(&body);
        out.push_str("\n\n");
        idx += 1;
    }
    out
}

pub fn srt_to_vtt(raw_text: &str) -> String {
    let cues = parse_subtitle_cues(raw_text);
    cues_to_vtt(&cues)
}

/// Builds a combined Dual-Subtitle WebVTT file stacking English above Turkish for players
/// without a secondary-sid slot or as a portable single-file `.vtt`.
pub fn cues_to_dual_vtt(primary_tr: &[SubtitleCue], secondary_en: &[SubtitleCue]) -> String {
    let mut combined = Vec::with_capacity(primary_tr.len());
    for (idx, tr) in primary_tr.iter().enumerate() {
        if tr.text.trim().is_empty() {
            continue;
        }
        let en_text = secondary_en
            .get(idx)
            .filter(|e| (e.start_sec - tr.start_sec).abs() < 1.0)
            .map(|e| e.text.as_str())
            .unwrap_or("");
        let merged = if en_text.is_empty() || en_text == tr.text {
            tr.text.clone()
        } else {
            format!("{en_text}\n{}", tr.text)
        };
        combined.push(SubtitleCue {
            start_sec: tr.start_sec,
            end_sec: tr.end_sec,
            text: merged,
        });
    }
    cues_to_vtt(&combined)
}

/// Lightweight offline `"tr"` / `"en"` / `"und"` language detector for manually imported subtitles.
pub fn detect_subtitle_language_from_cues(cues: &[SubtitleCue]) -> &'static str {
    if cues.is_empty() {
        return "und";
    }
    const TR_WORDS: &[&str] = &[
        "bir", "ve", "bu", "de", "da", "için", "ile", "ama", "ben", "sen", "biz", "siz", "var",
        "yok", "değil", "ne", "mi", "mı", "mu", "mü", "evet", "hayır", "tamam", "hadi", "şimdi",
        "burada", "neden", "nasıl", "kim", "şey", "çok", "daha", "gibi", "kadar", "bana", "sana",
        "beni", "seni", "onu", "oldu", "olur", "geldin", "git", "gel", "bak", "lütfen",
    ];
    const EN_WORDS: &[&str] = &[
        "the", "and", "you", "that", "have", "for", "not", "with", "this", "but", "from", "they",
        "what", "are", "was", "were", "your", "just", "know", "don't", "can't", "i'm", "it's",
        "we're", "you're", "there", "here", "about", "would", "could", "should", "going", "think",
        "right", "yeah", "okay", "wait", "please", "thank", "sorry", "where", "when", "why",
        "who", "will", "been",
    ];

    let step = (cues.len() / 80).max(1);
    let mut tr_score = 0usize;
    let mut tr_unique_chars = 0usize;
    let mut en_score = 0usize;

    for cue in cues.iter().step_by(step).take(80) {
        let stripped = sub_re().html_tag.replace_all(&cue.text, " ");
        for ch in stripped.chars() {
            match ch {
                'ğ' | 'Ğ' | 'ş' | 'Ş' | 'ı' | 'İ' => {
                    tr_score += 3;
                    tr_unique_chars += 1;
                }
                'ç' | 'Ç' | 'ö' | 'Ö' | 'ü' | 'Ü' => {
                    tr_score += 1;
                }
                _ => {}
            }
        }
        for raw_tok in stripped.split(|c: char| !c.is_alphabetic() && c != '\'') {
            let tok = raw_tok.trim_matches('\'');
            if tok.len() < 2 {
                continue;
            }
            let low = tok.to_lowercase();
            if TR_WORDS.contains(&low.as_str()) {
                tr_score += 2;
            } else if EN_WORDS.contains(&low.as_str()) {
                en_score += 2;
            }
        }
    }

    if (tr_score >= 4 && tr_score * 2 > en_score * 3)
        || (tr_unique_chars >= 3 && tr_score > en_score)
        || (tr_score >= 2 && en_score == 0)
    {
        "tr"
    } else if (en_score >= 4 && en_score * 2 > tr_score * 3) || (en_score >= 2 && tr_score == 0) {
        "en"
    } else {
        "und"
    }
}

// ============================================================================
// ATOMIC WINDOWS FILE REPLACEMENT, PER-EPISODE SYNC MEMORY & MANUAL SUBS
// ============================================================================

#[cfg(target_os = "windows")]
mod win_atomic {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;

    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(
            lpExistingFileName: *const u16,
            lpNewFileName: *const u16,
            dwFlags: u32,
        ) -> i32;
    }

    fn to_wide_nul(path: &Path) -> Vec<u16> {
        OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(super) fn replace_file_atomic(tmp: &Path, dest: &Path) -> std::io::Result<()> {
        let src_w = to_wide_nul(tmp);
        let dst_w = to_wide_nul(dest);
        for attempt in 0..4u32 {
            let ok = unsafe {
                MoveFileExW(
                    src_w.as_ptr(),
                    dst_w.as_ptr(),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
            };
            if ok != 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            let code = err.raw_os_error().unwrap_or(0);
            if attempt < 3 && (code == 32 || code == 5) {
                std::thread::sleep(std::time::Duration::from_millis(12 * u64::from(attempt + 1)));
                continue;
            }
            return Err(err);
        }
        Err(std::io::Error::last_os_error())
    }
}

/// Atomically writes `bytes` to `dest` via a unique flushed sibling temp file + Win32
/// `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows
/// (or POSIX `rename` on Unix). Never truncates `dest` in-place while readers (`libmpv`) reload.
pub(crate) fn write_file_atomic_win32(dest: &Path, bytes: &[u8]) -> Result<()> {
    static ATOMIC_SEQ: AtomicU64 = AtomicU64::new(1);

    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Dizin oluşturulamadı: {}", parent.display()))?;
        }
    }

    let seq = ATOMIC_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(
        "{}.{}.{}.{}.tmp",
        dest.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("sub.vtt"),
        std::process::id(),
        seq,
        nanos
    );
    let tmp_path = dest.with_file_name(tmp_name);

    {
        let mut file = fs::File::create(&tmp_path)
            .with_context(|| format!("Geçici dosya oluşturulamadı: {}", tmp_path.display()))?;
        file.write_all(bytes)
            .with_context(|| format!("Geçici dosyaya yazılamadı: {}", tmp_path.display()))?;
        file.sync_all()
            .with_context(|| format!("Geçici dosya diske aktarılamadı: {}", tmp_path.display()))?;
    }

    #[cfg(target_os = "windows")]
    let move_res = win_atomic::replace_file_atomic(&tmp_path, dest);

    #[cfg(not(target_os = "windows"))]
    let move_res = fs::rename(&tmp_path, dest);

    if let Err(err) = move_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(anyhow!(
            "Dosya atomik olarak güncellenemedi ({}): {err}",
            dest.display()
        ));
    }
    Ok(())
}

/// Atomically renames/replaces `src` onto `dest` using Win32
/// `MoveFileExW(..., MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` on Windows
/// (or POSIX `rename` on Unix).
pub(crate) fn rename_file_atomic_win32(src: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Dizin oluşturulamadı: {}", parent.display()))?;
        }
    }
    #[cfg(target_os = "windows")]
    let move_res = win_atomic::replace_file_atomic(src, dest);
    #[cfg(not(target_os = "windows"))]
    let move_res = fs::rename(src, dest);

    move_res.map_err(|err| {
        anyhow!(
            "Dosya atomik olarak taşınamadı ({} -> {}): {err}",
            src.display(),
            dest.display()
        )
    })
}

pub const SUB_PREFS_MAX_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubEpisodePref {
    pub sub_fingerprint: String,
    pub sub_delay: f64,
    pub affine_a: f64,
    pub affine_b: f64,
    pub manual_vtt_path: Option<String>,
    pub manual_label: Option<String>,
    pub updated_at: i64,
}

impl Default for SubEpisodePref {
    fn default() -> Self {
        Self {
            sub_fingerprint: String::new(),
            sub_delay: 0.0,
            affine_a: 1.0,
            affine_b: 0.0,
            manual_vtt_path: None,
            manual_label: None,
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SubPrefsStore {
    #[serde(default)]
    pub entries: HashMap<String, SubEpisodePref>,
}

fn unix_now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl SubPrefsStore {
    /// Returns `%APPDATA%\aether-gpui\sub_prefs.json`.
    pub fn file_path() -> PathBuf {
        app_data_dir().join("sub_prefs.json")
    }

    /// Loads the persistent per-episode subtitle sync/manual preference store from disk.
    pub fn load() -> Self {
        Self::load_from(&Self::file_path())
    }

    /// Loads `SubPrefsStore` from an explicit JSON file path (returns empty store if missing/corrupt).
    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let mut store: Self = serde_json::from_str(&raw).unwrap_or_default();
        store.enforce_lru_cap();
        store
    }

    /// Atomically persists the preference store to `%APPDATA%\aether-gpui\sub_prefs.json`.
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::file_path())
    }

    /// Atomically persists the preference store to an explicit JSON path.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_vec_pretty(self)
            .context("Altyazı tercihleri JSON olarak serileştirilemedi.")?;
        write_file_atomic_win32(path, &json)
    }

    pub fn get(&self, ep_key: &str) -> Option<&SubEpisodePref> {
        self.entries.get(ep_key)
    }

    pub fn upsert(&mut self, ep_key: impl Into<String>, mut pref: SubEpisodePref) {
        if pref.updated_at <= 0 {
            pref.updated_at = unix_now_secs();
        }
        pref.sub_delay = clamp_sub_delay(pref.sub_delay);
        pref.affine_a = if pref.affine_a.is_finite() {
            pref.affine_a.clamp(0.85, 1.18)
        } else {
            1.0
        };
        if !pref.affine_b.is_finite() {
            pref.affine_b = 0.0;
        }
        self.entries.insert(ep_key.into(), pref);
        self.enforce_lru_cap();
    }

    pub fn clear_manual(&mut self, ep_key: &str) -> bool {
        if let Some(pref) = self.entries.get_mut(ep_key) {
            let changed = pref.manual_vtt_path.is_some() || pref.manual_label.is_some();
            pref.manual_vtt_path = None;
            pref.manual_label = None;
            if changed {
                pref.updated_at = unix_now_secs();
            }
            changed
        } else {
            false
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn enforce_lru_cap(&mut self) {
        if self.entries.len() <= SUB_PREFS_MAX_ENTRIES {
            return;
        }
        let mut keys_by_age: Vec<(String, i64)> = self
            .entries
            .iter()
            .map(|(k, v)| (k.clone(), v.updated_at))
            .collect();
        keys_by_age.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
        let to_drop = self.entries.len().saturating_sub(SUB_PREFS_MAX_ENTRIES);
        for (k, _) in keys_by_age.into_iter().take(to_drop) {
            self.entries.remove(&k);
        }
    }
}

/// Returns `%APPDATA%\aether-gpui\manual-subs\` (created automatically).
pub fn manual_subtitles_dir() -> PathBuf {
    let dir = app_data_dir().join("manual-subs");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Atomically persists a manually imported subtitle `.vtt` into `%APPDATA%\aether-gpui\manual-subs\<fnv_hash>.vtt`
/// so user-imported subtitles survive reboots cleanly.
pub fn save_manual_subtitle_vtt(episode_key: &str, vtt_content: &str) -> Result<PathBuf> {
    let dir = manual_subtitles_dir();
    save_manual_subtitle_vtt_in_dir(&dir, episode_key, vtt_content)
}

/// Atomically persists a manual subtitle `.vtt` into an explicit directory (for isolated testing).
pub fn save_manual_subtitle_vtt_in_dir(
    dir: &Path,
    episode_key: &str,
    vtt_content: &str,
) -> Result<PathBuf> {
    fs::create_dir_all(dir)
        .with_context(|| format!("Yerel altyazı dizini oluşturulamadı: {}", dir.display()))?;
    let hash = hash_subtitle_key(episode_key.trim());
    let dest = dir.join(format!("{hash}.vtt"));
    write_file_atomic_win32(&dest, vtt_content.as_bytes())?;
    Ok(dest)
}

// ============================================================================
// STRICT SUBTITLE VALIDATION, ATOMIC VTT WRITE & LIVE DOWNLOADER
// ============================================================================

/// Stable 64-bit FNV-1a hex hash for subtitle disk caching.
pub fn hash_subtitle_key(input: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

/// Groups cues into translation-friendly batches (default: max 20 cues, max 1400 chars).
pub fn batch_cues_for_translation(
    cues: &[SubtitleCue],
    max_cues_per_batch: usize,
    max_chars_per_batch: usize,
) -> Vec<Vec<(usize, SubtitleCue)>> {
    let cap_cues = max_cues_per_batch.max(1);
    let cap_chars = max_chars_per_batch.max(120);
    let mut batches = Vec::new();
    let mut current: Vec<(usize, SubtitleCue)> = Vec::new();
    let mut char_sum = 0usize;

    for (idx, cue) in cues.iter().enumerate() {
        let len = cue.text.len() + 2;
        if !current.is_empty() && (current.len() >= cap_cues || char_sum + len > cap_chars) {
            batches.push(current);
            current = Vec::new();
            char_sum = 0;
        }
        current.push((idx, cue.clone()));
        char_sum += len;
    }

    if !current.is_empty() {
        batches.push(current);
    }
    batches
}

fn looks_like_binary_junk(bytes: &[u8]) -> bool {
    if bytes.is_empty() {
        return true;
    }
    // Reject known binary container magic headers (RAR, 7z, PDF, PNG, JPEG, ELF, EBML/MKV).
    const MAGIC_SIGS: &[&[u8]] = &[
        b"Rar!",
        b"7z\xBC\xAF",
        b"%PDF-",
        b"\x89PNG\r\n\x1A\n",
        b"\xFF\xD8\xFF",
        b"\x7FELF",
        b"\x1A\x45\xDF\xA3",
    ];
    if MAGIC_SIGS.iter().any(|sig| bytes.starts_with(sig)) {
        return true;
    }
    // UTF-16 LE / BE files (with or without BOM) legitimately contain NUL bytes.
    if bytes.starts_with(&[0xFF, 0xFE])
        || bytes.starts_with(&[0xFE, 0xFF])
        || detect_bomless_utf16(bytes).is_some()
    {
        return false;
    }
    let sample_len = bytes.len().min(8192);
    let sample = &bytes[..sample_len];
    let mut nul_count = 0usize;
    let mut ctrl_count = 0usize;
    for &b in sample {
        if b == 0 {
            nul_count += 1;
        } else if b < 0x20 && b != b'\t' && b != b'\n' && b != b'\r' && b != 0x0C && b != 0x1B {
            ctrl_count += 1;
        }
    }
    nul_count > 2 || (ctrl_count * 20) > sample_len
}

/// Detects HTML / Cloudflare / addon error pages returned with HTTP 200 instead of subtitle text.
pub fn looks_like_html_or_error_page(decoded: &str) -> bool {
    let head: String = decoded
        .trim_start_matches('\u{FEFF}')
        .trim_start()
        .chars()
        .take(2048)
        .collect::<String>()
        .to_ascii_lowercase();
    if head.starts_with("<!doctype")
        || head.starts_with("<html")
        || head.starts_with("<head")
        || head.starts_with("<body")
        || head.starts_with("<?xml")
    {
        return true;
    }
    let has_html_structure = head.contains("<!doctype html")
        || head.contains("<html")
        || (head.contains("<head>") && head.contains("<title>"))
        || head.contains("<script")
        || head.contains("<body");
    if has_html_structure {
        return true;
    }
    head.contains("cf-browser-verification")
        || head.contains("error_api_key_missing")
        || (head.contains("cloudflare") && head.contains("ray id"))
}

fn validate_cue_metrics(cues: &[SubtitleCue]) -> Result<(usize, f64, bool)> {
    let cue_count = cues.len();
    let span_sec = if cues.len() >= 2 {
        (cues.last().unwrap().end_sec - cues.first().unwrap().start_sec).max(0.0)
    } else if let Some(c) = cues.first() {
        (c.end_sec - c.start_sec).max(0.0)
    } else {
        0.0
    };

    let min_cues = if span_sec < 300.0 { 5 } else { 15 };
    if cue_count < min_cues {
        return Err(anyhow!(
            "Altyazı yetersiz satır içeriyor ({cue_count} satır, en az {min_cues} gerekli)."
        ));
    }

    let looks_forced = cue_count < 60 && span_sec > 900.0;
    Ok((cue_count, span_sec, looks_forced))
}

fn unpack_and_decode_subtitle_bytes(raw_bytes: &[u8]) -> Result<String> {
    let unpacked = unpack_subtitle_archive_bytes(raw_bytes)?;
    if unpacked.is_empty() {
        return Err(anyhow!("Altyazı içeriği boş."));
    }
    if unpacked.len() > MAX_SUBTITLE_DECOMPRESSED_BYTES {
        return Err(anyhow!("Altyazı boyutu 16 MiB sınırını aşıyor."));
    }
    if looks_like_binary_junk(&unpacked) {
        return Err(anyhow!("Altyazı geçerli metin değil (ikili veri tespit edildi)."));
    }

    let decoded = decode_subtitle_bytes(&unpacked);
    if looks_like_html_or_error_page(&decoded) {
        return Err(anyhow!("Altyazı yerine HTML hata sayfası döndürüldü."));
    }

    let mut total_chars = 0usize;
    let mut fffd_count = 0usize;
    for ch in decoded.chars() {
        total_chars += 1;
        if ch == '\u{FFFD}' {
            fffd_count += 1;
        }
    }
    if total_chars == 0 {
        return Err(anyhow!("Altyazı metni boş."));
    }
    if (fffd_count as f64 / total_chars as f64) > 0.03 {
        return Err(anyhow!("Altyazı karakter kodlaması bozuk (>%3 geçersiz karakter)."));
    }

    Ok(decoded)
}

/// Validates and converts manually imported subtitle bytes (`.srt`, `.vtt`, `.ass`, `.ssa`,
/// MicroDVD `.sub`, SubViewer `.sub`, `.zip`, `.gz`) to clean UTF-8 WebVTT + parsed cues.
/// Unlike strict auto-downloaded subtitles, explicit user files with `< 15` cues are accepted
/// as long as `>= 1` cue parses cleanly (emitting a soft `looks_forced = true` flag instead of
/// a hard rejection).
pub fn validate_and_convert_subtitle_bytes_manual(
    raw_bytes: &[u8],
    video_fps: Option<f64>,
) -> Result<(String, Vec<SubtitleCue>, usize, f64, bool)> {
    let decoded = unpack_and_decode_subtitle_bytes(raw_bytes)?;
    let cues = parse_subtitle_cues_with_fps(&decoded, video_fps);
    if cues.is_empty() {
        return Err(anyhow!("Altyazı dosyasında geçerli zamanlı satır bulunamadı."));
    }
    let cue_count = cues.len();
    let span_sec = if cues.len() >= 2 {
        (cues.last().unwrap().end_sec - cues.first().unwrap().start_sec).max(0.0)
    } else {
        (cues[0].end_sec - cues[0].start_sec).max(0.0)
    };
    let looks_forced = cue_count < 15 || (cue_count < 60 && span_sec > 900.0);
    let vtt = cues_to_vtt(&cues);
    Ok((vtt, cues, cue_count, span_sec, looks_forced))
}

fn validate_and_convert_subtitle_bytes_detailed(
    raw_bytes: &[u8],
) -> Result<(String, usize, f64, f64, bool)> {
    let decoded = unpack_and_decode_subtitle_bytes(raw_bytes)?;
    let cues = parse_subtitle_cues(&decoded);
    let (cue_count, span_sec, looks_forced) = validate_cue_metrics(&cues)?;
    let last_cue_end_sec = cues.last().map(|c| c.end_sec).unwrap_or(0.0);
    let vtt = cues_to_vtt(&cues);
    Ok((vtt, cue_count, span_sec, last_cue_end_sec, looks_forced))
}

/// Validates raw downloaded subtitle bytes (unpacking `.gz`/`.zip`, rejecting HTML error pages,
/// binary junk, `> 3%` `\u{FFFD}` replacement characters, and `< 15` valid cues / `< 5` for clips
/// `< 300s`), repairs Turkish mojibake, and converts to clean UTF-8 WebVTT.
pub fn validate_and_convert_subtitle_bytes(raw_bytes: &[u8]) -> Result<(String, usize, f64, bool)> {
    let (vtt, cue_count, span_sec, _, looks_forced) =
        validate_and_convert_subtitle_bytes_detailed(raw_bytes)?;
    Ok((vtt, cue_count, span_sec, looks_forced))
}

fn atomic_write_vtt(dest: &Path, content: &str) -> Result<()> {
    write_file_atomic_win32(dest, content.as_bytes())
}

/// Downloads, unpacks (`.gz`/`.zip`), strictly validates, repairs Turkish mojibake, and
/// atomically writes a normalized UTF-8 `.vtt` file to `%TEMP%\aether-gpui-subs\`.
pub async fn download_and_validate_subtitle_to_vtt(
    http: &reqwest::Client,
    url: &str,
    referer: Option<&str>,
    bypass_cache: bool,
) -> Result<ValidatedSubtitle> {
    let trimmed_url = url.trim();
    if (!trimmed_url.starts_with("http://") && !trimmed_url.starts_with("https://"))
        || is_fake_error_subtitle_url(trimmed_url)
    {
        return Err(anyhow!("Geçersiz veya hatalı eklenti altyazı bağlantısı."));
    }

    let hash = hash_subtitle_key(trimmed_url);
    let vtt_path = subtitle_cache_dir().join(format!("{hash}_orig.vtt"));
    if !bypass_cache && vtt_path.is_file() {
        if let Ok(meta) = fs::metadata(&vtt_path) {
            if meta.len() > 32 && meta.len() <= MAX_SUBTITLE_DECOMPRESSED_BYTES as u64 {
                if let Ok(existing) = fs::read_to_string(&vtt_path) {
                    if existing.starts_with("WEBVTT") {
                        let cues = parse_subtitle_cues(&existing);
                        if let Ok((cue_count, span_sec, looks_forced)) = validate_cue_metrics(&cues)
                        {
                            let last_cue_end_sec = cues.last().map(|c| c.end_sec).unwrap_or(0.0);
                            return Ok(ValidatedSubtitle {
                                vtt_path,
                                cue_count,
                                span_sec,
                                last_cue_end_sec,
                                looks_forced,
                            });
                        }
                    }
                }
            }
        }
    }

    let effective_referer = referer
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| infer_subtitle_referer(trimmed_url));

    let mut req = http
        .get(trimmed_url)
        .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
        .timeout(Duration::from_secs(10));
    if let Some(ref_val) = effective_referer {
        req = req.header(reqwest::header::REFERER, ref_val);
    }

    let resp = req
        .send()
        .await
        .with_context(|| format!("Altyazı indirilemedi: {trimmed_url}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!(
            "Altyazı sunucusu HTTP {} döndürdü.",
            resp.status().as_u16()
        ));
    }
    if let Some(content_len) = resp.content_length() {
        if content_len > MAX_SUBTITLE_RAW_BYTES as u64 {
            return Err(anyhow!("Altyazı yanıtı 16 MiB sınırını aşıyor."));
        }
    }

    let bytes = resp.bytes().await?;
    let (vtt, cue_count, span_sec, last_cue_end_sec, looks_forced) =
        validate_and_convert_subtitle_bytes_detailed(&bytes)?;
    atomic_write_vtt(&vtt_path, &vtt)?;
    Ok(ValidatedSubtitle {
        vtt_path,
        cue_count,
        span_sec,
        last_cue_end_sec,
        looks_forced,
    })
}

/// Downloads a remote subtitle URL, validates & decodes UTF-8/CP1254/archives cleanly, and
/// returns the normalized UTF-8 `.vtt` cache path ready for `libmpv` `sub-add`.
pub async fn download_subtitle_to_vtt(http: &reqwest::Client, url: &str) -> Result<PathBuf> {
    download_and_validate_subtitle_to_vtt(http, url, None, false)
        .await
        .map(|v| v.vtt_path)
}

/// Downloads an English subtitle URL and delegates translation cleanly to the true LLM
/// engine in `crate::core::ai_subtitles` (zero legacy machine translation).
pub async fn download_and_translate_subtitle_to_vtt(
    http: &reqwest::Client,
    url: &str,
) -> Result<TranslatedSubtitleResult> {
    let cues_en = crate::core::ai_subtitles::download_and_parse_subtitle_cues(http, url)
        .await
        .map_err(|e| anyhow!("{}", e.user_message_tr()))?;
    let cfg = crate::core::config::AiSubtitleConfig::default();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let media_ctx = crate::core::ai_subtitles::MediaSubtitleContext::default();
    let progress = crate::core::ai_subtitles::translate_cues_with_ai_progressive(
        http,
        &cfg,
        0,
        &cues_en,
        &media_ctx,
        url,
        true,
        cancel,
        |_| {},
    )
    .await
    .map_err(|e| anyhow!("{}", e.user_message_tr()))?;

    let vtt_raw = fs::read_to_string(&progress.vtt_path).unwrap_or_default();
    let cues_tr = parse_subtitle_cues(&vtt_raw);
    Ok(TranslatedSubtitleResult {
        vtt_path: progress.vtt_path,
        dual_vtt_path: progress.dual_vtt_path,
        cues_tr,
        cues_en,
        from_cache: progress.from_cache,
    })
}

// ============================================================================
// SKIP-INTRO CLIENT (TheIntroDB v4 + AniSkip v2)
// ============================================================================

pub fn parse_theintrodb_v4(json: &Value, duration_sec: Option<f64>) -> Vec<SkipSegment> {
    let Some(obj) = json.as_object() else {
        return Vec::new();
    };
    let dur = duration_sec
        .filter(|d| d.is_finite() && *d > 0.0)
        .unwrap_or(0.0);
    let kinds = [
        ("recap", SkipSegmentKind::Recap),
        ("intro", SkipSegmentKind::Intro),
        ("credits", SkipSegmentKind::Credits),
        ("preview", SkipSegmentKind::Preview),
    ];

    let mut segments = Vec::new();
    for (key, kind) in kinds {
        let Some(list) = obj.get(key).and_then(|v| v.as_array()) else {
            continue;
        };
        for item in list {
            let Some(start_ms) = item.get("start_ms").and_then(|v| v.as_f64()) else {
                continue;
            };
            if !start_ms.is_finite() || start_ms < 0.0 {
                continue;
            }
            let start_sec = start_ms / 1000.0;
            let mut is_end_credits = false;
            let end_sec = match item.get("end_ms").and_then(|v| v.as_f64()) {
                Some(em) if em.is_finite() => em / 1000.0,
                _ if kind == SkipSegmentKind::Credits => {
                    is_end_credits = true;
                    if dur > start_sec + 2.0 {
                        dur
                    } else {
                        start_sec + 180.0
                    }
                }
                _ => continue,
            };

            if end_sec - start_sec < 2.0 || (start_sec == 0.0 && end_sec == 0.0) {
                continue;
            }
            segments.push(SkipSegment {
                id: format!(
                    "{key}-{}-{}",
                    start_sec.round() as u64,
                    end_sec.round() as u64
                ),
                kind,
                start_sec,
                end_sec,
                is_end_credits,
            });
        }
    }

    segments.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    segments
}

pub fn parse_aniskip_v2(json: &Value) -> Vec<SkipSegment> {
    if !json.get("found").and_then(|v| v.as_bool()).unwrap_or(false) {
        return Vec::new();
    }
    let Some(results) = json.get("results").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut segments = Vec::new();
    for item in results {
        let Some(iv) = item.get("interval") else {
            continue;
        };
        let (Some(start), Some(end)) = (
            iv.get("startTime").and_then(|v| v.as_f64()),
            iv.get("endTime").and_then(|v| v.as_f64()),
        ) else {
            continue;
        };
        if !start.is_finite() || !end.is_finite() || end - start < 2.0 {
            continue;
        }
        let skip_type = item.get("skipType").and_then(|v| v.as_str()).unwrap_or("op");
        let kind = match skip_type {
            "ed" | "mixed-ed" => SkipSegmentKind::Credits,
            "recap" => SkipSegmentKind::Recap,
            _ => SkipSegmentKind::Intro,
        };
        segments.push(SkipSegment {
            id: format!(
                "ani-{skip_type}-{}-{}",
                start.round() as u64,
                end.round() as u64
            ),
            kind,
            start_sec: start,
            end_sec: end,
            is_end_credits: kind == SkipSegmentKind::Credits,
        });
    }
    segments.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    segments
}

pub async fn fetch_theintrodb_segments(
    http: &reqwest::Client,
    imdb_id: &str,
    season: Option<u32>,
    episode: Option<u32>,
    duration_sec: Option<f64>,
) -> Vec<SkipSegment> {
    let mut url = format!(
        "{THEINTRODB_V4_BASE}?imdb_id={}",
        urlencoding::encode(imdb_id.trim())
    );
    if let (Some(s), Some(e)) = (season, episode) {
        url.push_str(&format!("&season={s}&episode={e}"));
    }
    let req = async {
        let resp = http
            .get(&url)
            .timeout(Duration::from_secs(6))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok::<Vec<SkipSegment>, anyhow::Error>(Vec::new());
        }
        let json: Value = resp.json().await?;
        Ok(parse_theintrodb_v4(&json, duration_sec))
    };
    tokio::time::timeout(Duration::from_secs(6), req)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or_default()
}

pub async fn fetch_aniskip_segments(
    http: &reqwest::Client,
    mal_id: u32,
    episode: u32,
) -> Vec<SkipSegment> {
    let url = format!(
        "{ANISKIP_V2_BASE}/{mal_id}/{episode}?types=op&types=ed&types=recap&episodeLength=0"
    );
    let req = async {
        let resp = http
            .get(&url)
            .timeout(Duration::from_secs(6))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Ok::<Vec<SkipSegment>, anyhow::Error>(Vec::new());
        }
        let json: Value = resp.json().await?;
        Ok(parse_aniskip_v2(&json))
    };
    tokio::time::timeout(Duration::from_secs(6), req)
        .await
        .ok()
        .and_then(|r| r.ok())
        .unwrap_or_default()
}

pub async fn fetch_skip_segments(
    http: &reqwest::Client,
    imdb_id: Option<&str>,
    mal_id: Option<u32>,
    season: Option<u32>,
    episode: Option<u32>,
    duration_sec: Option<f64>,
) -> Vec<SkipSegment> {
    let mut all = Vec::new();
    let tidb_fut = async {
        if let Some(id) = imdb_id.filter(|s| !s.trim().is_empty()) {
            fetch_theintrodb_segments(http, id, season, episode, duration_sec).await
        } else {
            Vec::new()
        }
    };
    let ani_fut = async {
        if let (Some(mid), Some(ep)) = (mal_id, episode) {
            fetch_aniskip_segments(http, mid, ep).await
        } else {
            Vec::new()
        }
    };
    let (tidb, ani) = tokio::join!(tidb_fut, ani_fut);
    all.extend(tidb);
    if all.is_empty() {
        all.extend(ani);
    }
    all.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    all
}

pub fn active_skip_segment(
    segments: &[SkipSegment],
    current_time_sec: f64,
) -> Option<&SkipSegment> {
    segments
        .iter()
        .find(|s| current_time_sec >= s.start_sec && current_time_sec < s.end_sec - 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_sub(id: &str, lang: &str, url: &str, release: &str) -> SubtitleCandidate {
        SubtitleCandidate {
            id: id.into(),
            url: url.into(),
            lang: lang.into(),
            lang_code: normalize_lang(lang),
            label: release.into(),
            source: "OpenSubtitles v3".into(),
            movie_release_name: Some(release.into()),
            subtitle_file_name: None,
            release_group: None,
            encoding: Some("UTF-8".into()),
            downloads: 100,
            hearing_impaired: false,
            season: None,
            episode: None,
            match_score: 0,
            match_tier: MatchTier::Mid,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: false,
        }
    }

    fn build_synthetic_srt(cue_count: usize, step_sec: f64) -> String {
        let mut s = String::new();
        for i in 0..cue_count {
            let start = i as f64 * step_sec + 1.0;
            let end = start + (step_sec * 0.6).max(1.2);
            s.push_str(&format!(
                "{}\r\n{} --> {}\r\nTürkçe diyalog satırı #{i} — ğüşöçıİ.\r\n\r\n",
                i + 1,
                seconds_to_vtt_time(start).replace('.', ","),
                seconds_to_vtt_time(end).replace('.', ",")
            ));
        }
        s
    }

    /// Wraps raw payload in a valid RFC 1952 GZIP stream using an uncompressed RFC 1951 stored block.
    fn make_stored_gzip(payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x1F, 0x8B, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xFF];
        let mut pos = 0usize;
        while pos < payload.len() || (payload.is_empty() && pos == 0) {
            let chunk_len = (payload.len() - pos).min(65535);
            let is_final = pos + chunk_len >= payload.len();
            out.push(if is_final { 0x01 } else { 0x00 });
            let len16 = chunk_len as u16;
            let nlen16 = !len16;
            out.extend_from_slice(&len16.to_le_bytes());
            out.extend_from_slice(&nlen16.to_le_bytes());
            out.extend_from_slice(&payload[pos..pos + chunk_len]);
            pos += chunk_len;
            if payload.is_empty() {
                break;
            }
        }
        // Dummy CRC32 + ISIZE trailer (inflate_rfc1951 stops at BFINAL)
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out
    }

    /// Builds a valid ZIP archive containing one or more stored entries (with Central Directory + EOCD).
    fn make_stored_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd_entries: Vec<(u32, &str, &[u8])> = Vec::new();
        for (name, data) in files {
            let local_off = out.len() as u32;
            cd_entries.push((local_off, name, data));
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = 0 (stored)
            out.extend_from_slice(&0u16.to_le_bytes()); // mod time
            out.extend_from_slice(&0u16.to_le_bytes()); // mod date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc32
            out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // comp size
            out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // uncomp size
            out.extend_from_slice(&(name.len() as u16).to_le_bytes()); // name len
            out.extend_from_slice(&0u16.to_le_bytes()); // extra len
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(data);
        }
        let cd_off = out.len() as u32;
        for (local_off, name, data) in &cd_entries {
            out.extend_from_slice(b"PK\x01\x02");
            out.extend_from_slice(&20u16.to_le_bytes()); // version made by
            out.extend_from_slice(&20u16.to_le_bytes()); // version needed
            out.extend_from_slice(&0u16.to_le_bytes()); // flags
            out.extend_from_slice(&0u16.to_le_bytes()); // method = 0
            out.extend_from_slice(&0u16.to_le_bytes()); // time
            out.extend_from_slice(&0u16.to_le_bytes()); // date
            out.extend_from_slice(&0u32.to_le_bytes()); // crc32
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // extra
            out.extend_from_slice(&0u16.to_le_bytes()); // comment
            out.extend_from_slice(&0u16.to_le_bytes()); // disk
            out.extend_from_slice(&0u16.to_le_bytes()); // internal attr
            out.extend_from_slice(&0u32.to_le_bytes()); // external attr
            out.extend_from_slice(&local_off.to_le_bytes());
            out.extend_from_slice(name.as_bytes());
        }
        let cd_size = (out.len() as u32) - cd_off;
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(cd_entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(cd_entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn release_group_scorer_and_tr_en_ranking() {
        let video = VideoMatchContext {
            media_type: "series".into(),
            imdb_id: "tt16358384".into(),
            season: Some(4),
            episode: Some(8),
            release_name:
                "Tulsa.King.S04E08.Storm.Front.2160p.10bit.AMZN.WEB-DL.DDP5.1.HEVC-Vyndros.mkv"
                    .into(),
            release_group: Some("Vyndros".into()),
        };

        let mut exact = make_sub(
            "1",
            "tur",
            "https://s.test/1.srt",
            "Tulsa.King.S04E08.2160p.AMZN.WEB-DL.DDP5.1.HEVC-Vyndros",
        );
        let mut hdtv = make_sub(
            "2",
            "tur",
            "https://s.test/2.srt",
            "Tulsa.King.S04E08.720p.HDTV.x264-LOL",
        );
        let mut wrong_ep = make_sub(
            "3",
            "tur",
            "https://s.test/3.srt",
            "Tulsa.King.S04E07.2160p.AMZN.WEB-DL-Vyndros",
        );
        let mut forced = make_sub(
            "4",
            "tur",
            "https://s.test/4.srt",
            "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros.FORCED",
        );

        score_subtitle_candidate(&video, &mut exact, false);
        score_subtitle_candidate(&video, &mut hdtv, false);
        score_subtitle_candidate(&video, &mut wrong_ep, false);
        score_subtitle_candidate(&video, &mut forced, false);

        assert!(exact.match_score >= 90 && exact.match_tier == MatchTier::Exact);
        assert!(exact.match_score > hdtv.match_score + 40);
        assert!(wrong_ep.match_score <= 20);
        assert!(forced.match_score <= 42);

        let ranked = rank_subtitles(
            vec![
                make_sub(
                    "en1",
                    "eng",
                    "https://s.test/en.srt",
                    "Tulsa.King.S04E08.AMZN.WEB-DL-Vyndros",
                ),
                make_sub(
                    "tr2",
                    "tur",
                    "https://s.test/tr-hdtv.srt",
                    "Tulsa.King.S04E08.HDTV-LOL",
                ),
                make_sub(
                    "tr1",
                    "tur",
                    "https://s.test/tr-vyn.srt",
                    "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros",
                ),
                make_sub(
                    "tr1-dup",
                    "tur",
                    "https://s.test/tr-vyn.srt",
                    "Duplicate URL",
                ),
                make_sub(
                    "fr1",
                    "fre",
                    "https://s.test/fr.srt",
                    "Tulsa.King.S04E08.AMZN.WEB-DL-Vyndros",
                ),
            ],
            &video,
            PreferredLang::Tr,
        );
        assert_eq!(ranked.len(), 4);
        assert_eq!(ranked[0].id, "tr1");
        assert_eq!(ranked[1].id, "tr2");
        assert_eq!(ranked[2].id, "en1");
        assert_eq!(ranked[3].id, "fr1");
    }

    #[test]
    fn wrong_episode_rejection_s04e07_and_turkish_s04b07_on_s04e08() {
        let video = VideoMatchContext {
            media_type: "series".into(),
            imdb_id: "tt16358384".into(),
            season: Some(4),
            episode: Some(8),
            release_name: "Tulsa.King.S04E08.2160p.AMZN.WEB-DL.DDP5.1.H265-NTb.mkv".into(),
            release_group: Some("NTb".into()),
        };

        // Even when Stremio JSON mis-tags season=4, episode=8 on the envelope, filename S04E07
        // and Turkish S04B07 MUST trigger the -55 wrong-episode penalty and <= 20 cap!
        let payload = json!({
            "subtitles": [
                {
                    "id": "10001",
                    "url": "https://subs.test/wrong-en.srt",
                    "lang": "tur",
                    "season": 4,
                    "episode": 8,
                    "subtitleFileName": "Tulsa.King.S04E07.2160p.AMZN.WEB-DL-NTb.srt",
                    "movieReleaseName": "Tulsa.King.S04E07.2160p.AMZN.WEB-DL-NTb",
                    "releaseGroup": "NTb"
                },
                {
                    "id": "10002",
                    "url": "https://subs.test/wrong-tr-b.srt",
                    "lang": "tur",
                    "season": 4,
                    "episode": 8,
                    "subtitleFileName": "Tulsa_King_S04B07_2160p_AMZN_WEB-DL-NTb.srt",
                    "releaseGroup": "NTb"
                },
                {
                    "id": "10003",
                    "url": "https://subs.test/right.srt",
                    "lang": "tur",
                    "season": 4,
                    "episode": 8,
                    "subtitleFileName": "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-NTb.srt",
                    "releaseGroup": "NTb"
                }
            ]
        });

        let parsed = parse_stremio_subtitles_json(&payload, "OpenSubtitles v3", "os3", &video);
        assert_eq!(parsed.len(), 3);

        let ranked = rank_subtitles(parsed, &video, PreferredLang::Tr);
        assert_eq!(ranked[0].id, "os3-10003");
        assert!(ranked[0].match_score >= 90);

        let wrong_e = ranked.iter().find(|c| c.id == "os3-10001").unwrap();
        let wrong_b = ranked.iter().find(|c| c.id == "os3-10002").unwrap();
        assert!(
            wrong_e.match_score <= 20,
            "S04E07 expected <= 20, got {}",
            wrong_e.match_score
        );
        assert!(
            wrong_b.match_score <= 20,
            "Turkish S04B07 expected <= 20, got {}",
            wrong_b.match_score
        );

        // Movie JSON with season: 0, episode: 0 must parse to None (not Some(0)).
        let movie_ctx = VideoMatchContext {
            media_type: "movie".into(),
            imdb_id: "tt15239678".into(),
            season: None,
            episode: None,
            release_name: "Dune.Part.Two.2024.2160p.WEB-DL-FLUX.mkv".into(),
            release_group: Some("FLUX".into()),
        };
        let movie_json = json!({
            "subtitles": [{
                "id": "55555",
                "url": "https://subs.test/dune.srt",
                "lang": "tur",
                "season": 0,
                "episode": 0,
                "movieReleaseName": "Dune.Part.Two.2024.2160p.WEB-DL-FLUX"
            }]
        });
        let movie_subs =
            parse_stremio_subtitles_json(&movie_json, "OpenSubtitles v3", "os3", &movie_ctx);
        assert_eq!(movie_subs[0].season, None);
        assert_eq!(movie_subs[0].episode, None);
    }

    #[test]
    fn release_group_lang_suffix_ntb_tr_matches_ntb() {
        let video = VideoMatchContext {
            media_type: "series".into(),
            imdb_id: "tt0903747".into(),
            season: Some(1),
            episode: Some(1),
            release_name: "Breaking.Bad.S01E01.1080p.AMZN.WEB-DL.DDP5.1.H.264-NTb.mkv".into(),
            release_group: Some("NTb".into()),
        };

        for suffix_group in [
            "NTb-TR",
            "NTb.tur",
            "NTb_tr",
            "NTb-en",
            "NTb.eng",
            "NTb-hi",
            "NTb-sdh",
        ] {
            let mut sub = make_sub(
                "g1",
                "tur",
                "https://subs.test/ntb.srt",
                "Breaking.Bad.S01E01.1080p.AMZN.WEB-DL",
            );
            sub.release_group = Some(suffix_group.to_string());
            score_subtitle_candidate(&video, &mut sub, false);
            assert!(
                sub.match_score >= 90,
                "releaseGroup '{suffix_group}' should match NTb (+45), got score {}",
                sub.match_score
            );
            assert!(sub.match_reasons.iter().any(|r| r == "NTB"));
        }

        // Forced tag suffix still strips cleanly for group while keeping is_forced = true!
        let mut forced_sub = make_sub(
            "g2",
            "tur",
            "https://subs.test/ntb-forced.srt",
            "Breaking.Bad.S01E01.1080p.AMZN.WEB-DL-NTb-tr-forced",
        );
        forced_sub.release_group = Some("NTb-tr-forced".into());
        score_subtitle_candidate(&video, &mut forced_sub, false);
        assert!(forced_sub.is_forced);
        assert!(forced_sub.match_score <= 42);
    }

    #[test]
    fn subtitledb_score_inversion_fixed_and_deduplicates_against_osv3() {
        let video = VideoMatchContext {
            media_type: "movie".into(),
            imdb_id: "tt15239678".into(),
            season: None,
            episode: None,
            release_name: "Dune.Part.Two.2024.2160p.AMZN.WEB-DL.DDP5.1.H265-FLUX.mkv".into(),
            release_group: Some("FLUX".into()),
        };

        // Metadata-rich OSv3 (different group, same 2160p WEB-DL)
        let os3_diff_group = SubtitleCandidate {
            id: "os3-14267825".into(),
            url: "https://subs5.strem.io/en/download/file/14267825".into(),
            lang: "tur".into(),
            lang_code: "tr".into(),
            label: "Dune.Part.Two.2024.2160p.WEB-DL-ETHEL".into(),
            source: "OpenSubtitles v3".into(),
            movie_release_name: Some("Dune.Part.Two.2024.2160p.WEB-DL-ETHEL".into()),
            subtitle_file_name: None,
            release_group: Some("ETHEL".into()),
            encoding: Some("UTF-8".into()),
            downloads: 50,
            hearing_impaired: false,
            season: None,
            episode: None,
            match_score: 0,
            match_tier: MatchTier::Mid,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: false,
        };

        // Exact duplicate of OSv3 14267825 from TheSubtitleDB -> must be deduped!
        let sdb_dup = SubtitleCandidate {
            id: "sdb-14267825".into(),
            url: "https://api.thesubtitledb.org/integrations/stremio/s/14267825.vtt".into(),
            lang: "tur".into(),
            lang_code: "tr".into(),
            label: "TheSubtitleDB · TR #1".into(),
            source: "TheSubtitleDB".into(),
            movie_release_name: None,
            subtitle_file_name: None,
            release_group: None,
            encoding: Some("UTF-8".into()),
            downloads: 0,
            hearing_impaired: false,
            season: None,
            episode: None,
            match_score: 0,
            match_tier: MatchTier::Mid,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: false,
        };

        // Unique metadata-less TheSubtitleDB sub -> kept, but MUST score below metadata-rich OSv3!
        let sdb_unique = SubtitleCandidate {
            id: "sdb-99999999".into(),
            url: "https://api.thesubtitledb.org/integrations/stremio/s/99999999.vtt".into(),
            ..sdb_dup.clone()
        };

        let ranked = rank_subtitles(
            vec![sdb_dup, sdb_unique, os3_diff_group],
            &video,
            PreferredLang::Tr,
        );
        assert_eq!(ranked.len(), 2, "sdb-14267825 must dedup against os3-14267825");
        assert_eq!(ranked[0].id, "os3-14267825");
        assert_eq!(ranked[1].id, "sdb-99999999");
        assert!(
            ranked[0].match_score > ranked[1].match_score,
            "metadata-rich OSv3 ({}) must outrank metadata-less SDB ({})",
            ranked[0].match_score,
            ranked[1].match_score
        );
        assert!(
            ranked[1].match_score <= 42,
            "metadata-less SDB base should be ~34..39, got {}",
            ranked[1].match_score
        );
    }

    #[test]
    fn fps_matching_awards_bonus_and_penalizes_pal_ntsc_mismatch() {
        let video = VideoMatchContext {
            media_type: "series".into(),
            imdb_id: "tt0903747".into(),
            season: Some(1),
            episode: Some(1),
            release_name: "Breaking.Bad.S01E01.720p.BluRay.x264-ROVERS.mkv".into(),
            release_group: Some("ROVERS".into()),
        };

        let mut ntsc = make_sub(
            "os3-1",
            "tur",
            "https://subs.test/bb-ntsc.srt",
            "Breaking.Bad.S01E01.720p.BluRay.x264-DEMAND",
        );
        let mut pal = make_sub(
            "os3-2",
            "tur",
            "https://subs.test/bb-pal.srt",
            "Breaking.Bad.S01E01.720p.BluRay.x264-DEMAND",
        );

        let mut base = ntsc.clone();
        score_subtitle_candidate_with_fps(&video, &mut base, false, Some(23.976), None);
        score_subtitle_candidate_with_fps(&video, &mut ntsc, false, Some(23.976), Some(23976));
        score_subtitle_candidate_with_fps(&video, &mut pal, false, Some(23.976), Some(25000));

        assert_eq!(ntsc.match_score, base.match_score + 8);
        assert_eq!(pal.match_score, base.match_score - 28);
        assert!(ntsc.match_score >= pal.match_score + 36);

        // Also verify JSON parsing registers fpsMilli and lookup works cleanly.
        let os_json = json!({
            "subtitles": [{
                "id": "4414598",
                "url": "https://subs.test/fps-registered-23976.srt",
                "lang": "tur",
                "fpsMilli": 23976,
                "season": 1,
                "episode": 1,
                "movieReleaseName": "Breaking.Bad.S01E01.720p.BluRay.x264-ROVERS"
            }]
        });
        let subs = parse_stremio_subtitles_json(&os_json, "OpenSubtitles v3", "os3", &video);
        assert_eq!(subs[0].fps_milli(), Some(23976));
        assert_eq!(subs[0].fps_label().as_deref(), Some("23.976 fps"));
    }

    #[test]
    fn line_scanning_parser_handles_whitespace_blank_lines_and_vtt_blocks() {
        let tricky_srt = "1\r\n00:00:01,000 --> 00:00:03,000\r\nİlk satır.\r\n   \r\n2\r\n00:00:04,000 --> 00:00:06,500\r\nİkinci satır.\r\n\t \r\n3\r\n00:00:07,000 --> 00:00:09,000\r\nÜçüncü satır.\r\n4\r\n00:00:10,000 --> 00:00:12,000\r\nBoş satırsız dördüncü.\r\n";
        let cues = parse_subtitle_cues(tricky_srt);
        assert_eq!(cues.len(), 4, "must parse all 4 cues without merging");
        assert_eq!(cues[0].text, "İlk satır.");
        assert_eq!(cues[1].text, "İkinci satır.");
        assert_eq!(cues[2].text, "Üçüncü satır.");
        assert_eq!(cues[3].text, "Boş satırsız dördüncü.");

        let vtt = "WEBVTT\n\nSTYLE\n::cue { color: white; }\n\nNOTE Generated comment\nstill comment\n\n00:00:01.000 --> 00:00:03.000 align:center\nNOTE: Kapıyı açma!\n  \n00:00:04.000 --> 00:00:06.000\nİkinci VTT satırı.\n";
        let vtt_cues = parse_subtitle_cues(vtt);
        assert_eq!(vtt_cues.len(), 2);
        assert_eq!(vtt_cues[0].text, "NOTE: Kapıyı açma!");
        assert_eq!(vtt_cues[1].text, "İkinci VTT satırı.");
    }

    #[test]
    fn validator_rejects_html_zero_cues_binary_and_bad_utf8_and_flags_forced() {
        let html = b"<!DOCTYPE html><html><head><title>502 Bad Gateway</title></head><body>Cloudflare</body></html>";
        assert!(validate_and_convert_subtitle_bytes(html).is_err());

        let empty_vtt = b"WEBVTT\n\n";
        assert!(validate_and_convert_subtitle_bytes(empty_vtt).is_err());

        let binary_png = b"\x89PNG\r\n\x1A\n\x00\x00\x00\rIHDR\x00\x00\x01\x00";
        assert!(validate_and_convert_subtitle_bytes(binary_png).is_err());

        // > 3% U+FFFD replacement characters
        let corrupt = format!(
            "{}\n{}",
            build_synthetic_srt(20, 5.0),
            "\u{FFFD}".repeat(500)
        );
        assert!(validate_and_convert_subtitle_bytes(corrupt.as_bytes()).is_err());

        // Fake SubSource error URL rejected
        assert!(is_fake_error_subtitle_url(
            "https://subsource.strem.top/error-subtitle/error_api_key_missing.srt"
        ));

        // 20 cues spread over 1200s -> valid, but looks_forced = true (< 60 cues && span > 900s)
        let forced_srt = build_synthetic_srt(20, 65.0);
        let (vtt, count, span, looks_forced) =
            validate_and_convert_subtitle_bytes(forced_srt.as_bytes()).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert_eq!(count, 20);
        assert!(span > 900.0);
        assert!(looks_forced);

        // 6 cues in a 30s short clip (< 300s) -> valid (>= 5 cues) and not forced
        let short_srt = build_synthetic_srt(6, 4.0);
        let (_, count_s, span_s, forced_s) =
            validate_and_convert_subtitle_bytes(short_srt.as_bytes()).unwrap();
        assert_eq!(count_s, 6);
        assert!(span_s < 300.0);
        assert!(!forced_s);

        // 10 cues spread over 600s (>= 300s) -> rejected (< 15 cues)
        let sparse_srt = build_synthetic_srt(10, 60.0);
        assert!(validate_and_convert_subtitle_bytes(sparse_srt.as_bytes()).is_err());
    }

    #[test]
    fn pure_rust_gz_and_zip_unpacking_and_turkish_mojibake_repair() {
        let srt = build_synthetic_srt(20, 5.0);

        // .gz unpacking
        let gz = make_stored_gzip(srt.as_bytes());
        let (vtt_gz, count_gz, _, _) = validate_and_convert_subtitle_bytes(&gz).unwrap();
        assert_eq!(count_gz, 20);
        assert!(vtt_gz.contains("Türkçe diyalog satırı #0 — ğüşöçıİ."));

        // .zip unpacking (stored, ignoring __MACOSX junk and picking .srt over README.txt)
        let zip = make_stored_zip(&[
            ("__MACOSX/._movie.srt", b"garbage"),
            ("README.txt", b"Downloaded from YIFY"),
            ("movie.tr.srt", srt.as_bytes()),
        ]);
        let (vtt_zip, count_zip, _, _) = validate_and_convert_subtitle_bytes(&zip).unwrap();
        assert_eq!(count_zip, 20);
        assert!(vtt_zip.contains("Türkçe diyalog satırı #19"));

        // Real RFC 1951 dynamic-Huffman + LZ77 deflated Turkish 16-cue SRT (method 8 ZIP & FNAME GZIP)
        const DEFLATED_SRT: &[u8] = &[
            141, 210, 61, 10, 194, 64, 16, 134, 225, 126, 97, 239, 176, 98, 27, 97, 190, 217, 108,
            126, 44, 44, 189, 71, 10, 81, 33, 24, 8, 54, 122, 171, 220, 33, 7, 83, 119, 205, 20,
            83, 13, 76, 53, 197, 83, 188, 124, 240, 142, 232, 248, 59, 174, 136, 40, 28, 14, 167,
            240, 127, 196, 42, 17, 121, 119, 94, 151, 249, 185, 46, 143, 33, 92, 47, 227, 253, 53,
            205, 85, 184, 13, 239, 239, 51, 76, 99, 216, 99, 231, 157, 119, 44, 74, 173, 149, 100,
            81, 56, 43, 81, 148, 70, 43, 173, 69, 137, 89, 169, 69, 233, 180, 210, 91, 148, 58, 43,
            105, 83, 64, 74, 1, 44, 74, 202, 74, 35, 138, 174, 11, 83, 221, 38, 43, 173, 40, 186,
            46, 76, 117, 219, 172, 116, 162, 232, 186, 48, 213, 237, 178, 210, 139, 162, 235, 194,
            84, 183, 207, 10, 104, 99, 88, 231, 101, 83, 94, 80, 113, 32, 142, 14, 204, 182, 249,
            150, 253, 66, 6, 204, 58, 49, 155, 18, 163, 44, 24, 50, 97, 214, 145, 217, 20, 25, 101,
            195, 144, 17, 179, 206, 204, 166, 204, 40, 43, 134, 204, 56, 234, 206, 209, 214, 185,
            236, 24, 50, 228, 168, 59, 71, 91, 231, 178, 228, 15,
        ];
        // GZIP with FNAME flag (0x08) + deflated payload
        let mut gz_deflate = vec![0x1F, 0x8B, 0x08, 0x08, 0, 0, 0, 0, 0, 0xFF];
        gz_deflate.extend_from_slice(b"dune.tr.srt\0");
        gz_deflate.extend_from_slice(DEFLATED_SRT);
        gz_deflate.extend_from_slice(&[0u8; 8]);
        let (vtt_gz_def, count_gz_def, _, _) =
            validate_and_convert_subtitle_bytes(&gz_deflate).unwrap();
        assert_eq!(count_gz_def, 16);
        assert!(vtt_gz_def.contains("Fırtına geliyor, hazır ol #16!"));

        // ZIP with method = 8 (Deflate)
        let mut zip_def = Vec::new();
        let name = b"dune.tr.srt";
        zip_def.extend_from_slice(b"PK\x03\x04");
        zip_def.extend_from_slice(&20u16.to_le_bytes());
        zip_def.extend_from_slice(&0u16.to_le_bytes());
        zip_def.extend_from_slice(&8u16.to_le_bytes()); // method = 8 (Deflate)
        zip_def.extend_from_slice(&0u32.to_le_bytes());
        zip_def.extend_from_slice(&0u32.to_le_bytes());
        zip_def.extend_from_slice(&(DEFLATED_SRT.len() as u32).to_le_bytes());
        zip_def.extend_from_slice(&1134u32.to_le_bytes());
        zip_def.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip_def.extend_from_slice(&0u16.to_le_bytes());
        zip_def.extend_from_slice(name);
        zip_def.extend_from_slice(DEFLATED_SRT);
        let (vtt_zip_def, count_zip_def, _, _) =
            validate_and_convert_subtitle_bytes(&zip_def).unwrap();
        assert_eq!(count_zip_def, 16);
        assert!(vtt_zip_def.contains("Fırtına geliyor, hazır ol #1!"));

        // Turkish double-encoded UTF-8 / CP1254 mojibake repair
        let broken = "FÄ±rtÄ±na yaklaÅŸÄ±rken gÃ¼neÅŸ doÄŸacak. Ã‡ok Ã¶zel Ä°stanbul ÅžÄžÃ‡Ã–Ãœ.";
        let fixed = repair_turkish_mojibake(broken);
        assert_eq!(
            fixed,
            "Fırtına yaklaşırken güneş doğacak. Çok özel İstanbul ŞĞÇÖÜ."
        );

        // Clean text untouched
        let clean = "İstanbul'da güneş doğuyor — hello world.";
        assert_eq!(repair_turkish_mojibake(clean), clean);
    }

    #[test]
    fn yifysubtitles_and_gestdown_parsers_and_referer_inference() {
        let yify_html = r#"
        <table>
            <tr data-id="618085">
                <td class="rating-cell"><span class="label label-success">4</span></td>
                <td class="flag-cell"><span class="flag flag-tr"></span><span class="sub-lang">Turkish</span></td>
                <td>
                    <a href="/subtitles/dune-part-two-2024-turkish-yify-618085"><span class="text-muted">subtitle</span> Dune.Part.Two.2024.1080p.WEBRip.10Bit.AAC.x265-Asiimov</a>
                </td>
                <td class="other-cell"></td>
            </tr>
            <tr data-id="618059">
                <td class="rating-cell"><span class="label">1</span></td>
                <td class="flag-cell"><span class="flag flag-en"></span><span class="sub-lang">English</span></td>
                <td>
                    <a href="/subtitles/dune-part-two-2024-english-yify-618059"><span class="text-muted">subtitle</span> Dune.Part.Two.2024.2160p.WEB-DL-FLUX<br />Dune.Part.Two.2024.WEBRip-YTS</a>
                </td>
                <td class="other-cell"><span class="hi-subtitle" title="hearing impaired"></span></td>
            </tr>
            <tr data-id="618051">
                <td class="rating-cell"><span class="label">0</span></td>
                <td class="flag-cell"><span class="flag flag-ar"></span><span class="sub-lang">Arabic</span></td>
                <td><a href="/subtitles/dune-part-two-2024-arabic-yify-618051">Dune.Arabic</a></td>
                <td class="other-cell"></td>
            </tr>
        </table>
        "#;

        let yify_subs = parse_yifysubtitles_html(yify_html, YIFYSUBTITLES_PRIMARY_HOST);
        assert_eq!(yify_subs.len(), 2, "must keep only Turkish & English");
        assert_eq!(yify_subs[0].lang_code, "tr");
        assert_eq!(
            yify_subs[0].url,
            "https://yifysubtitles.ch/subtitle/dune-part-two-2024-turkish-yify-618085.zip"
        );
        assert_eq!(
            yify_subs[0].referer().as_deref(),
            Some("https://yifysubtitles.ch/subtitles/dune-part-two-2024-turkish-yify-618085")
        );
        assert_eq!(yify_subs[1].lang_code, "en");
        assert!(yify_subs[1].hearing_impaired);

        // Gestdown strict show-title match rejects "Breaking Bad Minisodes"
        let gd_search = json!({
            "shows": [
                { "id": "wrong-mini", "name": "Breaking Bad Minisodes", "seasons": [1] },
                { "id": "1WLU6zJky4nlJQa5oojv5R", "name": "Breaking Bad", "seasons": [1,2,3,4,5] }
            ]
        });
        assert_eq!(
            extract_show_title_from_release("Breaking.Bad.S01E01.1080p.BluRay-ROVERS.mkv"),
            "Breaking Bad"
        );
        assert_eq!(
            find_gestdown_show_id(&gd_search, "Breaking Bad", Some(1)).as_deref(),
            Some("1WLU6zJky4nlJQa5oojv5R")
        );
        assert_eq!(
            find_gestdown_show_id(&gd_search, "Breaking Bad", Some(9)),
            None
        );

        let gd_subs_json = json!({
            "matchingSubtitles": [
                {
                    "subtitleId": "abc123",
                    "version": "FLUX",
                    "completed": true,
                    "hearingImpaired": false,
                    "hd": true,
                    "downloadUri": "/subtitles/download/abc123",
                    "language": "Turkish",
                    "downloadCount": 312,
                    "qualities": ["1080p", "2160p"]
                },
                {
                    "subtitleId": "incomplete-999",
                    "version": "NTb",
                    "completed": false,
                    "hearingImpaired": false,
                    "downloadUri": "/subtitles/download/incomplete-999",
                    "language": "Turkish",
                    "downloadCount": 5,
                    "qualities": []
                }
            ],
            "episode": { "season": 1, "number": 1, "show": "Breaking Bad" }
        });
        let gd_subs = parse_gestdown_subtitles_json(&gd_subs_json, "tur", 1, 1);
        assert_eq!(gd_subs.len(), 1, "incomplete Gestdown subs must be skipped");
        assert_eq!(gd_subs[0].id, "gd-abc123");
        assert_eq!(
            gd_subs[0].url,
            "https://api.gestdown.info/subtitles/download/abc123"
        );
        assert_eq!(gd_subs[0].lang_code, "tr");
        assert_eq!(gd_subs[0].release_group.as_deref(), Some("FLUX"));
        assert_eq!(gd_subs[0].season, Some(1));
        assert_eq!(gd_subs[0].episode, Some(1));
    }

    #[test]
    fn mock_http_download_validate_referer_zip_html_reject_and_bypass_cache() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let srt_v1 = build_synthetic_srt(18, 5.0);
        let srt_v2 = srt_v1.replace("Türkçe diyalog satırı #0", "Güncel yenilenmiş satır #0");
        let zip_v1 = make_stored_zip(&[("movie.tr.srt", srt_v1.as_bytes())]);
        let zip_v2 = make_stored_zip(&[("movie.tr.srt", srt_v2.as_bytes())]);

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock sub server");
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let saw_referer = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let ref_srv = saw_referer.clone();

        let server = std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                if req
                    .to_ascii_lowercase()
                    .contains("referer: https://yifysubtitles.ch/subtitles/test-slug")
                {
                    ref_srv.fetch_add(1, Ordering::SeqCst);
                }

                let (status, ctype, body): (&str, &str, Vec<u8>) = if path == "/html-error" {
                    (
                        "200 OK",
                        "text/html",
                        b"<!DOCTYPE html><html><body>502 Bad Gateway Cloudflare</body></html>"
                            .to_vec(),
                    )
                } else if path == "/sub.zip" {
                    let count = hits_srv.fetch_add(1, Ordering::SeqCst);
                    let payload = if count == 0 {
                        zip_v1.clone()
                    } else {
                        zip_v2.clone()
                    };
                    ("200 OK", "application/zip", payload)
                } else {
                    ("404 Not Found", "text/plain", b"not found".to_vec())
                };

                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(&body);
                if path == "/shutdown" {
                    break;
                }
            }
        });

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let client = reqwest::Client::new();

        rt.block_on(async {
            // 1. Fake /error-subtitle/ URL rejected immediately without network
            let err_fake = download_and_validate_subtitle_to_vtt(
                &client,
                &format!("http://{addr}/error-subtitle/error_api_key_missing.srt"),
                None,
                true,
            )
            .await;
            assert!(err_fake.is_err());

            // 2. HTTP 200 HTML error page rejected
            let err_html = download_and_validate_subtitle_to_vtt(
                &client,
                &format!("http://{addr}/html-error"),
                None,
                true,
            )
            .await;
            assert!(err_html.is_err());

            // 3. Valid ZIP with explicit Referer header downloads, unpacks, writes atomic VTT
            let zip_url = format!("http://{addr}/sub.zip");
            let first = download_and_validate_subtitle_to_vtt(
                &client,
                &zip_url,
                Some("https://yifysubtitles.ch/subtitles/test-slug"),
                true,
            )
            .await
            .expect("first zip download must succeed");
            assert_eq!(first.cue_count, 18);
            assert!(!first.looks_forced);
            assert_eq!(saw_referer.load(Ordering::SeqCst), 1);
            let txt1 = fs::read_to_string(&first.vtt_path).unwrap();
            assert!(txt1.contains("Türkçe diyalog satırı #0"));

            // 4. Cached hit with bypass_cache = false does NOT re-hit server
            let cached = download_and_validate_subtitle_to_vtt(&client, &zip_url, None, false)
                .await
                .expect("cached hit must succeed");
            assert_eq!(cached.cue_count, 18);
            assert_eq!(hits.load(Ordering::SeqCst), 1);

            // 5. bypass_cache = true refreshes from server and updates VTT atomically
            let refreshed = download_and_validate_subtitle_to_vtt(&client, &zip_url, None, true)
                .await
                .expect("bypass_cache refresh must succeed");
            assert_eq!(hits.load(Ordering::SeqCst), 2);
            let txt2 = fs::read_to_string(&refreshed.vtt_path).unwrap();
            assert!(txt2.contains("Güncel yenilenmiş satır #0"));

            // 6. Corrupt 0-cue cached VTT self-heals on next call even with bypass_cache = false!
            fs::write(&refreshed.vtt_path, "WEBVTT\n\n").unwrap();
            let healed = download_and_validate_subtitle_to_vtt(&client, &zip_url, None, false)
                .await
                .expect("corrupt cache must auto-heal");
            assert_eq!(hits.load(Ordering::SeqCst), 3);
            assert_eq!(healed.cue_count, 18);

            // Shutdown mock server cleanly
            let _ = client.get(format!("http://{addr}/shutdown")).send().await;
            let _ = fs::remove_file(&healed.vtt_path);
        });
        let _ = server.join();
    }

    #[test]
    fn rescore_subtitles_for_fps_reorders_pal_below_ntsc() {
        let video = VideoMatchContext {
            media_type: "series".into(),
            imdb_id: "tt0903747".into(),
            season: Some(1),
            episode: Some(1),
            release_name: "Breaking.Bad.S01E01.720p.BluRay.x264-ROVERS.mkv".into(),
            release_group: Some("ROVERS".into()),
        };

        let pal_url = "https://subs.test/rescore-pal-25000.srt";
        let ntsc_url = "https://subs.test/rescore-ntsc-23976.srt";
        register_candidate_fps_milli(pal_url, 25000);
        register_candidate_fps_milli(ntsc_url, 23976);

        let mut pal = make_sub(
            "os3-pal",
            "tur",
            pal_url,
            "Breaking.Bad.S01E01.720p.BluRay.x264-DEMAND",
        );
        pal.downloads = 9000;
        let mut ntsc = make_sub(
            "os3-ntsc",
            "tur",
            ntsc_url,
            "Breaking.Bad.S01E01.720p.BluRay.x264-DEMAND",
        );
        ntsc.downloads = 10;

        // Without video_fps, PAL wins tie-breaker via higher downloads
        let mut ranked = rank_subtitles(vec![pal, ntsc], &video, PreferredLang::Tr);
        assert_eq!(ranked[0].id, "os3-pal");

        // Once MPV FILE_LOADED reports 23.976 fps, NTSC jumps ahead by +36 points!
        rescore_subtitles_for_fps(&mut ranked, &video, PreferredLang::Tr, 23.976);
        assert_eq!(ranked[0].id, "os3-ntsc");
        assert!(ranked[0].match_score >= ranked[1].match_score + 30);
    }

    #[test]
    fn windows_1254_turkish_fallback_and_srt_to_vtt() {
        let turkish_srt = "1\r\n00:00:01,500 --> 00:00:04,250\r\nFırtına yaklaşırken güneş doğacak.\r\nİstanbul şğüöçıİ\r\n\r\n2\r\n00:00:05,000 --> 00:00:07,500\r\n{\\an8}Storm Front başlıyor.\r\n";
        let (encoded_cp1254, _, had_errors) = WINDOWS_1254.encode(turkish_srt);
        assert!(!had_errors);
        // Raw Windows-1254 Turkish bytes are NOT valid UTF-8
        assert!(std::str::from_utf8(&encoded_cp1254).is_err());

        let decoded = decode_subtitle_bytes(&encoded_cp1254);
        assert!(decoded.contains("Fırtına yaklaşırken güneş doğacak."));
        assert!(decoded.contains("İstanbul şğüöçıİ"));

        let vtt = srt_to_vtt(&decoded);
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert!(vtt.contains("00:00:01.500 --> 00:00:04.250"));
        assert!(!vtt.contains("{\\an8}"));

        let cues = parse_subtitle_cues(&decoded);
        assert_eq!(cues.len(), 2);
        let shifted = shift_cues(&cues, 1.5);
        assert!((shifted[0].start_sec - 3.0).abs() < 0.001);
        assert!((shifted[0].end_sec - 5.75).abs() < 0.001);
        assert_eq!(clamp_sub_delay(9999.0), 600.0);
    }

    #[test]
    fn translation_batcher_splits_cues_evenly() {
        let cues: Vec<SubtitleCue> = (0..45)
            .map(|i| SubtitleCue {
                start_sec: i as f64 * 2.0,
                end_sec: i as f64 * 2.0 + 1.8,
                text: format!("Line number {i} in English dialogue."),
            })
            .collect();
        let batches = batch_cues_for_translation(&cues, 20, 1400);
        assert_eq!(batches.len(), 3);
        assert_eq!(batches[0].len(), 20);
        assert_eq!(batches[1].len(), 20);
        assert_eq!(batches[2].len(), 5);
    }

    #[test]
    fn skip_intro_parsers_theintrodb_v4_and_aniskip_v2() {
        let tidb = json!({
            "recap": [{ "start_ms": 0, "end_ms": 0 }],
            "intro": [{ "start_ms": 45000, "end_ms": 105000 }],
            "credits": [{ "start_ms": 2250000, "end_ms": null }]
        });
        let segs = parse_theintrodb_v4(&tidb, Some(2400.0));
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].kind, SkipSegmentKind::Intro);
        assert_eq!(segs[0].start_sec, 45.0);
        assert_eq!(segs[0].end_sec, 105.0);
        assert_eq!(segs[1].kind, SkipSegmentKind::Credits);
        assert_eq!(segs[1].start_sec, 2250.0);
        assert_eq!(segs[1].end_sec, 2400.0);
        assert!(active_skip_segment(&segs, 60.0).is_some());

        let aniskip = json!({
            "found": true,
            "results": [
                { "skipType": "op", "interval": { "startTime": 82.5, "endTime": 172.5 } },
                { "skipType": "ed", "interval": { "startTime": 1310.0, "endTime": 1400.0 } }
            ]
        });
        let ani_segs = parse_aniskip_v2(&aniskip);
        assert_eq!(ani_segs.len(), 2);
        assert_eq!(ani_segs[0].kind, SkipSegmentKind::Intro);
        assert_eq!(ani_segs[1].kind, SkipSegmentKind::Credits);
    }

    #[test]
    fn subtitle_cache_dir_and_dual_vtt_output() {
        let cues_en = vec![
            SubtitleCue {
                start_sec: 1.0,
                end_sec: 3.5,
                text: "Hello world.".into(),
            },
            SubtitleCue {
                start_sec: 4.0,
                end_sec: 6.0,
                text: "Storm is coming.".into(),
            },
        ];
        let cues_tr = vec![
            SubtitleCue {
                start_sec: 1.0,
                end_sec: 3.5,
                text: "Merhaba dünya.".into(),
            },
            SubtitleCue {
                start_sec: 4.0,
                end_sec: 6.0,
                text: "Fırtına geliyor.".into(),
            },
        ];

        let dual = cues_to_dual_vtt(&cues_tr, &cues_en);
        assert!(dual.starts_with("WEBVTT\n\n"));
        assert!(dual.contains("Hello world.\nMerhaba dünya."));
        assert!(dual.contains("Storm is coming.\nFırtına geliyor."));
        assert!(subtitle_cache_dir().is_dir());
    }

    #[test]
    fn manual_import_parsers_microdvd_subviewer_hardened_ass_and_bomless_utf16() {
        // 1. Explicit manual import accepts < 15 cues (even 2 cues) with soft looks_forced = true!
        let short_manual = "1\n00:00:01,000 --> 00:00:03,000\nKısa manuel altyazı.\n\n2\n00:00:04,000 --> 00:00:06,000\nİkinci satır.\n";
        let (vtt, cues, count, span, forced) =
            validate_and_convert_subtitle_bytes_manual(short_manual.as_bytes(), None).unwrap();
        assert!(vtt.starts_with("WEBVTT\n\n"));
        assert_eq!(count, 2);
        assert_eq!(cues.len(), 2);
        assert!((span - 5.0).abs() < 0.01);
        assert!(forced, "manual import with <15 cues must set soft looks_forced = true");

        // 2. MicroDVD with explicit {1}{1}25.000 header FPS, `|` -> `\n`, stripping `{y:i}`
        let microdvd = "{1}{1}25.000\r\n{25}{75}{y:i}Merhaba dünya!|{f:Arial}İkinci satır.\r\n{100}{150}Üçüncü satır.\r\n";
        let (_, md_cues, md_count, _, _) =
            validate_and_convert_subtitle_bytes_manual(microdvd.as_bytes(), Some(23.976)).unwrap();
        assert_eq!(md_count, 2, "FPS header line must not become a cue");
        assert!((md_cues[0].start_sec - 1.0).abs() < 0.01);
        assert!((md_cues[0].end_sec - 3.0).abs() < 0.01);
        assert_eq!(md_cues[0].text, "Merhaba dünya!\nİkinci satır.");
        assert!((md_cues[1].start_sec - 4.0).abs() < 0.01);

        // MicroDVD without FPS header uses passed video_fps
        let microdvd_no_hdr = "{24}{48}One second at 24fps\n";
        let md2 = parse_subtitle_cues_with_fps(microdvd_no_hdr, Some(24.0));
        assert_eq!(md2.len(), 1);
        assert!((md2[0].start_sec - 1.0).abs() < 0.01);
        assert!((md2[0].end_sec - 2.0).abs() < 0.01);

        // 3. SubViewer `.sub` with `[br]` -> `\n`
        let subviewer = "[INFORMATION]\n[TITLE]Test\n[SUBTITLE]\n00:00:02.50,00:00:05.25\nİlk satır[br]İkinci satır\n\n00:00:06.00,00:00:08.00\nÜçüncü[BR]Dördüncü\n";
        let sv_cues = parse_subtitle_cues(subviewer);
        assert_eq!(sv_cues.len(), 2);
        assert!((sv_cues[0].start_sec - 2.5).abs() < 0.01);
        assert!((sv_cues[0].end_sec - 5.25).abs() < 0.01);
        assert_eq!(sv_cues[0].text, "İlk satır\nİkinci satır");
        assert_eq!(sv_cues[1].text, "Üçüncü\nDördüncü");

        // 4. Hardened ASS/SSA: lowercase sections, [V4+ Styles] Format doesn't clobber [Events],
        //    reordered/short malformed lines don't OOB-panic, vector drawings {\p1}...{\p0} and {comments} stripped!
        let ass = "[script info]\nTitle: Hardened\n\n[v4+ styles]\nFormat: Name, Fontname, Fontsize\nStyle: Default,Arial,20\n\n[events]\nformat: Start, End, Text\ndialogue: 0:00:01.00,0:00:03.50,{\\an8}{translator comment}Merhaba {\\p1}m 0 0 l 100 0 100 100{\\p0}Dünya!\ndialogue: 0:00:04.00,0:00:06.00,{\\p1}m 0 0 l 50 50{\\p0}\ndialogue: malformed_only_one_col\n";
        let ass_cues = parse_subtitle_cues(ass);
        assert_eq!(ass_cues.len(), 1, "pure vector drawing cue and malformed line must be dropped safely");
        assert_eq!(ass_cues[0].text, "Merhaba Dünya!");
        assert!((ass_cues[0].start_sec - 1.0).abs() < 0.01);
        assert!((ass_cues[0].end_sec - 3.5).abs() < 0.01);

        // 5. UTF-8 BOM containing Windows-1254 Turkish bytes falls back cleanly to CP1254
        let tr_text = "1\r\n00:00:01,000 --> 00:00:03,000\r\nİstanbul güneş doğacak şğçıöü.\r\n";
        let (cp1254_bytes, _, _) = WINDOWS_1254.encode(tr_text);
        let mut bom_cp1254 = vec![0xEF, 0xBB, 0xBF];
        bom_cp1254.extend_from_slice(&cp1254_bytes);
        let decoded_bom = decode_subtitle_bytes(&bom_cp1254);
        assert!(decoded_bom.contains("İstanbul güneş doğacak şğçıöü."));

        // 6. BOM-less UTF-16LE SRT is NOT rejected as binary junk and decodes cleanly!
        let utf16_le_bytes: Vec<u8> = tr_text
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert!(!looks_like_binary_junk(&utf16_le_bytes));
        let (_, u16_cues, u16_cnt, _, _) =
            validate_and_convert_subtitle_bytes_manual(&utf16_le_bytes, None).unwrap();
        assert_eq!(u16_cnt, 1);
        assert_eq!(u16_cues[0].text, "İstanbul güneş doğacak şğçıöü.");
    }

    #[test]
    fn cp1254_as_cp1252_mojibake_repair_and_utf8_slicing_safety() {
        // P0 #2: CP1254 decoded as CP1252 (`ý/Ý/þ/Þ/ð/Ð`) repaired cleanly
        let broken = "Güneþ doðacak, hazýr mýsýn? Ýstanbul'da Þehir ve Ð.";
        let repaired = repair_turkish_mojibake(broken);
        assert_eq!(repaired, "Güneş doğacak, hazır mısın? İstanbul'da Şehir ve Ğ.");

        // Single-hit with Turkish diacritic neighborhood (`ü`) also repairs cleanly
        assert_eq!(repair_turkish_mojibake("güneþ"), "güneş");

        // Zero false positives on Icelandic (both accented and unaccented), Czech, and English!
        let icelandic_1 = "Það er mjög gott veður í dag, ég fer heim á morgun.";
        assert_eq!(repair_turkish_mojibake(icelandic_1), icelandic_1);
        let icelandic_2 = "Það er gott veður";
        assert_eq!(repair_turkish_mojibake(icelandic_2), icelandic_2);
        let czech = "Dobrý den";
        assert_eq!(repair_turkish_mojibake(czech), czech);
        let english = "Hello world, let's watch a movie!";
        assert_eq!(repair_turkish_mojibake(english), english);

        // P0 UTF-8 multi-byte Turkish byte-index slicing safety (zero panics!)
        let turkish_yify_html = r#"
        <table>
            <tr data-id="999999">
                <td class="rating-cell"><span>5</span></td>
                <td class="flag-cell"><span class="sub-lang">Turkish</span></td>
                <td><a href="/subtitles/test-tr-999999">Şüpheli.İçerik.2025.1080p</a></td>
            </tr>
        </table>
        "#;
        let yify = parse_yifysubtitles_html(turkish_yify_html, YIFYSUBTITLES_PRIMARY_HOST);
        assert_eq!(yify.len(), 1);
        assert_eq!(yify[0].label, "Şüpheli.İçerik.2025.1080p");

        let multibyte_srt = "Şüpheli\n00:00:01,000 --> 00:00:03,000\nİstanbul'da görüşürüz.\n\nÖzgürlük\n00:00:04,000 --> 00:00:06,000\nŞafak vakti.\n";
        let mb_cues = parse_subtitle_cues(multibyte_srt);
        assert_eq!(mb_cues.len(), 2);

        let multibyte_ass = "[Events]\nŞüpheli: 1,2,3\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,İstanbul\n";
        let mb_ass = parse_subtitle_cues(multibyte_ass);
        assert_eq!(mb_ass.len(), 1);
        assert_eq!(mb_ass[0].text, "İstanbul");
    }

    #[test]
    fn vtt_sanitization_srt_export_shift_filtering_and_lang_detection() {
        // P0 #3: cues_to_vtt collapses blank lines & escapes `-->` so roundtrip loses zero text!
        let tricky = vec![
            SubtitleCue {
                start_sec: 1.0,
                end_sec: 4.0,
                text: "First line\n\nSecond line after blank\n   \nThird --> Fourth".into(),
            },
            SubtitleCue {
                start_sec: 5.0,
                end_sec: 8.0,
                text: "Normal line".into(),
            },
        ];
        let vtt = cues_to_vtt(&tricky);
        assert!(!vtt.contains("Third --> Fourth"));
        assert!(vtt.contains("Third —> Fourth"));
        let reparsed = parse_subtitle_cues(&vtt);
        assert_eq!(reparsed.len(), 2);
        assert_eq!(
            reparsed[0].text,
            "First line\nSecond line after blank\nThird —> Fourth"
        );

        // cues_to_srt export & roundtrip
        let srt = cues_to_srt(&reparsed);
        assert!(srt.starts_with("1\n00:00:01,000 --> 00:00:04,000\n"));
        let srt_reparsed = parse_subtitle_cues(&srt);
        assert_eq!(srt_reparsed.len(), 2);
        assert_eq!(srt_reparsed[1].text, "Normal line");

        // P2 #15: negative shift_cues filters out cues with end_sec <= 0.0 (no 0.000 --> 0.000!)
        let shifted = shift_cues(&tricky, -4.5);
        assert_eq!(shifted.len(), 1);
        assert!((shifted[0].start_sec - 0.5).abs() < 0.001);
        assert!((shifted[0].end_sec - 3.5).abs() < 0.001);

        // Lightweight TR / EN / UND language detection
        let tr_cues = vec![
            SubtitleCue { start_sec: 1.0, end_sec: 3.0, text: "Şimdi hemen buraya gel, çok önemli bir şey var.".into() },
            SubtitleCue { start_sec: 4.0, end_sec: 6.0, text: "Evet, güneş doğmadan yola çıkmalıyız.".into() },
        ];
        let en_cues = vec![
            SubtitleCue { start_sec: 1.0, end_sec: 3.0, text: "We need to leave right now, don't wait for them.".into() },
            SubtitleCue { start_sec: 4.0, end_sec: 6.0, text: "Yeah, I think that is the right choice.".into() },
        ];
        let und_cues = vec![SubtitleCue { start_sec: 1.0, end_sec: 2.0, text: "12345...".into() }];
        assert_eq!(detect_subtitle_language_from_cues(&tr_cues), "tr");
        assert_eq!(detect_subtitle_language_from_cues(&en_cues), "en");
        assert_eq!(detect_subtitle_language_from_cues(&und_cues), "und");
    }

    #[test]
    fn fps_drift_two_point_affine_duration_mismatch_and_edition_scoring() {
        let base_cues = vec![
            SubtitleCue { start_sec: 10.0, end_sec: 12.0, text: "Early".into() },
            SubtitleCue { start_sec: 1000.0, end_sec: 1004.0, text: "Mid".into() },
        ];

        // 1. Live FPS drift conversion: 25.0 fps PAL -> 23.976 fps NTSC stretches by 25/23.976
        let stretched = rescale_cues_fps(&base_cues, 25.0, 23.976);
        assert!((stretched[1].start_sec - (1000.0 * 25.0 / 23.976)).abs() < 0.01);

        // 2. apply_affine_sync clamps `a` to [0.85, 1.18] and drops negative end_sec cues
        let affine = apply_affine_sync(&base_cues, 2.0, -20.0);
        assert_eq!(affine.len(), 1, "first cue shifted negative must be filtered");
        assert!((affine[0].start_sec - (1.18 * 1000.0 - 20.0)).abs() < 0.01);

        // 3. compute_two_point_affine guards >= 60s span and [0.85, 1.18] ratio
        assert!(compute_two_point_affine(100.0, 102.0, 140.0, 142.0).is_err());
        assert!(compute_two_point_affine(100.0, 100.0, 200.0, 300.0).is_err());
        let true_a = 25.0 / 23.976;
        let true_b = -3.5;
        let (a, b) = compute_two_point_affine(
            100.0,
            true_a * 100.0 + true_b,
            2000.0,
            true_a * 2000.0 + true_b,
        )
        .unwrap();
        assert!((a - true_a).abs() < 1e-6);
        assert!((b - true_b).abs() < 1e-4);

        // 4. detect_fps_mismatch (explicit metadata + PAL<->NTSC duration ratio)
        assert_eq!(
            detect_fps_mismatch(Some(25000), 23.976, 3000.0, 3100.0),
            Some((25.0, 23.976))
        );
        assert_eq!(
            detect_fps_mismatch(Some(23976), 23.976, 3450.0, 3600.0),
            None
        );
        assert_eq!(
            detect_fps_mismatch(None, 23.976, 3452.0, 3600.0),
            Some((25.0, 23.976))
        );
        assert_eq!(
            detect_fps_mismatch(None, 25.0, 3753.0, 3600.0),
            Some((23.976, 25.0))
        );

        // 5. check_duration_mismatch
        assert!(check_duration_mismatch(3900.0, 3600.0).is_some());
        assert!(check_duration_mismatch(2000.0, 3600.0).is_some());
        assert!(check_duration_mismatch(3400.0, 3600.0).is_none());
        assert!(check_duration_mismatch(100.0, 200.0).is_none());

        // 6. Release-cut / edition scoring
        let tok_dc = tokenize_release("Blade.Runner.1982.Directors.Cut.2160p.BluRay-FLUX", None, None, None);
        assert_eq!(tok_dc.edition.as_deref(), Some("directors_cut"));
        let tok_ext = tokenize_release("LOTR.2001.Extended.Cut.1080p.BluRay-SPARKS", None, None, None);
        assert_eq!(tok_ext.edition.as_deref(), Some("extended"));
        let tok_fc = tokenize_release("Blade.Runner.Final.Cut.2160p.REMUX", None, None, None);
        assert_eq!(tok_fc.edition.as_deref(), Some("final_cut"));

        let video_ext = VideoMatchContext {
            media_type: "movie".into(),
            imdb_id: "tt0120737".into(),
            season: None,
            episode: None,
            release_name: "LOTR.2001.Extended.Cut.2160p.BluRay.x265-FLUX.mkv".into(),
            release_group: Some("FLUX".into()),
        };
        let mut sub_ext = make_sub(
            "1",
            "tur",
            "https://s.test/ext.srt",
            "LOTR.2001.Extended.2160p.BluRay-FLUX",
        );
        let mut sub_theatrical = make_sub(
            "2",
            "tur",
            "https://s.test/theatrical.srt",
            "LOTR.2001.2160p.BluRay-FLUX",
        );
        score_subtitle_candidate(&video_ext, &mut sub_ext, false);
        score_subtitle_candidate(&video_ext, &mut sub_theatrical, false);
        assert!(sub_ext.match_score >= 95);
        assert!(sub_ext.match_reasons.iter().any(|r| r == "EXTENDED"));
        assert!(
            sub_theatrical.match_score <= 64,
            "explicit cut mismatch must be capped <= 64, got {}",
            sub_theatrical.match_score
        );
    }

    #[test]
    fn pure_rust_anchor_auto_sync_offset_pal_ntsc_dual_window_and_rejection() {
        // Generate realistic 40-minute episode dialogue timeline (irregular spacing like real speech!)
        let mut full_ref: Vec<SubtitleCue> = Vec::new();
        let mut t = 15.0f64;
        for i in 0..320usize {
            let gap = 2.8 + ((i * 37 + 13) % 19) as f64 * 0.45;
            t += gap;
            full_ref.push(SubtitleCue {
                start_sec: t,
                end_sec: t + 1.9,
                text: format!("Dialogue line #{i}"),
            });
        }

        // Case 1: Constant offset (-11.6s shift + HI/music noise injected)
        let mut shifted_target: Vec<SubtitleCue> = full_ref
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let jitter = ((i % 5) as f64 - 2.0) * 0.04; // +/- 80ms human jitter
                SubtitleCue {
                    start_sec: (c.start_sec + 11.6 + jitter).max(0.1),
                    end_sec: (c.end_sec + 11.6 + jitter).max(1.5),
                    text: format!("Türkçe #{i}"),
                }
            })
            .collect();
        shifted_target.push(SubtitleCue {
            start_sec: 2.0,
            end_sec: 4.0,
            text: "[dramatic music]".into(),
        });

        let started = Instant::now();
        let res_const = compute_anchor_alignment(&full_ref, &shifted_target)
            .expect("constant offset alignment must succeed");
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "anchor sync must run in milliseconds"
        );
        assert!((res_const.affine_a - 1.0).abs() < 0.002);
        assert!(
            (res_const.offset_b - (-11.6)).abs() < 0.15,
            "expected offset ~-11.6s, got {}",
            res_const.offset_b
        );
        assert!(res_const.matched_ratio >= 0.85);
        assert!(res_const.peak_snr >= 4.0);
        assert!(res_const.confidence_pct >= 80);
        assert_eq!(res_const.suggested_fps_note, None);

        // Case 2: PAL (25fps) target on NTSC (23.976fps) video using ONLY dual-window reference cues!
        let dual_window_ref: Vec<SubtitleCue> = full_ref
            .iter()
            .filter(|c| (120.0..=300.0).contains(&c.start_sec) || (1600.0..=1780.0).contains(&c.start_sec))
            .cloned()
            .collect();
        assert!(dual_window_ref.len() >= 30);

        let true_a = 25.0 / 23.976; // t_ref = true_a * t_tgt + true_b
        let true_b = 4.25;
        let pal_target: Vec<SubtitleCue> = full_ref
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let t_tgt = (c.start_sec - true_b) / true_a;
                let e_tgt = (c.end_sec - true_b) / true_a;
                SubtitleCue {
                    start_sec: t_tgt.max(0.1),
                    end_sec: e_tgt.max(t_tgt + 0.8),
                    text: format!("PAL TR #{i}"),
                }
            })
            .collect();

        let res_pal = compute_anchor_alignment(&dual_window_ref, &pal_target)
            .expect("dual-window PAL->NTSC alignment must succeed");
        assert!(
            (res_pal.affine_a - true_a).abs() < 0.002,
            "expected a ~ {true_a:.5}, got {}",
            res_pal.affine_a
        );
        assert!(
            (res_pal.offset_b - true_b).abs() < 0.25,
            "expected b ~ {true_b:.2}, got {}",
            res_pal.offset_b
        );
        assert_eq!(
            res_pal.suggested_fps_note.as_deref(),
            Some("25 → 23.976 fps")
        );

        // Case 3: Completely unrelated sparse/random episode must be rejected (None)!
        let unrelated: Vec<SubtitleCue> = (0..25usize)
            .map(|i| {
                let ts = 5000.0 + (i * i) as f64 * 17.3;
                SubtitleCue {
                    start_sec: ts,
                    end_sec: ts + 1.5,
                    text: format!("Other show #{i}"),
                }
            })
            .collect();
        assert!(compute_anchor_alignment(&dual_window_ref, &unrelated).is_none());
    }

    #[test]
    fn sub_prefs_store_atomic_persistence_lru_eviction_and_manual_vtt_save() {
        let dir = std::env::temp_dir().join(format!(
            "aether-sub-prefs-test-{}",
            uuid::Uuid::new_v4()
        ));
        let prefs_path = dir.join("sub_prefs.json");

        let mut store = SubPrefsStore::default();
        for i in 0..520i64 {
            store.upsert(
                format!("tt1234567:S01E{i:03}"),
                SubEpisodePref {
                    sub_fingerprint: format!("fp-{i}"),
                    sub_delay: 1.25,
                    affine_a: 1.0,
                    affine_b: 0.0,
                    manual_vtt_path: if i == 519 {
                        Some("C:\\subs\\ep519.vtt".into())
                    } else {
                        None
                    },
                    manual_label: if i == 519 {
                        Some("Yerel · ep519.srt".into())
                    } else {
                        None
                    },
                    updated_at: 1_700_000_000 + i,
                },
            );
        }

        // Bounded 500 entries with LRU eviction of oldest updated_at (0..20 evicted!)
        assert_eq!(store.len(), SUB_PREFS_MAX_ENTRIES);
        assert!(store.get("tt1234567:S01E000").is_none());
        assert!(store.get("tt1234567:S01E019").is_none());
        assert!(store.get("tt1234567:S01E020").is_some());
        assert!(store.get("tt1234567:S01E519").is_some());

        store.save_to(&prefs_path).expect("atomic save sub_prefs.json");
        let mut loaded = SubPrefsStore::load_from(&prefs_path);
        assert_eq!(loaded.len(), 500);
        assert_eq!(
            loaded
                .get("tt1234567:S01E519")
                .and_then(|p| p.manual_label.as_deref()),
            Some("Yerel · ep519.srt")
        );

        assert!(loaded.clear_manual("tt1234567:S01E519"));
        assert!(!loaded.clear_manual("tt1234567:S01E519"));
        assert_eq!(
            loaded
                .get("tt1234567:S01E519")
                .and_then(|p| p.manual_vtt_path.as_deref()),
            None
        );

        // Persistent manual VTT atomic write (including repeated overwrites via MoveFileExW)
        let manual_dir = dir.join("manual-subs");
        let p1 = save_manual_subtitle_vtt_in_dir(&manual_dir, "tt1234567:S01E519", "WEBVTT\n\nv1\n")
            .unwrap();
        let p2 = save_manual_subtitle_vtt_in_dir(&manual_dir, "tt1234567:S01E519", "WEBVTT\n\nv2\n")
            .unwrap();
        assert_eq!(p1, p2);
        assert_eq!(fs::read_to_string(&p2).unwrap(), "WEBVTT\n\nv2\n");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn subtitle_user_agent_matches_cargo_pkg_version() {
        assert_eq!(
            AETHER_SUB_USER_AGENT,
            format!("AetherPlayer/{}", env!("CARGO_PKG_VERSION"))
        );
        assert!(!AETHER_SUB_USER_AGENT.contains("0.4.0"));
    }
}
