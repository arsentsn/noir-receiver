//! The few controls the two windows are made of, drawn and hit-tested in the same call. A window's
//! content is a function run on every event and every frame; what a control was told by the user
//! comes back as its return value.

use super::canvas::*;
use crate::mark;

#[derive(Clone, Copy, PartialEq)]
pub struct Theme {
    pub ground: Rgba,
    pub text: Rgba,
    pub second: Rgba,
    pub third: Rgba,
    pub line: Rgba,
    pub control: Rgba,
    pub hover: Rgba,
    pub accent: Rgba,
    pub on_accent: Rgba,
    pub warning: Rgba,
    pub dark: bool,
}

impl Theme {
    pub fn new(dark: bool) -> Self {
        // Noir's own black and white on Windows' neutral grounds: no accent colour.
        let (ground, ink, warning) =
            if dark { (0x1F1F1F, 0xFFFFFF, 0xFFB454) } else { (0xF7F7F7, 0x000000, 0x9A5B00) };
        let alpha = |on_dark: f32, on_light: f32| rgba(ink, if dark { on_dark } else { on_light });
        Theme {
            ground: rgba(ground, 1.0),
            text: alpha(1.0, 0.90),
            second: alpha(0.72, 0.64),
            third: alpha(0.55, 0.56),
            line: alpha(0.09, 0.09),
            control: alpha(0.08, 0.06),
            hover: alpha(0.13, 0.10),
            accent: alpha(0.95, 0.88),
            on_accent: rgba(if dark { 0x000000 } else { 0xFFFFFF }, 1.0),
            warning: rgba(warning, 1.0),
            dark,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Next,
    Previous,
    Press,
    Left,
    Right,
    Delete,
    Digit(char),
}

/// What happened since the last run.
#[derive(Default)]
pub struct Input {
    pub pressed: bool,
    pub released: bool,
    pub key: Option<Key>,
}

pub type Id = u64;

/// What a window remembers between runs.
#[derive(Default)]
pub struct Memory {
    pub mouse: Option<(f32, f32)>,
    /// The control the button went down on; it keeps the mouse until the button comes up.
    active: Option<Id>,
    focus: Option<Id>,
    /// Focus is drawn once the keyboard has been used, as Windows does.
    keyboard: bool,
    order: Vec<Id>,
}

struct Touch {
    hover: bool,
    held: bool,
    let_go: bool,
    clicked: bool,
    focused: bool,
}

pub struct Ui<'a> {
    pub g: &'a Graphics,
    pub c: &'a Canvas,
    pub theme: Theme,
    pub input: Input,
    pub memory: &'a mut Memory,
    /// The column being filled: where it starts, how wide it is and how far down it has got.
    pub x: f32,
    pub w: f32,
    pub y: f32,
    order: Vec<Id>,
}

pub fn id(name: &str) -> Id {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

impl<'a> Ui<'a> {
    pub fn new(
        g: &'a Graphics,
        c: &'a Canvas,
        theme: Theme,
        input: Input,
        memory: &'a mut Memory,
        (x, y, w): (f32, f32, f32),
    ) -> Self {
        if let Some(key @ (Key::Next | Key::Previous)) = input.key {
            memory.keyboard = true;
            let n = memory.order.len();
            let at = memory.order.iter().position(|i| Some(*i) == memory.focus);
            memory.focus = match (at, key) {
                _ if n == 0 => None,
                (None, Key::Next) => memory.order.first().copied(),
                (None, _) => memory.order.last().copied(),
                (Some(i), Key::Next) => Some(memory.order[(i + 1) % n]),
                (Some(i), _) => Some(memory.order[(i + n - 1) % n]),
            };
        }
        if input.pressed {
            memory.keyboard = false;
            memory.focus = None;
        }
        Ui { g, c, theme, input, memory, x, w, y, order: Vec::new() }
    }

    /// Ends the run. The mouse is let go here, once every control has seen the release.
    pub fn finish(self) -> f32 {
        if self.input.released {
            self.memory.active = None;
        }
        self.memory.order = self.order;
        self.y
    }

    fn touch(&mut self, id: Id, r: Rect, enabled: bool) -> Touch {
        if !enabled {
            return Touch { hover: false, held: false, let_go: false, clicked: false, focused: false };
        }
        self.order.push(id);
        let over = self.memory.mouse.is_some_and(|m| r.contains(m));
        if self.input.pressed && over {
            self.memory.active = Some(id);
            self.memory.focus = Some(id);
        }
        let mine = self.memory.active == Some(id);
        let focused = self.memory.focus == Some(id);
        let let_go = mine && self.input.released;
        let pressed_key = focused && self.input.key == Some(Key::Press);
        Touch {
            hover: over && (mine || self.memory.active.is_none()),
            held: mine && !self.input.released,
            let_go,
            clicked: (let_go && over) || pressed_key,
            focused,
        }
    }

    fn focus_ring(&self, t: &Touch, r: Rect, radius: f32) {
        if t.focused && self.memory.keyboard {
            self.c.outline(r.inset(-2.0), radius + 2.0, 2.0, self.theme.text);
        }
    }

    fn dim(&self, colour: Rgba, enabled: bool) -> Rgba {
        Rgba { a: if enabled { colour.a } else { colour.a * 0.4 }, ..colour }
    }

    pub fn gap(&mut self, by: f32) {
        self.y += by;
    }

    pub fn divider(&mut self) {
        self.c.fill(Rect::new(self.x, self.y, self.w, 1.0), 0.0, self.theme.line);
        self.y += 1.0;
    }

    pub fn text(&mut self, text: &str, font: Font, fit: Fit, colour: Rgba) {
        let r = Rect::new(self.x, self.y, self.w, 0.0);
        self.y += self.c.text(self.g, text, font, r, fit, colour);
    }

    /// `text` with its middle at `middle`, drawn from `x`; returns its width.
    pub fn text_at(&self, text: &str, font: Font, x: f32, middle: f32, w: f32, colour: Rgba) -> f32 {
        let (tw, th) = self.g.measure(text, font, w, Fit::Line);
        self.c.text(self.g, text, font, Rect::new(x, middle - th / 2.0, w, th), Fit::Line, colour);
        tw.min(w)
    }

    pub fn button_width(&self, label: &str) -> f32 {
        (self.g.measure(label, Font::Body, 400.0, Fit::Line).0 + 28.0).ceil()
    }

    pub const BUTTON: f32 = 32.0;

    pub fn button(&mut self, name: &str, label: &str, r: Rect, enabled: bool, main: bool) -> bool {
        let t = self.touch(id(name), r, enabled);
        let (mut fill, ink) = if main {
            (self.theme.accent, self.theme.on_accent)
        } else {
            (if t.hover { self.theme.hover } else { self.theme.control }, self.theme.text)
        };
        if (main && t.hover) || t.held {
            fill.a *= 0.85;
        }
        self.c.fill(r, 5.0, self.dim(fill, enabled));
        let (_, th) = self.g.measure(label, Font::Body, r.w, Fit::Centred);
        let place = Rect::new(r.x, r.y + (r.h - th) / 2.0, r.w, th);
        self.c.text(self.g, label, Font::Body, place, Fit::Centred, self.dim(ink, enabled));
        self.focus_ring(&t, r, 5.0);
        t.clicked
    }

    /// A word that is pressed: the popover's foot, Forget. `right` places it by its right edge.
    pub fn link(&mut self, name: &str, label: &str, x: f32, middle: f32, right: bool) -> bool {
        let (w, _) = self.g.measure(label, Font::Caption, 400.0, Fit::Line);
        let w = w.ceil() + 12.0;
        let r = Rect::new(if right { x - w } else { x }, middle - 13.0, w, 26.0);
        let t = self.touch(id(name), r, true);
        if t.hover {
            self.c.fill(r, 5.0, self.theme.control);
        }
        let ink = if t.held { self.theme.second } else { self.theme.text };
        self.text_at(label, Font::Caption, r.x + 6.0, middle, w, ink);
        self.focus_ring(&t, r, 5.0);
        t.clicked
    }

    /// A row with a switch at its right edge. Returns the new state when it is flipped.
    pub fn toggle(&mut self, name: &str, label: &str, on: bool) -> Option<bool> {
        let r = Rect::new(self.x, self.y, self.w, 28.0);
        let t = self.touch(id(name), r, true);
        let middle = r.y + r.h / 2.0;
        self.text_at(label, Font::Body, r.x, middle, r.w - 56.0, self.theme.text);
        let track = Rect::new(r.x + r.w - 40.0, middle - 10.0, 40.0, 20.0);
        if on {
            self.c.fill(track, 10.0, self.theme.accent);
            self.c.circle((track.x + 30.0, middle), 7.0, self.theme.on_accent);
        } else {
            self.c.fill(track, 10.0, if t.hover { self.theme.hover } else { self.theme.control });
            self.c.outline(track, 10.0, 1.0, self.theme.third);
            self.c.circle((track.x + 10.0, middle), 6.0, self.theme.second);
        }
        self.focus_ring(&t, track, 10.0);
        self.y += r.h;
        t.clicked.then_some(!on)
    }

    /// One of a few, in a row. Returns the choice when it changes.
    pub fn choice(&mut self, name: &str, labels: &[&str], chosen: usize) -> Option<usize> {
        let outer = Rect::new(self.x, self.y, self.w, 32.0);
        self.c.fill(outer, 6.0, self.theme.control);
        let w = (outer.w - 4.0) / labels.len() as f32;
        let mut picked = None;
        for (i, label) in labels.iter().enumerate() {
            let r = Rect::new(outer.x + 2.0 + w * i as f32, outer.y + 2.0, w, 28.0);
            let t = self.touch(id(&format!("{name}{i}")), r, true);
            let mut ink = self.theme.text;
            if i == chosen {
                self.c.fill(r, 4.0, self.theme.accent);
                ink = self.theme.on_accent;
            } else if t.hover {
                self.c.fill(r, 4.0, self.theme.control);
            }
            let (_, th) = self.g.measure(label, Font::Body, w, Fit::Centred);
            let place = Rect::new(r.x, r.y + (r.h - th) / 2.0, r.w, th);
            self.c.text(self.g, label, Font::Body, place, Fit::Centred, ink);
            self.focus_ring(&t, r, 4.0);
            if t.clicked && i != chosen {
                picked = Some(i);
            }
        }
        self.y += outer.h;
        picked
    }

    /// `at` and the result are 0...1. The flag is true once the change is final: the mouse let
    /// go, or a key pressed.
    pub fn slider(&mut self, name: &str, at: f64, step: f64, enabled: bool) -> Option<(f64, bool)> {
        const KNOB: f32 = 7.0;
        let r = Rect::new(self.x, self.y, self.w, 22.0);
        let t = self.touch(id(name), r, enabled);
        let run = r.w - 2.0 * KNOB;
        let mut value = at.clamp(0.0, 1.0);
        let mut result = None;
        if t.held || t.let_go {
            if let Some((mx, _)) = self.memory.mouse {
                value = ((mx - r.x - KNOB) / run).clamp(0.0, 1.0) as f64;
            }
            result = Some((value, t.let_go));
        } else if t.focused {
            let by = match self.input.key {
                Some(Key::Left) => -step,
                Some(Key::Right) => step,
                _ => 0.0,
            };
            if by != 0.0 {
                value = (value + by).clamp(0.0, 1.0);
                result = Some((value, true));
            }
        }
        let middle = r.y + r.h / 2.0;
        let x = r.x + KNOB + run * value as f32;
        let track = Rect::new(r.x, middle - 2.0, r.w, 4.0);
        self.c.fill(track, 2.0, self.dim(self.theme.hover, enabled));
        self.c.fill(Rect { w: x - r.x, ..track }, 2.0, self.dim(self.theme.accent, enabled));
        if enabled {
            let grown = if t.hover || t.held { 1.0 } else { 0.0 };
            self.c.circle((x, middle), KNOB + grown, self.theme.accent);
        }
        self.focus_ring(&t, r, 4.0);
        self.y += r.h;
        result
    }

    /// Digits only. True when Enter is pressed in it.
    pub fn number(&mut self, name: &str, text: &mut String, digits: usize, r: Rect) -> bool {
        let t = self.touch(id(name), r, true);
        if t.focused {
            match self.input.key {
                Some(Key::Digit(d)) if text.len() < digits => text.push(d),
                Some(Key::Delete) => drop(text.pop()),
                _ => {}
            }
        }
        self.c.fill(r, 5.0, self.theme.control);
        let middle = r.y + r.h / 2.0;
        let w = self.text_at(text, Font::Body, r.x + 10.0, middle, r.w - 20.0, self.theme.text);
        if t.focused {
            // The caret stands still: it is always at the end, and a blink would be a timer.
            let caret = Rect::new(r.x + 11.0 + w, middle - 8.0, 1.0, 16.0);
            self.c.fill(caret, 0.0, self.theme.text);
            self.c.outline(r, 5.0, 1.0, self.theme.second);
        }
        t.focused && self.input.key == Some(Key::Press)
    }

    /// The transport's round buttons.
    pub fn glyph(&mut self, glyph: Glyph, centre: (f32, f32), size: f32, enabled: bool) -> bool {
        let (cx, cy) = centre;
        let r = Rect::new(cx - 20.0, cy - 20.0, 40.0, 40.0);
        let name = match glyph {
            Glyph::Play | Glyph::Pause => "play",
            Glyph::Next => "next",
            Glyph::Previous => "previous",
        };
        let t = self.touch(id(name), r, enabled);
        if t.hover {
            self.c.fill(r, 20.0, if t.held { self.theme.hover } else { self.theme.control });
        }
        let ink = self.dim(self.theme.text, enabled);
        let h = size / 2.0;
        match glyph {
            Glyph::Pause => {
                for x in [cx - h * 0.72, cx + h * 0.22] {
                    self.c.fill(Rect::new(x, cy - h, h * 0.5, size), 1.0, ink);
                }
            }
            Glyph::Play => {
                let x = cx - h * 0.62;
                let tip = (x + size * 0.87, cy);
                self.c.polygon(self.g, &[(x, cy - h), tip, (x, cy + h)], ink);
            }
            Glyph::Next | Glyph::Previous => {
                let way = if let Glyph::Next = glyph { 1.0 } else { -1.0 };
                let back = cx - way * h * 0.8;
                let tip = (cx + way * h * 0.62, cy);
                self.c.polygon(self.g, &[(back, cy - h), tip, (back, cy + h)], ink);
                let bar = cx + way * h * 0.75;
                self.c.fill(Rect::new(bar - 1.25, cy - h, 2.5, size), 0.5, ink);
            }
        }
        self.focus_ring(&t, r, 20.0);
        t.clicked
    }

    /// The Blinds at rest, in `r`: what stands in for a missing cover.
    pub fn mark(&self, r: Rect, colour: Rgba) {
        for points in mark::outline() {
            let at = |(x, y): (f32, f32)| (r.x + x / 100.0 * r.w, r.y + y / 100.0 * r.h);
            let points: Vec<_> = points.into_iter().map(at).collect();
            self.c.polygon(self.g, &points, colour);
        }
    }
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Play,
    Pause,
    Next,
    Previous,
}
