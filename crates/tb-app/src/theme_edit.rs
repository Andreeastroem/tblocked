//! The theme editor drawer (FEATURES §7, ⌘,): presets, background kind, colours and
//! sliders. Edits apply live and are written to config.toml shortly after.

use tb_config::theme::BgKind;
use tb_config::{Color, ThemeConfig};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorField {
    Bg(u8),
    Tint,
    Fg,
    Accent,
    Accent2,
    /// Border of the unfocused panes (unset: white or black, by the tint).
    Border,
    /// Border of the focused pane (unset: the accent).
    ActiveBorder,
}

impl ColorField {
    pub fn get(self, t: &ThemeConfig) -> Color {
        match self {
            ColorField::Bg(i) => t.background.colors[i as usize % 3],
            ColorField::Tint => t.pane.tint,
            ColorField::Fg => t.foreground,
            ColorField::Accent => t.accent,
            ColorField::Accent2 => t.accent_secondary,
            ColorField::Border => {
                t.pane.border_color.unwrap_or(if t.pane.tint.luma() > 0.5 { Color([0; 3]) } else { Color([0xff; 3]) })
            }
            ColorField::ActiveBorder => t.pane.active_border_color.unwrap_or(t.accent),
        }
    }

    pub fn set(self, t: &mut ThemeConfig, c: Color) {
        match self {
            ColorField::Bg(i) => t.background.colors[i as usize % 3] = c,
            ColorField::Tint => t.pane.tint = c,
            ColorField::Fg => t.foreground = c,
            ColorField::Accent => t.accent = c,
            ColorField::Accent2 => t.accent_secondary = c,
            ColorField::Border => t.pane.border_color = Some(c),
            ColorField::ActiveBorder => t.pane.active_border_color = Some(c),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderField {
    Angle,
    /// Window opacity (the background's alpha).
    Window,
    Opacity,
    Blur,
    Border,
    Radius,
    /// Strength of the focused pane's border.
    ActiveBorder,
    /// Corner radius of the focused pane.
    ActiveRadius,
    Ghost,
    /// Rail labels and header buttons.
    Chrome,
    /// Secondary text.
    Dim,
    /// Opacity of the drawer itself.
    Drawer,
}

impl SliderField {
    pub const ALL_PANE: [SliderField; 6] = [
        SliderField::Opacity,
        SliderField::Blur,
        SliderField::Border,
        SliderField::Radius,
        SliderField::ActiveBorder,
        SliderField::ActiveRadius,
    ];

    /// (min, max, step), as in the demo's theme drawer.
    pub fn range(self) -> (f32, f32, f32) {
        match self {
            SliderField::Angle => (0.0, 360.0, 1.0),
            SliderField::Window => (0.0, 1.0, 0.01),
            SliderField::Opacity => (0.1, 1.0, 0.01),
            SliderField::Blur => (0.0, 40.0, 1.0),
            SliderField::Border => (0.0, 0.4, 0.01),
            SliderField::Radius => (0.0, 20.0, 1.0),
            SliderField::ActiveBorder => (0.0, 1.0, 0.01),
            SliderField::ActiveRadius => (0.0, 20.0, 1.0),
            SliderField::Ghost => (0.15, 0.9, 0.01),
            SliderField::Chrome => (0.3, 1.0, 0.01),
            SliderField::Dim => (0.3, 1.0, 0.01),
            SliderField::Drawer => (0.4, 1.0, 0.01),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SliderField::Angle => "angle",
            SliderField::Window => "window",
            SliderField::Opacity => "opacity",
            SliderField::Blur => "blur",
            SliderField::Border => "border",
            SliderField::Radius => "radius",
            SliderField::ActiveBorder => "active",
            SliderField::ActiveRadius => "act. rad",
            SliderField::Ghost => "ghost",
            SliderField::Chrome => "chrome",
            SliderField::Dim => "dim text",
            SliderField::Drawer => "drawer",
        }
    }

    pub fn get(self, t: &ThemeConfig) -> f32 {
        match self {
            SliderField::Angle => t.background.angle,
            SliderField::Window => t.background.opacity,
            SliderField::Opacity => t.pane.opacity,
            SliderField::Blur => t.pane.blur,
            SliderField::Border => t.pane.border,
            SliderField::Radius => t.pane.radius,
            SliderField::ActiveBorder => t.pane.active_border_opacity,
            SliderField::ActiveRadius => t.pane.active_radius.unwrap_or(t.pane.radius),
            SliderField::Ghost => t.suggestion_opacity,
            SliderField::Chrome => t.chrome_text,
            SliderField::Dim => t.dim_text,
            SliderField::Drawer => t.drawer_opacity,
        }
    }

    pub fn set(self, t: &mut ThemeConfig, v: f32) {
        let (lo, hi, step) = self.range();
        let v = ((v.clamp(lo, hi) / step).round() * step).clamp(lo, hi);
        match self {
            SliderField::Angle => t.background.angle = v,
            SliderField::Window => t.background.opacity = v,
            SliderField::Opacity => t.pane.opacity = v,
            SliderField::Blur => t.pane.blur = v,
            SliderField::Border => t.pane.border = v,
            SliderField::Radius => t.pane.radius = v,
            SliderField::ActiveBorder => t.pane.active_border_opacity = v,
            SliderField::ActiveRadius => t.pane.active_radius = Some(v),
            SliderField::Ghost => t.suggestion_opacity = v,
            SliderField::Chrome => t.chrome_text = v,
            SliderField::Dim => t.dim_text = v,
            SliderField::Drawer => t.drawer_opacity = v,
        }
    }

    /// The value as shown next to the slider.
    pub fn display(self, t: &ThemeConfig) -> String {
        let v = self.get(t);
        match self {
            SliderField::Angle => format!("{v:.0}°"),
            SliderField::Window
            | SliderField::Opacity
            | SliderField::Border
            | SliderField::ActiveBorder
            | SliderField::Ghost
            | SliderField::Chrome
            | SliderField::Dim
            | SliderField::Drawer => {
                format!("{:.0}%", v * 100.0)
            }
            SliderField::Blur | SliderField::Radius | SliderField::ActiveRadius => format!("{v:.0}px"),
        }
    }

    /// Set from a pointer position: `frac` 0..1 along the track.
    pub fn set_frac(self, t: &mut ThemeConfig, frac: f32) {
        let (lo, hi, _) = self.range();
        self.set(t, lo + frac.clamp(0.0, 1.0) * (hi - lo));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThemeHit {
    Close,
    Preset(usize),
    Kind(BgKind),
    Color(ColorField),
    Slider(SliderField),
    /// Collapse or expand section `i` (presets, background, panes, text).
    Section(usize),
}

/// State of the open drawer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThemeEditor {
    /// Sections folded shut: presets, background, panes, text & accents.
    pub collapsed: [bool; 4],
    /// The control the keyboard is on (Tab / ⇧Tab move it; shown with a ring).
    pub focus: Option<ThemeHit>,
    /// A colour being typed as hex (the text without `#`).
    pub editing: Option<(ColorField, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sliders_snap_and_clamp() {
        let mut t = ThemeConfig::default();
        SliderField::Opacity.set_frac(&mut t, 0.5);
        assert!((t.pane.opacity - 0.55).abs() < 1e-4);
        SliderField::Radius.set(&mut t, 99.0);
        assert_eq!(t.pane.radius, 20.0);
        assert_eq!(SliderField::Radius.display(&t), "20px");
        ColorField::Bg(2).set(&mut t, Color([1, 2, 3]));
        assert_eq!(t.background.colors[2], Color([1, 2, 3]));
    }

    #[test]
    fn focused_border_controls_show_the_effective_values() {
        let mut t = ThemeConfig::default();
        assert_eq!(ColorField::ActiveBorder.get(&t), t.accent);
        assert_eq!(ColorField::Border.get(&t), Color([0xff; 3]));
        assert_eq!(SliderField::ActiveRadius.get(&t), t.pane.radius);
        assert_eq!(SliderField::ActiveBorder.display(&t), "60%");
        SliderField::ActiveRadius.set(&mut t, 3.0);
        assert_eq!(t.pane.active_radius, Some(3.0));
        ColorField::ActiveBorder.set(&mut t, Color([1, 2, 3]));
        assert_eq!(t.pane.active_border_color, Some(Color([1, 2, 3])));
    }
}
