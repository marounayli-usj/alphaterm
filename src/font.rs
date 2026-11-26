//! Font loading and glyph rasterization (FreeType + fontconfig through crossfont).

use crossfont::{
    BitmapBuffer, Error as FontError, FontDesc, FontKey, GlyphKey, Rasterize, Rasterizer, Size,
    Slant, Style, Weight,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Bold,
    Italic,
    BoldItalic,
}

/// Which size a glyph is rendered at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontSize {
    Terminal,
    Ui,
}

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

struct SizedFaces {
    size: Size,
    keys: [FontKey; 4],
    metrics: CellMetrics,
}

pub struct Fonts {
    rasterizer: Rasterizer,
    family: String,
    terminal: SizedFaces,
    ui: SizedFaces,
}

impl Fonts {
    pub fn new(family: &str, size_pt: f32, ui_size_pt: f32, scale: f32) -> Result<Fonts, FontError> {
        let mut rasterizer = Rasterizer::new()?;
        let terminal = load_faces(&mut rasterizer, family, Size::new(size_pt * scale))?;
        let ui = load_faces(&mut rasterizer, family, Size::new(ui_size_pt * scale))?;
        Ok(Fonts { rasterizer, family: family.to_string(), terminal, ui })
    }

    /// Reload the terminal font at a new size (font zoom or DPI change).
    pub fn resize(&mut self, size_pt: f32, ui_size_pt: f32, scale: f32) -> Result<(), FontError> {
        let family = self.family.clone();
        self.terminal = load_faces(&mut self.rasterizer, &family, Size::new(size_pt * scale))?;
        self.ui = load_faces(&mut self.rasterizer, &family, Size::new(ui_size_pt * scale))?;
        Ok(())
    }

    pub fn metrics(&self, size: FontSize) -> CellMetrics {
        match size {
            FontSize::Terminal => self.terminal.metrics,
            FontSize::Ui => self.ui.metrics,
        }
    }

    pub fn rasterize(&mut self, c: char, style: FontStyle, size: FontSize) -> Option<RasterGlyph> {
        let faces = match size {
            FontSize::Terminal => &self.terminal,
            FontSize::Ui => &self.ui,
        };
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
                for px in buf.chunks_exact(3).take(count) {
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
    Ok(SizedFaces { size, keys: [regular, bold, italic, bold_italic], metrics })
}
