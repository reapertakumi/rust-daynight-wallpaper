//! The background engine: decides which frame each monitor should show and
//! applies it only when it actually changes.

use crate::config::{Config, MonitorMode};
use crate::library::{self, Progress, WallpaperSet};
use crate::platform;
use crate::schedule;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    /// Monitor device path; None = all monitors.
    pub monitor: Option<String>,
    pub set_id: String,
    pub frame: usize,
    pub path: PathBuf,
}

/// Cycle position to display at `minute` (manual pin wins).
pub fn position(cfg: &Config, minute: f32) -> f32 {
    if let Some(p) = cfg.manual_pos {
        return p;
    }
    let times = schedule::effective_times(cfg);
    times.position_at(schedule::quantize(minute, cfg.interval_minutes))
}

/// Work out what every monitor should display.
pub fn plan(
    cfg: &Config,
    monitors: &[platform::MonitorInfo],
    sets: &mut HashMap<String, WallpaperSet>,
    minute: f32,
) -> Vec<Target> {
    let pos = position(cfg, minute);
    let mut get = |id: &str| -> Option<WallpaperSet> {
        if !sets.contains_key(id) {
            let s = library::load_set(id)?;
            sets.insert(id.to_string(), s);
        }
        sets.get(id).cloned()
    };
    let mut out = vec![];
    let mut push = |monitor: Option<String>, set: Option<WallpaperSet>| {
        if let Some(set) = set {
            if set.frames.is_empty() {
                return;
            }
            let frame = set.frame_for_pos(pos);
            if let Some(path) = set.frame_path(frame) {
                out.push(Target { monitor, set_id: set.id.clone(), frame, path });
            }
        }
    };
    match cfg.monitor_mode {
        MonitorMode::Individual if !monitors.is_empty() => {
            for m in monitors {
                let id = cfg.set_for_monitor(Some(&m.id));
                push(Some(m.id.clone()), id.and_then(|i| get(&i)));
            }
        }
        _ => {
            let id = cfg.current_set();
            push(None, id.and_then(|i| get(&i)));
        }
    }
    out
}

pub struct Engine {
    pub cfg: Config,
    cfg_mtime: Option<SystemTime>,
    sets: HashMap<String, WallpaperSet>,
    last_applied: BTreeMap<String, PathBuf>,
    repairing: Arc<AtomicBool>,
    pub last_targets: Vec<Target>,
    pub last_error: Option<String>,
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Engine {
        Engine {
            cfg: Config::load(),
            cfg_mtime: Config::modified(),
            sets: HashMap::new(),
            last_applied: BTreeMap::new(),
            repairing: Arc::new(AtomicBool::new(false)),
            last_targets: vec![],
            last_error: None,
        }
    }

    /// Reload settings if the file changed. Returns true when reloaded.
    pub fn reload_if_changed(&mut self) -> bool {
        let m = Config::modified();
        if m != self.cfg_mtime {
            self.cfg = Config::load();
            self.cfg_mtime = m;
            self.sets.clear();
            return true;
        }
        false
    }

    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn force_reload(&mut self) {
        self.cfg = Config::load();
        self.cfg_mtime = Config::modified();
        self.sets.clear();
    }

    pub fn save_config(&mut self) {
        if let Err(e) = self.cfg.save() {
            platform::log(&format!("config save failed: {e}"));
        }
        self.cfg_mtime = Config::modified();
    }

    /// Remember the user's wallpapers before LumaCycle first replaces them.
    fn remember_originals(&mut self) {
        if !self.cfg.original_wallpapers.is_empty() {
            return;
        }
        let sets_dir = crate::paths::sets_dir();
        let current: BTreeMap<String, String> = platform::current_wallpapers()
            .into_iter()
            .filter(|(_, p)| !p.is_empty() && !PathBuf::from(p).starts_with(&sets_dir))
            .collect();
        if !current.is_empty() {
            self.cfg.original_wallpapers = current;
            self.save_config();
        }
    }

    /// Evaluate the schedule and change wallpapers if needed.
    /// `force` re-applies even if nothing changed (display change, resume).
    pub fn tick(&mut self, force: bool) {
        let reloaded = self.reload_if_changed();
        if reloaded {
            self.last_applied.clear();
        }
        if !self.cfg.enabled || self.cfg.paused {
            return;
        }
        // Battery saver: keep the current wallpaper until it's switched off.
        if self.cfg.pause_on_battery_saver && platform::battery_saver_on() {
            return;
        }
        let monitors = if self.cfg.monitor_mode == MonitorMode::Individual {
            platform::monitors()
        } else {
            vec![]
        };
        let targets = plan(&self.cfg, &monitors, &mut self.sets, schedule::now_minutes());
        if targets.is_empty() {
            return;
        }
        let mut remembered = false;
        for t in &targets {
            if !t.path.is_file() {
                self.start_repair(&t.set_id);
                continue;
            }
            let key = t.monitor.clone().unwrap_or_else(|| "*".into());
            if !force && self.last_applied.get(&key) == Some(&t.path) {
                continue;
            }
            if !remembered {
                self.remember_originals();
                remembered = true;
            }
            match platform::set_wallpaper(t.monitor.as_deref(), &t.path) {
                Ok(()) => {
                    if t.monitor.is_none() {
                        self.last_applied.clear();
                    }
                    self.last_applied.insert(key, t.path.clone());
                    self.last_error = None;
                }
                Err(e) => {
                    platform::log(&format!("set wallpaper failed: {e}"));
                    self.last_error = Some(e);
                }
            }
        }
        self.last_targets = targets;
    }

    /// Regenerate deleted frames in the background (once at a time).
    fn start_repair(&mut self, set_id: &str) {
        if self.repairing.swap(true, Ordering::SeqCst) {
            return;
        }
        let flag = self.repairing.clone();
        let id = set_id.to_string();
        self.sets.remove(set_id);
        platform::log(&format!("frames missing in set {id}; regenerating"));
        std::thread::spawn(move || {
            if let Some(mut set) = library::load_set(&id) {
                let progress = Progress::default();
                if let Err(e) = library::repair(&mut set, &progress) {
                    platform::log(&format!("repair failed for {id}: {e}"));
                }
            }
            flag.store(false, Ordering::SeqCst);
        });
    }

    /// Short status for the tray tooltip / menu.
    #[cfg_attr(not(windows), allow(dead_code))]
    pub fn status(&self) -> String {
        if !self.cfg.enabled {
            return "Automatic changes off".into();
        }
        let pos = position(&self.cfg, schedule::now_minutes());
        let stage = crate::engine::stage_at(pos).name();
        if self.cfg.paused {
            format!("Paused - {stage}")
        } else if self.cfg.manual_pos.is_some() {
            format!("Pinned - {stage}")
        } else {
            format!("Now: {stage}")
        }
    }
}
