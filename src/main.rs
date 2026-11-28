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

use config::Config;

const HELP: &str = "LumaCycle - dynamic day-to-night wallpaper engine

USAGE:
  lumacycle                       Open the window (starts the background engine)
  lumacycle --background          Run only the tray / background engine
  lumacycle --gui                 Open only the window
  lumacycle --generate <image> [--out <dir>] [--frames <per-stage>]
                                  Generate a lighting sequence without the UI
  lumacycle --quit                Stop the background engine
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if matches!(args.first().map(String::as_str), Some("--generate" | "--help" | "-h")) {
        platform::attach_console();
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
    let positions = engine::frame_positions(per_stage.clamp(1, 12));
    for (i, pos) in positions.iter().enumerate() {
        let stage = engine::stage_at(*pos);
        let name = if per_stage <= 1 {
            format!("{}.png", stage.slug())
        } else {
            format!("{i:02}_{}.png", stage.slug())
        };
        let frame = engine::render(&img, &engine::grade_at(*pos, &k));
        frame.save(out.join(&name)).map_err(|e| e.to_string())?;
        println!("wrote {}", out.join(&name).display());
    }
    Ok(())
}
