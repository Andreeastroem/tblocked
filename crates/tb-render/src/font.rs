//! Monospace glyphs for the cell grid (ARCHITECTURE §9.5): system font files are
//! memory-mapped (only touched pages count toward RSS), rasterized with swash, and packed
//! into one R8 atlas. Phase 0 has a fixed fallback chain: SF Mono, then Menlo.
//! Shaping and wider fallback (cosmic-text) arrive with the editor in Phase 1.

use std::collections::HashMap;
use std::fs::File;

use memmap2::Mmap;
use swash::scale::{Render, ScaleContext, Source, image::Content};
use swash::zeno::Format;
use swash::{FontRef, GlyphId};
use tb_scene::{CellMetrics, FontStyle};

struct FaceFile {
    data: Mmap,
    /// Index inside a collection (.ttc).
    index: usize,
    /// Variable font with a weight axis: bold = wght 700.
    variable_weight: bool,
    style: FaceStyle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FaceStyle {
    Regular,
    Bold,
    Italic,
    BoldItalic,
    /// Variable upright face (serves regular + bold).
    VarUpright,
    /// Variable italic face (serves italic + bold italic).
    VarItalic,
}

impl FaceStyle {
    fn serves(self, s: FontStyle) -> bool {
        match self {
            FaceStyle::Regular => !s.bold && !s.italic,
            FaceStyle::Bold => s.bold && !s.italic,
            FaceStyle::Italic => !s.bold && s.italic,
            FaceStyle::BoldItalic => s.bold && s.italic,
            FaceStyle::VarUpright => !s.italic,
            FaceStyle::VarItalic => s.italic,
        }
    }
}

impl FaceFile {
    fn font(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(&self.data, self.index)
    }
}

/// A rasterized glyph's place in the atlas and its offset from the cell's baseline origin.
#[derive(Clone, Copy, Debug)]
pub struct GlyphEntry {
    pub uv: [f32; 4],
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

pub struct Fonts {
    faces: Vec<FaceFile>,
    ctx: ScaleContext,
    px: f32,
    pub metrics: CellMetrics,
    /// Distance from the cell top to the baseline.
    pub baseline: f32,
    cache: HashMap<(char, FontStyle), Option<GlyphEntry>>,
    pub atlas: Atlas,
}

const CANDIDATES: &[(&str, usize, FaceStyle, bool)] = &[
    ("/System/Library/Fonts/SFNSMono.ttf", 0, FaceStyle::VarUpright, true),
    ("/System/Library/Fonts/SFNSMonoItalic.ttf", 0, FaceStyle::VarItalic, true),
    ("/System/Library/Fonts/Menlo.ttc", 0, FaceStyle::Regular, false),
    ("/System/Library/Fonts/Menlo.ttc", 1, FaceStyle::Bold, false),
    ("/System/Library/Fonts/Menlo.ttc", 2, FaceStyle::Italic, false),
    ("/System/Library/Fonts/Menlo.ttc", 3, FaceStyle::BoldItalic, false),
];

impl Fonts {
    pub fn new(size_pt: f32, scale: f32) -> Result<Fonts, String> {
        let mut faces = Vec::new();
        for &(path, index, style, variable_weight) in CANDIDATES {
            let Ok(file) = File::open(path) else { continue };
            // SAFETY: system font files are not modified while we run.
            let Ok(data) = (unsafe { Mmap::map(&file) }) else { continue };
            let face = FaceFile { data, index, variable_weight, style };
            if face.font().is_some() {
                faces.push(face);
            }
        }
        if faces.is_empty() {
            return Err("no usable monospace font found (SF Mono or Menlo)".into());
        }
        let px = size_pt * scale;
        let (metrics, baseline) = {
            let font = faces[0].font().unwrap();
            let m = font.metrics(&[]).scale(px);
            let zero = font.charmap().map('0');
            let advance = font.glyph_metrics(&[]).scale(px).advance_width(zero);
            let height = (m.ascent + m.descent + m.leading).ceil();
            let baseline = (m.ascent + m.leading / 2.0).round();
            (CellMetrics { width: advance.round().max(1.0), height }, baseline)
        };
        Ok(Fonts {
            faces,
            ctx: ScaleContext::new(),
            px,
            metrics,
            baseline,
            cache: HashMap::new(),
            atlas: Atlas::new(1024),
        })
    }

    /// The atlas entry for `ch`, rasterizing on first use. `None` for blank glyphs and
    /// characters no face covers.
    pub fn glyph(&mut self, ch: char, style: FontStyle) -> Option<GlyphEntry> {
        if let Some(e) = self.cache.get(&(ch, style)) {
            return *e;
        }
        let entry = self.rasterize(ch, style);
        if entry.is_none() && self.atlas.full {
            // Atlas full: start over (rare; Phase 0 keeps one fixed-size atlas).
            self.cache.clear();
            self.atlas.reset();
            let entry = self.rasterize(ch, style);
            self.cache.insert((ch, style), entry);
            return entry;
        }
        self.cache.insert((ch, style), entry);
        entry
    }

    fn rasterize(&mut self, ch: char, style: FontStyle) -> Option<GlyphEntry> {
        // Prefer a face built for this style; fall back to any face with the glyph.
        let order = (0..self.faces.len())
            .filter(|&i| self.faces[i].style.serves(style))
            .chain((0..self.faces.len()).filter(|&i| !self.faces[i].style.serves(style)));
        for i in order {
            let face = &self.faces[i];
            let font = face.font()?;
            let gid: GlyphId = font.charmap().map(ch);
            if gid == 0 {
                continue;
            }
            let weight = if style.bold { 700.0 } else { 400.0 };
            let vars: &[(&str, f32)] = if face.variable_weight { &[("wght", weight)] } else { &[] };
            let mut scaler = self.ctx.builder(font).size(self.px).hint(true).variations(vars.iter().copied()).build();
            let image = Render::new(&[Source::Outline]).format(Format::Alpha).render(&mut scaler, gid)?;
            if image.content != Content::Mask || image.placement.width == 0 || image.placement.height == 0 {
                return None;
            }
            let (w, h) = (image.placement.width, image.placement.height);
            let (x, y) = self.atlas.alloc(w, h)?;
            self.atlas.write(x, y, w, h, &image.data);
            let size = self.atlas.size as f32;
            return Some(GlyphEntry {
                uv: [x as f32 / size, y as f32 / size, (x + w) as f32 / size, (y + h) as f32 / size],
                left: image.placement.left as f32,
                top: image.placement.top as f32,
                width: w as f32,
                height: h as f32,
            });
        }
        None
    }
}

/// A shelf-packed single-channel atlas. CPU copy plus a list of dirty regions that the
/// renderer uploads before drawing.
pub struct Atlas {
    pub size: u32,
    pub pixels: Vec<u8>,
    shelf_x: u32,
    shelf_y: u32,
    shelf_h: u32,
    pub dirty: bool,
    full: bool,
}

impl Atlas {
    fn new(size: u32) -> Atlas {
        Atlas {
            size,
            pixels: vec![0; (size * size) as usize],
            shelf_x: 1,
            shelf_y: 1,
            shelf_h: 0,
            dirty: true,
            full: false,
        }
    }

    fn reset(&mut self) {
        *self = Atlas::new(self.size);
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        const PAD: u32 = 1;
        if self.shelf_x + w + PAD > self.size {
            self.shelf_y += self.shelf_h + PAD;
            self.shelf_x = 1;
            self.shelf_h = 0;
        }
        if self.shelf_y + h + PAD > self.size || w + 2 * PAD > self.size {
            self.full = true;
            return None;
        }
        let pos = (self.shelf_x, self.shelf_y);
        self.shelf_x += w + PAD;
        self.shelf_h = self.shelf_h.max(h);
        Some(pos)
    }

    fn write(&mut self, x: u32, y: u32, w: u32, h: u32, data: &[u8]) {
        for row in 0..h {
            let src = (row * w) as usize;
            let dst = ((y + row) * self.size + x) as usize;
            self.pixels[dst..dst + w as usize].copy_from_slice(&data[src..src + w as usize]);
        }
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_system_mono_font_and_rasterizes() {
        let mut f = Fonts::new(13.0, 2.0).expect("SF Mono or Menlo present on macOS");
        assert!(f.metrics.width >= 10.0 && f.metrics.height >= 20.0, "{:?}", f.metrics);
        assert!(f.glyph('A', FontStyle::default()).is_some());
        assert!(f.glyph(' ', FontStyle::default()).is_none());
        assert!(f.glyph('A', FontStyle { bold: true, italic: false }).is_some());
        assert!(f.glyph('─', FontStyle::default()).is_some(), "box drawing");
    }
}
