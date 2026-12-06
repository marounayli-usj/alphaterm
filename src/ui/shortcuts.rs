//! The keyboard shortcuts panel.

use super::painter::{Painter, PanelStyle};
use super::text::text_width;
use crate::app::{App, Hit};
use crate::config::with_alpha;
use crate::draw::{Clip, DrawList, LAYER_CONTENT, LAYER_MODAL};
use crate::font::{CellMetrics, FontSize, FontStyle};
use crate::layout::Rect;
use crate::shortcuts::{SECTIONS, Section};

/// Sizes of the panel's parts.
struct Sizes {
    pad: f32,
    row_h: f32,
    head_h: f32,
    section_gap: f32,
    title_h: f32,
    pill_pad: f32,
    key_gap: f32,
    col_gap: f32,
}

impl Sizes {
    /// (key column width, description width, height) of a column of sections.
    fn measure(&self, secs: &[Section], ui: &CellMetrics) -> (f32, f32, f32) {
        let mut key_w: f32 = 0.0;
        let mut desc_w: f32 = 0.0;
        let mut title_w: f32 = 0.0;
        let mut h = 0.0;
        for sec in secs {
            title_w = title_w.max(text_width(sec.title, ui));
            for (key, desc) in sec.items {
                key_w = key_w.max(text_width(key, ui) + 2.0 * self.pill_pad);
                desc_w = desc_w.max(text_width(desc, ui));
            }
            h += self.head_h + sec.items.len() as f32 * self.row_h + self.section_gap;
        }
        desc_w = desc_w.max(title_w - key_w - self.key_gap);
        (key_w, desc_w, h)
    }

    /// Width of a panel showing these columns.
    fn panel_width(&self, cols: &[&[Section]], ui: &CellMetrics) -> f32 {
        let inner: f32 = cols
            .iter()
            .map(|c| {
                let (k, d, _) = self.measure(c, ui);
                k + self.key_gap + d
            })
            .sum();
        2.0 * self.pad + inner + self.col_gap * (cols.len() as f32 - 1.0)
    }
}

impl App {
    pub(super) fn draw_shortcuts(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        self.shortcuts.rect = None;
        if !self.shortcuts.open {
            return;
        }
        let s = self.scale;
        let ui = self.fonts().metrics(FontSize::Ui);
        let f = &self.frame;
        let sz = Sizes {
            pad: (20.0 * s).round(),
            row_h: (ui.height + 9.0 * s).round(),
            head_h: (ui.height + 14.0 * s).round(),
            section_gap: (8.0 * s).round(),
            title_h: (ui.height + 30.0 * s).round(),
            pill_pad: (7.0 * s).round(),
            key_gap: 14.0 * s,
            col_gap: 36.0 * s,
        };

        // Two columns when they fit, otherwise one.
        let half = SECTIONS.len().div_ceil(2);
        let two: Vec<&[Section]> = vec![&SECTIONS[..half], &SECTIONS[half..]];
        let avail_w = f.width - 24.0 * s;
        let columns: Vec<&[Section]> = if sz.panel_width(&two, &ui) <= avail_w { two } else { vec![SECTIONS] };
        let metrics: Vec<(f32, f32, f32)> = columns.iter().map(|c| sz.measure(c, &ui)).collect();
        let content_h = metrics.iter().map(|m| m.2).fold(0.0, f32::max);
        let panel_w = sz.panel_width(&columns, &ui).min(avail_w);
        let full_h = sz.title_h + content_h + sz.pad * 0.5;
        let bottom = f.status.y - 10.0 * s;
        let top_limit = f.tabbar.bottom() + 10.0 * s;
        let panel_h = full_h.min(bottom - top_limit).max(sz.title_h);
        let panel = Rect::new((f.width - 12.0 * s - panel_w).round(), (bottom - panel_h).round(), panel_w.round(), panel_h.round());
        let max_scroll = (full_h - panel_h).max(0.0);
        self.shortcuts.scroll = self.shortcuts.scroll.min(max_scroll);
        let scroll = self.shortcuts.scroll;
        self.shortcuts.rect = Some(panel);

        list.set_layer(LAYER_MODAL);
        let mut p = self.painter(list, hovered.as_ref());
        let radius = 12.0 * s;
        let style = PanelStyle {
            radius,
            border_radius: radius + 1.0,
            shadow_radius: radius,
            shadows: 4,
            shadow_alpha: 0.07,
            background: with_alpha(p.theme.chrome_background, 0.98),
        };
        p.panel(panel, &style);
        p.clip = panel.clip();
        p.hit(panel, Hit::ShortcutsPanel);

        // Title row with a close button.
        let header = Rect::new(panel.x, panel.y, panel.w, sz.title_h);
        let (ty, close) = p.panel_header(header, sz.pad, "\u{f11c}", "Keyboard shortcuts", panel.w, Hit::ShortcutsClose);
        let hint = "Esc to close";
        let hint_w = p.text_width(hint);
        p.text(close.x - 12.0 * s - hint_w, ty, hint, p.theme.chrome_dim, hint_w + 1.0);

        // Sections.
        let body = [panel.x, panel.y + sz.title_h, panel.right(), panel.bottom() - 4.0 * s];
        let mut x = panel.x + sz.pad;
        for (col, &(key_w, desc_w, _)) in columns.iter().zip(&metrics) {
            let y = panel.y + sz.title_h + 6.0 * s - scroll;
            draw_column(&mut p, &sz, col, x, y, key_w, desc_w, body);
            x += key_w + sz.key_gap + desc_w + sz.col_gap;
        }
        if max_scroll > 0.0 && scroll < max_scroll {
            p.scroll_hint(panel.right() - sz.pad, panel.bottom(), false);
        }
        p.list.set_layer(LAYER_CONTENT);
        let hits = p.hits;
        self.add_hits(hits);
    }
}

/// One column of sections: a heading each, then key pills with their descriptions.
#[allow(clippy::too_many_arguments)]
fn draw_column(p: &mut Painter, sz: &Sizes, col: &[Section], x: f32, mut y: f32, key_w: f32, desc_w: f32, body: Clip) {
    let s = p.s;
    let ui = p.ui;
    for sec in col.iter() {
        p.text_with(x, y + sz.head_h - ui.height - 4.0 * s, sec.title, FontStyle::Bold, p.theme.accent, body, key_w + sz.key_gap + desc_w);
        y += sz.head_h;
        for (key, desc) in sec.items {
            let pill_h = (ui.height + 6.0 * s).round();
            let py = (y + (sz.row_h - pill_h) / 2.0).round();
            let kw = p.text_width(key);
            p.list.rect_clipped(x, py, kw + 2.0 * sz.pill_pad, pill_h, p.theme.chrome_highlight, 5.0 * s, body);
            p.text_with(x + sz.pill_pad, py + 3.0 * s, key, FontStyle::Regular, p.theme.foreground, body, kw + 1.0);
            let dy = y + ((sz.row_h - ui.height) / 2.0).round();
            p.text_with(x + key_w + sz.key_gap, dy, desc, FontStyle::Regular, p.theme.palette[7], body, desc_w + 1.0);
            y += sz.row_h;
        }
        y += sz.section_gap;
    }
}
