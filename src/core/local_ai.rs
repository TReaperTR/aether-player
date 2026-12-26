//! Managed Built-In Local AI Engine (`llama.cpp` Vulkan + Hugging Face GGUF) for AetherPlayer.
//!
//! Provides **100% free, zero-API-key, zero-terminal, out-of-the-box** local AI subtitle
//! translation on Windows (AMD / NVIDIA / Intel Vulkan GPU with automatic CPU fallback):
//! - Stores binaries & models under `%APPDATA%\aether-gpui\ai-runtime\{bin,models}`
//! - 1-click streaming installer with pure-Rust ZIP extraction (only `llama-server.exe` + `*.dll`)
//! - On-demand invisible process manager (`CREATE_NO_WINDOW` + Win32 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`)
//! - Automatic 5-minute idle shutdown so 0 MB VRAM is occupied while browsing.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};

use crate::core::config::{app_data_dir, LocalAiModelPreset};

pub const LLAMA_CPP_VULKAN_ZIP_URL: &str =
    "https://github.com/ggml-org/llama.cpp/releases/download/b13718/llama-b13718-bin-win-vulkan-x64.zip";
pub const BUILTIN_LOCAL_AI_PORT: u16 = 11435;
pub const BUILTIN_LOCAL_AI_ENDPOINT: &str = "http://127.0.0.1:11435";

/// Minimum file size (100 MB) to consider a `.gguf` model file genuinely downloaded & valid.
pub const MIN_VALID_GGUF_BYTES: u64 = 100 * 1024 * 1024;
/// Auto-shutdown timeout after last AI translation activity (5 minutes).
pub const IDLE_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(200);
const HEALTH_POLL_TIMEOUT: Duration = Duration::from_secs(25);
const IDLE_REAPER_CHECK_INTERVAL: Duration = Duration::from_secs(30);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(250);
const MAX_ZIP_ENTRY_BYTES: usize = 256 * 1024 * 1024;

// ============================================================================
// RUNTIME PATHS
// ============================================================================

/// Returns `%APPDATA%\aether-gpui\ai-runtime`.
pub fn ai_runtime_root() -> PathBuf {
    app_data_dir().join("ai-runtime")
}

/// Returns `%APPDATA%\aether-gpui\ai-runtime\bin` (houses `llama-server.exe` + Vulkan DLLs).
pub fn ai_bin_dir() -> PathBuf {
    ai_runtime_root().join("bin")
}

/// Returns `%APPDATA%\aether-gpui\ai-runtime\models` (houses `.gguf` quantized weights).
pub fn ai_models_dir() -> PathBuf {
    ai_runtime_root().join("models")
}

pub fn llama_server_exe_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "llama-server.exe"
    } else {
        "llama-server"
    }
}

/// Returns `%APPDATA%\aether-gpui\ai-runtime\bin\llama-server.exe` (or `llama-server` on Unix).
pub fn llama_server_binary_path() -> PathBuf {
    ai_bin_dir().join(llama_server_exe_name())
}

/// Returns the expected `.gguf` file path for `preset` inside `ai_models_dir()`.
pub fn preset_model_path(preset: LocalAiModelPreset) -> PathBuf {
    ai_models_dir().join(preset.filename())
}

// ============================================================================
// STATUS INSPECTOR (SYNCHRONOUS, <1ms)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAiInstallStatus {
    pub runtime_installed: bool,
    pub model_installed: bool,
    pub installed_presets: Vec<LocalAiModelPreset>,
    pub active_preset: LocalAiModelPreset,
    pub active_model_path: Option<PathBuf>,
    pub server_running: bool,
    pub endpoint: String,
}

impl LocalAiInstallStatus {
    /// Returns `true` when both `llama-server` runtime AND at least one valid GGUF model exist.
    pub fn ready(&self) -> bool {
        self.runtime_installed && self.model_installed && self.active_model_path.is_some()
    }
}

/// Inspects on-disk built-in local AI installation status synchronously in `<1ms` (zero network I/O).
///
/// Checks `llama-server.exe` in `ai_bin_dir()` and checks `preferred` (or any installed `.gguf`
/// > 100 MB in `ai_models_dir()`) so users who already installed a model are immediately `ready()`.
pub fn inspect_local_ai_status(preferred: LocalAiModelPreset) -> LocalAiInstallStatus {
    inspect_local_ai_status_in(
        &ai_bin_dir(),
        &ai_models_dir(),
        preferred,
        MIN_VALID_GGUF_BYTES,
        is_builtin_local_ai_running(),
    )
}

pub(crate) fn inspect_local_ai_status_in(
    bin_dir: &Path,
    models_dir: &Path,
    preferred: LocalAiModelPreset,
    min_model_bytes: u64,
    server_running: bool,
) -> LocalAiInstallStatus {
    let runtime_installed = bin_dir.join(llama_server_exe_name()).is_file();

    let mut installed_presets = Vec::new();
    for &preset in LocalAiModelPreset::ALL {
        let candidate = models_dir.join(preset.filename());
        if is_valid_model_file(&candidate, min_model_bytes) {
            installed_presets.push(preset);
        }
    }

    let (active_preset, active_model_path) = if installed_presets.contains(&preferred) {
        (preferred, Some(models_dir.join(preferred.filename())))
    } else if let Some(&first_preset) = installed_presets.first() {
        (first_preset, Some(models_dir.join(first_preset.filename())))
    } else {
        // Accept any manually placed valid `.gguf` > 100 MB in `ai-runtime/models/`
        let custom_gguf = find_any_valid_gguf(models_dir, min_model_bytes);
        (preferred, custom_gguf)
    };

    LocalAiInstallStatus {
        runtime_installed,
        model_installed: active_model_path.is_some(),
        installed_presets,
        active_preset,
        active_model_path,
        server_running,
        endpoint: BUILTIN_LOCAL_AI_ENDPOINT.to_string(),
    }
}

fn is_valid_model_file(path: &Path, min_bytes: u64) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() >= min_bytes)
        .unwrap_or(false)
}

fn find_any_valid_gguf(models_dir: &Path, min_bytes: u64) -> Option<PathBuf> {
    let entries = fs::read_dir(models_dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.eq_ignore_ascii_case("gguf"))
                .unwrap_or(false)
                && is_valid_model_file(p, min_bytes)
        })
        .collect();
    matches.sort();
    matches.into_iter().next()
}

// ============================================================================
// WINDOWS KILL-ON-CLOSE JOB OBJECT (ZERO ORPHAN PROCESSES)
// ============================================================================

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

    // SAFETY: Win32 Job Object HANDLEs are process-wide kernel handles safe to send across threads.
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

    /// Binds `child` to a Windows Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` so closing
    /// or crashing AetherPlayer terminates `llama-server.exe` immediately with zero orphans.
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

// ============================================================================
// MANAGED ON-DEMAND LLAMA-SERVER PROCESS MANAGER
// ============================================================================

struct ManagedLlamaProcess {
    active_model_path: PathBuf,
    child: Child,
    last_used: Instant,
    #[cfg(target_os = "windows")]
    _job: Option<win_job::KillOnCloseJob>,
}

fn managed_llama_process() -> &'static Mutex<Option<ManagedLlamaProcess>> {
    static PROCESS: OnceLock<Mutex<Option<ManagedLlamaProcess>>> = OnceLock::new();
    PROCESS.get_or_init(|| Mutex::new(None))
}

fn llama_start_lock() -> &'static tokio::sync::Mutex<()> {
    static START_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    START_LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

fn local_health_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .connect_timeout(Duration::from_millis(800))
            .timeout(Duration::from_millis(1500))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

fn local_ai_download_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .tcp_nodelay(true)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::limited(10))
            .user_agent(concat!("AetherPlayer/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Computes optimal CPU thread count for `llama-server`: `(num_cpus / 2).clamp(2, 8)`.
pub fn recommended_llama_threads() -> usize {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    (cpus / 2).clamp(2, 8)
}

/// Builds the canonical CLI arguments for `llama-server.exe`.
pub fn build_llama_server_args(
    model_path: &Path,
    port: u16,
    gpu_layers: u32,
    threads: usize,
) -> Vec<String> {
    vec![
        "--model".to_string(),
        model_path.to_string_lossy().into_owned(),
        "--host".to_string(),
        "127.0.0.1".to_string(),
        "--port".to_string(),
        port.to_string(),
        "--ctx-size".to_string(),
        "4096".to_string(),
        "--n-gpu-layers".to_string(),
        gpu_layers.to_string(),
        "--parallel".to_string(),
        "2".to_string(),
        "--threads".to_string(),
        threads.to_string(),
        "--log-disable".to_string(),
    ]
}

/// Returns `true` when the managed `llama-server` child process is currently alive.
pub fn is_builtin_local_ai_running() -> bool {
    let mut slot = managed_llama_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let Some(proc) = slot.as_mut() else {
        return false;
    };
    match proc.child.try_wait() {
        Ok(None) => true,
        _ => {
            *slot = None;
            false
        }
    }
}

/// Refreshes the activity timestamp so the 5-minute idle reaper keeps `llama-server` alive
/// while subtitle translation is actively running.
pub fn touch_local_ai_activity() {
    let mut slot = managed_llama_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(proc) = slot.as_mut() {
        proc.last_used = Instant::now();
    }
}

/// Stops and reaps the managed `llama-server` process cleanly, releasing all GPU VRAM & RAM.
pub fn stop_builtin_local_ai() {
    let taken = {
        let mut slot = managed_llama_process()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        slot.take()
    };
    if let Some(mut proc) = taken {
        let _ = proc.child.kill();
        let _ = proc.child.wait();
    }
}

fn spawn_managed_llama_server(
    bin_path: &Path,
    bin_dir: &Path,
    model_path: &Path,
    gpu_layers: u32,
) -> Result<()> {
    let threads = recommended_llama_threads();
    let args = build_llama_server_args(model_path, BUILTIN_LOCAL_AI_PORT, gpu_layers, threads);

    let mut cmd = Command::new(bin_path);
    cmd.args(&args)
        .current_dir(bin_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("llama-server başlatılamadı: {}", bin_path.display()))?;

    #[cfg(target_os = "windows")]
    let job = win_job::attach_kill_on_close(&child);

    let mut slot = managed_llama_process()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    *slot = Some(ManagedLlamaProcess {
        active_model_path: model_path.to_path_buf(),
        child,
        last_used: Instant::now(),
        #[cfg(target_os = "windows")]
        _job: job,
    });
    Ok(())
}

async fn probe_llama_health(health_url: &str) -> bool {
    let Ok(resp) = local_health_client().get(health_url).send().await else {
        return false;
    };
    if !resp.status().is_success() {
        return false;
    }
    let body = resp.text().await.unwrap_or_default();
    if body.trim().is_empty() {
        return true;
    }
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&body) {
        if let Some(st) = val.get("status").and_then(|v| v.as_str()) {
            return st.eq_ignore_ascii_case("ok");
        }
    }
    !body.to_ascii_lowercase().contains("loading")
}

enum HealthWaitOutcome {
    Ready,
    ExitedEarly(Option<i32>),
    TimedOut,
}

async fn wait_for_managed_llama_healthy(health_url: &str, timeout: Duration) -> HealthWaitOutcome {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        // Detect immediate crash (e.g., incompatible Vulkan driver) without waiting 25s.
        let exited = {
            let mut slot = managed_llama_process()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(proc) = slot.as_mut() {
                match proc.child.try_wait() {
                    Ok(Some(status)) => {
                        let code = status.code();
                        *slot = None;
                        Some(code)
                    }
                    Ok(None) => None,
                    Err(_) => {
                        *slot = None;
                        Some(None)
                    }
                }
            } else {
                Some(None)
            }
        };

        if let Some(code) = exited {
            return HealthWaitOutcome::ExitedEarly(code);
        }

        if probe_llama_health(health_url).await {
            return HealthWaitOutcome::Ready;
        }

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(HEALTH_POLL_INTERVAL)).await;
    }

    HealthWaitOutcome::TimedOut
}

fn ensure_idle_reaper_started() {
    static REAPER_STARTED: AtomicBool = AtomicBool::new(false);
    if REAPER_STARTED
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }

    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            loop {
                tokio::time::sleep(IDLE_REAPER_CHECK_INTERVAL).await;
                let should_stop = {
                    let mut slot = managed_llama_process()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if let Some(proc) = slot.as_mut() {
                        match proc.child.try_wait() {
                            Ok(Some(_)) | Err(_) => {
                                *slot = None;
                                false
                            }
                            Ok(None) => proc.last_used.elapsed() >= IDLE_SHUTDOWN_TIMEOUT,
                        }
                    } else {
                        false
                    }
                };
                if should_stop {
                    log::info!(
                        "Built-in local AI idle for {}s — shutting down llama-server to free VRAM",
                        IDLE_SHUTDOWN_TIMEOUT.as_secs()
                    );
                    stop_builtin_local_ai();
                }
            }
        });
    } else {
        REAPER_STARTED.store(false, Ordering::SeqCst);
    }
}

/// Ensures the managed built-in `llama-server` is running for `preferred` (or any installed model),
/// returning its OpenAI-compatible base URL (`"http://127.0.0.1:11435/v1"`).
///
/// - Launches invisibly with `CREATE_NO_WINDOW` and a Windows Kill-On-Close Job Object.
/// - Automatically retries once with `--n-gpu-layers 0` (CPU fallback) if Vulkan GPU init exits early.
/// - Starts a background idle reaper that cleanly stops `llama-server` after 5 minutes of inactivity.
pub async fn ensure_builtin_local_ai_running(preferred: LocalAiModelPreset) -> Result<String> {
    let status = inspect_local_ai_status(preferred);
    if !status.runtime_installed {
        bail!("Ücretsiz Yerel AI motoru (llama-server) kurulu değil.");
    }
    let model_path = status
        .active_model_path
        .ok_or_else(|| anyhow!("Ücretsiz Yerel AI için kurulu GGUF model dosyası bulunamadı."))?;

    let _guard = llama_start_lock().lock().await;
    let health_url = format!("{BUILTIN_LOCAL_AI_ENDPOINT}/health");
    let v1_endpoint = format!("{BUILTIN_LOCAL_AI_ENDPOINT}/v1");

    // Fast path: reuse already-running managed instance if using the exact same model and healthy.
    let same_model_alive = {
        let mut slot = managed_llama_process()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(proc) = slot.as_mut() {
            match proc.child.try_wait() {
                Ok(None) if proc.active_model_path == model_path => true,
                Ok(None) => false,
                _ => {
                    *slot = None;
                    false
                }
            }
        } else {
            false
        }
    };

    if same_model_alive && probe_llama_health(&health_url).await {
        touch_local_ai_activity();
        ensure_idle_reaper_started();
        return Ok(v1_endpoint);
    }

    // Stop any previous/unhealthy/different-model instance before launching fresh.
    stop_builtin_local_ai();
    tokio::time::sleep(Duration::from_millis(120)).await;

    let bin_dir = ai_bin_dir();
    let bin_path = llama_server_binary_path();

    // Attempt 1: Vulkan GPU acceleration (`--n-gpu-layers 99`)
    spawn_managed_llama_server(&bin_path, &bin_dir, &model_path, 99)?;
    match wait_for_managed_llama_healthy(&health_url, HEALTH_POLL_TIMEOUT).await {
        HealthWaitOutcome::Ready => {
            touch_local_ai_activity();
            ensure_idle_reaper_started();
            return Ok(v1_endpoint);
        }
        HealthWaitOutcome::ExitedEarly(code) => {
            log::warn!(
                "Built-in llama-server Vulkan GPU init exited early (code {:?}); retrying with CPU fallback (--n-gpu-layers 0)",
                code
            );
            stop_builtin_local_ai();
            tokio::time::sleep(Duration::from_millis(150)).await;

            // Attempt 2: Pure CPU fallback (`--n-gpu-layers 0`)
            spawn_managed_llama_server(&bin_path, &bin_dir, &model_path, 0)?;
            match wait_for_managed_llama_healthy(&health_url, HEALTH_POLL_TIMEOUT).await {
                HealthWaitOutcome::Ready => {
                    touch_local_ai_activity();
                    ensure_idle_reaper_started();
                    return Ok(v1_endpoint);
                }
                HealthWaitOutcome::ExitedEarly(cpu_code) => {
                    stop_builtin_local_ai();
                    bail!(
                        "Yerel AI sunucusu GPU ve CPU modlarında başlatılamadı (çıkış kodu: {:?}).",
                        cpu_code
                    );
                }
                HealthWaitOutcome::TimedOut => {
                    stop_builtin_local_ai();
                    bail!("Yerel AI sunucusu (CPU modu) 25 saniye içinde hazır olmadı.");
                }
            }
        }
        HealthWaitOutcome::TimedOut => {
            stop_builtin_local_ai();
            bail!("Yerel AI sunucusu 25 saniye içinde hazır olmadı.");
        }
    }
}

// ============================================================================
// 1-CLICK ZERO-TERMINAL IN-APP INSTALLER
// ============================================================================

#[derive(Debug, Clone)]
pub struct LocalAiDownloadProgress {
    pub stage: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    /// Sustained transfer speed in MB/s.
    pub speed_mbps: f64,
    /// Completion percentage in `0.0..=100.0`.
    pub pct: f32,
}

/// 1-click zero-terminal installer for AetherPlayer's built-in free local AI:
/// 1. Downloads & extracts ONLY `llama-server.exe` + `*.dll` from `LLAMA_CPP_VULKAN_ZIP_URL`
///    into `%APPDATA%\aether-gpui\ai-runtime\bin` if missing.
/// 2. Streams the selected Hugging Face GGUF model into `<model>.gguf.part` with cooperative
///    cancellation and throttled progress callbacks (~4/sec), then atomically renames to `.gguf`.
pub async fn install_builtin_local_ai(
    preset: LocalAiModelPreset,
    cancel: Arc<AtomicBool>,
    on_progress: impl Fn(LocalAiDownloadProgress) + Send + Sync + 'static,
) -> Result<PathBuf> {
    install_builtin_local_ai_in(
        preset,
        LLAMA_CPP_VULKAN_ZIP_URL,
        preset.download_url(),
        &ai_runtime_root(),
        &ai_bin_dir(),
        &ai_models_dir(),
        MIN_VALID_GGUF_BYTES,
        cancel,
        Arc::new(on_progress),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn install_builtin_local_ai_in(
    preset: LocalAiModelPreset,
    runtime_zip_url: &str,
    model_url: &str,
    runtime_root: &Path,
    bin_dir: &Path,
    models_dir: &Path,
    min_model_bytes: u64,
    cancel: Arc<AtomicBool>,
    on_progress: Arc<dyn Fn(LocalAiDownloadProgress) + Send + Sync>,
) -> Result<PathBuf> {
    if cancel.load(Ordering::Relaxed) {
        bail!("Yerel AI kurulumu iptal edildi.");
    }

    fs::create_dir_all(bin_dir)
        .with_context(|| format!("AI motor dizini oluşturulamadı: {}", bin_dir.display()))?;
    fs::create_dir_all(models_dir)
        .with_context(|| format!("AI model dizini oluşturulamadı: {}", models_dir.display()))?;

    let bin_path = bin_dir.join(llama_server_exe_name());
    if !bin_path.is_file() {
        let zip_part_path = runtime_root.join("llama-runtime.zip.part");
        stream_download_file(
            runtime_zip_url,
            &zip_part_path,
            "AI Motoru indiriliyor (llama.cpp Vulkan)...",
            30 * 1024 * 1024,
            &cancel,
            on_progress.as_ref(),
        )
        .await?;

        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&zip_part_path);
            bail!("Yerel AI kurulumu iptal edildi.");
        }

        on_progress(LocalAiDownloadProgress {
            stage: "AI Motoru çıkartılıyor (llama-server.exe)...".to_string(),
            downloaded_bytes: 0,
            total_bytes: 0,
            speed_mbps: 0.0,
            pct: 100.0,
        });

        let zip_path_clone = zip_part_path.clone();
        let bin_dir_clone = bin_dir.to_path_buf();
        let extract_res = tokio::task::spawn_blocking(move || {
            let zip_bytes = fs::read(&zip_path_clone)
                .with_context(|| format!("ZIP okunamadı: {}", zip_path_clone.display()))?;
            extract_llama_runtime_zip_bytes(&zip_bytes, &bin_dir_clone)
        })
        .await
        .context("ZIP çıkarma görevi başarısız")?;

        let _ = fs::remove_file(&zip_part_path);
        extract_res?;

        if !bin_path.is_file() {
            bail!(
                "AI motoru kurulumu sonrası {} bulunamadı.",
                llama_server_exe_name()
            );
        }
    }

    if cancel.load(Ordering::Relaxed) {
        bail!("Yerel AI kurulumu iptal edildi.");
    }

    let final_model_path = models_dir.join(preset.filename());
    if !is_valid_model_file(&final_model_path, min_model_bytes) {
        let part_model_path = models_dir.join(format!("{}.part", preset.filename()));
        let stage = format!("{} indiriliyor...", preset.short_label_tr());
        let approx_total = preset.approx_size_mb().saturating_mul(1024 * 1024);

        stream_download_file(
            model_url,
            &part_model_path,
            &stage,
            approx_total,
            &cancel,
            on_progress.as_ref(),
        )
        .await?;

        if cancel.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&part_model_path);
            bail!("Yerel AI kurulumu iptal edildi.");
        }

        // Validate downloaded size & GGUF magic header (`GGUF`) before atomic rename.
        let downloaded_len = fs::metadata(&part_model_path)
            .map(|m| m.len())
            .unwrap_or(0);
        if downloaded_len < min_model_bytes {
            let _ = fs::remove_file(&part_model_path);
            bail!(
                "İndirilen model dosyası eksik görünüyor ({} bayt).",
                downloaded_len
            );
        }

        let mut magic = [0u8; 4];
        {
            use std::io::Read;
            let mut f = File::open(&part_model_path)
                .with_context(|| format!("Model doğrulanamadı: {}", part_model_path.display()))?;
            f.read_exact(&mut magic)
                .context("Model GGUF başlığı okunamadı")?;
        }
        if &magic != b"GGUF" {
            let _ = fs::remove_file(&part_model_path);
            bail!("İndirilen dosya geçerli bir GGUF modeli değil.");
        }

        if final_model_path.exists() {
            let _ = fs::remove_file(&final_model_path);
        }
        fs::rename(&part_model_path, &final_model_path).with_context(|| {
            format!(
                "Model dosyası taşınamadı: {} -> {}",
                part_model_path.display(),
                final_model_path.display()
            )
        })?;
    }

    on_progress(LocalAiDownloadProgress {
        stage: format!("{} hazır!", preset.short_label_tr()),
        downloaded_bytes: fs::metadata(&final_model_path).map(|m| m.len()).unwrap_or(0),
        total_bytes: fs::metadata(&final_model_path).map(|m| m.len()).unwrap_or(0),
        speed_mbps: 0.0,
        pct: 100.0,
    });

    Ok(final_model_path)
}

async fn stream_download_file(
    url: &str,
    dest_part: &Path,
    stage: &str,
    fallback_total_bytes: u64,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(LocalAiDownloadProgress) + Send + Sync),
) -> Result<u64> {
    if cancel.load(Ordering::Relaxed) {
        bail!("İndirme iptal edildi.");
    }

    if let Some(parent) = dest_part.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut resp = local_ai_download_client()
        .get(url)
        .send()
        .await
        .with_context(|| format!("İndirme bağlantısı başarısız: {url}"))?;

    let status = resp.status();
    if !status.is_success() {
        bail!("İndirme sunucusu HTTP {} döndürdü ({url})", status.as_u16());
    }

    let total_bytes = resp.content_length().unwrap_or(fallback_total_bytes);
    let file = File::create(dest_part)
        .with_context(|| format!("Geçici indirme dosyası oluşturulamadı: {}", dest_part.display()))?;
    let mut writer = BufWriter::with_capacity(256 * 1024, file);

    let started = Instant::now();
    let mut last_emit = Instant::now() - PROGRESS_EMIT_INTERVAL;
    let mut downloaded_bytes: u64 = 0;

    on_progress(LocalAiDownloadProgress {
        stage: stage.to_string(),
        downloaded_bytes: 0,
        total_bytes,
        speed_mbps: 0.0,
        pct: 0.0,
    });

    while let Some(chunk) = resp
        .chunk()
        .await
        .with_context(|| format!("İndirme akışı kesildi: {url}"))?
    {
        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            let _ = fs::remove_file(dest_part);
            bail!("İndirme iptal edildi.");
        }

        writer
            .write_all(&chunk)
            .with_context(|| format!("Diske yazılamadı: {}", dest_part.display()))?;
        downloaded_bytes = downloaded_bytes.saturating_add(chunk.len() as u64);

        if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL {
            let elapsed = started.elapsed().as_secs_f64().max(0.05);
            let speed_mbps = (downloaded_bytes as f64 / (1024.0 * 1024.0)) / elapsed;
            let pct = if total_bytes > 0 {
                ((downloaded_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 99.9) as f32
            } else {
                0.0
            };
            on_progress(LocalAiDownloadProgress {
                stage: stage.to_string(),
                downloaded_bytes,
                total_bytes,
                speed_mbps,
                pct,
            });
            last_emit = Instant::now();
        }
    }

    writer
        .flush()
        .with_context(|| format!("Dosya tamamlanamadı: {}", dest_part.display()))?;
    drop(writer);

    let elapsed = started.elapsed().as_secs_f64().max(0.05);
    let speed_mbps = (downloaded_bytes as f64 / (1024.0 * 1024.0)) / elapsed;
    on_progress(LocalAiDownloadProgress {
        stage: stage.to_string(),
        downloaded_bytes,
        total_bytes: total_bytes.max(downloaded_bytes),
        speed_mbps,
        pct: 100.0,
    });

    Ok(downloaded_bytes)
}

// ============================================================================
// PURE-RUST ZIP EXTRACTOR (ONLY llama-server.exe + *.dll, ZERO EXTRA CRATES)
// ============================================================================

/// Returns `true` only for `llama-server.exe` (or `llama-server`) and `*.dll` files.
pub fn should_extract_llama_runtime_entry(entry_name: &str) -> bool {
    if entry_name.ends_with('/') || entry_name.ends_with('\\') {
        return false;
    }
    let Some(base) = entry_name.rsplit(['/', '\\']).next() else {
        return false;
    };
    if base.is_empty() || base == "." || base == ".." {
        return false;
    }
    let low = base.to_ascii_lowercase();
    low == "llama-server.exe" || low == "llama-server" || low.ends_with(".dll")
}

/// Extracts ONLY `llama-server.exe` (or `llama-server`) and `*.dll` entries from `zip_bytes`
/// flat into `dest_dir`, verifying CRC32 and writing atomically.
pub fn extract_llama_runtime_zip_bytes(zip_bytes: &[u8], dest_dir: &Path) -> Result<Vec<PathBuf>> {
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("Hedef klasör oluşturulamadı: {}", dest_dir.display()))?;

    let read_u16 = |buf: &[u8], off: usize| -> Option<u16> {
        buf.get(off..off + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |buf: &[u8], off: usize| -> Option<u32> {
        buf.get(off..off + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_u64 = |buf: &[u8], off: usize| -> Option<u64> {
        buf.get(off..off + 8)
            .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    };

    // Locate End of Central Directory (`PK\x05\x06`) from tail of archive.
    if zip_bytes.len() < 22 {
        bail!("ZIP arşivi geçersiz (çok kısa).");
    }
    let search_start = zip_bytes.len().saturating_sub(65_557);
    let mut eocd_pos: Option<usize> = None;
    for i in (search_start..=zip_bytes.len() - 22).rev() {
        if &zip_bytes[i..i + 4] == b"PK\x05\x06" {
            let comment_len = read_u16(zip_bytes, i + 20).unwrap_or(0) as usize;
            if i + 22 + comment_len == zip_bytes.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| anyhow!("ZIP EOCD imzası bulunamadı."))?;

    let cd_size = read_u32(zip_bytes, eocd + 12).ok_or_else(|| anyhow!("ZIP cd_size eksik"))? as usize;
    let cd_offset = read_u32(zip_bytes, eocd + 16).ok_or_else(|| anyhow!("ZIP cd_offset eksik"))? as usize;
    let cd_end = cd_offset.saturating_add(cd_size).min(zip_bytes.len());

    let mut extracted = Vec::new();
    let mut found_server = false;
    let mut pos = cd_offset;

    while pos + 46 <= cd_end && &zip_bytes[pos..pos + 4] == b"PK\x01\x02" {
        let method = read_u16(zip_bytes, pos + 10).unwrap_or(0);
        let expected_crc = read_u32(zip_bytes, pos + 16).unwrap_or(0);
        let mut comp_size = read_u32(zip_bytes, pos + 20).unwrap_or(0) as u64;
        let mut uncomp_size = read_u32(zip_bytes, pos + 24).unwrap_or(0) as u64;
        let name_len = read_u16(zip_bytes, pos + 28).unwrap_or(0) as usize;
        let extra_len = read_u16(zip_bytes, pos + 30).unwrap_or(0) as usize;
        let comment_len = read_u16(zip_bytes, pos + 32).unwrap_or(0) as usize;
        let mut local_off = read_u32(zip_bytes, pos + 42).unwrap_or(0) as u64;

        let name_start = pos + 46;
        let name_end = name_start.saturating_add(name_len);
        let extra_end = name_end.saturating_add(extra_len);
        let next_pos = extra_end.saturating_add(comment_len);
        if next_pos > zip_bytes.len() {
            break;
        }

        // Parse optional ZIP64 Extended Information Extra Field (0x0001)
        if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF || local_off == 0xFFFF_FFFF {
            let mut ep = name_end;
            while ep + 4 <= extra_end {
                let hdr_id = read_u16(zip_bytes, ep).unwrap_or(0);
                let field_len = read_u16(zip_bytes, ep + 2).unwrap_or(0) as usize;
                let mut fp = ep + 4;
                let fend = fp.saturating_add(field_len).min(extra_end);
                if hdr_id == 0x0001 {
                    if uncomp_size == 0xFFFF_FFFF && fp + 8 <= fend {
                        uncomp_size = read_u64(zip_bytes, fp).unwrap_or(0);
                        fp += 8;
                    }
                    if comp_size == 0xFFFF_FFFF && fp + 8 <= fend {
                        comp_size = read_u64(zip_bytes, fp).unwrap_or(0);
                        fp += 8;
                    }
                    if local_off == 0xFFFF_FFFF && fp + 8 <= fend {
                        local_off = read_u64(zip_bytes, fp).unwrap_or(0);
                    }
                    break;
                }
                ep = fend;
            }
        }

        let entry_name = String::from_utf8_lossy(&zip_bytes[name_start..name_end]);
        if should_extract_llama_runtime_entry(&entry_name) {
            let basename = entry_name
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("")
                .to_string();

            let loff = local_off as usize;
            if loff + 30 > zip_bytes.len() || &zip_bytes[loff..loff + 4] != b"PK\x03\x04" {
                bail!("ZIP yerel dosya başlığı geçersiz: {basename}");
            }
            let l_name_len = read_u16(zip_bytes, loff + 26).unwrap_or(0) as usize;
            let l_extra_len = read_u16(zip_bytes, loff + 28).unwrap_or(0) as usize;
            let data_start = loff + 30 + l_name_len + l_extra_len;
            let data_end = data_start.saturating_add(comp_size as usize);
            if data_end > zip_bytes.len() {
                bail!("ZIP sıkıştırılmış veri aralığı taşmış: {basename}");
            }
            let payload = &zip_bytes[data_start..data_end];

            let uncomp_hint = (uncomp_size as usize).min(MAX_ZIP_ENTRY_BYTES);
            let raw_bytes: Vec<u8> = match method {
                0 => payload.to_vec(),
                8 => inflate_rfc1951_fast(payload, uncomp_hint, MAX_ZIP_ENTRY_BYTES)
                    .with_context(|| format!("ZIP deflate açılamadı: {basename}"))?,
                other => bail!("Desteklenmeyen ZIP sıkıştırma yöntemi ({other}): {basename}"),
            };

            if raw_bytes.len() as u64 != uncomp_size {
                bail!(
                    "ZIP boyut uyuşmazlığı ({basename}): beklenen {uncomp_size}, açılan {}",
                    raw_bytes.len()
                );
            }
            let actual_crc = crc32_ieee(&raw_bytes);
            if expected_crc != 0 && actual_crc != expected_crc {
                bail!(
                    "ZIP CRC32 doğrulaması başarısız ({basename}): beklenen {expected_crc:#010x}, gerçek {actual_crc:#010x}"
                );
            }

            let out_path = dest_dir.join(&basename);
            let tmp_path = dest_dir.join(format!("{basename}.tmp"));
            fs::write(&tmp_path, &raw_bytes)
                .with_context(|| format!("Çıkartılan dosya yazılamadı: {}", tmp_path.display()))?;
            if out_path.exists() {
                let _ = fs::remove_file(&out_path);
            }
            fs::rename(&tmp_path, &out_path).with_context(|| {
                format!(
                    "Çıkartılan dosya taşınamadı: {} -> {}",
                    tmp_path.display(),
                    out_path.display()
                )
            })?;

            if basename.eq_ignore_ascii_case("llama-server.exe")
                || basename.eq_ignore_ascii_case("llama-server")
            {
                found_server = true;
            }
            extracted.push(out_path);
        }

        pos = next_pos;
    }

    if !found_server {
        bail!("ZIP arşivinde llama-server.exe bulunamadı.");
    }

    Ok(extracted)
}

/// Extracts a single file entry matching `target_basename` (case-insensitive basename match,
/// regardless of directory nesting inside the ZIP) using the fast 64-bit Huffman DEFLATE +
/// ZIP64 Central Directory + IEEE CRC32 reader, enforcing `max_bytes` strictly.
pub(crate) fn extract_zip_entry_bytes(
    zip_bytes: &[u8],
    target_basename: &str,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    let target = target_basename.trim();
    if target.is_empty() || target.contains(['/', '\\']) || target == "." || target == ".." {
        bail!("Geçersiz ZIP hedef dosya adı: '{target_basename}'");
    }
    if max_bytes == 0 {
        bail!("ZIP çıkartma boyut sınırı sıfır olamaz.");
    }

    let read_u16 = |buf: &[u8], off: usize| -> Option<u16> {
        buf.get(off..off + 2)
            .map(|s| u16::from_le_bytes([s[0], s[1]]))
    };
    let read_u32 = |buf: &[u8], off: usize| -> Option<u32> {
        buf.get(off..off + 4)
            .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    };
    let read_u64 = |buf: &[u8], off: usize| -> Option<u64> {
        buf.get(off..off + 8)
            .map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    };

    if zip_bytes.len() < 22 {
        bail!("ZIP arşivi geçersiz (çok kısa).");
    }
    let search_start = zip_bytes.len().saturating_sub(65_557);
    let mut eocd_pos: Option<usize> = None;
    for i in (search_start..=zip_bytes.len() - 22).rev() {
        if &zip_bytes[i..i + 4] == b"PK\x05\x06" {
            let comment_len = read_u16(zip_bytes, i + 20).unwrap_or(0) as usize;
            if i + 22 + comment_len == zip_bytes.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos.ok_or_else(|| anyhow!("ZIP EOCD imzası bulunamadı."))?;

    let cd_size = read_u32(zip_bytes, eocd + 12)
        .ok_or_else(|| anyhow!("ZIP cd_size eksik"))? as usize;
    let cd_offset = read_u32(zip_bytes, eocd + 16)
        .ok_or_else(|| anyhow!("ZIP cd_offset eksik"))? as usize;
    if cd_offset > zip_bytes.len() {
        bail!("ZIP merkezi dizin konumu aralık dışında.");
    }
    let cd_end = cd_offset.saturating_add(cd_size).min(zip_bytes.len());

    let mut pos = cd_offset;
    while pos + 46 <= cd_end && &zip_bytes[pos..pos + 4] == b"PK\x01\x02" {
        let method = read_u16(zip_bytes, pos + 10).unwrap_or(0);
        let expected_crc = read_u32(zip_bytes, pos + 16).unwrap_or(0);
        let mut comp_size = read_u32(zip_bytes, pos + 20).unwrap_or(0) as u64;
        let mut uncomp_size = read_u32(zip_bytes, pos + 24).unwrap_or(0) as u64;
        let name_len = read_u16(zip_bytes, pos + 28).unwrap_or(0) as usize;
        let extra_len = read_u16(zip_bytes, pos + 30).unwrap_or(0) as usize;
        let comment_len = read_u16(zip_bytes, pos + 32).unwrap_or(0) as usize;
        let mut local_off = read_u32(zip_bytes, pos + 42).unwrap_or(0) as u64;

        let name_start = pos + 46;
        let name_end = name_start.saturating_add(name_len);
        let extra_end = name_end.saturating_add(extra_len);
        let next_pos = extra_end.saturating_add(comment_len);
        if next_pos > zip_bytes.len() {
            break;
        }

        // Parse optional ZIP64 Extended Information Extra Field (0x0001)
        if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF || local_off == 0xFFFF_FFFF {
            let mut ep = name_end;
            while ep + 4 <= extra_end {
                let hdr_id = read_u16(zip_bytes, ep).unwrap_or(0);
                let field_len = read_u16(zip_bytes, ep + 2).unwrap_or(0) as usize;
                let mut fp = ep + 4;
                let fend = fp.saturating_add(field_len).min(extra_end);
                if hdr_id == 0x0001 {
                    if uncomp_size == 0xFFFF_FFFF && fp + 8 <= fend {
                        uncomp_size = read_u64(zip_bytes, fp).unwrap_or(0);
                        fp += 8;
                    }
                    if comp_size == 0xFFFF_FFFF && fp + 8 <= fend {
                        comp_size = read_u64(zip_bytes, fp).unwrap_or(0);
                        fp += 8;
                    }
                    if local_off == 0xFFFF_FFFF && fp + 8 <= fend {
                        local_off = read_u64(zip_bytes, fp).unwrap_or(0);
                    }
                    break;
                }
                ep = fend;
            }
        }

        let entry_name = String::from_utf8_lossy(&zip_bytes[name_start..name_end]);
        let is_dir = entry_name.ends_with('/') || entry_name.ends_with('\\');
        let basename = entry_name.rsplit(['/', '\\']).next().unwrap_or("");
        if !is_dir && !basename.is_empty() && basename.eq_ignore_ascii_case(target) {
            if uncomp_size > max_bytes as u64 {
                bail!(
                    "ZIP girdisi izin verilen boyut sınırını aşıyor ({basename}: {uncomp_size} > {max_bytes})"
                );
            }
            let loff = usize::try_from(local_off)
                .map_err(|_| anyhow!("ZIP yerel başlık ofseti taşmış: {basename}"))?;
            if loff.checked_add(30).map_or(true, |end| end > zip_bytes.len())
                || &zip_bytes[loff..loff + 4] != b"PK\x03\x04"
            {
                bail!("ZIP yerel dosya başlığı geçersiz: {basename}");
            }
            let l_name_len = read_u16(zip_bytes, loff + 26).unwrap_or(0) as usize;
            let l_extra_len = read_u16(zip_bytes, loff + 28).unwrap_or(0) as usize;
            let comp_usize = usize::try_from(comp_size)
                .map_err(|_| anyhow!("ZIP sıkıştırılmış boyut taşmış: {basename}"))?;
            let data_start = loff
                .checked_add(30)
                .and_then(|v| v.checked_add(l_name_len))
                .and_then(|v| v.checked_add(l_extra_len))
                .ok_or_else(|| anyhow!("ZIP veri başlangıcı taşmış: {basename}"))?;
            let data_end = data_start
                .checked_add(comp_usize)
                .ok_or_else(|| anyhow!("ZIP veri sonu taşmış: {basename}"))?;
            if data_end > zip_bytes.len() {
                bail!("ZIP sıkıştırılmış veri aralığı taşmış: {basename}");
            }
            let payload = &zip_bytes[data_start..data_end];

            let uncomp_hint = (uncomp_size as usize).min(max_bytes);
            let raw_bytes: Vec<u8> = match method {
                0 => {
                    if payload.len() > max_bytes {
                        bail!("ZIP girdisi boyut sınırını aşıyor: {basename}");
                    }
                    payload.to_vec()
                }
                8 => inflate_rfc1951_fast(payload, uncomp_hint, max_bytes)
                    .with_context(|| format!("ZIP deflate açılamadı: {basename}"))?,
                other => bail!("Desteklenmeyen ZIP sıkıştırma yöntemi ({other}): {basename}"),
            };

            if raw_bytes.len() as u64 != uncomp_size || raw_bytes.len() > max_bytes {
                bail!(
                    "ZIP boyut uyuşmazlığı ({basename}): beklenen {uncomp_size}, açılan {}",
                    raw_bytes.len()
                );
            }
            let actual_crc = crc32_ieee(&raw_bytes);
            if actual_crc != expected_crc {
                bail!(
                    "ZIP CRC32 doğrulaması başarısız ({basename}): beklenen {expected_crc:#010x}, gerçek {actual_crc:#010x}"
                );
            }
            return Ok(raw_bytes);
        }

        pos = next_pos;
    }

    bail!("ZIP arşivinde '{target}' bulunamadı.")
}

pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    static TABLE: OnceLock<[u32; 256]> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for i in 0..256u32 {
            let mut c = i;
            for _ in 0..8 {
                c = if (c & 1) != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            t[i as usize] = c;
        }
        t
    });

    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = table[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

// Fast 64-bit LSB bit reader + 9-bit lookup Huffman decoder for RFC 1951 DEFLATE.
struct FastBitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u64,
    bit_cnt: u8,
}

impl<'a> FastBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bit_cnt: 0,
        }
    }

    #[inline(always)]
    fn refill(&mut self) {
        while self.bit_cnt <= 56 && self.pos < self.data.len() {
            self.bit_buf |= u64::from(self.data[self.pos]) << self.bit_cnt;
            self.pos += 1;
            self.bit_cnt += 8;
        }
    }

    #[inline(always)]
    fn read_bits(&mut self, n: u8) -> Result<u32> {
        if n == 0 {
            return Ok(0);
        }
        if self.bit_cnt < n {
            self.refill();
            if self.bit_cnt < n {
                bail!("DEFLATE akışı beklenmeden bitti");
            }
        }
        let val = (self.bit_buf & ((1u64 << n) - 1)) as u32;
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
            self.pos -= 1;
            self.bit_cnt -= 8;
        }
        self.bit_buf = 0;
        self.bit_cnt = 0;
    }

    fn read_u16_le(&mut self) -> Result<u16> {
        if self.pos + 2 > self.data.len() {
            bail!("DEFLATE stored blok uzunluğu eksik");
        }
        let v = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        self.pos += 2;
        Ok(v)
    }
}

const HUFF_LUT_BITS: u8 = 9;
const HUFF_LUT_SIZE: usize = 1 << HUFF_LUT_BITS;
const HUFF_LUT_MASK: u64 = (HUFF_LUT_SIZE as u64) - 1;

struct FastHuffman {
    /// Packed `(symbol << 4) | len` for codes of length `1..=9`; `0` means slow-path (`10..=15`).
    lut: [u16; HUFF_LUT_SIZE],
    counts: [u16; 16],
    first_code: [u32; 16],
    offsets: [usize; 16],
    symbols: Vec<u16>,
}

fn reverse_low_bits(mut code: u32, len: u8) -> usize {
    let mut rev = 0usize;
    for _ in 0..len {
        rev = (rev << 1) | ((code & 1) as usize);
        code >>= 1;
    }
    rev
}

impl FastHuffman {
    fn from_lengths(lengths: &[u8]) -> Result<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if len as usize >= counts.len() {
                bail!("Geçersiz Huffman kod uzunluğu: {len}");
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
        let mut next_code = first_code;
        let mut lut = [0u16; HUFF_LUT_SIZE];

        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = next_slot[len as usize];
                symbols[idx] = sym as u16;
                next_slot[len as usize] += 1;

                let c = next_code[len as usize];
                next_code[len as usize] += 1;
                if len <= HUFF_LUT_BITS {
                    let rev = reverse_low_bits(c, len);
                    let step = 1usize << len;
                    let packed = ((sym as u16) << 4) | u16::from(len);
                    let mut k = rev;
                    while k < HUFF_LUT_SIZE {
                        lut[k] = packed;
                        k += step;
                    }
                }
            }
        }

        Ok(Self {
            lut,
            counts,
            first_code,
            offsets,
            symbols,
        })
    }

    #[inline(always)]
    fn decode(&self, reader: &mut FastBitReader<'_>) -> Result<u16> {
        if reader.bit_cnt < HUFF_LUT_BITS {
            reader.refill();
        }
        let packed = self.lut[(reader.bit_buf & HUFF_LUT_MASK) as usize];
        let len = (packed & 0x0F) as u8;
        if len > 0 && len <= reader.bit_cnt {
            reader.bit_buf >>= len;
            reader.bit_cnt -= len;
            return Ok(packed >> 4);
        }

        // Slow path for 10..=15 bit Huffman codes
        let mut code = 0u32;
        for bits in 1..=15 {
            code = (code << 1) | reader.read_bits(1)?;
            let cnt = u32::from(self.counts[bits]);
            if cnt > 0 && code >= self.first_code[bits] && code < self.first_code[bits] + cnt {
                let idx = self.offsets[bits] + (code - self.first_code[bits]) as usize;
                return Ok(self.symbols[idx]);
            }
        }
        bail!("Geçersiz Huffman sembolü")
    }
}

pub(crate) fn inflate_rfc1951_fast(
    input: &[u8],
    size_hint: usize,
    max_bytes: usize,
) -> Result<Vec<u8>> {
    inflate_rfc1951_fast_with_consumed(input, size_hint, max_bytes).map(|(out, _)| out)
}

fn inflate_rfc1951_fast_with_consumed(
    input: &[u8],
    size_hint: usize,
    max_bytes: usize,
) -> Result<(Vec<u8>, usize)> {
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

    let mut reader = FastBitReader::new(input);
    let mut out = Vec::with_capacity(size_hint.min(max_bytes));

    loop {
        let bfinal = reader.read_bits(1)?;
        let btype = reader.read_bits(2)?;

        match btype {
            0 => {
                reader.align_to_byte();
                let len = reader.read_u16_le()? as usize;
                let nlen = reader.read_u16_le()?;
                if (len as u16) != !nlen {
                    bail!("Bozuk DEFLATE stored blok");
                }
                if reader.pos + len > reader.data.len() {
                    bail!("Eksik DEFLATE stored blok");
                }
                if out.len() + len > max_bytes {
                    bail!("Açılan dosya boyut sınırını aştı");
                }
                out.extend_from_slice(&reader.data[reader.pos..reader.pos + len]);
                reader.pos += len;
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
                        FastHuffman::from_lengths(&ll)?,
                        FastHuffman::from_lengths(&dl)?,
                    )
                } else {
                    let hlit = reader.read_bits(5)? as usize + 257;
                    let hdist = reader.read_bits(5)? as usize + 1;
                    let hclen = reader.read_bits(4)? as usize + 4;
                    let mut cl_lengths = [0u8; 19];
                    for i in 0..hclen {
                        cl_lengths[CL_ORDER[i]] = reader.read_bits(3)? as u8;
                    }
                    let cl_tree = FastHuffman::from_lengths(&cl_lengths)?;
                    let total_codes = hlit + hdist;
                    let mut lengths = Vec::with_capacity(total_codes);
                    while lengths.len() < total_codes {
                        let sym = cl_tree.decode(&mut reader)?;
                        match sym {
                            0..=15 => lengths.push(sym as u8),
                            16 => {
                                let prev = *lengths
                                    .last()
                                    .ok_or_else(|| anyhow!("Geçersiz Huffman RLE(16)"))?;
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
                            _ => bail!("Geçersiz Huffman kod uzunluğu sembolü"),
                        }
                    }
                    (
                        FastHuffman::from_lengths(&lengths[..hlit])?,
                        FastHuffman::from_lengths(&lengths[hlit..hlit + hdist])?,
                    )
                };

                loop {
                    let sym = litlen_tree.decode(&mut reader)?;
                    if sym < 256 {
                        if out.len() >= max_bytes {
                            bail!("Açılan dosya boyut sınırını aştı");
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let len_idx = (sym as usize).saturating_sub(257);
                        if len_idx >= LEN_BASE.len() {
                            bail!("Geçersiz DEFLATE uzunluk sembolü");
                        }
                        let length =
                            LEN_BASE[len_idx] + reader.read_bits(LEN_EXTRA[len_idx])? as usize;
                        let dist_sym = dist_tree.decode(&mut reader)? as usize;
                        if dist_sym >= DIST_BASE.len() {
                            bail!("Geçersiz DEFLATE mesafe sembolü");
                        }
                        let dist =
                            DIST_BASE[dist_sym] + reader.read_bits(DIST_EXTRA[dist_sym])? as usize;
                        if dist == 0 || dist > out.len() {
                            bail!("Geçersiz DEFLATE geri referansı");
                        }
                        if out.len() + length > max_bytes {
                            bail!("Açılan dosya boyut sınırını aştı");
                        }
                        if dist >= length {
                            let start = out.len() - dist;
                            out.extend_from_within(start..start + length);
                        } else {
                            for _ in 0..length {
                                let b = out[out.len() - dist];
                                out.push(b);
                            }
                        }
                    }
                }
            }
            _ => bail!("Geçersiz DEFLATE blok tipi"),
        }

        if bfinal == 1 {
            break;
        }
    }

    reader.align_to_byte();
    Ok((out, reader.pos))
}

/// Fast pure-Rust RFC 1952 GZIP decompressor reusing the 64-bit Huffman `inflate_rfc1951_fast`
/// engine and IEEE CRC32 verifier, strictly enforcing `max_bytes`.
///
/// Validates GZIP magic/method (`1F 8B 08`), reserved flag bits, optional `FEXTRA`/`FNAME`/
/// `FCOMMENT`/`FHCRC` headers, trailing IEEE CRC32, and `ISIZE mod 2^32`.
pub(crate) fn gunzip_bytes_with_limit(data: &[u8], max_bytes: usize) -> Result<Vec<u8>> {
    if max_bytes == 0 {
        bail!("GZIP açma boyut sınırı sıfır olamaz.");
    }
    if data.len() < 18 {
        bail!("GZIP arşivi geçersiz (çok kısa).");
    }

    let mut out = Vec::new();
    let mut member_start = 0usize;

    while member_start < data.len() {
        let rem = &data[member_start..];
        if rem.len() < 18 {
            bail!("GZIP üyesi eksik (çok kısa).");
        }
        if rem[0] != 0x1F || rem[1] != 0x8B {
            bail!("Geçersiz GZIP imzası (1F 8B bekleniyordu).");
        }
        if rem[2] != 0x08 {
            bail!("Desteklenmeyen GZIP sıkıştırma yöntemi: {}", rem[2]);
        }
        let flg = rem[3];
        if (flg & 0xE0) != 0 {
            bail!("Geçersiz GZIP bayrakları (ayrılmış bitler dolu): {flg:#04x}");
        }

        let mut pos = 10usize;
        let max_hdr_end = rem.len() - 8;

        // FEXTRA (0x04)
        if (flg & 0x04) != 0 {
            if pos + 2 > max_hdr_end {
                bail!("GZIP FEXTRA uzunluğu eksik.");
            }
            let xlen = u16::from_le_bytes([rem[pos], rem[pos + 1]]) as usize;
            pos = pos
                .checked_add(2)
                .and_then(|v| v.checked_add(xlen))
                .ok_or_else(|| anyhow!("GZIP FEXTRA uzunluğu taşmış."))?;
            if pos > max_hdr_end {
                bail!("GZIP FEXTRA alanı dosya sınırını aşıyor.");
            }
        }

        // FNAME (0x08): NUL-terminated original filename
        if (flg & 0x08) != 0 {
            let Some(nul_rel) = rem[pos..max_hdr_end].iter().position(|&b| b == 0) else {
                bail!("GZIP FNAME sonlandırıcı NUL baytı eksik.");
            };
            pos += nul_rel + 1;
        }

        // FCOMMENT (0x10): NUL-terminated comment
        if (flg & 0x10) != 0 {
            let Some(nul_rel) = rem[pos..max_hdr_end].iter().position(|&b| b == 0) else {
                bail!("GZIP FCOMMENT sonlandırıcı NUL baytı eksik.");
            };
            pos += nul_rel + 1;
        }

        // FHCRC (0x02): 16-bit CRC of header bytes 0..pos
        if (flg & 0x02) != 0 {
            if pos + 2 > max_hdr_end {
                bail!("GZIP FHCRC alanı eksik.");
            }
            let expected_hcrc = u16::from_le_bytes([rem[pos], rem[pos + 1]]);
            let actual_hcrc = (crc32_ieee(&rem[..pos]) & 0xFFFF) as u16;
            if actual_hcrc != expected_hcrc {
                bail!(
                    "GZIP FHCRC başlık doğrulaması başarısız: beklenen {expected_hcrc:#06x}, gerçek {actual_hcrc:#06x}"
                );
            }
            pos += 2;
        }

        let remaining_cap = max_bytes.saturating_sub(out.len());
        let isize_hint = u32::from_le_bytes([
            rem[rem.len() - 4],
            rem[rem.len() - 3],
            rem[rem.len() - 2],
            rem[rem.len() - 1],
        ]) as usize;
        let safe_hint = isize_hint
            .min(rem.len().saturating_mul(4).max(4096))
            .min(remaining_cap);

        let (member_bytes, consumed) =
            inflate_rfc1951_fast_with_consumed(&rem[pos..], safe_hint, remaining_cap)
                .context("GZIP DEFLATE akışı açılamadı")?;

        let trailer_pos = pos
            .checked_add(consumed)
            .ok_or_else(|| anyhow!("GZIP son bilgi ofseti taşmış."))?;
        if trailer_pos + 8 > rem.len() {
            bail!("GZIP CRC32/ISIZE son bilgisi eksik.");
        }

        let expected_crc = u32::from_le_bytes([
            rem[trailer_pos],
            rem[trailer_pos + 1],
            rem[trailer_pos + 2],
            rem[trailer_pos + 3],
        ]);
        let expected_isize = u32::from_le_bytes([
            rem[trailer_pos + 4],
            rem[trailer_pos + 5],
            rem[trailer_pos + 6],
            rem[trailer_pos + 7],
        ]);

        let actual_crc = crc32_ieee(&member_bytes);
        if actual_crc != expected_crc {
            bail!(
                "GZIP CRC32 doğrulaması başarısız: beklenen {expected_crc:#010x}, gerçek {actual_crc:#010x}"
            );
        }
        let actual_isize = (member_bytes.len() as u64 & 0xFFFF_FFFF) as u32;
        if actual_isize != expected_isize {
            bail!(
                "GZIP ISIZE boyut doğrulaması başarısız: beklenen {expected_isize}, gerçek {actual_isize}"
            );
        }

        if member_start == 0 && trailer_pos + 8 == rem.len() {
            return Ok(member_bytes);
        }

        if out.len().saturating_add(member_bytes.len()) > max_bytes {
            bail!("Açılan GZIP verisi boyut sınırını aştı.");
        }
        out.extend_from_slice(&member_bytes);
        member_start += trailer_pos + 8;
    }

    Ok(out)
}

// ============================================================================
// OFFLINE UNIT TESTS
// ============================================================================

#[cfg(test)]
pub(crate) fn build_test_zip_for_crate(entries: &[(&str, u16, &[u8], &[u8])]) -> Vec<u8> {
    // Each tuple: (name, method, uncompressed_bytes, compressed_payload)
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for &(name, method, uncomp, comp) in entries {
        let local_off = out.len() as u32;
        let crc = crc32_ieee(uncomp);
        let name_b = name.as_bytes();

        // Local file header
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        out.extend_from_slice(&(uncomp.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_b);
        out.extend_from_slice(comp);

        // Central directory header
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&20u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&method.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&crc.to_le_bytes());
        cd.extend_from_slice(&(comp.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(uncomp.len() as u32).to_le_bytes());
        cd.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes());
        cd.extend_from_slice(&0u32.to_le_bytes());
        cd.extend_from_slice(&local_off.to_le_bytes());
        cd.extend_from_slice(name_b);
    }

    let cd_off = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    let count = entries.len() as u16;
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
pub(crate) fn deflate_fixed_huffman_for_crate(data: &[u8]) -> Vec<u8> {
    struct BitWriter {
        buf: Vec<u8>,
        cur: u64,
        cnt: u8,
    }
    impl BitWriter {
        fn write_bits(&mut self, val: u32, n: u8) {
            self.cur |= u64::from(val) << self.cnt;
            self.cnt += n;
            while self.cnt >= 8 {
                self.buf.push((self.cur & 0xFF) as u8);
                self.cur >>= 8;
                self.cnt -= 8;
            }
        }
        fn write_huff_msb(&mut self, code: u32, len: u8) {
            let rev = reverse_low_bits(code, len) as u32;
            self.write_bits(rev, len);
        }
        fn finish(mut self) -> Vec<u8> {
            if self.cnt > 0 {
                self.buf.push((self.cur & 0xFF) as u8);
            }
            self.buf
        }
    }

    let mut bw = BitWriter {
        buf: Vec::new(),
        cur: 0,
        cnt: 0,
    };
    bw.write_bits(1, 1); // BFINAL = 1
    bw.write_bits(1, 2); // BTYPE = 01 (fixed Huffman)

    for &b in data {
        let sym = u32::from(b);
        if sym <= 143 {
            bw.write_huff_msb(0x30 + sym, 8);
        } else {
            bw.write_huff_msb(0x190 + (sym - 144), 9);
        }
    }
    bw.write_huff_msb(0, 7);
    bw.finish()
}

#[cfg(test)]
pub(crate) fn build_test_gzip_for_crate(raw: &[u8]) -> Vec<u8> {
    let deflated = deflate_fixed_huffman_for_crate(raw);
    let crc = crc32_ieee(raw);
    let isize = (raw.len() as u64 & 0xFFFF_FFFF) as u32;
    let mut gz = Vec::with_capacity(10 + deflated.len() + 8);
    gz.extend_from_slice(&[0x1F, 0x8B, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xFF]);
    gz.extend_from_slice(&deflated);
    gz.extend_from_slice(&crc.to_le_bytes());
    gz.extend_from_slice(&isize.to_le_bytes());
    gz
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper to build a valid ZIP archive with both Stored (method=0) and Deflate (method=8) entries.
    fn build_test_zip(entries: &[(&str, u16, &[u8], &[u8])]) -> Vec<u8> {
        build_test_zip_for_crate(entries)
    }

    /// Encodes arbitrary bytes using valid RFC 1951 Fixed-Huffman DEFLATE (BTYPE=01),
    /// exercising our fast 9-bit LUT + Huffman decoder path on real compressed bytes.
    fn deflate_fixed_huffman(data: &[u8]) -> Vec<u8> {
        deflate_fixed_huffman_for_crate(data)
    }

    #[test]
    fn runtime_paths_and_constants_are_canonical() {
        assert_eq!(BUILTIN_LOCAL_AI_PORT, 11435);
        assert_eq!(BUILTIN_LOCAL_AI_ENDPOINT, "http://127.0.0.1:11435");
        assert_eq!(
            LLAMA_CPP_VULKAN_ZIP_URL,
            "https://github.com/ggml-org/llama.cpp/releases/download/b13718/llama-b13718-bin-win-vulkan-x64.zip"
        );
        assert!(ai_runtime_root().ends_with("ai-runtime"));
        assert!(ai_bin_dir().ends_with(Path::new("ai-runtime").join("bin")));
        assert!(ai_models_dir().ends_with(Path::new("ai-runtime").join("models")));
        assert!((2..=8).contains(&recommended_llama_threads()));

        let args = build_llama_server_args(Path::new("C:\\models\\gemma.gguf"), 11435, 99, 4);
        assert!(args.windows(2).any(|w| w == ["--host", "127.0.0.1"]));
        assert!(args.windows(2).any(|w| w == ["--port", "11435"]));
        assert!(args.windows(2).any(|w| w == ["--ctx-size", "4096"]));
        assert!(args.windows(2).any(|w| w == ["--n-gpu-layers", "99"]));
        assert!(args.windows(2).any(|w| w == ["--parallel", "2"]));
        assert!(args.windows(2).any(|w| w == ["--threads", "4"]));
        assert!(args.iter().any(|a| a == "--log-disable"));
    }

    #[test]
    fn pure_rust_zip_extracts_only_llama_server_and_dlls() {
        let dir = std::env::temp_dir().join(format!(
            "aether-local-ai-zip-test-{}",
            uuid::Uuid::new_v4()
        ));

        let server_bytes = b"MZ-FAKE-LLAMA-SERVER-PE-BINARY-0123456789".repeat(32);
        let vulkan_dll_bytes = b"MZ-GGML-VULKAN-DLL-PAYLOAD-ABCDEF\xFF\xFE\x90\xC3".repeat(48);
        let llama_dll_bytes = b"MZ-LLAMA-CORE-DLL-STORED-BYTES";
        let cli_bytes = b"MZ-SKIP-ME-LLAMA-CLI";
        let bench_bytes = b"MZ-SKIP-ME-LLAMA-BENCH";
        let readme_bytes = b"README should be skipped";

        let server_deflated = deflate_fixed_huffman(&server_bytes);
        let vulkan_deflated = deflate_fixed_huffman(&vulkan_dll_bytes);

        let zip = build_test_zip(&[
            ("build/bin/", 0, b"", b""),
            ("build/bin/llama-server.exe", 8, &server_bytes, &server_deflated),
            ("build/bin/ggml-vulkan.dll", 8, &vulkan_dll_bytes, &vulkan_deflated),
            ("llama.dll", 0, llama_dll_bytes, llama_dll_bytes),
            ("build/bin/llama-cli.exe", 0, cli_bytes, cli_bytes),
            ("llama-bench.exe", 0, bench_bytes, bench_bytes),
            ("README.txt", 0, readme_bytes, readme_bytes),
        ]);

        let extracted = extract_llama_runtime_zip_bytes(&zip, &dir).expect("extract zip");
        assert_eq!(extracted.len(), 3);

        // Essential runtime files extracted flat into dest_dir with exact byte fidelity
        assert_eq!(fs::read(dir.join("llama-server.exe")).unwrap(), server_bytes);
        assert_eq!(
            fs::read(dir.join("ggml-vulkan.dll")).unwrap(),
            vulkan_dll_bytes
        );
        assert_eq!(fs::read(dir.join("llama.dll")).unwrap(), llama_dll_bytes);

        // Non-essential binaries and docs are skipped
        assert!(!dir.join("llama-cli.exe").exists());
        assert!(!dir.join("llama-bench.exe").exists());
        assert!(!dir.join("README.txt").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_entry_bytes_matches_case_insensitively_and_validates_crc_and_max_bytes() {
        let exe_bytes = b"MZ-AETHER-GPUI-RELEASE-BINARY-0123456789".repeat(64);
        let exe_deflated = deflate_fixed_huffman(&exe_bytes);
        let readme_bytes = b"# AetherPlayer v0.5.0\n";

        let zip = build_test_zip(&[
            ("nested/README.md", 0, readme_bytes, readme_bytes),
            ("release/Aether-GPUI.EXE", 8, &exe_bytes, &exe_deflated),
        ]);

        // Case-insensitive basename extraction (Deflate)
        let extracted =
            extract_zip_entry_bytes(&zip, "aether-gpui.exe", 1024 * 1024).expect("extract exe");
        assert_eq!(extracted, exe_bytes);

        // Stored entry extraction
        let readme =
            extract_zip_entry_bytes(&zip, "readme.md", 1024).expect("extract stored readme");
        assert_eq!(readme, readme_bytes);

        // Missing entry rejected
        assert!(extract_zip_entry_bytes(&zip, "missing.exe", 1024).is_err());

        // Strict max_bytes limit enforced
        assert!(extract_zip_entry_bytes(&zip, "aether-gpui.exe", exe_bytes.len() - 1).is_err());

        // Corrupted CRC32 rejected
        let mut bad_crc_zip = zip.clone();
        // Flip a bit in the Central Directory entry's CRC32 for the second entry
        let cd_marker = b"PK\x01\x02";
        let mut hits = Vec::new();
        for i in 0..bad_crc_zip.len().saturating_sub(4) {
            if &bad_crc_zip[i..i + 4] == cd_marker {
                hits.push(i);
            }
        }
        assert_eq!(hits.len(), 2);
        bad_crc_zip[hits[1] + 16] ^= 0xFF;
        assert!(
            extract_zip_entry_bytes(&bad_crc_zip, "aether-gpui.exe", 1024 * 1024).is_err(),
            "corrupted CRC32 must be rejected"
        );
    }

    #[test]
    fn inspect_status_detects_preferred_fallback_preset_and_custom_gguf() {
        let root = std::env::temp_dir().join(format!(
            "aether-local-ai-status-test-{}",
            uuid::Uuid::new_v4()
        ));
        let bin_dir = root.join("bin");
        let models_dir = root.join("models");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&models_dir).unwrap();

        // Empty dirs -> not ready
        let s0 = inspect_local_ai_status_in(
            &bin_dir,
            &models_dir,
            LocalAiModelPreset::Gemma3_4B,
            16,
            false,
        );
        assert!(!s0.runtime_installed);
        assert!(!s0.model_installed);
        assert!(!s0.ready());

        // Install runtime + Qwen25_3B (while user preferred Gemma3_4B) -> immediately ready via installed preset!
        fs::write(bin_dir.join(llama_server_exe_name()), b"exe").unwrap();
        let qwen_path = models_dir.join(LocalAiModelPreset::Qwen25_3B.filename());
        fs::write(&qwen_path, vec![b'G'; 32]).unwrap();

        let s1 = inspect_local_ai_status_in(
            &bin_dir,
            &models_dir,
            LocalAiModelPreset::Gemma3_4B,
            16,
            true,
        );
        assert!(s1.runtime_installed);
        assert!(s1.model_installed);
        assert!(s1.ready());
        assert!(s1.server_running);
        assert_eq!(s1.active_preset, LocalAiModelPreset::Qwen25_3B);
        assert_eq!(s1.active_model_path.as_deref(), Some(qwen_path.as_path()));
        assert_eq!(s1.installed_presets, vec![LocalAiModelPreset::Qwen25_3B]);

        // Install preferred Gemma3_4B too -> active switches to preferred Gemma3_4B
        let gemma_path = models_dir.join(LocalAiModelPreset::Gemma3_4B.filename());
        fs::write(&gemma_path, vec![b'G'; 32]).unwrap();

        let s2 = inspect_local_ai_status_in(
            &bin_dir,
            &models_dir,
            LocalAiModelPreset::Gemma3_4B,
            16,
            false,
        );
        assert_eq!(s2.active_preset, LocalAiModelPreset::Gemma3_4B);
        assert_eq!(s2.active_model_path.as_deref(), Some(gemma_path.as_path()));
        assert_eq!(s2.installed_presets.len(), 2);

        // Remove known presets, leave a custom .gguf file -> still ready!
        fs::remove_file(&qwen_path).unwrap();
        fs::remove_file(&gemma_path).unwrap();
        let custom = models_dir.join("custom-cinema.gguf");
        fs::write(&custom, vec![b'G'; 32]).unwrap();

        let s3 = inspect_local_ai_status_in(
            &bin_dir,
            &models_dir,
            LocalAiModelPreset::Gemma3_4B,
            16,
            false,
        );
        assert!(s3.ready());
        assert_eq!(s3.active_model_path.as_deref(), Some(custom.as_path()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn static_create_no_window_kill_on_close_and_zero_google_translate() {
        let src = include_str!("local_ai.rs");
        assert!(
            src.contains("CREATE_NO_WINDOW") && src.contains("0x0800_0000"),
            "local_ai.rs must spawn llama-server.exe with CREATE_NO_WINDOW (0x0800_0000)"
        );
        assert!(
            src.contains("JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE")
                && src.contains("CreateJobObjectW")
                && src.contains("AssignProcessToJobObject"),
            "local_ai.rs must attach Windows KillOnCloseJob so zero orphan llama-server remains"
        );
        let forbidden = ["translate", "googleapis", "com"].join(".");
        assert!(
            !src.contains(&forbidden),
            "local_ai.rs must contain ZERO Google Translate references"
        );
    }

    #[test]
    fn mock_http_one_click_installer_downloads_extracts_validates_gguf_and_cancels() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        crate::tokio_runtime().block_on(async {
            let server_bytes = b"MZ-MOCK-LLAMA-SERVER".repeat(16);
            let dll_bytes = b"MZ-MOCK-VULKAN-DLL".repeat(16);
            let cli_bytes = b"MZ-SKIP-CLI";
            let server_deflated = deflate_fixed_huffman(&server_bytes);
            let zip_payload = Arc::new(build_test_zip(&[
                ("llama-server.exe", 8, &server_bytes, &server_deflated),
                ("ggml-vulkan.dll", 0, &dll_bytes, &dll_bytes),
                ("llama-cli.exe", 0, cli_bytes, cli_bytes),
            ]));
            let mut gguf = b"GGUF".to_vec();
            gguf.extend_from_slice(&vec![0xAB; 512]);
            let gguf_payload = Arc::new(gguf);

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let zip_srv = Arc::clone(&zip_payload);
            let gguf_srv = Arc::clone(&gguf_payload);

            let srv = tokio::spawn(async move {
                loop {
                    let Ok((mut socket, _)) = listener.accept().await else {
                        break;
                    };
                    let zip_srv = Arc::clone(&zip_srv);
                    let gguf_srv = Arc::clone(&gguf_srv);
                    tokio::spawn(async move {
                        let mut req_buf = [0u8; 2048];
                        let n = socket.read(&mut req_buf).await.unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req_buf[..n]);
                        let path = req_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        let body: &[u8] = if path == "/runtime.zip" {
                            &zip_srv
                        } else if path == "/model.gguf" {
                            &gguf_srv
                        } else {
                            b"not found"
                        };
                        let status = if path == "/runtime.zip" || path == "/model.gguf" {
                            "200 OK"
                        } else {
                            "404 Not Found"
                        };
                        let header = format!(
                            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = socket.write_all(header.as_bytes()).await;
                        let _ = socket.write_all(body).await;
                        let _ = socket.shutdown().await;
                    });
                }
            });

            let root = std::env::temp_dir().join(format!(
                "aether-local-ai-install-test-{}",
                uuid::Uuid::new_v4()
            ));
            let bin_dir = root.join("bin");
            let models_dir = root.join("models");
            let zip_url = format!("http://127.0.0.1:{}/runtime.zip", addr.port());
            let model_url = format!("http://127.0.0.1:{}/model.gguf", addr.port());

            // 1. Pre-cancelled install aborts cleanly before downloading
            let pre_cancel = Arc::new(AtomicBool::new(true));
            let cancel_err = install_builtin_local_ai_in(
                LocalAiModelPreset::Gemma3_4B,
                &zip_url,
                &model_url,
                &root,
                &bin_dir,
                &models_dir,
                64,
                pre_cancel,
                Arc::new(|_| {}),
            )
            .await;
            assert!(cancel_err.is_err());

            // 2. Full 1-click install downloads ZIP + extracts only server & dll + downloads & renames GGUF
            let stages = Arc::new(Mutex::new(Vec::<LocalAiDownloadProgress>::new()));
            let stages_cb = Arc::clone(&stages);
            let installed_path = install_builtin_local_ai_in(
                LocalAiModelPreset::Gemma3_4B,
                &zip_url,
                &model_url,
                &root,
                &bin_dir,
                &models_dir,
                64,
                Arc::new(AtomicBool::new(false)),
                Arc::new(move |p| {
                    stages_cb.lock().unwrap().push(p);
                }),
            )
            .await
            .expect("1-click mock install succeeds");

            assert_eq!(
                installed_path,
                models_dir.join(LocalAiModelPreset::Gemma3_4B.filename())
            );
            assert!(bin_dir.join("llama-server.exe").is_file());
            assert!(bin_dir.join("ggml-vulkan.dll").is_file());
            assert!(!bin_dir.join("llama-cli.exe").exists());
            assert!(!root.join("llama-runtime.zip.part").exists());
            assert!(!models_dir
                .join(format!("{}.part", LocalAiModelPreset::Gemma3_4B.filename()))
                .exists());
            assert_eq!(fs::read(&installed_path).unwrap(), *gguf_payload);

            let recorded = stages.lock().unwrap();
            assert!(recorded.len() >= 4, "expected progress stages recorded");
            assert!((recorded.last().unwrap().pct - 100.0).abs() < f32::EPSILON);

            let status = inspect_local_ai_status_in(
                &bin_dir,
                &models_dir,
                LocalAiModelPreset::Gemma3_4B,
                64,
                false,
            );
            assert!(status.ready());

            srv.abort();
            let _ = fs::remove_dir_all(&root);
        });
    }

    #[test]
    fn gunzip_bytes_with_limit_handles_headers_multimember_crc_isize_and_cap() {
        let payload = b"MZ-FFMPEG-STATIC-PE64-PAYLOAD-0123456789ABCDEF".repeat(128);

        // 1. Standard minimal RFC 1952 GZIP roundtrip
        let simple_gz = build_test_gzip_for_crate(&payload);
        let decoded =
            gunzip_bytes_with_limit(&simple_gz, 1024 * 1024).expect("simple gunzip succeeds");
        assert_eq!(decoded, payload);

        // 2. All optional header flags set: FTEXT | FHCRC | FEXTRA | FNAME | FCOMMENT
        let deflated = deflate_fixed_huffman(&payload);
        let crc = crc32_ieee(&payload);
        let isize = payload.len() as u32;
        let mut rich_gz = Vec::new();
        let flg: u8 = 0x01 | 0x02 | 0x04 | 0x08 | 0x10;
        rich_gz.extend_from_slice(&[0x1F, 0x8B, 0x08, flg, 1, 2, 3, 4, 0x02, 0x03]);
        // FEXTRA (len=4, data="AETH")
        rich_gz.extend_from_slice(&4u16.to_le_bytes());
        rich_gz.extend_from_slice(b"AETH");
        // FNAME ("ffmpeg.exe\0")
        rich_gz.extend_from_slice(b"ffmpeg.exe\0");
        // FCOMMENT ("static build\0")
        rich_gz.extend_from_slice(b"static build\0");
        // FHCRC (lower 16 bits of CRC32 of header bytes so far)
        let hcrc = (crc32_ieee(&rich_gz) & 0xFFFF) as u16;
        rich_gz.extend_from_slice(&hcrc.to_le_bytes());
        rich_gz.extend_from_slice(&deflated);
        rich_gz.extend_from_slice(&crc.to_le_bytes());
        rich_gz.extend_from_slice(&isize.to_le_bytes());

        let rich_decoded =
            gunzip_bytes_with_limit(&rich_gz, 1024 * 1024).expect("rich header gunzip succeeds");
        assert_eq!(rich_decoded, payload);

        // 3. Concatenated multi-member GZIP
        let mut multi_gz = simple_gz.clone();
        multi_gz.extend_from_slice(&build_test_gzip_for_crate(b"-TAIL"));
        let multi_decoded =
            gunzip_bytes_with_limit(&multi_gz, 1024 * 1024).expect("multi-member gunzip succeeds");
        let mut expected_multi = payload.clone();
        expected_multi.extend_from_slice(b"-TAIL");
        assert_eq!(multi_decoded, expected_multi);

        // 4. Rejects bad magic, reserved flag bits, bad FHCRC, bad CRC32, bad ISIZE, and max_bytes
        let mut bad_magic = simple_gz.clone();
        bad_magic[0] = 0x00;
        assert!(gunzip_bytes_with_limit(&bad_magic, 1024 * 1024).is_err());

        let mut bad_flg = simple_gz.clone();
        bad_flg[3] = 0x20;
        assert!(gunzip_bytes_with_limit(&bad_flg, 1024 * 1024).is_err());

        let mut bad_hcrc = rich_gz.clone();
        // Flip FHCRC byte right before deflated payload
        let hcrc_pos = rich_gz.len() - deflated.len() - 8 - 2;
        bad_hcrc[hcrc_pos] ^= 0xFF;
        assert!(gunzip_bytes_with_limit(&bad_hcrc, 1024 * 1024).is_err());

        let mut bad_crc = simple_gz.clone();
        let crc_pos = bad_crc.len() - 8;
        bad_crc[crc_pos] ^= 0xFF;
        assert!(
            gunzip_bytes_with_limit(&bad_crc, 1024 * 1024).is_err(),
            "corrupted trailing CRC32 must fail"
        );

        let mut bad_isize = simple_gz.clone();
        let isize_pos = bad_isize.len() - 4;
        bad_isize[isize_pos] ^= 0x01;
        assert!(
            gunzip_bytes_with_limit(&bad_isize, 1024 * 1024).is_err(),
            "corrupted trailing ISIZE must fail"
        );

        assert!(
            gunzip_bytes_with_limit(&simple_gz, payload.len() - 1).is_err(),
            "max_bytes cap must be strictly enforced"
        );
    }
}
