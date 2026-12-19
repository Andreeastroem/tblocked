//! One session's side of the images: kitty ids, transfers in progress and the placements
//! still on the live screen (not yet frozen into a block).

use std::collections::HashMap;

use super::{ImagePool, SharedPool, cells_for, iterm, kitty};
use crate::Emulator;

/// A placement on the live screen.
#[derive(Clone, Copy, Debug)]
pub struct Placed {
    pub id: u32,
    /// Placed while the alternate screen was on (FEATURES §20.8: freed when it's left).
    pub alt: bool,
    /// (kitty image id, kitty placement id), for deletes by id.
    pub kitty: Option<(u32, u32)>,
}

/// Most kitty ids a session keeps (the oldest is forgotten first).
const MAX_KITTY_IDS: usize = 256;
/// Live placements tolerated before looking for ones whose markers are gone.
const GC_AT: usize = 32;

pub struct ImageState {
    pub(crate) pool: SharedPool,
    /// kitty `i` → pool image (holding a reference).
    pub(crate) kitty_ids: HashMap<u32, u64>,
    kitty_order: Vec<u32>,
    /// kitty `I` (image number) → the `i` we assigned.
    pub(crate) kitty_numbers: HashMap<u32, u32>,
    next_auto_id: u32,
    pub(crate) kitty_upload: Option<kitty::Upload>,
    pub(crate) iterm_upload: Option<iterm::Upload>,
    /// Placements not frozen into a block yet.
    pub live: Vec<Placed>,
}

impl ImageState {
    pub fn new(pool: SharedPool) -> ImageState {
        ImageState {
            pool,
            kitty_ids: HashMap::new(),
            kitty_order: Vec::new(),
            kitty_numbers: HashMap::new(),
            next_auto_id: 0x7F00_0000,
            kitty_upload: None,
            iterm_upload: None,
            live: Vec::new(),
        }
    }

    pub fn pool(&self) -> &SharedPool {
        &self.pool
    }

    /// Largest encoded transfer or decoded image we accept: twice the pool cap.
    pub(crate) fn input_limit(&self) -> usize {
        self.pool.lock().unwrap().cap().saturating_mul(2).max(1 << 20)
    }

    pub(crate) fn number_to_id(&mut self, num: u32) -> u32 {
        if let Some(&i) = self.kitty_numbers.get(&num) {
            return i;
        }
        self.next_auto_id += 1;
        let i = self.next_auto_id;
        self.kitty_numbers.insert(num, i);
        i
    }

    pub(crate) fn set_kitty_id(&mut self, key: u32, image: u64) {
        let mut pool = self.pool.lock().unwrap();
        pool.add_ref(image);
        if let Some(old) = self.kitty_ids.insert(key, image) {
            pool.unref(old);
        } else {
            self.kitty_order.push(key);
        }
        while self.kitty_order.len() > MAX_KITTY_IDS {
            let k = self.kitty_order.remove(0);
            if let Some(img) = self.kitty_ids.remove(&k) {
                pool.unref(img);
            }
        }
    }

    pub(crate) fn drop_kitty_ids(&mut self, pred: impl Fn(u32) -> bool) {
        let mut pool = self.pool.lock().unwrap();
        self.kitty_ids.retain(|&k, img| {
            if pred(k) {
                pool.unref(*img);
                false
            } else {
                true
            }
        });
        let ids = &self.kitty_ids;
        self.kitty_order.retain(|k| ids.contains_key(k));
        self.kitty_numbers.retain(|_, i| ids.contains_key(i));
    }

    /// Place `image` (`w`×`h` px) at the cursor as marker cells.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn place(
        &mut self,
        emu: &mut Emulator,
        image: u64,
        (w, h): (u32, u32),
        want_cols: u16,
        want_rows: u16,
        move_cursor: bool,
        kitty: Option<(u32, u32)>,
    ) -> Option<u32> {
        let size = emu.size();
        let col = emu.cursor_col();
        let room = size.cols.saturating_sub(col).max(1);
        let (cols, rows) = cells_for(w, h, size.cell_w, size.cell_h, room, want_cols, want_rows);
        let id = self.pool.lock().unwrap().place(image, cols, rows)?;
        emu.put_markers(id, cols, rows, move_cursor);
        self.live.push(Placed { id, alt: emu.modes().alt_screen, kitty });
        if self.live.len() > GC_AT {
            self.gc(emu);
        }
        Some(id)
    }

    /// Release live placements whose markers are no longer on the screen (a full-screen
    /// app redrew over them without deleting).
    fn gc(&mut self, emu: &Emulator) {
        let on_screen = emu.anchors_on_screen();
        let mut pool = self.pool.lock().unwrap();
        self.live.retain(|p| {
            let keep = on_screen.contains(&p.id);
            if !keep {
                pool.release_placement(p.id);
            }
            keep
        });
    }

    /// Delete live placements matching `pred`: their markers are erased from the screen.
    pub(crate) fn delete_where(&mut self, emu: &mut Emulator, pred: impl Fn(&Placed) -> bool) {
        let mut pool = self.pool.lock().unwrap();
        self.live.retain(|p| {
            if pred(p) {
                emu.erase_markers(p.id);
                pool.release_placement(p.id);
                false
            } else {
                true
            }
        });
    }

    /// These placements were frozen into a block: the block owns them now.
    pub fn frozen(&mut self, ids: impl IntoIterator<Item = u32>) {
        for id in ids {
            if let Some(k) = self.live.iter().position(|p| p.id == id) {
                self.live.swap_remove(k);
            }
        }
    }

    /// The screen was cleared (block boundary) or the alternate screen left: release the
    /// live placements that were on it.
    pub fn release_live(&mut self, alt_only: bool) {
        let mut pool = self.pool.lock().unwrap();
        self.live.retain(|p| {
            if !alt_only || p.alt {
                pool.release_placement(p.id);
                false
            } else {
                true
            }
        });
    }

    /// Release placements owned by dropped blocks.
    pub fn release(&self, ids: impl IntoIterator<Item = u32>) {
        let mut pool = self.pool.lock().unwrap();
        for id in ids {
            pool.release_placement(id);
        }
    }
}

impl Drop for ImageState {
    fn drop(&mut self) {
        self.release_live(false);
        self.drop_kitty_ids(|_| true);
    }
}

impl ImagePool {
    /// An image just inserted that nobody refers to (an anonymous transfer that was not
    /// placed) is dropped.
    pub fn settle(&mut self, image: u64) {
        if self.images.get(&image).is_some_and(|i| i.refs == 0) {
            let img = self.images.remove(&image).unwrap();
            if let Some(px) = img.pixels {
                self.used -= px.bytes().min(self.used);
            }
        }
    }
}
