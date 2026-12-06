//! Small immediate-mode widgets shared by the window chrome and the panels.

use super::text::{char_cells, draw_text, text_width};
use crate::app::{App, Hit};
use crate::config::{Color, Theme, with_alpha};
use crate::draw::{Clip, DrawList, GlyphCmd, NO_CLIP};
use crate::font::{CellMetrics, FontSize, FontStyle};
use crate::layout::Rect;

/// Text shown at the bottom of a panel that has more content below.
const SCROLL_HINT: &str = "\u{f063} scroll for more";

/// Draws UI-font text and controls into a draw list. It carries what every call needs: the
/// list, the UI font metrics, the theme, the scale, the clip for text and the hovered hit.
///
/// The controls (`close_button`, `chip`, `switch`, `text_field`) add their hit region to
/// `hits`; the other methods only draw. The caller registers `hits` with `App::add_hits` once
/// the area is drawn.
pub struct Painter<'a> {
    pub list: &'a mut DrawList,
    /// Metrics of the UI font.
    pub ui: CellMetrics,
    pub theme: Theme,
    /// Display scale.
    pub s: f32,
    /// Clip for text and icons. Rects use the draw list's own clip.
    pub clip: Clip,
    pub hovered: Option<&'a Hit>,
    /// Hit regions in the order they were added.
    pub hits: Vec<(Rect, Hit)>,
}

/// Shadows, outline and background of a floating panel.
pub struct PanelStyle {
    pub radius: f32,
    pub border_radius: f32,
    /// Radius of a shadow before it grows with its offset.
    pub shadow_radius: f32,
    pub shadows: u32,
    pub shadow_alpha: f32,
    pub background: Color,
}

impl App {
    /// A painter with the window's theme and no text clip.
    pub(super) fn painter<'a>(&self, list: &'a mut DrawList, hovered: Option<&'a Hit>) -> Painter<'a> {
        Painter {
            list,
            ui: self.fonts().metrics(FontSize::Ui),
            theme: self.theme.clone(),
            s: self.scale,
            clip: NO_CLIP,
            hovered,
            hits: Vec::new(),
        }
    }
}

impl Painter<'_> {
    pub fn is_hovered(&self, hit: &Hit) -> bool {
        self.hovered == Some(hit)
    }

    pub fn hit(&mut self, r: Rect, hit: Hit) {
        self.hits.push((r, hit));
    }

    pub fn fill(&mut self, r: Rect, radius: f32, color: Color) {
        self.list.rounded(r.x, r.y, r.w, r.h, radius, color);
    }

    /// A one pixel horizontal line.
    pub fn separator(&mut self, x: f32, y: f32, w: f32) {
        self.list.rect(x, y, w, 1.0, self.theme.chrome_highlight);
    }

    pub fn text_width(&self, text: &str) -> f32 {
        text_width(text, &self.ui)
    }

    /// Regular text with its top at `y`, cut off with an ellipsis past `max_w`. Returns where
    /// the text ends.
    pub fn text(&mut self, x: f32, y: f32, text: &str, color: Color, max_w: f32) -> f32 {
        self.text_with(x, y, text, FontStyle::Regular, color, self.clip, max_w)
    }

    pub fn bold(&mut self, x: f32, y: f32, text: &str, color: Color, max_w: f32) -> f32 {
        self.text_with(x, y, text, FontStyle::Bold, color, self.clip, max_w)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn text_with(&mut self, x: f32, y: f32, text: &str, style: FontStyle, color: Color, clip: Clip, max_w: f32) -> f32 {
        draw_text(self.list, x, y, text, &self.ui, FontSize::Ui, style, color, clip, max_w)
    }

    /// An icon glyph centered in `r`.
    pub fn icon(&mut self, r: Rect, c: char, color: Color) {
        let m = self.ui;
        let w = char_cells(c) * m.width;
        let x = (r.x + (r.w - w) / 2.0).round();
        let y = (r.y + (r.h - m.height) / 2.0).round();
        self.list.glyph(GlyphCmd { x, y: y + m.baseline, c, style: FontStyle::Regular, size: FontSize::Ui, color, clip: self.clip });
    }

    /// A section heading with its top at `y`.
    pub fn heading(&mut self, x: f32, y: f32, text: &str, max_w: f32) -> f32 {
        self.bold(x, y, text, self.theme.chrome_dim, max_w)
    }

    /// A row label, centered in a row of height `h`.
    pub fn label(&mut self, x: f32, y: f32, h: f32, text: &str, max_w: f32) {
        self.heading(x, y + ((h - self.ui.height) / 2.0).round(), text, max_w);
    }

    /// An icon centered in `r`, on a background when `bg` is given.
    pub fn icon_button(&mut self, r: Rect, radius: f32, bg: Option<Color>, icon: char, color: Color) {
        if let Some(bg) = bg {
            self.fill(r, radius, bg);
        }
        self.icon(r, icon, color);
    }

    /// Text inset 10 scaled pixels from the left of `r` with its top at `text_y`, on a
    /// background when `bg` is given.
    pub fn text_button(&mut self, r: Rect, radius: f32, bg: Option<Color>, text: &str, text_y: f32, color: Color) {
        if let Some(bg) = bg {
            self.fill(r, radius, bg);
        }
        self.text(r.x + 10.0 * self.s, text_y, text, color, r.w);
    }

    /// A close icon that lights up when hovered.
    pub fn close_button(&mut self, r: Rect, radius: f32, hit: Hit) {
        let hover = self.is_hovered(&hit);
        let bg = hover.then_some(self.theme.chrome_highlight);
        let color = if hover { self.theme.foreground } else { self.theme.chrome_dim };
        self.icon_button(r, radius, bg, '\u{ea76}', color);
        self.hit(r, hit);
    }

    pub fn chip_width(&self, text: &str) -> f32 {
        self.text_width(text) + 20.0 * self.s
    }

    pub fn chip_height(&self) -> f32 {
        (self.ui.height + 10.0 * self.s).round()
    }

    /// A rounded label to pick an option, highlighted when `active`. Returns its width.
    pub fn chip(&mut self, x: f32, y: f32, text: &str, active: bool, hit: Hit) -> f32 {
        let s = self.s;
        let w = self.chip_width(text);
        let r = Rect::new(x, y, w, self.chip_height());
        let bg = if active {
            with_alpha(self.theme.accent, 0.2)
        } else if self.is_hovered(&hit) {
            self.theme.chrome_highlight
        } else {
            with_alpha(self.theme.chrome_highlight, 0.55)
        };
        let color = if active { self.theme.accent } else { self.theme.foreground };
        self.text_button(r, 6.0 * s, Some(bg), text, y + 5.0 * s, color);
        self.hit(r, hit);
        w
    }

    /// An on/off switch at `x`, centered in a row of height `h`. The whole row height is
    /// clickable.
    pub fn switch(&mut self, x: f32, y: f32, h: f32, on: bool, hit: Hit) {
        let s = self.s;
        let theme = &self.theme;
        let (w, sh) = ((34.0 * s).round(), (18.0 * s).round());
        let r = Rect::new(x, y + (h - sh) / 2.0, w, sh);
        let (track, knob_color) = if on { (theme.accent, theme.chrome_background) } else { (theme.chrome_highlight, theme.chrome_dim) };
        self.list.rounded(r.x, r.y, r.w, r.h, sh / 2.0, track);
        let knob = sh - 4.0 * s;
        let kx = if on { r.right() - knob - 2.0 * s } else { r.x + 2.0 * s };
        self.list.rounded(kx, r.y + 2.0 * s, knob, knob, knob / 2.0, knob_color);
        self.hit(Rect::new(r.x - 4.0 * s, y, w + 8.0 * s, h), hit);
    }

    /// A single-line text field. `edit` is the text and cursor byte offset while it is being
    /// edited: it then shows a cursor and scrolls to keep it in view. Returns where the text
    /// starts.
    pub fn text_field(&mut self, r: Rect, hit: Hit, value: &str, placeholder: &str, edit: Option<(&str, usize)>) -> f32 {
        let s = self.s;
        let ui = self.ui;
        let clip = self.clip;
        let outline = if edit.is_some() {
            self.theme.accent
        } else if self.is_hovered(&hit) {
            self.theme.chrome_dim
        } else {
            self.theme.chrome_highlight
        };
        self.list.rounded(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 7.0 * s, outline);
        self.list.rounded(r.x, r.y, r.w, r.h, 6.0 * s, self.theme.background);
        let tx = r.x + 10.0 * s;
        let avail = r.w - 20.0 * s;
        let ty = r.y + ((r.h - ui.height) / 2.0).round();
        let fclip = [tx.max(clip[0]), r.y.max(clip[1]), (r.right() - 6.0 * s).min(clip[2]), r.bottom().min(clip[3])];
        let origin = match edit {
            Some((text, cursor)) => {
                let caret = text_width(&text[..cursor], &ui);
                let x = tx - (caret - avail + 2.0 * s).max(0.0);
                self.text_with(x, ty, text, FontStyle::Regular, self.theme.foreground, fclip, text_width(text, &ui) + 1.0);
                self.list.rect((x + caret).round(), ty - 1.0 * s, (1.5 * s).round().max(1.0), ui.height + 2.0 * s, self.theme.accent);
                x
            },
            None if value.is_empty() => {
                self.text_with(tx, ty, placeholder, FontStyle::Regular, self.theme.chrome_dim, fclip, avail);
                tx
            },
            None => {
                self.text_with(tx, ty, value, FontStyle::Regular, self.theme.foreground, fclip, avail);
                tx
            },
        };
        self.hit(r, hit);
        origin
    }

    /// Shadows, outline and background of a floating panel at `r`.
    pub fn panel(&mut self, r: Rect, style: &PanelStyle) {
        let s = self.s;
        for i in 1..=style.shadows {
            let e = i as f32 * 3.0 * s;
            self.list.rounded(
                r.x - e,
                r.y - e + 4.0 * s,
                r.w + 2.0 * e,
                r.h + 2.0 * e,
                style.shadow_radius + e,
                [0.0, 0.0, 0.0, style.shadow_alpha],
            );
        }
        self.list.rounded(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, style.border_radius, self.theme.chrome_highlight);
        self.list.rounded(r.x, r.y, r.w, r.h, style.radius, style.background);
    }

    /// The title row of a panel, `header` being its full width and height: an icon and a bold
    /// title, a close button on the right and a line below. Returns the text top and the
    /// close button.
    pub fn panel_header(&mut self, header: Rect, pad: f32, icon: &str, title: &str, title_w: f32, close: Hit) -> (f32, Rect) {
        let s = self.s;
        let ty = header.y + ((header.h - self.ui.height) / 2.0).round();
        let end = self.text(header.x + pad, ty, icon, self.theme.accent, 40.0 * s);
        self.bold(end + 8.0 * s, ty, title, self.theme.foreground, title_w);
        let close_w = (self.ui.height + 10.0 * s).round();
        let close_rect = Rect::new(header.right() - pad - close_w + 6.0 * s, header.y + (header.h - close_w) / 2.0, close_w, close_w);
        self.close_button(close_rect, 6.0 * s, close);
        self.separator(header.x + pad * 0.5, header.y + header.h - 1.0, header.w - pad);
        (ty, close_rect)
    }

    /// "Scroll for more", ending at `right` just above `bottom`. With `pill` it gets its own
    /// background and ignores the clip, to stay readable over the content.
    pub fn scroll_hint(&mut self, right: f32, bottom: f32, pill: bool) {
        let s = self.s;
        let w = self.text_width(SCROLL_HINT);
        let x = right - w;
        let y = bottom - self.ui.height - 8.0 * s;
        if pill {
            self.list.rounded(x - 8.0 * s, y - 4.0 * s, w + 16.0 * s, self.ui.height + 8.0 * s, 6.0 * s, self.theme.chrome_highlight);
            self.text_with(x, y, SCROLL_HINT, FontStyle::Regular, self.theme.foreground, NO_CLIP, w + 1.0);
        } else {
            self.text(x, y, SCROLL_HINT, self.theme.chrome_dim, w + 1.0);
        }
    }
}
