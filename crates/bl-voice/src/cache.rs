//! The audio cache: `{key}.wav` files, key = `bl_core::speech::fish_cache_key`.
//! The app writes to its own folder; v1's folder (17 GB, 42,680 sentences) is read,
//! never written.

use std::path::{Path, PathBuf};

use crate::VoiceError;

#[derive(Debug, Clone)]
pub struct AudioCache {
    write_dir: PathBuf,
    read_dirs: Vec<PathBuf>,
}

impl AudioCache {
    /// `write_dir` is the app's own; `also_read` are older caches (v1's) checked
    /// after it.
    pub fn new(write_dir: PathBuf, also_read: Vec<PathBuf>) -> Self {
        AudioCache {
            write_dir,
            read_dirs: also_read,
        }
    }

    fn path_in(dir: &Path, key: &str) -> PathBuf {
        dir.join(format!("{key}.wav"))
    }

    /// The cached file for `key`, if any folder has a non-empty one. (v1 once
    /// cached empty WAVs when its voice server was half up: they are misses.)
    pub fn find(&self, key: &str) -> Option<PathBuf> {
        std::iter::once(&self.write_dir)
            .chain(&self.read_dirs)
            .map(|d| Self::path_in(d, key))
            .find(|p| std::fs::metadata(p).is_ok_and(|m| m.len() > 44))
    }

    pub fn contains(&self, key: &str) -> bool {
        self.find(key).is_some()
    }

    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        std::fs::read(self.find(key)?).ok()
    }

    /// Stores a WAV atomically (write, then rename), so a crash never leaves a
    /// half file that would later read as a hit.
    pub fn put(&self, key: &str, wav: &[u8]) -> Result<(), VoiceError> {
        let err = |e: std::io::Error| VoiceError::Cache(e.to_string());
        std::fs::create_dir_all(&self.write_dir).map_err(err)?;
        let tmp = self.write_dir.join(format!(".{key}.tmp"));
        std::fs::write(&tmp, wav).map_err(err)?;
        std::fs::rename(&tmp, Self::path_in(&self.write_dir, key)).map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("bl-voice-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn reads_own_then_older_and_writes_only_own() {
        let (own, old) = (temp("own"), temp("old"));
        let wav = crate::wav::from_pcm16(&[1, 0, 2, 0], 44_100);
        std::fs::write(old.join("k.wav"), &wav).unwrap();
        let c = AudioCache::new(own.clone(), vec![old.clone()]);
        assert_eq!(c.get("k").unwrap(), wav, "found in the older cache");
        c.put("n", &wav).unwrap();
        assert!(own.join("n.wav").exists());
        assert!(!old.join("n.wav").exists(), "the older cache is never written");
        let _ = (std::fs::remove_dir_all(own), std::fs::remove_dir_all(old));
    }

    #[test]
    fn an_empty_wav_is_a_miss() {
        let own = temp("empty");
        std::fs::write(own.join("e.wav"), crate::wav::from_pcm16(&[], 44_100)).unwrap();
        assert!(!AudioCache::new(own.clone(), vec![]).contains("e"));
        let _ = std::fs::remove_dir_all(own);
    }
}
