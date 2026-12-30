//! The mark: the Blinds playing equalizer, as the phone and the Mac's menu bar draw it. Geometry,
//! tempo and the play/pause "fuse" are `../../BlindsEqMark.swift`'s; change them together.
//!
//! Drawn here in software to a small bitmap, because a tray icon is one.

use std::time::Instant;

use crate::eq::{Levels, RESTING_LEVEL};

pub const SLATS: usize = CENTRES.len();
/// Slat centres and heights in the mark's 0...100 space, y down.
const CENTRES: [f32; 5] = [16.0, 33.0, 50.0, 67.0, 84.0];
const HEIGHTS: [f32; SLATS] = [5.5, 5.5, 12.0, 12.0, 12.0];
const TEMPO: f32 = 0.6;
const FUSE_SEC: f32 = 0.45;

/// The triangle's right edge at height `y`, never left of the slats' own left edge.
fn hypotenuse(y: f32) -> f32 {
    (if y <= 50.0 { 18.0 + (y - 10.0) * 1.75 } else { 18.0 + (90.0 - y) * 1.75 }).max(18.0)
}

/// The dance. Stepped by whoever draws it, for as long as `moving` says.
pub struct Dance {
    pub levels: Levels,
    /// 0 is the resting logo, 1 the equalizer.
    pub blend: f32,
    from: f32,
    to: f32,
    fuse_start: Instant,
    last: Instant,
    clock: f32,
    targets: Levels,
    next: Levels,
    random: u32,
}

impl Default for Dance {
    fn default() -> Self {
        let now = Instant::now();
        Dance {
            levels: [RESTING_LEVEL; SLATS],
            blend: 0.0,
            from: 0.0,
            to: 0.0,
            fuse_start: now,
            last: now,
            clock: 0.0,
            targets: [RESTING_LEVEL; SLATS],
            next: [0.0; SLATS],
            random: 0x9E37_79B9,
        }
    }
}

impl Dance {
    /// Starts the morph towards the dance or back to the logo.
    pub fn set_playing(&mut self, playing: bool) {
        let to = if playing { 1.0 } else { 0.0 };
        if to != self.to {
            self.from = self.blend;
            self.to = to;
            self.fuse_start = Instant::now();
            self.last = self.fuse_start;
            self.clock = 0.0;
            self.next = std::array::from_fn(|i| i as f32 * 0.03);
        }
    }

    /// False once at rest: nothing left to draw until something plays.
    pub fn moving(&self) -> bool {
        self.to > 0.0 || self.blend > 0.0
    }

    /// `heard` is what the analyser says; without it the slats walk at random.
    pub fn step(&mut self, heard: Option<Levels>) {
        let now = Instant::now();
        let dt = (now - self.last).as_secs_f32().min(0.1);
        self.last = now;
        let p = ((now - self.fuse_start).as_secs_f32() / FUSE_SEC).min(1.0);
        self.blend = self.from + (self.to - self.from) * (p * p * (3.0 - 2.0 * p));

        if let Some(levels) = heard {
            self.levels = levels;
            return;
        }
        let dt = dt * TEMPO;
        self.clock += dt;
        for i in 0..SLATS {
            if self.to > 0.0 && self.clock > self.next[i] {
                self.targets[i] = self.roll();
                self.next[i] = self.clock + 0.12 + self.roll() * 0.1;
            }
            self.levels[i] += (self.targets[i] - self.levels[i]) * (dt * 16.0).min(1.0);
        }
    }

    /// xorshift: how random the canned dance is does not matter.
    fn roll(&mut self) -> f32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random as f32 / u32::MAX as f32
    }
}

/// The mark as `side`×`side` BGRA, top row first, alpha straight, all in `ink` (0 or 255).
/// `connected` adds the badge.
pub fn render(side: usize, levels: &Levels, blend: f32, connected: bool, ink: u8) -> Vec<u8> {
    const ROWS: usize = 8;
    let unit = side as f32 / 100.0;
    // The app's optical placing: recentred on (53, 50), 1.12 times.
    let place = |x: f32, about: f32| (50.0 + (x - about) * 1.12) * unit;
    let lerp = |a: f32, b: f32| a + (b - a) * blend;
    let mut cover = vec![0f32; side * side];

    let left = place(18.0, 53.0).round();
    for i in 0..SLATS {
        // On whole pixels: at 16 the thin slats are one pixel tall, and straddling two would leave
        // both of them grey.
        let height = (HEIGHTS[i] * 1.12 * unit).round().max(1.0);
        let top = (place(CENTRES[i], 50.0) - height / 2.0).round();
        let bar = 24.0 + 64.0 * levels[i];
        // Row by row: every slat is a run from the left edge to the slanted or dancing right one.
        for row in top.max(0.0) as usize * ROWS..((top + height) as usize).min(side) * ROWS {
            let py = (row as f32 + 0.5) / ROWS as f32;
            let y = 50.0 + (py / unit - 50.0) / 1.12;
            let right = place(lerp(hypotenuse(y), bar), 53.0);
            let line = &mut cover[row / ROWS * side..][..side];
            for (x, c) in line.iter_mut().enumerate() {
                let x = x as f32;
                *c += (right.min(x + 1.0) - left.max(x)).max(0.0) / ROWS as f32;
            }
        }
    }
    if connected {
        let radius = side as f32 * 2.0 / 18.0;
        let centre = side as f32 * (1.0 - 0.5 / 18.0) - radius;
        for y in 0..side {
            for x in 0..side {
                let (dx, dy) = (x as f32 + 0.5 - centre, y as f32 + 0.5 - centre);
                let inside = radius + 0.5 - (dx * dx + dy * dy).sqrt();
                cover[y * side + x] = cover[y * side + x].max(inside.clamp(0.0, 1.0));
            }
        }
    }
    cover
        .iter()
        .flat_map(|c| [ink, ink, ink, (c.min(1.0) * 255.0).round() as u8])
        .collect()
}

/// The resting logo's slats as polygons in 0...100, y down, for a window to draw at any size.
pub fn outline() -> Vec<Vec<(f32, f32)>> {
    let place = |x: f32, y: f32| (50.0 + (x - 53.0) * 1.12, 50.0 + (y - 50.0) * 1.12);
    (0..SLATS)
        .map(|i| {
            let (top, bottom) = (CENTRES[i] - HEIGHTS[i] / 2.0, CENTRES[i] + HEIGHTS[i] / 2.0);
            let mut points = vec![place(18.0, top), place(hypotenuse(top), top)];
            if top < 50.0 && bottom > 50.0 {
                points.push(place(hypotenuse(50.0), 50.0));
            }
            points.extend([place(hypotenuse(bottom), bottom), place(18.0, bottom)]);
            points
        })
        .collect()
}
