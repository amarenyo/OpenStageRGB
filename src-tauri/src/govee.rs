use crate::artwork::{ArtworkManager, ArtworkRequest};
use crate::audio::AudioClock;
use crate::auto_mode::{
    effective_rave_drive, effective_smoothness, smooth_calm_factor, AutoAnalysisState, AutoStyle,
    MusicalPhase,
};
use crate::devices::{downsample_preview, DeviceTelemetry, StageDevice};
use crate::engine::{render_device_zones, render_zones};
use crate::gsmtc::{GsmtcClock, MediaPlaybackStatus};
use crate::output_manager::OutputManager;
use crate::show::{match_show_for_media, Show};
use crate::state::{
    ConsoleState, DiscoveredDevice, GsmtcFallback, LiveCue, PlaybackSource, PlaybackTelemetry, Rgb,
    TelemetrySnapshot, PALETTES,
};
use crate::wallpaper::{WallpaperFrame, WallpaperManager};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use serde_json::Value;
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const GOVEE_DISCOVERY_MULTICAST: Ipv4Addr = Ipv4Addr::new(239, 255, 255, 250);
const GOVEE_SCAN_PORT: u16 = 4001;
const GOVEE_LISTEN_PORT: u16 = 4002;

const STREAM_ENABLE_B64: &str = "uwABsQEK";
const STREAM_DISABLE_B64: &str = "uwABsQAL";

/// Builds a Govee DreamView (0xB0) UDP JSON payload for the given zone colors.
/// `blend`: false = 0x00 (crisp per-zone colors), true = 0x01 (firmware fades between zones).
pub fn build_dreamview_json(zones: &[Rgb], blend: bool) -> String {
    let mode: u8 = if blend { 0x01 } else { 0x00 };
    let zone_count = zones.len().min(255) as u8;
    let body_len = 2usize + (zone_count as usize) * 3;

    let mut packet = Vec::with_capacity(4 + body_len + 1);
    packet.push(0xBB);
    packet.push(((body_len >> 8) & 0xFF) as u8);
    packet.push((body_len & 0xFF) as u8);
    packet.push(0xB0);
    packet.push(mode);
    packet.push(zone_count);

    for rgb in zones.iter().take(zone_count as usize) {
        packet.push(rgb.r);
        packet.push(rgb.g);
        packet.push(rgb.b);
    }

    let xor = packet.iter().fold(0u8, |acc, &b| acc ^ b);
    packet.push(xor);

    let encoded = BASE64.encode(&packet);
    format!(r#"{{"msg":{{"cmd":"razer","data":{{"pt":"{}"}}}}}}"#, encoded)
}

fn send_json(socket: &UdpSocket, addr: SocketAddr, payload: &str) -> std::io::Result<usize> {
    socket.send_to(payload.as_bytes(), addr)
}

pub fn send_power(socket: &UdpSocket, addr: SocketAddr, on: bool) -> std::io::Result<usize> {
    let val = if on { 1 } else { 0 };
    let payload = format!(r#"{{"msg":{{"cmd":"turn","data":{{"value":{}}}}}}}"#, val);
    send_json(socket, addr, &payload)
}

pub fn send_streaming_mode(
    socket: &UdpSocket,
    addr: SocketAddr,
    enable: bool,
) -> std::io::Result<usize> {
    let pt = if enable {
        STREAM_ENABLE_B64
    } else {
        STREAM_DISABLE_B64
    };
    let payload = format!(r#"{{"msg":{{"cmd":"razer","data":{{"pt":"{}"}}}}}}"#, pt);
    send_json(socket, addr, &payload)
}

/// Scans the local LAN for Govee devices (multicast 239.255.255.250:4001 + optional direct IP probe).
pub fn discover_devices(known_ip: Option<&str>, timeout_ms: u64) -> Vec<DiscoveredDevice> {
    let scan_payload = r#"{"msg":{"cmd":"scan","data":{"account_topic":"reserve"}}}"#;
    let mut found: HashMap<String, DiscoveredDevice> = HashMap::new();

    let listen_socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, GOVEE_LISTEN_PORT))
        .or_else(|_| UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)));

    let socket = match listen_socket {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };

    let _ = socket.set_broadcast(true);
    let _ = socket.set_read_timeout(Some(Duration::from_millis(120)));

    let _ = socket.send_to(
        scan_payload.as_bytes(),
        SocketAddrV4::new(GOVEE_DISCOVERY_MULTICAST, GOVEE_SCAN_PORT),
    );

    if let Some(ip_str) = known_ip {
        if let Ok(ip) = ip_str.trim().parse::<Ipv4Addr>() {
            let _ = socket.send_to(scan_payload.as_bytes(), SocketAddrV4::new(ip, GOVEE_SCAN_PORT));
        }
    }

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut buf = [0u8; 2048];

    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((len, src)) => {
                if let Ok(text) = std::str::from_utf8(&buf[..len]) {
                    if let Ok(val) = serde_json::from_str::<Value>(text) {
                        let cmd = val
                            .pointer("/msg/cmd")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        if cmd == "scan" {
                            if let Some(data) = val.pointer("/msg/data") {
                                let ip = data
                                    .get("ip")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string())
                                    .unwrap_or_else(|| src.ip().to_string());
                                let sku = data
                                    .get("sku")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("Unknown")
                                    .to_string();
                                let device_id = data
                                    .get("device")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                let wifi_version = data
                                    .get("wifiVersionSoft")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();

                                found.insert(
                                    ip.clone(),
                                    DiscoveredDevice {
                                        ip,
                                        sku,
                                        device_id,
                                        wifi_version,
                                    },
                                );
                            }
                        }
                    }
                }
            }
            Err(_) => continue,
        }
    }

    let mut list: Vec<DiscoveredDevice> = found.into_values().collect();
    list.sort_by(|a, b| a.ip.cmp(&b.ip));
    list
}

pub struct GoveeRunner {
    pub state: Arc<(Mutex<ConsoleState>, Condvar)>,
    pub telemetry: Arc<Mutex<TelemetrySnapshot>>,
    beat_seq: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl GoveeRunner {
    pub fn start<F, S>(
        initial_shows: Vec<Show>,
        initial_devices: Vec<StageDevice>,
        audio_clock: Arc<Mutex<AudioClock>>,
        gsmtc_clock: Arc<Mutex<GsmtcClock>>,
        auto_state: Arc<Mutex<AutoAnalysisState>>,
        wallpaper: Arc<WallpaperManager>,
        artwork: Arc<ArtworkManager>,
        on_preview: F,
        on_auto_show_loaded: S,
    ) -> Self
    where
        F: Fn(&TelemetrySnapshot) + Send + 'static,
        S: Fn(&Show) + Send + 'static,
    {
        let state = Arc::new((
            Mutex::new(ConsoleState::new_with_devices(initial_shows, initial_devices)),
            Condvar::new(),
        ));
        let telemetry = Arc::new(Mutex::new(TelemetrySnapshot::default()));
        let beat_seq = Arc::new(AtomicU64::new(0));
        let running = Arc::new(AtomicBool::new(true));

        let state_bg = Arc::clone(&state);
        let telemetry_bg = Arc::clone(&telemetry);
        let beat_seq_bg = Arc::clone(&beat_seq);
        let running_bg = Arc::clone(&running);

        let handle = thread::Builder::new()
            .name("openstagergb-render-loop".to_string())
            .spawn(move || {
                render_and_send_loop(
                    state_bg,
                    telemetry_bg,
                    audio_clock,
                    gsmtc_clock,
                    auto_state,
                    wallpaper,
                    artwork,
                    beat_seq_bg,
                    running_bg,
                    on_preview,
                    on_auto_show_loaded,
                );
            })
            .expect("failed to spawn govee render thread");

        Self {
            state,
            telemetry,
            beat_seq,
            running,
            handle: Mutex::new(Some(handle)),
        }
    }

    pub fn notify_immediate(&self) {
        self.state.1.notify_one();
    }

    /// Lock-free beat wakeup safe to call from a real-time WASAPI audio callback.
    pub fn notify_beat(&self) {
        self.beat_seq.fetch_add(1, Ordering::Release);
        self.state.1.notify_one();
    }

    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.state.1.notify_all();
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

fn render_and_send_loop<F, S>(
    shared: Arc<(Mutex<ConsoleState>, Condvar)>,
    telemetry_shared: Arc<Mutex<TelemetrySnapshot>>,
    audio_clock: Arc<Mutex<AudioClock>>,
    gsmtc_clock: Arc<Mutex<GsmtcClock>>,
    auto_state_shared: Arc<Mutex<AutoAnalysisState>>,
    wallpaper: Arc<WallpaperManager>,
    artwork: Arc<ArtworkManager>,
    beat_seq: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    on_preview: F,
    on_auto_show_loaded: S,
) where
    F: Fn(&TelemetrySnapshot) + Send + 'static,
    S: Fn(&Show) + Send + 'static,
{
    let mut output_manager = OutputManager::new();
    let mut last_synced_connected = false;
    let mut last_synced_devices: Vec<StageDevice> = Vec::new();
    let mut last_preview_emit = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);
    let mut last_seen_revision: u64 = u64::MAX;
    let mut last_seen_drop_at: Option<Instant> = None;
    let mut last_palette_shift_at: Option<Instant> = None;
    let mut last_rave_phrase_shift_kick: u64 = 0;
    let mut last_artwork_key = String::new();

    // Reusable 64-zone virtual full-stage fixture used to drive the multi-monitor desktop wallpaper
    let mut wp_stage_dev = StageDevice::primary_default();
    wp_stage_dev.id = "wallpaper-stage".to_string();
    wp_stage_dev.zone_count = 64;
    wp_stage_dev.x = 0.5;
    wp_stage_dev.span_x = 1.0;
    wp_stage_dev.target_fps = 60;
    wp_stage_dev.min_packet_gap_ms = 16;

    while running.load(Ordering::SeqCst) {
        let now = Instant::now();
        let render_start = Instant::now();
        let seen_beat_seq = beat_seq.load(Ordering::Acquire);

        // Read audio & GSMTC clocks (fast, non-blocking snapshots)
        let (local_playing, local_pos_ms, local_dur_ms, loop_en, loop_s, loop_e) = {
            let ac = audio_clock.lock().unwrap_or_else(|e| e.into_inner());
            (
                ac.is_playing,
                ac.current_position_ms(now),
                ac.duration_ms,
                ac.loop_enabled,
                ac.loop_start_ms,
                ac.loop_end_ms,
            )
        };

        let (media_snap, gsmtc_pos_ms, has_media) = {
            let gc = gsmtc_clock.lock().unwrap_or_else(|e| e.into_inner());
            (gc.snapshot.clone(), gc.current_position_ms(now), gc.has_session)
        };

        let auto_snap_decayed = {
            let ac = auto_state_shared.lock().unwrap_or_else(|e| e.into_inner());
            ac.with_silence_decay(now)
        };

        let mut auto_loaded_show_to_emit: Option<Show> = None;

        let (wallpaper_enabled, wallpaper_fps) = wallpaper.enabled_and_fps();

        // Snapshot state & render every stage device under short lock
        let (
            rendered_devices,
            primary_zones,
            wallpaper_frame_opt,
            connected,
            ip_str,
            master_fps,
            revision,
            scene_name,
            palette_idx,
            palette_name,
            blackout_latched,
            active_cues,
            playback_telemetry,
            auto_telemetry,
        ) = {
            let mut guard = shared.0.lock().unwrap_or_else(|e| e.into_inner());
            guard.last_media_snapshot = media_snap.clone();

            // Determine active playback source & timeline position
            let mut timeline_pos_opt: Option<u64> = None;
            let mut is_playing = false;
            let mut display_pos_ms = local_pos_ms;
            let mut display_dur_ms = guard
                .active_show
                .as_ref()
                .map(|s| s.duration_ms)
                .unwrap_or(local_dur_ms);

            let active_has_local_audio = guard
                .active_show
                .as_ref()
                .and_then(|s| s.audio_path.as_ref())
                .is_some_and(|p| !p.is_empty());

            // Cached fuzzy lookup so we never allocate/re-match every frame
            let matched_id = if guard.gsmtc_enabled && has_media {
                let key = (
                    media_snap.title.clone(),
                    media_snap.artist.clone(),
                    guard.shows_revision,
                );
                if guard.match_cache_key != key {
                    guard.last_matched_show_id = match_show_for_media(
                        &guard.shows,
                        &media_snap.title,
                        &media_snap.artist,
                    )
                    .map(|s| s.id.clone());
                    guard.match_cache_key = key;
                }
                guard.last_matched_show_id.clone()
            } else {
                guard.last_matched_show_id = None;
                None
            };

            if local_playing {
                guard.playback_source = PlaybackSource::LocalAudio;
                guard.gsmtc_force_blackout = false;
                timeline_pos_opt = Some(local_pos_ms);
                is_playing = true;
                display_pos_ms = local_pos_ms;
            } else if guard.gsmtc_enabled
                && has_media
                && matched_id.is_some()
                && (media_snap.status == MediaPlaybackStatus::Playing || !active_has_local_audio)
            {
                let mid = matched_id.as_ref().unwrap();

                let should_switch = !guard.recording
                    && !guard.dirty
                    && guard.active_show.as_ref().map(|s| s.id.as_str()) != Some(mid.as_str());
                if should_switch {
                    if let Some(found) = guard.shows.iter().find(|s| &s.id == mid).cloned() {
                        auto_loaded_show_to_emit = Some(found.clone());
                        guard.active_show = Some(found);
                    }
                }

                let active_matches =
                    guard.active_show.as_ref().map(|s| s.id.as_str()) == Some(mid.as_str());

                if active_matches {
                    let yt_offset = guard
                        .active_show
                        .as_ref()
                        .map(|s| s.yt_offset_ms)
                        .unwrap_or(0);
                    let show_dur = guard
                        .active_show
                        .as_ref()
                        .map(|s| s.duration_ms)
                        .unwrap_or(media_snap.duration_ms);

                    let adjusted = (gsmtc_pos_ms as i64 + yt_offset).max(0) as u64;
                    let clamped = if show_dur > 0 {
                        adjusted.min(show_dur)
                    } else {
                        adjusted
                    };

                    guard.playback_source = PlaybackSource::Gsmtc;
                    display_pos_ms = clamped;
                    display_dur_ms = show_dur.max(media_snap.duration_ms);

                    if media_snap.status == MediaPlaybackStatus::Playing {
                        guard.gsmtc_force_blackout = false;
                        timeline_pos_opt = Some(clamped);
                        is_playing = true;
                    } else {
                        guard.gsmtc_force_blackout =
                            guard.gsmtc_fallback == GsmtcFallback::Blackout;
                        timeline_pos_opt = None;
                        is_playing = false;
                    }
                }
            } else if active_has_local_audio
                && guard.playback_source == PlaybackSource::LocalAudio
                && !guard.auto_config.enabled
            {
                guard.gsmtc_force_blackout = false;
                timeline_pos_opt = Some(local_pos_ms);
                display_pos_ms = local_pos_ms;
            } else {
                guard.gsmtc_force_blackout = guard.gsmtc_enabled
                    && has_media
                    && guard.gsmtc_fallback == GsmtcFallback::Blackout
                    && media_snap.status != MediaPlaybackStatus::Playing;
                if guard.playback_source == PlaybackSource::Gsmtc {
                    guard.playback_source = PlaybackSource::Live;
                }
            }

            // Auto Mode drives the stage whenever enabled AND no programmed timeline is actively playing
            let auto_active = guard.auto_config.enabled && timeline_pos_opt.is_none();
            if auto_active {
                guard.playback_source = PlaybackSource::AutoAudio;
                guard.gsmtc_force_blackout = false;

                if auto_snap_decayed.last_drop_at != last_seen_drop_at {
                    let is_new_drop = auto_snap_decayed.last_drop_at.is_some();
                    last_seen_drop_at = auto_snap_decayed.last_drop_at;
                    let calm = if guard.auto_config.style == AutoStyle::Ambient {
                        1.0
                    } else if guard.auto_config.adaptive_smooth {
                        smooth_calm_factor(effective_smoothness(
                            &auto_snap_decayed,
                            &guard.auto_config,
                        ))
                    } else {
                        0.0
                    };
                    let smooth_cooldown_ok = calm < 0.55
                        || last_palette_shift_at
                            .map(|t| now.duration_since(t) >= Duration::from_secs(20))
                            .unwrap_or(true);
                    if is_new_drop && guard.auto_config.auto_color_shift && smooth_cooldown_ok {
                        guard.palette_index = (guard.palette_index + 1) % PALETTES.len();
                        last_palette_shift_at = Some(now);
                        last_rave_phrase_shift_kick = auto_snap_decayed.kick_count;
                    }
                }

                // During sustained Hardstyle Overdrive Drops, whip to a fresh arena palette
                // every 32 kicks (~12-13s at 150 BPM) so long climaxes keep evolving!
                if guard.auto_config.auto_color_shift
                    && auto_snap_decayed.phase == MusicalPhase::Drop
                    && effective_rave_drive(&auto_snap_decayed, &guard.auto_config) >= 0.65
                    && auto_snap_decayed.kick_count >= last_rave_phrase_shift_kick.saturating_add(32)
                {
                    guard.palette_index = (guard.palette_index + 1) % PALETTES.len();
                    last_palette_shift_at = Some(now);
                    last_rave_phrase_shift_kick = auto_snap_decayed.kick_count;
                }
            } else if guard.playback_source == PlaybackSource::AutoAudio {
                guard.playback_source = PlaybackSource::Live;
            }

            let auto_opt = if auto_active {
                Some(&auto_snap_decayed)
            } else {
                None
            };

            // Render every configured device on the 2D stage with its own coordinates, role & FPS limits
            let mut rendered_list: Vec<(StageDevice, Vec<Rgb>)> =
                Vec::with_capacity(guard.devices.len());
            let mut lead_scene = guard.scene;
            let mut lead_palette_idx = guard.palette_index;
            let mut max_fps = 30u32;
            if wallpaper_enabled {
                max_fps = max_fps.max(wallpaper_fps);
            }

            for (idx, dev) in guard.devices.iter().enumerate() {
                if dev.enabled {
                    max_fps = max_fps.max(dev.target_fps);
                }
                let out = render_device_zones(&guard, dev, now, timeline_pos_opt, auto_opt);
                if idx == 0 {
                    lead_scene = out.scene;
                    lead_palette_idx = out.palette_index;
                }
                rendered_list.push((dev.clone(), out.zones));
            }

            let primary_zones = if let Some((_, z)) = rendered_list.first() {
                z.clone()
            } else {
                let fallback = render_zones(&guard, now, timeline_pos_opt, auto_opt);
                lead_scene = fallback.scene;
                lead_palette_idx = fallback.palette_index;
                fallback.zones
            };

            let scene_str = format!("{:?}", lead_scene).to_lowercase();
            let pal = ConsoleState::palette_at(lead_palette_idx);
            let source_str = match guard.playback_source {
                PlaybackSource::Live => "live",
                PlaybackSource::AutoAudio => "auto",
                PlaybackSource::LocalAudio => "local-audio",
                PlaybackSource::Gsmtc => "gsmtc",
            }
            .to_string();
            let fallback_str = match guard.gsmtc_fallback {
                GsmtcFallback::KeepScene => "keep-scene",
                GsmtcFallback::Blackout => "blackout",
            }
            .to_string();

            let pb = PlaybackTelemetry {
                source: source_str,
                is_playing,
                position_ms: display_pos_ms,
                duration_ms: display_dur_ms,
                active_show_id: guard.active_show.as_ref().map(|s| s.id.clone()),
                active_show_title: guard
                    .active_show
                    .as_ref()
                    .map(|s| {
                        if s.artist.is_empty() {
                            s.title.clone()
                        } else {
                            format!("{} — {}", s.artist, s.title)
                        }
                    })
                    .unwrap_or_default(),
                yt_offset_ms: guard
                    .active_show
                    .as_ref()
                    .map(|s| s.yt_offset_ms)
                    .unwrap_or(0),
                recording: guard.recording,
                overdub: guard.overdub,
                loop_enabled: loop_en,
                loop_start_ms: loop_s,
                loop_end_ms: loop_e,
                gsmtc_enabled: guard.gsmtc_enabled,
                gsmtc_fallback: fallback_str,
                media_title: media_snap.title.clone(),
                media_artist: media_snap.artist.clone(),
                media_source: media_snap.source_app.clone(),
                media_status: ConsoleState::media_status_str(&media_snap.status).to_string(),
                media_matched_show_id: guard.last_matched_show_id.clone(),
            };

            let auto_tel = auto_snap_decayed.to_telemetry(&guard.auto_config, auto_active, now);

            // Build 64-zone continuous multi-monitor frame ONLY when Live Wallpaper is enabled
            let wp_frame_opt = if wallpaper_enabled {
                let wp_out =
                    render_device_zones(&guard, &wp_stage_dev, now, timeline_pos_opt, auto_opt);
                let mut stage_zones = [Rgb::BLACK; 64];
                for (i, slot) in stage_zones.iter_mut().enumerate() {
                    if let Some(&c) = wp_out.zones.get(i) {
                        *slot = c;
                    }
                }
                let manual_drop_age = guard
                    .drop_triggered_at
                    .map(|t| now.duration_since(t).as_secs_f32())
                    .filter(|&d| d < 0.95);
                let auto_drop_age = auto_opt
                    .and_then(|a| a.last_drop_at)
                    .map(|t| now.duration_since(t).as_secs_f32())
                    .filter(|&d| d < 0.95);
                let timeline_drop_age = match (timeline_pos_opt, guard.active_show.as_ref()) {
                    (Some(song_ms), Some(show)) => show
                        .cues
                        .iter()
                        .filter(|c| {
                            c.cue == LiveCue::Drop
                                && song_ms >= c.start_ms
                                && song_ms - c.start_ms < 950
                        })
                        .map(|c| (song_ms - c.start_ms) as f32 / 1000.0)
                        .reduce(f32::min),
                    _ => None,
                };
                let drop_age_s = [manual_drop_age, auto_drop_age, timeline_drop_age]
                    .into_iter()
                    .flatten()
                    .reduce(f32::min);

                let manual_flash_env = if guard.flash_held {
                    1.0
                } else {
                    guard
                        .flash_triggered_at
                        .map(|t| {
                            let dt = now.duration_since(t).as_secs_f32();
                            if dt < 0.8 {
                                (-dt * 8.5).exp()
                            } else {
                                0.0
                            }
                        })
                        .unwrap_or(0.0)
                };
                let timeline_flash_env = match (timeline_pos_opt, guard.active_show.as_ref()) {
                    (Some(song_ms), Some(show)) => show
                        .cues
                        .iter()
                        .filter(|c| {
                            c.cue == LiveCue::Flash
                                && song_ms >= c.start_ms
                                && song_ms <= c.end_ms.saturating_add(800)
                        })
                        .map(|c| {
                            if song_ms <= c.end_ms {
                                1.0
                            } else {
                                (-((song_ms - c.end_ms) as f32 / 1000.0) * 8.5).exp()
                            }
                        })
                        .fold(0.0f32, f32::max),
                    _ => 0.0,
                };
                let flash_env = manual_flash_env.max(timeline_flash_env);

                let manual_boom_age = guard
                    .sync_test_boom_at
                    .map(|t| now.duration_since(t).as_secs_f32())
                    .filter(|&d| d < 0.45);
                let auto_boom_age = auto_opt
                    .and_then(|a| a.last_boom_at)
                    .map(|t| now.duration_since(t).as_secs_f32())
                    .filter(|&d| d < 0.45);
                let boom_age_s = match (manual_boom_age, auto_boom_age) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (Some(a), None) => Some(a),
                    (None, Some(b)) => Some(b),
                    (None, None) => None,
                };

                let kick_env = auto_opt
                    .and_then(|a| a.last_kick_at)
                    .map(|t| (-now.duration_since(t).as_secs_f32() * 9.5).exp())
                    .unwrap_or(0.0);
                let snare_env = auto_opt
                    .and_then(|a| a.last_snare_at)
                    .map(|t| (-now.duration_since(t).as_secs_f32() * 11.5).exp())
                    .unwrap_or(0.0);
                let hat_env = auto_opt
                    .and_then(|a| a.last_hat_at)
                    .map(|t| (-now.duration_since(t).as_secs_f32() * 18.0).exp())
                    .unwrap_or(0.0);
                let manual_buildup = guard
                    .held_buildup
                    .map(|t| (now.duration_since(t).as_secs_f32() / 3.5).clamp(0.0, 1.0))
                    .unwrap_or(0.0);
                let timeline_buildup = match (timeline_pos_opt, guard.active_show.as_ref()) {
                    (Some(song_ms), Some(show)) => show
                        .cues
                        .iter()
                        .filter(|c| {
                            c.cue == LiveCue::Buildup
                                && song_ms >= c.start_ms
                                && song_ms <= c.end_ms
                        })
                        .map(|c| ((song_ms - c.start_ms) as f32 / 3500.0).clamp(0.0, 1.0))
                        .fold(0.0f32, f32::max),
                    _ => 0.0,
                };

                // Effective blackout catches manual Blackout, Timeline Blackout, GSMTC Blackout,
                // Scene Off, and Master Dimmer == 0 all in one clean check!
                let effective_blackout = wp_out.zones.iter().all(|&c| c == Rgb::BLACK);

                let wp_smoothness = match auto_opt {
                    Some(_) if guard.auto_config.style == AutoStyle::Ambient => 1.0,
                    Some(a) if guard.auto_config.adaptive_smooth => {
                        effective_smoothness(a, &guard.auto_config)
                    }
                    _ => 0.0,
                };
                let wp_rave = auto_opt
                    .map(|a| effective_rave_drive(a, &guard.auto_config))
                    .unwrap_or(0.0);
                let wp_kick_roll = auto_opt
                    .map(|a| {
                        if wp_rave > 0.1 {
                            a.kick_roll_env.clamp(0.0, 1.0)
                        } else {
                            0.0
                        }
                    })
                    .unwrap_or(0.0);
                let manual_drop_active = manual_drop_age.is_some();
                let manual_boom_active = manual_boom_age.is_some();

                Some(WallpaperFrame {
                    stage_zones,
                    palette: pal,
                    blackout: effective_blackout,
                    flash_env,
                    sub_level: auto_opt.map(|a| a.sub_level).unwrap_or(0.0),
                    low_mid_level: auto_opt.map(|a| a.low_mid_level).unwrap_or(0.0),
                    snare_level: auto_opt.map(|a| a.snare_level).unwrap_or(0.0),
                    hat_level: auto_opt.map(|a| a.hat_level).unwrap_or(0.0),
                    buildup_tension: auto_opt
                        .map(|a| a.buildup_tension)
                        .unwrap_or(0.0)
                        .max(manual_buildup)
                        .max(timeline_buildup),
                    kick_env,
                    snare_env,
                    hat_env,
                    drop_age_s,
                    boom_age_s,
                    phase: auto_opt.map(|a| a.phase).unwrap_or(MusicalPhase::Groove),
                    kick_count: auto_opt.map(|a| a.kick_count).unwrap_or(0),
                    snare_count: auto_opt.map(|a| a.snare_count).unwrap_or(0),
                    smoothness: wp_smoothness,
                    rave_intensity: wp_rave,
                    kick_roll_env: wp_kick_roll,
                    manual_drop: manual_drop_active,
                    manual_boom: manual_boom_active,
                })
            } else {
                None
            };

            (
                rendered_list,
                primary_zones,
                wp_frame_opt,
                guard.connected,
                guard.config.ip.clone(),
                max_fps.clamp(20, 60),
                guard.revision,
                scene_str,
                lead_palette_idx,
                pal.name.to_string(),
                guard.blackout_latched,
                guard.active_cue_names(),
                pb,
                auto_tel,
            )
        };

        if let Some(wp_frame) = wallpaper_frame_opt {
            wallpaper.push_frame(wp_frame);
        }

        // Resolve Album Cover artwork whenever active local audio show or GSMTC media changes
        let art_candidate: Option<(String, String, String, String, Option<String>)> = {
            if let Ok(guard) = shared.0.try_lock() {
                if guard.playback_source == PlaybackSource::LocalAudio {
                    guard.active_show.as_ref().map(|s| {
                        let key = format!(
                            "local|{}|{}|{}",
                            s.title,
                            s.artist,
                            s.audio_path.as_deref().unwrap_or("")
                        );
                        (
                            key,
                            s.title.clone(),
                            s.artist.clone(),
                            String::new(),
                            s.audio_path.clone(),
                        )
                    })
                } else if has_media && !media_snap.title.trim().is_empty() {
                    let show_audio = guard
                        .active_show
                        .as_ref()
                        .filter(|s| {
                            s.title.eq_ignore_ascii_case(&media_snap.title)
                                || guard.last_matched_show_id.as_deref() == Some(s.id.as_str())
                        })
                        .and_then(|s| s.audio_path.clone());
                    let key = format!(
                        "smtc|{}|{}|{}|{}",
                        media_snap.title,
                        media_snap.artist,
                        media_snap.album,
                        show_audio.as_deref().unwrap_or("")
                    );
                    Some((
                        key,
                        media_snap.title.clone(),
                        media_snap.artist.clone(),
                        media_snap.album.clone(),
                        show_audio,
                    ))
                } else if let Some(s) = guard
                    .active_show
                    .as_ref()
                    .filter(|s| s.audio_path.as_deref().is_some_and(|p| !p.is_empty()))
                {
                    let key = format!(
                        "show|{}|{}|{}",
                        s.title,
                        s.artist,
                        s.audio_path.as_deref().unwrap_or("")
                    );
                    Some((
                        key,
                        s.title.clone(),
                        s.artist.clone(),
                        String::new(),
                        s.audio_path.clone(),
                    ))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((key, title, artist, album, audio_path)) = art_candidate {
            if key != last_artwork_key {
                last_artwork_key = key.clone();
                let smtc_thumbnail = gsmtc_clock
                    .lock()
                    .ok()
                    .and_then(|gc| gc.thumbnail_bytes.clone());
                artwork.request_track(ArtworkRequest {
                    track_key: key,
                    title,
                    artist,
                    album,
                    audio_path,
                    smtc_thumbnail,
                    force_refresh: false,
                });
            }
        }

        if let Some(ref loaded_show) = auto_loaded_show_to_emit {
            on_auto_show_loaded(loaded_show);
        }

        let render_us = render_start.elapsed().as_micros() as u64;

        // Reconcile isolated output workers ONLY when connected state or device configs changed!
        let device_configs: Vec<StageDevice> =
            rendered_devices.iter().map(|(d, _)| d.clone()).collect();
        if connected != last_synced_connected || device_configs != last_synced_devices {
            output_manager.sync_devices(connected, &device_configs);
            last_synced_connected = connected;
            last_synced_devices = device_configs;
        }

        if connected {
            for (dev, zones) in &rendered_devices {
                if dev.enabled {
                    output_manager.push_frame(&dev.id, now, zones.clone());
                }
            }
        }

        // Emit preview + per-device telemetry to Tauri UI at ~30 FPS (or immediately on revision change)
        let preview_due = now.duration_since(last_preview_emit) >= Duration::from_millis(33)
            || revision != last_seen_revision;
        if preview_due {
            last_preview_emit = now;

            let mut total_pps = 0.0f32;
            let mut total_kbps = 0.0f32;
            let mut total_packets = 0u64;
            let mut total_skipped = 0u64;
            let mut active_packet_bytes = 0usize;
            let mut device_telemetries = Vec::with_capacity(rendered_devices.len());

            for (dev, zones) in &rendered_devices {
                let m = output_manager.metrics_for(&dev.id);
                total_pps += m.actual_pps;
                total_kbps += m.bandwidth_kbps;
                total_packets = total_packets.saturating_add(m.packets_sent);
                total_skipped = total_skipped.saturating_add(m.skipped_duplicates);
                if connected && dev.enabled && m.connected {
                    active_packet_bytes = active_packet_bytes.saturating_add(m.last_packet_bytes);
                }
                let raw_rgb: Vec<[u8; 3]> = zones.iter().map(|c| [c.r, c.g, c.b]).collect();
                device_telemetries.push(DeviceTelemetry {
                    id: dev.id.clone(),
                    name: dev.name.clone(),
                    enabled: dev.enabled,
                    kind: dev.kind,
                    role: dev.role,
                    connected: connected && dev.enabled && m.connected,
                    host: dev.host.clone(),
                    port: dev.port,
                    zone_count: dev.zone_count,
                    x: dev.x,
                    y: dev.y,
                    span_x: dev.span_x,
                    reversed: dev.reversed,
                    delay_ms: dev.delay_ms,
                    actual_pps: m.actual_pps,
                    bandwidth_kbps: m.bandwidth_kbps,
                    packets_sent: m.packets_sent,
                    skipped_duplicates: m.skipped_duplicates,
                    last_error: if connected && dev.enabled {
                        m.last_error
                    } else {
                        None
                    },
                    preview_zones: downsample_preview(&raw_rgb, 24),
                });
            }

            let primary_raw: Vec<[u8; 3]> = primary_zones.iter().map(|c| [c.r, c.g, c.b]).collect();
            let snapshot = TelemetrySnapshot {
                connected,
                target_ip: ip_str,
                actual_pps: (total_pps * 10.0).round() / 10.0,
                bandwidth_kbps: (total_kbps * 100.0).round() / 100.0,
                skipped_duplicates: total_skipped,
                packets_sent: total_packets,
                last_packet_bytes: active_packet_bytes,
                render_us,
                active_scene: scene_name,
                palette_index: palette_idx,
                palette_name,
                blackout_latched,
                active_cues,
                zones: downsample_preview(&primary_raw, 60),
                devices: device_telemetries,
                playback: playback_telemetry,
                auto: auto_telemetry,
                wallpaper: wallpaper.get_status(),
            };
            if let Ok(mut t) = telemetry_shared.lock() {
                *t = snapshot.clone();
            }
            on_preview(&snapshot);
        }

        last_seen_revision = revision;

        let frame_period = Duration::from_secs_f64(1.0 / master_fps as f64);
        let spent = now.elapsed();
        let sleep_for = frame_period.saturating_sub(spent);
        if !sleep_for.is_zero() {
            let guard = shared.0.lock().unwrap_or_else(|e| e.into_inner());
            if guard.revision == last_seen_revision
                && beat_seq.load(Ordering::Acquire) == seen_beat_seq
                && running.load(Ordering::SeqCst)
            {
                let _ = shared.1.wait_timeout(guard, sleep_for);
            }
        }
    }

    output_manager.shutdown_graceful();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dreamview_packet_checksum_and_length() {
        let zones = vec![Rgb::new(255, 0, 0), Rgb::new(0, 255, 0)];
        let json = build_dreamview_json(&zones, false);
        let parsed: Value = serde_json::from_str(&json).unwrap();
        let pt = parsed.pointer("/msg/data/pt").unwrap().as_str().unwrap();
        let bytes = BASE64.decode(pt).unwrap();

        // Header(4) + mode(1) + count(1) + 2*3(6) + xor(1) = 13 bytes
        assert_eq!(bytes.len(), 13);
        assert_eq!(bytes[0], 0xBB);
        assert_eq!(bytes[1], 0x00);
        assert_eq!(bytes[2], 8); // 2 + 6
        assert_eq!(bytes[3], 0xB0);
        assert_eq!(bytes[4], 0x00); // crisp mode
        assert_eq!(bytes[5], 2); // 2 zones

        let expected_xor = bytes[..12].iter().fold(0u8, |a, &b| a ^ b);
        assert_eq!(bytes[12], expected_xor);
    }
}
