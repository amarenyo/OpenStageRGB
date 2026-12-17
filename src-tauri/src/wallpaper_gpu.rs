//! Hardware-accelerated Direct3D 11 full-resolution HLSL wallpaper renderer (up to 5K 5120x2880).
//! Renders crisp, anti-aliased multi-monitor concert & album-cover visuals in < 1 ms on the GPU.

use crate::wallpaper::WallpaperQuality;

/// Computes the optimal GPU swap-chain / render dimensions up to native 5K (5120x2880)
/// while clamping extreme multi-5K outliers cleanly and preserving exact aspect ratio.
pub fn compute_gpu_render_dims(virt_w: i32, virt_h: i32, quality: WallpaperQuality) -> (u32, u32) {
    let w = virt_w.max(16) as f64;
    let h = virt_h.max(16) as f64;
    let max_axis = 8192.0_f64;
    let max_pixels = match quality {
        WallpaperQuality::Native => 8192.0 * 8192.0,
        WallpaperQuality::Auto => 15_500_000.0, // Preserves native 5K (5120x2880 = 14.75M px)
        WallpaperQuality::Balanced => 8_300_000.0, // Caps near 4K (3840x2160)
    };

    let mut scale = 1.0_f64;
    if w > max_axis {
        scale = scale.min(max_axis / w);
    }
    if h > max_axis {
        scale = scale.min(max_axis / h);
    }
    let area = (w * scale) * (h * scale);
    if area > max_pixels {
        scale *= (max_pixels / area).sqrt();
    }
    let rw = ((w * scale).round() as u32).clamp(16, 8192);
    let rh = ((h * scale).round() as u32).clamp(16, 8192);
    (rw, rh)
}

#[cfg(windows)]
mod d3d11_impl {
    use super::compute_gpu_render_dims;
    use crate::artwork::DecodedArtwork;
    use crate::auto_mode::{smooth_calm_factor, MusicalPhase};
    use crate::state::Rgb;
    use crate::wallpaper::{MonitorInfo, OledMotion, WallpaperConfig, WallpaperFrame};
    use std::ffi::c_void;
    use windows::core::{s, Interface};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::{
        ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
        D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_SRV_DIMENSION_TEXTURE2D,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDeviceAndSwapChain, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
        ID3D11PixelShader, ID3D11RenderTargetView, ID3D11SamplerState, ID3D11ShaderResourceView,
        ID3D11Texture2D, ID3D11VertexShader, D3D11_BIND_CONSTANT_BUFFER,
        D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BUFFER_DESC,
        D3D11_COMPARISON_NEVER, D3D11_CPU_ACCESS_WRITE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        D3D11_FILTER_ANISOTROPIC, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
        D3D11_RESOURCE_MISC_GENERATE_MIPS, D3D11_SAMPLER_DESC, D3D11_SDK_VERSION,
        D3D11_SHADER_RESOURCE_VIEW_DESC, D3D11_SUBRESOURCE_DATA, D3D11_TEX2D_SRV,
        D3D11_TEXTURE2D_DESC, D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT,
        D3D11_USAGE_DYNAMIC, D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_MODE_DESC, DXGI_RATIONAL,
        DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        IDXGISwapChain, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD,
        DXGI_USAGE_RENDER_TARGET_OUTPUT,
    };

    const MAX_MONITORS: usize = 8;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WallpaperConstants {
        stage_zones: [[f32; 4]; 64],
        mon_px: [[f32; 4]; MAX_MONITORS],    // (u0_px, u1_px, v0_px, v1_px)
        mon_stage: [[f32; 4]; MAX_MONITORS], // (u0_stage, u1_stage, v0_stage, v1_stage)
        mon_meta: [[f32; 4]; MAX_MONITORS],  // (phys_aspect, show_art, enabled, diag_norm)
        pal_pri: [f32; 4],
        pal_sec: [f32; 4],
        pal_acc: [f32; 4],
        levels: [f32; 4],       // sub, low_mid, snare, hat
        envs: [f32; 4],         // kick_env, snare_env, hat_env, flash_env
        timing: [f32; 4],       // continuous_phase, drop_rad, drop_env, boom_env
        params: [f32; 4],       // brightness, tension, laser_intensity, aspect
        beam_origins: [f32; 4], // 4 primary laser beam origins (gliding in OLED-safe mode)
        beam_slopes: [f32; 4],  // 4 primary laser beam slopes
        resolution: [f32; 4],   // rw, rh, 1/rw, 1/rh
        oled_drift: [f32; 4],   // drift_x, drift_y, sun_dx, grid_x_shift
        oled_grid: [f32; 4],    // col_shift, seg_shift, star_shift_x, star_shift_y
        oled_hi: [f32; 4],      // hi_beam_origin_1, hi_beam_origin_2, oled_fade, 0.0
        rave_params: [f32; 4],  // rave_intensity, kick_roll_env, kick_beat (0..3), 0.0
        art_params: [f32; 4],   // art_size, blur_intensity, beat_react, spin_speed
        art_meta: [f32; 4],     // has_art, art_aspect, cover_col_mix, fallback_style_id
        art_pal_pri: [f32; 4],
        art_pal_sec: [f32; 4],
        art_pal_acc: [f32; 4],
        flags: [u32; 4],        // style_id, blackout, monitor_count, (snare_parity & 1) | ((oled_safe) << 1)
    }

    const HLSL_SHADER: &str = r#"
Texture2D<float4> art_tex      : register(t0);
Texture2D<float4> art_blur_tex : register(t1);
SamplerState      art_samp     : register(s0);

cbuffer Params : register(b0) {
    float4 stage_zones[64];
    float4 mon_px[8];
    float4 mon_stage[8];
    float4 mon_meta[8];
    float4 pal_pri;
    float4 pal_sec;
    float4 pal_acc;
    float4 levels;       // x=sub, y=low_mid, z=snare, w=hat
    float4 envs;         // x=kick_e, y=snare_e, z=hat_e, w=flash_e
    float4 timing;       // x=t, y=drop_rad, z=drop_env, w=boom_env
    float4 params;       // x=bri, y=tension, z=laser_int, w=aspect
    float4 beam_origins; // 4 laser X origins
    float4 beam_slopes;  // 4 laser slopes
    float4 resolution;   // x=w, y=h, z=1/w, w=1/h
    float4 oled_drift;   // x=drift_x, y=drift_y, z=sun_dx, w=grid_x_shift
    float4 oled_grid;    // x=col_shift, y=seg_shift, z=star_shift_x, w=star_shift_y
    float4 oled_hi;      // x=hi_origin_1, y=hi_origin_2, z=oled_fade, w=unused
    float4 rave_params;  // x=rave_intensity, y=kick_roll_env, z=kick_beat (0..3), w=unused
    float4 art_params;   // x=art_size, y=blur_intensity, z=beat_react, w=spin_speed
    float4 art_meta;     // x=has_art, y=art_aspect, z=cover_col_mix, w=fallback_style_id
    float4 art_pal_pri;
    float4 art_pal_sec;
    float4 art_pal_acc;
    uint4  flags;        // x=style, y=blackout, z=mon_count, w=(snare_parity & 1) | ((oled_safe) << 1)
};

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut vs_main(uint id : SV_VertexID) {
    VSOut o;
    // Fullscreen triangle covering [-1..1] with UV [0..1] (top-left origin)
    float2 uv = float2((id << 1) & 2, id & 2);
    o.uv = uv;
    o.pos = float4(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0);
    return o;
}

float3 sample_stage(float u) {
    float pos = clamp(u, 0.0, 1.0) * 63.0;
    int i0 = (int)floor(pos);
    int i1 = min(i0 + 1, 63);
    float f = frac(pos);
    // Smoothstep interpolation avoids blocky 64-zone boundaries on ultra-wide setups
    f = f * f * (3.0 - 2.0 * f);
    return lerp(stage_zones[i0].rgb, stage_zones[i1].rgb, f);
}

float sq(float x) {
    return x * x;
}

// Crisp anti-aliased laser beam with volumetric bloom.
// In OLED-safe mode, the pinhole pivot sits off-screen above the bezel (v_beam = v + 0.14)
// and edges fade smoothly to true #000000 black so zero bright hotspots ever pin to the top edge!
float3 eval_laser_beam(float u, float v, float origin_x, float slope, float aspect, float intensity, float3 col, uint oled_safe) {
    float v_beam = (oled_safe != 0u) ? (v + 0.14) : v;
    // True perpendicular distance in aspect-corrected screen space so beams stay sharp at any angle!
    float dx = (u - (origin_x + slope * v_beam)) * aspect;
    float perp = abs(dx) / sqrt(1.0 + (slope * aspect) * (slope * aspect));

    // Pixel-sharp optical core + gentle volumetric widening downward
    float core_w = 0.0022 + v_beam * 0.0045;
    float bloom_w = 0.016 + v_beam * 0.048;

    float core = exp(-sq(perp / core_w));
    float inner = exp(-pow(perp / (core_w * 3.8), 1.65));
    float bloom = exp(-pow(perp / bloom_w, 1.35));

    float top_fade = saturate(1.12 - v * 0.42);
    float edge_fade = (oled_safe != 0u)
        ? (smoothstep(0.0, 0.08, v) * smoothstep(0.0, 0.05, 1.0 - v))
        : 1.0;
    // Subtle volumetric air haze ripple along the beam
    float air = 0.88 + 0.12 * sin(v * 18.0 - timing.x * 3.0 + origin_x * 20.0);

    float core_gain = (oled_safe != 0u) ? 0.62 : 0.92;
    float3 beam_rgb = col * (bloom * 0.34 + inner * 0.78) + float3(1.0, 1.0, 1.0) * (core * core_gain);
    return beam_rgb * top_fade * edge_fade * air * intensity;
}

float hash21(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float sd_rounded_box(float2 p, float2 b, float r) {
    float2 q = abs(p) - b + r;
    return min(max(q.x, q.y), 0.0) + length(max(q, 0.0)) - r;
}

float2 rot2d(float2 p, float a) {
    float s = sin(a);
    float c = cos(a);
    return float2(p.x * c - p.y * s, p.x * s + p.y * c);
}

float4 ps_main(VSOut inp) : SV_TARGET {
    uint parity = flags.w & 1u;
    uint oled_safe = (flags.w >> 1u) & 1u;
    float oled_fade = (oled_safe != 0u) ? saturate(oled_hi.z) : 1.0;

    if (flags.y != 0u || (oled_safe != 0u && oled_fade <= 0.001)) {
        return float4(0.0, 0.0, 0.0, 1.0);
    }

    float u_px = inp.uv.x;
    float v_px = inp.uv.y;

    // Resolve monitor pixel rect -> local monitor coords + continuous physical stage coords
    float u = u_px;
    float v = v_px;
    float mon_u = u_px;
    float mon_v = v_px;
    float mon_aspect = params.w;
    float show_art = 1.0;
    uint mon_count = min(flags.z, 8u);
    [unroll]
    for (uint mi = 0; mi < 8u; ++mi) {
        if (mi < mon_count) {
            float4 px = mon_px[mi];
            float4 meta = mon_meta[mi];
            if (meta.z > 0.5 && u_px >= px.x - 0.0005 && u_px <= px.y + 0.0005
                && v_px >= px.z - 0.0005 && v_px <= px.w + 0.0005) {
                float pw = max(px.y - px.x, 0.001);
                float ph = max(px.w - px.z, 0.001);
                mon_u = saturate((u_px - px.x) / pw);
                mon_v = saturate((v_px - px.z) / ph);
                float4 stg = mon_stage[mi];
                u = lerp(stg.x, stg.y, mon_u);
                v = mon_v;
                mon_aspect = max(meta.x, 0.5);
                show_art = meta.y;
                break;
            }
        }
    }

    float has_art = art_meta.x;
    float art_asp = max(art_meta.y, 0.25);
    bool use_art_palette = (art_meta.z > 0.5 && has_art > 0.5);

    float3 st = sample_stage(u);
    float3 pri = use_art_palette ? art_pal_pri.rgb : pal_pri.rgb;
    float3 sec = use_art_palette ? art_pal_sec.rgb : pal_sec.rgb;
    float3 acc = use_art_palette ? art_pal_acc.rgb : pal_acc.rgb;
    if (use_art_palette) {
        st = lerp(st, lerp(pri, sec, u), 0.72);
    }

    float sub = levels.x;
    float low_mid = levels.y;
    float snare = levels.z;
    float hat = levels.w;

    float kick_e = envs.x;
    float snare_e = envs.y;
    float hat_e = envs.z;
    float flash_e = envs.w;

    float t = timing.x;
    float drop_rad = timing.y;
    float drop_env = timing.z;
    float boom_env = timing.w;

    float bri = params.x * oled_fade;
    float tension = params.y;
    float laser_int = params.z;
    float aspect = params.w;

    float drift_x = oled_drift.x;
    float drift_y = oled_drift.y;
    float sun_dx = oled_drift.z;
    float grid_x_shift = oled_drift.w;
    float col_shift = oled_grid.x;
    float seg_shift = oled_grid.y;
    float star_shift_x = oled_grid.z;
    float star_shift_y = oled_grid.w;
    float rave = saturate(rave_params.x);
    float kick_roll = saturate(rave_params.y);
    uint kick_beat = (uint)round(rave_params.z);

    float art_size = clamp(art_params.x, 0.20, 0.72);
    float blur_int = saturate(art_params.y);
    float beat_react = clamp(art_params.z, 0.0, 1.5);
    float spin_speed = clamp(art_params.w, 0.0, 1.5);

    float3 c = float3(0.0, 0.0, 0.0);
    uint style = flags.x;
    if (style >= 4u && (has_art < 0.5 || show_art < 0.5)) {
        style = min((uint)round(art_meta.w), 3u);
    }

    if (style == 0u) {
        // === CONCERT STAGE (Arena Stadium Lasers + Volumetric Haze + Shockwaves) ===
        if (oled_safe != 0u) {
            // Pure OLED #000000 sky + softly undulating, drifting stage floor wave (no fixed bottom line!)
            float floor_y = 0.87 + 0.045 * sin(u * 6.28318 * 1.3 - t * 0.45) + drift_y * 1.6;
            float floor_dist = abs(v - floor_y);
            float floor_glow = exp(-pow(floor_dist * 6.5, 1.8)) * (0.18 + sub * 0.52 + kick_e * 0.40);
            float edge_fade = smoothstep(0.0, 0.06, 1.0 - v);
            c = st * floor_glow * edge_fade;
        } else {
            float haze_v = 0.14 + 0.48 * v * v;
            c = float3(0.008, 0.011, 0.022) + st * haze_v * 0.58;
            float floor_glow = pow(v, 3.2) * (0.28 + sub * 0.60 + kick_e * 0.45);
            c += st * floor_glow;
            float floor_line = exp(-sq((1.0 - v) * 42.0)) * (0.22 + kick_e * 0.55);
            c += lerp(st, acc, 0.45) * floor_line;
        }

        // 4 primary crossing arena lasers spanning continuously across all monitors
        float origins[4] = { beam_origins.x, beam_origins.y, beam_origins.z, beam_origins.w };
        float slopes[4]  = { beam_slopes.x,  beam_slopes.y,  beam_slopes.z,  beam_slopes.w };
        [unroll]
        for (int b = 0; b < 4; ++b) {
            float3 bcol = (((uint)b + parity) % 2 == 0) ? sec : acc;
            c += eval_laser_beam(u, v, origins[b], slopes[b], aspect, laser_int * 0.85, bcol, oled_safe);
        }

        // 2 extra sharp high-frequency cross-lasers driven by snare / hi-hat energy (gliding origins!)
        float hi_int = (0.18 + snare_e * 0.85 + hat_e * 0.55) * laser_int;
        float s1 = sin(t * 1.75 + 0.7) * 0.52;
        float s2 = sin(t * -1.65 + 2.5) * 0.52;
        c += eval_laser_beam(u, v, oled_hi.x, s1, aspect, hi_int * 0.65, acc, oled_safe);
        c += eval_laser_beam(u, v, oled_hi.y, s2, aspect, hi_int * 0.65, pri, oled_safe);

        // Build-up tension energy curtains pulling inward from outer monitors
        if (tension > 0.06) {
            float dc = abs(u - 0.5) * 2.0;
            float target = 1.0 - tension * 0.85;
            float pull = exp(-sq((dc - target) * 7.5));
            c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.18 : 0.35) * pull * tension * 0.72;
        }

        // Aspect-corrected crisp shockwave ring on Drop across all monitors
        if (drop_env > 0.01) {
            float2 d = float2((u - (0.5 + drift_x)) * aspect * 0.42, v - (0.52 + drift_y));
            float r = length(d);
            float ring_core = exp(-sq((r - drop_rad) * 34.0));
            float ring_glow = exp(-sq((r - drop_rad) * 9.0));
            c += float3(1.0, 1.0, 1.0) * (ring_core * ((oled_safe != 0u) ? 0.68 : 0.95)) * drop_env;
            c += acc * (ring_glow * 0.55) * drop_env;
        }

        // === HARDSTYLE / DEFQON.1 OVERDRIVE LAYER (100% OLED-safe over pure black!) ===
        if (rave > 0.15) {
            float r_gain = (rave - 0.15) / 0.85;
            // 4 extra wide-angle festival fan lasers slicing across all monitors!
            float fan_int = (0.28 + kick_e * 0.72 + kick_roll * 0.75) * laser_int * r_gain * 0.68;
            float f_s0 = sin(t * 2.15 + 0.4) * 0.72;
            float f_s1 = sin(t * -2.35 + 1.9) * 0.72;
            float f_s2 = sin(t * 2.55 + 3.1) * 0.65;
            float f_s3 = sin(t * -2.05 + 4.7) * 0.65;
            float3 fc_a = (kick_beat % 2 == 0) ? acc : sec;
            float3 fc_b = (kick_beat % 2 == 0) ? pri : acc;
            c += eval_laser_beam(u, v, saturate(0.09 + drift_x * 1.8), f_s0, aspect, fan_int, fc_a, oled_safe);
            c += eval_laser_beam(u, v, saturate(0.50 + sun_dx * 0.55), f_s1, aspect, fan_int, fc_b, oled_safe);
            c += eval_laser_beam(u, v, saturate(0.50 - sun_dx * 0.55), f_s2, aspect, fan_int, fc_a, oled_safe);
            c += eval_laser_beam(u, v, saturate(0.91 - drift_x * 1.8), f_s3, aspect, fan_int, fc_b, oled_safe);

            // Bar-downbeat (Beat 0) kick-synced shockwave ring racing across all displays!
            if (kick_beat == 0 && kick_e > 0.05) {
                float k_rad = (1.0 - kick_e) * 1.10;
                float2 kd = float2((u - (0.5 + drift_x)) * aspect * 0.42, v - (0.52 + drift_y));
                float kr = length(kd);
                float k_core = exp(-sq((kr - k_rad) * 32.0));
                float k_glow = exp(-sq((kr - k_rad) * 10.0));
                c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.45 : 0.80) * k_core * kick_e * r_gain * 0.85;
                c += sec * k_glow * kick_e * r_gain * 0.48;
            }

            // Beat 1 & 3 alternating left/right monitor side-curtain energy slams!
            if ((kick_beat == 1 || kick_beat == 3) && kick_e > 0.08) {
                float edge_d = (kick_beat == 1) ? u : (1.0 - u);
                float side_slam = exp(-sq(edge_d * 4.8)) * smoothstep(0.0, 0.05, edge_d);
                float3 slam_col = (kick_beat == 1) ? sec : acc;
                c += slam_col * side_slam * kick_e * r_gain * 0.65;
            }

            // Kick-roll converging strobe curtains!
            if (kick_roll > 0.15) {
                float dc = abs(u - 0.5) * 2.0;
                float r_pos = 1.0 - frac(t * 2.6);
                float blade = exp(-sq((dc - r_pos) * 16.0));
                c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.35 : 0.70) * blade * kick_roll * r_gain * 0.78;
            }
        }
    } else if (style == 1u) {
        // === NEON HORIZON (OLED-Safe Drifting Synthwave Grid + Orbiting Sun + Drifting Starfield) ===
        float horizon_y = (oled_safe != 0u)
            ? clamp(0.52 + drift_y * 2.2 + sin(u * 4.2 + t * 0.18) * 0.015, 0.36, 0.66)
            : 0.54;
        float sun_cx = 0.5 + sun_dx;
        if (v <= horizon_y) {
            float sky_t = v / horizon_y;
            float near_h = pow(sky_t, 3.2);
            if (oled_safe != 0u) {
                // Pure OLED #000000 upper night sky; localized glow only near moving horizon
                c = st * near_h * 0.34;
            } else {
                c = float3(0.007, 0.009, 0.022) + pri * 0.11 + st * pow(sky_t, 2.8) * 0.62;
            }

            // Crisp twinkling starfield slowly drifting across sky (zero static star pixels!)
            float2 star_uv = float2(u * aspect * 42.0 + star_shift_x, v * 42.0 + star_shift_y);
            float2 cell = floor(star_uv);
            float2 f = frac(star_uv) - 0.5;
            float rnd = hash21(cell);
            if (rnd > 0.94) {
                float dist = length(f);
                float twinkle = 0.45 + 0.55 * sin(t * (2.0 + rnd * 4.0) + rnd * 50.0);
                float star = smoothstep(0.14, 0.02, dist) * (1.0 - sky_t * 0.85) * twinkle;
                c += float3(0.88, 0.94, 1.0) * star * (0.48 + hat_e * 0.42);
            }

            // Orbiting retro-wave beat sun with full-height animated scanlines (zero static pixels!)
            float sun_cy = horizon_y - 0.065 + drift_x * 0.85;
            float2 sun_p = float2((u - sun_cx) * aspect, v - sun_cy);
            float sun_r = 0.23 + kick_e * 0.018 + sub * 0.012;
            float sun_d = length(sun_p);
            float sun_edge = smoothstep(sun_r + 0.004, sun_r - 0.004, sun_d);
            if (sun_edge > 0.0) {
                float grad = saturate((sun_p.y + sun_r) / (2.0 * sun_r));
                float stripe = 1.0;
                if (oled_safe != 0u) {
                    // Subtle moving scanline shimmer across upper half + deep cutouts in lower half
                    float top_pos = frac(grad * 9.0 - t * 0.24);
                    stripe = 0.68 + 0.32 * smoothstep(0.12, 0.48, top_pos) * (1.0 - smoothstep(0.62, 0.94, top_pos));
                    if (grad > 0.36) {
                        float s_pos = frac((grad - 0.36) * 14.0 - t * 0.35);
                        float gap = lerp(0.08, 0.48, (grad - 0.36) / 0.64);
                        stripe *= smoothstep(gap - 0.04, gap + 0.04, s_pos);
                    }
                } else if (grad > 0.42) {
                    float s_pos = frac((grad - 0.42) * 14.0 - t * 0.35);
                    float gap = lerp(0.06, 0.42, (grad - 0.42) / 0.58);
                    stripe = smoothstep(gap - 0.04, gap + 0.04, s_pos);
                }
                float3 sun_col = lerp(acc, lerp(sec, pri, 0.4), grad);
                float sun_gain = (oled_safe != 0u) ? (0.82 + kick_e * 0.22) : (1.05 + kick_e * 0.25);
                c = lerp(c, sun_col * sun_gain, sun_edge * stripe);
            }
            // Soft solar halo
            float halo_gain = (oled_safe != 0u) ? (0.28 + sub * 0.28) : (0.38 + sub * 0.35);
            c += lerp(acc, sec, 0.5) * exp(-max(sun_d - sun_r, 0.0) * 7.5) * halo_gain;

            // Drifting horizon glow line (softer neon tint in OLED-safe mode)
            float h_line = exp(-sq((horizon_y - v) * ((oled_safe != 0u) ? 65.0 : 95.0)));
            if (oled_safe != 0u) {
                c += lerp(acc, float3(1.0, 1.0, 1.0), 0.22) * h_line * (0.42 + kick_e * 0.34);
            } else {
                c += lerp(acc, float3(1.0, 1.0, 1.0), 0.55) * h_line * (0.75 + kick_e * 0.45);
            }

            // Subtle sky beams fanning above horizon from orbiting sun_cx
            c += eval_laser_beam(u, 1.0 - sky_t, sun_cx, beam_slopes.x * 1.15, aspect, laser_int * 0.42, sec, oled_safe);
            c += eval_laser_beam(u, 1.0 - sky_t, sun_cx, beam_slopes.y * 1.15, aspect, laser_int * 0.42, acc, oled_safe);
            if (rave > 0.20) {
                float r_gain = (rave - 0.20) / 0.80;
                float wing_int = (0.35 + kick_e * 0.75 + kick_roll * 0.70) * laser_int * r_gain * 0.52;
                c += eval_laser_beam(u, 1.0 - sky_t, sun_cx, beam_slopes.z * 1.65, aspect, wing_int, acc, oled_safe);
                c += eval_laser_beam(u, 1.0 - sky_t, sun_cx, beam_slopes.w * 1.65, aspect, wing_int, pri, oled_safe);
            }
        } else {
            // Analytic fwidth anti-aliased perspective grid moving in BOTH X and Z!
            float depth = max((v - horizon_y) / (1.0 - horizon_y), 0.004);
            float inv_z = 1.0 / depth;
            float gx = (u - 0.5) * aspect * inv_z * 1.35 + grid_x_shift;
            float gz = inv_z * 1.45 - t * 2.15;

            float2 grid_coord = float2(gx, gz);
            float2 grid_fw = max(fwidth(grid_coord), 0.0005);
            float2 grid_dist = abs(frac(grid_coord - 0.5) - 0.5) / grid_fw;
            float line_x = 1.0 - saturate(grid_dist.x * 0.62);
            float line_z = 1.0 - saturate(grid_dist.y * 0.62);
            float grid_core = max(line_x, line_z);

            // Soft neon tube bloom around each gridline
            float2 glow_dist = abs(frac(grid_coord - 0.5) - 0.5) / max(grid_fw * 4.5, 0.025);
            float grid_glow = max(1.0 - saturate(glow_dist.x), 1.0 - saturate(glow_dist.y));

            float fade_far = smoothstep(0.0, 0.09, depth);
            float h_glow = exp(-depth * 7.5);
            float h_line = exp(-sq(depth * ((oled_safe != 0u) ? 40.0 : 55.0)));

            if (oled_safe != 0u) {
                // Pure OLED #000000 ground void between glowing grid lines
                c = st * (h_glow * 0.30);
                c += lerp(st, acc, 0.35) * grid_glow * fade_far * (0.24 + sub * 0.28);
                c += lerp(st, float3(1.0, 1.0, 1.0), 0.22) * grid_core * fade_far * (0.62 + kick_e * 0.32);
                c += acc * grid_core * fade_far * snare_e * 0.45;
                c += lerp(acc, float3(1.0, 1.0, 1.0), 0.22) * h_line * (0.40 + kick_e * 0.32);
            } else {
                c = float3(0.008, 0.009, 0.020) + st * (0.10 + h_glow * 0.52);
                c += lerp(st, acc, 0.35) * grid_glow * fade_far * (0.28 + sub * 0.32);
                c += lerp(st, float3(1.0, 1.0, 1.0), 0.45) * grid_core * fade_far * (0.78 + kick_e * 0.38);
                c += acc * grid_core * fade_far * snare_e * 0.55;
                c += lerp(acc, float3(1.0, 1.0, 1.0), 0.5) * h_line * (0.72 + kick_e * 0.45);
            }
            // Hardstyle hyper-drive kick pulse wave racing down the 3D grid toward the viewer!
            if (rave > 0.20 && kick_e > 0.05) {
                float r_gain = (rave - 0.20) / 0.80;
                float pulse_d = 1.0 - kick_e * 0.92;
                float wave_band = exp(-sq((depth - pulse_d) * 14.0));
                c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.35 : 0.70) * wave_band * grid_core * kick_e * r_gain * 0.95;
            }
        }
    } else if (style == 2u) {
        // === AURORA RIBBON (Crisp Silk Filaments + Full-Height Drift over Pure OLED Black) ===
        float cy1 = 0.42 + drift_y * 3.0;
        float cy2 = 0.58 - drift_y * 2.6;
        float cy3 = 0.50 + drift_x * 3.2;
        float w1 = cy1 + sin(u * 6.28318 * 1.15 - t * 0.55) * (0.14 + sub * 0.07)
                       + sin(u * 6.28318 * 2.30 + t * 0.35) * 0.03;
        float w2 = cy2 + cos(u * 6.28318 * 1.65 + t * 0.42) * (0.12 + low_mid * 0.07)
                       + cos(u * 6.28318 * 3.10 - t * 0.48) * 0.025;
        float w3 = cy3 + sin(u * 6.28318 * 2.45 - t * 0.85) * (0.09 + snare * 0.06);

        float d1 = abs(v - w1);
        float d2 = abs(v - w2);
        float d3 = abs(v - w3);

        // Wide luminous curtain + razor-sharp bright silk core
        float cur1 = exp(-pow(d1 * 5.8, 1.6)) * 0.65 + exp(-sq(d1 * 52.0)) * 0.72;
        float cur2 = exp(-pow(d2 * 6.5, 1.6)) * 0.55 + exp(-sq(d2 * 58.0)) * 0.68;
        float cur3 = exp(-pow(d3 * 9.5, 1.7)) * 0.42 + exp(-sq(d3 * 72.0)) * 0.85;

        // Subtle vertical aurora shimmer streaks
        float shimmer = 0.82 + 0.18 * sin(u * 95.0 - t * 1.4) * cos(u * 43.0 + t * 0.9);

        c = (oled_safe != 0u) ? float3(0.0, 0.0, 0.0) : (float3(0.008, 0.011, 0.024) + st * 0.14);
        c += st * cur1 * shimmer * (0.78 + kick_e * 0.38);
        c += sec * cur2 * shimmer * (0.64 + low_mid * 0.36);
        c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.18 : 0.35) * cur3 * (0.42 + snare_e * 0.55 + hat_e * 0.45);

        if (drop_env > 0.01) {
            c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.20 : 0.40) * drop_env * 0.45;
        }
        // Hardstyle electric plasma center-out pulse along the aurora ribbons!
        if (rave > 0.20 && kick_e > 0.06) {
            float r_gain = (rave - 0.20) / 0.80;
            float dc = abs(u - 0.5) * 2.0;
            float wave_p = exp(-sq((dc - (1.0 - kick_e)) * 9.5));
            c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.30 : 0.65) * wave_p * (cur1 + cur3) * kick_e * r_gain * 0.75;
        }
    } else if (style == 3u) {
        // === SPECTRUM BEAMS (64-Band Gliding Studio LED EQ + Drifting Floor over Pure OLED Black) ===
        float num_cols = 64.0;
        float col_pos = u * num_cols + col_shift;
        float c_idx = floor(col_pos);
        float c_frac = frac(col_pos);
        float bar_u = saturate((c_idx + 0.5 - col_shift) / num_cols);
        float3 bar_col = sample_stage(bar_u);

        // Crisp 1px anti-aliased horizontal gap between gliding bars (zero static vertical slits!)
        float fw_x = max(fwidth(col_pos), 0.002);
        float in_bar = smoothstep(0.11 - fw_x, 0.11 + fw_x, c_frac)
                     * (1.0 - smoothstep(0.89 - fw_x, 0.89 + fw_x, c_frac));

        float lum = max(bar_col.r, max(bar_col.g, bar_col.b));
        float wave = (sin(c_idx * 0.34 - t * 2.2) * 0.5 + 0.5) * 0.24
                   + (cos(c_idx * 0.71 + t * 1.5) * 0.5 + 0.5) * 0.10;
        float dist_c = abs(bar_u - 0.5) * 2.0;
        float band = (dist_c < 0.34)
            ? (sub * 0.76 + kick_e * 0.36)
            : ((dist_c < 0.68) ? (low_mid * 0.62 + snare * 0.46 + snare_e * 0.26)
                               : (hat * 0.66 + hat_e * 0.46 + snare * 0.24));
        float min_h = (oled_safe != 0u) ? 0.02 : 0.08;
        float wave_w = (oled_safe != 0u) ? (0.18 + band * 0.16) : 0.32;
        float bar_h = clamp(min_h + lum * 0.42 + band * 0.56 + wave * wave_w, 0.015, 0.88);

        // Drifting floor plane with crisp mirrored reflection below (never burned into a fixed Y row!)
        float floor_y = (oled_safe != 0u) ? clamp(0.80 + drift_y * 2.2, 0.70, 0.88) : 0.84;
        c = (oled_safe != 0u) ? float3(0.0, 0.0, 0.0) : (float3(0.007, 0.010, 0.020) + st * 0.09);

        if (v <= floor_y) {
            float from_floor = (floor_y - v) / floor_y;
            // Sharp horizontal LED brick segments gliding vertically (zero static horizontal slits!)
            float seg_coord = from_floor * 36.0 + seg_shift;
            float seg_fw = max(fwidth(seg_coord), 0.01);
            float seg_f = frac(seg_coord);
            float in_seg = smoothstep(0.14 - seg_fw, 0.14 + seg_fw, seg_f)
                         * (1.0 - smoothstep(0.86 - seg_fw, 0.86 + seg_fw, seg_f));

            float under_top = 1.0 - smoothstep(bar_h - 0.004, bar_h + 0.004, from_floor);
            float grad = 0.42 + 0.58 * saturate(from_floor / max(bar_h, 0.05));
            float3 lit_col = lerp(bar_col, acc, pow(saturate(from_floor), 2.2) * 0.55);
            c += lit_col * (under_top * in_bar * (0.28 + 0.72 * in_seg) * grad * 0.92);

            // Razor-sharp glowing peak cap floating right at bar top
            float cap = exp(-sq((from_floor - (bar_h + 0.012)) * 95.0));
            c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.30 : 0.65) * cap * in_bar * (0.65 + hat_e * 0.35 + snare_e * 0.35);

            // Soft glow halo above each bar
            if (from_floor > bar_h) {
                float halo = exp(-(from_floor - bar_h) * 8.5);
                c += bar_col * halo * 0.18;
            }
        } else {
            // Mirror reflection on glossy pure-black stage floor
            float refl = (v - floor_y) / (1.0 - floor_y);
            float refl_h = bar_h * 0.65;
            float under_refl = 1.0 - smoothstep(refl_h - 0.01, refl_h + 0.01, refl);
            float fade = (1.0 - refl) * (1.0 - refl) * 0.30;
            c += bar_col * under_refl * in_bar * fade;
        }
        // Soft drifting floor separator line
        float fl = exp(-sq((v - floor_y) * ((oled_safe != 0u) ? 90.0 : 140.0)));
        if (oled_safe != 0u) {
            c += st * fl * 0.22;
        } else {
            c += lerp(st, float3(1.0, 1.0, 1.0), 0.3) * fl * 0.35;
        }
        // Hardstyle beat-synced horizontal EQ shockwave shooting outward from center!
        if (rave > 0.20 && (kick_e > 0.06 || kick_roll > 0.15)) {
            float r_gain = (rave - 0.20) / 0.80;
            float dc = abs(u - 0.5) * 2.0;
            float eq_wave = exp(-sq((dc - (1.0 - kick_e)) * 10.0));
            c += lerp(acc, float3(1.0, 1.0, 1.0), (oled_safe != 0u) ? 0.30 : 0.65) * eq_wave * fl * (kick_e + kick_roll * 0.6) * r_gain * 1.15;
        }
    } else if (style == 4u) {
        // === ALBUM SHOWCASE (Floating Mipmapped Cover + 64-Band Radial EQ Halo + Ambient Blur) ===
        float2 mp = float2((mon_u - (0.5 + drift_x * 0.85)) * mon_aspect, mon_v - (0.5 + drift_y * 0.85));
        float pulse = 1.0 + (kick_e * 0.065 + sub * 0.025) * beat_react;
        float half_h = art_size * 0.5 * pulse;
        float half_w = half_h * art_asp;
        float radius = half_h * 0.095;
        float aa = max(resolution.w * 1.9, 0.00055);

        // Aspect-fit blurred cover atmosphere faded smoothly to pure OLED black edges
        float2 blur_uv = float2(0.5 + (mon_u - 0.5) / max(1.15, mon_aspect * 0.62) + drift_x * 0.3, mon_v + drift_y * 0.3);
        float3 blur_col = art_blur_tex.SampleLevel(art_samp, saturate(blur_uv), 0).rgb;
        float r_mon = length(mp);
        float vig = saturate(1.0 - smoothstep(half_h * 0.55, max(0.85, mon_aspect * 0.48), r_mon));
        float amb_gain = blur_int * ((oled_safe != 0u) ? 0.36 : 0.56) * (0.65 + low_mid * 0.45);
        c = blur_col * vig * amb_gain;

        // 64-band rotating radial FFT halo around cover card
        float ang = atan2(mp.y, mp.x);
        float ang_u = frac(ang / 6.2831853 + t * 0.02);
        float3 ring_col = lerp(sample_stage(ang_u), lerp(pri, acc, abs(sin(ang * 2.0))), 0.60);
        float seg_f = frac(ang_u * 64.0 + col_shift * 0.25);
        float in_bar = smoothstep(0.16, 0.24, seg_f) * (1.0 - smoothstep(0.76, 0.84, seg_f));
        float spec_wave = 0.5 + 0.5 * sin(ang_u * 38.0 - t * 3.8 + kick_e * 2.2);
        float halo_inner = length(float2(half_w, half_h)) * 0.84;
        float radial_len = (0.015 + sub * 0.085 + snare_e * 0.065 + hat_e * 0.045) * beat_react * (0.45 + 0.55 * spec_wave);
        if (r_mon > halo_inner * 0.88) {
            float bar_env = saturate((r_mon - halo_inner) / max(radial_len, 0.008));
            float bar_mask = (1.0 - smoothstep(0.82, 1.0, bar_env)) * smoothstep(halo_inner * 0.90, halo_inner * 1.03, r_mon);
            c += ring_col * bar_mask * in_bar * 0.85;
        }

        // Sharp rounded cover card + outer neon rim + drop shadow
        float d = sd_rounded_box(mp, float2(half_w, half_h), radius);
        float shadow = exp(-max(d, 0.0) * 16.0);
        c *= (1.0 - 0.55 * shadow * smoothstep(-0.02, 0.04, d));
        float rim = exp(-sq((d - 0.003) * 140.0)) * (0.42 + kick_e * 0.58 * beat_react + drop_env * 0.5);
        c += lerp(acc, pri, 0.35) * rim;

        float card_mask = 1.0 - smoothstep(-aa, aa, d);
        if (card_mask > 0.001) {
            float2 art_uv = float2(mp.x / max(half_w * 2.0, 0.01) + 0.5, mp.y / max(half_h * 2.0, 0.01) + 0.5);
            float3 art_col = art_tex.Sample(art_samp, saturate(art_uv)).rgb;
            // Subtle beat shimmer inside cover edges without washing out artwork
            art_col *= (0.94 + 0.06 * (1.0 + kick_e * 0.5 * beat_react));
            c = lerp(c, art_col, card_mask);
        }
        if (drop_env > 0.01) {
            float ring_r = half_h * 1.05 + drop_rad * 0.45;
            float d_ring = exp(-sq((r_mon - ring_r) * 28.0));
            c += acc * d_ring * drop_env * 0.72;
        }
    } else if (style == 5u) {
        // === ALBUM VINYL (Spinning Wax Disc + Micro-Grooves + Rotating Cover Center Label) ===
        float2 mp = float2((mon_u - (0.5 + drift_x * 0.85)) * mon_aspect, mon_v - (0.5 + drift_y * 0.85));
        float pulse = 1.0 + (kick_e * 0.045 + sub * 0.02) * beat_react;
        float r_disc = art_size * 0.56 * pulse;
        float r_label = r_disc * 0.54;
        float r_hole = r_disc * 0.045;
        float r_mon = length(mp);
        float aa = max(resolution.w * 2.0, 0.00055);

        // Ambient cover wash & subtle stage lasers behind turntable
        float2 blur_uv = float2(mon_u * 0.85 + 0.075 + drift_x * 0.25, mon_v * 0.85 + 0.075 + drift_y * 0.25);
        float3 blur_col = art_blur_tex.SampleLevel(art_samp, saturate(blur_uv), 0).rgb;
        float bg_vig = exp(-sq(r_mon / max(r_disc * 2.1, 0.25)));
        c = blur_col * bg_vig * blur_int * ((oled_safe != 0u) ? 0.34 : 0.52);

        float origins[4] = { beam_origins.x, beam_origins.y, beam_origins.z, beam_origins.w };
        float slopes[4]  = { beam_slopes.x,  beam_slopes.y,  beam_slopes.z,  beam_slopes.w };
        [unroll]
        for (int b = 0; b < 4; ++b) {
            float3 bcol = (((uint)b + parity) % 2 == 0) ? pri : sec;
            c += eval_laser_beam(u, v, origins[b], slopes[b], aspect, laser_int * 0.32, bcol, oled_safe);
        }

        // Beat shockwave rings around vinyl rim
        float rim_glow = exp(-abs(r_mon - r_disc) * 32.0) * (0.35 + kick_e * 0.75 * beat_react);
        c += lerp(sec, acc, 0.5) * rim_glow;

        float spin_angle = -t * (0.35 + spin_speed * 2.1);
        float disc_mask = 1.0 - smoothstep(r_disc - aa, r_disc + aa, r_mon);
        if (disc_mask > 0.001) {
            float ang = atan2(mp.y, mp.x);
            float grooves = 0.5 + 0.5 * sin(r_mon * 240.0 + sin(ang * 2.0 + t * 0.4) * 1.2);
            float sheen = pow(max(0.0, cos(ang * 2.0 + t * 0.35)), 4.0);
            float3 vinyl = float3(0.025, 0.027, 0.032)
                + lerp(pri, float3(0.18, 0.20, 0.24), 0.65) * (grooves * 0.06 + sheen * (0.14 + snare_e * 0.12));
            // Outer label chrome/accent ring
            float label_ring = exp(-sq((r_mon - r_label) * 180.0));
            vinyl += acc * label_ring * 0.55;
            c = lerp(c, vinyl, disc_mask);

            float label_mask = (1.0 - smoothstep(r_label - aa, r_label + aa, r_mon))
                             * smoothstep(r_hole - aa, r_hole + aa, r_mon);
            if (label_mask > 0.001) {
                float2 lp = rot2d(mp, spin_angle);
                float2 l_uv = lp / max(r_label * 2.0, 0.01) + 0.5;
                float3 l_col = art_tex.Sample(art_samp, saturate(l_uv)).rgb;
                c = lerp(c, l_col, label_mask);
            }
            float hole_mask = 1.0 - smoothstep(r_hole - aa, r_hole + aa, r_mon);
            c *= (1.0 - hole_mask * 0.92);
        }
    } else if (style == 6u) {
        // === ALBUM PRISM (Kaleidoscope Facets + Chromatic Split Cover + Lasers) ===
        float2 mp = float2((mon_u - (0.5 + drift_x * 0.85)) * mon_aspect, mon_v - (0.5 + drift_y * 0.85));
        float ang = atan2(mp.y, mp.x);
        float r_mon = length(mp);
        float fold = abs(frac((ang + t * 0.08) / 1.0471975) - 0.5) * 2.0; // 6-fold crystal prism
        float2 k_uv = float2(0.5 + cos(fold * 3.14159) * (r_mon * 0.85), 0.5 + sin(fold * 3.14159) * (r_mon * 0.85));
        float3 crystal = art_blur_tex.SampleLevel(art_samp, saturate(k_uv), 0).rgb;
        float vig = saturate(1.0 - smoothstep(0.25, max(0.85, mon_aspect * 0.55), r_mon));
        c = lerp(crystal, st, 0.28) * vig * blur_int * ((oled_safe != 0u) ? 0.45 : 0.72) * (0.6 + kick_e * 0.45 * beat_react);

        // Prism wireframe facet glow + snare cross-lasers
        float facet_line = exp(-abs(fold - 0.5) * 26.0) * (0.20 + hat_e * 0.55);
        c += lerp(pri, acc, 0.5) * facet_line * vig;
        float s1 = sin(t * 1.4) * 0.48;
        float s2 = sin(t * -1.3 + 1.8) * 0.48;
        c += eval_laser_beam(u, v, oled_hi.x, s1, aspect, laser_int * (0.35 + snare_e * 0.55), sec, oled_safe);
        c += eval_laser_beam(u, v, oled_hi.y, s2, aspect, laser_int * (0.35 + hat_e * 0.55), acc, oled_safe);

        float pulse = 1.0 + (kick_e * 0.06 + drop_env * 0.08) * beat_react;
        float half_h = art_size * 0.48 * pulse;
        float half_w = half_h * art_asp;
        float aa = max(resolution.w * 1.9, 0.00055);
        float d = sd_rounded_box(mp, float2(half_w, half_h), half_h * 0.08);
        float edge_glow = exp(-max(d, 0.0) * 45.0) * (0.55 + snare_e * 0.5 * beat_react);
        c += acc * edge_glow * smoothstep(-0.01, 0.02, d);

        float card_mask = 1.0 - smoothstep(-aa, aa, d);
        if (card_mask > 0.001) {
            float2 art_uv = float2(mp.x / max(half_w * 2.0, 0.01) + 0.5, mp.y / max(half_h * 2.0, 0.01) + 0.5);
            float split = (snare_e * 0.007 + drop_env * 0.010) * beat_react;
            float cr = art_tex.Sample(art_samp, saturate(art_uv + float2(split, 0.0))).r;
            float cg = art_tex.Sample(art_samp, saturate(art_uv)).g;
            float cb = art_tex.Sample(art_samp, saturate(art_uv - float2(split, 0.0))).b;
            c = lerp(c, float3(cr, cg, cb), card_mask);
        }
    } else {
        // === ALBUM BACKDROP (OLED-Safe Ken Burns Full-Bleed Cover + Vignette + Beat Wash) ===
        float zoom = 1.07 + 0.03 * sin(t * 0.22) + kick_e * 0.02 * beat_react;
        float2 pan = float2(sin(t * 0.14) * 0.035 + drift_x * 0.4, cos(t * 0.11) * 0.025 + drift_y * 0.4);
        float2 fit_uv;
        if (mon_aspect > art_asp) {
            fit_uv = float2((mon_u - 0.5) / zoom + 0.5, ((mon_v - 0.5) * (art_asp / mon_aspect)) / zoom + 0.5);
        } else {
            fit_uv = float2(((mon_u - 0.5) * (mon_aspect / art_asp)) / zoom + 0.5, (mon_v - 0.5) / zoom + 0.5);
        }
        fit_uv = saturate(fit_uv + pan);

        float3 sharp_col = art_tex.Sample(art_samp, fit_uv).rgb;
        float3 blur_col = art_blur_tex.SampleLevel(art_samp, fit_uv, 0).rgb;
        float3 base_art = lerp(sharp_col, blur_col, blur_int * 0.42);

        float2 p_vig = float2(mon_u - (0.5 + drift_x * 0.4), mon_v - (0.5 + drift_y * 0.4));
        float r_vig = length(p_vig * float2(1.0, 0.85));
        float vig = saturate(1.0 - smoothstep(0.18, 0.68, r_vig));
        float floor_wash = exp(-sq((mon_v - 0.88) * 5.0)) * (0.20 + sub * 0.55 + kick_e * 0.35 * beat_react);
        c = base_art * lerp(0.18, 1.0, vig) * ((oled_safe != 0u) ? 0.62 : 0.88)
          + lerp(st, pri, 0.55) * floor_wash * (0.35 + blur_int * 0.45);
        if (drop_env > 0.01) {
            float ring_r = length(p_vig * float2(mon_aspect * 0.45, 1.0));
            c += acc * exp(-sq((ring_r - drop_rad) * 24.0)) * drop_env * 0.55;
        }
    }

    // Live SPACE / Timeline Flash blinder surge across ALL monitors
    if (flash_e > 0.01) {
        if (oled_safe != 0u) {
            // ABL-friendly tinted burst (avoids harsh 100% full-panel white spikes on OLED)
            float3 fcol = lerp(acc, float3(1.0, 1.0, 1.0), 0.55) * 0.62;
            c = lerp(c, fcol, flash_e * 0.78);
        } else {
            c = lerp(c, float3(1.0, 1.0, 1.0), flash_e * 0.88);
        }
    }

    // Massive BUUM! blast across ALL monitors (ABL-capped in OLED-safe mode)
    if (boom_env > 0.01) {
        if (oled_safe != 0u) {
            float3 bcol = lerp(acc, float3(1.0, 1.0, 1.0), 0.65) * 0.64;
            c = lerp(c, bcol, boom_env);
        } else {
            c = lerp(c, float3(1.0, 1.0, 1.0), boom_env);
        }
    }

    // Apply brightness & OLED-safe highlight roll-off (preserves vivid neon saturation & caps peak burn)
    c = c * bri;
    if (oled_safe != 0u) {
        c = (c / (1.0 + c * 0.28)) * 0.88;
        c = saturate(c);
        // Preserve true OLED #000000 black: kill sub-1-LSB glow and NEVER dither pure-black pixels!
        float max_ch = max(c.r, max(c.g, c.b));
        if (max_ch < 0.0045) {
            return float4(0.0, 0.0, 0.0, 1.0);
        }
        float dither = (hash21(inp.pos.xy + frac(t * 17.3)) - 0.5) / 255.0;
        c = saturate(c + dither);
    } else {
        c = saturate(c);
        float dither = (hash21(inp.pos.xy + frac(t * 17.3)) - 0.5) / 255.0;
        c = saturate(c + dither);
    }

    return float4(c, 1.0);
}
"#;

    pub struct D3d11WallpaperRenderer {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        swap_chain: IDXGISwapChain,
        rtv: ID3D11RenderTargetView,
        vs: ID3D11VertexShader,
        ps: ID3D11PixelShader,
        cbuffer: ID3D11Buffer,
        sampler: ID3D11SamplerState,
        fallback_srv: ID3D11ShaderResourceView,
        art_sharp_srv: Option<ID3D11ShaderResourceView>,
        art_blur_srv: Option<ID3D11ShaderResourceView>,
        art_seq: u64,
        width: u32,
        height: u32,
    }

    fn compile_shader(entry: &windows::core::PCSTR, target: &windows::core::PCSTR) -> Result<ID3DBlob, String> {
        let mut blob: Option<ID3DBlob> = None;
        let mut err_blob: Option<ID3DBlob> = None;
        let res = unsafe {
            D3DCompile(
                HLSL_SHADER.as_ptr() as *const c_void,
                HLSL_SHADER.len(),
                None,
                None,
                None,
                *entry,
                *target,
                0,
                0,
                &mut blob,
                Some(&mut err_blob),
            )
        };
        if let Err(e) = res {
            let detail = err_blob
                .map(|b| unsafe {
                    let slice = std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
                    String::from_utf8_lossy(slice).trim().to_string()
                })
                .unwrap_or_else(|| e.to_string());
            return Err(format!("HLSL Compile Fehler: {}", detail));
        }
        blob.ok_or_else(|| "HLSL Compiler lieferte leeren Blob".to_string())
    }

    #[inline]
    fn rgb_f4(c: Rgb) -> [f32; 4] {
        [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0]
    }

    unsafe fn create_fallback_black_srv(device: &ID3D11Device) -> Result<ID3D11ShaderResourceView, String> {
        let px: [u8; 4] = [0, 0, 0, 255];
        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_IMMUTABLE,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let init = D3D11_SUBRESOURCE_DATA {
            pSysMem: px.as_ptr() as *const c_void,
            SysMemPitch: 4,
            SysMemSlicePitch: 4,
        };
        let mut tex_opt: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&tex_desc, Some(&init), Some(&mut tex_opt))
            .map_err(|e| format!("Fallback CreateTexture2D Fehler: {}", e))?;
        let tex = tex_opt.ok_or("Fallback Texture2D fehlt")?;
        let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
        device
            .CreateShaderResourceView(&tex, None, Some(&mut srv_opt))
            .map_err(|e| format!("Fallback CreateShaderResourceView Fehler: {}", e))?;
        srv_opt.ok_or_else(|| "Fallback SRV fehlt".to_string())
    }

    unsafe fn create_mipmapped_rgba_srv(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> Result<ID3D11ShaderResourceView, String> {
        let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
        if w == 0 || h == 0 || rgba.len() < expected {
            return Err("Ungültige Artwork-Texturgröße".to_string());
        }
        let tex_desc = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 0,
            ArraySize: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
        };
        let mut tex_opt: Option<ID3D11Texture2D> = None;
        device
            .CreateTexture2D(&tex_desc, None, Some(&mut tex_opt))
            .map_err(|e| format!("Artwork CreateTexture2D Fehler: {}", e))?;
        let tex = tex_opt.ok_or("Artwork Texture2D fehlt")?;

        context.UpdateSubresource(
            &tex,
            0,
            None,
            rgba.as_ptr() as *const c_void,
            w * 4,
            0,
        );

        let srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
            Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: u32::MAX,
                },
            },
        };
        let mut srv_opt: Option<ID3D11ShaderResourceView> = None;
        device
            .CreateShaderResourceView(&tex, Some(&srv_desc), Some(&mut srv_opt))
            .map_err(|e| format!("Artwork CreateShaderResourceView Fehler: {}", e))?;
        let srv = srv_opt.ok_or("Artwork SRV fehlt")?;
        context.GenerateMips(&srv);
        Ok(srv)
    }

    impl D3d11WallpaperRenderer {
        pub unsafe fn create(
            hwnd: HWND,
            width: i32,
            height: i32,
            quality: super::WallpaperQuality,
        ) -> Result<Self, String> {
            let (w, h) = compute_gpu_render_dims(width, height, quality);

            let sc_desc = DXGI_SWAP_CHAIN_DESC {
                BufferDesc: DXGI_MODE_DESC {
                    Width: w,
                    Height: h,
                    RefreshRate: DXGI_RATIONAL {
                        Numerator: 0,
                        Denominator: 1,
                    },
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    ..Default::default()
                },
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                OutputWindow: hwnd,
                Windowed: true.into(),
                SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
                Flags: 0,
            };

            let mut swap_chain: Option<IDXGISwapChain> = None;
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            let feature_levels = [D3D_FEATURE_LEVEL_11_0];

            D3D11CreateDeviceAndSwapChain(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&feature_levels),
                D3D11_SDK_VERSION,
                Some(&sc_desc),
                Some(&mut swap_chain),
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDeviceAndSwapChain Fehler: {}", e))?;

            let device = device.ok_or("D3D11 Device fehlt")?;
            let context = context.ok_or("D3D11 Context fehlt")?;
            let swap_chain = swap_chain.ok_or("DXGI SwapChain fehlt")?;

            let back_buffer: ID3D11Texture2D = swap_chain
                .GetBuffer(0)
                .map_err(|e| format!("SwapChain BackBuffer Fehler: {}", e))?;
            let mut rtv_opt: Option<ID3D11RenderTargetView> = None;
            device
                .CreateRenderTargetView(&back_buffer, None, Some(&mut rtv_opt))
                .map_err(|e| format!("CreateRenderTargetView Fehler: {}", e))?;
            let rtv = rtv_opt.ok_or("RenderTargetView fehlt")?;

            let vs_blob = compile_shader(&s!("vs_main"), &s!("vs_5_0"))?;
            let ps_blob = compile_shader(&s!("ps_main"), &s!("ps_5_0"))?;

            let vs_bytes = std::slice::from_raw_parts(
                vs_blob.GetBufferPointer() as *const u8,
                vs_blob.GetBufferSize(),
            );
            let ps_bytes = std::slice::from_raw_parts(
                ps_blob.GetBufferPointer() as *const u8,
                ps_blob.GetBufferSize(),
            );

            let mut vs_opt: Option<ID3D11VertexShader> = None;
            device
                .CreateVertexShader(vs_bytes, None, Some(&mut vs_opt))
                .map_err(|e| format!("CreateVertexShader Fehler: {}", e))?;
            let vs = vs_opt.ok_or("VertexShader fehlt")?;

            let mut ps_opt: Option<ID3D11PixelShader> = None;
            device
                .CreatePixelShader(ps_bytes, None, Some(&mut ps_opt))
                .map_err(|e| format!("CreatePixelShader Fehler: {}", e))?;
            let ps = ps_opt.ok_or("PixelShader fehlt")?;

            let cb_size = ((std::mem::size_of::<WallpaperConstants>() + 15) / 16) * 16;
            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: cb_size as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut cb_opt: Option<ID3D11Buffer> = None;
            device
                .CreateBuffer(&cb_desc, None, Some(&mut cb_opt))
                .map_err(|e| format!("CreateBuffer Fehler: {}", e))?;
            let cbuffer = cb_opt.ok_or("ConstantBuffer fehlt")?;

            // Suppress Alt+Enter fullscreen hijacking on the DXGI factory
            if let Ok(factory) = swap_chain.GetParent::<windows::Win32::Graphics::Dxgi::IDXGIFactory>() {
                let _ = factory.MakeWindowAssociation(hwnd, windows::Win32::Graphics::Dxgi::DXGI_MWA_NO_ALT_ENTER);
            }

            let sampler_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_ANISOTROPIC,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: 8,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: [0.0; 4],
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            };
            let mut samp_opt: Option<ID3D11SamplerState> = None;
            device
                .CreateSamplerState(&sampler_desc, Some(&mut samp_opt))
                .map_err(|e| format!("CreateSamplerState Fehler: {}", e))?;
            let sampler = samp_opt.ok_or("SamplerState fehlt")?;
            let fallback_srv = create_fallback_black_srv(&device)?;

            Ok(Self {
                device,
                context,
                swap_chain,
                rtv,
                vs,
                ps,
                cbuffer,
                sampler,
                fallback_srv,
                art_sharp_srv: None,
                art_blur_srv: None,
                art_seq: 0,
                width: w,
                height: h,
            })
        }

        pub unsafe fn render(
            &mut self,
            frame: &WallpaperFrame,
            cfg: &WallpaperConfig,
            continuous_phase: f32,
            oled: OledMotion,
            virt_rect: (i32, i32, i32, i32),
            monitors: &[MonitorInfo],
            artwork: Option<&DecodedArtwork>,
        ) -> bool {
            let mut stage_zones = [[0.0f32; 4]; 64];
            for (dst, &src) in stage_zones.iter_mut().zip(frame.stage_zones.iter()) {
                *dst = rgb_f4(src);
            }

            if let Some(art) = artwork {
                if art.seq != self.art_seq {
                    let sharp = create_mipmapped_rgba_srv(
                        &self.device,
                        &self.context,
                        art.width,
                        art.height,
                        &art.rgba,
                    );
                    let blur = create_mipmapped_rgba_srv(
                        &self.device,
                        &self.context,
                        art.blur_width,
                        art.blur_height,
                        &art.blur_rgba,
                    );
                    if let (Ok(s_srv), Ok(b_srv)) = (sharp, blur) {
                        self.art_sharp_srv = Some(s_srv);
                        self.art_blur_srv = Some(b_srv);
                        self.art_seq = art.seq;
                    }
                }
            } else if self.art_seq != 0 {
                self.art_sharp_srv = None;
                self.art_blur_srv = None;
                self.art_seq = 0;
            }

            let (vx, vy, vw, vh) = (
                virt_rect.0 as f32,
                virt_rect.1 as f32,
                virt_rect.2.max(1) as f32,
                virt_rect.3.max(1) as f32,
            );
            let mut mon_px = [[0.0f32; 4]; MAX_MONITORS];
            let mut mon_stage = [[0.0f32; 4]; MAX_MONITORS];
            let mut mon_meta = [[0.0f32; 4]; MAX_MONITORS];
            let mut active_idx = 0usize;
            for m in monitors.iter().filter(|m| m.enabled) {
                if active_idx >= MAX_MONITORS {
                    break;
                }
                let u0 = ((m.x as f32 - vx) / vw).clamp(0.0, 1.0);
                let u1 = (((m.x + m.width) as f32 - vx) / vw).clamp(0.0, 1.0);
                let vt = ((m.y as f32 - vy) / vh).clamp(0.0, 0.99);
                let vb = (((m.y + m.height) as f32 - vy) / vh).clamp(vt + 0.01, 1.0);
                mon_px[active_idx] = [u0, u1, vt, vb];
                mon_stage[active_idx] = [m.stage_u0, m.stage_u1, m.stage_v0, m.stage_v1];
                let phys_aspect = (m.phys_width_cm / m.phys_height_cm.max(1.0)).clamp(0.5, 4.5);
                mon_meta[active_idx] = [
                    phys_aspect,
                    if m.show_album_art { 1.0 } else { 0.0 },
                    1.0,
                    (m.diagonal_inches / 40.0).clamp(0.2, 3.0),
                ];
                active_idx += 1;
            }

            let t = continuous_phase;
            let calm = smooth_calm_factor(frame.smoothness);
            let rave = frame.rave_intensity.clamp(0.0, 1.0) * (1.0 - calm);
            let kick_roll = frame.kick_roll_env.clamp(0.0, 1.0) * (1.0 - calm);
            let sub = frame.sub_level.clamp(0.0, 1.0);
            let low_mid = frame.low_mid_level.clamp(0.0, 1.0);
            let snare = frame.snare_level.clamp(0.0, 1.0) * (1.0 - calm * 0.65);
            let hat = frame.hat_level.clamp(0.0, 1.0) * (1.0 - calm * 0.65);
            let kick_e = frame.kick_env.clamp(0.0, 1.0) * (1.0 - calm * 0.55);
            let snare_e = frame.snare_env.clamp(0.0, 1.0) * (1.0 - calm * 0.80);
            let hat_e = frame.hat_env.clamp(0.0, 1.0) * (1.0 - calm * 0.75);
            let flash_e = frame.flash_env.clamp(0.0, 1.0);
            let tension = frame.buildup_tension.clamp(0.0, 1.0) * (1.0 - calm * 0.70);

            let kick_nudge =
                (frame.kick_count.wrapping_mul(3) % 7) as f32 * (0.14 + rave * 0.10) * (1.0 - calm);
            let beam_origins = [
                (0.16 + oled.beam_drift[0]).clamp(0.04, 0.96),
                (0.39 + oled.beam_drift[1]).clamp(0.04, 0.96),
                (0.61 + oled.beam_drift[2]).clamp(0.04, 0.96),
                (0.84 + oled.beam_drift[3]).clamp(0.04, 0.96),
            ];
            let hi_origin_1 = (0.27 + oled.beam_drift[4]).clamp(0.05, 0.95);
            let hi_origin_2 = (0.73 + oled.beam_drift[5]).clamp(0.05, 0.95);
            let beam_slopes = [
                (t * 0.95 + kick_nudge).sin() * (0.36 + rave * 0.14),
                (t * -1.25 + 1.1).sin() * (0.40 + rave * 0.14),
                (t * 1.15 + 2.3).sin() * (0.40 + rave * 0.14),
                (t * -0.90 + kick_nudge + 3.4).sin() * (0.36 + rave * 0.14),
            ];
            let phase_boost = match frame.phase {
                MusicalPhase::Drop => 1.35 + rave * 0.25,
                MusicalPhase::Chill | MusicalPhase::Silence => 0.65,
                _ => 1.0 + rave * 0.15,
            };
            let laser_intensity =
                (((0.34 + hat_e * 0.65 + snare_e * 0.55 + sub * 0.30 + kick_roll * 0.45)
                    * phase_boost)
                    * (1.0 - calm * 0.42))
                    .clamp(0.18, 1.55);

            let drop_calm = if frame.manual_drop { 0.0 } else { calm };
            let (drop_rad, drop_env) = match frame.drop_age_s {
                Some(dt) if dt >= 0.0 && dt < 0.95 => {
                    (dt * 1.45, (-dt * 3.2).exp() * (1.0 - drop_calm * 0.58))
                }
                _ => (0.0, 0.0),
            };
            let boom_calm = if frame.manual_boom { 0.0 } else { calm };
            let boom_env = if cfg.react_to_boom {
                match frame.boom_age_s {
                    Some(dt) if dt >= 0.0 && dt < 0.42 => {
                        let raw = if dt < 0.085 {
                            1.0
                        } else {
                            (-(dt - 0.085) * 9.5).exp().clamp(0.0, 1.0)
                        };
                        raw * (1.0 - boom_calm * 0.85)
                    }
                    _ => 0.0,
                }
            } else {
                0.0
            };

            let style_id = cfg.style.shader_id();
            let packed_flags_w =
                ((frame.snare_count % 2) as u32) | (if oled.oled_safe { 2u32 } else { 0u32 });

            let has_art = self.art_sharp_srv.is_some() && artwork.is_some();
            let (art_aspect, art_pri, art_sec, art_acc) = if let Some(art) = artwork.filter(|_| has_art) {
                (
                    (art.orig_width as f32 / art.orig_height.max(1) as f32).clamp(0.35, 3.0),
                    rgb_f4(art.palette.primary),
                    rgb_f4(art.palette.secondary),
                    rgb_f4(art.palette.accent),
                )
            } else {
                (
                    1.0,
                    rgb_f4(frame.palette.primary),
                    rgb_f4(frame.palette.secondary),
                    rgb_f4(frame.palette.accent),
                )
            };

            let constants = WallpaperConstants {
                stage_zones,
                mon_px,
                mon_stage,
                mon_meta,
                pal_pri: rgb_f4(frame.palette.primary),
                pal_sec: rgb_f4(frame.palette.secondary),
                pal_acc: rgb_f4(frame.palette.accent),
                levels: [sub, low_mid, snare, hat],
                envs: [kick_e, snare_e, hat_e, flash_e],
                timing: [t, drop_rad, drop_env, boom_env],
                params: [
                    cfg.brightness.clamp(0.10, 1.0),
                    tension,
                    laser_intensity,
                    (self.width as f32 / self.height.max(1) as f32).clamp(0.5, 8.0),
                ],
                beam_origins,
                beam_slopes,
                resolution: [
                    self.width as f32,
                    self.height as f32,
                    1.0 / self.width.max(1) as f32,
                    1.0 / self.height.max(1) as f32,
                ],
                oled_drift: [oled.drift_x, oled.drift_y, oled.sun_dx, oled.grid_x_shift],
                oled_grid: [
                    oled.col_shift,
                    oled.seg_shift,
                    oled.star_shift_x,
                    oled.star_shift_y,
                ],
                oled_hi: [hi_origin_1, hi_origin_2, oled.fade.clamp(0.0, 1.0), 0.0],
                rave_params: [rave, kick_roll, (frame.kick_count % 4) as f32, 0.0],
                art_params: [
                    cfg.album_art_size.clamp(0.20, 0.72),
                    cfg.album_blur_intensity.clamp(0.0, 1.0),
                    cfg.album_beat_react.clamp(0.0, 1.5),
                    cfg.album_spin_speed.clamp(0.0, 1.5),
                ],
                art_meta: [
                    if has_art { 1.0 } else { 0.0 },
                    art_aspect,
                    if cfg.album_use_cover_colors { 1.0 } else { 0.0 },
                    cfg.album_fallback_style.shader_id() as f32,
                ],
                art_pal_pri: art_pri,
                art_pal_sec: art_sec,
                art_pal_acc: art_acc,
                flags: [
                    style_id,
                    if frame.blackout { 1 } else { 0 },
                    active_idx as u32,
                    packed_flags_w,
                ],
            };

            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self
                .context
                .Map(&self.cbuffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped))
                .is_err()
            {
                return false;
            }
            std::ptr::copy_nonoverlapping(
                &constants as *const WallpaperConstants,
                mapped.pData as *mut WallpaperConstants,
                1,
            );
            self.context.Unmap(&self.cbuffer, 0);

            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: self.width as f32,
                Height: self.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            self.context.RSSetViewports(Some(&[vp]));
            self.context.OMSetRenderTargets(Some(&[Some(self.rtv.clone())]), None);
            self.context.IASetInputLayout(None);
            self.context
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vs, None);
            self.context.PSSetShader(&self.ps, None);
            let cb_arr = [Some(self.cbuffer.clone())];
            self.context.PSSetConstantBuffers(0, Some(&cb_arr));
            let srvs = [
                Some(self.art_sharp_srv.as_ref().unwrap_or(&self.fallback_srv).clone()),
                Some(self.art_blur_srv.as_ref().unwrap_or(&self.fallback_srv).clone()),
            ];
            self.context.PSSetShaderResources(0, Some(&srvs));
            let samplers = [Some(self.sampler.clone())];
            self.context.PSSetSamplers(0, Some(&samplers));

            self.context.Draw(3, 0);

            // Present(0, 0) = immediate present synced by our configurable FPS pacing loop
            self.swap_chain.Present(0, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0)).is_ok()
        }
    }

    // Keep unused Interface import lint-free if compiler optimizes away trait usage
    #[allow(dead_code)]
    fn _assert_interface<T: Interface>() {}

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn hlsl_vertex_and_pixel_shaders_compile_cleanly() {
            let vs = compile_shader(&s!("vs_main"), &s!("vs_5_0"));
            assert!(vs.is_ok(), "VS compile failed: {:?}", vs.err());
            let ps = compile_shader(&s!("ps_main"), &s!("ps_5_0"));
            assert!(ps.is_ok(), "PS compile failed: {:?}", ps.err());
        }

        #[test]
        fn wallpaper_constants_is_16_byte_aligned() {
            assert_eq!(std::mem::size_of::<WallpaperConstants>() % 16, 0);
        }

        #[test]
        fn compute_gpu_render_dims_keeps_5k_native_in_auto_and_clamps_outliers() {
            assert_eq!(
                compute_gpu_render_dims(1920, 1080, super::super::WallpaperQuality::Auto),
                (1920, 1080)
            );
            assert_eq!(
                compute_gpu_render_dims(3840, 2160, super::super::WallpaperQuality::Auto),
                (3840, 2160)
            );
            assert_eq!(
                compute_gpu_render_dims(5120, 2880, super::super::WallpaperQuality::Auto),
                (5120, 2880)
            );
            let (bw, bh) =
                compute_gpu_render_dims(5120, 2880, super::super::WallpaperQuality::Balanced);
            assert!(bw < 5120 && bh < 2880);
            assert!(((bw as f32 / bh as f32) - (16.0 / 9.0)).abs() < 0.02);

            let (cw, ch) =
                compute_gpu_render_dims(10240, 2880, super::super::WallpaperQuality::Auto);
            assert!(cw <= 8192 && (cw as u64 * ch as u64) <= 15_600_000);
        }
    }
}

#[cfg(windows)]
pub use d3d11_impl::D3d11WallpaperRenderer;
