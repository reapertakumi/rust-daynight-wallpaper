# LumaCycle — Dynamic Wallpaper Engine for Windows

LumaCycle brings macOS-style dynamic wallpapers to Windows 10 and 11. Import **one photo**, and LumaCycle re-lights it into a full day — morning, midday, afternoon, golden hour, sunset, dusk, twilight and night — then changes your desktop through the day to match the clock.

It's written in Rust, ships as a single ~6 MB `.exe` with no runtime to install, and the background engine idles at a few MB of RAM.

## Download

Every push is built by GitHub Actions ([Build Windows EXE](../../actions/workflows/build.yml)):

| Where | What |
|---|---|
| [**Releases → Latest build**](../../releases/tag/latest) | Rebuilt on every push to `main`: installer, standalone `lumacycle.exe`, portable zip |
| [Releases](../../releases) | Versioned releases, published when a `v*` tag is pushed |
| Actions → a run → *Artifacts* | The exe and installer for **any** branch or pull request (needs a GitHub login) |

> The executable isn't code-signed, so Windows SmartScreen may say "Windows protected your PC" the first time. Choose **More info → Run anyway**.

## Install

- **Installer** — run `LumaCycle-Setup-x.y.z.exe`. It installs for your user only (no admin prompt), adds a Start menu entry and can start LumaCycle with Windows. Uninstall from *Settings → Apps*; you'll be asked whether to keep your generated wallpapers.
- **Standalone** — put `lumacycle.exe` anywhere and run it. Settings and wallpapers live in `%APPDATA%\LumaCycle`.

## Using it

1. **Wallpapers → Import image…** (or drag a JPG, PNG or WebP onto the window). LumaCycle generates every lighting frame once, at the source's full resolution, and caches them.
2. **Dashboard** shows what's on your desktop now. Drag across the 24-hour timeline or press **Play the day** to preview the cycle; click a stage and **Show this on my desktop** to pin one.
3. **Day & night timeline** — set sunrise, sunset, golden hour, night start/end yourself, or choose **Calculate from my location** (enter coordinates or **Detect my location** via Windows location services). Pick the update interval: 1, 5, 10, 15, 30 or 60 minutes.
4. **Lighting engine** — choose frames per stage (1–8, i.e. 8–64 images per day), image quality (JPEG 90 / JPEG 96 / lossless PNG) and intensity (night darkness, colour grading, atmosphere), with a live preview. Regenerate a set at any time.
5. **Monitors** — same cycle on every display, or a different wallpaper set per monitor.
6. **Settings** — start with Windows, keep running in the tray, start/stop the engine, open the data folder.

Closing the window leaves the tray icon running. Right-click it to pause, turn automatic changes off, return to following the clock, or quit. **Restore original wallpaper** on the Dashboard puts back what you had before LumaCycle.

### Command line

```
lumacycle                     Open the window (starts the background engine)
lumacycle --background        Run only the tray / background engine
lumacycle --generate <image> [--out <dir>] [--frames <per-stage>]
                              Generate a lighting sequence without the UI
lumacycle --quit              Stop the background engine
```

## How the lighting engine works

The engine (`src/engine.rs`) never pastes a dark overlay on the image. Each stage is a `Grade` — a set of physically motivated parameters — and every pixel is processed in linear light:

1. **White balance** from a black-body colour temperature (5600 K morning → 3500 K sunset → 11 500 K night), plus green/magenta tint.
2. **Exposure** in EV stops, with a **sky bias** (the top of the frame holds light longer than the ground at dusk) and an **ambient-darkness vignette**.
3. **Tone curve** on perceptual luminance — shadow lift, highlight recovery and contrast — applied as a ratio, so hues are preserved.
4. **Saturation**, then a **scotopic "night vision"** shift that desaturates towards blue, as human eyes do in the dark.
5. **Split toning** — separate colours for shadows and highlights (purple shadows and orange highlights at sunset, deep blue at night).
6. **Atmospheric glow** near the horizon, a hue-preserving highlight clip, **output gamma**, and ordered **dithering** so dark gradients don't band.

Intermediate frames interpolate between neighbouring grades (temperature in mired space, with smoothstep easing), so the sequence always looks like the same photograph evolving rather than eight different pictures. To try a new technique, including an AI relighting model, add a new `Grade` field or swap the body of `engine::render` — nothing else needs to change.

## Architecture

```
src/
  main.rs            entry point and CLI
  engine.rs          image-processing / lighting engine
  library.rs         wallpaper sets on disk: import, generate, regenerate, repair
  schedule.rs        time of day → cycle position (customisable timeline)
  sun.rs             sunrise / sunset from latitude & longitude (NOAA equations)
  cycle.rs           background engine: picks frames per monitor, applies only on change
  config.rs          persistent settings (%APPDATA%\LumaCycle\config.json)
  platform/windows.rs IDesktopWallpaper (per-monitor), tray icon, autostart, location, power/display events
  gui/               egui interface (dashboard, library, lighting, timeline, monitors, settings)
installer/           Inno Setup script
.github/workflows/   CI: lint, test, build, smoke-test, package, release
```

The window and the background engine are separate processes from the same exe. The engine wakes every 30 seconds, works out which cached frame each monitor should show, and calls Windows only when that frame changes. It re-applies after sleep/resume, display changes and clock changes, puts the tray icon back if Explorer restarts, and regenerates any frame files that were deleted.

## Building from source

Requires Rust 1.85+ on Windows (MSVC toolchain):

```
cargo build --release          # target\release\lumacycle.exe
cargo test --release
```

The C runtime is statically linked (`.cargo/config.toml`), so the exe runs on a clean Windows install. To build the installer, install [Inno Setup 6](https://jrsoftware.org/isinfo.php) and run:

```
iscc /DAppVersion=1.0.0 installer\lumacycle.iss      # → dist\LumaCycle-Setup-1.0.0.exe
```

The engine and UI also compile on Linux for development; there, wallpaper changes are only logged.

To publish a versioned release, bump `version` in `Cargo.toml`, then `git tag v1.0.1 && git push --tags`.

## Known limitations

- The window uses OpenGL 2+, which every normal Windows GPU driver provides. Some virtual machines without graphics drivers lack it. The background engine and `--generate` don't need it.
- Generated frames use "Fill" positioning, so each image is scaled and cropped to cover its monitor.
- Location detection needs Windows location services turned on; otherwise, enter coordinates by hand.

## License

MIT — see [LICENSE](LICENSE).
