//! The tray app: one thread that owns every window, around a `Receiver` that owns the rest.
//!
//! The receiver says "something changed" from its own threads by posting one message; everything
//! here then redraws from a fresh snapshot.

mod canvas;
mod media;
mod prefs;
mod surface;
mod tray;
mod ui;
mod views;

use std::cell::RefCell;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::{NIN_SELECT, NINF_KEY};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::mark::Dance;
use crate::receiver::{Config, Discoverability, Line, LogFn, Receiver, Snapshot, VERSION};
use crate::system;
use canvas::Graphics;
use media::Media;
use prefs::{Motion, Prefs};
use surface::{monitor_at, Surface};
use tray::Tray;
use ui::{Input, Theme};
use views::{Action, Popover, Settings};

const SHELL: PCWSTR = w!("NoirReceiverShell");
const POPOVER: PCWSTR = w!("NoirReceiverWindow");
const SETTINGS: PCWSTR = w!("NoirReceiverSettings");
const TITLE: PCWSTR = w!("Noir Receiver");

const CHANGED: u32 = WM_APP;
const TRAY: u32 = WM_APP + 1;
/// From a second copy: show yourself.
const SHOW: u32 = WM_APP + 2;

/// Timers, all on the shell window.
const DANCE: usize = 1;
const FRAMES: usize = 2;
const CLOCK: usize = 3;
const RESUMED: usize = 4;

/// Twenty a second: each frame is a round trip to Explorer, and more is not visible at 16 pixels.
const DANCE_MS: u32 = 50;

struct App {
    receiver: Receiver,
    snapshot: Snapshot,
    prefs: Prefs,
    graphics: Graphics,
    theme: Theme,
    shell: HWND,
    tray: Tray,
    dance: Dance,
    media: Option<Media>,
    popover: Surface,
    popover_view: Popover,
    /// The tray icon it opened from: it grows and shrinks there, not wherever the mouse is now.
    popover_from: RECT,
    /// When the popover closed because the tray icon was pressed. The click that follows is the
    /// same press, and must not open it again.
    popover_left: Option<Instant>,
    /// It opened itself to ask about a phone, and closes itself once that is settled.
    popover_asked: bool,
    settings: Option<(Surface, Settings)>,
    at_login: bool,
    posted: Arc<AtomicBool>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Runs `f` on the app, unless the app is what sent the message being handled: a call that moves
/// or hides a window re-enters its procedure, and there is nothing to do about those.
fn with_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

pub fn run() {
    let background = std::env::args().any(|a| a == "--background");
    if let Err(why) = start(background) {
        let text = windows::core::HSTRING::from(format!("Noir Receiver could not start.\n\n{why}"));
        unsafe { MessageBoxW(None, &text, TITLE, MB_ICONERROR) };
    }
}

fn start(background: bool) -> Result<()> {
    unsafe {
        // One copy: a second would find the port taken. The handle lives as long as the process.
        let _one = CreateMutexW(None, false, w!("Local\\NoirReceiver"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(other) = FindWindowW(SHELL, None) {
                let mut process = 0;
                GetWindowThreadProcessId(other, Some(&mut process));
                let _ = AllowSetForegroundWindow(process);
                let _ = PostMessageW(Some(other), SHOW, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;

        let module = GetModuleHandleW(None)?;
        let icon = LoadIconW(Some(module.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
        for (name, style) in [
            (SHELL, WNDCLASS_STYLES(0)),
            (POPOVER, CS_DROPSHADOW),
            // Its title bar already brings Windows' own shadow; asking for one doubled it.
            (SETTINGS, WNDCLASS_STYLES(0)),
        ] {
            RegisterClassW(&WNDCLASSW {
                style,
                lpfnWndProc: Some(procedure),
                hInstance: module.into(),
                hIcon: icon,
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: name,
                ..Default::default()
            });
        }
        // Never shown. Not a message-only window: those miss "TaskbarCreated" and power events.
        let shell = CreateWindowExW(
            WS_EX_TOOLWINDOW, SHELL, TITLE, WS_POPUP, 0, 0, 0, 0, None, None,
            Some(module.into()), None,
        )?;

        let prefs = Prefs::load();
        prefs::refresh_start_at_login();
        let port = prefs.port;
        let receiver = Receiver::new(
            Config {
                port,
                prebuffer_ms: prefs.prebuffer_ms,
                require_approval: prefs.require_approval,
                known: prefs.phones.clone(),
                pending_timeout: Duration::from_secs(60),
                name: system::computer_name(),
                kind: system::kind(),
            },
            log_file(),
        );
        // At most one message waiting, however fast the phone talks.
        let posted = Arc::new(AtomicBool::new(false));
        let (flag, window) = (posted.clone(), shell.0 as usize);
        receiver.on_change(Box::new(move || {
            if !flag.swap(true, Ordering::AcqRel) {
                let _ = PostMessageW(Some(HWND(window as *mut _)), CHANGED, WPARAM(0), LPARAM(0));
            }
        }));

        let popover = Surface::new(
            POPOVER,
            TITLE,
            WS_POPUP,
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            views::POPOVER_WIDTH,
            16.0,
        )?;
        let mut app = App {
            snapshot: receiver.snapshot(),
            media: Media::new(shell, &receiver).ok(),
            receiver: receiver.clone(),
            prefs,
            graphics: Graphics::new()?,
            theme: Theme::new(true),
            shell,
            tray: Tray::new(shell, TRAY),
            dance: Dance::default(),
            popover,
            popover_view: Popover::default(),
            popover_from: RECT::default(),
            popover_left: None,
            popover_asked: false,
            settings: None,
            at_login: prefs::starts_at_login(),
            posted,
        };
        app.read_theme();
        app.draw_tray();
        app.tray.add();
        app.refresh();
        receiver.listen(port);
        // Someone who opened the app is shown where it went: Windows hides new tray icons.
        if !background {
            app.show_popover(true);
        }
        APP.with(|cell| *cell.borrow_mut() = Some(app));

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        // Windows are destroyed here, on their own thread, with the app no longer borrowed.
        let app = APP.with(|cell| cell.borrow_mut().take());
        drop(app);
        receiver.shut_down();
        Ok(())
    }
}

/// `%LOCALAPPDATA%\Noir Receiver\log.txt`, begun again at each start. Never what was played.
fn log_file() -> LogFn {
    let file = std::env::var_os("LOCALAPPDATA").and_then(|home| {
        let folder = std::path::Path::new(&home).join("Noir Receiver");
        std::fs::create_dir_all(&folder).ok()?;
        std::fs::File::create(folder.join("log.txt")).ok()
    });
    const MOST: usize = 2_000_000;
    let state = Mutex::new((file, 0usize, Instant::now()));
    let log: LogFn = Box::new(move |line| {
        let Line::Plain(text) = line else { return };
        let mut state = state.lock().unwrap();
        let (file, written, start) = &mut *state;
        if let Some(file) = file.as_mut().filter(|_| *written < MOST) {
            let line = format!("{:>10.3}  {text}\r\n", start.elapsed().as_secs_f64());
            *written += line.len();
            let _ = file.write_all(line.as_bytes());
        }
    });
    log(Line::Plain(&format!("Noir Receiver {VERSION}")));
    log
}

fn centre(r: RECT) -> POINT {
    POINT { x: (r.left + r.right) / 2, y: (r.top + r.bottom) / 2 }
}

fn system_animations() -> bool {
    let mut on = windows::core::BOOL::from(true);
    unsafe {
        let to = Some(&mut on as *mut _ as *mut _);
        let _ = SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, to, Default::default());
    }
    on.as_bool()
}

impl App {
    fn timer(&self, id: usize, ms: Option<u32>) {
        unsafe {
            match ms {
                Some(ms) => drop(SetTimer(Some(self.shell), id, ms, None)),
                None => drop(KillTimer(Some(self.shell), id)),
            }
        }
    }

    fn motion(&self) -> bool {
        self.prefs.motion != Motion::Still && system_animations()
    }

    /// The receiver changed, or something here did: everything follows from a new snapshot.
    fn refresh(&mut self) {
        // Cleared first, so a change from now on posts again.
        self.posted.store(false, Ordering::Release);
        let was_connected = self.snapshot.live.is_some();
        let was_asking = self.snapshot.asking.is_some();
        self.snapshot = self.receiver.snapshot();
        let live = self.snapshot.live.as_ref();
        self.prefs.save_phones(&self.snapshot.known);
        if let Some(media) = &mut self.media {
            media.update(live);
        }

        let connected = live.is_some();
        let was_moving = self.dance.moving();
        self.dance.set_playing(live.is_some_and(|l| l.audible) && self.motion());
        if self.dance.moving() && !was_moving {
            self.timer(DANCE, Some(DANCE_MS));
        } else if connected != was_connected {
            self.draw_tray();
        }
        self.tray.set_tip(tip(&self.snapshot));

        let asking = self.snapshot.asking.is_some();
        if asking && !was_asking && !self.popover.visible() {
            // Nobody is looking at the taskbar when their phone starts to play. It opens without
            // taking the keyboard, so nothing being typed can answer it.
            self.show_popover(false);
            self.popover_asked = true;
        } else if !asking && was_asking && self.popover_asked {
            self.hide_popover();
        }
        self.draw_popover(Input::default());
        self.draw_settings(Input::default());
    }

    fn draw_tray(&mut self) {
        let connected = self.snapshot.live.is_some();
        self.tray.draw(&self.dance.levels, self.dance.blend, connected);
    }

    fn step_dance(&mut self) {
        let heard = (self.prefs.motion == Motion::Audio)
            .then(|| self.receiver.analyser().levels())
            .flatten();
        self.dance.step(heard);
        self.draw_tray();
        if !self.dance.moving() {
            self.timer(DANCE, None);
        }
    }

    fn read_theme(&mut self) {
        let (apps, taskbar) = prefs::dark();
        self.theme = Theme::new(apps);
        self.tray.ink = if taskbar { 255 } else { 0 };
        self.popover.set_dark(apps);
        if let Some((window, _)) = &self.settings {
            window.set_dark(apps);
        }
    }

    // MARK: the popover

    fn show_popover(&mut self, take_focus: bool) {
        self.popover_view.rewind();
        self.popover_from = self.tray.place();
        self.popover.set_scale(monitor_at(centre(self.popover_from)).1);
        self.popover_run(Input::default());
        self.place_popover();
        unsafe {
            if take_focus {
                let _ = ShowWindow(self.popover.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(self.popover.hwnd);
            } else {
                let _ = ShowWindow(self.popover.hwnd, SW_SHOWNOACTIVATE);
            }
        }
        self.popover_asked = false;
        self.draw_popover(Input::default());
    }

    /// Beside the tray icon, whichever edge the taskbar is on, and inside the screen.
    fn place_popover(&self) {
        let icon = self.popover_from;
        let middle = centre(icon);
        let (area, dpi) = monitor_at(middle);
        let gap = 12 * dpi as i32 / 96;
        let (w, h) = self.popover.wanted(area.bottom - area.top - 2 * gap);
        let below = middle.y < (area.top + area.bottom) / 2;
        let y = if below { icon.bottom + gap } else { icon.top - gap - h };
        let x = (middle.x - w / 2).clamp(area.left + gap, (area.right - gap - w).max(area.left + gap));
        let y = y.clamp(area.top + gap, (area.bottom - gap - h).max(area.top + gap));
        unsafe {
            let flags = SWP_NOACTIVATE;
            let _ = SetWindowPos(self.popover.hwnd, Some(HWND_TOPMOST), x, y, w, h, flags);
        }
    }

    fn hide_popover(&mut self) {
        self.popover.hide();
        self.popover_asked = false;
        self.timer(FRAMES, None);
        self.timer(CLOCK, None);
    }

    fn popover_run(&mut self, input: Input) -> (bool, Vec<Action>) {
        let motion = self.motion();
        let mut actions = Vec::new();
        let (view, snapshot) = (&mut self.popover_view, &self.snapshot);
        let changed = self.popover.run(&self.graphics, self.theme, input, |ui| {
            view.draw(ui, snapshot, motion, &mut actions)
        });
        (changed, actions)
    }

    fn draw_popover(&mut self, input: Input) {
        if !self.popover.visible() {
            return;
        }
        let (changed, actions) = self.popover_run(input);
        if changed {
            self.place_popover();
            self.popover_run(Input::default());
        }
        let live = self.snapshot.live.as_ref();
        let playing = live.and_then(|l| l.now.as_ref()).is_some_and(|n| n.playing);
        self.timer(FRAMES, self.popover_view.scrolling.then_some(16));
        self.timer(CLOCK, (playing && !self.popover_view.scrolling).then_some(500));
        self.act(actions);
    }

    // MARK: settings

    fn open_settings(&mut self) {
        self.hide_popover();
        self.at_login = prefs::starts_at_login();
        if self.settings.is_none() {
            let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
            let made = Surface::new(
                SETTINGS,
                w!("Noir Receiver Settings"),
                style,
                WINDOW_EX_STYLE(0),
                views::SETTINGS_WIDTH,
                24.0,
            );
            let Ok(mut window) = made else { return };
            window.set_dark(self.theme.dark);
            let (area, dpi) = monitor_at(self.pointer());
            window.set_scale(dpi);
            self.settings = Some((window, Settings::new(self.snapshot.port)));
            // Once unseen, to learn how tall it is.
            self.settings_run(Input::default());
            let window = &self.settings.as_ref().unwrap().0;
            let (w, h) = window.wanted(area.bottom - area.top);
            let x = (area.left + area.right - w) / 2;
            let y = (area.top + area.bottom - h) / 2;
            unsafe {
                let _ = SetWindowPos(window.hwnd, None, x, y, w, h, SWP_NOZORDER);
            }
        }
        let hwnd = self.settings.as_ref().unwrap().0.hwnd;
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        self.draw_settings(Input::default());
    }

    fn over_tray_icon(&self) -> bool {
        let (p, r) = (self.pointer(), self.tray.place());
        (r.left..=r.right).contains(&p.x) && (r.top..=r.bottom).contains(&p.y)
    }

    fn pointer(&self) -> POINT {
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        p
    }

    fn settings_run(&mut self, input: Input) -> (bool, Vec<Action>) {
        let mut actions = Vec::new();
        let Some((window, view)) = &mut self.settings else { return (false, actions) };
        let (snapshot, motion, at_login) = (&self.snapshot, self.prefs.motion, self.at_login);
        let changed = window.run(&self.graphics, self.theme, input, |ui| {
            view.draw(ui, snapshot, motion, at_login, &mut actions)
        });
        (changed, actions)
    }

    fn draw_settings(&mut self, input: Input) {
        let (changed, actions) = self.settings_run(input);
        if changed {
            self.settings_run(Input::default());
        }
        self.act(actions);
    }

    // MARK: what was asked for

    fn act(&mut self, actions: Vec<Action>) {
        if actions.is_empty() {
            return;
        }
        for action in actions {
            match action {
                Action::Send(command) => self.receiver.send(command),
                Action::Seek(ms) => self.receiver.seek(ms),
                Action::Answer(allow) => self.receiver.answer(allow),
                Action::Disconnect => self.receiver.disconnect_phone(),
                Action::OpenSettings => self.open_settings(),
                Action::Quit => {
                    self.tray.remove();
                    self.hide_popover();
                    self.settings = None;
                    unsafe { PostQuitMessage(0) };
                    return;
                }
                Action::Buffer(ms) => {
                    Prefs::save_prebuffer_ms(ms);
                    self.receiver.set_prebuffer_ms(ms);
                }
                Action::Port(port) => {
                    Prefs::save_port(port);
                    self.receiver.listen(port);
                }
                Action::AskFirst(on) => {
                    Prefs::save_require_approval(on);
                    self.receiver.set_require_approval(on);
                }
                Action::Forget(key) => self.receiver.forget(&key),
                Action::Motion(motion) => {
                    Prefs::save_motion(motion);
                    self.prefs.motion = motion;
                }
                Action::StartAtLogin(on) => {
                    prefs::set_start_at_login(on);
                    // What Windows says, not what was asked for.
                    self.at_login = prefs::starts_at_login();
                }
            }
        }
        // Drawn again at once: the change should show under the finger that made it.
        self.refresh();
    }

    fn tray_event(&mut self, event: u32) {
        match event {
            NIN_SELECT | NIN_KEYSELECT | WM_CONTEXTMENU => {
                let same_press =
                    self.popover_left.take().is_some_and(|t| t.elapsed() < Duration::from_secs(2));
                if self.popover.visible() {
                    self.hide_popover();
                } else if !same_press {
                    self.show_popover(true);
                }
            }
            _ => {}
        }
    }

    /// A message for one of the two drawn windows. True when it was dealt with.
    fn window_event(&mut self, hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let popover = hwnd == self.popover.hwnd;
        let escape = message == WM_KEYDOWN && wparam.0 as u16 == VK_ESCAPE.0;
        if popover {
            let left = message == WM_ACTIVATE && wparam.0 as u16 as u32 == WA_INACTIVE;
            if escape || left || message == WM_CLOSE {
                if left && self.popover.visible() && self.over_tray_icon() {
                    self.popover_left = Some(Instant::now());
                }
                self.hide_popover();
                return true;
            }
            if let Some(input) = self.popover.input(message, wparam, lparam) {
                self.draw_popover(input);
                return true;
            }
            return false;
        }
        let Some((window, _)) = &mut self.settings else { return false };
        if window.hwnd != hwnd {
            return false;
        }
        if escape || message == WM_CLOSE {
            self.settings = None;
            return true;
        }
        if message == WM_DPICHANGED {
            window.set_scale(wparam.0 as u16 as u32);
            let r = unsafe { *(lparam.0 as *const RECT) };
            let (w, h) = window.wanted(r.bottom - r.top);
            unsafe {
                let flags = SWP_NOZORDER | SWP_NOACTIVATE;
                let _ = SetWindowPos(hwnd, None, r.left, r.top, w, h, flags);
            }
            self.draw_settings(Input::default());
            return true;
        }
        if let Some(input) = window.input(message, wparam, lparam) {
            self.draw_settings(input);
            return true;
        }
        false
    }

    fn shell_event(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        match message {
            CHANGED => self.refresh(),
            TRAY => self.tray_event(lparam.0 as u16 as u32),
            SHOW if !self.popover.visible() => self.show_popover(true),
            WM_TIMER => match wparam.0 {
                DANCE => self.step_dance(),
                FRAMES | CLOCK => self.draw_popover(Input::default()),
                RESUMED => {
                    self.timer(RESUMED, None);
                    self.receiver.listen(self.snapshot.port);
                }
                _ => {}
            },
            WM_SETTINGCHANGE => {
                self.read_theme();
                self.draw_tray();
                self.refresh();
            }
            // Awake, perhaps on another network: announce afresh, once the network has settled.
            WM_POWERBROADCAST if wparam.0 as u32 == PBT_APMRESUMEAUTOMATIC => {
                self.timer(RESUMED, Some(4000));
            }
            WM_ENDSESSION if wparam.0 != 0 => {
                self.tray.remove();
                self.receiver.shut_down();
            }
            _ => {}
        }
    }
}

/// The icon's tooltip, which is also what a screen reader says for it.
fn tip(s: &Snapshot) -> String {
    let state = match s.live.as_ref().map(|l| l.now.as_ref()) {
        _ if s.asking.is_some() => {
            return format!("{} wants to play on this PC", s.asking.as_deref().unwrap_or_default())
        }
        Some(Some(now)) if now.artist.is_empty() => return now.display_title().to_string(),
        Some(Some(now)) => return format!("{} · {}", now.display_title(), now.artist),
        Some(None) => "connected",
        None if s.discoverability == Discoverability::Unlisted => "phones can't find this PC",
        None if !s.listening => "not listening",
        None => "waiting for a phone",
    };
    format!("Noir Receiver: {state}")
}

/// Both for `NIN_SELECT` from the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    thread_local! {
        static TASKBAR_CREATED: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    }
    if message == WM_PAINT {
        // Drawing is not tied to painting: this only marks the window clean and draws it.
        unsafe {
            let mut paint = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut paint);
            let _ = EndPaint(hwnd, &paint);
        }
        with_app(|app| {
            if hwnd == app.popover.hwnd {
                app.draw_popover(Input::default());
            } else if hwnd != app.shell {
                app.draw_settings(Input::default());
            }
        });
        return LRESULT(0);
    }
    let handled = with_app(|app| {
        if hwnd != app.shell {
            return app.window_event(hwnd, message, wparam, lparam);
        }
        if message == TASKBAR_CREATED.with(|m| *m) {
            app.tray.add();
        }
        app.shell_event(message, wparam, lparam);
        matches!(message, CHANGED | TRAY | SHOW | WM_TIMER)
    });
    if handled == Some(true) {
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
