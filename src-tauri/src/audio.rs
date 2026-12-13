use crate::show::{infer_artist_title_from_path, WaveformData};
use rodio::source::SeekError;
use rodio::{OutputStream, Sink, Source};
use std::fs::File;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardTagKey};
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

const WAVEFORM_BUCKETS: usize = 800;

#[derive(Debug, Clone)]
pub struct AnalyzedAudio {
    pub title: String,
    pub artist: String,
    pub duration_ms: u64,
    pub waveform: WaveformData,
    pub auto_markers: Vec<u64>,
}

/// Decodes MP3/FLAC/WAV/OGG/M4A via symphonia and computes a 3-band waveform + drop/energy markers.
pub fn analyze_audio_file(path: &Path) -> Result<AnalyzedAudio, String> {
    let file = File::open(path).map_err(|e| format!("Datei konnte nicht geöffnet werden: {}", e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Audioformat wird nicht unterstützt: {}", e))?;

    let mut tag_title = String::new();
    let mut tag_artist = String::new();

    if let Some(meta) = probed.metadata.get() {
        if let Some(rev) = meta.current() {
            extract_tags(rev.tags(), &mut tag_title, &mut tag_artist);
        }
    }
    if let Some(rev) = probed.format.metadata().current() {
        extract_tags(rev.tags(), &mut tag_title, &mut tag_artist);
    }

    let (fallback_artist, fallback_title) = infer_artist_title_from_path(path);
    if tag_title.is_empty() {
        tag_title = fallback_title;
    }
    if tag_artist.is_empty() {
        tag_artist = fallback_artist;
    }

    let track = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| "Keine gültige Audiospur in der Datei gefunden".to_string())?;

    let track_id = track.id;
    let header_sample_rate = track.codec_params.sample_rate;
    let header_channels = track.codec_params.channels.map(|c| c.count()).unwrap_or(2).max(1);

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Audio-Decoder konnte nicht erstellt werden: {}", e))?;

    // Crossover params & chunk size are initialized from the first decoded packet's real sample rate
    let mut actual_sample_rate: f64 = header_sample_rate.unwrap_or(44_100) as f64;
    let mut filter_initialized = false;
    let mut alpha_low = 0.0f32;
    let mut alpha_high = 0.0f32;
    let mut chunk_frames = 1024usize;

    let mut lp_low = 0.0f32;
    let mut lp_high = 0.0f32;

    let mut raw_low: Vec<f32> = Vec::with_capacity(8192);
    let mut raw_mid: Vec<f32> = Vec::with_capacity(8192);
    let mut raw_high: Vec<f32> = Vec::with_capacity(8192);
    let mut raw_tot: Vec<f32> = Vec::with_capacity(8192);

    let mut cur_low = 0.0f32;
    let mut cur_mid = 0.0f32;
    let mut cur_high = 0.0f32;
    let mut cur_tot = 0.0f32;
    let mut cur_count = 0usize;
    let mut total_frames = 0u64;

    // Reusable sample buffer (avoids thousands of heap allocations per song)
    let mut sample_buf: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match probed.format.next_packet() {
            Ok(p) => p,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(_) => break,
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(_) => break,
        };

        let spec = *decoded.spec();
        let ch = spec.channels.count().max(1);
        let frames = decoded.frames();
        if frames == 0 {
            continue;
        }

        if !filter_initialized {
            actual_sample_rate = spec.rate.max(8_000) as f64;
            let dt = 1.0 / actual_sample_rate as f32;
            let rc_low = 1.0 / (2.0 * std::f32::consts::PI * 220.0);
            alpha_low = dt / (rc_low + dt);
            let rc_high = 1.0 / (2.0 * std::f32::consts::PI * 2800.0);
            alpha_high = dt / (rc_high + dt);
            chunk_frames = ((actual_sample_rate * 0.025).round() as usize).max(64);
            filter_initialized = true;
        }

        let need_new_buf = match sample_buf.as_ref() {
            Some(buf) => buf.capacity() < decoded.capacity() * ch,
            None => true,
        };
        if need_new_buf {
            sample_buf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
        }

        let buf = sample_buf.as_mut().unwrap();
        buf.copy_interleaved_ref(decoded);
        let samples = buf.samples();

        for frame in samples.chunks_exact(ch) {
            let mut mono = 0.0f32;
            for &s in frame {
                mono += s;
            }
            mono /= ch as f32;

            lp_low += alpha_low * (mono - lp_low);
            lp_high += alpha_high * (mono - lp_high);
            let low = lp_low;
            let high = mono - lp_high;
            let mid = lp_high - lp_low;

            cur_low = cur_low.max(low.abs());
            cur_mid = cur_mid.max(mid.abs());
            cur_high = cur_high.max(high.abs());
            cur_tot = cur_tot.max(mono.abs());
            cur_count += 1;
            total_frames += 1;

            if cur_count >= chunk_frames {
                raw_low.push(cur_low);
                raw_mid.push(cur_mid);
                raw_high.push(cur_high);
                raw_tot.push(cur_tot);
                cur_low = 0.0;
                cur_mid = 0.0;
                cur_high = 0.0;
                cur_tot = 0.0;
                cur_count = 0;
            }
        }
    }

    if cur_count > 0 {
        raw_low.push(cur_low);
        raw_mid.push(cur_mid);
        raw_high.push(cur_high);
        raw_tot.push(cur_tot);
    }

    let duration_ms = ((total_frames as f64 / actual_sample_rate) * 1000.0).round() as u64;
    if duration_ms == 0 || raw_tot.is_empty() {
        return Err(format!(
            "Audiodatei enthält keine auswertbaren Samples ({} ch, {} Hz)",
            header_channels, actual_sample_rate
        ));
    }

    let waveform = downsample_waveform(&raw_low, &raw_mid, &raw_high, &raw_tot, WAVEFORM_BUCKETS);
    let auto_markers = detect_drop_markers(&raw_low, &raw_tot, duration_ms);

    Ok(AnalyzedAudio {
        title: tag_title,
        artist: tag_artist,
        duration_ms,
        waveform,
        auto_markers,
    })
}

fn extract_tags(
    tags: &[symphonia::core::meta::Tag],
    title_out: &mut String,
    artist_out: &mut String,
) {
    for tag in tags {
        match tag.std_key {
            Some(StandardTagKey::TrackTitle) if title_out.is_empty() => {
                *title_out = tag.value.to_string().trim().to_string();
            }
            Some(StandardTagKey::Artist) | Some(StandardTagKey::AlbumArtist)
                if artist_out.is_empty() =>
            {
                *artist_out = tag.value.to_string().trim().to_string();
            }
            _ => {}
        }
    }
}

fn downsample_waveform(
    low: &[f32],
    mid: &[f32],
    high: &[f32],
    tot: &[f32],
    buckets: usize,
) -> WaveformData {
    let n = tot.len();
    let count = buckets.min(n).max(1);
    let mut p_low = vec![0.0f32; count];
    let mut p_mid = vec![0.0f32; count];
    let mut p_high = vec![0.0f32; count];
    let mut p_tot = vec![0.0f32; count];

    for b in 0..count {
        let start = b * n / count;
        let end = ((b + 1) * n / count).max(start + 1).min(n);
        for i in start..end {
            p_low[b] = p_low[b].max(low[i]);
            p_mid[b] = p_mid[b].max(mid[i]);
            p_high[b] = p_high[b].max(high[i]);
            p_tot[b] = p_tot[b].max(tot[i]);
        }
    }

    let normalize = |arr: &[f32]| -> Vec<u8> {
        let max_v = arr.iter().copied().fold(0.001f32, f32::max);
        arr.iter()
            .map(|&v| ((v / max_v).clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect()
    };

    WaveformData {
        buckets: count,
        peaks_low: normalize(&p_low),
        peaks_mid: normalize(&p_mid),
        peaks_high: normalize(&p_high),
        peaks_total: normalize(&p_tot),
    }
}

fn detect_drop_markers(low: &[f32], tot: &[f32], duration_ms: u64) -> Vec<u64> {
    let n = tot.len();
    if n < 120 {
        return Vec::new();
    }

    let ms_per_chunk = duration_ms as f64 / n as f64;
    let prev_win = 100usize;
    let next_win = 24usize;
    let min_gap_chunks = 280usize;

    let mut candidates: Vec<(f32, usize)> = Vec::new();

    for i in prev_win..(n.saturating_sub(next_win)) {
        let prev_avg: f32 = (tot[i - prev_win..i].iter().sum::<f32>()
            + low[i - prev_win..i].iter().sum::<f32>())
            / (2.0 * prev_win as f32);
        let next_avg: f32 = (tot[i..i + next_win].iter().sum::<f32>()
            + low[i..i + next_win].iter().sum::<f32>() * 1.4)
            / (2.4 * next_win as f32);

        let jump = next_avg - prev_avg;
        if jump > 0.14 && next_avg > 0.32 {
            candidates.push((jump, i));
        }
    }

    candidates.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut picked: Vec<usize> = Vec::new();
    for (_, idx) in candidates {
        if picked.iter().all(|&p| p.abs_diff(idx) >= min_gap_chunks) {
            picked.push(idx);
            if picked.len() >= 16 {
                break;
            }
        }
    }
    picked.sort_unstable();
    picked
        .into_iter()
        .map(|idx| (idx as f64 * ms_per_chunk).round() as u64)
        .collect()
}

// ---------------------------------------------------------------------------
// Custom Seekable Symphonia Source backed directly by std::fs::File
// (Fixes rodio 0.19's ReadSeekSource::byte_len() == None which breaks FLAC seeking!)
// ---------------------------------------------------------------------------

struct SymphoniaFileSource {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    sample_rate: u32,
    channels: u16,
    total_dur: Option<Duration>,
    buffer: Vec<f32>,
    buf_idx: usize,
    sample_buf: Option<SampleBuffer<f32>>,
}

impl SymphoniaFileSource {
    fn open(path: &Path, known_duration_ms: u64) -> Result<Self, String> {
        let file =
            File::open(path).map_err(|e| format!("Audiodatei konnte nicht geöffnet werden: {}", e))?;
        // Passing File directly implements MediaSource with byte_len() == Some(file_len),
        // which enables full accurate seeking for FLAC, MP3, WAV, OGG, and M4A!
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("Audioformat wird nicht unterstützt: {}", e))?;

        let track = probed
            .format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| "Keine gültige Audiospur gefunden".to_string())?;

        let track_id = track.id;
        let sample_rate = track.codec_params.sample_rate.unwrap_or(44_100);
        let channels = track
            .codec_params
            .channels
            .map(|c| c.count() as u16)
            .unwrap_or(2)
            .max(1);

        let total_dur = if known_duration_ms > 0 {
            Some(Duration::from_millis(known_duration_ms))
        } else {
            track.codec_params.n_frames.map(|n| {
                Duration::from_secs_f64(n as f64 / sample_rate.max(1) as f64)
            })
        };

        let decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Audio-Decoder-Fehler: {}", e))?;

        let mut src = Self {
            format: probed.format,
            decoder,
            track_id,
            sample_rate,
            channels,
            total_dur,
            buffer: Vec::new(),
            buf_idx: 0,
            sample_buf: None,
        };
        // Prime first packet so sample_rate and channels reflect the real decoded stream
        let _ = src.decode_next_packet();
        Ok(src)
    }

    fn decode_next_packet(&mut self) -> bool {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(_) => return false,
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(d) => d,
                Err(SymphoniaError::DecodeError(_)) => continue,
                Err(_) => return false,
            };

            let spec = *decoded.spec();
            let ch = spec.channels.count().max(1);
            self.sample_rate = spec.rate.max(8_000);
            self.channels = ch as u16;

            let need_new = match self.sample_buf.as_ref() {
                Some(b) => b.capacity() < decoded.capacity() * ch,
                None => true,
            };
            if need_new {
                self.sample_buf = Some(SampleBuffer::<f32>::new(decoded.capacity() as u64, spec));
            }
            let sbuf = self.sample_buf.as_mut().unwrap();
            sbuf.copy_interleaved_ref(decoded);

            self.buffer.clear();
            self.buffer.extend_from_slice(sbuf.samples());
            self.buf_idx = 0;
            if !self.buffer.is_empty() {
                return true;
            }
        }
    }
}

impl Iterator for SymphoniaFileSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        if self.buf_idx >= self.buffer.len() && !self.decode_next_packet() {
            return None;
        }
        let sample = self.buffer[self.buf_idx];
        self.buf_idx += 1;
        Some(sample)
    }
}

impl Source for SymphoniaFileSource {
    fn current_frame_len(&self) -> Option<usize> {
        Some(self.buffer.len().saturating_sub(self.buf_idx))
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        self.total_dur
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        let secs = pos.as_secs();
        let frac = pos.subsec_nanos() as f64 / 1_000_000_000.0;
        let make_seek = || SeekTo::Time {
            time: Time::new(secs, frac),
            track_id: Some(self.track_id),
        };
        match self.format.seek(SeekMode::Accurate, make_seek()) {
            Ok(_) => {
                self.decoder.reset();
                self.buffer.clear();
                self.buf_idx = 0;
                Ok(())
            }
            Err(_) => {
                // Retry with coarse seek for containers without accurate seek table
                self.format
                    .seek(SeekMode::Coarse, make_seek())
                    .map_err(|_| SeekError::NotSupported {
                        underlying_source: "SymphoniaFileSource",
                    })?;
                self.decoder.reset();
                self.buffer.clear();
                self.buf_idx = 0;
                Ok(())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Dedicated Rodio Audio Player Thread (keeps !Send OutputStream isolated)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct AudioClock {
    pub loaded_path: Option<String>,
    pub is_playing: bool,
    pub anchor_pos_ms: u64,
    pub anchor_instant: Instant,
    pub duration_ms: u64,
    pub volume: f32,
    pub loop_enabled: bool,
    pub loop_start_ms: u64,
    pub loop_end_ms: u64,
}

impl AudioClock {
    pub fn new() -> Self {
        Self {
            loaded_path: None,
            is_playing: false,
            anchor_pos_ms: 0,
            anchor_instant: Instant::now(),
            duration_ms: 0,
            volume: 0.85,
            loop_enabled: false,
            loop_start_ms: 0,
            loop_end_ms: 0,
        }
    }

    pub fn current_position_ms(&self, now: Instant) -> u64 {
        let pos = if self.is_playing {
            self.anchor_pos_ms
                .saturating_add(now.duration_since(self.anchor_instant).as_millis() as u64)
        } else {
            self.anchor_pos_ms
        };
        if self.duration_ms > 0 {
            pos.min(self.duration_ms)
        } else {
            pos
        }
    }
}

enum AudioCmd {
    Load {
        path: String,
        duration_ms: u64,
        reply: Sender<Result<(), String>>,
    },
    Play,
    Pause,
    Stop,
    Seek(u64),
    SetVolume(f32),
    SetLoop {
        enabled: bool,
        start_ms: u64,
        end_ms: u64,
    },
    Unload,
    Shutdown,
}

pub struct AudioPlayer {
    tx: Sender<AudioCmd>,
    pub clock: Arc<Mutex<AudioClock>>,
    handle: Mutex<Option<JoinHandle<()>>>,
}

impl AudioPlayer {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<AudioCmd>();
        let clock = Arc::new(Mutex::new(AudioClock::new()));
        let clock_bg = Arc::clone(&clock);

        let handle = thread::Builder::new()
            .name("audio-player".to_string())
            .spawn(move || {
                audio_thread(rx, clock_bg);
            })
            .ok();

        Self {
            tx,
            clock,
            handle: Mutex::new(handle),
        }
    }

    pub fn load(&self, path: String, duration_ms: u64) -> Result<(), String> {
        let (rtx, rrx) = mpsc::channel();
        self.tx
            .send(AudioCmd::Load {
                path,
                duration_ms,
                reply: rtx,
            })
            .map_err(|_| "Audio-Thread nicht aktiv".to_string())?;
        rrx.recv()
            .map_err(|_| "Keine Antwort vom Audio-Thread".to_string())?
    }

    pub fn play(&self) {
        let _ = self.tx.send(AudioCmd::Play);
    }

    pub fn pause(&self) {
        let _ = self.tx.send(AudioCmd::Pause);
    }

    pub fn stop(&self) {
        let _ = self.tx.send(AudioCmd::Stop);
    }

    pub fn seek(&self, pos_ms: u64) {
        let _ = self.tx.send(AudioCmd::Seek(pos_ms));
    }

    pub fn set_volume(&self, volume: f32) {
        let _ = self.tx.send(AudioCmd::SetVolume(volume.clamp(0.0, 1.0)));
    }

    pub fn set_loop(&self, enabled: bool, start_ms: u64, end_ms: u64) {
        let _ = self.tx.send(AudioCmd::SetLoop {
            enabled,
            start_ms,
            end_ms,
        });
    }

    pub fn unload(&self) {
        let _ = self.tx.send(AudioCmd::Unload);
    }

    pub fn shutdown(&self) {
        let _ = self.tx.send(AudioCmd::Shutdown);
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}

fn audio_thread(rx: mpsc::Receiver<AudioCmd>, clock: Arc<Mutex<AudioClock>>) {
    let stream = OutputStream::try_default().ok();
    let mut sink: Option<Sink> = None;
    let mut current_path: Option<String> = None;
    let mut current_dur_ms: u64 = 0;
    // Grace period after any seek/play so stale rodio Sink::get_pos() never snaps the clock back
    let mut seek_grace_until = Instant::now();
    // Remember if user seeked while paused so Play keeps anchor_pos_ms instead of reading stale get_pos()
    let mut pending_paused_seek = false;

    let rebuild_sink = |path: &str,
                        dur_ms: u64,
                        stream_opt: &Option<(OutputStream, rodio::OutputStreamHandle)>,
                        volume: f32|
     -> Result<Sink, String> {
        let (_, handle) = stream_opt
            .as_ref()
            .ok_or_else(|| "Kein Windows-Ausgabegerät für Audio verfügbar".to_string())?;
        let source = SymphoniaFileSource::open(Path::new(path), dur_ms)?;
        let new_sink = Sink::try_new(handle)
            .map_err(|e| format!("Audio-Sink konnte nicht erstellt werden: {}", e))?;
        new_sink.set_volume(volume);
        new_sink.pause();
        new_sink.append(source);
        Ok(new_sink)
    };

    loop {
        match rx.recv_timeout(Duration::from_millis(20)) {
            Ok(AudioCmd::Load {
                path,
                duration_ms,
                reply,
            }) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                let vol = clock.lock().unwrap_or_else(|e| e.into_inner()).volume;
                match rebuild_sink(&path, duration_ms, &stream, vol) {
                    Ok(new_sink) => {
                        current_path = Some(path.clone());
                        current_dur_ms = duration_ms;
                        sink = Some(new_sink);
                        pending_paused_seek = false;
                        seek_grace_until = Instant::now() + Duration::from_millis(90);
                        let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                        c.loaded_path = Some(path);
                        c.is_playing = false;
                        c.anchor_pos_ms = 0;
                        c.anchor_instant = Instant::now();
                        c.duration_ms = duration_ms;
                        c.loop_enabled = false;
                        c.loop_start_ms = 0;
                        c.loop_end_ms = 0;
                        let _ = reply.send(Ok(()));
                    }
                    Err(err) => {
                        current_path = None;
                        current_dur_ms = 0;
                        let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                        c.loaded_path = None;
                        c.is_playing = false;
                        c.duration_ms = 0;
                        let _ = reply.send(Err(err));
                    }
                }
                continue;
            }
            Ok(AudioCmd::Play) => {
                let (at_end, vol, pos_ms) = {
                    let c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    let cur = c.current_position_ms(Instant::now());
                    (
                        c.duration_ms > 0 && cur + 50 >= c.duration_ms,
                        c.volume,
                        cur,
                    )
                };

                if at_end || sink.as_ref().is_none_or(|s| s.empty()) {
                    if let Some(ref path) = current_path {
                        if let Ok(new_sink) = rebuild_sink(path, current_dur_ms, &stream, vol) {
                            let target = if at_end { 0 } else { pos_ms };
                            if target > 0 {
                                let _ = new_sink.try_seek(Duration::from_millis(target));
                            }
                            new_sink.play();
                            sink = Some(new_sink);
                            pending_paused_seek = false;
                            seek_grace_until = Instant::now() + Duration::from_millis(90);
                            let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                            c.anchor_pos_ms = target;
                            c.anchor_instant = Instant::now();
                            c.is_playing = true;
                        }
                    }
                } else if let Some(ref s) = sink {
                    s.play();
                    let now = Instant::now();
                    let new_anchor = if pending_paused_seek {
                        pending_paused_seek = false;
                        pos_ms
                    } else {
                        s.get_pos().as_millis() as u64
                    };
                    seek_grace_until = now + Duration::from_millis(90);
                    let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    c.anchor_pos_ms = new_anchor;
                    c.anchor_instant = now;
                    c.is_playing = true;
                }
                continue;
            }
            Ok(AudioCmd::Pause) => {
                let now = Instant::now();
                if let Some(ref s) = sink {
                    s.pause();
                    let real_pos = if now < seek_grace_until {
                        clock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .current_position_ms(now)
                    } else {
                        s.get_pos().as_millis() as u64
                    };
                    let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    c.anchor_pos_ms = real_pos;
                    c.anchor_instant = now;
                    c.is_playing = false;
                } else {
                    let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    c.anchor_pos_ms = c.current_position_ms(now);
                    c.anchor_instant = now;
                    c.is_playing = false;
                }
                continue;
            }
            Ok(AudioCmd::Stop) => {
                let vol = clock.lock().unwrap_or_else(|e| e.into_inner()).volume;
                if let Some(old) = sink.take() {
                    old.stop();
                }
                if let Some(ref path) = current_path {
                    if let Ok(new_sink) = rebuild_sink(path, current_dur_ms, &stream, vol) {
                        sink = Some(new_sink);
                    }
                }
                pending_paused_seek = false;
                seek_grace_until = Instant::now() + Duration::from_millis(90);
                let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                c.anchor_pos_ms = 0;
                c.anchor_instant = Instant::now();
                c.is_playing = false;
                continue;
            }
            Ok(AudioCmd::Seek(target_ms)) => {
                let (was_playing, vol, dur) = {
                    let c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    (c.is_playing, c.volume, c.duration_ms)
                };
                let clamped = if dur > 0 { target_ms.min(dur) } else { target_ms };

                let seek_ok = if let Some(ref s) = sink {
                    !s.empty() && s.try_seek(Duration::from_millis(clamped)).is_ok()
                } else {
                    false
                };

                if !seek_ok {
                    if let Some(ref path) = current_path {
                        if let Some(old) = sink.take() {
                            old.stop();
                        }
                        if let Ok(new_sink) = rebuild_sink(path, current_dur_ms, &stream, vol) {
                            let _ = new_sink.try_seek(Duration::from_millis(clamped));
                            if was_playing {
                                new_sink.play();
                            }
                            sink = Some(new_sink);
                        }
                    }
                }

                let now = Instant::now();
                pending_paused_seek = !was_playing;
                seek_grace_until = now + Duration::from_millis(90);
                let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                c.anchor_pos_ms = clamped;
                c.anchor_instant = now;
                continue;
            }
            Ok(AudioCmd::SetVolume(vol)) => {
                if let Some(ref s) = sink {
                    s.set_volume(vol);
                }
                clock.lock().unwrap_or_else(|e| e.into_inner()).volume = vol;
                continue;
            }
            Ok(AudioCmd::SetLoop {
                enabled,
                start_ms,
                end_ms,
            }) => {
                let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                c.loop_enabled = enabled && end_ms > start_ms + 100;
                c.loop_start_ms = start_ms;
                c.loop_end_ms = end_ms;
                continue;
            }
            Ok(AudioCmd::Unload) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                current_path = None;
                current_dur_ms = 0;
                pending_paused_seek = false;
                let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                c.loaded_path = None;
                c.is_playing = false;
                c.anchor_pos_ms = 0;
                c.anchor_instant = Instant::now();
                c.duration_ms = 0;
                c.loop_enabled = false;
                c.loop_start_ms = 0;
                c.loop_end_ms = 0;
                continue;
            }
            Ok(AudioCmd::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(old) = sink.take() {
                    old.stop();
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }

        // Periodic drift correction + A/B Loop enforcement WITHOUT holding AudioClock across blocking calls
        let now = Instant::now();
        if now < seek_grace_until {
            continue;
        }

        if let Some(ref s) = sink {
            let (is_playing, est_pos, dur_ms, vol, loop_en, loop_start, loop_end) = {
                let c = clock.lock().unwrap_or_else(|e| e.into_inner());
                (
                    c.is_playing,
                    c.current_position_ms(now),
                    c.duration_ms,
                    c.volume,
                    c.loop_enabled,
                    c.loop_start_ms,
                    c.loop_end_ms,
                )
            };

            if !is_playing {
                continue;
            }

            if s.empty() {
                if loop_en {
                    // Loop wrapped right at EOF: rebuild sink at loop_start without holding lock
                    if let Some(ref path) = current_path {
                        if let Ok(new_sink) = rebuild_sink(path, current_dur_ms, &stream, vol) {
                            let _ = new_sink.try_seek(Duration::from_millis(loop_start));
                            new_sink.play();
                            sink = Some(new_sink);
                            let after = Instant::now();
                            seek_grace_until = after + Duration::from_millis(90);
                            let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                            c.anchor_pos_ms = loop_start;
                            c.anchor_instant = after;
                            continue;
                        }
                    }
                }
                let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                c.is_playing = false;
                c.anchor_pos_ms = dur_ms;
                c.anchor_instant = Instant::now();
            } else {
                let real_pos = s.get_pos().as_millis() as u64;

                if loop_en && real_pos >= loop_end {
                    // Perform try_seek outside the lock so render/IPC threads never stall
                    if s.try_seek(Duration::from_millis(loop_start)).is_ok() {
                        let after = Instant::now();
                        seek_grace_until = after + Duration::from_millis(90);
                        let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                        c.anchor_pos_ms = loop_start;
                        c.anchor_instant = after;
                    }
                } else if real_pos.abs_diff(est_pos) > 35 {
                    let mut c = clock.lock().unwrap_or_else(|e| e.into_inner());
                    c.anchor_pos_ms = real_pos;
                    c.anchor_instant = now;
                }
            }
        }
    }
}
