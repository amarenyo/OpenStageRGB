use crate::state::{Palette, Rgb};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use image::imageops::{self, FilterType};
use image::{DynamicImage, GenericImageView, ImageFormat, RgbaImage};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, StandardVisualKey};
use symphonia::core::probe::Hint;

const MAX_ART_DIM: u32 = 1536;
const BLUR_DIM: u32 = 128;
const PREVIEW_DIM: u32 = 256;
const MAX_DOWNLOAD_BYTES: usize = 12 * 1024 * 1024;
const MAX_DISK_CACHE_FILES: usize = 150;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ArtworkSource {
    #[default]
    None,
    EmbeddedFile,
    ItunesHd,
    DeezerHd,
    WindowsSmtc,
    DiskCache,
}

impl ArtworkSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            ArtworkSource::None => "none",
            ArtworkSource::EmbeddedFile => "embedded",
            ArtworkSource::ItunesHd => "itunes-hd",
            ArtworkSource::DeezerHd => "deezer-hd",
            ArtworkSource::WindowsSmtc => "windows-smtc",
            ArtworkSource::DiskCache => "disk-cache",
        }
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DecodedArtwork {
    pub seq: u64,
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub source: ArtworkSource,
    pub orig_width: u32,
    pub orig_height: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub blur_width: u32,
    pub blur_height: u32,
    pub blur_rgba: Arc<Vec<u8>>,
    pub palette: Palette,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkStatus {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub source: String,
    pub width: u32,
    pub height: u32,
    pub loading: bool,
    pub error: Option<String>,
    pub preview_data_url: Option<String>,
    pub palette: Option<Palette>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtworkRequest {
    pub track_key: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub audio_path: Option<String>,
    pub smtc_thumbnail: Option<Arc<Vec<u8>>>,
    pub force_refresh: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedMeta {
    source: ArtworkSource,
    orig_width: u32,
    orig_height: u32,
}

// ---------------------------------------------------------------------------
// Query Normalization & Candidate Scoring
// ---------------------------------------------------------------------------

pub fn clean_search_query(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    // Remove common YouTube Music / YouTube suffix noise cleanly
    for pat in [
        " - Topic",
        " - topic",
        " (Official Music Video)",
        " (Official Video)",
        " (Official Audio)",
        " (Official Visualizer)",
        " [Official Music Video]",
        " [Official Video]",
        " [Official Audio]",
        " (Lyric Video)",
        " [Lyric Video]",
        " (Lyrics)",
        " [Lyrics]",
        " (Audio)",
        " [Audio]",
        " (HD)",
        " (4K)",
        " | Official Video",
    ] {
        if let Some(idx) = s.find(pat) {
            let end = idx + pat.len();
            s.replace_range(idx..end, " ");
        }
    }

    // Strip feat./ft. tails that hurt search precision
    for marker in [" feat. ", " ft. ", " feat ", " ft ", " (feat.", " (ft.", " [feat."] {
        let lower = s.to_lowercase();
        if let Some(idx) = lower.find(marker) {
            s.truncate(idx);
        }
    }

    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalized_tokens(s: &str) -> Vec<String> {
    clean_search_query(s)
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .filter(|w| !w.is_empty() && *w != "the" && *w != "topic")
        .map(|w| w.to_string())
        .collect()
}

fn token_overlap_score(query_artist: &str, query_title: &str, cand_artist: &str, cand_title: &str) -> f32 {
    let q_t = normalized_tokens(query_title);
    let q_a = normalized_tokens(query_artist);
    let c_t = normalized_tokens(cand_title);
    let c_a = normalized_tokens(cand_artist);
    let mut c_all = c_t.clone();
    c_all.extend(c_a.iter().cloned());

    let title_hits = q_t
        .iter()
        .filter(|t| c_all.iter().any(|ct| ct == *t || ct.contains(t.as_str())))
        .count();
    let title_ratio = if q_t.is_empty() {
        0.0
    } else {
        title_hits as f32 / q_t.len() as f32
    };

    let artist_hits = q_a
        .iter()
        .filter(|a| c_all.iter().any(|ca| ca == *a || ca.contains(a.as_str())))
        .count();
    let artist_ratio = if q_a.is_empty() {
        0.5
    } else {
        artist_hits as f32 / q_a.len() as f32
    };

    title_ratio * 0.62 + artist_ratio * 0.38
}

pub fn upgrade_itunes_artwork_url(url: &str, target_px: u32) -> String {
    let px = target_px.clamp(300, 3000);
    if let Some(slash) = url.rfind('/') {
        let tail = &url[slash + 1..];
        if let Some(bb_idx) = tail.find("bb.") {
            let prefix = &url[..slash + 1];
            let ext = &tail[bb_idx..];
            return format!("{}{}x{}{}", prefix, px, px, ext);
        }
    }
    url.replace("100x100bb", &format!("{}x{}bb", px, px))
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*b as char);
            }
            b' ' => out.push('+'),
            other => {
                out.push('%');
                out.push_str(&format!("{:02X}", other));
            }
        }
    }
    out
}

fn cache_key_hash(artist: &str, title: &str) -> String {
    let norm = format!(
        "{}|{}",
        clean_search_query(artist).to_lowercase(),
        clean_search_query(title).to_lowercase()
    );
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in norm.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{:016x}", hash)
}

// ---------------------------------------------------------------------------
// Artwork Decoding, Ambient Blur, Vibrant Palette Extraction & Caching
// ---------------------------------------------------------------------------

pub fn extract_vibrant_palette(img: &DynamicImage) -> Palette {
    let thumb = img.resize_exact(64, 64, FilterType::Triangle).to_rgba8();
    let mut hue_bins = [0.0f32; 24];
    let mut bin_rgb = [(0.0f32, 0.0f32, 0.0f32); 24];

    for px in thumb.pixels() {
        let [r, g, b, a] = px.0;
        if a < 128 {
            continue;
        }
        let rf = r as f32 / 255.0;
        let gf = g as f32 / 255.0;
        let bf = b as f32 / 255.0;
        let max_c = rf.max(gf).max(bf);
        let min_c = rf.min(gf).min(bf);
        let delta = max_c - min_c;
        if delta < 0.08 || max_c < 0.14 {
            continue;
        }
        let sat = delta / max_c.max(1e-4);
        let mut hue = if (max_c - rf).abs() < 1e-5 {
            ((gf - bf) / delta).rem_euclid(6.0)
        } else if (max_c - gf).abs() < 1e-5 {
            (bf - rf) / delta + 2.0
        } else {
            (rf - gf) / delta + 4.0
        };
        hue *= 60.0;
        let bin = ((hue / 15.0).floor() as usize).min(23);
        let lum_score = 1.0 - (max_c - 0.65).abs();
        let w = sat * sat * lum_score.max(0.25);
        hue_bins[bin] += w;
        bin_rgb[bin].0 += rf * w;
        bin_rgb[bin].1 += gf * w;
        bin_rgb[bin].2 += bf * w;
    }

    let mut ranked: Vec<(usize, f32)> = hue_bins
        .iter()
        .copied()
        .enumerate()
        .filter(|(_, w)| *w > 0.01)
        .collect();
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    let boost_rgb = |sum: (f32, f32, f32), w: f32| -> Rgb {
        let mut r = sum.0 / w.max(1e-4);
        let mut g = sum.1 / w.max(1e-4);
        let mut b = sum.2 / w.max(1e-4);
        let peak = r.max(g).max(b).max(0.01);
        if peak < 0.72 {
            let s = 0.86 / peak;
            r *= s;
            g *= s;
            b *= s;
        }
        Rgb::new(
            (r.clamp(0.0, 1.0) * 255.0).round() as u8,
            (g.clamp(0.0, 1.0) * 255.0).round() as u8,
            (b.clamp(0.0, 1.0) * 255.0).round() as u8,
        )
    };

    if ranked.is_empty() {
        return Palette {
            id: "cover-artwork",
            name: "Cover",
            primary: Rgb::new(245, 166, 35),
            secondary: Rgb::new(56, 217, 245),
            accent: Rgb::new(238, 241, 246),
        };
    }

    let b0 = ranked[0].0;
    let pri = boost_rgb(bin_rgb[b0], ranked[0].1);

    let b1 = ranked
        .iter()
        .skip(1)
        .find(|(bin, _)| {
            let d = (*bin as isize - b0 as isize).abs();
            d.min(24 - d) >= 3
        })
        .map(|(bin, w)| (*bin, *w));
    let sec = match b1 {
        Some((bin, w)) => boost_rgb(bin_rgb[bin], w),
        None => Rgb::new(
            pri.r.saturating_add(40),
            pri.g.saturating_add(65),
            pri.b.saturating_add(90),
        ),
    };

    let b2 = ranked
        .iter()
        .skip(1)
        .find(|(bin, _)| {
            let d0 = (*bin as isize - b0 as isize).abs();
            let d0c = d0.min(24 - d0);
            let d1c = b1
                .map(|(x, _)| {
                    let d = (*bin as isize - x as isize).abs();
                    d.min(24 - d)
                })
                .unwrap_or(10);
            d0c >= 3 && d1c >= 2
        })
        .map(|(bin, w)| (*bin, *w));
    let acc = match b2 {
        Some((bin, w)) => boost_rgb(bin_rgb[bin], w),
        None => Rgb::new(
            ((pri.r as u16 + 255) / 2) as u8,
            ((pri.g as u16 + 255) / 2) as u8,
            ((pri.b as u16 + 255) / 2) as u8,
        ),
    };

    Palette {
        id: "cover-artwork",
        name: "Cover",
        primary: pri,
        secondary: sec,
        accent: acc,
    }
}

pub fn process_artwork_bytes(
    bytes: &[u8],
    seq: u64,
    track_key: String,
    title: String,
    artist: String,
    source: ArtworkSource,
) -> Result<(DecodedArtwork, String), String> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| format!("Cover-Bild konnte nicht dekodiert werden: {}", e))?;
    let (orig_width, orig_height) = img.dimensions();
    if orig_width < 32 || orig_height < 32 {
        return Err("Cover-Auflösung zu klein".to_string());
    }

    let sharp = if orig_width > MAX_ART_DIM || orig_height > MAX_ART_DIM {
        img.resize(MAX_ART_DIM, MAX_ART_DIM, FilterType::Lanczos3)
    } else {
        img.clone()
    };
    let (width, height) = sharp.dimensions();
    let rgba = Arc::new(sharp.to_rgba8().into_raw());

    let small: RgbaImage = sharp.resize_exact(BLUR_DIM, BLUR_DIM, FilterType::Triangle).to_rgba8();
    let blurred = imageops::blur(&small, 8.0);
    let blur_rgba = Arc::new(blurred.into_raw());

    let palette = extract_vibrant_palette(&sharp);

    let thumb_rgb = sharp.resize(PREVIEW_DIM, PREVIEW_DIM, FilterType::Triangle).to_rgb8();
    let mut jpeg_buf = Vec::with_capacity(16 * 1024);
    thumb_rgb
        .write_to(&mut std::io::Cursor::new(&mut jpeg_buf), ImageFormat::Jpeg)
        .map_err(|e| format!("Vorschau-Encode Fehler: {}", e))?;
    let preview_data_url = format!("data:image/jpeg;base64,{}", STANDARD.encode(&jpeg_buf));

    Ok((
        DecodedArtwork {
            seq,
            track_key,
            title,
            artist,
            source,
            orig_width,
            orig_height,
            width,
            height,
            rgba,
            blur_width: BLUR_DIM,
            blur_height: BLUR_DIM,
            blur_rgba,
            palette,
        },
        preview_data_url,
    ))
}

fn extract_embedded_audio_artwork(path: &Path) -> Option<(Vec<u8>, u32)> {
    let file = File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let mut probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .ok()?;

    let mut candidates: Vec<(i32, Vec<u8>)> = Vec::new();
    let mut collect_visuals = |tags: &[symphonia::core::meta::Visual]| {
        for v in tags {
            if v.data.is_empty() {
                continue;
            }
            let score = match v.usage {
                Some(StandardVisualKey::FrontCover) => 100,
                Some(StandardVisualKey::BackCover) => 20,
                _ => 50,
            };
            candidates.push((score, v.data.to_vec()));
        }
    };

    if let Some(meta) = probed.metadata.get() {
        if let Some(rev) = meta.current() {
            collect_visuals(rev.visuals());
        }
    }
    if let Some(rev) = probed.format.metadata().current() {
        collect_visuals(rev.visuals());
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.len().cmp(&a.1.len())));
    for (_, data) in candidates {
        if let Ok(img) = image::load_from_memory(&data) {
            let (w, h) = img.dimensions();
            return Some((data, w.min(h)));
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Online HD Artwork API Lookup (iTunes Search HD + Deezer HD)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct ItunesResponse {
    results: Vec<ItunesItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ItunesItem {
    #[serde(default)]
    artist_name: String,
    #[serde(default)]
    track_name: String,
    #[serde(default)]
    collection_name: String,
    #[serde(default)]
    artwork_url100: String,
}

#[derive(Deserialize)]
struct DeezerResponse {
    #[serde(default)]
    data: Vec<DeezerItem>,
}

#[derive(Deserialize)]
struct DeezerItem {
    #[serde(default)]
    title: String,
    artist: Option<DeezerArtist>,
    album: Option<DeezerAlbum>,
}

#[derive(Deserialize)]
struct DeezerArtist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct DeezerAlbum {
    #[serde(default)]
    title: String,
    #[serde(default)]
    cover_xl: String,
    #[serde(default)]
    cover_big: String,
}

fn download_image_bytes(agent: &ureq::Agent, url: &str) -> Option<Vec<u8>> {
    let resp = agent
        .get(url)
        .set("User-Agent", "OpenStageRGB/0.2")
        .call()
        .ok()?;
    if resp.status() != 200 {
        return None;
    }
    let mut bytes = Vec::with_capacity(64 * 1024);
    resp.into_reader()
        .take(MAX_DOWNLOAD_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() < 256 {
        return None;
    }
    Some(bytes)
}

fn lookup_itunes_hd(agent: &ureq::Agent, artist: &str, title: &str, album: &str) -> Option<Vec<u8>> {
    let clean_a = clean_search_query(artist);
    let clean_t = clean_search_query(title);
    let term = if clean_a.is_empty() {
        clean_t.clone()
    } else if !album.is_empty() && clean_t.is_empty() {
        format!("{} {}", clean_a, clean_search_query(album))
    } else {
        format!("{} {}", clean_a, clean_t)
    };
    if term.trim().is_empty() {
        return None;
    }

    let url = format!(
        "https://itunes.apple.com/search?term={}&media=music&entity=song&limit=6",
        url_encode(&term)
    );
    let resp = agent
        .get(&url)
        .set("User-Agent", "OpenStageRGB/0.2")
        .call()
        .ok()?;
    let parsed: ItunesResponse = resp.into_json().ok()?;

    let best = parsed
        .results
        .into_iter()
        .filter(|it| !it.artwork_url100.is_empty())
        .map(|it| {
            let mut sc = token_overlap_score(&clean_a, &clean_t, &it.artist_name, &it.track_name);
            if !album.is_empty()
                && !it.collection_name.is_empty()
                && it.collection_name.to_lowercase().contains(&album.to_lowercase())
            {
                sc += 0.12;
            }
            (sc, it)
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))?;

    if best.0 < 0.34 {
        return None;
    }

    for px in [1600u32, 1000u32, 600u32] {
        let hi_url = upgrade_itunes_artwork_url(&best.1.artwork_url100, px);
        if let Some(bytes) = download_image_bytes(agent, &hi_url) {
            return Some(bytes);
        }
    }
    None
}

fn lookup_deezer_hd(agent: &ureq::Agent, artist: &str, title: &str) -> Option<Vec<u8>> {
    let clean_a = clean_search_query(artist);
    let clean_t = clean_search_query(title);
    let q = if clean_a.is_empty() {
        clean_t.clone()
    } else {
        format!("{} {}", clean_a, clean_t)
    };
    if q.trim().is_empty() {
        return None;
    }

    let url = format!("https://api.deezer.com/search?q={}&limit=5", url_encode(&q));
    let resp = agent
        .get(&url)
        .set("User-Agent", "OpenStageRGB/0.2")
        .call()
        .ok()?;
    let parsed: DeezerResponse = resp.into_json().ok()?;

    let best = parsed
        .data
        .into_iter()
        .map(|it| {
            let a_name = it.artist.as_ref().map(|a| a.name.as_str()).unwrap_or("");
            let mut sc = token_overlap_score(&clean_a, &clean_t, a_name, &it.title);
            if let Some(ref alb) = it.album {
                if !alb.title.is_empty() && clean_t.to_lowercase().contains(&alb.title.to_lowercase()) {
                    sc += 0.05;
                }
            }
            (sc, it)
        })
        .max_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal))?;

    if best.0 < 0.34 {
        return None;
    }

    let alb = best.1.album?;
    for cover_url in [&alb.cover_xl, &alb.cover_big] {
        if !cover_url.is_empty() {
            if let Some(bytes) = download_image_bytes(agent, cover_url) {
                return Some(bytes);
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Disk Cache Helper
// ---------------------------------------------------------------------------

fn artwork_cache_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(local).join("OpenStageRGB").join("artwork_cache");
    }
    PathBuf::from("artwork_cache")
}

fn read_disk_cache(cache_dir: &Path, key_hash: &str) -> Option<(Vec<u8>, CachedMeta)> {
    let img_path = cache_dir.join(format!("{}.img", key_hash));
    let meta_path = cache_dir.join(format!("{}.json", key_hash));
    let bytes = fs::read(&img_path).ok()?;
    let meta: CachedMeta = fs::read_to_string(&meta_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(CachedMeta {
            source: ArtworkSource::DiskCache,
            orig_width: 0,
            orig_height: 0,
        });
    Some((bytes, meta))
}

fn write_disk_cache(cache_dir: &Path, key_hash: &str, bytes: &[u8], meta: &CachedMeta) {
    let _ = fs::create_dir_all(cache_dir);
    let img_path = cache_dir.join(format!("{}.img", key_hash));
    let meta_path = cache_dir.join(format!("{}.json", key_hash));
    let _ = fs::write(&img_path, bytes);
    if let Ok(json) = serde_json::to_string(meta) {
        let _ = fs::write(&meta_path, json);
    }

    // Prune oldest cache pairs if above cap
    if let Ok(entries) = fs::read_dir(cache_dir) {
        let mut imgs: Vec<(std::time::SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("img") {
                    let mod_t = e
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    Some((mod_t, p))
                } else {
                    None
                }
            })
            .collect();
        if imgs.len() > MAX_DISK_CACHE_FILES {
            imgs.sort_by_key(|(t, _)| *t);
            let remove_count = imgs.len() - MAX_DISK_CACHE_FILES;
            for (_, old_p) in imgs.into_iter().take(remove_count) {
                let meta_old = old_p.with_extension("json");
                let _ = fs::remove_file(old_p);
                let _ = fs::remove_file(meta_old);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Asynchronous Background ArtworkManager
// ---------------------------------------------------------------------------

pub struct ArtworkManager {
    pub current: Arc<Mutex<Option<DecodedArtwork>>>,
    pub status: Arc<Mutex<ArtworkStatus>>,
    pub seq: Arc<AtomicU64>,
    pending: Arc<(Mutex<(Option<ArtworkRequest>, u64)>, Condvar)>,
    request_gen: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    handle: Mutex<Option<JoinHandle<()>>>,
    on_updated: Arc<dyn Fn() + Send + Sync>,
}

use std::sync::atomic::AtomicBool;

impl ArtworkManager {
    pub fn start<F>(on_updated: F) -> Self
    where
        F: Fn() + Send + Sync + 'static,
    {
        let current = Arc::new(Mutex::new(None));
        let status = Arc::new(Mutex::new(ArtworkStatus::default()));
        let seq = Arc::new(AtomicU64::new(0));
        let pending = Arc::new((Mutex::new((None, 0u64)), Condvar::new()));
        let request_gen = Arc::new(AtomicU64::new(0));
        let running = Arc::new(AtomicBool::new(true));
        let on_cb: Arc<dyn Fn() + Send + Sync> = Arc::new(on_updated);

        let cur_bg = Arc::clone(&current);
        let st_bg = Arc::clone(&status);
        let seq_bg = Arc::clone(&seq);
        let pend_bg = Arc::clone(&pending);
        let gen_bg = Arc::clone(&request_gen);
        let run_bg = Arc::clone(&running);
        let cb_bg = Arc::clone(&on_cb);

        let handle = thread::Builder::new()
            .name("openstagergb-artwork".to_string())
            .spawn(move || {
                artwork_worker_loop(cur_bg, st_bg, seq_bg, pend_bg, gen_bg, run_bg, cb_bg);
            })
            .ok();

        Self {
            current,
            status,
            seq,
            pending,
            request_gen,
            running,
            handle: Mutex::new(handle),
            on_updated: on_cb,
        }
    }

    pub fn request_track(&self, req: ArtworkRequest) {
        if req.track_key.trim().is_empty() && req.title.trim().is_empty() {
            let had = self
                .current
                .lock()
                .map(|g| g.is_some())
                .unwrap_or(false);
            if had {
                if let Ok(mut g) = self.current.lock() {
                    *g = None;
                }
                if let Ok(mut st) = self.status.lock() {
                    *st = ArtworkStatus::default();
                }
                self.seq.fetch_add(1, Ordering::SeqCst);
                self.request_gen.fetch_add(1, Ordering::SeqCst);
                (self.on_updated)();
            }
            return;
        }

        let next_gen = self.request_gen.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut st) = self.status.lock() {
            st.track_key = req.track_key.clone();
            st.title = req.title.clone();
            st.artist = req.artist.clone();
            st.loading = true;
            st.error = None;
        }
        (self.on_updated)();

        if let Ok(mut g) = self.pending.0.lock() {
            *g = (Some(req), next_gen);
            self.pending.1.notify_all();
        }
    }

    pub fn get_status(&self) -> ArtworkStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn current_decoded(&self) -> Option<DecodedArtwork> {
        self.current
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn shutdown(&self) {
        self.running.store(false, Ordering::SeqCst);
        if let Ok(mut g) = self.pending.0.lock() {
            self.pending.1.notify_all();
            let _ = &mut *g;
        }
        if let Ok(mut guard) = self.handle.lock() {
            if let Some(h) = guard.take() {
                let _ = h.join();
            }
        }
    }
}

fn artwork_worker_loop(
    current: Arc<Mutex<Option<DecodedArtwork>>>,
    status: Arc<Mutex<ArtworkStatus>>,
    seq: Arc<AtomicU64>,
    pending: Arc<(Mutex<(Option<ArtworkRequest>, u64)>, Condvar)>,
    request_gen: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    on_updated: Arc<dyn Fn() + Send + Sync>,
) {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout_read(Duration::from_secs(5))
        .build();
    let cache_dir = artwork_cache_dir();

    while running.load(Ordering::SeqCst) {
        let (req, gen) = {
            let mut guard = pending.0.lock().unwrap_or_else(|e| e.into_inner());
            while running.load(Ordering::SeqCst) && guard.0.is_none() {
                guard = pending.1.wait(guard).unwrap_or_else(|e| e.into_inner());
            }
            if !running.load(Ordering::SeqCst) {
                break;
            }
            (guard.0.take().unwrap(), guard.1)
        };

        // Short debounce avoids hammering APIs while user rapidly skips tracks
        if !req.force_refresh {
            thread::sleep(Duration::from_millis(200));
            if request_gen.load(Ordering::Acquire) != gen {
                continue;
            }
        }

        let resolved = resolve_artwork_for_request(&agent, &cache_dir, &req);

        // Discard stale result if track already changed while network/file I/O ran
        if request_gen.load(Ordering::Acquire) != gen {
            continue;
        }

        match resolved {
            Ok((bytes, src)) => {
                let next_seq = seq.load(Ordering::Acquire) + 1;
                match process_artwork_bytes(
                    &bytes,
                    next_seq,
                    req.track_key.clone(),
                    req.title.clone(),
                    req.artist.clone(),
                    src,
                ) {
                    Ok((decoded, preview)) => {
                        let w = decoded.orig_width;
                        let h = decoded.orig_height;
                        let pal = decoded.palette;
                        *current.lock().unwrap_or_else(|e| e.into_inner()) = Some(decoded);
                        seq.store(next_seq, Ordering::Release);
                        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                        st.track_key = req.track_key;
                        st.title = req.title;
                        st.artist = req.artist;
                        st.source = src.as_str().to_string();
                        st.width = w;
                        st.height = h;
                        st.loading = false;
                        st.error = None;
                        st.preview_data_url = Some(preview);
                        st.palette = Some(pal);
                    }
                    Err(err) => {
                        let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                        st.loading = false;
                        st.error = Some(err);
                    }
                }
            }
            Err(err) => {
                let mut st = status.lock().unwrap_or_else(|e| e.into_inner());
                st.track_key = req.track_key;
                st.title = req.title;
                st.artist = req.artist;
                st.source = ArtworkSource::None.as_str().to_string();
                st.width = 0;
                st.height = 0;
                st.loading = false;
                st.error = Some(err);
                st.preview_data_url = None;
                st.palette = None;
                *current.lock().unwrap_or_else(|e| e.into_inner()) = None;
                seq.fetch_add(1, Ordering::Release);
            }
        }

        let _ = Instant::now();
        on_updated();
    }
}

fn resolve_artwork_for_request(
    agent: &ureq::Agent,
    cache_dir: &Path,
    req: &ArtworkRequest,
) -> Result<(Vec<u8>, ArtworkSource), String> {
    let mut small_embedded: Option<Vec<u8>> = None;

    // 1. Embedded FLAC / MP3 / M4A artwork
    if let Some(ref audio_path_str) = req.audio_path {
        if !audio_path_str.trim().is_empty() {
            if let Some((bytes, min_dim)) = extract_embedded_audio_artwork(Path::new(audio_path_str)) {
                if min_dim >= 400 {
                    return Ok((bytes, ArtworkSource::EmbeddedFile));
                }
                small_embedded = Some(bytes);
            }
        }
    }

    // 2. Local Disk Cache
    let hash = cache_key_hash(&req.artist, &req.title);
    if !req.force_refresh {
        if let Some((bytes, meta)) = read_disk_cache(cache_dir, &hash) {
            let src = if meta.source == ArtworkSource::None {
                ArtworkSource::DiskCache
            } else {
                meta.source
            };
            return Ok((bytes, src));
        }
    }

    // 3. iTunes HD Search API (up to 1600x1600)
    if let Some(bytes) = lookup_itunes_hd(agent, &req.artist, &req.title, &req.album) {
        write_disk_cache(
            cache_dir,
            &hash,
            &bytes,
            &CachedMeta {
                source: ArtworkSource::ItunesHd,
                orig_width: 1600,
                orig_height: 1600,
            },
        );
        return Ok((bytes, ArtworkSource::ItunesHd));
    }

    // 4. Deezer HD API Fallback (1000x1000)
    if let Some(bytes) = lookup_deezer_hd(agent, &req.artist, &req.title) {
        write_disk_cache(
            cache_dir,
            &hash,
            &bytes,
            &CachedMeta {
                source: ArtworkSource::DeezerHd,
                orig_width: 1000,
                orig_height: 1000,
            },
        );
        return Ok((bytes, ArtworkSource::DeezerHd));
    }

    // 5. Fallback to Windows SMTC thumbnail or small embedded file art
    if let Some(ref thumb) = req.smtc_thumbnail {
        if !thumb.is_empty() {
            return Ok((thumb.as_ref().clone(), ArtworkSource::WindowsSmtc));
        }
    }
    if let Some(bytes) = small_embedded {
        return Ok((bytes, ArtworkSource::EmbeddedFile));
    }

    Err("Kein Album-Cover gefunden (weder lokal noch online)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageBuffer, Rgba};

    #[test]
    fn clean_query_strips_youtube_topic_and_video_suffixes() {
        assert_eq!(
            clean_search_query("Daft Punk - Topic"),
            "Daft Punk"
        );
        assert_eq!(
            clean_search_query("No Time To Die (Official Music Video) feat. Orchestra"),
            "No Time To Die"
        );
    }

    #[test]
    fn upgrade_itunes_url_scales_100x100_to_1600x1600() {
        let raw = "https://is1-ssl.mzstatic.com/image/thumb/Music125/v4/aa/bb/cc/source/100x100bb.jpg";
        assert_eq!(
            upgrade_itunes_artwork_url(raw, 1600),
            "https://is1-ssl.mzstatic.com/image/thumb/Music125/v4/aa/bb/cc/source/1600x1600bb.jpg"
        );
    }

    #[test]
    fn process_artwork_generates_sharp_blur_and_vibrant_palette() {
        let mut img: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(128, 128);
        for (x, y, px) in img.enumerate_pixels_mut() {
            if x < 64 && y < 64 {
                *px = Rgba([240, 60, 20, 255]); // vivid orange-red
            } else if x >= 64 {
                *px = Rgba([20, 210, 240, 255]); // cyan
            } else {
                *px = Rgba([40, 230, 120, 255]); // emerald
            }
        }
        let mut png_bytes = Vec::new();
        DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png_bytes), ImageFormat::Png)
            .unwrap();

        let (decoded, preview) = process_artwork_bytes(
            &png_bytes,
            1,
            "artist|track".to_string(),
            "Track".to_string(),
            "Artist".to_string(),
            ArtworkSource::ItunesHd,
        )
        .expect("artwork decoding must succeed");

        assert_eq!(decoded.width, 128);
        assert_eq!(decoded.height, 128);
        assert_eq!(decoded.rgba.len(), 128 * 128 * 4);
        assert_eq!(decoded.blur_rgba.len(), 128 * 128 * 4);
        assert!(preview.starts_with("data:image/jpeg;base64,"));
        // Extracted primary should be strongly chromatic (max - min > 100)
        let p = decoded.palette.primary;
        let spread = p.r.max(p.g).max(p.b) - p.r.min(p.g).min(p.b);
        assert!(spread > 100, "expected vivid primary color, got {:?}", p);
    }
}
