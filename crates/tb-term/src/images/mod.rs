//! Inline images (ARCHITECTURE §18, FEATURES §20): the kitty graphics protocol and
//! iTerm2's `OSC 1337;File=`.
//!
//! - The splitter ([`crate::osc`]) cuts the sequences out of the PTY stream.
//! - [`kitty`] and [`iterm`] turn them into images in the [`ImagePool`] and placements.
//! - A placement is put into the live grid as **marker cells**, one per covered row at the
//!   image's column ([`ANCHOR`] on the first row, [`FILL`] below), coloured with the
//!   placement id. The rows then scroll, freeze, fold and get evicted like any other
//!   output, and drawing finds images by their anchors.
//! - Decoded pixels count against the pool cap; the least recently drawn are freed first.
//!   A freed image keeps its name, size and a small thumbnail.

pub mod iterm;
pub mod kitty;
#[cfg(test)]
mod session_tests;
pub mod state;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::Duration;

/// First row of a placement (Private Use Area, plane 16).
pub const ANCHOR: char = '\u{10FFFD}';
/// Further rows of a placement.
pub const FILL: char = '\u{10FFFC}';

#[inline]
pub fn is_marker(c: char) -> bool {
    c == ANCHOR || c == FILL
}

/// Placement id ⇄ the 24-bit colour of its marker cells.
pub fn id_to_rgb(id: u32) -> (u8, u8, u8) {
    ((id >> 16) as u8, (id >> 8) as u8, id as u8)
}

pub fn rgb_to_id(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// Thumbnail height in pixels (FEATURES §20.4).
pub const THUMB_H: u32 = 96;
/// Largest side we accept, in pixels.
pub const MAX_SIDE: u32 = 16_384;

/// Decoded RGBA8 pixels (straight alpha).
#[derive(Debug)]
pub struct Pixels {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Pixels {
    pub fn bytes(&self) -> usize {
        self.rgba.len()
    }

    /// Box-filter downscale to `w`×`h` (never up).
    pub fn scaled(&self, w: u32, h: u32) -> Pixels {
        let (w, h) = (w.clamp(1, self.w), h.clamp(1, self.h));
        if (w, h) == (self.w, self.h) {
            return Pixels { w, h, rgba: self.rgba.clone() };
        }
        let mut out = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let y0 = (y as u64 * self.h as u64 / h as u64) as u32;
            let y1 = (((y + 1) as u64 * self.h as u64).div_ceil(h as u64) as u32).max(y0 + 1);
            for x in 0..w {
                let x0 = (x as u64 * self.w as u64 / w as u64) as u32;
                let x1 = (((x + 1) as u64 * self.w as u64).div_ceil(w as u64) as u32).max(x0 + 1);
                // Sample at most 8×8 source pixels per output pixel: plenty for a box filter.
                let sy = ((y1 - y0) / 8).max(1);
                let sx = ((x1 - x0) / 8).max(1);
                let mut acc = [0u32; 4];
                let mut n = 0u32;
                let mut yy = y0;
                while yy < y1 {
                    let mut xx = x0;
                    while xx < x1 {
                        let i = ((yy * self.w + xx) * 4) as usize;
                        for k in 0..4 {
                            acc[k] += self.rgba[i + k] as u32;
                        }
                        n += 1;
                        xx += sx;
                    }
                    yy += sy;
                }
                let o = ((y * w + x) * 4) as usize;
                for k in 0..4 {
                    out[o + k] = (acc[k] / n) as u8;
                }
            }
        }
        Pixels { w, h, rgba: out }
    }

    pub fn thumbnail(&self) -> Pixels {
        let h = THUMB_H.min(self.h);
        let w = ((self.w as u64 * h as u64) / self.h.max(1) as u64).max(1) as u32;
        self.scaled(w, h)
    }
}

/// Where an image came from: only files can be read again (FEATURES §20.3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf),
    Inline,
    Shm,
}

/// Encoded image formats we decode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    /// Raw pixels: 3 or 4 bytes per pixel.
    Raw {
        w: u32,
        h: u32,
        bpp: u8,
    },
}

#[derive(Debug)]
pub struct Image {
    pub id: u64,
    pub name: String,
    /// Size as sent (before any downscale to the pane width).
    pub w: u32,
    pub h: u32,
    pub source: Source,
    /// `None` while decoding, after freeing, or if decoding failed.
    pub pixels: Option<Arc<Pixels>>,
    pub thumb: Option<Arc<Pixels>>,
    pub decoding: bool,
    pub failed: bool,
    pub last_used: u64,
    /// Placements showing it, plus references by kitty id from a session.
    refs: u32,
    /// Largest width worth keeping (the pane's width in pixels when it arrived).
    max_w: u32,
}

impl Image {
    pub fn freed(&self) -> bool {
        self.pixels.is_none() && !self.decoding && !self.failed
    }

    /// Bytes the decoded image takes (whether or not it is loaded).
    pub fn decoded_bytes(&self) -> usize {
        let (w, h) = fit_width(self.w, self.h, self.max_w);
        w as usize * h as usize * 4
    }

    pub fn reloadable(&self) -> bool {
        matches!(self.source, Source::File(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub image: u64,
    pub cols: u16,
    pub rows: u16,
}

/// Every image of every pane (FEATURES §20.2). Locked by the IO thread, the decode
/// thread and the UI; never while holding it does anyone take a pane lock.
pub struct ImagePool {
    images: HashMap<u64, Image>,
    placements: HashMap<u32, Placement>,
    next_image: u64,
    next_placement: u32,
    /// Bytes of decoded pixels allowed.
    cap: usize,
    used: usize,
    clock: u64,
    /// Bumped when pixels arrive or are freed: what is drawn changed.
    pub generation: u64,
    /// Off (config): image sequences are ignored, kitty queries answered with an error.
    pub enabled: bool,
    decoder: Option<Sender<Job>>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
    me: Weak<Mutex<ImagePool>>,
}

pub type SharedPool = Arc<Mutex<ImagePool>>;

struct Job {
    id: u64,
    data: Vec<u8>,
    format: Format,
    max_w: u32,
}

pub const DEFAULT_CAP: usize = 32 * 1024 * 1024;

fn fit_width(w: u32, h: u32, max_w: u32) -> (u32, u32) {
    if max_w == 0 || w <= max_w { (w, h) } else { (max_w, ((h as u64 * max_w as u64) / w as u64).max(1) as u32) }
}

impl ImagePool {
    pub fn new_shared(cap: usize) -> SharedPool {
        Arc::new_cyclic(|me| {
            Mutex::new(ImagePool {
                images: HashMap::new(),
                placements: HashMap::new(),
                next_image: 1,
                next_placement: 1,
                cap,
                used: 0,
                clock: 0,
                generation: 0,
                enabled: true,
                decoder: None,
                wake: None,
                me: me.clone(),
            })
        })
    }

    /// The app-wide pool every session uses by default.
    pub fn global() -> &'static SharedPool {
        static POOL: OnceLock<SharedPool> = OnceLock::new();
        POOL.get_or_init(|| ImagePool::new_shared(DEFAULT_CAP))
    }

    /// Called (from any thread) when decoded pixels arrive, so the UI redraws.
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Some(Arc::new(wake));
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
        self.enforce(None);
    }

    /// Decoded bytes held.
    pub fn used(&self) -> usize {
        self.used
    }

    /// Bytes held by thumbnails.
    pub fn thumb_bytes(&self) -> usize {
        self.images.values().filter_map(|i| i.thumb.as_ref()).map(|t| t.bytes()).sum()
    }

    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    pub fn image(&self, id: u64) -> Option<&Image> {
        self.images.get(&id)
    }

    pub fn placement(&self, id: u32) -> Option<Placement> {
        self.placements.get(&id).copied()
    }

    /// The image of placement `id`, if both still exist.
    pub fn placed(&self, id: u32) -> Option<(Placement, &Image)> {
        let p = self.placements.get(&id)?;
        Some((*p, self.images.get(&p.image)?))
    }

    /// The UI drew this image: it becomes the most recently used.
    pub fn touch(&mut self, image: u64) {
        self.clock += 1;
        let c = self.clock;
        if let Some(i) = self.images.get_mut(&image) {
            i.last_used = c;
        }
    }

    /// A new image of `w`×`h` from `source`. Its pixels are decoded on the decode thread
    /// (or right here for raw data); `max_w` is the pane width in pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn insert(
        &mut self,
        name: String,
        source: Source,
        data: Vec<u8>,
        format: Format,
        w: u32,
        h: u32,
        max_w: u32,
    ) -> u64 {
        let id = self.next_image;
        self.next_image += 1;
        self.clock += 1;
        let img = Image {
            id,
            name,
            w,
            h,
            source,
            pixels: None,
            thumb: None,
            decoding: true,
            failed: false,
            last_used: self.clock,
            refs: 0,
            max_w,
        };
        self.images.insert(id, img);
        self.decode(Job { id, data, format, max_w });
        id
    }

    /// Read a freed file image again (FEATURES §20.3). Returns false if it can't be.
    pub fn reload(&mut self, id: u64) -> bool {
        let Some(img) = self.images.get_mut(&id) else { return false };
        let Source::File(path) = img.source.clone() else { return false };
        if img.pixels.is_some() || img.decoding {
            return true;
        }
        let Ok(data) = std::fs::read(&path) else { return false };
        let Some((format, _, _)) = sniff(&data) else { return false };
        img.decoding = true;
        img.failed = false;
        let max_w = img.max_w;
        self.clock += 1;
        img.last_used = self.clock;
        self.decode(Job { id, data, format, max_w });
        true
    }

    fn decode(&mut self, mut job: Job) {
        // Raw pixels need no real decoding: convert inline.
        if let Format::Raw { .. } = job.format {
            let res = decode(&job.data, job.format, job.max_w);
            self.finish_decode(job.id, res);
            return;
        }
        if let Some(tx) = &self.decoder {
            match tx.send(job) {
                Ok(()) => return,
                Err(e) => {
                    self.decoder = None;
                    job = e.0;
                }
            }
        }
        let (tx, rx) = channel();
        let me = self.me.clone();
        match std::thread::Builder::new().name("tb-decode".into()).spawn(move || decode_thread(rx, me)) {
            Ok(_) => {
                let _ = tx.send(job);
                self.decoder = Some(tx);
            }
            Err(_) => {
                let res = decode(&job.data, job.format, job.max_w);
                self.finish_decode(job.id, res);
            }
        }
    }

    fn finish_decode(&mut self, id: u64, res: Option<Pixels>) {
        let Some(img) = self.images.get_mut(&id) else { return };
        img.decoding = false;
        match res {
            Some(px) => {
                self.used += px.bytes();
                img.pixels = Some(Arc::new(px));
                self.clock += 1;
                img.last_used = self.clock;
                self.enforce(Some(id));
            }
            None => img.failed = true,
        }
        self.generation += 1;
        if let Some(w) = &self.wake {
            w();
        }
    }

    /// Free the least recently used pixels until under the cap (never `keep`).
    fn enforce(&mut self, keep: Option<u64>) {
        while self.used > self.cap {
            let victim = self
                .images
                .values()
                .filter(|i| i.pixels.is_some() && Some(i.id) != keep)
                .min_by_key(|i| i.last_used)
                .map(|i| i.id);
            let Some(v) = victim else { break };
            self.free_pixels(v);
        }
    }

    fn free_pixels(&mut self, id: u64) {
        let Some(img) = self.images.get_mut(&id) else { return };
        if let Some(px) = img.pixels.take() {
            if img.thumb.is_none() {
                img.thumb = Some(Arc::new(px.thumbnail()));
            }
            self.used -= px.bytes().min(self.used);
            self.generation += 1;
        }
    }

    /// The thumbnail of an image, made now if it has pixels but no thumbnail yet.
    pub fn thumb(&mut self, id: u64) -> Option<Arc<Pixels>> {
        let img = self.images.get_mut(&id)?;
        if img.thumb.is_none()
            && let Some(px) = &img.pixels
        {
            img.thumb = Some(Arc::new(px.thumbnail()));
        }
        img.thumb.clone()
    }

    /// A new placement of `image`, `cols`×`rows` cells.
    pub fn place(&mut self, image: u64, cols: u16, rows: u16) -> Option<u32> {
        let img = self.images.get_mut(&image)?;
        img.refs += 1;
        let mut id = self.next_placement;
        while id == 0 || self.placements.contains_key(&id) {
            id = (id + 1) & 0xFF_FFFF;
        }
        self.next_placement = (id + 1) & 0xFF_FFFF;
        self.placements.insert(id, Placement { image, cols, rows });
        Some(id)
    }

    /// Drop a placement; an image nobody refers to any more goes too.
    pub fn release_placement(&mut self, id: u32) {
        if let Some(p) = self.placements.remove(&id) {
            self.unref(p.image);
        }
    }

    /// A session holds an image by kitty id.
    pub fn add_ref(&mut self, image: u64) {
        if let Some(i) = self.images.get_mut(&image) {
            i.refs += 1;
        }
    }

    pub fn unref(&mut self, image: u64) {
        let Some(img) = self.images.get_mut(&image) else { return };
        img.refs = img.refs.saturating_sub(1);
        if img.refs == 0 {
            let img = self.images.remove(&image).unwrap();
            if let Some(px) = img.pixels {
                self.used -= px.bytes().min(self.used);
            }
            self.generation += 1;
        }
    }
}

fn decode_thread(rx: Receiver<Job>, pool: Weak<Mutex<ImagePool>>) {
    loop {
        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(job) => {
                let res = decode(&job.data, job.format, job.max_w);
                drop(job.data);
                let Some(pool) = pool.upgrade() else { return };
                pool.lock().unwrap().finish_decode(job.id, res);
            }
            Err(RecvTimeoutError::Timeout) => {
                // Idle: exit. Jobs are sent under the pool lock, so checking for one
                // under the same lock loses nothing.
                let Some(pool) = pool.upgrade() else { return };
                let mut p = pool.lock().unwrap();
                if let Ok(job) = rx.try_recv() {
                    drop(p);
                    let res = decode(&job.data, job.format, job.max_w);
                    pool.lock().unwrap().finish_decode(job.id, res);
                    continue;
                }
                p.decoder = None;
                return;
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Format and size from the first bytes of an encoded image.
pub fn sniff(data: &[u8]) -> Option<(Format, u32, u32)> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.len() >= 24 {
        let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
        let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
        return valid(w, h).then_some((Format::Png, w, h));
    }
    if data.starts_with(&[0xFF, 0xD8]) {
        let mut d = zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(data));
        d.decode_headers().ok()?;
        let (w, h) = d.dimensions()?;
        let (w, h) = (w as u32, h as u32);
        return valid(w, h).then_some((Format::Jpeg, w, h));
    }
    None
}

fn valid(w: u32, h: u32) -> bool {
    (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h)
}

/// Decode to RGBA, downscaled to at most `max_w` wide.
pub fn decode(data: &[u8], format: Format, max_w: u32) -> Option<Pixels> {
    let px = match format {
        Format::Png => decode_png(data)?,
        Format::Jpeg => decode_jpeg(data)?,
        Format::Raw { w, h, bpp } => {
            let n = w as usize * h as usize;
            if !valid(w, h) || data.len() < n * bpp as usize {
                return None;
            }
            let rgba = if bpp == 4 {
                data[..n * 4].to_vec()
            } else {
                let mut v = Vec::with_capacity(n * 4);
                for p in data[..n * 3].as_chunks::<3>().0 {
                    v.extend_from_slice(&[p[0], p[1], p[2], 255]);
                }
                v
            };
            Pixels { w, h, rgba }
        }
    };
    let (w, h) = fit_width(px.w, px.h, max_w);
    Some(if w < px.w { px.scaled(w, h) } else { px })
}

fn decode_png(data: &[u8]) -> Option<Pixels> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(data));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width, info.height);
    if !valid(w, h) {
        return None;
    }
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => {
            buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect()
        }
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => return None, // EXPAND turns this into Rgb(a)
    };
    Some(Pixels { w, h, rgba })
}

fn decode_jpeg(data: &[u8]) -> Option<Pixels> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let opts = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGBA)
        .set_max_width(MAX_SIDE as usize)
        .set_max_height(MAX_SIDE as usize);
    let mut d = zune_jpeg::JpegDecoder::new_with_options(zune_jpeg::zune_core::bytestream::ZCursor::new(data), opts);
    let rgba = d.decode().ok()?;
    let (w, h) = d.dimensions()?;
    let (w, h) = (w as u32, h as u32);
    (rgba.len() == w as usize * h as usize * 4).then_some(Pixels { w, h, rgba })
}

/// Encode RGBA as PNG (for copying an image to the clipboard).
pub fn encode_png(px: &Pixels) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, px.w, px.h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut w = enc.write_header().ok()?;
        w.write_image_data(&px.rgba).ok()?;
    }
    Some(out)
}

/// Cells an image of `w`×`h` pixels covers, given the cell size, the columns left on the
/// row and optional sizes the program asked for (FEATURES §20.5: never wider than the
/// row).
pub fn cells_for(w: u32, h: u32, cell_w: u16, cell_h: u16, room: u16, want_cols: u16, want_rows: u16) -> (u16, u16) {
    let (cw, ch) = (cell_w.max(1) as f64, cell_h.max(1) as f64);
    let room = room.max(1);
    let aspect = h as f64 / w.max(1) as f64;
    let (mut cols, mut rows) = match (want_cols, want_rows) {
        (0, 0) => {
            let c = (w as f64 / cw).ceil();
            (c, 0.0)
        }
        (c, 0) => (c as f64, 0.0),
        (0, r) => ((r as f64 * ch / aspect / cw).ceil(), r as f64),
        (c, r) => (c as f64, r as f64),
    };
    if cols > room as f64 {
        // Scale to fit; keep the asked-for row count only if both were given.
        if rows > 0.0 && want_cols > 0 {
            rows = (rows * room as f64 / cols).ceil();
        } else {
            rows = 0.0;
        }
        cols = room as f64;
    }
    if rows == 0.0 {
        rows = (cols * cw * aspect / ch).ceil();
    }
    (cols.clamp(1.0, room as f64) as u16, rows.clamp(1.0, 1000.0) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let px = Pixels { w, h, rgba: (0..w * h * 4).map(|i| (i % 251) as u8).collect() };
        encode_png(&px).unwrap()
    }

    fn wait_decoded(pool: &SharedPool, id: u64) {
        for _ in 0..500 {
            if !pool.lock().unwrap().image(id).unwrap().decoding {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("decode timed out");
    }

    #[test]
    fn png_roundtrip_and_sniff() {
        let data = png_bytes(30, 20);
        assert_eq!(sniff(&data), Some((Format::Png, 30, 20)));
        let px = decode(&data, Format::Png, 0).unwrap();
        assert_eq!((px.w, px.h, px.rgba.len()), (30, 20, 30 * 20 * 4));
        let small = decode(&data, Format::Png, 15).unwrap();
        assert_eq!((small.w, small.h), (15, 10));
    }

    #[test]
    fn pool_frees_least_recently_used_and_keeps_thumbs() {
        let pool = ImagePool::new_shared(100 * 100 * 4 * 2 + 10);
        let mut ids = vec![];
        for _ in 0..3 {
            let data = png_bytes(100, 100);
            let id = pool.lock().unwrap().insert("a.png".into(), Source::Inline, data, Format::Png, 100, 100, 0);
            pool.lock().unwrap().place(id, 10, 5).unwrap();
            wait_decoded(&pool, id);
            ids.push(id);
        }
        let p = pool.lock().unwrap();
        assert!(p.image(ids[0]).unwrap().freed(), "oldest freed");
        assert!(p.image(ids[0]).unwrap().thumb.is_some(), "thumbnail survives");
        assert!(p.image(ids[2]).unwrap().pixels.is_some());
        assert!(p.used() <= p.cap());
    }

    #[test]
    fn last_release_drops_the_image() {
        let pool = ImagePool::new_shared(DEFAULT_CAP);
        let id = pool.lock().unwrap().insert(
            "x".into(),
            Source::Inline,
            vec![1; 12],
            Format::Raw { w: 2, h: 2, bpp: 3 },
            2,
            2,
            0,
        );
        let pl = pool.lock().unwrap().place(id, 1, 1).unwrap();
        assert_eq!(pool.lock().unwrap().used(), 16);
        pool.lock().unwrap().release_placement(pl);
        let p = pool.lock().unwrap();
        assert!(p.image(id).is_none());
        assert_eq!(p.used(), 0);
    }

    #[test]
    fn cells_fit_the_row() {
        // 1920×1080 at 16×32 px cells: 120 cols, but only 80 fit.
        assert_eq!(cells_for(1920, 1080, 16, 32, 80, 0, 0), (80, 23));
        assert_eq!(cells_for(256, 256, 16, 32, 80, 20, 0), (20, 10));
        assert_eq!(cells_for(100, 100, 10, 20, 80, 0, 0), (10, 5));
    }
}
