//! Dumps every shader of shaders.xmat with its index, scene mask and source to <out_dir>/NNNN_<vs|fs>.glsl and prints an
//! index (scene names used, attributes / samplers / uniforms). Usage: --example xmat_shaders -- <shaders.xmat> <out_dir>
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let x = abgtool::xmat::parse(&std::fs::read(&a[1]).unwrap()).unwrap();
    std::fs::create_dir_all(&a[2]).unwrap();
    let names: Vec<&str> = x.scenes.iter().map(|s| s.name.as_str()).collect();
    println!("scenes: {names:?}");
    for (i, s) in x.shaders.iter().enumerate() {
        let kind = if s.is_vertex() { "vs" } else { "fs" };
        std::fs::write(format!("{}/{i:04}_{kind}.glsl", a[2]), &s.source).unwrap();
        let scenes: Vec<&str> = (0..names.len())
            .filter(|b| s.scene_mask & (1 << b) != 0)
            .map(|b| names[b])
            .collect();
        let decl: Vec<&str> = s
            .source
            .lines()
            .filter(|l| l.starts_with("attribute") || l.starts_with("uniform"))
            .map(|l| {
                l.split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim_end_matches(';')
            })
            .collect();
        println!(
            "{i:04} {kind} mask {:08x} scenes {} | {}",
            s.scene_mask,
            scenes.len(),
            decl.join(" ")
        );
    }
    for m in &x.materials {
        println!(
            "MAT {} passes {:?}",
            m.name,
            m.passes.iter().map(|p| p.name.clone()).collect::<Vec<_>>()
        );
    }
}
