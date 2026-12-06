//! AI super-resolution (4x) using Real-ESRGAN's compact "realesr-general-x4v3"
//! network (SRVGGNetCompact: 34 3x3 convolutions with PReLU, pixel shuffle and
//! a nearest-neighbour residual). Weights are embedded as half floats (2.4 MB);
//! inference is plain Rust: no runtime, no GPU driver dependencies.
//!
//! The image is processed in overlapping tiles so memory stays small (about
//! 60 MB) regardless of resolution, and every tile runs on all CPU cores.

use image::RgbImage;
use rayon::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

const MODEL_BYTES: &[u8] = include_bytes!("../assets/models/realesr-general-x4v3.bin");
pub const SCALE: u32 = 4;
/// Output pixels of a tile (in input resolution) and the context added around
/// it. 34 stacked 3x3 convolutions see 34 pixels in every direction.
const TILE: usize = 160;
const PAD: usize = 34;
const FEAT: usize = 64;

struct Layer {
    ic: usize,
    oc: usize,
    /// [ky][kx][ic][oc]
    w: Vec<f32>,
    b: Vec<f32>,
    /// PReLU slopes (None for the last layer).
    a: Option<Vec<f32>>,
}

fn f16(h: u16) -> f32 {
    let s = ((h >> 15) as u32) << 31;
    let e = ((h >> 10) & 0x1f) as u32;
    let m = (h & 0x3ff) as u32;
    let bits = if e == 0 {
        if m == 0 {
            s
        } else {
            // Subnormal half -> normal single.
            let mut e = 127 - 15 + 1;
            let mut m = m;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            s | ((e as u32) << 23) | ((m & 0x3ff) << 13)
        }
    } else if e == 31 {
        s | 0x7f80_0000 | (m << 13)
    } else {
        s | ((e + 127 - 15) << 23) | (m << 13)
    };
    f32::from_bits(bits)
}

fn model() -> &'static [Layer] {
    static M: OnceLock<Vec<Layer>> = OnceLock::new();
    M.get_or_init(|| {
        let d = MODEL_BYTES;
        assert_eq!(&d[..4], b"LCSR", "bad model file");
        let mut p = 8;
        let u32le = |p: usize| u32::from_le_bytes([d[p], d[p + 1], d[p + 2], d[p + 3]]) as usize;
        let read = |p: &mut usize, n: usize| -> Vec<f32> {
            let v = (0..n).map(|i| f16(u16::from_le_bytes([d[*p + 2 * i], d[*p + 2 * i + 1]]))).collect();
            *p += 2 * n;
            v
        };
        let mut layers = Vec::new();
        for i in 0..34 {
            let (ic, oc) = (u32le(p), u32le(p + 4));
            p += 8;
            let w = read(&mut p, 9 * ic * oc);
            let b = read(&mut p, oc);
            let a = if i < 33 { Some(read(&mut p, oc)) } else { None };
            layers.push(Layer { ic, oc, w, b, a });
        }
        assert_eq!(p, d.len(), "model size mismatch");
        layers
    })
}

/// One output row of a 3x3 convolution over a zero-padded, channels-last
/// buffer. `inp` has (w + 2) * IC values per row; `out` is the interior of a
/// padded output row (w * OC values).
#[inline(always)]
fn conv_row_body<const IC: usize, const OC: usize>(rows: [&[f32]; 3], out: &mut [f32], w: usize, l: &Layer) {
    let mut x = 0;
    while x < w {
        let n = (w - x).min(4);
        let mut acc = [[0f32; OC]; 4];
        for a in acc.iter_mut() {
            a.copy_from_slice(&l.b[..OC]);
        }
        for (ky, row) in rows.iter().enumerate() {
            for kx in 0..3 {
                let wk = &l.w[(ky * 3 + kx) * IC * OC..(ky * 3 + kx + 1) * IC * OC];
                for c in 0..IC {
                    let wr: &[f32; OC] = wk[c * OC..c * OC + OC].try_into().unwrap();
                    for p in 0..n {
                        let v = row[(x + p + kx) * IC + c];
                        let a = &mut acc[p];
                        for o in 0..OC {
                            a[o] += v * wr[o];
                        }
                    }
                }
            }
        }
        for p in 0..n {
            let dst = &mut out[(x + p) * OC..(x + p + 1) * OC];
            match &l.a {
                Some(slope) => {
                    for o in 0..OC {
                        let v = acc[p][o];
                        dst[o] = if v >= 0.0 { v } else { v * slope[o] };
                    }
                }
                None => dst.copy_from_slice(&acc[p]),
            }
        }
        x += n;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn conv_row_avx2<const IC: usize, const OC: usize>(rows: [&[f32]; 3], out: &mut [f32], w: usize, l: &Layer) {
    conv_row_body::<IC, OC>(rows, out, w, l)
}

fn conv_row<const IC: usize, const OC: usize>(rows: [&[f32]; 3], out: &mut [f32], w: usize, l: &Layer) {
    #[cfg(target_arch = "x86_64")]
    {
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma") {
            // SAFETY: the CPU supports the enabled features (checked above).
            unsafe { conv_row_avx2::<IC, OC>(rows, out, w, l) };
            return;
        }
    }
    conv_row_body::<IC, OC>(rows, out, w, l)
}

/// Run one convolution layer: `src` and `dst` are (h + 2) x (w + 2) padded
/// buffers with `l.ic` / `l.oc` channels; the border of `dst` stays zero.
fn conv_layer(src: &[f32], dst: &mut [f32], w: usize, h: usize, l: &Layer) {
    let (ic, oc) = (l.ic, l.oc);
    let srow = (w + 2) * ic;
    let drow = (w + 2) * oc;
    dst[..drow].fill(0.0);
    dst[(h + 1) * drow..(h + 2) * drow].fill(0.0);
    dst[drow..(h + 1) * drow].par_chunks_mut(drow).enumerate().for_each(|(y, row)| {
        row[..oc].fill(0.0);
        row[(w + 1) * oc..].fill(0.0);
        let rows = [&src[y * srow..(y + 1) * srow], &src[(y + 1) * srow..(y + 2) * srow], &src[(y + 2) * srow..(y + 3) * srow]];
        let out = &mut row[oc..(w + 1) * oc];
        match (ic, oc) {
            (3, FEAT) => conv_row::<3, FEAT>(rows, out, w, l),
            (FEAT, FEAT) => conv_row::<FEAT, FEAT>(rows, out, w, l),
            (FEAT, 48) => conv_row::<FEAT, 48>(rows, out, w, l),
            _ => unreachable!("unexpected layer shape {ic}->{oc}"),
        }
    });
}

/// Upscale one tile (w x h input pixels, sRGB 0..1 channels-last, unpadded).
/// Returns (4w x 4h x 3).
fn run_tile(input: &[f32], w: usize, h: usize, a: &mut Vec<f32>, b: &mut Vec<f32>) -> Vec<f32> {
    let layers = model();
    let need = (w + 2) * (h + 2) * FEAT;
    a.resize(need, 0.0);
    b.resize(need, 0.0);
    // Padded 3-channel input.
    a[..(w + 2) * (h + 2) * 3].fill(0.0);
    for y in 0..h {
        let d = ((y + 1) * (w + 2) + 1) * 3;
        a[d..d + w * 3].copy_from_slice(&input[y * w * 3..(y + 1) * w * 3]);
    }
    let (mut src, mut dst) = (a, b);
    for l in layers {
        conv_layer(&src[..(w + 2) * (h + 2) * l.ic], &mut dst[..(w + 2) * (h + 2) * l.oc], w, h, l);
        std::mem::swap(&mut src, &mut dst);
    }
    // `src` now holds 48 channels: pixel shuffle (r = 4) + nearest residual.
    let (ow, oh) = (w * 4, h * 4);
    let mut out = vec![0f32; ow * oh * 3];
    for y in 0..h {
        for x in 0..w {
            let f = &src[((y + 1) * (w + 2) + x + 1) * 48..][..48];
            let base = &input[(y * w + x) * 3..][..3];
            for c in 0..3 {
                for i in 0..4 {
                    for j in 0..4 {
                        out[((y * 4 + i) * ow + x * 4 + j) * 3 + c] = f[c * 16 + i * 4 + j] + base[c];
                    }
                }
            }
        }
    }
    out
}

/// Upscale `img` 4x with the AI model. `progress(done, total)` is called after
/// each tile; setting `cancel` stops early with an error.
pub fn upscale4(img: &RgbImage, cancel: &AtomicBool, mut progress: impl FnMut(u32, u32)) -> Result<RgbImage, String> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut out = RgbImage::new(img.width() * SCALE, img.height() * SCALE);
    let tx = w.div_ceil(TILE);
    let ty = h.div_ceil(TILE);
    let total = (tx * ty) as u32;
    let src = img.as_raw();
    let (mut a, mut b) = (Vec::new(), Vec::new());
    let mut done = 0;
    for j in 0..ty {
        for i in 0..tx {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            // Core tile and its context window.
            let (cx0, cy0) = (i * TILE, j * TILE);
            let (cx1, cy1) = ((cx0 + TILE).min(w), (cy0 + TILE).min(h));
            let (x0, y0) = (cx0.saturating_sub(PAD), cy0.saturating_sub(PAD));
            let (x1, y1) = ((cx1 + PAD).min(w), (cy1 + PAD).min(h));
            let (tw, th) = (x1 - x0, y1 - y0);
            let mut input = vec![0f32; tw * th * 3];
            for y in 0..th {
                let s = ((y0 + y) * w + x0) * 3;
                for (k, v) in src[s..s + tw * 3].iter().enumerate() {
                    input[y * tw * 3 + k] = *v as f32 / 255.0;
                }
            }
            let up = run_tile(&input, tw, th, &mut a, &mut b);
            // Copy the core back.
            let ow = tw * 4;
            for y in (cy0 - y0) * 4..(cy1 - y0) * 4 {
                let oy = (y0 * 4 + y) as u32;
                for x in (cx0 - x0) * 4..(cx1 - x0) * 4 {
                    let p = &up[(y * ow + x) * 3..][..3];
                    let px = image::Rgb([0, 1, 2].map(|c| (p[c].clamp(0.0, 1.0) * 255.0 + 0.5) as u8));
                    out.put_pixel((x0 * 4 + x) as u32, oy, px);
                }
            }
            done += 1;
            progress(done, total);
        }
    }
    Ok(out)
}

/// Number of tiles `upscale4` will process for an image (for progress bars).
pub fn tile_count(w: u32, h: u32) -> u32 {
    ((w as usize).div_ceil(TILE) * (h as usize).div_ceil(TILE)) as u32
}

/// Enhance `img` to cover `target` (w, h): AI-upscale 4x, then resample to the
/// size that covers the target exactly (keeping aspect ratio). Returns `None`
/// when the image is already at least as large as the target.
pub fn enhance_to(
    img: &RgbImage,
    target: (u32, u32),
    cancel: &AtomicBool,
    progress: impl FnMut(u32, u32),
) -> Result<Option<RgbImage>, String> {
    let (w, h) = img.dimensions();
    let scale = (target.0 as f64 / w as f64).max(target.1 as f64 / h as f64);
    if scale <= 1.02 {
        return Ok(None);
    }
    // One 4x pass, then resample to the exact size. (Sources needing more than
    // 4x stop at 4x: a second AI pass would invent detail.)
    let up = upscale4(img, cancel, progress)?;
    let s = scale.min(SCALE as f64);
    let (nw, nh) = ((w as f64 * s).round() as u32, (h as f64 * s).round() as u32);
    if (nw, nh) == up.dimensions() {
        return Ok(Some(up));
    }
    Ok(Some(image::imageops::resize(&up, nw, nh, image::imageops::FilterType::Lanczos3)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!(f16(0x3c00), 1.0);
        assert_eq!(f16(0xc000), -2.0);
        assert_eq!(f16(0x0000), 0.0);
        assert!((f16(0x3555) - 0.333_25).abs() < 1e-4);
        assert!((f16(0x0001) - 5.96e-8).abs() < 1e-9);
    }

    #[test]
    fn model_loads() {
        let m = model();
        assert_eq!(m.len(), 34);
        assert_eq!((m[0].ic, m[0].oc), (3, 64));
        assert_eq!((m[33].ic, m[33].oc), (64, 48));
    }

    #[test]
    fn upscales_flat_image_without_artifacts() {
        let img = RgbImage::from_pixel(40, 30, image::Rgb([120, 160, 200]));
        let out = upscale4(&img, &AtomicBool::new(false), |_, _| {}).unwrap();
        assert_eq!(out.dimensions(), (160, 120));
        let p = out.get_pixel(80, 60);
        for c in 0..3 {
            assert!((p[c] as i32 - img.get_pixel(0, 0)[c] as i32).abs() <= 6, "{p:?}");
        }
    }
}
