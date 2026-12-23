//! Where the app keeps its data: `~/Library/Application Support/book-learning-rs`
//! on macOS, `$XDG_DATA_HOME/book-learning-rs` (default `~/.local/share`) on
//! Linux, `%APPDATA%\book-learning-rs` on Windows; or `BL_DATA_DIR` when set.
//!
//! Earlier builds used `book-learning-v2`. On the first start after the
//! rename, that folder is moved to the new name, and the book and cover paths
//! stored in `library.db` (absolute, under the old folder) are pointed at it.
//! (`book-learning` alone is the original Electron app's folder.)

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use bl_store::Store;

pub const NAME: &str = "book-learning-rs";
const OLD_NAME: &str = "book-learning-v2";

/// The data folder, moved from its old name first when needed.
pub fn resolve() -> PathBuf {
    resolve_for(std::env::consts::OS, |name| std::env::var_os(name))
}

/// `resolve` for `os` (`std::env::consts::OS`), reading variables from `env`.
fn resolve_for(os: &str, env: impl Fn(&str) -> Option<OsString>) -> PathBuf {
    let over = env("BL_DATA_DIR");
    let home = || PathBuf::from(env("HOME").expect("HOME"));
    match os {
        "macos" => resolve_from(over, &home()),
        _ if over.is_some() => over.unwrap_or_default().into(),
        "windows" => PathBuf::from(env("APPDATA").expect("APPDATA")).join(NAME),
        // The XDG spec: a relative or empty XDG_DATA_HOME is ignored.
        _ => env("XDG_DATA_HOME")
            .filter(|d| d.as_encoded_bytes().starts_with(b"/"))
            .map_or_else(|| home().join(".local/share"), PathBuf::from)
            .join(NAME),
    }
}

fn resolve_from(over: Option<OsString>, home: &Path) -> PathBuf {
    if let Some(dir) = over {
        return dir.into();
    }
    let support = home.join("Library/Application Support");
    let (old, new) = (support.join(OLD_NAME), support.join(NAME));
    match migrate(&old, &new) {
        Err(e) => {
            // Never strand the data: keep using the old folder.
            eprintln!("could not move {} to {}: {e}", old.display(), new.display());
            old
        }
        Ok(_) => new,
    }
}

/// Renames `old` to `new` when only `old` exists. True when it moved.
fn migrate(old: &Path, new: &Path) -> std::io::Result<bool> {
    if new.exists() || !old.is_dir() {
        return Ok(false);
    }
    std::fs::rename(old, new)?;
    eprintln!("moved the data folder to {}", new.display());
    Ok(true)
}

/// Points the stored book and cover paths that still sit under the old
/// folder (a sibling of `data` named `book-learning-v2`) at `data`.
/// Idempotent; returns how many books changed.
pub fn repoint_paths(store: &Store, data: &Path) -> rusqlite::Result<usize> {
    if data.file_name().is_none_or(|n| n != NAME) {
        return Ok(0);
    }
    let Some(parent) = data.parent() else {
        return Ok(0);
    };
    let old = parent.join(OLD_NAME).display().to_string();
    let new = data.display().to_string();
    let prefix = format!("{old}{}", std::path::MAIN_SEPARATOR);
    store.conn().execute(
        "UPDATE books SET
           file_path = CASE WHEN substr(file_path, 1, length(?1)) = ?1
                            THEN ?2 || substr(file_path, length(?3) + 1) ELSE file_path END,
           cover_path = CASE WHEN substr(cover_path, 1, length(?1)) = ?1
                             THEN ?2 || substr(cover_path, length(?3) + 1) ELSE cover_path END
         WHERE substr(file_path, 1, length(?1)) = ?1 OR substr(cover_path, 1, length(?1)) = ?1",
        rusqlite::params![prefix, new, old],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use bl_store::library::{self, Book};

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("bl-data-dir-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(p.join("Library/Application Support")).unwrap();
        p
    }

    #[test]
    fn the_override_wins_and_moves_nothing() {
        let home = temp("override");
        let old = home.join("Library/Application Support").join(OLD_NAME);
        std::fs::create_dir_all(&old).unwrap();
        let dir = resolve_from(Some("/tmp/elsewhere".into()), &home);
        assert_eq!(dir, PathBuf::from("/tmp/elsewhere"));
        assert!(old.is_dir(), "the old folder is left alone");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_old_folder_is_moved_once() {
        let home = temp("move");
        let support = home.join("Library/Application Support");
        std::fs::create_dir_all(support.join(OLD_NAME)).unwrap();
        std::fs::write(support.join(OLD_NAME).join("library.db"), b"db").unwrap();
        let dir = resolve_from(None, &home);
        assert_eq!(dir, support.join(NAME));
        assert_eq!(std::fs::read(dir.join("library.db")).unwrap(), b"db");
        assert!(!support.join(OLD_NAME).exists());
        // Again: nothing to move, same folder.
        assert_eq!(resolve_from(None, &home), support.join(NAME));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_existing_new_folder_is_never_overwritten() {
        let home = temp("both");
        let support = home.join("Library/Application Support");
        std::fs::create_dir_all(support.join(OLD_NAME)).unwrap();
        std::fs::create_dir_all(support.join(NAME)).unwrap();
        std::fs::write(support.join(NAME).join("library.db"), b"new").unwrap();
        assert_eq!(resolve_from(None, &home), support.join(NAME));
        assert_eq!(
            std::fs::read(support.join(NAME).join("library.db")).unwrap(),
            b"new"
        );
        assert!(
            support.join(OLD_NAME).is_dir(),
            "the old folder stays for the owner to check"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_fresh_install_gets_the_new_name() {
        let home = temp("fresh");
        let dir = resolve_from(None, &home);
        assert_eq!(dir, home.join("Library/Application Support").join(NAME));
        let _ = std::fs::remove_dir_all(&home);
    }

    fn resolved(os: &str, vars: &[(&str, &str)]) -> PathBuf {
        resolve_for(os, |name| {
            vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into())
        })
    }

    #[test]
    fn linux_follows_xdg() {
        let home = ("HOME", "/home/reader");
        let default = PathBuf::from("/home/reader").join(".local/share").join(NAME);
        assert_eq!(resolved("linux", &[home]), default);
        assert_eq!(resolved("linux", &[home, ("XDG_DATA_HOME", "")]), default);
        assert_eq!(resolved("linux", &[home, ("XDG_DATA_HOME", "rel")]), default);
        assert_eq!(
            resolved("linux", &[home, ("XDG_DATA_HOME", "/data")]),
            PathBuf::from("/data").join(NAME)
        );
    }

    #[test]
    fn windows_uses_appdata() {
        assert_eq!(
            resolved("windows", &[("APPDATA", "roaming")]),
            PathBuf::from("roaming").join(NAME)
        );
    }

    #[test]
    fn macos_keeps_application_support() {
        let home = temp("macos");
        let dir = resolved("macos", &[("HOME", home.to_str().unwrap())]);
        assert_eq!(dir, home.join("Library/Application Support").join(NAME));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_override_wins_on_every_system() {
        for os in ["macos", "linux", "windows"] {
            let vars = [("HOME", "/home/reader"), ("BL_DATA_DIR", "elsewhere")];
            assert_eq!(resolved(os, &vars), PathBuf::from("elsewhere"), "{os}");
        }
    }

    #[test]
    fn stored_paths_follow_the_folder() {
        let store = Store::open_in_memory().unwrap();
        let book = |id: &str, file: &str, cover: Option<&str>| Book {
            id: id.into(),
            title: id.into(),
            author: None,
            language: None,
            file_path: file.into(),
            cover_path: cover.map(Into::into),
            added_at: 1,
            last_opened_at: None,
            spine_count: 1,
        };
        // Written with `/`, stored with this system's separator.
        let native = |p: String| p.replace('/', std::path::MAIN_SEPARATOR_STR);
        let s = "/home/reader/Library/Application Support";
        library::upsert_book(
            store.conn(),
            &book(
                "a",
                &native(format!("{s}/{OLD_NAME}/books/a.epub")),
                Some(&native(format!("{s}/{OLD_NAME}/covers/a.jpg"))),
            ),
        )
        .unwrap();
        library::upsert_book(store.conn(), &book("b", "/elsewhere/b.epub", None)).unwrap();
        // A sibling whose name only starts like the old one is not touched.
        library::upsert_book(
            store.conn(),
            &book("c", &native(format!("{s}/{OLD_NAME}-other/c.epub")), None),
        )
        .unwrap();

        let data = PathBuf::from(native(format!("{s}/{NAME}")));
        assert_eq!(repoint_paths(&store, &data).unwrap(), 1);
        assert_eq!(repoint_paths(&store, &data).unwrap(), 0, "idempotent");
        let a = store.book("a").unwrap().unwrap();
        assert_eq!(a.file_path, native(format!("{s}/{NAME}/books/a.epub")));
        assert_eq!(a.cover_path.unwrap(), native(format!("{s}/{NAME}/covers/a.jpg")));
        assert_eq!(
            store.book("b").unwrap().unwrap().file_path,
            "/elsewhere/b.epub"
        );
        assert_eq!(
            store.book("c").unwrap().unwrap().file_path,
            native(format!("{s}/{OLD_NAME}-other/c.epub"))
        );
        // A data folder with another name (an override) changes nothing.
        assert_eq!(repoint_paths(&store, Path::new("/tmp/other")).unwrap(), 0);
    }
}
