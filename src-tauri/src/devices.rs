use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceKind {
    #[default]
    GoveeDreamView,
    GoveeSingle,
    WledDdp,
    OpenRgb,
    ArtNet,
    WizUdp,
}

impl DeviceKind {
    pub fn default_port(self) -> u16 {
        match self {
            DeviceKind::GoveeDreamView | DeviceKind::GoveeSingle => 4003,
            DeviceKind::WledDdp => 4048,
            DeviceKind::OpenRgb => 6742,
            DeviceKind::ArtNet => 6454,
            DeviceKind::WizUdp => 38899,
        }
    }

    pub fn default_fps(self) -> u32 {
        match self {
            DeviceKind::GoveeDreamView => 35,
            DeviceKind::GoveeSingle => 18,
            DeviceKind::WledDdp => 60,
            DeviceKind::OpenRgb => 60,
            DeviceKind::ArtNet => 44,
            DeviceKind::WizUdp => 18,
        }
    }

    pub fn default_min_gap_ms(self) -> u32 {
        match self {
            DeviceKind::GoveeDreamView => 18,
            DeviceKind::GoveeSingle => 40,
            DeviceKind::WledDdp => 8,
            DeviceKind::OpenRgb => 8,
            DeviceKind::ArtNet => 12,
            DeviceKind::WizUdp => 45,
        }
    }

    pub fn is_single_zone(self) -> bool {
        matches!(self, DeviceKind::GoveeSingle | DeviceKind::WizUdp)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceRole {
    #[default]
    Main,
    Laser,
    Blinder,
    Strobe,
    Wash,
    Accent,
    LeftWing,
    RightWing,
}

impl DeviceRole {
    pub const ALL: &'static [DeviceRole] = &[
        DeviceRole::Main,
        DeviceRole::Laser,
        DeviceRole::Blinder,
        DeviceRole::Strobe,
        DeviceRole::Wash,
        DeviceRole::Accent,
        DeviceRole::LeftWing,
        DeviceRole::RightWing,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MotionMode {
    #[default]
    Wave,
    LaserScan,
    PulseVu,
    Sparkle,
    StaticHold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RoleColorMode {
    #[default]
    Palette,
    PureWhite,
    WarmWhite,
    AccentOnly,
    Custom,
}

/// Fully customizable per-device concert behavior profile (seeded from `DeviceRole` presets,
/// tweakable per fixture and persisted in `devices.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RoleProfile {
    pub base_level: f32,
    pub motion_mode: MotionMode,
    pub motion_speed: f32,
    pub sub_react: f32,
    pub snare_react: f32,
    pub hat_react: f32,
    pub drop_react: f32,
    pub boom_react: f32,
    pub only_big_moments: bool,
    pub dim_on_buildup: bool,
    pub allow_strobe: bool,
    pub smooth_wash: bool,
    pub color_mode: RoleColorMode,
    pub custom_color: [u8; 3],
}

impl Default for RoleProfile {
    fn default() -> Self {
        Self::for_role(DeviceRole::Main)
    }
}

impl RoleProfile {
    /// Concert-proven default presets for each `DeviceRole`.
    pub fn for_role(role: DeviceRole) -> Self {
        match role {
            DeviceRole::Main => Self {
                base_level: 0.85,
                motion_mode: MotionMode::Wave,
                motion_speed: 1.0,
                sub_react: 1.0,
                snare_react: 0.90,
                hat_react: 0.55,
                drop_react: 1.0,
                boom_react: 1.0,
                only_big_moments: false,
                dim_on_buildup: false,
                allow_strobe: true,
                smooth_wash: false,
                color_mode: RoleColorMode::Palette,
                custom_color: [0, 212, 255],
            },
            DeviceRole::Laser => Self {
                base_level: 0.12,
                motion_mode: MotionMode::LaserScan,
                motion_speed: 2.1,
                sub_react: 0.30,
                snare_react: 0.95,
                hat_react: 1.0,
                drop_react: 1.0,
                boom_react: 0.65,
                only_big_moments: false,
                dim_on_buildup: false,
                allow_strobe: true,
                smooth_wash: false,
                color_mode: RoleColorMode::AccentOnly,
                custom_color: [0, 255, 110],
            },
            DeviceRole::Blinder => Self {
                base_level: 0.0,
                motion_mode: MotionMode::StaticHold,
                motion_speed: 1.0,
                sub_react: 0.0,
                snare_react: 0.0,
                hat_react: 0.0,
                drop_react: 0.95,
                boom_react: 1.0,
                only_big_moments: true,
                dim_on_buildup: false,
                allow_strobe: false,
                smooth_wash: true,
                color_mode: RoleColorMode::PureWhite,
                custom_color: [255, 255, 255],
            },
            DeviceRole::Strobe => Self {
                base_level: 0.0,
                motion_mode: MotionMode::Sparkle,
                motion_speed: 2.4,
                sub_react: 0.15,
                snare_react: 1.0,
                hat_react: 0.80,
                drop_react: 1.0,
                boom_react: 1.0,
                only_big_moments: false,
                dim_on_buildup: false,
                allow_strobe: true,
                smooth_wash: false,
                color_mode: RoleColorMode::PureWhite,
                custom_color: [255, 255, 255],
            },
            DeviceRole::Wash => Self {
                base_level: 0.90,
                motion_mode: MotionMode::Wave,
                motion_speed: 0.45,
                sub_react: 0.45,
                snare_react: 0.25,
                hat_react: 0.0,
                drop_react: 0.70,
                boom_react: 0.85,
                only_big_moments: false,
                dim_on_buildup: true,
                allow_strobe: false,
                smooth_wash: true,
                color_mode: RoleColorMode::Palette,
                custom_color: [0, 110, 255],
            },
            DeviceRole::Accent => Self {
                base_level: 0.35,
                motion_mode: MotionMode::Sparkle,
                motion_speed: 1.35,
                sub_react: 0.50,
                snare_react: 1.0,
                hat_react: 0.90,
                drop_react: 0.95,
                boom_react: 1.0,
                only_big_moments: false,
                dim_on_buildup: false,
                allow_strobe: true,
                smooth_wash: false,
                color_mode: RoleColorMode::Palette,
                custom_color: [255, 46, 147],
            },
            DeviceRole::LeftWing | DeviceRole::RightWing => Self {
                base_level: 0.65,
                motion_mode: MotionMode::PulseVu,
                motion_speed: 1.0,
                sub_react: 1.0,
                snare_react: 0.85,
                hat_react: 0.45,
                drop_react: 1.0,
                boom_react: 1.0,
                only_big_moments: false,
                dim_on_buildup: false,
                allow_strobe: true,
                smooth_wash: false,
                color_mode: RoleColorMode::Palette,
                custom_color: [0, 212, 255],
            },
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp01 = |v: f32, def: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { def };
        self.base_level = clamp01(self.base_level, 0.8);
        self.motion_speed = if self.motion_speed.is_finite() {
            self.motion_speed.clamp(0.2, 3.0)
        } else {
            1.0
        };
        self.sub_react = clamp01(self.sub_react, 0.8);
        self.snare_react = clamp01(self.snare_react, 0.8);
        self.hat_react = clamp01(self.hat_react, 0.5);
        self.drop_react = clamp01(self.drop_react, 1.0);
        self.boom_react = clamp01(self.boom_react, 1.0);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageDevice {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub kind: DeviceKind,
    pub host: String,
    #[serde(default = "default_govee_port")]
    pub port: u16,
    #[serde(default = "default_zone_count")]
    pub zone_count: usize,
    #[serde(default)]
    pub role: DeviceRole,
    /// Per-device customizable behavior profile. `None` on legacy JSON auto-seeds from `role`.
    #[serde(default)]
    pub role_profile: Option<RoleProfile>,
    /// Horizontal center position on the 2D room stage (0.0 = left, 1.0 = right).
    #[serde(default = "default_half")]
    pub x: f32,
    /// Vertical position on the 2D room stage (0.0 = front/desk, 1.0 = back/ceiling).
    #[serde(default = "default_half")]
    pub y: f32,
    /// Horizontal span width on the stage (1.0 = full width, 0.08 = point lamp).
    #[serde(default = "default_one")]
    pub span_x: f32,
    #[serde(default)]
    pub reversed: bool,
    #[serde(default = "default_one")]
    pub brightness: f32,
    #[serde(default = "default_fps")]
    pub target_fps: u32,
    #[serde(default = "default_gap")]
    pub min_packet_gap_ms: u32,
    /// Per-device latency sync compensation in ms (delay fast USB/WLED devices to match Wi-Fi strips).
    #[serde(default)]
    pub delay_ms: u32,
    /// Govee DreamView segment blending (0x00 crisp vs 0x01 firmware blend).
    #[serde(default)]
    pub blend_segments: bool,
    /// OpenRGB controller index (`None` = broadcast to all OpenRGB controllers).
    #[serde(default)]
    pub openrgb_device_index: Option<u32>,
    /// Optional OpenRGB zone index inside `openrgb_device_index` (`None` = entire controller).
    #[serde(default)]
    pub openrgb_zone_index: Option<u32>,
    /// Art-Net 4 DMX universe (0..=32767).
    #[serde(default)]
    pub artnet_universe: u16,
    /// Art-Net 1-based DMX start channel (1..=512).
    #[serde(default = "default_dmx_channel")]
    pub artnet_start_channel: u16,
}

fn default_true() -> bool {
    true
}
fn default_govee_port() -> u16 {
    4003
}
fn default_zone_count() -> usize {
    10
}
fn default_half() -> f32 {
    0.5
}
fn default_one() -> f32 {
    1.0
}
fn default_fps() -> u32 {
    35
}
fn default_gap() -> u32 {
    18
}
fn default_dmx_channel() -> u16 {
    1
}

impl StageDevice {
    pub const PRIMARY_ID: &'static str = "primary-govee";

    pub fn primary_default() -> Self {
        Self {
            id: Self::PRIMARY_ID.to_string(),
            name: "Primary LED Strip".to_string(),
            enabled: true,
            kind: DeviceKind::GoveeDreamView,
            host: "192.168.1.100".to_string(),
            port: 4003,
            zone_count: 10,
            role: DeviceRole::Main,
            role_profile: Some(RoleProfile::for_role(DeviceRole::Main)),
            x: 0.5,
            y: 0.5,
            span_x: 1.0,
            reversed: false,
            brightness: 1.0,
            target_fps: 35,
            min_packet_gap_ms: 18,
            delay_ms: 0,
            blend_segments: false,
            openrgb_device_index: None,
            openrgb_zone_index: None,
            artnet_universe: 0,
            artnet_start_channel: 1,
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.id = sanitize_device_id(&self.id);
        if self.id.is_empty() {
            self.id = "device-1".to_string();
        }
        self.name = self.name.trim().to_string();
        if self.name.is_empty() {
            self.name = format!("{:?}", self.kind);
        }
        self.host = self.host.trim().to_string();
        if self.port == 0 {
            self.port = self.kind.default_port();
        }
        self.zone_count = if self.kind.is_single_zone() {
            1
        } else if self.kind == DeviceKind::GoveeDreamView {
            self.zone_count.clamp(1, 255)
        } else {
            self.zone_count.clamp(1, 300)
        };
        self.x = if self.x.is_finite() {
            self.x.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.y = if self.y.is_finite() {
            self.y.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.span_x = if self.span_x.is_finite() {
            if self.zone_count <= 1 {
                self.span_x.clamp(0.0, 0.25)
            } else {
                self.span_x.clamp(0.05, 1.0)
            }
        } else {
            0.5
        };
        self.brightness = if self.brightness.is_finite() {
            self.brightness.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.target_fps = if self.target_fps == 0 {
            self.kind.default_fps()
        } else {
            self.target_fps.clamp(5, 60)
        };
        self.min_packet_gap_ms = if self.min_packet_gap_ms == 0 {
            self.kind.default_min_gap_ms()
        } else {
            self.min_packet_gap_ms.clamp(4, 150)
        };
        self.delay_ms = self.delay_ms.clamp(0, 250);
        if self.kind != DeviceKind::OpenRgb {
            self.openrgb_device_index = None;
            self.openrgb_zone_index = None;
        } else if self.openrgb_device_index.is_none() {
            self.openrgb_zone_index = None;
        }
        self.artnet_universe = self.artnet_universe.min(32767);
        // Max valid 1-based start channel for a 3-channel RGB fixture is 510 (ch 510, 511, 512)
        self.artnet_start_channel = self.artnet_start_channel.clamp(1, 510);
        self.role_profile = Some(
            self.role_profile
                .take()
                .unwrap_or_else(|| RoleProfile::for_role(self.role))
                .sanitized(),
        );
        self
    }

    pub fn effective_profile(&self) -> RoleProfile {
        self.role_profile
            .clone()
            .unwrap_or_else(|| RoleProfile::for_role(self.role))
            .sanitized()
    }

    /// Signature of transport connection parameters that require rebuilding the underlying driver.
    pub fn driver_signature(&self) -> DriverSignature {
        (
            self.kind,
            self.host.clone(),
            self.port,
            self.blend_segments,
            self.openrgb_device_index,
            self.openrgb_zone_index,
            self.artnet_universe,
            self.artnet_start_channel,
        )
    }

    /// Computes normalized stage X coordinates (`0.0..=1.0`) for each LED zone of this device.
    /// Preserves `span_x` cleanly near stage edges without asymmetric shrinking.
    pub fn stage_coords(&self) -> Vec<f32> {
        let count = self.zone_count.max(1);
        if count == 1 {
            return vec![self.x.clamp(0.0, 1.0)];
        }
        let span = self.span_x.clamp(0.05, 1.0);
        let left = (self.x - span * 0.5).clamp(0.0, 1.0 - span);
        let right = left + span;
        (0..count)
            .map(|i| {
                let mut t = i as f32 / (count - 1) as f32;
                if self.reversed {
                    t = 1.0 - t;
                }
                left + t * (right - left)
            })
            .collect()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceTelemetry {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub kind: DeviceKind,
    pub role: DeviceRole,
    pub connected: bool,
    pub host: String,
    pub port: u16,
    pub zone_count: usize,
    pub x: f32,
    pub y: f32,
    pub span_x: f32,
    pub reversed: bool,
    pub delay_ms: u32,
    pub actual_pps: f32,
    pub bandwidth_kbps: f32,
    pub packets_sent: u64,
    pub skipped_duplicates: u64,
    pub last_error: Option<String>,
    pub preview_zones: Vec<[u8; 3]>,
}

pub type DriverSignature = (
    DeviceKind,
    String,
    u16,
    bool,
    Option<u32>,
    Option<u32>,
    u16,
    u16,
);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbZoneInfo {
    pub index: u32,
    pub name: String,
    pub led_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRgbControllerInfo {
    pub index: u32,
    pub name: String,
    pub device_type: String,
    pub led_count: usize,
    pub has_direct_mode: bool,
    pub zones: Vec<OpenRgbZoneInfo>,
}

pub fn sanitize_device_id(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars() {
        if out.len() >= 64 {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if ch.is_whitespace() && !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').to_string()
}

/// Downsamples an arbitrary number of zones to at most `max_points` RGB triples for light UI telemetry.
pub fn downsample_preview(zones: &[[u8; 3]], max_points: usize) -> Vec<[u8; 3]> {
    if zones.len() <= max_points || max_points == 0 {
        return zones.to_vec();
    }
    let mut out = Vec::with_capacity(max_points);
    for i in 0..max_points {
        let start = (i * zones.len()) / max_points;
        let end = (((i + 1) * zones.len()) / max_points).max(start + 1).min(zones.len());
        let mut r = 0u32;
        let mut g = 0u32;
        let mut b = 0u32;
        let n = (end - start) as u32;
        for px in &zones[start..end] {
            r += px[0] as u32;
            g += px[1] as u32;
            b += px[2] as u32;
        }
        out.push([(r / n) as u8, (g / n) as u8, (b / n) as u8]);
    }
    out
}

pub struct DeviceStore {
    file_path: PathBuf,
    write_lock: Mutex<()>,
    latest_saved_seq: AtomicU64,
    next_seq: AtomicU64,
}

impl DeviceStore {
    pub fn new(file_path: PathBuf) -> Self {
        if let Some(parent) = file_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        Self {
            file_path,
            write_lock: Mutex::new(()),
            latest_saved_seq: AtomicU64::new(0),
            next_seq: AtomicU64::new(1),
        }
    }

    pub fn next_save_seq(&self) -> u64 {
        self.next_seq.fetch_add(1, Ordering::SeqCst)
    }

    pub fn default_path() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join("OpenStageRGB")
                .join("devices.json");
        }
        PathBuf::from("devices.json")
    }

    pub fn load_all(&self) -> Vec<StageDevice> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        // Parse element-by-element so a single hand-corrupted entry never wipes other saved devices
        let loaded: Vec<StageDevice> = fs::read_to_string(&self.file_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<Vec<serde_json::Value>>(&txt).ok())
            .map(|vals| {
                vals.into_iter()
                    .filter_map(|v| serde_json::from_value::<StageDevice>(v).ok())
                    .collect()
            })
            .unwrap_or_default();

        let mut clean: Vec<StageDevice> = loaded
            .into_iter()
            .map(StageDevice::sanitized)
            .collect();

        // Deduplicate IDs if user hand-edited JSON
        let mut seen = std::collections::HashSet::new();
        clean.retain(|d| seen.insert(d.id.clone()));

        if clean.is_empty() {
            clean.push(StageDevice::primary_default());
        }
        clean
    }

    /// Serialized, version-checked atomic save so concurrent slider/inspector writes never corrupt
    /// `devices.json` or overwrite newer state with an older snapshot.
    pub fn save_versioned(&self, seq: u64, devices: &[StageDevice]) -> Result<(), String> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if seq < self.latest_saved_seq.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Ordner-Fehler: {}", e))?;
        }
        let json = serde_json::to_string_pretty(devices)
            .map_err(|e| format!("Geräte-Serialisierung fehlgeschlagen: {}", e))?;
        let tmp = tmp_path_for(&self.file_path, seq);
        fs::write(&tmp, json).map_err(|e| format!("Schreibfehler: {}", e))?;
        fs::rename(&tmp, &self.file_path)
            .or_else(|_| {
                let _ = fs::remove_file(&self.file_path);
                fs::rename(&tmp, &self.file_path)
            })
            .map_err(|e| {
                let _ = fs::remove_file(&tmp);
                format!("Speicherfehler: {}", e)
            })?;
        self.latest_saved_seq.store(seq, Ordering::Release);
        Ok(())
    }
}

fn tmp_path_for(path: &Path, seq: u64) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(format!(".{}.tmp", seq));
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_default_spans_full_stage_linearly() {
        let dev = StageDevice::primary_default();
        let coords = dev.stage_coords();
        assert_eq!(coords.len(), 10);
        assert!((coords[0] - 0.0).abs() < 1e-5);
        assert!((coords[9] - 1.0).abs() < 1e-5);
        assert!((coords[4] - 4.0 / 9.0).abs() < 1e-5);
    }

    #[test]
    fn reversed_partial_span_maps_right_to_left() {
        let mut dev = StageDevice::primary_default();
        dev.zone_count = 5;
        dev.x = 0.7;
        dev.span_x = 0.4; // 0.5 .. 0.9
        dev.reversed = true;
        let coords = dev.stage_coords();
        assert!((coords[0] - 0.9).abs() < 1e-5);
        assert!((coords[4] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn edge_position_preserves_full_span_width() {
        let mut dev = StageDevice::primary_default();
        dev.zone_count = 5;
        dev.x = 0.05;
        dev.span_x = 0.6;
        let coords = dev.stage_coords();
        assert!((coords[0] - 0.0).abs() < 1e-5);
        assert!((coords[4] - 0.6).abs() < 1e-5);
    }

    #[test]
    fn legacy_device_json_without_role_profile_auto_seeds_from_role() {
        let legacy_json = r#"{
            "id": "ceil-1",
            "name": "Deckenlampe",
            "enabled": true,
            "kind": "wiz-udp",
            "host": "192.168.1.95",
            "port": 38899,
            "zoneCount": 1,
            "role": "blinder"
        }"#;
        let parsed: StageDevice = serde_json::from_str(legacy_json).unwrap();
        let clean = parsed.sanitized();
        let prof = clean.effective_profile();
        assert!(prof.only_big_moments);
        assert_eq!(prof.base_level, 0.0);
        assert_eq!(prof.color_mode, RoleColorMode::PureWhite);
    }

    #[test]
    fn partial_role_profile_deserializes_with_defaults() {
        let partial_json = r#"{
            "id": "laser-2",
            "name": "Laser Bar",
            "host": "192.168.1.90",
            "role": "laser",
            "roleProfile": {
                "motionMode": "laser-scan",
                "customColor": [0, 255, 0]
            }
        }"#;
        let parsed: StageDevice = serde_json::from_str(partial_json).unwrap();
        let prof = parsed.sanitized().effective_profile();
        assert_eq!(prof.motion_mode, MotionMode::LaserScan);
        assert_eq!(prof.custom_color, [0, 255, 0]);
        assert!(prof.motion_speed >= 0.2);
    }

    #[test]
    fn downsample_caps_preview_size() {
        let zones: Vec<[u8; 3]> = (0..120).map(|i| [i as u8, 100, 200]).collect();
        let preview = downsample_preview(&zones, 20);
        assert_eq!(preview.len(), 20);
    }
}
