//! Locations of LumaCycle's data on disk (%APPDATA%\LumaCycle on Windows).

use std::fs;
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LUMACYCLE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("LumaCycle")))
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(|p| PathBuf::from(p).join("lumacycle")))
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config").join("lumacycle")))
        .unwrap_or_else(|| PathBuf::from("lumacycle-data"));
    let _ = fs::create_dir_all(&base);
    base
}

pub fn sets_dir() -> PathBuf {
    let d = data_dir().join("sets");
    let _ = fs::create_dir_all(&d);
    d
}

pub fn config_file() -> PathBuf {
    data_dir().join("config.json")
}

pub fn log_file() -> PathBuf {
    data_dir().join("lumacycle.log")
}

/// Write via a temp file + rename so readers never see a half-written file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Append a line to the log file (kept small: truncated past 256 KB).
pub fn log(msg: &str) {
    use std::io::Write;
    let p = log_file();
    if fs::metadata(&p).map(|m| m.len() > 256 * 1024).unwrap_or(false) {
        let _ = fs::remove_file(&p);
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&p) {
        let _ = writeln!(f, "{} {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), msg);
    }
}
