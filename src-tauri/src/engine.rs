use crate::auto_mode::{
    effective_rave_drive, effective_smoothness, smooth_calm_factor, AutoAnalysisState, AutoConfig,
    AutoStyle, MusicalPhase,
};
use crate::devices::{DeviceRole, MotionMode, RoleColorMode, RoleProfile, StageDevice};
use crate::show::Show;
use crate::state::{BaseScene, ConsoleState, LiveCue, Palette, Rgb};
use std::f32::consts::TAU;
use std::time::Instant;

pub struct RenderOutput {
    pub zones: Vec<Rgb>,
    pub scene: BaseScene,
    pub palette_index: usize,
}

const WARM_WHITE_PRIMARY: Rgb = Rgb::new(255, 208, 138);
const WARM_WHITE_SECONDARY: Rgb = Rgb::new(255, 232, 185);
const WARM_WHITE_ACCENT: Rgb = Rgb::new(255, 246, 222);

/// Resolves the active concert palette through a fixture's `RoleColorMode`
/// (e.g., PureWhite / WarmWhite for Blinders, AccentOnly or Custom Neon Green for Lasers).
fn resolve_role_palette(base: Palette, profile: &RoleProfile) -> Palette {
    match profile.color_mode {
        RoleColorMode::Palette => base,
        RoleColorMode::PureWhite => Palette {
            id: "role-pure-white",
            name: "Pure White",
            primary: Rgb::WHITE,
            secondary: Rgb::WHITE,
            accent: Rgb::WHITE,
        },
        RoleColorMode::WarmWhite => Palette {
            id: "role-warm-white",
            name: "Warm Blinder",
            primary: WARM_WHITE_PRIMARY,
            secondary: WARM_WHITE_SECONDARY,
            accent: WARM_WHITE_ACCENT,
        },
        RoleColorMode::AccentOnly => Palette {
            id: "role-accent",
            name: "Accent",
            primary: base.secondary,
            secondary: base.accent,
            accent: Rgb::WHITE,
        },
        RoleColorMode::Custom => {
            let c = Rgb::new(
                profile.custom_color[0],
                profile.custom_color[1],
                profile.custom_color[2],
            );
            Palette {
                id: "role-custom",
                name: "Custom",
                primary: c.scale(0.85),
                secondary: c,
                accent: c.lerp(Rgb::WHITE, 0.50),
            }
        }
    }
}

/// Renders the exact RGB color for every zone of a specific stage device at timestamp `now`,
/// applying its spatial 2D coordinates, `DeviceRole`, and customizable `RoleProfile`.
/// Priority:
/// 1. Live manual blackout always wins.
/// 2. Active programmed Timeline Show (`timeline_pos_ms.is_some()`).
/// 3. Automatic Audio-Reactive Concert Mode (`auto_state.is_some()`).
/// 4. Live manual base scene.
/// Live keyboard cues & sync-test flashes always layer cleanly on top.
pub fn render_device_zones(
    state: &ConsoleState,
    device: &StageDevice,
    now: Instant,
    timeline_pos_ms: Option<u64>,
    auto_state: Option<&AutoAnalysisState>,
) -> RenderOutput {
    let count = device.zone_count.clamp(1, 300);
    let coords = device.stage_coords();
    let role = device.role;
    let profile = device.effective_profile();
    let dev_hash = hash_str(&device.id);
    let mut zones = vec![Rgb::BLACK; count];

    // Resolve active base scene + palette + dimmer (respecting optional target_role filter)
    let (
        base_scene,
        palette_index,
        raw_palette,
        clip_dimmer,
        elapsed_secs,
        timeline_blackout,
        explicit_role_clip,
    ) = resolve_base_layer(state, role, now, timeline_pos_ms);

    let palette = resolve_role_palette(raw_palette, &profile);

    // Live manual blackout always wins immediately across the entire stage.
    if state.held_blackout || state.blackout_latched {
        return RenderOutput {
            zones,
            scene: base_scene,
            palette_index,
        };
    }

    let combined_dimmer = (state.config.master_dimmer * device.brightness).clamp(0.0, 1.0);

    if timeline_blackout {
        // Timeline blackout kills base & timeline cues, while still allowing live emergency hits on top.
        apply_live_cues(state, device, &profile, &coords, dev_hash, now, palette, &mut zones);
        apply_master_dimmer(combined_dimmer, &mut zones);
        return RenderOutput {
            zones,
            scene: base_scene,
            palette_index,
        };
    }

    if let (Some(song_ms), Some(show)) = (timeline_pos_ms, state.active_show.as_ref()) {
        // Programmed Timeline Show mode
        if !profile.only_big_moments || explicit_role_clip {
            let base_scale = if explicit_role_clip {
                clip_dimmer
            } else {
                clip_dimmer * profile.base_level
            };
            if base_scale > 0.005 {
                render_base_scene(
                    base_scene,
                    palette,
                    elapsed_secs * profile.motion_speed,
                    base_scale,
                    &coords,
                    &mut zones,
                );
                if profile.smooth_wash {
                    smooth_for_wash(&mut zones, 0.65);
                }
            }
        }
        apply_timeline_cues(
            show,
            role,
            &profile,
            &coords,
            dev_hash,
            song_ms,
            palette,
            device.target_fps,
            device.min_packet_gap_ms,
            state.config.strobe_hz,
            &mut zones,
        );
    } else if let Some(auto) = auto_state {
        // Automatic Beat & Drop Concert Lightshow mode (fully driven by RoleProfile!)
        render_auto_mode(
            auto,
            &state.auto_config,
            role,
            &profile,
            &coords,
            dev_hash,
            palette,
            now,
            device.target_fps,
            device.min_packet_gap_ms,
            state.config.strobe_hz,
            &mut zones,
        );
    } else if !state.gsmtc_force_blackout && !profile.only_big_moments {
        // Live Console base scene (respects profile.base_level & motion_speed)
        if profile.base_level > 0.01 {
            render_base_scene(
                base_scene,
                palette,
                elapsed_secs * profile.motion_speed,
                clip_dimmer * profile.base_level,
                &coords,
                &mut zones,
            );
            if profile.smooth_wash {
                smooth_for_wash(&mut zones, 0.65);
            }
        }
    }

    // Live keyboard / pad cues ALWAYS layer on top (works in Live, Timeline, AND Auto Mode!)
    apply_live_cues(state, device, &profile, &coords, dev_hash, now, palette, &mut zones);

    // Master dimmer * per-device brightness
    apply_master_dimmer(combined_dimmer, &mut zones);

    RenderOutput {
        zones,
        scene: base_scene,
        palette_index,
    }
}

/// Backward-compatible single-device render helper using `state.config` (primary full-stage layout).
pub fn render_zones(
    state: &ConsoleState,
    now: Instant,
    timeline_pos_ms: Option<u64>,
    auto_state: Option<&AutoAnalysisState>,
) -> RenderOutput {
    let mut virtual_primary = StageDevice::primary_default();
    virtual_primary.zone_count = state.config.zone_count.clamp(1, 300);
    virtual_primary.target_fps = state.config.target_fps.clamp(5, 60);
    virtual_primary.min_packet_gap_ms = state.config.min_packet_gap_ms.clamp(4, 150);
    virtual_primary.blend_segments = state.config.blend_segments;
    render_device_zones(state, &virtual_primary, now, timeline_pos_ms, auto_state)
}

fn role_matches(target: Option<DeviceRole>, device_role: DeviceRole) -> bool {
    match target {
        None => true,
        Some(r) => r == device_role,
    }
}

fn resolve_base_layer(
    state: &ConsoleState,
    device_role: DeviceRole,
    now: Instant,
    timeline_pos_ms: Option<u64>,
) -> (BaseScene, usize, Palette, f32, f32, bool, bool) {
    if let (Some(song_ms), Some(show)) = (timeline_pos_ms, state.active_show.as_ref()) {
        // Check timeline blackout clip first (respecting optional target_role)
        let tl_blackout = show.cues.iter().any(|c| {
            c.cue == LiveCue::Blackout
                && role_matches(c.target_role, device_role)
                && c.end_ms > c.start_ms
                && song_ms >= c.start_ms
                && song_ms <= c.end_ms
        });

        // Prefer a role-specific clip if one covers `song_ms`, otherwise fall back to global clip
        let role_clip = show.scenes.iter().rev().find(|s| {
            s.target_role == Some(device_role)
                && song_ms >= s.start_ms
                && (song_ms < s.end_ms || (song_ms == s.end_ms && s.end_ms >= show.duration_ms))
        });

        let (active_clip, explicit_role) = if let Some(c) = role_clip {
            (Some(c), true)
        } else {
            let global = show.scenes.iter().rev().find(|s| {
                s.target_role.is_none()
                    && song_ms >= s.start_ms
                    && (song_ms < s.end_ms || (song_ms == s.end_ms && s.end_ms >= show.duration_ms))
            });
            (global, false)
        };

        if let Some(clip) = active_clip {
            let pal = ConsoleState::palette_at(clip.palette_index);
            let elapsed = song_ms as f32 / 1000.0;
            return (
                clip.scene,
                clip.palette_index,
                pal,
                clip.dimmer.clamp(0.0, 1.0),
                elapsed,
                tl_blackout,
                explicit_role,
            );
        }

        return (
            state.scene,
            state.palette_index,
            state.palette(),
            1.0,
            song_ms as f32 / 1000.0,
            tl_blackout,
            false,
        );
    }

    let elapsed = now.duration_since(state.started_at).as_secs_f32();
    (
        state.scene,
        state.palette_index,
        state.palette(),
        1.0,
        elapsed,
        false,
        false,
    )
}

fn render_base_scene(
    scene: BaseScene,
    palette: Palette,
    elapsed: f32,
    clip_dimmer: f32,
    coords: &[f32],
    zones: &mut [Rgb],
) {
    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);

        let col = match scene {
            BaseScene::Off => Rgb::BLACK,
            BaseScene::Wave => {
                let wave = ((u * 1.4 - elapsed * 0.45) * TAU).sin() * 0.5 + 0.5;
                let breath = (elapsed * 0.8).sin() * 0.15 + 0.85;
                palette.primary.lerp(palette.secondary, wave).scale(breath)
            }
            BaseScene::Pulse => {
                let beat = ((elapsed * 1.65).sin() * 0.5 + 0.5).powf(2.2);
                let center_dist = (u - 0.5).abs() * 2.0;
                let glow = (1.0 - center_dist * 0.55).clamp(0.15, 1.0);
                palette
                    .primary
                    .lerp(palette.secondary, beat * 0.65)
                    .scale(0.2 + beat * 0.8 * glow)
            }
            BaseScene::Laser => {
                let pos = (elapsed * 0.85).sin() * 0.5 + 0.5;
                let dist = (u - pos).abs();
                let beam = (1.0 - dist * 5.2).clamp(0.0, 1.0).powf(1.8);
                let base = palette.primary.scale(0.12);
                base.screen_blend(palette.secondary.lerp(palette.accent, beam * 0.6), beam)
            }
            BaseScene::Horizon => {
                let drift = (elapsed * 0.25 + u * 0.9).sin() * 0.5 + 0.5;
                let edges = 1.0 - ((u - 0.5).abs() * 1.1).clamp(0.0, 0.7);
                palette
                    .primary
                    .lerp(palette.secondary, drift)
                    .scale(0.35 + edges * 0.65)
            }
            BaseScene::Chase => {
                let head = (elapsed * 1.25) % 1.0;
                let mut d = head - u;
                if d < 0.0 {
                    d += 1.0;
                }
                let tail = (1.0 - d * 2.6).clamp(0.0, 1.0).powf(1.7);
                palette
                    .primary
                    .scale(0.08)
                    .screen_blend(palette.secondary, tail)
            }
            BaseScene::Wash => palette.primary.lerp(palette.accent, 0.25).scale(0.75),
        };

        *pixel = if (clip_dimmer - 1.0).abs() > 0.001 {
            col.scale(clip_dimmer)
        } else {
            col
        };
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_timeline_cues(
    show: &Show,
    device_role: DeviceRole,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    song_ms: u64,
    palette: Palette,
    target_fps: u32,
    min_packet_gap_ms: u32,
    strobe_hz: f32,
    zones: &mut [Rgb],
) {
    // Evaluate in the exact same layer order as live cues so recorded shows reproduce identically!
    for ev in &show.cues {
        if ev.cue == LiveCue::Buildup
            && role_matches(ev.target_role, device_role)
            && song_ms >= ev.start_ms
            && song_ms <= ev.end_ms
        {
            let dt = (song_ms - ev.start_ms) as f32 / 1000.0;
            apply_buildup(dt, palette, coords, profile, zones);
        }
    }

    for ev in &show.cues {
        if !role_matches(ev.target_role, device_role) {
            continue;
        }
        if profile.only_big_moments && ev.target_role.is_none() {
            continue;
        }
        if ev.cue == LiveCue::SweepRight && song_ms >= ev.start_ms && song_ms - ev.start_ms < 420 {
            apply_sweep((song_ms - ev.start_ms) as f32 / 1000.0, true, palette, coords, zones);
        } else if ev.cue == LiveCue::SweepLeft
            && song_ms >= ev.start_ms
            && song_ms - ev.start_ms < 420
        {
            apply_sweep((song_ms - ev.start_ms) as f32 / 1000.0, false, palette, coords, zones);
        }
    }

    for ev in &show.cues {
        if !role_matches(ev.target_role, device_role) {
            continue;
        }
        if profile.only_big_moments && ev.target_role.is_none() {
            continue;
        }
        if ev.cue == LiveCue::LeftHit
            && song_ms >= ev.start_ms
            && song_ms <= ev.end_ms.saturating_add(700)
        {
            let strength = if song_ms <= ev.end_ms {
                1.0
            } else {
                (-((song_ms - ev.end_ms) as f32 / 1000.0) * 9.5).exp()
            };
            apply_half_hit(true, strength, palette, coords, device_role, zones);
        } else if ev.cue == LiveCue::RightHit
            && song_ms >= ev.start_ms
            && song_ms <= ev.end_ms.saturating_add(700)
        {
            let strength = if song_ms <= ev.end_ms {
                1.0
            } else {
                (-((song_ms - ev.end_ms) as f32 / 1000.0) * 9.5).exp()
            };
            apply_half_hit(false, strength, palette, coords, device_role, zones);
        }
    }

    for ev in &show.cues {
        if ev.cue == LiveCue::Drop
            && role_matches(ev.target_role, device_role)
            && song_ms >= ev.start_ms
            && song_ms - ev.start_ms < 750
        {
            let dt = (song_ms - ev.start_ms) as f32 / 1000.0;
            let drop_scale = if ev.target_role.is_some() {
                1.0
            } else {
                profile.drop_react
            };
            if profile.only_big_moments {
                apply_blinder_drop_swell(dt, palette, drop_scale, zones);
            } else {
                apply_drop(dt, palette, coords, drop_scale, zones);
            }
        }
    }

    for ev in &show.cues {
        if ev.cue == LiveCue::Glitch
            && role_matches(ev.target_role, device_role)
            && (!profile.only_big_moments || ev.target_role.is_some())
            && song_ms >= ev.start_ms
            && song_ms <= ev.end_ms
        {
            apply_glitch((song_ms - ev.start_ms) as f32 / 1000.0, palette, dev_hash, zones);
        }
    }

    for ev in &show.cues {
        if ev.cue == LiveCue::Flash
            && role_matches(ev.target_role, device_role)
            && song_ms >= ev.start_ms
            && song_ms <= ev.end_ms.saturating_add(800)
        {
            let strength = if song_ms <= ev.end_ms {
                1.0
            } else {
                (-((song_ms - ev.end_ms) as f32 / 1000.0) * 8.5).exp()
            };
            if profile.only_big_moments {
                for pixel in zones.iter_mut() {
                    *pixel = pixel.lerp(palette.accent, strength);
                }
            } else {
                apply_flash(strength, palette, zones);
            }
        }
    }

    for ev in &show.cues {
        if ev.cue == LiveCue::Strobe
            && role_matches(ev.target_role, device_role)
            && (profile.allow_strobe || ev.target_role.is_some())
            && song_ms >= ev.start_ms
            && song_ms <= ev.end_ms
        {
            apply_strobe(
                (song_ms - ev.start_ms) as f32 / 1000.0,
                target_fps,
                min_packet_gap_ms,
                strobe_hz,
                palette,
                zones,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_live_cues(
    state: &ConsoleState,
    device: &StageDevice,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    now: Instant,
    palette: Palette,
    zones: &mut [Rgb],
) {
    let role = device.role;

    if let Some(start) = state.held_buildup {
        apply_buildup(
            now.duration_since(start).as_secs_f32(),
            palette,
            coords,
            profile,
            zones,
        );
    }

    if !profile.only_big_moments {
        if let Some(t0) = state.sweep_right_at {
            let dt = now.duration_since(t0).as_secs_f32();
            if dt < 0.42 {
                apply_sweep(dt, true, palette, coords, zones);
            }
        }
        if let Some(t0) = state.sweep_left_at {
            let dt = now.duration_since(t0).as_secs_f32();
            if dt < 0.42 {
                apply_sweep(dt, false, palette, coords, zones);
            }
        }

        if let Some(t0) = state.left_hit_at {
            let strength = if state.left_held {
                1.0
            } else {
                (-now.duration_since(t0).as_secs_f32() * 9.5).exp()
            };
            apply_half_hit(true, strength, palette, coords, role, zones);
        }
        if let Some(t0) = state.right_hit_at {
            let strength = if state.right_held {
                1.0
            } else {
                (-now.duration_since(t0).as_secs_f32() * 9.5).exp()
            };
            apply_half_hit(false, strength, palette, coords, role, zones);
        }

        if let Some(t0) = state.held_glitch {
            apply_glitch(now.duration_since(t0).as_secs_f32(), palette, dev_hash, zones);
        }
    }

    // Big-impact cues (Drop, Flash, Strobe, Sync-Test Boom) always fire on Blinders too!
    if let Some(t0) = state.drop_triggered_at {
        let dt = now.duration_since(t0).as_secs_f32();
        if dt < 0.75 && profile.drop_react > 0.01 {
            if profile.only_big_moments {
                apply_blinder_drop_swell(dt, palette, profile.drop_react, zones);
            } else {
                apply_drop(dt, palette, coords, profile.drop_react, zones);
            }
        }
    }

    if let Some(t0) = state.flash_triggered_at {
        let strength = if state.flash_held {
            1.0
        } else {
            (-now.duration_since(t0).as_secs_f32() * 8.5).exp()
        };
        if profile.only_big_moments {
            // Blinders respond to manual SPACE flash with pure 100% blinder color
            for pixel in zones.iter_mut() {
                *pixel = pixel.lerp(palette.accent, strength);
            }
        } else {
            apply_flash(strength, palette, zones);
        }
    }

    if let Some(t0) = state.held_strobe {
        if profile.allow_strobe {
            apply_strobe(
                now.duration_since(t0).as_secs_f32(),
                device.target_fps,
                device.min_packet_gap_ms,
                state.config.strobe_hz,
                palette,
                zones,
            );
        }
    }

    // Stage Sync-Test 100% pure white flash (calibrates per-device delay_ms visually on ALL fixtures)
    if let Some(t0) = state.sync_test_boom_at {
        let dt = now.duration_since(t0).as_secs_f32();
        if dt < 0.42 {
            apply_boom_white_flash(dt, Rgb::WHITE, 1.0, zones);
        }
    }
}

fn apply_buildup(
    dt: f32,
    palette: Palette,
    coords: &[f32],
    profile: &RoleProfile,
    zones: &mut [Rgb],
) {
    let ramp = (dt / 3.5).clamp(0.0, 1.0);

    // Consistent precedence: `only_big_moments` always wins over `dim_on_buildup`
    if profile.only_big_moments {
        if ramp > 0.65 {
            let glow = ((ramp - 0.65) / 0.35).powf(2.0) * 0.65;
            for pixel in zones.iter_mut() {
                *pixel = pixel.screen_blend(palette.accent, glow);
            }
        }
        return;
    }

    if profile.dim_on_buildup {
        let dim = (1.0 - ramp * 0.78).clamp(0.15, 1.0);
        for pixel in zones.iter_mut() {
            *pixel = pixel.scale(dim);
        }
        return;
    }

    let speed = (3.0 + ramp * 14.0) * profile.motion_speed.clamp(0.4, 2.0);
    let pulse = (dt * speed * TAU).sin() * 0.5 + 0.5;

    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let dist_center = (u - 0.5).abs() * 2.0;
        let band_width = 1.05 - ramp * 0.82;
        let in_band = (1.0 - (dist_center / band_width.max(0.15))).clamp(0.0, 1.0);
        let intensity = (0.25 + ramp * 0.75) * (0.45 + 0.55 * pulse) * in_band;
        let tension_col = palette.secondary.lerp(Rgb::WHITE, ramp * 0.85);
        *pixel = pixel
            .scale(1.0 - ramp * 0.85)
            .screen_blend(tension_col, intensity);
    }
}

fn apply_sweep(
    dt: f32,
    left_to_right: bool,
    palette: Palette,
    coords: &[f32],
    zones: &mut [Rgb],
) {
    let head = if left_to_right {
        dt / 0.32
    } else {
        1.0 - (dt / 0.32)
    };
    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let dist = if left_to_right { head - u } else { u - head };
        if (0.0..=0.38).contains(&dist) {
            let strength = (1.0 - dist / 0.38).powf(1.5) * (1.0 - (dt / 0.42).powf(2.0));
            *pixel = pixel.screen_blend(palette.accent, strength);
        }
    }
}

fn apply_half_hit(
    left: bool,
    strength: f32,
    palette: Palette,
    coords: &[f32],
    role: DeviceRole,
    zones: &mut [Rgb],
) {
    if strength <= 0.02 {
        return;
    }
    let hit_col = if left {
        palette.secondary.lerp(Rgb::WHITE, strength * 0.65)
    } else {
        palette.primary.lerp(Rgb::WHITE, strength * 0.65)
    };

    match role {
        DeviceRole::LeftWing => {
            if left {
                for pixel in zones.iter_mut() {
                    *pixel = pixel.screen_blend(hit_col, strength);
                }
            }
            return;
        }
        DeviceRole::RightWing => {
            if !left {
                for pixel in zones.iter_mut() {
                    *pixel = pixel.screen_blend(hit_col, strength);
                }
            }
            return;
        }
        _ => {}
    }

    let count = zones.len();
    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let matches_side = if left {
            u < 0.5 || (count == 1 && (u - 0.5).abs() < 0.001)
        } else {
            u >= 0.5
        };
        if matches_side {
            *pixel = pixel.screen_blend(hit_col, strength);
        }
    }
}

fn apply_drop(dt: f32, palette: Palette, coords: &[f32], scale: f32, zones: &mut [Rgb]) {
    let s = scale.clamp(0.0, 1.0);
    if s <= 0.01 {
        return;
    }
    let radius = dt * 2.8;
    let env = (-dt * 4.2).exp() * s;
    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let dist = (u - 0.5).abs() * 2.0;
        let shockwave = (1.0 - (dist - radius).abs() * 2.8).clamp(0.0, 1.0);
        let fill = if dist <= radius { env * 0.85 } else { 0.0 };
        let intensity = (shockwave * env * 1.15).max(fill).clamp(0.0, 1.0);
        let col = palette
            .secondary
            .lerp(Rgb::WHITE, (shockwave * 0.85).max(env * 0.6));
        *pixel = pixel.screen_blend(col, intensity);
    }
}

fn apply_glitch(dt: f32, palette: Palette, dev_hash: u64, zones: &mut [Rgb]) {
    let step = (dt * 18.0) as u64;
    for (i, pixel) in zones.iter_mut().enumerate() {
        let hash = splitmix64(
            step.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ dev_hash ^ (i as u64 + 17),
        );
        let bucket = hash % 100;
        if bucket < 26 {
            *pixel = Rgb::WHITE;
        } else if bucket < 46 {
            *pixel = palette.secondary;
        } else {
            *pixel = pixel.scale(0.15);
        }
    }
}

fn apply_flash(strength: f32, palette: Palette, zones: &mut [Rgb]) {
    if strength <= 0.015 {
        return;
    }
    let flash_col = palette.accent.lerp(Rgb::WHITE, 0.75);
    for pixel in zones.iter_mut() {
        *pixel = pixel.screen_blend(flash_col, strength);
    }
}

fn apply_strobe(
    dt: f32,
    target_fps: u32,
    min_packet_gap_ms: u32,
    strobe_hz: f32,
    palette: Palette,
    zones: &mut [Rgb],
) {
    let gap_fps = 1000.0 / (min_packet_gap_ms.max(1) as f32);
    let effective_fps = (target_fps as f32).min(gap_fps);
    let max_safe_hz = (effective_fps * 0.45).max(3.0);
    let hz = strobe_hz.clamp(2.0, max_safe_hz);
    let phase = (dt * hz).fract();
    if phase < 0.42 {
        let strobe_col = palette.accent.lerp(Rgb::WHITE, 0.85);
        for pixel in zones.iter_mut() {
            *pixel = strobe_col;
        }
    } else {
        for pixel in zones.iter_mut() {
            *pixel = Rgb::BLACK;
        }
    }
}

fn apply_master_dimmer(dimmer: f32, zones: &mut [Rgb]) {
    let d = dimmer.clamp(0.0, 1.0);
    if (d - 1.0).abs() > 0.001 {
        for pixel in zones.iter_mut() {
            *pixel = pixel.scale(d);
        }
    }
}

fn smooth_for_wash(zones: &mut [Rgb], amount: f32) {
    if zones.len() <= 1 {
        return;
    }
    let mut r = 0u32;
    let mut g = 0u32;
    let mut b = 0u32;
    for p in zones.iter() {
        r += p.r as u32;
        g += p.g as u32;
        b += p.b as u32;
    }
    let n = zones.len() as u32;
    let avg = Rgb::new((r / n) as u8, (g / n) as u8, (b / n) as u8);
    for p in zones.iter_mut() {
        *p = p.lerp(avg, amount);
    }
}

fn hash_str(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^ (x >> 31)
}

#[inline]
fn hat_zone_index(hat_count: u64, dev_hash: u64, mult: u64, offset: u64, count: usize) -> usize {
    (hat_count
        .wrapping_add(dev_hash)
        .wrapping_mul(mult)
        .wrapping_add(offset)
        % (count.max(1) as u64)) as usize
}

/// Uniform full-fixture Drop impact swell for Blinder (`only_big_moments`) fixtures,
/// so edge-mounted Blinders fire at full 100% power immediately on Drop without center-delay.
fn apply_blinder_drop_swell(dt: f32, palette: Palette, scale: f32, zones: &mut [Rgb]) {
    let s = scale.clamp(0.0, 1.0);
    if s <= 0.01 {
        return;
    }
    let env = if dt < 0.14 {
        1.0
    } else {
        (-(dt - 0.14) * 3.8).exp()
    } * s;
    for p in zones.iter_mut() {
        *p = p.screen_blend(palette.accent, env.clamp(0.0, 1.0));
    }
}

fn boom_blast_color(profile: &RoleProfile) -> Rgb {
    match profile.color_mode {
        RoleColorMode::WarmWhite => WARM_WHITE_ACCENT,
        RoleColorMode::Custom => Rgb::new(
            profile.custom_color[0],
            profile.custom_color[1],
            profile.custom_color[2],
        ),
        _ => Rgb::WHITE,
    }
}

/// Renders sharp, constantly moving & flashing arena-style laser beams across `coords`.
#[allow(clippy::too_many_arguments)]
fn render_laser_scan_bed(
    auto: &AutoAnalysisState,
    cfg: &AutoConfig,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    palette: Palette,
    calm: f32,
    rave: f32,
    kick_env: f32,
    snare_env: f32,
    hat_env: f32,
    zones: &mut [Rgb],
) {
    let count = zones.len();
    let is_ambient = cfg.style == AutoStyle::Ambient;
    let eff_calm = if is_ambient { 0.0 } else { calm.clamp(0.0, 1.0) };
    let eff_rave = if is_ambient { 0.0 } else { rave.clamp(0.0, 1.0) };
    // Never multiply `auto.motion_phase` by a varying `calm` (BeatDropAnalyzer already smoothly
    // adjusts `motion_phase` speed so there are zero phase jumps!).
    let t = auto.motion_phase * profile.motion_speed * if is_ambient { 0.45 } else { 1.0 };
    let base_boost = if is_ambient {
        0.65
    } else if auto.phase == MusicalPhase::Drop {
        1.35 + eff_rave * 0.25
    } else if auto.phase == MusicalPhase::Chill {
        0.65
    } else {
        1.0 + eff_rave * 0.20
    };
    let intensity_boost = base_boost + (0.72 - base_boost) * eff_calm;

    // Keep phase frequency continuous (never multiply `t` by a step-changing phase factor!)
    let dev_phase_off = ((dev_hash & 0xFF) as f32) / 255.0 * TAU;
    let kick_jump = if is_ambient || eff_calm >= 0.45 {
        0.0
    } else {
        (auto.kick_count.wrapping_mul(3) % 7) as f32
            * (0.35 + eff_rave * 0.28)
            * (1.0 - eff_calm / 0.45)
    };
    let beam_a = (t * 1.35 + dev_phase_off + kick_jump).sin() * 0.5 + 0.5;
    let beam_b = (t * -1.95 + dev_phase_off * 1.7 + 1.4).sin() * 0.5 + 0.5;
    // 3rd high-speed Hardstyle cross-beam that locks into converging V-sweeps during kick-rolls!
    let beam_c = if auto.kick_roll_env > 0.25 {
        let sweep = ((t * 4.2).sin() * 0.5 + 0.5) * 0.48;
        if auto.kick_count % 2 == 0 {
            0.5 - sweep
        } else {
            0.5 + sweep
        }
    } else {
        (t * 2.85 - dev_phase_off * 0.9 + kick_jump * 1.4).sin() * 0.5 + 0.5
    };

    // Gentle steady spotlight in Ambient / Smooth songs; razor-sharp optical shutter in Hardstyle/Rave
    let shutter = if is_ambient {
        0.75
    } else {
        let shutter_wave = ((t * (9.5 + eff_rave * 5.0)).sin() * 0.5 + 0.5).powf(0.5);
        let floor_s = 0.62 - eff_rave * 0.28;
        let fast_shutter = (floor_s
            + (1.0 - floor_s) * shutter_wave
            + hat_env * profile.hat_react * 0.5
            + kick_env * eff_rave * 0.45)
            .clamp(0.0, 1.0);
        fast_shutter + (0.76 - fast_shutter) * eff_calm
    };

    let bg = palette
        .primary
        .scale((profile.base_level * (0.22 - eff_rave * 0.14).max(0.05) * intensity_boost).clamp(0.0, 0.18));
    let beam_col =
        palette
            .secondary
            .lerp(palette.accent, 0.45 + hat_env * 0.45 * (1.0 - eff_calm * 0.6));
    let beam_b_col = palette.accent.lerp(Rgb::WHITE, (0.35 + eff_rave * 0.30) * (1.0 - eff_calm * 0.7));
    let beam_c_col = palette.primary.lerp(Rgb::WHITE, 0.55);

    // Scale beam half-width cleanly to actual fixture zone spacing:
    // - 1-zone spotlight: tight 0.16 width so beams slice past with dark pauses between sweeps!
    // - Multi-zone strip: adapts from 10-zone RGBIC (~0.13) down to 60-zone WLED (0.06 razor-sharp!)
    let beam_half_w = if count <= 1 {
        0.16
    } else {
        let span = (coords[count - 1] - coords[0]).abs().max(0.12);
        let zone_step = span / ((count - 1) as f32);
        (zone_step * (1.35 + eff_calm * 0.65 - eff_rave * 0.22)).clamp(0.055, 0.24)
    };
    let inv_w_a = 1.0 / beam_half_w;
    let inv_w_b = 1.0 / (beam_half_w * 0.92);
    let inv_w_c = 1.0 / (beam_half_w * 0.78);

    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let d_a = (u - beam_a).abs();
        let d_b = (u - beam_b).abs();
        let lit_a = (1.0 - d_a * inv_w_a).clamp(0.0, 1.0).powf(1.55);
        let lit_b = (1.0 - d_b * inv_w_b).clamp(0.0, 1.0).powf(1.75)
            * (0.55 + 0.45 * (auto.hat_level + auto.snare_level).clamp(0.0, 1.0));

        let mut col = bg;
        if lit_a > 0.02 {
            col = col.screen_blend(beam_col, (lit_a * shutter * intensity_boost).clamp(0.0, 1.0));
        }
        if lit_b > 0.02 {
            col = col.screen_blend(beam_b_col, (lit_b * intensity_boost).clamp(0.0, 1.0));
        }
        if eff_rave > 0.25 {
            let d_c = (u - beam_c).abs();
            let lit_c = (1.0 - d_c * inv_w_c).clamp(0.0, 1.0).powf(1.85)
                * ((eff_rave - 0.25) / 0.75)
                * (0.45 + kick_env * 0.55 + auto.kick_roll_env * 0.55);
            if lit_c > 0.02 {
                col = col.screen_blend(beam_c_col, lit_c.clamp(0.0, 1.0));
            }
        }
        *pixel = col;
    }

    // Crisp laser flashes on Hi-Hat & Snare hits (smoothly softened & tinted during smooth songs)
    let hat_hit =
        hat_env * profile.hat_react * if is_ambient { 0.55 } else { 1.0 - eff_calm * 0.78 };
    if hat_hit > 0.08 && count > 0 {
        let hat_c = Rgb::WHITE.lerp(palette.accent, eff_calm);
        let idx1 = hat_zone_index(auto.hat_count, dev_hash, 5, 1, count);
        zones[idx1] = zones[idx1].screen_blend(hat_c, hat_hit.min(1.0));
        if count >= 4 {
            let idx2_strength = (hat_hit * 0.85 * (1.0 - eff_calm)).min(1.0);
            if idx2_strength > 0.04 {
                let idx2 = hat_zone_index(auto.hat_count, dev_hash, 7, 3, count);
                zones[idx2] = zones[idx2].screen_blend(palette.accent, idx2_strength);
            }
        }
    }

    let snare_hit =
        snare_env * profile.snare_react * if is_ambient { 0.45 } else { 1.0 - eff_calm * 0.85 };
    if snare_hit > 0.06 {
        let flash_c = palette.accent.lerp(Rgb::WHITE, (0.7 + eff_rave * 0.22).min(0.95) * (1.0 - eff_calm * 0.8));
        for (i, p) in zones.iter_mut().enumerate() {
            let parity = (i as u64).wrapping_add(auto.snare_count) % 2 == 0;
            let weight = if count <= 2 || parity { 1.0 } else { eff_calm };
            let s = (snare_hit * 0.92 * weight).min(1.0);
            if s > 0.02 {
                *p = p.screen_blend(flash_c, s);
            }
        }
    }

    let sub_hit = kick_env * profile.sub_react * (1.0 - eff_calm * 0.35);
    if sub_hit > 0.06 {
        let kick_c = palette.secondary.lerp(Rgb::WHITE, eff_rave * 0.50);
        for (i, p) in zones.iter_mut().enumerate() {
            let u = coords.get(i).copied().unwrap_or(0.5);
            let center = (1.0 - (u - 0.5).abs() * 1.8).clamp(0.0, 1.0);
            *p = p.screen_blend(kick_c, (sub_hit * center * (0.75 + eff_rave * 0.25)).min(1.0));
        }
    }
}

/// Renders rhythmic distributed strobe/spark flashes driven by beats, hats & audio energy.
#[allow(clippy::too_many_arguments)]
fn render_sparkle_bed(
    auto: &AutoAnalysisState,
    profile: &RoleProfile,
    dev_hash: u64,
    palette: Palette,
    calm: f32,
    rave: f32,
    kick_env: f32,
    snare_env: f32,
    hat_env: f32,
    zones: &mut [Rgb],
) {
    let count = zones.len();
    let bg_scale = (0.12 - rave * 0.08).max(0.03);
    let base_bg = palette
        .primary
        .scale((profile.base_level * (bg_scale + auto.low_mid_level * 0.22)).clamp(0.0, 0.45));
    for p in zones.iter_mut() {
        *p = base_bg;
    }

    let step = (auto.motion_phase * profile.motion_speed * 8.0) as u64;
    let trigger_energy = (snare_env * profile.snare_react)
        .max(hat_env * profile.hat_react * 0.9)
        .max(kick_env * profile.sub_react * (0.8 + rave * 0.25))
        .max(auto.kick_roll_env * rave * 0.95)
        * (1.0 - calm * 0.78);

    if trigger_energy > 0.06 {
        let base_thresh = if count <= 2 {
            100.0f32
        } else if auto.phase == MusicalPhase::Drop {
            (68.0 + rave * 18.0).min(88.0)
        } else {
            (48.0 + rave * 20.0).min(76.0)
        };
        let calm_thresh = if count <= 2 { 55.0 } else { 22.0 };
        let threshold = (base_thresh + (calm_thresh - base_thresh) * calm).round() as u64;

        let snare_col = palette.accent.lerp(Rgb::WHITE, (0.75 + rave * 0.20).min(0.95) * (1.0 - calm));
        let soft_col = palette.secondary.lerp(palette.accent, 0.5);
        let col = if snare_env * profile.snare_react > 0.15 || (rave > 0.45 && kick_env > 0.4) {
            snare_col.lerp(soft_col, calm)
        } else {
            soft_col
        };

        for (i, p) in zones.iter_mut().enumerate() {
            let h = splitmix64(step.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ dev_hash ^ (i as u64));
            if (h % 100) < threshold {
                *p = p.screen_blend(col, trigger_energy.min(1.0));
            }
        }
    }
}

/// Automatic multi-beat & drop concert lightshow renderer (stage-coordinate & `RoleProfile` aware).
#[allow(clippy::too_many_arguments)]
fn render_auto_mode(
    auto: &AutoAnalysisState,
    cfg: &AutoConfig,
    role: DeviceRole,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    palette: Palette,
    now: Instant,
    target_fps: u32,
    min_packet_gap_ms: u32,
    strobe_hz: f32,
    zones: &mut [Rgb],
) {
    let count = zones.len();
    if count == 0 {
        return;
    }

    if auto.phase == MusicalPhase::Silence {
        // Blinders / Strobes (base_level == 0 or only_big_moments) stay completely dark on silence
        let idle = if profile.only_big_moments || profile.base_level <= 0.02 {
            Rgb::BLACK
        } else {
            palette.primary.scale(0.04 * profile.base_level)
        };
        for pixel in zones.iter_mut() {
            *pixel = idle;
        }
        return;
    }

    let kick_env = auto
        .last_kick_at
        .map(|t| (-now.duration_since(t).as_secs_f32() * 9.5).exp())
        .unwrap_or(0.0);
    let snare_env = auto
        .last_snare_at
        .map(|t| (-now.duration_since(t).as_secs_f32() * 11.5).exp())
        .unwrap_or(0.0);
    let hat_env = auto
        .last_hat_at
        .map(|t| (-now.duration_since(t).as_secs_f32() * 18.0).exp())
        .unwrap_or(0.0);

    // Smooth-song / ballad attenuation (`0.0` on Techno/EDM, `1.0` on ballads like "No Time To Die")
    let eff_smooth = effective_smoothness(auto, cfg);
    let calm = if cfg.adaptive_smooth && cfg.style != AutoStyle::Ambient {
        smooth_calm_factor(eff_smooth)
    } else {
        0.0
    };
    // Hardstyle / Rawstyle / Festival Rave overdrive (`0.0..1.0`, auto-detected or explicit `Rave` style!)
    let rave = effective_rave_drive(auto, cfg);
    let allow_strobe_now =
        cfg.style != AutoStyle::Ambient && cfg.strobe_on_drops && profile.allow_strobe && calm < 0.35;

    // -----------------------------------------------------------------------
    // BIG-MOMENTS-ONLY MODE (Arena White Blinders / Impact Fixtures!)
    // Stays completely DARK during Chill/Groove; illuminates ONLY on Build-Up
    // climax, Drop impacts/accents, and massive 100% white "BUUM!" blasts!
    // -----------------------------------------------------------------------
    if profile.only_big_moments {
        match auto.phase {
            MusicalPhase::Chill | MusicalPhase::Silence => {
                // Stay in ambush (pure black) until a truly big moment hits
            }
            MusicalPhase::Groove => {
                // In dedicated Rave / Hardstyle Overdrive, fire tight bar-downbeat blinder punches every 4th kick!
                if rave > 0.55 && auto.kick_count % 4 == 0 && kick_env > 0.20 && profile.drop_react > 0.01 {
                    let punch = kick_env.powf(2.0) * profile.drop_react * ((rave - 0.55) / 0.45) * 0.80;
                    let col = boom_blast_color(profile);
                    for p in zones.iter_mut() {
                        *p = p.screen_blend(col, punch.clamp(0.0, 1.0));
                    }
                }
            }
            MusicalPhase::Buildup => {
                let t = auto.buildup_tension.clamp(0.0, 1.0);
                if t > 0.60 {
                    let glow = ((t - 0.60) / 0.40).powf(1.8) * (0.55 + rave * 0.35 - calm * 0.22);
                    let shutter = if rave > 0.35 && t > 0.72 {
                        if auto.buildup_phase < 0.45 { 1.0 } else { 0.15 }
                    } else {
                        1.0
                    };
                    let col = palette.accent.lerp(Rgb::WHITE, rave * 0.45).scale((glow * shutter).clamp(0.0, 1.0));
                    for p in zones.iter_mut() {
                        *p = col;
                    }
                }
            }
            MusicalPhase::Drop => {
                // Big impact swell on Drop entry + punchy accent flashes on heavy kicks during Drop
                if let Some(drop_t) = auto.last_drop_at {
                    let dt = now.duration_since(drop_t).as_secs_f32();
                    if dt < 1.1 && profile.drop_react > 0.01 {
                        let punch_w = 1.0 - calm;
                        if punch_w > 0.01 {
                            apply_blinder_drop_swell(
                                dt,
                                palette,
                                profile.drop_react * punch_w,
                                zones,
                            );
                        }
                        if calm > 0.01 {
                            let swell = (-dt * 2.1).exp() * 0.45 * profile.drop_react * calm;
                            for p in zones.iter_mut() {
                                *p = p.screen_blend(palette.accent, swell.clamp(0.0, 1.0));
                            }
                        }
                    }
                }
                // Optional heavy drop downbeat pulses + crisp white-hot bar-downbeat blinder slams in Hardstyle!
                let drop_pulse = (kick_env * profile.sub_react)
                    .max(if auto.kick_count % 4 == 0 {
                        kick_env * profile.drop_react * (0.55 + rave * 0.40)
                    } else {
                        0.0
                    })
                    * (1.0 - calm * 0.70);
                if drop_pulse > 0.05 {
                    let col = if rave > 0.45 && auto.kick_count % 4 == 0 {
                        palette.secondary.lerp(boom_blast_color(profile), ((rave - 0.45) / 0.55).clamp(0.0, 1.0))
                    } else {
                        palette.secondary
                    };
                    for p in zones.iter_mut() {
                        *p = p.screen_blend(col, drop_pulse.clamp(0.0, 1.0));
                    }
                }
                if rave > 0.45 && auto.kick_roll_env > 0.30 && profile.drop_react > 0.01 {
                    let roll_hit = (auto.kick_roll_env * rave * profile.drop_react * 0.85).clamp(0.0, 1.0);
                    let col = boom_blast_color(profile);
                    for p in zones.iter_mut() {
                        *p = p.screen_blend(col, roll_hit);
                    }
                }
            }
        }

        // Peak strobe if user explicitly enabled allow_strobe on a Blinder (NEVER in Ambient or Smooth songs!)
        if allow_strobe_now {
            if let Some(st_t) = auto.last_peak_strobe_at {
                let dt = now.duration_since(st_t).as_secs_f32();
                if dt < 0.32 {
                    apply_strobe(
                        dt,
                        target_fps,
                        min_packet_gap_ms,
                        strobe_hz.min(14.0),
                        palette,
                        zones,
                    );
                }
            }
        }

        // Massive "BUUM!" impact -> full 100% Blinder blast (soft cinematic bloom in Ambient / Smooth songs)!
        if profile.boom_react > 0.01 {
            if let Some(boom_t) = auto.last_boom_at {
                let dt = now.duration_since(boom_t).as_secs_f32();
                if dt < 0.48 {
                    let raw_blast = boom_blast_color(profile);
                    let tint = if cfg.style == AutoStyle::Ambient {
                        0.55
                    } else {
                        (calm * 0.85).clamp(0.0, 0.85)
                    };
                    let blast_col = if tint > 0.05 {
                        raw_blast.lerp(palette.accent, tint)
                    } else {
                        raw_blast
                    };
                    let strength = if cfg.style == AutoStyle::Ambient {
                        profile.boom_react * 0.55
                    } else {
                        profile.boom_react * (1.0 - calm * 0.65)
                    };
                    apply_boom_white_flash(dt, blast_col, strength, zones);
                }
            }
        }
        return;
    }

    // -----------------------------------------------------------------------
    // CONTINUOUS / REACTIVE MODES (Main LED Bars, Lasers, Strobes, Wash, Wings)
    // -----------------------------------------------------------------------
    let phase_t = auto.motion_phase * profile.motion_speed;
    let bed_scale = profile.base_level;

    // Dedicated Motion Modes (LaserScan / Sparkle / PulseVu / StaticHold) or classic Style Wave.
    // During Buildup, smoothly crossfade between energetic `render_auto_buildup` and the calm bed
    // across `calm ∈ [0..1]` so there is NEVER a blackout dead-zone or abrupt step jump!
    if auto.phase == MusicalPhase::Buildup && cfg.style != AutoStyle::Ambient && calm < 0.999 {
        render_auto_buildup(
            auto,
            palette,
            coords,
            profile,
            snare_env * profile.snare_react * (1.0 - calm * 0.75),
            zones,
        );
        if calm > 0.001 {
            let mut smooth_buf = vec![Rgb::BLACK; count];
            render_smooth_wave_bed(
                auto,
                cfg.style == AutoStyle::Ambient,
                profile,
                coords,
                dev_hash,
                palette,
                phase_t,
                kick_env,
                hat_env,
                &mut smooth_buf,
            );
            for (dst, src) in zones.iter_mut().zip(smooth_buf.iter()) {
                *dst = dst.lerp(*src, calm);
            }
        }
    } else {
        match profile.motion_mode {
            MotionMode::LaserScan => {
                render_laser_scan_bed(
                    auto, cfg, profile, coords, dev_hash, palette, calm, rave, kick_env, snare_env,
                    hat_env, zones,
                );
            }
            MotionMode::Sparkle => {
                render_sparkle_bed(
                    auto, profile, dev_hash, palette, calm, rave, kick_env, snare_env, hat_env,
                    zones,
                );
            }
            MotionMode::StaticHold => {
                let level = (bed_scale * (0.20 + auto.total_level * 0.45)
                    + auto.sub_level * profile.sub_react * 0.45)
                    .clamp(0.0, 1.0);
                let col = palette
                    .primary
                    .lerp(
                        palette.secondary,
                        (auto.sub_level * profile.sub_react).clamp(0.0, 1.0),
                    )
                    .scale(level);
                for p in zones.iter_mut() {
                    *p = col;
                }
                if kick_env * profile.sub_react > 0.05 {
                    let s = (kick_env * profile.sub_react * (0.75 - calm * 0.35)).clamp(0.0, 1.0);
                    for p in zones.iter_mut() {
                        *p = p.screen_blend(palette.secondary, s);
                    }
                }
                let snare_s = snare_env * profile.snare_react * (1.0 - calm * 0.88);
                if snare_s > 0.05 {
                    apply_flash((snare_s * 0.85).min(1.0), palette, zones);
                }
                let hat_s = hat_env * profile.hat_react * (1.0 - calm * 0.75);
                if hat_s > 0.08 {
                    let s = (hat_s * 0.55).min(1.0);
                    let idx = hat_zone_index(auto.hat_count, dev_hash, 3, 1, count);
                    zones[idx] = zones[idx].screen_blend(palette.accent, s);
                }
            }
            MotionMode::PulseVu => {
                let reactive_vu = (auto.sub_level * profile.sub_react * 0.78
                    + kick_env * profile.sub_react * 0.38 * (1.0 - calm * 0.45))
                    .clamp(0.0, 1.0);
                let vu_reach = (bed_scale * 0.14 + reactive_vu).clamp(0.0, 1.0);
                let bed_floor = 0.08 * bed_scale;
                let vu_gain = (bed_scale * 0.55 + reactive_vu * 0.85).clamp(0.0, 1.0);

                for (i, pixel) in zones.iter_mut().enumerate() {
                    let u = coords.get(i).copied().unwrap_or(0.5);
                    let local_t = if count <= 1 {
                        0.5
                    } else {
                        i as f32 / (count - 1) as f32
                    };
                    // 1-zone bulbs modulate directly with `vu_reach`; Left/Right Wings expand
                    // outward from their inner edge so edge-placed wings stay lively!
                    let vu_lit = if count == 1 {
                        vu_reach
                    } else {
                        let dist = match role {
                            DeviceRole::LeftWing => 1.0 - local_t,
                            DeviceRole::RightWing => local_t,
                            _ => (u - 0.5).abs() * 2.0,
                        };
                        (1.0 - ((dist - vu_reach) * 3.2).clamp(0.0, 1.0)).powf(1.5)
                    };
                    let chase = ((local_t * 1.5 - phase_t * 0.9) * TAU).sin() * 0.5 + 0.5;
                    *pixel = palette
                        .primary
                        .lerp(palette.secondary, chase)
                        .scale((bed_floor + vu_lit * vu_gain).clamp(0.0, 1.0));
                }
                let kick_punch = kick_env * profile.sub_react * (1.0 - calm * 0.90);
                if kick_punch > 0.05 {
                    let left = auto.kick_count % 2 == 1;
                    apply_half_hit(
                        left,
                        kick_punch * 0.9,
                        palette,
                        coords,
                        role,
                        zones,
                    );
                }
                let snare_punch = snare_env * profile.snare_react * (1.0 - calm * 0.88);
                if snare_punch > 0.05 {
                    apply_snare_edges(
                        snare_punch * 0.9,
                        palette,
                        coords,
                        role,
                        profile,
                        zones,
                    );
                }
                let hat_pop = hat_env * profile.hat_react * (1.0 - calm * 0.78);
                if hat_pop > 0.08 {
                    let idx = hat_zone_index(auto.hat_count, dev_hash, 7, 0, count);
                    let hat_c = Rgb::WHITE.lerp(palette.accent, calm);
                    zones[idx] = zones[idx].screen_blend(hat_c, (hat_pop * 0.75).min(1.0));
                }
            }
            MotionMode::Wave => {
                render_wave_auto_style(
                    auto,
                    cfg,
                    role,
                    profile,
                    coords,
                    dev_hash,
                    palette,
                    phase_t,
                    calm,
                    rave,
                    kick_env,
                    snare_env,
                    hat_env,
                    zones,
                );
            }
        }

        // Peak Strobe burst on heavy Kick+Snare double hits, 8-kick Hardstyle bar-drops, or kick-rolls
        // (NEVER in Ambient or Smooth songs; always Wi-Fi-safe via apply_strobe!)
        if allow_strobe_now {
            let mut strobed = false;
            if let Some(st_t) = auto.last_peak_strobe_at {
                let dt = now.duration_since(st_t).as_secs_f32();
                let dur = if rave > 0.55 { 0.38 } else { 0.34 };
                if dt < dur {
                    apply_strobe(
                        dt,
                        target_fps,
                        min_packet_gap_ms,
                        strobe_hz.min(14.0),
                        palette,
                        zones,
                    );
                    strobed = true;
                }
            }
            if !strobed && rave >= 0.50 && auto.kick_roll_env > 0.52 && auto.phase == MusicalPhase::Drop {
                apply_strobe(
                    auto.motion_phase * 0.25,
                    target_fps,
                    min_packet_gap_ms,
                    strobe_hz.min(14.0),
                    palette,
                    zones,
                );
            }
        }

        // Drop Shockwave: continuously blends energetic shockwave (1 - calm) into warm cinematic
        // accent bloom (calm) with zero pop-in or discontinuity!
        if profile.drop_react > 0.01 {
            if let Some(drop_t) = auto.last_drop_at {
                let dt = now.duration_since(drop_t).as_secs_f32();
                if cfg.style == AutoStyle::Ambient {
                    if dt < 0.9 {
                        let bloom = (-dt * 3.0).exp() * 0.65 * profile.drop_react;
                        for pixel in zones.iter_mut() {
                            *pixel = pixel.screen_blend(palette.accent, bloom);
                        }
                    }
                } else {
                    let shock_w = 1.0 - calm;
                    if shock_w > 0.01 && dt < 0.78 {
                        apply_drop(dt, palette, coords, profile.drop_react * shock_w, zones);
                    }
                    if calm > 0.01 && dt < 1.05 {
                        let bloom = (-dt * 2.5).exp() * 0.58 * profile.drop_react * calm;
                        for pixel in zones.iter_mut() {
                            *pixel = pixel.screen_blend(palette.accent, bloom);
                        }
                    }
                }
            }
        }
    }

    if profile.smooth_wash {
        smooth_for_wash(zones, 0.65);
    } else if calm > 0.50 {
        smooth_for_wash(zones, ((calm - 0.50) * 1.10).clamp(0.0, 0.55));
    }

    // Massive "BUUM!" / Drop impact -> 100% pure white blast in energetic songs,
    // softened warm palette-accent cinematic swell in Ambient / Smooth songs!
    if profile.boom_react > 0.01 {
        if let Some(boom_t) = auto.last_boom_at {
            let dt = now.duration_since(boom_t).as_secs_f32();
            if dt < 0.42 {
                let raw_blast = boom_blast_color(profile);
                let tint = if cfg.style == AutoStyle::Ambient {
                    0.55
                } else {
                    (calm * 0.85).clamp(0.0, 0.85)
                };
                let blast_col = if tint > 0.05 {
                    raw_blast.lerp(palette.accent, tint)
                } else {
                    raw_blast
                };
                let strength = if cfg.style == AutoStyle::Ambient {
                    profile.boom_react * 0.55
                } else {
                    profile.boom_react * (1.0 - calm * 0.65)
                };
                apply_boom_white_flash(dt, blast_col, strength, zones);
            }
        }
    }
}

/// Lush, smooth flowing wave bed used for `Ambient` style and seamlessly crossfaded in
/// when `adaptive_smooth` detects a ballad / cinematic song.
#[allow(clippy::too_many_arguments)]
fn render_smooth_wave_bed(
    auto: &AutoAnalysisState,
    is_ambient: bool,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    palette: Palette,
    phase_t: f32,
    kick_env: f32,
    hat_env: f32,
    zones: &mut [Rgb],
) {
    let count = zones.len();
    let bed_scale = profile.base_level;
    let sub_k = kick_env * profile.sub_react;
    let hat_k = hat_env * profile.hat_react;

    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let wave = ((u * 1.2 - phase_t * 0.28) * TAU).sin() * 0.5 + 0.5;
        let base_level = if is_ambient {
            (0.18 + auto.total_level * 0.45 + auto.sub_level * profile.sub_react * 0.30) * bed_scale
        } else {
            (0.18
                + auto.total_level * 0.42
                + auto.low_mid_level * 0.14
                + auto.sub_level * profile.sub_react * 0.28)
                * bed_scale
        };
        let mut col = palette
            .primary
            .lerp(palette.secondary, wave)
            .scale(base_level.clamp(0.0, 0.95));
        if sub_k > 0.05 {
            let center = (1.0 - (u - 0.5).abs() * 1.6).clamp(0.0, 1.0);
            col = col.screen_blend(
                palette.secondary,
                sub_k * center * if is_ambient { 0.55 } else { 0.48 },
            );
        }
        *pixel = col;
    }
    let gentle_hat = hat_k * if is_ambient { 0.55 } else { 0.35 };
    if gentle_hat > 0.08 && count > 0 {
        let idx = hat_zone_index(auto.hat_count, dev_hash, 3, 1, count);
        zones[idx] = zones[idx].screen_blend(palette.accent, gentle_hat.min(1.0));
    }
}

/// Defqon.1 / Qlimax-style high-contrast Hardstyle festival choreography:
/// dark negative-space valleys between kicks so every 150 BPM kick explodes with alternating
/// 4-beat geometry (Center-Out Shockwave -> Left/Quarter Slam -> Outer Pinch-In -> Right/Quarter Slam),
/// multi-zone cyber screech sparks, and converging kick-roll machine-gun sweeps!
#[allow(clippy::too_many_arguments)]
fn render_hardstyle_rave_wave(
    auto: &AutoAnalysisState,
    role: DeviceRole,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    palette: Palette,
    phase_t: f32,
    kick_env: f32,
    snare_env: f32,
    hat_env: f32,
    zones: &mut [Rgb],
) {
    let count = zones.len();
    if count == 0 {
        return;
    }
    let bed_scale = profile.base_level;
    let sub_k = (kick_env * profile.sub_react).clamp(0.0, 1.0);
    let snare_k = (snare_env * profile.snare_react).clamp(0.0, 1.0);
    let hat_k = (hat_env * profile.hat_react).clamp(0.0, 1.0);
    let is_drop = auto.phase == MusicalPhase::Drop;

    // Deep high-contrast dark stage bed between kicks so every slam pops like Qlimax!
    let dark_floor = if is_drop { 0.06 } else { 0.08 };
    let kick_flash = sub_k.powf(0.72);
    let beat_in_bar = auto.kick_count % 4;
    let shock_rad = (1.0 - kick_env.clamp(0.0, 1.0)) * 1.12;

    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let dist_c = (u - 0.5).abs() * 2.0; // 0 at center, 1 at outer edges
        let laser_chase = ((dist_c * 2.4 - phase_t * 1.95) * TAU).sin() * 0.5 + 0.5;

        let mut col = palette
            .primary
            .lerp(palette.secondary, laser_chase)
            .scale(((dark_floor + laser_chase * 0.14 * auto.total_level) * bed_scale).clamp(0.0, 0.35));

        if kick_flash > 0.04 {
            match beat_in_bar {
                0 => {
                    // Beat 1 (Bar Downbeat): Blazing Center-Out Shockwave Ring + White Core!
                    let ring = (1.0 - (dist_c - shock_rad).abs() * 3.8).clamp(0.0, 1.0);
                    let core = (1.0 - dist_c * 1.35).clamp(0.0, 1.0) * kick_flash;
                    let c_ring = palette.accent.lerp(Rgb::WHITE, 0.72);
                    col = col.screen_blend(c_ring, (ring * kick_flash * 1.15).clamp(0.0, 1.0));
                    col = col.screen_blend(Rgb::WHITE, (core * 0.65).clamp(0.0, 1.0));
                }
                1 => {
                    // Beat 2: Hard Left-Wing / Odd-Quarter Slam (opposite side stays dark for contrast!)
                    let quarter = ((u * 4.0).floor() as i32).clamp(0, 3);
                    let hit = match role {
                        DeviceRole::LeftWing => true,
                        DeviceRole::RightWing => false,
                        _ => u < 0.5 || quarter == 2,
                    };
                    if hit || count == 1 {
                        let edge_hot = if (u - 0.5).abs() < 0.12 { 0.85 } else { 0.45 };
                        let c_hit = palette.secondary.lerp(Rgb::WHITE, edge_hot * kick_flash);
                        col = col.screen_blend(c_hit, kick_flash);
                    }
                }
                2 => {
                    // Beat 3: Outer-Edge Reverse-Bass Pinch-In toward center!
                    let pinch_pos = 1.0 - shock_rad * 0.85;
                    let band = (1.0 - (dist_c - pinch_pos).abs() * 3.2).clamp(0.0, 1.0);
                    let c_pinch = palette.primary.lerp(palette.accent, 0.65).lerp(Rgb::WHITE, 0.45);
                    col = col.screen_blend(c_pinch, (band * kick_flash * 1.1).clamp(0.0, 1.0));
                }
                _ => {
                    // Beat 4: Hard Right-Wing / Even-Quarter Slam!
                    let quarter = ((u * 4.0).floor() as i32).clamp(0, 3);
                    let hit = match role {
                        DeviceRole::RightWing => true,
                        DeviceRole::LeftWing => false,
                        _ => u >= 0.5 || quarter == 1,
                    };
                    if hit || count == 1 {
                        let edge_hot = if (u - 0.5).abs() < 0.12 { 0.85 } else { 0.50 };
                        let c_hit = palette.accent.lerp(Rgb::WHITE, edge_hot * kick_flash);
                        col = col.screen_blend(c_hit, kick_flash);
                    }
                }
            }
        }

        // Kick-roll converging machine-gun laser blades!
        if auto.kick_roll_env > 0.15 {
            let roll_pos = 1.0 - ((phase_t * 3.8).fract());
            let blade = (1.0 - (dist_c - roll_pos).abs() * 4.8).clamp(0.0, 1.0);
            if blade > 0.05 {
                let roll_c = palette.accent.lerp(Rgb::WHITE, 0.78);
                col = col.screen_blend(roll_c, (blade * auto.kick_roll_env).clamp(0.0, 1.0));
            }
        }

        *pixel = col;
    }

    // Hardstyle Screech / Snare razor-sharp edge flash + alternating cyber sparks
    if snare_k > 0.05 {
        apply_snare_edges((snare_k * 1.0).min(1.0), palette, coords, role, profile, zones);
        if count >= 4 && snare_k > 0.25 {
            let spark_n = (count / 4).clamp(2, 6);
            let step = auto.snare_count.wrapping_mul(17) ^ dev_hash;
            for k in 0..spark_n {
                let idx = (splitmix64(step.wrapping_add(k as u64)) % (count as u64)) as usize;
                zones[idx] = zones[idx].screen_blend(Rgb::WHITE, (snare_k * 0.92).min(1.0));
            }
        }
    }

    // Multi-zone electric Hi-Hat / High-Screech glitch sparks
    if hat_k > 0.07 {
        let spark_n = if count >= 8 { 3 } else { 1 };
        for k in 0..spark_n {
            let idx = hat_zone_index(auto.hat_count, dev_hash, 5 + (k as u64) * 2, k as u64, count);
            let c = if k == 0 { Rgb::WHITE } else { palette.accent.lerp(Rgb::WHITE, 0.5) };
            zones[idx] = zones[idx].screen_blend(c, (hat_k * 0.90).min(1.0));
        }
    }
}

/// Classic Concert / Club / Rave / Ambient wave-based Auto Mode rendering driven by `RoleProfile` weights.
#[allow(clippy::too_many_arguments)]
fn render_wave_auto_style(
    auto: &AutoAnalysisState,
    cfg: &AutoConfig,
    role: DeviceRole,
    profile: &RoleProfile,
    coords: &[f32],
    dev_hash: u64,
    palette: Palette,
    phase_t: f32,
    calm: f32,
    rave: f32,
    kick_env: f32,
    snare_env: f32,
    hat_env: f32,
    zones: &mut [Rgb],
) {
    let count = zones.len();
    let bed_scale = profile.base_level;
    let sub_k = kick_env * profile.sub_react;
    let snare_k = snare_env * profile.snare_react;
    let hat_k = hat_env * profile.hat_react;

    if cfg.style == AutoStyle::Ambient {
        render_smooth_wave_bed(
            auto, true, profile, coords, dev_hash, palette, phase_t, kick_env, hat_env, zones,
        );
        return;
    }

    // Continuous smooth crossfade into the ballad wave bed (`smooth_mix: 0 -> 1` across `calm ∈ [0.25..0.80]`)
    // eliminates any phase jump or brightness step when transitioning between genres!
    let smooth_mix = ((calm - 0.25) / 0.55).clamp(0.0, 1.0);
    if smooth_mix >= 0.999 {
        render_smooth_wave_bed(
            auto, false, profile, coords, dev_hash, palette, phase_t, kick_env, hat_env, zones,
        );
        return;
    }

    let punch_scale = 1.0 - calm;
    let hat_col = Rgb::WHITE.lerp(palette.accent, calm);

    match cfg.style {
        AutoStyle::Ambient => {}

        AutoStyle::Rave => {
            render_hardstyle_rave_wave(
                auto, role, profile, coords, dev_hash, palette, phase_t, kick_env, snare_env,
                hat_env, zones,
            );
        }

        AutoStyle::Club => {
            let vu_reach = (0.15 + auto.sub_level * profile.sub_react * 0.72 + sub_k * 0.35)
                .clamp(0.0, 1.0);
            for (i, pixel) in zones.iter_mut().enumerate() {
                let u = coords.get(i).copied().unwrap_or(0.5);
                let dist_center = (u - 0.5).abs() * 2.0;
                let vu_lit = (1.0 - ((dist_center - vu_reach) * 3.2).clamp(0.0, 1.0)).powf(1.5);
                let chase = ((dist_center * 1.5 - phase_t * 0.9) * TAU).sin() * 0.5 + 0.5;
                *pixel = palette
                    .primary
                    .lerp(palette.secondary, chase)
                    .scale(((0.10 + vu_lit * 0.85) * bed_scale).clamp(0.0, 1.0));
            }
            if snare_k * punch_scale > 0.05 {
                apply_snare_edges(
                    (snare_k * punch_scale * 0.9).min(1.0),
                    palette,
                    coords,
                    role,
                    profile,
                    zones,
                );
            }
            if hat_k * punch_scale > 0.08 {
                let idx = hat_zone_index(auto.hat_count, dev_hash, 7, 0, count);
                zones[idx] = zones[idx].screen_blend(hat_col, (hat_k * punch_scale * 0.75).min(1.0));
            }
        }

        AutoStyle::Concert => match auto.phase {
            MusicalPhase::Chill | MusicalPhase::Buildup => {
                for (i, pixel) in zones.iter_mut().enumerate() {
                    let u = coords.get(i).copied().unwrap_or(0.5);
                    let wave = ((u * 1.3 - phase_t * 0.35) * TAU).sin() * 0.5 + 0.5;
                    let glow = (0.14
                        + auto.low_mid_level * 0.32
                        + auto.sub_level * profile.sub_react * 0.25)
                        * bed_scale;
                    let mut col = palette
                        .primary
                        .lerp(palette.secondary, wave)
                        .scale(glow.clamp(0.0, 0.78));
                    if sub_k > 0.06 {
                        let center = (1.0 - (u - 0.5).abs() * 1.8).clamp(0.0, 1.0);
                        col = col.screen_blend(palette.secondary, sub_k * center * 0.65);
                    }
                    *pixel = col;
                }
                if hat_k > 0.10 {
                    let idx = hat_zone_index(auto.hat_count, dev_hash, 5, 2, count);
                    zones[idx] = zones[idx].screen_blend(palette.accent, (hat_k * 0.55).min(1.0));
                }
            }

            MusicalPhase::Groove => {
                for (i, pixel) in zones.iter_mut().enumerate() {
                    let u = coords.get(i).copied().unwrap_or(0.5);
                    let sweep = ((u * 1.1 - phase_t * 0.65) * TAU).sin() * 0.5 + 0.5;
                    *pixel = palette
                        .primary
                        .lerp(palette.secondary, sweep * 0.5)
                        .scale(((0.10 + auto.low_mid_level * 0.24) * bed_scale).clamp(0.0, 0.65));
                }

                if sub_k > 0.04 {
                    if auto.kick_count % 4 == 0 {
                        for (i, pixel) in zones.iter_mut().enumerate() {
                            let u = coords.get(i).copied().unwrap_or(0.5);
                            let center = (1.0 - (u - 0.5).abs() * 1.7).clamp(0.0, 1.0);
                            *pixel = pixel.screen_blend(
                                palette.secondary.lerp(Rgb::WHITE, 0.45 * punch_scale),
                                (sub_k * center).min(1.0),
                            );
                        }
                    } else if sub_k * punch_scale > 0.04 {
                        let left = auto.kick_count % 2 == 1;
                        apply_half_hit(
                            left,
                            (sub_k * punch_scale * 0.85).min(1.0),
                            palette,
                            coords,
                            role,
                            zones,
                        );
                    }
                }

                if snare_k * punch_scale > 0.04 {
                    apply_snare_edges(
                        (snare_k * punch_scale * 0.95).min(1.0),
                        palette,
                        coords,
                        role,
                        profile,
                        zones,
                    );
                }

                if hat_k * punch_scale > 0.08 {
                    let idx = hat_zone_index(auto.hat_count, dev_hash, 3, 1, count);
                    zones[idx] = zones[idx].screen_blend(hat_col, (hat_k * punch_scale * 0.80).min(1.0));
                }
            }

            MusicalPhase::Drop => {
                let drop_scale = (0.35 + profile.drop_react * 0.65).clamp(0.0, 1.0);
                for (i, pixel) in zones.iter_mut().enumerate() {
                    let u = coords.get(i).copied().unwrap_or(0.5);
                    let dist_center = (u - 0.5).abs() * 2.0;
                    let wave = ((dist_center * 1.6 - phase_t * 1.45) * TAU).sin() * 0.5 + 0.5;
                    let ambient_bed = (0.28 + auto.low_mid_level * 0.25) * bed_scale;
                    let reactive_sub = auto.sub_level * profile.sub_react * 0.55;
                    let energy = ((ambient_bed + reactive_sub) * drop_scale).clamp(0.0, 0.95);
                    *pixel = palette
                        .primary
                        .lerp(palette.secondary, wave)
                        .scale(energy);
                }

                if sub_k * punch_scale > 0.04 {
                    let left = auto.kick_count % 2 == 0;
                    apply_half_hit(left, (sub_k * punch_scale).min(1.0), palette, coords, role, zones);
                }

                if snare_k * punch_scale > 0.05 {
                    apply_flash((snare_k * punch_scale * 0.85).min(1.0), palette, zones);
                }

                if hat_k * punch_scale > 0.08 {
                    let idx = hat_zone_index(auto.hat_count, dev_hash, 5, 1, count);
                    zones[idx] = zones[idx].screen_blend(hat_col, (hat_k * punch_scale * 0.75).min(1.0));
                }
            }

            MusicalPhase::Silence => {}
        },
    }

    // Auto-Overdrive crossfade: even in Concert or Club style, when a fat Hardstyle/Hardcore
    // drop/groove hits (`rave > 0.35`), seamlessly blend in the Defqon.1 choreography!
    if matches!(cfg.style, AutoStyle::Concert | AutoStyle::Club)
        && matches!(auto.phase, MusicalPhase::Drop | MusicalPhase::Groove)
    {
        let rave_mix = ((rave - 0.35) / 0.45).clamp(0.0, 1.0) * (1.0 - smooth_mix);
        if rave_mix > 0.01 {
            let mut rave_buf = vec![Rgb::BLACK; count];
            render_hardstyle_rave_wave(
                auto,
                role,
                profile,
                coords,
                dev_hash,
                palette,
                phase_t,
                kick_env,
                snare_env,
                hat_env,
                &mut rave_buf,
            );
            for (dst, src) in zones.iter_mut().zip(rave_buf.iter()) {
                *dst = dst.lerp(*src, rave_mix);
            }
        }
    }

    if smooth_mix > 0.001 {
        let mut smooth_buf = vec![Rgb::BLACK; count];
        render_smooth_wave_bed(
            auto,
            false,
            profile,
            coords,
            dev_hash,
            palette,
            phase_t,
            kick_env,
            hat_env,
            &mut smooth_buf,
        );
        for (dst, src) in zones.iter_mut().zip(smooth_buf.iter()) {
            *dst = dst.lerp(*src, smooth_mix);
        }
    }
}

/// Applies crisp white/accent snare cracks on outer edges (or full-fixture for Accent/Strobe/Wash).
/// Respects `profile.snare_react` directly without hidden double-attenuation!
fn apply_snare_edges(
    strength: f32,
    palette: Palette,
    coords: &[f32],
    role: DeviceRole,
    profile: &RoleProfile,
    zones: &mut [Rgb],
) {
    let col = palette.accent.lerp(Rgb::WHITE, strength * 0.78);
    if matches!(role, DeviceRole::Accent | DeviceRole::Strobe) || profile.smooth_wash {
        for p in zones.iter_mut() {
            *p = p.screen_blend(col, strength);
        }
        return;
    }
    let count = zones.len();
    if count <= 2 {
        for p in zones.iter_mut() {
            *p = p.screen_blend(col, strength);
        }
        return;
    }
    let edge_n = (count / 3).max(1);
    let right_start = count.saturating_sub(edge_n).max(edge_n);
    for (i, p) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let stage_edge = (u - 0.5).abs() * 2.0 >= 0.55;
        let local_edge = i < edge_n || i >= right_start;
        if local_edge || stage_edge {
            *p = p.screen_blend(col, strength);
        }
    }
}

/// Full-strip 100% pure white (or warm blinder white) blast for massive bass booms & drop impacts.
fn apply_boom_white_flash(dt: f32, blast_col: Rgb, strength: f32, zones: &mut [Rgb]) {
    let s = strength.clamp(0.0, 1.0);
    if s <= 0.01 {
        return;
    }
    if dt < 0.085 {
        if s >= 0.99 {
            for pixel in zones.iter_mut() {
                *pixel = blast_col;
            }
        } else {
            for pixel in zones.iter_mut() {
                *pixel = pixel.lerp(blast_col, s);
            }
        }
    } else {
        let env = ((-(dt - 0.085) * 10.0).exp() * s).clamp(0.0, 1.0);
        for pixel in zones.iter_mut() {
            *pixel = pixel.lerp(blast_col, env);
        }
    }
}

/// Smoothly converging Build-Up tension effect using wrapped `buildup_phase` (no FM phase jumps).
fn render_auto_buildup(
    auto: &AutoAnalysisState,
    palette: Palette,
    coords: &[f32],
    profile: &RoleProfile,
    snare_strength: f32,
    zones: &mut [Rgb],
) {
    let ramp = auto.buildup_tension.clamp(0.1, 1.0);
    if profile.dim_on_buildup {
        if profile.base_level <= 0.01 {
            return;
        }
        let wash_col = palette
            .primary
            .scale((0.35 * profile.base_level * (1.0 - ramp * 0.7)).clamp(0.04, 0.4));
        for pixel in zones.iter_mut() {
            *pixel = wash_col;
        }
        return;
    }

    // Strobe / dark-bed fixtures emit crisp accelerating flashes during Build-Up instead of a solid white bar
    if profile.motion_mode == MotionMode::Sparkle || profile.base_level <= 0.02 {
        let flash_on = auto.buildup_phase < (0.14 + ramp * 0.12);
        if flash_on {
            let col = palette.accent.lerp(Rgb::WHITE, ramp * 0.75);
            let intensity = (0.35 + ramp * 0.65).clamp(0.0, 1.0);
            for pixel in zones.iter_mut() {
                *pixel = col.scale(intensity);
            }
        }
        if snare_strength > 0.06 {
            apply_flash((snare_strength * 0.7 * ramp).min(1.0), palette, zones);
        }
        return;
    }

    let count = zones.len();
    let pulse = (auto.buildup_phase * TAU).sin() * 0.5 + 0.5;
    for (i, pixel) in zones.iter_mut().enumerate() {
        let u = coords.get(i).copied().unwrap_or(0.5);
        let local_u = if count <= 1 {
            0.5
        } else {
            i as f32 / (count - 1) as f32
        };
        // Blend stage & local center so edge-mounted fixtures stay vivid through the climax
        let dist_center = ((u - 0.5).abs() * 2.0) * 0.5 + ((local_u - 0.5).abs() * 2.0) * 0.5;
        let band_width = 1.05 - ramp * 0.80;
        let in_band = (1.0 - (dist_center / band_width.max(0.16))).clamp(0.0, 1.0);
        let intensity = (0.22 + ramp * 0.78) * (0.45 + 0.55 * pulse) * in_band;
        let col = palette.secondary.lerp(Rgb::WHITE, ramp * 0.82);
        *pixel = col.scale(intensity);
    }
    if snare_strength > 0.06 {
        apply_flash((snare_strength * 0.45 * ramp).min(1.0), palette, zones);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::show::{CueEvent, SceneClip, WaveformData};
    use std::time::Duration;

    #[test]
    fn timeline_blackout_kills_base_scene() {
        let mut st = ConsoleState::new(vec![]);
        st.active_show = Some(Show {
            id: "test".to_string(),
            title: "Test".to_string(),
            artist: "Example Band".to_string(),
            match_aliases: vec![],
            duration_ms: 10_000,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![SceneClip {
                id: "s1".to_string(),
                start_ms: 0,
                end_ms: 10_000,
                scene: BaseScene::Wash,
                palette_index: 1,
                dimmer: 1.0,
                target_role: None,
            }],
            cues: vec![CueEvent {
                id: "b1".to_string(),
                cue: LiveCue::Blackout,
                start_ms: 1000,
                end_ms: 2000,
                target_role: None,
            }],
            auto_markers: vec![],
        });

        let now = Instant::now();
        let during = render_zones(&st, now, Some(1500), None).zones;
        assert!(during.iter().all(|&p| p == Rgb::BLACK));

        let after = render_zones(&st, now, Some(2500), None).zones;
        assert!(after.iter().any(|p| p.r > 100));

        let at_end = render_zones(&st, now, Some(10_000), None).zones;
        assert!(at_end.iter().any(|p| p.r > 100));
    }

    #[test]
    fn timeline_drop_creates_center_bright_wave() {
        let mut st = ConsoleState::new(vec![]);
        st.active_show = Some(Show {
            id: "test".to_string(),
            title: "Test".to_string(),
            artist: "Example Band".to_string(),
            match_aliases: vec![],
            duration_ms: 10_000,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![SceneClip {
                id: "s1".to_string(),
                start_ms: 0,
                end_ms: 10_000,
                scene: BaseScene::Off,
                palette_index: 0,
                dimmer: 1.0,
                target_role: None,
            }],
            cues: vec![CueEvent {
                id: "d1".to_string(),
                cue: LiveCue::Drop,
                start_ms: 2000,
                end_ms: 2000,
                target_role: None,
            }],
            auto_markers: vec![],
        });

        let zones = render_zones(&st, Instant::now(), Some(2040), None).zones;
        assert!(zones[4].b > zones[0].b);
        assert!(zones[5].b > zones[9].b);
    }

    #[test]
    fn auto_mode_drop_lights_center_brighter_than_silence() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        let now = Instant::now();

        let silent = AutoAnalysisState::default();
        let out_silent = render_zones(&st, now, None, Some(&silent)).zones;

        let mut drop_state = AutoAnalysisState::default();
        drop_state.phase = MusicalPhase::Drop;
        drop_state.sub_level = 0.9;
        drop_state.total_level = 0.95;
        drop_state.last_drop_at = Some(now);
        drop_state.last_audio_at = Some(now);

        let out_drop = render_zones(&st, now, None, Some(&drop_state)).zones;
        assert!(out_drop[4].b > out_silent[4].b + 100);
    }

    #[test]
    fn auto_mode_boom_flashes_100_percent_white_on_all_zones() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        st.config.master_dimmer = 1.0;
        let now = Instant::now();

        let mut boom_state = AutoAnalysisState::default();
        boom_state.phase = MusicalPhase::Drop;
        boom_state.sub_level = 1.0;
        boom_state.total_level = 1.0;
        boom_state.last_boom_at = Some(now);
        boom_state.last_audio_at = Some(now);

        let zones = render_zones(&st, now, None, Some(&boom_state)).zones;
        assert!(!zones.is_empty());
        for (i, z) in zones.iter().enumerate() {
            assert_eq!(
                *z,
                Rgb::WHITE,
                "zone {} must be pure 100% white (255, 255, 255) during boom flash",
                i
            );
        }
    }

    #[test]
    fn blinder_role_stays_dark_in_groove_and_blasts_100_percent_white_on_boom() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        let now = Instant::now();

        let mut blinder = StageDevice::primary_default();
        blinder.id = "blinder-1".to_string();
        blinder.role = DeviceRole::Blinder;
        blinder.role_profile = Some(RoleProfile::for_role(DeviceRole::Blinder));

        // Normal Groove with kick & snare -> Blinder must stay pure black!
        let mut groove = AutoAnalysisState::default();
        groove.phase = MusicalPhase::Groove;
        groove.sub_level = 0.8;
        groove.total_level = 0.8;
        groove.last_kick_at = Some(now);
        groove.last_snare_at = Some(now);
        groove.last_audio_at = Some(now);

        let out_groove = render_device_zones(&st, &blinder, now, None, Some(&groove)).zones;
        assert!(
            out_groove.iter().all(|&p| p == Rgb::BLACK),
            "Blinder must stay completely dark during normal Groove"
        );

        // Massive BUUM / Drop -> Blinder blasts 100% pure white!
        let mut boom = groove.clone();
        boom.phase = MusicalPhase::Drop;
        boom.last_drop_at = Some(now);
        boom.last_boom_at = Some(now);
        let out_boom = render_device_zones(&st, &blinder, now, None, Some(&boom)).zones;
        assert!(
            out_boom.iter().all(|&p| p == Rgb::WHITE),
            "Blinder must blast 100% white on massive BUUM/Drop"
        );
    }

    #[test]
    fn laser_role_produces_localized_sharp_beams_and_custom_color() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        let now = Instant::now();

        let mut laser = StageDevice::primary_default();
        laser.id = "laser-1".to_string();
        laser.zone_count = 20;
        laser.role = DeviceRole::Laser;
        let mut prof = RoleProfile::for_role(DeviceRole::Laser);
        prof.color_mode = RoleColorMode::Custom;
        prof.custom_color = [0, 255, 0]; // Classic green arena laser
        laser.role_profile = Some(prof);

        let mut groove = AutoAnalysisState::default();
        groove.phase = MusicalPhase::Groove;
        groove.motion_phase = 1.2;
        groove.total_level = 0.7;
        groove.last_audio_at = Some(now);

        let out = render_device_zones(&st, &laser, now, None, Some(&groove)).zones;
        let max_g = out.iter().map(|p| p.g).max().unwrap_or(0);
        let min_g = out.iter().map(|p| p.g).min().unwrap_or(255);
        assert!(max_g > 120, "Laser beam should have a bright green peak");
        assert!(
            min_g < 40,
            "Laser background outside beam should remain dark for sharp contrast"
        );
    }

    #[test]
    fn custom_boom_react_zero_disables_white_boom_on_that_device() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        let now = Instant::now();

        let mut dev = StageDevice::primary_default();
        let mut prof = RoleProfile::for_role(DeviceRole::Blinder);
        prof.boom_react = 0.0;
        prof.drop_react = 0.0;
        dev.role_profile = Some(prof);

        let mut boom = AutoAnalysisState::default();
        boom.phase = MusicalPhase::Drop;
        boom.last_boom_at = Some(now);
        boom.last_audio_at = Some(now);

        let out = render_device_zones(&st, &dev, now, None, Some(&boom)).zones;
        assert!(out.iter().all(|&p| p == Rgb::BLACK));
    }

    #[test]
    fn spatial_sweep_moves_from_left_device_to_right_device() {
        let mut st = ConsoleState::new(vec![]);
        st.scene = BaseScene::Off;
        let t0 = Instant::now();
        st.sweep_right_at = Some(t0);

        let mut left_lamp = StageDevice::primary_default();
        left_lamp.id = "left".to_string();
        left_lamp.zone_count = 1;
        left_lamp.x = 0.1;
        left_lamp.span_x = 0.05;

        let mut right_lamp = StageDevice::primary_default();
        right_lamp.id = "right".to_string();
        right_lamp.zone_count = 1;
        right_lamp.x = 0.9;
        right_lamp.span_x = 0.05;

        let early = t0 + Duration::from_millis(60);
        let l_early = render_device_zones(&st, &left_lamp, early, None, None).zones[0];
        let r_early = render_device_zones(&st, &right_lamp, early, None, None).zones[0];
        assert!(l_early.b > 120 && r_early == Rgb::BLACK);

        let late = t0 + Duration::from_millis(310);
        let l_late = render_device_zones(&st, &left_lamp, late, None, None).zones[0];
        let r_late = render_device_zones(&st, &right_lamp, late, None, None).zones[0];
        assert!(r_late.b > 80 && l_late == Rgb::BLACK);
    }

    #[test]
    fn timeline_target_role_isolates_cue_to_matching_role() {
        let mut st = ConsoleState::new(vec![]);
        st.active_show = Some(Show {
            id: "role-test".to_string(),
            title: "Role Test".to_string(),
            artist: "Test".to_string(),
            match_aliases: vec![],
            duration_ms: 5_000,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![SceneClip {
                id: "s1".to_string(),
                start_ms: 0,
                end_ms: 5_000,
                scene: BaseScene::Off,
                palette_index: 0,
                dimmer: 1.0,
                target_role: None,
            }],
            cues: vec![CueEvent {
                id: "f1".to_string(),
                cue: LiveCue::Flash,
                start_ms: 500,
                end_ms: 1500,
                target_role: Some(DeviceRole::Accent),
            }],
            auto_markers: vec![],
        });

        let mut accent_dev = StageDevice::primary_default();
        accent_dev.role = DeviceRole::Accent;
        accent_dev.role_profile = Some(RoleProfile::for_role(DeviceRole::Accent));
        let mut wash_dev = StageDevice::primary_default();
        wash_dev.role = DeviceRole::Wash;
        wash_dev.role_profile = Some(RoleProfile::for_role(DeviceRole::Wash));

        let now = Instant::now();
        let accent_out = render_device_zones(&st, &accent_dev, now, Some(1000), None).zones;
        let wash_out = render_device_zones(&st, &wash_dev, now, Some(1000), None).zones;

        assert!(accent_out[0].r > 200, "Accent device should receive Accent Flash");
        assert_eq!(wash_out[0], Rgb::BLACK, "Wash device must ignore Accent-only Flash");
    }

    #[test]
    fn auto_mode_hihat_sparkle_never_overflows_with_large_device_hash() {
        let now = Instant::now();
        let dev = StageDevice::primary_default();
        let mut auto = AutoAnalysisState::default();
        auto.last_hat_at = Some(now);
        auto.last_audio_at = Some(now);
        auto.hat_count = u64::MAX - 2;

        for style in [AutoStyle::Ambient, AutoStyle::Club, AutoStyle::Concert] {
            for phase in [MusicalPhase::Chill, MusicalPhase::Groove] {
                let mut st = ConsoleState::new(vec![]);
                st.auto_config.enabled = true;
                st.auto_config.style = style;
                auto.phase = phase;
                let out = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
                assert_eq!(out.len(), dev.zone_count);
            }
        }
    }

    #[test]
    fn ambient_style_never_triggers_peak_strobes() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        st.auto_config.style = AutoStyle::Ambient;
        st.auto_config.strobe_on_drops = true;
        let now = Instant::now();

        let dev = StageDevice::primary_default();
        let mut auto = AutoAnalysisState::default();
        auto.phase = MusicalPhase::Drop;
        auto.sub_level = 0.5;
        auto.total_level = 0.5;
        auto.last_audio_at = Some(now);
        // Set peak strobe in the "OFF" half (dt = 0.05s at 12Hz -> phase = 0.60 >= 0.42 -> BLACK if strobe fired)
        auto.last_peak_strobe_at = Some(now - Duration::from_millis(50));

        let out = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
        assert!(
            out.iter().any(|p| p.r > 0 || p.g > 0 || p.b > 0),
            "Ambient mode must not execute strobe blackout frames"
        );
    }

    #[test]
    fn single_zone_laser_spotlight_has_dark_pauses_between_beam_passes() {
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        let now = Instant::now();

        let mut spot = StageDevice::primary_default();
        spot.id = "spot-1".to_string();
        spot.zone_count = 1;
        spot.x = 0.05; // Left spotlight
        spot.role = DeviceRole::Laser;
        let mut prof = RoleProfile::for_role(DeviceRole::Laser);
        prof.base_level = 0.0;
        prof.color_mode = RoleColorMode::Custom;
        prof.custom_color = [0, 255, 0];
        spot.role_profile = Some(prof);

        let mut min_g = 255u8;
        let mut max_g = 0u8;
        for step in 0..40 {
            let mut auto = AutoAnalysisState::default();
            auto.phase = MusicalPhase::Groove;
            auto.motion_phase = step as f32 * 0.15;
            auto.last_audio_at = Some(now);
            let px = render_device_zones(&st, &spot, now, None, Some(&auto)).zones[0];
            min_g = min_g.min(px.g);
            max_g = max_g.max(px.g);
        }
        assert_eq!(min_g, 0, "1-zone Laser spotlight must go dark when beam sweeps away");
        assert!(max_g > 150, "1-zone Laser spotlight must flash bright when beam passes");
    }

    #[test]
    fn smooth_song_suppresses_strobes_and_softens_crazy_drop_effects_in_concert_mode() {
        let now = Instant::now();
        let dev = StageDevice::primary_default();

        let mut auto = AutoAnalysisState::default();
        auto.phase = MusicalPhase::Drop;
        auto.sub_level = 0.6;
        auto.total_level = 0.65;
        auto.low_mid_level = 0.55;
        auto.smoothness = 0.92;
        auto.last_audio_at = Some(now);
        // Set peak strobe in its OFF half (dt = 50ms at 12 Hz -> BLACK if strobe fires)
        auto.last_peak_strobe_at = Some(now - Duration::from_millis(50));

        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        st.auto_config.style = AutoStyle::Concert;
        st.auto_config.strobe_on_drops = true;
        st.auto_config.adaptive_smooth = true;

        // 1. Strobe must NOT fire during a smooth ballad even in Concert style
        let out_no_strobe = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
        assert!(
            out_no_strobe.iter().any(|p| p.r > 0 || p.g > 0 || p.b > 0),
            "Smooth song in Concert mode must suppress strobe blackout frames"
        );

        // 2. Massive BUUM! flash is softened & tinted (not harsh 255/255/255 pure white) on smooth songs
        auto.last_peak_strobe_at = None;
        auto.last_boom_at = Some(now - Duration::from_millis(20));
        let out_smooth_boom = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
        assert!(
            out_smooth_boom.iter().all(|&p| p != Rgb::WHITE),
            "Smooth song must soften/tint boom flash instead of blasting pure 255 white"
        );

        // 3. Disabling adaptive_smooth restores full 100% white BUUM! blast
        st.auto_config.adaptive_smooth = false;
        let out_raw_boom = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
        assert!(
            out_raw_boom.iter().all(|&p| p == Rgb::WHITE),
            "Disabling adaptive_smooth must restore full 100% white boom blast"
        );
    }

    #[test]
    fn concert_buildup_has_no_blackout_deadzone_across_entire_smoothness_range() {
        let now = Instant::now();
        let dev = StageDevice::primary_default();
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        st.auto_config.style = AutoStyle::Concert;
        st.auto_config.adaptive_smooth = true;

        for step in 0..=50 {
            let mut auto = AutoAnalysisState::default();
            auto.phase = MusicalPhase::Buildup;
            auto.buildup_tension = 0.55;
            auto.total_level = 0.50;
            auto.low_mid_level = 0.40;
            auto.sub_level = 0.25;
            auto.smoothness = step as f32 / 50.0;
            auto.last_audio_at = Some(now);

            let out = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
            assert!(
                out.iter().any(|&p| p != Rgb::BLACK),
                "Concert Buildup produced blackout dead-zone at smoothness={:.2}",
                auto.smoothness
            );
        }
    }

    #[test]
    fn hardstyle_rave_style_alternates_4beat_choreography_and_blinder_downbeats() {
        let now = Instant::now();
        let dev = StageDevice::primary_default(); // 10-zone strip
        let mut st = ConsoleState::new(vec![]);
        st.auto_config.enabled = true;
        st.auto_config.style = AutoStyle::Rave;

        let mut auto = AutoAnalysisState::default();
        auto.phase = MusicalPhase::Drop;
        auto.sub_level = 0.85;
        auto.total_level = 0.85;
        auto.rave_intensity = 0.95;
        auto.last_kick_at = Some(now - Duration::from_millis(15));
        auto.last_audio_at = Some(now);

        // Beat 1 (Left slam) vs Beat 3 (Right slam) should hit opposite sides of the stage!
        auto.kick_count = 1;
        let beat1 = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;
        auto.kick_count = 3;
        let beat3 = render_device_zones(&st, &dev, now, None, Some(&auto)).zones;

        let sum = |slice: &[Rgb]| -> u32 {
            slice.iter().map(|p| p.r as u32 + p.g as u32 + p.b as u32).sum()
        };
        assert!(
            sum(&beat1[0..5]) > sum(&beat1[5..10]),
            "Hardstyle Beat 1 should slam the left half brighter than right"
        );
        assert!(
            sum(&beat3[5..10]) > sum(&beat3[0..5]),
            "Hardstyle Beat 3 should slam the right half brighter than left"
        );

        // Blinder (`only_big_moments`) should fire a strong white bar-downbeat punch on Beat 0 in Overdrive!
        let mut blinder = StageDevice::primary_default();
        blinder.role = DeviceRole::Blinder;
        blinder.role_profile = Some(RoleProfile::for_role(DeviceRole::Blinder));
        auto.kick_count = 4;
        let blinder_out = render_device_zones(&st, &blinder, now, None, Some(&auto)).zones;
        assert!(
            blinder_out[0].r > 150 && blinder_out[0].g > 150 && blinder_out[0].b > 150,
            "Blinder should punch bright white on Hardstyle bar downbeat (got {:?})",
            blinder_out[0]
        );
    }
}
