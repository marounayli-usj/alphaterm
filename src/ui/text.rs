//! Text measuring and drawing for the UI font, and text formatting helpers.

use crate::config::Color;
use crate::draw::{Clip, DrawList, GlyphCmd};
use crate::font::{CellMetrics, FontSize, FontStyle};

/// UI text: private-use icons are laid out two cells wide.
pub(super) fn char_cells(c: char) -> f32 {
    let cp = c as u32;
    if (0xe000..=0xf8ff).contains(&cp) || cp >= 0xf0000 { 2.0 } else { 1.0 }
}

pub(super) fn text_width(s: &str, m: &CellMetrics) -> f32 {
    s.chars().map(char_cells).sum::<f32>() * m.width
}

/// Draw a single line of text with its top at `y`, truncating with an ellipsis.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_text(
    list: &mut DrawList,
    x: f32,
    y: f32,
    text: &str,
    m: &CellMetrics,
    size: FontSize,
    style: FontStyle,
    color: Color,
    clip: Clip,
    max_width: f32,
) -> f32 {
    let mut pen = x;
    let limit = x + max_width;
    let total = text_width(text, m);
    let truncate = total > max_width;
    let ellipsis_w = m.width;
    for c in text.chars() {
        let w = char_cells(c) * m.width;
        if truncate && pen + w > limit - ellipsis_w {
            list.glyph(GlyphCmd { x: pen, y: y + m.baseline, c: '…', style, size, color, clip });
            pen += ellipsis_w;
            break;
        }
        if c != ' ' {
            list.glyph(GlyphCmd { x: pen, y: y + m.baseline, c, style, size, color, clip });
        }
        pen += w;
    }
    pen
}

/// Shorten a path for display: `~` for home, and keep the tail if it is too long.
pub(super) fn short_path(path: &std::path::Path, max_chars: usize) -> String {
    let mut s = path.to_string_lossy().into_owned();
    if let Some(home) = dirs::home_dir() {
        let home = home.to_string_lossy();
        if s == home {
            s = "~".into();
        } else if let Some(rest) = s.strip_prefix(&format!("{home}/")) {
            s = format!("~/{rest}");
        }
    }
    let count = s.chars().count();
    if count > max_chars && max_chars > 2 {
        let tail: String = s.chars().skip(count - (max_chars - 1)).collect();
        s = format!("…{tail}");
    }
    s
}

pub(super) fn format_duration(d: std::time::Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f32 / 1000.0)
    } else {
        let s = ms / 1000;
        format!("{}m {}s", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_paths() {
        let p = std::path::Path::new("/a/very/long/path/to/somewhere");
        assert_eq!(short_path(p, 12), "…o/somewhere");
    }
}
