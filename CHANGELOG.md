# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.0] - 2026-12-11

### Added
- **Per-Song Lyric Sync**: Quickly delay or advance lyrics for an individual song from the right-click or tray **Lyric Sync** menu, by holding **`Alt` + Scroll** over the overlay, or by managing saved entries under **Custom Song Offsets** in Settings.
- **Switch Lyrics Version**: Pick and remember an alternative synchronized lyrics match from LRCLIB whenever a song's default timing does not match the audio.
- **Automatic Taskbar Theme Adaptation**: Automatically switches text contrast to match Windows Light or Dark taskbars, with a manual override in Settings.
- **Marquee Scrolling for Long Lines**: Smoothly scrolls active lyric lines that are wider than the overlay.
- **Auto-Hide When Idle or Fullscreen**: Automatically hides the overlay during fullscreen videos and games, with an optional setting to hide when no music is playing.
- **Display & Media Source Controls**: Toggle album artwork visibility, set text alignment (`Left`, `Center`, or `Right`), enable click-through when locked, and configure preferred or ignored media apps in Settings.

### Fixed
- **Clipped Letter Descenders**: Fixed an issue where lowercase letters extending below the baseline (such as `g`, `y`, `p`, `q`, and `j`) were cut off on the taskbar overlay.
- **Built-In LRC Timing Offsets**: Lyrics files that include an `[offset:...]` header now stay synchronized automatically.

## [0.2.1] - 2026-12-10

### Fixed
- **Settings Window Controls**: Fixed an issue where fields in the Settings window remained disabled and could not be edited.

## [0.2.0] - 2026-12-09

### Added
- **Next Lyric Preview**: Now displays the upcoming lyric line below the active line, with a quick toggle in Settings, the right-click menu, and the system tray.
- **Smooth Rising Lyric Transitions**: Lyrics glide upward as each new line becomes active for easier reading.
- **Smarter Media Player Selection**: Automatically prioritizes actively playing apps and supports preferred or ignored media sources.
- **Automatic Taskbar Recovery**: Re-docks the overlay automatically after Windows Explorer restarts, display changes, or waking from sleep.
- **Single-Instance Protection**: Prevents duplicate overlays or tray icons when launching the app more than once.

### Improved
- **Reliable Offline Lyrics Cache**: Previously loaded songs now persist to local cache and load faster without redundant requests.
- **Lower Background Resource Usage**: Eliminated duplicate media checks and unnecessary album artwork re-encoding when the track hasn't changed.
- **Sharper High-DPI Alignment**: Improved taskbar positioning and sizing on 125%–200% Windows display scaling.
- **Default Sync Offset**: Set the default lyric sync offset to `0 ms` and fixed seeking back to the start of a song (`00:00`).

## [0.1.1] - 2026-11-07

### Added
- **Update Notifications**: The app now lets you know right from the taskbar right-click menu and tray whenever a new version is available.
- **Update Details Dialog**: Easily view what's new in the latest version and download it directly with a single click.
- **Check for Updates Button**: You can now check for updates anytime in the Settings window.

### Improved
- **App Icon on Setup Installer**: The Windows setup installer wizard now displays the official Taskbar Lyrics icon instead of the generic installer icon.
- **Fast & Efficient Update Checks**: Update checks now save bandwidth and load previous update details instantly.

## [0.1.0] - 2026-11-07

### Added
- Detects playback and album artwork from Spotify, Apple Music, YouTube, and web browsers.
- Displays live synchronized lyrics line by line with timing offset adjustments.
- Docks directly on your taskbar without stealing window or keyboard focus.
- Dedicated Settings window to customize size, font size, sync offset, and lyric wrapping.
- Draggable overlay bar that automatically remembers your custom taskbar position.
- Right-click tray and overlay menus for fast access to controls, settings, and release notes.
- Offline lyric cache so previously played songs show lyrics without delay.
