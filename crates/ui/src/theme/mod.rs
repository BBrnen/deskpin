//! Design tokens for Deskpin: neutral base + warm amber default and 5 selectable accents,
//! Dark & Light OKLCH palettes, concentric radii, and embedded `IBM Plex Sans` + `Geist Mono` fonts.

pub mod icons;
pub mod ui;

use common::config::{AccentColor, BentoStyle, GlassFrost};
use rune::tok::{Family, TextStyle};
use rune::{Color, Shadow, oklch, oklcha};

pub static IBM_PLEX_SANS: &[u8] = include_bytes!("../../assets/IBMPlexSans-Variable.ttf");
pub static GEIST_MONO: &[u8] = include_bytes!("../../assets/GeistMono-Variable.ttf");
pub const FONTS: &[&[u8]] = &[IBM_PLEX_SANS, GEIST_MONO];
pub const FAMILIES: (&str, &str) = ("IBM Plex Sans", "Geist Mono");

/// Outer transparent margin around every borderless Bento card so soft elevation shadows never clip.
pub const SHADOW_PAD: f32 = 20.0;

/// Concentric radius scale (outer Bento 20pt, padding 16pt -> inner tiles 12pt, controls 10pt).
pub const R_SM: f32 = 6.0;
pub const R_MD: f32 = 10.0;
pub const R_LG: f32 = 12.0;
pub const R_XL: f32 = 20.0;
pub const R_FULL: f32 = 9999.0;

pub mod ty {
    use super::{Family, TextStyle};

    pub const H1: TextStyle = TextStyle::new(20.0, 600.0).lh(26.0).tracking(-0.3);
    pub const H2: TextStyle = TextStyle::new(16.0, 600.0).lh(22.0).tracking(-0.2);
    pub const TITLE: TextStyle = TextStyle::new(15.0, 600.0).lh(20.0).tracking(-0.1);
    pub const BODY: TextStyle = TextStyle::new(14.0, 400.0).lh(20.0);
    pub const BODY_MED: TextStyle = TextStyle::new(14.0, 500.0).lh(20.0);
    pub const SM: TextStyle = TextStyle::new(13.0, 400.0).lh(18.0);
    pub const SM_MED: TextStyle = TextStyle::new(13.0, 500.0).lh(18.0);
    pub const XS: TextStyle = TextStyle::new(12.5, 500.0).lh(16.0);
    pub const TILE: TextStyle = TextStyle::new(12.5, 500.0).lh(15.5);
    pub const MONO: TextStyle = TextStyle::new(13.0, 500.0)
        .family(Family::Mono)
        .lh(18.0)
        .features("'tnum' 1");
    pub const MONO_SM: TextStyle = TextStyle::new(12.0, 500.0)
        .family(Family::Mono)
        .lh(16.0)
        .features("'tnum' 1");
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    pub background: Color,
    pub foreground: Color,
    pub card: Color,
    pub popover: Color,
    pub primary: Color,
    pub primary_highlight: Color,
    pub primary_foreground: Color,
    pub secondary: Color,
    pub secondary_foreground: Color,
    pub muted: Color,
    pub muted_foreground: Color,
    pub destructive: Color,
    pub destructive_bg: Color,
    pub destructive_hover: Color,
    pub border: Color,
    pub input: Color,
    pub input_bg: Color,
    pub ring: Color,
    pub hover: Color,
    pub pressed: Color,
    pub scrim: Color,
    pub glass_tint: Color,
}

impl Palette {
    pub fn from_style(style: BentoStyle) -> Self {
        Self::of(style.theme.is_dark(), style.accent, style.glass_frost)
    }

    pub fn of(dark: bool, accent: AccentColor, frost: GlassFrost) -> Self {
        let (primary, primary_highlight, primary_foreground) = accent_colors(accent, dark);
        if dark {
            let fg = oklch(0.985, 0.0, 0.0);
            let destructive = oklch(0.704, 0.191, 22.216);
            Self {
                dark: true,
                background: oklch(0.145, 0.0, 0.0),
                foreground: fg,
                card: oklch(0.205, 0.0, 0.0),
                popover: oklch(0.205, 0.0, 0.0),
                primary,
                primary_highlight,
                primary_foreground,
                secondary: oklch(0.274, 0.006, 286.033),
                secondary_foreground: fg,
                muted: oklch(0.269, 0.0, 0.0),
                muted_foreground: oklch(0.708, 0.0, 0.0),
                destructive,
                destructive_bg: destructive.alpha(0.18),
                destructive_hover: destructive.alpha(0.28),
                border: oklcha(1.0, 0.0, 0.0, 0.10),
                input: oklcha(1.0, 0.0, 0.0, 0.15),
                input_bg: oklcha(1.0, 0.0, 0.0, 0.07),
                ring: oklch(0.556, 0.0, 0.0),
                hover: fg.alpha(0.08),
                pressed: fg.alpha(0.14),
                scrim: oklcha(0.0, 0.0, 0.0, 0.50),
                glass_tint: oklcha(0.16, 0.004, 260.0, frost.tint_alpha(true)),
            }
        } else {
            let fg = oklch(0.145, 0.0, 0.0);
            let destructive = oklch(0.577, 0.245, 27.325);
            Self {
                dark: false,
                background: oklch(1.0, 0.0, 0.0),
                foreground: fg,
                card: oklch(1.0, 0.0, 0.0),
                popover: oklch(1.0, 0.0, 0.0),
                primary,
                primary_highlight,
                primary_foreground,
                secondary: oklch(0.967, 0.001, 286.375),
                secondary_foreground: oklch(0.21, 0.006, 285.885),
                muted: oklch(0.97, 0.0, 0.0),
                muted_foreground: oklch(0.42, 0.0, 0.0),
                destructive,
                destructive_bg: destructive.alpha(0.10),
                destructive_hover: destructive.alpha(0.18),
                border: oklch(0.86, 0.0, 0.0),
                input: oklch(0.82, 0.0, 0.0),
                input_bg: oklch(0.975, 0.0, 0.0),
                ring: oklch(0.708, 0.0, 0.0),
                hover: fg.alpha(0.06),
                pressed: fg.alpha(0.11),
                scrim: oklcha(0.0, 0.0, 0.0, 0.34),
                glass_tint: oklcha(0.985, 0.0, 0.0, frost.tint_alpha(false)),
            }
        }
    }

    pub fn shadow_bento(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 8.0,
            blur: 24.0,
            spread: -4.0,
            color: oklcha(0.0, 0.0, 0.0, if self.dark { 0.42 } else { 0.16 }),
            inset: false,
        }
    }

    pub fn shadow_dialog(&self) -> Shadow {
        Shadow {
            x: 0.0,
            y: 16.0,
            blur: 40.0,
            spread: -6.0,
            color: oklcha(0.0, 0.0, 0.0, if self.dark { 0.56 } else { 0.22 }),
            inset: false,
        }
    }

    /// Subtle tile fill inside a glass or solid Bento.
    pub fn tile_idle(&self, glass: bool) -> Color {
        if glass {
            if self.dark {
                oklcha(1.0, 0.0, 0.0, 0.04)
            } else {
                oklcha(1.0, 0.0, 0.0, 0.36)
            }
        } else if self.dark {
            oklcha(1.0, 0.0, 0.0, 0.03)
        } else {
            self.muted.alpha(0.55)
        }
    }

    pub fn tile_hover(&self, glass: bool) -> Color {
        if glass {
            if self.dark {
                oklcha(1.0, 0.0, 0.0, 0.11)
            } else {
                oklcha(1.0, 0.0, 0.0, 0.62)
            }
        } else {
            self.hover
        }
    }
}

pub fn accent_swatch(accent: AccentColor, dark: bool) -> Color {
    accent_colors(accent, dark).1
}

/// Returns `(primary_fill, highlight_ring_or_badge, primary_foreground)` for each café accent.
fn accent_colors(accent: AccentColor, dark: bool) -> (Color, Color, Color) {
    match (accent, dark) {
        // Default warm amber tokens
        (AccentColor::Amber, true) => (
            oklch(0.473, 0.137, 46.201),
            oklch(0.769, 0.188, 70.08),
            oklch(0.987, 0.022, 95.277),
        ),
        (AccentColor::Amber, false) => (
            oklch(0.555, 0.163, 48.998),
            oklch(0.666, 0.179, 58.318),
            oklch(0.987, 0.022, 95.277),
        ),
        (AccentColor::Emerald, true) => (
            oklch(0.48, 0.125, 163.0),
            oklch(0.72, 0.17, 162.5),
            oklch(0.985, 0.015, 165.0),
        ),
        (AccentColor::Emerald, false) => (
            oklch(0.51, 0.14, 163.0),
            oklch(0.60, 0.15, 163.0),
            oklch(0.985, 0.015, 165.0),
        ),
        (AccentColor::Blue, true) => (
            oklch(0.49, 0.16, 255.0),
            oklch(0.70, 0.16, 252.0),
            oklch(0.985, 0.01, 255.0),
        ),
        (AccentColor::Blue, false) => (
            oklch(0.52, 0.18, 255.0),
            oklch(0.58, 0.18, 255.0),
            oklch(0.985, 0.01, 255.0),
        ),
        (AccentColor::Slate, true) => (
            oklch(0.42, 0.02, 255.0),
            oklch(0.72, 0.03, 255.0),
            oklch(0.985, 0.0, 0.0),
        ),
        (AccentColor::Slate, false) => (
            oklch(0.36, 0.02, 255.0),
            oklch(0.46, 0.025, 255.0),
            oklch(0.985, 0.0, 0.0),
        ),
        (AccentColor::Rose, true) => (
            oklch(0.50, 0.18, 16.0),
            oklch(0.72, 0.18, 16.0),
            oklch(0.985, 0.015, 16.0),
        ),
        (AccentColor::Rose, false) => (
            oklch(0.54, 0.20, 16.0),
            oklch(0.60, 0.20, 16.0),
            oklch(0.985, 0.015, 16.0),
        ),
        (AccentColor::Violet, true) => (
            oklch(0.49, 0.19, 290.0),
            oklch(0.72, 0.18, 292.0),
            oklch(0.985, 0.015, 290.0),
        ),
        (AccentColor::Violet, false) => (
            oklch(0.52, 0.21, 290.0),
            oklch(0.58, 0.21, 290.0),
            oklch(0.985, 0.015, 290.0),
        ),
    }
}
