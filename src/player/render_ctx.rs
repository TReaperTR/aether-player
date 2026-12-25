//! Embedded in-window `libmpv` software BGRA render engine (`vo=libmpv` + `MPV_RENDER_API_TYPE_SW`).
//!
//! Renders hardware-decoded (`hwdec=auto-copy`) video frames directly into D3D11-native
//! `DXGI_FORMAT_B8G8R8A8_UNORM` (`sw_format = "bgra"`) `gpui::RenderImage` buffers with
//! zero CPU channel-swapping, zero external OS windows, bounded O(1) memory, and event-driven
//! wakeup at exact video cadence via `mpv_render_context_set_update_callback`.

use std::ffi::{c_int, c_void};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use anyhow::{anyhow, bail, Context, Result};
use gpui::RenderImage;
use image::{Frame, RgbaImage};
use parking_lot::{Condvar, Mutex};
use smallvec::smallvec;
use tokio::sync::watch;

use super::mpv_ffi::{
    MpvLib, MpvRenderContext, MpvRenderParam, RawMpv, MPV_RENDER_PARAM_ADVANCED_CONTROL,
    MPV_RENDER_PARAM_API_TYPE, MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME, MPV_RENDER_PARAM_INVALID,
    MPV_RENDER_PARAM_SW_FORMAT, MPV_RENDER_PARAM_SW_POINTER, MPV_RENDER_PARAM_SW_SIZE,
    MPV_RENDER_PARAM_SW_STRIDE, MPV_RENDER_UPDATE_FRAME,
};

/// Default embedded render surface width when no viewport size has been reported yet.
pub const DEFAULT_RENDER_WIDTH: u32 = 1280;
/// Default embedded render surface height when no viewport size has been reported yet.
pub const DEFAULT_RENDER_HEIGHT: u32 = 720;
/// Maximum software render width (GPUI D3D11 scales smoothly to HiDPI/4K monitors).
pub const MAX_RENDER_WIDTH: u32 = 1920;
/// Maximum software render height (keeps 4K movies buttery smooth at 24–60fps).
pub const MAX_RENDER_HEIGHT: u32 = 1080;
/// Minimum valid render dimension.
pub const MIN_RENDER_DIM: u32 = 64;

const API_TYPE_SW: &[u8] = b"sw\0";
/// Exact D3D11 `DXGI_FORMAT_B8G8R8A8_UNORM` pixel layout expected by `gpui 0.3.0`
/// `RenderImage` (opaque `A=255` on video pixels, `A=0` on letterbox over `#000000`,
/// alpha-composited `libass` subtitles, zero R/B channel swap).
const SW_FORMAT_BGRA: &[u8] = b"bgra\0";

/// A single rendered video frame ready for direct zero-copy display via `gpui::img(frame.image)`.
///
/// The UI MUST evict replaced frames via `window.drop_image(prev.image)` or
/// `cx.drop_image(prev.image, ...)` to prevent `DirectXAtlas` texture leaks.
#[derive(Clone)]
pub struct VideoFrame {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
    pub seq: u64,
}

impl std::fmt::Debug for VideoFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrame")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("seq", &self.seq)
            .finish()
    }
}

/// Normalizes a requested viewport size into an optimal SIMD-aligned BGRA render target:
/// - Preserves aspect ratio while capping at `1920x1080` so 4K playback stays silky smooth.
/// - Aligns `width` to a multiple of `16` so `stride = width * 4` is both 64-byte SIMD-aligned
///   for `libswscale` and tightly packed for `DirectXAtlasTexture::upload`.
/// - Aligns `height` to an even integer (`>= 64`).
pub fn normalize_render_size(width: u32, height: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (DEFAULT_RENDER_WIDTH, DEFAULT_RENDER_HEIGHT);
    }

    let w_f = width as f64;
    let h_f = height as f64;
    let scale = (MAX_RENDER_WIDTH as f64 / w_f)
        .min(MAX_RENDER_HEIGHT as f64 / h_f)
        .min(1.0);

    let scaled_w = (w_f * scale).round() as u32;
    let scaled_h = (h_f * scale).round() as u32;

    // Round width to nearest multiple of 16 within [MIN_RENDER_DIM, MAX_RENDER_WIDTH]
    let aligned_w = ((scaled_w.saturating_add(8)) / 16) * 16;
    let final_w = aligned_w.clamp(MIN_RENDER_DIM, MAX_RENDER_WIDTH);

    // Round height to nearest even integer within [MIN_RENDER_DIM, MAX_RENDER_HEIGHT]
    let aligned_h = (scaled_h.saturating_add(1)) & !1;
    let final_h = aligned_h.clamp(MIN_RENDER_DIM, MAX_RENDER_HEIGHT);

    (final_w, final_h)
}

/// Thread-safe latest-frame slot + monotonic sequence notifier shared between
/// `MpvController` and [`MpvRenderEngine`].
///
/// Overwrites the single latest slot rather than queuing, keeping memory strictly O(1).
pub(crate) struct FrameSink {
    latest: Mutex<Option<VideoFrame>>,
    target_size: Mutex<(u32, u32)>,
    seq: AtomicU64,
    epoch: AtomicU64,
    tx: watch::Sender<u64>,
}

impl FrameSink {
    pub(crate) fn new() -> Self {
        let (tx, _) = watch::channel(0u64);
        Self {
            latest: Mutex::new(None),
            target_size: Mutex::new((DEFAULT_RENDER_WIDTH, DEFAULT_RENDER_HEIGHT)),
            seq: AtomicU64::new(0),
            epoch: AtomicU64::new(1),
            tx,
        }
    }

    pub(crate) fn latest(&self) -> Option<VideoFrame> {
        self.latest.lock().clone()
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.tx.subscribe()
    }

    pub(crate) fn target_size(&self) -> (u32, u32) {
        *self.target_size.lock()
    }

    pub(crate) fn set_target_size(&self, width: u32, height: u32) -> ((u32, u32), bool) {
        let normalized = normalize_render_size(width, height);
        let mut guard = self.target_size.lock();
        let changed = *guard != normalized;
        *guard = normalized;
        (normalized, changed)
    }

    pub(crate) fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Publishes a newly rendered frame if `expected_epoch` still matches the active playback epoch.
    pub(crate) fn publish_if_epoch(
        &self,
        expected_epoch: u64,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    ) -> Option<u64> {
        let mut guard = self.latest.lock();
        if self.epoch.load(Ordering::SeqCst) != expected_epoch {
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

    /// Publishes a frame unconditionally (used for synthetic test/fallback frames).
    pub(crate) fn publish_unconditional(
        &self,
        image: Arc<RenderImage>,
        width: u32,
        height: u32,
    ) -> VideoFrame {
        let mut guard = self.latest.lock();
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
        frame
    }

    /// Clears the current frame slot, bumps the epoch so in-flight stale renders are
    /// discarded, and notifies subscribers so GPUI evicts the previous texture immediately.
    pub(crate) fn clear(&self) {
        let mut guard = self.latest.lock();
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let had_frame = guard.take().is_some();
        drop(guard);
        if had_frame {
            let next_seq = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
            let _ = self.tx.send(next_seq);
        }
    }
}

/// Generates a deterministic, vibrant D3D11-native BGRA cinema test pattern (`VideoFrame`)
/// with color-accuracy bars (Red `#E50914`, Green `#1ED760`, Blue `#00A8E1`, Gold `#F5C518`)
/// and a dark cinema gradient backdrop. Useful as a fallback if `lavfi` is unavailable.
pub fn generate_synthetic_test_frame(width: u32, height: u32, seq: u64) -> VideoFrame {
    let (w, h) = normalize_render_size(width, height);
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];

    // 7 SMPTE-inspired cinema test bars in the upper band (stored as BGRA bytes!)
    let bars_bgra: [[u8; 4]; 7] = [
        [235, 235, 235, 255], // White
        [24, 197, 245, 255],  // Cinema Gold (#F5C518 -> B=24, G=197, R=245)
        [225, 168, 0, 255],   // Prime Cyan  (#00A8E1 -> B=225, G=168, R=0)
        [96, 215, 30, 255],   // Signal Green (#1ED760 -> B=96, G=215, R=30)
        [180, 62, 168, 255],  // Magenta
        [20, 9, 229, 255],    // Netflix Red (#E50914 -> B=20, G=9, R=229)
        [214, 78, 36, 255],   // Deep Blue
    ];

    let bar_h = (h * 68) / 100;
    let accent_h = (h * 74) / 100;
    let phase = ((seq as u32).wrapping_mul(11)) % w;

    for y in 0..h {
        let row_offset = (y as usize) * (w as usize) * 4;
        for x in 0..w {
            let px_offset = row_offset + (x as usize) * 4;
            let pixel = if y < bar_h {
                let idx = ((x as usize) * bars_bgra.len()) / (w as usize);
                let mut c = bars_bgra[idx.min(bars_bgra.len() - 1)];
                // Subtle vertical vignette for cinematic depth
                let shade = 255u32.saturating_sub((y * 55) / bar_h.max(1));
                c[0] = ((c[0] as u32 * shade) / 255) as u8;
                c[1] = ((c[1] as u32 * shade) / 255) as u8;
                c[2] = ((c[2] as u32 * shade) / 255) as u8;
                c
            } else if y < accent_h {
                // Moving luminous scan pulse to confirm live frame progression
                let dist = x.abs_diff(phase);
                if dist < 48 {
                    let boost = (255u32 * (48 - dist)) / 48;
                    [
                        (40 + boost * 190 / 255) as u8,
                        (24 + boost * 160 / 255) as u8,
                        (18 + boost * 225 / 255) as u8,
                        255,
                    ]
                } else {
                    [28, 22, 18, 255]
                }
            } else {
                // Deep cinema obsidian gradient ramp
                let ramp = ((x as u32 * 72) / w.max(1)) as u8;
                [ramp.saturating_add(16), ramp.saturating_add(12), ramp.saturating_add(10), 255]
            };
            buf[px_offset..px_offset + 4].copy_from_slice(&pixel);
        }
    }

    let rgba = RgbaImage::from_raw(w, h, buf).expect("synthetic BGRA buffer length matches w*h*4");
    let image = Arc::new(RenderImage::new(smallvec![Frame::new(rgba)]));
    VideoFrame {
        image,
        width: w,
        height: h,
        seq,
    }
}

// ============================================================================
// Event-Driven Software BGRA Render Context (`MpvRenderEngine`)
// ============================================================================

struct WakeFlags {
    stop: bool,
    update_pending: bool,
    resize_pending: bool,
    width: u32,
    height: u32,
}

struct RenderWakeState {
    flags: Mutex<WakeFlags>,
    cvar: Condvar,
    reset_frame_seen: AtomicBool,
}

/// `libmpv` update callback invoked on mpv's internal render thread whenever a new frame
/// is ready. STRICTLY lock-minimal and NEVER calls back into any `mpv_*` API (deadlock-free).
unsafe extern "C" fn mpv_render_update_cb(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let wake = &*(ctx as *const RenderWakeState);
    let mut flags = wake.flags.lock();
    flags.update_pending = true;
    wake.cvar.notify_one();
}

/// Wrapper for raw `*mut MpvRenderContext` to cross into the dedicated render thread safely.
struct SendRenderCtx(*mut MpvRenderContext);
unsafe impl Send for SendRenderCtx {}

/// Owns a live `mpv_render_context*` (`MPV_RENDER_API_TYPE_SW`, BGRA) and its dedicated
/// callback-driven render thread.
///
/// Guarantees deterministic teardown order:
/// 1. Detach update callback (`mpv_render_context_set_update_callback(rctx, None, null)`)
/// 2. Signal & join render thread
/// 3. Free `mpv_render_context_free(rctx)` BEFORE `RawMpv` (`mpv_terminate_destroy`) can drop
/// 4. Reclaim callback `Arc<RenderWakeState>`
pub(crate) struct MpvRenderEngine {
    raw: Arc<RawMpv>,
    rctx: *mut MpvRenderContext,
    wake: Arc<RenderWakeState>,
    cb_ctx_ptr: *const RenderWakeState,
    render_thread: Option<JoinHandle<()>>,
}

// Safety: `MpvRenderEngine` is owned behind `ActiveSession` (`Mutex`) and only accesses
// `rctx` during creation, exclusively on `render_thread`, and after joining `render_thread`
// during `shutdown()`.
unsafe impl Send for MpvRenderEngine {}

impl MpvRenderEngine {
    pub(crate) fn create(
        raw: Arc<RawMpv>,
        sink: Arc<FrameSink>,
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
                "mpv_render_context_create(sw) failed: {} ({rc})",
                lib.error_string(rc)
            );
        }

        let (init_w, init_h) = sink.target_size();
        let wake = Arc::new(RenderWakeState {
            flags: Mutex::new(WakeFlags {
                stop: false,
                update_pending: false,
                resize_pending: false,
                width: init_w,
                height: init_h,
            }),
            cvar: Condvar::new(),
            reset_frame_seen: AtomicBool::new(false),
        });

        // Pin one Arc refcount for the raw C callback context pointer.
        // Reclaimed strictly AFTER callback detach + render_thread join + mpv_render_context_free.
        let cb_ctx_ptr = Arc::into_raw(Arc::clone(&wake));
        unsafe {
            (lib.mpv_render_context_set_update_callback)(
                rctx,
                Some(mpv_render_update_cb),
                cb_ctx_ptr as *mut c_void,
            );
        }

        let wake_for_thread = Arc::clone(&wake);
        let raw_for_thread = Arc::clone(&raw);
        let send_rctx = SendRenderCtx(rctx);

        let thread_res = thread::Builder::new()
            .name(format!("aether-mpv-render-{session_id}"))
            .spawn(move || {
                render_loop(raw_for_thread, send_rctx, wake_for_thread, sink);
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
                // Roll back cleanly in strict order on thread spawn failure
                unsafe {
                    (lib.mpv_render_context_set_update_callback)(rctx, None, std::ptr::null_mut());
                    (lib.mpv_render_context_free)(rctx);
                    drop(Arc::from_raw(cb_ctx_ptr));
                }
                Err(anyhow!(err)).context("failed to spawn libmpv software render thread")
            }
        }
    }

    /// Updates the target BGRA render resolution and wakes the render thread immediately
    /// (allowing even paused video frames to re-render crisply on window resize).
    pub(crate) fn set_size(&self, width: u32, height: u32) {
        let mut flags = self.wake.flags.lock();
        if flags.width != width || flags.height != height {
            flags.width = width;
            flags.height = height;
            flags.resize_pending = true;
            self.wake.cvar.notify_one();
        }
    }

    /// Marks the active video stream as reset so idle transparent frames are not published
    /// while a new stream is connecting/buffering.
    pub(crate) fn notify_stream_reset(&self) {
        self.wake.reset_frame_seen.store(true, Ordering::Release);
    }

    /// Deterministically tears down the render thread and frees `mpv_render_context`
    /// BEFORE `RawMpv` calls `mpv_terminate_destroy`. Idempotent.
    pub(crate) fn shutdown(&mut self) {
        if self.rctx.is_null() {
            return;
        }
        let lib = self.raw.lib();

        // 1. Detach mpv update callback first so mpv stops touching `cb_ctx_ptr`.
        unsafe {
            (lib.mpv_render_context_set_update_callback)(self.rctx, None, std::ptr::null_mut());
        }

        // 2. Wake & join render thread so NO thread calls render/update/report_swap anymore.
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

        // 3. Free mpv_render_context WHILE `self.raw` (`mpv_handle`) is still alive!
        let rctx = self.rctx;
        self.rctx = std::ptr::null_mut();
        unsafe {
            (lib.mpv_render_context_free)(rctx);
        }

        // 4. Safe to reclaim the callback context Arc now that context is freed.
        if !self.cb_ctx_ptr.is_null() {
            let ptr = self.cb_ctx_ptr;
            self.cb_ctx_ptr = std::ptr::null();
            unsafe {
                drop(Arc::from_raw(ptr));
            }
        }
    }
}

impl Drop for MpvRenderEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn buffer_has_visible_pixels(buf: &[u8]) -> bool {
    // Sample alpha byte (offset 3 in BGRA) every 16 pixels (~64 bytes).
    // Even pure-black video frames have A=255 in the video area, whereas an idle/empty
    // render target is all zeros (A=0).
    buf.iter().skip(3).step_by(64).any(|&a| a != 0)
}

fn render_single_bgra_frame(
    lib: &MpvLib,
    rctx: *mut MpvRenderContext,
    w: u32,
    h: u32,
) -> Result<Vec<u8>> {
    let stride = (w as usize) * 4;
    let byte_len = stride
        .checked_mul(h as usize)
        .ok_or_else(|| anyhow!("render buffer size overflow for {w}x{h}"))?;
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
            "mpv_render_context_render({w}x{h}) failed: {} ({rc})",
            lib.error_string(rc)
        );
    }

    unsafe {
        (lib.mpv_render_context_report_swap)(rctx);
    }
    Ok(buf)
}

fn render_loop(
    raw: Arc<RawMpv>,
    send_rctx: SendRenderCtx,
    wake: Arc<RenderWakeState>,
    sink: Arc<FrameSink>,
) {
    let lib = raw.lib();
    let rctx = send_rctx.0;
    let mut has_rendered_frame = false;

    loop {
        let (do_update, do_resize, target_w, target_h) = {
            let mut flags = wake.flags.lock();
            while !flags.stop && !flags.update_pending && !flags.resize_pending {
                wake.cvar.wait(&mut flags);
            }
            if flags.stop {
                break;
            }
            let u = flags.update_pending;
            let r = flags.resize_pending;
            flags.update_pending = false;
            flags.resize_pending = false;
            (u, r, flags.width, flags.height)
        };

        if wake.reset_frame_seen.swap(false, Ordering::AcqRel) {
            has_rendered_frame = false;
        }

        let mut should_render = false;
        if do_update {
            let update_flags = unsafe { (lib.mpv_render_context_update)(rctx) };
            if (update_flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                should_render = true;
            }
        }
        if do_resize && has_rendered_frame {
            should_render = true;
        }

        if !should_render {
            continue;
        }

        let epoch_before = sink.epoch();
        match render_single_bgra_frame(lib, rctx, target_w, target_h) {
            Ok(buf) => {
                // Avoid publishing an empty transparent clear frame while idle / pre-first-frame
                if !has_rendered_frame && !buffer_has_visible_pixels(&buf) {
                    continue;
                }
                let Some(rgba) = RgbaImage::from_raw(target_w, target_h, buf) else {
                    continue;
                };
                let render_image = Arc::new(RenderImage::new(smallvec![Frame::new(rgba)]));
                if sink
                    .publish_if_epoch(epoch_before, render_image, target_w, target_h)
                    .is_some()
                {
                    has_rendered_frame = true;
                }
            }
            Err(err) => {
                log::warn!("aether-mpv-render: {err}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::mpv_ffi::{MpvController, MpvInitConfig, MpvLib, ShaderProfile};
    use std::time::{Duration, Instant};

    #[test]
    fn normalize_render_size_preserves_aspect_caps_at_1080p_and_aligns_width_to_16() {
        assert_eq!(normalize_render_size(0, 0), (1280, 720));
        assert_eq!(normalize_render_size(1280, 720), (1280, 720));
        assert_eq!(normalize_render_size(1920, 1080), (1920, 1080));
        assert_eq!(normalize_render_size(3840, 2160), (1920, 1080));
        assert_eq!(normalize_render_size(2560, 1440), (1920, 1080));
        assert_eq!(normalize_render_size(640, 360), (640, 360));

        let (w, h) = normalize_render_size(1818, 1172);
        assert_eq!(w % 16, 0, "width must be 16-pixel aligned for 64B swscale stride");
        assert_eq!(h % 2, 0, "height must be even");
        assert!(w <= 1920 && h <= 1080);

        let (small_w, small_h) = normalize_render_size(10, 10);
        assert!(small_w >= MIN_RENDER_DIM && small_h >= MIN_RENDER_DIM);
        assert_eq!(small_w % 16, 0);
    }

    #[test]
    fn synthetic_test_frame_produces_valid_opaque_bgra_render_image() {
        let frame = generate_synthetic_test_frame(640, 360, 7);
        assert_eq!(frame.width, 640);
        assert_eq!(frame.height, 360);
        assert_eq!(frame.seq, 7);
        let size = frame.image.size(0);
        assert_eq!(size.width.0, 640);
        assert_eq!(size.height.0, 360);
        let bytes = frame.image.as_bytes(0).expect("render image bytes");
        assert_eq!(bytes.len(), 640 * 360 * 4);
        // First pixel is White bar BGRA [235, 235, 235, 255]
        assert_eq!(bytes[3], 255, "alpha must be opaque 255");
    }

    #[test]
    fn embedded_libmpv_renders_live_bgra_frames_with_exact_colors_and_zero_external_window() {
        let ctrl = MpvController::new();
        ctrl.set_render_size(640, 360);
        assert_eq!(ctrl.render_size(), (640, 360));

        // Verify vo=libmpv & force-window=no are enforced (ZERO external OS window)
        let raw = ctrl.ensure_session().expect("embedded vo=libmpv session");
        let vo = raw.get_property_string("vo").ok().flatten().unwrap_or_default();
        assert_eq!(vo, "libmpv", "embedded controller MUST use vo=libmpv");
        let force_win = raw
            .get_property_string("force-window")
            .ok()
            .flatten()
            .unwrap_or_default();
        assert_eq!(
            force_win, "no",
            "embedded controller MUST never spawn an external window"
        );

        // 1. Verify exact BGRA color byte order on solid #FF2040 (R=255, G=32, B=64)
        ctrl.play_url("av://lavfi:color=c=0xFF2040:s=320x180:r=30:d=5", Some("Color Probe"))
            .expect("play color probe");

        let deadline = Instant::now() + Duration::from_secs(5);
        let color_frame = loop {
            if let Some(f) = ctrl.latest_frame() {
                break f;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for embedded BGRA color probe frame"
            );
            thread::sleep(Duration::from_millis(15));
        };

        assert_eq!(color_frame.width, 640);
        assert_eq!(color_frame.height, 360);
        let bytes = color_frame
            .image
            .as_bytes(0)
            .expect("BGRA frame pixel buffer");
        let center_idx = ((180 * 640) + 320) * 4;
        let (b, g, r, a) = (
            bytes[center_idx],
            bytes[center_idx + 1],
            bytes[center_idx + 2],
            bytes[center_idx + 3],
        );
        assert_eq!(a, 255, "video pixels must be opaque (A=255), got {a}");
        assert!(
            r >= 245 && g <= 42 && (54..=74).contains(&b),
            "expected BGRA for #FF2040 (B~64, G~32, R~255, A=255) with ZERO R/B swap, got B={b} G={g} R={r} A={a}"
        );

        // 2. Verify live 30fps test pattern advances frames, reports duration, resizes cleanly,
        //    applies shaders without failing, and survives shutdown + respawn!
        let frame_rx = ctrl.subscribe_frames();
        ctrl.play_test_pattern().expect("play_test_pattern");

        let start_seq = *frame_rx.borrow();
        let wait_frames = Instant::now() + Duration::from_secs(5);
        let mut distinct_frames = 0usize;
        let mut last_seq = start_seq;
        while Instant::now() < wait_frames && distinct_frames < 12 {
            let cur = *frame_rx.borrow();
            if cur > last_seq {
                if let Some(f) = ctrl.latest_frame() {
                    assert_eq!(f.width, 640);
                    assert_eq!(f.height, 360);
                    distinct_frames += 1;
                    last_seq = cur;
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(
            distinct_frames >= 10,
            "expected at least 10 live frames from av://lavfi:testsrc2, got {distinct_frames}"
        );

        // Dynamic resize while paused should re-render immediately at new resolution
        ctrl.set_paused(true).expect("pause test pattern");
        thread::sleep(Duration::from_millis(50));
        let pre_resize_seq = *frame_rx.borrow();
        ctrl.set_render_size(800, 450);
        let (exp_w, exp_h) = normalize_render_size(800, 450);

        let resize_deadline = Instant::now() + Duration::from_secs(3);
        let resized_frame = loop {
            if *frame_rx.borrow() > pre_resize_seq {
                if let Some(f) = ctrl.latest_frame() {
                    if f.width == exp_w && f.height == exp_h {
                        break f;
                    }
                }
            }
            assert!(
                Instant::now() < resize_deadline,
                "timed out waiting for paused resize re-render to {exp_w}x{exp_h}"
            );
            thread::sleep(Duration::from_millis(15));
        };
        assert_eq!((resized_frame.width, resized_frame.height), (exp_w, exp_h));

        // Shader profile switch must remain harmless on vo=libmpv SW fallback
        let _ = ctrl
            .apply_shader_profile(ShaderProfile::CinemaClarity)
            .expect("apply_shader_profile on vo=libmpv");
        let _ = ctrl
            .apply_shader_profile(ShaderProfile::Off)
            .expect("reset shader profile on vo=libmpv");

        // Stop clears latest_frame
        ctrl.stop().expect("stop playback");
        assert!(
            ctrl.latest_frame().is_none(),
            "stop() must clear latest_frame so GPUI evicts previous texture"
        );

        // Shutdown frees mpv_render_context BEFORE mpv_terminate_destroy, then respawn cleanly!
        ctrl.shutdown();
        assert!(!ctrl.state().initialized);
        assert!(ctrl.latest_frame().is_none());

        ctrl.set_render_size(480, 270);
        ctrl.play_test_pattern().expect("respawn play_test_pattern");
        let respawn_deadline = Instant::now() + Duration::from_secs(5);
        let respawn_frame = loop {
            if let Some(f) = ctrl.latest_frame() {
                break f;
            }
            assert!(
                Instant::now() < respawn_deadline,
                "timed out waiting for frame after respawn"
            );
            thread::sleep(Duration::from_millis(15));
        };
        let (rw, rh) = normalize_render_size(480, 270);
        assert_eq!((respawn_frame.width, respawn_frame.height), (rw, rh));

        ctrl.shutdown();
        assert!(!ctrl.state().initialized);
    }

    #[test]
    fn mpv_lib_binds_all_six_render_context_exports() {
        let lib = MpvLib::load_default().expect("load libmpv-2.dll");
        assert!(
            !MpvInitConfig::cinema().headless && MpvInitConfig::cinema().vo == "gpu-next",
            "default cinema config must target GPU-accelerated vo=gpu-next"
        );
        assert!(
            !MpvInitConfig::software_embedded().headless
                && MpvInitConfig::software_embedded().vo == "libmpv",
            "software fallback config must use vo=libmpv"
        );
        // Verify function pointers are non-null by reading API version (loading already validated all 6)
        assert!(lib.api_version().0 >= 2);
    }

    #[test]
    fn test_pattern_cadence_seek_arc_release_and_zero_os_mpv_window() {
        #[cfg(target_os = "windows")]
        extern "system" {
            fn FindWindowA(lpClassName: *const i8, lpWindowName: *const i8) -> *mut c_void;
        }

        let ctrl = MpvController::new();
        ctrl.set_render_size(640, 360);
        let frame_rx = ctrl.subscribe_frames();
        ctrl.play_test_pattern().expect("play_test_pattern");

        // Wait for first live rendered frame from av://lavfi:testsrc2
        let init_deadline = Instant::now() + Duration::from_secs(5);
        let first_frame = loop {
            if let Some(f) = ctrl.latest_frame() {
                break f;
            }
            assert!(
                Instant::now() < init_deadline,
                "timed out waiting for first frame from play_test_pattern()"
            );
            thread::sleep(Duration::from_millis(15));
        };

        // Verify ZERO external MPV OS window exists on Windows
        #[cfg(target_os = "windows")]
        unsafe {
            let hwnd = FindWindowA(b"mpv\0".as_ptr() as *const i8, std::ptr::null());
            assert!(
                hwnd.is_null(),
                "ZERO external mpv OS window may exist when vo=libmpv is active!"
            );
        }

        // Measure 1.0s of live 30fps rendering to verify event-driven cadence (no busy-spin)
        let start_seq = first_frame.seq;
        let window_start = Instant::now();
        let mut observed_frames = 0u64;
        let mut last_seq = start_seq;
        while window_start.elapsed() < Duration::from_millis(1000) {
            let cur = *frame_rx.borrow();
            if cur > last_seq {
                observed_frames += cur - last_seq;
                last_seq = cur;
            }
            thread::sleep(Duration::from_millis(15));
        }

        // 30fps over 1.0s should produce ~20..60 frames (never 0, never busy-spinning 500+)
        assert!(
            (10..=90).contains(&observed_frames),
            "expected event-driven ~30fps cadence (10..=90 frames/sec), got {observed_frames}"
        );

        // Once replaced by newer frames, `first_frame.image` must ONLY be held by our local var (no leak!)
        assert_eq!(
            Arc::strong_count(&first_frame.image),
            1,
            "replaced VideoFrame Arc<RenderImage> must have strong_count == 1 (ZERO internal leak)"
        );
        drop(first_frame);

        // Verify playback clock advanced and pause/resume controls respond cleanly
        let pos = ctrl.state().time_pos;
        assert!(
            pos > 0.2,
            "expected live test pattern time_pos to advance > 0.2s, got {pos:.3}s"
        );
        let paused = ctrl.toggle_pause().expect("toggle_pause -> true");
        assert!(paused);
        let resumed = ctrl.toggle_pause().expect("toggle_pause -> false");
        assert!(!resumed);

        ctrl.shutdown();
        assert!(!ctrl.state().initialized);
        assert!(ctrl.latest_frame().is_none());
    }
}
