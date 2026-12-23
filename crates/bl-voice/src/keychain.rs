//! The Fish Audio key, kept in the macOS Keychain.
//!
//! Setting it runs `security` attached to the terminal, so the key is typed
//! into the system's own prompt and never passes through this program.
//! On Windows and Linux it is kept in the system's secret store and read from
//! the terminal without echo.

#[cfg(target_os = "macos")]
use std::process::{Command, Stdio};

const SERVICE: &str = "book-learning-rs";
/// The service name of earlier builds: read when the new one has no key;
/// `migrate_key` copies it to the new name.
const OLD_SERVICE: &str = "book-learning-v2";
const ACCOUNT: &str = "fish-audio";

/// The stored key, if there is one.
pub fn fish_key() -> Option<String> {
    find(SERVICE).or_else(|| find(OLD_SERVICE))
}

/// Copies the key from `OLD_SERVICE` to `SERVICE` when only the old name has
/// one. Called once at start (never from tests, so they leave the Keychain
/// alone). True when it copied.
pub fn migrate_key() -> bool {
    copy_if_only_old(find, store)
}

fn copy_if_only_old(
    find: impl Fn(&str) -> Option<String>,
    store: impl Fn(&str, &str) -> bool,
) -> bool {
    if find(SERVICE).is_some() {
        return false;
    }
    find(OLD_SERVICE).is_some_and(|key| store(SERVICE, &key))
}

#[cfg(target_os = "macos")]
fn find(service: &str) -> Option<String> {
    let out = Command::new("security")
        .args(["find-generic-password", "-s", service, "-a", ACCOUNT, "-w"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let key = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (!key.is_empty()).then_some(key)
}

/// Stores `key` under `service`, silently (nothing is printed).
#[cfg(target_os = "macos")]
fn store(service: &str, key: &str) -> bool {
    Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            service,
            "-a",
            ACCOUNT,
            "-w",
            key,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Stores the key pasted in Settings; true when the Keychain took it.
pub fn set_fish_key(key: &str) -> bool {
    let key = key.trim();
    !key.is_empty() && store(SERVICE, key)
}

/// Takes the key out of the Keychain, under both names.
#[cfg(target_os = "macos")]
pub fn delete_fish_key() {
    for service in [SERVICE, OLD_SERVICE] {
        let _ = Command::new("security")
            .args(["delete-generic-password", "-s", service, "-a", ACCOUNT])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Prompts for the key in the terminal (via `security`) and stores it.
#[cfg(target_os = "macos")]
pub fn set_fish_key_interactively() -> std::io::Result<bool> {
    let status = Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            SERVICE,
            "-a",
            ACCOUNT,
            "-w",
        ])
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()?;
    Ok(status.success())
}

/// Windows Credential Manager, or the Linux Secret Service.
#[cfg(not(target_os = "macos"))]
fn find(service: &str) -> Option<String> {
    let key = keyring::v1::Entry::new(service, ACCOUNT).ok()?.get_password().ok()?;
    let key = key.trim().to_string();
    (!key.is_empty()).then_some(key)
}

#[cfg(not(target_os = "macos"))]
fn store(service: &str, key: &str) -> bool {
    keyring::v1::Entry::new(service, ACCOUNT).is_ok_and(|e| e.set_password(key).is_ok())
}

/// Takes the key out of the system's secret store, under both names.
#[cfg(not(target_os = "macos"))]
pub fn delete_fish_key() {
    for service in [SERVICE, OLD_SERVICE] {
        if let Ok(e) = keyring::v1::Entry::new(service, ACCOUNT) {
            let _ = e.delete_credential();
        }
    }
}

/// Prompts for the key in the terminal, without echo, and stores it.
#[cfg(not(target_os = "macos"))]
pub fn set_fish_key_interactively() -> std::io::Result<bool> {
    Ok(set_fish_key(&rpassword::prompt_password("Fish Audio key: ")?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    /// A fake Keychain: the real one is never touched.
    fn migrate(start: &[(&str, &str)]) -> (bool, HashMap<String, String>) {
        let items = RefCell::new(
            start
                .iter()
                .map(|(s, k)| (s.to_string(), k.to_string()))
                .collect::<HashMap<_, _>>(),
        );
        let copied = copy_if_only_old(
            |s| items.borrow().get(s).cloned(),
            |s, k| {
                items.borrow_mut().insert(s.into(), k.into());
                true
            },
        );
        (copied, items.into_inner())
    }

    #[test]
    fn a_key_under_the_new_name_is_kept() {
        let (copied, items) = migrate(&[(SERVICE, "new"), (OLD_SERVICE, "old")]);
        assert!(!copied);
        assert_eq!(
            (items[SERVICE].as_str(), items[OLD_SERVICE].as_str()),
            ("new", "old")
        );
    }

    #[test]
    fn a_key_only_under_the_old_name_is_copied_over() {
        let (copied, items) = migrate(&[(OLD_SERVICE, "old")]);
        assert!(copied);
        assert_eq!(items[SERVICE], "old");
        assert_eq!(items[OLD_SERVICE], "old", "the old item is left in place");
    }

    #[test]
    fn no_key_anywhere_stores_nothing() {
        let (copied, items) = migrate(&[]);
        assert!(!copied);
        assert!(items.is_empty());
    }
}
