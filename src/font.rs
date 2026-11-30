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

struct SizedFaces {
    size: Size,
    keys: [FontKey; 4],
    metrics: CellMetrics,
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
}

impl Fonts {
    pub fn new(family: &str, size_pt: f32, ui_size_pt: f32, scale: f32) -> Result<Fonts, FontError> {
        let mut rasterizer = Rasterizer::new()?;
        let faces = load_faces(&mut rasterizer, family, Size::new(size_pt * scale))?;
        let ui = load_faces(&mut rasterizer, family, Size::new(ui_size_pt * scale))?;
        let default = TerminalFont { family: family.to_string(), size_pt, faces };
        Ok(Fonts { rasterizer, family: family.to_string(), scale, terminal: vec![default], ui })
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
