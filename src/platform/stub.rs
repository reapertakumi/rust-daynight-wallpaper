//! Non-Windows development stub. Wallpaper changes are only logged.

use super::MonitorInfo;
use std::collections::BTreeMap;
use std::path::Path;

pub fn attach_console() {}

pub fn monitors() -> Vec<MonitorInfo> {
    vec![MonitorInfo {
        id: "DEV-MONITOR-1".into(),
        label: "Display 1".into(),
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    }]
}

pub fn set_wallpaper(monitor: Option<&str>, path: &Path) -> Result<(), String> {
    super::log(&format!("[stub] wallpaper {:?} -> {}", monitor, path.display()));
    Ok(())
}

pub fn current_wallpapers() -> BTreeMap<String, String> {
    BTreeMap::new()
}

pub fn autostart_enabled() -> bool {
    false
}

pub fn set_autostart(_enable: bool) -> Result<(), String> {
    Ok(())
}

pub fn background_running() -> bool {
    false
}

pub fn notify_background_reload() {}

pub fn notify_background_quit() {}

pub fn detect_location() -> Result<(f64, f64), String> {
    Err("Location detection is only available on Windows.".into())
}

pub fn acquire_gui_instance() -> bool {
    true
}

pub fn run_background() {
    let mut engine = crate::cycle::Engine::new();
    engine.tick(true);
    loop {
        std::thread::sleep(std::time::Duration::from_secs(30));
        engine.tick(false);
    }
}

/// Largest display size in physical pixels. `LUMACYCLE_DISPLAY=WxH` overrides
/// (for testing); otherwise assume a 1920x1080 screen off Windows.
pub fn largest_display() -> Option<(u32, u32)> {
    std::env::var("LUMACYCLE_DISPLAY")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
        .or(Some((1920, 1080)))
}

pub fn battery_saver_on() -> bool {
    false
}

/// Ask the shell to reload icons (no-op off Windows).
pub fn refresh_icon_cache() {}
