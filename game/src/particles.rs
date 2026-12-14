//! The XGS sprite particle system of 2.9.x (`CXGSParticleEffectManager` / `CXGSParticle`), driven by the original effect
//! xml (`assets292/xml/effects/**`, roots `<Effects>` with `<Particle>` sub-effects) and the name tables
//! (`xml/effects/xml/{ability,fe,global}_vfxlist.xml`, per-track `xml/environments/themeXXX/tracks/runXXX/vfxlist.xml`).
//!
//! Decoded from libABK.so 2.9.2 (`data/decomp/particles/*.ann.c`):
//!
//! * **Load** — `CXGSParticleEffectManager::LoadCoreParticleProperties @00596…`: tags read by name (list in
//!   [`ParticleDef::parse`]). `Rotation`, `RotationDelta`, `RotationVelocity` (negated), `RotationVelocityDelta` are degrees
//!   x 0.0174533. `SizeX/Y/Z` default 0.4. `ScaleMidTime`, `MidColourTime`, `MidColourTimeEnd` are seconds, or a percentage of
//!   `Life` when the text holds `%` (`strchr(text, 0x25)` -> `Life * v * 0.01`). `MidColourTimeEnd` defaults to
//!   `MidColourTime` (the same register carries over). `AnimRows`/`AnimCols` default 1 (clamped >= 1). `FixedAxis`
//!   x/-x/y/-y/z/-z give the two quad axes ([`fixed_axes`]), `local` = emitter-local, `VelocityOrient` = the quad's up
//!   axis follows the velocity. `"%f,%f"` values are min,max pairs; the emitter takes the first (`AddEmitter_Internal`
//!   copies only the min slot of SpawnRate/Scale*).
//! * **Spawn** — `CXGSParticle::Process @00590f…`: `SpawnRate >= 0` accumulates `rate * dt` once `InitialDelay` has run out
//!   and spawns the whole part; `SpawnRate < 0` is a burst of `-SpawnRate` particles when the delay runs out, then the
//!   delay restarts at `rand(BurstMinRespawnDelay, BurstMaxRespawnDelay)`; both 0 ends the emitter.
//!   `InternalSpawnParticle_Common @0058b…`: position = `PositionXYZ + rand(-1,1) * PositionDelta` (per axis),
//!   velocity = `Velocity + rand(-1,1) * VelocityDelta`, both through the emitter matrix when `LocalPosition`;
//!   size = `Size + rand(-1,1) * SizeDelta` (one shared random with `LockAspect`); then the particle is advanced by
//!   `rand(0,1) * dt * velocity` (sub-frame spread). `InternalSpawnParticle_Sprite`: rotation =
//!   `Rotation + rand(-1,1) * RotationDelta`, spin = `RotationVelocity + rand(-1,1) * RotationVelocityDelta`.
//! * **Update** — `CXGSParticle::ProcessParticles @005905…`: `life -= dt` (dies below 0); `vel += acc * dt`;
//!   `rot += spin * dt`; `pos += vel * dt`; `anim += AnimSpeed * dt` wrapped to [0,1) and frame = `int(anim * frames)`;
//!   `Dampening` d: `vel -= d * dt * (vel - wind)` (wind = 0 here); `age += dt`; size grows by `ScaleX/Y/Z * dt` while
//!   `age <= ScaleMidTime` (or when it is 0) and by `ScaleX/Y/ZEnd * dt` after it — the Scale tags are size *rates*.
//! * **Colour** — `CXGSColPrecalc::GetColour @00599ea4` (precalc from `AddEmitter_Internal`): with `MidColourTime <= 0`
//!   start -> end over the particle life; else start -> mid over `[0, MidColourTime]`, mid held until `MidColourTimeEnd`,
//!   mid -> end over `[MidColourTimeEnd, Life]` (the span is `Life - MidColourTimeEnd` of the sub-effect).
//! * **Quad** — `CXGSParticle::QueueRender_Internal_Sprite @0058d1bc`: half extents `size.x * 0.25 * k`,
//!   `size.y * 0.25 * k` (k = 1, `CXGSParticle::Setup` +0x25c/+0x260) rotated in the plane of the camera right/up axes,
//!   the fixed axes, or (VelocityOrient) up = velocity and right = up x view.
//! * **Life** — `GenerateParticle @0058acf0`, `ProcessParticles @005905b8`. `LoadEffectIntoSlot` builds each
//!   `CXGSEmitterParams` at slot+0x40, and `LoadCore` writes `Life` to slot+0x13c, which is params `+0xfc`
//!   (`SetEmitterParticleLife`; constructor default 5). Remaining starts at `Life` and each step subtracts
//!   `dt * scale`. `scale` is 1 when `LifeDelta` (params `+0x100`, slot+0x140) is 0, otherwise
//!   `1 + LifeDelta * rand(-1,1)`. A scale of 0 or below never reaches 0, so the particle is not killed.
//!   Colour stays on the emitter `Life` (the precalc in `AddEmitter_Internal` is built once per emitter).
//! * **EffectLife** — `LoadEffectIntoSlot`: 0 is stored as +inf, so a rate emitter spawns until `RemoveEffect`.
//!   A negative value is left as written and also never expires here.
//! * **PointGravity** — `ProcessParticles`: when the tag is present, velocity gains `strength * dt * scale` along the
//!   unit direction from the particle to the point. The point is in the emitter frame (`MoveEffect` transforms
//!   slot+0x2ec by the effect matrix). Strength defaults to 9.8. Acceleration uses the same scaled `dt`.
//! * **PositionDeltaRot** — `LoadCore` turns the degree triple into `Ry * Rx * Rz` and `MoveEffect` folds that into
//!   the emitter matrix, so the position offset and the velocity are expressed in that frame.
//!
//! UNRESOLVED / APPROXIMATION (documented, not invented silently):
//! * Blend modes come from the material *names* (`BaseParticle` alpha, `...Additive` additive, `BP_preMultiAlpha`
//!   premultiplied, `...NoZ` no depth test, `...Soft` drawn as the plain variant — no soft depth fade). The real states live
//!   in the binary `shaders.xmat` records and are UNVERIFIED.
//! * Mesh particles (`ModelName`) simulate with the sprite step and are drawn as the named `.xgm`
//!   (`mesh_instances`), scaled by `Size` and spun by `ModelRotationVelocity`. `ScreenSpace` is a fixed XZ quad.
//! * `WorldCollision` — `SetParticleWorldCollision` @0058a29c only stores a physics pointer, a radius and
//!   `1/radius`. The contact step inside `ProcessParticles` was not dumped. APPROXIMATION: after the
//!   position step, a particle with the tag is lifted onto the surface the host passed to `update_world`
//!   and its velocity into that normal is reflected with restitution 0.35. `Mass` is parsed and unused.
//!   The radius used is a quarter of the current `SizeX` (the sprite half-extent).
//! * `RibbonLength` / `RibbonResolution` and `ColourCurve` do not appear in any shipped effect XML, so those
//!   emitters stay skipped. `AnimFramesSet` and `ShaderConstant` are still skipped.
//! * `MidColour` missing while `MidColourTime > 0`: the mid colour is the start/end average (APPROXIMATION).
//! * `RandomU`/`RandomV` pick a random starting column/row (APPROXIMATION of the +0x23c flags).

use glam::{EulerRot, Mat3, Mat4, Vec3};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const DEG: f32 = 0.0174533;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Blend {
    Alpha,
    Additive,
    Premultiplied,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Orient {
    Camera,
    /// Quad spanned by these two axes (`SetFixedOrientation`).
    Fixed(Vec3, Vec3),
    /// `SetCameraWithVelocityOrientation`.
    Velocity,
}

#[derive(Clone, Debug)]
pub struct ParticleDef {
    pub name: String,
    pub material: String,
    pub blend: Blend,
    pub no_z: bool,
    /// Lower-case texture stem (`vfx_smoke_v1_flip`).
    pub texture: String,
    pub spawn_rate: f32,
    pub life: f32,
    pub life_delta: f32,
    pub size: [f32; 2],
    pub size_delta: [f32; 2],
    pub lock_aspect: bool,
    pub scale: [f32; 2],
    pub scale_end: [f32; 2],
    pub scale_mid_time: f32,
    /// rgba 0..255
    pub start: [f32; 4],
    pub mid: Option<[f32; 4]>,
    pub end: [f32; 4],
    pub mid_time: f32,
    pub mid_time_end: f32,
    pub position: Vec3,
    pub position_delta: Vec3,
    pub velocity: Vec3,
    pub velocity_delta: Vec3,
    /// Degrees. `None` when the tag is absent (the emitter frame stays unrotated).
    pub position_delta_rot: Option<Vec3>,
    /// Local point and strength. `None` when `PointGravity` is absent.
    pub point_gravity: Option<(Vec3, f32)>,
    pub acceleration: Vec3,
    pub dampening: f32,
    pub rotation: f32,
    pub rotation_delta: f32,
    pub spin: f32,
    pub spin_delta: f32,
    pub anim_cols: u32,
    pub anim_rows: u32,
    pub anim_speed: f32,
    pub random_u: bool,
    pub random_v: bool,
    pub initial_delay: f32,
    pub local_position: bool,
    /// Particle-level `LockedToSource` (the effect tag is `EffectDef::locked_to_source`).
    pub locked: bool,
    pub orient: Orient,
    pub burst_min: f32,
    pub burst_max: f32,
    pub max_particles: usize,
    /// Pak-relative model (`effects/fx_mesh/bombshockwave.xgm`). `None` for sprites.
    pub model: Option<String>,
    /// `WorldCollision`. The bounce itself is the approximation described in the module notes.
    pub world_collision: bool,
    /// `Mass`. Stored; the ground response does not use it.
    pub mass: f32,
    /// `ModelRotation` / delta / `ModelRotationVelocity`, radians.
    pub model_rot: Vec3,
    pub model_rot_delta: Vec3,
    pub model_spin: Vec3,
    /// Ribbons are not drawn (see the module notes).
    pub skipped: Option<&'static str>,
}

#[derive(Clone, Debug)]
pub struct EffectDef {
    pub name: String,
    pub locked_to_source: bool,
    pub effect_life: f32,
    pub particles: Vec<ParticleDef>,
}

fn child<'a>(n: roxmltree::Node<'a, 'a>, tag: &str) -> Option<roxmltree::Node<'a, 'a>> {
    n.children()
        .find(|c| c.is_element() && c.tag_name().name().eq_ignore_ascii_case(tag))
}

fn text<'a>(n: roxmltree::Node<'a, 'a>, tag: &str) -> Option<&'a str> {
    child(n, tag).and_then(|c| c.text()).map(str::trim)
}

/// First number of `"v"` or `"min,max"`.
fn num(s: &str) -> Option<f32> {
    s.split(',').next()?.trim().trim_end_matches('%').parse().ok()
}

fn float(n: roxmltree::Node, tag: &str, default: f32) -> f32 {
    text(n, tag).and_then(num).unwrap_or(default)
}

fn boolean(n: roxmltree::Node, tag: &str, default: bool) -> bool {
    match text(n, tag) {
        Some(t) => t.eq_ignore_ascii_case("true") || t == "1",
        None => default,
    }
}

fn vec3(n: roxmltree::Node, tag: &str) -> Vec3 {
    match child(n, tag) {
        Some(v) => Vec3::new(float(v, "x", 0.0), float(v, "y", 0.0), float(v, "z", 0.0)),
        None => Vec3::ZERO,
    }
}

/// `Data\Effects\fx_mesh\BombShockwave.xgm` and `EFFECTPAK:\fx_mesh\HalTornado.xgm`
/// both become `effects/fx_mesh/<stem>.xgm` under `pak/`.
fn model_pak_path(raw: &str) -> String {
    let s = raw.replace('\\', "/");
    let s = s.rsplit_once(':').map(|(_, p)| p).unwrap_or(s.as_str());
    let lower = s.trim_start_matches('/').to_ascii_lowercase();
    let rest = lower
        .trim_start_matches("data/effects/")
        .trim_start_matches("effects/");
    let mut path = format!("effects/{rest}");
    if !path.ends_with(".xgm") {
        path.push_str(".xgm");
    }
    path
}

fn colour(n: roxmltree::Node, tag: &str) -> Option<[f32; 4]> {
    let c = child(n, tag)?;
    Some([
        float(c, "red", 0.0),
        float(c, "green", 0.0),
        float(c, "blue", 0.0),
        float(c, "alpha", 0.0),
    ])
}

/// Seconds, or `Life * v * 0.01` when the text carries `%`.
fn time(n: roxmltree::Node, tag: &str, life: f32, default: f32) -> f32 {
    match text(n, tag) {
        Some(t) => {
            let v = num(t).unwrap_or(0.0);
            if t.contains('%') {
                life * v * 0.01
            } else {
                v
            }
        }
        None => default,
    }
}

/// The two quad axes `LoadCoreParticleProperties` hands to `SetFixedOrientation` for each `FixedAxis` value.
pub fn fixed_axes(v: &str) -> Option<(Vec3, Vec3)> {
    let (a, b) = match v {
        "x" => (Vec3::Y, Vec3::Z),
        "-x" => (Vec3::Y, -Vec3::Z),
        "z" => (Vec3::Y, -Vec3::X),
        "-z" => (Vec3::Y, Vec3::X),
        "y" => (Vec3::X, -Vec3::Z),
        "-y" => (Vec3::X, Vec3::Z),
        _ => return None,
    };
    Some((a, b))
}

impl ParticleDef {
    pub fn parse(n: roxmltree::Node) -> ParticleDef {
        let material = text(n, "MaterialName").unwrap_or("BaseParticle").to_string();
        let ml = material.to_ascii_lowercase();
        let blend = if ml.contains("additive") {
            Blend::Additive
        } else if ml.contains("premultialpha") {
            Blend::Premultiplied
        } else {
            Blend::Alpha
        };
        let texture = text(n, "TextureName")
            .unwrap_or("")
            .to_ascii_lowercase()
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .split('.')
            .next()
            .unwrap_or("")
            .to_string();
        let life = float(n, "Life", 5.0);
        let mid_time = time(n, "MidColourTime", life, 0.0);
        let orient = if boolean(n, "ScreenSpace", false) {
            Orient::Fixed(Vec3::X, -Vec3::Z)
        } else if let Some(axis) = text(n, "FixedAxis") {
            match fixed_axes(&axis.to_ascii_lowercase()) {
                Some((a, b)) => Orient::Fixed(a, b),
                None => Orient::Camera, // "local" -> emitter-local, drawn camera-facing here
            }
        } else if boolean(n, "VelocityOrient", false) {
            Orient::Velocity
        } else {
            Orient::Camera
        };
        let model = text(n, "ModelName").map(model_pak_path);
        let skipped = if child(n, "RibbonLength").is_some() || child(n, "RibbonResolution").is_some() {
            Some("ribbon")
        } else {
            None
        };
        ParticleDef {
            name: text(n, "Name").unwrap_or("").to_string(),
            no_z: ml.ends_with("noz"),
            material,
            blend,
            texture,
            spawn_rate: float(n, "SpawnRate", 0.0),
            life,
            life_delta: float(n, "LifeDelta", 0.0),
            size: [float(n, "SizeX", 0.4), float(n, "SizeY", 0.4)],
            size_delta: [float(n, "SizeXDelta", 0.0), float(n, "SizeYDelta", 0.0)],
            lock_aspect: boolean(n, "LockAspect", false),
            scale: [float(n, "ScaleX", 0.0), float(n, "ScaleY", 0.0)],
            scale_end: [float(n, "ScaleXEnd", 0.0), float(n, "ScaleYEnd", 0.0)],
            scale_mid_time: time(n, "ScaleMidTime", life, 0.0),
            start: colour(n, "StartColour").unwrap_or([255.0; 4]),
            mid: colour(n, "MidColour"),
            end: colour(n, "EndColour").unwrap_or([255.0; 4]),
            mid_time,
            mid_time_end: time(n, "MidColourTimeEnd", life, mid_time),
            position: vec3(n, "PositionXYZ"),
            position_delta: vec3(n, "PositionDelta"),
            velocity: vec3(n, "Velocity"),
            velocity_delta: vec3(n, "VelocityDelta"),
            position_delta_rot: child(n, "PositionDeltaRot").map(|_| vec3(n, "PositionDeltaRot")),
            point_gravity: child(n, "PointGravity").map(|_| {
                (
                    vec3(n, "PointGravity"),
                    float(n, "PointGravityStrength", 9.8),
                )
            }),
            acceleration: vec3(n, "Acceleration"),
            dampening: float(n, "Dampening", 0.0),
            rotation: float(n, "Rotation", 0.0) * DEG,
            rotation_delta: float(n, "RotationDelta", 0.0) * DEG,
            spin: -float(n, "RotationVelocity", 0.0) * DEG,
            spin_delta: float(n, "RotationVelocityDelta", 0.0) * DEG,
            anim_cols: (float(n, "AnimCols", 1.0) as i32).max(1) as u32,
            anim_rows: (float(n, "AnimRows", 1.0) as i32).max(1) as u32,
            anim_speed: float(n, "AnimSpeed", 0.0),
            random_u: boolean(n, "RandomU", false),
            random_v: boolean(n, "RandomV", false),
            initial_delay: float(n, "InitialDelay", 0.0),
            local_position: boolean(n, "LocalPosition", false),
            locked: boolean(n, "LockedToSource", false),
            orient,
            burst_min: float(n, "BurstMinRespawnDelay", 0.0),
            burst_max: float(n, "BurstMaxRespawnDelay", 0.0),
            max_particles: (float(n, "MaxParticles", 64.0) as i32).max(1) as usize,
            model,
            world_collision: boolean(n, "WorldCollision", false),
            mass: float(n, "Mass", 1.0),
            model_rot: vec3(n, "ModelRotation") * DEG,
            model_rot_delta: vec3(n, "ModelRotationDelta") * DEG,
            model_spin: vec3(n, "ModelRotationVelocity") * DEG,
            skipped,
        }
    }

    /// `CXGSColPrecalc::GetColour`, rgba 0..255.
    pub fn colour_at(&self, age: f32, life: f32) -> [f32; 4] {
        let lerp = |a: [f32; 4], b: [f32; 4], t: f32| -> [f32; 4] {
            let t = t.clamp(0.0, 1.0);
            [0, 1, 2, 3].map(|i| (a[i] + (b[i] - a[i]) * t).clamp(0.0, 255.0))
        };
        if self.mid_time <= 0.0 {
            return lerp(self.start, self.end, age / life.max(1e-4));
        }
        let mid = self
            .mid
            .unwrap_or_else(|| lerp(self.start, self.end, 0.5));
        if age > self.mid_time_end {
            let span = (self.life - self.mid_time_end).max(1e-4);
            lerp(mid, self.end, (age - self.mid_time_end) / span)
        } else if age >= self.mid_time {
            mid
        } else {
            lerp(self.start, mid, age / self.mid_time)
        }
    }

    /// Size growth rate of `ProcessParticles` at `age`.
    pub fn scale_rate(&self, age: f32) -> [f32; 2] {
        if self.scale_mid_time == 0.0 || age <= self.scale_mid_time {
            self.scale
        } else {
            self.scale_end
        }
    }
}

impl EffectDef {
    pub fn parse(xml: &str) -> Result<EffectDef, String> {
        let doc = roxmltree::Document::parse(xml).map_err(|e| e.to_string())?;
        let root = doc.root_element();
        Ok(EffectDef {
            name: text(root, "Name").unwrap_or("").to_string(),
            locked_to_source: boolean(root, "LockedToSource", false),
            effect_life: float(root, "EffectLife", 0.0),
            particles: root
                .children()
                .filter(|c| c.is_element() && c.tag_name().name() == "Particle")
                .map(ParticleDef::parse)
                .collect(),
        })
    }
}

/// Effect name -> file, file index and texture index of the 2.9.2 data.
#[derive(Default)]
pub struct EffectLib {
    /// lower-case effect name -> lower-case file stem
    names: HashMap<String, String>,
    /// lower-case file stem -> path
    files: HashMap<String, PathBuf>,
    /// lower-case texture stem -> png path
    textures: HashMap<String, PathBuf>,
    cache: HashMap<String, Option<std::rc::Rc<EffectDef>>>,
}

fn walk(dir: &Path, ext: &str, out: &mut HashMap<String, PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, ext, out);
        } else if p
            .extension()
            .map_or(false, |x| x.eq_ignore_ascii_case(ext))
        {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                out.entry(stem.to_ascii_lowercase()).or_insert(p);
            }
        }
    }
}

/// `<MasterEffects><Effect><Name/><File/>[<PositionXYZ/><Helper/><ActivationRadius/>]</Effect>...`
///
/// `CXGSParticleEffectManager::LoadSceneEffects` places an effect on the named `Helper` matrix, otherwise on
/// `PositionXYZ`, otherwise on the identity. A placement-level `PositionDelta` is not read by that function
/// (the only `PositionDelta` load is the per-particle one in `LoadCoreParticleProperties`), so it is not applied here.
pub struct ListEntry {
    pub name: String,
    pub file: String,
    pub position: Option<Vec3>,
    /// `Helper` node name in the track. Used when `position` is absent.
    pub helper: Option<String>,
    pub radius: f32,
}

/// World point `LoadSceneEffects` would store: `PositionXYZ` when present, otherwise the helper origin.
pub fn placed_effect_pos(entry: &ListEntry, helper_pos: impl Fn(&str) -> Option<Vec3>) -> Option<Vec3> {
    if let Some(p) = entry.position {
        return Some(p);
    }
    helper_pos(entry.helper.as_deref()?)
}

pub fn parse_vfxlist(xml: &str) -> Vec<ListEntry> {
    let Ok(doc) = roxmltree::Document::parse(xml) else {
        return Vec::new();
    };
    doc.root_element()
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "Effect")
        .filter_map(|e| {
            let file = text(e, "File")?;
            let stem = file
                .rsplit(['/', '\\'])
                .next()?
                .split('.')
                .next()?
                .to_ascii_lowercase();
            Some(ListEntry {
                name: text(e, "Name").unwrap_or("").to_string(),
                file: stem,
                position: child(e, "PositionXYZ").map(|_| vec3(e, "PositionXYZ")),
                helper: text(e, "Helper").map(|s| s.to_string()),
                radius: float(e, "ActivationRadius", 0.0),
            })
        })
        .collect()
}

impl EffectLib {
    /// `root` = the assets292 folder.
    pub fn load(root: &Path) -> EffectLib {
        let mut lib = EffectLib::default();
        walk(&root.join("xml/effects"), "xml", &mut lib.files);
        walk(&root.join("textures"), "png", &mut lib.textures);
        for list in ["ability_vfxlist", "fe_vfxlist", "global_vfxlist"] {
            let p = root.join(format!("xml/effects/xml/{list}.xml"));
            if let Ok(xml) = std::fs::read_to_string(p) {
                for e in parse_vfxlist(&xml) {
                    lib.names.insert(e.name.to_ascii_lowercase(), e.file);
                }
            }
        }
        lib
    }

    pub fn add_names(&mut self, entries: &[ListEntry]) {
        for e in entries {
            self.names
                .insert(e.name.to_ascii_lowercase(), e.file.clone());
        }
    }

    pub fn texture_path(&self, stem: &str) -> Option<&PathBuf> {
        self.textures.get(stem)
    }

    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.names.keys()
    }

    /// `CXGSParticleEffectManager::FindEffect`: the name table first, then a file of that name.
    pub fn get(&mut self, name: &str) -> Option<std::rc::Rc<EffectDef>> {
        // powerups carry "<effect>/<instance>"
        let key = name.split('/').next()?.to_ascii_lowercase();
        if let Some(c) = self.cache.get(&key) {
            return c.clone();
        }
        let stem = self.names.get(&key).cloned().unwrap_or_else(|| key.clone());
        let def = self
            .files
            .get(&stem)
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|x| EffectDef::parse(&x).ok())
            .map(std::rc::Rc::new);
        self.cache.insert(key, def.clone());
        def
    }
}

/// `CCharacterInfo +0x28c` (`<LaunchFeathers>` of `xml/characters/charxml/char_*.xml`), the second effect
/// `CCar::PlayLaunchEffects @0018e4d8` spawns.
pub fn launch_feathers(root: &Path, character: &str) -> Option<String> {
    let norm = |s: &str| s.to_ascii_lowercase().replace(['_', ' '], "");
    let want = norm(character);
    for e in std::fs::read_dir(root.join("xml/characters/charxml")).ok()?.flatten() {
        let Ok(x) = std::fs::read_to_string(e.path()) else {
            continue;
        };
        let Ok(doc) = roxmltree::Document::parse(&x) else {
            continue;
        };
        let r = doc.root_element();
        let name = r
            .descendants()
            .find(|n| n.has_tag_name("Name"))
            .and_then(|n| n.text())
            .unwrap_or("");
        if norm(name) == want {
            return r
                .descendants()
                .find(|n| n.has_tag_name("LaunchFeathers"))
                .and_then(|n| n.text())
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
        }
    }
    None
}

/// The track's ambient effects (`xml/environments/<theme>/tracks/<run>/vfxlist.xml`): placed effects that live while the
/// camera is inside `ActivationRadius`.
pub fn track_ambient(root: &Path, track_name: &str) -> Vec<ListEntry> {
    let mut parts = track_name.split('/');
    let (Some(theme), Some(run)) = (parts.next(), parts.next()) else {
        return Vec::new();
    };
    let p = root.join(format!("xml/environments/{theme}/tracks/{run}/vfxlist.xml"));
    std::fs::read_to_string(p)
        .map(|x| parse_vfxlist(&x))
        .unwrap_or_default()
}

/// Camera right / up / forward from a right-handed view-projection (rows 0 and 1 of the projection are the scaled
/// right and up axes).
pub fn camera_axes(view_proj: Mat4) -> (Vec3, Vec3, Vec3) {
    let right = view_proj.row(0).truncate().normalize_or_zero();
    let up = view_proj.row(1).truncate().normalize_or_zero();
    (right, up, up.cross(right).normalize_or_zero())
}

// ------------------------------------------------------------------------------------------------ simulation

#[derive(Clone, Copy)]
struct Particle {
    pos: Vec3,
    vel: Vec3,
    size: [f32; 2],
    rot: f32,
    spin: f32,
    /// Remaining life. Dies at or below 0.
    life: f32,
    /// `GenerateParticle`: 1, or `1 + LifeDelta * rand(-1,1)`. Remaining falls by `dt * decay`.
    decay: f32,
    /// Emitter `Life`, the span the colour precalc was built against.
    total: f32,
    age: f32,
    anim: f32,
    frame0: u32,
    /// `ModelRotation` euler (radians), advanced by `ModelRotationVelocity`.
    model_euler: Vec3,
    model_spin: Vec3,
}

struct Emitter {
    def_index: usize,
    delay: f32,
    accum: f32,
    done: bool,
    particles: Vec<Particle>,
}

pub struct Instance {
    pub id: u32,
    pub def: std::rc::Rc<EffectDef>,
    pub matrix: Mat4,
    moved: Vec3,
    age: f32,
    stopped: bool,
    emitters: Vec<Emitter>,
}

/// One draw batch: a texture and a blend state, 6 vertices per quad.
pub struct Batch {
    /// png path of the sprite sheet (None = texture not in the data; drawn untextured)
    pub texture: Option<PathBuf>,
    pub blend: Blend,
    pub no_z: bool,
    pub verts: Vec<PVertex>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub colour: [f32; 4],
}

pub struct ParticleSystem {
    pub lib: EffectLib,
    pub instances: Vec<Instance>,
    next_id: u32,
    seed: u32,
    /// Effect names asked for that the data does not have (logged once).
    pub missing: std::collections::BTreeSet<String>,
}

impl ParticleSystem {
    pub fn new(lib: EffectLib) -> ParticleSystem {
        ParticleSystem {
            lib,
            instances: Vec::new(),
            next_id: 1,
            seed: 0x2545_f491,
            missing: Default::default(),
        }
    }

    /// `CXGSParticleEffectManager::SpawnEffect`: returns the instance id.
    pub fn spawn(&mut self, name: &str, matrix: Mat4) -> Option<u32> {
        let Some(def) = self.lib.get(name) else {
            self.missing.insert(name.to_string());
            return None;
        };
        let id = self.next_id;
        self.next_id += 1;
        let emitters = def
            .particles
            .iter()
            .enumerate()
            .filter(|(_, p)| p.skipped.is_none())
            .map(|(i, p)| Emitter {
                def_index: i,
                delay: p.initial_delay,
                accum: 0.0,
                done: false,
                particles: Vec::new(),
            })
            .collect();
        self.instances.push(Instance {
            id,
            def,
            matrix,
            moved: Vec3::ZERO,
            age: 0.0,
            stopped: false,
            emitters,
        });
        Some(id)
    }

    /// `CXGSParticleEffectManager::MoveEffect`.
    pub fn move_effect(&mut self, id: u32, matrix: Mat4) {
        if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
            i.moved += matrix.w_axis.truncate() - i.matrix.w_axis.truncate();
            i.matrix = matrix;
        }
    }

    /// `CXGSParticleEffectManager::RemoveEffect`: the emitters stop, live particles finish their life.
    pub fn remove(&mut self, id: u32) {
        if let Some(i) = self.instances.iter_mut().find(|i| i.id == id) {
            i.stopped = true;
        }
    }

    pub fn alive(&self, id: u32) -> bool {
        self.instances.iter().any(|i| i.id == id)
    }

    pub fn particle_count(&self) -> usize {
        self.instances
            .iter()
            .flat_map(|i| i.emitters.iter())
            .map(|e| e.particles.len())
            .sum()
    }

    pub fn update(&mut self, dt: f32) {
        self.update_world(dt, &|_| None);
    }

    /// `update`, plus a ground query for `WorldCollision`. `ground` returns the surface height and
    /// the outward normal at a world point, or `None` where the track has no surface.
    pub fn update_world(&mut self, dt: f32, ground: &dyn Fn(Vec3) -> Option<(f32, Vec3)>) {
        if dt <= 0.0 {
            return;
        }
        let mut instances = std::mem::take(&mut self.instances);
        for inst in &mut instances {
            inst.age += dt;
            let life_over = inst.def.effect_life > 0.0 && inst.age > inst.def.effect_life;
            let moved = std::mem::take(&mut inst.moved);
            let def = inst.def.clone();
            for em in &mut inst.emitters {
                let p = &def.particles[em.def_index];
                // ---- ProcessParticles
                em.particles.retain_mut(|q| {
                    q.life -= dt * q.decay;
                    if q.life <= 0.0 {
                        return false;
                    }
                    let step = dt * q.decay;
                    if let Some((local, strength)) = p.point_gravity {
                        let g = inst.matrix.transform_point3(local);
                        let d = g - q.pos;
                        let len = d.length();
                        if len > 1e-4 {
                            q.vel += d * (step * strength / len);
                        }
                    }
                    q.vel += p.acceleration * step;
                    q.rot += q.spin * dt;
                    q.model_euler += q.model_spin * dt;
                    if def.locked_to_source || p.locked {
                        q.pos += moved;
                    }
                    q.pos += q.vel * dt;
                    if p.world_collision {
                        if let Some((h, n)) = ground(q.pos) {
                            let n = if n.length_squared() > 1e-8 {
                                n.normalize()
                            } else {
                                Vec3::Y
                            };
                            let radius = q.size[0].abs().max(0.02) * 0.25;
                            let floor = h + radius;
                            if q.pos.dot(n) <= floor {
                                // Place the particle on the plane through (0, h, 0) when n is up,
                                // and on the parallel plane at `h` along `n` in general.
                                let plane = n * h;
                                let into = (q.pos - plane).dot(n);
                                if into < radius {
                                    q.pos += n * (radius - into);
                                    let vn = q.vel.dot(n);
                                    if vn < 0.0 {
                                        // Restitution 0.35: v -= (1 + e) * vn * n.
                                        q.vel -= n * (vn * 1.35);
                                    }
                                }
                            }
                        }
                    }
                    q.anim += p.anim_speed * dt;
                    while q.anim >= 1.0 {
                        q.anim -= 1.0;
                    }
                    if p.dampening != 0.0 {
                        q.vel -= q.vel * (p.dampening * dt);
                    }
                    q.age += dt;
                    let r = p.scale_rate(q.age);
                    q.size[0] += r[0] * dt;
                    q.size[1] += r[1] * dt;
                    true
                });
                // ---- CXGSParticle::Process (spawning)
                if em.done || inst.stopped || life_over {
                    em.done = true;
                    continue;
                }
                let count;
                em.delay -= dt;
                if p.spawn_rate < 0.0 {
                    if em.delay < 0.0 {
                        count = (-p.spawn_rate) as usize;
                        if p.burst_min == 0.0 && p.burst_max == 0.0 {
                            em.done = true;
                        } else {
                            let r = self_rand(&mut self.seed);
                            em.delay = p.burst_min + (p.burst_max - p.burst_min) * r;
                        }
                    } else {
                        count = 0;
                    }
                } else if em.delay < 0.0 {
                    em.delay = 0.0;
                    em.accum += p.spawn_rate * dt;
                    count = em.accum as usize;
                    em.accum -= count as f32;
                } else {
                    count = 0;
                }
                for _ in 0..count {
                    if em.particles.len() >= p.max_particles {
                        break;
                    }
                    let q = spawn_particle(&mut self.seed, p, &inst.matrix, dt);
                    em.particles.push(q);
                }
            }
        }
        instances.retain(|i| i.emitters.iter().any(|e| !e.done || !e.particles.is_empty()));
        self.instances = instances;
    }

    /// Quads for the current camera; `right`/`up` are the camera axes, `view` the view direction.
    pub fn batches(&self, right: Vec3, up: Vec3, view: Vec3) -> Vec<Batch> {
        let mut out: Vec<Batch> = Vec::new();
        for inst in &self.instances {
            for em in &inst.emitters {
                if em.particles.is_empty() {
                    continue;
                }
                let p = &inst.def.particles[em.def_index];
                if p.model.is_some() {
                    continue;
                }
                let tex = self.lib.texture_path(&p.texture).cloned();
                let bi = match out
                    .iter()
                    .position(|b| b.texture == tex && b.blend == p.blend && b.no_z == p.no_z)
                {
                    Some(i) => i,
                    None => {
                        out.push(Batch {
                            texture: tex,
                            blend: p.blend,
                            no_z: p.no_z,
                            verts: Vec::new(),
                        });
                        out.len() - 1
                    }
                };
                let frames = p.anim_cols * p.anim_rows;
                for q in &em.particles {
                    let (ax, ay) = match p.orient {
                        Orient::Camera => (right, up),
                        Orient::Fixed(a, b) => (a, b),
                        Orient::Velocity => {
                            let u = q.vel.normalize_or_zero();
                            if u == Vec3::ZERO {
                                (right, up)
                            } else {
                                (view.cross(u).normalize_or_zero(), u)
                            }
                        }
                    };
                    let (s, c) = q.rot.sin_cos();
                    let u_axis = ax * c + ay * s;
                    let v_axis = ay * c - ax * s;
                    let hx = u_axis * (q.size[0].max(0.0) * 0.25);
                    let hy = v_axis * (q.size[1].max(0.0) * 0.25);
                    let col = p.colour_at(q.age, q.total);
                    let colour = [col[0] / 255.0, col[1] / 255.0, col[2] / 255.0, col[3] / 255.0];
                    let frame = if p.anim_speed != 0.0 {
                        ((q.anim * frames as f32) as u32 + q.frame0) % frames
                    } else {
                        q.frame0 % frames
                    };
                    let (cu, cv) = (frame % p.anim_cols, frame / p.anim_cols);
                    let (du, dv) = (1.0 / p.anim_cols as f32, 1.0 / p.anim_rows as f32);
                    let (u0, v0) = (cu as f32 * du, cv as f32 * dv);
                    let (u1, v1) = (u0 + du, v0 + dv);
                    let corner = |o: Vec3, u: f32, v: f32| PVertex {
                        pos: (q.pos + o).to_array(),
                        uv: [u, v],
                        colour,
                    };
                    let a = corner(-hx + hy, u0, v0);
                    let b = corner(hx + hy, u1, v0);
                    let cc = corner(hx - hy, u1, v1);
                    let d = corner(-hx - hy, u0, v1);
                    out[bi].verts.extend_from_slice(&[a, b, cc, a, cc, d]);
                }
            }
        }
        out
    }

    /// Live `ModelName` particles: the `.xgm` under `pak/`, a world matrix (translation, YXZ spin, size scale) and the colour precalc.
    pub fn mesh_instances(&self) -> Vec<MeshInstance> {
        let mut out = Vec::new();
        for inst in &self.instances {
            for em in &inst.emitters {
                let p = &inst.def.particles[em.def_index];
                let Some(path) = p.model.as_ref() else {
                    continue;
                };
                for q in &em.particles {
                    let col = p.colour_at(q.age, q.total);
                    let euler = q.model_euler;
                    let rot = Mat4::from_euler(EulerRot::YXZ, euler.y, euler.x, euler.z);
                    let scale = Mat4::from_scale(Vec3::new(q.size[0], q.size[1], q.size[0]));
                    out.push(MeshInstance {
                        path: path.clone(),
                        world: Mat4::from_translation(q.pos) * rot * scale,
                        tint: [col[0] / 255.0, col[1] / 255.0, col[2] / 255.0, col[3] / 255.0],
                    });
                }
            }
        }
        out
    }
}

/// One mesh particle ready to draw.
pub struct MeshInstance {
    /// Pak-relative, e.g. `effects/fx_mesh/bombshockwave.xgm`.
    pub path: String,
    pub world: Mat4,
    pub tint: [f32; 4],
}

/// `Ry * Rx * Rz` from `PositionDeltaRot` degrees. Identity when the tag is absent.
fn delta_frame(p: &ParticleDef) -> Mat3 {
    match p.position_delta_rot {
        Some(deg) => {
            let r = deg * DEG;
            Mat3::from_euler(EulerRot::YXZ, r.y, r.x, r.z)
        }
        None => Mat3::IDENTITY,
    }
}

fn self_rand(seed: &mut u32) -> f32 {
    let mut x = *seed;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *seed = x;
    (x >> 8) as f32 / (1u32 << 24) as f32
}

fn spawn_particle(seed: &mut u32, p: &ParticleDef, m: &Mat4, dt: f32) -> Particle {
    let mut r11 = || self_rand(seed) * 2.0 - 1.0;
    let off = p.position
        + Vec3::new(
            r11() * p.position_delta.x,
            r11() * p.position_delta.y,
            r11() * p.position_delta.z,
        );
    let vel = p.velocity
        + Vec3::new(
            r11() * p.velocity_delta.x,
            r11() * p.velocity_delta.y,
            r11() * p.velocity_delta.z,
        );
    // PositionDeltaRot is folded into the emitter frame (MoveEffect), so both the offset and the velocity turn.
    let frame = delta_frame(p);
    let off = frame * off;
    let vel = frame * vel;
    let origin = m.w_axis.truncate();
    let (off, vel) = if p.local_position {
        (m.transform_vector3(off), m.transform_vector3(vel))
    } else {
        (off, vel)
    };
    let size = if p.lock_aspect {
        let r = r11();
        [p.size[0] + p.size_delta[0] * r, p.size[1] + p.size_delta[1] * r]
    } else {
        [p.size[0] + p.size_delta[0] * r11(), p.size[1] + p.size_delta[1] * r11()]
    };
    // GenerateParticle: remaining = Life; decay = 1, or 1 + LifeDelta * rand(-1,1).
    let decay = if p.life_delta == 0.0 {
        1.0
    } else {
        1.0 + p.life_delta * r11()
    };
    let rot = p.rotation + p.rotation_delta * r11();
    let spin = p.spin + p.spin_delta * r11();
    let model_euler = p.model_rot
        + Vec3::new(
            p.model_rot_delta.x * r11(),
            p.model_rot_delta.y * r11(),
            p.model_rot_delta.z * r11(),
        );
    let frames = p.anim_cols * p.anim_rows;
    let mut frame0 = 0;
    if p.random_u {
        frame0 += ((self_rand(seed) * p.anim_cols as f32) as u32).min(p.anim_cols - 1);
    }
    if p.random_v {
        frame0 += ((self_rand(seed) * p.anim_rows as f32) as u32).min(p.anim_rows - 1) * p.anim_cols;
    }
    let spread = self_rand(seed) * dt;
    Particle {
        pos: origin + off + vel * spread,
        vel,
        size,
        rot,
        spin,
        life: p.life,
        decay,
        total: p.life,
        age: 0.0,
        anim: 0.0,
        frame0: frame0 % frames.max(1),
        model_euler,
        model_spin: p.model_spin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLASH: &str = "<Effects><Name>KartLaunchBoost</Name><Particle><Name>Flash</Name>\
        <MaterialName>BaseParticleAdditive</MaterialName><TextureName>vfx_speedlines.tga</TextureName>\
        <SpawnRate>-1</SpawnRate><SizeX>1</SizeX><SizeY>1</SizeY><ScaleX>130</ScaleX><ScaleY>130</ScaleY>\
        <Life>0.25</Life><RotationVelocity>90</RotationVelocity>\
        <StartColour><alpha>0</alpha><red>0</red><green>0</green><blue>0</blue></StartColour>\
        <MidColour><alpha>100</alpha><red>206</red><green>224</green><blue>230</blue></MidColour>\
        <EndColour><alpha>0</alpha><red>0</red><green>0</green><blue>0</blue></EndColour>\
        <MidColourTime>0.125</MidColourTime></Particle></Effects>";

    #[test]
    fn load_reads_the_original_units() {
        let e = EffectDef::parse(FLASH).unwrap();
        let p = &e.particles[0];
        assert_eq!(p.blend, Blend::Additive);
        assert_eq!(p.texture, "vfx_speedlines");
        assert!((p.spin + 90.0 * DEG).abs() < 1e-5, "RotationVelocity is negated on load");
        assert_eq!(p.size, [1.0, 1.0]);
        assert_eq!(p.mid_time_end, 0.125, "MidColourTimeEnd defaults to MidColourTime");
        let bare = EffectDef::parse("<Effects><Particle></Particle></Effects>").unwrap();
        assert_eq!(bare.particles[0].life, 5.0, "CXGSEmitterParams Life default is 5");
    }

    #[test]
    fn colour_precalc_start_mid_hold_end() {
        let mut p = EffectDef::parse(FLASH).unwrap().particles[0].clone();
        assert_eq!(p.colour_at(0.0, 0.25)[3], 0.0);
        assert!((p.colour_at(0.0625, 0.25)[3] - 50.0).abs() < 1e-3);
        assert_eq!(p.colour_at(0.125, 0.25)[3], 100.0);
        assert!((p.colour_at(0.1875, 0.25)[3] - 50.0).abs() < 1e-3);
        // hold between MidColourTime and MidColourTimeEnd
        p.mid_time_end = 0.2;
        assert_eq!(p.colour_at(0.18, 0.25)[3], 100.0);
        // two-colour mode
        p.mid_time = 0.0;
        assert_eq!(p.colour_at(0.125, 0.25)[3], 0.0);
    }

    #[test]
    fn burst_spawns_once_and_size_grows_by_the_scale_rate() {
        let mut sys = ParticleSystem::new(EffectLib::default());
        let def = std::rc::Rc::new(EffectDef::parse(FLASH).unwrap());
        sys.lib.cache.insert("kartlaunchboost".into(), Some(def));
        let id = sys.spawn("KartLaunchBoost", Mat4::IDENTITY).unwrap();
        sys.update(0.1);
        assert_eq!(sys.particle_count(), 1, "SpawnRate -1 = a burst of one");
        sys.update(0.1);
        assert_eq!(sys.particle_count(), 1, "no respawn delay: the emitter is done");
        let q = sys.instances[0].emitters[0].particles[0];
        assert_eq!(q.decay, 1.0, "LifeDelta 0 keeps a decay of 1");
        // spawned in the first step (age 0, life still 0.25), then one step of decay and growth
        assert!((q.life - 0.15).abs() < 1e-4, "{}", q.life);
        assert!((q.size[0] - (1.0 + 130.0 * 0.1)).abs() < 1e-3, "{}", q.size[0]);
        sys.update(0.2);
        assert!(!sys.alive(id), "life 0.25 s: the instance ends with its last particle");
    }

    #[test]
    fn life_delta_scales_the_decay() {
        let xml = FLASH
            .replace("<Life>0.25</Life>", "<Life>1</Life><LifeDelta>0.5</LifeDelta>");
        let mut sys = ParticleSystem::new(EffectLib::default());
        sys.lib
            .cache
            .insert("kartlaunchboost".into(), Some(std::rc::Rc::new(EffectDef::parse(&xml).unwrap())));
        sys.seed = 1;
        sys.spawn("KartLaunchBoost", Mat4::IDENTITY).unwrap();
        sys.update(0.05);
        let q = sys.instances[0].emitters[0].particles[0];
        assert!(
            (0.5..=1.5).contains(&q.decay),
            "decay = 1 + LifeDelta * rand(-1,1), got {}",
            q.decay
        );
        assert!(
            (q.decay - 1.0).abs() > 1e-4,
            "LifeDelta 0.5 must move the decay off 1"
        );
        // the spawn step does not advance the new particle; the next step subtracts dt * decay
        assert!((q.life - 1.0).abs() < 1e-4, "spawn leaves remaining at Life, got {}", q.life);
        let decay = q.decay;
        sys.update(0.05);
        let q = sys.instances[0].emitters[0].particles[0];
        assert!((q.life - (1.0 - 0.05 * decay)).abs() < 1e-4, "{}", q.life);
        assert!((q.total - 1.0).abs() < 1e-6, "colour span stays the emitter Life");
    }

    #[test]
    fn position_delta_rot_turns_the_scatter_with_the_emitter_frame() {
        let z90 = delta_frame(&ParticleDef::parse(
            roxmltree::Document::parse(
                "<Particle><PositionDeltaRot><x>0</x><y>0</y><z>90</z></PositionDeltaRot></Particle>",
            )
            .unwrap()
            .root_element(),
        ));
        let turned = z90 * Vec3::X;
        assert!(
            (turned - Vec3::Y).length() < 1e-4,
            "Rz 90 degrees takes +X to +Y, got {turned}"
        );
        let xml = "<Effects><Particle><SpawnRate>-1</SpawnRate><Life>5</Life>\
            <PositionDelta><x>1</x><y>0</y><z>0</z></PositionDelta>\
            <PositionDeltaRot><x>0</x><y>0</y><z>90</z></PositionDeltaRot></Particle></Effects>";
        let mut sys = ParticleSystem::new(EffectLib::default());
        sys.lib
            .cache
            .insert("t".into(), Some(std::rc::Rc::new(EffectDef::parse(xml).unwrap())));
        sys.spawn("t", Mat4::IDENTITY).unwrap();
        sys.update(0.05);
        let q = sys.instances[0].emitters[0].particles[0];
        assert!(q.pos.x.abs() < 1e-4 && q.pos.z.abs() < 1e-4, "scatter stays on Y, got {}", q.pos);
        assert!(q.pos.y.abs() <= 1.0 + 1e-4, "{}", q.pos.y);
    }

    #[test]
    fn point_gravity_pulls_along_the_direction_to_the_point() {
        let xml = "<Effects><Particle><SpawnRate>-1</SpawnRate><Life>5</Life>\
            <PointGravity><x>0</x><y>3</y><z>0</z></PointGravity>\
            <PointGravityStrength>10</PointGravityStrength></Particle></Effects>";
        let mut sys = ParticleSystem::new(EffectLib::default());
        sys.lib
            .cache
            .insert("t".into(), Some(std::rc::Rc::new(EffectDef::parse(xml).unwrap())));
        sys.spawn("t", Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)))
            .unwrap();
        sys.update(0.1);
        sys.update(0.1);
        let q = sys.instances[0].emitters[0].particles[0];
        // point is 3 above the emitter; the step adds strength * dt along that unit direction
        assert!((q.vel.y - 1.0).abs() < 1e-3, "vel {}", q.vel);
        assert!(q.vel.x.abs() < 1e-4 && q.vel.z.abs() < 1e-4, "{}", q.vel);
    }

    #[test]
    fn rate_emitter_accumulates_and_stops_on_remove() {
        let xml = FLASH.replace("<SpawnRate>-1</SpawnRate>", "<SpawnRate>10</SpawnRate>");
        let mut sys = ParticleSystem::new(EffectLib::default());
        sys.lib
            .cache
            .insert("kartlaunchboost".into(), Some(std::rc::Rc::new(EffectDef::parse(&xml).unwrap())));
        let id = sys.spawn("KartLaunchBoost", Mat4::IDENTITY).unwrap();
        for _ in 0..10 {
            sys.update(0.02);
        }
        // 10/s for 0.2 s = 2 (float accumulation may land just under)
        assert!((1..=2).contains(&sys.particle_count()));
        sys.remove(id);
        for _ in 0..20 {
            sys.update(0.02);
        }
        assert!(!sys.alive(id));
    }

    #[test]
    fn real_data_resolves_names_and_textures() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets292");
        if !root.exists() {
            return;
        }
        let mut lib = EffectLib::load(&root);
        let mut ok = 0;
        let mut missing_tex = std::collections::BTreeSet::new();
        let names: Vec<String> = lib.names().cloned().collect();
        for n in &names {
            if let Some(e) = lib.get(n) {
                ok += 1;
                for p in e
                    .particles
                    .iter()
                    .filter(|p| p.skipped.is_none() && p.model.is_none())
                {
                    if lib.texture_path(&p.texture).is_none() {
                        missing_tex.insert(p.texture.clone());
                    }
                }
            }
        }
        eprintln!(
            "effects resolved {ok}/{} ; textures missing {:?}",
            names.len(),
            missing_tex
        );
        assert!(ok * 10 >= names.len() * 9, "most vfxlist names resolve to an effect file");
        assert!(lib.get("KartLaunchBoost").is_some());
    }

    #[test]
    fn mesh_particle_spins_and_is_not_a_quad() {
        let xml = "<Effects><Name>Shock</Name><Particle><Name>ShockwaveMesh</Name>\
            <ModelName>Data\\Effects\\fx_mesh\\BombShockwave.xgm</ModelName>\
            <SpawnRate>-1</SpawnRate><SizeX>1</SizeX><SizeY>2</SizeY><Life>2</Life>\
            <ModelRotationVelocity><x>0</x><y>360</y><z>0</z></ModelRotationVelocity>\
            </Particle></Effects>";
        let def = EffectDef::parse(xml).unwrap();
        assert_eq!(
            def.particles[0].model.as_deref(),
            Some("effects/fx_mesh/bombshockwave.xgm")
        );
        let pak = EffectDef::parse(
            "<Effects><Particle><ModelName>EFFECTPAK:\\fx_mesh\\HalTornado.xgm</ModelName></Particle></Effects>",
        )
        .unwrap();
        assert_eq!(
            pak.particles[0].model.as_deref(),
            Some("effects/fx_mesh/haltornado.xgm")
        );
        let mut sys = ParticleSystem::new(EffectLib::default());
        sys.lib
            .cache
            .insert("shock".into(), Some(std::rc::Rc::new(def)));
        sys.spawn("Shock", Mat4::IDENTITY).unwrap();
        sys.update(0.01);
        sys.update(0.25);
        assert!(sys.batches(Vec3::X, Vec3::Y, Vec3::Z).is_empty());
        let meshes = sys.mesh_instances();
        assert_eq!(meshes.len(), 1);
        let expected = Mat4::from_euler(EulerRot::YXZ, 90.0_f32.to_radians(), 0.0, 0.0)
            * Mat4::from_scale(Vec3::new(1.0, 2.0, 1.0));
        let got = meshes[0].world.transform_vector3(Vec3::X);
        let want = expected.transform_vector3(Vec3::X);
        assert!((got - want).length() < 1e-3, "{got} vs {want}");
        let sy = meshes[0].world.transform_vector3(Vec3::Y).length();
        assert!((sy - 2.0).abs() < 1e-3, "{sy}");
    }

    #[test]
    fn placed_effect_uses_the_helper_when_there_is_no_position() {
        let xml = "<MasterEffects><Effect><Name>Dandelions_Drifting1</Name>\
            <File>ENV_FX/Dandelions_Drifting.xml</File><Helper>VFX_Dandelions001</Helper>\
            <PositionDelta><x>30</x><y>15</y><z>30</z></PositionDelta>\
            <ActivationRadius>300</ActivationRadius></Effect></MasterEffects>";
        let entries = parse_vfxlist(xml);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].helper.as_deref(), Some("VFX_Dandelions001"));
        assert!(entries[0].position.is_none());
        let p = placed_effect_pos(&entries[0], |name| {
            assert_eq!(name, "VFX_Dandelions001");
            Some(Vec3::new(4.0, 5.0, 6.0))
        });
        assert_eq!(p, Some(Vec3::new(4.0, 5.0, 6.0)));
        let pinned = "<MasterEffects><Effect><Name>Dust</Name><File>a.xml</File>\
            <PositionXYZ><x>1</x><y>2</y><z>3</z></PositionXYZ><Helper>Ignored</Helper></Effect></MasterEffects>";
        let pinned = parse_vfxlist(pinned);
        let p = placed_effect_pos(&pinned[0], |_| Some(Vec3::ZERO));
        assert_eq!(p, Some(Vec3::new(1.0, 2.0, 3.0)));
    }

    #[test]
    fn world_collision_lifts_a_falling_particle() {
        let xml = "<Effects><Particle><Name>Snow</Name><SpawnRate>-1</SpawnRate>\
            <WorldCollision>true</WorldCollision><Mass>0.1</Mass>\
            <SizeX>0.8</SizeX><SizeY>0.8</SizeY><Life>5</Life>\
            <PositionXYZ><x>0</x><y>1</y><z>0</z></PositionXYZ>\
            <Velocity><x>0</x><y>-10</y><z>0</z></Velocity>\
            </Particle></Effects>";
        let def = EffectDef::parse(xml).unwrap();
        assert!(def.particles[0].world_collision);
        assert!((def.particles[0].mass - 0.1).abs() < 1e-6);
        let mut sys = ParticleSystem::new(EffectLib::default());
        sys.lib.cache.insert("snow".into(), Some(std::rc::Rc::new(def)));
        sys.spawn("Snow", Mat4::IDENTITY).unwrap();
        sys.update_world(0.01, &|_| Some((0.0, Vec3::Y)));
        sys.update_world(0.2, &|_| Some((0.0, Vec3::Y)));
        let q = &sys.instances[0].emitters[0].particles[0];
        assert!(q.pos.y > 0.15 && q.pos.y < 0.3, "sat on the ground, got {}", q.pos.y);
        assert!(q.vel.y > 0.0, "bounced, got {}", q.vel.y);
    }
}
