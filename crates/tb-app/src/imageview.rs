//! The image viewer (FEATURES §20.6) and the other image actions: reload a freed image
//! (§20.3) and copy a block's image (§20.7).
//!
//! The viewer is an app overlay: the image fit to the window over a dimmed backdrop. It
//! draws the pool's pixels (no copy); ← → step through the block's images, a click on
//! the image toggles fit / 1:1, Esc, ⌘Y or a click outside closes it.

use tb_layout::PaneId;
use tb_term::images::{ImagePool, SharedPool};

use crate::{App, Key, Mods, Overlay};

#[derive(Clone, Debug, PartialEq)]
pub struct ImageView {
    pub pane: PaneId,
    pub block: u64,
    /// The block's images, in output order.
    pub images: Vec<u64>,
    pub idx: usize,
    /// Show at 1:1 (pixels) instead of fit to the window.
    pub actual: bool,
}

impl ImageView {
    pub fn image(&self) -> u64 {
        self.images[self.idx.min(self.images.len() - 1)]
    }
}

fn pool() -> &'static SharedPool {
    ImagePool::global()
}

impl App {
    /// Image ids shown by `block`'s output, in order (each once).
    fn block_images(&self, pane: PaneId, block: u64) -> Vec<u64> {
        let Some(p) = self.panes.get(&pane) else { return Vec::new() };
        let t = p.term();
        let Some(b) = t.session.blocks.iter().find(|b| b.id == block) else { return Vec::new() };
        let pool = pool().lock().unwrap();
        let mut out: Vec<u64> = Vec::new();
        for r in b.out.images() {
            if let Some(pl) = pool.placement(r.placement)
                && !out.contains(&pl.image)
            {
                out.push(pl.image);
            }
        }
        out
    }

    /// Open the viewer on `block`'s images, at `image` (else the first).
    pub(crate) fn open_image_view(&mut self, pane: PaneId, block: u64, image: Option<u64>) -> bool {
        let images = self.block_images(pane, block);
        if images.is_empty() {
            self.toast("no image in this block".into(), false);
            return true;
        }
        let idx = image.and_then(|i| images.iter().position(|&x| x == i)).unwrap_or(0);
        let view = ImageView { pane, block, images, idx, actual: false };
        self.ensure_loaded(view.image());
        self.overlay = Some(Overlay::Image(view));
        true
    }

    /// ⌘Y (`view_image`): the selected block's image, else the pinned block's, else the
    /// last block with an image. Closes the viewer if it is open.
    pub(crate) fn view_image(&mut self) -> bool {
        if matches!(self.overlay, Some(Overlay::Image(_))) {
            self.overlay = None;
            return true;
        }
        let id = self.focused_id();
        let Some(p) = self.panes.get(&id) else { return false };
        let current = {
            let t = p.term();
            p.ui.current_block(&t.session)
                .or_else(|| t.session.blocks.iter().rev().find(|b| !b.out.images().is_empty()).map(|b| b.id))
        };
        match current {
            Some(b) => self.open_image_view(id, b, None),
            None => {
                self.toast("no image to view".into(), false);
                true
            }
        }
    }

    /// A freed image from a file is read again when it's wanted.
    fn ensure_loaded(&mut self, image: u64) {
        let mut pool = pool().lock().unwrap();
        if pool.image(image).is_some_and(|i| i.freed() && i.reloadable()) {
            pool.reload(image);
        }
    }

    /// "reload" on a freed image's stub.
    pub(crate) fn reload_image(&mut self, image: u64) -> bool {
        let ok = pool().lock().unwrap().reload(image);
        if !ok {
            self.toast("the image's file is gone or unreadable".into(), true);
        }
        true
    }

    /// Keys while the viewer is open. None if it isn't.
    pub(crate) fn image_view_key(&mut self, key: &Key, mods: &Mods) -> Option<bool> {
        let Some(Overlay::Image(v)) = &mut self.overlay else { return None };
        if mods.cmd {
            return None; // ⌘Y closes through the keymap; other ⌘ keys work as usual
        }
        let n = v.images.len();
        match key {
            Key::Escape | Key::Space => self.overlay = None,
            Key::Left | Key::Right if n > 1 => {
                v.idx = if *key == Key::Right { (v.idx + 1) % n } else { (v.idx + n - 1) % n };
                let img = v.image();
                self.ensure_loaded(img);
            }
            Key::Char(c) if c == "1" || c == "0" => v.actual = !v.actual,
            _ => {}
        }
        Some(true)
    }

    /// A click on the viewed image toggles fit / 1:1.
    pub(crate) fn image_view_click(&mut self, on_image: bool) -> bool {
        match &mut self.overlay {
            Some(Overlay::Image(v)) if on_image => v.actual = !v.actual,
            _ => self.overlay = None,
        }
        true
    }

    /// PNG bytes of `block`'s first image, for copying (§20.7). A freed image from a
    /// file is decoded again from it; `None` if there is no image to copy.
    pub(crate) fn block_image_png(&self, pane: PaneId, block: u64) -> Option<Result<Vec<u8>, String>> {
        let first = *self.block_images(pane, block).first()?;
        let (pixels, source, name) = {
            let pool = pool().lock().unwrap();
            let img = pool.image(first)?;
            (img.pixels.clone(), img.source.clone(), img.name.clone())
        };
        let px = match (pixels, source) {
            (Some(px), _) => px,
            (None, tb_term::images::Source::File(path)) => {
                let data = std::fs::read(&path).map_err(|_| format!("{name}: file is gone")).ok();
                let decoded = data.and_then(|d| {
                    let (fmt, ..) = tb_term::images::sniff(&d)?;
                    tb_term::images::decode(&d, fmt, 0)
                });
                match decoded {
                    Some(p) => std::sync::Arc::new(p),
                    None => return Some(Err(format!("{name} could not be read again"))),
                }
            }
            (None, _) => return Some(Err("the image was freed (sent inline, can't be read again)".into())),
        };
        Some(tb_term::images::encode_png(&px).ok_or_else(|| "could not encode the image".into()))
    }
}
