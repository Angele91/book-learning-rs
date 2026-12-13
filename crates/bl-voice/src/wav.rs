//! WAV in and out: what v1 cached (16-bit PCM in a RIFF header) and what the
//! player wants (f32 samples).

use crate::VoiceError;

/// Decoded audio.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    pub rate: u32,
    pub channels: u16,
    /// Interleaved samples in -1..1.
    pub samples: Vec<f32>,
}

impl Clip {
    pub fn duration_ms(&self) -> u64 {
        let frames = self.samples.len() as u64 / u64::from(self.channels.max(1));
        frames * 1000 / u64::from(self.rate.max(1))
    }
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// Parses a 16-bit PCM WAV (any rate, any channel count).
pub fn decode(bytes: &[u8]) -> Result<Clip, VoiceError> {
    let bad = |why: &str| VoiceError::Audio(format!("not a 16-bit PCM WAV: {why}"));
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(bad("no RIFF/WAVE header"));
    }
    let (mut rate, mut channels, mut bits) = (0, 0, 0);
    let mut i = 12;
    while i + 8 <= bytes.len() {
        let id = &bytes[i..i + 4];
        let size = u32_at(bytes, i + 4).ok_or_else(|| bad("chunk size"))? as usize;
        let body = i + 8;
        match id {
            b"fmt " => {
                let format = u16_at(bytes, body).ok_or_else(|| bad("fmt"))?;
                if format != 1 {
                    return Err(bad("compressed format"));
                }
                channels = u16_at(bytes, body + 2).ok_or_else(|| bad("channels"))?;
                rate = u32_at(bytes, body + 4).ok_or_else(|| bad("rate"))?;
                bits = u16_at(bytes, body + 14).ok_or_else(|| bad("bits"))?;
            }
            b"data" => {
                if bits != 16 || channels == 0 || rate == 0 {
                    return Err(bad("fmt missing or not 16-bit"));
                }
                let end = (body + size).min(bytes.len());
                let samples = bytes[body..end]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|s| f32::from(i16::from_le_bytes(*s)) / 32768.0)
                    .collect();
                return Ok(Clip {
                    rate,
                    channels,
                    samples,
                });
            }
            _ => {}
        }
        i = body + size + (size & 1);
    }
    Err(bad("no data chunk"))
}

/// Wraps raw 16-bit mono PCM in a WAV header (v1's `wavFromPcm16`).
pub fn from_pcm16(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(44 + pcm.len());
    let data_len = pcm.len() as u32;
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&rate.to_le_bytes());
    out.extend_from_slice(&(rate * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let pcm: Vec<u8> = [0i16, 16384, -16384, 32767]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let clip = decode(&from_pcm16(&pcm, 44_100)).unwrap();
        assert_eq!(clip.rate, 44_100);
        assert_eq!(clip.channels, 1);
        assert_eq!(clip.samples, vec![0.0, 0.5, -0.5, 32767.0 / 32768.0]);
    }

    #[test]
    fn rejects_what_is_not_pcm16() {
        assert!(decode(b"not audio").is_err());
    }
}
