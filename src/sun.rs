//! Sunrise / sunset calculation (NOAA general solar position equations).

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SunTimes {
    /// Minutes after local midnight.
    Normal { sunrise: f64, noon: f64, sunset: f64 },
    /// The sun never sets (polar day).
    AlwaysUp { noon: f64 },
    /// The sun never rises (polar night).
    AlwaysDown { noon: f64 },
}

/// `day_of_year` is 1-based, `lat`/`lon` in degrees (east positive),
/// `utc_offset_min` is the local offset from UTC in minutes.
pub fn sun_times(day_of_year: u32, lat: f64, lon: f64, utc_offset_min: f64) -> SunTimes {
    let g = 2.0 * PI / 365.0 * (day_of_year as f64 - 1.0);
    let eqtime = 229.18
        * (0.000075 + 0.001868 * g.cos() - 0.032077 * g.sin() - 0.014615 * (2.0 * g).cos()
            - 0.040849 * (2.0 * g).sin());
    let decl = 0.006918 - 0.399912 * g.cos() + 0.070257 * g.sin() - 0.006758 * (2.0 * g).cos()
        + 0.000907 * (2.0 * g).sin()
        - 0.002697 * (3.0 * g).cos()
        + 0.00148 * (3.0 * g).sin();
    let lat_r = lat.clamp(-89.9, 89.9).to_radians();
    let noon = 720.0 - 4.0 * lon - eqtime + utc_offset_min;
    let cos_ha = (90.833f64.to_radians().cos()) / (lat_r.cos() * decl.cos()) - lat_r.tan() * decl.tan();
    let noon = noon.rem_euclid(1440.0);
    if cos_ha < -1.0 {
        return SunTimes::AlwaysUp { noon };
    }
    if cos_ha > 1.0 {
        return SunTimes::AlwaysDown { noon };
    }
    let ha = cos_ha.acos().to_degrees();
    SunTimes::Normal {
        sunrise: (noon - 4.0 * ha).rem_euclid(1440.0),
        noon,
        sunset: (noon + 4.0 * ha).rem_euclid(1440.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn london_midsummer() {
        // 21 June, London (51.5N, 0.13W), BST = UTC+60. Sunrise ~04:43, sunset ~21:21.
        match sun_times(172, 51.5, -0.13, 60.0) {
            SunTimes::Normal { sunrise, sunset, .. } => {
                assert!((sunrise - (4.0 * 60.0 + 43.0)).abs() < 6.0, "sunrise {sunrise}");
                assert!((sunset - (21.0 * 60.0 + 21.0)).abs() < 6.0, "sunset {sunset}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn polar() {
        assert!(matches!(sun_times(172, 78.0, 15.0, 120.0), SunTimes::AlwaysUp { .. }));
        assert!(matches!(sun_times(355, 78.0, 15.0, 60.0), SunTimes::AlwaysDown { .. }));
    }
}
