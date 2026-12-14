// Upgraded Angry Birds Go! 3D HDR shader suite:
// - Real-time 1024x1024 PCF 3x3 directional sun shadow map on tracks, karts, birds & items
// - Authentic view-space spherical matcap lighting (Glossy / Metal / Gold / Gem) + toon rim & specular
// - HDR highlight headroom for soft Gaussian bloom on sun halo, flames, sparks, coin glints & shields
// - Painted 3D skydome with cloud drift & sun corona
// - Animated ocean water (dual-scroll waves + Fresnel + sun shimmer)
// - Wind-swaying flags, sails, leaves & cheering crowds
// - Soft grounded contact shadows & translucent Fresnel energy shields/blasts

struct Camera {
    view_proj: mat4x4<f32>,
    light_vp: mat4x4<f32>,
    eye: vec4<f32>,         // xyz = camera eye, w = elapsed time (s)
    fog: vec4<f32>,         // rgb = fog / sky colour, w = density
    sun: vec4<f32>,         // xyz = direction the light travels, w = shadow_enabled (0 or 1)
    baked_fog: vec4<f32>,   // original track fog: rgb, max amount
    baked_range: vec4<f32>, // x = start, y = end
    cam_right: vec4<f32>,   // xyz = camera right axis
    cam_up: vec4<f32>,      // xyz = camera up axis
};
@group(0) @binding(0) var<uniform> cam: Camera;
@group(0) @binding(1) var matcap_tex: texture_2d<f32>;
@group(0) @binding(2) var matcap_samp: sampler;
@group(0) @binding(3) var shadow_tex: texture_depth_2d;
@group(0) @binding(4) var shadow_samp: sampler_comparison;

@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

// 3x3 hardware PCF directional shadow lookup with smooth edge fade at shadow frustum boundary.
fn sample_sun_shadow(world_pos: vec3<f32>, normal: vec3<f32>) -> f32 {
    if (cam.sun.w < 0.5) {
        return 1.0;
    }
    let biased = world_pos + normal * 0.08 - normalize(cam.sun.xyz) * 0.06;
    let lp = cam.light_vp * vec4<f32>(biased, 1.0);
    let ndc = lp.xyz / max(lp.w, 1e-5);
    let uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);
    let depth = ndc.z;
    // Smooth fade to lit near shadow box border so no hard cutoff appears on the road
    let edge = max(abs(ndc.x), abs(ndc.y));
    let in_box = step(0.0, depth) * step(depth, 0.999) * (1.0 - smoothstep(0.82, 0.98, edge));
    let clamped_uv = clamp(uv, vec2<f32>(0.002), vec2<f32>(0.998));
    let clamped_d = clamp(depth - 0.0018, 0.0, 1.0);
    let tx = 1.0 / 1024.0;
    var sum = 0.0;
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>(-tx, -tx), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>(0.0, -tx), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>( tx, -tx), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>(-tx, 0.0), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv,                       clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>( tx, 0.0), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>(-tx,  tx), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>(0.0,  tx), clamped_d);
    sum += textureSampleCompare(shadow_tex, shadow_samp, clamped_uv + vec2<f32>( tx,  tx), clamped_d);
    return mix(1.0, sum / 9.0, in_box);
}

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) tint: vec4<f32>,
    @location(9) mat: vec4<f32>,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(4) mat: vec4<f32>,
};

@vertex
fn vs_shadow_plain(in: VIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    return cam.light_vp * (model * vec4<f32>(in.pos, 1.0));
}

@vertex
fn vs_main(in: VIn) -> VOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let world = model * vec4<f32>(in.pos, 1.0);
    var out: VOut;
    out.clip = cam.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    out.color = in.color * in.tint;
    out.mat = in.mat;
    return out;
}

@fragment
fn fs_main(in: VOut) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    let to_eye = normalize(cam.eye.xyz - in.world);
    if (dot(n, to_eye) < 0.0) { n = -n; }
    let sh = sample_sun_shadow(in.world, n);
    let light_dir = -normalize(cam.sun.xyz);
    let ndl = dot(n, light_dir);
    let sun = smoothstep(-0.15, 0.85, ndl) * mix(0.35, 1.0, sh);
    let half_v = normalize(light_dir + to_eye);
    let spec = pow(max(dot(n, half_v), 0.0), 28.0) * 0.28 * sh;
    let fresnel = pow(1.0 - max(dot(n, to_eye), 0.0), 3.0);
    let hemi = mix(vec3<f32>(0.36, 0.35, 0.37), vec3<f32>(0.64, 0.72, 0.84), n.y * 0.5 + 0.5);
    var lit = in.color.rgb * (hemi + vec3<f32>(1.0, 0.95, 0.86) * sun * 0.78)
        + vec3<f32>(1.0, 0.97, 0.9) * spec
        + mix(cam.fog.rgb, vec3<f32>(0.9, 0.95, 1.0), 0.5) * fresnel * 0.16;
    let dist = distance(in.world, cam.eye.xyz);
    let fog = clamp(1.0 - exp(-dist * cam.fog.w), 0.0, 1.0);
    lit = mix(lit, cam.fog.rgb, fog);
    return vec4<f32>(lit, 1.0);
}

// Translucent glowing Fresnel bubble / shield / explosion shockwave (HDR bloom-ready premultiplied output).
@fragment
fn fs_translucent(in: VOut) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    let to_eye = normalize(cam.eye.xyz - in.world);
    if (dot(n, to_eye) < 0.0) { n = -n; }
    let ndv = clamp(dot(n, to_eye), 0.0, 1.0);
    let rim = pow(1.0 - ndv, 2.0);
    let light_dir = -normalize(cam.sun.xyz);
    let half_v = normalize(light_dir + to_eye);
    let glint = pow(max(dot(n, half_v), 0.0), 36.0) * 1.15;
    let pulse = 0.92 + 0.08 * sin(cam.eye.w * 7.0);
    let col = in.color.rgb * (0.85 + 1.35 * rim) * pulse + vec3<f32>(1.0, 1.0, 1.0) * (glint + rim * 0.55);
    let alpha = clamp(in.color.a * (0.24 + 0.76 * rim) + glint * 0.35, 0.0, 0.95);
    return vec4<f32>(col * alpha, alpha);
}

struct TVIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(8) uv: vec2<f32>,
    @location(3) m0: vec4<f32>,
    @location(4) m1: vec4<f32>,
    @location(5) m2: vec4<f32>,
    @location(6) m3: vec4<f32>,
    @location(7) tint: vec4<f32>,
    @location(9) mat: vec4<f32>,
};

struct TVOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) mat: vec4<f32>,
};

@vertex
fn vs_shadow_tex(in: TVIn) -> @builtin(position) vec4<f32> {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    return cam.light_vp * (model * vec4<f32>(in.pos, 1.0));
}

@vertex
fn vs_tex(in: TVIn) -> TVOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let world = model * vec4<f32>(in.pos, 1.0);
    var out: TVOut;
    out.clip = cam.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    out.color = in.color * in.tint;
    out.uv = in.uv;
    out.mat = in.mat;
    return out;
}

// Gentle wind sway for track flags, pirate sails, bunting, leaves & cheering crowds.
@vertex
fn vs_wind(in: TVIn) -> TVOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    var world = model * vec4<f32>(in.pos, 1.0);
    let t = cam.eye.w;
    let phase = world.x * 0.31 + world.z * 0.27 + world.y * 0.19;
    let sway = sin(t * 2.9 + phase) * 0.16 + sin(t * 5.3 + phase * 1.7) * 0.05;
    let lift = cos(t * 2.3 + phase * 0.8) * 0.07;
    world = vec4<f32>(world.x + sway, world.y + lift, world.z + sway * 0.65, 1.0);
    var out: TVOut;
    out.clip = cam.view_proj * world;
    out.world = world.xyz;
    out.normal = (model * vec4<f32>(in.normal, 0.0)).xyz;
    out.color = in.color * in.tint;
    out.uv = in.uv;
    out.mat = in.mat;
    return out;
}

// Textured dynamic models (karts, characters, fruits, coins, gems, crates):
// Cartoon wrapped sun + PCF directional shadow + sky hemisphere + authentic Rovio spherical matcap + Fresnel rim.
@fragment
fn fs_tex(in: TVOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv);
    if (t.a < 0.35) { discard; }
    var n = in.normal;
    if (length(n) < 0.35) {
        n = cross(dpdx(in.world), dpdy(in.world));
        if (n.y < 0.0) { n = -n; }
    }
    n = normalize(n);
    let to_eye = normalize(cam.eye.xyz - in.world);
    if (dot(n, to_eye) < 0.0) { n = -n; }

    let sh = sample_sun_shadow(in.world, n);
    let light_dir = -normalize(cam.sun.xyz);
    let ndl = dot(n, light_dir);
    let sun = smoothstep(-0.22, 0.88, ndl) * mix(0.45, 1.0, sh);
    let hemi = mix(vec3<f32>(0.44, 0.42, 0.45), vec3<f32>(0.76, 0.82, 0.92), n.y * 0.5 + 0.5);
    let base_col = t.rgb * in.color.rgb;
    var lit = base_col * (hemi + vec3<f32>(1.0, 0.95, 0.85) * sun * 0.68);

    // View-space spherical matcap lookup from the 4-slot atlas (0=Glossy, 1=Metal, 2=Gold, 3=Gem)
    let style = in.mat.x;
    let spec_k = in.mat.y;
    let rim_k = in.mat.z;
    let matcap_k = in.mat.w;

    if (matcap_k > 0.001) {
        let nv = vec2<f32>(dot(n, cam.cam_right.xyz), dot(n, cam.cam_up.xyz));
        let slot = clamp(style - 1.0, 0.0, 3.0);
        let u_local = clamp(nv.x * 0.45 + 0.5, 0.04, 0.96);
        let v_local = clamp(0.5 - nv.y * 0.45, 0.04, 0.96);
        let mc_uv = vec2<f32>((slot + u_local) * 0.25, v_local);
        let mc = textureSample(matcap_tex, matcap_samp, mc_uv).rgb;
        if (style >= 2.5 && style < 3.5) {
            // Gold (coins / trophies): rich metallic gold sheen with subtle HDR glint
            lit = mix(
                lit,
                base_col * (0.58 + mc * 0.92) + vec3<f32>(1.15, 0.98, 0.50) * max(mc.r - 0.72, 0.0) * 0.95,
                matcap_k * 0.78
            );
        } else if (style >= 1.5 && style < 2.5) {
            // Metal: reflective metallic boost
            lit = mix(lit, base_col * (0.45 + mc * 1.3) + mc * 0.24, matcap_k);
        } else {
            // Glossy / Gem: crisp specular highlight & stylized shading lift
            let hi = max(mc - vec3<f32>(0.55), vec3<f32>(0.0));
            lit = lit * (0.92 + 0.22 * mc.g) + hi * matcap_k * 0.95;
        }
    }

    // Crisp sun specular highlight (HDR-boosted for bloom on hot glints) + sky Fresnel rim light
    let half_v = normalize(light_dir + to_eye);
    let shininess = select(24.0, 56.0, style >= 1.5);
    let spec = pow(max(dot(n, half_v), 0.0), shininess) * spec_k * mix(0.2, 1.15, sh);
    let fresnel = pow(1.0 - max(dot(n, to_eye), 0.0), 3.0);
    let rim_col = mix(vec3<f32>(0.78, 0.88, 1.0), vec3<f32>(1.0, 0.95, 0.78), max(ndl, 0.0));
    lit += vec3<f32>(1.05, 1.0, 0.92) * spec + rim_col * fresnel * rim_k;

    let dist = distance(in.world, cam.eye.xyz);
    let fog = clamp(1.0 - exp(-dist * cam.fog.w), 0.0, 1.0);
    lit = mix(lit, cam.fog.rgb, fog);
    return vec4<f32>(lit, 1.0);
}

// Track geometry: authentic baked vertex lighting (x 1.22) + real-time dynamic PCF shadows from karts/items + grazing sunlight sheen.
@fragment
fn fs_baked(in: TVOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv);
    if (t.a < 0.35) { discard; }
    var c = t.rgb * in.color.rgb * 1.22;
    var fn_w = cross(dpdx(in.world), dpdy(in.world));
    let flen = length(fn_w);
    if (flen > 1e-5) {
        fn_w = fn_w / flen;
        if (fn_w.y < 0.0) { fn_w = -fn_w; }
    } else {
        fn_w = vec3<f32>(0.0, 1.0, 0.0);
    }
    let sh = sample_sun_shadow(in.world, fn_w);
    let light_dir = -normalize(cam.sun.xyz);
    let sun = max(dot(fn_w, light_dir), 0.0);
    let to_eye = normalize(cam.eye.xyz - in.world);
    let half_v = normalize(light_dir + to_eye);
    let sheen = pow(max(dot(fn_w, half_v), 0.0), 32.0) * 0.10 * sh;
    // Cool-tinted cast shadow on sunny ground
    let shadow_tint = mix(vec3<f32>(0.68, 0.72, 0.84), vec3<f32>(1.0, 1.0, 1.0), sh);
    c = c * (0.94 + 0.14 * sun) * shadow_tint + vec3<f32>(1.0, 0.96, 0.88) * sheen;

    let dist = distance(in.world, cam.eye.xyz);
    let range = max(cam.baked_range.y - cam.baked_range.x, 1.0);
    let f = clamp((dist - cam.baked_range.x) / range, 0.0, 1.0) * cam.baked_fog.w;
    let out_rgb = mix(c, cam.baked_fog.rgb, f);
    return vec4<f32>(out_rgb, 1.0);
}

// Animated ocean / water shader: dual-scrolling wave textures, Fresnel sky reflection & HDR sparkling sun glints.
@fragment
fn fs_water(in: TVOut) -> @location(0) vec4<f32> {
    let time = cam.eye.w;
    let uv1 = in.uv + vec2<f32>(time * 0.022, time * 0.013);
    let uv2 = in.uv * 1.37 + vec2<f32>(-time * 0.016, time * 0.019);
    let t1 = textureSample(tex, samp, uv1);
    let t2 = textureSample(tex, samp, uv2);
    let water_tex = mix(t1.rgb, t2.rgb, 0.45);
    let wave = (t1.b - t2.r) * 0.14;
    let n = normalize(vec3<f32>(wave, 1.0, (t2.g - t1.g) * 0.14));
    let to_eye = normalize(cam.eye.xyz - in.world);
    let light_dir = -normalize(cam.sun.xyz);
    let half_v = normalize(light_dir + to_eye);
    let sparkle = pow(max(dot(n, half_v), 0.0), 85.0) * 1.45;
    let fresnel = pow(1.0 - max(dot(n, to_eye), 0.0), 3.2);
    var c = water_tex * in.color.rgb * 1.18;
    c = mix(c, mix(cam.fog.rgb, vec3<f32>(0.55, 0.85, 1.0), 0.5), fresnel * 0.44);
    c += vec3<f32>(1.15, 1.08, 0.95) * sparkle;
    let dist = distance(in.world, cam.eye.xyz);
    let range = max(cam.baked_range.y - cam.baked_range.x, 1.0);
    let f = clamp((dist - cam.baked_range.x) / range, 0.0, 1.0) * cam.baked_fog.w;
    return vec4<f32>(mix(c, cam.baked_fog.rgb, f), 1.0);
}

// Painted 3D skydome centered on the camera: gentle cloud drift + HDR warm sun corona.
@vertex
fn vs_sky(in: TVIn) -> TVOut {
    let model = mat4x4<f32>(in.m0, in.m1, in.m2, in.m3);
    let local_p = (model * vec4<f32>(in.pos, 0.0)).xyz;
    let world = vec4<f32>(cam.eye.xyz + local_p, 1.0);
    var out: TVOut;
    out.clip = cam.view_proj * world;
    out.world = local_p;
    out.normal = normalize(local_p);
    out.color = in.color * in.tint;
    out.uv = vec2<f32>(in.uv.x + cam.eye.w * 0.0022, in.uv.y);
    out.mat = in.mat;
    return out;
}

@fragment
fn fs_sky(in: TVOut) -> @location(0) vec4<f32> {
    let dir = normalize(in.world);
    let t = textureSample(tex, samp, vec2<f32>(fract(in.uv.x), clamp(in.uv.y, 0.01, 0.99)));
    let sun_dir = -normalize(cam.sun.xyz);
    let sun_align = max(dot(dir, sun_dir), 0.0);
    let sun_halo = pow(sun_align, 26.0) * 0.36 + pow(sun_align, 200.0) * 1.35;
    let col = t.rgb * in.color.rgb + vec3<f32>(1.15, 1.04, 0.84) * sun_halo;
    return vec4<f32>(col, 1.0);
}

// Grounded soft contact shadow & road tire skid mark decal (premultiplied alpha output).
@fragment
fn fs_shadow(in: TVOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv);
    let a = clamp(t.a * in.color.a, 0.0, 0.88);
    if (a < 0.005) { discard; }
    let rgb = in.color.rgb * t.rgb;
    return vec4<f32>(rgb * a, a);
}
