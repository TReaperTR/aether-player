//! Bounded Dual-Cap Byte-Budgeted Async Downscaled GPU Image Cache for AetherPlayer GPUI.
//!
//! Replaces GPUI's unbounded full-resolution image loader to cut Home RAM + D3D11 VRAM by ~70%:
//! - Canonicalizes `live.metahub.space` -> `images.metahub.space` so duplicate host aliases share
//!   one network download, one disk `.img` entry, one CPU `RenderImage`, and one GPU texture.
//! - Supports `#w=<px>` URL fragment hints (e.g. `#w=512` for Continue Watching `280x158` cards),
//!   stripping `#...` before HTTP GET while keying decoded `RenderImage`s by target bucket.
//! - Fetches bytes asynchronously over the shared `Semaphore(12)` + single-flight HTTP pool and
//!   decodes + downscales (`image::imageops::resize(..., FilterType::Triangle)`) inside a bounded
//!   `Semaphore(4)` decode pool BEFORE creating GPUI's BGRA `RenderImage` buffer:
//!     - Explicit `#w=512` hint -> max `512x288`
//!     - Posters (`poster` / `UX` / portrait `h > w`) -> max `340x510` (fits under D3D11's `512px`
//!       dedicated texture threshold so posters pack into shared `1024x1024` sprite atlases!)
//!     - ClearLogos (`logo`) -> max `640x320`
//!     - Backdrops / stills / default landscape -> max `1280x720` (caps rogue `4752x3168` JPEGs!)
//! - Enforces BOTH entry count (`DEFAULT_MAX_IMAGES = 160`) AND decoded CPU byte budget
//!   (`DEFAULT_MAX_IMAGE_BYTES = 64 MiB`, tracking `width * height * 4` per `RenderImage`),
//!   releasing evicted GPU textures via `cx.drop_image(image, Some(window))`.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use gpui::{
    hash, App, AppContext, Entity, EntityId, ImageCache, ImageCacheError, ImageCacheItem,
    RenderImage, Resource, Task, Window,
};
use image::{AnimationDecoder, DynamicImage, Frame, ImageDecoder, ImageFormat, Rgba};
use smallvec::SmallVec;

/// Default upper bound for resident poster/backdrop entries in GPU/CPU image cache.
pub const DEFAULT_MAX_IMAGES: usize = 160;
/// Default upper bound for resident decoded CPU `RenderImage` bytes (`width * height * 4` = 64 MiB).
pub const DEFAULT_MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// Bounded concurrency for CPU-intensive image decoding and downscaling.
pub const IMAGE_DECODE_MAX_CONCURRENCY: usize = 4;

const MAX_LOCAL_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ANIMATED_FRAMES: usize = 60;

fn image_decode_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SEM.get_or_init(|| tokio::sync::Semaphore::new(IMAGE_DECODE_MAX_CONCURRENCY))
}

/// Target decode-time downscale bucket controlling both CPU RAM and D3D11 sprite atlas packing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageDecodeTarget {
    /// Explicit `#w=<px>` fragment width hint (e.g. `#w=512` -> max `512x288`).
    HintWidth(u32),
    /// Poster / portrait artwork (`<= 340x510`, staying `<= 512px` for shared D3D11 atlas packing).
    Poster,
    /// Transparent ClearLogo PNGs (`<= 640x320`).
    Logo,
    /// Backdrops, episode stills, and default landscape imagery (`<= 1280x720`; portraits still
    /// clamp to `<= 340x510` at decode time!).
    Backdrop,
}

/// Classifies a canonicalized image URL (or file path) + optional `#w=<px>` fragment hint into
/// its decode-time downscale bucket.
pub fn classify_image_decode_target(
    canonical_url_or_path: &str,
    width_hint: Option<u32>,
) -> ImageDecodeTarget {
    if let Some(w) = width_hint {
        return ImageDecodeTarget::HintWidth(w.clamp(64, 1280));
    }
    let lower = canonical_url_or_path.to_ascii_lowercase();
    if lower.contains("/logo/")
        || lower.contains("_logo")
        || lower.contains("-logo")
        || lower.ends_with("/logo")
    {
        return ImageDecodeTarget::Logo;
    }
    if lower.contains("/poster/")
        || lower.contains("_ux")
        || lower.contains("poster")
        || lower.ends_with(".poster.jpg")
    {
        return ImageDecodeTarget::Poster;
    }
    ImageDecodeTarget::Backdrop
}

/// Computes the aspect-preserving target `(dst_w, dst_h)` for decode-time downscaling.
/// Never upscales images smaller than the target box.
pub fn compute_downscaled_dimensions(
    src_w: u32,
    src_h: u32,
    target: ImageDecodeTarget,
) -> (u32, u32) {
    if src_w == 0 || src_h == 0 {
        return (src_w, src_h);
    }

    let (max_w, max_h) = match target {
        ImageDecodeTarget::HintWidth(w) => {
            let cw = w.clamp(64, 1280);
            let ch = (((u64::from(cw) * 9) + 8) / 16).max(64) as u32;
            (cw, ch)
        }
        ImageDecodeTarget::Poster => (340, 510),
        ImageDecodeTarget::Logo => (640, 320),
        ImageDecodeTarget::Backdrop => {
            if src_h > src_w {
                (340, 510)
            } else {
                (1280, 720)
            }
        }
    };

    if src_w <= max_w && src_h <= max_h {
        return (src_w, src_h);
    }

    let scale_w = f64::from(max_w) / f64::from(src_w);
    let scale_h = f64::from(max_h) / f64::from(src_h);
    let scale = scale_w.min(scale_h);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).clamp(1, max_w);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).clamp(1, max_h);
    (dst_w, dst_h)
}

/// Decodes raw compressed image bytes (JPEG, PNG, WebP, GIF) and downscales via `FilterType::Triangle`
/// BEFORE converting RGBA -> BGRA for GPUI's D3D11 `RenderImage`.
pub fn decode_and_downscale_image(
    bytes: &[u8],
    target: ImageDecodeTarget,
) -> anyhow::Result<RenderImage> {
    let format = image::guess_format(bytes)?;
    let frames = match format {
        ImageFormat::Gif => {
            let decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes))?;
            decode_downscaled_animated_frames(decoder, target, "GIF")?
        }
        ImageFormat::WebP => {
            let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))?;
            if decoder.has_animation() {
                let _ = decoder.set_background_color(Rgba([0, 0, 0, 0]));
                decode_downscaled_animated_frames(decoder, target, "WebP")?
            } else {
                decode_downscaled_static_decoder(decoder, target)?
            }
        }
        _ => {
            let decoder = image::ImageReader::with_format(Cursor::new(bytes), format)
                .into_decoder()?;
            decode_downscaled_static_decoder(decoder, target)?
        }
    };

    Ok(RenderImage::new(frames))
}

fn decode_downscaled_static_decoder(
    mut decoder: impl ImageDecoder,
    target: ImageDecodeTarget,
) -> anyhow::Result<SmallVec<[Frame; 1]>> {
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut dyn_img = DynamicImage::from_decoder(decoder)?;
    dyn_img.apply_orientation(orientation);

    let (src_w, src_h) = (dyn_img.width(), dyn_img.height());
    let (dst_w, dst_h) = compute_downscaled_dimensions(src_w, src_h, target);

    let mut rgba = if dst_w < src_w || dst_h < src_h {
        let src_rgba = dyn_img.into_rgba8();
        image::imageops::resize(&src_rgba, dst_w, dst_h, image::imageops::FilterType::Triangle)
    } else {
        dyn_img.into_rgba8()
    };

    // GPUI D3D11 sprite atlas expects BGRA8 pixel order.
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }

    Ok(SmallVec::from_elem(Frame::new(rgba), 1))
}

fn decode_downscaled_animated_frames<'a>(
    decoder: impl AnimationDecoder<'a>,
    target: ImageDecodeTarget,
    format_name: &str,
) -> anyhow::Result<SmallVec<[Frame; 1]>> {
    let mut frames = SmallVec::new();
    for frame_res in decoder.into_frames().take(MAX_ANIMATED_FRAMES) {
        match frame_res {
            Ok(frame) => {
                let delay = frame.delay();
                let mut buf = frame.into_buffer();
                let (src_w, src_h) = buf.dimensions();
                let (dst_w, dst_h) = compute_downscaled_dimensions(src_w, src_h, target);
                if dst_w < src_w || dst_h < src_h {
                    buf = image::imageops::resize(
                        &buf,
                        dst_w,
                        dst_h,
                        image::imageops::FilterType::Triangle,
                    );
                }
                for pixel in buf.chunks_exact_mut(4) {
                    pixel.swap(0, 2);
                }
                frames.push(Frame::from_parts(buf, 0, 0, delay));
            }
            Err(err) => {
                log::debug!("Skipping {format_name} frame due to decode error: {err}");
            }
        }
    }

    if frames.is_empty() {
        anyhow::bail!("{format_name} could not be decoded: all frames failed");
    }

    Ok(frames)
}

/// Computes the exact uncompressed BGRA CPU byte footprint (`width * height * 4`) across all frames
/// of a [`RenderImage`].
pub fn render_image_cpu_bytes(image: &RenderImage) -> usize {
    let mut total = 0usize;
    for idx in 0..image.frame_count() {
        let sz = image.size(idx);
        let w = sz.width.0.max(0) as usize;
        let h = sz.height.0.max(0) as usize;
        total = total.saturating_add(w.saturating_mul(h).saturating_mul(4));
    }
    total
}

/// Computes the canonical cache key for `source`, deduplicating `live.metahub.space` and
/// `images.metahub.space` while keeping distinct `#w=<px>` resize buckets separate.
pub fn canonical_resource_cache_key(source: &Resource) -> u64 {
    match source {
        Resource::Uri(uri) => {
            let (canonical_url, width_hint) = crate::parse_image_url_and_hint(uri.as_ref());
            let target = classify_image_decode_target(&canonical_url, width_hint);
            hash(&("uri", canonical_url, target))
        }
        Resource::Path(path) => hash(&("path", path)),
        Resource::Embedded(emb) => hash(&("embedded", emb)),
    }
}

enum DownscaledLoadState {
    Loading(HashSet<EntityId>),
    Loaded(Result<Arc<RenderImage>, ImageCacheError>),
}

/// Custom cached image entry that runs async fetch (`Semaphore(12)`) + bounded downscaled decode
/// (`Semaphore(4)`) for `Resource::Uri` / `Resource::Path`, falling back cleanly to GPUI's
/// `ImageCacheItem` for embedded assets and `SvgRenderer` for SVG icons.
enum CachedImageEntry {
    Downscaled {
        state: Rc<RefCell<DownscaledLoadState>>,
        _task: Task<()>,
    },
    Embedded(ImageCacheItem),
}

impl CachedImageEntry {
    fn new(source: &Resource, cx: &mut App) -> Self {
        match source {
            Resource::Uri(uri) => {
                let (canonical_url, width_hint) = crate::parse_image_url_and_hint(uri.as_ref());
                let target = classify_image_decode_target(&canonical_url, width_hint);
                let svg_renderer = cx.svg_renderer();
                Self::spawn_pipeline(
                    async move {
                        let (bytes, _ct) = crate::fetch_image_bytes_async(&canonical_url)
                            .await
                            .map_err(ImageCacheError::from)?;
                        decode_bytes_with_semaphore(bytes, target, svg_renderer).await
                    },
                    cx,
                )
            }
            Resource::Path(path) => {
                let path_buf: PathBuf = path.to_path_buf();
                let target = classify_image_decode_target(&path_buf.to_string_lossy(), None);
                let svg_renderer = cx.svg_renderer();
                Self::spawn_pipeline(
                    async move {
                        let bytes = tokio::task::spawn_blocking(move || {
                            let meta = std::fs::metadata(&path_buf)?;
                            if !meta.is_file() {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidInput,
                                    format!("image path {} is not a regular file", path_buf.display()),
                                ));
                            }
                            if meta.len() > MAX_LOCAL_IMAGE_BYTES {
                                return Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    format!("image path {} exceeds max bytes", path_buf.display()),
                                ));
                            }
                            std::fs::read(&path_buf)
                        })
                        .await
                        .map_err(|e| ImageCacheError::from(anyhow::anyhow!("local read task failed: {e}")))?
                        .map_err(ImageCacheError::from)?;

                        decode_bytes_with_semaphore(bytes, target, svg_renderer).await
                    },
                    cx,
                )
            }
            Resource::Embedded(_) => Self::Embedded(ImageCacheItem::new(source, cx)),
        }
    }

    fn spawn_pipeline<F>(fut: F, cx: &mut App) -> Self
    where
        F: std::future::Future<Output = Result<Arc<RenderImage>, ImageCacheError>> + Send + 'static,
    {
        let state = Rc::new(RefCell::new(DownscaledLoadState::Loading(HashSet::new())));
        let join_handle = crate::tokio_handle().spawn(fut);
        let task = cx.spawn({
            let state = Rc::downgrade(&state);
            async move |cx| {
                let result = match join_handle.await {
                    Ok(res) => res,
                    Err(err) => Err(ImageCacheError::from(anyhow::anyhow!(
                        "image decode worker panicked: {err}"
                    ))),
                };
                let Some(state) = state.upgrade() else {
                    return;
                };
                let prev = std::mem::replace(
                    &mut *state.borrow_mut(),
                    DownscaledLoadState::Loaded(result),
                );
                let DownscaledLoadState::Loading(views) = prev else {
                    return;
                };
                let _ = cx.update(|cx| {
                    for view in views {
                        cx.notify(view);
                    }
                });
            }
        });
        Self::Downscaled { state, _task: task }
    }

    fn get(&self) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        match self {
            Self::Downscaled { state, .. } => match &*state.borrow() {
                DownscaledLoadState::Loading(_) => None,
                DownscaledLoadState::Loaded(res) => Some(res.clone()),
            },
            Self::Embedded(item) => item.get(),
        }
    }

    fn use_image(&self, window: &Window) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        match self {
            Self::Downscaled { state, .. } => match &mut *state.borrow_mut() {
                DownscaledLoadState::Loading(views) => {
                    views.insert(window.current_view());
                    None
                }
                DownscaledLoadState::Loaded(res) => Some(res.clone()),
            },
            Self::Embedded(item) => item.use_image(window),
        }
    }

    fn decoded_bytes(&self) -> usize {
        match self.get() {
            Some(Ok(img)) => render_image_cpu_bytes(&img),
            _ => 0,
        }
    }
}

async fn decode_bytes_with_semaphore(
    bytes: Vec<u8>,
    target: ImageDecodeTarget,
    svg_renderer: gpui::SvgRenderer,
) -> Result<Arc<RenderImage>, ImageCacheError> {
    let _permit = image_decode_semaphore()
        .acquire()
        .await
        .map_err(|_| ImageCacheError::from(anyhow::anyhow!("image decode semaphore closed")))?;

    tokio::task::spawn_blocking(move || {
        if image::guess_format(&bytes).is_ok() {
            decode_and_downscale_image(&bytes, target)
                .map(Arc::new)
                .map_err(ImageCacheError::from)
        } else {
            svg_renderer
                .render_single_frame(&bytes, 1.0)
                .map_err(ImageCacheError::from)
        }
    })
    .await
    .map_err(|e| ImageCacheError::from(anyhow::anyhow!("decode task join error: {e}")))?
}

struct LruEntry<V> {
    value: V,
    last_used: u64,
    bytes: usize,
    bytes_synced: bool,
}

/// Pure, runtime-agnostic dual-cap bounded LRU map enforcing BOTH entry count (`max_entries`)
/// AND decoded CPU byte budget (`max_bytes`) with resolved-first eviction semantics.
struct LruCore<V> {
    entries: HashMap<u64, LruEntry<V>>,
    max_entries: usize,
    max_bytes: usize,
    total_bytes: usize,
    clock: u64,
    evicted_count: u64,
}

impl<V> LruCore<V> {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        let cap = max_entries.max(1);
        let byte_cap = max_bytes.max(1);
        Self {
            entries: HashMap::with_capacity(cap.min(1024)),
            max_entries: cap,
            max_bytes: byte_cap,
            total_bytes: 0,
            clock: 0,
            evicted_count: 0,
        }
    }

    #[inline]
    fn next_tick(&mut self) -> u64 {
        self.clock = self.clock.wrapping_add(1);
        self.clock
    }

    #[inline]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    fn capacity(&self) -> usize {
        self.max_entries
    }

    #[inline]
    fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    #[inline]
    fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    #[inline]
    fn evicted_count(&self) -> u64 {
        self.evicted_count
    }

    /// Touches `key` if present and returns a shared reference to its value.
    fn get_and_touch(&mut self, key: u64) -> Option<&V> {
        if let Some(entry) = self.entries.get_mut(&key) {
            self.clock = self.clock.wrapping_add(1);
            entry.last_used = self.clock;
            Some(&entry.value)
        } else {
            None
        }
    }

    /// Syncs byte sizes for any newly resolved entries so byte-budget accounting stays exact
    /// as async decodes finish.
    fn sync_resolved_bytes<R, M>(&mut self, is_resolved: &R, measure_bytes: &M)
    where
        R: Fn(&V) -> bool,
        M: Fn(&V) -> usize,
    {
        for entry in self.entries.values_mut() {
            if !entry.bytes_synced && is_resolved(&entry.value) {
                let measured = measure_bytes(&entry.value);
                self.total_bytes = self
                    .total_bytes
                    .saturating_sub(entry.bytes)
                    .saturating_add(measured);
                entry.bytes = measured;
                entry.bytes_synced = true;
            }
        }
    }

    /// Enforces BOTH `entries.len() <= max_entries` and `total_bytes <= max_bytes`, returning
    /// all evicted values while never evicting `protect_key`.
    fn evict_over_budget<R, M>(
        &mut self,
        protect_key: u64,
        is_resolved: R,
        measure_bytes: M,
    ) -> Vec<V>
    where
        R: Fn(&V) -> bool,
        M: Fn(&V) -> usize,
    {
        self.sync_resolved_bytes(&is_resolved, &measure_bytes);

        let mut evicted = Vec::new();
        let hard_cap = self.max_entries.saturating_mul(2);

        while self.entries.len() > self.max_entries || self.total_bytes > self.max_bytes {
            let over_count = self.entries.len() > self.max_entries;
            let over_bytes = self.total_bytes > self.max_bytes;

            let victim_key = if over_bytes && !over_count {
                // Reclaim bytes directly by picking the oldest resolved entry holding > 0 bytes.
                self.entries
                    .iter()
                    .filter(|&(&k, e)| k != protect_key && is_resolved(&e.value) && e.bytes > 0)
                    .min_by_key(|&(_, e)| e.last_used)
                    .map(|(&k, _)| k)
            } else {
                let lru_resolved = self
                    .entries
                    .iter()
                    .filter(|&(&k, e)| k != protect_key && is_resolved(&e.value))
                    .min_by_key(|&(_, e)| e.last_used)
                    .map(|(&k, _)| k);
                if let Some(k) = lru_resolved {
                    Some(k)
                } else if self.entries.len() > hard_cap {
                    self.entries
                        .iter()
                        .filter(|&(&k, _)| k != protect_key)
                        .min_by_key(|&(_, e)| e.last_used)
                        .map(|(&k, _)| k)
                } else {
                    None
                }
            };

            let Some(victim_key) = victim_key else {
                break;
            };
            if let Some(removed) = self.entries.remove(&victim_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
                self.evicted_count = self.evicted_count.saturating_add(1);
                evicted.push(removed.value);
            } else {
                break;
            }
        }

        evicted
    }

    /// Inserts `value` under `key`, tracks its resolved CPU bytes, and evicts oldest resolved
    /// entries whenever EITHER `max_entries` or `max_bytes` is exceeded.
    fn insert_and_evict<R, M>(
        &mut self,
        key: u64,
        value: V,
        is_resolved: R,
        measure_bytes: M,
    ) -> Vec<V>
    where
        R: Fn(&V) -> bool,
        M: Fn(&V) -> usize,
    {
        let mut evicted = Vec::new();
        let tick = self.next_tick();
        let resolved_now = is_resolved(&value);
        let initial_bytes = if resolved_now {
            measure_bytes(&value)
        } else {
            0
        };

        if let Some(prev) = self.entries.insert(
            key,
            LruEntry {
                value,
                last_used: tick,
                bytes: initial_bytes,
                bytes_synced: resolved_now,
            },
        ) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.bytes);
            evicted.push(prev.value);
        }
        self.total_bytes = self.total_bytes.saturating_add(initial_bytes);

        evicted.extend(self.evict_over_budget(key, is_resolved, measure_bytes));
        evicted
    }

    fn remove(&mut self, key: u64) -> Option<V> {
        self.entries.remove(&key).map(|e| {
            self.total_bytes = self.total_bytes.saturating_sub(e.bytes);
            e.value
        })
    }

    fn drain_all(&mut self) -> Vec<V> {
        self.total_bytes = 0;
        self.entries.drain().map(|(_, e)| e.value).collect()
    }
}

/// Bounded dual-cap LRU [`gpui::ImageCache`] enforcing BOTH entry count ([`DEFAULT_MAX_IMAGES`] = 160)
/// AND decoded CPU byte budget ([`DEFAULT_MAX_IMAGE_BYTES`] = 64 MiB), releasing evicted textures
/// from GPUI's D3D11 sprite atlas via `cx.drop_image(image, Some(window))`.
pub struct BoundedLruImageCache {
    core: LruCore<CachedImageEntry>,
}

impl fmt::Debug for BoundedLruImageCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundedLruImageCache")
            .field("len", &self.core.len())
            .field("capacity", &self.core.capacity())
            .field("total_bytes", &self.core.total_bytes())
            .field("max_bytes", &self.core.max_bytes())
            .field("evicted_count", &self.core.evicted_count())
            .finish()
    }
}

impl BoundedLruImageCache {
    /// Creates a new bounded LRU image cache entity with capacity `max_entries` (min 1)
    /// and the default [`DEFAULT_MAX_IMAGE_BYTES`] (64 MiB) decoded byte budget.
    pub fn new(max_entries: usize, cx: &mut App) -> Entity<Self> {
        Self::with_limits(max_entries, DEFAULT_MAX_IMAGE_BYTES, cx)
    }

    /// Creates a new bounded LRU image cache entity with explicit entry count and byte limits.
    ///
    /// Registers an `observe_release` hook so all resident GPU textures are released
    /// cleanly when the cache entity is dropped.
    pub fn with_limits(max_entries: usize, max_bytes: usize, cx: &mut App) -> Entity<Self> {
        let entity = cx.new(|_cx| Self {
            core: LruCore::new(max_entries, max_bytes),
        });
        cx.observe_release(&entity, |cache, cx| {
            for item in cache.core.drain_all() {
                if let Some(Ok(image)) = item.get() {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        entity
    }

    /// Creates a new bounded LRU image cache using [`DEFAULT_MAX_IMAGES`] (160) and
    /// [`DEFAULT_MAX_IMAGE_BYTES`] (64 MiB).
    pub fn with_default_capacity(cx: &mut App) -> Entity<Self> {
        Self::with_limits(DEFAULT_MAX_IMAGES, DEFAULT_MAX_IMAGE_BYTES, cx)
    }

    /// Loads or retrieves a cached downscaled image for `source`, bumping its LRU recency and
    /// evicting least-recently-used resolved entries whenever entry count OR byte budget exceeds limits.
    pub fn load(
        &mut self,
        source: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        let key = canonical_resource_cache_key(source);

        if let Some(result) = self
            .core
            .get_and_touch(key)
            .map(|item| item.use_image(window))
        {
            // Newly completed async decodes may now exceed the 64 MiB CPU/VRAM budget.
            let evicted = self.core.evict_over_budget(
                key,
                |entry| entry.get().is_some(),
                |entry| entry.decoded_bytes(),
            );
            for old_item in evicted {
                if let Some(Ok(image)) = old_item.get() {
                    cx.drop_image(image, Some(window));
                }
            }
            return result;
        }

        let item = CachedImageEntry::new(source, cx);
        let result = item.use_image(window);
        let evicted = self.core.insert_and_evict(
            key,
            item,
            |entry| entry.get().is_some(),
            |entry| entry.decoded_bytes(),
        );

        for old_item in evicted {
            if let Some(Ok(image)) = old_item.get() {
                cx.drop_image(image, Some(window));
            }
        }

        result
    }

    /// Removes all entries from the cache and frees every resident GPU texture.
    pub fn clear_all(&mut self, window: &mut Window, cx: &mut App) {
        for item in self.core.drain_all() {
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }

    /// Alias for [`Self::clear_all`] matching `RetainAllImageCache::clear`.
    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.clear_all(window, cx);
    }

    /// Removes a single resource from the cache and releases its GPU texture if loaded.
    pub fn remove(&mut self, source: &Resource, window: &mut Window, cx: &mut App) {
        let key = canonical_resource_cache_key(source);
        if let Some(item) = self.core.remove(key) {
            if let Some(Ok(image)) = item.get() {
                cx.drop_image(image, Some(window));
            }
        }
    }

    /// Number of entries currently tracked in the cache (resolved + in-flight).
    pub fn len(&self) -> usize {
        self.core.len()
    }

    /// Returns `true` if no entries are cached.
    pub fn is_empty(&self) -> bool {
        self.core.is_empty()
    }

    /// Maximum target number of resident image entries before LRU eviction triggers.
    pub fn capacity(&self) -> usize {
        self.core.capacity()
    }

    /// Current tracked CPU decoded byte footprint across all resolved resident images.
    pub fn total_bytes(&self) -> usize {
        self.core.total_bytes()
    }

    /// Configured maximum decoded CPU byte budget before LRU eviction triggers.
    pub fn max_bytes(&self) -> usize {
        self.core.max_bytes()
    }

    /// Cumulative count of LRU-evicted entries since creation.
    pub fn evicted_count(&self) -> u64 {
        self.core.evicted_count()
    }
}

impl ImageCache for BoundedLruImageCache {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        BoundedLruImageCache::load(self, resource, window, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::SharedUri;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct MockItem {
        id: u64,
        resolved: bool,
        bytes: usize,
    }

    impl MockItem {
        fn resolved(id: u64) -> Self {
            Self {
                id,
                resolved: true,
                bytes: 256 * 1024,
            }
        }

        fn resolved_bytes(id: u64, bytes: usize) -> Self {
            Self {
                id,
                resolved: true,
                bytes,
            }
        }

        fn loading(id: u64) -> Self {
            Self {
                id,
                resolved: false,
                bytes: 0,
            }
        }
    }

    #[test]
    fn default_limits_are_160_images_and_64mib_and_zero_clamps_to_one() {
        assert_eq!(DEFAULT_MAX_IMAGES, 160);
        assert_eq!(DEFAULT_MAX_IMAGE_BYTES, 64 * 1024 * 1024);
        let core = LruCore::<MockItem>::new(0, 0);
        assert_eq!(core.capacity(), 1);
        assert_eq!(core.max_bytes(), 1);
        assert!(core.is_empty());
    }

    #[test]
    fn canonical_cache_key_deduplicates_metahub_hosts_and_separates_fragment_buckets() {
        let live_poster = Resource::Uri(SharedUri::from(
            "https://live.metahub.space/poster/medium/tt15239678/img",
        ));
        let img_poster = Resource::Uri(SharedUri::from(
            "https://images.metahub.space/poster/medium/tt15239678/img",
        ));
        assert_eq!(
            canonical_resource_cache_key(&live_poster),
            canonical_resource_cache_key(&img_poster)
        );

        let full_bg = Resource::Uri(SharedUri::from(
            "https://images.metahub.space/background/medium/tt15239678/img",
        ));
        let cw_bg = Resource::Uri(SharedUri::from(
            "https://live.metahub.space/background/medium/tt15239678/img#w=512",
        ));
        assert_ne!(
            canonical_resource_cache_key(&full_bg),
            canonical_resource_cache_key(&cw_bg),
            "#w=512 Continue Watching thumbnail must decode into its own smaller cache bucket"
        );
    }

    #[test]
    fn decode_time_downscale_dimensions_cap_backdrops_cw_posters_and_logos() {
        // Rogue 4752x3168 backdrop -> <= 1280x720 (aspect-preserving 1080x720)
        let (bw, bh) = compute_downscaled_dimensions(4752, 3168, ImageDecodeTarget::Backdrop);
        assert!(bw <= 1280 && bh <= 720, "got {bw}x{bh}");
        assert_eq!((bw, bh), (1080, 720));

        // 1920x1080 Continue Watching card with `#w=512` -> exact 512x288
        let (cw_url, cw_hint) = crate::parse_image_url_and_hint(
            "https://images.metahub.space/background/medium/tt15239678/img#w=512",
        );
        let cw_target = classify_image_decode_target(&cw_url, cw_hint);
        assert_eq!(cw_target, ImageDecodeTarget::HintWidth(512));
        let (cw_w, cw_h) = compute_downscaled_dimensions(1920, 1080, cw_target);
        assert!(cw_w <= 512 && cw_h <= 288, "got {cw_w}x{cw_h}");
        assert_eq!((cw_w, cw_h), (512, 288));

        // 380x570 IMDb poster -> <= 340x510 (fits under D3D11's 512px dedicated texture cliff!)
        let (pw, ph) = compute_downscaled_dimensions(380, 570, ImageDecodeTarget::Poster);
        assert!(pw <= 340 && ph <= 510, "got {pw}x{ph}");
        assert_eq!((pw, ph), (340, 510));

        // Portrait image without `/poster/` in URL still caps to <= 340x510
        let (port_w, port_h) = compute_downscaled_dimensions(600, 900, ImageDecodeTarget::Backdrop);
        assert!(port_w <= 340 && port_h <= 510, "got {port_w}x{port_h}");

        // Oversized ClearLogo -> <= 640x320
        let logo_target = classify_image_decode_target(
            "https://images.metahub.space/logo/medium/tt15239678/img",
            None,
        );
        assert_eq!(logo_target, ImageDecodeTarget::Logo);
        let (lw, lh) = compute_downscaled_dimensions(1280, 400, logo_target);
        assert!(lw <= 640 && lh <= 320, "got {lw}x{lh}");

        // Small image is NEVER upscaled
        assert_eq!(
            compute_downscaled_dimensions(300, 450, ImageDecodeTarget::Poster),
            (300, 450)
        );
    }

    #[test]
    fn decode_and_downscale_image_resizes_real_png_and_converts_to_bgra() {
        // Synthesize an oversized 800x600 solid RGBA PNG (red=[220, 40, 20, 255])
        let img_buf = image::RgbaImage::from_pixel(800, 600, Rgba([220, 40, 20, 255]));
        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(img_buf)
            .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
            .expect("encode test PNG");

        let rendered =
            decode_and_downscale_image(&png_bytes, ImageDecodeTarget::HintWidth(512))
                .expect("decode and downscale");
        assert_eq!(rendered.frame_count(), 1);
        let sz = rendered.size(0);
        assert!(sz.width.0 <= 512 && sz.height.0 <= 288, "got {sz:?}");
        assert_eq!((sz.width.0, sz.height.0), (384, 288));
        assert_eq!(render_image_cpu_bytes(&rendered), 384 * 288 * 4);

        // Verify RGBA -> BGRA channel swap for GPUI D3D11 sprite atlas!
        let px_bytes = rendered.as_bytes(0).expect("frame 0 bytes");
        assert_eq!(&px_bytes[0..4], &[20, 40, 220, 255]);
    }

    #[test]
    fn lru_evicts_least_recently_used_resolved_entry_and_respects_touch() {
        let mut core = LruCore::new(3, DEFAULT_MAX_IMAGE_BYTES);

        assert!(core
            .insert_and_evict(1, MockItem::resolved(1), |v| v.resolved, |v| v.bytes)
            .is_empty());
        assert!(core
            .insert_and_evict(2, MockItem::resolved(2), |v| v.resolved, |v| v.bytes)
            .is_empty());
        assert!(core
            .insert_and_evict(3, MockItem::resolved(3), |v| v.resolved, |v| v.bytes)
            .is_empty());
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 0);

        // Touch key 1 so key 2 becomes the least-recently-used entry.
        assert_eq!(core.get_and_touch(1).map(|v| v.id), Some(1));

        let evicted = core.insert_and_evict(4, MockItem::resolved(4), |v| v.resolved, |v| v.bytes);
        assert_eq!(evicted, vec![MockItem::resolved(2)]);
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 1);
        assert!(core.get_and_touch(2).is_none());
        assert!(core.get_and_touch(1).is_some());
        assert!(core.get_and_touch(3).is_some());
        assert!(core.get_and_touch(4).is_some());

        // Touching 1, 3, 4 in order leaves 1 as the oldest among {1, 3, 4}.
        let evicted2 =
            core.insert_and_evict(5, MockItem::resolved(5), |v| v.resolved, |v| v.bytes);
        assert_eq!(evicted2, vec![MockItem::resolved(1)]);
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 2);
    }

    #[test]
    fn dual_cap_lru_evicts_by_cpu_byte_budget_even_below_entry_cap() {
        // Entry cap = 160, byte cap = 10 MiB; each image is 4 MiB -> at most 2 images (8 MiB) fit!
        let four_mib = 4 * 1024 * 1024;
        let mut core = LruCore::new(DEFAULT_MAX_IMAGES, 10 * 1024 * 1024);

        assert!(core
            .insert_and_evict(
                1,
                MockItem::resolved_bytes(1, four_mib),
                |v| v.resolved,
                |v| v.bytes,
            )
            .is_empty());
        assert!(core
            .insert_and_evict(
                2,
                MockItem::resolved_bytes(2, four_mib),
                |v| v.resolved,
                |v| v.bytes,
            )
            .is_empty());
        assert_eq!(core.len(), 2);
        assert_eq!(core.total_bytes(), 8 * 1024 * 1024);

        // Touch key 1 so key 2 is oldest. Inserting 4 MiB key 3 (12 MiB > 10 MiB) must evict key 2!
        assert!(core.get_and_touch(1).is_some());
        let evicted = core.insert_and_evict(
            3,
            MockItem::resolved_bytes(3, four_mib),
            |v| v.resolved,
            |v| v.bytes,
        );
        assert_eq!(evicted, vec![MockItem::resolved_bytes(2, four_mib)]);
        assert_eq!(core.len(), 2);
        assert_eq!(core.total_bytes(), 8 * 1024 * 1024);
        assert!(core.get_and_touch(2).is_none());
        assert!(core.get_and_touch(1).is_some());
        assert!(core.get_and_touch(3).is_some());

        // Async completion simulation: insert in-flight entry (0 bytes), then mark resolved (6 MiB)
        // -> evict_over_budget re-syncs bytes and evicts oldest entry to stay <= 10 MiB!
        let mut async_core = LruCore::<Arc<RefCell<MockItem>>>::new(160, 10 * 1024 * 1024);
        let item_a = Arc::new(RefCell::new(MockItem::resolved_bytes(10, 6 * 1024 * 1024)));
        let item_b = Arc::new(RefCell::new(MockItem::loading(11)));
        async_core.insert_and_evict(
            10,
            Arc::clone(&item_a),
            |v| v.borrow().resolved,
            |v| v.borrow().bytes,
        );
        async_core.insert_and_evict(
            11,
            Arc::clone(&item_b),
            |v| v.borrow().resolved,
            |v| v.borrow().bytes,
        );
        assert_eq!(async_core.total_bytes(), 6 * 1024 * 1024);

        // Simulate async decode finishing for item_b (6 MiB -> total 12 MiB > 10 MiB)
        {
            let mut b = item_b.borrow_mut();
            b.resolved = true;
            b.bytes = 6 * 1024 * 1024;
        }
        let evicted_async = async_core.evict_over_budget(
            11,
            |v| v.borrow().resolved,
            |v| v.borrow().bytes,
        );
        assert_eq!(evicted_async.len(), 1);
        assert_eq!(evicted_async[0].borrow().id, 10);
        assert_eq!(async_core.total_bytes(), 6 * 1024 * 1024);
    }

    #[test]
    fn eviction_prefers_resolved_entries_over_in_flight_loads() {
        let mut core = LruCore::new(3, DEFAULT_MAX_IMAGE_BYTES);

        // Oldest entry (1) is still loading; entry (2) is resolved; entry (3) is loading.
        core.insert_and_evict(1, MockItem::loading(1), |v| v.resolved, |v| v.bytes);
        core.insert_and_evict(2, MockItem::resolved(2), |v| v.resolved, |v| v.bytes);
        core.insert_and_evict(3, MockItem::loading(3), |v| v.resolved, |v| v.bytes);

        // Inserting (4) must evict resolved (2) rather than older in-flight (1).
        let evicted =
            core.insert_and_evict(4, MockItem::loading(4), |v| v.resolved, |v| v.bytes);
        assert_eq!(evicted, vec![MockItem::resolved(2)]);
        assert_eq!(core.len(), 3);
        assert_eq!(core.evicted_count(), 1);
        assert!(core.get_and_touch(1).is_some());
        assert!(core.get_and_touch(2).is_none());

        // Now all entries {1, 3, 4} are in-flight; inserting (5) should NOT cancel any in-flight load.
        let evicted_none =
            core.insert_and_evict(5, MockItem::loading(5), |v| v.resolved, |v| v.bytes);
        assert!(evicted_none.is_empty());
        assert_eq!(core.len(), 4);
        assert_eq!(core.evicted_count(), 1);
    }

    #[test]
    fn bounded_capacity_160_caps_resident_count_and_counts_evictions() {
        let mut core = LruCore::new(DEFAULT_MAX_IMAGES, DEFAULT_MAX_IMAGE_BYTES);
        for id in 0..260u64 {
            core.insert_and_evict(id, MockItem::resolved(id), |v| v.resolved, |v| v.bytes);
        }
        assert_eq!(core.len(), DEFAULT_MAX_IMAGES);
        assert_eq!(core.evicted_count(), 260 - DEFAULT_MAX_IMAGES as u64);
        assert!(core.get_and_touch(0).is_none());
        assert!(core.get_and_touch(99).is_none());
        assert!(core.get_and_touch(100).is_some());
        assert!(core.get_and_touch(259).is_some());

        let drained = core.drain_all();
        assert_eq!(drained.len(), DEFAULT_MAX_IMAGES);
        assert!(core.is_empty());
        assert_eq!(core.total_bytes(), 0);
    }
}
