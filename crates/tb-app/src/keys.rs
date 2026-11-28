//! Encode keys as the bytes a program in the PTY expects (xterm conventions).
//! Used whenever keys go raw to the PTY: `Classic` in Phase 0; `Running` and
//! `FullScreen` from Phase 1 (ARCHITECTURE §7.2).

use tb_term::Modes;

use crate::input::{Key, Mods};

/// xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
fn mod_param(m: &Mods) -> u8 {
    1 + m.shift as u8 + 2 * m.alt_left as u8 + 4 * m.ctrl as u8
}

fn csi_cursor(letter: char, m: &Mods, modes: &Modes) -> Vec<u8> {
    let p = mod_param(m);
    if p > 1 {
        format!("\x1b[1;{p}{letter}").into_bytes()
    } else if modes.app_cursor {
        format!("\x1bO{letter}").into_bytes()
    } else {
        format!("\x1b[{letter}").into_bytes()
    }
}

fn csi_tilde(n: u8, m: &Mods) -> Vec<u8> {
    let p = mod_param(m);
    if p > 1 { format!("\x1b[{n};{p}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() }
}

/// Bytes for a key press, or `None` if the key sends nothing (e.g. a lone modifier).
/// ⌘ combinations never reach here: they are app shortcuts.
pub fn encode(key: &Key, text: Option<&str>, m: &Mods, modes: &Modes) -> Option<Vec<u8>> {
    let meta = |mut v: Vec<u8>| {
        if m.alt_left {
            v.insert(0, 0x1b);
        }
        v
    };
    let bytes = match key {
        Key::Enter => meta(vec![b'\r']),
        Key::Tab if m.shift => b"\x1b[Z".to_vec(),
        Key::Tab => meta(vec![b'\t']),
        Key::Backspace if m.ctrl => meta(vec![0x08]),
        Key::Backspace => meta(vec![0x7f]),
        Key::Escape => meta(vec![0x1b]),
        Key::Space if m.ctrl => meta(vec![0x00]),
        Key::Space => meta(vec![b' ']),
        Key::Up => csi_cursor('A', m, modes),
        Key::Down => csi_cursor('B', m, modes),
        Key::Right => csi_cursor('C', m, modes),
        Key::Left => csi_cursor('D', m, modes),
        Key::Home => csi_cursor('H', m, modes),
        Key::End => csi_cursor('F', m, modes),
        Key::Insert => csi_tilde(2, m),
        Key::Delete => csi_tilde(3, m),
        Key::PageUp => csi_tilde(5, m),
        Key::PageDown => csi_tilde(6, m),
        Key::F(n @ 1..=4) => {
            let letter = (b'P' + n - 1) as char;
            let p = mod_param(m);
            if p > 1 { format!("\x1b[1;{p}{letter}").into_bytes() } else { format!("\x1bO{letter}").into_bytes() }
        }
        Key::F(n @ 5..=12) => {
            const CODES: [u8; 8] = [15, 17, 18, 19, 20, 21, 23, 24];
            csi_tilde(CODES[(*n - 5) as usize], m)
        }
        Key::F(_) | Key::Other => return None,
        Key::Char(c) => {
            if m.ctrl {
                let ch = c.chars().next()?;
                let ctrl = match ch.to_ascii_lowercase() {
                    c @ 'a'..='z' => c as u8 - b'a' + 1,
                    '@' | '2' => 0x00,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '-' | '7' => 0x1f,
                    '?' | '8' => 0x7f,
                    _ => return text.map(|t| meta(t.as_bytes().to_vec())),
                };
                meta(vec![ctrl])
            } else if m.alt_left {
                // Left ⌥ = Meta: ESC + the unmodified character.
                meta(c.as_bytes().to_vec())
            } else {
                // Includes right-⌥ composed characters, carried in `text`.
                text.unwrap_or(c).as_bytes().to_vec()
            }
        }
    };
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(key: Key, text: Option<&str>, m: Mods) -> Vec<u8> {
        encode(&key, text, &m, &Modes::default()).unwrap()
    }

    #[test]
    fn plain_and_control() {
        assert_eq!(enc(Key::Char("a".into()), Some("a"), Mods::default()), b"a");
        assert_eq!(enc(Key::Char("c".into()), None, Mods { ctrl: true, ..Default::default() }), [3]);
        assert_eq!(enc(Key::Enter, None, Mods::default()), b"\r");
        assert_eq!(enc(Key::Backspace, None, Mods::default()), [0x7f]);
    }

    #[test]
    fn left_option_is_meta_right_option_composes() {
        let left = Mods { alt_left: true, ..Default::default() };
        assert_eq!(enc(Key::Char("b".into()), Some("b"), left), b"\x1bb");
        let right = Mods { alt_right: true, ..Default::default() };
        assert_eq!(enc(Key::Char("e".into()), Some("é"), right), "é".as_bytes());
    }

    #[test]
    fn arrows_follow_cursor_key_mode() {
        assert_eq!(enc(Key::Up, None, Mods::default()), b"\x1b[A");
        let app = Modes { app_cursor: true, ..Default::default() };
        assert_eq!(encode(&Key::Up, None, &Mods::default(), &app).unwrap(), b"\x1bOA");
        assert_eq!(enc(Key::Left, None, Mods { shift: true, ..Default::default() }), b"\x1b[1;2D");
    }
}
