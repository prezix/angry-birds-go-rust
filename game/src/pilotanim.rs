//! Driver-bird playback. The character `.xgm` is a bind pose; the race clips live in
//! `pak/characters/animation/<bird>/*.xga` and are sampled by `abgtool::skin` (`Rig::pose`,
//! `GenerateAnimationData` / `GenerateAnimationData_Physique`). Skin matrices are
//! `world * inverse_bind`. The posed vertices then go through the same `anim_matrix` and Y/Z
//! swap `XModel::load` already applies, so the bird stays in the kart frame the static mesh used.
use crate::render3d::{Scene3d, SurfaceStyle, TVertex3, TexMeshData};
use crate::xmodel::TextureIndex;
use abgtool::anim::{self, Anim, Trs};
use abgtool::skin::{M4, Rig};
use abgtool::xgm::{self, Node};
use glam::{Mat4, Quat, Vec3};
use std::path::{Path, PathBuf};

struct Vert {
    pos: [f32; 3],
    nrm: [f32; 3],
    w: [f32; 8],
    bones: [u8; 8],
    infl: u8,
}

struct Part {
    mesh: Option<crate::render3d::MeshId>,
    verts: Vec<Vert>,
    scratch: Vec<TVertex3>,
    indices: Vec<u32>,
    anim: Option<[f32; 16]>,
    zup: bool,
}

/// Which clip replaces the race idle. `Drive` keeps idle, steer blends and `ready_to_race`.
/// The other values are the clip files of the same names. `Taunt` is loaded; its anim-state id is not in the dump,
/// so nothing selects it yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PilotGesture {
    Drive,
    Garage,
    Powerup,
    Dizzy,
    Intro,
    OutroWin,
    OutroLose,
}

pub struct PilotAnim {
    rig: Rig,
    idle: Anim,
    left: Option<Anim>,
    right: Option<Anim>,
    ready: Option<Anim>,
    garage: Option<Anim>,
    powerup: Option<Anim>,
    dizzy: Option<Anim>,
    /// Loaded from `*_taunt.xga`. No `SetAnimState` id for it was in the dump, so it is not selected.
    #[allow(dead_code)]
    taunt: Option<Anim>,
    intro: Option<Anim>,
    outro_win: Option<Anim>,
    outro_lose: Option<Anim>,
    /// `attach_1` in the bird's space, so the kart seat can pin it the same way a static part is pinned.
    pub attach: Option<Mat4>,
    parts: Vec<Part>,
}

fn node_matrix(n: &Node) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::from(n.scale),
        Quat::from_array(n.rotation_engine),
        Vec3::from(n.position),
    )
}

fn wrap(clip: &Anim, time: f32) -> f32 {
    let d = clip.duration();
    if d > 1.0e-4 {
        time.rem_euclid(d)
    } else {
        0.0
    }
}

fn lerp_trs(a: Trs, b: Trs, t: f32) -> Trs {
    let l3 = |x: [f32; 3], y: [f32; 3]| {
        [
            x[0] + t * (y[0] - x[0]),
            x[1] + t * (y[1] - x[1]),
            x[2] + t * (y[2] - x[2]),
        ]
    };
    let mut dot = a.rot[0] * b.rot[0] + a.rot[1] * b.rot[1] + a.rot[2] * b.rot[2] + a.rot[3] * b.rot[3];
    let mut sign = 1.0f32;
    if dot < 0.0 {
        dot = -dot;
        sign = -1.0;
    }
    let (mut wa, mut wb) = (1.0 - t, sign * t);
    if dot < 0.99 && dot > -1.0 {
        let omega = dot.clamp(-1.0, 1.0).acos();
        let s = omega.sin();
        if s.abs() > 1.0e-5 {
            wa = ((1.0 - t) * omega).sin() / s;
            wb = sign * (t * omega).sin() / s;
        }
    }
    Trs {
        scale: l3(a.scale, b.scale),
        rot: [
            a.rot[0] * wa + b.rot[0] * wb,
            a.rot[1] * wa + b.rot[1] * wb,
            a.rot[2] * wa + b.rot[2] * wb,
            a.rot[3] * wa + b.rot[3] * wb,
        ],
        pos: l3(a.pos, b.pos),
    }
}

fn find_clip_dir(root: &Path, stem: &str) -> Option<(PathBuf, String)> {
    let base = root.join("pak/characters/animation");
    let flat = stem.replace('_', "");
    let names = [
        stem.to_string(),
        format!("{stem}bird"),
        flat.clone(),
        format!("{flat}bird"),
    ];
    for n in &names {
        let dir = base.join(n);
        if dir.join(format!("{n}_raceidle1.xga")).is_file() {
            return Some((dir, n.clone()));
        }
    }
    let rd = std::fs::read_dir(&base).ok()?;
    let stem_l = stem.to_ascii_lowercase();
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.to_ascii_lowercase().contains(&stem_l)
            && e.path().join(format!("{n}_raceidle1.xga")).is_file()
        {
            return Some((e.path(), n));
        }
    }
    None
}

fn load_xga(path: &Path) -> Result<Anim, String> {
    let d = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    anim::parse(&d).map_err(|e| format!("{}: {e}", path.display()))
}

fn orient_point(p: [f32; 3], m: Option<[f32; 16]>, zup: bool) -> [f32; 3] {
    let p = match m {
        Some(m) => [
            p[0] * m[0] + p[1] * m[4] + p[2] * m[8] + m[12],
            p[0] * m[1] + p[1] * m[5] + p[2] * m[9] + m[13],
            p[0] * m[2] + p[1] * m[6] + p[2] * m[10] + m[14],
        ],
        None => p,
    };
    if zup {
        [p[0], p[2], p[1]]
    } else {
        p
    }
}

fn orient_dir(p: [f32; 3], m: Option<[f32; 16]>, zup: bool) -> [f32; 3] {
    let p = match m {
        Some(m) => [
            p[0] * m[0] + p[1] * m[4] + p[2] * m[8],
            p[0] * m[1] + p[1] * m[5] + p[2] * m[9],
            p[0] * m[2] + p[1] * m[6] + p[2] * m[10],
        ],
        None => p,
    };
    let p = if zup { [p[0], p[2], p[1]] } else { p };
    let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
    if l > 1.0e-8 {
        [p[0] / l, p[1] / l, p[2] / l]
    } else {
        [0.0, 1.0, 0.0]
    }
}

impl Vert {
    fn apply(&self, skin: &[M4]) -> ([f32; 3], [f32; 3]) {
        if self.infl == 0 {
            return (self.pos, self.nrm);
        }
        let (mut op, mut on) = ([0.0f32; 3], [0.0f32; 3]);
        let mut wsum = 0.0;
        for j in 0..self.infl as usize {
            let w = self.w[j];
            let Some(m) = skin.get(self.bones[j] as usize) else {
                continue;
            };
            let tp = [
                m[0] * self.pos[0] + m[4] * self.pos[1] + m[8] * self.pos[2] + m[12],
                m[1] * self.pos[0] + m[5] * self.pos[1] + m[9] * self.pos[2] + m[13],
                m[2] * self.pos[0] + m[6] * self.pos[1] + m[10] * self.pos[2] + m[14],
            ];
            let tn = [
                m[0] * self.nrm[0] + m[4] * self.nrm[1] + m[8] * self.nrm[2],
                m[1] * self.nrm[0] + m[5] * self.nrm[1] + m[9] * self.nrm[2],
                m[2] * self.nrm[0] + m[6] * self.nrm[1] + m[10] * self.nrm[2],
            ];
            for c in 0..3 {
                op[c] += tp[c] * w;
                on[c] += tn[c] * w;
            }
            wsum += w;
        }
        if wsum <= 0.0 {
            return (self.pos, self.nrm);
        }
        let l = (on[0] * on[0] + on[1] * on[1] + on[2] * on[2]).sqrt();
        if l > 0.0 {
            on = [on[0] / l, on[1] / l, on[2] / l];
        }
        (op, on)
    }
}

impl Part {
    fn deform(&mut self, skin: &[M4]) {
        for (i, v) in self.verts.iter().enumerate() {
            let (p, n) = v.apply(skin);
            self.scratch[i].pos = orient_point(p, self.anim, self.zup);
            self.scratch[i].normal = orient_dir(n, self.anim, self.zup);
        }
    }
}

impl PilotAnim {
    /// CPU rig only (no GPU). `stem` is the model stem (`red`, `king_pig`).
    pub fn open(root: &Path, stem: &str) -> Result<PilotAnim, String> {
        let (dir, prefix) = find_clip_dir(root, stem)
            .ok_or_else(|| format!("no raceidle clip for character {stem}"))?;
        let model_path = root.join(format!("pak/characters/models/{stem}_l02.xgm"));
        let data = std::fs::read(&model_path).map_err(|e| format!("{}: {e}", model_path.display()))?;
        let model = xgm::parse(&data).map_err(|e| format!("{}: {e}", model_path.display()))?;
        let sk = model
            .skeletons
            .first()
            .ok_or_else(|| format!("{stem}: model has no skeleton"))?;
        let rig = Rig::new(sk);
        let idle = load_xga(&dir.join(format!("{prefix}_raceidle1.xga")))?;
        let opt = |name: &str| load_xga(&dir.join(format!("{prefix}_{name}.xga"))).ok();
        let opt_any = |names: &[&str]| names.iter().find_map(|name| opt(name));
        let attach = model
            .nodes
            .iter()
            .find(|n| n.name.eq_ignore_ascii_case("attach_1"))
            .map(node_matrix);
        let mut parts = Vec::new();
        for mesh in &model.meshes {
            if mesh.name.to_ascii_lowercase().contains("outline") {
                continue;
            }
            let zup = mesh.skeleton.is_some();
            for sub in &mesh.submeshes {
                let a = (sub.first_index as usize).min(mesh.indices.len());
                let b = (a + 3 * sub.tri_count as usize).min(mesh.indices.len());
                let mut verts = Vec::new();
                let mut scratch = Vec::new();
                let mut indices = Vec::new();
                let mut remap: std::collections::HashMap<u16, u32> = std::collections::HashMap::new();
                for &i in &mesh.indices[a..b] {
                    let idx = *remap.entry(i).or_insert_with(|| {
                        let k = i as usize;
                        let pos = mesh.positions.get(k).copied().unwrap_or([0.0; 3]);
                        let nrm = mesh.normals.get(k).copied().unwrap_or([0.0, 1.0, 0.0]);
                        let c = mesh.colors.get(k).copied().unwrap_or([255; 4]);
                        let color = [
                            c[0] as f32 / 255.0,
                            c[1] as f32 / 255.0,
                            c[2] as f32 / 255.0,
                            1.0,
                        ];
                        let uv = mesh.uvs.get(k).copied().unwrap_or([0.0, 0.0]);
                        verts.push(Vert {
                            pos,
                            nrm,
                            w: mesh.bone_weights.get(k).copied().unwrap_or([0.0; 8]),
                            bones: mesh.bone_indices.get(k).copied().unwrap_or([0; 8]),
                            infl: mesh.influences.get(k).copied().unwrap_or(0),
                        });
                        scratch.push(TVertex3 {
                            pos,
                            normal: nrm,
                            color,
                            uv,
                        });
                        (verts.len() - 1) as u32
                    });
                    indices.push(idx);
                }
                if indices.is_empty() {
                    continue;
                }
                if zup {
                    for t in indices.chunks_exact_mut(3) {
                        t.swap(1, 2);
                    }
                }
                parts.push(Part {
                    mesh: None,
                    verts,
                    scratch,
                    indices,
                    anim: mesh.anim_matrix,
                    zup,
                });
            }
        }
        if parts.is_empty() {
            return Err(format!("{stem}: no mesh parts"));
        }
        let mut anim = PilotAnim {
            rig,
            idle,
            left: opt("steerleft"),
            right: opt("steerright"),
            ready: opt("ready_to_race").or_else(|| opt("readytorace")),
            garage: opt_any(&["garage1", "garage2", "helmet_garage1"]),
            powerup: opt("powerup"),
            dizzy: opt("dizzy"),
            taunt: opt("taunt"),
            intro: opt_any(&["raceintro", "raceintro2", "raceintro_01", "raceintro_02"]),
            outro_win: opt("raceoutrowin"),
            outro_lose: opt("raceoutrolose"),
            attach,
            parts,
        };
        anim.deform(0.0, 0.0, true, PilotGesture::Drive);
        Ok(anim)
    }

    /// Upload the posed meshes. Falls back to a white texel when a texture name is missing.
    pub fn upload(
        &mut self,
        scene: &mut Scene3d,
        textures: &mut TextureIndex,
        root: &Path,
        stem: &str,
    ) -> Result<(), String> {
        let model_path = root.join(format!("pak/characters/models/{stem}_l02.xgm"));
        let data = std::fs::read(&model_path).map_err(|e| e.to_string())?;
        let model = xgm::parse(&data).map_err(|e| e.to_string())?;
        let mut part_i = 0;
        for mesh in &model.meshes {
            if mesh.name.to_ascii_lowercase().contains("outline") {
                continue;
            }
            for sub in &mesh.submeshes {
                let a = (sub.first_index as usize).min(mesh.indices.len());
                let b = (a + 3 * sub.tri_count as usize).min(mesh.indices.len());
                if a >= b {
                    continue;
                }
                let part = self
                    .parts
                    .get_mut(part_i)
                    .ok_or_else(|| format!("{stem}: part count drifted"))?;
                part_i += 1;
                let mat = sub.material.and_then(|m| model.materials.get(m));
                let tex_name = mat
                    .and_then(|m| m.textures.iter().find(|t| t.0 == 0).or(m.textures.first()))
                    .map(|t| t.1.clone());
                let tex = tex_name
                    .and_then(|n| textures.texture(scene, &n))
                    .unwrap_or_else(|| scene.add_texture(1, 1, vec![255, 255, 255, 255]));
                let data = TexMeshData {
                    vertices: part.scratch.clone(),
                    indices: part.indices.clone(),
                };
                part.mesh = Some(scene.add_dynamic_styled_tex_mesh(&data, tex, SurfaceStyle::Glossy));
            }
        }
        Ok(())
    }

    pub fn load(
        scene: &mut Scene3d,
        textures: &mut TextureIndex,
        root: &Path,
        stem: &str,
    ) -> Result<PilotAnim, String> {
        let mut anim = PilotAnim::open(root, stem)?;
        anim.upload(scene, textures, root, stem)?;
        Ok(anim)
    }

    fn gesture_clip(&self, gesture: PilotGesture) -> Option<&Anim> {
        match gesture {
            PilotGesture::Drive => None,
            PilotGesture::Garage => self.garage.as_ref(),
            PilotGesture::Powerup => self.powerup.as_ref(),
            PilotGesture::Dizzy => self.dizzy.as_ref(),
            PilotGesture::Intro => self.intro.as_ref(),
            PilotGesture::OutroWin => self.outro_win.as_ref(),
            PilotGesture::OutroLose => self.outro_lose.as_ref(),
        }
    }

    fn locals(&self, time: f32, steer: f32, slingshot: bool, gesture: PilotGesture) -> Vec<Trs> {
        if let Some(c) = self.gesture_clip(gesture) {
            return self.rig.pose(c, wrap(c, time));
        }
        if slingshot {
            if let Some(c) = &self.ready {
                return self.rig.pose(c, wrap(c, time));
            }
        }
        let base = self.rig.pose(&self.idle, wrap(&self.idle, time));
        let w = (steer.abs() / 0.35).clamp(0.0, 1.0);
        if w < 0.02 {
            return base;
        }
        let clip = if steer >= 0.0 { &self.right } else { &self.left };
        let Some(clip) = clip else {
            return base;
        };
        let other = self.rig.pose(clip, wrap(clip, time));
        base.into_iter()
            .zip(other)
            .map(|(a, b)| lerp_trs(a, b, w))
            .collect()
    }

    fn skin_at(&self, time: f32, steer: f32, slingshot: bool, gesture: PilotGesture) -> Vec<M4> {
        let local = self.locals(time, steer, slingshot, gesture);
        self.rig.skin_matrices(&self.rig.world(&local))
    }

    fn deform(&mut self, time: f32, steer: f32, slingshot: bool, gesture: PilotGesture) {
        let skin = self.skin_at(time, steer, slingshot, gesture);
        for p in &mut self.parts {
            p.deform(&skin);
        }
    }

    /// Write the posed vertices. `steer` blends idle toward `steerleft` / `steerright`.
    /// `slingshot` plays `ready_to_race` when that clip exists. `gesture` replaces both when its clip loaded.
    pub fn pose(
        &mut self,
        scene: &Scene3d,
        queue: &wgpu::Queue,
        time: f32,
        steer: f32,
        slingshot: bool,
        gesture: PilotGesture,
    ) {
        self.deform(time, steer, slingshot, gesture);
        for p in &self.parts {
            if let Some(id) = p.mesh {
                scene.write_tex_vertices(queue, id, &p.scratch);
            }
        }
    }

    pub fn draws(&self, out: &mut Vec<crate::render3d::Draw3d>, model: Mat4, tint: [f32; 4]) {
        for p in &self.parts {
            if let Some(mesh) = p.mesh {
                out.push(crate::render3d::Draw3d { mesh, model, tint });
            }
        }
    }

    /// Largest vertex travel between two times of the idle clip, in the posed mesh space.
    #[cfg(test)]
    fn idle_travel(&self, t0: f32, t1: f32) -> f32 {
        let a = self.rig.skin_matrices(&self.rig.world(&self.rig.pose(&self.idle, wrap(&self.idle, t0))));
        let b = self.rig.skin_matrices(&self.rig.world(&self.rig.pose(&self.idle, wrap(&self.idle, t1))));
        let mut worst = 0.0f32;
        for p in &self.parts {
            for v in &p.verts {
                let (pa, _) = v.apply(&a);
                let (pb, _) = v.apply(&b);
                let d = (pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2) + (pa[2] - pb[2]).powi(2);
                worst = worst.max(d);
            }
        }
        worst.sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn red_raceidle_moves_the_mesh() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets292");
        if !root.join("pak/characters/models/red_l02.xgm").exists() {
            return;
        }
        let bird = PilotAnim::open(&root, "red").expect("red pilot");
        let travel = bird.idle_travel(0.0, 0.4);
        assert!(
            travel > 0.02,
            "raceidle should deform the bird between 0s and 0.4s, travel {travel}"
        );
        assert!(bird.powerup.is_some());
        assert!(bird.dizzy.is_some());
        assert!(bird.taunt.is_some());
        assert!(bird.garage.is_some());
        assert!(bird.intro.is_some());
        assert!(bird.outro_win.is_some());
        assert!(bird.outro_lose.is_some());
        let idle = bird.skin_at(0.2, 0.0, false, PilotGesture::Drive);
        let power = bird.skin_at(0.2, 0.0, false, PilotGesture::Powerup);
        assert!(
            idle.iter().zip(&power).any(|(a, b)| a != b),
            "powerup should pose a different skeleton than race idle"
        );
    }
}
