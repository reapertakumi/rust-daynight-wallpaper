//! Wallpaper sets on disk.
//!
//! A set is one imported photo plus every generated lighting frame:
//!
//! ```text
//! sets/<id>/set.json          manifest
//! sets/<id>/original.<ext>    untouched copy of the imported image
//! sets/<id>/frames/00_Morning.jpg ...  full resolution frames
//! sets/<id>/thumbs/00.jpg ...           small previews for the UI
//! ```
//!
//! Frames are generated once and cached; the scheduler only picks files.

use crate::engine::{self, Intensity};
use crate::paths;
use image::codecs::jpeg::JpegEncoder;
use image::{imageops::FilterType, ImageReader, RgbImage};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

pub const SUPPORTED_EXTENSIONS: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Quality {
    /// JPEG quality 90 - small files.
    Standard,
    /// JPEG quality 96.
    High,
    /// Lossless PNG (large files).
    Lossless,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Standard, Quality::High, Quality::Lossless];
    pub fn label(self) -> &'static str {
        match self {
            Quality::Standard => "Standard (JPEG 90)",
            Quality::High => "High (JPEG 96)",
            Quality::Lossless => "Lossless (PNG)",
        }
    }
    fn ext(self) -> &'static str {
        match self {
            Quality::Lossless => "png",
            _ => "jpg",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GenerationSettings {
    /// Frames per stage (1 = only the 8 key stages; 4 = 32 frames per day).
    pub frames_per_stage: u32,
    pub quality: Quality,
    pub intensity: Intensity,
    /// AI-upscale photos smaller than the screen before generating frames.
    pub enhance: bool,
}

impl Default for GenerationSettings {
    fn default() -> Self {
        GenerationSettings { frames_per_stage: 4, quality: Quality::High, intensity: Intensity::default(), enhance: true }
    }
}

impl GenerationSettings {
    pub fn total_frames(&self) -> u32 {
        8 * self.frames_per_stage.clamp(1, 12)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    /// Cycle position (0 = Morning ... 7 = Night).
    pub pos: f32,
    pub file: String,
    pub thumb: String,
    pub label: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WallpaperSet {
    pub id: String,
    pub name: String,
    pub original: String,
    pub width: u32,
    pub height: u32,
    pub created: String,
    pub settings: GenerationSettings,
    pub frames: Vec<Frame>,
    /// Size the frames were generated at when the AI upscaler enlarged the photo.
    #[serde(default)]
    pub enhanced: Option<(u32, u32)>,
}

impl WallpaperSet {
    pub fn dir(&self) -> PathBuf {
        paths::sets_dir().join(&self.id)
    }
    pub fn original_path(&self) -> PathBuf {
        self.dir().join(&self.original)
    }
    pub fn frame_path(&self, i: usize) -> Option<PathBuf> {
        self.frames.get(i).map(|f| self.dir().join(&f.file))
    }
    pub fn thumb_path(&self, i: usize) -> Option<PathBuf> {
        self.frames.get(i).map(|f| self.dir().join(&f.thumb))
    }
    pub fn frames_per_stage(&self) -> u32 {
        (self.frames.len() as u32 / 8).max(1)
    }
    /// Index of the frame to show at a continuous cycle position.
    pub fn frame_for_pos(&self, pos: f32) -> usize {
        let n = self.frames.len().max(1);
        let k = self.frames_per_stage() as f32;
        ((pos.rem_euclid(8.0) * k).round() as usize) % n
    }
    pub fn missing_frames(&self) -> Vec<usize> {
        (0..self.frames.len())
            .filter(|i| {
                !self.frame_path(*i).map(|p| p.is_file()).unwrap_or(false)
                    || !self.thumb_path(*i).map(|p| p.is_file()).unwrap_or(false)
            })
            .collect()
    }
    pub fn save(&self) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        paths::write_atomic(&self.dir().join("set.json"), json.as_bytes())
    }
}

pub fn load_set(id: &str) -> Option<WallpaperSet> {
    let p = paths::sets_dir().join(id).join("set.json");
    let s = fs::read_to_string(p).ok()?;
    serde_json::from_str(&s).ok()
}

/// All sets, newest first.
/// Ids of all sets (directory names, which sort in import order). Cheap: no
/// set files are read.
pub fn set_ids() -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(paths::sets_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().join("set.json").is_file())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    ids
}

pub fn list_sets() -> Vec<WallpaperSet> {
    let mut v: Vec<WallpaperSet> = fs::read_dir(paths::sets_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter_map(|e| load_set(&e.file_name().to_string_lossy()))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.created.cmp(&a.created));
    v
}

pub fn delete_set(id: &str) -> Result<(), String> {
    if id.is_empty() || id.contains(['/', '\\', '.']) {
        return Err("invalid set id".into());
    }
    fs::remove_dir_all(paths::sets_dir().join(id)).map_err(|e| e.to_string())
}

/// Progress reporting shared with the UI thread.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU32,
    pub total: AtomicU32,
    pub cancel: AtomicBool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        let t = self.total.load(Ordering::Relaxed);
        if t == 0 {
            0.0
        } else {
            self.done.load(Ordering::Relaxed) as f32 / t as f32
        }
    }
}

pub fn load_rgb(path: &Path) -> Result<RgbImage, String> {
    let img = ImageReader::open(path)
        .map_err(|e| format!("Cannot open {}: {e}", path.display()))?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut img = img;
    img.no_limits();
    let img = img.decode().map_err(|e| format!("Cannot decode {}: {e}", path.display()))?;
    Ok(img.to_rgb8())
}

fn sanitize_name(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Wallpaper".into())
}

/// Import a photo: copy it into a new set and generate every frame.
pub fn import(source: &Path, settings: GenerationSettings, progress: &Progress) -> Result<WallpaperSet, String> {
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
        return Err(format!("Unsupported file type '.{ext}'. Use JPG, PNG or WebP."));
    }
    // Decode first so a broken file never creates a set.
    let img = load_rgb(source)?;
    let now = chrono::Local::now();
    let id = format!("{}", now.format("%Y%m%d-%H%M%S-%3f"));
    let dir = paths::sets_dir().join(&id);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let original = format!("original.{ext}");
    fs::copy(source, dir.join(&original)).map_err(|e| e.to_string())?;
    let mut set = WallpaperSet {
        id,
        name: sanitize_name(source),
        original,
        width: img.width(),
        height: img.height(),
        created: now.to_rfc3339(),
        settings,
        frames: vec![],
        enhanced: None,
    };
    if let Err(e) = generate(&mut set, &img, None, progress) {
        let _ = fs::remove_dir_all(&dir);
        return Err(e);
    }
    Ok(set)
}

/// Regenerate every frame of a set with new settings.
pub fn regenerate(set: &mut WallpaperSet, settings: GenerationSettings, progress: &Progress) -> Result<(), String> {
    let img = load_rgb(&set.original_path())?;
    set.settings = settings;
    set.width = img.width();
    set.height = img.height();
    generate(set, &img, None, progress)
}

/// Re-create only frames whose files are missing (e.g. deleted by the user).
pub fn repair(set: &mut WallpaperSet, progress: &Progress) -> Result<usize, String> {
    let missing = set.missing_frames();
    if missing.is_empty() {
        return Ok(0);
    }
    let img = load_rgb(&set.original_path())?;
    generate(set, &img, Some(&missing), progress)?;
    Ok(missing.len())
}

fn generate(set: &mut WallpaperSet, img: &RgbImage, only: Option<&[usize]>, progress: &Progress) -> Result<(), String> {
    let dir = set.dir();
    let frames_dir = dir.join("frames");
    let thumbs_dir = dir.join("thumbs");
    let s = set.settings;
    let positions = engine::frame_positions(s.frames_per_stage.clamp(1, 12));

    if only.is_none() {
        // Full regeneration: clear old files so stale frames never linger.
        let _ = fs::remove_dir_all(&frames_dir);
        let _ = fs::remove_dir_all(&thumbs_dir);
        set.frames = positions
            .iter()
            .enumerate()
            .map(|(i, pos)| {
                let st = engine::stage_at(*pos);
                let exact = (pos - pos.round()).abs() < 1e-4;
                Frame {
                    pos: *pos,
                    file: format!("frames/{i:02}_{}.{}", st.slug(), s.quality.ext()),
                    thumb: format!("thumbs/{i:02}.jpg"),
                    label: if exact { st.name().to_string() } else { format!("{} (transition)", st.name()) },
                }
            })
            .collect();
    }
    fs::create_dir_all(&frames_dir).map_err(|e| e.to_string())?;
    fs::create_dir_all(&thumbs_dir).map_err(|e| e.to_string())?;

    let todo: Vec<usize> = match only {
        Some(list) => list.to_vec(),
        None => (0..set.frames.len()).collect(),
    };

    // AI enhancement: photos smaller than the largest screen are upscaled
    // once; the result is cached next to the original and reused.
    let target = if s.enhance { crate::platform::largest_display() } else { None };
    let needs_tiles = target
        .filter(|t| t.0 as f64 / img.width() as f64 > 1.02 || t.1 as f64 / img.height() as f64 > 1.02)
        .map(|_| crate::upscale::tile_count(img.width(), img.height()))
        .unwrap_or(0);
    let cache = dir.join("enhanced.jpg");
    let cached = if needs_tiles > 0 { load_rgb(&cache).ok().filter(|c| Some(cover_size(img, target.unwrap())) == Some(c.dimensions())) } else { None };
    let tiles = if needs_tiles > 0 && cached.is_none() { needs_tiles } else { 0 };
    progress.total.store(todo.len() as u32 + tiles, Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let enhanced: Option<RgbImage> = match (needs_tiles > 0, cached) {
        (false, _) => None,
        (true, Some(c)) => Some(c),
        (true, None) => {
            let up = crate::upscale::enhance_to(img, target.unwrap(), &progress.cancel, |_, _| {
                progress.done.fetch_add(1, Ordering::Relaxed);
            })?;
            if let Some(u) = &up {
                save_image(u, &cache, Quality::High)?;
            }
            up
        }
    };
    if enhanced.is_none() {
        let _ = fs::remove_file(&cache);
    }
    set.enhanced = enhanced.as_ref().map(|e| e.dimensions());
    let img: &RgbImage = enhanced.as_ref().unwrap_or(img);

    // Preview size: 1280 px wide (sharp on the dashboard without ever
    // decoding the full-size frame), keep aspect.
    let tw = 1280u32.min(img.width());
    let th = ((img.height() as f64 * tw as f64 / img.width().max(1) as f64).round() as u32).max(1);

    // Render rows in parallel inside each frame, and encode a few frames at
    // once (JPEG/PNG encoding is single threaded). Small batches keep peak
    // memory bounded even for 5K/8K sources.
    let frames = &set.frames;
    let scene = engine::Scene::analyse(img);
    for batch in todo.chunks(3) {
        if progress.cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        batch.par_iter().try_for_each(|&i| -> Result<(), String> {
            let frame = &frames[i];
            let grade = engine::grade_at(frame.pos, &s.intensity);
            let out = engine::render_scene(img, &scene, &grade);
            save_image(&out, &dir.join(&frame.file), s.quality)?;
            let thumb = image::imageops::resize(&out, tw, th, FilterType::Triangle);
            save_image(&thumb, &dir.join(&frame.thumb), Quality::Standard)?;
            progress.done.fetch_add(1, Ordering::Relaxed);
            Ok(())
        })?;
    }
    set.save()
}

/// Size that covers `target` with `img`'s aspect ratio, at most 4x larger.
fn cover_size(img: &RgbImage, target: (u32, u32)) -> (u32, u32) {
    let (w, h) = img.dimensions();
    let s = (target.0 as f64 / w as f64).max(target.1 as f64 / h as f64).min(crate::upscale::SCALE as f64);
    if s == crate::upscale::SCALE as f64 {
        (w * crate::upscale::SCALE, h * crate::upscale::SCALE)
    } else {
        ((w as f64 * s).round() as u32, (h as f64 * s).round() as u32)
    }
}

fn save_image(img: &RgbImage, path: &Path, q: Quality) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    {
        let f = fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let mut w = BufWriter::new(f);
        match q {
            Quality::Lossless => img
                .write_to(&mut w, image::ImageFormat::Png)
                .map_err(|e| e.to_string())?,
            Quality::Standard | Quality::High => {
                let quality = if q == Quality::High { 96 } else { 90 };
                JpegEncoder::new_with_quality(&mut w, quality)
                    .encode_image(img)
                    .map_err(|e| e.to_string())?
            }
        }
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Downscale an image so its width is at most `max_w`.
pub fn downscale(img: &RgbImage, max_w: u32) -> RgbImage {
    if img.width() <= max_w {
        return img.clone();
    }
    let h = ((img.height() as f64 * max_w as f64 / img.width() as f64).round() as u32).max(1);
    image::imageops::resize(img, max_w, h, FilterType::Triangle)
}

/// Export the day as an animated GIF (from the frame previews), `width` px
/// wide. Progress counts frames.
pub fn export_timelapse(set: &WallpaperSet, dest: &Path, width: u32, progress: &Progress) -> Result<(), String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Frame as GifFrame};
    let n = set.frames.len();
    if n == 0 {
        return Err("This wallpaper has no frames yet.".into());
    }
    progress.total.store(n as u32, Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    // Decode and resize in parallel, encode in order.
    let frames: Vec<Result<image::RgbaImage, String>> = (0..n)
        .into_par_iter()
        .map(|i| {
            let p = set.thumb_path(i).filter(|p| p.is_file()).or_else(|| set.frame_path(i)).ok_or("missing frame")?;
            let img = load_rgb(&p)?;
            let h = ((img.height() as f64 * width as f64 / img.width().max(1) as f64).round() as u32).max(1);
            let small = image::imageops::resize(&img, width.min(img.width()), h, FilterType::Triangle);
            Ok(image::DynamicImage::ImageRgb8(small).to_rgba8())
        })
        .collect();
    let tmp = dest.with_extension("gif.tmp");
    {
        let f = fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        let mut enc = GifEncoder::new_with_speed(BufWriter::new(f), 10);
        enc.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
        // About 6 seconds for the whole day, whatever the frame count.
        let ms = (6000 / n as u32).clamp(60, 400);
        for fr in frames {
            if progress.cancel.load(Ordering::Relaxed) {
                drop(enc);
                let _ = fs::remove_file(&tmp);
                return Err("Cancelled".into());
            }
            let fr = fr?;
            enc.encode_frame(GifFrame::from_parts(fr, 0, 0, Delay::from_numer_denom_ms(ms, 1)))
                .map_err(|e| e.to_string())?;
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
    }
    fs::rename(&tmp, dest).map_err(|e| e.to_string())
}
