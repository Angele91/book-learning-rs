//! The study sounds: v1's seven cues, at v1's gains (`useStudySounds.ts`).

use std::io::Cursor;

use rodio::{Decoder, DeviceSinkBuilder, MixerDeviceSink, Source};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cue {
    Pick,
    Reveal,
    Right,
    Wrong,
    Reward,
    Evolve,
    Chest,
    /// A sentence highlighted while listening: quiet, under the voice.
    Catch,
    /// A highlight taken back.
    Release,
}

impl Cue {
    fn file(self) -> &'static [u8] {
        match self {
            Cue::Pick => include_bytes!("../../../assets/sounds/hover-tick.wav"),
            Cue::Reveal => include_bytes!("../../../assets/sounds/switch-on.wav"),
            Cue::Right => include_bytes!("../../../assets/sounds/success-chime.wav"),
            Cue::Wrong => include_bytes!("../../../assets/sounds/error-buzz.wav"),
            Cue::Reward => include_bytes!("../../../assets/sounds/coin-collect.wav"),
            Cue::Evolve => include_bytes!("../../../assets/sounds/power-up-7.wav"),
            Cue::Chest => include_bytes!("../../../assets/sounds/cards-pack-open-1.wav"),
            Cue::Catch => include_bytes!("../../../assets/sounds/coin-collect.wav"),
            Cue::Release => include_bytes!("../../../assets/sounds/hover-tick.wav"),
        }
    }

    fn gain(self) -> f32 {
        match self {
            Cue::Pick => 0.3,
            Cue::Reveal => 0.35,
            Cue::Right => 0.7,
            Cue::Wrong => 0.45,
            Cue::Reward => 0.55,
            Cue::Evolve => 0.8,
            Cue::Chest => 0.9,
            Cue::Catch => 0.25,
            Cue::Release => 0.2,
        }
    }
}

pub struct Sounds {
    sink: Option<MixerDeviceSink>,
    volume: f32,
}

impl Sounds {
    /// Silent when there is no audio device, or when `volume` is 0.
    pub fn new(volume: f32) -> Self {
        let sink = DeviceSinkBuilder::open_default_sink().ok().map(|mut s| {
            s.log_on_drop(false);
            s
        });
        Sounds { sink, volume }
    }

    pub fn play(&self, cue: Cue) {
        self.play_at(cue, 1.0);
    }

    /// `cue` played faster (and so higher) by `speed`.
    pub fn play_at(&self, cue: Cue, speed: f32) {
        let Some(sink) = &self.sink else { return };
        if self.volume <= 0.0 {
            return;
        }
        if let Ok(source) = Decoder::new(Cursor::new(cue.file())) {
            sink.mixer().add(source.speed(speed).amplify(cue.gain() * self.volume));
        }
    }
}
