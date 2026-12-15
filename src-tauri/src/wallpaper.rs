use crate::auto_mode::{smooth_calm_factor, MusicalPhase};
use crate::state::{Palette, Rgb, PALETTES};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WallpaperStyle {
    #[default]
    ConcertStage,
    NeonHorizon,
    AuroraRibbon,
    SpectrumBeams,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WallpaperConfig {
    pub enabled: bool,
    pub style: WallpaperStyle,
    pub brightness: f32,
    pub fps: u32,
    pub react_to_boom: bool,
    pub pause_on_fullscreen: bool,
    pub span_all_monitors: bool,
    pub oled_safe: bool,
}

impl Default for WallpaperConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: WallpaperStyle::ConcertStage,
            brightness: 0.60,
            fps: 30,
            react_to_boom: true,
            pause_on_fullscreen: true,
            span_all_monitors: true,
            oled_safe: true,
        }
    }
}

impl WallpaperConfig {
    pub fn sanitized(mut self) -> Self {
        self.brightness = if self.brightness.is_finite() {
            self.brightness.clamp(0.10, 1.0)
        } else {
            0.60
        };
        self.fps = self.fps.clamp(15, 60);
        self
    }
}

/// Smooth, non-repeating multi-axis drift & luminance envelope for 100% OLED burn-in protection.
/// Computed in `f64` so long uptimes (days/weeks) never suffer float precision loss or wrap jumps.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OledMotion {
    pub drift_x: f32,
    pub drift_y: f32,
    pub sun_dx: f32,
    pub grid_x_shift: f32,
    pub col_shift: f32,
    pub seg_shift: f32,
    pub star_shift_x: f32,
    pub star_shift_y: f32,
    pub beam_drift: [f32; 6],
    pub fade: f32,
    pub oled_safe: bool,
}

impl OledMotion {
    pub fn compute(elapsed_s: f64, fade: f32, oled_safe: bool) -> Self {
        let f = if oled_safe { fade.clamp(0.0, 1.0) } else { 1.0 };
        if !oled_safe {
            return Self {
                drift_x: 0.0,
                drift_y: 0.0,
                sun_dx: 0.0,
                grid_x_shift: 0.0,
                col_shift: 0.0,
                seg_shift: 0.0,
                star_shift_x: 0.0,
                star_shift_y: 0.0,
                beam_drift: [0.0; 6],
                fade: f,
                oled_safe: false,
            };
        }
        let t = elapsed_s.max(0.0);
        let drift_x = ((t * 0.073).sin() * 0.020 + (t * 0.031).cos() * 0.012) as f32;
        let drift_y = ((t * 0.059).cos() * 0.024 + (t * 0.023).sin() * 0.014) as f32;
        let sun_dx = ((t * 0.047).sin() * 0.11 + (t * 0.019).cos() * 0.04) as f32;
        let grid_x_shift = ((t * 0.067).sin() * 3.0 + (t * 0.029).cos() * 1.6) as f32;
        let col_shift = ((t * 0.083).sin() * 2.2 + (t * 0.037).cos() * 1.1) as f32;
        let seg_shift = ((t * 0.097).cos() * 2.4 + (t * 0.041).sin() * 1.2) as f32;
        let star_shift_x = ((t * 0.033).sin() * 4.0 + (t * 0.013).cos() * 2.5) as f32;
        let star_shift_y = ((t * 0.027).cos() * 3.0 + (t * 0.011).sin() * 1.8) as f32;
        let mut beam_drift = [0.0f32; 6];
        for (i, slot) in beam_drift.iter_mut().enumerate() {
            let fi = i as f64;
            *slot = ((t * (0.071 + fi * 0.013) + fi * 1.17).sin() * 0.085
                + (t * (0.029 + fi * 0.007) + fi * 0.73).cos() * 0.025) as f32;
        }
        Self {
            drift_x,
            drift_y,
            sun_dx,
            grid_x_shift,
            col_shift,
            seg_shift,
            star_shift_x,
            star_shift_y,
            beam_drift,
            fade: f,
            oled_safe: true,
        }
    }
}

/// Returns true when the live frame has zero audio/cue activity so OLED sleep can gently
/// fade the desktop to pure `#000000` black.
pub fn is_frame_oled_silent(frame: &WallpaperFrame) -> bool {
    frame.phase == MusicalPhase::Silence
        && frame.sub_level < 0.015
        && frame.low_mid_level < 0.015
        && frame.snare_level < 0.015
        && frame.hat_level < 0.015
        && frame.flash_env < 0.01
        && frame.buildup_tension < 0.02
        && frame.drop_age_s.is_none()
        && frame.boom_age_s.is_none()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
    /// Horizontal start on the continuous 0.0..1.0 multi-monitor stage (no mirroring!).
    pub u_start: f32,
    /// Horizontal end on the continuous 0.0..1.0 multi-monitor stage (no mirroring!).
    pub u_end: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperStatus {
    pub enabled: bool,
    pub active: bool,
    pub paused_fullscreen: bool,
    pub oled_sleeping: bool,
    pub backend_mode: String,
    pub virtual_width: i32,
    pub virtual_height: i32,
    pub monitors: Vec<MonitorInfo>,
    pub error: Option<String>,
}

/// Live stage + audio state pushed from `openstagergb-render-loop` to the wallpaper thread.
#[derive(Debug, Clone)]
pub struct WallpaperFrame {
    pub stage_zones: [Rgb; 64],
    pub palette: Palette,
    pub blackout: bool,
    pub flash_env: f32,
    pub sub_level: f32,
    pub low_mid_level: f32,
    pub snare_level: f32,
    pub hat_level: f32,
    pub buildup_tension: f32,
    pub kick_env: f32,
    pub snare_env: f32,
    pub hat_env: f32,
    pub drop_age_s: Option<f32>,
    pub boom_age_s: Option<f32>,
    pub phase: MusicalPhase,
    pub kick_count: u64,
    pub snare_count: u64,
    pub smoothness: f32,
    pub rave_intensity: f32,
    pub kick_roll_env: f32,
    pub manual_drop: bool,
    pub manual_boom: bool,
}

impl Default for WallpaperFrame {
    fn default() -> Self {
        Self {
            stage_zones: [Rgb::BLACK; 64],
            palette: PALETTES[0],
            blackout: false,
            flash_env: 0.0,
            sub_level: 0.0,
            low_mid_level: 0.0,
            snare_level: 0.0,
            hat_level: 0.0,
            buildup_tension: 0.0,
            kick_env: 0.0,
            snare_env: 0.0,
            hat_env: 0.0,
            drop_age_s: None,
            boom_age_s: None,
            phase: MusicalPhase::Silence,
            kick_count: 0,
            snare_count: 0,
            smoothness: 0.0,
            rave_intensity: 0.0,
            kick_roll_env: 0.0,
            manual_drop: false,
            manual_boom: false,
        }
    }
}

/// Reusable scratch buffers for zero-allocation per-frame rendering.
#[derive(Default)]
pub struct WallpaperScratch {
    strip_rgb: Vec<(f32, f32, f32)>,
    col_heights: Vec<(f32, f32)>,
    col_v_bounds: Vec<(f32, f32)>,
}

// ---------------------------------------------------------------------------
// Atomic Persisted Config Store
// ---------------------------------------------------------------------------

pub struct WallpaperStore {
    file_path: PathBuf,
    write_lock: Mutex<()>,
    latest_saved_seq: AtomicU64,
    next_seq: AtomicU64,
}

impl WallpaperStore {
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

    pub fn default_path() -> PathBuf {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            return PathBuf::from(local)
                .join("OpenStageRGB")
                .join("wallpaper.json");
        }
        PathBuf::from("wallpaper.json")
    }

    pub fn next_save_seq(&self) -> u64 {
        self.next_seq.fetch_add(1, Ordering::SeqCst)
    }

    pub fn load(&self) -> WallpaperConfig {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        fs::read_to_string(&self.file_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<WallpaperConfig>(&txt).ok())
            .unwrap_or_default()
            .sanitized()
    }

    pub fn save_versioned(&self, seq: u64, cfg: &WallpaperConfig) -> Result<(), String> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if seq < self.latest_saved_seq.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Ordner-Fehler: {}", e))?;
        }
        let json = serde_json::to_string_pretty(cfg)
            .map_err(|e| format!("Wallpaper-Config Fehler: {}", e))?;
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

// ---------------------------------------------------------------------------
// Geometry Helpers (Pure Rust, Unit-Testable)
// ---------------------------------------------------------------------------

/// Computes a fast internal render buffer size preserving the virtual desktop aspect ratio
/// while capping total pixels for smooth low-CPU rendering across 1..4 monitors.
pub fn compute_buffer_dims(virt_w: i32, virt_h: i32) -> (usize, usize) {
    let vw = virt_w.max(320) as f32;
    let vh = virt_h.max(200) as f32;
    let aspect = (vw / vh).clamp(0.5, 6.0);
    let target_h = if aspect > 2.6 { 116.0 } else { 148.0 };
    let mut bw = (target_h * aspect).round() as usize;
    let mut bh = target_h.round() as usize;
    if bw > 500 {
        let scale = 500.0 / bw as f32;
        bw = 500;
        bh = ((bh as f32) * scale).round().max(72.0) as usize;
    }
    (bw.clamp(160, 500), bh.clamp(72, 210))
}

/// Assigns each monitor its exact horizontal `0.0..=1.0` slice of the spanning multi-monitor stage
/// so effects flow continuously across displays without mirroring.
pub fn compute_monitor_stage_slices(
    monitors: &mut [MonitorInfo],
    span_all: bool,
) -> (i32, i32, i32, i32) {
    if monitors.is_empty() {
        return (0, 0, 1920, 1080);
    }
    if !span_all {
        let primary_idx = monitors.iter().position(|m| m.is_primary).unwrap_or(0);
        for (i, m) in monitors.iter_mut().enumerate() {
            if i == primary_idx {
                m.u_start = 0.0;
                m.u_end = 1.0;
            } else {
                m.u_start = 0.0;
                m.u_end = 0.0;
            }
        }
        let p = &monitors[primary_idx];
        return (p.x, p.y, p.width.max(1), p.height.max(1));
    }

    let min_x = monitors.iter().map(|m| m.x).min().unwrap_or(0);
    let min_y = monitors.iter().map(|m| m.y).min().unwrap_or(0);
    let max_x = monitors.iter().map(|m| m.x + m.width).max().unwrap_or(1920);
    let max_y = monitors.iter().map(|m| m.y + m.height).max().unwrap_or(1080);
    let total_w = (max_x - min_x).max(1);
    let total_h = (max_y - min_y).max(1);

    for m in monitors.iter_mut() {
        m.u_start = (((m.x - min_x) as f32 / total_w as f32) * 100.0).round() / 100.0;
        m.u_end = (((m.x + m.width - min_x) as f32 / total_w as f32) * 100.0).round() / 100.0;
    }
    (min_x, min_y, total_w, total_h)
}

#[cfg(windows)]
fn monitors_geometry_sig(monitors: &[MonitorInfo]) -> Vec<(i32, i32, i32, i32, bool)> {
    monitors
        .iter()
        .map(|m| (m.x, m.y, m.width, m.height, m.is_primary))
        .collect()
}

// ---------------------------------------------------------------------------
// Multi-Monitor Concert Visual Renderer (BGRA32 Top-Down Buffer)
// ---------------------------------------------------------------------------

#[inline]
fn sample_stage_zone(zones: &[Rgb; 64], u: f32) -> (f32, f32, f32) {
    let pos = u.clamp(0.0, 1.0) * 63.0;
    let lo = (pos.floor() as usize).min(63);
    let hi = (lo + 1).min(63);
    let frac = pos - lo as f32;
    let a = zones[lo];
    let b = zones[hi];
    (
        (a.r as f32 + (b.r as f32 - a.r as f32) * frac) / 255.0,
        (a.g as f32 + (b.g as f32 - a.g as f32) * frac) / 255.0,
        (a.b as f32 + (b.b as f32 - a.b as f32) * frac) / 255.0,
    )
}

#[inline]
fn rgb_f32(c: Rgb) -> (f32, f32, f32) {
    (c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0)
}

#[inline]
fn add_scaled(dst: (f32, f32, f32), col: (f32, f32, f32), s: f32) -> (f32, f32, f32) {
    (
        (dst.0 + col.0 * s).min(1.0),
        (dst.1 + col.1 * s).min(1.0),
        (dst.2 + col.2 * s).min(1.0),
    )
}

/// Renders a full continuous multi-monitor frame (`u ∈ [0.0..1.0]` across ALL screens, with
/// per-monitor vertical normalization `v_mon ∈ [0.0..1.0]` so mixed-resolution/height screens
/// never clip horizons or spectrum bars!) into a BGRA32 byte buffer (`buf.len() == bw * bh * 4`).
#[allow(clippy::too_many_arguments)]
pub fn render_wallpaper_buffer(
    frame: &WallpaperFrame,
    cfg: &WallpaperConfig,
    continuous_phase: f32,
    oled: OledMotion,
    virt_rect: (i32, i32, i32, i32),
    monitors: &[MonitorInfo],
    bw: usize,
    bh: usize,
    scratch: &mut WallpaperScratch,
    buf: &mut Vec<u8>,
) {
    let needed = bw.saturating_mul(bh).saturating_mul(4);
    if buf.len() != needed {
        buf.resize(needed, 0);
    }

    if frame.blackout || (oled.oled_safe && oled.fade <= 0.001) {
        for chunk in buf.chunks_exact_mut(4) {
            chunk[0] = 0;
            chunk[1] = 0;
            chunk[2] = 0;
            chunk[3] = 255;
        }
        return;
    }

    let bri = cfg.brightness.clamp(0.10, 1.0) * if oled.oled_safe { oled.fade.clamp(0.0, 1.0) } else { 1.0 };
    let pal_pri = rgb_f32(frame.palette.primary);
    let pal_sec = rgb_f32(frame.palette.secondary);
    let pal_acc = rgb_f32(frame.palette.accent);

    let inv_w = 1.0 / (bw.saturating_sub(1).max(1) as f32);
    let inv_h = 1.0 / (bh.saturating_sub(1).max(1) as f32);

    // Precompute horizontal stage color strip + per-column monitor vertical bounds ONCE per frame
    scratch.strip_rgb.clear();
    scratch.col_v_bounds.clear();
    let (vx, vy, vw, vh) = (
        virt_rect.0 as f32,
        virt_rect.1 as f32,
        virt_rect.2.max(1) as f32,
        virt_rect.3.max(1) as f32,
    );
    for x in 0..bw {
        let u = x as f32 * inv_w;
        scratch.strip_rgb.push(sample_stage_zone(&frame.stage_zones, u));

        // Find the monitor owning this horizontal column so mixed-height setups (e.g. 4K + 1080p)
        // normalize vertical v_mon ∈ [0..1] per screen without clipping horizons or spectrum bars!
        let world_x = vx + u * vw;
        let mut v_top = 0.0f32;
        let mut v_bot = 1.0f32;
        for m in monitors {
            let mx0 = m.x as f32;
            let mx1 = (m.x + m.width) as f32;
            if world_x >= mx0 - 0.5 && world_x <= mx1 + 0.5 {
                v_top = ((m.y as f32 - vy) / vh).clamp(0.0, 0.99);
                v_bot = (((m.y + m.height) as f32 - vy) / vh).clamp(v_top + 0.01, 1.0);
                break;
            }
        }
        scratch.col_v_bounds.push((v_top, v_bot));
    }

    let t = continuous_phase;
    let calm = smooth_calm_factor(frame.smoothness);
    let rave = (frame.rave_intensity.clamp(0.0, 1.0)) * (1.0 - calm);
    let kick_roll = (frame.kick_roll_env.clamp(0.0, 1.0)) * (1.0 - calm);
    let beat_in_bar = frame.kick_count % 4;
    let sub = frame.sub_level.clamp(0.0, 1.0);
    let low_mid = frame.low_mid_level.clamp(0.0, 1.0);
    let snare = frame.snare_level.clamp(0.0, 1.0) * (1.0 - calm * 0.65);
    let hat = frame.hat_level.clamp(0.0, 1.0) * (1.0 - calm * 0.65);
    let kick_e = frame.kick_env.clamp(0.0, 1.0) * (1.0 - calm * 0.55);
    let snare_e = frame.snare_env.clamp(0.0, 1.0) * (1.0 - calm * 0.80);
    let hat_e = frame.hat_env.clamp(0.0, 1.0) * (1.0 - calm * 0.75);
    let flash_e = frame.flash_env.clamp(0.0, 1.0);
    let tension = frame.buildup_tension.clamp(0.0, 1.0) * (1.0 - calm * 0.70);

    // Volumetric arena laser beam parameters (gliding origins in OLED-safe mode prevent top-edge hotspots!)
    let kick_nudge = (frame.kick_count.wrapping_mul(3) % 7) as f32 * (0.14 + rave * 0.10) * (1.0 - calm);
    let beam_origins: [f32; 4] = [
        (0.16 + oled.beam_drift[0]).clamp(0.04, 0.96),
        (0.39 + oled.beam_drift[1]).clamp(0.04, 0.96),
        (0.61 + oled.beam_drift[2]).clamp(0.04, 0.96),
        (0.84 + oled.beam_drift[3]).clamp(0.04, 0.96),
    ];
    let beam_slopes: [f32; 4] = [
        (t * 0.95 + kick_nudge).sin() * (0.42 + rave * 0.14),
        (t * -1.25 + 1.1).sin() * (0.46 + rave * 0.14),
        (t * 1.15 + 2.3).sin() * (0.46 + rave * 0.14),
        (t * -0.90 + kick_nudge + 3.4).sin() * (0.42 + rave * 0.14),
    ];
    let phase_boost = match frame.phase {
        MusicalPhase::Drop => 1.35 + rave * 0.25,
        MusicalPhase::Chill | MusicalPhase::Silence => 0.65,
        _ => 1.0 + rave * 0.15,
    };
    let snare_parity = (frame.snare_count % 2) as usize;
    let laser_intensity =
        (((0.30 + hat_e * 0.65 + snare_e * 0.55 + sub * 0.30 + kick_roll * 0.45) * phase_boost)
            * (1.0 - calm * 0.42))
            .clamp(0.18, 1.50);

    // Expanding Drop shockwave ring across entire virtual desktop (manual Drop bypasses smooth calm!)
    let drop_calm = if frame.manual_drop { 0.0 } else { calm };
    let (drop_rad, drop_env) = match frame.drop_age_s {
        Some(dt) if dt >= 0.0 && dt < 0.95 => {
            (dt * 1.35, (-dt * 3.4).exp() * (1.0 - drop_calm * 0.58))
        }
        _ => (0.0, 0.0),
    };

    // BUUM! flash envelope (manual Test BUUM! bypasses smooth calm; ABL-capped in OLED-safe mode)
    let boom_calm = if frame.manual_boom { 0.0 } else { calm };
    let boom_env = if cfg.react_to_boom {
        match frame.boom_age_s {
            Some(dt) if dt >= 0.0 && dt < 0.42 => {
                let raw = if dt < 0.085 {
                    1.0
                } else {
                    (-(dt - 0.085) * 9.5).exp().clamp(0.0, 1.0)
                };
                raw * (1.0 - boom_calm * 0.85)
            }
            _ => 0.0,
        }
    } else {
        0.0
    };

    // Precompute SpectrumBeams column heights once per frame (reusing scratch buffer)
    scratch.col_heights.clear();
    if cfg.style == WallpaperStyle::SpectrumBeams {
        let num_cols = 40.0f32;
        for x in 0..bw {
            let u = x as f32 * inv_w;
            let col_pos = u * num_cols + oled.col_shift;
            let c_idx = col_pos.floor();
            let frac = col_pos.rem_euclid(1.0);
            let in_bar = if frac > 0.14 && frac < 0.86 { 1.0 } else { if oled.oled_safe { 0.0 } else { 0.15 } };
            let bar_u = ((c_idx + 0.5 - oled.col_shift) / num_cols).clamp(0.0, 1.0);
            let st = sample_stage_zone(&frame.stage_zones, bar_u);
            let lum = st.0.max(st.1).max(st.2);
            let wave = ((c_idx * 0.42 - t * 2.1).sin() * 0.5 + 0.5) * 0.30;
            let dist_c = (bar_u - 0.5).abs() * 2.0;
            let band = if dist_c < 0.35 {
                sub * 0.72 + kick_e * 0.35
            } else if dist_c < 0.70 {
                low_mid * 0.60 + snare * 0.45 + snare_e * 0.25
            } else {
                hat * 0.65 + hat_e * 0.45 + snare * 0.25
            };
            let min_h = if oled.oled_safe { 0.02 } else { 0.10 };
            let h = ((min_h + lum * 0.45 + band * 0.55 + wave * (0.24 + band * 0.14)) * in_bar)
                .clamp(if oled.oled_safe { 0.0 } else { 0.04 }, 0.94);
            scratch.col_heights.push((h, in_bar));
        }
    }

    for y in 0..bh {
        let v_global = y as f32 * inv_h;
        let row_offset = y * bw * 4;

        for x in 0..bw {
            let u = x as f32 * inv_w;
            let (v_top, v_bot) = scratch.col_v_bounds[x];
            let v = ((v_global - v_top) / (v_bot - v_top).max(0.01)).clamp(0.0, 1.0);
            let st = scratch.strip_rgb[x];

            let mut col = match cfg.style {
                WallpaperStyle::ConcertStage => {
                    let mut c = if oled.oled_safe {
                        // True OLED #000000 background: only gently undulating floor haze glows
                        let floor_y = 0.88 + (u * TAU * 1.3 - t * 0.45).sin() * 0.04 + oled.drift_y;
                        let floor_band = (1.0 - (v - floor_y).abs() * 4.5).clamp(0.0, 1.0);
                        let glow = floor_band * floor_band * (0.18 + sub * 0.50 + kick_e * 0.38);
                        (st.0 * glow, st.1 * glow, st.2 * glow)
                    } else {
                        let haze_v = 0.22 + 0.55 * v * v;
                        let base = (
                            0.015 + st.0 * haze_v * 0.68,
                            0.020 + st.1 * haze_v * 0.68,
                            0.035 + st.2 * haze_v * 0.68,
                        );
                        let bottom_glow = (v * v * v) * (0.25 + sub * 0.55 + kick_e * 0.45);
                        add_scaled(base, st, bottom_glow)
                    };

                    let v_beam = if oled.oled_safe { v + 0.14 } else { v };
                    let edge_fade = if oled.oled_safe {
                        (v / 0.08).clamp(0.0, 1.0) * ((1.0 - v) / 0.06).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let top_fade = (1.0 - v * 0.55).clamp(0.2, 1.0) * edge_fade;
                    for b_idx in 0..4 {
                        let beam_x = beam_origins[b_idx] + beam_slopes[b_idx] * v_beam;
                        let dist = (u - beam_x).abs();
                        let width = 0.009 + v_beam * 0.022;
                        if dist < width {
                            let core = 1.0 - dist / width;
                            let glow = core * core * top_fade * laser_intensity;
                            let bcol = if (b_idx + snare_parity) % 2 == 0 {
                                pal_sec
                            } else {
                                pal_acc
                            };
                            c = add_scaled(c, bcol, glow * 0.72);
                        }
                    }

                    if tension > 0.08 {
                        let dc = (u - 0.5).abs() * 2.0;
                        let edge_pull =
                            (1.0 - (dc - (1.0 - tension * 0.8)).abs() * 3.5).clamp(0.0, 1.0);
                        c = add_scaled(c, pal_acc, edge_pull * tension * 0.65);
                    }

                    if drop_env > 0.02 {
                        let dx = (u - 0.5) * 1.8;
                        let dy = (v - 0.52) * 1.0;
                        let r = (dx * dx + dy * dy).sqrt();
                        let ring = (1.0 - (r - drop_rad).abs() * 6.5).clamp(0.0, 1.0);
                        if ring > 0.01 {
                            c = add_scaled(c, (1.0, 1.0, 1.0), ring * drop_env * 0.95);
                        }
                    }

                    // Hardstyle Overdrive: kick-synced bar-downbeat pulse ring + alternating L/R edge slams!
                    if rave > 0.25 && (kick_e > 0.08 || kick_roll > 0.15) {
                        if beat_in_bar == 0 && kick_e > 0.08 {
                            let krad = (1.0 - kick_e) * 1.15;
                            let dx = (u - 0.5) * 1.8;
                            let dy = (v - 0.52) * 1.0;
                            let r = (dx * dx + dy * dy).sqrt();
                            let kring = (1.0 - (r - krad).abs() * 7.5).clamp(0.0, 1.0);
                            c = add_scaled(c, pal_acc, kring * kick_e * rave * 0.85);
                        } else if (beat_in_bar == 1 || beat_in_bar == 3) && kick_e > 0.10 {
                            let side_dist = if beat_in_bar == 1 { u } else { 1.0 - u };
                            let slam = (1.0 - side_dist * 3.8).clamp(0.0, 1.0).powf(2.0);
                            c = add_scaled(c, pal_sec, slam * kick_e * rave * 0.65);
                        }
                    }
                    c
                }

                WallpaperStyle::NeonHorizon => {
                    let horizon_y = if oled.oled_safe {
                        (0.52 + oled.drift_y * 2.2 + (u * 4.2 + t * 0.18).sin() * 0.015)
                            .clamp(0.36, 0.66)
                    } else {
                        0.55f32
                    };
                    if v <= horizon_y {
                        let near_h = (v / horizon_y).powf(2.6);
                        let mut c = if oled.oled_safe {
                            let g = near_h * 0.36;
                            (st.0 * g, st.1 * g, st.2 * g)
                        } else {
                            (
                                0.012 + pal_pri.0 * 0.14 + st.0 * near_h * 0.72,
                                0.015 + pal_pri.1 * 0.14 + st.1 * near_h * 0.72,
                                0.032 + pal_pri.2 * 0.16 + st.2 * near_h * 0.72,
                            )
                        };
                        let h_band = (1.0 - (horizon_y - v) * 16.0).clamp(0.0, 1.0);
                        let h_gain = if oled.oled_safe { 0.32 } else { 0.45 };
                        c = add_scaled(
                            c,
                            pal_acc,
                            h_band * h_band * (h_gain + sub * 0.45 + kick_e * 0.35),
                        );

                        let pivot_x = 0.5 + oled.sun_dx;
                        for b_idx in 0..2 {
                            let beam_x =
                                pivot_x + beam_slopes[b_idx] * (1.0 - v / horizon_y) * 1.4;
                            let dist = (u - beam_x).abs();
                            let w = 0.012 + (1.0 - v / horizon_y) * 0.028;
                            if dist < w {
                                let g = (1.0 - dist / w).powf(2.0) * laser_intensity * 0.65;
                                c = add_scaled(c, pal_sec, g);
                            }
                        }
                        c
                    } else {
                        let depth = ((v - horizon_y) / (1.0 - horizon_y)).max(0.015);
                        let inv_z = 1.0 / depth;
                        let gx = (u - 0.5) * inv_z * 5.2 + oled.grid_x_shift;
                        let gz = inv_z * 1.8 - t * 2.2;
                        let gx_f = gx.rem_euclid(1.0);
                        let gz_f = gz.rem_euclid(1.0);
                        let line_x = (1.0 - gx_f.min(1.0 - gx_f) * 16.0).clamp(0.0, 1.0);
                        let line_z = (1.0 - gz_f.min(1.0 - gz_f) * 14.0).clamp(0.0, 1.0);
                        let anti_alias = (depth / 0.10).clamp(0.0, 1.0);
                        let grid = line_x.max(line_z) * depth.sqrt() * anti_alias;
                        let h_glow = (1.0 - depth * 4.5).clamp(0.0, 1.0);
                        let mut c = if oled.oled_safe {
                            let g = h_glow * 0.32;
                            (st.0 * g, st.1 * g, st.2 * g)
                        } else {
                            (
                                0.012 + st.0 * (0.14 + h_glow * 0.55),
                                0.012 + st.1 * (0.14 + h_glow * 0.55),
                                0.026 + st.2 * (0.16 + h_glow * 0.55),
                            )
                        };
                        c = add_scaled(c, st, grid * (0.55 + sub * 0.45 + kick_e * 0.35));
                        c = add_scaled(c, pal_acc, grid * snare_e * 0.5);
                        c
                    }
                }

                WallpaperStyle::AuroraRibbon => {
                    let cy1 = 0.42 + oled.drift_y * 2.8;
                    let cy2 = 0.58 - oled.drift_y * 2.4;
                    let cy3 = 0.50 + oled.drift_x * 3.0;
                    let wave1 = cy1 + (u * TAU * 1.15 - t * 0.55).sin() * (0.14 + sub * 0.08);
                    let wave2 = cy2 + (u * TAU * 1.65 + t * 0.42).cos() * (0.12 + low_mid * 0.08);
                    let wave3 = cy3 + (u * TAU * 2.40 - t * 0.85).sin() * (0.08 + snare * 0.06);

                    let r1 = (1.0 - (v - wave1).abs() * 4.2).clamp(0.0, 1.0).powf(2.0);
                    let r2 = (1.0 - (v - wave2).abs() * 4.8).clamp(0.0, 1.0).powf(2.0);
                    let r3 = (1.0 - (v - wave3).abs() * 7.5).clamp(0.0, 1.0).powf(2.2);

                    let mut c = if oled.oled_safe {
                        (0.0, 0.0, 0.0)
                    } else {
                        (
                            0.012 + st.0 * 0.16,
                            0.016 + st.1 * 0.16,
                            0.028 + st.2 * 0.18,
                        )
                    };
                    c = add_scaled(c, st, r1 * (0.72 + kick_e * 0.35));
                    c = add_scaled(c, pal_sec, r2 * (0.58 + low_mid * 0.35));
                    c = add_scaled(c, pal_acc, r3 * (0.35 + snare_e * 0.55 + hat_e * 0.45));
                    if drop_env > 0.02 {
                        c = add_scaled(c, pal_acc, drop_env * 0.45);
                    }
                    c
                }

                WallpaperStyle::SpectrumBeams => {
                    let (bar_h, in_bar) = scratch.col_heights[x];
                    let from_bottom = 1.0 - v;
                    let mut c = if oled.oled_safe {
                        (0.0, 0.0, 0.0)
                    } else {
                        (
                            0.010 + st.0 * 0.10,
                            0.014 + st.1 * 0.10,
                            0.024 + st.2 * 0.12,
                        )
                    };
                    if from_bottom <= bar_h && bar_h > 0.005 {
                        let grad = 0.45 + 0.55 * (from_bottom / bar_h.max(0.05));
                        c = add_scaled(c, st, grad * in_bar * 0.92);
                        let cap = (1.0 - (bar_h - from_bottom) * 18.0).clamp(0.0, 1.0);
                        c = add_scaled(
                            c,
                            pal_acc,
                            cap * in_bar * (0.55 + hat_e * 0.45 + snare_e * 0.45),
                        );
                    } else if bar_h > 0.01 {
                        let halo = (1.0 - (from_bottom - bar_h) * 6.0).clamp(0.0, 1.0);
                        c = add_scaled(c, st, halo * halo * 0.24);
                    }
                    c
                }
            };

            // Live SPACE / Timeline Flash blinder surge across ALL monitors
            if flash_e > 0.02 {
                if oled.oled_safe {
                    // ABL-friendly tinted burst (avoids harsh 100% full-panel white spikes on OLED)
                    let fcol = (
                        (pal_acc.0 * 0.45 + 0.55) * 0.62,
                        (pal_acc.1 * 0.45 + 0.55) * 0.62,
                        (pal_acc.2 * 0.45 + 0.55) * 0.62,
                    );
                    let w = flash_e * 0.78;
                    col = (
                        col.0 + (fcol.0 - col.0) * w,
                        col.1 + (fcol.1 - col.1) * w,
                        col.2 + (fcol.2 - col.2) * w,
                    );
                } else {
                    let fcol = (
                        pal_acc.0 * 0.25 + 0.75,
                        pal_acc.1 * 0.25 + 0.75,
                        pal_acc.2 * 0.25 + 0.75,
                    );
                    col = (
                        col.0 + (fcol.0 - col.0) * flash_e * 0.92,
                        col.1 + (fcol.1 - col.1) * flash_e * 0.92,
                        col.2 + (fcol.2 - col.2) * flash_e * 0.92,
                    );
                }
            }

            // Massive BUUM! flash across ALL monitors (ABL-safe tinted cap in OLED-safe mode)
            if boom_env > 0.01 {
                if oled.oled_safe {
                    let bcol = (
                        (pal_acc.0 * 0.35 + 0.65) * 0.64,
                        (pal_acc.1 * 0.35 + 0.65) * 0.64,
                        (pal_acc.2 * 0.35 + 0.65) * 0.64,
                    );
                    col = (
                        col.0 + (bcol.0 - col.0) * boom_env,
                        col.1 + (bcol.1 - col.1) * boom_env,
                        col.2 + (bcol.2 - col.2) * boom_env,
                    );
                } else {
                    col = (
                        col.0 + (1.0 - col.0) * boom_env,
                        col.1 + (1.0 - col.1) * boom_env,
                        col.2 + (1.0 - col.2) * boom_env,
                    );
                }
            }

            let mut r_f = col.0 * bri;
            let mut g_f = col.1 * bri;
            let mut b_f = col.2 * bri;
            if oled.oled_safe {
                // Soft highlight roll-off caps sustained OLED peak luminance while keeping vivid colors
                r_f = (r_f / (1.0 + r_f * 0.28)) * 0.88;
                g_f = (g_f / (1.0 + g_f * 0.28)) * 0.88;
                b_f = (b_f / (1.0 + b_f * 0.28)) * 0.88;
                // Snap sub-1-LSB glow to exact true OLED #000000 black
                if r_f.max(g_f).max(b_f) < 0.0045 {
                    r_f = 0.0;
                    g_f = 0.0;
                    b_f = 0.0;
                }
            }

            let idx = row_offset + x * 4;
            buf[idx] = (b_f * 255.0).round().clamp(0.0, 255.0) as u8; // B
            buf[idx + 1] = (g_f * 255.0).round().clamp(0.0, 255.0) as u8; // G
            buf[idx + 2] = (r_f * 255.0).round().clamp(0.0, 255.0) as u8; // R
            buf[idx + 3] = 255; // A
        }
    }
}

// ---------------------------------------------------------------------------
// Background Multi-Monitor Win32 Wallpaper Controller
// ---------------------------------------------------------------------------

pub struct WallpaperManager {
    config: Arc<Mutex<WallpaperConfig>>,
    cfg_seq: Arc<AtomicU64>,
    status: Arc<Mutex<WallpaperStatus>>,
    frame_box: Arc<Mutex<WallpaperFrame>>,
    frame_seq: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl WallpaperManager {
    pub fn start(initial_config: WallpaperConfig) -> Self {
        let cfg = initial_config.sanitized();
        let config = Arc::new(Mutex::new(cfg.clone()));
        let cfg_seq = Arc::new(AtomicU64::new(1));
        let status = Arc::new(Mutex::new(WallpaperStatus {
            enabled: cfg.enabled,
            backend_mode: "Inaktiv".to_string(),
            monitors: enumerate_monitors_snapshot(cfg.span_all_monitors),
            ..Default::default()
        }));
        let frame_box = Arc::new(Mutex::new(WallpaperFrame::default()));
        let frame_seq = Arc::new(AtomicU64::new(0));
        let running = Arc::new(AtomicBool::new(true));
        let wake = Arc::new((Mutex::new(false), Condvar::new()));

        let cfg_bg = Arc::clone(&config);
        let cfg_seq_bg = Arc::clone(&cfg_seq);
        let status_bg = Arc::clone(&status);
        let frame_bg = Arc::clone(&frame_box);
        let seq_bg = Arc::clone(&frame_seq);
        let running_bg = Arc::clone(&running);
        let wake_bg = Arc::clone(&wake);

        let handle = thread::Builder::new()
            .name("win-wallpaper-loop".to_string())
            .spawn(move || {
                #[cfg(windows)]
                win32_impl::wallpaper_thread_loop(
                    cfg_bg,
                    cfg_seq_bg,
                    status_bg,
                    frame_bg,
                    seq_bg,
                    running_bg,
                    wake_bg,
                );
                #[cfg(not(windows))]
                {
                    let _ = (
                        cfg_bg,
                        cfg_seq_bg,
                        status_bg,
                        frame_bg,
                        seq_bg,
                        running_bg,
                        wake_bg,
                    );
                }
            })
            .ok();

        Self {
            config,
            cfg_seq,
            status,
            frame_box,
            frame_seq,
            running,
            wake,
            handle: Mutex::new(handle),
        }
    }

    pub fn get_config(&self) -> WallpaperConfig {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Atomically updates config AND obtains the monotonic persistence sequence under one lock.
    pub fn update_config_versioned(
        &self,
        cfg: WallpaperConfig,
        store: &WallpaperStore,
    ) -> (WallpaperConfig, u64) {
        let clean = cfg.sanitized();
        let seq = {
            let mut g = self.config.lock().unwrap_or_else(|e| e.into_inner());
            *g = clean.clone();
            self.cfg_seq.fetch_add(1, Ordering::Release);
            store.next_save_seq()
        };
        self.notify_wake();
        (clean, seq)
    }

    /// Atomically flips `enabled` AND obtains the monotonic persistence sequence under one lock.
    pub fn toggle_enabled_versioned(&self, store: &WallpaperStore) -> (WallpaperConfig, u64) {
        let (clean, seq) = {
            let mut g = self.config.lock().unwrap_or_else(|e| e.into_inner());
            g.enabled = !g.enabled;
            let cloned = g.clone();
            self.cfg_seq.fetch_add(1, Ordering::Release);
            (cloned, store.next_save_seq())
        };
        self.notify_wake();
        (clean, seq)
    }

    pub fn get_status(&self) -> WallpaperStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn enabled_and_fps(&self) -> (bool, u32) {
        let g = self.config.lock().unwrap_or_else(|e| e.into_inner());
        (g.enabled, g.fps.clamp(15, 60))
    }

    /// Non-blocking frame publish called by `openstagergb-render-loop` only when wallpaper is enabled.
    pub fn push_frame(&self, frame: WallpaperFrame) {
        if let Ok(mut g) = self.frame_box.try_lock() {
            *g = frame;
            self.frame_seq.fetch_add(1, Ordering::Release);
        }
    }

    fn notify_wake(&self) {
        if let Ok(mut flag) = self.wake.0.lock() {
            *flag = true;
            self.wake.1.notify_all();
        }
    }

    /// Shuts down cleanly with a bounded grace join (~500ms) so an unresponsive Explorer
    /// can never hang application exit.
    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.notify_wake();
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(h) = guard.take() {
                let (tx, rx) = std::sync::mpsc::channel();
                let _ = thread::spawn(move || {
                    let _ = h.join();
                    let _ = tx.send(());
                });
                let _ = rx.recv_timeout(Duration::from_millis(500));
            }
        }
    }
}

impl Drop for WallpaperManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

pub fn enumerate_monitors_snapshot(span_all: bool) -> Vec<MonitorInfo> {
    #[cfg(windows)]
    {
        let mut list = win32_impl::enumerate_monitors();
        compute_monitor_stage_slices(&mut list, span_all);
        list
    }
    #[cfg(not(windows))]
    {
        let _ = span_all;
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Native Win32 Desktop Attachment (Windows 10 + Win11 23H2 + Win11 24H2/25H2)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win32_impl {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        SetLastError, BOOL, COLORREF, ERROR_SUCCESS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, EndPaint, EnumDisplayMonitors, GetDC, GetMonitorInfoW, InvalidateRect,
        MapWindowPoints, MonitorFromWindow, RedrawWindow, ReleaseDC, SetBrushOrgEx,
        SetStretchBltMode, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HALFTONE, HDC, HMONITOR, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
        RDW_ALLCHILDREN, RDW_ERASE, RDW_INVALIDATE, SRCCOPY,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
        FindWindowExW, FindWindowW, GetClassNameW, GetForegroundWindow, GetWindow,
        GetWindowLongW, GetWindowRect, IsIconic, IsWindow, IsWindowVisible, PeekMessageW,
        RegisterClassW, SendMessageTimeoutW, SetLayeredWindowAttributes, SetParent,
        SetWindowLongW, SetWindowPos, ShowWindow, TranslateMessage, UnregisterClassW, GWL_STYLE,
        GW_HWNDPREV, LWA_ALPHA, MSG, PM_REMOVE, SMTO_NORMAL, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE,
        SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_ERASEBKGND, WM_PAINT,
        WNDCLASSW, WS_CAPTION, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, WS_POPUP,
    };

    const CLASS_NAME: &str = "OpenStageRgbLiveWallpaperClass";

    // Pre-encoded null-terminated UTF-16 constants (zero heap allocations inside EnumWindows!)
    const SHELLDLL_DEFVIEW_W: &[u16] = &[
        b'S' as u16, b'H' as u16, b'E' as u16, b'L' as u16, b'L' as u16, b'D' as u16, b'L' as u16,
        b'L' as u16, b'_' as u16, b'D' as u16, b'e' as u16, b'f' as u16, b'V' as u16, b'i' as u16,
        b'e' as u16, b'w' as u16, 0,
    ];
    const WORKERW_W: &[u16] = &[
        b'W' as u16, b'o' as u16, b'r' as u16, b'k' as u16, b'e' as u16, b'r' as u16, b'W' as u16,
        0,
    ];
    const PROGMAN_W: &[u16] = &[
        b'P' as u16, b'r' as u16, b'o' as u16, b'g' as u16, b'm' as u16, b'a' as u16, b'n' as u16,
        0,
    ];

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    static NEEDS_REPAINT: AtomicBool = AtomicBool::new(false);

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => LRESULT(1), // Suppress white background flash on invalidation
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                NEEDS_REPAINT.store(true, Ordering::Release);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe extern "system" fn monitor_enum_proc(
        hmon: HMONITOR,
        _hdc: HDC,
        _rect: *mut RECT,
        lparam: LPARAM,
    ) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _).as_bool() {
            let r = info.monitorInfo.rcMonitor;
            let raw_name = &info.szDevice;
            let nul_pos = raw_name
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(raw_name.len());
            let name = String::from_utf16_lossy(&raw_name[..nul_pos])
                .trim_start_matches(r"\\.\")
                .to_string();
            let is_primary = (info.monitorInfo.dwFlags & 1) != 0;
            list.push(MonitorInfo {
                name,
                x: r.left,
                y: r.top,
                width: r.right - r.left,
                height: r.bottom - r.top,
                is_primary,
                u_start: 0.0,
                u_end: 1.0,
            });
        }
        BOOL(1)
    }

    pub fn enumerate_monitors() -> Vec<MonitorInfo> {
        let mut list: Vec<MonitorInfo> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(
                HDC::default(),
                None,
                Some(monitor_enum_proc),
                LPARAM(&mut list as *mut Vec<MonitorInfo> as isize),
            );
        }
        list.sort_by_key(|m| (m.x, m.y));
        list
    }

    struct DesktopHost {
        parent: HWND,
        shell_view: Option<HWND>,
        worker_behind: Option<HWND>,
        is_24h2_raised: bool,
        label: &'static str,
    }

    unsafe extern "system" fn enum_find_workerw(top: HWND, lparam: LPARAM) -> BOOL {
        let out = &mut *(lparam.0 as *mut (HWND, HWND));
        if let Ok(defview) =
            FindWindowExW(top, HWND::default(), PCWSTR(SHELLDLL_DEFVIEW_W.as_ptr()), PCWSTR::null())
        {
            if !defview.0.is_null() {
                if let Ok(worker) = FindWindowExW(
                    HWND::default(),
                    top,
                    PCWSTR(WORKERW_W.as_ptr()),
                    PCWSTR::null(),
                ) {
                    if !worker.0.is_null() {
                        *out = (defview, worker);
                        return BOOL(0);
                    }
                }
            }
        }
        BOOL(1)
    }

    /// Locates the Windows desktop wallpaper layer across BOTH Windows 10/11 23H2 (top-level WorkerW)
    /// AND Windows 11 24H2/25H2 (Raised Desktop child WorkerW under Progman).
    unsafe fn locate_desktop_host() -> Result<DesktopHost, String> {
        let progman = FindWindowW(PCWSTR(PROGMAN_W.as_ptr()), PCWSTR::null())
            .map_err(|_| "Windows Progman-Desktopfenster nicht gefunden".to_string())?;
        if progman.0.is_null() {
            return Err("Windows Progman-Desktopfenster nicht gefunden".to_string());
        }

        let mut _res: usize = 0;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0x0D),
            LPARAM(0x01),
            SMTO_NORMAL,
            1000,
            Some(&mut _res),
        );

        let child_shell = FindWindowExW(
            progman,
            HWND::default(),
            PCWSTR(SHELLDLL_DEFVIEW_W.as_ptr()),
            PCWSTR::null(),
        )
        .ok()
        .filter(|h| !h.0.is_null());
        let child_worker = FindWindowExW(
            progman,
            HWND::default(),
            PCWSTR(WORKERW_W.as_ptr()),
            PCWSTR::null(),
        )
        .ok()
        .filter(|h| !h.0.is_null());

        if let (Some(sh), Some(wk)) = (child_shell, child_worker) {
            return Ok(DesktopHost {
                parent: progman,
                shell_view: Some(sh),
                worker_behind: Some(wk),
                is_24h2_raised: true,
                label: "Win11 24H2+ Raised Desktop",
            });
        }

        let mut found = (HWND::default(), HWND::default());
        let _ = EnumWindows(
            Some(enum_find_workerw),
            LPARAM(&mut found as *mut (HWND, HWND) as isize),
        );
        if !found.1 .0.is_null() {
            return Ok(DesktopHost {
                parent: found.1,
                shell_view: None,
                worker_behind: None,
                is_24h2_raised: false,
                label: "Windows WorkerW Desktop",
            });
        }

        if let Some(sh) = child_shell {
            return Ok(DesktopHost {
                parent: progman,
                shell_view: Some(sh),
                worker_behind: None,
                is_24h2_raised: true,
                label: "Windows Progman Desktop",
            });
        }

        Err("Desktop-Wallpaper-Ebene (WorkerW/Progman) konnte nicht gefunden werden".to_string())
    }

    /// Detects true borderless / exclusive fullscreen games or videos while ignoring desktop shells,
    /// overlays, and normal maximized apps with captions (even when Auto-Hide Taskbar is active).
    unsafe fn is_foreground_fullscreen() -> bool {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut class_buf) as usize;
        if len > 0 {
            let cls = String::from_utf16_lossy(&class_buf[..len]);
            if matches!(
                cls.as_str(),
                "Progman"
                    | "WorkerW"
                    | "Shell_TrayWnd"
                    | "Shell_SecondaryTrayWnd"
                    | "Windows.UI.Core.CoreWindow"
                    | "XamlExplorerHostIslandWindow"
                    | "MultitaskingViewFrame"
            ) {
                return false;
            }
        }
        // Normal maximized windows with a titlebar (`WS_CAPTION`) are NOT fullscreen games
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        if (style & WS_CAPTION.0) == WS_CAPTION.0 {
            return false;
        }
        let mut wrect = RECT::default();
        if GetWindowRect(fg, &mut wrect).is_err() {
            return false;
        }
        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(hmon, &mut mi.monitorInfo as *mut _ as *mut _).as_bool() {
            return false;
        }
        let mr = mi.monitorInfo.rcMonitor;
        wrect.left <= mr.left
            && wrect.top <= mr.top
            && wrect.right >= mr.right
            && wrect.bottom >= mr.bottom
    }

    struct ActiveWallpaperWindow {
        hwnd: HWND,
        host: DesktopHost,
        gpu: Option<crate::wallpaper_gpu::D3d11WallpaperRenderer>,
        virt_x: i32,
        virt_y: i32,
        virt_w: i32,
        virt_h: i32,
        span_all: bool,
        monitors: Vec<MonitorInfo>,
        mon_sig: Vec<(i32, i32, i32, i32, bool)>,
    }

    impl ActiveWallpaperWindow {
        unsafe fn create(span_all: bool) -> Result<(Self, Vec<MonitorInfo>), String> {
            let host = locate_desktop_host()?;
            let mut monitors = enumerate_monitors();
            let (virt_x, virt_y, virt_w, virt_h) =
                compute_monitor_stage_slices(&mut monitors, span_all);
            let mon_sig = monitors_geometry_sig(&monitors);

            let hinst = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| format!("GetModuleHandle Fehler: {}", e))?;
            let class_w = to_wide(CLASS_NAME);
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_w.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            // Clear any stale ERROR_CLASS_ALREADY_EXISTS so CreateWindowExW reports its real error!
            SetLastError(ERROR_SUCCESS);

            // Primary path: hidden WS_CHILD + WS_EX_LAYERED directly parented to `host.parent`
            // (native on Win8+/Win10/Win11 with compatibility manifest; zero startup flash!).
            let ex_style = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT;
            let child_style = WS_CHILD | WS_CLIPSIBLINGS;
            let title_w = to_wide("OpenStageRGB Live Wallpaper");

            let hwnd = match CreateWindowExW(
                ex_style,
                PCWSTR(class_w.as_ptr()),
                PCWSTR(title_w.as_ptr()),
                child_style,
                0,
                0,
                virt_w,
                virt_h,
                host.parent,
                None,
                hinst,
                None,
            ) {
                Ok(h) => {
                    if let Err(e) = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA) {
                        let _ = DestroyWindow(h);
                        return Err(format!("SetLayeredWindowAttributes Fehler: {}", e));
                    }
                    h
                }
                Err(_) => {
                    // Fallback (e.g. if launched without a Win8+ compatibility manifest):
                    // create hidden layered WS_POPUP first, apply alpha, then reparent as WS_CHILD.
                    SetLastError(ERROR_SUCCESS);
                    let h = CreateWindowExW(
                        ex_style,
                        PCWSTR(class_w.as_ptr()),
                        PCWSTR(title_w.as_ptr()),
                        WS_POPUP | WS_CLIPSIBLINGS,
                        0,
                        0,
                        virt_w,
                        virt_h,
                        HWND::default(),
                        None,
                        hinst,
                        None,
                    )
                    .map_err(|e| format!("Wallpaper-Fenster konnte nicht erstellt werden: {}", e))?;

                    if let Err(e) = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA) {
                        let _ = DestroyWindow(h);
                        return Err(format!("SetLayeredWindowAttributes Fehler: {}", e));
                    }
                    if let Err(e) = SetParent(h, host.parent) {
                        let _ = DestroyWindow(h);
                        return Err(format!("SetParent (Desktop) Fehler: {}", e));
                    }
                    let _ = SetWindowLongW(h, GWL_STYLE, child_style.0 as i32);
                    h
                }
            };

            let mut win = Self {
                hwnd,
                host,
                gpu: None,
                virt_x,
                virt_y,
                virt_w,
                virt_h,
                span_all,
                monitors: monitors.clone(),
                mon_sig,
            };

            if let Err(e) = win.apply_position(true) {
                let _ = DestroyWindow(win.hwnd);
                return Err(e);
            }

            // Initialize full-resolution hardware-accelerated D3D11 HLSL shader renderer;
            // automatically falls back to GDI CPU renderer if no hardware D3D11 device is available.
            win.gpu = crate::wallpaper_gpu::D3d11WallpaperRenderer::create(hwnd, virt_w, virt_h).ok();
            Ok((win, monitors))
        }

        unsafe fn apply_position(&mut self, show: bool) -> Result<(), String> {
            let mut pt = POINT {
                x: self.virt_x,
                y: self.virt_y,
            };
            let _ = MapWindowPoints(HWND::default(), self.host.parent, std::slice::from_mut(&mut pt));

            let show_flag = if show { SWP_SHOWWINDOW } else { Default::default() };

            if self.host.is_24h2_raised {
                if let Some(sh) = self.host.shell_view {
                    SetWindowPos(
                        self.hwnd,
                        sh,
                        pt.x,
                        pt.y,
                        self.virt_w,
                        self.virt_h,
                        SWP_NOACTIVATE | show_flag,
                    )
                    .map_err(|e| format!("SetWindowPos (24H2 Z-Order) Fehler: {}", e))?;
                } else {
                    SetWindowPos(
                        self.hwnd,
                        HWND::default(),
                        pt.x,
                        pt.y,
                        self.virt_w,
                        self.virt_h,
                        SWP_NOZORDER | SWP_NOACTIVATE | show_flag,
                    )
                    .map_err(|e| format!("SetWindowPos Fehler: {}", e))?;
                }
                if let Some(wk) = self.host.worker_behind {
                    // Use SWP_ASYNCWINDOWPOS so touching Explorer's WorkerW never deadlocks!
                    let _ = SetWindowPos(
                        wk,
                        self.hwnd,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
                    );
                }
            } else {
                SetWindowPos(
                    self.hwnd,
                    HWND::default(),
                    pt.x,
                    pt.y,
                    self.virt_w,
                    self.virt_h,
                    SWP_NOZORDER | SWP_NOACTIVATE | show_flag,
                )
                .map_err(|e| format!("SetWindowPos (WorkerW) Fehler: {}", e))?;
            }
            Ok(())
        }

        /// Verifies the window & Explorer host are still alive and Z-order hasn't drifted
        /// (e.g. after Explorer restart, Win+D, or Windows Spotlight/Slideshow transitions).
        unsafe fn check_health_and_zorder(&mut self) -> bool {
            if !IsWindow(self.hwnd).as_bool() || !IsWindow(self.host.parent).as_bool() {
                return false;
            }
            if self.host.is_24h2_raised {
                if let Some(sh) = self.host.shell_view {
                    if !IsWindow(sh).as_bool() {
                        return false;
                    }
                    // Ensure our window is still directly behind SHELLDLL_DefView (not pushed behind WorkerW)
                    let prev = GetWindow(self.hwnd, GW_HWNDPREV).unwrap_or_default();
                    if prev != sh {
                        let _ = self.apply_position(false);
                    }
                }
            }
            true
        }

        unsafe fn blit_bgra(&self, bw: usize, bh: usize, bgra: &[u8]) {
            let hdc = GetDC(self.hwnd);
            if hdc.0.is_null() {
                return;
            }
            let _ = SetStretchBltMode(hdc, HALFTONE);
            let _ = SetBrushOrgEx(hdc, 0, 0, None);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: bw as i32,
                    biHeight: -(bh as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let _ = StretchDIBits(
                hdc,
                0,
                0,
                self.virt_w,
                self.virt_h,
                0,
                0,
                bw as i32,
                bh as i32,
                Some(bgra.as_ptr() as *const _),
                &bmi,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            let _ = ReleaseDC(self.hwnd, hdc);
        }

        unsafe fn render_frame(
            &self,
            frame: &WallpaperFrame,
            cfg: &WallpaperConfig,
            continuous_phase: f32,
            oled: OledMotion,
            scratch: &mut WallpaperScratch,
            pixel_buf: &mut Vec<u8>,
        ) -> bool {
            let virt_rect = (self.virt_x, self.virt_y, self.virt_w, self.virt_h);
            if let Some(ref gpu) = self.gpu {
                return gpu.render(frame, cfg, continuous_phase, oled, virt_rect, &self.monitors);
            }
            let (bw, bh) = compute_buffer_dims(self.virt_w, self.virt_h);
            render_wallpaper_buffer(
                frame,
                cfg,
                continuous_phase,
                oled,
                virt_rect,
                &self.monitors,
                bw,
                bh,
                scratch,
                pixel_buf,
            );
            self.blit_bgra(bw, bh, pixel_buf);
            true
        }

        unsafe fn destroy_and_restore(mut self) {
            // Release DXGI SwapChain / D3D11 resources BEFORE destroying the HWND!
            self.gpu.take();
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = DestroyWindow(self.hwnd);
            // Non-blocking async redraw so Explorer repaints the original static wallpaper cleanly
            // without ever hanging our shutdown thread if Explorer is busy!
            if IsWindow(self.host.parent).as_bool() {
                let _ = RedrawWindow(
                    self.host.parent,
                    None,
                    None,
                    RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
                );
            }
            if let Some(wk) = self.host.worker_behind {
                if IsWindow(wk).as_bool() {
                    let _ = RedrawWindow(wk, None, None, RDW_INVALIDATE | RDW_ERASE);
                }
            }
            let _ = InvalidateRect(HWND::default(), None, true);
            if let Ok(hinst) = GetModuleHandleW(PCWSTR::null()) {
                let class_w = to_wide(CLASS_NAME);
                let _ = UnregisterClassW(PCWSTR(class_w.as_ptr()), hinst);
            }
        }
    }

    fn pump_win32_messages() {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, HWND::default(), 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn wallpaper_thread_loop(
        config_shared: Arc<Mutex<WallpaperConfig>>,
        cfg_seq_shared: Arc<AtomicU64>,
        status_shared: Arc<Mutex<WallpaperStatus>>,
        frame_shared: Arc<Mutex<WallpaperFrame>>,
        frame_seq_shared: Arc<AtomicU64>,
        running: Arc<AtomicBool>,
        wake: Arc<(Mutex<bool>, Condvar)>,
    ) {
        let mut active_win: Option<ActiveWallpaperWindow> = None;
        let mut pixel_buf: Vec<u8> = Vec::new();
        let mut scratch = WallpaperScratch::default();

        let mut last_fs_check = Instant::now()
            .checked_sub(Duration::from_secs(1))
            .unwrap_or_else(Instant::now);
        let mut last_health_check = Instant::now();
        let mut last_idle_mon_check = Instant::now()
            .checked_sub(Duration::from_secs(10))
            .unwrap_or_else(Instant::now);
        let mut last_error_retry = Instant::now()
            .checked_sub(Duration::from_secs(5))
            .unwrap_or_else(Instant::now);

        let mut is_paused_fs = false;
        let mut is_oled_sleeping = false;
        let mut oled_sleeping_painted = false;
        let mut silence_secs: f32 = 0.0;
        let mut oled_fade: f32 = 1.0;
        let oled_start = Instant::now();
        let mut was_disabled = false;
        let mut last_rendered_frame_seq: u64 = u64::MAX;
        let mut last_rendered_cfg_seq: u64 = u64::MAX;
        let mut continuous_phase: f32 = 0.0;
        let mut last_tick = Instant::now();

        while running.load(Ordering::SeqCst) {
            pump_win32_messages();

            let cfg = config_shared
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            let cur_cfg_seq = cfg_seq_shared.load(Ordering::Acquire);

            if !cfg.enabled {
                let just_disabled = active_win.is_some() || !was_disabled;
                if let Some(win) = active_win.take() {
                    unsafe { win.destroy_and_restore() };
                }
                was_disabled = true;
                is_paused_fs = false;
                is_oled_sleeping = false;
                oled_sleeping_painted = false;
                silence_secs = 0.0;
                oled_fade = 1.0;

                // Only query monitors on disable transition, config change, or once every 4s (no 3.3 Hz idle polling!)
                if just_disabled
                    || cur_cfg_seq != last_rendered_cfg_seq
                    || last_idle_mon_check.elapsed() >= Duration::from_secs(4)
                {
                    last_idle_mon_check = Instant::now();
                    last_rendered_cfg_seq = cur_cfg_seq;
                    let monitors = enumerate_monitors_snapshot(cfg.span_all_monitors);
                    let mut st = status_shared.lock().unwrap_or_else(|e| e.into_inner());
                    st.enabled = false;
                    st.active = false;
                    st.paused_fullscreen = false;
                    st.oled_sleeping = false;
                    st.backend_mode = "Inaktiv".to_string();
                    st.monitors = monitors;
                    st.error = None;
                }

                let mut guard = wake.0.lock().unwrap_or_else(|e| e.into_inner());
                if !*guard && running.load(Ordering::SeqCst) {
                    let (mut g, _) = wake
                        .1
                        .wait_timeout(guard, Duration::from_millis(450))
                        .unwrap_or_else(|e| e.into_inner());
                    *g = false;
                } else {
                    *guard = false;
                }
                last_tick = Instant::now();
                continue;
            }
            was_disabled = false;

            // Periodically verify Explorer host health, Z-order, AND monitor hotplug/resolution changes
            let mut needs_rebuild = active_win.is_none()
                || active_win
                    .as_ref()
                    .is_some_and(|w| w.span_all != cfg.span_all_monitors);

            if !needs_rebuild && last_health_check.elapsed() >= Duration::from_millis(1200) {
                last_health_check = Instant::now();
                if let Some(ref mut win) = active_win {
                    let alive = unsafe { win.check_health_and_zorder() };
                    if !alive {
                        needs_rebuild = true;
                    } else {
                        let cur_mons = enumerate_monitors();
                        if monitors_geometry_sig(&cur_mons) != win.mon_sig {
                            needs_rebuild = true;
                        }
                    }
                }
            }

            if needs_rebuild {
                if let Some(old) = active_win.take() {
                    unsafe { old.destroy_and_restore() };
                }
                if last_error_retry.elapsed() >= Duration::from_secs(2) {
                    match unsafe { ActiveWallpaperWindow::create(cfg.span_all_monitors) } {
                        Ok((win, monitors)) => {
                            let mode_suffix = if win.gpu.is_some() { "D3D11 GPU" } else { "GDI" };
                            let mut st = status_shared.lock().unwrap_or_else(|e| e.into_inner());
                            st.enabled = true;
                            st.active = true;
                            st.backend_mode = format!("{} ({})", win.host.label, mode_suffix);
                            st.virtual_width = win.virt_w;
                            st.virtual_height = win.virt_h;
                            st.monitors = monitors;
                            st.error = None;
                            active_win = Some(win);
                            last_rendered_frame_seq = u64::MAX; // force immediate first paint
                            oled_sleeping_painted = false;
                        }
                        Err(err) => {
                            last_error_retry = Instant::now();
                            let mut st = status_shared.lock().unwrap_or_else(|e| e.into_inner());
                            st.enabled = true;
                            st.active = false;
                            st.error = Some(err);
                        }
                    }
                }
            }

            // Fullscreen gaming auto-pause check every ~400ms
            let prev_paused_fs = is_paused_fs;
            if cfg.pause_on_fullscreen {
                if last_fs_check.elapsed() >= Duration::from_millis(400) {
                    last_fs_check = Instant::now();
                    is_paused_fs = unsafe { is_foreground_fullscreen() };
                    let mut st = status_shared.lock().unwrap_or_else(|e| e.into_inner());
                    st.paused_fullscreen = is_paused_fs;
                }
            } else if is_paused_fs {
                is_paused_fs = false;
                let mut st = status_shared.lock().unwrap_or_else(|e| e.into_inner());
                st.paused_fullscreen = false;
            }

            // If transitioning into fullscreen pause, paint one calm dark frame so secondary
            // monitors never stay frozen on a blinding mid-flash frame!
            if is_paused_fs && !prev_paused_fs {
                oled_sleeping_painted = false;
                if let Some(ref win) = active_win {
                    let mut dark = WallpaperFrame::default();
                    dark.blackout = true;
                    let oled_dark = OledMotion::compute(0.0, 0.0, cfg.oled_safe);
                    let _ = unsafe {
                        win.render_frame(
                            &dark,
                            &cfg,
                            continuous_phase,
                            oled_dark,
                            &mut scratch,
                            &mut pixel_buf,
                        )
                    };
                }
            }

            let frame_start = Instant::now();
            let dt = frame_start
                .duration_since(last_tick)
                .as_secs_f32()
                .clamp(0.0, 0.15);
            last_tick = frame_start;

            let cur_frame_seq = frame_seq_shared.load(Ordering::Acquire);
            let repaint_requested = NEEDS_REPAINT.swap(false, Ordering::AcqRel);
            let cfg_changed = cur_cfg_seq != last_rendered_cfg_seq;
            let has_new_frame = cur_frame_seq != last_rendered_frame_seq;
            let fade_transitioning = cfg.oled_safe && oled_fade > 0.001 && oled_fade < 0.999;
            let should_step = !is_paused_fs
                && (has_new_frame || cfg_changed || repaint_requested || fade_transitioning);

            let mut gpu_lost = false;
            if let Some(ref win) = active_win {
                if should_step {
                    let frame = frame_shared
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clone();

                    // OLED silence auto-blackout: after 3.5s of silence in Auto-Mode, fade smoothly
                    // over 2.5s to pure #000000 black and pause GPU rendering until activity returns!
                    const OLED_SILENCE_HOLD_S: f32 = 3.5;
                    const OLED_FADE_OUT_S: f32 = 2.5;
                    const OLED_FADE_IN_S: f32 = 0.30;

                    if cfg.oled_safe && is_frame_oled_silent(&frame) {
                        silence_secs = (silence_secs + dt).min(60.0);
                        if silence_secs >= OLED_SILENCE_HOLD_S {
                            oled_fade = (oled_fade - dt / OLED_FADE_OUT_S).max(0.0);
                        }
                    } else {
                        silence_secs = 0.0;
                        if cfg.oled_safe {
                            oled_fade = (oled_fade + dt / OLED_FADE_IN_S).min(1.0);
                        } else {
                            oled_fade = 1.0;
                        }
                    }

                    let now_oled_sleeping = cfg.oled_safe && oled_fade <= 0.001 && !frame.blackout;
                    if now_oled_sleeping != is_oled_sleeping {
                        is_oled_sleeping = now_oled_sleeping;
                        let mut st = status_shared.lock().unwrap_or_else(|e| e.into_inner());
                        st.oled_sleeping = is_oled_sleeping;
                    }

                    let is_dark_sleep = frame.blackout || (cfg.oled_safe && oled_fade <= 0.001);
                    if is_dark_sleep {
                        if !oled_sleeping_painted || repaint_requested || cfg_changed {
                            let mut dark = frame;
                            dark.blackout = true;
                            let oled_dark = OledMotion::compute(
                                oled_start.elapsed().as_secs_f64(),
                                0.0,
                                cfg.oled_safe,
                            );
                            let ok = unsafe {
                                win.render_frame(
                                    &dark,
                                    &cfg,
                                    continuous_phase,
                                    oled_dark,
                                    &mut scratch,
                                    &mut pixel_buf,
                                )
                            };
                            if ok {
                                oled_sleeping_painted = true;
                                last_rendered_frame_seq = cur_frame_seq;
                                last_rendered_cfg_seq = cur_cfg_seq;
                            } else {
                                gpu_lost = true;
                            }
                        } else {
                            last_rendered_frame_seq = cur_frame_seq;
                        }
                    } else {
                        oled_sleeping_painted = false;
                        // Smooth continuous phase accumulator (zero jumps when toggling Auto Mode
                        // or transitioning between smooth ballads and Hardstyle Overdrive!)
                        let calm = smooth_calm_factor(frame.smoothness);
                        let rave = frame.rave_intensity.clamp(0.0, 1.0) * (1.0 - calm);
                        let speed = (0.65 + frame.sub_level * 0.95 + frame.low_mid_level * 0.45)
                            * (1.0 - calm * 0.56)
                            * (1.0 + rave * 0.45);
                        continuous_phase = (continuous_phase + dt * speed) % 10_000.0;
                        let oled = OledMotion::compute(
                            oled_start.elapsed().as_secs_f64(),
                            oled_fade,
                            cfg.oled_safe,
                        );

                        let ok = unsafe {
                            win.render_frame(
                                &frame,
                                &cfg,
                                continuous_phase,
                                oled,
                                &mut scratch,
                                &mut pixel_buf,
                            )
                        };
                        if ok {
                            last_rendered_frame_seq = cur_frame_seq;
                            last_rendered_cfg_seq = cur_cfg_seq;
                        } else {
                            gpu_lost = true;
                        }
                    }
                }
            }
            if gpu_lost {
                oled_sleeping_painted = false;
                if let Some(old) = active_win.take() {
                    unsafe { old.destroy_and_restore() };
                }
            }

            let target_fps = cfg.fps.clamp(15, 60);
            let period = if is_paused_fs {
                Duration::from_millis(250)
            } else if is_oled_sleeping && oled_sleeping_painted {
                Duration::from_millis(120)
            } else {
                Duration::from_secs_f64(1.0 / target_fps as f64)
            };
            let sleep_for = period.saturating_sub(frame_start.elapsed());
            if !sleep_for.is_zero() && running.load(Ordering::SeqCst) {
                let mut guard = wake.0.lock().unwrap_or_else(|e| e.into_inner());
                if !*guard {
                    let (mut g, _) = wake
                        .1
                        .wait_timeout(guard, sleep_for)
                        .unwrap_or_else(|e| e.into_inner());
                    *g = false;
                } else {
                    *guard = false;
                }
            }
        }

        if let Some(win) = active_win.take() {
            unsafe { win.destroy_and_restore() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dual_monitor_stage_slices_span_continuously_without_mirroring() {
        let mut mons = vec![
            MonitorInfo {
                name: "DISPLAY2".to_string(),
                x: -1920,
                y: 0,
                width: 1920,
                height: 1080,
                is_primary: false,
                u_start: 0.0,
                u_end: 1.0,
            },
            MonitorInfo {
                name: "DISPLAY1".to_string(),
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
                u_start: 0.0,
                u_end: 1.0,
            },
        ];

        let (vx, vy, vw, vh) = compute_monitor_stage_slices(&mut mons, true);
        assert_eq!((vx, vy, vw, vh), (-1920, 0, 3840, 1080));
        assert!((mons[0].u_start - 0.0).abs() < 1e-4);
        assert!((mons[0].u_end - 0.5).abs() < 1e-4);
        assert!((mons[1].u_start - 0.5).abs() < 1e-4);
        assert!((mons[1].u_end - 1.0).abs() < 1e-4);
    }

    #[test]
    fn single_monitor_fallback_marks_first_monitor_active_when_none_flagged_primary() {
        let mut mons = vec![MonitorInfo {
            name: "DISPLAY1".to_string(),
            x: 0,
            y: 0,
            width: 2560,
            height: 1440,
            is_primary: false,
            u_start: 0.0,
            u_end: 0.0,
        }];
        let rect = compute_monitor_stage_slices(&mut mons, false);
        assert_eq!(rect, (0, 0, 2560, 1440));
        assert_eq!(mons[0].u_start, 0.0);
        assert_eq!(mons[0].u_end, 1.0);
    }

    #[test]
    fn wallpaper_renderer_spans_left_and_right_monitors_differently() {
        let mut frame = WallpaperFrame::default();
        for i in 0..32 {
            frame.stage_zones[i] = Rgb::new(255, 0, 0);
        }
        for i in 32..64 {
            frame.stage_zones[i] = Rgb::new(0, 0, 255);
        }
        let cfg = WallpaperConfig {
            enabled: true,
            style: WallpaperStyle::AuroraRibbon,
            brightness: 1.0,
            ..Default::default()
        };
        let mut buf = Vec::new();
        let mut scratch = WallpaperScratch::default();
        let oled = OledMotion::compute(0.0, 1.0, true);
        render_wallpaper_buffer(
            &frame,
            &cfg,
            1.0,
            oled,
            (0, 0, 3840, 1080),
            &[],
            160,
            45,
            &mut scratch,
            &mut buf,
        );

        let (mut l_r, mut l_b, mut r_r, mut r_b) = (0u32, 0u32, 0u32, 0u32);
        for row in 0..45 {
            let l_idx = (row * 160 + 20) * 4;
            let r_idx = (row * 160 + 140) * 4;
            l_b += buf[l_idx] as u32;
            l_r += buf[l_idx + 2] as u32;
            r_b += buf[r_idx] as u32;
            r_r += buf[r_idx + 2] as u32;
        }
        assert!(
            l_r > r_r && r_b > l_b,
            "left monitor region should carry red stage light and right monitor blue stage light (left=({},{}) right=({},{}))",
            l_r, l_b, r_r, r_b
        );
    }

    #[test]
    fn mixed_height_monitors_preserve_vertical_spectrum_bars_on_smaller_screen() {
        let mut mons = vec![
            MonitorInfo {
                name: "4K".to_string(),
                x: 0,
                y: 0,
                width: 3840,
                height: 2160,
                is_primary: true,
                u_start: 0.0,
                u_end: 0.67,
            },
            MonitorInfo {
                name: "1080p".to_string(),
                x: 3840,
                y: 0,
                width: 1920,
                height: 1080,
                is_primary: false,
                u_start: 0.67,
                u_end: 1.0,
            },
        ];
        let virt = compute_monitor_stage_slices(&mut mons, true);
        let mut frame = WallpaperFrame::default();
        frame.stage_zones = [Rgb::new(0, 220, 255); 64];
        frame.hat_level = 0.6;
        let cfg = WallpaperConfig {
            enabled: true,
            style: WallpaperStyle::SpectrumBeams,
            brightness: 1.0,
            oled_safe: true,
            ..Default::default()
        };
        let mut buf = Vec::new();
        let mut scratch = WallpaperScratch::default();
        let oled = OledMotion::compute(0.0, 1.0, true);
        // Bottom row of the 1080p monitor is at y = 50% of 2160px -> row 49 of 100
        render_wallpaper_buffer(&frame, &cfg, 0.5, oled, virt, &mons, 180, 100, &mut scratch, &mut buf);
        // Check across several columns on the 1080p monitor's bottom row (accounting for gliding bar gaps)
        let max_blue = (145..160)
            .map(|x| buf[(48 * 180 + x) * 4])
            .max()
            .unwrap_or(0);
        assert!(
            max_blue > 80,
            "1080p monitor bottom edge must render spectrum bars instead of being clipped off (max_blue={})",
            max_blue
        );
    }

    #[test]
    fn wallpaper_boom_blasts_white_and_blackout_clears_buffer() {
        let mut frame = WallpaperFrame::default();
        frame.boom_age_s = Some(0.02);
        let cfg = WallpaperConfig {
            enabled: true,
            brightness: 1.0,
            react_to_boom: true,
            oled_safe: false,
            ..Default::default()
        };
        let mut buf = Vec::new();
        let mut scratch = WallpaperScratch::default();
        render_wallpaper_buffer(
            &frame,
            &cfg,
            0.0,
            OledMotion::compute(0.0, 1.0, false),
            (0, 0, 1920, 1080),
            &[],
            80,
            40,
            &mut scratch,
            &mut buf,
        );
        assert!(buf.iter().all(|&b| b == 255));

        frame.blackout = true;
        render_wallpaper_buffer(
            &frame,
            &cfg,
            0.0,
            OledMotion::compute(0.0, 1.0, false),
            (0, 0, 1920, 1080),
            &[],
            80,
            40,
            &mut scratch,
            &mut buf,
        );
        for px in buf.chunks_exact(4) {
            assert_eq!(px, &[0, 0, 0, 255]);
        }
    }

    #[test]
    fn oled_safe_mode_uses_true_black_caps_boom_and_drifts_over_time() {
        // 1. Default config enables oled_safe
        let default_cfg = WallpaperConfig::default();
        assert!(default_cfg.oled_safe, "OLED-safe mode must be enabled by default");
        assert!(default_cfg.brightness <= 0.65, "default brightness should be OLED-friendly");

        // 2. Silence detection works and wakes up on any signal
        let mut silent = WallpaperFrame::default();
        assert!(is_frame_oled_silent(&silent));
        silent.sub_level = 0.1;
        assert!(!is_frame_oled_silent(&silent));

        // 3. True OLED #000000 black background on all 4 styles when stage is dark / top sky
        let mut frame = WallpaperFrame::default();
        frame.phase = MusicalPhase::Groove;
        let mut buf = Vec::new();
        let mut scratch = WallpaperScratch::default();
        for style in [
            WallpaperStyle::ConcertStage,
            WallpaperStyle::NeonHorizon,
            WallpaperStyle::AuroraRibbon,
            WallpaperStyle::SpectrumBeams,
        ] {
            let cfg = WallpaperConfig {
                enabled: true,
                style,
                brightness: 1.0,
                oled_safe: true,
                ..Default::default()
            };
            let oled = OledMotion::compute(12.5, 1.0, true);
            render_wallpaper_buffer(
                &frame,
                &cfg,
                0.5,
                oled,
                (0, 0, 1920, 1080),
                &[],
                80,
                40,
                &mut scratch,
                &mut buf,
            );
            // Top-left corner (0,0) has zero ambient blue glow in OLED-safe mode -> pure #000000
            assert_eq!(
                &buf[0..4],
                &[0, 0, 0, 255],
                "style {:?} must output exact #000000 true black in unlit OLED background",
                style
            );

            // When OLED silence fade reaches 0.0, EVERY pixel is exact #000000
            let oled_sleep = OledMotion::compute(12.5, 0.0, true);
            render_wallpaper_buffer(
                &frame,
                &cfg,
                0.5,
                oled_sleep,
                (0, 0, 1920, 1080),
                &[],
                80,
                40,
                &mut scratch,
                &mut buf,
            );
            assert!(
                buf.chunks_exact(4).all(|px| px == [0, 0, 0, 255]),
                "style {:?} must output 100% pure #000000 during OLED sleep",
                style
            );
        }

        // 4. OLED boom flash is ABL-capped below full 255 white
        let mut boom_frame = WallpaperFrame::default();
        boom_frame.phase = MusicalPhase::Drop;
        boom_frame.boom_age_s = Some(0.02);
        let oled_cfg = WallpaperConfig {
            enabled: true,
            brightness: 1.0,
            react_to_boom: true,
            oled_safe: true,
            ..Default::default()
        };
        render_wallpaper_buffer(
            &boom_frame,
            &oled_cfg,
            0.0,
            OledMotion::compute(5.0, 1.0, true),
            (0, 0, 1920, 1080),
            &[],
            40,
            20,
            &mut scratch,
            &mut buf,
        );
        let max_rgb = buf
            .chunks_exact(4)
            .flat_map(|px| [px[0], px[1], px[2]])
            .max()
            .unwrap_or(0);
        assert!(
            max_rgb > 60 && max_rgb < 200,
            "OLED boom flash should stay visible yet ABL-capped below 200/255 (got {})",
            max_rgb
        );

        // 5. Drift moves continuously over time across all axes
        let m0 = OledMotion::compute(0.0, 1.0, true);
        let m1 = OledMotion::compute(25.0, 1.0, true);
        assert!((m0.drift_x - m1.drift_x).abs() > 1e-3);
        assert!((m0.drift_y - m1.drift_y).abs() > 1e-3);
        assert!((m0.sun_dx - m1.sun_dx).abs() > 1e-2);
        assert!((m0.grid_x_shift - m1.grid_x_shift).abs() > 0.2);
        assert!((m0.col_shift - m1.col_shift).abs() > 0.2);
        assert!((m0.seg_shift - m1.seg_shift).abs() > 0.2);
    }
}
