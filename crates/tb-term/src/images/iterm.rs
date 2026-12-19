//! iTerm2 inline images: `OSC 1337 ; File=<args>:<base64>`, and the multipart form
//! `MultipartFile=<args>`, `FilePart=<base64>`…, `FileEnd` (ARCHITECTURE §18.1).
//! Only `inline=1` is shown; a plain file download (`inline=0`) is ignored.

use base64::Engine;

use super::state::ImageState;
use super::{Source, sniff};
use crate::Emulator;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Args {
    pub name: Option<String>,
    pub inline: bool,
    pub width: Dim,
    pub height: Dim,
    pub keep_aspect: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Dim {
    #[default]
    Auto,
    Cells(u32),
    Px(u32),
    Percent(u32),
}

fn dim(v: &str) -> Dim {
    let num = |s: &str| s.trim().parse::<u32>().ok();
    if v == "auto" {
        Dim::Auto
    } else if let Some(n) = v.strip_suffix("px").and_then(num) {
        Dim::Px(n)
    } else if let Some(n) = v.strip_suffix('%').and_then(num) {
        Dim::Percent(n)
    } else {
        num(v).map_or(Dim::Auto, Dim::Cells)
    }
}

impl Args {
    pub fn parse(s: &str) -> Args {
        let mut a = Args { keep_aspect: true, ..Default::default() };
        for kv in s.split(';') {
            let Some((k, v)) = kv.split_once('=') else { continue };
            match k {
                "name" => {
                    a.name = base64::engine::general_purpose::STANDARD
                        .decode(v)
                        .ok()
                        .and_then(|b| String::from_utf8(b).ok())
                        .map(|n| n.rsplit('/').next().unwrap_or(&n).to_string());
                }
                "inline" => a.inline = v == "1",
                "width" => a.width = dim(v),
                "height" => a.height = dim(v),
                "preserveAspectRatio" => a.keep_aspect = v != "0",
                _ => {}
            }
        }
        a
    }
}

#[derive(Default)]
pub struct Upload {
    args: Args,
    b64: Vec<u8>,
    too_big: bool,
}

impl ImageState {
    /// Handle the payload of one `OSC 1337 ; …` (after `1337;`).
    pub fn iterm(&mut self, emu: &mut Emulator, body: &[u8]) {
        if !self.pool.lock().unwrap().enabled {
            self.iterm_upload = None;
            return;
        }
        let limit = self.input_limit();
        if let Some(rest) = body.strip_prefix(b"File=") {
            let (args, data) = match rest.iter().position(|&b| b == b':') {
                Some(k) => (&rest[..k], &rest[k + 1..]),
                None => (rest, &[][..]),
            };
            let args = Args::parse(&String::from_utf8_lossy(args));
            self.iterm_show(emu, args, data);
        } else if let Some(rest) = body.strip_prefix(b"MultipartFile=") {
            let args = Args::parse(&String::from_utf8_lossy(rest));
            self.iterm_upload = Some(Upload { args, b64: Vec::new(), too_big: false });
        } else if let Some(part) = body.strip_prefix(b"FilePart=") {
            if let Some(up) = &mut self.iterm_upload {
                if up.b64.len() + part.len() > limit {
                    up.too_big = true;
                    up.b64 = Vec::new();
                } else if !up.too_big {
                    up.b64.extend_from_slice(part);
                }
            }
        } else if body.starts_with(b"FileEnd")
            && let Some(up) = self.iterm_upload.take()
            && !up.too_big
        {
            self.iterm_show(emu, up.args, &up.b64);
        }
        // Other 1337 commands (SetMark, CurrentDir, …) are not supported.
    }

    fn iterm_show(&mut self, emu: &mut Emulator, args: Args, b64: &[u8]) {
        if !args.inline {
            return;
        }
        let clean: Vec<u8> = b64.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
        let Ok(data) = base64::engine::general_purpose::STANDARD.decode(&clean) else { return };
        let Some((format, w, h)) = sniff(&data) else {
            log::debug!("iTerm2 image: unsupported format");
            return;
        };
        if w as usize * h as usize * 4 > self.input_limit() {
            return;
        }
        let size = emu.size();
        let room = size.cols.saturating_sub(emu.cursor_col()).max(1);
        let to_cells = |d: Dim, cell: u16, total: u16| -> u16 {
            match d {
                Dim::Auto => 0,
                Dim::Cells(n) => n.min(u16::MAX as u32) as u16,
                Dim::Px(px) => px.div_ceil(cell.max(1) as u32).max(1) as u16,
                Dim::Percent(p) => ((total as u32 * p.min(100)) / 100).max(1) as u16,
            }
        };
        let mut cols = to_cells(args.width, size.cell_w, size.cols).min(room);
        let mut rows = to_cells(args.height, size.cell_h, size.rows);
        if args.keep_aspect && cols > 0 && rows > 0 {
            // Fit inside the box, keeping the aspect ratio.
            let (cw, ch) = (size.cell_w.max(1) as f64, size.cell_h.max(1) as f64);
            let scale = (cols as f64 * cw / w as f64).min(rows as f64 * ch / h as f64);
            cols = ((w as f64 * scale / cw).ceil() as u16).max(1);
            rows = 0;
        }
        let max_w = size.cols as u32 * size.cell_w.max(1) as u32;
        let name = args.name.unwrap_or_else(|| "image".into());
        let image = self.pool.lock().unwrap().insert(name, Source::Inline, data, format, w, h, max_w);
        self.place(emu, image, (w, h), cols, rows, true, None);
        self.pool.lock().unwrap().settle(image);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_args() {
        let a = Args::parse("name=L3RtcC9iYXJzLnBuZw==;size=123;width=50%;height=10;inline=1");
        assert_eq!(a.name.as_deref(), Some("bars.png"));
        assert!(a.inline && a.keep_aspect);
        assert_eq!((a.width, a.height), (Dim::Percent(50), Dim::Cells(10)));
        assert_eq!(dim("200px"), Dim::Px(200));
    }
}
