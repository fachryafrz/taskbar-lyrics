# Taskbar Lyrics

Live lyrics on your taskbar for Windows, built with **Tauri v2 (Rust + Web Frontend)**. It is intentionally compact: album art, track title, artist, and the active synchronized lyric.

## Features

- **Windows Media Session (GSMTC):** Real-time playback detection (Spotify, Apple Music, YouTube/browsers) with cover art extraction and configurable **Preferred** / **Ignored** media app filters.
- **Synchronized Lyrics & Version Switching:** Automatic fetching from LRCLIB with in-memory and local disk caching (`%LOCALAPPDATA%\TaskbarLyrics\lyrics_cache\`), plus a **Switch Lyrics Version** picker to select and remember alternative LRCLIB matches per song.
- **LRC Sync Engine & Per-Song Offset:** Millisecond-accurate timestamp interpolation, automatic LRC `[offset:...]` tag support, global sync offset in Settings, and quick per-song sync adjustments via right-click → **Lyric Sync** or **`Alt + Scroll`** on the overlay.
- **Taskbar Docking & Smart Visibility:** Native AppBar positioning next to the Windows taskbar without taking focus (`WS_EX_NOACTIVATE`, `WS_EX_TOOLWINDOW`, `WS_EX_LAYERED`), automatic re-docking on DPI/display/Explorer changes, optional **click-through when locked** (`WS_EX_TRANSPARENT`), and **auto-hide** when idle or in fullscreen apps/games.
- **Adaptive & Customizable Overlay:** Automatic Windows **Light / Dark taskbar** contrast adaptation, 2-line (active + next lyric) or single-line display, smooth slide-up transitions, **marquee auto-scroll** for long lines, optional album art toggle, and configurable text alignment (`Left` / `Center` / `Right`).
- **System Tray, Context Menu & Settings:** Native menus and a dedicated Settings window with real-time adjustments, update checks, and in-app Release Notes.

## Project Structure

- `src-tauri/`: Rust backend handling WinRT GSMTC, Win32 window styles, LRC sync engine, and system tray.
- `ui/`: Lightweight frontend (HTML, CSS, JavaScript) embedded directly into the binary.

## Development & Build

### Prerequisites
- [Rust](https://www.rust-lang.org/) (Cargo & rustc)
- Windows 10/11 with WebView2 Runtime (installed by default on Windows)

### Run & Test

Run unit tests:
```powershell
cargo test --manifest-path src-tauri/Cargo.toml
```

Run in development mode:
```powershell
cargo run --manifest-path src-tauri/Cargo.toml
```

Build release binary:
```powershell
cargo build --release --manifest-path src-tauri/Cargo.toml
```
The optimized executable will be located at `src-tauri/target/release/taskbar-lyrics.exe`.

Clean build artifacts:
```powershell
cargo clean --manifest-path src-tauri/Cargo.toml
```

## License

This project is licensed under the MIT License - see the [LICENSE](LICENSE) file for details.
