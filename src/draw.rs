//! Backend-agnostic list of things to draw in one frame.

use crate::config::Color;
use crate::font::{FontSize, FontStyle};

/// `[x0, y0, x1, y1]` in physical pixels.
pub type Clip = [f32; 4];

pub const NO_CLIP: Clip = [f32::MIN, f32::MIN, f32::MAX, f32::MAX];

#[derive(Clone, Copy)]
pub struct RectCmd {
    /// `[x, y, w, h]`.
    pub rect: [f32; 4],
    pub color: Color,
    pub radius: f32,
    pub clip: Clip,
}

#[derive(Clone, Copy)]
pub struct GlyphCmd {
    /// Pen position: left edge of the cell.
    pub x: f32,
    /// Baseline.
    pub y: f32,
    pub c: char,
    pub style: FontStyle,
    pub size: FontSize,
    pub color: Color,
    pub clip: Clip,
}

#[derive(Clone, Copy)]
pub struct ImageCmd {
    pub id: u64,
    pub rect: [f32; 4],
    /// Normalized `[u, v, w, h]` source rectangle.
    pub uv: [f32; 4],
    pub clip: Clip,
}

#[derive(Default)]
pub struct Layer {
    pub rects: Vec<RectCmd>,
    pub images: Vec<ImageCmd>,
    pub glyphs: Vec<GlyphCmd>,
}

/// Layers are drawn in order; inside a layer: rects, then images, then glyphs.
pub struct DrawList {
    pub layers: Vec<Layer>,
    current: usize,
    /// Clip applied by `rect` and `rounded`.
    clip: Clip,
}

pub const LAYER_CONTENT: usize = 0;
pub const LAYER_DECOR: usize = 1;
pub const LAYER_OVERLAY: usize = 2;
/// Panels drawn above everything else.
pub const LAYER_MODAL: usize = 3;

impl DrawList {
    pub fn new() -> DrawList {
        DrawList { layers: (0..4).map(|_| Layer::default()).collect(), current: 0, clip: NO_CLIP }
    }

    /// Clip for the following `rect` and `rounded` calls (`NO_CLIP` to reset).
    pub fn set_clip(&mut self, clip: Clip) {
        self.clip = clip;
    }

    pub fn set_layer(&mut self, layer: usize) {
        self.current = layer;
    }

    fn layer(&mut self) -> &mut Layer {
        &mut self.layers[self.current]
    }

    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color) {
        self.rect_clipped(x, y, w, h, color, 0.0, self.clip);
    }

    pub fn rounded(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
        self.rect_clipped(x, y, w, h, color, radius, self.clip);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn rect_clipped(&mut self, x: f32, y: f32, w: f32, h: f32, color: Color, radius: f32, clip: Clip) {
        if w <= 0.0 || h <= 0.0 || color[3] <= 0.0 {
            return;
        }
        self.layer().rects.push(RectCmd { rect: [x, y, w, h], color, radius, clip });
    }

    pub fn glyph(&mut self, cmd: GlyphCmd) {
        self.layer().glyphs.push(cmd);
    }

    pub fn image(&mut self, cmd: ImageCmd) {
        self.layer().images.push(cmd);
    }

    /// Add everything in `other` after what each layer already holds.
    pub fn append(&mut self, other: DrawList) {
        for (layer, more) in self.layers.iter_mut().zip(other.layers) {
            layer.rects.extend(more.rects);
            layer.images.extend(more.images);
            layer.glyphs.extend(more.glyphs);
        }
    }
}
