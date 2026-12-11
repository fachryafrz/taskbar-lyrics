#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
mod lyrics;
mod media;
mod ui;

use crate::core::{
    fetch_latest_release, load_cached_update, AppConfig, ConfigManager, SettingsUpdate, UpdateInfo,
};
use crate::lyrics::{
    normalize_track_identifier, LyricsCandidate, LyricsProvider, LyricsRequestManager, LyricsResult,
};
use crate::media::{MediaSessionWorker, MediaUpdatePayload};
use crate::ui::TaskbarManager;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItemBuilder, ContextMenu, MenuBuilder, MenuItemBuilder, SubmenuBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{
    Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder,
};
use tauri_plugin_autostart::ManagerExt;

#[cfg(target_os = "windows")]
static OVERLAY_HWND: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static WINEVENT_HOOK: AtomicIsize = AtomicIsize::new(0);
#[cfg(target_os = "windows")]
static ALWAYS_ON_TOP: AtomicBool = AtomicBool::new(true);
#[cfg(target_os = "windows")]
static TOPMOST_CHECK_PENDING: AtomicBool = AtomicBool::new(false);
static HAS_ACTIVE_MEDIA: AtomicBool = AtomicBool::new(false);
static IS_FULLSCREEN: AtomicBool = AtomicBool::new(false);
static OVERLAY_SHOWN: AtomicBool = AtomicBool::new(false);
static APP_EXITING: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "windows")]
struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    let handle = unsafe { CreateMutexW(None, false, w!("Local\\TaskbarLyricsSingleInstance")) }.ok()?;
    let guard = SingleInstanceGuard(handle);
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        return None;
    }
    Some(guard)
}

struct TrayMenuChecks {
    wrap: tauri::menu::CheckMenuItem<tauri::Wry>,
    surrounding_lyrics: tauri::menu::CheckMenuItem<tauri::Wry>,
    always_on_top: tauri::menu::CheckMenuItem<tauri::Wry>,
    run_on_startup: tauri::menu::CheckMenuItem<tauri::Wry>,
}

#[cfg(target_os = "windows")]
unsafe extern "system" fn winevent_proc(
    _hook: windows::Win32::UI::Accessibility::HWINEVENTHOOK,
    _event: u32,
    hwnd: windows::Win32::Foundation::HWND,
    _id_object: i32,
    _id_child: i32,
    _event_thread: u32,
    _event_time: u32,
) {
    let overlay_raw = OVERLAY_HWND.load(Ordering::Relaxed);
    if overlay_raw != 0 && ALWAYS_ON_TOP.load(Ordering::Relaxed) {
        let overlay = windows::Win32::Foundation::HWND(overlay_raw as *mut _);
        if hwnd != overlay {
            TaskbarManager::ensure_topmost(overlay, true);
        }
    }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AppInfo {
    name: &'static str,
    version: &'static str,
    description: &'static str,
    repository: &'static str,
}

#[tauri::command]
fn get_app_info() -> AppInfo {
    AppInfo {
        name: "Taskbar Lyrics",
        version: env!("CARGO_PKG_VERSION"),
        description: "Live lyrics on your taskbar",
        repository: "https://github.com/fachryafrz/taskbar-lyrics",
    }
}

#[tauri::command]
fn open_in_browser(url: String) -> Result<(), String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("Invalid URL protocol".into());
    }

    #[cfg(target_os = "windows")]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let res = unsafe {
            ShellExecuteW(
                None,
                &HSTRING::from("open"),
                &HSTRING::from(url),
                None,
                None,
                SW_SHOWNORMAL,
            )
        };

        if (res.0 as isize) <= 32 {
            return Err("Failed to launch default browser.".into());
        }
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
        Ok(())
    }
}

#[tauri::command]
fn get_config(
    app: tauri::AppHandle,
    config: tauri::State<Arc<Mutex<AppConfig>>>,
) -> AppConfig {
    let mut cfg = config.lock().unwrap().clone();
    if let Ok(enabled) = app.autolaunch().is_enabled() {
        cfg.run_on_startup = enabled;
    }
    cfg
}

fn open_settings_window(app: &tauri::AppHandle, section: Option<&str>) {
    let app = app.clone();
    let target_section = section.map(|s| s.to_string());
    std::thread::spawn(move || {
        let creation_lock = app.state::<Arc<Mutex<()>>>();
        let Ok(_guard) = creation_lock.lock() else {
            return;
        };

        let window = match app.get_webview_window("settings") {
            Some(window) => window,
            None => match WebviewWindowBuilder::new(
                &app,
                "settings",
                WebviewUrl::App("settings.html".into()),
            )
            .title("Taskbar Lyrics Settings")
            .inner_size(520.0, 520.0)
            .decorations(true)
            .transparent(false)
            .always_on_top(false)
            .skip_taskbar(false)
            .resizable(true)
            .shadow(true)
            .additional_browser_args(
                "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disk-cache-size=33554432 --media-cache-size=16777216",
            )
            .visible(false)
            .build()
            {
                Ok(window) => window,
                Err(error) => {
                    eprintln!("Failed to create Settings window: {error}");
                    return;
                }
            },
        };

        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit("settings-opened", ());
        if let Some(sec) = target_section {
            let _ = window.emit("navigate-section", sec);
        }
    });
}

#[tauri::command]
fn get_current_media(
    media_worker: tauri::State<'_, Arc<MediaSessionWorker>>,
) -> MediaUpdatePayload {
    media_worker.current_snapshot()
}

#[tauri::command]
fn get_taskbar_theme(config: tauri::State<Arc<Mutex<AppConfig>>>) -> &'static str {
    let mode = config
        .lock()
        .map(|cfg| cfg.theme_mode.clone())
        .unwrap_or_else(|_| "auto".to_string());
    resolve_theme(&mode)
}

fn resolve_theme(theme_mode: &str) -> &'static str {
    match theme_mode {
        "light" => "light",
        "dark" => "dark",
        _ => {
            #[cfg(target_os = "windows")]
            {
                if TaskbarManager::is_light_taskbar() {
                    "light"
                } else {
                    "dark"
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                "dark"
            }
        }
    }
}

fn sync_overlay_visibility(app: &tauri::AppHandle, cfg: &AppConfig) {
    let has_media = HAS_ACTIVE_MEDIA.load(Ordering::Relaxed);
    let is_fullscreen = IS_FULLSCREEN.load(Ordering::Relaxed);
    let should_show = cfg.visible
        && !(cfg.auto_hide_when_idle && !has_media)
        && !(cfg.hide_in_fullscreen && is_fullscreen);

    let was_shown = OVERLAY_SHOWN.swap(should_show, Ordering::AcqRel);
    if should_show == was_shown {
        return;
    }

    if let Some(window) = app.get_webview_window("main") {
        if should_show {
            let _ = window.show();
            apply_win32_window_styles(&window, cfg.locked && cfg.click_through_when_locked);
            #[cfg(target_os = "windows")]
            if let Ok(hwnd) = window.hwnd() {
                let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
                TaskbarManager::ensure_topmost(hwnd, cfg.always_on_top);
            }
        } else {
            let _ = window.hide();
        }
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct LyricsVersionsResponse {
    track_key: String,
    track_label: String,
    selected_id: Option<u64>,
    candidates: Vec<LyricsCandidate>,
}

#[tauri::command]
async fn search_lyrics_versions(
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    media_worker: tauri::State<'_, Arc<MediaSessionWorker>>,
    provider: tauri::State<'_, Arc<LyricsProvider>>,
) -> Result<LyricsVersionsResponse, String> {
    let snap = media_worker.current_snapshot();
    if !snap.has_media || snap.title.trim().is_empty() {
        return Err("Play a song first to switch lyrics versions.".into());
    }

    let normalized = normalize_track_identifier(&snap.title, &snap.artist);
    let selected_id = config_state
        .lock()
        .ok()
        .and_then(|cfg| cfg.track_lyrics_id(&normalized.key));
    let track_label = if normalized.clean_artist.is_empty() {
        normalized.clean_title.clone()
    } else {
        format!("{} - {}", normalized.clean_title, normalized.clean_artist)
    };

    let candidates = provider
        .search_candidates(&snap.title, &snap.artist, snap.duration_ms)
        .await?;

    Ok(LyricsVersionsResponse {
        track_key: normalized.key,
        track_label,
        selected_id,
        candidates,
    })
}

#[tauri::command]
async fn select_lyrics_version(
    track_key: String,
    lrclib_id: Option<u64>,
    app: tauri::AppHandle,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    media_worker: tauri::State<'_, Arc<MediaSessionWorker>>,
    provider: tauri::State<'_, Arc<LyricsProvider>>,
) -> Result<LyricsResult, String> {
    if track_key.trim().is_empty() {
        return Err("Track key is required.".into());
    }

    let result = if let Some(id) = lrclib_id {
        provider.fetch_by_id(&track_key, id).await?
    } else {
        let snap = media_worker.current_snapshot();
        if !snap.has_media || snap.title.trim().is_empty() {
            return Err("No active track to reload.".into());
        }
        provider
            .fetch(
                &snap.title,
                &snap.artist,
                &snap.album,
                snap.duration_ms,
                snap.isrc.as_deref(),
            )
            .await
    };

    let updated = {
        let mut cfg = config_state
            .lock()
            .map_err(|_| "Configuration is unavailable.".to_string())?;
        if let Some(id) = lrclib_id {
            cfg.set_track_lyrics_id(&track_key, id);
        } else {
            cfg.clear_track_lyrics_id(&track_key);
        }
        ConfigManager::save(&cfg);
        cfg.clone()
    };

    let _ = app.emit("config-updated", updated);
    let _ = app.emit("lyrics-version-changed", result.clone());
    Ok(result)
}

#[tauri::command]
async fn fetch_lyrics(
    title: String,
    artist: String,
    album: String,
    duration_ms: u64,
    isrc: Option<String>,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    provider: tauri::State<'_, Arc<LyricsProvider>>,
    request_manager: tauri::State<'_, Arc<LyricsRequestManager>>,
) -> Result<Option<LyricsResult>, String> {
    let normalized = normalize_track_identifier(&title, &artist);
    let preferred_id = config_state
        .lock()
        .ok()
        .and_then(|cfg| cfg.track_lyrics_id(&normalized.key));
    Ok(request_manager
        .fetch_latest(
            Arc::clone(&provider),
            title,
            artist,
            album,
            duration_ms,
            isrc,
            preferred_id,
        )
        .await)
}

#[tauri::command]
fn move_window_by(delta_x: i32, delta_y: i32, app: tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if let Ok(pos) = window.outer_position() {
            let new_x = pos.x + delta_x;
            let new_y = pos.y + delta_y;
            let _ = window.set_position(PhysicalPosition::new(new_x, new_y));
        }
    }
}

#[tauri::command]
fn save_window_position(
    app: tauri::AppHandle,
    config_state: tauri::State<Arc<Mutex<AppConfig>>>,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        if let Ok(pos) = window.outer_position() {
            let mut cfg = config_state.lock().unwrap();
            let bounds = TaskbarManager::widget_bounds(cfg.width, cfg.height);
            cfg.taskbar_offset_x = pos.x - bounds.x;
            cfg.taskbar_offset_y = pos.y - bounds.y;
            ConfigManager::save(&cfg);
        }
    }
    Ok(())
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct TrackOffsetPayload {
    track_key: String,
    offset_ms: i32,
}

fn active_track_key(media_worker: &MediaSessionWorker) -> Option<String> {
    let snap = media_worker.current_snapshot();
    if !snap.has_media || snap.title.trim().is_empty() {
        return None;
    }
    Some(normalize_track_identifier(&snap.title, &snap.artist).key)
}

fn build_lyric_sync_submenu(
    app: &tauri::AppHandle,
    config: &AppConfig,
    track_key: Option<&str>,
) -> tauri::Result<tauri::menu::Submenu<tauri::Wry>> {
    let has_track = track_key.is_some();
    let current_offset = track_key.map(|k| config.track_offset(k)).unwrap_or(0);
    let label = if has_track && current_offset != 0 {
        format!("Lyric Sync ({:+} ms)", current_offset)
    } else {
        "Lyric Sync".to_string()
    };

    let delay_500 = MenuItemBuilder::with_id("sync_minus_500", "Delay Lyrics (-500 ms)")
        .enabled(has_track)
        .build(app)?;
    let delay_200 = MenuItemBuilder::with_id("sync_minus_200", "Delay Lyrics (-200 ms)")
        .enabled(has_track)
        .build(app)?;
    let advance_200 = MenuItemBuilder::with_id("sync_plus_200", "Advance Lyrics (+200 ms)")
        .enabled(has_track)
        .build(app)?;
    let advance_500 = MenuItemBuilder::with_id("sync_plus_500", "Advance Lyrics (+500 ms)")
        .enabled(has_track)
        .build(app)?;
    let reset_sync = MenuItemBuilder::with_id("sync_reset", "Reset Track Sync (0 ms)")
        .enabled(has_track && current_offset != 0)
        .build(app)?;

    SubmenuBuilder::with_id(app, "lyric_sync_menu", label)
        .item(&delay_500)
        .item(&delay_200)
        .item(&advance_200)
        .item(&advance_500)
        .separator()
        .item(&reset_sync)
        .build()
}

fn apply_track_offset_change(
    app: &tauri::AppHandle,
    config_state: &Arc<Mutex<AppConfig>>,
    media_worker: &MediaSessionWorker,
    update_state: &Arc<Mutex<Option<UpdateInfo>>>,
    tray_menu_checks: &Arc<Mutex<Option<TrayMenuChecks>>>,
    delta_ms: Option<i32>,
) -> Result<TrackOffsetPayload, String> {
    let Some(track_key) = active_track_key(media_worker) else {
        return Err("No active track to sync.".into());
    };

    let (updated, offset_ms) = {
        let mut cfg = config_state
            .lock()
            .map_err(|_| "Configuration is unavailable.".to_string())?;
        let next_offset = match delta_ms {
            Some(delta) => cfg.adjust_track_offset(&track_key, delta),
            None => {
                cfg.reset_track_offset(&track_key);
                0
            }
        };
        ConfigManager::save(&cfg);
        (cfg.clone(), next_offset)
    };

    let payload = TrackOffsetPayload {
        track_key,
        offset_ms,
    };

    update_tray_menu(app, config_state, update_state, tray_menu_checks);
    let _ = app.emit("config-updated", updated);
    let _ = app.emit("track-offset-changed", payload.clone());

    Ok(payload)
}

#[tauri::command]
fn adjust_track_offset(
    delta_ms: i32,
    app: tauri::AppHandle,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    media_worker: tauri::State<'_, Arc<MediaSessionWorker>>,
    update_state: tauri::State<'_, Arc<Mutex<Option<UpdateInfo>>>>,
    tray_menu_checks: tauri::State<'_, Arc<Mutex<Option<TrayMenuChecks>>>>,
) -> Result<TrackOffsetPayload, String> {
    apply_track_offset_change(
        &app,
        &config_state,
        &media_worker,
        &update_state,
        &tray_menu_checks,
        Some(delta_ms),
    )
}

#[tauri::command]
fn reset_track_offset(
    app: tauri::AppHandle,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    media_worker: tauri::State<'_, Arc<MediaSessionWorker>>,
    update_state: tauri::State<'_, Arc<Mutex<Option<UpdateInfo>>>>,
    tray_menu_checks: tauri::State<'_, Arc<Mutex<Option<TrayMenuChecks>>>>,
) -> Result<TrackOffsetPayload, String> {
    apply_track_offset_change(
        &app,
        &config_state,
        &media_worker,
        &update_state,
        &tray_menu_checks,
        None,
    )
}

#[tauri::command]
fn set_track_offset(
    track_key: String,
    offset_ms: i32,
    app: tauri::AppHandle,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    update_state: tauri::State<'_, Arc<Mutex<Option<UpdateInfo>>>>,
    tray_menu_checks: tauri::State<'_, Arc<Mutex<Option<TrayMenuChecks>>>>,
) -> Result<AppConfig, String> {
    if track_key.trim().is_empty() {
        return Err("Track key is required.".into());
    }

    let (updated, saved_offset) = {
        let mut cfg = config_state
            .lock()
            .map_err(|_| "Configuration is unavailable.".to_string())?;
        let saved = cfg.set_track_offset(&track_key, offset_ms);
        ConfigManager::save(&cfg);
        (cfg.clone(), saved)
    };

    update_tray_menu(&app, &config_state, &update_state, &tray_menu_checks);
    let _ = app.emit("config-updated", updated.clone());
    let _ = app.emit(
        "track-offset-changed",
        TrackOffsetPayload {
            track_key,
            offset_ms: saved_offset,
        },
    );
    Ok(updated)
}

#[tauri::command]
fn clear_all_track_offsets(
    app: tauri::AppHandle,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    update_state: tauri::State<'_, Arc<Mutex<Option<UpdateInfo>>>>,
    tray_menu_checks: tauri::State<'_, Arc<Mutex<Option<TrayMenuChecks>>>>,
) -> Result<AppConfig, String> {
    let updated = {
        let mut cfg = config_state
            .lock()
            .map_err(|_| "Configuration is unavailable.".to_string())?;
        cfg.clear_all_track_offsets();
        ConfigManager::save(&cfg);
        cfg.clone()
    };

    update_tray_menu(&app, &config_state, &update_state, &tray_menu_checks);
    let _ = app.emit("config-updated", updated.clone());
    Ok(updated)
}

#[tauri::command]
fn show_context_menu(
    app: tauri::AppHandle,
    config_state: tauri::State<Arc<Mutex<AppConfig>>>,
    media_worker: tauri::State<Arc<MediaSessionWorker>>,
    update_state: tauri::State<Arc<Mutex<Option<UpdateInfo>>>>,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("main") {
        let cfg = config_state.lock().unwrap();
        let current_key = active_track_key(&media_worker);
        let mut menu_builder = MenuBuilder::new(&app);

        let update_item_opt = if let Some(info) = update_state.lock().unwrap().as_ref() {
            if info.update_available {
                let label = format!("Update Available (v{})", info.latest_version);
                Some(
                    MenuItemBuilder::with_id("update_available", label)
                        .build(&app)
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            }
        } else {
            None
        };

        if let Some(ref update_item) = update_item_opt {
            menu_builder = menu_builder.item(update_item).separator();
        }

        let lock_item = CheckMenuItemBuilder::with_id("lock", "Lock Position")
            .checked(cfg.locked)
            .build(&app)
            .map_err(|e| e.to_string())?;
        let wrap_item = CheckMenuItemBuilder::with_id("wrap", "Wrap Long Lyrics")
            .checked(cfg.wrap_long_lyrics)
            .build(&app)
            .map_err(|e| e.to_string())?;
        let surrounding_item =
            CheckMenuItemBuilder::with_id("surrounding_lyrics", "Show Next Lyric")
                .checked(cfg.show_surrounding_lyrics)
                .build(&app)
                .map_err(|e| e.to_string())?;
        let aot_item = CheckMenuItemBuilder::with_id("always_on_top", "Always on top")
            .checked(cfg.always_on_top)
            .build(&app)
            .map_err(|e| e.to_string())?;
        let autostart_item = CheckMenuItemBuilder::with_id("run_on_startup", "Run on Startup")
            .checked(cfg.run_on_startup)
            .build(&app)
            .map_err(|e| e.to_string())?;
        let sync_submenu = build_lyric_sync_submenu(&app, &cfg, current_key.as_deref())
            .map_err(|e| e.to_string())?;
        let switch_version_item =
            MenuItemBuilder::with_id("switch_lyrics_version", "Switch Lyrics Version...")
                .enabled(current_key.is_some())
                .build(&app)
                .map_err(|e| e.to_string())?;
        let settings_item = MenuItemBuilder::with_id("settings", "Settings")
            .build(&app)
            .map_err(|e| e.to_string())?;
        let changelog_item = MenuItemBuilder::with_id("changelog", "Changelog")
            .build(&app)
            .map_err(|e| e.to_string())?;
        let about_item = MenuItemBuilder::with_id("about", "About")
            .build(&app)
            .map_err(|e| e.to_string())?;
        let exit_item = MenuItemBuilder::with_id("exit", "Exit")
            .build(&app)
            .map_err(|e| e.to_string())?;

        let context_menu = menu_builder
            .item(&lock_item)
            .item(&wrap_item)
            .item(&surrounding_item)
            .item(&aot_item)
            .item(&autostart_item)
            .separator()
            .item(&sync_submenu)
            .item(&switch_version_item)
            .separator()
            .item(&settings_item)
            .item(&changelog_item)
            .item(&about_item)
            .separator()
            .item(&exit_item)
            .build()
            .map_err(|e| e.to_string())?;

        context_menu.popup(window.as_ref().window().clone()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn get_update_info(
    update_state: tauri::State<Arc<Mutex<Option<UpdateInfo>>>>,
) -> Option<UpdateInfo> {
    update_state.lock().unwrap().clone()
}

#[tauri::command]
async fn check_for_updates(
    app: tauri::AppHandle,
    update_state: tauri::State<'_, Arc<Mutex<Option<UpdateInfo>>>>,
    config_state: tauri::State<'_, Arc<Mutex<AppConfig>>>,
    tray_menu_checks: tauri::State<'_, Arc<Mutex<Option<TrayMenuChecks>>>>,
) -> Result<UpdateInfo, String> {
    let repo = "fachryafrz/taskbar-lyrics";
    let current_version = env!("CARGO_PKG_VERSION");
    let cached = update_state.lock().unwrap().clone();
    let info = fetch_latest_release(repo, current_version, cached.as_ref()).await?;
    *update_state.lock().unwrap() = Some(info.clone());

    update_tray_menu(
        &app,
        &config_state,
        &update_state,
        &tray_menu_checks,
    );

    let _ = app.emit("update-status", &info);
    Ok(info)
}

fn perform_cache_clear() {
    if let Some(base) = dirs::data_local_dir() {
        // 1. Clear lyrics cache (new and legacy)
        for app_dir_name in &["TaskbarLyrics", "Lyrix"] {
            let cache_dir = base.join(app_dir_name).join("lyrics_cache");
            if cache_dir.exists() {
                let _ = std::fs::remove_dir_all(&cache_dir);
                let _ = std::fs::create_dir_all(&cache_dir);
            }
        }

        // 2. Clear WebView2 browser/EBWebView cache (new and legacy)
        for identifier in &["com.fachryafrz.taskbarlyrics", "com.lyrix.taskbar"] {
            let webview_cache = base.join(identifier).join("EBWebView");
            for sub in &["Default/Cache", "Default/Code Cache", "Default/GPUCache"] {
                let path = webview_cache.join(sub);
                if path.exists() {
                    let _ = std::fs::remove_dir_all(&path);
                }
            }
        }
    }
}

fn perform_reset_position(
    app: &tauri::AppHandle,
    config_state: &Arc<Mutex<AppConfig>>,
) -> Result<AppConfig, String> {
    let mut cfg = config_state
        .lock()
        .map_err(|_| "Configuration is unavailable.".to_string())?;
    cfg.taskbar_offset_x = 0;
    cfg.taskbar_offset_y = 0;
    ConfigManager::save(&cfg);
    if let Some(w) = app.get_webview_window("main") {
        let bounds = TaskbarManager::widget_bounds(cfg.width, cfg.height);
        let _ = w.set_position(PhysicalPosition::new(bounds.x, bounds.y));
        #[cfg(target_os = "windows")]
        if let Ok(hwnd) = w.hwnd() {
            let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
            TaskbarManager::ensure_topmost(hwnd, cfg.always_on_top);
        }
    }
    let updated = cfg.clone();
    drop(cfg);
    let _ = app.emit("config-updated", updated.clone());
    Ok(updated)
}

#[tauri::command]
fn reset_position(
    app: tauri::AppHandle,
    config_state: tauri::State<Arc<Mutex<AppConfig>>>,
) -> Result<AppConfig, String> {
    perform_reset_position(&app, &config_state)
}

#[tauri::command]
fn clear_cache(
    app: tauri::AppHandle,
    provider: tauri::State<'_, Arc<LyricsProvider>>,
    request_manager: tauri::State<'_, Arc<LyricsRequestManager>>,
) -> Result<(), String> {
    request_manager.cancel_all();
    provider.clear_memory_cache();
    perform_cache_clear();
    let _ = app.emit("clear-cache", ());
    Ok(())
}

fn reposition_overlay_window(app: &tauri::AppHandle, cfg: &AppConfig) {
    if let Some(window) = app.get_webview_window("main") {
        let bounds = TaskbarManager::widget_bounds(cfg.width, cfg.height);
        let x = bounds.x + cfg.taskbar_offset_x;
        let y = bounds.y + cfg.taskbar_offset_y;
        let _ = window.set_position(PhysicalPosition::new(x, y));
        let _ = window.set_size(PhysicalSize::new(
            bounds.width.max(1) as u32,
            bounds.height.max(1) as u32,
        ));
        let _ = window.set_always_on_top(cfg.always_on_top);
        apply_win32_window_styles(&window, cfg.locked && cfg.click_through_when_locked);

        #[cfg(target_os = "windows")]
        if let Ok(hwnd) = window.hwnd() {
            let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
            TaskbarManager::ensure_topmost(hwnd, cfg.always_on_top);
        }
    }
}

fn perform_graceful_exit(app: &tauri::AppHandle) {
    APP_EXITING.store(true, Ordering::SeqCst);

    if let Some(worker) = app.try_state::<Arc<MediaSessionWorker>>() {
        worker.stop();
    }

    #[cfg(target_os = "windows")]
    {
        TaskbarManager::stop_system_event_listener();
        let hook_raw = WINEVENT_HOOK.swap(0, Ordering::AcqRel);
        if hook_raw != 0 {
            let hook = windows::Win32::UI::Accessibility::HWINEVENTHOOK(hook_raw as *mut _);
            unsafe {
                let _ = windows::Win32::UI::Accessibility::UnhookWinEvent(hook);
            }
        }
    }

    app.exit(0);
}

#[tauri::command]
fn apply_settings(
    update: SettingsUpdate,
    config_state: tauri::State<Arc<Mutex<AppConfig>>>,
    tray_menu_checks: tauri::State<Arc<Mutex<Option<TrayMenuChecks>>>>,
    app: tauri::AppHandle,
) -> Result<AppConfig, String> {
    let mut current = config_state
        .lock()
        .map_err(|_| "Configuration is unavailable.".to_string())?;
    ConfigManager::apply_settings_update(&mut current, &update)?;
    let updated = current.clone();
    drop(current);

    if let Some(run_on_startup) = update.run_on_startup {
        let autolaunch = app.autolaunch();
        if run_on_startup {
            let _ = autolaunch.enable();
        } else {
            let _ = autolaunch.disable();
        }
    }

    #[cfg(target_os = "windows")]
    ALWAYS_ON_TOP.store(updated.always_on_top, Ordering::Relaxed);

    reposition_overlay_window(&app, &updated);
    sync_overlay_visibility(&app, &updated);

    sync_tray_menu_checks(&tray_menu_checks, &updated);
    let _ = app.emit("theme-changed", resolve_theme(&updated.theme_mode));
    let _ = app.emit("config-updated", updated.clone());
    Ok(updated)
}

fn apply_win32_window_styles(window: &tauri::WebviewWindow, click_through: bool) {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{ITaskbarList, TaskbarList};
        use windows::Win32::UI::WindowsAndMessaging::{
            GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, GWL_EXSTYLE,
            HWND_TOP, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            WS_EX_APPWINDOW, WS_EX_COMPOSITED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TRANSPARENT,
        };
        use windows::core::w;

        if let Ok(hwnd) = window.hwnd() {
            let hwnd = HWND(hwnd.0);
            unsafe {
                // Ensure empty window title
                let _ = SetWindowTextW(hwnd, w!(""));

                // Strip WS_EX_APPWINDOW and ensure WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_COMPOSITED
                let cur_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                let mut new_style = (cur_style & !(WS_EX_APPWINDOW.0 as isize))
                    | (WS_EX_TOOLWINDOW.0 as isize)
                    | (WS_EX_NOACTIVATE.0 as isize)
                    | (WS_EX_LAYERED.0 as isize)
                    | (WS_EX_COMPOSITED.0 as isize);

                if click_through {
                    new_style |= WS_EX_TRANSPARENT.0 as isize;
                } else {
                    new_style &= !(WS_EX_TRANSPARENT.0 as isize);
                }

                if new_style != cur_style {
                    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_style);
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOP,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                    );
                }

                // Explicitly remove from taskbar list
                if let Ok(taskbar_list) =
                    CoCreateInstance::<_, ITaskbarList>(&TaskbarList, None, CLSCTX_INPROC_SERVER)
                {
                    let _ = taskbar_list.HrInit();
                    let _ = taskbar_list.DeleteTab(hwnd);
                }
            }
        }
    }
}

fn build_tray_menu(
    app: &tauri::AppHandle,
    config: &AppConfig,
    update_info: Option<&UpdateInfo>,
    track_key: Option<&str>,
) -> tauri::Result<(tauri::menu::Menu<tauri::Wry>, TrayMenuChecks)> {
    let mut menu_builder = MenuBuilder::new(app);

    if let Some(info) = update_info {
        if info.update_available {
            let update_item = MenuItemBuilder::with_id(
                "update_available",
                format!("Update Available (v{})", info.latest_version),
            )
            .build(app)?;
            menu_builder = menu_builder.item(&update_item).separator();
        }
    }

    let lock_item = CheckMenuItemBuilder::with_id("lock", "Lock Position")
        .checked(config.locked)
        .build(app)?;
    let wrap_item = CheckMenuItemBuilder::with_id("wrap", "Wrap Long Lyrics")
        .checked(config.wrap_long_lyrics)
        .build(app)?;
    let surrounding_item =
        CheckMenuItemBuilder::with_id("surrounding_lyrics", "Show Next Lyric")
            .checked(config.show_surrounding_lyrics)
            .build(app)?;
    let aot_item = CheckMenuItemBuilder::with_id("always_on_top", "Always on top")
        .checked(config.always_on_top)
        .build(app)?;
    let autostart_item = CheckMenuItemBuilder::with_id("run_on_startup", "Run on Startup")
        .checked(config.run_on_startup)
        .build(app)?;
    let sync_submenu = build_lyric_sync_submenu(app, config, track_key)?;
    let switch_version_item =
        MenuItemBuilder::with_id("switch_lyrics_version", "Switch Lyrics Version...")
            .enabled(track_key.is_some())
            .build(app)?;
    let settings_item = MenuItemBuilder::with_id("settings", "Settings").build(app)?;
    let changelog_item = MenuItemBuilder::with_id("changelog", "Changelog").build(app)?;
    let about_item = MenuItemBuilder::with_id("about", "About").build(app)?;
    let exit_item = MenuItemBuilder::with_id("exit", "Exit").build(app)?;

    let checks = TrayMenuChecks {
        wrap: wrap_item.clone(),
        surrounding_lyrics: surrounding_item.clone(),
        always_on_top: aot_item.clone(),
        run_on_startup: autostart_item.clone(),
    };
    let menu = menu_builder
        .item(&lock_item)
        .item(&wrap_item)
        .item(&surrounding_item)
        .item(&aot_item)
        .item(&autostart_item)
        .separator()
        .item(&sync_submenu)
        .item(&switch_version_item)
        .separator()
        .item(&settings_item)
        .item(&changelog_item)
        .item(&about_item)
        .separator()
        .item(&exit_item)
        .build()?;

    Ok((menu, checks))
}

fn update_tray_menu(
    app: &tauri::AppHandle,
    config_state: &Arc<Mutex<AppConfig>>,
    update_state: &Arc<Mutex<Option<UpdateInfo>>>,
    tray_menu_checks: &Arc<Mutex<Option<TrayMenuChecks>>>,
) {
    let cfg = config_state.lock().unwrap().clone();
    let update_guard = update_state.lock().unwrap();
    let current_key = app
        .try_state::<Arc<MediaSessionWorker>>()
        .and_then(|worker| active_track_key(&worker));
    if let Ok((new_menu, new_checks)) =
        build_tray_menu(app, &cfg, update_guard.as_ref(), current_key.as_deref())
    {
        if let Ok(mut checks) = tray_menu_checks.lock() {
            *checks = Some(new_checks);
        }
        if let Some(tray) = app.tray_by_id("main-tray") {
            let _ = tray.set_menu(Some(new_menu));
        }
    }
}

fn sync_tray_menu_checks(
    tray_menu_checks: &Arc<Mutex<Option<TrayMenuChecks>>>,
    config: &AppConfig,
) {
    if let Ok(checks) = tray_menu_checks.lock() {
        if let Some(checks) = checks.as_ref() {
            let _ = checks.wrap.set_checked(config.wrap_long_lyrics);
            let _ = checks
                .surrounding_lyrics
                .set_checked(config.show_surrounding_lyrics);
            let _ = checks.always_on_top.set_checked(config.always_on_top);
            let _ = checks.run_on_startup.set_checked(config.run_on_startup);
        }
    }
}

fn handle_menu_action(
    app: &tauri::AppHandle,
    id: &str,
    config_state: &Arc<Mutex<AppConfig>>,
    tray_menu_checks: &Arc<Mutex<Option<TrayMenuChecks>>>,
) {
    if id == "update_available" {
        open_settings_window(app, Some("update"));
        return;
    }
    if id == "settings" {
        open_settings_window(app, None);
        return;
    }
    if id == "about" {
        open_settings_window(app, Some("about"));
        return;
    }
    if id == "changelog" {
        open_settings_window(app, Some("changelog"));
        return;
    }
    if id == "switch_lyrics_version" {
        open_settings_window(app, Some("lyrics-version"));
        return;
    }

    if matches!(
        id,
        "sync_minus_500" | "sync_minus_200" | "sync_plus_200" | "sync_plus_500" | "sync_reset"
    ) {
        let delta_ms = match id {
            "sync_minus_500" => Some(-500),
            "sync_minus_200" => Some(-200),
            "sync_plus_200" => Some(200),
            "sync_plus_500" => Some(500),
            _ => None,
        };
        if let (Some(media_worker), Some(update_state)) = (
            app.try_state::<Arc<MediaSessionWorker>>(),
            app.try_state::<Arc<Mutex<Option<UpdateInfo>>>>(),
        ) {
            let _ = apply_track_offset_change(
                app,
                config_state,
                &media_worker,
                &update_state,
                tray_menu_checks,
                delta_ms,
            );
        }
        return;
    }

    let mut cfg = config_state.lock().unwrap();
    let window = app.get_webview_window("main");

    match id {
        "lock" => {
            cfg.locked = !cfg.locked;
            ConfigManager::save(&cfg);
            if let Some(w) = window {
                apply_win32_window_styles(&w, cfg.locked && cfg.click_through_when_locked);
            }
            let _ = app.emit("config-updated", cfg.clone());
        }
        "wrap" => {
            cfg.wrap_long_lyrics = !cfg.wrap_long_lyrics;
            ConfigManager::save(&cfg);
            let _ = app.emit("config-updated", cfg.clone());
        }
        "surrounding_lyrics" => {
            cfg.show_surrounding_lyrics = !cfg.show_surrounding_lyrics;
            ConfigManager::save(&cfg);
            let _ = app.emit("config-updated", cfg.clone());
        }
        "always_on_top" => {
            cfg.always_on_top = !cfg.always_on_top;
            ConfigManager::save(&cfg);
            #[cfg(target_os = "windows")]
            ALWAYS_ON_TOP.store(cfg.always_on_top, Ordering::Relaxed);
            if let Some(w) = window {
                let _ = w.set_always_on_top(cfg.always_on_top);
                #[cfg(target_os = "windows")]
                if let Ok(hwnd) = w.hwnd() {
                    let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
                    TaskbarManager::ensure_topmost(hwnd, cfg.always_on_top);
                }
            }
            let _ = app.emit("config-updated", cfg.clone());
        }
        "run_on_startup" => {
            cfg.run_on_startup = !cfg.run_on_startup;
            let autolaunch = app.autolaunch();
            if cfg.run_on_startup {
                let _ = autolaunch.enable();
            } else {
                let _ = autolaunch.disable();
            }
            ConfigManager::save(&cfg);
            let _ = app.emit("config-updated", cfg.clone());
        }
        "reset" => {
            cfg.taskbar_offset_x = 0;
            cfg.taskbar_offset_y = 0;
            ConfigManager::save(&cfg);
            if let Some(w) = window {
                let bounds = TaskbarManager::widget_bounds(cfg.width, cfg.height);
                let _ = w.set_position(PhysicalPosition::new(bounds.x, bounds.y));
                #[cfg(target_os = "windows")]
                if let Ok(hwnd) = w.hwnd() {
                    let hwnd = windows::Win32::Foundation::HWND(hwnd.0);
                    TaskbarManager::ensure_topmost(hwnd, cfg.always_on_top);
                }
            }
        }
        "clear_cache" => {
            if let Some(manager) = app.try_state::<Arc<LyricsRequestManager>>() {
                manager.cancel_all();
            }
            if let Some(provider) = app.try_state::<Arc<LyricsProvider>>() {
                provider.clear_memory_cache();
            }
            perform_cache_clear();
            let _ = app.emit("clear-cache", ());
        }
        "exit" => {
            drop(cfg);
            perform_graceful_exit(app);
            return;
        }
        _ => {}
    }

    let updated = cfg.clone();
    drop(cfg);
    sync_tray_menu_checks(tray_menu_checks, &updated);
}

fn main() {
    #[cfg(target_os = "windows")]
    let _single_instance = match acquire_single_instance() {
        Some(guard) => guard,
        None => return,
    };

    let config = ConfigManager::load();
    let config_state = Arc::new(Mutex::new(config.clone()));
    let tray_menu_checks: Arc<Mutex<Option<TrayMenuChecks>>> = Arc::new(Mutex::new(None));
    let settings_window_creation = Arc::new(Mutex::new(()));
    let media_worker = Arc::new(MediaSessionWorker::new());
    let lyrics_provider = Arc::new(LyricsProvider::new());
    let lyrics_request_manager = Arc::new(LyricsRequestManager::new());
    let initial_update = load_cached_update();
    let update_state: Arc<Mutex<Option<UpdateInfo>>> = Arc::new(Mutex::new(initial_update.clone()));

    let config_for_setup = config.clone();
    let config_state_for_tray = Arc::clone(&config_state);
    let config_state_for_worker = Arc::clone(&config_state);
    let config_state_for_system = Arc::clone(&config_state);
    let tray_menu_checks_for_setup = Arc::clone(&tray_menu_checks);
    let update_state_for_setup = Arc::clone(&update_state);
    let initial_update_for_setup = initial_update;
    let worker_for_run = Arc::clone(&media_worker);

    tauri::Builder::default()
        .manage(config_state)
        .manage(Arc::clone(&tray_menu_checks))
        .manage(settings_window_creation)
        .manage(Arc::clone(&update_state))
        .manage(media_worker)
        .manage(lyrics_provider)
        .manage(lyrics_request_manager)
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![]),
        ))
        .invoke_handler(tauri::generate_handler![
            get_config,
            get_taskbar_theme,
            get_app_info,
            get_update_info,
            check_for_updates,
            open_in_browser,
            get_current_media,
            fetch_lyrics,
            search_lyrics_versions,
            select_lyrics_version,
            apply_settings,
            adjust_track_offset,
            reset_track_offset,
            set_track_offset,
            clear_all_track_offsets,
            move_window_by,
            save_window_position,
            show_context_menu,
            reset_position,
            clear_cache
        ])
        .on_window_event(|window, event| {
            if window.label() == "settings" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            let window = app.get_webview_window("main").expect("main window missing");

            // Compute DPI-aware taskbar dock position and physical size
            let bounds = TaskbarManager::widget_bounds(config_for_setup.width, config_for_setup.height);
            let x = bounds.x + config_for_setup.taskbar_offset_x;
            let y = bounds.y + config_for_setup.taskbar_offset_y;

            let _ = window.set_position(PhysicalPosition::new(x, y));
            let _ = window.set_size(PhysicalSize::new(
                bounds.width.max(1) as u32,
                bounds.height.max(1) as u32,
            ));
            let _ = window.set_always_on_top(config_for_setup.always_on_top);

            apply_win32_window_styles(
                &window,
                config_for_setup.locked && config_for_setup.click_through_when_locked,
            );

            #[cfg(target_os = "windows")]
            if let Ok(hwnd) = window.hwnd() {
                OVERLAY_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
                ALWAYS_ON_TOP.store(config_for_setup.always_on_top, Ordering::Relaxed);

                unsafe {
                    use windows::Win32::UI::Accessibility::SetWinEventHook;
                    use windows::Win32::UI::WindowsAndMessaging::EVENT_SYSTEM_FOREGROUND;
                    const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
                    const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;

                    let hook = SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        None,
                        Some(winevent_proc),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
                    );
                    if !hook.is_invalid() {
                        WINEVENT_HOOK.store(hook.0 as isize, Ordering::Release);
                    }
                }

                let z_order_app = app.handle().clone();
                let z_order_cfg = Arc::clone(&config_state_for_system);
                std::thread::spawn(move || {
                    let mut tick: u32 = 0;
                    loop {
                        std::thread::sleep(std::time::Duration::from_millis(150));
                        if APP_EXITING.load(Ordering::Acquire) {
                            break;
                        }

                        tick = tick.wrapping_add(1);
                        if tick % 3 == 0 {
                            let fs_now = TaskbarManager::is_fullscreen_active();
                            let prev_fs = IS_FULLSCREEN.swap(fs_now, Ordering::AcqRel);
                            if fs_now != prev_fs {
                                let app_handle = z_order_app.clone();
                                let cfg_arc = Arc::clone(&z_order_cfg);
                                let _ = z_order_app.run_on_main_thread(move || {
                                    if let Ok(cfg) = cfg_arc.lock() {
                                        let snapshot = cfg.clone();
                                        drop(cfg);
                                        sync_overlay_visibility(&app_handle, &snapshot);
                                    }
                                });
                            }
                        }

                        if !ALWAYS_ON_TOP.load(Ordering::Relaxed)
                            || !OVERLAY_SHOWN.load(Ordering::Relaxed)
                            || TOPMOST_CHECK_PENDING.swap(true, Ordering::AcqRel)
                        {
                            continue;
                        }
                        let posted = z_order_app.run_on_main_thread(|| {
                            let raw = OVERLAY_HWND.load(Ordering::Relaxed);
                            if raw != 0
                                && ALWAYS_ON_TOP.load(Ordering::Relaxed)
                                && OVERLAY_SHOWN.load(Ordering::Relaxed)
                            {
                                let overlay = windows::Win32::Foundation::HWND(raw as *mut _);
                                TaskbarManager::ensure_topmost(overlay, true);
                            }
                            TOPMOST_CHECK_PENDING.store(false, Ordering::Release);
                        });
                        if posted.is_err() {
                            TOPMOST_CHECK_PENDING.store(false, Ordering::Release);
                            break;
                        }
                    }
                });
            }

            // Listen for Explorer restarts, display/workarea changes, theme changes, and sleep/resume
            let system_app = app.handle().clone();
            let system_cfg_state = Arc::clone(&config_state_for_system);
            let theme_app = app.handle().clone();
            let theme_cfg_state = Arc::clone(&config_state_for_system);
            TaskbarManager::start_system_event_listener(
                move || {
                    if APP_EXITING.load(Ordering::Acquire) {
                        return;
                    }
                    let app_handle = system_app.clone();
                    let cfg_state = Arc::clone(&system_cfg_state);
                    let _ = system_app.run_on_main_thread(move || {
                        if let Ok(cfg) = cfg_state.lock() {
                            let snapshot = cfg.clone();
                            drop(cfg);
                            reposition_overlay_window(&app_handle, &snapshot);
                        }
                    });
                },
                move || {
                    if APP_EXITING.load(Ordering::Acquire) {
                        return;
                    }
                    let mode = theme_cfg_state
                        .lock()
                        .map(|cfg| cfg.theme_mode.clone())
                        .unwrap_or_else(|_| "auto".to_string());
                    let _ = theme_app.emit("theme-changed", resolve_theme(&mode));
                },
            );

            sync_overlay_visibility(app.handle(), &config_for_setup);

            // Synchronize autostart on application startup
            let autolaunch = app.autolaunch();
            if config_for_setup.run_on_startup {
                let _ = autolaunch.enable();
            }

            // Setup System Tray
            let (tray_menu, check_items) = build_tray_menu(
                app.handle(),
                &config_for_setup,
                initial_update_for_setup.as_ref(),
                None,
            )?;
            if let Ok(mut checks) = tray_menu_checks_for_setup.lock() {
                *checks = Some(check_items);
            }

            let config_state_for_menu = Arc::clone(&config_state_for_tray);
            let tray_checks_for_menu = Arc::clone(&tray_menu_checks_for_setup);
            app.on_menu_event(move |app_handle, event| {
                handle_menu_action(
                    app_handle,
                    event.id().as_ref(),
                    &config_state_for_menu,
                    &tray_checks_for_menu,
                );
            });

            let mut tray_builder = TrayIconBuilder::with_id("main-tray")
                .menu(&tray_menu)
                .tooltip("Taskbar Lyrics");

            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _tray = tray_builder.build(app)?;

            // Background update check on startup (with HTTP ETag 304 validation)
            let app_for_update = app.handle().clone();
            let update_state_for_bg = Arc::clone(&update_state_for_setup);
            let config_for_bg = Arc::clone(&config_state_for_tray);
            let tray_checks_for_bg = Arc::clone(&tray_menu_checks_for_setup);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(tokio::time::Duration::from_secs(3)).await;
                let repo = "fachryafrz/taskbar-lyrics";
                let current_version = env!("CARGO_PKG_VERSION");
                let cached = update_state_for_bg.lock().unwrap().clone();
                if let Ok(info) = fetch_latest_release(repo, current_version, cached.as_ref()).await {
                    let is_avail = info.update_available;
                    *update_state_for_bg.lock().unwrap() = Some(info.clone());
                    if is_avail {
                        update_tray_menu(
                            &app_for_update,
                            &config_for_bg,
                            &update_state_for_bg,
                            &tray_checks_for_bg,
                        );
                        let _ = app_for_update.emit("update-status", &info);
                    }
                }
            });

            // Start Media Session Worker
            let app_handle = app.handle().clone();
            let config_for_media_tray = Arc::clone(&config_state_for_tray);
            let update_for_media_tray = Arc::clone(&update_state_for_setup);
            let checks_for_media_tray = Arc::clone(&tray_menu_checks_for_setup);
            let last_tray_track_key = Arc::new(Mutex::new(None::<String>));
            worker_for_run.start(config_state_for_worker, move |payload| {
                let has_valid_media = payload.has_media && !payload.title.trim().is_empty();
                let prev_media = HAS_ACTIVE_MEDIA.swap(has_valid_media, Ordering::AcqRel);
                if has_valid_media != prev_media {
                    if let Ok(cfg) = config_for_media_tray.lock() {
                        let snapshot = cfg.clone();
                        drop(cfg);
                        sync_overlay_visibility(&app_handle, &snapshot);
                    }
                }

                let next_key = if has_valid_media {
                    Some(normalize_track_identifier(&payload.title, &payload.artist).key)
                } else {
                    None
                };

                let track_changed = if let Ok(mut guard) = last_tray_track_key.lock() {
                    if *guard != next_key {
                        *guard = next_key;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };

                if track_changed {
                    update_tray_menu(
                        &app_handle,
                        &config_for_media_tray,
                        &update_for_media_tray,
                        &checks_for_media_tray,
                    );
                }

                let _ = app_handle.emit("media-update", payload);
            });

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
