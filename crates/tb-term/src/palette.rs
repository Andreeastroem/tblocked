//! The 269-entry terminal palette: 16 ANSI colours, the 6×6×6 cube, the grey ramp, and
//! alacritty's named slots (foreground, background, cursor, dim colours…).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Rgb { r, g, b }
    }

    pub fn hex(s: &str) -> Option<Self> {
        let s = s.strip_prefix('#')?;
        let v = u32::from_str_radix(s, 16).ok()?;
        (s.len() == 6).then(|| Rgb::new((v >> 16) as u8, (v >> 8) as u8, v as u8))
    }

    pub fn scale(self, f: f32) -> Self {
        let s = |c: u8| (c as f32 * f).round().clamp(0.0, 255.0) as u8;
        Rgb::new(s(self.r), s(self.g), s(self.b))
    }
}

const FOREGROUND: usize = 256;
const BACKGROUND: usize = 257;
const CURSOR: usize = 258;
const DIM_BLACK: usize = 259;
const BRIGHT_FOREGROUND: usize = 267;
const DIM_FOREGROUND: usize = 268;
const COUNT: usize = 269;

#[derive(Clone, Debug)]
pub struct Palette {
    colors: [Rgb; COUNT],
}

impl Palette {
    pub fn new(ansi: [Rgb; 16], fg: Rgb, bg: Rgb, cursor: Rgb) -> Self {
        let mut colors = [Rgb::new(0, 0, 0); COUNT];
        colors[..16].copy_from_slice(&ansi);
        let level = |i: usize| if i == 0 { 0 } else { (55 + i * 40) as u8 };
        for r in 0..6 {
            for g in 0..6 {
                for b in 0..6 {
                    colors[16 + r * 36 + g * 6 + b] = Rgb::new(level(r), level(g), level(b));
                }
            }
        }
        for i in 0..24 {
            let v = (8 + i * 10) as u8;
            colors[232 + i] = Rgb::new(v, v, v);
        }
        colors[FOREGROUND] = fg;
        colors[BACKGROUND] = bg;
        colors[CURSOR] = cursor;
        for i in 0..8 {
            colors[DIM_BLACK + i] = ansi[i].scale(0.66);
        }
        colors[BRIGHT_FOREGROUND] = fg;
        colors[DIM_FOREGROUND] = fg.scale(0.66);
        Palette { colors }
    }

    pub fn get(&self, i: usize) -> Rgb {
        self.colors.get(i).copied().unwrap_or(self.colors[FOREGROUND])
    }

    pub fn foreground(&self) -> Rgb {
        self.colors[FOREGROUND]
    }

    pub fn background(&self) -> Rgb {
        self.colors[BACKGROUND]
    }

    pub fn cursor(&self) -> Rgb {
        self.colors[CURSOR]
    }
}

impl Default for Palette {
    /// "glass night" (FEATURES §7): foreground #d7dae0, accent #7aa2f7, pane tint #141824.
    fn default() -> Self {
        let h = |s| Rgb::hex(s).unwrap();
        Palette::new(
            [
                h("#1d202f"),
                h("#f7768e"),
                h("#9ece6a"),
                h("#e0af68"),
                h("#7aa2f7"),
                h("#bb9af7"),
                h("#7dcfff"),
                h("#a9b1d6"),
                h("#414868"),
                h("#ff7a93"),
                h("#b9f27c"),
                h("#ff9e64"),
                h("#7da6ff"),
                h("#c0a8ff"),
                h("#0db9d7"),
                h("#d7dae0"),
            ],
            h("#d7dae0"),
            h("#141824"),
            h("#7aa2f7"),
        )
    }
}
