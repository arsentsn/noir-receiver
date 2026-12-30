//! What the two windows show. Each is a function of the receiver's state that draws itself and
//! returns what the user asked for.

use std::time::{Duration, Instant};

use super::canvas::*;
use super::prefs::{Motion, BUFFER_RANGE};
use super::ui::*;
use crate::protocol::Transport;
use crate::receiver::{Discoverability, Live, Snapshot, VERSION};

pub enum Action {
    Send(Transport),
    Seek(u32),
    Answer(bool),
    Disconnect,
    OpenSettings,
    Quit,
    Buffer(usize),
    Port(u16),
    AskFirst(bool),
    Forget(String),
    Motion(Motion),
    StartAtLogin(bool),
}

// MARK: - the popover

pub const POPOVER_WIDTH: f32 = 320.0;

/// The title's scroll: the Mac's pace, gap and time to read the beginning.
const SCROLL_SPEED: f32 = 30.0;
const SCROLL_GAP: f32 = 34.0;
const SCROLL_LEAD_IN: f32 = 1.2;

#[derive(Default)]
pub struct Popover {
    /// Where the scrubber is being dragged to, 0...1.
    scrub: Option<f64>,
    /// Let go there, at this moment. It stays put until the phone says where it is now, or the
    /// knob would jump back to the old spot for the length of a round trip.
    sought: Option<(f64, Instant)>,
    title: String,
    title_since: Option<Instant>,
    /// The title is on the move: the window wants frames.
    pub scrolling: bool,
}

impl Popover {
    /// The next title starts from its beginning: called when the window opens.
    pub fn rewind(&mut self) {
        self.title_since = None;
        self.scrub = None;
        self.sought = None;
    }

    pub fn draw(&mut self, ui: &mut Ui, s: &Snapshot, motion: bool, out: &mut Vec<Action>) {
        self.scrolling = false;
        if let Some(name) = &s.asking {
            ui.text(
                &format!("{name} wants to play on this PC"),
                Font::Strong,
                Fit::Wrap,
                ui.theme.text,
            );
            ui.gap(4.0);
            ui.text("Your answer is remembered.", Font::Caption, Fit::Wrap, ui.theme.second);
            ui.gap(10.0);
            // This window opens itself, so neither button starts with the focus: a Return meant
            // for something else must not be the Allow.
            let w = (ui.w - 8.0) / 2.0;
            let allow = Rect::new(ui.x, ui.y, w, Ui::BUTTON);
            if ui.button("allow", "Allow", allow, true, true) {
                out.push(Action::Answer(true));
            }
            let deny = Rect { x: ui.x + w + 8.0, ..allow };
            if ui.button("deny", "Deny", deny, true, false) {
                out.push(Action::Answer(false));
            }
            ui.gap(Ui::BUTTON);
            if s.live.is_some() {
                ui.gap(14.0);
                ui.divider();
                ui.gap(14.0);
            }
        }

        // A phone that is allowed may be playing while a stranger asks.
        match &s.live {
            Some(live) => self.playing(ui, live, motion, out),
            None if s.asking.is_none() => waiting(ui, s),
            None => {}
        }

        ui.gap(12.0);
        ui.divider();
        ui.gap(5.0);
        let middle = ui.y + 13.0;
        if ui.link("settings", "Settings", ui.x - 6.0, middle, false) {
            out.push(Action::OpenSettings);
        }
        if s.live.is_some() {
            let w = ui.g.measure("Disconnect", Font::Caption, 200.0, Fit::Line).0 + 12.0;
            if ui.link("disconnect", "Disconnect", ui.x + (ui.w - w) / 2.0, middle, false) {
                out.push(Action::Disconnect);
            }
        }
        if ui.link("quit", "Quit", ui.x + ui.w + 6.0, middle, true) {
            out.push(Action::Quit);
        }
        // Less than the padding below it: the links carry some of their own.
        ui.gap(26.0 - 7.0);
    }

    fn playing(&mut self, ui: &mut Ui, live: &Live, motion: bool, out: &mut Vec<Action>) {
        const COVER: f32 = 56.0;
        let t = ui.theme;
        let phone = live.device_name.as_ref().unwrap_or(&live.endpoint);
        if let Some(now) = &live.now {
            let cover = Rect::new(ui.x, ui.y, COVER, COVER);
            let drawn = live.art.as_ref().is_some_and(|a| ui.c.cover(a, cover, 5.0).is_ok());
            if !drawn {
                ui.c.fill(cover, 5.0, t.control);
                ui.mark(cover.inset(15.0), t.second);
            }

            let (x, w, top) = (ui.x, ui.w, ui.y);
            let album = now.album_line();
            let lines = [
                (now.artist.as_str(), t.second),
                (album.as_str(), t.third),
            ];
            let height = |font| ui.g.measure("Ag", font, 100.0, Fit::Line).1;
            let (title_h, line_h) = (height(Font::Strong), height(Font::Caption));
            let shown = lines.iter().filter(|(text, _)| !text.is_empty()).count() as f32;
            ui.x += COVER + 12.0;
            ui.w -= COVER + 12.0;
            ui.y += ((COVER - title_h - shown * line_h) / 2.0).max(0.0);
            self.title(ui, now.display_title(), title_h, motion);
            for (text, colour) in lines {
                if !text.is_empty() {
                    ui.text(text, Font::Caption, Fit::Line, colour);
                }
            }
            (ui.x, ui.w) = (x, w);
            ui.y = ui.y.max(top + COVER);
            ui.gap(8.0);
        } else {
            // Too old to say what it is playing, or it has not yet.
            ui.text(&format!("Streaming from {phone}"), Font::Strong, Fit::Wrap, t.text);
            ui.gap(4.0);
        }

        if let Some(p) = live.position.filter(|p| p.duration_ms > 0) {
            let length = p.duration_ms as f64;
            let playing = live.now.as_ref().is_some_and(|n| n.playing);
            self.sought = self.sought.filter(|(_, when)| {
                p.captured < *when && when.elapsed() < Duration::from_secs(2)
            });
            let held = self.scrub.or(self.sought.map(|(to, _)| to));
            let at = held.unwrap_or(p.current(playing) / length);
            let mut shown = at;
            if let Some((to, done)) = ui.slider("scrub", at, 5000.0 / length, live.control) {
                shown = to;
                self.scrub = (!done).then_some(to);
                if done {
                    self.sought = Some((to, Instant::now()));
                    out.push(Action::Seek((to * length) as u32));
                }
            }
            let (at, end) = (clock(shown * length), clock(length));
            let line = Rect::new(ui.x, ui.y, ui.w, 0.0);
            ui.c.text(ui.g, &at, Font::Caption, line, Fit::Line, t.second);
            let w = ui.g.measure(&end, Font::Caption, 100.0, Fit::Line).0;
            let right = Rect::new(ui.x + ui.w - w - 0.5, ui.y, w + 1.0, 0.0);
            ui.y += ui.c.text(ui.g, &end, Font::Caption, right, Fit::Line, t.second);
        } else {
            self.scrub = None;
        }

        ui.gap(4.0);
        let (cx, cy) = (ui.x + ui.w / 2.0, ui.y + 20.0);
        let playing = live.transport_playing();
        if ui.glyph(Glyph::Previous, (cx - 56.0, cy), 13.0, live.control) {
            out.push(Action::Send(Transport::Previous));
        }
        let (glyph, command) = if playing {
            (Glyph::Pause, Transport::Pause)
        } else {
            (Glyph::Play, Transport::Play)
        };
        if ui.glyph(glyph, (cx, cy), 18.0, live.control) {
            out.push(Action::Send(command));
        }
        if ui.glyph(Glyph::Next, (cx + 56.0, cy), 13.0, live.control) {
            out.push(Action::Send(Transport::Next));
        }
        ui.gap(40.0 + 6.0);

        if !live.control {
            let text = "This phone's Noir Player is too old for remote control.";
            ui.text(text, Font::Caption, Fit::Wrap, t.second);
            ui.gap(4.0);
        }
        let line = match live.format {
            Some(f) => format!("{phone} · {f}"),
            None => phone.clone(),
        };
        ui.text(&line, Font::Caption, Fit::Line, t.third);
    }

    /// One line that scrolls when it does not fit.
    fn title(&mut self, ui: &mut Ui, text: &str, height: f32, motion: bool) {
        if text != self.title || self.title_since.is_none() {
            self.title = text.to_string();
            self.title_since = Some(Instant::now());
        }
        let (w, _) = ui.g.measure(text, Font::Strong, 100_000.0, Fit::Line);
        let line = Rect::new(ui.x, ui.y, ui.w, height);
        let ink = ui.theme.text;
        if w <= ui.w || !motion {
            ui.c.text(ui.g, text, Font::Strong, line, Fit::Line, ink);
        } else {
            self.scrolling = true;
            let time = self.title_since.unwrap().elapsed().as_secs_f32() - SCROLL_LEAD_IN;
            let loop_w = w + SCROLL_GAP;
            let shift = (time.max(0.0) * SCROLL_SPEED) % loop_w;
            ui.c.clipped(line, || {
                for x in [ui.x - shift, ui.x - shift + loop_w] {
                    let place = Rect::new(x, ui.y, w + 1.0, height);
                    ui.c.text(ui.g, text, Font::Strong, place, Fit::Line, ink);
                }
            });
        }
        ui.y += height;
    }
}

fn waiting(ui: &mut Ui, s: &Snapshot) {
    let t = ui.theme;
    let port = s.port;
    let (head, detail, colour) = if !s.listening && s.discoverability == Discoverability::Registering
    {
        ("Not listening", format!("Is port {port} taken by another app?"), t.warning)
    } else if s.discoverability == Discoverability::Unlisted {
        ("Phones can't find this PC", "Check that it is connected to your network.".into(), t.warning)
    } else {
        let detail = if s.known.is_empty() {
            // Nothing has ever connected, so this is where someone is stuck if they are.
            "In Noir Player, open the output picker and choose this PC. If it isn't listed, set \
             this network to Private in Windows Settings and allow Noir Receiver through the \
             firewall."
                .to_string()
        } else {
            format!("Ready on port {port}")
        };
        ("Waiting for Noir Player", detail, t.text)
    };
    ui.text(head, Font::Strong, Fit::Wrap, colour);
    ui.gap(3.0);
    ui.text(&detail, Font::Caption, Fit::Wrap, t.second);
}

fn clock(ms: f64) -> String {
    let total = (ms / 1000.0) as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

// MARK: - settings

pub const SETTINGS_WIDTH: f32 = 420.0;

pub struct Settings {
    /// The buffer while its slider is being dragged.
    buffer: Option<usize>,
    port: String,
}

impl Settings {
    pub fn new(port: u16) -> Self {
        Settings { buffer: None, port: port.to_string() }
    }

    pub fn draw(
        &mut self,
        ui: &mut Ui,
        s: &Snapshot,
        motion: Motion,
        at_login: bool,
        out: &mut Vec<Action>,
    ) {
        let t = ui.theme;
        let (low, high) = BUFFER_RANGE;
        const STEP: usize = 50;
        let range = (high - low) as f64;
        let ms = self.buffer.unwrap_or(s.prebuffer_ms);
        ui.text(&format!("Buffer: {ms} ms"), Font::Body, Fit::Line, t.text);
        let at = (ms.saturating_sub(low)) as f64 / range;
        if let Some((to, done)) = ui.slider("buffer", at, STEP as f64 / range, true) {
            let ms = low + (to * range / STEP as f64).round() as usize * STEP;
            self.buffer = (!done).then_some(ms);
            if done {
                out.push(Action::Buffer(ms));
            }
        }
        caption(
            ui,
            "Audio queued before playback starts. Lower is snappier, higher survives weak Wi-Fi. \
             Applies to the next connection.",
        );
        ui.gap(18.0);

        let row = Rect::new(ui.x + 48.0, ui.y, 84.0, Ui::BUTTON);
        ui.text_at("Port", Font::Body, ui.x, row.y + row.h / 2.0, 48.0, t.text);
        let entered = ui.number("port", &mut self.port, 5, row);
        let port = self.port.parse::<u16>().ok().filter(|&p| p > 0 && p != s.port);
        let w = ui.button_width("Apply");
        let apply = Rect::new(row.x + row.w + 8.0, row.y, w, row.h);
        if ui.button("apply", "Apply", apply, port.is_some(), false) || entered {
            out.extend(port.map(Action::Port));
        }
        ui.gap(Ui::BUTTON + 4.0);
        if !s.listening {
            let text = format!("Not listening. Is port {} already taken?", s.port);
            ui.text(&text, Font::Caption, Fit::Wrap, t.warning);
            ui.gap(2.0);
        }
        caption(ui, "Phones find whatever port is set here. Only an address typed by hand has to match it.");
        ui.gap(18.0);

        if let Some(on) = ui.toggle("ask", "Ask before a new phone can play here", s.require_approval)
        {
            out.push(Action::AskFirst(on));
        }
        caption(
            ui,
            "Anyone on this network could otherwise play through this PC. Each answer is \
             remembered for that phone.",
        );
        ui.gap(6.0);
        if s.known.is_empty() {
            ui.text("No phones remembered yet.", Font::Caption, Fit::Line, t.third);
        }
        let mut phones: Vec<_> = s.known.iter().collect();
        phones.sort_by_key(|(_, phone)| phone.name.to_lowercase());
        for (key, phone) in phones {
            let state = if phone.allowed { "Allowed" } else { "Blocked" };
            let state_w = ui.g.measure(state, Font::Caption, 100.0, Fit::Line).0 + 1.0;
            let name_w = ui.g.measure(&phone.name, Font::Body, 1000.0, Fit::Line).0 + 1.0;
            let name_w = name_w.min(ui.w - state_w - 80.0);
            let name = Rect::new(ui.x, ui.y + 4.0, name_w, 0.0);
            ui.c.text(ui.g, &phone.name, Font::Body, name, Fit::Line, t.text);
            let state_at = Rect::new(ui.x + name_w + 8.0, ui.y + 6.0, state_w, 0.0);
            ui.c.text(ui.g, state, Font::Caption, state_at, Fit::Line, t.second);
            let right = ui.x + ui.w + 6.0;
            if ui.link(&format!("forget {key}"), "Forget", right, ui.y + 14.0, true) {
                out.push(Action::Forget(key.clone()));
            }
            ui.gap(28.0);
        }
        ui.gap(18.0);

        ui.text("Animation", Font::Body, Fit::Line, t.text);
        ui.gap(6.0);
        if let Some(i) = ui.choice("motion", &["Still", "Loop", "Audio"], motion as usize) {
            out.push(Action::Motion(Motion::ALL[i]));
        }
        ui.gap(2.0);
        caption(
            ui,
            match motion {
                Motion::Still => {
                    "The icon and long titles stay still. A dot on the icon still says a phone is \
                     connected."
                }
                Motion::Loop => "The icon dances to a fixed loop while sound plays.",
                Motion::Audio => "The icon's bars follow what this PC is playing.",
            },
        );
        ui.gap(18.0);

        if let Some(on) = ui.toggle("login", "Start when I sign in", at_login) {
            out.push(Action::StartAtLogin(on));
        }
        ui.gap(14.0);
        ui.text(&format!("Noir Receiver {VERSION}"), Font::Caption, Fit::Line, t.third);
    }
}

fn caption(ui: &mut Ui, text: &str) {
    ui.gap(2.0);
    ui.text(text, Font::Caption, Fit::Wrap, ui.theme.second);
}
