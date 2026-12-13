//! Everything that reads the original Electron app ("v1"): its library, its
//! audio cache and its Fish key. Only built with the `legacy-import` feature;
//! without it each function finds nothing, so the rest of the app needs no
//! `cfg` of its own.

use std::path::{Path, PathBuf};

use bl_store::Store;

/// The original app's data folder, when it is installed.
#[cfg(feature = "legacy-import")]
pub fn v1_dir() -> Option<PathBuf> {
    bl_import_legacy::default_v1_dir()
}

#[cfg(not(feature = "legacy-import"))]
pub fn v1_dir() -> Option<PathBuf> {
    None
}

/// The Fish key the original app keeps in its own library.
#[cfg(feature = "legacy-import")]
pub fn v1_fish_key() -> Option<String> {
    v1_dir().and_then(|d| bl_import_legacy::secrets::v1_secret(&d, "fish_api_key"))
}

#[cfg(not(feature = "legacy-import"))]
pub fn v1_fish_key() -> Option<String> {
    None
}

/// The first run, with an empty library: imports the original app's library
/// when it is there. Does nothing without the feature.
pub fn first_run_import(store: &mut Store, data: &Path) {
    if cfg!(feature = "legacy-import") {
        run_import(store, data);
    }
}

/// `bl-app import-v1`: imports (again) and prints what it did.
#[cfg(feature = "legacy-import")]
pub fn run_import(store: &mut Store, data: &Path) -> bool {
    let Some(v1) = v1_dir() else {
        eprintln!("the original app's library was not found; nothing to import");
        return false;
    };
    match bl_import_legacy::import_v1(&v1, store, data) {
        Ok(r) => {
            eprintln!(
                "imported: {} books ({} files copied), {} progress updated, {} finished, {} settings",
                r.books, r.files_copied, r.progress_updated, r.finished, r.settings
            );
            for (table, n) in &r.reading {
                eprintln!("  {table}: {n}");
            }
            eprintln!(
                "  concepts: {} ({} with a usable example), answers: {}, rewards: {}, rules: {}",
                r.concepts, r.contexts_kept, r.attempts, r.xp, r.rules
            );
            eprintln!(
                "  highlights: {} placed, {} whose words were not found in this app's text",
                r.highlights, r.highlights_unplaced
            );
            for title in r.missing_files {
                eprintln!("  file missing in the original app, imported without it: {title}");
            }
            true
        }
        Err(e) => {
            eprintln!("import failed: {e}");
            false
        }
    }
}

#[cfg(not(feature = "legacy-import"))]
pub fn run_import(_store: &mut Store, _data: &Path) -> bool {
    eprintln!(
        "this build has no import from the original app (build with `--features legacy-import`); \
         add books with `bl-app add <file.epub>`"
    );
    false
}
