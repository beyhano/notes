//! Theme palettes for the Notes UI.

use std::str::FromStr;

use gpui::{Rgba, rgb};

use crate::i18n::{Language, TextKey, tr};

/// The two theme variants supported by the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeKind {
    Light,
    #[default]
    Dark,
}

impl ThemeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn display_name(self, language: Language) -> &'static str {
        match self {
            Self::Light => tr(language, TextKey::ThemeLight),
            Self::Dark => tr(language, TextKey::ThemeDark),
        }
    }

    /// Parses `"light"` or `"dark"` (case-insensitive).
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    pub const fn toggled(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

impl FromStr for ThemeKind {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value).ok_or(())
    }
}

/// A complete set of colors used to render the application.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub window_bg: Rgba,
    pub activity_bar_bg: Rgba,
    pub sidebar_bg: Rgba,
    pub editor_bg: Rgba,
    pub tab_bar_bg: Rgba,
    pub tab_active_bg: Rgba,
    pub tab_inactive_bg: Rgba,
    pub status_bar_bg: Rgba,
    pub border: Rgba,
    pub text: Rgba,
    pub muted_text: Rgba,
    pub accent: Rgba,
    pub accent_hover: Rgba,
    pub accent_text: Rgba,
    pub selection: Rgba,
    pub hover_bg: Rgba,
    pub danger: Rgba,
    pub status_text: Rgba,
    pub status_error: Rgba,
    pub heading: Rgba,
    pub code: Rgba,
    pub code_bg: Rgba,
    pub table_header_bg: Rgba,
    pub quote_border: Rgba,
}

impl Theme {
    pub fn for_kind(kind: ThemeKind) -> Self {
        match kind {
            ThemeKind::Light => Self::light(),
            ThemeKind::Dark => Self::dark(),
        }
    }

    pub fn light() -> Self {
        Self {
            window_bg: rgb(0xf3f3f3),
            activity_bar_bg: rgb(0xe8e8e8),
            sidebar_bg: rgb(0xf3f3f3),
            editor_bg: rgb(0xffffff),
            tab_bar_bg: rgb(0xe7e7e7),
            tab_active_bg: rgb(0xffffff),
            tab_inactive_bg: rgb(0xdedede),
            status_bar_bg: rgb(0x007acc),
            border: rgb(0xd4d4d4),
            text: rgb(0x333333),
            muted_text: rgb(0x717171),
            accent: rgb(0x0066b8),
            accent_hover: rgb(0x005a9e),
            accent_text: rgb(0xffffff),
            selection: rgb(0xadd6ff),
            hover_bg: rgb(0xe8e8e8),
            danger: rgb(0xc72e2e),
            status_text: rgb(0xffffff),
            status_error: rgb(0xffe0e0),
            heading: rgb(0x005a9e),
            code: rgb(0xa31515),
            code_bg: rgb(0xf0f0f0),
            table_header_bg: rgb(0xe8e8e8),
            quote_border: rgb(0x0066b8),
        }
    }

    pub fn dark() -> Self {
        Self {
            window_bg: rgb(0x1e1e1e),
            activity_bar_bg: rgb(0x2c2c2c),
            sidebar_bg: rgb(0x252526),
            editor_bg: rgb(0x1e1e1e),
            tab_bar_bg: rgb(0x252526),
            tab_active_bg: rgb(0x1e1e1e),
            tab_inactive_bg: rgb(0x2d2d2d),
            status_bar_bg: rgb(0x007acc),
            border: rgb(0x3c3c3c),
            text: rgb(0xd4d4d4),
            muted_text: rgb(0x8b8b8b),
            accent: rgb(0x4daafc),
            accent_hover: rgb(0x3794ff),
            accent_text: rgb(0xffffff),
            selection: rgb(0x264f78),
            hover_bg: rgb(0x2a2d2e),
            danger: rgb(0xf48771),
            status_text: rgb(0xffffff),
            status_error: rgb(0xffd7d0),
            heading: rgb(0x569cd6),
            code: rgb(0xce9178),
            code_bg: rgb(0x2d2d2d),
            table_header_bg: rgb(0x2a2d2e),
            quote_border: rgb(0x4daafc),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_kind_round_trips_through_text() {
        for kind in [ThemeKind::Light, ThemeKind::Dark] {
            assert_eq!(ThemeKind::parse(kind.as_str()), Some(kind));
            assert_eq!(kind.as_str().parse::<ThemeKind>(), Ok(kind));
        }
    }

    #[test]
    fn theme_kind_parsing_is_case_insensitive_and_rejects_unknown() {
        assert_eq!(ThemeKind::parse(" Light "), Some(ThemeKind::Light));
        assert_eq!(ThemeKind::parse("DARK"), Some(ThemeKind::Dark));
        assert_eq!(ThemeKind::parse("blue"), None);
        assert_eq!(ThemeKind::parse(""), None);
    }

    #[test]
    fn theme_kind_toggles() {
        assert_eq!(ThemeKind::Light.toggled(), ThemeKind::Dark);
        assert_eq!(ThemeKind::Dark.toggled(), ThemeKind::Light);
        assert_eq!(
            ThemeKind::toggled(ThemeKind::toggled(ThemeKind::Dark)),
            ThemeKind::Dark
        );
    }

    #[test]
    fn theme_for_kind_matches_palette() {
        assert_eq!(Theme::for_kind(ThemeKind::Light), Theme::light());
        assert_eq!(Theme::for_kind(ThemeKind::Dark), Theme::dark());
        assert_ne!(Theme::light().window_bg, Theme::dark().window_bg);
        assert_ne!(Theme::light().editor_bg, Theme::dark().editor_bg);
    }
}
