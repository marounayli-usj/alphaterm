//! The folder panel on the right.

use super::painter::Painter;
use super::text::short_path;
use crate::app::{App, Hit};
use crate::config::{mix, with_alpha};
use crate::draw::{DrawList, GlyphCmd};
use crate::font::{FontSize, FontStyle};
use crate::layout::Rect;
use crate::sidebar;

impl App {
    pub(super) fn draw_sidebar(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        let Some(sb) = self.frame.sidebar else { return };
        let mut p = self.painter(list, hovered.as_ref());
        let s = p.s;
        let ui = p.ui;
        p.clip = sb.clip();
        p.list.rect(sb.x, sb.y, 1.0, sb.h, p.theme.chrome_highlight);
        p.hit(Rect::new(sb.x - 3.0 * s, sb.y, 6.0 * s, sb.h), Hit::SidebarHandle);

        let busy = self.focused_pane().and_then(|pane| pane.foreground_program());
        let list_top = self.sidebar_header(&mut p, sb);
        let footer_h = if busy.is_some() { ui.height + 14.0 * s } else { 0.0 };
        let list_bottom = sb.bottom() - footer_h - 4.0 * s;
        self.sidebar_entries(&mut p, sb, list_top, list_bottom, busy.is_some());

        if let Some(prog) = busy {
            let fy = sb.bottom() - footer_h;
            p.separator(sb.x + 10.0 * s, fy, sb.w - 20.0 * s);
            let text = format!("\u{f111} {prog} running · folders locked");
            p.text(sb.x + 14.0 * s, fy + 7.0 * s, &text, p.theme.chrome_dim, sb.w - 28.0 * s);
        }
        let hits = p.hits;
        self.add_hits(hits);
    }

    /// Folder name with a button that opens it in the file manager, its path and a line
    /// below. Returns where the entries start.
    fn sidebar_header(&self, p: &mut Painter, sb: Rect) -> f32 {
        let s = p.s;
        let ui = p.ui;
        let hx = sb.x + 14.0 * s;
        let mut y = sb.y + 12.0 * s;
        let name = self
            .sidebar
            .dir
            .as_ref()
            .map(|d| d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()))
            .unwrap_or_default();
        let head_w = sb.w - 28.0 * s;
        // Button that opens the folder in the file manager, at the end of the name row.
        let open_w = (ui.height + 10.0 * s).round();
        let open = Rect::new(sb.right() - 10.0 * s - open_w, y - 5.0 * s, open_w, open_w);
        let open_hover = p.is_hovered(&Hit::SidebarOpenDir);
        let open_color = if open_hover { p.theme.accent } else { p.theme.chrome_dim };
        p.icon_button(open, 5.0 * s, open_hover.then_some(p.theme.chrome_highlight), '\u{f08e}', open_color);
        if self.sidebar.dir.is_some() {
            p.hit(open, Hit::SidebarOpenDir);
        }

        let icon_end = p.text(hx, y, "\u{f07c}", p.theme.accent, head_w);
        p.bold(icon_end + 6.0 * s, y, &name, p.theme.foreground, open.x - icon_end - 12.0 * s);
        y += ui.height + 4.0 * s;
        if let Some(dir) = &self.sidebar.dir {
            let max_chars = (head_w / ui.width) as usize;
            let path = short_path(dir, max_chars);
            p.text(hx, y, &path, p.theme.chrome_dim, head_w);
        }
        y += ui.height + 10.0 * s;
        p.separator(sb.x + 10.0 * s, y, sb.w - 20.0 * s);
        y += 6.0 * s;
        y
    }

    /// The scrolled list of entries between `list_top` and `list_bottom`, with its scrollbar.
    /// Folders are dimmed while a program runs, since the panel cannot change folder then.
    fn sidebar_entries(&mut self, p: &mut Painter, sb: Rect, list_top: f32, list_bottom: f32, busy: bool) {
        let s = p.s;
        let ui = p.ui;
        let theme = p.theme.clone();
        let list_clip = [sb.x, list_top, sb.right(), list_bottom];
        let row_h = (ui.height + 9.0 * s).round();

        if let Some(err) = &self.sidebar.error {
            let msg = format!("\u{f071} {err}");
            p.text(sb.x + 14.0 * s, list_top + row_h, &msg, theme.error, sb.w - 28.0 * s);
        }

        let visible_rows = ((list_bottom - list_top) / row_h).floor().max(1.0) as usize;
        let max_scroll = self.sidebar.entries.len().saturating_sub(visible_rows) as f32;
        self.sidebar.scroll = self.sidebar.scroll.min(max_scroll).max(0.0);
        let first = self.sidebar.scroll as usize;
        let dir_color = theme.accent;
        let file_color = theme.palette[7];
        for (i, entry) in self.sidebar.entries.iter().enumerate().skip(first).take(visible_rows + 1) {
            let row_y = list_top + (i - first) as f32 * row_h;
            if row_y > list_bottom {
                break;
            }
            let r = Rect::new(sb.x + 6.0 * s, row_y, sb.w - 12.0 * s, row_h);
            if p.is_hovered(&Hit::SidebarRow(i)) {
                p.list.rect_clipped(r.x, r.y, r.w, r.h, theme.chrome_highlight, 5.0 * s, list_clip);
            }
            let (icon, icon_color) = sidebar::icon(entry, dir_color, file_color);
            let hidden = entry.name.starts_with('.') && !entry.is_parent;
            let ty = r.y + ((r.h - ui.height) / 2.0).round();
            let ix = r.x + 8.0 * s;
            let icon_color = if hidden { mix(icon_color, theme.chrome_background, 0.35) } else { icon_color };
            p.list.glyph(GlyphCmd {
                x: ix,
                y: ty + ui.baseline,
                c: icon,
                style: FontStyle::Regular,
                size: FontSize::Ui,
                color: icon_color,
                clip: list_clip,
            });
            let nx = ix + 2.0 * ui.width + 6.0 * s;
            let mut color = if entry.is_dir { theme.foreground } else { file_color };
            if hidden {
                color = mix(color, theme.chrome_background, 0.45);
            }
            if entry.is_dir && busy {
                color = mix(color, theme.chrome_background, 0.4);
            }
            let style = match (entry.is_dir, entry.is_link) {
                (_, true) => FontStyle::Italic,
                (true, false) => FontStyle::Bold,
                _ => FontStyle::Regular,
            };
            let label = if entry.is_parent { ".." } else { entry.name.as_str() };
            let label_clip = [sb.x, list_top.max(r.y), sb.right(), list_bottom.min(r.bottom())];
            p.text_with(nx, ty, label, style, color, label_clip, r.right() - nx - 8.0 * s);
            let hit_rect = Rect::new(r.x, r.y.max(list_top), r.w, (r.bottom().min(list_bottom) - r.y.max(list_top)).max(0.0));
            p.hit(hit_rect, Hit::SidebarRow(i));
        }

        // Scrollbar.
        let total = self.sidebar.entries.len();
        if total > visible_rows {
            let track_h = list_bottom - list_top;
            let thumb_h = (track_h * visible_rows as f32 / total as f32).max(20.0 * s);
            let thumb_y = list_top + (track_h - thumb_h) * (self.sidebar.scroll / max_scroll.max(1.0));
            p.list.rounded(sb.right() - 5.0 * s, thumb_y, 3.0 * s, thumb_h, 1.5 * s, with_alpha(theme.chrome_dim, 0.6));
        }
    }
}
