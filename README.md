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
4. **Lighting engine** — choose frames per stage (1–12, i.e. 8–96 images per day), image quality (JPEG 90 / JPEG 96 / lossless PNG) and intensity (night darkness, colour grading, atmosphere), with a live preview. Regenerate a set at any time.
5. **Monitors** — same cycle on every display, or a different wallpaper set per monitor.
6. **Settings** — start with Windows, keep running in the tray, start/stop the engine, open the data folder.

Closing the window leaves the tray icon running. Right-click it to pause, turn automatic changes off, return to following the clock, or quit. **Restore original wallpaper** on the Dashboard puts back what you had before LumaCycle.

### Command line

```
lumacycle                     Open the window (starts the background engine)
lumacycle --background        Run only the tray / background engine
lumacycle --generate <image> [--out <dir>] [--frames <per-stage>]
                              Generate a lighting sequence without the UI
lumacycle --import <image>    Add an image to the library and generate its frames
lumacycle --upscale <in> <out> AI-upscale an image 4x
lumacycle --quit              Stop the background engine
```

## AI upscaling

Photos smaller than your screen are enlarged once with **Real-ESRGAN** (the compact `realesr-general-x4v3` model) before the frames are made, so a 1080p photo stays crisp on a 4K monitor. The model is built into the exe (2.4 MB, half precision) and runs on the CPU in plain Rust, with no extra runtime or GPU drivers, using AVX2 where available. Turn it off under *Lighting engine → AI-enhance*. From the command line: `lumacycle --upscale in.jpg out.png`.

## Updates

LumaCycle checks this repository's releases once a day (*Settings → Updates*, can be switched off). **Download and install** fetches the new installer, or the new exe for portable copies, verifies its SHA-256 against the release's `SHA256SUMS.txt`, installs it quietly and restarts. Your wallpapers and settings are kept.

## How the lighting engine works

Apple's dynamic wallpapers are separate photos taken through the day: the sky changes colour, lights come on in windows, stars appear. LumaCycle recreates that from **one** image by first working out what is in it (`src/engine.rs`, `Scene::analyse`), then re-lighting each part differently:

- **Sky detection.** Blue sky and clouds hanging from the top of the frame are found column by column. A white patch counts as sky only if blue sky continues beneath it (a cloud), so snow, white roofs and walls stay part of the scene. Holes are filled and the edge is refined at full resolution, so branches and rooftops keep crisp outlines.
- **Sky repainting.** The sky gets the stage's own gradient (pale morning blue, amber golden hour, orange-pink-purple sunset bands, the blue hour, near-black night), keeping the photo's cloud shapes. Clouds catch the light of the moment: pink at sunset, moonlit grey at night.
- **Sun direction.** The brightest part of the sky tells LumaCycle which side the sun is on. At golden hour and sunset that side gets warm light and a glow on the horizon, while the other side falls into cool shade.
- **Lights that turn on.** Lamps, lit windows and signs are detected and keep their own brightness as the scene darkens, with a soft warm spill around them, the way houses light up at dusk.
- **Stars.** A fixed star field fades into clear night sky only (never over clouds or scenery), and stays identical from frame to frame.
- **Grading in linear light.** Black-body white balance, exposure with sky bias and an ambient-darkness vignette, a hue-preserving tone curve, scotopic "night vision" (the blue, desaturated look of moonlight), split toning, gamma and dithering so dark gradients don't band.

Frames between stages interpolate every parameter (temperature in mired space, with easing), so the sequence reads as one photograph moving through the day. The scene is analysed once per image; each frame is then a single pass over the pixels. To experiment, `lumacycle --scene-debug photo.jpg mask.png` writes what the engine detected (sky in red, lights in yellow).

**Limits:** a window or lamp that is dark in the daytime photo can't be detected as a light, so it stays dark. Skies at the very edge of the detector (for example a cloud resting directly on a building) may keep a strip of the original sky.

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
