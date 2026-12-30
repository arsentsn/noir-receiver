//! The tray app. `--background` is how Windows starts it at sign-in: no popover.
#![windows_subsystem = "windows"]

#[cfg(windows)]
fn main() {
    noir_receiver::app::run();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The tray app is for Windows. Here, build noir-receiver-cli.");
    std::process::exit(1);
}
