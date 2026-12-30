//! The icon by the clock.

use windows::core::{w, Result, BOOL};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::eq::Levels;
use crate::mark;

const ID: u32 = 1;

pub struct Tray {
    window: HWND,
    message: u32,
    tip: String,
    icon: HICON,
    /// White on a dark taskbar, black on a light one.
    pub ink: u8,
}

impl Tray {
    /// `message` is what clicks arrive as, at `window`.
    pub fn new(window: HWND, message: u32) -> Self {
        Tray { window, message, tip: String::new(), icon: HICON::default(), ink: 255 }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
            uCallbackMessage: self.message,
            hIcon: self.icon,
            ..Default::default()
        };
        // Cut by characters, so never inside a surrogate pair.
        let mut at = 0;
        for c in self.tip.chars() {
            if at + c.len_utf16() >= data.szTip.len() {
                break;
            }
            at += c.encode_utf16(&mut data.szTip[at..]).len();
        }
        data
    }

    /// Puts the icon up: at start, and again whenever Explorer restarts.
    pub fn add(&self) {
        let mut data = self.data();
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &data);
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
    }

    pub fn remove(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
        }
    }

    pub fn set_tip(&mut self, tip: String) {
        if tip != self.tip {
            self.tip = tip;
            self.show();
        }
    }

    pub fn draw(&mut self, levels: &Levels, blend: f32, connected: bool) {
        let side = unsafe {
            let taskbar = FindWindowW(w!("Shell_TrayWnd"), None).unwrap_or(self.window);
            GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForWindow(taskbar).max(96)).max(16) as usize
        };
        if let Ok(icon) = icon(&mark::render(side, levels, blend, connected, self.ink), side) {
            let old = std::mem::replace(&mut self.icon, icon);
            self.show();
            if !old.is_invalid() {
                unsafe {
                    let _ = DestroyIcon(old);
                }
            }
        }
    }

    fn show(&self) {
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &self.data());
        }
    }

    /// Where the icon is, or the mouse when Windows will not say.
    pub fn place(&self) -> RECT {
        let which = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.window,
            uID: ID,
            ..Default::default()
        };
        unsafe {
            Shell_NotifyIconGetRect(&which).unwrap_or_else(|_| {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                RECT { left: p.x, top: p.y, right: p.x, bottom: p.y }
            })
        }
    }
}

fn icon(pixels: &[u8], side: usize) -> Result<HICON> {
    unsafe {
        let side = side as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: -side, // top row first
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let colour = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u8, pixels.len());
        // Unused where there is alpha, but required.
        let mask = CreateBitmap(side, side, 1, 1, None);
        let icon = CreateIconIndirect(&ICONINFO {
            fIcon: BOOL::from(true),
            hbmMask: mask,
            hbmColor: colour,
            ..Default::default()
        });
        let _ = DeleteObject(colour.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
