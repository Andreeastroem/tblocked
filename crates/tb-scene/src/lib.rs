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
    /// Window opacity: below 1 the desktop and other apps show through the background
    /// (and through everything drawn over it in proportion), inside
    /// [`Scene::see_through`] only.
    pub opacity: f32,
}

/// A glass pane: rounded rect, tinted over whatever lies behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Panel {
    pub rect: Rect,
    pub radius: f32,
    pub tint: Rgba,
    /// How much tint covers what is behind (0 = clear glass, 1 = solid tint).
    pub opacity: f32,
    /// Border colour (alpha included); drawn inside the rect.
    pub border: Rgba,
    pub border_width: f32,
    /// See through to the blurred backdrop ([`Scene::blur`]) instead of the window
    /// background. Only meaningful in layers at or above the blur point.
    pub backdrop: bool,
    /// Overall alpha of the panel (fades, e.g. the magnify backdrop).
    pub alpha: f32,
}

impl Panel {
    pub fn new(rect: Rect, radius: f32, tint: Rgba, opacity: f32) -> Panel {
        Panel { rect, radius, tint, opacity, border: Rgba::default(), border_width: 0.0, backdrop: false, alpha: 1.0 }
    }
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
    /// The smaller chrome size (tab titles, headers, the rail, drawers).
    pub small: bool,
}

impl FontStyle {
    pub const SMALL: FontStyle = FontStyle { bold: false, italic: false, small: true };
}

/// One monospace glyph placed on a cell grid (or a chrome text cell when `style.small`).
/// The renderer resolves the font.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellGlyph {
    /// Top-left corner of the cell.
    pub x: f32,
    pub y: f32,
    pub ch: char,
    pub style: FontStyle,
    pub color: Rgba,
}

/// Decoded pixels the renderer can upload: RGBA8, straight alpha, `w * h * 4` bytes.
/// Implemented outside this crate (by a wrapper over the image pool's pixels), so the
/// scene holds them without copying.
pub trait ImageSource: Send + Sync {
    fn size(&self) -> (u32, u32);
    fn rgba(&self) -> &[u8];
}

/// An image drawn into `rect` (FEATURES §20), scaled with linear filtering.
#[derive(Clone)]
pub struct ImageQuad {
    pub rect: Rect,
    /// Identifies the pixels for the renderer's texture cache: the same key must always
    /// mean the same pixels while they are drawn.
    pub key: u64,
    pub source: std::sync::Arc<dyn ImageSource>,
    pub alpha: f32,
}

impl std::fmt::Debug for ImageQuad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageQuad")
            .field("rect", &self.rect)
            .field("key", &self.key)
            .field("size", &self.source.size())
            .finish()
    }
}

impl PartialEq for ImageQuad {
    fn eq(&self, o: &Self) -> bool {
        self.rect == o.rect && self.key == o.key && self.alpha == o.alpha
    }
}

/// Content clipped to a rectangle, drawn in order: panels, quads, images, then glyphs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layer {
    pub clip: Option<Rect>,
    pub panels: Vec<Panel>,
    pub quads: Vec<Quad>,
    pub images: Vec<ImageQuad>,
    pub glyphs: Vec<CellGlyph>,
}

/// Cell size of the monospace font, in physical pixels. Provided by the renderer, used by
/// the UI for layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
}

/// Blur what lies behind `layers[at..]`: the background plus `layers[..at]`, rendered at
/// reduced resolution and blurred (ARCHITECTURE §9.3 passes 4-5). Panels with `backdrop`
/// sample it. Costs a few small passes, only in frames that ask for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blur {
    pub at: usize,
    /// Radius in physical pixels.
    pub radius: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub background: Background,
    /// Where the background takes [`Background::opacity`] (the pane area); outside it the
    /// background is opaque, so the title bar and rail stay solid. `None` = everywhere.
    pub see_through: Option<Rect>,
    pub layers: Vec<Layer>,
    pub blur: Option<Blur>,
}

impl Scene {
    pub fn new(background: Background) -> Scene {
        Scene { background, see_through: None, layers: Vec::new(), blur: None }
    }
}
