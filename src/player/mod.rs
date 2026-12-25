//! Native `libmpv-2.dll` High-FPS GPU Video & Real GLSL Shader Engine + Stremio Streaming Bridge.
//!
//! - [`video_host`]: Unowned borderless Win32 behind-GPUI D3D11 video host HWND
//!   (`WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`) synced at
//!   zero-lag behind GPUI's DirectComposition transparent window via `SetWindowSubclass`.
//! - [`shaders`]: Embedded MPV GLSL hook shaders (`aether_cas_sharpen.glsl`,
//!   `aether_cinema_clarity.glsl`, `aether_anime_crisp.glsl`) materialized to
//!   `%APPDATA%\aether-gpui\shaders\` + 5-profile [`ShaderProfile`] engine.
//! - [`mpv_ffi`]: Zero-C-compiler dynamic `libloading` bindings for `libmpv-2.dll`,
//!   hardware `vo=gpu-next` (`gpu-api=d3d11`, `hwdec=d3d11va`) with automatic `vo=gpu`
//!   and `vo=libmpv` SW fallback, live FPS/dropped-frame/hwdec/VO/shader telemetry in
//!   [`MpvState`], subtitle studio controls, and automatic stream failover.
//! - [`render_ctx`]: Embedded `vo=libmpv` software BGRA render fallback (`MPV_RENDER_API_TYPE_SW`)
//!   for headless/virtual displays or non-hosted tests.
//! - [`preview_trailer`]: Ultra-lightweight lazy secondary `libmpv` instance (`848×480` opaque BGRA)
//!   for muted inline hover trailer playback inside GPUI containers with zero HWND conflicts.
//! - [`server`]: [`StreamingBridge`] for local `stremio-service` (`http://127.0.0.1:11470`).

pub mod mpv_ffi;
pub mod preview_trailer;
pub mod render_ctx;
pub mod server;
pub mod shaders;
pub mod video_host;

pub use mpv_ffi::{
    discover_libmpv_path, format_playback_time, libmpv_search_candidates, FailoverCandidate,
    FailoverStatus, MpvChapter, MpvController, MpvEventLogMessage, MpvInitConfig, MpvLib,
    MpvPlaybackEvent, MpvRenderContext, MpvRenderParam, MpvRenderUpdateFn, MpvState, MpvTrack,
    RawMpv, SubStylePreset, MPV_RENDER_PARAM_ADVANCED_CONTROL, MPV_RENDER_PARAM_API_TYPE,
    MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, MPV_RENDER_PARAM_INVALID,
    MPV_RENDER_PARAM_SKIP_RENDERING, MPV_RENDER_PARAM_SW_FORMAT, MPV_RENDER_PARAM_SW_POINTER,
    MPV_RENDER_PARAM_SW_SIZE, MPV_RENDER_PARAM_SW_STRIDE, MPV_RENDER_UPDATE_FRAME,
};
pub use preview_trailer::{
    PreviewTrailerPlayer, PreviewTrailerState, PREVIEW_FRAME_MIN_INTERVAL_MS,
    PREVIEW_RENDER_HEIGHT, PREVIEW_RENDER_WIDTH, PREVIEW_TEST_PATTERN_URL,
};
pub use render_ctx::{
    generate_synthetic_test_frame, normalize_render_size, VideoFrame, DEFAULT_RENDER_HEIGHT,
    DEFAULT_RENDER_WIDTH, MAX_RENDER_HEIGHT, MAX_RENDER_WIDTH, MIN_RENDER_DIM,
};
#[cfg(test)]
pub use server::streaming_server_test_lock;
pub use server::{
    discover_local_streaming_server, is_local_default_streaming_server_url, is_localhost_url,
    managed_streaming_server_pid, resolve_magnet_info_hash, shutdown_managed_streaming_server,
    LocalServerLaunchSpec, ResolvedStream, ServerHealth, StreamBehaviorHints, StreamInput,
    StreamKind, StreamingBridge, TorrentStats, DEFAULT_STREAMING_SERVER_PORT,
    DEFAULT_STREAMING_SERVER_URL,
};
pub use shaders::{
    bundled_shader_dir, discover_shader_files, ensure_bundled_shaders, format_mpv_shader_list,
    gpu_shader_cache_dir, parse_active_shader_names, recommend_shader_profile, BundledShaderPaths,
    ShaderApplyResult, ShaderProfile, SHADER_ANIME_CRISP_NAME, SHADER_CAS_SHARPEN_NAME,
    SHADER_CINEMA_CLARITY_NAME,
};
pub use video_host::{discover_gpui_hwnd_on_current_thread, VideoHost, ViewportRect};
