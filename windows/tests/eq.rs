//! `../../EqAnalyserCheck.swift`'s assertions on this copy of the analyser: the things a port gets
//! wrong without crashing.

use std::f32::consts::PI;
use std::time::Instant;

use noir_receiver::eq::*;

const RATE: f32 = 48_000.0;

fn feed(a: &Analyser, seconds: f32, sample: impl Fn(usize) -> f32) {
    let start = Instant::now();
    let all: Vec<f32> = (0..(RATE * seconds) as usize).map(sample).collect();
    // In chunks that do not divide into blocks, as the device asks for them.
    for (i, chunk) in all.chunks(2048).enumerate() {
        let at = std::time::Duration::from_secs_f32((i * 2048) as f32 / RATE);
        a.on_audio(chunk, 1, RATE, start + at);
    }
}

fn sine(hz: f32, i: usize) -> f32 {
    // In double: seconds of a high tone lose their phase in f32.
    (2.0 * std::f64::consts::PI * hz as f64 * i as f64 / RATE as f64).sin() as f32
}

fn amp(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

fn peak(levels: Levels) -> (usize, f32) {
    let mut best = 0;
    for i in 0..levels.len() {
        if levels[i] > levels[best] {
            best = i;
        }
    }
    (best, levels[best])
}

/// A tone arriving for 200 ms over 3 s of a quiet bed: the mapping is relative, so a steady tone
/// would settle at mid-travel.
fn onset(hz: f32) -> (usize, f32) {
    let a = Analyser::new();
    feed(&a, 3.2, |i| {
        let bed: f32 =
            [60.0, 226.0, 849.0, 3191.0, 12_000.0].iter().map(|&c| amp(-45.0) * sine(c, i)).sum();
        let tone = if i >= (RATE * 3.0) as usize { amp(-39.0) * sine(hz, i) } else { 0.0 };
        bed + tone
    });
    peak(a.newest_levels().unwrap())
}

#[test]
fn the_bands_tile_the_spectrum() {
    let u = (2f32.sqrt() - 1.0).sqrt() / band_q();
    let width = 2.0 * ((u + (u * u + 4.0).sqrt()) / 2.0).log2();
    assert!((width - spacing_octaves()).abs() < 0.01, "{width} against {}", spacing_octaves());
}

#[test]
fn no_audio_is_none_and_silence_is_rest() {
    let a = Analyser::new();
    assert_eq!(a.levels(), None);
    feed(&a, 2.0, |_| 0.0);
    assert!(peak(a.newest_levels().unwrap()).1 <= RESTING_LEVEL + 0.001);
    a.stand_down();
    assert_eq!(a.levels(), None);
}

#[test]
fn bass_is_the_bottom_slat_and_treble_the_top() {
    let (slat, level) = onset(60.0);
    assert_eq!(slat, BANDS - 1);
    assert!(level > 0.5, "{level}");
    assert_eq!(onset(12_000.0).0, 0);
}

#[test]
fn hiss_stays_near_rest() {
    let a = Analyser::new();
    feed(&a, 3.0, |i| amp(-58.0) * sine(800.0, i));
    let (_, level) = peak(a.newest_levels().unwrap());
    assert!(level < 0.35, "{level}");
}

#[test]
fn a_burst_is_paced() {
    let a = Analyser::new();
    feed(&a, 1.0, |i| 0.4 * sine(220.0, i));
    assert_ne!(a.levels().unwrap(), a.newest_levels().unwrap());
}

#[test]
fn loudness_is_k_weighted() {
    for (hz, want) in [(997.0, 0.0), (60.0, -3.59), (10_000.0, 3.35)] {
        let a = Analyser::new();
        feed(&a, 1.0, |i| 0.4 * sine(hz, i));
        let got = a.loudness_db() - 20.0 * (0.4 / 2f32.sqrt()).log10();
        assert!((got - want).abs() < 0.15, "{hz} Hz reads {got}, want {want}");
    }
}

#[test]
fn a_loud_start_settles() {
    let a = Analyser::new();
    let quiet = amp(-29.0) * 2f32.sqrt();
    feed(&a, 1.0, |i| {
        let loud = if i < (RATE / 60.0) as usize { quiet } else { 0.4 };
        loud * (2.0 * PI * 440.0 * i as f32 / RATE).sin()
    });
    let (_, level) = peak(a.newest_levels().unwrap());
    assert!(level < 0.8, "{level}");
}
