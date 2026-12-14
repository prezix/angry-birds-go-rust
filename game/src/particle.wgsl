// XGS sprite particles (crate::particles): world-space quads, texture x vertex colour, HDR additive glow.
struct Camera {
    view_proj: mat4x4<f32>,
    light_vp: mat4x4<f32>,
    eye: vec4<f32>,
    fog: vec4<f32>,
    sun: vec4<f32>,
    baked_fog: vec4<f32>,
    baked_range: vec4<f32>,
    cam_right: vec4<f32>,
    cam_up: vec4<f32>,
};
@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

struct VIn {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) colour: vec4<f32>,
};

struct VOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) colour: vec4<f32>,
};

@vertex
fn vs_particle(in: VIn) -> VOut {
    var out: VOut;
    out.clip = cam.view_proj * vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    out.colour = in.colour;
    return out;
}

// BaseParticle* (SrcAlpha, OneMinusSrcAlpha)
@fragment
fn fs_particle(in: VOut) -> @location(0) vec4<f32> {
    return textureSample(tex, samp, in.uv) * in.colour;
}

// *Additive* (SrcAlpha, One): HDR lift so sparks, boost flames, explosions & fireworks cast soft bloom halos.
@fragment
fn fs_particle_add(in: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv) * in.colour;
    return vec4<f32>(t.rgb * 1.45, t.a);
}

// BP_preMultiAlpha (One, OneMinusSrcAlpha): the vertex alpha scales the whole texel
@fragment
fn fs_particle_premul(in: VOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex, samp, in.uv) * in.colour;
    return vec4<f32>(t.rgb * in.colour.a, t.a);
}
