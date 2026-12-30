//! The core with no window, for development and `../protocol-test.py`:
//!   noir-receiver-cli [port]                  plays whatever connects
//!   noir-receiver-cli [port] --ask            asks before a new phone plays, and never answers
//!   noir-receiver-cli ... --pending-timeout S how long an unanswered request waits (default 60)
//!   noir-receiver-cli --version
//! Logs to stderr, song titles included. The same arguments as the Mac's `noir-receiver`.

use std::collections::BTreeMap;
use std::time::Duration;

use noir_receiver::protocol::DEFAULT_PORT;
use noir_receiver::receiver::{Config, Line, Receiver, DEFAULT_PREBUFFER_MS, VERSION};
use noir_receiver::system;

fn main() {
    let mut port = DEFAULT_PORT;
    let mut ask = false;
    let mut pending = 60.0;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" | "-v" => return println!("noir-receiver {VERSION}"),
            "--ask" => ask = true,
            "--pending-timeout" => match args.next().and_then(|s| s.parse().ok()) {
                Some(seconds) if (0.001..1e6).contains(&seconds) => pending = seconds,
                _ => return fail("--pending-timeout needs a number of seconds"),
            },
            other => match other.parse() {
                Ok(p) if p > 0 => port = p,
                _ => return fail(&format!("not a port or an option: {other}")),
            },
        }
    }
    let config = Config {
        port,
        prebuffer_ms: DEFAULT_PREBUFFER_MS,
        require_approval: ask,
        known: BTreeMap::new(),
        pending_timeout: Duration::from_secs_f64(pending),
        name: system::computer_name(),
        kind: system::kind(),
    };
    let receiver = Receiver::new(
        config,
        Box::new(|line| match line {
            Line::Plain(text) | Line::Listening(text) => eprintln!("{text}"),
        }),
    );
    receiver.listen(port);
    loop {
        std::thread::park();
    }
}

fn fail(why: &str) {
    eprintln!("{why}");
    std::process::exit(2);
}
