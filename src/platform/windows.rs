//! Windows implementation: IDesktopWallpaper (per-monitor wallpapers),
//! a notification-area (tray) icon with a hidden message window, autostart
//! via HKCU\...\Run, single-instance handling and Windows location services.

// The `DAEMON` thread-local below already uses a const initializer; this lint
// misfires on it.
#![allow(clippy::missing_const_for_thread_local)]

use super::MonitorInfo;
use crate::cycle::Engine;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;

use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Shell::{
    DesktopWallpaper, IDesktopWallpaper, Shell_NotifyIconW, DWPOS_FILL, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;

const DAEMON_CLASS: PCWSTR = w!("LumaCycleEngineWindow");
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: PCWSTR = w!("LumaCycle");

const WM_APP_RELOAD: u32 = WM_APP + 1;
const WM_APP_QUIT: u32 = WM_APP + 2;
const WM_APP_TRAY: u32 = WM_APP + 10;

const TIMER_TICK: usize = 1;
const TIMER_DISPLAY: usize = 2;

const WM_POWERBROADCAST_: u32 = 0x0218;
const PBT_APMRESUMEAUTOMATIC_: usize = 0x0012;
const PBT_APMRESUMESUSPEND_: usize = 0x0007;

const CMD_OPEN: u32 = 1;
const CMD_PAUSE: u32 = 2;
const CMD_ENABLE: u32 = 3;
const CMD_UNPIN: u32 = 4;
const CMD_QUIT: u32 = 9;

/// Release builds use the GUI subsystem; when started from a terminal for a
/// command-line action, reuse that terminal so output is visible.
pub fn attach_console() {
    use windows::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn desktop_wallpaper() -> Result<IDesktopWallpaper, String> {
    com_init();
    unsafe { CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL) }.map_err(|e| e.to_string())
}

unsafe fn take_pwstr(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

// ---------------------------------------------------------------------------
// Wallpaper
// ---------------------------------------------------------------------------

pub fn monitors() -> Vec<MonitorInfo> {
    let Ok(dw) = desktop_wallpaper() else { return vec![] };
    let mut out = vec![];
    unsafe {
        let n = dw.GetMonitorDevicePathCount().unwrap_or(0);
        for i in 0..n {
            let Ok(p) = dw.GetMonitorDevicePathAt(i) else { continue };
            let id = take_pwstr(p);
            if id.is_empty() {
                continue;
            }
            let hid = HSTRING::from(id.as_str());
            // Detached monitors have no rectangle; skip them.
            let Ok(r) = dw.GetMonitorRECT(&hid) else { continue };
            let (wd, ht) = (r.right - r.left, r.bottom - r.top);
            if wd <= 0 || ht <= 0 {
                continue;
            }
            out.push(MonitorInfo { id, label: String::new(), x: r.left, y: r.top, width: wd, height: ht });
        }
    }
    out.sort_by_key(|m| (m.x, m.y));
    for (i, m) in out.iter_mut().enumerate() {
        m.label = format!("Display {} - {}x{}", i + 1, m.width, m.height);
    }
    out
}

pub fn set_wallpaper(monitor: Option<&str>, path: &Path) -> Result<(), String> {
    let path_h = HSTRING::from(path.as_os_str());
    match desktop_wallpaper() {
        Ok(dw) => unsafe {
            let _ = dw.SetPosition(DWPOS_FILL);
            let r = match monitor {
                Some(m) => dw.SetWallpaper(&HSTRING::from(m), &path_h),
                None => dw.SetWallpaper(PCWSTR::null(), &path_h),
            };
            match r {
                Ok(()) => Ok(()),
                Err(e) if monitor.is_none() => set_wallpaper_legacy(&path_h).map_err(|e2| format!("{e}; {e2}")),
                Err(e) => Err(e.to_string()),
            }
        },
        Err(_) if monitor.is_none() => set_wallpaper_legacy(&path_h),
        Err(e) => Err(e),
    }
}

fn set_wallpaper_legacy(path: &HSTRING) -> Result<(), String> {
    unsafe {
        SystemParametersInfoW(
            SPI_SETDESKWALLPAPER,
            0,
            Some(path.as_ptr() as *mut _),
            SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
        )
        .map_err(|e| e.to_string())
    }
}

pub fn current_wallpapers() -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Ok(dw) = desktop_wallpaper() {
        for m in monitors() {
            unsafe {
                if let Ok(p) = dw.GetWallpaper(&HSTRING::from(m.id.as_str())) {
                    let s = take_pwstr(p);
                    if !s.is_empty() {
                        out.insert(m.id.clone(), s);
                    }
                }
            }
        }
    }
    if out.is_empty() {
        let mut buf = [0u16; 1024];
        unsafe {
            if SystemParametersInfoW(
                SPI_GETDESKWALLPAPER,
                buf.len() as u32,
                Some(buf.as_mut_ptr() as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
            {
                let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
                let s = String::from_utf16_lossy(&buf[..len]);
                if !s.is_empty() {
                    out.insert("*".into(), s);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Autostart
// ---------------------------------------------------------------------------

fn run_key(access: windows::Win32::System::Registry::REG_SAM_FLAGS) -> Option<HKEY> {
    let mut key = HKEY::default();
    let r = unsafe {
        RegCreateKeyExW(HKEY_CURRENT_USER, RUN_KEY, None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, access, None, &mut key, None)
    };
    r.is_ok().then_some(key)
}

pub fn autostart_enabled() -> bool {
    let Some(key) = run_key(KEY_QUERY_VALUE) else { return false };
    let mut size = 0u32;
    let r = unsafe { RegQueryValueExW(key, RUN_VALUE, None, None, None, Some(&mut size)) };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r.is_ok() && size > 0
}

pub fn set_autostart(enable: bool) -> Result<(), String> {
    let key = run_key(KEY_SET_VALUE | KEY_QUERY_VALUE).ok_or("Cannot open the Windows Run registry key")?;
    let r = if enable {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let cmd = format!("\"{}\" --background", exe.display());
        let wide: Vec<u16> = cmd.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2) };
        unsafe { RegSetValueExW(key, RUN_VALUE, None, REG_SZ, Some(bytes)) }
    } else {
        let r = unsafe { RegDeleteValueW(key, RUN_VALUE) };
        if r.0 == 2 {
            // ERROR_FILE_NOT_FOUND: already off.
            windows::Win32::Foundation::ERROR_SUCCESS
        } else {
            r
        }
    };
    unsafe {
        let _ = RegCloseKey(key);
    }
    r.ok().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Process coordination
// ---------------------------------------------------------------------------

fn find_background() -> Option<HWND> {
    unsafe { FindWindowW(DAEMON_CLASS, PCWSTR::null()).ok().filter(|h| !h.is_invalid()) }
}

pub fn background_running() -> bool {
    find_background().is_some()
}

pub fn notify_background_reload() {
    if let Some(h) = find_background() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP_RELOAD, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn notify_background_quit() {
    if let Some(h) = find_background() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_APP_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Returns false (after focusing the existing window) if the settings
/// window is already open in another process.
pub fn acquire_gui_instance() -> bool {
    unsafe {
        let h = CreateMutexW(None, true, w!("Local\\LumaCycleGuiInstance"));
        if h.is_ok() && GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(win) = FindWindowW(PCWSTR::null(), w!("LumaCycle")) {
                if !win.is_invalid() {
                    let _ = ShowWindow(win, SW_RESTORE);
                    let _ = SetForegroundWindow(win);
                }
            }
            return false;
        }
        // Handle intentionally leaked: held for the life of the process.
    }
    true
}

// ---------------------------------------------------------------------------
// Location
// ---------------------------------------------------------------------------

pub fn detect_location() -> Result<(f64, f64), String> {
    use windows::Devices::Geolocation::{GeolocationAccessStatus, Geolocator};
    let denied = "Windows location access is off. Turn it on in Settings > Privacy & security > Location, \
                  or enter your coordinates manually.";
    let status = Geolocator::RequestAccessAsync()
        .and_then(|op| op.join())
        .map_err(|e| format!("Location service unavailable: {e}"))?;
    if status != GeolocationAccessStatus::Allowed {
        return Err(denied.into());
    }
    let geo = Geolocator::new().map_err(|e| e.to_string())?;
    let pos = geo
        .GetGeopositionAsync()
        .and_then(|op| op.join())
        .map_err(|e| format!("Could not get your position: {e}"))?;
    let p = pos
        .Coordinate()
        .and_then(|c| c.Point())
        .and_then(|p| p.Position())
        .map_err(|e| e.to_string())?;
    Ok((p.Latitude, p.Longitude))
}

// ---------------------------------------------------------------------------
// Background engine with tray icon
// ---------------------------------------------------------------------------

struct Daemon {
    engine: Engine,
    hwnd: HWND,
    taskbar_created: u32,
}

thread_local! {
    static DAEMON: RefCell<Option<Daemon>> = const { RefCell::new(None) };
}

fn with_daemon<R>(f: impl FnOnce(&mut Daemon) -> R) -> Option<R> {
    DAEMON.with(|d| d.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn fill_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
    let mut i = 0;
    for c in s.encode_utf16() {
        if i + 1 >= N {
            break;
        }
        dst[i] = c;
        i += 1;
    }
    dst[i] = 0;
}

fn tray_data(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_APP_TRAY,
        ..Default::default()
    };
    unsafe {
        let hinst = GetModuleHandleW(None).ok();
        nid.hIcon = hinst
            .and_then(|h| LoadIconW(Some(h.into()), PCWSTR(std::ptr::without_provenance(1)) /* MAKEINTRESOURCE(1) */).ok())
            .or_else(|| LoadIconW(None, IDI_APPLICATION).ok())
            .unwrap_or_default();
    }
    fill_wide(&mut nid.szTip, tip);
    nid
}

fn tray_add(hwnd: HWND, tip: &str) {
    let nid = tray_data(hwnd, tip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn tray_update(hwnd: HWND, tip: &str) {
    let nid = tray_data(hwnd, tip);
    unsafe {
        if !Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool() {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }
}

fn tray_remove(hwnd: HWND) {
    let nid = tray_data(hwnd, "");
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn tick(force: bool) {
    let tip = with_daemon(|d| {
        d.engine.tick(force);
        (d.hwnd, format!("LumaCycle - {}", d.engine.status()))
    });
    if let Some((hwnd, tip)) = tip {
        tray_update(hwnd, &tip);
    }
}

fn show_menu(hwnd: HWND) {
    let Some((status, enabled, paused, pinned)) = with_daemon(|d| {
        d.engine.reload_if_changed();
        let c = &d.engine.cfg;
        (d.engine.status(), c.enabled, c.paused, c.manual_pos.is_some())
    }) else {
        return;
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let add = |flags: MENU_ITEM_FLAGS, id: u32, text: &str| {
            let h = HSTRING::from(text);
            let _ = AppendMenuW(menu, flags, id as usize, &h);
        };
        add(MF_STRING, CMD_OPEN, "Open LumaCycle");
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add(MF_STRING | MF_GRAYED, 0, &status);
        add(
            MF_STRING | if enabled { MF_CHECKED } else { MF_UNCHECKED },
            CMD_ENABLE,
            "Automatic wallpaper changes",
        );
        add(
            MF_STRING | if enabled { MF_ENABLED } else { MF_GRAYED },
            CMD_PAUSE,
            if paused { "Resume cycle" } else { "Pause cycle" },
        );
        if pinned {
            add(MF_STRING, CMD_UNPIN, "Follow the clock again");
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        add(MF_STRING, CMD_QUIT, "Quit LumaCycle");
        let _ = SetMenuDefaultItem(menu, CMD_OPEN, 0);

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        // No borrow is held here: TrackPopupMenu runs a modal loop that may
        // dispatch WM_TIMER into the window procedure.
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
        .0 as u32;
        let _ = DestroyMenu(menu);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        handle_command(hwnd, cmd);
    }
}

fn handle_command(hwnd: HWND, cmd: u32) {
    match cmd {
        CMD_OPEN => super::spawn_gui(),
        CMD_PAUSE | CMD_ENABLE | CMD_UNPIN => {
            with_daemon(|d| {
                d.engine.force_reload();
                let c = &mut d.engine.cfg;
                match cmd {
                    CMD_PAUSE => c.paused = !c.paused,
                    CMD_ENABLE => c.enabled = !c.enabled,
                    _ => {
                        c.manual_pos = None;
                        c.paused = false;
                    }
                }
                d.engine.save_config();
            });
            tick(true);
        }
        CMD_QUIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        _ => {}
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        let taskbar_created = with_daemon(|d| d.taskbar_created).unwrap_or(u32::MAX);
        match msg {
            WM_TIMER => {
                if wparam.0 == TIMER_DISPLAY {
                    let _ = KillTimer(Some(hwnd), TIMER_DISPLAY);
                    tick(true);
                } else {
                    tick(false);
                }
                LRESULT(0)
            }
            WM_APP_RELOAD => {
                with_daemon(|d| d.engine.force_reload());
                tick(true);
                LRESULT(0)
            }
            WM_APP_QUIT => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_APP_TRAY => {
                let ev = (lparam.0 as u32) & 0xFFFF;
                if ev == WM_LBUTTONUP {
                    super::spawn_gui();
                } else if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    show_menu(hwnd);
                }
                LRESULT(0)
            }
            // Monitors added/removed/resized: let Windows settle, then re-apply.
            WM_DISPLAYCHANGE | WM_DPICHANGED => {
                SetTimer(Some(hwnd), TIMER_DISPLAY, 2500, None);
                LRESULT(0)
            }
            WM_TIMECHANGE => {
                tick(true);
                LRESULT(0)
            }
            WM_POWERBROADCAST_ => {
                if wparam.0 == PBT_APMRESUMEAUTOMATIC_ || wparam.0 == PBT_APMRESUMESUSPEND_ {
                    SetTimer(Some(hwnd), TIMER_DISPLAY, 3000, None);
                }
                LRESULT(1)
            }
            WM_DESTROY => {
                tray_remove(hwnd);
                PostQuitMessage(0);
                LRESULT(0)
            }
            m if m == taskbar_created => {
                // Explorer restarted: put the tray icon back.
                let tip = with_daemon(|d| format!("LumaCycle - {}", d.engine.status())).unwrap_or_default();
                tray_add(hwnd, &tip);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

/// Run the background engine: tray icon + timer. Blocks until quit.
pub fn run_background() {
    unsafe {
        // Single instance.
        let h = CreateMutexW(None, true, w!("Local\\LumaCycleEngineInstance"));
        if h.is_err() || GetLastError() == ERROR_ALREADY_EXISTS || background_running() {
            return;
        }
        com_init();
        let Ok(hmod) = GetModuleHandleW(None) else { return };
        let hinst = hmod.into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: DAEMON_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&wc) == 0 {
            super::log("RegisterClassW failed");
            return;
        }
        // A real (never shown) top-level window, so it receives broadcast
        // messages such as WM_DISPLAYCHANGE and WM_TIMECHANGE.
        let hwnd = match CreateWindowExW(
            WINDOW_EX_STYLE(0),
            DAEMON_CLASS,
            w!("LumaCycle Engine"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        ) {
            Ok(h) => h,
            Err(e) => {
                super::log(&format!("CreateWindowExW failed: {e}"));
                return;
            }
        };
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        DAEMON.with(|d| {
            *d.borrow_mut() = Some(Daemon { engine: Engine::new(), hwnd, taskbar_created });
        });
        tray_add(hwnd, "LumaCycle");
        tick(true);
        SetTimer(Some(hwnd), TIMER_TICK, 30_000, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        DAEMON.with(|d| d.borrow_mut().take());
    }
}

/// Largest display (by area) in physical pixels.
pub fn largest_display() -> Option<(u32, u32)> {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{RECT, TRUE};
    use windows::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        let best = &mut *(data.0 as *mut (u32, u32));
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if GetMonitorInfoW(m, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            let (w, h) = ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
            if w as u64 * h as u64 > best.0 as u64 * best.1 as u64 {
                *best = (w, h);
            }
        }
        TRUE
    }
    let mut best = (0u32, 0u32);
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut best as *mut _ as isize));
    }
    (best.0 > 0).then_some(best)
}

/// Windows battery saver currently on.
pub fn battery_saver_on() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut st = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut st).is_ok() && st.SystemStatusFlag == 1 }
}

/// After an update the exe has a new icon, but Explorer keeps showing the
/// cached old one on shortcuts. Tell the shell to drop its icon cache.
pub fn refresh_icon_cache() {
    use std::os::windows::process::CommandExt;
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = std::process::Command::new("ie4uinit.exe").arg("-show").creation_flags(CREATE_NO_WINDOW).spawn();
}
