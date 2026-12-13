//! v1's provider keys, read where v1 keeps them: the `secrets` table of its
//! library, encrypted by Electron's `safeStorage`.
//!
//! On macOS that is AES-128-CBC, key = PBKDF2-HMAC-SHA1(password, "saltysalt",
//! 1003 rounds, 16 bytes), IV = 16 spaces, ciphertext prefixed with `v10`.
//! The password is the Keychain item "book-learning Safe Storage" (macOS may
//! ask once whether this program may read it). The key is never printed.

use std::path::Path;
use std::process::{Command, Stdio};

use aes::cipher::{BlockDecryptMut, KeyIvInit, block_padding::Pkcs7};

const SAFE_STORAGE: &str = "book-learning Safe Storage";

/// v1's key `name` (e.g. `fish_api_key`), if v1 has one this Mac can open.
pub fn v1_secret(v1_dir: &Path, name: &str) -> Option<String> {
    let db = rusqlite::Connection::open_with_flags(
        v1_dir.join("library.db"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .ok()?;
    let blob: Vec<u8> = db
        .query_row("SELECT value FROM secrets WHERE key = ?1", [name], |r| r.get(0))
        .ok()?;
    let out = Command::new("security")
        .args(["find-generic-password", "-s", SAFE_STORAGE, "-w"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let password = String::from_utf8(out.stdout).ok()?;
    decrypt(password.trim_end_matches('\n').as_bytes(), &blob)
}

type Decryptor = cbc::Decryptor<aes::Aes128>;

/// `safeStorage.decryptString` on macOS.
fn decrypt(password: &[u8], blob: &[u8]) -> Option<String> {
    let body = blob.strip_prefix(b"v10")?;
    let mut key = [0u8; 16];
    pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", 1003, &mut key);
    let plain = Decryptor::new(&key.into(), &[b' '; 16].into())
        .decrypt_padded_vec_mut::<Pkcs7>(body)
        .ok()?;
    let text = String::from_utf8(plain).ok()?.trim().to_string();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::BlockEncryptMut;

    fn encrypt(password: &[u8], text: &str) -> Vec<u8> {
        let mut key = [0u8; 16];
        pbkdf2::pbkdf2_hmac::<sha1::Sha1>(password, b"saltysalt", 1003, &mut key);
        let body = cbc::Encryptor::<aes::Aes128>::new(&key.into(), &[b' '; 16].into())
            .encrypt_padded_vec_mut::<Pkcs7>(text.as_bytes());
        [b"v10".as_slice(), &body].concat()
    }

    #[test]
    fn reads_what_safe_storage_wrote() {
        let blob = encrypt(b"pw", "sk-test-123");
        assert_eq!(decrypt(b"pw", &blob).as_deref(), Some("sk-test-123"));
        assert_eq!(decrypt(b"other", &blob), None, "a wrong password reads nothing");
        assert_eq!(decrypt(b"pw", &blob[3..]), None, "only v10 blobs");
    }
}
