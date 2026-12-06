//! LumaCycle lighting engine.
//!
//! Takes one photograph and re-lights it for a given time of day. All work is
//! done in linear light: white balance (colour temperature in mireds), exposure
//! with a sky/ground bias and ambient vignette, a perceptual tone curve
//! (shadows / highlights / contrast), saturation, scotopic "night vision"
//! blue shift, split toning, an atmospheric horizon glow, a hue-preserving
//! highlight clip, output gamma and ordered dithering to avoid banding in dark frames.
//!
//! Every stage is described by a [`Grade`]; intermediate frames interpolate
//! between grades, so a sequence always looks like the same photo evolving.

use image::RgbImage;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// The eight named lighting stages, in day order. The cycle wraps
/// Night -> Morning.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Stage {
    Morning,
    Midday,
    Afternoon,
    GoldenHour,
    Sunset,
    Dusk,
    Twilight,
    Night,
}

impl Stage {
    pub const ALL: [Stage; 8] = [
        Stage::Morning,
        Stage::Midday,
        Stage::Afternoon,
        Stage::GoldenHour,
        Stage::Sunset,
        Stage::Dusk,
        Stage::Twilight,
        Stage::Night,
    ];
    pub const COUNT: usize = 8;

    pub fn index(self) -> usize {
        Stage::ALL.iter().position(|s| *s == self).unwrap()
    }

    pub fn from_index(i: usize) -> Stage {
        Stage::ALL[i % Stage::COUNT]
    }

    pub fn name(self) -> &'static str {
        match self {
            Stage::Morning => "Morning",
            Stage::Midday => "Midday",
            Stage::Afternoon => "Afternoon",
            Stage::GoldenHour => "Golden Hour",
            Stage::Sunset => "Sunset",
            Stage::Dusk => "Dusk",
            Stage::Twilight => "Twilight",
            Stage::Night => "Night",
        }
    }

    /// File-name friendly name.
    pub fn slug(self) -> &'static str {
        match self {
            Stage::Morning => "Morning",
            Stage::Midday => "Midday",
            Stage::Afternoon => "Afternoon",
            Stage::GoldenHour => "GoldenHour",
            Stage::Sunset => "Sunset",
            Stage::Dusk => "Dusk",
            Stage::Twilight => "Twilight",
            Stage::Night => "Night",
        }
    }

    /// Representative UI colour (sRGB) for timelines.
    pub fn ui_color(self) -> [u8; 3] {
        match self {
            Stage::Morning => [246, 193, 119],
            Stage::Midday => [142, 199, 255],
            Stage::Afternoon => [242, 212, 155],
            Stage::GoldenHour => [245, 166, 35],
            Stage::Sunset => [239, 111, 94],
            Stage::Dusk => [123, 94, 167],
            Stage::Twilight => [60, 59, 122],
            Stage::Night => [20, 27, 58],
        }
    }
}

/// Name of the stage nearest to a continuous cycle position (0..8).
pub fn stage_at(pos: f32) -> Stage {
    Stage::from_index((pos.rem_euclid(8.0) + 0.5) as usize % 8)
}

/// Interpolated UI colour at a cycle position.
pub fn ui_color_at(pos: f32) -> [u8; 3] {
    let p = pos.rem_euclid(8.0);
    let i = p.floor() as usize;
    let t = p - p.floor();
    let a = Stage::from_index(i).ui_color();
    let b = Stage::from_index(i + 1).ui_color();
    [0, 1, 2].map(|c| (a[c] as f32 + (b[c] as f32 - a[c] as f32) * t).round() as u8)
}

/// Complete description of one lighting look. All fields interpolate linearly
/// (temperature interpolates in mired space).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Grade {
    /// Exposure change in EV stops (negative = darker).
    pub exposure: f32,
    /// Colour temperature of the light in Kelvin (6500 = neutral).
    pub temperature: f32,
    /// Green (-) / magenta (+) tint, -1..1.
    pub tint: f32,
    /// Contrast multiplier around middle grey (1 = neutral).
    pub contrast: f32,
    /// Saturation multiplier (1 = neutral).
    pub saturation: f32,
    /// Shadow lift (+) or crush (-), -1..1.
    pub shadows: f32,
    /// Highlight boost (+) or recovery (-), -1..1.
    pub highlights: f32,
    /// Output gamma (>1 darkens mid tones).
    pub gamma: f32,
    /// Scotopic night-vision amount, 0..1 (desaturated blue-shifted luminance).
    pub night: f32,
    pub shadow_tint: [f32; 3],
    pub shadow_tint_amount: f32,
    pub highlight_tint: [f32; 3],
    pub highlight_tint_amount: f32,
    /// Atmospheric glow colour (sRGB 0..1), strength and height (0 = top, 1 = bottom).
    pub glow_color: [f32; 3],
    pub glow: f32,
    pub glow_height: f32,
    /// EV difference between the top and bottom of the frame (sky keeps light longer).
    pub sky_bias: f32,
    /// Ambient darkness towards the edges, in EV at the corners.
    pub vignette: f32,
    /// Sky colour at the zenith / at the horizon (sRGB 0..1) and how strongly
    /// the detected sky is repainted with that gradient (0 = keep the photo's sky).
    pub sky_zenith: [f32; 3],
    pub sky_horizon: [f32; 3],
    pub sky_paint: f32,
    /// Colour that clouds catch (sunset pink, moonlit grey...).
    pub cloud_color: [f32; 3],
    /// Glow around the sun's side of the horizon, 0..1.
    pub sun_glow: f32,
    /// Warm key light from the sun's side / cool shade on the other, 0..1.
    pub sun_side: f32,
    /// Star field strength in the night sky, 0..1.
    pub stars: f32,
    /// Artificial lights (lamps, lit windows) glowing, 0..1.
    pub lights: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Grade {
            exposure: 0.0,
            temperature: 6500.0,
            tint: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            shadows: 0.0,
            highlights: 0.0,
            gamma: 1.0,
            night: 0.0,
            shadow_tint: [1.0, 1.0, 1.0],
            shadow_tint_amount: 0.0,
            highlight_tint: [1.0, 1.0, 1.0],
            highlight_tint_amount: 0.0,
            glow_color: [1.0, 0.6, 0.3],
            glow: 0.0,
            glow_height: 0.55,
            sky_bias: 0.0,
            vignette: 0.0,
            sky_zenith: [0.40, 0.60, 0.86],
            sky_horizon: [0.80, 0.86, 0.92],
            sky_paint: 0.0,
            cloud_color: [1.0, 1.0, 1.0],
            sun_glow: 0.0,
            sun_side: 0.0,
            stars: 0.0,
            lights: 0.0,
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

impl Grade {
    pub fn lerp(&self, o: &Grade, t: f32) -> Grade {
        let mired = lerp(1e6 / self.temperature, 1e6 / o.temperature, t);
        Grade {
            exposure: lerp(self.exposure, o.exposure, t),
            temperature: 1e6 / mired,
            tint: lerp(self.tint, o.tint, t),
            contrast: lerp(self.contrast, o.contrast, t),
            saturation: lerp(self.saturation, o.saturation, t),
            shadows: lerp(self.shadows, o.shadows, t),
            highlights: lerp(self.highlights, o.highlights, t),
            gamma: lerp(self.gamma, o.gamma, t),
            night: lerp(self.night, o.night, t),
            // Tint colours are blended pre-multiplied by their amount so a
            // stage with no tint does not drag the colour towards white.
            shadow_tint: blend_tint(self.shadow_tint, self.shadow_tint_amount, o.shadow_tint, o.shadow_tint_amount, t),
            shadow_tint_amount: lerp(self.shadow_tint_amount, o.shadow_tint_amount, t),
            highlight_tint: blend_tint(
                self.highlight_tint,
                self.highlight_tint_amount,
                o.highlight_tint,
                o.highlight_tint_amount,
                t,
            ),
            highlight_tint_amount: lerp(self.highlight_tint_amount, o.highlight_tint_amount, t),
            glow_color: blend_tint(self.glow_color, self.glow, o.glow_color, o.glow, t),
            glow: lerp(self.glow, o.glow, t),
            glow_height: lerp(self.glow_height, o.glow_height, t),
            sky_bias: lerp(self.sky_bias, o.sky_bias, t),
            vignette: lerp(self.vignette, o.vignette, t),
            sky_zenith: lerp3(self.sky_zenith, o.sky_zenith, t),
            sky_horizon: lerp3(self.sky_horizon, o.sky_horizon, t),
            sky_paint: lerp(self.sky_paint, o.sky_paint, t),
            cloud_color: lerp3(self.cloud_color, o.cloud_color, t),
            sun_glow: lerp(self.sun_glow, o.sun_glow, t),
            sun_side: lerp(self.sun_side, o.sun_side, t),
            stars: lerp(self.stars, o.stars, t),
            lights: lerp(self.lights, o.lights, t),
        }
    }
}

fn blend_tint(a: [f32; 3], wa: f32, b: [f32; 3], wb: f32, t: f32) -> [f32; 3] {
    let wa = wa.abs() * (1.0 - t);
    let wb = wb.abs() * t;
    if wa + wb < 1e-6 {
        return lerp3(a, b, t);
    }
    let s = 1.0 / (wa + wb);
    [0, 1, 2].map(|i| (a[i] * wa + b[i] * wb) * s)
}

/// User-facing intensity controls applied on top of the built-in looks.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Intensity {
    /// Scales how dark evening/night get (0.3..1.6).
    pub darkness: f32,
    /// Scales colour temperature shifts and tints (0..2).
    pub color: f32,
    /// Scales glow, sky bias and vignette (0..2).
    pub atmosphere: f32,
}

impl Default for Intensity {
    fn default() -> Self {
        Intensity { darkness: 1.0, color: 1.0, atmosphere: 1.0 }
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> [f32; 3] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}

/// The built-in look for each stage.
#[allow(clippy::needless_update)]
pub fn base_grade(stage: Stage) -> Grade {
    let d = Grade::default();
    match stage {
        Stage::Morning => Grade {
            exposure: -0.2,
            temperature: 5600.0,
            tint: 0.04,
            contrast: 1.0,
            saturation: 0.98,
            shadows: 0.03,
            highlights: -0.03,
            shadow_tint: rgb(150, 170, 230),
            shadow_tint_amount: 0.10,
            highlight_tint: rgb(255, 214, 170),
            highlight_tint_amount: 0.12,
            glow_color: rgb(255, 205, 150),
            glow: 0.05,
            glow_height: 0.5,
            sky_bias: 0.15,
            vignette: 0.10,
            sky_zenith: rgb(112, 160, 222),
            sky_horizon: rgb(248, 214, 192),
            sky_paint: 0.35,
            cloud_color: rgb(255, 226, 205),
            sun_glow: 0.18,
            sun_side: 0.12,
            ..d
        },
        Stage::Midday => d,
        Stage::Afternoon => Grade {
            exposure: -0.08,
            temperature: 5900.0,
            contrast: 1.03,
            saturation: 1.05,
            highlights: -0.04,
            highlight_tint: rgb(255, 226, 180),
            highlight_tint_amount: 0.06,
            sky_bias: 0.05,
            vignette: 0.05,
            sky_zenith: rgb(92, 148, 214),
            sky_horizon: rgb(214, 224, 228),
            sky_paint: 0.12,
            ..d
        },
        Stage::GoldenHour => Grade {
            exposure: -0.55,
            temperature: 4100.0,
            tint: 0.03,
            contrast: 1.05,
            saturation: 1.12,
            shadows: 0.04,
            highlights: -0.08,
            shadow_tint: rgb(120, 110, 170),
            shadow_tint_amount: 0.10,
            highlight_tint: rgb(255, 190, 110),
            highlight_tint_amount: 0.22,
            glow_color: rgb(255, 170, 80),
            glow: 0.12,
            glow_height: 0.52,
            sky_bias: 0.35,
            vignette: 0.20,
            sky_zenith: rgb(96, 128, 190),
            sky_horizon: rgb(255, 192, 122),
            sky_paint: 0.55,
            cloud_color: rgb(255, 196, 140),
            sun_glow: 0.35,
            sun_side: 0.35,
            ..d
        },
        Stage::Sunset => Grade {
            exposure: -1.15,
            temperature: 3500.0,
            tint: 0.10,
            contrast: 1.06,
            saturation: 1.16,
            shadows: 0.05,
            highlights: -0.10,
            gamma: 1.02,
            shadow_tint: rgb(110, 80, 160),
            shadow_tint_amount: 0.22,
            highlight_tint: rgb(255, 140, 120),
            highlight_tint_amount: 0.30,
            glow_color: rgb(255, 120, 90),
            glow: 0.16,
            glow_height: 0.5,
            sky_bias: 0.65,
            vignette: 0.32,
            sky_zenith: rgb(64, 72, 140),
            sky_horizon: rgb(255, 124, 72),
            sky_paint: 0.82,
            cloud_color: rgb(255, 140, 128),
            sun_glow: 0.55,
            sun_side: 0.5,
            lights: 0.25,
            ..d
        },
        Stage::Dusk => Grade {
            exposure: -2.05,
            temperature: 7800.0,
            tint: 0.08,
            contrast: 1.02,
            saturation: 0.85,
            shadows: 0.06,
            highlights: -0.06,
            gamma: 1.04,
            night: 0.22,
            shadow_tint: rgb(70, 80, 170),
            shadow_tint_amount: 0.30,
            highlight_tint: rgb(230, 140, 190),
            highlight_tint_amount: 0.18,
            glow_color: rgb(220, 120, 170),
            glow: 0.06,
            glow_height: 0.5,
            sky_bias: 0.75,
            vignette: 0.40,
            sky_zenith: rgb(30, 42, 98),
            sky_horizon: rgb(206, 112, 122),
            sky_paint: 0.9,
            cloud_color: rgb(160, 108, 150),
            sun_glow: 0.22,
            sun_side: 0.15,
            stars: 0.12,
            lights: 0.7,
            ..d
        },
        Stage::Twilight => Grade {
            exposure: -3.0,
            temperature: 9800.0,
            tint: 0.06,
            contrast: 1.04,
            saturation: 0.72,
            shadows: 0.08,
            highlights: -0.04,
            gamma: 1.05,
            night: 0.45,
            shadow_tint: rgb(45, 55, 150),
            shadow_tint_amount: 0.40,
            highlight_tint: rgb(150, 120, 220),
            highlight_tint_amount: 0.22,
            glow_color: rgb(110, 90, 200),
            glow: 0.03,
            glow_height: 0.45,
            sky_bias: 0.6,
            vignette: 0.48,
            sky_zenith: rgb(14, 20, 56),
            sky_horizon: rgb(72, 62, 124),
            sky_paint: 0.95,
            cloud_color: rgb(70, 70, 108),
            sun_glow: 0.06,
            stars: 0.55,
            lights: 0.95,
            ..d
        },
        Stage::Night => Grade {
            exposure: -3.6,
            temperature: 11500.0,
            tint: 0.02,
            contrast: 1.12,
            saturation: 0.55,
            shadows: 0.12,
            highlights: 0.02,
            gamma: 1.06,
            night: 0.62,
            shadow_tint: rgb(30, 45, 120),
            shadow_tint_amount: 0.38,
            highlight_tint: rgb(150, 170, 255),
            highlight_tint_amount: 0.20,
            glow: 0.0,
            sky_bias: 0.35,
            vignette: 0.42,
            sky_zenith: rgb(6, 9, 24),
            sky_horizon: rgb(24, 33, 64),
            sky_paint: 0.97,
            cloud_color: rgb(46, 52, 80),
            stars: 1.0,
            lights: 1.0,
            ..d
        },
    }
}

/// Built-in look adjusted by the user's intensity settings.
pub fn grade_for(stage: Stage, k: &Intensity) -> Grade {
    let g = base_grade(stage);
    let n = Grade::default();
    let darkness = k.darkness.clamp(0.0, 3.0);
    let color = k.color.clamp(0.0, 3.0);
    let atmo = k.atmosphere.clamp(0.0, 3.0);
    let mired_n = 1e6 / n.temperature;
    let mired = mired_n + (1e6 / g.temperature - mired_n) * color;
    Grade {
        exposure: g.exposure * darkness,
        temperature: (1e6 / mired.max(40.0)).clamp(1500.0, 25000.0),
        tint: g.tint * color,
        saturation: 1.0 + (g.saturation - 1.0) * color.clamp(0.5, 1.5),
        gamma: 1.0 + (g.gamma - 1.0) * darkness,
        night: (g.night * darkness).clamp(0.0, 1.0),
        shadow_tint_amount: (g.shadow_tint_amount * color).clamp(0.0, 1.0),
        highlight_tint_amount: (g.highlight_tint_amount * color).clamp(0.0, 1.0),
        glow: g.glow * atmo,
        sky_bias: g.sky_bias * atmo,
        vignette: g.vignette * atmo,
        sky_paint: (g.sky_paint * color.min(1.0)).clamp(0.0, 1.0),
        sun_glow: g.sun_glow * atmo,
        sun_side: (g.sun_side * color).clamp(0.0, 1.0),
        stars: (g.stars * atmo).clamp(0.0, 1.5),
        lights: (g.lights * darkness.min(1.0)).clamp(0.0, 1.0),
        ..g
    }
}

/// Grade for a continuous cycle position (0 = Morning ... 7 = Night, wraps at 8).
pub fn grade_at(pos: f32, k: &Intensity) -> Grade {
    let p = pos.rem_euclid(8.0);
    let i = p.floor() as usize;
    let t = p - p.floor();
    let a = grade_for(Stage::from_index(i), k);
    let b = grade_for(Stage::from_index(i + 1), k);
    // Smoothstep so frames ease into each stage's look.
    let t = t * t * (3.0 - 2.0 * t);
    a.lerp(&b, t)
}

// ---------------------------------------------------------------------------
// Colour helpers
// ---------------------------------------------------------------------------

fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// Approximate sRGB colour of a black body at `k` Kelvin (Tanner Helland fit).
fn kelvin_rgb(k: f32) -> [f32; 3] {
    let t = (k / 100.0).clamp(10.0, 400.0);
    let r = if t <= 66.0 { 255.0 } else { 329.698_73 * (t - 60.0).powf(-0.133_204_76) };
    let g = if t <= 66.0 {
        99.470_8 * t.ln() - 161.119_57
    } else {
        288.122_16 * (t - 60.0).powf(-0.075_514_85)
    };
    let b = if t >= 66.0 {
        255.0
    } else if t <= 19.0 {
        0.0
    } else {
        138.517_73 * (t - 10.0).ln() - 305.044_8
    };
    [r, g, b].map(|c| srgb_to_linear((c / 255.0).clamp(0.0, 1.0)))
}

const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

fn luma(c: [f32; 3]) -> f32 {
    c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]
}

/// Normalise a colour so its luminance is 1 (pure hue/chroma multiplier).
fn unit_luma(c: [f32; 3]) -> [f32; 3] {
    let l = luma(c).max(1e-4);
    c.map(|v| v / l)
}

/// White balance gains for a light temperature, luminance neutral.
fn white_balance(temp: f32, tint: f32) -> [f32; 3] {
    let lit = kelvin_rgb(temp);
    let neutral = kelvin_rgb(6500.0);
    let mut g = [lit[0] / neutral[0], lit[1] / neutral[1], lit[2] / neutral[2]];
    g[1] *= 1.0 - tint * 0.25;
    unit_luma(g)
}

/// Pre-computed per-frame constants.
struct Prepared {
    wb: [f32; 3],
    contrast: f32,
    saturation: f32,
    shadows: f32,
    highlights: f32,
    night: f32,
    night_color: [f32; 3],
    st: [f32; 3],
    st_amt: f32,
    ht: [f32; 3],
    ht_amt: f32,
    out_lut: Vec<f32>,
}

const OUT_LUT_SIZE: usize = 16384;

impl Prepared {
    fn new(g: &Grade) -> Prepared {
        let gamma = g.gamma.clamp(0.3, 3.0);
        let out_lut = (0..OUT_LUT_SIZE)
            .map(|i| {
                let v = i as f32 / (OUT_LUT_SIZE - 1) as f32;
                linear_to_srgb(v).powf(gamma) * 255.0
            })
            .collect();
        Prepared {
            wb: white_balance(g.temperature, g.tint),
            contrast: g.contrast.max(0.1),
            saturation: g.saturation.max(0.0),
            shadows: g.shadows.clamp(-1.0, 1.0),
            highlights: g.highlights.clamp(-1.0, 1.0),
            night: g.night.clamp(0.0, 1.0),
            night_color: unit_luma([0.55, 0.78, 1.35]),
            st: unit_luma(g.shadow_tint.map(srgb_to_linear)),
            st_amt: g.shadow_tint_amount.clamp(0.0, 1.0),
            ht: unit_luma(g.highlight_tint.map(srgb_to_linear)),
            ht_amt: g.highlight_tint_amount.clamp(0.0, 1.0),
            out_lut,
        }
    }
}

/// 4x4 Bayer matrix for ordered dithering, centred on zero (in 8-bit units).
const BAYER: [[f32; 4]; 4] = [
    [0.0, 8.0, 2.0, 10.0],
    [12.0, 4.0, 14.0, 6.0],
    [3.0, 11.0, 1.0, 9.0],
    [15.0, 7.0, 13.0, 5.0],
];

// ---------------------------------------------------------------------------
// Scene analysis
// ---------------------------------------------------------------------------

/// What the engine knows about a photo's content: where the sky is, which side
/// the sun is on and where the artificial lights are. Computed once per source
/// image on a small working copy; resolution independent (maps are sampled with
/// normalised coordinates), so the same `Scene` serves previews and full renders.
#[derive(Clone, Debug)]
pub struct Scene {
    mw: usize,
    mh: usize,
    /// Soft sky mask, 0..1.
    sky: Vec<f32>,
    /// Mean linear luminance of the sky on each working row.
    sky_row: Vec<f32>,
    /// Blurred linear luminance (for local contrast).
    local: Vec<f32>,
    /// Blurred light-source map (bloom / light spill).
    bloom: Vec<f32>,
    /// Fraction of the frame that is sky.
    pub sky_fraction: f32,
    /// Average height of the horizon (bottom of the sky), 0 = top, 1 = bottom.
    pub horizon: f32,
    /// Horizontal position of the brightest part of the sky (where the sun is), 0..1.
    pub sun_x: f32,
}

const WORK_W: usize = 256;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn box_blur(src: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    if r == 0 || w == 0 || h == 0 {
        return src.to_vec();
    }
    let mut tmp = vec![0.0; w * h];
    let mut out = vec![0.0; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(r), (x + r).min(w - 1));
            let s: f32 = src[y * w + a..=y * w + b].iter().sum();
            tmp[y * w + x] = s / (b - a + 1) as f32;
        }
    }
    for x in 0..w {
        for y in 0..h {
            let (a, b) = (y.saturating_sub(r), (y + r).min(h - 1));
            let s: f32 = (a..=b).map(|yy| tmp[yy * w + x]).sum();
            out[y * w + x] = s / (b - a + 1) as f32;
        }
    }
    out
}

/// How "light-source like" a pixel is: bright and warm-saturated (lamps, lit
/// windows, signs) or a near-white local peak. `rel` = luminance / local mean.
fn emissive(r: f32, g: f32, b: f32, rel: f32) -> f32 {
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    if mx < 0.45 {
        return 0.0;
    }
    let sat = (mx - mn) / mx.max(1e-4);
    // Warm hues: red >= green >= blue, roughly 15..60 degrees.
    let warm = smoothstep(0.25, 0.55, (r - b) / mx.max(1e-4)) * smoothstep(0.25, 0.55, g / r.max(1e-4));
    let warm_light = smoothstep(0.55, 0.85, mx) * smoothstep(0.18, 0.45, sat) * warm * smoothstep(1.05, 1.5, rel);
    let white_light = smoothstep(0.88, 0.98, mn) * smoothstep(1.7, 2.6, rel);
    warm_light.max(white_light)
}

impl Scene {
    /// Analyse an image.
    pub fn analyse(src: &RgbImage) -> Scene {
        let (w, h) = src.dimensions();
        let mw = (w as usize).clamp(1, WORK_W);
        let mh = ((h as f64 * mw as f64 / w.max(1) as f64).round() as usize).max(1);
        let small = image::imageops::resize(src, mw as u32, mh as u32, image::imageops::FilterType::Triangle);
        let px: Vec<[f32; 3]> = small.pixels().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
        let lum_s: Vec<f32> = px.iter().map(|c| luma(*c)).collect(); // perceptual-ish (sRGB)
        let lum_l: Vec<f32> = px.iter().map(|c| luma(c.map(srgb_to_linear))).collect();

        // --- Sky: smooth, bright, blue or white/grey, connected to the top edge.
        let grad = |x: usize, y: usize| -> f32 {
            let at = |xx: isize, yy: isize| lum_s[(yy.clamp(0, mh as isize - 1) as usize) * mw + xx.clamp(0, mw as isize - 1) as usize];
            let (x, y) = (x as isize, y as isize);
            let gx = at(x + 1, y) - at(x - 1, y);
            let gy = at(x, y + 1) - at(x, y - 1);
            (gx * gx + gy * gy).sqrt()
        };
        let max_row = ((mh as f32) * 0.85) as usize;
        // 0 = not sky-like, 1 = blue sky, 2 = white/grey (cloud, overcast, or
        // snow/walls that only look like sky).
        let kind: Vec<u8> = (0..mw * mh)
            .map(|i| {
                let (x, y) = (i % mw, i / mw);
                let [r, g, b] = px[i];
                let mx = r.max(g).max(b);
                let sat = (mx - r.min(g).min(b)) / mx.max(1e-4);
                if y >= max_row || lum_s[i] <= 0.28 || grad(x, y) >= 0.4 {
                    0
                } else if lum_s[i] > 0.42 && sat > 0.15 && b > r * 1.08 && b >= g * 0.9 {
                    1
                } else if sat < 0.18 && lum_s[i] > 0.55 {
                    2
                } else {
                    0
                }
            })
            .collect();
        // Sky hangs from the top of the frame. Scan each column downwards: blue
        // pixels are sky; a white run counts as sky (a cloud) only if blue sky
        // continues below it, or if it starts at the top edge and is large
        // (overcast). A white run resting on the scenery is snow, a roof or a
        // wall. Short gaps (wires, thin branches) are bridged.
        let gap = (mh / 40).max(3);
        let mut sky = vec![0u8; mw * mh];
        for x in 0..mw {
            let mut pending: Vec<usize> = Vec::new();
            let mut pending_from_top = false;
            let mut miss = 0;
            let mut last: Option<usize> = None;
            let dist = |a: usize, b: usize| -> f32 { (0..3).map(|k| (px[a][k] - px[b][k]).powi(2)).sum::<f32>().sqrt() };
            for y in 0..mh {
                let i = y * mw + x;
                // Blue must continue the sky seen above it; a sudden jump to a
                // different blue is a wall, window grid or water.
                let k = match (kind[i], last) {
                    (1, Some(l)) if pending.is_empty() && dist(i, l) > 0.15 => 0,
                    (k, _) => k,
                };
                if k == 1 {
                    last = Some(i);
                }
                match k {
                    1 => {
                        for &j in &pending {
                            sky[j] = 1;
                        }
                        pending.clear();
                        sky[i] = 1;
                        miss = 0;
                    }
                    2 => {
                        if pending.is_empty() {
                            pending_from_top = y == 0;
                        }
                        pending.push(i);
                        miss = 0;
                    }
                    _ => {
                        // A white run that meets scenery is scenery.
                        miss += 1;
                        if miss > gap || !pending.is_empty() {
                            break;
                        }
                    }
                }
            }
            if pending_from_top && pending.len() > mh / 4 {
                for &j in &pending {
                    sky[j] = 1;
                }
            }
        }
        let morph = |m: &[u8], want: u8| -> Vec<u8> {
            (0..mw * mh)
                .map(|i| {
                    let (x, y) = (i % mw, i / mw);
                    let mut any = m[i] == want;
                    for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)] {
                        let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                        if xx >= 0 && yy >= 0 && (xx as usize) < mw && (yy as usize) < mh && m[yy as usize * mw + xx as usize] == want {
                            any = true;
                        }
                    }
                    if any { want } else { 1 - want }
                })
                .collect()
        };
        // Grow sideways/upwards into blue sky the column scan missed (behind
        // a cloud resting on a rooftop, between wires). Blue only, and close
        // to the colour growth started from, so it never reaches roofs/snow.
        let mut stack: Vec<(usize, usize)> = (0..mw * mh).filter(|&i| sky[i] == 1).map(|i| (i, i)).collect();
        while let Some((i, seed)) = stack.pop() {
            let (x, y) = (i % mw, i / mw);
            // Sideways and upwards only: never down into the scenery.
            for (dx, dy) in [(-1i32, 0i32), (1, 0), (0, -1)] {
                let (xx, yy) = (x as i32 + dx, y as i32 + dy);
                if xx < 0 || yy < 0 || xx as usize >= mw || yy as usize >= mh {
                    continue;
                }
                let j = yy as usize * mw + xx as usize;
                if sky[j] == 0 && kind[j] == 1 && kind[seed] == 1 {
                    // Compare with the colour growth started from, so a soft
                    // edge cannot drift step by step into a white roof.
                    let d: f32 = (0..3).map(|k| (px[seed][k] - px[j][k]).powi(2)).sum::<f32>().sqrt();
                    if d < 0.06 {
                        sky[j] = 1;
                        stack.push((j, seed));
                    }
                }
            }
        }
        // Close pinholes (cloud outlines, specks), then drop isolated specks.
        let mut sky = morph(&morph(&sky, 1), 0);
        // Fill holes: non-sky patches that are enclosed by sky and do not
        // reach the bottom of the frame (cloud edges, specks) are sky. Real
        // scenery always connects down to the ground.
        if sky.contains(&1) {
            let mut ground = vec![false; mw * mh];
            let mut st: Vec<usize> = (0..mw).map(|x| (mh - 1) * mw + x).filter(|&i| sky[i] == 0).collect();
            for &i in &st {
                ground[i] = true;
            }
            while let Some(i) = st.pop() {
                let (x, y) = (i % mw, i / mw);
                let mut go = |j: usize| {
                    if !ground[j] && sky[j] == 0 {
                        ground[j] = true;
                        st.push(j);
                    }
                };
                if x > 0 {
                    go(i - 1);
                }
                if x + 1 < mw {
                    go(i + 1);
                }
                if y > 0 {
                    go(i - mw);
                }
                if y + 1 < mh {
                    go(i + mw);
                }
            }
            for i in 0..mw * mh {
                if !ground[i] {
                    sky[i] = 1;
                }
            }
        }
        let count = sky.iter().filter(|&&v| v == 1).count();
        let sky_fraction = count as f32 / (mw * mh) as f32;
        let has_sky = sky_fraction > 0.03;

        let mut sky_row = vec![f32::NAN; mh];
        let (mut hsum, mut hn) = (0.0f32, 0.0f32);
        let (mut sx, mut sw) = (0.0f32, 0.0f32);
        if has_sky {
            for y in 0..mh {
                let (mut s, mut n) = (0.0, 0.0);
                for x in 0..mw {
                    // Reference from clear (blue) sky so cloudy rows don't
                    // shift the level and band the gradient.
                    if sky[y * mw + x] == 1 && kind[y * mw + x] == 1 {
                        s += lum_l[y * mw + x];
                        n += 1.0;
                    }
                    if sky[y * mw + x] == 1 {
                        let wgt = lum_l[y * mw + x].powi(6);
                        sx += wgt * (x as f32 + 0.5) / mw as f32;
                        sw += wgt;
                    }
                }
                if n > 0.0 {
                    sky_row[y] = s / n;
                }
            }
            for x in 0..mw {
                if let Some(y) = (0..mh).rev().find(|&y| sky[y * mw + x] == 1) {
                    hsum += (y as f32 + 1.0) / mh as f32;
                    hn += 1.0;
                }
            }
        }
        // Fill rows without sky from the nearest row above (or below).
        let mut last = f32::NAN;
        for v in sky_row.iter_mut() {
            if v.is_nan() { *v = last } else { last = *v }
        }
        let all_sky = {
            let (s, n) = (0..mw * mh).filter(|&i| sky[i] == 1).fold((0.0f32, 0.0f32), |(s, n), i| (s + lum_l[i], n + 1.0));
            if n > 0.0 { s / n } else { 0.5 }
        };
        // Overcast skies have no blue rows: use the mean of all sky pixels.
        let first = sky_row.iter().copied().find(|v| !v.is_nan()).unwrap_or(all_sky);
        for v in sky_row.iter_mut() {
            if v.is_nan() {
                *v = first;
            }
            *v = v.max(1e-3);
        }
        // Smooth the reference vertically (the sky's own gradient is slow).
        let sky_row = box_blur(&sky_row, 1, mh, (mh / 30).max(2));
        let skyf: Vec<f32> = if has_sky { sky.iter().map(|&v| v as f32).collect() } else { vec![0.0; mw * mh] };
        let sky_soft = box_blur(&skyf, mw, mh, 1);

        // --- Local luminance and light sources.
        let local = box_blur(&lum_l, mw, mh, (mw / 40).max(2));
        let emit: Vec<f32> = (0..mw * mh)
            .map(|i| {
                let [r, g, b] = px[i];
                emissive(r, g, b, lum_l[i] / local[i].max(1e-3)) * (1.0 - sky_soft[i])
            })
            .collect();
        let bloom = box_blur(&box_blur(&emit, mw, mh, (mw / 50).max(2)), mw, mh, (mw / 50).max(2));

        Scene {
            mw,
            mh,
            sky: sky_soft,
            sky_row,
            local,
            bloom,
            sky_fraction: if has_sky { sky_fraction } else { 0.0 },
            horizon: if hn > 0.0 { (hsum / hn).clamp(0.15, 0.95) } else { 0.45 },
            sun_x: if sw > 0.0 { (sx / sw).clamp(0.05, 0.95) } else { 0.5 },
        }
    }

    /// Debug view: sky mask (red), light sources (yellow) over a dimmed copy.
    pub fn debug_image(&self) -> RgbImage {
        RgbImage::from_fn(self.mw as u32, self.mh as u32, |x, y| {
            let i = y as usize * self.mw + x as usize;
            let s = self.sky[i];
            let b = (self.bloom[i] * 4.0).min(1.0);
            let l = self.local[i].sqrt() * 120.0;
            image::Rgb([
                (l + s * 135.0 + b * 135.0).min(255.0) as u8,
                (l + b * 135.0).min(255.0) as u8,
                l.min(255.0) as u8,
            ])
        })
    }

    /// Bilinear sample of a working map at normalised coordinates.
    #[inline]
    fn sample(&self, map: &[f32], fx: f32, fy: f32) -> f32 {
        let x = (fx * self.mw as f32 - 0.5).clamp(0.0, (self.mw - 1) as f32);
        let y = (fy * self.mh as f32 - 0.5).clamp(0.0, (self.mh - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.mw - 1), (y0 + 1).min(self.mh - 1));
        let (tx, ty) = (x - x0 as f32, y - y0 as f32);
        let a = map[y0 * self.mw + x0] + (map[y0 * self.mw + x1] - map[y0 * self.mw + x0]) * tx;
        let b = map[y1 * self.mw + x0] + (map[y1 * self.mw + x1] - map[y1 * self.mw + x0]) * tx;
        a + (b - a) * ty
    }

    #[inline]
    fn sky_row_at(&self, fy: f32) -> f32 {
        let y = (fy * self.mh as f32 - 0.5).clamp(0.0, (self.mh - 1) as f32);
        let y0 = y as usize;
        let y1 = (y0 + 1).min(self.mh - 1);
        let t = y - y0 as f32;
        self.sky_row[y0] + (self.sky_row[y1] - self.sky_row[y0]) * t
    }
}

/// Cheap integer hash for the deterministic star field.
#[inline]
fn hash(x: u32, y: u32, seed: u32) -> u32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ seed.wrapping_mul(0xcb1a_b31f);
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^ (h >> 15)
}

#[inline]
fn unit(h: u32) -> f32 {
    (h & 0xffff) as f32 / 65535.0
}

/// Linear-light star brightness at pixel (x, y). Stars sit one per grid cell
/// (or none) so the field is stable across frames and resolutions.
#[inline]
fn star_at(x: u32, y: u32, cell: f32) -> f32 {
    let cx = (x as f32 / cell) as u32;
    let cy = (y as f32 / cell) as u32;
    let h = hash(cx, cy, 7);
    if unit(h) > 0.42 {
        return 0.0;
    }
    let sx = (cx as f32 + 0.2 + 0.6 * unit(h >> 7)) * cell;
    let sy = (cy as f32 + 0.2 + 0.6 * unit(h >> 13)) * cell;
    let mag = unit(hash(cx, cy, 11));
    let bright = 0.08 + 0.9 * mag * mag * mag;
    let r = (cell * (0.035 + 0.05 * mag)).max(0.55);
    let dx = x as f32 + 0.5 - sx;
    let dy = y as f32 + 0.5 - sy;
    bright * (-(dx * dx + dy * dy) / (r * r)).exp()
}

/// Re-light `src` with `grade`, analysing the scene first. When rendering many
/// frames of the same image, call [`Scene::analyse`] once and use [`render_scene`].
#[cfg(test)]
pub fn render(src: &RgbImage, grade: &Grade) -> RgbImage {
    render_scene(src, &Scene::analyse(src), grade)
}

/// Re-light `src` with `grade` using a pre-computed scene analysis.
/// Output has the same resolution.
#[allow(clippy::needless_range_loop)]
pub fn render_scene(src: &RgbImage, scene: &Scene, grade: &Grade) -> RgbImage {
    let (w, h) = src.dimensions();
    let mut out = RgbImage::new(w, h);
    if w == 0 || h == 0 {
        return out;
    }
    let p = Prepared::new(grade);
    let in_lut: Vec<f32> = (0..256).map(|i| srgb_to_linear(i as f32 / 255.0)).collect();

    // Separable spatial factors: exposure * sky bias * vignette.
    let aspect = w as f32 / h as f32;
    let norm = 1.0 / (aspect * aspect * 0.25 + 0.25);
    let row_gain: Vec<f32> = (0..h)
        .map(|y| {
            let fy = (y as f32 + 0.5) / h as f32;
            let dy = fy - 0.5;
            let ev = grade.exposure + grade.sky_bias * (0.5 - fy) - grade.vignette * dy * dy * norm;
            ev.exp2()
        })
        .collect();
    // Directional sun: warm, brighter light on the sun's side, cool shade opposite.
    let sun_tint = unit_luma(rgb(255, 176, 110).map(srgb_to_linear));
    let shade_tint = unit_luma(rgb(150, 170, 230).map(srgb_to_linear));
    let col_gain: Vec<[f32; 3]> = (0..w)
        .map(|x| {
            let fx = (x as f32 + 0.5) / w as f32;
            let dx = (fx - 0.5) * aspect;
            let v = (-grade.vignette * dx * dx * norm).exp2();
            let near = (1.0 - (fx - scene.sun_x).abs() * 1.4).clamp(0.0, 1.0); // 1 at the sun's side
            let s = grade.sun_side;
            let ev = s * 0.45 * (near - 0.5);
            let warm = s * 0.35 * near;
            let cool = s * 0.25 * (1.0 - near);
            let k = ev.exp2() * v;
            [0, 1, 2].map(|c| k * (1.0 + warm * (sun_tint[c] - 1.0)) * (1.0 + cool * (shade_tint[c] - 1.0)))
        })
        .collect();
    let glow_lin = grade.glow_color.map(srgb_to_linear);
    let row_glow: Vec<f32> = (0..h)
        .map(|y| {
            let fy = (y as f32 + 0.5) / h as f32;
            let d = (fy - grade.glow_height) / 0.22;
            grade.glow * (-d * d).exp()
        })
        .collect();

    let sky_on = scene.sky_fraction > 0.0 && (grade.sky_paint > 0.0 || grade.stars > 0.0);
    let zen = grade.sky_zenith.map(srgb_to_linear);
    let hor = grade.sky_horizon.map(srgb_to_linear);
    let cloud = unit_luma(grade.cloud_color.map(srgb_to_linear));
    let cloud_l = luma(grade.cloud_color.map(srgb_to_linear));
    let light_col = unit_luma(rgb(255, 184, 108).map(srgb_to_linear));
    let lights = grade.lights.clamp(0.0, 1.0);
    let star_cell = (w.max(h) as f32 / 230.0).max(3.0);
    let horizon = scene.horizon;

    let src_raw = src.as_raw();
    let stride = w as usize * 3;
    out.as_mut()
        .par_chunks_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let srow = &src_raw[y * stride..(y + 1) * stride];
            let fy = (y as f32 + 0.5) / h as f32;
            let rg = row_gain[y];
            let gl = row_glow[y];
            let glow = [glow_lin[0] * gl, glow_lin[1] * gl, glow_lin[2] * gl];
            let bayer = &BAYER[y & 3];
            // Sky gradient for this row: zenith -> horizon.
            let ty = (fy / horizon).clamp(0.0, 1.0);
            let tg = ty.powf(1.6);
            let grad_row = [0, 1, 2].map(|k| zen[k] + (hor[k] - zen[k]) * tg);
            let sky_ref = scene.sky_row_at(fy);
            let star_fade = smoothstep(0.98, 0.55, ty);
            for x in 0..w as usize {
                let i = x * 3;
                let fx = (x as f32 + 0.5) / w as f32;
                let orig = [in_lut[srow[i] as usize], in_lut[srow[i + 1] as usize], in_lut[srow[i + 2] as usize]];
                let mut c = orig;
                // 1. White balance + exposure (sky bias, vignette, sun direction).
                let cg = &col_gain[x];
                for k in 0..3 {
                    c[k] *= p.wb[k] * rg * cg[k];
                }
                // 2. Tone curve on perceptual luminance, applied as a ratio
                //    so hue is preserved.
                let l = luma(c);
                let pl = l.max(0.0).sqrt();
                let mut q = pl;
                let inv = 1.0 - q.min(1.0);
                q += p.shadows * 0.6 * q * inv * inv;
                q += p.highlights * 0.6 * q * q * inv;
                const PIVOT: f32 = 0.43;
                q = PIVOT + (q - PIVOT) * p.contrast;
                q = q.max(0.0);
                let nl = q * q;
                if l > 1e-6 {
                    let r = nl / l;
                    for v in c.iter_mut() {
                        *v *= r;
                    }
                }
                // 3. Saturation.
                let l = luma(c);
                for v in c.iter_mut() {
                    *v = l + (*v - l) * p.saturation;
                }
                // 4. Scotopic night vision.
                if p.night > 0.0 {
                    for k in 0..3 {
                        c[k] += (l * p.night_color[k] - c[k]) * p.night;
                    }
                }
                // 5. Split toning by perceptual luminance.
                let pq = q.min(1.0);
                let ws = (1.0 - pq) * (1.0 - pq) * p.st_amt;
                let wh = pq * pq * p.ht_amt;
                for k in 0..3 {
                    c[k] *= (1.0 + ws * (p.st[k] - 1.0)) * (1.0 + wh * (p.ht[k] - 1.0));
                }
                // 6. Sky: repaint with the stage's gradient, keeping the photo's
                //    cloud structure; clouds catch the stage's light colour.
                if sky_on {
                    let mut m = scene.sample(&scene.sky, fx, fy);
                    if m > 0.002 {
                        let ol = luma(orig);
                        let rel = ol / sky_ref;
                        // Sharpen the soft working mask, then let luminance decide
                        // at full resolution: thin dark details (branches,
                        // rooftops, wires) are not sky.
                        m = smoothstep(0.12, 0.55, m) * smoothstep(0.35, 0.7, rel);
                        let cloudy = smoothstep(1.04, 1.5, rel);
                        let sun_d = ((fx - scene.sun_x) * aspect).powi(2) / 0.30 + (1.0 - ty).powi(2) / 0.06;
                        let sun = grade.sun_glow * (-sun_d).exp();
                        let shade = rel.clamp(0.3, 2.5).powf(0.85);
                        let mut paint = [0.0f32; 3];
                        for k in 0..3 {
                            let base = grad_row[k] * (1.0 + sun * 1.5) + glow_lin[k] * sun * 0.6;
                            let cl = 1.0 + cloudy * (cloud[k] * (0.6 + cloud_l.sqrt()) - 1.0) * 0.7;
                            paint[k] = base * shade * cl;
                        }
                        let a = m * grade.sky_paint;
                        for k in 0..3 {
                            c[k] += (paint[k] - c[k]) * a;
                        }
                        if grade.stars > 0.0 {
                            let st = star_at(x as u32, y as u32, star_cell) * grade.stars * m * star_fade * (1.0 - cloudy);
                            if st > 0.0 {
                                let tint = hash(x as u32 / star_cell as u32, y as u32 / star_cell as u32, 3);
                                let warm = (unit(tint) - 0.5) * 0.25;
                                c[0] += st * (1.0 + warm);
                                c[1] += st;
                                c[2] += st * (1.0 - warm);
                            }
                        }
                    }
                }
                // 7. Artificial lights: lamps and lit windows keep their own
                //    brightness (they do not dim with the daylight) and spill
                //    warm light around them.
                if lights > 0.0 {
                    let ol = luma(orig);
                    let rel = ol / scene.sample(&scene.local, fx, fy).max(1e-3);
                    let e = emissive(srgb_raw(srow[i]), srgb_raw(srow[i + 1]), srgb_raw(srow[i + 2]), rel)
                        * (1.0 - scene.sample(&scene.sky, fx, fy));
                    if e > 0.0 {
                        let a = e * lights;
                        for k in 0..3 {
                            let lit = orig[k] * 1.15 * (0.75 + 0.25 * light_col[k]);
                            c[k] += (lit - c[k]) * a;
                        }
                    }
                    let b = scene.sample(&scene.bloom, fx, fy) * lights;
                    if b > 0.001 {
                        for k in 0..3 {
                            c[k] += b * 0.55 * light_col[k] * 0.35;
                        }
                    }
                }
                // 8. Atmospheric glow (screen blend), then a hue-preserving
                //    clip so boosted highlights never shift colour.
                for k in 0..3 {
                    let v = c[k].max(0.0);
                    c[k] = v + glow[k] * (1.0 - v.min(1.0));
                }
                let m = c[0].max(c[1]).max(c[2]);
                if m > 1.0 {
                    let s = 1.0 / m;
                    for v in c.iter_mut() {
                        *v *= s;
                    }
                }
                let bx = bayer[x & 3] / 16.0 - 0.5 + 1.0 / 32.0;
                for k in 0..3 {
                    let o = p.out_lut[(c[k] * (OUT_LUT_SIZE - 1) as f32) as usize] + bx;
                    row[i + k] = o.round().clamp(0.0, 255.0) as u8;
                }
            }
        });
    out
}

#[inline]
fn srgb_raw(v: u8) -> f32 {
    v as f32 / 255.0
}

/// Plan of a full cycle: `per_stage` frames between consecutive stages.
pub fn frame_positions(per_stage: u32) -> Vec<f32> {
    let k = per_stage.max(1);
    (0..8 * k).map(|i| i as f32 / k as f32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image() -> RgbImage {
        RgbImage::from_fn(64, 36, |x, y| {
            image::Rgb([(x * 4) as u8, (y * 7) as u8, ((x + y) * 2) as u8])
        })
    }

    #[test]
    fn midday_is_identity() {
        let src = test_image();
        let out = render(&src, &grade_for(Stage::Midday, &Intensity::default()));
        let max_diff = src
            .as_raw()
            .iter()
            .zip(out.as_raw())
            .map(|(a, b)| (*a as i32 - *b as i32).abs())
            .max()
            .unwrap();
        assert!(max_diff <= 1, "midday should match the original, diff {max_diff}");
    }

    #[test]
    fn brightness_decreases_into_night() {
        let src = RgbImage::from_pixel(32, 32, image::Rgb([150, 160, 170]));
        let k = Intensity::default();
        let mean = |img: &RgbImage| img.as_raw().iter().map(|v| *v as f32).sum::<f32>() / img.as_raw().len() as f32;
        let mut last = f32::MAX;
        for s in [Stage::Midday, Stage::GoldenHour, Stage::Sunset, Stage::Dusk, Stage::Twilight, Stage::Night] {
            let m = mean(&render(&src, &grade_for(s, &k)));
            assert!(m < last, "{:?} should be darker ({m} vs {last})", s);
            last = m;
        }
    }

    #[test]
    fn night_is_blue_sunset_is_warm() {
        let src = RgbImage::from_pixel(16, 16, image::Rgb([140, 140, 140]));
        let k = Intensity::default();
        let n = render(&src, &grade_for(Stage::Night, &k));
        let px = n.get_pixel(8, 8);
        assert!(px[2] > px[0], "night should be blue: {:?}", px);
        let s = render(&src, &grade_for(Stage::Sunset, &k));
        let px = s.get_pixel(8, 8);
        assert!(px[0] > px[2], "sunset should be warm: {:?}", px);
    }

    #[test]
    fn interpolation_hits_endpoints() {
        let k = Intensity::default();
        assert_eq!(grade_at(3.0, &k).exposure, grade_for(Stage::GoldenHour, &k).exposure);
        assert_eq!(grade_at(8.0, &k).exposure, grade_for(Stage::Morning, &k).exposure);
        let mid = grade_at(6.5, &k).exposure;
        assert!(mid < grade_for(Stage::Twilight, &k).exposure && mid > grade_for(Stage::Night, &k).exposure);
    }

    #[test]
    fn preserves_resolution() {
        let src = RgbImage::new(123, 45);
        let out = render(&src, &grade_for(Stage::Dusk, &Intensity::default()));
        assert_eq!(out.dimensions(), (123, 45));
    }

    fn landscape() -> RgbImage {
        // Blue sky over a green field, with a white "snow" band resting on the
        // field and one warm lit window.
        RgbImage::from_fn(320, 180, |x, y| {
            if y < 90 {
                image::Rgb([110, 165, 235])
            } else if y < 100 && (40..120).contains(&x) {
                image::Rgb([245, 247, 250])
            } else if (200..212).contains(&x) && (120..132).contains(&y) {
                image::Rgb([255, 200, 90])
            } else {
                image::Rgb([60, 110, 50])
            }
        })
    }

    #[test]
    fn scene_finds_sky_and_not_snow() {
        let sc = Scene::analyse(&landscape());
        assert!((sc.sky_fraction - 0.5).abs() < 0.08, "sky {}", sc.sky_fraction);
        assert!((sc.horizon - 0.5).abs() < 0.08, "horizon {}", sc.horizon);
        // Snow band directly on the field must not be sky.
        assert!(sc.sample(&sc.sky, 80.0 / 320.0, 95.0 / 180.0) < 0.5);
    }

    #[test]
    fn night_paints_sky_dark_and_keeps_lights_on() {
        let img = landscape();
        let night = render(&img, &grade_for(Stage::Night, &Intensity::default()));
        let sky = night.get_pixel(160, 20);
        assert!(sky[2] > sky[0] && (sky[0] as u32 + sky[1] as u32 + sky[2] as u32) < 200, "night sky {sky:?}");
        let lamp = night.get_pixel(206, 126);
        assert!(lamp[0] > 180 && lamp[0] > lamp[2], "light should stay on: {lamp:?}");
        let field = night.get_pixel(280, 160);
        assert!(lamp[0] as i32 - field[0] as i32 > 120);
    }

    #[test]
    fn sunset_sky_is_warm_near_horizon() {
        let img = landscape();
        let g = grade_for(Stage::Sunset, &Intensity::default());
        let out = render(&img, &g);
        let p = out.get_pixel(160, 80);
        assert!(p[0] > p[2], "sunset horizon should be warm: {p:?}");
    }
}
