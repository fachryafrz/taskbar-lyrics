use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

pub const MAX_TRACK_OFFSET_MS: i32 = 30_000;

fn default_true() -> bool {
    true
}

fn default_theme_mode() -> String {
    "auto".to_string()
}

fn default_text_align() -> String {
    "left".to_string()
}

fn normalize_app_list(items: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in items {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !out
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(trimmed))
        {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub width: i32,
    pub height: i32,
    pub taskbar_offset_x: i32,
    pub taskbar_offset_y: i32,
    pub lyric_offset_milliseconds: i32,
    pub font_size: i32,
    pub locked: bool,
    pub wrap_long_lyrics: bool,
    pub visible: bool,
    pub always_on_top: bool,
    #[serde(default)]
    pub run_on_startup: bool,
    #[serde(default = "default_true")]
    pub show_surrounding_lyrics: bool,
    #[serde(default)]
    pub preferred_media_apps: Vec<String>,
    #[serde(default)]
    pub ignored_media_apps: Vec<String>,
    #[serde(default)]
    pub track_offsets: HashMap<String, i32>,
    #[serde(default = "default_theme_mode")]
    pub theme_mode: String,
    #[serde(default = "default_true")]
    pub marquee_long_lyrics: bool,
    #[serde(default)]
    pub auto_hide_when_idle: bool,
    #[serde(default = "default_true")]
    pub hide_in_fullscreen: bool,
    #[serde(default = "default_true")]
    pub show_album_art: bool,
    #[serde(default = "default_text_align")]
    pub text_align: String,
    #[serde(default)]
    pub click_through_when_locked: bool,
    #[serde(default)]
    pub track_lyrics_ids: HashMap<String, u64>,
}

impl AppConfig {
    pub fn track_offset(&self, track_key: &str) -> i32 {
        if track_key.is_empty() {
            return 0;
        }
        self.track_offsets.get(track_key).copied().unwrap_or(0)
    }

    pub fn adjust_track_offset(&mut self, track_key: &str, delta_ms: i32) -> i32 {
        if track_key.is_empty() {
            return 0;
        }
        let next = self.track_offset(track_key).saturating_add(delta_ms);
        self.set_track_offset(track_key, next)
    }

    pub fn set_track_offset(&mut self, track_key: &str, offset_ms: i32) -> i32 {
        if track_key.is_empty() {
            return 0;
        }
        let clamped = offset_ms.clamp(-MAX_TRACK_OFFSET_MS, MAX_TRACK_OFFSET_MS);
        if clamped == 0 {
            self.track_offsets.remove(track_key);
        } else {
            self.track_offsets.insert(track_key.to_string(), clamped);
        }
        clamped
    }

    pub fn reset_track_offset(&mut self, track_key: &str) {
        if !track_key.is_empty() {
            self.track_offsets.remove(track_key);
        }
    }

    pub fn clear_all_track_offsets(&mut self) {
        self.track_offsets.clear();
    }

    pub fn track_lyrics_id(&self, track_key: &str) -> Option<u64> {
        if track_key.is_empty() {
            return None;
        }
        self.track_lyrics_ids.get(track_key).copied()
    }

    pub fn set_track_lyrics_id(&mut self, track_key: &str, lrclib_id: u64) {
        if !track_key.is_empty() {
            self.track_lyrics_ids
                .insert(track_key.to_string(), lrclib_id);
        }
    }

    pub fn clear_track_lyrics_id(&mut self, track_key: &str) {
        if !track_key.is_empty() {
            self.track_lyrics_ids.remove(track_key);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdate {
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub lyric_offset_milliseconds: Option<i32>,
    pub font_size: Option<i32>,
    pub wrap_long_lyrics: Option<bool>,
    pub always_on_top: Option<bool>,
    pub run_on_startup: Option<bool>,
    pub show_surrounding_lyrics: Option<bool>,
    pub theme_mode: Option<String>,
    pub marquee_long_lyrics: Option<bool>,
    pub auto_hide_when_idle: Option<bool>,
    pub hide_in_fullscreen: Option<bool>,
    pub show_album_art: Option<bool>,
    pub text_align: Option<String>,
    pub click_through_when_locked: Option<bool>,
    pub preferred_media_apps: Option<Vec<String>>,
    pub ignored_media_apps: Option<Vec<String>>,
}

impl SettingsUpdate {
    pub fn apply_to(&self, config: &mut AppConfig) -> Result<(), String> {
        if self.width.is_some_and(|width| width < 400) {
            return Err("Width must be at least 400 px.".into());
        }
        if self.height.is_some_and(|height| height < 42) {
            return Err("Height must be at least 42 px.".into());
        }
        if self.font_size.is_some_and(|font_size| font_size < 1) {
            return Err("Font size must be at least 1 px.".into());
        }
        if let Some(ref mode) = self.theme_mode {
            if !matches!(mode.as_str(), "auto" | "dark" | "light") {
                return Err("Theme mode must be auto, dark, or light.".into());
            }
        }
        if let Some(ref align) = self.text_align {
            if !matches!(align.as_str(), "left" | "center" | "right") {
                return Err("Text alignment must be left, center, or right.".into());
            }
        }

        if let Some(width) = self.width {
            config.width = width;
        }
        if let Some(height) = self.height {
            config.height = height;
        }
        if let Some(offset) = self.lyric_offset_milliseconds {
            config.lyric_offset_milliseconds = offset;
        }
        if let Some(font_size) = self.font_size {
            config.font_size = font_size;
        }
        if let Some(wrap) = self.wrap_long_lyrics {
            config.wrap_long_lyrics = wrap;
        }
        if let Some(always_on_top) = self.always_on_top {
            config.always_on_top = always_on_top;
        }
        if let Some(run_on_startup) = self.run_on_startup {
            config.run_on_startup = run_on_startup;
        }
        if let Some(show_surrounding_lyrics) = self.show_surrounding_lyrics {
            config.show_surrounding_lyrics = show_surrounding_lyrics;
        }
        if let Some(ref mode) = self.theme_mode {
            config.theme_mode = mode.clone();
        }
        if let Some(marquee) = self.marquee_long_lyrics {
            config.marquee_long_lyrics = marquee;
        }
        if let Some(auto_hide) = self.auto_hide_when_idle {
            config.auto_hide_when_idle = auto_hide;
        }
        if let Some(hide_fs) = self.hide_in_fullscreen {
            config.hide_in_fullscreen = hide_fs;
        }
        if let Some(show_art) = self.show_album_art {
            config.show_album_art = show_art;
        }
        if let Some(ref align) = self.text_align {
            config.text_align = align.clone();
        }
        if let Some(click_through) = self.click_through_when_locked {
            config.click_through_when_locked = click_through;
        }
        if let Some(ref preferred) = self.preferred_media_apps {
            config.preferred_media_apps = normalize_app_list(preferred);
        }
        if let Some(ref ignored) = self.ignored_media_apps {
            config.ignored_media_apps = normalize_app_list(ignored);
        }

        Ok(())
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            width: 400,
            height: 42,
            taskbar_offset_x: 0,
            taskbar_offset_y: 0,
            lyric_offset_milliseconds: 0,
            font_size: 12,
            locked: false,
            wrap_long_lyrics: true,
            visible: true,
            always_on_top: true,
            run_on_startup: false,
            show_surrounding_lyrics: true,
            preferred_media_apps: Vec::new(),
            ignored_media_apps: Vec::new(),
            track_offsets: HashMap::new(),
            theme_mode: default_theme_mode(),
            marquee_long_lyrics: true,
            auto_hide_when_idle: false,
            hide_in_fullscreen: true,
            show_album_art: true,
            text_align: default_text_align(),
            click_through_when_locked: false,
            track_lyrics_ids: HashMap::new(),
        }
    }
}

pub struct ConfigManager;

impl ConfigManager {
    pub fn config_path() -> Option<PathBuf> {
        let base = dirs::data_local_dir()?;
        let new_path = base.join("TaskbarLyrics").join("config.json");
        let old_path = base.join("Lyrix").join("config.json");

        if !new_path.exists() && old_path.exists() {
            if let Some(parent) = new_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(&old_path, &new_path);
        }

        Some(new_path)
    }

    pub fn load() -> AppConfig {
        let Some(path) = Self::config_path() else {
            return AppConfig::default();
        };

        if let Ok(content) = fs::read_to_string(path) {
            if let Ok(mut config) = serde_json::from_str::<AppConfig>(&content) {
                if config.width < 400 {
                    config.width = 400;
                }
                if config.height < 42 {
                    config.height = 42;
                }
                return config;
            }
        }

        AppConfig::default()
    }

    pub fn save(config: &AppConfig) -> bool {
        let Some(path) = Self::config_path() else {
            return false;
        };

        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        if let Ok(json) = serde_json::to_string_pretty(config) {
            return fs::write(path, json).is_ok();
        }

        false
    }

    pub fn apply_settings_update(
        current: &mut AppConfig,
        update: &SettingsUpdate,
    ) -> Result<(), String> {
        Self::apply_settings_update_with(current, update, |config| {
            if Self::save(config) {
                Ok(())
            } else {
                Err("Could not save settings to the Taskbar Lyrics config file.".into())
            }
        })
    }

    fn apply_settings_update_with<F>(
        current: &mut AppConfig,
        update: &SettingsUpdate,
        persist: F,
    ) -> Result<(), String>
    where
        F: FnOnce(&AppConfig) -> Result<(), String>,
    {
        let mut updated = current.clone();
        update.apply_to(&mut updated)?;
        persist(&updated)?;
        *current = updated;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config_position() {
        let config = AppConfig::default();
        assert_eq!(config.taskbar_offset_x, 0);
        assert_eq!(config.taskbar_offset_y, 0);
        assert_eq!(config.width, 400);
        assert_eq!(config.height, 42);
    }

    #[test]
    fn settings_update_changes_only_provided_fields() {
        let mut config = AppConfig {
            taskbar_offset_x: 17,
            taskbar_offset_y: -8,
            locked: true,
            visible: false,
            ..AppConfig::default()
        };

        SettingsUpdate {
            width: Some(640),
            always_on_top: Some(false),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .unwrap();

        assert_eq!(config.width, 640);
        assert!(!config.always_on_top);
        assert_eq!(config.taskbar_offset_x, 17);
        assert_eq!(config.taskbar_offset_y, -8);
        assert!(config.locked);
        assert!(!config.visible);
        assert_eq!(config.height, 42);
    }

    #[test]
    fn settings_update_rejects_dimensions_below_existing_minimums() {
        let mut config = AppConfig::default();

        assert!(SettingsUpdate {
            width: Some(399),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .is_err());
        assert!(SettingsUpdate {
            height: Some(41),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .is_err());
        assert_eq!(config, AppConfig::default());
    }

    #[test]
    fn settings_update_rejects_non_positive_font_size() {
        let mut config = AppConfig::default();

        assert!(SettingsUpdate {
            font_size: Some(0),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .is_err());
        assert_eq!(config, AppConfig::default());
    }

    #[test]
    fn failed_settings_persistence_does_not_change_current_config() {
        let mut config = AppConfig::default();
        let before = config.clone();
        let result = ConfigManager::apply_settings_update_with(
            &mut config,
            &SettingsUpdate {
                width: Some(640),
                ..SettingsUpdate::default()
            },
            |_| Err("write failed".into()),
        );

        assert!(result.is_err());
        assert_eq!(config, before);
    }

    #[test]
    fn config_deserialization_defaults_run_on_startup_when_omitted() {
        let legacy_json = r#"{
            "width": 500,
            "height": 50,
            "taskbarOffsetX": 10,
            "taskbarOffsetY": 5,
            "lyricOffsetMilliseconds": 200,
            "fontSize": 14,
            "locked": true,
            "wrapLongLyrics": false,
            "visible": true,
            "alwaysOnTop": false
        }"#;

        let config: AppConfig = serde_json::from_str(legacy_json).unwrap();
        assert!(!config.run_on_startup);
        assert!(config.show_surrounding_lyrics);
        assert!(config.preferred_media_apps.is_empty());
        assert!(config.ignored_media_apps.is_empty());
        assert_eq!(config.width, 500);
        assert_eq!(config.height, 50);
    }

    #[test]
    fn settings_update_can_toggle_run_on_startup() {
        let mut config = AppConfig::default();
        assert!(!config.run_on_startup);

        SettingsUpdate {
            run_on_startup: Some(true),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .unwrap();

        assert!(config.run_on_startup);
    }

    #[test]
    fn settings_update_can_toggle_show_surrounding_lyrics() {
        let mut config = AppConfig::default();
        assert!(config.show_surrounding_lyrics);

        SettingsUpdate {
            show_surrounding_lyrics: Some(false),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .unwrap();

        assert!(!config.show_surrounding_lyrics);
    }

    #[test]
    fn track_offsets_adjust_clamp_and_cleanup_zero() {
        let mut config = AppConfig::default();
        let key = "song:::artist";

        assert_eq!(config.track_offset(key), 0);
        assert_eq!(config.adjust_track_offset(key, -500), -500);
        assert_eq!(config.track_offset(key), -500);

        assert_eq!(config.adjust_track_offset(key, 500), 0);
        assert!(!config.track_offsets.contains_key(key));

        assert_eq!(
            config.adjust_track_offset(key, 100_000),
            MAX_TRACK_OFFSET_MS
        );
        assert_eq!(
            config.adjust_track_offset(key, -200_000),
            -MAX_TRACK_OFFSET_MS
        );

        config.reset_track_offset(key);
        assert_eq!(config.track_offset(key), 0);
        assert!(config.track_offsets.is_empty());

        assert_eq!(config.set_track_offset("a:::b", -350), -350);
        assert_eq!(config.set_track_offset("c:::d", 99_999), MAX_TRACK_OFFSET_MS);
        assert_eq!(config.track_offsets.len(), 2);
        assert_eq!(config.set_track_offset("a:::b", 0), 0);
        assert_eq!(config.track_offsets.len(), 1);
        config.clear_all_track_offsets();
        assert!(config.track_offsets.is_empty());
    }

    #[test]
    fn settings_update_validates_theme_align_and_cleans_media_lists() {
        let mut config = AppConfig::default();

        assert!(SettingsUpdate {
            theme_mode: Some("neon".into()),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .is_err());

        assert!(SettingsUpdate {
            text_align: Some("justify".into()),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .is_err());

        SettingsUpdate {
            theme_mode: Some("light".into()),
            text_align: Some("right".into()),
            show_album_art: Some(false),
            marquee_long_lyrics: Some(false),
            auto_hide_when_idle: Some(true),
            hide_in_fullscreen: Some(false),
            click_through_when_locked: Some(true),
            preferred_media_apps: Some(vec![" Spotify ".into(), "".into(), "spotify".into()]),
            ignored_media_apps: Some(vec!["chrome".into(), " msedge ".into()]),
            ..SettingsUpdate::default()
        }
        .apply_to(&mut config)
        .unwrap();

        assert_eq!(config.theme_mode, "light");
        assert_eq!(config.text_align, "right");
        assert!(!config.show_album_art);
        assert!(!config.marquee_long_lyrics);
        assert!(config.auto_hide_when_idle);
        assert!(!config.hide_in_fullscreen);
        assert!(config.click_through_when_locked);
        assert_eq!(config.preferred_media_apps, vec!["Spotify".to_string()]);
        assert_eq!(
            config.ignored_media_apps,
            vec!["chrome".to_string(), "msedge".to_string()]
        );

        config.set_track_lyrics_id("song:::artist", 42);
        assert_eq!(config.track_lyrics_id("song:::artist"), Some(42));
        config.clear_track_lyrics_id("song:::artist");
        assert_eq!(config.track_lyrics_id("song:::artist"), None);
    }
}
