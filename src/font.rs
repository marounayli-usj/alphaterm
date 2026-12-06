//! Font loading and glyph rasterization (FreeType + fontconfig through crossfont).

use ab_glyph::{Font as _, FontRef, PxScale, ScaleFont as _};
use crossfont::{BitmapBuffer, Error as FontError, FontDesc, FontKey, GlyphKey, Rasterize, Rasterizer, Size, Slant, Style, Weight};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

/// Which font a glyph is rendered with: a terminal font (index into the loaded terminal fonts,
/// 0 being the app's default) or the UI font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontSize {
    Terminal(u16),
    Ui,
}

/// The app's default terminal font.
pub const DEFAULT_FONT: FontSize = FontSize::Terminal(0);

/// Pixel metrics of one character cell.
#[derive(Debug, Clone, Copy)]
pub struct CellMetrics {
    pub width: f32,
    pub height: f32,
    /// Distance from the top of the cell to the baseline.
    pub baseline: f32,
    pub underline_position: f32,
    pub underline_thickness: f32,
    pub strikeout_position: f32,
    pub strikeout_thickness: f32,
}

pub struct RasterGlyph {
    pub width: u32,
    pub height: u32,
    pub left: i32,
    pub top: i32,
    /// RGBA pixels. Mask glyphs store coverage in alpha with white RGB.
    pub pixels: Vec<u8>,
    pub colored: bool,
}

/// Symbols Nerd Font, built in so that icons show on systems without a Nerd Font installed.
static ICON_FONT: &[u8] = include_bytes!("../assets/fonts/SymbolsNerdFont-Regular.ttf");

struct SizedFaces {
    size: Size,
    keys: [FontKey; 4],
    metrics: CellMetrics,
    /// The family has no Nerd Font icons of its own, so they come from the built-in font.
    builtin_icons: bool,
}

struct TerminalFont {
    family: String,
    /// Size in points, before the display scale.
    size_pt: f32,
    faces: SizedFaces,
}

pub struct Fonts {
    rasterizer: Rasterizer,
    family: String,
    scale: f32,
    /// Index 0 is the default font; profiles add more on demand.
    terminal: Vec<TerminalFont>,
    ui: SizedFaces,
    icons: Option<FontRef<'static>>,
}

impl Fonts {
    pub fn new(family: &str, size_pt: f32, ui_size_pt: f32, scale: f32) -> Result<Fonts, FontError> {
        let mut rasterizer = Rasterizer::new()?;
        let faces = load_faces(&mut rasterizer, family, Size::new(size_pt * scale))?;
        let ui = load_faces(&mut rasterizer, family, Size::new(ui_size_pt * scale))?;
        let default = TerminalFont { family: family.to_string(), size_pt, faces };
        let icons = FontRef::try_from_slice(ICON_FONT).ok();
        Ok(Fonts { rasterizer, family: family.to_string(), scale, terminal: vec![default], ui, icons })
    }

    /// Reload the default font at a new size (font zoom or DPI change). Fonts loaded for
    /// profiles are dropped; panes request them again on the next layout.
    pub fn resize(&mut self, size_pt: f32, ui_size_pt: f32, scale: f32) -> Result<(), FontError> {
        let family = self.family.clone();
        self.scale = scale;
        let faces = load_faces(&mut self.rasterizer, &family, Size::new(size_pt * scale))?;
        self.terminal = vec![TerminalFont { family: family.clone(), size_pt, faces }];
        self.ui = load_faces(&mut self.rasterizer, &family, Size::new(ui_size_pt * scale))?;
        Ok(())
    }

    /// The terminal font for a family and size, loading it if needed. Falls back to the default
    /// font when the family cannot be loaded.
    pub fn terminal_font(&mut self, family: &str, size_pt: f32) -> FontSize {
        let size_pt = size_pt.clamp(4.0, 72.0);
        let same = |f: &TerminalFont| f.family == family && (f.size_pt - size_pt).abs() < 0.01;
        if let Some(i) = self.terminal.iter().position(same) {
            return FontSize::Terminal(i as u16);
        }
        match load_faces(&mut self.rasterizer, family, Size::new(size_pt * self.scale)) {
            Ok(faces) => {
                self.terminal.push(TerminalFont { family: family.to_string(), size_pt, faces });
                FontSize::Terminal((self.terminal.len() - 1) as u16)
            },
            Err(err) => {
                log::warn!("Could not load font {family:?} at {size_pt}pt: {err}");
                DEFAULT_FONT
            },
        }
    }

    fn faces(&self, size: FontSize) -> &SizedFaces {
        match size {
            FontSize::Terminal(i) => &self.terminal.get(i as usize).unwrap_or(&self.terminal[0]).faces,
            FontSize::Ui => &self.ui,
        }
    }

    pub fn metrics(&self, size: FontSize) -> CellMetrics {
        self.faces(size).metrics
    }

    pub fn rasterize(&mut self, c: char, style: FontStyle, size: FontSize) -> Option<RasterGlyph> {
        let faces = self.faces(size);
        if faces.builtin_icons
            && is_private_use(c)
            && let Some(glyph) = self.icons.as_ref().and_then(|font| rasterize_icon(font, c, faces.size.as_px(), &faces.metrics))
        {
            return Some(glyph);
        }
        let font_key = faces.keys[style as usize];
        let key = GlyphKey { character: c, font_key, size: faces.size };
        let glyph = match self.rasterizer.get_glyph(key) {
            Ok(glyph) => glyph,
            // The missing-glyph box is still worth drawing.
            Err(FontError::MissingGlyph(glyph)) => glyph,
            Err(err) => {
                log::debug!("Failed to rasterize {c:?}: {err}");
                return None;
            },
        };

        let (w, h) = (glyph.width.max(0) as u32, glyph.height.max(0) as u32);
        let count = (w * h) as usize;
        let (pixels, colored) = match glyph.buffer {
            BitmapBuffer::Rgb(buf) => {
                let mut out = Vec::with_capacity(count * 4);
                for px in buf.as_chunks::<3>().0.iter().take(count) {
                    // Grayscale AA produces equal channels; average LCD output down to gray.
                    let a = ((px[0] as u16 + px[1] as u16 + px[2] as u16) / 3) as u8;
                    out.extend_from_slice(&[255, 255, 255, a]);
                }
                (out, false)
            },
            BitmapBuffer::Rgba(buf) => (buf, true),
        };
        Some(RasterGlyph { width: w, height: h, left: glyph.left, top: glyph.top, pixels, colored })
    }
}

fn load_faces(rasterizer: &mut Rasterizer, family: &str, size: Size) -> Result<SizedFaces, FontError> {
    let desc = |slant, weight| FontDesc::new(family, Style::Description { slant, weight });
    let regular = rasterizer.load_font(&desc(Slant::Normal, Weight::Normal), size)?;
    // Fall back to the regular face if a style is not installed.
    let mut load = |slant, weight| rasterizer.load_font(&desc(slant, weight), size).unwrap_or(regular);
    let bold = load(Slant::Normal, Weight::Bold);
    let italic = load(Slant::Italic, Weight::Normal);
    let bold_italic = load(Slant::Italic, Weight::Bold);

    // FreeType only knows the face size after a glyph was loaded at it.
    let _ = rasterizer.get_glyph(GlyphKey { character: 'm', font_key: regular, size });
    let m = rasterizer.metrics(regular, size)?;

    let width = m.average_advance.round().max(1.0) as f32;
    let height = m.line_height.round().max(1.0) as f32;
    let baseline = (height + m.descent).round();
    let metrics = CellMetrics {
        width,
        height,
        baseline,
        underline_position: (baseline - m.underline_position).round(),
        underline_thickness: m.underline_thickness.round().max(1.0),
        strikeout_position: (baseline - m.strikeout_position).round(),
        strikeout_thickness: m.strikeout_thickness.round().max(1.0),
    };
    Ok(SizedFaces { size, keys: [regular, bold, italic, bold_italic], metrics, builtin_icons: !is_nerd_font(family) })
}

/// Whether a family carries the Nerd Font icons itself, going by its name: "... Nerd Font",
/// its "Mono" and "Propo" variants, and the short names used on Windows ("... NF", "NFM", "NFP").
fn is_nerd_font(family: &str) -> bool {
    let name = family.to_ascii_lowercase();
    name.contains("nerd font") || [" nf", " nfm", " nfp"].iter().any(|suffix| name.ends_with(suffix))
}

/// Nerd Fonts keep their icons in the Unicode private use areas.
fn is_private_use(c: char) -> bool {
    matches!(c as u32, 0xe000..=0xf8ff | 0xf0000..=0xffffd | 0x100000..=0x10fffd)
}

/// Powerline separators have to meet the cells next to them, so they are stretched over the
/// whole cell instead of being drawn at the text size.
fn fills_cell(c: char) -> bool {
    matches!(c as u32, 0xe0b0..=0xe0bf)
}

/// Rasterize an icon from the built-in font at the text size `em_px`, centered on the line.
/// `None` when the font has no such icon.
fn rasterize_icon(font: &FontRef<'_>, c: char, em_px: f32, cell: &CellMetrics) -> Option<RasterGlyph> {
    let id = font.glyph_id(c);
    if id.0 == 0 {
        return None;
    }
    if fills_cell(c) {
        return rasterize_stretched(font, id, cell);
    }
    // ab_glyph scales are the pixel height of the font's line, not of its em square.
    let line = em_px * font.height_unscaled() / font.units_per_em()?;
    let scale = PxScale::from(line);
    let outline = font.outline_glyph(id.with_scale(scale))?;
    let bounds = outline.px_bounds();
    let (width, height) = (bounds.width().ceil() as u32, bounds.height().ceil() as u32);
    let mut pixels = blank_mask(width, height);
    outline.draw(|x, y, coverage| set_coverage(&mut pixels, width, height, x as i32, y as i32, coverage));
    // The icon font's line is centered in the cell, with its baseline `ascent` below its top.
    // `top` is measured up from the cell's own baseline, where glyphs are placed.
    let line_top = (cell.height - line) / 2.0;
    let top = cell.baseline - (line_top + font.as_scaled(scale).ascent() + bounds.min.y);
    Some(RasterGlyph { width, height, left: bounds.min.x.round() as i32, top: top.round() as i32, pixels, colored: false })
}

/// Rasterize a glyph stretched so that its outline covers exactly one cell.
fn rasterize_stretched(font: &FontRef<'_>, id: ab_glyph::GlyphId, cell: &CellMetrics) -> Option<RasterGlyph> {
    // The outline's box in font units, with y pointing up.
    let natural = font.outline(id)?.bounds;
    let (x0, x1) = (natural.min.x.min(natural.max.x), natural.min.x.max(natural.max.x));
    let (y0, y1) = (natural.min.y.min(natural.max.y), natural.min.y.max(natural.max.y));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let units = font.height_unscaled();
    let scale = PxScale { x: cell.width * units / (x1 - x0), y: cell.height * units / (y1 - y0) };
    // Move the outline so its left edge is at x = 0 and its top edge at y = 0.
    let origin = ab_glyph::point(-x0 * scale.x / units, y1 * scale.y / units);
    let outline = font.outline_glyph(id.with_scale_and_position(scale, origin))?;
    let bounds = outline.px_bounds();
    let (width, height) = (cell.width as u32, cell.height as u32);
    let (dx, dy) = (bounds.min.x as i32, bounds.min.y as i32);
    let mut pixels = blank_mask(width, height);
    outline.draw(|x, y, coverage| set_coverage(&mut pixels, width, height, x as i32 + dx, y as i32 + dy, coverage));
    Some(RasterGlyph { width, height, left: 0, top: cell.baseline.round() as i32, pixels, colored: false })
}

/// A transparent mask glyph bitmap: white with zero coverage.
fn blank_mask(width: u32, height: u32) -> Vec<u8> {
    let mut pixels = vec![255u8; (width * height * 4) as usize];
    pixels.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px[3] = 0);
    pixels
}

fn set_coverage(pixels: &mut [u8], width: u32, height: u32, x: i32, y: i32, coverage: f32) {
    if x >= 0 && y >= 0 && (x as u32) < width && (y as u32) < height {
        pixels[((y as u32 * width + x as u32) * 4 + 3) as usize] = (coverage.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_nerd_font_names() {
        for name in ["JetBrainsMono Nerd Font", "Hack Nerd Font Mono", "CaskaydiaCove NF", "MesloLGS NF", "FiraCode NFM"] {
            assert!(is_nerd_font(name), "{name}");
        }
        for name in ["Cascadia Mono", "Consolas", "JetBrains Mono", "monospace", "Info"] {
            assert!(!is_nerd_font(name), "{name}");
        }
    }

    fn test_cell() -> CellMetrics {
        CellMetrics {
            width: 9.0,
            height: 20.0,
            baseline: 15.0,
            underline_position: 17.0,
            underline_thickness: 1.0,
            strikeout_position: 10.0,
            strikeout_thickness: 1.0,
        }
    }

    #[test]
    fn builtin_icons_are_drawn_at_the_text_size() {
        let font = FontRef::try_from_slice(ICON_FONT).unwrap();
        let cell = test_cell();
        // The gear of the settings button, at 11 pt.
        let gear = rasterize_icon(&font, '\u{f013}', 11.0 * 96.0 / 72.0, &cell).unwrap();
        assert!((12..=16).contains(&gear.width) && (13..=16).contains(&gear.height), "{}x{}", gear.width, gear.height);
        // It stays inside the line.
        assert!(gear.top <= cell.baseline as i32 && gear.top - gear.height as i32 >= cell.baseline as i32 - cell.height as i32);
        assert!(gear.pixels.as_chunks::<4>().0.iter().any(|px| px[3] == 255));
        assert!(rasterize_icon(&font, '\u{10fffd}', 14.0, &cell).is_none());
    }

    #[test]
    fn powerline_separators_fill_the_cell() {
        let font = FontRef::try_from_slice(ICON_FONT).unwrap();
        let cell = test_cell();
        for c in ['\u{e0b0}', '\u{e0b2}', '\u{e0b4}'] {
            let glyph = rasterize_icon(&font, c, 11.0 * 96.0 / 72.0, &cell).unwrap();
            assert_eq!((glyph.width, glyph.height, glyph.left, glyph.top), (9, 20, 0, 15), "{:x}", c as u32);
            // Ink reaches the first and the last row, so stacked separators leave no gap.
            let row_has_ink = |y: u32| (0..9).any(|x| glyph.pixels[((y * 9 + x) * 4 + 3) as usize] > 0);
            assert!(row_has_ink(0) && row_has_ink(19), "{:x}", c as u32);
        }
    }
}
