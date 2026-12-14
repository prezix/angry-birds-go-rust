//! 3D HDR mesh renderer:
//! - Real-time 1024x1024 PCF 3x3 directional sun shadow map
//! - 4x MSAA Rgba16Float HDR rendering + 16x anisotropic filtering
//! - View-space spherical matcaps (Glossy / Metal / Gold / Gem) + Fresnel rim lighting
//! - Painted 3D skydome, animated ocean water, wind-swaying foliage/flags
//! - Grounded soft contact shadows, road tire skid marks & translucent Fresnel shields/blasts
//! - 1/4-res dual-pass Gaussian HDR Bloom + Filmic cartoon tone-mapping + Boost radial zoom-blur
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use std::path::Path;
use std::time::Instant;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Vertex3 {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
}

#[derive(Default, Clone)]
pub struct MeshData {
    pub vertices: Vec<Vertex3>,
    pub indices: Vec<u32>,
}

impl MeshData {
    /// Appends `other` transformed by `m` (positions as points, normals as directions).
    pub fn append(&mut self, other: &MeshData, m: Mat4) {
        let base = self.vertices.len() as u32;
        for v in &other.vertices {
            let p = m.transform_point3(Vec3::from(v.pos));
            let n = m
                .transform_vector3(Vec3::from(v.normal))
                .normalize_or_zero();
            self.vertices.push(Vertex3 {
                pos: p.to_array(),
                normal: n.to_array(),
                color: v.color,
            });
        }
        self.indices.extend(other.indices.iter().map(|i| i + base));
    }
}

/// Textured vertex: the plain vertex plus texture coordinates.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct TVertex3 {
    pub pos: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 4],
    pub uv: [f32; 2],
}

#[derive(Default, Clone)]
pub struct TexMeshData {
    pub vertices: Vec<TVertex3>,
    pub indices: Vec<u32>,
}

/// Surface material class for dynamic 3D models (matches Angry Birds Go!'s `ABG_CAR1_{Flat,Glossy,Metal}` & IBL matcaps).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SurfaceStyle {
    #[default]
    Flat,
    Glossy,
    Metal,
    Gold,
    Gem,
}

impl SurfaceStyle {
    /// `[style_slot, spec_strength, rim_strength, matcap_blend]` passed to `fs_tex`.
    pub fn params(self) -> [f32; 4] {
        match self {
            SurfaceStyle::Flat => [0.0, 0.14, 0.22, 0.0],
            SurfaceStyle::Glossy => [1.0, 0.44, 0.36, 0.52],
            SurfaceStyle::Metal => [2.0, 0.70, 0.42, 0.72],
            SurfaceStyle::Gold => [3.0, 0.80, 0.46, 0.78],
            SurfaceStyle::Gem => [4.0, 0.88, 0.58, 0.68],
        }
    }
}

/// A texture uploaded to the 3D renderer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TexId(pub usize);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MeshId(pub usize);

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct InstanceRaw {
    model: [[f32; 4]; 4],
    tint: [f32; 4],
    mat: [f32; 4],
}

#[derive(Clone, Copy)]
pub struct Draw3d {
    pub mesh: MeshId,
    pub model: Mat4,
    pub tint: [f32; 4],
}

pub struct Camera {
    pub view_proj: Mat4,
    pub eye: Vec3,
}

pub struct World {
    pub camera: Camera,
    pub draws: Vec<Draw3d>,
    pub sky: [f32; 3],
    pub fog_density: f32,
    pub sun_dir: Vec3,
    /// Draw over what is already in the target (a 3D view inside a 2D screen) instead of clearing to the sky.
    pub overlay: bool,
    /// XGS sprite particles (crate::particles), drawn after the meshes with depth test and no depth write.
    pub particles: Vec<crate::particles::Batch>,
    /// Dynamic boost/high-speed post-FX intensity (0.0..1.0): drives subtle radial zoom-blur & bloom surge.
    pub boost_fx: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraRaw {
    view_proj: [[f32; 4]; 4],
    light_vp: [[f32; 4]; 4],
    eye: [f32; 4],
    fog: [f32; 4],
    sun: [f32; 4],
    /// Scene fog of the original track shaders (`shaders.xmat` scene record): rgb, max amount.
    baked_fog: [f32; 4],
    /// x = fog start, y = fog end (metres from the eye).
    baked_range: [f32; 4],
    /// Camera right axis (.xyz) for view-space spherical matcaps.
    cam_right: [f32; 4],
    /// Camera up axis (.xyz) for view-space spherical matcaps.
    cam_up: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PostRaw {
    params: [f32; 4], // inv_w, inv_h, boost_fx, bloom_strength
}

/// Fog of the original ENV track shaders (`ABG_ENV1_Track` / `Terrain`): `colour * (1 - f) + fog * f` with
/// `f = clamp((dist - start) / (end - start), 0, 1) * max` (vertex shader 0971 of shaders.xmat).
#[derive(Clone, Copy, Debug)]
pub struct BakedFog {
    pub colour: [f32; 3],
    pub max: f32,
    pub start: f32,
    pub end: f32,
}

impl Default for BakedFog {
    fn default() -> Self {
        // theme002_run000 values, used when the scene record is not available
        BakedFog {
            colour: [0.180392, 0.262745, 1.0],
            max: 0.25,
            start: 50.0,
            end: 600.0,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum MeshKind {
    Plain,
    Textured,
    Baked,
    Water,
    Wind,
    Sky,
    Shadow,
    Translucent,
}

impl MeshKind {
    /// Draw pass bucket: 0 = Sky, 1 = Opaque, 2 = Ground Shadows / Skids, 3 = Translucent Shields/Blasts.
    fn layer(self) -> u8 {
        match self {
            MeshKind::Sky => 0,
            MeshKind::Plain
            | MeshKind::Textured
            | MeshKind::Baked
            | MeshKind::Water
            | MeshKind::Wind => 1,
            MeshKind::Shadow => 2,
            MeshKind::Translucent => 3,
        }
    }

    fn casts_shadow(self) -> bool {
        matches!(self, MeshKind::Textured | MeshKind::Plain)
    }
}

struct GpuMesh {
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    index_count: u32,
    texture: Option<usize>,
    kind: MeshKind,
    style: SurfaceStyle,
}

struct Targets {
    depth_view: wgpu::TextureView,
    _depth_tex: wgpu::Texture,
    msaa_view: wgpu::TextureView,
    _msaa_tex: wgpu::Texture,
    hdr_view: wgpu::TextureView,
    _hdr_tex: wgpu::Texture,
    bloom_a_view: wgpu::TextureView,
    _bloom_a_tex: wgpu::Texture,
    bloom_b_view: wgpu::TextureView,
    _bloom_b_tex: wgpu::Texture,
    bg_extract: wgpu::BindGroup,
    bg_blur_h: wgpu::BindGroup,
    bg_blur_v: wgpu::BindGroup,
    bg_post: wgpu::BindGroup,
    width: u32,
    height: u32,
    bloom_w: u32,
    bloom_h: u32,
}

const MSAA_SAMPLES: u32 = 4;
const SHADOW_SIZE: u32 = 1024;
const HDR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const INSTANCE_STRIDE: u64 = std::mem::size_of::<InstanceRaw>() as u64;
const MATCAP_TILE: u32 = 64;

fn premul_blend() -> wgpu::BlendState {
    let c = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::One,
        dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState { color: c, alpha: c }
}

/// Procedural fallback 256x64 4-slot spherical matcap atlas (Glossy, Metal, Gold, Gem).
fn default_matcap_atlas() -> Vec<u8> {
    let w = MATCAP_TILE * 4;
    let h = MATCAP_TILE;
    let mut out = vec![0u8; (w * h * 4) as usize];
    for slot in 0..4u32 {
        for y in 0..h {
            for x in 0..MATCAP_TILE {
                let nx = (x as f32 + 0.5) / MATCAP_TILE as f32 * 2.0 - 1.0;
                let ny = 1.0 - (y as f32 + 0.5) / h as f32 * 2.0;
                let r2 = (nx * nx + ny * ny).min(0.999);
                let nz = (1.0 - r2).sqrt();
                let n = Vec3::new(nx, ny, nz).normalize();
                let l = Vec3::new(-0.35, 0.55, 0.76).normalize();
                let ndl = n.dot(l).max(0.0);
                let spec = n.dot((l + Vec3::Z).normalize()).max(0.0);
                let rim = (1.0 - nz).powf(2.4);
                let rgb = match slot {
                    0 => {
                        let band = 0.42 + 0.45 * ndl + spec.powf(24.0) * 0.9 + rim * 0.35;
                        [band, band, band]
                    }
                    1 => {
                        let band = 0.25 + 0.55 * (n.y * 0.5 + 0.5) + spec.powf(18.0) * 0.95;
                        [band * 0.95, band * 0.98, band * 1.05]
                    }
                    2 => {
                        let g = 0.35 + 0.65 * ndl + spec.powf(16.0) * 0.9;
                        [
                            (g * 1.25).min(1.0),
                            (g * 0.85 + spec.powf(22.0) * 0.35).min(1.0),
                            (g * 0.22 + spec.powf(32.0) * 0.55).min(1.0),
                        ]
                    }
                    _ => {
                        let c = 0.35 + 0.5 * ndl + spec.powf(28.0) * 1.0 + rim * 0.5;
                        [(c * 0.82).min(1.0), (c * 0.96).min(1.0), c.min(1.0)]
                    }
                };
                let o = ((y * w + slot * MATCAP_TILE + x) * 4) as usize;
                out[o] = (rgb[0].clamp(0.0, 1.0) * 255.0) as u8;
                out[o + 1] = (rgb[1].clamp(0.0, 1.0) * 255.0) as u8;
                out[o + 2] = (rgb[2].clamp(0.0, 1.0) * 255.0) as u8;
                out[o + 3] = 255;
            }
        }
    }
    out
}

/// Soft procedural radial-Gaussian contact shadow texture (64x64).
fn shadow_blob_rgba() -> (u32, u32, Vec<u8>) {
    let sz = 64u32;
    let mut out = vec![0u8; (sz * sz * 4) as usize];
    for y in 0..sz {
        for x in 0..sz {
            let u = (x as f32 + 0.5) / sz as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / sz as f32 * 2.0 - 1.0;
            let d2 = u * u + v * v;
            let a = if d2 >= 1.0 {
                0.0
            } else {
                let edge = 1.0 - d2;
                (edge * edge * (0.82 + 0.18 * edge)).clamp(0.0, 1.0)
            };
            let o = ((y * sz + x) * 4) as usize;
            out[o] = 18;
            out[o + 1] = 22;
            out[o + 2] = 36;
            out[o + 3] = (a * 255.0) as u8;
        }
    }
    (sz, sz, out)
}

/// Computes a texel-snapped directional sun orthographic view-projection matrix focused around `center`.
fn compute_light_vp(center: Vec3, sun_dir: Vec3) -> Mat4 {
    let dir = sun_dir.normalize_or_zero();
    let dir = if dir.length_squared() < 0.01 {
        Vec3::new(-0.45, -0.8, -0.35).normalize()
    } else {
        dir
    };
    let up = if dir.y.abs() > 0.94 { Vec3::Z } else { Vec3::Y };
    let half = 24.0f32; // 48 m x 48 m box around player kart & road ahead
    let texel = (half * 2.0) / SHADOW_SIZE as f32;
    let base_view = Mat4::look_at_rh(center - dir * 55.0, center, up);
    let ls = base_view.transform_point3(center);
    let snap_x = (ls.x / texel).floor() * texel - ls.x;
    let snap_y = (ls.y / texel).floor() * texel - ls.y;
    let proj = Mat4::orthographic_rh(
        -half - snap_x,
        half - snap_x,
        -half - snap_y,
        half - snap_y,
        1.0,
        130.0,
    );
    proj * base_view
}

pub struct Scene3d {
    device: wgpu::Device,
    queue: wgpu::Queue,
    shadow_plain_pipeline: wgpu::RenderPipeline,
    shadow_tex_pipeline: wgpu::RenderPipeline,
    pipeline: wgpu::RenderPipeline,
    translucent_pipeline: wgpu::RenderPipeline,
    tex_pipeline: wgpu::RenderPipeline,
    baked_pipeline: wgpu::RenderPipeline,
    water_pipeline: wgpu::RenderPipeline,
    wind_pipeline: wgpu::RenderPipeline,
    sky_pipeline: wgpu::RenderPipeline,
    shadow_pipeline: wgpu::RenderPipeline,
    bloom_extract_pipeline: wgpu::RenderPipeline,
    bloom_h_pipeline: wgpu::RenderPipeline,
    bloom_v_pipeline: wgpu::RenderPipeline,
    post_pipeline: wgpu::RenderPipeline,
    overlay_blit_pipeline: wgpu::RenderPipeline,
    baked_fog: BakedFog,
    tex_bgl: wgpu::BindGroupLayout,
    post_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    clamp_sampler: wgpu::Sampler,
    textures: Vec<wgpu::BindGroup>,
    camera_buf: wgpu::Buffer,
    camera_bg: wgpu::BindGroup,
    shadow_cam_bg: wgpu::BindGroup,
    post_buf: wgpu::Buffer,
    matcap_tex: wgpu::Texture,
    _shadow_map_tex: wgpu::Texture,
    shadow_map_view: wgpu::TextureView,
    meshes: Vec<GpuMesh>,
    shadow_mesh_id: Option<MeshId>,
    inst_buf: wgpu::Buffer,
    inst_cap: u64,
    targets: Option<Targets>,
    /// [blend][no_z]: alpha, additive, premultiplied x depth-tested, NoZ
    particle_pipelines: Vec<wgpu::RenderPipeline>,
    particle_buf: wgpu::Buffer,
    particle_cap: u64,
    particle_tex: std::collections::HashMap<Option<std::path::PathBuf>, Option<TexId>>,
    start: Instant,
}

impl Scene3d {
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        target_format: wgpu::TextureFormat,
    ) -> Self {
        let shadow_cam_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow camera bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
                    count: None,
                },
            ],
        });
        let camera_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera ubo"),
            size: std::mem::size_of::<CameraRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_cam_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow camera bg"),
            layout: &shadow_cam_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buf.as_entire_binding(),
            }],
        });
        let matcap_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("matcap atlas"),
            size: wgpu::Extent3d {
                width: MATCAP_TILE * 4,
                height: MATCAP_TILE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let fallback_mc = default_matcap_atlas();
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &matcap_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &fallback_mc,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(MATCAP_TILE * 4 * 4),
                rows_per_image: Some(MATCAP_TILE),
            },
            wgpu::Extent3d {
                width: MATCAP_TILE * 4,
                height: MATCAP_TILE,
                depth_or_array_layers: 1,
            },
        );
        let matcap_view = matcap_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let shadow_map_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("sun shadow map"),
            size: wgpu::Extent3d {
                width: SHADOW_SIZE,
                height: SHADOW_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let shadow_map_view = shadow_map_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let shadow_cmp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow pcf sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let clamp_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("clamp linear sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let camera_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera bg"),
            layout: &camera_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&matcap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&clamp_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&shadow_map_view),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&shadow_cmp_sampler),
                },
            ],
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow pass layout"),
            bind_group_layouts: &[Some(&shadow_cam_bgl)],
            immediate_size: 0,
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh layout"),
            bind_group_layouts: &[Some(&camera_bgl)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mesh shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("mesh.wgsl").into()),
        });
        let vertex_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 2,
            },
        ];
        let inst_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 0,
                shader_location: 3,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 16,
                shader_location: 4,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 32,
                shader_location: 5,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 48,
                shader_location: 6,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 64,
                shader_location: 7,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 80,
                shader_location: 9,
            },
        ];
        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh texture bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let tex_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh tex layout"),
            bind_group_layouts: &[Some(&camera_bgl), Some(&tex_bgl)],
            immediate_size: 0,
        });
        let tvertex_attrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 24,
                shader_location: 2,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 40,
                shader_location: 8,
            },
        ];
        // 16x anisotropic filtering keeps tracks, grass, bridges & kart decals crisp at grazing angles
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("mesh sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        });
        let msaa_state = wgpu::MultisampleState {
            count: MSAA_SAMPLES,
            mask: !0,
            alpha_to_coverage_enabled: false,
        };
        let depth_opaque = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: Default::default(),
        };
        let depth_shadow_map = wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 2.0,
                clamp: 0.0,
            },
        };

        let shadow_plain_pipeline =
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("shadow depth plain"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_shadow_plain"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<Vertex3>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &vertex_attrs,
                        }),
                        Some(wgpu::VertexBufferLayout {
                            array_stride: INSTANCE_STRIDE,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &inst_attrs,
                        }),
                    ],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(depth_shadow_map.clone()),
                multisample: wgpu::MultisampleState::default(),
                fragment: None,
                multiview_mask: None,
                cache: None,
            });
        let shadow_tex_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow depth tex"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_shadow_tex"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<TVertex3>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &tvertex_attrs,
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: INSTANCE_STRIDE,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &inst_attrs,
                    }),
                ],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(depth_shadow_map),
            multisample: wgpu::MultisampleState::default(),
            fragment: None,
            multiview_mask: None,
            cache: None,
        });

        let make_plain = |label: &str,
                          fs: &str,
                          blend: Option<wgpu::BlendState>,
                          depth: wgpu::DepthStencilState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<Vertex3>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &vertex_attrs,
                        }),
                        Some(wgpu::VertexBufferLayout {
                            array_stride: INSTANCE_STRIDE,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &inst_attrs,
                        }),
                    ],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(depth),
                multisample: msaa_state,
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let make_tex = |label: &str,
                        vs: &str,
                        fs: &str,
                        blend: Option<wgpu::BlendState>,
                        depth: wgpu::DepthStencilState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&tex_layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[
                        Some(wgpu::VertexBufferLayout {
                            array_stride: std::mem::size_of::<TVertex3>() as u64,
                            step_mode: wgpu::VertexStepMode::Vertex,
                            attributes: &tvertex_attrs,
                        }),
                        Some(wgpu::VertexBufferLayout {
                            array_stride: INSTANCE_STRIDE,
                            step_mode: wgpu::VertexStepMode::Instance,
                            attributes: &inst_attrs,
                        }),
                    ],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: Some(depth),
                multisample: msaa_state,
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: HDR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let pipeline = make_plain("mesh pipeline", "fs_main", None, depth_opaque.clone());
        let translucent_pipeline = make_plain(
            "mesh translucent pipeline",
            "fs_translucent",
            Some(premul_blend()),
            wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            },
        );
        let tex_pipeline =
            make_tex("mesh tex pipeline", "vs_tex", "fs_tex", None, depth_opaque.clone());
        let baked_pipeline = make_tex(
            "mesh baked pipeline",
            "vs_tex",
            "fs_baked",
            None,
            depth_opaque.clone(),
        );
        let water_pipeline = make_tex(
            "mesh water pipeline",
            "vs_tex",
            "fs_water",
            None,
            depth_opaque.clone(),
        );
        let wind_pipeline =
            make_tex("mesh wind pipeline", "vs_wind", "fs_baked", None, depth_opaque);
        let sky_pipeline = make_tex(
            "mesh sky pipeline",
            "vs_sky",
            "fs_sky",
            None,
            wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            },
        );
        let shadow_pipeline = make_tex(
            "mesh shadow pipeline",
            "vs_tex",
            "fs_shadow",
            Some(premul_blend()),
            wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: wgpu::DepthBiasState {
                    constant: -2,
                    slope_scale: -1.5,
                    clamp: 0.0,
                },
            },
        );

        // Post-processing & HDR Bloom pipelines
        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let post_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post ubo"),
            size: std::mem::size_of::<PostRaw>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let post_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post layout"),
            bind_group_layouts: &[Some(&post_bgl)],
            immediate_size: 0,
        });
        let post_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("post.wgsl").into()),
        });
        let make_post = |label: &str,
                         fs: &str,
                         format: wgpu::TextureFormat,
                         blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&post_layout),
                vertex: wgpu::VertexState {
                    module: &post_module,
                    entry_point: Some("vs_full"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    cull_mode: None,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &post_module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let bloom_extract_pipeline =
            make_post("bloom extract", "fs_bloom_extract", HDR_FORMAT, None);
        let bloom_h_pipeline = make_post("bloom blur h", "fs_bloom_blur_h", HDR_FORMAT, None);
        let bloom_v_pipeline = make_post("bloom blur v", "fs_bloom_blur_v", HDR_FORMAT, None);
        let post_pipeline = make_post("post composite", "fs_post", target_format, None);
        let overlay_blit_pipeline = make_post(
            "overlay hdr blit",
            "fs_overlay_blit",
            target_format,
            Some(premul_blend()),
        );

        let pmodule = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("particle shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("particle.wgsl").into()),
        });
        let pattrs = [
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x3,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 12,
                shader_location: 1,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 20,
                shader_location: 2,
            },
        ];
        let mut particle_pipelines = Vec::new();
        for blend in 0..3 {
            for no_z in [false, true] {
                let (src, dst, fs) = match blend {
                    0 => (
                        wgpu::BlendFactor::SrcAlpha,
                        wgpu::BlendFactor::OneMinusSrcAlpha,
                        "fs_particle",
                    ),
                    1 => (
                        wgpu::BlendFactor::SrcAlpha,
                        wgpu::BlendFactor::One,
                        "fs_particle_add",
                    ),
                    _ => (
                        wgpu::BlendFactor::One,
                        wgpu::BlendFactor::OneMinusSrcAlpha,
                        "fs_particle_premul",
                    ),
                };
                let comp = wgpu::BlendComponent {
                    src_factor: src,
                    dst_factor: dst,
                    operation: wgpu::BlendOperation::Add,
                };
                particle_pipelines.push(device.create_render_pipeline(
                    &wgpu::RenderPipelineDescriptor {
                        label: Some("particle pipeline"),
                        layout: Some(&tex_layout),
                        vertex: wgpu::VertexState {
                            module: &pmodule,
                            entry_point: Some("vs_particle"),
                            compilation_options: Default::default(),
                            buffers: &[Some(wgpu::VertexBufferLayout {
                                array_stride: std::mem::size_of::<crate::particles::PVertex>()
                                    as u64,
                                step_mode: wgpu::VertexStepMode::Vertex,
                                attributes: &pattrs,
                            })],
                        },
                        primitive: wgpu::PrimitiveState {
                            topology: wgpu::PrimitiveTopology::TriangleList,
                            cull_mode: None,
                            ..Default::default()
                        },
                        depth_stencil: Some(wgpu::DepthStencilState {
                            format: DEPTH_FORMAT,
                            depth_write_enabled: Some(false),
                            depth_compare: Some(if no_z {
                                wgpu::CompareFunction::Always
                            } else {
                                wgpu::CompareFunction::Less
                            }),
                            stencil: Default::default(),
                            bias: Default::default(),
                        }),
                        multisample: msaa_state,
                        fragment: Some(wgpu::FragmentState {
                            module: &pmodule,
                            entry_point: Some(fs),
                            compilation_options: Default::default(),
                            targets: &[Some(wgpu::ColorTargetState {
                                format: HDR_FORMAT,
                                blend: Some(wgpu::BlendState {
                                    color: comp,
                                    alpha: comp,
                                }),
                                write_mask: wgpu::ColorWrites::COLOR,
                            })],
                        }),
                        multiview_mask: None,
                        cache: None,
                    },
                ));
            }
        }
        let particle_cap = 4096u64;
        let particle_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("particle vertices"),
            size: particle_cap * std::mem::size_of::<crate::particles::PVertex>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let inst_cap = 256;
        let inst_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh instances"),
            size: inst_cap * INSTANCE_STRIDE,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Scene3d {
            device,
            queue,
            shadow_plain_pipeline,
            shadow_tex_pipeline,
            pipeline,
            translucent_pipeline,
            tex_pipeline,
            baked_pipeline,
            water_pipeline,
            wind_pipeline,
            sky_pipeline,
            shadow_pipeline,
            bloom_extract_pipeline,
            bloom_h_pipeline,
            bloom_v_pipeline,
            post_pipeline,
            overlay_blit_pipeline,
            baked_fog: BakedFog::default(),
            tex_bgl,
            post_bgl,
            sampler,
            clamp_sampler,
            textures: Vec::new(),
            camera_buf,
            camera_bg,
            shadow_cam_bg,
            post_buf,
            matcap_tex,
            _shadow_map_tex: shadow_map_tex,
            shadow_map_view,
            meshes: Vec::new(),
            shadow_mesh_id: None,
            inst_buf,
            inst_cap,
            targets: None,
            particle_pipelines,
            particle_buf,
            particle_cap,
            particle_tex: Default::default(),
            start: Instant::now(),
        }
    }

    /// Loads the authentic Rovio IBL spherical matcap textures (`abk_{glossy,metal,gold,gem}_shade.png`)
    /// from `assets_root/textures/effects/ibl` into the GPU matcap atlas. Missing slots keep their fallback.
    pub fn load_matcaps(&mut self, assets_root: &Path) {
        let ibl = assets_root.join("textures/effects/ibl");
        let files = [
            "abk_glossy_shade.png",
            "abk_metal_shade.png",
            "abk_gold_shade.png",
            "abk_gem_shade.png",
        ];
        let mut atlas = default_matcap_atlas();
        let w = MATCAP_TILE * 4;
        let mut loaded = false;
        for (slot, name) in files.iter().enumerate() {
            let Ok(img) = image::open(ibl.join(name)) else {
                continue;
            };
            let resized = image::imageops::resize(
                &img.to_rgba8(),
                MATCAP_TILE,
                MATCAP_TILE,
                image::imageops::FilterType::Triangle,
            );
            let raw = resized.as_raw();
            for y in 0..MATCAP_TILE {
                let dst_row = ((y * w + slot as u32 * MATCAP_TILE) * 4) as usize;
                let src_row = (y * MATCAP_TILE * 4) as usize;
                atlas[dst_row..dst_row + (MATCAP_TILE * 4) as usize]
                    .copy_from_slice(&raw[src_row..src_row + (MATCAP_TILE * 4) as usize]);
            }
            loaded = true;
        }
        if loaded {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.matcap_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &atlas,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(MATCAP_TILE),
                },
                wgpu::Extent3d {
                    width: w,
                    height: MATCAP_TILE,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Cached unit XZ quad (-0.5..0.5) with a soft radial contact shadow / skid decal texture.
    pub fn shadow_mesh(&mut self) -> MeshId {
        if let Some(id) = self.shadow_mesh_id {
            return id;
        }
        let (w, h, rgba) = shadow_blob_rgba();
        let tex = self.add_texture_with_sampler(w, h, rgba, true);
        let data = TexMeshData {
            vertices: vec![
                TVertex3 {
                    pos: [-0.5, 0.0, -0.5],
                    normal: [0.0, 1.0, 0.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [0.0, 0.0],
                },
                TVertex3 {
                    pos: [0.5, 0.0, -0.5],
                    normal: [0.0, 1.0, 0.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [1.0, 0.0],
                },
                TVertex3 {
                    pos: [0.5, 0.0, 0.5],
                    normal: [0.0, 1.0, 0.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [1.0, 1.0],
                },
                TVertex3 {
                    pos: [-0.5, 0.0, 0.5],
                    normal: [0.0, 1.0, 0.0],
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: [0.0, 1.0],
                },
            ],
            indices: vec![0, 1, 2, 0, 2, 3],
        };
        let id = self.add_tex_mesh_kind(&data, tex, MeshKind::Shadow, SurfaceStyle::Flat);
        self.shadow_mesh_id = Some(id);
        id
    }

    /// The sprite sheet of a particle batch, uploaded on first use (a white texel when the png is missing).
    fn particle_texture(&mut self, path: &Option<std::path::PathBuf>) -> Option<TexId> {
        if let Some(t) = self.particle_tex.get(path) {
            return *t;
        }
        let img = path
            .as_ref()
            .and_then(|p| image::open(p).ok())
            .map(|i| i.to_rgba8());
        let id = match img {
            Some(i) => {
                let (w, h) = i.dimensions();
                Some(self.add_texture_with_sampler(w, h, i.into_raw(), true))
            }
            None => Some(self.add_texture_with_sampler(1, 1, vec![255; 4], true)),
        };
        self.particle_tex.insert(path.clone(), id);
        id
    }

    pub fn add_mesh(&mut self, data: &MeshData) -> MeshId {
        self.add_plain_mesh_kind(data, MeshKind::Plain)
    }

    /// Alpha-blended Fresnel-glowing mesh (shields, bubbles, explosion shockwaves).
    pub fn add_translucent_mesh(&mut self, data: &MeshData) -> MeshId {
        self.add_plain_mesh_kind(data, MeshKind::Translucent)
    }

    fn add_plain_mesh_kind(&mut self, data: &MeshData, kind: MeshKind) -> MeshId {
        use wgpu::util::DeviceExt;
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh vertices"),
                contents: bytemuck::cast_slice(&data.vertices),
                usage: wgpu::BufferUsages::VERTEX,
            });
        let indices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("mesh indices"),
                contents: bytemuck::cast_slice(&data.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        self.meshes.push(GpuMesh {
            vertices,
            indices,
            index_count: data.indices.len() as u32,
            texture: None,
            kind,
            style: SurfaceStyle::Flat,
        });
        MeshId(self.meshes.len() - 1)
    }

    /// Uploads an RGBA8 image (straight alpha) with a CPU-built mip chain.
    pub fn add_texture(&mut self, w: u32, h: u32, rgba: Vec<u8>) -> TexId {
        self.add_texture_with_sampler(w, h, rgba, false)
    }

    fn add_texture_with_sampler(&mut self, w: u32, h: u32, rgba: Vec<u8>, clamp: bool) -> TexId {
        let mips = 32 - w.max(h).leading_zeros();
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("3d texture"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let (mut lw, mut lh, mut data) = (w, h, rgba);
        for level in 0..mips {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: level,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(lw * 4),
                    rows_per_image: Some(lh),
                },
                wgpu::Extent3d {
                    width: lw,
                    height: lh,
                    depth_or_array_layers: 1,
                },
            );
            if level + 1 < mips {
                let (nw, nh) = ((lw / 2).max(1), (lh / 2).max(1));
                let mut next = vec![0u8; (nw * nh * 4) as usize];
                for y in 0..nh {
                    for x in 0..nw {
                        let mut acc = [0u32; 4];
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            let (sx, sy) = (((x * 2 + dx).min(lw - 1)), ((y * 2 + dy).min(lh - 1)));
                            let i = ((sy * lw + sx) * 4) as usize;
                            for c in 0..4 {
                                acc[c] += data[i + c] as u32;
                            }
                        }
                        let o = ((y * nw + x) * 4) as usize;
                        for c in 0..4 {
                            next[o + c] = ((acc[c] + 2) / 4) as u8;
                        }
                    }
                }
                lw = nw;
                lh = nh;
                data = next;
            }
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("3d texture bg"),
            layout: &self.tex_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(if clamp {
                        &self.clamp_sampler
                    } else {
                        &self.sampler
                    }),
                },
            ],
        });
        self.textures.push(bind);
        TexId(self.textures.len() - 1)
    }

    pub fn add_tex_mesh(&mut self, data: &TexMeshData, texture: TexId) -> MeshId {
        self.add_tex_mesh_kind(data, texture, MeshKind::Textured, SurfaceStyle::Glossy)
    }

    pub fn add_styled_tex_mesh(
        &mut self,
        data: &TexMeshData,
        texture: TexId,
        style: SurfaceStyle,
    ) -> MeshId {
        self.add_tex_mesh_kind(data, texture, MeshKind::Textured, style)
    }

    pub fn add_baked_mesh(&mut self, data: &TexMeshData, texture: TexId) -> MeshId {
        self.add_tex_mesh_kind(data, texture, MeshKind::Baked, SurfaceStyle::Flat)
    }

    pub fn add_water_mesh(&mut self, data: &TexMeshData, texture: TexId) -> MeshId {
        self.add_tex_mesh_kind(data, texture, MeshKind::Water, SurfaceStyle::Flat)
    }

    pub fn add_wind_mesh(&mut self, data: &TexMeshData, texture: TexId) -> MeshId {
        self.add_tex_mesh_kind(data, texture, MeshKind::Wind, SurfaceStyle::Flat)
    }

    pub fn add_sky_mesh(&mut self, data: &TexMeshData, texture: TexId) -> MeshId {
        self.add_tex_mesh_kind(data, texture, MeshKind::Sky, SurfaceStyle::Flat)
    }

    pub fn set_baked_fog(&mut self, fog: BakedFog) {
        self.baked_fog = fog;
    }

    fn add_tex_mesh_kind(
        &mut self,
        data: &TexMeshData,
        texture: TexId,
        kind: MeshKind,
        style: SurfaceStyle,
    ) -> MeshId {
        self.add_tex_mesh_kind_ex(data, texture, kind, style, false)
    }

    /// Same as a styled textured mesh, but the vertex buffer can be overwritten each frame (skinned characters).
    pub fn add_dynamic_styled_tex_mesh(
        &mut self,
        data: &TexMeshData,
        texture: TexId,
        style: SurfaceStyle,
    ) -> MeshId {
        self.add_tex_mesh_kind_ex(data, texture, MeshKind::Textured, style, true)
    }

    /// Replace the vertices of a mesh created with [`Self::add_dynamic_styled_tex_mesh`].
    pub fn write_tex_vertices(&self, queue: &wgpu::Queue, id: MeshId, verts: &[TVertex3]) {
        let Some(mesh) = self.meshes.get(id.0) else {
            return;
        };
        let bytes = bytemuck::cast_slice(verts);
        if bytes.len() as u64 != mesh.vertices.size() {
            return;
        }
        queue.write_buffer(&mesh.vertices, 0, bytes);
    }

    fn add_tex_mesh_kind_ex(
        &mut self,
        data: &TexMeshData,
        texture: TexId,
        kind: MeshKind,
        style: SurfaceStyle,
        dynamic: bool,
    ) -> MeshId {
        use wgpu::util::DeviceExt;
        let vertices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tex mesh vertices"),
                contents: bytemuck::cast_slice(&data.vertices),
                usage: if dynamic {
                    wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST
                } else {
                    wgpu::BufferUsages::VERTEX
                },
            });
        let indices = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("tex mesh indices"),
                contents: bytemuck::cast_slice(&data.indices),
                usage: wgpu::BufferUsages::INDEX,
            });
        self.meshes.push(GpuMesh {
            vertices,
            indices,
            index_count: data.indices.len() as u32,
            texture: Some(texture.0),
            kind,
            style,
        });
        MeshId(self.meshes.len() - 1)
    }

    fn ensure_targets(&mut self, w: u32, h: u32) {
        let stale = self
            .targets
            .as_ref()
            .map_or(true, |t| t.width != w || t.height != h);
        if !stale {
            return;
        }
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let bloom_w = (w / 4).max(1);
        let bloom_h = (h / 4).max(1);
        let bloom_size = wgpu::Extent3d {
            width: bloom_w,
            height: bloom_h,
            depth_or_array_layers: 1,
        };
        let depth_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("msaa depth"),
            size,
            mip_level_count: 1,
            sample_count: MSAA_SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let msaa_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("msaa hdr color"),
            size,
            mip_level_count: 1,
            sample_count: MSAA_SAMPLES,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let msaa_view = msaa_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let hdr_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hdr resolve"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let hdr_view = hdr_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bloom_a_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bloom a"),
            size: bloom_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let bloom_a_view = bloom_a_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let bloom_b_tex = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("bloom b"),
            size: bloom_size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: HDR_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let bloom_b_view = bloom_b_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let make_post_bg =
            |label: &str, a: &wgpu::TextureView, b: &wgpu::TextureView| {
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.post_bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: self.post_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(a),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(b),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Sampler(&self.clamp_sampler),
                        },
                    ],
                })
            };
        let bg_extract = make_post_bg("post extract bg", &hdr_view, &bloom_b_view);
        let bg_blur_h = make_post_bg("post blur h bg", &bloom_a_view, &hdr_view);
        let bg_blur_v = make_post_bg("post blur v bg", &bloom_b_view, &hdr_view);
        let bg_post = make_post_bg("post composite bg", &hdr_view, &bloom_a_view);

        self.targets = Some(Targets {
            depth_view,
            _depth_tex: depth_tex,
            msaa_view,
            _msaa_tex: msaa_tex,
            hdr_view,
            _hdr_tex: hdr_tex,
            bloom_a_view,
            _bloom_a_tex: bloom_a_tex,
            bloom_b_view,
            _bloom_b_tex: bloom_b_tex,
            bg_extract,
            bg_blur_h,
            bg_blur_v,
            bg_post,
            width: w,
            height: h,
            bloom_w,
            bloom_h,
        });
    }

    /// Draws `world` into `target` with directional PCF sun shadows, 4x MSAA HDR, Gaussian bloom & filmic tone-mapping.
    pub fn render(&mut self, world: &World, target: &wgpu::TextureView, w: u32, h: u32) {
        let (cam_right, cam_up, cam_fwd) = crate::particles::camera_axes(world.camera.view_proj);
        let elapsed = self.start.elapsed().as_secs_f32();
        let shadow_center = world.camera.eye + cam_fwd * 14.0;
        let light_vp = compute_light_vp(shadow_center, world.sun_dir);
        let shadow_enabled = if world.overlay { 0.0 } else { 1.0 };

        let camera = CameraRaw {
            view_proj: world.camera.view_proj.to_cols_array_2d(),
            light_vp: light_vp.to_cols_array_2d(),
            eye: [
                world.camera.eye.x,
                world.camera.eye.y,
                world.camera.eye.z,
                elapsed,
            ],
            fog: [world.sky[0], world.sky[1], world.sky[2], world.fog_density],
            sun: [
                world.sun_dir.x,
                world.sun_dir.y,
                world.sun_dir.z,
                shadow_enabled,
            ],
            baked_fog: [
                self.baked_fog.colour[0],
                self.baked_fog.colour[1],
                self.baked_fog.colour[2],
                self.baked_fog.max,
            ],
            baked_range: [self.baked_fog.start, self.baked_fog.end, 0.0, 0.0],
            cam_right: [cam_right.x, cam_right.y, cam_right.z, 0.0],
            cam_up: [cam_up.x, cam_up.y, cam_up.z, 0.0],
        };
        self.queue
            .write_buffer(&self.camera_buf, 0, bytemuck::bytes_of(&camera));

        // Sort draws cleanly into 4 ordered render layers (Sky -> Opaque -> Ground Shadows -> Translucent)
        let mut ordered: Vec<(u8, usize, Draw3d)> = world
            .draws
            .iter()
            .copied()
            .filter(|d| d.mesh.0 < self.meshes.len())
            .map(|d| (self.meshes[d.mesh.0].kind.layer(), d.mesh.0, d))
            .collect();
        ordered.sort_by_key(|&(layer, mesh_idx, _)| (layer, mesh_idx));

        if ordered.len() as u64 > self.inst_cap {
            self.inst_cap = (ordered.len() as u64).next_power_of_two();
            self.inst_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("mesh instances"),
                size: self.inst_cap * INSTANCE_STRIDE,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
        }
        let instances: Vec<InstanceRaw> = ordered
            .iter()
            .map(|&(_, mesh_idx, d)| InstanceRaw {
                model: d.model.to_cols_array_2d(),
                tint: d.tint,
                mat: self.meshes[mesh_idx].style.params(),
            })
            .collect();
        if !instances.is_empty() {
            self.queue
                .write_buffer(&self.inst_buf, 0, bytemuck::cast_slice(&instances));
        }

        // particles: one vertex buffer, one draw per batch
        let mut pdraws: Vec<(usize, usize, u32, u32)> = Vec::new();
        {
            let mut verts: Vec<crate::particles::PVertex> = Vec::new();
            for b in &world.particles {
                if b.verts.is_empty() {
                    continue;
                }
                let Some(t) = self.particle_texture(&b.texture) else {
                    continue;
                };
                let pipe = match b.blend {
                    crate::particles::Blend::Alpha => 0,
                    crate::particles::Blend::Additive => 2,
                    crate::particles::Blend::Premultiplied => 4,
                } + b.no_z as usize;
                pdraws.push((pipe, t.0, verts.len() as u32, b.verts.len() as u32));
                verts.extend_from_slice(&b.verts);
            }
            if verts.len() as u64 > self.particle_cap {
                self.particle_cap = (verts.len() as u64).next_power_of_two();
                self.particle_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("particle vertices"),
                    size: self.particle_cap * std::mem::size_of::<crate::particles::PVertex>() as u64,
                    usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
            }
            if !verts.is_empty() {
                self.queue
                    .write_buffer(&self.particle_buf, 0, bytemuck::cast_slice(&verts));
            }
        }

        self.ensure_targets(w, h);
        let targets = self.targets.as_ref().unwrap();
        let boost = world.boost_fx.clamp(0.0, 1.0);
        let post_raw = PostRaw {
            params: [
                1.0 / targets.bloom_w as f32,
                1.0 / targets.bloom_h as f32,
                boost,
                0.36 + boost * 0.14,
            ],
        };
        self.queue
            .write_buffer(&self.post_buf, 0, bytemuck::bytes_of(&post_raw));

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("scene3d"),
            });

        // 1. Directional Sun Shadow Depth Pass (non-overlay only)
        if !world.overlay {
            let mut spass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("sun shadow pass"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &self.shadow_map_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut scurrent: Option<bool> = None; // true = tex, false = plain
            let mut first = 0usize;
            while first < ordered.len() {
                let mesh_idx = ordered[first].1;
                let mut end = first + 1;
                while end < ordered.len() && ordered[end].1 == mesh_idx {
                    end += 1;
                }
                let gpu = &self.meshes[mesh_idx];
                if gpu.kind.casts_shadow() {
                    let is_tex = gpu.texture.is_some();
                    if scurrent != Some(is_tex) {
                        scurrent = Some(is_tex);
                        spass.set_pipeline(if is_tex {
                            &self.shadow_tex_pipeline
                        } else {
                            &self.shadow_plain_pipeline
                        });
                        spass.set_bind_group(0, &self.shadow_cam_bg, &[]);
                        spass.set_vertex_buffer(1, self.inst_buf.slice(..));
                    }
                    spass.set_vertex_buffer(0, gpu.vertices.slice(..));
                    spass.set_index_buffer(gpu.indices.slice(..), wgpu::IndexFormat::Uint32);
                    spass.draw_indexed(0..gpu.index_count, 0, first as u32..end as u32);
                }
                first = end;
            }
        }

        // 2. Main 4x MSAA HDR Color Pass -> resolves to 1x Rgba16Float `targets.hdr_view`
        let clear_color = if world.overlay {
            wgpu::Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }
        } else {
            wgpu::Color {
                r: world.sky[0] as f64,
                g: world.sky[1] as f64,
                b: world.sky[2] as f64,
                a: 1.0,
            }
        };
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("mesh msaa hdr pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &targets.msaa_view,
                    depth_slice: None,
                    resolve_target: Some(&targets.hdr_view),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            let mut current: Option<MeshKind> = None;
            let mut first = 0usize;
            while first < ordered.len() {
                let mesh_idx = ordered[first].1;
                let mut end = first + 1;
                while end < ordered.len() && ordered[end].1 == mesh_idx {
                    end += 1;
                }
                let gpu = &self.meshes[mesh_idx];
                if current != Some(gpu.kind) {
                    current = Some(gpu.kind);
                    pass.set_pipeline(match gpu.kind {
                        MeshKind::Plain => &self.pipeline,
                        MeshKind::Translucent => &self.translucent_pipeline,
                        MeshKind::Textured => &self.tex_pipeline,
                        MeshKind::Baked => &self.baked_pipeline,
                        MeshKind::Water => &self.water_pipeline,
                        MeshKind::Wind => &self.wind_pipeline,
                        MeshKind::Sky => &self.sky_pipeline,
                        MeshKind::Shadow => &self.shadow_pipeline,
                    });
                    pass.set_bind_group(0, &self.camera_bg, &[]);
                    pass.set_vertex_buffer(1, self.inst_buf.slice(..));
                }
                if let Some(t) = gpu.texture {
                    pass.set_bind_group(1, &self.textures[t], &[]);
                }
                pass.set_vertex_buffer(0, gpu.vertices.slice(..));
                pass.set_index_buffer(gpu.indices.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..gpu.index_count, 0, first as u32..end as u32);
                first = end;
            }
            if !pdraws.is_empty() {
                pass.set_vertex_buffer(0, self.particle_buf.slice(..));
                for &(pipe, tex, first, count) in &pdraws {
                    pass.set_pipeline(&self.particle_pipelines[pipe]);
                    pass.set_bind_group(0, &self.camera_bg, &[]);
                    pass.set_bind_group(1, &self.textures[tex], &[]);
                    pass.draw(first..first + count, 0..1);
                }
            }
        }

        // 3. Post-Processing / Bloom -> target (or premultiplied HDR->LDR overlay blit for garage showroom)
        if world.overlay {
            let mut blit = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("overlay hdr blit"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            blit.set_pipeline(&self.overlay_blit_pipeline);
            blit.set_bind_group(0, &targets.bg_post, &[]);
            blit.draw(0..3, 0..1);
        } else {
            // 3a. Bright-pass extract (hdr -> bloom_a)
            {
                let mut p = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom extract pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.bloom_a_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                p.set_pipeline(&self.bloom_extract_pipeline);
                p.set_bind_group(0, &targets.bg_extract, &[]);
                p.draw(0..3, 0..1);
            }
            // 3b. Horizontal Gaussian blur (bloom_a -> bloom_b)
            {
                let mut p = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom blur h pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.bloom_b_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                p.set_pipeline(&self.bloom_h_pipeline);
                p.set_bind_group(0, &targets.bg_blur_h, &[]);
                p.draw(0..3, 0..1);
            }
            // 3c. Vertical Gaussian blur (bloom_b -> bloom_a)
            {
                let mut p = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bloom blur v pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &targets.bloom_a_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                p.set_pipeline(&self.bloom_v_pipeline);
                p.set_bind_group(0, &targets.bg_blur_v, &[]);
                p.draw(0..3, 0..1);
            }
            // 3d. Final tone-mapped composite + bloom + boost zoom-blur -> target
            {
                let mut p = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("post composite pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                p.set_pipeline(&self.post_pipeline);
                p.set_bind_group(0, &targets.bg_post, &[]);
                p.draw(0..3, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
    }
}
