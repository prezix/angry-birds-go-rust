//! Prop clips (`.xga` storage type 1): one rigid transform per mesh, the same records the ferris wheel,
//! cable cars and carnival rides ship. `XModel` already bakes each mesh's frame-0 `anim_matrix` into the
//! vertices, so a frame is `helper * M(t) * M(0)^{-1}`.
//!
//! Storage type 1 swaps the Y and Z columns after `T * R * S` (`GenerateAnimationData`, ext word 6 = 0).
//! That swapped matrix matches the `.xgm` `anim_matrix` at time 0 (checked on `Ferris_Stand`).
use abgtool::anim::{self, Anim, Trs};
use abgtool::skin::trs_matrix;
use glam::Mat4;
use std::path::Path;

pub struct PropClip {
    anim: Anim,
    /// (mesh name, group index, swap Y/Z columns)
    groups: Vec<(String, usize, bool)>,
}

/// `T * R * S`, then the storage-type-1 fix-up. The decompile names it a Y/Z column swap; against the
/// baked `anim_matrix` it is the Y and Z components of every column (output Y/Z), which also exchanges
/// the translation's Y and Z. `Ferris_Stand` at frame 0 lands on that matrix.
pub fn engine_mat(trs: Trs, swap_yz: bool) -> Mat4 {
    let m = Mat4::from_cols_array(&trs_matrix(trs.scale, trs.rot, trs.pos));
    if !swap_yz {
        return m;
    }
    let mut o = m;
    for axis in [&mut o.x_axis, &mut o.y_axis, &mut o.z_axis, &mut o.w_axis] {
        let y = axis.y;
        axis.y = axis.z;
        axis.z = y;
    }
    o
}

impl PropClip {
    pub fn open(path: &Path) -> Result<PropClip, String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let anim = anim::parse(&data).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut groups = Vec::new();
        for (i, g) in anim.groups.iter().enumerate() {
            let Some(name) = g.name.clone().filter(|n| !n.is_empty()) else {
                continue;
            };
            let swap = g.track_set.as_ref().is_some_and(|t| t.engine_swaps_yz());
            if g.track_set.as_ref().is_some_and(|t| !t.tracks.is_empty()) {
                groups.push((name, i, swap));
            }
        }
        if groups.is_empty() {
            return Err(format!("{}: no prop tracks", path.display()));
        }
        Ok(PropClip { anim, groups })
    }

    fn sample_mat(&self, group: usize, swap: bool, time: f32) -> Option<Mat4> {
        let dur = self.anim.duration();
        let t = if dur > 1.0e-4 {
            time.rem_euclid(dur)
        } else {
            0.0
        };
        let trs = self.anim.sample(group, 0, t)?;
        Some(engine_mat(trs, swap))
    }

    /// Motion since frame 0 for the mesh named `name`. Identity when the clip has no such mesh.
    pub fn delta(&self, name: &str, time: f32) -> Mat4 {
        let Some((_, group, swap)) = self
            .groups
            .iter()
            .find(|(n, _, _)| n.eq_ignore_ascii_case(name))
        else {
            return Mat4::IDENTITY;
        };
        let (Some(m0), Some(mt)) = (
            self.sample_mat(*group, *swap, 0.0),
            self.sample_mat(*group, *swap, time),
        ) else {
            return Mat4::IDENTITY;
        };
        mt * m0.inverse()
    }
}

/// One placed, animated track prop (cable car, wheel, ride).
pub struct TrackProp {
    pub world: Mat4,
    pub model: crate::xmodel::XModel,
    pub clip: PropClip,
}

/// Helpers whose env-object row names an `.xga` become drawable props.
pub fn load_track_props(
    scene: &mut crate::render3d::Scene3d,
    assets: &mut crate::drive::DriveAssets,
    assets_dir: &Path,
    track: &crate::trackworld::TrackWorld,
) -> Vec<TrackProp> {
    use crate::items::envobjs::{env_object_for_helper, ENV_OBJECTS};
    let Some((theme, _)) = track.name.split_once('/') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for h in &track.stm.pvs.helpers {
        let Some(ei) = env_object_for_helper(&h.name) else {
            continue;
        };
        let e = &ENV_OBJECTS[ei];
        let (Some(model_rel), Some(anim_rel)) = (e.model, e.anim) else {
            continue;
        };
        let model_rel = format!(
            "pak/environments/{theme}/models/{}",
            model_rel.split_once(':').map(|(_, p)| p).unwrap_or(model_rel)
        );
        let anim_path = assets_dir
            .parent()
            .unwrap_or(assets_dir)
            .join("assets292")
            .join(format!(
                "pak/environments/{theme}/models/{}",
                anim_rel.split_once(':').map(|(_, p)| p).unwrap_or(anim_rel)
            ));
        let Ok(clip) = PropClip::open(&anim_path) else {
            continue;
        };
        let Some(model) = assets.load_xmodel(scene, assets_dir, &model_rel) else {
            continue;
        };
        out.push(TrackProp {
            world: Mat4::from_cols_array(&h.matrix),
            model,
            clip,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ferris() -> Option<PropClip> {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join(
            "../assets292/pak/environments/theme006/models/animations/animgeo_ferriswheelt006r002.xga",
        );
        PropClip::open(&p).ok()
    }

    #[test]
    fn frame0_matches_the_baked_anim_matrix() {
        let Some(clip) = ferris() else {
            return;
        };
        let (g, swap) = clip
            .groups
            .iter()
            .find(|(n, _, _)| n == "Ferris_Stand")
            .map(|(_, g, s)| (*g, *s))
            .expect("stand");
        // sample at 0 through the clip's own wrap (duration > 0, rem 0 = 0)
        let trs = clip.anim.sample(g, 0, 0.0).unwrap();
        let m = engine_mat(trs, swap);
        let t = m.w_axis.truncate();
        assert!(
            (t - glam::Vec3::new(68.536, -32.864, -343.107)).length() < 0.05,
            "frame-0 translation {t}, swap {swap}"
        );
    }

    #[test]
    fn the_wheel_moves_and_the_stand_stays() {
        let Some(clip) = ferris() else {
            return;
        };
        let stand = clip.delta("Ferris_Stand", 3.3).w_axis.truncate();
        let wheel = clip.delta("Ferris_Wheel", 3.3).w_axis.truncate();
        assert!(stand.length() < 0.05, "stand drifted {stand}");
        assert!(
            wheel.length() > 5.0,
            "wheel should travel along the rim, got {wheel}"
        );
    }
}
