//! The bar of a paused recording: go on, save or discard it. [`Form`] holds
//! its layout and input logic, without a window.

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, ValidateRect, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_RETURN, VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetForegroundWindow, LoadCursorW, RegisterClassExW,
    SetForegroundWindow, SetWindowDisplayAffinity, ShowWindow, IDC_ARROW, SW_SHOWNORMAL,
    WDA_EXCLUDEFROMCAPTURE, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_PAINT, WNDCLASSEXW, WNDPROC, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::fluent::Theme;
use crate::geometry::Rect as Pixels;
use crate::ui::{Canvas, Colors, Painter, Rect, State};
use crate::win;

const CLASS: PCWSTR = w!("SimpleScreenGrabber.RecordingBar");
/// `WM_MOUSELEAVE`, from the common controls headers.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// The bit of a key message's `lParam` set while the key is held.
const KEY_WAS_DOWN: isize = 1 << 30;

// Sizes in DIPs.
const PAD: f32 = 8.0;
const BUTTON_WIDTH: f32 = 132.0;
const BUTTON_HEIGHT: f32 = 32.0;
const STATUS_WIDTH: f32 = 124.0;
/// Between the text of a button and its edges.
const TEXT_PAD: f32 = 12.0;
/// Between the recorded area and the bar.
const GAP: f32 = 12.0;
const WIDTH: f32 = PAD + STATUS_WIDTH + 3.0 * (BUTTON_WIDTH + PAD);
const HEIGHT: f32 = BUTTON_HEIGHT + 2.0 * PAD;

/// What the user chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Continue,
    Save,
    Discard,
}

const CHOICES: [Choice; 3] = [Choice::Continue, Choice::Save, Choice::Discard];

impl Choice {
    fn rect(self) -> Rect {
        let index = CHOICES.iter().position(|&c| c == self).unwrap_or(0);
        Rect::new(
            PAD + STATUS_WIDTH + index as f32 * (BUTTON_WIDTH + PAD),
            PAD,
            BUTTON_WIDTH,
            BUTTON_HEIGHT,
        )
    }

    fn key(self) -> &'static str {
        match self {
            Choice::Continue => "Space",
            Choice::Save => "Enter",
            Choice::Discard => "Delete",
        }
    }
}

#[derive(Debug, Default)]
struct Form {
    hover: Option<Choice>,
    pressed: Option<Choice>,
    /// Discard was chosen once. It cannot be undone, so it asks again.
    confirming: bool,
}

impl Form {
    fn at(x: f32, y: f32) -> Option<Choice> {
        CHOICES.into_iter().find(|c| c.rect().contains(x, y))
    }

    fn choose(&mut self, choice: Choice) -> Option<Choice> {
        if choice == Choice::Discard && !self.confirming {
            self.confirming = true;
            return None;
        }
        Some(choice)
    }

    fn pointer_up(&mut self, x: f32, y: f32) -> Option<Choice> {
        let pressed = self.pressed.take()?;
        (Form::at(x, y) == Some(pressed)).then(|| self.choose(pressed))?
    }

    fn key_down(&mut self, key: u16, ctrl: bool) -> Option<Choice> {
        let choice = match key {
            k if k == VK_SPACE.0 || k == VK_ESCAPE.0 => Choice::Continue,
            k if k == VK_RETURN.0 => Choice::Save,
            k if ctrl && k == u16::from(b'S') => Choice::Save,
            k if k == VK_DELETE.0 => Choice::Discard,
            _ => return None,
        };
        self.choose(choice)
    }

    fn state(&self, choice: Choice) -> State {
        match (self.hover == Some(choice), self.pressed) {
            (true, Some(pressed)) if pressed == choice => State::Pressed,
            (true, None) => State::Hover,
            _ => State::Normal,
        }
    }

    fn label(&self, choice: Choice) -> &'static str {
        match choice {
            Choice::Continue => "Continue",
            Choice::Save => "Save",
            Choice::Discard if self.confirming => "Discard?",
            Choice::Discard => "Discard",
        }
    }
}

/// Where the bar goes: below the recorded area and centered on it, or
/// inside at its bottom when there is no room, in `work` (the monitor
/// without the taskbar). In pixels.
fn place(area: Pixels, work: Pixels, scale: f32) -> Pixels {
    let px = |dips: f32| (dips * scale).round() as i32;
    let (width, height, gap) = (px(WIDTH), px(HEIGHT), px(GAP));
    let left = area.left + (area.width() - width) / 2;
    let below = area.bottom + gap;
    let top = if below + height <= work.bottom {
        below
    } else {
        area.bottom.min(work.bottom) - gap - height
    };
    Pixels::new(left, top, left + width, top + height).moved_inside(work)
}

/// A window destroyed on drop, which gives the focus back.
struct Window {
    hwnd: HWND,
    /// The window that had the focus.
    previous: HWND,
}

impl Drop for Window {
    fn drop(&mut self) {
        // SAFETY: the window belongs to this thread and is not used after.
        // The focus goes back only if nothing else took it meanwhile; the
        // other window may be gone, which only fails.
        unsafe {
            if GetForegroundWindow() == self.hwnd {
                let _ = SetForegroundWindow(self.previous);
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

/// The open bar. Dropping it closes it.
pub struct Bar {
    /// Dropped before the window that it draws on.
    canvas: Canvas,
    window: Window,
    form: Form,
    status: String,
    colors: Colors,
    high_contrast: bool,
    /// Windows rounds the corners and draws the edge (Windows 11).
    rounded: bool,
}

/// The reply to a window message.
#[derive(Default)]
pub struct Reply {
    pub result: Option<LRESULT>,
    pub choice: Option<Choice>,
}

impl Bar {
    /// Shows the bar for a recording of `area` (desktop coordinates).
    pub fn open(
        window_proc: WNDPROC,
        area: Pixels,
        scale: f32,
        status: String,
        theme: &Theme,
    ) -> Result<Bar> {
        // SAFETY: registers the class (again is harmless) and creates a
        // window of this thread on the monitor of the recording.
        let window = unsafe {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: window_proc,
                hInstance: win::instance(),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                lpszClassName: CLASS,
                ..Default::default()
            };
            RegisterClassExW(&class);
            let corner = POINT {
                x: area.left,
                y: area.top,
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let monitor = MonitorFromPoint(corner, MONITOR_DEFAULTTONEAREST);
            GetMonitorInfoW(monitor, &mut info).ok()?;
            let w = info.rcWork;
            let r = place(area, Pixels::new(w.left, w.top, w.right, w.bottom), scale);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                CLASS,
                w!("Recording paused - Simple Screen Grabber"),
                WS_POPUP,
                r.left,
                r.top,
                r.width(),
                r.height(),
                None,
                None,
                Some(win::instance()),
                None,
            )?;
            // The frame written when the recording goes on must not show it.
            let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            // Take the keyboard now, before the fonts load: the next key is
            // for the bar.
            let window = Window {
                hwnd,
                previous: GetForegroundWindow(),
            };
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            window
        };
        let mut bar = Bar {
            canvas: Canvas::new(window.hwnd)?,
            window,
            form: Form::default(),
            status,
            colors: Colors::new(theme),
            high_contrast: theme.high_contrast,
            rounded: false,
        };
        bar.apply_theme(theme);
        Ok(bar)
    }

    pub fn hwnd(&self) -> HWND {
        self.window.hwnd
    }

    pub fn set_theme(&mut self, theme: &Theme) {
        self.apply_theme(theme);
        self.invalidate();
    }

    fn apply_theme(&mut self, theme: &Theme) {
        self.colors = Colors::new(theme);
        self.high_contrast = theme.high_contrast;
        let dark = BOOL::from(theme.palette.dark);
        let round = DWMWCP_ROUND;
        // SAFETY: DWM attributes of this thread's window, with values of the
        // sizes they expect.
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.window.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                4,
            );
            self.rounded = DwmSetWindowAttribute(
                self.window.hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                (&raw const round).cast(),
                4,
            )
            .is_ok();
        }
    }

    fn invalidate(&self) {
        // SAFETY: this thread's window.
        unsafe {
            let _ = InvalidateRect(Some(self.window.hwnd), None, false);
        }
    }

    pub fn message(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Reply {
        let scale = self.canvas.scale();
        let point = || {
            (
                win::x_of(lparam.0) as f32 / scale,
                win::y_of(lparam.0) as f32 / scale,
            )
        };
        let mut choice = None;
        match msg {
            WM_PAINT => {
                // SAFETY: this thread's window.
                unsafe {
                    let _ = ValidateRect(Some(self.window.hwnd), None);
                }
                if let Err(err) = self.render() {
                    crate::log!("recording bar not drawn: {err}");
                }
            }
            WM_ERASEBKGND => {
                return Reply {
                    result: Some(LRESULT(1)),
                    choice: None,
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = point();
                let hover = Form::at(x, y);
                if hover != self.form.hover {
                    self.form.hover = hover;
                    self.invalidate();
                }
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.window.hwnd,
                    dwHoverTime: 0,
                };
                // SAFETY: an initialized structure for this window.
                unsafe {
                    let _ = TrackMouseEvent(&mut track);
                }
            }
            WM_MOUSELEAVE => {
                self.form.hover = None;
                self.invalidate();
            }
            WM_LBUTTONDOWN => {
                let (x, y) = point();
                self.form.pressed = Form::at(x, y);
                // SAFETY: this thread's window.
                unsafe { SetCapture(self.window.hwnd) };
                self.invalidate();
            }
            WM_LBUTTONUP => {
                // SAFETY: releases the capture taken above.
                unsafe {
                    let _ = ReleaseCapture();
                }
                let (x, y) = point();
                choice = self.form.pointer_up(x, y);
                self.invalidate();
            }
            // A held key acts once.
            WM_KEYDOWN if lparam.0 & KEY_WAS_DOWN == 0 => {
                // SAFETY: plain query of the keyboard state.
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0.into()) } < 0;
                choice = self.form.key_down(wparam.0 as u16, ctrl);
                self.invalidate();
            }
            // Alt+F4, like Esc.
            WM_CLOSE => choice = Some(Choice::Continue),
            _ => return Reply::default(),
        }
        Reply {
            result: Some(LRESULT(0)),
            choice,
        }
    }

    fn render(&mut self) -> Result<()> {
        let (form, colors, status) = (&self.form, &self.colors, &self.status);
        let (edge, high_contrast) = (!self.rounded || self.high_contrast, self.high_contrast);
        self.canvas
            .draw(|p| draw(p, form, colors, status, edge, high_contrast))
    }
}

fn draw(p: &Painter, form: &Form, c: &Colors, status: &str, edge: bool, high_contrast: bool) {
    let all = Rect::new(0.0, 0.0, WIDTH, HEIGHT);
    p.clear(c.background);
    if edge {
        p.stroke(all, c.control_stroke, 0.0, 1.0);
    }
    let text = Rect::new(PAD + TEXT_PAD, 0.0, STATUS_WIDTH - TEXT_PAD, HEIGHT);
    p.text(status, &p.formats.body, text, c.text);
    for choice in CHOICES {
        let r = choice.rect();
        let state = form.state(choice);
        let selected = high_contrast && matches!(state, State::Hover | State::Pressed);
        // Saving is what one usually comes for.
        let (color, hint) = if choice == Choice::Save {
            let fill = match state {
                State::Normal | State::Disabled => c.accent,
                State::Hover | State::Pressed => c.accent_hover,
            };
            p.fill(r, fill, 4.0);
            (c.on_accent, c.on_accent)
        } else {
            p.button(r, c, state, c.control_stroke);
            if selected {
                (c.on_accent, c.on_accent)
            } else if choice == Choice::Discard && form.confirming {
                (c.critical, c.secondary)
            } else {
                (c.text, c.secondary)
            }
        };
        let label = Rect::new(r.left + TEXT_PAD, r.top, r.width - 2.0 * TEXT_PAD, r.height);
        p.text(form.label(choice), &p.formats.body, label, color);
        p.text(choice.key(), &p.formats.hint, label, hint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn center(choice: Choice) -> (f32, f32) {
        let r = choice.rect();
        (r.left + r.width / 2.0, r.top + r.height / 2.0)
    }

    fn click(form: &mut Form, choice: Choice) -> Option<Choice> {
        let (x, y) = center(choice);
        form.pressed = Form::at(x, y);
        form.pointer_up(x, y)
    }

    #[test]
    fn buttons_fit_and_choose() {
        let last = Choice::Discard.rect();
        assert_eq!(last.right() + PAD, WIDTH);
        assert_eq!(last.bottom() + PAD, HEIGHT);
        let mut form = Form::default();
        assert_eq!(click(&mut form, Choice::Continue), Some(Choice::Continue));
        assert_eq!(click(&mut form, Choice::Save), Some(Choice::Save));
        // Released elsewhere: nothing.
        form.pressed = Some(Choice::Save);
        assert_eq!(form.pointer_up(1.0, 1.0), None);
    }

    #[test]
    fn discarding_asks_first() {
        let mut form = Form::default();
        assert_eq!(click(&mut form, Choice::Discard), None);
        assert_eq!(form.label(Choice::Discard), "Discard?");
        assert_eq!(click(&mut form, Choice::Discard), Some(Choice::Discard));
        let mut form = Form::default();
        assert_eq!(form.key_down(VK_DELETE.0, false), None);
        assert_eq!(form.key_down(VK_DELETE.0, false), Some(Choice::Discard));
    }

    #[test]
    fn every_choice_has_a_key() {
        let key = |key: u16, ctrl| Form::default().key_down(key, ctrl);
        assert_eq!(key(VK_SPACE.0, false), Some(Choice::Continue));
        assert_eq!(key(VK_ESCAPE.0, false), Some(Choice::Continue));
        assert_eq!(key(VK_RETURN.0, false), Some(Choice::Save));
        assert_eq!(key(u16::from(b'S'), true), Some(Choice::Save));
        assert_eq!(key(u16::from(b'S'), false), None);
    }

    #[test]
    fn the_bar_stays_near_the_area_and_on_screen() {
        let work = Pixels::new(0, 0, 1920, 1032);
        let at = |area| place(area, work, 1.0);
        let below = at(Pixels::new(400, 200, 1400, 700));
        assert_eq!(below.top, 712);
        assert_eq!(below.left + below.width() / 2, 900);
        // The whole monitor: inside, above the taskbar.
        let inside = at(Pixels::new(0, 0, 1920, 1080));
        assert_eq!(inside.bottom, 1032 - 12);
        // Near a corner: moved onto the screen.
        let corner = at(Pixels::new(0, 0, 100, 100));
        assert_eq!((corner.left, corner.top), (0, 112));
    }
}
