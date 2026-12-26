//! Stremio Streaming Server (`stremio-service`) HTTP bridge & stream URL resolver.
//!
//! Connects to `http://127.0.0.1:11470` (configurable) for health checks (`GET /settings`),
//! resolves torrent `infoHash` + `fileIdx` into playable `http://127.0.0.1:11470/{infoHash}/{fileIdx}`
//! URLs, extracts `infoHash` from `magnet:` URIs, fetches live torrent swarm stats, and
//! passes direct HTTP/HTTPS debrid URLs straight through to `libmpv`.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

pub const DEFAULT_STREAMING_SERVER_URL: &str = "http://127.0.0.1:11470";
pub const DEFAULT_STREAMING_SERVER_PORT: u16 = 11470;
const AUTO_START_POLL_INTERVAL_MS: u64 = 150;
const AUTO_START_TIMEOUT_SECS: u64 = 10;
const WARM_CREATE_TIMEOUT_MS: u64 = 1800;
const MAX_MERGED_TRACKERS: usize = 28;

/// Empirically live-verified public BitTorrent trackers (12 fast BEP-15 UDP + 2 reliable HTTP/S)
/// merged into every torrent stream so `server.js` never falls back to DHT-only peer discovery.
pub const VERIFIED_PUBLIC_TRACKERS: &[&str] = &[
    "udp://tracker.torrent.eu.org:451/announce",
    "udp://tracker.edkj.club:6969/announce",
    "udp://tracker.qu.ax:6969/announce",
    "udp://tracker.ixuexi.click:6969/announce",
    "udp://tracker.t-rb.org:6969/announce",
    "udp://open.stealth.si:80/announce",
    "udp://tracker-udp.gbitt.info:80/announce",
    "udp://tracker.opentrackr.org:1337/announce",
    "udp://exodus.desync.com:6969/announce",
    "udp://explodie.org:6969/announce",
    "udp://tracker.bittor.pw:1337/announce",
    "udp://tracker.corpscorp.online:80/announce",
    "https://tracker.tamersunion.org:443/announce",
    "http://tracker.gbitt.info:80/announce",
];

/// Discovered local Stremio Streaming Server executable & launch configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServerLaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub ffmpeg_bin: Option<PathBuf>,
    pub ffprobe_bin: Option<PathBuf>,
    pub app_path: Option<PathBuf>,
    pub label: String,
}

#[cfg(target_os = "windows")]
mod win_job {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    type Handle = *mut c_void;

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS: u32 = 9;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    pub(super) struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(lp_job_attributes: *mut c_void, lp_name: *const u16) -> Handle;
        fn SetInformationJobObject(
            h_job: Handle,
            job_object_information_class: u32,
            lp_job_object_information: *const c_void,
            cb_job_object_information_length: u32,
        ) -> i32;
        fn AssignProcessToJobObject(h_job: Handle, h_process: Handle) -> i32;
        fn CloseHandle(h_object: Handle) -> i32;
    }

    pub(super) struct KillOnCloseJob(Handle);

    // SAFETY: Win32 Job Object HANDLEs are process-wide kernel handles safe to transfer across threads.
    unsafe impl Send for KillOnCloseJob {}

    impl Drop for KillOnCloseJob {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    /// Binds `child` to a Windows Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so even
    /// an abrupt termination (`TerminateProcess` / crash) leaves zero orphan `stremio-runtime.exe`.
    pub(super) fn attach_kill_on_close(child: &Child) -> Option<KillOnCloseJob> {
        unsafe {
            let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info = JobObjectExtendedLimitInformation::default();
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set_ok = SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION_CLASS,
                (&info as *const JobObjectExtendedLimitInformation).cast::<c_void>(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            );
            if set_ok == 0 {
                CloseHandle(job);
                return None;
            }
            let assign_ok = AssignProcessToJobObject(job, child.as_raw_handle().cast::<c_void>());
            if assign_ok == 0 {
                CloseHandle(job);
                return None;
            }
            Some(KillOnCloseJob(job))
        }
    }
}

struct ManagedServerChild {
    child: Child,
    pid: u32,
    #[allow(dead_code)]
    label: String,
    #[cfg(target_os = "windows")]
    _job: Option<win_job::KillOnCloseJob>,
}

fn server_start_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Process-global mutex for serializing tests that start/stop the real `127.0.0.1:11470`
/// local streaming server so concurrent test cases never shut down each other's live runtime.
#[cfg(test)]
pub fn streaming_server_test_lock() -> &'static Mutex<()> {
    static TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    TEST_LOCK.get_or_init(|| Mutex::new(()))
}

fn managed_server_child() -> &'static Mutex<Option<ManagedServerChild>> {
    static CHILD: OnceLock<Mutex<Option<ManagedServerChild>>> = OnceLock::new();
    CHILD.get_or_init(|| Mutex::new(None))
}

/// Returns `true` when `base_url` points to a loopback address (`127.0.0.1`, `localhost`, `::1`).
pub fn is_localhost_url(base_url: &str) -> bool {
    let Ok(parsed) = Url::parse(base_url.trim()) else {
        return false;
    };
    matches!(
        parsed.host_str().map(|h| h.to_ascii_lowercase()).as_deref(),
        Some("127.0.0.1") | Some("localhost") | Some("::1") | Some("[::1]")
    )
}

/// Returns `true` when `base_url` points to localhost on the standard Stremio streaming port (`11470`).
pub fn is_local_default_streaming_server_url(base_url: &str) -> bool {
    let Ok(parsed) = Url::parse(base_url.trim()) else {
        return false;
    };
    if !is_localhost_url(base_url) {
        return false;
    }
    parsed.port_or_known_default() == Some(DEFAULT_STREAMING_SERVER_PORT)
}

/// Discovers a locally installed Stremio Streaming Server runtime (`stremio-runtime.exe` + `server.js`,
/// `stremio-service.exe`, or `node.exe` + `server.js`) in strict priority order.
pub fn discover_local_streaming_server() -> Option<LocalServerLaunchSpec> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(dirs::data_local_dir);
    let roaming_app_data = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(dirs::config_dir);
    let path_env = std::env::var_os("PATH");
    discover_local_streaming_server_in(
        local_app_data.as_deref(),
        roaming_app_data.as_deref(),
        path_env.as_deref(),
    )
}

fn discover_local_streaming_server_in(
    local_app_data: Option<&Path>,
    roaming_app_data: Option<&Path>,
    path_env: Option<&OsStr>,
) -> Option<LocalServerLaunchSpec> {
    let default_app_path = roaming_app_data.map(|p| p.join("stremio").join("stremio-server"));

    #[cfg(target_os = "windows")]
    let runtime_name = "stremio-runtime.exe";
    #[cfg(not(target_os = "windows"))]
    let runtime_name = "stremio-runtime";

    #[cfg(target_os = "windows")]
    let service_name = "stremio-service.exe";
    #[cfg(not(target_os = "windows"))]
    let service_name = "stremio-service";

    #[cfg(target_os = "windows")]
    let ffmpeg_name = "ffmpeg.exe";
    #[cfg(not(target_os = "windows"))]
    let ffmpeg_name = "ffmpeg";

    #[cfg(target_os = "windows")]
    let ffprobe_name = "ffprobe.exe";
    #[cfg(not(target_os = "windows"))]
    let ffprobe_name = "ffprobe";

    #[cfg(target_os = "windows")]
    let node_name = "node.exe";
    #[cfg(not(target_os = "windows"))]
    let node_name = "node";

    let build_runtime_spec = |dir: &Path, label: &str| -> Option<LocalServerLaunchSpec> {
        let runtime = dir.join(runtime_name);
        let server_js = dir.join("server.js");
        if runtime.is_file() && server_js.is_file() {
            let ffmpeg = dir.join(ffmpeg_name);
            let ffprobe = dir.join(ffprobe_name);
            return Some(LocalServerLaunchSpec {
                program: runtime,
                args: vec![server_js.to_string_lossy().into_owned()],
                working_dir: dir.to_path_buf(),
                ffmpeg_bin: ffmpeg.is_file().then_some(ffmpeg),
                ffprobe_bin: ffprobe.is_file().then_some(ffprobe),
                app_path: default_app_path.clone(),
                label: label.to_string(),
            });
        }
        None
    };

    let build_service_spec = |dir: &Path, label: &str| -> Option<LocalServerLaunchSpec> {
        let service = dir.join(service_name);
        if service.is_file() {
            let ffmpeg = dir.join(ffmpeg_name);
            let ffprobe = dir.join(ffprobe_name);
            return Some(LocalServerLaunchSpec {
                program: service,
                args: Vec::new(),
                working_dir: dir.to_path_buf(),
                ffmpeg_bin: ffmpeg.is_file().then_some(ffmpeg),
                ffprobe_bin: ffprobe.is_file().then_some(ffprobe),
                app_path: default_app_path.clone(),
                label: label.to_string(),
            });
        }
        None
    };

    let mut server_js_search_dirs: Vec<PathBuf> = Vec::new();

    if let Some(local) = local_app_data {
        let programs = local.join("Programs");

        // 1. %LOCALAPPDATA%\Programs\Stremio
        let stremio_dir = programs.join("Stremio");
        if let Some(spec) = build_runtime_spec(&stremio_dir, "Stremio Runtime") {
            return Some(spec);
        }
        server_js_search_dirs.push(stremio_dir);

        // 2. %LOCALAPPDATA%\Programs\LNV\Stremio-4
        let stremio4_dir = programs.join("LNV").join("Stremio-4");
        if let Some(spec) = build_runtime_spec(&stremio4_dir, "Stremio 4 Runtime") {
            return Some(spec);
        }
        server_js_search_dirs.push(stremio4_dir);

        // 3. %LOCALAPPDATA%\Programs\Stremio Service & %LOCALAPPDATA%\Programs\StremioService
        for service_dir_name in ["Stremio Service", "StremioService"] {
            let svc_dir = programs.join(service_dir_name);
            // Prefer headless stremio-runtime.exe + server.js over tray stremio-service.exe
            if let Some(spec) = build_runtime_spec(&svc_dir, "Stremio Service Runtime") {
                return Some(spec);
            }
            if let Some(spec) = build_service_spec(&svc_dir, "Stremio Service") {
                return Some(spec);
            }
            server_js_search_dirs.push(svc_dir);
        }

        // 4. %LOCALAPPDATA%\Programs\stremio-enhanced (root, resources, resources/app)
        let enhanced_root = programs.join("stremio-enhanced");
        for sub in [
            enhanced_root.clone(),
            enhanced_root.join("resources"),
            enhanced_root.join("resources").join("app"),
        ] {
            if let Some(spec) = build_runtime_spec(&sub, "Stremio Enhanced Runtime") {
                return Some(spec);
            }
            if let Some(spec) = build_service_spec(&sub, "Stremio Enhanced Service") {
                return Some(spec);
            }
            server_js_search_dirs.push(sub);
        }
    }

    if let Some(roaming) = roaming_app_data {
        server_js_search_dirs.push(roaming.join("stremio"));
        server_js_search_dirs.push(roaming.join("stremio").join("stremio-server"));
        server_js_search_dirs.push(roaming.join("aether-gpui").join("runtime").join("server"));
    }

    let managed_ffmpeg_fallback = roaming_app_data
        .map(|r| r.join("aether-gpui").join("runtime").join(ffmpeg_name))
        .filter(|p| p.is_file());

    // 5. Fallback: `node.exe` on PATH + any discovered `server.js`
    //    (Priority 5b automatically pairs PATH `node.exe` with managed
    //    `%APPDATA%\aether-gpui\runtime\server\server.js`.)
    if let Some(node_bin) = find_executable_in_path(node_name, path_env) {
        for dir in &server_js_search_dirs {
            let server_js = dir.join("server.js");
            if server_js.is_file() {
                let ffmpeg = dir.join(ffmpeg_name);
                let ffprobe = dir.join(ffprobe_name);
                let is_managed_dir = roaming_app_data
                    .map(|r| dir == &r.join("aether-gpui").join("runtime").join("server"))
                    .unwrap_or(false);
                let label = if is_managed_dir {
                    "AetherPlayer Managed Server (PATH Node.js)".to_string()
                } else {
                    "Node.js + Stremio server.js".to_string()
                };
                return Some(LocalServerLaunchSpec {
                    program: node_bin,
                    args: vec![server_js.to_string_lossy().into_owned()],
                    working_dir: dir.clone(),
                    ffmpeg_bin: ffmpeg
                        .is_file()
                        .then_some(ffmpeg)
                        .or_else(|| managed_ffmpeg_fallback.clone()),
                    ffprobe_bin: ffprobe.is_file().then_some(ffprobe),
                    app_path: default_app_path,
                    label,
                });
            }
        }
    }

    // 6. Managed standalone runtime (`%APPDATA%\aether-gpui\runtime\server`):
    //    `(node.exe | stremio-runtime.exe)` + `server.js`, attaching managed `ffmpeg.exe` if present.
    if let Some(roaming) = roaming_app_data {
        let managed_dir = roaming.join("aether-gpui").join("runtime").join("server");
        let server_js = managed_dir.join("server.js");
        if server_js.is_file() {
            let managed_node = managed_dir.join(node_name);
            let managed_runtime = managed_dir.join(runtime_name);
            let program = if managed_node.is_file() {
                Some(managed_node)
            } else if managed_runtime.is_file() {
                Some(managed_runtime)
            } else {
                None
            };
            if let Some(program) = program {
                let local_ffmpeg = managed_dir.join(ffmpeg_name);
                let local_ffprobe = managed_dir.join(ffprobe_name);
                return Some(LocalServerLaunchSpec {
                    program,
                    args: vec![server_js.to_string_lossy().into_owned()],
                    working_dir: managed_dir,
                    ffmpeg_bin: local_ffmpeg
                        .is_file()
                        .then_some(local_ffmpeg)
                        .or(managed_ffmpeg_fallback),
                    ffprobe_bin: local_ffprobe.is_file().then_some(local_ffprobe),
                    app_path: default_app_path,
                    label: "AetherPlayer Managed Server".to_string(),
                });
            }
        }
    }

    None
}

fn find_executable_in_path(binary_name: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let path_var = path_env?;
    for dir in std::env::split_paths(path_var) {
        let candidate = dir.join(binary_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn spawn_local_streaming_server(spec: &LocalServerLaunchSpec) -> Result<u32> {
    let mut slot = managed_server_child()
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    // Reuse an already-booting managed process instead of spawning a duplicate.
    if let Some(existing) = slot.as_mut() {
        match existing.child.try_wait() {
            Ok(None) => return Ok(existing.pid),
            _ => {
                *slot = None;
            }
        }
    }

    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("NO_CORS", "1")
        .env("CASTING_DISABLED", "1")
        .env("NO_HTTPS_SERVER", "1");

    if let Some(ref ffmpeg) = spec.ffmpeg_bin {
        cmd.env("FFMPEG_BIN", ffmpeg);
    }
    if let Some(ref ffprobe) = spec.ffprobe_bin {
        cmd.env("FFPROBE_BIN", ffprobe);
    }
    if let Some(ref app_path) = spec.app_path {
        let _ = std::fs::create_dir_all(app_path);
        cmd.env("APP_PATH", app_path);
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to launch {} ({})", spec.label, spec.program.display()))?;
    let pid = child.id();
    #[cfg(target_os = "windows")]
    let job = win_job::attach_kill_on_close(&child);
    *slot = Some(ManagedServerChild {
        child,
        pid,
        label: spec.label.clone(),
        #[cfg(target_os = "windows")]
        _job: job,
    });
    Ok(pid)
}

/// Returns the PID of the AetherPlayer-managed local streaming server process if still alive.
pub fn managed_streaming_server_pid() -> Option<u32> {
    let mut slot = managed_server_child()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let exited = match slot.as_mut() {
        Some(managed) => !matches!(managed.child.try_wait(), Ok(None)),
        None => return None,
    };
    if exited {
        *slot = None;
        None
    } else {
        slot.as_ref().map(|m| m.pid)
    }
}

/// Cleanly shuts down ONLY the local streaming server child process spawned by AetherPlayer.
/// Externally started Stremio / Stremio Service instances are never touched.
pub fn shutdown_managed_streaming_server() {
    let managed_opt = {
        let mut slot = managed_server_child()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.take()
    };
    if let Some(mut managed) = managed_opt {
        if matches!(managed.child.try_wait(), Ok(None)) {
            let _ = managed.child.kill();
            let _ = managed.child.wait();
        }
    }
}

/// Classification of a resolved playback stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StreamKind {
    /// Direct HTTP/HTTPS media stream (Debrid `[RD+]`, CDN, HLS, direct MP4/MKV).
    DirectHttp,
    /// Torrent stream routed via local Stremio Streaming Server (`127.0.0.1:11470`).
    TorrentServer,
    /// Local media file path or `file://` URI.
    LocalFile,
    /// External browser helper URL (e.g., Peario / YouTube web link — not directly playable in mpv).
    ExternalUrl,
}

/// Optional Stremio `behaviorHints` carried alongside a stream entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamBehaviorHints {
    #[serde(default)]
    pub filename: Option<String>,
    #[serde(default)]
    pub video_size: Option<u64>,
    #[serde(default)]
    pub binge_group: Option<String>,
    #[serde(default)]
    pub request_headers: BTreeMap<String, String>,
}

/// Raw Stremio stream descriptor to resolve into a playable `libmpv` URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamInput {
    pub url: Option<String>,
    pub info_hash: Option<String>,
    pub file_idx: Option<i32>,
    pub external_url: Option<String>,
    #[serde(default)]
    pub sources: Vec<String>,
    #[serde(default)]
    pub behavior_hints: StreamBehaviorHints,
}

impl StreamInput {
    pub fn direct_url(url: impl Into<String>) -> Self {
        Self {
            url: Some(url.into()),
            ..Default::default()
        }
    }

    pub fn torrent(info_hash: impl Into<String>, file_idx: Option<i32>) -> Self {
        Self {
            info_hash: Some(info_hash.into()),
            file_idx,
            ..Default::default()
        }
    }

    pub fn with_sources(mut self, sources: Vec<String>) -> Self {
        self.sources = sources;
        self
    }

    pub fn with_headers(mut self, headers: BTreeMap<String, String>) -> Self {
        self.behavior_hints.request_headers = headers;
        self
    }
}

#[cfg(has_api)]
impl From<&crate::api::stremio::RawAddonStream> for StreamInput {
    fn from(raw: &crate::api::stremio::RawAddonStream) -> Self {
        Self {
            url: raw.url.clone(),
            info_hash: raw.info_hash.clone(),
            file_idx: raw.file_idx.map(|i| i as i32),
            external_url: raw.external_url.clone(),
            sources: raw.sources.clone(),
            behavior_hints: StreamBehaviorHints {
                filename: raw.filename.clone(),
                video_size: raw.video_size,
                binge_group: raw.binge_group.clone(),
                request_headers: raw.request_headers.clone(),
            },
        }
    }
}

/// Playable output returned by [`StreamingBridge::resolve_stream`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedStream {
    pub url: String,
    pub kind: StreamKind,
    pub requires_server: bool,
    pub info_hash: Option<String>,
    pub file_idx: Option<i32>,
    pub filename: Option<String>,
    pub headers: BTreeMap<String, String>,
}

/// Health and configuration snapshot returned by `GET /settings`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerHealth {
    pub online: bool,
    pub base_url: String,
    pub server_version: Option<String>,
    pub advertised_base_url: Option<String>,
    pub cache_size_bytes: Option<u64>,
    pub transcode_profiles: Vec<String>,
    pub latency_ms: u64,
    pub error: Option<String>,
}

/// Live BitTorrent swarm stats returned by `GET /{infoHash}/{fileIdx}/stats.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TorrentStats {
    pub info_hash: String,
    pub file_idx: i32,
    pub stream_name: Option<String>,
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub peers_active: u32,
    pub peers_total: u32,
    pub downloaded_bytes: u64,
    pub stream_len_bytes: u64,
    pub progress: f64,
}

fn shared_blocking_bridge_client() -> reqwest::blocking::Client {
    static CLIENT: OnceLock<reqwest::blocking::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_millis(2000))
                .timeout(Duration::from_millis(4000))
                .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("failed to construct blocking reqwest client")
        })
        .clone()
}

fn shared_async_bridge_client() -> reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .connect_timeout(Duration::from_millis(2000))
                .timeout(Duration::from_millis(4000))
                .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("failed to construct async reqwest client")
        })
        .clone()
}

/// Bridge to the local Stremio Streaming Server (`http://127.0.0.1:11470`).
#[derive(Clone)]
pub struct StreamingBridge {
    base_url: String,
    async_client: reqwest::Client,
}

impl StreamingBridge {
    /// Creates a bridge targeting `STREMIO_STREAMING_SERVER` env var or `http://127.0.0.1:11470`.
    pub fn new() -> Self {
        let base = std::env::var("STREMIO_STREAMING_SERVER")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_STREAMING_SERVER_URL.to_string());
        Self::with_base_url(base)
    }

    /// Creates a bridge targeting an explicit streaming server base URL.
    pub fn with_base_url(base_url: impl Into<String>) -> Self {
        let normalized = base_url.into().trim().trim_end_matches('/').to_string();
        let base_url = if normalized.is_empty() {
            DEFAULT_STREAMING_SERVER_URL.to_string()
        } else {
            normalized
        };

        Self {
            base_url,
            async_client: shared_async_bridge_client(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Synchronous health check against `GET {base_url}/settings` (ideal on GPUI background executor).
    pub fn check_health(&self) -> ServerHealth {
        let url = format!("{}/settings", self.base_url);
        let started = Instant::now();
        match shared_blocking_bridge_client().get(&url).send() {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if !status.is_success() {
                    return ServerHealth {
                        online: false,
                        base_url: self.base_url.clone(),
                        server_version: None,
                        advertised_base_url: None,
                        cache_size_bytes: None,
                        transcode_profiles: Vec::new(),
                        latency_ms,
                        error: Some(format!("HTTP {status}")),
                    };
                }
                match resp.json::<Value>() {
                    Ok(json) => parse_settings_health(&self.base_url, latency_ms, &json),
                    Err(err) => ServerHealth {
                        online: false,
                        base_url: self.base_url.clone(),
                        server_version: None,
                        advertised_base_url: None,
                        cache_size_bytes: None,
                        transcode_profiles: Vec::new(),
                        latency_ms,
                        error: Some(format!("invalid /settings JSON: {err}")),
                    },
                }
            }
            Err(err) => ServerHealth {
                online: false,
                base_url: self.base_url.clone(),
                server_version: None,
                advertised_base_url: None,
                cache_size_bytes: None,
                transcode_profiles: Vec::new(),
                latency_ms: started.elapsed().as_millis() as u64,
                error: Some(err.to_string()),
            },
        }
    }

    /// Async health check against `GET {base_url}/settings` (for Tokio tasks).
    pub async fn check_health_async(&self) -> ServerHealth {
        let url = format!("{}/settings", self.base_url);
        let started = Instant::now();
        match self.async_client.get(&url).send().await {
            Ok(resp) => {
                let latency_ms = started.elapsed().as_millis() as u64;
                let status = resp.status();
                if !status.is_success() {
                    return ServerHealth {
                        online: false,
                        base_url: self.base_url.clone(),
                        server_version: None,
                        advertised_base_url: None,
                        cache_size_bytes: None,
                        transcode_profiles: Vec::new(),
                        latency_ms,
                        error: Some(format!("HTTP {status}")),
                    };
                }
                match resp.json::<Value>().await {
                    Ok(json) => parse_settings_health(&self.base_url, latency_ms, &json),
                    Err(err) => ServerHealth {
                        online: false,
                        base_url: self.base_url.clone(),
                        server_version: None,
                        advertised_base_url: None,
                        cache_size_bytes: None,
                        transcode_profiles: Vec::new(),
                        latency_ms,
                        error: Some(format!("invalid /settings JSON: {err}")),
                    },
                }
            }
            Err(err) => ServerHealth {
                online: false,
                base_url: self.base_url.clone(),
                server_version: None,
                advertised_base_url: None,
                cache_size_bytes: None,
                transcode_profiles: Vec::new(),
                latency_ms: started.elapsed().as_millis() as u64,
                error: Some(err.to_string()),
            },
        }
    }

    /// Ensures the Stremio Streaming Server is reachable, silently auto-starting a local
    /// `stremio-runtime.exe server.js` instance (with `CREATE_NO_WINDOW`, single-flight locked)
    /// when targeting `127.0.0.1:11470` / `localhost:11470` and polling until `/settings` returns HTTP 200.
    pub async fn ensure_server_running_async(&self) -> Result<ServerHealth> {
        // Fast path: already online (~1-5ms)
        let initial = self.check_health_async().await;
        if initial.online {
            return Ok(initial);
        }

        // Single-flight lock so concurrent startup + Play clicks never spawn duplicate runtimes.
        let _guard = server_start_lock().lock().await;

        let recheck = self.check_health_async().await;
        if recheck.online {
            return Ok(recheck);
        }

        if !is_local_default_streaming_server_url(&self.base_url) {
            bail!(
                "Akış sunucusu ({}) erişilemiyor ({}).",
                self.base_url,
                recheck
                    .error
                    .unwrap_or_else(|| "bağlantı reddedildi".to_string())
            );
        }

        let Some(spec) = discover_local_streaming_server() else {
            bail!(
                "Yerel Stremio akış sunucusu (stremio-runtime.exe / server.js) bulunamadı. Torrent oynatmak için Stremio veya Stremio Service kurulu olmalıdır."
            );
        };

        let is_service_wrapper = spec
            .program
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_ascii_lowercase().contains("stremio-service"))
            .unwrap_or(false);

        spawn_local_streaming_server(&spec)?;

        let deadline = Instant::now() + Duration::from_secs(AUTO_START_TIMEOUT_SECS);
        let started = Instant::now();
        loop {
            let health = self.check_health_async().await;
            if health.online {
                return Ok(health);
            }

            // Fail fast if a direct runtime child died early (skip for tray wrapper executables).
            if !is_service_wrapper
                && started.elapsed() > Duration::from_millis(800)
                && managed_streaming_server_pid().is_none()
            {
                let final_probe = self.check_health_async().await;
                if final_probe.online {
                    return Ok(final_probe);
                }
                bail!(
                    "Yerel Stremio akış sunucusu ({}) beklenmedik şekilde sonlandı.",
                    spec.label
                );
            }

            if Instant::now() >= deadline {
                bail!(
                    "Yerel Stremio akış sunucusu ({}) {} saniye içinde başlatılamadı.",
                    self.base_url,
                    AUTO_START_TIMEOUT_SECS
                );
            }

            tokio::time::sleep(Duration::from_millis(AUTO_START_POLL_INTERVAL_MS)).await;
        }
    }

    /// Best-effort pre-registration of a torrent's trackers & DHT via
    /// `POST {base_url}/{infoHash}/create` before `libmpv` opens `GET /{infoHash}/{fileIdx}`.
    ///
    /// Always merges [`VERIFIED_PUBLIC_TRACKERS`] + `dht:{infoHash}` into both `torrent.announce`
    /// and `peerSearch.sources` (`min: 60`, `max: 200`) so `/create` never overwrites `server.js`
    /// `defaultTrackers` with empty/DHT-only sources.
    pub async fn warm_register_torrent_async(&self, info_hash: &str, sources: &[String]) -> bool {
        let Ok(normalized) = normalize_info_hash(info_hash) else {
            return false;
        };
        let payload = build_warm_create_payload(&normalized, sources);

        let url = format!("{}/{}/create", self.base_url, normalized);
        match self
            .async_client
            .post(&url)
            .timeout(Duration::from_millis(WARM_CREATE_TIMEOUT_MS))
            .json(&payload)
            .send()
            .await
        {
            Ok(resp) => resp.status().is_success(),
            Err(_) => false,
        }
    }

    /// Best-effort torrent teardown via `GET {base_url}/{infoHash}/remove` (5s timeout)
    /// so cancelled, deleted, or completed offline downloads immediately release BitTorrent
    /// swarm sockets and server cache without failing callers if the server is offline.
    pub async fn remove_torrent_async(&self, info_hash: &str) {
        let Ok(normalized) = normalize_info_hash(info_hash) else {
            return;
        };
        let url = format!("{}/{}/remove", self.base_url, normalized);
        let _ = self
            .async_client
            .get(&url)
            .timeout(Duration::from_secs(5))
            .send()
            .await;
    }

    /// Resolves a torrent `infoHash` + optional `fileIdx` into a playable
    /// `http://127.0.0.1:11470/{infoHash}/{fileIdx}?tr=tracker%3A...&tr=dht%3A{hash}` URL.
    ///
    /// Keeps the `tracker:` prefix on every `?tr=` entry and appends `dht:{infoHash}` because
    /// Stremio `server.js` `PeerSearch` matches `^tracker:` and drops bare URLs as `void 0`.
    pub fn resolve_torrent_url(
        &self,
        info_hash: &str,
        file_idx: Option<i32>,
        sources: &[String],
    ) -> Result<String> {
        let normalized_hash = normalize_info_hash(info_hash)?;
        let idx = file_idx.unwrap_or(-1);
        let mut url = format!("{}/{}/{}", self.base_url, normalized_hash, idx);

        let trackers = merge_tracker_urls(Some(sources));
        let mut peer_sources: Vec<String> = trackers
            .iter()
            .map(|tr| format!("tracker:{tr}"))
            .collect();
        peer_sources.push(format!("dht:{normalized_hash}"));

        let query = peer_sources
            .iter()
            .map(|src| format!("tr={}", urlencoding::encode(src)))
            .collect::<Vec<_>>()
            .join("&");
        url.push('?');
        url.push_str(&query);

        Ok(url)
    }

    /// Resolves ANY Stremio stream descriptor (direct HTTP/HTTPS Debrid URL, `magnet:` URI,
    /// torrent `infoHash` + `fileIdx`, local file path, or external helper link) into a
    /// [`ResolvedStream`] ready for `MpvController`.
    pub fn resolve_stream(&self, input: &StreamInput) -> Result<ResolvedStream> {
        // 1. Direct URL (HTTP/HTTPS, magnet, or local file)
        if let Some(raw_url) = input.url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let lower = raw_url.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                Url::parse(raw_url).map_err(|e| anyhow!("invalid HTTP stream URL: {e}"))?;
                return Ok(ResolvedStream {
                    url: raw_url.to_string(),
                    kind: StreamKind::DirectHttp,
                    requires_server: false,
                    info_hash: input.info_hash.clone(),
                    file_idx: input.file_idx,
                    filename: input.behavior_hints.filename.clone(),
                    headers: input.behavior_hints.request_headers.clone(),
                });
            }

            if lower.starts_with("magnet:?") {
                let (hash, magnet_trackers) = resolve_magnet_info_hash(raw_url)?;
                let mut all_sources = input.sources.clone();
                all_sources.extend(magnet_trackers);
                let playable = self.resolve_torrent_url(&hash, input.file_idx, &all_sources)?;
                return Ok(ResolvedStream {
                    url: playable,
                    kind: StreamKind::TorrentServer,
                    requires_server: true,
                    info_hash: Some(hash),
                    file_idx: Some(input.file_idx.unwrap_or(-1)),
                    filename: input.behavior_hints.filename.clone(),
                    headers: BTreeMap::new(),
                });
            }

            if lower.starts_with("file://") || looks_like_local_path(raw_url) {
                return Ok(ResolvedStream {
                    url: raw_url.to_string(),
                    kind: StreamKind::LocalFile,
                    requires_server: false,
                    info_hash: None,
                    file_idx: None,
                    filename: input.behavior_hints.filename.clone(),
                    headers: BTreeMap::new(),
                });
            }
        }

        // 2. Torrent infoHash + fileIdx -> Stremio Streaming Server
        if let Some(hash) = input
            .info_hash
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let normalized = normalize_info_hash(hash)?;
            let playable =
                self.resolve_torrent_url(&normalized, input.file_idx, &input.sources)?;
            return Ok(ResolvedStream {
                url: playable,
                kind: StreamKind::TorrentServer,
                requires_server: true,
                info_hash: Some(normalized),
                file_idx: Some(input.file_idx.unwrap_or(-1)),
                filename: input.behavior_hints.filename.clone(),
                headers: BTreeMap::new(),
            });
        }

        // 3. External helper link (Peario / browser page)
        if let Some(ext) = input
            .external_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Ok(ResolvedStream {
                url: ext.to_string(),
                kind: StreamKind::ExternalUrl,
                requires_server: false,
                info_hash: None,
                file_idx: None,
                filename: input.behavior_hints.filename.clone(),
                headers: BTreeMap::new(),
            });
        }

        bail!("stream entry has neither a playable url, infoHash, nor externalUrl")
    }

    /// Resolves a stream AND verifies that `stremio-service` is reachable when torrent playback
    /// is required. Direct HTTP/HTTPS Debrid streams bypass the server check completely.
    pub fn resolve_and_verify(&self, input: &StreamInput) -> Result<ResolvedStream> {
        let resolved = self.resolve_stream(input)?;
        if resolved.kind == StreamKind::ExternalUrl {
            bail!(
                "harici web bağlantısı doğrudan oynatılamaz: {}",
                resolved.url
            );
        }
        if resolved.requires_server {
            let health = self.check_health();
            if !health.online {
                bail!(
                    "Stremio Streaming Server ({}) erişilemiyor ({}). Torrent oynatmak için yerel akış sunucusunun çalışması gerekir.",
                    self.base_url,
                    health.error.unwrap_or_else(|| "bağlantı reddedildi".to_string())
                );
            }
        }
        Ok(resolved)
    }

    /// Convenience wrapper resolving a [`crate::api::stremio::RawAddonStream`] directly.
    #[cfg(has_api)]
    pub fn resolve_addon_stream(
        &self,
        stream: &crate::api::stremio::RawAddonStream,
    ) -> Result<ResolvedStream> {
        self.resolve_stream(&StreamInput::from(stream))
    }

    /// Convenience wrapper resolving + checking streaming server availability for a
    /// [`crate::api::stremio::RawAddonStream`].
    #[cfg(has_api)]
    pub fn resolve_and_verify_addon_stream(
        &self,
        stream: &crate::api::stremio::RawAddonStream,
    ) -> Result<ResolvedStream> {
        self.resolve_and_verify(&StreamInput::from(stream))
    }

    /// Fetches live BitTorrent swarm stats (`GET /{infoHash}/{fileIdx}/stats.json`).
    pub fn fetch_torrent_stats(&self, info_hash: &str, file_idx: i32) -> Result<TorrentStats> {
        let normalized = normalize_info_hash(info_hash)?;
        let url = format!("{}/{}/{}/stats.json", self.base_url, normalized, file_idx);
        let resp = shared_blocking_bridge_client().get(&url).send()?;
        if !resp.status().is_success() {
            bail!("stats.json returned HTTP {}", resp.status());
        }
        let json: Value = resp.json()?;
        Ok(parse_torrent_stats(&normalized, file_idx, &json))
    }

    /// Async variant of [`Self::fetch_torrent_stats`].
    pub async fn fetch_torrent_stats_async(
        &self,
        info_hash: &str,
        file_idx: i32,
    ) -> Result<TorrentStats> {
        let normalized = normalize_info_hash(info_hash)?;
        let url = format!("{}/{}/{}/stats.json", self.base_url, normalized, file_idx);
        let resp = self.async_client.get(&url).send().await?;
        if !resp.status().is_success() {
            bail!("stats.json returned HTTP {}", resp.status());
        }
        let json: Value = resp.json().await?;
        Ok(parse_torrent_stats(&normalized, file_idx, &json))
    }
}

impl Default for StreamingBridge {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Parsing & Normalization Helpers
// ============================================================================

fn normalize_tracker_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let stripped = if trimmed
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("tracker:"))
    {
        trimmed.get(8..).map(str::trim).unwrap_or("")
    } else {
        trimmed
    };
    if stripped.is_empty() {
        return None;
    }
    let lower = stripped.to_ascii_lowercase();
    if lower.starts_with("udp://")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("wss://")
    {
        Some(stripped.to_string())
    } else {
        None
    }
}

/// Merges normalized stream tracker URLs with [`VERIFIED_PUBLIC_TRACKERS`],
/// deduplicated case-insensitively and capped at 28 trackers.
pub fn merge_tracker_urls(sources: Option<&[String]>) -> Vec<String> {
    let mut stream_trackers: Vec<String> = Vec::new();
    if let Some(srcs) = sources {
        for src in srcs {
            if let Some(tr) = normalize_tracker_url(src) {
                if !stream_trackers
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&tr))
                {
                    stream_trackers.push(tr);
                }
            }
        }
    }

    let mut out: Vec<String> = Vec::with_capacity(MAX_MERGED_TRACKERS);
    let reserved_for_verified = VERIFIED_PUBLIC_TRACKERS.len().min(MAX_MERGED_TRACKERS);
    let primary_stream_budget = MAX_MERGED_TRACKERS.saturating_sub(reserved_for_verified);

    // 1. Add up to `primary_stream_budget` stream-provided trackers first
    let mut overflow_stream: Vec<String> = Vec::new();
    for tr in stream_trackers {
        if out.len() < primary_stream_budget {
            out.push(tr);
        } else {
            overflow_stream.push(tr);
        }
    }

    // 2. Always guarantee all empirically live-verified public trackers are present
    for &verified in VERIFIED_PUBLIC_TRACKERS {
        if out.len() >= MAX_MERGED_TRACKERS {
            break;
        }
        if !out
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(verified))
        {
            out.push(verified.to_string());
        }
    }

    // 3. Backfill any remaining slots (up to 28) with overflow stream trackers
    for tr in overflow_stream {
        if out.len() >= MAX_MERGED_TRACKERS {
            break;
        }
        if !out.iter().any(|existing| existing.eq_ignore_ascii_case(&tr)) {
            out.push(tr);
        }
    }

    out
}

fn build_warm_create_payload(normalized_hash: &str, sources: &[String]) -> Value {
    let trackers = merge_tracker_urls(Some(sources));
    let mut peer_sources: Vec<String> = trackers
        .iter()
        .map(|t| format!("tracker:{t}"))
        .collect();
    let default_dht = format!("dht:{normalized_hash}");
    if !peer_sources
        .iter()
        .any(|s| s.eq_ignore_ascii_case(&default_dht))
    {
        peer_sources.push(default_dht);
    }

    json!({
        "torrent": {
            "infoHash": normalized_hash,
            "announce": trackers,
        },
        "peerSearch": {
            "min": 60,
            "max": 200,
            "sources": peer_sources,
        }
    })
}

fn normalize_info_hash(raw: &str) -> Result<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    let is_sha1_hex = trimmed.len() == 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit());
    let is_base32 = trimmed.len() == 32
        && trimmed
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'));

    if !is_sha1_hex && !is_base32 {
        bail!("invalid torrent infoHash '{raw}' (expected 40-char hex or 32-char base32)");
    }
    Ok(trimmed)
}

/// Extracts `(info_hash, trackers)` from a `magnet:?xt=urn:btih:...` URI.
pub fn resolve_magnet_info_hash(magnet: &str) -> Result<(String, Vec<String>)> {
    let parsed = Url::parse(magnet).map_err(|e| anyhow!("invalid magnet URI: {e}"))?;
    let mut hash: Option<String> = None;
    let mut trackers = Vec::new();

    for (key, value) in parsed.query_pairs() {
        if key.eq_ignore_ascii_case("xt") {
            let lower = value.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("urn:btih:") {
                hash = Some(normalize_info_hash(rest)?);
            }
        } else if key.eq_ignore_ascii_case("tr") && !value.trim().is_empty() {
            trackers.push(value.trim().to_string());
        }
    }

    let hash = hash.ok_or_else(|| anyhow!("magnet URI missing xt=urn:btih:<hash>"))?;
    Ok((hash, trackers))
}

fn looks_like_local_path(s: &str) -> bool {
    let bytes = s.as_bytes();
    // Windows drive letter path (e.g. C:\... or C:/...) or UNC path \\server\...
    (bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || s.starts_with(r"\\")
        || s.starts_with('/')
}

fn parse_settings_health(base_url: &str, latency_ms: u64, json: &Value) -> ServerHealth {
    let values = json.get("values");
    let server_version = values
        .and_then(|v| v.get("serverVersion"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let cache_size_bytes = values
        .and_then(|v| v.get("cacheSize"))
        .and_then(Value::as_u64);
    let transcode_profiles = values
        .and_then(|v| v.get("allTranscodeProfiles"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let advertised_base_url = json
        .get("baseUrl")
        .and_then(Value::as_str)
        .map(str::to_string);

    ServerHealth {
        online: true,
        base_url: base_url.to_string(),
        server_version,
        advertised_base_url,
        cache_size_bytes,
        transcode_profiles,
        latency_ms,
        error: None,
    }
}

fn parse_torrent_stats(info_hash: &str, file_idx: i32, json: &Value) -> TorrentStats {
    let stream_name = json
        .get("streamName")
        .or_else(|| json.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let download_speed_bps = json
        .get("downloadSpeed")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let upload_speed_bps = json.get("uploadSpeed").and_then(Value::as_u64).unwrap_or(0);
    let peers_active = json.get("unchoked").and_then(Value::as_u64).unwrap_or(0) as u32;
    let peers_total = json.get("peers").and_then(Value::as_u64).unwrap_or(0) as u32;
    let downloaded_bytes = json.get("downloaded").and_then(Value::as_u64).unwrap_or(0);
    let stream_len_bytes = json.get("streamLen").and_then(Value::as_u64).unwrap_or(0);
    let progress = json
        .get("streamProgress")
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            if stream_len_bytes > 0 {
                (downloaded_bytes as f64 / stream_len_bytes as f64).clamp(0.0, 1.0)
            } else {
                0.0
            }
        });

    TorrentStats {
        info_hash: info_hash.to_string(),
        file_idx,
        stream_name,
        download_speed_bps,
        upload_speed_bps,
        peers_active,
        peers_total,
        downloaded_bytes,
        stream_len_bytes,
        progress,
    }
}

// ============================================================================
// Unit & Integration Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_HASH: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn resolves_torrent_infohash_and_file_idx() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470/");
        let resolved = bridge
            .resolve_stream(&StreamInput::torrent(SAMPLE_HASH.to_uppercase(), Some(3)))
            .expect("should resolve torrent stream");

        assert_eq!(resolved.kind, StreamKind::TorrentServer);
        assert!(resolved.requires_server);
        assert!(
            resolved
                .url
                .starts_with(&format!("http://127.0.0.1:11470/{SAMPLE_HASH}/3?tr=")),
            "expected torrent URL with tracker query params, got {}",
            resolved.url
        );
        assert!(resolved.url.contains("tr=tracker%3A"));
        assert!(resolved.url.contains(&format!("tr=dht%3A{SAMPLE_HASH}")));
        assert_eq!(resolved.info_hash.as_deref(), Some(SAMPLE_HASH));
        assert_eq!(resolved.file_idx, Some(3));
    }

    #[test]
    fn resolves_torrent_without_file_idx_to_auto_minus_one() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let resolved = bridge
            .resolve_stream(&StreamInput::torrent(SAMPLE_HASH, None))
            .expect("should resolve torrent stream with auto idx");

        assert!(
            resolved
                .url
                .starts_with(&format!("http://127.0.0.1:11470/{SAMPLE_HASH}/-1?tr=")),
            "expected auto idx torrent URL with trackers, got {}",
            resolved.url
        );
        assert!(resolved.url.contains("tr=tracker%3A"));
        assert!(resolved.url.contains(&format!("tr=dht%3A{SAMPLE_HASH}")));
    }

    #[test]
    fn resolves_torrent_with_tracker_sources() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let input = StreamInput::torrent(SAMPLE_HASH, Some(0)).with_sources(vec![
            "tracker:udp://tracker.opentrackr.org:1337/announce".to_string(),
            "tracker:udp://custom.example.org:6969/announce".to_string(),
            "dht:ignored_entry".to_string(),
        ]);
        let resolved = bridge.resolve_stream(&input).expect("resolve with trackers");
        assert!(resolved
            .url
            .starts_with(&format!("http://127.0.0.1:11470/{SAMPLE_HASH}/0?tr=")));
        assert!(resolved
            .url
            .contains("tr=tracker%3Audp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce"));
        assert!(resolved
            .url
            .contains("tr=tracker%3Audp%3A%2F%2Fcustom.example.org%3A6969%2Fannounce"));
        assert!(resolved
            .url
            .contains("tr=tracker%3Audp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce"));
        assert!(resolved.url.contains(&format!("tr=dht%3A{SAMPLE_HASH}")));
        assert!(!resolved.url.contains("ignored_entry"));
    }

    #[test]
    fn verified_public_trackers_merge_dedups_caps_and_excludes_dead_hosts() {
        assert_eq!(VERIFIED_PUBLIC_TRACKERS.len(), 14);
        for dead in [
            "tiny-vps",
            "moeking",
            "openbittorrent",
            "opentracker.io",
            "arenabg",
        ] {
            assert!(
                VERIFIED_PUBLIC_TRACKERS.iter().all(|t| !t.contains(dead)),
                "VERIFIED_PUBLIC_TRACKERS must never include dead tracker '{dead}'"
            );
        }

        // Empty sources -> all 14 verified trackers
        let empty_merged = merge_tracker_urls(None);
        assert_eq!(empty_merged.len(), 14);
        assert_eq!(empty_merged[0], "udp://tracker.torrent.eu.org:451/announce");

        // Duplicates across stream + verified trackers are collapsed, capped at 28
        let mut many_sources: Vec<String> = (0..40)
            .map(|i| format!("tracker:udp://extra{i}.tracker.example:6969/announce"))
            .collect();
        many_sources.push("UDP://TRACKER.TORRENT.EU.ORG:451/announce".to_string());
        many_sources.push("dht:abc".to_string());
        let merged = merge_tracker_urls(Some(&many_sources));
        assert_eq!(merged.len(), 28);
        // Every verified tracker must be guaranteed present despite 40 stream trackers
        for &v in VERIFIED_PUBLIC_TRACKERS {
            assert!(
                merged.iter().any(|t| t.eq_ignore_ascii_case(v)),
                "expected verified tracker {v} in merged list"
            );
        }

        // /create warm payload carries merged announce + peerSearch { min: 60, max: 200, sources }
        let payload = build_warm_create_payload(SAMPLE_HASH, &[]);
        let announce = payload["torrent"]["announce"].as_array().unwrap();
        assert_eq!(announce.len(), 14);
        assert_eq!(payload["peerSearch"]["min"].as_u64(), Some(60));
        assert_eq!(payload["peerSearch"]["max"].as_u64(), Some(200));
        let ps_sources = payload["peerSearch"]["sources"].as_array().unwrap();
        assert_eq!(ps_sources.len(), 15);
        assert!(ps_sources
            .iter()
            .take(14)
            .all(|v| v.as_str().unwrap().starts_with("tracker:")));
        assert_eq!(
            ps_sources.last().and_then(Value::as_str),
            Some(format!("dht:{SAMPLE_HASH}").as_str())
        );
    }

    #[test]
    fn resolves_direct_https_debrid_stream_without_server_requirement() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let mut headers = BTreeMap::new();
        headers.insert("User-Agent".to_string(), "AetherTest/1.0".to_string());

        let input = StreamInput::direct_url(
            "https://torrentio.strem.fun/resolve/realdebrid/TOKEN/Tulsa.King.S04E08.2160p.mkv",
        )
        .with_headers(headers.clone());

        let resolved = bridge
            .resolve_stream(&input)
            .expect("direct HTTPS debrid URL must resolve");
        assert_eq!(resolved.kind, StreamKind::DirectHttp);
        assert!(!resolved.requires_server);
        assert_eq!(resolved.headers, headers);
    }

    #[test]
    fn resolves_magnet_uri_to_streaming_server() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let magnet = format!(
            "magnet:?xt=urn:btih:{SAMPLE_HASH}&dn=Tulsa.King&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337"
        );
        let resolved = bridge
            .resolve_stream(&StreamInput::direct_url(magnet))
            .expect("magnet URI should resolve");
        assert_eq!(resolved.kind, StreamKind::TorrentServer);
        assert!(resolved.requires_server);
        assert!(resolved
            .url
            .starts_with(&format!("http://127.0.0.1:11470/{SAMPLE_HASH}/-1?tr=")));
    }

    #[test]
    fn isolates_external_helper_urls() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let input = StreamInput {
            external_url: Some("https://peario.xyz/watch/tt16358384".to_string()),
            ..Default::default()
        };
        let resolved = bridge.resolve_stream(&input).expect("external url");
        assert_eq!(resolved.kind, StreamKind::ExternalUrl);
        assert!(bridge.resolve_and_verify(&input).is_err());
    }

    #[test]
    fn rejects_invalid_info_hash() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let res = bridge.resolve_stream(&StreamInput::torrent("not-a-valid-hash", Some(0)));
        assert!(res.is_err());
    }

    #[test]
    fn parses_stremio_settings_health_payload() {
        let sample = serde_json::json!({
            "values": {
                "serverVersion": "4.21.0",
                "cacheSize": 10737418240u64,
                "allTranscodeProfiles": ["amf", "nvenc"]
            },
            "baseUrl": "http://192.168.1.21:11470"
        });
        let health = parse_settings_health("http://127.0.0.1:11470", 12, &sample);
        assert!(health.online);
        assert_eq!(health.server_version.as_deref(), Some("4.21.0"));
        assert_eq!(health.cache_size_bytes, Some(10_737_418_240));
        assert_eq!(health.transcode_profiles, vec!["amf", "nvenc"]);
        assert_eq!(health.latency_ms, 12);
    }

    #[test]
    fn health_check_reports_clean_struct_even_if_unreachable() {
        // Guaranteed closed high port -> must return online=false without panicking
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:1");
        let health = bridge.check_health();
        assert!(!health.online);
        assert!(health.error.is_some());
    }

    #[test]
    fn resolves_local_windows_path_and_base32_infohash() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");

        let local = bridge
            .resolve_stream(&StreamInput::direct_url(r"C:\Media\Movie.mkv"))
            .expect("local Windows path");
        assert_eq!(local.kind, StreamKind::LocalFile);
        assert!(!local.requires_server);

        let base32_hash = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
        let resolved = bridge
            .resolve_stream(&StreamInput::torrent(base32_hash, Some(2)))
            .expect("32-char base32 hash");
        assert_eq!(resolved.kind, StreamKind::TorrentServer);
        let lower_hash = base32_hash.to_ascii_lowercase();
        assert!(
            resolved
                .url
                .starts_with(&format!("http://127.0.0.1:11470/{lower_hash}/2?tr=")),
            "expected base32 torrent URL with tracker params, got {}",
            resolved.url
        );
        assert!(resolved.url.contains(&format!("tr=dht%3A{lower_hash}")));
    }

    #[test]
    fn probes_default_local_streaming_server_cleanly() {
        let _test_guard = streaming_server_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let bridge = StreamingBridge::new();
        let health = bridge.check_health();
        if health.online {
            assert!(
                health.server_version.is_some(),
                "live stremio-service /settings should report serverVersion"
            );
            println!(
                "Live Stremio Streaming Server detected: v{} ({} ms)",
                health.server_version.as_deref().unwrap_or("?"),
                health.latency_ms
            );
        } else {
            assert!(health.error.is_some());
        }
    }

    #[cfg(has_api)]
    #[test]
    fn converts_and_resolves_raw_addon_stream() {
        let bridge = StreamingBridge::with_base_url("http://127.0.0.1:11470");
        let raw = crate::api::stremio::RawAddonStream {
            addon_id: "torrentio".into(),
            addon_name: "Torrentio".into(),
            name: "Torrentio 4K".into(),
            title: "Tulsa.King.S04E08.2160p.WEB-DL.Vyndros".into(),
            description: String::new(),
            url: None,
            external_url: None,
            info_hash: Some(SAMPLE_HASH.into()),
            file_idx: Some(1),
            sources: vec![],
            filename: Some("Tulsa.King.S04E08.2160p.mkv".into()),
            binge_group: None,
            video_size: Some(1_780_000_000),
            request_headers: BTreeMap::new(),
            is_external_hint: false,
        };
        let resolved = bridge
            .resolve_addon_stream(&raw)
            .expect("RawAddonStream should resolve cleanly");
        assert_eq!(resolved.kind, StreamKind::TorrentServer);
        assert!(
            resolved
                .url
                .starts_with(&format!("http://127.0.0.1:11470/{SAMPLE_HASH}/1?tr=")),
            "expected RawAddonStream torrent URL with tracker params, got {}",
            resolved.url
        );
        assert!(resolved.url.contains("tr=tracker%3A"));
        assert!(resolved.url.contains(&format!("tr=dht%3A{SAMPLE_HASH}")));
        assert_eq!(
            resolved.filename.as_deref(),
            Some("Tulsa.King.S04E08.2160p.mkv")
        );
    }

    #[test]
    fn discovers_local_streaming_server_in_priority_order() {
        let unique = format!(
            "aether-server-discover-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let local = root.join("local");
        let roaming = root.join("roaming");
        let path_bin = root.join("path_bin");
        let _ = std::fs::create_dir_all(&path_bin);

        #[cfg(target_os = "windows")]
        let (rt_name, svc_name, node_name, ff_name, fp_name) = (
            "stremio-runtime.exe",
            "stremio-service.exe",
            "node.exe",
            "ffmpeg.exe",
            "ffprobe.exe",
        );
        #[cfg(not(target_os = "windows"))]
        let (rt_name, svc_name, node_name, ff_name, fp_name) = (
            "stremio-runtime",
            "stremio-service",
            "node",
            "ffmpeg",
            "ffprobe",
        );

        // Empty directories -> None
        assert!(discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_bin.as_os_str()),
        )
        .is_none());

        // Priority 5: node on PATH + server.js in stremio-enhanced
        let enhanced = local.join("Programs").join("stremio-enhanced");
        std::fs::create_dir_all(&enhanced).unwrap();
        std::fs::write(enhanced.join("server.js"), b"// stub").unwrap();
        std::fs::write(path_bin.join(node_name), b"stub").unwrap();
        let p5 = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_bin.as_os_str()),
        )
        .expect("node fallback should discover server.js");
        assert_eq!(p5.program, path_bin.join(node_name));
        assert_eq!(p5.args, vec![enhanced.join("server.js").to_string_lossy().into_owned()]);

        // Priority 3: StremioService with stremio-service.exe beats node fallback
        let svc_dir = local.join("Programs").join("StremioService");
        std::fs::create_dir_all(&svc_dir).unwrap();
        std::fs::write(svc_dir.join(svc_name), b"stub").unwrap();
        let p3 = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_bin.as_os_str()),
        )
        .expect("StremioService should take priority over node fallback");
        assert_eq!(p3.program, svc_dir.join(svc_name));

        // Priority 2: LNV\Stremio-4 runtime beats StremioService
        let s4_dir = local.join("Programs").join("LNV").join("Stremio-4");
        std::fs::create_dir_all(&s4_dir).unwrap();
        std::fs::write(s4_dir.join(rt_name), b"stub").unwrap();
        std::fs::write(s4_dir.join("server.js"), b"// stub").unwrap();
        let p2 = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_bin.as_os_str()),
        )
        .expect("Stremio-4 should take priority over StremioService");
        assert_eq!(p2.program, s4_dir.join(rt_name));

        // Priority 1: Programs\Stremio runtime + ffmpeg/ffprobe wins over everything
        let s5_dir = local.join("Programs").join("Stremio");
        std::fs::create_dir_all(&s5_dir).unwrap();
        std::fs::write(s5_dir.join(rt_name), b"stub").unwrap();
        std::fs::write(s5_dir.join("server.js"), b"// stub").unwrap();
        std::fs::write(s5_dir.join(ff_name), b"stub").unwrap();
        std::fs::write(s5_dir.join(fp_name), b"stub").unwrap();
        let p1 = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_bin.as_os_str()),
        )
        .expect("Programs\\Stremio should have top priority");
        assert_eq!(p1.program, s5_dir.join(rt_name));
        assert_eq!(p1.ffmpeg_bin, Some(s5_dir.join(ff_name)));
        assert_eq!(p1.ffprobe_bin, Some(s5_dir.join(fp_name)));
        assert_eq!(p1.app_path, Some(roaming.join("stremio").join("stremio-server")));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn localhost_url_classification_handles_ports_and_remote_hosts() {
        assert!(is_localhost_url("http://127.0.0.1:11470"));
        assert!(is_localhost_url("http://localhost:11470"));
        assert!(is_localhost_url("http://[::1]:11470"));
        assert!(!is_localhost_url("http://192.168.1.21:11470"));

        assert!(is_local_default_streaming_server_url("http://127.0.0.1:11470"));
        assert!(is_local_default_streaming_server_url("http://localhost:11470"));
        assert!(!is_local_default_streaming_server_url("http://127.0.0.1:1"));
        assert!(!is_local_default_streaming_server_url("http://192.168.1.21:11470"));
    }

    #[test]
    fn ensure_server_running_async_fast_path_and_unreachable_non_default_port() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        // 1. Mock local HTTP server returning /settings -> fast path succeeds immediately without spawning
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let _ = stream.read(&mut buf);
                let body = r#"{"values":{"serverVersion":"4.24.0-mock","cacheSize":1024}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let mock_bridge = StreamingBridge::with_base_url(format!("http://{addr}"));
        let health = rt
            .block_on(mock_bridge.ensure_server_running_async())
            .expect("online mock server should succeed on fast path");
        assert!(health.online);
        assert_eq!(health.server_version.as_deref(), Some("4.24.0-mock"));
        let _ = handle.join();

        // 2. Unreachable non-11470 port -> fails cleanly without attempting to spawn on 11470
        let closed_bridge = StreamingBridge::with_base_url("http://127.0.0.1:1");
        let err = rt
            .block_on(closed_bridge.ensure_server_running_async())
            .expect_err("unreachable non-default port must return error");
        assert!(err.to_string().contains("127.0.0.1:1"));
    }

    #[test]
    fn ensure_server_running_async_auto_starts_local_runtime_when_installed() {
        let _test_guard = streaming_server_test_lock()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(spec) = discover_local_streaming_server() else {
            return;
        };
        assert!(spec.program.is_file());

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .unwrap();

        let bridge = StreamingBridge::with_base_url(DEFAULT_STREAMING_SERVER_URL);
        let was_already_online = bridge.check_health().online;

        // Concurrent calls exercise the single-flight lock and must both succeed cleanly.
        let (h1, h2) = rt.block_on(async {
            let b1 = bridge.clone();
            let b2 = bridge.clone();
            tokio::join!(
                b1.ensure_server_running_async(),
                b2.ensure_server_running_async()
            )
        });
        let health1 = h1.expect("first ensure_server_running_async must succeed");
        let health2 = h2.expect("concurrent ensure_server_running_async must succeed");
        assert!(health1.online);
        assert!(health2.online);
        assert!(health1.server_version.is_some());

        // Only stop the server if THIS test spawned it (never kill an external Stremio Service).
        if !was_already_online {
            assert!(managed_streaming_server_pid().is_some());
            #[cfg(all(target_os = "windows", target_pointer_width = "64"))]
            assert_eq!(
                std::mem::size_of::<win_job::JobObjectExtendedLimitInformation>(),
                144
            );
            shutdown_managed_streaming_server();
            assert!(managed_streaming_server_pid().is_none());
        }
    }

    #[test]
    fn normalize_tracker_url_handles_non_ascii_utf8_without_panicking() {
        // Multi-byte UTF-8 where byte index 8 splits a 2-byte Turkish char ('ş' at bytes 7..9)
        assert_eq!(normalize_tracker_url("ağaçları://example.com"), None);
        assert_eq!(normalize_tracker_url("🎬🔥📺tracker:udp://t.example:80"), None);
        assert_eq!(normalize_tracker_url("şğü"), None);
        assert_eq!(
            normalize_tracker_url("  TRACKER:udp://tracker.opentrackr.org:1337/announce  "),
            Some("udp://tracker.opentrackr.org:1337/announce".to_string())
        );
        assert_eq!(
            normalize_tracker_url("https://tracker.example/announce"),
            Some("https://tracker.example/announce".to_string())
        );
    }

    #[test]
    fn discovers_managed_standalone_server_priority_5b_and_6_with_managed_ffmpeg() {
        let root = std::env::temp_dir().join(format!(
            "aether-server-managed-discover-{}",
            uuid::Uuid::new_v4()
        ));
        let local = root.join("local");
        let roaming = root.join("roaming");
        let empty_path = root.join("empty_path");
        let path_with_node = root.join("path_with_node");
        std::fs::create_dir_all(&empty_path).unwrap();
        std::fs::create_dir_all(&path_with_node).unwrap();

        #[cfg(target_os = "windows")]
        let (rt_name, node_name, ff_name) = ("stremio-runtime.exe", "node.exe", "ffmpeg.exe");
        #[cfg(not(target_os = "windows"))]
        let (rt_name, node_name, ff_name) = ("stremio-runtime", "node", "ffmpeg");

        let managed_rt = roaming.join("aether-gpui").join("runtime");
        let managed_srv = managed_rt.join("server");
        std::fs::create_dir_all(&managed_srv).unwrap();
        std::fs::write(managed_srv.join("server.js"), b"// managed server").unwrap();
        std::fs::write(managed_rt.join(ff_name), b"stub-ffmpeg").unwrap();

        // No node on PATH and no managed runtime binary yet -> None
        assert!(discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(empty_path.as_os_str()),
        )
        .is_none());

        // Priority 5b: PATH node.exe + managed server.js (+ managed ffmpeg.exe attached)
        std::fs::write(path_with_node.join(node_name), b"stub-path-node").unwrap();
        let p5b = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_with_node.as_os_str()),
        )
        .expect("priority 5b must pair PATH node with managed server.js");
        assert_eq!(p5b.program, path_with_node.join(node_name));
        assert_eq!(
            p5b.args,
            vec![managed_srv.join("server.js").to_string_lossy().into_owned()]
        );
        assert_eq!(p5b.working_dir, managed_srv);
        assert_eq!(p5b.ffmpeg_bin, Some(managed_rt.join(ff_name)));

        // Priority 6 (stremio-runtime.exe fallback when PATH has no node)
        std::fs::write(managed_srv.join(rt_name), b"stub-managed-rt").unwrap();
        let p6_rt = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(empty_path.as_os_str()),
        )
        .expect("priority 6 must find managed stremio-runtime + server.js");
        assert_eq!(p6_rt.program, managed_srv.join(rt_name));
        assert_eq!(p6_rt.ffmpeg_bin, Some(managed_rt.join(ff_name)));

        // Priority 6 prefers managed node.exe over managed stremio-runtime.exe
        std::fs::write(managed_srv.join(node_name), b"stub-managed-node").unwrap();
        let p6_node = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(empty_path.as_os_str()),
        )
        .expect("priority 6 must prefer managed node.exe");
        assert_eq!(p6_node.program, managed_srv.join(node_name));
        assert_eq!(p6_node.ffmpeg_bin, Some(managed_rt.join(ff_name)));

        // Existing Stremio install (Priority 1) strictly beats managed server (0 MB download reuse)
        let s5_dir = local.join("Programs").join("Stremio");
        std::fs::create_dir_all(&s5_dir).unwrap();
        std::fs::write(s5_dir.join(rt_name), b"stub-stremio").unwrap();
        std::fs::write(s5_dir.join("server.js"), b"// stremio server").unwrap();
        let p1 = discover_local_streaming_server_in(
            Some(&local),
            Some(&roaming),
            Some(path_with_node.as_os_str()),
        )
        .expect("existing Stremio must win priority 1");
        assert_eq!(p1.program, s5_dir.join(rt_name));

        // Verify hardened spawn env flags exist in server.rs
        let src = include_str!("server.rs");
        assert!(src.contains("CASTING_DISABLED"));
        assert!(src.contains("NO_HTTPS_SERVER"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_torrent_async_sends_normalized_remove_get_and_ignores_errors() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex as StdMutex};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let captured = Arc::new(StdMutex::new(String::new()));
        let captured_srv = Arc::clone(&captured);

        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                if let Ok(n) = stream.read(&mut buf) {
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    *captured_srv.lock().unwrap() = req;
                }
                let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK";
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let bridge = StreamingBridge::with_base_url(format!("http://{addr}"));
        rt.block_on(bridge.remove_torrent_async(&SAMPLE_HASH.to_uppercase()));
        let _ = srv.join();

        let req_line = captured.lock().unwrap().clone();
        assert!(
            req_line.starts_with(&format!("GET /{SAMPLE_HASH}/remove ")),
            "expected GET /{SAMPLE_HASH}/remove, got: {req_line}"
        );

        // Invalid hash & unreachable endpoint must return silently without panicking
        let closed = StreamingBridge::with_base_url("http://127.0.0.1:1");
        rt.block_on(async {
            closed.remove_torrent_async("not-a-valid-hash").await;
            closed.remove_torrent_async(SAMPLE_HASH).await;
        });
    }
}
