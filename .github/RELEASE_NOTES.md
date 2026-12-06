**LumaCycle 1.2**: sharper wallpapers, a smoother app and updates built in.

### New
- **AI upscaling.** Photos smaller than your screen are enlarged with Real-ESRGAN before the frames are made, so they stay crisp on large and 4K monitors. Built in, runs on the CPU, no extra downloads.
- **In-app updates.** LumaCycle checks for new versions once a day. *Settings → Updates → Download and install* updates and restarts it, keeping your wallpapers and settings. Downloads are checked against the release's checksums.
- **A different wallpaper each day** (Settings → Wallpaper behaviour).
- **Export time-lapse.** Save a wallpaper's whole day as a looping GIF (Wallpapers → select one → Export time-lapse).
- **Battery saver.** The wallpaper stays put while Windows battery saver is on (can be switched off).

### Smoother and lighter
- Previews decode on several threads, and the Dashboard no longer decodes full-size 5K frames. Frames now come with sharp 1280 px previews.
- The Lighting engine preview analyses the photo once instead of on every slider move.
- Disk and engine-status checks are cached instead of running on every repaint.

### Fixes
- The desktop and Start menu shortcuts now pick up the new icon after updating (LumaCycle and the installer refresh Windows' icon cache).

Regenerate existing wallpapers (Wallpapers → Regenerate) to get the AI upscaling and sharper previews.

### Downloads
- **LumaCycle-Setup-1.2.0.exe**: installer (per-user, no admin rights needed)
- **lumacycle.exe**: standalone, just run it
- **LumaCycle-1.2.0-portable-x64.zip**: exe + README

The exe isn't code-signed, so Windows SmartScreen may warn you the first time. Choose **More info → Run anyway**.
