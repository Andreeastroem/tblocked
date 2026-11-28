//! Our own input event types (ARCHITECTURE §3.1): `src/main.rs` translates winit events
//! into these, so nothing below the binary depends on the windowing library.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    /// Left ⌥: Meta while a program runs (`option_as_meta = "left"`, FEATURES §5).
    pub alt_left: bool,
    /// Right ⌥: composes special characters (the text already carries the result).
    pub alt_right: bool,
    pub cmd: bool,
}

impl Mods {
    pub fn alt(&self) -> bool {
        self.alt_left || self.alt_right
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Char(String),
    Enter,
    Tab,
    Backspace,
    Escape,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F(u8),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Press(MouseButton),
    Release(MouseButton),
    /// Pointer moved; `Some` while a button is held.
    Move(Option<MouseButton>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Key {
        key: Key,
        /// Text the key produces with the current layout and modifiers (right ⌥ composed).
        text: Option<String>,
        mods: Mods,
    },
    Paste(String),
    /// Wheel/trackpad scroll in lines (positive = towards history), and the cell under
    /// the pointer on the live terminal screen, if any.
    Scroll {
        lines: f32,
        cell: Option<(u16, u16)>,
        mods: Mods,
    },
    /// A mouse event over the live terminal screen (`cell` = column, row), or outside it.
    Mouse {
        kind: MouseKind,
        cell: Option<(u16, u16)>,
        mods: Mods,
    },
    Focus(bool),
}
