use anyhow::{anyhow, Context, Result};
use encoding_rs::WINDOWS_1254;
use futures::future::join_all;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

use crate::api::stremio::{fetch_json_single_url_resilient, InstalledAddon};
use crate::core::config::PreferredLang;

pub const OPENSUBTITLES_V3_BASE: &str = "https://opensubtitles-v3.strem.io/subtitles";
pub const SUBTITLEDB_CFG_B64: &str = "eyJsIjpbInRyIiwiZW4iXSwiaCI6ImluY2x1ZGUiLCJuIjo1MH0";
pub const THEINTRODB_V4_BASE: &str = "https://api.theintrodb.org/v4/media";
pub const ANISKIP_V2_BASE: &str = "https://api.aniskip.com/v2/skip-times";

/// Returns `%TEMP%\aether-gpui-subs\` (created automatically) where translated / decoded `.vtt`
/// files are stored for direct `libmpv` `sub-add` loading.
pub fn subtitle_cache_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("aether-gpui-subs");
    let _ = fs::create_dir_all(&dir);
    dir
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
    "skgtv", "lazycunts", "nogrp", "d3g", "maxx", "kebab", "edhd", "x0r", "zer0",
];

const NON_SUB_GROUP_TOKENS: &[&str] = &[
    "dl", "rip", "hd", "uhd", "fhd", "hdr", "hdr10", "hdr10plus", "dv", "dovi", "264", "265",
    "x264", "x265", "h264", "h265", "hevc", "av1", "avc", "xvid", "10bit", "8bit", "web", "webdl",
    "webrip", "bluray", "bdrip", "brrip", "remux", "hdtv", "pdtv", "dvdrip", "eng", "english",
    "tur", "turkish", "tr", "en", "sdh", "hi", "cc", "forced", "repack", "proper", "ddp", "ddp5",
    "dd5", "dd", "atmos", "aac", "ac3", "eac3", "dts", "dtshd", "truehd", "multi", "dual", "sub",
    "subs", "srt", "vtt", "ass", "mkv", "mp4", "avi", "2160p", "1080p", "720p", "480p", "4k",
    "amzn", "nf", "dsnp", "atvp", "hmax", "pcok", "hulu", "pmtp", "max", "ma", "complete",
    "extended", "uncut", "unrated", "imax",
];

#[derive(Debug, Clone, Default)]
pub struct ReleaseTokens {
    pub tokens: Vec<String>,
    pub group: Option<String>,
    pub source: Option<String>,
    pub service: Option<String>,
    pub resolution: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub is_sdh: bool,
    pub is_forced: bool,
    pub is_repack: bool,
}

fn sub_extract_group(cleaned: &str, explicit: Option<&str>) -> Option<String> {
    if let Some(eg) = explicit {
        let norm: String = eg
            .trim()
            .to_ascii_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect();
        if norm.len() >= 2 && !NON_SUB_GROUP_TOKENS.contains(&norm.as_str()) {
            return Some(norm);
        }
    }

    static RE_BRACKET: OnceLock<Regex> = OnceLock::new();
    let re_bracket = RE_BRACKET.get_or_init(|| Regex::new(r"\[([A-Za-z0-9._-]{2,20})\]\s*$").unwrap());
    if let Some(caps) = re_bracket.captures(cleaned) {
        let cand: String = caps[1]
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

    static RE_STRIP_BRACKET: OnceLock<Regex> = OnceLock::new();
    let re_strip = RE_STRIP_BRACKET.get_or_init(|| Regex::new(r"\s*\[[^\]]*\]\s*$").unwrap());
    let without_brackets = re_strip.replace(cleaned, "").trim().to_string();

    static RE_HYPHEN: OnceLock<Regex> = OnceLock::new();
    let re_hyphen = RE_HYPHEN
        .get_or_init(|| Regex::new(r"(?i)-([A-Za-z0-9]{2,18})(?:\.(?:srt|vtt|ass|mkv|mp4))?$").unwrap());
    if let Some(caps) = re_hyphen.captures(&without_brackets) {
        let cand = caps[1].to_ascii_lowercase();
        let is_se = Regex::new(r"^s\d+e\d+$").unwrap().is_match(&cand);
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
    static RE_EXT: OnceLock<Regex> = OnceLock::new();
    let re_ext = RE_EXT.get_or_init(|| {
        Regex::new(r"(?i)\.(mkv|mp4|avi|mov|m4v|webm|ts|srt|vtt|ass|ssa|sub|idx|zip|gz)$").unwrap()
    });
    let cleaned = re_ext.replace(raw.trim(), "").trim().to_string();

    let resolution = if Regex::new(r"(?i)\b(2160p|4k|uhd)\b").unwrap().is_match(&cleaned) {
        Some("2160p".to_string())
    } else if Regex::new(r"(?i)\b(1080p|fhd)\b").unwrap().is_match(&cleaned) {
        Some("1080p".to_string())
    } else if Regex::new(r"(?i)\b720p\b").unwrap().is_match(&cleaned) {
        Some("720p".to_string())
    } else if Regex::new(r"(?i)\b(480p|576p)\b").unwrap().is_match(&cleaned) {
        Some("480p".to_string())
    } else {
        None
    };

    let source = if Regex::new(r"(?i)\b(remux|bdremux)\b").unwrap().is_match(&cleaned) {
        Some("remux".to_string())
    } else if Regex::new(r"(?i)\b(blu-?ray|bdrip|brrip)\b").unwrap().is_match(&cleaned) {
        Some("bluray".to_string())
    } else if Regex::new(r"(?i)\b(web-?dl|webdl)\b").unwrap().is_match(&cleaned) {
        Some("web-dl".to_string())
    } else if Regex::new(r"(?i)\b(web-?rip|webrip)\b").unwrap().is_match(&cleaned) {
        Some("webrip".to_string())
    } else if Regex::new(r"(?i)\b(hdtv|pdtv|sdtv|dsr)\b").unwrap().is_match(&cleaned) {
        Some("hdtv".to_string())
    } else if Regex::new(r"(?i)\b(dvdrip|dvd-?rip)\b").unwrap().is_match(&cleaned) {
        Some("dvdrip".to_string())
    } else if Regex::new(r"(?i)\b(hdcam|cam|telesync|hdts|ts|scr|screener)\b")
        .unwrap()
        .is_match(&cleaned)
    {
        Some("cam".to_string())
    } else if Regex::new(r"(?i)(?:^|[.\s_-])web(?:[.\s_-]|$)").unwrap().is_match(&cleaned) {
        Some("web-dl".to_string())
    } else {
        None
    };

    let service = if Regex::new(r"(?i)\b(amzn|amazon)\b").unwrap().is_match(&cleaned) {
        Some("amzn".to_string())
    } else if Regex::new(r"(?i)\b(nf|netflix)\b").unwrap().is_match(&cleaned) {
        Some("nf".to_string())
    } else if Regex::new(r"(?i)\b(dsnp|disney\+?|dsny)\b").unwrap().is_match(&cleaned) {
        Some("dsnp".to_string())
    } else if Regex::new(r"(?i)\b(atvp|appletv\+?|aptv)\b").unwrap().is_match(&cleaned) {
        Some("atvp".to_string())
    } else if Regex::new(r"(?i)\b(hmax|hbomax)\b").unwrap().is_match(&cleaned) {
        Some("hmax".to_string())
    } else if Regex::new(r"(?i)\b(pcok|peacock)\b").unwrap().is_match(&cleaned) {
        Some("pcok".to_string())
    } else if Regex::new(r"(?i)\bhulu\b").unwrap().is_match(&cleaned) {
        Some("hulu".to_string())
    } else if Regex::new(r"(?i)\b(pmtp|paramount\+?)\b").unwrap().is_match(&cleaned) {
        Some("pmtp".to_string())
    } else {
        None
    };

    let mut season = explicit_season;
    let mut episode = explicit_episode;
    static RE_SE: OnceLock<Regex> = OnceLock::new();
    let re_se = RE_SE.get_or_init(|| Regex::new(r"(?i)\bS(\d{1,2})[ ._-]?E(\d{1,3})\b").unwrap());
    static RE_X: OnceLock<Regex> = OnceLock::new();
    let re_x = RE_X.get_or_init(|| Regex::new(r"(?i)\b(\d{1,2})x(\d{1,3})\b").unwrap());
    if let Some(c) = re_se.captures(&cleaned).or_else(|| re_x.captures(&cleaned)) {
        if season.is_none() {
            season = c[1].parse().ok();
        }
        if episode.is_none() {
            episode = c[2].parse().ok();
        }
    }

    let is_sdh = Regex::new(r"(?i)\b(sdh|hi|hearing[\s._-]?impaired)\b")
        .unwrap()
        .is_match(&cleaned);
    let is_forced = Regex::new(r"(?i)\b(forced|foreign[\s._-]?only)\b")
        .unwrap()
        .is_match(&cleaned);
    let is_repack = Regex::new(r"(?i)\b(repack|proper)\b").unwrap().is_match(&cleaned);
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
    let v_tok = tokenize_release(
        &video.release_name,
        video.release_group.as_deref(),
        video.season,
        video.episode,
    );

    let sub_text = [
        sub.movie_release_name.as_deref().unwrap_or(""),
        sub.subtitle_file_name.as_deref().unwrap_or(""),
        sub.release_group.as_deref().unwrap_or(""),
        &sub.label,
    ]
    .join(" ");
    let s_tok = tokenize_release(&sub_text, sub.release_group.as_deref(), sub.season, sub.episode);

    sub.lang_code = normalize_lang(&sub.lang);
    sub.is_sdh = sub.hearing_impaired || s_tok.is_sdh;
    sub.is_forced = s_tok.is_forced;

    let has_sub_signals = s_tok.group.is_some()
        || s_tok.source.is_some()
        || s_tok.service.is_some()
        || s_tok.resolution.is_some();
    let has_video_signals = v_tok.group.is_some()
        || v_tok.source.is_some()
        || v_tok.service.is_some()
        || v_tok.resolution.is_some();

    let mut reasons = Vec::new();
    let mut score: i32;

    if !has_sub_signals {
        score = 52;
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
        if sub.is_sdh && !prefer_sdh {
            score -= 3;
        }
        if sub.is_forced {
            score -= 25;
        }
        reasons.push(sub.source.clone());
    } else {
        score = if has_video_signals { 20 } else { 42 };
        let mut wrong_episode = false;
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

        // 5. Episode confirmation (+10 / hard cap on wrong episode)
        let v_s = video.season.or(v_tok.season);
        let v_e = video.episode.or(v_tok.episode);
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
        if wrong_episode {
            score = score.min(20);
        }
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

pub fn rank_subtitles(
    candidates: Vec<SubtitleCandidate>,
    video: &VideoMatchContext,
    preferred_lang: PreferredLang,
) -> Vec<SubtitleCandidate> {
    let pref = preferred_lang.iso2();
    let sec = if pref == "tr" { "en" } else { "tr" };

    let mut seen_urls = HashSet::new();
    let mut scored = Vec::with_capacity(candidates.len());
    for mut item in candidates {
        let key = item.url.trim().to_ascii_lowercase();
        if key.is_empty() || !seen_urls.insert(key) {
            continue;
        }
        score_subtitle_candidate(video, &mut item, false);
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
        } else if l.contains("subtitledb") {
            1
        } else {
            2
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

// ============================================================================
// PARALLEL MULTI-SOURCE SUBTITLE SEARCH (OpenSubtitles v3 + TheSubtitleDB + Addons)
// ============================================================================

fn parse_stremio_subtitles_json(
    json: &Value,
    source_name: &str,
    id_prefix: &str,
    ctx: &VideoMatchContext,
) -> Vec<SubtitleCandidate> {
    let Some(subs) = json.get("subtitles").and_then(|s| s.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(subs.len());
    for (idx, s) in subs.iter().enumerate() {
        let Some(url) = s.get("url").and_then(|v| v.as_str()).map(str::trim) else {
            continue;
        };
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let lang = s
            .get("lang")
            .and_then(|v| v.as_str())
            .unwrap_or("und")
            .to_string();
        let lang_code = normalize_lang(&lang);
        let movie_release_name = s
            .get("movieReleaseName")
            .or_else(|| s.get("release"))
            .and_then(|v| v.as_str())
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty());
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
        let raw_id = s
            .get("id")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| idx.to_string());
        let label = movie_release_name
            .clone()
            .or_else(|| subtitle_file_name.clone())
            .unwrap_or_else(|| format!("{source_name} · {} #{}", lang_code.to_uppercase(), idx + 1));

        out.push(SubtitleCandidate {
            id: format!("{id_prefix}-{raw_id}"),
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
            season: ctx.season,
            episode: ctx.episode,
            match_score: 0,
            match_tier: MatchTier::Mid,
            match_reasons: Vec::new(),
            is_forced: false,
            is_sdh: hearing_impaired,
        });
    }
    out
}

/// Searches OpenSubtitles v3, TheSubtitleDB, and any user-installed subtitle addons in parallel.
pub async fn search_subtitles_parallel(
    http: &reqwest::Client,
    ctx: &VideoMatchContext,
    user_addons: &[InstalledAddon],
    preferred_lang: PreferredLang,
) -> Vec<SubtitleCandidate> {
    if ctx.imdb_id.trim().is_empty() {
        return Vec::new();
    }
    let path = ctx.stremio_sub_path();

    let mut targets: Vec<(String, String, String)> = vec![
        (
            "OpenSubtitles v3".to_string(),
            "os3".to_string(),
            format!("{OPENSUBTITLES_V3_BASE}/{path}"),
        ),
        (
            "TheSubtitleDB".to_string(),
            "sdb".to_string(),
            format!("https://api.thesubtitledb.org/integrations/stremio/{SUBTITLEDB_CFG_B64}/subtitles/{path}"),
        ),
    ];

    for addon in user_addons.iter().filter(|a| a.supports_subtitles()) {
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
        targets.push((
            addon.name.clone(),
            format!("usr-{prefix}"),
            format!("{}/subtitles/{path}", addon.base_url()),
        ));
        if targets.len() >= 5 {
            break;
        }
    }

    let _ = http;
    let futs = targets.into_iter().map(|(source_name, prefix, url)| {
        let ctx_clone = ctx.clone();
        async move {
            fetch_json_single_url_resilient(&url, 7)
                .await
                .map(|json| parse_stremio_subtitles_json(&json, &source_name, &prefix, &ctx_clone))
                .unwrap_or_default()
        }
    });

    let combined: Vec<SubtitleCandidate> = join_all(futs).await.into_iter().flatten().collect();
    rank_subtitles(combined, ctx, preferred_lang)
}

// ============================================================================
// UTF-8 + WINDOWS-1254 TURKISH DECODER, SRT/VTT/ASS PARSER & SYNC MATH
// ============================================================================

/// Decodes raw subtitle bytes cleanly:
/// 1. Handles UTF-8 BOM and UTF-16 LE/BE BOMs.
/// 2. Decodes valid UTF-8 directly.
/// 3. Falls back automatically to `WINDOWS-1254` (Turkish ANSI) so `ğ, Ğ, ı, İ, ş, Ş, ö, Ö, ü, Ü, ç, Ç`
///    render with 100% fidelity!
pub fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    let (cow, _, _) = WINDOWS_1254.decode(bytes);
    cow.into_owned()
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
        .map(|c| SubtitleCue {
            start_sec: (((c.start_sec + d).max(0.0)) * 1000.0).round() / 1000.0,
            end_sec: (((c.end_sec + d).max(0.0)) * 1000.0).round() / 1000.0,
            text: c.text.clone(),
        })
        .collect()
}

fn parse_timestamp_sec(raw: &str) -> Option<f64> {
    static RE_TS: OnceLock<Regex> = OnceLock::new();
    let re = RE_TS.get_or_init(|| {
        Regex::new(r"^(?:(\d{1,2}):)?(\d{1,2}):(\d{1,2})(?:[.,](\d{1,3}))?$").unwrap()
    });
    let caps = re.captures(raw.trim())?;
    let hh: f64 = caps
        .get(1)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0.0);
    let mm: f64 = caps[2].parse().ok()?;
    let ss: f64 = caps[3].parse().ok()?;
    let ms_str = caps.get(4).map(|m| m.as_str()).unwrap_or("0");
    let padded = format!("{ms_str:0<3}");
    let ms: f64 = padded[..3].parse().ok().unwrap_or(0.0);
    Some(hh * 3600.0 + mm * 60.0 + ss + ms / 1000.0)
}

fn parse_ass_time_sec(raw: &str) -> Option<f64> {
    static RE_ASS: OnceLock<Regex> = OnceLock::new();
    let re = RE_ASS.get_or_init(|| {
        Regex::new(r"^(\d+):(\d{1,2}):(\d{1,2})(?:[.,](\d{1,3}))?$").unwrap()
    });
    let caps = re.captures(raw.trim())?;
    let hh: f64 = caps[1].parse().ok()?;
    let mm: f64 = caps[2].parse().ok()?;
    let ss: f64 = caps[3].parse().ok()?;
    let frac = match caps.get(4).map(|m| m.as_str()) {
        Some(f) if f.len() == 2 => f.parse::<f64>().unwrap_or(0.0) / 100.0,
        Some(f) => {
            let padded = format!("{f:0<3}");
            padded[..3].parse::<f64>().unwrap_or(0.0) / 1000.0
        }
        None => 0.0,
    };
    Some(hh * 3600.0 + mm * 60.0 + ss + frac)
}

pub fn seconds_to_vtt_time(sec: f64) -> String {
    let clamped = if sec.is_finite() && sec > 0.0 { sec } else { 0.0 };
    let total_ms = (clamped * 1000.0).round() as u64;
    let hh = total_ms / 3_600_000;
    let mm = (total_ms % 3_600_000) / 60_000;
    let ss = (total_ms % 60_000) / 1_000;
    let ms = total_ms % 1_000;
    format!("{hh:02}:{mm:02}:{ss:02}.{ms:03}")
}

fn clean_cue_text(text: &str) -> String {
    static RE_ASS_TAG: OnceLock<Regex> = OnceLock::new();
    let re_tag = RE_ASS_TAG.get_or_init(|| Regex::new(r"\{\\[^}]*\}").unwrap());
    re_tag
        .replace_all(text, "")
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .trim()
        .to_string()
}

fn parse_ass_cues(normalized: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut start_idx = 1usize;
    let mut end_idx = 2usize;
    let mut text_idx = 9usize;

    for raw_line in normalized.lines() {
        let line = raw_line.trim();
        if line.len() >= 7 && line[..7].eq_ignore_ascii_case("format:") {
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
        if line.len() >= 9 && line[..9].eq_ignore_ascii_case("dialogue:") {
            let body = line[9..].trim();
            let parts: Vec<&str> = body.splitn(text_idx + 1, ',').collect();
            if parts.len() <= text_idx {
                continue;
            }
            if let (Some(start), Some(end)) = (
                parse_ass_time_sec(parts[start_idx]),
                parse_ass_time_sec(parts[end_idx]),
            ) {
                let text = clean_cue_text(parts[text_idx]);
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

pub fn parse_subtitle_cues(raw_text: &str) -> Vec<SubtitleCue> {
    let normalized = raw_text
        .trim_start_matches('\u{FEFF}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    if trimmed.starts_with("[Script Info]") || trimmed.contains("\nDialogue:") || trimmed.starts_with("Dialogue:") {
        return parse_ass_cues(trimmed);
    }

    let mut cues = Vec::new();
    for block in trimmed.split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim_end).collect();
        let Some(time_idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let mut parts = lines[time_idx].split("-->");
        let Some(start_raw) = parts.next() else { continue };
        let Some(end_raw_full) = parts.next() else { continue };
        let end_raw = end_raw_full.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (parse_timestamp_sec(start_raw), parse_timestamp_sec(end_raw)) else {
            continue;
        };
        let text = lines[time_idx + 1..]
            .iter()
            .map(|l| clean_cue_text(l))
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if end > start && !text.is_empty() {
            cues.push(SubtitleCue {
                start_sec: start,
                end_sec: end,
                text,
            });
        }
    }

    cues.sort_by(|a, b| a.start_sec.total_cmp(&b.start_sec));
    cues
}

pub fn cues_to_vtt(cues: &[SubtitleCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for cue in cues {
        out.push_str(&seconds_to_vtt_time(cue.start_sec));
        out.push_str(" --> ");
        out.push_str(&seconds_to_vtt_time(cue.end_sec));
        out.push('\n');
        out.push_str(&cue.text);
        out.push_str("\n\n");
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

// ============================================================================
// LIVE EN -> TR BATCHED TRANSLATION + DISK CACHE (%TEMP%\aether-gpui-subs\)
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

/// Downloads a remote subtitle URL, decodes UTF-8 or Windows-1254 Turkish cleanly, and writes
/// a normalized UTF-8 `.vtt` file to `%TEMP%\aether-gpui-subs\` ready for `libmpv` `sub-add`.
pub async fn download_subtitle_to_vtt(http: &reqwest::Client, url: &str) -> Result<PathBuf> {
    let hash = hash_subtitle_key(url);
    let vtt_path = subtitle_cache_dir().join(format!("{hash}_orig.vtt"));
    if vtt_path.is_file() {
        if let Ok(meta) = fs::metadata(&vtt_path) {
            if meta.len() > 16 {
                return Ok(vtt_path);
            }
        }
    }
    let resp = http
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .with_context(|| format!("failed to download subtitle {url}"))?;
    if !resp.status().is_success() {
        return Err(anyhow!("subtitle returned HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await?;
    let decoded = decode_subtitle_bytes(&bytes);
    let vtt = srt_to_vtt(&decoded);
    fs::write(&vtt_path, vtt)?;
    Ok(vtt_path)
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
    let dur = duration_sec.filter(|d| d.is_finite() && *d > 0.0).unwrap_or(0.0);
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
                id: format!("{key}-{}-{}", start_sec.round() as u64, end_sec.round() as u64),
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
        let Some(iv) = item.get("interval") else { continue };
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
            id: format!("ani-{skip_type}-{}-{}", start.round() as u64, end.round() as u64),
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
    let mut url = format!("{THEINTRODB_V4_BASE}?imdb_id={}", urlencoding::encode(imdb_id.trim()));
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

pub fn active_skip_segment(segments: &[SkipSegment], current_time_sec: f64) -> Option<&SkipSegment> {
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

    #[test]
    fn release_group_scorer_and_tr_en_ranking() {
        let video = VideoMatchContext {
            media_type: "series".into(),
            imdb_id: "tt16358384".into(),
            season: Some(4),
            episode: Some(8),
            release_name: "Tulsa.King.S04E08.Storm.Front.2160p.10bit.AMZN.WEB-DL.DDP5.1.HEVC-Vyndros.mkv".into(),
            release_group: Some("Vyndros".into()),
        };

        let mut exact = make_sub("1", "tur", "https://s.test/1.srt", "Tulsa.King.S04E08.2160p.AMZN.WEB-DL.DDP5.1.HEVC-Vyndros");
        let mut hdtv = make_sub("2", "tur", "https://s.test/2.srt", "Tulsa.King.S04E08.720p.HDTV.x264-LOL");
        let mut wrong_ep = make_sub("3", "tur", "https://s.test/3.srt", "Tulsa.King.S04E07.2160p.AMZN.WEB-DL-Vyndros");
        let mut forced = make_sub("4", "tur", "https://s.test/4.srt", "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros.FORCED");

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
                make_sub("en1", "eng", "https://s.test/en.srt", "Tulsa.King.S04E08.AMZN.WEB-DL-Vyndros"),
                make_sub("tr2", "tur", "https://s.test/tr-hdtv.srt", "Tulsa.King.S04E08.HDTV-LOL"),
                make_sub("tr1", "tur", "https://s.test/tr-vyn.srt", "Tulsa.King.S04E08.2160p.AMZN.WEB-DL-Vyndros"),
                make_sub("tr1-dup", "tur", "https://s.test/tr-vyn.srt", "Duplicate URL"),
                make_sub("fr1", "fre", "https://s.test/fr.srt", "Tulsa.King.S04E08.AMZN.WEB-DL-Vyndros"),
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
}
