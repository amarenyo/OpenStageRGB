use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum MediaPlaybackStatus {
    #[default]
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSessionSnapshot {
    pub title: String,
    pub artist: String,
    #[serde(default)]
    pub album: String,
    pub source_app: String,
    pub status: MediaPlaybackStatus,
    pub position_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone)]
pub struct GsmtcClock {
    pub snapshot: MediaSessionSnapshot,
    pub anchor_pos_ms: u64,
    pub anchor_instant: Instant,
    pub last_raw_pos_ms: u64,
    pub last_track_key: String,
    pub has_session: bool,
    pub thumbnail_bytes: Option<Arc<Vec<u8>>>,
}

impl GsmtcClock {
    pub fn new() -> Self {
        Self {
            snapshot: MediaSessionSnapshot::default(),
            anchor_pos_ms: 0,
            anchor_instant: Instant::now(),
            last_raw_pos_ms: 0,
            last_track_key: String::new(),
            has_session: false,
            thumbnail_bytes: None,
        }
    }

    pub fn current_position_ms(&self, now: Instant) -> u64 {
        let pos = if self.snapshot.status == MediaPlaybackStatus::Playing {
            self.anchor_pos_ms
                .saturating_add(now.duration_since(self.anchor_instant).as_millis() as u64)
        } else {
            self.anchor_pos_ms
        };
        if self.snapshot.duration_ms > 0 {
            pos.min(self.snapshot.duration_ms)
        } else {
            pos
        }
    }
}

pub struct GsmtcWatcher {
    pub clock: Arc<Mutex<GsmtcClock>>,
    running: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl GsmtcWatcher {
    pub fn start<F>(on_change: F) -> Self
    where
        F: Fn() + Send + 'static,
    {
        let clock = Arc::new(Mutex::new(GsmtcClock::new()));
        let running = Arc::new(AtomicBool::new(true));
        let stop_signal = Arc::new((Mutex::new(false), Condvar::new()));

        let clock_bg = Arc::clone(&clock);
        let running_bg = Arc::clone(&running);
        let stop_bg = Arc::clone(&stop_signal);

        let handle = thread::Builder::new()
            .name("gsmtc-watcher".to_string())
            .spawn(move || {
                watcher_loop(clock_bg, running_bg, stop_bg, on_change);
            })
            .ok();

        Self {
            clock,
            running,
            stop_signal,
            handle: Mutex::new(handle),
        }
    }

    /// Signals the watcher thread to stop immediately without blocking window close
    /// if a third-party media session hangs on WinRT RPC.
    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Ok(mut stopped) = self.stop_signal.0.lock() {
            *stopped = true;
            self.stop_signal.1.notify_all();
        }
        // Detach rather than blocking UI thread if an external COM media provider is unresponsive
        if let Ok(mut guard) = self.handle.lock() {
            let _ = guard.take();
        }
    }
}

fn wait_interruptible(stop_signal: &(Mutex<bool>, Condvar), dur: Duration) {
    let guard = stop_signal.0.lock().unwrap_or_else(|e| e.into_inner());
    if !*guard {
        let _ = stop_signal.1.wait_timeout(guard, dur);
    }
}

#[cfg(windows)]
fn watcher_loop<F>(
    clock: Arc<Mutex<GsmtcClock>>,
    running: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    on_change: F,
) where
    F: Fn() + Send + 'static,
{
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows::Media::Control::{
        GlobalSystemMediaTransportControlsSession,
        GlobalSystemMediaTransportControlsSessionManager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus,
    };

    const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;

    fn now_filetime_100ns() -> i64 {
        let unix_100ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| (d.as_nanos() / 100) as i64)
            .unwrap_or(0);
        unix_100ns.saturating_add(EPOCH_DIFF_100NS)
    }

    fn pick_best_session(
        manager: &GlobalSystemMediaTransportControlsSessionManager,
    ) -> Result<Option<GlobalSystemMediaTransportControlsSession>, ()> {
        let sessions = manager.GetSessions().map_err(|_| ())?;
        let mut best: Option<(i32, GlobalSystemMediaTransportControlsSession)> = None;

        let count = sessions.Size().unwrap_or(0);
        for i in 0..count {
            if let Ok(session) = sessions.GetAt(i) {
                let mut score = 10i32;
                if let Ok(info) = session.GetPlaybackInfo() {
                    if let Ok(status) = info.PlaybackStatus() {
                        if status
                            == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
                        {
                            score += 100;
                        } else if status
                            == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused
                        {
                            score += 30;
                        }
                    }
                }
                if let Ok(app_id) = session.SourceAppUserModelId() {
                    let lower = app_id.to_string().to_lowercase();
                    if lower.contains("chrome")
                        || lower.contains("youtube")
                        || lower.contains("edge")
                        || lower.contains("brave")
                        || lower.contains("spotify")
                        || lower.contains("music")
                    {
                        score += 25;
                    }
                }
                if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                    best = Some((score, session));
                }
            }
        }

        Ok(best
            .map(|(_, s)| s)
            .or_else(|| manager.GetCurrentSession().ok()))
    }

    let mut manager_opt: Option<GlobalSystemMediaTransportControlsSessionManager> = None;

    while running.load(Ordering::SeqCst) {
        if manager_opt.is_none() {
            if let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() {
                if let Ok(mgr) = op.get() {
                    manager_opt = Some(mgr);
                }
            }
        }

        let mut changed = false;
        let mut manager_disconnected = false;

        if let Some(ref manager) = manager_opt {
            match pick_best_session(manager) {
                Err(_) => {
                    // Shell/COM disconnected (e.g. Explorer restart) — re-acquire on next tick
                    manager_disconnected = true;
                }
                Ok(Some(session)) => {
                    let source_app = session
                        .SourceAppUserModelId()
                        .map(|s| friendly_app_name(&s.to_string()))
                        .unwrap_or_else(|_| "Windows Media".to_string());

                    let status = session
                        .GetPlaybackInfo()
                        .and_then(|p| p.PlaybackStatus())
                        .map(|st| {
                            if st
                                == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
                            {
                                MediaPlaybackStatus::Playing
                            } else if st
                                == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Paused
                            {
                                MediaPlaybackStatus::Paused
                            } else {
                                MediaPlaybackStatus::Stopped
                            }
                        })
                        .unwrap_or(MediaPlaybackStatus::Stopped);

                    let media_props = session
                        .TryGetMediaPropertiesAsync()
                        .ok()
                        .and_then(|op| op.get().ok());

                    let (title, artist, album) = media_props
                        .as_ref()
                        .map(|props| {
                            let t = props.Title().map(|s| s.to_string()).unwrap_or_default();
                            let a = props.Artist().map(|s| s.to_string()).unwrap_or_default();
                            let al = props.AlbumTitle().map(|s| s.to_string()).unwrap_or_default();
                            (
                                t.trim().to_string(),
                                a.trim().to_string(),
                                al.trim().to_string(),
                            )
                        })
                        .unwrap_or_default();

                    let (raw_pos_ms, duration_ms, last_updated_100ns) = session
                        .GetTimelineProperties()
                        .map(|tl| {
                            let pos = tl
                                .Position()
                                .map(|ts| ts.Duration.max(0) as u64 / 10_000)
                                .unwrap_or(0);
                            let end = tl
                                .EndTime()
                                .map(|ts| ts.Duration.max(0) as u64 / 10_000)
                                .unwrap_or(0);
                            let lu = tl
                                .LastUpdatedTime()
                                .map(|dt| dt.UniversalTime)
                                .unwrap_or(0);
                            (pos, end, lu)
                        })
                        .unwrap_or((0, 0, 0));

                    let now = Instant::now();
                    let track_key = format!("{}|{}", artist.to_lowercase(), title.to_lowercase());
                    let is_new_track = {
                        let c = clock.lock().unwrap_or_else(|e| e.into_inner());
                        c.last_track_key != track_key
                    };

                    let fetched_thumb: Option<Option<Arc<Vec<u8>>>> = if is_new_track {
                        if title.is_empty() {
                            Some(None)
                        } else {
                            Some(
                                media_props
                                    .as_ref()
                                    .and_then(read_smtc_thumbnail_bytes)
                                    .map(Arc::new),
                            )
                        }
                    } else {
                        None
                    };

                    let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    let track_changed = c.last_track_key != track_key;
                    let status_changed = c.snapshot.status != status;
                    let raw_pos_changed = raw_pos_ms != c.last_raw_pos_ms;

                    // Update metadata/status/duration first so current_position_ms uses fresh bounds
                    c.snapshot.title = title.clone();
                    c.snapshot.artist = artist.clone();
                    c.snapshot.album = album;
                    c.snapshot.source_app = source_app;
                    c.snapshot.status = status.clone();
                    c.snapshot.duration_ms = duration_ms;
                    if let Some(new_thumb) = fetched_thumb {
                        c.thumbnail_bytes = new_thumb;
                    }

                    let mut computed_pos = raw_pos_ms;
                    let mut used_filetime_age = false;
                    if status == MediaPlaybackStatus::Playing && last_updated_100ns > 0 {
                        let age_100ns = now_filetime_100ns().saturating_sub(last_updated_100ns);
                        let age_ms = age_100ns / 10_000;
                        if (0..600_000).contains(&age_ms) {
                            computed_pos = raw_pos_ms.saturating_add(age_ms as u64);
                            used_filetime_age = true;
                        }
                    }
                    if duration_ms > 0 {
                        computed_pos = computed_pos.min(duration_ms);
                    }

                    if track_changed || status_changed || raw_pos_changed || !c.has_session {
                        c.anchor_pos_ms = computed_pos;
                        c.anchor_instant = now;
                        c.last_raw_pos_ms = raw_pos_ms;
                        c.last_track_key = track_key;
                        changed = true;
                    } else if used_filetime_age && status == MediaPlaybackStatus::Playing {
                        let est = c.current_position_ms(now);
                        if est.abs_diff(computed_pos) > 120 {
                            c.anchor_pos_ms = computed_pos;
                            c.anchor_instant = now;
                            changed = true;
                        }
                    }

                    c.has_session = !title.is_empty();
                    c.snapshot.position_ms = c.current_position_ms(now);
                }
                Ok(None) => {
                    let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    if c.has_session {
                        *c = GsmtcClock::new();
                        changed = true;
                    }
                }
            }
        }

        if manager_disconnected {
            manager_opt = None;
        }

        if changed {
            on_change();
        }

        wait_interruptible(&stop_signal, Duration::from_millis(220));
    }
}

#[cfg(windows)]
fn read_smtc_thumbnail_bytes(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    use windows::Storage::Streams::DataReader;
    const MAX_THUMB_BYTES: usize = 4 * 1024 * 1024;

    let thumb_ref = props.Thumbnail().ok()?;
    let stream = thumb_ref.OpenReadAsync().ok()?.get().ok()?;
    let raw_size = stream.Size().ok()? as usize;
    if raw_size == 0 || raw_size > MAX_THUMB_BYTES {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    let loaded = reader.LoadAsync(raw_size as u32).ok()?.get().ok()? as usize;
    if loaded == 0 || loaded > MAX_THUMB_BYTES {
        return None;
    }
    let mut buf = vec![0u8; loaded];
    reader.ReadBytes(&mut buf).ok()?;
    Some(buf)
}

#[cfg(not(windows))]
fn watcher_loop<F>(
    _clock: Arc<Mutex<GsmtcClock>>,
    running: Arc<AtomicBool>,
    stop_signal: Arc<(Mutex<bool>, Condvar)>,
    _on_change: F,
) where
    F: Fn() + Send + 'static,
{
    while running.load(Ordering::SeqCst) {
        wait_interruptible(&stop_signal, Duration::from_millis(500));
    }
}

fn friendly_app_name(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("youtube") || lower.contains("ytmusic") {
        "YouTube Music".to_string()
    } else if lower.contains("chrome") {
        "Chrome / YT Music".to_string()
    } else if lower.contains("msedge") || lower.contains("edge") {
        "Edge".to_string()
    } else if lower.contains("spotify") {
        "Spotify".to_string()
    } else if lower.contains("firefox") {
        "Firefox".to_string()
    } else if lower.contains("brave") {
        "Brave".to_string()
    } else if raw.is_empty() {
        "Windows Media".to_string()
    } else {
        raw.rsplit(['\\', '/', '!'])
            .next()
            .unwrap_or(raw)
            .trim_end_matches(".exe")
            .to_string()
    }
}
