//! Inline images in blocks and in the live grid (FEATURES §20, ARCHITECTURE §18.4).
//!
//! Images are found by their anchor cells: in frozen output through
//! [`tb_term::FrozenLines::images`], on the live screen through
//! [`tb_term::images`]'s anchors. Freed images draw as a one-line stub and their further
//! rows collapse ([`sync_collapsed`]).

use std::sync::Arc;

use tb_app::Hit;
use tb_layout::PaneId;
use tb_scene::{CellMetrics, ImageQuad, ImageSource, Layer, Quad, Rect};
use tb_term::images::{Image, ImagePool, Pixels};
use tb_term::{FrozenLines, Session};

use crate::Tones;

/// Pixels from the pool, handed to the renderer without copying.
struct PixelsSrc(Arc<Pixels>);

impl ImageSource for PixelsSrc {
    fn size(&self) -> (u32, u32) {
        (self.0.w, self.0.h)
    }
    fn rgba(&self) -> &[u8] {
        &self.0.rgba
    }
}

pub(crate) fn image_quad(px: &Arc<Pixels>, rect: Rect, alpha: f32) -> ImageQuad {
    ImageQuad { rect, key: Arc::as_ptr(px) as usize as u64, source: Arc::new(PixelsSrc(px.clone())), alpha }
}

/// What a placement shows.
#[derive(Clone, Debug)]
pub(crate) enum Show {
    Pixels(Arc<Pixels>),
    /// Still decoding: an empty box.
    Loading,
    /// Freed by the pool cap (or undecodable): a one-line stub.
    Stub {
        text: String,
        reload: bool,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct Placed {
    pub rect: Rect,
    pub show: Show,
}

fn mb(bytes: usize) -> String {
    let m = bytes as f64 / (1024.0 * 1024.0);
    if m < 10.0 { format!("{m:.1} MB") } else { format!("{m:.0} MB") }
}

pub(crate) fn stub_text(img: &Image) -> (String, bool) {
    if img.failed {
        return (format!("▨ image could not be shown · {} · {}×{}", img.name, img.w, img.h), false);
    }
    let reload = img.reloadable();
    let tail = if reload { "reload" } else { "sent inline, can't reload" };
    (format!("▨ freed image · {} · {}×{} · {} · {tail}", img.name, img.w, img.h, mb(img.decoded_bytes())), reload)
}

/// The image's box: `cols`×`rows` cells at (`x`, `y`), scaled down to fit `max_w`
/// (FEATURES §20.5), keeping the image's aspect ratio.
pub(crate) fn fit(x: f32, y: f32, cols: u16, rows: u16, img: &Image, max_w: f32, cell: CellMetrics) -> Rect {
    let box_w = (cols as f32 * cell.width).min(max_w.max(cell.width));
    let box_h = rows as f32 * cell.height;
    let aspect = img.h as f32 / img.w.max(1) as f32;
    let (mut w, mut h) = (box_w, box_w * aspect);
    if h > box_h {
        h = box_h;
        w = h / aspect.max(1e-6);
    }
    Rect::new(x.round(), y.round(), w.round().max(1.0), h.round().max(1.0))
}

/// Collapse the further rows of freed images in every block of `s` (FEATURES §20.3).
/// Cheap when nothing changed: a lock and a comparison per block with images.
pub(crate) fn sync_collapsed(s: &Session) {
    if !s.blocks.iter().any(|b| !b.out.images().is_empty()) {
        return;
    }
    let pool = s.img.pool().lock().unwrap();
    for b in &s.blocks {
        let refs = b.out.images();
        if refs.is_empty() {
            continue;
        }
        let ranges: Vec<(u32, u32)> = refs
            .iter()
            .filter_map(|r| {
                let (p, img) = pool.placed(r.placement)?;
                let gone = img.freed() || img.failed;
                (gone && p.rows > 1).then_some((r.line + 1, p.rows as u32 - 1))
            })
            .collect();
        b.out.set_collapsed(ranges);
    }
}

/// Image anchors covering `line` of `out`: refs with `r.line <= line < r.line + rows`.
fn covering(out: &FrozenLines, line: usize, pool: &ImagePool) -> Vec<(tb_term::ImageRef, u16, u16)> {
    let refs = out.images();
    let end = refs.partition_point(|r| r.line as usize <= line);
    refs[..end]
        .iter()
        .rev()
        .take(8)
        .filter_map(|r| {
            let p = pool.placement(r.placement)?;
            ((r.line as usize + p.rows as usize) > line).then_some((*r, p.cols, p.rows))
        })
        .collect()
}

/// Images in the planned rows of the block list (plus their hits).
pub(crate) fn plan_list(plan: &mut crate::list::Plan, s: &Session, list: Rect, cell: CellMetrics, pane: PaneId) {
    if !s.blocks.iter().any(|b| !b.out.images().is_empty()) {
        return;
    }
    let mut pool = s.img.pool().lock().unwrap();
    let mut seen: Vec<u32> = Vec::new();
    let mut touched = Vec::new();
    for row in &plan.rows {
        let crate::list::Kind::Line { line, numbered, .. } = row.kind else { continue };
        let b = &s.blocks[row.b];
        if b.out.images().is_empty() {
            continue;
        }
        for (r, cols, rows) in covering(&b.out, line, &pool) {
            if seen.contains(&r.placement) {
                continue;
            }
            seen.push(r.placement);
            let Some((_, img)) = pool.placed(r.placement) else { continue };
            let xb = list.x + if numbered { crate::list::NUM_CELLS as f32 * cell.width } else { 0.0 };
            let x = xb + r.col as f32 * cell.width;
            let max_w = list.x + list.w - x;
            let show = if let Some(px) = &img.pixels {
                touched.push(img.id);
                Show::Pixels(px.clone())
            } else if img.decoding {
                Show::Loading
            } else {
                let (text, reload) = stub_text(img);
                Show::Stub { text, reload }
            };
            let rect = match &show {
                // A stub is one row at the anchor, which must be in view (its further rows
                // are collapsed, so the anchor is the row itself).
                Show::Stub { .. } => {
                    if line != r.line as usize {
                        continue;
                    }
                    Rect::new(x, row.y, max_w, cell.height)
                }
                _ => {
                    let y = row.y - (line - r.line as usize) as f32 * cell.height;
                    fit(x, y, cols, rows, img, max_w, cell)
                }
            };
            let hit = match &show {
                Show::Stub { reload: true, .. } => Hit::ImageReload(pane, img.id),
                Show::Stub { .. } => Hit::Block(pane, b.id, tb_app::BlockPart::Area),
                _ => Hit::Image(pane, b.id, img.id),
            };
            if rect.y + rect.h > list.y && rect.y < list.y + list.h {
                plan.hits.push((rect, hit));
            }
            plan.images.push(Placed { rect, show });
        }
    }
    for id in touched {
        pool.touch(id);
    }
}

/// Draw the images of a plan into `layer` (under the text: images, then glyphs).
pub(crate) fn draw_list(layer: &mut Layer, plan: &crate::list::Plan, cell: CellMetrics, small: CellMetrics, t: &Tones) {
    for im in &plan.images {
        match &im.show {
            Show::Pixels(px) => layer.images.push(image_quad(px, im.rect, 1.0)),
            Show::Loading => layer.quads.push(Quad::rounded(im.rect, t.hover, 4.0)),
            Show::Stub { text, reload } => {
                let ty = im.rect.y + ((cell.height - small.height) / 2.0).round();
                let (head, tail) = match text.strip_suffix("reload") {
                    Some(h) if *reload => (h, "reload"),
                    _ => (text.as_str(), ""),
                };
                let x = crate::small_text(layer, small, im.rect.x, ty, head, t.dim, im.rect.w);
                crate::small_text(layer, small, x, ty, tail, t.accent, im.rect.x + im.rect.w - x);
            }
        }
    }
}

/// Images on the live grid drawn at `origin` (the running block's screen, a full-screen
/// app, or a plain terminal), for its first `rows` rows.
pub(crate) fn draw_grid_images(
    layer: &mut Layer,
    s: &Session,
    origin: (f32, f32),
    rows: usize,
    max_w: f32,
    cell: CellMetrics,
) {
    if s.img.live.is_empty() {
        return;
    }
    let mut pool = s.img.pool().lock().unwrap();
    let mut touched = Vec::new();
    s.emu.visit_anchors(|row, col, id| {
        if row as usize >= rows {
            return;
        }
        let Some((p, img)) = pool.placed(id) else { return };
        let Some(px) = &img.pixels else { return };
        let x = origin.0 + col as f32 * cell.width;
        let y = origin.1 + row as f32 * cell.height;
        let rect = fit(x, y, p.cols, p.rows, img, origin.0 + max_w - x, cell);
        layer.images.push(image_quad(px, rect, 1.0));
        touched.push(img.id);
    });
    for id in touched {
        pool.touch(id);
    }
}

/// The viewer (FEATURES §20.6): where the image goes inside `area`, and what it shows.
pub(crate) struct ViewerLayout {
    pub image: Option<(Rect, Arc<Pixels>)>,
    pub caption: String,
    pub caption_at: (f32, f32),
}

pub(crate) fn viewer_layout(v: &tb_app::ImageView, area: Rect, small: CellMetrics, scale: f32) -> ViewerLayout {
    let pad = (24.0 * scale).round();
    let cap_h = small.height + 12.0 * scale;
    let room = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad - cap_h);
    let pool = ImagePool::global().lock().unwrap();
    let img = pool.image(v.image());
    let n = v.images.len();
    let step = if n > 1 { format!(" · {} / {n} · ← →", v.idx + 1) } else { String::new() };
    let Some(img) = img else {
        return ViewerLayout {
            image: None,
            caption: "image is gone · Esc".into(),
            caption_at: (room.x, room.y + room.h),
        };
    };
    let mode = if v.actual { "1:1 · click to fit" } else { "fit · click for 1:1" };
    let caption = format!("{} · {}×{}{step} · {mode} · Esc closes", img.name, img.w, img.h);
    let Some(px) = img.pixels.clone() else {
        let why = if img.decoding { "loading…".to_string() } else { stub_text(img).0 };
        return ViewerLayout { image: None, caption: format!("{why} · Esc"), caption_at: (room.x, room.y + room.h) };
    };
    let (w, h) = (px.w as f32, px.h as f32);
    let k = if v.actual { 1.0 } else { (room.w / w).min(room.h / h).min(1.0f32.max(scale)) };
    let (dw, dh) = ((w * k).round(), (h * k).round());
    let x = if dw <= room.w { room.x + ((room.w - dw) / 2.0).round() } else { room.x };
    let y = if dh <= room.h { room.y + ((room.h - dh) / 2.0).round() } else { room.y };
    ViewerLayout {
        image: Some((Rect::new(x, y, dw, dh), px)),
        caption,
        caption_at: (room.x, room.y + room.h + 8.0 * scale),
    }
}

pub(crate) fn viewer_hits(l: &ViewerLayout, window: Rect, out: &mut Vec<(Rect, Hit)>) {
    out.push((window, Hit::ImageView(false)));
    if let Some((r, _)) = &l.image {
        out.push((*r, Hit::ImageView(true)));
    }
}

pub(crate) fn draw_viewer(l: &ViewerLayout, window: Rect, area: Rect, small: CellMetrics, t: &Tones) -> Layer {
    let mut layer = Layer { clip: Some(area), ..Default::default() };
    layer.quads.push(Quad::new(window, tb_scene::Rgba::new(0.0, 0.0, 0.0, 0.72)));
    if let Some((r, px)) = &l.image {
        layer.images.push(image_quad(px, *r, 1.0));
    }
    crate::small_text(&mut layer, small, l.caption_at.0, l.caption_at.1, &l.caption, t.dim, area.w);
    layer
}

/// Thumbnails of a block's images for its fold row (FEATURES §20.4): drawn from `x`,
/// at most up to `max_x`. Returns where they end.
pub(crate) fn draw_thumbs(layer: &mut Layer, s: &Session, block: u64, x: f32, y: f32, h: f32, max_x: f32) -> f32 {
    let Some(b) = s.blocks.iter().find(|b| b.id == block) else { return x };
    if b.out.images().is_empty() {
        return x;
    }
    let mut pool = s.img.pool().lock().unwrap();
    let mut at = x;
    let gap = (h / 6.0).round();
    for r in b.out.images().iter().take(12) {
        let Some(p) = pool.placement(r.placement) else { continue };
        let Some(th) = pool.thumb(p.image) else { continue };
        let w = (h * th.w as f32 / th.h.max(1) as f32).round();
        if at + gap + w > max_x {
            break;
        }
        layer.images.push(image_quad(&th, Rect::new(at + gap, y, w, h), 1.0));
        at += gap + w;
    }
    at
}
