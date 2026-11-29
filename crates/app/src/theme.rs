//! Quiet neutral colors for light and dark mode, following the system appearance.

use gpui::{Hsla, Window, WindowAppearance, rgb};

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub background: Hsla,
    /// Bars, input fields, placeholders.
    pub surface: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub divider: Hsla,
    /// Focus rings and actions.
    pub accent: Hsla,
    pub error: Hsla,
    /// Behind figure images, white in both modes: figures are often transparent PNGs drawn
    /// in black, unreadable on a dark background.
    pub figure_paper: Hsla,
}

impl Theme {
    /// The text colour as 0xRRGGBB, for things drawn outside gpui (rendered formulas).
    pub fn text_rgb(&self) -> u32 {
        let c = gpui::Rgba::from(self.text);
        let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u32;
        byte(c.r) << 16 | byte(c.g) << 8 | byte(c.b)
    }

    pub fn for_window(window: &Window) -> Self {
        match window.appearance() {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
        }
    }

    fn light() -> Self {
        Self {
            background: rgb(0xffffff).into(),
            surface: rgb(0xf5f5f7).into(),
            text: rgb(0x1d1d1f).into(),
            muted: rgb(0x6e6e73).into(),
            divider: rgb(0xe5e5ea).into(),
            accent: rgb(0x0a64d6).into(),
            error: rgb(0xc4271e).into(),
            figure_paper: rgb(0xffffff).into(),
        }
    }

    fn dark() -> Self {
        Self {
            background: rgb(0x1c1c1e).into(),
            surface: rgb(0x2c2c2e).into(),
            text: rgb(0xf2f2f7).into(),
            muted: rgb(0x98989d).into(),
            divider: rgb(0x38383a).into(),
            accent: rgb(0x4c9eff).into(),
            error: rgb(0xff6961).into(),
            figure_paper: rgb(0xffffff).into(),
        }
    }
}
