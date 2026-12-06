//! In-app updater. Checks the GitHub releases of this project, downloads the
//! new installer (or the standalone exe for portable copies), verifies its
//! SHA-256 against the release's SHA256SUMS.txt and installs it.
//!
//! Uses `curl.exe` and `certutil.exe`, which ship with Windows 10 and 11, so
//! the updater adds no networking or crypto libraries to the app.

use crate::platform;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

const API: &str = "https://api.github.com/repos/reapertakumi/rust-daynight-wallpaper/releases/latest";
pub const RELEASES_PAGE: &str = "https://github.com/reapertakumi/rust-daynight-wallpaper/releases";

#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub notes: String,
    pub page: String,
    setup: Option<Asset>,
    exe: Option<Asset>,
    sums: Option<Asset>,
}

#[derive(Clone, Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: u64,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

fn curl() -> std::process::Command {
    let mut c = platform::quiet_command(if cfg!(windows) { "curl.exe" } else { "curl" });
    c.args(["-fsSL", "--connect-timeout", "15", "-H", "User-Agent: LumaCycle-updater"]);
    c
}

/// Parse "1.2.3" / "v1.2.3" into comparable numbers.
fn parse(v: &str) -> Vec<u64> {
    v.trim().trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse().unwrap_or(0)).collect()
}

pub fn is_newer(candidate: &str, current: &str) -> bool {
    parse(candidate) > parse(current)
}

/// Latest published release if it is newer than this build.
pub fn check() -> Result<Option<Release>, String> {
    let out = curl()
        .args(["-H", "Accept: application/vnd.github+json", API])
        .output()
        .map_err(|e| format!("Could not run curl: {e}"))?;
    if !out.status.success() {
        return Err("Could not reach GitHub. Check your internet connection.".into());
    }
    let r: ApiRelease = serde_json::from_slice(&out.stdout).map_err(|e| format!("Unexpected reply from GitHub: {e}"))?;
    if r.draft || r.prerelease || !is_newer(&r.tag_name, env!("CARGO_PKG_VERSION")) {
        return Ok(None);
    }
    let find = |pred: &dyn Fn(&str) -> bool| r.assets.iter().find(|a| pred(&a.name)).cloned();
    Ok(Some(Release {
        version: r.tag_name.trim_start_matches('v').to_string(),
        notes: r.body.unwrap_or_default(),
        page: r.html_url,
        setup: find(&|n| n.starts_with("LumaCycle-Setup-") && n.ends_with(".exe")),
        exe: find(&|n| n == "lumacycle.exe"),
        sums: find(&|n| n == "SHA256SUMS.txt"),
    }))
}

/// Whether this copy was installed with the installer (vs. a portable exe).
pub fn installed_copy() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("unins000.exe").is_file()))
        .unwrap_or(false)
}

fn sha256(path: &Path) -> Result<String, String> {
    let out = if cfg!(windows) {
        platform::quiet_command("certutil.exe").arg("-hashfile").arg(path).arg("SHA256").output()
    } else {
        platform::quiet_command("sha256sum").arg(path).output()
    }
    .map_err(|e| format!("Could not verify the download: {e}"))?;
    parse_hash(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "Could not verify the download.".to_string())
}

/// Find a SHA-256 hex digest in certutil output (on its own line, older
/// versions with spaces between bytes) or sha256sum output ("<hash>  <file>").
fn parse_hash(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let parts: Vec<&str> = l.split_whitespace().collect();
        let joined = if parts.len() > 1 && parts[0].len() == 64 { parts[0].to_string() } else { parts.concat() };
        (joined.len() == 64 && joined.chars().all(|c| c.is_ascii_hexdigit())).then(|| joined.to_lowercase())
    })
}

/// Download `asset` to `dest`, reporting percent in `progress`.
fn download(asset: &Asset, dest: &Path, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), String> {
    let _ = std::fs::remove_file(dest);
    let mut child = curl()
        .args(["-o"])
        .arg(dest)
        .arg(&asset.browser_download_url)
        .spawn()
        .map_err(|e| format!("Could not start the download: {e}"))?;
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = std::fs::remove_file(dest);
            return Err("Cancelled".into());
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            if !st.success() {
                return Err("The download failed. Please try again.".into());
            }
            break;
        }
        let got = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
        progress.store(((got * 100) / asset.size.max(1)).min(99) as u32, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(150));
    }
    progress.store(100, Ordering::Relaxed);
    Ok(())
}

fn expected_hash(rel: &Release, file: &str, dir: &Path) -> Result<String, String> {
    let sums = rel.sums.as_ref().ok_or("The release has no checksums; not installing it.")?;
    let path = dir.join("SHA256SUMS.txt");
    download(sums, &path, &AtomicU32::new(0), &AtomicBool::new(false))?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    text.lines()
        .find_map(|l| {
            let mut it = l.split_whitespace();
            let (h, n) = (it.next()?, it.next()?);
            (n.trim_start_matches('*') == file).then(|| h.to_lowercase())
        })
        .ok_or_else(|| format!("No checksum for {file}."))
}

/// Download, verify and start installing `rel`. On success the caller should
/// exit right away: the installer (or the new exe) takes over and relaunches
/// LumaCycle.
pub fn install(rel: &Release, progress: &AtomicU32, cancel: &AtomicBool) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("Updates can only be installed on Windows.".into());
    }
    let dir = std::env::temp_dir().join("LumaCycle-update");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let installer = installed_copy();
    let asset = if installer { rel.setup.as_ref() } else { rel.exe.as_ref() }
        .ok_or("This release has no Windows download yet.")?;
    let want = expected_hash(rel, &asset.name, &dir)?;
    let file = dir.join(&asset.name);
    download(asset, &file, progress, cancel)?;
    if sha256(&file)? != want {
        let _ = std::fs::remove_file(&file);
        return Err("The download was corrupted (checksum mismatch). Please try again.".into());
    }
    if installer {
        // Inno Setup closes running copies, installs, then relaunches LumaCycle.
        platform::notify_background_quit();
        platform::quiet_command(&file.to_string_lossy())
            .args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS"])
            .spawn()
            .map_err(|e| format!("Could not start the installer: {e}"))?;
    } else {
        // Portable copy: swap the exe in place (a running exe can be renamed).
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        let old = old_exe_path(&me);
        platform::notify_background_quit();
        std::thread::sleep(Duration::from_millis(800));
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&me, &old).map_err(|e| format!("Could not replace the program file: {e}"))?;
        if let Err(e) = std::fs::copy(&file, &me) {
            let _ = std::fs::rename(&old, &me);
            return Err(format!("Could not write the new version: {e}"));
        }
        std::process::Command::new(&me).spawn().map_err(|e| format!("Could not start the new version: {e}"))?;
    }
    Ok(())
}

fn old_exe_path(me: &Path) -> PathBuf {
    me.with_file_name("lumacycle.old.exe")
}

/// Download and verify the latest release's exe without installing it
/// (diagnostics: `lumacycle --update-selftest`).
pub fn selftest() -> Result<String, String> {
    let out = curl().args(["-H", "Accept: application/vnd.github+json", API]).output().map_err(|e| e.to_string())?;
    let r: ApiRelease = serde_json::from_slice(&out.stdout).map_err(|e| e.to_string())?;
    let rel = Release {
        version: r.tag_name.clone(),
        notes: String::new(),
        page: r.html_url,
        setup: None,
        exe: r.assets.iter().find(|a| a.name == "lumacycle.exe").cloned(),
        sums: r.assets.iter().find(|a| a.name == "SHA256SUMS.txt").cloned(),
    };
    let dir = std::env::temp_dir().join("LumaCycle-update-test");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let asset = rel.exe.as_ref().ok_or("no exe asset")?;
    let want = expected_hash(&rel, &asset.name, &dir)?;
    let file = dir.join(&asset.name);
    download(asset, &file, &AtomicU32::new(0), &AtomicBool::new(false))?;
    let got = sha256(&file)?;
    let _ = std::fs::remove_dir_all(&dir);
    if got == want {
        Ok(format!("{} {}: checksum OK ({got})", rel.version, asset.name))
    } else {
        Err(format!("checksum mismatch: {got} != {want}"))
    }
}

/// Remove the previous exe left behind by a portable update.
pub fn cleanup_old() {
    if let Ok(me) = std::env::current_exe() {
        let _ = std::fs::remove_file(old_exe_path(&me));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_output_formats() {
        let h = "717032e0920fe0aac7ed43b46b57d77c1a6a042254eb24c947906c8c462e5bfa";
        let certutil = format!("SHA256 hash of C:\\x\\lumacycle.exe:\r\n{h}\r\nCertUtil: -hashfile command completed successfully.\r\n");
        assert_eq!(parse_hash(&certutil).as_deref(), Some(h));
        let spaced: Vec<String> = h.as_bytes().chunks(2).map(|c| String::from_utf8(c.to_vec()).unwrap().to_uppercase()).collect();
        let old = format!("SHA256 hash of file:\n{}\nCertUtil: done\n", spaced.join(" "));
        assert_eq!(parse_hash(&old).as_deref(), Some(h));
        assert_eq!(parse_hash(&format!("{h}  /tmp/lumacycle.exe\n")).as_deref(), Some(h));
    }

    #[test]
    fn version_compare() {
        assert!(is_newer("v1.2.0", "1.1.0"));
        assert!(is_newer("1.10.0", "1.9.3"));
        assert!(!is_newer("v1.1.0", "1.1.0"));
        assert!(!is_newer("1.0.9", "1.1.0"));
    }
}
