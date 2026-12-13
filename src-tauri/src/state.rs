use crate::auto_mode::{AutoConfig, AutoTelemetry};
use crate::devices::{DeviceTelemetry, StageDevice};
use crate::gsmtc::{MediaPlaybackStatus, MediaSessionSnapshot};
use crate::show::Show;
use crate::wallpaper::WallpaperStatus;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb { r: 0, g: 0, b: 0 };
    pub const WHITE: Rgb = Rgb {
        r: 255,
        g: 255,
        b: 255,
    };

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn scale(self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self {
            r: (self.r as f32 * f).round().clamp(0.0, 255.0) as u8,
            g: (self.g as f32 * f).round().clamp(0.0, 255.0) as u8,
            b: (self.b as f32 * f).round().clamp(0.0, 255.0) as u8,
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            r: (self.r as f32 + (other.r as f32 - self.r as f32) * t).round() as u8,
            g: (self.g as f32 + (other.g as f32 - self.g as f32) * t).round() as u8,
            b: (self.b as f32 + (other.b as f32 - self.b as f32) * t).round() as u8,
        }
    }

    pub fn screen_blend(self, overlay: Self, amount: f32) -> Self {
        let a = amount.clamp(0.0, 1.0);
        if a <= 0.001 {
            return self;
        }
        let blend_ch = |base: u8, ov: u8| -> u8 {
            let b = base as f32 / 255.0;
            let o = (ov as f32 / 255.0) * a;
            let out = 1.0 - (1.0 - b) * (1.0 - o);
            (out * 255.0).round().clamp(0.0, 255.0) as u8
        };
        Self {
            r: blend_ch(self.r, overlay.r),
            g: blend_ch(self.g, overlay.g),
            b: blend_ch(self.b, overlay.b),
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Palette {
    pub id: &'static str,
    pub name: &'static str,
    pub primary: Rgb,
    pub secondary: Rgb,
    pub accent: Rgb,
}

pub const PALETTES: &[Palette] = &[
    Palette {
        id: "arena-neon",
        name: "Arena Neon",
        primary: Rgb::new(0, 110, 255),
        secondary: Rgb::new(0, 240, 255),
        accent: Rgb::new(225, 245, 255),
    },
    Palette {
        id: "crimson-stage",
        name: "Crimson Stage",
        primary: Rgb::new(220, 10, 45),
        secondary: Rgb::new(255, 0, 130),
        accent: Rgb::new(255, 235, 240),
    },
    Palette {
        id: "cyber-laser",
        name: "Cyber Laser",
        primary: Rgb::new(135, 0, 255),
        secondary: Rgb::new(255, 20, 190),
        accent: Rgb::new(0, 255, 245),
    },
    Palette {
        id: "amber-horizon",
        name: "Amber Horizon",
        primary: Rgb::new(255, 95, 0),
        secondary: Rgb::new(255, 195, 20),
        accent: Rgb::new(255, 248, 220),
    },
    Palette {
        id: "acid-pulse",
        name: "Acid Pulse",
        primary: Rgb::new(0, 215, 70),
        secondary: Rgb::new(0, 255, 200),
        accent: Rgb::new(220, 255, 235),
    },
    Palette {
        id: "pure-blinder",
        name: "Stage White",
        primary: Rgb::new(210, 225, 255),
        secondary: Rgb::new(255, 240, 210),
        accent: Rgb::WHITE,
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BaseScene {
    Off,
    Wave,
    Pulse,
    Laser,
    Horizon,
    Chase,
    Wash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveCue {
    Flash,
    Drop,
    Strobe,
    Blackout,
    LeftHit,
    RightHit,
    Buildup,
    SweepRight,
    SweepLeft,
    Glitch,
}

impl LiveCue {
    pub fn is_one_shot(self) -> bool {
        matches!(self, LiveCue::Drop | LiveCue::SweepRight | LiveCue::SweepLeft)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlaybackSource {
    Live,
    AutoAudio,
    LocalAudio,
    Gsmtc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GsmtcFallback {
    KeepScene,
    Blackout,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceConfig {
    pub ip: String,
    pub zone_count: usize,
    pub blend_segments: bool,
    pub target_fps: u32,
    pub min_packet_gap_ms: u32,
    pub master_dimmer: f32,
    pub strobe_hz: f32,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            ip: "192.168.1.100".to_string(),
            zone_count: 10,
            blend_segments: false,
            target_fps: 35,
            min_packet_gap_ms: 18,
            master_dimmer: 1.0,
            strobe_hz: 12.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredDevice {
    pub ip: String,
    pub sku: String,
    pub device_id: String,
    pub wifi_version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackTelemetry {
    pub source: String,
    pub is_playing: bool,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub active_show_id: Option<String>,
    pub active_show_title: String,
    pub yt_offset_ms: i64,
    pub recording: bool,
    pub overdub: bool,
    pub loop_enabled: bool,
    pub loop_start_ms: u64,
    pub loop_end_ms: u64,
    pub gsmtc_enabled: bool,
    pub gsmtc_fallback: String,
    pub media_title: String,
    pub media_artist: String,
    pub media_source: String,
    pub media_status: String,
    pub media_matched_show_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySnapshot {
    pub connected: bool,
    pub target_ip: String,
    pub actual_pps: f32,
    pub bandwidth_kbps: f32,
    pub skipped_duplicates: u64,
    pub packets_sent: u64,
    pub last_packet_bytes: usize,
    pub render_us: u64,
    pub active_scene: String,
    pub palette_index: usize,
    pub palette_name: String,
    pub blackout_latched: bool,
    pub active_cues: Vec<String>,
    pub zones: Vec<[u8; 3]>,
    pub devices: Vec<DeviceTelemetry>,
    pub playback: PlaybackTelemetry,
    pub auto: AutoTelemetry,
    pub wallpaper: WallpaperStatus,
}

/// Runtime state mutated immediately by UI/keyboard/transport actions and read by the render thread.
pub struct ConsoleState {
    pub config: DeviceConfig,
    pub devices: Vec<StageDevice>,
    pub connected: bool,
    pub scene: BaseScene,
    pub palette_index: usize,
    pub blackout_latched: bool,

    // Momentary held cues (live keyboard / pads)
    pub held_strobe: Option<Instant>,
    pub held_blackout: bool,
    pub held_buildup: Option<Instant>,
    pub held_glitch: Option<Instant>,

    // One-shot / impact triggers with decay timestamps
    pub flash_triggered_at: Option<Instant>,
    pub flash_held: bool,
    pub drop_triggered_at: Option<Instant>,
    pub left_hit_at: Option<Instant>,
    pub left_held: bool,
    pub right_hit_at: Option<Instant>,
    pub right_held: bool,
    pub sweep_right_at: Option<Instant>,
    pub sweep_left_at: Option<Instant>,
    pub sync_test_boom_at: Option<Instant>,

    // Show library & active timeline state
    pub shows: Vec<Show>,
    pub shows_revision: u64,
    pub active_show: Option<Show>,
    pub dirty: bool,
    pub playback_source: PlaybackSource,
    pub recording: bool,
    pub overdub: bool,
    pub rec_open_cues: HashMap<LiveCue, u64>,
    pub next_clip_seq: u64,

    // GSMTC background sync settings & match cache
    pub gsmtc_enabled: bool,
    pub gsmtc_fallback: GsmtcFallback,
    pub last_media_snapshot: MediaSessionSnapshot,
    pub last_matched_show_id: Option<String>,
    pub match_cache_key: (String, String, u64),
    pub gsmtc_force_blackout: bool,

    // Automatic audio-reactive concert mode
    pub auto_config: AutoConfig,

    // Monotonic version counter so sender wakes immediately on state changes
    pub revision: u64,
    pub started_at: Instant,
}

impl ConsoleState {
    #[cfg(test)]
    pub fn new(initial_shows: Vec<Show>) -> Self {
        Self::new_with_devices(initial_shows, vec![StageDevice::primary_default()])
    }

    pub fn new_with_devices(initial_shows: Vec<Show>, initial_devices: Vec<StageDevice>) -> Self {
        let devices = if initial_devices.is_empty() {
            vec![StageDevice::primary_default()]
        } else {
            initial_devices
        };
        let mut st = Self {
            config: DeviceConfig::default(),
            devices,
            connected: false,
            scene: BaseScene::Wave,
            palette_index: 0,
            blackout_latched: false,
            held_strobe: None,
            held_blackout: false,
            held_buildup: None,
            held_glitch: None,
            flash_triggered_at: None,
            flash_held: false,
            drop_triggered_at: None,
            left_hit_at: None,
            left_held: false,
            right_hit_at: None,
            right_held: false,
            sweep_right_at: None,
            sweep_left_at: None,
            sync_test_boom_at: None,
            shows: initial_shows,
            shows_revision: 1,
            active_show: None,
            dirty: false,
            playback_source: PlaybackSource::Live,
            recording: false,
            overdub: true,
            rec_open_cues: HashMap::new(),
            next_clip_seq: 1,
            gsmtc_enabled: true,
            gsmtc_fallback: GsmtcFallback::KeepScene,
            last_media_snapshot: MediaSessionSnapshot::default(),
            last_matched_show_id: None,
            match_cache_key: (String::new(), String::new(), 0),
            gsmtc_force_blackout: false,
            auto_config: AutoConfig::default(),
            revision: 0,
            started_at: Instant::now(),
        };
        st.sync_config_from_primary();
        st
    }

    /// Mirrors the primary device's transport fields into the legacy Live-Tab `DeviceConfig`.
    pub fn sync_config_from_primary(&mut self) {
        if let Some(primary) = self.devices.first() {
            self.config.ip = primary.host.clone();
            self.config.zone_count = primary.zone_count.clamp(1, 300);
            self.config.blend_segments = primary.blend_segments;
            self.config.target_fps = primary.target_fps.clamp(5, 60);
            self.config.min_packet_gap_ms = primary.min_packet_gap_ms.clamp(4, 150);
        }
    }

    /// Pushes Live-Tab quick config edits back into the primary device.
    /// Returns `true` if any primary `StageDevice` field actually changed.
    pub fn sync_primary_from_config(&mut self) -> bool {
        if self.devices.is_empty() {
            self.devices.push(StageDevice::primary_default());
        }
        if let Some(primary) = self.devices.first_mut() {
            let before = primary.clone();
            primary.host = self.config.ip.clone();
            if !primary.kind.is_single_zone() {
                let max_z = if primary.kind == crate::devices::DeviceKind::GoveeDreamView {
                    255
                } else {
                    300
                };
                primary.zone_count = self.config.zone_count.clamp(1, max_z);
            }
            primary.blend_segments = self.config.blend_segments;
            primary.target_fps = self.config.target_fps.clamp(5, 60);
            primary.min_packet_gap_ms = self.config.min_packet_gap_ms.clamp(4, 150);
            return *primary != before;
        }
        false
    }

    pub fn palette(&self) -> Palette {
        PALETTES[self.palette_index % PALETTES.len()]
    }

    pub fn palette_at(index: usize) -> Palette {
        PALETTES[index % PALETTES.len()]
    }

    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn next_id(&mut self, prefix: &str) -> String {
        let seq = self.next_clip_seq;
        self.next_clip_seq = self.next_clip_seq.wrapping_add(1);
        let ts = self.started_at.elapsed().as_millis();
        format!("{}-{}-{}", prefix, ts, seq)
    }

    pub fn sync_active_show_into_library(&mut self) {
        if let Some(ref active) = self.active_show {
            if let Some(existing) = self.shows.iter_mut().find(|s| s.id == active.id) {
                *existing = active.clone();
            } else {
                self.shows.push(active.clone());
            }
            self.shows_revision = self.shows_revision.wrapping_add(1);
        }
    }

    pub fn active_cue_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.flash_held {
            out.push("flash".to_string());
        }
        if self.held_strobe.is_some() {
            out.push("strobe".to_string());
        }
        if self.held_blackout || self.blackout_latched {
            out.push("blackout".to_string());
        }
        if self.held_buildup.is_some() {
            out.push("buildup".to_string());
        }
        if self.held_glitch.is_some() {
            out.push("glitch".to_string());
        }
        if self.left_held {
            out.push("left-hit".to_string());
        }
        if self.right_held {
            out.push("right-hit".to_string());
        }
        out
    }

    pub fn release_all_held(&mut self) {
        self.held_strobe = None;
        self.held_blackout = false;
        self.held_buildup = None;
        self.held_glitch = None;
        self.flash_held = false;
        self.left_held = false;
        self.right_held = false;
        self.bump();
    }

    pub fn media_status_str(status: &MediaPlaybackStatus) -> &'static str {
        match status {
            MediaPlaybackStatus::Playing => "playing",
            MediaPlaybackStatus::Paused => "paused",
            MediaPlaybackStatus::Stopped => "stopped",
        }
    }
}
