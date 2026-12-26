//! Ultra-lightweight secondary `libmpv` inline hover trailer player (`vo=libmpv` + SW BGRA).
//!
//! Designed exclusively for muted inline hover trailer playback inside GPUI containers
//! (Home Hero Stage, Big Cinema Hover Trailer Stage, Quick-Preview Sheet banner) so GPUI
//! handles rounded corners, OLED scrims, scroll clipping, and overlays natively with ZERO
//! HWND conflicts and ZERO interference with the primary `vo=gpu-next` D3D11 [`super::MpvController`].
//!
//! Key guarantees:
//! - **Lazy initialization**: Zero DLL/thread/RAM cost until the first `play_url` or
//!   `play_test_pattern` call.
//! - **Crisp lightweight `848×480` opaque BGRA (`A=255`, 16px-aligned stride)**: Zero R/B
//!   channel swaps, opaque black letterboxing, ~1.55 MiB/frame, ~0.46ms/frame render cost.
//! - **Stall-free FPS cap**: Enforces a `28ms` minimum publish interval so 24/25/30fps
//!   trailers lock smoothly with zero stutter while 60fps streams cleanly drop excess frames
//!   using `MPV_RENDER_PARAM_SKIP_RENDERING=1` + `mpv_render_context_report_swap`.
//! - **Instant generation-gated cancellation**: Switching A -> B or calling `stop()` bumps
//!   an atomic `generation` counter, clears `latest_frame` immediately, wakes frame watchers
//!   so GPUI evicts replaced `Arc<RenderImage>` textures via `window.drop_image()`, and never
//!   allows stale frames from a prior title to bleed into a new title.
//! - **Strict crash-free teardown**: `set_update_callback(None, null)` -> join render thread
//!   -> `mpv_render_context_free` -> join event thread -> `mpv_terminate_destroy` (wired in
//!   both [`PreviewTrailerPlayer::shutdown`] and `Drop`).

use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use parking_lot::{Condvar, Mutex, RwLock};
use serde::{Deserialize, Serialize};
use smallvec::smallvec;
use tokio::sync::watch;

use super::mpv_ffi::{
    MpvEventEndFile, MpvEventProperty, MpvLib, MpvRenderContext, MpvRenderParam, RawMpv,
    MPV_END_FILE_REASON_ERROR, MPV_END_FILE_REASON_REDIRECT, MPV_END_FILE_REASON_STOP,
    MPV_EVENT_COMMAND_REPLY, MPV_EVENT_END_FILE, MPV_EVENT_FILE_LOADED, MPV_EVENT_NONE,
    MPV_EVENT_PLAYBACK_RESTART, MPV_EVENT_PROPERTY_CHANGE, MPV_EVENT_SHUTDOWN,
    MPV_EVENT_START_FILE, MPV_FORMAT_DOUBLE, MPV_FORMAT_FLAG, MPV_RENDER_PARAM_ADVANCED_CONTROL,
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, MPV_RENDER_PARAM_INVALID,
    MPV_RENDER_PARAM_SKIP_RENDERING, MPV_RENDER_PARAM_SW_FORMAT, MPV_RENDER_PARAM_SW_POINTER,
    MPV_RENDER_PARAM_SW_SIZE, MPV_RENDER_PARAM_SW_STRIDE, MPV_RENDER_UPDATE_FRAME,
};
use super::render_ctx::{generate_synthetic_test_frame, VideoFrame};

/// Lightweight inline hover trailer render width (16px-aligned for 64B SIMD swscale stride).
pub const PREVIEW_RENDER_WIDTH: u32 = 848;
/// Lightweight inline hover trailer render height (exact 16:9 paired with 848px width).
pub const PREVIEW_RENDER_HEIGHT: u32 = 480;
/// Empirically verified frame throttle interval (`28ms` -> ~35fps ceiling):
/// keeps 24/25/30fps trailers completely jitter-free while halving 60fps sources via `SKIP_RENDERING`.
pub const PREVIEW_FRAME_MIN_INTERVAL_MS: u64 = 28;
/// Minimum interval (`60ms`) between dark-intro visible-frame BGRA probes while
/// `waiting_for_visible` is true (prevents ~98 MB/s 60fps BGRA churn on black fade-ins).
pub const PREVIEW_VISIBLE_PROBE_INTERVAL_MS: u64 = 60;
/// Fast-open & reconnect `libmpv` options applied to the inline preview player.
pub const PREVIEW_MPV_FAST_OPEN_OPTIONS: &[(&str, &str)] = &[
    ("load-scripts", "no"),
    ("load-stats-overlay", "no"),
    ("load-osd-console", "no"),
    ("load-auto-profiles", "no"),
    ("demuxer-lavf-probesize", "1000000"),
    ("demuxer-lavf-analyzeduration", "1.0"),
    ("stream-lavf-o", super::mpv_ffi::MPV_STREAM_LAVF_O_BASE),
];
/// Minimum sampled center-frame luminance (`0..=255`) required before publishing the first
/// decoded frame of a new hover trailer generation (skips pitch-black rating/fade-in intros).
pub const PREVIEW_BLACK_FRAME_LUMA_THRESHOLD: u8 = 10;
/// Upper time cap (seconds) for holding back initial pitch-black intro frames so intentionally
/// dark scenes still appear cleanly instead of stalling forever.
pub const PREVIEW_BLACK_SKIP_MAX_SECS: f64 = 1.8;
/// Default live `lavfi` test pattern URL for deterministic hover trailer QA.
pub const PREVIEW_TEST_PATTERN_URL: &str =
    "av://lavfi:testsrc2=size=848x480:rate=24:duration=120";

const API_TYPE_SW: &[u8] = b"sw\0";
const SW_FORMAT_BGRA: &[u8] = b"bgra\0";

// Property observation userdata tags (minimal set for low overhead; `mute` is owned
// exclusively by `PreviewTrailerPlayer` and intentionally not observed to avoid stale async
// read-after-write races during rapid toggle_mute() calls).
const OBS_TIME_POS: u64 = 1;
const OBS_DURATION: u64 = 2;
const OBS_PAUSED_FOR_CACHE: u64 = 3;

// ============================================================================
// Public State Snapshot
// ============================================================================

/// Lightweight reactive playback snapshot emitted by [`PreviewTrailerPlayer`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewTrailerState {
    pub active_key: Option<String>,
    pub loading: bool,
    pub playing: bool,
    pub muted: bool,
    pub time_pos: f64,
    pub duration: f64,
    pub error: Option<String>,
}

impl Default for PreviewTrailerState {
    fn default() -> Self {
        Self {
            active_key: None,
            loading: false,
            playing: false,
            muted: true,
            time_pos: 0.0,
            duration: 0.0,
            error: None,
        }
    }
}

// ============================================================================
// Generation-Gated O(1) Frame Sink
// ============================================================================

struct PreviewFrameSink {
    latest: Mutex<Option<VideoFrame>>,
    seq: AtomicU64,
    tx: watch::Sender<u64>,
}

impl PreviewFrameSink {
    fn new() -> Self {
        let (tx, _) = watch::channel(0u64);
        Self {
            latest: Mutex::new(None),
            seq: AtomicU64::new(0),
            tx,
        }
    }

    fn latest(&self) -> Option<VideoFrame> {
        self.latest.lock().clone()
    }

    fn subscribe(&self) -> watch::Receiver<u64> {
        self.tx.subscribe()
    }

    /// Publishes a newly rendered frame ONLY if `generation` still equals `expected_gen`
    /// and `ready_generation` also equals `expected_gen` under the slot lock.
    fn publish_if_generation(
        &self,
        generation: &AtomicU64,
        ready_generation: &AtomicU64,
        expected_gen: u64,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    ) -> Option<u64> {
        let mut guard = self.latest.lock();
        if generation.load(Ordering::Acquire) != expected_gen
            || ready_generation.load(Ordering::Acquire) != expected_gen
        {
            return None;
        }
        let next_seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        *guard = Some(VideoFrame {
            image,
            width,
            height,
            seq: next_seq,
        });
        drop(guard);
        let _ = self.tx.send(next_seq);
        Some(next_seq)
    }

    /// Publishes a synthetic fallback frame when `generation` matches `expected_gen`.
    fn publish_synthetic_if_generation(
        &self,
        generation: &AtomicU64,
        expected_gen: u64,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    ) -> Option<VideoFrame> {
        let mut guard = self.latest.lock();
        if generation.load(Ordering::Acquire) != expected_gen {
            return None;
        }
        let next_seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        let frame = VideoFrame {
            image,
            width,
            height,
            seq: next_seq,
        };
        *guard = Some(frame.clone());
        drop(guard);
        let _ = self.tx.send(next_seq);
        Some(frame)
    }

    /// Immediately clears the active frame slot and wakes frame watchers so GPUI evicts
    /// any previously held `Arc<RenderImage>` via `window.drop_image()`.
    fn clear(&self) {
        let mut guard = self.latest.lock();
        let had_frame = guard.take().is_some();
        drop(guard);
        if had_frame {
            let next_seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.tx.send(next_seq);
        }
    }
}

// ============================================================================
// Dedicated SW BGRA Render Context (`PreviewRenderEngine`)
// ============================================================================

struct PreviewWakeFlags {
    stop: bool,
    update_pending: bool,
}

struct PreviewRenderWakeState {
    flags: Mutex<PreviewWakeFlags>,
    cvar: Condvar,
}

/// `libmpv` frame-ready callback. Strictly lock-minimal and NEVER calls back into any `mpv_*` API.
unsafe extern "C" fn preview_mpv_render_update_cb(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let wake = &*(ctx as *const PreviewRenderWakeState);
    let mut flags = wake.flags.lock();
    flags.update_pending = true;
    wake.cvar.notify_one();
}

struct SendPreviewRenderCtx(*mut MpvRenderContext);
unsafe impl Send for SendPreviewRenderCtx {}

struct PreviewRenderEngine {
    raw: Arc<RawMpv>,
    rctx: *mut MpvRenderContext,
    wake: Arc<PreviewRenderWakeState>,
    cb_ctx_ptr: *const PreviewRenderWakeState,
    render_thread: Option<JoinHandle<()>>,
}

// Safety: `rctx` is initialized in `create`, exclusively used by `render_thread`, and freed
// in `shutdown()` strictly AFTER detaching the callback and joining `render_thread`.
unsafe impl Send for PreviewRenderEngine {}

impl PreviewRenderEngine {
    fn create(
        raw: Arc<RawMpv>,
        sink: Arc<PreviewFrameSink>,
        generation: Arc<AtomicU64>,
        ready_generation: Arc<AtomicU64>,
        visible_frame_generation: Arc<AtomicU64>,
        live_time_pos_bits: Arc<AtomicU64>,
        session_id: u64,
    ) -> Result<Self> {
        let lib = Arc::clone(raw.lib());
        let mut rctx: *mut MpvRenderContext = std::ptr::null_mut();
        let mut adv_control: c_int = 1;

        let create_params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: API_TYPE_SW.as_ptr() as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_ADVANCED_CONTROL,
                data: &mut adv_control as *mut c_int as *mut c_void,
            },
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];

        let rc = unsafe {
            (lib.mpv_render_context_create)(
                &mut rctx as *mut *mut MpvRenderContext,
                raw.raw_handle(),
                create_params.as_ptr(),
            )
        };
        if rc < 0 || rctx.is_null() {
            bail!(
                "preview mpv_render_context_create(sw) failed: {} ({rc})",
                lib.error_string(rc)
            );
        }

        let wake = Arc::new(PreviewRenderWakeState {
            flags: Mutex::new(PreviewWakeFlags {
                stop: false,
                update_pending: false,
            }),
            cvar: Condvar::new(),
        });

        let cb_ctx_ptr = Arc::into_raw(Arc::clone(&wake));
        unsafe {
            (lib.mpv_render_context_set_update_callback)(
                rctx,
                Some(preview_mpv_render_update_cb),
                cb_ctx_ptr as *mut c_void,
            );
        }

        let wake_for_thread = Arc::clone(&wake);
        let raw_for_thread = Arc::clone(&raw);
        let send_rctx = SendPreviewRenderCtx(rctx);

        let thread_res = thread::Builder::new()
            .name(format!("aether-preview-render-{session_id}"))
            .spawn(move || {
                preview_render_loop(
                    raw_for_thread,
                    send_rctx,
                    wake_for_thread,
                    sink,
                    generation,
                    ready_generation,
                    visible_frame_generation,
                    live_time_pos_bits,
                );
            });

        match thread_res {
            Ok(handle) => Ok(Self {
                raw,
                rctx,
                wake,
                cb_ctx_ptr,
                render_thread: Some(handle),
            }),
            Err(err) => {
                unsafe {
                    (lib.mpv_render_context_set_update_callback)(rctx, None, std::ptr::null_mut());
                    (lib.mpv_render_context_free)(rctx);
                    drop(Arc::from_raw(cb_ctx_ptr));
                }
                Err(anyhow!(err)).context("failed to spawn preview trailer render thread")
            }
        }
    }

    /// Wakes the render thread so any pending stale `MPV_RENDER_UPDATE_FRAME` from a
    /// previously evicted stream is drained via `SKIP_RENDERING=1` before the new stream starts.
    fn wake_to_drain(&self) {
        let mut flags = self.wake.flags.lock();
        flags.update_pending = true;
        self.wake.cvar.notify_one();
    }

    /// Strict teardown order:
    /// 1. Detach update callback (`None, null`)
    /// 2. Wake & join render thread
    /// 3. `mpv_render_context_free` BEFORE `RawMpv` drops (`mpv_terminate_destroy`)
    /// 4. Reclaim callback `Arc`
    fn shutdown(&mut self) {
        if self.rctx.is_null() {
            return;
        }
        let lib = self.raw.lib();

        unsafe {
            (lib.mpv_render_context_set_update_callback)(self.rctx, None, std::ptr::null_mut());
        }

        {
            let mut flags = self.wake.flags.lock();
            flags.stop = true;
            self.wake.cvar.notify_all();
        }
        if let Some(handle) = self.render_thread.take() {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }

        let rctx = self.rctx;
        self.rctx = std::ptr::null_mut();
        unsafe {
            (lib.mpv_render_context_free)(rctx);
        }

        if !self.cb_ctx_ptr.is_null() {
            let ptr = self.cb_ctx_ptr;
            self.cb_ctx_ptr = std::ptr::null();
            unsafe {
                drop(Arc::from_raw(ptr));
            }
        }
    }
}

impl Drop for PreviewRenderEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn buffer_has_visible_pixels(buf: &[u8]) -> bool {
    buf.iter().skip(3).step_by(64).any(|&a| a != 0)
}

/// Samples the center 70% of a BGRA frame (skipping top/bottom letterbox bars and side
/// margins) and computes its mean perceptual luminance (`0..=255`, BT.601 integer approximation).
pub fn sample_bgra_center_avg_luma(buf: &[u8], width: u32, height: u32) -> u8 {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || buf.len() < w * h * 4 {
        return 0;
    }
    let y_start = (h * 15) / 100;
    let y_end = ((h * 85) / 100).max(y_start + 1).min(h);
    let x_start = (w * 15) / 100;
    let x_end = ((w * 85) / 100).max(x_start + 1).min(w);
    let y_step = (h / 40).max(1);
    let x_step = (w / 53).max(1);

    let mut sum: u64 = 0;
    let mut samples: u64 = 0;
    let mut y = y_start;
    while y < y_end {
        let row_base = y * w * 4;
        let mut x = x_start;
        while x < x_end {
            let idx = row_base + x * 4;
            let b = u64::from(buf[idx]);
            let g = u64::from(buf[idx + 1]);
            let r = u64::from(buf[idx + 2]);
            sum += (77 * r + 150 * g + 29 * b) >> 8;
            samples += 1;
            x += x_step;
        }
        y += y_step;
    }
    if samples == 0 {
        0
    } else {
        (sum / samples).min(255) as u8
    }
}

/// Returns `true` when an initial pitch-black fade-in / rating screen frame should be held
/// back so the crisp poster/backdrop stays visible until real scene content appears.
#[inline]
pub fn should_hold_black_initial_frame(avg_luma: u8, time_pos: f64, ready_elapsed_secs: f64) -> bool {
    let safe_time_pos = if time_pos.is_finite() && time_pos >= 0.0 {
        time_pos
    } else {
        0.0
    };
    avg_luma < PREVIEW_BLACK_FRAME_LUMA_THRESHOLD
        && safe_time_pos < PREVIEW_BLACK_SKIP_MAX_SECS
        && ready_elapsed_secs < PREVIEW_BLACK_SKIP_MAX_SECS
}

/// Returns `true` when the preview render loop should skip rendering the current callback
/// via `MPV_RENDER_PARAM_SKIP_RENDERING=1`:
/// - While waiting for the first non-black visible frame (`waiting_for_visible == true`),
///   probes the very first frame immediately (`same_gen_probed == false`) and throttles
///   subsequent dark-intro probes to `>= 60ms` (`PREVIEW_VISIBLE_PROBE_INTERVAL_MS`).
/// - During normal visible playback, enforces the `28ms` (`PREVIEW_FRAME_MIN_INTERVAL_MS`) cap.
#[inline]
pub fn should_skip_preview_frame(
    waiting_for_visible: bool,
    same_gen_probed: bool,
    elapsed_since_probe: Option<Duration>,
    same_gen_rendered: bool,
    elapsed_since_render: Option<Duration>,
) -> bool {
    if waiting_for_visible {
        return same_gen_probed
            && elapsed_since_probe
                .is_some_and(|e| e < Duration::from_millis(PREVIEW_VISIBLE_PROBE_INTERVAL_MS));
    }
    same_gen_rendered
        && elapsed_since_render
            .is_some_and(|e| e < Duration::from_millis(PREVIEW_FRAME_MIN_INTERVAL_MS))
}

fn ensure_opaque_alpha(buf: &mut [u8]) {
    // Guarantees A=255 across the entire 848x480 BGRA frame so 2.39:1 letterbox bars
    // render as solid cinema black (#000000) rather than letting underlying posters bleed through.
    for px in buf.chunks_exact_mut(4) {
        px[3] = 255;
    }
}

/// Tells libmpv we intentionally skipped rendering a frame so `ADVANCED_CONTROL=1`
/// never stalls its internal frame-update cadence.
fn skip_render_frame(lib: &MpvLib, rctx: *mut MpvRenderContext) {
    let mut skip: c_int = 1;
    let params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SKIP_RENDERING,
            data: &mut skip as *mut c_int as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];
    unsafe {
        let _ = (lib.mpv_render_context_render)(rctx, params.as_ptr());
        (lib.mpv_render_context_report_swap)(rctx);
    }
}

fn render_preview_bgra_frame(
    lib: &MpvLib,
    rctx: *mut MpvRenderContext,
    w: u32,
    h: u32,
) -> Result<Vec<u8>> {
    let stride = (w as usize) * 4;
    let byte_len = stride
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow!("preview render buffer overflow for {w}x{h}"))?;
    let mut buf = vec![0u8; byte_len];

    let mut size_param: [c_int; 2] = [w as c_int, h as c_int];
    let mut stride_param: usize = stride;
    let mut block_param: c_int = 0;

    let params = [
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_SIZE,
            data: size_param.as_mut_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_FORMAT,
            data: SW_FORMAT_BGRA.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_STRIDE,
            data: &mut stride_param as *mut usize as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_SW_POINTER,
            data: buf.as_mut_ptr() as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME,
            data: &mut block_param as *mut c_int as *mut c_void,
        },
        MpvRenderParam {
            param_type: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];

    let rc = unsafe { (lib.mpv_render_context_render)(rctx, params.as_ptr()) };
    if rc < 0 {
        bail!(
            "preview mpv_render_context_render({w}x{h}) failed: {} ({rc})",
            lib.error_string(rc)
        );
    }

    unsafe {
        (lib.mpv_render_context_report_swap)(rctx);
    }
    Ok(buf)
}

fn preview_render_loop(
    raw: Arc<RawMpv>,
    send_rctx: SendPreviewRenderCtx,
    wake: Arc<PreviewRenderWakeState>,
    sink: Arc<PreviewFrameSink>,
    generation: Arc<AtomicU64>,
    ready_generation: Arc<AtomicU64>,
    visible_frame_generation: Arc<AtomicU64>,
    live_time_pos_bits: Arc<AtomicU64>,
) {
    let lib = raw.lib();
    let rctx = send_rctx.0;
    let mut last_render_at: Option<Instant> = None;
    let mut last_visible_probe: Option<(u64, Instant)> = None;
    let mut rendered_gen: u64 = 0;
    let mut has_visible_content_gen: u64 = 0;
    let mut gen_ready_since: Option<(u64, Instant)> = None;

    loop {
        let do_update = {
            let mut flags = wake.flags.lock();
            while !flags.stop && !flags.update_pending {
                wake.cvar.wait(&mut flags);
            }
            if flags.stop {
                break;
            }
            let u = flags.update_pending;
            flags.update_pending = false;
            u
        };

        if !do_update {
            continue;
        }

        let update_flags = unsafe { (lib.mpv_render_context_update)(rctx) };
        if (update_flags & MPV_RENDER_UPDATE_FRAME) == 0 {
            continue;
        }

        let cur_gen = generation.load(Ordering::Acquire);
        let ready_gen = ready_generation.load(Ordering::Acquire);
        let stream_ready = cur_gen != 0 && cur_gen == ready_gen;

        if !stream_ready {
            skip_render_frame(lib, rctx);
            continue;
        }

        if gen_ready_since.map(|(g, _)| g) != Some(cur_gen) {
            gen_ready_since = Some((cur_gen, Instant::now()));
        }

        let waiting_for_visible = has_visible_content_gen != cur_gen;
        let (same_gen_probed, elapsed_since_probe) = match last_visible_probe {
            Some((g, at)) if g == cur_gen => (true, Some(at.elapsed())),
            _ => (false, None),
        };
        if should_skip_preview_frame(
            waiting_for_visible,
            same_gen_probed,
            elapsed_since_probe,
            rendered_gen == cur_gen,
            last_render_at.map(|prev| prev.elapsed()),
        ) {
            skip_render_frame(lib, rctx);
            continue;
        }
        if waiting_for_visible {
            last_visible_probe = Some((cur_gen, Instant::now()));
        }

        match render_preview_bgra_frame(lib, rctx, PREVIEW_RENDER_WIDTH, PREVIEW_RENDER_HEIGHT) {
            Ok(mut buf) => {
                if !buffer_has_visible_pixels(&buf) {
                    continue;
                }
                if waiting_for_visible {
                    let avg_luma = sample_bgra_center_avg_luma(
                        &buf,
                        PREVIEW_RENDER_WIDTH,
                        PREVIEW_RENDER_HEIGHT,
                    );
                    let time_pos = f64::from_bits(live_time_pos_bits.load(Ordering::Acquire));
                    let ready_elapsed = gen_ready_since
                        .map(|(_, started)| started.elapsed().as_secs_f64())
                        .unwrap_or(0.0);
                    if should_hold_black_initial_frame(avg_luma, time_pos, ready_elapsed) {
                        continue;
                    }
                }
                ensure_opaque_alpha(&mut buf);
                let Some(rgba) =
                    RgbaImage::from_raw(PREVIEW_RENDER_WIDTH, PREVIEW_RENDER_HEIGHT, buf)
                else {
                    continue;
                };
                let render_image = Arc::new(RenderImage::new(smallvec![Frame::new(rgba)]));
                if sink
                    .publish_if_generation(
                        &generation,
                        &ready_generation,
                        cur_gen,
                        render_image,
                        PREVIEW_RENDER_WIDTH,
                        PREVIEW_RENDER_HEIGHT,
                    )
                    .is_some()
                {
                    has_visible_content_gen = cur_gen;
                    visible_frame_generation.store(cur_gen, Ordering::Release);
                    last_render_at = Some(Instant::now());
                    rendered_gen = cur_gen;
                }
            }
            Err(err) => {
                log::warn!("aether-preview-render: {err}");
            }
        }
    }
}

// ============================================================================
// High-Level Thread-Safe `PreviewTrailerPlayer`
// ============================================================================

struct PreviewSession {
    id: u64,
    raw: Arc<RawMpv>,
    render_engine: PreviewRenderEngine,
    stop_flag: Arc<AtomicBool>,
    event_thread: Option<JoinHandle<()>>,
}

struct PreviewTrailerInner {
    session: Mutex<Option<PreviewSession>>,
    next_session_id: AtomicU64,
    generation: Arc<AtomicU64>,
    ready_generation: Arc<AtomicU64>,
    visible_frame_generation: Arc<AtomicU64>,
    muted: AtomicBool,
    live_time_pos_bits: Arc<AtomicU64>,
    frame_sink: Arc<PreviewFrameSink>,
    state: RwLock<PreviewTrailerState>,
    state_tx: watch::Sender<PreviewTrailerState>,
}

/// Dedicated, ultra-lightweight secondary `libmpv` player for muted inline hover trailer
/// playback inside GPUI containers (`848×480` opaque BGRA, lazy init, instant generation-gated
/// switch & cancel, zero external OS windows).
#[derive(Clone)]
pub struct PreviewTrailerPlayer {
    inner: Arc<PreviewTrailerInner>,
}

impl Default for PreviewTrailerPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl PreviewTrailerPlayer {
    /// Creates a lazy inline hover trailer player.
    ///
    /// Zero startup penalty: does NOT load `libmpv-2.dll`, spawn threads, or allocate video
    /// buffers until the first [`Self::play_url`] or [`Self::play_test_pattern`] call.
    pub fn new() -> Self {
        let initial_state = PreviewTrailerState::default();
        let (state_tx, _) = watch::channel(initial_state.clone());

        Self {
            inner: Arc::new(PreviewTrailerInner {
                session: Mutex::new(None),
                next_session_id: AtomicU64::new(1),
                generation: Arc::new(AtomicU64::new(0)),
                ready_generation: Arc::new(AtomicU64::new(0)),
                visible_frame_generation: Arc::new(AtomicU64::new(0)),
                muted: AtomicBool::new(true),
                live_time_pos_bits: Arc::new(AtomicU64::new(0.0f64.to_bits())),
                frame_sink: Arc::new(PreviewFrameSink::new()),
                state: RwLock::new(initial_state),
                state_tx,
            }),
        }
    }

    /// Plays a direct video/trailer stream URL inline inside GPUI containers.
    ///
    /// Starts muted by default (unless unmuted via [`Self::set_muted`] / [`Self::toggle_mute`]).
    /// Rapidly switching from title A to title B cancels A immediately, evicts the prior frame,
    /// and loads B asynchronously without blocking the UI thread.
    pub fn play_url(&self, media_key: impl Into<String>, url: impl Into<String>) -> Result<()> {
        let muted = self.is_muted();
        self.play_url_internal(media_key.into(), url.into(), muted, None)
    }

    /// Plays a direct video/trailer stream URL with an explicit initial `muted` setting.
    pub fn play_url_muted(
        &self,
        media_key: impl Into<String>,
        url: impl Into<String>,
        muted: bool,
    ) -> Result<()> {
        self.inner.muted.store(muted, Ordering::Release);
        self.play_url_internal(media_key.into(), url.into(), muted, None)
    }

    /// Plays a direct video/trailer stream URL with optional HTTP request headers.
    pub fn play_url_with_headers(
        &self,
        media_key: impl Into<String>,
        url: impl Into<String>,
        headers: &BTreeMap<String, String>,
    ) -> Result<()> {
        let muted = self.is_muted();
        self.play_url_internal(media_key.into(), url.into(), muted, Some(headers))
    }

    /// Plays a direct video/trailer stream URL with explicit `muted` and custom HTTP headers.
    pub fn play_url_muted_with_headers(
        &self,
        media_key: impl Into<String>,
        url: impl Into<String>,
        muted: bool,
        headers: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.inner.muted.store(muted, Ordering::Release);
        self.play_url_internal(media_key.into(), url.into(), muted, Some(headers))
    }

    /// Starts a live `848×480` 24fps `lavfi` test pattern (`testsrc2`), falling back cleanly
    /// to a deterministic synthetic opaque BGRA frame if `libmpv-2.dll` or `lavfi` is unavailable.
    pub fn play_test_pattern(&self, media_key: impl Into<String>) -> Result<()> {
        let key = media_key.into();
        match self.play_url(key.clone(), PREVIEW_TEST_PATTERN_URL) {
            Ok(()) => Ok(()),
            Err(err) => {
                log::warn!(
                    "preview lavfi test pattern unavailable ({err}); publishing synthetic BGRA frame"
                );
                let gen = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
                self.inner.frame_sink.clear();
                self.inner
                    .live_time_pos_bits
                    .store(1.0f64.to_bits(), Ordering::Release);
                let muted = self.is_muted();
                let synthetic =
                    generate_synthetic_test_frame(PREVIEW_RENDER_WIDTH, PREVIEW_RENDER_HEIGHT, gen);
                let _ = self.inner.frame_sink.publish_synthetic_if_generation(
                    &self.inner.generation,
                    gen,
                    synthetic.image,
                    synthetic.width,
                    synthetic.height,
                );
                self.inner
                    .visible_frame_generation
                    .store(gen, Ordering::Release);
                mutate_preview_state(&self.inner, |s| {
                    s.active_key = Some(key);
                    s.loading = false;
                    s.playing = true;
                    s.muted = muted;
                    s.time_pos = 1.0;
                    s.duration = 120.0;
                    s.error = None;
                });
                Ok(())
            }
        }
    }

    /// Immediately stops preview playback, clears `latest_frame` to `None`, wakes frame & state
    /// subscribers so GPUI drops the old `Arc<RenderImage>` immediately, and issues non-blocking
    /// `mpv stop` if a session is live. Never lazily spawns libmpv if uninitialized and remains
    /// strictly zero-wake (0 state/frame notifications, 0 mpv commands) when already stopped.
    pub fn stop(&self) {
        let was_active = {
            let st = self.inner.state.read();
            st.active_key.is_some()
                || st.loading
                || st.playing
                || st.error.is_some()
                || st.time_pos != 0.0
                || st.duration != 0.0
        };
        let had_frame = self.inner.frame_sink.latest().is_some();
        let was_ready = self.inner.ready_generation.load(Ordering::Acquire) != 0;
        let had_visible = self.inner.visible_frame_generation.load(Ordering::Acquire) != 0;

        if !was_active && !had_frame && !was_ready && !had_visible {
            return;
        }

        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.inner.ready_generation.store(0, Ordering::Release);
        self.inner
            .visible_frame_generation
            .store(0, Ordering::Release);
        self.inner
            .live_time_pos_bits
            .store(0.0f64.to_bits(), Ordering::Release);
        self.inner.frame_sink.clear();

        let muted = self.is_muted();
        mutate_preview_state(&self.inner, |s| {
            s.active_key = None;
            s.loading = false;
            s.playing = false;
            s.muted = muted;
            s.time_pos = 0.0;
            s.duration = 0.0;
            s.error = None;
        });

        if let Some(raw) = self.current_raw() {
            let _ = raw.command_async(0, &["stop"]);
        }
    }

    /// Sets mute state immediately (safe before or during playback; never triggers lazy init).
    pub fn set_muted(&self, muted: bool) {
        self.inner.muted.store(muted, Ordering::Release);
        if let Some(raw) = self.current_raw() {
            let _ = raw.set_property_flag("mute", muted);
        }
        mutate_preview_state(&self.inner, |s| {
            s.muted = muted;
        });
    }

    /// Toggles mute state atomically and returns the new `muted` boolean (`true` = muted, `false` = audible).
    pub fn toggle_mute(&self) -> bool {
        let prev = self.inner.muted.fetch_xor(true, Ordering::AcqRel);
        let next = !prev;
        if let Some(raw) = self.current_raw() {
            let _ = raw.set_property_flag("mute", next);
        }
        mutate_preview_state(&self.inner, |s| {
            s.muted = next;
        });
        next
    }

    /// Returns whether preview audio is currently muted (`true` by default).
    pub fn is_muted(&self) -> bool {
        self.inner.muted.load(Ordering::Acquire)
    }

    /// Returns the current live playback position in seconds (`>= 0.0`) with zero blocking,
    /// enabling seamless seek handoff when clicking `Tam Ekran Fragman`.
    pub fn current_time_pos(&self) -> f64 {
        let v = f64::from_bits(self.inner.live_time_pos_bits.load(Ordering::Acquire));
        if v.is_finite() && v > 0.0 {
            v
        } else {
            0.0
        }
    }

    /// Returns a fast snapshot of [`PreviewTrailerState`].
    pub fn state(&self) -> PreviewTrailerState {
        self.inner.state.read().clone()
    }

    /// Subscribes to reactive [`PreviewTrailerState`] updates.
    pub fn subscribe_state(&self) -> watch::Receiver<PreviewTrailerState> {
        self.inner.state_tx.subscribe()
    }

    /// Returns the latest `848×480` opaque BGRA [`VideoFrame`], or `None` when stopped/switching.
    ///
    /// Callers MUST evict replaced frames via `window.drop_image(prev.image)` or
    /// `cx.drop_image(prev.image, None)` to keep VRAM strictly O(1).
    pub fn latest_frame(&self) -> Option<VideoFrame> {
        self.inner.frame_sink.latest()
    }

    /// Returns `true` once the active playback generation has published at least one visible
    /// (non-pitch-black) video frame, or passed the initial 1.8s black-frame skip window.
    pub fn has_visible_frame(&self) -> bool {
        let cur_gen = self.inner.generation.load(Ordering::Acquire);
        cur_gen != 0
            && self.inner.visible_frame_generation.load(Ordering::Acquire) == cur_gen
            && self.inner.frame_sink.latest().is_some()
    }

    /// Subscribes to monotonic frame sequence notifications (`tokio::sync::watch::Receiver<u64>`).
    ///
    /// Fires on every newly rendered frame AND immediately when [`Self::stop`] or a title switch
    /// clears `latest_frame` to `None`.
    pub fn subscribe_frames(&self) -> watch::Receiver<u64> {
        self.inner.frame_sink.subscribe()
    }

    /// Returns `true` if the underlying secondary `libmpv` session is currently initialized.
    pub fn is_initialized(&self) -> bool {
        self.inner.session.lock().is_some()
    }

    /// Returns the currently active preview `media_key`, if any.
    pub fn active_key(&self) -> Option<String> {
        self.inner.state.read().active_key.clone()
    }

    /// Returns the fixed inline render resolution `(848, 480)`.
    pub fn render_size(&self) -> (u32, u32) {
        (PREVIEW_RENDER_WIDTH, PREVIEW_RENDER_HEIGHT)
    }

    /// Cleanly tears down the secondary `libmpv` instance in strict Probe-3 order:
    /// disable update callback -> join render thread -> `mpv_render_context_free` ->
    /// stop & join event thread -> `mpv_terminate_destroy`.
    ///
    /// Idempotent and safe to reuse (a subsequent `play_url` lazily spawns a fresh session).
    pub fn shutdown(&self) {
        self.inner.generation.fetch_add(1, Ordering::SeqCst);
        self.inner.ready_generation.store(0, Ordering::Release);
        self.inner
            .visible_frame_generation
            .store(0, Ordering::Release);
        self.inner
            .live_time_pos_bits
            .store(0.0f64.to_bits(), Ordering::Release);
        self.inner.frame_sink.clear();

        let session = self.inner.session.lock().take();
        if let Some(sess) = session {
            teardown_preview_session(sess);
        }

        let muted = self.is_muted();
        mutate_preview_state(&self.inner, |s| {
            s.active_key = None;
            s.loading = false;
            s.playing = false;
            s.muted = muted;
            s.time_pos = 0.0;
            s.duration = 0.0;
            s.error = None;
        });
    }

    // ------------------------------------------------------------------------
    // Internal Implementation
    // ------------------------------------------------------------------------

    fn current_raw(&self) -> Option<Arc<RawMpv>> {
        self.inner
            .session
            .lock()
            .as_ref()
            .map(|s| Arc::clone(&s.raw))
    }

    fn ensure_session(&self) -> Result<Arc<RawMpv>> {
        let mut guard = self.inner.session.lock();
        if let Some(existing) = guard.as_ref() {
            return Ok(Arc::clone(&existing.raw));
        }

        let lib = MpvLib::load_default()?;
        let raw = Arc::new(RawMpv::create(lib)?);
        let initial_muted = self.is_muted();
        configure_preview_mpv_options(&raw, initial_muted)?;
        raw.initialize()?;

        let session_id = self.inner.next_session_id.fetch_add(1, Ordering::SeqCst);

        let render_engine = PreviewRenderEngine::create(
            Arc::clone(&raw),
            Arc::clone(&self.inner.frame_sink),
            Arc::clone(&self.inner.generation),
            Arc::clone(&self.inner.ready_generation),
            Arc::clone(&self.inner.visible_frame_generation),
            Arc::clone(&self.inner.live_time_pos_bits),
            session_id,
        )?;

        register_preview_observed_properties(&raw);

        // Flush queued startup observe events before starting event loop so stale defaults
        // never race against the caller's immediate `loadfile`.
        let _ = raw.get_property_flag("idle-active");
        for _ in 0..128 {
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
            .name(format!("aether-preview-events-{session_id}"))
            .spawn(move || {
                preview_event_loop(inner_weak, session_id, raw_for_thread, stop_for_thread);
            })
            .context("failed to spawn preview trailer event thread")?;

        *guard = Some(PreviewSession {
            id: session_id,
            raw: Arc::clone(&raw),
            render_engine,
            stop_flag,
            event_thread: Some(event_thread),
        });
        Ok(raw)
    }

    fn play_url_internal(
        &self,
        media_key: String,
        url: String,
        muted: bool,
        headers: Option<&BTreeMap<String, String>>,
    ) -> Result<()> {
        let trimmed = url.trim();
        if trimmed.is_empty() {
            bail!("preview trailer URL cannot be empty");
        }

        // Bump generation and evict previous frame IMMEDIATELY before any work so
        // rapid A -> B switches or stop() cancel in-flight frames deterministically.
        let my_gen = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.inner
            .visible_frame_generation
            .store(0, Ordering::Release);
        self.inner
            .live_time_pos_bits
            .store(0.0f64.to_bits(), Ordering::Release);
        self.inner.frame_sink.clear();

        mutate_preview_state(&self.inner, |s| {
            s.active_key = Some(media_key);
            s.loading = true;
            s.playing = false;
            s.muted = muted;
            s.time_pos = 0.0;
            s.duration = 0.0;
            s.error = None;
        });

        let raw = match self.ensure_session() {
            Ok(r) => r,
            Err(err) => {
                if self.inner.generation.load(Ordering::Acquire) == my_gen {
                    mutate_preview_state(&self.inner, |s| {
                        s.loading = false;
                        s.playing = false;
                        s.error = Some(err.to_string());
                    });
                }
                return Err(err);
            }
        };

        // Abort silently if `stop()` or a newer `play_url()` superseded us during lazy init.
        if self.inner.generation.load(Ordering::Acquire) != my_gen {
            return Ok(());
        }

        // Apply optional per-stream HTTP headers and ALWAYS reset user-agent back to "libmpv"
        // when omitted (IMDb CloudFront requires bare `libmpv` User-Agent).
        super::mpv_ffi::apply_stream_http_headers(&raw, headers);
        let _ = raw.set_property_string("stream-lavf-o", super::mpv_ffi::stream_lavf_o_for_url(trimmed));

        let _ = raw.set_property_flag("mute", muted);
        let _ = raw.set_property_flag("pause", false);

        // Final generation check right before issuing async loadfile.
        if self.inner.generation.load(Ordering::Acquire) != my_gen {
            return Ok(());
        }

        raw.command_async(my_gen, &["loadfile", trimmed, "replace"])?;
        Ok(())
    }
}

impl Drop for PreviewTrailerInner {
    fn drop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        self.frame_sink.clear();
        if let Some(sess) = self.session.lock().take() {
            teardown_preview_session(sess);
        }
    }
}

fn teardown_preview_session(mut sess: PreviewSession) {
    // 1. CRITICAL: Detach callback -> join render thread -> free `mpv_render_context`
    //    BEFORE quitting / destroying `mpv_handle`.
    sess.render_engine.shutdown();

    // 2. Stop & join event thread cleanly.
    sess.stop_flag.store(true, Ordering::SeqCst);
    let _ = sess.raw.command_async(0, &["quit"]);
    sess.raw.wakeup();
    if let Some(handle) = sess.event_thread.take() {
        if handle.thread().id() != thread::current().id() {
            let _ = handle.join();
        }
    }

    // 3. `sess.raw` drops here -> `RawMpv::drop` calls `mpv_terminate_destroy`.
}

fn configure_preview_mpv_options(raw: &RawMpv, initial_muted: bool) -> Result<()> {
    // Strict zero-window embedded software BGRA render context
    raw.set_option_string("vo", "libmpv")?;
    raw.set_option_string("force-window", "no")?;

    // Lightweight inline preview configuration (verified in Probe 3)
    let _ = raw.set_option_string("hwdec", "auto-copy");
    let _ = raw.set_option_string("vid", "auto");
    let _ = raw.set_option_string("aid", "auto");
    let _ = raw.set_option_string("mute", if initial_muted { "yes" } else { "no" });
    let _ = raw.set_option_string("volume", "85");
    let _ = raw.set_option_string("loop-file", "inf");
    let _ = raw.set_option_string("osc", "no");
    let _ = raw.set_option_string("osd-bar", "no");
    let _ = raw.set_option_string("osd-level", "0");
    let _ = raw.set_option_string("sub", "no");
    let _ = raw.set_option_string("sid", "no");
    let _ = raw.set_option_string("sub-auto", "no");
    let _ = raw.set_option_string("config", "no");
    let _ = raw.set_option_string("terminal", "no");
    let _ = raw.set_option_string("ytdl", "no");
    let _ = raw.set_option_string("idle", "yes");
    let _ = raw.set_option_string("keep-open", "no");
    let _ = raw.set_option_string("keepaspect", "yes");
    let _ = raw.set_option_string("background-color", "#000000");
    let _ = raw.set_option_string("input-default-bindings", "no");
    let _ = raw.set_option_string("input-vo-keyboard", "no");
    let _ = raw.set_option_string("cache", "yes");
    let _ = raw.set_option_string("demuxer-max-bytes", "16MiB");
    let _ = raw.set_option_string("demuxer-max-back-bytes", "4MiB");
    let _ = raw.set_option_string("demuxer-readahead-secs", "6");
    let _ = raw.set_option_string("network-timeout", "10");
    for &(name, value) in PREVIEW_MPV_FAST_OPEN_OPTIONS {
        let _ = raw.set_option_string(name, value);
    }

    Ok(())
}

fn register_preview_observed_properties(raw: &RawMpv) {
    let _ = raw.observe_property(OBS_TIME_POS, "time-pos", MPV_FORMAT_DOUBLE);
    let _ = raw.observe_property(OBS_DURATION, "duration", MPV_FORMAT_DOUBLE);
    let _ = raw.observe_property(OBS_PAUSED_FOR_CACHE, "paused-for-cache", MPV_FORMAT_FLAG);
}

fn mutate_preview_state<F>(inner: &PreviewTrailerInner, f: F)
where
    F: FnOnce(&mut PreviewTrailerState),
{
    let maybe_snapshot = {
        let mut guard = inner.state.write();
        let prev = guard.clone();
        f(&mut guard);
        if *guard != prev {
            Some(guard.clone())
        } else {
            None
        }
    };
    if let Some(snapshot) = maybe_snapshot {
        let _ = inner.state_tx.send(snapshot);
    }
}

fn preview_event_loop(
    inner_weak: Weak<PreviewTrailerInner>,
    session_id: u64,
    raw: Arc<RawMpv>,
    stop_flag: Arc<AtomicBool>,
) {
    let mut accepted_gen: u64 = 0;
    let mut started_gen: u64 = 0;
    let mut last_time_broadcast_at = Instant::now()
        .checked_sub(Duration::from_secs(10))
        .unwrap_or_else(Instant::now);
    let mut last_time_broadcast_val: f64 = -1.0;

    while !stop_flag.load(Ordering::SeqCst) {
        // Block indefinitely (-1.0) so the idle/stopped event thread produces ZERO CPU wakes
        // (teardown wakes it immediately via `raw.command_async("quit")` + `raw.wakeup()`).
        let ev_ptr = raw.wait_event_raw(-1.0);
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
                let taken = {
                    let mut guard = inner.session.lock();
                    if guard.as_ref().map(|s| s.id) == Some(session_id) {
                        guard.take()
                    } else {
                        None
                    }
                };
                if let Some(mut sess) = taken {
                    // Free render context BEFORE `raw` drops at loop exit!
                    sess.render_engine.shutdown();
                }
                inner.frame_sink.clear();
                mutate_preview_state(&inner, |s| {
                    s.active_key = None;
                    s.loading = false;
                    s.playing = false;
                    s.time_pos = 0.0;
                    s.duration = 0.0;
                });
                break;
            }

            MPV_EVENT_COMMAND_REPLY => {
                if ev.reply_userdata > 0 {
                    accepted_gen = ev.reply_userdata;
                    let cur_gen = inner.generation.load(Ordering::Acquire);
                    if ev.error < 0 && accepted_gen == cur_gen {
                        let msg = raw.lib().error_string(ev.error);
                        mutate_preview_state(&inner, |s| {
                            s.loading = false;
                            s.playing = false;
                            s.error = Some(msg);
                        });
                    }
                }
            }

            MPV_EVENT_START_FILE => {
                let cur_gen = inner.generation.load(Ordering::Acquire);
                if accepted_gen != 0 && accepted_gen == cur_gen {
                    started_gen = accepted_gen;
                    last_time_broadcast_val = -1.0;
                    inner
                        .live_time_pos_bits
                        .store(0.0f64.to_bits(), Ordering::Release);
                    if let Some(sess) = inner.session.lock().as_ref() {
                        if sess.id == session_id {
                            sess.render_engine.wake_to_drain();
                        }
                    }
                    mutate_preview_state(&inner, |s| {
                        s.loading = true;
                        s.playing = false;
                        s.time_pos = 0.0;
                        s.error = None;
                    });
                }
            }

            MPV_EVENT_FILE_LOADED => {
                let cur_gen = inner.generation.load(Ordering::Acquire);
                if started_gen != 0 && started_gen == cur_gen {
                    let duration = raw.get_property_f64("duration").unwrap_or(0.0);
                    mutate_preview_state(&inner, |s| {
                        s.duration = if duration.is_finite() && duration > 0.0 {
                            duration
                        } else {
                            0.0
                        };
                        s.error = None;
                    });
                }
            }

            MPV_EVENT_PLAYBACK_RESTART => {
                let cur_gen = inner.generation.load(Ordering::Acquire);
                if started_gen != 0 && started_gen == cur_gen {
                    // Only allow frame publishing once libmpv's VO pipeline has switched to
                    // the new file's decoded video frames (zero stale-frame bleed from A -> B).
                    inner.ready_generation.store(cur_gen, Ordering::Release);
                    let buffering = raw.get_property_flag("paused-for-cache").unwrap_or(false);
                    let duration = raw.get_property_f64("duration").unwrap_or(0.0);
                    mutate_preview_state(&inner, |s| {
                        if duration.is_finite() && duration > 0.0 {
                            s.duration = duration;
                        }
                        s.loading = buffering;
                        s.playing = !buffering;
                        s.error = None;
                    });
                }
            }

            MPV_EVENT_END_FILE => {
                let cur_gen = inner.generation.load(Ordering::Acquire);
                if started_gen != 0 && started_gen == cur_gen && !ev.data.is_null() {
                    let end = unsafe { &*(ev.data as *const MpvEventEndFile) };
                    if end.reason == MPV_END_FILE_REASON_ERROR {
                        let reason = raw.lib().error_string(end.error);
                        inner.frame_sink.clear();
                        mutate_preview_state(&inner, |s| {
                            s.loading = false;
                            s.playing = false;
                            s.error = Some(reason);
                        });
                    } else if end.reason != MPV_END_FILE_REASON_REDIRECT
                        && end.reason != MPV_END_FILE_REASON_STOP
                    {
                        mutate_preview_state(&inner, |s| {
                            s.loading = false;
                            s.playing = false;
                        });
                    }
                }
            }

            MPV_EVENT_PROPERTY_CHANGE => {
                if ev.data.is_null() {
                    continue;
                }
                let prop = unsafe { &*(ev.data as *const MpvEventProperty) };
                let cur_gen = inner.generation.load(Ordering::Acquire);
                let is_active_gen = started_gen != 0 && started_gen == cur_gen;

                match ev.reply_userdata {
                    OBS_TIME_POS if is_active_gen && prop.format == MPV_FORMAT_DOUBLE => {
                        if !prop.data.is_null() {
                            let val = unsafe { *(prop.data as *const f64) };
                            if val.is_finite() && val >= 0.0 {
                                inner
                                    .live_time_pos_bits
                                    .store(val.to_bits(), Ordering::Release);
                                let should_broadcast = last_time_broadcast_val < 0.0
                                    || (val - last_time_broadcast_val).abs() >= 0.25
                                    || last_time_broadcast_at.elapsed()
                                        >= Duration::from_millis(200);
                                if should_broadcast {
                                    last_time_broadcast_val = val;
                                    last_time_broadcast_at = Instant::now();
                                    mutate_preview_state(&inner, |s| {
                                        s.time_pos = val;
                                    });
                                }
                            }
                        }
                    }

                    OBS_DURATION if is_active_gen && prop.format == MPV_FORMAT_DOUBLE => {
                        if !prop.data.is_null() {
                            let val = unsafe { *(prop.data as *const f64) };
                            if val.is_finite() && val >= 0.0 {
                                mutate_preview_state(&inner, |s| {
                                    s.duration = val;
                                });
                            }
                        }
                    }

                    OBS_PAUSED_FOR_CACHE if is_active_gen && prop.format == MPV_FORMAT_FLAG => {
                        if !prop.data.is_null() {
                            let buffering = unsafe { *(prop.data as *const c_int) } != 0;
                            if inner.ready_generation.load(Ordering::Acquire) == cur_gen {
                                mutate_preview_state(&inner, |s| {
                                    s.loading = buffering;
                                    s.playing = !buffering;
                                });
                            }
                        }
                    }

                    _ => {}
                }
            }

            _ => {}
        }
    }
}

// ============================================================================
// Unit & Live Verification Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::mpv_ffi::MpvController;

    fn wait_for_frame(
        player: &PreviewTrailerPlayer,
        min_seq: u64,
        timeout: Duration,
    ) -> VideoFrame {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(frame) = player.latest_frame() {
                if frame.seq > min_seq {
                    return frame;
                }
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for PreviewTrailerPlayer frame > seq {min_seq} (state={:?})",
                player.state()
            );
            thread::sleep(Duration::from_millis(12));
        }
    }

    #[test]
    fn lazy_init_mute_controls_and_idle_stop_do_not_spawn_mpv() {
        let player = PreviewTrailerPlayer::new();
        assert!(!player.is_initialized(), "new() must be strictly lazy");
        assert!(player.latest_frame().is_none());
        assert_eq!(player.current_time_pos(), 0.0);
        assert_eq!(player.render_size(), (848, 480));
        assert_eq!(PREVIEW_RENDER_WIDTH % 16, 0);

        let st = player.state();
        assert_eq!(st.active_key, None);
        assert!(!st.loading);
        assert!(!st.playing);
        assert!(st.muted, "preview trailer must default to muted=true");
        assert_eq!(st.time_pos, 0.0);
        assert_eq!(st.duration, 0.0);
        assert_eq!(st.error, None);

        // Mute / unmute & stop before first play must work without initializing libmpv
        assert!(!player.toggle_mute());
        assert!(!player.is_muted());
        assert!(!player.state().muted);
        player.set_muted(true);
        assert!(player.is_muted());
        assert!(player.state().muted);

        player.stop();
        assert!(!player.is_initialized(), "stop() on idle player must remain lazy");

        // Repeated stop() when already stopped must trigger ZERO state or frame watcher wakeups!
        let state_rx = player.subscribe_state();
        let frame_rx = player.subscribe_frames();
        assert!(!state_rx.has_changed().unwrap_or(true));
        assert!(!frame_rx.has_changed().unwrap_or(true));
        for _ in 0..5 {
            player.stop();
        }
        assert!(
            !state_rx.has_changed().unwrap_or(true),
            "repeated stop() while stopped must trigger ZERO state wakeups"
        );
        assert!(
            !frame_rx.has_changed().unwrap_or(true),
            "repeated stop() while stopped must trigger ZERO frame wakeups"
        );

        // Empty URL rejected cleanly without spawning libmpv
        assert!(player.play_url("bad", "   ").is_err());
        assert!(!player.is_initialized());
    }

    #[test]
    fn preview_trailer_decodes_opaque_848x480_bgra_frames_and_letterbox_with_zero_os_window() {
        #[cfg(target_os = "windows")]
        extern "system" {
            fn FindWindowA(lpClassName: *const i8, lpWindowName: *const i8) -> *mut c_void;
        }

        let player = PreviewTrailerPlayer::new();
        let state_rx = player.subscribe_state();
        let frame_rx = player.subscribe_frames();

        // 1. Exact BGRA byte order + opaque 2.39:1 letterbox verification (480x200 inside 848x480)
        player
            .play_url(
                "probe:cinemascope",
                "av://lavfi:color=c=0xFF2040:s=480x200:r=24:d=10",
            )
            .expect("play color probe");
        assert!(player.is_initialized());

        let color_frame = wait_for_frame(&player, 0, Duration::from_secs(5));
        assert_eq!((color_frame.width, color_frame.height), (848, 480));

        let bytes = color_frame
            .image
            .as_bytes(0)
            .expect("preview BGRA frame bytes");
        assert_eq!(bytes.len(), 848 * 480 * 4);

        // Center pixel must be #FF2040 in BGRA (B~64, G~32, R~255, A=255)
        let center_idx = ((240 * 848) + 424) * 4;
        let (b, g, r, a) = (
            bytes[center_idx],
            bytes[center_idx + 1],
            bytes[center_idx + 2],
            bytes[center_idx + 3],
        );
        assert_eq!(a, 255, "video pixel alpha must be 255");
        assert!(
            r >= 245 && g <= 42 && (54..=74).contains(&b),
            "expected BGRA for #FF2040 (B~64, G~32, R~255), got B={b} G={g} R={r} A={a}"
        );

        // Top letterbox row (y=0, x=424) must be opaque cinema black (A=255, no poster bleed!)
        let top_idx = 424 * 4;
        assert_eq!(
            (bytes[top_idx], bytes[top_idx + 1], bytes[top_idx + 2], bytes[top_idx + 3]),
            (0, 0, 0, 255),
            "letterbox bars must be opaque black [0, 0, 0, 255]"
        );

        // Verify ZERO external mpv OS window exists
        #[cfg(target_os = "windows")]
        unsafe {
            let hwnd = FindWindowA(b"mpv\0".as_ptr() as *const i8, std::ptr::null());
            assert!(
                hwnd.is_null(),
                "ZERO external mpv OS window may exist when PreviewTrailerPlayer is active"
            );
        }

        // 2. Live 24fps test pattern cadence + time_pos progression + mute toggle
        let seq_before = *frame_rx.borrow();
        player
            .play_test_pattern("movie:tt15239678")
            .expect("play_test_pattern");
        let first_demo_frame = wait_for_frame(&player, seq_before, Duration::from_secs(5));
        assert_eq!((first_demo_frame.width, first_demo_frame.height), (848, 480));

        // Measure 800ms of live 24fps cadence
        let start = Instant::now();
        let mut last_seq = first_demo_frame.seq;
        let mut frames_seen = 0u64;
        while start.elapsed() < Duration::from_millis(800) {
            let cur = *frame_rx.borrow();
            if cur > last_seq {
                frames_seen += cur - last_seq;
                last_seq = cur;
            }
            thread::sleep(Duration::from_millis(12));
        }
        assert!(
            (8..=32).contains(&frames_seen),
            "expected smooth ~24fps preview cadence over 800ms (8..=32 frames), got {frames_seen}"
        );

        // State watcher & live time_pos reflect active playback
        let st = state_rx.borrow().clone();
        assert_eq!(st.active_key.as_deref(), Some("movie:tt15239678"));
        assert!(st.playing, "expected playing=true, got {st:?}");
        assert!(!st.loading, "expected loading=false, got {st:?}");
        assert!(st.muted, "expected muted=true by default");
        assert!(
            st.duration > 0.0,
            "expected positive lavfi buffered duration, got {}",
            st.duration
        );
        assert!(
            player.current_time_pos() > 0.1,
            "expected live current_time_pos > 0.1s, got {:.3}",
            player.current_time_pos()
        );

        // Live rapid mute toggles without restarting or racing against async property events
        for _ in 0..5 {
            assert!(!player.toggle_mute());
            assert!(!player.is_muted());
            assert!(!player.state().muted);
            assert!(player.toggle_mute());
            assert!(player.is_muted());
            assert!(player.state().muted);
        }
        thread::sleep(Duration::from_millis(60));
        assert!(player.is_muted());
        assert!(player.state().muted);

        // Previous frames must have Arc::strong_count == 1 (ZERO internal retention leak)
        assert_eq!(Arc::strong_count(&color_frame.image), 1);
        assert_eq!(Arc::strong_count(&first_demo_frame.image), 1);

        player.shutdown();
        assert!(!player.is_initialized());
        assert!(player.latest_frame().is_none());
    }

    #[test]
    fn rapid_ab_switch_stop_eviction_and_60fps_throttle_work_cleanly() {
        let player = PreviewTrailerPlayer::new();
        let frame_rx = player.subscribe_frames();

        // Start Title A (Netflix Red #E50914)
        player
            .play_url("movie:A", "av://lavfi:color=c=0xE50914:s=320x180:r=24:d=10")
            .expect("play A");
        let frame_a = wait_for_frame(&player, 0, Duration::from_secs(5));

        // Rapidly switch A -> B -> C (Prime Cyan #00A8E1)
        player
            .play_url("movie:B", "av://lavfi:color=c=0x1ED760:s=320x180:r=24:d=10")
            .expect("play B");
        assert!(
            player.latest_frame().is_none(),
            "switching A -> B must clear latest_frame immediately"
        );
        player
            .play_url_muted(
                "movie:C",
                "av://lavfi:color=c=0x00A8E1:s=320x180:r=24:d=10",
                false,
            )
            .expect("play C unmuted");
        assert!(!player.is_muted());
        assert!(player.latest_frame().is_none());
        assert_eq!(player.active_key().as_deref(), Some("movie:C"));

        // Old frame A must immediately be uniquely owned by us (Arc::strong_count == 1)
        assert_eq!(
            Arc::strong_count(&frame_a.image),
            1,
            "evicted frame A must have strong_count == 1 immediately after switch"
        );
        drop(frame_a);

        // Wait for C's frame and confirm it is Cyan (#00A8E1 -> B~225, G~168, R~0), NEVER Red/Green bleed!
        let seq_after_switch = *frame_rx.borrow();
        let frame_c = wait_for_frame(&player, seq_after_switch, Duration::from_secs(5));
        let bytes = frame_c.image.as_bytes(0).expect("frame C bytes");
        let center = ((240 * 848) + 424) * 4;
        let (b, g, r, a) = (
            bytes[center],
            bytes[center + 1],
            bytes[center + 2],
            bytes[center + 3],
        );
        assert_eq!(a, 255);
        assert!(
            b >= 210 && (155..=180).contains(&g) && r <= 15,
            "expected Cyan #00A8E1 for title C (zero bleed from A/B), got B={b} G={g} R={r}"
        );

        // stop() clears latest_frame immediately, notifies watcher, releases Arc, and blocks late frames
        let seq_before_stop = *frame_rx.borrow();
        player.stop();
        assert!(player.latest_frame().is_none());
        assert!(
            *frame_rx.borrow() > seq_before_stop,
            "stop() must wake frame subscribers so GPUI evicts previous texture immediately"
        );
        assert_eq!(
            Arc::strong_count(&frame_c.image),
            1,
            "stopped frame C must have strong_count == 1 (ZERO VRAM leak)"
        );
        drop(frame_c);

        let st = player.state();
        assert_eq!(st.active_key, None);
        assert!(!st.playing);
        assert!(!st.loading);
        assert_eq!(player.current_time_pos(), 0.0);

        // Wait 200ms after stop() and verify ZERO stray late frames appear
        thread::sleep(Duration::from_millis(200));
        assert!(
            player.latest_frame().is_none(),
            "no stale frame may publish after stop()"
        );

        // Once stopped, repeated stop() calls and idle dwell must emit ZERO state/frame wakeups!
        let state_rx_after_stop = player.subscribe_state();
        let frame_rx_after_stop = player.subscribe_frames();
        for _ in 0..5 {
            player.stop();
        }
        thread::sleep(Duration::from_millis(120));
        assert!(
            !state_rx_after_stop.has_changed().unwrap_or(true),
            "stopped PreviewTrailerPlayer must remain 100% zero-wake on state watch"
        );
        assert!(
            !frame_rx_after_stop.has_changed().unwrap_or(true),
            "stopped PreviewTrailerPlayer must remain 100% zero-wake on frame watch"
        );

        // Verify 60fps source is throttled smoothly via SKIP_RENDERING=1 (no stall, no busy spin)
        let seq_60 = *frame_rx.borrow();
        player
            .play_url_muted(
                "probe:60fps",
                "av://lavfi:testsrc2=size=848x480:rate=60:duration=20",
                true,
            )
            .expect("play 60fps probe");
        let f60 = wait_for_frame(&player, seq_60, Duration::from_secs(5));
        let t0 = Instant::now();
        let mut last = f60.seq;
        let mut count_60 = 0u64;
        while t0.elapsed() < Duration::from_millis(1000) {
            let cur = *frame_rx.borrow();
            if cur > last {
                count_60 += cur - last;
                last = cur;
            }
            thread::sleep(Duration::from_millis(12));
        }
        assert!(
            (15..=40).contains(&count_60),
            "60fps stream must be smoothly throttled to ~25-35fps via SKIP_RENDERING=1, got {count_60}"
        );

        // Shutdown & clean respawn
        player.shutdown();
        assert!(!player.is_initialized());
        let seq_respawn = *frame_rx.borrow();
        player
            .play_test_pattern("movie:respawn")
            .expect("respawn after shutdown");
        let respawn_frame = wait_for_frame(&player, seq_respawn, Duration::from_secs(5));
        assert_eq!((respawn_frame.width, respawn_frame.height), (848, 480));
        player.shutdown();
    }

    #[test]
    fn preview_trailer_runs_concurrently_with_primary_mpv_controller_without_interference() {
        let primary = MpvController::new();
        primary.set_render_size(640, 360);
        primary.play_test_pattern().expect("primary play_test_pattern");

        let preview = PreviewTrailerPlayer::new();
        preview
            .play_test_pattern("movie:concurrent")
            .expect("preview play_test_pattern");

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut primary_ok = false;
        let mut preview_ok = false;
        while Instant::now() < deadline && !(primary_ok && preview_ok) {
            if primary.latest_frame().is_some() {
                primary_ok = true;
            }
            if preview.latest_frame().is_some() {
                preview_ok = true;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(primary_ok, "primary MpvController must produce frames");
        assert!(preview_ok, "secondary PreviewTrailerPlayer must produce frames");

        // Tearing down secondary PreviewTrailerPlayer must leave primary playing cleanly!
        preview.shutdown();
        let p_seq_before = primary.latest_frame().map(|f| f.seq).unwrap_or(0);
        let check_deadline = Instant::now() + Duration::from_secs(3);
        let mut primary_advanced = false;
        while Instant::now() < check_deadline {
            if primary.latest_frame().map(|f| f.seq).unwrap_or(0) > p_seq_before {
                primary_advanced = true;
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            primary_advanced,
            "primary MpvController must keep advancing frames cleanly after PreviewTrailerPlayer shutdown"
        );

        primary.shutdown();
    }

    #[test]
    fn rapid_burst_hover_sweep_and_drop_cleanup() {
        let player = PreviewTrailerPlayer::new();
        let frame_rx = player.subscribe_frames();

        // Simulate aggressive mouse sweep across 5 poster cards in rapid succession
        let colors = [
            ("sweep:1", "av://lavfi:color=c=0xE50914:s=320x180:r=24:d=5"),
            ("sweep:2", "av://lavfi:color=c=0xF5C518:s=320x180:r=24:d=5"),
            ("sweep:3", "av://lavfi:color=c=0x1ED760:s=320x180:r=24:d=5"),
            ("sweep:4", "av://lavfi:color=c=0xA83EB4:s=320x180:r=24:d=5"),
            ("sweep:5", "av://lavfi:color=c=0x1ED760:s=320x180:r=24:d=5"),
        ];
        for (key, url) in colors {
            player.play_url(key, url).expect("rapid sweep play_url");
        }
        assert_eq!(player.active_key().as_deref(), Some("sweep:5"));

        let seq_now = *frame_rx.borrow();
        let final_frame = wait_for_frame(&player, seq_now, Duration::from_secs(5));
        let bytes = final_frame.image.as_bytes(0).expect("final sweep frame bytes");
        let center = ((240 * 848) + 424) * 4;
        let (b, g, r, a) = (
            bytes[center],
            bytes[center + 1],
            bytes[center + 2],
            bytes[center + 3],
        );
        // Signal Green #1ED760 -> B~96, G~215, R~30, A=255
        assert_eq!(a, 255);
        assert!(
            g >= 200 && r <= 45 && (80..=115).contains(&b),
            "expected Signal Green #1ED760 for final sweep:5, got B={b} G={g} R={r}"
        );
        drop(final_frame);

        // Intentionally drop `player` WITHOUT calling shutdown() to prove Drop teardown is crash-free
        drop(player);
    }

    #[test]
    fn black_frame_luma_sampler_and_skip_policy_unit_verified() {
        let w = PREVIEW_RENDER_WIDTH;
        let h = PREVIEW_RENDER_HEIGHT;
        let pixels = (w as usize) * (h as usize);

        // 1. Pure pitch-black opaque BGRA frame (B=0, G=0, R=0, A=255) -> avg_luma == 0 -> held < 1.8s
        let mut black_buf = vec![0u8; pixels * 4];
        for px in black_buf.chunks_exact_mut(4) {
            px[3] = 255;
        }
        assert_eq!(sample_bgra_center_avg_luma(&black_buf, w, h), 0);
        assert!(should_hold_black_initial_frame(0, 0.2, 0.2));
        assert!(should_hold_black_initial_frame(9, 1.4, 1.4));
        // Safety ceiling: once time_pos >= 1.8s OR ready_elapsed >= 1.8s, publish cleanly!
        assert!(!should_hold_black_initial_frame(0, 1.8, 0.5));
        assert!(!should_hold_black_initial_frame(0, 0.5, 1.8));

        // 2. Real visible frame (#FF2040 -> B=64, G=32, R=255, A=255) -> avg_luma ~ 102 -> immediate publish!
        let mut bright_buf = vec![0u8; pixels * 4];
        for px in bright_buf.chunks_exact_mut(4) {
            px[0] = 64;
            px[1] = 32;
            px[2] = 255;
            px[3] = 255;
        }
        let luma = sample_bgra_center_avg_luma(&bright_buf, w, h);
        assert!(luma >= 90, "expected bright luma >= 90, got {luma}");
        assert!(!should_hold_black_initial_frame(luma, 0.0, 0.0));
    }

    #[test]
    fn preview_trailer_skips_initial_black_frames_until_visible_scene_or_1800ms_cap() {
        let player = PreviewTrailerPlayer::new();
        assert!(!player.has_visible_frame());

        // Feed a pure pitch-black 24fps lavfi stream: MUST hold back frame during initial ~0.5s
        // so the crisp poster/backdrop stays visible, then eventually publish once >= 1.8s elapses!
        player
            .play_url("probe:black-intro", "av://lavfi:color=c=0x000000:s=320x180:r=24:d=5")
            .expect("play black clip");

        // During the first ~450ms, pitch-black frame must NOT be published
        thread::sleep(Duration::from_millis(450));
        assert!(
            player.latest_frame().is_none() && !player.has_visible_frame(),
            "pitch-black initial frames (< 1.8s) must be held back to avoid black flash over backdrop"
        );

        // Switching immediately to a visible colorful scene publishes right away (<< 1.8s)!
        let switch_t0 = Instant::now();
        player
            .play_url("probe:scene", "av://lavfi:color=c=0xFF2040:s=320x180:r=24:d=5")
            .expect("play visible clip");
        let vis_frame = wait_for_frame(&player, 0, Duration::from_secs(3));
        assert!(
            switch_t0.elapsed() < Duration::from_millis(1400),
            "visible scene must publish immediately without waiting for 1.8s cap"
        );
        assert!(player.has_visible_frame());
        assert_eq!((vis_frame.width, vis_frame.height), (848, 480));

        player.stop();
        assert!(!player.has_visible_frame());
        player.shutdown();
    }

    #[test]
    fn dark_intro_probe_throttle_fast_open_options_and_user_agent_reset_work() {
        // 1. Dark-intro visible-frame probe throttle: immediate first probe, >= 60ms thereafter
        assert!(!should_skip_preview_frame(true, false, None, false, None));
        assert!(should_skip_preview_frame(
            true,
            true,
            Some(Duration::from_millis(16)),
            false,
            None
        ));
        assert!(should_skip_preview_frame(
            true,
            true,
            Some(Duration::from_millis(59)),
            false,
            None
        ));
        assert!(!should_skip_preview_frame(
            true,
            true,
            Some(Duration::from_millis(60)),
            false,
            None
        ));
        // Normal playback still uses the 28ms ceiling
        assert!(should_skip_preview_frame(
            false,
            true,
            Some(Duration::from_millis(10)),
            true,
            Some(Duration::from_millis(16))
        ));
        assert!(!should_skip_preview_frame(
            false,
            true,
            Some(Duration::from_millis(10)),
            true,
            Some(Duration::from_millis(28))
        ));

        // 2. Fast-open & reconnect option table completeness
        for required in [
            ("load-scripts", "no"),
            ("load-stats-overlay", "no"),
            ("load-osd-console", "no"),
            ("load-auto-profiles", "no"),
            ("demuxer-lavf-probesize", "1000000"),
            ("demuxer-lavf-analyzeduration", "1.0"),
        ] {
            assert!(
                PREVIEW_MPV_FAST_OPEN_OPTIONS.contains(&required),
                "missing preview fast-open option {required:?}"
            );
        }
        assert!(PREVIEW_MPV_FAST_OPEN_OPTIONS
            .iter()
            .any(|&(k, v)| k == "stream-lavf-o" && v.contains("reconnect=1")));

        // 3. Live PreviewTrailerPlayer verifies options applied AND user-agent resets to "libmpv"
        if crate::player::mpv_ffi::discover_libmpv_path().is_none()
            && std::env::var_os("CI").is_some()
        {
            return;
        }
        let player = PreviewTrailerPlayer::new();
        let mut custom_hdrs = BTreeMap::new();
        custom_hdrs.insert("User-Agent".to_string(), "PoisonedAgent/9.9".to_string());
        player
            .play_url_with_headers(
                "ua:custom",
                "av://lavfi:color=c=0x1ED760:s=320x180:r=24:d=4",
                &custom_hdrs,
            )
            .expect("play preview with custom UA");

        {
            let raw = player.current_raw().expect("initialized preview raw");
            assert_eq!(
                raw.get_property_string("user-agent")
                    .ok()
                    .flatten()
                    .as_deref(),
                Some("PoisonedAgent/9.9")
            );
            assert_eq!(
                raw.get_property_string("load-scripts")
                    .ok()
                    .flatten()
                    .as_deref(),
                Some("no")
            );
            assert_eq!(
                raw.get_property_string("demuxer-lavf-probesize")
                    .ok()
                    .flatten()
                    .as_deref(),
                Some("1000000")
            );
        }

        // Next preview omits User-Agent -> MUST reset back to bare "libmpv"!
        player
            .play_url(
                "ua:default",
                "av://lavfi:color=c=0x00A8E1:s=320x180:r=24:d=4",
            )
            .expect("play preview with default UA");
        {
            let raw = player.current_raw().expect("initialized preview raw");
            assert_eq!(
                raw.get_property_string("user-agent")
                    .ok()
                    .flatten()
                    .as_deref(),
                Some(crate::player::mpv_ffi::DEFAULT_MPV_USER_AGENT)
            );
        }

        player.shutdown();
    }

    #[test]
    #[ignore = "live network test resolving real IMDb 1080p MP4 trailer for Dune: Part Two"]
    fn live_imdb_trailer_decodes_in_preview_trailer_player() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        let resolved = rt
            .block_on(crate::api::trailer::resolve_trailer_stream(
                "tt15239678",
                &[],
                "Dune: Part Two",
            ))
            .expect("resolve live Dune: Part Two IMDb trailer");
        assert!(resolved.stream_url.starts_with("http"));

        let player = PreviewTrailerPlayer::new();
        let frame_rx = player.subscribe_frames();
        let t0 = Instant::now();
        player
            .play_url_with_headers(
                "movie:tt15239678",
                &resolved.stream_url,
                &resolved.http_headers,
            )
            .expect("play live IMDb trailer");

        let first = wait_for_frame(&player, 0, Duration::from_secs(12));
        let ttff_ms = t0.elapsed().as_millis();
        assert_eq!((first.width, first.height), (848, 480));
        let bytes = first.image.as_bytes(0).expect("live trailer BGRA bytes");
        assert_eq!(bytes[3], 255, "live trailer pixels must be opaque A=255");

        // Let live trailer advance for ~1.0s and count delivered frames
        let mut last_seq = first.seq;
        let mut frames = 0u64;
        let sample_start = Instant::now();
        while sample_start.elapsed() < Duration::from_secs(1) {
            let cur = *frame_rx.borrow();
            if cur > last_seq {
                frames += cur - last_seq;
                last_seq = cur;
            }
            thread::sleep(Duration::from_millis(12));
        }
        let st = player.state();
        let pos = player.current_time_pos();
        println!(
            "LIVE_PREVIEW_TRAILER key={:?} source={} ttff={}ms fps_1s={} pos={:.2}s dur={:.2}s muted={}",
            st.active_key, resolved.source_label, ttff_ms, frames, pos, st.duration, st.muted
        );
        assert!(frames >= 12, "expected smooth live trailer frames/sec >= 12, got {frames}");
        assert!(st.playing, "expected playing=true, got {st:?}");
        assert!(st.duration >= 30.0, "expected real trailer duration >= 30s, got {}", st.duration);
        assert!(pos >= 0.3, "expected advancing live time_pos >= 0.3s, got {pos:.3}s");

        // Mute toggle & clean stop + Arc::strong_count == 1 check
        assert!(!player.toggle_mute());
        assert!(player.toggle_mute());
        player.stop();
        assert!(player.latest_frame().is_none());
        assert_eq!(Arc::strong_count(&first.image), 1);
        player.shutdown();
    }
}
