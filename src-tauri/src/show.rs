use crate::devices::DeviceRole;
use crate::state::{BaseScene, LiveCue};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaveformData {
    pub buckets: usize,
    pub peaks_low: Vec<u8>,
    pub peaks_mid: Vec<u8>,
    pub peaks_high: Vec<u8>,
    pub peaks_total: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneClip {
    pub id: String,
    pub start_ms: u64,
    pub end_ms: u64,
    pub scene: BaseScene,
    pub palette_index: usize,
    #[serde(default = "default_clip_dimmer")]
    pub dimmer: f32,
    #[serde(default)]
    pub target_role: Option<DeviceRole>,
}

fn default_clip_dimmer() -> f32 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CueEvent {
    pub id: String,
    pub cue: LiveCue,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default)]
    pub target_role: Option<DeviceRole>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Show {
    pub id: String,
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub match_aliases: Vec<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub bpm: Option<f32>,
    #[serde(default)]
    pub audio_path: Option<String>,
    #[serde(default)]
    pub yt_offset_ms: i64,
    #[serde(default)]
    pub waveform: WaveformData,
    #[serde(default)]
    pub scenes: Vec<SceneClip>,
    #[serde(default)]
    pub cues: Vec<CueEvent>,
    #[serde(default)]
    pub auto_markers: Vec<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShowSummary {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    pub has_audio: bool,
    pub scene_count: usize,
    pub cue_count: usize,
    pub yt_offset_ms: i64,
}

impl Show {
    pub fn summary(&self) -> ShowSummary {
        ShowSummary {
            id: self.id.clone(),
            title: self.title.clone(),
            artist: self.artist.clone(),
            duration_ms: self.duration_ms,
            has_audio: self.audio_path.as_ref().is_some_and(|p| !p.is_empty()),
            scene_count: self.scenes.len(),
            cue_count: self.cues.len(),
            yt_offset_ms: self.yt_offset_ms,
        }
    }

    pub fn sort_tracks(&mut self) {
        self.scenes.sort_by_key(|s| (s.start_ms, s.end_ms));
        self.cues.sort_by_key(|c| (c.start_ms, c.end_ms));
    }
}

pub struct ShowStore {
    root_dir: PathBuf,
}

impl ShowStore {
    pub fn new(root_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&root_dir);
        Self { root_dir }
    }

    pub fn default_dir() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join("OpenStageRGB")
                .join("shows");
        }
        PathBuf::from("shows")
    }

    fn show_path(&self, id: &str) -> Result<PathBuf, String> {
        let clean = sanitize_id(id);
        if clean.is_empty() || clean != id {
            return Err("Invalid show id".to_string());
        }
        Ok(self.root_dir.join(format!("{}.json", clean)))
    }

    pub fn list_shows(&self) -> Vec<Show> {
        let mut out = Vec::new();
        let entries = match fs::read_dir(&self.root_dir) {
            Ok(e) => e,
            Err(_) => return out,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(&path) {
                if let Ok(show) = serde_json::from_str::<Show>(&raw) {
                    out.push(show);
                }
            }
        }

        out.sort_by(|a, b| {
            a.artist
                .to_lowercase()
                .cmp(&b.artist.to_lowercase())
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        out
    }

    pub fn load_show(&self, id: &str) -> Result<Show, String> {
        let path = self.show_path(id)?;
        let raw = fs::read_to_string(&path)
            .map_err(|e| format!("Could not read show {}: {}", id, e))?;
        serde_json::from_str::<Show>(&raw)
            .map_err(|e| format!("Could not parse show {}: {}", id, e))
    }

    pub fn save_show(&self, show: &Show) -> Result<(), String> {
        let _ = fs::create_dir_all(&self.root_dir);
        let path = self.show_path(&show.id)?;
        let tmp_path = path.with_extension("json.tmp");
        let serialized = serde_json::to_string_pretty(show)
            .map_err(|e| format!("Could not serialize show: {}", e))?;
        fs::write(&tmp_path, serialized)
            .map_err(|e| format!("Could not write temporary show file: {}", e))?;
        fs::rename(&tmp_path, &path).or_else(|_| {
            // Fallback on Windows if target exists and rename refuses to overwrite
            let _ = fs::remove_file(&path);
            fs::rename(&tmp_path, &path)
        })
        .map_err(|e| format!("Could not finalize show file: {}", e))
    }

    pub fn delete_show(&self, id: &str) -> Result<(), String> {
        let path = self.show_path(id)?;
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("Could not delete show: {}", e))?;
        }
        Ok(())
    }

    pub fn unique_id(&self, artist: &str, title: &str) -> String {
        let base_raw = if artist.trim().is_empty() {
            title.to_string()
        } else {
            format!("{}-{}", artist, title)
        };
        let base = sanitize_id(&base_raw);
        let mut base = if base.is_empty() {
            "untitled-show".to_string()
        } else {
            base
        };
        if base.len() > 60 {
            base.truncate(60);
            while base.ends_with('-') {
                base.pop();
            }
        }

        let mut candidate = base.clone();
        let mut suffix = 2u32;
        while self.root_dir.join(format!("{}.json", candidate)).exists() {
            candidate = format!("{}-{}", base, suffix);
            suffix += 1;
        }
        candidate
    }
}

pub fn sanitize_id(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_dash = false;
    for ch in input.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.len() > 72 {
        out.truncate(72);
        while out.ends_with('-') {
            out.pop();
        }
    }
    out
}

/// Parses "Artist - Title" from an audio filename stem as fallback when tags are missing.
pub fn infer_artist_title_from_path(path: &Path) -> (String, String) {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .trim();

    if let Some((left, right)) = stem.split_once(" - ") {
        let artist = left.trim().to_string();
        let title = right.trim().to_string();
        if !artist.is_empty() && !title.is_empty() {
            return (artist, title);
        }
    }
    (String::new(), stem.to_string())
}

/// Normalizes a song title or artist for robust matching across YT Music, Chrome, Spotify & local tags.
/// Strips parenthetical/bracketed noise like "(Official Music Video)", "[Remastered 2019]", "- Topic", "feat. ...".
pub fn normalize_media_text(input: &str) -> String {
    let mut s = input.to_lowercase();

    // Strip common YouTube channel suffix
    if let Some(stripped) = s.strip_suffix(" - topic") {
        s = stripped.to_string();
    }

    // Remove bracketed / parenthetical metadata chunks when they look like video/version noise
    s = strip_noise_brackets(&s, '(', ')');
    s = strip_noise_brackets(&s, '[', ']');

    // Remove trailing "feat. ..." / "ft. ..."
    for marker in [" feat. ", " feat ", " ft. ", " ft "] {
        if let Some(idx) = s.find(marker) {
            s.truncate(idx);
        }
    }

    // Keep alphanumeric & single spaces
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    for ch in s.chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_space = false;
        } else if !prev_space {
            out.push(' ');
            prev_space = true;
        }
    }
    out.trim().to_string()
}

fn strip_noise_brackets(input: &str, open: char, close: char) -> String {
    const NOISE_KEYWORDS: &[&str] = &[
        "official",
        "video",
        "audio",
        "lyric",
        "remaster",
        "hd",
        "4k",
        "hq",
        "visualizer",
        "topic",
        "explicit",
        "clean",
        "album version",
        "radio edit",
        "music video",
    ];

    let mut result = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == open {
            let mut inner = String::new();
            let mut closed = false;
            for c2 in chars.by_ref() {
                if c2 == close {
                    closed = true;
                    break;
                }
                inner.push(c2);
            }
            if !closed {
                result.push(open);
                result.push_str(&inner);
            } else {
                let is_noise = NOISE_KEYWORDS.iter().any(|kw| inner.contains(kw));
                if !is_noise {
                    result.push(' ');
                    result.push_str(&inner);
                    result.push(' ');
                }
            }
        } else {
            result.push(ch);
        }
    }
    result
}

/// Finds the best matching Show for the currently playing background track.
pub fn match_show_for_media<'a>(
    shows: &'a [Show],
    media_title: &str,
    media_artist: &str,
) -> Option<&'a Show> {
    let norm_title = normalize_media_text(media_title);
    let norm_artist = normalize_media_text(media_artist);
    if norm_title.is_empty() {
        return None;
    }

    let combined_media = if norm_artist.is_empty() {
        norm_title.clone()
    } else {
        format!("{} {}", norm_artist, norm_title)
    };

    let mut best: Option<(i32, &'a Show)> = None;

    for show in shows {
        let s_title = normalize_media_text(&show.title);
        let s_artist = normalize_media_text(&show.artist);
        if s_title.is_empty() {
            continue;
        }

        let mut score = 0i32;

        // 1. Exact alias match
        for alias in &show.match_aliases {
            let na = normalize_media_text(alias);
            if !na.is_empty() && (na == norm_title || na == combined_media) {
                score = score.max(120);
            }
        }

        // 2. Exact title match (+ artist bonus)
        if s_title == norm_title {
            score = score.max(85);
            if !s_artist.is_empty() && !norm_artist.is_empty() {
                if s_artist == norm_artist
                    || norm_artist.contains(&s_artist)
                    || s_artist.contains(&norm_artist)
                {
                    score = score.max(115);
                } else {
                    // Same title, different artist: penalize so we don't misfire covers/collisions
                    score -= 35;
                }
            }
        } else if norm_title.contains(&s_title) && s_title.len() >= 4 {
            // e.g. video title "Synth Collective - Midnight Horizon" contains show title "midnight horizon"
            let artist_matches = !s_artist.is_empty()
                && (norm_title.contains(&s_artist)
                    || norm_artist.contains(&s_artist)
                    || s_artist.contains(&norm_artist));
            if artist_matches {
                score = score.max(100);
            } else if s_artist.is_empty() {
                score = score.max(70);
            }
        } else if s_title.contains(&norm_title) && norm_title.len() >= 4 {
            if !s_artist.is_empty()
                && !norm_artist.is_empty()
                && (norm_artist.contains(&s_artist) || s_artist.contains(&norm_artist))
            {
                score = score.max(92);
            }
        }

        if score >= 70 {
            if best.map_or(true, |(b_score, _)| score > b_score) {
                best = Some((score, show));
            }
        }
    }

    best.map(|(_, s)| s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_show(id: &str, artist: &str, title: &str) -> Show {
        Show {
            id: id.to_string(),
            title: title.to_string(),
            artist: artist.to_string(),
            match_aliases: vec![],
            duration_ms: 240_000,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![],
            cues: vec![],
            auto_markers: vec![],
        }
    }

    #[test]
    fn normalizes_youtube_music_noise() {
        assert_eq!(
            normalize_media_text("Midnight Horizon (Official Video)"),
            "midnight horizon"
        );
        assert_eq!(normalize_media_text("Synth Collective - Topic"), "synth collective");
        assert_eq!(
            normalize_media_text("Solar Echo [Remastered 2021]"),
            "solar echo"
        );
    }

    #[test]
    fn matches_yt_music_title_and_topic_artist() {
        let shows = vec![
            dummy_show("synth-midnight", "Synth Collective", "Midnight Horizon"),
            dummy_show("synth-pulse", "Synth Collective", "Pulse Runner"),
        ];
        let matched = match_show_for_media(
            &shows,
            "Midnight Horizon (Official Music Video)",
            "Synth Collective - Topic",
        );
        assert_eq!(matched.map(|s| s.id.as_str()), Some("synth-midnight"));
    }

    #[test]
    fn matches_combined_youtube_video_title() {
        let shows = vec![dummy_show("synth-star", "Synth Collective", "Velvet Sky")];
        let matched = match_show_for_media(
            &shows,
            "Synth Collective - Velvet Sky [Official Music Video]",
            "Synth Collective",
        );
        assert_eq!(matched.map(|s| s.id.as_str()), Some("synth-star"));
    }

    #[test]
    fn avoids_wrong_artist_collision() {
        let shows = vec![dummy_show("other-horizon", "Another Band", "Midnight Horizon")];
        let matched = match_show_for_media(&shows, "Midnight Horizon", "Synth Collective");
        assert!(matched.is_none());
    }

    #[test]
    fn sanitizes_ids_safely() {
        assert_eq!(
            sanitize_id("../Synth Collective / Midnight Horizon!"),
            "synth-collective-midnight-horizon"
        );
    }

    #[test]
    fn unique_id_with_long_title_stays_valid() {
        let tmp = std::env::temp_dir().join("openstagergb-test-ids");
        let _ = fs::remove_dir_all(&tmp);
        let store = ShowStore::new(tmp.clone());
        let long_title = "a".repeat(80);
        let id1 = store.unique_id("synth", &long_title);
        let mut s1 = dummy_show(&id1, "Synth Collective", &long_title);
        s1.id = id1.clone();
        store.save_show(&s1).unwrap();

        let id2 = store.unique_id("synth", &long_title);
        assert_ne!(id1, id2);
        let mut s2 = dummy_show(&id2, "Synth Collective", &long_title);
        s2.id = id2.clone();
        store.save_show(&s2).unwrap();
        let _ = fs::remove_dir_all(&tmp);
    }
}
