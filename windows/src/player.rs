//! Audio out: interleaved 16-bit PCM in, the default output device out. One per connection; knows
//! nothing of the network.
//!
//! The rules are `../../Player.swift`'s: a prebuffer, the phone's word on pausing, and the device
//! handed back after a stretch of silence. The shape differs. `AVAudioPlayerNode` is pushed
//! buffers; WASAPI asks for them, so the queue lives here and a thread feeds the device from it.
//! That makes a device change simple: the queue is ours, and only the device is replaced.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::eq::Analyser;
use crate::output::Device;
use crate::protocol::WavFormat;

/// Silence this long hands the output device back. An open stream can keep the PC awake, and the
/// phone's writes go quiet for several seconds mid-song, so it is not shorter.
const IDLE_RELEASE: Duration = Duration::from_secs(30);
/// More than this arriving while the phone says it is paused means it is playing after all: a
/// missed resume would otherwise be silence for good.
const MAX_HELD_MS: usize = 4000;
/// The queue's ceiling. A phone sends about a second ahead at most; only something that is not a
/// phone gets here.
const MAX_QUEUED_MS: usize = 30_000;
const REOPEN_DELAY: Duration = Duration::from_secs(1);

/// What a player tells the outside. Both are called with the queue locked: post and return.
pub struct Hooks {
    /// Something a UI shows has changed.
    pub changed: Box<dyn Fn() + Send + Sync>,
    pub log: Box<dyn Fn(&str) + Send + Sync>,
    pub analyser: Option<Arc<Analyser>>,
}

pub struct Player {
    queue: Mutex<Queue>,
    wake: Condvar,
    hooks: Arc<Hooks>,
    prebuffer_ms: usize,
}

#[derive(Default)]
struct Queue {
    format: Option<WavFormat>,
    samples: VecDeque<i16>,
    /// Frames handed to the device and not yet heard, as of the last look.
    in_device: usize,
    /// The prebuffer has filled and the phone is not paused: the device should be running.
    started: bool,
    /// `nowPlaying`'s `playing == false`. The phone sends what it *decodes*, and its sink goes on
    /// filling for up to a second after a pause; played, that was the song running on past every
    /// pause. Held, it is exactly what the phone plays first on resume.
    phone_paused: bool,
    volume: f32,
    /// Bumped by `flush`, so the feeding thread also empties the device.
    flushes: u64,
    device_ok: bool,
    thread_running: bool,
    closed: bool,
    audible: bool,
    silent_since: Option<Instant>,
}

impl Queue {
    fn channels(&self) -> usize {
        self.format.map_or(1, |f| f.channels as usize)
    }

    fn frames(&self, ms: usize) -> usize {
        self.format.map_or(0, |f| f.rate as usize * ms / 1000)
    }

    fn ms(&self, frames: usize) -> usize {
        self.format.map_or(0, |f| frames * 1000 / f.rate as usize)
    }

    fn queued(&self) -> usize {
        self.samples.len() / self.channels()
    }

    fn pending(&self) -> usize {
        self.queued() + self.in_device
    }

    /// Drops the oldest audio until at most `frames` are queued.
    fn trim(&mut self, frames: usize) {
        let extra = self.queued().saturating_sub(frames) * self.channels();
        self.samples.drain(..extra);
    }
}

impl Player {
    pub fn new(prebuffer_ms: usize, hooks: Arc<Hooks>) -> Arc<Self> {
        Arc::new(Player {
            queue: Mutex::new(Queue { volume: 1.0, ..Queue::default() }),
            wake: Condvar::new(),
            hooks,
            prebuffer_ms: prebuffer_ms.max(1),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap()
    }

    /// Sound is coming out of this PC right now. Not "data is arriving": writes are bursty, and
    /// queued audio drains in real time.
    pub fn audible(&self) -> bool {
        self.lock().audible
    }

    pub fn start(&self, format: WavFormat) {
        self.lock().format = Some(format);
    }

    /// Whole frames of interleaved s16le; the session carries any partial frame itself.
    pub fn enqueue(self: &Arc<Self>, bytes: &[u8]) {
        let mut q = self.lock();
        let Some(format) = q.format else { return };
        let whole = bytes.len() - bytes.len() % format.frame_bytes();
        q.samples
            .extend(bytes[..whole].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        let cap = q.frames(MAX_QUEUED_MS);
        q.trim(cap);
        let held_cap = q.frames(MAX_HELD_MS.max(2 * self.prebuffer_ms));
        if q.phone_paused && q.pending() > held_cap {
            q.phone_paused = false;
            (self.hooks.log)(&format!(
                "{} ms arrived while the phone said paused; taking it as playing",
                q.ms(q.pending())
            ));
        }
        self.start_if_ready(&mut q);
        self.update_audible(&mut q);
    }

    /// The phone's own play state. A pause stops the device where it is, keeping what is queued.
    pub fn set_phone_playing(self: &Arc<Self>, playing: bool) {
        let mut q = self.lock();
        if playing != q.phone_paused {
            return;
        }
        q.phone_paused = !playing;
        if playing {
            if q.pending() > 0 {
                (self.hooks.log)(&format!(
                    "phone resumed; playing the {} ms held while paused",
                    q.ms(q.pending())
                ));
            }
            self.start_if_ready(&mut q);
        } else {
            q.started = false;
        }
        self.update_audible(&mut q);
        self.wake.notify_all();
    }

    /// 0...1. The phone owns this value; it survives a flush and the device being released.
    pub fn set_volume(&self, volume: f32) {
        self.lock().volume = volume.clamp(0.0, 1.0);
    }

    /// The phone seeked or changed track: what is queued is wrong, not late. A pause stays one.
    pub fn flush(&self) {
        let mut q = self.lock();
        q.samples.clear();
        q.in_device = 0;
        q.started = false;
        q.flushes += 1;
        self.update_audible(&mut q);
        self.wake.notify_all();
    }

    pub fn stop(&self) {
        let mut q = self.lock();
        q.closed = true;
        q.started = false;
        q.samples.clear();
        q.in_device = 0;
        self.update_audible(&mut q);
        self.wake.notify_all();
    }

    fn start_if_ready(self: &Arc<Self>, q: &mut Queue) {
        if q.started
            || q.phone_paused
            || q.closed
            || q.pending() == 0
            || q.pending() < q.frames(self.prebuffer_ms)
        {
            return;
        }
        q.started = true;
        if q.thread_running {
            self.wake.notify_all();
            return;
        }
        q.thread_running = true;
        let player = self.clone();
        let spawned = std::thread::Builder::new().name("audio".into()).spawn(move || player.feed());
        if spawned.is_err() {
            q.thread_running = false;
            q.started = false;
        }
    }

    fn update_audible(&self, q: &mut Queue) {
        let now = q.started && q.device_ok && q.pending() > 0;
        if now {
            q.silent_since = None;
        } else if q.silent_since.is_none() {
            q.silent_since = Some(Instant::now());
        }
        if now != q.audible {
            q.audible = now;
            (self.hooks.changed)();
        }
    }

    /// The feeding thread: from the first audio that should be heard until 30 s of silence or the
    /// end of the connection. The device is opened, waited on and closed here and nowhere else.
    fn feed(self: Arc<Self>) {
        let Some(format) = self.lock().format else { return };
        let channels = format.channels as usize;
        let mut device: Option<Device> = None;
        let mut failing = false;
        let mut flushes = self.lock().flushes;
        let mut block: Vec<f32> = Vec::new();

        loop {
            if device.is_none() && self.lock().started {
                match Device::open(format) {
                    Ok(opened) => {
                        device = Some(opened);
                        let mut q = self.lock();
                        q.device_ok = true;
                        // The phone is the clock: after a spell with no device, join it live.
                        if failing {
                            let live = q.frames(self.prebuffer_ms);
                            q.trim(live);
                            (self.hooks.log)("output device opened");
                        }
                        failing = false;
                    }
                    Err(why) => {
                        if !failing {
                            (self.hooks.log)(&format!("no output device ({why}); retrying"));
                        }
                        failing = true;
                    }
                }
            }

            let mut q = self.lock();
            if q.flushes != flushes {
                flushes = q.flushes;
                if let Some(d) = &mut device {
                    d.discard();
                }
            }
            let idle = q.silent_since.is_some_and(|t| t.elapsed() >= IDLE_RELEASE);
            if q.closed || (idle && !failing) {
                if !q.closed {
                    // A paused phone's audio is kept for its resume; anything else is stale.
                    if !q.phone_paused {
                        q.samples.clear();
                    }
                    (self.hooks.log)(&format!(
                        "no audio for {}s; released the output device",
                        IDLE_RELEASE.as_secs()
                    ));
                }
                q.in_device = 0;
                q.started = false;
                q.device_ok = false;
                // Under the same lock `start_if_ready` reads it, so audio arriving now either
                // finds this thread alive or starts a new one.
                q.thread_running = false;
                self.update_audible(&mut q);
                return;
            }

            if !q.started || device.is_none() {
                if let Some(d) = &mut device {
                    d.pause();
                }
                let wait = if device.is_none() {
                    REOPEN_DELAY
                } else {
                    let silent = q.silent_since.map_or(Duration::ZERO, |t| t.elapsed());
                    IDLE_RELEASE.saturating_sub(silent).max(Duration::from_millis(10))
                };
                drop(self.wake.wait_timeout(q, wait).unwrap());
                continue;
            }

            let d = device.as_mut().unwrap();
            let step = d.queued().and_then(|queued| {
                let count = d.capacity().saturating_sub(queued).min(q.queued());
                block.clear();
                block.extend(q.samples.drain(..count * channels).map(|s| s as f32 / 32768.0));
                q.in_device = queued + count;
                let volume = q.volume;
                self.update_audible(&mut q);
                drop(q);
                if count > 0 {
                    if let Some(analyser) = &self.hooks.analyser {
                        // Before the volume, and stamped with when it will be heard.
                        let heard = Instant::now()
                            + Duration::from_secs_f64(queued as f64 / format.rate as f64);
                        analyser.on_audio(&block, channels, format.rate as f32, heard);
                    }
                    block.iter_mut().for_each(|s| *s *= volume);
                    d.write(&block)?;
                }
                d.wait()
            });
            if let Err(why) = step {
                device = None;
                let mut q = self.lock();
                q.in_device = 0;
                q.device_ok = false;
                self.update_audible(&mut q);
                (self.hooks.log)(&format!("output device changed ({why}); re-opening"));
            }
        }
    }
}
