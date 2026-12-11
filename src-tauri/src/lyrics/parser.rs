use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimedLine {
    pub timestamp_ms: u64,
    pub text: String,
}

fn parse_timestamp(token: &str) -> Option<u64> {
    let colon = token.find(':')?;
    let minutes_str = &token[..colon];
    let seconds_str = &token[colon + 1..];

    let minutes: u64 = minutes_str.parse().ok()?;
    let seconds: f64 = seconds_str.parse().ok()?;

    if seconds < 0.0 || seconds >= 60.0 {
        return None;
    }

    let millis = (minutes * 60 * 1000) + (seconds * 1000.0).round() as u64;
    Some(millis)
}

fn parse_offset_tag(token: &str) -> Option<i64> {
    let colon = token.find(':')?;
    let key = token[..colon].trim();
    if !key.eq_ignore_ascii_case("offset") {
        return None;
    }
    token[colon + 1..].trim().parse::<i64>().ok()
}

fn apply_lrc_offset(timestamp_ms: u64, offset_ms: i64) -> u64 {
    if offset_ms >= 0 {
        timestamp_ms.saturating_sub(offset_ms as u64)
    } else {
        timestamp_ms.saturating_add(offset_ms.unsigned_abs())
    }
}

pub fn parse_lrc(source: &str) -> Vec<TimedLine> {
    let mut lines = Vec::new();
    let mut lrc_offset_ms: i64 = 0;

    for raw_line in source.lines() {
        let trimmed = raw_line.trim_end_matches(['\r', '\n']);
        let mut timestamps = Vec::new();
        let mut cursor = 0;

        let bytes = trimmed.as_bytes();
        while cursor < bytes.len() && bytes[cursor] == b'[' {
            if let Some(close) = trimmed[cursor + 1..].find(']') {
                let close_idx = cursor + 1 + close;
                let token = &trimmed[cursor + 1..close_idx];
                if let Some(ts) = parse_timestamp(token) {
                    timestamps.push(ts);
                } else if let Some(offset) = parse_offset_tag(token) {
                    lrc_offset_ms = offset;
                }
                cursor = close_idx + 1;
            } else {
                break;
            }
        }

        if timestamps.is_empty() {
            continue;
        }

        let text = trimmed[cursor..].trim().to_string();
        for ts in timestamps {
            lines.push(TimedLine {
                timestamp_ms: ts,
                text: text.clone(),
            });
        }
    }

    if lrc_offset_ms != 0 {
        for line in &mut lines {
            line.timestamp_ms = apply_lrc_offset(line.timestamp_ms, lrc_offset_ms);
        }
    }

    lines.sort_by_key(|line| line.timestamp_ms);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_lrc_basic() {
        let lrc = "[00:12.50]Hello world\n[00:15.00]Second line\n";
        let parsed = parse_lrc(lrc);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].timestamp_ms, 12500);
        assert_eq!(parsed[0].text, "Hello world");
        assert_eq!(parsed[1].timestamp_ms, 15000);
        assert_eq!(parsed[1].text, "Second line");
    }

    #[test]
    fn test_parse_multiple_timestamps() {
        let lrc = "[00:10.00][00:20.00]Chorus line";
        let parsed = parse_lrc(lrc);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].timestamp_ms, 10000);
        assert_eq!(parsed[1].timestamp_ms, 20000);
        assert_eq!(parsed[0].text, "Chorus line");
        assert_eq!(parsed[1].text, "Chorus line");
    }

    #[test]
    fn test_parse_lrc_positive_offset_shifts_earlier_and_clamps_to_zero() {
        let lrc = "[offset:+500]\n[00:00.20]Intro\n[00:10.00]Verse\n";
        let parsed = parse_lrc(lrc);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].timestamp_ms, 0);
        assert_eq!(parsed[1].timestamp_ms, 9500);
    }

    #[test]
    fn test_parse_lrc_negative_offset_shifts_later() {
        let lrc = "[OFFSET: -750]\n[00:10.00]Verse\n";
        let parsed = parse_lrc(lrc);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].timestamp_ms, 10750);
    }
}
