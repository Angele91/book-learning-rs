//! Playback: clips appended to one output stream, back to back.
//!
//! The position is per clip (rodio's `get_pos` restarts at each), and the
//! number of clips still queued says which one is playing; together they say
//! which sentence the reader is hearing. Measured in M0: < 55 ms to first
//! sound, ≤ 40 ms drift, 5 ms of movement while paused.

use std::sync::Arc;
use std::time::Duration;

use rodio::{DeviceSinkBuilder, Player as RodioPlayer, buffer::SamplesBuffer};

use crate::{Clip, VoiceError};

pub struct Player {
    // Kept alive for as long as the player plays.
    _sink: rodio::MixerDeviceSink,
    player: RodioPlayer,
}

impl Player {
    pub fn new() -> Result<Self, VoiceError> {
        let mut sink = DeviceSinkBuilder::open_default_sink().map_err(|e| VoiceError::Audio(e.to_string()))?;
        sink.log_on_drop(false);
        let player = RodioPlayer::connect_new(sink.mixer());
        Ok(Player { _sink: sink, player })
    }

    /// Queues a clip after whatever is playing.
    pub fn append(&self, clip: &Arc<Clip>) -> Result<(), VoiceError> {
        let channels = clip.channels.try_into().map_err(|_| VoiceError::Audio("0 channels".into()))?;
        let rate = clip.rate.try_into().map_err(|_| VoiceError::Audio("rate 0".into()))?;
        self.player.append(SamplesBuffer::new(channels, rate, clip.samples.clone()));
        Ok(())
    }

    /// Clips not yet finished (the one playing included).
    pub fn queued(&self) -> usize {
        self.player.len()
    }

    /// Position inside the clip that is playing.
    pub fn position(&self) -> Duration {
        self.player.get_pos()
    }

    pub fn pause(&self) {
        self.player.pause();
    }

    pub fn resume(&self) {
        self.player.play();
    }

    /// 0 (silent) to 1.
    pub fn set_volume(&self, v: f32) {
        self.player.set_volume(v);
    }

    pub fn is_paused(&self) -> bool {
        self.player.is_paused()
    }

    /// Drops everything queued and stops.
    pub fn stop(&self) {
        self.player.clear();
    }
}
