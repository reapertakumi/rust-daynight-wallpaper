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

/// Re-light `src` with `grade`. Output has the same resolution.
#[allow(clippy::needless_range_loop)]
pub fn render(src: &RgbImage, grade: &Grade) -> RgbImage {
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
    let col_gain: Vec<f32> = (0..w)
        .map(|x| {
            let dx = ((x as f32 + 0.5) / w as f32 - 0.5) * aspect;
            (-grade.vignette * dx * dx * norm).exp2()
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

    let src_raw = src.as_raw();
    let stride = w as usize * 3;
    out.as_mut()
        .par_chunks_mut(stride)
        .enumerate()
        .for_each(|(y, row)| {
            let srow = &src_raw[y * stride..(y + 1) * stride];
            let rg = row_gain[y];
            let gl = row_glow[y];
            let glow = [glow_lin[0] * gl, glow_lin[1] * gl, glow_lin[2] * gl];
            let bayer = &BAYER[y & 3];
            for x in 0..w as usize {
                let i = x * 3;
                let mut c = [
                    in_lut[srow[i] as usize],
                    in_lut[srow[i + 1] as usize],
                    in_lut[srow[i + 2] as usize],
                ];
                // 1. White balance + exposure (with sky bias and vignette).
                let gain = rg * col_gain[x];
                for k in 0..3 {
                    c[k] *= p.wb[k] * gain;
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
                // 6. Atmospheric glow (screen blend), then a hue-preserving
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
}
