//! A window drawn by one of the `views`: its size follows its content, its scale the monitor.

use windows::core::{Result, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::canvas::{Canvas, Graphics, Rect};
use super::ui::{Input, Key, Memory, Theme, Ui};

pub struct Surface {
    pub hwnd: HWND,
    canvas: Option<Canvas>,
    memory: Memory,
    width: f32,
    padding: f32,
    /// The content's height in DIPs, as of the last run.
    height: f32,
    scale: f32,
    /// How far down a window taller than its screen is scrolled.
    scroll: f32,
    /// Windows 11 rounds and outlines a popup itself; on 10 the outline is drawn here.
    framed: bool,
}

impl Surface {
    pub fn new(
        class: PCWSTR,
        title: PCWSTR,
        style: WINDOW_STYLE,
        ex: WINDOW_EX_STYLE,
        width: f32,
        padding: f32,
    ) -> Result<Self> {
        unsafe {
            let module = GetModuleHandleW(None)?;
            let hwnd = CreateWindowExW(
                ex, class, title, style, 0, 0, 10, 10, None, None, Some(module.into()), None,
            )?;
            let round = DWMWCP_ROUND;
            let framed = style.contains(WS_POPUP)
                && DwmSetWindowAttribute(
                    hwnd,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    &round as *const _ as *const _,
                    4,
                )
                .is_err();
            let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
            Ok(Surface {
                hwnd,
                canvas: None,
                memory: Memory::default(),
                width,
                padding,
                height: 100.0,
                scale,
                scroll: 0.0,
                framed,
            })
        }
    }

    pub fn visible(&self) -> bool {
        unsafe { IsWindowVisible(self.hwnd).as_bool() }
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.memory = Memory::default();
    }

    pub fn set_dark(&self, dark: bool) {
        let dark = windows::core::BOOL::from(dark);
        unsafe {
            let value = &dark as *const _ as *const _;
            let _ = DwmSetWindowAttribute(self.hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, value, 4);
        }
    }

    pub fn set_scale(&mut self, dpi: u32) {
        let scale = dpi.max(96) as f32 / 96.0;
        if scale != self.scale {
            self.scale = scale;
            self.canvas = None;
        }
    }

    /// The outer size the content wants, no taller than `most`, in pixels.
    pub fn wanted(&self, most: i32) -> (i32, i32) {
        let mut r = RECT {
            right: (self.width * self.scale).round() as i32,
            bottom: (self.height * self.scale).ceil() as i32,
            ..Default::default()
        };
        unsafe {
            let style = WINDOW_STYLE(GetWindowLongW(self.hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32);
            let dpi = (self.scale * 96.0) as u32;
            let _ = AdjustWindowRectExForDpi(&mut r, style, false, ex, dpi);
        }
        (r.right - r.left, (r.bottom - r.top).min(most))
    }

    /// Runs `content` and draws it, then once more when its height has changed. Returns whether it
    /// has, so a window that hangs off the taskbar can be placed again.
    pub fn run(
        &mut self,
        g: &Graphics,
        theme: Theme,
        input: Input,
        mut content: impl FnMut(&mut Ui),
    ) -> bool {
        let changed = self.pass(g, theme, input, &mut content);
        if changed && !self.popup() {
            self.fit();
        }
        changed
    }

    fn popup(&self) -> bool {
        unsafe { WINDOW_STYLE(GetWindowLongW(self.hwnd, GWL_STYLE) as u32).contains(WS_POPUP) }
    }

    /// Resizes in place to the content, within the monitor.
    fn fit(&self) {
        let area = work_area(self.hwnd);
        let (w, h) = self.wanted(area.bottom - area.top);
        unsafe {
            let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.hwnd, None, 0, 0, w, h, flags);
        }
    }

    fn pass(
        &mut self,
        g: &Graphics,
        theme: Theme,
        input: Input,
        content: &mut impl FnMut(&mut Ui),
    ) -> bool {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        let (w, h) = (client.right.max(1) as u32, client.bottom.max(1) as u32);
        if self.canvas.is_none() {
            self.canvas = Canvas::new(g, self.hwnd, w, h, self.scale).ok();
        }
        let Some(canvas) = &self.canvas else { return false };
        let _ = canvas.resize(w, h);

        let view = h as f32 / self.scale;
        self.scroll = self.scroll.clamp(0.0, (self.height - view).max(0.0));
        canvas.begin(theme.ground);
        canvas.shift(-self.scroll);
        let column = (self.padding, self.padding, self.width - 2.0 * self.padding);
        let mut ui = Ui::new(g, canvas, theme, input, &mut self.memory, column);
        content(&mut ui);
        let height = ui.finish() + self.padding;
        canvas.shift(0.0);
        if self.framed {
            canvas.outline(Rect::new(0.0, 0.0, self.width, view), 0.0, 1.0, theme.hover);
        }
        if canvas.end().is_err() {
            self.canvas = None;
        }
        let changed = (height - self.height).abs() > 0.5;
        self.height = height;
        changed
    }

    /// Turns a window message into what the content sees, or `None` when it is not for it.
    pub fn input(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) -> Option<Input> {
        let mut input = Input::default();
        let at = || {
            let (x, y) = (lparam.0 as i16 as f32, (lparam.0 >> 16) as i16 as f32);
            Some((x / self.scale, y / self.scale + self.scroll))
        };
        match message {
            WM_MOUSEMOVE => {
                if self.memory.mouse.is_none() {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut track);
                    }
                }
                self.memory.mouse = at();
            }
            WM_MOUSELEAVE => self.memory.mouse = None,
            WM_LBUTTONDOWN => {
                unsafe { SetCapture(self.hwnd) };
                self.memory.mouse = at();
                input.pressed = true;
            }
            WM_LBUTTONUP => {
                self.memory.mouse = at();
                input.released = true;
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            WM_MOUSEWHEEL => {
                self.scroll -= (wparam.0 >> 16) as i16 as f32 / 120.0 * 48.0;
            }
            WM_KEYDOWN => {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                input.key = Some(match VIRTUAL_KEY(wparam.0 as u16) {
                    VK_TAB if shift => Key::Previous,
                    VK_TAB => Key::Next,
                    VK_RETURN | VK_SPACE => Key::Press,
                    VK_LEFT | VK_DOWN => Key::Left,
                    VK_RIGHT | VK_UP => Key::Right,
                    VK_BACK => Key::Delete,
                    _ => return None,
                });
            }
            WM_CHAR => {
                let digit = char::from_u32(wparam.0 as u32).filter(char::is_ascii_digit)?;
                input.key = Some(Key::Digit(digit));
            }
            _ => return None,
        }
        Some(input)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The part of `hwnd`'s monitor the taskbar leaves free.
fn work_area(hwnd: HWND) -> RECT {
    unsafe { monitor(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)).0 }
}

/// The work area and scale of the monitor at `point`.
pub fn monitor_at(point: POINT) -> (RECT, u32) {
    unsafe { monitor(MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST)) }
}

fn monitor(monitor: HMONITOR) -> (RECT, u32) {
    unsafe {
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut x, mut y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (info.rcWork, x)
    }
}
