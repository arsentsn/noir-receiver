//! Noir Receiver for Windows: the core the tray app and the CLI share. It builds on any system,
//! so most of it is tested without a PC; what only Windows has is in `output.rs` and `app/`.

mod advert;
mod art;
pub mod eq;
pub mod mark;
pub mod output;
mod player;
pub mod protocol;
pub mod receiver;
pub mod system;

#[cfg(windows)]
pub mod app;
