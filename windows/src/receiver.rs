//! The core: the listener, who is connected, and which phone is live. No UI in here; the tray app
//! and the CLI both wrap it. The Rust half of `../../Receiver.swift` and `../../Session.swift`:
//! the rules are the same ones, and `protocol-test.py` holds both to them.
//!
//! **One lock.** Everything known about every connection sits in `State`; each connection has a
//! thread that reads its socket and takes the lock to act on what arrived. Audio is the exception:
//! it goes from the reading thread straight to that session's `Player`, which has its own lock and
//! never takes this one.

use std::collections::{BTreeMap, HashMap};
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use crate::advert::{Advert, News};
use crate::art::Art;
use crate::eq::Analyser;
use crate::player::{Hooks, Player};
use crate::protocol::*;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_PREBUFFER_MS: usize = 200;

const MAX_SESSIONS: usize = 8;
/// How long a connection gets to reach its WAV header. A real phone needs 3.5 s at most.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(10);
/// How long a framed phone gets to send its name before its address stands in for it.
const IDENTITY_GRACE: Duration = Duration::from_secs(1);
/// How long a phone gets to hang up after being told to, before the socket is dropped.
const CLOSING_GRACE: Duration = Duration::from_secs(2);
const MAX_RELISTEN_DELAY: Duration = Duration::from_secs(30);
/// Per-frame log lines a second, per connection. A phone sends a handful a minute.
const NOTE_BUDGET: usize = 20;

pub struct Config {
    pub port: u16,
    pub prebuffer_ms: usize,
    /// Whether a phone not seen before has to be allowed before it plays.
    pub require_approval: bool,
    pub known: BTreeMap<String, KnownPhone>,
    /// How long an unanswered request waits.
    pub pending_timeout: Duration,
    /// The PC's name, as the phone's picker shows it.
    pub name: String,
    /// `laptop` or `desktop`: the icon the phone draws.
    pub kind: &'static str,
}

/// An answer, kept against the phone's id, or its name or address when it sent no id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownPhone {
    pub allowed: bool,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Discoverability {
    /// Bound, and announcing. A second or two at every start; nothing is wrong.
    Registering,
    Findable,
    /// Bound, but not announced well after it should have been: no phone can see this PC.
    Unlisted,
}

/// The phone that is playing here.
#[derive(Clone)]
pub struct Live {
    pub endpoint: String,
    pub device_name: Option<String>,
    pub format: Option<WavFormat>,
    /// False for a phone too old for the control channel: the buttons would do nothing.
    pub control: bool,
    /// Sound is coming out right now. What the mark dances to; a button wants `now.playing`,
    /// which does not dip on every seek.
    pub audible: bool,
    pub now: Option<NowPlaying>,
    pub art: Option<Arc<Art>>,
    pub position: Option<Position>,
}

impl Live {
    pub fn transport_playing(&self) -> bool {
        self.now.as_ref().map_or(self.audible, |n| n.playing)
    }
}

/// Everything a UI draws from, copied out in one go.
#[derive(Clone)]
pub struct Snapshot {
    pub port: u16,
    pub prebuffer_ms: usize,
    pub listening: bool,
    pub discoverability: Discoverability,
    pub live: Option<Live>,
    /// The name of a phone waiting to be allowed.
    pub asking: Option<String>,
    pub require_approval: bool,
    pub known: BTreeMap<String, KnownPhone>,
}

pub enum Line<'a> {
    Plain(&'a str),
    /// Says what someone is listening to: for a terminal, never for a file.
    Listening(&'a str),
}

pub type LogFn = Box<dyn Fn(Line) + Send + Sync>;
pub type ChangedFn = Box<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct Receiver(Arc<Core>);

struct Core {
    state: Mutex<State>,
    hooks: Arc<Hooks>,
    log: Arc<LogFn>,
    analyser: Arc<Analyser>,
    pending_timeout: Duration,
    name: String,
    kind: &'static str,
    /// Set once by the UI; called with the lock held, so it may only post a message.
    changed: Arc<OnceLock<ChangedFn>>,
}

struct State {
    port: u16,
    prebuffer_ms: usize,
    require_approval: bool,
    known: BTreeMap<String, KnownPhone>,
    listening: bool,
    discoverability: Discoverability,
    /// Bumped to retire the listening thread; a thread that finds it moved on ends.
    listener: u64,
    sessions: HashMap<u64, Session>,
    next_id: u64,
    live: Option<u64>,
    /// One request at a time: a second stranger is closed, not queued.
    pending: Option<Pending>,
    /// So a burst past the cap logs once.
    refusing: bool,
}

struct Pending {
    session: u64,
    key: String,
    name: String,
    expires: Instant,
}

/// What is known about one connection. What a waiting phone says is kept here too, so the popover
/// is already filled in the moment it is allowed.
struct Session {
    endpoint: String,
    host: String,
    socket: TcpStream,
    player: Arc<Player>,
    /// Shared with the reading thread, which checks it for every chunk of audio.
    approved: Arc<AtomicBool>,
    control: bool,
    format: Option<WavFormat>,
    phone_id: Option<String>,
    device_name: Option<String>,
    now: Option<NowPlaying>,
    art: Option<Arc<Art>>,
    position: Option<Position>,
    identified: bool,
    /// Set once this end has said goodbye; nothing further is read into the session.
    closing: Option<Instant>,
}

impl Session {
    fn send(&self, bytes: &[u8]) {
        // A failure is a connection that is gone, which its reading thread reports.
        let _ = (&self.socket).write_all(bytes);
    }

    fn send_status(&self, status: Status) {
        if self.control {
            self.send(&status_frame(status));
        }
    }

    /// A FIN behind whatever was sent. The reading thread waits for the phone to hang up too:
    /// closing with its audio still unread would reset the connection and could lose the status
    /// frame that says why.
    fn finish(&mut self) {
        if self.closing.is_none() {
            self.closing = Some(Instant::now() + CLOSING_GRACE);
            self.player.stop();
            let _ = self.socket.shutdown(Shutdown::Write);
        }
    }

    fn close_with(&mut self, status: Status) {
        self.send_status(status);
        self.finish();
    }
}

impl Receiver {
    pub fn new(config: Config, log: LogFn) -> Receiver {
        let log = Arc::new(log);
        let changed: Arc<OnceLock<ChangedFn>> = Arc::default();
        let analyser = Arc::new(Analyser::new());
        let hooks = Hooks {
            changed: {
                let changed = changed.clone();
                Box::new(move || {
                    if let Some(f) = changed.get() {
                        f()
                    }
                })
            },
            log: {
                let log = log.clone();
                Box::new(move |line| log(Line::Plain(line)))
            },
            analyser: Some(analyser.clone()),
        };
        Receiver(Arc::new(Core {
            state: Mutex::new(State {
                port: config.port,
                prebuffer_ms: config.prebuffer_ms,
                require_approval: config.require_approval,
                known: config.known,
                listening: false,
                discoverability: Discoverability::Registering,
                listener: 0,
                sessions: HashMap::new(),
                next_id: 0,
                live: None,
                pending: None,
                refusing: false,
            }),
            hooks: Arc::new(hooks),
            log,
            analyser,
            pending_timeout: config.pending_timeout,
            name: config.name,
            kind: config.kind,
            changed,
        }))
    }

    /// `f` is called, from any thread, whenever a `snapshot` would differ.
    pub fn on_change(&self, f: ChangedFn) {
        let _ = self.0.changed.set(f);
    }

    /// The levels the mark dances to.
    pub fn analyser(&self) -> &Analyser {
        &self.0.analyser
    }

    pub fn snapshot(&self) -> Snapshot {
        let s = self.0.lock();
        Snapshot {
            port: s.port,
            prebuffer_ms: s.prebuffer_ms,
            listening: s.listening,
            discoverability: s.discoverability,
            live: s.live.and_then(|id| s.sessions.get(&id)).map(|c| Live {
                endpoint: c.endpoint.clone(),
                device_name: c.device_name.clone(),
                format: c.format,
                control: c.control,
                audible: c.player.audible(),
                now: c.now.clone(),
                art: c.art.clone(),
                position: c.position,
            }),
            asking: s.pending.as_ref().map(|p| p.name.clone()),
            require_approval: s.require_approval,
            known: s.known.clone(),
        }
    }

    /// Binds the port and announces it; or does both again, for a new port or after a sleep.
    /// Phones already connected keep their sockets.
    pub fn listen(&self, port: u16) {
        let core = self.0.clone();
        let mut s = core.lock();
        let old = s.port;
        s.port = port;
        s.listener += 1;
        s.listening = false;
        s.discoverability = Discoverability::Registering;
        let generation = s.listener;
        drop(s);
        core.changed();
        // The old thread sits in `accept`; a connection is what wakes it.
        if generation > 1 {
            std::thread::spawn(move || {
                let to = SocketAddr::from((Ipv4Addr::LOCALHOST, old));
                let _ = TcpStream::connect_timeout(&to, Duration::from_secs(1));
            });
        }
        let core = self.0.clone();
        std::thread::spawn(move || core.listen(generation, port));
    }

    /// Applies to the next connection.
    pub fn set_prebuffer_ms(&self, ms: usize) {
        self.0.lock().prebuffer_ms = ms;
        self.0.changed();
    }

    /// Turning it off while a phone waits allows that phone.
    pub fn set_require_approval(&self, on: bool) {
        let mut s = self.0.lock();
        s.require_approval = on;
        if !on {
            if let Some(waiting) = s.pending.take() {
                self.0.adopt(&mut s, waiting.session);
            }
        }
        drop(s);
        self.0.changed();
    }

    pub fn send(&self, command: Transport) {
        self.to_live(|c| {
            self.0.say(&format!("sending {command:?}").to_lowercase());
            c.send(&transport_frame(command));
        });
    }

    /// A request: the phone stays the clock, and the position it sends back is the truth.
    pub fn seek(&self, ms: u32) {
        self.to_live(|c| c.send(&seek_frame(ms)));
    }

    fn to_live(&self, f: impl FnOnce(&Session)) {
        let s = self.0.lock();
        if let Some(c) = s.live.and_then(|id| s.sessions.get(&id)) {
            if c.control && c.closing.is_none() {
                f(c)
            }
        }
    }

    /// Answers the waiting phone, and remembers it.
    pub fn answer(&self, allow: bool) {
        let mut s = self.0.lock();
        let Some(request) = s.pending.take() else { return };
        if request.key != request.name {
            // An answer from before this phone sent an id. Left in place, it would still let a
            // stranger with only that name in under it.
            s.known.remove(&request.name);
        }
        s.known
            .insert(request.key, KnownPhone { allowed: allow, name: request.name.clone() });
        if allow {
            self.0.say(&format!("allowed {}", request.name));
            self.0.adopt(&mut s, request.session);
        } else {
            self.0.say(&format!("declined {}", request.name));
            if let Some(c) = s.sessions.get_mut(&request.session) {
                c.close_with(Status::Declined);
            }
        }
        drop(s);
        self.0.changed();
    }

    /// That phone is asked about again next time.
    pub fn forget(&self, key: &str) {
        self.0.lock().known.remove(key);
        self.0.changed();
    }

    /// The phone is told, so it neither retries nor calls it a fault.
    pub fn disconnect_phone(&self) {
        let mut s = self.0.lock();
        if let Some(c) = s.live.and_then(|id| s.sessions.get_mut(&id)) {
            self.0.say(&format!("disconnecting {} from here", c.endpoint));
            c.close_with(Status::Disconnected);
        }
    }

    /// Quitting: tells whoever is connected and withdraws the announcement.
    pub fn shut_down(&self) {
        let mut s = self.0.lock();
        s.listener += 1;
        let port = s.port;
        for c in s.sessions.values_mut() {
            c.close_with(Status::Disconnected);
        }
        drop(s);
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let _ = TcpStream::connect_timeout(&to, Duration::from_millis(200));
        // The listening thread is now sending the goodbye; process exit would cut it off.
        std::thread::sleep(Duration::from_millis(300));
    }
}

impl Core {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn say(&self, line: &str) {
        (self.log)(Line::Plain(line));
    }

    fn changed(&self) {
        (self.hooks.changed)();
    }

    // MARK: listening

    /// Runs until `generation` is retired. Retries for good: the usual causes, a port held by
    /// something about to exit or a network not up yet, all pass.
    fn listen(self: Arc<Self>, generation: u64, port: u16) {
        let retired = || self.lock().listener != generation;
        let mut delay = Duration::from_secs(1);
        while !retired() {
            let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)) {
                Ok(listener) => listener,
                Err(why) => {
                    self.say(&format!(
                        "cannot listen on {port}: {why}; trying again in {}s",
                        delay.as_secs()
                    ));
                    let until = Instant::now() + delay;
                    while Instant::now() < until && !retired() {
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    delay = (delay * 2).min(MAX_RELISTEN_DELAY);
                    continue;
                }
            };
            delay = Duration::from_secs(1);
            self.say(&format!(
                "listening on {port}, advertising \"{}\" as _noirplayer._tcp",
                self.name
            ));
            {
                let mut s = self.lock();
                if s.listener != generation {
                    return;
                }
                s.listening = true;
            }
            self.changed();
            let _advert = self.advertise(generation, port);
            for stream in listener.incoming() {
                if retired() {
                    return;
                }
                match stream {
                    Ok(stream) => self.accept(stream),
                    Err(why) => {
                        self.say(&format!("listener failed on {port}: {why}"));
                        self.lock().listening = false;
                        self.changed();
                        std::thread::sleep(Duration::from_secs(1));
                        break;
                    }
                }
            }
        }
    }

    fn advertise(self: &Arc<Self>, generation: u64, port: u16) -> Option<Advert> {
        let core = self.clone();
        let news = move |news| {
            let mut s = core.lock();
            if s.listener != generation {
                return;
            }
            let (now, line) = match news {
                News::Announced => (
                    Discoverability::Findable,
                    "advertised; phones on this network can find this PC",
                ),
                News::Unlisted => (
                    Discoverability::Unlisted,
                    "still not advertised; no phone will find this PC",
                ),
                News::Trouble(why) => return core.say(&format!("advertising: {why}")),
            };
            if s.discoverability != now {
                s.discoverability = now;
                core.say(line);
                drop(s);
                core.changed();
            }
        };
        match Advert::start(&self.name, port, self.kind, news) {
            Ok(advert) => Some(advert),
            Err(why) => {
                self.say(&format!("cannot advertise: {why}"));
                self.lock().discoverability = Discoverability::Unlisted;
                self.changed();
                None
            }
        }
    }

    fn accept(self: &Arc<Self>, stream: TcpStream) {
        let Ok(peer) = stream.peer_addr() else { return };
        let mut s = self.lock();
        if s.sessions.len() >= MAX_SESSIONS {
            if !s.refusing {
                s.refusing = true;
                self.say(&format!("{MAX_SESSIONS} connections already open; refusing more"));
            }
            return;
        }
        let _ = stream.set_nodelay(true);
        // The reading thread looks at its deadlines at least this often.
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        // Status frames are a few bytes; a peer that never reads cannot hold the lock for long.
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        // A phone that left the network without a word would otherwise be "playing" for good.
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(Duration::from_secs(30))
            .with_interval(Duration::from_secs(5));
        let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);
        let Ok(socket) = stream.try_clone() else { return };

        let id = s.next_id;
        s.next_id += 1;
        let approved = Arc::new(AtomicBool::new(false));
        let player = Player::new(s.prebuffer_ms, self.hooks.clone());
        let endpoint = peer.to_string();
        s.sessions.insert(
            id,
            Session {
                endpoint: endpoint.clone(),
                host: peer.ip().to_string(),
                socket,
                player: player.clone(),
                approved: approved.clone(),
                control: false,
                format: None,
                phone_id: None,
                device_name: None,
                now: None,
                art: None,
                position: None,
                identified: false,
                closing: None,
            },
        );
        self.say(&format!("connected: {endpoint}"));
        if !s.require_approval {
            self.adopt(&mut s, id);
        }
        drop(s);
        self.changed();

        let core = self.clone();
        let spawned = std::thread::Builder::new().name("phone".into()).spawn(move || {
            Wire {
                core: &core,
                id,
                endpoint,
                player,
                approved,
                phase: Phase::Preamble,
                buffer: Vec::new(),
                frame_bytes: 4,
                started: Instant::now(),
                header_at: None,
                notes: Notes::default(),
            }
            .run(stream);
            core.ended(id);
        });
        if spawned.is_err() {
            self.ended(id);
        }
    }

    fn ended(&self, id: u64) {
        let mut s = self.lock();
        if let Some(c) = s.sessions.remove(&id) {
            c.player.stop();
            self.say(&format!("disconnected: {}", c.endpoint));
        }
        s.refusing = false;
        if s.pending.as_ref().is_some_and(|p| p.session == id) {
            s.pending = None;
        }
        if s.live == Some(id) {
            s.live = None;
            // The next phone should not start from this one's levels.
            self.analyser.stand_down();
        }
        drop(s);
        self.changed();
    }

    // MARK: who plays

    /// Makes `id` the live phone. **The newest wins**, and the one it replaces is told, so it does
    /// not retry and the two never fight over this PC.
    fn adopt(&self, s: &mut State, id: u64) {
        if let Some(old) = s.live.filter(|&old| old != id) {
            let by = s.sessions.get(&id).map(|c| c.endpoint.clone()).unwrap_or_default();
            if let Some(c) = s.sessions.get_mut(&old) {
                self.say(&format!("closing {}: replaced by {by}", c.endpoint));
                c.close_with(Status::Disconnected);
            }
            self.analyser.stand_down();
        }
        let Some(c) = s.sessions.get_mut(&id) else { return };
        s.live = Some(id);
        c.approved.store(true, Ordering::Release);
        if let Some(format) = c.format {
            // It was waiting, and has been told so.
            c.send_status(Status::Approved);
            self.play(c, format);
        }
    }

    fn play(&self, c: &Session, format: WavFormat) {
        c.player.start(format);
        self.say(&format!("playing {format}"));
    }

    /// Settles who a phone is, once: the first of its name arriving or the grace running out.
    ///
    /// Keyed by its id when it sent one. A name is only the phone's model by default, so an Allow
    /// kept against it would let in every stranger with the same phone.
    fn identify(&self, s: &mut State, id: u64) {
        let State { sessions, known, pending, live, require_approval, .. } = s;
        let Some(c) = sessions.get_mut(&id) else { return };
        if c.identified || c.closing.is_some() {
            return;
        }
        c.identified = true;
        let name = c.device_name.clone().unwrap_or_else(|| c.host.clone());
        let key = c.phone_id.as_ref().map_or_else(|| name.clone(), |id| format!("id:{id}"));
        if !*require_approval || *live == Some(id) {
            return;
        }
        match known.get(&key).map(|k| k.allowed) {
            Some(true) => self.adopt(s, id),
            Some(false) => {
                self.say(&format!("{name} is blocked; closing"));
                c.close_with(Status::Declined);
            }
            None if pending.is_some() => {
                self.say(&format!("{name} is asking while another phone already is; closing it"));
                c.close_with(Status::Disconnected);
            }
            None => {
                self.say(&format!("{name} wants to play here: waiting for Allow or Deny"));
                *pending = Some(Pending {
                    session: id,
                    key,
                    name,
                    expires: Instant::now() + self.pending_timeout,
                });
            }
        }
    }
}

// MARK: - one connection's bytes

enum Phase {
    Preamble,
    /// Our preamble is out: a phone that speaks CONTROL answers with its own, an older one goes
    /// straight to the header.
    Confirm,
    Header,
    /// Raw audio for as long as it lasts.
    Raw,
    Framed,
}

/// The reading thread's half of a session.
struct Wire<'a> {
    core: &'a Core,
    id: u64,
    endpoint: String,
    player: Arc<Player>,
    approved: Arc<AtomicBool>,
    phase: Phase,
    buffer: Vec<u8>,
    frame_bytes: usize,
    started: Instant,
    header_at: Option<Instant>,
    notes: Notes,
}

/// Why a connection is being dropped, for the log.
type Refusal = String;

impl Wire<'_> {
    fn run(mut self, mut stream: TcpStream) {
        let mut chunk = vec![0u8; 65536];
        loop {
            let closing = self.session(|c| c.closing).flatten();
            if closing.is_some_and(|until| Instant::now() >= until) {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(_) if closing.is_some() => {}
                Ok(n) => {
                    if let Err(why) = self.feed(&chunk[..n]) {
                        self.drop_it(&why);
                    }
                }
                Err(e) => match e.kind() {
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted => {}
                    _ => break,
                },
            }
            self.check_deadlines();
        }
        self.notes.flush(self.core);
    }

    /// The session, under the lock; `None` once it has ended.
    fn session<T>(&self, f: impl FnOnce(&mut Session) -> T) -> Option<T> {
        self.core.lock().sessions.get_mut(&self.id).map(f)
    }

    /// Records something the phone said and tells the UI.
    fn update(&self, f: impl FnOnce(&mut Session)) {
        self.session(f);
        self.core.changed();
    }

    fn drop_it(&self, why: &str) {
        self.core.say(&format!("{why}; dropping {}", self.endpoint));
        self.session(Session::finish);
    }

    fn check_deadlines(&mut self) {
        match self.header_at {
            None if self.started.elapsed() >= HANDSHAKE_DEADLINE
                && self.session(|c| c.closing.is_none()) == Some(true) =>
            {
                self.drop_it(&format!(
                    "no WAV header {}s after connecting",
                    HANDSHAKE_DEADLINE.as_secs()
                ));
            }
            Some(at) if at.elapsed() >= IDENTITY_GRACE => {
                let mut s = self.core.lock();
                if s.sessions.get(&self.id).is_some_and(|c| !c.identified) {
                    self.core.identify(&mut s, self.id);
                    drop(s);
                    self.core.changed();
                }
            }
            _ => {}
        }
        // There is one slot, and a request nobody answers would keep every other phone out.
        let mut s = self.core.lock();
        let expired = s
            .pending
            .take_if(|p| p.session == self.id && Instant::now() >= p.expires);
        if let Some(request) = expired {
            self.core.say(&format!(
                "{} was not answered in {}s; closing it",
                request.name,
                self.core.pending_timeout.as_secs()
            ));
            if let Some(c) = s.sessions.get_mut(&self.id) {
                c.close_with(Status::Disconnected);
            }
            drop(s);
            self.core.changed();
        }
    }

    fn feed(&mut self, data: &[u8]) -> Result<(), Refusal> {
        if let (Phase::Raw, true) = (&self.phase, self.buffer.is_empty()) {
            self.raw(data);
            return Ok(());
        }
        self.buffer.extend_from_slice(data);

        if let Phase::Preamble = self.phase {
            match self.buffer.get(..4) {
                None => return Ok(()),
                Some(b"NOIR") => {
                    if self.buffer.len() < 8 {
                        return Ok(());
                    }
                    let version = self.buffer[4];
                    if version == 0 || version > PROTOCOL_VERSION {
                        return Err(format!(
                            "sender speaks protocol {version}, this build tops out at \
                             {PROTOCOL_VERSION}: update the receiver"
                        ));
                    }
                    self.session(|c| c.send(&preamble()));
                    self.buffer.drain(..8);
                    self.phase = Phase::Confirm;
                }
                // A sender from before the preamble: these bytes are already the header.
                Some(b"RIFF") => self.phase = Phase::Header,
                Some(_) => return Err("neither NOIR preamble nor RIFF header".into()),
            }
        }

        if let Phase::Confirm = self.phase {
            match self.buffer.get(..4) {
                None => return Ok(()),
                Some(b"NOIR") => {
                    if self.buffer.len() < 8 {
                        return Ok(());
                    }
                    let control = self.buffer[5] & CAP_CONTROL != 0;
                    self.buffer.drain(..8);
                    self.update(|c| c.control = control);
                    self.core.say(if control {
                        "control channel up"
                    } else {
                        "sender declined the control channel"
                    });
                }
                Some(_) => {}
            }
            self.phase = Phase::Header;
        }

        if let Phase::Header = self.phase {
            let Some(header) = self.buffer.get(..WavFormat::HEADER_BYTES) else { return Ok(()) };
            let format = WavFormat::parse(header).ok_or("not a PCM WAV stream")?;
            self.buffer.drain(..WavFormat::HEADER_BYTES);
            self.frame_bytes = format.frame_bytes();
            self.header_at = Some(Instant::now());
            let framed = self.begin(format);
            self.phase = if framed { Phase::Framed } else { Phase::Raw };
        }

        match self.phase {
            Phase::Raw => {
                let data = std::mem::take(&mut self.buffer);
                self.raw(&data);
                Ok(())
            }
            Phase::Framed => self.frames(),
            _ => Ok(()),
        }
    }

    /// The header is in: play, or say that someone still has to allow it. Returns whether the
    /// stream is framed.
    fn begin(&self, format: WavFormat) -> bool {
        let mut s = self.core.lock();
        let Some(c) = s.sessions.get_mut(&self.id) else { return false };
        c.format = Some(format);
        let control = c.control;
        if c.approved.load(Ordering::Acquire) {
            self.core.play(c, format);
        } else {
            c.send_status(Status::Pending);
            self.core.say(&format!("holding {format} from {} until allowed", self.endpoint));
        }
        // A raw phone never says who it is, so its address is the answer now.
        if !control {
            self.core.identify(&mut s, self.id);
        }
        drop(s);
        self.core.changed();
        control
    }

    /// Unframed audio. A read can end inside a sample, so the remainder waits in `buffer` for the
    /// next one, *before* asking whether it may play: audio dropped while a phone waits still has
    /// to be dropped in whole frames, or everything after the Allow is noise.
    fn raw(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
        let whole = self.buffer.len() - self.buffer.len() % self.frame_bytes;
        self.audio(&self.buffer[..whole]);
        self.buffer.drain(..whole);
    }

    fn audio(&self, bytes: &[u8]) {
        if self.approved.load(Ordering::Acquire) {
            self.player.enqueue(bytes);
        }
    }

    fn frames(&mut self) -> Result<(), Refusal> {
        // One compaction per read, not per frame: a read of empty frames is thousands of them.
        let buffer = std::mem::take(&mut self.buffer);
        let mut at = 0;
        loop {
            let mut r = Reader::new(&buffer[at..]);
            let (Some(kind), Some(length)) = (r.u8(), r.u32()) else { break };
            let length = length as usize;
            if length > MAX_FRAME_BYTES {
                return Err(format!("frame claims {length} bytes: stream desynced"));
            }
            let Some(payload) = r.bytes(length) else { break };
            self.handle(kind, payload);
            at += 5 + length;
        }
        self.buffer = buffer[at..].to_vec();
        Ok(())
    }

    fn handle(&mut self, kind: u8, payload: &[u8]) {
        match kind {
            uplink::AUDIO => self.audio(payload),
            uplink::FLUSH => {
                self.player.flush();
                self.note("flush");
            }
            uplink::VOLUME => {
                let Some(&percent) = payload.first() else { return };
                let percent = percent.min(100);
                self.player.set_volume(percent as f32 / 100.0);
                self.note(&format!("volume {percent}%"));
            }
            uplink::NOW_PLAYING => {
                let Some(now) = NowPlaying::parse(payload) else {
                    self.note(&format!("malformed nowPlaying frame ({} bytes)", payload.len()));
                    return;
                };
                let album = now.album_line();
                let album = if album.is_empty() { album } else { format!(" — {album}") };
                let state = if now.playing { "playing" } else { "paused" };
                let line =
                    format!("now playing: {} — {}{album} [{state}]", now.title, now.artist);
                self.notes.add(self.core, Line::Listening(&line));
                // Before approval too: once allowed, it starts paused or playing to match.
                self.player.set_phone_playing(now.playing);
                self.update(|c| c.now = Some(now));
            }
            uplink::ARTWORK => {
                self.note(&format!("artwork {} bytes", payload.len()));
                // Empty means this track has none.
                let art = (!payload.is_empty()).then(|| Art::decode(payload));
                if let Some(None) = art {
                    self.note("unreadable artwork; showing none");
                }
                self.update(|c| c.art = art.flatten().map(Arc::new));
            }
            uplink::PHONE_ID => match parse_phone_id(payload) {
                Some(phone) => {
                    self.session(|c| c.phone_id = Some(phone));
                }
                None => self.note(&format!("malformed phoneId frame ({} bytes)", payload.len())),
            },
            uplink::DEVICE_NAME => {
                let Some(name) = parse_device_name(payload) else { return };
                self.note(&format!("device: {name}"));
                let mut s = self.core.lock();
                if let Some(c) = s.sessions.get_mut(&self.id) {
                    c.device_name = Some(name);
                }
                self.core.identify(&mut s, self.id);
                drop(s);
                self.core.changed();
            }
            uplink::POSITION => {
                let Some(position) = Position::parse(payload) else {
                    self.note(&format!("malformed position frame ({} bytes)", payload.len()));
                    return;
                };
                self.note(&format!(
                    "position {}/{}ms",
                    position.position_ms, position.duration_ms
                ));
                self.update(|c| c.position = Some(position));
            }
            // A newer phone's. The length prefix is what makes skipping it safe.
            _ => self.note(&format!("unknown frame type {kind} ({} bytes); ignoring", payload.len())),
        }
    }

    fn note(&mut self, line: &str) {
        self.notes.add(self.core, Line::Plain(line));
    }
}

/// Per-frame log lines, at most `NOTE_BUDGET` a second: anything on the network could otherwise
/// write thousands per read.
#[derive(Default)]
struct Notes {
    window: Option<Instant>,
    written: usize,
    suppressed: usize,
}

impl Notes {
    fn add(&mut self, core: &Core, line: Line) {
        if self.window.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.flush(core);
            self.window = Some(Instant::now());
            self.written = 0;
        }
        if self.written < NOTE_BUDGET {
            self.written += 1;
            (core.log)(line);
        } else {
            self.suppressed += 1;
        }
    }

    fn flush(&mut self, core: &Core) {
        if self.suppressed > 0 {
            core.say(&format!("({} frame log lines suppressed)", self.suppressed));
            self.suppressed = 0;
        }
    }
}
