//! Images through a whole session: marker cells, freezing, releasing.

use std::sync::Arc;

use base64::Engine;

use super::{DEFAULT_CAP, ImagePool, Pixels, SharedPool, encode_png};
use crate::{GridSize, Limits, Palette, Session};

const A: &[u8] = b"\x1b]133;A\x07";
const B: &[u8] = b"\x1b]133;B\x07";
const C: &[u8] = b"\x1b]133;C\x07";
const D: &[u8] = b"\x1b]133;D;0\x07";

fn session(pool: &SharedPool) -> Session {
    // 20×5 cells of 8×16 px.
    let mut s = Session::with_pool(
        GridSize { cols: 20, rows: 5, cell_w: 8, cell_h: 16 },
        Arc::new(Palette::default()),
        Limits::default(),
        pool.clone(),
    );
    s.feed(A);
    s.feed(B);
    s
}

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// kitty `a=T` of raw RGBA pixels, `w`×`h`.
fn kitty_raw(keys: &str, w: u32, h: u32) -> Vec<u8> {
    let px = vec![200u8; (w * h * 4) as usize];
    format!("\x1b_Ga=T,f=32,s={w},v={h}{keys};{}\x1b\\", b64(&px)).into_bytes()
}

#[test]
fn kitty_image_freezes_into_the_block() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    s.feed(b"x\r\n");
    // 32×48 px at 8×16 cells: 4 columns, 3 rows.
    s.feed(&kitty_raw(",i=5", 32, 48));
    assert_eq!(s.emu.take_replies(), b"\x1b_Gi=5;OK\x1b\\");
    s.feed(b"\r\ny");
    s.feed(D);
    let b = s.blocks.back().unwrap();
    let refs = b.out.images();
    assert_eq!(refs.len(), 1);
    assert_eq!((refs[0].line, refs[0].col), (1, 0));
    assert_eq!(b.out.len(), 5, "x, three image rows, y");
    assert_eq!(b.out.plain_text(), "x\ny");
    let p = pool.lock().unwrap().placement(refs[0].placement).unwrap();
    assert_eq!((p.cols, p.rows), (4, 3));
    assert!(s.img.live.is_empty(), "the block owns it now");
    // ⌘K drops the placement; the kitty id still holds the image.
    let placement = refs[0].placement;
    s.clear_blocks();
    let pl = pool.lock().unwrap();
    assert!(pl.placement(placement).is_none());
    assert_eq!(pl.image_count(), 1);
}

#[test]
fn anonymous_image_goes_with_its_block() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    s.feed(&kitty_raw("", 16, 16));
    assert!(s.emu.take_replies().is_empty(), "no id, no reply");
    s.feed(D);
    assert_eq!(pool.lock().unwrap().image_count(), 1);
    assert_eq!(pool.lock().unwrap().used(), 16 * 16 * 4);
    s.clear_blocks();
    assert_eq!(pool.lock().unwrap().image_count(), 0);
    assert_eq!(pool.lock().unwrap().used(), 0);
}

#[test]
fn images_scroll_into_history_while_running() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    s.feed(&kitty_raw("", 16, 64)); // 4 rows on a 5-row screen
    s.feed(b"\r\n1\r\n2\r\n3\r\n4\r\n5");
    let live = s.live_block().unwrap();
    assert_eq!(live.out.images().len(), 1, "frozen as it scrolled off");
    assert!(s.img.live.is_empty());
}

#[test]
fn alt_screen_images_are_freed_on_exit() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    s.feed(b"\x1b[?1049h");
    s.feed(&kitty_raw("", 16, 16));
    assert_eq!(s.img.live.len(), 1);
    assert_eq!(pool.lock().unwrap().image_count(), 1);
    s.feed(b"\x1b[?1049l");
    assert!(s.img.live.is_empty());
    assert_eq!(pool.lock().unwrap().image_count(), 0);
    s.feed(D);
    assert!(s.blocks.back().unwrap().out.images().is_empty(), "the block keeps nothing");
}

#[test]
fn query_and_delete() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    let px = b64(&[1, 2, 3]);
    s.feed(format!("\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;{px}\x1b\\").as_bytes());
    assert_eq!(s.emu.take_replies(), b"\x1b_Gi=31;OK\x1b\\");
    assert_eq!(pool.lock().unwrap().image_count(), 0, "a query stores nothing");
    s.feed(b"\x1b_Ga=q,i=9,f=100;AAAA\x1b\\");
    assert!(s.emu.take_replies().starts_with(b"\x1b_Gi=9;E"), "errors are answered");
    // Place, then delete by id: markers erased, placement released.
    s.feed(&kitty_raw(",i=7,q=1", 16, 16));
    assert_eq!(s.emu.anchors_on_screen().len(), 1);
    s.feed(b"\x1b_Ga=d,d=I,i=7\x1b\\");
    assert!(s.emu.anchors_on_screen().is_empty());
    assert_eq!(pool.lock().unwrap().image_count(), 0);
}

#[test]
fn chunked_transfer() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    let px = b64(&vec![9u8; 8 * 8 * 4]);
    let (a, b) = px.split_at(100);
    s.feed(format!("\x1b_Ga=T,f=32,s=8,v=8,i=2,m=1;{a}\x1b\\").as_bytes());
    assert!(s.emu.take_replies().is_empty());
    s.feed(format!("\x1b_Gm=0;{b}\x1b\\").as_bytes());
    assert_eq!(s.emu.take_replies(), b"\x1b_Gi=2;OK\x1b\\");
    assert_eq!(s.img.live.len(), 1);
}

#[test]
fn iterm_inline_png() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    let png = encode_png(&Pixels { w: 24, h: 32, rgba: vec![50; 24 * 32 * 4] }).unwrap();
    let name = b64(b"/tmp/bars.png");
    s.feed(format!("\x1b]1337;File=name={name};inline=1:{}\x07", b64(&png)).as_bytes());
    s.feed(D);
    let refs = s.blocks.back().unwrap().out.images().to_vec();
    assert_eq!(refs.len(), 1);
    let pl = pool.lock().unwrap();
    let (p, img) = pl.placed(refs[0].placement).unwrap();
    assert_eq!((p.cols, p.rows, img.w, img.h), (3, 2, 24, 32));
    assert_eq!(img.name, "bars.png");
}

#[test]
fn collapsed_lines_take_no_rows() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    s.feed(&kitty_raw("", 16, 48)); // 3 rows
    s.feed(b"\r\nz");
    s.feed(D);
    let out = &s.blocks.back().unwrap().out;
    assert_eq!(out.rows(20), 4);
    assert!(out.set_collapsed(vec![(1, 2)]));
    assert_eq!(out.rows(20), 2);
    assert_eq!(out.line_at_row(20, 1), (3, 1));
    assert!(!out.set_collapsed(vec![(1, 2)]));
}

#[test]
fn image_wider_than_the_row_scales_to_fit() {
    let pool = ImagePool::new_shared(DEFAULT_CAP);
    let mut s = session(&pool);
    s.feed(C);
    s.feed(&kitty_raw(",i=1,q=2", 320, 32)); // 40 cols wanted, 20 available
    let id = s.img.live[0].id;
    let p = pool.lock().unwrap().placement(id).unwrap();
    assert_eq!((p.cols, p.rows), (20, 1));
    // Stored at the pane's width in pixels (160), not 320.
    let pl = pool.lock().unwrap();
    let px = pl.image(p.image).unwrap().pixels.clone().unwrap();
    assert_eq!((px.w, px.h), (160, 16));
}
