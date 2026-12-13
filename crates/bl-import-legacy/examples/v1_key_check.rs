//! Whether v1's keys can be read here; prints lengths only, never a key.
fn main() {
    let dir = bl_import_legacy::default_v1_dir().expect("no v1 library");
    for name in ["fish_api_key", "anthropic_api_key"] {
        match bl_import_legacy::secrets::v1_secret(&dir, name) {
            Some(k) => println!("{name}: found, {} characters", k.len()),
            None => println!("{name}: not readable"),
        }
    }
}
