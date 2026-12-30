//! Being found: the `_noirplayer._tcp` record a phone browses for.
//!
//! IPv4 only, like the listener. Each network adapter announces only its own address, so a PC full
//! of virtual switches (Hyper-V, WSL) does not send the phone to one of those.

use std::time::{Duration, Instant};

use mdns_sd::{DaemonEvent, IfKind, ServiceDaemon, ServiceInfo, UnregisterStatus};

use crate::protocol::PROTOCOL_VERSION;

const SERVICE: &str = "_noirplayer._tcp.local.";
/// How long "bound but not announced" may look normal. A second or two is usual; crying wolf
/// sends someone to debug a network that is fine.
const GRACE: Duration = Duration::from_secs(15);

pub enum News {
    Announced,
    /// The responder could not do something. Often passing: an adapter that went away.
    Trouble(String),
    /// Still not announced after the grace period: phones cannot see this PC.
    Unlisted,
}

pub struct Advert {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Advert {
    /// `news` is called from a thread that ends with the advert.
    pub fn start(
        name: &str,
        port: u16,
        kind: &str,
        news: impl Fn(News) + Send + 'static,
    ) -> Result<Advert, mdns_sd::Error> {
        let daemon = ServiceDaemon::new()?;
        daemon.disable_interface(vec![IfKind::IPv6, IfKind::LoopbackV4])?;
        let events = daemon.monitor()?;

        // A host name of our own: Windows answers for `<computer>.local` itself, and two
        // responders with one name is a conflict each would try to win.
        let label: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' })
            .take(40)
            .collect();
        let host = format!("noir-receiver-{label}.local.");
        // `v` is the protocol version and `kind` the icon the phone draws. The record must never
        // be empty: Android's NsdService throws on every resolve of one that is.
        let version = PROTOCOL_VERSION.to_string();
        let info = ServiceInfo::new(
            SERVICE,
            name,
            &host,
            "",
            port,
            &[("v", version.as_str()), ("kind", kind)][..],
        )?
        .enable_addr_auto();
        let fullname = info.get_fullname().to_string();
        daemon.register(info)?;

        std::thread::spawn(move || {
            let deadline = Instant::now() + GRACE;
            let mut waiting = true;
            loop {
                let event = if waiting {
                    match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                        Ok(event) => event,
                        Err(_) if Instant::now() >= deadline => {
                            waiting = false;
                            news(News::Unlisted);
                            continue;
                        }
                        Err(_) => return,
                    }
                } else {
                    match events.recv() {
                        Ok(event) => event,
                        Err(_) => return,
                    }
                };
                match event {
                    DaemonEvent::Announce(..) => {
                        waiting = false;
                        news(News::Announced);
                    }
                    DaemonEvent::Error(why) => news(News::Trouble(why.to_string())),
                    _ => {}
                }
            }
        });
        Ok(Advert { daemon, fullname })
    }
}

impl Drop for Advert {
    /// Says goodbye, so the phone's picker drops this PC at once instead of on a timeout.
    fn drop(&mut self) {
        if let Ok(done) = self.daemon.unregister(&self.fullname) {
            let _: Result<UnregisterStatus, _> = done.recv_timeout(Duration::from_millis(500));
        }
        let _ = self.daemon.shutdown();
    }
}
