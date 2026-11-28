//! The backend-neutral display list (ARCHITECTURE §3.1). `tb-ui` builds a [`Scene`];
//! `tb-render` is the only crate that turns it into GPU work. No wgpu or winit types here.
//!
//! All coordinates are physical pixels, origin top-left.

/// A colour with straight (non-premultiplied) alpha, components in 0..=1, sRGB-encoded.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self {
        Rgba { r, g, b, a }
    }

    pub fn rgb8(r: u8, g: u8, b: u8) -> Self {
        Rgba::new(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
    }

    pub fn hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#')?;
        let v = u32::from_str_radix(s, 16).ok()?;
        (s.len() == 6).then(|| Rgba::rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    pub fn with_alpha(self, a: f32) -> Self {
        Rgba { a, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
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

    pub fn inset(self, d: f32) -> Rect {
        Rect::new(self.x + d, self.y + d, (self.w - 2.0 * d).max(0.0), (self.h - 2.0 * d).max(0.0))
    }
}

/// The window background (FEATURES §7): evaluated in the shader, never cached at full size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BackgroundKind {
    Solid,
    Linear,
    Mesh,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Background {
    pub kind: BackgroundKind,
    pub colors: [Rgba; 3],
    pub angle_deg: f32,
}

/// A glass pane: rounded rect, tinted over whatever background lies behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub rect: Rect,
    pub radius: f32,
    pub tint: Rgba,
    /// How much tint covers the background (0 = clear glass, 1 = solid tint).
    pub opacity: f32,
    /// Border alpha (white line), 0..1.
    pub border: f32,
    pub border_width: f32,
}

/// A solid rectangle, optionally with rounded corners: cell backgrounds, cursor,
/// underlines, selection, chips.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub rect: Rect,
    pub color: Rgba,
    /// Corner radius in physical pixels (0 = square).
    pub radius: f32,
}

impl Quad {
    pub fn new(rect: Rect, color: Rgba) -> Quad {
        Quad { rect, color, radius: 0.0 }
    }

    pub fn rounded(rect: Rect, color: Rgba, radius: f32) -> Quad {
        Quad { rect, color, radius }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct FontStyle {
    pub bold: bool,
    pub italic: bool,
}

/// One monospace glyph placed on a cell grid. The renderer resolves the font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellGlyph {
    /// Top-left corner of the cell.
    pub x: f32,
    pub y: f32,
    pub ch: char,
    pub style: FontStyle,
    pub color: Rgba,
}

/// Content clipped to a rectangle, drawn in order: quads, then glyphs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    pub clip: Option<Rect>,
    pub quads: Vec<Quad>,
    pub glyphs: Vec<CellGlyph>,
}

/// Cell size of the monospace font, in physical pixels. Provided by the renderer, used by
/// the UI for layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub background: Background,
    pub panels: Vec<Panel>,
    pub layers: Vec<Layer>,
}
