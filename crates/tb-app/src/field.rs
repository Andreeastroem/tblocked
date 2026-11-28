//! A one-line text field (the search query, the line filter, search all panes) with the
//! macOS editing keys of the input editor (FEATURES §5), minus history and completion.

use unicode_segmentation::UnicodeSegmentation;

use crate::{Key, Mods};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Field {
    text: String,
    /// Byte offset of the caret (on a grapheme boundary).
    caret: usize,
    /// Everything is selected (after ⌘A or reopening ⌘F): typing replaces it.
    all: bool,
}

/// What a key did to the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Not a field key: let the caller handle it.
    Ignored,
    /// The caret or selection moved; the text is the same.
    Moved,
    Changed,
}

fn is_word(g: &str) -> bool {
    g.chars().any(|c| c.is_alphanumeric() || c == '_')
}

impl Field {
    pub fn new(text: &str) -> Field {
        Field { text: text.to_string(), caret: text.len(), all: false }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn all_selected(&self) -> bool {
        self.all && !self.text.is_empty()
    }

    pub fn select_all(&mut self) {
        self.all = true;
        self.caret = self.text.len();
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.caret = self.text.len();
        self.all = false;
    }

    /// Caret position in display cells (for drawing).
    pub fn caret_cells(&self) -> usize {
        use unicode_width::UnicodeWidthStr;
        self.text[..self.caret].width()
    }

    fn prev(&self, from: usize) -> usize {
        self.text[..from].grapheme_indices(true).next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self, from: usize) -> usize {
        self.text[from..].graphemes(true).next().map_or(from, |g| from + g.len())
    }

    fn word_left(&self, from: usize) -> usize {
        let gs: Vec<(usize, &str)> = self.text[..from].grapheme_indices(true).collect();
        let mut i = gs.len();
        while i > 0 && !is_word(gs[i - 1].1) {
            i -= 1;
        }
        while i > 0 && is_word(gs[i - 1].1) {
            i -= 1;
        }
        gs.get(i).map_or(from, |g| g.0)
    }

    fn word_right(&self, from: usize) -> usize {
        let mut at = from;
        let mut seen_word = false;
        for (i, g) in self.text[from..].grapheme_indices(true) {
            if is_word(g) {
                seen_word = true;
            } else if seen_word {
                return from + i;
            }
            at = from + i + g.len();
        }
        at
    }

    fn replace(&mut self, a: usize, b: usize, with: &str) {
        self.text.replace_range(a..b, with);
        self.caret = a + with.len();
        self.all = false;
    }

    pub fn insert(&mut self, s: &str) -> Edit {
        let s: String = s.chars().filter(|c| !c.is_control()).collect();
        if s.is_empty() {
            return Edit::Ignored;
        }
        if self.all_selected() {
            self.text.clear();
            self.caret = 0;
        }
        let at = self.caret;
        self.replace(at, at, &s);
        Edit::Changed
    }

    /// Paste: newlines become spaces (one line).
    pub fn paste(&mut self, s: &str) -> Edit {
        self.insert(&s.replace(['\r', '\n', '\t'], " "))
    }

    /// Editing keys. Text keys arrive as `Key::Char` with their text.
    pub fn key(&mut self, key: &Key, text: Option<&str>, mods: &Mods) -> Edit {
        let len = self.text.len();
        let deleting_all = self.all_selected();
        match key {
            Key::Backspace | Key::Delete if deleting_all => {
                self.replace(0, len, "");
                Edit::Changed
            }
            Key::Backspace => {
                let a = if mods.cmd {
                    0
                } else if mods.alt() || mods.ctrl {
                    self.word_left(self.caret)
                } else {
                    self.prev(self.caret)
                };
                if a == self.caret {
                    return Edit::Moved;
                }
                let b = self.caret;
                self.replace(a, b, "");
                Edit::Changed
            }
            Key::Delete => {
                let b = if mods.cmd {
                    len
                } else if mods.alt() {
                    self.word_right(self.caret)
                } else {
                    self.next(self.caret)
                };
                if b == self.caret {
                    return Edit::Moved;
                }
                let a = self.caret;
                self.replace(a, b, "");
                Edit::Changed
            }
            Key::Left | Key::Right | Key::Home | Key::End => {
                let right = matches!(key, Key::Right | Key::End);
                let to_end = mods.cmd || matches!(key, Key::Home | Key::End);
                // A selection collapses to its edge, like ⌘← / ⌘→.
                self.caret = if to_end || (self.all_selected() && !mods.alt()) {
                    if right { len } else { 0 }
                } else if mods.alt() {
                    if right { self.word_right(self.caret) } else { self.word_left(self.caret) }
                } else if right {
                    self.next(self.caret)
                } else {
                    self.prev(self.caret)
                };
                self.all = false;
                Edit::Moved
            }
            Key::Char(c) if mods.cmd => match c.to_lowercase().as_str() {
                "a" => {
                    self.select_all();
                    Edit::Moved
                }
                "v" => match tb_platform::clipboard::get_text() {
                    Some(t) => self.paste(&t),
                    None => Edit::Moved,
                },
                "c" => {
                    if self.all_selected() {
                        tb_platform::clipboard::set_text(&self.text);
                    }
                    Edit::Moved
                }
                "x" if self.all_selected() => {
                    tb_platform::clipboard::set_text(&self.text);
                    self.replace(0, len, "");
                    Edit::Changed
                }
                _ => Edit::Ignored,
            },
            Key::Char(c) if mods.ctrl => match c.to_lowercase().as_str() {
                "a" => {
                    self.caret = 0;
                    self.all = false;
                    Edit::Moved
                }
                "e" => {
                    self.caret = len;
                    self.all = false;
                    Edit::Moved
                }
                "u" => {
                    let b = self.caret;
                    self.replace(0, b, "");
                    Edit::Changed
                }
                "k" => {
                    let a = self.caret;
                    self.replace(a, len, "");
                    Edit::Changed
                }
                "w" => {
                    let (a, b) = (self.word_left(self.caret), self.caret);
                    self.replace(a, b, "");
                    Edit::Changed
                }
                _ => Edit::Ignored,
            },
            Key::Char(c) => self.insert(text.unwrap_or(c)),
            Key::Space if !mods.ctrl && !mods.cmd => self.insert(" "),
            _ => Edit::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(f: &mut Field, key: Key, mods: Mods) -> Edit {
        f.key(&key, None, &mods)
    }

    #[test]
    fn typing_and_word_keys() {
        let mut f = Field::default();
        for c in "hello wide world".chars() {
            f.key(&Key::Char(c.to_string()), None, &Mods::default());
        }
        assert_eq!(f.text(), "hello wide world");
        let alt = Mods { alt_left: true, ..Default::default() };
        k(&mut f, Key::Backspace, alt);
        assert_eq!(f.text(), "hello wide ");
        k(&mut f, Key::Left, alt);
        assert_eq!(f.caret(), 6);
        k(&mut f, Key::Backspace, Mods { cmd: true, ..Default::default() });
        assert_eq!(f.text(), "wide ");
        assert_eq!(f.caret(), 0);
        k(&mut f, Key::Delete, alt);
        assert_eq!(f.text(), " ");
    }

    #[test]
    fn select_all_is_replaced_by_typing() {
        let mut f = Field::new("old");
        f.select_all();
        f.key(&Key::Char("n".into()), Some("n"), &Mods::default());
        assert_eq!(f.text(), "n");
        f.select_all();
        k(&mut f, Key::Left, Mods::default());
        assert_eq!((f.caret(), f.all_selected()), (0, false));
        f.paste("a\nb");
        assert_eq!(f.text(), "a bn");
    }
}
