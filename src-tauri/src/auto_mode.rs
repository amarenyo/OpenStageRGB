use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::f32::consts::PI;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AutoStyle {
    #[default]
    Concert,
    Club,
    Rave,
    Ambient,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MusicalPhase {
    #[default]
    Silence,
    Chill,
    Groove,
    Buildup,
    Drop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SongVibe {
    #[default]
    Balanced,
    Smooth,
    Energetic,
    Overdrive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum VibeOverride {
    #[default]
    Auto,
    Smooth,
    Balanced,
    Energetic,
    Overdrive,
}

#[derive(Debug, Clone, Copy)]
pub struct CalibrationParams {
    pub smooth_threshold: f32,
    pub rave_min_bpm: f32,
    pub rave_bias: f32,
    pub sub_dominance_min: f32,
}

impl Default for CalibrationParams {
    fn default() -> Self {
        Self {
            smooth_threshold: 0.62,
            rave_min_bpm: 142.0,
            rave_bias: 1.0,
            sub_dominance_min: 0.65,
        }
    }
}

/// Maps `smoothness ∈ [0.0..1.0]` onto a smoothstep calm attenuation factor `∈ [0.0..1.0]`.
/// Energetic / techno songs (`smoothness <= 0.35`) return `0.0` (zero attenuation), while
/// ballads / cinematic songs (`smoothness >= 0.80`) reach `1.0` (full smooth lighting).
#[inline]
pub fn smooth_calm_factor(smoothness: f32) -> f32 {
    if !smoothness.is_finite() {
        return 0.0;
    }
    let x = ((smoothness - 0.35) / 0.45).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
pub fn effective_vibe(auto: &AutoAnalysisState, cfg: &AutoConfig) -> SongVibe {
    if auto.phase == MusicalPhase::Silence {
        return SongVibe::Balanced;
    }
    match cfg.vibe_override {
        VibeOverride::Auto => auto.vibe,
        VibeOverride::Smooth => SongVibe::Smooth,
        VibeOverride::Balanced => SongVibe::Balanced,
        VibeOverride::Energetic => SongVibe::Energetic,
        VibeOverride::Overdrive => SongVibe::Overdrive,
    }
}

#[inline]
pub fn effective_smoothness(auto: &AutoAnalysisState, cfg: &AutoConfig) -> f32 {
    match cfg.vibe_override {
        VibeOverride::Auto => auto.smoothness.clamp(0.0, 1.0),
        VibeOverride::Smooth => 0.92,
        VibeOverride::Balanced => 0.45,
        VibeOverride::Energetic | VibeOverride::Overdrive => 0.08,
    }
}

/// Computes effective Hardstyle / Festival Rave overdrive drive `∈ [0.0..1.0]`.
/// - `Ambient` always returns `0.0`.
/// - `VibeOverride` cleanly locks or suppresses overdrive regardless of style (unless `Ambient`).
/// - `Rave` guarantees high festival drive (`0.65..1.0`) whenever not calmed by a smooth ballad.
/// - `Concert` / `Club` automatically unlock overdrive effects only when genuine Hardstyle plays!
#[inline]
pub fn effective_rave_drive(auto: &AutoAnalysisState, cfg: &AutoConfig) -> f32 {
    if cfg.style == AutoStyle::Ambient {
        return 0.0;
    }
    match cfg.vibe_override {
        VibeOverride::Smooth | VibeOverride::Balanced => return 0.0,
        VibeOverride::Energetic => {
            return if cfg.style == AutoStyle::Rave { 0.65 } else { 0.0 };
        }
        VibeOverride::Overdrive => return 0.92,
        VibeOverride::Auto => {}
    }
    let calm = if cfg.adaptive_smooth {
        smooth_calm_factor(auto.smoothness)
    } else {
        0.0
    };
    let detected = if auto.rave_intensity.is_finite() {
        auto.rave_intensity.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let raw = match cfg.style {
        AutoStyle::Rave => (0.65 + detected * 0.35).clamp(0.0, 1.0),
        AutoStyle::Concert | AutoStyle::Club => detected,
        AutoStyle::Ambient => 0.0,
    };
    (raw * (1.0 - calm)).clamp(0.0, 1.0)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoConfig {
    pub enabled: bool,
    pub style: AutoStyle,
    pub sensitivity: f32,
    pub auto_color_shift: bool,
    pub strobe_on_drops: bool,
    pub adaptive_smooth: bool,
    pub vibe_override: VibeOverride,
    pub smooth_threshold: f32,
    pub rave_min_bpm: f32,
    pub rave_bias: f32,
    pub sub_dominance_min: f32,
}

impl Default for AutoConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            style: AutoStyle::Concert,
            sensitivity: 1.0,
            auto_color_shift: true,
            strobe_on_drops: true,
            adaptive_smooth: true,
            vibe_override: VibeOverride::Auto,
            smooth_threshold: 0.62,
            rave_min_bpm: 142.0,
            rave_bias: 1.0,
            sub_dominance_min: 0.65,
        }
    }
}

impl AutoConfig {
    pub fn sanitized(mut self) -> Self {
        self.sensitivity = if self.sensitivity.is_finite() {
            self.sensitivity.clamp(0.4, 2.2)
        } else {
            1.0
        };
        self.smooth_threshold = if self.smooth_threshold.is_finite() {
            self.smooth_threshold.clamp(0.35, 0.85)
        } else {
            0.62
        };
        self.rave_min_bpm = if self.rave_min_bpm.is_finite() {
            self.rave_min_bpm.clamp(130.0, 170.0)
        } else {
            142.0
        };
        self.rave_bias = if self.rave_bias.is_finite() {
            self.rave_bias.clamp(0.4, 1.6)
        } else {
            1.0
        };
        self.sub_dominance_min = if self.sub_dominance_min.is_finite() {
            self.sub_dominance_min.clamp(0.30, 1.20)
        } else {
            0.65
        };
        self
    }

    pub fn calibration_params(&self) -> CalibrationParams {
        CalibrationParams {
            smooth_threshold: self.smooth_threshold,
            rave_min_bpm: self.rave_min_bpm,
            rave_bias: self.rave_bias,
            sub_dominance_min: self.sub_dominance_min,
        }
    }
}

pub struct AutoConfigStore {
    file_path: PathBuf,
    write_lock: Mutex<()>,
    latest_saved_seq: AtomicU64,
    next_seq: AtomicU64,
}

impl AutoConfigStore {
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
                .join("auto_config.json");
        }
        PathBuf::from("auto_config.json")
    }

    pub fn next_save_seq(&self) -> u64 {
        self.next_seq.fetch_add(1, Ordering::SeqCst)
    }

    pub fn load(&self) -> AutoConfig {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut loaded = fs::read_to_string(&self.file_path)
            .ok()
            .and_then(|txt| serde_json::from_str::<AutoConfig>(&txt).ok())
            .unwrap_or_default()
            .sanitized();
        loaded.enabled = false;
        loaded
    }

    pub fn save_versioned(&self, seq: u64, cfg: &AutoConfig) -> Result<(), String> {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        if seq < self.latest_saved_seq.load(Ordering::Acquire) {
            return Ok(());
        }
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Ordner-Fehler: {}", e))?;
        }
        let json = serde_json::to_string_pretty(cfg)
            .map_err(|e| format!("AutoConfig Fehler: {}", e))?;
        let mut tmp_os = self.file_path.as_os_str().to_os_string();
        tmp_os.push(format!(".{}.tmp", seq));
        let tmp = PathBuf::from(tmp_os);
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

/// Live snapshot consumed both by the Rust LED renderer and UI telemetry.
#[derive(Debug, Clone)]
pub struct AutoAnalysisState {
    pub capturing: bool,
    pub capture_device: String,
    pub capture_error: Option<String>,
    pub phase: MusicalPhase,
    pub sub_level: f32,
    pub low_mid_level: f32,
    pub snare_level: f32,
    pub hat_level: f32,
    pub total_level: f32,
    pub buildup_tension: f32,
    pub buildup_phase: f32,
    pub bpm: f32,
    pub kick_count: u64,
    pub snare_count: u64,
    pub hat_count: u64,
    pub drop_count: u64,
    pub boom_count: u64,
    pub last_kick_at: Option<Instant>,
    pub last_snare_at: Option<Instant>,
    pub last_hat_at: Option<Instant>,
    pub last_drop_at: Option<Instant>,
    pub last_boom_at: Option<Instant>,
    pub drop_entered_at: Option<Instant>,
    pub last_peak_strobe_at: Option<Instant>,
    pub last_audio_at: Option<Instant>,
    pub motion_phase: f32,
    /// Continuous smoothness score: `0.0` = hard techno/club/EDM, `1.0` = smooth ballad/cinematic.
    pub smoothness: f32,
    /// Continuous Hardstyle / Rawstyle / Hardcore festival intensity `∈ [0.0..1.0]`.
    pub rave_intensity: f32,
    /// Surges `0.0..1.0` during rapid Hardstyle kick-rolls / pre-drop machine-gun percussion.
    pub kick_roll_env: f32,
    /// Deep sub-kick onset rate (32-82 Hz) in Hz (rejects electric guitar palm mutes).
    pub deep_kick_rate_hz: f32,
    /// Rhythmic periodicity regularity `∈ [0.0..1.0]` (`1.0` = metronomic 4-on-the-floor).
    pub kick_regularity: f32,
    /// Ratio of deep sub-bass (32-82 Hz) to mid/guitar wall (120-2500 Hz).
    pub sub_mid_ratio: f32,
    pub vibe: SongVibe,
}

impl Default for AutoAnalysisState {
    fn default() -> Self {
        Self {
            capturing: false,
            capture_device: String::new(),
            capture_error: None,
            phase: MusicalPhase::Silence,
            sub_level: 0.0,
            low_mid_level: 0.0,
            snare_level: 0.0,
            hat_level: 0.0,
            total_level: 0.0,
            buildup_tension: 0.0,
            buildup_phase: 0.0,
            bpm: 0.0,
            kick_count: 0,
            snare_count: 0,
            hat_count: 0,
            drop_count: 0,
            boom_count: 0,
            last_kick_at: None,
            last_snare_at: None,
            last_hat_at: None,
            last_drop_at: None,
            last_boom_at: None,
            drop_entered_at: None,
            last_peak_strobe_at: None,
            last_audio_at: None,
            motion_phase: 0.0,
            smoothness: 0.0,
            rave_intensity: 0.0,
            kick_roll_env: 0.0,
            deep_kick_rate_hz: 0.0,
            kick_regularity: 0.0,
            sub_mid_ratio: 0.0,
            vibe: SongVibe::Balanced,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoTelemetry {
    pub enabled: bool,
    pub active: bool,
    pub capturing: bool,
    pub capture_device: String,
    pub capture_error: Option<String>,
    pub style: AutoStyle,
    pub sensitivity: f32,
    pub auto_color_shift: bool,
    pub strobe_on_drops: bool,
    pub adaptive_smooth: bool,
    pub vibe_override: VibeOverride,
    pub smooth_threshold: f32,
    pub rave_min_bpm: f32,
    pub rave_bias: f32,
    pub sub_dominance_min: f32,
    pub phase: MusicalPhase,
    pub vibe: SongVibe,
    pub smoothness: f32,
    pub rave_intensity: f32,
    pub deep_kick_rate_hz: f32,
    pub kick_regularity: f32,
    pub sub_mid_ratio: f32,
    pub sub_level: f32,
    pub low_mid_level: f32,
    pub snare_level: f32,
    pub hat_level: f32,
    pub buildup_tension: f32,
    pub bpm: f32,
    pub kick_flash: bool,
    pub snare_flash: bool,
    pub hat_flash: bool,
    pub drop_flash: bool,
    pub boom_flash: bool,
    pub drop_count: u64,
}

impl AutoAnalysisState {
    /// Returns a decayed copy when WASAPI loopback stops sending callbacks during silence.
    pub fn with_silence_decay(&self, now: Instant) -> Self {
        let mut out = self.clone();
        if let Some(last) = self.last_audio_at {
            let idle_s = now.duration_since(last).as_secs_f32();
            if idle_s > 0.14 {
                let decay = (-(idle_s - 0.14) * 5.0).exp();
                out.sub_level *= decay;
                out.low_mid_level *= decay;
                out.snare_level *= decay;
                out.hat_level *= decay;
                out.total_level *= decay;
                out.kick_roll_env *= decay;
                // Keep buildup_tension alive across pre-drop / Hardstyle fake-drop silence gaps
                if idle_s > 0.75 {
                    out.buildup_tension *= (-(idle_s - 0.75) * 4.0).exp();
                }
                if idle_s > 1.1 {
                    out.phase = MusicalPhase::Silence;
                }
                if idle_s > 1.5 {
                    out.bpm = 0.0;
                    out.smoothness = 0.5;
                    out.rave_intensity = 0.0;
                    out.kick_roll_env = 0.0;
                    out.deep_kick_rate_hz = 0.0;
                    out.kick_regularity = 0.0;
                    out.sub_mid_ratio = 0.0;
                    out.vibe = SongVibe::Balanced;
                }
            }
        }
        out
    }

    pub fn to_telemetry(&self, cfg: &AutoConfig, active: bool, now: Instant) -> AutoTelemetry {
        let decayed = self.with_silence_decay(now);
        let eff_vibe = effective_vibe(&decayed, cfg);
        let eff_smooth = effective_smoothness(&decayed, cfg);
        let eff_rave = effective_rave_drive(&decayed, cfg);
        let recent = |ts: Option<Instant>, ms: u128| {
            ts.is_some_and(|t| now.duration_since(t).as_millis() <= ms)
        };
        AutoTelemetry {
            enabled: cfg.enabled,
            active,
            capturing: decayed.capturing,
            capture_device: decayed.capture_device,
            capture_error: decayed.capture_error,
            style: cfg.style,
            sensitivity: cfg.sensitivity,
            auto_color_shift: cfg.auto_color_shift,
            strobe_on_drops: cfg.strobe_on_drops,
            adaptive_smooth: cfg.adaptive_smooth,
            vibe_override: cfg.vibe_override,
            smooth_threshold: (cfg.smooth_threshold * 100.0).round() / 100.0,
            rave_min_bpm: cfg.rave_min_bpm.round(),
            rave_bias: (cfg.rave_bias * 100.0).round() / 100.0,
            sub_dominance_min: (cfg.sub_dominance_min * 100.0).round() / 100.0,
            phase: decayed.phase,
            vibe: eff_vibe,
            smoothness: (eff_smooth * 100.0).round() / 100.0,
            rave_intensity: (eff_rave * 100.0).round() / 100.0,
            deep_kick_rate_hz: (decayed.deep_kick_rate_hz * 100.0).round() / 100.0,
            kick_regularity: (decayed.kick_regularity * 100.0).round() / 100.0,
            sub_mid_ratio: (decayed.sub_mid_ratio * 100.0).round() / 100.0,
            sub_level: (decayed.sub_level * 100.0).round() / 100.0,
            low_mid_level: (decayed.low_mid_level * 100.0).round() / 100.0,
            snare_level: (decayed.snare_level * 100.0).round() / 100.0,
            hat_level: (decayed.hat_level * 100.0).round() / 100.0,
            buildup_tension: (decayed.buildup_tension * 100.0).round() / 100.0,
            bpm: decayed.bpm.round(),
            kick_flash: recent(decayed.last_kick_at, 130),
            snare_flash: recent(decayed.last_snare_at, 130),
            hat_flash: recent(decayed.last_hat_at, 95),
            drop_flash: recent(decayed.last_drop_at, 900),
            boom_flash: recent(decayed.last_boom_at, 260)
                && !(cfg.adaptive_smooth && smooth_calm_factor(eff_smooth) >= 0.65),
            drop_count: decayed.drop_count,
        }
    }
}

// ---------------------------------------------------------------------------
// 2nd-Order Biquad Filter Bank (RBJ Audio EQ Cookbook, NaN/denormal-safe)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn lowpass(sample_rate: f32, freq_hz: f32, q: f32) -> Self {
        let f = freq_hz.clamp(20.0, sample_rate * 0.45);
        let w0 = 2.0 * PI * f / sample_rate;
        let cos_w = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 - cos_w) * 0.5) / a0,
            b1: (1.0 - cos_w) / a0,
            b2: ((1.0 - cos_w) * 0.5) / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn bandpass(sample_rate: f32, freq_hz: f32, q: f32) -> Self {
        let f = freq_hz.clamp(20.0, sample_rate * 0.45);
        let w0 = 2.0 * PI * f / sample_rate;
        let cos_w = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: alpha / a0,
            b1: 0.0,
            b2: -alpha / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn highpass(sample_rate: f32, freq_hz: f32, q: f32) -> Self {
        let f = freq_hz.clamp(20.0, sample_rate * 0.45);
        let w0 = 2.0 * PI * f / sample_rate;
        let cos_w = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        Self {
            b0: ((1.0 + cos_w) * 0.5) / a0,
            b1: -(1.0 + cos_w) / a0,
            b2: ((1.0 + cos_w) * 0.5) / a0,
            a1: (-2.0 * cos_w) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let x = if x.is_finite() { x } else { 0.0 };
        let y = self.b0 * x + self.z1;
        let z1 = self.b1 * x - self.a1 * y + self.z2;
        let z2 = self.b2 * x - self.a2 * y;
        self.z1 = if !z1.is_finite() || z1.abs() < 1e-20 {
            0.0
        } else {
            z1
        };
        self.z2 = if !z2.is_finite() || z2.abs() < 1e-20 {
            0.0
        } else {
            z2
        };
        if y.is_finite() {
            y
        } else {
            0.0
        }
    }
}

// ---------------------------------------------------------------------------
// Real-Time Beat, Percussion & Musical Drop DSP Analyzer
// ---------------------------------------------------------------------------

const HISTORY_LEN: usize = 120; // ~1.2s at 10ms hop

struct RollingStats {
    values: VecDeque<f32>,
    cap: usize,
}

impl RollingStats {
    fn new(cap: usize) -> Self {
        Self {
            values: VecDeque::with_capacity(cap + 1),
            cap,
        }
    }

    fn push(&mut self, v: f32) {
        if self.values.len() >= self.cap {
            self.values.pop_front();
        }
        self.values.push_back(v);
    }

    fn clear(&mut self) {
        self.values.clear();
    }

    fn mean_and_std(&self) -> (f32, f32) {
        let n = self.values.len();
        if n == 0 {
            return (0.0, 0.0);
        }
        let mean = self.values.iter().sum::<f32>() / n as f32;
        let var = self
            .values
            .iter()
            .map(|&v| {
                let d = v - mean;
                d * d
            })
            .sum::<f32>()
            / n as f32;
        (mean, var.sqrt())
    }
}

pub struct BeatDropAnalyzer {
    hop_samples: usize,
    hop_dt_s: f32,
    dsp_time_ms: f64,

    // Sub-bass bandpass (32 Hz HP -> 125 Hz LP) rejects DC offset & sub-sonic rumble
    sub_hp_filter: Biquad,
    sub_lp_filter: Biquad,
    // Pure sub-kick isolator (32 Hz HP -> 82 Hz LP) rejects 82-330 Hz electric guitar chugs
    deep_sub_hp_filter: Biquad,
    deep_sub_lp_filter: Biquad,
    low_mid_filter: Biquad,
    snare_filter: Biquad,
    hat_filter: Biquad,

    // Per-hop accumulators
    acc_sub: f32,
    acc_deep_sub: f32,
    acc_low_mid: f32,
    acc_snare: f32,
    acc_hat: f32,
    acc_total: f32,
    acc_count: usize,

    // Dynamic auto-gain peak tracker ONLY for display meters & onset flux normalization
    gain_peak: f32,

    // Previous hop normalized energies for spectral flux
    prev_sub: f32,
    prev_snare: f32,
    prev_hat: f32,

    // Adaptive flux history
    sub_flux_hist: RollingStats,
    snare_flux_hist: RollingStats,
    hat_flux_hist: RollingStats,

    // Macro-dynamic envelopes computed on RAW RMS (not AGC-squashed!) so +10dB/+20dB drops
    // are accurately detected at ANY Windows volume without AGC erasing the jump!
    short_raw_energy: f32,
    med_raw_energy: f32,
    long_raw_energy: f32,
    short_raw_sub: f32,
    med_raw_sub: f32,
    peak_raw_sub: f32,
    peak_raw_tot: f32,

    silence_secs: f32,
    rising_secs: f32,
    bass_dropout_secs: f32,
    recent_onset_density: f32,

    // Medium-term song character trackers (~6s window) for Smooth/Ballad vs Techno/EDM detection.
    // Uses 30ms-vs-350ms RMS envelope punch (immune to 10ms window-beating on sustained low bass notes!)
    env_fast_sub: f32,
    env_fast_deep_sub: f32,
    env_fast_snare: f32,
    env_fast_hat: f32,
    env_fast_tot: f32,
    env_slow_sub: f32,
    env_slow_deep_sub: f32,
    env_slow_snare: f32,
    env_slow_hat: f32,
    env_slow_tot: f32,
    deep_sub_ema: f32,
    mid_wall_ema: f32,
    last_punch_kick_ms: f64,
    last_deep_punch_ms: f64,
    last_punch_snare_ms: f64,
    last_punch_hat_ms: f64,
    kick_rate_hz: f32,
    deep_kick_rate_hz: f32,
    perc_rate_hz: f32,
    punch_ema: f32,
    adaptive_smooth_motion: bool,
    calib: CalibrationParams,

    // Sample-clock timestamps (ms) so BPM & cooldowns are immune to OS callback jitter
    last_kick_dsp_ms: f64,
    last_snare_dsp_ms: f64,
    last_hat_dsp_ms: f64,
    last_drop_dsp_ms: f64,
    last_boom_dsp_ms: f64,
    drop_entered_dsp_ms: Option<f64>,
    last_peak_strobe_dsp_ms: f64,

    kick_intervals_ms: VecDeque<f32>,
    pub state: AutoAnalysisState,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct HopEvents {
    pub kick: bool,
    pub snare: bool,
    pub hat: bool,
    pub drop_triggered: bool,
    pub boom: bool,
}

impl BeatDropAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        let hop_samples = ((sr * 0.010).round() as usize).max(64);
        let hop_dt_s = hop_samples as f32 / sr;

        Self {
            hop_samples,
            hop_dt_s,
            dsp_time_ms: 0.0,
            sub_hp_filter: Biquad::highpass(sr, 32.0, 0.707),
            sub_lp_filter: Biquad::lowpass(sr, 125.0, 0.707),
            deep_sub_hp_filter: Biquad::highpass(sr, 32.0, 0.707),
            deep_sub_lp_filter: Biquad::lowpass(sr, 82.0, 0.707),
            low_mid_filter: Biquad::bandpass(sr, 290.0, 1.0),
            snare_filter: Biquad::bandpass(sr, 1450.0, 0.85),
            hat_filter: Biquad::highpass(sr, 4500.0, 0.707),
            acc_sub: 0.0,
            acc_deep_sub: 0.0,
            acc_low_mid: 0.0,
            acc_snare: 0.0,
            acc_hat: 0.0,
            acc_total: 0.0,
            acc_count: 0,
            gain_peak: 0.08,
            prev_sub: 0.0,
            prev_snare: 0.0,
            prev_hat: 0.0,
            sub_flux_hist: RollingStats::new(HISTORY_LEN),
            snare_flux_hist: RollingStats::new(HISTORY_LEN),
            hat_flux_hist: RollingStats::new(HISTORY_LEN),
            short_raw_energy: 0.0,
            med_raw_energy: 0.0,
            long_raw_energy: 0.0,
            short_raw_sub: 0.0,
            med_raw_sub: 0.0,
            peak_raw_sub: 0.0,
            peak_raw_tot: 0.0,
            silence_secs: 2.0,
            rising_secs: 0.0,
            bass_dropout_secs: 0.0,
            recent_onset_density: 0.0,
            env_fast_sub: 0.0,
            env_fast_deep_sub: 0.0,
            env_fast_snare: 0.0,
            env_fast_hat: 0.0,
            env_fast_tot: 0.0,
            env_slow_sub: 0.0,
            env_slow_deep_sub: 0.0,
            env_slow_snare: 0.0,
            env_slow_hat: 0.0,
            env_slow_tot: 0.0,
            deep_sub_ema: 0.0,
            mid_wall_ema: 0.0,
            last_punch_kick_ms: -10_000.0,
            last_deep_punch_ms: -10_000.0,
            last_punch_snare_ms: -10_000.0,
            last_punch_hat_ms: -10_000.0,
            kick_rate_hz: 0.0,
            deep_kick_rate_hz: 0.0,
            perc_rate_hz: 0.0,
            punch_ema: 0.0,
            adaptive_smooth_motion: true,
            calib: CalibrationParams::default(),
            last_kick_dsp_ms: -10_000.0,
            last_snare_dsp_ms: -10_000.0,
            last_hat_dsp_ms: -10_000.0,
            last_drop_dsp_ms: -20_000.0,
            last_boom_dsp_ms: -10_000.0,
            drop_entered_dsp_ms: None,
            last_peak_strobe_dsp_ms: -10_000.0,
            kick_intervals_ms: VecDeque::with_capacity(10),
            state: AutoAnalysisState {
                smoothness: 0.5,
                vibe: SongVibe::Balanced,
                ..AutoAnalysisState::default()
            },
        }
    }

    pub fn set_adaptive_smooth_motion(&mut self, enabled: bool) {
        self.adaptive_smooth_motion = enabled;
    }

    pub fn set_calibration(&mut self, params: CalibrationParams) {
        self.calib = params;
    }

    fn reset_after_long_silence(&mut self) {
        self.gain_peak = 0.06;
        self.prev_sub = 0.0;
        self.prev_snare = 0.0;
        self.prev_hat = 0.0;
        self.sub_flux_hist.clear();
        self.snare_flux_hist.clear();
        self.hat_flux_hist.clear();
        self.short_raw_energy = 0.0;
        self.med_raw_energy = 0.0;
        self.long_raw_energy = 0.0;
        self.short_raw_sub = 0.0;
        self.med_raw_sub = 0.0;
        self.peak_raw_sub = 0.0;
        self.peak_raw_tot = 0.0;
        self.rising_secs = 0.0;
        self.bass_dropout_secs = 0.0;
        self.recent_onset_density = 0.0;
        self.env_fast_sub = 0.0;
        self.env_fast_deep_sub = 0.0;
        self.env_fast_snare = 0.0;
        self.env_fast_hat = 0.0;
        self.env_fast_tot = 0.0;
        self.env_slow_sub = 0.0;
        self.env_slow_deep_sub = 0.0;
        self.env_slow_snare = 0.0;
        self.env_slow_hat = 0.0;
        self.env_slow_tot = 0.0;
        self.deep_sub_ema = 0.0;
        self.mid_wall_ema = 0.0;
        self.kick_rate_hz = 0.0;
        self.deep_kick_rate_hz = 0.0;
        self.perc_rate_hz = 0.0;
        self.punch_ema = 0.0;
        self.drop_entered_dsp_ms = None;
        self.kick_intervals_ms.clear();
        self.state.bpm = 0.0;
        self.state.buildup_tension = 0.0;
        self.state.drop_entered_at = None;
        self.state.phase = MusicalPhase::Silence;
        self.state.smoothness = 0.5;
        self.state.rave_intensity = 0.0;
        self.state.kick_roll_env = 0.0;
        self.state.deep_kick_rate_hz = 0.0;
        self.state.kick_regularity = 0.0;
        self.state.sub_mid_ratio = 0.0;
        self.state.vibe = SongVibe::Balanced;
    }

    /// Feeds interleaved audio frames (`channels >= 1`) into the real-time DSP pipeline.
    pub fn process_interleaved(
        &mut self,
        samples: &[f32],
        channels: usize,
        sensitivity: f32,
        now: Instant,
    ) -> HopEvents {
        let ch = channels.max(1);
        // sqrt(ch) downmix prevents -12 dB attenuation on 5.1/7.1 headsets playing stereo music
        let inv_ch = 1.0 / (ch as f32).sqrt();
        let mut combined = HopEvents::default();

        // If WASAPI stopped sending callbacks during pause/silence, decay internal envelopes
        if let Some(prev_wall) = self.state.last_audio_at {
            let gap_s = now.duration_since(prev_wall).as_secs_f32();
            if gap_s > 1.5 {
                self.reset_after_long_silence();
                self.dsp_time_ms += (gap_s * 1000.0) as f64;
            } else if gap_s > 0.35 {
                let d_med = (-gap_s / 2.6).exp();
                let d_short = (-gap_s / 0.32).exp();
                self.short_raw_energy *= d_short;
                self.short_raw_sub *= d_short;
                self.med_raw_energy *= d_med;
                self.med_raw_sub *= d_med;
                let d_peak = (-gap_s / 8.0).exp();
                self.peak_raw_sub *= d_peak;
                self.peak_raw_tot *= d_peak;
                let d_rate = (-gap_s / 6.0).exp();
                self.kick_rate_hz *= d_rate;
                self.deep_kick_rate_hz *= d_rate;
                self.perc_rate_hz *= d_rate;
                self.punch_ema *= d_rate;
                self.deep_sub_ema *= (-gap_s / 4.0).exp();
                self.mid_wall_ema *= (-gap_s / 4.0).exp();
                let d_fast_sub = (-gap_s / 0.030).exp();
                let d_fast_hi = (-gap_s / 0.018).exp();
                let d_env = (-gap_s / 0.35).exp();
                self.env_fast_sub *= d_fast_sub;
                self.env_fast_deep_sub *= d_fast_sub;
                self.env_fast_snare *= d_fast_hi;
                self.env_fast_hat *= d_fast_hi;
                self.env_fast_tot *= d_fast_sub;
                self.env_slow_sub *= d_env;
                self.env_slow_deep_sub *= d_env;
                self.env_slow_snare *= d_env;
                self.env_slow_hat *= d_env;
                self.env_slow_tot *= d_env;
                self.dsp_time_ms += (gap_s * 1000.0) as f64;
            }
        }

        for frame in samples.chunks_exact(ch) {
            let mut mono = 0.0f32;
            for &s in frame {
                if s.is_finite() {
                    mono += s;
                }
            }
            mono *= inv_ch;

            let sub_hp = self.sub_hp_filter.process(mono);
            let sub = self.sub_lp_filter.process(sub_hp);
            let deep_sub_hp = self.deep_sub_hp_filter.process(mono);
            let deep_sub = self.deep_sub_lp_filter.process(deep_sub_hp);
            let low_mid = self.low_mid_filter.process(mono);
            let snare = self.snare_filter.process(mono);
            let hat = self.hat_filter.process(mono);

            self.acc_sub += sub * sub;
            self.acc_deep_sub += deep_sub * deep_sub;
            self.acc_low_mid += low_mid * low_mid;
            self.acc_snare += snare * snare;
            self.acc_hat += hat * hat;
            self.acc_total += mono * mono;
            self.acc_count += 1;

            if self.acc_count >= self.hop_samples {
                let ev = self.finish_hop(sensitivity, now);
                combined.kick |= ev.kick;
                combined.snare |= ev.snare;
                combined.hat |= ev.hat;
                combined.drop_triggered |= ev.drop_triggered;
                combined.boom |= ev.boom;
            }
        }

        combined
    }

    fn finish_hop(&mut self, sensitivity: f32, now: Instant) -> HopEvents {
        let n = self.acc_count.max(1) as f32;
        let rms_sub = (self.acc_sub / n).sqrt();
        let rms_deep_sub = (self.acc_deep_sub / n).sqrt();
        let rms_low_mid = (self.acc_low_mid / n).sqrt();
        let rms_snare = (self.acc_snare / n).sqrt();
        let rms_hat = (self.acc_hat / n).sqrt();
        let rms_tot = (self.acc_total / n).sqrt();

        self.acc_sub = 0.0;
        self.acc_deep_sub = 0.0;
        self.acc_low_mid = 0.0;
        self.acc_snare = 0.0;
        self.acc_hat = 0.0;
        self.acc_total = 0.0;
        self.acc_count = 0;

        let dt = self.hop_dt_s;
        self.dsp_time_ms += (dt * 1000.0) as f64;
        let t_ms = self.dsp_time_ms;
        let sens = if sensitivity.is_finite() {
            sensitivity.clamp(0.4, 2.2)
        } else {
            1.0
        };
        let mut events = HopEvents::default();

        self.state.last_audio_at = Some(now);

        // Silence check (below noise floor)
        if rms_tot < 0.0020 {
            self.silence_secs += dt;
            let decay = (-dt * 7.0).exp();
            self.state.sub_level *= decay;
            self.state.low_mid_level *= decay;
            self.state.snare_level *= decay;
            self.state.hat_level *= decay;
            self.state.total_level *= decay;
            self.short_raw_energy *= decay;
            self.short_raw_sub *= decay;
            self.med_raw_energy *= (-dt / 2.6).exp();
            self.med_raw_sub *= (-dt / 2.6).exp();
            self.long_raw_energy *= (-dt / 10.0).exp();
            let d_peak = (-dt / 8.0).exp();
            self.peak_raw_sub *= d_peak;
            self.peak_raw_tot *= d_peak;
            self.gain_peak = (self.gain_peak * (-dt * 0.45).exp()).max(0.025);
            self.prev_sub *= decay;
            self.prev_snare *= decay;
            self.prev_hat *= decay;
            let d_rate = (-dt / 6.0).exp();
            self.kick_rate_hz *= d_rate;
            self.deep_kick_rate_hz *= d_rate;
            self.perc_rate_hz *= d_rate;
            self.punch_ema *= d_rate;
            self.deep_sub_ema *= (-dt / 4.0).exp();
            self.mid_wall_ema *= (-dt / 4.0).exp();
            self.env_fast_sub *= decay;
            self.env_fast_deep_sub *= decay;
            self.env_fast_snare *= decay;
            self.env_fast_hat *= decay;
            self.env_fast_tot *= decay;
            let d_slow = (-dt / 0.35).exp();
            self.env_slow_sub *= d_slow;
            self.env_slow_deep_sub *= d_slow;
            self.env_slow_snare *= d_slow;
            self.env_slow_hat *= d_slow;
            self.env_slow_tot *= d_slow;
            self.state.kick_roll_env *= decay;
            self.state.deep_kick_rate_hz = self.deep_kick_rate_hz;

            // Preserve buildup_tension across ~200-750ms pre-drop / Hardstyle fake-drop silence gaps!
            if self.silence_secs > 0.75 {
                self.rising_secs = (self.rising_secs - dt * 2.0).max(0.0);
                self.bass_dropout_secs = (self.bass_dropout_secs - dt * 2.0).max(0.0);
                self.state.buildup_tension *= (-dt * 4.5).exp();
            }

            if self.silence_secs > 1.5 {
                self.reset_after_long_silence();
            } else if self.silence_secs > 1.0 {
                self.state.phase = MusicalPhase::Silence;
            }
            return events;
        }
        self.silence_secs = 0.0;

        // Smooth AGC for normalized display meters & spectral flux
        if rms_tot > self.gain_peak {
            self.gain_peak = self.gain_peak * 0.72 + rms_tot * 0.28;
        } else {
            self.gain_peak = (self.gain_peak * (1.0 - dt * 0.18)).max(0.025);
        }
        let inv_gain = 1.0 / self.gain_peak.max(0.025);

        let sub_n = (rms_sub * inv_gain * 1.35).clamp(0.0, 1.5);
        let low_mid_n = (rms_low_mid * inv_gain * 1.45).clamp(0.0, 1.5);
        let snare_n = (rms_snare * inv_gain * 1.65).clamp(0.0, 1.5);
        let hat_n = (rms_hat * inv_gain * 2.15).clamp(0.0, 1.5);
        let tot_n = (rms_tot * inv_gain).clamp(0.0, 1.4);

        let smooth_band = |cur: f32, target: f32, attack: f32, release: f32| -> f32 {
            let coeff = if target > cur { attack } else { release };
            (cur + (target - cur) * coeff).clamp(0.0, 1.0)
        };
        self.state.sub_level = smooth_band(self.state.sub_level, sub_n.min(1.0), 0.75, 0.20);
        self.state.low_mid_level =
            smooth_band(self.state.low_mid_level, low_mid_n.min(1.0), 0.60, 0.16);
        self.state.snare_level = smooth_band(self.state.snare_level, snare_n.min(1.0), 0.78, 0.24);
        self.state.hat_level = smooth_band(self.state.hat_level, hat_n.min(1.0), 0.80, 0.30);
        self.state.total_level = smooth_band(self.state.total_level, tot_n.min(1.0), 0.45, 0.12);

        // Continuous wrapped motion & build-up phases (immune to frequency-modulation phase jumps!)
        // Smoothly slows down during ballads and accelerates slightly during Hardstyle Overdrive.
        let smooth_speed = if self.adaptive_smooth_motion {
            1.0 - smooth_calm_factor(self.state.smoothness) * 0.56
        } else {
            1.0
        };
        let rave_speed = 1.0 + self.state.rave_intensity * 0.42;
        let speed_boost = (0.35 + self.state.total_level * 1.6 + self.state.sub_level * 0.8)
            * smooth_speed
            * rave_speed;
        self.state.motion_phase = (self.state.motion_phase + dt * speed_boost) % 10_000.0;
        let buildup_hz = 1.2 + self.state.buildup_tension * 4.5;
        self.state.buildup_phase = (self.state.buildup_phase + dt * buildup_hz) % 1.0;

        // Positive spectral flux (captures sharp drum attacks cleanly)
        let sub_flux = (sub_n - self.prev_sub).max(0.0);
        let snare_flux = (snare_n - self.prev_snare).max(0.0);
        let hat_flux = (hat_n - self.prev_hat).max(0.0);
        self.prev_sub = sub_n;
        self.prev_snare = snare_n;
        self.prev_hat = hat_n;

        // Adaptive thresholds BEFORE pushing current hop
        let (sub_mean, sub_std) = self.sub_flux_hist.mean_and_std();
        let (snare_mean, snare_std) = self.snare_flux_hist.mean_and_std();
        let (hat_mean, hat_std) = self.hat_flux_hist.mean_and_std();

        self.sub_flux_hist.push(sub_flux);
        self.snare_flux_hist.push(snare_flux);
        self.hat_flux_hist.push(hat_flux);

        let k_scale = 1.0 / sens;
        let kick_thresh = (sub_mean + (1.35 * k_scale) * sub_std).max(0.045 * k_scale);
        let snare_thresh = (snare_mean + (1.45 * k_scale) * snare_std).max(0.048 * k_scale);
        let hat_thresh = (hat_mean + (1.55 * k_scale) * hat_std).max(0.055 * k_scale);

        // 1. KICK DRUM detection (32-125 Hz punch) using sample-accurate DSP clock.
        //    BPM interval history & kick-roll triggers require genuine deep-sub energy
        //    (32-82 Hz) so electric guitar power chords (82-330 Hz) never fake 155+ BPM.
        self.state.kick_roll_env *= (-dt * 3.8).exp();
        let has_deep_kick_body = rms_deep_sub > 0.012 && rms_deep_sub >= rms_low_mid * 0.14;
        if sub_flux > kick_thresh && sub_n > 0.22 * k_scale && (t_ms - self.last_kick_dsp_ms) >= 150.0
        {
            let ibi_ms = (t_ms - self.last_kick_dsp_ms) as f32;
            if has_deep_kick_body && (280.0..=860.0).contains(&ibi_ms) {
                if self.kick_intervals_ms.len() >= 8 {
                    self.kick_intervals_ms.pop_front();
                }
                self.kick_intervals_ms.push_back(ibi_ms);
                self.state.bpm = estimate_median_bpm(&self.kick_intervals_ms);
            }
            // Rapid Hardstyle kick-rolls (1/8th or 1/16th kicks faster than ~310ms)
            if has_deep_kick_body && (150.0..310.0).contains(&ibi_ms) {
                self.state.kick_roll_env = (self.state.kick_roll_env + 0.48).min(1.0);
            }
            self.last_kick_dsp_ms = t_ms;
            self.state.last_kick_at = Some(now);
            self.state.kick_count = self.state.kick_count.wrapping_add(1);
            self.recent_onset_density = (self.recent_onset_density + 1.0).min(12.0);
            events.kick = true;
        }

        self.state.kick_regularity = if self.kick_intervals_ms.len() >= 3 {
            let n_k = self.kick_intervals_ms.len() as f32;
            let mean = self.kick_intervals_ms.iter().sum::<f32>() / n_k;
            let var = self
                .kick_intervals_ms
                .iter()
                .map(|&v| {
                    let d = v - mean;
                    d * d
                })
                .sum::<f32>()
                / n_k;
            let cv = var.sqrt() / mean.max(1.0);
            (1.0 - cv * 2.8).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // 2. SNARE / CLAP detection (mid/high attack not dominated by pure sub-kick)
        if snare_flux > snare_thresh
            && snare_n > 0.19 * k_scale
            && snare_flux > sub_flux * 0.55
            && (t_ms - self.last_snare_dsp_ms) >= 165.0
        {
            self.last_snare_dsp_ms = t_ms;
            self.state.last_snare_at = Some(now);
            self.state.snare_count = self.state.snare_count.wrapping_add(1);
            self.recent_onset_density = (self.recent_onset_density + 0.9).min(12.0);
            events.snare = true;
        }

        // 3. HI-HAT / CYMBAL transient detection (> 4.5 kHz)
        if hat_flux > hat_thresh && hat_n > 0.17 * k_scale && (t_ms - self.last_hat_dsp_ms) >= 95.0 {
            self.last_hat_dsp_ms = t_ms;
            self.state.last_hat_at = Some(now);
            self.state.hat_count = self.state.hat_count.wrapping_add(1);
            self.recent_onset_density = (self.recent_onset_density + 0.35).min(12.0);
            events.hat = true;
        }

        self.recent_onset_density *= (-dt * 1.1).exp();

        // Smooth-Song / Ballad vs. Techno / EDM character classifier:
        // Compare fast RMS envelopes (30ms for sub to reject 10ms window-beating on sustained low
        // bass/cello notes; 18ms for snare/hat to catch crisp drum attacks!) against 350ms sustained
        // envelopes, with spectral tilt compensation (1.35 / 1.65 / 2.15) and per-band normalization
        // so mastered wall-of-sound EDM/Techno/Dubstep drops stay Energetic while smooth ballads
        // (like Billie Eilish "No Time To Die", even during loud orchestral swells) stay Smooth!
        let a_fast_sub = 1.0 - (-dt / 0.030).exp();
        let a_fast_hi = 1.0 - (-dt / 0.018).exp();
        let a_slow = 1.0 - (-dt / 0.350).exp();
        self.env_fast_sub += a_fast_sub * (rms_sub - self.env_fast_sub);
        self.env_fast_deep_sub += a_fast_sub * (rms_deep_sub - self.env_fast_deep_sub);
        self.env_fast_snare += a_fast_hi * (rms_snare - self.env_fast_snare);
        self.env_fast_hat += a_fast_hi * (rms_hat - self.env_fast_hat);
        self.env_fast_tot += a_fast_sub * (rms_tot - self.env_fast_tot);
        self.env_slow_sub += a_slow * (rms_sub - self.env_slow_sub);
        self.env_slow_deep_sub += a_slow * (rms_deep_sub - self.env_slow_deep_sub);
        self.env_slow_snare += a_slow * (rms_snare - self.env_slow_snare);
        self.env_slow_hat += a_slow * (rms_hat - self.env_slow_hat);
        self.env_slow_tot += a_slow * (rms_tot - self.env_slow_tot);

        // Spectral balance: deep sub kick (32-82 Hz) vs. sustained mid/guitar wall
        let a_bal = 1.0 - (-dt / 0.85).exp();
        self.deep_sub_ema += a_bal * (rms_deep_sub - self.deep_sub_ema);
        let mid_raw = rms_low_mid * 0.72 + rms_snare * 0.48;
        self.mid_wall_ema += a_bal * (mid_raw - self.mid_wall_ema);
        self.state.sub_mid_ratio =
            (self.deep_sub_ema / self.mid_wall_ema.max(0.004)).clamp(0.0, 4.0);

        let norm_tot = self.env_slow_tot.max(rms_tot * 0.25).max(0.006);
        let sub_ref = (self.env_slow_sub * 0.55 + norm_tot * 0.45).max(0.005);
        let deep_sub_ref = (self.env_slow_deep_sub * 0.55 + norm_tot * 0.45).max(0.004);
        let snare_ref = (self.env_slow_snare * 0.55 + norm_tot * 0.45).max(0.005);
        let hat_ref = (self.env_slow_hat * 0.55 + norm_tot * 0.45).max(0.004);

        let sub_punch = (((self.env_fast_sub - self.env_slow_sub * 1.08) * 1.35) / sub_ref).max(0.0);
        let deep_sub_punch =
            (((self.env_fast_deep_sub - self.env_slow_deep_sub * 1.08) * 1.45) / deep_sub_ref)
                .max(0.0);
        let snare_punch =
            (((self.env_fast_snare - self.env_slow_snare * 1.08) * 1.65) / snare_ref).max(0.0);
        let hat_punch = (((self.env_fast_hat - self.env_slow_hat * 1.08) * 2.15) / hat_ref).max(0.0);
        let tot_punch = ((self.env_fast_tot - self.env_slow_tot * 1.08) / norm_tot).max(0.0);

        const RATE_TAU_S: f32 = 6.0;
        let rate_decay = (-dt / RATE_TAU_S).exp();
        self.kick_rate_hz *= rate_decay;
        self.deep_kick_rate_hz *= rate_decay;
        self.perc_rate_hz *= rate_decay;

        if sub_punch > 0.24 && (t_ms - self.last_punch_kick_ms) >= 220.0 {
            self.last_punch_kick_ms = t_ms;
            self.kick_rate_hz = (self.kick_rate_hz + 1.0 / RATE_TAU_S).min(6.0);
            self.perc_rate_hz = (self.perc_rate_hz + 1.0 / RATE_TAU_S).min(14.0);
        }
        if deep_sub_punch > 0.22 && (t_ms - self.last_deep_punch_ms) >= 220.0 {
            self.last_deep_punch_ms = t_ms;
            self.deep_kick_rate_hz = (self.deep_kick_rate_hz + 1.0 / RATE_TAU_S).min(6.0);
        }
        self.state.deep_kick_rate_hz = self.deep_kick_rate_hz;

        if snare_punch > 0.22 && (t_ms - self.last_punch_snare_ms) >= 180.0 {
            self.last_punch_snare_ms = t_ms;
            self.perc_rate_hz = (self.perc_rate_hz + 0.95 / RATE_TAU_S).min(14.0);
        }
        if hat_punch > 0.16 && (t_ms - self.last_punch_hat_ms) >= 110.0 {
            self.last_punch_hat_ms = t_ms;
            self.perc_rate_hz = (self.perc_rate_hz + 0.55 / RATE_TAU_S).min(14.0);
        }

        let hop_punch = (sub_punch + snare_punch + hat_punch * 0.8 + tot_punch * 0.5).clamp(0.0, 2.5);
        let alpha_punch = 1.0 - (-dt / 4.5).exp();
        self.punch_ema += alpha_punch * (hop_punch - self.punch_ema);

        let kick_drive = ((self.kick_rate_hz - 0.55) / 1.05).clamp(0.0, 1.0);
        let perc_drive = ((self.perc_rate_hz - 1.10) / 2.00).clamp(0.0, 1.0);
        let punch_drive = ((self.punch_ema - 0.045) / 0.175).clamp(0.0, 1.0);
        let tempo_boost = if self.state.bpm >= 108.0 && self.deep_kick_rate_hz >= 0.85 {
            ((self.state.bpm - 104.0) / 30.0).clamp(0.0, 1.0) * 0.22
        } else {
            0.0
        };
        let rhythm_intensity =
            (kick_drive * 0.42 + perc_drive * 0.38 + punch_drive * 0.28 + tempo_boost)
                .clamp(0.0, 1.0);
        let target_smooth = (1.0 - rhythm_intensity).clamp(0.0, 1.0);

        // Asymmetric smoothing: calm down slowly (3.8s, resists brief techno breakdowns)
        // and energize slightly faster (1.8s) when a real club/techno beat kicks in.
        let smooth_tau = if target_smooth > self.state.smoothness {
            3.8
        } else {
            1.8
        };
        let alpha_smooth = 1.0 - (-dt / smooth_tau).exp();
        self.state.smoothness = (self.state.smoothness
            + alpha_smooth * (target_smooth - self.state.smoothness))
            .clamp(0.0, 1.0);

        // Hardstyle / Rawstyle / Hardcore Overdrive detector: requires true fast deep sub-kicks
        // (32-82 Hz), dominant sub-vs-mid balance (rejects electric guitar walls!), and steady timing.
        let min_bpm = self.calib.rave_min_bpm.clamp(130.0, 170.0);
        let fast_bpm = if self.state.bpm >= min_bpm && self.deep_kick_rate_hz >= 1.55 {
            ((self.state.bpm - min_bpm) / 20.0).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let hard_kick_rate = ((self.deep_kick_rate_hz - 1.85) / 0.72).clamp(0.0, 1.0);
        let heavy_perc = ((self.perc_rate_hz - 2.30) / 2.20).clamp(0.0, 1.0);
        let heavy_punch = ((self.punch_ema - 0.14) / 0.22).clamp(0.0, 1.0);
        let crunch_drive = ((self.state.sub_level * 0.68
            + self.state.snare_level * 0.24
            - 0.34)
            / 0.44)
            .clamp(0.0, 1.0);
        let sub_min = self.calib.sub_dominance_min.clamp(0.25, 1.25);
        let sub_dom_gate = ((self.state.sub_mid_ratio - sub_min * 0.72)
            / (sub_min * 0.55).max(0.12))
            .clamp(0.0, 1.0);
        let regularity_gate = if self.kick_intervals_ms.len() >= 3 {
            0.30 + 0.70 * ((self.state.kick_regularity - 0.30) / 0.45).clamp(0.0, 1.0)
        } else {
            0.45
        };
        let non_smooth_gate = (1.0 - self.state.smoothness * 1.45).clamp(0.0, 1.0);
        let raw_rave = (fast_bpm * 0.38
            + hard_kick_rate * 0.34
            + heavy_perc * 0.16
            + heavy_punch * 0.16
            + crunch_drive * 0.14)
            .clamp(0.0, 1.0);
        let target_rave = (raw_rave
            * self.calib.rave_bias.clamp(0.4, 1.6)
            * non_smooth_gate
            * sub_dom_gate
            * regularity_gate)
            .clamp(0.0, 1.0);
        let rave_tau = if target_rave > self.state.rave_intensity {
            2.0
        } else {
            3.5
        };
        let alpha_rave = 1.0 - (-dt / rave_tau).exp();
        self.state.rave_intensity = (self.state.rave_intensity
            + alpha_rave * (target_rave - self.state.rave_intensity))
            .clamp(0.0, 1.0);

        if self.recent_onset_density > 5.2 && self.state.rave_intensity > 0.35 && has_deep_kick_body
        {
            self.state.kick_roll_env = (self.state.kick_roll_env + dt * 1.4).min(1.0);
        }

        let smooth_enter = self.calib.smooth_threshold.clamp(0.35, 0.85);
        let smooth_exit = (smooth_enter - 0.08).max(0.25);
        let smooth_high = (smooth_enter + 0.02).min(0.92);

        // Hysteresis deadband prevents rapid UI/mode flickering near boundaries
        self.state.vibe = match self.state.vibe {
            SongVibe::Smooth => {
                if self.state.rave_intensity >= 0.65 && self.state.smoothness <= 0.25 {
                    SongVibe::Overdrive
                } else if self.state.smoothness < 0.30 {
                    SongVibe::Energetic
                } else if self.state.smoothness < smooth_exit {
                    SongVibe::Balanced
                } else {
                    SongVibe::Smooth
                }
            }
            SongVibe::Overdrive => {
                if self.state.smoothness > smooth_high {
                    SongVibe::Smooth
                } else if self.state.rave_intensity < 0.48 {
                    if self.state.smoothness > 0.38 {
                        SongVibe::Balanced
                    } else {
                        SongVibe::Energetic
                    }
                } else {
                    SongVibe::Overdrive
                }
            }
            SongVibe::Energetic => {
                if self.state.smoothness > smooth_high {
                    SongVibe::Smooth
                } else if self.state.rave_intensity >= 0.65 && self.state.smoothness <= 0.25 {
                    SongVibe::Overdrive
                } else if self.state.smoothness > 0.38 {
                    SongVibe::Balanced
                } else {
                    SongVibe::Energetic
                }
            }
            SongVibe::Balanced => {
                if self.state.smoothness >= smooth_enter {
                    SongVibe::Smooth
                } else if self.state.rave_intensity >= 0.65 && self.state.smoothness <= 0.25 {
                    SongVibe::Overdrive
                } else if self.state.smoothness <= 0.30 {
                    SongVibe::Energetic
                } else {
                    SongVibe::Balanced
                }
            }
        };

        // Multi-timescale RAW RMS energy envelopes (volume-invariant ratios, never squashed by AGC!)
        let alpha_short = 1.0 - (-dt / 0.30).exp();
        let alpha_med = 1.0 - (-dt / 2.8).exp();
        let alpha_long = 1.0 - (-dt / 12.0).exp();

        self.short_raw_energy += alpha_short * (rms_tot - self.short_raw_energy);
        self.med_raw_energy += alpha_med * (rms_tot - self.med_raw_energy);
        self.long_raw_energy += alpha_long * (rms_tot - self.long_raw_energy);

        self.short_raw_sub += alpha_short * (rms_sub - self.short_raw_sub);
        self.med_raw_sub += alpha_med * (rms_sub - self.med_raw_sub);

        // Pre-drop Build-Up detectors:
        // (A) Rising raw energy + dense snare/hat rolls
        if self.short_raw_energy > self.med_raw_energy * 1.08 && self.recent_onset_density > 1.8 {
            self.rising_secs = (self.rising_secs + dt).min(8.0);
        } else {
            self.rising_secs = (self.rising_secs - dt * 1.5).max(0.0);
        }

        // (B) Classic pre-drop bass cutout (mids/highs active while sub-bass dropped out)
        let mids_active = snare_n + low_mid_n > 0.36;
        let bass_cut = self.short_raw_sub < self.med_raw_sub * 0.52 && sub_n < 0.28;
        if mids_active && bass_cut && self.med_raw_energy > 0.008 {
            self.bass_dropout_secs = (self.bass_dropout_secs + dt).min(6.0);
        } else {
            self.bass_dropout_secs = (self.bass_dropout_secs - dt * 2.5).max(0.0);
        }

        // Musical Phase State Machine
        // Scale ONLY the excess above 1.0 so sensitivity never lowers thresholds below 1.0!
        let sub_jump_ratio = 1.0 + 0.55 * k_scale;
        let energy_jump_ratio = 1.0 + 0.28 * k_scale;
        let drop_cooldown_ok = (t_ms - self.last_drop_dsp_ms) >= 5_500.0;
        let kick_recent = (t_ms - self.last_kick_dsp_ms) <= 130.0;

        let energy_jump = self.short_raw_energy > 0.012
            && self.short_raw_sub > (self.med_raw_sub * sub_jump_ratio).max(0.008)
            && self.short_raw_energy > (self.med_raw_energy * energy_jump_ratio).max(0.014)
            && self.short_raw_energy > self.long_raw_energy * (1.0 + 0.10 * k_scale)
            && sub_n > 0.38 * k_scale
            && kick_recent;

        let buildup_release_drop = self.state.phase == MusicalPhase::Buildup
            && self.state.buildup_tension > 0.38
            && self.short_raw_sub > self.med_raw_sub * (1.0 + 0.22 * k_scale)
            && sub_n > 0.45 * k_scale
            && events.kick;

        if drop_cooldown_ok && (energy_jump || buildup_release_drop) {
            self.state.phase = MusicalPhase::Drop;
            self.last_drop_dsp_ms = t_ms;
            self.drop_entered_dsp_ms = Some(t_ms);
            self.state.last_drop_at = Some(now);
            self.state.drop_entered_at = Some(now);
            self.state.drop_count = self.state.drop_count.wrapping_add(1);
            self.state.buildup_tension = 0.0;
            self.rising_secs = 0.0;
            self.bass_dropout_secs = 0.0;
            events.drop_triggered = true;
        } else {
            match self.state.phase {
                MusicalPhase::Drop => {
                    let drop_age_s = self
                        .drop_entered_dsp_ms
                        .map(|t0| ((t_ms - t0) / 1000.0) as f32)
                        .unwrap_or(10.0);

                    // Peak strobe burst when kick & snare hit within 45ms of each other during heavy Drop,
                    // OR bar-locked every 8th kick / rapid kick-roll during Hardstyle Overdrive!
                    let kick_and_snare_close = (t_ms - self.last_kick_dsp_ms) <= 45.0
                        && (t_ms - self.last_snare_dsp_ms) <= 45.0;
                    let overdrive_active = self.state.rave_intensity >= 0.55;
                    let strobe_cooldown_ms = if overdrive_active { 1_200.0 } else { 2_200.0 };
                    let hardstyle_bar_strobe = overdrive_active
                        && drop_age_s > 0.55
                        && ((events.kick && self.state.kick_count % 8 == 0 && sub_n > 0.45)
                            || self.state.kick_roll_env > 0.45);
                    if ((kick_and_snare_close
                        && (events.kick || events.snare)
                        && sub_n > 0.62
                        && drop_age_s > 1.1)
                        || hardstyle_bar_strobe)
                        && (t_ms - self.last_peak_strobe_dsp_ms) >= strobe_cooldown_ms
                    {
                        self.last_peak_strobe_dsp_ms = t_ms;
                        self.state.last_peak_strobe_at = Some(now);
                    }

                    // Exit Drop when energy falls into a breakdown/verse (after min 3.5s hold)
                    let energy_dropped = self.short_raw_energy < self.long_raw_energy * 0.72
                        || self.short_raw_sub < self.med_raw_sub * 0.45;
                    if (drop_age_s > 3.5 && energy_dropped) || drop_age_s > 24.0 {
                        self.state.phase = MusicalPhase::Groove;
                        self.drop_entered_dsp_ms = None;
                        self.state.drop_entered_at = None;
                    }
                }
                _ => {
                    let in_buildup = self.rising_secs > 0.75 || self.bass_dropout_secs > 0.60;
                    let beat_recent = (t_ms - self.last_kick_dsp_ms) <= 1_500.0
                        || (t_ms - self.last_snare_dsp_ms) <= 1_500.0;

                    if in_buildup {
                        self.state.phase = MusicalPhase::Buildup;
                        let target_tension = ((self.rising_secs / 3.0)
                            .max(self.bass_dropout_secs / 2.2))
                        .clamp(0.15, 1.0);
                        self.state.buildup_tension +=
                            (target_tension - self.state.buildup_tension) * 0.15;
                    } else if beat_recent && self.state.total_level > 0.24 {
                        self.state.phase = MusicalPhase::Groove;
                        self.state.buildup_tension *= 0.88;
                    } else {
                        self.state.phase = MusicalPhase::Chill;
                        self.state.buildup_tension *= 0.85;
                    }
                }
            }
        }

        // 4. MASSIVE "BUUM!" IMPACT DETECTION -> full-strip 100% pure white flash
        let boom_cooldown_ok = (t_ms - self.last_boom_dsp_ms) >= 950.0;
        let smashes_recent_peaks = self.peak_raw_sub > 0.004
            && self.peak_raw_tot > 0.004
            && rms_sub > self.peak_raw_sub * (1.0 + 0.24 * k_scale)
            && rms_tot > self.peak_raw_tot * (1.0 + 0.14 * k_scale);
        let cold_start_slam = self.peak_raw_sub <= 0.004 && rms_sub > 0.08 && rms_tot > 0.10;

        let massive_bass_slam = boom_cooldown_ok
            && rms_tot > 0.015
            && rms_sub > 0.010
            && (events.kick || sub_flux > kick_thresh * 1.35)
            && sub_flux > (sub_mean + (2.15 * k_scale) * sub_std).max(0.13 * k_scale)
            && sub_n >= (0.80 * k_scale).clamp(0.55, 1.05)
            && tot_n >= (0.76 * k_scale).clamp(0.55, 1.05)
            && (smashes_recent_peaks || cold_start_slam);

        if events.drop_triggered || massive_bass_slam {
            self.last_boom_dsp_ms = t_ms;
            self.state.last_boom_at = Some(now);
            self.state.boom_count = self.state.boom_count.wrapping_add(1);
            events.boom = true;
        }

        // Track recent sub & broadband peaks AFTER boom evaluation (fast attack, slow 8s decay
        // so uniform steady beats never falsely trigger, while true massive slams stand out!)
        let d_peak = (-dt / 8.0).exp();
        if rms_sub > self.peak_raw_sub {
            self.peak_raw_sub = self.peak_raw_sub * 0.15 + rms_sub * 0.85;
        } else {
            self.peak_raw_sub *= d_peak;
        }
        if rms_tot > self.peak_raw_tot {
            self.peak_raw_tot = self.peak_raw_tot * 0.15 + rms_tot * 0.85;
        } else {
            self.peak_raw_tot *= d_peak;
        }

        events
    }
}

fn estimate_median_bpm(intervals_ms: &VecDeque<f32>) -> f32 {
    if intervals_ms.len() < 3 {
        return 0.0;
    }
    let mut sorted: Vec<f32> = intervals_ms.iter().copied().collect();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_ms = sorted[sorted.len() / 2];
    if median_ms <= 1.0 {
        return 0.0;
    }
    (60_000.0 / median_ms).clamp(70.0, 205.0)
}

// ---------------------------------------------------------------------------
// Background WASAPI Loopback Capture Manager (auto-starts only when Auto Mode is ON)
// ---------------------------------------------------------------------------

struct CalibrationAtomics {
    smooth_threshold_bits: AtomicU32,
    rave_min_bpm_bits: AtomicU32,
    rave_bias_bits: AtomicU32,
    sub_dominance_min_bits: AtomicU32,
}

impl CalibrationAtomics {
    fn new(defaults: CalibrationParams) -> Self {
        Self {
            smooth_threshold_bits: AtomicU32::new(defaults.smooth_threshold.to_bits()),
            rave_min_bpm_bits: AtomicU32::new(defaults.rave_min_bpm.to_bits()),
            rave_bias_bits: AtomicU32::new(defaults.rave_bias.to_bits()),
            sub_dominance_min_bits: AtomicU32::new(defaults.sub_dominance_min.to_bits()),
        }
    }

    fn store(&self, p: CalibrationParams) {
        self.smooth_threshold_bits
            .store(p.smooth_threshold.to_bits(), Ordering::Relaxed);
        self.rave_min_bpm_bits
            .store(p.rave_min_bpm.to_bits(), Ordering::Relaxed);
        self.rave_bias_bits
            .store(p.rave_bias.to_bits(), Ordering::Relaxed);
        self.sub_dominance_min_bits
            .store(p.sub_dominance_min.to_bits(), Ordering::Relaxed);
    }

    fn load(&self) -> CalibrationParams {
        CalibrationParams {
            smooth_threshold: f32::from_bits(self.smooth_threshold_bits.load(Ordering::Relaxed)),
            rave_min_bpm: f32::from_bits(self.rave_min_bpm_bits.load(Ordering::Relaxed)),
            rave_bias: f32::from_bits(self.rave_bias_bits.load(Ordering::Relaxed)),
            sub_dominance_min: f32::from_bits(self.sub_dominance_min_bits.load(Ordering::Relaxed)),
        }
    }
}

pub struct AutoAudioCapture {
    pub state: Arc<Mutex<AutoAnalysisState>>,
    enabled_flag: Arc<AtomicBool>,
    sensitivity_bits: Arc<AtomicU32>,
    adaptive_smooth_flag: Arc<AtomicBool>,
    calibration: Arc<CalibrationAtomics>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl AutoAudioCapture {
    pub fn start<F>(on_beat_wakeup: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let state = Arc::new(Mutex::new(AutoAnalysisState::default()));
        let enabled_flag = Arc::new(AtomicBool::new(false));
        let sensitivity_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
        let adaptive_smooth_flag = Arc::new(AtomicBool::new(true));
        let calibration = Arc::new(CalibrationAtomics::new(CalibrationParams::default()));
        let running = Arc::new(AtomicBool::new(true));
        let wake = Arc::new((Mutex::new(false), Condvar::new()));

        let state_bg = Arc::clone(&state);
        let enabled_bg = Arc::clone(&enabled_flag);
        let sens_bg = Arc::clone(&sensitivity_bits);
        let smooth_bg = Arc::clone(&adaptive_smooth_flag);
        let calib_bg = Arc::clone(&calibration);
        let running_bg = Arc::clone(&running);
        let wake_bg = Arc::clone(&wake);
        let on_beat = Arc::new(on_beat_wakeup);

        let handle = thread::Builder::new()
            .name("wasapi-auto-capture".to_string())
            .spawn(move || {
                capture_manager_loop(
                    state_bg,
                    enabled_bg,
                    sens_bg,
                    smooth_bg,
                    calib_bg,
                    running_bg,
                    wake_bg,
                    on_beat,
                );
            })
            .ok();

        Self {
            state,
            enabled_flag,
            sensitivity_bits,
            adaptive_smooth_flag,
            calibration,
            running,
            wake,
            handle: Mutex::new(handle),
        }
    }

    pub fn update_config(&self, cfg: AutoConfig) {
        let cfg = cfg.sanitized();
        self.sensitivity_bits
            .store(cfg.sensitivity.to_bits(), Ordering::Relaxed);
        // Ambient style already applies its own slow motion multipliers — avoid double-slowing!
        self.adaptive_smooth_flag.store(
            cfg.adaptive_smooth && cfg.style != AutoStyle::Ambient,
            Ordering::Relaxed,
        );
        self.calibration.store(cfg.calibration_params());
        self.enabled_flag.store(cfg.enabled, Ordering::SeqCst);
        if let Ok(mut flag) = self.wake.0.lock() {
            *flag = true;
            self.wake.1.notify_all();
        }
    }

    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Ok(mut flag) = self.wake.0.lock() {
            *flag = true;
            self.wake.1.notify_all();
        }
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}

fn capture_manager_loop<F>(
    shared_state: Arc<Mutex<AutoAnalysisState>>,
    enabled_flag: Arc<AtomicBool>,
    sensitivity_bits: Arc<AtomicU32>,
    adaptive_smooth_flag: Arc<AtomicBool>,
    calibration: Arc<CalibrationAtomics>,
    running: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    on_beat: Arc<F>,
) where
    F: Fn() + Send + Sync + 'static,
{
    let host = cpal::default_host();
    let mut active_stream: Option<cpal::Stream> = None;
    let mut active_device_name = String::new();
    let mut was_enabled = false;
    let stream_errored = Arc::new(AtomicBool::new(false));

    while running.load(Ordering::SeqCst) {
        let enabled = enabled_flag.load(Ordering::SeqCst);

        if !enabled {
            let had_stream = active_stream.take().is_some();
            if had_stream || was_enabled {
                active_device_name.clear();
                let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                *st = AutoAnalysisState::default();
            }
            was_enabled = false;
            wait_wake(&wake, Duration::from_millis(400));
            continue;
        }
        was_enabled = true;

        let default_dev = host.default_output_device();
        let desired_name = default_dev
            .as_ref()
            .and_then(|d| d.name().ok())
            .unwrap_or_default();

        let needs_rebuild = active_stream.is_none()
            || stream_errored.swap(false, Ordering::SeqCst)
            || (!desired_name.is_empty() && desired_name != active_device_name);

        if needs_rebuild {
            active_stream = None;
            if let Some(device) = default_dev {
                match open_loopback_stream(
                    &device,
                    Arc::clone(&shared_state),
                    Arc::clone(&sensitivity_bits),
                    Arc::clone(&adaptive_smooth_flag),
                    Arc::clone(&calibration),
                    Arc::clone(&stream_errored),
                    Arc::clone(&on_beat),
                ) {
                    Ok(stream) => {
                        active_device_name = desired_name.clone();
                        active_stream = Some(stream);
                        let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                        st.capturing = true;
                        st.capture_device = desired_name;
                        st.capture_error = None;
                    }
                    Err(err) => {
                        let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                        st.capturing = false;
                        st.capture_error = Some(err);
                    }
                }
            } else {
                let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
                st.capturing = false;
                st.capture_error = Some("Kein Windows-Audio-Ausgabegerät gefunden".to_string());
            }
        }

        wait_wake(&wake, Duration::from_millis(1200));
    }

    drop(active_stream);
}

fn wait_wake(wake: &(Mutex<bool>, Condvar), dur: Duration) {
    let mut guard = wake.0.lock().unwrap_or_else(|e| e.into_inner());
    if !*guard {
        let (mut g, _) = wake
            .1
            .wait_timeout(guard, dur)
            .unwrap_or_else(|e| e.into_inner());
        *g = false;
    } else {
        *guard = false;
    }
}

fn open_loopback_stream<F>(
    device: &cpal::Device,
    shared_state: Arc<Mutex<AutoAnalysisState>>,
    sensitivity_bits: Arc<AtomicU32>,
    adaptive_smooth_flag: Arc<AtomicBool>,
    calibration: Arc<CalibrationAtomics>,
    stream_errored: Arc<AtomicBool>,
    on_beat: Arc<F>,
) -> Result<cpal::Stream, String>
where
    F: Fn() + Send + Sync + 'static,
{
    let supported = device
        .default_output_config()
        .map_err(|e| format!("Audio-Konfiguration nicht lesbar: {}", e))?;
    let sample_format = supported.sample_format();
    let stream_cfg: cpal::StreamConfig = supported.into();
    let sample_rate = stream_cfg.sample_rate.0;
    let channels = stream_cfg.channels as usize;

    let mut analyzer = BeatDropAnalyzer::new(sample_rate);
    // Pre-allocated scratch buffer for integer -> f32 conversion (zero allocs in audio callback)
    let mut f32_scratch: Vec<f32> = Vec::with_capacity(4096);

    let err_flag = Arc::clone(&stream_errored);
    let err_cb = move |_err| {
        err_flag.store(true, Ordering::SeqCst);
    };

    // Real-time audio callback: lock-free sensitivity & calibration read, zero heap allocations!
    let mut handle_f32 = move |data: &[f32]| {
        let sens = f32::from_bits(sensitivity_bits.load(Ordering::Relaxed));
        analyzer.set_adaptive_smooth_motion(adaptive_smooth_flag.load(Ordering::Relaxed));
        analyzer.set_calibration(calibration.load());
        let now = Instant::now();
        let events = analyzer.process_interleaved(data, channels, sens, now);

        {
            let mut st = shared_state.lock().unwrap_or_else(|e| e.into_inner());
            let prev_capturing = st.capturing;
            let prev_dev = std::mem::take(&mut st.capture_device);
            *st = analyzer.state.clone();
            st.capturing = prev_capturing;
            st.capture_device = prev_dev;
            st.capture_error = None;
        }

        if events.kick || events.snare || events.drop_triggered || events.boom {
            on_beat();
        }
    };

    let stream = match sample_format {
        SampleFormat::F32 => device
            .build_input_stream(
                &stream_cfg,
                move |data: &[f32], _| handle_f32(data),
                err_cb,
                None,
            )
            .map_err(|e| format!("WASAPI Loopback (F32) Fehler: {}", e))?,
        SampleFormat::I16 => device
            .build_input_stream(
                &stream_cfg,
                move |data: &[i16], _| {
                    f32_scratch.clear();
                    f32_scratch.extend(data.iter().map(|&s| s as f32 / 32768.0));
                    handle_f32(&f32_scratch);
                },
                err_cb,
                None,
            )
            .map_err(|e| format!("WASAPI Loopback (I16) Fehler: {}", e))?,
        SampleFormat::I32 => device
            .build_input_stream(
                &stream_cfg,
                move |data: &[i32], _| {
                    f32_scratch.clear();
                    f32_scratch.extend(data.iter().map(|&s| s as f32 / 2_147_483_648.0));
                    handle_f32(&f32_scratch);
                },
                err_cb,
                None,
            )
            .map_err(|e| format!("WASAPI Loopback (I32) Fehler: {}", e))?,
        SampleFormat::U16 => device
            .build_input_stream(
                &stream_cfg,
                move |data: &[u16], _| {
                    f32_scratch.clear();
                    f32_scratch.extend(data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0));
                    handle_f32(&f32_scratch);
                },
                err_cb,
                None,
            )
            .map_err(|e| format!("WASAPI Loopback (U16) Fehler: {}", e))?,
        SampleFormat::U8 => device
            .build_input_stream(
                &stream_cfg,
                move |data: &[u8], _| {
                    f32_scratch.clear();
                    f32_scratch.extend(data.iter().map(|&s| (s as f32 - 128.0) / 128.0));
                    handle_f32(&f32_scratch);
                },
                err_cb,
                None,
            )
            .map_err(|e| format!("WASAPI Loopback (U8) Fehler: {}", e))?,
        SampleFormat::I64 => device
            .build_input_stream(
                &stream_cfg,
                move |data: &[i64], _| {
                    f32_scratch.clear();
                    f32_scratch.extend(
                        data.iter()
                            .map(|&s| (s as f64 / 9_223_372_036_854_775_808.0) as f32),
                    );
                    handle_f32(&f32_scratch);
                },
                err_cb,
                None,
            )
            .map_err(|e| format!("WASAPI Loopback (I64) Fehler: {}", e))?,
        other => {
            return Err(format!("Nicht unterstütztes Audio-Format: {:?}", other));
        }
    };

    stream
        .play()
        .map_err(|e| format!("WASAPI Loopback Start fehlgeschlagen: {}", e))?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synth_sine(sr: u32, freq: f32, dur_ms: usize, amp: f32) -> Vec<f32> {
        let count = (sr as usize * dur_ms) / 1000;
        (0..count)
            .map(|i| {
                let t = i as f32 / sr as f32;
                (2.0 * PI * freq * t).sin() * amp
            })
            .collect()
    }

    #[test]
    fn detects_kick_and_snare_beats_separately() {
        let sr = 48_000;
        let mut analyzer = BeatDropAnalyzer::new(sr);
        let t0 = Instant::now();

        let quiet = synth_sine(sr, 300.0, 20, 0.04);
        for i in 0..30 {
            let now = t0 + Duration::from_millis(i * 20);
            analyzer.process_interleaved(&quiet, 1, 1.0, now);
        }

        let kick_sig = synth_sine(sr, 65.0, 40, 0.85);
        let ev_kick =
            analyzer.process_interleaved(&kick_sig, 1, 1.0, t0 + Duration::from_millis(650));
        assert!(ev_kick.kick, "expected 65 Hz burst to trigger kick");

        for i in 0..11 {
            let now = t0 + Duration::from_millis(700 + i * 20);
            analyzer.process_interleaved(&quiet, 1, 1.0, now);
        }

        let snare_sig = synth_sine(sr, 1500.0, 40, 0.85);
        let ev_snare =
            analyzer.process_interleaved(&snare_sig, 1, 1.0, t0 + Duration::from_millis(960));
        assert!(ev_snare.snare, "expected 1.5 kHz burst to trigger snare");
    }

    #[test]
    fn detects_drop_after_long_converged_quiet_verse_at_default_sensitivity() {
        let sr = 48_000;
        let mut analyzer = BeatDropAnalyzer::new(sr);
        let t0 = Instant::now();

        // 8 full seconds of steady quiet verse so AGC & med/long envelopes completely converge!
        let verse = synth_sine(sr, 400.0, 20, 0.05);
        for i in 0..400 {
            let now = t0 + Duration::from_millis(i * 20);
            analyzer.process_interleaved(&verse, 1, 1.0, now);
        }

        // Sudden heavy 60 Hz + 250 Hz drop burst at default sensitivity 1.0
        let mut drop_triggered = false;
        let drop_chunk: Vec<f32> = (0..960)
            .map(|i| {
                let t = i as f32 / sr as f32;
                (2.0 * PI * 60.0 * t).sin() * 0.65 + (2.0 * PI * 250.0 * t).sin() * 0.25
            })
            .collect();
        for i in 0..25 {
            let now = t0 + Duration::from_millis(8020 + i * 20);
            let ev = analyzer.process_interleaved(&drop_chunk, 1, 1.0, now);
            if ev.drop_triggered {
                drop_triggered = true;
            }
        }
        assert!(
            drop_triggered,
            "expected drop after converged 8s quiet verse at default sensitivity 1.0"
        );
        assert_eq!(analyzer.state.phase, MusicalPhase::Drop);
    }

    #[test]
    fn high_sensitivity_does_not_false_trigger_drops_on_flat_energy() {
        let sr = 48_000;
        let mut analyzer = BeatDropAnalyzer::new(sr);
        let t0 = Instant::now();

        // 15 seconds of steady constant-amplitude signal at max sensitivity 2.2
        let steady = synth_sine(sr, 70.0, 20, 0.25);
        let mut drop_count_after_warmup = 0u32;
        for i in 0..750 {
            let now = t0 + Duration::from_millis(i * 20);
            let ev = analyzer.process_interleaved(&steady, 1, 2.2, now);
            if i > 150 && ev.drop_triggered {
                drop_count_after_warmup += 1;
            }
        }
        assert_eq!(
            drop_count_after_warmup, 0,
            "steady flat energy must never false-trigger drops even at high sensitivity"
        );
    }

    #[test]
    fn nan_samples_do_not_poison_dsp_state() {
        let sr = 48_000;
        let mut analyzer = BeatDropAnalyzer::new(sr);
        let t0 = Instant::now();
        let bad = vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.2];
        let mut buf = Vec::new();
        for _ in 0..300 {
            buf.extend_from_slice(&bad);
        }
        analyzer.process_interleaved(&buf, 2, 1.0, t0);
        assert!(analyzer.state.sub_level.is_finite());
        assert!(analyzer.state.total_level.is_finite());
        assert!(analyzer.state.motion_phase.is_finite());
        assert!(analyzer.state.smoothness.is_finite());
    }

    #[test]
    fn massive_bass_boom_triggers_while_steady_kicks_do_not_spam() {
        let sr = 48_000;
        let mut analyzer = BeatDropAnalyzer::new(sr);
        let t0 = Instant::now();

        // 5 seconds of steady 120 BPM medium kicks (every 500ms) -> establish baseline
        let quiet = synth_sine(sr, 350.0, 20, 0.04);
        let normal_kick = synth_sine(sr, 62.0, 20, 0.25);
        let mut steady_booms = 0u32;
        for step in 0..250 {
            let now = t0 + Duration::from_millis(step * 20);
            let is_kick_frame = (step % 25) < 3; // 60ms kick every 500ms
            let chunk = if is_kick_frame { &normal_kick } else { &quiet };
            let ev = analyzer.process_interleaved(chunk, 1, 1.0, now);
            if step > 50 && ev.boom {
                steady_booms += 1;
            }
        }
        assert_eq!(
            steady_booms, 0,
            "uniform steady kicks should not spam full-white boom flashes"
        );

        // Now slam a massive BUUM (3x louder sub-bass impact!)
        let huge_boom = synth_sine(sr, 55.0, 40, 0.90);
        let ev_boom =
            analyzer.process_interleaved(&huge_boom, 1, 1.0, t0 + Duration::from_millis(5060));
        assert!(
            ev_boom.boom,
            "expected massive 55 Hz bass slam to trigger 100% white boom flash"
        );
        assert!(analyzer.state.last_boom_at.is_some());
    }

    #[test]
    fn smooth_ballad_detected_as_smooth_while_techno_detected_as_energetic() {
        let sr = 48_000u32;
        let mut analyzer = BeatDropAnalyzer::new(sr);
        let t0 = Instant::now();

        // 1. Simulate 12s of a smooth cinematic ballad (e.g. Billie Eilish "No Time To Die"):
        //    sustained piano/strings/vocals + gentle swelling bass without rapid drum percussion.
        let hop_ms = 20usize;
        let samples_per_chunk = (sr as usize * hop_ms) / 1000;
        for step in 0..600 {
            let now = t0 + Duration::from_millis((step * hop_ms) as u64);
            let t_base = step as f32 * (hop_ms as f32 / 1000.0);
            let swell = 0.08 + 0.14 * (t_base * 0.45).sin().abs();
            let chunk: Vec<f32> = (0..samples_per_chunk)
                .map(|i| {
                    let t = t_base + i as f32 / sr as f32;
                    let pad = (2.0 * PI * 220.0 * t).sin() * 0.45
                        + (2.0 * PI * 330.0 * t).sin() * 0.30
                        + (2.0 * PI * 82.0 * t).sin() * 0.25;
                    pad * swell
                })
                .collect();
            analyzer.process_interleaved(&chunk, 1, 1.0, now);
        }
        assert_eq!(
            analyzer.state.vibe,
            SongVibe::Smooth,
            "ballad/cinematic swell must be classified as Smooth (smoothness={:.2})",
            analyzer.state.smoothness
        );
        assert!(
            analyzer.state.smoothness >= 0.72,
            "expected high smoothness on ballad, got {:.2}",
            analyzer.state.smoothness
        );

        // 2. Transition into 12s of 130 BPM Techno (4-on-the-floor kick + snare + 8th hi-hats)
        let techno_start_ms = 12_020u64;
        for step in 0..600 {
            let ms = step * hop_ms;
            let now = t0 + Duration::from_millis(techno_start_ms + ms as u64);
            let in_beat_ms = ms % 460; // ~130 BPM
            let is_kick = in_beat_ms < 40;
            let is_snare = (ms % 920) >= 460 && (ms % 920) < 500;
            let is_hat = (ms % 230) >= 100 && (ms % 230) < 120;
            let chunk: Vec<f32> = (0..samples_per_chunk)
                .map(|i| {
                    let t = i as f32 / sr as f32;
                    let mut s = (2.0 * PI * 260.0 * t).sin() * 0.05;
                    if is_kick {
                        s += (2.0 * PI * 60.0 * t).sin() * 0.75;
                    }
                    if is_snare {
                        s += (2.0 * PI * 1450.0 * t).sin() * 0.55;
                    }
                    if is_hat {
                        s += (2.0 * PI * 6500.0 * t).sin() * 0.40;
                    }
                    s
                })
                .collect();
            analyzer.process_interleaved(&chunk, 1, 1.0, now);
        }
        assert_eq!(
            analyzer.state.vibe,
            SongVibe::Energetic,
            "130 BPM techno beat must be classified as Energetic (smoothness={:.2})",
            analyzer.state.smoothness
        );
        assert!(
            analyzer.state.smoothness <= 0.30,
            "expected low smoothness on techno beat, got {:.2}",
            analyzer.state.smoothness
        );

        // 3. A brief 1.2s breakdown during techno must NOT falsely flip into Smooth!
        let breakdown_start_ms = techno_start_ms + 12_020;
        let quiet_pad = synth_sine(sr, 300.0, hop_ms, 0.08);
        for step in 0..60 {
            let now = t0 + Duration::from_millis(breakdown_start_ms + (step * hop_ms) as u64);
            analyzer.process_interleaved(&quiet_pad, 1, 1.0, now);
        }
        assert_ne!(
            analyzer.state.vibe,
            SongVibe::Smooth,
            "brief 1.2s techno breakdown must not prematurely switch into Smooth mode (smoothness={:.2})",
            analyzer.state.smoothness
        );
    }

    #[test]
    fn mastered_dense_edm_and_halftime_dubstep_stay_energetic_not_smooth() {
        let sr = 48_000u32;
        let hop_ms = 20usize;
        let samples_per_chunk = (sr as usize * hop_ms) / 1000;
        let t0 = Instant::now();

        // 1. Dense mastered wall-of-sound EDM drop (continuous 0.25 supersaw/bassline bed + drums
        //    with realistic -14 dB hi-hats and -8 dB snares)
        let mut edm = BeatDropAnalyzer::new(sr);
        for step in 0..600 {
            let ms = step * hop_ms;
            let now = t0 + Duration::from_millis(ms as u64);
            let is_kick = (ms % 460) < 40; // ~130 BPM
            let is_snare = (ms % 920) >= 460 && (ms % 920) < 500;
            let is_hat = (ms % 230) >= 100 && (ms % 230) < 120;
            let chunk: Vec<f32> = (0..samples_per_chunk)
                .map(|i| {
                    let t = (ms as f32 / 1000.0) + i as f32 / sr as f32;
                    let bed = (2.0 * PI * 90.0 * t).sin() * 0.14
                        + (2.0 * PI * 320.0 * t).sin() * 0.16
                        + (2.0 * PI * 640.0 * t).sin() * 0.12;
                    let mut s = bed;
                    if is_kick {
                        s += (2.0 * PI * 58.0 * t).sin() * 0.45;
                    }
                    if is_snare {
                        s += (2.0 * PI * 1450.0 * t).sin() * 0.22;
                    }
                    if is_hat {
                        s += (2.0 * PI * 6500.0 * t).sin() * 0.10;
                    }
                    s
                })
                .collect();
            edm.process_interleaved(&chunk, 1, 1.0, now);
        }
        assert_eq!(
            edm.state.vibe,
            SongVibe::Energetic,
            "dense mastered EDM drop must stay Energetic, not flip Smooth (smoothness={:.2})",
            edm.state.smoothness
        );

        // 2. 70 BPM half-time Dubstep/Trap (kick every 860ms + heavy snare + rapid hi-hats over wobble sub)
        let mut dub = BeatDropAnalyzer::new(sr);
        for step in 0..600 {
            let ms = step * hop_ms;
            let now = t0 + Duration::from_millis(ms as u64);
            let is_kick = (ms % 860) < 40;
            let is_snare = (ms % 860) >= 420 && (ms % 860) < 460;
            let is_hat = (ms % 140) < 20;
            let chunk: Vec<f32> = (0..samples_per_chunk)
                .map(|i| {
                    let t = (ms as f32 / 1000.0) + i as f32 / sr as f32;
                    let wobble = 0.12 + 0.08 * (2.0 * PI * 2.3 * t).sin();
                    let mut s = (2.0 * PI * 75.0 * t).sin() * wobble
                        + (2.0 * PI * 280.0 * t).sin() * 0.12;
                    if is_kick {
                        s += (2.0 * PI * 55.0 * t).sin() * 0.50;
                    }
                    if is_snare {
                        s += (2.0 * PI * 1500.0 * t).sin() * 0.30;
                    }
                    if is_hat {
                        s += (2.0 * PI * 7000.0 * t).sin() * 0.12;
                    }
                    s
                })
                .collect();
            dub.process_interleaved(&chunk, 1, 1.0, now);
        }
        assert_ne!(
            dub.state.vibe,
            SongVibe::Smooth,
            "half-time dubstep/trap must never be misclassified as Smooth (smoothness={:.2})",
            dub.state.smoothness
        );
    }

    #[test]
    fn hardstyle_155_bpm_triggers_overdrive_and_kick_roll_detector() {
        let sr = 48_000u32;
        let hop_ms = 20usize;
        let samples_per_chunk = (sr as usize * hop_ms) / 1000;
        let t0 = Instant::now();
        let mut hs = BeatDropAnalyzer::new(sr);

        // 12 seconds of relentless 155 BPM Hardstyle (387ms kick interval -> ~380-400ms on 20ms grid,
        // distorted sub+mid crunch tok kick + offbeat screech + hi-hats)
        for step in 0..600 {
            let ms = step * hop_ms;
            let now = t0 + Duration::from_millis(ms as u64);
            let beat_pos = ms % 380; // ~158 BPM
            let is_kick = beat_pos < 60;
            let is_screech = (180..240).contains(&beat_pos);
            let is_hat = (ms % 180) < 20;
            let chunk: Vec<f32> = (0..samples_per_chunk)
                .map(|i| {
                    let t = (ms as f32 / 1000.0) + i as f32 / sr as f32;
                    let mut s = (2.0 * PI * 180.0 * t).sin() * 0.08;
                    if is_kick {
                        s += (2.0 * PI * 58.0 * t).sin() * 0.72
                            + (2.0 * PI * 310.0 * t).sin() * 0.30
                            + (2.0 * PI * 1450.0 * t).sin() * 0.22;
                    }
                    if is_screech {
                        s += (2.0 * PI * 1600.0 * t).sin() * 0.42;
                    }
                    if is_hat {
                        s += (2.0 * PI * 6800.0 * t).sin() * 0.25;
                    }
                    s
                })
                .collect();
            hs.process_interleaved(&chunk, 1, 1.0, now);
        }
        assert_eq!(
            hs.state.vibe,
            SongVibe::Overdrive,
            "155+ BPM Hardstyle climax must trigger Overdrive vibe (rave={:.2}, bpm={:.1}, smooth={:.2})",
            hs.state.rave_intensity,
            hs.state.bpm,
            hs.state.smoothness
        );
        assert!(
            hs.state.rave_intensity >= 0.70,
            "expected high rave_intensity on Hardstyle, got {:.2}",
            hs.state.rave_intensity
        );

        // Now trigger a rapid 1/8th Hardstyle kick-roll (every 200ms)
        let roll_start_ms = 12_020u64;
        let mut max_roll = 0.0f32;
        for step in 0..50 {
            let ms = step * hop_ms;
            let now = t0 + Duration::from_millis(roll_start_ms + ms as u64);
            let is_kick = (ms % 200) < 40;
            let chunk = if is_kick {
                synth_sine(sr, 60.0, hop_ms, 0.80)
            } else {
                synth_sine(sr, 280.0, hop_ms, 0.05)
            };
            hs.process_interleaved(&chunk, 1, 1.0, now);
            max_roll = max_roll.max(hs.state.kick_roll_env);
        }
        assert!(
            max_roll >= 0.45,
            "rapid 200ms Hardstyle kick-roll must drive kick_roll_env >= 0.45 (got {:.2})",
            max_roll
        );
    }

    #[test]
    fn electric_guitar_rock_with_slow_kick_never_triggers_hardstyle_overdrive() {
        let sr = 48_000u32;
        let hop_ms = 20usize;
        let samples_per_chunk = (sr as usize * hop_ms) / 1000;
        let t0 = Instant::now();
        let mut rock = BeatDropAnalyzer::new(sr);

        // 12 seconds of distortion-heavy rock:
        // Heavy electric guitar wall (82 Hz E2 + 123 Hz B2 + 247 Hz B3 + 330 Hz E4 + 1180 Hz crunch)
        // with muted chugs every ~380ms (same 158 BPM surface rhythm as metal/punk guitar picking),
        // while the actual kick drum sits at a slower 95 BPM (every 640ms) with modest 58 Hz punch.
        for step in 0..600 {
            let ms = step * hop_ms;
            let now = t0 + Duration::from_millis(ms as u64);
            let is_kick = (ms % 640) < 55;
            let is_chug = (ms % 380) < 90;
            let is_snare = (ms % 1280) >= 640 && (ms % 1280) < 700;
            let chunk: Vec<f32> = (0..samples_per_chunk)
                .map(|i| {
                    let t = (ms as f32 / 1000.0) + i as f32 / sr as f32;
                    let mut s = (2.0 * PI * 110.0 * t).sin() * 0.24
                        + (2.0 * PI * 220.0 * t).sin() * 0.28
                        + (2.0 * PI * 330.0 * t).sin() * 0.22
                        + (2.0 * PI * 1180.0 * t).sin() * 0.20;
                    if is_chug {
                        s += (2.0 * PI * 98.0 * t).sin() * 0.35
                            + (2.0 * PI * 196.0 * t).sin() * 0.30;
                    }
                    if is_kick {
                        s += (2.0 * PI * 58.0 * t).sin() * 0.42;
                    }
                    if is_snare {
                        s += (2.0 * PI * 1450.0 * t).sin() * 0.30;
                    }
                    s
                })
                .collect();
            rock.process_interleaved(&chunk, 1, 1.0, now);
        }

        assert_ne!(
            rock.state.vibe,
            SongVibe::Overdrive,
            "electric guitar rock with slower kick must NOT trigger Hardstyle Overdrive (vibe={:?}, sub_mid={:.2}, deep_kick={:.2}, bpm={:.1}, rave={:.2})",
            rock.state.vibe,
            rock.state.sub_mid_ratio,
            rock.state.deep_kick_rate_hz,
            rock.state.bpm,
            rock.state.rave_intensity
        );
        assert!(
            rock.state.sub_mid_ratio < 0.65,
            "guitar wall should keep sub_mid_ratio < 0.65 (got {:.2})",
            rock.state.sub_mid_ratio
        );
        assert!(
            rock.state.rave_intensity < 0.35,
            "guitar rock should stay well below Overdrive rave_intensity threshold (got {:.2})",
            rock.state.rave_intensity
        );
    }

    #[test]
    fn vibe_override_and_calibration_thresholds_take_effect() {
        let mut st = AutoAnalysisState::default();
        st.phase = MusicalPhase::Drop;
        st.vibe = SongVibe::Energetic;
        st.smoothness = 0.20;
        st.rave_intensity = 0.30;

        let mut cfg = AutoConfig::default();
        assert_eq!(effective_vibe(&st, &cfg), SongVibe::Energetic);

        cfg.vibe_override = VibeOverride::Smooth;
        assert_eq!(effective_vibe(&st, &cfg), SongVibe::Smooth);
        assert!(effective_smoothness(&st, &cfg) >= 0.85);
        assert_eq!(effective_rave_drive(&st, &cfg), 0.0);

        cfg.vibe_override = VibeOverride::Overdrive;
        assert_eq!(effective_vibe(&st, &cfg), SongVibe::Overdrive);
        assert!(effective_smoothness(&st, &cfg) <= 0.10);
        assert!(effective_rave_drive(&st, &cfg) >= 0.90);

        cfg.smooth_threshold = 99.0;
        cfg.rave_min_bpm = 10.0;
        cfg.rave_bias = 5.0;
        cfg.sub_dominance_min = -1.0;
        let sanitized = cfg.sanitized();
        assert_eq!(sanitized.smooth_threshold, 0.85);
        assert_eq!(sanitized.rave_min_bpm, 130.0);
        assert_eq!(sanitized.rave_bias, 1.6);
        assert_eq!(sanitized.sub_dominance_min, 0.30);
    }
}
