//! The OSC splitter (ARCHITECTURE §5.2 step 1). Cuts OSC 7 (cwd), OSC 133 (prompt and
//! command marks) and our private OSC 6973 out of the PTY stream; everything else goes on
//! to the emulator unchanged. vte only logs these OSCs as unhandled, so they would never
//! reach `Term`.
//!
//! A sequence split across `read()` calls is held back (at most [`MAX_OSC`] bytes).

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
}

#[derive(Default)]
pub struct OscSplitter {
    pending: Vec<u8>,
}

impl OscSplitter {
    /// Split `input` into pieces, in order. A trailing incomplete sequence is kept for the
    /// next call.
    pub fn feed(&mut self, input: &[u8], f: &mut impl FnMut(Piece<'_>)) {
        if self.pending.is_empty() {
            let rest = scan(input, f);
            self.pending.extend_from_slice(rest);
        } else {
            let mut buf = std::mem::take(&mut self.pending);
            buf.extend_from_slice(input);
            let rest = scan(&buf, f).to_vec();
            self.pending = rest;
        }
    }
}

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;

/// Emits pieces for `data`; returns the unconsumed (incomplete) tail.
fn scan<'a>(data: &'a [u8], f: &mut impl FnMut(Piece<'_>)) -> &'a [u8] {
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
            return &[];
        };
        let j = i + k;
        if j + 1 >= len {
            emit(f, start, j);
            return &data[j..];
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
            return &data[j..];
        }
        let num = &data[num_start..p];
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
            return &data[j..];
        };
        let next = if data[t] == BEL {
            t + 1
        } else if t + 1 >= len {
            emit(f, start, j);
            return &data[j..];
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
    }

    fn run(s: &mut OscSplitter, input: &[u8]) -> Vec<P> {
        let mut out: Vec<P> = Vec::new();
        s.feed(input, &mut |p| match p {
            Piece::Bytes(b) => match out.last_mut() {
                Some(P::B(v)) => v.extend_from_slice(b),
                _ => out.push(P::B(b.to_vec())),
            },
            Piece::Mark(m) => out.push(P::M(m)),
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
                    P::M(_) => vec![],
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
    fn runaway_osc_passes_through() {
        let mut s = OscSplitter::default();
        let mut long = b"\x1b]133;".to_vec();
        long.extend(std::iter::repeat_n(b'x', MAX_OSC + 10));
        let out = run(&mut s, &long);
        assert_eq!(out, vec![P::B(long.clone())]);
    }
}
