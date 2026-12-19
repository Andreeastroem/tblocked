//! The kitty graphics protocol, version 1 subset (ARCHITECTURE §18.1).
//!
//! Supported: `a=t/T/p/q/d`, `f=24/32/100`, `o=z`, `t=d/f/t/s`, chunking with `m=1`,
//! `c/r` sizes, `C=1`, `q=1/2`, ids `i/I/p`. Not supported (answered with an error or
//! ignored): animation, Unicode placeholders, z-index and pixel offsets, the source
//! rectangle (the whole image is shown).

use std::path::PathBuf;

use base64::Engine;

use super::state::ImageState;
use super::{Format, Source, sniff};
use crate::Emulator;

/// One parsed `ESC _ G … ESC \` command.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Command {
    pub a: u8,
    pub f: u32,
    pub t: u8,
    pub o: u8,
    pub s: u32,
    pub v: u32,
    pub size: usize,
    pub offset: usize,
    pub i: u32,
    pub num: u32,
    pub p: u32,
    pub c: u16,
    pub r: u16,
    pub no_move: bool,
    pub q: u8,
    pub more: bool,
    pub d: u8,
    pub payload: Vec<u8>,
}

impl Command {
    /// Parse the bytes after `ESC _ G` (without the terminator).
    pub fn parse(body: &[u8]) -> Command {
        let (control, payload) = match body.iter().position(|&b| b == b';') {
            Some(k) => (&body[..k], &body[k + 1..]),
            None => (body, &[][..]),
        };
        let mut c = Command { a: b't', f: 32, t: b'd', d: b'a', payload: payload.to_vec(), ..Default::default() };
        for kv in control.split(|&b| b == b',') {
            let [k, b'=', v @ ..] = kv else { continue };
            let num = || std::str::from_utf8(v).ok().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let ch = v.first().copied().unwrap_or(0);
            match k {
                b'a' => c.a = ch,
                b'f' => c.f = num() as u32,
                b't' => c.t = ch,
                b'o' => c.o = ch,
                b's' => c.s = num() as u32,
                b'v' => c.v = num() as u32,
                b'S' => c.size = num() as usize,
                b'O' => c.offset = num() as usize,
                b'i' => c.i = num() as u32,
                b'I' => c.num = num() as u32,
                b'p' => c.p = num() as u32,
                b'c' => c.c = num().min(u16::MAX as u64) as u16,
                b'r' => c.r = num().min(u16::MAX as u64) as u16,
                b'C' => c.no_move = num() == 1,
                b'q' => c.q = num() as u8,
                b'm' => c.more = num() == 1,
                b'd' => c.d = ch,
                _ => {}
            }
        }
        c
    }
}

/// A chunked transfer in progress (`m=1`).
#[derive(Default)]
pub struct Upload {
    cmd: Command,
    b64: Vec<u8>,
    too_big: bool,
}

type Fail = &'static str;

/// A loaded transfer: bytes, format, size, source and name.
type Loaded = (Vec<u8>, Format, u32, u32, Source, String);

impl ImageState {
    /// Handle one kitty graphics command.
    pub fn kitty(&mut self, emu: &mut Emulator, body: &[u8]) {
        let mut cmd = Command::parse(body);
        if !self.pool.lock().unwrap().enabled {
            if !cmd.more && self.kitty_upload.is_none() {
                self.reply(emu, &cmd, Err("ENOTSUP:images are turned off"));
            }
            self.kitty_upload = None;
            return;
        }
        let limit = self.input_limit();
        // Chunking: the first chunk carries the keys, later ones only `m` (and `q`).
        if let Some(up) = &mut self.kitty_upload {
            if up.b64.len() + cmd.payload.len() > limit {
                up.too_big = true;
                up.b64 = Vec::new();
            } else if !up.too_big {
                up.b64.extend_from_slice(&cmd.payload);
            }
            if cmd.more {
                return;
            }
            let up = self.kitty_upload.take().unwrap();
            if up.too_big {
                return self.reply(emu, &up.cmd, Err("EFBIG:image too large"));
            }
            let more = cmd.more;
            cmd = up.cmd;
            cmd.more = more;
            cmd.payload = up.b64;
        } else if cmd.more {
            let payload = std::mem::take(&mut cmd.payload);
            self.kitty_upload = Some(Upload { cmd, b64: payload, too_big: false });
            return;
        }
        let res = match cmd.a {
            b'q' => self.load(&cmd).map(|_| None),
            b't' | b'T' => self.transmit(&cmd, emu),
            b'p' => self.put(&cmd, emu),
            b'd' => {
                self.delete(&cmd, emu);
                return;
            }
            _ => Err("ENOTSUP:unsupported action"),
        };
        match res {
            Ok(_) => self.reply(emu, &cmd, Ok(())),
            Err(e) => self.reply(emu, &cmd, Err(e)),
        }
    }

    fn reply(&mut self, emu: &mut Emulator, cmd: &Command, res: Result<(), Fail>) {
        if cmd.i == 0 && cmd.num == 0 {
            return;
        }
        if (res.is_ok() && cmd.q >= 1) || cmd.q >= 2 {
            return;
        }
        let mut s = String::from("\x1b_G");
        if cmd.i != 0 {
            s.push_str(&format!("i={}", cmd.i));
        }
        if cmd.num != 0 {
            if cmd.i != 0 {
                s.push(',');
            }
            s.push_str(&format!("I={}", cmd.num));
        }
        if cmd.p != 0 {
            s.push_str(&format!(",p={}", cmd.p));
        }
        s.push(';');
        s.push_str(match res {
            Ok(()) => "OK",
            Err(e) => e,
        });
        s.push_str("\x1b\\");
        emu.reply(s.as_bytes());
    }

    /// The image's bytes, format, size, source and name.
    fn load(&mut self, cmd: &Command) -> Result<Loaded, Fail> {
        let limit = self.input_limit();
        let b64 = base64::engine::general_purpose::STANDARD;
        let mut name = String::from("image");
        let mut source = Source::Inline;
        let mut data = match cmd.t {
            b'd' => b64.decode(trim_b64(&cmd.payload)).map_err(|_| "EINVAL:bad base64")?,
            b'f' | b't' => {
                let path = b64.decode(trim_b64(&cmd.payload)).map_err(|_| "EINVAL:bad base64")?;
                let path = PathBuf::from(String::from_utf8(path).map_err(|_| "EINVAL:bad path")?);
                let data = read_file(&path, cmd.offset, cmd.size, limit)?;
                if let Some(n) = path.file_name() {
                    name = n.to_string_lossy().into_owned();
                }
                if cmd.t == b't' {
                    if is_temp_graphics_file(&path) {
                        let _ = std::fs::remove_file(&path);
                    }
                } else {
                    source = Source::File(path);
                }
                data
            }
            b's' => {
                let shm = b64.decode(trim_b64(&cmd.payload)).map_err(|_| "EINVAL:bad base64")?;
                source = Source::Shm;
                read_shm(&shm, cmd.offset, cmd.size, limit)?
            }
            _ => return Err("EINVAL:unknown transmission"),
        };
        if cmd.o == b'z' {
            data = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&data, limit)
                .map_err(|_| "EINVAL:bad zlib data")?;
        }
        let (format, w, h) = match cmd.f {
            100 => sniff(&data).filter(|f| f.0 == Format::Png).ok_or("EBADPNG:not a PNG")?,
            24 | 32 => {
                let bpp = if cmd.f == 24 { 3 } else { 4 };
                if cmd.s == 0 || cmd.v == 0 || data.len() < cmd.s as usize * cmd.v as usize * bpp as usize {
                    return Err("ENODATA:insufficient image data");
                }
                (Format::Raw { w: cmd.s, h: cmd.v, bpp }, cmd.s, cmd.v)
            }
            _ => return Err("EINVAL:unknown format"),
        };
        if w as usize * h as usize * 4 > limit {
            return Err("EFBIG:image too large");
        }
        Ok((data, format, w, h, source, name))
    }

    fn transmit(&mut self, cmd: &Command, emu: &mut Emulator) -> Result<Option<u32>, Fail> {
        let (data, format, w, h, source, name) = self.load(cmd)?;
        let max_w = emu.size().cols as u32 * emu.size().cell_w.max(1) as u32;
        let image = self.pool.lock().unwrap().insert(name, source, data, format, w, h, max_w);
        let key = if cmd.i != 0 {
            Some(cmd.i)
        } else if cmd.num != 0 {
            Some(self.number_to_id(cmd.num))
        } else {
            None
        };
        if let Some(k) = key {
            self.set_kitty_id(k, image);
        }
        if cmd.a == b'T' {
            let placed = self.place(emu, image, (w, h), cmd.c, cmd.r, !cmd.no_move, key.map(|k| (k, cmd.p)));
            if key.is_none() {
                // Anonymous: only its placement keeps it alive. Hold a temporary ref
                // until placed, so a failed placement still frees it.
                self.pool.lock().unwrap().settle(image);
            }
            return placed.map(Some).ok_or("ENOENT:could not place");
        }
        if key.is_none() {
            self.pool.lock().unwrap().settle(image);
        }
        Ok(None)
    }

    fn put(&mut self, cmd: &Command, emu: &mut Emulator) -> Result<Option<u32>, Fail> {
        let key = if cmd.i != 0 { cmd.i } else { self.kitty_numbers.get(&cmd.num).copied().unwrap_or(0) };
        let image = *self.kitty_ids.get(&key).ok_or("ENOENT:no such image")?;
        let (w, h) = {
            let pool = self.pool.lock().unwrap();
            let img = pool.image(image).ok_or("ENOENT:no such image")?;
            (img.w, img.h)
        };
        // A new placement with the same (i, p) replaces the old one.
        if cmd.p != 0 {
            self.delete_where(emu, |pl| pl.kitty == Some((key, cmd.p)));
        }
        self.place(emu, image, (w, h), cmd.c, cmd.r, !cmd.no_move, Some((key, cmd.p)))
            .map(Some)
            .ok_or("ENOENT:could not place")
    }

    fn delete(&mut self, cmd: &Command, emu: &mut Emulator) {
        match cmd.d {
            b'a' | b'A' => {
                self.delete_where(emu, |_| true);
                if cmd.d == b'A' {
                    self.drop_kitty_ids(|_| true);
                }
            }
            b'i' | b'I' => {
                let key = if cmd.i != 0 { cmd.i } else { self.kitty_numbers.get(&cmd.num).copied().unwrap_or(0) };
                let p = cmd.p;
                self.delete_where(emu, |pl| pl.kitty.is_some_and(|(k, pp)| k == key && (p == 0 || pp == p)));
                if cmd.d == b'I' {
                    self.drop_kitty_ids(|k| k == key);
                }
            }
            // Other targets (by cell, row, column, z-index…) are not supported.
            _ => {}
        }
    }
}

fn trim_b64(b: &[u8]) -> Vec<u8> {
    b.iter().copied().filter(|c| !c.is_ascii_whitespace()).collect()
}

fn read_file(path: &std::path::Path, offset: usize, size: usize, limit: usize) -> Result<Vec<u8>, Fail> {
    use std::io::{Read, Seek, SeekFrom};
    let meta = std::fs::metadata(path).map_err(|_| "EBADF:cannot open file")?;
    if !meta.is_file() {
        return Err("EBADF:not a regular file");
    }
    let len = meta.len() as usize;
    let want = if size > 0 { size } else { len.saturating_sub(offset) };
    if want > limit {
        return Err("EFBIG:file too large");
    }
    let mut f = std::fs::File::open(path).map_err(|_| "EBADF:cannot open file")?;
    if offset > 0 {
        f.seek(SeekFrom::Start(offset as u64)).map_err(|_| "EBADF:cannot seek")?;
    }
    let mut buf = Vec::with_capacity(want);
    f.take(want as u64).read_to_end(&mut buf).map_err(|_| "EBADF:cannot read file")?;
    Ok(buf)
}

/// kitty deletes `t=t` files only if they look like its own temporary files.
fn is_temp_graphics_file(path: &std::path::Path) -> bool {
    let s = path.to_string_lossy();
    let tmp = std::env::temp_dir();
    s.contains("tty-graphics-protocol")
        && (path.starts_with(&tmp)
            || path.starts_with("/tmp")
            || path.starts_with("/private/tmp")
            || path.starts_with("/dev/shm"))
}

fn read_shm(name: &[u8], offset: usize, size: usize, limit: usize) -> Result<Vec<u8>, Fail> {
    let cname = std::ffi::CString::new(name.to_vec()).map_err(|_| "EINVAL:bad name")?;
    // SAFETY: plain POSIX calls on a name we own; the mapping is read and unmapped here.
    unsafe {
        let fd = libc::shm_open(cname.as_ptr(), libc::O_RDONLY, 0);
        if fd < 0 {
            return Err("EBADF:cannot open shared memory");
        }
        let mut st: libc::stat = std::mem::zeroed();
        let ok = libc::fstat(fd, &mut st) == 0;
        let len = if ok { st.st_size as usize } else { 0 };
        let want = if size > 0 { size.min(len.saturating_sub(offset)) } else { len.saturating_sub(offset) };
        let res = if !ok || want == 0 {
            Err("ENODATA:empty shared memory")
        } else if want > limit {
            Err("EFBIG:image too large")
        } else {
            let p = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd, 0);
            if p == libc::MAP_FAILED {
                Err("EBADF:cannot map shared memory")
            } else {
                let data = std::slice::from_raw_parts((p as *const u8).add(offset), want).to_vec();
                libc::munmap(p, len);
                Ok(data)
            }
        };
        libc::close(fd);
        libc::shm_unlink(cname.as_ptr());
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_payload() {
        let c = Command::parse(b"a=T,f=100,i=7,c=20,q=2,m=1;QUJD");
        assert_eq!((c.a, c.f, c.i, c.c, c.q, c.more), (b'T', 100, 7, 20, 2, true));
        assert_eq!(c.payload, b"QUJD");
        let d = Command::parse(b"a=d,d=I,i=3");
        assert_eq!((d.a, d.d, d.i), (b'd', b'I', 3));
    }
}
