//! A terminal pane: the cell grid, the cursor, command blocks and the scrollback indicator.

use std::sync::Arc;
use std::time::Instant;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::selection::SelectionRange;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color as AnsiColor, CursorShape, NamedColor};

use super::BLINK_MS;
use super::boxdraw::builtin_glyph;
use super::color::{dim, resolve, rgb_color};
use super::text::{draw_text, format_duration, text_width};
use crate::app::{App, Hit};
use crate::blocks::{self, Block, BlockSpan, BlockState, RowSource};
use crate::config::{Color, Theme, with_alpha};
use crate::draw::{Clip, DrawList, GlyphCmd, ImageCmd, LAYER_CONTENT, LAYER_DECOR, LAYER_OVERLAY};
use crate::font::{CellMetrics, FontSize, FontStyle};
use crate::graphics::{self, ImageData};
use crate::layout::Rect;
use crate::links::Link;
use crate::pane::{Listener, PaneId, PaneState};

/// How the cursor is drawn this frame.
struct CursorLook {
    point: Point,
    shape: CursorShape,
    /// Visible at all: not hidden, and not in the off phase of a blink.
    show: bool,
    /// Drawn as its cell's background rather than on top of the text.
    block: bool,
}

/// What the steps of drawing one pane share.
struct PaneView<'a> {
    id: PaneId,
    rect: Rect,
    theme: &'a Theme,
    st: &'a PaneState,
    font: FontSize,
    /// Metrics of the pane's font and of the UI font.
    m: CellMetrics,
    ui: CellMetrics,
    s: f32,
    pad: f32,
    origin_x: f32,
    origin_y: f32,
    cw: f32,
    ch: f32,
    cols: usize,
    clip: Clip,
    /// The grid area, which inline images are clipped to.
    grid_clip: Clip,
    row_map: &'a [RowSource],
    hovered: &'a Option<Hit>,
    cursor: CursorLook,
    selection: Option<SelectionRange>,
    hover_link: Option<&'a Link>,
}

impl App {
    pub(super) fn draw_pane(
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
        let m = self.fonts().metrics(font);
        let (cw, ch) = (m.width, m.height);
        let pad = self.padding();
        let origin_x = rect.x + pad;
        let origin_y = rect.y + pad;

        let st = pane.state.lock();
        let term = &st.term;
        let alt_screen = term.mode().contains(TermMode::ALT_SCREEN);
        let cols = term.columns();
        let rows = term.screen_lines();
        let row_map = blocks::visible_rows(term, &st.blocks, alt_screen);
        let mut hits: Vec<(Rect, Hit)> = Vec::new();
        let v = PaneView {
            id,
            rect,
            theme: &theme,
            st: &st,
            font,
            m,
            ui: self.fonts().metrics(FontSize::Ui),
            s: self.scale,
            pad,
            origin_x,
            origin_y,
            cw,
            ch,
            cols,
            clip: rect.clip(),
            grid_clip: [origin_x, origin_y, origin_x + cols as f32 * cw, origin_y + rows as f32 * ch],
            row_map: &row_map,
            hovered,
            cursor: self.cursor_look(term, focused),
            selection: term.selection.as_ref().and_then(|s| s.to_range(term)),
            hover_link: self.hover_link.as_ref().filter(|(p, _)| *p == id).map(|(_, l)| l),
        };

        v.draw_rows(list, uploads, &mut hits);
        v.draw_cursor(list);
        if st.blocks.active && !alt_screen {
            // The row under the mouse, unless a panel covers the pane.
            let (mx, my) = self.mouse.pos;
            let mouse_row = ((my - origin_y) / ch).floor();
            let mouse_in_pane =
                self.mouse.inside && !self.shortcuts.open && !self.settings.open && rect.contains(mx, my) && mouse_row >= 0.0;
            v.draw_blocks(list, mouse_in_pane.then_some(mouse_row as usize), &mut hits);
        }
        v.draw_scroll_indicator(list);
        drop(st);

        self.row_maps.insert(id, row_map);
        self.add_hits(hits);
    }

    /// Cursor visibility, blinking and shape; an unfocused pane shows a hollow block.
    fn cursor_look(&self, term: &Term<Listener>, focused: bool) -> CursorLook {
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
        let shape = if !has_focus && cursor.shape != CursorShape::Hidden { CursorShape::HollowBlock } else { cursor.shape };
        let show = shape != CursorShape::Hidden && (blink_visible || !has_focus);
        CursorLook { point: cursor.point, shape, show, block: show && shape == CursorShape::Block }
    }
}

impl PaneView<'_> {
    fn row_of(&self, line: Line) -> Option<usize> {
        self.row_map.iter().position(|r| *r == RowSource::Line(line))
    }

    /// A line of UI text in the pane.
    fn ui_text(&self, list: &mut DrawList, x: f32, y: f32, text: &str, color: Color, max_w: f32) {
        draw_text(list, x, y, text, &self.ui, FontSize::Ui, FontStyle::Regular, color, self.clip, max_w);
    }

    /// Every visible row; a collapsed block's output shows as one placeholder row.
    fn draw_rows(&self, list: &mut DrawList, uploads: &mut Vec<Arc<ImageData>>, hits: &mut Vec<(Rect, Hit)>) {
        let mut placements: Vec<u64> = Vec::new();
        for (row, source) in self.row_map.iter().enumerate() {
            let y = self.origin_y + row as f32 * self.ch;
            match *source {
                RowSource::Line(line) => self.draw_line(list, line, y, &mut placements, uploads),
                RowSource::Collapsed { block, hidden, .. } => self.draw_collapsed(list, y, block, hidden, hits),
                RowSource::Empty => {},
            }
        }
    }

    /// The placeholder row of a collapsed block, which expands it when clicked.
    fn draw_collapsed(&self, list: &mut DrawList, y: f32, block: u32, hidden: usize, hits: &mut Vec<(Rect, Hit)>) {
        let (s, theme) = (self.s, self.theme);
        let r = Rect::new(self.origin_x, y, self.cols as f32 * self.cw, self.ch);
        let hit = Hit::BlockToggle { pane: self.id, block };
        let bg = if self.hovered.as_ref() == Some(&hit) { theme.chrome_highlight } else { with_alpha(theme.chrome_highlight, 0.55) };
        list.rect_clipped(r.x, r.y + 1.0, r.w, r.h - 2.0, bg, 4.0 * s, self.clip);
        let text = format!("\u{f078}  {hidden} line{} hidden · click to expand", if hidden == 1 { "" } else { "s" });
        self.ui_text(list, r.x + 8.0 * s, y + (self.ch - self.ui.height) / 2.0, &text, theme.chrome_dim, r.w);
        hits.push((r, hit));
    }

    /// One grid line: background runs merged across cells, then each cell's image, glyph and
    /// decorations.
    fn draw_line(&self, list: &mut DrawList, line: Line, y: f32, placements: &mut Vec<u64>, uploads: &mut Vec<Arc<ImageData>>) {
        let (cw, ch, clip) = (self.cw, self.ch, self.clip);
        let mut run: Option<(f32, f32, Color)> = None;
        let flush = |list: &mut DrawList, run: &mut Option<(f32, f32, Color)>| {
            if let Some((x0, x1, color)) = run.take() {
                list.rect_clipped(x0, y, x1 - x0, ch, color, 0.0, clip);
            }
        };

        let row_cells = &self.st.term.grid()[line];
        for col in 0..self.cols {
            let cell = &row_cells[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let point = Point::new(line, Column(col));
            let x = self.origin_x + col as f32 * cw;
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2.0 * cw } else { cw };
            let (fg, bg, bg_default) = self.cell_colors(cell, point);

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
                    self.draw_image(list, pid, x - c as f32 * cw, y - r as f32 * ch, placements, uploads);
                    continue;
                }
            }
            self.draw_glyph(list, cell, x, y, fg);
            self.draw_decorations(list, cell, point, Rect::new(x, y, width, ch), fg);
        }
        flush(list, &mut run);
    }

    /// Foreground and background of a cell after dimming, inverse video, the selection and a
    /// block cursor, and whether the background is the default one, which is not drawn.
    fn cell_colors(&self, cell: &Cell, point: Point) -> (Color, Color, bool) {
        let colors = self.st.term.colors();
        let theme = self.theme;
        let mut fg = resolve(cell.fg, colors, theme);
        let mut bg = resolve(cell.bg, colors, theme);
        let mut bg_default = cell.bg == AnsiColor::Named(NamedColor::Background);
        if cell.flags.contains(Flags::DIM) {
            fg = dim(fg);
        }
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
            bg_default = false;
        }
        if self.selection.is_some_and(|sel| sel.contains(point)) {
            bg = theme.selection_background;
            fg = theme.selection_foreground;
            bg_default = false;
        }
        if self.cursor.block && point == self.cursor.point {
            bg = colors[NamedColor::Cursor].map(rgb_color).unwrap_or(theme.cursor);
            fg = theme.cursor_text;
            bg_default = false;
        }
        (fg, bg, bg_default)
    }

    /// An inline image, once per placement, with its top-left at (`x`, `y`).
    fn draw_image(&self, list: &mut DrawList, pid: u64, x: f32, y: f32, placements: &mut Vec<u64>, uploads: &mut Vec<Arc<ImageData>>) {
        if placements.contains(&pid) {
            return;
        }
        placements.push(pid);
        let images = &self.st.images;
        if let Some(p) = images.placements.get(&pid) {
            if let Some(data) = images.data.get(&p.image) {
                uploads.push(data.clone());
            }
            list.image(ImageCmd { id: p.image, rect: [x, y, p.width, p.height], uv: [0.0, 0.0, 1.0, 1.0], clip: self.grid_clip });
        }
    }

    /// The cell's character and any combining characters on it.
    fn draw_glyph(&self, list: &mut DrawList, cell: &Cell, x: f32, y: f32, fg: Color) {
        if cell.flags.contains(Flags::HIDDEN) || cell.c == ' ' || cell.c == '\t' || cell.c == '\0' {
            return;
        }
        let style = match (cell.flags.contains(Flags::BOLD), cell.flags.contains(Flags::ITALIC)) {
            (true, true) => FontStyle::BoldItalic,
            (true, false) => FontStyle::Bold,
            (false, true) => FontStyle::Italic,
            (false, false) => FontStyle::Regular,
        };
        let (font, baseline, clip) = (self.font, self.m.baseline, self.clip);
        // Block and box characters are rectangles; background runs are flushed after
        // the cells they cover, so draw these one layer up or the background hides them.
        list.set_layer(LAYER_DECOR);
        let drawn = builtin_glyph(list, cell.c, x, y, self.cw, self.ch, fg, clip);
        list.set_layer(LAYER_CONTENT);
        if !drawn {
            list.glyph(GlyphCmd { x, y: y + baseline, c: cell.c, style, size: font, color: fg, clip });
        }
        if let Some(extra) = cell.zerowidth() {
            for &c in extra {
                list.glyph(GlyphCmd { x, y: y + baseline, c, style, size: font, color: fg, clip });
            }
        }
    }

    /// Underline, strikeout and the hovered link's underline, drawn above the text. `r` is the
    /// cell.
    fn draw_decorations(&self, list: &mut DrawList, cell: &Cell, point: Point, r: Rect, fg: Color) {
        let link_hover = self.hover_link.is_some_and(|l| l.cells.contains(&point));
        let flags = cell.flags;
        if !(flags.intersects(Flags::ALL_UNDERLINES) || flags.contains(Flags::STRIKEOUT) || link_hover) {
            return;
        }
        let (x, y, width, clip, m) = (r.x, r.y, r.w, self.clip, &self.m);
        list.set_layer(LAYER_DECOR);
        let ucolor = cell.underline_color().map(|c| resolve(c, self.st.term.colors(), self.theme)).unwrap_or(fg);
        let uy = y + m.underline_position;
        let t = m.underline_thickness;
        if link_hover {
            list.rect_clipped(x, uy, width, t.max(1.0), self.theme.url, 0.0, clip);
        } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
            list.rect_clipped(x, uy, width, t, ucolor, 0.0, clip);
            list.rect_clipped(x, uy + t + 1.0, width, t, ucolor, 0.0, clip);
        } else if flags.intersects(Flags::UNDERCURL | Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
            let seg = if flags.contains(Flags::DOTTED_UNDERLINE) { t.max(1.0) } else { (self.cw / 3.0).max(2.0) };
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

    /// Cursor shapes other than a filled block, drawn on top of the text.
    fn draw_cursor(&self, list: &mut DrawList) {
        let cursor = &self.cursor;
        if !cursor.show || cursor.block {
            return;
        }
        let Some(row) = self.row_of(cursor.point.line) else { return };
        let (cw, ch, clip) = (self.cw, self.ch, self.clip);
        let x = self.origin_x + cursor.point.column.0 as f32 * cw;
        let y = self.origin_y + row as f32 * ch;
        let color = self.st.term.colors()[NamedColor::Cursor].map(rgb_color).unwrap_or(self.theme.cursor);
        let wide = self.st.term.grid()[cursor.point].flags.contains(Flags::WIDE_CHAR);
        let w = if wide { 2.0 * cw } else { cw };
        let t = (1.5 * self.s).round().max(1.0);
        list.set_layer(LAYER_DECOR);
        match cursor.shape {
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

    /// Command blocks: a status gutter on the left, a line above each prompt, and a pill with
    /// buttons on the block under the mouse (`hover_row`).
    fn draw_blocks(&self, list: &mut DrawList, hover_row: Option<usize>, hits: &mut Vec<(Rect, Hit)>) {
        let (s, ch, theme, clip) = (self.s, self.ch, self.theme, self.clip);
        let term = &self.st.term;
        let row_map = self.row_map;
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
            (Some(a), Some(b)) => blocks::spans_in_range(term, &self.st.blocks, a, b),
            _ => Vec::new(),
        };
        let in_span = |r: &RowSource, span: &BlockSpan| match r {
            RowSource::Line(l) => *l >= span.prompt_start && *l <= span.end,
            RowSource::Collapsed { block, .. } => *block == span.id,
            RowSource::Empty => false,
        };
        list.set_layer(LAYER_DECOR);
        for span in &spans {
            let Some(block) = self.st.blocks.map.get(&span.id) else { continue };
            let Some(r0) = row_map.iter().position(|r| in_span(r, span)) else { continue };
            let r1 = row_map.iter().rposition(|r| in_span(r, span)).unwrap_or(r0);
            let y0 = self.origin_y + r0 as f32 * ch;
            let y1 = self.origin_y + (r1 + 1) as f32 * ch;
            let color = match block.state {
                BlockState::Running => Some(theme.running),
                BlockState::Done if block.exit_code.unwrap_or(0) == 0 => Some(theme.success),
                BlockState::Done => Some(theme.error),
                BlockState::Prompt => None,
            };
            if let Some(color) = color {
                let gw = (3.0 * s).round();
                let gx = self.rect.x + ((self.pad - gw) / 2.0).round().max(1.0);
                list.rect_clipped(gx, y0 + 2.0 * s, gw, (y1 - y0 - 4.0 * s).max(gw), with_alpha(color, 0.8), gw / 2.0, clip);
            }
            // Hairline separator above each prompt, when the prompt's first line is visible.
            if let Some(pr) = self.row_of(span.prompt_start) {
                if span.prompt_start > term.grid().topmost_line() && pr > 0 {
                    let sep_y = self.origin_y + pr as f32 * ch;
                    list.rect_clipped(self.origin_x, sep_y, self.cols as f32 * self.cw, 1.0, with_alpha(theme.foreground, 0.08), 0.0, clip);
                }
            }
            let hovered_block = hover_row.is_some_and(|row| row >= r0 && row <= r1);
            if hovered_block && block.state != BlockState::Prompt {
                self.draw_block_pill(list, span, block, y0, color, hits);
            }
        }
        list.set_layer(LAYER_CONTENT);
    }

    /// The hover pill of a block whose first row is at `y0`: its status and duration, then
    /// copy and collapse buttons.
    fn draw_block_pill(
        &self,
        list: &mut DrawList,
        span: &BlockSpan,
        block: &Block,
        y0: f32,
        color: Option<Color>,
        hits: &mut Vec<(Rect, Hit)>,
    ) {
        let (s, ui, theme, clip) = (self.s, self.ui, self.theme, self.clip);
        let id = self.id;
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
        let collapsible = block.state == BlockState::Done && span.output_start.is_some_and(|o| o <= span.end);
        let collapsed = self.st.blocks.collapsed.contains(&span.id);
        let mut buttons = vec![('\u{f0c5}', Hit::BlockCopy { pane: id, block: span.id })];
        if collapsible || collapsed {
            let icon = if collapsed { '\u{f078}' } else { '\u{f077}' };
            buttons.push((icon, Hit::BlockToggle { pane: id, block: span.id }));
        }
        let tw = text_width(&status, &ui);
        let btn = (ui.height + 8.0 * s).round();
        let pill_h = btn;
        let pill_w = tw + btn * buttons.len() as f32 + 18.0 * s;
        let py = (y0 + (self.ch - pill_h) / 2.0).max(self.rect.y + 2.0 * s);
        let px = self.origin_x + self.cols as f32 * self.cw - pill_w;
        list.set_layer(LAYER_OVERLAY);
        list.rect_clipped(px, py, pill_w, pill_h, theme.chrome_highlight, pill_h / 2.0, clip);
        let status_color = color.unwrap_or(theme.foreground);
        self.ui_text(list, px + 10.0 * s, py + (pill_h - ui.height) / 2.0, &status, status_color, tw + 2.0);
        let mut bx = px + pill_w - btn * buttons.len() as f32 - 4.0 * s;
        for (icon, hit) in buttons {
            let br = Rect::new(bx, py, btn, pill_h);
            let is_hover = self.hovered.as_ref() == Some(&hit);
            if is_hover {
                list.rect_clipped(
                    br.x + 2.0 * s,
                    br.y + 2.0 * s,
                    br.w - 4.0 * s,
                    br.h - 4.0 * s,
                    theme.chrome_background,
                    (br.h - 4.0 * s) / 2.0,
                    clip,
                );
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
            hits.push((br, hit));
            bx += btn;
        }
        list.set_layer(LAYER_DECOR);
    }

    /// How far the view is scrolled back, in the top right corner.
    fn draw_scroll_indicator(&self, list: &mut DrawList) {
        let offset = self.st.term.grid().display_offset();
        if offset == 0 {
            return;
        }
        let (s, ui, theme) = (self.s, self.ui, self.theme);
        let text = format!("\u{f062} {offset} lines");
        let tw = text_width(&text, &ui);
        let h = ui.height + 8.0 * s;
        let x = self.rect.right() - tw - 24.0 * s;
        let y = self.rect.y + 8.0 * s;
        list.set_layer(LAYER_OVERLAY);
        list.rounded(x, y, tw + 16.0 * s, h, h / 2.0, with_alpha(theme.chrome_highlight, 0.9));
        self.ui_text(list, x + 8.0 * s, y + 4.0 * s, &text, theme.foreground, tw + 2.0);
        list.set_layer(LAYER_CONTENT);
    }
}
