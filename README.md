# OpenStageRGB

> **Disclaimer — Mostly Vibecoded:**  
> This project was **mostly vibecoded** with AI assistance rather than hand-written from scratch by the repository owner. Code structure, shaders, DSP algorithms, and drivers were largely generated and iterated interactively with an AI coding assistant. Use at your own risk, review before running on critical setups, and feel free to fork or improve!

**OpenStageRGB** is a low-latency multi-protocol concert lighting console, real-time audio-reactive lightshow engine, timecode timeline studio, and hardware-accelerated multi-monitor Windows Live Wallpaper built with **Rust + Tauri v2**.

---

## Key Features

### Live Busking Console
- Real-time keyboard & touch/pointer concert pads (`SPACE` Blinder Flash, `F` Center-Out Drop, `S` Strobe, `B` / `Shift+B` Blackout, `A`/`D` Left/Right Hits, `W` Build-Up, `Q`/`E` Spatial Laser Sweeps, `R` Glitch Sparks, `0`–`6` Base Scenes, `C` Palette Cycle).
- Dedicated Rust render thread (`Condvar` instant wakeup) with per-device FPS caps, minimum packet spacing, duplicate frame suppression, and strobe anti-aliasing.

### Real-Time Audio-Reactive Auto-Show (Windows WASAPI Loopback)
- Captures system audio directly via **WASAPI Loopback** (no virtual audio cables required).
- Multi-band DSP separates **Sub/Kick (32–125 Hz)**, **Low-Mid/Riff**, **Snare**, and **Hi-Hat (> 4.5 kHz)** and estimates live **BPM**.
- Detects musical phases (**Silence**, **Chill**, **Groove**, **Build-Up**, **Drop**) including short pre-drop breath pauses, with 3 show styles (**Concert**, **Club**, **Ambient**) and **100% pure white full-stage impact flashes** on heavy bass drops.

### Timecode Timeline Studio & Media Auto-Sync
- Drag & drop **MP3 / FLAC / WAV / OGG / M4A** files to generate a 3-band waveform (`symphonia`) with automatic drop marker suggestions and built-in seekable audio playback (`rodio`) + A/B looping.
- Interactive multi-track Canvas timeline (scenes & cues, drag/resize, live `● REC` recording & overdub).
- **Windows Media Session (GSMTC) Auto-Sync:** Automatically detects tracks playing in browsers or desktop media players, fuzzy-matches saved shows, and provides per-song sync offset nudging (`[` / `]` in ±50 ms steps).

### Multi-Device 2D Room Stage & Concert Roles
- **6 native Rust protocol drivers:**
  - **Govee LAN Multi-Zone** (UDP 4003) & **Govee 1-Zone** (UDP 4003)
  - **WLED / ESP32 DDP** (UDP 4048)
  - **OpenRGB SDK** (TCP 6742 — including **per-zone targeting** via `UPDATE_ZONE_LEDS` so motherboard headers like `JRGB` / `JRAINBOW` / Onboard LEDs can be controlled as independent stage fixtures alongside keyboards, mice, fans, and RAM)
  - **Art-Net 4 DMX512** (UDP 6454 with shared-universe channel merging)
  - **WiZ LAN** (UDP 38899)
- **Interactive 2D Stage Map (Drag & Drop):** Sweeps and shockwaves travel physically across devices based on their room position.
- **Customizable Concert Roles:** 8 role presets (`LED-Bar / Main`, `Laser / Moving Beams`, `White Blinder`, `Strobe`, `Stage Wash`, `Accent`, `Left Wing`, `Right Wing`) with per-device sliders for motion style, speed, Sub/Snare/Hi-Hat/Drop/Boom reactivity, color mode, and *Big Moments Only* blinder gating.
- **Isolated Output Workers + Sync Delay (ms):** Each fixture runs on its own rate-limited worker with a delay ring buffer so fast USB/WLED fixtures can be aligned to the millisecond with Wi-Fi strips.

### Native Multi-Monitor Windows Live Wallpaper (Direct3D 11 GPU)
- Hardware-accelerated **Direct3D 11 + HLSL pixel shader** rendered at **native full desktop resolution** behind desktop icons (supports **Windows 10**, **Windows 11 23H2**, and **Windows 11 24H2+ Raised Desktop** with automatic GDI fallback).
- **True continuous multi-monitor spanning (no mirroring):** All displays form a single continuous virtual stage (`0% → 100%`) with per-monitor vertical normalization for mixed-resolution setups, monitor hotplug recovery, and clean desktop restoration on exit.
- **4 visual styles:** `Concert Arena`, `Neon Horizon`, `Aurora Ribbon`, and `Spectrum Beams`.
- **Fullscreen Auto-Pause:** Automatically pauses onto a pure black frame when fullscreen games or videos run.

### First-Run Companion Setup (OpenRGB & PawnIO)
- On first launch, an optional setup dialog lets Windows users install **OpenRGB** (`OpenRGB.OpenRGB`) and the signed **PawnIO** SMBus driver (`namazso.PawnIO`, required by modern OpenRGB versions for RAM RGB detection) in one click via `winget`, or open their official download pages directly.

---

## Keyboard Shortcuts

| Key | Action |
| --- | --- |
| `SPACE` | Blinder Flash (hold + decay) |
| `F` | Center-Out Drop Shockwave |
| `S` | Concert Strobe (hold) |
| `B` / `Shift+B` | Blackout (hold / latch) |
| `A` / `D` | Left / Right Punch |
| `W` | Build-Up Tension (hold) |
| `Q` / `E` | Spatial Laser Sweep Left / Right |
| `R` | Glitch Sparks (hold) |
| `0`–`6` | Base Scenes (`Off`, `Wave`, `Pulse`, `Laser`, `Horizon`, `Chase`, `Wash`) |
| `C` | Cycle Color Palette |
| `M` | Toggle Auto-Show (Audio-Reactive) |
| `P` | Play / Pause Local Audio |
| `[` / `]` | Media Sync Offset (`-50 ms` / `+50 ms`) |
| `Ctrl+S` | Save Active Show |

---

## Building & Running (Windows)

### Prerequisites
- [Rust toolchain](https://rustup.rs/) (MSVC target on Windows)
- Tauri v2 CLI (`cargo install tauri-cli`)
- Windows 10 or Windows 11 (WebView2 is preinstalled on Windows 11)

### Run in Development Mode
```powershell
cd src-tauri
cargo tauri dev
```

### Run Unit Tests
```powershell
cd src-tauri
cargo test --lib
```

### Build Release Binary
```powershell
cd src-tauri
cargo tauri build
```

---

## Third-Party Trademarks & Disclaimer

All third-party product names, protocols, and trademarks mentioned for technical compatibility (including Govee, OpenRGB, WLED, WiZ, Art-Net, PawnIO, Windows, Direct3D, etc.) belong to their respective owners. OpenStageRGB is an independent, unofficial open-source project and is not affiliated with or endorsed by any hardware or software vendor.

## License

MIT — see [LICENSE](LICENSE).
