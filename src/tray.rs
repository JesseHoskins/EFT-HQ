//! Windows system tray host for eft-hq.
//!
//! Manages a hidden `serve` child process (zero console windows), single-instance
//! mutex, custom tray icon, context menu, native WebView2 app window (with
//! browser fallback), optional HKCU autostart (OFF by default), first-run EFT
//! logs folder detection/picker, and startup/manual auto-updates.

use crate::state::Config;
use std::path::{Path, PathBuf};

/// Parsed tray startup flags (including post-update relaunch handoff options).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayLaunchOptions {
    pub hidden: bool,
    pub open_hub: bool,
    pub relaunch: bool,
    pub wait_pid: Option<u32>,
    pub skip_startup_update: bool,
    pub updated_from: Option<String>,
    pub updated_to: Option<String>,
}

/// Parse tray-specific CLI flags from argv (excluding program name).
pub fn parse_tray_launch_options(args: &[String]) -> TrayLaunchOptions {
    let mut opts = TrayLaunchOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--hidden" => {
                opts.hidden = true;
                opts.open_hub = false;
                i += 1;
            }
            "--open-hub" => {
                if !opts.hidden {
                    opts.open_hub = true;
                }
                i += 1;
            }
            "--relaunch" => {
                opts.relaunch = true;
                opts.skip_startup_update = true;
                i += 1;
            }
            "--skip-startup-update" => {
                opts.skip_startup_update = true;
                i += 1;
            }
            "--wait-pid" => {
                if let Some(pid) = args.get(i + 1).and_then(|s| s.parse::<u32>().ok()) {
                    if pid != 0 {
                        opts.wait_pid = Some(pid);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--updated-from" => {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        opts.updated_from = Some(val.clone());
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            "--updated-to" => {
                if let Some(val) = args.get(i + 1) {
                    if !val.trim().is_empty() {
                        opts.updated_to = Some(val.clone());
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    opts
}

/// Build the argv passed to the replacement `eft-hq.exe` when relaunching the tray
/// after a self-update. Preserves window visibility (`--open-hub` vs `--hidden`)
/// and runtime config flags cleanly without going through `cmd.exe`.
pub fn build_relaunch_args(
    was_visible: bool,
    current_pid: u32,
    config_path: &Path,
    cfg: &Config,
    notify: Option<(Option<&str>, &str)>,
) -> Vec<String> {
    let mut args = vec![
        "tray".to_string(),
        "--relaunch".to_string(),
        "--wait-pid".to_string(),
        current_pid.to_string(),
        "--skip-startup-update".to_string(),
        if was_visible {
            "--open-hub".to_string()
        } else {
            "--hidden".to_string()
        },
    ];
    if config_path.exists() {
        args.push("--config".to_string());
        args.push(config_path.to_string_lossy().into_owned());
    }
    args.push("--data-dir".to_string());
    args.push(cfg.data_dir.to_string_lossy().into_owned());
    args.push("--port".to_string());
    args.push(cfg.port.to_string());
    if let Some(ref logs_dir) = cfg.logs_dir {
        args.push("--logs-dir".to_string());
        args.push(logs_dir.to_string_lossy().into_owned());
    }
    if let Some((from, to)) = notify {
        if let Some(f) = from {
            args.push("--updated-from".to_string());
            args.push(f.to_string());
        }
        args.push("--updated-to".to_string());
        args.push(to.to_string());
    }
    args
}

#[cfg(not(windows))]
pub fn run(_cfg: Config, _config_path: PathBuf) -> Result<(), String> {
    Err("tray mode is only supported on Windows".to_string())
}

#[cfg(not(windows))]
pub fn pick_logs_folder_native() -> Result<Option<PathBuf>, String> {
    Err("native folder picker is not supported on this platform".to_string())
}

#[cfg(not(windows))]
pub fn is_autostart_enabled() -> bool {
    false
}

#[cfg(not(windows))]
pub fn set_autostart_enabled(_enabled: bool) -> Result<(), String> {
    Err("Start with Windows is only supported on Windows".to_string())
}

#[cfg(windows)]
pub fn run(cfg: Config, config_path: PathBuf) -> Result<(), String> {
    win::run(cfg, config_path)
}

#[cfg(windows)]
pub fn pick_logs_folder_native() -> Result<Option<PathBuf>, String> {
    win::pick_logs_folder_native()
}

#[cfg(windows)]
pub fn is_autostart_enabled() -> bool {
    win::is_autostart_enabled()
}

#[cfg(windows)]
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let exe_path =
        std::env::current_exe().map_err(|e| format!("cannot locate current exe: {}", e))?;
    win::set_autostart_enabled(&exe_path, enabled)
}

#[cfg(windows)]
mod win {
    use super::{build_relaunch_args, parse_tray_launch_options};
    use crate::state::{self, Config};
    use crate::update::{self, UpdateCheckResult};
    use crate::window;
    use serde_json::Value;
    use std::io::{Read, Write};
    use std::mem::size_of;
    use std::net::{SocketAddr, TcpListener, TcpStream};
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
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> HANDLE;
        fn WaitForSingleObject(handle: HANDLE, milliseconds: u32) -> u32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(wnd_class: *const WndClassW) -> u16;
    }

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const MUTEX_NAME: &str = "Local\\eft-hq-tray-singleton";
    const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_VALUE_NAME: &str = "eft-hq";
    const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
    const PORT_RELEASE_TIMEOUT: Duration = Duration::from_secs(5);
    const RELAUNCH_MUTEX_TIMEOUT: Duration = Duration::from_secs(20);
    const OLD_PID_WAIT_TIMEOUT: Duration = Duration::from_secs(10);

    const TRAY_ICON_ID: u32 = 1;
    const WM_TRAYICON: u32 = WM_APP + 1;
    const WM_BALLOON: u32 = WM_APP + 2;
    const WM_TOOLTIP: u32 = WM_APP + 3;
    const WM_OPEN_WINDOW: u32 = WM_APP + 4;
    const WM_RELOAD_WINDOW: u32 = WM_APP + 5;
    const WM_RELAUNCH_TRAY: u32 = WM_APP + 6;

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

    struct HandleGuard(isize);
    impl HandleGuard {
        fn new(h: HANDLE) -> Self {
            Self(h.0 as isize)
        }
    }
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(HANDLE(self.0 as *mut _));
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
        mutex_guard: Mutex<Option<HandleGuard>>,
        opening_hub: AtomicBool,
        updating: AtomicBool,
        relaunching: AtomicBool,
        relaunched_ok: AtomicBool,
        quitting: AtomicBool,
        pending_relaunch: Mutex<Option<(Option<String>, String, bool)>>,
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
        fn target_exe_path(&self) -> PathBuf {
            let candidate = self.app_dir.join("eft-hq.exe");
            if candidate.is_file() {
                candidate
            } else {
                self.exe_path.clone()
            }
        }

        fn spawn_child(&self) -> Result<(), String> {
            let cfg = self
                .cfg
                .lock()
                .map_err(|_| "config mutex poisoned".to_string())?
                .clone();
            let mut cmd = Command::new(self.target_exe_path());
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
            cmd.current_dir(&self.app_dir)
                .creation_flags(CREATE_NO_WINDOW)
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

        fn spawn_child_with_retry(&self, max_attempts: usize) -> Result<(), String> {
            let mut last_err = None;
            for attempt in 1..=max_attempts {
                if self.quitting.load(Ordering::SeqCst) {
                    return Ok(());
                }
                match self.spawn_child() {
                    Ok(()) => {
                        std::thread::sleep(Duration::from_millis(120));
                        let exited = self.child.lock().ok().and_then(|mut g| {
                            let status = g.as_mut().and_then(|c| c.try_wait().ok().flatten());
                            if status.is_some() {
                                let _ = g.take();
                            }
                            status
                        });
                        if let Some(status) = exited {
                            let msg = format!(
                                "hub child exited immediately (status={status}, attempt {attempt}/{max_attempts})"
                            );
                            update::log_update_event(&self.app_dir, &msg);
                            last_err = Some(msg);
                            let _ = wait_for_port_free(self.port, Duration::from_secs(2));
                        } else {
                            return Ok(());
                        }
                    }
                    Err(e) => {
                        let msg = format!(
                            "hub child spawn failed (attempt {attempt}/{max_attempts}): {e}"
                        );
                        update::log_update_event(&self.app_dir, &msg);
                        last_err = Some(msg);
                    }
                }
                if attempt < max_attempts {
                    std::thread::sleep(Duration::from_millis(150 * attempt as u64));
                }
            }
            Err(last_err.unwrap_or_else(|| "failed to respawn hub child".to_string()))
        }

        fn stop_child(&self) {
            let _ = http_post_shutdown(self.port);
            let mut child_opt = self.child.lock().ok().and_then(|mut g| g.take());
            if let Some(ref mut child) = child_opt {
                let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
                let mut exited = false;
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => {
                            exited = true;
                            break;
                        }
                        Ok(None) => {
                            if Instant::now() >= deadline {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Err(_) => break,
                    }
                }
                if !exited {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
            if !wait_for_port_free(self.port, PORT_RELEASE_TIMEOUT) {
                update::log_update_event(
                    &self.app_dir,
                    &format!("port {} still bound after shutdown timeout", self.port),
                );
            }
        }

        fn respawn_child(&self) {
            if self.quitting.load(Ordering::SeqCst) {
                return;
            }
            if let Err(e) = self.spawn_child_with_retry(4) {
                update::log_update_event(&self.app_dir, &format!("ERROR: respawn failed: {e}"));
                self.queue_balloon("EFT HQ", &format!("Failed to restart hub: {}", e), true);
            }
        }

        fn release_singleton_mutex(&self) {
            if let Ok(mut slot) = self.mutex_guard.lock() {
                let _ = slot.take();
            }
        }

        fn perform_relaunch(self: &Arc<Self>, hwnd: HWND) {
            if self.quitting.load(Ordering::SeqCst) {
                self.relaunching.store(false, Ordering::SeqCst);
                return;
            }
            let meta = self
                .pending_relaunch
                .lock()
                .ok()
                .and_then(|mut g| g.take())
                .unwrap_or((None, "latest".to_string(), false));
            let (from, to, manual) = meta;
            let was_visible = window::is_visible();
            let current_pid = std::process::id();
            let cfg_opt = self.cfg.lock().ok().map(|c| c.clone());
            let Some(cfg) = cfg_opt else {
                update::log_update_event(
                    &self.app_dir,
                    "ERROR: relaunch aborted (config mutex poisoned); respawning hub",
                );
                self.relaunching.store(false, Ordering::SeqCst);
                let s = Arc::clone(self);
                std::thread::spawn(move || {
                    let _op = s.child_op_lock.lock();
                    s.respawn_child();
                });
                return;
            };
            let notify = manual.then_some((from.as_deref(), to.as_str()));
            let args = build_relaunch_args(
                was_visible,
                current_pid,
                &self.config_path,
                &cfg,
                notify,
            );
            update::log_update_event(
                &self.app_dir,
                &format!(
                    "relaunching new tray (old_pid={current_pid}, was_visible={was_visible}, to={to})"
                ),
            );

            // Cleanly tear down WebView2 (releasing %LOCALAPPDATA%\eft-hq\webview2),
            // remove the old tray icon, and release the single-instance mutex so even
            // an older replacement binary acquires the mutex cleanly with zero race.
            window::destroy();
            remove_tray_icon(hwnd);
            self.release_singleton_mutex();

            let target_exe = self.target_exe_path();
            match spawn_relaunch_with_retry(&target_exe, &self.app_dir, &args) {
                Ok(new_pid) => {
                    update::log_update_event(
                        &self.app_dir,
                        &format!("relaunched new tray ok (new_pid={new_pid}, was_visible={was_visible})"),
                    );
                    self.relaunched_ok.store(true, Ordering::SeqCst);
                    self.quitting.store(true, Ordering::SeqCst);
                    unsafe {
                        let _ = DestroyWindow(hwnd);
                    }
                }
                Err(e) => {
                    update::log_update_event(
                        &self.app_dir,
                        &format!("ERROR: tray relaunch failed: {e}; restoring current tray"),
                    );
                    if let Ok(MutexAcquire::Acquired(guard)) =
                        acquire_singleton_mutex(false, Duration::ZERO)
                    {
                        if let Ok(mut slot) = self.mutex_guard.lock() {
                            *slot = Some(guard);
                        }
                    }
                    add_tray_icon(hwnd, HICON(self.icon_handle as *mut _));
                    if was_visible {
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_OPEN_WINDOW, WPARAM(0), LPARAM(0));
                        }
                    }
                    self.relaunching.store(false, Ordering::SeqCst);
                    let s = Arc::clone(self);
                    std::thread::spawn(move || {
                        let _op = s.child_op_lock.lock();
                        s.respawn_child();
                        s.schedule_reload_if_visible();
                    });
                    self.queue_balloon(
                        "EFT HQ",
                        "Update installed, but tray relaunch failed — still running current session.",
                        true,
                    );
                }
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
            if self.relaunching.load(Ordering::SeqCst) {
                return;
            }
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
                update::check_and_update_defer_respawn_on_success(
                    &self.app_dir,
                    || self.stop_child(),
                    || self.respawn_child(),
                )
            };
            if let UpdateCheckResult::Updated { from, to } = res {
                if self.quitting.load(Ordering::SeqCst) {
                    return;
                }
                if let Ok(mut slot) = self.pending_relaunch.lock() {
                    *slot = Some((from, to, manual));
                }
                self.relaunching.store(true, Ordering::SeqCst);
                let posted = unsafe {
                    PostMessageW(
                        HWND(self.hwnd as *mut _),
                        WM_RELAUNCH_TRAY,
                        WPARAM(0),
                        LPARAM(0),
                    )
                    .is_ok()
                };
                if !posted {
                    update::log_update_event(
                        &self.app_dir,
                        "ERROR: failed to post WM_RELAUNCH_TRAY; respawning hub on current tray",
                    );
                    self.relaunching.store(false, Ordering::SeqCst);
                    let _op = self.child_op_lock.lock();
                    self.respawn_child();
                    self.schedule_reload_if_visible();
                }
                return;
            }
            let (tooltip, balloon) = format_update_outcome(&res, manual);
            self.set_tooltip(tooltip);
            if let Some((title, body)) = balloon {
                self.queue_balloon(title, &body, false);
            }
        }

        fn handle_first_run_logs(self: &Arc<Self>) {
            let has_valid_logs = self
                .cfg
                .lock()
                .map(|c| c.logs_dir.as_deref().map(state::has_log_subfolders).unwrap_or(false))
                .unwrap_or(true);
            if has_valid_logs {
                return;
            }

            let local_appdata = std::env::var("LOCALAPPDATA").ok();
            let saved = self.cfg.lock().ok().and_then(|c| c.logs_dir.clone());
            if let Some((path, _source)) =
                state::detect_logs_dir(saved.as_deref(), local_appdata.as_deref())
            {
                let cur_cfg = self.cfg.lock().ok().map(|c| c.clone());
                if let Some(cfg) = cur_cfg {
                    let _guard = self.config_file_lock.lock();
                    let _ = state::save_logs_dir_config(&self.config_path, &cfg, &path);
                }
                if let Ok(mut c) = self.cfg.lock() {
                    c.logs_dir = Some(path);
                }
                self.restart_child();
            }
            // If not found anywhere, do not block startup with an OS dialog;
            // the hub UI renders an empty state with a "Choose Logs folder" button.
        }
    }

    enum MutexAcquire {
        Acquired(HandleGuard),
        AlreadyExists,
        TimedOut,
    }

    fn acquire_singleton_mutex(relaunch: bool, timeout: Duration) -> Result<MutexAcquire, String> {
        let mutex_name = to_wide(MUTEX_NAME);
        let deadline = Instant::now() + timeout;
        loop {
            let mutex_handle = unsafe {
                CreateMutexW(core::ptr::null(), 0, PCWSTR(mutex_name.as_ptr()))
            };
            if mutex_handle.is_invalid() || mutex_handle.0.is_null() {
                return Err("CreateMutexW failed".to_string());
            }
            let already_exists = unsafe { GetLastError() == ERROR_ALREADY_EXISTS };
            let guard = HandleGuard::new(mutex_handle);
            if !already_exists {
                return Ok(MutexAcquire::Acquired(guard));
            }
            drop(guard);
            if !relaunch {
                return Ok(MutexAcquire::AlreadyExists);
            }
            if Instant::now() >= deadline {
                return Ok(MutexAcquire::TimedOut);
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn wait_for_process_exit(pid: u32, timeout: Duration) {
        if pid == 0 || pid == std::process::id() {
            return;
        }
        unsafe {
            let handle = OpenProcess(SYNCHRONIZE, 0, pid);
            if handle.is_invalid() || handle.0.is_null() {
                return;
            }
            let _guard = HandleGuard::new(handle);
            let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
            let _ = WaitForSingleObject(handle, ms);
        }
    }

    fn wait_for_port_free(port: u16, timeout: Duration) -> bool {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let deadline = Instant::now() + timeout;
        loop {
            match TcpListener::bind(addr) {
                Ok(listener) => {
                    drop(listener);
                    return true;
                }
                Err(_) => {
                    if Instant::now() >= deadline {
                        return false;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    fn spawn_detached(exe_path: &Path, app_dir: &Path, args: &[String]) -> Result<Child, String> {
        let mut last_err = None;
        for flags in [
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB,
            CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP,
        ] {
            let mut cmd = Command::new(exe_path);
            cmd.args(args)
                .current_dir(app_dir)
                .creation_flags(flags)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            match cmd.spawn() {
                Ok(child) => return Ok(child),
                Err(e) => {
                    last_err = Some(e.to_string());
                    if flags & CREATE_BREAKAWAY_FROM_JOB != 0 {
                        continue;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| "spawn failed".to_string()))
    }

    fn spawn_relaunch_with_retry(
        exe_path: &Path,
        app_dir: &Path,
        args: &[String],
    ) -> Result<u32, String> {
        let mut last_err = None;
        for attempt in 1..=3usize {
            match spawn_detached(exe_path, app_dir, args) {
                Ok(mut child) => {
                    std::thread::sleep(Duration::from_millis(150));
                    match child.try_wait() {
                        Ok(Some(status)) => {
                            let msg = format!(
                                "relaunched tray exited immediately (status={status}, attempt {attempt}/3)"
                            );
                            update::log_update_event(app_dir, &msg);
                            last_err = Some(msg);
                        }
                        Ok(None) => return Ok(child.id()),
                        Err(e) => {
                            let msg = format!("try_wait on relaunched tray failed: {e}");
                            update::log_update_event(app_dir, &msg);
                            return Ok(child.id());
                        }
                    }
                }
                Err(e) => {
                    let msg = format!("spawn relaunched tray failed (attempt {attempt}/3): {e}");
                    update::log_update_event(app_dir, &msg);
                    last_err = Some(msg);
                }
            }
            if attempt < 3 {
                std::thread::sleep(Duration::from_millis(150 * attempt as u64));
            }
        }
        Err(last_err.unwrap_or_else(|| "failed to relaunch tray".to_string()))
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

    pub(super) fn pick_logs_folder_native() -> Result<Option<PathBuf>, String> {
        let handle = std::thread::Builder::new()
            .name("eft-hq-folder-picker".to_string())
            .spawn(|| unsafe {
                const HR_ERROR_CANCELLED: i32 = 0x8007_04C7u32 as i32;
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                let should_uninit = hr.is_ok();
                if hr.is_err() {
                    return Err(format!("CoInitializeEx failed: {:?}", hr));
                }
                let result = (|| -> Result<Option<PathBuf>, String> {
                    let dialog: IFileOpenDialog =
                        CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)
                            .map_err(|e| format!("failed to create folder dialog: {}", e))?;
                    let opts = dialog
                        .GetOptions()
                        .map_err(|e| format!("GetOptions failed: {}", e))?;
                    dialog
                        .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                        .map_err(|e| format!("SetOptions failed: {}", e))?;
                    dialog
                        .SetTitle(w!("Select Escape from Tarkov Logs folder"))
                        .map_err(|e| format!("SetTitle failed: {}", e))?;
                    if let Err(e) = dialog.Show(None) {
                        if e.code().0 == HR_ERROR_CANCELLED {
                            return Ok(None);
                        }
                        return Err(format!("folder dialog failed: {}", e));
                    }
                    let item = dialog
                        .GetResult()
                        .map_err(|e| format!("GetResult failed: {}", e))?;
                    let pwstr = item
                        .GetDisplayName(SIGDN_FILESYSPATH)
                        .map_err(|e| format!("GetDisplayName failed: {}", e))?;
                    let path_res = pwstr
                        .to_string()
                        .map(PathBuf::from)
                        .map_err(|e| format!("invalid folder path: {}", e));
                    CoTaskMemFree(Some(pwstr.0 as *const _));
                    path_res.map(Some)
                })();
                if should_uninit {
                    CoUninitialize();
                }
                result
            })
            .map_err(|e| format!("failed to spawn folder picker thread: {}", e))?;
        handle
            .join()
            .map_err(|_| "folder picker thread panicked".to_string())?
    }

    pub(super) fn is_autostart_enabled() -> bool {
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

    pub(super) fn set_autostart_enabled(exe_path: &Path, enabled: bool) -> Result<(), String> {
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
                WM_RELAUNCH_TRAY => {
                    state.perform_relaunch(hwnd);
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
        let raw_args: Vec<String> = std::env::args().skip(1).collect();
        let launch_opts = parse_tray_launch_options(&raw_args);

        // Single-instance guard: if another tray instance is running:
        // - in relaunch mode: wait for the exiting instance to release the mutex
        //   and never open a stray browser tab;
        // - in normal mode: notify it to open the hub window (falling back to
        //   the browser if not found) and exit.
        let open_hub_msg_name = to_wide(OPEN_HUB_MSG_NAME);
        let wm_open_hub = unsafe { RegisterWindowMessageW(PCWSTR(open_hub_msg_name.as_ptr())) };
        let mutex_guard = match acquire_singleton_mutex(launch_opts.relaunch, RELAUNCH_MUTEX_TIMEOUT)?
        {
            MutexAcquire::Acquired(guard) => guard,
            MutexAcquire::TimedOut => {
                update::log_update_event(
                    &app_dir,
                    "ERROR: relaunch timed out waiting for singleton mutex",
                );
                return Err("timed out waiting for previous tray instance to exit".to_string());
            }
            MutexAcquire::AlreadyExists => {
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
        };

        // Initialize STA COM on the tray UI thread before creating WebView2.
        let co_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let _com_guard = ComGuard(co_hr.is_ok());

        if launch_opts.wait_pid.is_none() {
            update::cleanup_old_exe(&app_dir);
        }
        if launch_opts.relaunch {
            update::log_update_event(
                &app_dir,
                &format!(
                    "tray started after update (pid={}, open_hub={}, skip_startup_update={})",
                    std::process::id(),
                    launch_opts.open_hub,
                    launch_opts.skip_startup_update
                ),
            );
        }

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
            mutex_guard: Mutex::new(Some(mutex_guard)),
            opening_hub: AtomicBool::new(false),
            updating: AtomicBool::new(false),
            relaunching: AtomicBool::new(false),
            relaunched_ok: AtomicBool::new(false),
            quitting: AtomicBool::new(false),
            pending_relaunch: Mutex::new(None),
            pending_balloon: Mutex::new(None),
            tooltip: Mutex::new(TOOLTIP_DEFAULT.to_string()),
        });
        if let Ok(mut slot) = TRAY_STATE.lock() {
            *slot = Some(Arc::clone(&state));
        }

        add_tray_icon(hwnd, icon);
        if let Some(ref to) = launch_opts.updated_to {
            let msg = match launch_opts.updated_from.as_deref() {
                Some(f) => format!("Updated {} to {} — hub relaunched.", f, to),
                None => format!("Updated to {} — hub relaunched.", to),
            };
            state.queue_balloon("EFT HQ", &msg, false);
        }

        // Spawn the hidden hub child process immediately.
        {
            let _op = state.child_op_lock.lock();
            if let Err(e) = state.spawn_child() {
                update::log_update_event(
                    &state.app_dir,
                    &format!("ERROR: initial hub child spawn failed: {e}"),
                );
                state.queue_balloon("EFT HQ", &format!("Failed to start hub: {}", e), true);
            }
        }

        // Background startup flow: wait for previous tray exit (on relaunch),
        // clean up old exe backup, first-run logs detection/picker, wait for hub,
        // reopen hub window only if it was visible before update, and run startup update check.
        let bg = Arc::clone(&state);
        let wait_pid = launch_opts.wait_pid;
        let open_hub = launch_opts.open_hub;
        let skip_startup_update = launch_opts.skip_startup_update;
        std::thread::spawn(move || {
            if let Some(old_pid) = wait_pid {
                wait_for_process_exit(old_pid, OLD_PID_WAIT_TIMEOUT);
                update::cleanup_old_exe(&bg.app_dir);
            }
            bg.handle_first_run_logs();
            if !bg.wait_for_hub(HUB_READY_TIMEOUT) && bg.quitting.load(Ordering::SeqCst) {
                return;
            }
            if open_hub && !bg.quitting.load(Ordering::SeqCst) {
                unsafe {
                    let _ = PostMessageW(
                        HWND(bg.hwnd as *mut _),
                        WM_OPEN_WINDOW,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
            if !skip_startup_update && !bg.quitting.load(Ordering::SeqCst) {
                bg.run_update_check(false);
            }
        });

        // Settings-page "Update & restart": the serve child drops a
        // signal file (see update::UPDATE_REQUEST_FILE); the tray owns
        // the apply + relaunch flow, so poll for it and run the same
        // manual check the tray menu uses.
        let watcher = Arc::clone(&state);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            if watcher.quitting.load(Ordering::SeqCst) {
                break;
            }
            if update::take_update_request(&watcher.app_dir) {
                watcher.run_update_check(true);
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
        // Skip stop_child() after a successful relaunch so we never POST
        // /api/shutdown to the replacement tray's brand-new serve child.
        state.quitting.store(true, Ordering::SeqCst);
        window::destroy();
        remove_tray_icon(hwnd);
        if !state.relaunched_ok.load(Ordering::SeqCst) {
            let _op = state.child_op_lock.lock();
            state.stop_child();
        }
        state.release_singleton_mutex();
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
        fn wait_for_port_free_detects_bound_socket() {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            assert!(!wait_for_port_free(port, Duration::from_millis(120)));
            drop(listener);
            assert!(wait_for_port_free(port, Duration::from_secs(1)));
        }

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

#[cfg(test)]
mod launch_tests {
    use super::*;

    #[test]
    fn parse_tray_launch_options_hidden_and_visible() {
        let hidden_args = vec![
            "tray".to_string(),
            "--relaunch".to_string(),
            "--wait-pid".to_string(),
            "4242".to_string(),
            "--hidden".to_string(),
        ];
        let hidden = parse_tray_launch_options(&hidden_args);
        assert!(hidden.hidden);
        assert!(!hidden.open_hub);
        assert!(hidden.relaunch);
        assert!(hidden.skip_startup_update);
        assert_eq!(hidden.wait_pid, Some(4242));

        let visible_args = vec![
            "tray".to_string(),
            "--relaunch".to_string(),
            "--open-hub".to_string(),
            "--updated-from".to_string(),
            "1111111".to_string(),
            "--updated-to".to_string(),
            "2222222".to_string(),
        ];
        let visible = parse_tray_launch_options(&visible_args);
        assert!(!visible.hidden);
        assert!(visible.open_hub);
        assert!(visible.relaunch);
        assert!(visible.skip_startup_update);
        assert_eq!(visible.updated_from.as_deref(), Some("1111111"));
        assert_eq!(visible.updated_to.as_deref(), Some("2222222"));

        // Default startup has neither --open-hub nor --relaunch.
        let def = parse_tray_launch_options(&["tray".to_string()]);
        assert!(!def.open_hub);
        assert!(!def.relaunch);
        assert!(!def.skip_startup_update);
        assert_eq!(def.wait_pid, None);

        // --hidden wins if both are somehow present.
        let both = parse_tray_launch_options(&[
            "tray".to_string(),
            "--hidden".to_string(),
            "--open-hub".to_string(),
        ]);
        assert!(both.hidden);
        assert!(!both.open_hub);
    }

    #[test]
    fn build_relaunch_args_preserves_visibility_and_paths_with_spaces() {
        let cfg = Config {
            logs_dir: Some(PathBuf::from(r"C:\Battlestate Games\Escape from Tarkov\Logs")),
            data_dir: PathBuf::from(r"C:\Users\My Name\EFT HQ\data"),
            port: 47812,
            utc_offset_minutes: None,
        };
        let cfg_path = Path::new(r"C:\Users\My Name\EFT HQ\config.json");

        let hidden_args = build_relaunch_args(false, 9876, cfg_path, &cfg, None);
        assert!(hidden_args.contains(&"--hidden".to_string()));
        assert!(!hidden_args.contains(&"--open-hub".to_string()));
        assert!(hidden_args.contains(&"--relaunch".to_string()));
        assert!(hidden_args.contains(&"--skip-startup-update".to_string()));
        assert!(hidden_args.contains(&"9876".to_string()));
        assert!(hidden_args.contains(&r"C:\Users\My Name\EFT HQ\data".to_string()));
        assert!(hidden_args.contains(&r"C:\Battlestate Games\Escape from Tarkov\Logs".to_string()));
        assert!(!hidden_args.contains(&"--updated-to".to_string()));

        let visible_args = build_relaunch_args(
            true,
            9876,
            cfg_path,
            &cfg,
            Some((Some("aaaaaaa"), "bbbbbbb")),
        );
        assert!(visible_args.contains(&"--open-hub".to_string()));
        assert!(!visible_args.contains(&"--hidden".to_string()));
        let parsed = parse_tray_launch_options(&visible_args);
        assert!(parsed.open_hub);
        assert!(parsed.relaunch);
        assert!(parsed.skip_startup_update);
        assert_eq!(parsed.wait_pid, Some(9876));
        assert_eq!(parsed.updated_from.as_deref(), Some("aaaaaaa"));
        assert_eq!(parsed.updated_to.as_deref(), Some("bbbbbbb"));
    }
}
