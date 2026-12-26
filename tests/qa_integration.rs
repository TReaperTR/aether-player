use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::fs;
use std::os::raw::{c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

#[allow(dead_code, unused_imports)]
fn tokio_runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .worker_threads(2)
            .build()
            .expect("qa tokio runtime")
    })
}

#[allow(dead_code, unused_imports)]
mod api {
    #[path = "../../src/api/discover.rs"]
    pub mod discover;
    #[path = "../../src/api/imdb_http.rs"]
    pub mod imdb_http;
    #[path = "../../src/api/person.rs"]
    pub mod person;
    #[path = "../../src/api/stremio.rs"]
    pub mod stremio;
    #[path = "../../src/api/trailer.rs"]
    pub mod trailer;
    #[path = "../../src/api/reviews.rs"]
    pub mod reviews;
}

#[allow(dead_code, unused_imports)]
mod core {
    #[path = "../../src/core/ai_subtitles.rs"]
    pub mod ai_subtitles;
    #[path = "../../src/core/calendar.rs"]
    pub mod calendar;
    #[path = "../../src/core/config.rs"]
    pub mod config;
    #[path = "../../src/core/downloads.rs"]
    pub mod downloads;
    #[path = "../../src/core/library.rs"]
    pub mod library;
    #[path = "../../src/core/local_ai.rs"]
    pub mod local_ai;
    #[path = "../../src/core/runtime_bootstrap.rs"]
    pub mod runtime_bootstrap;
    #[path = "../../src/core/stream_ranker.rs"]
    pub mod stream_ranker;
    #[path = "../../src/core/subtitles.rs"]
    pub mod subtitles;
    #[path = "../../src/core/taste.rs"]
    pub mod taste;
    #[path = "../../src/core/translate.rs"]
    pub mod translate;
    #[path = "../../src/core/updater.rs"]
    pub mod updater;
    #[path = "../../src/core/win_integration.rs"]
    pub mod win_integration;
}

#[allow(dead_code, unused_imports)]
mod player {
    #[path = "../../src/player/shaders.rs"]
    pub mod shaders;
    #[path = "../../src/player/server.rs"]
    pub mod server;
    #[path = "../../src/player/video_host.rs"]
    pub mod video_host;
    #[path = "../../src/player/render_ctx.rs"]
    pub mod render_ctx;
    #[path = "../../src/player/mpv_ffi.rs"]
    pub mod mpv_ffi;
    #[path = "../../src/player/preview_trailer.rs"]
    pub mod preview_trailer;
}

#[allow(dead_code, unused_imports)]
mod ui {
    #[path = "../../src/ui/scroll.rs"]
    pub mod scroll;
}

fn manifest_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect_rs_files(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                out.push(path);
            }
        }
    }
}

fn is_disallowed_emoji_char(ch: char) -> bool {
    let cp = ch as u32;
    (0x1F000..=0x1FFFF).contains(&cp)
        || (0x2600..=0x27BF).contains(&cp)
        || cp == 0xFE0F
        || (0x231A..=0x23FA).contains(&cp)
}

#[test]
fn ui_and_app_contain_zero_unicode_emojis() {
    let root = manifest_dir();
    let cinema_player = root.join("src").join("ui").join("cinema_player.rs");
    assert!(
        cinema_player.is_file(),
        "Expected full-window cinema player UI module at {}",
        cinema_player.display()
    );
    let mut files = vec![root.join("src").join("app.rs")];
    collect_rs_files(&root.join("src").join("ui"), &mut files);
    assert!(
        files.iter().any(|p| p == &cinema_player),
        "src/ui/cinema_player.rs must be included in zero-emoji scan"
    );
    for rel in [
        "src/ui/scroll.rs",
        "src/ui/discover.rs",
        "src/ui/search.rs",
        "src/ui/home.rs",
        "src/ui/library.rs",
        "src/ui/shell.rs",
        "src/ui/detail.rs",
        "src/ui/addons_settings.rs",
        "src/ui/preview_drawer.rs",
        "src/ui/hover_stage.rs",
        "src/ui/reviews.rs",
        "src/ui/calendar.rs",
        "src/ui/person_drawer.rs",
    ] {
        let p = root.join(rel);
        assert!(
            files.iter().any(|f| f == &p),
            "{} must be included in zero-emoji scan",
            rel
        );
    }
    assert!(
        files.len() >= 15,
        "Expected at least 15 UI/app source files (including scroll.rs, hover_stage.rs, reviews.rs, preview_drawer.rs, discover.rs, search.rs, cinema_player.rs), found {}",
        files.len()
    );

    let mut violations = Vec::new();
    for file in files {
        let content = fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("Failed to read {}: {}", file.display(), e));
        for (idx, line) in content.lines().enumerate() {
            for ch in line.chars() {
                if is_disallowed_emoji_char(ch) {
                    violations.push(format!(
                        "{}:{} contains disallowed emoji U+{:04X}: {}",
                        file.display(),
                        idx + 1,
                        ch as u32,
                        line.trim()
                    ));
                }
            }
            // Also block unicode escape sequences for astral/misc emoji ranges
            for needle in ["\\u{1f", "\\u{1F", "\\u{26", "\\u{27", "\\u{fe0f", "\\u{FE0F"] {
                if line.contains(needle) {
                    violations.push(format!(
                        "{}:{} contains disallowed emoji escape {}: {}",
                        file.display(),
                        idx + 1,
                        needle,
                        line.trim()
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Anti-slop UI emoji scan failed:\n{}",
        violations.join("\n")
    );
}

#[test]
fn all_five_themes_and_required_ui_modules_exist() {
    let root = manifest_dir();
    let required = [
        "src/ui/theme.rs",
        "src/ui/scroll.rs",
        "src/ui/shell.rs",
        "src/ui/home.rs",
        "src/ui/discover.rs",
        "src/ui/search.rs",
        "src/ui/detail.rs",
        "src/ui/library.rs",
        "src/ui/preview_drawer.rs",
        "src/ui/hover_stage.rs",
        "src/ui/reviews.rs",
        "src/ui/cinema_player.rs",
        "src/ui/player_panel.rs",
        "src/ui/addons_settings.rs",
        "src/ui/command_palette.rs",
        "src/api/discover.rs",
        "src/api/trailer.rs",
        "src/api/reviews.rs",
        "src/core/ai_subtitles.rs",
        "src/core/translate.rs",
        "src/player/preview_trailer.rs",
        "src/player/render_ctx.rs",
        "src/player/shaders.rs",
        "src/player/video_host.rs",
        "assets/shaders/aether_cas_sharpen.glsl",
        "assets/shaders/aether_cinema_clarity.glsl",
        "assets/shaders/aether_anime_crisp.glsl",
        "src/app.rs",
    ];
    for rel in required {
        let p = root.join(rel);
        assert!(p.exists(), "Missing required UI/player module: {}", p.display());
    }

    let app_src = fs::read_to_string(root.join("src/app.rs")).unwrap();
    for token in [
        "Route::Player",
        "Route::Search",
        "OpenDropdown",
        "playing_trailer",
        "play_trailer_for_meta",
        "PreviewTrailerPlayer",
        "tr_cache",
        "reviews_cache",
        "--demo-player",
        "--search=",
        "--preview=",
        "--preview-tab=",
        "--hover-preview=",
        "--open-dropdown=",
        "--trailer=",
        "--scroll-y=",
        "home_scroll",
        "rail_scrolls",
        "fetch_streams_progressive",
        "library_visible_limit",
        "fetch_title_reviews_raw",
        "translate_reviews_priority",
        "reset_addon_circuit_breaker",
        "WindowBackgroundAppearance::Transparent",
        "WindowBounds::Maximized",
        "--windowed",
        "--discover-theme=",
        "--demo-ai-sub",
        "prewarm_turkish_for_summaries",
        "exceeds_hover_stillness_threshold",
        "should_suppress_auto_hover",
        "start_ai_translate_source",
        "drop_image",
    ] {
        assert!(
            app_src.contains(token),
            "src/app.rs missing required token '{}'",
            token
        );
    }

    let hover_src = fs::read_to_string(root.join("src/ui/hover_stage.rs")).unwrap();
    assert!(
        hover_src.contains("Sayfaya Git") && hover_src.contains("render_reviews_list"),
        "src/ui/hover_stage.rs must expose Detail-first 'Sayfaya Git' CTA and embedded reviews"
    );
    let preview_src = fs::read_to_string(root.join("src/ui/preview_drawer.rs")).unwrap();
    assert!(
        preview_src.contains("Sayfaya Git"),
        "src/ui/preview_drawer.rs must expose Detail-first 'Sayfaya Git' CTA"
    );
    let home_src = fs::read_to_string(root.join("src/ui/home.rs")).unwrap();
    assert!(
        home_src.contains("İncele")
            && home_src.contains("render_virtualized_horizontal_scroll_rail"),
        "src/ui/home.rs must use Detail-first Hero CTA and smooth virtualized horizontal scroll rails"
    );

    let theme_src = fs::read_to_string(root.join("src/ui/theme.rs")).unwrap();
    for token in ["Fusion", "Netflix", "Prime", "AppleGlass", "Amoled"] {
        assert!(
            theme_src.contains(token),
            "src/ui/theme.rs missing theme variant {}",
            token
        );
    }

    let shell_src = fs::read_to_string(root.join("src/ui/shell.rs")).unwrap();
    for nav_label in ["Ana Sayfa", "Keşfet", "Kütüphane", "Eklentiler", "Ayarlar"] {
        assert!(
            shell_src.contains(nav_label),
            "src/ui/shell.rs missing navigation item '{}'",
            nav_label
        );
    }
}

#[test]
fn backup_module_never_leaks_auth_credentials() {
    let root = manifest_dir();
    let lib_src = fs::read_to_string(root.join("src/core/library.rs")).unwrap();
    assert!(
        lib_src.contains("export_backup_json") && lib_src.contains("import_backup_json"),
        "Backup export/import functions missing from src/core/library.rs"
    );
    // Ensure backup struct does not contain auth_key or password fields
    let backup_section = lib_src
        .find("pub struct AetherBackup")
        .map(|i| &lib_src[i..(i + 600).min(lib_src.len())])
        .unwrap_or("");
    assert!(
        !backup_section.contains("auth_key") && !backup_section.contains("password"),
        "Backup struct must never serialize auth_key or password"
    );
}

fn find_libmpv_dll() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("AETHER_LIBMPV_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let base = PathBuf::from(local_app_data).join("Programs");
        for rel in [
            "stremio-enhanced\\libmpv-2.dll",
            "Stremio\\libmpv-2.dll",
            "mpv\\libmpv-2.dll",
        ] {
            let candidate = base.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

#[test]
fn live_libmpv_dll_ffi_init_and_version_query() {
    let dll_path = find_libmpv_dll().expect(
        "libmpv-2.dll must be present on this Windows machine (stremio-enhanced or Stremio install)",
    );

    type MpvCreateFn = unsafe extern "C" fn() -> *mut c_void;
    type MpvSetOptionStringFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type MpvInitializeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type MpvGetPropertyStringFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
    type MpvFreeFn = unsafe extern "C" fn(*mut c_void);
    type MpvTerminateDestroyFn = unsafe extern "C" fn(*mut c_void);

    unsafe {
        let lib = libloading::Library::new(&dll_path)
            .unwrap_or_else(|e| panic!("Failed to load {}: {}", dll_path.display(), e));

        let mpv_create: libloading::Symbol<MpvCreateFn> =
            lib.get(b"mpv_create\0").expect("missing mpv_create");
        let mpv_set_option_string: libloading::Symbol<MpvSetOptionStringFn> = lib
            .get(b"mpv_set_option_string\0")
            .expect("missing mpv_set_option_string");
        let mpv_initialize: libloading::Symbol<MpvInitializeFn> =
            lib.get(b"mpv_initialize\0").expect("missing mpv_initialize");
        let mpv_get_property_string: libloading::Symbol<MpvGetPropertyStringFn> = lib
            .get(b"mpv_get_property_string\0")
            .expect("missing mpv_get_property_string");
        let mpv_free: libloading::Symbol<MpvFreeFn> =
            lib.get(b"mpv_free\0").expect("missing mpv_free");
        let mpv_terminate_destroy: libloading::Symbol<MpvTerminateDestroyFn> = lib
            .get(b"mpv_terminate_destroy\0")
            .expect("missing mpv_terminate_destroy");

        // Verify additional required exports exist
        for sym in [
            &b"mpv_command\0"[..],
            &b"mpv_command_async\0"[..],
            &b"mpv_set_property_string\0"[..],
            &b"mpv_get_property\0"[..],
            &b"mpv_observe_property\0"[..],
            &b"mpv_wait_event\0"[..],
        ] {
            let _: libloading::Symbol<*const c_void> = lib
                .get(sym)
                .unwrap_or_else(|e| panic!("Missing required libmpv export {:?}: {}", sym, e));
        }

        let handle = mpv_create();
        assert!(!handle.is_null(), "mpv_create returned null");

        for (k, v) in [("vo", "null"), ("ao", "null"), ("vid", "no"), ("config", "no")] {
            let ck = CString::new(k).unwrap();
            let cv = CString::new(v).unwrap();
            let rc = mpv_set_option_string(handle, ck.as_ptr(), cv.as_ptr());
            assert!(rc >= 0, "mpv_set_option_string({}={}) failed: {}", k, v, rc);
        }

        let init_rc = mpv_initialize(handle);
        assert!(init_rc >= 0, "mpv_initialize failed with code {}", init_rc);

        let prop = CString::new("mpv-version").unwrap();
        let ver_ptr = mpv_get_property_string(handle, prop.as_ptr());
        assert!(!ver_ptr.is_null(), "mpv-version returned null");
        let version = CStr::from_ptr(ver_ptr).to_string_lossy().into_owned();
        mpv_free(ver_ptr as *mut c_void);

        mpv_terminate_destroy(handle);

        assert!(
            version.to_ascii_lowercase().contains("mpv"),
            "Unexpected mpv-version string: {}",
            version
        );
    }
}

#[test]
fn native_gpui_d3d11_binary_smoke_test() {
    let exe = env!("CARGO_BIN_EXE_aether-gpui");
    let start = Instant::now();
    let output = Command::new(exe)
        .arg("--smoke-test")
        .output()
        .unwrap_or_else(|e| panic!("Failed to launch {}: {}", exe, e));
    let elapsed = start.elapsed();

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(
        output.status.success(),
        "aether-gpui --smoke-test failed (status={:?}):\nSTDOUT: {}\nSTDERR: {}",
        output.status.code(),
        stdout,
        stderr
    );
    assert!(
        stdout.contains("GPUI_SMOKE_OK"),
        "Expected GPUI_SMOKE_OK marker in stdout, got:\nSTDOUT: {}\nSTDERR: {}",
        stdout,
        stderr
    );
    assert!(
        elapsed.as_secs() < 15,
        "Smoke test took too long ({:?}) — possible startup hang",
        elapsed
    );
}

#[cfg(target_os = "windows")]
mod win32_window_probe {
    use std::ffi::{c_char, c_int, c_void};

    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(*mut c_void, isize) -> c_int,
            lparam: isize,
        ) -> c_int;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, lpdw_process_id: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: *mut c_void) -> c_int;
        fn GetClassNameA(hwnd: *mut c_void, lp_class_name: *mut c_char, n_max_count: c_int) -> c_int;
        fn FindWindowA(lp_class_name: *const c_char, lp_window_name: *const c_char) -> *mut c_void;
    }

    struct EnumAcc {
        target_pid: u32,
        visible_count: usize,
    }

    unsafe extern "system" fn enum_cb(hwnd: *mut c_void, lparam: isize) -> c_int {
        let acc = &mut *(lparam as *mut EnumAcc);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == acc.target_pid && IsWindowVisible(hwnd) != 0 {
            let mut class_buf = [0u8; 64];
            let n = GetClassNameA(
                hwnd,
                class_buf.as_mut_ptr() as *mut c_char,
                class_buf.len() as c_int,
            );
            let cls = if n > 0 {
                std::str::from_utf8(&class_buf[..n as usize]).unwrap_or("")
            } else {
                ""
            };
            // Ignore intentional borderless AetherVideoHost windows created by parallel GPU tests
            if cls != "AetherVideoHost" {
                acc.visible_count += 1;
            }
        }
        1
    }

    pub fn count_visible_windows_for_pid(target_pid: u32) -> usize {
        let mut acc = EnumAcc {
            target_pid,
            visible_count: 0,
        };
        unsafe {
            EnumWindows(enum_cb, (&mut acc as *mut EnumAcc) as isize);
        }
        acc.visible_count
    }

    pub fn count_visible_windows_for_current_process() -> usize {
        count_visible_windows_for_pid(unsafe { GetCurrentProcessId() })
    }

    pub fn has_external_mpv_window() -> bool {
        unsafe { !FindWindowA(b"mpv\0".as_ptr() as *const c_char, std::ptr::null()).is_null() }
    }
}

#[repr(C)]
struct MpvRenderParam {
    param_type: c_int,
    data: *mut c_void,
}

struct QaRenderWake {
    pending: Mutex<bool>,
    cvar: Condvar,
    seen_callback: AtomicBool,
}

unsafe extern "C" fn qa_mpv_update_cb(ctx: *mut c_void) {
    if ctx.is_null() {
        return;
    }
    let wake = &*(ctx as *const QaRenderWake);
    wake.seen_callback.store(true, Ordering::Release);
    if let Ok(mut pending) = wake.pending.lock() {
        *pending = true;
        wake.cvar.notify_one();
    }
}

static QA_MPV_WINDOW_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn embedded_mpv_render_context_65_frames_exact_bgra_and_zero_external_window() {
    let _guard = QA_MPV_WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let dll_path = find_libmpv_dll().expect(
        "libmpv-2.dll must be present on this Windows machine for embedded render_context QA",
    );

    const MPV_RENDER_PARAM_INVALID: c_int = 0;
    const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
    const MPV_RENDER_PARAM_ADVANCED_CONTROL: c_int = 10;
    const MPV_RENDER_PARAM_BLOCK_FOR_TARGET_TIME: c_int = 12;
    const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
    const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
    const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
    const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
    const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

    type MpvCreateFn = unsafe extern "C" fn() -> *mut c_void;
    type MpvSetOptionStringFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type MpvInitializeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type MpvCommandFn = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
    type MpvTerminateDestroyFn = unsafe extern "C" fn(*mut c_void);
    type MpvRenderContextCreateFn = unsafe extern "C" fn(
        *mut *mut c_void,
        *mut c_void,
        *const MpvRenderParam,
    ) -> c_int;
    type MpvRenderContextSetUpdateCbFn = unsafe extern "C" fn(
        *mut c_void,
        Option<unsafe extern "C" fn(*mut c_void)>,
        *mut c_void,
    );
    type MpvRenderContextUpdateFn = unsafe extern "C" fn(*mut c_void) -> u64;
    type MpvRenderContextRenderFn =
        unsafe extern "C" fn(*mut c_void, *const MpvRenderParam) -> c_int;
    type MpvRenderContextReportSwapFn = unsafe extern "C" fn(*mut c_void);
    type MpvRenderContextFreeFn = unsafe extern "C" fn(*mut c_void);

    unsafe {
        let lib = libloading::Library::new(&dll_path)
            .unwrap_or_else(|e| panic!("Failed to load {}: {}", dll_path.display(), e));

        let mpv_create: libloading::Symbol<MpvCreateFn> =
            lib.get(b"mpv_create\0").expect("missing mpv_create");
        let mpv_set_option_string: libloading::Symbol<MpvSetOptionStringFn> = lib
            .get(b"mpv_set_option_string\0")
            .expect("missing mpv_set_option_string");
        let mpv_initialize: libloading::Symbol<MpvInitializeFn> =
            lib.get(b"mpv_initialize\0").expect("missing mpv_initialize");
        let mpv_command: libloading::Symbol<MpvCommandFn> =
            lib.get(b"mpv_command\0").expect("missing mpv_command");
        let mpv_terminate_destroy: libloading::Symbol<MpvTerminateDestroyFn> = lib
            .get(b"mpv_terminate_destroy\0")
            .expect("missing mpv_terminate_destroy");

        let mpv_render_context_create: libloading::Symbol<MpvRenderContextCreateFn> = lib
            .get(b"mpv_render_context_create\0")
            .expect("missing mpv_render_context_create");
        let mpv_render_context_set_update_callback: libloading::Symbol<
            MpvRenderContextSetUpdateCbFn,
        > = lib
            .get(b"mpv_render_context_set_update_callback\0")
            .expect("missing mpv_render_context_set_update_callback");
        let mpv_render_context_update: libloading::Symbol<MpvRenderContextUpdateFn> = lib
            .get(b"mpv_render_context_update\0")
            .expect("missing mpv_render_context_update");
        let mpv_render_context_render: libloading::Symbol<MpvRenderContextRenderFn> = lib
            .get(b"mpv_render_context_render\0")
            .expect("missing mpv_render_context_render");
        let mpv_render_context_report_swap: libloading::Symbol<MpvRenderContextReportSwapFn> = lib
            .get(b"mpv_render_context_report_swap\0")
            .expect("missing mpv_render_context_report_swap");
        let mpv_render_context_free: libloading::Symbol<MpvRenderContextFreeFn> = lib
            .get(b"mpv_render_context_free\0")
            .expect("missing mpv_render_context_free");

        let handle = mpv_create();
        assert!(!handle.is_null(), "mpv_create returned null");

        for (k, v) in [
            ("vo", "libmpv"),
            ("hwdec", "auto-copy"),
            ("vid", "auto"),
            ("ao", "null"),
            ("force-window", "no"),
            ("osc", "no"),
            ("osd-bar", "no"),
            ("keep-open", "yes"),
            ("config", "no"),
        ] {
            let ck = CString::new(k).unwrap();
            let cv = CString::new(v).unwrap();
            let rc = mpv_set_option_string(handle, ck.as_ptr(), cv.as_ptr());
            assert!(
                rc >= 0,
                "mpv_set_option_string({}={}) failed: {}",
                k,
                v,
                rc
            );
        }

        let init_rc = mpv_initialize(handle);
        assert!(init_rc >= 0, "mpv_initialize(vo=libmpv) failed: {}", init_rc);

        let mut rctx: *mut c_void = std::ptr::null_mut();
        let mut adv_control: c_int = 1;
        let create_params = [
            MpvRenderParam {
                param_type: MPV_RENDER_PARAM_API_TYPE,
                data: b"sw\0".as_ptr() as *mut c_void,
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
        let rc = mpv_render_context_create(&mut rctx, handle, create_params.as_ptr());
        assert!(
            rc >= 0 && !rctx.is_null(),
            "mpv_render_context_create(sw) failed: {}",
            rc
        );

        let wake = Arc::new(QaRenderWake {
            pending: Mutex::new(false),
            cvar: Condvar::new(),
            seen_callback: AtomicBool::new(false),
        });
        let cb_ptr = Arc::into_raw(Arc::clone(&wake));
        mpv_render_context_set_update_callback(rctx, Some(qa_mpv_update_cb), cb_ptr as *mut c_void);

        let render_bgra = |w: u32, h: u32| -> Vec<u8> {
            let stride = (w as usize) * 4;
            let mut buf = vec![0u8; stride * (h as usize)];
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
                    data: b"bgra\0".as_ptr() as *mut c_void,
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
            let rrc = mpv_render_context_render(rctx, params.as_ptr());
            assert!(
                rrc >= 0,
                "mpv_render_context_render({}x{}) failed: {}",
                w,
                h,
                rrc
            );
            mpv_render_context_report_swap(rctx);
            buf
        };

        let load_cmd = |url: &str| {
            let c_cmd = CString::new("loadfile").unwrap();
            let c_url = CString::new(url).unwrap();
            let args = [c_cmd.as_ptr(), c_url.as_ptr(), std::ptr::null()];
            let crc = mpv_command(handle, args.as_ptr());
            assert!(crc >= 0, "loadfile({}) failed: {}", url, crc);
        };

        // Step 1: Verify exact BGRA color channel ordering on #FF2040 (R=255, G=32, B=64)
        load_cmd("av://lavfi:color=c=0xFF2040:s=320x180:r=60:d=5");
        let color_deadline = Instant::now() + Duration::from_secs(5);
        let mut color_verified = false;
        while Instant::now() < color_deadline {
            {
                let mut guard = wake.pending.lock().unwrap();
                if !*guard {
                    let (g, _) = wake
                        .cvar
                        .wait_timeout(guard, Duration::from_millis(50))
                        .unwrap();
                    guard = g;
                }
                *guard = false;
            }
            let flags = mpv_render_context_update(rctx);
            if (flags & MPV_RENDER_UPDATE_FRAME) != 0 {
                let buf = render_bgra(640, 360);
                let center = ((180 * 640) + 320) * 4;
                let (b, g, r, a) = (
                    buf[center],
                    buf[center + 1],
                    buf[center + 2],
                    buf[center + 3],
                );
                if a == 255 {
                    assert!(
                        r >= 245 && g <= 42 && (54..=74).contains(&b),
                        "BGRA channel order mismatch for #FF2040 (possible R/B swap!): got B={b} G={g} R={r} A={a}"
                    );
                    color_verified = true;
                    break;
                }
            }
        }
        assert!(
            color_verified,
            "Timed out waiting for opaque BGRA color frame from mpv_render_context"
        );
        assert!(
            wake.seen_callback.load(Ordering::Acquire),
            "mpv_render_context_set_update_callback was never invoked"
        );

        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                win32_window_probe::count_visible_windows_for_current_process(),
                0,
                "Embedded vo=libmpv MUST spawn ZERO visible OS windows!"
            );
            assert!(
                !win32_window_probe::has_external_mpv_window(),
                "External 'mpv' OS popup window must NOT exist!"
            );
        }

        // Step 2: Stress 65+ rapid BGRA frames on live 60fps testsrc2 with mid-stream resize
        load_cmd("av://lavfi:testsrc2=size=640x360:rate=60:duration=10");
        let stress_deadline = Instant::now() + Duration::from_secs(8);
        let mut rendered_frames = 0usize;
        let mut opaque_frames = 0usize;
        while rendered_frames < 65 && Instant::now() < stress_deadline {
            {
                let mut guard = wake.pending.lock().unwrap();
                if !*guard {
                    let (g, _) = wake
                        .cvar
                        .wait_timeout(guard, Duration::from_millis(25))
                        .unwrap();
                    guard = g;
                }
                *guard = false;
            }
            let _ = mpv_render_context_update(rctx);
            let (w, h) = if (25..45).contains(&rendered_frames) {
                (800u32, 448u32)
            } else {
                (640u32, 360u32)
            };
            let buf = render_bgra(w, h);
            assert_eq!(buf.len(), (w as usize) * (h as usize) * 4);
            let center = (((h as usize) / 2) * (w as usize) + ((w as usize) / 2)) * 4;
            if buf[center + 3] == 255 {
                opaque_frames += 1;
            }
            rendered_frames += 1;
        }
        assert!(
            rendered_frames >= 65,
            "Expected at least 65 rapid mpv_render_context frames, got {}",
            rendered_frames
        );
        assert!(
            opaque_frames >= 40,
            "Expected >= 40 opaque live frames across 65 rapid renders, got {}",
            opaque_frames
        );

        #[cfg(target_os = "windows")]
        {
            assert_eq!(
                win32_window_probe::count_visible_windows_for_current_process(),
                0,
                "Embedded vo=libmpv spawned a stray visible OS window during 65-frame stress!"
            );
            assert!(
                !win32_window_probe::has_external_mpv_window(),
                "External 'mpv' OS window appeared during 65-frame stress!"
            );
        }

        // Step 3: Clean deterministic teardown (detach callback -> free render_ctx BEFORE terminate_destroy)
        mpv_render_context_set_update_callback(rctx, None, std::ptr::null_mut());
        mpv_render_context_free(rctx);
        drop(Arc::from_raw(cb_ptr));
        mpv_terminate_destroy(handle);
    }
}

#[test]
fn stremio_datastore_get_library_parity_and_datastore_put_serialization() {
    use api::stremio::{
        build_datastore_put_payload, format_stremio_episode_tag, parse_cloud_library_response,
        parse_stremio_video_id,
    };
    use core::library::{
        LibraryFilter, LibraryFilterTab, LibrarySort, LibraryStore, WatchStatus,
    };
    use serde_json::json;

    // Verify Stremio video_id parsing -> S4 E8
    assert_eq!(parse_stremio_video_id("tt16358384:4:8"), Some((4, 8)));
    assert_eq!(format_stremio_episode_tag(4, 8), "S4 E8");
    assert_eq!(parse_stremio_video_id("tt15239678"), None);

    // Seed an existing store containing:
    // - one previously synced Stremio item that will be marked removed:true, temp:false (must be cleaned up)
    // - one previously synced Stremio item with local rating/favorite that will be removed from cloud (must preserve local metadata)
    let mut store = LibraryStore::default();
    let initial_payload = json!({
        "result": [
            {
                "_id": "tt0111161",
                "name": "The Shawshank Redemption",
                "type": "movie",
                "removed": false,
                "temp": false,
                "_ctime": "2025-01-01T10:00:00Z",
                "_mtime": "2025-02-01T10:00:00Z",
                "state": {
                    "lastWatched": "2025-02-01T10:00:00Z",
                    "timeOffset": 0,
                    "duration": 8520000,
                    "timesWatched": 0,
                    "flaggedWatched": 0
                }
            },
            {
                "_id": "tt0068646",
                "name": "The Godfather",
                "type": "movie",
                "removed": false,
                "temp": false,
                "_ctime": "2025-01-02T10:00:00Z",
                "_mtime": "2025-02-02T10:00:00Z",
                "state": {
                    "timeOffset": 0,
                    "duration": 10500000,
                    "timesWatched": 1,
                    "flaggedWatched": 1
                }
            }
        ]
    });
    let initial_cloud =
        parse_cloud_library_response(&initial_payload).expect("parse initial cloud library");
    assert_eq!(initial_cloud.len(), 2);
    store.merge_cloud_items(&initial_cloud);
    // Attach local-only rating/favorite to The Godfather
    store.set_rating("tt0068646", "movie", "The Godfather", Some(10));
    store.toggle_favorite("tt0068646", "movie", "The Godfather", None, None);

    // Now simulate full Stremio datastoreGet sync covering every parity edge case:
    let datastore_get_json = json!({
        "result": [
            {
                "_id": "tt16358384",
                "name": "Tulsa King",
                "type": "series",
                "poster": "https://images.metahub.space/poster/medium/tt16358384/img",
                "posterShape": "poster",
                "removed": false,
                "temp": false,
                "_ctime": "2026-06-01T12:00:00Z",
                "_mtime": "2026-12-20T21:00:00Z",
                "state": {
                    "lastWatched": "2026-12-20T21:00:00Z",
                    "timeOffset": 1245000,
                    "duration": 2520000,
                    "timeWatched": 1245000,
                    "overallTimeWatched": 18000000,
                    "timesWatched": 0,
                    "flaggedWatched": 0,
                    "video_id": "tt16358384:4:8",
                    "watched": "tt16358384:4:7:eJxjYGBgAAAABAAB",
                    "noNotif": false
                }
            },
            {
                "_id": "tt15239678",
                "name": "Dune: Part Two",
                "type": "movie",
                "posterShape": "poster",
                "removed": true,
                "temp": true,
                "_ctime": "2026-12-22T18:00:00Z",
                "_mtime": "2026-12-22T18:30:00Z",
                "state": {
                    "lastWatched": "2026-12-22T18:30:00Z",
                    "timeOffset": 1800000,
                    "duration": 9974000,
                    "timeWatched": 1800000,
                    "overallTimeWatched": 1800000,
                    "timesWatched": 0,
                    "flaggedWatched": 0,
                    "video_id": "tt15239678",
                    "noNotif": false
                }
            },
            {
                "_id": "tt0816692",
                "name": "Interstellar",
                "type": "movie",
                "removed": false,
                "temp": false,
                "ctime": "2026-10-10T09:00:00Z",
                "mtime": "2026-12-10T19:00:00Z",
                "state": {
                    "lastWatched": "2026-12-10T19:00:00Z",
                    "timeOffset": 0,
                    "duration": 10140000,
                    "timesWatched": 1,
                    "flaggedWatched": 1
                }
            },
            {
                "_id": "tt0111161",
                "name": "The Shawshank Redemption",
                "type": "movie",
                "removed": true,
                "temp": false,
                "_ctime": "2025-01-01T10:00:00Z",
                "_mtime": "2026-12-21T00:00:00Z",
                "state": {
                    "timeOffset": 0,
                    "duration": 8520000,
                    "timesWatched": 0,
                    "flaggedWatched": 0
                }
            },
            {
                "_id": "tt0068646",
                "name": "The Godfather",
                "type": "movie",
                "removed": true,
                "temp": false,
                "_ctime": "2025-01-02T10:00:00Z",
                "_mtime": "2026-12-21T00:00:00Z",
                "state": {
                    "timeOffset": 0,
                    "duration": 10500000,
                    "timesWatched": 1,
                    "flaggedWatched": 1
                }
            }
        ]
    });

    let parsed =
        parse_cloud_library_response(&datastore_get_json).expect("parse datastoreGet payload");
    assert_eq!(parsed.len(), 5, "all 5 datastoreGet records must parse");

    let stats = store.merge_cloud_items(&parsed);
    assert!(stats.library_items >= 2, "expected saved library items");
    assert!(
        stats.continue_watching_items >= 1,
        "expected temp Continue Watching items"
    );
    assert!(
        stats.removed >= 1,
        "expected removed:true stale synced item cleanup"
    );

    // 1. Tulsa King: in Stremio library, S4 E8 parsed, watched bitfield & resume preserved
    let tulsa = store
        .get("tt16358384")
        .expect("Tulsa King must be synced into LibraryStore");
    assert!(tulsa.in_stremio_library);
    assert!(!tulsa.stremio_temp);
    assert_eq!(tulsa.last_season, Some(4));
    assert_eq!(tulsa.last_episode_num, Some(8));
    assert_eq!(tulsa.last_episode.as_deref(), Some("S4 E8"));
    assert_eq!(tulsa.stremio_video_id.as_deref(), Some("tt16358384:4:8"));
    assert_eq!(
        tulsa.stremio_watched_bitfield.as_deref(),
        Some("tt16358384:4:7:eJxjYGBgAAAABAAB")
    );
    assert!((tulsa.resume_position_sec - 1245.0).abs() < 0.5);
    assert_eq!(tulsa.status, Some(WatchStatus::Watching));

    // 2. Dune: Part Two (`removed: true, temp: true` with timeOffset > 0):
    //    NOT dropped, appears in ContinueWatching, NOT in StremioLibrary!
    let dune = store
        .get("tt15239678")
        .expect("temp Continue Watching entry must NOT be dropped");
    assert!(!dune.in_stremio_library);
    assert!(dune.stremio_temp);
    assert!(dune.is_continue_watching());

    let stremio_lib = store.list(&LibraryFilter {
        tab: LibraryFilterTab::StremioLibrary,
        sort: LibrarySort::LastWatchedDesc,
        ..Default::default()
    });
    let stremio_ids: Vec<&str> = stremio_lib.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        stremio_ids,
        vec!["tt16358384", "tt0816692"],
        "StremioLibrary must contain only !removed && !temp items sorted by lastWatched DESC"
    );

    let cw_list = store.list(&LibraryFilter {
        tab: LibraryFilterTab::ContinueWatching,
        sort: LibrarySort::LastWatchedDesc,
        ..Default::default()
    });
    let cw_ids: Vec<&str> = cw_list.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        cw_ids,
        vec!["tt15239678", "tt16358384"],
        "ContinueWatching must include temp Dune (Dec 22) ahead of Tulsa King (Dec 20)"
    );

    // 3. Stale removed:true without local metadata was removed; Godfather kept local metadata
    assert!(
        store.get("tt0111161").is_none(),
        "stale synced item with removed:true and no local metadata must be removed"
    );
    let godfather = store
        .get("tt0068646")
        .expect("item with local rating/favorite must survive cloud removal");
    assert!(!godfather.in_stremio_library);
    assert!(godfather.favorite);
    assert_eq!(godfather.rating, Some(10));

    // 4. AddedDesc sort matches Stremio _ctime order (Interstellar Oct 2026 > Tulsa King Jun 2026)
    let by_added = store.list(&LibraryFilter {
        tab: LibraryFilterTab::StremioLibrary,
        sort: LibrarySort::AddedDesc,
        ..Default::default()
    });
    let added_ids: Vec<&str> = by_added.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(added_ids, vec!["tt0816692", "tt16358384"]);

    // 5. Two-way datastorePut serialization fidelity
    let put_item = tulsa.to_cloud_put_item(false);
    let put_payload = build_datastore_put_payload("test-auth-key-123", &[put_item]);
    assert_eq!(put_payload["type"], "DatastorePut");
    assert_eq!(put_payload["authKey"], "test-auth-key-123");
    assert_eq!(put_payload["collection"], "libraryItem");
    let ch0 = &put_payload["changes"][0];
    assert_eq!(ch0["_id"], "tt16358384");
    assert_eq!(ch0["name"], "Tulsa King");
    assert_eq!(ch0["type"], "series");
    assert_eq!(ch0["removed"], false);
    assert_eq!(ch0["temp"], false);
    assert_eq!(ch0["posterShape"], "poster");
    assert!(ch0["_ctime"].as_str().is_some(), "_ctime must serialize");
    assert!(ch0["_mtime"].as_str().is_some(), "_mtime must serialize");
    assert_eq!(ch0["state"]["video_id"], "tt16358384:4:8");
    assert_eq!(ch0["state"]["timeOffset"], 1245000);
    assert_eq!(ch0["state"]["duration"], 2520000);
    assert_eq!(ch0["state"]["watched"], "tt16358384:4:7:eJxjYGBgAAAABAAB");
}

#[test]
fn addon_manifest_catalogs_and_multi_filter_discovery_with_random_pick() {
    use api::stremio::{
        filter_and_sort_metas, parse_manifest_to_addon, pick_random_recommendation,
        DiscoverFilter, DiscoverSort, DiscoverYearRange, MetaSummary, StremioSession,
    };
    use serde_json::json;

    // 1. Parse third-party catalog addon manifest with browsable + search-only catalogs
    let manifest = json!({
        "id": "org.aether.cybercatalog",
        "name": "CyberCatalog",
        "version": "1.2.0",
        "description": "Curated Sci-Fi & Cinema lists",
        "resources": ["catalog", "meta"],
        "types": ["movie", "series"],
        "catalogs": [
            {
                "id": "cyber_top",
                "type": "movie",
                "name": "Cyber Top Movies",
                "extra": [
                    { "name": "genre", "options": ["Sci-Fi", "Thriller", "Drama"] },
                    { "name": "skip" }
                ]
            },
            {
                "id": "cyber_search_only",
                "type": "movie",
                "name": "Search Only",
                "extra": [
                    { "name": "search", "isRequired": true }
                ]
            },
            {
                "id": "cyber_series",
                "type": "series",
                "name": "Cyber Series",
                "extra": [
                    { "name": "search" },
                    { "name": "skip" }
                ]
            }
        ]
    });

    let addon = parse_manifest_to_addon(
        &manifest,
        "https://cyber.example.com/manifest.json",
        false,
    )
    .expect("manifest.catalogs must parse");
    assert_eq!(addon.catalogs.len(), 3);
    assert!(addon.supports_catalog());
    assert!(addon.supports_search_catalog());

    let browsable = addon.browsable_catalogs();
    assert_eq!(
        browsable.len(),
        2,
        "search-only required-extra catalog must be excluded from browsable catalogs"
    );
    assert_eq!(browsable[0].id, "cyber_top");
    assert_eq!(browsable[0].genres, vec!["Sci-Fi", "Thriller", "Drama"]);
    assert!(browsable[0].supports_skip);

    let mut session = StremioSession::guest();
    session.add_or_update_addon(addon);
    let movie_catalogs = session.discoverable_catalogs(Some("movie"));
    assert!(
        movie_catalogs.iter().any(|c| c.is_cinemeta && c.catalog.id == "imdbRating"),
        "Cinemeta imdbRating catalog must be discoverable"
    );
    assert!(
        movie_catalogs
            .iter()
            .any(|c| !c.is_cinemeta && c.addon_id == "org.aether.cybercatalog" && c.catalog.id == "cyber_top"),
        "Third-party browsable catalog must be exposed in StremioSession::discoverable_catalogs"
    );
    assert!(
        !movie_catalogs.iter().any(|c| c.catalog.id == "cyber_search_only"),
        "Required-extra search-only catalog must NOT appear in discoverable_catalogs"
    );

    // 2. Multi-dimensional Discovery filter + hide_completed + sort + random_pick
    let mk = |id: &str, name: &str, year: &str, imdb: &str, genres: &[&str]| MetaSummary {
        id: id.to_string(),
        media_type: "movie".to_string(),
        name: name.to_string(),
        poster: None,
        background: None,
        logo: None,
        description: None,
        release_info: Some(year.to_string()),
        imdb_rating: Some(imdb.to_string()),
        genres: genres.iter().map(|s| (*s).to_string()).collect(),
        runtime: None,
    };

    let pool = vec![
        mk("tt15239678", "Dune: Part Two", "2024", "8.5", &["Sci-Fi", "Action"]),
        mk("tt9900001", "Neon Horizon", "2025", "8.2", &["Sci-Fi", "Thriller"]),
        mk("tt9900002", "Solar Drift", "2026", "7.4", &["Sci-Fi"]),
        mk("tt0816692", "Interstellar", "2014", "8.7", &["Sci-Fi", "Drama"]),
        mk("tt0083658", "Blade Runner", "1982", "8.1", &["Sci-Fi", "Thriller"]),
    ];

    let mut completed = HashSet::new();
    completed.insert("tt0816692".to_string());

    // Year + min_imdb + hide_completed + ImdbDesc
    let recent_high = filter_and_sort_metas(
        &pool,
        &DiscoverFilter {
            year_range: DiscoverYearRange::Recent2025_2026,
            min_imdb: Some(8.0),
            hide_completed: true,
            sort: DiscoverSort::ImdbDesc,
            ..Default::default()
        },
        Some(&completed),
    );
    assert_eq!(recent_high.len(), 1);
    assert_eq!(recent_high[0].id, "tt9900001");

    // All years + min_imdb 8.0 + hide_completed -> Interstellar excluded, sorted by IMDb DESC
    let all_unwatched_8plus = filter_and_sort_metas(
        &pool,
        &DiscoverFilter {
            min_imdb: Some(8.0),
            hide_completed: true,
            sort: DiscoverSort::ImdbDesc,
            ..Default::default()
        },
        Some(&completed),
    );
    let ids: Vec<&str> = all_unwatched_8plus.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["tt15239678", "tt9900001", "tt0083658"]);

    // Classics filter + TitleAsc
    let classics = filter_and_sort_metas(
        &pool,
        &DiscoverFilter {
            year_range: DiscoverYearRange::Classics,
            sort: DiscoverSort::TitleAsc,
            ..Default::default()
        },
        None,
    );
    assert_eq!(classics.len(), 1);
    assert_eq!(classics[0].id, "tt0083658");

    // Random pick excludes completed items across seeds
    for seed in 0..16u64 {
        let pick = pick_random_recommendation(&pool, &completed, seed)
            .expect("random pick must return an unwatched recommendation");
        assert_ne!(
            pick.id, "tt0816692",
            "random_pick should exclude completed titles when unwatched candidates exist"
        );
    }
}

#[cfg(target_os = "windows")]
#[test]
fn live_gpu_shader_compilation_active_execution_and_fps_stability() {
    let _guard = QA_MPV_WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use player::shaders::{
        discover_shader_files, ensure_bundled_shaders, format_mpv_shader_list,
        parse_active_shader_names, ShaderProfile, SHADER_ANIME_CRISP_NAME,
        SHADER_CAS_SHARPEN_NAME, SHADER_CINEMA_CLARITY_NAME,
    };
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    let dll_path = find_libmpv_dll()
        .expect("libmpv-2.dll must be present on Windows for real GPU shader verification");
    let bundled = ensure_bundled_shaders().expect("materialize bundled GLSL shaders");
    assert!(bundled.cas_sharpen.is_file());
    assert!(bundled.cinema_clarity.is_file());
    assert!(bundled.anime_crisp.is_file());

    // Minimal hidden/borderless WS_POPUP | WS_EX_TOOLWINDOW Win32 host HWND for real D3D11 vo=gpu-next
    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            hwnd_parent: *mut c_void,
            h_menu: *mut c_void,
            h_instance: *mut c_void,
            lp_param: *mut c_void,
        ) -> *mut c_void;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            hwnd_insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
        fn GetWindowLongW(hwnd: *mut c_void, n_index: i32) -> i32;
    }

    unsafe extern "system" fn qa_host_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    const WS_POPUP: u32 = 0x8000_0000;
    const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
    const WS_CLIPCHILDREN: u32 = 0x0200_0000;
    const WS_CAPTION: i32 = 0x00C0_0000;
    const WS_EX_TRANSPARENT: u32 = 0x0000_0020;
    const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
    const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
    const SW_SHOWNOACTIVATE: i32 = 4;
    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;

    // libmpv C ABI declarations
    const MPV_EVENT_NONE: c_int = 0;
    const MPV_EVENT_LOG_MESSAGE: c_int = 2;
    const MPV_FORMAT_DOUBLE: c_int = 5;

    #[repr(C)]
    struct MpvEvent {
        event_id: c_int,
        error: c_int,
        reply_userdata: u64,
        data: *mut c_void,
    }

    #[repr(C)]
    struct MpvLogMsg {
        prefix: *const c_char,
        level: *const c_char,
        text: *const c_char,
        log_level: c_int,
    }

    type MpvCreateFn = unsafe extern "C" fn() -> *mut c_void;
    type MpvSetOptionStringFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type MpvSetPropertyStringFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type MpvGetPropertyStringFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
    type MpvGetPropertyFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
    type MpvRequestLogMessagesFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
    type MpvInitializeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type MpvCommandFn = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
    type MpvWaitEventFn = unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent;
    type MpvFreeFn = unsafe extern "C" fn(*mut c_void);
    type MpvTerminateDestroyFn = unsafe extern "C" fn(*mut c_void);

    unsafe {
        let class_name: Vec<u16> = "AetherQaGpuHost\0".encode_utf16().collect();
        let hinst = GetModuleHandleW(null());
        let wc = WndClassExW {
            cb_size: size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(qa_host_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: null_mut(),
            h_cursor: null_mut(),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: class_name.as_ptr(),
            h_icon_sm: null_mut(),
        };
        let _ = RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class_name.as_ptr(),
            null(),
            WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            40,
            40,
            1280,
            720,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        );
        assert!(!hwnd.is_null(), "failed to create borderless Win32 GPU host HWND");
        // Place at HWND_BOTTOM (1) with SWP_NOACTIVATE | SWP_SHOWWINDOW on primary monitor so DXGI swapchain binds real output
        let _ = SetWindowPos(hwnd, 1isize as *mut c_void, 40, 40, 1280, 720, 0x0010 | 0x0040);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let style = GetWindowLongW(hwnd, GWL_STYLE);
        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        assert_eq!(style & WS_CAPTION, 0, "GPU host HWND must have ZERO titlebar");
        assert_ne!(
            ex_style & (WS_EX_TOOLWINDOW as i32),
            0,
            "GPU host HWND must be WS_EX_TOOLWINDOW (zero taskbar / Alt-Tab entry)"
        );

        let lib = libloading::Library::new(&dll_path)
            .unwrap_or_else(|e| panic!("Failed to load {}: {}", dll_path.display(), e));
        let mpv_create: libloading::Symbol<MpvCreateFn> = lib.get(b"mpv_create\0").unwrap();
        let mpv_set_option_string: libloading::Symbol<MpvSetOptionStringFn> =
            lib.get(b"mpv_set_option_string\0").unwrap();
        let mpv_set_property_string: libloading::Symbol<MpvSetPropertyStringFn> =
            lib.get(b"mpv_set_property_string\0").unwrap();
        let mpv_get_property_string: libloading::Symbol<MpvGetPropertyStringFn> =
            lib.get(b"mpv_get_property_string\0").unwrap();
        let mpv_get_property: libloading::Symbol<MpvGetPropertyFn> =
            lib.get(b"mpv_get_property\0").unwrap();
        let mpv_request_log_messages: libloading::Symbol<MpvRequestLogMessagesFn> =
            lib.get(b"mpv_request_log_messages\0").unwrap();
        let mpv_initialize: libloading::Symbol<MpvInitializeFn> =
            lib.get(b"mpv_initialize\0").unwrap();
        let mpv_command: libloading::Symbol<MpvCommandFn> = lib.get(b"mpv_command\0").unwrap();
        let mpv_wait_event: libloading::Symbol<MpvWaitEventFn> =
            lib.get(b"mpv_wait_event\0").unwrap();
        let mpv_free: libloading::Symbol<MpvFreeFn> = lib.get(b"mpv_free\0").unwrap();
        let mpv_terminate_destroy: libloading::Symbol<MpvTerminateDestroyFn> =
            lib.get(b"mpv_terminate_destroy\0").unwrap();

        let handle = mpv_create();
        assert!(!handle.is_null(), "mpv_create returned null");
        let _ = mpv_request_log_messages(handle, b"warn\0".as_ptr() as *const c_char);

        let wid_str = (hwnd as isize).to_string();
        for (k, v) in [
            ("vo", "gpu-next"),
            ("gpu-api", "d3d11"),
            ("hwdec", "d3d11va,auto-safe"),
            ("wid", wid_str.as_str()),
            ("force-window", "yes"),
            ("d3d11-flip", "yes"),
            ("osc", "no"),
            ("osd-bar", "no"),
            ("osd-level", "0"),
            ("ao", "null"),
            ("keep-open", "yes"),
            ("config", "no"),
        ] {
            let ck = CString::new(k).unwrap();
            let cv = CString::new(v).unwrap();
            let rc = mpv_set_option_string(handle, ck.as_ptr(), cv.as_ptr());
            assert!(rc >= 0, "mpv_set_option_string({k}={v}) failed: {rc}");
        }

        let init_rc = mpv_initialize(handle);
        assert!(init_rc >= 0, "mpv_initialize(vo=gpu-next,d3d11) failed: {init_rc}");

        let get_str = |name: &str| -> Option<String> {
            let cname = CString::new(name).unwrap();
            let ptr = mpv_get_property_string(handle, cname.as_ptr());
            if ptr.is_null() {
                None
            } else {
                let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
                mpv_free(ptr as *mut c_void);
                Some(s)
            }
        };

        let get_f64 = |name: &str| -> Option<f64> {
            let cname = CString::new(name).unwrap();
            let mut val = 0.0f64;
            let rc = mpv_get_property(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut val as *mut f64 as *mut c_void,
            );
            if rc >= 0 && val.is_finite() {
                Some(val)
            } else {
                None
            }
        };

        let set_prop = |name: &str, val: &str| {
            let ck = CString::new(name).unwrap();
            let cv = CString::new(val).unwrap();
            let rc = mpv_set_property_string(handle, ck.as_ptr(), cv.as_ptr());
            assert!(rc >= 0, "mpv_set_property_string({name}={val}) failed: {rc}");
        };

        let mut shader_errors: Vec<String> = Vec::new();
        let mut drain_events = |duration: Duration| -> Vec<f64> {
            let end = Instant::now() + duration;
            let mut fps_samples = Vec::new();
            let mut next_sample = Instant::now() + Duration::from_millis(200);
            while Instant::now() < end {
                let ev = mpv_wait_event(handle, 0.03);
                if !ev.is_null() {
                    let ev_ref = &*ev;
                    if ev_ref.event_id == MPV_EVENT_LOG_MESSAGE && !ev_ref.data.is_null() {
                        let log_msg = &*(ev_ref.data as *const MpvLogMsg);
                        let prefix = if log_msg.prefix.is_null() {
                            String::new()
                        } else {
                            CStr::from_ptr(log_msg.prefix).to_string_lossy().into_owned()
                        };
                        let level = if log_msg.level.is_null() {
                            String::new()
                        } else {
                            CStr::from_ptr(log_msg.level).to_string_lossy().into_owned()
                        };
                        let text = if log_msg.text.is_null() {
                            String::new()
                        } else {
                            CStr::from_ptr(log_msg.text).to_string_lossy().trim().to_string()
                        };
                        let lower = text.to_ascii_lowercase();
                        let is_shader_err = (level == "error" || level == "fatal")
                            && (lower.contains("shader")
                                || lower.contains("glsl")
                                || lower.contains("hook")
                                || lower.contains("spirv")
                                || lower.contains("libplacebo")
                                || prefix.contains("vo/gpu"));
                        if is_shader_err {
                            shader_errors.push(format!("[{prefix}/{level}] {text}"));
                        }
                    } else if ev_ref.event_id == MPV_EVENT_NONE {
                        // idle tick
                    }
                }
                if Instant::now() >= next_sample {
                    if let Some(fps) = get_f64("estimated-vf-fps").filter(|f| *f > 1.0) {
                        fps_samples.push(fps);
                    }
                    next_sample = Instant::now() + Duration::from_millis(120);
                }
            }
            fps_samples
        };

        // Load real 1080p @ 60fps test stream into D3D11 GPU pipeline
        let c_cmd = CString::new("loadfile").unwrap();
        let c_url = CString::new("av://lavfi:testsrc2=size=1920x1080:rate=60:duration=25").unwrap();
        let args = [c_cmd.as_ptr(), c_url.as_ptr(), null()];
        assert!(mpv_command(handle, args.as_ptr()) >= 0, "loadfile failed");

        // Warm up GPU VO & measure baseline Off FPS
        let _ = drain_events(Duration::from_millis(700));
        let active_vo = get_str("current-vo").unwrap_or_default();
        assert!(
            active_vo == "gpu-next" || active_vo == "gpu",
            "Expected active GPU VO (gpu-next/gpu), got '{active_vo}'"
        );
        assert!(
            !win32_window_probe::has_external_mpv_window(),
            "External 'mpv' OS window must NOT exist during GPU shader playback!"
        );

        let off_samples = drain_events(Duration::from_millis(900));
        assert!(
            !off_samples.is_empty(),
            "Expected live estimated-vf-fps samples during baseline playback"
        );
        let baseline_fps = off_samples.iter().copied().sum::<f64>() / off_samples.len() as f64;
        assert!(
            baseline_fps >= 45.0,
            "Baseline 1080p60 GPU FPS unexpectedly low: {baseline_fps:.2} fps"
        );

        // Test CinemaClarity, AnimeCrisp, and Fast1080p live on GPU
        let profiles = [
            (
                ShaderProfile::CinemaClarity,
                "spline36",
                "yes",
                vec![SHADER_CAS_SHARPEN_NAME, SHADER_CINEMA_CLARITY_NAME],
            ),
            (
                ShaderProfile::AnimeCrisp,
                "spline36",
                "yes",
                vec![SHADER_ANIME_CRISP_NAME, SHADER_CAS_SHARPEN_NAME],
            ),
            (
                ShaderProfile::Fast1080p,
                "bilinear",
                "no",
                vec![SHADER_CAS_SHARPEN_NAME],
            ),
        ];

        for (profile, scale, deband, expected_names) in profiles {
            let shader_files = discover_shader_files(profile);
            let shader_list = format_mpv_shader_list(&shader_files);
            set_prop("scale", scale);
            set_prop("deband", deband);
            set_prop("glsl-shaders", &shader_list);

            // Allow shader compile + warm-up, then measure FPS
            let _ = drain_events(Duration::from_millis(350));
            let samples = drain_events(Duration::from_millis(900));
            assert!(
                !samples.is_empty(),
                "No FPS samples recorded for shader profile {:?}",
                profile
            );
            let avg_fps = samples.iter().copied().sum::<f64>() / samples.len() as f64;
            let raw_active = get_str("glsl-shaders");
            let active_names = parse_active_shader_names(raw_active.as_deref());
            let expected: Vec<String> = expected_names.iter().map(|s| (*s).to_string()).collect();
            assert_eq!(
                active_names, expected,
                "Active libmpv glsl-shaders mismatch for {:?}",
                profile
            );
            assert!(
                avg_fps >= 45.0 && avg_fps >= baseline_fps * 0.80,
                "GPU FPS collapsed on {:?}: {avg_fps:.2} fps vs baseline {baseline_fps:.2} fps",
                profile
            );
        }

        assert!(
            shader_errors.is_empty(),
            "libmpv reported GLSL shader compile/runtime errors:\n{}",
            shader_errors.join("\n")
        );

        mpv_terminate_destroy(handle);
        DestroyWindow(hwnd);
    }
}

#[test]
fn cinemeta_trailer_parsing_ranking_and_cache_integration() {
    use api::stremio::{parse_cinemeta_trailers, MetaDetail};
    use api::trailer::{
        best_trailer_watch_url, get_cached_trailer, resolve_trailer_stream,
        select_best_imdb_trailer, youtube_watch_url,
    };
    use serde_json::json;

    // 1. Parse and deduplicate both `meta.trailers` and `meta.trailerStreams`
    let raw_meta = json!({
        "trailers": [
            { "source": "U2Qp5pL3ovA", "type": "Trailer" },
            { "source": "https://youtu.be/_YUzQa_1RCE?si=test", "type": "Teaser" }
        ],
        "trailerStreams": [
            { "title": "Dune: Part Two | Official Trailer", "ytId": "U2Qp5pL3ovA" },
            { "title": "Dune: Part Two | Trailer 3", "ytId": "Way9Dexny3w" }
        ]
    });
    let parsed = parse_cinemeta_trailers(&raw_meta);
    assert_eq!(parsed.len(), 3, "must merge & deduplicate trailers + trailerStreams");
    assert_eq!(parsed[0].source, "U2Qp5pL3ovA");
    assert_eq!(
        parsed[0].title.as_deref(),
        Some("Dune: Part Two | Official Trailer"),
        "trailerStreams title should enrich matching trailers entry"
    );
    assert_eq!(parsed[1].source, "_YUzQa_1RCE");
    assert_eq!(parsed[2].source, "Way9Dexny3w");

    let detail = MetaDetail {
        id: "tt15239678".to_string(),
        media_type: "movie".to_string(),
        name: "Dune: Part Two".to_string(),
        poster: None,
        background: None,
        logo: None,
        description: None,
        release_info: Some("2024".to_string()),
        year: Some("2024".to_string()),
        imdb_rating: Some("8.5".to_string()),
        runtime: Some("166 min".to_string()),
        awards: None,
        country: None,
        genres: vec!["Sci-Fi".to_string()],
        director: vec![],
        writer: Vec::new(),
        cast: vec![],
        trailer_yt_id: Some("U2Qp5pL3ovA".to_string()),
        trailers: parsed,
        seasons: vec![],
        episodes: vec![],
    };
    assert!(detail.has_resolvable_trailer());
    assert_eq!(
        detail.trailer_yt_ids(),
        vec!["U2Qp5pL3ovA", "_YUzQa_1RCE", "Way9Dexny3w"]
    );
    assert_eq!(
        youtube_watch_url("U2Qp5pL3ovA"),
        "https://www.youtube.com/watch?v=U2Qp5pL3ovA"
    );
    assert_eq!(
        best_trailer_watch_url("tt15239678", &[], "Dune: Part Two"),
        "https://www.imdb.com/title/tt15239678/videogallery/"
    );

    // 2. Smart IMDb trailer ranking skips short TV spots & selects 1080p MP4 over WebM/720p
    let imdb_payload = json!({
        "data": {
            "title": {
                "id": "tt16358384",
                "titleText": { "text": "Tulsa King" },
                "primaryVideos": {
                    "edges": [
                        {
                            "node": {
                                "id": "vi10001",
                                "name": { "value": "Now Streaming" },
                                "runtime": { "value": 16 },
                                "contentType": { "displayName": { "value": "Trailer" } },
                                "playbackURLs": [
                                    {
                                        "videoDefinition": "DEF_1080p",
                                        "videoMimeType": "MP4",
                                        "url": "https://imdb-video.media-imdb.com/spot.mp4"
                                    }
                                ]
                            }
                        },
                        {
                            "node": {
                                "id": "vi10002",
                                "name": { "value": "Official Trailer - Season 3" },
                                "runtime": { "value": 109 },
                                "contentType": { "displayName": { "value": "Trailer" } },
                                "playbackURLs": [
                                    {
                                        "videoDefinition": "DEF_1080p",
                                        "videoMimeType": "WEBM",
                                        "url": "https://imdb-video.media-imdb.com/tulsa.webm"
                                    },
                                    {
                                        "videoDefinition": "DEF_1080p",
                                        "videoMimeType": "MP4",
                                        "url": "https://imdb-video.media-imdb.com/tulsa-1080.mp4"
                                    }
                                ]
                            }
                        }
                    ]
                }
            }
        }
    });
    let best = select_best_imdb_trailer(
        &imdb_payload,
        "tt16358384",
        &["aaQSScwZPbA".to_string()],
        "Tulsa King",
    )
    .expect("must pick official 1080p MP4 trailer");
    assert_eq!(best.stream_url, "https://imdb-video.media-imdb.com/tulsa-1080.mp4");
    assert_eq!(best.source_label, "IMDb · 1080p MP4");

    // 3. Direct MP4 pass-through + in-memory trailer cache round-trip (isolated unique key)
    let direct_url = "https://cdn.example.com/qa-integration-dune-trailer.mp4".to_string();
    let resolved = tokio_runtime()
        .block_on(resolve_trailer_stream(
            "qa-integration-direct-9999",
            std::slice::from_ref(&direct_url),
            "Dune: Part Two",
        ))
        .expect("direct MP4 pass-through must succeed");
    assert_eq!(resolved.stream_url, direct_url);
    assert_eq!(resolved.source_label, "Addon · MP4");
    let cached = get_cached_trailer(
        "qa-integration-direct-9999",
        std::slice::from_ref(&direct_url),
    )
    .expect("resolved trailer must be cached in memory");
    assert_eq!(cached.stream_url, direct_url);
}

#[cfg(target_os = "windows")]
#[test]
fn live_trailer_resolution_and_libmpv_d3d11_playback_dune_and_tulsa_king() {
    let _guard = QA_MPV_WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use api::trailer::resolve_trailer_stream;
    use std::mem::size_of;
    use std::ptr::{null, null_mut};

    let rt = tokio_runtime();
    let resolved_streams = rt.block_on(async {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("libmpv")
            .build()
            .expect("qa reqwest client");

        let mut out = Vec::new();
        for (imdb_id, yt_id, title) in [
            ("tt15239678", "U2Qp5pL3ovA", "Dune: Part Two"),
            ("tt16358384", "aaQSScwZPbA", "Tulsa King"),
        ] {
            let resolved = resolve_trailer_stream(imdb_id, &[yt_id.to_string()], title)
                .await
                .unwrap_or_else(|e| panic!("Live resolve_trailer_stream failed for {imdb_id}: {e}"));
            assert!(
                resolved.stream_url.starts_with("https://"),
                "Expected HTTPS stream URL for {imdb_id}, got {}",
                resolved.stream_url
            );
            assert!(
                resolved.source_label.contains("IMDb"),
                "Expected IMDb source label for {imdb_id}, got {}",
                resolved.source_label
            );

            // Verify instant in-memory cache hit
            let cache_t0 = Instant::now();
            let cached = resolve_trailer_stream(imdb_id, &[yt_id.to_string()], title)
                .await
                .expect("cached resolve_trailer_stream should succeed");
            assert_eq!(cached.stream_url, resolved.stream_url);
            assert!(
                cache_t0.elapsed() < Duration::from_millis(25),
                "Cached trailer lookup took too long: {:?}",
                cache_t0.elapsed()
            );

            // Verify real playable HTTP 200 (HEAD) & HTTP 206 (Range bytes=0-65535) with bare libmpv UA
            let head_resp = http
                .head(&resolved.stream_url)
                .send()
                .await
                .unwrap_or_else(|e| panic!("HEAD failed for {imdb_id}: {e}"));
            assert!(
                head_resp.status().is_success(),
                "Expected HTTP 200 HEAD for {imdb_id}, got {}",
                head_resp.status()
            );
            let range_resp = http
                .get(&resolved.stream_url)
                .header(reqwest::header::RANGE, "bytes=0-65535")
                .send()
                .await
                .unwrap_or_else(|e| panic!("Range GET failed for {imdb_id}: {e}"));
            let range_status = range_resp.status();
            let content_type = range_resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_ascii_lowercase();
            let bytes = range_resp
                .bytes()
                .await
                .expect("read trailer range bytes");
            assert!(
                range_status.is_success(),
                "Expected HTTP 200/206 Range GET for {imdb_id}, got {range_status}"
            );
            assert!(
                content_type.contains("video/")
                    || content_type.contains("mpegurl")
                    || content_type.contains("octet-stream"),
                "Unexpected trailer content-type '{content_type}' for {imdb_id}"
            );
            assert!(
                bytes.len() >= 1024,
                "Expected >=1KB video bytes for {imdb_id}, got {}",
                bytes.len()
            );

            out.push((imdb_id, resolved));
        }
        out
    });

    // Prove live playback of BOTH resolved trailers inside libmpv (vo=gpu-next D3D11)
    let dll_path = find_libmpv_dll()
        .expect("libmpv-2.dll must be present on Windows for live trailer playback verification");

    #[repr(C)]
    struct WndClassExW {
        cb_size: u32,
        style: u32,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(*mut c_void, u32, usize, isize) -> isize>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: *mut c_void,
        h_icon: *mut c_void,
        h_cursor: *mut c_void,
        hbr_background: *mut c_void,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: *mut c_void,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WndClassExW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            hwnd_parent: *mut c_void,
            h_menu: *mut c_void,
            h_instance: *mut c_void,
            lp_param: *mut c_void,
        ) -> *mut c_void;
        fn DefWindowProcW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
        fn SetWindowPos(
            hwnd: *mut c_void,
            hwnd_insert_after: *mut c_void,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> i32;
    }

    unsafe extern "system" fn qa_trailer_wnd_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    const MPV_FORMAT_INT64: c_int = 4;
    const MPV_FORMAT_DOUBLE: c_int = 5;

    #[repr(C)]
    struct MpvEvent {
        event_id: c_int,
        error: c_int,
        reply_userdata: u64,
        data: *mut c_void,
    }

    type MpvCreateFn = unsafe extern "C" fn() -> *mut c_void;
    type MpvSetOptionStringFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int;
    type MpvGetPropertyStringFn = unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char;
    type MpvGetPropertyFn =
        unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut c_void) -> c_int;
    type MpvInitializeFn = unsafe extern "C" fn(*mut c_void) -> c_int;
    type MpvCommandFn = unsafe extern "C" fn(*mut c_void, *const *const c_char) -> c_int;
    type MpvWaitEventFn = unsafe extern "C" fn(*mut c_void, f64) -> *mut MpvEvent;
    type MpvFreeFn = unsafe extern "C" fn(*mut c_void);
    type MpvTerminateDestroyFn = unsafe extern "C" fn(*mut c_void);

    unsafe {
        let class_name: Vec<u16> = "AetherQaTrailerHost\0".encode_utf16().collect();
        let hinst = GetModuleHandleW(null());
        let wc = WndClassExW {
            cb_size: size_of::<WndClassExW>() as u32,
            style: 0,
            lpfn_wnd_proc: Some(qa_trailer_wnd_proc),
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: null_mut(),
            h_cursor: null_mut(),
            hbr_background: null_mut(),
            lpsz_menu_name: null(),
            lpsz_class_name: class_name.as_ptr(),
            h_icon_sm: null_mut(),
        };
        let _ = RegisterClassExW(&wc);

        let hwnd = CreateWindowExW(
            0x0000_0080 | 0x0800_0000 | 0x0000_0020,
            class_name.as_ptr(),
            null(),
            0x8000_0000 | 0x0400_0000 | 0x0200_0000,
            40,
            40,
            1280,
            720,
            null_mut(),
            null_mut(),
            hinst,
            null_mut(),
        );
        assert!(!hwnd.is_null(), "failed to create Win32 trailer host HWND");
        let _ = SetWindowPos(hwnd, 1isize as *mut c_void, 40, 40, 1280, 720, 0x0010 | 0x0040);
        ShowWindow(hwnd, 4);

        let lib = libloading::Library::new(&dll_path)
            .unwrap_or_else(|e| panic!("Failed to load {}: {}", dll_path.display(), e));
        let mpv_create: libloading::Symbol<MpvCreateFn> = lib.get(b"mpv_create\0").unwrap();
        let mpv_set_option_string: libloading::Symbol<MpvSetOptionStringFn> =
            lib.get(b"mpv_set_option_string\0").unwrap();
        let mpv_get_property_string: libloading::Symbol<MpvGetPropertyStringFn> =
            lib.get(b"mpv_get_property_string\0").unwrap();
        let mpv_get_property: libloading::Symbol<MpvGetPropertyFn> =
            lib.get(b"mpv_get_property\0").unwrap();
        let mpv_initialize: libloading::Symbol<MpvInitializeFn> =
            lib.get(b"mpv_initialize\0").unwrap();
        let mpv_command: libloading::Symbol<MpvCommandFn> = lib.get(b"mpv_command\0").unwrap();
        let mpv_wait_event: libloading::Symbol<MpvWaitEventFn> =
            lib.get(b"mpv_wait_event\0").unwrap();
        let mpv_free: libloading::Symbol<MpvFreeFn> = lib.get(b"mpv_free\0").unwrap();
        let mpv_terminate_destroy: libloading::Symbol<MpvTerminateDestroyFn> =
            lib.get(b"mpv_terminate_destroy\0").unwrap();

        let handle = mpv_create();
        assert!(!handle.is_null());
        let wid_str = (hwnd as isize).to_string();
        for (k, v) in [
            ("vo", "gpu-next"),
            ("gpu-api", "d3d11"),
            ("hwdec", "d3d11va,auto-safe"),
            ("wid", wid_str.as_str()),
            ("force-window", "yes"),
            ("d3d11-flip", "yes"),
            ("osc", "no"),
            ("osd-bar", "no"),
            ("ao", "null"),
            ("keep-open", "yes"),
            ("config", "no"),
        ] {
            let ck = CString::new(k).unwrap();
            let cv = CString::new(v).unwrap();
            assert!(mpv_set_option_string(handle, ck.as_ptr(), cv.as_ptr()) >= 0);
        }
        assert!(mpv_initialize(handle) >= 0, "mpv_initialize failed");

        let get_str = |name: &str| -> Option<String> {
            let cname = CString::new(name).unwrap();
            let ptr = mpv_get_property_string(handle, cname.as_ptr());
            if ptr.is_null() {
                None
            } else {
                let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
                mpv_free(ptr as *mut c_void);
                Some(s)
            }
        };
        let get_i64 = |name: &str| -> Option<i64> {
            let cname = CString::new(name).unwrap();
            let mut val = 0i64;
            let rc = mpv_get_property(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_INT64,
                &mut val as *mut i64 as *mut c_void,
            );
            (rc >= 0).then_some(val)
        };
        let get_f64 = |name: &str| -> Option<f64> {
            let cname = CString::new(name).unwrap();
            let mut val = 0.0f64;
            let rc = mpv_get_property(
                handle,
                cname.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut val as *mut f64 as *mut c_void,
            );
            (rc >= 0 && val.is_finite()).then_some(val)
        };

        for (imdb_id, resolved) in &resolved_streams {
            let c_cmd = CString::new("loadfile").unwrap();
            let c_url = CString::new(resolved.stream_url.as_str()).unwrap();
            let args = [c_cmd.as_ptr(), c_url.as_ptr(), null()];
            assert!(
                mpv_command(handle, args.as_ptr()) >= 0,
                "loadfile failed for {imdb_id}"
            );

            let deadline = Instant::now() + Duration::from_secs(10);
            let mut decoded = false;
            while Instant::now() < deadline {
                let _ = mpv_wait_event(handle, 0.04);
                let w = get_i64("width").unwrap_or(0);
                let h = get_i64("height").unwrap_or(0);
                let pos = get_f64("time-pos").unwrap_or(0.0);
                let vo = get_str("current-vo").unwrap_or_default();
                if w >= 640 && h >= 360 && pos > 0.05 && (vo == "gpu-next" || vo == "gpu") {
                    decoded = true;
                    break;
                }
            }
            assert!(
                decoded,
                "Live libmpv vo=gpu-next D3D11 did not decode & advance frames for {imdb_id} ({})",
                resolved.title
            );
            assert!(
                !win32_window_probe::has_external_mpv_window(),
                "External 'mpv' OS window appeared while playing live trailer {imdb_id}!"
            );
        }

        mpv_terminate_destroy(handle);
        DestroyWindow(hwnd);
    }
}

#[test]
fn turkish_detection_cache_roundtrip_and_live_synopsis_translation() {
    use core::translate::{
        get_cached_turkish, is_likely_turkish, translate_batch_to_turkish, translate_to_turkish,
        TranslateCacheStore,
    };

    // 1. Turkish language detection accuracy (true positives & false-positive resistance)
    assert!(is_likely_turkish(
        "Paul Atreides, ailesini yok eden komploculara karşı intikam yolunda Chani ve Fremenlerle birleşir."
    ));
    assert!(is_likely_turkish(
        "Görsel efektler, oyunculuk ve yönetmenlik gerçekten çok etkileyici olmuş."
    ));
    assert!(!is_likely_turkish(
        "Follow the mythic journey of Paul Atreides as he unites with Chani and the Fremen while on a warpath of revenge against the conspirators who destroyed his family."
    ));
    assert!(!is_likely_turkish(
        "I've never seen a sci-fi movie filmed near Istanbul look this extraordinary on the big screen."
    ));

    // 2. Persistent tr_cache.json round-trip on disk in an isolated temp path
    let tmp_cache = std::env::temp_dir().join(format!(
        "aether_qa_tr_cache_{}.json",
        std::process::id()
    ));
    let _ = fs::remove_file(&tmp_cache);

    let sample_en = "Just after he is released from prison after 25 years, New York mafia capo Dwight Manfredi is unceremoniously exiled by his boss to set up shop in Tulsa, Oklahoma.";
    let sample_tr = "25 yılın ardından hapisten yeni çıkan New York mafya lideri Dwight Manfredi, patronu tarafından Tulsa, Oklahoma'da yeni bir düzen kurması için sürgün edilir.";
    let mut store = TranslateCacheStore::default();
    assert!(store.is_empty());
    assert!(store.insert(sample_en, sample_tr));
    assert_eq!(store.len(), 1);
    store
        .save_to(&tmp_cache)
        .expect("save isolated tr_cache.json");

    let reloaded = TranslateCacheStore::load_from(&tmp_cache);
    assert_eq!(reloaded.len(), 1);
    assert_eq!(
        reloaded.get(sample_en).as_deref(),
        Some(sample_tr),
        "tr_cache.json round-trip must preserve exact UTF-8 Turkish translation"
    );
    // Whitespace normalization hits the same key
    assert_eq!(
        reloaded.get(&format!("  {}  \n", sample_en)).as_deref(),
        Some(sample_tr)
    );
    let _ = fs::remove_file(&tmp_cache);

    // 3. Live Turkish translation of a real English synopsis + mixed TR/EN batch (no sl=auto poisoning)
    let rt = tokio_runtime();
    let dune_en = "Follow the mythic journey of Paul Atreides as he unites with Chani and the Fremen while on a warpath of revenge against the conspirators who destroyed his family.";
    let translated = rt
        .block_on(translate_to_turkish(dune_en))
        .expect("live translate_to_turkish must succeed");
    assert!(!translated.trim().is_empty());
    assert_ne!(
        translated.to_ascii_lowercase(),
        dune_en.to_ascii_lowercase(),
        "translated synopsis must not echo English verbatim"
    );
    assert!(
        is_likely_turkish(&translated),
        "live translated synopsis must be recognized as Turkish, got: {translated}"
    );
    assert!(
        translated
            .chars()
            .any(|c| matches!(c, 'ğ' | 'Ğ' | 'ü' | 'Ü' | 'ş' | 'Ş' | 'ı' | 'İ' | 'ö' | 'Ö' | 'ç' | 'Ç')),
        "expected clean UTF-8 Turkish diacritics in translated synopsis, got: {translated}"
    );
    assert!(
        !translated.contains("[[[999111]]]") && !translated.contains("Ã"),
        "translated synopsis must have zero sentinel leaks or UTF-8 mojibake: {translated}"
    );

    // Synchronous 0ms cache lookup after live translation
    let cache_t0 = Instant::now();
    let cached = get_cached_turkish(dune_en).expect("live translation must populate cache");
    assert_eq!(cached, translated);
    assert!(
        cache_t0.elapsed() < Duration::from_millis(10),
        "synchronous get_cached_turkish should be instant"
    );

    // Mixed Turkish + English batch must keep Turkish untouched and translate English cleanly
    let existing_tr = "Bu dizi kesinlikle izlenmesi gereken güçlü bir suç draması.";
    let tulsa_ep_en = "Dwight navigates treacherous new alliances as his empire expands across Tulsa while rivals close in from every side.";
    let batch = rt.block_on(translate_batch_to_turkish(&[
        existing_tr.to_string(),
        tulsa_ep_en.to_string(),
    ]));
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].as_deref(), Some(existing_tr));
    let ep_tr = batch[1]
        .as_deref()
        .expect("English item in mixed batch must translate to Turkish");
    assert!(
        is_likely_turkish(ep_tr),
        "mixed batch English item must NOT suffer sl=auto poisoning, got: {ep_tr}"
    );
    assert!(!ep_tr.contains("[[[999111]]]"));
}

#[test]
fn live_imdb_reviews_and_turkish_translation_dune_and_tulsa_king() {
    use api::reviews::{fetch_title_reviews, format_vote_count_tr, get_cached_reviews};
    use core::translate::is_likely_turkish;

    assert_eq!(format_vote_count_tr(642_000), "642B oy");
    assert_eq!(format_vote_count_tr(1_250_000), "1.3M oy");

    let rt = tokio_runtime();
    for (imdb_id, title) in [("tt15239678", "Dune: Part Two"), ("tt16358384", "Tulsa King")] {
        let bundle = rt
            .block_on(fetch_title_reviews(imdb_id, 6, true))
            .unwrap_or_else(|e| panic!("Live fetch_title_reviews failed for {imdb_id} ({title}): {e}"));

        assert_eq!(bundle.imdb_id, imdb_id);
        let avg = bundle
            .aggregate_rating
            .unwrap_or_else(|| panic!("Expected aggregate IMDb rating for {imdb_id}"));
        assert!(avg >= 6.5 && avg <= 10.0, "Unexpected rating {avg} for {imdb_id}");
        let votes = bundle
            .vote_count
            .unwrap_or_else(|| panic!("Expected IMDb vote count for {imdb_id}"));
        assert!(votes >= 50_000, "Unexpected low vote count {votes} for {imdb_id}");
        let formatted_votes = format_vote_count_tr(votes);
        assert!(
            formatted_votes.ends_with("B oy") || formatted_votes.ends_with("M oy"),
            "Unexpected formatted votes '{formatted_votes}' for {imdb_id}"
        );

        assert!(
            bundle.reviews.len() >= 3,
            "Expected >= 3 real IMDb reviews for {imdb_id} ({title}), got {}",
            bundle.reviews.len()
        );

        let mut translated_count = 0usize;
        for rev in &bundle.reviews {
            assert!(!rev.id.trim().is_empty(), "review id empty for {imdb_id}");
            assert!(!rev.author.trim().is_empty(), "review author empty for {imdb_id}");
            assert!(
                !rev.body_original.trim().is_empty(),
                "review body_original empty for {imdb_id}"
            );
            assert!(
                rev.body_original.chars().count() <= 1410,
                "review body exceeded word-bounded cap: {} chars",
                rev.body_original.chars().count()
            );
            if rev.translated {
                let body_tr = rev
                    .body_tr
                    .as_deref()
                    .expect("translated review must populate body_tr");
                assert!(
                    is_likely_turkish(body_tr),
                    "review body_tr must be clean Turkish for {imdb_id} ({}): {body_tr}",
                    rev.id
                );
                assert!(
                    !body_tr.contains("[[[999111]]]"),
                    "sentinel leaked in translated review body"
                );
                assert_eq!(rev.display_body(false), body_tr);
                assert_eq!(rev.display_body(true), rev.body_original.as_str());
                translated_count += 1;
            }
        }
        assert!(
            translated_count * 5 >= bundle.reviews.len() * 4,
            "Expected >=80% foreign reviews translated to Turkish for {imdb_id}, got {translated_count}/{}",
            bundle.reviews.len()
        );

        // Instant in-memory cache hit
        let t0 = Instant::now();
        let cached = get_cached_reviews(imdb_id)
            .unwrap_or_else(|| panic!("Expected cached reviews for {imdb_id}"));
        assert_eq!(cached.reviews.len(), bundle.reviews.len());
        assert!(
            t0.elapsed() < Duration::from_millis(10),
            "get_cached_reviews took too long: {:?}",
            t0.elapsed()
        );
    }
}

#[cfg(target_os = "windows")]
#[test]
fn preview_trailer_player_live_bgra_switch_stop_cleanup_mute_and_zero_os_window() {
    let _guard = QA_MPV_WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use api::trailer::resolve_trailer_stream;
    use player::preview_trailer::{
        PreviewTrailerPlayer, PREVIEW_RENDER_HEIGHT, PREVIEW_RENDER_WIDTH,
    };

    let rt = tokio_runtime();
    let resolved = rt
        .block_on(resolve_trailer_stream(
            "tt15239678",
            &["U2Qp5pL3ovA".to_string()],
            "Dune: Part Two",
        ))
        .expect("resolve live IMDb trailer for PreviewTrailerPlayer integration QA");

    // 1. Lazy init guarantee
    let player = PreviewTrailerPlayer::new();
    assert!(!player.is_initialized(), "PreviewTrailerPlayer must be strictly lazy");
    assert!(player.is_muted(), "PreviewTrailerPlayer must start muted by default");
    assert!(player.latest_frame().is_none());

    // 2. Live real IMDb trailer BGRA frame decode at 848x480
    player
        .play_url("stage:tt15239678", &resolved.stream_url)
        .expect("play_url real IMDb trailer");
    assert!(player.is_initialized());

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut first_frame = None;
    let mut advanced_frame = None;
    while Instant::now() < deadline {
        if let Some(frame) = player.latest_frame() {
            if first_frame.is_none() {
                first_frame = Some(frame);
            } else if frame.seq > first_frame.as_ref().unwrap().seq
                && player.current_time_pos() > 0.05
            {
                advanced_frame = Some(frame);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let first_frame = first_frame.expect("Timed out waiting for first live IMDb trailer BGRA frame");
    let advanced_frame =
        advanced_frame.expect("Timed out waiting for advancing live IMDb trailer frames");
    assert_eq!(first_frame.width, PREVIEW_RENDER_WIDTH);
    assert_eq!(first_frame.height, PREVIEW_RENDER_HEIGHT);
    assert_eq!(advanced_frame.width, PREVIEW_RENDER_WIDTH);
    assert_eq!(advanced_frame.height, PREVIEW_RENDER_HEIGHT);
    // Replaced frame must have Arc::strong_count == 1 (ZERO internal retention leak)
    assert_eq!(
        Arc::strong_count(&first_frame.image),
        1,
        "Replaced PreviewTrailerPlayer frame must not be retained internally"
    );

    // 3. Mute / Unmute toggle cleanly without restarting
    assert!(!player.toggle_mute());
    assert!(!player.is_muted());
    assert!(!player.state().muted);
    assert!(player.toggle_mute());
    assert!(player.is_muted());
    assert!(player.state().muted);
    player.set_muted(false);
    assert!(!player.is_muted());
    player.set_muted(true);
    assert!(player.is_muted());

    // 4. Zero external MPV window & zero stray visible OS windows
    assert!(
        !win32_window_probe::has_external_mpv_window(),
        "PreviewTrailerPlayer MUST NEVER spawn an external 'mpv' OS window!"
    );
    assert_eq!(
        win32_window_probe::count_visible_windows_for_current_process(),
        0,
        "PreviewTrailerPlayer MUST NEVER spawn any visible OS window!"
    );

    // 5. Rapid A -> B switch cancellation & fresh frame decode
    player
        .play_test_pattern("stage:tt16358384")
        .expect("rapid switch A");
    player
        .play_test_pattern("stage:rapid_switch_b")
        .expect("rapid switch B");
    assert_eq!(player.active_key().as_deref(), Some("stage:rapid_switch_b"));

    let switch_deadline = Instant::now() + Duration::from_secs(6);
    let mut switched_frame = None;
    while Instant::now() < switch_deadline {
        if let Some(frame) = player.latest_frame() {
            if frame.seq > advanced_frame.seq {
                switched_frame = Some(frame);
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let switched_frame = switched_frame.expect("Expected fresh BGRA frame after rapid switch");
    assert_eq!(
        Arc::strong_count(&advanced_frame.image),
        1,
        "Old frame from prior title must be evicted with Arc::strong_count == 1"
    );

    // 6. Immediate stop() cancellation & Arc::strong_count == 1 frame cleanup
    player.stop();
    assert!(player.latest_frame().is_none(), "stop() must clear latest_frame immediately");
    assert!(player.active_key().is_none(), "stop() must clear active_key immediately");
    assert!(!player.state().playing, "stop() must set playing=false");
    assert_eq!(
        Arc::strong_count(&switched_frame.image),
        1,
        "stop() must release internal Arc<RenderImage> so Arc::strong_count == 1"
    );
    assert!(!win32_window_probe::has_external_mpv_window());

    player.shutdown();
    assert!(!player.is_initialized());
}

#[test]
fn reviews_disk_cache_and_two_phase_progressive_turkish_reviews_speed() {
    use api::reviews::{
        clear_reviews_cache, fetch_title_reviews_raw, get_cached_reviews,
        has_pending_review_translations, select_priority_review_indices,
        translate_reviews_priority, translate_reviews_remaining, ReviewsCacheStore,
        TitleReviewsBundle, UserReview,
    };
    use core::translate::is_likely_turkish;

    // 1. Isolated reviews_cache.json disk persistence + 0ms warm lookup
    let tmp_cache = std::env::temp_dir().join(format!(
        "aether_qa_reviews_cache_{}.json",
        std::process::id()
    ));
    let _ = fs::remove_file(&tmp_cache);

    let sample_bundle = TitleReviewsBundle {
        imdb_id: "tt15239678".to_string(),
        aggregate_rating: Some(8.5),
        vote_count: Some(833_000),
        certificate: Some("PG-13".to_string()),
        reviews: vec![UserReview {
            id: "rw-qa-1".to_string(),
            author: "CinemaCritic".to_string(),
            rating: Some(10),
            title_original: "A towering sci-fi achievement".to_string(),
            title_tr: Some("Görkemli bir bilim kurgu başyapıtı".to_string()),
            body_original: "Denis Villeneuve delivers breathtaking visuals and sound design.".to_string(),
            body_tr: Some("Denis Villeneuve nefes kesen görseller ve ses tasarımı sunuyor.".to_string()),
            date: Some("2024-03-01".to_string()),
            spoiler: false,
            up_votes: 420,
            down_votes: 12,
            translated: true,
        }],
    };

    let mut store = ReviewsCacheStore::default();
    assert!(store.is_empty());
    assert!(store.insert(sample_bundle.clone(), 6, true));
    assert_eq!(store.len(), 1);
    store
        .save_to(&tmp_cache)
        .expect("save isolated reviews_cache.json");

    let reloaded = ReviewsCacheStore::load_from(&tmp_cache);
    let t_warm = Instant::now();
    let hit = reloaded
        .get("tt15239678")
        .expect("reloaded reviews_cache.json must yield warm hit");
    let warm_disk_us = t_warm.elapsed().as_micros();
    assert_eq!(hit.reviews.len(), 1);
    assert_eq!(
        hit.reviews[0].body_tr.as_deref(),
        Some("Denis Villeneuve nefes kesen görseller ve ses tasarımı sunuyor.")
    );
    assert!(
        warm_disk_us < 5_000,
        "Disk-hydrated warm review lookup should be <5ms, got {}us",
        warm_disk_us
    );
    let _ = fs::remove_file(&tmp_cache);

    // 2. Live two-phase progressive reviews benchmark on tt15239678 & tt16358384
    let rt = tokio_runtime();
    for (imdb_id, label) in [("tt15239678", "Dune: Part Two"), ("tt16358384", "Tulsa King")] {
        clear_reviews_cache();

        let t_cold = Instant::now();
        let mut bundle = rt
            .block_on(fetch_title_reviews_raw(imdb_id, 6))
            .unwrap_or_else(|e| panic!("fetch_title_reviews_raw failed for {imdb_id}: {e}"));
        let raw_ms = t_cold.elapsed().as_millis();
        assert!(
            bundle.reviews.len() >= 3,
            "Expected >=3 raw reviews for {imdb_id}, got {}",
            bundle.reviews.len()
        );
        assert!(
            bundle.aggregate_rating.is_some() && bundle.vote_count.is_some(),
            "Raw reviews phase must return aggregate IMDb rating & vote count immediately"
        );

        let t_prio = Instant::now();
        rt.block_on(translate_reviews_priority(&mut bundle, 3));
        let prio_ms = t_prio.elapsed().as_millis();
        let cold_first_tr_ms = t_cold.elapsed().as_millis();

        // Top 3 priority reviews (non-spoiler prioritized) must be cleanly translated into Turkish
        let prio_indices = select_priority_review_indices(&bundle.reviews, 3);
        let mut prio_translated = 0usize;
        for &idx in &prio_indices {
            let rev = &bundle.reviews[idx];
            if rev.translated {
                let body_tr = rev
                    .body_tr
                    .as_deref()
                    .expect("priority translated review must have body_tr");
                assert!(
                    is_likely_turkish(body_tr),
                    "priority review for {imdb_id} must be clean Turkish, got: {body_tr}"
                );
                assert!(
                    !body_tr.contains("[[[999111]]]"),
                    "sentinel leaked in priority Turkish review"
                );
                prio_translated += 1;
            }
        }
        assert!(
            prio_translated >= 2,
            "Expected at least 2/3 priority reviews translated to Turkish for {imdb_id}, got {prio_translated}"
        );

        // Background remaining pass completes all reviews & writes to reviews_cache.json
        rt.block_on(translate_reviews_remaining(&mut bundle, 3));
        assert!(
            !has_pending_review_translations(&bundle),
            "Expected zero pending translations after translate_reviews_remaining for {imdb_id}"
        );

        // Warm 0ms cached hit
        let t_cached = Instant::now();
        let cached = get_cached_reviews(imdb_id)
            .unwrap_or_else(|| panic!("Expected warm cached reviews for {imdb_id}"));
        let warm_ms = t_cached.elapsed().as_micros();
        assert_eq!(cached.reviews.len(), bundle.reviews.len());
        assert!(
            warm_ms < 5_000,
            "Warm get_cached_reviews({imdb_id}) must be ~0ms (<5ms), took {}us",
            warm_ms
        );

        eprintln!(
            "[QA_BENCH_REVIEWS] {imdb_id} ({label}): raw={raw_ms}ms, priority_tr3={prio_ms}ms, cold_first_tr={cold_first_tr_ms}ms, warm_cache={warm_ms}us ({} reviews)",
            cached.reviews.len()
        );
    }
}

static QA_CIRCUIT_BREAKER_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn dead_addon_circuit_breaker_and_progressive_fast_stream_emission() {
    let _cb_guard = QA_CIRCUIT_BREAKER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use api::stremio::{
        is_addon_circuit_open, open_addon_circuit_count, FailedAddonTracker, InstalledAddon,
        StremioClient,
    };
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. Deterministic FailedAddonTracker unit/state machine check
    let mut tracker = FailedAddonTracker::with_policy(2, Duration::from_secs(600));
    let dead_key = "http://dead-addon.invalid";
    assert!(!tracker.is_open(dead_key));
    assert!(!tracker.record_failure(dead_key, Some("timeout #1".to_string())));
    assert_eq!(tracker.consecutive_failures(dead_key), 1);
    assert!(!tracker.is_open(dead_key));
    assert!(tracker.record_failure(dead_key, Some("timeout #2".to_string())));
    assert!(tracker.is_open(dead_key));
    assert_eq!(tracker.open_count(), 1);
    tracker.record_success(dead_key);
    assert!(!tracker.is_open(dead_key));
    assert_eq!(tracker.open_count(), 0);

    // 2. Live local mock servers proving progressive fast-stream arrival BEFORE slow/dead addons
    let rt = tokio_runtime();
    rt.block_on(async {
        let fast_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fast_port = fast_listener.local_addr().unwrap().port();
        let slow_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let slow_port = slow_listener.local_addr().unwrap().port();
        let dead_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        let dead_trip_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dead_trip_port = dead_trip_listener.local_addr().unwrap().port();

        let dead_hits = Arc::new(AtomicUsize::new(0));
        let dead_hits_srv = Arc::clone(&dead_hits);

        let fast_task = tokio::spawn(async move {
            for _ in 0..8 {
                if let Ok((mut sock, _)) = fast_listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = r#"{"streams":[{"name":"Torrentio\n[RD+] 4K","title":"Dune.Part.Two.2024.2160p.DV.HDR.Atmos.mkv","url":"https://rd.example.invalid/dune-4k.mkv"},{"name":"Torrentio\n[RD+] 1080p","title":"Dune.Part.Two.2024.1080p.BluRay.mkv","url":"https://rd.example.invalid/dune-1080p.mkv"}]}"#;
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            }
        });

        let slow_task = tokio::spawn(async move {
            if let Ok((mut sock, _)) = slow_listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = sock.read(&mut buf).await;
                tokio::time::sleep(Duration::from_millis(2400)).await;
                let body = r#"{"streams":[{"name":"SlowAddon 720p","title":"Slow.Stream.mkv","url":"https://slow.example.invalid/slow.mkv"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let dead_task = tokio::spawn(async move {
            for _ in 0..8 {
                if let Ok((mut sock, _)) = dead_listener.accept().await {
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let body = "503 Service Unavailable";
                        let resp = format!(
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            }
        });

        let dead_trip_task = tokio::spawn(async move {
            for _ in 0..8 {
                if let Ok((mut sock, _)) = dead_trip_listener.accept().await {
                    let hits = Arc::clone(&dead_hits_srv);
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        hits.fetch_add(1, Ordering::SeqCst);
                        let body = "503 Service Unavailable";
                        let resp = format!(
                            "HTTP/1.1 503 Service Unavailable\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            }
        });

        let mk_addon = |id: &str, name: &str, port: u16| InstalledAddon {
            id: id.to_string(),
            name: name.to_string(),
            version: "1.0.0".to_string(),
            description: String::new(),
            transport_url: format!("http://127.0.0.1:{port}/manifest.json"),
            logo: None,
            resources: vec!["stream".to_string()],
            types: vec!["movie".to_string()],
            catalogs: vec![],
            enabled: true,
            official: false,
            configurable: false,
            configuration_required: false,
        };

        let fast_addon = mk_addon("org.qa.torrentio.rd", "Torrentio RD", fast_port);
        let slow_addon = mk_addon("org.qa.slow", "Slow Addon", slow_port);
        let dead_addon = mk_addon("org.qa.dead", "Dead 503 Addon", dead_port);

        let client = StremioClient::new();
        let started = Instant::now();
        let first_stream_ms = Arc::new(Mutex::new(None::<u128>));
        let first_stream_ms_cb = Arc::clone(&first_stream_ms);
        let update_count = Arc::new(AtomicUsize::new(0));
        let update_count_cb = Arc::clone(&update_count);

        let report1 = client
            .fetch_streams_progressive(
                &[slow_addon.clone(), dead_addon.clone(), fast_addon.clone()],
                "movie",
                "tt15239678",
                move |partial| {
                    update_count_cb.fetch_add(1, Ordering::SeqCst);
                    if !partial.streams.is_empty() {
                        let mut slot = first_stream_ms_cb.lock().unwrap();
                        if slot.is_none() {
                            *slot = Some(started.elapsed().as_millis());
                        }
                    }
                },
            )
            .await;
        let total_ms = started.elapsed().as_millis();
        let arrived_ms = first_stream_ms
            .lock()
            .unwrap()
            .expect("progressive callback must emit fast streams immediately");

        assert!(
            arrived_ms < 800,
            "Fast Debrid streams must emit immediately (<800ms), got {arrived_ms}ms"
        );
        assert!(
            arrived_ms + 1200 < total_ms,
            "Fast streams ({arrived_ms}ms) must arrive well BEFORE slow addon completes ({total_ms}ms)"
        );
        assert!(update_count.load(Ordering::SeqCst) >= 2);
        assert_eq!(report1.streams.len(), 3);

        // Now verify deterministic 2-failure Dead-Addon Circuit Breaker trip & 0ms skip
        // using a dedicated ephemeral port (never resets parallel tests' global breaker entries).
        let fresh_dead_addon = mk_addon("org.qa.dead.trip", "Dead 503 Trip", dead_trip_port);
        assert!(!is_addon_circuit_open(&fresh_dead_addon));

        let _probe1 = client
            .fetch_streams_progressive(
                &[fast_addon.clone(), fresh_dead_addon.clone()],
                "movie",
                "tt15239678",
                |_| {},
            )
            .await;
        assert!(
            !is_addon_circuit_open(&fresh_dead_addon),
            "1 failure must not trip circuit breaker yet (threshold = 2)"
        );

        let _probe2 = client
            .fetch_streams_progressive(
                &[fast_addon.clone(), fresh_dead_addon.clone()],
                "movie",
                "tt15239678",
                |_| {},
            )
            .await;
        assert!(
            is_addon_circuit_open(&fresh_dead_addon),
            "2 consecutive 503 failures must open circuit breaker for fresh_dead_addon"
        );
        assert!(open_addon_circuit_count() >= 1);

        // Third fetch must skip fresh_dead_addon in 0ms without making ANY HTTP request to it!
        let hits_before_skip = dead_hits.load(Ordering::SeqCst);
        let t_skip = Instant::now();
        let report3 = client
            .fetch_streams_progressive(
                &[fast_addon.clone(), fresh_dead_addon.clone()],
                "movie",
                "tt15239678",
                |_| {},
            )
            .await;
        let skip_total_ms = t_skip.elapsed().as_millis();
        assert_eq!(
            report3.skipped_circuit_count(),
            1,
            "Expected fresh_dead_addon to be skipped by circuit breaker"
        );
        assert_eq!(
            dead_hits.load(Ordering::SeqCst),
            hits_before_skip,
            "Circuit-open dead addon must receive ZERO network requests"
        );
        assert!(
            skip_total_ms < 500,
            "Fast addon + skipped circuit addon should finish in <500ms, got {skip_total_ms}ms"
        );

        // Clean up only our ephemeral port entry without wiping other parallel tests
        let cb_key = FailedAddonTracker::key_for_addon(&fresh_dead_addon);
        api::stremio::global_addon_circuit_breaker()
            .write()
            .record_success(&cb_key);
        assert!(!is_addon_circuit_open(&fresh_dead_addon));

        fast_task.abort();
        slow_task.abort();
        dead_task.abort();
        dead_trip_task.abort();
    });
}

#[test]
fn smooth_scroll_state_damped_convergence_clamping_and_rail_drag() {
    use gpui::px;
    use ui::scroll::{
        RailDragState, SmoothScrollState, RAIL_ARROW_STEP_PX, SMOOTH_SCROLL_SNAP_EPSILON,
    };

    let mut sc = SmoothScrollState::new();
    sc.set_test_max_offset(1920.0, 2600.0);

    // 1. Vertical damped convergence reaches exact target & stops at <0.5px (0% idle CPU)
    sc.scroll_y_by(-480.0);
    assert!(sc.is_animating());
    assert_eq!(sc.target().y, px(-480.0));

    let mut prev_dist = 480.0f32;
    let mut frames = 0usize;
    while sc.step_dt(1.0 / 120.0) && frames < 300 {
        frames += 1;
        let cur_dist = (sc.target().y - sc.offset().y).as_f32().abs();
        assert!(
            cur_dist < prev_dist,
            "Damped smooth scroll must converge monotonically without overshoot"
        );
        if sc.is_animating() {
            assert!(
                cur_dist >= SMOOTH_SCROLL_SNAP_EPSILON,
                "Must stop animating once residual < {}px",
                SMOOTH_SCROLL_SNAP_EPSILON
            );
        }
        prev_dist = cur_dist;
    }
    assert!(!sc.is_animating(), "SmoothScrollState must stop animating at <0.5px");
    assert_eq!(sc.offset().y, px(-480.0));
    assert_eq!(sc.handle().offset().y, px(-480.0));
    assert!(!sc.step_dt(1.0 / 120.0), "Settled scroll state must return false (idle 0% CPU)");

    // 2. Horizontal rail step & strict clamping to [-max_x, 0.0]
    assert!(!sc.can_scroll_left());
    assert!(sc.can_scroll_right(false));
    sc.scroll_x_by(-RAIL_ARROW_STEP_PX);
    assert_eq!(sc.target().x, px(-RAIL_ARROW_STEP_PX));
    while sc.step_dt(1.0 / 120.0) {}
    assert_eq!(sc.offset().x, px(-RAIL_ARROW_STEP_PX));
    assert!(sc.can_scroll_left());
    assert!(sc.can_scroll_right(false));

    // Over-scroll past right edge clamps cleanly to -1920.0
    sc.scroll_x_by(-5000.0);
    assert_eq!(sc.target().x, px(-1920.0));
    while sc.step_dt(1.0 / 120.0) {}
    assert_eq!(sc.offset().x, px(-1920.0));
    assert!(sc.can_scroll_left());
    assert!(!sc.can_scroll_right(true));

    // Over-scroll past left origin clamps cleanly to 0.0 (never positive!)
    sc.scroll_x_by(4000.0);
    assert_eq!(sc.target().x, px(0.0));
    while sc.step_dt(1.0 / 120.0) {}
    assert_eq!(sc.offset().x, px(0.0));
    assert!(!sc.can_scroll_left());

    // Vertical over-scroll clamping & near_bottom detection
    sc.scroll_y_by(-9999.0);
    assert_eq!(sc.target().y, px(-2600.0));
    while sc.step_dt(1.0 / 120.0) {}
    assert_eq!(sc.offset().y, px(-2600.0));
    assert!(sc.near_bottom(520.0));

    sc.scroll_y_by(9999.0);
    assert_eq!(sc.target().y, px(0.0));
    while sc.step_dt(1.0 / 120.0) {}
    assert_eq!(sc.offset().y, px(0.0));
    assert!(!sc.near_bottom(520.0));

    // 3. Direct mouse drag + subtle inertia + click-safe 6px threshold + reset
    sc.drag_x_by(-300.0);
    assert!(!sc.is_animating());
    assert_eq!(sc.offset().x, px(-300.0));
    sc.release_drag_inertia_x(-1400.0);
    assert!(sc.is_animating());
    assert!(sc.target().x < px(-300.0));
    while sc.step_dt(1.0 / 120.0) {}
    assert!(!sc.is_animating());
    assert_eq!(sc.offset().x, sc.target().x);

    let mut drag = RailDragState::begin("row-top10-movies", px(400.0));
    assert_eq!(drag.update(px(404.0)), None, "<6px jitter must NOT start drag");
    assert!(!drag.dragged);
    assert!(drag.update(px(392.0)).is_some(), ">=6px movement must start drag");
    assert!(drag.dragged);

    sc.reset();
    assert!(!sc.is_animating());
    assert_eq!(sc.offset().x, px(0.0));
    assert_eq!(sc.offset().y, px(0.0));
}

#[cfg(target_os = "windows")]
#[test]
fn preview_trailer_non_black_initial_frame_skip_and_zero_os_window() {
    let _guard = QA_MPV_WINDOW_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use player::preview_trailer::{
        sample_bgra_center_avg_luma, should_hold_black_initial_frame, PreviewTrailerPlayer,
        PREVIEW_RENDER_HEIGHT, PREVIEW_RENDER_WIDTH,
    };

    // 1. Center-70% luminance sampling & black-frame skip heuristic checks
    let w = PREVIEW_RENDER_WIDTH as usize;
    let h = PREVIEW_RENDER_HEIGHT as usize;
    let mut black_opaque = vec![0u8; w * h * 4];
    for px in black_opaque.chunks_exact_mut(4) {
        px[3] = 255;
    }
    assert_eq!(
        sample_bgra_center_avg_luma(&black_opaque, PREVIEW_RENDER_WIDTH, PREVIEW_RENDER_HEIGHT),
        0
    );
    assert!(should_hold_black_initial_frame(0, 0.25, 0.30));
    assert!(should_hold_black_initial_frame(6, 1.20, 1.10));
    assert!(
        !should_hold_black_initial_frame(0, 1.85, 0.90),
        "Must release once time_pos >= 1.8s"
    );
    assert!(
        !should_hold_black_initial_frame(0, 0.50, 1.85),
        "Must release once ready_elapsed >= 1.8s"
    );
    assert!(
        !should_hold_black_initial_frame(24, 0.10, 0.10),
        "Real scene frame (luma >= 10) must publish immediately"
    );

    // Letterboxed frame (pure black top/bottom bars + bright center) must NOT be mistaken for black!
    let mut letterboxed = black_opaque.clone();
    for y in (h / 4)..((h * 3) / 4) {
        for x in 0..w {
            let i = (y * w + x) * 4;
            letterboxed[i] = 180;
            letterboxed[i + 1] = 190;
            letterboxed[i + 2] = 200;
            letterboxed[i + 3] = 255;
        }
    }
    let lb_luma =
        sample_bgra_center_avg_luma(&letterboxed, PREVIEW_RENDER_WIDTH, PREVIEW_RENDER_HEIGHT);
    assert!(
        lb_luma >= 120,
        "Letterboxed scene center luma should be bright, got {lb_luma}"
    );
    assert!(!should_hold_black_initial_frame(lb_luma, 0.1, 0.1));

    // 2. Live PreviewTrailerPlayer black-frame skip + real non-black publish + zero OS windows
    let player = PreviewTrailerPlayer::new();
    player
        .play_url(
            "stage:qa_black_intro",
            "av://lavfi:color=c=black:s=640x360:r=30:d=3",
        )
        .expect("load pitch-black lavfi stream");

    // Hold back pitch-black frames during initial window (<1.0s) so backdrop stays visible
    let hold_deadline = Instant::now() + Duration::from_millis(650);
    while Instant::now() < hold_deadline {
        assert!(
            !player.has_visible_frame(),
            "Pitch-black initial frames must be held back during early fade-in"
        );
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(
        !win32_window_probe::has_external_mpv_window(),
        "Zero external mpv OS windows during black-frame skip"
    );
    assert_eq!(
        win32_window_probe::count_visible_windows_for_current_process(),
        0,
        "Zero visible OS windows for PreviewTrailerPlayer"
    );

    // Switch to bright non-black scene -> publishes immediately & marks has_visible_frame() == true
    player
        .play_url(
            "stage:qa_bright_scene",
            "av://lavfi:color=c=0xFF8040:s=640x360:r=30:d=3",
        )
        .expect("load bright scene lavfi stream");
    let visible_deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < visible_deadline && !player.has_visible_frame() {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        player.has_visible_frame(),
        "Bright non-black scene must publish immediately and set has_visible_frame() == true"
    );
    assert!(player.latest_frame().is_some());
    assert!(!win32_window_probe::has_external_mpv_window());
    assert_eq!(win32_window_probe::count_visible_windows_for_current_process(), 0);

    player.stop();
    assert!(!player.has_visible_frame());
    player.shutdown();
}

#[test]
fn live_progressive_first_stream_latency_benchmark_dune() {
    let _cb_guard = QA_CIRCUIT_BREAKER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use api::stremio::{StremioClient, StremioSession};
    use std::sync::atomic::AtomicUsize;

    let session = StremioSession::load();
    let addons = session.stream_addons();
    let addon_count = addons.len();
    assert!(
        addon_count >= 1,
        "Expected at least 1 stream-capable addon in Stremio session"
    );

    let rt = tokio_runtime();
    rt.block_on(async {
        let client = StremioClient::new();
        let started = Instant::now();
        let first_arrival = Arc::new(Mutex::new(None::<(u128, usize, usize)>));
        let first_cb = Arc::clone(&first_arrival);
        let update_calls = Arc::new(AtomicUsize::new(0));
        let update_cb = Arc::clone(&update_calls);

        let report = client
            .fetch_streams_progressive(&addons, "movie", "tt15239678", move |partial| {
                update_cb.fetch_add(1, Ordering::SeqCst);
                if !partial.streams.is_empty() {
                    let mut guard = first_cb.lock().unwrap();
                    if guard.is_none() {
                        *guard = Some((
                            started.elapsed().as_millis(),
                            partial.streams.len(),
                            partial.responded_count(),
                        ));
                    }
                }
            })
            .await;

        let total_ms = started.elapsed().as_millis();
        let (first_ms, first_count, first_responded) = first_arrival
            .lock()
            .unwrap()
            .expect("Expected live progressive streams for tt15239678 (Dune: Part Two)");

        eprintln!(
            "[QA_BENCH_STREAMS] tt15239678 (Dune: Part Two): total_stream_addons={addon_count}, first_stream={first_ms}ms ({first_count} streams after {first_responded} addons), total_complete={total_ms}ms ({} streams, ok={}, updates={})",
            report.streams.len(),
            report.ok_addon_count(),
            update_calls.load(Ordering::SeqCst)
        );
        assert!(
            !report.streams.is_empty(),
            "Expected live streams for tt15239678"
        );
        assert!(
            first_ms < 2500,
            "Progressive first-stream arrival should be fast (<2500ms, target <1500ms), got {first_ms}ms"
        );
    });
}

#[test]
fn no_debrid_mode_config_detection_ranking_and_addon_skip_integration() {
    use api::stremio::{InstalledAddon, RawAddonStream, StremioClient};
    use core::config::{AppConfig, PreferredLang, StreamProfile};
    use core::stream_ranker::{is_debrid_stream, rank_streams_with_options};
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. AppConfig::default().has_debrid == false & backwards-compatible JSON deserialization
    let def_cfg = AppConfig::default();
    assert!(
        !def_cfg.has_debrid,
        "AppConfig::default().has_debrid MUST default to false"
    );

    let legacy_json = r#"{
        "theme": "fusion",
        "scale": "standard",
        "stream_profile": "balanced",
        "preferred_lang": "tr",
        "ui_lang": "tr",
        "auto_translate_tr": true
    }"#;
    let parsed_legacy: AppConfig =
        serde_json::from_str(legacy_json).expect("legacy config.json without has_debrid must parse");
    assert!(
        !parsed_legacy.has_debrid,
        "Legacy config.json omitting has_debrid must deserialize to has_debrid == false"
    );

    let enabled_json = r#"{"has_debrid": true}"#;
    let parsed_enabled: AppConfig =
        serde_json::from_str(enabled_json).expect("config with has_debrid=true must parse");
    assert!(
        parsed_enabled.has_debrid,
        "Explicit has_debrid: true must deserialize as true"
    );

    // 2. InstalledAddon::is_debrid_addon() accuracy (true positives & zero false positives)
    let mk_addon = |id: &str, name: &str, url: &str, resources: &[&str]| InstalledAddon {
        id: id.to_string(),
        name: name.to_string(),
        version: "1.0.0".to_string(),
        description: String::new(),
        transport_url: url.to_string(),
        logo: None,
        resources: resources.iter().map(|s| (*s).to_string()).collect(),
        types: vec!["movie".to_string(), "series".to_string()],
        catalogs: vec![],
        official: false,
        enabled: true,
        configurable: false,
        configuration_required: false,
    };

    for debrid_addon in [
        mk_addon(
            "com.stremio.torrentio.addon",
            "Torrentio RD",
            "https://torrentio.strem.fun/realdebrid=SECRETKEY/manifest.json",
            &["stream"],
        ),
        mk_addon(
            "com.stremio.torrentio.addon",
            "Torrentio",
            "https://torrentio.strem.fun/providers=yts|realdebrid=EXPIRED123/manifest.json",
            &["stream"],
        ),
        mk_addon(
            "org.comet.ad",
            "Comet | AD",
            "https://comet.elfhosted.com/alldebrid=TOKEN/manifest.json",
            &["stream"],
        ),
        mk_addon(
            "org.mediafusion.tb",
            "MediaFusion TorBox",
            "https://mediafusion.elfhosted.com/manifest.json",
            &["stream"],
        ),
    ] {
        assert!(
            debrid_addon.is_debrid_addon(),
            "Expected Debrid addon to be flagged: name='{}' url='{}'",
            debrid_addon.name,
            debrid_addon.transport_url
        );
    }

    for free_addon in [
        mk_addon(
            "com.stremio.torrentio.addon",
            "Torrentio",
            "https://torrentio.strem.fun/manifest.json",
            &["stream"],
        ),
        mk_addon(
            "com.stremio.torrentio.lite",
            "Torrentio Lite",
            "https://torrentio.strem.fun/lite/manifest.json",
            &["stream"],
        ),
        mk_addon(
            "com.linvo.cinemeta",
            "Cinemeta",
            "https://v3-cinemeta.strem.io/manifest.json",
            &["catalog", "meta"],
        ),
        mk_addon(
            "org.stremio.opensubtitlesv3",
            "OpenSubtitles v3",
            "https://opensubtitles-v3.strem.io/manifest.json",
            &["subtitles"],
        ),
        mk_addon(
            "org.tpb.plus",
            "ThePirateBay+",
            "https://thepiratebay-plus.strem.fun/manifest.json",
            &["stream"],
        ),
    ] {
        assert!(
            !free_addon.is_debrid_addon(),
            "Free/non-debrid addon must NOT be flagged: name='{}' url='{}'",
            free_addon.name,
            free_addon.transport_url
        );
    }

    // 3. Mixed Debrid + Free P2P ranking with include_debrid = false vs true
    let mk_stream = |addon_name: &str, name: &str, title: &str, url: Option<&str>, info_hash: Option<&str>| {
        RawAddonStream {
            addon_id: addon_name.to_ascii_lowercase().replace(' ', "."),
            addon_name: addon_name.to_string(),
            name: name.to_string(),
            title: title.to_string(),
            description: String::new(),
            url: url.map(|s| s.to_string()),
            external_url: None,
            info_hash: info_hash.map(|s| s.to_string()),
            file_idx: Some(0),
            binge_group: None,
            filename: None,
            video_size: None,
            sources: vec![],
            request_headers: std::collections::BTreeMap::new(),
            is_external_hint: false,
        }
    };

    let mixed_streams = vec![
        // Paid Debrid 4K REMUX (scores 100 when include_debrid == true, matching real RD+ top pick)
        mk_stream(
            "Torrentio RD",
            "Torrentio\n[RD+] 4K",
            "Dune.Part.Two.2024.2160p.DV.HDR.REMUX.Atmos.HEVC.Multi-FraMeSToR.mkv\n👤 90 💾 46.4 GB ⚙️ RARBG",
            Some("https://torrentio.strem.fun/resolve/realdebrid/SECRET/hash1/0/dune.mkv"),
            None,
        ),
        // Paid Debrid 4K fast cached
        mk_stream(
            "Torrentio RD",
            "Torrentio\n[RD+] 4K",
            "Dune.Part.Two.2024.2160p.HDR.5.1.HEVC.Multi.mkv\n👤 40 💾 8.27 GB ⚙️ YTS",
            Some("https://torrentio.strem.fun/resolve/realdebrid/SECRET/hash2/0/dune-fast.mkv"),
            None,
        ),
        // Paid Debrid AllDebrid stream
        mk_stream(
            "Comet AD",
            "[AD+] 4K",
            "Dune.Part.Two.2024.2160p.WEB-DL.DV.Atmos.mkv\n💾 22.1 GB",
            Some("https://comet.example.invalid/resolve/alldebrid/tok/dune.mkv"),
            None,
        ),
        // Free P2P 4K DV high seeders (1226 seeders)
        mk_stream(
            "Torrentio Lite",
            "Torrentio\n4K DV",
            "Dune.Part.Two.2024.2160p.WEB-DL.DV.HDR.DDP5.1.Atmos.H.265-FLUX.mkv\n👤 1226 💾 24.8 GB ⚙️ 1337x",
            None,
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
        ),
        // Free P2P 1080p ultra-high seeders (2500 seeders)
        mk_stream(
            "Torrentio Lite",
            "Torrentio\n1080p",
            "Dune.Part.Two.2024.1080p.BluRay.x264.DD5.1-SPARKS.mkv\n👤 2500 💾 3.1 GB ⚙️ YTS",
            None,
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        ),
    ];

    let no_debrid_res = rank_streams_with_options(
        &mixed_streams,
        StreamProfile::Balanced,
        PreferredLang::Tr,
        false,
    );
    assert_eq!(
        no_debrid_res.hidden_debrid_count, 3,
        "Expected all 3 Debrid streams to be counted in hidden_debrid_count"
    );
    assert_eq!(
        no_debrid_res.ranked.len(),
        2,
        "Only the 2 free P2P streams should remain in ranked"
    );

    let assert_not_debrid = |label: &str, item: &core::stream_ranker::RankedStream| {
        assert!(
            !is_debrid_stream(&item.stream, &item.meta),
            "{label} leaked a Debrid stream: addon='{}' name='{}' title='{}'",
            item.stream.addon_name,
            item.stream.name,
            item.stream.title
        );
        assert!(
            item.meta.debrid_provider.is_none(),
            "{label} has debrid_provider={:?}",
            item.meta.debrid_provider
        );
        let lower_addon = item.stream.addon_name.to_ascii_lowercase();
        assert!(
            !lower_addon.contains("torrentio rd") && !lower_addon.contains("comet ad"),
            "{label} leaked Debrid addon '{}'",
            item.stream.addon_name
        );
    };

    let best = no_debrid_res
        .best
        .as_ref()
        .expect("Önerilen (best) must select free P2P stream");
    assert_not_debrid("best (Önerilen)", best);
    assert_eq!(best.stream.addon_name, "Torrentio Lite");
    // v0.3.0 No-Debrid Jet-Start: 2500-seeder 3.1 GB 1080p wins fast-start best over 24.8 GB 4K
    assert_eq!(best.meta.seeders, Some(2500));

    let fastest = no_debrid_res
        .fastest
        .as_ref()
        .expect("En Hızlı (fastest) must select fast free P2P stream");
    assert_not_debrid("fastest (En Hızlı)", fastest);
    assert_eq!(fastest.stream.addon_name, "Torrentio Lite");
    assert_eq!(fastest.meta.seeders, Some(2500));

    if let Some(ref mq) = no_debrid_res.max_quality {
        assert_not_debrid("max_quality", mq);
        assert_eq!(mq.meta.seeders, Some(1226));
    }
    assert!(
        !no_debrid_res.spotlight.is_empty(),
        "Spotlight picks must remain populated with free streams"
    );
    for pick in &no_debrid_res.spotlight {
        assert_not_debrid("spotlight", &pick.stream);
    }
    for item in &no_debrid_res.ranked {
        assert_not_debrid("ranked", item);
    }
    assert_eq!(no_debrid_res.failover_queue.len(), 2);
    for item in &no_debrid_res.failover_queue {
        assert_not_debrid("failover_queue", item);
    }

    // With include_debrid = true, Debrid streams MUST reappear cleanly!
    let with_debrid_res = rank_streams_with_options(
        &mixed_streams,
        StreamProfile::Balanced,
        PreferredLang::Tr,
        true,
    );
    assert_eq!(
        with_debrid_res.hidden_debrid_count, 0,
        "hidden_debrid_count must be 0 when include_debrid == true"
    );
    assert_eq!(
        with_debrid_res.ranked.len(),
        5,
        "All 5 streams (3 Debrid + 2 Free) must reappear when include_debrid == true"
    );
    assert!(
        with_debrid_res
            .ranked
            .iter()
            .any(|s| is_debrid_stream(&s.stream, &s.meta)),
        "Debrid streams must reappear when include_debrid == true"
    );
    let best_with_debrid = with_debrid_res.best.as_ref().unwrap();
    assert!(
        is_debrid_stream(&best_with_debrid.stream, &best_with_debrid.meta),
        "With include_debrid == true, top cached RD+ 4K REMUX should rank as best"
    );

    // 4. Verify fetch_streams_progressive_filtered(..., false) skips Debrid addons with 0 HTTP hits
    let rt = tokio_runtime();
    rt.block_on(async {
        let debrid_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let debrid_port = debrid_listener.local_addr().unwrap().port();
        let free_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let free_port = free_listener.local_addr().unwrap().port();

        let debrid_hits = Arc::new(AtomicUsize::new(0));
        let debrid_hits_srv = Arc::clone(&debrid_hits);

        let debrid_task = tokio::spawn(async move {
            if let Ok((mut sock, _)) = debrid_listener.accept().await {
                let mut buf = [0u8; 512];
                let _ = sock.read(&mut buf).await;
                debrid_hits_srv.fetch_add(1, Ordering::SeqCst);
                let body = r#"{"streams":[{"name":"Torrentio\n[RD+] 4K","title":"Dune.4K.mkv","url":"https://rd.invalid/a.mkv"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let free_task = tokio::spawn(async move {
            if let Ok((mut sock, _)) = free_listener.accept().await {
                let mut buf = [0u8; 512];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"streams":[{"name":"Torrentio\n4K DV","title":"Dune.Part.Two.2024.2160p.DV.mkv\n👤 1226 💾 24.8 GB","infoHash":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let debrid_addon = mk_addon(
            "org.qa.torrentio.rd",
            "Torrentio RD",
            &format!("http://127.0.0.1:{debrid_port}/realdebrid=EXPIRED/manifest.json"),
            &["stream"],
        );
        let free_addon = mk_addon(
            "org.qa.torrentio.lite",
            "Torrentio Lite",
            &format!("http://127.0.0.1:{free_port}/lite/manifest.json"),
            &["stream"],
        );

        let client = StremioClient::new();
        let report = client
            .fetch_streams_progressive_filtered(
                &[debrid_addon, free_addon],
                "movie",
                "tt15239678",
                false,
                |_| {},
            )
            .await;

        assert_eq!(
            report.skipped_debrid_addons, 1,
            "Debrid addon must be recorded in skipped_debrid_addons"
        );
        assert_eq!(
            debrid_hits.load(Ordering::SeqCst),
            0,
            "Debrid addon must receive ZERO network requests when include_debrid == false"
        );
        assert_eq!(report.streams.len(), 1);
        assert_eq!(report.streams[0].addon_name, "Torrentio Lite");

        debrid_task.abort();
        free_task.abort();
    });
}

#[test]
fn live_real_account_no_debrid_zero_leaks_movie_and_series() {
    let _cb_guard = QA_CIRCUIT_BREAKER_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    use api::stremio::{StremioClient, StremioSession};
    use core::config::{PreferredLang, StreamProfile};
    use core::stream_ranker::{is_debrid_stream, rank_streams_with_options};

    let session = StremioSession::load();
    let addons = session.stream_addons();
    assert!(
        !addons.is_empty(),
        "Expected stream-capable addons in Stremio session"
    );

    let rt = tokio_runtime();
    rt.block_on(async {
        let client = StremioClient::new();
        for (media_type, video_id, label) in [
            ("movie", "tt15239678", "Dune: Part Two"),
            ("series", "tt16358384:4:10", "Tulsa King S4E10"),
        ] {
            let report = client
                .fetch_streams_progressive_filtered(&addons, media_type, video_id, false, |_| {})
                .await;
            let ranked = rank_streams_with_options(
                &report.streams,
                StreamProfile::Balanced,
                PreferredLang::Tr,
                false,
            );

            assert!(
                !ranked.ranked.is_empty(),
                "Expected free P2P/HTTP streams for {label} ({video_id})"
            );
            assert!(
                ranked.best.is_some(),
                "Expected Önerilen (best) free stream for {label}"
            );
            assert!(
                ranked.fastest.is_some(),
                "Expected En Hızlı (fastest) free stream for {label}"
            );

            for item in ranked
                .ranked
                .iter()
                .chain(ranked.best.iter())
                .chain(ranked.fastest.iter())
                .chain(ranked.spotlight.iter().map(|p| &p.stream))
                .chain(ranked.failover_queue.iter())
            {
                assert!(
                    !is_debrid_stream(&item.stream, &item.meta),
                    "{label}: Debrid stream leaked: addon='{}' name='{}' title='{}'",
                    item.stream.addon_name,
                    item.stream.name,
                    item.stream.title
                );
                assert!(
                    item.meta.debrid_provider.is_none(),
                    "{label}: debrid_provider leaked: {:?}",
                    item.meta.debrid_provider
                );
                let combined_lower = format!(
                    "{} {} {} {}",
                    item.stream.addon_name,
                    item.stream.name,
                    item.stream.title,
                    item.stream.url.as_deref().unwrap_or("")
                )
                .to_ascii_lowercase();
                for forbidden in [
                    "torrentio rd",
                    "[rd+]",
                    "[ad+]",
                    "[tb+]",
                    "[pm+]",
                    "realdebrid",
                    "real-debrid",
                    "alldebrid",
                    "torbox",
                ] {
                    assert!(
                        !combined_lower.contains(forbidden),
                        "{label}: forbidden Debrid marker '{forbidden}' leaked into stream: addon='{}' name='{}'",
                        item.stream.addon_name,
                        item.stream.name
                    );
                }
            }
        }
    });
}

#[test]
fn username_privacy_display_username_and_static_ui_email_audit() {
    use api::stremio::StremioSession;

    // 1. StremioSession::display_username() privacy invariants
    let mut s_email_only = StremioSession::guest();
    s_email_only.auth_key = "tok_test".to_string();
    s_email_only.email = "cinema_fan@example.com".to_string();
    s_email_only.username = None;
    let d1 = s_email_only.display_username();
    assert_eq!(d1, "cinema_fan");
    assert!(
        !d1.contains('@') && !d1.to_ascii_lowercase().contains("example.com"),
        "display_username() must NEVER leak '@' or domain, got '{d1}'"
    );

    // 2. Clean non-email fullname / username is preferred over email local part
    let mut s_fullname = s_email_only.clone();
    s_fullname.username = Some("Cinema Fan".to_string());
    let d2 = s_fullname.display_username();
    assert_eq!(d2, "Cinema Fan");
    assert!(!d2.contains('@'));

    // 3. Username containing '@' (some Stremio profiles copy email into fullname) MUST be rejected
    let mut s_email_in_username = s_email_only.clone();
    s_email_in_username.username = Some("cinema_fan@example.com".to_string());
    let d3 = s_email_in_username.display_username();
    assert_eq!(d3, "cinema_fan");
    assert!(!d3.contains('@'));

    // 4. Whitespace-only username falls back cleanly to email local part
    let mut s_blank_username = StremioSession::guest();
    s_blank_username.email = "  cinema.fan@proton.me  ".to_string();
    s_blank_username.username = Some("   ".to_string());
    assert_eq!(s_blank_username.display_username(), "cinema.fan");

    // 5. Empty or malformed '@' email falls back to "Kullanıcı"
    let s_empty = StremioSession::guest();
    assert_eq!(s_empty.display_username(), "Kullanıcı");

    let mut s_malformed = StremioSession::guest();
    s_malformed.email = "@domain-only.com".to_string();
    assert_eq!(s_malformed.display_username(), "Kullanıcı");

    // 6. Legacy session.json omitting `username` deserializes cleanly without exposing email
    let legacy_json = r#"{
        "auth_key": "legacy_token",
        "email": "cinema_fan@example.com",
        "user_id": "uid_123"
    }"#;
    let parsed_legacy: StremioSession =
        serde_json::from_str(legacy_json).expect("legacy session.json without username must parse");
    assert!(parsed_legacy.username.is_none());
    assert_eq!(parsed_legacy.display_username(), "cinema_fan");
    assert!(!parsed_legacy.display_username().contains('@'));

    // 7. logout_to_guest() clears username & email cleanly
    let mut s_logout = s_fullname.clone();
    s_logout.logout_to_guest();
    assert!(s_logout.username.is_none());
    assert!(s_logout.email.is_empty());
    assert_eq!(s_logout.display_username(), "Kullanıcı");

    // 8. Real loaded local session (if authenticated) NEVER contains '@'
    let real_session = StremioSession::load();
    let real_display = real_session.display_username();
    assert!(!real_display.trim().is_empty());
    assert!(
        !real_display.contains('@'),
        "Real local session display_username() leaked '@': '{real_display}'"
    );

    // 9. Static UI source audit: ZERO src/ui/** files may reference `session.email` directly!
    let root = manifest_dir();
    let ui_dir = root.join("src").join("ui");
    let mut ui_files = Vec::new();
    collect_rs_files(&ui_dir, &mut ui_files);
    assert!(
        ui_files.len() >= 14,
        "Expected at least 14 UI source files under src/ui/**, found {}",
        ui_files.len()
    );

    let mut violations = Vec::new();
    for file in &ui_files {
        let content = fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("Failed to read {}: {}", file.display(), e));
        for (idx, line) in content.lines().enumerate() {
            if line.contains("session.email") {
                violations.push(format!(
                    "{}:{} references session.email directly (must use session.display_username()): {}",
                    file.display(),
                    idx + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        violations.is_empty(),
        "Username privacy static UI audit failed — found direct session.email references:\n{}",
        violations.join("\n")
    );

    // Confirm all 3 account-displaying UI surfaces explicitly call display_username()
    for rel in [
        "src/ui/shell.rs",
        "src/ui/library.rs",
        "src/ui/addons_settings.rs",
    ] {
        let src = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("Failed to read {rel}: {e}"));
        assert!(
            src.contains("display_username()"),
            "{rel} must render account identity via session.display_username()"
        );
        if rel == "src/ui/shell.rs" {
            assert!(
                src.contains("Sunucu 11470"),
                "src/ui/shell.rs must clearly label online local streaming server as 'Sunucu 11470'"
            );
        }
    }
}

#[test]
fn live_streaming_server_auto_start_silent_and_torrent_stream_registration() {
    use api::stremio::{default_guest_addons, StremioClient};
    use player::server::{
        discover_local_streaming_server, managed_streaming_server_pid,
        shutdown_managed_streaming_server, streaming_server_test_lock, StreamInput, StreamKind,
        StreamingBridge, DEFAULT_STREAMING_SERVER_URL,
    };

    struct ManagedServerCleanupGuard {
        should_cleanup: bool,
    }
    impl Drop for ManagedServerCleanupGuard {
        fn drop(&mut self) {
            if self.should_cleanup {
                shutdown_managed_streaming_server();
            }
        }
    }

    // 1. Verify local Stremio runtime discovery on this Windows machine
    let spec = discover_local_streaming_server()
        .expect("Expected local Stremio streaming server runtime (stremio-runtime.exe + server.js) on disk");
    assert!(
        spec.program.is_file(),
        "Discovered streaming server program does not exist: {}",
        spec.program.display()
    );

    let rt = tokio_runtime();

    // 2. Fetch a real P2P torrent stream (prefer live Torrentio Lite for Tulsa King) first
    let (info_hash, file_idx, sources) = rt.block_on(async {
        let client = StremioClient::new();
        let guest_stream_addons: Vec<_> = default_guest_addons()
            .into_iter()
            .filter(|a| a.supports_resource("stream"))
            .collect();
        let live_report = client
            .fetch_streams_progressive_filtered(
                &guest_stream_addons,
                "series",
                "tt16358384:4:10",
                false,
                |_| {},
            )
            .await;

        live_report
            .streams
            .into_iter()
            .find_map(|s| {
                s.info_hash
                    .map(|h| (h, s.file_idx.map(|i| i as i32), s.sources))
            })
            .unwrap_or_else(|| {
                // Public Big Buck Bunny torrent hash fallback if upstream addon is unreachable
                (
                    "dd8255ecdc7ca55fb0bbf81323d87062db1f6d1c".to_string(),
                    Some(0),
                    vec![
                        "tracker:udp://tracker.opentrackr.org:1337/announce".to_string(),
                        "tracker:udp://open.stealth.si:80/announce".to_string(),
                    ],
                )
            })
    });

    // Serialize cleanly with unit tests in src/player/server.rs that also manage 127.0.0.1:11470.
    let _server_test_guard = streaming_server_test_lock()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let bridge = StreamingBridge::with_base_url(DEFAULT_STREAMING_SERVER_URL);
    let was_already_online = bridge.check_health().online;
    let _cleanup = ManagedServerCleanupGuard {
        should_cleanup: !was_already_online,
    };

    // 3. Concurrent single-flight ensure_server_running_async() must auto-start silently
    //    (or fast-path if already online) and return online == true with HTTP 200 on /settings
    rt.block_on(async {
        let (res_a, res_b) = tokio::join!(
            bridge.ensure_server_running_async(),
            bridge.ensure_server_running_async()
        );
        let health_a = res_a.expect("ensure_server_running_async (call 1) must succeed");
        let health_b = res_b.expect("ensure_server_running_async (call 2) must succeed");

        assert!(health_a.online, "Streaming server must report online == true");
        assert!(health_b.online, "Concurrent call must also report online == true");
        assert!(
            health_a
                .server_version
                .as_deref()
                .map(|v| !v.trim().is_empty())
                .unwrap_or(false),
            "Expected non-empty server_version from /settings, got {:?}",
            health_a.server_version
        );

        // Verify direct HTTP GET http://127.0.0.1:11470/settings returns HTTP 200
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(4))
            .build()
            .unwrap();
        let settings_resp = http
            .get(format!("{DEFAULT_STREAMING_SERVER_URL}/settings"))
            .send()
            .await
            .expect("GET http://127.0.0.1:11470/settings must succeed");
        assert_eq!(
            settings_resp.status().as_u16(),
            200,
            "GET /settings must return HTTP 200 OK"
        );

        // Verify CREATE_NO_WINDOW: any AetherPlayer-spawned stremio-runtime.exe has ZERO visible OS windows!
        #[cfg(target_os = "windows")]
        if let Some(pid) = managed_streaming_server_pid() {
            assert_eq!(
                win32_window_probe::count_visible_windows_for_pid(pid),
                0,
                "Spawned stremio-runtime.exe (PID {pid}) MUST have ZERO visible console/app windows!"
            );
        }
    });

    // 4. Synchronously resolve & verify the real torrent stream OUTSIDE Tokio runtime
    let stream_input =
        StreamInput::torrent(info_hash.clone(), file_idx).with_sources(sources.clone());
    let resolved = bridge.resolve_and_verify(&stream_input).unwrap_or_else(|e| {
        panic!(
            "resolve_and_verify failed unexpectedly (must NEVER say 127.0.0.1:11470 kapalı): {e}"
        )
    });
    assert!(resolved.requires_server);
    assert_eq!(resolved.kind, StreamKind::TorrentServer);
    assert!(
        resolved.url.starts_with("http://127.0.0.1:11470/"),
        "Expected local 11470 stream URL, got {}",
        resolved.url
    );

    // 5. Register torrent trackers via warm_register_torrent_async() AND confirm server accepts
    //    POST /{infoHash}/create (HTTP 200) cleanly even on cold DHT bootstrap.
    let normalized_hash = resolved.info_hash.clone().unwrap();
    rt.block_on(async {
        let warm_ok = bridge
            .warm_register_torrent_async(&normalized_hash, &sources)
            .await;
        if !warm_ok {
            // Re-ensure server is online (guards against sibling unit test calling shutdown in parallel)
            let ensured = bridge
                .ensure_server_running_async()
                .await
                .expect("ensure_server_running_async must auto-heal if server restarted");
            assert!(ensured.online);

            // Cold DHT metadata fetch can exceed the 1.8s warm-up cap while engine stays registered;
            // verify directly with a generous timeout that POST /{hash}/create returns HTTP 200.
            let http = reqwest::Client::builder()
                .timeout(Duration::from_secs(12))
                .build()
                .unwrap();
            let payload = serde_json::json!({
                "torrent": {
                    "infoHash": normalized_hash,
                    "announce": [],
                },
                "peerSearch": {
                    "min": 40,
                    "max": 150,
                    "sources": [format!("dht:{normalized_hash}")],
                }
            });
            let resp = http
                .post(format!(
                    "{DEFAULT_STREAMING_SERVER_URL}/{normalized_hash}/create"
                ))
                .json(&payload)
                .send()
                .await
                .expect("POST /{hash}/create must succeed on auto-started local server");
            assert!(
                resp.status().is_success(),
                "POST /{normalized_hash}/create returned unexpected status {}",
                resp.status()
            );
            let body: serde_json::Value = resp
                .json()
                .await
                .expect("POST /{hash}/create must return JSON torrent metadata");
            assert_eq!(
                body.get("infoHash").and_then(|v| v.as_str()),
                Some(normalized_hash.as_str()),
                "Server /create response must echo registered infoHash"
            );
        }
    });

    if !was_already_online {
        shutdown_managed_streaming_server();
        assert!(
            managed_streaming_server_pid().is_none(),
            "Managed streaming server child must clean up completely on shutdown"
        );
    }
}

#[test]
fn live_imdb_advanced_discover_post_apocalyptic_and_turkish_concept_search() {
    use api::discover::{
        clear_discover_cache, fetch_imdb_advanced_discover, resolve_concept_keywords,
        search_smart_with_concepts, AdvancedDiscoverQuery, DiscoverTheme,
    };
    use api::stremio::{default_guest_addons, DiscoverSort, DiscoverYearRange, StremioClient};

    // 1. All 16 curated DiscoverTheme variants have clean metadata, verified IMDb keywords & loose parsing
    assert_eq!(
        DiscoverTheme::ALL.len(),
        16,
        "Expected all 16 curated DiscoverTheme variants"
    );
    for &theme in DiscoverTheme::ALL {
        assert!(!theme.id_str().is_empty());
        assert!(!theme.label_tr().is_empty());
        assert!(!theme.short_desc_tr().is_empty());
        assert!(
            !theme.imdb_keywords().is_empty() || !theme.imdb_any_genres().is_empty(),
            "Theme {:?} must define IMDb keywords or genres",
            theme
        );
        assert_eq!(
            DiscoverTheme::from_str_loose(theme.id_str()),
            Some(theme),
            "id_str round-trip failed for {:?}",
            theme
        );
        assert_eq!(
            DiscoverTheme::from_str_loose(theme.label_tr()),
            Some(theme),
            "label_tr round-trip failed for {:?}",
            theme
        );
    }
    assert_eq!(
        DiscoverTheme::from_str_loose("kıyamet sonrası"),
        Some(DiscoverTheme::PostApocalyptic)
    );

    // 2. Turkish concept resolver recognizes Post-Apocalyptic + media-type hints cleanly
    let c1 = resolve_concept_keywords("post-apokaliptik")
        .expect("resolve_concept_keywords must match 'post-apokaliptik'");
    assert_eq!(c1.theme, Some(DiscoverTheme::PostApocalyptic));
    assert_eq!(c1.label_tr, "Post-Apokaliptik");
    assert!(c1.imdb_keywords.iter().any(|k| k == "post-apocalypse"));

    let c2 = resolve_concept_keywords("post apokaliptik diziler")
        .expect("resolve_concept_keywords must match 'post apokaliptik diziler'");
    assert_eq!(c2.theme, Some(DiscoverTheme::PostApocalyptic));
    assert_eq!(c2.suggested_media_type.as_deref(), Some("series"));

    let rt = tokio_runtime();
    rt.block_on(async {
        clear_discover_cache();

        // 3. Live IMDb advancedTitleSearch: Post-Apocalyptic Series (2020s, IMDb >= 7.0)
        let series_q = AdvancedDiscoverQuery {
            media_type: "series".to_string(),
            genre: None,
            theme: Some(DiscoverTheme::PostApocalyptic),
            custom_keyword: None,
            year_range: DiscoverYearRange::Decade2020s,
            min_imdb: Some(7.0),
            sort: DiscoverSort::Recommended,
            after_cursor: None,
            limit: 24,
            ..Default::default()
        };
        let t_series = Instant::now();
        let series_page = fetch_imdb_advanced_discover(&series_q)
            .await
            .expect("Live IMDb Post-Apocalyptic series discover must succeed");
        let series_ms = t_series.elapsed().as_millis();
        assert!(
            series_page.items.len() >= 10,
            "Expected >= 10 Post-Apocalyptic series, got {} ({}ms)",
            series_page.items.len(),
            series_ms
        );
        let series_names: Vec<String> = series_page
            .items
            .iter()
            .map(|m| m.name.to_ascii_lowercase())
            .collect();
        let recognized_series = [
            "fallout",
            "the last of us",
            "silo",
            "paradise",
            "station eleven",
            "sweet tooth",
            "twisted metal",
            "the walking dead",
        ];
        assert!(
            recognized_series
                .iter()
                .any(|known| series_names.iter().any(|n| n.contains(known))),
            "Expected recognizable current Post-Apocalyptic series (Fallout / The Last of Us / Silo / etc.), got {:?}",
            &series_names[..series_names.len().min(10)]
        );
        for item in series_page.items.iter().take(10) {
            assert!(
                item.id.starts_with("tt"),
                "Expected IMDb tt-id, got {}",
                item.id
            );
            assert!(
                item.poster
                    .as_deref()
                    .map(|p| p.starts_with("http"))
                    .unwrap_or(false),
                "Expected valid poster URL for {}",
                item.name
            );
            assert!(
                item.release_info
                    .as_deref()
                    .map(|y| !y.trim().is_empty())
                    .unwrap_or(false),
                "Expected release year for {}",
                item.name
            );
            assert!(
                item.imdb_rating
                    .as_deref()
                    .and_then(|r| r.parse::<f32>().ok())
                    .map(|v| v >= 6.9)
                    .unwrap_or(false),
                "Expected IMDb rating >= 7.0 for {}, got {:?}",
                item.name,
                item.imdb_rating
            );
            assert!(
                item.description
                    .as_deref()
                    .map(|d| d.trim().len() >= 15)
                    .unwrap_or(false),
                "Expected non-empty plot description for {}",
                item.name
            );
        }

        // 4. Live IMDb advancedTitleSearch: Post-Apocalyptic Movies (IMDb >= 7.0)
        let movie_q = AdvancedDiscoverQuery {
            media_type: "movie".to_string(),
            genre: None,
            theme: Some(DiscoverTheme::PostApocalyptic),
            custom_keyword: None,
            year_range: DiscoverYearRange::All,
            min_imdb: Some(7.0),
            sort: DiscoverSort::Recommended,
            after_cursor: None,
            limit: 24,
            ..Default::default()
        };
        let movie_page = fetch_imdb_advanced_discover(&movie_q)
            .await
            .expect("Live IMDb Post-Apocalyptic movie discover must succeed");
        assert!(
            movie_page.items.len() >= 10,
            "Expected >= 10 Post-Apocalyptic movies, got {}",
            movie_page.items.len()
        );
        let movie_names: Vec<String> = movie_page
            .items
            .iter()
            .map(|m| m.name.to_ascii_lowercase())
            .collect();
        let recognized_movies = [
            "mad max",
            "furiosa",
            "28 years later",
            "28 days later",
            "a quiet place",
            "children of men",
            "the road",
            "i am legend",
            "wall-e",
            "war for the planet of the apes",
            "endgame",
            "flow",
        ];
        assert!(
            recognized_movies
                .iter()
                .any(|known| movie_names.iter().any(|n| n.contains(known))),
            "Expected recognizable Post-Apocalyptic movies, got {:?}",
            &movie_names[..movie_names.len().min(10)]
        );

        // 5. Cursor pagination (`after_cursor`) returns distinct page 2 with ZERO overlap
        let all_q1 = AdvancedDiscoverQuery {
            media_type: "all".to_string(),
            theme: Some(DiscoverTheme::PostApocalyptic),
            limit: 20,
            ..Default::default()
        };
        let p1 = fetch_imdb_advanced_discover(&all_q1)
            .await
            .expect("Post-Apocalyptic all page 1 must succeed");
        assert!(p1.has_next_page, "Expected has_next_page == true");
        let cursor = p1
            .next_cursor
            .clone()
            .expect("Expected non-empty next_cursor on page 1");
        let p2 = fetch_imdb_advanced_discover(&AdvancedDiscoverQuery {
            after_cursor: Some(cursor),
            ..all_q1
        })
        .await
        .expect("Post-Apocalyptic all page 2 must succeed");
        assert!(
            p2.items.len() >= 10,
            "Expected >= 10 page 2 items, got {}",
            p2.items.len()
        );
        let p1_ids: HashSet<&str> = p1.items.iter().map(|m| m.id.as_str()).collect();
        let overlap: Vec<&str> = p2
            .items
            .iter()
            .map(|m| m.id.as_str())
            .filter(|id| p1_ids.contains(id))
            .collect();
        assert!(
            overlap.is_empty(),
            "Cursor pagination page 2 overlapped page 1 IDs: {:?}",
            overlap
        );

        // 6. Live Turkish concept search: "post-apokaliptik" & "post apokaliptik diziler"
        let client = StremioClient::new();
        let addons = default_guest_addons();

        let search_any = search_smart_with_concepts(&client, &addons, "post-apokaliptik")
            .await
            .expect("Live concept search 'post-apokaliptik' must succeed");
        assert_eq!(search_any.concept_label_tr.as_deref(), Some("Post-Apokaliptik"));
        assert_eq!(search_any.concept_theme, Some(DiscoverTheme::PostApocalyptic));
        assert!(
            search_any.items.len() >= 12,
            "Expected >= 12 results for 'post-apokaliptik', got {}",
            search_any.items.len()
        );

        let search_series = search_smart_with_concepts(&client, &addons, "post apokaliptik diziler")
            .await
            .expect("Live concept search 'post apokaliptik diziler' must succeed");
        assert_eq!(
            search_series.concept_label_tr.as_deref(),
            Some("Post-Apokaliptik")
        );
        assert_eq!(
            search_series.concept_theme,
            Some(DiscoverTheme::PostApocalyptic)
        );
        assert_eq!(
            search_series.suggested_media_type.as_deref(),
            Some("series")
        );
        assert!(
            search_series.items.len() >= 12,
            "Expected >= 12 results for 'post apokaliptik diziler', got {}",
            search_series.items.len()
        );
        assert!(
            search_series
                .items
                .iter()
                .take(10)
                .filter(|m| m.media_type == "series")
                .count()
                >= 8,
            "Expected top results of 'post apokaliptik diziler' to prioritize series"
        );
    });
}

#[test]
fn proactive_prewarm_turkish_batch_and_zero_ms_cached_lookup() {
    use core::translate::{
        get_cached_turkish, get_cached_turkish_map, is_likely_turkish, prewarm_turkish_batch,
    };

    let sample_synopses = vec![
        "In a future, post-apocalyptic Los Angeles brought about by nuclear decimation, citizens must live in underground bunkers to protect themselves from radiation, mutants and bandits.".to_string(),
        "After a global pandemic destroys civilization, a hardened survivor takes charge of a fourteen-year-old girl who may be humanity's last hope.".to_string(),
        "Men and women live in a giant silo underground with several regulations which they believe are in place to protect them from the toxic and ruined world on the surface.".to_string(),
    ];

    let rt = tokio_runtime();
    rt.block_on(async {
        let _newly = prewarm_turkish_batch(sample_synopses.clone()).await;

        // 1. Single-key get_cached_turkish & bulk get_cached_turkish_map must hit in 0ms (< 1ms) with ZERO network!
        let t_single = Instant::now();
        for s in &sample_synopses {
            let tr = get_cached_turkish(s).unwrap_or_else(|| {
                panic!("Expected prewarmed synopsis to be cached in RAM/disk: {s}")
            });
            assert!(
                !tr.trim().is_empty() && !tr.eq_ignore_ascii_case(s),
                "Cached Turkish translation must differ from English source: '{tr}'"
            );
            assert!(
                is_likely_turkish(&tr),
                "Expected genuine Turkish translation from prewarm_turkish_batch, got: '{tr}'"
            );
        }
        let single_elapsed = t_single.elapsed();
        assert!(
            single_elapsed < Duration::from_millis(2),
            "get_cached_turkish for 3 prewarmed synopses took {:?} (must be < 1ms / 0ms cache hit)",
            single_elapsed
        );

        let t_bulk = Instant::now();
        let bulk_map = get_cached_turkish_map(&sample_synopses);
        let bulk_elapsed = t_bulk.elapsed();
        assert_eq!(
            bulk_map.len(),
            sample_synopses.len(),
            "get_cached_turkish_map must return all 3 cached translations"
        );
        assert!(
            bulk_elapsed < Duration::from_millis(2),
            "get_cached_turkish_map took {:?} (must be 0ms single-lock lookup)",
            bulk_elapsed
        );

        // 2. Second prewarm_turkish_batch call on already-cached synopses MUST skip network (0ms, empty delta)
        let t_repeat = Instant::now();
        let repeat_delta = prewarm_turkish_batch(sample_synopses.clone()).await;
        let repeat_elapsed = t_repeat.elapsed();
        assert!(
            repeat_delta.is_empty(),
            "Repeat prewarm_turkish_batch on already-cached texts must perform 0 translations"
        );
        assert!(
            repeat_elapsed < Duration::from_millis(5),
            "Repeat prewarm_turkish_batch on cached texts took {:?} (expected instant cache skip)",
            repeat_elapsed
        );
    });
}

#[test]
fn balanced_hover_maximized_config_and_ai_sub_backup_redaction() {
    use core::config::{AiSubtitleProvider, AiSubtitleTone, AppConfig, HoverDelayMode};
    use core::library::{export_backup_json, import_backup_json, LibraryStore};

    // 1. HoverDelayMode exact timings & AppConfig defaults
    assert_eq!(HoverDelayMode::Fast800ms.delay_ms(), Some(800));
    assert_eq!(HoverDelayMode::Balanced1200ms.delay_ms(), Some(1150));
    assert_eq!(HoverDelayMode::Slow1800ms.delay_ms(), Some(1750));
    assert_eq!(HoverDelayMode::ManualOnly.delay_ms(), None);

    let default_cfg = AppConfig::default();
    assert_eq!(default_cfg.hover_delay_mode, HoverDelayMode::Balanced1200ms);
    assert!(
        default_cfg.start_maximized,
        "AppConfig::default().start_maximized must be true"
    );
    assert_eq!(default_cfg.ai_sub.provider, AiSubtitleProvider::Auto);
    assert_eq!(default_cfg.ai_sub.tone, AiSubtitleTone::NaturalCinema);
    assert_eq!(default_cfg.ai_sub.batch_size, 35);
    assert_eq!(default_cfg.ai_sub.context_window, 3);

    // 2. Legacy config.json (missing hover_delay_mode, start_maximized, ai_sub) deserializes cleanly
    let legacy_json = r#"{
        "theme": "fusion",
        "ui_scale": "standard",
        "preferred_lang": "tr"
    }"#;
    let parsed_legacy: AppConfig =
        serde_json::from_str(legacy_json).expect("legacy config.json must parse cleanly");
    assert_eq!(parsed_legacy.hover_delay_mode, HoverDelayMode::Balanced1200ms);
    assert!(parsed_legacy.start_maximized);
    assert!(!parsed_legacy.has_debrid);
    assert_eq!(parsed_legacy.ai_sub.provider, AiSubtitleProvider::Auto);
    assert_eq!(parsed_legacy.ai_sub.tone, AiSubtitleTone::NaturalCinema);

    // 3. export_backup_json MUST redact ai_sub.api_key so secrets never leak to disk
    let mut cfg_with_secret = AppConfig::default();
    cfg_with_secret.ai_sub.provider = AiSubtitleProvider::Gemini;
    cfg_with_secret.ai_sub.api_key = "AIzaSyQA_SUPER_SECRET_KEY_99999".to_string();
    cfg_with_secret.ai_sub.model = "gemini-2.5-flash".to_string();
    let backup_json = export_backup_json(&cfg_with_secret, &LibraryStore::default())
        .expect("export_backup_json must succeed");
    assert!(
        !backup_json.contains("AIzaSyQA_SUPER_SECRET_KEY_99999"),
        "export_backup_json MUST NEVER serialize ai_sub.api_key!"
    );
    let restored = import_backup_json(&backup_json).expect("import_backup_json must succeed");
    assert!(
        restored.config.ai_sub.api_key.is_empty(),
        "Restored backup config must have empty api_key"
    );
    assert_eq!(restored.config.ai_sub.provider, AiSubtitleProvider::Gemini);
    assert_eq!(restored.config.ai_sub.model, "gemini-2.5-flash");

    // 4. Static verification of stillness-dwell (10px), post-scroll cooldown (450ms) & maximized launch in src/app.rs
    let root = manifest_dir();
    let app_src = fs::read_to_string(root.join("src/app.rs")).unwrap();
    for token in [
        "HOVER_POST_SCROLL_COOLDOWN_MS: u64 = 450",
        "HOVER_STILLNESS_MOVE_THRESHOLD_PX: f32 = 10.0",
        "HOVER_SILENT_PREWARM_DELAY_MS: u64 = 120",
        "HOVER_TRAILER_DECODE_DELAY_MS: u64 = 150",
        "pub fn exceeds_hover_stillness_threshold",
        "pub fn should_suppress_auto_hover",
        "is_window_active()",
        "WindowBounds::Maximized",
    ] {
        assert!(
            app_src.contains(token),
            "src/app.rs missing required balanced-hover / maximized token: {token}"
        );
    }
}

#[test]
fn ai_subtitle_zero_google_translate_audit_and_mock_llm_pipeline() {
    use core::ai_subtitles::{
        discover_ffmpeg_path, is_text_subtitle_codec, resolve_active_backend,
        translate_cues_with_ai_progressive, AiSubtitleConfig, AiSubtitleError, AiSubtitleProvider,
        AiSubtitleTone, MediaSubtitleContext,
    };
    use core::subtitles::SubtitleCue;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. User-choice contract: GoogleTranslate is opt-in (default is Auto), zero API key required,
    //    and legacy hardcoded translation endpoints never leak into subtitles.rs / player UI files.
    let root = manifest_dir();
    assert_eq!(AiSubtitleProvider::default(), AiSubtitleProvider::Auto);
    for free_p in [
        AiSubtitleProvider::Auto,
        AiSubtitleProvider::FreeCloud,
        AiSubtitleProvider::GoogleTranslate,
        AiSubtitleProvider::BuiltinLocal,
    ] {
        assert!(!free_p.needs_api_key(), "{free_p:?} must not require an API key");
        assert!(AiSubtitleProvider::ALL.contains(&free_p));
    }
    for rel in [
        "src/core/subtitles.rs",
        "src/ui/cinema_player.rs",
        "src/ui/player_panel.rs",
    ] {
        let src = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("Failed to read {rel}: {e}"));
        let code_only = src.split("#[cfg(test)]").next().unwrap_or(&src);
        let lower = code_only.to_ascii_lowercase();
        assert!(
            !lower.contains("translate.googleapis.com")
                && !lower.contains("translate_api_base"),
            "{rel} must NOT hardcode Google Translate GTX URLs!"
        );
    }

    // 2. Verify Stremio FFmpeg discovery & text vs bitmap subtitle codec filtering
    assert!(is_text_subtitle_codec(Some("subrip")));
    assert!(is_text_subtitle_codec(Some("ass")));
    assert!(is_text_subtitle_codec(Some("webvtt")));
    assert!(!is_text_subtitle_codec(Some("hdmv_pgs_subtitle")));
    assert!(!is_text_subtitle_codec(Some("dvd_subtitle")));
    if std::env::var_os("CI").is_none() {
        assert!(
            discover_ffmpeg_path().is_some(),
            "Expected local Stremio ffmpeg.exe to be discovered for embedded subtitle extraction"
        );
    }

    // 3. Verify explicit unconfigured provider returns NotConfigured (NEVER falls back to Google Translate)
    let rt = tokio_runtime();
    rt.block_on(async {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap();

        let bad_ollama = AiSubtitleConfig {
            provider: AiSubtitleProvider::Ollama,
            api_key: String::new(),
            base_url: "http://127.0.0.1:1".to_string(),
            model: String::new(),
            batch_size: 35,
            context_window: 3,
            tone: AiSubtitleTone::NaturalCinema,
            ..Default::default()
        };
        let err = resolve_active_backend(&bad_ollama, &http)
            .await
            .expect_err("Unreachable Ollama must fail cleanly with typed error");
        assert!(
            matches!(
                err,
                AiSubtitleError::NotConfigured(_) | AiSubtitleError::Network(_)
            ),
            "Unexpected error variant: {:?}",
            err
        );

        // 4. End-to-end progressive multi-batch AI translation against local mock OpenAI-compatible LLM
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let req_count = Arc::new(AtomicUsize::new(0));
        let req_count_srv = Arc::clone(&req_count);

        let server_task = tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let req_count_inner = Arc::clone(&req_count_srv);
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut content_len: Option<usize> = None;
                    let mut header_end: Option<usize> = None;

                    while let Ok(n) = sock.read(&mut chunk).await {
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&chunk[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let hdrs = String::from_utf8_lossy(&raw[..pos]);
                                for line in hdrs.lines() {
                                    if let Some((k, v)) = line.split_once(':') {
                                        if k.eq_ignore_ascii_case("content-length") {
                                            content_len = v.trim().parse::<usize>().ok();
                                        }
                                    }
                                }
                            }
                        }
                        if let (Some(he), Some(cl)) = (header_end, content_len) {
                            if raw.len() >= he + cl {
                                break;
                            }
                        }
                    }

                    req_count_inner.fetch_add(1, Ordering::SeqCst);
                    let body_str = header_end
                        .map(|he| String::from_utf8_lossy(&raw[he..]).to_string())
                        .unwrap_or_default();

                    let mut translated_items = Vec::new();
                    let mut compact_lines = Vec::new();
                    if let Ok(req_json) = serde_json::from_str::<serde_json::Value>(&body_str) {
                        if let Some(user_msg) = req_json["messages"][1]["content"].as_str() {
                            if let Some(json_start) = user_msg.find("{\"items\":") {
                                if let Ok(inner) = serde_json::from_str::<serde_json::Value>(
                                    &user_msg[json_start..],
                                ) {
                                    if let Some(arr) = inner["items"].as_array() {
                                        for item in arr {
                                            if let (Some(id), Some(en)) =
                                                (item["id"].as_u64(), item["en"].as_str())
                                            {
                                                translated_items.push(serde_json::json!({
                                                    "id": id,
                                                    "tr": format!("Türkçe satır {id}: {en}")
                                                }));
                                            }
                                        }
                                    }
                                }
                            } else if let Some(compact_pos) = user_msg.find("Satırlar:\n") {
                                for line in user_msg[compact_pos + "Satırlar:\n".len()..].lines() {
                                    if let Some((id_str, en)) = line.split_once('|') {
                                        if let Ok(id) = id_str.trim().parse::<u64>() {
                                            compact_lines.push(format!("{id}|Türkçe satır {id}: {}", en.trim()));
                                        }
                                    }
                                }
                            }
                        }
                    }

                    let assistant_content = if !compact_lines.is_empty() {
                        compact_lines.join("\n")
                    } else {
                        serde_json::json!({ "items": translated_items }).to_string()
                    };
                    let resp_body = serde_json::json!({
                        "choices": [{
                            "message": { "role": "assistant", "content": assistant_content }
                        }]
                    })
                    .to_string();
                    let http_resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_body.len(),
                        resp_body
                    );
                    let _ = sock.write_all(http_resp.as_bytes()).await;
                });
            }
        });

        // 22 cues -> Batch 0 = 12 cues (fast-start partial VTT), Batch 1 = 10 cues (final VTT)
        let cues: Vec<SubtitleCue> = (1..=22)
            .map(|i| SubtitleCue {
                start_sec: (i as f64) * 2.0,
                end_sec: (i as f64) * 2.0 + 1.8,
                text: format!("<i>Survivor line {i} in the wasteland.</i>"),
            })
            .collect();

        let cfg = AiSubtitleConfig {
            provider: AiSubtitleProvider::OpenAiCompatible,
            api_key: "sk-qa-local-test".to_string(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: "qa-mock-cinema-tr".to_string(),
            batch_size: 20,
            context_window: 3,
            tone: AiSubtitleTone::NaturalCinema,
            ..Default::default()
        };
        let media_ctx = MediaSubtitleContext {
            title: "Fallout".to_string(),
            media_type: "series".to_string(),
            season: Some(1),
            episode: Some(1),
            extra_note: None,
        };
        let unique_source = format!(
            "qa-integration-ai-sub-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );

        let mut progress_events = Vec::new();
        let final_prog = translate_cues_with_ai_progressive(
            &http,
            &cfg,
            77,
            &cues,
            &media_ctx,
            &unique_source,
            true,
            Arc::new(AtomicBool::new(false)),
            |p| progress_events.push(p),
        )
        .await
        .expect("Progressive AI subtitle translation must succeed against mock LLM");

        assert!(
            progress_events.len() >= 2,
            "Expected >= 2 progressive emissions (partial fast-start + final), got {}",
            progress_events.len()
        );
        assert!(
            progress_events[0].is_partial && progress_events[0].translated_cues == 12,
            "Expected fast-start Batch 0 to emit 12 translated cues, got {:?}",
            progress_events[0]
        );
        assert!(!final_prog.is_partial && final_prog.percent == 100 && !final_prog.from_cache);
        assert!(final_prog.vtt_path.is_file(), "Final TR VTT must exist on disk");
        assert!(
            final_prog
                .dual_vtt_path
                .as_ref()
                .map(|p| p.is_file())
                .unwrap_or(false),
            "Final Dual TR+EN VTT must exist on disk"
        );
        let vtt_body = fs::read_to_string(&final_prog.vtt_path).unwrap();
        assert!(vtt_body.contains("WEBVTT"));
        assert!(vtt_body.contains("Türkçe satır 1:"));
        assert!(vtt_body.contains("Türkçe satır 22:"));
        assert_eq!(
            req_count.load(Ordering::SeqCst),
            2,
            "Expected exactly 2 LLM batch requests for 22 cues (12 + 10)"
        );

        // 5. Second run on same source_key MUST hit disk cache in 0ms with 0 extra LLM requests
        let t_cache = Instant::now();
        let cached_prog = translate_cues_with_ai_progressive(
            &http,
            &cfg,
            78,
            &cues,
            &media_ctx,
            &unique_source,
            true,
            Arc::new(AtomicBool::new(false)),
            |_| {},
        )
        .await
        .expect("Cached AI subtitle run must succeed");
        let cache_ms = t_cache.elapsed().as_millis();
        assert!(cached_prog.from_cache, "Second run must report from_cache == true");
        assert_eq!(
            req_count.load(Ordering::SeqCst),
            2,
            "Cached AI subtitle run must make ZERO network requests"
        );
        assert!(
            cache_ms < 50,
            "Cached AI subtitle run took {}ms (expected fast local disk hit)",
            cache_ms
        );

        // Clean up temporary QA VTT artifacts from %APPDATA%\aether-gpui\ai-subs
        let _ = fs::remove_file(&final_prog.vtt_path);
        if let Some(ref dp) = final_prog.dual_vtt_path {
            let _ = fs::remove_file(dp);
        }

        // 6. Cooperative cancellation returns AiSubtitleError::Cancelled cleanly
        let cancel_flag = Arc::new(AtomicBool::new(true));
        let cancel_res = translate_cues_with_ai_progressive(
            &http,
            &cfg,
            79,
            &cues,
            &media_ctx,
            &format!("{unique_source}-cancel"),
            false,
            cancel_flag,
            |_| {},
        )
        .await;
        assert_eq!(cancel_res, Err(AiSubtitleError::Cancelled));

        server_task.abort();
    });
}

#[test]
fn brand_assets_valid_png_ico_seven_frames_and_transparent_corners() {
    let root = manifest_dir();
    let brand_dir = root.join("assets").join("brand");
    let logo_512_path = brand_dir.join("aether_logo.png");
    let logo_128_path = brand_dir.join("aether_logo_128.png");
    let ico_path = brand_dir.join("aether_icon.ico");

    for p in [&logo_512_path, &logo_128_path, &ico_path] {
        assert!(p.is_file(), "Missing required brand asset: {}", p.display());
    }

    // 1. Validate PNG headers, exact dimensions, transparent corners, and opaque non-empty center
    for (path, expected_dim) in [(&logo_512_path, 512u32), (&logo_128_path, 128u32)] {
        let bytes = fs::read(path).unwrap_or_else(|e| panic!("Read {}: {e}", path.display()));
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "{} must start with valid PNG magic header",
            path.display()
        );
        let rgba = image::load_from_memory(&bytes)
            .unwrap_or_else(|e| panic!("Decode PNG {}: {e}", path.display()))
            .to_rgba8();
        assert_eq!(
            (rgba.width(), rgba.height()),
            (expected_dim, expected_dim),
            "{} must be {}x{}, got {}x{}",
            path.display(),
            expected_dim,
            expected_dim,
            rgba.width(),
            rgba.height()
        );
        for (cx, cy) in [
            (0, 0),
            (expected_dim - 1, 0),
            (0, expected_dim - 1),
            (expected_dim - 1, expected_dim - 1),
        ] {
            let alpha = rgba.get_pixel(cx, cy).0[3];
            assert_eq!(
                alpha, 0,
                "{} corner ({cx},{cy}) must be fully transparent (alpha=0), got alpha={alpha}",
                path.display()
            );
        }
        let center = rgba.get_pixel(expected_dim / 2, expected_dim / 2).0;
        assert!(
            center[3] >= 200,
            "{} center pixel must be opaque, got RGBA={center:?}",
            path.display()
        );
    }

    // 2. Validate 7-frame multi-resolution ICO header, dimensions, 32-bit BGRA/PNG payloads & transparent corners
    let ico = fs::read(&ico_path).expect("read aether_icon.ico");
    assert!(ico.len() >= 6 + 7 * 16, "aether_icon.ico truncated");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let frame_count = u16::from_le_bytes([ico[4], ico[5]]);
    assert_eq!(reserved, 0, "ICO reserved word must be 0");
    assert_eq!(ico_type, 1, "ICO type must be 1 (icon)");
    assert_eq!(frame_count, 7, "aether_icon.ico must contain exactly 7 frames");

    let mut dims = Vec::new();
    for i in 0..usize::from(frame_count) {
        let base = 6 + i * 16;
        let w = if ico[base] == 0 { 256u32 } else { u32::from(ico[base]) };
        let h = if ico[base + 1] == 0 { 256u32 } else { u32::from(ico[base + 1]) };
        let planes = u16::from_le_bytes([ico[base + 4], ico[base + 5]]);
        let bit_count = u16::from_le_bytes([ico[base + 6], ico[base + 7]]);
        let bytes_in_res = u32::from_le_bytes([
            ico[base + 8],
            ico[base + 9],
            ico[base + 10],
            ico[base + 11],
        ]) as usize;
        let image_offset = u32::from_le_bytes([
            ico[base + 12],
            ico[base + 13],
            ico[base + 14],
            ico[base + 15],
        ]) as usize;

        assert_eq!(w, h, "ICO frame {i} must be square ({w}x{h})");
        assert_eq!(planes, 1, "ICO frame {i} wPlanes must be 1");
        assert_eq!(bit_count, 32, "ICO frame {i} wBitCount must be 32");
        assert!(
            image_offset + bytes_in_res <= ico.len() && bytes_in_res >= 40,
            "ICO frame {i} ({w}x{h}) payload bounds out of range"
        );
        let payload = &ico[image_offset..image_offset + bytes_in_res];

        if w == 256 {
            assert!(
                payload.starts_with(b"\x89PNG\r\n\x1a\n"),
                "256x256 ICO frame must be PNG-encoded"
            );
            let png = image::load_from_memory(payload)
                .expect("decode 256x256 ICO PNG frame")
                .to_rgba8();
            assert_eq!((png.width(), png.height()), (256, 256));
            assert_eq!(png.get_pixel(0, 0).0[3], 0, "256x256 ICO top-left corner must be transparent");
            assert_eq!(png.get_pixel(255, 255).0[3], 0, "256x256 ICO bottom-right corner must be transparent");
        } else {
            let bi_size = u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
            let bi_w = i32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
            let bi_h = i32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]);
            let bi_bpp = u16::from_le_bytes([payload[14], payload[15]]);
            assert_eq!(bi_size, 40, "ICO DIB frame {w}x{h} must have 40-byte BITMAPINFOHEADER");
            assert_eq!(bi_w, w as i32);
            assert_eq!(bi_h, (h * 2) as i32, "ICO DIB biHeight must be 2*h (XOR + AND masks)");
            assert_eq!(bi_bpp, 32);
            // Bottom-up 32-bit BGRA XOR mask begins at offset 40; verify bottom-left and bottom-right alpha == 0
            let bl_alpha = payload[40 + 3];
            let br_alpha = payload[40 + ((w as usize - 1) * 4) + 3];
            assert_eq!(bl_alpha, 0, "ICO DIB {w}x{h} bottom-left corner must be transparent");
            assert_eq!(br_alpha, 0, "ICO DIB {w}x{h} bottom-right corner must be transparent");
        }
        dims.push(w);
    }
    dims.sort_unstable();
    assert_eq!(
        dims,
        vec![16, 24, 32, 48, 64, 128, 256],
        "aether_icon.ico must include standard Windows icon sizes 16..=256"
    );

    // 3. Verify pure-Rust PE resource embedding in build.rs & Win32 icon wiring
    let build_rs = fs::read_to_string(root.join("build.rs")).expect("read build.rs");
    for token in [
        "cargo:rerun-if-changed=assets/brand/aether_icon.ico",
        "RT_ICON",
        "RT_GROUP_ICON",
        "RT_MANIFEST",
        "aether_resources.res",
    ] {
        assert!(build_rs.contains(token), "build.rs missing '{token}'");
    }

    let video_host_rs =
        fs::read_to_string(root.join("src/player/video_host.rs")).expect("read video_host.rs");
    assert!(
        video_host_rs.contains("pub fn apply_window_icon_to_gpui_hwnd")
            && video_host_rs.contains("pub fn set_window_always_on_top"),
        "src/player/video_host.rs must expose apply_window_icon_to_gpui_hwnd & set_window_always_on_top"
    );

    let app_rs = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_rs.split("#[cfg(test)]").next().unwrap_or(&app_rs);
    for token in [
        "assets/brand/aether_logo_128.png",
        "apply_window_icon_to_gpui_hwnd",
        "set_window_always_on_top",
        "decode_brand_logo_bgra",
    ] {
        assert!(app_prod.contains(token), "src/app.rs missing brand/window wiring '{token}'");
    }
}

#[test]
fn performance_invariants_lru_cache_pooled_http_zero_wakeup_mpv_tuning_and_disk_prune() {
    let root = manifest_dir();

    // 1. BoundedLruImageCache (260 cap) wired in app.rs & ui/mod.rs; ZERO RetainAllImageCache
    let ui_mod_src = fs::read_to_string(root.join("src/ui/mod.rs")).expect("read src/ui/mod.rs");
    assert!(
        ui_mod_src.contains("pub mod image_cache;"),
        "src/ui/mod.rs must export pub mod image_cache;"
    );

    let img_cache_src =
        fs::read_to_string(root.join("src/ui/image_cache.rs")).expect("read src/ui/image_cache.rs");
    for token in [
        "pub const DEFAULT_MAX_IMAGES: usize = 160;",
        "pub struct BoundedLruImageCache",
        "pub fn clear_all",
        "drop_image",
    ] {
        assert!(
            img_cache_src.contains(token),
            "src/ui/image_cache.rs missing '{token}'"
        );
    }

    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    assert!(
        app_prod.contains("BoundedLruImageCache"),
        "src/app.rs must use BoundedLruImageCache"
    );
    assert!(
        !app_prod.contains("RetainAllImageCache"),
        "src/app.rs MUST NOT use unbounded RetainAllImageCache!"
    );

    // 2. Pooled AI subtitle HTTP client in app.rs; ZERO reqwest::Client::new() in app.rs production code
    assert!(
        app_prod.contains("ai_subtitle_pooled_client()"),
        "src/app.rs must use ai_subtitle_pooled_client()"
    );
    assert!(
        !app_prod.contains("reqwest::Client::new()"),
        "src/app.rs MUST NOT construct unpooled reqwest::Client::new()!"
    );
    let c1 = core::ai_subtitles::ai_subtitle_pooled_client() as *const reqwest::Client;
    let c2 = core::ai_subtitles::ai_subtitle_pooled_client() as *const reqwest::Client;
    assert_eq!(c1, c2, "ai_subtitle_pooled_client() must return a single shared static Client");

    // 3. Zero-wakeup idle fullscreen cinema helper in app.rs
    assert!(
        app_prod.contains("fn should_notify_mpv_update(")
            && app_prod.contains("let should_notify = should_notify_mpv_update("),
        "src/app.rs must gate on_mpv_state_update notifications via should_notify_mpv_update"
    );

    // 4. Runtime MPV stream tuning options in player/mpv_ffi.rs
    let opts = player::mpv_ffi::MPV_STREAM_TUNING_OPTIONS;
    assert_eq!(opts.len(), 11, "Expected 11 MPV_STREAM_TUNING_OPTIONS entries");
    for expected_key in [
        "demuxer-thread",
        "demuxer-readahead-secs",
        "demuxer-lavf-probesize",
        "demuxer-lavf-analyzeduration",
        "hwdec-codecs",
        "hr-seek",
        "hr-seek-framedrop",
        "cache-pause-initial",
        "cache-pause-wait",
        "initial-audio-sync",
        "stream-lavf-o",
    ] {
        assert!(
            opts.iter().any(|&(k, _)| k == expected_key),
            "MPV_STREAM_TUNING_OPTIONS missing '{expected_key}'"
        );
    }
    assert!(
        opts.iter().any(|&(k, v)| k == "cache-pause-wait" && v == "0.5"),
        "MPV_STREAM_TUNING_OPTIONS must set cache-pause-wait=0.5 for Jet-Start playback"
    );

    // 5. Disk poster cache bounds & pruning helpers in src/main.rs
    let main_src = fs::read_to_string(root.join("src/main.rs")).expect("read src/main.rs");
    let main_prod = main_src.split("#[cfg(test)]").next().unwrap_or(&main_src);
    for token in [
        "pub const DISK_IMAGE_CACHE_MAX_FILES: usize = 500;",
        "pub const DISK_IMAGE_CACHE_MAX_BYTES: u64 = 200 * 1024 * 1024;",
        "pub struct DiskImageCacheStats",
        "pub fn disk_cache_dir()",
        "pub fn prune_disk_image_cache_if_needed(",
        "pub fn disk_image_cache_stats()",
        "pub fn clear_disk_image_cache()",
        "aether-img-prune",
    ] {
        assert!(
            main_prod.contains(token),
            "src/main.rs missing disk cache pruning token '{token}'"
        );
    }
}

#[test]
fn flagship_settings_tabs_palette_binge_player_and_static_hygiene_audit() {
    let root = manifest_dir();

    // 1. Settings 4-tab architecture & System/Brand/Cache cards
    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let settings_src = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read src/ui/addons_settings.rs");
    for token in [
        "pub enum SettingsTab",
        "SettingsTab::Appearance",
        "SettingsTab::PlaybackGpu",
        "SettingsTab::AiSubtitles",
        "SettingsTab::BackupSystem",
        "\"Görünüm\"",
        "\"Oynatma & GPU\"",
        "\"AI Altyazı\"",
        "\"Yedek & Sistem\"",
        "pub fn from_cli(",
        "--settings-tab=",
        "--demo-player-popover=",
    ] {
        assert!(app_src.contains(token), "src/app.rs missing settings/QA token '{token}'");
    }
    for token in [
        "SettingsTab::ALL",
        "addons_scroll",
        "settings_scroll",
        "brand_logo",
        "Önbelleği Temizle",
        "clear_all_image_caches",
        "AI Altyazı Çevirisi",
    ] {
        assert!(
            settings_src.contains(token),
            "src/ui/addons_settings.rs missing '{token}'"
        );
    }

    // 2. Expanded Ctrl+K Command Palette commands
    let palette_src = fs::read_to_string(root.join("src/ui/command_palette.rs"))
        .expect("read src/ui/command_palette.rs");
    for token in [
        "OpenSettingsTab(SettingsTab)",
        "ToggleAlwaysOnTop",
        "OpenDiscoverTheme(DiscoverTheme)",
        "AI Altyazı Ayarları",
        "Görünüm & Tema Ayarları",
        "Oynatma & GPU Ayarları",
        "Yedek & Önbellek Ayarları",
        "Her Zaman Üstte Aç / Kapat",
        "Post-Apokaliptik Keşfet",
        "Siberpunk & YZ Keşfet",
        "Zaman Yolculuğu Keşfet",
        "Psikolojik Gerilim Keşfet",
    ] {
        assert!(
            palette_src.contains(token),
            "src/ui/command_palette.rs missing '{token}'"
        );
    }

    // 3. In-Player Binge Controls (Bölümler, Kaynaklar, ? Shortcuts, Üstte, Sonraki Kaynağı Dene)
    let player_src = fs::read_to_string(root.join("src/ui/cinema_player.rs"))
        .expect("read src/ui/cinema_player.rs");
    for token in [
        "\"Bölümler\"",
        "\"Kaynaklar\"",
        "\"cinema-top-pin-btn\"",
        "\"Klavye Kısayolları\"",
        "\"Sonraki Kaynağı Dene\"",
        "\"Oynatılıyor\"",
        "\"Aktif\"",
        "toggle_player_episodes_popover",
        "open_player_recovery_overlay",
        "toggle_player_shortcuts_overlay",
        "toggle_always_on_top",
        "skip_to_next_stream_candidate",
        "adjust_volume_by_wheel",
    ] {
        assert!(
            player_src.contains(token),
            "src/ui/cinema_player.rs missing in-player control token '{token}'"
        );
    }

    // 4. Shell Brand Lockup + Back/Forward + Mini Now-Playing, Home remaining time, Detail Benzer Yapımlar
    let shell_src = fs::read_to_string(root.join("src/ui/shell.rs")).expect("read shell.rs");
    for token in [
        "brand_logo",
        "can_go_back",
        "can_go_forward",
        "go_forward",
        "topbar-forward-btn",
    ] {
        assert!(shell_src.contains(token), "src/ui/shell.rs missing '{token}'");
    }

    let home_src = fs::read_to_string(root.join("src/ui/home.rs")).expect("read home.rs");
    assert!(
        home_src.contains("dk kaldı"),
        "src/ui/home.rs must format Continue Watching remaining time ('dk kaldı')"
    );

    let detail_src = fs::read_to_string(root.join("src/ui/detail.rs")).expect("read detail.rs");
    for token in ["Benzer Yapımlar", "detail_similar_scroll", "Kaldığın Yer", "İzlendi"] {
        assert!(detail_src.contains(token), "src/ui/detail.rs missing '{token}'");
    }

    // 5. Holistic static hygiene audit across ALL src/ui/** + src/app.rs:
    //    ZERO Unicode emojis, ZERO session.email UI leaks, ZERO Google Translate subtitle refs
    let mut ui_files = Vec::new();
    collect_rs_files(&root.join("src").join("ui"), &mut ui_files);
    assert!(
        ui_files.iter().any(|p| p.ends_with("image_cache.rs")),
        "src/ui/image_cache.rs must be present in src/ui/** scan"
    );

    for file in &ui_files {
        let raw = fs::read_to_string(file).unwrap();
        let prod = raw.split("#[cfg(test)]").next().unwrap_or(&raw);
        assert!(
            !prod.contains("session.email"),
            "{} MUST NOT leak session.email directly in UI (use display_username())",
            file.display()
        );
        for (idx, line) in raw.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_disallowed_emoji_char(ch),
                    "{}:{} contains disallowed emoji U+{:04X}",
                    file.display(),
                    idx + 1,
                    ch as u32
                );
            }
        }
    }

    // Free provider choice contract: 4 zero-key options with Auto default & optional Model/API Key
    assert_eq!(
        core::config::AiSubtitleProvider::default(),
        core::config::AiSubtitleProvider::Auto
    );
    for free_p in [
        core::config::AiSubtitleProvider::Auto,
        core::config::AiSubtitleProvider::FreeCloud,
        core::config::AiSubtitleProvider::GoogleTranslate,
        core::config::AiSubtitleProvider::BuiltinLocal,
    ] {
        assert!(!free_p.needs_api_key());
        assert!(core::config::AiSubtitleProvider::ALL.contains(&free_p));
    }
    assert!(
        settings_src.contains("İsteğe Bağlı"),
        "src/ui/addons_settings.rs must keep Model & API Key optional ('İsteğe Bağlı')"
    );
    for rel in [
        "src/core/subtitles.rs",
        "src/ui/cinema_player.rs",
        "src/ui/player_panel.rs",
        "src/ui/addons_settings.rs",
    ] {
        let raw = fs::read_to_string(root.join(rel)).unwrap();
        let prod = raw.split("#[cfg(test)]").next().unwrap_or(&raw).to_ascii_lowercase();
        assert!(
            !prod.contains("translate.googleapis.com"),
            "{rel} must not hardcode translate.googleapis.com directly!"
        );
    }
}

#[test]
fn html_entity_decoder_and_metahub_logo_url_preserve_urls() {
    use api::stremio::metahub_logo_url;
    use core::translate::decode_html_entities;

    // Exact regression from Fool Night credits
    assert_eq!(decode_html_entities("Jun&apos;ya Enoki"), "Jun'ya Enoki");

    // Numeric decimal, hex (lower/upper), typographic named entities, and double-encoded entities
    assert_eq!(
        decode_html_entities("It&#39;s &#x27;Fool Night&#X27; &mdash; &ldquo;Act&nbsp;1&rdquo; &ndash; &lsquo;ok&rsquo;&hellip;"),
        "It's 'Fool Night' \u{2014} \"Act 1\" \u{2013} 'ok'\u{2026}"
    );
    assert_eq!(
        decode_html_entities("&lt;b&gt;Rock &amp; Roll&lt;/b&gt; &quot;Live&quot;"),
        "<b>Rock & Roll</b> \"Live\""
    );
    assert_eq!(
        decode_html_entities("Jun&amp;apos;ya Enoki"),
        "Jun'ya Enoki"
    );

    // Raw ampersands and URL query parameters MUST stay intact
    let query_url = "https://images.metahub.space/background/medium/tt43613803/img?w=1920&h=1080&quality=90&fmt=jpg";
    assert_eq!(decode_html_entities(query_url), query_url);
    assert_eq!(decode_html_entities("Law & Order: SVU"), "Law & Order: SVU");

    // Metahub transparent ClearLogo URL helper
    assert_eq!(
        metahub_logo_url("tt43613803").as_deref(),
        Some("https://images.metahub.space/logo/medium/tt43613803/img")
    );
    assert_eq!(
        metahub_logo_url("tt12637874").as_deref(),
        Some("https://images.metahub.space/logo/medium/tt12637874/img")
    );
    assert_eq!(metahub_logo_url("kitsu:45678"), None);
    assert_eq!(metahub_logo_url("tt123"), None);
}

#[test]
fn detail_redesign_apple_tv_infuse_invariants() {
    let root = manifest_dir();
    let detail_raw = fs::read_to_string(root.join("src/ui/detail.rs"))
        .expect("read src/ui/detail.rs");
    let detail_prod = detail_raw.split("#[cfg(test)]").next().unwrap_or(&detail_raw);
    let detail_code_only: String = detail_prod
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");

    for required in [
        "metahub_logo_url",
        "OpenDropdown::DetailWatchMenu",
        "detail_sources_open",
        "detail_sources_scroll",
        "play_episode_smart",
        "open_sources_for_episode",
        "render_reviews_editorial_section",
        "decode_html_entities",
        "\"ÖNERİLEN\"",
        "detail-hero-stage",
        "detail-sources-sheet",
    ] {
        assert!(
            detail_code_only.contains(required),
            "src/ui/detail.rs missing Detail redesign invariant '{required}'"
        );
    }

    assert!(
        !detail_code_only.contains("Skor "),
        "src/ui/detail.rs must contain ZERO legacy 'Skor ' spotlight cards"
    );
    assert!(
        !detail_code_only.contains("border_l_1"),
        "src/ui/detail.rs must contain ZERO legacy split-column border_l_1 admin dump"
    );

    let reviews_raw = fs::read_to_string(root.join("src/ui/reviews.rs"))
        .expect("read src/ui/reviews.rs");
    let reviews_prod = reviews_raw.split("#[cfg(test)]").next().unwrap_or(&reviews_raw);
    for required in ["pub fn render_reviews_editorial_section", "decode_html_entities"] {
        assert!(
            reviews_prod.contains(required),
            "src/ui/reviews.rs missing '{required}'"
        );
    }

    let app_raw = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_raw.split("#[cfg(test)]").next().unwrap_or(&app_raw);
    for required in [
        "--open-detail-sources",
        "OpenDropdown::DetailWatchMenu",
        "detail_sources_open",
        "play_episode_smart",
        "open_sources_for_episode",
    ] {
        assert!(
            app_prod.contains(required),
            "src/app.rs missing Detail redesign hook '{required}'"
        );
    }
}

#[test]
fn cinema_player_anti_ai_slop_redesign_invariants() {
    let root = manifest_dir();
    let player_raw = fs::read_to_string(root.join("src/ui/cinema_player.rs"))
        .expect("read src/ui/cinema_player.rs");
    let player_prod = player_raw.split("#[cfg(test)]").next().unwrap_or(&player_raw);
    let player_code_only: String = player_prod
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");

    assert!(
        !player_raw.contains("cinema-floating-dock"),
        "src/ui/cinema_player.rs must contain ZERO legacy 'cinema-floating-dock' slabs"
    );

    for required in [
        "player_settings_open",
        "PlayerSettingsPage",
        "icon_settings_gear",
        "icon_episodes_list",
        "icon_skip_back_10",
        "icon_skip_fwd_10",
        "cinema-top-scrim",
        "cinema-bottom-scrim",
        "\"Shift + G\"",
        "(\"S\",",
        "\"G / H\"",
        "En İyi İngilizceyi AI ile Çevir",
    ] {
        assert!(
            player_code_only.contains(required),
            "src/ui/cinema_player.rs missing Cinema Player redesign invariant '{required}'"
        );
    }

    for rel in [
        "src/ui/cinema_player.rs",
        "src/ui/player_panel.rs",
        "src/ui/detail.rs",
        "src/ui/reviews.rs",
    ] {
        let raw = fs::read_to_string(root.join(rel)).unwrap();
        let prod_lower = raw
            .split("#[cfg(test)]")
            .next()
            .unwrap_or(&raw)
            .to_ascii_lowercase();
        assert!(
            !prod_lower.contains("translate.googleapis.com"),
            "{rel} must not hardcode translate.googleapis.com directly"
        );
        for (idx, line) in raw.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_disallowed_emoji_char(ch),
                    "{rel}:{} contains disallowed emoji U+{:04X}",
                    idx + 1,
                    ch as u32
                );
            }
        }
    }
}

#[test]
fn v020_calendar_taste_watch_stats_and_person_invariants() {
    use api::person::{
        localize_profession_tr, parse_imdb_person_response, resize_imdb_portrait_url,
    };
    use api::stremio::{EpisodeInfo, MetaDetail};
    use chrono::{NaiveDate, TimeZone, Utc};
    use core::calendar::{
        build_calendar_schedule_from_cached, format_countdown_tr, CachedSeriesSchedule,
        CalendarBucket,
    };
    use core::library::{LibraryEntry, LibraryStore, WatchStatus};
    use core::taste::{compute_taste_profile_at, compute_watch_stats, format_watch_time_tr};
    use serde_json::json;
    use std::collections::HashMap;

    // 1. Calendar: Season 0 filter, +60d cap, 7-day Pzt..Paz week strip, Turkish relative labels
    let today = NaiveDate::from_ymd_opt(2026, 12, 24).unwrap(); // Thursday (Per)
    let now = Utc.with_ymd_and_hms(2026, 12, 24, 12, 0, 0).unwrap();

    assert_eq!(format_countdown_tr(today, today), "Bugün");
    assert_eq!(
        format_countdown_tr(NaiveDate::from_ymd_opt(2026, 12, 23).unwrap(), today),
        "Dün"
    );
    assert_eq!(
        format_countdown_tr(NaiveDate::from_ymd_opt(2026, 12, 21).unwrap(), today),
        "3 gün önce"
    );
    assert_eq!(
        format_countdown_tr(NaiveDate::from_ymd_opt(2026, 12, 25).unwrap(), today),
        "Yarın"
    );
    assert_eq!(
        format_countdown_tr(NaiveDate::from_ymd_opt(2026, 12, 27).unwrap(), today),
        "3 gün sonra"
    );
    assert_eq!(
        format_countdown_tr(NaiveDate::from_ymd_opt(2027, 1, 14).unwrap(), today),
        "14 Oca"
    );

    let detail = MetaDetail {
        id: "tt12637874".to_string(),
        media_type: "series".to_string(),
        name: "Fallout".to_string(),
        poster: Some("https://images.metahub.space/poster/medium/tt12637874/img".to_string()),
        background: None,
        logo: None,
        description: None,
        release_info: Some("2024–".to_string()),
        year: Some("2024".to_string()),
        runtime: Some("60 min".to_string()),
        imdb_rating: Some("8.4".to_string()),
        awards: None,
        country: None,
        genres: vec!["Sci-Fi".to_string(), "Drama".to_string()],
        director: Vec::new(),
        writer: Vec::new(),
        cast: Vec::new(),
        seasons: vec![2],
        trailer_yt_id: None,
        trailers: Vec::new(),
        episodes: vec![
            // Season 0 special & Episode 0 MUST be blocked
            EpisodeInfo {
                id: "tt12637874:0:1".to_string(),
                season: 0,
                episode: 1,
                title: "Behind the Scenes Promo".to_string(),
                released: Some("2026-12-24".to_string()),
                overview: None,
                thumbnail: None,
            },
            EpisodeInfo {
                id: "tt12637874:2:0".to_string(),
                season: 2,
                episode: 0,
                title: "Malformed Episode Zero".to_string(),
                released: Some("2026-12-25".to_string()),
                overview: None,
                thumbnail: None,
            },
            // Recent 7d (today)
            EpisodeInfo {
                id: "tt12637874:2:2".to_string(),
                season: 2,
                episode: 2,
                title: "New Vegas".to_string(),
                released: Some("2026-12-24".to_string()),
                overview: Some("Lucy reaches the Strip.".to_string()),
                thumbnail: None,
            },
            // Upcoming within +60d (+3d)
            EpisodeInfo {
                id: "tt12637874:2:3".to_string(),
                season: 2,
                episode: 3,
                title: "The Ghoul".to_string(),
                released: Some("2026-12-27".to_string()),
                overview: None,
                thumbnail: None,
            },
            // Catchup 30d (-14d)
            EpisodeInfo {
                id: "tt12637874:2:1".to_string(),
                season: 2,
                episode: 1,
                title: "The Wasteland".to_string(),
                released: Some("2026-12-10".to_string()),
                overview: None,
                thumbnail: None,
            },
            // Beyond +60d cap (+75d) -> counted in far_future_count, NOT in upcoming_60d
            EpisodeInfo {
                id: "tt12637874:2:8".to_string(),
                season: 2,
                episode: 8,
                title: "Finale".to_string(),
                released: Some("2027-03-09".to_string()),
                overview: None,
                thumbnail: None,
            },
        ],
    };

    let cached_sched = CachedSeriesSchedule::from_meta_detail(&detail, today, now);
    assert!(
        cached_sched
            .episodes
            .iter()
            .all(|e| e.season > 0 && e.episode > 0),
        "Season 0 and Episode 0 must be filtered out of CachedSeriesSchedule"
    );

    let make_lib_entry = |id: &str, media_type: &str, title: String| LibraryEntry {
        id: id.to_string(),
        media_type: media_type.to_string(),
        title,
        poster: None,
        background: None,
        year: None,
        imdb_rating: None,
        genres: Vec::new(),
        runtime_min: None,
        status: None,
        favorite: false,
        rating: None,
        collections: Vec::new(),
        last_episode: None,
        last_season: None,
        last_episode_num: None,
        resume_position_sec: 0.0,
        duration_sec: 0.0,
        updated_at: now,
        in_stremio_library: true,
        stremio_temp: false,
        added_at: now,
        last_watched_at: None,
        times_watched: 0,
        flagged_watched: false,
        time_watched_ms: 0,
        overall_time_watched_ms: 0,
        stremio_watched_bitfield: None,
        stremio_video_id: None,
        stremio_poster_shape: None,
        stremio_no_notif: false,
        synced_from_stremio: false,
        watched_episodes: std::collections::HashSet::new(),
        hidden_from_continue_at: None,
        bookmarks: Vec::new(),
    };

    let mut tracked_entry = make_lib_entry("tt12637874", "series", "Fallout".to_string());
    tracked_entry.status = Some(WatchStatus::Watching);
    tracked_entry.last_season = Some(2);
    tracked_entry.last_episode_num = Some(1);
    tracked_entry.resume_position_sec = 2900.0;
    tracked_entry.duration_sec = 3000.0;

    let mut cache_map = HashMap::new();
    cache_map.insert("tt12637874".to_string(), cached_sched);

    let sched = build_calendar_schedule_from_cached(today, &[tracked_entry], &cache_map);
    assert_eq!(sched.recent_7d.len(), 1);
    assert_eq!(sched.recent_7d[0].bucket, CalendarBucket::Recent7Days);
    assert_eq!(sched.recent_7d[0].countdown_tr, "Bugün");
    assert!(!sched.recent_7d[0].is_watched);
    assert_eq!(sched.upcoming_60d.len(), 1);
    assert_eq!(sched.upcoming_60d[0].countdown_tr, "3 gün sonra");
    assert_eq!(sched.catchup_30d.len(), 1);
    assert!(sched.catchup_30d[0].is_watched);
    assert_eq!(
        sched.far_future_count, 1,
        "Episodes beyond +60d must be excluded from upcoming_60d and counted in far_future_count"
    );
    assert_eq!(sched.unwatched_recent_count, 1);

    // 7-day Pzt..Paz week strip
    assert_eq!(sched.week_strip.len(), 7);
    let weekdays: Vec<&str> = sched.week_strip.iter().map(|d| d.weekday_short_tr).collect();
    assert_eq!(weekdays, vec!["Pzt", "Sal", "Çar", "Per", "Cum", "Cmt", "Paz"]);
    assert_eq!(sched.week_strip.iter().filter(|d| d.is_today).count(), 1);
    assert!(sched.week_strip[3].is_today && sched.week_strip[3].count == 1);
    assert!(sched.week_strip[6].count == 1);

    // 2. Taste Engine: Guest gate (<3), weighting, Drama 0.75 IDF damping, watched_ids exclusion
    let empty_store = LibraryStore::default();
    assert!(
        compute_taste_profile_at(&empty_store, now).is_none(),
        "Guest / empty library must return None for TasteProfile"
    );

    let mut lib = LibraryStore::default();
    for (idx, (id, mtype, status, rating, fav, genres, mins, year)) in [
        ("tt01", "movie", Some(WatchStatus::Completed), Some(10), true, vec!["Science Fiction", "Drama"], 155, "2024"),
        ("tt02", "movie", Some(WatchStatus::Completed), Some(9), true, vec!["Sci-Fi", "Drama"], 148, "2021"),
        ("tt03", "movie", Some(WatchStatus::Watching), Some(8), false, vec!["Sci-Fi", "Drama", "Thriller"], 120, "2023"),
        ("tt04", "series", Some(WatchStatus::Completed), Some(9), false, vec!["Sci-Fi", "Thriller"], 50, "2024"),
        ("tt05", "movie", Some(WatchStatus::Completed), Some(7), false, vec!["Drama"], 110, "2022"),
        ("tt06", "movie", Some(WatchStatus::Dropped), Some(3), false, vec!["Comedy"], 95, "2020"),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = make_lib_entry(id, mtype, format!("Title {idx}"));
        e.status = status;
        e.rating = rating;
        e.favorite = fav;
        e.genres = genres.into_iter().map(String::from).collect();
        e.runtime_min = Some(mins);
        e.year = Some(year.to_string());
        e.overall_time_watched_ms = u64::from(mins) * 60_000;
        e.last_watched_at = Some(now);
        e.updated_at = now;
        lib.entries.insert(id.to_string(), e);
    }

    let profile = compute_taste_profile_at(&lib, now)
        .expect("Library with >= 3 meaningful genre-tagged entries must produce TasteProfile");
    assert_eq!(
        profile.top_genres.first().map(String::as_str),
        Some("Sci-Fi"),
        "Drama 0.75 IDF damping + Sci-Fi weighting must rank Sci-Fi #1, got {:?}",
        profile.top_genres
    );
    assert!(
        !profile.top_genres.contains(&"Comedy".to_string()),
        "Dropped + low-rated Comedy must be suppressed"
    );
    assert!(profile.watched_ids.contains("tt01") && profile.watched_ids.contains("tt06"));
    assert!(
        profile.subtitle_tr.contains("Bilim Kurgu"),
        "Taste subtitle_tr must localize top genre to Turkish: '{}'",
        profile.subtitle_tr
    );

    // 3. Watch Stats: Turkish time formatting, KPIs, top genres & 10-bin rating histogram
    assert_eq!(format_watch_time_tr(0), ("0 dk".to_string(), String::new()));
    assert_eq!(format_watch_time_tr(45), ("45 dk".to_string(), String::new()));
    assert_eq!(
        format_watch_time_tr(1120),
        ("18 sa 40 dk".to_string(), "1120 dk".to_string())
    );
    assert_eq!(
        format_watch_time_tr(342 * 60),
        ("342 saat".to_string(), "14 gün".to_string())
    );

    let stats = compute_watch_stats(&lib);
    assert_eq!(stats.total_items, 6);
    assert_eq!(stats.movies_count, 5);
    assert_eq!(stats.series_count, 1);
    assert_eq!(stats.completed_count, 4);
    assert_eq!(stats.watching_count, 1);
    assert_eq!(stats.dropped_count, 1);
    assert_eq!(stats.favorites_count, 2);
    assert_eq!(stats.rated_count, 6);
    let avg = stats.avg_rating.expect("average rating present");
    assert!((avg - (46.0 / 6.0)).abs() < 0.01);
    assert_eq!(stats.rating_histogram[9], 1); // 10/10
    assert_eq!(stats.rating_histogram[8], 2); // 9/10
    assert_eq!(stats.rating_histogram[7], 1); // 8/10
    assert_eq!(stats.rating_histogram[6], 1); // 7/10
    assert_eq!(stats.rating_histogram[2], 1); // 3/10
    assert!(!stats.top_genres.is_empty() && stats.top_genres.len() <= 6);
    assert!(
        stats
            .top_genres
            .iter()
            .any(|g| g.genre_tr == "Bilim Kurgu" && g.count == 4)
            && stats
                .top_genres
                .iter()
                .any(|g| g.genre_tr == "Dram" && g.count == 4),
        "Watch stats must report exact raw counts (4 Bilim Kurgu, 4 Dram) even though Taste Engine damped Drama: {:?}",
        stats.top_genres
    );

    // 4. Person parser: cameo/miscellaneous filter, UX280 resize, Turkish professions & entities
    assert_eq!(
        resize_imdb_portrait_url("https://m.media-amazon.com/images/M/MV5BTest._V1_.jpg"),
        "https://m.media-amazon.com/images/M/MV5BTest._V1_QL75_UX280_.jpg"
    );
    assert_eq!(localize_profession_tr("actor"), "Oyuncu");
    assert_eq!(localize_profession_tr("producer"), "Yapımcı");
    assert_eq!(localize_profession_tr("director"), "Yönetmen");
    assert_eq!(localize_profession_tr("writer"), "Senarist");

    let person_json = json!({
        "extensions": { "entitlements": { "inUse": true } },
        "data": {
            "mainSearch": {
                "edges": [{
                    "node": {
                        "entity": {
                            "id": "nm0324658",
                            "nameText": { "text": "Jun&apos;ya Enoki" },
                            "primaryImage": { "url": "https://m.media-amazon.com/images/M/MV5BPort._V1_.jpg" },
                            "primaryProfessions": [
                                { "category": { "text": "Actor" } },
                                { "category": { "text": "Producer" } }
                            ],
                            "bio": { "text": { "plainText": "Award-winning &amp; acclaimed actor." } },
                            "birthDate": { "date": "1988-10-19" },
                            "knownFor": {
                                "edges": [{
                                    "node": {
                                        "credit": {
                                            "category": { "id": "actor", "text": "Actor" },
                                            "characters": [{ "name": "The Ghoul" }]
                                        },
                                        "title": {
                                            "id": "tt12637874",
                                            "titleText": { "text": "Fallout" },
                                            "titleType": { "id": "tvSeries" },
                                            "releaseYear": { "year": 2024 },
                                            "primaryImage": { "url": "https://m.media-amazon.com/images/M/MV5BFallout._V1_.jpg" },
                                            "ratingsSummary": { "aggregateRating": 8.4, "voteCount": 320000 }
                                        }
                                    }
                                }]
                            },
                            "credits": {
                                "edges": [
                                    // Excluded miscellaneous credit
                                    {
                                        "node": {
                                            "category": { "id": "miscellaneous", "text": "Miscellaneous" },
                                            "title": {
                                                "id": "tt9999991",
                                                "titleText": { "text": "Backstage Special" },
                                                "titleType": { "id": "movie" },
                                                "releaseYear": { "year": 2020 },
                                                "ratingsSummary": { "aggregateRating": 9.0, "voteCount": 500000 }
                                            }
                                        }
                                    },
                                    // 1-episode TV cameo on massive show -> must rank below Fallout breakout
                                    {
                                        "node": {
                                            "category": { "id": "actor", "text": "Actor" },
                                            "characters": [{ "name": "Guest Clerk" }],
                                            "episodeCredits": { "total": 1 },
                                            "title": {
                                                "id": "tt0898266",
                                                "titleText": { "text": "Giant Sitcom" },
                                                "titleType": { "id": "tvSeries" },
                                                "releaseYear": { "year": 2007, "endYear": 2019 },
                                                "ratingsSummary": { "aggregateRating": 8.1, "voteCount": 900000 }
                                            }
                                        }
                                    },
                                    // Full series credit merging with knownFor
                                    {
                                        "node": {
                                            "category": { "id": "actor", "text": "Actor" },
                                            "characters": [{ "name": "The Ghoul" }],
                                            "episodeCredits": { "total": 16 },
                                            "title": {
                                                "id": "tt12637874",
                                                "titleText": { "text": "Fallout" },
                                                "titleType": { "id": "tvSeries" },
                                                "releaseYear": { "year": 2024 },
                                                "ratingsSummary": { "aggregateRating": 8.4, "voteCount": 320000 }
                                            }
                                        }
                                    }
                                ]
                            }
                        }
                    }
                }]
            }
        }
    });

    let person = parse_imdb_person_response(&person_json)
        .expect("parse_imdb_person_response must ignore extensions.entitlements when data is present");
    assert_eq!(person.name, "Jun'ya Enoki");
    assert_eq!(person.initials(), "JE");
    assert_eq!(
        person.portrait.as_deref(),
        Some("https://m.media-amazon.com/images/M/MV5BPort._V1_QL75_UX280_.jpg")
    );
    assert_eq!(person.professions_tr, vec!["Oyuncu", "Yapımcı"]);
    assert_eq!(person.birth_year.as_deref(), Some("1988"));
    assert_eq!(
        person.bio.as_deref(),
        Some("Award-winning & acclaimed actor.")
    );
    assert!(
        !person.credits.iter().any(|c| c.id == "tt9999991"),
        "miscellaneous credit must be excluded"
    );
    assert_eq!(
        person.credits.first().map(|c| c.id.as_str()),
        Some("tt12637874"),
        "Major breakout series must rank above 1-episode TV cameo"
    );
    assert_eq!(person.credits[0].episode_count, Some(16));
}

#[test]
fn v020_updater_semver_and_playback_dsp_invariants() {
    use core::updater::{
        is_newer_version, parse_github_release_outcome, parse_semver, UpdateCheckOutcome,
        APP_VERSION, GITHUB_REPO,
    };
    use player::mpv_ffi::{
        build_screenshot_path, chapter_at_time, MpvChapter, ScreenshotMode, NIGHT_MODE_AF_LABEL,
        NIGHT_MODE_AF_SPEC,
    };
    use serde_json::json;

    // 1. Updater SemVer parsing, comparison & GitHub Release JSON + URL security validation
    assert_eq!(APP_VERSION, "0.7.0");
    assert_eq!(GITHUB_REPO, "TReaperTR/aether-player");

    let parsed = parse_semver("v0.2.0+win64").expect("valid SemVer with v-prefix and +build");
    assert_eq!((parsed.major, parsed.minor, parsed.patch), (0, 2, 0));
    assert!(is_newer_version("0.2.0", "v0.2.1"));
    assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));
    assert!(is_newer_version("0.2.0-rc.2", "0.2.0-rc.10"));
    assert!(!is_newer_version("0.2.0", "v0.2.0+build.5"));
    assert!(!is_newer_version("0.3.0", "0.2.9"));
    for bad in ["", "v", "0.2", "01.2.0", "0.2.0-rc.01", "latest"] {
        assert!(parse_semver(bad).is_none(), "malformed SemVer '{bad}' must fail");
    }

    let update_json = json!({
        "tag_name": "v0.3.0",
        "name": "AetherPlayer v0.3.0",
        "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0",
        "published_at": "2027-01-15T12:00:00Z",
        "draft": false,
        "prerelease": false
    })
    .to_string();
    match parse_github_release_outcome(&update_json, "0.2.0") {
        UpdateCheckOutcome::UpdateAvailable(info) => {
            assert_eq!(info.version, "0.3.0");
            assert_eq!(info.tag_name, "v0.3.0");
        }
        other => panic!("expected UpdateAvailable, got {other:?}"),
    }

    let same_json = json!({
        "tag_name": "v0.2.0",
        "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.2.0",
        "draft": false,
        "prerelease": false
    })
    .to_string();
    assert_eq!(
        parse_github_release_outcome(&same_json, "0.2.0"),
        UpdateCheckOutcome::UpToDate {
            current: "0.2.0".to_string(),
            latest: "0.2.0".to_string(),
        }
    );

    // Draft, prerelease, untrusted host & shell-metacharacter URLs MUST be rejected
    for rejected in [
        json!({
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0",
            "draft": true,
            "prerelease": false
        }),
        json!({
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0",
            "draft": false,
            "prerelease": true
        }),
        json!({
            "tag_name": "v0.3.0",
            "html_url": "https://evil.example/TReaperTR/aether-player/releases/tag/v0.3.0",
            "draft": false,
            "prerelease": false
        }),
        json!({
            "tag_name": "v0.3.0",
            "html_url": "https://github.com/TReaperTR/aether-player/releases/tag/v0.3.0&calc.exe",
            "draft": false,
            "prerelease": false
        }),
    ] {
        assert_eq!(
            parse_github_release_outcome(&rejected.to_string(), "0.2.0"),
            UpdateCheckOutcome::Unavailable,
            "unsafe/draft/prerelease payload must map to Unavailable"
        );
    }

    // 2. Playback DSP, Chapters & Screenshot path invariants
    assert_eq!(NIGHT_MODE_AF_LABEL, "@nightmode");
    assert_eq!(
        NIGHT_MODE_AF_SPEC,
        "@nightmode:lavfi=[dynaudnorm=f=150:g=15:p=0.9:m=10:c=1]"
    );
    assert_eq!(ScreenshotMode::Video.as_mpv_arg(), "video");
    assert_eq!(ScreenshotMode::Subtitles.as_mpv_arg(), "subtitles");

    let chapters = vec![
        MpvChapter { title: "Açılış".to_string(), time: 0.0 },
        MpvChapter { title: "Sığınak".to_string(), time: 185.0 },
        MpvChapter { title: "Final".to_string(), time: 2400.0 },
    ];
    assert_eq!(chapter_at_time(&chapters, 0.0).map(|(i, _)| i), Some(0));
    assert_eq!(chapter_at_time(&chapters, 184.96).map(|(i, _)| i), Some(1));
    assert_eq!(
        chapter_at_time(&chapters, 600.0).map(|(i, c)| (i, c.title.as_str())),
        Some((1, "Sığınak"))
    );
    assert!(chapter_at_time(&chapters, f64::NAN).is_none());

    let shot_path = build_screenshot_path("Kış Uykusu: Bölüm <1>", 3725.0);
    assert_eq!(shot_path.extension().and_then(|e| e.to_str()), Some("png"));
    let fname = shot_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    assert!(
        fname.contains("Kış_Uykusu") && fname.contains("01-02-05"),
        "Unexpected sanitized screenshot filename: {fname}"
    );
    assert!(
        !fname.chars().any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')),
        "Screenshot filename must not contain forbidden Windows characters: {fname}"
    );

    // 3. Portability & Build invariants (windows_subsystem, MSVC /MANIFEST:NO, AetherPlayer/ UA)
    let root = manifest_dir();
    let main_rs = fs::read_to_string(root.join("src/main.rs")).expect("read src/main.rs");
    assert!(
        main_rs.contains("#![cfg_attr(not(debug_assertions), windows_subsystem = \"windows\")]"),
        "src/main.rs must enable release windows_subsystem = \"windows\" to eliminate console flash"
    );

    let build_rs = fs::read_to_string(root.join("build.rs")).expect("read build.rs");
    assert!(
        build_rs.contains("CARGO_CFG_TARGET_ENV")
            && build_rs.contains("msvc")
            && build_rs.contains("cargo:rustc-link-arg=/MANIFEST:NO"),
        "build.rs must pass /MANIFEST:NO on MSVC targets so embedded RT_MANIFEST links cleanly"
    );

    for rel in [
        "src/main.rs",
        "src/api/stremio.rs",
        "src/core/subtitles.rs",
        "src/core/downloads.rs",
        "src/core/ai_subtitles.rs",
        "src/core/translate.rs",
        "src/core/updater.rs",
        "src/player/server.rs",
    ] {
        let src = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
        assert!(
            src.contains("concat!(\"AetherPlayer/\", env!(\"CARGO_PKG_VERSION\"))"),
            "{rel} must use unified AetherPlayer/{{version}} User-Agent"
        );
    }

    let mut all_src = Vec::new();
    collect_rs_files(&root.join("src"), &mut all_src);
    for file in &all_src {
        let content = fs::read_to_string(file).unwrap();
        assert!(
            !content.contains("AetherPlayer-GPUI/0.1"),
            "{} still references legacy User-Agent AetherPlayer-GPUI/0.1",
            file.display()
        );
    }
}

#[test]
fn v020_ui_surfaces_and_zero_pii_hygiene_audit() {
    let root = manifest_dir();

    // 1. Required v0.2.0 UI modules & surface tokens
    let calendar_rs = fs::read_to_string(root.join("src/ui/calendar.rs"))
        .expect("missing src/ui/calendar.rs");
    for token in ["pub fn render_calendar", "\"Takvim\"", "İzlenenleri Gizle", "\"Oynat\""] {
        assert!(calendar_rs.contains(token), "src/ui/calendar.rs missing '{token}'");
    }

    let person_rs = fs::read_to_string(root.join("src/ui/person_drawer.rs"))
        .expect("missing src/ui/person_drawer.rs");
    for token in ["pub fn render_person_drawer", "PersonCreditsFilter", "Devamını Oku"] {
        assert!(person_rs.contains(token), "src/ui/person_drawer.rs missing '{token}'");
    }

    let home_rs = fs::read_to_string(root.join("src/ui/home.rs")).expect("read home.rs");
    for token in ["TASTE_RAIL_ID", "Senin Zevkine Göre"] {
        assert!(home_rs.contains(token), "src/ui/home.rs missing '{token}'");
    }

    let library_rs = fs::read_to_string(root.join("src/ui/library.rs")).expect("read library.rs");
    for token in ["LibraryStatsModal", "İzleme İstatistikleri", "Toplam İzleme"] {
        assert!(library_rs.contains(token), "src/ui/library.rs missing '{token}'");
    }

    let settings_rs = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read addons_settings.rs");
    for token in [
        "Güncellemeleri Denetle",
        "open_libmpv_download_page",
        "refresh_runtime_health_async",
    ] {
        assert!(
            settings_rs.contains(token),
            "src/ui/addons_settings.rs missing '{token}'"
        );
    }

    let app_rs = fs::read_to_string(root.join("src/app.rs")).expect("read app.rs");
    for token in [
        "TASTE_RAIL_ID",
        "LibraryStatsModal",
        "libmpv_guide_open",
        "libmpv-2.dll Kurulumu Gerekli",
        "refresh_libmpv_status",
        "--route=",
        "--person=",
        "--demo-libmpv-missing",
        "--demo-player-chapters",
    ] {
        assert!(app_rs.contains(token), "src/app.rs missing '{token}'");
    }

    let player_rs =
        fs::read_to_string(root.join("src/ui/cinema_player.rs")).expect("read cinema_player.rs");
    for token in [
        "Gece Modu",
        "Bölümler (Sahne)",
        "Ekran Görüntüsü Al",
        "Shift + D",
        "F12 / Ctrl+Shift+S",
        "Shift + F12",
        "PgUp / PgDn",
    ] {
        assert!(
            player_rs.contains(token),
            "src/ui/cinema_player.rs missing '{token}'"
        );
    }

    let shell_rs = fs::read_to_string(root.join("src/ui/shell.rs")).expect("read shell.rs");
    for token in ["\"Takvim\"", "icon_nav_calendar"] {
        assert!(shell_rs.contains(token), "src/ui/shell.rs missing '{token}'");
    }

    let palette_rs = fs::read_to_string(root.join("src/ui/command_palette.rs"))
        .expect("read command_palette.rs");
    for token in ["Yayın Takvimi", "İzleme İstatistikleri", "Güncellemeleri Kontrol Et"] {
        assert!(
            palette_rs.contains(token),
            "src/ui/command_palette.rs missing '{token}'"
        );
    }

    // 2. Holistic zero-emoji, zero-session.email, zero-Google-Translate & zero-PII scan
    let mut ui_files = Vec::new();
    collect_rs_files(&root.join("src").join("ui"), &mut ui_files);
    assert!(ui_files.iter().any(|p| p.ends_with("calendar.rs")));
    assert!(ui_files.iter().any(|p| p.ends_with("person_drawer.rs")));

    for file in ui_files.iter().chain(std::iter::once(&root.join("src/app.rs"))) {
        let raw = fs::read_to_string(file).unwrap();
        let prod = raw.split("#[cfg(test)]").next().unwrap_or(&raw);
        if file.starts_with(root.join("src/ui")) {
            assert!(
                !prod.contains("session.email"),
                "{} must not expose session.email directly in UI",
                file.display()
            );
        }
        for (idx, line) in raw.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_disallowed_emoji_char(ch),
                    "{}:{} contains disallowed Unicode emoji U+{:04X}",
                    file.display(),
                    idx + 1,
                    ch as u32
                );
            }
        }
    }

    // User-choice contract: Auto default, 4 free zero-key choices, optional Model/API Key
    assert_eq!(
        core::config::AiSubtitleProvider::default(),
        core::config::AiSubtitleProvider::Auto
    );
    for free_p in [
        core::config::AiSubtitleProvider::Auto,
        core::config::AiSubtitleProvider::FreeCloud,
        core::config::AiSubtitleProvider::GoogleTranslate,
        core::config::AiSubtitleProvider::BuiltinLocal,
    ] {
        assert!(!free_p.needs_api_key());
    }
    for rel in [
        "src/core/subtitles.rs",
        "src/ui/cinema_player.rs",
        "src/ui/player_panel.rs",
        "src/ui/addons_settings.rs",
    ] {
        let raw = fs::read_to_string(root.join(rel)).unwrap();
        let prod_lower = raw
            .split("#[cfg(test)]")
            .next()
            .unwrap_or(&raw)
            .to_ascii_lowercase();
        assert!(
            !prod_lower.contains("translate.googleapis.com"),
            "{rel} must not hardcode translate.googleapis.com directly"
        );
    }

    // Construct forbidden local-path prefixes dynamically so this test file itself stays 100% clean
    let forbidden_win_back = concat!("c:\\", "users\\");
    let forbidden_win_fwd = concat!("c:/", "users/");
    let mut tracked_rs = vec![root.join("build.rs")];
    collect_rs_files(&root.join("src"), &mut tracked_rs);
    for file in tracked_rs {
        let raw = fs::read_to_string(&file).unwrap();
        let lower = raw.to_ascii_lowercase();
        assert!(
            !lower.contains(forbidden_win_back) && !lower.contains(forbidden_win_fwd),
            "{} must NOT contain hardcoded local user directory paths!",
            file.display()
        );
    }
}

#[test]
fn v030_no_debrid_jet_start_fake_http_dedup_zero_seed_and_speed_tiers() {
    use api::stremio::RawAddonStream;
    use core::config::{PreferredLang, StreamProfile};
    use core::stream_ranker::{
        classify_speed_tier, is_non_media_notice_stream, rank_streams_with_options, ScoreTier,
        SpeedTier,
    };

    // 1. Fake-HTTP notices (Shluflix / Orion / bare root URLs) MUST be isolated as External
    let shluflix_notice = RawAddonStream {
        addon_id: "shluflix".into(),
        addon_name: "Shluflix".into(),
        name: "Shluflix 1080p".into(),
        description: "Please reinstall Shluflix from the new manifest".into(),
        url: Some("https://shluflix.elfhosted.com/".into()),
        ..Default::default()
    };
    let orion_notice = RawAddonStream {
        addon_id: "orion".into(),
        addon_name: "Orion".into(),
        name: "Orion".into(),
        description: "ERROR! Invalid User API Key".into(),
        url: Some("https://github.com/orionoid/stremio-addon".into()),
        ..Default::default()
    };
    let verified_http = RawAddonStream {
        addon_id: "webstreamr".into(),
        addon_name: "WebStreamr".into(),
        name: "WebStreamr 1080p".into(),
        description: "Fallout.S01E01.1080p.WEB-DL.mkv".into(),
        url: Some("https://cdn.webstreamr.example/stream/fallout-s01e01.mp4".into()),
        ..Default::default()
    };
    assert!(is_non_media_notice_stream(
        &shluflix_notice,
        &shluflix_notice.combined_text()
    ));
    assert!(is_non_media_notice_stream(
        &orion_notice,
        &orion_notice.combined_text()
    ));
    assert!(!is_non_media_notice_stream(
        &verified_http,
        &verified_http.combined_text()
    ));

    let http_res = rank_streams_with_options(
        &[shluflix_notice, orion_notice, verified_http],
        StreamProfile::Balanced,
        PreferredLang::Tr,
        false,
    );
    assert_eq!(http_res.external.len(), 2);
    assert!(http_res
        .external
        .iter()
        .all(|e| e.tier == ScoreTier::External && e.meta.is_external));
    assert_eq!(http_res.ranked.len(), 1);
    let http_best = http_res.best.as_ref().expect("real HTTP stream must win");
    assert_eq!(http_best.stream.addon_id, "webstreamr");
    assert_eq!(http_best.meta.speed_tier, SpeedTier::InstantHttp);
    assert_eq!(http_best.meta.speed_tag_tr().as_deref(), Some("Anında HTTP"));

    // 2. Jet-Start No-Debrid scoring + canonical (info_hash, file_idx) dedup + tracker union + 0-seed exclusion
    let shared_hash = "11223344556677889900aabbccddeeff00112233";
    let dup_lite = RawAddonStream {
        addon_id: "torrentio-lite".into(),
        addon_name: "Torrentio Lite".into(),
        name: "Torrentio 1080p".into(),
        description: "Fallout.S01E01.1080p.WEB-DL.mkv\n👤 320 💾 1.6 GB".into(),
        info_hash: Some(shared_hash.to_uppercase()),
        file_idx: Some(0),
        sources: vec!["tracker:udp://lite.example.org:6969/announce".into()],
        ..Default::default()
    };
    let dup_full = RawAddonStream {
        addon_id: "torrentio".into(),
        addon_name: "Torrentio".into(),
        name: "Torrentio 1080p".into(),
        description: "Fallout.S01E01.1080p.AMZN.WEB-DL.DDP5.1.HEVC-FLUX.mkv\n👤 420 💾 1.6 GB ⚙️ 1337x".into(),
        info_hash: Some(shared_hash.to_string()),
        file_idx: Some(0),
        sources: vec![
            "tracker:udp://main.example.org:1337/announce".into(),
            "tracker:udp://lite.example.org:6969/announce".into(),
        ],
        ..Default::default()
    };
    let slow_4k_remux = RawAddonStream {
        addon_id: "torrentio-remux".into(),
        addon_name: "Torrentio".into(),
        name: "Torrentio 4K DV HDR".into(),
        description: "Fallout.S01E01.2160p.DV.HDR.REMUX.Atmos.HEVC.mkv\n👤 12 💾 42.0 GB ⚙️ RARBG".into(),
        info_hash: Some("22334455667788990011aabbccddeeff00112233".into()),
        file_idx: Some(0),
        ..Default::default()
    };
    let zero_seed_4k = RawAddonStream {
        addon_id: "torrentio-dead".into(),
        addon_name: "Torrentio".into(),
        name: "Torrentio 4K DV HDR".into(),
        description: "Fallout.S01E01.2160p.DV.HDR.WEB-DL.Atmos.HEVC.mkv\n👤 0 💾 3.8 GB".into(),
        info_hash: Some("33445566778899001122aabbccddeeff00112233".into()),
        file_idx: Some(0),
        ..Default::default()
    };

    let res = rank_streams_with_options(
        &[dup_lite, dup_full, slow_4k_remux, zero_seed_4k.clone()],
        StreamProfile::Balanced,
        PreferredLang::Tr,
        false,
    );
    // 4 inputs -> 2 duplicates merged into 1 -> 3 ranked streams
    assert_eq!(res.ranked.len(), 3, "Duplicate (info_hash, file_idx) must collapse into 1");
    let best = res.best.as_ref().expect("best free stream");
    assert_eq!(best.stream.addon_id, "torrentio");
    assert_eq!(best.meta.seeders, Some(420));
    assert_eq!(best.meta.speed_tier, SpeedTier::Jet);
    assert_eq!(best.meta.speed_tag_tr().as_deref(), Some("Jet · 420 seed"));
    assert_eq!(best.stream.sources.len(), 2, "Duplicate trackers must union cleanly");
    assert!(best.stream.sources.iter().any(|s| s.contains("main.example.org")));
    assert!(best.stream.sources.iter().any(|s| s.contains("lite.example.org")));

    // 0-seed stream must NEVER enter best, max_quality, or failover_queue while live streams exist
    assert_ne!(
        res.max_quality.as_ref().map(|s| s.stream.addon_id.as_str()),
        Some("torrentio-dead")
    );
    assert!(
        res.failover_queue
            .iter()
            .all(|f| f.stream.addon_id != "torrentio-dead"),
        "0-seed torrents must be excluded from failover_queue when seeded candidates exist"
    );

    // Fallback when 100% of streams have 0 seeders
    let all_dead = rank_streams_with_options(
        &[zero_seed_4k],
        StreamProfile::Balanced,
        PreferredLang::Tr,
        false,
    );
    assert_eq!(all_dead.best.as_ref().unwrap().stream.addon_id, "torrentio-dead");
    assert_eq!(all_dead.failover_queue.len(), 1);

    // 3. SpeedTier classification across all bands
    assert_eq!(classify_speed_tier(true, None, None), SpeedTier::InstantHttp);
    assert_eq!(classify_speed_tier(false, Some(300), Some(2048.0)), SpeedTier::Jet);
    assert_eq!(classify_speed_tier(false, Some(130), Some(1536.0)), SpeedTier::Jet);
    assert_eq!(classify_speed_tier(false, Some(80), Some(2048.0)), SpeedTier::Fast);
    assert_eq!(classify_speed_tier(false, Some(30), Some(3072.0)), SpeedTier::Moderate);
    assert_eq!(classify_speed_tier(false, Some(5), Some(4096.0)), SpeedTier::Slow);
    assert_eq!(classify_speed_tier(false, Some(0), Some(2048.0)), SpeedTier::Unknown);
}

#[test]
fn v030_p2p_tracker_injection_and_zero_dead_hosts() {
    use player::server::{merge_tracker_urls, StreamingBridge, VERIFIED_PUBLIC_TRACKERS};

    assert!(
        VERIFIED_PUBLIC_TRACKERS.len() >= 12,
        "Expected >= 12 live-verified public trackers, got {}",
        VERIFIED_PUBLIC_TRACKERS.len()
    );
    let known_dead_hosts = [
        "open.demonii.com",
        "tracker.openbittorrent.com",
        "tracker.publicbt.com",
        "tracker.istole.it",
        "9.rarbg.to",
        "herokuapp.com",
        "thepiratebay-plus.strem.fun",
    ];
    for &tracker in VERIFIED_PUBLIC_TRACKERS {
        let lower = tracker.to_ascii_lowercase();
        assert!(
            lower.starts_with("udp://") || lower.starts_with("https://") || lower.starts_with("http://"),
            "Invalid tracker scheme in VERIFIED_PUBLIC_TRACKERS: {tracker}"
        );
        for dead in known_dead_hosts {
            assert!(
                !lower.contains(dead),
                "Dead tracker host '{dead}' found in VERIFIED_PUBLIC_TRACKERS: {tracker}"
            );
        }
    }

    // Empty sources must still inject all VERIFIED_PUBLIC_TRACKERS + dht:{hash} with `tracker:` prefix
    let bridge = StreamingBridge::new();
    let hash = "ABCDEF0123456789ABCDEF0123456789ABCDEF01";
    let resolved = bridge
        .resolve_torrent_url(hash, Some(0), &[])
        .expect("resolve_torrent_url must succeed");
    assert!(resolved.starts_with("http://127.0.0.1:11470/abcdef0123456789abcdef0123456789abcdef01/0?"));
    assert!(
        resolved.contains("tr=tracker%3Audp%3A%2F%2F"),
        "resolve_torrent_url must preserve `tracker:` prefix for server.js PeerSearch: {resolved}"
    );
    assert!(
        resolved.contains("tr=dht%3Aabcdef0123456789abcdef0123456789abcdef01"),
        "resolve_torrent_url must append `dht:{{hash}}`: {resolved}"
    );

    // Custom stream trackers merge + dedupe case-insensitively and cap at 28
    let custom_sources = vec![
        "tracker:udp://custom.tracker.example:6969/announce".to_string(),
        "udp://CUSTOM.TRACKER.EXAMPLE:6969/announce".to_string(),
        "dht:deadbeef".to_string(),
    ];
    let merged = merge_tracker_urls(Some(&custom_sources));
    assert!(merged.len() >= VERIFIED_PUBLIC_TRACKERS.len() + 1);
    assert!(merged.len() <= 28);
    assert_eq!(
        merged
            .iter()
            .filter(|t| t.eq_ignore_ascii_case("udp://custom.tracker.example:6969/announce"))
            .count(),
        1
    );
}

#[test]
fn v030_first_frame_ready_adaptive_failover_and_mpv_tuning() {
    use player::mpv_ffi::{
        adaptive_candidate_timeout, evaluate_first_frame_ready, is_local_p2p_stream_url,
        FAILOVER_HTTP_TIMEOUT_SECS, FAILOVER_MAX_CANDIDATES, FAILOVER_P2P_TIMEOUT_SECS,
        MPV_STREAM_TUNING_OPTIONS,
    };

    // 1. first_frame_ready predicate prevents premature exit on header-only / stalled streams
    assert!(!evaluate_first_frame_ready(0.0, true, true, false, 1920, 3600.0));
    assert!(!evaluate_first_frame_ready(0.0, true, false, true, 1920, 3600.0));
    assert!(!evaluate_first_frame_ready(0.04, false, false, false, 1920, 3600.0));
    assert!(!evaluate_first_frame_ready(0.0, true, false, false, 0, 3600.0));
    assert!(!evaluate_first_frame_ready(0.0, true, false, false, 1920, 0.0));
    assert!(evaluate_first_frame_ready(0.06, false, true, true, 0, 0.0));
    assert!(evaluate_first_frame_ready(0.0, true, false, false, 1920, 3600.0));

    // 2. Adaptive 5s HTTP / 9s P2P timeouts & max 5 candidates (upgraded from 3 in v0.4.0)
    assert_eq!(FAILOVER_MAX_CANDIDATES, 5);
    assert_eq!(FAILOVER_HTTP_TIMEOUT_SECS, 5);
    assert_eq!(FAILOVER_P2P_TIMEOUT_SECS, 9);
    assert!(is_local_p2p_stream_url("http://127.0.0.1:11470/hash/0"));
    assert!(is_local_p2p_stream_url("http://localhost:11470/hash/0"));
    assert!(!is_local_p2p_stream_url("https://cdn.example.com/movie.mp4"));
    assert_eq!(
        adaptive_candidate_timeout("https://cdn.example.com/movie.mp4", 0),
        Duration::from_secs(5)
    );
    assert_eq!(
        adaptive_candidate_timeout("http://127.0.0.1:11470/hash/0", 0),
        Duration::from_secs(9)
    );
    assert_eq!(
        adaptive_candidate_timeout("http://127.0.0.1:11470/hash/0", 4),
        Duration::from_secs(4)
    );

    // 3. Verified libmpv API-2.7 tuning (cache-pause-wait=0.5, no invalid demuxer-lavf-o-add)
    assert!(MPV_STREAM_TUNING_OPTIONS
        .iter()
        .any(|&(k, v)| k == "cache-pause-wait" && v == "0.5"));
    assert!(MPV_STREAM_TUNING_OPTIONS
        .iter()
        .any(|&(k, v)| k == "demuxer-lavf-analyzeduration" && v == "1.5"));
    assert!(MPV_STREAM_TUNING_OPTIONS
        .iter()
        .all(|&(k, _)| k != "demuxer-lavf-o-add"));
}

#[test]
fn v030_imdb_suggestion_parser_heroku_exclusion_and_circuit_breaker() {
    use api::stremio::{
        build_imdb_suggestion_url, is_dns_error_text, is_heroku_addon_url, is_html_error_body,
        parse_imdb_suggestion_json, stream_addon_priority_tier_with_options, FailedAddonTracker,
        InstalledAddon,
    };
    use serde_json::json;

    // 1. Turkish query URL encoding
    let tr_url = build_imdb_suggestion_url("kıyamet sonrası").expect("valid Turkish query URL");
    assert!(tr_url.starts_with("https://v3.sg.media-imdb.com/suggestion/x/"));
    assert!(tr_url.ends_with(".json"));
    assert!(tr_url.contains("%C4%B1") && tr_url.contains("%20"));
    assert!(build_imdb_suggestion_url("   ").is_none());

    // 2. parse_imdb_suggestion_json drops /best-of/ & videoGame, extracts tt* titles + nm* people
    let payload = json!({
        "d": [
            {
                "id": "/best-of/fallout-guide",
                "l": "Best Fallout Moments",
                "qid": "editorial"
            },
            {
                "id": "tt12637874",
                "l": "Fallout",
                "qid": "tvSeries",
                "s": "Ella Purnell, Aaron Moten, Walton Goggins",
                "yr": "2024-",
                "i": { "imageUrl": "https://m.media-amazon.com/images/M/MV5BFallout._V1_.jpg" }
            },
            {
                "id": "tt15239678",
                "l": "Dune: Part Two",
                "qid": "movie",
                "s": "Timoth&eacute;e Chalamet, Zendaya",
                "y": 2024,
                "i": { "imageUrl": "https://m.media-amazon.com/images/M/MV5BDune2._V1_.jpg" }
            },
            {
                "id": "tt99999999",
                "l": "Fallout 4",
                "qid": "videoGame"
            },
            {
                "id": "nm0324658",
                "l": "Walton Goggins",
                "s": "Actor, Fallout (2024-)",
                "i": { "imageUrl": "https://m.media-amazon.com/images/M/MV5BWalton._V1_.jpg" }
            }
        ]
    })
    .to_string();

    let parsed = parse_imdb_suggestion_json(&payload);
    assert_eq!(parsed.titles.len(), 2, "Editorial /best-of/ and videoGame must be dropped");
    assert_eq!(parsed.titles[0].id, "tt12637874");
    assert_eq!(parsed.titles[0].media_type, "series");
    assert_eq!(parsed.titles[0].release_info.as_deref(), Some("2024-"));
    assert_eq!(
        parsed.titles[0].poster.as_deref(),
        Some("https://m.media-amazon.com/images/M/MV5BFallout._V1_QL75_UX340_.jpg")
    );
    assert_eq!(parsed.titles[1].id, "tt15239678");
    assert_eq!(parsed.titles[1].media_type, "movie");
    assert_eq!(parsed.titles[1].release_info.as_deref(), Some("2024"));
    assert_eq!(
        parsed.title_casts.get("tt12637874").map(|v| v.len()),
        Some(3)
    );
    assert_eq!(parsed.people.len(), 1);
    assert_eq!(parsed.people[0].id, "nm0324658");
    assert_eq!(parsed.people[0].name, "Walton Goggins");
    assert_eq!(
        parsed.people[0].portrait.as_deref(),
        Some("https://m.media-amazon.com/images/M/MV5BWalton._V1_QL75_UX280_.jpg")
    );

    // 3. Heroku Tier-0 exclusion
    assert!(is_heroku_addon_url("https://stremio-kickass.herokuapp.com/manifest.json"));
    assert!(!is_heroku_addon_url("https://torrentio.strem.fun/manifest.json"));
    let heroku_addon = InstalledAddon {
        id: "org.stremio.kickass".into(),
        name: "Kickass Torrentio".into(),
        version: "1.0.0".into(),
        description: String::new(),
        transport_url: "https://stremio-kickass.herokuapp.com/manifest.json".into(),
        logo: None,
        types: vec!["movie".into(), "series".into()],
        resources: vec!["stream".into()],
        catalogs: vec![],
        enabled: true,
        official: false,
        configurable: false,
        configuration_required: false,
    };
    let torrentio_addon = InstalledAddon {
        id: "com.stremio.torrentio.addon".into(),
        name: "Torrentio".into(),
        version: "0.0.15".into(),
        description: String::new(),
        transport_url: "https://torrentio.strem.fun/manifest.json".into(),
        logo: None,
        types: vec!["movie".into(), "series".into()],
        resources: vec!["stream".into()],
        catalogs: vec![],
        enabled: true,
        official: false,
        configurable: false,
        configuration_required: false,
    };
    assert!(
        stream_addon_priority_tier_with_options(&heroku_addon, 0, false) >= 2,
        "Heroku addon must NEVER enter Tier 0 or Tier 1"
    );
    assert_eq!(
        stream_addon_priority_tier_with_options(&torrentio_addon, 0, false),
        0,
        "Torrentio free addon must stay in Tier 0"
    );

    // 4. 1-strike HTML/DNS circuit breaker vs 2-strike transient vs 3-strike empty demotion
    assert!(is_html_error_body("  <!DOCTYPE html><html><body>Deprecated</body></html>"));
    assert!(is_html_error_body("<html><head></head></html>"));
    assert!(!is_html_error_body("{\"streams\":[]}"));
    assert!(is_dns_error_text("dns error: failed to lookup address information: NXDOMAIN"));
    assert!(is_dns_error_text("No such host is known. (os error 11001)"));
    assert!(!is_dns_error_text("HTTP 502 Bad Gateway"));

    let mut tracker = FailedAddonTracker::new();
    let dead_key = "https://deprecated.example/manifest.json";
    assert!(!tracker.is_open(dead_key));
    assert!(tracker.record_hard_failure(dead_key, Some("HTML body".into())));
    assert!(tracker.is_open(dead_key), "1-strike hard failure must immediately trip circuit");
    assert!(tracker.is_hard_open(dead_key));
    assert!(tracker.remaining_cooldown_secs(dead_key).unwrap_or(0) > 600);

    let flaky_key = "https://flaky.example/manifest.json";
    assert!(!tracker.record_failure(flaky_key, Some("timeout".into())));
    assert!(!tracker.is_open(flaky_key), "1st transient strike must not trip circuit");
    assert!(tracker.record_failure(flaky_key, Some("timeout".into())));
    assert!(tracker.is_open(flaky_key), "2nd transient strike must trip circuit");
    assert!(!tracker.is_hard_open(flaky_key));

    let empty_key = "https://empty.example/manifest.json";
    assert!(!tracker.record_empty_or_404(empty_key));
    assert!(!tracker.record_empty_or_404(empty_key));
    assert!(tracker.record_empty_or_404(empty_key));
    assert!(tracker.is_demoted(empty_key));
    assert!(!tracker.is_open(empty_key), "Empty/404 demotion must not trip error cooldown");
}

#[test]
fn v030_readme_human_first_zero_pii_and_warm_idle_mpv_guard() {
    let root = manifest_dir();

    // 1. Human-first README.md & zero-PII showcase assertions
    let readme = fs::read_to_string(root.join("README.md")).expect("read README.md");
    let line_count = readme.lines().count();
    assert!(
        (80..=145).contains(&line_count),
        "README.md should be concise and human-first (~110 lines), got {line_count} lines"
    );

    for shot in [
        "assets/screenshots/home.png",
        "assets/screenshots/detail.png",
        "assets/screenshots/player.png",
        "assets/screenshots/ai_subtitles.png",
        "assets/screenshots/discover.png",
    ] {
        assert!(
            readme.contains(shot),
            "README.md must embed showcase screenshot '{shot}'"
        );
        let shot_path = root.join(shot);
        assert!(
            shot_path.is_file(),
            "Missing showcase screenshot file: {}",
            shot_path.display()
        );
        let bytes = fs::read(&shot_path).expect("read screenshot PNG");
        assert!(
            bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "{shot} must be a valid PNG file"
        );
        assert!(
            bytes.len() > 15_000 && bytes.len() <= 800_000,
            "{shot} size {} bytes outside expected optimized showcase range",
            bytes.len()
        );
    }

    // Forbidden internal Rust/Win32 jargon & hardcoded local paths MUST NEVER appear in README.md
    let readme_lower = readme.to_ascii_lowercase();
    for banned in [
        "boundedlruimagecache",
        "ws_ex_toolwindow",
        "semaphore(14)",
        "windowbounds::maximized",
        "retainallimagecache",
        concat!("c:\\", "users\\"),
        concat!("c:/", "users/"),
    ] {
        assert!(
            !readme_lower.contains(banned),
            "README.md must NOT contain internal jargon or hardcoded local path '{banned}'"
        );
    }

    // 2. Warm-idle libmpv guard: pre-warmed idle session must NOT trigger companion bar or sidebar active state
    let app_rs = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let panel_rs =
        fs::read_to_string(root.join("src/ui/player_panel.rs")).expect("read player_panel.rs");
    let shell_rs = fs::read_to_string(root.join("src/ui/shell.rs")).expect("read shell.rs");
    assert!(
        app_rs.contains("pub fn has_active_playback_session(&self) -> bool"),
        "src/app.rs must expose has_active_playback_session() to distinguish active playback from warm-idle prewarm"
    );
    assert!(
        panel_rs.contains("app.has_active_playback_session()"),
        "src/ui/player_panel.rs must gate companion bar visibility via has_active_playback_session()"
    );
    assert!(
        shell_rs.contains("app.has_active_playback_session()"),
        "src/ui/shell.rs must gate Oynatıcıya Dön status via has_active_playback_session()"
    );
}

#[test]
fn v030_zero_cmd_free_ai_and_optional_apikey_invariants() {
    use core::ai_subtitles::{
        resolve_active_backend_with_preset, FREE_CLOUD_MODEL_ID, FREE_CLOUD_REVERSO_URL,
        GOOGLE_TRANSLATE_GTX_URL, GOOGLE_TRANSLATE_MODEL_ID,
    };
    use core::config::{AiSubtitleConfig, AiSubtitleProvider, AppConfig, LocalAiModelPreset};
    use core::local_ai::{inspect_local_ai_status_in, MIN_VALID_GGUF_BYTES};

    let root = manifest_dir();

    // 1. src/app.rs MUST NEVER spawn cmd.exe (uses native Win32 ShellExecuteW with URL safety guard)
    let app_raw = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_raw.split("#[cfg(test)]").next().unwrap_or(&app_raw);
    assert!(
        !app_prod.contains("Command::new(\"cmd\")")
            && !app_prod.contains("Command::new(\"cmd.exe\")"),
        "src/app.rs must contain ZERO Command::new(\"cmd\") calls"
    );
    for required in [
        "ShellExecuteW",
        "is_safe_browser_url",
        "stop_builtin_local_ai()",
        "pub local_ai_status: LocalAiInstallStatus",
        "pub ai_advanced_expanded: bool",
        "pub fn refresh_local_ai_status(&mut self",
        "pub fn set_local_ai_preset(&mut self",
        "pub fn start_local_ai_install(&mut self",
        "pub fn cancel_local_ai_install(&mut self",
        "pub fn toggle_ai_advanced_panel(&mut self",
        "pub fn ai_active_engine_summary_tr(&self) -> String",
        "Google Translate (İndirmesiz · Hazır)",
        "test_ai_connection_with_preset",
        "translate_cues_with_resolved_backend",
        "resolve_active_backend_with_preset",
    ] {
        assert!(
            app_prod.contains(required),
            "src/app.rs missing Local AI / ShellExecuteW invariant '{required}'"
        );
    }

    // 2. All 4 free zero-key options exist (Auto, FreeCloud, GoogleTranslate, BuiltinLocal); default is Auto
    assert_eq!(AiSubtitleProvider::default(), AiSubtitleProvider::Auto);
    assert!(!AiSubtitleProvider::Auto.needs_api_key());
    assert!(!AiSubtitleProvider::FreeCloud.needs_api_key());
    assert!(AiSubtitleProvider::FreeCloud.env_var_names().is_empty());
    assert!(!AiSubtitleProvider::GoogleTranslate.needs_api_key());
    assert!(AiSubtitleProvider::GoogleTranslate.env_var_names().is_empty());
    assert!(!AiSubtitleProvider::BuiltinLocal.needs_api_key());
    assert!(AiSubtitleProvider::BuiltinLocal.env_var_names().is_empty());

    let default_cfg = AppConfig::default();
    assert_eq!(default_cfg.ai_sub.provider, AiSubtitleProvider::Auto);
    assert!(default_cfg.ai_sub.api_key.is_empty());
    assert_eq!(default_cfg.ai_sub_local_preset, LocalAiModelPreset::Gemma3_4B);

    // Offline fresh-dir local AI status is cleanly not-ready
    let uniq = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let empty_root = std::env::temp_dir().join(format!("aether_qa_local_ai_empty_{uniq}"));
    let empty_bin = empty_root.join("bin");
    let empty_models = empty_root.join("models");
    fs::create_dir_all(&empty_bin).expect("create temp empty bin");
    fs::create_dir_all(&empty_models).expect("create temp empty models");
    let fresh_status = inspect_local_ai_status_in(
        &empty_bin,
        &empty_models,
        LocalAiModelPreset::Gemma3_4B,
        MIN_VALID_GGUF_BYTES,
        false,
    );
    let _ = fs::remove_dir_all(&empty_root);
    assert!(!fresh_status.ready());
    assert!(fresh_status.installed_presets.is_empty());

    // Offline async verification: FreeCloud, GoogleTranslate & Auto all resolve cleanly without any API key
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    rt.block_on(async {
        let http = reqwest::Client::builder()
            .no_proxy()
            .build()
            .expect("http client");

        let free_cfg = AiSubtitleConfig {
            provider: AiSubtitleProvider::FreeCloud,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            ..Default::default()
        };
        let free_backend =
            resolve_active_backend_with_preset(&free_cfg, LocalAiModelPreset::Gemma3_4B, &http)
                .await
                .expect("FreeCloud must resolve offline without any API key");
        assert_eq!(free_backend.provider, AiSubtitleProvider::FreeCloud);
        assert!(free_backend.api_key.is_none());
        assert_eq!(free_backend.model, FREE_CLOUD_MODEL_ID);
        assert_eq!(free_backend.base_url, FREE_CLOUD_REVERSO_URL);

        let google_cfg = AiSubtitleConfig {
            provider: AiSubtitleProvider::GoogleTranslate,
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            ..Default::default()
        };
        let google_backend =
            resolve_active_backend_with_preset(&google_cfg, LocalAiModelPreset::Gemma3_4B, &http)
                .await
                .expect("GoogleTranslate must resolve offline without any API key");
        assert_eq!(google_backend.provider, AiSubtitleProvider::GoogleTranslate);
        assert!(google_backend.api_key.is_none());
        assert_eq!(google_backend.model, GOOGLE_TRANSLATE_MODEL_ID);
        assert_eq!(google_backend.base_url, GOOGLE_TRANSLATE_GTX_URL);

        // Zero-config Auto must NEVER fail with NotConfigured out of the box
        let auto_cfg = AiSubtitleConfig {
            provider: AiSubtitleProvider::Auto,
            api_key: String::new(),
            base_url: "http://127.0.0.1:1".to_string(),
            model: String::new(),
            ..Default::default()
        };
        let auto_backend =
            resolve_active_backend_with_preset(&auto_cfg, LocalAiModelPreset::Gemma3_4B, &http)
                .await
                .expect("Zero-config Auto must resolve out of the box without NotConfigured");
        if !auto_cfg.has_explicit_or_env_key()
            && !core::local_ai::inspect_local_ai_status(LocalAiModelPreset::Gemma3_4B).ready()
        {
            assert!(
                matches!(
                    auto_backend.provider,
                    AiSubtitleProvider::FreeCloud
                        | AiSubtitleProvider::Ollama
                        | AiSubtitleProvider::OpenAiCompatible
                ),
                "Zero-config Auto without API key or local runtime must fall back to FreeCloud (or local daemon), got {:?}",
                auto_backend.provider
            );
        }
    });

    // 3. addons_settings.rs exposes all 4 free choices & keeps Model/API Key optional ("İsteğe Bağlı")
    let settings_raw = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read src/ui/addons_settings.rs");
    let settings_prod = settings_raw
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&settings_raw);
    for token in [
        "Ücretsiz AI Çeviri",
        "Otomatik (Ücretsiz)",
        "Ücretsiz Bulut (Reverso)",
        "Google Translate",
        "Ücretsiz Yerel AI (GPU)",
        "Özel Model & API Anahtarı (İsteğe Bağlı)",
        "İsteğe Bağlı",
        "Yerel AI'ı Kur (Tek Tık)",
        "Kurulu ve hazır (GPU/CPU)",
        "toggle_ai_advanced_panel",
        "start_local_ai_install",
        "cancel_local_ai_install",
        "set_local_ai_preset",
        "ai_active_engine_summary_tr",
    ] {
        assert!(
            settings_prod.contains(token),
            "src/ui/addons_settings.rs missing zero-config AI UI token '{token}'"
        );
    }

    let player_raw = fs::read_to_string(root.join("src/ui/cinema_player.rs"))
        .expect("read src/ui/cinema_player.rs");
    let player_prod = player_raw
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&player_raw);
    assert!(
        player_prod.contains("app.ai_active_engine_summary_tr()"),
        "src/ui/cinema_player.rs must show app.ai_active_engine_summary_tr() in Altyazı Stüdyosu"
    );
    assert!(
        !player_prod.contains("Otomatik (Ollama / AI Anahtarı)"),
        "src/ui/cinema_player.rs must not display legacy 'Otomatik (Ollama / AI Anahtarı)' label"
    );

    // 4. Zero Unicode emojis across ALL UI, app, and subtitle/AI modules
    let mut scan_files = vec![
        root.join("src/app.rs"),
        root.join("src/core/subtitles.rs"),
        root.join("src/core/ai_subtitles.rs"),
        root.join("src/core/local_ai.rs"),
    ];
    collect_rs_files(&root.join("src").join("ui"), &mut scan_files);
    for file in scan_files {
        let raw = fs::read_to_string(&file).expect("read source file");
        for (idx, line) in raw.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_disallowed_emoji_char(ch),
                    "{}:{} contains disallowed Unicode emoji U+{:04X}",
                    file.display(),
                    idx + 1,
                    ch as u32
                );
            }
        }
    }
}

#[test]
fn v030_data_durability_auto_recovery_csv_and_exit_flush() {
    use api::stremio::parse_rfc3339_utc;
    use core::config::{AiSubtitleConfig, AiSubtitleProvider, AppConfig};
    use core::library::{
        count_portable_snapshots, export_library_csv, export_library_csv_to_file,
        library_backup_file_path, mirror_portable_backup_to_dir, portable_backup_dir,
        portable_csv_export_path, portable_latest_backup_path, portable_snapshots_dir,
        LibraryStore, WatchStatus, MAX_PORTABLE_SNAPSHOTS,
    };

    // 1. Path helper sanity
    assert_eq!(
        library_backup_file_path().file_name().and_then(|s| s.to_str()),
        Some("library.bak.json")
    );
    assert_eq!(
        portable_backup_dir().file_name().and_then(|s| s.to_str()),
        Some("AetherPlayer")
    );
    assert_eq!(
        portable_latest_backup_path().file_name().and_then(|s| s.to_str()),
        Some("aether-backup-latest.json")
    );
    assert_eq!(
        portable_snapshots_dir().file_name().and_then(|s| s.to_str()),
        Some("snapshots")
    );
    assert_eq!(
        portable_csv_export_path().file_name().and_then(|s| s.to_str()),
        Some("aether-library-export.csv")
    );

    let root_tmp = std::env::temp_dir().join(format!(
        "aether_qa_durability_{}",
        uuid::Uuid::new_v4()
    ));
    let primary = root_tmp.join("appdata").join("library.json");
    let bak = root_tmp.join("appdata").join("library.bak.json");
    let portable_dir = root_tmp.join("Documents").join("AetherPlayer");
    let snaps_dir = portable_dir.join("snapshots");

    // 2. Crash-safe atomic save + .bak rotation + corrupt primary self-healing
    let mut store_v1 = LibraryStore::default();
    store_v1.set_status(
        "tt15239678",
        "movie",
        "Dune, \"Part Two\"",
        None,
        None,
        Some("2024".into()),
        Some("8.5".into()),
        Some(WatchStatus::Completed),
    );
    store_v1.toggle_favorite("tt15239678", "movie", "Dune, \"Part Two\"", None, None);
    store_v1.set_rating("tt15239678", "movie", "Dune, \"Part Two\"", Some(10));
    store_v1
        .save_atomic_to(&primary, Some(&bak))
        .expect("save v1");
    assert!(primary.is_file());
    assert!(!bak.exists(), "first save should not create .bak yet");

    let mut store_v2 = store_v1.clone();
    store_v2.update_playback_progress(
        "tt16358384",
        "series",
        "Tulsa King",
        None,
        None,
        Some(2),
        Some(5),
        1200.0,
        2400.0,
    );
    store_v2
        .save_atomic_to(&primary, Some(&bak))
        .expect("save v2 rotates v1 -> bak");
    assert!(bak.is_file(), "second save must rotate previous valid library to .bak");
    assert_eq!(LibraryStore::load_from(&bak).entries.len(), 1);
    assert_eq!(LibraryStore::load_from(&primary).entries.len(), 2);

    // Corrupt primary and verify self-healing recovery from .bak
    fs::write(&primary, "{corrupted-truncated-json").expect("corrupt primary");
    let (recovered_bak, used_bak) =
        LibraryStore::load_with_fallbacks(&primary, std::slice::from_ref(&bak));
    assert_eq!(used_bak.as_deref(), Some(bak.as_path()));
    assert!(recovered_bak.get("tt15239678").is_some());

    // 3. Portable mirror + API key redaction + 14-day snapshot cap + wiped AppData recovery
    fs::create_dir_all(&snaps_dir).expect("create snapshots dir");
    for day in 1..=16u32 {
        let p = snaps_dir.join(format!("aether-backup-2025-02-{day:02}.json"));
        fs::write(&p, "{}").expect("seed old snapshot");
    }
    let secret = "AIzaQaDurabilityNeverExport999";
    let cfg = AppConfig {
        ai_sub: AiSubtitleConfig {
            provider: AiSubtitleProvider::Gemini,
            api_key: secret.to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let latest_portable =
        mirror_portable_backup_to_dir(&portable_dir, &cfg, &store_v2).expect("mirror portable");
    let raw_portable = fs::read_to_string(&latest_portable).expect("read portable backup");
    assert!(
        !raw_portable.contains(secret),
        "portable mirror must redact API keys"
    );
    assert_eq!(
        count_portable_snapshots(&portable_dir),
        MAX_PORTABLE_SNAPSHOTS,
        "rolling daily snapshots must prune oldest files beyond 14"
    );
    assert!(
        !snaps_dir.join("aether-backup-2025-02-01.json").exists(),
        "oldest snapshot should have been pruned"
    );

    // Wipe AppData completely (remove both primary and .bak) -> recover from portable AetherBackup
    let _ = fs::remove_file(&primary);
    let _ = fs::remove_file(&bak);
    let (recovered_portable, used_portable) =
        LibraryStore::load_with_fallbacks(&primary, &[bak.clone(), latest_portable.clone()]);
    assert_eq!(used_portable.as_deref(), Some(latest_portable.as_path()));
    assert_eq!(recovered_portable.entries.len(), 2);
    assert_eq!(
        recovered_portable
            .get("tt16358384")
            .and_then(|e| e.last_episode.as_deref()),
        Some("S2 E5")
    );

    // 4. Open-format RFC-4180 CSV export with UTF-8 BOM & descending last_watched sort
    let t_old = parse_rfc3339_utc("2026-01-01T10:00:00Z").unwrap();
    let t_new = parse_rfc3339_utc("2026-03-01T21:00:00Z").unwrap();
    let col = store_v2.create_collection("Bilim, \"Kurgu\"").unwrap();
    store_v2.toggle_collection("tt15239678", "movie", "Dune, \"Part Two\"", None, &col.id);
    {
        let d = store_v2.entries.get_mut("tt15239678").unwrap();
        d.resume_position_sec = 900.0;
        d.duration_sec = 1000.0;
        d.last_watched_at = Some(t_old);
        d.updated_at = t_old;
    }
    {
        let tk = store_v2.entries.get_mut("tt16358384").unwrap();
        tk.last_watched_at = Some(t_new);
        tk.updated_at = t_new;
    }
    let csv = export_library_csv(&store_v2);
    assert!(csv.starts_with('\u{FEFF}'), "CSV must begin with UTF-8 BOM");
    let lines: Vec<&str> = csv.trim_start_matches('\u{FEFF}').lines().collect();
    assert_eq!(
        lines[0],
        "imdb_id,title,media_type,year,status,rating,favorite,season,episode,progress_pct,last_watched,collections"
    );
    assert_eq!(lines.len(), 3);
    assert!(
        lines[1].starts_with("tt16358384,Tulsa King,series,"),
        "CSV must sort by effective_last_watched descending"
    );
    assert!(
        lines[2].contains("\"Dune, \"\"Part Two\"\"\"")
            && lines[2].contains("\"Bilim, \"\"Kurgu\"\"\""),
        "CSV must RFC-4180 quote commas and embedded double quotes"
    );
    let csv_file = portable_dir.join("aether-library-export.csv");
    export_library_csv_to_file(&csv_file, &store_v2).expect("write CSV atomically");
    assert_eq!(fs::read_to_string(&csv_file).unwrap(), csv);

    // 5. Smart non-destructive merge_from_backup
    let mut current = LibraryStore::default();
    let c_local = current.create_collection("Yerel Favori").unwrap();
    current.set_status(
        "tt9999991",
        "movie",
        "Keep Local Only",
        None,
        None,
        Some("2025".into()),
        None,
        Some(WatchStatus::Planned),
    );
    current.set_status(
        "tt15239678",
        "movie",
        "Dune, \"Part Two\"",
        None,
        None,
        Some("2024".into()),
        None,
        Some(WatchStatus::Watching),
    );
    current.toggle_collection("tt15239678", "movie", "Dune, \"Part Two\"", None, &c_local.id);
    current.entries.get_mut("tt15239678").unwrap().resume_position_sec = 250.0;

    let merged_count = current.merge_from_backup(store_v2.clone());
    assert_eq!(merged_count, 2);
    assert!(
        current.get("tt9999991").is_some(),
        "merge_from_backup must never delete existing local-only items"
    );
    assert!(current.get("tt16358384").is_some());
    let merged_dune = current.get("tt15239678").unwrap();
    assert_eq!(
        merged_dune.status,
        Some(WatchStatus::Completed),
        "merge_from_backup must preserve richer status (Completed > Watching)"
    );
    assert_eq!(merged_dune.rating, Some(10), "must adopt incoming rating when local is None");
    assert!(merged_dune.favorite, "must OR favorite flag");
    assert_eq!(merged_dune.resume_position_sec, 900.0, "must keep max resume_position_sec");
    assert!(merged_dune.collections.contains(&c_local.id));
    assert!(merged_dune.collections.contains(&col.id));

    let _ = fs::remove_dir_all(&root_tmp);

    // 6. Structural invariants on src/app.rs (Drop flush, player exit flush, demo_showcase guard, cloud push)
    let root = manifest_dir();
    let app_raw = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_raw.split("#[cfg(test)]").next().unwrap_or(&app_raw);
    for token in [
        "pub fn flush_user_data_sync(&mut self)",
        "last_portable_mirror: Arc<Mutex<Option<Instant>>>",
        "pub pending_cloud_push_ids: HashSet<String>",
        "pub cloud_push_busy: bool",
        "pub last_cloud_push_status: Option<String>",
        "pub portable_backup_snapshot_count: usize",
        "pub fn push_all_to_stremio_cloud(&mut self, cx: &mut Context<Self>)",
        "pub fn open_backup_folder(&mut self, cx: &mut Context<Self>)",
        "Stremio Bulutuna yedeklendi (",
        ".library.merge_from_backup(",
        "export_library_csv_to_file(",
        "mirror_portable_backup(",
    ] {
        assert!(
            app_prod.contains(token),
            "src/app.rs missing zero-data-loss durability token '{token}'"
        );
    }

    // Verify Drop for AetherApp calls flush_user_data_sync()
    let drop_section = app_prod
        .find("impl Drop for AetherApp")
        .map(|i| &app_prod[i..(i + 400).min(app_prod.len())])
        .expect("impl Drop for AetherApp must exist");
    assert!(
        drop_section.contains("self.flush_user_data_sync();"),
        "Drop for AetherApp must invoke self.flush_user_data_sync()"
    );

    // Verify demo_showcase write guards inside both flush_user_data_sync and persist_library_async
    let flush_section = app_prod
        .find("pub fn flush_user_data_sync")
        .map(|i| &app_prod[i..(i + 250).min(app_prod.len())])
        .expect("flush_user_data_sync must exist");
    assert!(
        flush_section.contains("if self.demo_showcase") && flush_section.contains("return;"),
        "flush_user_data_sync must early-return in demo_showcase mode"
    );
    let persist_section = app_prod
        .find("fn persist_library_async")
        .map(|i| &app_prod[i..(i + 250).min(app_prod.len())])
        .expect("persist_library_async must exist");
    assert!(
        persist_section.contains("if self.demo_showcase") && persist_section.contains("return;"),
        "persist_library_async must early-return in demo_showcase mode"
    );

    // Verify exit_player_to_previous flushes playback progress BEFORE stopping libmpv
    let exit_section = app_prod
        .find("pub fn exit_player_to_previous")
        .map(|i| &app_prod[i..(i + 4000).min(app_prod.len())])
        .expect("exit_player_to_previous must exist");
    let flush_pos = exit_section
        .find("update_playback_progress")
        .expect("exit_player_to_previous must call update_playback_progress");
    let stop_pos = exit_section
        .find("self.mpv.stop()")
        .expect("exit_player_to_previous must call self.mpv.stop()");
    assert!(
        flush_pos < stop_pos,
        "exit_player_to_previous must flush progress BEFORE stopping libmpv"
    );

    // 7. Settings UI card ("Veri Güvencesi & Kalıcı Yedek") invariants
    let settings_raw = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read src/ui/addons_settings.rs");
    let settings_prod = settings_raw
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&settings_raw);
    for token in [
        "Veri Güvencesi & Kalıcı Yedek",
        "Stremio Bulut (İki Yönlü Eşitleme)",
        "Buluta Şimdi Gönder",
        "push_all_to_stremio_cloud",
        "Otomatik Kalıcı Yedek (Belgeler\\\\AetherPlayer)",
        "Klasörü Aç",
        "open_backup_folder",
        "Taşınabilir Yedek (JSON + Excel/CSV)",
        "Şimdi Yedekle (JSON + CSV)",
        "Yedekten Akıllı Geri Yükle",
    ] {
        assert!(
            settings_prod.contains(token),
            "src/ui/addons_settings.rs missing durability UI token '{token}'"
        );
    }
}

#[test]
fn v032_turbo_ai_subtitle_engine_invariants() {
    use core::ai_subtitles::{
        build_compact_system_prompt, build_compact_user_prompt, build_priority_batches,
        deduplicate_cues_for_translation, gemini_thinking_config_for_model, parse_ai_batch_response,
        provider_batch_caps, provider_max_concurrency, uses_compact_line_protocol, IndexedCue,
        MediaSubtitleContext, MULTILINE_SENTINEL,
    };
    use core::config::{AiSubtitleProvider, AiSubtitleTone};
    use core::subtitles::SubtitleCue;
    use serde_json::json;

    // 1. Gemini thinkingConfig zero-overhead mapping
    assert_eq!(
        gemini_thinking_config_for_model("gemini-2.5-flash"),
        Some(json!({ "thinkingBudget": 0 }))
    );
    assert_eq!(
        gemini_thinking_config_for_model("gemini-2.5-flash-lite"),
        Some(json!({ "thinkingBudget": 0 }))
    );
    assert_eq!(
        gemini_thinking_config_for_model("gemini-2.5-pro"),
        Some(json!({ "thinkingBudget": 128 }))
    );
    assert_eq!(
        gemini_thinking_config_for_model("gemini-3-flash"),
        Some(json!({ "thinkingLevel": "minimal" }))
    );
    assert_eq!(gemini_thinking_config_for_model("gemini-2.0-flash"), None);
    assert_eq!(gemini_thinking_config_for_model("gemini-1.5-flash"), None);

    // 2. Compact id|text protocol & sentinel roundtrip
    assert_eq!(MULTILINE_SENTINEL, " \u{23CE} ");
    assert!(uses_compact_line_protocol(AiSubtitleProvider::Gemini));
    assert!(uses_compact_line_protocol(AiSubtitleProvider::OpenRouter));
    assert!(uses_compact_line_protocol(
        AiSubtitleProvider::OpenAiCompatible
    ));
    assert!(uses_compact_line_protocol(AiSubtitleProvider::Groq));
    assert!(!uses_compact_line_protocol(AiSubtitleProvider::Ollama));
    assert!(!uses_compact_line_protocol(
        AiSubtitleProvider::BuiltinLocal
    ));

    let sys = build_compact_system_prompt(AiSubtitleTone::NaturalCinema);
    assert!(sys.contains("<id>|"));
    let sample_batch = vec![IndexedCue {
        id: 7,
        start_sec: 12.0,
        end_sec: 15.0,
        text: "<i>Hold on!</i>\nDon't move.".to_string(),
    }];
    let user = build_compact_user_prompt(
        &sample_batch,
        &MediaSubtitleContext::default(),
        &["Earlier line".to_string()],
    );
    assert!(user.contains(&format!("7|<i>Hold on!</i>{MULTILINE_SENTINEL}Don't move.")));
    let parsed = parse_ai_batch_response(
        &format!("7|<i>Bekle!</i>{MULTILINE_SENTINEL}Kımıldama."),
        &[7],
    );
    assert_eq!(
        parsed.get(&7).map(String::as_str),
        Some("<i>Bekle!</i>\nKımıldama.")
    );

    // 3. Whole-episode exact-string deduplication & fan-out map
    let cues = vec![
        SubtitleCue { start_sec: 1.0, end_sec: 2.0, text: "Yes.".into() },
        SubtitleCue { start_sec: 3.0, end_sec: 4.0, text: "No.".into() },
        SubtitleCue { start_sec: 5.0, end_sec: 6.0, text: " Yes. ".into() },
        SubtitleCue { start_sec: 7.0, end_sec: 8.0, text: "Yes.".into() },
    ];
    let (unique, fanout) = deduplicate_cues_for_translation(&cues);
    assert_eq!(unique.len(), 2);
    assert_eq!(fanout.get(&1), Some(&vec![1, 3, 4]));
    assert_eq!(fanout.get(&2), Some(&vec![2]));

    // 4. Playback-cursor priority ordering + smart batch caps + concurrency limits
    let indexed: Vec<IndexedCue> = (1..=30)
        .map(|i| IndexedCue {
            id: i,
            start_sec: i as f64 * 5.0,
            end_sec: i as f64 * 5.0 + 4.0,
            text: format!("Line {i}"),
        })
        .collect();
    let priority_batches = build_priority_batches(&indexed, Some(100.0), 4, 10);
    assert_eq!(priority_batches[0].first().unwrap().id, 20);
    assert_eq!(priority_batches[0].len(), 4);
    assert_eq!(priority_batches.last().unwrap().last().unwrap().id, 19);

    assert_eq!(provider_batch_caps(AiSubtitleProvider::Gemini, 30), (12, 80));
    assert_eq!(
        provider_batch_caps(AiSubtitleProvider::OpenRouter, 30),
        (12, 70)
    );
    assert_eq!(
        provider_batch_caps(AiSubtitleProvider::OpenAiCompatible, 30),
        (12, 70)
    );
    assert_eq!(provider_batch_caps(AiSubtitleProvider::Groq, 30), (12, 50));
    assert_eq!(
        provider_batch_caps(AiSubtitleProvider::GoogleTranslate, 30),
        (15, 35)
    );
    assert_eq!(
        provider_batch_caps(AiSubtitleProvider::FreeCloud, 30),
        (12, 24)
    );
    assert_eq!(
        provider_batch_caps(AiSubtitleProvider::BuiltinLocal, 30),
        (8, 14)
    );
    assert_eq!(provider_batch_caps(AiSubtitleProvider::Ollama, 30), (12, 30));

    assert_eq!(provider_max_concurrency(AiSubtitleProvider::Gemini), 5);
    assert_eq!(provider_max_concurrency(AiSubtitleProvider::OpenRouter), 5);
    assert_eq!(
        provider_max_concurrency(AiSubtitleProvider::OpenAiCompatible),
        5
    );
    assert_eq!(provider_max_concurrency(AiSubtitleProvider::FreeCloud), 4);
    assert_eq!(
        provider_max_concurrency(AiSubtitleProvider::GoogleTranslate),
        4
    );
    assert_eq!(provider_max_concurrency(AiSubtitleProvider::Groq), 3);
    assert_eq!(
        provider_max_concurrency(AiSubtitleProvider::BuiltinLocal),
        2
    );
    assert_eq!(provider_max_concurrency(AiSubtitleProvider::Ollama), 2);

    // 5. Structural wiring invariants in app.rs and addons_settings.rs
    let root = manifest_dir();
    let app_raw = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_raw.split("#[cfg(test)]").next().unwrap_or(&app_raw);
    assert!(
        app_prod.contains("translate_cues_with_resolved_backend"),
        "src/app.rs must call translate_cues_with_resolved_backend"
    );
    assert!(
        app_prod.contains("self.mpv_state.time_pos > 1.0"),
        "src/app.rs must pass current playback cursor (> 1.0s) as priority_time_sec"
    );

    let settings_raw = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read src/ui/addons_settings.rs");
    let settings_prod = settings_raw
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&settings_raw);
    for token in [
        "settings-gemini-preset-flash",
        "settings-gemini-preset-flash-lite",
        "gemini-2.5-flash",
        "Dengeli & Hızlı",
        "gemini-2.5-flash-lite",
        "Ultra Hızlı",
    ] {
        assert!(
            settings_prod.contains(token),
            "src/ui/addons_settings.rs missing Gemini speed preset chip token '{token}'"
        );
    }
}

#[test]
fn v040_version_sync_and_security_hygiene_invariants() {
    use core::updater::APP_VERSION;

    let root = manifest_dir();

    // 1. Version sync across Cargo.toml, src/main.rs, and src/core/updater.rs
    assert_eq!(APP_VERSION, "0.7.0");
    let cargo_toml = fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml");
    assert!(
        cargo_toml.contains("version = \"0.7.0\""),
        "Cargo.toml must declare version = \"0.7.0\""
    );
    let main_rs = fs::read_to_string(root.join("src/main.rs")).expect("read src/main.rs");
    assert!(
        main_rs.contains("assert_eq!(ua, Some(\"AetherPlayer/0.7.0\"))"),
        "src/main.rs must sync APP_USER_AGENT assertion to AetherPlayer/0.7.0"
    );
    let updater_rs =
        fs::read_to_string(root.join("src/core/updater.rs")).expect("read src/core/updater.rs");
    assert!(
        updater_rs.contains("assert_eq!(APP_VERSION, \"0.7.0\")")
            && updater_rs.contains("assert_eq!(UPDATER_USER_AGENT, \"AetherPlayer/0.7.0\")"),
        "src/core/updater.rs must sync version assertions to 0.7.0"
    );

    // 2. Security & Hygiene across ALL src/**/*.rs:
    //    - ZERO cmd /C or cmd.exe spawns in production code
    //    - ZERO hardcoded personal usernames/paths anywhere in src/**, README.md, CHANGELOG.md
    let mut all_src_files = Vec::new();
    collect_rs_files(&root.join("src"), &mut all_src_files);
    assert!(
        all_src_files.len() >= 25,
        "Expected at least 25 Rust source files under src/, found {}",
        all_src_files.len()
    );

    for file in &all_src_files {
        let raw = fs::read_to_string(file)
            .unwrap_or_else(|e| panic!("Failed to read {}: {e}", file.display()));
        let prod = raw.split("#[cfg(test)]").next().unwrap_or(&raw);
        let prod_lower = prod.to_ascii_lowercase();
        for forbidden_cmd in [
            "command::new(\"cmd\")",
            "command::new(\"cmd.exe\")",
            "\"cmd /c\"",
            "cmd.exe",
        ] {
            assert!(
                !prod_lower.contains(forbidden_cmd),
                "Production source {} must NEVER spawn cmd.exe / cmd /C (matched '{}')",
                file.display(),
                forbidden_cmd
            );
        }

        let raw_lower = raw.to_ascii_lowercase();
        for pii in [concat!("c:\\", "users\\"), concat!("c:/", "users/")] {
            assert!(
                !raw_lower.contains(pii),
                "Source file {} must NEVER contain hardcoded local user path '{}'",
                file.display(),
                pii
            );
        }
    }

    for doc in ["README.md", "CHANGELOG.md"] {
        let content = fs::read_to_string(root.join(doc))
            .unwrap_or_else(|e| panic!("Failed to read {doc}: {e}"));
        let lower = content.to_ascii_lowercase();
        for pii in [concat!("c:\\", "users\\"), concat!("c:/", "users/")] {
            assert!(
                !lower.contains(pii),
                "{doc} must NEVER contain hardcoded local user path '{pii}'"
            );
        }
    }

    // 3. ZERO Unicode emojis in src/ui/** and src/app.rs
    let mut ui_files = vec![root.join("src/app.rs")];
    collect_rs_files(&root.join("src/ui"), &mut ui_files);
    for file in ui_files {
        let raw = fs::read_to_string(&file).expect("read UI/app file");
        for (idx, line) in raw.lines().enumerate() {
            for ch in line.chars() {
                assert!(
                    !is_disallowed_emoji_char(ch),
                    "{}:{} contains disallowed Unicode emoji U+{:04X}",
                    file.display(),
                    idx + 1,
                    ch as u32
                );
            }
        }
    }
}

#[test]
fn v040_playback_failover_recovery_and_resume_preservation_invariants() {
    use api::stremio::RawAddonStream;
    use core::config::{PreferredLang, StreamProfile};
    use core::library::LibraryStore;
    use core::stream_ranker::{
        rank_streams_with_context, stream_blacklist_key, RankContext,
        FAILOVER_MAX_CANDIDATES as RANKER_FAILOVER_MAX,
    };
    use player::mpv_ffi::FAILOVER_MAX_CANDIDATES as MPV_FAILOVER_MAX;

    // 1. 5-candidate failover constant synchronized between stream_ranker.rs & mpv_ffi.rs
    assert_eq!(RANKER_FAILOVER_MAX, 5);
    assert_eq!(MPV_FAILOVER_MAX, 5);

    // 2. RankContext: 5-candidate diverse failover, wrong-episode filtering & session blacklist
    let mk_stream = |idx: usize, title: &str, addon: &str, hash: &str| RawAddonStream {
        addon_id: addon.to_ascii_lowercase(),
        addon_name: addon.to_string(),
        name: format!("{addon}\n1080p"),
        title: title.to_string(),
        description: String::new(),
        url: None,
        external_url: None,
        info_hash: Some(hash.to_string()),
        file_idx: Some(idx as u32),
        sources: Vec::new(),
        filename: None,
        binge_group: None,
        video_size: None,
        request_headers: std::collections::BTreeMap::new(),
        is_external_hint: false,
    };

    let streams = vec![
        mk_stream(
            0,
            "Show.S02E05.1080p.WEB-DL-FLUX\n👤 900 💾 1.8 GB",
            "Torrentio",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ),
        mk_stream(
            1,
            "Show.S02E05.1080p.WEB-DL-NTb\n👤 750 💾 1.6 GB",
            "Comet",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ),
        mk_stream(
            2,
            "Show.S02E05.1080p.WEB-DL-SYNCOPY\n👤 600 💾 1.5 GB",
            "MediaFusion",
            "cccccccccccccccccccccccccccccccccccccccc",
        ),
        mk_stream(
            3,
            "Show.S02E05.720p.WEB-DL-MiNX\n👤 450 💾 700 MB",
            "Jackettio",
            "dddddddddddddddddddddddddddddddddddddddd",
        ),
        mk_stream(
            4,
            "Show.S02E05.1080p.BluRay-SPARKS\n👤 350 💾 2.1 GB",
            "KnightCrawler",
            "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
        ),
        mk_stream(
            5,
            "Show.S02E05.1080p.WEB-DL-EXTRA\n👤 220 💾 1.9 GB",
            "TPB+",
            "ffffffffffffffffffffffffffffffffffffffff",
        ),
        mk_stream(
            6,
            "Show.S02E01.1080p.WEB-DL-WRONG\n👤 5000 💾 1.4 GB",
            "Torrentio",
            "1111111111111111111111111111111111111111",
        ),
    ];

    let mut ctx = RankContext {
        expected_season: Some(2),
        expected_episode: Some(5),
        prefer_binge_group: None,
        blacklisted_keys: HashSet::new(),
    };
    ctx.blacklisted_keys.insert(stream_blacklist_key(&streams[0]));

    let ranked = rank_streams_with_context(
        &streams,
        StreamProfile::Balanced,
        PreferredLang::Tr,
        false,
        &ctx,
    );
    assert_eq!(
        ranked.failover_queue.len(),
        5,
        "failover queue must carry up to FAILOVER_MAX_CANDIDATES == 5 distinct streams"
    );
    let best = ranked.best.expect("expected best ranked stream");
    assert_ne!(
        best.index, 6,
        "RankContext must reject wrong-episode S02E01 when expecting S02E05"
    );
    assert_ne!(
        best.index, 0,
        "RankContext must demote session-blacklisted stream below healthy alternatives"
    );

    // 3. LibraryStore::update_playback_progress preserves saved resume on pre-connect 0/0 probes
    let mut lib = LibraryStore::default();
    lib.update_playback_progress(
        "tt16358384",
        "series",
        "Tulsa King",
        None,
        None,
        Some(2),
        Some(5),
        1425.0,
        2800.0,
    );
    // Simulate failed/pre-connect playback attempt reporting (0.0, 0.0) for the exact same episode
    lib.update_playback_progress(
        "tt16358384",
        "series",
        "Tulsa King",
        None,
        None,
        Some(2),
        Some(5),
        0.0,
        0.0,
    );
    let preserved = lib.get("tt16358384").expect("library entry must exist");
    assert!(
        (preserved.resume_position_sec - 1425.0).abs() < 0.01,
        "pre-connect 0/0 probe must preserve existing resume_position_sec (got {})",
        preserved.resume_position_sec
    );
    assert!(
        (preserved.duration_sec - 2800.0).abs() < 0.01,
        "pre-connect 0/0 probe must preserve existing duration_sec (got {})",
        preserved.duration_sec
    );

    // Switching to a NEW episode with (0.0, 0.0) must reset resume for the new target
    lib.update_playback_progress(
        "tt16358384",
        "series",
        "Tulsa King",
        None,
        None,
        Some(2),
        Some(6),
        0.0,
        0.0,
    );
    let next_ep = lib.get("tt16358384").expect("entry after episode switch");
    assert_eq!(next_ep.last_episode.as_deref(), Some("S2 E6"));
    assert_eq!(next_ep.resume_position_sec, 0.0);

    // 4. Source invariants for skip_current_failover_candidate, connecting strip & recovery overlay
    let root = manifest_dir();
    let mpv_src = fs::read_to_string(root.join("src/player/mpv_ffi.rs")).expect("read mpv_ffi.rs");
    let mpv_prod = mpv_src.split("#[cfg(test)]").next().unwrap_or(&mpv_src);
    assert!(
        mpv_prod.contains("pub const FAILOVER_MAX_CANDIDATES: usize = 5;")
            && mpv_prod.contains("pub fn skip_current_failover_candidate(&self)"),
        "src/player/mpv_ffi.rs must expose FAILOVER_MAX_CANDIDATES == 5 and skip_current_failover_candidate"
    );

    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    for token in [
        "pub player_recovery_open: bool",
        "skip_current_failover_candidate",
        "RankContext",
    ] {
        assert!(
            app_prod.contains(token),
            "src/app.rs missing v0.4.0 playback/failover token '{token}'"
        );
    }

    let cinema_src =
        fs::read_to_string(root.join("src/ui/cinema_player.rs")).expect("read cinema_player.rs");
    let cinema_prod = cinema_src
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&cinema_src);
    for token in [
        "player_recovery_open",
        "fn render_connecting_strip(",
        "fn render_recovery_overlay(",
    ] {
        assert!(
            cinema_prod.contains(token),
            "src/ui/cinema_player.rs missing v0.4.0 recovery/connecting token '{token}'"
        );
    }
}

#[test]
fn v040_subtitle_engine_hoisted_regex_multi_source_and_recovery_invariants() {
    use core::subtitles::{
        find_gestdown_show_id, parse_gestdown_subtitles_json, parse_yifysubtitles_html,
        repair_turkish_mojibake,
    };
    use serde_json::json;

    let root = manifest_dir();
    let sub_src = fs::read_to_string(root.join("src/core/subtitles.rs"))
        .expect("read subtitles.rs")
        .replace("\r\n", "\n");
    let sub_prod = sub_src.split("#[cfg(test)]").next().unwrap_or(&sub_src);

    // 1. OnceLock regex hoisting: ZERO inline Regex::new outside fn sub_re()
    assert!(
        sub_prod.contains("static SUB_RE: OnceLock<SubRegexes> = OnceLock::new();"),
        "src/core/subtitles.rs must hoist compiled regexes via OnceLock<SubRegexes>"
    );
    let sub_re_start = sub_prod
        .find("fn sub_re() -> &'static SubRegexes")
        .expect("fn sub_re() must exist in src/core/subtitles.rs");
    let after_sub_re_block = sub_prod[sub_re_start..]
        .find("\n}\n")
        .map(|off| sub_re_start + off + 3)
        .expect("fn sub_re() closing brace not found");
    let before_sub_re = &sub_prod[..sub_re_start];
    let after_sub_re = &sub_prod[after_sub_re_block..];
    assert!(
        !before_sub_re.contains("Regex::new") && !after_sub_re.contains("Regex::new"),
        "src/core/subtitles.rs must have ZERO inline Regex::new calls outside hoisted fn sub_re()"
    );

    // 2. Required multi-source & validation symbols
    for token in [
        "pub async fn download_and_validate_subtitle_to_vtt(",
        "YIFYSubtitles",
        "Gestdown",
        "pub fn repair_turkish_mojibake(",
    ] {
        assert!(
            sub_prod.contains(token),
            "src/core/subtitles.rs missing v0.4.0 subtitle token '{token}'"
        );
    }

    // 3. Turkish mojibake repair runtime check
    let broken = "GÃ¼zel bir akÅŸamdÄ±, Ã§ok ÅŸÃ¼kÃ¼r yaÄŸmur durdu.";
    assert_eq!(
        repair_turkish_mojibake(broken),
        "Güzel bir akşamdı, çok şükür yağmur durdu."
    );
    let clean = "İstanbul'da yağmur yağıyor, çok güzel.";
    assert_eq!(repair_turkish_mojibake(clean), clean);

    // 4. YIFYSubtitles HTML parser + Gestdown JSON parser runtime checks
    let yify_html = r#"
        <table>
            <tr data-id="99123">
                <td class="rating-cell"><span class="label">14</span></td>
                <td class="flag-cell"><span class="sub-lang">Turkish</span></td>
                <td><a href="/subtitles/dune-part-two-turkish-yify-99123">Dune.Part.Two.2024.1080p.WEB-DL-FLUX</a></td>
            </tr>
        </table>
    "#;
    let yify_subs = parse_yifysubtitles_html(yify_html, "https://yifysubtitles.ch");
    assert_eq!(yify_subs.len(), 1);
    assert_eq!(yify_subs[0].source, "YIFYSubtitles");
    assert_eq!(yify_subs[0].lang_code, "tr");
    assert!(yify_subs[0].url.contains("/subtitle/dune-part-two-turkish-yify-99123.zip"));

    let gest_search = json!({
        "shows": [
            { "id": "show-tulsa-99", "name": "Tulsa King", "nbSeasons": 2 }
        ]
    });
    assert_eq!(
        find_gestdown_show_id(&gest_search, "Tulsa King", Some(2)).as_deref(),
        Some("show-tulsa-99")
    );
    let gest_subs_json = json!({
        "episode": { "season": 2, "number": 5 },
        "matchingSubtitles": [
            {
                "subtitleId": "sub-abc-123",
                "version": "WEB-DL-NTb",
                "completed": true,
                "hearingImpaired": false,
                "language": "Turkish",
                "downloadUri": "/subtitles/download/sub-abc-123"
            }
        ]
    });
    let gest_subs = parse_gestdown_subtitles_json(&gest_subs_json, "tr", 2, 5);
    assert_eq!(gest_subs.len(), 1);
    assert_eq!(gest_subs[0].source, "Gestdown (Addic7ed)");
    assert_eq!(gest_subs[0].lang_code, "tr");
    // Wrong episode mismatch must be rejected
    assert!(parse_gestdown_subtitles_json(&gest_subs_json, "tr", 2, 6).is_empty());

    // 5. Recovery actions wired in src/app.rs & src/ui/cinema_player.rs
    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    let cinema_src =
        fs::read_to_string(root.join("src/ui/cinema_player.rs")).expect("read cinema_player.rs");
    let cinema_prod = cinema_src
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&cinema_src);
    for token in [
        "reject_current_and_try_next_turkish",
        "force_rescan_subtitles_from_internet",
        "translate_best_english_with_ai",
    ] {
        assert!(
            app_prod.contains(token),
            "src/app.rs missing 1-click subtitle recovery method '{token}'"
        );
        assert!(
            cinema_prod.contains(token),
            "src/ui/cinema_player.rs must wire 1-click subtitle recovery button to '{token}'"
        );
    }
    assert!(
        app_prod.contains("download_and_validate_subtitle_to_vtt"),
        "src/app.rs must validate downloaded subtitles via download_and_validate_subtitle_to_vtt"
    );
}

#[test]
fn v040_freshness_performance_virtualization_and_settings_invariants() {
    use api::discover::{build_advanced_discover_variables_as_of, AdvancedDiscoverQuery};
    use api::stremio::{DiscoverSort, DiscoverYearRange, META_DETAIL_SERIES_TTL_SECS};
    use chrono::NaiveDate;

    // 1. Freshness TTL (2h for ongoing series) + future-release cap in Discover GraphQL variables
    assert_eq!(META_DETAIL_SERIES_TTL_SECS, 2 * 60 * 60);

    let today = NaiveDate::from_ymd_opt(2026, 12, 26).expect("valid date");
    let newest_q = AdvancedDiscoverQuery {
        media_type: "movie".to_string(),
        genre: None,
        extra_genres: Vec::new(),
        theme: None,
        custom_keyword: None,
        year_range: DiscoverYearRange::All,
        min_imdb: None,
        min_votes_override: None,
        sort: DiscoverSort::NewestDesc,
        after_cursor: None,
        limit: 24,
    };
    let vars = build_advanced_discover_variables_as_of(&newest_q, today);
    let release_end = vars
        .pointer("/constraints/releaseDateConstraint/releaseDateRange/end")
        .and_then(|v| v.as_str());
    assert_eq!(
        release_end,
        Some("2026-12-26"),
        "Discover Newest query must cap releaseDateRange.end at today to exclude unreleased noise"
    );

    // 2. Startup cache seeding + viewport row virtualization + occlude + format_runtime_tr + settings toggles
    let root = manifest_dir();
    let stremio_src = fs::read_to_string(root.join("src/api/stremio.rs")).expect("read stremio.rs");
    assert!(
        stremio_src.contains("pub fn seed_global_catalog_cache("),
        "src/api/stremio.rs must export seed_global_catalog_cache"
    );

    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    assert!(
        app_prod.contains("seed_global_catalog_cache("),
        "src/app.rs must hydrate global catalog cache via seed_global_catalog_cache()"
    );

    let lib_ui = fs::read_to_string(root.join("src/ui/library.rs")).expect("read ui/library.rs");
    let lib_prod = lib_ui.split("#[cfg(test)]").next().unwrap_or(&lib_ui);
    for token in [
        "LIBRARY_VIRTUAL_OVERSCAN_ROWS",
        "fn compute_library_virtual_window(",
        "top_spacer_px",
        "bottom_spacer_px",
    ] {
        assert!(
            lib_prod.contains(token),
            "src/ui/library.rs missing viewport row virtualization token '{token}'"
        );
    }

    let disc_ui = fs::read_to_string(root.join("src/ui/discover.rs")).expect("read ui/discover.rs");
    let disc_prod = disc_ui.split("#[cfg(test)]").next().unwrap_or(&disc_ui);
    for token in [
        "DISCOVER_VIRTUAL_OVERSCAN_ROWS",
        "fn compute_discover_virtual_window(",
        "top_spacer_px",
        "bottom_spacer_px",
    ] {
        assert!(
            disc_prod.contains(token),
            "src/ui/discover.rs missing viewport row virtualization token '{token}'"
        );
    }

    let palette_ui = fs::read_to_string(root.join("src/ui/command_palette.rs"))
        .expect("read ui/command_palette.rs");
    let palette_prod = palette_ui.split("#[cfg(test)]").next().unwrap_or(&palette_ui);
    assert!(
        palette_prod.contains(".occlude()"),
        "src/ui/command_palette.rs must apply .occlude() to prevent background click bleed-through"
    );

    let ui_mod = fs::read_to_string(root.join("src/ui/mod.rs")).expect("read ui/mod.rs");
    let detail_ui = fs::read_to_string(root.join("src/ui/detail.rs")).expect("read ui/detail.rs");
    assert!(
        ui_mod.contains("pub fn format_runtime_tr(") && detail_ui.contains("format_runtime_tr("),
        "format_runtime_tr must be exported in src/ui/mod.rs and used in src/ui/detail.rs"
    );

    let settings_ui = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read ui/addons_settings.rs");
    let settings_prod = settings_ui
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&settings_ui);
    for token in [
        "auto_skip_intro",
        "night_mode_audio",
        "Jeneriği Otomatik Atla",
        "Gece Modu Ses",
        "en iyi 5 kaynağa",
    ] {
        assert!(
            settings_prod.contains(token),
            "src/ui/addons_settings.rs missing v0.4.0 playback setting token '{token}'"
        );
    }
}

#[test]
fn v050_manual_subtitles_sync_innovations_and_ai_glossary_invariants() {
    use core::ai_subtitles::{clean_sdh_text, extract_proper_noun_glossary};
    use core::subtitles::{
        compute_anchor_alignment, compute_two_point_affine, cues_to_srt, cues_to_vtt,
        parse_subtitle_cues, repair_turkish_mojibake, rescale_cues_fps,
        validate_and_convert_subtitle_bytes_manual, SubEpisodePref, SubPrefsStore, SubtitleCue,
        SUB_PREFS_MAX_ENTRIES,
    };

    // 1. Manual subtitle import accepts < 15 cues with soft `looks_forced = true`
    let short_srt =
        "1\n00:00:01,000 --> 00:00:03,200\nManuel altyazı satırı.\n\n2\n00:00:04,000 --> 00:00:06,500\nİkinci satır.\n";
    let (vtt, cues, count, span, forced) =
        validate_and_convert_subtitle_bytes_manual(short_srt.as_bytes(), None)
            .expect("manual import must accept < 15 cues");
    assert_eq!(count, 2);
    assert_eq!(cues.len(), 2);
    assert!(forced, "2-cue manual file must flag looks_forced = true");
    assert!(span >= 5.0);
    assert!(vtt.starts_with("WEBVTT"));

    // 2. MicroDVD `{start}{end}`, SubViewer `HH:MM:SS.cc,HH:MM:SS.cc`, and hardened ASS vector drawing skip
    let microdvd =
        "{1}{1}25.000\r\n{25}{75}{y:i}Merhaba dünya!|{f:Arial}İkinci satır.\r\n{100}{150}Üçüncü satır.\r\n";
    let (_, md_cues, md_count, _, _) =
        validate_and_convert_subtitle_bytes_manual(microdvd.as_bytes(), None)
            .expect("MicroDVD manual import");
    assert_eq!(md_count, 2);
    assert!((md_cues[0].start_sec - 1.0).abs() < 0.05);
    assert!((md_cues[0].end_sec - 3.0).abs() < 0.05);
    assert_eq!(md_cues[0].text, "Merhaba dünya!\nİkinci satır.");

    let subviewer = "[INFORMATION]\n[TITLE]Test\n[SUBTITLE]\n00:00:02.50,00:00:05.00\nİlk satır[br]Alt satır\n\n00:00:06.00,00:00:08.50\nSonraki cümle\n";
    let (_, sv_cues, sv_count, _, _) =
        validate_and_convert_subtitle_bytes_manual(subviewer.as_bytes(), None)
            .expect("SubViewer manual import");
    assert_eq!(sv_count, 2);
    assert!((sv_cues[0].start_sec - 2.5).abs() < 0.05);
    assert_eq!(sv_cues[0].text, "İlk satır\nAlt satır");

    let ass = "[Script Info]\nTitle: Hardened\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,0,,{\\p1}m 0 0 l 100 0 100 100{\\p0}\nDialogue: 0,0:00:04.00,0:00:06.50,Default,,0,0,0,,{\\i1}Gerçek diyalog{\\i0}\n";
    let ass_cues = parse_subtitle_cues(ass);
    assert_eq!(ass_cues.len(), 1, "ASS vector drawing cue must be discarded");
    assert!(ass_cues[0].text.contains("Gerçek diyalog"));

    // 3. CP1254-as-CP1252 (`ý/þ/ð`) mojibake repair + Icelandic/Czech guard
    let cp1254_broken = "Güneþ doðacak, hazýr mýsýn? Ýstanbul'da Þehir ve Ð.";
    assert_eq!(
        repair_turkish_mojibake(cp1254_broken),
        "Güneş doğacak, hazır mısın? İstanbul'da Şehir ve Ğ."
    );
    let icelandic = "Það er mjög gott veður í dag, ég fer heim á morgun.";
    assert_eq!(repair_turkish_mojibake(icelandic), icelandic);

    // 4. `cues_to_vtt` sanitization & `cues_to_srt` export
    let dirty_cues = vec![
        SubtitleCue {
            start_sec: 1.25,
            end_sec: 3.75,
            text: "Satır bir\n\n00:00:02.000 --> 00:00:03.000\nSatır iki".to_string(),
        },
        SubtitleCue {
            start_sec: 5.0,
            end_sec: 7.5,
            text: "Temiz satır".to_string(),
        },
    ];
    let exported_vtt = cues_to_vtt(&dirty_cues);
    assert!(exported_vtt.starts_with("WEBVTT\n\n"));
    let reparsed_vtt = parse_subtitle_cues(&exported_vtt);
    assert_eq!(
        reparsed_vtt.len(),
        2,
        "cues_to_vtt sanitization must prevent embedded blank lines / arrows from splitting cues"
    );

    let exported_srt = cues_to_srt(&dirty_cues);
    assert!(exported_srt.contains("1\n00:00:01,250 --> 00:00:03,750\n"));
    assert!(exported_srt.contains("2\n00:00:05,000 --> 00:00:07,500\nTemiz satır"));

    // 5. `SubPrefsStore` persistence, clamping, manual clear & 500-entry LRU cap
    assert_eq!(SUB_PREFS_MAX_ENTRIES, 500);
    let tmp_prefs = std::env::temp_dir().join(format!(
        "aether-qa-sub-prefs-{}.json",
        uuid::Uuid::new_v4()
    ));
    let mut prefs = SubPrefsStore::default();
    prefs.upsert(
        "tt12637874:1:1",
        SubEpisodePref {
            sub_fingerprint: "fp-fallout-s1e1".to_string(),
            sub_delay: 9999.0, // clamped to +/- 600s
            affine_a: 2.5,     // clamped to 0.85..=1.18
            affine_b: -1.25,
            manual_vtt_path: Some("fallout_manual.vtt".to_string()),
            manual_label: Some("Fallout.S01E01.TR.srt".to_string()),
            updated_at: 1_700_000_001,
        },
    );
    prefs.save_to(&tmp_prefs).expect("save SubPrefsStore");
    let mut loaded_prefs = SubPrefsStore::load_from(&tmp_prefs);
    let p = loaded_prefs
        .get("tt12637874:1:1")
        .expect("loaded episode pref");
    assert!((p.sub_delay - 600.0).abs() < 1e-6);
    assert!((p.affine_a - 1.18).abs() < 1e-6);
    assert!(loaded_prefs.clear_manual("tt12637874:1:1"));
    assert!(loaded_prefs.get("tt12637874:1:1").unwrap().manual_vtt_path.is_none());
    let _ = fs::remove_file(&tmp_prefs);

    // 6. FPS rescale, 2-point affine sync & embedded-to-online anchor alignment
    let pal_cues = vec![SubtitleCue {
        start_sec: 100.0,
        end_sec: 104.0,
        text: "PAL cue".to_string(),
    }];
    let ntsc_cues = rescale_cues_fps(&pal_cues, 25.0, 23.976);
    assert!((ntsc_cues[0].start_sec - (100.0 * 25.0 / 23.976)).abs() < 0.01);

    let (a, b) = compute_two_point_affine(100.0, 102.0, 1100.0, 1144.71)
        .expect("valid 2-point affine sync");
    assert!((a - 1.04271).abs() < 0.001);
    assert!((a * 100.0 + b - 102.0).abs() < 0.01);
    assert!(
        compute_two_point_affine(100.0, 100.0, 120.0, 120.0).is_err(),
        "< 60s separation must be rejected"
    );
    assert!(
        compute_two_point_affine(100.0, 100.0, 200.0, 400.0).is_err(),
        "extreme drift ratio outside 0.85..=1.18 must be rejected"
    );

    let ref_cues: Vec<SubtitleCue> = (0..30)
        .map(|i| {
            let t = 15.0 + (i as f64) * 12.0 + ((i % 3) as f64) * 1.7;
            SubtitleCue {
                start_sec: t,
                end_sec: t + 2.5,
                text: format!("Reference dialogue line {i}"),
            }
        })
        .collect();
    // Target cues shifted by -3.4s relative to reference (so aligning target->ref yields +3.4s)
    let tgt_cues: Vec<SubtitleCue> = ref_cues
        .iter()
        .map(|c| SubtitleCue {
            start_sec: c.start_sec - 3.4,
            end_sec: c.end_sec - 3.4,
            text: format!("Türkçe satır {}", c.start_sec as i32),
        })
        .collect();
    let anchor = compute_anchor_alignment(&ref_cues, &tgt_cues)
        .expect("anchor alignment must succeed on shifted cues");
    assert!((anchor.affine_a - 1.0).abs() < 0.01);
    assert!((anchor.offset_b - 3.4).abs() < 0.25);
    assert!(anchor.matched_ratio >= 0.8);

    // 7. AI Subtitle proper-noun glossary extraction & SDH cleaner
    let glossary_cues: Vec<SubtitleCue> = [
        "We must reach Arrakis before dawn.",
        "The spice on Arrakis controls everything.",
        "Tell Harkonnen that Arrakis belongs to the Fremen.",
        "The Fremen never forget Harkonnen.",
        "Our Fremen scouts spotted Harkonnen ships.",
    ]
    .iter()
    .enumerate()
    .map(|(i, t)| SubtitleCue {
        start_sec: i as f64 * 4.0,
        end_sec: i as f64 * 4.0 + 3.0,
        text: (*t).to_string(),
    })
    .collect();
    let glossary = extract_proper_noun_glossary(
        &glossary_cues,
        Some("Dune: Part Two"),
        &["Timothée Chalamet".to_string(), "Zendaya".to_string()],
    );
    assert!(glossary.len() <= 18);
    assert!(
        glossary.iter().any(|g| g == "Arrakis"),
        "recurring proper noun Arrakis must appear in glossary: {glossary:?}"
    );
    assert!(
        glossary.iter().any(|g| g == "Fremen"),
        "recurring proper noun Fremen must appear in glossary: {glossary:?}"
    );

    assert_eq!(
        clean_sdh_text("[door slams]\nJOHN: (whispering) Hold the line!\n\u{266A} dramatic music \u{266A}"),
        "Hold the line!"
    );
    assert_eq!(
        clean_sdh_text("- LUCY: <i>We made it.</i>"),
        "- <i>We made it.</i>"
    );

    // 8. Win32 native file picker & GPUI drag-and-drop wiring invariants
    let root = manifest_dir();
    let vh_src = fs::read_to_string(root.join("src/player/video_host.rs"))
        .expect("read src/player/video_host.rs");
    let vh_prod = vh_src.split("#[cfg(test)]").next().unwrap_or(&vh_src);
    assert!(
        vh_prod.contains("pub fn open_subtitle_file_dialog_async("),
        "src/player/video_host.rs must export open_subtitle_file_dialog_async"
    );

    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    assert!(
        app_prod.contains("open_subtitle_file_dialog_async("),
        "src/app.rs must invoke open_subtitle_file_dialog_async"
    );
    assert!(
        app_prod.contains(".on_drop::<ExternalPaths>("),
        "src/app.rs must wire GPUI .on_drop::<ExternalPaths> for subtitle drag-and-drop"
    );
}

#[test]
fn v050_player_perf_pip_sleep_timer_and_bugfix_invariants() {
    use api::stremio::{normalize_manifest_url, RawAddonStream};
    use chrono::NaiveDate;
    use core::calendar::is_calendar_episode_watched;
    use core::config::{PreferredLang, StreamProfile};
    use core::library::{episode_key, LibraryStore, WatchHistoryEntry, WatchStatus};
    use core::stream_ranker::{rank_streams_with_context, RankContext};
    use core::subtitles::{decode_subtitle_bytes, parse_subtitle_cues};
    use player::mpv_ffi::{MPV_STREAM_LAVF_O_BASE, MPV_STREAM_LAVF_O_REMOTE_HTTP};
    use player::server::merge_tracker_urls;

    let root = manifest_dir();

    // 1. Player perf & libmpv reliability invariants
    assert!(MPV_STREAM_LAVF_O_BASE.contains("reconnect_on_network_error=1"));
    assert!(MPV_STREAM_LAVF_O_REMOTE_HTTP.contains("reconnect_on_network_error=1"));

    let mpv_src =
        fs::read_to_string(root.join("src/player/mpv_ffi.rs")).expect("read src/player/mpv_ffi.rs");
    let mpv_prod = mpv_src.split("#[cfg(test)]").next().unwrap_or(&mpv_src);
    for token in [
        "(\"demuxer-lavf-probesize\", \"2000000\")",
        "(\"demuxer-lavf-analyzeduration\", \"1.5\")",
        "(\"hwdec-codecs\", \"all\")",
        "reconnect_on_network_error=1",
        "pub fn seek_absolute_keyframes(",
        "pub fn set_muted(",
        "pub fn set_video_aspect_override(",
        "wait_event_raw(-1.0)",
        "struct PlaylistEntryTracker",
    ] {
        assert!(
            mpv_prod.contains(token),
            "src/player/mpv_ffi.rs missing v0.5.0 perf/reliability token '{token}'"
        );
    }

    // 2. Picture-in-Picture (PiP), Sleep Timer & "What Did They Say?" invariants
    let vh_src = fs::read_to_string(root.join("src/player/video_host.rs"))
        .expect("read src/player/video_host.rs");
    let vh_prod = vh_src.split("#[cfg(test)]").next().unwrap_or(&vh_src);
    for token in [
        "pub fn enter_pip_mode(",
        "pub fn exit_pip_mode(",
        "pub fn begin_pip_window_drag(",
    ] {
        assert!(
            vh_prod.contains(token),
            "src/player/video_host.rs missing PiP Win32 helper '{token}'"
        );
    }

    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    for token in [
        "pub enum SleepTimerMode",
        "SleepTimerMode::EndOfEpisode",
        "pub fn what_did_they_say(",
        "enter_pip_mode(",
        "exit_pip_mode(",
        "begin_pip_window_drag(",
    ] {
        assert!(
            app_prod.contains(token),
            "src/app.rs missing v0.5.0 cinema feature token '{token}'"
        );
    }

    // 3. UTF-8 non-ASCII safety across stremio.rs, subtitles.rs, stream_ranker.rs & server.rs
    let _ = normalize_manifest_url("şğüçöıİ://example.com/manifest.json");
    let _ = normalize_manifest_url("çöşğüıİ");

    let non_ascii_sub = "1\n00:00:01,000 --> 00:00:03,000\nŞöhretli öğrenci çağdaş İstanbul'da.\n";
    let decoded = decode_subtitle_bytes(non_ascii_sub.as_bytes());
    let parsed_cues = parse_subtitle_cues(&decoded);
    assert_eq!(parsed_cues.len(), 1);

    let turkish_url_stream = RawAddonStream {
        addon_id: "qa.utf8".into(),
        addon_name: "UTF8 Test".into(),
        name: "1080p".into(),
        title: "Şöhret.1080p.WEB-DL".into(),
        description: String::new(),
        url: Some("Şöhreğ://stream.example/film.mkv".into()),
        external_url: None,
        info_hash: None,
        file_idx: None,
        sources: Vec::new(),
        filename: None,
        binge_group: None,
        video_size: None,
        request_headers: std::collections::BTreeMap::new(),
        is_external_hint: false,
    };
    let _ = rank_streams_with_context(
        &[turkish_url_stream],
        StreamProfile::Balanced,
        PreferredLang::Tr,
        false,
        &RankContext::default(),
    );

    let bad_trackers = vec![
        "ağaçları://example.com".to_string(),
        "şğü".to_string(),
        "TRACKER:udp://tracker.opentrackr.org:1337/announce".to_string(),
    ];
    let merged_trackers = merge_tracker_urls(Some(&bad_trackers));
    assert!(
        merged_trackers
            .iter()
            .any(|t| t == "udp://tracker.opentrackr.org:1337/announce"),
        "merge_tracker_urls must safely ignore non-ASCII prefixes while normalizing valid trackers"
    );

    // 4. Watchlist remove clears `Planned` cleanly when no other user metadata exists
    let mut store = LibraryStore::default();
    let added = store
        .set_in_stremio_library(
            "tt15239678",
            "movie",
            "Dune: Part Two",
            None,
            None,
            Some("2024".into()),
            Some("8.5".into()),
            true,
        )
        .expect("adding to library must create entry");
    assert_eq!(added.status, Some(WatchStatus::Planned));
    assert!(store.get("tt15239678").is_some_and(|e| e.in_stremio_library));

    let after_remove = store.set_in_stremio_library(
        "tt15239678",
        "movie",
        "Dune: Part Two",
        None,
        None,
        None,
        None,
        false,
    );
    assert!(
        after_remove
            .as_ref()
            .is_some_and(|e| !e.in_stremio_library && e.status.is_none())
            && store.get("tt15239678").is_none(),
        "removing a Planned-only item from watchlist must clear Planned and remove empty record"
    );

    // 5. Backup merge preserves newer episode & resume position, unions watched_episodes & merges history
    let mut local_store = LibraryStore::default();
    local_store.update_playback_progress(
        "tt11280740",
        "series",
        "Severance",
        None,
        None,
        Some(1),
        Some(4),
        900.0,
        3000.0,
    );
    local_store.toggle_episode_watched("tt11280740", "series", "Severance", None, 1, 1);

    let mut incoming_backup = LibraryStore::default();
    incoming_backup.update_playback_progress(
        "tt11280740",
        "series",
        "Severance",
        None,
        None,
        Some(1),
        Some(2),
        2400.0,
        3000.0,
    );
    incoming_backup.toggle_episode_watched("tt11280740", "series", "Severance", None, 1, 2);
    incoming_backup.record_watch_history_entry(WatchHistoryEntry {
        id: "tt11280740".into(),
        media_type: "series".into(),
        title: "Severance".into(),
        poster: None,
        season: Some(1),
        episode: Some(2),
        episode_title: Some("Half Loop".into()),
        position_sec: 2400.0,
        duration_sec: 3000.0,
        watched_at: chrono::Utc::now(),
    });

    local_store.merge_from_backup(incoming_backup);
    let sev = local_store.get("tt11280740").expect("merged series entry");
    assert_eq!(sev.last_season, Some(1));
    assert_eq!(
        sev.last_episode_num,
        Some(4),
        "older backup episode must NOT overwrite newer local episode progress"
    );
    assert!((sev.resume_position_sec - 900.0).abs() < 1.0);
    assert!(sev.watched_episodes.contains(&episode_key(1, 1)));
    assert!(sev.watched_episodes.contains(&episode_key(1, 2)));
    assert!(
        !local_store.watch_history.is_empty(),
        "backup merge must preserve watch_history entries"
    );

    // 6. Calendar 3-second accidental play MUST NOT be marked watched
    let today = NaiveDate::from_ymd_opt(2026, 12, 26).unwrap();
    let yesterday = NaiveDate::from_ymd_opt(2026, 12, 25).unwrap();
    let tomorrow = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();

    let mut cal_store = LibraryStore::default();
    cal_store.update_playback_progress(
        "tt12637874",
        "series",
        "Fallout",
        None,
        None,
        Some(2),
        Some(4),
        3.0,
        3000.0,
    );
    let entry = cal_store.get("tt12637874").unwrap();
    assert!(
        !is_calendar_episode_watched(entry, 2, 4, today, today),
        "3-second accidental play must NEVER be treated as watched in Calendar"
    );
    assert!(
        is_calendar_episode_watched(entry, 2, 3, yesterday, today),
        "strictly earlier episode should remain watched via legacy watermark fallback"
    );
    cal_store.toggle_episode_watched("tt12637874", "series", "Fallout", None, 2, 4);
    let entry_explicit = cal_store.get("tt12637874").unwrap();
    assert!(is_calendar_episode_watched(entry_explicit, 2, 4, today, today));
    assert!(
        !is_calendar_episode_watched(entry_explicit, 2, 4, tomorrow, today),
        "unaired future episode must never appear watched"
    );
}

#[test]
fn v050_addons_hub_and_github_auto_updater_invariants() {
    use api::stremio::{
        curated_featured_addons, AddonCatalogCategory, AddonCatalogTab, InstalledAddon,
        StremioSession,
    };
    use core::local_ai::extract_zip_entry_bytes;
    use core::updater::{
        apply_staged_update_and_spawn, can_self_update_in_place, parse_sha256sums, sha256_hex,
        verify_windows_gui_pe, Sha256, StagedUpdate,
    };

    // 1. Addons Hub tabs, categories & curated 15 verified / 8 starter pack addons
    assert_eq!(
        AddonCatalogTab::ALL,
        &[
            AddonCatalogTab::Installed,
            AddonCatalogTab::Community,
            AddonCatalogTab::Official,
        ]
    );
    assert_eq!(AddonCatalogCategory::ALL.len(), 8);

    let curated = curated_featured_addons();
    assert_eq!(
        curated.len(),
        15,
        "curated_featured_addons must expose exactly 15 live-verified addons"
    );
    let starter_pack: Vec<_> = curated.iter().filter(|a| a.starter_pack).collect();
    assert_eq!(
        starter_pack.len(),
        8,
        "curated starter pack must contain exactly 8 zero-config addons"
    );
    for entry in &starter_pack {
        assert!(
            !entry.configuration_required,
            "starter pack addon '{}' must not require manual configuration",
            entry.name
        );
    }
    assert!(curated
        .iter()
        .any(|a| a.matches_category(AddonCatalogCategory::Streams)));
    assert!(curated
        .iter()
        .any(|a| a.matches_category(AddonCatalogCategory::Subtitles)));
    assert!(curated.iter().any(|a| a.matches_query("altyazı")));

    // 2. `StremioSession::merge_synced_addons` preserves local enabled state
    let mut session = StremioSession::default();
    session.addons = vec![InstalledAddon {
        id: "com.stremio.torrentio.addon".into(),
        name: "Torrentio".into(),
        version: "0.0.14".into(),
        description: String::new(),
        transport_url: "https://torrentio.strem.fun/manifest.json".into(),
        logo: None,
        resources: vec!["stream".into()],
        types: vec!["movie".into(), "series".into()],
        catalogs: vec![],
        enabled: false, // user explicitly disabled locally
        official: false,
        configurable: true,
        configuration_required: false,
    }];
    session.merge_synced_addons(vec![InstalledAddon {
        id: "com.stremio.torrentio.addon".into(),
        name: "Torrentio".into(),
        version: "0.0.15".into(),
        description: "Updated".into(),
        transport_url: "https://torrentio.strem.fun/manifest.json".into(),
        logo: Some("https://torrentio.strem.fun/images/logo_v1.png".into()),
        resources: vec!["stream".into()],
        types: vec!["movie".into(), "series".into()],
        catalogs: vec![],
        enabled: true,
        official: false,
        configurable: true,
        configuration_required: false,
    }]);
    assert_eq!(session.addons.len(), 1);
    assert!(
        !session.addons[0].enabled,
        "merge_synced_addons must preserve user's local disabled state"
    );
    assert_eq!(session.addons[0].version, "0.0.15");

    // 3. Pure-Rust SHA-256 NIST FIPS 180-4 test vectors
    assert_eq!(
        sha256_hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let mut streaming_hasher = Sha256::new();
    streaming_hasher.update(b"abcdbcdecdefdefgefghfghighij");
    streaming_hasher.update(b"hijkijkljklmklmnlmnomnopnopq");
    assert_eq!(
        streaming_hasher.finalize_hex(),
        "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
    );

    // 4. `parse_sha256sums` GNU format parsing & validation
    let zip_h = "a".repeat(64);
    let exe_h = "b".repeat(64);
    let sums_txt = format!(
        "# comment\n{zip_h}  AetherPlayer-v0.5.0-windows-x64.zip\n{exe_h} *./aether-gpui.exe\ndeadbeef  invalid.bin\n"
    );
    let sums = parse_sha256sums(&sums_txt);
    assert_eq!(sums.len(), 2);
    assert_eq!(
        sums.get("AetherPlayer-v0.5.0-windows-x64.zip").map(String::as_str),
        Some(zip_h.as_str())
    );
    assert_eq!(
        sums.get("aether-gpui.exe").map(String::as_str),
        Some(exe_h.as_str())
    );

    // 5. `verify_windows_gui_pe` accepts x64 PE32+ GUI (Subsystem == 2) and rejects CUI (Subsystem == 3)
    let make_synthetic_pe = |subsystem: u16| -> Vec<u8> {
        let mut buf = vec![0u8; 0x200];
        buf[0..2].copy_from_slice(b"MZ");
        let e_lfanew: u32 = 0x80;
        buf[0x3C..0x40].copy_from_slice(&e_lfanew.to_le_bytes());
        let pe = e_lfanew as usize;
        buf[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let coff = pe + 4;
        buf[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes()); // AMD64
        buf[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes()); // SizeOfOptionalHeader
        let opt = coff + 20;
        buf[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes()); // PE32+
        buf[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        buf
    };
    let valid_gui_pe = make_synthetic_pe(2);
    assert!(verify_windows_gui_pe(&valid_gui_pe).is_ok());
    assert!(verify_windows_gui_pe(&make_synthetic_pe(3)).is_err());
    assert!(verify_windows_gui_pe(b"not a pe binary").is_err());

    // 6. `extract_zip_entry_bytes` pure-Rust ZIP extraction & security guards
    let crc32_ieee = |data: &[u8]| -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
            }
        }
        !crc
    };
    let build_stored_zip = |name: &str, payload: &[u8]| -> Vec<u8> {
        let crc = crc32_ieee(payload);
        let len = payload.len() as u32;
        let name_b = name.as_bytes();
        let mut out = Vec::new();
        // Local file header
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_b);
        out.extend_from_slice(payload);
        let cd_offset = out.len() as u32;
        // Central directory header
        out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version made by
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(name_b.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(&0u16.to_le_bytes()); // comment
        out.extend_from_slice(&0u16.to_le_bytes()); // disk
        out.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        out.extend_from_slice(&0u32.to_le_bytes()); // external attr
        out.extend_from_slice(&0u32.to_le_bytes()); // local header offset
        out.extend_from_slice(name_b);
        let cd_size = (out.len() as u32) - cd_offset;
        // EOCD
        out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    };
    let synthetic_zip = build_stored_zip("aether-gpui.exe", &valid_gui_pe);
    let extracted_pe = extract_zip_entry_bytes(&synthetic_zip, "aether-gpui.exe", 1024 * 1024)
        .expect("extract_zip_entry_bytes must extract valid stored PE");
    assert_eq!(extracted_pe, valid_gui_pe);
    assert!(verify_windows_gui_pe(&extracted_pe).is_ok());
    assert!(
        extract_zip_entry_bytes(&synthetic_zip, "../aether-gpui.exe", 1024 * 1024).is_err(),
        "path traversal target basename must be rejected"
    );
    assert!(
        extract_zip_entry_bytes(&synthetic_zip, "aether-gpui.exe", 16).is_err(),
        "max_bytes cap must be enforced"
    );

    // 7. `can_self_update_in_place` + `apply_staged_update_and_spawn` zero-CMD & shell banner wiring
    let _ = can_self_update_in_place();
    let missing_staged = StagedUpdate {
        version: "0.5.0".into(),
        staged_exe_path: std::env::temp_dir().join("nonexistent-aether-staged.new.exe"),
        target_exe_path: std::env::temp_dir().join("nonexistent-aether-target.exe"),
    };
    assert!(apply_staged_update_and_spawn(&missing_staged).is_err());

    let root = manifest_dir();
    let updater_src =
        fs::read_to_string(root.join("src/core/updater.rs")).expect("read src/core/updater.rs");
    let updater_prod = updater_src
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&updater_src);
    assert!(
        updater_prod.contains("MoveFileExW")
            && updater_prod.contains("--updated-from=")
            && !updater_prod.to_ascii_lowercase().contains("cmd.exe"),
        "src/core/updater.rs must use pure Win32 MoveFileExW atomic swap with zero cmd.exe"
    );

    let shell_src = fs::read_to_string(root.join("src/ui/shell.rs")).expect("read src/ui/shell.rs");
    let shell_prod = shell_src.split("#[cfg(test)]").next().unwrap_or(&shell_src);
    assert!(
        shell_prod.contains("fn render_update_banner(")
            && shell_prod.contains("render_update_banner(app, t, cx)"),
        "src/ui/shell.rs must render the in-app auto-update banner"
    );

    let settings_src = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read src/ui/addons_settings.rs");
    let settings_prod = settings_src
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&settings_src);
    assert!(
        settings_prod.contains("Açılışta Otomatik Güncelleme Kontrolü")
            && settings_prod.contains("Hızlı Başlangıç Paketi"),
        "src/ui/addons_settings.rs must surface Auto-Update toggle and 1-Click Starter Pack"
    );
}

#[test]
fn v060_runtime_bootstrap_gunzip_pe_and_search_path_invariants() {
    use core::local_ai::gunzip_bytes_with_limit;
    use core::runtime_bootstrap::{
        is_allowed_runtime_url, verify_pe32_plus_x64, BootstrapProgress, RuntimeComponent,
        RuntimeHealthSnapshot, ALLOWED_RUNTIME_HOSTS, FFMPEG_GZ_SHA256, FFMPEG_GZ_URL,
        LIBMPV_ZIP_SHA256, LIBMPV_ZIP_URL, NODE_ZIP_SHA256, NODE_ZIP_URL, SERVER_JS_SHA256,
        SERVER_JS_URL,
    };

    // 1. Strict HTTPS allowlist & pinned 64-hex SHA-256 constants
    for url in [LIBMPV_ZIP_URL, SERVER_JS_URL, NODE_ZIP_URL, FFMPEG_GZ_URL] {
        assert!(
            is_allowed_runtime_url(url),
            "pinned official runtime URL must pass allowlist: {url}"
        );
    }
    assert!(is_allowed_runtime_url(
        "https://release-assets.githubusercontent.com/github-production-release-asset/test.zip"
    ));
    assert!(is_allowed_runtime_url(
        "https://objects.githubusercontent.com/github-production-release-asset/test.gz"
    ));
    for allowed_host in [
        "github.com",
        "release-assets.githubusercontent.com",
        "objects.githubusercontent.com",
        "nodejs.org",
        "dl.strem.io",
    ] {
        assert!(
            ALLOWED_RUNTIME_HOSTS.contains(&allowed_host),
            "ALLOWED_RUNTIME_HOSTS missing '{allowed_host}'"
        );
    }
    for rejected in [
        "http://github.com/mpv-player/mpv/releases/download/v0.42.0/libmpv.zip",
        "https://evil.example/libmpv.zip",
        "https://user:pass@github.com/mpv-player/mpv/libmpv.zip",
        "https://github.com/aether&calc.exe",
        "https://github.com/aether\nnewline",
        "file:///Windows/System32/calc.exe",
        "",
    ] {
        assert!(
            !is_allowed_runtime_url(rejected),
            "untrusted/unsafe runtime URL must be rejected: {rejected:?}"
        );
    }

    let pinned_hashes = [
        LIBMPV_ZIP_SHA256,
        SERVER_JS_SHA256,
        NODE_ZIP_SHA256,
        FFMPEG_GZ_SHA256,
    ];
    let mut unique_hashes = HashSet::new();
    for h in pinned_hashes {
        assert_eq!(h.len(), 64, "pinned SHA-256 must be 64 hex chars: {h}");
        assert!(
            h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
            "pinned SHA-256 must be lowercase hex: {h}"
        );
        assert!(unique_hashes.insert(h), "duplicate pinned SHA-256: {h}");
    }

    // 2. Pure-Rust RFC 1952 `gunzip_bytes_with_limit` (stored deflate + FNAME/FCOMMENT + integrity checks)
    let crc32_ieee = |data: &[u8]| -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
            }
        }
        !crc
    };
    let build_stored_gzip = |payload: &[u8], with_fname: bool| -> Vec<u8> {
        let mut gz = vec![
            0x1F,
            0x8B,
            0x08,
            if with_fname { 0x08 } else { 0x00 },
            0,
            0,
            0,
            0,
            0,
            0xFF,
        ];
        if with_fname {
            gz.extend_from_slice(b"ffmpeg.exe\0");
        }
        // Single final stored DEFLATE block (BFINAL=1, BTYPE=00)
        assert!(payload.len() <= u16::MAX as usize);
        let len = payload.len() as u16;
        let nlen = !len;
        gz.push(0x01);
        gz.extend_from_slice(&len.to_le_bytes());
        gz.extend_from_slice(&nlen.to_le_bytes());
        gz.extend_from_slice(payload);
        gz.extend_from_slice(&crc32_ieee(payload).to_le_bytes());
        gz.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        gz
    };

    let sample_payload = b"AetherPlayer v0.6.0 pure-Rust RFC 1952 gunzip verification payload!";
    let valid_gz = build_stored_gzip(sample_payload, true);
    let decompressed = gunzip_bytes_with_limit(&valid_gz, 64 * 1024)
        .expect("gunzip_bytes_with_limit must decompress valid RFC 1952 gzip");
    assert_eq!(decompressed, sample_payload);

    assert!(
        gunzip_bytes_with_limit(&valid_gz, sample_payload.len() - 1).is_err(),
        "gunzip_bytes_with_limit must enforce max_bytes limit"
    );
    let mut bad_crc = valid_gz.clone();
    let crc_pos = bad_crc.len() - 8;
    bad_crc[crc_pos] ^= 0xFF;
    assert!(
        gunzip_bytes_with_limit(&bad_crc, 64 * 1024).is_err(),
        "corrupted gzip CRC32 must be rejected"
    );
    let mut bad_isize = valid_gz.clone();
    let isize_pos = bad_isize.len() - 4;
    bad_isize[isize_pos] ^= 0x01;
    assert!(
        gunzip_bytes_with_limit(&bad_isize, 64 * 1024).is_err(),
        "mismatched gzip ISIZE must be rejected"
    );
    assert!(
        gunzip_bytes_with_limit(b"not a gzip stream", 64 * 1024).is_err(),
        "non-gzip magic must be rejected"
    );

    // 3. `verify_pe32_plus_x64` validates Windows x64 PE32+ DLL/EXE headers and rejects x86/corrupt
    let build_pe = |machine: u16, opt_magic: u16, subsystem: u16| -> Vec<u8> {
        let mut buf = vec![0u8; 0x200];
        buf[0..2].copy_from_slice(b"MZ");
        let e_lfanew: u32 = 0x80;
        buf[0x3C..0x40].copy_from_slice(&e_lfanew.to_le_bytes());
        let pe = e_lfanew as usize;
        buf[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let coff = pe + 4;
        buf[coff..coff + 2].copy_from_slice(&machine.to_le_bytes());
        buf[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = coff + 20;
        buf[opt..opt + 2].copy_from_slice(&opt_magic.to_le_bytes());
        buf[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        buf
    };
    assert!(verify_pe32_plus_x64(&build_pe(0x8664, 0x020B, 2)).is_ok());
    assert!(verify_pe32_plus_x64(&build_pe(0x8664, 0x020B, 3)).is_ok());
    assert!(
        verify_pe32_plus_x64(&build_pe(0x014C, 0x010B, 3)).is_err(),
        "32-bit x86 PE32 must be rejected"
    );
    assert!(
        verify_pe32_plus_x64(&build_pe(0x8664, 0x010B, 2)).is_err(),
        "mismatched optional magic must be rejected"
    );
    assert!(verify_pe32_plus_x64(b"MZ").is_err());

    // 4. RuntimeHealthSnapshot & BootstrapProgress contracts
    let empty_health = RuntimeHealthSnapshot::default();
    assert!(!empty_health.all_ready());
    assert_eq!(
        empty_health.missing_core_runtimes(),
        vec![
            RuntimeComponent::Libmpv,
            RuntimeComponent::StreamingServer,
            RuntimeComponent::Ffmpeg,
        ]
    );
    let ready_health = RuntimeHealthSnapshot {
        libmpv_ready: true,
        server_binary_ready: true,
        ffmpeg_ready: true,
        ..RuntimeHealthSnapshot::default()
    };
    assert!(ready_health.all_ready());
    assert!(ready_health.missing_core_runtimes().is_empty());
    assert!(!RuntimeComponent::Libmpv.label_tr().is_empty());

    let prog = BootstrapProgress::with_label("Video motoru indiriliyor...");
    assert_eq!(prog.label_text(), "Video motoru indiriliyor...");
    prog.percent.store(142, Ordering::Relaxed);
    assert_eq!(prog.percent_u8(), 100);

    // 5. Managed runtime search-path priorities & UI/App wiring invariants
    let root = manifest_dir();

    let mpv_src =
        fs::read_to_string(root.join("src/player/mpv_ffi.rs")).expect("read src/player/mpv_ffi.rs");
    let mpv_prod = mpv_src.split("#[cfg(test)]").next().unwrap_or(&mpv_src);
    assert!(
        mpv_prod.contains("7. Managed AetherPlayer runtime")
            && mpv_prod.contains(".join(\"runtime\")")
            && mpv_prod.contains("libmpv-2.dll"),
        "src/player/mpv_ffi.rs must append managed runtime as Priority 7"
    );

    let server_src =
        fs::read_to_string(root.join("src/player/server.rs")).expect("read src/player/server.rs");
    let server_prod = server_src
        .split("mod tests {")
        .next()
        .unwrap_or(&server_src);
    for token in [
        "Priority 5b",
        "6. Managed standalone runtime",
        "\"runtime\"",
        "\"server\"",
        "\"CASTING_DISABLED\"",
        "\"NO_HTTPS_SERVER\"",
    ] {
        assert!(
            server_prod.contains(token),
            "src/player/server.rs missing v0.6.0 standalone P2P server token '{token}'"
        );
    }

    let ai_sub_src = fs::read_to_string(root.join("src/core/ai_subtitles.rs"))
        .expect("read src/core/ai_subtitles.rs");
    let ai_sub_prod = ai_sub_src
        .split("mod tests {")
        .next()
        .unwrap_or(&ai_sub_src);
    assert!(
        ai_sub_prod.contains("6. `%APPDATA%\\aether-gpui\\runtime\\ffmpeg.exe`")
            && ai_sub_prod.contains("discover_ffmpeg_path_in(")
            && ai_sub_prod.contains("managed_runtime_dir"),
        "src/core/ai_subtitles.rs must append managed runtime ffmpeg.exe as Priority 6"
    );

    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    for token in [
        "pub enum FirstRunBootstrapState",
        "pub enum PendingPlaybackAction",
        "pub fn bootstrap_single_runtime(",
        "Otomatik İndir ve Kur (~54 MB)",
        "RuntimeComponent::Libmpv",
    ] {
        assert!(
            app_prod.contains(token),
            "src/app.rs missing v0.6.0 bootstrap token '{token}'"
        );
    }

    let cinema_src = fs::read_to_string(root.join("src/ui/cinema_player.rs"))
        .expect("read src/ui/cinema_player.rs");
    let cinema_prod = cinema_src
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&cinema_src);
    assert!(
        cinema_prod.contains("fn render_bootstrap_progress_card(")
            && cinema_prod.contains("render_bootstrap_progress_card(state, t, cx)"),
        "src/ui/cinema_player.rs must render the in-player bootstrap progress card"
    );
}

#[test]
fn v060_win_integration_stremio_protocol_ipc_and_shortcuts_invariants() {
    use core::win_integration::{
        parse_install_addon_arg, parse_stremio_deep_link, DeepLinkTarget, IPC_MAGIC_ACTIVATE,
        IPC_MAGIC_DEEP_LINK, MAX_DEEP_LINK_LEN,
    };

    // 1. `parse_stremio_deep_link` addon manifest & detail parsing + strict security rejection
    assert_eq!(
        parse_stremio_deep_link("stremio://v3-cinemeta.strem.io/manifest.json"),
        Some(DeepLinkTarget::AddonManifest(
            "https://v3-cinemeta.strem.io/manifest.json".to_string()
        ))
    );
    assert_eq!(
        parse_stremio_deep_link("stremio://https://torrentio.strem.fun/lite/manifest.json"),
        Some(DeepLinkTarget::AddonManifest(
            "https://torrentio.strem.fun/lite/manifest.json".to_string()
        ))
    );
    assert_eq!(
        parse_stremio_deep_link("https://comet.elfhosted.com/manifest.json"),
        Some(DeepLinkTarget::AddonManifest(
            "https://comet.elfhosted.com/manifest.json".to_string()
        ))
    );
    assert_eq!(
        parse_stremio_deep_link("stremio:///detail/movie/tt15239678"),
        Some(DeepLinkTarget::Detail {
            media_type: "movie".to_string(),
            id: "tt15239678".to_string(),
        })
    );
    assert_eq!(
        parse_stremio_deep_link("stremio://detail/SERIES/tt12637874?ref=web"),
        Some(DeepLinkTarget::Detail {
            media_type: "series".to_string(),
            id: "tt12637874".to_string(),
        })
    );

    let oversized = format!(
        "stremio://example.com/{}/manifest.json",
        "a".repeat(MAX_DEEP_LINK_LEN)
    );
    for bad in [
        "",
        "stremio://example.com/not-a-manifest",
        "stremio://example.com/manifest.json\ncalc.exe",
        "stremio://example.com/manifest.json extra",
        "javascript:alert(1)",
        "file:///C:/Windows/win.ini",
        oversized.as_str(),
    ] {
        assert!(
            parse_stremio_deep_link(bad).is_none(),
            "invalid/unsafe deep link must be rejected: {bad:?}"
        );
    }

    // 2. `parse_install_addon_arg` supports `--install-addon <url>`, `--install-addon=<url>`, and bare `stremio://`
    assert_eq!(
        parse_install_addon_arg([
            "aether-gpui.exe",
            "--install-addon",
            "stremio://torrentio.strem.fun/manifest.json",
        ]),
        Some("stremio://torrentio.strem.fun/manifest.json".to_string())
    );
    assert_eq!(
        parse_install_addon_arg([
            "aether-gpui.exe",
            "--install-addon=https://comet.elfhosted.com/manifest.json",
        ]),
        Some("https://comet.elfhosted.com/manifest.json".to_string())
    );
    assert_eq!(
        parse_install_addon_arg([
            "aether-gpui.exe",
            "stremio:///detail/movie/tt15239678",
        ]),
        Some("stremio:///detail/movie/tt15239678".to_string())
    );
    assert_eq!(
        parse_install_addon_arg(["aether-gpui.exe", "--install-addon", "--windowed"]),
        None
    );
    assert_eq!(
        parse_install_addon_arg(["aether-gpui.exe", "--install-addon=bad\ncmd"]),
        None
    );

    assert_ne!(IPC_MAGIC_DEEP_LINK, IPC_MAGIC_ACTIVATE);

    // 3. `win_integration.rs`, `app.rs`, and `main.rs` Win32 IPC / COM / Safety invariants
    let root = manifest_dir();
    let win_src = fs::read_to_string(root.join("src/core/win_integration.rs"))
        .expect("read src/core/win_integration.rs");
    let win_prod = win_src.split("#[cfg(test)]").next().unwrap_or(&win_src);
    for token in [
        "AetherPlayerManaged",
        "is_safe_to_unregister_protocol",
        "HWND_MESSAGE",
        "WM_COPYDATA",
        "CreateMutexW",
        "SendMessageTimeoutW",
        "pub fn release_single_instance_mutex(",
        "CLSID_SHELL_LINK",
        "IID_ISHELL_LINK_W",
        "IID_IPERSIST_FILE",
        "IShellLinkWVtbl",
        "CoCreateInstance",
    ] {
        assert!(
            win_prod.contains(token),
            "src/core/win_integration.rs missing v0.6.0 Win32/COM token '{token}'"
        );
    }
    let win_prod_lower = win_prod.to_ascii_lowercase();
    for forbidden in ["powershell", "wscript", "cmd.exe", "cmd /c"] {
        assert!(
            !win_prod_lower.contains(forbidden),
            "src/core/win_integration.rs must use pure Win32/COM with zero '{forbidden}'"
        );
    }

    // Verify `release_single_instance_mutex()` is called BEFORE `apply_staged_update_and_spawn` in `app.rs`
    let app_src = fs::read_to_string(root.join("src/app.rs")).expect("read src/app.rs");
    let app_prod = app_src.split("#[cfg(test)]").next().unwrap_or(&app_src);
    let swap_occurrences: Vec<usize> = app_prod
        .match_indices("apply_staged_update_and_spawn(")
        .map(|(idx, _)| idx)
        .collect();
    assert!(
        !swap_occurrences.is_empty(),
        "src/app.rs must invoke apply_staged_update_and_spawn"
    );
    for idx in swap_occurrences {
        let window_start = idx.saturating_sub(260);
        let preceding = &app_prod[window_start..idx];
        assert!(
            preceding.contains("release_single_instance_mutex()"),
            "src/app.rs must call release_single_instance_mutex() immediately before apply_staged_update_and_spawn()"
        );
    }

    // Verify `main.rs` early single-instance bypass for `--smoke-test`, `--demo-showcase`, `--updated-from`
    let main_src = fs::read_to_string(root.join("src/main.rs")).expect("read src/main.rs");
    let main_prod = main_src.split("#[cfg(test)]").next().unwrap_or(&main_src);
    for token in [
        "pub fn should_bypass_single_instance",
        "\"--smoke-test\"",
        "\"--demo-showcase\"",
        "parse_updated_from_arg",
        "acquire_single_instance_or_forward",
    ] {
        assert!(
            main_prod.contains(token),
            "src/main.rs missing single-instance bypass token '{token}'"
        );
    }
    let acq_idx = main_prod
        .find("acquire_single_instance_or_forward(")
        .expect("acquire_single_instance_or_forward call in main()");
    let launch_idx = main_prod
        .find("app::launch(create_application())")
        .expect("app::launch call in main()");
    assert!(
        acq_idx < launch_idx,
        "Single-instance Mutex/IPC acquisition must run BEFORE GPUI/Tokio launch in src/main.rs"
    );
}

#[test]
fn v060_pre_staged_updates_eight_addon_defaults_and_release_ci_invariants() {
    use api::stremio::default_guest_addons;
    use core::config::AppConfig;
    use core::updater::{
        cleanup_old_update_artifacts_in_dir, detect_valid_staged_update_in_dir, parse_sha256sums,
        sha256_hex, StagedUpdateMeta,
    };

    // 1. `StagedUpdateMeta` sidecar + `detect_valid_staged_update_in_dir` + preservation cleanup
    let make_synthetic_pe = |subsystem: u16| -> Vec<u8> {
        let mut buf = vec![0u8; 0x200];
        buf[0..2].copy_from_slice(b"MZ");
        let e_lfanew: u32 = 0x80;
        buf[0x3C..0x40].copy_from_slice(&e_lfanew.to_le_bytes());
        let pe = e_lfanew as usize;
        buf[pe..pe + 4].copy_from_slice(b"PE\0\0");
        let coff = pe + 4;
        buf[coff..coff + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        buf[coff + 16..coff + 18].copy_from_slice(&0xF0u16.to_le_bytes());
        let opt = coff + 20;
        buf[opt..opt + 2].copy_from_slice(&0x020Bu16.to_le_bytes());
        buf[opt + 68..opt + 70].copy_from_slice(&subsystem.to_le_bytes());
        buf
    };

    let tmp_dir = std::env::temp_dir().join(format!(
        "aether-qa-v060-staged-{}",
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&tmp_dir).expect("create temp staged dir");
    let target_exe = tmp_dir.join("aether-gpui.exe");
    let staged_exe = tmp_dir.join("aether-gpui.new.exe");
    let meta_json = tmp_dir.join("aether-gpui.new.json");
    let old_exe = tmp_dir.join("aether-gpui.old.exe");

    let gui_pe = make_synthetic_pe(2);
    let gui_sha = sha256_hex(&gui_pe);
    fs::write(&target_exe, &gui_pe).unwrap();
    fs::write(&staged_exe, &gui_pe).unwrap();
    fs::write(&old_exe, b"old-binary").unwrap();
    let meta = StagedUpdateMeta {
        version: "0.7.0".to_string(),
        sha256: gui_sha.clone(),
        staged_from_version: "0.6.0".to_string(),
    };
    fs::write(&meta_json, serde_json::to_string_pretty(&meta).unwrap()).unwrap();

    let detected = detect_valid_staged_update_in_dir(&target_exe, "0.6.0")
        .expect("valid pre-staged 0.7.0 update must be detected from 0.6.0");
    assert_eq!(detected.version, "0.7.0");
    assert!(
        detect_valid_staged_update_in_dir(&target_exe, "0.7.0").is_none(),
        "same-version staged update must not trigger"
    );

    // Normal startup cleanup removes `.old.exe` while PRESERVING valid newer staged update
    cleanup_old_update_artifacts_in_dir(&target_exe, "0.6.0", false, 1, Duration::from_millis(1));
    assert!(!old_exe.exists(), "aether-gpui.old.exe must be deleted");
    assert!(
        staged_exe.is_file() && meta_json.is_file(),
        "valid pre-staged update must be preserved across restarts"
    );

    // Tampered SHA-256 or CUI PE must fail detection
    let cui_pe = make_synthetic_pe(3);
    let cui_meta = StagedUpdateMeta {
        version: "0.7.0".to_string(),
        sha256: sha256_hex(&cui_pe),
        staged_from_version: "0.6.0".to_string(),
    };
    fs::write(&staged_exe, &cui_pe).unwrap();
    fs::write(&meta_json, serde_json::to_string(&cui_meta).unwrap()).unwrap();
    assert!(
        detect_valid_staged_update_in_dir(&target_exe, "0.6.0").is_none(),
        "CUI (Subsystem=3) staged PE must be rejected"
    );

    // Forced post-update cleanup removes staged artifacts cleanly
    cleanup_old_update_artifacts_in_dir(&target_exe, "0.7.0", true, 1, Duration::from_millis(1));
    assert!(!staged_exe.exists() && !meta_json.exists());
    let _ = fs::remove_dir_all(&tmp_dir);

    // 2. `parse_sha256sums` UTF-8 BOM handling (line 1 & subsequent lines, CRLF + LF)
    let zip_h = "1".repeat(64);
    let exe_h = "2".repeat(64);
    let bom_sums = format!(
        "\u{FEFF}{zip_h}  AetherPlayer-v0.6.0-windows-x64.zip\r\n\u{FEFF}{exe_h}  aether-gpui.exe\r\n"
    );
    let parsed_sums = parse_sha256sums(&bom_sums);
    assert_eq!(parsed_sums.len(), 2);
    assert_eq!(
        parsed_sums
            .get("AetherPlayer-v0.6.0-windows-x64.zip")
            .map(String::as_str),
        Some(zip_h.as_str())
    );
    assert_eq!(
        parsed_sums.get("aether-gpui.exe").map(String::as_str),
        Some(exe_h.as_str())
    );

    // 3. 8-addon instant guest defaults with Cinemeta catalogs intact
    let guest_addons = default_guest_addons();
    assert_eq!(
        guest_addons.len(),
        8,
        "default_guest_addons() must ship all 8 zero-config starter pack addons"
    );
    let cinemeta = guest_addons
        .iter()
        .find(|a| a.id == "com.linvo.cinemeta")
        .expect("default_guest_addons() must contain Cinemeta");
    assert!(
        !cinemeta.catalogs.is_empty(),
        "Cinemeta in default_guest_addons() must keep its pre-seeded catalogs intact"
    );
    for addon in &guest_addons {
        assert!(addon.enabled, "guest addon '{}' must be enabled", addon.name);
        assert!(
            !addon.configuration_required,
            "guest addon '{}' must not require manual configuration",
            addon.name
        );
    }

    // 4. `AppConfig` v0.6.0 zero-touch defaults & legacy JSON backwards compatibility
    let cfg = AppConfig::default();
    assert!(cfg.auto_bootstrap_runtimes);
    assert!(cfg.auto_download_updates);
    assert!(!cfg.first_run_completed);
    let legacy_cfg: AppConfig =
        serde_json::from_str("{}").expect("legacy empty AppConfig JSON must deserialize");
    assert!(legacy_cfg.auto_bootstrap_runtimes);
    assert!(legacy_cfg.auto_download_updates);
    assert!(!legacy_cfg.first_run_completed);

    // 5. Shell `<1 sn` staged banner & Settings 4-row Motor Health + OS Integration UI invariants
    let root = manifest_dir();
    let shell_src = fs::read_to_string(root.join("src/ui/shell.rs")).expect("read src/ui/shell.rs");
    let shell_prod = shell_src.split("#[cfg(test)]").next().unwrap_or(&shell_src);
    assert!(
        shell_prod.contains("fn should_show_staged_update_banner(")
            && shell_prod.contains("Yeniden Başlat ve Güncelle (<1 sn)")
            && shell_prod.contains("apply_ready_staged_update("),
        "src/ui/shell.rs must render the <1 sn pre-staged update banner"
    );

    let settings_src = fs::read_to_string(root.join("src/ui/addons_settings.rs"))
        .expect("read src/ui/addons_settings.rs");
    let settings_prod = settings_src
        .split("#[cfg(test)]")
        .next()
        .unwrap_or(&settings_src);
    for token in [
        "Otomatik Kurulum & Motor Sağlığı",
        "stremio:// Bağlantılarını AetherPlayer ile Aç",
        "Masaüstü & Başlat Menüsü Kısayolu",
        "auto_download_updates",
        "auto_bootstrap_runtimes",
        "render_runtime_health_dashboard_card",
    ] {
        assert!(
            settings_prod.contains(token),
            "src/ui/addons_settings.rs missing v0.6.0 dashboard/OS-integration token '{token}'"
        );
    }

    // 6. Automated GitHub Actions CI & Release workflow invariants
    let ci_yml = fs::read_to_string(root.join(".github/workflows/ci.yml"))
        .expect("missing .github/workflows/ci.yml");
    let release_yml = fs::read_to_string(root.join(".github/workflows/release.yml"))
        .expect("missing .github/workflows/release.yml");

    for (name, yml) in [("ci.yml", &ci_yml), ("release.yml", &release_yml)] {
        assert!(
            yml.contains("RUSTFLAGS: -D warnings"),
            "{name} must deny compiler warnings"
        );
        assert!(
            yml.contains("v060_*"),
            "{name} must document and include v060_* offline invariants"
        );
        assert!(
            !yml.contains("'--skip', 'v060_"),
            "{name} must NEVER skip v060_* integration tests"
        );
    }

    for token in [
        "cargo build --release --locked",
        "subsystem -ne 2",
        "IMAGE_SUBSYSTEM_WINDOWS_GUI",
        "UTF8Encoding($false)",
        "0xEF",
        "0xBB",
        "0xBF",
        "SHA256SUMS.txt",
        "aether-gpui.exe",
        "README.md",
        "LICENSE",
        "CHANGELOG.md",
        "gh release",
    ] {
        assert!(
            release_yml.contains(token),
            ".github/workflows/release.yml missing required release guard token '{token}'"
        );
    }
}

fn read_prod_normalized(root: &Path, rel: &str) -> String {
    let raw = fs::read_to_string(root.join(rel))
        .unwrap_or_else(|e| panic!("Failed to read {rel}: {e}"))
        .replace("\r\n", "\n");
    if let Some((before, _)) = raw.split_once("\n#[cfg(test)]\nmod ") {
        before.to_string()
    } else if let Some((before, _)) = raw.split_once("\n#[cfg(test)]\npub mod ") {
        before.to_string()
    } else {
        raw.split("#[cfg(test)]").next().unwrap_or(&raw).to_string()
    }
}

#[test]
fn v070_offline_downloads_subs_and_sidebar_invariants() {
    use core::downloads::{
        DownloadItem, DownloadStatus, DownloadStore, DownloadSubtitleStatus,
        MAX_CONCURRENT_DOWNLOADS,
    };

    assert_eq!(MAX_CONCURRENT_DOWNLOADS, 2);

    // 1. Atomic DownloadStore roundtrip + reconcile + delete in an isolated temp directory
    let tmp_dir = std::env::temp_dir().join(format!(
        "aether-qa-v070-downloads-{}",
        uuid::Uuid::new_v4()
    ));
    let media_dir = tmp_dir.join("media");
    fs::create_dir_all(&media_dir).expect("create temp downloads media dir");
    let manifest_path = tmp_dir.join("downloads.json");
    let item_id = DownloadItem::canonical_id("tt15239678", None, None);
    let video_file = media_dir.join("tt15239678.mkv");
    fs::write(&video_file, vec![0xABu8; 2048]).expect("write synthetic offline video");
    let sub_tr_file = media_dir.join(format!("{item_id}.tr.vtt"));
    fs::write(&sub_tr_file, "WEBVTT\n\n00:00:01.000 --> 00:00:03.000\nMerhaba.\n")
        .expect("write synthetic offline TR subtitle");

    let now = chrono::Utc::now();
    let item = DownloadItem {
        id: item_id.clone(),
        imdb_id: "tt15239678".to_string(),
        media_type: "movie".to_string(),
        title: "Dune: Part Two".to_string(),
        storage_dir: media_dir.clone(),
        video_filename: "tt15239678.mkv".to_string(),
        sub_tr_filename: Some(format!("{item_id}.tr.vtt")),
        status: DownloadStatus::Completed,
        subtitle_status: DownloadSubtitleStatus::ReadyTr {
            source: "OpenSubtitles".to_string(),
        },
        downloaded_bytes: 2048,
        total_bytes: Some(2048),
        quality_label: "1080p".to_string(),
        release_name: "Dune.Part.Two.2024.1080p.WEB-DL".to_string(),
        created_at: now,
        completed_at: Some(now),
        ..DownloadItem::default()
    };

    let mut store = DownloadStore::default();
    store.upsert(item);
    store.save_to(&manifest_path).expect("atomic save_to downloads.json");
    assert!(manifest_path.is_file(), "downloads.json must be written atomically");

    let mut reloaded = DownloadStore::load_and_reconcile_from(&manifest_path);
    assert_eq!(reloaded.completed_count(), 1);
    let found = reloaded
        .find_completed("tt15239678", None, None)
        .expect("reloaded store must find completed offline item");
    assert!(found.subtitle_status.has_turkish());
    assert!(found.sub_tr_path().is_some_and(|p| p.is_file()));

    let removed = reloaded.delete_item_and_files(&item_id);
    assert!(removed.is_some());
    assert!(!video_file.exists(), "delete_item_and_files must remove video file");
    assert!(!sub_tr_file.exists(), "delete_item_and_files must remove sidecar subtitle");
    let _ = fs::remove_dir_all(&tmp_dir);

    // 2. Production source invariants across Downloads backend, Win32, Server, UI & App
    let root = manifest_dir();
    let downloads_core = read_prod_normalized(&root, "src/core/downloads.rs");
    for tok in [
        "pub struct DownloadStore",
        "pub const MAX_CONCURRENT_DOWNLOADS: usize = 2;",
        "write_file_atomic_win32",
        "rename_file_atomic_win32",
        "pub fn save_to(",
        "pub async fn execute_download_item(",
    ] {
        assert!(
            downloads_core.contains(tok),
            "src/core/downloads.rs missing required v0.7.0 token '{tok}'"
        );
    }

    let ranker_src = read_prod_normalized(&root, "src/core/stream_ranker.rs");
    for tok in [
        "pub fn select_offline_download_candidates(",
        "OFFLINE_DOWNLOAD_MAX_CANDIDATES",
    ] {
        assert!(
            ranker_src.contains(tok),
            "src/core/stream_ranker.rs missing required offline download token '{tok}'"
        );
    }

    let win_src = read_prod_normalized(&root, "src/core/win_integration.rs");
    for tok in ["disk_free_space_bytes", "pick_folder_dialog_async"] {
        assert!(
            win_src.contains(tok),
            "src/core/win_integration.rs missing required v0.7.0 token '{tok}'"
        );
    }

    let server_src = read_prod_normalized(&root, "src/player/server.rs");
    assert!(
        server_src.contains("remove_torrent_async"),
        "src/player/server.rs missing remove_torrent_async"
    );

    let downloads_ui = read_prod_normalized(&root, "src/ui/downloads.rs");
    for tok in ["pub fn render_downloads(", "Videolar / AetherPlayer"] {
        assert!(
            downloads_ui.contains(tok),
            "src/ui/downloads.rs missing required token '{tok}'"
        );
    }

    let shell_src = read_prod_normalized(&root, "src/ui/shell.rs");
    for tok in ["nav-downloads", "İndirilenler", "Route::Downloads"] {
        assert!(
            shell_src.contains(tok),
            "src/ui/shell.rs missing required Downloads sidebar token '{tok}'"
        );
    }

    let detail_src = read_prod_normalized(&root, "src/ui/detail.rs");
    assert!(
        detail_src.contains("detail-download-cta"),
        "src/ui/detail.rs missing detail-download-cta"
    );

    let palette_src = read_prod_normalized(&root, "src/ui/command_palette.rs");
    assert!(
        palette_src.contains("OpenDownloadsFolder"),
        "src/ui/command_palette.rs missing OpenDownloadsFolder command"
    );

    let app_src = read_prod_normalized(&root, "src/app.rs");
    for tok in [
        "play_offline_download",
        "now_playing_offline_id",
        "Route::Downloads",
    ] {
        assert!(
            app_src.contains(tok),
            "src/app.rs missing required Downloads token '{tok}'"
        );
    }
}

#[test]
fn v070_netflix_prime_features_bookmarks_hold2x_postplay_xray_invariants() {
    let root = manifest_dir();

    // 1. Remove from Continue Watching (`hidden_from_continue_at`) + inline Undo
    let lib_core = read_prod_normalized(&root, "src/core/library.rs");
    for tok in [
        "pub hidden_from_continue_at: Option<DateTime<Utc>>",
        "pub struct SceneBookmark",
        "pub bookmarks: Vec<SceneBookmark>",
    ] {
        assert!(
            lib_core.contains(tok),
            "src/core/library.rs missing v0.7.0 token '{tok}'"
        );
    }

    let app_src = read_prod_normalized(&root, "src/app.rs");
    for tok in [
        "remove_from_continue_watching_action",
        "undo_remove_from_continue_watching",
        "SceneBookmark",
        "hold_speed_active",
        "on_key_up",
        "fetch_imdb_more_like_this",
        "fetch_imdb_trivia",
        "XrayTab",
        "query_live_telemetry",
    ] {
        assert!(
            app_src.contains(tok),
            "src/app.rs missing required v0.7.0 Netflix/Prime feature token '{tok}'"
        );
    }

    let home_src = read_prod_normalized(&root, "src/ui/home.rs");
    assert!(
        home_src.contains("Devam Et'ten Kaldır")
            && home_src.contains("undo_remove_from_continue_watching"),
        "src/ui/home.rs must wire Continue Watching remove + inline undo"
    );

    let lib_ui = read_prod_normalized(&root, "src/ui/library.rs");
    assert!(
        lib_ui.contains("lib-cw-undo-remove-pill")
            && lib_ui.contains("undo_remove_from_continue_watching"),
        "src/ui/library.rs must wire Devam Et inline undo pill"
    );

    // 2. Cinema Player: Bookmarks (B / Shift+B), Hold-to-2x, Movie Post-Play, X-Ray Trivia & Ctrl+Shift+I HUD
    let player_ui = read_prod_normalized(&root, "src/ui/cinema_player.rs");
    for tok in [
        "SceneBookmark",
        "cinema-bookmarks-add-btn",
        "2× Hızlı İleri",
        "render_movie_post_play_card",
        "XrayTab",
        "render_telemetry_hud_overlay",
        "Ctrl+Shift+I",
    ] {
        assert!(
            player_ui.contains(tok),
            "src/ui/cinema_player.rs missing required v0.7.0 cinema feature token '{tok}'"
        );
    }

    let reviews_api = read_prod_normalized(&root, "src/api/reviews.rs");
    for tok in ["fetch_imdb_more_like_this", "fetch_imdb_trivia"] {
        assert!(
            reviews_api.contains(tok),
            "src/api/reviews.rs missing required v0.7.0 IMDb GraphQL token '{tok}'"
        );
    }

    let mpv_src = read_prod_normalized(&root, "src/player/mpv_ffi.rs");
    assert!(
        mpv_src.contains("pub fn query_live_telemetry("),
        "src/player/mpv_ffi.rs missing query_live_telemetry"
    );

    // 3. Search 1-click type tabs including People
    let search_ui = read_prod_normalized(&root, "src/ui/search.rs");
    for tok in [
        "SearchTypeFilter::People",
        "Tümü",
        "Filmler",
        "Diziler",
        "Kişiler",
    ] {
        assert!(
            search_ui.contains(tok),
            "src/ui/search.rs missing required 1-click tab token '{tok}'"
        );
    }

    // 4. Detail Hero maturity, awards & tech micro-badges
    let detail_ui = read_prod_normalized(&root, "src/ui/detail.rs");
    for tok in [
        "collect_hero_micro_badges",
        "format_awards_tr",
        "\"4K\"",
        "\"DV\"",
        "\"HDR\"",
        "\"Atmos\"",
    ] {
        assert!(
            detail_ui.contains(tok),
            "src/ui/detail.rs missing required maturity/awards/tech micro-badge token '{tok}'"
        );
    }
}

#[test]
fn v070_ram_image_pipeline_h2_pool_hdr_audio_and_bugfixes_invariants() {
    use core::ai_subtitles::normalize_openai_chat_completions_url;

    // 1. Offline functional check: OpenAI-compatible URL normalization
    assert_eq!(
        normalize_openai_chat_completions_url("http://127.0.0.1:1234"),
        "http://127.0.0.1:1234/v1/chat/completions"
    );
    assert_eq!(
        normalize_openai_chat_completions_url("https://api.openai.com/v1"),
        "https://api.openai.com/v1/chat/completions"
    );
    assert_eq!(
        normalize_openai_chat_completions_url("https://openrouter.ai/api/v1/chat/completions"),
        "https://openrouter.ai/api/v1/chat/completions"
    );

    let root = manifest_dir();

    // 2. Bounded dual-cap LRU image pipeline + URL canonicalization + virtualization
    let image_cache_src = read_prod_normalized(&root, "src/ui/image_cache.rs");
    for tok in [
        "pub struct BoundedLruImageCache",
        "DEFAULT_MAX_IMAGES: usize = 160",
        "DEFAULT_MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024",
        "pub fn decode_and_downscale_image(",
        "pub fn canonical_resource_cache_key(",
    ] {
        assert!(
            image_cache_src.contains(tok),
            "src/ui/image_cache.rs missing v0.7.0 RAM/decode token '{tok}'"
        );
    }

    let main_src = read_prod_normalized(&root, "src/main.rs");
    for tok in [
        "pub fn canonicalize_image_url(",
        "pub fn parse_image_url_and_hint(",
        "--updated-from",
        "acquire_post_update_single_instance_with",
        "UPDATED_FROM_MUTEX_RETRY_ATTEMPTS",
    ] {
        assert!(
            main_src.contains(tok),
            "src/main.rs missing required v0.7.0 canonicalization/single-instance token '{tok}'"
        );
    }

    let home_src = read_prod_normalized(&root, "src/ui/home.rs");
    for tok in [
        "#w=512",
        "render_virtualized_horizontal_scroll_rail",
        "compute_home_vertical_window",
    ] {
        assert!(
            home_src.contains(tok),
            "src/ui/home.rs missing required v0.7.0 virtualization/hint token '{tok}'"
        );
    }

    let detail_src = read_prod_normalized(&root, "src/ui/detail.rs");
    assert!(
        detail_src.contains("EPISODES_VIRTUAL_OVERSCAN_ROWS"),
        "src/ui/detail.rs missing EPISODES_VIRTUAL_OVERSCAN_ROWS"
    );

    // 3. Shared IMDb HTTP/2 client + Stremio HTTP/2 pooling
    let imdb_http_src = read_prod_normalized(&root, "src/api/imdb_http.rs");
    for tok in [
        "pub fn imdb_http2_client(",
        "pub fn imdb_http1_client(",
        "IMDB_GRAPHQL_PRIMARY_URL",
        "IMDB_GRAPHQL_FALLBACK_URL",
    ] {
        assert!(
            imdb_http_src.contains(tok),
            "src/api/imdb_http.rs missing required pooled client token '{tok}'"
        );
    }
    for api_file in [
        "src/api/discover.rs",
        "src/api/reviews.rs",
        "src/api/person.rs",
        "src/api/trailer.rs",
    ] {
        let src = read_prod_normalized(&root, api_file);
        assert!(
            src.contains("imdb_http::post_imdb_graphql"),
            "{api_file} must share crate::api::imdb_http::post_imdb_graphql"
        );
    }
    let stremio_src = read_prod_normalized(&root, "src/api/stremio.rs");
    for tok in [
        "shared_stremio_http2_client",
        "stream_addon_pooled_http2_client",
    ] {
        assert!(
            stremio_src.contains(tok),
            "src/api/stremio.rs missing required HTTP/2 pool token '{tok}'"
        );
    }

    // 4. All 3 bundled GLSL clarity shaders MUST hook OUTPUT (preserving HDR10/DV tone-mapping)
    for shader in [
        "assets/shaders/aether_cas_sharpen.glsl",
        "assets/shaders/aether_cinema_clarity.glsl",
        "assets/shaders/aether_anime_crisp.glsl",
    ] {
        let glsl = fs::read_to_string(root.join(shader))
            .unwrap_or_else(|e| panic!("Failed to read {shader}: {e}"))
            .replace("\r\n", "\n");
        assert!(
            glsl.contains("//!HOOK OUTPUT"),
            "{shader} must use //!HOOK OUTPUT to avoid corrupting HDR/Dolby Vision pipelines"
        );
    }

    // 5. HDR peak metering, 5.1->2.0 audio downmix fidelity & User-Agent reset in mpv_ffi.rs
    let mpv_src = read_prod_normalized(&root, "src/player/mpv_ffi.rs");
    for tok in [
        "(\"hdr-compute-peak\", \"yes\")",
        "(\"ad-lavc-downmix\", \"no\")",
        "(\"audio-normalize-downmix\", \"yes\")",
        "DEFAULT_MPV_USER_AGENT",
    ] {
        assert!(
            mpv_src.contains(tok),
            "src/player/mpv_ffi.rs missing required HDR/audio/UA token '{tok}'"
        );
    }
    assert!(
        !mpv_src.contains("set_property_flag(\"hdr-compute-peak\", false)")
            && !mpv_src.contains("(\"hdr-compute-peak\", \"no\")"),
        "src/player/mpv_ffi.rs must NEVER disable hdr-compute-peak"
    );

    // 6. DV hybrid/only ranking, OpenAI URL normalization & multi-speaker `\n- ` preservation
    let ranker_src = read_prod_normalized(&root, "src/core/stream_ranker.rs");
    for tok in ["is_dv_hybrid", "is_dv_only"] {
        assert!(
            ranker_src.contains(tok),
            "src/core/stream_ranker.rs missing required DV token '{tok}'"
        );
    }

    let ai_sub_src = read_prod_normalized(&root, "src/core/ai_subtitles.rs");
    for tok in [
        "pub fn normalize_openai_chat_completions_url(",
        "split_cue_speaker_turns",
        "ensure_speaker_dash_preserved",
        "reassemble_speaker_turns",
    ] {
        assert!(
            ai_sub_src.contains(tok),
            "src/core/ai_subtitles.rs missing required v0.7.0 bugfix token '{tok}'"
        );
    }

    let sub_src = read_prod_normalized(&root, "src/core/subtitles.rs");
    assert!(
        sub_src.contains("concat!(\"AetherPlayer/\", env!(\"CARGO_PKG_VERSION\"))"),
        "src/core/subtitles.rs must sync User-Agent to CARGO_PKG_VERSION"
    );
}
