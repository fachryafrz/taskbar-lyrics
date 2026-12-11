pub mod parser;
pub mod provider;

pub use provider::{
    normalize_track_identifier, LyricsCandidate, LyricsProvider, LyricsRequestManager, LyricsResult,
};
