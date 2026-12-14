//! Prints the scene records of shaders.xmat as f32 / u32 words. Usage: --example xmat_scene -- <shaders.xmat> [scene]
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let x = abgtool::xmat::parse(&std::fs::read(&a[1]).unwrap()).unwrap();
    for s in &x.scenes {
        if let Some(f) = a.get(2) {
            if &s.name != f {
                continue;
            }
        }
        println!(
            "== {} data {} bytes, extra {} bytes",
            s.name,
            s.data.len(),
            s.extra.len()
        );
        for (label, bytes) in [("data", &s.data), ("extra", &s.extra)] {
            for (i, c) in bytes.chunks(4).enumerate() {
                if c.len() < 4 {
                    break;
                }
                let w = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
                let f = f32::from_bits(w);
                let txt: String = c
                    .iter()
                    .map(|&b| {
                        if (32..127).contains(&b) {
                            b as char
                        } else {
                            '.'
                        }
                    })
                    .collect();
                println!("{label} +{:#05x}: {w:08x}  {f:>12.5}  {txt}", i * 4);
            }
        }
    }
}
