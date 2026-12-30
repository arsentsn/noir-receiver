//! The wire format, both ends of it. The Rust half of `../../Protocol.swift`; the format itself is
//! described in `DEVELOPING.md` § Protocol. Change them together.
//!
//! Every value here comes from the network, so every read is bounds-checked and a short payload is
//! a `None`, never a panic.

use std::time::Instant;

/// Must match `DEFAULT_PORT` in the phone's PcmStreamer.kt.
pub const DEFAULT_PORT: u16 = 40551;
/// Highest version understood; a sender announcing more is refused rather than misread.
pub const PROTOCOL_VERSION: u8 = 1;
/// Reserved byte 0, bit 0: "I can frame the stream and talk transport". Both ends must set it.
pub const CAP_CONTROL: u8 = 1;

/// A desync would otherwise read four bytes of music as a length. Real frames are a few KB.
pub const MAX_FRAME_BYTES: usize = 1 << 20;
/// Characters kept of a title, artist or album.
const MAX_TEXT: usize = 512;
/// Characters kept of the phone's name, which is shown in the Allow prompt and remembered.
const MAX_DEVICE_NAME: usize = 64;

/// Frame types, phone → receiver. An unknown one is skipped by its length.
pub mod uplink {
    pub const AUDIO: u8 = 1;
    pub const FLUSH: u8 = 2;
    pub const VOLUME: u8 = 3;
    pub const NOW_PLAYING: u8 = 4;
    pub const ARTWORK: u8 = 5;
    pub const DEVICE_NAME: u8 = 6;
    pub const POSITION: u8 = 7;
    pub const PHONE_ID: u8 = 8;
}

/// Frame types, receiver → phone.
const TRANSPORT_FRAME: u8 = 1;
const SEEK_FRAME: u8 = 2;
const STATUS_FRAME: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Play = 0,
    Pause = 1,
    Next = 2,
    Previous = 3,
}

/// What this end has decided about the phone. `Declined` and `Disconnected` precede a FIN and tell
/// the phone not to retry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Declined = 0,
    Pending = 1,
    Approved = 2,
    Disconnected = 3,
}

pub fn preamble() -> [u8; 8] {
    [b'N', b'O', b'I', b'R', PROTOCOL_VERSION, CAP_CONTROL, 0, 0]
}

/// `[type][length u32 LE][payload]`, the same shape both directions.
fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind);
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn transport_frame(command: Transport) -> Vec<u8> {
    frame(TRANSPORT_FRAME, &[command as u8])
}

pub fn seek_frame(ms: u32) -> Vec<u8> {
    frame(SEEK_FRAME, &ms.to_le_bytes())
}

pub fn status_frame(status: Status) -> Vec<u8> {
    frame(STATUS_FRAME, &[status as u8])
}

/// Reads little-endian values off the front of a payload.
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Reader { rest: bytes }
    }

    pub fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        if self.rest.len() < count {
            return None;
        }
        let (head, tail) = self.rest.split_at(count);
        self.rest = tail;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|b| b[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    fn expect(&mut self, literal: &[u8]) -> Option<()> {
        (self.bytes(literal.len())? == literal).then_some(())
    }
}

fn capped(text: &str, max: usize) -> String {
    text.chars().take(max).collect()
}

/// The phone's name, capped; `None` when it is empty or not UTF-8.
pub fn parse_device_name(payload: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(payload).ok()?;
    (!name.is_empty()).then(|| capped(name, MAX_DEVICE_NAME))
}

/// The per-install id as hex. The bounds are sanity, not a format: it is only ever compared.
pub fn parse_phone_id(payload: &[u8]) -> Option<String> {
    (8..=64)
        .contains(&payload.len())
        .then(|| payload.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the phone's transport is doing, and what it is doing it to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NowPlaying {
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    /// 0 when unknown, or from a phone that predates the field.
    pub year: u16,
}

impl NowPlaying {
    /// `[playing u8]`, three `[len u16][utf8]` strings, then an optional `[year u16]`.
    pub fn parse(payload: &[u8]) -> Option<Self> {
        let mut r = Reader::new(payload);
        let playing = r.u8()? != 0;
        let mut text = || {
            let length = r.u16()? as usize;
            Some(capped(std::str::from_utf8(r.bytes(length)?).ok()?, MAX_TEXT))
        };
        let (title, artist, album) = (text()?, text()?, text()?);
        Some(NowPlaying { playing, title, artist, album, year: r.u16().unwrap_or(0) })
    }

    /// "Album · 2019", the album alone without a year, or empty without an album.
    pub fn album_line(&self) -> String {
        if self.album.is_empty() || self.year == 0 {
            self.album.clone()
        } else {
            format!("{} · {}", self.album, self.year)
        }
    }

    pub fn display_title(&self) -> &str {
        if self.title.is_empty() { "Unknown title" } else { &self.title }
    }
}

/// Where playback had reached when the phone last said so. The phone sends one only on a change, so
/// everything between is interpolated here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub position_ms: u32,
    /// 0 means the phone does not know the length: no scrubber.
    pub duration_ms: u32,
    pub captured: Instant,
}

impl Position {
    pub fn parse(payload: &[u8]) -> Option<Self> {
        let mut r = Reader::new(payload);
        Some(Position { position_ms: r.u32()?, duration_ms: r.u32()?, captured: Instant::now() })
    }

    /// Milliseconds, advanced to now if the transport is running.
    pub fn current(&self, playing: bool) -> f64 {
        let at = self.position_ms as f64;
        if !playing {
            return at;
        }
        (at + self.captured.elapsed().as_secs_f64() * 1000.0).min(self.duration_ms as f64)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WavFormat {
    pub rate: u32,
    pub channels: u16,
}

impl WavFormat {
    pub const HEADER_BYTES: usize = 44;

    /// The 44-byte canonical header. `None` unless it is 16-bit PCM in a range an audio device
    /// could be asked for; what gets past here reaches WASAPI and a division by the channel count.
    pub fn parse(header: &[u8]) -> Option<Self> {
        let mut r = Reader::new(header);
        r.expect(b"RIFF")?;
        r.u32()?;
        r.expect(b"WAVE")?;
        r.bytes(8)?; // "fmt " and its size
        let format = r.u16()?;
        let channels = r.u16()?;
        let rate = r.u32()?;
        r.bytes(6)?; // byte rate, block align
        let bits = r.u16()?;
        (format == 1
            && bits == 16
            && (8_000..=384_000).contains(&rate)
            && (1..=8).contains(&channels))
        .then_some(WavFormat { rate, channels })
    }

    pub fn frame_bytes(&self) -> usize {
        2 * self.channels as usize
    }
}

impl std::fmt::Display for WavFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}Hz {}ch", self.rate, self.channels)
    }
}
