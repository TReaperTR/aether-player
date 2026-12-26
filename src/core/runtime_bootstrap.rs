//! Zero-touch runtime bootstrap engine (`libmpv-2.dll`, standalone P2P streaming server, `ffmpeg.exe`).
//!
//! Enables a brand-new Windows installation with ZERO pre-installed Stremio / mpv / FFmpeg / Node.js
//! to download, cryptographically verify (streaming SHA-256), unpack in pure Rust (zero external
//! unpackers, zero shell helpers), validate PE32+ x64 headers, and atomically install missing
//! runtimes into `%APPDATA%\aether-gpui\runtime`.
//!
//! Existing Stremio / local / PATH installations ALWAYS take priority (0 MB download).

use std::fs::{self, File};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use parking_lot::RwLock;

use crate::api::stremio::{curated_featured_addons, normalize_manifest_url, InstalledAddon};
use crate::core::ai_subtitles::discover_ffmpeg_path;
use crate::core::config::app_data_dir;
use crate::core::local_ai::{extract_zip_entry_bytes, gunzip_bytes_with_limit};
use crate::core::updater::Sha256;
use crate::player::mpv_ffi::discover_libmpv_path;
use crate::player::server::discover_local_streaming_server;

// ============================================================================
// VERIFIED PINNED UPSTREAM RUNTIME SOURCES
// ============================================================================

/// Official upstream mpv v0.42.0 LGPL Windows x64 `.zip` (zero sibling DLLs).
pub const LIBMPV_ZIP_URL: &str =
    "https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip";
pub const LIBMPV_ZIP_SHA256: &str =
    "8e5f77430efc53ef175804ba6618527e3af0448a0dcabf04d3cc72659d1a6fce";

/// Official Stremio standalone P2P streaming server (`server.js` v4.25.0, single webpack bundle).
pub const SERVER_JS_URL: &str = "https://dl.strem.io/server/v4.25.0/desktop/server.js";
pub const SERVER_JS_SHA256: &str =
    "b0d405e5d46811fb6624a4a612c40b66d9fb276480d076a53cc5f72035891a05";

/// Official Node.js v20.20.2 LTS Windows x64 `.zip` (skipped when `node.exe` is already on `PATH`).
pub const NODE_ZIP_URL: &str = "https://nodejs.org/dist/v20.20.2/node-v20.20.2-win-x64.zip";
pub const NODE_ZIP_SHA256: &str =
    "dc3700fdd57a63eedb8fd7e3c7baaa32e6a740a1b904167ff4204bc68ed8bf77";

/// Single-file static Windows x64 `ffmpeg.exe` compressed with GZIP (`b6.1.1`).
pub const FFMPEG_GZ_URL: &str =
    "https://github.com/eugeneware/ffmpeg-static/releases/download/b6.1.1/ffmpeg-win32-x64.gz";
pub const FFMPEG_GZ_SHA256: &str =
    "8883a3dffbd0a16cf4ef95206ea05283f78908dbfb118f73c83f4951dcc06d77";

/// Strict HTTPS download & redirect host allowlist for runtime bootstrap downloads.
pub const ALLOWED_RUNTIME_HOSTS: &[&str] = &[
    "github.com",
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
    "nodejs.org",
    "dl.strem.io",
    "raw.githubusercontent.com",
];

const BOOTSTRAP_USER_AGENT: &str = concat!("AetherPlayer/", env!("CARGO_PKG_VERSION"));
const MAX_REDIRECT_HOPS: usize = 5;

const LIBMPV_MAX_ZIP_BYTES: usize = 128 * 1024 * 1024;
const LIBMPV_MAX_DLL_BYTES: usize = 200 * 1024 * 1024;
const SERVER_JS_MAX_BYTES: usize = 32 * 1024 * 1024;
const NODE_MAX_ZIP_BYTES: usize = 96 * 1024 * 1024;
const NODE_MAX_EXE_BYTES: usize = 128 * 1024 * 1024;
const FFMPEG_MAX_GZ_BYTES: usize = 96 * 1024 * 1024;
const FFMPEG_MAX_EXE_BYTES: usize = 128 * 1024 * 1024;

// ============================================================================
// PUBLIC DOMAIN TYPES
// ============================================================================

/// Core runtime components monitored and bootstrapped by AetherPlayer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RuntimeComponent {
    Libmpv,
    StreamingServer,
    Ffmpeg,
    StarterAddons,
}

impl RuntimeComponent {
    pub fn label_tr(&self) -> &'static str {
        match self {
            Self::Libmpv => "Video Motoru (libmpv)",
            Self::StreamingServer => "P2P Akış Sunucusu",
            Self::Ffmpeg => "Altyazı Çıkarıcı (FFmpeg)",
            Self::StarterAddons => "Başlangıç Eklenti Paketi",
        }
    }
}

/// Snapshot of runtime availability across video playback, P2P streaming, FFmpeg, and starter addons.
#[derive(Debug, Clone, Default)]
pub struct RuntimeHealthSnapshot {
    pub libmpv_ready: bool,
    pub libmpv_source: String,
    pub libmpv_path: Option<PathBuf>,
    pub server_binary_ready: bool,
    pub server_source: String,
    pub ffmpeg_ready: bool,
    pub ffmpeg_source: String,
    pub ffmpeg_path: Option<PathBuf>,
    pub starter_addons_installed: usize,
    pub starter_addons_total: usize,
}

impl RuntimeHealthSnapshot {
    /// Returns the list of missing core binary runtimes (`Libmpv`, `StreamingServer`, `Ffmpeg`).
    pub fn missing_core_runtimes(&self) -> Vec<RuntimeComponent> {
        let mut missing = Vec::new();
        if !self.libmpv_ready {
            missing.push(RuntimeComponent::Libmpv);
        }
        if !self.server_binary_ready {
            missing.push(RuntimeComponent::StreamingServer);
        }
        if !self.ffmpeg_ready {
            missing.push(RuntimeComponent::Ffmpeg);
        }
        missing
    }

    /// Returns `true` when all three core binary runtimes (`libmpv`, P2P server, `ffmpeg`) are ready.
    pub fn all_ready(&self) -> bool {
        self.libmpv_ready && self.server_binary_ready && self.ffmpeg_ready
    }
}

/// Live atomic progress tracker shared between async runtime bootstrap tasks and GPUI UI surfaces.
#[derive(Debug)]
pub struct BootstrapProgress {
    pub downloaded_bytes: AtomicU64,
    pub total_bytes: AtomicU64,
    pub percent: AtomicU8,
    pub label: RwLock<String>,
}

impl Default for BootstrapProgress {
    fn default() -> Self {
        Self::new()
    }
}

impl BootstrapProgress {
    pub fn new() -> Self {
        Self::with_label("Hazırlanıyor...")
    }

    pub fn with_label(label: impl Into<String>) -> Self {
        Self {
            downloaded_bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            percent: AtomicU8::new(0),
            label: RwLock::new(label.into()),
        }
    }

    pub fn set_label(&self, text: impl Into<String>) {
        *self.label.write() = text.into();
    }

    pub fn label_text(&self) -> String {
        self.label.read().clone()
    }

    pub fn percent_u8(&self) -> u8 {
        self.percent.load(Ordering::Relaxed).min(100)
    }

    pub fn downloaded(&self) -> u64 {
        self.downloaded_bytes.load(Ordering::Relaxed)
    }

    pub fn total(&self) -> u64 {
        self.total_bytes.load(Ordering::Relaxed)
    }
}

// ============================================================================
// MANAGED PATHS & HEALTH PROBING
// ============================================================================

/// Returns `%APPDATA%\aether-gpui\runtime`.
pub fn managed_runtime_dir() -> PathBuf {
    app_data_dir().join("runtime")
}

/// Returns `%APPDATA%\aether-gpui\runtime\server`.
pub fn managed_server_dir() -> PathBuf {
    managed_runtime_dir().join("server")
}

fn node_exe_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "node.exe"
    } else {
        "node"
    }
}

fn ffmpeg_exe_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    }
}

/// Searches `PATH` for an existing `node.exe` (`node` on Unix) so the streaming server bootstrap
/// can skip the 28.88 MB Node.js download whenever Node is already installed.
pub fn find_node_on_path() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let exe = node_exe_name();
    for dir in std::env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn normalize_path_for_prefix(path: &Path) -> String {
    let unified = path.to_string_lossy().replace('\\', "/");
    let trimmed = unified.trim_end_matches('/');
    if cfg!(target_os = "windows") {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

fn path_is_within(path: &Path, root: &Path) -> bool {
    let p = normalize_path_for_prefix(path);
    let r = normalize_path_for_prefix(root);
    if r.is_empty() {
        return false;
    }
    p == r || p.starts_with(&format!("{r}/"))
}

fn classify_runtime_source(path: &Path, managed_root: &Path, exe_dir: Option<&Path>) -> String {
    if path_is_within(path, managed_root) {
        return "AetherPlayer Otomatik Kurulum".to_string();
    }
    if let Some(ed) = exe_dir {
        if path_is_within(path, ed) {
            return "Yerel Klasör".to_string();
        }
    }
    let lowered = normalize_path_for_prefix(path);
    if lowered.contains("/stremio") || lowered.contains("stremio-enhanced") {
        return "Sistem / Stremio".to_string();
    }
    "Sistem / PATH".to_string()
}

fn count_starter_addons(installed_addons: &[InstalledAddon]) -> (usize, usize) {
    let norm_url = |raw: &str| -> String {
        normalize_manifest_url(raw)
            .unwrap_or_else(|| raw.trim().to_string())
            .trim_end_matches('/')
            .to_ascii_lowercase()
    };

    let starters: Vec<_> = curated_featured_addons()
        .into_iter()
        .filter(|entry| entry.starter_pack)
        .collect();
    let total = starters.len();

    let installed = starters
        .iter()
        .filter(|entry| {
            let entry_id = entry.id.trim();
            let entry_url = norm_url(&entry.transport_url);
            installed_addons.iter().any(|inst| {
                inst.enabled
                    && ((!entry_id.is_empty() && inst.id.trim().eq_ignore_ascii_case(entry_id))
                        || (!entry_url.is_empty() && norm_url(&inst.transport_url) == entry_url))
            })
        })
        .count();

    (installed, total)
}

/// Synchronously probes local runtime readiness across `libmpv-2.dll`, P2P streaming server,
/// `ffmpeg.exe`, and installed Starter Pack addons.
///
/// Source labels are always sanitized human-readable Turkish labels (`"Sistem / Stremio"`,
/// `"AetherPlayer Otomatik Kurulum"`, `"Yerel Klasör"`, `"Sistem / PATH"`, `"Eksik"`) with zero
/// personal filesystem paths.
pub fn probe_runtime_health(installed_addons: &[InstalledAddon]) -> RuntimeHealthSnapshot {
    let managed_root = managed_runtime_dir();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    let libmpv_path = discover_libmpv_path();
    let server_spec = discover_local_streaming_server();
    let ffmpeg_path = discover_ffmpeg_path();

    probe_runtime_health_from_parts(
        libmpv_path,
        server_spec.map(|s| s.working_dir),
        ffmpeg_path,
        installed_addons,
        &managed_root,
        exe_dir.as_deref(),
    )
}

fn probe_runtime_health_from_parts(
    libmpv_path: Option<PathBuf>,
    server_working_dir: Option<PathBuf>,
    ffmpeg_path: Option<PathBuf>,
    installed_addons: &[InstalledAddon],
    managed_root: &Path,
    exe_dir: Option<&Path>,
) -> RuntimeHealthSnapshot {
    let (libmpv_ready, libmpv_source) = match libmpv_path.as_deref() {
        Some(path) => (true, classify_runtime_source(path, managed_root, exe_dir)),
        None => (false, "Eksik".to_string()),
    };

    let (server_binary_ready, server_source) = match server_working_dir.as_deref() {
        Some(dir) => (true, classify_runtime_source(dir, managed_root, exe_dir)),
        None => (false, "Eksik".to_string()),
    };

    let (ffmpeg_ready, ffmpeg_source) = match ffmpeg_path.as_deref() {
        Some(path) => (true, classify_runtime_source(path, managed_root, exe_dir)),
        None => (false, "Eksik".to_string()),
    };

    let (starter_addons_installed, starter_addons_total) = count_starter_addons(installed_addons);

    RuntimeHealthSnapshot {
        libmpv_ready,
        libmpv_source,
        libmpv_path,
        server_binary_ready,
        server_source,
        ffmpeg_ready,
        ffmpeg_source,
        ffmpeg_path,
        starter_addons_installed,
        starter_addons_total,
    }
}

// ============================================================================
// SECURITY: HTTPS ALLOWLIST, REDIRECT POLICY, PE32+ x64 & ATOMIC WIN32 MOVE
// ============================================================================

/// Validates that `raw_url` uses HTTPS and points to one of the pinned official runtime hosts
/// (`github.com`, `release-assets.githubusercontent.com`, `objects.githubusercontent.com`,
/// `nodejs.org`, `dl.strem.io`, `raw.githubusercontent.com`).
pub fn is_allowed_runtime_url(raw_url: &str) -> bool {
    is_allowed_runtime_url_with_mode(raw_url, false)
}

fn is_allowed_runtime_url_with_mode(raw_url: &str, allow_localhost_http: bool) -> bool {
    if raw_url.is_empty()
        || raw_url.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c, '&' | '|' | '<' | '>' | '^' | '"')
        })
    {
        return false;
    }
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return false;
    };
    is_allowed_parsed_runtime_url(&parsed, allow_localhost_http)
}

fn is_allowed_parsed_runtime_url(parsed: &url::Url, allow_localhost_http: bool) -> bool {
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if allow_localhost_http
        && parsed.scheme() == "http"
        && (host.eq_ignore_ascii_case("127.0.0.1") || host.eq_ignore_ascii_case("localhost"))
    {
        return true;
    }
    if parsed.scheme() != "https" {
        return false;
    }
    ALLOWED_RUNTIME_HOSTS
        .iter()
        .any(|allowed| host.eq_ignore_ascii_case(allowed))
}

/// Validates that `bytes` is a genuine Windows x64 PE32+ binary (DLL or EXE):
/// - DOS header `MZ` magic
/// - PE signature `PE\0\0` at `e_lfanew`
/// - COFF `Machine == 0x8664` (`IMAGE_FILE_MACHINE_AMD64`)
/// - Optional Header `Magic == 0x020B` (`IMAGE_NT_OPTIONAL_HDR64_MAGIC`, PE32+)
pub fn verify_pe32_plus_x64(bytes: &[u8]) -> Result<()> {
    if bytes.len() < 0x40 {
        bail!("PE ikilisi çok kısa (DOS başlığı eksik).");
    }
    if &bytes[0..2] != b"MZ" {
        bail!("Geçersiz PE dosyası: MZ imzası bulunamadı.");
    }

    let e_lfanew = u32::from_le_bytes([bytes[0x3C], bytes[0x3D], bytes[0x3E], bytes[0x3F]]) as usize;
    if e_lfanew < 0x40 {
        bail!("Geçersiz PE başlık ofseti (e_lfanew={e_lfanew:#x}).");
    }
    let coff_off = e_lfanew
        .checked_add(4)
        .ok_or_else(|| anyhow!("PE COFF ofseti taşmış."))?;
    let opt_off = coff_off
        .checked_add(20)
        .ok_or_else(|| anyhow!("PE opsiyonel başlık ofseti taşmış."))?;
    let min_end = opt_off
        .checked_add(2)
        .ok_or_else(|| anyhow!("PE opsiyonel başlık sonu taşmış."))?;
    if min_end > bytes.len() {
        bail!("PE ikilisi eksik veya bozuk (başlık sınır dışında).");
    }

    if &bytes[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        bail!("Geçersiz PE dosyası: PE\\0\\0 imzası bulunamadı.");
    }

    let machine = u16::from_le_bytes([bytes[coff_off], bytes[coff_off + 1]]);
    if machine != 0x8664 {
        bail!("Beklenmeyen PE mimarisi: {machine:#06x} (x64 0x8664 bekleniyordu).");
    }

    let size_of_opt = u16::from_le_bytes([bytes[coff_off + 16], bytes[coff_off + 17]]) as usize;
    let opt_end = opt_off
        .checked_add(size_of_opt)
        .ok_or_else(|| anyhow!("PE opsiyonel başlık boyutu taşmış."))?;
    if size_of_opt < 2 || opt_end > bytes.len() {
        bail!("Geçersiz PE opsiyonel başlık boyutu ({size_of_opt}).");
    }

    let opt_magic = u16::from_le_bytes([bytes[opt_off], bytes[opt_off + 1]]);
    if opt_magic != 0x020B {
        bail!(
            "Beklenmeyen PE opsiyonel başlık türü: {opt_magic:#06x} (PE32+ 0x020B bekleniyordu)."
        );
    }

    Ok(())
}

#[cfg(target_os = "windows")]
mod win32_fs {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use anyhow::{anyhow, Result};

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

    fn to_wide_null(path: &Path) -> Vec<u16> {
        OsStr::new(path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn move_file_replace(from: &Path, to: &Path) -> Result<()> {
        let from_w = to_wide_null(from);
        let to_w = to_wide_null(to);
        // SAFETY: Both UTF-16 buffers are NUL-terminated and live for the entire FFI call.
        let ok = unsafe {
            MoveFileExW(
                from_w.as_ptr(),
                to_w.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok == 0 {
            let err = std::io::Error::last_os_error();
            return Err(anyhow!(
                "MoveFileExW({} -> {}) başarısız: {err}",
                from.display(),
                to.display()
            ));
        }
        Ok(())
    }
}

fn atomic_replace_file(from: &Path, to: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        win32_fs::move_file_replace(from, to)
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
            .with_context(|| format!("Dosya taşınamadı: {} -> {}", from.display(), to.display()))
    }
}

fn pid_scoped_part_path(dest: &Path, pid: u32) -> Result<PathBuf> {
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow!("Hedef klasör belirlenemedi: {}", dest.display()))?;
    let filename = dest
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("Geçersiz hedef dosya adı: {}", dest.display()))?;
    Ok(parent.join(format!("{filename}.part.{pid}")))
}

fn write_bytes_atomic(dest: &Path, bytes: &[u8], cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
    }
    let parent = dest
        .parent()
        .ok_or_else(|| anyhow!("Hedef klasör belirlenemedi: {}", dest.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("Runtime klasörü oluşturulamadı: {}", parent.display()))?;

    let part_path = pid_scoped_part_path(dest, std::process::id())?;

    let write_res = (|| -> Result<()> {
        let mut file = File::create(&part_path).with_context(|| {
            format!("Geçici dosya oluşturulamadı: {}", part_path.display())
        })?;
        file.write_all(bytes)
            .with_context(|| format!("Geçici dosyaya yazılamadı: {}", part_path.display()))?;
        file.sync_all()
            .with_context(|| format!("Geçici dosya diske eşitlenemedi: {}", part_path.display()))?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    if cancel.load(Ordering::Relaxed) {
        let _ = fs::remove_file(&part_path);
        bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
    }

    if let Err(err) = atomic_replace_file(&part_path, dest) {
        let _ = fs::remove_file(&part_path);
        return Err(err).context("Doğrulanan runtime dosyası hedefe yerleştirilemedi");
    }

    Ok(())
}

// ============================================================================
// HARDENED STREAMING DOWNLOADER + SHA-256 VERIFIER
// ============================================================================

fn build_runtime_download_client(allow_localhost_http: bool) -> Result<reqwest::Client> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= MAX_REDIRECT_HOPS {
            return attempt.error("Runtime indirmesinde çok fazla yönlendirme algılandı.");
        }
        if !is_allowed_parsed_runtime_url(attempt.url(), allow_localhost_http) {
            let blocked = attempt.url().to_string();
            return attempt.error(format!(
                "İzin verilmeyen yönlendirme adresi engellendi: {blocked}"
            ));
        }
        attempt.follow()
    });

    let mut builder = reqwest::Client::builder()
        .redirect(policy)
        .no_gzip()
        .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(60))
        .tcp_nodelay(true)
        .user_agent(BOOTSTRAP_USER_AGENT);

    if allow_localhost_http {
        builder = builder.no_proxy();
    }

    builder
        .build()
        .context("Runtime indirme HTTP istemcisi oluşturulamadı")
}

#[allow(clippy::too_many_arguments)]
async fn download_and_verify_sha256(
    url: &str,
    expected_sha256: &str,
    max_download_bytes: usize,
    stage_label: &str,
    pct_start: u8,
    pct_end: u8,
    progress: &BootstrapProgress,
    cancel: &AtomicBool,
    allow_localhost_http: bool,
) -> Result<Vec<u8>> {
    if cancel.load(Ordering::Relaxed) {
        bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
    }

    let expected_norm = expected_sha256.trim().to_ascii_lowercase();
    if expected_norm.len() != 64 || !expected_norm.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("Geçersiz sabitlenmiş SHA-256 özeti.");
    }

    if !is_allowed_runtime_url_with_mode(url, allow_localhost_http) {
        bail!("İzin verilmeyen runtime indirme adresi reddedildi.");
    }

    progress.set_label(stage_label);
    progress.downloaded_bytes.store(0, Ordering::Relaxed);
    progress.total_bytes.store(0, Ordering::Relaxed);
    progress.percent.store(pct_start, Ordering::Relaxed);

    let client = build_runtime_download_client(allow_localhost_http)?;
    let mut resp = client
        .get(url)
        .send()
        .await
        .with_context(|| format!("Runtime indirilemedi: {url}"))?;

    let status = resp.status();
    if !status.is_success() {
        bail!("Runtime sunucusu HTTP {} döndürdü.", status.as_u16());
    }

    if let Some(cl) = resp.content_length() {
        if cl > max_download_bytes as u64 {
            bail!(
                "Runtime dosyası izin verilen boyut sınırını aşıyor ({cl} > {max_download_bytes})."
            );
        }
        progress.total_bytes.store(cl, Ordering::Relaxed);
    }

    let cap = progress
        .total()
        .min(max_download_bytes as u64)
        .min(64 * 1024 * 1024) as usize;
    let mut buf = Vec::with_capacity(cap);
    let mut hasher = Sha256::new();

    while let Some(chunk) = resp
        .chunk()
        .await
        .context("Runtime indirilirken bağlantı kesildi")?
    {
        if cancel.load(Ordering::Relaxed) {
            bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
        }
        if buf.len().saturating_add(chunk.len()) > max_download_bytes {
            bail!("Runtime indirmesi izin verilen boyut sınırını aştı.");
        }
        hasher.update(&chunk);
        buf.extend_from_slice(&chunk);

        let dl = buf.len() as u64;
        progress.downloaded_bytes.store(dl, Ordering::Relaxed);
        let total = progress.total();
        if total > 0 {
            let frac = (dl as f64 / total as f64).clamp(0.0, 1.0);
            let span = pct_end.saturating_sub(pct_start) as f64;
            let pct = (pct_start as f64 + frac * span).round().clamp(0.0, 100.0) as u8;
            progress.percent.store(pct, Ordering::Relaxed);
        }
    }

    if cancel.load(Ordering::Relaxed) {
        bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
    }

    if progress.total() == 0 {
        progress
            .total_bytes
            .store(buf.len() as u64, Ordering::Relaxed);
    }
    progress.percent.store(pct_end, Ordering::Relaxed);

    let actual_sha = hasher.finalize_hex();
    if actual_sha != expected_norm {
        bail!(
            "SHA-256 doğrulaması başarısız (beklenen {expected_norm}, gerçek {actual_sha})."
        );
    }

    Ok(buf)
}

// ============================================================================
// ASYNC BOOTSTRAP PIPELINES
// ============================================================================

/// Downloads, SHA-256 verifies, unpacks, PE32+ x64 validates, and atomically installs
/// `libmpv-2.dll` into `%APPDATA%\aether-gpui\runtime\libmpv-2.dll`.
pub async fn bootstrap_libmpv(
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    bootstrap_libmpv_inner(
        LIBMPV_ZIP_URL,
        LIBMPV_ZIP_SHA256,
        &managed_runtime_dir(),
        progress,
        cancel,
        false,
    )
    .await
}

/// Testable `libmpv-2.dll` bootstrap helper accepting an explicit URL, pinned SHA-256, and target dir.
///
/// Enforces the strict HTTPS host allowlist in production builds; permits `http://127.0.0.1`
/// mock servers only under `cfg!(test)`.
pub async fn bootstrap_libmpv_from_url(
    url: &str,
    expected_sha256: &str,
    dest_dir: &Path,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    bootstrap_libmpv_inner(
        url,
        expected_sha256,
        dest_dir,
        progress,
        cancel,
        cfg!(test),
    )
    .await
}

async fn bootstrap_libmpv_inner(
    url: &str,
    expected_sha256: &str,
    dest_dir: &Path,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
    allow_localhost_http: bool,
) -> Result<PathBuf> {
    let zip_bytes = download_and_verify_sha256(
        url,
        expected_sha256,
        LIBMPV_MAX_ZIP_BYTES,
        "Video motoru indiriliyor (libmpv)...",
        0,
        85,
        &progress,
        &cancel,
        allow_localhost_http,
    )
    .await?;

    if cancel.load(Ordering::Relaxed) {
        bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
    }

    progress.set_label("libmpv-2.dll çıkartılıyor ve doğrulanıyor...");
    progress.percent.store(90, Ordering::Relaxed);

    let dll_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let extracted = extract_zip_entry_bytes(&zip_bytes, "libmpv-2.dll", LIBMPV_MAX_DLL_BYTES)
            .context("libmpv-2.dll ZIP paketinden çıkartılamadı")?;
        verify_pe32_plus_x64(&extracted)
            .context("libmpv-2.dll geçerli bir Windows x64 PE32+ ikilisi değil")?;
        Ok(extracted)
    })
    .await
    .context("libmpv-2.dll çıkarma görevi başarısız")??;

    progress.set_label("libmpv-2.dll yerleştiriliyor...");
    progress.percent.store(97, Ordering::Relaxed);

    let dest_path = dest_dir.join("libmpv-2.dll");
    let dest_clone = dest_path.clone();
    let cancel_clone = Arc::clone(&cancel);
    tokio::task::spawn_blocking(move || write_bytes_atomic(&dest_clone, &dll_bytes, &cancel_clone))
        .await
        .context("libmpv-2.dll yazma görevi başarısız")??;

    progress.set_label("Video motoru (libmpv) hazır!");
    progress.percent.store(100, Ordering::Relaxed);
    Ok(dest_path)
}

/// Downloads, SHA-256 verifies, and atomically installs the standalone P2P Streaming Server
/// (`server.js` + `node.exe` ONLY if `node.exe` is NOT already present on `PATH`) into
/// `%APPDATA%\aether-gpui\runtime\server`.
///
/// Returns the installed `server.js` path on success.
pub async fn bootstrap_streaming_server(
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    let node_source = if find_node_on_path().is_none() {
        Some((NODE_ZIP_URL, NODE_ZIP_SHA256))
    } else {
        None
    };

    bootstrap_streaming_server_inner(
        SERVER_JS_URL,
        SERVER_JS_SHA256,
        node_source,
        &managed_server_dir(),
        progress,
        cancel,
        false,
    )
    .await
}

/// Testable streaming server bootstrap helper accepting explicit URLs, pinned SHA-256 digests,
/// optional Node.js `.zip` `(url, sha256)`, and target server directory.
///
/// Enforces the strict HTTPS host allowlist in production builds; permits `http://127.0.0.1`
/// mock servers only under `cfg!(test)`.
pub async fn bootstrap_streaming_server_from_urls(
    server_js_url: &str,
    server_js_sha256: &str,
    node_zip: Option<(&str, &str)>,
    dest_server_dir: &Path,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    bootstrap_streaming_server_inner(
        server_js_url,
        server_js_sha256,
        node_zip,
        dest_server_dir,
        progress,
        cancel,
        cfg!(test),
    )
    .await
}

async fn bootstrap_streaming_server_inner(
    server_js_url: &str,
    server_js_sha256: &str,
    node_zip: Option<(&str, &str)>,
    dest_server_dir: &Path,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
    allow_localhost_http: bool,
) -> Result<PathBuf> {
    let need_node = node_zip.is_some();
    let server_pct_end = if need_node { 25 } else { 90 };

    let server_js_bytes = download_and_verify_sha256(
        server_js_url,
        server_js_sha256,
        SERVER_JS_MAX_BYTES,
        "P2P akış sunucusu indiriliyor (server.js)...",
        0,
        server_pct_end,
        &progress,
        &cancel,
        allow_localhost_http,
    )
    .await?;

    if server_js_bytes.is_empty() {
        bail!("İndirilen server.js dosyası boş.");
    }

    let server_js_path = dest_server_dir.join("server.js");
    let sjs_clone = server_js_path.clone();
    let cancel_clone = Arc::clone(&cancel);
    tokio::task::spawn_blocking(move || {
        write_bytes_atomic(&sjs_clone, &server_js_bytes, &cancel_clone)
    })
    .await
    .context("server.js yazma görevi başarısız")??;

    if let Some((node_url, node_sha256)) = node_zip {
        let zip_bytes = download_and_verify_sha256(
            node_url,
            node_sha256,
            NODE_MAX_ZIP_BYTES,
            "Node.js çalışma zamanı indiriliyor...",
            server_pct_end,
            88,
            &progress,
            &cancel,
            allow_localhost_http,
        )
        .await?;

        if cancel.load(Ordering::Relaxed) {
            bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
        }

        progress.set_label("node.exe çıkartılıyor ve doğrulanıyor...");
        progress.percent.store(92, Ordering::Relaxed);

        let node_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
            let extracted = extract_zip_entry_bytes(&zip_bytes, "node.exe", NODE_MAX_EXE_BYTES)
                .context("node.exe ZIP paketinden çıkartılamadı")?;
            verify_pe32_plus_x64(&extracted)
                .context("node.exe geçerli bir Windows x64 PE32+ ikilisi değil")?;
            Ok(extracted)
        })
        .await
        .context("node.exe çıkarma görevi başarısız")??;

        progress.set_label("node.exe yerleştiriliyor...");
        progress.percent.store(97, Ordering::Relaxed);

        let node_dest = dest_server_dir.join(node_exe_name());
        let cancel_node = Arc::clone(&cancel);
        tokio::task::spawn_blocking(move || {
            write_bytes_atomic(&node_dest, &node_bytes, &cancel_node)
        })
        .await
        .context("node.exe yazma görevi başarısız")??;
    }

    progress.set_label("P2P akış sunucusu hazır!");
    progress.percent.store(100, Ordering::Relaxed);
    Ok(server_js_path)
}

/// Downloads, SHA-256 verifies, gunzips, PE32+ x64 validates, and atomically installs
/// `ffmpeg.exe` into `%APPDATA%\aether-gpui\runtime\ffmpeg.exe`.
pub async fn bootstrap_ffmpeg(
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    bootstrap_ffmpeg_inner(
        FFMPEG_GZ_URL,
        FFMPEG_GZ_SHA256,
        &managed_runtime_dir(),
        progress,
        cancel,
        false,
    )
    .await
}

/// Testable `ffmpeg.exe` bootstrap helper accepting an explicit `.gz` URL, pinned SHA-256, and target dir.
///
/// Enforces the strict HTTPS host allowlist in production builds; permits `http://127.0.0.1`
/// mock servers only under `cfg!(test)`.
pub async fn bootstrap_ffmpeg_from_url(
    url: &str,
    expected_sha256: &str,
    dest_dir: &Path,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    bootstrap_ffmpeg_inner(
        url,
        expected_sha256,
        dest_dir,
        progress,
        cancel,
        cfg!(test),
    )
    .await
}

async fn bootstrap_ffmpeg_inner(
    url: &str,
    expected_sha256: &str,
    dest_dir: &Path,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
    allow_localhost_http: bool,
) -> Result<PathBuf> {
    let gz_bytes = download_and_verify_sha256(
        url,
        expected_sha256,
        FFMPEG_MAX_GZ_BYTES,
        "FFmpeg indiriliyor...",
        0,
        85,
        &progress,
        &cancel,
        allow_localhost_http,
    )
    .await?;

    if cancel.load(Ordering::Relaxed) {
        bail!("Bileşen kurulumu kullanıcı tarafından iptal edildi.");
    }

    progress.set_label("ffmpeg.exe açılıyor ve doğrulanıyor...");
    progress.percent.store(90, Ordering::Relaxed);

    let exe_bytes = tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
        let unpacked = gunzip_bytes_with_limit(&gz_bytes, FFMPEG_MAX_EXE_BYTES)
            .context("ffmpeg.exe GZIP arşivi açılamadı")?;
        verify_pe32_plus_x64(&unpacked)
            .context("ffmpeg.exe geçerli bir Windows x64 PE32+ ikilisi değil")?;
        Ok(unpacked)
    })
    .await
    .context("ffmpeg.exe açma görevi başarısız")??;

    progress.set_label("ffmpeg.exe yerleştiriliyor...");
    progress.percent.store(97, Ordering::Relaxed);

    let dest_path = dest_dir.join(ffmpeg_exe_name());
    let dest_clone = dest_path.clone();
    let cancel_clone = Arc::clone(&cancel);
    tokio::task::spawn_blocking(move || write_bytes_atomic(&dest_clone, &exe_bytes, &cancel_clone))
        .await
        .context("ffmpeg.exe yazma görevi başarısız")??;

    progress.set_label("Altyazı çıkarıcı (FFmpeg) hazır!");
    progress.percent.store(100, Ordering::Relaxed);
    Ok(dest_path)
}

/// Dispatches runtime installation for a single [`RuntimeComponent`].
pub async fn bootstrap_component(
    component: RuntimeComponent,
    progress: Arc<BootstrapProgress>,
    cancel: Arc<AtomicBool>,
) -> Result<PathBuf> {
    match component {
        RuntimeComponent::Libmpv => bootstrap_libmpv(progress, cancel).await,
        RuntimeComponent::StreamingServer => bootstrap_streaming_server(progress, cancel).await,
        RuntimeComponent::Ffmpeg => bootstrap_ffmpeg(progress, cancel).await,
        RuntimeComponent::StarterAddons => {
            bail!("Başlangıç eklentileri yerel oturum üzerinden otomatik eklenir.");
        }
    }
}

// ============================================================================
// OFFLINE UNIT TESTS
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::local_ai::{
        build_test_gzip_for_crate, build_test_zip_for_crate, deflate_fixed_huffman_for_crate,
    };
    use crate::core::updater::sha256_hex;

    fn build_synthetic_pe32_plus(machine: u16, opt_magic: u16, subsystem: u16) -> Vec<u8> {
        let e_lfanew: usize = 0x80;
        let opt_size: usize = 0xF0;
        let mut buf = vec![0u8; e_lfanew + 4 + 20 + opt_size + 64];
        buf[0..2].copy_from_slice(b"MZ");
        buf[0x3C..0x40].copy_from_slice(&(e_lfanew as u32).to_le_bytes());
        buf[e_lfanew..e_lfanew + 4].copy_from_slice(b"PE\0\0");
        let coff = e_lfanew + 4;
        buf[coff..coff + 2].copy_from_slice(&machine.to_le_bytes());
        buf[coff + 16..coff + 18].copy_from_slice(&(opt_size as u16).to_le_bytes());
        let opt = coff + 20;
        buf[opt..opt + 2].copy_from_slice(&opt_magic.to_le_bytes());
        buf[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        buf
    }

    #[test]
    fn runtime_constants_and_managed_paths_are_canonical() {
        assert_eq!(LIBMPV_ZIP_SHA256.len(), 64);
        assert_eq!(SERVER_JS_SHA256.len(), 64);
        assert_eq!(NODE_ZIP_SHA256.len(), 64);
        assert_eq!(FFMPEG_GZ_SHA256.len(), 64);

        assert!(is_allowed_runtime_url(LIBMPV_ZIP_URL));
        assert!(is_allowed_runtime_url(SERVER_JS_URL));
        assert!(is_allowed_runtime_url(NODE_ZIP_URL));
        assert!(is_allowed_runtime_url(FFMPEG_GZ_URL));

        assert!(managed_runtime_dir().ends_with(Path::new("aether-gpui").join("runtime")));
        assert!(
            managed_server_dir().ends_with(Path::new("aether-gpui").join("runtime").join("server"))
        );

        assert_eq!(RuntimeComponent::Libmpv.label_tr(), "Video Motoru (libmpv)");
        assert_eq!(
            RuntimeComponent::StreamingServer.label_tr(),
            "P2P Akış Sunucusu"
        );
        assert_eq!(
            RuntimeComponent::Ffmpeg.label_tr(),
            "Altyazı Çıkarıcı (FFmpeg)"
        );
        assert_eq!(
            RuntimeComponent::StarterAddons.label_tr(),
            "Başlangıç Eklenti Paketi"
        );

        let prog = BootstrapProgress::new();
        assert_eq!(prog.percent_u8(), 0);
        assert_eq!(prog.downloaded(), 0);
        assert_eq!(prog.total(), 0);
        prog.set_label("Test aşaması");
        assert_eq!(prog.label_text(), "Test aşaması");
    }

    #[test]
    fn runtime_url_allowlist_enforces_https_and_exact_hosts() {
        for good in [
            "https://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv-v0.42.0-x86_64-w64-mingw32-lgpl.zip",
            "https://release-assets.githubusercontent.com/github-production-release-asset/12345",
            "https://objects.githubusercontent.com/github-production-release-asset-2e65be/67890",
            "https://nodejs.org/dist/v20.20.2/node-v20.20.2-win-x64.zip",
            "https://dl.strem.io/server/v4.25.0/desktop/server.js",
            "https://raw.githubusercontent.com/Stremio/stremio-shell-ng/v5.0.31/libmpv-2_x64.zip",
        ] {
            assert!(is_allowed_runtime_url(good), "expected allowed URL: {good}");
        }

        for bad in [
            "",
            "http://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv.zip",
            "http://dl.strem.io/server/v4.25.0/desktop/server.js",
            "http://127.0.0.1:8080/libmpv.zip",
            "https://evil.github.com/libmpv.zip",
            "https://github.com.evil.example/libmpv.zip",
            "https://user:pass@github.com/mpv-player/mpv/file.zip",
            "https://example.com/libmpv.zip",
            "file:///C:/Windows/System32/calc.exe",
            "https://github.com/foo bar.zip",
            "https://github.com/foo&bar.zip",
        ] {
            assert!(
                !is_allowed_runtime_url(bad),
                "expected rejected URL: {bad}"
            );
        }
    }

    #[test]
    fn verify_pe32_plus_x64_accepts_valid_and_rejects_corrupt_or_32bit_headers() {
        // Valid x64 DLL/Console/GUI PE32+
        let dll_pe = build_synthetic_pe32_plus(0x8664, 0x020B, 3);
        assert!(verify_pe32_plus_x64(&dll_pe).is_ok());
        let gui_pe = build_synthetic_pe32_plus(0x8664, 0x020B, 2);
        assert!(verify_pe32_plus_x64(&gui_pe).is_ok());

        // Reject too short / non-MZ
        assert!(verify_pe32_plus_x64(&[]).is_err());
        assert!(verify_pe32_plus_x64(b"not a pe binary at all").is_err());

        // Reject 32-bit x86 machine
        let pe32_x86 = build_synthetic_pe32_plus(0x014C, 0x010B, 3);
        assert!(verify_pe32_plus_x64(&pe32_x86).is_err());

        // Reject ARM64 machine
        let pe_arm64 = build_synthetic_pe32_plus(0xAA64, 0x020B, 3);
        assert!(verify_pe32_plus_x64(&pe_arm64).is_err());

        // Reject PE32 optional magic with x64 machine
        let bad_opt = build_synthetic_pe32_plus(0x8664, 0x010B, 3);
        assert!(verify_pe32_plus_x64(&bad_opt).is_err());

        // Reject corrupted PE signature
        let mut bad_sig = dll_pe.clone();
        bad_sig[0x80] = b'X';
        assert!(verify_pe32_plus_x64(&bad_sig).is_err());

        // Reject e_lfanew overflow / out-of-bounds
        let mut bad_off = dll_pe.clone();
        bad_off[0x3C..0x40].copy_from_slice(&0xFFFF_FF00u32.to_le_bytes());
        assert!(verify_pe32_plus_x64(&bad_off).is_err());
    }

    #[test]
    fn runtime_health_snapshot_source_classification_and_missing_runtimes() {
        let managed_root = PathBuf::from(r"D:\MockProfile\AppData\Roaming\aether-gpui\runtime");
        let exe_dir = PathBuf::from(r"D:\Apps\AetherPlayer");

        // All missing
        let snap_empty = probe_runtime_health_from_parts(
            None,
            None,
            None,
            &[],
            &managed_root,
            Some(&exe_dir),
        );
        assert!(!snap_empty.all_ready());
        assert_eq!(
            snap_empty.missing_core_runtimes(),
            vec![
                RuntimeComponent::Libmpv,
                RuntimeComponent::StreamingServer,
                RuntimeComponent::Ffmpeg,
            ]
        );
        assert_eq!(snap_empty.libmpv_source, "Eksik");
        assert_eq!(snap_empty.server_source, "Eksik");
        assert_eq!(snap_empty.ffmpeg_source, "Eksik");
        assert_eq!(snap_empty.starter_addons_installed, 0);
        assert_eq!(snap_empty.starter_addons_total, 8);

        // Mixed sources: Stremio libmpv, managed server, local-dir ffmpeg + 2 starter addons
        let starters = curated_featured_addons();
        let installed: Vec<InstalledAddon> = starters
            .into_iter()
            .filter(|a| a.starter_pack)
            .take(2)
            .map(|a| InstalledAddon {
                id: a.id,
                name: a.name,
                version: a.version,
                description: a.description,
                transport_url: a.transport_url,
                logo: a.logo,
                resources: a.resources,
                types: a.types,
                catalogs: Vec::new(),
                official: a.official,
                enabled: true,
                configurable: a.configurable,
                configuration_required: a.configuration_required,
            })
            .collect();

        let snap_ready = probe_runtime_health_from_parts(
            Some(PathBuf::from(
                r"D:\MockProfile\AppData\Local\Programs\Stremio\libmpv-2.dll",
            )),
            Some(managed_root.join("server")),
            Some(exe_dir.join("ffmpeg.exe")),
            &installed,
            &managed_root,
            Some(&exe_dir),
        );
        assert!(snap_ready.all_ready());
        assert!(snap_ready.missing_core_runtimes().is_empty());
        assert_eq!(snap_ready.libmpv_source, "Sistem / Stremio");
        assert_eq!(snap_ready.server_source, "AetherPlayer Otomatik Kurulum");
        assert_eq!(snap_ready.ffmpeg_source, "Yerel Klasör");
        assert_eq!(snap_ready.starter_addons_installed, 2);
        assert_eq!(snap_ready.starter_addons_total, 8);

        // Ensure NO personal path components leak into source labels!
        for label in [
            &snap_ready.libmpv_source,
            &snap_ready.server_source,
            &snap_ready.ffmpeg_source,
        ] {
            assert!(!label.contains("sampleuser"));
            assert!(!label.contains("C:\\"));
            assert!(!label.contains("D:\\"));
        }
    }

    #[test]
    fn mock_http_bootstrap_end_to_end_verifies_sha256_pe_redirects_and_cancel() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        crate::tokio_runtime().block_on(async {
            let valid_dll = build_synthetic_pe32_plus(0x8664, 0x020B, 3);
            let valid_node = build_synthetic_pe32_plus(0x8664, 0x020B, 3);
            let valid_ffmpeg = build_synthetic_pe32_plus(0x8664, 0x020B, 3);
            let bad_pe = b"NOT-A-VALID-PE-BINARY-AT-ALL".to_vec();
            let server_js = b"/* Stremio server.js mock */\nconsole.log('ready');\n".to_vec();

            let libmpv_zip = Arc::new(build_test_zip_for_crate(&[(
                "x86_64/libmpv-2.dll",
                8,
                &valid_dll,
                &deflate_fixed_huffman_for_crate(&valid_dll),
            )]));
            let bad_pe_zip = Arc::new(build_test_zip_for_crate(&[(
                "libmpv-2.dll",
                0,
                &bad_pe,
                &bad_pe,
            )]));
            let node_zip = Arc::new(build_test_zip_for_crate(&[(
                "node-v20.20.2-win-x64/node.exe",
                8,
                &valid_node,
                &deflate_fixed_huffman_for_crate(&valid_node),
            )]));
            let ffmpeg_gz = Arc::new(build_test_gzip_for_crate(&valid_ffmpeg));
            let bad_ffmpeg_gz = Arc::new(build_test_gzip_for_crate(&bad_pe));
            let server_js_arc = Arc::new(server_js.clone());

            let libmpv_sha = sha256_hex(&libmpv_zip);
            let bad_pe_zip_sha = sha256_hex(&bad_pe_zip);
            let node_sha = sha256_hex(&node_zip);
            let server_js_sha = sha256_hex(&server_js);
            let ffmpeg_sha = sha256_hex(&ffmpeg_gz);
            let bad_ffmpeg_sha = sha256_hex(&bad_ffmpeg_gz);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();

            let s_libmpv = Arc::clone(&libmpv_zip);
            let s_bad_pe = Arc::clone(&bad_pe_zip);
            let s_node = Arc::clone(&node_zip);
            let s_sjs = Arc::clone(&server_js_arc);
            let s_ff = Arc::clone(&ffmpeg_gz);
            let s_bad_ff = Arc::clone(&bad_ffmpeg_gz);

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut sock, _)) = listener.accept().await else {
                        break;
                    };
                    let s_libmpv = Arc::clone(&s_libmpv);
                    let s_bad_pe = Arc::clone(&s_bad_pe);
                    let s_node = Arc::clone(&s_node);
                    let s_sjs = Arc::clone(&s_sjs);
                    let s_ff = Arc::clone(&s_ff);
                    let s_bad_ff = Arc::clone(&s_bad_ff);
                    tokio::spawn(async move {
                        let mut req = [0u8; 2048];
                        let n = sock.read(&mut req).await.unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req[..n]);
                        let path = req_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");

                        if path == "/evil-redirect" {
                            let resp = "HTTP/1.1 302 Found\r\nLocation: https://evil.example/payload.zip\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                            let _ = sock.write_all(resp.as_bytes()).await;
                            let _ = sock.shutdown().await;
                            return;
                        }

                        let (status, body): (&str, &[u8]) = match path {
                            "/libmpv.zip" => ("200 OK", &s_libmpv),
                            "/libmpv-bad-pe.zip" => ("200 OK", &s_bad_pe),
                            "/node.zip" => ("200 OK", &s_node),
                            "/server.js" => ("200 OK", &s_sjs),
                            "/ffmpeg.gz" => ("200 OK", &s_ff),
                            "/ffmpeg-bad-pe.gz" => ("200 OK", &s_bad_ff),
                            _ => ("404 Not Found", b"not found"),
                        };
                        let hdr = format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = sock.write_all(hdr.as_bytes()).await;
                        let _ = sock.write_all(body).await;
                        let _ = sock.shutdown().await;
                    });
                }
            });

            let root = std::env::temp_dir().join(format!(
                "aether-runtime-bootstrap-test-{}",
                uuid::Uuid::new_v4()
            ));
            let rt_dir = root.join("runtime");
            let srv_dir = rt_dir.join("server");
            let base = format!("http://127.0.0.1:{port}");

            // 1. Valid libmpv bootstrap -> extracts PE32+ DLL atomically, zero leftover .part
            let prog = Arc::new(BootstrapProgress::new());
            let dll_path = bootstrap_libmpv_from_url(
                &format!("{base}/libmpv.zip"),
                &libmpv_sha,
                &rt_dir,
                Arc::clone(&prog),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("valid libmpv bootstrap succeeds");
            assert_eq!(dll_path, rt_dir.join("libmpv-2.dll"));
            assert_eq!(fs::read(&dll_path).unwrap(), valid_dll);
            assert!(!rt_dir.join("libmpv-2.dll.part").exists());
            assert!(!pid_scoped_part_path(&dll_path, std::process::id()).unwrap().exists());
            assert_eq!(prog.percent_u8(), 100);

            // 2. Tampered SHA-256 rejected BEFORE extraction
            let wrong_sha = "0".repeat(64);
            let bad_sha_err = bootstrap_libmpv_from_url(
                &format!("{base}/libmpv.zip"),
                &wrong_sha,
                &root.join("bad_sha"),
                Arc::new(BootstrapProgress::new()),
                Arc::new(AtomicBool::new(false)),
            )
            .await;
            assert!(bad_sha_err.is_err());
            assert!(!root.join("bad_sha").join("libmpv-2.dll").exists());

            // 3. Valid SHA-256 but invalid PE32+ header inside ZIP rejected cleanly
            let bad_pe_err = bootstrap_libmpv_from_url(
                &format!("{base}/libmpv-bad-pe.zip"),
                &bad_pe_zip_sha,
                &root.join("bad_pe"),
                Arc::new(BootstrapProgress::new()),
                Arc::new(AtomicBool::new(false)),
            )
            .await;
            assert!(bad_pe_err.is_err());
            assert!(!root.join("bad_pe").join("libmpv-2.dll").exists());

            // 4. Redirect to disallowed external host blocked by redirect policy
            let redir_err = bootstrap_libmpv_from_url(
                &format!("{base}/evil-redirect"),
                &libmpv_sha,
                &root.join("bad_redir"),
                Arc::new(BootstrapProgress::new()),
                Arc::new(AtomicBool::new(false)),
            )
            .await;
            assert!(redir_err.is_err());

            // 5. Cooperative cancel aborts immediately without writing output
            let cancel_err = bootstrap_libmpv_from_url(
                &format!("{base}/libmpv.zip"),
                &libmpv_sha,
                &root.join("cancelled"),
                Arc::new(BootstrapProgress::new()),
                Arc::new(AtomicBool::new(true)),
            )
            .await;
            assert!(cancel_err.is_err());
            assert!(!root.join("cancelled").join("libmpv-2.dll").exists());

            // 6. Streaming server bootstrap WITH node.exe skipped (simulates PATH node.exe)
            let srv_dir_no_node = root.join("server_no_node");
            let sjs_only = bootstrap_streaming_server_from_urls(
                &format!("{base}/server.js"),
                &server_js_sha,
                None,
                &srv_dir_no_node,
                Arc::new(BootstrapProgress::new()),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("server.js-only bootstrap succeeds");
            assert_eq!(sjs_only, srv_dir_no_node.join("server.js"));
            assert_eq!(fs::read(&sjs_only).unwrap(), server_js);
            assert!(!srv_dir_no_node.join(node_exe_name()).exists());

            // 7. Streaming server bootstrap WITH node.exe download & extraction
            let prog_srv = Arc::new(BootstrapProgress::new());
            let node_url = format!("{base}/node.zip");
            let sjs_with_node = bootstrap_streaming_server_from_urls(
                &format!("{base}/server.js"),
                &server_js_sha,
                Some((&node_url, &node_sha)),
                &srv_dir,
                Arc::clone(&prog_srv),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("server.js + node.exe bootstrap succeeds");
            assert_eq!(sjs_with_node, srv_dir.join("server.js"));
            assert_eq!(fs::read(&sjs_with_node).unwrap(), server_js);
            assert_eq!(fs::read(srv_dir.join(node_exe_name())).unwrap(), valid_node);
            assert!(!srv_dir.join("server.js.part").exists());
            assert!(!pid_scoped_part_path(&sjs_with_node, std::process::id()).unwrap().exists());
            assert!(!srv_dir.join(format!("{}.part", node_exe_name())).exists());
            assert!(
                !pid_scoped_part_path(&srv_dir.join(node_exe_name()), std::process::id())
                    .unwrap()
                    .exists()
            );
            assert_eq!(prog_srv.percent_u8(), 100);

            // 8. FFmpeg .gz bootstrap: SHA-256 -> pure-Rust gunzip -> PE32+ x64 -> atomic write
            let prog_ff = Arc::new(BootstrapProgress::new());
            let ff_path = bootstrap_ffmpeg_from_url(
                &format!("{base}/ffmpeg.gz"),
                &ffmpeg_sha,
                &rt_dir,
                Arc::clone(&prog_ff),
                Arc::new(AtomicBool::new(false)),
            )
            .await
            .expect("ffmpeg.gz bootstrap succeeds");
            assert_eq!(ff_path, rt_dir.join(ffmpeg_exe_name()));
            assert_eq!(fs::read(&ff_path).unwrap(), valid_ffmpeg);
            assert!(!rt_dir.join(format!("{}.part", ffmpeg_exe_name())).exists());
            assert!(!pid_scoped_part_path(&ff_path, std::process::id()).unwrap().exists());
            assert_eq!(prog_ff.percent_u8(), 100);

            // 9. FFmpeg .gz with invalid PE32+ payload rejected cleanly
            let ff_bad_pe = bootstrap_ffmpeg_from_url(
                &format!("{base}/ffmpeg-bad-pe.gz"),
                &bad_ffmpeg_sha,
                &root.join("bad_ff_pe"),
                Arc::new(BootstrapProgress::new()),
                Arc::new(AtomicBool::new(false)),
            )
            .await;
            assert!(ff_bad_pe.is_err());
            assert!(!root.join("bad_ff_pe").join(ffmpeg_exe_name()).exists());

            // 10. Production probe_runtime_health runs cleanly without panicking
            let live_snap = probe_runtime_health(&[]);
            assert_eq!(live_snap.starter_addons_total, 8);

            srv.abort();
            let _ = fs::remove_dir_all(&root);
        });
    }

    #[test]
    fn pid_scoped_part_path_isolates_temp_writes_by_process_id() {
        let dir = std::env::temp_dir().join(format!(
            "aether-runtime-part-test-{}",
            uuid::Uuid::new_v4()
        ));
        let dest = dir.join("libmpv-2.dll");
        let p_a = pid_scoped_part_path(&dest, 1001).expect("pid 1001 part path");
        let p_b = pid_scoped_part_path(&dest, 2002).expect("pid 2002 part path");
        assert_eq!(p_a, dir.join("libmpv-2.dll.part.1001"));
        assert_eq!(p_b, dir.join("libmpv-2.dll.part.2002"));
        assert_ne!(p_a, p_b);

        // Atomic write creates final destination and leaves zero PID-scoped `.part.<pid>` behind
        let cancel = AtomicBool::new(false);
        write_bytes_atomic(&dest, b"payload-ok", &cancel).expect("atomic write");
        assert_eq!(fs::read(&dest).unwrap(), b"payload-ok");
        assert!(!pid_scoped_part_path(&dest, std::process::id()).unwrap().exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
