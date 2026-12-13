//! Hardware-accelerated Direct3D 11 full-resolution HLSL wallpaper renderer.
//! Renders crisp, anti-aliased multi-monitor concert visuals at native desktop resolution
//! (e.g. 6400x1440 across 3 monitors) in < 1 ms on the GPU with near-zero CPU usage.

#[cfg(windows)]
mod d3d11_impl {
    use crate::auto_mode::MusicalPhase;
    use crate::state::Rgb;
    use crate::wallpaper::{MonitorInfo, WallpaperConfig, WallpaperFrame, WallpaperStyle};
    use std::ffi::c_void;
    use windows::core::{s, Interface};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
    use windows::Win32::Graphics::Direct3D::{
        ID3DBlob, D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0,
        D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
    };
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDeviceAndSwapChain, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext,
        ID3D11PixelShader, ID3D11RenderTargetView, ID3D11Texture2D, ID3D11VertexShader,
        D3D11_BIND_CONSTANT_BUFFER, D3D11_BUFFER_DESC, D3D11_CPU_ACCESS_WRITE,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_WRITE_DISCARD,
        D3D11_SDK_VERSION, D3D11_USAGE_DYNAMIC, D3D11_VIEWPORT,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_DESC, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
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
        monitors: [[f32; 4]; MAX_MONITORS], // (u0, u1, v_top, v_bot)
        pal_pri: [f32; 4],
        pal_sec: [f32; 4],
        pal_acc: [f32; 4],
        levels: [f32; 4],       // sub, low_mid, snare, hat
        envs: [f32; 4],         // kick_env, snare_env, hat_env, flash_env
        timing: [f32; 4],       // continuous_phase, drop_rad, drop_env, boom_env
        params: [f32; 4],       // brightness, tension, laser_intensity, aspect
        beam_origins: [f32; 4], // 4 primary laser beam origins
        beam_slopes: [f32; 4],  // 4 primary laser beam slopes
        resolution: [f32; 4],   // virt_w, virt_h, 1/virt_w, 1/virt_h
        flags: [u32; 4],        // style_id, blackout, monitor_count, snare_parity
    }

    const HLSL_SHADER: &str = r#"
cbuffer Params : register(b0) {
    float4 stage_zones[64];
    float4 monitors[8];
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
    uint4  flags;        // x=style, y=blackout, z=mon_count, w=snare_parity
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

// Crisp anti-aliased laser beam with razor-sharp white-hot optical core + volumetric bloom
float3 eval_laser_beam(float u, float v, float origin_x, float slope, float aspect, float intensity, float3 col) {
    // True perpendicular distance in aspect-corrected screen space so beams stay sharp at any angle!
    float dx = (u - (origin_x + slope * v)) * aspect;
    float perp = abs(dx) / sqrt(1.0 + (slope * aspect) * (slope * aspect));

    // Pixel-sharp white-hot core + tighter upper origin / gentle volumetric widening downward
    float core_w = 0.0022 + v * 0.0045;
    float bloom_w = 0.016 + v * 0.048;

    float core = exp(-pow(perp / core_w, 2.0));
    float inner = exp(-pow(perp / (core_w * 3.8), 1.65));
    float bloom = exp(-pow(perp / bloom_w, 1.35));

    float top_fade = saturate(1.12 - v * 0.42);
    // Subtle volumetric air haze ripple along the beam
    float air = 0.88 + 0.12 * sin(v * 18.0 - timing.x * 3.0 + origin_x * 20.0);

    float3 beam_rgb = col * (bloom * 0.34 + inner * 0.78) + float3(1.0, 1.0, 1.0) * (core * 0.92);
    return beam_rgb * top_fade * air * intensity;
}

float hash21(float2 p) {
    p = frac(p * float2(123.34, 456.21));
    p += dot(p, p + 45.32);
    return frac(p.x * p.y);
}

float4 ps_main(VSOut inp) : SV_TARGET {
    if (flags.y != 0) {
        return float4(0.0, 0.0, 0.0, 1.0);
    }

    float u = inp.uv.x;
    float v_global = inp.uv.y;

    // Per-monitor vertical normalization so mixed-height setups (e.g. 1440p + 1200p)
    // keep horizons, ribbons & spectrum bars perfectly framed on every display!
    float v_top = 0.0;
    float v_bot = 1.0;
    uint mon_count = min(flags.z, 8u);
    [unroll]
    for (uint mi = 0; mi < 8; ++mi) {
        if (mi < mon_count) {
            float4 m = monitors[mi];
            if (u >= m.x - 0.0005 && u <= m.y + 0.0005) {
                v_top = m.z;
                v_bot = m.w;
                break;
            }
        }
    }
    float v = saturate((v_global - v_top) / max(v_bot - v_top, 0.01));

    float3 st = sample_stage(u);
    float3 pri = pal_pri.rgb;
    float3 sec = pal_sec.rgb;
    float3 acc = pal_acc.rgb;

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

    float bri = params.x;
    float tension = params.y;
    float laser_int = params.z;
    float aspect = params.w;

    float3 c = float3(0.0, 0.0, 0.0);
    uint style = flags.x;
    uint parity = flags.w;

    if (style == 0) {
        // === CONCERT STAGE (Arena Stadium Lasers + Volumetric Haze + Shockwaves) ===
        float haze_v = 0.14 + 0.48 * v * v;
        c = float3(0.008, 0.011, 0.022) + st * haze_v * 0.58;

        // Deep bass stage floor glow + crisp horizon accent line
        float floor_glow = pow(v, 3.2) * (0.28 + sub * 0.60 + kick_e * 0.45);
        c += st * floor_glow;
        float floor_line = exp(-pow((1.0 - v) * 42.0, 2.0)) * (0.22 + kick_e * 0.55);
        c += lerp(st, acc, 0.45) * floor_line;

        // 4 primary crossing arena lasers spanning continuously across all monitors
        float origins[4] = { beam_origins.x, beam_origins.y, beam_origins.z, beam_origins.w };
        float slopes[4]  = { beam_slopes.x,  beam_slopes.y,  beam_slopes.z,  beam_slopes.w };
        [unroll]
        for (int b = 0; b < 4; ++b) {
            float3 bcol = (((uint)b + parity) % 2 == 0) ? sec : acc;
            c += eval_laser_beam(u, v, origins[b], slopes[b], aspect, laser_int * 0.85, bcol);
        }

        // 2 extra sharp high-frequency cross-lasers driven by snare / hi-hat energy
        float hi_int = (0.18 + snare_e * 0.85 + hat_e * 0.55) * laser_int;
        float s1 = sin(t * 1.75 + 0.7) * 0.52;
        float s2 = sin(t * -1.65 + 2.5) * 0.52;
        c += eval_laser_beam(u, v, 0.27, s1, aspect, hi_int * 0.65, acc);
        c += eval_laser_beam(u, v, 0.73, s2, aspect, hi_int * 0.65, pri);

        // Build-up tension energy curtains pulling inward from outer monitors
        if (tension > 0.06) {
            float dc = abs(u - 0.5) * 2.0;
            float target = 1.0 - tension * 0.85;
            float pull = exp(-pow((dc - target) * 7.5, 2.0));
            c += lerp(acc, float3(1.0, 1.0, 1.0), 0.35) * pull * tension * 0.72;
        }

        // Aspect-corrected crisp shockwave ring on Drop across all monitors
        if (drop_env > 0.01) {
            float2 d = float2((u - 0.5) * aspect * 0.42, v - 0.52);
            float r = length(d);
            float ring_core = exp(-pow((r - drop_rad) * 34.0, 2.0));
            float ring_glow = exp(-pow((r - drop_rad) * 9.0, 2.0));
            c += float3(1.0, 1.0, 1.0) * (ring_core * 0.95) * drop_env;
            c += acc * (ring_glow * 0.55) * drop_env;
        }
    } else if (style == 1) {
        // === NEON HORIZON (Razor-Sharp Synthwave Grid + Beat Sun + Starfield) ===
        float horizon_y = 0.54;
        if (v <= horizon_y) {
            float sky_t = v / horizon_y;
            float near_h = pow(sky_t, 2.8);
            c = float3(0.007, 0.009, 0.022) + pri * 0.11 + st * near_h * 0.62;

            // Crisp twinkling starfield in upper sky
            float2 star_uv = float2(u * aspect * 42.0, v * 42.0);
            float2 cell = floor(star_uv);
            float2 f = frac(star_uv) - 0.5;
            float rnd = hash21(cell);
            if (rnd > 0.94) {
                float dist = length(f);
                float twinkle = 0.45 + 0.55 * sin(t * (2.0 + rnd * 4.0) + rnd * 50.0);
                float star = smoothstep(0.14, 0.02, dist) * (1.0 - sky_t * 0.85) * twinkle;
                c += float3(0.88, 0.94, 1.0) * star * (0.55 + hat_e * 0.45);
            }

            // Crisp retro-wave beat sun centered on the middle monitor
            float2 sun_p = float2((u - 0.5) * aspect, v - (horizon_y - 0.06));
            float sun_r = 0.24 + kick_e * 0.018 + sub * 0.012;
            float sun_d = length(sun_p);
            float sun_edge = smoothstep(sun_r + 0.004, sun_r - 0.004, sun_d);
            if (sun_edge > 0.0) {
                float grad = saturate((sun_p.y + sun_r) / (2.0 * sun_r));
                // Clean synthwave horizontal cutout stripes near bottom half of sun
                float stripe = 1.0;
                if (grad > 0.42) {
                    float s_pos = frac((grad - 0.42) * 14.0 - t * 0.35);
                    float gap = lerp(0.06, 0.42, (grad - 0.42) / 0.58);
                    stripe = smoothstep(gap - 0.04, gap + 0.04, s_pos);
                }
                float3 sun_col = lerp(acc, lerp(sec, pri, 0.4), grad);
                c = lerp(c, sun_col * (1.05 + kick_e * 0.25), sun_edge * stripe);
            }
            // Soft solar halo
            c += lerp(acc, sec, 0.5) * exp(-max(sun_d - sun_r, 0.0) * 7.5) * (0.38 + sub * 0.35);

            // Crisp horizon glow line
            float h_line = exp(-pow((horizon_y - v) * 95.0, 2.0));
            c += lerp(acc, float3(1.0, 1.0, 1.0), 0.55) * h_line * (0.75 + kick_e * 0.45);

            // Subtle sky beams fanning above horizon
            c += eval_laser_beam(u, 1.0 - sky_t, 0.5, beam_slopes.x * 1.15, aspect, laser_int * 0.45, sec);
            c += eval_laser_beam(u, 1.0 - sky_t, 0.5, beam_slopes.y * 1.15, aspect, laser_int * 0.45, acc);
        } else {
            // Analytic fwidth anti-aliased perspective grid (zero moire, razor-sharp 1.5px lines!)
            float depth = max((v - horizon_y) / (1.0 - horizon_y), 0.004);
            float inv_z = 1.0 / depth;
            float gx = (u - 0.5) * aspect * inv_z * 1.35;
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
            float h_line = exp(-pow(depth * 55.0, 2.0));

            c = float3(0.008, 0.009, 0.020) + st * (0.10 + h_glow * 0.52);
            c += lerp(st, acc, 0.35) * grid_glow * fade_far * (0.28 + sub * 0.32);
            c += lerp(st, float3(1.0, 1.0, 1.0), 0.45) * grid_core * fade_far * (0.78 + kick_e * 0.38);
            c += acc * grid_core * fade_far * snare_e * 0.55;
            c += lerp(acc, float3(1.0, 1.0, 1.0), 0.5) * h_line * (0.72 + kick_e * 0.45);
        }
    } else if (style == 2) {
        // === AURORA RIBBON (Crisp Silk Filaments + Luminous Plasma Curtains) ===
        float w1 = 0.42 + sin(u * 6.28318 * 1.15 - t * 0.55) * (0.14 + sub * 0.07)
                        + sin(u * 6.28318 * 2.30 + t * 0.35) * 0.03;
        float w2 = 0.58 + cos(u * 6.28318 * 1.65 + t * 0.42) * (0.12 + low_mid * 0.07)
                        + cos(u * 6.28318 * 3.10 - t * 0.48) * 0.025;
        float w3 = 0.50 + sin(u * 6.28318 * 2.45 - t * 0.85) * (0.09 + snare * 0.06);

        float d1 = abs(v - w1);
        float d2 = abs(v - w2);
        float d3 = abs(v - w3);

        // Wide luminous curtain + razor-sharp bright silk core
        float cur1 = exp(-pow(d1 * 5.8, 1.6)) * 0.65 + exp(-pow(d1 * 52.0, 2.0)) * 0.72;
        float cur2 = exp(-pow(d2 * 6.5, 1.6)) * 0.55 + exp(-pow(d2 * 58.0, 2.0)) * 0.68;
        float cur3 = exp(-pow(d3 * 9.5, 1.7)) * 0.42 + exp(-pow(d3 * 72.0, 2.0)) * 0.85;

        // Subtle vertical aurora shimmer streaks
        float shimmer = 0.82 + 0.18 * sin(u * 95.0 - t * 1.4) * cos(u * 43.0 + t * 0.9);

        c = float3(0.008, 0.011, 0.024) + st * 0.14;
        c += st * cur1 * shimmer * (0.78 + kick_e * 0.38);
        c += sec * cur2 * shimmer * (0.64 + low_mid * 0.36);
        c += lerp(acc, float3(1.0, 1.0, 1.0), 0.35) * cur3 * (0.42 + snare_e * 0.55 + hat_e * 0.45);

        if (drop_env > 0.01) {
            c += lerp(acc, float3(1.0, 1.0, 1.0), 0.4) * drop_env * 0.48;
        }
    } else {
        // === SPECTRUM BEAMS (64-Band Crisp Studio LED EQ + Reflection) ===
        float num_cols = 64.0;
        float col_pos = u * num_cols;
        float c_idx = floor(col_pos);
        float c_frac = frac(col_pos);
        float bar_u = (c_idx + 0.5) / num_cols;
        float3 bar_col = sample_stage(bar_u);

        // Crisp 1px anti-aliased horizontal gap between bars
        float fw_x = max(fwidth(col_pos), 0.002);
        float in_bar = smoothstep(0.11 - fw_x, 0.11 + fw_x, c_frac)
                     * (1.0 - smoothstep(0.89 - fw_x, 0.89 + fw_x, c_frac));

        float lum = max(bar_col.r, max(bar_col.g, bar_col.b));
        float wave = (sin(c_idx * 0.34 - t * 2.2) * 0.5 + 0.5) * 0.28
                   + (cos(c_idx * 0.71 + t * 1.5) * 0.5 + 0.5) * 0.12;
        float dist_c = abs(bar_u - 0.5) * 2.0;
        float band = (dist_c < 0.34)
            ? (sub * 0.76 + kick_e * 0.36)
            : ((dist_c < 0.68) ? (low_mid * 0.62 + snare * 0.46 + snare_e * 0.26)
                               : (hat * 0.66 + hat_e * 0.46 + snare * 0.24));
        float bar_h = clamp(0.08 + lum * 0.42 + band * 0.56 + wave * 0.32, 0.04, 0.90);

        // Floor plane at v = 0.84 with crisp mirrored reflection below
        float floor_y = 0.84;
        c = float3(0.007, 0.010, 0.020) + st * 0.09;

        if (v <= floor_y) {
            float from_floor = (floor_y - v) / floor_y;
            // Sharp horizontal LED brick segments (36 segments tall)
            float seg_coord = from_floor * 36.0;
            float seg_fw = max(fwidth(seg_coord), 0.01);
            float seg_f = frac(seg_coord);
            float in_seg = smoothstep(0.14 - seg_fw, 0.14 + seg_fw, seg_f)
                         * (1.0 - smoothstep(0.86 - seg_fw, 0.86 + seg_fw, seg_f));

            float under_top = 1.0 - smoothstep(bar_h - 0.004, bar_h + 0.004, from_floor);
            float grad = 0.42 + 0.58 * saturate(from_floor / max(bar_h, 0.05));
            float3 lit_col = lerp(bar_col, acc, pow(saturate(from_floor), 2.2) * 0.55);
            c += lit_col * (under_top * in_bar * (0.28 + 0.72 * in_seg) * grad * 0.95);

            // Razor-sharp glowing peak cap floating right at bar top
            float cap = exp(-pow((from_floor - (bar_h + 0.012)) * 95.0, 2.0));
            c += lerp(acc, float3(1.0, 1.0, 1.0), 0.65) * cap * in_bar * (0.78 + hat_e * 0.35 + snare_e * 0.35);

            // Soft glow halo above each bar
            if (from_floor > bar_h) {
                float halo = exp(-(from_floor - bar_h) * 8.5);
                c += bar_col * halo * 0.20;
            }
        } else {
            // Mirror reflection on glossy dark stage floor
            float refl = (v - floor_y) / (1.0 - floor_y);
            float refl_h = bar_h * 0.65;
            float under_refl = 1.0 - smoothstep(refl_h - 0.01, refl_h + 0.01, refl);
            float fade = (1.0 - refl) * (1.0 - refl) * 0.32;
            c += bar_col * under_refl * in_bar * fade;
        }
        // Crisp floor separator line
        float fl = exp(-pow((v - floor_y) * 140.0, 2.0));
        c += lerp(st, float3(1.0, 1.0, 1.0), 0.3) * fl * 0.35;
    }

    // Live SPACE / Timeline Flash blinder surge across ALL monitors
    if (flash_e > 0.01) {
        c = lerp(c, float3(1.0, 1.0, 1.0), flash_e * 0.88);
    }

    // 100% pure white BUUM! blast across ALL monitors
    if (boom_env > 0.01) {
        c = lerp(c, float3(1.0, 1.0, 1.0), boom_env);
    }

    // Apply brightness & gentle highlight roll-off (preserves vivid saturation)
    c = saturate(c * bri);

    // Subtle 1-LSB triangular dithering eliminates 8-bit gradient banding on dark monitors!
    float dither = (hash21(inp.pos.xy + frac(t * 17.3)) - 0.5) / 255.0;
    c = saturate(c + dither);

    return float4(c, 1.0);
}
"#;

    pub struct D3d11WallpaperRenderer {
        _device: ID3D11Device,
        context: ID3D11DeviceContext,
        swap_chain: IDXGISwapChain,
        rtv: ID3D11RenderTargetView,
        vs: ID3D11VertexShader,
        ps: ID3D11PixelShader,
        cbuffer: ID3D11Buffer,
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

    impl D3d11WallpaperRenderer {
        pub unsafe fn create(hwnd: HWND, width: i32, height: i32) -> Result<Self, String> {
            let w = width.max(1) as u32;
            let h = height.max(1) as u32;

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

            Ok(Self {
                _device: device,
                context,
                swap_chain,
                rtv,
                vs,
                ps,
                cbuffer,
                width: w,
                height: h,
            })
        }

        pub unsafe fn render(
            &self,
            frame: &WallpaperFrame,
            cfg: &WallpaperConfig,
            continuous_phase: f32,
            virt_rect: (i32, i32, i32, i32),
            monitors: &[MonitorInfo],
        ) -> bool {
            let mut stage_zones = [[0.0f32; 4]; 64];
            for (dst, &src) in stage_zones.iter_mut().zip(frame.stage_zones.iter()) {
                *dst = rgb_f4(src);
            }

            let (vx, vy, vw, vh) = (
                virt_rect.0 as f32,
                virt_rect.1 as f32,
                virt_rect.2.max(1) as f32,
                virt_rect.3.max(1) as f32,
            );
            let mut mon_arr = [[0.0f32; 4]; MAX_MONITORS];
            let mon_count = monitors.len().min(MAX_MONITORS);
            for (i, m) in monitors.iter().take(MAX_MONITORS).enumerate() {
                let u0 = ((m.x as f32 - vx) / vw).clamp(0.0, 1.0);
                let u1 = (((m.x + m.width) as f32 - vx) / vw).clamp(0.0, 1.0);
                let vt = ((m.y as f32 - vy) / vh).clamp(0.0, 0.99);
                let vb = (((m.y + m.height) as f32 - vy) / vh).clamp(vt + 0.01, 1.0);
                mon_arr[i] = [u0, u1, vt, vb];
            }

            let t = continuous_phase;
            let sub = frame.sub_level.clamp(0.0, 1.0);
            let low_mid = frame.low_mid_level.clamp(0.0, 1.0);
            let snare = frame.snare_level.clamp(0.0, 1.0);
            let hat = frame.hat_level.clamp(0.0, 1.0);
            let kick_e = frame.kick_env.clamp(0.0, 1.0);
            let snare_e = frame.snare_env.clamp(0.0, 1.0);
            let hat_e = frame.hat_env.clamp(0.0, 1.0);
            let flash_e = frame.flash_env.clamp(0.0, 1.0);
            let tension = frame.buildup_tension.clamp(0.0, 1.0);

            let kick_nudge = (frame.kick_count.wrapping_mul(3) % 7) as f32 * 0.14;
            let beam_origins = [0.16, 0.39, 0.61, 0.84];
            let beam_slopes = [
                (t * 0.95 + kick_nudge).sin() * 0.36,
                (t * -1.25 + 1.1).sin() * 0.40,
                (t * 1.15 + 2.3).sin() * 0.40,
                (t * -0.90 + kick_nudge + 3.4).sin() * 0.36,
            ];
            let phase_boost = match frame.phase {
                MusicalPhase::Drop => 1.35,
                MusicalPhase::Chill | MusicalPhase::Silence => 0.65,
                _ => 1.0,
            };
            let laser_intensity =
                ((0.34 + hat_e * 0.65 + snare_e * 0.55 + sub * 0.30) * phase_boost).clamp(0.22, 1.35);

            let (drop_rad, drop_env) = match frame.drop_age_s {
                Some(dt) if dt >= 0.0 && dt < 0.95 => (dt * 1.45, (-dt * 3.2).exp()),
                _ => (0.0, 0.0),
            };
            let boom_env = if cfg.react_to_boom {
                match frame.boom_age_s {
                    Some(dt) if dt >= 0.0 && dt < 0.42 => {
                        if dt < 0.085 {
                            1.0
                        } else {
                            (-(dt - 0.085) * 9.5).exp().clamp(0.0, 1.0)
                        }
                    }
                    _ => 0.0,
                }
            } else {
                0.0
            };

            let style_id = match cfg.style {
                WallpaperStyle::ConcertStage => 0u32,
                WallpaperStyle::NeonHorizon => 1u32,
                WallpaperStyle::AuroraRibbon => 2u32,
                WallpaperStyle::SpectrumBeams => 3u32,
            };

            let constants = WallpaperConstants {
                stage_zones,
                monitors: mon_arr,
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
                flags: [
                    style_id,
                    if frame.blackout { 1 } else { 0 },
                    mon_count as u32,
                    (frame.snare_count % 2) as u32,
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
    }
}

#[cfg(windows)]
pub use d3d11_impl::D3d11WallpaperRenderer;
