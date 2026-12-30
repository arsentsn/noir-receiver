//! What is remembered between launches, in the registry under HKCU, and starting at sign-in.

use std::collections::BTreeMap;

use windows::core::{Result, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::*;

use crate::protocol::DEFAULT_PORT;
use crate::receiver::{KnownPhone, DEFAULT_PREBUFFER_MS};

const HOME: &str = "Software\\Noir Receiver";
const PHONES: &str = "Software\\Noir Receiver\\Phones";
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Where Task Manager and Settings keep a startup app switched off.
const RUN_APPROVED: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const NAME: &str = "Noir Receiver";

pub const BUFFER_RANGE: (usize, usize) = (50, 750);

/// What the mark does, least motion first: the order the settings draw it in.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Still,
    Loop,
    Audio,
}

impl Motion {
    pub const ALL: [Motion; 3] = [Motion::Still, Motion::Loop, Motion::Audio];
}

pub struct Prefs {
    pub port: u16,
    pub prebuffer_ms: usize,
    pub require_approval: bool,
    pub motion: Motion,
    pub phones: BTreeMap<String, KnownPhone>,
}

impl Prefs {
    pub fn load() -> Self {
        let number = |name| read_u32(HOME, name);
        Prefs {
            port: number("Port")
                .and_then(|p| u16::try_from(p).ok())
                .filter(|&p| p > 0)
                .unwrap_or(DEFAULT_PORT),
            prebuffer_ms: number("BufferMs")
                .map_or(DEFAULT_PREBUFFER_MS, |ms| ms as usize)
                .clamp(BUFFER_RANGE.0, BUFFER_RANGE.1),
            require_approval: number("AskFirst") != Some(0),
            motion: number("Motion")
                .and_then(|m| Motion::ALL.get(m as usize).copied())
                .unwrap_or(Motion::Audio),
            phones: values(PHONES)
                .into_iter()
                .filter_map(|key| {
                    let answer = read_string(PHONES, &key)?;
                    let name = answer.get(1..)?.to_string();
                    Some((key, KnownPhone { allowed: answer.starts_with('1'), name }))
                })
                .collect(),
        }
    }

    pub fn save_port(port: u16) {
        write_u32("Port", port as u32);
    }

    pub fn save_prebuffer_ms(ms: usize) {
        write_u32("BufferMs", ms as u32);
    }

    pub fn save_require_approval(on: bool) {
        write_u32("AskFirst", on as u32);
    }

    pub fn save_motion(motion: Motion) {
        write_u32("Motion", motion as u32);
    }

    /// Writes what differs from what was last loaded or saved.
    pub fn save_phones(&mut self, phones: &BTreeMap<String, KnownPhone>) {
        if *phones == self.phones {
            return;
        }
        for key in self.phones.keys().filter(|k| !phones.contains_key(*k)) {
            delete(PHONES, key);
        }
        for (key, phone) in phones {
            if self.phones.get(key) != Some(phone) {
                let answer = format!("{}{}", phone.allowed as u8, phone.name);
                let _ = write_string(PHONES, key, &answer);
            }
        }
        self.phones = phones.clone();
    }
}

// MARK: - start at sign-in

fn command() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --background", exe.display()))
}

pub fn starts_at_login() -> bool {
    // The first byte is odd for an app switched off in Task Manager.
    let off = read_bytes(RUN_APPROVED, NAME).is_some_and(|b| b.first().is_some_and(|b| b & 1 == 1));
    read_string(RUN, NAME).is_some() && !off
}

pub fn set_start_at_login(on: bool) {
    delete(RUN_APPROVED, NAME);
    match command() {
        Some(command) if on => drop(write_string(RUN, NAME, &command)),
        _ => delete(RUN, NAME),
    }
}

/// The app may have been moved since it was switched on.
pub fn refresh_start_at_login() {
    if let (Some(stored), Some(command)) = (read_string(RUN, NAME), command()) {
        if stored != command {
            let _ = write_string(RUN, NAME, &command);
        }
    }
}

/// Whether apps, and the taskbar, are set to dark.
pub fn dark() -> (bool, bool) {
    const THEMES: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
    let dark = |name| read_u32(THEMES, name) == Some(0);
    // Without the value, Windows 10's own defaults: light apps on a dark taskbar.
    let taskbar = read_u32(THEMES, "SystemUsesLightTheme").is_none_or(|light| light == 0);
    (dark("AppsUseLightTheme"), taskbar)
}

// MARK: - the registry

fn ok(e: WIN32_ERROR) -> Result<()> {
    e.ok()
}

fn read_bytes(key: &str, name: &str) -> Option<Vec<u8>> {
    read(key, name, RRF_RT_REG_BINARY)
}

fn read(key: &str, name: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut size = 0u32;
    unsafe {
        let get = |data: Option<*mut core::ffi::c_void>, size: &mut u32| {
            RegGetValueW(HKEY_CURRENT_USER, &key, &name, kind, None, data, Some(size))
        };
        ok(get(None, &mut size)).ok()?;
        let mut data = vec![0u8; size as usize];
        ok(get(Some(data.as_mut_ptr() as *mut _), &mut size)).ok()?;
        data.truncate(size as usize);
        Some(data)
    }
}

fn read_u32(key: &str, name: &str) -> Option<u32> {
    read(key, name, RRF_RT_REG_DWORD)?.try_into().ok().map(u32::from_le_bytes)
}

fn read_string(key: &str, name: &str) -> Option<String> {
    let bytes = read(key, name, RRF_RT_REG_SZ)?;
    let wide: Vec<u16> = bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
    Some(String::from_utf16_lossy(&wide).trim_end_matches('\0').to_string())
}

fn write(key: &str, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) -> Result<()> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    unsafe {
        ok(RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            kind.0,
            Some(data.as_ptr() as *const _),
            data.len() as u32,
        ))
    }
}

fn write_u32(name: &str, value: u32) {
    let _ = write(HOME, name, REG_DWORD, &value.to_le_bytes());
}

fn write_string(key: &str, name: &str, value: &str) -> Result<()> {
    let data: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    write(key, name, REG_SZ, &data)
}

fn delete(key: &str, name: &str) {
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name));
    }
}

/// The names of the values in `key`.
fn values(key: &str) -> Vec<String> {
    let mut names = Vec::new();
    unsafe {
        let mut open = HKEY::default();
        let key = HSTRING::from(key);
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), None, KEY_READ, &mut open)
            != ERROR_SUCCESS
        {
            return names;
        }
        for index in 0.. {
            let mut name = [0u16; 512];
            let mut length = name.len() as u32;
            let to = Some(PWSTR(name.as_mut_ptr()));
            if RegEnumValueW(open, index, to, &mut length, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&name[..length as usize]));
        }
        let _ = RegCloseKey(open);
    }
    names
}
