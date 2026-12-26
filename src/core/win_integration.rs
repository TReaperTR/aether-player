//! Pure Win32 OS integration: HKCU `stremio://` protocol handler, single-instance
//! named Mutex + `HWND_MESSAGE` `WM_COPYDATA` IPC, and pure COM Desktop / Start Menu
//! `.lnk` shortcut creation.
//!
//! Zero external crates, zero UAC elevation, zero external shell process spawns,
//! and clean no-op stubs under `#[cfg(not(target_os = "windows"))]`.

use std::path::{Path, PathBuf};

use anyhow::Result;

/// Maximum accepted byte length for incoming `stremio://` / addon manifest deep links.
pub const MAX_DEEP_LINK_LEN: usize = 4096;

/// Maximum accepted byte length for a `WM_COPYDATA` single-instance IPC payload.
pub const MAX_IPC_PAYLOAD_BYTES: usize = 8192;

/// `COPYDATASTRUCT::dwData` tag for forwarding a deep link (`stremio://` or manifest URL).
pub const IPC_MAGIC_DEEP_LINK: usize = 0xAE74_0001;

/// `COPYDATASTRUCT::dwData` tag for activating/focusing the running instance window.
pub const IPC_MAGIC_ACTIVATE: usize = 0xAE74_0002;

/// Registration status of the per-user `HKCU\Software\Classes\stremio` URL protocol handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolHandlerStatus {
    RegisteredToSelf,
    RegisteredToOther(String),
    NotRegistered,
}

/// Validated target parsed from an incoming `stremio://` deep link or addon manifest URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLinkTarget {
    AddonManifest(String),
    Detail { media_type: String, id: String },
}

/// Command delivered from a secondary launch into the primary running instance over IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcCommand {
    InstallAddon(String),
    OpenDetail { media_type: String, id: String },
    Activate,
}

/// Presence snapshot for Desktop and Start Menu `.lnk` shortcuts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShortcutStatus {
    pub desktop_exists: bool,
    pub start_menu_exists: bool,
}

/// Parses and validates an incoming `stremio://` deep link or HTTP(S) addon manifest URL.
///
/// - Enforces `raw.len() <= 4096` and rejects all control characters and inner whitespace.
/// - Recognizes `stremio:///detail/<type>/<id>` and `stremio://detail/<type>/<id>`.
/// - Otherwise normalizes via [`crate::api::stremio::normalize_manifest_url`] and validates
///   an `http://` or `https://` URL whose path ends with `/manifest.json`.
pub fn parse_stremio_deep_link(raw: &str) -> Option<DeepLinkTarget> {
    if raw.is_empty() || raw.len() > MAX_DEEP_LINK_LEN {
        return None;
    }
    if raw.chars().any(char::is_control) {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_DEEP_LINK_LEN {
        return None;
    }
    if trimmed.chars().any(char::is_whitespace) {
        return None;
    }

    // Check `stremio://` prefix safely without slicing on non-ASCII char boundaries.
    if trimmed
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("stremio://"))
    {
        let rest = &trimmed[10..];
        let after_leading_slash = rest.strip_prefix('/').unwrap_or(rest);

        // Detail deep links: `stremio:///detail/<type>/<id>` or `stremio://detail/<type>/<id>`.
        if after_leading_slash
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("detail/"))
        {
            let tail = &after_leading_slash[7..];
            let path_only = tail.split(['?', '#']).next().unwrap_or("");
            let mut segments = path_only.split('/');
            let raw_type = segments.next()?.trim();
            let raw_id = segments.next()?.trim();

            if raw_type.is_empty()
                || raw_type.len() > 32
                || !raw_type
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                return None;
            }

            let decoded_id = urlencoding::decode(raw_id).ok()?;
            let clean_id = decoded_id.trim();
            if clean_id.is_empty()
                || clean_id.len() > 128
                || !clean_id.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b':' | b'-' | b'_' | b'.')
                })
            {
                return None;
            }

            return Some(DeepLinkTarget::Detail {
                media_type: raw_type.to_ascii_lowercase(),
                id: clean_id.to_string(),
            });
        }

        // Handle double-scheme deep links such as `stremio://https://host/manifest.json`.
        let candidate_for_norm = if rest
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("https://"))
            || rest
                .get(..7)
                .is_some_and(|p| p.eq_ignore_ascii_case("http://"))
        {
            rest
        } else {
            trimmed
        };
        return validate_manifest_deep_link(candidate_for_norm);
    }

    validate_manifest_deep_link(trimmed)
}

fn validate_manifest_deep_link(candidate: &str) -> Option<DeepLinkTarget> {
    let normalized = crate::api::stremio::normalize_manifest_url(candidate)?;
    if normalized.len() > MAX_DEEP_LINK_LEN || normalized.chars().any(char::is_control) {
        return None;
    }

    let parsed = url::Url::parse(&normalized).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }

    let host = parsed.host_str()?;
    if host.is_empty() {
        return None;
    }
    let valid_host = host.eq_ignore_ascii_case("localhost")
        || host.contains('.')
        || (host.starts_with('[') && host.ends_with(']'));
    if !valid_host {
        return None;
    }

    let path_lower = parsed.path().to_ascii_lowercase();
    if !path_lower.ends_with("/manifest.json") {
        return None;
    }

    Some(DeepLinkTarget::AddonManifest(normalized))
}

/// Parses an addon install / `stremio://` deep-link CLI argument in all 3 supported forms:
/// - `--install-addon <url>`
/// - `--install-addon=<url>`
/// - bare positional `stremio://...`
pub fn parse_install_addon_arg<I, S>(args: I) -> Option<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let raw = arg.as_ref();
        if raw.chars().any(char::is_control) {
            continue;
        }
        let s = raw.trim();
        if let Some(val) = s.strip_prefix("--install-addon=") {
            let clean = val.trim();
            if !clean.is_empty()
                && clean.len() <= MAX_DEEP_LINK_LEN
                && !clean.chars().any(char::is_control)
            {
                return Some(clean.to_string());
            }
        } else if s == "--install-addon" {
            if let Some(next) = iter.next() {
                let next_raw = next.as_ref();
                let clean = next_raw.trim();
                if !clean.is_empty()
                    && !clean.starts_with("--")
                    && clean.len() <= MAX_DEEP_LINK_LEN
                    && !next_raw.chars().any(char::is_control)
                {
                    return Some(clean.to_string());
                }
            }
        } else if s
            .get(..10)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("stremio://"))
            && s.len() <= MAX_DEEP_LINK_LEN
        {
            return Some(s.to_string());
        }
    }
    None
}

/// Decodes an incoming `WM_COPYDATA` payload into an [`IpcCommand`].
pub(crate) fn decode_ipc_payload(dw_data: usize, bytes: &[u8]) -> Option<IpcCommand> {
    match dw_data {
        IPC_MAGIC_DEEP_LINK => {
            if bytes.is_empty() || bytes.len() > MAX_IPC_PAYLOAD_BYTES {
                return None;
            }
            let text = std::str::from_utf8(bytes).ok()?;
            match parse_stremio_deep_link(text) {
                Some(DeepLinkTarget::AddonManifest(url)) => Some(IpcCommand::InstallAddon(url)),
                Some(DeepLinkTarget::Detail { media_type, id }) => {
                    Some(IpcCommand::OpenDetail { media_type, id })
                }
                None => Some(IpcCommand::Activate),
            }
        }
        IPC_MAGIC_ACTIVATE => Some(IpcCommand::Activate),
        _ => None,
    }
}

/// Strips Windows extended-length verbatim path prefixes (`\\?\` / `\\?\UNC\`) so paths
/// written to HKCU registry commands and `.lnk` shortcuts are standard Shell-compatible paths.
pub(crate) fn normalize_win32_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc_rest) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc_rest}"))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

/// Extracts the executable path token from a Windows shell `open\command` registry string.
pub(crate) fn extract_command_executable(command: &str) -> Option<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_quote) = trimmed.strip_prefix('"') {
        let end = after_quote.find('"')?;
        let exe = after_quote[..end].trim();
        return (!exe.is_empty()).then(|| exe.to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(exe_idx) = lower.find(".exe") {
        let end = exe_idx + 4;
        if trimmed.is_char_boundary(end) {
            let exe = trimmed[..end].trim();
            if !exe.is_empty() {
                return Some(exe.to_string());
            }
        }
    }
    let token = trimmed.split_whitespace().next()?;
    (!token.is_empty()).then(|| token.to_string())
}

fn normalized_path_compare_key(path: &Path) -> String {
    normalize_win32_path(path)
        .to_string_lossy()
        .trim()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

fn paths_match_case_insensitive(a: &Path, b: &Path) -> bool {
    if normalized_path_compare_key(a) == normalized_path_compare_key(b) {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => normalized_path_compare_key(&ca) == normalized_path_compare_key(&cb),
        _ => false,
    }
}

fn command_points_to_aether(command: &str, current_exe: Option<&Path>) -> bool {
    let Some(exe) = extract_command_executable(command) else {
        return false;
    };
    let exe_path = Path::new(&exe);
    if let Some(cur) = current_exe {
        if paths_match_case_insensitive(exe_path, cur) {
            return true;
        }
    }
    exe_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("aether-gpui.exe"))
}

/// Classifies an HKCU `stremio\shell\open\command` value against the running executable.
pub(crate) fn classify_protocol_command(
    command: Option<&str>,
    current_exe: Option<&Path>,
) -> ProtocolHandlerStatus {
    let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) else {
        return ProtocolHandlerStatus::NotRegistered;
    };
    if let (Some(exe), Some(cur)) = (extract_command_executable(cmd), current_exe) {
        if paths_match_case_insensitive(Path::new(&exe), cur) {
            return ProtocolHandlerStatus::RegisteredToSelf;
        }
    }
    ProtocolHandlerStatus::RegisteredToOther(cmd.to_string())
}

/// Safety guard for `unregister_stremio_protocol`: returns `true` ONLY when the registered
/// `stremio://` key belongs to AetherPlayer and NEVER when another app (such as Stremio Desktop)
/// owns `shell\open\command`.
pub(crate) fn is_safe_to_unregister_protocol(
    managed_marker: Option<&str>,
    command: Option<&str>,
    current_exe: Option<&Path>,
) -> bool {
    if let Some(cmd) = command.map(str::trim).filter(|s| !s.is_empty()) {
        return command_points_to_aether(cmd, current_exe);
    }
    managed_marker.map(str::trim) == Some("1")
}

/// Inspects `HKCU\Software\Classes\stremio\shell\open\command` without mutating the registry.
pub fn inspect_stremio_protocol() -> ProtocolHandlerStatus {
    platform::inspect_stremio_protocol()
}

/// Registers `stremio://` under `HKEY_CURRENT_USER\Software\Classes\stremio` (zero UAC).
pub fn register_stremio_protocol() -> Result<()> {
    platform::register_stremio_protocol()
}

/// Safely removes `HKEY_CURRENT_USER\Software\Classes\stremio` ONLY if owned by AetherPlayer.
pub fn unregister_stremio_protocol() -> Result<()> {
    platform::unregister_stremio_protocol()
}

/// Acquires the single-instance named Mutex or forwards `deep_link` / focus to the running
/// instance via `HWND_MESSAGE` + `WM_COPYDATA`.
///
/// Returns `None` ONLY when a running instance cleanly accepted the forwarded `WM_COPYDATA`
/// message (caller should exit immediately before Tokio/GPUI initialization).
pub fn acquire_single_instance_or_forward(
    deep_link: Option<&str>,
) -> Option<tokio::sync::mpsc::UnboundedReceiver<IpcCommand>> {
    platform::acquire_single_instance_or_forward(deep_link)
}

/// Releases the held single-instance Mutex and closes the IPC message window (idempotent).
/// Call right before self-update relaunch so the new process never forwards to an exiting process.
pub fn release_single_instance_mutex() {
    platform::release_single_instance_mutex()
}

/// Restores a minimized window (`SW_RESTORE`) and brings `hwnd` to the foreground.
pub fn bring_hwnd_to_foreground(hwnd: isize) {
    platform::bring_hwnd_to_foreground(hwnd)
}

/// Inspects whether the Desktop and Start Menu `AetherPlayer.lnk` shortcuts currently exist.
pub fn inspect_shortcuts_status() -> ShortcutStatus {
    platform::inspect_shortcuts_status()
}

/// Creates a Windows `.lnk` shortcut at `shortcut_path` using pure COM `IShellLinkW` + `IPersistFile`.
pub fn create_shortcut_at_path(
    shortcut_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<()> {
    platform::create_shortcut_at_path(shortcut_path, target_exe, working_dir, description)
}

/// Creates both Desktop and Start Menu Programs `AetherPlayer.lnk` shortcuts via pure COM.
pub fn create_desktop_and_start_menu_shortcuts() -> Result<ShortcutStatus> {
    platform::create_desktop_and_start_menu_shortcuts()
}

/// Returns the free bytes available to the calling user on the volume hosting `path`
/// by walking up to the first existing directory ancestor and calling Win32 `GetDiskFreeSpaceExW`.
/// Returns `None` on non-Windows platforms or if the volume cannot be queried.
pub fn disk_free_space_bytes(path: &Path) -> Option<u64> {
    platform::disk_free_space_bytes(path)
}

/// Opens the native Windows COM `IFileOpenDialog` (`FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST`)
/// on a dedicated STA thread and delivers the chosen folder path via a `tokio::sync::oneshot` channel.
///
/// Returns `None` immediately if another folder picker dialog is already open (re-entrancy guard)
/// or on non-Windows platforms.
pub fn pick_folder_dialog_async(
    owner_hwnd: isize,
    title: &str,
) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
    platform::pick_folder_dialog_async(owner_hwnd, title)
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{
        classify_protocol_command, decode_ipc_payload, is_safe_to_unregister_protocol,
        normalize_win32_path, IpcCommand, ProtocolHandlerStatus, ShortcutStatus,
        IPC_MAGIC_ACTIVATE, IPC_MAGIC_DEEP_LINK, MAX_IPC_PAYLOAD_BYTES,
    };
    use std::ffi::{c_void, OsStr, OsString};
    use std::mem::{size_of, zeroed};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::sync::OnceLock;
    use std::thread;
    use std::time::Duration;

    use anyhow::{anyhow, bail, Context, Result};
    use parking_lot::Mutex;

    type HWND = *mut c_void;
    type HINSTANCE = *mut c_void;
    type HBRUSH = *mut c_void;
    type HICON = *mut c_void;
    type HCURSOR = *mut c_void;
    type HMENU = *mut c_void;
    type HANDLE = *mut c_void;
    type HKEY = *mut c_void;
    type WPARAM = usize;
    type LPARAM = isize;
    type LRESULT = isize;
    type BOOL = i32;
    type UINT = u32;
    type DWORD = u32;
    type ATOM = u16;
    type HRESULT = i32;
    type LSTATUS = i32;

    // HKCU predefined root handle: sign-extended `(LONG)0x80000001` per winreg.h / windows-0.57.0.
    const HKEY_CURRENT_USER: HKEY = (-2147483647i32 as isize) as HKEY;

    const KEY_QUERY_VALUE: DWORD = 0x0001;
    const KEY_WRITE: DWORD = 0x0002_0006;
    const REG_OPTION_NON_VOLATILE: DWORD = 0;
    const REG_SZ: DWORD = 1;
    const REG_EXPAND_SZ: DWORD = 2;

    const ERROR_SUCCESS: LSTATUS = 0;
    const ERROR_FILE_NOT_FOUND: LSTATUS = 2;
    const ERROR_ALREADY_EXISTS: DWORD = 183;
    const ERROR_CLASS_ALREADY_EXISTS: DWORD = 1410;

    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNE_UPDATEDIR: i32 = 0x0000_1000;
    const SHCNF_IDLIST: UINT = 0x0000;
    const SHCNF_PATHW: UINT = 0x0005;

    const HWND_MESSAGE: HWND = (-3isize) as HWND;
    const WM_DESTROY: UINT = 0x0002;
    const WM_CLOSE: UINT = 0x0010;
    const WM_COPYDATA: UINT = 0x004A;
    const SMTO_ABORTIFHUNG: UINT = 0x0002;
    const SW_RESTORE: i32 = 9;
    const MSGFLT_ALLOW: DWORD = 1;

    const COINIT_APARTMENTTHREADED: DWORD = 0x2;
    const COINIT_DISABLE_OLE1DDE: DWORD = 0x4;
    const CLSCTX_INPROC_SERVER: DWORD = 1;
    const S_OK: HRESULT = 0;
    const S_FALSE: HRESULT = 1;
    const RPC_E_CHANGED_MODE: HRESULT = 0x8001_0106u32 as i32;

    const FOS_PICKFOLDERS: DWORD = 0x0000_0020;
    const FOS_FORCEFILESYSTEM: DWORD = 0x0000_0040;
    const FOS_PATHMUSTEXIST: DWORD = 0x0000_0800;
    const SIGDN_FILESYSPATH: i32 = 0x8005_8000u32 as i32;

    const PROTOCOL_ROOT_SUBKEY: &str = r"Software\Classes\stremio";
    const PROTOCOL_ICON_SUBKEY: &str = r"Software\Classes\stremio\DefaultIcon";
    const PROTOCOL_CMD_SUBKEY: &str = r"Software\Classes\stremio\shell\open\command";
    const PROTOCOL_MANAGED_VALUE: &str = "AetherPlayerManaged";

    const SINGLE_INSTANCE_MUTEX_NAME: &str = r"Local\AetherPlayer_SingleInstance_v1";
    const IPC_WINDOW_CLASS_NAME: &str = "AetherPlayerSingleInstanceIPC";

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct GUID {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // CLSID_ShellLink {00021401-0000-0000-C000-000000000046}
    const CLSID_SHELL_LINK: GUID = GUID {
        data1: 0x0002_1401,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    // IID_IShellLinkW {000214F9-0000-0000-C000-000000000046}
    const IID_ISHELL_LINK_W: GUID = GUID {
        data1: 0x0002_14F9,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    // IID_IPersistFile {0000010B-0000-0000-C000-000000000046}
    const IID_IPERSIST_FILE: GUID = GUID {
        data1: 0x0000_010B,
        data2: 0x0000,
        data3: 0x0000,
        data4: [0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46],
    };

    // FOLDERID_Programs {A77F5D77-2E2B-44C3-A6A2-ABA601054A51}
    const FOLDERID_PROGRAMS: GUID = GUID {
        data1: 0xA77F_5D77,
        data2: 0x2E2B,
        data3: 0x44C3,
        data4: [0xA6, 0xA2, 0xAB, 0xA6, 0x01, 0x05, 0x4A, 0x51],
    };

    // CLSID_FileOpenDialog {DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7}
    const CLSID_FILE_OPEN_DIALOG: GUID = GUID {
        data1: 0xDC1C_5A9C,
        data2: 0xE88A,
        data3: 0x4DDE,
        data4: [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
    };

    // IID_IFileOpenDialog {D57C7288-D4AD-4768-BE02-9D969532D960}
    const IID_IFILE_OPEN_DIALOG: GUID = GUID {
        data1: 0xD57C_7288,
        data2: 0xD4AD,
        data3: 0x4768,
        data4: [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
    };

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct POINT {
        x: i32,
        y: i32,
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

    #[repr(C)]
    struct COPYDATASTRUCT {
        dw_data: usize,
        cb_data: DWORD,
        lp_data: *mut c_void,
    }

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IShellLinkWVtbl {
        base: IUnknownVtbl,                                                    // #0..#2
        get_path: usize,                                                       // #3
        get_id_list: usize,                                                    // #4
        set_id_list: usize,                                                    // #5
        get_description: usize,                                                // #6
        set_description: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT, // #7
        get_working_directory: usize,                                          // #8
        set_working_directory: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT, // #9
        get_arguments: usize,                                                  // #10
        set_arguments: usize,                                                  // #11
        get_hotkey: usize,                                                     // #12
        set_hotkey: usize,                                                     // #13
        get_show_cmd: usize,                                                   // #14
        set_show_cmd: usize,                                                   // #15
        get_icon_location: usize,                                              // #16
        set_icon_location: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HRESULT, // #17
        set_relative_path: usize,                                              // #18
        resolve: usize,                                                        // #19
        set_path: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT, // #20
    }

    #[repr(C)]
    struct IPersistFileVtbl {
        base: IUnknownVtbl,                                                    // #0..#2
        get_class_id: usize,                                                   // #3
        is_dirty: usize,                                                       // #4
        load: usize,                                                           // #5
        save: unsafe extern "system" fn(*mut c_void, *const u16, BOOL) -> HRESULT, // #6
        save_completed: usize,                                                 // #7
        get_cur_file: usize,                                                   // #8
    }

    #[repr(C)]
    struct IModalWindowVtbl {
        base: IUnknownVtbl,                                              // #0..#2
        show: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,   // #3
    }

    #[repr(C)]
    struct IFileDialogVtbl {
        base: IModalWindowVtbl,                                                        // #0..#3
        set_file_types: usize,                                                         // #4
        set_file_type_index: usize,                                                    // #5
        get_file_type_index: usize,                                                    // #6
        advise: usize,                                                                 // #7
        unadvise: usize,                                                               // #8
        set_options: unsafe extern "system" fn(*mut c_void, DWORD) -> HRESULT,         // #9
        get_options: unsafe extern "system" fn(*mut c_void, *mut DWORD) -> HRESULT,    // #10
        set_default_folder: usize,                                                     // #11
        set_folder: usize,                                                             // #12
        get_folder: usize,                                                             // #13
        get_current_selection: usize,                                                  // #14
        set_file_name: usize,                                                          // #15
        get_file_name: usize,                                                          // #16
        set_title: unsafe extern "system" fn(*mut c_void, *const u16) -> HRESULT,      // #17
        set_ok_button_label: usize,                                                    // #18
        set_file_name_label: usize,                                                    // #19
        get_result: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT, // #20
        add_place: usize,                                                              // #21
        set_default_extension: usize,                                                  // #22
        close: usize,                                                                  // #23
        set_client_guid: usize,                                                        // #24
        clear_client_data: usize,                                                      // #25
        set_filter: usize,                                                             // #26
    }

    #[repr(C)]
    struct IFileOpenDialogVtbl {
        base: IFileDialogVtbl,  // #0..#26
        get_results: usize,     // #27
        get_selected_items: usize, // #28
    }

    #[repr(C)]
    struct IShellItemVtbl {
        base: IUnknownVtbl,                                                              // #0..#2
        bind_to_handler: usize,                                                          // #3
        get_parent: usize,                                                               // #4
        get_display_name: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HRESULT, // #5
        get_attributes: usize,                                                           // #6
        compare: usize,                                                                  // #7
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> HINSTANCE;
        fn CreateMutexW(
            lp_mutex_attributes: *const c_void,
            b_initial_owner: BOOL,
            lp_name: *const u16,
        ) -> HANDLE;
        fn GetLastError() -> DWORD;
        fn CloseHandle(h_object: HANDLE) -> BOOL;
        fn GetDiskFreeSpaceExW(
            lp_directory_name: *const u16,
            lp_free_bytes_available_to_caller: *mut u64,
            lp_total_number_of_bytes: *mut u64,
            lp_total_number_of_free_bytes: *mut u64,
        ) -> BOOL;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn RegCreateKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            reserved: DWORD,
            lp_class: *mut u16,
            dw_options: DWORD,
            sam_desired: DWORD,
            lp_security_attributes: *const c_void,
            phk_result: *mut HKEY,
            lpdw_disposition: *mut DWORD,
        ) -> LSTATUS;
        fn RegOpenKeyExW(
            h_key: HKEY,
            lp_sub_key: *const u16,
            ul_options: DWORD,
            sam_desired: DWORD,
            phk_result: *mut HKEY,
        ) -> LSTATUS;
        fn RegSetValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            reserved: DWORD,
            dw_type: DWORD,
            lp_data: *const u8,
            cb_data: DWORD,
        ) -> LSTATUS;
        fn RegQueryValueExW(
            h_key: HKEY,
            lp_value_name: *const u16,
            lp_reserved: *mut DWORD,
            lp_type: *mut DWORD,
            lp_data: *mut u8,
            lpcb_data: *mut DWORD,
        ) -> LSTATUS;
        fn RegDeleteTreeW(h_key: HKEY, lp_sub_key: *const u16) -> LSTATUS;
        fn RegCloseKey(h_key: HKEY) -> LSTATUS;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(
            w_event_id: i32,
            u_flags: UINT,
            dw_item1: *const c_void,
            dw_item2: *const c_void,
        );
        fn SHGetKnownFolderPath(
            rfid: *const GUID,
            dw_flags: DWORD,
            h_token: HANDLE,
            ppsz_path: *mut *mut u16,
        ) -> HRESULT;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: DWORD) -> HRESULT;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const GUID,
            p_unk_outer: *mut c_void,
            dw_cls_context: DWORD,
            riid: *const GUID,
            ppv: *mut *mut c_void,
        ) -> HRESULT;
        fn CoTaskMemFree(pv: *mut c_void);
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
        fn FindWindowExW(
            hwnd_parent: HWND,
            hwnd_child_after: HWND,
            lpsz_class: *const u16,
            lpsz_window: *const u16,
        ) -> HWND;
        fn GetWindowThreadProcessId(hwnd: HWND, lpdw_process_id: *mut DWORD) -> DWORD;
        fn AllowSetForegroundWindow(dw_process_id: DWORD) -> BOOL;
        fn SendMessageTimeoutW(
            hwnd: HWND,
            msg: UINT,
            wparam: WPARAM,
            lparam: LPARAM,
            fu_flags: UINT,
            u_timeout: UINT,
            lpdw_result: *mut usize,
        ) -> LRESULT;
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
        fn IsWindow(hwnd: HWND) -> BOOL;
        fn IsIconic(hwnd: HWND) -> BOOL;
        fn ShowWindow(hwnd: HWND, n_cmd_show: i32) -> BOOL;
        fn SetForegroundWindow(hwnd: HWND) -> BOOL;
        fn ChangeWindowMessageFilterEx(
            hwnd: HWND,
            message: UINT,
            action: DWORD,
            p_change_filter_struct: *mut c_void,
        ) -> BOOL;
    }

    static SINGLE_INSTANCE_MUTEX: Mutex<Option<isize>> = Mutex::new(None);
    static IPC_WINDOW_HWND: AtomicIsize = AtomicIsize::new(0);
    static IPC_SENDER: OnceLock<Mutex<Option<tokio::sync::mpsc::UnboundedSender<IpcCommand>>>> =
        OnceLock::new();
    static FOLDER_PICKER_OPEN: AtomicBool = AtomicBool::new(false);

    struct RegKeyGuard(HKEY);

    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    struct ComInitGuard {
        should_uninit: bool,
    }

    impl Drop for ComInitGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct ComPtrGuard(*mut c_void);

    impl Drop for ComPtrGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let vtbl = *(self.0 as *const *const IUnknownVtbl);
                    ((*vtbl).release)(self.0);
                }
            }
        }
    }

    struct CoTaskMemGuard(*mut u16);

    impl Drop for CoTaskMemGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CoTaskMemFree(self.0 as *mut c_void);
                }
            }
        }
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn path_to_wide_nul(path: &Path) -> Vec<u16> {
        let os: &OsStr = path.as_os_str();
        os.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub(crate) fn read_hkcu_string(subkey: &str, value_name: Option<&str>) -> Option<String> {
        let subkey_w = to_wide_nul(subkey);
        let value_w = value_name.map(to_wide_nul);
        let value_ptr = value_w.as_ref().map_or(null(), |v| v.as_ptr());

        unsafe {
            let mut hkey: HKEY = null_mut();
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            );
            if status != ERROR_SUCCESS || hkey.is_null() {
                return None;
            }
            let _guard = RegKeyGuard(hkey);

            let mut val_type: DWORD = 0;
            let mut cb_data: DWORD = 0;
            let probe = RegQueryValueExW(
                hkey,
                value_ptr,
                null_mut(),
                &mut val_type,
                null_mut(),
                &mut cb_data,
            );
            if probe != ERROR_SUCCESS
                || (val_type != REG_SZ && val_type != REG_EXPAND_SZ)
                || cb_data == 0
                || cb_data > 65_536
            {
                return None;
            }

            let u16_len = (cb_data as usize).div_ceil(2) + 1;
            let mut buf = vec![0u16; u16_len];
            let mut buf_bytes = (buf.len() * size_of::<u16>()) as DWORD;
            let status = RegQueryValueExW(
                hkey,
                value_ptr,
                null_mut(),
                &mut val_type,
                buf.as_mut_ptr() as *mut u8,
                &mut buf_bytes,
            );
            if status != ERROR_SUCCESS {
                return None;
            }

            let mut units = (buf_bytes as usize / size_of::<u16>()).min(buf.len());
            while units > 0 && buf[units - 1] == 0 {
                units -= 1;
            }
            Some(String::from_utf16_lossy(&buf[..units]))
        }
    }

    pub(crate) fn write_hkcu_string(
        subkey: &str,
        value_name: Option<&str>,
        value: &str,
    ) -> Result<()> {
        let subkey_w = to_wide_nul(subkey);
        let value_w = value_name.map(to_wide_nul);
        let value_ptr = value_w.as_ref().map_or(null(), |v| v.as_ptr());
        let data_w = to_wide_nul(value);
        let cb_data = (data_w.len() * size_of::<u16>()) as DWORD;

        unsafe {
            let mut hkey: HKEY = null_mut();
            let mut disposition: DWORD = 0;
            let status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                null_mut(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                null(),
                &mut hkey,
                &mut disposition,
            );
            if status != ERROR_SUCCESS || hkey.is_null() {
                bail!("HKCU anahtarı oluşturulamadı ({subkey}): Win32 kodu {status}");
            }
            let _guard = RegKeyGuard(hkey);

            let status = RegSetValueExW(
                hkey,
                value_ptr,
                0,
                REG_SZ,
                data_w.as_ptr() as *const u8,
                cb_data,
            );
            if status != ERROR_SUCCESS {
                bail!("HKCU değeri yazılamadı ({subkey}): Win32 kodu {status}");
            }
        }
        Ok(())
    }

    pub(crate) fn delete_hkcu_tree(subkey: &str) -> Result<()> {
        let subkey_w = to_wide_nul(subkey);
        let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, subkey_w.as_ptr()) };
        if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            bail!("HKCU anahtarı silinemedi ({subkey}): Win32 kodu {status}")
        }
    }

    fn hkcu_key_exists(subkey: &str) -> bool {
        let subkey_w = to_wide_nul(subkey);
        unsafe {
            let mut hkey: HKEY = null_mut();
            let status = RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            );
            if status == ERROR_SUCCESS && !hkey.is_null() {
                let _guard = RegKeyGuard(hkey);
                true
            } else {
                false
            }
        }
    }

    pub fn inspect_stremio_protocol() -> ProtocolHandlerStatus {
        let command = read_hkcu_string(PROTOCOL_CMD_SUBKEY, None);
        let current_exe = std::env::current_exe().ok();
        classify_protocol_command(command.as_deref(), current_exe.as_deref())
    }

    pub fn register_stremio_protocol() -> Result<()> {
        let current_exe =
            std::env::current_exe().context("Çalışan uygulama yolu alınamadı")?;
        let clean_exe = normalize_win32_path(&current_exe);
        let exe_str = clean_exe.to_string_lossy();

        write_hkcu_string(PROTOCOL_ROOT_SUBKEY, None, "URL:Stremio Addon Protocol")?;
        write_hkcu_string(PROTOCOL_ROOT_SUBKEY, Some("URL Protocol"), "")?;
        write_hkcu_string(PROTOCOL_ROOT_SUBKEY, Some(PROTOCOL_MANAGED_VALUE), "1")?;
        write_hkcu_string(PROTOCOL_ICON_SUBKEY, None, &format!("\"{exe_str}\",0"))?;
        write_hkcu_string(
            PROTOCOL_CMD_SUBKEY,
            None,
            &format!("\"{exe_str}\" --install-addon \"%1\""),
        )?;

        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, null(), null());
        }
        Ok(())
    }

    pub fn unregister_stremio_protocol() -> Result<()> {
        if !hkcu_key_exists(PROTOCOL_ROOT_SUBKEY) {
            return Ok(());
        }
        let managed = read_hkcu_string(PROTOCOL_ROOT_SUBKEY, Some(PROTOCOL_MANAGED_VALUE));
        let command = read_hkcu_string(PROTOCOL_CMD_SUBKEY, None);
        let current_exe = std::env::current_exe().ok();

        if !is_safe_to_unregister_protocol(
            managed.as_deref(),
            command.as_deref(),
            current_exe.as_deref(),
        ) {
            bail!(
                "stremio:// protokolü başka bir uygulama tarafından yönetiliyor; güvenlik nedeniyle silinmedi"
            );
        }

        delete_hkcu_tree(PROTOCOL_ROOT_SUBKEY)?;
        unsafe {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, null(), null());
        }
        Ok(())
    }

    fn ipc_sender_slot(
    ) -> &'static Mutex<Option<tokio::sync::mpsc::UnboundedSender<IpcCommand>>> {
        IPC_SENDER.get_or_init(|| Mutex::new(None))
    }

    unsafe extern "system" fn ipc_window_proc(
        hwnd: HWND,
        msg: UINT,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_COPYDATA => {
                let handled = std::panic::catch_unwind(|| {
                    if lparam == 0 {
                        return 0isize;
                    }
                    let cds = &*(lparam as *const COPYDATASTRUCT);
                    let cmd = match cds.dw_data {
                        IPC_MAGIC_DEEP_LINK => {
                            let len = cds.cb_data as usize;
                            if len == 0 || len > MAX_IPC_PAYLOAD_BYTES || cds.lp_data.is_null() {
                                return 0isize;
                            }
                            // Synchronously copy payload before returning 1 to the sender.
                            let bytes =
                                std::slice::from_raw_parts(cds.lp_data as *const u8, len)
                                    .to_vec();
                            decode_ipc_payload(cds.dw_data, &bytes)
                        }
                        IPC_MAGIC_ACTIVATE => decode_ipc_payload(cds.dw_data, &[]),
                        _ => None,
                    };
                    if let Some(ipc_cmd) = cmd {
                        if let Some(tx) = ipc_sender_slot().lock().as_ref() {
                            let _ = tx.send(ipc_cmd);
                        }
                        1isize
                    } else {
                        0isize
                    }
                });
                handled.unwrap_or(0)
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub(crate) fn try_forward_to_running_instance(deep_link: Option<&str>) -> bool {
        let class_w = to_wide_nul(IPC_WINDOW_CLASS_NAME);
        let payload_bytes: Option<Vec<u8>> = deep_link
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= MAX_IPC_PAYLOAD_BYTES)
            .map(|s| s.as_bytes().to_vec());

        for attempt in 0..5 {
            let ipc_hwnd = unsafe {
                FindWindowExW(HWND_MESSAGE, null_mut(), class_w.as_ptr(), null())
            };
            if !ipc_hwnd.is_null() {
                unsafe {
                    let mut pid: DWORD = 0;
                    GetWindowThreadProcessId(ipc_hwnd, &mut pid);
                    if pid != 0 {
                        AllowSetForegroundWindow(pid);
                    }

                    let cds = if let Some(ref bytes) = payload_bytes {
                        COPYDATASTRUCT {
                            dw_data: IPC_MAGIC_DEEP_LINK,
                            cb_data: bytes.len() as DWORD,
                            lp_data: bytes.as_ptr() as *mut c_void,
                        }
                    } else {
                        COPYDATASTRUCT {
                            dw_data: IPC_MAGIC_ACTIVATE,
                            cb_data: 0,
                            lp_data: null_mut(),
                        }
                    };

                    let mut result: usize = 0;
                    let ok = SendMessageTimeoutW(
                        ipc_hwnd,
                        WM_COPYDATA,
                        0,
                        &cds as *const COPYDATASTRUCT as LPARAM,
                        SMTO_ABORTIFHUNG,
                        2000,
                        &mut result,
                    );
                    if ok != 0 && result == 1 {
                        return true;
                    }
                }
                break;
            }
            if attempt + 1 < 5 {
                thread::sleep(Duration::from_millis(100));
            }
        }
        false
    }

    fn spawn_ipc_message_window() {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<bool>();
        let spawned = thread::Builder::new()
            .name("aether-ipc-win".to_string())
            .spawn(move || unsafe {
                let h_instance = GetModuleHandleW(null());
                let class_w = to_wide_nul(IPC_WINDOW_CLASS_NAME);
                let wc = WNDCLASSEXW {
                    cb_size: size_of::<WNDCLASSEXW>() as UINT,
                    style: 0,
                    lpfn_wnd_proc: Some(ipc_window_proc),
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance,
                    h_icon: null_mut(),
                    h_cursor: null_mut(),
                    hbr_background: null_mut(),
                    lpsz_menu_name: null(),
                    lpsz_class_name: class_w.as_ptr(),
                    h_icon_sm: null_mut(),
                };
                let atom = RegisterClassExW(&wc);
                if atom == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    let _ = ready_tx.send(false);
                    return;
                }

                let hwnd = CreateWindowExW(
                    0,
                    class_w.as_ptr(),
                    class_w.as_ptr(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    h_instance,
                    null_mut(),
                );
                if hwnd.is_null() {
                    let _ = ready_tx.send(false);
                    return;
                }

                let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, null_mut());
                IPC_WINDOW_HWND.store(hwnd as isize, Ordering::Release);
                let _ = ready_tx.send(true);

                let mut msg: MSG = zeroed();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = IPC_WINDOW_HWND.compare_exchange(
                    hwnd as isize,
                    0,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                );
            });

        if spawned.is_ok() {
            let _ = ready_rx.recv_timeout(Duration::from_millis(500));
        }
    }

    pub fn acquire_single_instance_or_forward(
        deep_link: Option<&str>,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<IpcCommand>> {
        let mutex_name_w = to_wide_nul(SINGLE_INSTANCE_MUTEX_NAME);
        let (handle, already_exists) = unsafe {
            let h = CreateMutexW(null(), 0, mutex_name_w.as_ptr());
            let err = GetLastError();
            (h, !h.is_null() && err == ERROR_ALREADY_EXISTS)
        };

        if already_exists {
            if try_forward_to_running_instance(deep_link) {
                unsafe {
                    CloseHandle(handle);
                }
                return None;
            }
            // Stale/zombie mutex without a responsive IPC window: fall through and start normally.
        }

        if !handle.is_null() {
            let mut slot = SINGLE_INSTANCE_MUTEX.lock();
            if let Some(prev) = slot.replace(handle as isize) {
                if prev != 0 && prev != handle as isize {
                    unsafe {
                        CloseHandle(prev as HANDLE);
                    }
                }
            }
        }

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        *ipc_sender_slot().lock() = Some(tx);
        spawn_ipc_message_window();
        Some(rx)
    }

    pub fn release_single_instance_mutex() {
        let prev_hwnd = IPC_WINDOW_HWND.swap(0, Ordering::AcqRel);
        if prev_hwnd != 0 {
            unsafe {
                let h = prev_hwnd as HWND;
                if IsWindow(h) != 0 {
                    PostMessageW(h, WM_CLOSE, 0, 0);
                }
            }
        }
        *ipc_sender_slot().lock() = None;

        if let Some(handle) = SINGLE_INSTANCE_MUTEX.lock().take() {
            if handle != 0 {
                unsafe {
                    CloseHandle(handle as HANDLE);
                }
            }
        }
    }

    pub fn bring_hwnd_to_foreground(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let h = hwnd as HWND;
            if IsWindow(h) == 0 {
                return;
            }
            if IsIconic(h) != 0 {
                ShowWindow(h, SW_RESTORE);
            }
            SetForegroundWindow(h);
        }
    }

    fn known_folder_programs_dir() -> Option<PathBuf> {
        unsafe {
            let mut raw_path: *mut u16 = null_mut();
            let hr = SHGetKnownFolderPath(&FOLDERID_PROGRAMS, 0, null_mut(), &mut raw_path);
            if hr >= 0 && !raw_path.is_null() {
                let _guard = CoTaskMemGuard(raw_path);
                let mut len = 0usize;
                while *raw_path.add(len) != 0 && len < 32_768 {
                    len += 1;
                }
                if len > 0 {
                    let slice = std::slice::from_raw_parts(raw_path, len);
                    return Some(PathBuf::from(OsString::from_wide(slice)));
                }
            }
        }

        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(dirs::config_dir)
            .map(|roaming| {
                roaming
                    .join("Microsoft")
                    .join("Windows")
                    .join("Start Menu")
                    .join("Programs")
            })
    }

    fn desktop_shortcut_path() -> Option<PathBuf> {
        dirs::desktop_dir().map(|d| d.join("AetherPlayer.lnk"))
    }

    fn start_menu_shortcut_path() -> Option<PathBuf> {
        known_folder_programs_dir().map(|d| d.join("AetherPlayer.lnk"))
    }

    pub fn inspect_shortcuts_status() -> ShortcutStatus {
        ShortcutStatus {
            desktop_exists: desktop_shortcut_path().is_some_and(|p| p.is_file()),
            start_menu_exists: start_menu_shortcut_path().is_some_and(|p| p.is_file()),
        }
    }

    pub fn create_shortcut_at_path(
        shortcut_path: &Path,
        target_exe: &Path,
        working_dir: &Path,
        description: &str,
    ) -> Result<()> {
        let shortcut_clean = normalize_win32_path(shortcut_path);
        let target_clean = normalize_win32_path(target_exe);
        let workdir_clean = normalize_win32_path(working_dir);
        let desc_owned = description.to_string();

        if let Some(parent) = shortcut_clean.parent() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("Kısayol klasörü oluşturulamadı: {}", parent.display())
            })?;
        }

        // Execute COM shell-link calls on a dedicated STA thread so COM apartment mode
        // never conflicts with GPUI or Tokio worker threads.
        let handle = thread::Builder::new()
            .name("aether-com-lnk".to_string())
            .spawn(move || -> Result<()> {
                unsafe {
                    let hr_init = CoInitializeEx(
                        null_mut(),
                        COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                    );
                    let _com_guard = match hr_init {
                        S_OK | S_FALSE => ComInitGuard {
                            should_uninit: true,
                        },
                        RPC_E_CHANGED_MODE => ComInitGuard {
                            should_uninit: false,
                        },
                        err => bail!("COM başlatılamadı (HRESULT 0x{:08X})", err as u32),
                    };

                    let mut link_raw: *mut c_void = null_mut();
                    let hr_create = CoCreateInstance(
                        &CLSID_SHELL_LINK,
                        null_mut(),
                        CLSCTX_INPROC_SERVER,
                        &IID_ISHELL_LINK_W,
                        &mut link_raw,
                    );
                    if hr_create < 0 || link_raw.is_null() {
                        bail!(
                            "IShellLinkW oluşturulamadı (HRESULT 0x{:08X})",
                            hr_create as u32
                        );
                    }
                    let _link_guard = ComPtrGuard(link_raw);
                    let link_vtbl = *(link_raw as *const *const IShellLinkWVtbl);

                    let target_w = path_to_wide_nul(&target_clean);
                    let workdir_w = path_to_wide_nul(&workdir_clean);
                    let desc_w = to_wide_nul(&desc_owned);
                    let shortcut_w = path_to_wide_nul(&shortcut_clean);

                    let hr_path = ((*link_vtbl).set_path)(link_raw, target_w.as_ptr());
                    if hr_path < 0 {
                        bail!(
                            "IShellLinkW::SetPath başarısız (HRESULT 0x{:08X})",
                            hr_path as u32
                        );
                    }

                    let hr_dir =
                        ((*link_vtbl).set_working_directory)(link_raw, workdir_w.as_ptr());
                    if hr_dir < 0 {
                        bail!(
                            "IShellLinkW::SetWorkingDirectory başarısız (HRESULT 0x{:08X})",
                            hr_dir as u32
                        );
                    }

                    let hr_desc = ((*link_vtbl).set_description)(link_raw, desc_w.as_ptr());
                    if hr_desc < 0 {
                        bail!(
                            "IShellLinkW::SetDescription başarısız (HRESULT 0x{:08X})",
                            hr_desc as u32
                        );
                    }

                    let hr_icon =
                        ((*link_vtbl).set_icon_location)(link_raw, target_w.as_ptr(), 0);
                    if hr_icon < 0 {
                        bail!(
                            "IShellLinkW::SetIconLocation başarısız (HRESULT 0x{:08X})",
                            hr_icon as u32
                        );
                    }

                    let mut persist_raw: *mut c_void = null_mut();
                    let hr_qi = ((*link_vtbl).base.query_interface)(
                        link_raw,
                        &IID_IPERSIST_FILE,
                        &mut persist_raw,
                    );
                    if hr_qi < 0 || persist_raw.is_null() {
                        bail!(
                            "IPersistFile sorgulanamadı (HRESULT 0x{:08X})",
                            hr_qi as u32
                        );
                    }
                    let _persist_guard = ComPtrGuard(persist_raw);
                    let persist_vtbl = *(persist_raw as *const *const IPersistFileVtbl);

                    let hr_save = ((*persist_vtbl).save)(persist_raw, shortcut_w.as_ptr(), 1);
                    if hr_save < 0 {
                        bail!(
                            "IPersistFile::Save başarısız (HRESULT 0x{:08X})",
                            hr_save as u32
                        );
                    }

                    // Release COM pointers explicitly before `CoUninitialize`.
                    drop(_persist_guard);
                    drop(_link_guard);
                    drop(_com_guard);

                    if let Some(parent) = shortcut_clean.parent() {
                        let parent_w = path_to_wide_nul(parent);
                        SHChangeNotify(
                            SHCNE_UPDATEDIR,
                            SHCNF_PATHW,
                            parent_w.as_ptr() as *const c_void,
                            null(),
                        );
                    }
                    Ok(())
                }
            })
            .context("COM kısayol iş parçacığı başlatılamadı")?;

        handle
            .join()
            .map_err(|_| anyhow!("COM kısayol iş parçacığı beklenmedik şekilde sonlandı"))?
    }

    pub fn create_desktop_and_start_menu_shortcuts() -> Result<ShortcutStatus> {
        let exe_path = std::env::current_exe().context("Çalışan uygulama yolu alınamadı")?;
        let clean_exe = normalize_win32_path(&exe_path);
        let working_dir = clean_exe
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let description = "AetherPlayer — Native Stremio Desktop Client";

        let desktop = desktop_shortcut_path();
        let start_menu = start_menu_shortcut_path();
        if desktop.is_none() && start_menu.is_none() {
            bail!("Masaüstü veya Başlat Menüsü klasörü bulunamadı");
        }

        let mut errors: Vec<String> = Vec::new();
        if let Some(ref desktop_lnk) = desktop {
            if let Err(err) =
                create_shortcut_at_path(desktop_lnk, &clean_exe, &working_dir, description)
            {
                errors.push(format!("Masaüstü: {err}"));
            }
        }
        if let Some(ref start_lnk) = start_menu {
            if let Err(err) =
                create_shortcut_at_path(start_lnk, &clean_exe, &working_dir, description)
            {
                errors.push(format!("Başlat Menüsü: {err}"));
            }
        }

        if !errors.is_empty() {
            bail!("Kısayol oluşturulamadı ({})", errors.join("; "));
        }
        Ok(inspect_shortcuts_status())
    }

    fn first_existing_dir(path: &Path) -> Option<PathBuf> {
        let clean = normalize_win32_path(path);
        let resolved = if clean.is_relative() {
            std::env::current_dir()
                .map(|cwd| cwd.join(&clean))
                .unwrap_or(clean)
        } else {
            clean
        };
        let mut current: Option<&Path> = Some(resolved.as_path());
        while let Some(p) = current {
            if p.is_dir() {
                return Some(p.to_path_buf());
            }
            current = p.parent();
        }
        None
    }

    pub fn disk_free_space_bytes(path: &Path) -> Option<u64> {
        let existing_dir = first_existing_dir(path)?;
        let dir_w = path_to_wide_nul(&existing_dir);
        let mut free_available: u64 = 0;
        let mut total_bytes: u64 = 0;
        let mut total_free: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                dir_w.as_ptr(),
                &mut free_available,
                &mut total_bytes,
                &mut total_free,
            )
        };
        (ok != 0).then_some(free_available)
    }

    struct FolderPickerBusyGuard;

    impl Drop for FolderPickerBusyGuard {
        fn drop(&mut self) {
            FOLDER_PICKER_OPEN.store(false, Ordering::Release);
        }
    }

    pub fn pick_folder_dialog_async(
        owner_hwnd: isize,
        title: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
        if FOLDER_PICKER_OPEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }

        let busy_guard = FolderPickerBusyGuard;
        let title_owned = title.trim().to_string();
        let (tx, rx) = tokio::sync::oneshot::channel();

        let spawned = thread::Builder::new()
            .name("aether-folder-picker".to_string())
            .spawn(move || {
                let selected = unsafe {
                    let hr_init = CoInitializeEx(
                        null_mut(),
                        COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                    );
                    let com_guard = match hr_init {
                        S_OK | S_FALSE => Some(ComInitGuard {
                            should_uninit: true,
                        }),
                        RPC_E_CHANGED_MODE => Some(ComInitGuard {
                            should_uninit: false,
                        }),
                        _ => None,
                    };

                    let picked = if com_guard.is_some() {
                        let mut dialog_raw: *mut c_void = null_mut();
                        let hr_create = CoCreateInstance(
                            &CLSID_FILE_OPEN_DIALOG,
                            null_mut(),
                            CLSCTX_INPROC_SERVER,
                            &IID_IFILE_OPEN_DIALOG,
                            &mut dialog_raw,
                        );
                        if hr_create >= 0 && !dialog_raw.is_null() {
                            let dialog_guard = ComPtrGuard(dialog_raw);
                            let dialog_vtbl =
                                *(dialog_raw as *const *const IFileOpenDialogVtbl);

                            let mut opts: DWORD = 0;
                            let _ = ((*dialog_vtbl).base.get_options)(dialog_raw, &mut opts);
                            opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
                            let _ = ((*dialog_vtbl).base.set_options)(dialog_raw, opts);

                            if !title_owned.is_empty() {
                                let title_w = to_wide_nul(&title_owned);
                                let _ =
                                    ((*dialog_vtbl).base.set_title)(dialog_raw, title_w.as_ptr());
                            }

                            let owner = if owner_hwnd != 0 && IsWindow(owner_hwnd as HWND) != 0 {
                                owner_hwnd as HWND
                            } else {
                                null_mut()
                            };

                            let hr_show = ((*dialog_vtbl).base.base.show)(dialog_raw, owner);
                            let path_out = if hr_show >= 0 {
                                let mut item_raw: *mut c_void = null_mut();
                                let hr_res = ((*dialog_vtbl).base.get_result)(
                                    dialog_raw,
                                    &mut item_raw,
                                );
                                if hr_res >= 0 && !item_raw.is_null() {
                                    let item_guard = ComPtrGuard(item_raw);
                                    let item_vtbl = *(item_raw as *const *const IShellItemVtbl);
                                    let mut raw_path: *mut u16 = null_mut();
                                    let hr_name = ((*item_vtbl).get_display_name)(
                                        item_raw,
                                        SIGDN_FILESYSPATH,
                                        &mut raw_path,
                                    );
                                    let out = if hr_name >= 0 && !raw_path.is_null() {
                                        let mem_guard = CoTaskMemGuard(raw_path);
                                        let mut len = 0usize;
                                        while *raw_path.add(len) != 0 && len < 32_768 {
                                            len += 1;
                                        }
                                        let parsed = if len > 0 {
                                            let slice = std::slice::from_raw_parts(raw_path, len);
                                            Some(normalize_win32_path(&PathBuf::from(
                                                OsString::from_wide(slice),
                                            )))
                                        } else {
                                            None
                                        };
                                        drop(mem_guard);
                                        parsed
                                    } else {
                                        None
                                    };
                                    drop(item_guard);
                                    out
                                } else {
                                    None
                                }
                            } else {
                                None
                            };

                            drop(dialog_guard);
                            path_out
                        } else {
                            None
                        }
                    } else {
                        None
                    };

                    drop(com_guard);
                    picked
                };

                // Release re-entrancy guard before notifying receiver so subsequent opens never race.
                drop(busy_guard);
                let _ = tx.send(selected);
            });

        if spawned.is_err() {
            return None;
        }
        Some(rx)
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use super::{IpcCommand, ProtocolHandlerStatus, ShortcutStatus};
    use anyhow::{anyhow, Result};
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    static STUB_IPC_SENDER: OnceLock<tokio::sync::mpsc::UnboundedSender<IpcCommand>> =
        OnceLock::new();

    pub fn inspect_stremio_protocol() -> ProtocolHandlerStatus {
        ProtocolHandlerStatus::NotRegistered
    }

    pub fn register_stremio_protocol() -> Result<()> {
        Err(anyhow!(
            "stremio:// protokol kaydı yalnızca Windows üzerinde desteklenir"
        ))
    }

    pub fn unregister_stremio_protocol() -> Result<()> {
        Ok(())
    }

    pub fn acquire_single_instance_or_forward(
        _deep_link: Option<&str>,
    ) -> Option<tokio::sync::mpsc::UnboundedReceiver<IpcCommand>> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let _ = STUB_IPC_SENDER.set(tx);
        Some(rx)
    }

    pub fn release_single_instance_mutex() {}

    pub fn bring_hwnd_to_foreground(_hwnd: isize) {}

    pub fn inspect_shortcuts_status() -> ShortcutStatus {
        ShortcutStatus::default()
    }

    pub fn create_shortcut_at_path(
        _shortcut_path: &Path,
        _target_exe: &Path,
        _working_dir: &Path,
        _description: &str,
    ) -> Result<()> {
        Err(anyhow!(
            "COM kısayol oluşturma yalnızca Windows üzerinde desteklenir"
        ))
    }

    pub fn create_desktop_and_start_menu_shortcuts() -> Result<ShortcutStatus> {
        Err(anyhow!(
            "COM kısayol oluşturma yalnızca Windows üzerinde desteklenir"
        ))
    }

    pub fn disk_free_space_bytes(_path: &Path) -> Option<u64> {
        None
    }

    pub fn pick_folder_dialog_async(
        _owner_hwnd: isize,
        _title: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<PathBuf>>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_stremio_deep_link_handles_addon_manifests_and_detail_links() {
        assert_eq!(
            parse_stremio_deep_link("stremio://v3-cinemeta.strem.io/manifest.json"),
            Some(DeepLinkTarget::AddonManifest(
                "https://v3-cinemeta.strem.io/manifest.json".to_string()
            ))
        );
        assert_eq!(
            parse_stremio_deep_link(
                "STREMIO://torrentio.strem.fun/providers=yts,eztv|sort=qualitysize/manifest.json"
            ),
            Some(DeepLinkTarget::AddonManifest(
                "https://torrentio.strem.fun/providers=yts,eztv|sort=qualitysize/manifest.json"
                    .to_string()
            ))
        );
        assert_eq!(
            parse_stremio_deep_link("stremio://https://example.com/custom/manifest.json?key=1"),
            Some(DeepLinkTarget::AddonManifest(
                "https://example.com/custom/manifest.json?key=1".to_string()
            ))
        );
        assert_eq!(
            parse_stremio_deep_link("http://127.0.0.1:7000/manifest.json"),
            Some(DeepLinkTarget::AddonManifest(
                "http://127.0.0.1:7000/manifest.json".to_string()
            ))
        );
        assert_eq!(
            parse_stremio_deep_link("http://localhost:7000/manifest.json"),
            Some(DeepLinkTarget::AddonManifest(
                "http://localhost:7000/manifest.json".to_string()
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
            parse_stremio_deep_link("stremio://detail/Series/tt0944947"),
            Some(DeepLinkTarget::Detail {
                media_type: "series".to_string(),
                id: "tt0944947".to_string(),
            })
        );
        assert_eq!(
            parse_stremio_deep_link("stremio:///detail/series/tt0944947/tt0944947:1:1"),
            Some(DeepLinkTarget::Detail {
                media_type: "series".to_string(),
                id: "tt0944947".to_string(),
            })
        );
        assert_eq!(
            parse_stremio_deep_link("stremio:///detail/anime/kitsu%3A43806"),
            Some(DeepLinkTarget::Detail {
                media_type: "anime".to_string(),
                id: "kitsu:43806".to_string(),
            })
        );
    }

    #[test]
    fn parse_stremio_deep_link_rejects_turkish_control_chars_and_oversized_inputs() {
        // Non-ASCII Turkish UTF-8 strings must never panic and must be rejected cleanly.
        assert_eq!(
            parse_stremio_deep_link("şğüçöıİ://example.com/manifest.json"),
            None
        );
        assert_eq!(parse_stremio_deep_link("çöşğüıİ"), None);
        assert_eq!(parse_stremio_deep_link("stremio://şğüçöıİ"), None);
        assert_eq!(
            parse_stremio_deep_link("stremio://şğüçöıİ/manifest.json"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("stremio:///detail/şğü/tt15239678"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("stremio:///detail/movie/şğüçöıİ"),
            None
        );

        // Control characters & embedded whitespace must be rejected.
        assert_eq!(
            parse_stremio_deep_link("stremio://example.com/manifest.json\r\n"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("stremio://example.com/\0manifest.json"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("https://example.com/\tmanifest.json"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("https://example.com/has space/manifest.json"),
            None
        );

        // Oversized (> 4096 bytes) must be rejected.
        let oversized = format!(
            "https://example.com/{}/manifest.json",
            "a".repeat(MAX_DEEP_LINK_LEN)
        );
        assert!(oversized.len() > MAX_DEEP_LINK_LEN);
        assert_eq!(parse_stremio_deep_link(&oversized), None);

        // Disallowed schemes, non-manifest paths, and broken detail paths must be rejected.
        assert_eq!(
            parse_stremio_deep_link("javascript:alert(1)/manifest.json"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("file:///D:/addons/manifest.json"),
            None
        );
        assert_eq!(
            parse_stremio_deep_link("https://example.com/notmanifest.json"),
            None
        );
        assert_eq!(parse_stremio_deep_link("https://example.com/index.html"), None);
        assert_eq!(parse_stremio_deep_link("stremio:///detail/movie/"), None);
        assert_eq!(parse_stremio_deep_link("stremio:///detail//tt15239678"), None);
        assert_eq!(parse_stremio_deep_link(""), None);
    }

    #[test]
    fn parse_install_addon_arg_handles_all_three_cli_forms() {
        assert_eq!(
            parse_install_addon_arg([
                "aether-gpui.exe",
                "--install-addon",
                "stremio://v3-cinemeta.strem.io/manifest.json"
            ]),
            Some("stremio://v3-cinemeta.strem.io/manifest.json".to_string())
        );
        assert_eq!(
            parse_install_addon_arg([
                "aether-gpui.exe",
                "--install-addon=https://torrentio.strem.fun/manifest.json"
            ]),
            Some("https://torrentio.strem.fun/manifest.json".to_string())
        );
        assert_eq!(
            parse_install_addon_arg([
                "aether-gpui.exe",
                "STREMIO:///detail/movie/tt15239678"
            ]),
            Some("STREMIO:///detail/movie/tt15239678".to_string())
        );

        // Reject missing values, flag-as-value, control chars, and unrelated args.
        assert_eq!(
            parse_install_addon_arg(["aether-gpui.exe", "--install-addon"]),
            None
        );
        assert_eq!(
            parse_install_addon_arg(["aether-gpui.exe", "--install-addon="]),
            None
        );
        assert_eq!(
            parse_install_addon_arg(["aether-gpui.exe", "--install-addon", "--smoke-test"]),
            None
        );
        assert_eq!(
            parse_install_addon_arg([
                "aether-gpui.exe",
                "--install-addon",
                "stremio://bad.example/manifest.json\n"
            ]),
            None
        );
        assert_eq!(
            parse_install_addon_arg(["aether-gpui.exe", "--windowed"]),
            None
        );
    }

    #[test]
    fn decode_ipc_payload_routes_manifest_detail_activate_and_rejects_bad_magic() {
        assert_eq!(
            decode_ipc_payload(
                IPC_MAGIC_DEEP_LINK,
                b"stremio://v3-cinemeta.strem.io/manifest.json"
            ),
            Some(IpcCommand::InstallAddon(
                "https://v3-cinemeta.strem.io/manifest.json".to_string()
            ))
        );
        assert_eq!(
            decode_ipc_payload(IPC_MAGIC_DEEP_LINK, b"stremio:///detail/movie/tt15239678"),
            Some(IpcCommand::OpenDetail {
                media_type: "movie".to_string(),
                id: "tt15239678".to_string(),
            })
        );
        assert_eq!(
            decode_ipc_payload(IPC_MAGIC_DEEP_LINK, b"https://example.com/not-a-manifest"),
            Some(IpcCommand::Activate)
        );
        assert_eq!(
            decode_ipc_payload(IPC_MAGIC_ACTIVATE, b""),
            Some(IpcCommand::Activate)
        );
        assert_eq!(decode_ipc_payload(IPC_MAGIC_DEEP_LINK, b""), None);
        assert_eq!(
            decode_ipc_payload(IPC_MAGIC_DEEP_LINK, &vec![b'a'; MAX_IPC_PAYLOAD_BYTES + 1]),
            None
        );
        assert_eq!(decode_ipc_payload(0xDEAD_BEEF, b"hello"), None);
    }

    #[test]
    fn inspect_and_unregister_protocol_safety_guard_never_targets_stremio_desktop() {
        let self_exe = Path::new(r"D:\Apps\AetherPlayer\aether-gpui.exe");
        let self_cmd = r#""D:\Apps\AetherPlayer\aether-gpui.exe" --install-addon "%1""#;
        let moved_aether_cmd = r#""E:\Portable\aether-gpui.exe" --install-addon "%1""#;
        let stremio_cmd = r#""C:\Program Files\Stremio\stremio.exe" "%1""#;

        assert_eq!(
            classify_protocol_command(None, Some(self_exe)),
            ProtocolHandlerStatus::NotRegistered
        );
        assert_eq!(
            classify_protocol_command(Some(self_cmd), Some(self_exe)),
            ProtocolHandlerStatus::RegisteredToSelf
        );
        assert_eq!(
            classify_protocol_command(Some(stremio_cmd), Some(self_exe)),
            ProtocolHandlerStatus::RegisteredToOther(stremio_cmd.to_string())
        );

        // Safety guard allows removing AetherPlayer's own handler (current or moved portable exe).
        assert!(is_safe_to_unregister_protocol(
            Some("1"),
            Some(self_cmd),
            Some(self_exe)
        ));
        assert!(is_safe_to_unregister_protocol(
            None,
            Some(moved_aether_cmd),
            Some(self_exe)
        ));
        assert!(is_safe_to_unregister_protocol(
            Some("1"),
            None,
            Some(self_exe)
        ));

        // Safety guard NEVER permits deleting Stremio Desktop's handler, even if a stale
        // AetherPlayerManaged marker were left behind on the parent key.
        assert!(!is_safe_to_unregister_protocol(
            None,
            Some(stremio_cmd),
            Some(self_exe)
        ));
        assert!(!is_safe_to_unregister_protocol(
            Some("1"),
            Some(stremio_cmd),
            Some(self_exe)
        ));
        assert!(!is_safe_to_unregister_protocol(None, None, Some(self_exe)));

        // Live read-only probe must never panic or mutate the user's real stremio:// registration.
        let _ = inspect_stremio_protocol();
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn hkcu_registry_write_read_delete_roundtrip_on_isolated_temp_key() {
        struct TempRegKeyCleanup(String);
        impl Drop for TempRegKeyCleanup {
            fn drop(&mut self) {
                let _ = platform::delete_hkcu_tree(&self.0);
            }
        }

        let root_key = format!(r"Software\AetherPlayer_UnitTest_{}", uuid::Uuid::new_v4());
        let child_key = format!(r"{root_key}\shell\open\command");
        let _cleanup = TempRegKeyCleanup(root_key.clone());

        platform::write_hkcu_string(&root_key, None, "URL:Stremio Addon Protocol")
            .expect("write default reg value");
        platform::write_hkcu_string(&root_key, Some("URL Protocol"), "")
            .expect("write empty URL Protocol value");
        platform::write_hkcu_string(&root_key, Some("AetherPlayerManaged"), "1")
            .expect("write managed marker");
        platform::write_hkcu_string(&child_key, None, r#""D:\Aether\aether-gpui.exe" "%1""#)
            .expect("write command value");

        assert_eq!(
            platform::read_hkcu_string(&root_key, None).as_deref(),
            Some("URL:Stremio Addon Protocol")
        );
        assert_eq!(
            platform::read_hkcu_string(&root_key, Some("URL Protocol")).as_deref(),
            Some("")
        );
        assert_eq!(
            platform::read_hkcu_string(&root_key, Some("AetherPlayerManaged")).as_deref(),
            Some("1")
        );
        assert_eq!(
            platform::read_hkcu_string(&child_key, None).as_deref(),
            Some(r#""D:\Aether\aether-gpui.exe" "%1""#)
        );

        platform::delete_hkcu_tree(&root_key).expect("delete temp reg tree");
        assert_eq!(platform::read_hkcu_string(&root_key, None), None);
        assert_eq!(platform::read_hkcu_string(&child_key, None), None);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn create_shortcut_at_path_writes_valid_com_lnk_file_and_cleans_up() {
        let lnk_path = std::env::temp_dir().join(format!(
            "aether-com-shortcut-test-{}.lnk",
            uuid::Uuid::new_v4()
        ));
        let target_exe = std::env::current_exe().expect("current_exe for shortcut target");
        let work_dir = target_exe
            .parent()
            .expect("parent dir for shortcut target");

        let res = create_shortcut_at_path(
            &lnk_path,
            &target_exe,
            work_dir,
            "AetherPlayer COM Shortcut Verification",
        );
        assert!(res.is_ok(), "COM .lnk creation failed: {:?}", res.err());
        assert!(lnk_path.is_file(), "created .lnk must exist on disk");

        let bytes = std::fs::read(&lnk_path).expect("read created .lnk");
        assert!(
            bytes.len() >= 76,
            "MS-SHLLINK file must be at least 76 bytes, got {}",
            bytes.len()
        );
        // MS-SHLLINK HeaderSize (0x0000004C) + LinkCLSID (00021401-0000-0000-C000-000000000046).
        assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00]);
        assert_eq!(
            &bytes[4..20],
            &[
                0x01, 0x14, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00,
                0x00, 0x00, 0x46,
            ]
        );

        std::fs::remove_file(&lnk_path).expect("cleanup temp .lnk file");
        assert!(!lnk_path.exists());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn single_instance_hwnd_message_wm_copydata_roundtrip_and_mutex_release() {
        struct IpcReleaseGuard;
        impl Drop for IpcReleaseGuard {
            fn drop(&mut self) {
                release_single_instance_mutex();
            }
        }

        // Guard ensures mutex + IPC message window are always cleaned up even on assertion failure.
        let _guard = IpcReleaseGuard;
        bring_hwnd_to_foreground(0);

        let rx = acquire_single_instance_or_forward(None);
        if let Some(mut rx) = rx {
            assert!(
                platform::try_forward_to_running_instance(Some(
                    "stremio://v3-cinemeta.strem.io/manifest.json"
                )),
                "WM_COPYDATA addon deep-link forward must return 1"
            );
            assert!(
                platform::try_forward_to_running_instance(Some(
                    "stremio:///detail/movie/tt15239678"
                )),
                "WM_COPYDATA detail deep-link forward must return 1"
            );
            assert!(
                platform::try_forward_to_running_instance(None),
                "WM_COPYDATA activate forward must return 1"
            );

            assert_eq!(
                rx.try_recv().ok(),
                Some(IpcCommand::InstallAddon(
                    "https://v3-cinemeta.strem.io/manifest.json".to_string()
                ))
            );
            assert_eq!(
                rx.try_recv().ok(),
                Some(IpcCommand::OpenDetail {
                    media_type: "movie".to_string(),
                    id: "tt15239678".to_string(),
                })
            );
            assert_eq!(rx.try_recv().ok(), Some(IpcCommand::Activate));

            // Idempotent release before exit/self-update.
            release_single_instance_mutex();
            release_single_instance_mutex();
        }
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn disk_free_space_bytes_queries_existing_and_nonexistent_descendant_paths() {
        let temp_root = std::env::temp_dir();
        let free_root = disk_free_space_bytes(&temp_root)
            .expect("disk_free_space_bytes must return Some for temp_dir on Windows");
        assert!(free_root > 0, "expected positive free disk bytes on temp volume");

        // Non-existent deeply nested descendant must walk up to the first existing ancestor.
        let deep_missing = temp_root
            .join(format!("aether-missing-disk-probe-{}", uuid::Uuid::new_v4()))
            .join("nested")
            .join("downloads")
            .join("movie.mkv");
        let free_deep = disk_free_space_bytes(&deep_missing)
            .expect("disk_free_space_bytes must walk up to first existing ancestor");
        assert!(free_deep > 0);
        // Should query the exact same volume (within 1 GiB tolerance for concurrent OS writes).
        let diff = free_root.abs_diff(free_deep);
        assert!(
            diff < 1024 * 1024 * 1024,
            "ancestor lookup should resolve to same volume (diff={diff})"
        );
    }
}
