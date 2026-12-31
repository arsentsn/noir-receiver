//! Allow, Deny and what is remembered: the half `protocol-test.py` cannot reach, because the CLI
//! never answers. Each test is a real receiver on a port of its own and a phone made of a socket.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use noir_receiver::output::Device;
use noir_receiver::protocol::WavFormat;
use noir_receiver::receiver::{Config, KnownPhone, Receiver, Snapshot};

fn receiver(port: u16, known: &[(&str, bool)]) -> Receiver {
    let known: BTreeMap<_, _> = known
        .iter()
        .map(|(key, allowed)| (key.to_string(), KnownPhone { allowed: *allowed, name: "Old".into() }))
        .collect();
    let r = Receiver::new(
        Config {
            port,
            prebuffer_ms: 200,
            require_approval: true,
            known,
            pending_timeout: Duration::from_secs(60),
            name: "Pairing test".into(),
            kind: "desktop",
        },
        Box::new(|_| {}),
    );
    r.listen(port);
    until(&r, |s| s.listening);
    r
}

#[track_caller]
fn until(r: &Receiver, f: impl Fn(&Snapshot) -> bool) -> Snapshot {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let s = r.snapshot();
        if f(&s) {
            return s;
        }
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    [&[kind][..], &(payload.len() as u32).to_le_bytes(), payload].concat()
}

/// A phone up to its name, with an id unless `id` is 0. `control` off is a phone from before frames.
fn phone(port: u16, id: u8, control: bool) -> TcpStream {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(b"NOIR\x01\0\0\0").unwrap();
    s.read_exact(&mut [0; 8]).unwrap();
    if control {
        s.write_all(b"NOIR\x01\x01\0\0").unwrap();
    }
    let mut wav = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    wav.extend(44100u32.to_le_bytes());
    wav.extend(176400u32.to_le_bytes());
    wav.extend(b"\x04\0\x10\0data\xff\xff\xff\xff");
    s.write_all(&wav).unwrap();
    if control {
        if id != 0 {
            s.write_all(&frame(8, &[id; 16])).unwrap();
        }
        s.write_all(&frame(6, b"Sam's Galaxy")).unwrap();
        s.write_all(&frame(4, b"\x01\x01\0A\x01\0B\0\0")).unwrap();
    }
    s
}

fn status(s: &mut TcpStream) -> u8 {
    let mut f = [0; 6];
    s.read_exact(&mut f).unwrap();
    assert_eq!(f[..5], [3, 1, 0, 0, 0]);
    f[5]
}

fn ends(s: &mut TcpStream) -> bool {
    s.read(&mut [0; 16]).unwrap() == 0
}

#[test]
fn allow_plays_and_is_remembered() {
    let r = receiver(40571, &[("Sam's Galaxy", true)]);
    let mut s = phone(40571, 7, true);
    assert_eq!(status(&mut s), 1, "pending");
    // The name was allowed before ids: a phone that sends an id is asked about all the same.
    let waiting = until(&r, |s| s.asking.is_some());
    assert_eq!(waiting.asking.as_deref(), Some("Sam's Galaxy"));
    assert!(waiting.live.is_none());
    std::thread::sleep(Duration::from_millis(50));
    r.answer(true);
    assert_eq!(status(&mut s), 2, "approved");
    let live = until(&r, |s| s.live.as_ref().is_some_and(|l| l.now.is_some())).live.unwrap();
    assert_eq!(live.now.unwrap().title, "A", "what it said while waiting is kept");
    let known = r.snapshot().known;
    assert_eq!(known.keys().collect::<Vec<_>>(), [&format!("id:{}", "07".repeat(16))]);

    // Audio plays, and the same phone is not asked about again.
    s.write_all(&frame(1, &[0; 88200])).unwrap();
    // GitHub's Windows machines have no output device, so nothing is ever audible on one. Any other
    // reason the device will not open is a failure.
    match Device::open(WavFormat { rate: 44100, channels: 2 }) {
        Ok(_) => drop(until(&r, |s| s.live.as_ref().is_some_and(|l| l.audible))),
        Err(why) => assert!(why.to_string().contains("0x80070490"), "{why}"),
    }
    drop(s);
    until(&r, |s| s.live.is_none());
    let _again = phone(40571, 7, true);
    until(&r, |s| s.live.is_some() && s.asking.is_none());
}

#[test]
fn deny_closes_and_blocks() {
    let r = receiver(40572, &[]);
    let mut s = phone(40572, 7, true);
    assert_eq!(status(&mut s), 1);
    until(&r, |s| s.asking.is_some());
    r.answer(false);
    assert_eq!(status(&mut s), 0, "declined");
    assert!(ends(&mut s));

    // Its retries are closed without a prompt.
    let mut again = phone(40572, 7, true);
    assert_eq!((status(&mut again), status(&mut again)), (1, 0));
    assert!(ends(&mut again));
    assert!(r.snapshot().asking.is_none());

    // Another phone of the same name is a stranger; forgetting one asks about it again.
    let twin = phone(40572, 8, true);
    until(&r, |s| s.asking.is_some());
    drop(twin);
    until(&r, |s| s.asking.is_none());
    r.forget(&format!("id:{}", "07".repeat(16)));
    let _back = phone(40572, 7, true);
    until(&r, |s| s.asking.is_some());
}

#[test]
fn a_second_stranger_is_closed_and_disconnect_is_told() {
    let r = receiver(40573, &[]);
    let mut first = phone(40573, 1, true);
    assert_eq!(status(&mut first), 1);
    until(&r, |s| s.asking.is_some());
    let mut second = phone(40573, 2, true);
    assert_eq!((status(&mut second), status(&mut second)), (1, 3));
    assert!(ends(&mut second));
    // Turning the question off allows whoever is waiting.
    r.set_require_approval(false);
    assert_eq!(status(&mut first), 2);
    r.disconnect_phone();
    assert_eq!(status(&mut first), 3);
    assert!(ends(&mut first));
}

#[test]
fn an_old_phone_is_known_by_address() {
    let r = receiver(40574, &[("127.0.0.1", true)]);
    let _s = phone(40574, 0, false);
    assert!(!until(&r, |s| s.live.is_some()).live.unwrap().control);
}

#[test]
fn the_port_can_move() {
    let r = receiver(40575, &[]);
    let _before = phone(40575, 1, true);
    until(&r, |s| s.asking.is_some());
    r.listen(40576);
    until(&r, |s| s.listening && s.port == 40576);
    assert!(r.snapshot().asking.is_some(), "a connected phone keeps its socket");
    std::thread::sleep(Duration::from_millis(700));
    assert!(TcpStream::connect(("127.0.0.1", 40575)).is_err(), "the old port is let go");
    r.listen(40575);
    until(&r, |s| s.listening && s.port == 40575);
}
