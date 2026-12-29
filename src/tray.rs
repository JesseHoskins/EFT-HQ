//! Windows system tray host for eft-hq.
//!
//! Manages a hidden `serve` child process (zero console windows), single-instance
//! mutex, custom tray icon, context menu, native WebView2 app window (with
//! browser fallback), optional HKCU autostart (OFF by default), first-run EFT
//! logs folder detection/picker, and startup/manual auto-updates.

use crate::state::Config;
use std::path::PathBuf;

#[cfg(not(windows))]
pub fn run(_cfg: Config, _config_path: PathBuf) -> Result<(), String> {
    Err("tray mode is only supported on Windows".to_string())
}

#[cfg(windows)]
pub fn run(cfg: Config, config_path: PathBuf) -> Result<(), String> {
    win::run(cfg, config_path)
}

#[cfg(windows)]
mod win {
    use crate::state::{self, Config};
    use crate::update::{self, UpdateCheckResult};
    use crate::window;
    use serde_json::{json, Map, Value};
    use std::fs;
    use std::io::{Read, Write};
    use std::mem::size_of;
    use std::net::{SocketAddr, TcpStream};
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT,
        WPARAM,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW,
        RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, ShellExecuteW, Shell_NotifyIconW, FOS_FORCEFILESYSTEM,
        FOS_PICKFOLDERS, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO, NIIF_WARNING,
        NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, SIGDN_FILESYSPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
        DestroyWindow, DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW,
        GetSystemMetrics, PostMessageW, PostQuitMessage, RegisterWindowMessageW,
        SetForegroundWindow, SetMenuDefaultItem, TrackPopupMenu, TranslateMessage, HCURSOR, HICON,
        MF_CHECKED, MF_ENABLED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG,
        SM_CXSMICON, SM_CYSMICON, SW_SHOWNORMAL, TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WINDOW_EX_STYLE,
        WM_APP, WM_COMMAND, WM_CONTEXTMENU, WM_DESTROY, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP,
        WNDPROC, WS_OVERLAPPED,
    };

    // Thin Win32 shims for APIs gated behind optional `windows` features
    // (`Win32_Security` / `Win32_Graphics_Gdi`) that aren't enabled in Cargo.toml.
    #[repr(C)]
    #[allow(non_snake_case)]
    struct WndClassW {
        style: u32,
        lpfnWndProc: WNDPROC,
        cbClsExtra: i32,
        cbWndExtra: i32,
        hInstance: windows::Win32::Foundation::HINSTANCE,
        hIcon: HICON,
        hCursor: HCURSOR,
        hbrBackground: *mut core::ffi::c_void,
        lpszMenuName: PCWSTR,
        lpszClassName: PCWSTR,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            mutex_attributes: *const core::ffi::c_void,
            initial_owner: i32,
            name: PCWSTR,
        ) -> HANDLE;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(wnd_class: *const WndClassW) -> u16;
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const MUTEX_NAME: &str = "Local\\eft-hq-tray-singleton";
    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_VALUE_NAME: &str = "eft-hq";
    const DEFAULT_EFT_LOGS_DIR: &str = r"C:\Battlestate Games\Escape from Tarkov\Logs";
    const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);

    const TRAY_ICON_ID: u32 = 1;
    const WM_TRAYICON: u32 = WM_APP + 1;
    const WM_BALLOON: u32 = WM_APP + 2;
    const WM_TOOLTIP: u32 = WM_APP + 3;
    const WM_OPEN_WINDOW: u32 = WM_APP + 4;
    const WM_RELOAD_WINDOW: u32 = WM_APP + 5;

    const OPEN_HUB_MSG_NAME: &str = "EftHqOpenHub";
    const TRAY_WINDOW_CLASS: &str = "EftHqTrayWindow";
    const HUB_READY_TIMEOUT: Duration = Duration::from_secs(10);

    const TOOLTIP_DEFAULT: &str = "EFT HQ";
    const TOOLTIP_UPDATE_UNAVAILABLE: &str = "EFT HQ — update check unavailable";

    const IDM_OPEN_HUB: usize = 1001;
    const IDM_REFRESH: usize = 1002;
    const IDM_CAPTURE: usize = 1003;
    const IDM_CHECK_UPDATES: usize = 1004;
    const IDM_AUTOSTART: usize = 1005;
    const IDM_QUIT: usize = 1006;
    const IDM_OPEN_BROWSER: usize = 1007;

    const ICON_BYTES: &[u8] = include_bytes!("../assets/icon.ico");

    static TRAY_STATE: Mutex<Option<Arc<TrayState>>> = Mutex::new(None);

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    struct FlagGuard<'a>(&'a AtomicBool);
    impl Drop for FlagGuard<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }

    struct TrayState {
        hwnd: isize,
        icon_handle: isize,
        wm_taskbar_created: u32,
        wm_open_hub: u32,
        exe_path: PathBuf,
        app_dir: PathBuf,
        config_path: PathBuf,
        config_file_lock: Arc<Mutex<()>>,
        port: u16,
        cfg: Mutex<Config>,
        child: Mutex<Option<Child>>,
        child_op_lock: Mutex<()>,
        opening_hub: AtomicBool,
        updating: AtomicBool,
        quitting: AtomicBool,
        pending_balloon: Mutex<Option<(String, String, bool)>>,
        tooltip: Mutex<String>,
    }

    impl TrayState {
        fn is_child_running(&self) -> bool {
            let Ok(mut guard) = self.child.lock() else {
                return false;
            };
            let Some(child) = guard.as_mut() else {
                return false;
            };
            matches!(child.try_wait(), Ok(None))
        }

        fn wait_for_hub(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            while Instant::now() < deadline {
                if self.quitting.load(Ordering::SeqCst) {
                    return false;
                }
                if http_get_capture(self.port, Duration::from_millis(350)).is_ok() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            false
        }

        fn schedule_reload_if_visible(self: &Arc<Self>) {
            if self.quitting.load(Ordering::SeqCst) || !window::is_visible() {
                return;
            }
            let s = Arc::clone(self);
            std::thread::spawn(move || {
                if !s.wait_for_hub(HUB_READY_TIMEOUT) {
                    return;
                }
                if s.quitting.load(Ordering::SeqCst) || !window::is_visible() {
                    return;
                }
                unsafe {
                    let _ = PostMessageW(
                        HWND(s.hwnd as *mut _),
                        WM_RELOAD_WINDOW,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            });
        }

        fn request_open_hub(self: &Arc<Self>) {
            if self.quitting.load(Ordering::SeqCst) {
                return;
            }
            if self
                .opening_hub
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                if window::is_visible() {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(self.hwnd as *mut _),
                            WM_OPEN_WINDOW,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
                return;
            }
            let s = Arc::clone(self);
            std::thread::spawn(move || {
                let _flag = FlagGuard(&s.opening_hub);
                if s.quitting.load(Ordering::SeqCst) {
                    return;
                }
                let child_up = s.is_child_running();
                let http_up = http_get_capture(s.port, Duration::from_millis(250)).is_ok();
                if !child_up || !http_up {
                    let spawn_err = {
                        let _op = s.child_op_lock.lock();
                        if s.quitting.load(Ordering::SeqCst) {
                            return;
                        }
                        if !s.is_child_running() {
                            s.spawn_child().err()
                        } else {
                            None
                        }
                    };
                    if let Some(e) = spawn_err {
                        s.queue_balloon("EFT HQ", &format!("Failed to start hub: {}", e), true);
                    } else {
                        let _ = s.wait_for_hub(HUB_READY_TIMEOUT);
                    }
                }
                if !s.quitting.load(Ordering::SeqCst) {
                    unsafe {
                        let _ = PostMessageW(
                            HWND(s.hwnd as *mut _),
                            WM_OPEN_WINDOW,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }
            });
        }
        fn spawn_child(&self) -> Result<(), String> {
            let cfg = self
                .cfg
                .lock()
                .map_err(|_| "config mutex poisoned".to_string())?
                .clone();
            let mut cmd = Command::new(&self.exe_path);
            cmd.arg("serve");
            if self.config_path.exists() {
                cmd.arg("--config").arg(&self.config_path);
            }
            cmd.arg("--data-dir")
                .arg(&cfg.data_dir)
                .arg("--port")
                .arg(cfg.port.to_string());
            if let Some(ref logs_dir) = cfg.logs_dir {
                cmd.arg("--logs-dir").arg(logs_dir);
            }
            cmd.creation_flags(CREATE_NO_WINDOW)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            let child = cmd
                .spawn()
                .map_err(|e| format!("failed to spawn hub child: {}", e))?;
            if let Ok(mut guard) = self.child.lock() {
                *guard = Some(child);
            }
            Ok(())
        }

        fn stop_child(&self) {
            let _ = http_post_shutdown(self.port);
            let mut child_opt = self.child.lock().ok().and_then(|mut g| g.take());
            if let Some(ref mut child) = child_opt {
                let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => return,
                        Ok(None) => {
                            if Instant::now() >= deadline {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Err(_) => break,
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }

        fn respawn_child(&self) {
            if !self.quitting.load(Ordering::SeqCst) {
                let _ = self.spawn_child();
            }
        }

        fn restart_child(self: &Arc<Self>) {
            {
                let _op = self.child_op_lock.lock();
                if self.quitting.load(Ordering::SeqCst) {
                    return;
                }
                self.stop_child();
                self.respawn_child();
            }
            self.schedule_reload_if_visible();
        }

        fn queue_balloon(&self, title: &str, body: &str, is_error: bool) {
            if self.quitting.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(mut slot) = self.pending_balloon.lock() {
                *slot = Some((title.to_string(), body.to_string(), is_error));
            }
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd as *mut _),
                    WM_BALLOON,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }

        fn set_tooltip(&self, text: &str) {
            if self.quitting.load(Ordering::SeqCst) {
                return;
            }
            if let Ok(mut slot) = self.tooltip.lock() {
                *slot = text.to_string();
            }
            unsafe {
                let _ = PostMessageW(
                    HWND(self.hwnd as *mut _),
                    WM_TOOLTIP,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }

        fn run_update_check(self: &Arc<Self>, manual: bool) {
            if self
                .updating
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                return;
            }
            let _flag = FlagGuard(&self.updating);
            let res = {
                let _op = self.child_op_lock.lock();
                if self.quitting.load(Ordering::SeqCst) {
                    return;
                }
                update::check_and_update(
                    &self.app_dir,
                    || self.stop_child(),
                    || self.respawn_child(),
                )
            };
            if matches!(res, UpdateCheckResult::Updated { .. }) {
                self.schedule_reload_if_visible();
            }
            let (tooltip, balloon) = format_update_outcome(&res, manual);
            self.set_tooltip(tooltip);
            if let Some((title, body)) = balloon {
                self.queue_balloon(title, &body, false);
            }
        }

        fn handle_first_run_logs(self: &Arc<Self>) {
            let has_logs = self
                .cfg
                .lock()
                .map(|c| c.logs_dir.is_some())
                .unwrap_or(true);
            if has_logs {
                return;
            }

            let default_logs = Path::new(DEFAULT_EFT_LOGS_DIR);
            if default_logs.is_dir() {
                let path = default_logs.to_path_buf();
                let cur_cfg = self.cfg.lock().ok().map(|c| c.clone());
                if let Some(cfg) = cur_cfg {
                    let _guard = self.config_file_lock.lock();
                    let _ = update_config_file(&self.config_path, &cfg, Some(&path), None);
                }
                if let Ok(mut c) = self.cfg.lock() {
                    c.logs_dir = Some(path);
                }
                self.restart_child();
                return;
            }

            if read_logs_prompted(&self.config_path) {
                return;
            }

            let state = Arc::clone(self);
            std::thread::spawn(move || {
                if state.quitting.load(Ordering::SeqCst) {
                    return;
                }
                let picked = pick_logs_folder();
                if state.quitting.load(Ordering::SeqCst) {
                    return;
                }
                let cur_cfg = state.cfg.lock().ok().map(|c| c.clone());
                if let Some(cfg) = cur_cfg {
                    let _guard = state.config_file_lock.lock();
                    let _ = update_config_file(
                        &state.config_path,
                        &cfg,
                        picked.as_deref(),
                        Some(true),
                    );
                }
                if let Some(path) = picked {
                    if let Ok(mut c) = state.cfg.lock() {
                        c.logs_dir = Some(path);
                    }
                    state.restart_child();
                }
            });
        }
    }

    fn get_state() -> Option<Arc<TrayState>> {
        TRAY_STATE.lock().ok().and_then(|g| g.clone())
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_utf16(dst: &mut [u16], s: &str) {
        dst.fill(0);
        let max_units = dst.len().saturating_sub(1);
        for (i, u) in s.encode_utf16().take(max_units).enumerate() {
            dst[i] = u;
        }
    }

    fn open_browser(port: u16) {
        let url = to_wide(&format!("http://127.0.0.1:{}/", port));
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(url.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    fn load_embedded_icon() -> Option<HICON> {
        unsafe {
            let target_w = GetSystemMetrics(SM_CXSMICON).max(16);
            let target_h = GetSystemMetrics(SM_CYSMICON).max(16);
            window::load_icon_from_bytes(ICON_BYTES, target_w, target_h)
        }
    }

    fn base_nid(hwnd: HWND) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            ..Default::default()
        }
    }

    fn add_tray_icon(hwnd: HWND, icon: HICON) {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAYICON;
        nid.hIcon = icon;
        copy_utf16(&mut nid.szTip, "EFT HQ");
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    fn remove_tray_icon(hwnd: HWND) {
        let nid = base_nid(hwnd);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        }
    }

    fn show_balloon(hwnd: HWND, title: &str, body: &str, is_error: bool) {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = if is_error { NIIF_WARNING } else { NIIF_INFO };
        copy_utf16(&mut nid.szInfoTitle, title);
        copy_utf16(&mut nid.szInfo, body);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn update_tray_tooltip(hwnd: HWND, tip: &str) {
        let mut nid = base_nid(hwnd);
        nid.uFlags = NIF_TIP;
        copy_utf16(&mut nid.szTip, tip);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    fn format_update_outcome(
        res: &UpdateCheckResult,
        manual: bool,
    ) -> (&'static str, Option<(&'static str, String)>) {
        match res {
            UpdateCheckResult::UpToDate { current } => {
                let balloon = manual
                    .then(|| ("EFT HQ", format!("Already up to date ({}).", current)));
                (TOOLTIP_DEFAULT, balloon)
            }
            UpdateCheckResult::Updated { from, to } => {
                let balloon = manual.then(|| {
                    let msg = match from {
                        Some(f) => format!("Updated {} to {} — hub restarted.", f, to),
                        None => format!("Updated to {} — hub restarted.", to),
                    };
                    ("EFT HQ", msg)
                });
                (TOOLTIP_DEFAULT, balloon)
            }
            // Failures are always quiet (no modal, toast, or warning balloon):
            // reflect unavailability solely in the tray tooltip.
            UpdateCheckResult::Skipped { .. } => (TOOLTIP_UPDATE_UNAVAILABLE, None),
        }
    }

    fn read_logs_prompted(config_path: &Path) -> bool {
        let Ok(bytes) = fs::read(config_path) else {
            return false;
        };
        serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.get("logs_prompted").and_then(|b| b.as_bool()))
            .unwrap_or(false)
    }

    fn update_config_file(
        config_path: &Path,
        cfg: &Config,
        logs_dir: Option<&Path>,
        logs_prompted: Option<bool>,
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
        if let Some(dir) = logs_dir {
            map.insert("logs_dir".to_string(), json!(dir.to_string_lossy()));
        }
        if let Some(prompted) = logs_prompted {
            map.insert("logs_prompted".to_string(), json!(prompted));
        }
        if let Some(parent) = config_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = fs::create_dir_all(parent);
            }
        }
        let encoded = serde_json::to_vec_pretty(&Value::Object(map)).map_err(|e| e.to_string())?;
        state::atomic_write(config_path, &encoded).map_err(|e| e.to_string())
    }

    fn pick_logs_folder() -> Option<PathBuf> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            let result = (|| -> Option<PathBuf> {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
                let opts = dialog.GetOptions().ok()?;
                dialog
                    .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                    .ok()?;
                dialog
                    .SetTitle(w!("Select Escape from Tarkov Logs folder"))
                    .ok()?;
                if dialog.Show(None).is_err() {
                    return None;
                }
                let item = dialog.GetResult().ok()?;
                let pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                let path = pwstr.to_string().ok().map(PathBuf::from);
                CoTaskMemFree(Some(pwstr.0 as *const _));
                path
            })();
            if should_uninit {
                CoUninitialize();
            }
            result
        }
    }

    fn is_autostart_enabled() -> bool {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(RUN_VALUE_NAME);
        unsafe {
            let mut hkey = HKEY::default();
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(subkey.as_ptr()),
                0,
                KEY_QUERY_VALUE,
                &mut hkey,
            )
            .is_err()
            {
                return false;
            }
            let mut buf_len: u32 = 0;
            let status = RegQueryValueExW(
                hkey,
                PCWSTR(name.as_ptr()),
                None,
                None,
                None,
                Some(&mut buf_len),
            );
            let _ = RegCloseKey(hkey);
            status.is_ok() && buf_len > 2
        }
    }

    fn set_autostart_enabled(exe_path: &Path, enabled: bool) -> Result<(), String> {
        let subkey = to_wide(RUN_SUBKEY);
        let name = to_wide(RUN_VALUE_NAME);
        unsafe {
            let mut hkey = HKEY::default();
            if enabled {
                let res = RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), &mut hkey);
                if res.is_err() {
                    return Err(format!("RegCreateKeyW failed: {:?}", res));
                }
                let val_str = format!("\"{}\" tray", exe_path.display());
                let val_wide = to_wide(&val_str);
                let byte_len = val_wide.len() * size_of::<u16>();
                let bytes = std::slice::from_raw_parts(val_wide.as_ptr() as *const u8, byte_len);
                let set_res = RegSetValueExW(hkey, PCWSTR(name.as_ptr()), 0, REG_SZ, Some(bytes));
                let _ = RegCloseKey(hkey);
                if set_res.is_err() {
                    return Err(format!("RegSetValueExW failed: {:?}", set_res));
                }
            } else {
                let res = RegOpenKeyExW(
                    HKEY_CURRENT_USER,
                    PCWSTR(subkey.as_ptr()),
                    0,
                    KEY_SET_VALUE,
                    &mut hkey,
                );
                if res.is_ok() {
                    let _ = RegDeleteValueW(hkey, PCWSTR(name.as_ptr()));
                    let _ = RegCloseKey(hkey);
                }
            }
        }
        Ok(())
    }

    fn decode_chunked(mut src: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        loop {
            let Some(pos) = src.windows(2).position(|w| w == b"\r\n") else {
                break;
            };
            let line = String::from_utf8_lossy(&src[..pos]);
            let size_hex = line.split(';').next().unwrap_or("").trim();
            let Ok(chunk_len) = usize::from_str_radix(size_hex, 16) else {
                break;
            };
            src = &src[pos + 2..];
            if chunk_len == 0 || src.len() < chunk_len {
                break;
            }
            out.extend_from_slice(&src[..chunk_len]);
            src = &src[chunk_len..];
            if src.starts_with(b"\r\n") {
                src = &src[2..];
            }
        }
        out
    }

    fn http_request(
        port: u16,
        method: &str,
        path: &str,
        body: Option<&str>,
        timeout: Duration,
    ) -> Result<(u16, String), String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&addr, timeout).map_err(|e| e.to_string())?;
        let _ = stream.set_read_timeout(Some(timeout));
        let _ = stream.set_write_timeout(Some(timeout));

        let payload = body.unwrap_or("");
        let req = if body.is_some() {
            format!(
                "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                method,
                path,
                port,
                payload.len(),
                payload
            )
        } else {
            format!(
                "{} {} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                method, path, port
            )
        };
        stream
            .write_all(req.as_bytes())
            .map_err(|e| e.to_string())?;
        let _ = stream.flush();

        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(|e| e.to_string())?;

        let (header_bytes, body_bytes) = if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            (&raw[..pos], &raw[pos + 4..])
        } else if let Some(pos) = raw.windows(2).position(|w| w == b"\n\n") {
            (&raw[..pos], &raw[pos + 2..])
        } else {
            return Err("invalid HTTP response".to_string());
        };

        let header_str = String::from_utf8_lossy(header_bytes);
        let status = header_str
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(|| "missing HTTP status code".to_string())?;

        let is_chunked = header_str
            .lines()
            .any(|l| l.to_ascii_lowercase().contains("transfer-encoding:") && l.to_ascii_lowercase().contains("chunked"));
        let decoded = if is_chunked {
            decode_chunked(body_bytes)
        } else {
            body_bytes.to_vec()
        };
        let body_str = String::from_utf8_lossy(&decoded).to_string();
        Ok((status, body_str))
    }

    fn http_get_capture(port: u16, timeout: Duration) -> Result<bool, String> {
        let (status, body) = http_request(port, "GET", "/api/capture", None, timeout)?;
        if status != 200 {
            return Err(format!("GET /api/capture returned {}", status));
        }
        let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        v.get("enabled")
            .and_then(|x| x.as_bool())
            .ok_or_else(|| "missing enabled field".to_string())
    }

    fn http_patch_capture(port: u16, enabled: bool) -> Result<(), String> {
        let body = format!("{{\"enabled\":{}}}", if enabled { "true" } else { "false" });
        let (status, _) = http_request(
            port,
            "PATCH",
            "/api/capture",
            Some(&body),
            Duration::from_secs(3),
        )?;
        if status != 200 {
            return Err(format!("PATCH /api/capture returned {}", status));
        }
        Ok(())
    }

    fn http_post_refresh(port: u16) -> Result<(), String> {
        let (status, _) =
            http_request(port, "POST", "/api/refresh", None, Duration::from_secs(15))?;
        if status != 200 {
            return Err(format!("POST /api/refresh returned {}", status));
        }
        Ok(())
    }

    fn http_post_shutdown(port: u16) -> Result<(), String> {
        let (status, _) =
            http_request(port, "POST", "/api/shutdown", None, Duration::from_secs(1))?;
        if status != 200 {
            return Err(format!("POST /api/shutdown returned {}", status));
        }
        Ok(())
    }

    fn show_context_menu(hwnd: HWND, state: &TrayState) {
        let capture_on = http_get_capture(state.port, Duration::from_millis(400)).unwrap_or(false);
        let autostart_on = is_autostart_enabled();
        let updating = state.updating.load(Ordering::SeqCst);

        unsafe {
            let Ok(menu) = CreatePopupMenu() else {
                return;
            };
            let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_HUB, w!("Open hub"));
            let _ = SetMenuDefaultItem(menu, IDM_OPEN_HUB as u32, 0);
            let _ = AppendMenuW(menu, MF_STRING, IDM_OPEN_BROWSER, w!("Open in browser"));
            let _ = AppendMenuW(menu, MF_STRING, IDM_REFRESH, w!("Refresh"));
            let cap_flags = MF_STRING | if capture_on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, cap_flags, IDM_CAPTURE, w!("Capture"));
            let upd_flags = MF_STRING | if updating { MF_GRAYED } else { MF_ENABLED };
            let _ = AppendMenuW(menu, upd_flags, IDM_CHECK_UPDATES, w!("Check for updates"));
            let auto_flags = MF_STRING | if autostart_on { MF_CHECKED } else { MF_UNCHECKED };
            let _ = AppendMenuW(menu, auto_flags, IDM_AUTOSTART, w!("Start with Windows"));
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, IDM_QUIT, w!("Quit"));

            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
                pt.x,
                pt.y,
                0,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
        }
    }

    fn handle_command(hwnd: HWND, id: usize, state: &Arc<TrayState>) {
        match id {
            IDM_OPEN_HUB => state.request_open_hub(),
            IDM_OPEN_BROWSER => open_browser(state.port),
            IDM_REFRESH => {
                let port = state.port;
                std::thread::spawn(move || {
                    let _ = http_post_refresh(port);
                });
            }
            IDM_CAPTURE => {
                let port = state.port;
                std::thread::spawn(move || {
                    let cur = http_get_capture(port, Duration::from_secs(1)).unwrap_or(false);
                    let _ = http_patch_capture(port, !cur);
                });
            }
            IDM_CHECK_UPDATES => {
                let s = Arc::clone(state);
                std::thread::spawn(move || {
                    s.run_update_check(true);
                });
            }
            IDM_AUTOSTART => {
                let cur = is_autostart_enabled();
                let _ = set_autostart_enabled(&state.exe_path, !cur);
            }
            IDM_QUIT => {
                state.quitting.store(true, Ordering::SeqCst);
                window::destroy();
                remove_tray_icon(hwnd);
                {
                    let _op = state.child_op_lock.lock();
                    state.stop_child();
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
            _ => {}
        }
    }

    unsafe extern "system" fn wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if let Some(state) = get_state() {
            if state.wm_taskbar_created != 0 && msg == state.wm_taskbar_created {
                add_tray_icon(hwnd, HICON(state.icon_handle as *mut _));
                if let Ok(tip) = state.tooltip.lock() {
                    if tip.as_str() != TOOLTIP_DEFAULT {
                        update_tray_tooltip(hwnd, &tip);
                    }
                }
                return LRESULT(0);
            }
            if state.wm_open_hub != 0 && msg == state.wm_open_hub {
                state.request_open_hub();
                return LRESULT(0);
            }
            match msg {
                WM_TRAYICON => {
                    let ev = (lparam.0 & 0xFFFF) as u32;
                    match ev {
                        WM_LBUTTONDBLCLK => state.request_open_hub(),
                        WM_RBUTTONUP | WM_CONTEXTMENU => show_context_menu(hwnd, &state),
                        _ => {}
                    }
                    return LRESULT(0);
                }
                WM_OPEN_WINDOW => {
                    if let Some(cfg) = state.cfg.lock().ok().map(|c| c.clone()) {
                        window::open_or_focus(
                            state.port,
                            &state.app_dir,
                            &state.config_path,
                            &cfg,
                            Arc::clone(&state.config_file_lock),
                            Arc::new(open_browser),
                        );
                    }
                    return LRESULT(0);
                }
                WM_RELOAD_WINDOW => {
                    window::reload();
                    return LRESULT(0);
                }
                WM_BALLOON => {
                    let payload = state.pending_balloon.lock().ok().and_then(|mut g| g.take());
                    if let Some((title, body, is_error)) = payload {
                        show_balloon(hwnd, &title, &body, is_error);
                    }
                    return LRESULT(0);
                }
                WM_TOOLTIP => {
                    if let Ok(tip) = state.tooltip.lock() {
                        update_tray_tooltip(hwnd, &tip);
                    }
                    return LRESULT(0);
                }
                WM_COMMAND => {
                    let id = wparam.0 & 0xFFFF;
                    handle_command(hwnd, id, &state);
                    return LRESULT(0);
                }
                WM_DESTROY => {
                    remove_tray_icon(hwnd);
                    PostQuitMessage(0);
                    return LRESULT(0);
                }
                _ => {}
            }
        } else if msg == WM_DESTROY {
            remove_tray_icon(hwnd);
            PostQuitMessage(0);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run(cfg: Config, config_path: PathBuf) -> Result<(), String> {
        let exe_path =
            std::env::current_exe().map_err(|e| format!("cannot locate current exe: {}", e))?;
        let app_dir = exe_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let port = cfg.port;

        // Single-instance guard: if another tray instance is running, notify it
        // to open the hub window (falling back to the browser if not found) and exit.
        let open_hub_msg_name = to_wide(OPEN_HUB_MSG_NAME);
        let wm_open_hub = unsafe { RegisterWindowMessageW(PCWSTR(open_hub_msg_name.as_ptr())) };
        let mutex_name = to_wide(MUTEX_NAME);
        let mutex_handle = unsafe {
            CreateMutexW(core::ptr::null(), 0, PCWSTR(mutex_name.as_ptr()))
        };
        if mutex_handle.is_invalid() || mutex_handle.0.is_null() {
            return Err("CreateMutexW failed".to_string());
        }
        let already_exists = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
        let _mutex_guard = HandleGuard(mutex_handle);
        if already_exists {
            let class_w = to_wide(TRAY_WINDOW_CLASS);
            let notified = unsafe {
                match FindWindowW(PCWSTR(class_w.as_ptr()), PCWSTR::null()) {
                    Ok(existing) if !existing.is_invalid() && wm_open_hub != 0 => {
                        PostMessageW(existing, wm_open_hub, WPARAM(0), LPARAM(0)).is_ok()
                    }
                    _ => false,
                }
            };
            if !notified {
                open_browser(port);
            }
            return Ok(());
        }

        // Initialize STA COM on the tray UI thread before creating WebView2.
        let co_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let _com_guard = ComGuard(co_hr.is_ok());

        update::cleanup_old_exe(&app_dir);

        let hinstance = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW failed: {}", e))?;
        let class_name = w!("EftHqTrayWindow");
        let wc = WndClassW {
            style: 0,
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance.into(),
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: core::ptr::null_mut(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: class_name,
        };
        unsafe {
            let _ = RegisterClassW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                w!("EFT HQ"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                hinstance,
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW failed: {}", e))?;

        let wm_taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let icon = load_embedded_icon().unwrap_or_default();

        let state = Arc::new(TrayState {
            hwnd: hwnd.0 as isize,
            icon_handle: icon.0 as isize,
            wm_taskbar_created,
            wm_open_hub,
            exe_path,
            app_dir,
            config_path,
            config_file_lock: Arc::new(Mutex::new(())),
            port,
            cfg: Mutex::new(cfg),
            child: Mutex::new(None),
            child_op_lock: Mutex::new(()),
            opening_hub: AtomicBool::new(false),
            updating: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            pending_balloon: Mutex::new(None),
            tooltip: Mutex::new(TOOLTIP_DEFAULT.to_string()),
        });
        if let Ok(mut slot) = TRAY_STATE.lock() {
            *slot = Some(Arc::clone(&state));
        }

        add_tray_icon(hwnd, icon);

        // Spawn the hidden hub child process immediately.
        {
            let _op = state.child_op_lock.lock();
            if let Err(e) = state.spawn_child() {
                state.queue_balloon("EFT HQ", &format!("Failed to start hub: {}", e), true);
            }
        }

        // Background startup flow: first-run logs detection/picker, wait for hub, silent update check.
        let bg = Arc::clone(&state);
        std::thread::spawn(move || {
            bg.handle_first_run_logs();
            if !bg.wait_for_hub(HUB_READY_TIMEOUT) && bg.quitting.load(Ordering::SeqCst) {
                return;
            }
            if !bg.quitting.load(Ordering::SeqCst) {
                bg.run_update_check(false);
            }
        });

        // Standard Win32 message loop.
        unsafe {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Ensure cleanup on exit regardless of how the loop terminated.
        // Destroy WebView2 window before `_com_guard` calls CoUninitialize.
        state.quitting.store(true, Ordering::SeqCst);
        window::destroy();
        remove_tray_icon(hwnd);
        {
            let _op = state.child_op_lock.lock();
            state.stop_child();
        }
        if !icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(icon);
            }
        }
        if let Ok(mut slot) = TRAY_STATE.lock() {
            *slot = None;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn update_outcome_is_quiet_on_failure() {
            let skipped = UpdateCheckResult::Skipped {
                reason: "HTTP 404".to_string(),
            };
            assert_eq!(
                format_update_outcome(&skipped, false),
                (TOOLTIP_UPDATE_UNAVAILABLE, None)
            );
            assert_eq!(
                format_update_outcome(&skipped, true),
                (TOOLTIP_UPDATE_UNAVAILABLE, None)
            );

            let up_to_date = UpdateCheckResult::UpToDate {
                current: "48050f0".to_string(),
            };
            assert_eq!(
                format_update_outcome(&up_to_date, false),
                (TOOLTIP_DEFAULT, None)
            );
            assert_eq!(
                format_update_outcome(&up_to_date, true),
                (
                    TOOLTIP_DEFAULT,
                    Some(("EFT HQ", "Already up to date (48050f0).".to_string()))
                )
            );

            let updated = UpdateCheckResult::Updated {
                from: Some("48050f0".to_string()),
                to: "a8fb8a2".to_string(),
            };
            assert_eq!(
                format_update_outcome(&updated, false),
                (TOOLTIP_DEFAULT, None)
            );
            assert_eq!(
                format_update_outcome(&updated, true),
                (
                    TOOLTIP_DEFAULT,
                    Some((
                        "EFT HQ",
                        "Updated 48050f0 to a8fb8a2 — hub restarted.".to_string()
                    ))
                )
            );
        }
    }
}
