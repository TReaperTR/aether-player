//! Safe, zero-C-compiler Rust FFI wrapper for `libmpv-2.dll` via `libloading`.
//!
//! Dynamically locates and binds `libmpv-2.dll` at runtime (app directory ->
//! `%LOCALAPPDATA%\Programs\stremio-enhanced\libmpv-2.dll` ->
//! `%LOCALAPPDATA%\Programs\Stremio\libmpv-2.dll` -> `PATH`) and exposes a
//! thread-safe [`MpvController`] backed by an embedded `vo=libmpv` software BGRA
//! render engine (`mpv_render_context_*`) and dedicated `mpv_wait_event` thread.

use std::collections::BTreeMap;
use std::ffi::{c_char, c_int, c_ulong, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use libloading::Library;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, watch};

use super::render_ctx::{
    generate_synthetic_test_frame, FrameSink, MpvRenderEngine, VideoFrame,
};
pub use super::shaders::{
    discover_shader_files, ensure_bundled_shaders, format_mpv_shader_list, gpu_shader_cache_dir,
    parse_active_shader_names, recommend_shader_profile, ShaderApplyResult, ShaderProfile,
};
use super::video_host::{discover_gpui_hwnd_on_current_thread, VideoHost, ViewportRect};

// ============================================================================
// libmpv C ABI Constants & Structs (mpv/client.h & mpv/render.h API v2)
// ============================================================================

/// Opaque `mpv_handle` pointer type.
#[repr(C)]
pub struct MpvHandle {
    _private: [u8; 0],
}

/// Opaque `mpv_render_context` pointer type (`mpv/render.h`).
#[repr(C)]
pub struct MpvRenderContext {
    _private: [u8; 0],
}

/// `mpv_render_param` C ABI struct (`mpv/render.h`, 16 bytes on x86_64).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MpvRenderParam {
    pub param_type: c_int,
    pub data: *mut c_void,
}

/// Callback invoked by `libmpv` whenever a new rendered video frame is ready.
pub type MpvRenderUpdateFn = unsafe extern "C" fn(cb_ctx: *mut c_void);

pub const MPV_RENDER_PARAM_INVALID: c_int = 0;
pub const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
pub const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
pub const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
pub const MPV_RENDER_PARAM_SKIP_RENDERING: c_int = 13;
pub const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
pub const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;

pub const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

pub const MPV_FORMAT_NONE: c_int = 0;
pub const MPV_FORMAT_STRING: c_int = 1;
pub const MPV_FORMAT_OSD_STRING: c_int = 2;
pub const MPV_FORMAT_FLAG: c_int = 3;
pub const MPV_FORMAT_INT64: c_int = 4;
pub const MPV_FORMAT_DOUBLE: c_int = 5;
pub const MPV_FORMAT_NODE: c_int = 6;

pub const MPV_EVENT_NONE: c_int = 0;
pub const MPV_EVENT_SHUTDOWN: c_int = 1;
pub const MPV_EVENT_LOG_MESSAGE: c_int = 2;
pub const MPV_EVENT_GET_PROPERTY_REPLY: c_int = 3;
pub const MPV_EVENT_SET_PROPERTY_REPLY: c_int = 4;
pub const MPV_EVENT_COMMAND_REPLY: c_int = 5;
pub const MPV_EVENT_START_FILE: c_int = 6;
pub const MPV_EVENT_END_FILE: c_int = 7;
pub const MPV_EVENT_FILE_LOADED: c_int = 8;
pub const MPV_EVENT_IDLE: c_int = 11;
pub const MPV_EVENT_TICK: c_int = 14;
pub const MPV_EVENT_CLIENT_MESSAGE: c_int = 16;
pub const MPV_EVENT_VIDEO_RECONFIG: c_int = 17;
pub const MPV_EVENT_AUDIO_RECONFIG: c_int = 18;
pub const MPV_EVENT_SEEK: c_int = 20;
pub const MPV_EVENT_PLAYBACK_RESTART: c_int = 21;
pub const MPV_EVENT_PROPERTY_CHANGE: c_int = 22;
pub const MPV_EVENT_QUEUE_OVERFLOW: c_int = 24;
pub const MPV_EVENT_HOOK: c_int = 25;

pub const MPV_END_FILE_REASON_EOF: c_int = 0;
pub const MPV_END_FILE_REASON_STOP: c_int = 2;
pub const MPV_END_FILE_REASON_QUIT: c_int = 3;
pub const MPV_END_FILE_REASON_ERROR: c_int = 4;
pub const MPV_END_FILE_REASON_REDIRECT: c_int = 5;

pub const MPV_ERROR_SUCCESS: c_int = 0;
pub const MPV_ERROR_PROPERTY_UNAVAILABLE: c_int = -10;

#[repr(C)]
pub struct MpvEvent {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct MpvEventStartFile {
    pub playlist_entry_id: i64,
}

#[repr(C)]
pub struct MpvEventEndFile {
    pub reason: c_int,
    pub error: c_int,
    pub playlist_entry_id: i64,
    pub playlist_insert_id: i64,
    pub playlist_insert_num_entries: c_int,
}

#[repr(C)]
pub struct MpvEventLogMessage {
    pub prefix: *const c_char,
    pub level: *const c_char,
    pub text: *const c_char,
    pub log_level: c_int,
}

// Property observation userdata tags
const OBS_PAUSE: u64 = 1;
const OBS_IDLE_ACTIVE: u64 = 2;
const OBS_EOF_REACHED: u64 = 3;
const OBS_PAUSED_FOR_CACHE: u64 = 4;
const OBS_CACHE_BUFFERING_STATE: u64 = 5;
const OBS_TIME_POS: u64 = 6;
const OBS_DURATION: u64 = 7;
const OBS_VOLUME: u64 = 8;
const OBS_MUTE: u64 = 9;
const OBS_SPEED: u64 = 10;
const OBS_PANSCAN: u64 = 11;
const OBS_SUB_DELAY: u64 = 12;
const OBS_SUB_SCALE: u64 = 13;
const OBS_SUB_POS: u64 = 14;
const OBS_SUB_VISIBILITY: u64 = 15;
const OBS_SID: u64 = 16;
const OBS_SECONDARY_SID: u64 = 17;
const OBS_AID: u64 = 18;
const OBS_VIDEO_CODEC: u64 = 19;
const OBS_AUDIO_CODEC: u64 = 20;
const OBS_WIDTH: u64 = 21;
const OBS_HEIGHT: u64 = 22;
const OBS_TRACK_LIST_COUNT: u64 = 23;
const OBS_PATH: u64 = 24;
const OBS_MEDIA_TITLE: u64 = 25;
const OBS_CORE_IDLE: u64 = 26;
const OBS_CHAPTER_LIST_COUNT: u64 = 27;
const OBS_ESTIMATED_VF_FPS: u64 = 28;
const OBS_CONTAINER_FPS: u64 = 29;
const OBS_FRAME_DROP_COUNT: u64 = 30;
const OBS_DECODER_FRAME_DROP_COUNT: u64 = 31;
const OBS_HWDEC_CURRENT: u64 = 32;
const OBS_CURRENT_VO: u64 = 33;
const OBS_GLSL_SHADERS: u64 = 34;
const OBS_AUDIO_DELAY: u64 = 35;
const OBS_CHAPTER: u64 = 36;

/// Named MPV audio filter label for Night Mode Dynamic Range Compression (`dynaudnorm`).
pub const NIGHT_MODE_AF_LABEL: &str = "@nightmode";
/// MPV `af add` filter spec preserving native sample rate and coupled multi-channel gain.
pub const NIGHT_MODE_AF_SPEC: &str = "@nightmode:lavfi=[dynaudnorm=f=150:g=15:p=0.9:m=10:c=1]";
/// Maximum absolute subtitle timing delay (`±600.0s`, unified with `subtitles.rs`).
pub const SUB_DELAY_MAX_SECS: f64 = 600.0;

fn default_video_aspect_override() -> String {
    "-1".to_string()
}

fn normalize_video_aspect_override(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("no")
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("original")
        || trimmed == "-1"
    {
        "-1".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Returns `%APPDATA%\aether-gpui\icc-cache` beside `shader-cache` for `libmpv` ICC profile caching.
pub fn gpu_icc_cache_dir() -> PathBuf {
    if let Some(parent) = gpu_shader_cache_dir().parent() {
        return parent.join("icc-cache");
    }
    if let Some(roaming) =
        dirs::config_dir().or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
    {
        return roaming.join("aether-gpui").join("icc-cache");
    }
    std::env::temp_dir().join("aether-gpui").join("icc-cache")
}

// ============================================================================
// Public Domain Types (UI / QA Friendly)
// ============================================================================

/// Subtitle visual styling presets (matched 1:1 with Aether Cinema Subtitle Studio).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SubStylePreset {
    #[default]
    Netflix,
    AppleGlass,
    PrimeYellow,
    Cinema,
}

impl SubStylePreset {
    pub fn label_tr(self) -> &'static str {
        match self {
            Self::Netflix => "Netflix",
            Self::AppleGlass => "Apple Cam",
            Self::PrimeYellow => "Sarı",
            Self::Cinema => "Sinema",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Netflix => "Netflix",
            Self::AppleGlass => "Apple Glass",
            Self::PrimeYellow => "Prime Yellow",
            Self::Cinema => "Cinema",
        }
    }

    pub fn all() -> &'static [SubStylePreset] {
        &[
            Self::Netflix,
            Self::AppleGlass,
            Self::PrimeYellow,
            Self::Cinema,
        ]
    }
}

#[cfg(has_core)]
impl From<crate::core::config::SubtitleStylePreset> for SubStylePreset {
    fn from(v: crate::core::config::SubtitleStylePreset) -> Self {
        match v {
            crate::core::config::SubtitleStylePreset::Netflix => Self::Netflix,
            crate::core::config::SubtitleStylePreset::AppleGlass => Self::AppleGlass,
            crate::core::config::SubtitleStylePreset::PrimeYellow => Self::PrimeYellow,
            crate::core::config::SubtitleStylePreset::Cinema => Self::Cinema,
        }
    }
}

#[cfg(has_core)]
impl From<SubStylePreset> for crate::core::config::SubtitleStylePreset {
    fn from(v: SubStylePreset) -> Self {
        match v {
            SubStylePreset::Netflix => Self::Netflix,
            SubStylePreset::AppleGlass => Self::AppleGlass,
            SubStylePreset::PrimeYellow => Self::PrimeYellow,
            SubStylePreset::Cinema => Self::Cinema,
        }
    }
}

/// Formats seconds into `MM:SS` or `H:MM:SS` for HUD playback timelines.
pub fn format_playback_time(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "00:00".to_string();
    }
    let total = secs.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Metadata for a single video, audio, or subtitle track reported by `libmpv`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MpvTrack {
    pub id: i64,
    /// `"video"`, `"audio"`, or `"sub"`
    pub track_type: String,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub selected: bool,
    pub external: bool,
    pub external_filename: Option<String>,
    pub default_track: bool,
    pub forced: bool,
    #[serde(default)]
    pub ff_index: Option<i64>,
}

/// Chapter marker reported by `libmpv` (`chapter-list`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MpvChapter {
    pub title: String,
    pub time: f64,
}

/// Returns the active chapter `(index, &MpvChapter)` for playback timestamp `secs`
/// (the last chapter whose start time is `<= secs + 0.05`).
pub fn chapter_at_time(chapters: &[MpvChapter], secs: f64) -> Option<(usize, &MpvChapter)> {
    if chapters.is_empty() || !secs.is_finite() {
        return None;
    }
    let t = secs.max(0.0);
    chapters
        .iter()
        .enumerate()
        .rev()
        .find(|(_, c)| c.time.is_finite() && c.time <= t + 0.05)
}

fn resolve_prev_chapter_index(
    chapters: &[MpvChapter],
    time_pos: f64,
    fallback_current: Option<usize>,
) -> Option<usize> {
    if chapters.is_empty() {
        return None;
    }
    let t = if time_pos.is_finite() {
        time_pos.max(0.0)
    } else {
        0.0
    };
    let cur_idx = chapter_at_time(chapters, t)
        .map(|(i, _)| i)
        .or_else(|| fallback_current.filter(|&i| i < chapters.len()))
        .unwrap_or(0);
    let cur = &chapters[cur_idx];
    if t - cur.time > 3.0 {
        Some(cur_idx)
    } else {
        Some(cur_idx.saturating_sub(1))
    }
}

fn resolve_next_chapter_index(
    chapters: &[MpvChapter],
    time_pos: f64,
    fallback_current: Option<usize>,
) -> Option<usize> {
    if chapters.is_empty() {
        return None;
    }
    let t = if time_pos.is_finite() {
        time_pos.max(0.0)
    } else {
        0.0
    };
    let next_idx = match chapter_at_time(chapters, t) {
        Some((idx, _)) => idx + 1,
        None => match fallback_current.filter(|&i| i < chapters.len()) {
            Some(idx) => idx + 1,
            None => 0,
        },
    };
    if next_idx < chapters.len() {
        Some(next_idx)
    } else {
        None
    }
}

/// Clean frame capture mode passed to `libmpv` `screenshot-to-file`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ScreenshotMode {
    /// Clean decoded/scaled video frame only (zero HUD, zero subtitles).
    Video,
    /// Video frame with active subtitles burned in (zero HUD).
    Subtitles,
}

impl ScreenshotMode {
    pub fn as_mpv_arg(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Subtitles => "subtitles",
        }
    }
}

fn sanitize_screenshot_title(title: &str) -> String {
    let mut cleaned = String::with_capacity(title.len().min(80));
    let mut prev_sep = false;

    for ch in title.trim().chars() {
        let is_forbidden = ch.is_control()
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
        if is_forbidden || ch.is_whitespace() || ch == '_' {
            if !prev_sep && !cleaned.is_empty() {
                cleaned.push('_');
                prev_sep = true;
            }
        } else {
            cleaned.push(ch);
            prev_sep = false;
        }
        if cleaned.chars().count() >= 80 {
            break;
        }
    }

    let trimmed = cleaned.trim_matches(|c| c == '_' || c == '.' || c == ' ');
    if trimmed.is_empty() {
        return "AetherPlayer".to_string();
    }

    let upper = trimmed.to_ascii_uppercase();
    let is_win_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if is_win_reserved {
        format!("{trimmed}_clip")
    } else {
        trimmed.to_string()
    }
}

fn build_screenshot_path_in_dir(dir: &Path, title: &str, time_pos: f64) -> PathBuf {
    let safe_title = sanitize_screenshot_title(title);
    let total_secs = if time_pos.is_finite() && time_pos > 0.0 {
        time_pos.floor() as u64
    } else {
        0
    };
    let hh = total_secs / 3600;
    let mm = (total_secs % 3600) / 60;
    let ss = total_secs % 60;
    let stem = format!("{safe_title}_{hh:02}-{mm:02}-{ss:02}");

    let primary = dir.join(format!("{stem}.png"));
    if !primary.exists() {
        return primary;
    }
    for suffix in 2u32..=9999 {
        let candidate = dir.join(format!("{stem}_{suffix}.png"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}_{}.png", uuid::Uuid::new_v4()))
}

/// Builds a sanitized, collision-safe screenshot destination path in
/// `Pictures/AetherPlayer/<SanitizedTitle>_<HH-MM-SS>.png` (falling back to
/// `app_data_dir()/screenshots/` when `Pictures` is unavailable), preserving Turkish UTF-8
/// characters and guarding collisions with `_2`, `_3`, ... suffixes.
pub fn build_screenshot_path(title: &str, time_pos: f64) -> PathBuf {
    let fallback_dir = || {
        #[cfg(has_core)]
        {
            crate::core::config::app_data_dir().join("screenshots")
        }
        #[cfg(not(has_core))]
        {
            std::env::temp_dir().join("aether-gpui").join("screenshots")
        }
    };

    let dir = if let Some(pics) = dirs::picture_dir() {
        let candidate = pics.join("AetherPlayer");
        if std::fs::create_dir_all(&candidate).is_ok() {
            candidate
        } else {
            let fb = fallback_dir();
            let _ = std::fs::create_dir_all(&fb);
            fb
        }
    } else {
        let fb = fallback_dir();
        let _ = std::fs::create_dir_all(&fb);
        fb
    };

    build_screenshot_path_in_dir(&dir, title, time_pos)
}

/// Candidate stream entry for automatic playback failover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailoverCandidate {
    pub url: String,
    pub title: Option<String>,
    pub label: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

impl FailoverCandidate {
    pub fn new(url: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            title: None,
            label: label.into(),
            headers: BTreeMap::new(),
        }
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn with_headers(mut self, headers: BTreeMap<String, String>) -> Self {
        self.headers = headers;
        self
    }
}

/// Live automatic failover progress status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailoverStatus {
    pub active: bool,
    pub current_index: usize,
    pub total_candidates: usize,
    pub current_label: Option<String>,
    pub switching: bool,
    pub exhausted: bool,
    pub last_reason: Option<String>,
}

/// Discrete lifecycle events emitted by [`MpvController::subscribe_events`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum MpvPlaybackEvent {
    StartFile {
        url: Option<String>,
    },
    FileLoaded {
        url: Option<String>,
        duration: f64,
        width: i64,
        height: i64,
    },
    PlaybackError {
        url: Option<String>,
        reason: String,
    },
    EndOfFile {
        url: Option<String>,
    },
    StallDetected {
        url: Option<String>,
        elapsed_secs: u64,
    },
    FailoverSwitching {
        from_index: usize,
        to_index: usize,
        label: String,
        url: String,
        reason: String,
    },
    FailoverExhausted {
        last_error: String,
    },
    TracksUpdated(Vec<MpvTrack>),
    WindowClosed,
}

/// On-demand live streaming, audio, and color telemetry snapshot queried from `libmpv`
/// exclusively while Stats for Nerds (`Ctrl+Shift+I`) or the X-Ray Stream Info tab is open
/// (0% idle polling cost).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LivePlaybackTelemetry {
    pub demuxer_cache_duration: f64,
    pub cache_speed_bps: f64,
    pub display_fps: f64,
    pub audio_channels: u32,
    pub audio_samplerate: u32,
    pub video_primaries: String,
    pub video_gamma: String,
    pub video_bitrate_bps: f64,
}

/// Default bare `libmpv` User-Agent restored whenever a stream does not specify one
/// (prevents addon custom User-Agents from leaking into subsequent IMDb CloudFront streams).
pub const DEFAULT_MPV_USER_AGENT: &str = "libmpv";

/// Extracts normalized `(user_agent, referrer, http_header_fields)` for a stream.
///
/// Whenever `headers` omits `User-Agent` (or supplies a blank value), `user_agent` explicitly
/// resolves to [`DEFAULT_MPV_USER_AGENT`] (`"libmpv"`) so prior streams never leak custom UAs.
pub fn extract_stream_http_headers(
    headers: Option<&BTreeMap<String, String>>,
) -> (String, String, String) {
    let mut custom_ua: Option<&str> = None;
    let mut custom_referrer: Option<&str> = None;
    let mut field_pairs = Vec::new();
    if let Some(hdrs) = headers {
        for (k, v) in hdrs {
            if k.eq_ignore_ascii_case("user-agent") {
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    custom_ua = Some(trimmed);
                }
            } else if k.eq_ignore_ascii_case("referer") || k.eq_ignore_ascii_case("referrer") {
                custom_referrer = Some(v.as_str());
            } else {
                field_pairs.push(format!("{k}: {v}"));
            }
        }
    }
    (
        custom_ua.unwrap_or(DEFAULT_MPV_USER_AGENT).to_string(),
        custom_referrer.unwrap_or("").to_string(),
        field_pairs.join(","),
    )
}

pub(crate) fn apply_stream_http_headers(
    raw: &RawMpv,
    headers: Option<&BTreeMap<String, String>>,
) {
    let (user_agent, referrer, field_pairs) = extract_stream_http_headers(headers);
    let _ = raw.set_property_string("user-agent", &user_agent);
    let _ = raw.set_property_string("referrer", &referrer);
    let _ = raw.set_property_string("http-header-fields", &field_pairs);
}

/// Thread-safe playback snapshot emitted by [`MpvController`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MpvState {
    pub initialized: bool,
    pub window_open: bool,
    pub playing: bool,
    pub first_frame_ready: bool,
    pub paused: bool,
    pub buffering: bool,
    pub idle: bool,
    pub eof_reached: bool,
    pub time_pos: f64,
    pub duration: f64,
    pub cache_buffering_state: i64,
    pub volume: f64,
    pub muted: bool,
    pub night_mode_audio: bool,
    pub audio_delay: f64,
    pub speed: f64,
    pub panscan: f64,
    #[serde(default = "default_video_aspect_override")]
    pub video_aspect_override: String,
    pub sub_delay: f64,
    pub sub_scale: f64,
    pub sub_pos: i64,
    pub sub_visibility: bool,
    pub active_sid: Option<i64>,
    pub secondary_sid: Option<i64>,
    pub active_aid: Option<i64>,
    pub tracks: Vec<MpvTrack>,
    pub chapters: Vec<MpvChapter>,
    pub current_chapter: Option<usize>,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: i64,
    pub height: i64,
    pub media_title: Option<String>,
    pub active_url: Option<String>,
    pub shader_profile: ShaderProfile,
    pub sub_style: SubStylePreset,
    /// Real-time video source/container frame rate (`container-fps`, fallback `estimated-vf-fps`).
    pub video_fps: f64,
    /// Real-time active render/filter frame rate (`estimated-vf-fps`).
    pub render_fps: f64,
    /// Cumulative dropped frames (`frame-drop-count` + `decoder-frame-drop-count`).
    pub dropped_frames: i64,
    /// Active hardware decoder reported by libmpv (`hwdec-current`, e.g. `"d3d11va"` or `"no"`).
    pub hwdec_active: String,
    /// Active video output backend reported by libmpv (`current-vo`, e.g. `"gpu-next"`, `"gpu"`, `"libmpv"`).
    pub vo_backend: String,
    /// Active GLSL user shader filenames currently loaded in libmpv (`glsl-shaders`).
    pub active_shader_names: Vec<String>,
    /// True when rendering directly via D3D11 behind-GPUI `VideoHost` (zero CPU upload).
    pub gpu_direct_surface: bool,
    pub failover: FailoverStatus,
    pub error: Option<String>,
    pub dll_path: Option<String>,
    pub api_version: Option<String>,
    pub revision: u64,
}

impl Default for MpvState {
    fn default() -> Self {
        Self {
            initialized: false,
            window_open: false,
            playing: false,
            first_frame_ready: false,
            paused: false,
            buffering: false,
            idle: true,
            eof_reached: false,
            time_pos: 0.0,
            duration: 0.0,
            cache_buffering_state: 0,
            volume: 100.0,
            muted: false,
            night_mode_audio: false,
            audio_delay: 0.0,
            speed: 1.0,
            panscan: 0.0,
            video_aspect_override: default_video_aspect_override(),
            sub_delay: 0.0,
            sub_scale: 1.0,
            sub_pos: 95,
            sub_visibility: true,
            active_sid: None,
            secondary_sid: None,
            active_aid: None,
            tracks: Vec::new(),
            chapters: Vec::new(),
            current_chapter: None,
            video_codec: None,
            audio_codec: None,
            width: 0,
            height: 0,
            media_title: None,
            active_url: None,
            shader_profile: ShaderProfile::Off,
            sub_style: SubStylePreset::Netflix,
            video_fps: 0.0,
            render_fps: 0.0,
            dropped_frames: 0,
            hwdec_active: String::new(),
            vo_backend: String::new(),
            active_shader_names: Vec::new(),
            gpu_direct_surface: false,
            failover: FailoverStatus::default(),
            error: None,
            dll_path: None,
            api_version: None,
            revision: 0,
        }
    }
}

impl MpvState {
    /// Returns playback progress ratio in `0.0..=1.0`.
    pub fn progress_ratio(&self) -> f64 {
        if self.duration > 0.0 && self.time_pos.is_finite() {
            (self.time_pos / self.duration).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Returns only subtitle tracks (`track_type == "sub"`).
    pub fn subtitle_tracks(&self) -> Vec<&MpvTrack> {
        self.tracks
            .iter()
            .filter(|t| t.track_type == "sub")
            .collect()
    }

    /// Returns only audio tracks (`track_type == "audio"`).
    pub fn audio_tracks(&self) -> Vec<&MpvTrack> {
        self.tracks
            .iter()
            .filter(|t| t.track_type == "audio")
            .collect()
    }

    fn recompute_playing(&mut self) {
        self.playing =
            self.window_open && !self.idle && !self.paused && !self.eof_reached && self.active_url.is_some();
    }
}

/// Initialization options for spawning a native `libmpv` context.
#[derive(Debug, Clone)]
pub struct MpvInitConfig {
    pub headless: bool,
    pub window_title: String,
    pub hwdec: String,
    pub vo: String,
    pub autofit: String,
    pub enable_osc: bool,
}

impl Default for MpvInitConfig {
    fn default() -> Self {
        Self::cinema()
    }
}

impl MpvInitConfig {
    /// Hardware-accelerated GPU cinema playback (`vo=gpu-next`, `gpu-api=d3d11`,
    /// `hwdec=d3d11va,auto-safe`) composited seamlessly behind GPUI's transparent
    /// DirectComposition window, with automatic `vo=gpu` and `vo=libmpv` SW fallback
    /// when no host window is attached or on headless/virtual displays.
    pub fn cinema() -> Self {
        Self {
            headless: false,
            window_title: "AetherPlayer Cinema".to_string(),
            hwdec: "d3d11va,auto-safe".to_string(),
            vo: "gpu-next".to_string(),
            autofit: String::new(),
            enable_osc: false,
        }
    }

    /// Explicit embedded software BGRA fallback (`vo=libmpv`, `hwdec=auto-copy`).
    pub fn software_embedded() -> Self {
        Self {
            headless: false,
            window_title: "AetherPlayer Cinema SW".to_string(),
            hwdec: "auto-copy".to_string(),
            vo: "libmpv".to_string(),
            autofit: String::new(),
            enable_osc: false,
        }
    }

    /// Silent zero-window configuration (`vo=null`, `ao=null`) for automated unit/CI tests.
    pub fn headless() -> Self {
        Self {
            headless: true,
            window_title: "AetherPlayer Headless".to_string(),
            hwdec: "no".to_string(),
            vo: "null".to_string(),
            autofit: String::new(),
            enable_osc: false,
        }
    }
}

// ============================================================================
// libmpv-2.dll & Shader Auto-Discovery
// ============================================================================

/// Returns ordered candidate paths inspected for `libmpv-2.dll`.
///
/// Discovery priority:
/// 1. `AETHER_LIBMPV_PATH` environment override (if set)
/// 2. App executable directory (`<exe_dir>/libmpv-2.dll`, `<exe_dir>/mpv-2.dll`)
/// 3. `%LOCALAPPDATA%\Programs\stremio-enhanced\libmpv-2.dll`
/// 4. `%LOCALAPPDATA%\Programs\Stremio\libmpv-2.dll`
/// 5. Common standalone mpv locations (`%LOCALAPPDATA%\mpv\libmpv-2.dll`, `C:\Program Files\mpv\libmpv-2.dll`)
/// 6. Every directory listed in `PATH`
/// 7. Managed AetherPlayer runtime (`%APPDATA%\aether-gpui\runtime\libmpv-2.dll`)
pub fn libmpv_search_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    if let Ok(explicit) = std::env::var("AETHER_LIBMPV_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            candidates.push(PathBuf::from(trimmed));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("libmpv-2.dll"));
            candidates.push(dir.join("mpv-2.dll"));
        }
    }

    if let Some(local_app_data) = dirs::data_local_dir().or_else(|| {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    }) {
        candidates.push(
            local_app_data
                .join("Programs")
                .join("stremio-enhanced")
                .join("libmpv-2.dll"),
        );
        candidates.push(
            local_app_data
                .join("Programs")
                .join("Stremio")
                .join("libmpv-2.dll"),
        );
        candidates.push(local_app_data.join("mpv").join("libmpv-2.dll"));
    }

    candidates.push(PathBuf::from(r"C:\Program Files\mpv\libmpv-2.dll"));

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() {
                candidates.push(dir.join("libmpv-2.dll"));
                candidates.push(dir.join("mpv-2.dll"));
            }
        }
    }

    if let Some(roaming) =
        dirs::config_dir().or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
    {
        candidates.push(
            roaming
                .join("aether-gpui")
                .join("runtime")
                .join("libmpv-2.dll"),
        );
    }

    candidates
}

/// Discovers the first existing `libmpv-2.dll` file on this machine.
pub fn discover_libmpv_path() -> Option<PathBuf> {
    libmpv_search_candidates()
        .into_iter()
        .find(|p| p.is_file())
}

// ============================================================================
// Dynamic Symbol Binding (`MpvLib`)
// ============================================================================

/// Dynamically bound `libmpv-2.dll` function table.
///
/// The backing `libloading::Library` is owned inside this struct and kept alive
/// via `Arc<MpvLib>` for as long as any handle exists, guaranteeing valid function
/// pointers for the lifetime of the player.
pub struct MpvLib {
    _library: Library,
    pub path: PathBuf,
    pub mpv_client_api_version: unsafe extern "C" fn() -> c_ulong,
    pub mpv_error_string: unsafe extern "C" fn(error: c_int) -> *const c_char,
    pub mpv_event_name: unsafe extern "C" fn(event: c_int) -> *const c_char,
    pub mpv_free: unsafe extern "C" fn(data: *mut c_void),
    pub mpv_create: unsafe extern "C" fn() -> *mut MpvHandle,
    pub mpv_initialize: unsafe extern "C" fn(ctx: *mut MpvHandle) -> c_int,
    pub mpv_terminate_destroy: unsafe extern "C" fn(ctx: *mut MpvHandle),
    pub mpv_set_option_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int,
    pub mpv_command:
        unsafe extern "C" fn(ctx: *mut MpvHandle, args: *const *const c_char) -> c_int,
    pub mpv_command_async: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        args: *const *const c_char,
    ) -> c_int,
    pub mpv_set_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_set_property_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char, data: *const c_char) -> c_int,
    pub mpv_get_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        name: *const c_char,
        format: c_int,
        data: *mut c_void,
    ) -> c_int,
    pub mpv_get_property_string:
        unsafe extern "C" fn(ctx: *mut MpvHandle, name: *const c_char) -> *mut c_char,
    pub mpv_observe_property: unsafe extern "C" fn(
        ctx: *mut MpvHandle,
        reply_userdata: u64,
        name: *const c_char,
        format: c_int,
    ) -> c_int,
    pub mpv_wait_event: unsafe extern "C" fn(ctx: *mut MpvHandle, timeout: f64) -> *mut MpvEvent,
    pub mpv_wakeup: unsafe extern "C" fn(ctx: *mut MpvHandle),
    pub mpv_request_log_messages:
        unsafe extern "C" fn(ctx: *mut MpvHandle, min_level: *const c_char) -> c_int,
    // mpv/render.h embedded video render context API
    pub mpv_render_context_create: unsafe extern "C" fn(
        res: *mut *mut MpvRenderContext,
        mpv: *mut MpvHandle,
        params: *const MpvRenderParam,
    ) -> c_int,
    pub mpv_render_context_set_update_callback: unsafe extern "C" fn(
        ctx: *mut MpvRenderContext,
        callback: Option<MpvRenderUpdateFn>,
        callback_ctx: *mut c_void,
    ),
    pub mpv_render_context_update: unsafe extern "C" fn(ctx: *mut MpvRenderContext) -> u64,
    pub mpv_render_context_render:
        unsafe extern "C" fn(ctx: *mut MpvRenderContext, params: *const MpvRenderParam) -> c_int,
    pub mpv_render_context_report_swap: unsafe extern "C" fn(ctx: *mut MpvRenderContext),
    pub mpv_render_context_free: unsafe extern "C" fn(ctx: *mut MpvRenderContext),
}

// Function pointers + Library handle are thread-safe to share across threads.
unsafe impl Send for MpvLib {}
unsafe impl Sync for MpvLib {}

impl MpvLib {
    /// Loads `libmpv-2.dll` using auto-discovery and caches the loaded DLL process-wide
    /// so repeated player starts/tests never race on `FreeLibrary`/`LoadLibraryW`.
    pub fn load_default() -> Result<Arc<Self>> {
        static CACHED: OnceLock<Mutex<Option<Arc<MpvLib>>>> = OnceLock::new();
        let slot = CACHED.get_or_init(|| Mutex::new(None));
        let mut guard = slot.lock();
        if let Some(lib) = guard.as_ref() {
            return Ok(Arc::clone(lib));
        }

        let loaded = if let Some(found) = discover_libmpv_path() {
            Arc::new(Self::load_from_path(&found)?)
        } else {
            // Final fallback: ask OS loader to resolve from default DLL search path
            Arc::new(Self::load_from_path(Path::new("libmpv-2.dll")).with_context(|| {
                "libmpv-2.dll not found in app dir, stremio-enhanced, Stremio, PATH, or managed runtime"
            })?)
        };

        *guard = Some(Arc::clone(&loaded));
        Ok(loaded)
    }

    /// Loads `libmpv-2.dll` from an explicit path and resolves all required C ABI symbols.
    pub fn load_from_path(path: &Path) -> Result<Self> {
        unsafe {
            let library = Library::new(path)
                .with_context(|| format!("failed to dynamically load {}", path.display()))?;

            macro_rules! load_sym {
                ($name:literal, $ty:ty) => {{
                    let sym: libloading::Symbol<'_, $ty> = library
                        .get($name)
                        .with_context(|| {
                            format!(
                                "missing symbol {} in {}",
                                String::from_utf8_lossy($name).trim_end_matches('\0'),
                                path.display()
                            )
                        })?;
                    *sym
                }};
            }

            let mpv_client_api_version =
                load_sym!(b"mpv_client_api_version\0", unsafe extern "C" fn() -> c_ulong);
            let mpv_error_string = load_sym!(
                b"mpv_error_string\0",
                unsafe extern "C" fn(c_int) -> *const c_char
            );
            let mpv_event_name = load_sym!(
                b"mpv_event_name\0",
                unsafe extern "C" fn(c_int) -> *const c_char
            );
            let mpv_free = load_sym!(b"mpv_free\0", unsafe extern "C" fn(*mut c_void));
            let mpv_create = load_sym!(b"mpv_create\0", unsafe extern "C" fn() -> *mut MpvHandle);
            let mpv_initialize =
                load_sym!(b"mpv_initialize\0", unsafe extern "C" fn(*mut MpvHandle) -> c_int);
            let mpv_terminate_destroy = load_sym!(
                b"mpv_terminate_destroy\0",
                unsafe extern "C" fn(*mut MpvHandle)
            );
            let mpv_set_option_string = load_sym!(
                b"mpv_set_option_string\0",
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            );
            let mpv_command = load_sym!(
                b"mpv_command\0",
                unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int
            );
            let mpv_command_async = load_sym!(
                b"mpv_command_async\0",
                unsafe extern "C" fn(*mut MpvHandle, u64, *const *const c_char) -> c_int
            );
            let mpv_set_property = load_sym!(
                b"mpv_set_property\0",
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            );
            let mpv_set_property_string = load_sym!(
                b"mpv_set_property_string\0",
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int
            );
            let mpv_get_property = load_sym!(
                b"mpv_get_property\0",
                unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int
            );
            let mpv_get_property_string = load_sym!(
                b"mpv_get_property_string\0",
                unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> *mut c_char
            );
            let mpv_observe_property = load_sym!(
                b"mpv_observe_property\0",
                unsafe extern "C" fn(*mut MpvHandle, u64, *const c_char, c_int) -> c_int
            );
            let mpv_wait_event = load_sym!(
                b"mpv_wait_event\0",
                unsafe extern "C" fn(*mut MpvHandle, f64) -> *mut MpvEvent
            );
            let mpv_wakeup = load_sym!(b"mpv_wakeup\0", unsafe extern "C" fn(*mut MpvHandle));
            let mpv_request_log_messages = load_sym!(
                b"mpv_request_log_messages\0",
                unsafe extern "C" fn(*mut MpvHandle, *const c_char) -> c_int
            );
            let mpv_render_context_create = load_sym!(
                b"mpv_render_context_create\0",
                unsafe extern "C" fn(
                    *mut *mut MpvRenderContext,
                    *mut MpvHandle,
                    *const MpvRenderParam,
                ) -> c_int
            );
            let mpv_render_context_set_update_callback = load_sym!(
                b"mpv_render_context_set_update_callback\0",
                unsafe extern "C" fn(*mut MpvRenderContext, Option<MpvRenderUpdateFn>, *mut c_void)
            );
            let mpv_render_context_update = load_sym!(
                b"mpv_render_context_update\0",
                unsafe extern "C" fn(*mut MpvRenderContext) -> u64
            );
            let mpv_render_context_render = load_sym!(
                b"mpv_render_context_render\0",
                unsafe extern "C" fn(*mut MpvRenderContext, *const MpvRenderParam) -> c_int
            );
            let mpv_render_context_report_swap = load_sym!(
                b"mpv_render_context_report_swap\0",
                unsafe extern "C" fn(*mut MpvRenderContext)
            );
            let mpv_render_context_free = load_sym!(
                b"mpv_render_context_free\0",
                unsafe extern "C" fn(*mut MpvRenderContext)
            );

            Ok(Self {
                _library: library,
                path: path.to_path_buf(),
                mpv_client_api_version,
                mpv_error_string,
                mpv_event_name,
                mpv_free,
                mpv_create,
                mpv_initialize,
                mpv_terminate_destroy,
                mpv_set_option_string,
                mpv_command,
                mpv_command_async,
                mpv_set_property,
                mpv_set_property_string,
                mpv_get_property,
                mpv_get_property_string,
                mpv_observe_property,
                mpv_wait_event,
                mpv_wakeup,
                mpv_request_log_messages,
                mpv_render_context_create,
                mpv_render_context_set_update_callback,
                mpv_render_context_update,
                mpv_render_context_render,
                mpv_render_context_report_swap,
                mpv_render_context_free,
            })
        }
    }

    /// Returns `(major, minor)` from `mpv_client_api_version()`.
    pub fn api_version(&self) -> (u32, u32) {
        let raw = unsafe { (self.mpv_client_api_version)() } as u32;
        (raw >> 16, raw & 0xFFFF)
    }

    pub fn api_version_string(&self) -> String {
        let (maj, min) = self.api_version();
        format!("{maj}.{min}")
    }

    pub fn error_string(&self, code: c_int) -> String {
        unsafe {
            let ptr = (self.mpv_error_string)(code);
            if ptr.is_null() {
                format!("mpv error {code}")
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    pub fn event_name(&self, event_id: c_int) -> String {
        unsafe {
            let ptr = (self.mpv_event_name)(event_id);
            if ptr.is_null() {
                format!("event({event_id})")
            } else {
                CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }

    fn check_status(&self, code: c_int, context: &str) -> Result<()> {
        if code >= MPV_ERROR_SUCCESS {
            Ok(())
        } else {
            Err(anyhow!("{context}: {} ({code})", self.error_string(code)))
        }
    }
}

// ============================================================================
// Safe Low-Level RAII Handle (`RawMpv`)
// ============================================================================

/// Safe RAII wrapper around a live `mpv_handle*`.
///
/// Calls `mpv_terminate_destroy` automatically on `Drop`.
pub struct RawMpv {
    lib: Arc<MpvLib>,
    handle: *mut MpvHandle,
}

// Per libmpv API docs, `mpv_handle` is thread-safe for concurrent commands and
// property access; only one dedicated event loop thread calls `wait_event`.
unsafe impl Send for RawMpv {}
unsafe impl Sync for RawMpv {}

impl RawMpv {
    /// Creates an uninitialized `mpv_handle` (ready for `set_option_string` calls
    /// before [`Self::initialize`]).
    pub fn create(lib: Arc<MpvLib>) -> Result<Self> {
        let handle = unsafe { (lib.mpv_create)() };
        if handle.is_null() {
            bail!("mpv_create returned null handle");
        }
        Ok(Self { lib, handle })
    }

    pub fn lib(&self) -> &Arc<MpvLib> {
        &self.lib
    }

    pub(crate) fn raw_handle(&self) -> *mut MpvHandle {
        self.handle
    }

    pub fn set_option_string(&self, name: &str, value: &str) -> Result<()> {
        let c_name = to_cstring(name, "option name")?;
        let c_val = to_cstring(value, "option value")?;
        let rc = unsafe { (self.lib.mpv_set_option_string)(self.handle, c_name.as_ptr(), c_val.as_ptr()) };
        self.lib
            .check_status(rc, &format!("mpv_set_option_string({name})"))
    }

    pub fn initialize(&self) -> Result<()> {
        let rc = unsafe { (self.lib.mpv_initialize)(self.handle) };
        self.lib.check_status(rc, "mpv_initialize")
    }

    pub fn command(&self, args: &[&str]) -> Result<()> {
        let c_args = build_c_arg_vec(args)?;
        let ptrs = build_c_ptr_vec(&c_args);
        let rc = unsafe { (self.lib.mpv_command)(self.handle, ptrs.as_ptr()) };
        self.lib
            .check_status(rc, &format!("mpv_command({:?})", args.first()))
    }

    pub fn command_async(&self, reply_userdata: u64, args: &[&str]) -> Result<()> {
        let c_args = build_c_arg_vec(args)?;
        let ptrs = build_c_ptr_vec(&c_args);
        let rc = unsafe { (self.lib.mpv_command_async)(self.handle, reply_userdata, ptrs.as_ptr()) };
        self.lib
            .check_status(rc, &format!("mpv_command_async({:?})", args.first()))
    }

    pub fn set_property_string(&self, name: &str, value: &str) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let c_val = to_cstring(value, "property value")?;
        let rc = unsafe {
            (self.lib.mpv_set_property_string)(self.handle, c_name.as_ptr(), c_val.as_ptr())
        };
        self.lib
            .check_status(rc, &format!("mpv_set_property_string({name})"))
    }

    pub fn set_property_flag(&self, name: &str, value: bool) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let mut raw: c_int = if value { 1 } else { 0 };
        let rc = unsafe {
            (self.lib.mpv_set_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut raw as *mut c_int as *mut c_void,
            )
        };
        self.lib
            .check_status(rc, &format!("mpv_set_property_flag({name})"))
    }

    pub fn set_property_i64(&self, name: &str, value: i64) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let mut raw = value;
        let rc = unsafe {
            (self.lib.mpv_set_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_INT64,
                &mut raw as *mut i64 as *mut c_void,
            )
        };
        self.lib
            .check_status(rc, &format!("mpv_set_property_i64({name})"))
    }

    pub fn set_property_f64(&self, name: &str, value: f64) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let mut raw = value;
        let rc = unsafe {
            (self.lib.mpv_set_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut raw as *mut f64 as *mut c_void,
            )
        };
        self.lib
            .check_status(rc, &format!("mpv_set_property_f64({name})"))
    }

    pub fn get_property_string(&self, name: &str) -> Result<Option<String>> {
        let c_name = to_cstring(name, "property name")?;
        let ptr = unsafe { (self.lib.mpv_get_property_string)(self.handle, c_name.as_ptr()) };
        if ptr.is_null() {
            return Ok(None);
        }
        let s = unsafe { CStr::from_ptr(ptr).to_string_lossy().into_owned() };
        unsafe { (self.lib.mpv_free)(ptr as *mut c_void) };
        Ok(Some(s))
    }

    pub fn get_property_flag(&self, name: &str) -> Result<bool> {
        let c_name = to_cstring(name, "property name")?;
        let mut raw: c_int = 0;
        let rc = unsafe {
            (self.lib.mpv_get_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut raw as *mut c_int as *mut c_void,
            )
        };
        self.lib
            .check_status(rc, &format!("mpv_get_property_flag({name})"))?;
        Ok(raw != 0)
    }

    pub fn get_property_i64(&self, name: &str) -> Result<i64> {
        let c_name = to_cstring(name, "property name")?;
        let mut raw: i64 = 0;
        let rc = unsafe {
            (self.lib.mpv_get_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_INT64,
                &mut raw as *mut i64 as *mut c_void,
            )
        };
        self.lib
            .check_status(rc, &format!("mpv_get_property_i64({name})"))?;
        Ok(raw)
    }

    pub fn get_property_f64(&self, name: &str) -> Result<f64> {
        let c_name = to_cstring(name, "property name")?;
        let mut raw: f64 = 0.0;
        let rc = unsafe {
            (self.lib.mpv_get_property)(
                self.handle,
                c_name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut raw as *mut f64 as *mut c_void,
            )
        };
        self.lib
            .check_status(rc, &format!("mpv_get_property_f64({name})"))?;
        Ok(raw)
    }

    pub fn observe_property(&self, reply_userdata: u64, name: &str, format: c_int) -> Result<()> {
        let c_name = to_cstring(name, "property name")?;
        let rc = unsafe {
            (self.lib.mpv_observe_property)(self.handle, reply_userdata, c_name.as_ptr(), format)
        };
        self.lib
            .check_status(rc, &format!("mpv_observe_property({name})"))
    }

    /// Blocks up to `timeout_secs` waiting for the next `mpv_event`.
    /// Must only be invoked by the single owning event loop thread.
    pub fn wait_event_raw(&self, timeout_secs: f64) -> *mut MpvEvent {
        unsafe { (self.lib.mpv_wait_event)(self.handle, timeout_secs) }
    }

    /// Interrupts a blocked `wait_event_raw` call on the event thread.
    pub fn wakeup(&self) {
        unsafe { (self.lib.mpv_wakeup)(self.handle) };
    }

    /// Subscribes to libmpv diagnostic log messages at or above `min_level`
    /// (e.g. `"warn"`, `"info"`, `"v"`, or `"no"`).
    pub fn request_log_messages(&self, min_level: &str) -> Result<()> {
        let c_level = to_cstring(min_level, "log level")?;
        let rc = unsafe { (self.lib.mpv_request_log_messages)(self.handle, c_level.as_ptr()) };
        self.lib
            .check_status(rc, &format!("mpv_request_log_messages({min_level})"))
    }

    /// Reads the complete `track-list` array via `track-list/count` and indexed properties.
    pub fn read_tracks(&self) -> Vec<MpvTrack> {
        let count = self.get_property_i64("track-list/count").unwrap_or(0).max(0);
        let mut tracks = Vec::with_capacity(count as usize);

        for i in 0..count {
            let prefix = format!("track-list/{i}");
            let Ok(id) = self.get_property_i64(&format!("{prefix}/id")) else {
                continue;
            };
            let track_type = self
                .get_property_string(&format!("{prefix}/type"))
                .ok()
                .flatten()
                .unwrap_or_default();
            if track_type.is_empty() {
                continue;
            }
            let title = self
                .get_property_string(&format!("{prefix}/title"))
                .ok()
                .flatten()
                .filter(|s| !s.is_empty());
            let lang = self
                .get_property_string(&format!("{prefix}/lang"))
                .ok()
                .flatten()
                .filter(|s| !s.is_empty());
            let codec = self
                .get_property_string(&format!("{prefix}/codec"))
                .ok()
                .flatten()
                .filter(|s| !s.is_empty());
            let selected = self
                .get_property_flag(&format!("{prefix}/selected"))
                .unwrap_or(false);
            let external = self
                .get_property_flag(&format!("{prefix}/external"))
                .unwrap_or(false);
            let external_filename = self
                .get_property_string(&format!("{prefix}/external-filename"))
                .ok()
                .flatten()
                .filter(|s| !s.is_empty());
            let default_track = self
                .get_property_flag(&format!("{prefix}/default"))
                .unwrap_or(false);
            let forced = self
                .get_property_flag(&format!("{prefix}/forced"))
                .unwrap_or(false);
            let ff_index = self
                .get_property_i64(&format!("{prefix}/ff-index"))
                .ok();

            tracks.push(MpvTrack {
                id,
                track_type,
                title,
                lang,
                codec,
                selected,
                external,
                external_filename,
                default_track,
                forced,
                ff_index,
            });
        }

        tracks
    }

    /// Reads the complete `chapter-list` array via `chapter-list/count` and indexed properties.
    pub fn read_chapters(&self) -> Vec<MpvChapter> {
        let count = self.get_property_i64("chapter-list/count").unwrap_or(0).max(0);
        let mut chapters = Vec::with_capacity(count as usize);

        for i in 0..count {
            let prefix = format!("chapter-list/{i}");
            let Ok(time) = self.get_property_f64(&format!("{prefix}/time")) else {
                continue;
            };
            let title = self
                .get_property_string(&format!("{prefix}/title"))
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("Bölüm {}", i + 1));

            chapters.push(MpvChapter {
                title,
                time: if time.is_finite() { time.max(0.0) } else { 0.0 },
            });
        }

        chapters
    }
}

impl Drop for RawMpv {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                (self.lib.mpv_terminate_destroy)(self.handle);
            }
            self.handle = std::ptr::null_mut();
        }
    }
}

fn to_cstring(s: &str, label: &str) -> Result<CString> {
    CString::new(s).with_context(|| format!("{label} contains interior NUL byte"))
}

fn build_c_arg_vec(args: &[&str]) -> Result<Vec<CString>> {
    args.iter()
        .map(|arg| to_cstring(arg, "mpv command argument"))
        .collect()
}

fn build_c_ptr_vec(c_args: &[CString]) -> Vec<*const c_char> {
    let mut ptrs = Vec::with_capacity(c_args.len() + 1);
    for arg in c_args {
        ptrs.push(arg.as_ptr());
    }
    ptrs.push(std::ptr::null());
    ptrs
}

// ============================================================================
// High-Level Thread-Safe `MpvController`
// ============================================================================

struct ActiveSession {
    id: u64,
    raw: Arc<RawMpv>,
    render_engine: Option<MpvRenderEngine>,
    gpu_direct: bool,
    stop_flag: Arc<AtomicBool>,
    event_thread: Option<JoinHandle<()>>,
}

struct TelemetryThrottle {
    last_time_pos_sent: f64,
    last_time_pos_at: Instant,
    last_fps_sent: f64,
    last_fps_at: Instant,
    vo_dropped: i64,
    decoder_dropped: i64,
    file_loaded_seen: bool,
    core_idle: bool,
    paused_for_cache: bool,
}

impl Default for TelemetryThrottle {
    fn default() -> Self {
        let past = Instant::now()
            .checked_sub(Duration::from_secs(10))
            .unwrap_or_else(Instant::now);
        Self {
            last_time_pos_sent: -1.0,
            last_time_pos_at: past,
            last_fps_sent: 0.0,
            last_fps_at: past,
            vo_dropped: 0,
            decoder_dropped: 0,
            file_loaded_seen: false,
            core_idle: true,
            paused_for_cache: false,
        }
    }
}

impl TelemetryThrottle {
    fn reset_time_pos(&mut self) {
        self.last_time_pos_sent = -1.0;
    }

    fn reset_readiness(&mut self) {
        self.file_loaded_seen = false;
        self.core_idle = true;
        self.paused_for_cache = false;
    }

    fn reset_all(&mut self) {
        *self = Self::default();
    }
}

/// Pure predicate determining whether a loaded stream has reached true first-frame playback.
///
/// Returns `true` ONLY when `time_pos > 0.05` OR
/// (`file_loaded_seen && !core_idle && !paused_for_cache && width > 0 && duration > 0.0`).
pub fn evaluate_first_frame_ready(
    time_pos: f64,
    file_loaded_seen: bool,
    core_idle: bool,
    paused_for_cache: bool,
    width: i64,
    duration: f64,
) -> bool {
    (time_pos.is_finite() && time_pos > 0.05)
        || (file_loaded_seen
            && !core_idle
            && !paused_for_cache
            && width > 0
            && duration.is_finite()
            && duration > 0.0)
}

/// Maximum number of deduplicated candidates attempted by automatic failover.
pub const FAILOVER_MAX_CANDIDATES: usize = 5;
/// Per-candidate failover timeout in seconds for direct HTTP/HTTPS streams.
pub const FAILOVER_HTTP_TIMEOUT_SECS: u64 = 5;
/// Per-candidate failover timeout in seconds for local P2P Stremio server streams.
pub const FAILOVER_P2P_TIMEOUT_SECS: u64 = 9;

/// Returns `true` when `url` routes through the local Stremio P2P streaming server.
pub fn is_local_p2p_stream_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.contains("127.0.0.1:11470") || lower.contains("localhost:11470")
}

/// Computes the adaptive per-candidate failover timeout:
/// `5s` for direct HTTP streams, `9s` for local P2P torrent streams (honoring shorter caller caps).
pub fn adaptive_candidate_timeout(url: &str, requested_timeout_secs: u64) -> Duration {
    let adaptive_secs = if is_local_p2p_stream_url(url) {
        FAILOVER_P2P_TIMEOUT_SECS
    } else {
        FAILOVER_HTTP_TIMEOUT_SECS
    };
    let effective = if requested_timeout_secs == 0 {
        adaptive_secs
    } else {
        adaptive_secs.min(requested_timeout_secs.max(1))
    };
    Duration::from_secs(effective)
}

#[derive(Debug, Default)]
struct PlaylistEntryTracker {
    /// Active `playlist_entry_id` from the latest matching `MPV_EVENT_START_FILE`
    /// (`0` while awaiting `START_FILE` after a new `loadfile` or `stop`).
    active_entry_id: i64,
    /// Highest `playlist_entry_id` observed in the current mpv session.
    last_seen_entry_id: i64,
    /// URL associated with `active_entry_id` so errors always report the failing entry's URL.
    active_entry_url: Option<String>,
    /// URL requested by the most recent `play_url_internal` call.
    expected_url: Option<String>,
}

impl PlaylistEntryTracker {
    fn on_load_requested(&mut self, url: &str) {
        self.active_entry_id = 0;
        self.active_entry_url = None;
        self.expected_url = Some(url.to_string());
    }

    fn on_stop_requested(&mut self) {
        self.active_entry_id = 0;
        self.active_entry_url = None;
        self.expected_url = None;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Arms `active_entry_id` on `MPV_EVENT_START_FILE`.
    /// Returns `false` if this `START_FILE` clearly belongs to a superseded earlier load
    /// (either mpv's live playlist already advanced past `playlist_entry_id` or `path`
    /// contradicts `expected_url`).
    fn on_start_file(
        &mut self,
        playlist_entry_id: i64,
        mpv_path: Option<String>,
        current_playlist_id: Option<i64>,
    ) -> bool {
        if playlist_entry_id > self.last_seen_entry_id {
            self.last_seen_entry_id = playlist_entry_id;
        }
        if let Some(cur_id) = current_playlist_id {
            if playlist_entry_id > 0 && cur_id > playlist_entry_id {
                return false;
            }
        }
        if let (Some(expected), Some(actual)) =
            (self.expected_url.as_deref(), mpv_path.as_deref())
        {
            if !urls_roughly_match(Some(actual), expected) {
                return false;
            }
        }
        self.active_entry_id = playlist_entry_id;
        self.active_entry_url = mpv_path.or_else(|| self.expected_url.clone());
        true
    }

    /// Validates an `MPV_EVENT_END_FILE` against the active `playlist_entry_id`.
    /// Returns `None` for stale events from dying earlier candidates, preventing
    /// cross-candidate failover misattribution.
    fn accept_end_file(&mut self, playlist_entry_id: i64, reason: c_int) -> Option<Option<String>> {
        if self.active_entry_id <= 0 {
            return None;
        }
        if playlist_entry_id > 0 && playlist_entry_id != self.active_entry_id {
            return None;
        }
        let url = self.active_entry_url.clone();
        self.active_entry_id = 0;
        if reason == MPV_END_FILE_REASON_REDIRECT {
            self.expected_url = None;
        }
        Some(url)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExistingSubtitleAction {
    ReloadInPlace(i64),
    RemoveThenAdd(i64),
    AddNew,
}

fn classify_existing_subtitle_action(
    tracks: &[MpvTrack],
    existing_sid: Option<i64>,
    target_path: &str,
) -> ExistingSubtitleAction {
    let Some(sid) = existing_sid else {
        return ExistingSubtitleAction::AddNew;
    };
    let Some(existing) = tracks
        .iter()
        .find(|t| t.track_type == "sub" && t.id == sid && t.external)
    else {
        return ExistingSubtitleAction::AddNew;
    };
    let same_path = existing
        .external_filename
        .as_deref()
        .map(|f| subtitle_paths_match(f, target_path))
        .unwrap_or(false);
    if same_path {
        ExistingSubtitleAction::ReloadInPlace(sid)
    } else {
        ExistingSubtitleAction::RemoveThenAdd(sid)
    }
}

struct MpvControllerInner {
    init_config: MpvInitConfig,
    lib_override: Option<Arc<MpvLib>>,
    session: Mutex<Option<ActiveSession>>,
    video_host: Mutex<Option<VideoHost>>,
    gpu_direct_active: AtomicBool,
    shader_errors: Mutex<Vec<String>>,
    telemetry_throttle: Mutex<TelemetryThrottle>,
    playlist_tracker: Mutex<PlaylistEntryTracker>,
    frame_sink: Arc<FrameSink>,
    next_session_id: AtomicU64,
    failover_gen: AtomicU64,
    failover_skip_seq: AtomicU64,
    last_load_started: Mutex<Option<Instant>>,
    state: RwLock<MpvState>,
    state_tx: watch::Sender<MpvState>,
    event_tx: broadcast::Sender<MpvPlaybackEvent>,
}

/// High-level native `libmpv` GPU-accelerated video player controller.
///
/// Cloneable (`Arc`-backed) and thread-safe for direct use from GPUI UI views,
/// background executors, and Tokio async tasks. When attached to GPUI's window via
/// [`Self::attach_gpui_window`] / [`Self::attach_host_window`], renders via native
/// Direct3D 11 (`vo=gpu-next` -> `vo=gpu`, `gpu-api=d3d11`, `hwdec=d3d11va`) on a
/// borderless zero-taskbar behind-HUD HWND composited seamlessly under GPUI's
/// transparent DirectComposition HUD (0 B/s CPU upload, full GLSL shader support,
/// 60fps+ playback). Falls back gracefully to embedded `vo=libmpv` SW BGRA frames
/// only when no host window is attached or if GPU initialization fails.
#[derive(Clone)]
pub struct MpvController {
    inner: Arc<MpvControllerInner>,
}

impl MpvController {
    /// Creates a lazy cinema controller (`vo=gpu-next` when attached to a host window,
    /// `vo=libmpv` SW fallback otherwise). ZERO separate taskbar/titlebar MPV window ever spawns.
    pub fn new() -> Self {
        Self::with_config(MpvInitConfig::cinema())
    }

    /// Creates a controller with custom [`MpvInitConfig`] (use [`MpvInitConfig::headless`]
    /// for silent automated testing without video frame rendering).
    pub fn with_config(config: MpvInitConfig) -> Self {
        let mut initial_state = MpvState::default();
        if let Some(found) = discover_libmpv_path() {
            initial_state.dll_path = Some(found.display().to_string());
        }
        let (state_tx, _) = watch::channel(initial_state.clone());
        let (event_tx, _) = broadcast::channel(128);

        Self {
            inner: Arc::new(MpvControllerInner {
                init_config: config,
                lib_override: None,
                session: Mutex::new(None),
                video_host: Mutex::new(None),
                gpu_direct_active: AtomicBool::new(false),
                shader_errors: Mutex::new(Vec::new()),
                telemetry_throttle: Mutex::new(TelemetryThrottle::default()),
                playlist_tracker: Mutex::new(PlaylistEntryTracker::default()),
                frame_sink: Arc::new(FrameSink::new()),
                next_session_id: AtomicU64::new(1),
                failover_gen: AtomicU64::new(0),
                failover_skip_seq: AtomicU64::new(0),
                last_load_started: Mutex::new(None),
                state: RwLock::new(initial_state),
                state_tx,
                event_tx,
            }),
        }
    }

    /// Creates a controller pinned to an already-loaded [`MpvLib`].
    pub fn with_lib(lib: Arc<MpvLib>, config: MpvInitConfig) -> Self {
        let mut initial_state = MpvState::default();
        initial_state.dll_path = Some(lib.path.display().to_string());
        initial_state.api_version = Some(lib.api_version_string());
        let (state_tx, _) = watch::channel(initial_state.clone());
        let (event_tx, _) = broadcast::channel(128);

        Self {
            inner: Arc::new(MpvControllerInner {
                init_config: config,
                lib_override: Some(lib),
                session: Mutex::new(None),
                video_host: Mutex::new(None),
                gpu_direct_active: AtomicBool::new(false),
                shader_errors: Mutex::new(Vec::new()),
                telemetry_throttle: Mutex::new(TelemetryThrottle::default()),
                playlist_tracker: Mutex::new(PlaylistEntryTracker::default()),
                frame_sink: Arc::new(FrameSink::new()),
                next_session_id: AtomicU64::new(1),
                failover_gen: AtomicU64::new(0),
                failover_skip_seq: AtomicU64::new(0),
                last_load_started: Mutex::new(None),
                state: RwLock::new(initial_state),
                state_tx,
                event_tx,
            }),
        }
    }

    // ------------------------------------------------------------------------
    // Native Behind-HUD D3D11 GPU Video Host Synchronization
    // ------------------------------------------------------------------------

    /// Attaches a borderless, no-taskbar, click-through D3D11 behind-HUD video host
    /// to GPUI's native Win32 `HWND`, enabling direct `vo=gpu-next` (`gpu-api=d3d11`,
    /// `hwdec=d3d11va`) rendering and real GPU GLSL shaders with zero CPU frame upload.
    ///
    /// Safe and idempotent to call repeatedly for the same `host_hwnd`.
    pub fn attach_host_window(&self, host_hwnd: isize) -> Result<()> {
        if self.inner.init_config.headless || self.inner.init_config.vo == "libmpv" {
            return Ok(());
        }
        {
            let guard = self.inner.video_host.lock();
            if let Some(existing) = guard.as_ref() {
                if existing.host_hwnd() == host_hwnd && existing.video_hwnd() != 0 {
                    return Ok(());
                }
            }
        }

        let host = VideoHost::attach(host_hwnd)?;
        let prev_host = {
            let mut guard = self.inner.video_host.lock();
            guard.replace(host)
        };
        drop(prev_host);

        // If an idle non-GPU session was spawned before the host window attached,
        // tear it down so the next playback opens on direct GPU D3D11.
        let need_reset = self
            .inner
            .session
            .lock()
            .as_ref()
            .map(|s| !s.gpu_direct)
            .unwrap_or(false);
        if need_reset {
            self.shutdown_session();
        }

        self.inner.gpu_direct_active.store(true, Ordering::Release);
        self.mutate_state(|s| {
            s.gpu_direct_surface = true;
        });
        Ok(())
    }

    /// Discovers GPUI's `"Zed::Window"` `HWND` on the calling UI thread via
    /// `EnumThreadWindows` and attaches the behind-HUD GPU video host automatically.
    pub fn attach_gpui_window(&self) -> Result<isize> {
        let hwnd = discover_gpui_hwnd_on_current_thread()
            .ok_or_else(|| anyhow!("GPUI Zed::Window HWND not found on current thread"))?;
        self.attach_host_window(hwnd)?;
        Ok(hwnd)
    }

    /// Attaches a hidden standalone borderless GPU video host HWND (zero taskbar/titlebar
    /// icon) for headless-UI GPU shader compilation & FPS benchmarks / tests.
    pub fn attach_standalone_gpu_host(&self, width: i32, height: i32) -> Result<isize> {
        if self.inner.init_config.headless {
            bail!("cannot attach standalone GPU host to a headless MpvController");
        }
        let host = VideoHost::create_hidden_standalone(width, height)?;
        let vid = host.video_hwnd();
        let prev = self.inner.video_host.lock().replace(host);
        drop(prev);

        let need_reset = self
            .inner
            .session
            .lock()
            .as_ref()
            .map(|s| !s.gpu_direct)
            .unwrap_or(false);
        if need_reset {
            self.shutdown_session();
        }

        self.inner.gpu_direct_active.store(true, Ordering::Release);
        self.mutate_state(|s| {
            s.gpu_direct_surface = true;
        });
        Ok(vid)
    }

    /// Detaches and destroys the behind-HUD video host cleanly.
    pub fn detach_host_window(&self) {
        self.shutdown_session();
        let prev = self.inner.video_host.lock().take();
        drop(prev);
        self.inner.gpu_direct_active.store(false, Ordering::Release);
        self.mutate_state(|s| {
            s.gpu_direct_surface = false;
        });
    }

    /// Synchronizes the behind-HUD GPU video host viewport (client-relative physical
    /// pixels; pass `0, 0, 0, 0` to automatically fill the entire GPUI client rect)
    /// and visibility (`visible = true` on `Route::Player`, `false` on browse routes).
    pub fn sync_video_viewport(&self, x: i32, y: i32, w: i32, h: i32, visible: bool) {
        let viewport = if w > 0 && h > 0 {
            Some(ViewportRect {
                x,
                y,
                width: w,
                height: h,
            })
        } else {
            None
        };
        if let Some(host) = self.inner.video_host.lock().as_ref() {
            host.sync_viewport(viewport, visible);
        }
    }

    /// Shows or hides the full-stage behind-HUD GPU video host window immediately.
    pub fn set_video_host_visible(&self, visible: bool) {
        if let Some(host) = self.inner.video_host.lock().as_ref() {
            host.set_visible(visible);
        }
    }

    /// Returns `true` when rendering directly on the behind-HUD D3D11 GPU surface
    /// (GPUI should use `WindowBackgroundAppearance::Transparent` and `rgba(0x00000000)`
    /// on the player video stage); returns `false` when using SW `latest_frame()` fallback.
    pub fn is_gpu_direct_surface(&self) -> bool {
        self.inner.gpu_direct_active.load(Ordering::Acquire)
    }

    /// Returns the behind-HUD `video_hwnd` (`isize`), if a GPU host is attached.
    pub fn video_host_hwnd(&self) -> Option<isize> {
        self.inner
            .video_host
            .lock()
            .as_ref()
            .map(|h| h.video_hwnd())
            .filter(|&hwnd| hwnd != 0)
    }

    /// Returns any shader compilation / loading errors observed in libmpv logs.
    pub fn shader_compile_errors(&self) -> Vec<String> {
        self.inner.shader_errors.lock().clone()
    }

    /// Clears captured libmpv shader diagnostic errors.
    pub fn clear_shader_compile_errors(&self) {
        self.inner.shader_errors.lock().clear();
    }

    /// Captures the post-shader rendered GPU window framebuffer to an image file
    /// (`screenshot-to-file <path> window`), useful for shader pixel verification & QA.
    pub fn capture_window_screenshot(&self, path: &Path) -> Result<()> {
        let raw = self.require_session()?;
        let path_str = path.to_string_lossy().replace('\\', "/");
        raw.command(&["screenshot-to-file", &path_str, "window"])
    }

    /// Captures a clean PNG frame screenshot (`Video` or `Subtitles` mode) to `path`.
    ///
    /// - On direct D3D11 GPU surface (`vo=gpu-next` / `vo=gpu`): uses native libmpv
    ///   `screenshot-to-file <path> <video|subtitles>` (0 HUD, ~30–75ms).
    /// - On embedded `vo=libmpv` SW fallback (where `screenshot-to-file` returns `-12`):
    ///   encodes the latest BGRA [`VideoFrame`] directly to PNG via `image 0.25`.
    pub fn capture_screenshot(&self, path: &Path, mode: ScreenshotMode) -> Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create screenshot directory {}", parent.display())
                })?;
            }
        }

        if self.is_gpu_direct_surface() {
            let raw = self.require_session()?;
            let path_str = path.to_string_lossy().replace('\\', "/");
            raw.command(&["screenshot-to-file", &path_str, mode.as_mpv_arg()])?;
            return Ok(());
        }

        let frame = self
            .latest_frame()
            .ok_or_else(|| anyhow!("ekran görüntüsü için hazır video karesi yok"))?;
        let bgra = frame
            .image
            .as_bytes(0)
            .ok_or_else(|| anyhow!("video karesi piksel verisi okunamadı"))?;
        let expected_len = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or_else(|| anyhow!("video karesi boyutu taşması"))?;
        if bgra.len() < expected_len {
            bail!(
                "video karesi piksel tamponu eksik ({} < {})",
                bgra.len(),
                expected_len
            );
        }

        let mut rgb = Vec::with_capacity((frame.width as usize) * (frame.height as usize) * 3);
        for px in bgra[..expected_len].chunks_exact(4) {
            let (b, g, r, a) = (px[0], px[1], px[2], px[3]);
            if a == 255 {
                rgb.push(r);
                rgb.push(g);
                rgb.push(b);
            } else if a == 0 {
                rgb.push(0);
                rgb.push(0);
                rgb.push(0);
            } else {
                let alpha = u16::from(a);
                rgb.push(((u16::from(r) * alpha) / 255) as u8);
                rgb.push(((u16::from(g) * alpha) / 255) as u8);
                rgb.push(((u16::from(b) * alpha) / 255) as u8);
            }
        }

        let img = image::RgbImage::from_raw(frame.width, frame.height, rgb)
            .ok_or_else(|| anyhow!("RGB görüntü tamponu oluşturulamadı"))?;
        img.save_with_format(path, image::ImageFormat::Png)
            .with_context(|| format!("PNG ekran görüntüsü yazılamadı: {}", path.display()))?;
        Ok(())
    }

    /// Returns a fast snapshot of the latest [`MpvState`] (safe for 120fps GPUI `render()`).
    pub fn state(&self) -> MpvState {
        self.inner.state.read().clone()
    }

    /// Subscribes to reactive [`MpvState`] updates (`rx.changed().await`).
    pub fn subscribe(&self) -> watch::Receiver<MpvState> {
        self.inner.state_tx.subscribe()
    }

    /// Subscribes to discrete [`MpvPlaybackEvent`] lifecycle notifications.
    pub fn subscribe_events(&self) -> broadcast::Receiver<MpvPlaybackEvent> {
        self.inner.event_tx.subscribe()
    }

    /// Returns the most recently rendered embedded BGRA [`VideoFrame`], if available.
    ///
    /// UI callers MUST evict previously displayed frames via `window.drop_image(prev.image)`
    /// or `cx.drop_image(prev.image, ...)` whenever `frame.seq` advances.
    pub fn latest_frame(&self) -> Option<VideoFrame> {
        self.inner.frame_sink.latest()
    }

    /// Subscribes to monotonic frame sequence updates (`tokio::sync::watch::Receiver<u64>`).
    ///
    /// Fires at exact video cadence (24/30/60fps — ZERO busy polling) whenever a new
    /// [`VideoFrame`] is published OR cleared via [`Self::stop`] / [`Self::clear_frame`].
    pub fn subscribe_frames(&self) -> watch::Receiver<u64> {
        self.inner.frame_sink.subscribe()
    }

    /// Updates the adaptive target resolution for embedded `vo=libmpv` rendering
    /// (automatically aspect-preserved, SIMD-aligned, and capped at `1920x1080`).
    ///
    /// Safe to call at any time (before playback, on window resize, or while paused).
    pub fn set_render_size(&self, width: u32, height: u32) {
        let ((norm_w, norm_h), changed) = self.inner.frame_sink.set_target_size(width, height);
        if changed {
            if let Some(sess) = self.inner.session.lock().as_ref() {
                if let Some(engine) = sess.render_engine.as_ref() {
                    engine.set_size(norm_w, norm_h);
                }
            }
        }
    }

    /// Returns the active normalized `(width, height)` target render dimensions.
    pub fn render_size(&self) -> (u32, u32) {
        self.inner.frame_sink.target_size()
    }

    /// Clears the latest [`VideoFrame`] slot immediately and notifies frame subscribers
    /// so GPUI evicts the previous texture from `DirectXAtlas`.
    pub fn clear_frame(&self) {
        self.inner.frame_sink.clear();
        if let Some(sess) = self.inner.session.lock().as_ref() {
            if let Some(engine) = sess.render_engine.as_ref() {
                engine.notify_stream_reset();
            }
        }
    }

    /// Publishes a deterministic synthetic BGRA [`VideoFrame`] directly into the frame slot.
    pub fn publish_synthetic_frame(&self, width: u32, height: u32) -> VideoFrame {
        let preview = generate_synthetic_test_frame(width, height, 1);
        self.inner
            .frame_sink
            .publish_unconditional(preview.image, preview.width, preview.height)
    }

    /// Starts a live `libmpv` test pattern:
    /// - Direct GPU surface mode: crisp 1080p 60fps (`av://lavfi:testsrc2=size=1920x1080:rate=60:duration=600`)
    /// - SW fallback mode: 720p 30fps (`av://lavfi:testsrc2=size=1280x720:rate=30:duration=600`)
    ///
    /// Falls back cleanly to a synthetic BGRA frame only if `libmpv-2.dll` is unavailable.
    pub fn play_test_pattern(&self) -> Result<()> {
        let test_url = if self.is_gpu_direct_surface() {
            "av://lavfi:testsrc2=size=1920x1080:rate=60:duration=600"
        } else {
            "av://lavfi:testsrc2=size=1280x720:rate=30:duration=600"
        };
        match self.play_url(test_url, Some("AetherPlayer Cinema Demo")) {
            Ok(()) => Ok(()),
            Err(err) => {
                log::warn!(
                    "lavfi test pattern unavailable ({err}); publishing synthetic BGRA frame"
                );
                let (w, h) = self.render_size();
                self.publish_synthetic_frame(w, h);
                self.mutate_state(|s| {
                    s.window_open = true;
                    s.active_url = Some("aether://synthetic-test-pattern".to_string());
                    s.media_title = Some("AetherPlayer Cinema Demo".to_string());
                    s.duration = 600.0;
                    s.time_pos = 42.0;
                    s.width = w as i64;
                    s.height = h as i64;
                    s.video_codec = Some("synthetic-bgra".to_string());
                    s.buffering = false;
                    s.idle = false;
                    s.paused = false;
                    s.eof_reached = false;
                    s.first_frame_ready = true;
                    s.error = None;
                    s.recompute_playing();
                });
                Ok(())
            }
        }
    }

    /// Checks whether `libmpv-2.dll` is present on this system without creating a window.
    pub fn is_dll_available(&self) -> bool {
        self.inner.lib_override.is_some() || discover_libmpv_path().is_some()
    }

    /// Returns `true` when an active `libmpv` session is already initialized (useful for lazy pre-warming).
    pub fn is_initialized(&self) -> bool {
        self.inner.state.read().initialized
    }

    /// Ensures a live `libmpv` session and its background event thread are running.
    ///
    /// When a behind-HUD [`VideoHost`] is attached (the standard GUI path), initializes
    /// native hardware GPU rendering with automatic fallback:
    /// `vo=gpu-next (d3d11)` -> `vo=gpu (d3d11)` -> `vo=libmpv (SW BGRA fallback)`.
    pub fn ensure_session(&self) -> Result<Arc<RawMpv>> {
        let mut guard = self.inner.session.lock();
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(&existing.raw));
        }

        // Materialize bundled GLSL shaders to %APPDATA%\aether-gpui\shaders\ before mpv init
        let _ = ensure_bundled_shaders();

        let lib = match self.inner.lib_override.as_ref() {
            Some(l) => Arc::clone(l),
            None => MpvLib::load_default()?,
        };

        let host_wid = if !self.inner.init_config.headless && self.inner.init_config.vo != "libmpv"
        {
            self.inner
                .video_host
                .lock()
                .as_ref()
                .map(|h| h.video_hwnd())
                .filter(|&w| w != 0)
        } else {
            None
        };

        let mut initialized_gpu: Option<(Arc<RawMpv>, String)> = None;
        if let Some(wid) = host_wid {
            let gpu_candidates: &[(&str, &str)] = if self.inner.init_config.vo == "gpu" {
                &[("gpu", "d3d11"), ("gpu-next", "d3d11")]
            } else {
                &[("gpu-next", "d3d11"), ("gpu", "d3d11")]
            };

            for &(vo_name, gpu_api) in gpu_candidates {
                match try_init_gpu_mpv(Arc::clone(&lib), &self.inner.init_config, wid, vo_name, gpu_api) {
                    Ok(raw) => {
                        let actual_vo = raw
                            .get_property_string("current-vo")
                            .ok()
                            .flatten()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| vo_name.to_string());
                        initialized_gpu = Some((raw, actual_vo));
                        break;
                    }
                    Err(err) => {
                        log::warn!("libmpv GPU init failed for vo={vo_name} ({gpu_api}): {err}");
                    }
                }
            }
        }

        let (raw, gpu_direct, initial_vo) = if let Some((gpu_raw, vo_name)) = initialized_gpu {
            (gpu_raw, true, vo_name)
        } else {
            if host_wid.is_some() {
                log::warn!("all direct GPU VOs failed; falling back gracefully to vo=libmpv SW");
                if let Some(host) = self.inner.video_host.lock().as_ref() {
                    host.set_visible(false);
                }
            }
            let sw_raw = Arc::new(RawMpv::create(Arc::clone(&lib))?);
            configure_mpv_options(&sw_raw, &self.inner.init_config)?;
            let _ = sw_raw.request_log_messages("warn");
            sw_raw.initialize()?;
            let vo_name = if self.inner.init_config.headless {
                "null".to_string()
            } else {
                "libmpv".to_string()
            };
            (sw_raw, false, vo_name)
        };

        self.inner.gpu_direct_active.store(gpu_direct, Ordering::Release);
        self.inner.shader_errors.lock().clear();
        self.inner.telemetry_throttle.lock().reset_all();
        self.inner.playlist_tracker.lock().reset();

        // Restore persisted user preferences BEFORE registering property observers so
        // libmpv never queues stale default values (e.g. volume=100, mute=no, speed=1.0) over them.
        let snapshot = self.inner.state.read().clone();
        let _ = raw.set_property_f64("volume", snapshot.volume.clamp(0.0, 200.0));
        let _ = raw.set_property_flag("mute", snapshot.muted);
        let _ = raw.set_property_f64("audio-delay", snapshot.audio_delay.clamp(-5.0, 5.0));
        let _ = raw.set_property_f64("speed", snapshot.speed.clamp(0.5, 2.5));
        let _ = raw.set_property_f64("panscan", snapshot.panscan.clamp(0.0, 1.0));
        let _ = raw.set_property_string(
            "video-aspect-override",
            &normalize_video_aspect_override(&snapshot.video_aspect_override),
        );
        let _ = raw.set_property_f64("sub-scale", snapshot.sub_scale.clamp(0.2, 4.0));
        let _ = raw.set_property_i64("sub-pos", snapshot.sub_pos.clamp(0, 150));
        if snapshot.night_mode_audio {
            let _ = apply_night_mode_af_raw(&raw, true);
        }
        let _ = apply_sub_style_raw(&raw, snapshot.sub_style);
        let applied_shaders =
            apply_shader_profile_raw(&raw, snapshot.shader_profile, gpu_direct, &initial_vo).ok();

        let session_id = self.inner.next_session_id.fetch_add(1, Ordering::SeqCst);

        // Only create `vo=libmpv` SW render context when NOT on a direct GPU surface
        // and NOT headless. Direct GPU renders straight into D3D11 with 0 B/s CPU upload.
        let render_engine = if !self.inner.init_config.headless && !gpu_direct {
            Some(MpvRenderEngine::create(
                Arc::clone(&raw),
                Arc::clone(&self.inner.frame_sink),
                session_id,
            )?)
        } else {
            None
        };

        register_observed_properties(&raw)?;

        // Synchronous core-thread barrier + non-blocking flush of initial observe events
        // so queued startup notifications can never race against immediate caller mutations.
        let _ = raw.get_property_flag("idle-active");
        for _ in 0..256 {
            let ev = raw.wait_event_raw(0.0);
            if ev.is_null() || unsafe { (*ev).event_id } == MPV_EVENT_NONE {
                break;
            }
        }

        let stop_flag = Arc::new(AtomicBool::new(false));

        let inner_weak = Arc::downgrade(&self.inner);
        let raw_for_thread = Arc::clone(&raw);
        let stop_for_thread = Arc::clone(&stop_flag);
        let event_thread = thread::Builder::new()
            .name(format!("aether-mpv-events-{session_id}"))
            .spawn(move || {
                mpv_event_loop(inner_weak, session_id, raw_for_thread, stop_for_thread);
            })
            .context("failed to spawn libmpv event thread")?;

        *guard = Some(ActiveSession {
            id: session_id,
            raw: Arc::clone(&raw),
            render_engine,
            gpu_direct,
            stop_flag,
            event_thread: Some(event_thread),
        });
        drop(guard);

        let dll_path = lib.path.display().to_string();
        let api_version = lib.api_version_string();
        let is_headless = self.inner.init_config.headless;
        let hwdec_now = raw
            .get_property_string("hwdec-current")
            .ok()
            .flatten()
            .unwrap_or_default();
        let active_shader_names = applied_shaders
            .map(|r| {
                r.used_glsl_files
                    .iter()
                    .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        self.mutate_state(|s| {
            s.initialized = true;
            s.window_open = !is_headless;
            s.gpu_direct_surface = gpu_direct;
            s.vo_backend = initial_vo;
            s.hwdec_active = hwdec_now;
            s.active_shader_names = active_shader_names;
            s.dll_path = Some(dll_path);
            s.api_version = Some(api_version);
            s.error = None;
        });

        Ok(raw)
    }

    /// Plays a [`super::server::ResolvedStream`] (direct HTTP/Debrid, local torrent server,
    /// or local file) and forwards any custom request headers automatically.
    pub fn play_resolved(
        &self,
        resolved: &super::server::ResolvedStream,
        title: Option<&str>,
    ) -> Result<()> {
        if resolved.kind == super::server::StreamKind::ExternalUrl {
            bail!(
                "harici web bağlantısı libmpv ile doğrudan oynatılamaz: {}",
                resolved.url
            );
        }
        let fallback_title = title.or(resolved.filename.as_deref());
        self.play_url_with_headers(&resolved.url, fallback_title, &resolved.headers)
    }

    /// Plays a stream URL or local media file in the native `libmpv` cinema player.
    pub fn play_url(&self, url: &str, title: Option<&str>) -> Result<()> {
        self.cancel_failover();
        self.play_url_internal(url, title, None)
    }

    /// Plays a stream URL with custom HTTP request headers (e.g., proxy/debrid headers).
    pub fn play_url_with_headers(
        &self,
        url: &str,
        title: Option<&str>,
        headers: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.cancel_failover();
        self.play_url_internal(url, title, Some(headers))
    }

    fn play_url_internal(
        &self,
        url: &str,
        title: Option<&str>,
        headers: Option<&BTreeMap<String, String>>,
    ) -> Result<()> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            bail!("stream URL cannot be empty");
        }

        let raw = self.ensure_session()?;

        // Clear any stale frame from a previous title while the new stream connects/buffers
        self.clear_frame();

        // Apply optional per-stream HTTP headers before loadfile (always resets user-agent/referrer/headers cleanly)
        apply_stream_http_headers(&raw, headers);
        let _ = raw.set_property_string("stream-lavf-o", stream_lavf_o_for_url(trimmed));

        let display_title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("AetherPlayer Cinema");
        let _ = raw.set_property_string("force-media-title", display_title);
        let _ = raw.set_property_string("title", &format!("{display_title} — AetherPlayer"));

        // Reset pause, audio-delay, sub-delay & secondary-sid cleanly on new playback
        let _ = raw.set_property_flag("pause", false);
        let _ = raw.set_property_f64("audio-delay", 0.0);
        let _ = raw.set_property_f64("sub-delay", 0.0);
        let _ = raw.set_property_string("secondary-sid", "no");

        *self.inner.last_load_started.lock() = Some(Instant::now());
        self.inner.telemetry_throttle.lock().reset_readiness();
        self.inner.playlist_tracker.lock().on_load_requested(trimmed);

        let url_owned = trimmed.to_string();
        let title_owned = display_title.to_string();
        self.mutate_state(|s| {
            s.active_url = Some(url_owned);
            s.media_title = Some(title_owned);
            s.buffering = true;
            s.first_frame_ready = false;
            s.eof_reached = false;
            s.idle = false;
            s.paused = false;
            s.audio_delay = 0.0;
            s.sub_delay = 0.0;
            s.tracks.clear();
            s.active_sid = None;
            s.secondary_sid = None;
            s.active_aid = None;
            s.video_fps = 0.0;
            s.render_fps = 0.0;
            s.dropped_frames = 0;
            s.time_pos = 0.0;
            s.duration = 0.0;
            s.width = 0;
            s.height = 0;
            s.chapters.clear();
            s.current_chapter = None;
            s.error = None;
            s.recompute_playing();
        });

        raw.command_async(0, &["loadfile", trimmed, "replace"])?;
        Ok(())
    }

    /// Stops current playback while keeping the controller reusable.
    pub fn stop(&self) -> Result<()> {
        self.cancel_failover();
        self.clear_frame();
        self.inner.telemetry_throttle.lock().reset_readiness();
        self.inner.playlist_tracker.lock().on_stop_requested();
        if let Some(raw) = self.current_raw() {
            let _ = raw.set_property_f64("audio-delay", 0.0);
            let _ = raw.set_property_f64("sub-delay", 0.0);
            let _ = raw.set_property_string("secondary-sid", "no");
            raw.command_async(0, &["stop"])?;
        }
        self.mutate_state(|s| {
            s.playing = false;
            s.first_frame_ready = false;
            s.buffering = false;
            s.idle = true;
            s.active_url = None;
            s.audio_delay = 0.0;
            s.sub_delay = 0.0;
            s.tracks.clear();
            s.active_sid = None;
            s.secondary_sid = None;
            s.active_aid = None;
            s.video_fps = 0.0;
            s.render_fps = 0.0;
            s.dropped_frames = 0;
            s.time_pos = 0.0;
            s.duration = 0.0;
            s.chapters.clear();
            s.current_chapter = None;
        });
        Ok(())
    }

    /// Closes the native `libmpv` window and terminates its event thread cleanly.
    /// Subsequent [`Self::play_url`] calls will transparently create a fresh session.
    pub fn close_window(&self) {
        self.cancel_failover();
        self.shutdown_session();
    }

    /// Alias for [`Self::close_window`].
    pub fn shutdown(&self) {
        self.close_window();
    }

    /// Toggles pause and returns the resulting paused state (`true` = paused).
    pub fn toggle_pause(&self) -> Result<bool> {
        let raw = self.require_session()?;
        let current = raw
            .get_property_flag("pause")
            .unwrap_or_else(|_| self.inner.state.read().paused);
        let next = !current;
        raw.set_property_flag("pause", next)?;
        self.mutate_state(|s| {
            s.paused = next;
            s.recompute_playing();
        });
        Ok(next)
    }

    pub fn set_paused(&self, paused: bool) -> Result<()> {
        let raw = self.require_session()?;
        raw.set_property_flag("pause", paused)?;
        self.mutate_state(|s| {
            s.paused = paused;
            s.recompute_playing();
        });
        Ok(())
    }

    /// Seeks relative to the current playback position by `secs` seconds.
    pub fn seek_relative(&self, secs: f64) -> Result<()> {
        let raw = self.require_session()?;
        self.inner.telemetry_throttle.lock().reset_time_pos();
        let delta = format!("{secs:.3}");
        raw.command_async(0, &["seek", &delta, "relative"])
    }

    /// Seeks to an absolute playback timestamp in seconds (`>= 0.0`) with exact frame accuracy
    /// (for drag release, resume, and chapter jumps).
    pub fn seek_absolute(&self, secs: f64) -> Result<()> {
        let raw = self.require_session()?;
        self.inner.telemetry_throttle.lock().reset_time_pos();
        let clamped = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        let target = format!("{clamped:.3}");
        raw.command_async(0, &["seek", &target, "absolute"])
    }

    /// Seeks rapidly to the nearest keyframe at `pos` seconds (`>= 0.0`) using
    /// `absolute+keyframes` for instant zero-stall 4K HEVC / P2P drag-scrubbing.
    pub fn seek_absolute_keyframes(&self, pos: f64) -> Result<()> {
        let raw = self.require_session()?;
        self.inner.telemetry_throttle.lock().reset_time_pos();
        let clamped = if pos.is_finite() { pos.max(0.0) } else { 0.0 };
        let target = format!("{clamped:.3}");
        raw.command_async(0, &["seek", &target, "absolute+keyframes"])
    }

    /// Sets playback volume clamped to `0.0..=200.0` (supports up to 200% audio boost).
    pub fn set_volume(&self, volume: f64) -> Result<()> {
        let clamped = volume.clamp(0.0, 200.0);
        if let Some(raw) = self.current_raw() {
            raw.set_property_f64("volume", clamped)?;
        }
        self.mutate_state(|s| {
            s.volume = clamped;
        });
        Ok(())
    }

    /// Idempotently sets mute state (`true` = muted, `false` = unmuted) and persists it
    /// across session respawns.
    pub fn set_muted(&self, muted: bool) -> Result<()> {
        if let Some(raw) = self.current_raw() {
            raw.set_property_flag("mute", muted)?;
        }
        self.mutate_state(|s| {
            s.muted = muted;
        });
        Ok(())
    }

    pub fn toggle_mute(&self) -> Result<bool> {
        let next = !self.inner.state.read().muted;
        self.set_muted(next)?;
        Ok(next)
    }

    /// Enables or disables Night Mode Audio Dynamic Range Compression (`dynaudnorm`)
    /// idempotently without disturbing other active filters or emitting `label not found` warnings.
    pub fn set_night_mode_audio(&self, enabled: bool) -> Result<()> {
        if let Some(raw) = self.current_raw() {
            apply_night_mode_af_raw(&raw, enabled)?;
        }
        self.mutate_state(|s| {
            s.night_mode_audio = enabled;
        });
        Ok(())
    }

    /// Toggles Night Mode Audio DRC and returns the resulting enabled state.
    pub fn toggle_night_mode_audio(&self) -> Result<bool> {
        let next = !self.inner.state.read().night_mode_audio;
        self.set_night_mode_audio(next)?;
        Ok(next)
    }

    /// Sets audio lip-sync delay in seconds, clamped to `-5.0..=5.0`.
    pub fn set_audio_delay(&self, secs: f64) -> Result<()> {
        let rounded = if secs.is_finite() {
            (secs.clamp(-5.0, 5.0) * 1000.0).round() / 1000.0
        } else {
            0.0
        };
        let clean = if rounded == 0.0 { 0.0 } else { rounded };
        if let Some(raw) = self.current_raw() {
            raw.set_property_f64("audio-delay", clean)?;
        }
        self.mutate_state(|s| {
            s.audio_delay = clean;
        });
        Ok(())
    }

    /// Adjusts audio delay relatively (e.g. `±0.050` seconds) clamped to `-5.0..=5.0`
    /// and returns the resulting delay in seconds.
    pub fn adjust_audio_delay(&self, delta_secs: f64) -> Result<f64> {
        let current = self.inner.state.read().audio_delay;
        let delta = if delta_secs.is_finite() {
            delta_secs
        } else {
            0.0
        };
        let next = ((current + delta).clamp(-5.0, 5.0) * 1000.0).round() / 1000.0;
        let clean = if next == 0.0 { 0.0 } else { next };
        self.set_audio_delay(clean)?;
        Ok(clean)
    }

    /// Sets playback speed clamped to `0.5..=2.5`.
    pub fn set_speed(&self, speed: f64) -> Result<()> {
        let clamped = speed.clamp(0.5, 2.5);
        if let Some(raw) = self.current_raw() {
            raw.set_property_f64("speed", clamped)?;
        }
        self.mutate_state(|s| {
            s.speed = clamped;
        });
        Ok(())
    }

    /// Sets panscan crop ratio clamped to `0.0..=1.0` (`0.0` Original, `0.5` Cinema Fill, `1.0` 21:9 Ultrawide).
    pub fn set_panscan(&self, panscan: f64) -> Result<()> {
        let clamped = panscan.clamp(0.0, 1.0);
        if let Some(raw) = self.current_raw() {
            raw.set_property_f64("panscan", clamped)?;
        }
        self.mutate_state(|s| {
            s.panscan = clamped;
        });
        Ok(())
    }

    /// Overrides the video display aspect ratio via `video-aspect-override`
    /// (`"-1"` for original/auto, `"16:9"`, `"4:3"`, etc.) and persists across respawns.
    pub fn set_video_aspect_override(&self, value: &str) -> Result<()> {
        let normalized = normalize_video_aspect_override(value);
        if let Some(raw) = self.current_raw() {
            raw.set_property_string("video-aspect-override", &normalized)?;
        }
        self.mutate_state(|s| {
            s.video_aspect_override = normalized;
        });
        Ok(())
    }

    /// Selects an audio track by mpv `aid`.
    pub fn set_audio_track(&self, aid: i64) -> Result<()> {
        let raw = self.require_session()?;
        raw.set_property_i64("aid", aid)?;
        self.mutate_state(|s| {
            s.active_aid = Some(aid);
        });
        Ok(())
    }

    /// Selects an audio track (`Some(aid)`) or disables audio (`None`).
    pub fn select_audio_track(&self, aid: Option<i64>) -> Result<()> {
        let raw = self.require_session()?;
        match aid {
            Some(id) => raw.set_property_i64("aid", id)?,
            None => raw.set_property_string("aid", "no")?,
        }
        self.mutate_state(|s| {
            s.active_aid = aid;
        });
        Ok(())
    }

    /// Seeks directly to a chapter by 0-based index in `MpvState::chapters`.
    pub fn seek_chapter(&self, index: usize) -> Result<()> {
        let target_time = self
            .inner
            .state
            .read()
            .chapters
            .get(index)
            .map(|c| c.time);
        if let Some(secs) = target_time {
            self.seek_absolute(secs)?;
            self.mutate_state(|s| {
                s.current_chapter = Some(index);
            });
            Ok(())
        } else {
            let raw = self.require_session()?;
            raw.set_property_i64("chapter", index as i64)?;
            self.mutate_state(|s| {
                s.current_chapter = Some(index);
            });
            Ok(())
        }
    }

    /// Navigates to the previous chapter using smart IINA/mpv semantics:
    /// if playback is more than `3.0` seconds into the current chapter, restarts the
    /// current chapter (`cur.time`); otherwise jumps to `idx.saturating_sub(1)`.
    pub fn prev_chapter(&self) -> Result<Option<MpvChapter>> {
        let (chapters, cached_time, fallback_idx) = {
            let st = self.inner.state.read();
            (st.chapters.clone(), st.time_pos, st.current_chapter)
        };
        if chapters.is_empty() {
            return Ok(None);
        }
        let live_time = self
            .current_raw()
            .and_then(|raw| raw.get_property_f64("time-pos").ok())
            .filter(|t| t.is_finite())
            .unwrap_or(cached_time);
        let Some(target_idx) = resolve_prev_chapter_index(&chapters, live_time, fallback_idx)
        else {
            return Ok(None);
        };
        self.seek_chapter(target_idx)?;
        Ok(chapters.get(target_idx).cloned())
    }

    /// Navigates to the next chapter (`idx + 1`), returning `Ok(None)` when already
    /// on the last chapter or when the media has no chapters.
    pub fn next_chapter(&self) -> Result<Option<MpvChapter>> {
        let (chapters, cached_time, fallback_idx) = {
            let st = self.inner.state.read();
            (st.chapters.clone(), st.time_pos, st.current_chapter)
        };
        if chapters.is_empty() {
            return Ok(None);
        }
        let live_time = self
            .current_raw()
            .and_then(|raw| raw.get_property_f64("time-pos").ok())
            .filter(|t| t.is_finite())
            .unwrap_or(cached_time);
        let Some(target_idx) = resolve_next_chapter_index(&chapters, live_time, fallback_idx)
        else {
            return Ok(None);
        };
        self.seek_chapter(target_idx)?;
        Ok(chapters.get(target_idx).cloned())
    }

    // ------------------------------------------------------------------------
    // Subtitle Studio & Native Dual Subtitles
    // ------------------------------------------------------------------------

    /// Loads an external subtitle track from EITHER an HTTPS/HTTP URL OR a local
    /// `.vtt` / `.srt` / `.ass` file path (e.g. translated cache or user-dropped file).
    pub fn add_subtitle(&self, path_or_url: &str, select: bool) -> Result<()> {
        let _ = self.add_subtitle_titled(path_or_url, select, None, None)?;
        Ok(())
    }

    /// Loads an external subtitle track with optional display title and ISO language tag
    /// using MPV's `sub-add <url> <flags> [<title> [<lang>]]` and returns the new `sid`.
    pub fn add_subtitle_titled(
        &self,
        path_or_url: &str,
        select: bool,
        title: Option<&str>,
        lang: Option<&str>,
    ) -> Result<Option<i64>> {
        let trimmed = path_or_url.trim();
        if trimmed.is_empty() {
            bail!("subtitle path or URL cannot be empty");
        }
        let raw = self.require_session()?;
        let before_ids: Vec<i64> = raw
            .read_tracks()
            .into_iter()
            .filter(|t| t.track_type == "sub")
            .map(|t| t.id)
            .collect();

        let flags = if select { "select" } else { "auto" };
        let title_clean = title.map(str::trim).filter(|s| !s.is_empty());
        let lang_clean = lang.map(str::trim).filter(|s| !s.is_empty());

        match (title_clean, lang_clean) {
            (Some(t), Some(l)) => raw.command(&["sub-add", trimmed, flags, t, l])?,
            (Some(t), None) => raw.command(&["sub-add", trimmed, flags, t])?,
            (None, Some(l)) => raw.command(&["sub-add", trimmed, flags, "", l])?,
            (None, None) => raw.command(&["sub-add", trimmed, flags])?,
        }
        if select {
            let _ = raw.set_property_flag("sub-visibility", true);
        }
        let tracks = raw.read_tracks();
        let active_sid = raw.get_property_i64("sid").ok();
        let added_sid = tracks
            .iter()
            .rev()
            .find(|t| t.track_type == "sub" && !before_ids.contains(&t.id))
            .map(|t| t.id)
            .or_else(|| if select { active_sid } else { None });

        self.mutate_state(|s| {
            s.tracks = tracks.clone();
            if let Some(id) = active_sid {
                s.active_sid = Some(id);
            } else if select {
                s.active_sid = added_sid;
            }
            if select {
                s.sub_visibility = true;
            }
        });
        let _ = self.inner.event_tx.send(MpvPlaybackEvent::TracksUpdated(tracks));
        Ok(added_sid)
    }

    /// Reloads an existing external subtitle track in-place via MPV `sub-reload`.
    pub fn reload_subtitle(&self, sid: Option<i64>) -> Result<()> {
        let raw = self.require_session()?;
        match sid {
            Some(id) => {
                let id_str = id.to_string();
                raw.command(&["sub-reload", &id_str])?;
            }
            None => {
                raw.command(&["sub-reload"])?;
            }
        }
        let tracks = raw.read_tracks();
        self.mutate_state(|s| {
            s.tracks = tracks.clone();
        });
        let _ = self.inner.event_tx.send(MpvPlaybackEvent::TracksUpdated(tracks));
        Ok(())
    }

    /// Removes an external subtitle track by `sid` via MPV `sub-remove <sid>` and refreshes
    /// `MpvState::tracks` so cancelled/replaced external tracks never leak in MPV.
    /// Returns `Ok(())` idempotently if `sid` is already absent; refuses to remove embedded tracks.
    pub fn remove_subtitle_track(&self, sid: i64) -> Result<()> {
        let raw = self.require_session()?;
        let current_tracks = raw.read_tracks();
        let Some(existing) = current_tracks
            .iter()
            .find(|t| t.track_type == "sub" && t.id == sid)
        else {
            return Ok(());
        };
        if !existing.external {
            bail!("cannot remove non-external embedded subtitle track sid={sid}");
        }
        let id_str = sid.to_string();
        raw.command(&["sub-remove", &id_str])?;
        let tracks = raw.read_tracks();
        let active_sid = raw.get_property_i64("sid").ok();
        let secondary_sid = raw.get_property_i64("secondary-sid").ok();
        self.mutate_state(|s| {
            s.tracks = tracks.clone();
            s.active_sid = active_sid;
            s.secondary_sid = secondary_sid;
        });
        let _ = self
            .inner
            .event_tx
            .send(MpvPlaybackEvent::TracksUpdated(tracks));
        Ok(())
    }

    /// Progressive in-place subtitle loader/reloader for live AI translation chunks:
    /// - If `existing_sid` refers to an **external** subtitle track whose `external_filename`
    ///   matches `path`, reloads it in-place (`sub-reload`) + selects it (ZERO duplicates!).
    /// - If `existing_sid` refers to an external subtitle track pointing to a different file,
    ///   removes the old external track cleanly (`sub-remove`) and adds `path`.
    /// - Never reloads or removes embedded (non-external) subtitle tracks.
    pub fn add_or_reload_subtitle(
        &self,
        path: &str,
        existing_sid: Option<i64>,
        select: bool,
        title: Option<&str>,
        lang: Option<&str>,
    ) -> Result<Option<i64>> {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            bail!("subtitle path cannot be empty");
        }
        let raw = self.require_session()?;
        let current_tracks = raw.read_tracks();
        match classify_existing_subtitle_action(&current_tracks, existing_sid, trimmed) {
            ExistingSubtitleAction::ReloadInPlace(sid) => {
                self.reload_subtitle(Some(sid))?;
                if select {
                    self.select_subtitle(Some(sid))?;
                }
                return Ok(Some(sid));
            }
            ExistingSubtitleAction::RemoveThenAdd(sid) => {
                let id_str = sid.to_string();
                let _ = raw.command(&["sub-remove", &id_str]);
            }
            ExistingSubtitleAction::AddNew => {}
        }
        self.add_subtitle_titled(trimmed, select, title, lang)
    }

    /// Selects a primary subtitle track (`Some(sid)`) or disables primary subtitles (`None`).
    pub fn select_subtitle(&self, sid: Option<i64>) -> Result<()> {
        let raw = self.require_session()?;
        match sid {
            Some(id) => {
                raw.set_property_i64("sid", id)?;
                let _ = raw.set_property_flag("sub-visibility", true);
            }
            None => {
                raw.set_property_string("sid", "no")?;
            }
        }
        self.mutate_state(|s| {
            s.active_sid = sid;
            if sid.is_some() {
                s.sub_visibility = true;
            }
        });
        Ok(())
    }

    /// Sets native libmpv Dual Subtitle secondary track (`Some(sid)`) or turns dual subtitles off (`None`).
    pub fn set_secondary_sub(&self, sid: Option<i64>) -> Result<()> {
        let raw = self.require_session()?;
        match sid {
            Some(id) => {
                raw.set_property_i64("secondary-sid", id)?;
                let _ = raw.set_property_flag("secondary-sub-visibility", true);
            }
            None => {
                raw.set_property_string("secondary-sid", "no")?;
            }
        }
        self.mutate_state(|s| {
            s.secondary_sid = sid;
        });
        Ok(())
    }

    /// Convenience helper: adds an external subtitle (URL or local file) and binds it
    /// immediately as the secondary Dual Subtitle track without replacing primary `sid`.
    pub fn add_secondary_subtitle(&self, path_or_url: &str) -> Result<Option<i64>> {
        let before_ids: Vec<i64> = self
            .inner
            .state
            .read()
            .tracks
            .iter()
            .filter(|t| t.track_type == "sub")
            .map(|t| t.id)
            .collect();

        self.add_subtitle(path_or_url, false)?;

        let new_sid = self
            .inner
            .state
            .read()
            .tracks
            .iter()
            .rev()
            .find(|t| t.track_type == "sub" && !before_ids.contains(&t.id))
            .map(|t| t.id);

        if let Some(id) = new_sid {
            self.set_secondary_sub(Some(id))?;
        }
        Ok(new_sid)
    }

    /// Sets subtitle timing delay in seconds (negative = earlier, positive = later),
    /// clamped to `±600.0s` (unified with `subtitles.rs`).
    pub fn set_sub_delay(&self, sec: f64) -> Result<()> {
        let clamped = if sec.is_finite() {
            sec.clamp(-SUB_DELAY_MAX_SECS, SUB_DELAY_MAX_SECS)
        } else {
            0.0
        };
        if let Some(raw) = self.current_raw() {
            raw.set_property_f64("sub-delay", clamped)?;
        }
        self.mutate_state(|s| {
            s.sub_delay = clamped;
        });
        Ok(())
    }

    /// Adjusts subtitle delay relatively (e.g. `-0.25` / `+0.25`) clamped to `±600.0s`
    /// and returns the new delay.
    pub fn adjust_sub_delay(&self, delta_sec: f64) -> Result<f64> {
        let delta = if delta_sec.is_finite() { delta_sec } else { 0.0 };
        let next =
            (self.inner.state.read().sub_delay + delta).clamp(-SUB_DELAY_MAX_SECS, SUB_DELAY_MAX_SECS);
        self.set_sub_delay(next)?;
        Ok(next)
    }

    /// Sets subtitle font scale factor (`0.2..=4.0`, default `1.0`).
    pub fn set_sub_scale(&self, scale: f64) -> Result<()> {
        let clamped = scale.clamp(0.2, 4.0);
        if let Some(raw) = self.current_raw() {
            raw.set_property_f64("sub-scale", clamped)?;
        }
        self.mutate_state(|s| {
            s.sub_scale = clamped;
        });
        Ok(())
    }

    /// Sets vertical subtitle position (`0..=150`, default `95`).
    pub fn set_sub_pos(&self, pos: i64) -> Result<()> {
        let clamped = pos.clamp(0, 150);
        if let Some(raw) = self.current_raw() {
            raw.set_property_i64("sub-pos", clamped)?;
        }
        self.mutate_state(|s| {
            s.sub_pos = clamped;
        });
        Ok(())
    }

    pub fn set_sub_visibility(&self, visible: bool) -> Result<()> {
        if let Some(raw) = self.current_raw() {
            raw.set_property_flag("sub-visibility", visible)?;
        }
        self.mutate_state(|s| {
            s.sub_visibility = visible;
        });
        Ok(())
    }

    pub fn toggle_sub_visibility(&self) -> Result<bool> {
        let next = !self.inner.state.read().sub_visibility;
        self.set_sub_visibility(next)?;
        Ok(next)
    }

    /// Applies one of Aether Cinema's 4 typography presets (`Netflix`, `AppleGlass`,
    /// `PrimeYellow`, `Cinema`) directly to `libmpv`.
    pub fn apply_sub_style(&self, preset: SubStylePreset) -> Result<()> {
        self.mutate_state(|s| {
            s.sub_style = preset;
        });
        if let Some(raw) = self.current_raw() {
            apply_sub_style_raw(&raw, preset)?;
        }
        Ok(())
    }

    /// Queries live streaming, audio, and color telemetry properties from `libmpv` ON DEMAND.
    ///
    /// Intended to be polled at 1 Hz ONLY while Stats for Nerds (`Ctrl+Shift+I`) or the X-Ray
    /// Stream Info tab is open (0% idle cost when closed).
    pub fn query_live_telemetry(&self) -> LivePlaybackTelemetry {
        let Some(raw) = self.current_raw() else {
            return LivePlaybackTelemetry::default();
        };

        let non_neg_f64 = |name: &str| -> f64 {
            raw.get_property_f64(name)
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0)
        };
        let non_neg_u32 = |name: &str| -> u32 {
            raw.get_property_i64(name)
                .ok()
                .filter(|&v| v > 0)
                .map(|v| v.min(u32::MAX as i64) as u32)
                .unwrap_or(0)
        };
        let clean_str = |name: &str| -> String {
            raw.get_property_string(name)
                .ok()
                .flatten()
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };

        let cache_speed_bps = raw
            .get_property_f64("cache-speed")
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .or_else(|| {
                raw.get_property_i64("cache-speed")
                    .ok()
                    .filter(|&v| v >= 0)
                    .map(|v| v as f64)
            })
            .unwrap_or(0.0);

        LivePlaybackTelemetry {
            demuxer_cache_duration: non_neg_f64("demuxer-cache-duration"),
            cache_speed_bps,
            display_fps: non_neg_f64("display-fps"),
            audio_channels: non_neg_u32("audio-params/channel-count"),
            audio_samplerate: non_neg_u32("audio-params/samplerate"),
            video_primaries: clean_str("video-params/primaries"),
            video_gamma: clean_str("video-params/gamma"),
            video_bitrate_bps: non_neg_f64("video-bitrate"),
        }
    }

    // ------------------------------------------------------------------------
    // Real GPU GLSL Shader Profiles (`Off`, `Pure4kHdr`, `CinemaClarity`, `AnimeCrisp`, `Fast1080p`)
    // ------------------------------------------------------------------------

    /// Applies one of the 5 real GPU shader & scaling profiles (`Off`, `Pure4kHdr`,
    /// `CinemaClarity`, `AnimeCrisp`, `Fast1080p`).
    ///
    /// Materializes bundled MPV hook GLSL shaders to `%APPDATA%\aether-gpui\shaders\`
    /// and updates `glsl-shaders`, scaling kernels, `deband`, and HDR tone-mapping
    /// live inside `libmpv` with zero FPS collapse.
    pub fn apply_shader_profile(&self, profile: ShaderProfile) -> Result<ShaderApplyResult> {
        let is_gpu = self.is_gpu_direct_surface();
        let vo_backend = self.inner.state.read().vo_backend.clone();
        let res = if let Some(raw) = self.current_raw() {
            apply_shader_profile_raw(&raw, profile, is_gpu, &vo_backend)?
        } else {
            let glsl_files = discover_shader_files(profile);
            ShaderApplyResult {
                profile,
                used_builtin_fallback: !is_gpu && profile.uses_glsl_shaders(),
                used_glsl_files: glsl_files,
            }
        };

        let active_names: Vec<String> = res
            .used_glsl_files
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .collect();

        self.mutate_state(|s| {
            s.shader_profile = profile;
            s.active_shader_names = active_names;
        });

        Ok(res)
    }

    /// Displays a transient native mpv OSD toast inside the cinema window.
    pub fn show_osd_message(&self, text: &str, duration_ms: u32) -> Result<()> {
        let Some(raw) = self.current_raw() else {
            return Ok(());
        };
        let dur = duration_ms.to_string();
        raw.command_async(0, &["show-text", text, &dur])
    }

    // ------------------------------------------------------------------------
    // Automatic Failover & Stall Detection Engine
    // ------------------------------------------------------------------------

    /// Starts playback across up to 5 prioritized [`FailoverCandidate`] streams.
    ///
    /// Always runs the stall watchdog thread (including when `candidates.len() == 1` so
    /// manual picks and single-stream titles time out cleanly instead of hanging forever).
    /// Waits for genuine first-frame playback (`MpvState::first_frame_ready == true`) with
    /// adaptive per-candidate timeouts (`5s` direct HTTP, `9s` local P2P torrent server).
    /// If the active candidate errors, stalls, or is skipped via
    /// [`Self::skip_current_failover_candidate`], advances automatically to the next
    /// candidate and emits [`MpvPlaybackEvent::FailoverSwitching`] (or
    /// [`MpvPlaybackEvent::FailoverExhausted`] once all candidates are tried).
    pub fn start_with_failover(
        &self,
        mut candidates: Vec<FailoverCandidate>,
        timeout_secs: u64,
    ) -> Result<()> {
        if candidates.is_empty() {
            bail!("failover candidate queue is empty");
        }
        candidates.truncate(FAILOVER_MAX_CANDIDATES);

        let gen = self.inner.failover_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let mut skip_baseline = self.inner.failover_skip_seq.load(Ordering::SeqCst);
        let total = candidates.len();

        let first = &candidates[0];
        self.mutate_state(|s| {
            s.failover = FailoverStatus {
                active: true,
                current_index: 0,
                total_candidates: total,
                current_label: Some(first.label.clone()),
                switching: false,
                exhausted: false,
                last_reason: None,
            };
        });

        let mut events_rx = self.subscribe_events();
        let first_err = self
            .play_url_internal(&first.url, first.title.as_deref(), Some(&first.headers))
            .err();

        if total == 1 {
            if let Some(err) = first_err {
                let err_msg = err.to_string();
                self.mutate_state(|s| {
                    s.failover.active = false;
                    s.failover.exhausted = true;
                    s.failover.last_reason = Some(err_msg.clone());
                    s.error = Some(err_msg.clone());
                });
                let _ = self
                    .inner
                    .event_tx
                    .send(MpvPlaybackEvent::FailoverExhausted { last_error: err_msg });
                return Err(err);
            }
        }

        let controller = self.clone();
        thread::Builder::new()
            .name(format!("aether-mpv-failover-{gen}"))
            .spawn(move || {
                let mut idx: usize = 0;

                // If candidate 0 failed synchronously at play_url_internal, trigger immediate advance.
                let mut immediate_error: Option<String> = first_err.map(|e| e.to_string());

                loop {
                    if controller.inner.failover_gen.load(Ordering::SeqCst) != gen {
                        return;
                    }

                    let candidate_timeout =
                        adaptive_candidate_timeout(&candidates[idx].url, timeout_secs);

                    let outcome = if let Some(err) = immediate_error.take() {
                        CandidateOutcome::Failed(err)
                    } else {
                        wait_for_candidate_outcome(
                            &controller,
                            &mut events_rx,
                            gen,
                            skip_baseline,
                            &candidates[idx].url,
                            candidate_timeout,
                        )
                    };

                    if controller.inner.failover_gen.load(Ordering::SeqCst) != gen {
                        return;
                    }

                    match outcome {
                        CandidateOutcome::Cancelled => return,
                        CandidateOutcome::Ready => {
                            // Candidate loaded successfully!
                            controller.mutate_state(|s| {
                                s.failover.active = false;
                                s.failover.switching = false;
                                s.failover.exhausted = false;
                                s.failover.current_index = idx;
                                s.failover.current_label = Some(candidates[idx].label.clone());
                            });
                            return;
                        }
                        CandidateOutcome::Skipped | CandidateOutcome::Failed(_) => {
                            let reason = match outcome {
                                CandidateOutcome::Skipped => {
                                    "kullanıcı tarafından atlandı".to_string()
                                }
                                CandidateOutcome::Failed(r) => r,
                                _ => unreachable!(),
                            };
                            skip_baseline =
                                controller.inner.failover_skip_seq.load(Ordering::SeqCst);

                            let next_idx = idx + 1;
                            if next_idx >= candidates.len() {
                                if let Some(raw) = controller.current_raw() {
                                    let _ = raw.command_async(0, &["stop"]);
                                }
                                controller.mutate_state(|s| {
                                    s.playing = false;
                                    s.buffering = false;
                                    s.failover.active = false;
                                    s.failover.switching = false;
                                    s.failover.exhausted = true;
                                    s.failover.last_reason = Some(reason.clone());
                                    s.error = Some(if candidates.len() == 1 {
                                        format!("Kaynak yanıt vermedi ({reason})")
                                    } else {
                                        format!("Tüm kaynaklar başarısız oldu ({reason})")
                                    });
                                });
                                let _ = controller.inner.event_tx.send(
                                    MpvPlaybackEvent::FailoverExhausted { last_error: reason },
                                );
                                return;
                            }

                            let next = &candidates[next_idx];
                            controller.mutate_state(|s| {
                                s.failover.active = true;
                                s.failover.switching = true;
                                s.failover.current_index = next_idx;
                                s.failover.current_label = Some(next.label.clone());
                                s.failover.last_reason = Some(reason.clone());
                            });
                            let _ = controller.inner.event_tx.send(
                                MpvPlaybackEvent::FailoverSwitching {
                                    from_index: idx,
                                    to_index: next_idx,
                                    label: next.label.clone(),
                                    url: next.url.clone(),
                                    reason: reason.clone(),
                                },
                            );

                            idx = next_idx;
                            if let Err(err) = controller.play_url_internal(
                                &next.url,
                                next.title.as_deref(),
                                Some(&next.headers),
                            ) {
                                immediate_error = Some(err.to_string());
                            }
                        }
                    }
                }
            })
            .context("failed to spawn failover watcher thread")?;

        Ok(())
    }

    /// Immediately skips the currently connecting failover candidate and advances the
    /// watchdog to the next candidate (or marks `failover.exhausted = true` on the last
    /// candidate) without cancelling automatic failover.
    pub fn skip_current_failover_candidate(&self) {
        self.inner.failover_skip_seq.fetch_add(1, Ordering::SeqCst);
    }

    /// Convenience helper accepting resolved streams + display labels directly from
    /// [`super::server::StreamingBridge`].
    pub fn start_with_resolved_failover(
        &self,
        candidates: Vec<(super::server::ResolvedStream, String)>,
        title: Option<&str>,
        timeout_secs: u64,
    ) -> Result<()> {
        let converted: Vec<FailoverCandidate> = candidates
            .into_iter()
            .filter(|(r, _)| r.kind != super::server::StreamKind::ExternalUrl)
            .map(|(r, label)| {
                let effective_title = title
                    .map(str::to_string)
                    .or(r.filename.clone());
                FailoverCandidate {
                    url: r.url,
                    title: effective_title,
                    label,
                    headers: r.headers,
                }
            })
            .collect();
        self.start_with_failover(converted, timeout_secs)
    }

    /// Cancels any active failover monitor cleanly.
    pub fn cancel_failover(&self) {
        self.inner.failover_gen.fetch_add(1, Ordering::SeqCst);
        self.mutate_state(|s| {
            if s.failover.active || s.failover.switching {
                s.failover.active = false;
                s.failover.switching = false;
            }
        });
    }

    /// Returns `true` if a stream load has been buffering without media duration
    /// for longer than `threshold_secs`.
    pub fn is_stalled(&self, threshold_secs: f64) -> bool {
        let state = self.inner.state.read();
        if !state.buffering || state.duration > 0.0 || state.active_url.is_none() {
            return false;
        }
        drop(state);
        self.inner
            .last_load_started
            .lock()
            .map(|started| started.elapsed().as_secs_f64() >= threshold_secs)
            .unwrap_or(false)
    }

    // ------------------------------------------------------------------------
    // Internal Helpers
    // ------------------------------------------------------------------------

    fn current_raw(&self) -> Option<Arc<RawMpv>> {
        self.inner
            .session
            .lock()
            .as_ref()
            .map(|sess| Arc::clone(&sess.raw))
    }

    fn require_session(&self) -> Result<Arc<RawMpv>> {
        self.current_raw()
            .ok_or_else(|| anyhow!("no active libmpv playback session"))
    }

    fn mutate_state<F>(&self, f: F)
    where
        F: FnOnce(&mut MpvState),
    {
        mutate_state_inner(&self.inner, f);
    }

    fn shutdown_session(&self) {
        let session = self.inner.session.lock().take();
        if let Some(mut sess) = session {
            // 1. CRITICAL: Free `mpv_render_context` BEFORE quitting / destroying `mpv_handle`.
            if let Some(mut engine) = sess.render_engine.take() {
                engine.shutdown();
            }
            // 2. Stop & join event loop thread cleanly.
            sess.stop_flag.store(true, Ordering::SeqCst);
            let _ = sess.raw.command_async(0, &["quit"]);
            sess.raw.wakeup();
            if let Some(handle) = sess.event_thread.take() {
                if handle.thread().id() != thread::current().id() {
                    let _ = handle.join();
                }
            }
            // 3. `sess.raw` drops here -> `RawMpv::drop` calls `mpv_terminate_destroy`
            //    while `aether-video-host` thread keeps pumping cleanly (zero Win32 deadlock!).
        }
        // Hide the behind-HUD video host cleanly while keeping it attached for fast respawn.
        if let Some(host) = self.inner.video_host.lock().as_ref() {
            host.set_visible(false);
        }
        self.inner.frame_sink.clear();
        self.inner.telemetry_throttle.lock().reset_all();
        self.inner.playlist_tracker.lock().reset();
        self.mutate_state(|s| {
            s.initialized = false;
            s.window_open = false;
            s.playing = false;
            s.first_frame_ready = false;
            s.buffering = false;
            s.idle = true;
            s.active_url = None;
            s.video_fps = 0.0;
            s.render_fps = 0.0;
            s.dropped_frames = 0;
            s.chapters.clear();
            s.current_chapter = None;
        });
    }
}

impl Default for MpvController {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for MpvControllerInner {
    fn drop(&mut self) {
        self.failover_gen.fetch_add(1, Ordering::SeqCst);
        // 1. Destroy libmpv session FIRST while video_host message pump is still alive.
        let session = self.session.lock().take();
        if let Some(mut sess) = session {
            if let Some(mut engine) = sess.render_engine.take() {
                engine.shutdown();
            }
            sess.stop_flag.store(true, Ordering::SeqCst);
            let _ = sess.raw.command_async(0, &["quit"]);
            sess.raw.wakeup();
            if let Some(handle) = sess.event_thread.take() {
                if handle.thread().id() != thread::current().id() {
                    let _ = handle.join();
                }
            }
        }
        // 2. Now safely destroy behind-HUD video host HWND & join its thread.
        if let Some(mut host) = self.video_host.lock().take() {
            host.shutdown();
        }
        self.frame_sink.clear();
    }
}

fn urls_roughly_match(observed: Option<&str>, expected: &str) -> bool {
    let Some(obs) = observed else {
        return true;
    };
    if obs == expected {
        return true;
    }
    let norm_obs = obs.trim().replace('\\', "/");
    let norm_exp = expected.trim().replace('\\', "/");
    norm_obs.eq_ignore_ascii_case(&norm_exp)
}

enum CandidateOutcome {
    Ready,
    Cancelled,
    Skipped,
    Failed(String),
}

/// Blocks inside the failover monitor thread until the active candidate reaches true
/// first-frame readiness (`MpvState::first_frame_ready == true`, returning `Ready`),
/// is manually skipped via [`MpvController::skip_current_failover_candidate`] (`Skipped`),
/// cancelled (`Cancelled`), or fails/stalls (`Failed(reason)`).
fn wait_for_candidate_outcome(
    controller: &MpvController,
    events_rx: &mut broadcast::Receiver<MpvPlaybackEvent>,
    gen: u64,
    skip_baseline: u64,
    expected_url: &str,
    timeout: Duration,
) -> CandidateOutcome {
    let deadline = Instant::now() + timeout;
    loop {
        if controller.inner.failover_gen.load(Ordering::SeqCst) != gen {
            return CandidateOutcome::Cancelled;
        }

        if controller.inner.failover_skip_seq.load(Ordering::SeqCst) != skip_baseline {
            return CandidateOutcome::Skipped;
        }

        // Wait ONLY for true first-frame readiness — NEVER exit early on premature `s.playing`
        // or header-only `FileLoaded` stuck at 0:00 while waiting on stalled peers/cache.
        {
            let st = controller.inner.state.read();
            if urls_roughly_match(st.active_url.as_deref(), expected_url) && st.first_frame_ready {
                return CandidateOutcome::Ready;
            }
        }

        // Drain any pending broadcast events without busy-spinning
        loop {
            match events_rx.try_recv() {
                Ok(MpvPlaybackEvent::PlaybackError { url, reason }) => {
                    if urls_roughly_match(url.as_deref(), expected_url) {
                        return CandidateOutcome::Failed(reason);
                    }
                }
                Ok(MpvPlaybackEvent::WindowClosed) => {
                    return CandidateOutcome::Cancelled;
                }
                Ok(_) => continue,
                Err(broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(broadcast::error::TryRecvError::Empty) => break,
                Err(broadcast::error::TryRecvError::Closed) => return CandidateOutcome::Cancelled,
            }
        }

        let now = Instant::now();
        if now >= deadline {
            let elapsed_secs = timeout.as_secs();
            let _ = controller
                .inner
                .event_tx
                .send(MpvPlaybackEvent::StallDetected {
                    url: Some(expected_url.to_string()),
                    elapsed_secs,
                });
            return CandidateOutcome::Failed(format!("stream timed out after {elapsed_secs}s"));
        }

        let sleep_for = (deadline - now).min(Duration::from_millis(50));
        thread::sleep(sleep_for);
    }
}

// ============================================================================
// libmpv Option Configuration, Presets & Event Thread
// ============================================================================

/// Base `stream-lavf-o` resilience flags (safe for both localhost P2P and remote streams).
pub const MPV_STREAM_LAVF_O_BASE: &str = "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_on_http_error=5xx,reconnect_delay_max=3,rw_timeout=10000000";

/// Remote HTTP/HTTPS `stream-lavf-o` resilience flags adding HTTP keep-alive connection reuse
/// (`multiple_requests=1`) for fast Debrid/CDN range seeking without affecting `127.0.0.1:11470`.
pub const MPV_STREAM_LAVF_O_REMOTE_HTTP: &str = "reconnect=1,reconnect_streamed=1,reconnect_on_network_error=1,reconnect_on_http_error=5xx,reconnect_delay_max=3,rw_timeout=10000000,multiple_requests=1";

/// Returns `true` for remote non-localhost HTTP/HTTPS stream URLs where `multiple_requests=1`
/// keep-alive reuse accelerates range seeks safely without interfering with local P2P (`127.0.0.1:11470`).
pub fn is_remote_http_stream_url(url: &str) -> bool {
    let trimmed = url.trim();
    let Ok(parsed) = url::Url::parse(trimmed) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    if super::server::is_localhost_url(trimmed) || is_local_p2p_stream_url(trimmed) {
        return false;
    }
    match parsed.host_str() {
        Some(host) => {
            let h = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
            !(h.is_empty()
                || h == "localhost"
                || h.ends_with(".localhost")
                || h == "::1"
                || h == "0.0.0.0"
                || h.starts_with("127."))
        }
        None => false,
    }
}

/// Returns the optimal `stream-lavf-o` option string for `url`.
pub fn stream_lavf_o_for_url(url: &str) -> &'static str {
    if is_remote_http_stream_url(url) {
        MPV_STREAM_LAVF_O_REMOTE_HTTP
    } else {
        MPV_STREAM_LAVF_O_BASE
    }
}

/// Empirically verified `libmpv` API-2.7 (`rc=0`) fast-open, low-latency seeking &
/// stream resilience options applied on startup.
///
/// Each option is applied individually and logged at `debug` level if unsupported by an
/// older libmpv build, ensuring startup never fails.
pub const MPV_STREAM_TUNING_OPTIONS: &[(&str, &str)] = &[
    ("demuxer-thread", "yes"),
    ("demuxer-readahead-secs", "30"),
    ("demuxer-lavf-probesize", "2000000"),
    ("demuxer-lavf-analyzeduration", "1.5"),
    ("hwdec-codecs", "all"),
    ("hr-seek", "yes"),
    ("hr-seek-framedrop", "yes"),
    ("cache-pause-initial", "yes"),
    ("cache-pause-wait", "0.5"),
    ("initial-audio-sync", "yes"),
    ("stream-lavf-o", MPV_STREAM_LAVF_O_BASE),
];

/// Audio downmix & playback-speed fidelity options for 5.1/7.1 -> 2.0 stereo clarity.
///
/// NOTE: `ad-lavc-downmix=no` is REQUIRED so `libswresample` performs the downmix inside
/// mpv and `audio-normalize-downmix=yes` actually activates (preventing muffled center dialogue
/// and multi-channel clipping).
pub const MPV_AUDIO_FIDELITY_OPTIONS: &[(&str, &str)] = &[
    ("audio-channels", "auto-safe"),
    ("ad-lavc-downmix", "no"),
    ("audio-normalize-downmix", "yes"),
    ("audio-pitch-correction", "yes"),
];

/// Returns the optimal HDR-to-SDR tone-mapping operator for a `vo` backend:
/// `spline` on `vo=gpu-next` (`libplacebo`), `bt.2446a` on legacy `vo=gpu`.
pub fn preferred_tone_mapping_for_vo(vo_name: &str) -> &'static str {
    if vo_name.trim().eq_ignore_ascii_case("gpu") {
        "bt.2446a"
    } else {
        "spline"
    }
}

/// HDR10 / Dolby Vision -> SDR tone-mapping & color-pipeline options applied to GPU sessions.
pub fn hdr_to_sdr_options_for_vo(vo_name: &str) -> [(&'static str, &'static str); 7] {
    [
        ("target-colorspace-hint", "no"),
        ("gamut-mapping-mode", "perceptual"),
        ("tone-mapping", preferred_tone_mapping_for_vo(vo_name)),
        ("hdr-compute-peak", "yes"),
        ("allow-delayed-peak-detect", "yes"),
        ("hdr-peak-percentile", "99.995"),
        ("dither-depth", "auto"),
    ]
}

fn set_best_effort_option(raw: &RawMpv, name: &str, value: &str) {
    if let Err(err) = raw.set_option_string(name, value) {
        log::debug!("libmpv optional tuning {name}={value} skipped: {err}");
    }
}

fn configure_common_mpv_options(raw: &RawMpv) {
    let _ = raw.set_option_string("config", "no");
    let _ = raw.set_option_string("terminal", "no");
    let _ = raw.set_option_string("ytdl", "no");
    set_best_effort_option(raw, "load-scripts", "no");
    set_best_effort_option(raw, "load-stats-overlay", "no");
    set_best_effort_option(raw, "load-osd-console", "no");
    set_best_effort_option(raw, "load-auto-profiles", "no");
    set_best_effort_option(raw, "load-select", "no");
    set_best_effort_option(raw, "audio-client-name", "AetherPlayer");
    for &(name, value) in MPV_AUDIO_FIDELITY_OPTIONS {
        set_best_effort_option(raw, name, value);
    }
    let _ = raw.set_option_string("keep-open", "yes");
    let _ = raw.set_option_string("sub-auto", "no");
    let _ = raw.set_option_string("volume-max", "200");
    let _ = raw.set_option_string("sub-font", "Segoe UI");
    let _ = raw.set_option_string("sub-codepage", "utf8:cp1254");
    let _ = raw.set_option_string("cache", "yes");
    let _ = raw.set_option_string("cache-pause", "yes");
    let _ = raw.set_option_string("demuxer-max-bytes", "150MiB");
    let _ = raw.set_option_string("demuxer-max-back-bytes", "50MiB");
    let _ = raw.set_option_string("network-timeout", "12");
    let _ = raw.set_option_string("idle", "yes");

    for &(name, value) in MPV_STREAM_TUNING_OPTIONS {
        set_best_effort_option(raw, name, value);
    }

    set_best_effort_option(raw, "screenshot-format", "png");
    set_best_effort_option(raw, "screenshot-png-compression", "3");
    set_best_effort_option(raw, "screenshot-high-bit-depth", "no");
    set_best_effort_option(raw, "screenshot-tag-colorspace", "yes");
}

fn try_init_gpu_mpv(
    lib: Arc<MpvLib>,
    cfg: &MpvInitConfig,
    wid: isize,
    vo_name: &str,
    gpu_api: &str,
) -> Result<Arc<RawMpv>> {
    let raw = Arc::new(RawMpv::create(lib)?);
    configure_common_mpv_options(&raw);

    // Direct hardware-accelerated GPU presentation into our borderless behind-HUD HWND.
    raw.set_option_string("vo", vo_name)?;
    raw.set_option_string("gpu-api", gpu_api)?;
    let hwdec = if cfg.hwdec.trim().is_empty() || cfg.hwdec == "auto-copy" {
        "d3d11va,auto-safe"
    } else {
        cfg.hwdec.as_str()
    };
    let _ = raw.set_option_string("hwdec", hwdec);
    set_best_effort_option(&raw, "hwdec-codecs", "all");
    raw.set_option_string("wid", &wid.to_string())?;
    let _ = raw.set_option_string("d3d11-flip", "yes");
    let _ = raw.set_option_string("swapchain-depth", "3");
    let _ = raw.set_option_string("video-sync", "audio");
    let _ = raw.set_option_string("interpolation", "no");
    let _ = raw.set_option_string("keepaspect", "yes");
    let _ = raw.set_option_string("background-color", "#000000");
    let _ = raw.set_option_string("vid", "auto");
    let _ = raw.set_option_string("force-window", "yes");
    let _ = raw.set_option_string("osc", "no");
    let _ = raw.set_option_string("osd-bar", "no");
    let _ = raw.set_option_string("osd-level", "0");
    let _ = raw.set_option_string("input-default-bindings", "no");
    let _ = raw.set_option_string("input-vo-keyboard", "no");
    let _ = raw.set_option_string("gpu-shader-cache", "yes");
    let cache_dir = gpu_shader_cache_dir()
        .to_string_lossy()
        .replace('\\', "/");
    let _ = raw.set_option_string("gpu-shader-cache-dir", &cache_dir);
    let icc_dir = gpu_icc_cache_dir();
    let _ = std::fs::create_dir_all(&icc_dir);
    let icc_dir_str = icc_dir.to_string_lossy().replace('\\', "/");
    set_best_effort_option(&raw, "icc-cache-dir", &icc_dir_str);

    // Lightweight 1-iteration GPU deband (<0.2ms) so deband=yes never drops FPS
    let _ = raw.set_option_string("deband-iterations", "1");
    let _ = raw.set_option_string("deband-threshold", "35");
    let _ = raw.set_option_string("deband-range", "16");
    let _ = raw.set_option_string("deband-grain", "12");

    // Accurate HDR10 / Dolby Vision -> SDR tone-mapping locked to GPUI's SDR swapchain
    for (name, value) in hdr_to_sdr_options_for_vo(vo_name) {
        set_best_effort_option(&raw, name, value);
    }

    let _ = raw.request_log_messages("warn");
    raw.initialize()?;
    Ok(raw)
}

fn configure_mpv_options(raw: &RawMpv, cfg: &MpvInitConfig) -> Result<()> {
    configure_common_mpv_options(raw);

    if cfg.headless {
        raw.set_option_string("vo", "null")?;
        let _ = raw.set_option_string("ao", "null");
        let _ = raw.set_option_string("vid", "no");
        let _ = raw.set_option_string("force-window", "no");
        let _ = raw.set_option_string("osc", "no");
        let _ = raw.set_option_string("osd-bar", "no");
        let _ = raw.set_option_string("input-default-bindings", "no");
        let _ = raw.set_option_string("input-vo-keyboard", "no");
    } else {
        // Embedded software BGRA fallback via `vo=libmpv` — ZERO external MPV OS window!
        raw.set_option_string("vo", "libmpv")?;
        let _ = raw.set_option_string("hwdec", "auto-copy");
        let _ = raw.set_option_string("vid", "auto");
        let _ = raw.set_option_string("force-window", "no");
        let _ = raw.set_option_string("osc", "no");
        let _ = raw.set_option_string("osd-bar", "no");
        let _ = raw.set_option_string("osd-level", "0");
        let _ = raw.set_option_string("input-default-bindings", "no");
        let _ = raw.set_option_string("input-vo-keyboard", "no");
    }

    Ok(())
}

fn register_observed_properties(raw: &RawMpv) -> Result<()> {
    let props: &[(u64, &str, c_int)] = &[
        (OBS_PAUSE, "pause", MPV_FORMAT_FLAG),
        (OBS_IDLE_ACTIVE, "idle-active", MPV_FORMAT_FLAG),
        (OBS_EOF_REACHED, "eof-reached", MPV_FORMAT_FLAG),
        (OBS_PAUSED_FOR_CACHE, "paused-for-cache", MPV_FORMAT_FLAG),
        (OBS_CORE_IDLE, "core-idle", MPV_FORMAT_FLAG),
        (
            OBS_CACHE_BUFFERING_STATE,
            "cache-buffering-state",
            MPV_FORMAT_INT64,
        ),
        (OBS_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE),
        (OBS_DURATION, "duration", MPV_FORMAT_DOUBLE),
        (OBS_VOLUME, "volume", MPV_FORMAT_DOUBLE),
        (OBS_MUTE, "mute", MPV_FORMAT_FLAG),
        (OBS_SPEED, "speed", MPV_FORMAT_DOUBLE),
        (OBS_PANSCAN, "panscan", MPV_FORMAT_DOUBLE),
        (OBS_SUB_DELAY, "sub-delay", MPV_FORMAT_DOUBLE),
        (OBS_SUB_SCALE, "sub-scale", MPV_FORMAT_DOUBLE),
        (OBS_SUB_POS, "sub-pos", MPV_FORMAT_INT64),
        (OBS_SUB_VISIBILITY, "sub-visibility", MPV_FORMAT_FLAG),
        (OBS_SID, "sid", MPV_FORMAT_INT64),
        (OBS_SECONDARY_SID, "secondary-sid", MPV_FORMAT_INT64),
        (OBS_AID, "aid", MPV_FORMAT_INT64),
        (OBS_VIDEO_CODEC, "video-codec", MPV_FORMAT_STRING),
        (OBS_AUDIO_CODEC, "audio-codec-name", MPV_FORMAT_STRING),
        (OBS_WIDTH, "width", MPV_FORMAT_INT64),
        (OBS_HEIGHT, "height", MPV_FORMAT_INT64),
        (OBS_TRACK_LIST_COUNT, "track-list/count", MPV_FORMAT_INT64),
        (OBS_CHAPTER_LIST_COUNT, "chapter-list/count", MPV_FORMAT_INT64),
        (OBS_PATH, "path", MPV_FORMAT_STRING),
        (OBS_MEDIA_TITLE, "media-title", MPV_FORMAT_STRING),
        (OBS_ESTIMATED_VF_FPS, "estimated-vf-fps", MPV_FORMAT_DOUBLE),
        (OBS_CONTAINER_FPS, "container-fps", MPV_FORMAT_DOUBLE),
        (OBS_FRAME_DROP_COUNT, "frame-drop-count", MPV_FORMAT_INT64),
        (
            OBS_DECODER_FRAME_DROP_COUNT,
            "decoder-frame-drop-count",
            MPV_FORMAT_INT64,
        ),
        (OBS_HWDEC_CURRENT, "hwdec-current", MPV_FORMAT_STRING),
        (OBS_CURRENT_VO, "current-vo", MPV_FORMAT_STRING),
        (OBS_GLSL_SHADERS, "glsl-shaders", MPV_FORMAT_STRING),
        (OBS_AUDIO_DELAY, "audio-delay", MPV_FORMAT_DOUBLE),
        (OBS_CHAPTER, "chapter", MPV_FORMAT_INT64),
    ];

    for &(tag, name, fmt) in props {
        let _ = raw.observe_property(tag, name, fmt);
    }
    Ok(())
}

fn has_night_mode_af_raw(raw: &RawMpv) -> bool {
    raw.get_property_string("af")
        .ok()
        .flatten()
        .map(|af| af.contains(NIGHT_MODE_AF_LABEL))
        .unwrap_or(false)
}

fn apply_night_mode_af_raw(raw: &RawMpv, enabled: bool) -> Result<()> {
    let currently_present = has_night_mode_af_raw(raw);
    if enabled {
        if !currently_present {
            raw.command(&["af", "add", NIGHT_MODE_AF_SPEC])?;
        }
    } else if currently_present {
        raw.command(&["af", "remove", NIGHT_MODE_AF_LABEL])?;
    }
    Ok(())
}

fn apply_sub_style_raw(raw: &RawMpv, preset: SubStylePreset) -> Result<()> {
    let (color, back, border, shadow, bold, font, ass_override) = match preset {
        SubStylePreset::Netflix => (
            "#FFFFFF",
            "#00000000",
            "#000000E6",
            "#000000CC",
            true,
            "Segoe UI",
            "force",
        ),
        SubStylePreset::AppleGlass => (
            "#F5F5F7",
            "#0B0C10B8",
            "#00000000",
            "#00000066",
            false,
            "Segoe UI",
            "force",
        ),
        SubStylePreset::PrimeYellow => (
            "#FFD54F",
            "#00000099",
            "#000000E6",
            "#000000B3",
            true,
            "Arial",
            "force",
        ),
        SubStylePreset::Cinema => (
            "#EBEBF0",
            "#00000000",
            "#000000D9",
            "#00000099",
            false,
            "Trebuchet MS",
            "scale",
        ),
    };

    raw.set_property_string("sub-color", color)?;
    raw.set_property_string("sub-back-color", back)?;
    raw.set_property_string("sub-border-color", border)?;
    raw.set_property_string("sub-shadow-color", shadow)?;
    raw.set_property_flag("sub-bold", bold)?;
    raw.set_property_string("sub-font", font)?;
    raw.set_property_string("sub-ass-override", ass_override)?;
    Ok(())
}

fn apply_shader_profile_raw(
    raw: &RawMpv,
    profile: ShaderProfile,
    is_gpu: bool,
    vo_name: &str,
) -> Result<ShaderApplyResult> {
    let glsl_files = discover_shader_files(profile);
    let glsl_str = format_mpv_shader_list(&glsl_files);

    let _ = raw.set_property_string("glsl-shaders", &glsl_str);
    let _ = raw.set_property_f64("sharpen", 0.0);

    // Preserve dynamic HDR peak detection and high-fidelity tone-mapping across ALL profiles
    // so HDR10 / Dolby Vision streams NEVER crush into washed-out gray!
    let preferred_tm = preferred_tone_mapping_for_vo(vo_name);
    if raw.set_property_string("tone-mapping", preferred_tm).is_err() {
        let _ = raw.set_property_string("tone-mapping", "bt.2446a");
    }
    let _ = raw.set_property_flag("hdr-compute-peak", true);

    match profile {
        ShaderProfile::Off | ShaderProfile::Fast1080p => {
            let _ = raw.set_property_string("scale", "bilinear");
            let _ = raw.set_property_string("cscale", "bilinear");
            let _ = raw.set_property_string("dscale", "bilinear");
            let _ = raw.set_property_flag("deband", false);
        }
        ShaderProfile::Pure4kHdr | ShaderProfile::CinemaClarity | ShaderProfile::AnimeCrisp => {
            let _ = raw.set_property_string("scale", "spline36");
            let _ = raw.set_property_string("cscale", "spline36");
            let _ = raw.set_property_string("dscale", "mitchell");
            let _ = raw.set_property_flag("deband", true);
        }
    }

    Ok(ShaderApplyResult {
        profile,
        used_builtin_fallback: !is_gpu && profile.uses_glsl_shaders(),
        used_glsl_files: glsl_files,
    })
}

fn mutate_state_inner<F>(inner: &MpvControllerInner, f: F)
where
    F: FnOnce(&mut MpvState),
{
    let snapshot = {
        let mut guard = inner.state.write();
        f(&mut guard);
        guard.revision = guard.revision.wrapping_add(1);
        guard.clone()
    };
    let _ = inner.state_tx.send(snapshot);
}

fn mpv_event_loop(
    inner_weak: std::sync::Weak<MpvControllerInner>,
    session_id: u64,
    raw: Arc<RawMpv>,
    stop_flag: Arc<AtomicBool>,
) {
    while !stop_flag.load(Ordering::SeqCst) {
        // True 0Hz idle wait — woken immediately by `mpv_wakeup`, property updates,
        // command dispatch, or shutdown (`quit` + `mpv_wakeup`).
        let ev_ptr = raw.wait_event_raw(-1.0);
        if stop_flag.load(Ordering::SeqCst) {
            break;
        }
        if ev_ptr.is_null() {
            continue;
        }

        let Some(inner) = inner_weak.upgrade() else {
            break;
        };

        let ev = unsafe { &*ev_ptr };
        match ev.event_id {
            MPV_EVENT_NONE => continue,

            MPV_EVENT_SHUTDOWN => {
                // Clear session slot only if this session is still the active one, and
                // free `mpv_render_context` BEFORE `RawMpv` drops.
                let taken = {
                    let mut guard = inner.session.lock();
                    if guard.as_ref().map(|s| s.id) == Some(session_id) {
                        guard.take()
                    } else {
                        None
                    }
                };
                if let Some(mut sess) = taken {
                    if let Some(mut engine) = sess.render_engine.take() {
                        engine.shutdown();
                    }
                }
                inner.frame_sink.clear();
                mutate_state_inner(&inner, |s| {
                    s.initialized = false;
                    s.window_open = false;
                    s.playing = false;
                    s.first_frame_ready = false;
                    s.buffering = false;
                    s.idle = true;
                    s.active_url = None;
                    s.chapters.clear();
                    s.current_chapter = None;
                });
                let _ = inner.event_tx.send(MpvPlaybackEvent::WindowClosed);
                break;
            }

            MPV_EVENT_LOG_MESSAGE => {
                if !ev.data.is_null() {
                    let log_ev = unsafe { &*(ev.data as *const MpvEventLogMessage) };
                    let prefix = if log_ev.prefix.is_null() {
                        String::new()
                    } else {
                        unsafe { CStr::from_ptr(log_ev.prefix).to_string_lossy().into_owned() }
                    };
                    let level = if log_ev.level.is_null() {
                        String::new()
                    } else {
                        unsafe { CStr::from_ptr(log_ev.level).to_string_lossy().into_owned() }
                    };
                    let text = if log_ev.text.is_null() {
                        String::new()
                    } else {
                        unsafe { CStr::from_ptr(log_ev.text).to_string_lossy().into_owned() }
                    };
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        let p_low = prefix.to_ascii_lowercase();
                        let t_low = trimmed.to_ascii_lowercase();
                        let is_err_level = level == "error" || level == "fatal";
                        let is_shader_related = p_low.contains("gpu")
                            || p_low.contains("libplacebo")
                            || p_low.contains("shader")
                            || t_low.contains("shader")
                            || t_low.contains("glsl")
                            || t_low.contains("hook")
                            || t_low.contains("spirv")
                            || t_low.contains("hlsl")
                            || t_low.contains("compile");
                        let is_shader_warn_err = is_shader_related
                            && (t_low.contains("error")
                                || t_low.contains("failed")
                                || t_low.contains("syntax")
                                || t_low.contains("unknown directive"));
                        if (is_err_level && is_shader_related) || is_shader_warn_err {
                            let entry = format!("[{prefix}:{level}] {trimmed}");
                            log::error!("mpv-shader: {entry}");
                            let mut errs = inner.shader_errors.lock();
                            if errs.len() < 64 {
                                errs.push(entry);
                            }
                        }
                    }
                }
            }

            MPV_EVENT_START_FILE => {
                let start_entry_id = if !ev.data.is_null() {
                    unsafe { (*(ev.data as *const MpvEventStartFile)).playlist_entry_id }
                } else {
                    0
                };
                let mpv_path = raw.get_property_string("path").ok().flatten();
                let current_playlist_id = raw.get_property_i64("playlist/0/id").ok();
                let is_active = inner.playlist_tracker.lock().on_start_file(
                    start_entry_id,
                    mpv_path.clone(),
                    current_playlist_id,
                );
                if !is_active {
                    continue;
                }
                inner.telemetry_throttle.lock().reset_all();
                let _ = raw.set_property_f64("sub-delay", 0.0);
                let _ = raw.set_property_string("secondary-sid", "no");
                let url = mpv_path.or_else(|| inner.state.read().active_url.clone());
                mutate_state_inner(&inner, |s| {
                    s.buffering = true;
                    s.first_frame_ready = false;
                    s.eof_reached = false;
                    s.idle = false;
                    s.error = None;
                    s.sub_delay = 0.0;
                    s.tracks.clear();
                    s.active_sid = None;
                    s.secondary_sid = None;
                    s.active_aid = None;
                    s.video_fps = 0.0;
                    s.render_fps = 0.0;
                    s.dropped_frames = 0;
                    if let Some(u) = url.clone() {
                        s.active_url = Some(u);
                    }
                    s.recompute_playing();
                });
                let _ = inner.event_tx.send(MpvPlaybackEvent::StartFile { url });
            }

            MPV_EVENT_FILE_LOADED => {
                let duration = raw.get_property_f64("duration").unwrap_or(0.0);
                let time_pos_now = raw.get_property_f64("time-pos").unwrap_or(0.0);
                let core_idle_now = raw.get_property_flag("core-idle").unwrap_or(true);
                let paused_for_cache_now = raw.get_property_flag("paused-for-cache").unwrap_or(false);
                {
                    let mut th = inner.telemetry_throttle.lock();
                    th.reset_time_pos();
                    th.file_loaded_seen = true;
                    th.core_idle = core_idle_now;
                    th.paused_for_cache = paused_for_cache_now;
                }
                let width = raw.get_property_i64("width").unwrap_or(0);
                let height = raw.get_property_i64("height").unwrap_or(0);
                let video_codec = raw.get_property_string("video-codec").ok().flatten();
                let audio_codec = raw
                    .get_property_string("audio-codec-name")
                    .ok()
                    .flatten()
                    .or_else(|| raw.get_property_string("audio-codec").ok().flatten());
                let container_fps = raw.get_property_f64("container-fps").unwrap_or(0.0);
                let est_vf_fps = raw.get_property_f64("estimated-vf-fps").unwrap_or(0.0);
                let current_vo = raw.get_property_string("current-vo").ok().flatten();
                let hwdec_current = raw.get_property_string("hwdec-current").ok().flatten();
                let glsl_raw = raw.get_property_string("glsl-shaders").ok().flatten();
                let active_shaders = parse_active_shader_names(glsl_raw.as_deref());
                let tracks = raw.read_tracks();
                let chapters = raw.read_chapters();
                let current_chapter = raw
                    .get_property_i64("chapter")
                    .ok()
                    .filter(|&idx| idx >= 0)
                    .map(|idx| idx as usize);
                let url = raw
                    .get_property_string("path")
                    .ok()
                    .flatten()
                    .or_else(|| inner.state.read().active_url.clone());

                mutate_state_inner(&inner, |s| {
                    s.buffering = paused_for_cache_now;
                    s.idle = false;
                    s.eof_reached = false;
                    s.error = None;
                    if duration > 0.0 {
                        s.duration = duration;
                    }
                    if time_pos_now.is_finite() && time_pos_now > s.time_pos {
                        s.time_pos = time_pos_now;
                    }
                    if width > 0 {
                        s.width = width;
                    }
                    if height > 0 {
                        s.height = height;
                    }
                    if video_codec.is_some() {
                        s.video_codec = video_codec;
                    }
                    if audio_codec.is_some() {
                        s.audio_codec = audio_codec;
                    }
                    if container_fps.is_finite() && container_fps > 0.0 {
                        s.video_fps = container_fps;
                    } else if est_vf_fps.is_finite() && est_vf_fps > 0.0 {
                        s.video_fps = est_vf_fps;
                    }
                    if est_vf_fps.is_finite() && est_vf_fps > 0.0 {
                        s.render_fps = est_vf_fps;
                    }
                    if let Some(vo) = current_vo {
                        s.vo_backend = vo;
                    }
                    if let Some(hw) = hwdec_current {
                        s.hwdec_active = hw;
                    }
                    if !active_shaders.is_empty() || !s.shader_profile.uses_glsl_shaders() {
                        s.active_shader_names = active_shaders;
                    }
                    s.tracks = tracks.clone();
                    s.chapters = chapters;
                    s.current_chapter = current_chapter;
                    if !s.first_frame_ready
                        && evaluate_first_frame_ready(
                            s.time_pos,
                            true,
                            core_idle_now,
                            paused_for_cache_now,
                            s.width,
                            s.duration,
                        )
                    {
                        s.first_frame_ready = true;
                    }
                    s.recompute_playing();
                });

                let _ = inner.event_tx.send(MpvPlaybackEvent::FileLoaded {
                    url,
                    duration,
                    width,
                    height,
                });
                let _ = inner.event_tx.send(MpvPlaybackEvent::TracksUpdated(tracks));
            }

            MPV_EVENT_VIDEO_RECONFIG | MPV_EVENT_PLAYBACK_RESTART => {
                let current_vo = raw.get_property_string("current-vo").ok().flatten();
                let hwdec_current = raw.get_property_string("hwdec-current").ok().flatten();
                let est_vf_fps = raw.get_property_f64("estimated-vf-fps").unwrap_or(0.0);
                let container_fps = raw.get_property_f64("container-fps").unwrap_or(0.0);
                let core_idle_now = raw.get_property_flag("core-idle").unwrap_or(true);
                let paused_for_cache_now = raw.get_property_flag("paused-for-cache").unwrap_or(false);
                let width_now = raw.get_property_i64("width").unwrap_or(0);
                let height_now = raw.get_property_i64("height").unwrap_or(0);
                let file_loaded_seen = {
                    let mut th = inner.telemetry_throttle.lock();
                    th.core_idle = core_idle_now;
                    th.paused_for_cache = paused_for_cache_now;
                    th.file_loaded_seen
                };
                mutate_state_inner(&inner, |s| {
                    s.buffering = paused_for_cache_now;
                    if width_now > 0 {
                        s.width = width_now;
                    }
                    if height_now > 0 {
                        s.height = height_now;
                    }
                    if let Some(vo) = current_vo {
                        s.vo_backend = vo;
                    }
                    if let Some(hw) = hwdec_current {
                        s.hwdec_active = hw;
                    }
                    if container_fps.is_finite() && container_fps > 0.0 {
                        s.video_fps = container_fps;
                    } else if est_vf_fps.is_finite() && est_vf_fps > 0.0 && s.video_fps <= 0.0 {
                        s.video_fps = est_vf_fps;
                    }
                    if est_vf_fps.is_finite() && est_vf_fps > 0.0 {
                        s.render_fps = est_vf_fps;
                    }
                    if !s.first_frame_ready
                        && evaluate_first_frame_ready(
                            s.time_pos,
                            file_loaded_seen,
                            core_idle_now,
                            paused_for_cache_now,
                            s.width,
                            s.duration,
                        )
                    {
                        s.first_frame_ready = true;
                    }
                    s.recompute_playing();
                });
            }

            MPV_EVENT_SEEK => {
                inner.telemetry_throttle.lock().reset_time_pos();
            }

            MPV_EVENT_END_FILE => {
                let (reason, err_code, end_entry_id) = if !ev.data.is_null() {
                    let end = unsafe { &*(ev.data as *const MpvEventEndFile) };
                    (end.reason, end.error, end.playlist_entry_id)
                } else {
                    (MPV_END_FILE_REASON_STOP, MPV_ERROR_SUCCESS, 0)
                };

                // Ignore stale `END_FILE` events from a superseded/dying earlier candidate
                // so failover never aborts and blacklists a healthy backup stream.
                let Some(entry_url) = inner
                    .playlist_tracker
                    .lock()
                    .accept_end_file(end_entry_id, reason)
                else {
                    continue;
                };

                let url = entry_url.or_else(|| inner.state.read().active_url.clone());
                match reason {
                    MPV_END_FILE_REASON_ERROR => {
                        inner.telemetry_throttle.lock().reset_readiness();
                        let msg = if err_code < 0 {
                            raw.lib().error_string(err_code)
                        } else {
                            "failed to open media stream".to_string()
                        };
                        mutate_state_inner(&inner, |s| {
                            s.playing = false;
                            s.first_frame_ready = false;
                            s.buffering = false;
                            s.error = Some(msg.clone());
                        });
                        let _ = inner.event_tx.send(MpvPlaybackEvent::PlaybackError {
                            url,
                            reason: msg,
                        });
                    }
                    MPV_END_FILE_REASON_EOF => {
                        mutate_state_inner(&inner, |s| {
                            s.eof_reached = true;
                            s.playing = false;
                            s.buffering = false;
                        });
                        let _ = inner.event_tx.send(MpvPlaybackEvent::EndOfFile { url });
                    }
                    _ => {
                        mutate_state_inner(&inner, |s| {
                            s.playing = false;
                            s.buffering = false;
                        });
                    }
                }
            }

            MPV_EVENT_PROPERTY_CHANGE => {
                if ev.data.is_null() {
                    continue;
                }
                let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                handle_property_change(&inner, &raw, ev.reply_userdata, prop);
            }

            _ => {}
        }
    }
}

fn read_prop_flag(prop: &MpvEventProperty) -> Option<bool> {
    if prop.format == MPV_FORMAT_FLAG && !prop.data.is_null() {
        Some(unsafe { *(prop.data as *const c_int) != 0 })
    } else {
        None
    }
}

fn read_prop_i64(prop: &MpvEventProperty) -> Option<i64> {
    if prop.format == MPV_FORMAT_INT64 && !prop.data.is_null() {
        Some(unsafe { *(prop.data as *const i64) })
    } else {
        None
    }
}

fn read_prop_f64(prop: &MpvEventProperty) -> Option<f64> {
    if prop.format == MPV_FORMAT_DOUBLE && !prop.data.is_null() {
        let v = unsafe { *(prop.data as *const f64) };
        if v.is_finite() {
            Some(v)
        } else {
            None
        }
    } else {
        None
    }
}

fn read_prop_string(prop: &MpvEventProperty) -> Option<String> {
    if prop.format == MPV_FORMAT_STRING && !prop.data.is_null() {
        // NOTE: For MPV_FORMAT_STRING in mpv_event_property, `data` is `char**`.
        let c_str_ptr = unsafe { *(prop.data as *const *const c_char) };
        if c_str_ptr.is_null() {
            None
        } else {
            let s = unsafe { CStr::from_ptr(c_str_ptr).to_string_lossy().into_owned() };
            if s.is_empty() {
                None
            } else {
                Some(s)
            }
        }
    } else {
        None
    }
}

fn handle_property_change(
    inner: &MpvControllerInner,
    raw: &RawMpv,
    tag: u64,
    prop: &MpvEventProperty,
) {
    match tag {
        OBS_PAUSE => {
            if let Some(v) = read_prop_flag(prop) {
                mutate_state_inner(inner, |s| {
                    s.paused = v;
                    s.recompute_playing();
                });
            }
        }
        OBS_IDLE_ACTIVE => {
            if let Some(v) = read_prop_flag(prop) {
                mutate_state_inner(inner, |s| {
                    s.idle = v;
                    s.recompute_playing();
                });
            }
        }
        OBS_EOF_REACHED => {
            if let Some(v) = read_prop_flag(prop) {
                mutate_state_inner(inner, |s| {
                    s.eof_reached = v;
                    s.recompute_playing();
                });
            }
        }
        OBS_PAUSED_FOR_CACHE => {
            if let Some(v) = read_prop_flag(prop) {
                let (file_loaded_seen, core_idle) = {
                    let mut th = inner.telemetry_throttle.lock();
                    th.paused_for_cache = v;
                    (th.file_loaded_seen, th.core_idle)
                };
                mutate_state_inner(inner, |s| {
                    s.buffering = v;
                    if !s.first_frame_ready
                        && evaluate_first_frame_ready(
                            s.time_pos,
                            file_loaded_seen,
                            core_idle,
                            v,
                            s.width,
                            s.duration,
                        )
                    {
                        s.first_frame_ready = true;
                    }
                });
            }
        }
        OBS_CORE_IDLE => {
            if let Some(core_idle) = read_prop_flag(prop) {
                let (file_loaded_seen, paused_for_cache) = {
                    let mut th = inner.telemetry_throttle.lock();
                    th.core_idle = core_idle;
                    (th.file_loaded_seen, th.paused_for_cache)
                };
                mutate_state_inner(inner, |s| {
                    if !core_idle {
                        s.buffering = false;
                        s.idle = false;
                    }
                    if !s.first_frame_ready
                        && evaluate_first_frame_ready(
                            s.time_pos,
                            file_loaded_seen,
                            core_idle,
                            paused_for_cache,
                            s.width,
                            s.duration,
                        )
                    {
                        s.first_frame_ready = true;
                    }
                    s.recompute_playing();
                });
            }
        }
        OBS_CACHE_BUFFERING_STATE => {
            if let Some(v) = read_prop_i64(prop) {
                mutate_state_inner(inner, |s| {
                    s.cache_buffering_state = v.clamp(0, 100);
                });
            }
        }
        OBS_TIME_POS => {
            if let Some(v) = read_prop_f64(prop) {
                let clamped = v.max(0.0);
                let needs_first_frame_flip =
                    clamped > 0.05 && !inner.state.read().first_frame_ready;
                let (should_emit, file_loaded_seen, core_idle, paused_for_cache) = {
                    let mut th = inner.telemetry_throttle.lock();
                    let emit = needs_first_frame_flip
                        || th.last_time_pos_sent < 0.0
                        || (clamped - th.last_time_pos_sent).abs() >= 0.25
                        || th.last_time_pos_at.elapsed() >= Duration::from_millis(250);
                    if emit {
                        th.last_time_pos_sent = clamped;
                        th.last_time_pos_at = Instant::now();
                    }
                    (emit, th.file_loaded_seen, th.core_idle, th.paused_for_cache)
                };
                if should_emit {
                    mutate_state_inner(inner, |s| {
                        s.time_pos = clamped;
                        if !s.first_frame_ready
                            && evaluate_first_frame_ready(
                                clamped,
                                file_loaded_seen,
                                core_idle,
                                paused_for_cache,
                                s.width,
                                s.duration,
                            )
                        {
                            s.first_frame_ready = true;
                        }
                    });
                }
            }
        }
        OBS_DURATION => {
            if let Some(v) = read_prop_f64(prop) {
                let (file_loaded_seen, core_idle, paused_for_cache) = {
                    let th = inner.telemetry_throttle.lock();
                    (th.file_loaded_seen, th.core_idle, th.paused_for_cache)
                };
                mutate_state_inner(inner, |s| {
                    s.duration = v.max(0.0);
                    if !s.first_frame_ready
                        && evaluate_first_frame_ready(
                            s.time_pos,
                            file_loaded_seen,
                            core_idle,
                            paused_for_cache,
                            s.width,
                            s.duration,
                        )
                    {
                        s.first_frame_ready = true;
                    }
                });
            }
        }
        OBS_VOLUME => {
            if let Some(v) = read_prop_f64(prop) {
                mutate_state_inner(inner, |s| {
                    s.volume = v.clamp(0.0, 200.0);
                });
            }
        }
        OBS_MUTE => {
            if let Some(v) = read_prop_flag(prop) {
                mutate_state_inner(inner, |s| {
                    s.muted = v;
                });
            }
        }
        OBS_SPEED => {
            if let Some(v) = read_prop_f64(prop) {
                mutate_state_inner(inner, |s| {
                    s.speed = v;
                });
            }
        }
        OBS_PANSCAN => {
            if let Some(v) = read_prop_f64(prop) {
                mutate_state_inner(inner, |s| {
                    s.panscan = v;
                });
            }
        }
        OBS_SUB_DELAY => {
            if let Some(v) = read_prop_f64(prop) {
                mutate_state_inner(inner, |s| {
                    s.sub_delay = v;
                });
            }
        }
        OBS_SUB_SCALE => {
            if let Some(v) = read_prop_f64(prop) {
                mutate_state_inner(inner, |s| {
                    s.sub_scale = v;
                });
            }
        }
        OBS_SUB_POS => {
            if let Some(v) = read_prop_i64(prop) {
                mutate_state_inner(inner, |s| {
                    s.sub_pos = v;
                });
            }
        }
        OBS_SUB_VISIBILITY => {
            if let Some(v) = read_prop_flag(prop) {
                mutate_state_inner(inner, |s| {
                    s.sub_visibility = v;
                });
            }
        }
        OBS_SID => {
            let sid = read_prop_i64(prop);
            mutate_state_inner(inner, |s| {
                s.active_sid = sid;
            });
        }
        OBS_SECONDARY_SID => {
            let sid = read_prop_i64(prop);
            mutate_state_inner(inner, |s| {
                s.secondary_sid = sid;
            });
        }
        OBS_AID => {
            let aid = read_prop_i64(prop);
            mutate_state_inner(inner, |s| {
                s.active_aid = aid;
            });
        }
        OBS_VIDEO_CODEC => {
            let codec = read_prop_string(prop);
            mutate_state_inner(inner, |s| {
                s.video_codec = codec;
            });
        }
        OBS_AUDIO_CODEC => {
            let codec = read_prop_string(prop);
            mutate_state_inner(inner, |s| {
                s.audio_codec = codec;
            });
        }
        OBS_WIDTH => {
            if let Some(v) = read_prop_i64(prop) {
                let (file_loaded_seen, core_idle, paused_for_cache) = {
                    let th = inner.telemetry_throttle.lock();
                    (th.file_loaded_seen, th.core_idle, th.paused_for_cache)
                };
                mutate_state_inner(inner, |s| {
                    s.width = v;
                    if !s.first_frame_ready
                        && evaluate_first_frame_ready(
                            s.time_pos,
                            file_loaded_seen,
                            core_idle,
                            paused_for_cache,
                            s.width,
                            s.duration,
                        )
                    {
                        s.first_frame_ready = true;
                    }
                });
            }
        }
        OBS_HEIGHT => {
            if let Some(v) = read_prop_i64(prop) {
                mutate_state_inner(inner, |s| {
                    s.height = v;
                });
            }
        }
        OBS_TRACK_LIST_COUNT => {
            let tracks = raw.read_tracks();
            mutate_state_inner(inner, |s| {
                s.tracks = tracks.clone();
            });
            let _ = inner.event_tx.send(MpvPlaybackEvent::TracksUpdated(tracks));
        }
        OBS_CHAPTER_LIST_COUNT => {
            let chapters = raw.read_chapters();
            mutate_state_inner(inner, |s| {
                s.chapters = chapters;
            });
        }
        OBS_PATH => {
            let path = read_prop_string(prop);
            mutate_state_inner(inner, |s| {
                if path.is_some() {
                    s.active_url = path;
                }
                s.recompute_playing();
            });
        }
        OBS_MEDIA_TITLE => {
            if let Some(title) = read_prop_string(prop) {
                mutate_state_inner(inner, |s| {
                    s.media_title = Some(title);
                });
            }
        }
        OBS_ESTIMATED_VF_FPS => {
            if let Some(v) = read_prop_f64(prop) {
                let fps = v.max(0.0);
                let should_emit = {
                    let mut th = inner.telemetry_throttle.lock();
                    let first_valid = th.last_fps_sent <= 0.0 && fps > 0.0;
                    let significant = (fps - th.last_fps_sent).abs() >= 0.8
                        && th.last_fps_at.elapsed() >= Duration::from_millis(250);
                    let periodic = th.last_fps_at.elapsed() >= Duration::from_millis(500);
                    if first_valid || significant || periodic {
                        th.last_fps_sent = fps;
                        th.last_fps_at = Instant::now();
                        true
                    } else {
                        false
                    }
                };
                if should_emit {
                    mutate_state_inner(inner, |s| {
                        s.render_fps = fps;
                        if s.video_fps <= 0.0 && fps > 0.0 {
                            s.video_fps = fps;
                        }
                    });
                }
            }
        }
        OBS_CONTAINER_FPS => {
            if let Some(v) = read_prop_f64(prop) {
                if v > 0.0 {
                    mutate_state_inner(inner, |s| {
                        s.video_fps = v;
                    });
                }
            }
        }
        OBS_FRAME_DROP_COUNT => {
            if let Some(v) = read_prop_i64(prop) {
                let total = {
                    let mut th = inner.telemetry_throttle.lock();
                    th.vo_dropped = v.max(0);
                    th.vo_dropped + th.decoder_dropped
                };
                mutate_state_inner(inner, |s| {
                    s.dropped_frames = total;
                });
            }
        }
        OBS_DECODER_FRAME_DROP_COUNT => {
            if let Some(v) = read_prop_i64(prop) {
                let total = {
                    let mut th = inner.telemetry_throttle.lock();
                    th.decoder_dropped = v.max(0);
                    th.vo_dropped + th.decoder_dropped
                };
                mutate_state_inner(inner, |s| {
                    s.dropped_frames = total;
                });
            }
        }
        OBS_HWDEC_CURRENT => {
            let hw = read_prop_string(prop).unwrap_or_else(|| "no".to_string());
            mutate_state_inner(inner, |s| {
                s.hwdec_active = hw;
            });
        }
        OBS_CURRENT_VO => {
            if let Some(vo) = read_prop_string(prop) {
                mutate_state_inner(inner, |s| {
                    s.vo_backend = vo;
                });
            }
        }
        OBS_GLSL_SHADERS => {
            let raw_val = read_prop_string(prop);
            let names = parse_active_shader_names(raw_val.as_deref());
            mutate_state_inner(inner, |s| {
                s.active_shader_names = names;
            });
        }
        OBS_AUDIO_DELAY => {
            if let Some(v) = read_prop_f64(prop) {
                mutate_state_inner(inner, |s| {
                    s.audio_delay = v.clamp(-5.0, 5.0);
                });
            }
        }
        OBS_CHAPTER => {
            let chapter = read_prop_i64(prop)
                .filter(|&idx| idx >= 0)
                .map(|idx| idx as usize);
            mutate_state_inner(inner, |s| {
                s.current_chapter = chapter;
            });
        }
        _ => {}
    }
}

// ============================================================================
// Unit & Live Windows DLL Verification Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn should_skip_libmpv_in_ci() -> bool {
        discover_libmpv_path().is_none() && std::env::var_os("CI").is_some()
    }

    #[test]
    fn discovers_libmpv_dll_on_this_machine() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let candidates = libmpv_search_candidates();
        assert!(!candidates.is_empty(), "search candidates must not be empty");
        let found = discover_libmpv_path();
        assert!(
            found.is_some(),
            "expected libmpv-2.dll to be discovered on this Windows machine (checked {} paths)",
            candidates.len()
        );
        let path = found.unwrap();
        assert!(path.is_file(), "discovered libmpv path must exist on disk");
    }

    #[test]
    fn binds_all_symbols_and_runs_mpv_lifecycle() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let lib = MpvLib::load_default().expect("libmpv-2.dll should load cleanly via libloading");
        let (maj, min) = lib.api_version();
        assert!(maj >= 2, "expected libmpv API v2+, got {maj}.{min}");
        assert_eq!(lib.error_string(MPV_ERROR_SUCCESS), "success");
        assert_eq!(lib.event_name(MPV_EVENT_FILE_LOADED), "file-loaded");

        let raw = RawMpv::create(Arc::clone(&lib)).expect("mpv_create should succeed");
        raw.set_option_string("vo", "null").expect("vo=null");
        raw.set_option_string("ao", "null").expect("ao=null");
        raw.set_option_string("vid", "no").expect("vid=no");
        raw.set_option_string("volume-max", "200")
            .expect("volume-max=200");
        raw.set_option_string("keep-open", "yes")
            .expect("keep-open=yes");
        raw.set_option_string("sub-auto", "no")
            .expect("sub-auto=no");
        raw.initialize().expect("mpv_initialize should succeed");

        // Verify typed property set/get round-trips (DOUBLE, INT64, FLAG, STRING)
        raw.set_property_f64("volume", 165.0)
            .expect("set volume 165%");
        let vol = raw.get_property_f64("volume").expect("get volume");
        assert!((vol - 165.0).abs() < 0.01, "expected volume 165.0, got {vol}");

        raw.set_property_f64("speed", 1.25).expect("set speed");
        let speed = raw.get_property_f64("speed").expect("get speed");
        assert!((speed - 1.25).abs() < 0.01);

        raw.set_property_i64("sub-pos", 88).expect("set sub-pos");
        assert_eq!(raw.get_property_i64("sub-pos").expect("get sub-pos"), 88);

        raw.set_property_flag("pause", true).expect("set pause");
        assert!(raw.get_property_flag("pause").expect("get pause"));

        raw.set_property_string("sub-color", "#FFD54F")
            .expect("set sub-color");
        assert!(raw
            .get_property_string("sub-color")
            .expect("get sub-color")
            .is_some());

        // Drop invokes mpv_terminate_destroy cleanly
        drop(raw);
    }

    #[test]
    fn headless_controller_applies_controls_presets_and_shaders() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::headless());
        assert!(ctrl.is_dll_available());
        ctrl.ensure_session()
            .expect("headless MpvController session should initialize");

        ctrl.set_volume(180.0).expect("set_volume");
        ctrl.set_speed(1.5).expect("set_speed");
        ctrl.set_panscan(0.5).expect("set_panscan");
        ctrl.set_sub_delay(-0.75).expect("set_sub_delay");
        ctrl.set_sub_scale(1.2).expect("set_sub_scale");
        ctrl.set_sub_pos(90).expect("set_sub_pos");
        ctrl.apply_sub_style(SubStylePreset::AppleGlass)
            .expect("apply_sub_style");

        let shader_res = ctrl
            .apply_shader_profile(ShaderProfile::CinemaClarity)
            .expect("apply_shader_profile CinemaClarity");
        assert_eq!(shader_res.profile, ShaderProfile::CinemaClarity);
        assert_eq!(shader_res.used_glsl_files.len(), 2);

        let fast_res = ctrl
            .apply_shader_profile(ShaderProfile::Fast1080p)
            .expect("apply_shader_profile Fast1080p");
        assert_eq!(fast_res.profile, ShaderProfile::Fast1080p);
        assert_eq!(fast_res.used_glsl_files.len(), 1);

        let off_res = ctrl
            .apply_shader_profile(ShaderProfile::Off)
            .expect("apply_shader_profile Off");
        assert_eq!(off_res.profile, ShaderProfile::Off);
        assert!(off_res.used_glsl_files.is_empty());

        let state = ctrl.state();
        assert!(state.initialized);
        assert!((state.volume - 180.0).abs() < 0.01);
        assert!((state.speed - 1.5).abs() < 0.01);
        assert!((state.panscan - 0.5).abs() < 0.01);
        assert!((state.sub_delay - (-0.75)).abs() < 0.01);
        assert!((state.sub_scale - 1.2).abs() < 0.01);
        assert_eq!(state.sub_pos, 90);
        assert_eq!(state.sub_style, SubStylePreset::AppleGlass);
        assert!(state.api_version.is_some());

        ctrl.shutdown();
        assert!(!ctrl.state().initialized);
    }

    #[test]
    fn shader_profile_recommendation_matches_content_rules() {
        assert_eq!(
            recommend_shader_profile(true, 1920, 1080, false),
            ShaderProfile::AnimeCrisp
        );
        // 4K / HDR / DV animation or anime MUST select Pure4kHdr ahead of AnimeCrisp!
        assert_eq!(
            recommend_shader_profile(true, 3840, 2160, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile(true, 1920, 1080, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile(false, 3840, 2160, false),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile(false, 1920, 1080, true),
            ShaderProfile::Pure4kHdr
        );
        assert_eq!(
            recommend_shader_profile(false, 1920, 1080, false),
            ShaderProfile::CinemaClarity
        );
    }

    #[test]
    fn hdr_tone_mapping_audio_downmix_user_agent_reset_and_live_telemetry_work_cleanly() {
        // 1. HDR-to-SDR option contract for gpu-next vs legacy gpu
        assert_eq!(preferred_tone_mapping_for_vo("gpu-next"), "spline");
        assert_eq!(preferred_tone_mapping_for_vo("gpu"), "bt.2446a");
        let gpu_next_hdr = hdr_to_sdr_options_for_vo("gpu-next");
        assert!(gpu_next_hdr.contains(&("target-colorspace-hint", "no")));
        assert!(gpu_next_hdr.contains(&("gamut-mapping-mode", "perceptual")));
        assert!(gpu_next_hdr.contains(&("tone-mapping", "spline")));
        assert!(gpu_next_hdr.contains(&("hdr-compute-peak", "yes")));
        assert!(gpu_next_hdr.contains(&("allow-delayed-peak-detect", "yes")));
        assert!(gpu_next_hdr.contains(&("hdr-peak-percentile", "99.995")));
        assert!(gpu_next_hdr.contains(&("dither-depth", "auto")));

        let gpu_legacy_hdr = hdr_to_sdr_options_for_vo("gpu");
        assert!(gpu_legacy_hdr.contains(&("tone-mapping", "bt.2446a")));

        // 2. Audio 5.1 -> 2.0 downmix contract (ad-lavc-downmix=no MUST pair with audio-normalize-downmix=yes)
        assert!(MPV_AUDIO_FIDELITY_OPTIONS.contains(&("audio-channels", "auto-safe")));
        assert!(MPV_AUDIO_FIDELITY_OPTIONS.contains(&("ad-lavc-downmix", "no")));
        assert!(MPV_AUDIO_FIDELITY_OPTIONS.contains(&("audio-normalize-downmix", "yes")));
        assert!(MPV_AUDIO_FIDELITY_OPTIONS.contains(&("audio-pitch-correction", "yes")));

        // 3. Pure HTTP header extraction always resets missing/blank User-Agent to "libmpv"
        let (ua_none, ref_none, fields_none) = extract_stream_http_headers(None);
        assert_eq!(ua_none, DEFAULT_MPV_USER_AGENT);
        assert_eq!(ref_none, "");
        assert_eq!(fields_none, "");

        let mut custom = BTreeMap::new();
        custom.insert("User-Agent".to_string(), "CustomAddon/1.0".to_string());
        custom.insert("Referer".to_string(), "https://addon.example/".to_string());
        custom.insert("X-Token".to_string(), "abc123".to_string());
        let (ua_custom, ref_custom, fields_custom) = extract_stream_http_headers(Some(&custom));
        assert_eq!(ua_custom, "CustomAddon/1.0");
        assert_eq!(ref_custom, "https://addon.example/");
        assert_eq!(fields_custom, "X-Token: abc123");

        let mut blank_ua = BTreeMap::new();
        blank_ua.insert("User-Agent".to_string(), "   ".to_string());
        let (ua_blank, _, _) = extract_stream_http_headers(Some(&blank_ua));
        assert_eq!(ua_blank, DEFAULT_MPV_USER_AGENT);

        // 4. Live libmpv verification (audio options, HDR preservation across all 5 shader profiles,
        //    user-agent reset across streams, and on-demand LivePlaybackTelemetry!)
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::headless());
        // Before session init, query_live_telemetry returns zeroed Default with 0 cost
        assert_eq!(ctrl.query_live_telemetry(), LivePlaybackTelemetry::default());

        ctrl.ensure_session().expect("headless init");
        let raw = ctrl.current_raw().expect("active raw");

        assert_eq!(
            raw.get_property_string("audio-channels")
                .ok()
                .flatten()
                .as_deref(),
            Some("auto-safe")
        );
        assert_eq!(
            raw.get_property_flag("ad-lavc-downmix").ok(),
            Some(false)
        );
        assert_eq!(
            raw.get_property_flag("audio-normalize-downmix").ok(),
            Some(true)
        );
        assert_eq!(
            raw.get_property_flag("audio-pitch-correction").ok(),
            Some(true)
        );

        // Switching across ALL 5 shader profiles MUST keep hdr-compute-peak=true and spline/bt.2446a!
        for &profile in ShaderProfile::all() {
            ctrl.apply_shader_profile(profile)
                .expect("apply_shader_profile");
            assert_eq!(
                raw.get_property_flag("hdr-compute-peak").ok(),
                Some(true),
                "hdr-compute-peak must NEVER be disabled for {profile:?}"
            );
            let tm = raw
                .get_property_string("tone-mapping")
                .ok()
                .flatten()
                .unwrap_or_default();
            assert!(
                tm == "spline" || tm == "bt.2446a",
                "tone-mapping must stay spline or bt.2446a for {profile:?}, got '{tm}'"
            );
        }

        // Setting a custom User-Agent then omitting it on the next stream resets user-agent -> "libmpv"
        apply_stream_http_headers(&raw, Some(&custom));
        assert_eq!(
            raw.get_property_string("user-agent")
                .ok()
                .flatten()
                .as_deref(),
            Some("CustomAddon/1.0")
        );
        apply_stream_http_headers(&raw, None);
        assert_eq!(
            raw.get_property_string("user-agent")
                .ok()
                .flatten()
                .as_deref(),
            Some(DEFAULT_MPV_USER_AGENT)
        );
        assert_eq!(
            raw.get_property_string("referrer")
                .ok()
                .flatten()
                .as_deref()
                .unwrap_or(""),
            ""
        );

        // query_live_telemetry succeeds cleanly on a live session without crashing
        let telem = ctrl.query_live_telemetry();
        assert!(telem.demuxer_cache_duration >= 0.0);
        assert!(telem.cache_speed_bps >= 0.0);
        assert!(telem.display_fps >= 0.0);
        assert!(telem.video_bitrate_bps >= 0.0);

        ctrl.shutdown();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn gpu_direct_surface_compiles_all_bundled_shaders_with_zero_errors_high_fps_and_visible_transform() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        extern "system" {
            fn FindWindowA(lp_class_name: *const c_char, lp_window_name: *const c_char) -> *mut c_void;
            fn IsWindowVisible(hwnd: *mut c_void) -> c_int;
            fn GetWindowLongW(hwnd: *mut c_void, n_index: c_int) -> i32;
        }
        const GWL_STYLE: c_int = -16;
        const GWL_EXSTYLE: c_int = -20;
        const WS_CAPTION: u32 = 0x00C0_0000;
        const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
        const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

        let ctrl = MpvController::new();
        let vid_hwnd = ctrl
            .attach_standalone_gpu_host(1280, 720)
            .expect("attach standalone hidden GPU VideoHost");
        assert_ne!(vid_hwnd, 0);
        assert!(ctrl.is_gpu_direct_surface());

        // Verify the behind-HUD VideoHost has ZERO titlebar, ZERO taskbar icon, and stays hidden
        unsafe {
            let hwnd = vid_hwnd as *mut c_void;
            assert_eq!(IsWindowVisible(hwnd), 0, "standalone GPU VideoHost must remain hidden");
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            assert_eq!(style & WS_CAPTION, 0, "VideoHost must never have a titlebar (WS_CAPTION)");
            assert_ne!(ex_style & WS_EX_TOOLWINDOW, 0, "VideoHost must have WS_EX_TOOLWINDOW (no taskbar)");
            assert_ne!(ex_style & WS_EX_NOACTIVATE, 0, "VideoHost must have WS_EX_NOACTIVATE");
        }

        // Start live 1080p 60fps playback on real vo=gpu-next (d3d11)
        ctrl.play_url(
            "av://lavfi:testsrc2=size=1920x1080:rate=60:duration=30",
            Some("GPU Shader & FPS Benchmark"),
        )
        .expect("start 1080p 60fps GPU playback");

        // Wait until video loads and starts rendering live frames
        let load_deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let st = ctrl.state();
            if !st.buffering && st.width >= 1920 && st.render_fps > 10.0 {
                break;
            }
            assert!(
                Instant::now() < load_deadline,
                "timed out waiting for GPU playback telemetry: {:?}",
                st
            );
            thread::sleep(Duration::from_millis(50));
        }

        // Verify ZERO external top-level 'mpv' window exists
        unsafe {
            let ext_mpv = FindWindowA(b"mpv\0".as_ptr() as *const c_char, std::ptr::null());
            assert!(
                ext_mpv.is_null(),
                "ZERO external top-level 'mpv' window may exist in GPU direct mode"
            );
        }

        let init_state = ctrl.state();
        assert!(init_state.gpu_direct_surface, "must be running on direct GPU surface");
        assert!(
            init_state.vo_backend == "gpu-next" || init_state.vo_backend == "gpu",
            "expected hardware GPU VO (gpu-next or gpu), got '{}'",
            init_state.vo_backend
        );

        let shot_dir = std::env::temp_dir().join(format!(
            "aether-gpu-shader-test-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&shot_dir);

        // Exercise ALL 5 shader profiles live and verify 0 compile errors & real FPS stability
        for profile in ShaderProfile::all().iter().copied() {
            ctrl.clear_shader_compile_errors();
            let res = ctrl
                .apply_shader_profile(profile)
                .unwrap_or_else(|e| panic!("apply_shader_profile({profile:?}) failed: {e}"));
            assert_eq!(res.profile, profile);
            assert!(!res.used_builtin_fallback, "real GPU mode must not use SW fallback");
            assert_eq!(
                res.used_glsl_files.len(),
                profile.shader_filenames().len(),
                "unexpected GLSL shader file count for {profile:?}"
            );

            // Let GPU compile & render ~450ms of live 1080p 60fps frames
            thread::sleep(Duration::from_millis(450));

            let errors = ctrl.shader_compile_errors();
            assert!(
                errors.is_empty(),
                "libmpv reported shader compile/load errors for {profile:?}: {errors:?}"
            );

            let st = ctrl.state();
            assert_eq!(st.shader_profile, profile);
            let expected_names: Vec<String> = profile
                .shader_filenames()
                .iter()
                .map(|s| (*s).to_string())
                .collect();
            assert_eq!(
                st.active_shader_names, expected_names,
                "MpvState::active_shader_names mismatch for {profile:?}"
            );
            assert!(
                st.render_fps >= 45.0,
                "FPS collapsed under {profile:?}! Expected >= 45.0 fps on 1080p60, got {:.2} fps (vo={}, dropped={})",
                st.render_fps,
                st.vo_backend,
                st.dropped_frames
            );
            println!(
                "GPU_BENCH profile={profile:?} vo={} render_fps={:.2} dropped={} shaders={:?}",
                st.vo_backend, st.render_fps, st.dropped_frames, st.active_shader_names
            );
        }

        // Deterministic pixel-difference proof on an exact paused frame:
        // proves ALL 3 bundled GLSL shaders (`CinemaClarity`, `AnimeCrisp`, `Fast1080p`)
        // execute on the GPU and visibly transform pixels vs `Off`.
        ctrl.set_paused(true).expect("pause for deterministic shader pixel comparison");
        thread::sleep(Duration::from_millis(120));

        let capture_paused = |profile: ShaderProfile, name: &str| -> image::RgbImage {
            ctrl.apply_shader_profile(profile)
                .unwrap_or_else(|e| panic!("apply_shader_profile({profile:?}) failed: {e}"));
            thread::sleep(Duration::from_millis(180));
            let p = shot_dir.join(format!("paused_{name}.png"));
            ctrl.capture_window_screenshot(&p)
                .unwrap_or_else(|e| panic!("capture_window_screenshot({profile:?}) failed: {e}"));
            image::open(&p)
                .unwrap_or_else(|e| panic!("open screenshot for {profile:?} failed: {e}"))
                .to_rgb8()
        };

        let img_off = capture_paused(ShaderProfile::Off, "off");
        let img_cinema = capture_paused(ShaderProfile::CinemaClarity, "cinema");
        let img_anime = capture_paused(ShaderProfile::AnimeCrisp, "anime");
        let img_fast = capture_paused(ShaderProfile::Fast1080p, "fast");

        assert_eq!(img_off.dimensions(), img_cinema.dimensions());
        assert_eq!(img_off.dimensions(), img_anime.dimensions());
        assert_eq!(img_off.dimensions(), img_fast.dimensions());

        let diff_pixels = |a: &image::RgbImage, b: &image::RgbImage| -> usize {
            a.pixels()
                .zip(b.pixels())
                .filter(|(p1, p2)| {
                    p1[0].abs_diff(p2[0]) >= 3
                        || p1[1].abs_diff(p2[1]) >= 3
                        || p1[2].abs_diff(p2[2]) >= 3
                })
                .count()
        };

        let cinema_changed = diff_pixels(&img_off, &img_cinema);
        let anime_changed = diff_pixels(&img_off, &img_anime);
        let fast_changed = diff_pixels(&img_off, &img_fast);
        println!(
            "GPU_SHADER_DIFF cinema_vs_off={cinema_changed}px anime_vs_off={anime_changed}px fast_cas_vs_off={fast_changed}px (total={}px)",
            (img_off.width() as usize) * (img_off.height() as usize)
        );
        assert!(
            cinema_changed > 5_000,
            "CinemaClarity GLSL shader must visibly transform pixels vs Off (changed={cinema_changed})"
        );
        assert!(
            anime_changed > 5_000,
            "AnimeCrisp GLSL shader must visibly transform pixels vs Off (changed={anime_changed})"
        );
        assert!(
            fast_changed > 5_000,
            "Fast1080p CAS GLSL shader must visibly transform pixels vs Off (changed={fast_changed})"
        );
        assert!(
            ctrl.shader_compile_errors().is_empty(),
            "zero libmpv shader compile errors allowed: {:?}",
            ctrl.shader_compile_errors()
        );

        let _ = std::fs::remove_dir_all(&shot_dir);

        // Verify crash-free shutdown & clean respawn on the SAME VideoHost
        ctrl.shutdown();
        assert!(!ctrl.state().initialized);

        ctrl.play_url(
            "av://lavfi:testsrc2=size=1280x720:rate=60:duration=10",
            Some("GPU Respawn Check"),
        )
        .expect("respawn on same GPU VideoHost");
        let respawn_deadline = Instant::now() + Duration::from_secs(6);
        loop {
            let st = ctrl.state();
            if !st.buffering && st.width >= 1280 {
                break;
            }
            assert!(Instant::now() < respawn_deadline, "timed out waiting for GPU respawn");
            thread::sleep(Duration::from_millis(50));
        }
        assert!(ctrl.shader_compile_errors().is_empty());

        ctrl.detach_host_window();
        assert!(!ctrl.is_gpu_direct_surface());
    }

    #[test]
    fn controller_supports_shutdown_and_clean_respawn() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::headless());
        ctrl.ensure_session().expect("first init");
        assert!(ctrl.state().initialized);

        ctrl.set_volume(135.0).expect("volume persists across respawn");
        ctrl.apply_sub_style(SubStylePreset::PrimeYellow)
            .expect("prime yellow preset");
        ctrl.apply_sub_style(SubStylePreset::Cinema)
            .expect("cinema preset");
        ctrl.apply_sub_style(SubStylePreset::Netflix)
            .expect("netflix preset");

        let new_delay = ctrl.adjust_sub_delay(0.25).expect("adjust sub delay");
        assert!((new_delay - 0.25).abs() < 0.001);
        let vis = ctrl.toggle_sub_visibility().expect("toggle sub visibility");
        assert!(!vis);
        ctrl.set_secondary_sub(None)
            .expect("clear secondary-sid cleanly");

        ctrl.shutdown();
        assert!(!ctrl.state().initialized);

        // Respawning restores persisted user preferences automatically
        ctrl.ensure_session().expect("second init after shutdown");
        let st = ctrl.state();
        assert!(st.initialized);
        assert!((st.volume - 135.0).abs() < 0.01);
        assert_eq!(st.sub_style, SubStylePreset::Netflix);

        ctrl.shutdown();
    }

    #[test]
    fn failover_advances_and_exhausts_on_invalid_local_candidates() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::headless());
        ctrl.ensure_session().expect("headless init");
        let mut ev_rx = ctrl.subscribe_events();

        let candidates = vec![
            FailoverCandidate::new(
                r"C:\__aether_nonexistent_test_stream_1__.mkv",
                "4K Primary",
            ),
            FailoverCandidate::new(
                r"C:\__aether_nonexistent_test_stream_2__.mkv",
                "1080p Backup",
            ),
        ];

        ctrl.start_with_failover(candidates, 5)
            .expect("start_with_failover");

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_switch = false;
        let mut saw_exhausted = false;
        while Instant::now() < deadline && (!saw_switch || !saw_exhausted) {
            match ev_rx.try_recv() {
                Ok(MpvPlaybackEvent::FailoverSwitching {
                    from_index,
                    to_index,
                    label,
                    ..
                }) => {
                    assert_eq!(from_index, 0);
                    assert_eq!(to_index, 1);
                    assert_eq!(label, "1080p Backup");
                    saw_switch = true;
                }
                Ok(MpvPlaybackEvent::FailoverExhausted { .. }) => {
                    saw_exhausted = true;
                }
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }

        assert!(saw_switch, "expected FailoverSwitching from candidate 0 -> 1");
        assert!(saw_exhausted, "expected FailoverExhausted after both failed");
        let st = ctrl.state();
        assert!(st.failover.exhausted);
        assert!(st.error.is_some());

        ctrl.shutdown();
    }

    #[test]
    fn formats_playback_timestamps_cleanly() {
        assert_eq!(format_playback_time(0.0), "00:00");
        assert_eq!(format_playback_time(-5.0), "00:00");
        assert_eq!(format_playback_time(65.9), "01:05");
        assert_eq!(format_playback_time(3661.0), "1:01:01");
    }

    #[test]
    fn stream_tuning_options_apply_cleanly_on_headless_session() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        assert_eq!(MPV_STREAM_TUNING_OPTIONS.len(), 11);
        // Guard against forbidden options that fail or corrupt playback on API 2.7
        for &(name, val) in MPV_STREAM_TUNING_OPTIONS {
            assert_ne!(name, "demuxer-lavf-o-add");
            assert_ne!(name, "vd-lavc-fast");
            assert!(!val.contains("nobuffer"));
        }

        // Verify remote HTTP vs localhost P2P `stream-lavf-o` selection
        assert!(is_remote_http_stream_url("https://cdn.debrid.example/movie.mkv"));
        assert!(is_remote_http_stream_url("http://stream.example.com:8080/video.mp4"));
        assert!(!is_remote_http_stream_url("http://127.0.0.1:11470/abcdef/0"));
        assert!(!is_remote_http_stream_url("http://localhost:11470/abcdef/0"));
        assert!(!is_remote_http_stream_url("http://[::1]:11470/abcdef/0"));
        assert!(!is_remote_http_stream_url(r"C:\Movies\local.mkv"));
        assert!(!is_remote_http_stream_url("av://lavfi:testsrc2=duration=5"));
        assert!(stream_lavf_o_for_url("https://cdn.debrid.example/movie.mkv")
            .contains("multiple_requests=1"));
        assert!(!stream_lavf_o_for_url("http://127.0.0.1:11470/abcdef/0")
            .contains("multiple_requests=1"));
        assert!(MPV_STREAM_LAVF_O_BASE.contains("reconnect_on_network_error=1"));
        assert!(MPV_STREAM_LAVF_O_BASE.contains("reconnect_on_http_error=5xx"));

        // Verify `gpu_icc_cache_dir` sits beside `shader-cache` in the same parent dir
        assert_eq!(gpu_icc_cache_dir().parent(), gpu_shader_cache_dir().parent());
        assert_eq!(
            gpu_icc_cache_dir().file_name().and_then(|n| n.to_str()),
            Some("icc-cache")
        );

        let ctrl = MpvController::with_config(MpvInitConfig::headless());
        assert!(!ctrl.is_initialized());
        ctrl.ensure_session()
            .expect("headless init with stream tuning options");
        assert!(ctrl.is_initialized());

        let raw = ctrl
            .inner
            .session
            .lock()
            .as_ref()
            .expect("active session")
            .raw
            .clone();

        assert_eq!(
            raw.get_property_string("hr-seek")
                .ok()
                .flatten()
                .as_deref(),
            Some("yes")
        );
        assert_eq!(
            raw.get_property_string("hr-seek-framedrop")
                .ok()
                .flatten()
                .as_deref(),
            Some("yes")
        );
        assert_eq!(
            raw.get_property_string("cache-pause-initial")
                .ok()
                .flatten()
                .as_deref(),
            Some("yes")
        );
        assert_eq!(
            raw.get_property_string("demuxer-thread")
                .ok()
                .flatten()
                .as_deref(),
            Some("yes")
        );
        assert_eq!(
            raw.get_property_string("initial-audio-sync")
                .ok()
                .flatten()
                .as_deref(),
            Some("yes")
        );
        assert_eq!(
            raw.get_property_string("hwdec-codecs")
                .ok()
                .flatten()
                .as_deref(),
            Some("all")
        );
        assert_eq!(
            raw.get_property_string("load-scripts")
                .ok()
                .flatten()
                .as_deref(),
            Some("no")
        );
        assert_eq!(
            raw.get_property_string("audio-client-name")
                .ok()
                .flatten()
                .as_deref(),
            Some("AetherPlayer")
        );
        if let Ok(Some(readahead)) = raw.get_property_string("demuxer-readahead-secs") {
            let secs: f64 = readahead.parse().unwrap_or(0.0);
            assert!(
                (secs - 30.0).abs() < 0.01,
                "expected 30s readahead, got {readahead}"
            );
        }
        if let Ok(Some(wait)) = raw.get_property_string("cache-pause-wait") {
            let secs: f64 = wait.parse().unwrap_or(0.0);
            assert!(
                (secs - 0.5).abs() < 0.01,
                "expected 0.5s cache-pause-wait, got {wait}"
            );
        }
        if let Ok(Some(timeout)) = raw.get_property_string("network-timeout") {
            let secs: f64 = timeout.parse().unwrap_or(0.0);
            assert!(
                (secs - 12.0).abs() < 0.01,
                "expected 12s network-timeout, got {timeout}"
            );
        }
        if let Ok(Some(probesize)) = raw.get_property_string("demuxer-lavf-probesize") {
            let bytes: i64 = probesize.parse().unwrap_or(0);
            assert_eq!(bytes, 2_000_000, "expected 2000000 probesize, got {probesize}");
        }
        if let Ok(Some(analyzedur)) = raw.get_property_string("demuxer-lavf-analyzeduration") {
            let secs: f64 = analyzedur.parse().unwrap_or(0.0);
            assert!(
                (secs - 1.5).abs() < 0.01,
                "expected 1.5s analyzeduration, got {analyzedur}"
            );
        }
        // Verify runtime `stream-lavf-o` property update succeeds with `multiple_requests=1`
        raw.set_property_string("stream-lavf-o", MPV_STREAM_LAVF_O_REMOTE_HTTP)
            .expect("runtime stream-lavf-o with multiple_requests=1 must succeed");

        ctrl.shutdown();
        assert!(!ctrl.is_initialized());
    }

    #[test]
    fn first_frame_ready_predicate_and_adaptive_failover_timeouts_are_exact() {
        // Header-only FileLoaded stuck at 0:00 (core_idle or paused_for_cache) MUST be false
        assert!(!evaluate_first_frame_ready(0.0, true, true, false, 1920, 3600.0));
        assert!(!evaluate_first_frame_ready(0.0, true, false, true, 1920, 3600.0));
        assert!(!evaluate_first_frame_ready(0.04, false, false, false, 1920, 3600.0));
        assert!(!evaluate_first_frame_ready(0.0, true, false, false, 0, 3600.0));
        assert!(!evaluate_first_frame_ready(0.0, true, false, false, 1920, 0.0));

        // Real playback progress (> 0.05s) OR active decoded video frame flips true
        assert!(evaluate_first_frame_ready(0.06, false, true, true, 0, 0.0));
        assert!(evaluate_first_frame_ready(0.0, true, false, false, 1920, 3600.0));

        // Adaptive per-candidate timeouts: 5s HTTP, 9s local P2P (127.0.0.1:11470 / localhost:11470)
        assert!(!is_local_p2p_stream_url("https://cdn.example/movie.mp4"));
        assert!(is_local_p2p_stream_url("http://127.0.0.1:11470/abcdef/0"));
        assert!(is_local_p2p_stream_url("http://localhost:11470/abcdef/0"));
        assert_eq!(
            adaptive_candidate_timeout("https://cdn.example/movie.mp4", 14),
            Duration::from_secs(5)
        );
        assert_eq!(
            adaptive_candidate_timeout("http://127.0.0.1:11470/abcdef/0", 14),
            Duration::from_secs(9)
        );
        assert_eq!(
            adaptive_candidate_timeout("http://localhost:11470/abcdef/0", 0),
            Duration::from_secs(9)
        );
        assert_eq!(
            adaptive_candidate_timeout("http://127.0.0.1:11470/abcdef/0", 3),
            Duration::from_secs(3)
        );
    }

    #[test]
    fn failover_recovers_from_stalled_http_candidate_to_live_first_frame() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        use std::io::Read;
        use std::net::TcpListener;

        // Spawn a stalled HTTP server that accepts TCP and holds the socket open without bytes
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind stall listener");
        let stall_addr = listener.local_addr().unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_server);
        let server_thread = thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            let mut held_sockets = Vec::new();
            while !stop_clone.load(Ordering::SeqCst) {
                if let Ok((mut sock, _)) = listener.accept() {
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut buf = [0u8; 256];
                    let _ = sock.read(&mut buf);
                    held_sockets.push(sock);
                }
                thread::sleep(Duration::from_millis(25));
            }
            drop(held_sockets);
        });

        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());
        ctrl.ensure_session().expect("software_embedded init");
        let mut ev_rx = ctrl.subscribe_events();

        let candidates = vec![
            FailoverCandidate::new(format!("http://{stall_addr}/stalled.mkv"), "Stalled #1"),
            FailoverCandidate::new(
                "av://lavfi:testsrc2=size=320x180:rate=30:duration=10",
                "Working #2",
            ),
            FailoverCandidate::new("http://127.0.0.1:1/unused3.mkv", "Backup #3"),
            FailoverCandidate::new("http://127.0.0.1:1/unused4.mkv", "Backup #4"),
            FailoverCandidate::new("http://127.0.0.1:1/unused5.mkv", "Backup #5"),
            FailoverCandidate::new("http://127.0.0.1:1/truncated6.mkv", "Truncated #6"),
        ];

        // Candidate #1 stalls -> must time out in 2s (NOT exit early on playing) and switch to #2
        ctrl.start_with_failover(candidates, 2)
            .expect("start_with_failover");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut saw_switch = false;
        let mut ready_on_second = false;
        while Instant::now() < deadline && (!saw_switch || !ready_on_second) {
            match ev_rx.try_recv() {
                Ok(MpvPlaybackEvent::FailoverSwitching {
                    from_index,
                    to_index,
                    label,
                    ..
                }) => {
                    assert_eq!(from_index, 0);
                    assert_eq!(to_index, 1);
                    assert_eq!(label, "Working #2");
                    saw_switch = true;
                }
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => {
                    let st = ctrl.state();
                    assert_eq!(
                        st.failover.total_candidates, FAILOVER_MAX_CANDIDATES,
                        "failover must cap candidates to 5"
                    );
                    if saw_switch
                        && st.first_frame_ready
                        && !st.failover.active
                        && !st.failover.exhausted
                        && st.failover.current_index == 1
                    {
                        ready_on_second = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(30));
                }
                Err(_) => break,
            }
        }

        stop_server.store(true, Ordering::SeqCst);
        let _ = server_thread.join();

        assert!(saw_switch, "stalled candidate #1 must trigger FailoverSwitching to #2");
        assert!(
            ready_on_second,
            "candidate #2 must reach first_frame_ready == true and complete failover: {:?}",
            ctrl.state()
        );

        ctrl.shutdown();
    }

    #[test]
    fn progressive_add_or_reload_subtitle_creates_zero_duplicates() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());
        ctrl.ensure_session().expect("software_embedded init");
        let mut ev_rx = ctrl.subscribe_events();
        ctrl.play_url(
            "av://lavfi:testsrc2=size=320x180:rate=10:duration=600",
            Some("Sub Reload Test"),
        )
        .expect("start lavfi stream");

        let deadline = Instant::now() + Duration::from_secs(8);
        let mut loaded = false;
        while Instant::now() < deadline && !loaded {
            match ev_rx.try_recv() {
                Ok(MpvPlaybackEvent::FileLoaded { .. }) => loaded = true,
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => {
                    let st = ctrl.state();
                    if !st.idle && st.width > 0 {
                        loaded = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }
        assert!(loaded, "timed out waiting for lavfi FileLoaded: {:?}", ctrl.state());
        let _ = ctrl.set_paused(true);

        let dir = std::env::temp_dir().join(format!(
            "aether-mpv-sub-reload-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let partial_vtt = dir.join("ai_partial.vtt");
        let final_vtt = dir.join("ai_final.vtt");

        std::fs::write(
            &partial_vtt,
            "WEBVTT\n\n00:00:00.500 --> 00:00:03.000\nKısmi satır 1\n\n",
        )
        .unwrap();

        let partial_str = partial_vtt.to_string_lossy().to_string();
        let sid1 = ctrl
            .add_or_reload_subtitle(&partial_str, None, true, Some("AI Türkçe"), Some("tr"))
            .expect("initial add_or_reload_subtitle")
            .expect("expected new sid");

        let sub_tracks_after_add = ctrl.state().subtitle_tracks().len();
        assert_eq!(sub_tracks_after_add, 1);

        // Verify title & lang were applied and ff_index field is present on MpvTrack
        let added_track = ctrl
            .state()
            .tracks
            .into_iter()
            .find(|t| t.track_type == "sub" && t.id == sid1)
            .expect("added subtitle track present");
        assert_eq!(added_track.title.as_deref(), Some("AI Türkçe"));
        assert_eq!(added_track.lang.as_deref(), Some("tr"));
        assert!(added_track.external);

        // Update same partial file on disk and reload in place -> MUST keep same sid & 0 duplicates
        std::fs::write(
            &partial_vtt,
            "WEBVTT\n\n00:00:00.500 --> 00:00:03.000\nGüncel satır 1\n\n00:00:03.500 --> 00:00:06.000\nGüncel satır 2\n\n",
        )
        .unwrap();
        let sid2 = ctrl
            .add_or_reload_subtitle(&partial_str, Some(sid1), true, Some("AI Türkçe"), Some("tr"))
            .expect("in-place reload_subtitle")
            .expect("expected existing sid");
        assert_eq!(sid2, sid1, "reloading same path must reuse exact sid");
        assert_eq!(
            ctrl.state().subtitle_tracks().len(),
            1,
            "in-place reload must not create duplicate tracks"
        );

        // Transition from partial file to final cached file -> replaces cleanly with 0 duplicates
        std::fs::write(
            &final_vtt,
            "WEBVTT\n\n00:00:00.500 --> 00:00:03.000\nFinal satır 1\n\n",
        )
        .unwrap();
        let final_str = final_vtt.to_string_lossy().to_string();
        let sid3 = ctrl
            .add_or_reload_subtitle(&final_str, Some(sid2), true, Some("AI Türkçe"), Some("tr"))
            .expect("final swap add_or_reload_subtitle");
        assert!(sid3.is_some());
        assert_eq!(
            ctrl.state().subtitle_tracks().len(),
            1,
            "swapping partial -> final must leave exactly 1 subtitle track"
        );

        ctrl.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn chapter_at_time_and_navigation_helpers_handle_boundaries_and_3s_rule() {
        assert!(chapter_at_time(&[], 10.0).is_none());

        let chapters = vec![
            MpvChapter {
                title: "Açılış".to_string(),
                time: 10.0,
            },
            MpvChapter {
                title: "Çatışma".to_string(),
                time: 120.0,
            },
            MpvChapter {
                title: "Final".to_string(),
                time: 300.0,
            },
        ];

        assert!(chapter_at_time(&chapters, f64::NAN).is_none());
        assert!(chapter_at_time(&chapters, 5.0).is_none());
        // Within +0.05s tolerance
        assert_eq!(chapter_at_time(&chapters, 9.96).map(|(i, _)| i), Some(0));
        assert_eq!(chapter_at_time(&chapters, 119.96).map(|(i, _)| i), Some(1));
        assert_eq!(
            chapter_at_time(&chapters, 250.0).map(|(i, c)| (i, c.title.as_str())),
            Some((1, "Çatışma"))
        );
        assert_eq!(chapter_at_time(&chapters, 999.0).map(|(i, _)| i), Some(2));

        // Smart prev_chapter: > 3.0s into chapter restarts current chapter; <= 3.0s goes to idx-1
        assert_eq!(resolve_prev_chapter_index(&chapters, 125.0, Some(1)), Some(1));
        assert_eq!(resolve_prev_chapter_index(&chapters, 122.5, Some(1)), Some(0));
        assert_eq!(resolve_prev_chapter_index(&chapters, 11.0, Some(0)), Some(0));
        assert_eq!(resolve_prev_chapter_index(&[], 10.0, None), None);

        // next_chapter: advances sequentially and stops cleanly on last chapter
        assert_eq!(resolve_next_chapter_index(&chapters, 2.0, None), Some(0));
        assert_eq!(resolve_next_chapter_index(&chapters, 50.0, Some(0)), Some(1));
        assert_eq!(resolve_next_chapter_index(&chapters, 150.0, Some(1)), Some(2));
        assert_eq!(resolve_next_chapter_index(&chapters, 350.0, Some(2)), None);
        assert_eq!(resolve_next_chapter_index(&[], 10.0, None), None);
    }

    #[test]
    fn build_screenshot_path_sanitizes_windows_chars_preserves_turkish_and_guards_collisions() {
        assert_eq!(ScreenshotMode::Video.as_mpv_arg(), "video");
        assert_eq!(ScreenshotMode::Subtitles.as_mpv_arg(), "subtitles");

        let dir = std::env::temp_dir().join(format!(
            "aether-mpv-shot-path-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create temp screenshot test dir");

        let p1 = build_screenshot_path_in_dir(
            &dir,
            "Şöhret: Güneş / <Bölüm 1>? * \"Çığlık\"",
            3723.9,
        );
        assert_eq!(
            p1.file_name().and_then(|n| n.to_str()),
            Some("Şöhret_Güneş_Bölüm_1_Çığlık_01-02-03.png")
        );

        // Collision guard creates _2 and _3 suffixes without overwriting existing files
        std::fs::write(&p1, b"png1").unwrap();
        let p2 = build_screenshot_path_in_dir(
            &dir,
            "Şöhret: Güneş / <Bölüm 1>? * \"Çığlık\"",
            3723.2,
        );
        assert_eq!(
            p2.file_name().and_then(|n| n.to_str()),
            Some("Şöhret_Güneş_Bölüm_1_Çığlık_01-02-03_2.png")
        );

        std::fs::write(&p2, b"png2").unwrap();
        let p3 = build_screenshot_path_in_dir(
            &dir,
            "Şöhret: Güneş / <Bölüm 1>? * \"Çığlık\"",
            3723.0,
        );
        assert_eq!(
            p3.file_name().and_then(|n| n.to_str()),
            Some("Şöhret_Güneş_Bölüm_1_Çığlık_01-02-03_3.png")
        );

        // Windows reserved device names & empty titles
        let reserved = build_screenshot_path_in_dir(&dir, "CON", 0.0);
        assert_eq!(
            reserved.file_name().and_then(|n| n.to_str()),
            Some("CON_clip_00-00-00.png")
        );
        let fallback = build_screenshot_path_in_dir(&dir, "   :/\\*?   ", -10.0);
        assert_eq!(
            fallback.file_name().and_then(|n| n.to_str()),
            Some("AetherPlayer_00-00-00.png")
        );

        // Public builder returns a `.png` inside an existing directory
        let live_path = build_screenshot_path("Kış Uykusu", 65.0);
        assert_eq!(live_path.extension().and_then(|e| e.to_str()), Some("png"));
        assert!(live_path.parent().map(|p| p.is_dir()).unwrap_or(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_screenshot_sw_fallback_encodes_synthetic_bgra_frame_to_valid_png() {
        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());
        let frame = ctrl.publish_synthetic_frame(320, 180);
        assert_eq!((frame.width, frame.height), (320, 180));
        assert!(!ctrl.is_gpu_direct_surface());

        let dir = std::env::temp_dir().join(format!(
            "aether-mpv-sw-shot-{}",
            uuid::Uuid::new_v4()
        ));
        let out_path = dir.join("Şöhret_SW_00-00-01.png");

        ctrl.capture_screenshot(&out_path, ScreenshotMode::Video)
            .expect("SW fallback screenshot must encode PNG cleanly");

        let decoded = image::open(&out_path)
            .expect("saved SW PNG must decode cleanly")
            .to_rgb8();
        assert_eq!(decoded.dimensions(), (320, 180));

        // Bar index 5 (Netflix Red #E50914) sits around x = 5.5/7 * 320 ~= 251, y = 20:
        // verifies BGRA -> RGB channel order is exact (high R, low G, low B).
        let red_px = decoded.get_pixel(251, 20);
        assert!(
            red_px[0] > 180 && red_px[1] < 30 && red_px[2] < 40,
            "expected Netflix Red pixel (high R, low G/B) after BGRA->RGB conversion, got {:?}",
            red_px
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn night_mode_drc_and_audio_delay_apply_idempotently_and_reset_on_stream_change() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::headless());
        ctrl.ensure_session().expect("headless init");

        // Idempotent Night Mode DRC ON (calling twice must succeed with zero duplicates/errors)
        ctrl.set_night_mode_audio(true).expect("enable night mode 1");
        ctrl.set_night_mode_audio(true).expect("enable night mode 2");
        assert!(ctrl.state().night_mode_audio);
        {
            let raw = ctrl.current_raw().expect("active raw");
            let af = raw.get_property_string("af").ok().flatten().unwrap_or_default();
            assert!(
                af.contains(NIGHT_MODE_AF_LABEL),
                "expected {NIGHT_MODE_AF_LABEL} in mpv af property, got '{af}'"
            );
            assert_eq!(
                af.matches(NIGHT_MODE_AF_LABEL).count(),
                1,
                "idempotent enable must not duplicate {NIGHT_MODE_AF_LABEL}: '{af}'"
            );
        }

        // Idempotent Night Mode DRC OFF (calling twice must succeed cleanly)
        ctrl.set_night_mode_audio(false).expect("disable night mode 1");
        ctrl.set_night_mode_audio(false).expect("disable night mode 2");
        assert!(!ctrl.state().night_mode_audio);
        {
            let raw = ctrl.current_raw().expect("active raw");
            let af = raw.get_property_string("af").ok().flatten().unwrap_or_default();
            assert!(
                !af.contains(NIGHT_MODE_AF_LABEL),
                "expected {NIGHT_MODE_AF_LABEL} removed from af, got '{af}'"
            );
        }

        // Toggle ON and verify persistence across shutdown + respawn
        assert!(ctrl.toggle_night_mode_audio().expect("toggle night mode on"));
        ctrl.shutdown();
        ctrl.ensure_session().expect("respawn restores night_mode_audio");
        assert!(ctrl.state().night_mode_audio);
        {
            let raw = ctrl.current_raw().expect("respawned raw");
            let af = raw.get_property_string("af").ok().flatten().unwrap_or_default();
            assert!(
                af.contains(NIGHT_MODE_AF_LABEL),
                "respawned session must restore {NIGHT_MODE_AF_LABEL}, got '{af}'"
            );
        }

        // Audio delay clamping, stepping, and libmpv round-trip
        ctrl.set_audio_delay(0.15).expect("set audio delay +0.15s");
        assert!((ctrl.state().audio_delay - 0.15).abs() < 0.001);
        let stepped = ctrl
            .adjust_audio_delay(-0.05)
            .expect("adjust audio delay -0.05s");
        assert!((stepped - 0.10).abs() < 0.001);
        {
            let raw = ctrl.current_raw().expect("active raw");
            let live_delay = raw.get_property_f64("audio-delay").expect("get audio-delay");
            assert!(
                (live_delay - 0.10).abs() < 0.005,
                "expected libmpv audio-delay ~0.10, got {live_delay}"
            );
        }

        ctrl.set_audio_delay(99.0).expect("clamp high");
        assert!((ctrl.state().audio_delay - 5.0).abs() < 0.001);
        ctrl.set_audio_delay(-99.0).expect("clamp low");
        assert!((ctrl.state().audio_delay - (-5.0)).abs() < 0.001);

        // stop() resets audio-delay to 0.0 and current_chapter to None while preserving night_mode_audio
        ctrl.stop().expect("stop resets audio delay");
        let after_stop = ctrl.state();
        assert!((after_stop.audio_delay).abs() < 0.001);
        assert_eq!(after_stop.current_chapter, None);
        assert!(after_stop.night_mode_audio);
        {
            let raw = ctrl.current_raw().expect("active raw");
            let live_delay = raw.get_property_f64("audio-delay").expect("get audio-delay after stop");
            assert!(live_delay.abs() < 0.005);
        }

        ctrl.shutdown();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn live_gpu_capture_screenshot_supports_video_subtitles_and_turkish_paths() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::new();
        let _vid_hwnd = ctrl
            .attach_standalone_gpu_host(640, 360)
            .expect("attach standalone hidden GPU VideoHost");

        ctrl.play_url(
            "av://lavfi:testsrc2=size=640x360:rate=30:duration=10",
            Some("Şöhret Güneş"),
        )
        .expect("start lavfi GPU playback");

        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let st = ctrl.state();
            if !st.buffering && st.width >= 640 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for GPU playback before screenshot: {:?}",
                st
            );
            thread::sleep(Duration::from_millis(40));
        }

        ctrl.set_paused(true).expect("pause before screenshot");
        thread::sleep(Duration::from_millis(100));

        let dir = std::env::temp_dir().join(format!(
            "aether-mpv-gpu-shot-{}",
            uuid::Uuid::new_v4()
        ));
        let video_path = build_screenshot_path_in_dir(&dir, "Şöhret: Güneş", 62.0);
        let sub_path = dir.join("Şöhret_Güneş_00-01-02_subs.png");

        ctrl.capture_screenshot(&video_path, ScreenshotMode::Video)
            .expect("GPU capture_screenshot(Video) must succeed");
        ctrl.capture_screenshot(&sub_path, ScreenshotMode::Subtitles)
            .expect("GPU capture_screenshot(Subtitles) must succeed");

        let img_video = image::open(&video_path)
            .expect("open video screenshot PNG")
            .to_rgb8();
        let img_sub = image::open(&sub_path)
            .expect("open subtitles screenshot PNG")
            .to_rgb8();
        assert_eq!(img_video.dimensions(), (640, 360));
        assert_eq!(img_sub.dimensions(), (640, 360));

        ctrl.detach_host_window();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_stream_watchdog_times_out_and_flips_exhausted_without_hanging() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        use std::io::Read;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind single stall listener");
        let stall_addr = listener.local_addr().unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_server);
        let server_thread = thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            let mut held_sockets = Vec::new();
            while !stop_clone.load(Ordering::SeqCst) {
                if let Ok((mut sock, _)) = listener.accept() {
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut buf = [0u8; 256];
                    let _ = sock.read(&mut buf);
                    held_sockets.push(sock);
                }
                thread::sleep(Duration::from_millis(25));
            }
            drop(held_sockets);
        });

        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());
        ctrl.ensure_session().expect("software_embedded init");
        let mut ev_rx = ctrl.subscribe_events();

        ctrl.start_with_failover(
            vec![FailoverCandidate::new(
                format!("http://{stall_addr}/single_hang.mkv"),
                "Single Dead Stream",
            )],
            1,
        )
        .expect("single-stream start_with_failover");

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_exhausted = false;
        while Instant::now() < deadline && !saw_exhausted {
            match ev_rx.try_recv() {
                Ok(MpvPlaybackEvent::FailoverExhausted { .. }) => {
                    saw_exhausted = true;
                }
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => {
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }

        stop_server.store(true, Ordering::SeqCst);
        let _ = server_thread.join();

        assert!(
            saw_exhausted,
            "single stalled stream MUST time out and emit FailoverExhausted: {:?}",
            ctrl.state()
        );
        let st = ctrl.state();
        assert_eq!(st.failover.total_candidates, 1);
        assert!(st.failover.exhausted);
        assert!(!st.failover.active);
        assert!(st.error.is_some());

        ctrl.shutdown();
    }

    #[test]
    fn skip_current_failover_candidate_immediately_advances_to_next_candidate() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        use std::io::Read;
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind skip stall listener");
        let stall_addr = listener.local_addr().unwrap();
        let stop_server = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_server);
        let server_thread = thread::spawn(move || {
            let _ = listener.set_nonblocking(true);
            let mut held_sockets = Vec::new();
            while !stop_clone.load(Ordering::SeqCst) {
                if let Ok((mut sock, _)) = listener.accept() {
                    let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
                    let mut buf = [0u8; 256];
                    let _ = sock.read(&mut buf);
                    held_sockets.push(sock);
                }
                thread::sleep(Duration::from_millis(25));
            }
            drop(held_sockets);
        });

        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());
        ctrl.ensure_session().expect("software_embedded init");
        let mut ev_rx = ctrl.subscribe_events();

        // Give a long timeout (5s) so only an immediate skip can switch within ~1s
        let candidates = vec![
            FailoverCandidate::new(format!("http://{stall_addr}/slow1.mkv"), "Slow #1"),
            FailoverCandidate::new(
                "av://lavfi:testsrc2=size=320x180:rate=30:duration=10",
                "Working #2",
            ),
        ];
        let started = Instant::now();
        ctrl.start_with_failover(candidates, 5)
            .expect("start_with_failover for skip");

        thread::sleep(Duration::from_millis(150));
        ctrl.skip_current_failover_candidate();

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_switch_at: Option<Duration> = None;
        let mut ready = false;
        while Instant::now() < deadline && !ready {
            match ev_rx.try_recv() {
                Ok(MpvPlaybackEvent::FailoverSwitching {
                    from_index,
                    to_index,
                    label,
                    ..
                }) => {
                    assert_eq!(from_index, 0);
                    assert_eq!(to_index, 1);
                    assert_eq!(label, "Working #2");
                    saw_switch_at = Some(started.elapsed());
                }
                Ok(_) => {}
                Err(broadcast::error::TryRecvError::Empty) => {
                    let st = ctrl.state();
                    if saw_switch_at.is_some()
                        && st.first_frame_ready
                        && !st.failover.active
                        && !st.failover.exhausted
                        && st.failover.current_index == 1
                    {
                        ready = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }

        stop_server.store(true, Ordering::SeqCst);
        let _ = server_thread.join();

        let switch_elapsed = saw_switch_at.expect("skip must emit FailoverSwitching");
        assert!(
            switch_elapsed < Duration::from_secs(3),
            "skip_current_failover_candidate must switch well before the 5s timeout (took {:?})",
            switch_elapsed
        );
        assert!(ready, "candidate #2 must reach first_frame_ready after skip");

        ctrl.shutdown();
    }

    #[test]
    fn play_url_and_stop_reset_stale_tracks_secondary_sid_video_fps_and_sub_delay() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());
        ctrl.ensure_session().expect("software_embedded init");

        // Load a real lavfi stream so tracks + video_fps populate
        ctrl.play_url(
            "av://lavfi:testsrc2=size=320x180:rate=24:duration=120",
            Some("Episode 1"),
        )
        .expect("play ep 1");

        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            let st = ctrl.state();
            if st.first_frame_ready && !st.tracks.is_empty() && st.video_fps > 1.0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for Episode 1 readiness: {:?}",
                st
            );
            thread::sleep(Duration::from_millis(30));
        }

        let dir = std::env::temp_dir().join(format!(
            "aether-mpv-reset-test-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let sub1 = dir.join("ep1_tr.vtt");
        let sub2 = dir.join("ep1_en.vtt");
        std::fs::write(&sub1, "WEBVTT\n\n00:00:00.100 --> 00:00:05.000\nMerhaba\n\n").unwrap();
        std::fs::write(&sub2, "WEBVTT\n\n00:00:00.100 --> 00:00:05.000\nHello\n\n").unwrap();

        ctrl.add_subtitle(&sub1.to_string_lossy(), true)
            .expect("add primary sub");
        let sec_sid = ctrl
            .add_secondary_subtitle(&sub2.to_string_lossy())
            .expect("add secondary sub");
        assert!(sec_sid.is_some());
        ctrl.set_sub_delay(1.75).expect("set sub delay");

        let before = ctrl.state();
        assert!(!before.tracks.is_empty());
        assert!(before.active_sid.is_some());
        assert!(before.secondary_sid.is_some());
        assert!(before.video_fps > 1.0);
        assert!((before.sub_delay - 1.75).abs() < 0.01);

        // Switching to Episode 2 (nonexistent path so FILE_LOADED does not repopulate) must clear all stale state immediately
        ctrl.play_url(
            r"C:\__aether_ep2_reset_check__.mkv",
            Some("Episode 2"),
        )
        .expect("play ep 2");
        let after_ep2 = ctrl.state();
        assert!(after_ep2.tracks.is_empty(), "tracks must be cleared on new stream");
        assert_eq!(after_ep2.active_sid, None);
        assert_eq!(after_ep2.secondary_sid, None);
        assert!(after_ep2.video_fps.abs() < 0.01, "video_fps must reset to 0.0");
        assert!(after_ep2.sub_delay.abs() < 0.01, "sub_delay must reset to 0.0");
        {
            let raw = ctrl.current_raw().expect("active raw");
            let live_sub_delay = raw.get_property_f64("sub-delay").unwrap_or(99.0);
            assert!(
                live_sub_delay.abs() < 0.01,
                "mpv sub-delay property must reset to 0.0, got {live_sub_delay}"
            );
            let live_sec_sid = raw.get_property_string("secondary-sid").ok().flatten();
            assert!(
                matches!(live_sec_sid.as_deref(), None | Some("no")),
                "mpv secondary-sid must reset to no, got {:?}",
                live_sec_sid
            );
        }

        // Now set sub_delay again and verify stop() also resets sub-delay, secondary-sid, tracks, and video_fps
        ctrl.set_sub_delay(-2.25).expect("set sub delay before stop");
        ctrl.stop().expect("stop resets state");
        let after_stop = ctrl.state();
        assert!(after_stop.tracks.is_empty());
        assert_eq!(after_stop.active_sid, None);
        assert_eq!(after_stop.secondary_sid, None);
        assert!(after_stop.video_fps.abs() < 0.01);
        assert!(after_stop.sub_delay.abs() < 0.01);
        {
            let raw = ctrl.current_raw().expect("active raw");
            let live_sub_delay = raw.get_property_f64("sub-delay").unwrap_or(99.0);
            assert!(live_sub_delay.abs() < 0.01);
        }

        ctrl.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn playlist_entry_tracker_filters_stale_end_file_events_across_failover() {
        let mut tracker = PlaylistEntryTracker::default();

        // 1. Candidate #1 loads and starts as entry 1
        tracker.on_load_requested("https://dead.example/1.mkv");
        assert!(tracker.on_start_file(1, Some("https://dead.example/1.mkv".into()), Some(1)));

        // 2. Candidate #1 stalls; failover switches to Candidate #2 BEFORE END_FILE(1) arrives
        tracker.on_load_requested("https://healthy.example/2.mkv");
        // Late END_FILE(ERROR) for entry 1 MUST be ignored (never misattributed to #2!)
        assert_eq!(tracker.accept_end_file(1, MPV_END_FILE_REASON_ERROR), None);

        // 3. Candidate #2 starts as entry 2
        assert!(tracker.on_start_file(2, Some("https://healthy.example/2.mkv".into()), Some(2)));
        // Even if a delayed END_FILE(1) arrives AFTER START_FILE(2), id mismatch rejects it!
        assert_eq!(tracker.accept_end_file(1, MPV_END_FILE_REASON_ERROR), None);

        // 4. Genuine EOF on active entry 2 IS accepted with entry 2's exact URL
        assert_eq!(
            tracker.accept_end_file(2, MPV_END_FILE_REASON_EOF),
            Some(Some("https://healthy.example/2.mkv".to_string()))
        );
        // Duplicate END_FILE for entry 2 after acceptance is ignored
        assert_eq!(tracker.accept_end_file(2, MPV_END_FILE_REASON_EOF), None);

        // 5. Rapid double switch: START_FILE for superseded URL #1 is rejected even if live `path`
        //    already advanced to URL #2 (detected by `current_playlist_id > playlist_entry_id`!)
        tracker.on_load_requested("https://slow.example/a.mkv");
        tracker.on_load_requested("https://fast.example/b.mkv");
        assert!(!tracker.on_start_file(3, Some("https://fast.example/b.mkv".into()), Some(4)));
        assert_eq!(tracker.accept_end_file(3, MPV_END_FILE_REASON_ERROR), None);
        assert!(tracker.on_start_file(4, Some("https://fast.example/b.mkv".into()), Some(4)));

        // 6. Redirect clears expected_url so redirected entry 5 arms cleanly
        assert_eq!(
            tracker.accept_end_file(4, MPV_END_FILE_REASON_REDIRECT),
            Some(Some("https://fast.example/b.mkv".to_string()))
        );
        assert!(tracker.on_start_file(5, Some("https://cdn-edge.example/final.m3u8".into()), Some(5)));
        assert_eq!(
            tracker.accept_end_file(5, MPV_END_FILE_REASON_EOF),
            Some(Some("https://cdn-edge.example/final.m3u8".to_string()))
        );
    }

    #[test]
    fn add_or_reload_subtitle_classifier_guards_embedded_and_missing_filename_tracks() {
        let embedded_track = MpvTrack {
            id: 1,
            track_type: "sub".into(),
            title: Some("Turkish Embedded".into()),
            lang: Some("tur".into()),
            codec: Some("subrip".into()),
            selected: true,
            external: false,
            external_filename: None,
            default_track: true,
            forced: false,
            ff_index: Some(2),
        };
        let ext_missing_name = MpvTrack {
            id: 2,
            track_type: "sub".into(),
            title: Some("External Unknown".into()),
            lang: Some("tr".into()),
            codec: Some("webvtt".into()),
            selected: false,
            external: true,
            external_filename: None,
            default_track: false,
            forced: false,
            ff_index: None,
        };
        let ext_matching = MpvTrack {
            id: 3,
            track_type: "sub".into(),
            title: Some("AI Türkçe".into()),
            lang: Some("tr".into()),
            codec: Some("webvtt".into()),
            selected: true,
            external: true,
            external_filename: Some(r"C:\Temp\ai_sub.vtt".into()),
            default_track: false,
            forced: false,
            ff_index: None,
        };
        let tracks = vec![embedded_track, ext_missing_name, ext_matching];

        // Embedded track (external == false, external_filename == None) MUST NOT reload or remove!
        assert_eq!(
            classify_existing_subtitle_action(&tracks, Some(1), r"C:\Temp\new.vtt"),
            ExistingSubtitleAction::AddNew
        );
        // External track with external_filename == None MUST NOT falsely match (unwrap_or(false))!
        assert_eq!(
            classify_existing_subtitle_action(&tracks, Some(2), r"C:\Temp\new.vtt"),
            ExistingSubtitleAction::RemoveThenAdd(2)
        );
        // External track with matching path reloads in-place
        assert_eq!(
            classify_existing_subtitle_action(&tracks, Some(3), "c:/temp/ai_sub.vtt"),
            ExistingSubtitleAction::ReloadInPlace(3)
        );
        // External track with different path removes old external track then adds new
        assert_eq!(
            classify_existing_subtitle_action(&tracks, Some(3), r"C:\Temp\final_sub.vtt"),
            ExistingSubtitleAction::RemoveThenAdd(3)
        );
        assert_eq!(
            classify_existing_subtitle_action(&tracks, None, r"C:\Temp\ai_sub.vtt"),
            ExistingSubtitleAction::AddNew
        );
    }

    #[test]
    fn set_muted_aspect_override_keyframe_seek_sub_delay_600s_and_remove_sub_work_cleanly() {
        if should_skip_libmpv_in_ci() {
            return;
        }
        let ctrl = MpvController::with_config(MpvInitConfig::software_embedded());

        // Pre-session state mutations must persist and restore inside `ensure_session`
        ctrl.set_muted(true).expect("pre-session set_muted(true)");
        ctrl.set_muted(true).expect("idempotent set_muted(true)");
        assert!(ctrl.state().muted);

        ctrl.set_video_aspect_override("16:9")
            .expect("pre-session set_video_aspect_override");
        assert_eq!(ctrl.state().video_aspect_override, "16:9");

        // Sub delay clamp unified to ±600.0s
        ctrl.set_sub_delay(450.0).expect("set_sub_delay +450s");
        assert!((ctrl.state().sub_delay - 450.0).abs() < 0.001);
        ctrl.set_sub_delay(999.0).expect("clamp high 600s");
        assert!((ctrl.state().sub_delay - 600.0).abs() < 0.001);
        let stepped = ctrl
            .adjust_sub_delay(-1500.0)
            .expect("clamp low -600s");
        assert!((stepped - (-600.0)).abs() < 0.001);

        // Initialize session and verify mute + video-aspect-override restored automatically
        ctrl.ensure_session().expect("ensure_session restores mute & aspect");
        {
            let raw = ctrl.current_raw().expect("active raw");
            assert!(
                raw.get_property_flag("mute").expect("read mute"),
                "ensure_session must restore mute=true"
            );
        }

        // Idempotent unmute & aspect transitions live
        ctrl.set_muted(false).expect("set_muted(false) 1");
        ctrl.set_muted(false).expect("set_muted(false) 2");
        assert!(!ctrl.state().muted);
        assert!(!ctrl.current_raw().unwrap().get_property_flag("mute").unwrap());

        ctrl.set_video_aspect_override("4:3").expect("aspect 4:3");
        assert_eq!(ctrl.state().video_aspect_override, "4:3");
        ctrl.set_video_aspect_override("-1").expect("aspect original -1");
        assert_eq!(ctrl.state().video_aspect_override, "-1");

        // Live playback: test `seek_absolute_keyframes` + `remove_subtitle_track`
        ctrl.play_url(
            "av://lavfi:testsrc2=size=320x180:rate=15:duration=120",
            Some("v0.5.0 Controls Test"),
        )
        .expect("start lavfi stream");
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            let st = ctrl.state();
            if st.first_frame_ready && st.duration > 10.0 {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        assert!(ctrl.state().first_frame_ready, "lavfi must reach first_frame_ready");

        ctrl.seek_absolute_keyframes(30.0)
            .expect("seek_absolute_keyframes(30.0)");

        let dir = std::env::temp_dir().join(format!(
            "aether-mpv-remove-sub-{}",
            uuid::Uuid::new_v4()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let sub_path = dir.join("removable.vtt");
        std::fs::write(&sub_path, "WEBVTT\n\n00:00:00.100 --> 00:00:05.000\nSilinecek\n\n")
            .unwrap();
        let sid = ctrl
            .add_subtitle_titled(&sub_path.to_string_lossy(), true, Some("Temp"), Some("tr"))
            .expect("add temp sub")
            .expect("temp sid");
        assert_eq!(ctrl.state().subtitle_tracks().len(), 1);

        ctrl.remove_subtitle_track(sid)
            .expect("remove_subtitle_track must remove external track");
        assert!(ctrl.state().subtitle_tracks().is_empty());
        // Removing an already-removed sid is cleanly idempotent
        ctrl.remove_subtitle_track(sid)
            .expect("idempotent remove_subtitle_track");

        // Zero-idle `wait_event_raw(-1.0)` shutdown MUST return rapidly without hanging!
        let shutdown_start = Instant::now();
        ctrl.shutdown();
        assert!(
            shutdown_start.elapsed() < Duration::from_secs(3),
            "shutdown with wait_event_raw(-1.0) must wake & join cleanly without hanging"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn libmpv_search_candidates_appends_managed_runtime_as_priority_7() {
        let candidates = libmpv_search_candidates();
        let expected_suffix = Path::new("aether-gpui")
            .join("runtime")
            .join("libmpv-2.dll");
        let last = candidates
            .last()
            .expect("libmpv_search_candidates must be non-empty");
        assert!(
            last.ends_with(&expected_suffix),
            "expected managed runtime libmpv-2.dll at priority 7 (tail), got {}",
            last.display()
        );
        // Existing Stremio/local search candidates MUST precede Priority 7 managed runtime.
        let stremio_pos = candidates
            .iter()
            .position(|p| p.ends_with(Path::new("Programs").join("Stremio").join("libmpv-2.dll")));
        let managed_pos = candidates.len() - 1;
        if let Some(pos) = stremio_pos {
            assert!(
                pos < managed_pos,
                "existing Stremio libmpv-2.dll must precede managed runtime"
            );
        }
    }
}

fn subtitle_paths_match(a: &str, b: &str) -> bool {
    let norm = |s: &str| -> String {
        let unified = s.trim().replace('\\', "/");
        if cfg!(target_os = "windows") {
            unified.to_ascii_lowercase()
        } else {
            unified
        }
    };
    if norm(a) == norm(b) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}
