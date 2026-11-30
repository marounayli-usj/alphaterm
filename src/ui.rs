//! Builds the draw list for a frame: tab bar, panes, sidebar, status bar and overlays.

use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Rgb};

use crate::app::{App, Hit, HitRegion};
use crate::blocks::{self, BlockState, RowSource};
use crate::config::{mix, with_alpha, Color, Theme};
use crate::draw::{Clip, DrawList, GlyphCmd, ImageCmd, LAYER_CONTENT, LAYER_DECOR, LAYER_MODAL, LAYER_OVERLAY};
use crate::font::{CellMetrics, FontSize, FontStyle};
use crate::graphics::{self, ImageData};
use crate::layout::Rect;
use crate::pane::PaneId;
use crate::sidebar;

pub const BLINK_MS: u64 = 530;

fn rgb_color(c: Rgb) -> Color {
    [c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0]
}

fn dim(c: Color) -> Color {
    [c[0] * 0.66, c[1] * 0.66, c[2] * 0.66, c[3]]
}

pub fn indexed_color(i: u8, theme: &Theme) -> Color {
    match i {
        0..=15 => theme.palette[i as usize],
        16..=231 => {
            let v = i - 16;
            let level = |x: u8| if x == 0 { 0.0 } else { (55.0 + x as f32 * 40.0) / 255.0 };
            [level(v / 36), level((v % 36) / 6), level(v % 6), 1.0]
        },
        _ => {
            let g = (8.0 + (i - 232) as f32 * 10.0) / 255.0;
            [g, g, g, 1.0]
        },
    }
}

fn resolve(color: AnsiColor, colors: &Colors, theme: &Theme) -> Color {
    match color {
        AnsiColor::Spec(rgb) => rgb_color(rgb),
        AnsiColor::Indexed(i) => colors[i as usize].map(rgb_color).unwrap_or_else(|| indexed_color(i, theme)),
        AnsiColor::Named(n) => {
            let idx = n as usize;
            if let Some(c) = colors[idx] {
                return rgb_color(c);
            }
            match n {
                NamedColor::Foreground | NamedColor::BrightForeground => theme.foreground,
                NamedColor::Background => theme.background,
                NamedColor::Cursor => theme.cursor,
                NamedColor::DimForeground => dim(theme.foreground),
                _ if idx < 16 => theme.palette[idx],
                _ if (259..267).contains(&idx) => dim(theme.palette[idx - 259]),
                _ => theme.foreground,
            }
        },
    }
}

/// UI text: private-use icons are laid out two cells wide.
fn char_cells(c: char) -> f32 {
    let cp = c as u32;
    if (0xe000..=0xf8ff).contains(&cp) || cp >= 0xf0000 { 2.0 } else { 1.0 }
}

pub fn text_width(s: &str, m: &CellMetrics) -> f32 {
    s.chars().map(char_cells).sum::<f32>() * m.width
}

/// Draw a single line of text with its top at `y`, truncating with an ellipsis.
#[allow(clippy::too_many_arguments)]
fn draw_text(
    list: &mut DrawList,
    x: f32,
    y: f32,
    text: &str,
    m: &CellMetrics,
    size: FontSize,
    style: FontStyle,
    color: Color,
    clip: Clip,
    max_width: f32,
) -> f32 {
    let mut pen = x;
    let limit = x + max_width;
    let total = text_width(text, m);
    let truncate = total > max_width;
    let ellipsis_w = m.width;
    for c in text.chars() {
        let w = char_cells(c) * m.width;
        if truncate && pen + w > limit - ellipsis_w {
            list.glyph(GlyphCmd { x: pen, y: y + m.baseline, c: '…', style, size, color, clip });
            pen += ellipsis_w;
            break;
        }
        if c != ' ' {
            list.glyph(GlyphCmd { x: pen, y: y + m.baseline, c, style, size, color, clip });
        }
        pen += w;
    }
    pen
}

/// Shorten a path for display: `~` for home, and keep the tail if it is too long.
pub fn short_path(path: &std::path::Path, max_chars: usize) -> String {
    let mut s = path.to_string_lossy().into_owned();
    if let Some(home) = dirs::home_dir() {
        let home = home.to_string_lossy();
        if s == home {
            s = "~".into();
        } else if let Some(rest) = s.strip_prefix(&format!("{home}/")) {
            s = format!("~/{rest}");
        }
    }
    let count = s.chars().count();
    if count > max_chars && max_chars > 2 {
        let tail: String = s.chars().skip(count - (max_chars - 1)).collect();
        s = format!("…{tail}");
    }
    s
}

fn format_duration(d: std::time::Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms}ms")
    } else if ms < 60_000 {
        format!("{:.1}s", ms as f32 / 1000.0)
    } else {
        let s = ms / 1000;
        format!("{}m {}s", s / 60, s % 60)
    }
}

impl App {
    pub fn build_frame(&mut self) -> (DrawList, Vec<Arc<ImageData>>) {
        let mut list = DrawList::new();
        let mut uploads = Vec::new();
        let hovered = if self.mouse.inside { self.hits_at_mouse() } else { None };
        self.hits.clear();

        let theme = self.theme.clone();
        // An opaque surface would show the translucent colors darkened, so draw them solid.
        let transparent = self.renderer.as_ref().is_some_and(|r| r.transparent);
        let op = if transparent { self.config.window.opacity.clamp(0.0, 1.0) } else { 1.0 };
        let f = self.frame.clone();

        list.set_layer(LAYER_CONTENT);
        // Each pane gets its own background, since a tab opened with a profile has its colors.
        list.rect(f.content.x, f.content.y, f.content.w, f.content.h, with_alpha(theme.background, op));
        for (id, rect) in &f.panes {
            if let Some(own) = self.panes.get(id).and_then(|p| p.theme.as_ref()) {
                list.rect(rect.x, rect.y, rect.w, rect.h, with_alpha(own.background, op));
            }
        }
        list.rect(f.tabbar.x, f.tabbar.y, f.tabbar.w, f.tabbar.h, with_alpha(theme.chrome_background, op));
        list.rect(f.status.x, f.status.y, f.status.w, f.status.h, with_alpha(theme.chrome_background, op));
        if let Some(sb) = f.sidebar {
            list.rect(sb.x, sb.y, sb.w, sb.h, with_alpha(theme.chrome_background, op));
        }

        self.draw_tabbar(&mut list, &hovered);
        let focused = self.focused_pane_id();
        for (id, rect) in f.panes.clone() {
            self.draw_pane(&mut list, id, rect, Some(id) == focused, &hovered, &mut uploads);
        }
        self.draw_dividers(&mut list);
        self.draw_sidebar(&mut list, &hovered);
        self.draw_status(&mut list, &hovered);
        self.draw_toast(&mut list);
        self.draw_entry_drag(&mut list);
        self.draw_shortcuts(&mut list, &hovered);
        self.draw_settings(&mut list, &hovered);
        self.draw_profile_menu(&mut list, &hovered);

        // Borderless windows get no frame or shadow from KWin; outline the edge instead.
        let maximized = self.window.as_ref().is_some_and(|w| w.is_maximized());
        if !maximized {
            list.set_layer(LAYER_OVERLAY);
            let c = with_alpha(theme.chrome_highlight, 1.0);
            list.rect(0.0, 0.0, f.width, 1.0, c);
            list.rect(0.0, f.height - 1.0, f.width, 1.0, c);
            list.rect(0.0, 0.0, 1.0, f.height, c);
            list.rect(f.width - 1.0, 0.0, 1.0, f.height, c);
        }
        (list, uploads)
    }

    fn hits_at_mouse(&self) -> Option<Hit> {
        let (x, y) = self.mouse.pos;
        self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.hit.clone())
    }

    fn add_hit(&mut self, rect: Rect, hit: Hit) {
        self.hits.push(HitRegion { rect, hit });
    }

    // ------------------------------------------------------------------ tab bar

    fn draw_tabbar(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        let s = self.scale;
        let theme = self.theme.clone();
        let op = if self.renderer.as_ref().is_some_and(|r| r.transparent) { self.config.window.opacity } else { 1.0 };
        let ui = self.fonts().metrics(FontSize::Ui);
        let tb = self.frame.tabbar;
        let clip = tb.clip();
        let maximized = self.window.as_ref().is_some_and(|w| w.is_maximized());

        // Window buttons on the right, then the sidebar toggle.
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
            let is_hover = hovered.as_ref() == Some(&hit);
            let mut color = theme.chrome_dim;
            if is_hover {
                let bg = if hit == Hit::Close { theme.error } else { theme.chrome_highlight };
                list.rect(r.x, r.y, r.w, r.h, bg);
                color = if hit == Hit::Close { theme.chrome_background } else { theme.foreground };
            }
            self.icon(list, r, icon, color, FontSize::Ui, clip);
            self.add_hit(r, hit);
        }
        x -= 6.0 * s;
        let toggle_w = (36.0 * s).round();
        x -= toggle_w;
        let toggle = Rect::new(x, tb.y + 6.0 * s, toggle_w, tb.h - 12.0 * s);
        if hovered.as_ref() == Some(&Hit::SidebarToggle) {
            list.rounded(toggle.x, toggle.y, toggle.w, toggle.h, 6.0 * s, theme.chrome_highlight);
        }
        let color = if self.sidebar.visible { theme.accent } else { theme.chrome_dim };
        self.icon(list, toggle, '\u{f07c}', color, FontSize::Ui, clip);
        self.add_hit(toggle, Hit::SidebarToggle);

        // Appearance settings.
        x -= 4.0 * s + toggle_w;
        let gear = Rect::new(x, toggle.y, toggle_w, toggle.h);
        if self.show_settings {
            list.rounded(gear.x, gear.y, gear.w, gear.h, 6.0 * s, with_alpha(theme.accent, 0.18));
        } else if hovered.as_ref() == Some(&Hit::SettingsToggle) {
            list.rounded(gear.x, gear.y, gear.w, gear.h, 6.0 * s, theme.chrome_highlight);
        }
        let color = if self.show_settings { theme.accent } else { theme.chrome_dim };
        self.icon(list, gear, '\u{f013}', color, FontSize::Ui, clip);
        self.add_hit(gear, Hit::SettingsToggle);

        // Tabs.
        let tabs_x0 = tb.x + 8.0 * s;
        let plus_w = (32.0 * s).round();
        let menu_w = (22.0 * s).round();
        let avail = (x - 8.0 * s - plus_w - menu_w - tabs_x0).max(40.0 * s);
        let n = self.tabs.len().max(1) as f32;
        let tab_w = (avail / n).min(230.0 * s).floor();
        let top = tb.y + 7.0 * s;
        let radius = 8.0 * s;
        let title_chars = ((tab_w - 60.0 * s) / ui.width).max(4.0) as usize;
        let titles: Vec<String> = (0..self.tabs.len()).map(|i| self.tab_title(i, title_chars)).collect();
        for (i, title) in titles.iter().enumerate() {
            let r = Rect::new(tabs_x0 + i as f32 * tab_w, top, tab_w - 2.0 * s, tb.bottom() - top);
            let active = i == self.active;
            let hover = matches!(hovered, Some(Hit::Tab(j)) | Some(Hit::TabClose(j)) if *j == i);
            if active {
                // Extend below the bar and clip, so only the top corners are rounded. The tab
                // takes its pane's background, which a profile may have changed.
                let bg = self.panes.get(&self.tabs[i].focused).and_then(|p| p.theme.as_ref()).map_or(theme.background, |t| t.background);
                list.rect_clipped(r.x, r.y, r.w, r.h + radius, with_alpha(bg, op), radius, clip);
            } else if hover {
                list.rect_clipped(r.x, r.y + 2.0 * s, r.w, r.h - 6.0 * s, with_alpha(theme.chrome_highlight, 0.6), radius, clip);
            }
            if !active && i + 1 != self.active && i + 1 < self.tabs.len() {
                let sep_x = r.right() + 1.0 * s;
                list.rect(sep_x, r.y + 8.0 * s, 1.0, r.h - 18.0 * s, with_alpha(theme.chrome_highlight, 1.0));
            }
            self.add_hit(r, Hit::Tab(i));

            let text_y = r.y + ((r.h - ui.height) / 2.0).round() - if active { 0.0 } else { 1.0 * s };
            let mut tx = r.x + 12.0 * s;
            if let Some(color) = self.tabs[i].attention {
                let d = 6.0 * s;
                list.rounded(tx, text_y + (ui.height - d) / 2.0, d, d, d / 2.0, color);
                tx += d + 6.0 * s;
            }
            let close_w = 22.0 * s;
            let text_color = if active { theme.foreground } else { mix(theme.chrome_dim, theme.foreground, 0.35) };
            let style = if active { FontStyle::Bold } else { FontStyle::Regular };
            let max_w = r.right() - tx - close_w - 8.0 * s;
            draw_text(list, tx, text_y, title, &ui, FontSize::Ui, style, text_color, r.clip(), max_w);

            if active || hover {
                let cr = Rect::new(r.right() - close_w - 6.0 * s, text_y + (ui.height - close_w) / 2.0, close_w, close_w);
                let close_hover = hovered.as_ref() == Some(&Hit::TabClose(i));
                if close_hover {
                    list.rounded(cr.x, cr.y, cr.w, cr.h, 5.0 * s, theme.chrome_highlight);
                }
                let color = if close_hover { theme.foreground } else { theme.chrome_dim };
                self.icon(list, cr, '\u{ea76}', color, FontSize::Ui, clip);
                self.add_hit(cr, Hit::TabClose(i));
            }
        }

        // New tab button.
        let px = tabs_x0 + self.tabs.len() as f32 * tab_w + 4.0 * s;
        let pr = Rect::new(px, top + 2.0 * s, plus_w, tb.bottom() - top - 8.0 * s);
        if hovered.as_ref() == Some(&Hit::NewTab) {
            list.rounded(pr.x, pr.y, pr.w, pr.h, 6.0 * s, theme.chrome_highlight);
        }
        self.icon(list, pr, '\u{ea60}', theme.chrome_dim, FontSize::Ui, clip);
        self.add_hit(pr, Hit::NewTab);

        // Profile menu: a small arrow next to the new-tab button.
        let mr = Rect::new(pr.right(), pr.y, menu_w, pr.h);
        if self.profile_menu || hovered.as_ref() == Some(&Hit::ProfileMenu) {
            list.rounded(mr.x, mr.y, mr.w, mr.h, 6.0 * s, theme.chrome_highlight);
        }
        let color = if self.profile_menu { theme.accent } else { theme.chrome_dim };
        self.icon(list, mr, '\u{f078}', color, FontSize::Ui, clip);
        self.add_hit(mr, Hit::ProfileMenu);
    }

    /// The list of profiles under the new-tab arrow, each opening a new tab.
    fn draw_profile_menu(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        if !self.profile_menu {
            return;
        }
        let Some(anchor) = self.hits.iter().find(|h| h.hit == Hit::ProfileMenu).map(|h| h.rect) else { return };
        let s = self.scale;
        let theme = self.theme.clone();
        let ui = self.fonts().metrics(FontSize::Ui);
        let rows = self.menu_looks.clone();
        let row_h = (ui.height + 14.0 * s).round();
        let width = (280.0 * s).round();
        let pad = (6.0 * s).round();
        let height = pad * 2.0 + row_h * (rows.len() + 1) as f32 + 1.0;
        let x = (anchor.x - 8.0 * s).min(self.frame.width - width - 8.0 * s).max(8.0 * s);
        let y = anchor.bottom() + 6.0 * s;
        list.set_layer(LAYER_MODAL);
        for i in 1..=3 {
            let e = i as f32 * 3.0 * s;
            list.rounded(x - e, y - e + 4.0 * s, width + 2.0 * e, height + 2.0 * e, 10.0 * s + e, [0.0, 0.0, 0.0, 0.08]);
        }
        list.rounded(x - 1.0, y - 1.0, width + 2.0, height + 2.0, 9.0 * s, theme.chrome_highlight);
        list.rounded(x, y, width, height, 8.0 * s, theme.chrome_background);
        let clip = [x, y, x + width, y + height];
        let mut hits = Vec::new();
        let mut row_y = y + pad;
        for (i, (name, look)) in rows.iter().enumerate() {
            let r = Rect::new(x + pad, row_y, width - 2.0 * pad, row_h);
            let hit = Hit::ProfileMenuOpen(i);
            if hovered.as_ref() == Some(&hit) {
                list.rounded(r.x, r.y, r.w, r.h, 5.0 * s, theme.chrome_highlight);
            }
            // A dot in the profile's own accent and background colors.
            let d = (ui.height * 0.75).round();
            let dy = r.y + (r.h - d) / 2.0;
            list.rounded(r.x + 8.0 * s, dy, d, d, d / 2.0, look.accent);
            list.rounded(r.x + 8.0 * s + d * 0.25, dy + d * 0.25, d * 0.5, d * 0.5, d / 4.0, look.background);
            let ty = r.y + ((r.h - ui.height) / 2.0).round();
            let name_x = r.x + 16.0 * s + d;
            let label = if name.is_empty() { "Default" } else { name.as_str() };
            // This window's profile is the one plain new tabs get.
            let style = if *name == self.config.profile { FontStyle::Bold } else { FontStyle::Regular };
            draw_text(list, name_x, ty, label, &ui, FontSize::Ui, style, theme.foreground, clip, r.right() - name_x - 90.0 * s);
            if i < 9 {
                let keys = format!("Ctrl+Shift+{}", i + 1);
                let kw = text_width(&keys, &ui);
                draw_text(list, r.right() - kw - 8.0 * s, ty, &keys, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, kw + 1.0);
            }
            hits.push((r, hit));
            row_y += row_h;
        }
        list.rect(x + pad, row_y, width - 2.0 * pad, 1.0, theme.chrome_highlight);
        let r = Rect::new(x + pad, row_y + 1.0, width - 2.0 * pad, row_h);
        if hovered.as_ref() == Some(&Hit::ProfileMenuEdit) {
            list.rounded(r.x, r.y, r.w, r.h, 5.0 * s, theme.chrome_highlight);
        }
        let ty = r.y + ((r.h - ui.height) / 2.0).round();
        let end = draw_text(list, r.x + 8.0 * s, ty, "\u{f013}", &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, 30.0 * s);
        draw_text(list, end + 8.0 * s, ty, "Edit profiles", &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, clip, r.w);
        hits.push((r, Hit::ProfileMenuEdit));
        for (r, hit) in hits {
            self.add_hit(r, hit);
        }
        list.set_layer(LAYER_CONTENT);
    }

    /// Draw an icon glyph centered in `r`.
    fn icon(&self, list: &mut DrawList, r: Rect, c: char, color: Color, size: FontSize, clip: Clip) {
        let m = self.fonts().metrics(size);
        let w = char_cells(c) * m.width;
        let x = (r.x + (r.w - w) / 2.0).round();
        let y = (r.y + (r.h - m.height) / 2.0).round();
        list.glyph(GlyphCmd { x, y: y + m.baseline, c, style: FontStyle::Regular, size, color, clip });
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

    // ------------------------------------------------------------------ panes

    fn draw_dividers(&mut self, list: &mut DrawList) {
        let theme = &self.theme;
        list.set_layer(LAYER_DECOR);
        for d in &self.frame.dividers {
            list.rect(d.line.x, d.line.y, d.line.w, d.line.h, theme.chrome_highlight);
        }
        // Accent the edges of the focused pane when there are splits.
        if self.frame.panes.len() > 1 {
            if let Some(rect) = self.focused_pane_id().and_then(|id| {
                self.frame.panes.iter().find(|(p, _)| *p == id).map(|(_, r)| *r)
            }) {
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

    fn draw_pane(
        &mut self,
        list: &mut DrawList,
        id: PaneId,
        rect: Rect,
        focused: bool,
        hovered: &Option<Hit>,
        uploads: &mut Vec<Arc<ImageData>>,
    ) {
        let Some(pane) = self.panes.get(&id) else { return };
        // A pane opened with a profile may have its own colors and font.
        let theme = pane.theme.clone().unwrap_or_else(|| self.theme.clone());
        let font = pane.font;
        let s = self.scale;
        let m = self.fonts().metrics(font);
        let ui = self.fonts().metrics(FontSize::Ui);
        let (cw, ch) = (m.width, m.height);
        let pad = self.padding();
        let origin_x = rect.x + pad;
        let origin_y = rect.y + pad;
        let clip = rect.clip();

        let st = pane.state.lock();
        let term = &st.term;
        let grid = term.grid();
        let offset = grid.display_offset() as i32;
        let mode = *term.mode();
        let alt_screen = mode.contains(TermMode::ALT_SCREEN);
        let colors = term.colors();
        let selection = term.selection.as_ref().and_then(|s| s.to_range(term));
        let cols = term.columns();
        let rows = term.screen_lines();
        let grid_clip = [origin_x, origin_y, origin_x + cols as f32 * cw, origin_y + rows as f32 * ch];
        let row_map = blocks::visible_rows(term, &st.blocks, alt_screen);
        let row_of = |line: Line| row_map.iter().position(|r| *r == RowSource::Line(line));

        // Cursor visibility and blinking.
        let content = term.renderable_content();
        let cursor = content.cursor;
        drop(content);
        let blinking = term.cursor_style().blinking && self.config.cursor.blink;
        let idle = Instant::now() - self.blink_epoch;
        let limit = self.config.cursor.stop_blinking_after;
        let blink_visible = !blinking
            || !self.window_focused
            || (limit > 0.0 && idle.as_secs_f32() >= limit)
            || (idle.as_millis() / BLINK_MS as u128) % 2 == 0;
        let has_focus = focused && self.window_focused;
        let cursor_shape = if !has_focus && cursor.shape != CursorShape::Hidden {
            CursorShape::HollowBlock
        } else {
            cursor.shape
        };
        let show_cursor = cursor_shape != CursorShape::Hidden && (blink_visible || !has_focus);
        let block_cursor = show_cursor && cursor_shape == CursorShape::Block;

        let hover_link = self.hover_link.as_ref().filter(|(p, _)| *p == id).map(|(_, l)| l.clone());
        let mut placements: Vec<u64> = Vec::new();
        let mut extra_hits: Vec<(Rect, Hit)> = Vec::new();

        for (row, source) in row_map.iter().enumerate() {
            let y = origin_y + row as f32 * ch;
            let line = match *source {
                RowSource::Line(line) => line,
                RowSource::Collapsed { block, hidden, .. } => {
                    let r = Rect::new(origin_x, y, cols as f32 * cw, ch);
                    let hover = hovered.as_ref() == Some(&Hit::BlockToggle { pane: id, block });
                    let bg = if hover { theme.chrome_highlight } else { with_alpha(theme.chrome_highlight, 0.55) };
                    list.rect_clipped(r.x, r.y + 1.0, r.w, r.h - 2.0, bg, 4.0 * s, clip);
                    let text = format!("\u{f078}  {hidden} line{} hidden · click to expand", if hidden == 1 { "" } else { "s" });
                    draw_text(list, r.x + 8.0 * s, y + (ch - ui.height) / 2.0, &text, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, r.w);
                    extra_hits.push((r, Hit::BlockToggle { pane: id, block }));
                    continue;
                },
                RowSource::Empty => continue,
            };

            // Background runs are merged per row.
            let mut run: Option<(f32, f32, Color)> = None;
            let flush = |list: &mut DrawList, run: &mut Option<(f32, f32, Color)>| {
                if let Some((x0, x1, color)) = run.take() {
                    list.rect_clipped(x0, y, x1 - x0, ch, color, 0.0, clip);
                }
            };

            let row_cells = &grid[line];
            for col in 0..cols {
                let cell = &row_cells[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let point = Point::new(line, Column(col));
                let x = origin_x + col as f32 * cw;
                let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2.0 * cw } else { cw };

                let mut fg = resolve(cell.fg, colors, &theme);
                let mut bg = resolve(cell.bg, colors, &theme);
                let mut bg_default = cell.bg == AnsiColor::Named(NamedColor::Background);
                if cell.flags.contains(Flags::DIM) {
                    fg = dim(fg);
                }
                if cell.flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                    bg_default = false;
                }
                if selection.is_some_and(|sel| sel.contains(point)) {
                    bg = theme.selection_background;
                    fg = theme.selection_foreground;
                    bg_default = false;
                }
                if block_cursor && point == cursor.point {
                    bg = colors[NamedColor::Cursor].map(rgb_color).unwrap_or(theme.cursor);
                    fg = theme.cursor_text;
                    bg_default = false;
                }

                if bg_default {
                    flush(list, &mut run);
                } else {
                    match &mut run {
                        Some((_, x1, c)) if (*x1 - x).abs() < 0.5 && *c == bg => *x1 = x + width,
                        _ => {
                            flush(list, &mut run);
                            run = Some((x, x + width, bg));
                        },
                    }
                }

                // Inline images.
                if cell.extra.is_some() {
                    if let Some((pid, r, c)) = graphics::image_cell(cell) {
                        if !placements.contains(&pid) {
                            placements.push(pid);
                            if let Some(p) = st.images.placements.get(&pid) {
                                if let Some(data) = st.images.data.get(&p.image) {
                                    uploads.push(data.clone());
                                }
                                list.image(ImageCmd {
                                    id: p.image,
                                    rect: [x - c as f32 * cw, y - r as f32 * ch, p.width, p.height],
                                    uv: [0.0, 0.0, 1.0, 1.0],
                                    clip: grid_clip,
                                });
                            }
                        }
                        continue;
                    }
                }

                // Glyphs.
                if !cell.flags.contains(Flags::HIDDEN) && cell.c != ' ' && cell.c != '\t' && cell.c != '\0' {
                    let style = match (cell.flags.contains(Flags::BOLD), cell.flags.contains(Flags::ITALIC)) {
                        (true, true) => FontStyle::BoldItalic,
                        (true, false) => FontStyle::Bold,
                        (false, true) => FontStyle::Italic,
                        (false, false) => FontStyle::Regular,
                    };
                    // Block and box characters are rectangles; background runs are flushed after
                    // the cells they cover, so draw these one layer up or the background hides them.
                    list.set_layer(LAYER_DECOR);
                    let drawn = builtin_glyph(list, cell.c, x, y, cw, ch, fg, clip);
                    list.set_layer(LAYER_CONTENT);
                    if !drawn {
                        list.glyph(GlyphCmd { x, y: y + m.baseline, c: cell.c, style, size: font, color: fg, clip });
                    }
                    if let Some(extra) = cell.zerowidth() {
                        for &c in extra {
                            list.glyph(GlyphCmd { x, y: y + m.baseline, c, style, size: font, color: fg, clip });
                        }
                    }
                }

                // Underline, strikeout and hovered links (drawn above text).
                let link_hover = hover_link.as_ref().is_some_and(|l| l.cells.contains(&point));
                let flags = cell.flags;
                if flags.intersects(Flags::ALL_UNDERLINES) || flags.contains(Flags::STRIKEOUT) || link_hover {
                    list.set_layer(LAYER_DECOR);
                    let ucolor = cell.underline_color().map(|c| resolve(c, colors, &theme)).unwrap_or(fg);
                    let uy = y + m.underline_position;
                    let t = m.underline_thickness;
                    if link_hover {
                        list.rect_clipped(x, uy, width, t.max(1.0), theme.url, 0.0, clip);
                    } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
                        list.rect_clipped(x, uy, width, t, ucolor, 0.0, clip);
                        list.rect_clipped(x, uy + t + 1.0, width, t, ucolor, 0.0, clip);
                    } else if flags.intersects(Flags::UNDERCURL | Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
                        let seg = if flags.contains(Flags::DOTTED_UNDERLINE) { t.max(1.0) } else { (cw / 3.0).max(2.0) };
                        let mut sx = x;
                        let mut on = true;
                        let mut n = 0;
                        while sx < x + width {
                            let w = seg.min(x + width - sx);
                            if on {
                                let wave = if flags.contains(Flags::UNDERCURL) && n % 2 == 1 { -t } else { 0.0 };
                                list.rect_clipped(sx, uy + wave, w, t, ucolor, 0.0, clip);
                            }
                            on = !on || flags.contains(Flags::UNDERCURL);
                            sx += w;
                            n += 1;
                        }
                    } else if flags.contains(Flags::UNDERLINE) {
                        list.rect_clipped(x, uy, width, t, ucolor, 0.0, clip);
                    }
                    if flags.contains(Flags::STRIKEOUT) {
                        list.rect_clipped(x, y + m.strikeout_position, width, m.strikeout_thickness, fg, 0.0, clip);
                    }
                    list.set_layer(LAYER_CONTENT);
                }
            }
            flush(list, &mut run);
        }

        // Cursor shapes other than a filled block are drawn on top.
        if let (true, false, Some(row)) = (show_cursor, block_cursor, row_of(cursor.point.line)) {
            let x = origin_x + cursor.point.column.0 as f32 * cw;
            let y = origin_y + row as f32 * ch;
            let color = colors[NamedColor::Cursor].map(rgb_color).unwrap_or(theme.cursor);
            let wide = grid[cursor.point].flags.contains(Flags::WIDE_CHAR);
            let w = if wide { 2.0 * cw } else { cw };
            let t = (1.5 * s).round().max(1.0);
            list.set_layer(LAYER_DECOR);
            match cursor_shape {
                CursorShape::Beam => list.rect_clipped(x, y, t, ch, color, 0.0, clip),
                CursorShape::Underline => list.rect_clipped(x, y + ch - t, w, t, color, 0.0, clip),
                _ => {
                    list.rect_clipped(x, y, w, 1.0, color, 0.0, clip);
                    list.rect_clipped(x, y + ch - 1.0, w, 1.0, color, 0.0, clip);
                    list.rect_clipped(x, y, 1.0, ch, color, 0.0, clip);
                    list.rect_clipped(x + w - 1.0, y, 1.0, ch, color, 0.0, clip);
                },
            }
            list.set_layer(LAYER_CONTENT);
        }

        // Command blocks.
        if st.blocks.active && !alt_screen {
            let first_line = row_map.iter().find_map(|r| match r {
                RowSource::Line(l) | RowSource::Collapsed { line: l, .. } => Some(*l),
                RowSource::Empty => None,
            });
            let last_line = row_map.iter().rev().find_map(|r| match r {
                RowSource::Line(l) => Some(*l),
                RowSource::Collapsed { line, hidden, .. } => Some(*line + (*hidden as i32 - 1)),
                RowSource::Empty => None,
            });
            let spans = match (first_line, last_line) {
                (Some(a), Some(b)) => blocks::spans_in_range(term, &st.blocks, a, b),
                _ => Vec::new(),
            };
            let (mx, my) = self.mouse.pos;
            let mouse_row = ((my - origin_y) / ch).floor();
            let mouse_in_pane = self.mouse.inside && !self.show_shortcuts && !self.show_settings && rect.contains(mx, my) && mouse_row >= 0.0;
            let in_span = |r: &RowSource, span: &blocks::BlockSpan| match r {
                RowSource::Line(l) => *l >= span.prompt_start && *l <= span.end,
                RowSource::Collapsed { block, .. } => *block == span.id,
                RowSource::Empty => false,
            };
            list.set_layer(LAYER_DECOR);
            for span in &spans {
                let Some(block) = st.blocks.map.get(&span.id) else { continue };
                let Some(r0) = row_map.iter().position(|r| in_span(r, span)) else { continue };
                let r1 = row_map.iter().rposition(|r| in_span(r, span)).unwrap_or(r0);
                let y0 = origin_y + r0 as f32 * ch;
                let y1 = origin_y + (r1 + 1) as f32 * ch;
                let color = match block.state {
                    BlockState::Running => Some(theme.running),
                    BlockState::Done if block.exit_code.unwrap_or(0) == 0 => Some(theme.success),
                    BlockState::Done => Some(theme.error),
                    BlockState::Prompt => None,
                };
                if let Some(color) = color {
                    let gw = (3.0 * s).round();
                    let gx = rect.x + ((pad - gw) / 2.0).round().max(1.0);
                    list.rect_clipped(gx, y0 + 2.0 * s, gw, (y1 - y0 - 4.0 * s).max(gw), with_alpha(color, 0.8), gw / 2.0, clip);
                }
                // Hairline separator above each prompt, when the prompt's first line is visible.
                let prompt_row = row_of(span.prompt_start);
                if let Some(pr) = prompt_row {
                    if span.prompt_start > grid.topmost_line() && pr > 0 {
                        let sep_y = origin_y + pr as f32 * ch;
                        list.rect_clipped(origin_x, sep_y, cols as f32 * cw, 1.0, with_alpha(theme.foreground, 0.08), 0.0, clip);
                    }
                }

                // Hover pill: status, duration, copy and collapse buttons.
                let hovered_block = mouse_in_pane && (mouse_row as usize) >= r0 && (mouse_row as usize) <= r1;
                if hovered_block && block.state != BlockState::Prompt {
                    let status = match (block.state, block.exit_code) {
                        (BlockState::Running, _) => {
                            let elapsed = block.started.map(|t| t.elapsed()).unwrap_or_default();
                            format!("running {}", format_duration(elapsed))
                        },
                        (_, Some(0)) | (_, None) => {
                            let d = block.started.zip(block.finished).map(|(a, b)| b - a).unwrap_or_default();
                            format!("\u{f00c} {}", format_duration(d))
                        },
                        (_, Some(code)) => {
                            let d = block.started.zip(block.finished).map(|(a, b)| b - a).unwrap_or_default();
                            format!("\u{f00d} exit {code} · {}", format_duration(d))
                        },
                    };
                    let collapsible = block.state == BlockState::Done
                        && span.output_start.is_some_and(|o| o <= span.end);
                    let collapsed = st.blocks.collapsed.contains(&span.id);
                    let mut buttons = vec![('\u{f0c5}', Hit::BlockCopy { pane: id, block: span.id })];
                    if collapsible || collapsed {
                        let icon = if collapsed { '\u{f078}' } else { '\u{f077}' };
                        buttons.push((icon, Hit::BlockToggle { pane: id, block: span.id }));
                    }
                    let tw = text_width(&status, &ui);
                    let btn = (ui.height + 8.0 * s).round();
                    let pill_h = btn;
                    let pill_w = tw + btn * buttons.len() as f32 + 18.0 * s;
                    let py = (y0 + (ch - pill_h) / 2.0).max(rect.y + 2.0 * s);
                    let px = origin_x + cols as f32 * cw - pill_w;
                    list.set_layer(LAYER_OVERLAY);
                    list.rect_clipped(px, py, pill_w, pill_h, theme.chrome_highlight, pill_h / 2.0, clip);
                    let status_color = color.unwrap_or(theme.foreground);
                    draw_text(list, px + 10.0 * s, py + (pill_h - ui.height) / 2.0, &status, &ui, FontSize::Ui, FontStyle::Regular, status_color, clip, tw + 2.0);
                    let mut bx = px + pill_w - btn * buttons.len() as f32 - 4.0 * s;
                    for (icon, hit) in buttons {
                        let br = Rect::new(bx, py, btn, pill_h);
                        let is_hover = hovered.as_ref() == Some(&hit);
                        if is_hover {
                            list.rect_clipped(br.x + 2.0 * s, br.y + 2.0 * s, br.w - 4.0 * s, br.h - 4.0 * s, theme.chrome_background, (br.h - 4.0 * s) / 2.0, clip);
                        }
                        let icon_color = if is_hover { theme.accent } else { theme.foreground };
                        list.glyph(GlyphCmd {
                            x: (br.x + (br.w - 2.0 * ui.width) / 2.0).round(),
                            y: (br.y + (br.h - ui.height) / 2.0).round() + ui.baseline,
                            c: icon,
                            style: FontStyle::Regular,
                            size: FontSize::Ui,
                            color: icon_color,
                            clip,
                        });
                        extra_hits.push((br, hit));
                        bx += btn;
                    }
                    list.set_layer(LAYER_DECOR);
                }
            }
            list.set_layer(LAYER_CONTENT);
        }

        // Scrollback indicator.
        if offset > 0 {
            let text = format!("\u{f062} {offset} lines");
            let tw = text_width(&text, &ui);
            let h = ui.height + 8.0 * s;
            let x = rect.right() - tw - 24.0 * s;
            let y = rect.y + 8.0 * s;
            list.set_layer(LAYER_OVERLAY);
            list.rounded(x, y, tw + 16.0 * s, h, h / 2.0, with_alpha(theme.chrome_highlight, 0.9));
            draw_text(list, x + 8.0 * s, y + 4.0 * s, &text, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, clip, tw + 2.0);
            list.set_layer(LAYER_CONTENT);
        }
        drop(st);

        self.row_maps.insert(id, row_map);
        for (r, hit) in extra_hits {
            self.add_hit(r, hit);
        }
    }

    // ------------------------------------------------------------------ sidebar

    fn draw_sidebar(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        let Some(sb) = self.frame.sidebar else { return };
        let s = self.scale;
        let theme = self.theme.clone();
        let ui = self.fonts().metrics(FontSize::Ui);
        let clip = sb.clip();
        list.rect(sb.x, sb.y, 1.0, sb.h, theme.chrome_highlight);
        self.add_hit(Rect::new(sb.x - 3.0 * s, sb.y, 6.0 * s, sb.h), Hit::SidebarHandle);

        let busy = self.focused_pane().and_then(|p| p.foreground_program());

        // Header: folder name and path.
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
        let open_hover = hovered.as_ref() == Some(&Hit::SidebarOpenDir);
        if open_hover {
            list.rounded(open.x, open.y, open.w, open.h, 5.0 * s, theme.chrome_highlight);
        }
        let open_color = if open_hover { theme.accent } else { theme.chrome_dim };
        self.icon(list, open, '\u{f08e}', open_color, FontSize::Ui, clip);
        if self.sidebar.dir.is_some() {
            self.add_hit(open, Hit::SidebarOpenDir);
        }

        let icon_end = draw_text(list, hx, y, "\u{f07c}", &ui, FontSize::Ui, FontStyle::Regular, theme.accent, clip, head_w);
        draw_text(list, icon_end + 6.0 * s, y, &name, &ui, FontSize::Ui, FontStyle::Bold, theme.foreground, clip, open.x - icon_end - 12.0 * s);
        y += ui.height + 4.0 * s;
        if let Some(dir) = &self.sidebar.dir {
            let max_chars = (head_w / ui.width) as usize;
            let path = short_path(dir, max_chars);
            draw_text(list, hx, y, &path, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, head_w);
        }
        y += ui.height + 10.0 * s;
        list.rect(sb.x + 10.0 * s, y, sb.w - 20.0 * s, 1.0, theme.chrome_highlight);
        y += 6.0 * s;

        let footer_h = if busy.is_some() { ui.height + 14.0 * s } else { 0.0 };
        let list_top = y;
        let list_bottom = sb.bottom() - footer_h - 4.0 * s;
        let list_clip = [sb.x, list_top, sb.right(), list_bottom];
        let row_h = (ui.height + 9.0 * s).round();

        if let Some(err) = &self.sidebar.error {
            let msg = format!("\u{f071} {err}");
            draw_text(list, hx, y + row_h, &msg, &ui, FontSize::Ui, FontStyle::Regular, theme.error, clip, head_w);
        }

        let visible_rows = ((list_bottom - list_top) / row_h).floor().max(1.0) as usize;
        let max_scroll = self.sidebar.entries.len().saturating_sub(visible_rows) as f32;
        self.sidebar.scroll = self.sidebar.scroll.min(max_scroll).max(0.0);
        let first = self.sidebar.scroll as usize;
        let dir_color = theme.accent;
        let file_color = theme.palette[7];
        let entries: Vec<_> = self.sidebar.entries.iter().enumerate().skip(first).take(visible_rows + 1).map(|(i, e)| (i, e.clone())).collect();
        for (i, entry) in entries {
            let row_y = list_top + (i - first) as f32 * row_h;
            if row_y > list_bottom {
                break;
            }
            let r = Rect::new(sb.x + 6.0 * s, row_y, sb.w - 12.0 * s, row_h);
            let hover = hovered.as_ref() == Some(&Hit::SidebarRow(i));
            if hover {
                list.rect_clipped(r.x, r.y, r.w, r.h, theme.chrome_highlight, 5.0 * s, list_clip);
            }
            let (icon, icon_color) = sidebar::icon(&entry, dir_color, file_color);
            let hidden = entry.name.starts_with('.') && !entry.is_parent;
            let ty = r.y + ((r.h - ui.height) / 2.0).round();
            let ix = r.x + 8.0 * s;
            let icon_color = if hidden { mix(icon_color, theme.chrome_background, 0.35) } else { icon_color };
            list.glyph(GlyphCmd { x: ix, y: ty + ui.baseline, c: icon, style: FontStyle::Regular, size: FontSize::Ui, color: icon_color, clip: list_clip });
            let nx = ix + 2.0 * ui.width + 6.0 * s;
            let mut color = if entry.is_dir { theme.foreground } else { file_color };
            if hidden {
                color = mix(color, theme.chrome_background, 0.45);
            }
            let dir_busy = entry.is_dir && busy.is_some();
            if dir_busy {
                color = mix(color, theme.chrome_background, 0.4);
            }
            let style = match (entry.is_dir, entry.is_link) {
                (_, true) => FontStyle::Italic,
                (true, false) => FontStyle::Bold,
                _ => FontStyle::Regular,
            };
            let label = if entry.is_parent { "..".to_string() } else { entry.name.clone() };
            let label_clip = [sb.x, list_top.max(r.y), sb.right(), list_bottom.min(r.bottom())];
            draw_text(list, nx, ty, &label, &ui, FontSize::Ui, style, color, label_clip, r.right() - nx - 8.0 * s);
            let hit_rect = Rect::new(r.x, r.y.max(list_top), r.w, (r.bottom().min(list_bottom) - r.y.max(list_top)).max(0.0));
            self.add_hit(hit_rect, Hit::SidebarRow(i));
        }

        // Scrollbar.
        let total = self.sidebar.entries.len();
        if total > visible_rows {
            let track_h = list_bottom - list_top;
            let thumb_h = (track_h * visible_rows as f32 / total as f32).max(20.0 * s);
            let thumb_y = list_top + (track_h - thumb_h) * (self.sidebar.scroll / max_scroll.max(1.0));
            list.rounded(sb.right() - 5.0 * s, thumb_y, 3.0 * s, thumb_h, 1.5 * s, with_alpha(theme.chrome_dim, 0.6));
        }

        if let Some(prog) = busy {
            let fy = sb.bottom() - footer_h;
            list.rect(sb.x + 10.0 * s, fy, sb.w - 20.0 * s, 1.0, theme.chrome_highlight);
            let text = format!("\u{f111} {prog} running · folders locked");
            draw_text(list, hx, fy + 7.0 * s, &text, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, head_w);
        }
    }

    // ------------------------------------------------------------------ status bar

    fn draw_status(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        let s = self.scale;
        let theme = self.theme.clone();
        let ui = self.fonts().metrics(FontSize::Ui);
        let st = self.frame.status;
        let clip = st.clip();
        list.rect(st.x, st.y, st.w, 1.0, with_alpha(theme.chrome_highlight, 0.7));
        let y = st.y + ((st.h - ui.height) / 2.0).round();
        let mut x = st.x + 12.0 * s;

        let cwd = self.focused_pane().and_then(|p| p.cwd());
        let git = self.git_info.as_ref().filter(|(dir, _)| Some(dir) == cwd.as_ref()).map(|(_, g)| g.clone());
        if let Some(g) = git {
            let text = |list: &mut DrawList, x: f32, t: &str, color: Color, style: FontStyle| {
                draw_text(list, x, y, t, &ui, FontSize::Ui, style, color, clip, 400.0 * s)
            };
            x = text(list, x, "\u{e0a0}", theme.accent, FontStyle::Regular);
            x = text(list, x + 2.0 * s, &g.branch, theme.foreground, FontStyle::Bold);
            x += 8.0 * s;
            if g.ahead > 0 {
                x = text(list, x, &format!("↑{}", g.ahead), theme.foreground, FontStyle::Regular) + 6.0 * s;
            }
            if g.behind > 0 {
                x = text(list, x, &format!("↓{}", g.behind), theme.foreground, FontStyle::Regular) + 6.0 * s;
            }
            if g.is_clean() {
                text(list, x, "\u{f00c}", theme.success, FontStyle::Regular);
            } else {
                for (count, label, color) in [
                    (g.staged, "+", theme.success),
                    (g.modified, "~", theme.palette[3]),
                    (g.untracked, "?", theme.chrome_dim),
                    (g.conflicts, "!", theme.error),
                ] {
                    if count > 0 {
                        x = text(list, x, &format!("{label}{count}"), color, FontStyle::Regular) + 8.0 * s;
                    }
                }
            }
        }

        // Right side: the shortcuts button, grid size after a resize, then the working directory.
        let label = "\u{f11c}  Shortcuts";
        let bw = text_width(label, &ui) + 20.0 * s;
        let br = Rect::new(st.right() - bw - 6.0 * s, st.y + 3.0 * s, bw, st.h - 5.0 * s);
        let hover = hovered.as_ref() == Some(&Hit::ShortcutsToggle);
        let (bg, fg) = if self.show_shortcuts {
            (Some(with_alpha(theme.accent, 0.18)), theme.accent)
        } else if hover {
            (Some(theme.chrome_highlight), theme.foreground)
        } else {
            (None, theme.chrome_dim)
        };
        if let Some(bg) = bg {
            list.rounded(br.x, br.y, br.w, br.h, 5.0 * s, bg);
        }
        draw_text(list, br.x + 10.0 * s, y, label, &ui, FontSize::Ui, FontStyle::Regular, fg, clip, bw);
        self.add_hit(br, Hit::ShortcutsToggle);
        let mut right = br.x - 14.0 * s;
        // The active profile; opens the appearance panel, where profiles are switched.
        if !self.config.profile.is_empty() {
            let label = format!("\u{f007}  {}", self.config.profile);
            let pw = text_width(&label, &ui) + 20.0 * s;
            let pr = Rect::new(right + 8.0 * s - pw, br.y, pw, br.h);
            let hover = hovered.as_ref() == Some(&Hit::SettingsToggle);
            if self.show_settings || hover {
                let bg = if self.show_settings { with_alpha(theme.accent, 0.18) } else { theme.chrome_highlight };
                list.rounded(pr.x, pr.y, pr.w, pr.h, 5.0 * s, bg);
            }
            draw_text(list, pr.x + 10.0 * s, y, &label, &ui, FontSize::Ui, FontStyle::Regular, theme.accent, clip, pw);
            self.add_hit(pr, Hit::SettingsToggle);
            right = pr.x - 14.0 * s;
        }
        if let Some(path) = &cwd {
            let max_chars = ((st.w * 0.45) / ui.width) as usize;
            let text = short_path(path, max_chars);
            let w = text_width(&text, &ui);
            right -= w;
            draw_text(list, right, y, &text, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, w + 1.0);
            right -= 16.0 * s;
        }
        if self.resized_at.is_some() {
            if let Some(pane) = self.focused_pane() {
                let text = format!("{}×{}", pane.size.cols, pane.size.rows);
                let w = text_width(&text, &ui);
                right -= w;
                draw_text(list, right, y, &text, &ui, FontSize::Ui, FontStyle::Bold, theme.accent, clip, w + 1.0);
            }
        }
    }

    fn draw_settings(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        use crate::app::{Field, Slider, CURSOR_SHAPES};
        use crate::config::{rgb, ACCENTS, PRESETS};
        self.settings_rect = None;
        self.slider_tracks.clear();
        if !self.show_settings {
            return;
        }
        let s = self.scale;
        let theme = self.theme.clone();
        let ui = self.fonts().metrics(FontSize::Ui);
        let f = self.frame.clone();
        let pad = (18.0 * s).round();
        let width = (520.0 * s).min(f.width - 24.0 * s).round();
        let panel_x = (f.width - 12.0 * s - width).round();
        let top = (f.tabbar.bottom() + 8.0 * s).round();
        let inner_w = width - 2.0 * pad;
        let x0 = panel_x + pad;
        let label_w = (96.0 * s).round();
        let row_h = (ui.height + 18.0 * s).round();
        let radius = 12.0 * s;
        let is_hover = |h: &Hit| hovered.as_ref() == Some(h);
        let mut hits: Vec<(Rect, Hit)> = Vec::new();

        list.set_layer(LAYER_MODAL);
        // Background first with a placeholder height, patched once the content is laid out.
        let bg_start = list.layers[LAYER_MODAL].rects.len();
        for i in 1..=4 {
            let e = i as f32 * 3.0 * s;
            list.rounded(panel_x - e, top - e + 4.0 * s, width + 2.0 * e, 100.0, radius + e, [0.0, 0.0, 0.0, 0.07]);
        }
        list.rounded(panel_x - 1.0, top - 1.0, width + 2.0, 100.0, radius + 1.0, theme.chrome_highlight);
        list.rounded(panel_x, top, width, 100.0, radius, with_alpha(theme.chrome_background, 0.98));
        let bg_end = list.layers[LAYER_MODAL].rects.len();
        let clip = [panel_x, top, panel_x + width, f.status.y];

        // Title.
        let title_h = (ui.height + 28.0 * s).round();
        let ty = top + ((title_h - ui.height) / 2.0).round();
        let end = draw_text(list, x0, ty, "\u{f013}", &ui, FontSize::Ui, FontStyle::Regular, theme.accent, clip, 40.0 * s);
        draw_text(list, end + 8.0 * s, ty, "Appearance", &ui, FontSize::Ui, FontStyle::Bold, theme.foreground, clip, inner_w);
        let close_w = (ui.height + 10.0 * s).round();
        let close = Rect::new(panel_x + width - pad - close_w + 6.0 * s, top + (title_h - close_w) / 2.0, close_w, close_w);
        if is_hover(&Hit::SettingsClose) {
            list.rounded(close.x, close.y, close.w, close.h, 6.0 * s, theme.chrome_highlight);
        }
        self.icon(list, close, '\u{ea76}', if is_hover(&Hit::SettingsClose) { theme.foreground } else { theme.chrome_dim }, FontSize::Ui, clip);
        hits.push((close, Hit::SettingsClose));
        list.rect(panel_x + pad * 0.5, top + title_h - 1.0, width - pad, 1.0, theme.chrome_highlight);
        // Everything below the title scrolls when the panel is taller than the window.
        let body_top = top + title_h;
        let max_h = (f.status.y - 10.0 * s - top).max(title_h + 60.0 * s);
        let clip = [panel_x, body_top, panel_x + width, top + max_h];
        list.set_clip(clip);
        let scroll = self.settings_scroll;
        let mut y = body_top + 12.0 * s - scroll;

        let label = |list: &mut DrawList, y: f32, h: f32, text: &str| {
            draw_text(list, x0, y + ((h - ui.height) / 2.0).round(), text, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, label_w);
        };

        // Chips used by the profile, font and cursor rows.
        let chip = |list: &mut DrawList, hits: &mut Vec<(Rect, Hit)>, x: f32, y: f32, text: &str, active: bool, hit: Hit| -> f32 {
            let w = text_width(text, &ui) + 20.0 * s;
            let h = (ui.height + 10.0 * s).round();
            let r = Rect::new(x, y, w, h);
            let bg = if active {
                with_alpha(theme.accent, 0.2)
            } else if hovered.as_ref() == Some(&hit) {
                theme.chrome_highlight
            } else {
                with_alpha(theme.chrome_highlight, 0.55)
            };
            list.rounded(r.x, r.y, r.w, r.h, 6.0 * s, bg);
            let color = if active { theme.accent } else { theme.foreground };
            draw_text(list, x + 10.0 * s, y + 5.0 * s, text, &ui, FontSize::Ui, FontStyle::Regular, color, clip, w);
            hits.push((r, hit));
            w
        };

        // Switches.
        let switch = |list: &mut DrawList, hits: &mut Vec<(Rect, Hit)>, y: f32, on: bool, hit: Hit| {
            let (w, h) = ((34.0 * s).round(), (18.0 * s).round());
            let r = Rect::new(x0 + label_w, y + (row_h - h) / 2.0, w, h);
            list.rounded(r.x, r.y, r.w, r.h, h / 2.0, if on { theme.accent } else { theme.chrome_highlight });
            let knob = h - 4.0 * s;
            let kx = if on { r.right() - knob - 2.0 * s } else { r.x + 2.0 * s };
            list.rounded(kx, r.y + 2.0 * s, knob, knob, knob / 2.0, if on { theme.chrome_background } else { theme.chrome_dim });
            hits.push((Rect::new(r.x - 4.0 * s, y, w + 8.0 * s, row_h), hit));
        };
        // Profiles. Everything below is saved into the active one.
        draw_text(list, x0, y, "Profile", &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, inner_w);
        y += ui.height + 8.0 * s;
        let chip_h2 = (ui.height + 10.0 * s).round();
        let mut cx = x0;
        let names: Vec<String> = std::iter::once("Default".to_string()).chain(self.config.profile_names.iter().cloned()).collect();
        for (i, name) in names.iter().enumerate() {
            let w = text_width(name, &ui) + 20.0 * s;
            if cx > x0 && cx + w > x0 + inner_w {
                cx = x0;
                y += chip_h2 + 6.0 * s;
            }
            let active = if i == 0 { self.config.profile.is_empty() } else { *name == self.config.profile };
            cx += chip(list, &mut hits, cx, y, name, active, Hit::SettingsProfile(i)) + 6.0 * s;
        }
        let new_label = "+ New";
        if cx > x0 && cx + text_width(new_label, &ui) + 20.0 * s > x0 + inner_w {
            cx = x0;
            y += chip_h2 + 6.0 * s;
        }
        chip(list, &mut hits, cx, y, new_label, false, Hit::SettingsNewProfile);
        y += chip_h2 + 8.0 * s;

        // Single-line text fields; the one being edited shows a cursor and scrolls to keep it
        // in view.
        let editing = self.editing.clone();
        let mut origins: Vec<(Field, f32)> = Vec::new();
        let field_h = chip_h2;
        let mut text_field = |list: &mut DrawList, hits: &mut Vec<(Rect, Hit)>, r: Rect, field: Field, value: &str, placeholder: &str| {
            let edit = editing.as_ref().filter(|e| e.field == field);
            let hit = Hit::SettingsField(field);
            let outline = if edit.is_some() {
                theme.accent
            } else if hovered.as_ref() == Some(&hit) {
                theme.chrome_dim
            } else {
                theme.chrome_highlight
            };
            list.rounded(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 7.0 * s, outline);
            list.rounded(r.x, r.y, r.w, r.h, 6.0 * s, theme.background);
            let tx = r.x + 10.0 * s;
            let avail = r.w - 20.0 * s;
            let ty = r.y + ((r.h - ui.height) / 2.0).round();
            let fclip = [tx.max(clip[0]), r.y.max(clip[1]), (r.right() - 6.0 * s).min(clip[2]), r.bottom().min(clip[3])];
            match edit {
                Some(e) => {
                    let caret = text_width(&e.text[..e.cursor], &ui);
                    let x = tx - (caret - avail + 2.0 * s).max(0.0);
                    draw_text(list, x, ty, &e.text, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, fclip, text_width(&e.text, &ui) + 1.0);
                    list.rect((x + caret).round(), ty - 1.0 * s, (1.5 * s).round().max(1.0), ui.height + 2.0 * s, theme.accent);
                    origins.push((field, x));
                },
                None if value.is_empty() => {
                    draw_text(list, tx, ty, placeholder, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, fclip, avail);
                    origins.push((field, tx));
                },
                None => {
                    draw_text(list, tx, ty, value, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, fclip, avail);
                    origins.push((field, tx));
                },
            }
            hits.push((r, hit));
        };

        // The active profile's name, and deleting it.
        let in_profile = !self.config.profile.is_empty();
        if in_profile {
            label(list, y, row_h, "Name");
            let confirm = self.confirm_delete;
            let del_text = if confirm { "Click again to delete" } else { "\u{f1f8}  Delete" };
            let del_w = text_width(del_text, &ui) + 20.0 * s;
            let del = Rect::new(x0 + inner_w - del_w, y + ((row_h - field_h) / 2.0).round(), del_w, field_h);
            let del_hover = hovered.as_ref() == Some(&Hit::SettingsDeleteProfile);
            let bg = if confirm {
                theme.error
            } else if del_hover {
                with_alpha(theme.error, 0.18)
            } else {
                with_alpha(theme.chrome_highlight, 0.55)
            };
            list.rounded(del.x, del.y, del.w, del.h, 6.0 * s, bg);
            let fg = if confirm { theme.chrome_background } else if del_hover { theme.error } else { theme.foreground };
            draw_text(list, del.x + 10.0 * s, del.y + 5.0 * s, del_text, &ui, FontSize::Ui, FontStyle::Regular, fg, clip, del_w);
            hits.push((del, Hit::SettingsDeleteProfile));
            let r = Rect::new(x0 + label_w, del.y, del.x - 8.0 * s - x0 - label_w, field_h);
            text_field(list, &mut hits, r, Field::ProfileName, &self.config.profile, "");
            y += row_h;
        }

        // Settings that are not about looks, also kept per profile.
        label(list, y, row_h, "Shell");
        let shell_placeholder = format!("{} (default)", self.shell());
        let r = Rect::new(x0 + label_w, y + ((row_h - field_h) / 2.0).round(), inner_w - label_w, field_h);
        text_field(list, &mut hits, r, Field::Shell, self.config.shell.program.as_deref().unwrap_or(""), &shell_placeholder);
        y += row_h;
        label(list, y, row_h, "Folders");
        switch(list, &mut hits, y, self.config.sidebar.visible, Hit::SettingsFolderPanel);
        y += row_h + 6.0 * s;
        list.rect(panel_x + pad * 0.5, y, width - pad, 1.0, theme.chrome_highlight);
        y += 14.0 * s;
        self.field_origins = origins;

        // Theme presets: two columns of swatch chips drawn in each theme's own colors.
        draw_text(list, x0, y, "Theme", &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, inner_w);
        y += ui.height + 8.0 * s;
        let gap = 8.0 * s;
        let columns = 3;
        let chip_w = ((inner_w - gap * (columns - 1) as f32) / columns as f32).floor();
        let chip_h = (ui.height + 20.0 * s).round();
        for (i, preset) in PRESETS.iter().enumerate() {
            let cx = x0 + (i % columns) as f32 * (chip_w + gap);
            let cy = y + (i / columns) as f32 * (chip_h + gap);
            let r = Rect::new(cx, cy, chip_w, chip_h);
            let hex = |v: &str| u32::from_str_radix(v.trim_start_matches('#'), 16).map(rgb).unwrap_or(theme.background);
            let active = preset.matches(&self.config.colors);
            let hover = is_hover(&Hit::SettingsTheme(i));
            let outline = if hover { theme.chrome_dim } else { theme.chrome_highlight };
            list.rounded(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 7.0 * s, outline);
            list.rounded(r.x, r.y, r.w, r.h, 6.0 * s, hex(preset.ui[0]));
            let text_y = r.y + ((r.h - ui.height) / 2.0).round();
            let mut tx = r.x + 10.0 * s;
            if active {
                tx = draw_text(list, tx, text_y, "\u{f00c}", &ui, FontSize::Ui, FontStyle::Regular, hex(preset.ui[7]), clip, 30.0 * s) + 6.0 * s;
            }
            let dot = (8.0 * s).round();
            let dot = (dot * 0.8).round();
            // The active theme shows a check mark instead of its color dots, to leave room for the name.
            let dots_w = if active { 0.0 } else { 3.0 * (dot + 4.0 * s) };
            draw_text(list, tx, text_y, preset.name, &ui, FontSize::Ui, FontStyle::Regular, hex(preset.ui[1]), clip, r.right() - tx - dots_w - 8.0 * s);
            for (k, idx) in [1usize, 2, 4].iter().enumerate().filter(|_| !active) {
                let dx = r.right() - 10.0 * s - (3 - k) as f32 * (dot + 4.0 * s) + 4.0 * s;
                list.rounded(dx, r.y + (r.h - dot) / 2.0, dot, dot, dot / 2.0, hex(preset.palette[*idx]));
            }
            hits.push((r, Hit::SettingsTheme(i)));
        }
        y += PRESETS.len().div_ceil(columns) as f32 * (chip_h + gap) + 8.0 * s;

        // Accent color, on top of the theme.
        draw_text(list, x0, y, "Accent", &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, inner_w);
        y += ui.height + 10.0 * s;
        let sw = (22.0 * s).round();
        for (i, hex) in ACCENTS.iter().enumerate() {
            let color = u32::from_str_radix(hex.trim_start_matches('#'), 16).map(rgb).unwrap_or(theme.accent);
            let r = Rect::new(x0 + i as f32 * (sw + 10.0 * s), y, sw, sw);
            let active = self.config.colors.accent.eq_ignore_ascii_case(hex);
            if active || is_hover(&Hit::SettingsAccent(i)) {
                let ring = if active { theme.foreground } else { theme.chrome_dim };
                list.rounded(r.x - 3.0 * s, r.y - 3.0 * s, sw + 6.0 * s, sw + 6.0 * s, sw / 2.0 + 3.0 * s, ring);
                list.rounded(r.x - 1.5 * s, r.y - 1.5 * s, sw + 3.0 * s, sw + 3.0 * s, sw / 2.0 + 1.5 * s, theme.chrome_background);
            }
            list.rounded(r.x, r.y, sw, sw, sw / 2.0, color);
            hits.push((Rect::new(r.x - 4.0 * s, r.y - 4.0 * s, sw + 8.0 * s, sw + 8.0 * s), Hit::SettingsAccent(i)));
        }
        y += sw + 16.0 * s;

        // Font family, wrapping onto more lines as needed.
        draw_text(list, x0, y, "Font", &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, inner_w);
        y += ui.height + 8.0 * s;
        let chip_h2 = (ui.height + 10.0 * s).round();
        let mut cx = x0;
        let choices = self.font_choices.clone();
        for (i, family) in choices.iter().enumerate() {
            let name = family.replace(" Nerd Font", " NF");
            let w = text_width(&name, &ui) + 20.0 * s;
            if cx > x0 && cx + w > x0 + inner_w {
                cx = x0;
                y += chip_h2 + 6.0 * s;
            }
            let active = *family == self.config.font.family;
            cx += chip(list, &mut hits, cx, y, &name, active, Hit::SettingsFont(i)) + 6.0 * s;
        }
        y += chip_h2 + 14.0 * s;

        // Sliders.
        let sliders = [
            (Slider::FontSize, "Font size", self.font_size, format!("{:.1} pt", self.font_size)),
            (Slider::Opacity, "Opacity", self.config.window.opacity, format!("{:.0}%", self.config.window.opacity * 100.0)),
            (Slider::Padding, "Padding", self.config.window.padding, format!("{:.0} px", self.config.window.padding)),
        ];
        let value_w = text_width("00.0 pt", &ui) + 8.0 * s;
        for (slider, name, value, text) in sliders {
            label(list, y, row_h, name);
            let (min, max, _) = slider.range();
            let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
            let track = Rect::new(x0 + label_w, y + row_h / 2.0 - 2.0 * s, inner_w - label_w - value_w - 12.0 * s, (4.0 * s).round());
            list.rounded(track.x, track.y, track.w, track.h, track.h / 2.0, theme.chrome_highlight);
            list.rounded(track.x, track.y, track.w * t, track.h, track.h / 2.0, theme.accent);
            let knob = (14.0 * s).round();
            let kx = track.x + track.w * t - knob / 2.0;
            let knob_color = if is_hover(&Hit::SettingsSlider(slider)) { theme.accent } else { theme.foreground };
            list.rounded(kx, y + (row_h - knob) / 2.0, knob, knob, knob / 2.0, knob_color);
            draw_text(list, track.right() + 12.0 * s, y + ((row_h - ui.height) / 2.0).round(), &text, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, clip, value_w);
            self.slider_tracks.push((slider, track));
            hits.push((Rect::new(track.x - knob / 2.0, y, track.w + knob, row_h), Hit::SettingsSlider(slider)));
            y += row_h;
        }

        label(list, y, row_h, "Blur");
        switch(list, &mut hits, y, self.config.window.blur, Hit::SettingsBlur);
        y += row_h;

        label(list, y, row_h, "Cursor");
        let mut cx = x0 + label_w;
        let cy = y + ((row_h - chip_h2) / 2.0).round();
        for (i, (key, name)) in CURSOR_SHAPES.iter().enumerate() {
            let active = self.config.cursor.shape == *key;
            cx += chip(list, &mut hits, cx, cy, name, active, Hit::SettingsCursor(i)) + 6.0 * s;
        }
        y += row_h;
        label(list, y, row_h, "Blink");
        switch(list, &mut hits, y, self.config.cursor.blink, Hit::SettingsBlink);
        y += row_h + 6.0 * s;

        // Footer.
        list.rect(panel_x + pad * 0.5, y, width - pad, 1.0, theme.chrome_highlight);
        y += 10.0 * s;
        chip(list, &mut hits, x0, y, "Reset to defaults", false, Hit::SettingsReset);
        let note = if self.config.profile.is_empty() {
            "Saved to config.toml".to_string()
        } else {
            format!("Saved to profile \u{201c}{}\u{201d}", self.config.profile)
        };
        let nw = text_width(&note, &ui);
        draw_text(list, x0 + inner_w - nw, y + 5.0 * s, &note, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, nw + 1.0);
        y += chip_h2 + pad * 0.8;

        // Patch the background height now that the content is laid out.
        let full = y + scroll - top;
        let height = full.min(max_h).round();
        let max_scroll = (full - height).max(0.0);
        self.settings_scroll = self.settings_scroll.min(max_scroll);
        list.set_clip(crate::draw::NO_CLIP);
        if max_scroll > 0.0 && scroll < max_scroll {
            let text = "\u{f063} scroll for more";
            let w = text_width(text, &ui);
            let by = top + height - ui.height - 8.0 * s;
            list.rounded(panel_x + width - pad - w - 8.0 * s, by - 4.0 * s, w + 16.0 * s, ui.height + 8.0 * s, 6.0 * s, theme.chrome_highlight);
            draw_text(list, panel_x + width - pad - w, by, text, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, crate::draw::NO_CLIP, w + 1.0);
        }
        for (n, rect) in list.layers[LAYER_MODAL].rects[bg_start..bg_end].iter_mut().enumerate() {
            let grow = if n < 4 { 2.0 * (n + 1) as f32 * 3.0 * s } else if n == 4 { 2.0 } else { 0.0 };
            rect.rect[3] = height + grow;
        }
        let panel = Rect::new(panel_x, top, width, height);
        self.settings_rect = Some(panel);
        self.add_hit(panel, Hit::SettingsPanel);
        // Only the visible part of scrolled controls is clickable.
        let visible_bottom = top + height;
        for (r, hit) in hits {
            let (y0, y1) = if hit == Hit::SettingsClose { (r.y, r.bottom()) } else { (r.y.max(body_top), r.bottom().min(visible_bottom)) };
            if y1 > y0 {
                self.add_hit(Rect::new(r.x, y0, r.w, y1 - y0), hit);
            }
        }
        list.set_layer(LAYER_CONTENT);
    }

    fn draw_shortcuts(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        self.shortcuts_rect = None;
        if !self.show_shortcuts {
            return;
        }
        use crate::shortcuts::{Section, SECTIONS};
        let s = self.scale;
        let theme = self.theme.clone();
        let ui = self.fonts().metrics(FontSize::Ui);
        let f = self.frame.clone();
        let pad = (20.0 * s).round();
        let row_h = (ui.height + 9.0 * s).round();
        let head_h = (ui.height + 14.0 * s).round();
        let section_gap = (8.0 * s).round();
        let title_h = (ui.height + 30.0 * s).round();
        let pill_pad = (7.0 * s).round();
        let key_gap = 14.0 * s;
        let col_gap = 36.0 * s;

        // (key column width, description width, height) of a column of sections.
        let measure = |secs: &[Section]| {
            let mut key_w: f32 = 0.0;
            let mut desc_w: f32 = 0.0;
            let mut title_w: f32 = 0.0;
            let mut h = 0.0;
            for sec in secs {
                title_w = title_w.max(text_width(sec.title, &ui));
                for (key, desc) in sec.items {
                    key_w = key_w.max(text_width(key, &ui) + 2.0 * pill_pad);
                    desc_w = desc_w.max(text_width(desc, &ui));
                }
                h += head_h + sec.items.len() as f32 * row_h + section_gap;
            }
            desc_w = desc_w.max(title_w - key_w - key_gap);
            (key_w, desc_w, h)
        };
        let half = SECTIONS.len().div_ceil(2);
        let two: Vec<&[Section]> = vec![&SECTIONS[..half], &SECTIONS[half..]];
        let width_of = |cols: &[&[Section]]| {
            let inner: f32 = cols.iter().map(|c| { let (k, d, _) = measure(c); k + key_gap + d }).sum();
            2.0 * pad + inner + col_gap * (cols.len() as f32 - 1.0)
        };
        let avail_w = f.width - 24.0 * s;
        let columns: Vec<&[Section]> = if width_of(&two) <= avail_w { two } else { vec![SECTIONS] };
        let metrics: Vec<(f32, f32, f32)> = columns.iter().map(|c| measure(c)).collect();
        let content_h = metrics.iter().map(|m| m.2).fold(0.0, f32::max);
        let panel_w = width_of(&columns).min(avail_w);
        let full_h = title_h + content_h + pad * 0.5;
        let bottom = f.status.y - 10.0 * s;
        let top_limit = f.tabbar.bottom() + 10.0 * s;
        let panel_h = full_h.min(bottom - top_limit).max(title_h);
        let panel = Rect::new((f.width - 12.0 * s - panel_w).round(), (bottom - panel_h).round(), panel_w.round(), panel_h.round());
        let max_scroll = (full_h - panel_h).max(0.0);
        self.shortcuts_scroll = self.shortcuts_scroll.min(max_scroll);
        let scroll = self.shortcuts_scroll;
        self.shortcuts_rect = Some(panel);

        list.set_layer(LAYER_MODAL);
        let radius = 12.0 * s;
        for i in 1..=4 {
            let e = i as f32 * 3.0 * s;
            list.rounded(panel.x - e, panel.y - e + 4.0 * s, panel.w + 2.0 * e, panel.h + 2.0 * e, radius + e, [0.0, 0.0, 0.0, 0.07]);
        }
        list.rounded(panel.x - 1.0, panel.y - 1.0, panel.w + 2.0, panel.h + 2.0, radius + 1.0, theme.chrome_highlight);
        list.rounded(panel.x, panel.y, panel.w, panel.h, radius, with_alpha(theme.chrome_background, 0.98));
        let clip = panel.clip();

        // Title row with a close button.
        let ty = panel.y + ((title_h - ui.height) / 2.0).round();
        let end = draw_text(list, panel.x + pad, ty, "\u{f11c}", &ui, FontSize::Ui, FontStyle::Regular, theme.accent, clip, 40.0 * s);
        draw_text(list, end + 8.0 * s, ty, "Keyboard shortcuts", &ui, FontSize::Ui, FontStyle::Bold, theme.foreground, clip, panel.w);
        let close_w = (ui.height + 10.0 * s).round();
        let close = Rect::new(panel.right() - pad - close_w + 6.0 * s, panel.y + (title_h - close_w) / 2.0, close_w, close_w);
        let close_hover = hovered.as_ref() == Some(&Hit::ShortcutsClose);
        if close_hover {
            list.rounded(close.x, close.y, close.w, close.h, 6.0 * s, theme.chrome_highlight);
        }
        self.icon(list, close, '\u{ea76}', if close_hover { theme.foreground } else { theme.chrome_dim }, FontSize::Ui, clip);
        let hint = "Esc to close";
        let hint_w = text_width(hint, &ui);
        draw_text(list, close.x - 12.0 * s - hint_w, ty, hint, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, hint_w + 1.0);
        list.rect(panel.x + pad * 0.5, panel.y + title_h - 1.0, panel.w - pad, 1.0, theme.chrome_highlight);

        // Sections.
        let body = [panel.x, panel.y + title_h, panel.right(), panel.bottom() - 4.0 * s];
        let mut x = panel.x + pad;
        for (col, &(key_w, desc_w, _)) in columns.iter().zip(&metrics) {
            let mut y = panel.y + title_h + 6.0 * s - scroll;
            for sec in col.iter() {
                draw_text(list, x, y + head_h - ui.height - 4.0 * s, sec.title, &ui, FontSize::Ui, FontStyle::Bold, theme.accent, body, key_w + key_gap + desc_w);
                y += head_h;
                for (key, desc) in sec.items {
                    let pill_h = (ui.height + 6.0 * s).round();
                    let py = (y + (row_h - pill_h) / 2.0).round();
                    let kw = text_width(key, &ui);
                    list.rect_clipped(x, py, kw + 2.0 * pill_pad, pill_h, theme.chrome_highlight, 5.0 * s, body);
                    draw_text(list, x + pill_pad, py + 3.0 * s, key, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, body, kw + 1.0);
                    let dy = y + ((row_h - ui.height) / 2.0).round();
                    draw_text(list, x + key_w + key_gap, dy, desc, &ui, FontSize::Ui, FontStyle::Regular, theme.palette[7], body, desc_w + 1.0);
                    y += row_h;
                }
                y += section_gap;
            }
            x += key_w + key_gap + desc_w + col_gap;
        }
        if max_scroll > 0.0 && scroll < max_scroll {
            let text = "\u{f063} scroll for more";
            let w = text_width(text, &ui);
            draw_text(list, panel.right() - pad - w, panel.bottom() - ui.height - 8.0 * s, text, &ui, FontSize::Ui, FontStyle::Regular, theme.chrome_dim, clip, w + 1.0);
        }

        self.add_hit(panel, Hit::ShortcutsPanel);
        self.add_hit(close, Hit::ShortcutsClose);
        list.set_layer(LAYER_CONTENT);
    }

    /// Dragging a folder-panel entry: a label under the pointer and the drop target outlined.
    fn draw_entry_drag(&mut self, list: &mut DrawList) {
        use crate::app::DropAction;
        let Some(drag) = self.entry_drag().cloned() else { return };
        let action = self.entry_drop_action();
        let s = self.scale;
        let theme = self.theme.clone();
        let ui = self.fonts().metrics(FontSize::Ui);
        let (mx, my) = self.mouse.pos;
        list.set_layer(LAYER_MODAL);

        if let (Some((_, rect)), Some(action)) = (self.pane_at(mx, my), action) {
            let ok = action != DropAction::NotText;
            let color = if ok { theme.accent } else { theme.error };
            let r = Rect::new(rect.x + 4.0 * s, rect.y + 4.0 * s, rect.w - 8.0 * s, rect.h - 8.0 * s);
            list.rounded(r.x, r.y, r.w, r.h, 10.0 * s, with_alpha(color, 0.07));
            let t = (1.5 * s).round().max(1.0);
            list.rounded(r.x, r.y, r.w, t, t / 2.0, with_alpha(color, 0.7));
            list.rounded(r.x, r.bottom() - t, r.w, t, t / 2.0, with_alpha(color, 0.7));
            list.rounded(r.x, r.y, t, r.h, t / 2.0, with_alpha(color, 0.7));
            list.rounded(r.right() - t, r.y, t, r.h, t / 2.0, with_alpha(color, 0.7));
            let hint = match &action {
                DropAction::Edit(editor) => {
                    let program = editor.split_whitespace().next().unwrap_or(editor);
                    let program = program.rsplit('/').next().unwrap_or(program);
                    format!("\u{f044}  Open in {program}")
                },
                DropAction::Cd => "\u{f07c}  Go to folder".to_string(),
                DropAction::NotText => "\u{f05e}  Not a text file".to_string(),
            };
            let w = text_width(&hint, &ui) + 28.0 * s;
            let h = ui.height + 16.0 * s;
            let hx = (r.x + (r.w - w) / 2.0).round();
            let hy = (r.bottom() - h - 18.0 * s).round();
            list.rounded(hx, hy, w, h, h / 2.0, theme.chrome_highlight);
            draw_text(list, hx + 14.0 * s, hy + 8.0 * s, &hint, &ui, FontSize::Ui, FontStyle::Regular, color, crate::draw::NO_CLIP, w);
        }

        // The dragged entry follows the pointer.
        let (icon, icon_color) = sidebar::icon(&drag.entry, theme.accent, theme.palette[7]);
        let label = format!("{icon}  {}", drag.entry.name);
        let w = (text_width(&label, &ui) + 24.0 * s).min(320.0 * s);
        let h = ui.height + 12.0 * s;
        let x = (mx + 14.0 * s).round();
        let y = (my + 12.0 * s).round();
        list.rounded(x, y, w, h, 7.0 * s, with_alpha(theme.chrome_background, 0.96));
        list.glyph(GlyphCmd { x: x + 12.0 * s, y: y + 6.0 * s + ui.baseline, c: icon, style: FontStyle::Regular, size: FontSize::Ui, color: icon_color, clip: crate::draw::NO_CLIP });
        let name_x = x + 12.0 * s + 2.0 * ui.width + 8.0 * s;
        draw_text(list, name_x, y + 6.0 * s, &drag.entry.name, &ui, FontSize::Ui, FontStyle::Regular, theme.foreground, crate::draw::NO_CLIP, x + w - name_x - 10.0 * s);
        list.set_layer(LAYER_CONTENT);
    }

    fn draw_toast(&mut self, list: &mut DrawList) {
        let Some(toast) = &self.toast else { return };
        let s = self.scale;
        let ui = self.fonts().metrics(FontSize::Ui);
        let text = toast.text.clone();
        let w = text_width(&text, &ui) + 28.0 * s;
        let h = ui.height + 16.0 * s;
        let c = self.frame.content;
        // Beside the appearance panel rather than under it, where its own messages would hide.
        let right = match self.settings_rect.filter(|_| self.show_settings) {
            Some(panel) if panel.x - 12.0 * s - c.x >= w => panel.x - 12.0 * s,
            _ => c.right(),
        };
        let x = (c.x + (right - c.x - w) / 2.0).round();
        let y = (c.bottom() - h - 18.0 * s).round();
        list.set_layer(LAYER_OVERLAY);
        list.rounded(x, y, w, h, 8.0 * s, self.theme.chrome_highlight);
        draw_text(list, x + 14.0 * s, y + 8.0 * s, &text, &ui, FontSize::Ui, FontStyle::Regular, self.theme.foreground, crate::draw::NO_CLIP, w);
        list.set_layer(LAYER_CONTENT);
    }
}

// ---------------------------------------------------------------------- box drawing

/// Arms (up, right, down, left) for U+2500..U+254B: 0 none, 1 light, 2 heavy. 255 = not handled.
const BOX: [[u8; 4]; 76] = [
    [0, 1, 0, 1], [0, 2, 0, 2], [1, 0, 1, 0], [2, 0, 2, 0],
    [255; 4], [255; 4], [255; 4], [255; 4], [255; 4], [255; 4], [255; 4], [255; 4],
    [0, 1, 1, 0], [0, 2, 1, 0], [0, 1, 2, 0], [0, 2, 2, 0],
    [0, 0, 1, 1], [0, 0, 1, 2], [0, 0, 2, 1], [0, 0, 2, 2],
    [1, 1, 0, 0], [1, 2, 0, 0], [2, 1, 0, 0], [2, 2, 0, 0],
    [1, 0, 0, 1], [1, 0, 0, 2], [2, 0, 0, 1], [2, 0, 0, 2],
    [1, 1, 1, 0], [1, 2, 1, 0], [2, 1, 1, 0], [1, 1, 2, 0], [2, 1, 2, 0], [2, 2, 1, 0], [1, 2, 2, 0], [2, 2, 2, 0],
    [1, 0, 1, 1], [1, 0, 1, 2], [2, 0, 1, 1], [1, 0, 2, 1], [2, 0, 2, 1], [2, 0, 1, 2], [1, 0, 2, 2], [2, 0, 2, 2],
    [0, 1, 1, 1], [0, 1, 1, 2], [0, 2, 1, 1], [0, 2, 1, 2], [0, 1, 2, 1], [0, 1, 2, 2], [0, 2, 2, 1], [0, 2, 2, 2],
    [1, 1, 0, 1], [1, 1, 0, 2], [1, 2, 0, 1], [1, 2, 0, 2], [2, 1, 0, 1], [2, 1, 0, 2], [2, 2, 0, 1], [2, 2, 0, 2],
    [1, 1, 1, 1], [1, 1, 1, 2], [1, 2, 1, 1], [1, 2, 1, 2], [2, 1, 1, 1], [1, 1, 2, 1], [2, 1, 2, 1],
    [2, 1, 1, 2], [2, 2, 1, 1], [1, 1, 2, 2], [1, 2, 2, 1], [2, 2, 1, 2], [1, 2, 2, 2], [2, 1, 2, 2], [2, 2, 2, 1],
    [2, 2, 2, 2],
];

/// Arms for U+2574..U+257F.
const BOX_HALF: [[u8; 4]; 12] = [
    [0, 0, 0, 1], [1, 0, 0, 0], [0, 1, 0, 0], [0, 0, 1, 0],
    [0, 0, 0, 2], [2, 0, 0, 0], [0, 2, 0, 0], [0, 0, 2, 0],
    [0, 2, 0, 1], [1, 0, 2, 0], [0, 1, 0, 2], [2, 0, 1, 0],
];

/// Draw box-drawing and block characters as pixel-exact rectangles so they always connect.
#[allow(clippy::too_many_arguments)]
fn builtin_glyph(list: &mut DrawList, c: char, x: f32, y: f32, cw: f32, ch: f32, color: Color, clip: Clip) -> bool {
    let cp = c as u32;
    let arms = match cp {
        0x2500..=0x254b => BOX[(cp - 0x2500) as usize],
        0x2574..=0x257f => BOX_HALF[(cp - 0x2574) as usize],
        0x2580..=0x259f => return block_element(list, cp, x, y, cw, ch, color, clip),
        _ => return false,
    };
    if arms[0] == 255 {
        return false;
    }
    let light = (ch / 16.0).round().max(1.0);
    let thickness = |w: u8| match w {
        1 => light,
        2 => (light * 2.0 + 1.0).round(),
        _ => 0.0,
    };
    let tmax = arms.iter().map(|&w| thickness(w)).fold(0.0, f32::max);
    let cx = (x + cw / 2.0).floor();
    let cy = (y + ch / 2.0).floor();
    let half_lo = (tmax / 2.0).floor();
    let half_hi = tmax - half_lo;
    let [up, right, down, left] = arms.map(thickness);
    if up > 0.0 {
        let t0 = (up / 2.0).floor();
        list.rect_clipped(cx - t0, y, up, cy + half_hi - y, color, 0.0, clip);
    }
    if down > 0.0 {
        let t0 = (down / 2.0).floor();
        list.rect_clipped(cx - t0, cy - half_lo, down, y + ch - (cy - half_lo), color, 0.0, clip);
    }
    if left > 0.0 {
        let t0 = (left / 2.0).floor();
        list.rect_clipped(x, cy - t0, cx + half_hi - x, left, color, 0.0, clip);
    }
    if right > 0.0 {
        let t0 = (right / 2.0).floor();
        list.rect_clipped(cx - half_lo, cy - t0, x + cw - (cx - half_lo), right, color, 0.0, clip);
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn block_element(list: &mut DrawList, cp: u32, x: f32, y: f32, cw: f32, ch: f32, color: Color, clip: Clip) -> bool {
    let mut r = |fx0: f32, fy0: f32, fx1: f32, fy1: f32, alpha: f32| {
        let x0 = (x + cw * fx0).round();
        let x1 = (x + cw * fx1).round();
        let y0 = (y + ch * fy0).round();
        let y1 = (y + ch * fy1).round();
        list.rect_clipped(x0, y0, x1 - x0, y1 - y0, with_alpha(color, color[3] * alpha), 0.0, clip);
    };
    match cp {
        0x2580 => r(0.0, 0.0, 1.0, 0.5, 1.0),
        0x2581..=0x2588 => {
            let f = (cp - 0x2580) as f32 / 8.0;
            r(0.0, 1.0 - f, 1.0, 1.0, 1.0)
        },
        0x2589..=0x258f => {
            let f = (0x2590 - cp) as f32 / 8.0;
            r(0.0, 0.0, f, 1.0, 1.0)
        },
        0x2590 => r(0.5, 0.0, 1.0, 1.0, 1.0),
        0x2591 => r(0.0, 0.0, 1.0, 1.0, 0.25),
        0x2592 => r(0.0, 0.0, 1.0, 1.0, 0.5),
        0x2593 => r(0.0, 0.0, 1.0, 1.0, 0.75),
        0x2594 => r(0.0, 0.0, 1.0, 0.125, 1.0),
        0x2595 => r(0.875, 0.0, 1.0, 1.0, 1.0),
        0x2596..=0x259f => {
            // Quadrants: upper-left, upper-right, lower-left, lower-right.
            let q: [bool; 4] = match cp {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259a => [true, false, false, true],
                0x259b => [true, true, true, false],
                0x259c => [true, true, false, true],
                0x259d => [false, true, false, false],
                0x259e => [false, true, true, false],
                _ => [false, true, true, true],
            };
            if q[0] {
                r(0.0, 0.0, 0.5, 0.5, 1.0);
            }
            if q[1] {
                r(0.5, 0.0, 1.0, 0.5, 1.0);
            }
            if q[2] {
                r(0.0, 0.5, 0.5, 1.0, 1.0);
            }
            if q[3] {
                r(0.5, 0.5, 1.0, 1.0, 1.0);
            }
        },
        _ => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_cube_and_grays() {
        let theme = Theme::from_config(&crate::config::ColorsConfig::default());
        assert_eq!(indexed_color(16, &theme), [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(indexed_color(231, &theme), [1.0, 1.0, 1.0, 1.0]);
        let g = indexed_color(232, &theme);
        assert!((g[0] - 8.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn box_table_has_expected_entries() {
        assert_eq!(BOX[(0x253c - 0x2500) as usize], [1, 1, 1, 1]);
        assert_eq!(BOX[(0x254b - 0x2500) as usize], [2, 2, 2, 2]);
        assert_eq!(BOX[(0x2518 - 0x2500) as usize], [1, 0, 0, 1]);
    }

    #[test]
    fn short_paths() {
        let p = std::path::Path::new("/a/very/long/path/to/somewhere");
        assert_eq!(short_path(p, 12), "…o/somewhere");
    }
}
