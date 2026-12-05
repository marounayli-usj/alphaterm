//! The tab bar: tabs, the new-tab and profile buttons, and the window buttons.

use super::painter::Painter;
use super::text::short_path;
use crate::app::{App, Hit};
use crate::config::{mix, with_alpha};
use crate::draw::DrawList;
use crate::font::FontStyle;
use crate::layout::Rect;

impl App {
    pub(super) fn draw_tabbar(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        let mut p = self.painter(list, hovered.as_ref());
        let tb = self.frame.tabbar;
        p.clip = tb.clip();
        let right = self.draw_window_buttons(&mut p, tb);
        self.draw_tabs(&mut p, tb, right);
        let hits = p.hits;
        self.add_hits(hits);
    }

    /// Window buttons on the right, then the sidebar toggle and the appearance settings
    /// button. Returns the left edge of the last one.
    fn draw_window_buttons(&self, p: &mut Painter, tb: Rect) -> f32 {
        let s = p.s;
        let maximized = self.window.as_ref().is_some_and(|w| w.is_maximized());
        let btn_w = (44.0 * s).round();
        let mut x = tb.right();
        let buttons = [
            (Hit::Close, '\u{eab8}'),
            (Hit::Maximize, if maximized { '\u{eabb}' } else { '\u{eab9}' }),
            (Hit::Minimize, '\u{eaba}'),
        ];
        for (hit, icon) in buttons {
            x -= btn_w;
            let r = Rect::new(x, tb.y, btn_w, tb.h);
            let close = hit == Hit::Close;
            let (bg, color) = if p.is_hovered(&hit) {
                let bg = if close { p.theme.error } else { p.theme.chrome_highlight };
                (Some(bg), if close { p.theme.chrome_background } else { p.theme.foreground })
            } else {
                (None, p.theme.chrome_dim)
            };
            p.icon_button(r, 0.0, bg, icon, color);
            p.hit(r, hit);
        }
        x -= 6.0 * s;
        let toggle_w = (36.0 * s).round();
        x -= toggle_w;
        let toggle = Rect::new(x, tb.y + 6.0 * s, toggle_w, tb.h - 12.0 * s);
        let bg = p.is_hovered(&Hit::SidebarToggle).then_some(p.theme.chrome_highlight);
        let color = if self.sidebar.visible { p.theme.accent } else { p.theme.chrome_dim };
        p.icon_button(toggle, 6.0 * s, bg, '\u{f07c}', color);
        p.hit(toggle, Hit::SidebarToggle);

        // Appearance settings.
        x -= 4.0 * s + toggle_w;
        let gear = Rect::new(x, toggle.y, toggle_w, toggle.h);
        let open = self.settings.open;
        let bg = if open {
            Some(with_alpha(p.theme.accent, 0.18))
        } else if p.is_hovered(&Hit::SettingsToggle) {
            Some(p.theme.chrome_highlight)
        } else {
            None
        };
        let color = if open { p.theme.accent } else { p.theme.chrome_dim };
        p.icon_button(gear, 6.0 * s, bg, '\u{f013}', color);
        p.hit(gear, Hit::SettingsToggle);
        x
    }

    /// The tabs from the left edge up to `right`, then the new-tab button and the profile
    /// menu arrow.
    fn draw_tabs(&self, p: &mut Painter, tb: Rect, right: f32) {
        let s = p.s;
        let ui = p.ui;
        let op = if self.renderer.as_ref().is_some_and(|r| r.transparent) { self.config.window.opacity } else { 1.0 };
        let clip = p.clip;
        let tabs_x0 = tb.x + 8.0 * s;
        let plus_w = (32.0 * s).round();
        let menu_w = (22.0 * s).round();
        let avail = (right - 8.0 * s - plus_w - menu_w - tabs_x0).max(40.0 * s);
        let n = self.tabs.len().max(1) as f32;
        let tab_w = (avail / n).min(230.0 * s).floor();
        let top = tb.y + 7.0 * s;
        let radius = 8.0 * s;
        let title_chars = ((tab_w - 60.0 * s) / ui.width).max(4.0) as usize;
        for i in 0..self.tabs.len() {
            let title = self.tab_title(i, title_chars);
            let r = Rect::new(tabs_x0 + i as f32 * tab_w, top, tab_w - 2.0 * s, tb.bottom() - top);
            let active = i == self.active;
            let hover = matches!(p.hovered, Some(Hit::Tab(j)) | Some(Hit::TabClose(j)) if *j == i);
            if active {
                // Extend below the bar and clip, so only the top corners are rounded. The tab
                // takes its pane's background, which a profile may have changed.
                let bg = self.panes.get(&self.tabs[i].focused).and_then(|pane| pane.theme.as_ref()).map_or(p.theme.background, |t| t.background);
                p.list.rect_clipped(r.x, r.y, r.w, r.h + radius, with_alpha(bg, op), radius, clip);
            } else if hover {
                p.list.rect_clipped(r.x, r.y + 2.0 * s, r.w, r.h - 6.0 * s, with_alpha(p.theme.chrome_highlight, 0.6), radius, clip);
            }
            if !active && i + 1 != self.active && i + 1 < self.tabs.len() {
                let sep_x = r.right() + 1.0 * s;
                p.list.rect(sep_x, r.y + 8.0 * s, 1.0, r.h - 18.0 * s, with_alpha(p.theme.chrome_highlight, 1.0));
            }
            p.hit(r, Hit::Tab(i));

            let text_y = r.y + ((r.h - ui.height) / 2.0).round() - if active { 0.0 } else { 1.0 * s };
            let mut tx = r.x + 12.0 * s;
            if let Some(color) = self.tabs[i].attention {
                let d = 6.0 * s;
                p.list.rounded(tx, text_y + (ui.height - d) / 2.0, d, d, d / 2.0, color);
                tx += d + 6.0 * s;
            }
            let close_w = 22.0 * s;
            let text_color = if active { p.theme.foreground } else { mix(p.theme.chrome_dim, p.theme.foreground, 0.35) };
            let style = if active { FontStyle::Bold } else { FontStyle::Regular };
            let max_w = r.right() - tx - close_w - 8.0 * s;
            p.text_with(tx, text_y, &title, style, text_color, r.clip(), max_w);

            if active || hover {
                let cr = Rect::new(r.right() - close_w - 6.0 * s, text_y + (ui.height - close_w) / 2.0, close_w, close_w);
                p.close_button(cr, 5.0 * s, Hit::TabClose(i));
            }
        }

        // New tab button.
        let px = tabs_x0 + self.tabs.len() as f32 * tab_w + 4.0 * s;
        let pr = Rect::new(px, top + 2.0 * s, plus_w, tb.bottom() - top - 8.0 * s);
        let bg = p.is_hovered(&Hit::NewTab).then_some(p.theme.chrome_highlight);
        p.icon_button(pr, 6.0 * s, bg, '\u{ea60}', p.theme.chrome_dim);
        p.hit(pr, Hit::NewTab);

        // Profile menu: a small arrow next to the new-tab button.
        let mr = Rect::new(pr.right(), pr.y, menu_w, pr.h);
        let open = self.profile_menu.open;
        let bg = (open || p.is_hovered(&Hit::ProfileMenu)).then_some(p.theme.chrome_highlight);
        let color = if open { p.theme.accent } else { p.theme.chrome_dim };
        p.icon_button(mr, 6.0 * s, bg, '\u{f078}', color);
        p.hit(mr, Hit::ProfileMenu);
    }

    pub fn window_title_text(&self) -> String {
        format!("{} - alphaterm", self.tab_title(self.active, 60))
    }

    /// Tab title: the running program (if any) and the working directory, trimmed from the
    /// left so the end of the path stays visible.
    fn tab_title(&self, index: usize, max_chars: usize) -> String {
        let tab = &self.tabs[index];
        let Some(pane) = self.panes.get(&tab.focused) else { return "shell".into() };
        let count = tab.root.leaves().len();
        let suffix = if count > 1 { format!(" [{count}]") } else { String::new() };
        let mut prefix = pane.foreground_program().map(|p| format!("{p} · ")).unwrap_or_default();
        // Name the profile of a tab opened with one other than the window's.
        if let Some(name) = pane.profile.as_deref().filter(|n| *n != self.config.profile) {
            let name = if name.is_empty() { "Default" } else { name };
            prefix = format!("{name} · {prefix}");
        }
        let room = max_chars.saturating_sub(prefix.chars().count() + suffix.chars().count()).max(4);
        let cwd = pane.cwd().map(|p| short_path(&p, room)).unwrap_or_else(|| "~".into());
        format!("{prefix}{cwd}{suffix}")
    }
}
