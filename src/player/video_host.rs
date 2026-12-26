//! Native Win32 behind-GPUI D3D11 video host window (`VideoHost`).
//!
//! Creates an unowned, borderless, zero-taskbar, click-through `WS_POPUP` HWND
//! (`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT`) hosted on its own
//! lightweight Win32 message-pump thread, and attaches a zero-lag `SetWindowSubclass`
//! observer to GPUI's `"Zed::Window"` DirectComposition window so the video surface
//! stays locked directly behind GPUI (`SetWindowPos(video_hwnd, gpui_hwnd, ...)`)
//! across moves, resizes, minimize/restore, fullscreen, Alt+Tab, and teardown.
//!
//! Because GPUI 0.3.0 runs DirectComposition with premultiplied alpha
//! (`WindowBackgroundAppearance::Transparent`), GPUI's Apple TV+ HUD, seekbar,
//! popovers, and X-Ray composite with bit-exact DWM alpha directly ON TOP of
//! `libmpv`'s hardware `vo=gpu-next` / `gpu-api=d3d11` / `hwdec=d3d11va` surface
//! at 0 ms / 0 B/s GPUI CPU upload cost.

/// Client-relative physical-pixel viewport rectangle (when `w > 0 && h > 0`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewportRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Default Picture-in-Picture logical window width (16:9 @ 96 DPI).
pub const PIP_BASE_WIDTH_DIP: i32 = 520;
/// Default Picture-in-Picture logical window height (16:9 @ 96 DPI).
pub const PIP_BASE_HEIGHT_DIP: i32 = 292;
/// Default bottom-right work-area margin in logical pixels (@ 96 DPI).
pub const PIP_MARGIN_DIP: i32 = 20;

/// Win32 double-NUL-terminated filter string for native subtitle file open dialogs.
pub const SUBTITLE_OPEN_FILTER_RAW: &str =
    "Altyazı Dosyaları (*.srt;*.vtt;*.ass;*.ssa;*.sub;*.zip;*.gz)\0*.srt;*.vtt;*.ass;*.ssa;*.sub;*.zip;*.gz\0Tüm Dosyalar (*.*)\0*.*\0\0";

/// Win32 double-NUL-terminated filter string for native `.srt` save dialogs.
pub const SRT_SAVE_FILTER_RAW: &str =
    "SubRip Altyazı (*.srt)\0*.srt\0Tüm Dosyalar (*.*)\0*.*\0\0";

/// Encodes a Win32 double-NUL-terminated dialog filter into UTF-16, guaranteeing a
/// trailing `\0\0` sentinel.
pub fn encode_win32_filter_utf16(raw_filter: &str) -> Vec<u16> {
    let mut out: Vec<u16> = raw_filter.encode_utf16().collect();
    if !out.ends_with(&[0, 0]) {
        if out.ends_with(&[0]) {
            out.push(0);
        } else {
            out.push(0);
            out.push(0);
        }
    }
    out
}

/// Sanitizes a suggested `.srt` export filename for Win32 `GetSaveFileNameW`.
pub fn sanitize_srt_default_filename(raw: &str) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(120));
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        let forbidden = ch.is_control()
            || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*');
        if forbidden {
            if !prev_space && !cleaned.is_empty() {
                cleaned.push('_');
                prev_space = true;
            }
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
        if cleaned.chars().count() >= 120 {
            break;
        }
    }
    let trimmed = cleaned.trim_matches(|c| c == '.' || c == ' ' || c == '_');
    if trimmed.is_empty() {
        return "altyazi.srt".to_string();
    }
    if trimmed
        .get(trimmed.len().saturating_sub(4)..)
        .is_some_and(|ext| ext.eq_ignore_ascii_case(".srt"))
    {
        trimmed.to_string()
    } else {
        format!("{trimmed}.srt")
    }
}

/// Computes the DPI-scaled 16:9 Picture-in-Picture window rectangle anchored in the
/// bottom-right of a monitor work area (`rcWork`), respecting taskbar insets and a
/// DPI-scaled 20px margin while clamping safely on compact monitors.
pub fn compute_pip_rect_in_work_area(
    work_left: i32,
    work_top: i32,
    work_right: i32,
    work_bottom: i32,
    dpi: u32,
) -> ViewportRect {
    let effective_dpi = if dpi == 0 { 96 } else { dpi.clamp(72, 480) };
    let scale = f64::from(effective_dpi) / 96.0;

    let mut width = (f64::from(PIP_BASE_WIDTH_DIP) * scale).round() as i32;
    let mut height = (f64::from(PIP_BASE_HEIGHT_DIP) * scale).round() as i32;
    let margin = (f64::from(PIP_MARGIN_DIP) * scale).round() as i32;

    let work_w = (work_right - work_left).max(1);
    let work_h = (work_bottom - work_top).max(1);

    let max_w = (work_w - margin * 2).max(work_w.min(240)).max(1);
    let max_h = (work_h - margin * 2).max(work_h.min(135)).max(1);

    if width > max_w {
        width = max_w;
        height = (f64::from(width) * 9.0 / 16.0).round() as i32;
    }
    if height > max_h {
        height = max_h;
        width = (f64::from(height) * 16.0 / 9.0).round() as i32;
    }

    width = width.clamp(1, work_w);
    height = height.clamp(1, work_h);

    let x = (work_right - width - margin).max(work_left);
    let y = (work_bottom - height - margin).max(work_top);

    ViewportRect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(target_os = "windows")]
mod win32_impl {
    use super::{
        compute_pip_rect_in_work_area, encode_win32_filter_utf16, sanitize_srt_default_filename,
        ViewportRect, SRT_SAVE_FILTER_RAW, SUBTITLE_OPEN_FILTER_RAW,
    };
    use std::ffi::{c_void, OsString};
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::{mpsc, Arc, Once, OnceLock, Weak};
    use std::thread::{self, JoinHandle};

    use anyhow::{anyhow, bail, Result};
    use libloading::Library;
    use parking_lot::Mutex;

    type HWND = *mut c_void;
    type HINSTANCE = *mut c_void;
    type HBRUSH = *mut c_void;
    type HICON = *mut c_void;
    type HCURSOR = *mut c_void;
    type HMENU = *mut c_void;
    type HDC = *mut c_void;
    type HMONITOR = *mut c_void;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type BOOL = i32;
    type UINT = u32;
    type DWORD = u32;
    type WORD = u16;
    type ATOM = u16;
    type HRESULT = i32;

    const WS_POPUP: DWORD = 0x8000_0000;
    const WS_CLIPSIBLINGS: DWORD = 0x0400_0000;
    const WS_CLIPCHILDREN: DWORD = 0x0200_0000;
    const WS_CAPTION: DWORD = 0x00C0_0000;
    const WS_THICKFRAME: DWORD = 0x0004_0000;
    const WS_MINIMIZEBOX: DWORD = 0x0002_0000;
    const WS_MAXIMIZEBOX: DWORD = 0x0001_0000;

    const WS_EX_TOPMOST: DWORD = 0x0000_0008;
    const WS_EX_TRANSPARENT: DWORD = 0x0000_0020;
    const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;
    const WS_EX_NOACTIVATE: DWORD = 0x0800_0000;

    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;

    const HWND_TOPMOST: HWND = (-1isize) as HWND;
    const HWND_NOTOPMOST: HWND = (-2isize) as HWND;

    const SW_HIDE: i32 = 0;
    const SW_SHOWMAXIMIZED: UINT = 3;
    const SW_RESTORE: i32 = 9;

    const SWP_NOSIZE: UINT = 0x0001;
    const SWP_NOMOVE: UINT = 0x0002;
    const SWP_NOZORDER: UINT = 0x0004;
    const SWP_NOACTIVATE: UINT = 0x0010;
    const SWP_FRAMECHANGED: UINT = 0x0020;
    const SWP_SHOWWINDOW: UINT = 0x0040;
    const SWP_HIDEWINDOW: UINT = 0x0080;

    const WM_DESTROY: UINT = 0x0002;
    const WM_ACTIVATE: UINT = 0x0006;
    const WM_ERASEBKGND: UINT = 0x0014;
    const WM_SHOWWINDOW: UINT = 0x0018;
    const WM_MOUSEACTIVATE: UINT = 0x0021;
    const WM_WINDOWPOSCHANGED: UINT = 0x0047;
    const WM_SETICON: UINT = 0x0080;
    const WM_NCDESTROY: UINT = 0x0082;
    const WM_NCHITTEST: UINT = 0x0084;
    const WM_NCLBUTTONDOWN: UINT = 0x00A1;
    const WM_EXITSIZEMOVE: UINT = 0x0232;

    const HTCAPTION: WPARAM = 2;

    const ICON_SMALL: WPARAM = 0;
    const ICON_BIG: WPARAM = 1;
    const IMAGE_ICON: UINT = 1;
    const LR_DEFAULTSIZE: UINT = 0x0040;
    const LR_SHARED: UINT = 0x8000;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SM_CXICON: i32 = 11;
    const SM_CYICON: i32 = 12;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const APP_ICON_RESOURCE_ID: usize = 1;

    const MONITOR_DEFAULTTONEAREST: DWORD = 2;

    const WM_APP_SYNC: UINT = 0x8000 + 1;
    const WM_APP_DESTROY: UINT = 0x8000 + 2;
    const WM_APP_DEMOTE_NOTOPMOST: UINT = 0x8000 + 3;

    const MA_NOACTIVATE: LRESULT = 3;
    const HTTRANSPARENT: LRESULT = -1;

    const BLACK_BRUSH: i32 = 4;

    const DWMWA_EXCLUDED_FROM_PEEK: DWORD = 12;
    const DWMWA_WINDOW_CORNER_PREFERENCE: DWORD = 33;
    const DWMWA_BORDER_COLOR: DWORD = 34;
    const DWMWCP_DEFAULT: DWORD = 0;
    const DWMWCP_DONOTROUND: DWORD = 1;
    const DWMWCP_ROUND: DWORD = 2;
    const DWMWA_COLOR_NONE: DWORD = 0xFFFF_FFFE;

    const COINIT_APARTMENTTHREADED: DWORD = 0x2;
    const COINIT_DISABLE_OLE1DDE: DWORD = 0x4;
    const S_OK: HRESULT = 0;
    const S_FALSE: HRESULT = 1;

    const OFN_OVERWRITEPROMPT: DWORD = 0x0000_0002;
    const OFN_HIDEREADONLY: DWORD = 0x0000_0004;
    const OFN_NOCHANGEDIR: DWORD = 0x0000_0008;
    const OFN_PATHMUSTEXIST: DWORD = 0x0000_0800;
    const OFN_FILEMUSTEXIST: DWORD = 0x0000_1000;
    const OFN_EXPLORER: DWORD = 0x0008_0000;

    const SUBCLASS_UID: usize = 0xAE74_E001;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    #[allow(dead_code)]
    pub(super) struct WINDOWPLACEMENT {
        length: UINT,
        flags: UINT,
        show_cmd: UINT,
        pt_min_position: POINT,
        pt_max_position: POINT,
        rc_normal_position: RECT,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    #[allow(dead_code)]
    pub(super) struct MONITORINFO {
        cb_size: DWORD,
        rc_monitor: RECT,
        rc_work: RECT,
        dw_flags: DWORD,
    }

    #[repr(C)]
    #[allow(dead_code)]
    pub(super) struct OPENFILENAMEW {
        l_struct_size: DWORD,
        hwnd_owner: HWND,
        h_instance: HINSTANCE,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_cust_filter: DWORD,
        n_filter_index: DWORD,
        lpstr_file: *mut u16,
        n_max_file: DWORD,
        lpstr_file_title: *mut u16,
        n_max_file_title: DWORD,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: DWORD,
        n_file_offset: WORD,
        n_file_extension: WORD,
        lpstr_def_ext: *const u16,
        l_cust_data: LPARAM,
        lpfn_hook: *const c_void,
        lp_template_name: *const u16,
        pv_reserved: *mut c_void,
        dw_reserved: DWORD,
        flags_ex: DWORD,
    }

    #[repr(C)]
    struct MSG {
        hwnd: HWND,
        message: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
        time: DWORD,
        pt: POINT,
    }

    #[repr(C)]
    struct WNDCLASSEXW {
        cb_size: UINT,
        style: UINT,
        lpfn_wnd_proc: Option<unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM) -> LRESULT>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: HINSTANCE,
        h_icon: HICON,
        h_cursor: HCURSOR,
        hbr_background: HBRUSH,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
        h_icon_sm: HICON,
    }

    type SubclassProc =
        unsafe extern "system" fn(HWND, UINT, WPARAM, LPARAM, usize, usize) -> LRESULT;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
        fn GetCurrentThreadId() -> DWORD;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn GetStockObject(i: i32) -> HBRUSH;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassExW(lpwcx: *const WNDCLASSEXW) -> ATOM;
        fn CreateWindowExW(
            dw_ex_style: DWORD,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: DWORD,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            hwnd_parent: HWND,
            h_menu: HMENU,
            h_instance: HINSTANCE,
            lp_param: *mut c_void,
        ) -> HWND;
        fn DefWindowProcW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
        fn DestroyWindow(hwnd: HWND) -> BOOL;
        fn ShowWindow(hwnd: HWND, n_cmd_show: i32) -> BOOL;
        fn SetWindowPos(
            hwnd: HWND,
            hwnd_insert_after: HWND,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: UINT,
        ) -> BOOL;
        fn GetClientRect(hwnd: HWND, lp_rect: *mut RECT) -> BOOL;
        fn ClientToScreen(hwnd: HWND, lp_point: *mut POINT) -> BOOL;
        fn IsWindow(hwnd: HWND) -> BOOL;
        fn IsWindowVisible(hwnd: HWND) -> BOOL;
        fn IsIconic(hwnd: HWND) -> BOOL;
        fn GetWindowLongW(hwnd: HWND, n_index: i32) -> i32;
        fn SetWindowLongW(hwnd: HWND, n_index: i32, dw_new_long: i32) -> i32;
        fn GetWindowPlacement(hwnd: HWND, lpwndpl: *mut WINDOWPLACEMENT) -> BOOL;
        fn SetWindowPlacement(hwnd: HWND, lpwndpl: *const WINDOWPLACEMENT) -> BOOL;
        fn MonitorFromWindow(hwnd: HWND, dw_flags: DWORD) -> HMONITOR;
        fn GetMonitorInfoW(h_monitor: HMONITOR, lpmi: *mut MONITORINFO) -> BOOL;
        fn ReleaseCapture() -> BOOL;
        fn GetSystemMetrics(n_index: i32) -> i32;
        fn LoadImageW(
            h_inst: HINSTANCE,
            name: *const u16,
            r#type: UINT,
            cx: i32,
            cy: i32,
            fu_load: UINT,
        ) -> *mut c_void;
        fn SendMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> LRESULT;
        fn FillRect(hdc: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
        fn PostMessageW(hwnd: HWND, msg: UINT, wparam: WPARAM, lparam: LPARAM) -> BOOL;
        fn PostQuitMessage(n_exit_code: i32);
        fn GetMessageW(
            lp_msg: *mut MSG,
            hwnd: HWND,
            w_msg_filter_min: UINT,
            w_msg_filter_max: UINT,
        ) -> BOOL;
        fn TranslateMessage(lp_msg: *const MSG) -> BOOL;
        fn DispatchMessageW(lp_msg: *const MSG) -> LRESULT;
        fn EnumThreadWindows(
            dw_thread_id: DWORD,
            lpfn: unsafe extern "system" fn(HWND, LPARAM) -> BOOL,
            lparam: LPARAM,
        ) -> BOOL;
        fn GetClassNameW(hwnd: HWND, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowThreadProcessId(hwnd: HWND, lpdw_process_id: *mut DWORD) -> DWORD;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_coinit: DWORD) -> HRESULT;
        fn CoUninitialize();
    }

    #[link(name = "comdlg32")]
    extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OPENFILENAMEW) -> BOOL;
        fn GetSaveFileNameW(lpofn: *mut OPENFILENAMEW) -> BOOL;
    }

    type DwmSetWindowAttributeFn = unsafe extern "system" fn(
        hwnd: HWND,
        dw_attribute: DWORD,
        pv_attribute: *const c_void,
        cb_attribute: DWORD,
    ) -> HRESULT;

    type SetWindowSubclassFn = unsafe extern "system" fn(
        hwnd: HWND,
        pfn_subclass: SubclassProc,
        u_id_subclass: usize,
        dw_ref_data: usize,
    ) -> BOOL;

    type RemoveWindowSubclassFn = unsafe extern "system" fn(
        hwnd: HWND,
        pfn_subclass: SubclassProc,
        u_id_subclass: usize,
    ) -> BOOL;

    type DefSubclassProcFn = unsafe extern "system" fn(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT;

    struct DwmApi {
        _lib: Library,
        set_window_attribute: DwmSetWindowAttributeFn,
    }
    unsafe impl Send for DwmApi {}
    unsafe impl Sync for DwmApi {}

    struct ComctlApi {
        _lib: Library,
        set_window_subclass: SetWindowSubclassFn,
        remove_window_subclass: RemoveWindowSubclassFn,
        def_subclass_proc: DefSubclassProcFn,
    }
    unsafe impl Send for ComctlApi {}
    unsafe impl Sync for ComctlApi {}

    fn dwm_api() -> Option<&'static DwmApi> {
        static DWM: OnceLock<Option<DwmApi>> = OnceLock::new();
        DWM.get_or_init(|| unsafe {
            let lib = Library::new("dwmapi.dll").ok()?;
            let sym: libloading::Symbol<'_, DwmSetWindowAttributeFn> =
                lib.get(b"DwmSetWindowAttribute\0").ok()?;
            let set_window_attribute = *sym;
            Some(DwmApi {
                _lib: lib,
                set_window_attribute,
            })
        })
        .as_ref()
    }

    fn comctl_api() -> Option<&'static ComctlApi> {
        static COMCTL: OnceLock<Option<ComctlApi>> = OnceLock::new();
        COMCTL
            .get_or_init(|| unsafe {
                let lib = Library::new("comctl32.dll").ok()?;
                let s1: libloading::Symbol<'_, SetWindowSubclassFn> =
                    lib.get(b"SetWindowSubclass\0").ok()?;
                let s2: libloading::Symbol<'_, RemoveWindowSubclassFn> =
                    lib.get(b"RemoveWindowSubclass\0").ok()?;
                let s3: libloading::Symbol<'_, DefSubclassProcFn> =
                    lib.get(b"DefSubclassProc\0").ok()?;
                let set_window_subclass = *s1;
                let remove_window_subclass = *s2;
                let def_subclass_proc = *s3;
                Some(ComctlApi {
                    _lib: lib,
                    set_window_subclass,
                    remove_window_subclass,
                    def_subclass_proc,
                })
            })
            .as_ref()
    }

    unsafe fn dwm_set_window_attribute(
        hwnd: HWND,
        dw_attribute: DWORD,
        pv_attribute: *const c_void,
        cb_attribute: DWORD,
    ) -> HRESULT {
        if let Some(api) = dwm_api() {
            (api.set_window_attribute)(hwnd, dw_attribute, pv_attribute, cb_attribute)
        } else {
            -1
        }
    }

    unsafe fn set_window_subclass(
        hwnd: HWND,
        pfn_subclass: SubclassProc,
        u_id_subclass: usize,
        dw_ref_data: usize,
    ) -> BOOL {
        if let Some(api) = comctl_api() {
            (api.set_window_subclass)(hwnd, pfn_subclass, u_id_subclass, dw_ref_data)
        } else {
            0
        }
    }

    unsafe fn remove_window_subclass(
        hwnd: HWND,
        pfn_subclass: SubclassProc,
        u_id_subclass: usize,
    ) -> BOOL {
        if let Some(api) = comctl_api() {
            (api.remove_window_subclass)(hwnd, pfn_subclass, u_id_subclass)
        } else {
            0
        }
    }

    unsafe fn def_subclass_proc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(api) = comctl_api() {
            (api.def_subclass_proc)(hwnd, msg, wparam, lparam)
        } else {
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }

    type GetDpiForWindowFn = unsafe extern "system" fn(hwnd: HWND) -> UINT;
    type GetSystemMetricsForDpiFn = unsafe extern "system" fn(n_index: i32, dpi: UINT) -> i32;

    struct User32DpiApi {
        _lib: Library,
        get_dpi_for_window: GetDpiForWindowFn,
        get_system_metrics_for_dpi: GetSystemMetricsForDpiFn,
    }
    unsafe impl Send for User32DpiApi {}
    unsafe impl Sync for User32DpiApi {}

    fn user32_dpi_api() -> Option<&'static User32DpiApi> {
        static USER32_DPI: OnceLock<Option<User32DpiApi>> = OnceLock::new();
        USER32_DPI
            .get_or_init(|| unsafe {
                let lib = Library::new("user32.dll").ok()?;
                let s1: libloading::Symbol<'_, GetDpiForWindowFn> =
                    lib.get(b"GetDpiForWindow\0").ok()?;
                let s2: libloading::Symbol<'_, GetSystemMetricsForDpiFn> =
                    lib.get(b"GetSystemMetricsForDpi\0").ok()?;
                let get_dpi_for_window = *s1;
                let get_system_metrics_for_dpi = *s2;
                Some(User32DpiApi {
                    _lib: lib,
                    get_dpi_for_window,
                    get_system_metrics_for_dpi,
                })
            })
            .as_ref()
    }

    /// Returns a DPI-accurate system metric for `hwnd` (PerMonitorV2 aware on Windows 10 1607+),
    /// falling back cleanly to `GetSystemMetrics` on older systems.
    unsafe fn system_metric_for_hwnd(hwnd: HWND, n_index: i32) -> i32 {
        if let Some(api) = user32_dpi_api() {
            let dpi = (api.get_dpi_for_window)(hwnd);
            if dpi > 0 {
                let v = (api.get_system_metrics_for_dpi)(n_index, dpi);
                if v > 0 {
                    return v;
                }
            }
        }
        GetSystemMetrics(n_index)
    }

    unsafe fn dpi_for_hwnd(hwnd: HWND) -> u32 {
        if let Some(api) = user32_dpi_api() {
            let dpi = (api.get_dpi_for_window)(hwnd);
            if dpi > 0 {
                return dpi;
            }
        }
        96
    }

    /// Snapshot of a window's placement, Win32 style, and always-on-top state before entering
    /// Windows Picture-in-Picture (Mini-Player) mode.
    #[derive(Debug, Clone)]
    pub struct PipRestoreState {
        placement: WINDOWPLACEMENT,
        pub saved_style: u32,
        pub was_always_on_top: bool,
        pub was_maximized: bool,
    }

    /// Enters frameless rounded always-on-top Picture-in-Picture (Mini-Player) mode on
    /// `gpui_hwnd` (520×292 DPI-scaled 16:9 in the bottom-right of `GetMonitorInfoW().rcWork`).
    ///
    /// Snapshots `WINDOWPLACEMENT` + `GWL_STYLE` (restoring from maximized first if needed),
    /// strips `WS_CAPTION | WS_MAXIMIZEBOX | WS_MINIMIZEBOX` while preserving `WS_THICKFRAME`
    /// for corner resizing, enables `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`, and
    /// promotes both `gpui_hwnd` and any attached behind-HUD `AetherVideoHost` to topmost.
    pub fn enter_pip_mode(gpui_hwnd: isize, prior_always_on_top: bool) -> Option<PipRestoreState> {
        if gpui_hwnd == 0 {
            return None;
        }
        let hwnd = gpui_hwnd as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return None;
            }

            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as UINT,
                ..Default::default()
            };
            if GetWindowPlacement(hwnd, &mut placement) == 0 {
                return None;
            }

            let saved_style = GetWindowLongW(hwnd, GWL_STYLE) as DWORD;
            let was_maximized = placement.show_cmd == SW_SHOWMAXIMIZED;

            if was_maximized {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }

            let pip_style =
                (saved_style & !(WS_CAPTION | WS_MAXIMIZEBOX | WS_MINIMIZEBOX)) | WS_THICKFRAME;
            let _ = SetWindowLongW(hwnd, GWL_STYLE, pip_style as i32);

            let round_pref: DWORD = DWMWCP_ROUND;
            let _ = dwm_set_window_attribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &round_pref as *const DWORD as *const c_void,
                size_of::<DWORD>() as DWORD,
            );

            let dpi = dpi_for_hwnd(hwnd);
            let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MONITORINFO {
                cb_size: size_of::<MONITORINFO>() as DWORD,
                ..Default::default()
            };
            let rect = if !hmon.is_null() && GetMonitorInfoW(hmon, &mut mi) != 0 {
                compute_pip_rect_in_work_area(
                    mi.rc_work.left,
                    mi.rc_work.top,
                    mi.rc_work.right,
                    mi.rc_work.bottom,
                    dpi,
                )
            } else {
                let sw = GetSystemMetrics(SM_CXSCREEN).max(640);
                let sh = GetSystemMetrics(SM_CYSCREEN).max(360);
                compute_pip_rect_in_work_area(0, 0, sw, sh, dpi)
            };

            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );

            let _ = set_window_always_on_top(gpui_hwnd, true);

            Some(PipRestoreState {
                placement,
                saved_style,
                was_always_on_top: prior_always_on_top,
                was_maximized,
            })
        }
    }

    /// Exits Picture-in-Picture mode and restores the exact saved `GWL_STYLE`,
    /// `WINDOWPLACEMENT`, frame chrome (`SWP_FRAMECHANGED`), and prior `always_on_top` state.
    pub fn exit_pip_mode(gpui_hwnd: isize, restore: &PipRestoreState) {
        if gpui_hwnd == 0 {
            return;
        }
        let hwnd = gpui_hwnd as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return;
            }

            let _ = SetWindowLongW(hwnd, GWL_STYLE, restore.saved_style as i32);

            let default_pref: DWORD = DWMWCP_DEFAULT;
            let _ = dwm_set_window_attribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &default_pref as *const DWORD as *const c_void,
                size_of::<DWORD>() as DWORD,
            );

            let mut pl = restore.placement;
            pl.length = size_of::<WINDOWPLACEMENT>() as UINT;
            if restore.was_maximized {
                pl.show_cmd = SW_SHOWMAXIMIZED;
            }
            let _ = SetWindowPlacement(hwnd, &pl);

            let _ = SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );

            let _ = set_window_always_on_top(gpui_hwnd, restore.was_always_on_top);
        }
    }

    /// Begins a native Win32 caption drag loop (`ReleaseCapture` + `WM_NCLBUTTONDOWN`/`HTCAPTION`)
    /// so dragging anywhere on the PiP Mini-Player moves it smoothly at 120Hz.
    pub fn begin_pip_window_drag(gpui_hwnd: isize) {
        if gpui_hwnd == 0 {
            return;
        }
        let hwnd = gpui_hwnd as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return;
            }
            let _ = ReleaseCapture();
            let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION, 0);
        }
    }

    static FILE_DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

    struct FileDialogLockGuard;

    impl FileDialogLockGuard {
        fn try_acquire() -> Option<Self> {
            FILE_DIALOG_OPEN
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .ok()
                .map(|_| Self)
        }
    }

    impl Drop for FileDialogLockGuard {
        fn drop(&mut self) {
            FILE_DIALOG_OPEN.store(false, Ordering::Release);
        }
    }

    struct ComStaGuard {
        should_uninit: bool,
    }

    impl ComStaGuard {
        fn enter() -> Self {
            let hr = unsafe {
                CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
            };
            Self {
                should_uninit: hr == S_OK || hr == S_FALSE,
            }
        }
    }

    impl Drop for ComStaGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    /// Returns `true` while a native Win32 Open/Save file dialog is currently open.
    pub fn is_file_dialog_open() -> bool {
        FILE_DIALOG_OPEN.load(Ordering::Acquire)
    }

    fn extract_path_from_wide_buf(buf: &[u16]) -> Option<PathBuf> {
        let nul_pos = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if nul_pos == 0 {
            return None;
        }
        let os = OsString::from_wide(&buf[..nul_pos]);
        if os.is_empty() {
            None
        } else {
            Some(PathBuf::from(os))
        }
    }

    fn run_open_subtitle_file_dialog_sta(owner_hwnd: isize) -> Option<PathBuf> {
        let _com = ComStaGuard::enter();
        let filter = encode_win32_filter_utf16(SUBTITLE_OPEN_FILTER_RAW);
        let title = wide_null("Altyazı Dosyası Seç");
        let mut file_buf = vec![0u16; 4096];

        let hwnd_owner = unsafe {
            let h = owner_hwnd as HWND;
            if owner_hwnd != 0 && IsWindow(h) != 0 {
                h
            } else {
                null_mut()
            }
        };

        let mut ofn = OPENFILENAMEW {
            l_struct_size: size_of::<OPENFILENAMEW>() as DWORD,
            hwnd_owner,
            h_instance: null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as DWORD,
            lpstr_file_title: null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_EXPLORER
                | OFN_FILEMUSTEXIST
                | OFN_PATHMUSTEXIST
                | OFN_NOCHANGEDIR
                | OFN_HIDEREADONLY,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: null(),
            l_cust_data: 0,
            lpfn_hook: null(),
            lp_template_name: null(),
            pv_reserved: null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe { GetOpenFileNameW(&mut ofn) };
        if ok != 0 {
            extract_path_from_wide_buf(&file_buf)
        } else {
            None
        }
    }

    fn run_save_srt_file_dialog_sta(owner_hwnd: isize, default_filename: &str) -> Option<PathBuf> {
        let _com = ComStaGuard::enter();
        let filter = encode_win32_filter_utf16(SRT_SAVE_FILTER_RAW);
        let title = wide_null("Altyazıyı Kaydet (.srt)");
        let def_ext = wide_null("srt");
        let sanitized = sanitize_srt_default_filename(default_filename);
        let mut file_buf = vec![0u16; 4096];
        let name_wide: Vec<u16> = sanitized.encode_utf16().collect();
        let copy_len = name_wide.len().min(file_buf.len().saturating_sub(1));
        file_buf[..copy_len].copy_from_slice(&name_wide[..copy_len]);

        let hwnd_owner = unsafe {
            let h = owner_hwnd as HWND;
            if owner_hwnd != 0 && IsWindow(h) != 0 {
                h
            } else {
                null_mut()
            }
        };

        let mut ofn = OPENFILENAMEW {
            l_struct_size: size_of::<OPENFILENAMEW>() as DWORD,
            hwnd_owner,
            h_instance: null_mut(),
            lpstr_filter: filter.as_ptr(),
            lpstr_custom_filter: null_mut(),
            n_max_cust_filter: 0,
            n_filter_index: 1,
            lpstr_file: file_buf.as_mut_ptr(),
            n_max_file: file_buf.len() as DWORD,
            lpstr_file_title: null_mut(),
            n_max_file_title: 0,
            lpstr_initial_dir: null(),
            lpstr_title: title.as_ptr(),
            flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
            n_file_offset: 0,
            n_file_extension: 0,
            lpstr_def_ext: def_ext.as_ptr(),
            l_cust_data: 0,
            lpfn_hook: null(),
            lp_template_name: null(),
            pv_reserved: null_mut(),
            dw_reserved: 0,
            flags_ex: 0,
        };

        let ok = unsafe { GetSaveFileNameW(&mut ofn) };
        if ok != 0 {
            extract_path_from_wide_buf(&file_buf)
        } else {
            None
        }
    }

    /// Opens a native zero-CMD Win32 subtitle file picker on a dedicated STA thread,
    /// returning `None` immediately if another file dialog is already active.
    pub fn open_subtitle_file_dialog_async(
        owner_hwnd: isize,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
        let guard = FileDialogLockGuard::try_acquire()?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawn_res = thread::Builder::new()
            .name("aether-file-dialog".to_string())
            .spawn(move || {
                let _lock = guard;
                let picked = run_open_subtitle_file_dialog_sta(owner_hwnd);
                let _ = tx.send(picked);
            });
        match spawn_res {
            Ok(_) => Some(rx),
            Err(err) => {
                log::warn!("failed to spawn aether-file-dialog thread: {err}");
                None
            }
        }
    }

    /// Synchronously opens the native zero-CMD Win32 subtitle file picker on a dedicated
    /// STA thread (guarded by the process-wide re-entrancy lock).
    pub fn open_subtitle_file_dialog(owner_hwnd: isize) -> Option<PathBuf> {
        let guard = FileDialogLockGuard::try_acquire()?;
        let handle = thread::Builder::new()
            .name("aether-file-dialog".to_string())
            .spawn(move || {
                let _lock = guard;
                run_open_subtitle_file_dialog_sta(owner_hwnd)
            })
            .ok()?;
        handle.join().ok().flatten()
    }

    /// Opens a native zero-CMD Win32 `.srt` Save As dialog on a dedicated STA thread,
    /// returning `None` immediately if another file dialog is already active.
    pub fn save_srt_file_dialog_async(
        owner_hwnd: isize,
        default_filename: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
        let guard = FileDialogLockGuard::try_acquire()?;
        let default_owned = default_filename.to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawn_res = thread::Builder::new()
            .name("aether-file-dialog".to_string())
            .spawn(move || {
                let _lock = guard;
                let saved = run_save_srt_file_dialog_sta(owner_hwnd, &default_owned);
                let _ = tx.send(saved);
            });
        match spawn_res {
            Ok(_) => Some(rx),
            Err(err) => {
                log::warn!("failed to spawn aether-file-dialog save thread: {err}");
                None
            }
        }
    }

    /// Synchronously opens the native zero-CMD Win32 `.srt` Save As dialog on a dedicated
    /// STA thread (guarded by the process-wide re-entrancy lock).
    pub fn save_srt_file_dialog(owner_hwnd: isize, default_filename: &str) -> Option<PathBuf> {
        let guard = FileDialogLockGuard::try_acquire()?;
        let default_owned = default_filename.to_string();
        let handle = thread::Builder::new()
            .name("aether-file-dialog".to_string())
            .spawn(move || {
                let _lock = guard;
                run_save_srt_file_dialog_sta(owner_hwnd, &default_owned)
            })
            .ok()?;
        handle.join().ok().flatten()
    }

    #[inline]
    unsafe fn is_hwnd_topmost(hwnd: HWND) -> bool {
        (GetWindowLongW(hwnd, GWL_EXSTYLE) as DWORD & WS_EX_TOPMOST) != 0
    }

    fn active_video_hosts() -> &'static Mutex<Vec<Weak<VideoHostShared>>> {
        static HOSTS: OnceLock<Mutex<Vec<Weak<VideoHostShared>>>> = OnceLock::new();
        HOSTS.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn register_active_video_host(shared: &Arc<VideoHostShared>) {
        let mut list = active_video_hosts().lock();
        list.retain(|w| w.strong_count() > 0);
        list.push(Arc::downgrade(shared));
    }

    /// Applies the embedded multi-resolution application icon (`RT_GROUP_ICON` ID `1`) to
    /// `gpui_hwnd` at both exact HiDPI `ICON_BIG` (taskbar / Alt+Tab) and `ICON_SMALL`
    /// (titlebar) dimensions so Windows never downscales a blurry fallback icon.
    ///
    /// Returns `true` if at least one icon handle loaded and was applied via `WM_SETICON`.
    pub fn apply_window_icon_to_gpui_hwnd(gpui_hwnd: isize) -> bool {
        if gpui_hwnd == 0 {
            return false;
        }
        let hwnd = gpui_hwnd as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return false;
            }
            let hinst = GetModuleHandleW(null());
            if hinst.is_null() {
                return false;
            }
            let res_id = APP_ICON_RESOURCE_ID as *const u16;

            let big_w = system_metric_for_hwnd(hwnd, SM_CXICON).max(0);
            let big_h = system_metric_for_hwnd(hwnd, SM_CYICON).max(0);
            let sm_w = system_metric_for_hwnd(hwnd, SM_CXSMICON).max(0);
            let sm_h = system_metric_for_hwnd(hwnd, SM_CYSMICON).max(0);

            let mut big_icon = LoadImageW(hinst, res_id, IMAGE_ICON, big_w, big_h, LR_SHARED);
            if big_icon.is_null() {
                big_icon = LoadImageW(
                    hinst,
                    res_id,
                    IMAGE_ICON,
                    0,
                    0,
                    LR_DEFAULTSIZE | LR_SHARED,
                );
            }

            let mut small_icon = LoadImageW(hinst, res_id, IMAGE_ICON, sm_w, sm_h, LR_SHARED);
            if small_icon.is_null() {
                small_icon = big_icon;
            }

            let mut applied = false;
            if !big_icon.is_null() {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_BIG, big_icon as LPARAM);
                applied = true;
            }
            if !small_icon.is_null() {
                let _ = SendMessageW(hwnd, WM_SETICON, ICON_SMALL, small_icon as LPARAM);
                applied = true;
            }
            applied
        }
    }

    /// Toggles Win32 always-on-top (`HWND_TOPMOST` / `HWND_NOTOPMOST`) on `gpui_hwnd` AND
    /// keeps any attached behind-HUD `AetherVideoHost` locked in the exact same Z-order band
    /// immediately behind `gpui_hwnd` so video never falls behind other apps when pinned or
    /// gets stranded above other apps when unpinned.
    pub fn set_window_always_on_top(gpui_hwnd: isize, on_top: bool) -> bool {
        if gpui_hwnd == 0 {
            return false;
        }
        let hwnd = gpui_hwnd as HWND;
        unsafe {
            if IsWindow(hwnd) == 0 {
                return false;
            }

            // Snapshot matching attached video hosts (pruning any dropped hosts).
            let matching_hosts: Vec<Arc<VideoHostShared>> = {
                let mut list = active_video_hosts().lock();
                list.retain(|w| w.strong_count() > 0);
                list.iter()
                    .filter_map(|w| w.upgrade())
                    .filter(|s| {
                        !s.detached.load(Ordering::Acquire)
                            && s.gpui_hwnd.load(Ordering::Acquire) == gpui_hwnd
                    })
                    .collect()
            };

            // When disabling always-on-top, proactively queue demotion of any topmost video host
            // onto the video thread's FIFO message queue BEFORE demoting `gpui_hwnd`, so the
            // subsequent `WM_APP_SYNC` is strictly ordered AFTER demotion (eliminating the race
            // where cross-thread `SWP_ASYNCWINDOWPOS` could fire after `WM_APP_SYNC` and pop
            // `vid` in front of `gpui_hwnd`).
            if !on_top {
                for host in &matching_hosts {
                    let vid = host.video_hwnd.load(Ordering::Acquire) as HWND;
                    if !vid.is_null() && IsWindow(vid) != 0 && is_hwnd_topmost(vid) {
                        let _ = PostMessageW(vid, WM_APP_DEMOTE_NOTOPMOST, 0, 0);
                    }
                }
            }

            let insert_after = if on_top {
                HWND_TOPMOST
            } else {
                HWND_NOTOPMOST
            };
            let ok = SetWindowPos(
                hwnd,
                insert_after,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );

            // Force immediate behind-HUD Z-order & topmost-band sync on all attached hosts.
            for host in &matching_hosts {
                *host.last_applied.lock() = None;
                host.schedule_sync();
            }

            ok != 0
        }
    }

    fn wide_null(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Discovers GPUI's `"Zed::Window"` top-level `HWND` on the calling UI thread.
    pub fn discover_gpui_hwnd_on_current_thread() -> Option<isize> {
        struct SearchAcc {
            exact_zed: HWND,
            fallback_visible: HWND,
        }

        unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
            let acc = &mut *(lparam as *mut SearchAcc);
            let mut buf = [0u16; 128];
            let len = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if len > 0 {
                let class_name = String::from_utf16_lossy(&buf[..len as usize]);
                if class_name == "Zed::Window" {
                    acc.exact_zed = hwnd;
                    return 0; // stop enumerating
                }
                if acc.fallback_visible.is_null()
                    && IsWindowVisible(hwnd) != 0
                    && class_name != "AetherVideoHost"
                {
                    acc.fallback_visible = hwnd;
                }
            }
            1
        }

        let mut acc = SearchAcc {
            exact_zed: null_mut(),
            fallback_visible: null_mut(),
        };
        unsafe {
            let tid = GetCurrentThreadId();
            EnumThreadWindows(tid, enum_cb, (&mut acc as *mut SearchAcc) as LPARAM);
        }

        let chosen = if !acc.exact_zed.is_null() {
            acc.exact_zed
        } else {
            acc.fallback_visible
        };
        if chosen.is_null() {
            None
        } else {
            Some(chosen as isize)
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct TargetPlacement {
        visible: bool,
        topmost: bool,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
    }

    impl Default for TargetPlacement {
        fn default() -> Self {
            Self {
                visible: false,
                topmost: false,
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            }
        }
    }

    struct VideoHostShared {
        gpui_hwnd: AtomicIsize,
        video_hwnd: AtomicIsize,
        visible_requested: AtomicBool,
        detached: AtomicBool,
        subclass_freed: AtomicBool,
        sync_in_progress: AtomicBool,
        viewport_override: Mutex<Option<ViewportRect>>,
        last_applied: Mutex<Option<TargetPlacement>>,
    }

    impl VideoHostShared {
        fn compute_placement(&self) -> TargetPlacement {
            let gpui_raw = self.gpui_hwnd.load(Ordering::Acquire);
            if gpui_raw == 0 || self.detached.load(Ordering::Acquire) {
                return TargetPlacement::default();
            }
            if !self.visible_requested.load(Ordering::Acquire) {
                return TargetPlacement::default();
            }
            let gpui = gpui_raw as HWND;
            unsafe {
                if IsWindow(gpui) == 0 || IsWindowVisible(gpui) == 0 || IsIconic(gpui) != 0 {
                    return TargetPlacement::default();
                }
                let mut rc = RECT::default();
                if GetClientRect(gpui, &mut rc) == 0 {
                    return TargetPlacement::default();
                }
                let client_w = rc.right - rc.left;
                let client_h = rc.bottom - rc.top;
                if client_w <= 0 || client_h <= 0 {
                    return TargetPlacement::default();
                }
                let mut origin = POINT { x: 0, y: 0 };
                if ClientToScreen(gpui, &mut origin) == 0 {
                    return TargetPlacement::default();
                }

                let topmost = is_hwnd_topmost(gpui);

                let custom = *self.viewport_override.lock();
                if let Some(vp) = custom {
                    if vp.width > 0 && vp.height > 0 {
                        // Snap to exact client rect when caller passes full-stage bounds
                        // within ±2px to prevent any 1px HiDPI rounding seam.
                        let is_full_stage = vp.x.abs() <= 2
                            && vp.y.abs() <= 2
                            && (vp.width - client_w).abs() <= 2
                            && (vp.height - client_h).abs() <= 2;
                        if !is_full_stage {
                            return TargetPlacement {
                                visible: true,
                                topmost,
                                x: origin.x + vp.x,
                                y: origin.y + vp.y,
                                w: vp.width.max(1),
                                h: vp.height.max(1),
                            };
                        }
                    }
                }

                TargetPlacement {
                    visible: true,
                    topmost,
                    x: origin.x,
                    y: origin.y,
                    w: client_w,
                    h: client_h,
                }
            }
        }

        fn schedule_sync(&self) {
            let vid = self.video_hwnd.load(Ordering::Acquire) as HWND;
            if !vid.is_null() {
                unsafe {
                    let _ = PostMessageW(vid, WM_APP_SYNC, 0, 0);
                }
            }
        }

        /// Executes on the `aether-video-host` thread when `WM_APP_SYNC` arrives.
        fn apply_sync_on_video_thread(&self, force_zorder: bool) {
            if self
                .sync_in_progress
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            {
                return;
            }

            let vid = self.video_hwnd.load(Ordering::Acquire) as HWND;
            let gpui = self.gpui_hwnd.load(Ordering::Acquire) as HWND;
            if !vid.is_null() {
                let target = self.compute_placement();
                let mut last_guard = self.last_applied.lock();
                let changed = *last_guard != Some(target);
                let gpui_valid = !gpui.is_null() && unsafe { IsWindow(gpui) != 0 };
                let gpui_topmost = gpui_valid && unsafe { is_hwnd_topmost(gpui) };
                let vid_topmost = unsafe { is_hwnd_topmost(vid) };

                if !target.visible {
                    if vid_topmost && !gpui_topmost {
                        unsafe {
                            SetWindowPos(
                                vid,
                                HWND_NOTOPMOST,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                            );
                        }
                    }
                    if changed || force_zorder {
                        unsafe {
                            ShowWindow(vid, SW_HIDE);
                        }
                        *last_guard = Some(target);
                    }
                } else if gpui_valid {
                    // Enforce matching topmost band without flashing `vid` above `gpui`:
                    // - When `gpui` is already topmost and `vid` is not yet topmost, inserting
                    //   `vid` directly after `gpui` (`SetWindowPos(vid, gpui, ...)`) promotes
                    //   `vid` into the topmost band directly behind `gpui` in one atomic step.
                    // - When `gpui` left topmost while `vid` is still topmost, demote `vid` first.
                    let band_mismatch = gpui_topmost != vid_topmost;
                    if changed || force_zorder || band_mismatch {
                        unsafe {
                            if !gpui_topmost && vid_topmost {
                                SetWindowPos(
                                    vid,
                                    HWND_NOTOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                            let swp_ok = SetWindowPos(
                                vid,
                                gpui,
                                target.x,
                                target.y,
                                target.w,
                                target.h,
                                SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            );
                            // If Windows ignores cross-thread Z-order when combining geometry+show
                            // on an already-visible HWND, enforce pure Z-order placement explicitly.
                            if swp_ok != 0 {
                                let _ = SetWindowPos(
                                    vid,
                                    gpui,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                        }
                        *last_guard = Some(target);
                    }
                }
            }

            self.sync_in_progress.store(false, Ordering::Release);
        }
    }

    unsafe extern "system" fn video_host_wnd_proc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => {
                let hdc = wparam as HDC;
                if !hdc.is_null() {
                    let mut rc = RECT::default();
                    if GetClientRect(hwnd, &mut rc) != 0 {
                        FillRect(hdc, &rc, GetStockObject(BLACK_BRUSH));
                        return 1;
                    }
                }
                1
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE,
            WM_NCHITTEST => HTTRANSPARENT,
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn gpui_host_subclass_proc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
        u_id_subclass: usize,
        dw_ref_data: usize,
    ) -> LRESULT {
        let shared_ptr = dw_ref_data as *const VideoHostShared;
        if shared_ptr.is_null() {
            return def_subclass_proc(hwnd, msg, wparam, lparam);
        }

        let shared = &*shared_ptr;

        if msg == WM_NCDESTROY || msg == WM_DESTROY {
            shared.visible_requested.store(false, Ordering::Release);
            shared.detached.store(true, Ordering::Release);
            shared.gpui_hwnd.store(0, Ordering::Release);
            let vid = shared.video_hwnd.load(Ordering::Acquire) as HWND;
            if !vid.is_null() {
                let _ = SetWindowPos(
                    vid,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
                );
            }
            if msg == WM_NCDESTROY {
                remove_window_subclass(hwnd, gpui_host_subclass_proc, u_id_subclass);
                let result = def_subclass_proc(hwnd, msg, wparam, lparam);
                if shared
                    .subclass_freed
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    drop(Arc::from_raw(shared_ptr));
                }
                return result;
            }
            return def_subclass_proc(hwnd, msg, wparam, lparam);
        }

        // Lazy safe UI-thread subclass removal if `VideoHost::detach` was called from another thread.
        if shared.detached.load(Ordering::Acquire) {
            remove_window_subclass(hwnd, gpui_host_subclass_proc, u_id_subclass);
            let result = def_subclass_proc(hwnd, msg, wparam, lparam);
            if shared
                .subclass_freed
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                drop(Arc::from_raw(shared_ptr));
            }
            return result;
        }

        let result = def_subclass_proc(hwnd, msg, wparam, lparam);

        match msg {
            // `WM_WINDOWPOSCHANGED` already supersedes `WM_MOVE` & `WM_SIZE`, avoiding
            // 2 extra redundant behind-HUD syncs on every move/resize frame.
            WM_WINDOWPOSCHANGED | WM_SHOWWINDOW | WM_ACTIVATE | WM_EXITSIZEMOVE => {
                shared.schedule_sync();
            }
            _ => {}
        }

        result
    }

    fn register_video_host_class(h_instance: HINSTANCE) -> Vec<u16> {
        static REGISTER_ONCE: Once = Once::new();
        let class_name = wide_null("AetherVideoHost");
        REGISTER_ONCE.call_once(|| unsafe {
            let wc = WNDCLASSEXW {
                cb_size: size_of::<WNDCLASSEXW>() as UINT,
                style: 0,
                lpfn_wnd_proc: Some(video_host_wnd_proc),
                cb_cls_extra: 0,
                cb_wnd_extra: 0,
                h_instance,
                h_icon: null_mut(),
                h_cursor: null_mut(),
                hbr_background: GetStockObject(BLACK_BRUSH),
                lpsz_menu_name: null(),
                lpsz_class_name: class_name.as_ptr(),
                h_icon_sm: null_mut(),
            };
            let _ = RegisterClassExW(&wc);
        });
        class_name
    }

    /// Native borderless behind-GPUI video host HWND + dedicated message-pump thread.
    pub struct VideoHost {
        shared: Arc<VideoHostShared>,
        thread: Option<JoinHandle<()>>,
        standalone: bool,
    }

    // All internal fields are thread-safe (`Arc` + Win32 `HWND` stored as atomic `isize`).
    unsafe impl Send for VideoHost {}
    unsafe impl Sync for VideoHost {}

    impl VideoHost {
        /// Creates a borderless, no-taskbar, click-through behind-HUD video host attached to `gpui_hwnd`.
        pub fn attach(gpui_hwnd: isize) -> Result<Self> {
            if gpui_hwnd == 0 {
                bail!("gpui_hwnd cannot be null");
            }
            unsafe {
                if IsWindow(gpui_hwnd as HWND) == 0 {
                    bail!("gpui_hwnd ({gpui_hwnd}) is not a valid Win32 window");
                }
            }

            let shared = Arc::new(VideoHostShared {
                gpui_hwnd: AtomicIsize::new(gpui_hwnd),
                video_hwnd: AtomicIsize::new(0),
                visible_requested: AtomicBool::new(false),
                detached: AtomicBool::new(false),
                subclass_freed: AtomicBool::new(true),
                sync_in_progress: AtomicBool::new(false),
                viewport_override: Mutex::new(None),
                last_applied: Mutex::new(None),
            });

            let thread = spawn_video_host_thread(Arc::clone(&shared), 640, 360)?;
            register_active_video_host(&shared);

            // Install `SetWindowSubclass` only when called on `gpui_hwnd`'s owning UI thread
            // (Win32 requires SetWindowSubclass on the window's thread).
            let on_owner_thread = unsafe {
                GetWindowThreadProcessId(gpui_hwnd as HWND, null_mut()) == GetCurrentThreadId()
            };
            if on_owner_thread {
                shared.subclass_freed.store(false, Ordering::Release);
                let ref_ptr = Arc::into_raw(Arc::clone(&shared)) as usize;
                let ok = unsafe {
                    set_window_subclass(
                        gpui_hwnd as HWND,
                        gpui_host_subclass_proc,
                        SUBCLASS_UID,
                        ref_ptr,
                    )
                };
                if ok == 0 {
                    // Reclaim leaked ref on failure
                    shared.subclass_freed.store(true, Ordering::Release);
                    unsafe {
                        drop(Arc::from_raw(ref_ptr as *const VideoHostShared));
                    }
                    log::warn!(
                        "SetWindowSubclass failed for gpui_hwnd={gpui_hwnd}; falling back to explicit sync_viewport"
                    );
                }
            }

            Ok(Self {
                shared,
                thread: Some(thread),
                standalone: false,
            })
        }

        /// Creates a hidden standalone borderless offscreen video host HWND for automated
        /// GPU shader & FPS tests where no GPUI window is open. Zero taskbar/titlebar icon!
        pub fn create_hidden_standalone(width: i32, height: i32) -> Result<Self> {
            let shared = Arc::new(VideoHostShared {
                gpui_hwnd: AtomicIsize::new(0),
                video_hwnd: AtomicIsize::new(0),
                visible_requested: AtomicBool::new(false),
                detached: AtomicBool::new(false),
                subclass_freed: AtomicBool::new(true),
                sync_in_progress: AtomicBool::new(false),
                viewport_override: Mutex::new(None),
                last_applied: Mutex::new(None),
            });
            let thread =
                spawn_video_host_thread(Arc::clone(&shared), width.max(64), height.max(64))?;
            Ok(Self {
                shared,
                thread: Some(thread),
                standalone: true,
            })
        }

        pub fn host_hwnd(&self) -> isize {
            self.shared.gpui_hwnd.load(Ordering::Acquire)
        }

        pub fn video_hwnd(&self) -> isize {
            self.shared.video_hwnd.load(Ordering::Acquire)
        }

        /// Synchronizes viewport bounds (client-relative physical pixels; pass `None` to
        /// match GPUI's entire client rect) and visibility (`visible = true` on `Route::Player`).
        ///
        /// Guarded so steady-state `render()` calls with unchanged `(viewport, visible)` are
        /// strict no-ops (zero `SetWindowPos` / `WM_APP_SYNC` spam at 120Hz).
        pub fn sync_viewport(&self, viewport: Option<ViewportRect>, visible: bool) {
            if self.standalone {
                return;
            }
            let viewport_changed = {
                let mut vp_guard = self.shared.viewport_override.lock();
                if *vp_guard != viewport {
                    *vp_guard = viewport;
                    true
                } else {
                    false
                }
            };
            let prev = self.shared.visible_requested.swap(visible, Ordering::AcqRel);
            if prev != visible || viewport_changed {
                // Force Z-order enforcement only when visibility toggles or viewport changes
                *self.shared.last_applied.lock() = None;
                self.shared.schedule_sync();
            }
        }

        pub fn set_visible(&self, visible: bool) {
            self.sync_viewport(None, visible);
        }

        pub fn is_visible_requested(&self) -> bool {
            self.shared.visible_requested.load(Ordering::Acquire)
        }

        /// Cleanly detaches subclass, hides `video_hwnd`, destroys it on its owning thread,
        /// and joins the lightweight message-pump thread.
        pub fn shutdown(&mut self) {
            self.shared.visible_requested.store(false, Ordering::Release);
            self.shared.detached.store(true, Ordering::Release);

            // If we're on `gpui_hwnd`'s owning thread, remove subclass immediately;
            // otherwise the subclass removes itself lazily on the next UI message / WM_NCDESTROY.
            let gpui = self.shared.gpui_hwnd.load(Ordering::Acquire) as HWND;
            if !gpui.is_null() {
                unsafe {
                    if IsWindow(gpui) != 0
                        && GetWindowThreadProcessId(gpui, null_mut()) == GetCurrentThreadId()
                    {
                        if remove_window_subclass(gpui, gpui_host_subclass_proc, SUBCLASS_UID) != 0
                            && self
                                .shared
                                .subclass_freed
                                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                                .is_ok()
                        {
                            // Balance the `Arc::into_raw` created when installing the subclass
                            let raw_ptr = Arc::as_ptr(&self.shared);
                            drop(Arc::from_raw(raw_ptr));
                        }
                    }
                }
            }

            let vid = self.shared.video_hwnd.swap(0, Ordering::AcqRel) as HWND;
            if !vid.is_null() {
                unsafe {
                    let _ = PostMessageW(vid, WM_APP_DESTROY, 0, 0);
                }
            }

            if let Some(handle) = self.thread.take() {
                if handle.thread().id() != thread::current().id() {
                    let _ = handle.join();
                }
            }
        }
    }

    impl Drop for VideoHost {
        fn drop(&mut self) {
            self.shutdown();
        }
    }

    fn spawn_video_host_thread(
        shared: Arc<VideoHostShared>,
        init_w: i32,
        init_h: i32,
    ) -> Result<JoinHandle<()>> {
        let (tx, rx) = mpsc::sync_channel::<Result<isize>>(1);
        let shared_for_thread = Arc::clone(&shared);

        let handle = thread::Builder::new()
            .name("aether-video-host".to_string())
            .spawn(move || {
                let h_instance = unsafe { GetModuleHandleW(null()) };
                let class_name = register_video_host_class(h_instance);
                let title = wide_null("");

                // Unowned borderless WS_POPUP window (NEVER set gpui_hwnd as owner — Win32
                // forces owned windows above their owner!). Hidden initially, zero taskbar icon,
                // zero focus stealing, 100% mouse click-through.
                let hwnd = unsafe {
                    CreateWindowExW(
                        WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                        class_name.as_ptr(),
                        title.as_ptr(),
                        WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
                        0,
                        0,
                        init_w,
                        init_h,
                        null_mut(),
                        null_mut(),
                        h_instance,
                        null_mut(),
                    )
                };

                if hwnd.is_null() {
                    let _ = tx.send(Err(anyhow!("CreateWindowExW(AetherVideoHost) returned null")));
                    return;
                }

                // Strip DWM border, rounded corners, and Aero Peek presence
                unsafe {
                    let border_none: DWORD = DWMWA_COLOR_NONE;
                    let _ = dwm_set_window_attribute(
                        hwnd,
                        DWMWA_BORDER_COLOR,
                        &border_none as *const DWORD as *const c_void,
                        size_of::<DWORD>() as DWORD,
                    );
                    let exclude_peek: BOOL = 1;
                    let _ = dwm_set_window_attribute(
                        hwnd,
                        DWMWA_EXCLUDED_FROM_PEEK,
                        &exclude_peek as *const BOOL as *const c_void,
                        size_of::<BOOL>() as DWORD,
                    );
                    let no_round: DWORD = DWMWCP_DONOTROUND;
                    let _ = dwm_set_window_attribute(
                        hwnd,
                        DWMWA_WINDOW_CORNER_PREFERENCE,
                        &no_round as *const DWORD as *const c_void,
                        size_of::<DWORD>() as DWORD,
                    );
                }

                shared_for_thread
                    .video_hwnd
                    .store(hwnd as isize, Ordering::Release);
                let _ = tx.send(Ok(hwnd as isize));

                let mut msg = MSG {
                    hwnd: null_mut(),
                    message: 0,
                    wparam: 0,
                    lparam: 0,
                    time: 0,
                    pt: POINT::default(),
                };

                loop {
                    let res = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
                    if res <= 0 {
                        break;
                    }
                    if msg.message == WM_APP_DEMOTE_NOTOPMOST {
                        unsafe {
                            if IsWindow(hwnd) != 0 && is_hwnd_topmost(hwnd) {
                                let _ = SetWindowPos(
                                    hwnd,
                                    HWND_NOTOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            }
                        }
                        continue;
                    }
                    if msg.message == WM_APP_SYNC {
                        shared_for_thread.apply_sync_on_video_thread(true);
                        continue;
                    }
                    if msg.message == WM_APP_DESTROY {
                        unsafe {
                            ShowWindow(hwnd, SW_HIDE);
                            DestroyWindow(hwnd);
                        }
                        continue;
                    }
                    unsafe {
                        TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }

                shared_for_thread.video_hwnd.store(0, Ordering::Release);
            })
            .map_err(|e| anyhow!("failed to spawn aether-video-host thread: {e}"))?;

        match rx.recv() {
            Ok(Ok(_hwnd)) => Ok(handle),
            Ok(Err(err)) => {
                let _ = handle.join();
                Err(err)
            }
            Err(_) => {
                let _ = handle.join();
                Err(anyhow!("aether-video-host thread exited before creating HWND"))
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod win32_impl {
    use super::ViewportRect;
    use anyhow::{bail, Result};
    use std::path::PathBuf;

    #[derive(Debug, Clone)]
    pub struct PipRestoreState {
        pub saved_style: u32,
        pub was_always_on_top: bool,
        pub was_maximized: bool,
    }

    pub fn discover_gpui_hwnd_on_current_thread() -> Option<isize> {
        None
    }

    pub fn apply_window_icon_to_gpui_hwnd(_gpui_hwnd: isize) -> bool {
        false
    }

    pub fn set_window_always_on_top(_gpui_hwnd: isize, _on_top: bool) -> bool {
        false
    }

    pub fn enter_pip_mode(_gpui_hwnd: isize, _prior_always_on_top: bool) -> Option<PipRestoreState> {
        None
    }

    pub fn exit_pip_mode(_gpui_hwnd: isize, _restore: &PipRestoreState) {}

    pub fn begin_pip_window_drag(_gpui_hwnd: isize) {}

    pub fn is_file_dialog_open() -> bool {
        false
    }

    pub fn open_subtitle_file_dialog_async(
        _owner_hwnd: isize,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
        None
    }

    pub fn open_subtitle_file_dialog(_owner_hwnd: isize) -> Option<PathBuf> {
        None
    }

    pub fn save_srt_file_dialog_async(
        _owner_hwnd: isize,
        _default_filename: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
        None
    }

    pub fn save_srt_file_dialog(_owner_hwnd: isize, _default_filename: &str) -> Option<PathBuf> {
        None
    }

    pub struct VideoHost;

    impl VideoHost {
        pub fn attach(_gpui_hwnd: isize) -> Result<Self> {
            bail!("native behind-HUD VideoHost is only supported on Windows")
        }

        pub fn create_hidden_standalone(_width: i32, _height: i32) -> Result<Self> {
            bail!("native behind-HUD VideoHost is only supported on Windows")
        }

        pub fn host_hwnd(&self) -> isize {
            0
        }

        pub fn video_hwnd(&self) -> isize {
            0
        }

        pub fn sync_viewport(&self, _viewport: Option<ViewportRect>, _visible: bool) {}
        pub fn set_visible(&self, _visible: bool) {}
        pub fn is_visible_requested(&self) -> bool {
            false
        }
        pub fn shutdown(&mut self) {}
    }
}

pub use win32_impl::{
    apply_window_icon_to_gpui_hwnd, begin_pip_window_drag, discover_gpui_hwnd_on_current_thread,
    enter_pip_mode, exit_pip_mode, is_file_dialog_open, open_subtitle_file_dialog,
    open_subtitle_file_dialog_async, save_srt_file_dialog, save_srt_file_dialog_async,
    set_window_always_on_top, PipRestoreState, VideoHost,
};

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> *mut c_void;
    }

    #[link(name = "user32")]
    extern "system" {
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
        fn DestroyWindow(hwnd: *mut c_void) -> i32;
        fn IsWindow(hwnd: *mut c_void) -> i32;
        fn IsWindowVisible(hwnd: *mut c_void) -> i32;
        fn GetWindowLongW(hwnd: *mut c_void, n_index: i32) -> i32;
        fn GetWindow(hwnd: *mut c_void, u_cmd: u32) -> *mut c_void;
        fn SendMessageW(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn SetLayeredWindowAttributes(
            hwnd: *mut c_void,
            cr_key: u32,
            b_alpha: u8,
            dw_flags: u32,
        ) -> i32;
    }

    fn create_offscreen_test_host_hwnd() -> *mut c_void {
        const WS_POPUP: u32 = 0x8000_0000;
        const WS_VISIBLE: u32 = 0x1000_0000;
        const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
        const WS_EX_NOACTIVATE: u32 = 0x0800_0000;

        let cls: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "\0".encode_utf16().collect();
        unsafe {
            let hinst = GetModuleHandleW(null());
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                cls.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_VISIBLE,
                -20_000,
                -20_000,
                32,
                32,
                null_mut(),
                null_mut(),
                hinst,
                null_mut(),
            )
        }
    }

    fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < timeout {
            if pred() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        pred()
    }

    fn is_hwnd_behind(front: *mut c_void, behind: *mut c_void) -> bool {
        const GW_HWNDNEXT: u32 = 2;
        unsafe {
            let mut cur = GetWindow(front, GW_HWNDNEXT);
            let mut steps = 0;
            while !cur.is_null() && steps < 256 {
                if cur == behind {
                    return true;
                }
                cur = GetWindow(cur, GW_HWNDNEXT);
                steps += 1;
            }
        }
        false
    }

    #[test]
    fn standalone_video_host_has_zero_titlebar_zero_taskbar_and_clean_shutdown() {
        const GWL_STYLE: i32 = -16;
        const GWL_EXSTYLE: i32 = -20;
        const WS_CAPTION: u32 = 0x00C0_0000;
        const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
        const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
        const WS_EX_TRANSPARENT: u32 = 0x0000_0020;

        let mut host = VideoHost::create_hidden_standalone(800, 450)
            .expect("create hidden standalone VideoHost");
        let vid = host.video_hwnd();
        assert_ne!(vid, 0);

        unsafe {
            let hwnd = vid as *mut c_void;
            assert_ne!(IsWindow(hwnd), 0);
            assert_eq!(IsWindowVisible(hwnd), 0);
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            assert_eq!(style & WS_CAPTION, 0, "must have zero titlebar");
            assert_ne!(ex & WS_EX_TOOLWINDOW, 0, "must stay off taskbar & Alt+Tab");
            assert_ne!(ex & WS_EX_NOACTIVATE, 0, "must never steal keyboard focus");
            assert_ne!(ex & WS_EX_TRANSPARENT, 0, "must remain click-through");
        }

        host.shutdown();
        assert_eq!(host.video_hwnd(), 0);
        unsafe {
            assert_eq!(IsWindow(vid as *mut c_void), 0, "HWND must be destroyed cleanly");
            assert_eq!(IsWindow(null_mut()), 0);
        }
    }

    #[test]
    fn apply_window_icon_sets_big_and_small_embedded_icons_and_rejects_null() {
        const WM_GETICON: u32 = 0x007F;
        const ICON_SMALL: usize = 0;
        const ICON_BIG: usize = 1;

        assert!(!apply_window_icon_to_gpui_hwnd(0));

        let hwnd = create_offscreen_test_host_hwnd();
        assert!(!hwnd.is_null(), "failed to create test host HWND");

        let applied = apply_window_icon_to_gpui_hwnd(hwnd as isize);
        assert!(
            applied,
            "expected embedded RT_GROUP_ICON ID 1 to load and apply to HWND"
        );

        unsafe {
            let big = SendMessageW(hwnd, WM_GETICON, ICON_BIG, 0);
            let small = SendMessageW(hwnd, WM_GETICON, ICON_SMALL, 0);
            assert_ne!(big, 0, "ICON_BIG must be set via WM_SETICON");
            assert_ne!(small, 0, "ICON_SMALL must be set via WM_SETICON");
            DestroyWindow(hwnd);
        }
    }

    #[test]
    fn always_on_top_keeps_behind_hud_video_host_in_sync_and_restores_cleanly() {
        const GWL_EXSTYLE: i32 = -20;
        const WS_EX_TOPMOST: u32 = 0x0000_0008;

        assert!(!set_window_always_on_top(0, true));

        let host_hwnd = create_offscreen_test_host_hwnd();
        assert!(!host_hwnd.is_null(), "failed to create test host HWND");

        let mut video_host =
            VideoHost::attach(host_hwnd as isize).expect("attach VideoHost to test HWND");
        let vid_hwnd = video_host.video_hwnd() as *mut c_void;
        assert!(!vid_hwnd.is_null());

        video_host.set_visible(true);
        assert!(
            wait_until(Duration::from_millis(500), || unsafe {
                IsWindowVisible(vid_hwnd) != 0 && is_hwnd_behind(host_hwnd, vid_hwnd)
            }),
            "video host should become visible directly behind host HWND"
        );

        // Enable always-on-top: BOTH host and behind-HUD video host must enter topmost band
        // with video strictly behind host.
        assert!(set_window_always_on_top(host_hwnd as isize, true));
        assert!(
            wait_until(Duration::from_millis(500), || unsafe {
                let host_top = (GetWindowLongW(host_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
                let vid_top = (GetWindowLongW(vid_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
                host_top && vid_top && is_hwnd_behind(host_hwnd, vid_hwnd)
            }),
            "both host and behind-HUD video host must be topmost with video behind host"
        );

        // Disable always-on-top: BOTH host and behind-HUD video host must leave topmost band
        // cleanly with video still strictly behind host.
        assert!(set_window_always_on_top(host_hwnd as isize, false));
        let mut last_state = (true, true, false, false, false);
        let ok_unpin = wait_until(Duration::from_millis(1500), || unsafe {
            let host_top = (GetWindowLongW(host_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
            let vid_top = (GetWindowLongW(vid_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
            let behind = is_hwnd_behind(host_hwnd, vid_hwnd);
            let in_front = is_hwnd_behind(vid_hwnd, host_hwnd);
            let vid_vis = IsWindowVisible(vid_hwnd) != 0;
            last_state = (host_top, vid_top, behind, in_front, vid_vis);
            !host_top && !vid_top && behind
        });
        assert!(
            ok_unpin,
            "both host and behind-HUD video host must leave topmost band cleanly (host_top={}, vid_top={}, behind={}, in_front={}, vid_vis={})",
            last_state.0,
            last_state.1,
            last_state.2,
            last_state.3,
            last_state.4
        );

        video_host.shutdown();
        unsafe {
            DestroyWindow(host_hwnd);
        }
    }

    #[test]
    fn compute_pip_rect_scales_for_dpi_respects_work_area_and_clamps_small_screens() {
        // 1920x1080 display with 40px taskbar (rcWork bottom = 1040) @ 96 DPI (100%)
        let r96 = compute_pip_rect_in_work_area(0, 0, 1920, 1040, 96);
        assert_eq!(r96.width, 520);
        assert_eq!(r96.height, 292);
        assert_eq!(r96.x, 1920 - 520 - 20);
        assert_eq!(r96.y, 1040 - 292 - 20);

        // 150% DPI (144 DPI) on 2560x1400 work area
        let r144 = compute_pip_rect_in_work_area(0, 0, 2560, 1400, 144);
        assert_eq!(r144.width, 780);
        assert_eq!(r144.height, 438);
        assert_eq!(r144.x, 2560 - 780 - 30);
        assert_eq!(r144.y, 1400 - 438 - 30);

        // Secondary left monitor with negative X coordinates
        let r_left = compute_pip_rect_in_work_area(-1920, 0, 0, 1040, 96);
        assert_eq!(r_left.width, 520);
        assert_eq!(r_left.height, 292);
        assert_eq!(r_left.x, -540);
        assert_eq!(r_left.y, 728);
        assert!(r_left.x >= -1920 && r_left.x + r_left.width <= 0);

        // Tiny screen clamps cleanly without overflowing work area
        let r_tiny = compute_pip_rect_in_work_area(0, 0, 400, 300, 96);
        assert!(r_tiny.width <= 400 && r_tiny.height <= 300);
        assert!(r_tiny.x >= 0 && r_tiny.y >= 0);
        assert!(r_tiny.x + r_tiny.width <= 400);
        assert!(r_tiny.y + r_tiny.height <= 300);

        // Zero DPI falls back safely to 96 DPI
        assert_eq!(compute_pip_rect_in_work_area(0, 0, 1920, 1040, 0), r96);
    }

    #[test]
    fn win32_abi_structs_filters_and_srt_filename_sanitization_are_exact() {
        assert_eq!(std::mem::size_of::<win32_impl::WINDOWPLACEMENT>(), 44);
        assert_eq!(std::mem::size_of::<win32_impl::MONITORINFO>(), 40);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<win32_impl::OPENFILENAMEW>(), 152);

        let open_filter = encode_win32_filter_utf16(SUBTITLE_OPEN_FILTER_RAW);
        assert!(open_filter.ends_with(&[0, 0]));
        let open_decoded = String::from_utf16_lossy(&open_filter);
        assert!(open_decoded.contains("Altyazı Dosyaları"));
        assert!(open_decoded.contains("*.srt;*.vtt;*.ass;*.ssa;*.sub;*.zip;*.gz"));
        assert!(open_decoded.contains("Tüm Dosyalar (*.*)"));

        let save_filter = encode_win32_filter_utf16(SRT_SAVE_FILTER_RAW);
        assert!(save_filter.ends_with(&[0, 0]));

        // Single-NUL input gets padded to double-NUL
        let padded = encode_win32_filter_utf16("Test\0*.srt\0");
        assert!(padded.ends_with(&[0, 0]));

        // Sanitize Turkish & illegal Windows characters for Save As default filename
        assert_eq!(
            sanitize_srt_default_filename("Şöhret: Bölüm 1 / <TR>"),
            "Şöhret_ Bölüm 1 _ _TR.srt"
        );
        assert_eq!(
            sanitize_srt_default_filename("Dune_TR.SRT"),
            "Dune_TR.SRT"
        );
        assert_eq!(sanitize_srt_default_filename("  :/\\*?  "), "altyazi.srt");
        assert!(!is_file_dialog_open());
    }

    #[test]
    fn pip_mode_enter_and_exit_strips_caption_promotes_topmost_and_restores_exact_style() {
        const GWL_STYLE: i32 = -16;
        const GWL_EXSTYLE: i32 = -20;
        const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
        const WS_VISIBLE: u32 = 0x1000_0000;
        const WS_CAPTION: u32 = 0x00C0_0000;
        const WS_THICKFRAME: u32 = 0x0004_0000;
        const WS_MAXIMIZEBOX: u32 = 0x0001_0000;
        const WS_MINIMIZEBOX: u32 = 0x0002_0000;
        const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
        const WS_EX_LAYERED: u32 = 0x0008_0000;
        const WS_EX_NOACTIVATE: u32 = 0x0800_0000;
        const WS_EX_TOPMOST: u32 = 0x0000_0008;
        const LWA_ALPHA: u32 = 0x0000_0002;

        assert!(enter_pip_mode(0, false).is_none());
        begin_pip_window_drag(0);

        let cls: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "AetherPipTest\0".encode_utf16().collect();
        let hwnd = unsafe {
            let hinst = GetModuleHandleW(null());
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                cls.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                -15_000,
                -15_000,
                800,
                450,
                null_mut(),
                null_mut(),
                hinst,
                null_mut(),
            );
            if !h.is_null() {
                let _ = SetLayeredWindowAttributes(h, 0, 0, LWA_ALPHA);
            }
            h
        };
        assert!(!hwnd.is_null(), "failed to create PiP test HWND");
        let original_style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) as u32 };
        assert_ne!(original_style & WS_CAPTION, 0);

        let restore = enter_pip_mode(hwnd as isize, false).expect("enter_pip_mode");
        assert_eq!(restore.saved_style, original_style);
        assert!(!restore.was_always_on_top);
        assert!(!restore.was_maximized);

        unsafe {
            let pip_style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let pip_ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            assert_eq!(pip_style & WS_CAPTION, 0, "PiP must strip WS_CAPTION");
            assert_eq!(pip_style & WS_MAXIMIZEBOX, 0, "PiP must strip WS_MAXIMIZEBOX");
            assert_eq!(pip_style & WS_MINIMIZEBOX, 0, "PiP must strip WS_MINIMIZEBOX");
            assert_ne!(pip_style & WS_THICKFRAME, 0, "PiP must keep WS_THICKFRAME for resizing");
            assert_ne!(pip_ex & WS_EX_TOPMOST, 0, "PiP must promote window to topmost");
        }

        exit_pip_mode(hwnd as isize, &restore);
        unsafe {
            let restored_style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            let restored_ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            assert_eq!(restored_style, original_style, "exit_pip_mode must restore exact GWL_STYLE");
            assert_eq!(restored_ex & WS_EX_TOPMOST, 0, "exit_pip_mode must restore non-topmost state");
            DestroyWindow(hwnd);
        }
    }
}
