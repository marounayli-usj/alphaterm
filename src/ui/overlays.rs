//! Things drawn over the panes: split dividers, the toast and a dragged folder-panel entry.

use crate::app::{App, DropAction};
use crate::config::with_alpha;
use crate::draw::{DrawList, GlyphCmd, LAYER_CONTENT, LAYER_DECOR, LAYER_MODAL, LAYER_OVERLAY, NO_CLIP};
use crate::font::{FontSize, FontStyle};
use crate::layout::Rect;
use crate::sidebar;

impl App {
    pub(super) fn draw_dividers(&mut self, list: &mut DrawList) {
        let theme = &self.theme;
        list.set_layer(LAYER_DECOR);
        for d in &self.frame.dividers {
            list.rect(d.line.x, d.line.y, d.line.w, d.line.h, theme.chrome_highlight);
        }
        // Accent the edges of the focused pane when there are splits.
        if self.frame.panes.len() > 1 {
            if let Some(rect) = self.focused_pane_id().and_then(|id| self.frame.panes.iter().find(|(p, _)| *p == id).map(|(_, r)| *r)) {
                let c = with_alpha(theme.accent, 0.7);
                let content = self.frame.content;
                if rect.x > content.x {
                    list.rect(rect.x - 1.0, rect.y, 1.0, rect.h, c);
                }
                if rect.right() < content.right() {
                    list.rect(rect.right(), rect.y, 1.0, rect.h, c);
                }
                if rect.y > content.y {
                    list.rect(rect.x, rect.y - 1.0, rect.w, 1.0, c);
                }
                if rect.bottom() < content.bottom() {
                    list.rect(rect.x, rect.bottom(), rect.w, 1.0, c);
                }
            }
        }
        list.set_layer(LAYER_CONTENT);
    }

    /// Dragging a folder-panel entry: a label under the pointer and the drop target outlined.
    pub(super) fn draw_entry_drag(&mut self, list: &mut DrawList) {
        let Some(drag) = self.entry_drag() else { return };
        let action = self.entry_drop_action();
        let (mx, my) = self.mouse.pos;
        list.set_layer(LAYER_MODAL);
        let mut p = self.painter(list, None);
        let s = p.s;
        let ui = p.ui;
        let theme = p.theme.clone();

        if let (Some((_, rect)), Some(action)) = (self.pane_at(mx, my), action) {
            let ok = action != DropAction::NotText;
            let color = if ok { theme.accent } else { theme.error };
            let r = Rect::new(rect.x + 4.0 * s, rect.y + 4.0 * s, rect.w - 8.0 * s, rect.h - 8.0 * s);
            p.fill(r, 10.0 * s, with_alpha(color, 0.07));
            let t = (1.5 * s).round().max(1.0);
            let edge = with_alpha(color, 0.7);
            p.list.rounded(r.x, r.y, r.w, t, t / 2.0, edge);
            p.list.rounded(r.x, r.bottom() - t, r.w, t, t / 2.0, edge);
            p.list.rounded(r.x, r.y, t, r.h, t / 2.0, edge);
            p.list.rounded(r.right() - t, r.y, t, r.h, t / 2.0, edge);
            let hint = match &action {
                DropAction::Edit(editor) => {
                    let program = editor.split_whitespace().next().unwrap_or(editor);
                    let program = program.rsplit('/').next().unwrap_or(program);
                    format!("\u{f044}  Open in {program}")
                },
                DropAction::Cd => "\u{f07c}  Go to folder".to_string(),
                DropAction::NotText => "\u{f05e}  Not a text file".to_string(),
            };
            let w = p.text_width(&hint) + 28.0 * s;
            let h = ui.height + 16.0 * s;
            let hx = (r.x + (r.w - w) / 2.0).round();
            let hy = (r.bottom() - h - 18.0 * s).round();
            p.list.rounded(hx, hy, w, h, h / 2.0, theme.chrome_highlight);
            p.text(hx + 14.0 * s, hy + 8.0 * s, &hint, color, w);
        }

        // The dragged entry follows the pointer.
        let (icon, icon_color) = sidebar::icon(&drag.entry, theme.accent, theme.palette[7]);
        let label = format!("{icon}  {}", drag.entry.name);
        let w = (p.text_width(&label) + 24.0 * s).min(320.0 * s);
        let h = ui.height + 12.0 * s;
        let x = (mx + 14.0 * s).round();
        let y = (my + 12.0 * s).round();
        p.list.rounded(x, y, w, h, 7.0 * s, with_alpha(theme.chrome_background, 0.96));
        p.list.glyph(GlyphCmd {
            x: x + 12.0 * s,
            y: y + 6.0 * s + ui.baseline,
            c: icon,
            style: FontStyle::Regular,
            size: FontSize::Ui,
            color: icon_color,
            clip: NO_CLIP,
        });
        let name_x = x + 12.0 * s + 2.0 * ui.width + 8.0 * s;
        p.text(name_x, y + 6.0 * s, &drag.entry.name, theme.foreground, x + w - name_x - 10.0 * s);
        p.list.set_layer(LAYER_CONTENT);
    }

    pub(super) fn draw_toast(&mut self, list: &mut DrawList) {
        let Some(toast) = &self.toast else { return };
        let mut p = self.painter(list, None);
        let s = p.s;
        let w = p.text_width(&toast.text) + 28.0 * s;
        let h = p.ui.height + 16.0 * s;
        let c = self.frame.content;
        // Beside the appearance panel rather than under it, where its own messages would hide.
        let right = match self.settings.rect.filter(|_| self.settings.open) {
            Some(panel) if panel.x - 12.0 * s - c.x >= w => panel.x - 12.0 * s,
            _ => c.right(),
        };
        let x = (c.x + (right - c.x - w) / 2.0).round();
        let y = (c.bottom() - h - 18.0 * s).round();
        p.list.set_layer(LAYER_OVERLAY);
        p.fill(Rect::new(x, y, w, h), 8.0 * s, p.theme.chrome_highlight);
        p.text(x + 14.0 * s, y + 8.0 * s, &toast.text, p.theme.foreground, w);
        p.list.set_layer(LAYER_CONTENT);
    }
}
