//! Terminal cell colors resolved against the theme.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb};

use crate::config::{Color, Theme};

pub(super) fn rgb_color(c: Rgb) -> Color {
    [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0]
}

pub(super) fn dim(c: Color) -> Color {
    [c[0] * 0.66, c[1] * 0.66, c[2] * 0.66, c[3]]
}

pub fn indexed_color(i: u8, theme: &Theme) -> Color {
    match i {
        0..=15 => theme.palette[i as usize],
        16..=231 => {
            let v = i - 16;
            let level = |x: u8| if x == 0 { 0.0 } else { (55.0 + x as f32 * 40.0) / 255.0 };
            [level(v / 36), level((v % 36) / 6), level(v % 6), 1.0]
        },
        _ => {
            let g = (8.0 + (i - 232) as f32 * 10.0) / 255.0;
            [g, g, g, 1.0]
        },
    }
}

pub(super) fn resolve(color: AnsiColor, colors: &Colors, theme: &Theme) -> Color {
    match color {
        AnsiColor::Spec(rgb) => rgb_color(rgb),
        AnsiColor::Indexed(i) => colors[i as usize].map(rgb_color).unwrap_or_else(|| indexed_color(i, theme)),
        AnsiColor::Named(n) => {
            let idx = n as usize;
            if let Some(c) = colors[idx] {
                return rgb_color(c);
            }
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => theme.foreground,
                NamedColor::Background => theme.background,
                NamedColor::Cursor => theme.cursor,
                NamedColor::DimForeground => dim(theme.foreground),
                _ if idx < 16 => theme.palette[idx],
                _ if (259..267).contains(&idx) => dim(theme.palette[idx - 259]),
                _ => theme.foreground,
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_cube_and_grays() {
        let theme = Theme::from_config(&crate::config::ColorsConfig::default());
        assert_eq!(indexed_color(16, &theme), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(indexed_color(231, &theme), [1.0, 1.0, 1.0, 1.0]);
        let g = indexed_color(232, &theme);
        assert!((g[0] - 8.0 / 255.0).abs() < 1e-6);
    }
}
