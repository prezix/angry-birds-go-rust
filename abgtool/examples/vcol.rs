//! Average vertex colour (raw bytes in file order) per track material, to settle the colour channel order.
//! Usage: cargo run --release --example vcol -- <track.stm> [filter]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&args[1]).expect("read stm");
    let stm = abgtool::stm::parse(&data).expect("parse stm");
    let filter = args
        .get(2)
        .cloned()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut acc: std::collections::BTreeMap<String, ([f64; 4], usize)> = Default::default();
    for m in stm.meshes_for_quality(2) {
        let name = stm.materials[m.material].name.clone();
        if !name.to_ascii_lowercase().contains(&filter) {
            continue;
        }
        let e = acc.entry(name).or_insert(([0.0; 4], 0));
        for v in &m.vertices {
            for k in 0..4 {
                e.0[k] += v.color[k] as f64;
            }
            e.1 += 1;
        }
    }
    // percentiles of each byte for the first matching material
    if let Some(m) = stm.meshes_for_quality(2).into_iter().find(|m| {
        stm.materials[m.material]
            .name
            .to_ascii_lowercase()
            .contains(&filter)
    }) {
        for k in 0..4 {
            let mut v: Vec<u8> = m.vertices.iter().map(|x| x.color[k]).collect();
            v.sort();
            let p = |q: f32| v[((v.len() - 1) as f32 * q) as usize];
            println!(
                "byte {k}: p5 {} p25 {} p50 {} p75 {} p95 {}",
                p(0.05),
                p(0.25),
                p(0.5),
                p(0.75),
                p(0.95)
            );
        }
        for x in m.vertices.iter().take(6) {
            println!("  vertex color {:?} uv_raw {:?}", x.color, x.uv);
        }
    }
    for (name, (sum, n)) in acc {
        let a: Vec<String> = sum
            .iter()
            .map(|s| format!("{:>3.0}", s / n.max(1) as f64))
            .collect();
        println!("{name:<48} n={n:<6} bytes[0..4] avg = {}", a.join(" "));
    }
}
