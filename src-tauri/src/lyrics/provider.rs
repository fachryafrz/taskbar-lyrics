use super::parser::{parse_lrc, TimedLine};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

const MAX_MEMORY_CACHE_ENTRIES: usize = 100;
const MAX_RETRY_ATTEMPTS: usize = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum LyricsStatus {
    Found,
    Instrumental,
    NotFound,
    RateLimited,
    NetworkError,
    IncompleteMetadata,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LyricsResult {
    pub track_key: String,
    pub status: LyricsStatus,
    pub lines: Vec<TimedLine>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedTrack {
    pub key: String,
    pub clean_title: String,
    pub clean_artist: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LyricsCandidate {
    pub id: u64,
    pub track_name: String,
    pub artist_name: String,
    pub album_name: String,
    pub duration_secs: u64,
    pub line_count: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrcLibItem {
    id: Option<u64>,
    track_name: Option<String>,
    artist_name: Option<String>,
    album_name: Option<String>,
    duration: Option<f64>,
    instrumental: Option<bool>,
    synced_lyrics: Option<String>,
    plain_lyrics: Option<String>,
}

fn is_browser_name(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    ["chrome", "msedge", "firefox", "opera", "brave"]
        .iter()
        .any(|b| lower.contains(b))
}

fn strip_leading_playback_symbols(s: &str) -> &str {
    s.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, '▶' | '❚' | '►' | '|' | '•')
    })
}

fn strip_leading_notification_count(s: &str) -> &str {
    let trimmed = s.trim_start();
    if let Some(rest) = trimmed.strip_prefix('(') {
        if let Some(close_idx) = rest.find(')') {
            let inner = &rest[..close_idx];
            let digits = inner.strip_suffix('+').unwrap_or(inner);
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                return rest[close_idx + 1..].trim_start();
            }
        }
    }
    trimmed
}

fn strip_trailing_source_tags(s: &str) -> String {
    let mut current = s.trim().to_string();
    loop {
        let lower = current.to_ascii_lowercase();
        let matched_suffix = ["- youtube music", "- youtube", "- topic"]
            .iter()
            .find(|suffix| lower.ends_with(*suffix))
            .copied();

        if let Some(suffix) = matched_suffix {
            let cutoff = current.len() - suffix.len();
            current = current[..cutoff].trim_end().to_string();
        } else {
            break;
        }
    }
    current
}

fn strip_video_markers(s: &str) -> String {
    const MARKERS: &[&str] = &[
        "official music video",
        "official video",
        "official audio",
        "lyric video",
        "visualizer",
        "lyrics",
        "mv",
        "hd",
        "4k",
    ];

    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        let ch = chars[i];
        if ch == '[' || ch == '(' {
            let close_ch = if ch == '[' { ']' } else { ')' };
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == close_ch) {
                let inner: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                let normalized_inner = inner
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_ascii_lowercase();
                if MARKERS.iter().any(|&m| m == normalized_inner) {
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        out.push(ch);
        i += 1;
    }

    out
}

fn strip_featuring_suffix(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut cutoff = s.len();

    for pattern in ["ft.", "feat."] {
        if let Some(idx) = lower.find(pattern) {
            if idx < cutoff {
                cutoff = idx;
            }
        }
    }

    s[..cutoff].trim().to_string()
}

pub fn normalize_track_identifier(raw_title: &str, raw_artist: &str) -> NormalizedTrack {
    let mut cleaned_prefix = raw_title.trim();
    loop {
        let next = strip_leading_playback_symbols(strip_leading_notification_count(cleaned_prefix));
        if next == cleaned_prefix {
            break;
        }
        cleaned_prefix = next;
    }
    let mut title = strip_trailing_source_tags(cleaned_prefix);
    let mut artist = strip_trailing_source_tags(raw_artist.trim());

    let browser_artist = is_browser_name(&artist);
    if title.contains(" - ") {
        let parts: Vec<&str> = title.split(" - ").collect();
        if parts.len() >= 2
            && (browser_artist || artist.is_empty() || artist.eq_ignore_ascii_case("unknown"))
        {
            artist = parts[0].trim().to_string();
            title = parts[1..].join(" - ").trim().to_string();
        }
    }

    let cleaned = strip_featuring_suffix(&strip_video_markers(&title));
    let clean_title = if cleaned.is_empty() { title } else { cleaned };
    let clean_artist = artist.trim().to_string();
    let key = format!(
        "{}:::{}",
        clean_title.to_ascii_lowercase(),
        clean_artist.to_ascii_lowercase()
    );

    NormalizedTrack {
        key,
        clean_title,
        clean_artist,
    }
}

fn score_lyrics_item(
    item: &LrcLibItem,
    norm_title: &str,
    norm_artist: &str,
    target_duration_ms: u64,
) -> Option<i32> {
    let has_synced = item
        .synced_lyrics
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    let has_plain = item
        .plain_lyrics
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty());
    if !has_synced && !has_plain {
        return None;
    }

    let mut score = 0;
    let item_title = item
        .track_name
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let item_artist = item
        .artist_name
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    if has_synced {
        score += 50;
    }

    if item_title == norm_title {
        score += 100;
    } else if !item_title.is_empty()
        && !norm_title.is_empty()
        && (item_title.contains(norm_title) || norm_title.contains(&item_title))
    {
        score += 40;
    }

    if !norm_artist.is_empty() && !is_browser_name(norm_artist) {
        if item_artist == norm_artist {
            score += 80;
        } else if !item_artist.is_empty()
            && (item_artist.contains(norm_artist) || norm_artist.contains(&item_artist))
        {
            score += 30;
        }
    }

    if target_duration_ms > 0 {
        if let Some(item_dur) = item.duration {
            let target_secs = (target_duration_ms as f64 / 1000.0).round();
            let dur_diff = (item_dur - target_secs).abs();
            if dur_diff <= 3.0 {
                score += 40;
            } else if dur_diff <= 10.0 {
                score += 20;
            }
        }
    }

    Some(score)
}

fn find_best_lyrics_match<'a>(
    items: &'a [LrcLibItem],
    target_title: &str,
    target_artist: &str,
    target_duration_ms: u64,
) -> Option<&'a LrcLibItem> {
    if items.is_empty() {
        return None;
    }

    let norm_title = target_title.trim().to_ascii_lowercase();
    let norm_artist = target_artist.trim().to_ascii_lowercase();

    let mut best_item: Option<&LrcLibItem> = None;
    let mut highest_score = -1;

    for item in items {
        let Some(score) = score_lyrics_item(item, &norm_title, &norm_artist, target_duration_ms)
        else {
            continue;
        };

        if score > highest_score {
            highest_score = score;
            best_item = Some(item);
        }
    }

    best_item
        .or_else(|| {
            items.iter().find(|i| {
                i.synced_lyrics
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
            })
        })
        .or_else(|| items.first())
}

fn rank_synced_candidates(
    items: &[LrcLibItem],
    target_title: &str,
    target_artist: &str,
    target_duration_ms: u64,
    limit: usize,
) -> Vec<LyricsCandidate> {
    let norm_title = target_title.trim().to_ascii_lowercase();
    let norm_artist = target_artist.trim().to_ascii_lowercase();

    let mut seen_ids = std::collections::HashSet::new();
    let mut scored: Vec<(i32, LyricsCandidate)> = Vec::new();

    for item in items {
        let Some(id) = item.id else {
            continue;
        };
        if !seen_ids.insert(id) {
            continue;
        }
        let Some(synced) = item.synced_lyrics.as_deref() else {
            continue;
        };
        let parsed = parse_lrc(synced);
        if parsed.is_empty() {
            continue;
        }
        let score =
            score_lyrics_item(item, &norm_title, &norm_artist, target_duration_ms).unwrap_or(0);
        let duration_secs = item
            .duration
            .map(|d| d.max(0.0).round() as u64)
            .unwrap_or(0);

        scored.push((
            score,
            LyricsCandidate {
                id,
                track_name: item
                    .track_name
                    .clone()
                    .unwrap_or_else(|| target_title.to_string()),
                artist_name: item
                    .artist_name
                    .clone()
                    .unwrap_or_else(|| target_artist.to_string()),
                album_name: item.album_name.clone().unwrap_or_default(),
                duration_secs,
                line_count: parsed.len(),
            },
        ));
    }

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
    scored.into_iter().take(limit).map(|(_, c)| c).collect()
}

struct MemoryCache {
    entries: HashMap<String, LyricsResult>,
    order: VecDeque<String>,
}

impl MemoryCache {
    fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
        }
    }

    fn get(&self, key: &str) -> Option<LyricsResult> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: String, value: LyricsResult) {
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= MAX_MEMORY_CACHE_ENTRIES {
                if let Some(oldest) = self.order.pop_front() {
                    self.entries.remove(&oldest);
                } else {
                    break;
                }
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(key, value);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

enum HttpFetchOutcome {
    FoundItem(LrcLibItem),
    SearchItems(Vec<LrcLibItem>),
    NotFound,
    RateLimited,
    TransientError(String),
}

pub struct LyricsProvider {
    client: reqwest::Client,
    memory_cache: RwLock<MemoryCache>,
}

impl LyricsProvider {
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::builder()
                .user_agent("TaskbarLyrics/0.2.0 (Windows desktop overlay)")
                .timeout(Duration::from_secs(5))
                .build()
                .unwrap_or_default(),
            memory_cache: RwLock::new(MemoryCache::new()),
        }
    }

    pub fn clear_memory_cache(&self) {
        if let Ok(mut cache) = self.memory_cache.write() {
            cache.clear();
        }
    }

    fn cache_dir() -> Option<PathBuf> {
        let base = dirs::data_local_dir()?;
        let dir = base.join("TaskbarLyrics").join("lyrics_cache");
        let old_dir = base.join("Lyrix").join("lyrics_cache");
        if !dir.exists() && old_dir.exists() {
            let _ = fs::create_dir_all(&dir);
            if let Ok(entries) = fs::read_dir(&old_dir) {
                for entry in entries.flatten() {
                    let dest = dir.join(entry.file_name());
                    let _ = fs::copy(entry.path(), dest);
                }
            }
        } else {
            let _ = fs::create_dir_all(&dir);
        }
        Some(dir)
    }

    pub fn build_cache_key(
        clean_title: &str,
        clean_artist: &str,
        duration_secs: u64,
        isrc: Option<&str>,
    ) -> String {
        let norm_isrc = isrc
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_default();
        format!(
            "{}::{}::{}::{}",
            clean_title.trim().to_ascii_lowercase(),
            clean_artist.trim().to_ascii_lowercase(),
            duration_secs,
            norm_isrc
        )
    }

    fn disk_cache_path(key: &str) -> Option<PathBuf> {
        let dir = Self::cache_dir()?;
        let safe_name: String = key
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '_' })
            .take(64)
            .collect();
        let hash = format!(
            "{:x}",
            key.bytes()
                .fold(0u64, |acc, b| acc.wrapping_mul(31).wrapping_add(b as u64))
        );
        Some(dir.join(format!("{}_{}.json", safe_name, hash)))
    }

    pub fn prune_disk_cache(max_size_mb: u64, max_files: usize) {
        let Some(dir) = Self::cache_dir() else { return };
        let Ok(entries) = fs::read_dir(&dir) else { return };

        let mut files: Vec<(PathBuf, std::time::SystemTime, u64)> = Vec::new();
        let mut total_size: u64 = 0;

        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_file() {
                if let Ok(meta) = entry.metadata() {
                    let size = meta.len();
                    let modified = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    total_size += size;
                    files.push((path, modified, size));
                }
            }
        }

        let max_bytes = max_size_mb * 1024 * 1024;
        if total_size > max_bytes || files.len() > max_files {
            files.sort_by_key(|f| f.1);
            let mut remaining_files = files.len();
            for (path, _, size) in &files {
                if total_size <= max_bytes && remaining_files <= max_files {
                    break;
                }
                let _ = fs::remove_file(path);
                total_size = total_size.saturating_sub(*size);
                remaining_files = remaining_files.saturating_sub(1);
            }
        }
    }

    async fn send_with_retry<F>(&self, build_req: F, is_search: bool) -> HttpFetchOutcome
    where
        F: Fn(&reqwest::Client) -> reqwest::RequestBuilder,
    {
        for attempt in 0..=MAX_RETRY_ATTEMPTS {
            if attempt > 0 {
                let backoff_ms = 300 * attempt as u64;
                tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            }

            match build_req(&self.client).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status == reqwest::StatusCode::NOT_FOUND {
                        return HttpFetchOutcome::NotFound;
                    }
                    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                        return HttpFetchOutcome::RateLimited;
                    }
                    if status.is_server_error() {
                        if attempt < MAX_RETRY_ATTEMPTS {
                            continue;
                        }
                        return HttpFetchOutcome::TransientError(format!(
                            "Lyrics service unavailable (HTTP {})",
                            status.as_u16()
                        ));
                    }
                    if !status.is_success() {
                        return HttpFetchOutcome::NotFound;
                    }

                    if is_search {
                        return match resp.json::<Vec<LrcLibItem>>().await {
                            Ok(items) => HttpFetchOutcome::SearchItems(items),
                            Err(_) => HttpFetchOutcome::TransientError(
                                "Invalid lyrics search response".into(),
                            ),
                        };
                    } else {
                        return match resp.json::<LrcLibItem>().await {
                            Ok(item) => HttpFetchOutcome::FoundItem(item),
                            Err(_) => {
                                HttpFetchOutcome::TransientError("Invalid lyrics response".into())
                            }
                        };
                    }
                }
                Err(_) => {
                    if attempt < MAX_RETRY_ATTEMPTS {
                        continue;
                    }
                    return HttpFetchOutcome::TransientError(
                        "Could not connect to lyrics service".into(),
                    );
                }
            }
        }

        HttpFetchOutcome::TransientError("Could not connect to lyrics service".into())
    }

    fn item_to_result(track_key: &str, item: &LrcLibItem) -> Option<LyricsResult> {
        if item.instrumental.unwrap_or(false) {
            return Some(LyricsResult {
                track_key: track_key.to_string(),
                status: LyricsStatus::Instrumental,
                lines: Vec::new(),
                message: "Instrumental track".into(),
            });
        }

        if let Some(ref synced) = item.synced_lyrics {
            let lines = parse_lrc(synced);
            if !lines.is_empty() {
                return Some(LyricsResult {
                    track_key: track_key.to_string(),
                    status: LyricsStatus::Found,
                    lines,
                    message: String::new(),
                });
            }
        }

        None
    }

    fn is_cacheable(result: &LyricsResult) -> bool {
        matches!(
            result.status,
            LyricsStatus::Found | LyricsStatus::Instrumental | LyricsStatus::NotFound
        )
    }

    pub async fn fetch(
        &self,
        raw_title: &str,
        raw_artist: &str,
        album: &str,
        duration_ms: u64,
        isrc: Option<&str>,
    ) -> LyricsResult {
        let normalized = normalize_track_identifier(raw_title, raw_artist);
        if normalized.clean_title.is_empty() {
            return LyricsResult {
                track_key: normalized.key,
                status: LyricsStatus::IncompleteMetadata,
                lines: Vec::new(),
                message: "Track metadata incomplete".into(),
            };
        }

        let duration_secs = if duration_ms > 0 {
            (duration_ms as f64 / 1000.0).round() as u64
        } else {
            0
        };
        let cache_key = Self::build_cache_key(
            &normalized.clean_title,
            &normalized.clean_artist,
            duration_secs,
            isrc,
        );

        // 1. Check memory cache
        if let Ok(cache) = self.memory_cache.read() {
            if let Some(res) = cache.get(&cache_key) {
                return res;
            }
        }

        // 2. Check disk cache
        if let Some(disk_path) = Self::disk_cache_path(&cache_key) {
            if let Ok(content) = fs::read_to_string(&disk_path) {
                if let Ok(res) = serde_json::from_str::<LyricsResult>(&content) {
                    if let Ok(mut cache) = self.memory_cache.write() {
                        cache.insert(cache_key.clone(), res.clone());
                    }
                    return res;
                }
            }
        }

        let mut last_transient_error: Option<String> = None;
        let mut resolved: Option<LyricsResult> = None;

        // 3. Direct /api/get when artist is known and not a browser
        if !normalized.clean_artist.is_empty() && !is_browser_name(&normalized.clean_artist) {
            let outcome = self
                .send_with_retry(
                    |client| {
                        let mut req = client.get("https://lrclib.net/api/get").query(&[
                            ("track_name", normalized.clean_title.as_str()),
                            ("artist_name", normalized.clean_artist.as_str()),
                        ]);
                        if !album.trim().is_empty() {
                            req = req.query(&[("album_name", album.trim())]);
                        }
                        if duration_secs > 0 && duration_secs <= 3600 {
                            req = req.query(&[("duration", duration_secs)]);
                        }
                        req
                    },
                    false,
                )
                .await;

            match outcome {
                HttpFetchOutcome::FoundItem(item) => {
                    resolved = Self::item_to_result(&normalized.key, &item);
                }
                HttpFetchOutcome::RateLimited => {
                    return LyricsResult {
                        track_key: normalized.key,
                        status: LyricsStatus::RateLimited,
                        lines: Vec::new(),
                        message: "Lyrics service rate limit reached".into(),
                    };
                }
                HttpFetchOutcome::TransientError(err) => {
                    last_transient_error = Some(err);
                }
                HttpFetchOutcome::NotFound | HttpFetchOutcome::SearchItems(_) => {}
            }
        }

        // 4. Search query with "Title Artist"
        let query =
            if !normalized.clean_artist.is_empty() && !is_browser_name(&normalized.clean_artist) {
                format!("{} {}", normalized.clean_title, normalized.clean_artist)
            } else {
                normalized.clean_title.clone()
            };

        if resolved.is_none() {
            let outcome = self
                .send_with_retry(
                    |client| {
                        client
                            .get("https://lrclib.net/api/search")
                            .query(&[("q", query.as_str())])
                    },
                    true,
                )
                .await;

            match outcome {
                HttpFetchOutcome::SearchItems(items) => {
                    if let Some(matched) = find_best_lyrics_match(
                        &items,
                        &normalized.clean_title,
                        &normalized.clean_artist,
                        duration_ms,
                    ) {
                        resolved = Self::item_to_result(&normalized.key, matched);
                    }
                }
                HttpFetchOutcome::RateLimited => {
                    return LyricsResult {
                        track_key: normalized.key,
                        status: LyricsStatus::RateLimited,
                        lines: Vec::new(),
                        message: "Lyrics service rate limit reached".into(),
                    };
                }
                HttpFetchOutcome::TransientError(err) => {
                    last_transient_error = Some(err);
                }
                HttpFetchOutcome::NotFound | HttpFetchOutcome::FoundItem(_) => {}
            }
        }

        // 5. Fallback search with clean title alone
        if resolved.is_none() && normalized.clean_title != query {
            let outcome = self
                .send_with_retry(
                    |client| {
                        client
                            .get("https://lrclib.net/api/search")
                            .query(&[("q", normalized.clean_title.as_str())])
                    },
                    true,
                )
                .await;

            match outcome {
                HttpFetchOutcome::SearchItems(items) => {
                    if let Some(matched) = find_best_lyrics_match(
                        &items,
                        &normalized.clean_title,
                        &normalized.clean_artist,
                        duration_ms,
                    ) {
                        resolved = Self::item_to_result(&normalized.key, matched);
                    }
                }
                HttpFetchOutcome::RateLimited => {
                    return LyricsResult {
                        track_key: normalized.key,
                        status: LyricsStatus::RateLimited,
                        lines: Vec::new(),
                        message: "Lyrics service rate limit reached".into(),
                    };
                }
                HttpFetchOutcome::TransientError(err) => {
                    last_transient_error = Some(err);
                }
                HttpFetchOutcome::NotFound | HttpFetchOutcome::FoundItem(_) => {}
            }
        }

        let result = resolved.unwrap_or_else(|| {
            if let Some(err) = last_transient_error {
                LyricsResult {
                    track_key: normalized.key.clone(),
                    status: LyricsStatus::NetworkError,
                    lines: Vec::new(),
                    message: err,
                }
            } else {
                LyricsResult {
                    track_key: normalized.key.clone(),
                    status: LyricsStatus::NotFound,
                    lines: Vec::new(),
                    message: "No synchronized lyrics available".into(),
                }
            }
        });

        // 6. Save definitive results to memory + disk cache
        if Self::is_cacheable(&result) {
            if let Ok(mut cache) = self.memory_cache.write() {
                cache.insert(cache_key.clone(), result.clone());
            }
            if let Some(disk_path) = Self::disk_cache_path(&cache_key) {
                if let Ok(json) = serde_json::to_string(&result) {
                    let _ = fs::write(disk_path, json);
                    Self::prune_disk_cache(20, 300);
                }
            }
        }

        result
    }

    pub async fn fetch_by_id(&self, track_key: &str, lrclib_id: u64) -> Result<LyricsResult, String> {
        let cache_key = format!("lrclib_id::{}", lrclib_id);

        if let Ok(cache) = self.memory_cache.read() {
            if let Some(mut res) = cache.get(&cache_key) {
                res.track_key = track_key.to_string();
                return Ok(res);
            }
        }

        if let Some(disk_path) = Self::disk_cache_path(&cache_key) {
            if let Ok(content) = fs::read_to_string(&disk_path) {
                if let Ok(mut res) = serde_json::from_str::<LyricsResult>(&content) {
                    res.track_key = track_key.to_string();
                    if let Ok(mut cache) = self.memory_cache.write() {
                        cache.insert(cache_key.clone(), res.clone());
                    }
                    return Ok(res);
                }
            }
        }

        let url = format!("https://lrclib.net/api/get/{}", lrclib_id);
        let outcome = self
            .send_with_retry(|client| client.get(&url), false)
            .await;

        match outcome {
            HttpFetchOutcome::FoundItem(item) => {
                let result = Self::item_to_result(track_key, &item)
                    .ok_or_else(|| "Selected version does not contain synchronized lyrics.".to_string())?;
                if Self::is_cacheable(&result) {
                    if let Ok(mut cache) = self.memory_cache.write() {
                        cache.insert(cache_key.clone(), result.clone());
                    }
                    if let Some(disk_path) = Self::disk_cache_path(&cache_key) {
                        if let Ok(json) = serde_json::to_string(&result) {
                            let _ = fs::write(disk_path, json);
                            Self::prune_disk_cache(20, 300);
                        }
                    }
                }
                Ok(result)
            }
            HttpFetchOutcome::RateLimited => Err("Lyrics service rate limit reached.".into()),
            HttpFetchOutcome::TransientError(err) => Err(err),
            HttpFetchOutcome::NotFound | HttpFetchOutcome::SearchItems(_) => {
                Err("Selected lyrics version was not found.".into())
            }
        }
    }

    pub async fn search_candidates(
        &self,
        raw_title: &str,
        raw_artist: &str,
        duration_ms: u64,
    ) -> Result<Vec<LyricsCandidate>, String> {
        let normalized = normalize_track_identifier(raw_title, raw_artist);
        if normalized.clean_title.is_empty() {
            return Err("Track metadata is incomplete.".into());
        }

        let query =
            if !normalized.clean_artist.is_empty() && !is_browser_name(&normalized.clean_artist) {
                format!("{} {}", normalized.clean_title, normalized.clean_artist)
            } else {
                normalized.clean_title.clone()
            };

        let mut all_items: Vec<LrcLibItem> = Vec::new();
        let outcome = self
            .send_with_retry(
                |client| {
                    client
                        .get("https://lrclib.net/api/search")
                        .query(&[("q", query.as_str())])
                },
                true,
            )
            .await;

        match outcome {
            HttpFetchOutcome::SearchItems(items) => all_items.extend(items),
            HttpFetchOutcome::RateLimited => return Err("Lyrics service rate limit reached.".into()),
            HttpFetchOutcome::TransientError(err) => return Err(err),
            HttpFetchOutcome::NotFound | HttpFetchOutcome::FoundItem(_) => {}
        }

        if all_items.len() < 4 && normalized.clean_title != query {
            if let HttpFetchOutcome::SearchItems(more) = self
                .send_with_retry(
                    |client| {
                        client
                            .get("https://lrclib.net/api/search")
                            .query(&[("q", normalized.clean_title.as_str())])
                    },
                    true,
                )
                .await
            {
                all_items.extend(more);
            }
        }

        Ok(rank_synced_candidates(
            &all_items,
            &normalized.clean_title,
            &normalized.clean_artist,
            duration_ms,
            8,
        ))
    }
}

pub struct LyricsRequestManager {
    generation: AtomicU64,
    active_task: std::sync::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
}

impl LyricsRequestManager {
    pub fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            active_task: std::sync::Mutex::new(None),
        }
    }

    pub fn cancel_all(&self) {
        let mut guard = self.active_task.lock().unwrap();
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(handle) = guard.take() {
            handle.abort();
        }
    }

    pub async fn fetch_latest(
        &self,
        provider: Arc<LyricsProvider>,
        raw_title: String,
        raw_artist: String,
        album: String,
        duration_ms: u64,
        isrc: Option<String>,
        preferred_lrclib_id: Option<u64>,
    ) -> Option<LyricsResult> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let my_gen = {
            let mut guard = self.active_task.lock().unwrap();
            let next_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(prev) = guard.take() {
                prev.abort();
            }

            let handle = tauri::async_runtime::spawn(async move {
                let normalized = normalize_track_identifier(&raw_title, &raw_artist);
                let result = if let Some(id) = preferred_lrclib_id {
                    match provider.fetch_by_id(&normalized.key, id).await {
                        Ok(res) => res,
                        Err(_) => {
                            provider
                                .fetch(&raw_title, &raw_artist, &album, duration_ms, isrc.as_deref())
                                .await
                        }
                    }
                } else {
                    provider
                        .fetch(&raw_title, &raw_artist, &album, duration_ms, isrc.as_deref())
                        .await
                };
                let _ = tx.send(result);
            });
            *guard = Some(handle);
            next_gen
        };

        match rx.await {
            Ok(result) => {
                if self.generation.load(Ordering::SeqCst) == my_gen {
                    Some(result)
                } else {
                    None
                }
            }
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_strips_youtube_and_browser_prefix() {
        let res = normalize_track_identifier(
            "(2) ▶ Artist Name - Song Title (Official Music Video) - YouTube",
            "Google Chrome",
        );
        assert_eq!(res.clean_artist, "Artist Name");
        assert_eq!(res.clean_title, "Song Title");
        assert_eq!(res.key, "song title:::artist name");
    }

    #[test]
    fn normalize_strips_feat_and_brackets() {
        let res = normalize_track_identifier(
            "Track Name [Official Audio] feat. Someone",
            "Main Artist - Topic",
        );
        assert_eq!(res.clean_artist, "Main Artist");
        assert_eq!(res.clean_title, "Track Name");
    }

    #[test]
    fn cache_key_includes_title_artist_duration_and_isrc() {
        let k1 = LyricsProvider::build_cache_key("Hello", "Adele", 295, None);
        let k2 = LyricsProvider::build_cache_key("Hello", "Adele", 305, None);
        let k3 = LyricsProvider::build_cache_key("Hello", "Adele", 295, Some("GBBKS1500214"));
        assert_ne!(k1, k2);
        assert_ne!(k1, k3);
    }

    #[test]
    fn best_match_prefers_synced_exact_title_artist_and_duration() {
        let items = vec![
            LrcLibItem {
                id: Some(1),
                track_name: Some("Song".into()),
                artist_name: Some("Other".into()),
                album_name: Some("Album A".into()),
                duration: Some(200.0),
                instrumental: Some(false),
                synced_lyrics: None,
                plain_lyrics: Some("plain".into()),
            },
            LrcLibItem {
                id: Some(2),
                track_name: Some("Song".into()),
                artist_name: Some("Artist".into()),
                album_name: Some("Album B".into()),
                duration: Some(180.0),
                instrumental: Some(false),
                synced_lyrics: Some("[00:01.00]Line".into()),
                plain_lyrics: None,
            },
        ];

        let best = find_best_lyrics_match(&items, "Song", "Artist", 181_000).unwrap();
        assert_eq!(best.artist_name.as_deref(), Some("Artist"));

        let candidates = rank_synced_candidates(&items, "Song", "Artist", 181_000, 8);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].id, 2);
        assert_eq!(candidates[0].album_name, "Album B");
        assert_eq!(candidates[0].line_count, 1);
    }

    #[test]
    fn memory_cache_evicts_oldest_when_full() {
        let mut cache = MemoryCache::new();
        for i in 0..=MAX_MEMORY_CACHE_ENTRIES {
            let key = format!("key_{}", i);
            cache.insert(
                key.clone(),
                LyricsResult {
                    track_key: key,
                    status: LyricsStatus::NotFound,
                    lines: Vec::new(),
                    message: String::new(),
                },
            );
        }
        assert_eq!(cache.entries.len(), MAX_MEMORY_CACHE_ENTRIES);
        assert!(cache.get("key_0").is_none());
        assert!(cache.get(&format!("key_{}", MAX_MEMORY_CACHE_ENTRIES)).is_some());
    }

    #[test]
    fn transient_errors_are_not_cacheable() {
        let err_res = LyricsResult {
            track_key: "a:::b".into(),
            status: LyricsStatus::NetworkError,
            lines: Vec::new(),
            message: "offline".into(),
        };
        let rate_res = LyricsResult {
            track_key: "a:::b".into(),
            status: LyricsStatus::RateLimited,
            lines: Vec::new(),
            message: "429".into(),
        };
        let ok_res = LyricsResult {
            track_key: "a:::b".into(),
            status: LyricsStatus::Found,
            lines: vec![TimedLine {
                timestamp_ms: 1000,
                text: "Hi".into(),
            }],
            message: String::new(),
        };

        assert!(!LyricsProvider::is_cacheable(&err_res));
        assert!(!LyricsProvider::is_cacheable(&rate_res));
        assert!(LyricsProvider::is_cacheable(&ok_res));
    }

    #[test]
    fn request_manager_cancel_all_advances_generation() {
        let manager = LyricsRequestManager::new();
        assert_eq!(manager.generation.load(Ordering::SeqCst), 0);
        manager.cancel_all();
        assert_eq!(manager.generation.load(Ordering::SeqCst), 1);
        manager.cancel_all();
        assert_eq!(manager.generation.load(Ordering::SeqCst), 2);
    }
}
