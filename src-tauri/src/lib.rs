mod artwork;
mod audio;
mod auto_mode;
mod devices;
mod drivers;
mod engine;
mod govee;
mod gsmtc;
mod output_manager;
mod setup;
mod show;
mod state;
mod wallpaper;
mod wallpaper_gpu;

use artwork::{ArtworkManager, ArtworkRequest, ArtworkStatus};
use audio::{analyze_audio_file, AudioPlayer};
use auto_mode::{AutoAudioCapture, AutoConfig, AutoConfigStore};
use devices::{DeviceRole, DeviceStore, OpenRgbControllerInfo, RoleProfile, StageDevice};
use drivers::discover_openrgb_controllers;
use govee::{discover_devices, GoveeRunner};
use gsmtc::{GsmtcWatcher, MediaSessionSnapshot};
use setup::{
    inspect_setup_status, install_companion_via_winget, open_allowed_url, SetupStatus, SetupStore,
};
use show::{CueEvent, SceneClip, Show, ShowStore, ShowSummary, WaveformData};
use state::{
    BaseScene, ConsoleState, DeviceConfig, DiscoveredDevice, GsmtcFallback, LiveCue, Palette,
    PlaybackSource, TelemetrySnapshot, PALETTES,
};
use wallpaper::{
    auto_arrange_monitors_layout, enumerate_monitors_with_config, WallpaperConfig,
    WallpaperManager, WallpaperStatus, WallpaperStore,
};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_dialog::DialogExt;

struct AppRuntime {
    runner: Arc<GoveeRunner>,
    audio: Arc<AudioPlayer>,
    gsmtc: Arc<GsmtcWatcher>,
    auto_capture: Arc<AutoAudioCapture>,
    wallpaper: Arc<WallpaperManager>,
    artwork: Arc<ArtworkManager>,
    store: Arc<ShowStore>,
    device_store: Arc<DeviceStore>,
    wallpaper_store: Arc<WallpaperStore>,
    auto_store: Arc<AutoConfigStore>,
    setup_store: Arc<SetupStore>,
}

/// Computes the current song position in ms for live recording (supports LocalAudio or active GSMTC).
fn current_record_position_ms(runtime: &AppRuntime, guard: &ConsoleState) -> Option<u64> {
    let now = Instant::now();
    match guard.playback_source {
        PlaybackSource::LocalAudio => {
            let ac = runtime.audio.clock.lock().unwrap_or_else(|e| e.into_inner());
            Some(ac.current_position_ms(now))
        }
        PlaybackSource::Gsmtc => {
            let gc = runtime.gsmtc.clock.lock().unwrap_or_else(|e| e.into_inner());
            let offset = guard.active_show.as_ref().map(|s| s.yt_offset_ms).unwrap_or(0);
            Some((gc.current_position_ms(now) as i64 + offset).max(0) as u64)
        }
        PlaybackSource::Live | PlaybackSource::AutoAudio => {
            if guard.active_show.is_some() {
                let ac = runtime.audio.clock.lock().unwrap_or_else(|e| e.into_inner());
                Some(ac.current_position_ms(now))
            } else {
                None
            }
        }
    }
}

fn is_sustained_cue(cue: LiveCue) -> bool {
    matches!(
        cue,
        LiveCue::Strobe | LiveCue::Blackout | LiveCue::Buildup | LiveCue::Glitch
    )
}

fn flush_open_recorded_cues(guard: &mut ConsoleState, end_ms: u64) -> bool {
    if guard.rec_open_cues.is_empty() {
        return false;
    }
    let open: Vec<(LiveCue, u64)> = guard.rec_open_cues.drain().collect();
    let mut new_events = Vec::with_capacity(open.len());
    for (cue, start_ms) in open {
        let id = guard.next_id("cue");
        let min_end = if is_sustained_cue(cue) {
            end_ms.max(start_ms + 80)
        } else {
            end_ms.max(start_ms)
        };
        new_events.push(CueEvent {
            id,
            cue,
            start_ms,
            end_ms: min_end,
            target_role: None,
        });
    }
    if let Some(ref mut show) = guard.active_show {
        let dur = show.duration_ms;
        for ev in &mut new_events {
            if dur > 0 {
                ev.start_ms = ev.start_ms.min(dur);
                ev.end_ms = ev.end_ms.min(dur.max(ev.start_ms));
            }
        }
        show.cues.extend(new_events);
        show.sort_tracks();
        guard.dirty = true;
        return true;
    }
    false
}

fn record_scene_change(
    guard: &mut ConsoleState,
    pos_ms: u64,
    scene: BaseScene,
    palette_index: usize,
) -> bool {
    let new_id = guard.next_id("scn");
    let show = match guard.active_show.as_mut() {
        Some(s) => s,
        None => return false,
    };

    let dur = show.duration_ms.max(1_000);
    let clamped_pos = pos_ms.min(dur.saturating_sub(100));

    // Trim only global (`target_role: None`) clips so role-specific Wash/Accent clips stay intact
    let mut next_start = dur;
    for clip in &mut show.scenes {
        if clip.target_role.is_some() {
            continue;
        }
        if clip.start_ms < clamped_pos && clip.end_ms > clamped_pos {
            clip.end_ms = clamped_pos;
        } else if clip.start_ms > clamped_pos && clip.start_ms < next_start {
            next_start = clip.start_ms;
        }
    }
    show.scenes.retain(|c| {
        c.target_role.is_some() || (c.end_ms > c.start_ms + 20 && c.start_ms != clamped_pos)
    });

    let end_ms = next_start
        .min(dur)
        .max((clamped_pos + 100).min(dur));
    show.scenes.push(SceneClip {
        id: new_id,
        start_ms: clamped_pos,
        end_ms,
        scene,
        palette_index,
        dimmer: 1.0,
        target_role: None,
    });
    show.sort_tracks();
    guard.dirty = true;
    true
}

fn emit_show_updated(app: &AppHandle, show: &Show) {
    let _ = app.emit("console://show-updated", show);
}

// ---------------------------------------------------------------------------
// Device & Live Busking Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_config(runtime: State<'_, AppRuntime>) -> DeviceConfig {
    runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .config
        .clone()
}

#[tauri::command]
fn get_palettes() -> Vec<Palette> {
    PALETTES.to_vec()
}

#[tauri::command]
fn get_telemetry(runtime: State<'_, AppRuntime>) -> TelemetrySnapshot {
    runtime
        .runner
        .telemetry
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

#[tauri::command]
fn update_config(runtime: State<'_, AppRuntime>, config: DeviceConfig) -> DeviceConfig {
    let (updated, maybe_devices_to_save) = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.config.ip = config.ip.trim().to_string();
        guard.config.zone_count = config.zone_count.clamp(1, 300);
        guard.config.blend_segments = config.blend_segments;
        guard.config.target_fps = config.target_fps.clamp(5, 60);
        guard.config.min_packet_gap_ms = config.min_packet_gap_ms.clamp(4, 150);
        guard.config.master_dimmer = config.master_dimmer.clamp(0.0, 1.0);
        guard.config.strobe_hz = config.strobe_hz.clamp(2.0, 25.0);
        let primary_changed = guard.sync_primary_from_config();
        guard.bump();
        let to_save = if primary_changed {
            Some((runtime.device_store.next_save_seq(), guard.devices.clone()))
        } else {
            None
        };
        (guard.config.clone(), to_save)
    };
    if let Some((seq, devices_to_save)) = maybe_devices_to_save {
        let dev_store = Arc::clone(&runtime.device_store);
        tauri::async_runtime::spawn_blocking(move || {
            let _ = dev_store.save_versioned(seq, &devices_to_save);
        });
    }
    runtime.runner.notify_immediate();
    updated
}

#[tauri::command]
fn set_connected(runtime: State<'_, AppRuntime>, connected: bool) -> bool {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.connected = connected;
    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
    connected
}

#[tauri::command]
async fn scan_devices(runtime: State<'_, AppRuntime>) -> Result<Vec<DiscoveredDevice>, String> {
    let known_ip = {
        let guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ip = guard.config.ip.clone();
        if ip.is_empty() {
            None
        } else {
            Some(ip)
        }
    };
    tauri::async_runtime::spawn_blocking(move || discover_devices(known_ip.as_deref(), 900))
        .await
        .map_err(|e| format!("Scan-Fehler: {}", e))
}

#[tauri::command]
fn set_scene(app: AppHandle, runtime: State<'_, AppRuntime>, scene: BaseScene) {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.scene = scene;
    let mut updated_show = None;
    if guard.recording {
        if let Some(pos_ms) = current_record_position_ms(&runtime, &guard) {
            let pal = guard.palette_index;
            if record_scene_change(&mut guard, pos_ms, scene, pal) {
                guard.sync_active_show_into_library();
                updated_show = guard.active_show.clone();
            }
        }
    }
    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
}

#[tauri::command]
fn set_palette(app: AppHandle, runtime: State<'_, AppRuntime>, index: usize) -> usize {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.palette_index = index % PALETTES.len();
    let idx = guard.palette_index;
    let mut updated_show = None;
    if guard.recording {
        if let Some(pos_ms) = current_record_position_ms(&runtime, &guard) {
            let sc = guard.scene;
            if record_scene_change(&mut guard, pos_ms, sc, idx) {
                guard.sync_active_show_into_library();
                updated_show = guard.active_show.clone();
            }
        }
    }
    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
    idx
}

#[tauri::command]
fn cycle_palette(app: AppHandle, runtime: State<'_, AppRuntime>) -> usize {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.palette_index = (guard.palette_index + 1) % PALETTES.len();
    let idx = guard.palette_index;
    let mut updated_show = None;
    if guard.recording {
        if let Some(pos_ms) = current_record_position_ms(&runtime, &guard) {
            let sc = guard.scene;
            if record_scene_change(&mut guard, pos_ms, sc, idx) {
                guard.sync_active_show_into_library();
                updated_show = guard.active_show.clone();
            }
        }
    }
    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
    idx
}

#[tauri::command]
fn toggle_blackout_latch(runtime: State<'_, AppRuntime>) -> bool {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.blackout_latched = !guard.blackout_latched;
    guard.bump();
    let latched = guard.blackout_latched;
    drop(guard);
    runtime.runner.notify_immediate();
    latched
}

#[tauri::command]
fn cue_down(app: AppHandle, runtime: State<'_, AppRuntime>, cue: LiveCue) {
    let now = Instant::now();
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut recorded_one_shot = false;
    let mut updated_show = None;

    if guard.recording {
        if let Some(pos_ms) = current_record_position_ms(&runtime, &guard) {
            if !guard.overdub {
                if let Some(ref mut show) = guard.active_show {
                    show.cues
                        .retain(|c| c.cue != cue || c.start_ms.abs_diff(pos_ms) > 180);
                }
            }
            if cue.is_one_shot() {
                let id = guard.next_id("cue");
                if let Some(ref mut show) = guard.active_show {
                    show.cues.push(CueEvent {
                        id,
                        cue,
                        start_ms: pos_ms,
                        end_ms: pos_ms,
                        target_role: None,
                    });
                    show.sort_tracks();
                }
                guard.dirty = true;
                guard.sync_active_show_into_library();
                updated_show = guard.active_show.clone();
                recorded_one_shot = true;
            } else {
                guard.rec_open_cues.entry(cue).or_insert(pos_ms);
            }
        }
    }

    // Only suppress live one-shot timestamp when a programmed Timeline (LocalAudio/Gsmtc) is playing
    let is_timeline_actively_playing = matches!(
        guard.playback_source,
        PlaybackSource::LocalAudio | PlaybackSource::Gsmtc
    ) && recorded_one_shot;

    match cue {
        LiveCue::Flash => {
            guard.flash_triggered_at = Some(now);
            guard.flash_held = true;
        }
        LiveCue::Drop => {
            if !is_timeline_actively_playing {
                guard.drop_triggered_at = Some(now);
            }
        }
        LiveCue::Strobe => {
            if guard.held_strobe.is_none() {
                guard.held_strobe = Some(now);
            }
        }
        LiveCue::Blackout => {
            guard.held_blackout = true;
        }
        LiveCue::LeftHit => {
            guard.left_hit_at = Some(now);
            guard.left_held = true;
        }
        LiveCue::RightHit => {
            guard.right_hit_at = Some(now);
            guard.right_held = true;
        }
        LiveCue::Buildup => {
            if guard.held_buildup.is_none() {
                guard.held_buildup = Some(now);
            }
        }
        LiveCue::SweepRight => {
            if !is_timeline_actively_playing {
                guard.sweep_right_at = Some(now);
            }
        }
        LiveCue::SweepLeft => {
            if !is_timeline_actively_playing {
                guard.sweep_left_at = Some(now);
            }
        }
        LiveCue::Glitch => {
            if guard.held_glitch.is_none() {
                guard.held_glitch = Some(now);
            }
        }
    }

    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
}

#[tauri::command]
fn cue_up(app: AppHandle, runtime: State<'_, AppRuntime>, cue: LiveCue) {
    let now = Instant::now();
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    let mut updated_show = None;
    let mut committed_to_timeline = false;

    if let Some(start_ms) = guard.rec_open_cues.remove(&cue) {
        let end_ms = current_record_position_ms(&runtime, &guard)
            .unwrap_or(start_ms)
            .max(start_ms);
        let id = guard.next_id("cue");
        if let Some(ref mut show) = guard.active_show {
            let min_end = if is_sustained_cue(cue) {
                end_ms.max(start_ms + 80)
            } else {
                end_ms
            };
            let clamped_end = if show.duration_ms > 0 {
                min_end.min(show.duration_ms.max(start_ms))
            } else {
                min_end
            };
            show.cues.push(CueEvent {
                id,
                cue,
                start_ms,
                end_ms: clamped_end,
                target_role: None,
            });
            show.sort_tracks();
        }
        guard.dirty = true;
        guard.sync_active_show_into_library();
        updated_show = guard.active_show.clone();
        committed_to_timeline = matches!(
            guard.playback_source,
            PlaybackSource::LocalAudio | PlaybackSource::Gsmtc
        );
    }

    // Only trigger decay if the cue was actually held (prevents stray mouse-up flashes),
    // and clear live decay if timeline already took over the tail during REC.
    match cue {
        LiveCue::Flash => {
            let was_held = guard.flash_held;
            guard.flash_held = false;
            if committed_to_timeline {
                guard.flash_triggered_at = None;
            } else if was_held {
                guard.flash_triggered_at = Some(now);
            }
        }
        LiveCue::Strobe => {
            guard.held_strobe = None;
        }
        LiveCue::Blackout => {
            guard.held_blackout = false;
        }
        LiveCue::LeftHit => {
            let was_held = guard.left_held;
            guard.left_held = false;
            if committed_to_timeline {
                guard.left_hit_at = None;
            } else if was_held {
                guard.left_hit_at = Some(now);
            }
        }
        LiveCue::RightHit => {
            let was_held = guard.right_held;
            guard.right_held = false;
            if committed_to_timeline {
                guard.right_hit_at = None;
            } else if was_held {
                guard.right_hit_at = Some(now);
            }
        }
        LiveCue::Buildup => {
            guard.held_buildup = None;
        }
        LiveCue::Glitch => {
            guard.held_glitch = None;
        }
        LiveCue::Drop | LiveCue::SweepRight | LiveCue::SweepLeft => {}
    }

    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
}

#[tauri::command]
fn release_all_cues(app: AppHandle, runtime: State<'_, AppRuntime>) {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let pos_ms = current_record_position_ms(&runtime, &guard).unwrap_or(0);
    let flushed = flush_open_recorded_cues(&mut guard, pos_ms);
    let updated_show = if flushed {
        guard.sync_active_show_into_library();
        guard.active_show.clone()
    } else {
        None
    };
    guard.release_all_held();
    drop(guard);
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
}

// ---------------------------------------------------------------------------
// Show Library, Audio Import & Timeline Commands (Async so UI never freezes!)
// ---------------------------------------------------------------------------

#[tauri::command]
fn list_shows(runtime: State<'_, AppRuntime>) -> Vec<ShowSummary> {
    let guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.shows.iter().map(Show::summary).collect()
}

#[tauri::command]
fn get_active_show(runtime: State<'_, AppRuntime>) -> Option<Show> {
    runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_show
        .clone()
}

#[tauri::command]
async fn load_show(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    id: String,
) -> Result<Show, String> {
    let store = Arc::clone(&runtime.store);
    let audio = Arc::clone(&runtime.audio);

    let (show, loaded_local_audio) = tauri::async_runtime::spawn_blocking(move || {
        let show = store.load_show(&id)?;
        let mut has_local = false;
        if let Some(ref audio_path) = show.audio_path {
            if Path::new(audio_path).exists() && audio.load(audio_path.clone(), show.duration_ms).is_ok() {
                has_local = true;
            } else {
                audio.unload();
            }
        } else {
            audio.unload();
        }
        Ok::<(Show, bool), String>((show, has_local))
    })
    .await
    .map_err(|e| format!("Load-Fehler: {}", e))??;

    {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.recording = false;
        guard.dirty = false;
        guard.rec_open_cues.clear();
        guard.active_show = Some(show.clone());
        guard.playback_source = if loaded_local_audio {
            PlaybackSource::LocalAudio
        } else {
            PlaybackSource::Live
        };
        guard.sync_active_show_into_library();
        guard.bump();
    }

    runtime.runner.notify_immediate();
    emit_show_updated(&app, &show);
    Ok(show)
}

#[tauri::command]
async fn pick_audio_file(app: AppHandle) -> Result<Option<String>, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .add_filter(
                "Audio (MP3, FLAC, WAV, OGG, M4A)",
                &["mp3", "flac", "wav", "ogg", "m4a"],
            )
            .blocking_pick_file()
    })
    .await
    .map_err(|e| format!("Dialog-Fehler: {}", e))?;

    Ok(picked
        .and_then(|fp| fp.into_path().ok())
        .map(|p| p.to_string_lossy().to_string()))
}

#[tauri::command]
async fn import_audio_file(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    path: String,
) -> Result<Show, String> {
    let store = Arc::clone(&runtime.store);
    let audio = Arc::clone(&runtime.audio);

    let show = tauri::async_runtime::spawn_blocking(move || {
        let path_ref = Path::new(&path);
        if !path_ref.exists() {
            return Err(format!("Datei existiert nicht: {}", path));
        }

        let analyzed = analyze_audio_file(path_ref)?;
        let id = store.unique_id(&analyzed.artist, &analyzed.title);

        let show = Show {
            id,
            title: analyzed.title,
            artist: analyzed.artist,
            match_aliases: Vec::new(),
            duration_ms: analyzed.duration_ms,
            bpm: None,
            audio_path: Some(path.clone()),
            yt_offset_ms: 0,
            waveform: analyzed.waveform,
            scenes: vec![SceneClip {
                id: "scn-init-1".to_string(),
                start_ms: 0,
                end_ms: analyzed.duration_ms,
                scene: BaseScene::Wave,
                palette_index: 0,
                dimmer: 0.75,
                target_role: None,
            }],
            cues: Vec::new(),
            auto_markers: analyzed.auto_markers,
        };

        store.save_show(&show)?;
        audio.load(path, show.duration_ms)?;
        Ok::<Show, String>(show)
    })
    .await
    .map_err(|e| format!("Import-Fehler: {}", e))??;

    {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.recording = false;
        guard.dirty = false;
        guard.rec_open_cues.clear();
        guard.active_show = Some(show.clone());
        guard.playback_source = PlaybackSource::LocalAudio;
        guard.sync_active_show_into_library();
        guard.bump();
    }

    runtime.runner.notify_immediate();
    emit_show_updated(&app, &show);
    Ok(show)
}

#[tauri::command]
async fn create_show_from_media(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
) -> Result<Show, String> {
    let snap = runtime
        .gsmtc
        .clock
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .snapshot
        .clone();
    if snap.title.trim().is_empty() {
        return Err("Kein laufender Song in Windows (YT Music / Chrome) erkannt.".to_string());
    }

    let store = Arc::clone(&runtime.store);
    let show = tauri::async_runtime::spawn_blocking(move || {
        let duration_ms = if snap.duration_ms > 5_000 {
            snap.duration_ms
        } else {
            240_000
        };
        let id = store.unique_id(&snap.artist, &snap.title);

        let show = Show {
            id,
            title: snap.title,
            artist: snap.artist,
            match_aliases: Vec::new(),
            duration_ms,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![SceneClip {
                id: "scn-init-1".to_string(),
                start_ms: 0,
                end_ms: duration_ms,
                scene: BaseScene::Wave,
                palette_index: 0,
                dimmer: 0.8,
                target_role: None,
            }],
            cues: Vec::new(),
            auto_markers: Vec::new(),
        };

        store.save_show(&show)?;
        Ok::<Show, String>(show)
    })
    .await
    .map_err(|e| format!("Fehler beim Anlegen: {}", e))??;

    runtime.audio.unload();

    {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.recording = false;
        guard.dirty = false;
        guard.rec_open_cues.clear();
        guard.active_show = Some(show.clone());
        guard.playback_source = PlaybackSource::Gsmtc;
        guard.sync_active_show_into_library();
        guard.bump();
    }

    runtime.runner.notify_immediate();
    emit_show_updated(&app, &show);
    Ok(show)
}

#[tauri::command]
async fn save_active_show(runtime: State<'_, AppRuntime>) -> Result<ShowSummary, String> {
    let show = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let pos = current_record_position_ms(&runtime, &guard).unwrap_or(0);
        flush_open_recorded_cues(&mut guard, pos);
        if let Some(ref mut s) = guard.active_show {
            s.sort_tracks();
        }
        guard.dirty = false;
        guard.sync_active_show_into_library();
        guard
            .active_show
            .clone()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?
    };

    let summary = show.summary();
    let store = Arc::clone(&runtime.store);
    tauri::async_runtime::spawn_blocking(move || store.save_show(&show))
        .await
        .map_err(|e| format!("Speicherfehler: {}", e))??;
    Ok(summary)
}

#[tauri::command]
async fn delete_show(runtime: State<'_, AppRuntime>, id: String) -> Result<(), String> {
    let store = Arc::clone(&runtime.store);
    let del_id = id.clone();
    tauri::async_runtime::spawn_blocking(move || store.delete_show(&del_id))
        .await
        .map_err(|e| format!("Löschfehler: {}", e))??;

    let mut unloaded = false;
    {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.shows.retain(|s| s.id != id);
        guard.shows_revision = guard.shows_revision.wrapping_add(1);
        if guard.active_show.as_ref().map(|s| s.id.as_str()) == Some(id.as_str()) {
            guard.active_show = None;
            guard.recording = false;
            guard.dirty = false;
            guard.rec_open_cues.clear();
            guard.playback_source = PlaybackSource::Live;
            unloaded = true;
        }
        guard.bump();
    }
    if unloaded {
        runtime.audio.unload();
    }
    runtime.runner.notify_immediate();
    Ok(())
}

#[tauri::command]
async fn update_show_meta(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    title: String,
    artist: String,
    yt_offset_ms: i64,
    bpm: Option<f32>,
) -> Result<Show, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let show = guard
            .active_show
            .as_mut()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?;
        if !title.trim().is_empty() {
            show.title = title.trim().to_string();
        }
        show.artist = artist.trim().to_string();
        show.yt_offset_ms = yt_offset_ms.clamp(-60_000, 60_000);
        show.bpm = bpm.filter(|&b| (40.0..=260.0).contains(&b));
        let cloned = show.clone();
        guard.dirty = false;
        guard.sync_active_show_into_library();
        guard.bump();
        cloned
    };

    let store = Arc::clone(&runtime.store);
    let to_save = updated.clone();
    tauri::async_runtime::spawn_blocking(move || store.save_show(&to_save))
        .await
        .map_err(|e| format!("Speicherfehler: {}", e))??;

    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(updated)
}

#[tauri::command]
async fn nudge_yt_offset(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    delta_ms: i64,
) -> Result<i64, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let show = guard
            .active_show
            .as_mut()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?;
        show.yt_offset_ms = (show.yt_offset_ms + delta_ms).clamp(-60_000, 60_000);
        let cloned = show.clone();
        guard.sync_active_show_into_library();
        guard.bump();
        cloned
    };

    let offset = updated.yt_offset_ms;
    let store = Arc::clone(&runtime.store);
    let to_save = updated.clone();
    tauri::async_runtime::spawn_blocking(move || store.save_show(&to_save))
        .await
        .map_err(|e| format!("Speicherfehler: {}", e))??;

    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(offset)
}

// ---------------------------------------------------------------------------
// Timeline Clip Editing Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn upsert_scene_clip(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    clip: SceneClip,
) -> Result<Show, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let id = if clip.id.trim().is_empty() {
            guard.next_id("scn")
        } else {
            clip.id.clone()
        };
        let show = guard
            .active_show
            .as_mut()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?;
        let start_ms = clip.start_ms.min(show.duration_ms.saturating_sub(100));
        let end_ms = clip
            .end_ms
            .max(start_ms + 100)
            .min(show.duration_ms.max(start_ms + 100));
        let clean = SceneClip {
            id: id.clone(),
            start_ms,
            end_ms,
            scene: clip.scene,
            palette_index: clip.palette_index % PALETTES.len(),
            dimmer: clip.dimmer.clamp(0.0, 1.0),
            target_role: clip.target_role,
        };
        if let Some(existing) = show.scenes.iter_mut().find(|s| s.id == id) {
            *existing = clean;
        } else {
            show.scenes.push(clean);
        }
        show.sort_tracks();
        let cloned = show.clone();
        guard.dirty = true;
        guard.sync_active_show_into_library();
        guard.bump();
        cloned
    };
    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(updated)
}

#[tauri::command]
fn delete_scene_clip(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    clip_id: String,
) -> Result<Show, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let show = guard
            .active_show
            .as_mut()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?;
        show.scenes.retain(|s| s.id != clip_id);
        let cloned = show.clone();
        guard.dirty = true;
        guard.sync_active_show_into_library();
        guard.bump();
        cloned
    };
    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(updated)
}

#[tauri::command]
fn upsert_cue_event(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    event: CueEvent,
) -> Result<Show, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let id = if event.id.trim().is_empty() {
            guard.next_id("cue")
        } else {
            event.id.clone()
        };
        let show = guard
            .active_show
            .as_mut()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?;
        let start_ms = event.start_ms.min(show.duration_ms);
        let end_ms = if event.cue.is_one_shot() {
            start_ms
        } else {
            let min_end = if is_sustained_cue(event.cue) {
                event.end_ms.max(start_ms + 80)
            } else {
                event.end_ms.max(start_ms)
            };
            min_end.min(show.duration_ms.max(start_ms))
        };
        let clean = CueEvent {
            id: id.clone(),
            cue: event.cue,
            start_ms,
            end_ms,
            target_role: event.target_role,
        };
        if let Some(existing) = show.cues.iter_mut().find(|c| c.id == id) {
            *existing = clean;
        } else {
            show.cues.push(clean);
        }
        show.sort_tracks();
        let cloned = show.clone();
        guard.dirty = true;
        guard.sync_active_show_into_library();
        guard.bump();
        cloned
    };
    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(updated)
}

#[tauri::command]
fn delete_cue_event(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    cue_id: String,
) -> Result<Show, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let show = guard
            .active_show
            .as_mut()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?;
        show.cues.retain(|c| c.id != cue_id);
        let cloned = show.clone();
        guard.dirty = true;
        guard.sync_active_show_into_library();
        guard.bump();
        cloned
    };
    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(updated)
}

/// Converts detected energy/drop markers into concert-style pre-drop blackout + Drop cues (idempotent).
#[tauri::command]
fn apply_auto_drop_markers(app: AppHandle, runtime: State<'_, AppRuntime>) -> Result<Show, String> {
    let updated = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let markers = guard
            .active_show
            .as_ref()
            .ok_or_else(|| "Keine aktive Show geladen".to_string())?
            .auto_markers
            .clone();

        let mut generated = Vec::new();
        for &m_ms in &markers {
            if m_ms >= 300 {
                let bo_id = guard.next_id("auto-bo");
                generated.push(CueEvent {
                    id: bo_id,
                    cue: LiveCue::Blackout,
                    start_ms: m_ms.saturating_sub(220),
                    end_ms: m_ms.saturating_sub(20),
                    target_role: None,
                });
            }
            let drop_id = guard.next_id("auto-drop");
            generated.push(CueEvent {
                id: drop_id,
                cue: LiveCue::Drop,
                start_ms: m_ms,
                end_ms: m_ms,
                target_role: None,
            });
        }

        if let Some(ref mut show) = guard.active_show {
            // Deduplicate: replace previous auto-generated drop cues instead of stacking duplicates
            show.cues
                .retain(|c| !c.id.starts_with("auto-bo-") && !c.id.starts_with("auto-drop-"));
            show.cues.extend(generated);
            show.sort_tracks();
        }
        guard.dirty = true;
        guard.sync_active_show_into_library();
        guard.bump();
        guard.active_show.clone().unwrap()
    };
    runtime.runner.notify_immediate();
    emit_show_updated(&app, &updated);
    Ok(updated)
}

// ---------------------------------------------------------------------------
// Transport, Recording & GSMTC Commands
// ---------------------------------------------------------------------------

#[tauri::command]
async fn transport_play(runtime: State<'_, AppRuntime>) -> Result<(), String> {
    let (audio_path, duration_ms) = {
        let guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let show = guard
            .active_show
            .as_ref()
            .ok_or_else(|| "Keine Show geladen.".to_string())?;
        let path = show.audio_path.clone().ok_or_else(|| {
            "Diese Show hat keine lokale MP3/FLAC — starte den Song in YT Music oder importiere eine Audiodatei."
                .to_string()
        })?;
        (path, show.duration_ms)
    };

    // Ensure AudioPlayer has the active show's audio file loaded (e.g. after GSMTC auto-switch!)
    let needs_reload = {
        let ac = runtime.audio.clock.lock().unwrap_or_else(|e| e.into_inner());
        ac.loaded_path.as_deref() != Some(audio_path.as_str())
    };
    if needs_reload {
        let audio = Arc::clone(&runtime.audio);
        let p = audio_path.clone();
        tauri::async_runtime::spawn_blocking(move || audio.load(p, duration_ms))
            .await
            .map_err(|e| format!("Audio-Load-Fehler: {}", e))??;
    }

    {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.playback_source = PlaybackSource::LocalAudio;
        guard.bump();
    }
    runtime.audio.play();
    runtime.runner.notify_immediate();
    Ok(())
}

#[tauri::command]
fn transport_pause(app: AppHandle, runtime: State<'_, AppRuntime>) {
    let updated_show = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let pos = current_record_position_ms(&runtime, &guard).unwrap_or(0);
        let flushed = flush_open_recorded_cues(&mut guard, pos);
        guard.bump();
        if flushed {
            guard.sync_active_show_into_library();
            guard.active_show.clone()
        } else {
            None
        }
    };
    runtime.audio.pause();
    runtime.runner.notify_immediate();
    if let Some(ref s) = updated_show {
        emit_show_updated(&app, s);
    }
}

#[tauri::command]
async fn transport_stop(app: AppHandle, runtime: State<'_, AppRuntime>) -> Result<(), String> {
    // Flush open recorded cues BEFORE resetting audio clock to 0!
    let show_to_save = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let was_recording = guard.recording;
        let pos = current_record_position_ms(&runtime, &guard).unwrap_or(0);
        let flushed = flush_open_recorded_cues(&mut guard, pos);
        guard.recording = false;
        guard.bump();
        if was_recording || flushed {
            if let Some(ref mut s) = guard.active_show {
                s.sort_tracks();
            }
            guard.dirty = false;
            guard.sync_active_show_into_library();
            guard.active_show.clone()
        } else {
            None
        }
    };

    runtime.audio.stop();
    runtime.runner.notify_immediate();

    if let Some(ref s) = show_to_save {
        let store = Arc::clone(&runtime.store);
        let cloned = s.clone();
        tauri::async_runtime::spawn_blocking(move || store.save_show(&cloned))
            .await
            .map_err(|e| format!("Speicherfehler: {}", e))??;
        emit_show_updated(&app, s);
    }
    Ok(())
}

#[tauri::command]
fn transport_seek(runtime: State<'_, AppRuntime>, position_ms: u64) {
    let has_local = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let local = guard
            .active_show
            .as_ref()
            .and_then(|s| s.audio_path.as_ref())
            .is_some_and(|p| !p.is_empty());
        if local {
            guard.playback_source = PlaybackSource::LocalAudio;
        }
        guard.bump();
        local
    };
    if has_local {
        runtime.audio.seek(position_ms);
    }
    runtime.runner.notify_immediate();
}

#[tauri::command]
fn set_audio_volume(runtime: State<'_, AppRuntime>, volume: f32) {
    runtime.audio.set_volume(volume);
}

#[tauri::command]
fn set_loop_region(runtime: State<'_, AppRuntime>, enabled: bool, start_ms: u64, end_ms: u64) {
    runtime.audio.set_loop(enabled, start_ms, end_ms);
    runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .bump();
    runtime.runner.notify_immediate();
}

#[tauri::command]
async fn set_recording(
    app: AppHandle,
    runtime: State<'_, AppRuntime>,
    recording: bool,
    overdub: bool,
) -> Result<bool, String> {
    let show_to_save = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if recording && guard.active_show.is_none() {
            return Err("Bitte zuerst eine Show laden oder eine MP3/FLAC importieren.".to_string());
        }
        guard.overdub = overdub;
        let stopped_recording = !recording && guard.recording;
        let out = if stopped_recording {
            let pos = current_record_position_ms(&runtime, &guard).unwrap_or(0);
            flush_open_recorded_cues(&mut guard, pos);
            if let Some(ref mut s) = guard.active_show {
                s.sort_tracks();
            }
            guard.dirty = false;
            guard.sync_active_show_into_library();
            guard.active_show.clone()
        } else {
            None
        };
        guard.recording = recording;
        guard.bump();
        out
    };

    runtime.runner.notify_immediate();

    if let Some(ref s) = show_to_save {
        let store = Arc::clone(&runtime.store);
        let cloned = s.clone();
        tauri::async_runtime::spawn_blocking(move || store.save_show(&cloned))
            .await
            .map_err(|e| format!("Speicherfehler: {}", e))??;
        emit_show_updated(&app, s);
    }

    Ok(recording)
}

#[tauri::command]
fn set_gsmtc_settings(runtime: State<'_, AppRuntime>, enabled: bool, fallback: GsmtcFallback) {
    let mut guard = runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard.gsmtc_enabled = enabled;
    guard.gsmtc_fallback = fallback;
    if !enabled {
        guard.gsmtc_force_blackout = false;
        if guard.playback_source == PlaybackSource::Gsmtc {
            guard.playback_source = PlaybackSource::Live;
        }
    }
    guard.bump();
    drop(guard);
    runtime.runner.notify_immediate();
}

#[tauri::command]
fn get_auto_config(runtime: State<'_, AppRuntime>) -> AutoConfig {
    runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .auto_config
        .clone()
}

#[tauri::command]
async fn update_auto_config(
    runtime: State<'_, AppRuntime>,
    config: AutoConfig,
) -> Result<AutoConfig, String> {
    let clean = config.sanitized();
    let seq = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.auto_config = clean.clone();
        guard.bump();
        runtime.auto_store.next_save_seq()
    };
    runtime.auto_capture.update_config(clean.clone());
    runtime.runner.notify_immediate();
    let store = Arc::clone(&runtime.auto_store);
    let to_save = clean.clone();
    tauri::async_runtime::spawn_blocking(move || store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Auto-Config Speicherfehler: {}", e))??;
    Ok(clean)
}

#[tauri::command]
async fn toggle_auto_mode(runtime: State<'_, AppRuntime>) -> Result<AutoConfig, String> {
    let (updated, seq) = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.auto_config.enabled = !guard.auto_config.enabled;
        guard.bump();
        (guard.auto_config.clone(), runtime.auto_store.next_save_seq())
    };
    runtime.auto_capture.update_config(updated.clone());
    runtime.runner.notify_immediate();
    let store = Arc::clone(&runtime.auto_store);
    let to_save = updated.clone();
    tauri::async_runtime::spawn_blocking(move || store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Auto-Config Speicherfehler: {}", e))??;
    Ok(updated)
}

#[tauri::command]
fn get_media_session(runtime: State<'_, AppRuntime>) -> MediaSessionSnapshot {
    runtime
        .gsmtc
        .clock
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .snapshot
        .clone()
}

// ---------------------------------------------------------------------------
// Multi-Device Stage & Discovery Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_role_presets() -> std::collections::HashMap<DeviceRole, RoleProfile> {
    DeviceRole::ALL
        .iter()
        .map(|&r| (r, RoleProfile::for_role(r)))
        .collect()
}

#[tauri::command]
fn list_devices(runtime: State<'_, AppRuntime>) -> Vec<StageDevice> {
    runtime
        .runner
        .state
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .devices
        .clone()
}

#[tauri::command]
async fn upsert_device(
    runtime: State<'_, AppRuntime>,
    mut device: StageDevice,
) -> Result<Vec<StageDevice>, String> {
    let (seq, updated_list) = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if device.id.trim().is_empty() {
            // Guarantee cross-session unique ID so newly added devices can never overwrite saved ones
            loop {
                let candidate = guard.next_id("dev");
                if !guard.devices.iter().any(|d| d.id == candidate) {
                    device.id = candidate;
                    break;
                }
            }
        }
        let clean = device.sanitized();
        if let Some(existing) = guard.devices.iter_mut().find(|d| d.id == clean.id) {
            *existing = clean;
        } else {
            guard.devices.push(clean);
        }
        guard.sync_config_from_primary();
        guard.bump();
        (runtime.device_store.next_save_seq(), guard.devices.clone())
    };

    let dev_store = Arc::clone(&runtime.device_store);
    let to_save = updated_list.clone();
    tauri::async_runtime::spawn_blocking(move || dev_store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Geräte-Speicherfehler: {}", e))??;

    runtime.runner.notify_immediate();
    Ok(updated_list)
}

#[tauri::command]
async fn delete_device(
    runtime: State<'_, AppRuntime>,
    id: String,
) -> Result<Vec<StageDevice>, String> {
    let (seq, updated_list) = {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.devices.len() <= 1 {
            return Err("Mindestens ein Gerät muss auf der Bühne bleiben.".to_string());
        }
        let prev_len = guard.devices.len();
        guard.devices.retain(|d| d.id != id);
        if guard.devices.len() == prev_len {
            return Err("Gerät nicht gefunden.".to_string());
        }
        guard.sync_config_from_primary();
        guard.bump();
        (runtime.device_store.next_save_seq(), guard.devices.clone())
    };

    let dev_store = Arc::clone(&runtime.device_store);
    let to_save = updated_list.clone();
    tauri::async_runtime::spawn_blocking(move || dev_store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Geräte-Speicherfehler: {}", e))??;

    runtime.runner.notify_immediate();
    Ok(updated_list)
}

#[tauri::command]
async fn scan_openrgb(
    host: Option<String>,
    port: Option<u16>,
) -> Result<Vec<OpenRgbControllerInfo>, String> {
    let h = host
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "127.0.0.1".to_string());
    let p = port.filter(|&v| v > 0).unwrap_or(6742);
    tauri::async_runtime::spawn_blocking(move || discover_openrgb_controllers(&h, p))
        .await
        .map_err(|e| format!("OpenRGB Scan-Fehler: {}", e))?
}

#[tauri::command]
fn trigger_stage_sync_test(runtime: State<'_, AppRuntime>, mode: String) {
    let now = Instant::now();
    {
        let mut guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match mode.as_str() {
            "sweep" => {
                guard.sweep_right_at = Some(now);
            }
            "sweep-left" => {
                guard.sweep_left_at = Some(now);
            }
            "drop" => {
                guard.drop_triggered_at = Some(now);
            }
            _ => {
                // Default: 100% pure white boom flash across ALL devices to calibrate delay_ms!
                guard.sync_test_boom_at = Some(now);
            }
        }
        guard.bump();
    }
    runtime.runner.notify_immediate();
}

// ---------------------------------------------------------------------------
// Multi-Monitor Native Windows Live Wallpaper Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_wallpaper_config(runtime: State<'_, AppRuntime>) -> WallpaperConfig {
    runtime.wallpaper.get_config()
}

#[tauri::command]
fn get_wallpaper_status(runtime: State<'_, AppRuntime>) -> WallpaperStatus {
    runtime.wallpaper.get_status()
}

#[tauri::command]
async fn update_wallpaper_config(
    runtime: State<'_, AppRuntime>,
    config: WallpaperConfig,
    persist: Option<bool>,
) -> Result<WallpaperConfig, String> {
    let (updated, seq) = runtime
        .wallpaper
        .update_config_versioned(config, &runtime.wallpaper_store);
    if persist.unwrap_or(true) {
        let wp_store = Arc::clone(&runtime.wallpaper_store);
        let to_save = updated.clone();
        tauri::async_runtime::spawn_blocking(move || wp_store.save_versioned(seq, &to_save))
            .await
            .map_err(|e| format!("Wallpaper-Speicherfehler: {}", e))??;
    }
    runtime.runner.notify_immediate();
    Ok(updated)
}

#[tauri::command]
async fn toggle_wallpaper(runtime: State<'_, AppRuntime>) -> Result<WallpaperConfig, String> {
    let (updated, seq) = runtime
        .wallpaper
        .toggle_enabled_versioned(&runtime.wallpaper_store);
    let wp_store = Arc::clone(&runtime.wallpaper_store);
    let to_save = updated.clone();
    tauri::async_runtime::spawn_blocking(move || wp_store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Wallpaper-Speicherfehler: {}", e))??;
    runtime.runner.notify_immediate();
    Ok(updated)
}

#[tauri::command]
fn get_artwork_status(runtime: State<'_, AppRuntime>) -> ArtworkStatus {
    runtime.artwork.get_status()
}

#[tauri::command]
fn refresh_artwork(runtime: State<'_, AppRuntime>) -> ArtworkStatus {
    let (title, artist, album, audio_path) = {
        let guard = runtime
            .runner
            .state
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !guard.last_media_snapshot.title.trim().is_empty()
            && guard.playback_source != PlaybackSource::LocalAudio
        {
            let show_audio = guard
                .active_show
                .as_ref()
                .and_then(|s| s.audio_path.clone());
            (
                guard.last_media_snapshot.title.clone(),
                guard.last_media_snapshot.artist.clone(),
                guard.last_media_snapshot.album.clone(),
                show_audio,
            )
        } else if let Some(ref s) = guard.active_show {
            (
                s.title.clone(),
                s.artist.clone(),
                String::new(),
                s.audio_path.clone(),
            )
        } else {
            (
                guard.last_media_snapshot.title.clone(),
                guard.last_media_snapshot.artist.clone(),
                guard.last_media_snapshot.album.clone(),
                None,
            )
        }
    };
    if !title.trim().is_empty() {
        let smtc_thumbnail = runtime
            .gsmtc
            .clock
            .lock()
            .ok()
            .and_then(|gc| gc.thumbnail_bytes.clone());
        let track_key = format!("manual|{}|{}|{}", title, artist, album);
        runtime.artwork.request_track(ArtworkRequest {
            track_key,
            title,
            artist,
            album,
            audio_path,
            smtc_thumbnail,
            force_refresh: true,
        });
    }
    runtime.artwork.get_status()
}

#[tauri::command]
async fn auto_arrange_monitors(runtime: State<'_, AppRuntime>) -> Result<WallpaperConfig, String> {
    let mut cfg = runtime.wallpaper.get_config();
    let mons = enumerate_monitors_with_config(&cfg);
    cfg.monitor_layouts = auto_arrange_monitors_layout(&mons, &cfg.monitor_layouts);
    cfg.use_physical_layout = true;
    let (updated, seq) = runtime
        .wallpaper
        .update_config_versioned(cfg, &runtime.wallpaper_store);
    let wp_store = Arc::clone(&runtime.wallpaper_store);
    let to_save = updated.clone();
    tauri::async_runtime::spawn_blocking(move || wp_store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Wallpaper-Speicherfehler: {}", e))??;
    runtime.runner.notify_immediate();
    Ok(updated)
}

#[tauri::command]
async fn reset_monitor_layout(runtime: State<'_, AppRuntime>) -> Result<WallpaperConfig, String> {
    let mut cfg = runtime.wallpaper.get_config();
    cfg.monitor_layouts.clear();
    cfg.use_physical_layout = true;
    let (updated, seq) = runtime
        .wallpaper
        .update_config_versioned(cfg, &runtime.wallpaper_store);
    let wp_store = Arc::clone(&runtime.wallpaper_store);
    let to_save = updated.clone();
    tauri::async_runtime::spawn_blocking(move || wp_store.save_versioned(seq, &to_save))
        .await
        .map_err(|e| format!("Wallpaper-Speicherfehler: {}", e))??;
    runtime.runner.notify_immediate();
    Ok(updated)
}

// ---------------------------------------------------------------------------
// First-Run Setup & Companion Installer (OpenRGB + PawnIO)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_setup_status(runtime: State<'_, AppRuntime>) -> Result<SetupStatus, String> {
    let store = Arc::clone(&runtime.setup_store);
    tauri::async_runtime::spawn_blocking(move || inspect_setup_status(&store))
        .await
        .map_err(|e| format!("Setup-Status Fehler: {}", e))
}

#[tauri::command]
async fn complete_first_run_setup(runtime: State<'_, AppRuntime>) -> Result<(), String> {
    let store = Arc::clone(&runtime.setup_store);
    tauri::async_runtime::spawn_blocking(move || store.mark_completed())
        .await
        .map_err(|e| format!("Setup-Speicherfehler: {}", e))?
}

#[tauri::command]
async fn install_companion_app(app_id: String) -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(move || install_companion_via_winget(&app_id))
        .await
        .map_err(|e| format!("Installations-Fehler: {}", e))?
}

#[tauri::command]
fn open_companion_url(key: String) -> Result<(), String> {
    open_allowed_url(&key)
}

// ---------------------------------------------------------------------------
// App Entry
// ---------------------------------------------------------------------------

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let store = Arc::new(ShowStore::new(ShowStore::default_dir()));
            let initial_shows = store.list_shows();
            let device_store = Arc::new(DeviceStore::new(DeviceStore::default_path()));
            let initial_devices = device_store.load_all();
            let wallpaper_store = Arc::new(WallpaperStore::new(WallpaperStore::default_path()));
            let auto_store = Arc::new(AutoConfigStore::new(AutoConfigStore::default_path()));
            let setup_store = Arc::new(SetupStore::new(SetupStore::default_path()));
            let initial_wp_cfg = wallpaper_store.load();
            let initial_auto_cfg = auto_store.load();

            let app_handle_art = app.handle().clone();
            let art_slot: Arc<OnceLock<Arc<ArtworkManager>>> = Arc::new(OnceLock::new());
            let slot_art = Arc::clone(&art_slot);
            let artwork = Arc::new(ArtworkManager::start(move || {
                if let Some(mgr) = slot_art.get() {
                    let _ = app_handle_art.emit("console://artwork-updated", mgr.get_status());
                }
            }));
            let _ = art_slot.set(Arc::clone(&artwork));

            let wallpaper = Arc::new(WallpaperManager::start(
                initial_wp_cfg,
                Arc::clone(&artwork),
            ));
            let audio = Arc::new(AudioPlayer::start());

            let app_handle_preview = app.handle().clone();
            let app_handle_auto = app.handle().clone();

            let runner_slot: Arc<OnceLock<Arc<GoveeRunner>>> = Arc::new(OnceLock::new());
            let slot_gsmtc = Arc::clone(&runner_slot);
            let gsmtc = Arc::new(GsmtcWatcher::start(move || {
                if let Some(runner) = slot_gsmtc.get() {
                    runner.notify_immediate();
                }
            }));

            let slot_beat = Arc::clone(&runner_slot);
            let auto_capture = Arc::new(AutoAudioCapture::start(move || {
                if let Some(runner) = slot_beat.get() {
                    runner.notify_beat();
                }
            }));
            auto_capture.update_config(initial_auto_cfg.clone());

            let runner = Arc::new(GoveeRunner::start(
                initial_shows,
                initial_devices,
                Arc::clone(&audio.clock),
                Arc::clone(&gsmtc.clock),
                Arc::clone(&auto_capture.state),
                Arc::clone(&wallpaper),
                Arc::clone(&artwork),
                move |snapshot| {
                    let _ = app_handle_preview.emit("console://frame", snapshot);
                },
                move |loaded_show| {
                    let _ = app_handle_auto.emit("console://show-updated", loaded_show);
                },
            ));
            {
                let mut g = runner.state.0.lock().unwrap_or_else(|e| e.into_inner());
                g.auto_config = initial_auto_cfg;
                g.bump();
            }

            let _ = runner_slot.set(Arc::clone(&runner));

            let shutdown_runner = Arc::clone(&runner);
            let shutdown_audio = Arc::clone(&audio);
            let shutdown_gsmtc = Arc::clone(&gsmtc);
            let shutdown_auto = Arc::clone(&auto_capture);
            let shutdown_wp = Arc::clone(&wallpaper);
            let shutdown_art = Arc::clone(&artwork);
            if let Some(window) = app.get_webview_window("main") {
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { .. } = event {
                        shutdown_wp.shutdown();
                        shutdown_art.shutdown();
                        shutdown_auto.shutdown();
                        shutdown_gsmtc.shutdown();
                        shutdown_audio.shutdown();
                        shutdown_runner.shutdown();
                    }
                });
            }

            app.manage(AppRuntime {
                runner,
                audio,
                gsmtc,
                auto_capture,
                wallpaper,
                artwork,
                store,
                device_store,
                wallpaper_store,
                auto_store,
                setup_store,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            get_palettes,
            get_telemetry,
            update_config,
            set_connected,
            scan_devices,
            set_scene,
            set_palette,
            cycle_palette,
            toggle_blackout_latch,
            cue_down,
            cue_up,
            release_all_cues,
            list_shows,
            get_active_show,
            load_show,
            pick_audio_file,
            import_audio_file,
            create_show_from_media,
            save_active_show,
            delete_show,
            update_show_meta,
            nudge_yt_offset,
            upsert_scene_clip,
            delete_scene_clip,
            upsert_cue_event,
            delete_cue_event,
            apply_auto_drop_markers,
            transport_play,
            transport_pause,
            transport_stop,
            transport_seek,
            set_audio_volume,
            set_loop_region,
            set_recording,
            set_gsmtc_settings,
            get_auto_config,
            update_auto_config,
            toggle_auto_mode,
            get_media_session,
            get_role_presets,
            list_devices,
            upsert_device,
            delete_device,
            scan_openrgb,
            trigger_stage_sync_test,
            get_wallpaper_config,
            get_wallpaper_status,
            update_wallpaper_config,
            toggle_wallpaper,
            get_artwork_status,
            refresh_artwork,
            auto_arrange_monitors,
            reset_monitor_layout,
            get_setup_status,
            complete_first_run_setup,
            install_companion_app,
            open_companion_url,
        ])
        .run(tauri::generate_context!())
        .expect("error while running OpenStageRGB");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_scene_change_at_zero_keeps_full_song_duration() {
        let mut st = ConsoleState::new(vec![]);
        st.active_show = Some(Show {
            id: "s".to_string(),
            title: "Midnight Horizon".to_string(),
            artist: "Synth Collective".to_string(),
            match_aliases: vec![],
            duration_ms: 240_000,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![SceneClip {
                id: "scn-init-1".to_string(),
                start_ms: 0,
                end_ms: 240_000,
                scene: BaseScene::Wave,
                palette_index: 0,
                dimmer: 0.75,
                target_role: None,
            }],
            cues: vec![],
            auto_markers: vec![],
        });

        assert!(record_scene_change(&mut st, 0, BaseScene::Chase, 1));
        let scenes = &st.active_show.as_ref().unwrap().scenes;
        assert_eq!(scenes.len(), 1);
        assert_eq!(scenes[0].start_ms, 0);
        assert_eq!(scenes[0].end_ms, 240_000);
        assert_eq!(scenes[0].scene, BaseScene::Chase);
    }

    #[test]
    fn flush_open_cues_enforces_min_duration_for_blackout() {
        let mut st = ConsoleState::new(vec![]);
        st.active_show = Some(Show {
            id: "s".to_string(),
            title: "Test".to_string(),
            artist: "Synth Collective".to_string(),
            match_aliases: vec![],
            duration_ms: 10_000,
            bpm: None,
            audio_path: None,
            yt_offset_ms: 0,
            waveform: WaveformData::default(),
            scenes: vec![],
            cues: vec![],
            auto_markers: vec![],
        });
        st.rec_open_cues.insert(LiveCue::Blackout, 2000);
        assert!(flush_open_recorded_cues(&mut st, 2000));
        let ev = &st.active_show.as_ref().unwrap().cues[0];
        assert!(ev.end_ms >= 2080);
    }
}
