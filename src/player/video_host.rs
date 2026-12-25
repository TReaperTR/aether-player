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

#[cfg(target_os = "windows")]
mod win32_impl {
    use super::ViewportRect;
    use std::ffi::c_void;
    use std::mem::size_of;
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
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type BOOL = i32;
    type UINT = u32;
    type DWORD = u32;
    type ATOM = u16;
    type HRESULT = i32;

    const WS_POPUP: DWORD = 0x8000_0000;
    const WS_CLIPSIBLINGS: DWORD = 0x0400_0000;
    const WS_CLIPCHILDREN: DWORD = 0x0200_0000;

    const WS_EX_TOPMOST: DWORD = 0x0000_0008;
    const WS_EX_TRANSPARENT: DWORD = 0x0000_0020;
    const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;
    const WS_EX_NOACTIVATE: DWORD = 0x0800_0000;

    const GWL_EXSTYLE: i32 = -20;

    const HWND_TOPMOST: HWND = (-1isize) as HWND;
    const HWND_NOTOPMOST: HWND = (-2isize) as HWND;

    const SW_HIDE: i32 = 0;

    const SWP_NOSIZE: UINT = 0x0001;
    const SWP_NOMOVE: UINT = 0x0002;
    const SWP_NOZORDER: UINT = 0x0004;
    const SWP_NOACTIVATE: UINT = 0x0010;
    const SWP_SHOWWINDOW: UINT = 0x0040;
    const SWP_HIDEWINDOW: UINT = 0x0080;
    const SWP_ASYNCWINDOWPOS: UINT = 0x4000;

    const WM_DESTROY: UINT = 0x0002;
    const WM_MOVE: UINT = 0x0003;
    const WM_SIZE: UINT = 0x0005;
    const WM_ACTIVATE: UINT = 0x0006;
    const WM_ERASEBKGND: UINT = 0x0014;
    const WM_SHOWWINDOW: UINT = 0x0018;
    const WM_MOUSEACTIVATE: UINT = 0x0021;
    const WM_WINDOWPOSCHANGED: UINT = 0x0047;
    const WM_SETICON: UINT = 0x0080;
    const WM_NCDESTROY: UINT = 0x0082;
    const WM_NCHITTEST: UINT = 0x0084;
    const WM_EXITSIZEMOVE: UINT = 0x0232;

    const ICON_SMALL: WPARAM = 0;
    const ICON_BIG: WPARAM = 1;
    const IMAGE_ICON: UINT = 1;
    const LR_DEFAULTSIZE: UINT = 0x0040;
    const LR_SHARED: UINT = 0x8000;
    const SM_CXICON: i32 = 11;
    const SM_CYICON: i32 = 12;
    const SM_CXSMICON: i32 = 49;
    const SM_CYSMICON: i32 = 50;
    const APP_ICON_RESOURCE_ID: usize = 1;

    const WM_APP_SYNC: UINT = 0x8000 + 1;
    const WM_APP_DESTROY: UINT = 0x8000 + 2;

    const MA_NOACTIVATE: LRESULT = 3;
    const HTTRANSPARENT: LRESULT = -1;

    const BLACK_BRUSH: i32 = 4;

    const DWMWA_EXCLUDED_FROM_PEEK: DWORD = 12;
    const DWMWA_WINDOW_CORNER_PREFERENCE: DWORD = 33;
    const DWMWA_BORDER_COLOR: DWORD = 34;
    const DWMWCP_DONOTROUND: DWORD = 1;
    const DWMWA_COLOR_NONE: DWORD = 0xFFFF_FFFE;

    const SUBCLASS_UID: usize = 0xAE74_E001;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct POINT {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct RECT {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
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

            // When disabling always-on-top, proactively queue non-blocking demotion of any
            // topmost video host first so the unowned video HWND never flashes above `gpui_hwnd`
            // even for a single DWM frame.
            if !on_top {
                for host in &matching_hosts {
                    let vid = host.video_hwnd.load(Ordering::Acquire) as HWND;
                    if !vid.is_null() && IsWindow(vid) != 0 && is_hwnd_topmost(vid) {
                        let _ = SetWindowPos(
                            vid,
                            HWND_NOTOPMOST,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                        );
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
                    // Enforce matching topmost band BEFORE inserting directly behind `gpui_hwnd`:
                    // Win32 `SetWindowPos(vid, gpui, ...)` will NOT cross between topmost and
                    // non-topmost Z-bands unless `HWND_TOPMOST` / `HWND_NOTOPMOST` is applied first.
                    let band_mismatch = gpui_topmost != vid_topmost;
                    if changed || force_zorder || band_mismatch {
                        unsafe {
                            if gpui_topmost && !vid_topmost {
                                SetWindowPos(
                                    vid,
                                    HWND_TOPMOST,
                                    0,
                                    0,
                                    0,
                                    0,
                                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                                );
                            } else if !gpui_topmost && vid_topmost {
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
                            SetWindowPos(
                                vid,
                                gpui,
                                target.x,
                                target.y,
                                target.w,
                                target.h,
                                SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            );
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
            WM_WINDOWPOSCHANGED | WM_MOVE | WM_SIZE | WM_SHOWWINDOW | WM_ACTIVATE
            | WM_EXITSIZEMOVE => {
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
        pub fn sync_viewport(&self, viewport: Option<ViewportRect>, visible: bool) {
            if self.standalone {
                return;
            }
            *self.shared.viewport_override.lock() = viewport;
            let prev = self.shared.visible_requested.swap(visible, Ordering::AcqRel);
            if prev != visible || visible {
                // Force Z-order enforcement whenever visibility toggles or viewport updates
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

    pub fn discover_gpui_hwnd_on_current_thread() -> Option<isize> {
        None
    }

    pub fn apply_window_icon_to_gpui_hwnd(_gpui_hwnd: isize) -> bool {
        false
    }

    pub fn set_window_always_on_top(_gpui_hwnd: isize, _on_top: bool) -> bool {
        false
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
    apply_window_icon_to_gpui_hwnd, discover_gpui_hwnd_on_current_thread,
    set_window_always_on_top, VideoHost,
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
        assert!(
            wait_until(Duration::from_millis(500), || unsafe {
                let host_top = (GetWindowLongW(host_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
                let vid_top = (GetWindowLongW(vid_hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST) != 0;
                !host_top && !vid_top && is_hwnd_behind(host_hwnd, vid_hwnd)
            }),
            "both host and behind-HUD video host must leave topmost band cleanly"
        );

        video_host.shutdown();
        unsafe {
            DestroyWindow(host_hwnd);
        }
    }
}
