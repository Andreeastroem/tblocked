//! The OSC splitter (ARCHITECTURE §5.2 step 1). Cuts OSC 7 (cwd), OSC 133 (prompt and
//! command marks) and our private OSC 6973 out of the PTY stream; everything else goes on
//! to the emulator unchanged. vte only logs these OSCs as unhandled, so they would never
//! reach `Term`.
//!
//! A sequence split across `read()` calls is held back (at most [`MAX_OSC`] bytes).
//!
//! It also cuts out the image sequences (ARCHITECTURE §18.1): kitty's `ESC _ G … ESC \`
//! and iTerm2's `ESC ] 1337 ; … BEL`. Those can be megabytes long, so once one starts the
//! splitter collects it incrementally (only new bytes are scanned for the terminator) up
//! to [`OscSplitter::image_limit`]; anything beyond that is dropped.

use std::path::PathBuf;

/// Longest OSC we hold back while waiting for its terminator. Longer ones pass through.
pub const MAX_OSC: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    /// `133;A`: the shell is about to draw its prompt.
    PromptStart,
    /// `133;B`: the prompt is drawn, the line editor is reading input.
    InputStart,
    /// `133;C`: a command starts; what follows is its output.
    CommandStart,
    /// `133;D[;exit]`: the command finished.
    CommandEnd(Option<i32>),
    /// `7;file://host/path`.
    Cwd(PathBuf),
    /// `6973;…`: our own integration messages (payload after `6973;`).
    Private(String),
}

pub enum Piece<'a> {
    Bytes(&'a [u8]),
    Mark(Mark),
    /// A kitty graphics command: the bytes after `ESC _ G`.
    Kitty(&'a [u8]),
    /// An iTerm2 `OSC 1337`: the bytes after `1337;`.
    Iterm(&'a [u8]),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Kitty,
    Iterm,
}

/// An image sequence being collected.
struct Collect {
    kind: Kind,
    buf: Vec<u8>,
    /// The last byte seen was ESC (a terminator may be split across reads).
    esc: bool,
    /// Over the limit: the rest is dropped and the sequence is ignored.
    overflow: bool,
}

pub struct OscSplitter {
    pending: Vec<u8>,
    collect: Option<Collect>,
    /// Longest image sequence kept, in bytes.
    pub image_limit: usize,
}

impl Default for OscSplitter {
    fn default() -> Self {
        OscSplitter { pending: Vec::new(), collect: None, image_limit: 64 << 20 }
    }
}

impl OscSplitter {
    /// Split `input` into pieces, in order. A trailing incomplete sequence is kept for the
    /// next call.
    pub fn feed(&mut self, input: &[u8], f: &mut impl FnMut(Piece<'_>)) {
        let owned;
        let data: &[u8] = if self.pending.is_empty() {
            input
        } else {
            let mut buf = std::mem::take(&mut self.pending);
            buf.extend_from_slice(input);
            owned = buf;
            &owned
        };
        let mut pos = 0;
        loop {
            if self.collect.is_some() {
                match self.collect_more(&data[pos..], f) {
                    Some(used) => pos += used,
                    None => return,
                }
            }
            match scan(&data[pos..], f) {
                Scan::Rest(rest) => {
                    self.pending.extend_from_slice(rest);
                    return;
                }
                Scan::Image(kind, skip) => {
                    self.collect = Some(Collect { kind, buf: Vec::new(), esc: false, overflow: false });
                    pos += skip;
                }
            }
        }
    }

    /// Feed `data` to the sequence being collected. Returns the bytes used if it ended
    /// (then the sequence was emitted), `None` if all of `data` was taken.
    fn collect_more(&mut self, data: &[u8], f: &mut impl FnMut(Piece<'_>)) -> Option<usize> {
        let c = self.collect.as_mut().unwrap();
        // (payload end in data, bytes used)
        let mut end = None;
        if c.esc {
            if data.is_empty() {
                return None;
            }
            // ESC ended the previous read: `\` completes ST; anything else also ends the
            // sequence and is left for the scanner.
            c.esc = false;
            end = Some((0, usize::from(data[0] == b'\\')));
        } else {
            for (k, &b) in data.iter().enumerate() {
                if b == BEL && c.kind == Kind::Iterm {
                    end = Some((k, k + 1));
                    break;
                }
                if b == ESC {
                    end = match data.get(k + 1) {
                        None => {
                            c.esc = true;
                            push_limited(c, &data[..k], self.image_limit);
                            return None;
                        }
                        Some(b'\\') => Some((k, k + 2)),
                        Some(_) => Some((k, k)), // malformed: this ESC starts something else
                    };
                    break;
                }
            }
        }
        let Some((payload_end, used)) = end else {
            push_limited(c, data, self.image_limit);
            return None;
        };
        push_limited(c, &data[..payload_end], self.image_limit);
        let c = self.collect.take().unwrap();
        if !c.overflow {
            match c.kind {
                Kind::Kitty => f(Piece::Kitty(&c.buf)),
                Kind::Iterm => f(Piece::Iterm(&c.buf)),
            }
        } else {
            log::debug!("image sequence over {} bytes dropped", self.image_limit);
        }
        Some(used)
    }
}

fn push_limited(c: &mut Collect, bytes: &[u8], limit: usize) {
    if c.overflow {
        return;
    }
    if c.buf.len() + bytes.len() > limit {
        c.overflow = true;
        c.buf = Vec::new();
    } else {
        c.buf.extend_from_slice(bytes);
    }
}

enum Scan<'a> {
    /// All emitted; this incomplete tail is held back.
    Rest(&'a [u8]),
    /// An image sequence starts: collect from this offset (after its introducer).
    Image(Kind, usize),
}

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// Emits pieces for `data` up to the end or the start of an image sequence.
fn scan<'a>(data: &'a [u8], f: &mut impl FnMut(Piece<'_>)) -> Scan<'a> {
    let len = data.len();
    let mut start = 0; // first byte not yet emitted
    let mut i = 0; // where to look for the next ESC
    let emit = |f: &mut dyn FnMut(Piece<'_>), a: usize, b: usize| {
        if b > a {
            f(Piece::Bytes(&data[a..b]));
        }
    };
    loop {
        let Some(k) = memchr(ESC, &data[i..]) else {
            emit(f, start, len);
            return Scan::Rest(&[]);
        };
        let j = i + k;
        if j + 1 >= len {
            emit(f, start, j);
            return Scan::Rest(&data[j..]);
        }
        if data[j + 1] == b'_' {
            // APC: kitty graphics is `ESC _ G`.
            if j + 2 >= len {
                emit(f, start, j);
                return Scan::Rest(&data[j..]);
            }
            if data[j + 2] == b'G' {
                emit(f, start, j);
                return Scan::Image(Kind::Kitty, j + 3);
            }
            i = j + 2;
            continue;
        }
        if data[j + 1] != b']' {
            i = j + 1;
            continue;
        }
        let num_start = j + 2;
        let mut p = num_start;
        while p < len && data[p].is_ascii_digit() && p - num_start < 6 {
            p += 1;
        }
        if p >= len {
            emit(f, start, j);
            return Scan::Rest(&data[j..]);
        }
        let num = &data[num_start..p];
        if num == b"1337" && data[p] == b';' {
            emit(f, start, j);
            return Scan::Image(Kind::Iterm, p + 1);
        }
        let ours = matches!(num, b"7" | b"133" | b"6973") && matches!(data[p], b';' | BEL | ESC);
        if !ours {
            i = j + 2;
            continue;
        }
        // Find the terminator: BEL or ST (ESC \).
        let Some(t) = data[p..].iter().position(|&b| b == BEL || b == ESC).map(|t| p + t) else {
            if len - j > MAX_OSC {
                i = j + 2; // runaway: let it through
                continue;
            }
            emit(f, start, j);
            return Scan::Rest(&data[j..]);
        };
        let next = if data[t] == BEL {
            t + 1
        } else if t + 1 >= len {
            emit(f, start, j);
            return Scan::Rest(&data[j..]);
        } else if data[t + 1] == b'\\' {
            t + 2
        } else {
            t // malformed: an ESC that starts something else ends the OSC
        };
        emit(f, start, j);
        let payload = if data[p] == b';' { &data[p + 1..t] } else { &[][..] };
        if let Some(m) = parse(num, payload) {
            f(Piece::Mark(m));
        }
        start = next;
        i = next;
    }
}

fn memchr(needle: u8, hay: &[u8]) -> Option<usize> {
    hay.iter().position(|&b| b == needle)
}

fn parse(num: &[u8], payload: &[u8]) -> Option<Mark> {
    let text = String::from_utf8_lossy(payload);
    match num {
        b"133" => {
            let mut parts = text.split(';');
            match parts.next()? {
                "A" => Some(Mark::PromptStart),
                "B" => Some(Mark::InputStart),
                "C" => Some(Mark::CommandStart),
                "D" => Some(Mark::CommandEnd(parts.next().and_then(|c| c.trim().parse().ok()))),
                _ => None,
            }
        }
        b"7" => {
            let rest = text.strip_prefix("file://")?;
            let path = &rest[rest.find('/')?..];
            Some(Mark::Cwd(PathBuf::from(percent_decode(path))))
        }
        b"6973" => Some(Mark::Private(text.into_owned())),
        _ => None,
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let Ok(v) = u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(v);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum P {
        B(Vec<u8>),
        M(Mark),
        K(Vec<u8>),
        I(Vec<u8>),
    }

    fn run(s: &mut OscSplitter, input: &[u8]) -> Vec<P> {
        let mut out: Vec<P> = Vec::new();
        s.feed(input, &mut |p| match p {
            Piece::Bytes(b) => match out.last_mut() {
                Some(P::B(v)) => v.extend_from_slice(b),
                _ => out.push(P::B(b.to_vec())),
            },
            Piece::Mark(m) => out.push(P::M(m)),
            Piece::Kitty(b) => out.push(P::K(b.to_vec())),
            Piece::Iterm(b) => out.push(P::I(b.to_vec())),
        });
        out
    }

    #[test]
    fn cuts_marks_and_keeps_other_bytes() {
        let mut s = OscSplitter::default();
        let out = run(&mut s, b"hi\x1b]133;A\x07\x1b[31mred\x1b]133;D;2\x1b\\x\x1b]0;title\x07");
        assert_eq!(
            out,
            vec![
                P::B(b"hi".to_vec()),
                P::M(Mark::PromptStart),
                P::B(b"\x1b[31mred".to_vec()),
                P::M(Mark::CommandEnd(Some(2))),
                P::B(b"x\x1b]0;title\x07".to_vec()),
            ]
        );
    }

    #[test]
    fn sequence_split_across_reads() {
        let mut s = OscSplitter::default();
        let whole = b"ab\x1b]7;file://mac/Users/me/a%20b\x07cd";
        for cut in 0..whole.len() {
            let mut out = run(&mut s, &whole[..cut]);
            out.extend(run(&mut s, &whole[cut..]));
            let bytes: Vec<u8> = out
                .iter()
                .flat_map(|p| match p {
                    P::B(b) => b.clone(),
                    _ => vec![],
                })
                .collect();
            assert_eq!(bytes, b"abcd", "cut at {cut}");
            assert!(out.contains(&P::M(Mark::Cwd("/Users/me/a b".into()))), "cut at {cut}");
        }
    }

    #[test]
    fn private_messages_and_lone_escapes() {
        let mut s = OscSplitter::default();
        let out = run(&mut s, b"\x1b]6973;hello;1\x07\x1b[A\x1b");
        assert_eq!(out, vec![P::M(Mark::Private("hello;1".into())), P::B(b"\x1b[A".to_vec())]);
        // The trailing ESC is held back until we know what it starts.
        assert_eq!(run(&mut s, b"[B"), vec![P::B(b"\x1b[B".to_vec())]);
    }

    #[test]
    fn image_sequences_split_anywhere() {
        let whole = b"a\x1b_Ga=T,f=100;QUJD\x1b\\b\x1b]1337;File=inline=1:WFla\x07c\x1b_Gi=1\x1b\\";
        for cut in 0..whole.len() {
            let mut s = OscSplitter::default();
            let mut out = run(&mut s, &whole[..cut]);
            out.extend(run(&mut s, &whole[cut..]));
            let bytes: Vec<u8> = out.iter().flat_map(|p| if let P::B(b) = p { b.clone() } else { vec![] }).collect();
            assert_eq!(bytes, b"abc", "cut at {cut}");
            let imgs: Vec<&P> = out.iter().filter(|p| !matches!(p, P::B(_))).collect();
            assert_eq!(
                imgs,
                vec![&P::K(b"a=T,f=100;QUJD".to_vec()), &P::I(b"File=inline=1:WFla".to_vec()), &P::K(b"i=1".to_vec())],
                "cut at {cut}"
            );
        }
    }

    #[test]
    fn oversized_image_is_dropped_and_stream_continues() {
        let mut s = OscSplitter { image_limit: 8, ..Default::default() };
        let out = run(&mut s, b"\x1b_Ga=T;0123456789abcdef\x1b\\ok");
        assert_eq!(out, vec![P::B(b"ok".to_vec())]);
    }

    #[test]
    fn other_apc_passes_through() {
        let mut s = OscSplitter::default();
        assert_eq!(run(&mut s, b"\x1b_Xhi\x1b\\"), vec![P::B(b"\x1b_Xhi\x1b\\".to_vec())]);
    }

    #[test]
    fn runaway_osc_passes_through() {
        let mut s = OscSplitter::default();
        let mut long = b"\x1b]133;".to_vec();
        long.extend(std::iter::repeat_n(b'x', MAX_OSC + 10));
        let out = run(&mut s, &long);
        assert_eq!(out, vec![P::B(long.clone())]);
    }
}
