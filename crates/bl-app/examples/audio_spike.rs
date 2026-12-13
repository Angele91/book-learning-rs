//! M0 spike 3: play sentences from v1's read-aloud cache, at the reader's 1.5×,
//! pause and resume, and know the position to the millisecond.
//!
//! v1 caches every sentence once, at speed 1, and lets the audio element
//! stretch it to the reading rate with the pitch kept. The app has to do the same:
//! `wsola` stretches (the same family of algorithm browsers use for
//! `playbackRate` with `preservesPitch`), rodio plays.
//!
//! It plays two cached sentences back to back at a low volume, pauses for one
//! second in the middle, and prints the reported position against the wall
//! clock. The numbers it prints are the result.
//!
//! Run: `cargo run -p bl-app --example audio_spike --release`

use std::{
    error::Error,
    fs::File,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

use rodio::{Decoder, DeviceSinkBuilder, Player, Source, buffer::SamplesBuffer};

const RATE: f32 = 1.5;
const VOLUME: f32 = 0.25;
const PAUSE_AT: Duration = Duration::from_millis(2000);
const PAUSE_FOR: Duration = Duration::from_millis(1000);
const TICK: Duration = Duration::from_millis(50);

struct Sentence {
    name: String,
    channels: u16,
    rate: u32,
    original: Duration,
    stretched: Vec<f32>,
    stretch_ms: f64,
}

fn cache_dir() -> PathBuf {
    let home = std::env::var("HOME").expect("HOME");
    PathBuf::from(home).join("Library/Application Support/book-learning/tts")
}

/// Two cached sentences of a few seconds each, picked by name so a rerun hears
/// the same ones.
fn pick() -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut names: Vec<_> = std::fs::read_dir(cache_dir())?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "wav"))
        .collect();
    names.sort();
    let wanted = names
        .into_iter()
        .filter(|p| std::fs::metadata(p).is_ok_and(|m| (200_000..600_000).contains(&m.len())))
        .take(2)
        .collect();
    Ok(wanted)
}

fn decoder_rate(rate: u32) -> Result<std::num::NonZeroU32, Box<dyn Error>> {
    std::num::NonZeroU32::new(rate).ok_or_else(|| "sample rate 0".into())
}

fn decoder_channels(channels: u16) -> Result<std::num::NonZeroU16, Box<dyn Error>> {
    std::num::NonZeroU16::new(channels).ok_or_else(|| "0 channels".into())
}

fn load(path: &PathBuf) -> Result<Sentence, Box<dyn Error>> {
    let decoder = Decoder::try_from(File::open(path)?)?;
    let channels = decoder.channels().get();
    let rate = decoder.sample_rate().get();
    let samples: Vec<f32> = decoder.collect();
    let original = Duration::from_secs_f64(samples.len() as f64 / channels as f64 / rate as f64);
    let started = Instant::now();
    let stretched = wsola::stretch(&samples, decoder_rate(rate)?, decoder_channels(channels)?, RATE)?;
    let stretch_ms = started.elapsed().as_secs_f64() * 1000.0;
    Ok(Sentence {
        name: path.file_name().unwrap().to_string_lossy()[..12].to_string(),
        channels,
        rate,
        original,
        stretched,
        stretch_ms,
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let paths = pick()?;
    assert_eq!(paths.len(), 2, "need two cached sentences");
    let sentences: Vec<_> = paths.iter().map(load).collect::<Result<_, _>>()?;

    for s in &sentences {
        let stretched =
            Duration::from_secs_f64(s.stretched.len() as f64 / s.channels as f64 / s.rate as f64);
        println!(
            "{}… {} ch {} Hz · original {:.3} s → at {RATE}× {:.3} s (expected {:.3}) · stretch {:.1} ms",
            s.name,
            s.channels,
            s.rate,
            s.original.as_secs_f64(),
            stretched.as_secs_f64(),
            s.original.as_secs_f64() / RATE as f64,
            s.stretch_ms
        );
    }

    let sink = DeviceSinkBuilder::open_default_sink()?;
    let player = Player::connect_new(sink.mixer());
    player.set_volume(VOLUME);
    player.pause();
    for s in &sentences {
        player.append(SamplesBuffer::new(
            s.channels.try_into()?,
            s.rate.try_into()?,
            s.stretched.clone(),
        ));
    }

    let started = Instant::now();
    player.play();
    let mut first_sound: Option<Duration> = None;
    let mut paused_at: Option<(Instant, Duration)> = None;
    let mut resumed = false;
    let mut playing_wall = Duration::ZERO;
    let mut last_tick = Instant::now();
    let mut worst_drift_ms: f64 = 0.0;
    let mut last_queue = player.len();
    println!("\n wall ms | pos ms | book ms | queue | note");

    while !player.empty() {
        thread::sleep(TICK);
        let now = Instant::now();
        let pos = player.get_pos();
        if first_sound.is_none() && pos > Duration::ZERO {
            first_sound = Some(now - started);
        }
        if paused_at.is_none() || resumed {
            playing_wall += now - last_tick;
        }
        last_tick = now;

        let mut note = String::new();
        if player.len() != last_queue {
            note = format!("next sentence (queue {} → {})", last_queue, player.len());
            last_queue = player.len();
        }
        match paused_at {
            None if !resumed && playing_wall >= PAUSE_AT && player.len() == 2 => {
                player.pause();
                paused_at = Some((now, pos));
                note = "pause".into();
            }
            Some((when, frozen)) if !resumed && now - when >= PAUSE_FOR => {
                note = format!(
                    "resume · moved while paused: {} ms",
                    pos.as_millis() as i128 - frozen.as_millis() as i128
                );
                player.play();
                resumed = true;
            }
            _ => {}
        }
        // Within the first sentence, the position must follow the wall clock
        // minus the pause.
        if player.len() == 2 && (paused_at.is_none() || resumed) && first_sound.is_some() {
            let drift = (pos.as_secs_f64() - playing_wall.as_secs_f64()) * 1000.0;
            worst_drift_ms = worst_drift_ms.max(drift.abs());
        }
        println!(
            "{:>8} | {:>6} | {:>7} | {:>5} | {note}",
            (now - started).as_millis(),
            pos.as_millis(),
            (pos.as_secs_f64() * RATE as f64 * 1000.0) as u64,
            player.len()
        );
    }

    println!(
        "\nfirst sound after {} ms · worst drift pos vs clock (first sentence): {:.0} ms",
        first_sound.unwrap_or_default().as_millis(),
        worst_drift_ms
    );
    Ok(())
}
