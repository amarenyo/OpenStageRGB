use crate::devices::{DriverSignature, StageDevice};
use crate::drivers::create_driver;
use crate::state::Rgb;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_DELAY_QUEUE_FRAMES: usize = 64;
const KEEPALIVE_INTERVAL: Duration = Duration::from_millis(500);
const RECONNECT_BACKOFF: Duration = Duration::from_millis(1500);

#[derive(Debug, Clone, Default)]
pub struct WorkerMetrics {
    pub connected: bool,
    pub actual_pps: f32,
    pub bandwidth_kbps: f32,
    pub packets_sent: u64,
    pub skipped_duplicates: u64,
    pub last_packet_bytes: usize,
    pub last_error: Option<String>,
}

struct WorkerRuntimeConfig {
    target_fps: u32,
    min_packet_gap_ms: u32,
    delay_ms: u32,
}

struct WorkerMailbox {
    queue: VecDeque<(Instant, Vec<Rgb>)>,
    cfg: WorkerRuntimeConfig,
}

struct DeviceWorkerHandle {
    signature: DriverSignature,
    running: Arc<AtomicBool>,
    is_online: Arc<AtomicBool>,
    mailbox: Arc<(Mutex<WorkerMailbox>, Condvar)>,
    metrics: Arc<Mutex<WorkerMetrics>>,
    thread: Option<JoinHandle<()>>,
}

impl DeviceWorkerHandle {
    fn spawn(device: &StageDevice) -> Self {
        let signature = device.driver_signature();
        let running = Arc::new(AtomicBool::new(true));
        let is_online = Arc::new(AtomicBool::new(false));
        let mailbox = Arc::new((
            Mutex::new(WorkerMailbox {
                queue: VecDeque::with_capacity(16),
                cfg: WorkerRuntimeConfig {
                    target_fps: device.target_fps,
                    min_packet_gap_ms: device.min_packet_gap_ms,
                    delay_ms: device.delay_ms,
                },
            }),
            Condvar::new(),
        ));
        let metrics = Arc::new(Mutex::new(WorkerMetrics::default()));

        let dev_clone = device.clone();
        let running_bg = Arc::clone(&running);
        let online_bg = Arc::clone(&is_online);
        let mailbox_bg = Arc::clone(&mailbox);
        let metrics_bg = Arc::clone(&metrics);
        let thread_name = format!("out-{}", &device.id[..device.id.len().min(16)]);

        let handle = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                device_worker_loop(dev_clone, running_bg, online_bg, mailbox_bg, metrics_bg);
            })
            .ok();

        Self {
            signature,
            running,
            is_online,
            mailbox,
            metrics,
            thread: handle,
        }
    }

    /// Updates runtime rate/delay parameters and wakes the worker ONLY if something actually changed.
    fn update_runtime_cfg(&self, device: &StageDevice) {
        let mut guard = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        let changed = guard.cfg.target_fps != device.target_fps
            || guard.cfg.min_packet_gap_ms != device.min_packet_gap_ms
            || guard.cfg.delay_ms != device.delay_ms;
        if changed {
            guard.cfg.target_fps = device.target_fps;
            guard.cfg.min_packet_gap_ms = device.min_packet_gap_ms;
            guard.cfg.delay_ms = device.delay_ms;
            self.mailbox.1.notify_one();
        }
    }

    fn push_frame(&self, ts: Instant, zones: Vec<Rgb>) {
        // Never wake or bloat the queue of an offline/reconnecting worker
        if !self.is_online.load(Ordering::Relaxed) {
            return;
        }
        let mut guard = self.mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.queue.len() >= MAX_DELAY_QUEUE_FRAMES {
            guard.queue.pop_front();
        }
        guard.queue.push_back((ts, zones));
        self.mailbox.1.notify_one();
    }

    fn snapshot_metrics(&self) -> WorkerMetrics {
        self.metrics
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Signals stop immediately and hands the JoinHandle off to a detached reaper thread
    /// so the master render loop NEVER stalls on a slow DNS/TCP worker!
    fn stop_nonblocking(mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.is_online.store(false, Ordering::SeqCst);
        self.mailbox.1.notify_all();
        if let Some(h) = self.thread.take() {
            let _ = thread::Builder::new()
                .name("out-reaper".to_string())
                .spawn(move || {
                    let _ = h.join();
                });
        }
    }
}

/// Manages isolated per-device output worker threads so every protocol & Wi-Fi/USB link runs independently.
pub struct OutputManager {
    workers: HashMap<String, DeviceWorkerHandle>,
}

impl OutputManager {
    pub fn new() -> Self {
        Self {
            workers: HashMap::new(),
        }
    }

    /// Reconciles running workers with the desired global `connected` flag and device list.
    /// Completely non-blocking: never joins stuck network threads on the render thread.
    pub fn sync_devices(&mut self, connected: bool, devices: &[StageDevice]) {
        if !connected {
            self.disconnect_all_nonblocking();
            return;
        }

        let desired_ids: HashSet<&str> = devices
            .iter()
            .filter(|d| d.enabled)
            .map(|d| d.id.as_str())
            .collect();

        let to_remove: Vec<String> = self
            .workers
            .keys()
            .filter(|id| !desired_ids.contains(id.as_str()))
            .cloned()
            .collect();
        for id in to_remove {
            if let Some(w) = self.workers.remove(&id) {
                w.stop_nonblocking();
            }
        }

        for dev in devices.iter().filter(|d| d.enabled) {
            let sig = dev.driver_signature();
            let needs_spawn = match self.workers.get(&dev.id) {
                Some(existing) if existing.signature == sig => {
                    existing.update_runtime_cfg(dev);
                    false
                }
                Some(_) => {
                    if let Some(old) = self.workers.remove(&dev.id) {
                        old.stop_nonblocking();
                    }
                    true
                }
                None => true,
            };

            if needs_spawn {
                let worker = DeviceWorkerHandle::spawn(dev);
                self.workers.insert(dev.id.clone(), worker);
            }
        }
    }

    pub fn push_frame(&self, device_id: &str, ts: Instant, zones: Vec<Rgb>) {
        if let Some(worker) = self.workers.get(device_id) {
            worker.push_frame(ts, zones);
        }
    }

    pub fn metrics_for(&self, device_id: &str) -> WorkerMetrics {
        self.workers
            .get(device_id)
            .map(DeviceWorkerHandle::snapshot_metrics)
            .unwrap_or_default()
    }

    /// Signals every worker to disconnect in parallel without blocking the caller.
    pub fn disconnect_all_nonblocking(&mut self) {
        let all: Vec<DeviceWorkerHandle> = self.workers.drain().map(|(_, w)| w).collect();
        for w in all {
            w.stop_nonblocking();
        }
    }

    /// Used on final app shutdown: signals all workers in parallel, then gives fast local workers
    /// a brief bounded window (~300ms) to send `0xB1` disable without ever hanging window close!
    pub fn shutdown_graceful(&mut self) {
        let all: Vec<DeviceWorkerHandle> = self.workers.drain().map(|(_, w)| w).collect();
        let mut handles = Vec::with_capacity(all.len());
        for mut w in all {
            w.running.store(false, Ordering::SeqCst);
            w.is_online.store(false, Ordering::SeqCst);
            w.mailbox.1.notify_all();
            if let Some(h) = w.thread.take() {
                handles.push(h);
            }
        }
        // Detach any remaining joins after a short grace period so slow DNS never hangs exit
        if !handles.is_empty() {
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = thread::spawn(move || {
                for h in handles {
                    let _ = h.join();
                }
                let _ = tx.send(());
            });
            let _ = rx.recv_timeout(Duration::from_millis(300));
        }
    }
}

impl Drop for OutputManager {
    fn drop(&mut self) {
        self.shutdown_graceful();
    }
}

/// Computes the strict minimum interval between two packets for a device, honoring BOTH
/// `target_fps` and `min_packet_gap_ms`.
pub(crate) fn effective_send_interval(target_fps: u32, min_packet_gap_ms: u32) -> Duration {
    let fps = target_fps.clamp(5, 60);
    let gap = min_packet_gap_ms.clamp(4, 150);
    let frame_interval = Duration::from_secs_f64(1.0 / fps as f64);
    let min_gap = Duration::from_millis(gap as u64);
    frame_interval.max(min_gap)
}

/// Pops the most recent due frame for the requested `delay_ms` latency offset.
/// Returns `(Some(zones), None)` when a frame is ready now, or `(None, Some(wait))` when the next
/// queued frame becomes due in `wait`.
pub(crate) fn pop_due_frame(
    queue: &mut VecDeque<(Instant, Vec<Rgb>)>,
    now: Instant,
    delay: Duration,
) -> (Option<Vec<Rgb>>, Option<Duration>) {
    if queue.is_empty() {
        return (None, None);
    }
    if delay.is_zero() {
        let latest = queue.pop_back().map(|(_, z)| z);
        queue.clear();
        return (latest, None);
    }

    let mut chosen: Option<Vec<Rgb>> = None;
    while let Some((ts, _)) = queue.front() {
        let due_at = *ts + delay;
        if now >= due_at {
            chosen = queue.pop_front().map(|(_, z)| z);
        } else {
            let wait = due_at.saturating_duration_since(now);
            return (chosen, Some(wait));
        }
    }
    (chosen, None)
}

fn device_worker_loop(
    device: StageDevice,
    running: Arc<AtomicBool>,
    is_online: Arc<AtomicBool>,
    mailbox: Arc<(Mutex<WorkerMailbox>, Condvar)>,
    metrics_shared: Arc<Mutex<WorkerMetrics>>,
) {
    let mut driver = create_driver(&device);
    let mut is_connected = false;
    let mut last_connect_attempt = Instant::now()
        .checked_sub(RECONNECT_BACKOFF)
        .unwrap_or_else(Instant::now);

    let mut last_sent_zones: Vec<Rgb> = Vec::new();
    let mut last_sent_at = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .unwrap_or_else(Instant::now);

    let mut window_start = Instant::now();
    let mut window_packets: u64 = 0;
    let mut window_bytes: usize = 0;
    let mut total_packets: u64 = 0;
    let mut total_skipped: u64 = 0;
    let mut actual_pps: f32 = 0.0;
    let mut bandwidth_kbps: f32 = 0.0;
    let mut last_packet_bytes: usize = 0;
    let mut last_error: Option<String> = None;

    while running.load(Ordering::SeqCst) {
        let now = Instant::now();

        // 1. Ensure connected (with non-blocking backoff if unreachable; zero out stale metrics when offline)
        if !is_connected {
            if now.duration_since(last_connect_attempt) >= RECONNECT_BACKOFF {
                last_connect_attempt = now;
                match driver.connect() {
                    Ok(()) => {
                        is_connected = true;
                        is_online.store(true, Ordering::Release);
                        last_error = None;
                        last_sent_zones.clear();
                        window_start = Instant::now();
                        window_packets = 0;
                        window_bytes = 0;
                    }
                    Err(err) => {
                        is_connected = false;
                        is_online.store(false, Ordering::Release);
                        last_error = Some(err);
                        actual_pps = 0.0;
                        bandwidth_kbps = 0.0;
                        window_packets = 0;
                        window_bytes = 0;
                        if let Ok(mut mb) = mailbox.0.lock() {
                            mb.queue.clear();
                        }
                    }
                }
                let mut m = metrics_shared.lock().unwrap_or_else(|e| e.into_inner());
                m.connected = is_connected;
                m.actual_pps = actual_pps;
                m.bandwidth_kbps = bandwidth_kbps;
                m.last_error = last_error.clone();
            }

            if !is_connected {
                // Sleep until next reconnect attempt (unaffected by push_frame since is_online == false)
                let rem = RECONNECT_BACKOFF
                    .saturating_sub(last_connect_attempt.elapsed())
                    .min(Duration::from_millis(250));
                let guard = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
                if running.load(Ordering::SeqCst) && !rem.is_zero() {
                    let _ = mailbox.1.wait_timeout(guard, rem);
                }
                continue;
            }
        }

        // 2. Read runtime rate limits BEFORE popping so we NEVER violate target_fps/min_gap
        //    and NEVER send a stale frame popped before the rate-limit sleep!
        let (target_fps, min_gap_ms, delay_ms) = {
            let guard = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.cfg.target_fps.clamp(5, 60),
                guard.cfg.min_packet_gap_ms.clamp(4, 150),
                guard.cfg.delay_ms.clamp(0, 250),
            )
        };
        let effective_interval = effective_send_interval(target_fps, min_gap_ms);
        let since_send = now.duration_since(last_sent_at);

        if since_send < effective_interval {
            // Wait in a proper loop until the send window actually opens (ignores spurious/push_frame wakes)
            let target_wake = last_sent_at + effective_interval;
            let mut guard = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            while running.load(Ordering::SeqCst) {
                let rem = target_wake.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let (g, _) = mailbox
                    .1
                    .wait_timeout(guard, rem)
                    .unwrap_or_else(|e| e.into_inner());
                guard = g;
            }
            continue;
        }

        // 3. Send window is open -> pop the freshest due frame right now!
        let send_now = Instant::now();
        let (due_frame, delay_wait) = {
            let mut guard = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
            pop_due_frame(
                &mut guard.queue,
                send_now,
                Duration::from_millis(delay_ms as u64),
            )
        };

        let since_send = send_now.duration_since(last_sent_at);
        if let Some(zones) = due_frame {
            let is_duplicate = zones == last_sent_zones;
            let keepalive_due = driver.needs_keepalive() && since_send >= KEEPALIVE_INTERVAL;

            if is_duplicate && !keepalive_due {
                total_skipped = total_skipped.wrapping_add(1);
            } else {
                match driver.send_frame(&zones) {
                    Ok(bytes) => {
                        if bytes > 0 {
                            last_sent_at = Instant::now();
                            last_sent_zones = zones;
                            last_packet_bytes = bytes;
                            total_packets = total_packets.wrapping_add(1);
                            window_packets += 1;
                            window_bytes += bytes;
                        }
                        last_error = None;
                    }
                    Err(err) => {
                        driver.disconnect();
                        is_connected = false;
                        is_online.store(false, Ordering::Release);
                        actual_pps = 0.0;
                        bandwidth_kbps = 0.0;
                        window_packets = 0;
                        window_bytes = 0;
                        last_error = Some(err);
                        last_connect_attempt = Instant::now();
                        if let Ok(mut mb) = mailbox.0.lock() {
                            mb.queue.clear();
                        }
                    }
                }
            }
        } else if driver.needs_keepalive()
            && !last_sent_zones.is_empty()
            && since_send >= KEEPALIVE_INTERVAL
        {
            match driver.send_frame(&last_sent_zones) {
                Ok(bytes) => {
                    if bytes > 0 {
                        last_sent_at = Instant::now();
                        last_packet_bytes = bytes;
                        total_packets = total_packets.wrapping_add(1);
                        window_packets += 1;
                        window_bytes += bytes;
                    }
                    last_error = None;
                }
                Err(err) => {
                    driver.disconnect();
                    is_connected = false;
                    is_online.store(false, Ordering::Release);
                    actual_pps = 0.0;
                    bandwidth_kbps = 0.0;
                    window_packets = 0;
                    window_bytes = 0;
                    last_error = Some(err);
                    last_connect_attempt = Instant::now();
                }
            }
        }

        // 4. Rolling 1-second PPS & bandwidth metrics
        let win_elapsed = window_start.elapsed().as_secs_f32();
        if win_elapsed >= 1.0 {
            actual_pps = window_packets as f32 / win_elapsed;
            bandwidth_kbps = (window_bytes as f32 / 1024.0) / win_elapsed;
            window_start = Instant::now();
            window_packets = 0;
            window_bytes = 0;
        }

        {
            let mut m = metrics_shared.lock().unwrap_or_else(|e| e.into_inner());
            m.connected = is_connected;
            m.actual_pps = (actual_pps * 10.0).round() / 10.0;
            m.bandwidth_kbps = (bandwidth_kbps * 10.0).round() / 10.0;
            m.packets_sent = total_packets;
            m.skipped_duplicates = total_skipped;
            m.last_packet_bytes = last_packet_bytes;
            m.last_error = last_error.clone();
        }

        // 5. Sleep cleanly until next frame arrives, delay expires, or keepalive is due
        if !running.load(Ordering::SeqCst) || !is_connected {
            continue;
        }
        let next_wait = if let Some(dw) = delay_wait {
            dw.max(Duration::from_millis(1))
        } else {
            effective_interval.max(Duration::from_millis(16)).min(Duration::from_millis(100))
        };

        let guard = mailbox.0.lock().unwrap_or_else(|e| e.into_inner());
        let has_ready_now = delay_ms == 0 && !guard.queue.is_empty();
        if !has_ready_now && running.load(Ordering::SeqCst) {
            let _ = mailbox.1.wait_timeout(guard, next_wait);
        }
    }

    is_online.store(false, Ordering::SeqCst);
    driver.disconnect();
    let mut m = metrics_shared.lock().unwrap_or_else(|e| e.into_inner());
    m.connected = false;
    m.actual_pps = 0.0;
    m.bandwidth_kbps = 0.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_queue_holds_frame_until_due_and_skips_stale_frames() {
        let mut q = VecDeque::new();
        let t0 = Instant::now();
        q.push_back((t0, vec![Rgb::new(10, 0, 0)]));
        q.push_back((t0 + Duration::from_millis(15), vec![Rgb::new(20, 0, 0)]));
        q.push_back((t0 + Duration::from_millis(40), vec![Rgb::new(30, 0, 0)]));

        let delay = Duration::from_millis(25);

        let (f0, w0) = pop_due_frame(&mut q, t0 + Duration::from_millis(10), delay);
        assert!(f0.is_none());
        assert_eq!(w0, Some(Duration::from_millis(15)));

        let (f1, w1) = pop_due_frame(&mut q, t0 + Duration::from_millis(45), delay);
        assert_eq!(f1, Some(vec![Rgb::new(20, 0, 0)]));
        assert_eq!(w1, Some(Duration::from_millis(20)));
        assert_eq!(q.len(), 1);
    }

    #[test]
    fn zero_delay_returns_latest_frame_and_clears_backlog() {
        let mut q = VecDeque::new();
        let t0 = Instant::now();
        q.push_back((t0, vec![Rgb::new(1, 0, 0)]));
        q.push_back((t0 + Duration::from_millis(5), vec![Rgb::new(2, 0, 0)]));
        let (f, w) = pop_due_frame(&mut q, t0 + Duration::from_millis(6), Duration::ZERO);
        assert_eq!(f, Some(vec![Rgb::new(2, 0, 0)]));
        assert!(w.is_none());
        assert!(q.is_empty());
    }

    #[test]
    fn effective_send_interval_honors_both_target_fps_and_min_gap() {
        // 10 FPS = 100ms overrides 18ms min_gap
        assert_eq!(effective_send_interval(10, 18), Duration::from_millis(100));
        // 45ms min_gap overrides 60 FPS (16.6ms)
        assert_eq!(effective_send_interval(60, 45), Duration::from_millis(45));
    }
}
