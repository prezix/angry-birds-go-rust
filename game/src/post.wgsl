// Post-processing & HDR Bloom pipeline for Angry Birds Go!
// - 1/4-res soft-knee bright pass (`fs_bloom_extract`)
// - 9-tap separable Gaussian blur (`fs_bloom_blur_h`, `fs_bloom_blur_v`)
// - Filmic cartoon tone-mapping + HDR bloom + subtle vibrance + vignette + boost radial zoom-blur (`fs_post`)
// - Premultiplied HDR->LDR overlay blit for 4x MSAA garage showroom (`fs_overlay_blit`)

struct PostParams {
    // x = inv_width, y = inv_height, z = boost_fx (0..1), w = bloom_strength
    params: vec4<f32>,
};
@group(0) @binding(0) var<uniform> post: PostParams;
@group(0) @binding(1) var scene_tex: texture_2d<f32>;
@group(0) @binding(2) var bloom_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_full(@builtin(vertex_index) vi: u32) -> VOut {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let p = pos[vi];
    var o: VOut;
    o.clip = vec4<f32>(p, 0.0, 1.0);
    o.uv = vec2<f32>(p.x * 0.5 + 0.5, 0.5 - p.y * 0.5);
    return o;
}

// Soft-knee bright pass at 1/4 resolution: only hot highlights (flames, sparks, explosions, sun halo, glints) bloom.
@fragment
fn fs_bloom_extract(in: VOut) -> @location(0) vec4<f32> {
    let dx = post.params.xy * 0.5;
    // 4-tap box downsample reduces aliasing / fireflies
    let c0 = textureSample(scene_tex, samp, in.uv + vec2<f32>(-dx.x, -dx.y)).rgb;
    let c1 = textureSample(scene_tex, samp, in.uv + vec2<f32>( dx.x, -dx.y)).rgb;
    let c2 = textureSample(scene_tex, samp, in.uv + vec2<f32>(-dx.x,  dx.y)).rgb;
    let c3 = textureSample(scene_tex, samp, in.uv + vec2<f32>( dx.x,  dx.y)).rgb;
    let c = min((c0 + c1 + c2 + c3) * 0.25, vec3<f32>(4.0));
    let luma = max(c.r, max(c.g, c.b));
    let threshold = 0.98;
    let knee = 0.35;
    let soft = clamp(luma - threshold + knee, 0.0, 2.0 * knee);
    let contrib = max(luma - threshold, (soft * soft) / (4.0 * knee + 1e-5)) / max(luma, 1e-4);
    return vec4<f32>(c * clamp(contrib, 0.0, 2.0), 1.0);
}

fn blur_1d(uv: vec2<f32>, step_dir: vec2<f32>) -> vec3<f32> {
    var acc = textureSample(scene_tex, samp, uv).rgb * 0.22702703;
    acc += (textureSample(scene_tex, samp, uv + step_dir * 1.3846154).rgb
          + textureSample(scene_tex, samp, uv - step_dir * 1.3846154).rgb) * 0.31621622;
    acc += (textureSample(scene_tex, samp, uv + step_dir * 3.2307692).rgb
          + textureSample(scene_tex, samp, uv - step_dir * 3.2307692).rgb) * 0.07027027;
    return acc;
}

@fragment
fn fs_bloom_blur_h(in: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(blur_1d(in.uv, vec2<f32>(post.params.x * 1.6, 0.0)), 1.0);
}

@fragment
fn fs_bloom_blur_v(in: VOut) -> @location(0) vec4<f32> {
    return vec4<f32>(blur_1d(in.uv, vec2<f32>(0.0, post.params.y * 1.6)), 1.0);
}

// Filmic highlight roll-off tailored for bright cartoon palettes:
// keeps midtones (0..0.82) crisp and vibrant while rolling off HDR bloom/flames smoothly without hard white clipping.
fn cartoon_tonemap(x: vec3<f32>) -> vec3<f32> {
    let a = max(x, vec3<f32>(0.0));
    let soft = a * (1.0 + a * 0.22) / (1.0 + a * 0.92);
    return mix(clamp(a, vec3<f32>(0.0), vec3<f32>(1.0)), soft, smoothstep(0.55, 1.35, max(a.r, max(a.g, a.b))));
}

@fragment
fn fs_post(in: VOut) -> @location(0) vec4<f32> {
    let boost = post.params.z;
    var hdr = textureSample(scene_tex, samp, in.uv).rgb;

    // Dynamic peripheral radial zoom-blur during turbo boosts / high speed (>130 km/h)
    if (boost > 0.02) {
        let from_center = in.uv - vec2<f32>(0.5, 0.56);
        let dist = length(from_center);
        let edge_mask = smoothstep(0.24, 0.72, dist) * boost;
        if (edge_mask > 0.005) {
            let dir = from_center * (0.024 * edge_mask);
            let s1 = textureSample(scene_tex, samp, in.uv - dir * 0.35).rgb;
            let s2 = textureSample(scene_tex, samp, in.uv - dir * 0.70).rgb;
            let s3 = textureSample(scene_tex, samp, in.uv - dir * 1.05).rgb;
            hdr = mix(hdr, (hdr + s1 + s2 + s3) * 0.25, 0.65 * edge_mask);
        }
    }

    let bloom = textureSample(bloom_tex, samp, in.uv).rgb;
    var col = hdr + bloom * post.params.w;

    // Smooth cartoon HDR tone-mapping
    col = cartoon_tonemap(col);

    // Subtle vibrance lift (boosts muted tones slightly while keeping vivid reds/blues natural)
    let luma = dot(col, vec3<f32>(0.299, 0.587, 0.114));
    let sat = max(col.r, max(col.g, col.b)) - min(col.r, min(col.g, col.b));
    let vib = (1.0 - sat) * 0.10;
    col = clamp(mix(vec3<f32>(luma), col, 1.0 + vib), vec3<f32>(0.0), vec3<f32>(1.0));

    // Gentle cinematic corner vignette
    let v = in.uv - vec2<f32>(0.5, 0.5);
    let vig = 1.0 - dot(v, v) * (0.20 + boost * 0.12);
    col *= clamp(vig, 0.76, 1.0);

    return vec4<f32>(col, 1.0);
}

// Premultiplied HDR->LDR blit for the 4x MSAA garage showroom overlay.
@fragment
fn fs_overlay_blit(in: VOut) -> @location(0) vec4<f32> {
    let s = textureSample(scene_tex, samp, in.uv);
    let a = clamp(s.a, 0.0, 1.0);
    if (a < 0.002) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let straight = s.rgb / a;
    let mapped = cartoon_tonemap(straight);
    return vec4<f32>(mapped * a, a);
}
