//! The appearance panel.

use super::painter::{Painter, PanelStyle};
use crate::app::{App, CURSOR_SHAPES, Field, Hit, Slider};
use crate::config::{ACCENTS, ColorsConfig, PRESETS, Preset, rgb, with_alpha};
use crate::draw::{DrawList, LAYER_CONTENT, LAYER_MODAL};
use crate::font::FontSize;
use crate::layout::Rect;

/// Positions shared by the sections of the panel.
struct Layout {
    panel_x: f32,
    width: f32,
    pad: f32,
    /// Left edge and width of the content.
    x0: f32,
    inner_w: f32,
    /// Width of the label column of a row.
    label_w: f32,
    row_h: f32,
}

impl Layout {
    /// A line across the panel between sections.
    fn separator(&self, p: &mut Painter, y: f32) {
        p.separator(self.panel_x + self.pad * 0.5, y, self.width - self.pad);
    }

    /// A labelled row with a switch.
    fn switch_row(&self, p: &mut Painter, y: f32, label: &str, on: bool, hit: Hit) {
        p.label(self.x0, y, self.row_h, label, self.label_w);
        p.switch(self.x0 + self.label_w, y, self.row_h, on, hit);
    }
}

/// Chips placed left to right, starting a new line when the next one does not fit.
struct ChipFlow {
    left: f32,
    right: f32,
    x: f32,
    y: f32,
}

impl ChipFlow {
    fn new(layout: &Layout, y: f32) -> ChipFlow {
        ChipFlow { left: layout.x0, right: layout.x0 + layout.inner_w, x: layout.x0, y }
    }

    fn new_line(&mut self, p: &Painter) {
        self.x = self.left;
        self.y += p.chip_height() + 6.0 * p.s;
    }

    fn chip(&mut self, p: &mut Painter, text: &str, active: bool, hit: Hit) {
        let w = p.chip_width(text);
        if self.x > self.left && self.x + w > self.right {
            self.new_line(p);
        }
        self.x += p.chip(self.x, self.y, text, active, hit) + 6.0 * p.s;
    }
}

impl App {
    pub(super) fn draw_settings(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        self.settings.rect = None;
        self.settings.slider_tracks.clear();
        if !self.settings.open {
            return;
        }
        let s = self.scale;
        let ui = self.fonts().metrics(FontSize::Ui);
        let (frame_w, tabbar, status) = (self.frame.width, self.frame.tabbar, self.frame.status);
        let pad = (18.0 * s).round();
        let width = (520.0 * s).min(frame_w - 24.0 * s).round();
        let panel_x = (frame_w - 12.0 * s - width).round();
        let top = (tabbar.bottom() + 8.0 * s).round();
        let l = Layout {
            panel_x,
            width,
            pad,
            x0: panel_x + pad,
            inner_w: width - 2.0 * pad,
            label_w: (96.0 * s).round(),
            row_h: (ui.height + 18.0 * s).round(),
        };

        // The content goes into a list of its own first, so the panel background under it can
        // be drawn at the height the content ends up taking.
        let mut content = DrawList::new();
        content.set_layer(LAYER_MODAL);
        let mut p = self.painter(&mut content, hovered.as_ref());
        let title_h = (ui.height + 28.0 * s).round();
        p.clip = [panel_x, top, panel_x + width, status.y];
        p.panel_header(Rect::new(panel_x, top, width, title_h), pad, "\u{f013}", "Appearance", l.inner_w, Hit::SettingsClose);
        // Everything below the title scrolls when the panel is taller than the window.
        let body_top = top + title_h;
        let max_h = (status.y - 10.0 * s - top).max(title_h + 60.0 * s);
        p.clip = [panel_x, body_top, panel_x + width, top + max_h];
        p.list.set_clip(p.clip);
        let scroll = self.settings.scroll;
        let mut y = body_top + 12.0 * s - scroll;
        y = self.settings_profiles(&mut p, &l, y);
        y = self.settings_general(&mut p, &l, y);
        y = settings_themes(&mut p, &l, y, &self.config.colors);
        y = self.settings_accent(&mut p, &l, y);
        y = self.settings_fonts(&mut p, &l, y);
        y = self.settings_sliders(&mut p, &l, y);
        l.switch_row(&mut p, y, "Blur", self.config.window.blur, Hit::SettingsBlur);
        y += l.row_h;
        y = self.settings_cursor(&mut p, &l, y);
        y = settings_footer(&mut p, &l, y);
        let hits = p.hits;

        let full = y + scroll - top;
        let height = full.min(max_h).round();
        let max_scroll = (full - height).max(0.0);
        self.settings.scroll = self.settings.scroll.min(max_scroll);
        let panel = Rect::new(panel_x, top, width, height);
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
        p.list.append(content);
        if max_scroll > 0.0 && scroll < max_scroll {
            p.scroll_hint(panel_x + width - pad, top + height, true);
        }
        p.list.set_layer(LAYER_CONTENT);

        self.settings.rect = Some(panel);
        self.add_hit(panel, Hit::SettingsPanel);
        // Only the visible part of scrolled controls is clickable.
        let visible_bottom = top + height;
        for (r, hit) in hits {
            let (y0, y1) = if hit == Hit::SettingsClose { (r.y, r.bottom()) } else { (r.y.max(body_top), r.bottom().min(visible_bottom)) };
            if y1 > y0 {
                self.add_hit(Rect::new(r.x, y0, r.w, y1 - y0), hit);
            }
        }
    }

    /// Profile chips. Everything below is saved into the active profile.
    fn settings_profiles(&self, p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
        let s = p.s;
        p.heading(l.x0, y, "Profile", l.inner_w);
        y += p.ui.height + 8.0 * s;
        let mut flow = ChipFlow::new(l, y);
        let names = std::iter::once("Default").chain(self.config.profile_names.iter().map(String::as_str));
        for (i, name) in names.enumerate() {
            let active = if i == 0 { self.config.profile.is_empty() } else { name == self.config.profile };
            flow.chip(p, name, active, Hit::SettingsProfile(i));
        }
        let new_label = "+ New";
        if flow.x > l.x0 && flow.x + p.text_width(new_label) + 20.0 * s > l.x0 + l.inner_w {
            flow.new_line(p);
        }
        p.chip(flow.x, flow.y, new_label, false, Hit::SettingsNewProfile);
        y = flow.y;
        y += p.chip_height() + 8.0 * s;
        y
    }

    /// The active profile's name and its delete button, the shell, and the folder panel.
    fn settings_general(&mut self, p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
        let s = p.s;
        let field_h = p.chip_height();
        let editing = self.settings.editing.clone();
        let edit_of = |field: Field| editing.as_ref().filter(|e| e.field == field).map(|e| (e.text.as_str(), e.cursor));
        let mut origins: Vec<(Field, f32)> = Vec::new();

        if !self.config.profile.is_empty() {
            p.label(l.x0, y, l.row_h, "Name", l.label_w);
            let confirm = self.settings.confirm_delete;
            let del_text = if confirm { "Click again to delete" } else { "\u{f1f8}  Delete" };
            let del_w = p.text_width(del_text) + 20.0 * s;
            let del = Rect::new(l.x0 + l.inner_w - del_w, y + ((l.row_h - field_h) / 2.0).round(), del_w, field_h);
            let del_hover = p.is_hovered(&Hit::SettingsDeleteProfile);
            let theme = &p.theme;
            let bg = if confirm {
                theme.error
            } else if del_hover {
                with_alpha(theme.error, 0.18)
            } else {
                with_alpha(theme.chrome_highlight, 0.55)
            };
            let fg = if confirm {
                theme.chrome_background
            } else if del_hover {
                theme.error
            } else {
                theme.foreground
            };
            p.text_button(del, 6.0 * s, Some(bg), del_text, del.y + 5.0 * s, fg);
            p.hit(del, Hit::SettingsDeleteProfile);
            let r = Rect::new(l.x0 + l.label_w, del.y, del.x - 8.0 * s - l.x0 - l.label_w, field_h);
            let field = Field::ProfileName;
            origins.push((field, p.text_field(r, Hit::SettingsField(field), &self.config.profile, "", edit_of(field))));
            y += l.row_h;
        }

        // Settings that are not about looks, also kept per profile.
        p.label(l.x0, y, l.row_h, "Shell", l.label_w);
        let shell_placeholder = format!("{} (default)", self.shell());
        let r = Rect::new(l.x0 + l.label_w, y + ((l.row_h - field_h) / 2.0).round(), l.inner_w - l.label_w, field_h);
        let value = self.config.shell.program.as_deref().unwrap_or("");
        let field = Field::Shell;
        origins.push((field, p.text_field(r, Hit::SettingsField(field), value, &shell_placeholder, edit_of(field))));
        y += l.row_h;
        l.switch_row(p, y, "Folders", self.config.sidebar.visible, Hit::SettingsFolderPanel);
        y += l.row_h + 6.0 * s;
        l.separator(p, y);
        y += 14.0 * s;
        self.settings.field_origins = origins;
        y
    }

    /// Accent color, on top of the theme.
    fn settings_accent(&self, p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
        let s = p.s;
        p.heading(l.x0, y, "Accent", l.inner_w);
        y += p.ui.height + 10.0 * s;
        let sw = (22.0 * s).round();
        for (i, hex) in ACCENTS.iter().enumerate() {
            let color = u32::from_str_radix(hex.trim_start_matches('#'), 16).map(rgb).unwrap_or(p.theme.accent);
            let r = Rect::new(l.x0 + i as f32 * (sw + 10.0 * s), y, sw, sw);
            let active = self.config.colors.accent.eq_ignore_ascii_case(hex);
            if active || p.is_hovered(&Hit::SettingsAccent(i)) {
                let ring = if active { p.theme.foreground } else { p.theme.chrome_dim };
                p.list.rounded(r.x - 3.0 * s, r.y - 3.0 * s, sw + 6.0 * s, sw + 6.0 * s, sw / 2.0 + 3.0 * s, ring);
                p.list.rounded(r.x - 1.5 * s, r.y - 1.5 * s, sw + 3.0 * s, sw + 3.0 * s, sw / 2.0 + 1.5 * s, p.theme.chrome_background);
            }
            p.list.rounded(r.x, r.y, sw, sw, sw / 2.0, color);
            p.hit(Rect::new(r.x - 4.0 * s, r.y - 4.0 * s, sw + 8.0 * s, sw + 8.0 * s), Hit::SettingsAccent(i));
        }
        y += sw + 16.0 * s;
        y
    }

    /// Font family, wrapping onto more lines as needed.
    fn settings_fonts(&self, p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
        let s = p.s;
        p.heading(l.x0, y, "Font", l.inner_w);
        y += p.ui.height + 8.0 * s;
        let mut flow = ChipFlow::new(l, y);
        for (i, family) in self.settings.font_choices.iter().enumerate() {
            let name = family.replace(" Nerd Font", " NF");
            flow.chip(p, &name, *family == self.config.font.family, Hit::SettingsFont(i));
        }
        y = flow.y;
        y += p.chip_height() + 14.0 * s;
        y
    }

    /// Font size, opacity and padding sliders.
    fn settings_sliders(&mut self, p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
        let s = p.s;
        let ui = p.ui;
        let row_h = l.row_h;
        let sliders = [
            (Slider::FontSize, "Font size", self.font_size, format!("{:.1} pt", self.font_size)),
            (Slider::Opacity, "Opacity", self.config.window.opacity, format!("{:.0}%", self.config.window.opacity * 100.0)),
            (Slider::Padding, "Padding", self.config.window.padding, format!("{:.0} px", self.config.window.padding)),
        ];
        let value_w = p.text_width("00.0 pt") + 8.0 * s;
        for (slider, name, value, text) in sliders {
            p.label(l.x0, y, row_h, name, l.label_w);
            let (min, max, _) = slider.range();
            let t = ((value - min) / (max - min)).clamp(0.0, 1.0);
            let track =
                Rect::new(l.x0 + l.label_w, y + row_h / 2.0 - 2.0 * s, l.inner_w - l.label_w - value_w - 12.0 * s, (4.0 * s).round());
            p.list.rounded(track.x, track.y, track.w, track.h, track.h / 2.0, p.theme.chrome_highlight);
            p.list.rounded(track.x, track.y, track.w * t, track.h, track.h / 2.0, p.theme.accent);
            let knob = (14.0 * s).round();
            let kx = track.x + track.w * t - knob / 2.0;
            let knob_color = if p.is_hovered(&Hit::SettingsSlider(slider)) { p.theme.accent } else { p.theme.foreground };
            p.list.rounded(kx, y + (row_h - knob) / 2.0, knob, knob, knob / 2.0, knob_color);
            p.text(track.right() + 12.0 * s, y + ((row_h - ui.height) / 2.0).round(), &text, p.theme.foreground, value_w);
            self.settings.slider_tracks.push((slider, track));
            p.hit(Rect::new(track.x - knob / 2.0, y, track.w + knob, row_h), Hit::SettingsSlider(slider));
            y += row_h;
        }
        y
    }

    /// Cursor shape and blinking.
    fn settings_cursor(&self, p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
        let s = p.s;
        p.label(l.x0, y, l.row_h, "Cursor", l.label_w);
        let mut cx = l.x0 + l.label_w;
        let cy = y + ((l.row_h - p.chip_height()) / 2.0).round();
        for (i, (key, name)) in CURSOR_SHAPES.iter().enumerate() {
            let active = self.config.cursor.shape == *key;
            cx += p.chip(cx, cy, name, active, Hit::SettingsCursor(i)) + 6.0 * s;
        }
        y += l.row_h;
        l.switch_row(p, y, "Blink", self.config.cursor.blink, Hit::SettingsBlink);
        y += l.row_h + 6.0 * s;
        y
    }
}

/// Theme presets: three columns of swatch chips drawn in each theme's own colors.
fn settings_themes(p: &mut Painter, l: &Layout, mut y: f32, colors: &ColorsConfig) -> f32 {
    let s = p.s;
    p.heading(l.x0, y, "Theme", l.inner_w);
    y += p.ui.height + 8.0 * s;
    let gap = 8.0 * s;
    let columns = 3;
    let chip_w = ((l.inner_w - gap * (columns - 1) as f32) / columns as f32).floor();
    let chip_h = (p.ui.height + 20.0 * s).round();
    for (i, preset) in PRESETS.iter().enumerate() {
        let cx = l.x0 + (i % columns) as f32 * (chip_w + gap);
        let cy = y + (i / columns) as f32 * (chip_h + gap);
        theme_chip(p, Rect::new(cx, cy, chip_w, chip_h), preset, preset.matches(colors), Hit::SettingsTheme(i));
    }
    y += PRESETS.len().div_ceil(columns) as f32 * (chip_h + gap) + 8.0 * s;
    y
}

/// One theme preset: its name on its own background, with three of its colors as dots. The
/// active theme shows a check mark instead of the dots, to leave room for the name.
fn theme_chip(p: &mut Painter, r: Rect, preset: &Preset, active: bool, hit: Hit) {
    let s = p.s;
    let fallback = p.theme.background;
    let hex = |v: &str| u32::from_str_radix(v.trim_start_matches('#'), 16).map(rgb).unwrap_or(fallback);
    let outline = if p.is_hovered(&hit) { p.theme.chrome_dim } else { p.theme.chrome_highlight };
    p.list.rounded(r.x - 1.0, r.y - 1.0, r.w + 2.0, r.h + 2.0, 7.0 * s, outline);
    p.list.rounded(r.x, r.y, r.w, r.h, 6.0 * s, hex(preset.ui[0]));
    let text_y = r.y + ((r.h - p.ui.height) / 2.0).round();
    let mut tx = r.x + 10.0 * s;
    if active {
        tx = p.text(tx, text_y, "\u{f00c}", hex(preset.ui[7]), 30.0 * s) + 6.0 * s;
    }
    let dot = (8.0 * s).round();
    let dot = (dot * 0.8).round();
    let dots_w = if active { 0.0 } else { 3.0 * (dot + 4.0 * s) };
    p.text(tx, text_y, preset.name, hex(preset.ui[1]), r.right() - tx - dots_w - 8.0 * s);
    for (k, idx) in [1usize, 2, 4].iter().enumerate().filter(|_| !active) {
        let dx = r.right() - 10.0 * s - (3 - k) as f32 * (dot + 4.0 * s) + 4.0 * s;
        p.list.rounded(dx, r.y + (r.h - dot) / 2.0, dot, dot, dot / 2.0, hex(preset.palette[*idx]));
    }
    p.hit(r, hit);
}

/// A line and the reset button.
fn settings_footer(p: &mut Painter, l: &Layout, mut y: f32) -> f32 {
    let s = p.s;
    l.separator(p, y);
    y += 10.0 * s;
    p.chip(l.x0, y, "Reset to defaults", false, Hit::SettingsReset);
    y += p.chip_height() + l.pad * 0.8;
    y
}
