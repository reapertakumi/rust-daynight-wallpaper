//! Persistent settings (config.json in the data folder).

use crate::library::GenerationSettings;
use crate::paths;
use crate::schedule::DayTimes;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MonitorMode {
    /// Every monitor shows the same set.
    Same,
    /// Each monitor has its own set.
    Individual,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Automatic wallpaper changing on/off.
    pub enabled: bool,
    /// Cycle frozen on the current frame.
    pub paused: bool,
    /// Pinned cycle position (manual stage selection); overrides the clock.
    pub manual_pos: Option<f32>,
    /// Minutes between wallpaper updates.
    pub interval_minutes: u32,

    pub times: DayTimes,
    pub auto_sun: bool,
    pub latitude: f64,
    pub longitude: f64,

    pub active_set: Option<String>,
    pub monitor_mode: MonitorMode,
    /// Monitor device path -> set id (Individual mode).
    pub monitor_sets: BTreeMap<String, String>,

    pub generation: GenerationSettings,

    pub start_with_windows: bool,
    /// Keep the background engine running in the tray after closing the window.
    pub keep_in_tray: bool,

    /// Wallpapers that were set before LumaCycle took over (monitor path -> file).
    /// Key "*" is used when per-monitor paths are unavailable.
    pub original_wallpapers: BTreeMap<String, String>,

    /// Show a different wallpaper from the library each day.
    pub rotate_daily: bool,
    /// Don't change the wallpaper while Windows battery saver is on.
    pub pause_on_battery_saver: bool,
    /// Look for a new LumaCycle version on GitHub once a day.
    pub check_updates: bool,
    /// Version that last ran (used to refresh the icon cache after updates).
    pub last_version: String,
    /// Last automatic update check (RFC 3339).
    pub last_update_check: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            enabled: true,
            paused: false,
            manual_pos: None,
            interval_minutes: 10,
            times: DayTimes::default(),
            auto_sun: false,
            latitude: 51.5074,
            longitude: -0.1278,
            active_set: None,
            monitor_mode: MonitorMode::Same,
            monitor_sets: BTreeMap::new(),
            generation: GenerationSettings::default(),
            start_with_windows: true,
            keep_in_tray: true,
            original_wallpapers: BTreeMap::new(),
            rotate_daily: false,
            pause_on_battery_saver: true,
            check_updates: true,
            last_version: String::new(),
            last_update_check: String::new(),
        }
    }
}

pub const INTERVALS: [u32; 6] = [1, 5, 10, 15, 30, 60];

impl Config {
    pub fn load() -> Config {
        std::fs::read_to_string(paths::config_file())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        paths::write_atomic(&paths::config_file(), json.as_bytes())
    }

    /// Modification time of the config file (used by the background engine
    /// to notice changes made by the window).
    pub fn modified() -> Option<SystemTime> {
        std::fs::metadata(paths::config_file()).and_then(|m| m.modified()).ok()
    }

    /// Set shown on a given monitor (None = "all monitors").
    pub fn set_for_monitor(&self, monitor: Option<&str>) -> Option<String> {
        match (self.monitor_mode, monitor) {
            (MonitorMode::Individual, Some(m)) => {
                self.monitor_sets.get(m).cloned().or_else(|| self.current_set())
            }
            _ => self.current_set(),
        }
    }

    /// The wallpaper shown today: the active one, or with daily rotation a
    /// different set from the library each day (in import order).
    pub fn current_set(&self) -> Option<String> {
        if self.rotate_daily {
            let ids = crate::library::set_ids();
            if ids.len() > 1 {
                use chrono::Datelike;
                let day = chrono::Local::now().date_naive().num_days_from_ce().max(0) as usize;
                return Some(ids[day % ids.len()].clone());
            }
        }
        self.active_set.clone()
    }
}
