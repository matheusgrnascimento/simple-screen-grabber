//! Direct2D drawing for the small windows of the app (the settings and the
//! bar of a paused recording): their colors, fonts and controls. Sizes are
//! in DIPs.

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

use crate::fluent::{Color, Theme};

/// A rectangle by its position and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(left: f32, top: f32, width: f32, height: f32) -> Rect {
        Rect {
            left,
            top,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.left + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.top + self.height
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x < self.right() && y >= self.top && y < self.bottom()
    }

    pub fn inset(&self, d: f32) -> Rect {
        Rect::new(
            self.left + d,
            self.top + d,
            self.width - 2.0 * d,
            self.height - 2.0 * d,
        )
    }

    pub fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.left,
            top: self.top,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
}

/// Colors of the window, from the Windows 11 Settings app.
pub struct Colors {
    pub background: Color,
    pub card: Color,
    pub card_stroke: Color,
    pub text: Color,
    pub secondary: Color,
    pub disabled: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub control: Color,
    pub control_hover: Color,
    pub control_pressed: Color,
    pub control_stroke: Color,
    /// Unchecked toggle track and knob.
    pub strong_stroke: Color,
    pub swatch_ring: Color,
    pub caution: Color,
    pub critical: Color,
}

impl Colors {
    pub fn new(theme: &Theme) -> Colors {
        let p = &theme.palette;
        if theme.high_contrast {
            return Colors {
                background: p.flyout,
                card: p.flyout,
                card_stroke: p.text,
                text: p.text,
                secondary: p.text,
                disabled: p.text_disabled,
                accent: p.accent,
                accent_hover: p.accent,
                on_accent: p.on_accent,
                control: p.flyout,
                control_hover: p.accent,
                control_pressed: p.accent,
                control_stroke: p.text,
                strong_stroke: p.text,
                swatch_ring: p.text,
                caution: p.text,
                critical: p.text,
            };
        }
        if p.dark {
            Colors {
                background: Color::rgb(0x20, 0x20, 0x20),
                card: Color::rgba(0xFF, 0xFF, 0xFF, 0x0D),
                card_stroke: Color::rgba(0x00, 0x00, 0x00, 0x19),
                text: p.text,
                secondary: p.text_secondary,
                disabled: p.text_disabled,
                accent: p.accent,
                accent_hover: Color::rgba(p.accent.r, p.accent.g, p.accent.b, 0xE6),
                on_accent: p.on_accent,
                control: Color::rgba(0xFF, 0xFF, 0xFF, 0x0F),
                control_hover: Color::rgba(0xFF, 0xFF, 0xFF, 0x15),
                control_pressed: Color::rgba(0xFF, 0xFF, 0xFF, 0x08),
                control_stroke: Color::rgba(0xFF, 0xFF, 0xFF, 0x12),
                strong_stroke: Color::rgba(0xFF, 0xFF, 0xFF, 0x8B),
                swatch_ring: p.swatch_ring,
                caution: Color::rgb(0xFC, 0xE1, 0x00),
                critical: Color::rgb(0xFF, 0x99, 0xA4),
            }
        } else {
            Colors {
                background: Color::rgb(0xF3, 0xF3, 0xF3),
                card: Color::rgba(0xFF, 0xFF, 0xFF, 0xB3),
                card_stroke: Color::rgba(0x00, 0x00, 0x00, 0x0F),
                text: p.text,
                secondary: p.text_secondary,
                disabled: p.text_disabled,
                accent: p.accent,
                accent_hover: Color::rgba(p.accent.r, p.accent.g, p.accent.b, 0xE6),
                on_accent: p.on_accent,
                control: Color::rgba(0xFF, 0xFF, 0xFF, 0xB3),
                control_hover: Color::rgba(0xF9, 0xF9, 0xF9, 0x80),
                control_pressed: Color::rgba(0xF9, 0xF9, 0xF9, 0x4D),
                control_stroke: Color::rgba(0x00, 0x00, 0x00, 0x14),
                strong_stroke: Color::rgba(0x00, 0x00, 0x00, 0x72),
                swatch_ring: p.swatch_ring,
                caution: Color::rgb(0x9D, 0x5D, 0x00),
                critical: Color::rgb(0xC4, 0x2B, 0x1C),
            }
        }
    }
}

pub fn d2d(c: Color) -> D2D1_COLOR_F {
    crate::gfx::color(c)
}

pub struct Formats {
    pub title: IDWriteTextFormat,
    pub body: IDWriteTextFormat,
    pub caption: IDWriteTextFormat,
    pub centered: IDWriteTextFormat,
    /// A key next to the text of a button.
    pub hint: IDWriteTextFormat,
    pub glyph: IDWriteTextFormat,
}

impl Formats {
    pub fn new() -> Result<Formats> {
        // SAFETY: plain DirectWrite factory calls with constant arguments.
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let variable = font_exists(&dwrite, w!("Segoe UI Variable Text"));
            let (display, text) = if variable {
                (
                    w!("Segoe UI Variable Display"),
                    w!("Segoe UI Variable Text"),
                )
            } else {
                (w!("Segoe UI"), w!("Segoe UI"))
            };
            let icons = if font_exists(&dwrite, w!("Segoe Fluent Icons")) {
                w!("Segoe Fluent Icons")
            } else {
                w!("Segoe MDL2 Assets")
            };
            let make = |family: PCWSTR,
                        weight: DWRITE_FONT_WEIGHT,
                        size: f32|
             -> Result<IDWriteTextFormat> {
                let f = dwrite.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )?;
                f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let sign = dwrite.CreateEllipsisTrimmingSign(&f)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                f.SetTrimming(&trimming, &sign)?;
                Ok(f)
            };
            let formats = Formats {
                title: make(display, DWRITE_FONT_WEIGHT_SEMI_BOLD, 28.0)?,
                body: make(text, DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
                caption: make(text, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
                centered: make(text, DWRITE_FONT_WEIGHT_NORMAL, 14.0)?,
                hint: make(text, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
                glyph: make(icons, DWRITE_FONT_WEIGHT_NORMAL, 12.0)?,
            };
            for f in [&formats.centered, &formats.glyph] {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            formats
                .hint
                .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING)?;
            Ok(formats)
        }
    }
}

pub fn font_exists(dwrite: &IDWriteFactory, family: PCWSTR) -> bool {
    let mut collection = None;
    // SAFETY: plain queries.
    unsafe {
        if dwrite
            .GetSystemFontCollection(&mut collection, false)
            .is_err()
        {
            return false;
        }
        let (mut index, mut found) = (0, BOOL(0));
        collection.is_some_and(|c| {
            c.FindFamilyName(family, &mut index, &mut found).is_ok() && found.as_bool()
        })
    }
}

/// The drawing surface of a window. The target takes memory: it is created
/// when the window is first drawn.
pub struct Canvas {
    hwnd: HWND,
    factory: ID2D1Factory,
    target: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
    formats: Formats,
}

impl Canvas {
    pub fn new(hwnd: HWND) -> Result<Canvas> {
        Ok(Canvas {
            hwnd,
            // SAFETY: creates a factory owned by the canvas.
            factory: unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? },
            target: None,
            formats: Formats::new()?,
        })
    }

    /// Pixels per DIP of the window.
    pub fn scale(&self) -> f32 {
        // SAFETY: plain query.
        unsafe { GetDpiForWindow(self.hwnd) as f32 / 96.0 }
    }

    /// The window has a new size, in pixels.
    pub fn resize(&self, width: u32, height: u32) {
        if let Some((target, _)) = &self.target {
            // SAFETY: resizes this window's target.
            unsafe {
                let _ = target.Resize(&D2D_SIZE_U { width, height });
            }
        }
    }

    /// Drops the target; the next drawing creates it for the current DPI.
    pub fn reset(&mut self) {
        self.target = None;
    }

    pub fn draw(&mut self, draw: impl FnOnce(&Painter)) -> Result<()> {
        if self.target.is_none() {
            self.target = Some(self.create_target()?);
        }
        let Some((target, brush)) = &self.target else {
            return Ok(());
        };
        let painter = Painter {
            target,
            brush,
            formats: &self.formats,
        };
        // SAFETY: one BeginDraw/EndDraw pair on this thread's target.
        unsafe { target.BeginDraw() };
        draw(&painter);
        // SAFETY: closes the BeginDraw above.
        if unsafe { target.EndDraw(None, None) }.is_err() {
            // The target is recreated on the next paint.
            self.target = None;
        }
        Ok(())
    }

    fn create_target(&self) -> Result<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)> {
        let dpi = 96.0 * self.scale();
        let mut client = RECT::default();
        // SAFETY: plain query; the target is owned by this window.
        unsafe {
            GetClientRect(self.hwnd, &mut client)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd: self.hwnd,
                pixelSize: D2D_SIZE_U {
                    width: client.right as u32,
                    height: client.bottom as u32,
                },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let target = self.factory.CreateHwndRenderTarget(&props, &hwnd_props)?;
            target.SetDpi(dpi, dpi);
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = target.CreateSolidColorBrush(&d2d(Color::rgb(0, 0, 0)), None)?;
            Ok((target, brush))
        }
    }
}

/// Drawing helpers over one render target.
pub struct Painter<'a> {
    pub target: &'a ID2D1HwndRenderTarget,
    pub brush: &'a ID2D1SolidColorBrush,
    pub formats: &'a Formats,
}

impl Painter<'_> {
    pub fn clear(&self, color: Color) {
        // SAFETY: drawing with resources of this target, inside BeginDraw.
        unsafe { self.target.Clear(Some(&d2d(color))) };
    }

    pub fn fill(&self, r: Rect, color: Color, radius: f32) {
        // SAFETY: drawing with resources of this target, inside BeginDraw.
        unsafe {
            self.brush.SetColor(&d2d(color));
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r.d2d(),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.brush,
            );
        }
    }

    pub fn stroke(&self, r: Rect, color: Color, radius: f32, width: f32) {
        let r = r.inset(width / 2.0);
        // SAFETY: as above.
        unsafe {
            self.brush.SetColor(&d2d(color));
            self.target.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: r.d2d(),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.brush,
                width,
                None,
            );
        }
    }

    pub fn disc(&self, x: f32, y: f32, radius: f32, color: Color) {
        // SAFETY: as above.
        unsafe {
            self.brush.SetColor(&d2d(color));
            self.target.FillEllipse(&ellipse(x, y, radius), self.brush);
        }
    }

    pub fn ring(&self, x: f32, y: f32, radius: f32, color: Color, width: f32) {
        // SAFETY: as above.
        unsafe {
            self.brush.SetColor(&d2d(color));
            self.target
                .DrawEllipse(&ellipse(x, y, radius), self.brush, width, None);
        }
    }

    pub fn text(&self, s: &str, format: &IDWriteTextFormat, r: Rect, color: Color) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: as above.
        unsafe {
            self.brush.SetColor(&d2d(color));
            self.target.DrawText(
                &wide,
                format,
                &r.d2d(),
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    /// A standard button: fill by state, then a 1-DIP border.
    pub fn button(&self, r: Rect, c: &Colors, state: State, border: Color) {
        let fill = match state {
            State::Pressed => c.control_pressed,
            State::Hover => c.control_hover,
            State::Normal | State::Disabled => c.control,
        };
        self.fill(r, fill, 4.0);
        self.stroke(r, border, 4.0, 1.0);
    }
}

pub fn ellipse(x: f32, y: f32, radius: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: windows_numerics::Vector2 { X: x, Y: y },
        radiusX: radius,
        radiusY: radius,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum State {
    Normal,
    Hover,
    Pressed,
    Disabled,
}
