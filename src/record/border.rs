//! The thin line around the recorded part of the screen. Clicks go through
//! it, and it is excluded from screen capture, so the video does not show
//! it; where Windows cannot exclude it (before Windows 10 2004) there is
//! none.

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CombineRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, FillRect, InvalidateRect,
    SetWindowRgn, HDC, RGN_DIFF,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetWindowLongPtrW,
    RegisterClassExW, SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowLongPtrW,
    ShowWindow, GWLP_USERDATA, LWA_ALPHA, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WM_CLOSE,
    WM_ERASEBKGND, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::fluent::Color;
use crate::geometry::Rect;
use crate::win;

const CLASS: PCWSTR = w!("SimpleScreenGrabber.Border");
/// In DIPs.
const THICKNESS: f32 = 2.0;

/// The outer and inner edges of a line of `thickness` around `area`: outside
/// of it, except where the monitor ends.
fn frame(area: Rect, monitor: Rect, thickness: i32) -> (Rect, Rect) {
    let grown = Rect::new(
        area.left - thickness,
        area.top - thickness,
        area.right + thickness,
        area.bottom + thickness,
    );
    let outer = grown.intersect(monitor);
    let inner = Rect::new(
        outer.left + thickness,
        outer.top + thickness,
        outer.right - thickness,
        outer.bottom - thickness,
    );
    (outer, inner)
}

fn color_ref(c: Color) -> u32 {
    u32::from(c.r) | u32::from(c.g) << 8 | u32::from(c.b) << 16
}

extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        // Only the app's host window decides to exit.
        WM_CLOSE => LRESULT(0),
        // SAFETY: fills this thread's window with the color kept in it; the
        // DC comes with the message.
        WM_ERASEBKGND => unsafe {
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            let brush = CreateSolidBrush(COLORREF(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32));
            FillRect(HDC(wparam.0 as *mut _), &client, brush);
            let _ = DeleteObject(brush.into());
            LRESULT(1)
        },
        // SAFETY: default handling for this thread's window.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// The visible line. Dropping it removes it.
pub struct Border {
    hwnd: HWND,
}

impl Border {
    /// Shows the line around `area` (desktop coordinates). `None` where it
    /// cannot be excluded from screen capture.
    pub fn show(area: Rect, monitor: Rect, scale: f32, color: Color) -> Result<Option<Border>> {
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: win::instance(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        let thickness = ((THICKNESS * scale).round() as i32).max(1);
        let (outer, inner) = frame(area, monitor, thickness);
        // SAFETY: registers the class and creates a click-through window of
        // this thread that never takes the focus. The window owns `line`
        // once it is set; `hole` is deleted here.
        unsafe {
            RegisterClassExW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE,
                CLASS,
                w!(""),
                WS_POPUP,
                outer.left,
                outer.top,
                outer.width(),
                outer.height(),
                None,
                None,
                Some(win::instance()),
                None,
            )?;
            let border = Border { hwnd };
            if SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_err() {
                return Ok(None);
            }
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 0xFF, LWA_ALPHA)?;
            let line = CreateRectRgn(0, 0, outer.width(), outer.height());
            let hole = CreateRectRgn(
                inner.left - outer.left,
                inner.top - outer.top,
                inner.right - outer.left,
                inner.bottom - outer.top,
            );
            CombineRgn(Some(line), Some(line), Some(hole), RGN_DIFF);
            let _ = DeleteObject(hole.into());
            if SetWindowRgn(hwnd, Some(line), false) == 0 {
                let _ = DeleteObject(line.into());
                return Ok(None);
            }
            border.set_color(color);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Ok(Some(border))
        }
    }

    pub fn set_color(&self, color: Color) {
        // SAFETY: keeps the color in this thread's window and repaints it.
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, color_ref(color) as isize);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }
}

impl Drop for Border {
    fn drop(&mut self) {
        // SAFETY: the window belongs to this thread and is not used after.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn the_line_is_outside_of_the_area() {
        let area = Rect::new(100, 100, 500, 400);
        let (outer, inner) = frame(area, MONITOR, 2);
        assert_eq!(outer, Rect::new(98, 98, 502, 402));
        assert_eq!(inner, area);
    }

    #[test]
    fn the_line_stays_on_the_monitor() {
        let (outer, inner) = frame(MONITOR, MONITOR, 2);
        assert_eq!(outer, MONITOR);
        assert_eq!(inner, Rect::new(2, 2, 1918, 1078));
        // Only the sides at the edge move inside.
        let (outer, inner) = frame(Rect::new(0, 100, 500, 400), MONITOR, 2);
        assert_eq!(outer, Rect::new(0, 98, 502, 402));
        assert_eq!(inner, Rect::new(2, 100, 500, 400));
    }
}
