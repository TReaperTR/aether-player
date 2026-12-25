#![allow(dead_code)]

#[cfg(has_api)]
pub mod api;
#[cfg(has_core)]
pub mod core;
#[cfg(has_player)]
pub mod player;
#[cfg(has_ui)]
pub mod ui;
#[cfg(has_app)]
pub mod app;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime};

use futures::future::BoxFuture;
use gpui::Application;

#[cfg(not(has_app))]
use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, Context, Render, Window, WindowBounds,
    WindowOptions,
};

/// Shared Tokio multi-thread runtime for async `reqwest` / network I/O called from GPUI tasks.
///
/// GPUI's `cx.background_executor()` does NOT run a Tokio reactor. Always spawn Tokio-backed
/// futures via `crate::tokio_handle().spawn(async move { ... }).await` (or use `reqwest::blocking`
/// on `cx.background_executor().spawn(...)`).
pub fn tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(4)
            .thread_name("aether-tokio")
            .build()
            .expect("failed to build Tokio runtime")
    })
}

pub fn tokio_handle() -> tokio::runtime::Handle {
    tokio_runtime().handle().clone()
}

/// Default disk poster cache ceiling: 500 `.img` files.
pub const DISK_IMAGE_CACHE_MAX_FILES: usize = 500;
/// Default disk poster cache ceiling: 200 MiB total.
pub const DISK_IMAGE_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Snapshot of on-disk cached poster/backdrop image usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskImageCacheStats {
    pub file_count: usize,
    pub total_bytes: u64,
    pub dir: PathBuf,
}

/// Returns the on-disk poster/backdrop cache directory (`%TEMP%\aether-gpui-img-cache`).
pub fn disk_cache_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join("aether-gpui-img-cache");
        let _ = std::fs::create_dir_all(&dir);
        dir
    })
}

fn image_cache_dir() -> &'static PathBuf {
    disk_cache_dir()
}

fn is_cache_img_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("img"))
        .unwrap_or(false)
}

fn disk_image_cache_stats_in_dir(dir: &Path) -> DiskImageCacheStats {
    let mut file_count = 0usize;
    let mut total_bytes = 0u64;

    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_cache_img_file(&path) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    file_count = file_count.saturating_add(1);
                    total_bytes = total_bytes.saturating_add(meta.len());
                }
            }
        }
    }

    DiskImageCacheStats {
        file_count,
        total_bytes,
        dir: dir.to_path_buf(),
    }
}

fn prune_disk_image_cache_in_dir(dir: &Path, max_files: usize, max_bytes: u64) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };

    let mut files: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    let mut total_bytes = 0u64;

    for entry in entries.flatten() {
        let path = entry.path();
        if !is_cache_img_file(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        total_bytes = total_bytes.saturating_add(size);
        files.push((path, modified, size));
    }

    let mut remaining_files = files.len();
    if remaining_files <= max_files && total_bytes <= max_bytes {
        return (0, 0);
    }

    // Oldest mtime first (deterministic path tie-breaker).
    files.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));

    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;
    let mut remaining_bytes = total_bytes;

    for (path, _, size) in files {
        if remaining_files <= max_files && remaining_bytes <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            removed_files = removed_files.saturating_add(1);
            freed_bytes = freed_bytes.saturating_add(size);
            remaining_files = remaining_files.saturating_sub(1);
            remaining_bytes = remaining_bytes.saturating_sub(size);
        }
    }

    (removed_files, freed_bytes)
}

fn clear_disk_image_cache_in_dir(dir: &Path) -> Result<(usize, u64), String> {
    if !dir.exists() {
        return Ok((0, 0));
    }

    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("Önbellek dizini okunamadı ({}): {e}", dir.display()))?;

    let mut removed_files = 0usize;
    let mut freed_bytes = 0u64;
    let mut first_err: Option<String> = None;

    for entry in entries.flatten() {
        let path = entry.path();
        if !is_cache_img_file(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        match std::fs::remove_file(&path) {
            Ok(()) => {
                removed_files = removed_files.saturating_add(1);
                freed_bytes = freed_bytes.saturating_add(size);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(format!("Önbellek dosyası silinemedi: {e}"));
                }
            }
        }
    }

    if removed_files == 0 {
        if let Some(err) = first_err {
            return Err(err);
        }
    }

    Ok((removed_files, freed_bytes))
}

/// Spawns a non-blocking background thread that prunes oldest `.img` poster cache files
/// whenever count exceeds `max_files` or total size exceeds `max_bytes` (0ms startup impact).
pub fn prune_disk_image_cache_if_needed(max_files: usize, max_bytes: u64) {
    let dir = disk_cache_dir().clone();
    let _ = std::thread::Builder::new()
        .name("aether-img-prune".to_string())
        .spawn(move || {
            let (removed, freed) = prune_disk_image_cache_in_dir(&dir, max_files, max_bytes);
            if removed > 0 {
                log::debug!(
                    "Pruned {removed} disk poster cache files ({freed} bytes) in {}",
                    dir.display()
                );
            }
        });
}

/// Returns current `.img` file count, total byte usage, and directory path of the disk cache.
pub fn disk_image_cache_stats() -> DiskImageCacheStats {
    disk_image_cache_stats_in_dir(disk_cache_dir())
}

/// Deletes all `.img` files in [`disk_cache_dir()`], returning `(removed_files, freed_bytes)`.
pub fn clear_disk_image_cache() -> Result<(usize, u64), String> {
    clear_disk_image_cache_in_dir(disk_cache_dir())
}

fn image_cache_path(uri: &str) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    uri.hash(&mut hasher);
    image_cache_dir().join(format!("{:016x}.img", hasher.finish()))
}

fn detect_image_content_type(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else {
        "application/octet-stream"
    }
}

fn candidate_image_urls(uri: &str) -> Vec<String> {
    let mut urls = vec![uri.to_string()];
    if uri.contains("://images.metahub.space/") {
        urls.push(uri.replace("://images.metahub.space/", "://live.metahub.space/"));
    } else if uri.contains("://live.metahub.space/") {
        urls.push(uri.replace("://live.metahub.space/", "://images.metahub.space/"));
    }
    urls
}

/// Real HTTPS client wired into `gpui::Application::with_http_client(...)` so `gpui::img(url)`
/// automatically fetches, decodes, disk-caches, and GPU-caches remote posters & backdrops via
/// IPv4-preferred Windows Schannel TLS (with automatic `images.metahub.space` <-> `live.metahub.space` failover).
struct ReqwestHttpClient {
    client: reqwest::blocking::Client,
    user_agent: gpui::http_client::http::HeaderValue,
}

impl ReqwestHttpClient {
    fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(5))
            .pool_max_idle_per_host(16)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .user_agent("AetherPlayer-GPUI/0.1")
            .build()
            .expect("failed to build reqwest HTTP client");
        Self {
            client,
            user_agent: gpui::http_client::http::HeaderValue::from_static("AetherPlayer-GPUI/0.1"),
        }
    }
}

impl gpui::http_client::HttpClient for ReqwestHttpClient {
    fn user_agent(&self) -> Option<&gpui::http_client::http::HeaderValue> {
        Some(&self.user_agent)
    }

    fn proxy(&self) -> Option<&gpui::http_client::Url> {
        None
    }

    fn send(
        &self,
        req: gpui::http_client::http::Request<gpui::http_client::AsyncBody>,
    ) -> BoxFuture<'static, anyhow::Result<gpui::http_client::Response<gpui::http_client::AsyncBody>>>
    {
        let client = self.client.clone();
        let uri = req.uri().to_string();
        let method = reqwest::Method::from_bytes(req.method().as_str().as_bytes())
            .unwrap_or(reqwest::Method::GET);

        Box::pin(async move {
            let (tx, rx) = futures::channel::oneshot::channel();
            tokio_handle().spawn_blocking(move || {
                let mut pending_cache_write: Option<(PathBuf, Vec<u8>)> = None;
                let res = (|| -> anyhow::Result<gpui::http_client::Response<gpui::http_client::AsyncBody>> {
                    let is_get = method == reqwest::Method::GET;
                    let cache_file = image_cache_path(&uri);
                    if is_get {
                        if let Ok(cached) = std::fs::read(&cache_file) {
                            if cached.len() > 64 {
                                let ct = detect_image_content_type(&cached);
                                return Ok(gpui::http_client::Response::builder()
                                    .status(200)
                                    .header("content-type", ct)
                                    .body(gpui::http_client::AsyncBody::from(cached))?);
                            }
                        }
                    }

                    let candidates = if is_get {
                        candidate_image_urls(&uri)
                    } else {
                        vec![uri.clone()]
                    };

                    let mut last_err: Option<anyhow::Error> = None;
                    for target_url in candidates {
                        match client.request(method.clone(), &target_url).send() {
                            Ok(resp) => {
                                let status = resp.status().as_u16();
                                let content_type = resp
                                    .headers()
                                    .get(reqwest::header::CONTENT_TYPE)
                                    .and_then(|v| v.to_str().ok())
                                    .map(|s| s.to_string());
                                match resp.bytes() {
                                    Ok(raw) => {
                                        let bytes = raw.to_vec();
                                        if (200..300).contains(&status) && !bytes.is_empty() {
                                            if is_get && bytes.len() > 64 {
                                                pending_cache_write =
                                                    Some((cache_file.clone(), bytes.clone()));
                                            }
                                            let mut builder =
                                                gpui::http_client::Response::builder().status(status);
                                            let ct = content_type.unwrap_or_else(|| {
                                                detect_image_content_type(&bytes).to_string()
                                            });
                                            builder = builder.header("content-type", ct);
                                            return Ok(builder
                                                .body(gpui::http_client::AsyncBody::from(bytes))?);
                                        }
                                        last_err = Some(anyhow::anyhow!(
                                            "HTTP {} from {}",
                                            status,
                                            target_url
                                        ));
                                    }
                                    Err(e) => last_err = Some(e.into()),
                                }
                            }
                            Err(e) => last_err = Some(e.into()),
                        }
                    }

                    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("HTTP request failed: {}", uri)))
                })();
                // Deliver image bytes to GPUI immediately before touching disk cache
                let _ = tx.send(res);
                if let Some((path, bytes)) = pending_cache_write {
                    let _ = std::fs::write(&path, &bytes);
                }
            });
            rx.await
                .map_err(|_| anyhow::anyhow!("image HTTP worker dropped"))?
        })
    }
}

/// Constructs the configured GPUI `Application` with native Direct3D 11 Windows platform,
/// Schannel HTTPS image loader, and `LastWindowClosed` quit semantics.
pub fn create_application() -> Application {
    #[cfg(target_os = "windows")]
    let platform: Rc<dyn gpui::Platform> = Rc::new(
        gpui_platform_windows::WindowsPlatform::new(false)
            .expect("failed to initialize GPUI WindowsPlatform"),
    );

    Application::with_platform(platform)
        .with_http_client(Arc::new(ReqwestHttpClient::new()))
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
}

#[cfg(not(has_app))]
struct BootstrapView;

#[cfg(not(has_app))]
impl Render for BootstrapView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x09090c))
            .text_color(rgb(0xf5f5f7))
            .justify_center()
            .items_center()
            .gap_3()
            .child(div().text_2xl().child("AetherPlayer GPUI"))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(0xa1a1a6))
                    .child("Direct3D 11 native window verified"),
            )
    }
}

#[cfg(not(has_app))]
fn run_bootstrap_window() {
    let smoke_test = std::env::args().any(|a| a == "--smoke-test");

    create_application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1280.0), px(800.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            move |window, cx| {
                if smoke_test {
                    window.on_next_frame(|window, _| {
                        window.on_next_frame(|window, _| {
                            println!("GPUI_SMOKE_OK: frame 2 presented on D3D11");
                            window.remove_window();
                        });
                    });
                }
                cx.new(|_| BootstrapView)
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

fn main() {
    prune_disk_image_cache_if_needed(DISK_IMAGE_CACHE_MAX_FILES, DISK_IMAGE_CACHE_MAX_BYTES);

    #[cfg(has_app)]
    {
        app::launch(create_application());
    }
    #[cfg(not(has_app))]
    {
        run_bootstrap_window();
    }
}

#[cfg(test)]
mod bootstrap_tests {
    use super::*;

    fn make_temp_cache_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "aether-img-cache-test-{tag}-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).expect("create temp cache dir");
        dir
    }

    fn write_timed_file(path: &Path, bytes: &[u8], epoch_secs: u64) {
        use std::io::Write;
        let mut file = std::fs::File::create(path).expect("create test file");
        file.write_all(bytes).expect("write test bytes");
        let ts = SystemTime::UNIX_EPOCH + Duration::from_secs(epoch_secs);
        file.set_modified(ts).expect("set deterministic mtime");
    }

    #[test]
    fn tokio_runtime_initializes_cleanly() {
        let val = tokio_runtime().block_on(async { 40 + 2 });
        assert_eq!(val, 42);
    }

    #[test]
    fn reqwest_schannel_client_constructs() {
        let client = ReqwestHttpClient::new();
        assert!(gpui::http_client::HttpClient::user_agent(&client).is_some());
    }

    #[test]
    fn metahub_image_failover_candidates_pair_both_hosts() {
        let urls = candidate_image_urls("https://images.metahub.space/poster/medium/tt15239678/img");
        assert_eq!(
            urls,
            vec![
                "https://images.metahub.space/poster/medium/tt15239678/img".to_string(),
                "https://live.metahub.space/poster/medium/tt15239678/img".to_string(),
            ]
        );
    }

    #[test]
    fn disk_image_cache_prunes_oldest_files_above_max_files_budget() {
        let dir = make_temp_cache_dir("max-files");
        let base_ts = 1_700_000_000u64;
        for i in 0..6u64 {
            write_timed_file(
                &dir.join(format!("poster_{i:02}.img")),
                &vec![b'x'; 128],
                base_ts + i * 60,
            );
        }
        // Non-.img files must never be counted or pruned.
        write_timed_file(&dir.join("keep.txt"), b"hello", base_ts);

        let before = disk_image_cache_stats_in_dir(&dir);
        assert_eq!(before.file_count, 6);
        assert_eq!(before.total_bytes, 6 * 128);
        assert_eq!(before.dir, dir);

        let (removed, freed) = prune_disk_image_cache_in_dir(&dir, 3, u64::MAX);
        assert_eq!(removed, 3);
        assert_eq!(freed, 3 * 128);

        // Oldest 3 (00, 01, 02) removed; newest 3 (03, 04, 05) + keep.txt preserved.
        for i in 0..3u64 {
            assert!(!dir.join(format!("poster_{i:02}.img")).exists());
        }
        for i in 3..6u64 {
            assert!(dir.join(format!("poster_{i:02}.img")).exists());
        }
        assert!(dir.join("keep.txt").exists());

        let after = disk_image_cache_stats_in_dir(&dir);
        assert_eq!(after.file_count, 3);
        assert_eq!(after.total_bytes, 3 * 128);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disk_image_cache_prunes_oldest_files_above_max_bytes_budget_and_clears() {
        let dir = make_temp_cache_dir("max-bytes");
        let base_ts = 1_700_100_000u64;
        for i in 0..4u64 {
            write_timed_file(
                &dir.join(format!("img_{i}.img")),
                &vec![b'z'; 100],
                base_ts + i * 30,
            );
        }
        write_timed_file(&dir.join("README.tmp"), b"ignore", base_ts);

        // Under both budgets -> no-op.
        assert_eq!(prune_disk_image_cache_in_dir(&dir, 10, 500), (0, 0));

        // Cap at 250 bytes -> removes oldest 2 (img_0, img_1), leaving 200 bytes.
        let (removed, freed) = prune_disk_image_cache_in_dir(&dir, 100, 250);
        assert_eq!(removed, 2);
        assert_eq!(freed, 200);
        assert!(!dir.join("img_0.img").exists());
        assert!(!dir.join("img_1.img").exists());
        assert!(dir.join("img_2.img").exists());
        assert!(dir.join("img_3.img").exists());

        // Clear all remaining `.img` files while leaving non-`.img` untouched.
        let (cleared_files, cleared_bytes) =
            clear_disk_image_cache_in_dir(&dir).expect("clear cache dir");
        assert_eq!(cleared_files, 2);
        assert_eq!(cleared_bytes, 200);
        assert!(dir.join("README.tmp").exists());

        let final_stats = disk_image_cache_stats_in_dir(&dir);
        assert_eq!(final_stats.file_count, 0);
        assert_eq!(final_stats.total_bytes, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
