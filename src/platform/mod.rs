//! OS integration. The real implementation is Windows-only; a small stub
//! lets the engine and UI be developed and tested on other systems.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use self::stub::*;

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    /// Stable device path used by Windows to identify the monitor.
    pub id: String,
    pub label: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

pub fn log(msg: &str) {
    crate::paths::log(msg);
}

/// Start the background engine as a separate, tiny process.
pub fn spawn_background() {
    if let Ok(exe) = std::env::current_exe() {
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--background");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
        }
        if let Err(e) = cmd.spawn() {
            log(&format!("could not start background engine: {e}"));
        }
    }
}

/// Open the settings window as a separate process.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn spawn_gui() {
    if let Ok(exe) = std::env::current_exe() {
        if let Err(e) = std::process::Command::new(exe).arg("--gui").spawn() {
            log(&format!("could not open window: {e}"));
        }
    }
}

pub fn open_folder(path: &std::path::Path) {
    #[cfg(windows)]
    let prog = "explorer";
    #[cfg(not(windows))]
    let prog = "xdg-open";
    let _ = std::process::Command::new(prog).arg(path).spawn();
}

/// Open a web page in the default browser.
pub fn open_url(url: &str) {
    #[cfg(windows)]
    let prog = "explorer";
    #[cfg(not(windows))]
    let prog = "xdg-open";
    let _ = std::process::Command::new(prog).arg(url).spawn();
}

/// A command that never flashes a console window on Windows.
pub fn quiet_command(program: &str) -> std::process::Command {
    #[allow(unused_mut)]
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}
