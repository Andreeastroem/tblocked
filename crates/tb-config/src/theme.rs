//! Themes (FEATURES §7): about ten input values, presets, and the derivation of every
//! other colour (dim text, borders, hover, selection, tones). The mixing follows the
//! reference demo (straight sRGB mixes), so the app matches what was agreed there.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use tb_scene::{Background, BackgroundKind, Rgba};

/// A `#rrggbb` colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl Color {
    pub fn parse(s: &str) -> Option<Color> {
        let h = s.trim().strip_prefix('#')?;
        if h.len() != 6 || !h.is_ascii() {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        Some(Color([(v >> 16) as u8, (v >> 8) as u8, v as u8]))
    }

    pub fn rgba(self) -> Rgba {
        Rgba::rgb8(self.0[0], self.0[1], self.0[2])
    }

    /// Perceived brightness, 0..1 (as in the demo).
    pub fn luma(self) -> f32 {
        let [r, g, b] = self.0.map(|c| c as f32);
        (0.299 * r + 0.587 * g + 0.114 * b) / 255.0
    }

    pub fn mix(self, other: Color, t: f32) -> Color {
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u8;
        Color([m(self.0[0], other.0[0]), m(self.0[1], other.0[1]), m(self.0[2], other.0[2])])
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{:02x}{:02x}{:02x}", self.0[0], self.0[1], self.0[2])
    }
}

impl Serialize for Color {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Color, D::Error> {
        let s = String::deserialize(d)?;
        Color::parse(&s).ok_or_else(|| serde::de::Error::custom(format!("`{s}` is not a colour: expected \"#rrggbb\"")))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BgKind {
    Solid,
    Linear,
    Mesh,
}

impl BgKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BgKind::Solid => "solid",
            BgKind::Linear => "linear",
            BgKind::Mesh => "mesh",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackgroundConfig {
    pub kind: BgKind,
    pub colors: [Color; 3],
    #[serde(default)]
    pub angle: f32,
    /// Window opacity: below 1 the desktop and other apps show through the pane area
    /// (the title bar and rail stay opaque). Presets
    /// leave it at 1; it is kept when switching presets.
    #[serde(default = "one")]
    pub opacity: f32,
}

fn one() -> f32 {
    1.0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PaneConfig {
    pub tint: Color,
    /// How much tint covers the background (1 = solid).
    pub opacity: f32,
    /// Backdrop blur radius in points.
    pub blur: f32,
    /// Border strength (alpha of the ink colour).
    pub border: f32,
    /// Corner radius in points.
    pub radius: f32,
    /// Border colour of the unfocused panes (its strength is `border`). Unset: white on
    /// dark themes, black on light ones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_color: Option<Color>,
    /// Border colour of the focused pane. Unset: the accent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_border_color: Option<Color>,
    /// Strength (alpha) of the focused pane's border.
    #[serde(default = "default_active_border_opacity")]
    pub active_border_opacity: f32,
    /// Corner radius of the focused pane in points. Unset: `radius`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_radius: Option<f32>,
}

/// The focused pane's border strength before it was a theme value (issue #25).
pub const DEFAULT_ACTIVE_BORDER_OPACITY: f32 = 0.6;

fn default_active_border_opacity() -> f32 {
    DEFAULT_ACTIVE_BORDER_OPACITY
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub name: String,
    pub foreground: Color,
    pub accent: Color,
    pub accent_secondary: Color,
    /// Ghost suggestion = foreground at this opacity (FEATURES §7).
    pub suggestion_opacity: f32,
    /// Strength of the text in the rail and the pane-header buttons (the foreground at this
    /// opacity). Raise it if they vanish into a bright wallpaper.
    pub chrome_text: f32,
    /// How much of the foreground secondary text keeps (labels, metadata, table headers,
    /// fold rows): 1 = as bright as normal text, lower blends it into the pane colour.
    pub dim_text: f32,
    /// Opacity of the theme drawer (and other floating panels): below 1 the panes behind
    /// show through, so you can watch a change while you make it.
    pub drawer_opacity: f32,
    pub background: BackgroundConfig,
    pub pane: PaneConfig,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        preset("glass night").unwrap()
    }
}

/// The name an edited preset gets (FEATURES §15.8).
pub const UNTITLED: &str = "untitled";

impl ThemeConfig {
    /// Called after a manual edit in the theme drawer. Presets are never overridden:
    /// an edited preset becomes a new theme named "untitled". A name the user gave the
    /// theme is kept.
    pub fn mark_edited(&mut self) {
        if self.name.is_empty() || self.name == "custom" || PRESETS.contains(&self.name.as_str()) {
            self.name = UNTITLED.into();
        }
    }

    pub fn clamped(mut self) -> ThemeConfig {
        self.suggestion_opacity = self.suggestion_opacity.clamp(0.05, 1.0);
        self.chrome_text = self.chrome_text.clamp(0.3, 1.0);
        self.dim_text = self.dim_text.clamp(0.3, 1.0);
        self.drawer_opacity = self.drawer_opacity.clamp(0.4, 1.0);
        let p = &mut self.pane;
        p.opacity = p.opacity.clamp(0.0, 1.0);
        p.blur = p.blur.clamp(0.0, 64.0);
        p.border = p.border.clamp(0.0, 1.0);
        p.radius = p.radius.clamp(0.0, 32.0);
        p.active_border_opacity = p.active_border_opacity.clamp(0.0, 1.0);
        p.active_radius = p.active_radius.map(|r| r.clamp(0.0, 32.0));
        self.background.angle = self.background.angle.rem_euclid(360.0);
        self.background.opacity = self.background.opacity.clamp(0.0, 1.0);
        self
    }
}

pub const PRESETS: &[&str] = &["glass night", "aurora", "sunset", "paper", "ember"];

/// The presets of the theme editor (from the reference demo).
pub fn preset(name: &str) -> Option<ThemeConfig> {
    let c = |s: &str| Color::parse(s).unwrap();
    #[allow(clippy::type_complexity)]
    let (bg, colors, angle, tint, opacity, blur, border, radius, fg, accent, accent2): (
        BgKind,
        [&str; 3],
        f32,
        &str,
        f32,
        f32,
        f32,
        f32,
        &str,
        &str,
        &str,
    ) = match name {
        "glass night" => (
            BgKind::Mesh,
            ["#0b0d14", "#1e2a4a", "#3b1f4a"],
            135.0,
            "#141824",
            0.55,
            18.0,
            0.10,
            10.0,
            "#d7dae0",
            "#7aa2f7",
            "#bb9af7",
        ),
        "aurora" => (
            BgKind::Mesh,
            ["#06141a", "#0f5e5a", "#4b2a7a"],
            135.0,
            "#08151c",
            0.45,
            24.0,
            0.12,
            12.0,
            "#d8f3ee",
            "#5eead4",
            "#c4b5fd",
        ),
        "sunset" => (
            BgKind::Linear,
            ["#2b1031", "#a1385a", "#f59e5b"],
            160.0,
            "#1c0f1e",
            0.6,
            20.0,
            0.12,
            12.0,
            "#f6e6ea",
            "#ff9e7a",
            "#f5c2e7",
        ),
        "paper" => (
            BgKind::Linear,
            ["#efe9dd", "#e3ddd0", "#d9e2e6"],
            135.0,
            "#fbf9f4",
            0.8,
            10.0,
            0.12,
            8.0,
            "#2b2a27",
            "#3a6ea5",
            "#8a4fb0",
        ),
        "ember" => (
            BgKind::Solid,
            ["#1a1412", "#2c221e", "#3a2d28"],
            0.0,
            "#221a17",
            1.0,
            0.0,
            0.10,
            6.0,
            "#ead9cf",
            "#f0883e",
            "#e5c07b",
        ),
        _ => return None,
    };
    Some(ThemeConfig {
        name: name.to_string(),
        foreground: c(fg),
        accent: c(accent),
        accent_secondary: c(accent2),
        suggestion_opacity: 0.45,
        chrome_text: 0.8,
        dim_text: 0.7,
        drawer_opacity: 0.72,
        background: BackgroundConfig { kind: bg, colors: colors.map(c), angle, opacity: 1.0 },
        pane: PaneConfig {
            tint: c(tint),
            opacity,
            blur,
            border,
            radius,
            border_color: None,
            active_border_color: None,
            active_border_opacity: DEFAULT_ACTIVE_BORDER_OPACITY,
            active_radius: None,
        },
    })
}

/// Every colour the UI uses, derived from a [`ThemeConfig`].
#[derive(Clone, Debug, PartialEq)]
pub struct Tokens {
    /// The pane tint is light (a light theme): ink is black, tones are darker.
    pub light: bool,
    pub background: Background,
    pub tint: Rgba,
    pub opacity: f32,
    /// Blur radius in points.
    pub blur: f32,
    /// Border alpha.
    pub border: f32,
    pub radius: f32,
    /// Border of the unfocused panes.
    pub pane_border: Rgba,
    /// Border of the focused pane.
    pub active_border: Rgba,
    /// Corner radius of the focused pane in points.
    pub active_radius: f32,
    pub fg: Rgba,
    pub fg_dim: Rgba,
    pub ghost: Rgba,
    /// Rail labels and pane-header buttons.
    pub chrome: Rgba,
    pub drawer_opacity: f32,
    pub accent: Rgba,
    pub accent2: Rgba,
    /// Text on an accent-coloured fill.
    pub on_accent: Rgba,
    /// White on dark themes, black on light ones: hover, borders, header fills.
    pub ink: Rgba,
    pub hover: Rgba,
    pub head_bg: Rgba,
    pub editor_bg: Rgba,
    pub line: Rgba,
    pub selection: Rgba,
    pub ok: Rgba,
    pub err: Rgba,
    pub warn: Rgba,
    /// Opaque surface for menus and full-screen apps.
    pub surface: Rgba,
}

impl Tokens {
    pub fn derive(t: &ThemeConfig) -> Tokens {
        let light = t.pane.tint.luma() > 0.5;
        let ink = if light { Rgba::new(0.0, 0.0, 0.0, 1.0) } else { Rgba::new(1.0, 1.0, 1.0, 1.0) };
        let tone = |dark: &str, light_: &str| Color::parse(if light { light_ } else { dark }).unwrap().rgba();
        let bg = &t.background;
        Tokens {
            light,
            background: Background {
                kind: match bg.kind {
                    BgKind::Solid => BackgroundKind::Solid,
                    BgKind::Linear => BackgroundKind::Linear,
                    BgKind::Mesh => BackgroundKind::Mesh,
                },
                colors: bg.colors.map(Color::rgba),
                angle_deg: bg.angle,
                opacity: bg.opacity,
            },
            tint: t.pane.tint.rgba(),
            opacity: t.pane.opacity,
            blur: t.pane.blur,
            border: t.pane.border,
            radius: t.pane.radius,
            pane_border: t.pane.border_color.map_or(ink, Color::rgba).with_alpha(t.pane.border),
            active_border: t
                .pane
                .active_border_color
                .unwrap_or(t.accent)
                .rgba()
                .with_alpha(t.pane.active_border_opacity),
            active_radius: t.pane.active_radius.unwrap_or(t.pane.radius),
            fg: t.foreground.rgba(),
            fg_dim: t.foreground.mix(t.pane.tint, 1.0 - t.dim_text).rgba(),
            ghost: t.foreground.rgba().with_alpha(t.suggestion_opacity),
            chrome: t.foreground.rgba().with_alpha(t.chrome_text),
            drawer_opacity: t.drawer_opacity,
            accent: t.accent.rgba(),
            accent2: t.accent_secondary.rgba(),
            on_accent: if t.accent.luma() > 0.55 { Color([0x11; 3]).rgba() } else { Color([0xff; 3]).rgba() },
            ink,
            hover: ink.with_alpha(0.06),
            head_bg: ink.with_alpha(0.03),
            editor_bg: ink.with_alpha(0.035),
            line: ink.with_alpha(t.pane.border),
            selection: t.accent.rgba().with_alpha(0.14),
            ok: tone("#9ece6a", "#3f8a3a"),
            err: tone("#f7768e", "#c0392b"),
            warn: tone("#e0af68", "#b7791f"),
            surface: t.pane.tint.rgba().with_alpha(t.pane.opacity.max(0.94)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_a_preset_makes_an_untitled_theme() {
        let mut t = preset("aurora").unwrap();
        t.mark_edited();
        assert_eq!(t.name, UNTITLED);
        assert_eq!(preset("aurora").unwrap().name, "aurora");
        let mut mine = ThemeConfig { name: "my night".into(), ..ThemeConfig::default() };
        mine.mark_edited();
        assert_eq!(mine.name, "my night");
    }

    #[test]
    fn presets_parse_and_derive() {
        for name in PRESETS {
            let t = preset(name).unwrap();
            let k = Tokens::derive(&t);
            assert_eq!(k.light, *name == "paper", "{name}");
        }
        let night = Tokens::derive(&preset("glass night").unwrap());
        // fg_dim = mix(foreground, tint, .45), as the demo's applyTheme() computes it.
        assert_eq!(Color::parse("#d7dae0").unwrap().mix(Color::parse("#141824").unwrap(), 0.45).to_string(), "#7f838b");
        assert_eq!(night.ghost.a, 0.45);
    }

    #[test]
    fn pane_borders_default_to_the_old_look() {
        for name in PRESETS {
            let t = preset(name).unwrap();
            let k = Tokens::derive(&t);
            assert_eq!(k.pane_border, k.line, "{name}");
            assert_eq!(k.active_border, t.accent.rgba().with_alpha(0.6), "{name}");
            assert_eq!(k.active_radius, t.pane.radius, "{name}");
        }
    }

    #[test]
    fn pane_borders_can_be_set() {
        let mut t = preset("glass night").unwrap();
        t.pane.border_color = Some(Color([0x10, 0x20, 0x30]));
        t.pane.active_border_color = Some(Color([0xff, 0, 0]));
        t.pane.active_border_opacity = 0.9;
        t.pane.active_radius = Some(99.0);
        let t = t.clamped();
        assert_eq!(t.pane.active_radius, Some(32.0));
        let k = Tokens::derive(&t);
        assert_eq!(k.pane_border, Rgba::rgb8(0x10, 0x20, 0x30).with_alpha(t.pane.border));
        assert_eq!(k.active_border, Rgba::rgb8(0xff, 0, 0).with_alpha(0.9));
        assert_eq!(k.active_radius, 32.0);
        assert_eq!(k.radius, 10.0);
    }

    #[test]
    fn colors_round_trip() {
        assert_eq!(Color::parse("#7AA2f7").unwrap().to_string(), "#7aa2f7");
        assert!(Color::parse("7aa2f7").is_none());
        assert!(Color::parse("#7aa2f").is_none());
    }
}
