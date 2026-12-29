//! Native WebView2 app window for eft-hq (Windows).
//!
//! Hosts the local hub UI inside a single-instance top-level Win32 window backed
//! by the Evergreen WebView2 runtime (`webview2-com` links `WebView2LoaderStatic.lib`
//! statically on MSVC, keeping `eft-hq.exe` a true single executable with no
//! companion DLLs). Closing the window hides it to the tray; quitting the tray
//! destroys it cleanly. If WebView2 is unavailable or fails to initialize, the
//! caller's browser fallback is invoked and the reason is appended to `eft-hq.log`.

use crate::state::{self, Config};
use crate::timeutil;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const DEFAULT_WIDTH: i32 = 1280;
pub const DEFAULT_HEIGHT: i32 = 820;
pub const MIN_WIDTH: i32 = 480;
pub const MIN_HEIGHT: i32 = 360;
const MIN_VISIBLE_OVERLAP: i32 = 64;
pub const FALLBACK_LOG_FILENAME: &str = "eft-hq.log";

/// Action taken for a WebView2 navigation or new-window request URI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavigationAction {
    /// Keep inside the hub WebView2 window (matches `http://127.0.0.1:<hub_port>`).
    AllowInWebView,
    /// Cancel inside WebView2 and open in the user's default browser via shell.
    OpenExternalBrowser,
    /// Cancel inside WebView2 and do not shell-open (non-http(s) or malformed URI).
    Block,
}

/// Strictly parsed origin components of an `http://` or `https://` URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpOrigin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

fn parse_optional_port(port_part: &str, default_port: u16) -> Option<u16> {
    if port_part.is_empty() {
        return Some(default_port);
    }
    let p_str = port_part.strip_prefix(':')?;
    if p_str.is_empty() {
        return Some(default_port);
    }
    if !p_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let parsed = p_str.parse::<u16>().ok()?;
    (parsed != 0).then_some(parsed)
}

/// Strictly parses an `http://` or `https://` URI's origin `(scheme, host, port)`.
/// Rejects control characters, non-http(s) schemes, missing `//`, userinfo (`@`),
/// backslashes in the authority, invalid/zero/overflowing ports, and invalid host
/// characters (including percent-encoding tricks).
pub fn parse_http_origin(raw: &str) -> Option<HttpOrigin> {
    if raw.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let trimmed = raw.trim();
    let (scheme_raw, after_colon) = trimmed.split_once(':')?;
    let scheme = scheme_raw.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "http" => 80u16,
        "https" => 443u16,
        _ => return None,
    };
    let after_slashes = after_colon.strip_prefix("//")?;
    let auth_end = after_slashes
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(after_slashes.len());
    let authority = &after_slashes[..auth_end];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return None;
    }
    let (host, port) = if authority.starts_with('[') {
        let close = authority.find(']')?;
        let ipv6_host = &authority[..=close];
        let inner = &authority[1..close];
        if inner.is_empty()
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return None;
        }
        let port = parse_optional_port(&authority[close + 1..], default_port)?;
        (ipv6_host.to_ascii_lowercase(), port)
    } else {
        let (host_raw, port_part) = match authority.find(':') {
            Some(idx) => (&authority[..idx], &authority[idx..]),
            None => (authority, ""),
        };
        if host_raw.is_empty()
            || !host_raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
        {
            return None;
        }
        let port = parse_optional_port(port_part, default_port)?;
        (host_raw.to_ascii_lowercase(), port)
    };
    Some(HttpOrigin { scheme, host, port })
}

/// Classifies a WebView2 navigation or new-window request URI relative to the
/// configured local hub origin (`http://127.0.0.1:<hub_port>`).
pub fn classify_navigation_url(raw: &str, hub_port: u16) -> NavigationAction {
    let Some(origin) = parse_http_origin(raw) else {
        return NavigationAction::Block;
    };
    if origin.scheme == "http" && origin.host == "127.0.0.1" && origin.port == hub_port {
        NavigationAction::AllowInWebView
    } else {
        NavigationAction::OpenExternalBrowser
    }
}

/// Resolves the action for a `NewWindowRequested` event. Unlike top-level
/// navigation, a second WebView2 window is never allowed to open: hub-origin
/// URLs are redirected into the existing hub WebView, external `http(s)` URLs
/// open in the default browser, and everything else is dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewWindowAction {
    NavigateCurrentWebView,
    OpenExternalBrowser,
    Block,
}

pub fn classify_new_window_url(raw: &str, hub_port: u16) -> NewWindowAction {
    match classify_navigation_url(raw, hub_port) {
        NavigationAction::AllowInWebView => NewWindowAction::NavigateCurrentWebView,
        NavigationAction::OpenExternalBrowser => NewWindowAction::OpenExternalBrowser,
        NavigationAction::Block => NewWindowAction::Block,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScreenRect {
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.width)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.height)
    }

    pub fn overlap_area(&self, other: &ScreenRect) -> i64 {
        let ox = (self.right().min(other.right()) - self.x.max(other.x)).max(0) as i64;
        let oy = (self.bottom().min(other.bottom()) - self.y.max(other.y)).max(0) as i64;
        ox * oy
    }

    pub fn has_meaningful_overlap(&self, other: &ScreenRect) -> bool {
        let ox = self.right().min(other.right()) - self.x.max(other.x);
        let oy = self.bottom().min(other.bottom()) - self.y.max(other.y);
        ox >= MIN_VISIBLE_OVERLAP && oy >= MIN_VISIBLE_OVERLAP.min(48)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPlacement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    #[serde(default)]
    pub maximized: bool,
}

impl WindowPlacement {
    pub fn rect(&self) -> ScreenRect {
        ScreenRect {
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }

    pub fn default_centered_in(work: ScreenRect) -> Self {
        let width = DEFAULT_WIDTH.min(work.width.max(1));
        let height = DEFAULT_HEIGHT.min(work.height.max(1));
        let x = work.x + (work.width - width).max(0) / 2;
        let y = work.y + (work.height - height).max(0) / 2;
        Self {
            x,
            y,
            width,
            height,
            maximized: false,
        }
    }
}

/// Parses a `"window"` object from a `config.json` root `Value`.
/// Returns `None` if missing, malformed, or dimensions are non-positive.
pub fn parse_window_placement(root: &Value) -> Option<WindowPlacement> {
    let v = root.get("window")?;
    let p: WindowPlacement = serde_json::from_value(v.clone()).ok()?;
    if p.width <= 0 || p.height <= 0 {
        return None;
    }
    Some(p)
}

/// Reads the saved `"window"` placement from `config_path`, if present and valid.
pub fn load_window_placement(config_path: &Path) -> Option<WindowPlacement> {
    let bytes = fs::read(config_path).ok()?;
    let root: Value = serde_json::from_slice(&bytes).ok()?;
    parse_window_placement(&root)
}

/// Validates and clamps `saved` against available monitor work areas (and falls
/// back to `virtual_screen` if `monitors` is empty). Guarantees the window has
/// sensible dimensions and is never restored off-screen.
pub fn clamp_window_placement(
    saved: Option<WindowPlacement>,
    monitors: &[ScreenRect],
    virtual_screen: ScreenRect,
) -> WindowPlacement {
    let fallback_mon = if monitors.is_empty() {
        virtual_screen
    } else {
        monitors[0]
    };

    let Some(p) = saved else {
        return WindowPlacement::default_centered_in(fallback_mon);
    };

    let saved_rect = p.rect();
    // Choose the monitor with the largest overlap, or the primary/first monitor
    // if the saved rect is off-screen on all monitors.
    let target = if monitors.is_empty() {
        virtual_screen
    } else {
        let mut best: Option<(i64, ScreenRect)> = None;
        for &m in monitors {
            if saved_rect.has_meaningful_overlap(&m) {
                let area = saved_rect.overlap_area(&m);
                if best.map_or(true, |(ba, _)| area > ba) {
                    best = Some((area, m));
                }
            }
        }
        best.map(|(_, m)| m).unwrap_or(fallback_mon)
    };

    let target_w = target.width.max(1);
    let target_h = target.height.max(1);
    let min_w = MIN_WIDTH.min(target_w);
    let min_h = MIN_HEIGHT.min(target_h);
    let width = p.width.clamp(min_w, target_w);
    let height = p.height.clamp(min_h, target_h);

    let max_x = target.x + (target_w - width);
    let max_y = target.y + (target_h - height);

    let (x, y) = if saved_rect.has_meaningful_overlap(&target) {
        (p.x.clamp(target.x, max_x), p.y.clamp(target.y, max_y))
    } else {
        // Off-screen: center on the target monitor.
        (
            target.x + (target_w - width) / 2,
            target.y + (target_h - height) / 2,
        )
    };

    WindowPlacement {
        x,
        y,
        width,
        height,
        maximized: p.maximized,
    }
}

/// Inserts or updates the `"window"` key in a JSON object map while preserving
/// all other keys verbatim.
pub fn apply_window_placement_to_map(map: &mut Map<String, Value>, placement: &WindowPlacement) {
    if let Ok(v) = serde_json::to_value(placement) {
        map.insert("window".to_string(), v);
    }
}

/// Persists `placement` under `"window"` in `config_path`, preserving all other
/// existing keys. Writes atomically via `state::atomic_write`.
pub fn save_window_placement(
    config_path: &Path,
    cfg: &Config,
    placement: &WindowPlacement,
) -> Result<(), String> {
    let mut map: Map<String, Value> = match fs::read(config_path) {
        Ok(bytes) => match serde_json::from_slice::<Value>(&bytes) {
            Ok(Value::Object(m)) => m,
            _ => return Err("existing config.json is not a valid JSON object".to_string()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut m = Map::new();
            m.insert("data_dir".to_string(), json!(cfg.data_dir.to_string_lossy()));
            m.insert("port".to_string(), json!(cfg.port));
            if let Some(off) = cfg.utc_offset_minutes {
                m.insert("utc_offset_minutes".to_string(), json!(off));
            }
            m
        }
        Err(e) => return Err(e.to_string()),
    };
    apply_window_placement_to_map(&mut map, placement);
    if let Some(parent) = config_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let encoded = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
    state::atomic_write(config_path, &encoded).map_err(|e| e.to_string())
}

/// Resolves the WebView2 user data directory outside `data/`.
/// Prefers `%LOCALAPPDATA%\eft-hq\webview2`, falling back to `<app_dir>\.webview2`.
pub fn resolve_user_data_dir(local_app_data: Option<&str>, app_dir: &Path) -> PathBuf {
    if let Some(base) = local_app_data.map(str::trim).filter(|s| !s.is_empty()) {
        PathBuf::from(base).join("eft-hq").join("webview2")
    } else {
        app_dir.join(".webview2")
    }
}

/// Formats a single timestamped fallback log line for `eft-hq.log`.
pub fn format_log_line(ts_iso: &str, reason: &str) -> String {
    let sanitized = reason
        .replace('\r', " ")
        .replace('\n', " ")
        .trim()
        .to_string();
    let body = if sanitized.is_empty() {
        "unknown reason"
    } else {
        sanitized.as_str()
    };
    format!("{} [webview2] {}\n", ts_iso, body)
}

/// Appends a single timestamped fallback log line to `log_path`.
pub fn append_log_line(log_path: &Path, ts_iso: &str, reason: &str) -> std::io::Result<()> {
    if let Some(parent) = log_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = fs::create_dir_all(parent);
        }
    }
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_path)?;
    let line = format_log_line(ts_iso, reason);
    f.write_all(line.as_bytes())?;
    let _ = f.flush();
    Ok(())
}

/// Silently appends a timestamped WebView2 fallback reason to `<app_dir>\eft-hq.log`.
/// Never panics and never spawns a console window.
pub fn log_fallback(app_dir: &Path, reason: &str) {
    let ts = timeutil::iso(timeutil::now());
    let log_path = app_dir.join(FALLBACK_LOG_FILENAME);
    let _ = append_log_line(&log_path, &ts, reason);
}

/// Parses a raw `.ico` file directory (`ICONDIR` + `ICONDIRENTRY[]`) and
/// returns the byte slice of the best matching image entry for `target_w`.
pub fn select_ico_image(ico: &[u8], target_w: i32) -> Option<&[u8]> {
    if ico.len() < 6 {
        return None;
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let icon_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || icon_type != 1 || count == 0 {
        return None;
    }
    let mut best: Option<(i32, bool, &[u8])> = None;
    for idx in 0..count {
        let entry_off = 6usize.checked_add(idx.checked_mul(16)?)?;
        let entry_end = entry_off.checked_add(16)?;
        if entry_end > ico.len() {
            break;
        }
        let raw_w = ico[entry_off] as i32;
        let w = if raw_w == 0 { 256 } else { raw_w };
        let size = u32::from_le_bytes([
            ico[entry_off + 8],
            ico[entry_off + 9],
            ico[entry_off + 10],
            ico[entry_off + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            ico[entry_off + 12],
            ico[entry_off + 13],
            ico[entry_off + 14],
            ico[entry_off + 15],
        ]) as usize;
        let end = offset.checked_add(size)?;
        if size == 0 || end > ico.len() {
            continue;
        }
        let diff = (w - target_w).abs();
        let larger_or_eq = w >= target_w;
        let replace = match best {
            None => true,
            Some((best_diff, best_ge, _)) => {
                diff < best_diff || (diff == best_diff && larger_or_eq && !best_ge)
            }
        };
        if replace {
            best = Some((diff, larger_or_eq, &ico[offset..end]));
        }
    }
    best.map(|(_, _, slice)| slice)
}

#[cfg(windows)]
pub use win::{
    destroy, is_visible, load_icon_from_bytes, open_or_focus, reload, APP_WINDOW_CLASS,
};

#[cfg(windows)]
mod win {
    use super::*;
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, Once};
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        CreateCoreWebView2EnvironmentWithOptions, GetAvailableCoreWebView2BrowserVersionString,
        ICoreWebView2, ICoreWebView2Controller, ICoreWebView2Environment,
    };
    use webview2_com::{
        take_pwstr, CreateCoreWebView2ControllerCompletedHandler,
        CreateCoreWebView2EnvironmentCompletedHandler, NavigationStartingEventHandler,
        NewWindowRequestedEventHandler,
    };
    use windows::core::{w, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        BOOL, COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        CreateSolidBrush, EnumDisplayMonitors, GetMonitorInfoW, HBRUSH, HDC, HMONITOR,
        MONITORINFO,
    };
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::WinRT::EventRegistrationToken;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconFromResourceEx, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyWindow,
        GetClientRect, GetSystemMetrics, GetWindowRect, IsIconic, IsWindow, IsZoomed, LoadCursorW,
        LoadIconW, RegisterClassW, SendMessageW, SetForegroundWindow, ShowWindow, HICON,
        ICON_BIG, ICON_SMALL, IDC_ARROW, IDI_APPLICATION, LR_DEFAULTCOLOR, MINMAXINFO,
        SIZE_MAXIMIZED, SIZE_MINIMIZED, SIZE_RESTORED, SM_CXICON, SM_CXSMICON,
        SM_CXVIRTUALSCREEN, SM_CYICON, SM_CYSMICON, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED, SW_SHOWNORMAL,
        WM_CLOSE, WM_DESTROY, WM_EXITSIZEMOVE, WM_GETMINMAXINFO, WM_MOVE, WM_SETICON, WM_SIZE,
        WNDCLASSW, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW, WNDCLASS_STYLES,
    };

    pub const APP_WINDOW_CLASS: &str = "EftHqAppWindow";

    const ICON_BYTES: &[u8] = include_bytes!("../assets/icon.ico");
    const BG_COLOR: COLORREF = COLORREF(0x0014_1210); // BGR dark neutral matching hub UI

    // DWM window attribute IDs (dwmapi.h).
    const DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1: u32 = 19;
    const DWMWA_USE_IMMERSIVE_DARK_MODE: u32 = 20;
    const DWMWA_BORDER_COLOR: u32 = 34;
    const DWMWA_CAPTION_COLOR: u32 = 35;
    const DWMWA_TEXT_COLOR: u32 = 36;

    // Matched to ui/style.css: --surf (#101114), --text (#e8eaee), --line (#26282e).
    // Win32 COLORREF layout is 0x00BBGGRR.
    pub(super) const TITLE_BAR_COLOR: COLORREF = COLORREF(0x0014_1110);
    pub(super) const TITLE_TEXT_COLOR: COLORREF = COLORREF(0x00EE_EAE8);
    pub(super) const WINDOW_BORDER_COLOR: COLORREF = COLORREF(0x002E_2826);

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: HWND,
            dw_attribute: u32,
            pv_attribute: *const std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct DarkChromeResult {
        pub dark_mode_attr: u32,
        pub dark_mode_hr: i32,
        pub caption_hr: i32,
        pub text_hr: i32,
        pub border_hr: i32,
    }

    /// Applies DWM dark title-bar chrome to `hwnd`. Gracefully falls back from
    /// attribute 20 to 19 for older Windows 10 builds, and ignores unsupported
    /// Win11-only color attributes without failing window creation.
    pub(super) fn apply_dark_title_bar(hwnd: HWND) -> DarkChromeResult {
        let dark: i32 = 1; // Win32 BOOL TRUE (4 bytes)
        let mut dark_mode_attr = DWMWA_USE_IMMERSIVE_DARK_MODE;
        let mut dark_mode_hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                dark_mode_attr,
                (&dark as *const i32).cast(),
                std::mem::size_of::<i32>() as u32,
            )
        };
        if dark_mode_hr < 0 {
            dark_mode_attr = DWMWA_USE_IMMERSIVE_DARK_MODE_BEFORE_20H1;
            dark_mode_hr = unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    dark_mode_attr,
                    (&dark as *const i32).cast(),
                    std::mem::size_of::<i32>() as u32,
                )
            };
        }
        let caption_color = TITLE_BAR_COLOR.0;
        let text_color = TITLE_TEXT_COLOR.0;
        let border_color = WINDOW_BORDER_COLOR.0;
        let caption_hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_CAPTION_COLOR,
                (&caption_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        let text_hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_TEXT_COLOR,
                (&text_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        let border_hr = unsafe {
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                (&border_color as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        DarkChromeResult {
            dark_mode_attr,
            dark_mode_hr,
            caption_hr,
            text_hr,
            border_hr,
        }
    }

    static REGISTER_ONCE: Once = Once::new();
    static WINDOW_VISIBLE: AtomicBool = AtomicBool::new(false);

    struct AppWindowState {
        hwnd: HWND,
        icon_big: HICON,
        icon_small: HICON,
        url: String,
        port: u16,
        app_dir: PathBuf,
        config_path: PathBuf,
        config_fallback: Config,
        config_lock: Arc<Mutex<()>>,
        last_normal: ScreenRect,
        maximized: bool,
        hidden: bool,
        initializing: bool,
        _env: Option<ICoreWebView2Environment>,
        controller: Option<ICoreWebView2Controller>,
        webview: Option<ICoreWebView2>,
        nav_starting_token: Option<EventRegistrationToken>,
        new_window_token: Option<EventRegistrationToken>,
        on_fallback: Arc<dyn Fn(u16) + Send + Sync>,
    }

    thread_local! {
        static APP_WINDOW: RefCell<Option<AppWindowState>> = const { RefCell::new(None) };
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Thread-safe check of whether the app window currently exists and is visible.
    pub fn is_visible() -> bool {
        WINDOW_VISIBLE.load(Ordering::SeqCst)
    }

    /// Loads the best matching icon entry from raw `.ico` bytes at `(target_w, target_h)`.
    pub fn load_icon_from_bytes(ico: &[u8], target_w: i32, target_h: i32) -> Option<HICON> {
        unsafe {
            let tw = target_w.max(16);
            let th = target_h.max(16);
            if let Some(slice) = select_ico_image(ico, tw) {
                if let Ok(icon) = CreateIconFromResourceEx(
                    slice,
                    true,
                    0x0003_0000,
                    tw,
                    th,
                    LR_DEFAULTCOLOR,
                ) {
                    if !icon.is_invalid() {
                        return Some(icon);
                    }
                }
            }
            LoadIconW(None, IDI_APPLICATION).ok()
        }
    }

    fn ensure_class_registered(hinstance: HINSTANCE) {
        REGISTER_ONCE.call_once(|| unsafe {
            let bg_brush: HBRUSH = CreateSolidBrush(BG_COLOR);
            let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
            let wc = WNDCLASSW {
                style: WNDCLASS_STYLES(0),
                lpfnWndProc: Some(app_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: HICON::default(),
                hCursor: cursor,
                hbrBackground: bg_brush,
                lpszMenuName: PCWSTR::null(),
                lpszClassName: w!("EftHqAppWindow"),
            };
            let _ = RegisterClassW(&wc);
        });
    }

    unsafe extern "system" fn enum_monitor_cb(
        hmon: HMONITOR,
        _hdc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let out = &mut *(data.0 as *mut Vec<ScreenRect>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut info).as_bool() {
            let r = info.rcWork;
            let rect = ScreenRect {
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
            };
            // EnumDisplayMonitors does not guarantee the primary monitor comes first.
            const MONITORINFOF_PRIMARY: u32 = 1;
            if (info.dwFlags & MONITORINFOF_PRIMARY) != 0 {
                out.insert(0, rect);
            } else {
                out.push(rect);
            }
        }
        BOOL(1)
    }

    fn query_monitors_and_virtual_screen() -> (Vec<ScreenRect>, ScreenRect) {
        let mut monitors: Vec<ScreenRect> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(enum_monitor_cb),
                LPARAM(&mut monitors as *mut Vec<ScreenRect> as isize),
            );
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(DEFAULT_WIDTH);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(DEFAULT_HEIGHT);
            (
                monitors,
                ScreenRect {
                    x: vx,
                    y: vy,
                    width: vw,
                    height: vh,
                },
            )
        }
    }

    fn window_rect_of(hwnd: HWND) -> Option<ScreenRect> {
        unsafe {
            let mut rc = RECT::default();
            GetWindowRect(hwnd, &mut rc).ok()?;
            let width = rc.right - rc.left;
            let height = rc.bottom - rc.top;
            if width <= 0 || height <= 0 {
                return None;
            }
            Some(ScreenRect {
                x: rc.left,
                y: rc.top,
                width,
                height,
            })
        }
    }

    fn update_tracked_bounds(hwnd: HWND) {
        let (is_iconic, is_zoomed) = unsafe {
            (IsIconic(hwnd).as_bool(), IsZoomed(hwnd).as_bool())
        };
        let normal_rect = if !is_iconic && !is_zoomed {
            window_rect_of(hwnd)
        } else {
            None
        };
        APP_WINDOW.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                if st.hwnd != hwnd || st.hidden {
                    return;
                }
                if !is_iconic {
                    st.maximized = is_zoomed;
                }
                if let Some(r) = normal_rect {
                    st.last_normal = r;
                }
            }
        });
    }

    fn save_current_placement(hwnd: HWND) {
        update_tracked_bounds(hwnd);
        let snapshot = APP_WINDOW.with(|cell| {
            cell.borrow().as_ref().and_then(|st| {
                if st.hwnd != hwnd {
                    return None;
                }
                let placement = WindowPlacement {
                    x: st.last_normal.x,
                    y: st.last_normal.y,
                    width: st.last_normal.width,
                    height: st.last_normal.height,
                    maximized: st.maximized,
                };
                Some((
                    st.config_path.clone(),
                    st.config_fallback.clone(),
                    Arc::clone(&st.config_lock),
                    placement,
                ))
            })
        });
        if let Some((path, cfg, lock, placement)) = snapshot {
            let _guard = lock.lock();
            let _ = save_window_placement(&path, &cfg, &placement);
        }
    }

    fn resize_controller_to_client(hwnd: HWND) {
        let controller = APP_WINDOW.with(|cell| {
            cell.borrow()
                .as_ref()
                .filter(|st| st.hwnd == hwnd)
                .and_then(|st| st.controller.clone())
        });
        if let Some(ctrl) = controller {
            unsafe {
                let mut rc = RECT::default();
                if GetClientRect(hwnd, &mut rc).is_ok() {
                    let _ = ctrl.SetBounds(rc);
                }
                let _ = ctrl.NotifyParentWindowPositionChanged();
            }
        }
    }

    fn notify_position_changed(hwnd: HWND) {
        let controller = APP_WINDOW.with(|cell| {
            cell.borrow()
                .as_ref()
                .filter(|st| st.hwnd == hwnd)
                .and_then(|st| st.controller.clone())
        });
        if let Some(ctrl) = controller {
            unsafe {
                let _ = ctrl.NotifyParentWindowPositionChanged();
            }
        }
    }

    fn check_webview2_runtime() -> Result<String, String> {
        unsafe {
            let mut version_pwstr = PWSTR::null();
            let res = GetAvailableCoreWebView2BrowserVersionString(
                PCWSTR::null(),
                &mut version_pwstr,
            );
            if let Err(e) = res {
                return Err(format!("WebView2 runtime unavailable: {}", e));
            }
            if version_pwstr.is_null() {
                return Err("WebView2 runtime returned empty version".to_string());
            }
            let version = version_pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(version_pwstr.0 as *const _));
            if version.trim().is_empty() {
                return Err("WebView2 runtime version string is blank".to_string());
            }
            Ok(version)
        }
    }

    /// Opens an `http://` or `https://` URI in the user's default browser via
    /// `ShellExecuteW`. Re-validates the URI via `parse_http_origin` as defense-in-depth.
    fn open_external_url(raw: &str) -> bool {
        let trimmed = raw.trim();
        if parse_http_origin(trimmed).is_none() {
            return false;
        }
        let url_w = to_wide(trimmed);
        let res = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(url_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        (res.0 as isize) > 32
    }

    fn register_navigation_handlers(
        webview: &ICoreWebView2,
        hub_port: u16,
    ) -> Result<(EventRegistrationToken, EventRegistrationToken), String> {
        let mut nav_token = EventRegistrationToken::default();
        let nav_handler = NavigationStartingEventHandler::create(Box::new(move |_sender, args| {
            let Some(args) = args else {
                return Ok(());
            };
            let mut uri_pwstr = PWSTR::null();
            if unsafe { args.Uri(&mut uri_pwstr) }.is_err() {
                unsafe {
                    let _ = args.SetCancel(true);
                }
                return Ok(());
            }
            let uri = take_pwstr(uri_pwstr);
            match classify_navigation_url(&uri, hub_port) {
                NavigationAction::AllowInWebView => {}
                NavigationAction::OpenExternalBrowser => {
                    unsafe {
                        let _ = args.SetCancel(true);
                    }
                    let _ = open_external_url(&uri);
                }
                NavigationAction::Block => {
                    unsafe {
                        let _ = args.SetCancel(true);
                    }
                }
            }
            Ok(())
        }));
        unsafe { webview.add_NavigationStarting(&nav_handler, &mut nav_token) }
            .map_err(|e| format!("add_NavigationStarting failed: {}", e))?;

        let mut new_win_token = EventRegistrationToken::default();
        let new_win_handler =
            NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
                let Some(args) = args else {
                    return Ok(());
                };
                // Never allow WebView2 to spawn a second window.
                unsafe {
                    let _ = args.SetHandled(true);
                }
                let mut uri_pwstr = PWSTR::null();
                if unsafe { args.Uri(&mut uri_pwstr) }.is_err() {
                    return Ok(());
                }
                let uri = take_pwstr(uri_pwstr);
                match classify_new_window_url(&uri, hub_port) {
                    NewWindowAction::NavigateCurrentWebView => {
                        if let Some(wv) = sender {
                            let url_w = to_wide(uri.trim());
                            unsafe {
                                let _ = wv.Navigate(PCWSTR(url_w.as_ptr()));
                            }
                        }
                    }
                    NewWindowAction::OpenExternalBrowser => {
                        let _ = open_external_url(&uri);
                    }
                    NewWindowAction::Block => {}
                }
                Ok(())
            }));
        if let Err(e) = unsafe { webview.add_NewWindowRequested(&new_win_handler, &mut new_win_token) }
        {
            unsafe {
                let _ = webview.remove_NavigationStarting(nav_token);
            }
            return Err(format!("add_NewWindowRequested failed: {}", e));
        }
        Ok((nav_token, new_win_token))
    }

    fn detach_webview_handlers(st: &mut AppWindowState) {
        if let Some(ref wv) = st.webview {
            if let Some(tok) = st.nav_starting_token.take() {
                unsafe {
                    let _ = wv.remove_NavigationStarting(tok);
                }
            }
            if let Some(tok) = st.new_window_token.take() {
                unsafe {
                    let _ = wv.remove_NewWindowRequested(tok);
                }
            }
        } else {
            st.nav_starting_token = None;
            st.new_window_token = None;
        }
    }

    fn cleanup_state_handles(mut st: AppWindowState) {
        detach_webview_handlers(&mut st);
        if let Some(ctrl) = st.controller.take() {
            unsafe {
                let _ = ctrl.Close();
            }
        }
        st.webview = None;
        st._env = None;
        unsafe {
            if !st.hwnd.is_invalid() && IsWindow(st.hwnd).as_bool() {
                let _ = DestroyWindow(st.hwnd);
            }
            if !st.icon_big.is_invalid() {
                let _ = DestroyIcon(st.icon_big);
            }
            if !st.icon_small.is_invalid() {
                let _ = DestroyIcon(st.icon_small);
            }
        }
    }

    fn handle_init_failure(expected_hwnd: HWND, reason: &str) {
        let removed = APP_WINDOW.with(|cell| {
            let matches = cell
                .borrow()
                .as_ref()
                .map_or(false, |st| st.hwnd == expected_hwnd);
            if matches {
                cell.borrow_mut().take()
            } else {
                None
            }
        });
        let Some(st) = removed else {
            return;
        };
        WINDOW_VISIBLE.store(false, Ordering::SeqCst);
        log_fallback(&st.app_dir, reason);
        let port = st.port;
        let on_fallback = Arc::clone(&st.on_fallback);
        cleanup_state_handles(st);
        on_fallback(port);
    }

    fn start_webview2_init(hwnd: HWND, app_dir: &Path) {
        let local_app_data = std::env::var("LOCALAPPDATA").ok();
        let user_data_dir = resolve_user_data_dir(local_app_data.as_deref(), app_dir);
        if let Err(e) = fs::create_dir_all(&user_data_dir) {
            handle_init_failure(
                hwnd,
                &format!(
                    "failed to create WebView2 user data dir {}: {}",
                    user_data_dir.display(),
                    e
                ),
            );
            return;
        }
        let user_data_w = to_wide(&user_data_dir.to_string_lossy());

        let env_handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, env| {
                let still_alive = APP_WINDOW.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map_or(false, |st| st.hwnd == hwnd)
                });
                if !still_alive {
                    return Ok(());
                }
                if let Err(e) = result {
                    handle_init_failure(
                        hwnd,
                        &format!("CreateCoreWebView2Environment failed: {}", e),
                    );
                    return Ok(());
                }
                let Some(env) = env else {
                    handle_init_failure(
                        hwnd,
                        "CreateCoreWebView2Environment returned null environment",
                    );
                    return Ok(());
                };
                APP_WINDOW.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.hwnd == hwnd {
                            st._env = Some(env.clone());
                        }
                    }
                });

                let ctrl_handler =
                    CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                        move |ctrl_res, controller| {
                            let still_alive = APP_WINDOW.with(|cell| {
                                cell.borrow()
                                    .as_ref()
                                    .map_or(false, |st| st.hwnd == hwnd)
                            });
                            if !still_alive {
                                if let Some(ctrl) = controller {
                                    unsafe {
                                        let _ = ctrl.Close();
                                    }
                                }
                                return Ok(());
                            }
                            if let Err(e) = ctrl_res {
                                handle_init_failure(
                                    hwnd,
                                    &format!("CreateCoreWebView2Controller failed: {}", e),
                                );
                                return Ok(());
                            }
                            let Some(controller) = controller else {
                                handle_init_failure(
                                    hwnd,
                                    "CreateCoreWebView2Controller returned null controller",
                                );
                                return Ok(());
                            };
                            let webview = match unsafe { controller.CoreWebView2() } {
                                Ok(wv) => wv,
                                Err(e) => {
                                    unsafe {
                                        let _ = controller.Close();
                                    }
                                    handle_init_failure(
                                        hwnd,
                                        &format!("CoreWebView2() failed: {}", e),
                                    );
                                    return Ok(());
                                }
                            };

                            let meta = APP_WINDOW.with(|cell| {
                                let mut guard = cell.borrow_mut();
                                let st = guard.as_mut()?;
                                if st.hwnd != hwnd {
                                    return None;
                                }
                                let url = st.url.clone();
                                let port = st.port;
                                let hidden = st.hidden;
                                st.controller = Some(controller.clone());
                                st.webview = Some(webview.clone());
                                st.initializing = false;
                                Some((url, port, hidden))
                            });
                            let Some((url, port, hidden)) = meta else {
                                unsafe {
                                    let _ = controller.Close();
                                }
                                return Ok(());
                            };

                            match register_navigation_handlers(&webview, port) {
                                Ok((nav_tok, new_win_tok)) => {
                                    APP_WINDOW.with(|cell| {
                                        if let Some(st) = cell.borrow_mut().as_mut() {
                                            if st.hwnd == hwnd {
                                                st.nav_starting_token = Some(nav_tok);
                                                st.new_window_token = Some(new_win_tok);
                                            }
                                        }
                                    });
                                }
                                Err(reason) => {
                                    handle_init_failure(hwnd, &reason);
                                    return Ok(());
                                }
                            }

                            unsafe {
                                let mut rc = RECT::default();
                                if GetClientRect(hwnd, &mut rc).is_ok() {
                                    let _ = controller.SetBounds(rc);
                                }
                                let _ = controller.SetIsVisible(!hidden);
                                let url_w = to_wide(&url);
                                if let Err(e) = webview.Navigate(PCWSTR(url_w.as_ptr())) {
                                    handle_init_failure(
                                        hwnd,
                                        &format!("WebView2 Navigate failed: {}", e),
                                    );
                                    return Ok(());
                                }
                                let _ = controller.NotifyParentWindowPositionChanged();
                            }
                            Ok(())
                        },
                    ));

                let create_ctrl_res =
                    unsafe { env.CreateCoreWebView2Controller(hwnd, &ctrl_handler) };
                if let Err(e) = create_ctrl_res {
                    handle_init_failure(
                        hwnd,
                        &format!("CreateCoreWebView2Controller call failed: {}", e),
                    );
                }
                Ok(())
            },
        ));

        let create_env_res = unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                PCWSTR(user_data_w.as_ptr()),
                None,
                &env_handler,
            )
        };
        if let Err(e) = create_env_res {
            handle_init_failure(
                hwnd,
                &format!("CreateCoreWebView2EnvironmentWithOptions failed: {}", e),
            );
        }
    }

    /// Opens the single app window, or focuses/raises it if it already exists.
    /// Must be called on the STA tray UI thread.
    pub fn open_or_focus(
        port: u16,
        app_dir: &Path,
        config_path: &Path,
        cfg: &Config,
        config_lock: Arc<Mutex<()>>,
        on_fallback: Arc<dyn Fn(u16) + Send + Sync>,
    ) {
        // If window already exists, raise/restore/focus it and never spawn a second window.
        let existing = APP_WINDOW.with(|cell| {
            cell.borrow().as_ref().and_then(|st| {
                let alive = unsafe { !st.hwnd.is_invalid() && IsWindow(st.hwnd).as_bool() };
                alive.then(|| (st.hwnd, st.hidden, st.maximized, st.controller.clone()))
            })
        });
        if let Some((hwnd, hidden, maximized, controller)) = existing {
            if hidden {
                APP_WINDOW.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.hwnd == hwnd {
                            st.hidden = false;
                        }
                    }
                });
                if let Some(ctrl) = controller {
                    unsafe {
                        let _ = ctrl.SetIsVisible(true);
                    }
                }
            }
            unsafe {
                let show_cmd = if IsIconic(hwnd).as_bool() {
                    SW_RESTORE
                } else if hidden && maximized {
                    SW_SHOWMAXIMIZED
                } else {
                    SW_SHOW
                };
                let _ = ShowWindow(hwnd, show_cmd);
                let _ = SetForegroundWindow(hwnd);
            }
            WINDOW_VISIBLE.store(true, Ordering::SeqCst);
            resize_controller_to_client(hwnd);
            return;
        }

        // Clear any stale entry if the HWND vanished externally.
        let stale = APP_WINDOW.with(|cell| cell.borrow_mut().take());
        if let Some(st) = stale {
            cleanup_state_handles(st);
        }

        // Fast runtime probe before creating any window (avoids blank flash on missing runtime).
        if let Err(reason) = check_webview2_runtime() {
            log_fallback(app_dir, &reason);
            on_fallback(port);
            return;
        }

        let hinstance = match unsafe { GetModuleHandleW(None) } {
            Ok(h) => HINSTANCE(h.0),
            Err(e) => {
                log_fallback(app_dir, &format!("GetModuleHandleW failed: {}", e));
                on_fallback(port);
                return;
            }
        };
        ensure_class_registered(hinstance);

        let saved = load_window_placement(config_path);
        let (monitors, virtual_screen) = query_monitors_and_virtual_screen();
        let placement = clamp_window_placement(saved, &monitors, virtual_screen);

        let hwnd = match unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("EftHqAppWindow"),
                w!("EFT HQ"),
                WS_OVERLAPPEDWINDOW,
                placement.x,
                placement.y,
                placement.width,
                placement.height,
                None,
                None,
                hinstance,
                None,
            )
        } {
            Ok(h) => h,
            Err(e) => {
                log_fallback(app_dir, &format!("CreateWindowExW failed: {}", e));
                on_fallback(port);
                return;
            }
        };

        // Apply dark DWM title-bar chrome before ShowWindow to avoid any white flash.
        let _ = apply_dark_title_bar(hwnd);

        let (big_w, big_h, sm_w, sm_h) = unsafe {
            (
                GetSystemMetrics(SM_CXICON),
                GetSystemMetrics(SM_CYICON),
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
            )
        };
        let icon_big = load_icon_from_bytes(ICON_BYTES, big_w, big_h).unwrap_or_default();
        let icon_small = load_icon_from_bytes(ICON_BYTES, sm_w, sm_h).unwrap_or_default();
        unsafe {
            if !icon_big.is_invalid() {
                let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(icon_big.0 as isize));
            }
            if !icon_small.is_invalid() {
                let _ = SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_SMALL as usize), LPARAM(icon_small.0 as isize));
            }
        }

        let state = AppWindowState {
            hwnd,
            icon_big,
            icon_small,
            url: format!("http://127.0.0.1:{}/", port),
            port,
            app_dir: app_dir.to_path_buf(),
            config_path: config_path.to_path_buf(),
            config_fallback: cfg.clone(),
            config_lock,
            last_normal: placement.rect(),
            maximized: placement.maximized,
            hidden: false,
            initializing: true,
            _env: None,
            controller: None,
            webview: None,
            nav_starting_token: None,
            new_window_token: None,
            on_fallback,
        };
        APP_WINDOW.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        unsafe {
            let show_cmd = if placement.maximized {
                SW_SHOWMAXIMIZED
            } else {
                SW_SHOW
            };
            let _ = ShowWindow(hwnd, show_cmd);
            let _ = SetForegroundWindow(hwnd);
        }
        WINDOW_VISIBLE.store(true, Ordering::SeqCst);

        start_webview2_init(hwnd, app_dir);
    }

    /// Reloads the hub page inside the existing WebView2 instance (falling back
    /// to `Navigate` if `Reload` fails). Must be called on the STA tray UI thread.
    pub fn reload() {
        let target = APP_WINDOW.with(|cell| {
            cell.borrow().as_ref().and_then(|st| {
                if st.initializing {
                    return None;
                }
                let wv = st.webview.clone()?;
                Some((wv, st.url.clone()))
            })
        });
        if let Some((webview, url)) = target {
            unsafe {
                if webview.Reload().is_err() {
                    let url_w = to_wide(&url);
                    let _ = webview.Navigate(PCWSTR(url_w.as_ptr()));
                }
            }
        }
    }

    /// Saves placement, closes WebView2, destroys the window, and frees icon handles.
    /// Must be called on the STA tray UI thread during full tray shutdown.
    pub fn destroy() {
        let hwnd = APP_WINDOW.with(|cell| cell.borrow().as_ref().map(|st| st.hwnd));
        if let Some(h) = hwnd {
            save_current_placement(h);
        }
        let taken = APP_WINDOW.with(|cell| cell.borrow_mut().take());
        WINDOW_VISIBLE.store(false, Ordering::SeqCst);
        if let Some(st) = taken {
            cleanup_state_handles(st);
        }
    }

    unsafe extern "system" fn app_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_CLOSE => {
                save_current_placement(hwnd);
                let controller = APP_WINDOW.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let st = guard.as_mut()?;
                    if st.hwnd != hwnd {
                        return None;
                    }
                    st.hidden = true;
                    st.controller.clone()
                });
                WINDOW_VISIBLE.store(false, Ordering::SeqCst);
                if let Some(ctrl) = controller {
                    let _ = ctrl.SetIsVisible(false);
                }
                let _ = ShowWindow(hwnd, SW_HIDE);
                return LRESULT(0);
            }
            WM_SIZE => {
                let kind = wparam.0 as u32;
                if kind != SIZE_MINIMIZED {
                    if kind == SIZE_MAXIMIZED || kind == SIZE_RESTORED {
                        update_tracked_bounds(hwnd);
                    }
                    resize_controller_to_client(hwnd);
                }
                return LRESULT(0);
            }
            WM_MOVE => {
                update_tracked_bounds(hwnd);
                notify_position_changed(hwnd);
                return LRESULT(0);
            }
            WM_EXITSIZEMOVE => {
                save_current_placement(hwnd);
                return LRESULT(0);
            }
            WM_GETMINMAXINFO => {
                if lparam.0 != 0 {
                    let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
                    mmi.ptMinTrackSize.x = MIN_WIDTH;
                    mmi.ptMinTrackSize.y = MIN_HEIGHT;
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                let taken = APP_WINDOW.with(|cell| {
                    let matches = cell
                        .borrow()
                        .as_ref()
                        .map_or(false, |st| st.hwnd == hwnd);
                    if matches {
                        cell.borrow_mut().take()
                    } else {
                        None
                    }
                });
                WINDOW_VISIBLE.store(false, Ordering::SeqCst);
                if let Some(mut st) = taken {
                    detach_webview_handlers(&mut st);
                    if let Some(ctrl) = st.controller.take() {
                        let _ = ctrl.Close();
                    }
                    st.webview = None;
                    st._env = None;
                    if !st.icon_big.is_invalid() {
                        let _ = DestroyIcon(st.icon_big);
                    }
                    if !st.icon_small.is_invalid() {
                        let _ = DestroyIcon(st.icon_small);
                    }
                }
                return LRESULT(0);
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "eft-hq-window-test-{}-{}-{}",
            tag,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn placement_roundtrip_and_invalid_values() {
        let root = json!({
            "logs_dir": "C:\\Games\\EFT\\Logs",
            "port": 47812,
            "window": { "x": 120, "y": 80, "width": 1280, "height": 820, "maximized": true }
        });
        assert_eq!(
            parse_window_placement(&root),
            Some(WindowPlacement {
                x: 120,
                y: 80,
                width: 1280,
                height: 820,
                maximized: true
            })
        );

        let no_max = json!({
            "window": { "x": 10, "y": 20, "width": 900, "height": 600 }
        });
        assert_eq!(parse_window_placement(&no_max).unwrap().maximized, false);

        let bad_size = json!({
            "window": { "x": 10, "y": 20, "width": 0, "height": 600 }
        });
        assert_eq!(parse_window_placement(&bad_size), None);

        let missing = json!({ "port": 47812 });
        assert_eq!(parse_window_placement(&missing), None);
    }

    #[test]
    fn clamp_centers_when_unset_or_offscreen() {
        let mon = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let def = clamp_window_placement(None, &[mon], mon);
        assert_eq!(def.width, DEFAULT_WIDTH);
        assert_eq!(def.height, DEFAULT_HEIGHT);
        assert_eq!(def.x, (1920 - DEFAULT_WIDTH) / 2);
        assert_eq!(def.y, (1040 - DEFAULT_HEIGHT) / 2);
        assert!(!def.maximized);

        let offscreen = WindowPlacement {
            x: -5000,
            y: -3000,
            width: 1000,
            height: 700,
            maximized: false,
        };
        let clamped = clamp_window_placement(Some(offscreen), &[mon], mon);
        assert_eq!(clamped.width, 1000);
        assert_eq!(clamped.height, 700);
        assert_eq!(clamped.x, (1920 - 1000) / 2);
        assert_eq!(clamped.y, (1040 - 700) / 2);
    }

    #[test]
    fn clamp_respects_multimonitor_and_bounds() {
        let primary = ScreenRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1040,
        };
        let secondary = ScreenRect {
            x: 1920,
            y: 0,
            width: 1280,
            height: 720,
        };
        let vs = ScreenRect {
            x: 0,
            y: 0,
            width: 3200,
            height: 1040,
        };

        // Window on secondary monitor, slightly oversized and protruding off right edge.
        let p = WindowPlacement {
            x: 2400,
            y: 50,
            width: 1500,
            height: 900,
            maximized: true,
        };
        let clamped = clamp_window_placement(Some(p), &[primary, secondary], vs);
        assert_eq!(clamped.width, 1280);
        assert_eq!(clamped.height, 720);
        assert_eq!(clamped.x, 1920);
        assert_eq!(clamped.y, 0);
        assert!(clamped.maximized);

        // Window too small gets bumped to minimum.
        let tiny = WindowPlacement {
            x: 100,
            y: 100,
            width: 100,
            height: 80,
            maximized: false,
        };
        let clamped_tiny = clamp_window_placement(Some(tiny), &[primary], primary);
        assert_eq!(clamped_tiny.width, MIN_WIDTH);
        assert_eq!(clamped_tiny.height, MIN_HEIGHT);
        assert_eq!(clamped_tiny.x, 100);
        assert_eq!(clamped_tiny.y, 100);
    }

    #[test]
    fn save_window_placement_preserves_other_config_keys() {
        let dir = tmp_dir("cfg");
        let cfg_path = dir.join("config.json");
        let existing = json!({
            "logs_dir": "C:\\EFT\\Logs",
            "data_dir": "C:\\EFT\\data",
            "port": 47812,
            "utc_offset_minutes": -300,
            "logs_prompted": true,
            "custom_flag": "keep-me"
        });
        fs::write(&cfg_path, serde_json::to_vec_pretty(&existing).unwrap()).unwrap();

        let cfg = Config {
            logs_dir: Some(PathBuf::from("C:\\EFT\\Logs")),
            data_dir: PathBuf::from("C:\\EFT\\data"),
            port: 47812,
            utc_offset_minutes: Some(-300),
        };
        let placement = WindowPlacement {
            x: 200,
            y: 150,
            width: 1366,
            height: 768,
            maximized: false,
        };
        save_window_placement(&cfg_path, &cfg, &placement).unwrap();

        let reloaded: Value =
            serde_json::from_slice(&fs::read(&cfg_path).unwrap()).unwrap();
        assert_eq!(reloaded["logs_dir"], "C:\\EFT\\Logs");
        assert_eq!(reloaded["data_dir"], "C:\\EFT\\data");
        assert_eq!(reloaded["port"], 47812);
        assert_eq!(reloaded["utc_offset_minutes"], -300);
        assert_eq!(reloaded["logs_prompted"], true);
        assert_eq!(reloaded["custom_flag"], "keep-me");
        assert_eq!(parse_window_placement(&reloaded), Some(placement));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_user_data_dir_outside_data() {
        let app_dir = Path::new("C:\\Apps\\eft-hq");
        assert_eq!(
            resolve_user_data_dir(Some("C:\\Users\\Alice\\AppData\\Local"), app_dir),
            PathBuf::from("C:\\Users\\Alice\\AppData\\Local")
                .join("eft-hq")
                .join("webview2")
        );
        assert_eq!(
            resolve_user_data_dir(None, app_dir),
            app_dir.join(".webview2")
        );
        assert_eq!(
            resolve_user_data_dir(Some("   "), app_dir),
            app_dir.join(".webview2")
        );
    }

    #[test]
    fn fallback_log_line_format_and_append() {
        assert_eq!(
            format_log_line("2026-12-29T04:30:00Z", "runtime missing\nline 2"),
            "2026-12-29T04:30:00Z [webview2] runtime missing line 2\n"
        );
        assert_eq!(
            format_log_line("2026-12-29T04:30:00Z", "   "),
            "2026-12-29T04:30:00Z [webview2] unknown reason\n"
        );

        let dir = tmp_dir("log");
        let log_path = dir.join(FALLBACK_LOG_FILENAME);
        append_log_line(&log_path, "2026-12-29T04:30:00Z", "first failure").unwrap();
        append_log_line(&log_path, "2026-12-29T04:31:00Z", "second failure").unwrap();
        let content = fs::read_to_string(&log_path).unwrap();
        assert_eq!(
            content,
            "2026-12-29T04:30:00Z [webview2] first failure\n\
             2026-12-29T04:31:00Z [webview2] second failure\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn navigation_allows_exact_hub_origin_only() {
        let port = 47812;
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812", port),
            NavigationAction::AllowInWebView
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812/", port),
            NavigationAction::AllowInWebView
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812/api/state?tab=quests#top", port),
            NavigationAction::AllowInWebView
        );
        assert_eq!(
            classify_navigation_url("HTTP://127.0.0.1:47812/", port),
            NavigationAction::AllowInWebView
        );
        // Default port equivalence when hub runs on port 80 (including trailing colon).
        assert_eq!(
            classify_navigation_url("http://127.0.0.1/", 80),
            NavigationAction::AllowInWebView
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:/", 80),
            NavigationAction::AllowInWebView
        );
        // Trailing colon on non-80 hub must NOT match hub port 47812.
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:/", port),
            NavigationAction::OpenExternalBrowser
        );
        // Different scheme or port must NOT stay inside hub WebView.
        assert_eq!(
            classify_navigation_url("https://127.0.0.1:47812/", port),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47813/", port),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("http://[::1]:47812/", port),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("http://localhost:47812/", port),
            NavigationAction::OpenExternalBrowser
        );
    }

    #[test]
    fn navigation_opens_external_http_and_https_in_browser() {
        let port = 47812;
        assert_eq!(
            classify_navigation_url(
                "https://escapefromtarkov.fandom.com/wiki/Health_Care_Privacy_-_Part_1",
                port
            ),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("http://example.com/path?a=1#b", port),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("HTTPS://TARKOV.DEV/maps/woods", port),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("https://example.com/@user/profile", port),
            NavigationAction::OpenExternalBrowser
        );
    }

    #[test]
    fn navigation_rejects_spoofed_prefixes_and_malformed_authorities() {
        let port = 47812;
        // Port prefix collision (127.0.0.1:47812 vs 127.0.0.1:478120).
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:478120/", port),
            NavigationAction::Block
        );
        // Spoofed domain suffixes after port or host.
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812.evil.com/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1.evil.com:47812/", port),
            NavigationAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1.:47812/", port),
            NavigationAction::OpenExternalBrowser
        );
        // Userinfo and backslash authority tricks.
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812@evil.com/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http://user@127.0.0.1:47812/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812\\@evil.com/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812\\.evil.com/", port),
            NavigationAction::Block
        );
        // Percent-encoding, extra colons, port 0, missing slashes.
        assert_eq!(
            classify_navigation_url("http://127.0.0.1%2eevil.com/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:47812:80/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http://127.0.0.1:0/", port),
            NavigationAction::Block
        );
        assert_eq!(
            classify_navigation_url("http:/127.0.0.1:47812/", port),
            NavigationAction::Block
        );
    }

    #[test]
    fn navigation_blocks_non_http_schemes_and_control_chars() {
        let port = 47812;
        for blocked in [
            "",
            "   ",
            "about:blank",
            "about:srcdoc",
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "java\tscript:alert(1)",
            "file:///C:/Windows/win.ini",
            "data:text/html,<script>alert(1)</script>",
            "blob:http://127.0.0.1:47812/1234",
            "vbscript:msgbox(1)",
            "mailto:user@example.com",
            "ftp://example.com/file",
            "ms-settings:display",
            "//evil.com/path",
            "https://example.com/\r\nInjected: 1",
            "https://example.com/\0evil",
        ] {
            assert_eq!(
                classify_navigation_url(blocked, port),
                NavigationAction::Block,
                "expected Block for {:?}",
                blocked
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn dark_title_bar_colorrefs_match_ui_tokens_and_apply() {
        use windows::core::w;
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW,
        };

        // ui/style.css: --surf #101114, --text #e8eaee, --line #26282e (COLORREF = 0x00BBGGRR)
        assert_eq!(win::TITLE_BAR_COLOR.0, 0x0014_1110);
        assert_eq!(win::TITLE_TEXT_COLOR.0, 0x00EE_EAE8);
        assert_eq!(win::WINDOW_BORDER_COLOR.0, 0x002E_2826);

        let hinstance = unsafe { GetModuleHandleW(None) }.expect("GetModuleHandleW");
        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!("EFT HQ DWM Test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                200,
                None,
                None,
                hinstance,
                None,
            )
        }
        .expect("CreateWindowExW");
        let res = win::apply_dark_title_bar(hwnd);
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        assert!(
            res.dark_mode_hr >= 0,
            "DWMWA_USE_IMMERSIVE_DARK_MODE failed: attr={} hr=0x{:08x}",
            res.dark_mode_attr,
            res.dark_mode_hr as u32
        );
        // On Windows 11 (build >= 22000), caption/text/border colors should succeed too.
        // Older builds may return E_INVALIDARG cleanly without panicking.
        assert!(
            res.caption_hr >= 0 || res.caption_hr == -2147024809_i32,
            "unexpected DWMWA_CAPTION_COLOR hr=0x{:08x}",
            res.caption_hr as u32
        );
        assert!(
            res.text_hr >= 0 || res.text_hr == -2147024809_i32,
            "unexpected DWMWA_TEXT_COLOR hr=0x{:08x}",
            res.text_hr as u32
        );
        assert!(
            res.border_hr >= 0 || res.border_hr == -2147024809_i32,
            "unexpected DWMWA_BORDER_COLOR hr=0x{:08x}",
            res.border_hr as u32
        );
    }

    #[test]
    fn new_window_classification_never_spawns_second_webview() {
        let port = 47812;
        assert_eq!(
            classify_new_window_url("http://127.0.0.1:47812/#quests", port),
            NewWindowAction::NavigateCurrentWebView
        );
        assert_eq!(
            classify_new_window_url(
                "https://escapefromtarkov.fandom.com/wiki/Debut",
                port
            ),
            NewWindowAction::OpenExternalBrowser
        );
        assert_eq!(
            classify_new_window_url("about:blank", port),
            NewWindowAction::Block
        );
        assert_eq!(
            classify_new_window_url("javascript:window.open('x')", port),
            NewWindowAction::Block
        );
        assert_eq!(
            classify_new_window_url("http://127.0.0.1:47812.evil.com/", port),
            NewWindowAction::Block
        );
    }
}
