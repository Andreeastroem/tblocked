//! Monospace glyphs for the cell grid (ARCHITECTURE §9.5): system font files are
//! memory-mapped (only touched pages count toward RSS), rasterized with swash, and packed
//! into one R8 atlas. macOS: fixed chain SF Mono, then Menlo; then, opened only the first
//! time a character is missing from those, Apple Symbols, Hiragino Sans GB (CJK) and Arial
//! Unicode. Linux: fontconfig's `monospace` in four styles (4 `fc-match` runs at startup);
//! a missing character asks `fc-match` for a font that has it, at most
//! [`FALLBACK_LOOKUPS`] times per run, after checking the fallback faces already open.
//! Shaping (ligatures, complex scripts) is not done yet; colour emoji need the
//! RGBA atlas (ARCHITECTURE §9.5).

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};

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
    px_small: f32,
    pub metrics: CellMetrics,
    /// Distance from the cell top to the baseline.
    pub baseline: f32,
    /// The chrome size ([`FontStyle::small`]).
    pub small_metrics: CellMetrics,
    pub small_baseline: f32,
    cache: HashMap<(char, FontStyle), Option<GlyphEntry>>,
    pub atlas: Atlas,
    fallback: Fallback,
}

/// Chrome text relative to the terminal font (the demo: 12px UI text next to 13px mono).
const SMALL_RATIO: f32 = 0.85;

fn open_face(path: &Path, index: usize, style: FaceStyle, variable_weight: bool) -> Option<FaceFile> {
    let file = File::open(path).ok()?;
    // SAFETY: system font files are not modified while we run.
    let data = unsafe { Mmap::map(&file) }.ok()?;
    let face = FaceFile { data, index, variable_weight, style };
    face.font().is_some().then_some(face)
}

fn covers(face: &FaceFile, ch: char) -> bool {
    face.font().is_some_and(|f| f.charmap().map(ch) != 0)
}

#[cfg(target_os = "macos")]
const FALLBACK: &[(&str, usize)] = &[
    ("/System/Library/Fonts/Apple Symbols.ttf", 0),
    ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
    ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
];

#[cfg(target_os = "macos")]
const NO_FONT: &str = "no usable monospace font found (SF Mono or Menlo)";

#[cfg(target_os = "macos")]
fn primary_faces() -> Vec<FaceFile> {
    const CANDIDATES: &[(&str, usize, FaceStyle, bool)] = &[
        ("/System/Library/Fonts/SFNSMono.ttf", 0, FaceStyle::VarUpright, true),
        ("/System/Library/Fonts/SFNSMonoItalic.ttf", 0, FaceStyle::VarItalic, true),
        ("/System/Library/Fonts/Menlo.ttc", 0, FaceStyle::Regular, false),
        ("/System/Library/Fonts/Menlo.ttc", 1, FaceStyle::Bold, false),
        ("/System/Library/Fonts/Menlo.ttc", 2, FaceStyle::Italic, false),
        ("/System/Library/Fonts/Menlo.ttc", 3, FaceStyle::BoldItalic, false),
    ];
    let open =
        |&(path, index, style, var): &(&str, usize, FaceStyle, bool)| open_face(Path::new(path), index, style, var);
    CANDIDATES.iter().filter_map(open).collect()
}

/// Linux: lookups of fonts for missing characters per run. Each is one `fc-match` process
/// (a few ms), so a stream of unusual characters cannot stall rendering for long.
#[cfg(not(target_os = "macos"))]
const FALLBACK_LOOKUPS: usize = 64;

#[cfg(not(target_os = "macos"))]
const NO_FONT: &str = "no usable monospace font found (fontconfig: `fc-match monospace`; is fontconfig installed?)";

/// `fc-match <pattern>` → the best font file and its index in a collection.
#[cfg(not(target_os = "macos"))]
fn fc_match(pattern: &str) -> Option<(PathBuf, usize)> {
    let out = std::process::Command::new("fc-match").args(["-f", "%{file}\n%{index}", pattern]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?;
    let (file, index) = s.split_once('\n')?;
    (!file.is_empty()).then(|| (PathBuf::from(file), index.trim().parse().unwrap_or(0)))
}

#[cfg(not(target_os = "macos"))]
fn primary_faces() -> Vec<FaceFile> {
    let styles = [
        ("monospace", FaceStyle::Regular),
        ("monospace:bold", FaceStyle::Bold),
        ("monospace:italic", FaceStyle::Italic),
        ("monospace:bold:italic", FaceStyle::BoldItalic),
    ];
    let mut seen = HashSet::new();
    let mut faces = Vec::new();
    for (pattern, style) in styles {
        // Fontconfig returns the nearest font even without a real bold or italic: skip a
        // file already used for another style (that style then falls back to it anyway).
        let Some((path, index)) = fc_match(pattern) else { continue };
        if !seen.insert((path.clone(), index)) {
            continue;
        }
        let Some(mut face) = open_face(&path, index, style, false) else { continue };
        // A variable font serves bold through its weight axis.
        face.variable_weight =
            face.font().is_some_and(|f| f.variations().any(|v| v.tag() == swash::tag_from_bytes(b"wght")));
        if face.variable_weight {
            face.style = match style {
                FaceStyle::Regular => FaceStyle::VarUpright,
                FaceStyle::Italic => FaceStyle::VarItalic,
                s => s,
            };
        }
        faces.push(face);
    }
    faces
}

/// Faces for characters the primary faces lack, opened on first need.
#[derive(Default)]
struct Fallback {
    faces: Vec<FaceFile>,
    /// Files already opened or found unusable.
    tried: HashSet<(PathBuf, usize)>,
    /// macOS: the next entry of [`FALLBACK`] to open. Linux: `fc-match` lookups made.
    next: usize,
}

impl Fallback {
    /// The index in `faces` of a face that has `ch`, opening more faces if needed.
    fn find(&mut self, ch: char) -> Option<usize> {
        if let Some(i) = self.faces.iter().position(|f| covers(f, ch)) {
            return Some(i);
        }
        let mut asked = false;
        while let Some((path, index)) = self.next_candidate(ch, &mut asked) {
            if !self.tried.insert((path.clone(), index)) {
                continue;
            }
            let Some(face) = open_face(&path, index, FaceStyle::Regular, false) else { continue };
            let hit = covers(&face, ch);
            self.faces.push(face);
            if hit {
                return Some(self.faces.len() - 1);
            }
        }
        None
    }

    #[cfg(target_os = "macos")]
    fn next_candidate(&mut self, _ch: char, _asked: &mut bool) -> Option<(PathBuf, usize)> {
        let &(path, index) = FALLBACK.get(self.next)?;
        self.next += 1;
        Some((PathBuf::from(path), index))
    }

    /// One lookup per miss; the cell grid prefers monospace, and colour (bitmap) fonts are
    /// skipped since the atlas is single-channel.
    #[cfg(not(target_os = "macos"))]
    fn next_candidate(&mut self, ch: char, asked: &mut bool) -> Option<(PathBuf, usize)> {
        if *asked || self.next >= FALLBACK_LOOKUPS {
            return None;
        }
        *asked = true;
        self.next += 1;
        fc_match(&format!("monospace:color=false:charset={:x}", ch as u32))
    }
}

impl Fonts {
    pub fn new(size_pt: f32, scale: f32) -> Result<Fonts, String> {
        let faces = primary_faces();
        if faces.is_empty() {
            return Err(NO_FONT.into());
        }
        let px = size_pt * scale;
        let px_small = (size_pt * SMALL_RATIO * scale).round();
        let measure = |px: f32| {
            let font = faces[0].font().unwrap();
            let m = font.metrics(&[]).scale(px);
            let zero = font.charmap().map('0');
            let advance = font.glyph_metrics(&[]).scale(px).advance_width(zero);
            let height = (m.ascent + m.descent + m.leading).ceil();
            let baseline = (m.ascent + m.leading / 2.0).round();
            (CellMetrics { width: advance.round().max(1.0), height }, baseline)
        };
        let (metrics, baseline) = measure(px);
        let (small_metrics, small_baseline) = measure(px_small);
        Ok(Fonts {
            faces,
            ctx: ScaleContext::new(),
            px,
            px_small,
            metrics,
            baseline,
            small_metrics,
            small_baseline,
            cache: HashMap::new(),
            atlas: Atlas::new(1024),
            fallback: Fallback::default(),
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
            if self.faces[i].font()?.charmap().map(ch) != 0 {
                return self.rasterize_with(i, None, ch, style);
            }
        }
        let k = self.fallback.find(ch)?;
        self.rasterize_with(usize::MAX, Some(k), ch, style)
    }

    fn rasterize_with(
        &mut self,
        primary: usize,
        fallback: Option<usize>,
        ch: char,
        style: FontStyle,
    ) -> Option<GlyphEntry> {
        {
            let face = match fallback {
                Some(k) => &self.fallback.faces[k],
                None => &self.faces[primary],
            };
            let font = face.font()?;
            let gid: GlyphId = font.charmap().map(ch);
            let weight = if style.bold { 700.0 } else { 400.0 };
            let vars: &[(&str, f32)] = if face.variable_weight { &[("wght", weight)] } else { &[] };
            let px = if style.small { self.px_small } else { self.px };
            let mut scaler = self.ctx.builder(font).size(px).hint(true).variations(vars.iter().copied()).build();
            let image = Render::new(&[Source::Outline]).format(Format::Alpha).render(&mut scaler, gid)?;
            if image.content != Content::Mask || image.placement.width == 0 || image.placement.height == 0 {
                return None;
            }
            let (w, h) = (image.placement.width, image.placement.height);
            let (x, y) = self.atlas.alloc(w, h)?;
            self.atlas.write(x, y, w, h, &image.data);
            let size = self.atlas.size as f32;
            Some(GlyphEntry {
                uv: [x as f32 / size, y as f32 / size, (x + w) as f32 / size, (y + h) as f32 / size],
                left: image.placement.left as f32,
                top: image.placement.top as f32,
                width: w as f32,
                height: h as f32,
            })
        }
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
        let mut f = Fonts::new(13.0, 2.0).expect("a monospace font (SF Mono or Menlo on macOS, fontconfig's on Linux)");
        assert!(f.metrics.width >= 10.0 && f.metrics.height >= 20.0, "{:?}", f.metrics);
        assert!(f.glyph('A', FontStyle::default()).is_some());
        assert!(f.glyph(' ', FontStyle::default()).is_none());
        assert!(f.glyph('A', FontStyle { bold: true, ..Default::default() }).is_some());
        assert!(f.small_metrics.width < f.metrics.width);
        assert!(f.glyph('A', FontStyle::SMALL).is_some());
        assert!(f.glyph('─', FontStyle::default()).is_some(), "box drawing");
        assert!(f.glyph('⎇', FontStyle::default()).is_some(), "symbol fallback");
        assert!(f.glyph('世', FontStyle::default()).is_some(), "CJK fallback");
    }
}
