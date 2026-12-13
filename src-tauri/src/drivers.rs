use crate::devices::{DeviceKind, OpenRgbControllerInfo, OpenRgbZoneInfo, StageDevice};
use crate::govee::{build_dreamview_json, send_power, send_streaming_mode};
use crate::state::Rgb;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Unified output interface implemented by every supported lighting protocol.
pub trait OutputDriver: Send {
    fn connect(&mut self) -> Result<(), String>;
    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String>;
    fn disconnect(&mut self);
    fn needs_keepalive(&self) -> bool {
        false
    }
}

pub fn create_driver(device: &StageDevice) -> Box<dyn OutputDriver> {
    match device.kind {
        DeviceKind::GoveeDreamView => Box::new(GoveeDreamViewDriver::new(
            device.host.clone(),
            device.port,
            device.blend_segments,
        )),
        DeviceKind::GoveeSingle => Box::new(GoveeSingleDriver::new(
            device.host.clone(),
            device.port,
        )),
        DeviceKind::WledDdp => Box::new(WledDdpDriver::new(device.host.clone(), device.port)),
        DeviceKind::OpenRgb => Box::new(OpenRgbDriver::new(
            device.host.clone(),
            device.port,
            device.openrgb_device_index,
            device.openrgb_zone_index,
        )),
        DeviceKind::ArtNet => Box::new(ArtNetDriver::new(
            device.host.clone(),
            device.port,
            device.artnet_universe,
            device.artnet_start_channel,
        )),
        DeviceKind::WizUdp => Box::new(WizUdpDriver::new(device.host.clone(), device.port)),
    }
}

fn resolve_target(host: &str, port: u16) -> Result<SocketAddr, String> {
    let trimmed = host.trim();
    if trimmed.is_empty() {
        return Err("Keine Ziel-IP / Hostname angegeben".to_string());
    }
    if let Ok(ip) = trimmed.parse::<Ipv4Addr>() {
        return Ok(SocketAddr::V4(SocketAddrV4::new(ip, port)));
    }
    let addrs = (trimmed, port)
        .to_socket_addrs()
        .map_err(|e| format!("Host '{}' nicht auflösbar: {}", trimmed, e))?;
    let mut fallback = None;
    for a in addrs {
        if a.is_ipv4() {
            return Ok(a);
        }
        if fallback.is_none() {
            fallback = Some(a);
        }
    }
    fallback.ok_or_else(|| format!("Keine Adresse für '{}' gefunden", trimmed))
}

fn bind_udp_sender() -> Result<UdpSocket, String> {
    let sock = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))
        .map_err(|e| format!("UDP-Socket Fehler: {}", e))?;
    let _ = sock.set_nonblocking(true);
    Ok(sock)
}

/// Sends a UDP datagram while tolerating transient `WouldBlock`/`Interrupted` bursts
/// without needlessly tearing down the driver or disabling Govee streaming mode.
fn udp_send_tolerant(
    sock: &UdpSocket,
    data: &[u8],
    addr: SocketAddr,
    label: &str,
) -> Result<usize, String> {
    match sock.send_to(data, addr) {
        Ok(n) => Ok(n),
        Err(ref e)
            if matches!(
                e.kind(),
                ErrorKind::WouldBlock | ErrorKind::Interrupted
            ) =>
        {
            Ok(0)
        }
        Err(e) => Err(format!("{} Fehler: {}", label, e)),
    }
}

fn average_rgb(zones: &[Rgb]) -> Rgb {
    if zones.is_empty() {
        return Rgb::BLACK;
    }
    let mut r = 0u32;
    let mut g = 0u32;
    let mut b = 0u32;
    for z in zones {
        r += z.r as u32;
        g += z.g as u32;
        b += z.b as u32;
    }
    let n = zones.len() as u32;
    Rgb::new((r / n) as u8, (g / n) as u8, (b / n) as u8)
}

/// Linearly resamples `zones` onto `target_len` LEDs so any strip/keyboard/fan maps smoothly.
pub fn resample_zones(zones: &[Rgb], target_len: usize) -> Vec<Rgb> {
    if target_len == 0 {
        return Vec::new();
    }
    if zones.is_empty() {
        return vec![Rgb::BLACK; target_len];
    }
    if zones.len() == target_len {
        return zones.to_vec();
    }
    if zones.len() == 1 {
        return vec![zones[0]; target_len];
    }
    if target_len == 1 {
        return vec![average_rgb(zones)];
    }
    let max_src = (zones.len() - 1) as f32;
    let max_dst = (target_len - 1) as f32;
    (0..target_len)
        .map(|i| {
            let pos = (i as f32 / max_dst) * max_src;
            let lo = (pos.floor() as usize).min(zones.len() - 1);
            let hi = (lo + 1).min(zones.len() - 1);
            let frac = pos - lo as f32;
            zones[lo].lerp(zones[hi], frac)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 1. Govee DreamView Multi-Zone Driver (UDP 4003, 0xB0)
// ---------------------------------------------------------------------------

pub struct GoveeDreamViewDriver {
    host: String,
    port: u16,
    blend: bool,
    socket: Option<UdpSocket>,
    target: Option<SocketAddr>,
}

impl GoveeDreamViewDriver {
    pub fn new(host: String, port: u16, blend: bool) -> Self {
        Self {
            host,
            port,
            blend,
            socket: None,
            target: None,
        }
    }
}

impl OutputDriver for GoveeDreamViewDriver {
    fn connect(&mut self) -> Result<(), String> {
        let addr = resolve_target(&self.host, self.port)?;
        let sock = bind_udp_sender()?;
        let _ = send_power(&sock, addr, true);
        let _ = send_streaming_mode(&sock, addr, true);
        self.socket = Some(sock);
        self.target = Some(addr);
        Ok(())
    }

    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String> {
        let sock = self.socket.as_ref().ok_or("Nicht verbunden")?;
        let addr = self.target.ok_or("Kein Ziel")?;
        let payload = build_dreamview_json(zones, self.blend);
        udp_send_tolerant(sock, payload.as_bytes(), addr, "Govee UDP")
    }

    fn disconnect(&mut self) {
        if let (Some(sock), Some(addr)) = (self.socket.as_ref(), self.target) {
            let _ = send_streaming_mode(sock, addr, false);
        }
        self.socket = None;
        self.target = None;
    }

    fn needs_keepalive(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// 2. Govee Single-Zone LAN Driver (UDP 4003, power + colorwc + brightness JSON)
// ---------------------------------------------------------------------------

pub struct GoveeSingleDriver {
    host: String,
    port: u16,
    socket: Option<UdpSocket>,
    target: Option<SocketAddr>,
    is_powered_on: bool,
    last_brightness: Option<u8>,
    last_color: Option<Rgb>,
}

impl GoveeSingleDriver {
    pub fn new(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            socket: None,
            target: None,
            is_powered_on: false,
            last_brightness: None,
            last_color: None,
        }
    }
}

pub fn build_govee_single_color_json(rgb: Rgb) -> String {
    format!(
        r#"{{"msg":{{"cmd":"colorwc","data":{{"color":{{"r":{},"g":{},"b":{}}},"colorTemInKelvin":0}}}}}}"#,
        rgb.r, rgb.g, rgb.b
    )
}

pub fn build_govee_brightness_json(pct: u8) -> String {
    format!(
        r#"{{"msg":{{"cmd":"brightness","data":{{"value":{}}}}}}}"#,
        pct.clamp(1, 100)
    )
}

impl OutputDriver for GoveeSingleDriver {
    fn connect(&mut self) -> Result<(), String> {
        let addr = resolve_target(&self.host, self.port)?;
        let sock = bind_udp_sender()?;
        let _ = send_power(&sock, addr, true);
        self.socket = Some(sock);
        self.target = Some(addr);
        self.is_powered_on = true;
        self.last_brightness = None;
        self.last_color = None;
        Ok(())
    }

    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String> {
        let sock = self.socket.as_ref().ok_or("Nicht verbunden")?;
        let addr = self.target.ok_or("Kein Ziel")?;
        let avg = average_rgb(zones);
        let peak = avg.r.max(avg.g).max(avg.b);

        // True Blackout/Off support for single-zone Govee bulbs
        if peak < 4 {
            if self.is_powered_on {
                self.is_powered_on = false;
                self.last_brightness = None;
                self.last_color = None;
                let off_payload = r#"{"msg":{"cmd":"turn","data":{"value":0}}}"#;
                return udp_send_tolerant(sock, off_payload.as_bytes(), addr, "Govee Power");
            }
            return Ok(0);
        }

        let mut total_bytes = 0usize;
        let mut just_powered_on = false;
        if !self.is_powered_on {
            let on_payload = r#"{"msg":{"cmd":"turn","data":{"value":1}}}"#;
            total_bytes += udp_send_tolerant(sock, on_payload.as_bytes(), addr, "Govee Power")?;
            self.is_powered_on = true;
            just_powered_on = true;
        }

        let target_bri = ((peak as f32 / 255.0) * 100.0).round().clamp(1.0, 100.0) as u8;
        let bri_changed = match self.last_brightness {
            None => true,
            Some(prev) => {
                prev != target_bri
                    && (prev.abs_diff(target_bri) >= 3 || target_bri == 1 || target_bri == 100)
            }
        };

        let scale = 255.0 / peak as f32;
        let color_rgb = Rgb::new(
            (avg.r as f32 * scale).round().clamp(0.0, 255.0) as u8,
            (avg.g as f32 * scale).round().clamp(0.0, 255.0) as u8,
            (avg.b as f32 * scale).round().clamp(0.0, 255.0) as u8,
        );
        let color_changed = just_powered_on || self.last_color != Some(color_rgb);

        if bri_changed {
            let bri_json = build_govee_brightness_json(target_bri);
            total_bytes +=
                udp_send_tolerant(sock, bri_json.as_bytes(), addr, "Govee Brightness")?;
            self.last_brightness = Some(target_bri);
        }

        if color_changed {
            let col_json = build_govee_single_color_json(color_rgb);
            total_bytes += udp_send_tolerant(sock, col_json.as_bytes(), addr, "Govee Color")?;
            self.last_color = Some(color_rgb);
        }

        Ok(total_bytes)
    }

    fn disconnect(&mut self) {
        self.socket = None;
        self.target = None;
        self.is_powered_on = false;
        self.last_brightness = None;
        self.last_color = None;
    }
}

// ---------------------------------------------------------------------------
// 3. WLED / ESP32 DDP Driver (UDP 4048 — Ultra-Low-Latency, Multi-Packet)
// ---------------------------------------------------------------------------

const DDP_MAX_LEDS_PER_PACKET: usize = 480; // 1440 bytes payload -> safe under 1500B MTU
const DDP_TYPE_RGB24: u8 = 0x0B; // [C=0][R=0][TTT=001 RGB][SSS=011 8-bit]

pub struct WledDdpDriver {
    host: String,
    port: u16,
    socket: Option<UdpSocket>,
    target: Option<SocketAddr>,
    seq: u8,
}

impl WledDdpDriver {
    pub fn new(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            socket: None,
            target: None,
            seq: 1,
        }
    }
}

/// Builds 1 or more DDP v1 packets (`10-byte header + RGB bytes`) for the given LED zones.
pub fn build_ddp_packets(zones: &[Rgb], seq: &mut u8) -> Vec<Vec<u8>> {
    if zones.is_empty() {
        return Vec::new();
    }
    let total_chunks = zones.len().div_ceil(DDP_MAX_LEDS_PER_PACKET);
    let mut packets = Vec::with_capacity(total_chunks);
    for (chunk_idx, chunk) in zones.chunks(DDP_MAX_LEDS_PER_PACKET).enumerate() {
        let is_last = chunk_idx + 1 == total_chunks;
        let flags: u8 = if is_last { 0x41 } else { 0x40 }; // VER1 (0x40) | PUSH (0x01 on final chunk)
        let cur_seq = *seq;
        *seq = if *seq >= 15 { 1 } else { *seq + 1 };

        let byte_offset = (chunk_idx * DDP_MAX_LEDS_PER_PACKET * 3) as u32;
        let data_len = (chunk.len() * 3) as u16;

        let mut pkt = Vec::with_capacity(10 + data_len as usize);
        pkt.push(flags);
        pkt.push(cur_seq & 0x0F);
        pkt.push(DDP_TYPE_RGB24);
        pkt.push(0x01); // default output ID
        pkt.extend_from_slice(&byte_offset.to_be_bytes());
        pkt.extend_from_slice(&data_len.to_be_bytes());
        for rgb in chunk {
            pkt.push(rgb.r);
            pkt.push(rgb.g);
            pkt.push(rgb.b);
        }
        packets.push(pkt);
    }
    packets
}

impl OutputDriver for WledDdpDriver {
    fn connect(&mut self) -> Result<(), String> {
        let addr = resolve_target(&self.host, self.port)?;
        let sock = bind_udp_sender()?;
        self.socket = Some(sock);
        self.target = Some(addr);
        self.seq = 1;
        Ok(())
    }

    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String> {
        let sock = self.socket.as_ref().ok_or("Nicht verbunden")?;
        let addr = self.target.ok_or("Kein Ziel")?;
        let packets = build_ddp_packets(zones, &mut self.seq);
        let mut total = 0usize;
        for pkt in packets {
            total += udp_send_tolerant(sock, &pkt, addr, "WLED DDP")?;
        }
        Ok(total)
    }

    fn disconnect(&mut self) {
        self.socket = None;
        self.target = None;
    }
}

// ---------------------------------------------------------------------------
// 4. Art-Net 4 DMX512 Driver (UDP 6454 — Shared Universe Buffer, Zero Clobbering)
// ---------------------------------------------------------------------------

struct ArtNetUniverseState {
    dmx: [u8; 512],
    max_channel_end: usize,
    seq: u8,
}

impl Default for ArtNetUniverseState {
    fn default() -> Self {
        Self {
            dmx: [0u8; 512],
            max_channel_end: 2,
            seq: 1,
        }
    }
}

fn artnet_universe_hub() -> &'static Mutex<HashMap<(SocketAddr, u16), ArtNetUniverseState>> {
    static HUB: OnceLock<Mutex<HashMap<(SocketAddr, u16), ArtNetUniverseState>>> = OnceLock::new();
    HUB.get_or_init(|| Mutex::new(HashMap::new()))
}

pub struct ArtNetDriver {
    host: String,
    port: u16,
    universe: u16,
    start_channel: u16,
    socket: Option<UdpSocket>,
    target: Option<SocketAddr>,
    last_written_len: usize,
}

impl ArtNetDriver {
    pub fn new(host: String, port: u16, universe: u16, start_channel: u16) -> Self {
        Self {
            host,
            port,
            universe: universe.min(32767),
            start_channel: start_channel.clamp(1, 510),
            socket: None,
            target: None,
            last_written_len: 0,
        }
    }
}

/// Builds an Art-Net 4 `ArtDmx` packet (OpCode `0x5000`) from a DMX512 slice.
pub fn build_artnet_dmx_packet(dmx_slice: &[u8], universe: u16, seq: u8) -> Vec<u8> {
    let mut dmx_len = dmx_slice.len().clamp(2, 512);
    if dmx_len % 2 == 1 {
        dmx_len = (dmx_len + 1).min(512);
    }

    let mut pkt = Vec::with_capacity(18 + dmx_len);
    pkt.extend_from_slice(b"Art-Net\0");
    pkt.extend_from_slice(&0x5000u16.to_le_bytes()); // OpDmx
    pkt.extend_from_slice(&14u16.to_be_bytes()); // ProtVer 14
    pkt.push(seq.max(1)); // Sequence 1..=255
    pkt.push(0); // Physical port
    pkt.extend_from_slice(&universe.to_le_bytes());
    pkt.extend_from_slice(&(dmx_len as u16).to_be_bytes());
    let copy_n = dmx_slice.len().min(dmx_len);
    pkt.extend_from_slice(&dmx_slice[..copy_n]);
    if copy_n < dmx_len {
        pkt.resize(18 + dmx_len, 0);
    }
    pkt
}

/// Writes `zones` into a 512-byte DMX universe buffer starting at 1-based `start_channel`
/// without clobbering any channels outside this fixture's footprint.
fn write_zones_into_universe(
    dmx: &mut [u8; 512],
    start_channel: u16,
    zones: &[Rgb],
) -> usize {
    let start_idx = (start_channel.clamp(1, 510) - 1) as usize;
    let mut written_end = start_idx;
    for (i, rgb) in zones.iter().enumerate() {
        let base = start_idx + i * 3;
        if base + 2 < 512 {
            dmx[base] = rgb.r;
            dmx[base + 1] = rgb.g;
            dmx[base + 2] = rgb.b;
            written_end = base + 3;
        } else {
            break;
        }
    }
    written_end
}

/// Convenience helper for building a standalone Art-Net packet for a single fixture.
#[cfg(test)]
pub fn build_artnet_packet(
    zones: &[Rgb],
    universe: u16,
    start_channel: u16,
    seq: u8,
) -> Vec<u8> {
    let mut dmx = [0u8; 512];
    let end = write_zones_into_universe(&mut dmx, start_channel, zones).max(2);
    build_artnet_dmx_packet(&dmx[..end], universe, seq)
}

impl OutputDriver for ArtNetDriver {
    fn connect(&mut self) -> Result<(), String> {
        let addr = resolve_target(&self.host, self.port)?;
        let sock = bind_udp_sender()?;
        let _ = sock.set_broadcast(true);
        self.socket = Some(sock);
        self.target = Some(addr);
        self.last_written_len = 0;
        Ok(())
    }

    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String> {
        let sock = self.socket.as_ref().ok_or("Nicht verbunden")?;
        let addr = self.target.ok_or("Kein Ziel")?;

        let pkt = {
            let mut hub = artnet_universe_hub()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let entry = hub.entry((addr, self.universe)).or_default();
            let end = write_zones_into_universe(&mut entry.dmx, self.start_channel, zones);
            self.last_written_len = end.saturating_sub((self.start_channel.clamp(1, 510) - 1) as usize);
            entry.max_channel_end = entry.max_channel_end.max(end).max(2).min(512);
            let seq = entry.seq;
            entry.seq = if entry.seq == 255 { 1 } else { entry.seq + 1 };
            build_artnet_dmx_packet(&entry.dmx[..entry.max_channel_end], self.universe, seq)
        };

        udp_send_tolerant(sock, &pkt, addr, "Art-Net UDP")
    }

    fn disconnect(&mut self) {
        if let Some(addr) = self.target {
            if self.last_written_len > 0 {
                let mut hub = artnet_universe_hub()
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = hub.get_mut(&(addr, self.universe)) {
                    let start = (self.start_channel.clamp(1, 510) - 1) as usize;
                    let end = (start + self.last_written_len).min(512);
                    for slot in &mut entry.dmx[start..end] {
                        *slot = 0;
                    }
                    if let Some(sock) = self.socket.as_ref() {
                        let pkt = build_artnet_dmx_packet(
                            &entry.dmx[..entry.max_channel_end],
                            self.universe,
                            entry.seq,
                        );
                        let _ = udp_send_tolerant(sock, &pkt, addr, "Art-Net UDP");
                    }
                }
            }
        }
        self.socket = None;
        self.target = None;
        self.last_written_len = 0;
    }

    fn needs_keepalive(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// 5. WiZ Local UDP Driver (Port 38899 — Smart Bulbs & WiZ Strips)
// ---------------------------------------------------------------------------

pub struct WizUdpDriver {
    host: String,
    port: u16,
    socket: Option<UdpSocket>,
    target: Option<SocketAddr>,
}

impl WizUdpDriver {
    pub fn new(host: String, port: u16) -> Self {
        Self {
            host,
            port,
            socket: None,
            target: None,
        }
    }
}

pub fn build_wiz_pilot_json(rgb: Rgb) -> String {
    let peak = rgb.r.max(rgb.g).max(rgb.b);
    // Only power off on true black (0) so low master dimmer values stay smoothly lit
    if peak == 0 {
        return r#"{"method":"setPilot","params":{"state":false}}"#.to_string();
    }
    let dimming = ((peak as f32 / 255.0) * 100.0).round().clamp(10.0, 100.0) as u8;
    let scale = 255.0 / peak as f32;
    let nr = (rgb.r as f32 * scale).round().clamp(0.0, 255.0) as u8;
    let ng = (rgb.g as f32 * scale).round().clamp(0.0, 255.0) as u8;
    let nb = (rgb.b as f32 * scale).round().clamp(0.0, 255.0) as u8;
    format!(
        r#"{{"method":"setPilot","params":{{"state":true,"r":{},"g":{},"b":{},"dimming":{}}}}}"#,
        nr, ng, nb, dimming
    )
}

impl OutputDriver for WizUdpDriver {
    fn connect(&mut self) -> Result<(), String> {
        let addr = resolve_target(&self.host, self.port)?;
        let sock = bind_udp_sender()?;
        self.socket = Some(sock);
        self.target = Some(addr);
        Ok(())
    }

    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String> {
        let sock = self.socket.as_ref().ok_or("Nicht verbunden")?;
        let addr = self.target.ok_or("Kein Ziel")?;
        let avg = average_rgb(zones);
        let payload = build_wiz_pilot_json(avg);
        udp_send_tolerant(sock, payload.as_bytes(), addr, "WiZ UDP")
    }

    fn disconnect(&mut self) {
        self.socket = None;
        self.target = None;
    }
}

// ---------------------------------------------------------------------------
// 6. OpenRGB SDK Binary Client (TCP 127.0.0.1:6742 — Keyboards, RAM, Fans, Mice)
// ---------------------------------------------------------------------------

const ORGB_MAGIC: &[u8; 4] = b"ORGB";
const ORGB_PKT_REQ_CTRL_COUNT: u32 = 0;
const ORGB_PKT_REQ_CTRL_DATA: u32 = 1;
const ORGB_PKT_REQ_PROTO_VER: u32 = 40;
const ORGB_PKT_SET_CLIENT_NAME: u32 = 50;
const ORGB_PKT_DEVICE_LIST_UPDATED: u32 = 100;
const ORGB_PKT_UPDATE_LEDS: u32 = 1050;
const ORGB_PKT_UPDATE_ZONE_LEDS: u32 = 1051;
const ORGB_PKT_SET_CUSTOM_MODE: u32 = 1100;
const ORGB_MAX_PACKET_BYTES: usize = 2 * 1024 * 1024;

struct ByteReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> ByteReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos.saturating_add(n) > self.data.len() {
            return Err("OpenRGB Paket unerwartet abgeschnitten".to_string());
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_u16(&mut self) -> Result<u16, String> {
        let b = self.read_bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self) -> Result<i32, String> {
        let b = self.read_bytes(4)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_string(&mut self) -> Result<String, String> {
        let len = self.read_u16()? as usize;
        let raw = self.read_bytes(len)?;
        let trimmed = raw.strip_suffix(&[0]).unwrap_or(raw);
        Ok(String::from_utf8_lossy(trimmed).to_string())
    }

    fn skip(&mut self, n: usize) -> Result<(), String> {
        let _ = self.read_bytes(n)?;
        Ok(())
    }
}

/// Coalesces 16-byte OpenRGB header + payload into a single TCP write (avoids double-segment overhead).
fn orgb_write_packet(
    stream: &mut TcpStream,
    dev_idx: u32,
    pkt_id: u32,
    payload: &[u8],
) -> Result<usize, String> {
    let mut frame = Vec::with_capacity(16 + payload.len());
    frame.extend_from_slice(ORGB_MAGIC);
    frame.extend_from_slice(&dev_idx.to_le_bytes());
    frame.extend_from_slice(&pkt_id.to_le_bytes());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    stream
        .write_all(&frame)
        .map_err(|e| format!("OpenRGB Write Fehler: {}", e))?;
    Ok(frame.len())
}

fn orgb_read_packet(stream: &mut TcpStream) -> Result<(u32, u32, Vec<u8>), String> {
    let mut header = [0u8; 16];
    stream
        .read_exact(&mut header)
        .map_err(|e| format!("OpenRGB Read Header: {}", e))?;
    if &header[0..4] != ORGB_MAGIC {
        return Err("Ungültiges OpenRGB Header-Magic".to_string());
    }
    let dev_idx = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let pkt_id = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let data_len = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    if data_len > ORGB_MAX_PACKET_BYTES {
        return Err(format!("OpenRGB Paket zu groß ({} Bytes)", data_len));
    }
    let mut buf = vec![0u8; data_len];
    if data_len > 0 {
        stream
            .read_exact(&mut buf)
            .map_err(|e| format!("OpenRGB Read Payload: {}", e))?;
    }
    Ok((dev_idx, pkt_id, buf))
}

/// Reads until `expected_pkt_id` arrives, cleanly absorbing unsolicited `DEVICE_LIST_UPDATED` (100)
/// server notifications so the TCP stream never desynchronizes.
fn orgb_read_expected(
    stream: &mut TcpStream,
    expected_pkt_id: u32,
    list_updated_flag: &mut bool,
) -> Result<(u32, Vec<u8>), String> {
    for _ in 0..8 {
        let (dev_idx, pkt_id, data) = orgb_read_packet(stream)?;
        if pkt_id == expected_pkt_id {
            return Ok((dev_idx, data));
        }
        if pkt_id == ORGB_PKT_DEVICE_LIST_UPDATED {
            *list_updated_flag = true;
            continue;
        }
        return Err(format!(
            "Unerwartete OpenRGB Antwort (erwartet {}, erhalten {})",
            expected_pkt_id, pkt_id
        ));
    }
    Err("OpenRGB Handshake abgebrochen (zu viele asynchrone Updates)".to_string())
}

fn orgb_device_type_name(t: i32) -> &'static str {
    match t {
        0 => "Mainboard",
        1 => "RAM",
        2 => "GPU",
        3 => "Kühler",
        4 => "LED-Streifen",
        5 => "Tastatur",
        6 => "Maus",
        7 => "Mauspad",
        8 => "Headset",
        9 => "Headset-Stand",
        10 => "Gamepad",
        11 => "Licht",
        12 => "Lautsprecher",
        13 => "Virtuell",
        _ => "RGB-Gerät",
    }
}

/// Parses an OpenRGB v0..v3 `REQUEST_CONTROLLER_DATA` payload to extract name, type, LED count & Direct mode.
fn parse_openrgb_controller_data(
    index: u32,
    proto_ver: u32,
    data: &[u8],
) -> Result<OpenRgbControllerInfo, String> {
    let mut r = ByteReader::new(data);
    let _data_size = r.read_u32()?;
    let device_type = r.read_i32()?;
    let name = r.read_string()?;
    if proto_ver >= 1 {
        let _vendor = r.read_string()?;
    }
    let _description = r.read_string()?;
    let _version = r.read_string()?;
    let _serial = r.read_string()?;
    let _location = r.read_string()?;

    let num_modes = r.read_u16()? as usize;
    let _active_mode = r.read_i32()?;
    let mut has_direct_mode = false;
    for _ in 0..num_modes {
        let mode_name = r.read_string()?;
        if mode_name.eq_ignore_ascii_case("direct") {
            has_direct_mode = true;
        }
        let _mode_value = r.read_i32()?;
        let _mode_flags = r.read_u32()?;
        let _speed_min = r.read_u32()?;
        let _speed_max = r.read_u32()?;
        if proto_ver >= 3 {
            let _bri_min = r.read_u32()?;
            let _bri_max = r.read_u32()?;
        }
        let _colors_min = r.read_u32()?;
        let _colors_max = r.read_u32()?;
        let _speed = r.read_u32()?;
        if proto_ver >= 3 {
            let _brightness = r.read_u32()?;
        }
        let _direction = r.read_u32()?;
        let _color_mode = r.read_u32()?;
        let num_colors = r.read_u16()? as usize;
        r.skip(num_colors * 4)?;
    }

    let num_zones = r.read_u16()? as usize;
    let mut zone_led_sum = 0usize;
    let mut zones = Vec::with_capacity(num_zones);
    for z_idx in 0..num_zones {
        let z_name = r.read_string()?;
        let _z_type = r.read_i32()?;
        let _z_min = r.read_u32()?;
        let _z_max = r.read_u32()?;
        let z_leds = r.read_u32()? as usize;
        zone_led_sum = zone_led_sum.saturating_add(z_leds);
        let matrix_len = r.read_u16()? as usize;
        r.skip(matrix_len)?;
        zones.push(OpenRgbZoneInfo {
            index: z_idx as u32,
            name: z_name,
            led_count: z_leds,
        });
    }

    let num_leds = r.read_u16()? as usize;
    let led_count = if num_leds > 0 { num_leds } else { zone_led_sum };

    Ok(OpenRgbControllerInfo {
        index,
        name,
        device_type: orgb_device_type_name(device_type).to_string(),
        led_count,
        has_direct_mode,
        zones,
    })
}

fn openrgb_connect_and_enumerate(
    host: &str,
    port: u16,
) -> Result<(TcpStream, u32, Vec<OpenRgbControllerInfo>), String> {
    let addr = resolve_target(host, port)?;
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(650))
        .map_err(|e| format!("OpenRGB SDK ({}) nicht erreichbar: {}", addr, e))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(Duration::from_millis(700)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

    // 1. Register client name
    let name_bytes = b"OpenStageRGB\0";
    orgb_write_packet(&mut stream, 0, ORGB_PKT_SET_CLIENT_NAME, name_bytes)?;

    // 2. Negotiate protocol version 3 (supported cleanly by OpenRGB 0.6..0.9+ without v4 segment drift)
    let client_ver: u32 = 3;
    let mut ignored_flag = false;
    orgb_write_packet(
        &mut stream,
        0,
        ORGB_PKT_REQ_PROTO_VER,
        &client_ver.to_le_bytes(),
    )?;
    let proto_ver = match orgb_read_expected(&mut stream, ORGB_PKT_REQ_PROTO_VER, &mut ignored_flag)
    {
        Ok((_, data)) if data.len() >= 4 => {
            u32::from_le_bytes([data[0], data[1], data[2], data[3]]).min(3)
        }
        Err(_) => 0,
        Ok(_) => 0,
    };

    // 3. Enumerate controllers (retry once cleanly if OpenRGB sent DEVICE_LIST_UPDATED mid-scan)
    for attempt in 0..2 {
        let mut list_changed = false;
        orgb_write_packet(&mut stream, 0, ORGB_PKT_REQ_CTRL_COUNT, &[])?;
        let (_, count_data) =
            orgb_read_expected(&mut stream, ORGB_PKT_REQ_CTRL_COUNT, &mut list_changed)?;
        if count_data.len() < 4 {
            return Err("OpenRGB Controller-Anzahl ungültig".to_string());
        }
        let count =
            u32::from_le_bytes([count_data[0], count_data[1], count_data[2], count_data[3]])
                .min(64);

        let mut controllers = Vec::with_capacity(count as usize);
        let mut last_parse_err: Option<String> = None;
        let ver_payload = proto_ver.to_le_bytes();

        for idx in 0..count {
            let req_payload: &[u8] = if proto_ver >= 1 { &ver_payload } else { &[] };
            orgb_write_packet(&mut stream, idx, ORGB_PKT_REQ_CTRL_DATA, req_payload)?;
            let (_, ctrl_data) =
                orgb_read_expected(&mut stream, ORGB_PKT_REQ_CTRL_DATA, &mut list_changed)?;
            match parse_openrgb_controller_data(idx, proto_ver, &ctrl_data) {
                Ok(info) => controllers.push(info),
                Err(e) => last_parse_err = Some(e),
            }
        }

        if list_changed && attempt == 0 {
            continue;
        }
        if count > 0 && controllers.is_empty() {
            return Err(last_parse_err
                .unwrap_or_else(|| "OpenRGB Controller-Daten nicht lesbar".to_string()));
        }
        return Ok((stream, proto_ver, controllers));
    }

    Err("OpenRGB Geräteliste instabil".to_string())
}

/// Scans a running local or LAN OpenRGB SDK server (`127.0.0.1:6742`) and returns all RGB controllers.
pub fn discover_openrgb_controllers(
    host: &str,
    port: u16,
) -> Result<Vec<OpenRgbControllerInfo>, String> {
    let (_, _, controllers) = openrgb_connect_and_enumerate(host, port)?;
    Ok(controllers)
}

/// Builds the binary payload for OpenRGB `NET_PACKET_ID_RGBCONTROLLER_UPDATELEDS (1050)`.
pub fn build_openrgb_update_leds_payload(leds: &[Rgb]) -> Vec<u8> {
    let count = leds.len().min(u16::MAX as usize);
    let total_size = (4 + 2 + count * 4) as u32;
    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    for rgb in leds.iter().take(count) {
        out.push(rgb.r);
        out.push(rgb.g);
        out.push(rgb.b);
        out.push(0);
    }
    out
}

/// Builds the binary payload for OpenRGB `NET_PACKET_ID_RGBCONTROLLER_UPDATEZONELEDS (1051)`.
pub fn build_openrgb_update_zone_leds_payload(zone_idx: u32, leds: &[Rgb]) -> Vec<u8> {
    let count = leds.len().min(u16::MAX as usize);
    let total_size = (4 + 4 + 2 + count * 4) as u32;
    let mut out = Vec::with_capacity(total_size as usize);
    out.extend_from_slice(&total_size.to_le_bytes());
    out.extend_from_slice(&zone_idx.to_le_bytes());
    out.extend_from_slice(&(count as u16).to_le_bytes());
    for rgb in leds.iter().take(count) {
        out.push(rgb.r);
        out.push(rgb.g);
        out.push(rgb.b);
        out.push(0);
    }
    out
}

#[derive(Debug, Clone, Copy)]
enum OpenRgbTarget {
    WholeController {
        ctrl_idx: u32,
        led_count: usize,
    },
    SingleZone {
        ctrl_idx: u32,
        zone_idx: u32,
        led_count: usize,
    },
}

pub struct OpenRgbDriver {
    host: String,
    port: u16,
    device_index: Option<u32>,
    zone_index: Option<u32>,
    stream: Option<TcpStream>,
    targets: Vec<OpenRgbTarget>,
    frames_since_poll: u32,
}

impl OpenRgbDriver {
    pub fn new(
        host: String,
        port: u16,
        device_index: Option<u32>,
        zone_index: Option<u32>,
    ) -> Self {
        Self {
            host,
            port,
            device_index,
            zone_index,
            stream: None,
            targets: Vec::new(),
            frames_since_poll: 0,
        }
    }

    /// Non-blockingly checks if the OpenRGB server closed the connection or sent `DEVICE_LIST_UPDATED`.
    fn poll_server_events(stream: &mut TcpStream) -> Result<(), String> {
        let _ = stream.set_nonblocking(true);
        let mut probe = [0u8; 16];
        let res = match stream.peek(&mut probe) {
            Ok(0) => Err("OpenRGB Server hat Verbindung getrennt".to_string()),
            Ok(n) if n >= 12 && &probe[0..4] == ORGB_MAGIC => {
                let pkt_id = u32::from_le_bytes([probe[8], probe[9], probe[10], probe[11]]);
                if pkt_id == ORGB_PKT_DEVICE_LIST_UPDATED {
                    Err("OpenRGB Geräteliste aktualisiert — verbinde neu".to_string())
                } else {
                    // Drain unexpected packet so TCP receive buffer never fills
                    let _ = stream.set_nonblocking(false);
                    let _ = orgb_read_packet(stream);
                    Ok(())
                }
            }
            Ok(_) => Ok(()),
            Err(ref e) if e.kind() == ErrorKind::WouldBlock => Ok(()),
            Err(e) => Err(format!("OpenRGB Verbindung verloren: {}", e)),
        };
        let _ = stream.set_nonblocking(false);
        res
    }
}

impl OutputDriver for OpenRgbDriver {
    fn connect(&mut self) -> Result<(), String> {
        let (mut stream, _ver, controllers) = openrgb_connect_and_enumerate(&self.host, self.port)?;
        let selected: Vec<OpenRgbTarget> = match (self.device_index, self.zone_index) {
            (Some(c_idx), Some(z_idx)) => {
                let ctrl = controllers
                    .into_iter()
                    .find(|c| c.index == c_idx)
                    .ok_or_else(|| format!("OpenRGB Controller #{} nicht gefunden", c_idx))?;
                let zone = ctrl
                    .zones
                    .into_iter()
                    .find(|z| z.index == z_idx)
                    .ok_or_else(|| {
                        format!(
                            "OpenRGB Zone #{} auf '{}' nicht gefunden",
                            z_idx, ctrl.name
                        )
                    })?;
                if zone.led_count == 0 {
                    return Err(format!(
                        "OpenRGB Zone '{}' hat 0 LEDs — bitte in OpenRGB auf 'Resize' klicken",
                        zone.name
                    ));
                }
                vec![OpenRgbTarget::SingleZone {
                    ctrl_idx: c_idx,
                    zone_idx: z_idx,
                    led_count: zone.led_count,
                }]
            }
            (Some(idx), None) => {
                let ctrl = controllers
                    .into_iter()
                    .find(|c| c.index == idx)
                    .ok_or_else(|| format!("OpenRGB Controller #{} nicht gefunden", idx))?;
                if ctrl.led_count == 0 {
                    return Err(format!(
                        "OpenRGB Controller '{}' hat 0 LEDs — bitte in OpenRGB auf 'Resize' klicken",
                        ctrl.name
                    ));
                }
                vec![OpenRgbTarget::WholeController {
                    ctrl_idx: ctrl.index,
                    led_count: ctrl.led_count,
                }]
            }
            (None, _) => controllers
                .into_iter()
                .filter(|c| c.led_count > 0)
                .map(|c| OpenRgbTarget::WholeController {
                    ctrl_idx: c.index,
                    led_count: c.led_count,
                })
                .collect(),
        };

        if selected.is_empty() {
            return Err("Keine passenden OpenRGB-Controller gefunden (SDK-Server aktiv?)".to_string());
        }

        // Switch each targeted controller into Direct/Custom mode so live frames display immediately
        for target in &selected {
            let ctrl_idx = match *target {
                OpenRgbTarget::WholeController { ctrl_idx, .. }
                | OpenRgbTarget::SingleZone { ctrl_idx, .. } => ctrl_idx,
            };
            let _ = orgb_write_packet(&mut stream, ctrl_idx, ORGB_PKT_SET_CUSTOM_MODE, &[]);
        }

        self.targets = selected;
        self.stream = Some(stream);
        self.frames_since_poll = 0;
        Ok(())
    }

    fn send_frame(&mut self, zones: &[Rgb]) -> Result<usize, String> {
        let stream = self.stream.as_mut().ok_or("OpenRGB nicht verbunden")?;

        // Periodically check for server-side DEVICE_LIST_UPDATED or disconnect without stalling
        self.frames_since_poll = self.frames_since_poll.wrapping_add(1);
        if self.frames_since_poll % 20 == 0 {
            Self::poll_server_events(stream)?;
        }

        let mut total_bytes = 0usize;
        for &target in &self.targets {
            match target {
                OpenRgbTarget::WholeController {
                    ctrl_idx,
                    led_count,
                } => {
                    let mapped = resample_zones(zones, led_count);
                    let payload = build_openrgb_update_leds_payload(&mapped);
                    total_bytes +=
                        orgb_write_packet(stream, ctrl_idx, ORGB_PKT_UPDATE_LEDS, &payload)?;
                }
                OpenRgbTarget::SingleZone {
                    ctrl_idx,
                    zone_idx,
                    led_count,
                } => {
                    let mapped = resample_zones(zones, led_count);
                    let payload = build_openrgb_update_zone_leds_payload(zone_idx, &mapped);
                    total_bytes +=
                        orgb_write_packet(stream, ctrl_idx, ORGB_PKT_UPDATE_ZONE_LEDS, &payload)?;
                }
            }
        }
        Ok(total_bytes)
    }

    fn disconnect(&mut self) {
        self.stream = None;
        self.targets.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ddp_packets_split_cleanly_over_480_leds_with_rgb24_type() {
        let zones = vec![Rgb::new(10, 20, 30); 600];
        let mut seq = 1u8;
        let pkts = build_ddp_packets(&zones, &mut seq);
        assert_eq!(pkts.len(), 2);
        // Chunk 1: 480 LEDs, no PUSH flag (0x40), DDP_TYPE_RGB24 (0x0B), offset 0, len 1440
        assert_eq!(pkts[0][0], 0x40);
        assert_eq!(pkts[0][2], 0x0B);
        assert_eq!(pkts[0].len(), 10 + 480 * 3);
        assert_eq!(
            u32::from_be_bytes([pkts[0][4], pkts[0][5], pkts[0][6], pkts[0][7]]),
            0
        );
        // Chunk 2: 120 LEDs, PUSH flag (0x41), DDP_TYPE_RGB24 (0x0B), offset 1440, len 360
        assert_eq!(pkts[1][0], 0x41);
        assert_eq!(pkts[1][2], 0x0B);
        assert_eq!(pkts[1].len(), 10 + 120 * 3);
        assert_eq!(
            u32::from_be_bytes([pkts[1][4], pkts[1][5], pkts[1][6], pkts[1][7]]),
            1440
        );
    }

    #[test]
    fn artnet_packet_header_universe_and_dmx_channels() {
        let zones = vec![Rgb::new(255, 128, 64), Rgb::new(10, 20, 30)];
        let pkt = build_artnet_packet(&zones, 3, 5, 7);
        assert_eq!(&pkt[0..8], b"Art-Net\0");
        assert_eq!(u16::from_le_bytes([pkt[8], pkt[9]]), 0x5000);
        assert_eq!(u16::from_be_bytes([pkt[10], pkt[11]]), 14);
        assert_eq!(pkt[12], 7);
        assert_eq!(u16::from_le_bytes([pkt[14], pkt[15]]), 3);
        let dmx_len = u16::from_be_bytes([pkt[16], pkt[17]]) as usize;
        assert_eq!(dmx_len % 2, 0);
        assert_eq!(pkt.len(), 18 + dmx_len);
        // Start channel 5 -> 0-based index 4 -> packet offset 18 + 4
        assert_eq!(&pkt[22..25], &[255, 128, 64]);
        assert_eq!(&pkt[25..28], &[10, 20, 30]);
    }

    #[test]
    fn artnet_shared_universe_preserves_multiple_fixtures() {
        let mut dmx = [0u8; 512];
        let end1 = write_zones_into_universe(&mut dmx, 1, &[Rgb::new(255, 0, 0)]);
        let end2 = write_zones_into_universe(&mut dmx, 4, &[Rgb::new(0, 255, 0)]);
        let pkt = build_artnet_dmx_packet(&dmx[..end1.max(end2)], 0, 1);
        // Channels 1..3 preserved while channels 4..6 also written
        assert_eq!(&pkt[18..21], &[255, 0, 0]);
        assert_eq!(&pkt[21..24], &[0, 255, 0]);
    }

    #[test]
    fn wiz_pilot_turns_off_only_on_true_black_and_normalizes_color() {
        assert!(build_wiz_pilot_json(Rgb::BLACK).contains(r#""state":false"#));
        // Dim non-zero value stays lit (no strobe/dimmer blink-off)
        assert!(build_wiz_pilot_json(Rgb::new(0, 2, 0)).contains(r#""state":true"#));
        let json = build_wiz_pilot_json(Rgb::new(0, 64, 128));
        assert!(json.contains(r#""state":true"#));
        assert!(json.contains(r#""dimming":50"#));
        assert!(json.contains(r#""b":255"#));
    }

    #[test]
    fn openrgb_update_leds_payload_matches_sdk_wire_format() {
        let leds = vec![Rgb::new(255, 0, 128), Rgb::new(1, 2, 3)];
        let payload = build_openrgb_update_leds_payload(&leds);
        assert_eq!(payload.len(), 4 + 2 + 8);
        assert_eq!(
            u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]),
            14
        );
        assert_eq!(u16::from_le_bytes([payload[4], payload[5]]), 2);
        assert_eq!(&payload[6..10], &[255, 0, 128, 0]);
        assert_eq!(&payload[10..14], &[1, 2, 3, 0]);
    }

    #[test]
    fn openrgb_update_zone_leds_payload_matches_sdk_wire_format() {
        let leds = vec![Rgb::new(10, 20, 30), Rgb::new(255, 255, 255)];
        let payload = build_openrgb_update_zone_leds_payload(2, &leds);
        // data_size(4) + zone_idx(4) + count(2) + 2*4(8) = 18 bytes
        assert_eq!(payload.len(), 18);
        assert_eq!(
            u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]),
            18
        );
        assert_eq!(
            u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]),
            2
        );
        assert_eq!(u16::from_le_bytes([payload[8], payload[9]]), 2);
        assert_eq!(&payload[10..14], &[10, 20, 30, 0]);
        assert_eq!(&payload[14..18], &[255, 255, 255, 0]);
    }

    #[test]
    fn resample_zones_interpolates_smoothly() {
        let src = vec![Rgb::new(0, 0, 0), Rgb::new(200, 100, 50)];
        let dst = resample_zones(&src, 5);
        assert_eq!(dst.len(), 5);
        assert_eq!(dst[0], Rgb::new(0, 0, 0));
        assert_eq!(dst[2], Rgb::new(100, 50, 25));
        assert_eq!(dst[4], Rgb::new(200, 100, 50));
    }
}
