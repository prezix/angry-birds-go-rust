//! Loads the game's `.xgm` models into renderer meshes and builds the simple procedural shapes the tracks need.
use crate::render3d::{MeshData, Vertex3};
use abgtool::xgm;
use glam::{Mat4, Vec3};
use std::path::Path;

pub struct Model {
    pub mesh: MeshData,
    pub nodes: Vec<xgm::Node>,
}

/// Loads a `.xgm`; meshes without stored normals get flat per-triangle normals.
pub fn load_xgm(path: &Path) -> Result<Model, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let model = xgm::parse(&data).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut out = MeshData::default();
    for m in &model.meshes {
        let base = out.vertices.len() as u32;
        if !m.normals.is_empty() {
            for (i, p) in m.positions.iter().enumerate() {
                let c = m.colors[i];
                out.vertices.push(Vertex3 {
                    pos: *p,
                    normal: m.normals[i],
                    color: [
                        c[0] as f32 / 255.0,
                        c[1] as f32 / 255.0,
                        c[2] as f32 / 255.0,
                        1.0,
                    ],
                });
            }
            out.indices
                .extend(m.indices.iter().map(|&i| base + i as u32));
        } else {
            for t in m.indices.chunks_exact(3) {
                let (a, b, c) = (
                    Vec3::from(m.positions[t[0] as usize]),
                    Vec3::from(m.positions[t[1] as usize]),
                    Vec3::from(m.positions[t[2] as usize]),
                );
                let n = (b - a).cross(c - a).normalize_or_zero().to_array();
                for p in [a, b, c] {
                    out.indices.push(out.vertices.len() as u32);
                    out.vertices.push(Vertex3 {
                        pos: p.to_array(),
                        normal: n,
                        color: [1.0, 1.0, 1.0, 1.0],
                    });
                }
            }
        }
    }
    Ok(Model {
        mesh: out,
        nodes: model.nodes,
    })
}

impl Model {
    pub fn node(&self, name: &str) -> Option<&xgm::Node> {
        self.nodes.iter().find(|n| n.name == name)
    }
}

/// Mesh with every vertex colour multiplied by `rgb`.
pub fn tinted(mesh: &MeshData, rgb: [f32; 3]) -> MeshData {
    let mut m = mesh.clone();
    for v in &mut m.vertices {
        v.color = [
            v.color[0] * rgb[0],
            v.color[1] * rgb[1],
            v.color[2] * rgb[2],
            v.color[3],
        ];
    }
    m
}

/// Axis-aligned box, `size` = full extents, centred on the origin.
pub fn cuboid(size: Vec3, color: [f32; 4]) -> MeshData {
    let h = size * 0.5;
    let mut m = MeshData::default();
    let faces: [(Vec3, Vec3, Vec3); 6] = [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (Vec3::NEG_Y, Vec3::Z, Vec3::NEG_X),
        (Vec3::Z, Vec3::Y, Vec3::NEG_X),
        (Vec3::NEG_Z, Vec3::Y, Vec3::X),
    ];
    for (n, up, right) in faces {
        let c = n * h.dot(n.abs());
        let (u, r) = (up * h.dot(up.abs()), right * h.dot(right.abs()));
        let base = m.vertices.len() as u32;
        for (su, sr) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, 1.0), (1.0, -1.0)] {
            m.vertices.push(Vertex3 {
                pos: (c + u * su + r * sr).to_array(),
                normal: n.to_array(),
                color,
            });
        }
        m.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

/// Cone along +Y from y = 0 (base, radius `r`) to y = `h`.
pub fn cone(r: f32, h: f32, sides: usize, color: [f32; 4]) -> MeshData {
    let mut m = MeshData::default();
    let slope = r / h;
    for i in 0..sides {
        let (a0, a1) = (
            i as f32 / sides as f32 * std::f32::consts::TAU,
            (i + 1) as f32 / sides as f32 * std::f32::consts::TAU,
        );
        let am = (a0 + a1) / 2.0;
        let normal = Vec3::new(am.cos(), slope, am.sin()).normalize().to_array();
        let base = m.vertices.len() as u32;
        m.vertices.push(Vertex3 {
            pos: [r * a0.cos(), 0.0, r * a0.sin()],
            normal,
            color,
        });
        m.vertices.push(Vertex3 {
            pos: [r * a1.cos(), 0.0, r * a1.sin()],
            normal,
            color,
        });
        m.vertices.push(Vertex3 {
            pos: [0.0, h, 0.0],
            normal,
            color,
        });
        m.indices.extend([base, base + 1, base + 2]);
    }
    m
}

/// Closed cylinder-ish trunk: a cone with a flat top is enough, so this is a tapered prism along +Y.
pub fn trunk(r_bottom: f32, r_top: f32, h: f32, sides: usize, color: [f32; 4]) -> MeshData {
    let mut m = MeshData::default();
    for i in 0..sides {
        let (a0, a1) = (
            i as f32 / sides as f32 * std::f32::consts::TAU,
            (i + 1) as f32 / sides as f32 * std::f32::consts::TAU,
        );
        let am = (a0 + a1) / 2.0;
        let normal = Vec3::new(am.cos(), 0.0, am.sin()).to_array();
        let base = m.vertices.len() as u32;
        m.vertices.push(Vertex3 {
            pos: [r_bottom * a0.cos(), 0.0, r_bottom * a0.sin()],
            normal,
            color,
        });
        m.vertices.push(Vertex3 {
            pos: [r_bottom * a1.cos(), 0.0, r_bottom * a1.sin()],
            normal,
            color,
        });
        m.vertices.push(Vertex3 {
            pos: [r_top * a1.cos(), h, r_top * a1.sin()],
            normal,
            color,
        });
        m.vertices.push(Vertex3 {
            pos: [r_top * a0.cos(), h, r_top * a0.sin()],
            normal,
            color,
        });
        m.indices
            .extend([base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    m
}

/// Round pine: trunk + two stacked cones, ready to be placed with a transform.
pub fn pine(scale: f32) -> MeshData {
    let mut m = MeshData::default();
    m.append(
        &trunk(
            0.35 * scale,
            0.25 * scale,
            2.2 * scale,
            7,
            [0.38, 0.25, 0.14, 1.0],
        ),
        Mat4::IDENTITY,
    );
    m.append(
        &cone(2.4 * scale, 4.0 * scale, 9, [0.13, 0.42, 0.18, 1.0]),
        Mat4::from_translation(Vec3::new(0.0, 1.6 * scale, 0.0)),
    );
    m.append(
        &cone(1.8 * scale, 3.4 * scale, 9, [0.17, 0.50, 0.22, 1.0]),
        Mat4::from_translation(Vec3::new(0.0, 3.6 * scale, 0.0)),
    );
    m
}

/// Sleek glossy circular 3D turntable pedestal for the Workshop / Garage kart showroom
/// (matches Angry Birds Go! 2.9.2's stepped chrome-and-white circular platform).
pub fn showroom_turntable() -> MeshData {
    let mut m = MeshData::default();
    let segs = 48u32;
    // Lathe profile (radius, y, rgb) from outer underside up across chrome bevel to flat white deck
    let profile: &[(f32, f32, [f32; 3])] = &[
        (2.42, -0.34, [0.22, 0.24, 0.26]),
        (2.50, -0.22, [0.34, 0.37, 0.40]),
        (2.46, -0.10, [0.68, 0.71, 0.75]),
        (2.30, -0.02, [0.84, 0.87, 0.91]),
        (2.08, -0.02, [0.76, 0.80, 0.86]),
        (2.00, -0.05, [0.66, 0.70, 0.77]),
        (1.94, 0.00, [0.92, 0.94, 0.97]),
        (1.10, 0.015, [0.98, 0.985, 1.0]),
        (0.0, 0.02, [1.0, 1.0, 1.0]),
    ];
    for band in 0..profile.len() - 1 {
        let (r0, y0, c0) = profile[band];
        let (r1, y1, c1) = profile[band + 1];
        let dr = r1 - r0;
        let dy = y1 - y0;
        // Outward/upward profile normal in (r, y) plane: (-dy, dr) -> wait: moving inward (dr < 0) & up (dy > 0) gives outward (+r, +y)
        let n_len = (dr * dr + dy * dy).sqrt().max(1e-5);
        let nr = dy / n_len;
        let ny = -dr / n_len;
        let base = m.vertices.len() as u32;
        for i in 0..=segs {
            let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
            let (ca, sa) = (a.cos(), a.sin());
            let n = Vec3::new(ca * nr, ny, sa * nr).normalize_or_zero().to_array();
            m.vertices.push(Vertex3 {
                pos: [ca * r0, y0, sa * r0],
                normal: n,
                color: [c0[0], c0[1], c0[2], 1.0],
            });
            m.vertices.push(Vertex3 {
                pos: [ca * r1, y1, sa * r1],
                normal: n,
                color: [c1[0], c1[1], c1[2], 1.0],
            });
        }
        for i in 0..segs {
            let a = base + i * 2;
            m.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
    }
    m
}

/// Gleaming faceted 3D Golden Crown hovered above the current leader in the revived
/// `CAPTURE THE CROWN!` (`MODE_CAPTURE_THE_CROWN`) game mode.
pub fn golden_crown() -> MeshData {
    let mut m = MeshData::default();
    let gold_deep = [0.92, 0.66, 0.06, 1.0];
    let gold_bright = [1.0, 0.88, 0.22, 1.0];
    let gold_tip = [1.0, 0.96, 0.55, 1.0];
    let ruby = [0.96, 0.14, 0.20, 1.0];
    let emerald = [0.14, 0.88, 0.36, 1.0];

    let segs = 20u32;
    let r_bot = 0.56f32;
    let r_top = 0.72f32;
    let y_bot = 0.0f32;
    let y_top = 0.42f32;

    // Outer & inner circlet band
    let base = m.vertices.len() as u32;
    for i in 0..=segs {
        let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
        let (ca, sa) = (a.cos(), a.sin());
        let n = Vec3::new(ca, 0.22, sa).normalize_or_zero().to_array();
        m.vertices.push(Vertex3 {
            pos: [ca * r_bot, y_bot, sa * r_bot],
            normal: n,
            color: gold_deep,
        });
        m.vertices.push(Vertex3 {
            pos: [ca * r_top, y_top, sa * r_top],
            normal: n,
            color: gold_bright,
        });
    }
    for i in 0..segs {
        let a = base + i * 2;
        m.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        // Inner face so crown looks solid from every camera angle
        m.indices.extend([a, a + 3, a + 1, a, a + 2, a + 3]);
    }

    // 5 tall royal spikes around the crown + golden tip orbs + alternating ruby/emerald gems
    let spikes = 5usize;
    for s in 0..spikes {
        let a_mid = (s as f32 / spikes as f32) * std::f32::consts::TAU;
        let half_w = std::f32::consts::TAU / (spikes as f32 * 2.25);
        let a0 = a_mid - half_w;
        let a1 = a_mid + half_w;
        let p0 = Vec3::new(a0.cos() * r_top, y_top - 0.02, a0.sin() * r_top);
        let p1 = Vec3::new(a1.cos() * r_top, y_top - 0.02, a1.sin() * r_top);
        let tip = Vec3::new(a_mid.cos() * (r_top + 0.14), y_top + 0.54, a_mid.sin() * (r_top + 0.14));
        let n = Vec3::new(a_mid.cos(), 0.25, a_mid.sin()).normalize_or_zero().to_array();
        let sb = m.vertices.len() as u32;
        m.vertices.push(Vertex3 { pos: p0.to_array(), normal: n, color: gold_bright });
        m.vertices.push(Vertex3 { pos: p1.to_array(), normal: n, color: gold_bright });
        m.vertices.push(Vertex3 { pos: tip.to_array(), normal: n, color: gold_tip });
        m.indices.extend([sb, sb + 1, sb + 2, sb, sb + 2, sb + 1]);

        // Golden orb at tip of spike
        m.append(
            &box_mesh(Vec3::splat(0.16), gold_tip),
            Mat4::from_translation(tip),
        );
        // Jewel stud on circlet band below each spike
        let gem_col = if s % 2 == 0 { ruby } else { emerald };
        let gem_pos = Vec3::new(a_mid.cos() * (r_bot + 0.09), 0.21, a_mid.sin() * (r_bot + 0.09));
        m.append(
            &box_mesh(Vec3::new(0.15, 0.18, 0.15), gem_col),
            Mat4::from_translation(gem_pos) * Mat4::from_rotation_y(-a_mid),
        );
    }
    m
}
