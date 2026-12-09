use crate::core::AppConfig;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession,
    GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::DataReader;
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct MediaUpdatePayload {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_art_base64: Option<String>,
    pub album_art_changed: bool,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub has_media: bool,
    pub isrc: Option<String>,
}

pub fn detect_image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else {
        "image/jpeg"
    }
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Default)]
struct AlbumArtCache {
    last_track_key: String,
    last_art_hash: Option<u64>,
    last_art_data_uri: Option<String>,
}

impl AlbumArtCache {
    fn resolve<F>(
        &mut self,
        has_media: bool,
        track_key: &str,
        read_thumbnail_bytes: F,
    ) -> (Option<String>, bool)
    where
        F: FnOnce() -> Option<Vec<u8>>,
    {
        if !has_media {
            let had_art = self.last_art_data_uri.is_some();
            self.last_track_key.clear();
            self.last_art_hash = None;
            self.last_art_data_uri = None;
            return (None, had_art);
        }

        if track_key == self.last_track_key && self.last_art_data_uri.is_some() {
            // Same track with art already cached: skip reading/encoding thumbnail stream again
            return (None, false);
        }

        self.last_track_key = track_key.to_string();

        let Some(bytes) = read_thumbnail_bytes() else {
            let had_art = self.last_art_data_uri.is_some();
            self.last_art_hash = None;
            self.last_art_data_uri = None;
            return (None, had_art);
        };

        if bytes.is_empty() {
            let had_art = self.last_art_data_uri.is_some();
            self.last_art_hash = None;
            self.last_art_data_uri = None;
            return (None, had_art);
        }

        let art_hash = hash_bytes(&bytes);
        if self.last_art_hash == Some(art_hash) && self.last_art_data_uri.is_some() {
            // Different track with identical cover art (e.g. same album)
            return (None, false);
        }

        use base64::engine::general_purpose::STANDARD as BASE64;
        use base64::Engine;
        let mime = detect_image_mime(&bytes);
        let data_uri = format!("data:{};base64,{}", mime, BASE64.encode(&bytes));
        self.last_art_hash = Some(art_hash);
        self.last_art_data_uri = Some(data_uri.clone());

        (Some(data_uri), true)
    }

    fn current_art_uri(&self) -> Option<String> {
        self.last_art_data_uri.clone()
    }
}

fn should_emit_update(prev: Option<&MediaUpdatePayload>, next: &MediaUpdatePayload) -> bool {
    let Some(prev) = prev else {
        return true;
    };

    if next.has_media != prev.has_media
        || next.is_playing != prev.is_playing
        || next.title != prev.title
        || next.artist != prev.artist
        || next.album != prev.album
        || next.duration_ms != prev.duration_ms
        || next.album_art_changed
    {
        return true;
    }

    // While playing, emit periodic position updates for drift correction.
    // While paused, only emit if position changed (e.g. user seeked while paused).
    next.is_playing || next.position_ms != prev.position_ms
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionCandidate {
    app_id: String,
    is_playing: bool,
    is_current: bool,
}

fn matches_app_filter(app_id: &str, pattern: &str) -> bool {
    let p = pattern.trim();
    if p.is_empty() {
        return false;
    }
    app_id
        .to_ascii_lowercase()
        .contains(&p.to_ascii_lowercase())
}

fn select_best_session_index(
    candidates: &[SessionCandidate],
    preferred: &[String],
    ignored: &[String],
) -> Option<usize> {
    let mut best_idx: Option<usize> = None;
    let mut best_score: i64 = i64::MIN;

    for (idx, cand) in candidates.iter().enumerate() {
        if ignored
            .iter()
            .any(|pattern| matches_app_filter(&cand.app_id, pattern))
        {
            continue;
        }

        let mut score: i64 = 0;
        if cand.is_playing {
            score += 10_000;
        }
        if let Some(pref_pos) = preferred
            .iter()
            .position(|pattern| matches_app_filter(&cand.app_id, pattern))
        {
            score += 1_000 - (pref_pos as i64 * 10).min(900);
        }
        if cand.is_current {
            score += 1;
        }

        if score > best_score {
            best_score = score;
            best_idx = Some(idx);
        }
    }

    best_idx
}

fn pick_best_session(
    session_manager: &GlobalSystemMediaTransportControlsSessionManager,
    preferred: &[String],
    ignored: &[String],
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let current_id = session_manager
        .GetCurrentSession()
        .ok()
        .and_then(|s| s.SourceAppUserModelId().ok())
        .map(|s| s.to_string());

    if let Ok(sessions) = session_manager.GetSessions() {
        let count = sessions.Size().unwrap_or(0);
        if count > 0 {
            let mut list = Vec::with_capacity(count as usize);
            let mut candidates = Vec::with_capacity(count as usize);

            for i in 0..count {
                if let Ok(s) = sessions.GetAt(i) {
                    let app_id = s
                        .SourceAppUserModelId()
                        .map(|id| id.to_string())
                        .unwrap_or_default();
                    let is_playing = s
                        .GetPlaybackInfo()
                        .ok()
                        .and_then(|info| info.PlaybackStatus().ok())
                        .is_some_and(|st| {
                            st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
                        });
                    let is_current = current_id
                        .as_deref()
                        .is_some_and(|cid| !cid.is_empty() && cid == app_id);

                    candidates.push(SessionCandidate {
                        app_id,
                        is_playing,
                        is_current,
                    });
                    list.push(s);
                }
            }

            return select_best_session_index(&candidates, preferred, ignored)
                .and_then(|idx| list.into_iter().nth(idx));
        }
    }

    let current = session_manager.GetCurrentSession().ok()?;
    let app_id = current
        .SourceAppUserModelId()
        .map(|id| id.to_string())
        .unwrap_or_default();
    if ignored.iter().any(|p| matches_app_filter(&app_id, p)) {
        return None;
    }
    Some(current)
}

fn poll_gsmtc_with_cache(
    art_cache: &mut AlbumArtCache,
    preferred: &[String],
    ignored: &[String],
) -> Result<MediaUpdatePayload, Box<dyn std::error::Error>> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let session_manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?;
    let session = match pick_best_session(&session_manager, preferred, ignored) {
        Some(s) => s,
        None => {
            let (art, changed) = art_cache.resolve(false, "", || None);
            return Ok(MediaUpdatePayload {
                album_art_base64: art,
                album_art_changed: changed,
                ..MediaUpdatePayload::default()
            });
        }
    };

    let media_props = session.TryGetMediaPropertiesAsync()?.get()?;
    let playback_info = session.GetPlaybackInfo()?;
    let is_playing = playback_info
        .PlaybackStatus()
        .map(|s| s == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
        .unwrap_or(false);

    let timeline = session.GetTimelineProperties();
    let (position_ms, duration_ms) = if let Ok(tl) = timeline {
        let base_pos = tl.Position().map(|d| (d.Duration / 10_000) as u64).unwrap_or(0);
        let dur = tl.EndTime().map(|d| (d.Duration / 10_000) as u64).unwrap_or(0);

        let pos = if is_playing && base_pos > 0 {
            if let Ok(lut) = tl.LastUpdatedTime() {
                let now_since_epoch = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                let now_filetime =
                    (now_since_epoch.as_nanos() / 100) as i64 + 116_444_736_000_000_000;
                let diff_100ns = now_filetime - lut.UniversalTime;
                if diff_100ns > 0 {
                    let elapsed_ms = (diff_100ns / 10_000) as u64;
                    let adjusted = base_pos + elapsed_ms;
                    if dur > 0 {
                        adjusted.min(dur)
                    } else {
                        adjusted
                    }
                } else {
                    base_pos
                }
            } else {
                base_pos
            }
        } else {
            base_pos
        };

        (pos, dur)
    } else {
        (0, 0)
    };

    let title = media_props.Title().map(|s| s.to_string()).unwrap_or_default();
    let artist = media_props.Artist().map(|s| s.to_string()).unwrap_or_default();
    let album = media_props
        .AlbumTitle()
        .map(|s| s.to_string())
        .unwrap_or_default();

    let has_media = !title.is_empty();
    let track_key = format!("{}\n{}\n{}", title, artist, album);

    let (album_art_base64, album_art_changed) = art_cache.resolve(has_media, &track_key, || {
        let thumb_ref = media_props.Thumbnail().ok()?;
        let stream_res = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
        let size = stream_res.Size().ok()?;
        if size == 0 || size >= 5 * 1024 * 1024 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream_res).ok()?;
        reader.LoadAsync(size as u32).ok()?.get().ok()?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    });

    Ok(MediaUpdatePayload {
        title,
        artist,
        album,
        album_art_base64,
        album_art_changed,
        is_playing,
        position_ms,
        duration_ms,
        has_media,
        isrc: None,
    })
}

pub struct MediaSessionWorker {
    running: Arc<AtomicBool>,
    art_cache: Arc<Mutex<AlbumArtCache>>,
    latest_snapshot: Arc<Mutex<MediaUpdatePayload>>,
}

impl MediaSessionWorker {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            art_cache: Arc::new(Mutex::new(AlbumArtCache::default())),
            latest_snapshot: Arc::new(Mutex::new(MediaUpdatePayload::default())),
        }
    }

    pub fn current_snapshot(&self) -> MediaUpdatePayload {
        let mut snapshot = self
            .latest_snapshot
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default();

        if snapshot.has_media {
            if let Ok(cache) = self.art_cache.lock() {
                snapshot.album_art_base64 = cache.current_art_uri();
                snapshot.album_art_changed = true;
            }
        }
        snapshot
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    pub fn start<F>(&self, config_state: Arc<Mutex<AppConfig>>, on_update: F)
    where
        F: Fn(MediaUpdatePayload) + Send + Sync + 'static,
    {
        self.running.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.running);
        let art_cache = Arc::clone(&self.art_cache);
        let latest_snapshot = Arc::clone(&self.latest_snapshot);

        std::thread::spawn(move || {
            let mut last_emitted: Option<MediaUpdatePayload> = None;

            while running.load(Ordering::SeqCst) {
                let (preferred, ignored) = config_state
                    .lock()
                    .map(|cfg| {
                        (
                            cfg.preferred_media_apps.clone(),
                            cfg.ignored_media_apps.clone(),
                        )
                    })
                    .unwrap_or_default();

                let polled = {
                    let mut cache = art_cache.lock().unwrap();
                    poll_gsmtc_with_cache(&mut cache, &preferred, &ignored)
                };

                if let Ok(track) = polled {
                    if let Ok(mut snap) = latest_snapshot.lock() {
                        *snap = track.clone();
                    }

                    if should_emit_update(last_emitted.as_ref(), &track) {
                        last_emitted = Some(track.clone());
                        on_update(track);
                    }
                }
                std::thread::sleep(Duration::from_millis(1000));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_png_jpeg_webp_and_gif_mime_types() {
        assert_eq!(
            detect_image_mime(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00]),
            "image/png"
        );
        assert_eq!(detect_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]), "image/jpeg");
        assert_eq!(detect_image_mime(b"RIFF\x00\x00\x00\x00WEBP"), "image/webp");
        assert_eq!(detect_image_mime(b"GIF89a"), "image/gif");
    }

    #[test]
    fn album_art_cache_skips_same_track_and_same_art_across_tracks() {
        let mut cache = AlbumArtCache::default();
        let png_bytes = vec![0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3];

        // First track: reads and encodes PNG
        let (art1, changed1) = cache.resolve(true, "Song 1\nArtist\nAlbum", || Some(png_bytes.clone()));
        assert!(changed1);
        assert!(art1.as_deref().unwrap().starts_with("data:image/png;base64,"));

        // Same track on next poll: callback must not even be invoked
        let mut called = false;
        let (art2, changed2) = cache.resolve(true, "Song 1\nArtist\nAlbum", || {
            called = true;
            None
        });
        assert!(!called);
        assert!(!changed2);
        assert!(art2.is_none());

        // Different track on same album with identical cover bytes: does not re-send Base64
        let (art3, changed3) = cache.resolve(true, "Song 2\nArtist\nAlbum", || Some(png_bytes.clone()));
        assert!(!changed3);
        assert!(art3.is_none());
        assert!(cache.current_art_uri().is_some());

        // No media resets cache and signals change so UI restores placeholder
        let (art4, changed4) = cache.resolve(false, "", || None);
        assert!(changed4);
        assert!(art4.is_none());
        assert!(cache.current_art_uri().is_none());

        // Delayed thumbnail: first poll has no art, second poll for same track delivers art
        let (art5, changed5) = cache.resolve(true, "Song 3\nArtist\nAlbum", || None);
        assert!(!changed5);
        assert!(art5.is_none());

        let (art6, changed6) = cache.resolve(true, "Song 3\nArtist\nAlbum", || Some(png_bytes.clone()));
        assert!(changed6);
        assert!(art6.is_some());
    }

    #[test]
    fn emit_deduplication_skips_idle_duplicates_and_emits_paused_seek() {
        let paused = MediaUpdatePayload {
            title: "Song".into(),
            has_media: true,
            is_playing: false,
            position_ms: 5000,
            ..Default::default()
        };
        assert!(!should_emit_update(Some(&paused), &paused));

        let seeked_while_paused = MediaUpdatePayload {
            position_ms: 0,
            ..paused.clone()
        };
        assert!(should_emit_update(Some(&paused), &seeked_while_paused));
    }

    #[test]
    fn session_selection_prefers_playing_and_respects_ignore_and_priority() {
        let candidates = vec![
            SessionCandidate {
                app_id: "chrome.exe".into(),
                is_playing: true,
                is_current: true,
            },
            SessionCandidate {
                app_id: "Spotify.exe".into(),
                is_playing: true,
                is_current: false,
            },
            SessionCandidate {
                app_id: "AppleMusic.exe".into(),
                is_playing: false,
                is_current: false,
            },
        ];

        // Ignoring Chrome picks Spotify
        let idx = select_best_session_index(
            &candidates,
            &["AppleMusic".into(), "Spotify".into()],
            &["chrome".into()],
        );
        assert_eq!(idx, Some(1));

        // Playing Chrome beats paused AppleMusic if not ignored, unless Spotify is also playing and preferred
        let idx2 = select_best_session_index(&candidates, &["Spotify".into()], &[]);
        assert_eq!(idx2, Some(1));

        // If all sessions are ignored, returns None
        let idx3 = select_best_session_index(
            &candidates,
            &[],
            &["chrome".into(), "spotify".into(), "applemusic".into()],
        );
        assert_eq!(idx3, None);
    }
}
