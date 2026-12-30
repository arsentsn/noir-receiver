//! Drawing into a window with Direct2D and DirectWrite. Lengths are in DIPs; the target carries
//! the scale.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows_numerics::{Matrix3x2, Vector2};

use crate::art::Art;

pub type Rgba = D2D1_COLOR_F;

pub const fn rgba(rgb: u32, a: f32) -> Rgba {
    Rgba {
        r: ((rgb >> 16) & 255) as f32 / 255.0,
        g: ((rgb >> 8) & 255) as f32 / 255.0,
        b: (rgb & 255) as f32 / 255.0,
        a,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Rect { x, y, w, h }
    }

    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn inset(&self, by: f32) -> Rect {
        Rect::new(self.x + by, self.y + by, self.w - 2.0 * by, self.h - 2.0 * by)
    }

    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Strong,
    Body,
    Caption,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Fit {
    /// One line, ending in an ellipsis when it does not fit.
    Line,
    Centred,
    Wrap,
}

/// What every window shares.
pub struct Graphics {
    d2d: ID2D1Factory,
    write: IDWriteFactory,
    formats: HashMap<Font, IDWriteTextFormat>,
}

impl Graphics {
    pub fn new() -> Result<Self> {
        unsafe {
            let d2d = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            // Windows 11's face where there is one; it is not on Windows 10.
            let mut fonts = None;
            write.GetSystemFontCollection(&mut fonts, false)?;
            let has = |name: PCWSTR| {
                let (mut index, mut exists) = (0, false.into());
                fonts.as_ref().is_some_and(|f| {
                    f.FindFamilyName(name, &mut index, &mut exists).is_ok() && exists.as_bool()
                })
            };
            let family = if has(w!("Segoe UI Variable Text")) {
                w!("Segoe UI Variable Text")
            } else {
                w!("Segoe UI")
            };
            let mut formats = HashMap::new();
            for (font, weight, size) in [
                (Font::Strong, DWRITE_FONT_WEIGHT_SEMI_BOLD, 14.0),
                (Font::Body, DWRITE_FONT_WEIGHT_NORMAL, 14.0),
                (Font::Caption, DWRITE_FONT_WEIGHT_NORMAL, 12.0),
            ] {
                let format = write.CreateTextFormat(
                    family,
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!(""),
                )?;
                formats.insert(font, format);
            }
            Ok(Graphics { d2d, write, formats })
        }
    }

    fn layout(&self, text: &str, font: Font, width: f32, fit: Fit) -> Result<IDWriteTextLayout> {
        let text = HSTRING::from(text);
        unsafe {
            let format = &self.formats[&font];
            let layout = self.write.CreateTextLayout(&text, format, width.max(0.0), 10_000.0)?;
            if fit != Fit::Wrap {
                layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    ..Default::default()
                };
                let sign = self.write.CreateEllipsisTrimmingSign(format)?;
                layout.SetTrimming(&trimming, &sign)?;
            }
            if fit == Fit::Centred {
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            Ok(layout)
        }
    }

    /// The width and height `text` takes when it is given `width`.
    pub fn measure(&self, text: &str, font: Font, width: f32, fit: Fit) -> (f32, f32) {
        let mut m = DWRITE_TEXT_METRICS::default();
        let measured = self
            .layout(text, font, width, fit)
            .and_then(|layout| unsafe { layout.GetMetrics(&mut m) });
        match measured {
            Ok(()) => (m.widthIncludingTrailingWhitespace, m.height),
            Err(_) => (0.0, 0.0),
        }
    }
}

pub struct Canvas {
    target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    /// The last cover drawn, uploaded once.
    cover: RefCell<Option<(Arc<Art>, ID2D1Bitmap)>>,
}

impl Canvas {
    pub fn new(g: &Graphics, hwnd: HWND, width: u32, height: u32, scale: f32) -> Result<Self> {
        unsafe {
            let target = g.d2d.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    dpiX: 96.0 * scale,
                    dpiY: 96.0 * scale,
                    ..Default::default()
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U { width, height },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                },
            )?;
            let brush = target.CreateSolidColorBrush(&rgba(0, 1.0), None)?;
            Ok(Canvas { target, brush, cover: RefCell::new(None) })
        }
    }

    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        unsafe { self.target.Resize(&D2D_SIZE_U { width, height }) }
    }

    pub fn begin(&self, ground: Rgba) {
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(Some(&ground));
        }
    }

    /// An error means the target is gone (a driver reset, a remote session): make another.
    pub fn end(&self) -> Result<()> {
        unsafe { self.target.EndDraw(None, None) }
    }

    /// Moves everything drawn next down by `y`.
    pub fn shift(&self, y: f32) {
        unsafe { self.target.SetTransform(&Matrix3x2::translation(0.0, y)) }
    }

    fn ink(&self, colour: Rgba) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&colour) };
        &self.brush
    }

    fn rounded(r: Rect, radius: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }
    }

    pub fn fill(&self, r: Rect, radius: f32, colour: Rgba) {
        unsafe { self.target.FillRoundedRectangle(&Self::rounded(r, radius), self.ink(colour)) }
    }

    pub fn outline(&self, r: Rect, radius: f32, width: f32, colour: Rgba) {
        let r = Self::rounded(r.inset(width / 2.0), radius);
        unsafe { self.target.DrawRoundedRectangle(&r, self.ink(colour), width, None) }
    }

    pub fn circle(&self, (x, y): (f32, f32), radius: f32, colour: Rgba) {
        let ellipse =
            D2D1_ELLIPSE { point: Vector2 { X: x, Y: y }, radiusX: radius, radiusY: radius };
        unsafe { self.target.FillEllipse(&ellipse, self.ink(colour)) }
    }

    pub fn polygon(&self, g: &Graphics, points: &[(f32, f32)], colour: Rgba) {
        let points: Vec<_> = points.iter().map(|&(x, y)| Vector2 { X: x, Y: y }).collect();
        let draw = || -> Result<()> {
            unsafe {
                let path = g.d2d.CreatePathGeometry()?;
                let sink = path.Open()?;
                sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_FILLED);
                sink.AddLines(&points[1..]);
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                sink.Close()?;
                self.target.FillGeometry(&path, self.ink(colour), None);
                Ok(())
            }
        };
        let _ = draw();
    }

    /// Draws `text` from the top left of `r` and returns the height it took.
    pub fn text(&self, g: &Graphics, text: &str, font: Font, r: Rect, fit: Fit, colour: Rgba) -> f32 {
        let Ok(layout) = g.layout(text, font, r.w, fit) else { return 0.0 };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            let _ = layout.GetMetrics(&mut m);
            self.target.DrawTextLayout(
                Vector2 { X: r.x, Y: r.y },
                &layout,
                self.ink(colour),
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        m.height
    }

    pub fn clipped(&self, r: Rect, draw: impl FnOnce()) {
        unsafe {
            self.target.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            draw();
            self.target.PopAxisAlignedClip();
        }
    }

    /// The cover filling `r`, cropped to it, with rounded corners.
    pub fn cover(&self, art: &Arc<Art>, r: Rect, radius: f32) -> Result<()> {
        let mut kept = self.cover.borrow_mut();
        if !kept.as_ref().is_some_and(|(of, _)| Arc::ptr_eq(of, art)) {
            let properties = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let bitmap = unsafe {
                self.target.CreateBitmap(
                    D2D_SIZE_U { width: art.width, height: art.height },
                    Some(art.pixels.as_ptr() as *const _),
                    art.width * 4,
                    &properties,
                )?
            };
            *kept = Some((art.clone(), bitmap));
        }
        let bitmap = &kept.as_ref().unwrap().1;
        let (w, h) = (art.width as f32, art.height as f32);
        let scale = (r.w / w).max(r.h / h);
        let brush = unsafe {
            self.target.CreateBitmapBrush(
                bitmap,
                Some(&D2D1_BITMAP_BRUSH_PROPERTIES {
                    interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    ..Default::default()
                }),
                None,
            )?
        };
        unsafe {
            brush.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: r.x + (r.w - w * scale) / 2.0,
                M32: r.y + (r.h - h * scale) / 2.0,
            });
            self.target.FillRoundedRectangle(&Self::rounded(r, radius), &brush);
        }
        Ok(())
    }
}
