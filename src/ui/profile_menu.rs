//! The profile menu under the new-tab arrow.

use super::painter::{Painter, PanelStyle};
use crate::app::{App, Hit};
use crate::config::Theme;
use crate::draw::{DrawList, LAYER_CONTENT, LAYER_MODAL};
use crate::font::FontStyle;
use crate::layout::Rect;

impl App {
    /// The list of profiles under the new-tab arrow, each opening a new tab.
    pub(super) fn draw_profile_menu(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        if !self.profile_menu.open {
            return;
        }
        let Some(anchor) = self.hits.iter().find(|h| h.hit == Hit::ProfileMenu).map(|h| h.rect) else { return };
        list.set_layer(LAYER_MODAL);
        let mut p = self.painter(list, hovered.as_ref());
        let s = p.s;
        let rows = &self.profile_menu.looks;
        let row_h = (p.ui.height + 14.0 * s).round();
        let width = (280.0 * s).round();
        let pad = (6.0 * s).round();
        let height = pad * 2.0 + row_h * (rows.len() + 1) as f32 + 1.0;
        let x = (anchor.x - 8.0 * s).min(self.frame.width - width - 8.0 * s).max(8.0 * s);
        let y = anchor.bottom() + 6.0 * s;
        let style = PanelStyle {
            radius: 8.0 * s,
            border_radius: 9.0 * s,
            shadow_radius: 10.0 * s,
            shadows: 3,
            shadow_alpha: 0.08,
            background: p.theme.chrome_background,
        };
        p.panel(Rect::new(x, y, width, height), &style);
        p.clip = [x, y, x + width, y + height];
        let mut row_y = y + pad;
        for (i, (name, look)) in rows.iter().enumerate() {
            let r = Rect::new(x + pad, row_y, width - 2.0 * pad, row_h);
            // This window's profile is the one plain new tabs get.
            profile_row(&mut p, r, i, name, look, *name == self.config.profile);
            row_y += row_h;
        }
        p.separator(x + pad, row_y, width - 2.0 * pad);
        let r = Rect::new(x + pad, row_y + 1.0, width - 2.0 * pad, row_h);
        if p.is_hovered(&Hit::ProfileMenuEdit) {
            p.fill(r, 5.0 * s, p.theme.chrome_highlight);
        }
        let ty = r.y + ((r.h - p.ui.height) / 2.0).round();
        let end = p.text(r.x + 8.0 * s, ty, "\u{f013}", p.theme.chrome_dim, 30.0 * s);
        p.text(end + 8.0 * s, ty, "Edit profiles", p.theme.foreground, r.w);
        p.hit(r, Hit::ProfileMenuEdit);
        p.list.set_layer(LAYER_CONTENT);
        let hits = p.hits;
        self.add_hits(hits);
    }
}

/// A menu row: a dot in the profile's own accent and background colors, its name, and the
/// keys that open it for the first nine.
fn profile_row(p: &mut Painter, r: Rect, i: usize, name: &str, look: &Theme, bold: bool) {
    let s = p.s;
    let ui = p.ui;
    let hit = Hit::ProfileMenuOpen(i);
    if p.is_hovered(&hit) {
        p.fill(r, 5.0 * s, p.theme.chrome_highlight);
    }
    let d = (ui.height * 0.75).round();
    let dy = r.y + (r.h - d) / 2.0;
    p.list.rounded(r.x + 8.0 * s, dy, d, d, d / 2.0, look.accent);
    p.list.rounded(r.x + 8.0 * s + d * 0.25, dy + d * 0.25, d * 0.5, d * 0.5, d / 4.0, look.background);
    let ty = r.y + ((r.h - ui.height) / 2.0).round();
    let name_x = r.x + 16.0 * s + d;
    let label = if name.is_empty() { "Default" } else { name };
    let style = if bold { FontStyle::Bold } else { FontStyle::Regular };
    p.text_with(name_x, ty, label, style, p.theme.foreground, p.clip, r.right() - name_x - 90.0 * s);
    if i < 9 {
        let keys = format!("Ctrl+Shift+{}", i + 1);
        let kw = p.text_width(&keys);
        p.text(r.right() - kw - 8.0 * s, ty, &keys, p.theme.chrome_dim, kw + 1.0);
    }
    p.hit(r, hit);
}
