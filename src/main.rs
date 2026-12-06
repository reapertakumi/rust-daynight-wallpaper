// No console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod config;
mod cycle;
mod engine;
mod gui;
mod library;
mod paths;
mod platform;
mod schedule;
mod sun;
mod updater;
mod upscale;

use config::Config;

const HELP: &str = "LumaCycle - dynamic day-to-night wallpaper engine

USAGE:
  lumacycle                       Open the window (starts the background engine)
  lumacycle --background          Run only the tray / background engine
  lumacycle --gui                 Open only the window
  lumacycle --generate <image> [--out <dir>] [--frames <per-stage>]
                                  Generate a lighting sequence without the UI
  lumacycle --import <image>      Add an image to the library and generate its sequence
  lumacycle --upscale <in> <out>  AI-upscale an image 4x
  lumacycle --quit                Stop the background engine
";

/// First run of a new version: refresh the shell's icon cache so shortcuts
/// show the new icon, and remember the version.
fn after_update() {
    updater::cleanup_old();
    let mut cfg = Config::load();
    if cfg.last_version != env!("CARGO_PKG_VERSION") {
        platform::refresh_icon_cache();
        cfg.last_version = env!("CARGO_PKG_VERSION").to_string();
        let _ = cfg.save();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("--generate" | "--import" | "--upscale" | "--help" | "-h")) {
        platform::attach_console();
    }
    if matches!(args.first().map(String::as_str), None | Some("--background") | Some("--gui")) {
        after_update();
    }
    match args.first().map(String::as_str) {
        Some("--background") => platform::run_background(),
        Some("--gui") => gui::run(),
        Some("--quit") => platform::notify_background_quit(),
        Some("--generate") => {
            if let Err(e) = cli_generate(&args[1..]) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        Some("--help") | Some("-h") => println!("{HELP}"),
        Some("--import") if args.len() >= 2 => {
            let progress = library::Progress::default();
            let settings = config::Config::load().generation;
            match library::import(std::path::Path::new(&args[1]), settings, &progress) {
                Ok(set) => println!("imported '{}' ({} frames)", set.name, set.frames.len()),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            }
        }
        Some("--upscale") if args.len() >= 3 => {
            let r = library::load_rgb(std::path::Path::new(&args[1])).and_then(|img| {
                let t = std::time::Instant::now();
                let out = upscale::upscale4(&img, &std::sync::atomic::AtomicBool::new(false), |d, n| {
                    eprint!("\rupscaling {d}/{n}");
                })?;
                eprintln!("\r{}x{} -> {}x{} in {:.1}s", img.width(), img.height(), out.width(), out.height(), t.elapsed().as_secs_f32());
                out.save(&args[2]).map_err(|e| e.to_string())
            });
            if let Err(e) = r {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Some("--update-selftest") => match updater::selftest() {
            Ok(m) => println!("{m}"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        // Undocumented: export a set's day as a GIF (diagnostics/testing).
        Some("--export-gif") if args.len() >= 3 => {
            let set = library::list_sets().into_iter().find(|s| s.id == args[1] || s.name == args[1]);
            let r = set.ok_or("no such wallpaper".to_string()).and_then(|s| {
                library::export_timelapse(&s, std::path::Path::new(&args[2]), 640, &library::Progress::default())
            });
            if let Err(e) = r {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        // Undocumented: check for updates from the command line.
        Some("--check-update") => match updater::check() {
            Ok(Some(r)) => println!("update available: {} ({})", r.version, r.page),
            Ok(None) => println!("up to date ({})", env!("CARGO_PKG_VERSION")),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        // Undocumented: write the scene analysis for an image (diagnostics).
        Some("--scene-debug") if args.len() >= 3 => {
            let r = library::load_rgb(std::path::Path::new(&args[1])).and_then(|img| {
                let sc = engine::Scene::analyse(&img);
                println!("sky {:.1}%  horizon {:.2}  sun_x {:.2}", sc.sky_fraction * 100.0, sc.horizon, sc.sun_x);
                sc.debug_image().save(&args[2]).map_err(|e| e.to_string())
            });
            if let Err(e) = r {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Some(other) if other.starts_with('-') => {
            eprintln!("unknown option '{other}'\n\n{HELP}");
            std::process::exit(2);
        }
        _ => {
            let cfg = Config::load();
            if cfg.enabled && !platform::background_running() {
                platform::spawn_background();
            }
            gui::run();
        }
    }
}

/// Headless generation: writes Original + one file per lighting frame.
fn cli_generate(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let mut out = None;
    let mut per_stage = 1u32;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().map(std::path::PathBuf::from),
            "--frames" => {
                per_stage = it
                    .next()
                    .and_then(|v| v.parse().ok())
                    .ok_or("--frames needs a number")?
            }
            other => input = Some(std::path::PathBuf::from(other)),
        }
    }
    let input = input.ok_or("missing input image")?;
    let out = out.unwrap_or_else(|| {
        input.with_file_name(format!(
            "{}_lumacycle",
            input.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
        ))
    });
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
    let img = library::load_rgb(&input)?;
    let ext = input.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or("png".into());
    std::fs::copy(&input, out.join(format!("Original.{ext}"))).map_err(|e| e.to_string())?;
    let k = engine::Intensity::default();
    let scene = engine::Scene::analyse(&img);
    let positions = engine::frame_positions(per_stage.clamp(1, 12));
    for (i, pos) in positions.iter().enumerate() {
        let stage = engine::stage_at(*pos);
        let name = if per_stage <= 1 {
            format!("{}.png", stage.slug())
        } else {
            format!("{i:02}_{}.png", stage.slug())
        };
        let frame = engine::render_scene(&img, &scene, &engine::grade_at(*pos, &k));
        frame.save(out.join(&name)).map_err(|e| e.to_string())?;
        println!("wrote {}", out.join(&name).display());
    }
    Ok(())
}
