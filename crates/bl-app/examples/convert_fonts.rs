//! One-off tool: turns v1's Atkinson Hyperlegible WOFF2 files (the `latin`
//! subset, which covers all of Spanish and English) into the TTFs the app bundles.
//!
//! `cargo run -p bl-app --example convert_fonts -- <v1 fonts dir>`

fn main() {
    let dir = std::env::args().nth(1).expect("v1 fonts directory");
    let out = concat!(env!("CARGO_MANIFEST_DIR"), "/assets/fonts");
    for face in ["400", "400i", "700", "700i"] {
        let src = format!("{dir}/atkinson-{face}-latin.woff2");
        let bytes = std::fs::read(&src).unwrap_or_else(|e| panic!("{src}: {e}"));
        let ttf = woff2_patched::convert_woff2_to_ttf(&mut bytes.as_slice())
            .unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let dst = format!("{out}/AtkinsonHyperlegible-{face}.ttf");
        std::fs::write(&dst, &ttf).unwrap();
        println!("{dst}: {} bytes", ttf.len());
    }
}
