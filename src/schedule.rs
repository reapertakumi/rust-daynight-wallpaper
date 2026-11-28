//! Maps the time of day to a position in the lighting cycle.
//!
//! Cycle positions: 0 Morning, 1 Midday, 2 Afternoon, 3 Golden hour,
//! 4 Sunset, 5 Dusk, 6 Twilight, 7 Night (wrapping back to Morning at 8).

use crate::config::Config;
use crate::sun::{self, SunTimes};
use chrono::{Datelike, Local, Offset, Timelike};
use serde::{Deserialize, Serialize};

/// Key times of the day in minutes after midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DayTimes {
    pub night_end: u32,
    pub sunrise: u32,
    pub morning: u32,
    pub midday: u32,
    pub golden_hour: u32,
    pub sunset: u32,
    pub night_start: u32,
}

impl Default for DayTimes {
    fn default() -> Self {
        DayTimes {
            night_end: 5 * 60 + 30,
            sunrise: 6 * 60 + 45,
            morning: 7 * 60 + 45,
            midday: 13 * 60,
            golden_hour: 18 * 60,
            sunset: 19 * 60,
            night_start: 20 * 60 + 30,
        }
    }
}

pub const FIELD_NAMES: [&str; 7] = [
    "Night ends",
    "Sunrise",
    "Morning",
    "Daytime peak",
    "Golden hour",
    "Sunset",
    "Night starts",
];

impl DayTimes {
    pub fn to_array(self) -> [u32; 7] {
        [self.night_end, self.sunrise, self.morning, self.midday, self.golden_hour, self.sunset, self.night_start]
    }

    pub fn from_array(a: [u32; 7]) -> DayTimes {
        DayTimes {
            night_end: a[0] % 1440,
            sunrise: a[1] % 1440,
            morning: a[2] % 1440,
            midday: a[3] % 1440,
            golden_hour: a[4] % 1440,
            sunset: a[5] % 1440,
            night_start: a[6] % 1440,
        }
    }

    /// Derive the full timeline from sunrise / solar noon / sunset.
    pub fn from_sun(sunrise: u32, noon: u32, sunset: u32) -> DayTimes {
        let m = |v: i64| v.rem_euclid(1440) as u32;
        let (sr, nn, ss) = (sunrise as i64, noon as i64, sunset as i64);
        DayTimes {
            night_end: m(sr - 50),
            sunrise: m(sr),
            morning: m(sr + 60),
            midday: m(nn),
            golden_hour: m(ss - 60),
            sunset: m(ss),
            night_start: m(ss + 80),
        }
        .normalized()
    }

    /// Times unwrapped relative to `night_end` (0..1440).
    fn unwrapped(&self) -> [u32; 7] {
        let a = self.to_array();
        let base = a[0];
        a.map(|v| (v + 1440 - base) % 1440)
    }

    /// True if the times are in day order (night end -> ... -> night start).
    pub fn is_ordered(&self) -> bool {
        let u = self.unwrapped();
        u.windows(2).all(|w| w[1] > w[0])
    }

    /// Fix any out-of-order times, keeping at least one minute between them.
    pub fn normalized(&self) -> DayTimes {
        let mut u = self.unwrapped().map(|v| v as i64);
        for i in 1..7 {
            u[i] = u[i].max(u[i - 1] + 1);
        }
        u[6] = u[6].min(1439);
        for i in (0..6).rev() {
            u[i] = u[i].min(u[i + 1] - 1);
        }
        let base = self.night_end as i64;
        DayTimes::from_array(u.map(|v| (v + base).rem_euclid(1440) as u32))
    }

    /// (unwrapped minute, cycle position) anchors.
    fn anchors(&self) -> [(f32, f32); 10] {
        let u = self.normalized().unwrapped().map(|v| v as f32);
        let (sr, mo, md, gh, ss, ns) = (u[1], u[2], u[3], u[4], u[5], u[6]);
        [
            (0.0, 7.0),
            (sr, 7.5),
            (mo, 8.0),
            (md, 9.0),
            ((md + gh) * 0.5, 10.0),
            (gh, 11.0),
            (ss, 12.0),
            (ss + (ns - ss) / 3.0, 13.0),
            (ss + (ns - ss) * 2.0 / 3.0, 14.0),
            (ns, 15.0),
        ]
    }

    /// Cycle position (0..8) at `minute` (minutes after midnight, may be fractional).
    pub fn position_at(&self, minute: f32) -> f32 {
        let base = self.normalized().night_end as f32;
        let d = (minute - base).rem_euclid(1440.0);
        let a = self.anchors();
        for w in a.windows(2) {
            let (m0, p0) = w[0];
            let (m1, p1) = w[1];
            if d >= m0 && d < m1 {
                let t = if m1 > m0 { (d - m0) / (m1 - m0) } else { 0.0 };
                return (p0 + (p1 - p0) * t).rem_euclid(8.0);
            }
        }
        7.0 // between night start and night end
    }
}

pub fn fmt_minutes(m: u32) -> String {
    format!("{:02}:{:02}", (m / 60) % 24, m % 60)
}

/// Current local time in minutes after midnight.
pub fn now_minutes() -> f32 {
    let n = Local::now();
    n.hour() as f32 * 60.0 + n.minute() as f32 + n.second() as f32 / 60.0
}

/// Sun times for today at the configured location, if any.
pub fn today_sun(cfg: &Config) -> Option<SunTimes> {
    if !cfg.auto_sun {
        return None;
    }
    let now = Local::now();
    let offset = now.offset().fix().local_minus_utc() as f64 / 60.0;
    Some(sun::sun_times(now.ordinal(), cfg.latitude, cfg.longitude, offset))
}

/// The timeline actually in effect today (manual, or computed from the sun).
pub fn effective_times(cfg: &Config) -> DayTimes {
    match today_sun(cfg) {
        Some(SunTimes::Normal { sunrise, noon, sunset }) => {
            DayTimes::from_sun(sunrise.round() as u32, noon.round() as u32, sunset.round() as u32)
        }
        // Polar day / night: fall back to the manual timeline.
        _ => cfg.times.normalized(),
    }
}

/// Minute value snapped down to the update interval.
pub fn quantize(minute: f32, interval_min: u32) -> f32 {
    let i = interval_min.max(1) as f32;
    (minute / i).floor() * i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_follow_the_day() {
        let t = DayTimes::default();
        assert_eq!(t.position_at(13.0 * 60.0), 1.0); // midday
        assert_eq!(t.position_at(19.0 * 60.0), 4.0); // sunset
        assert_eq!(t.position_at(2.0 * 60.0), 7.0); // night
        assert_eq!(t.position_at(23.0 * 60.0), 7.0); // night
        assert_eq!(t.position_at(18.0 * 60.0), 3.0); // golden hour
        let pre_dawn = t.position_at(6.0 * 60.0);
        assert!(pre_dawn > 7.0 && pre_dawn < 7.5, "{pre_dawn}");
        let early = t.position_at(7.0 * 60.0 + 15.0);
        assert!(early > 7.5 && early < 8.0, "{early}");
    }

    #[test]
    fn normalizes_bad_order() {
        let mut t = DayTimes::default();
        t.sunset = 17 * 60; // before golden hour
        assert!(!t.is_ordered());
        assert!(t.normalized().is_ordered());
    }

    #[test]
    fn handles_wrapping_night() {
        let t = DayTimes::from_sun(3 * 60, 12 * 60, 22 * 60 + 30); // night_start wraps past midnight
        assert!(t.is_ordered());
        assert_eq!(t.position_at(23.0 * 60.0 + 55.0), 7.0);
        assert!(t.position_at(23.0 * 60.0) > 4.0);
    }

    #[test]
    fn monotonic_through_day() {
        let t = DayTimes::default();
        let morning_off = t.morning - t.night_end;
        let mut prev = 7.0f32;
        for d in 0..1440u32 {
            let p = t.position_at(((t.night_end + d) % 1440) as f32);
            let u = if d < morning_off { p } else { p + 8.0 };
            assert!(u + 1e-4 >= prev, "position went backwards at +{d}: {u} < {prev}");
            prev = u;
        }
        assert_eq!(prev, 15.0);
    }
}
