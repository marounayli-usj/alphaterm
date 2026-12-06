//! The appearance panel: saving settings, its text fields and sliders, and applying the
//! look it changes.

use std::path::Path;
use std::time::Instant;

use alacritty_terminal::term::ClipboardType;
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use super::App;
use super::helpers::which;
use super::types::{Field, Slider, TextEdit};
use crate::config::{self, Config, Theme};
use crate::font::Fonts;

impl App {
    pub fn toggle_settings(&mut self) {
        self.commit_edit();
        self.settings.confirm_delete = false;
        self.settings.open = !self.settings.open;
        self.settings.scroll = 0.0;
        if self.settings.open {
            self.shortcuts.open = false;
            self.settings.font_choices = config::monospace_families(&self.config.font.family);
        }
        self.request_redraw();
    }

    /// Write one `[section] key` setting into the active profile (or the base config).
    fn save_setting(&mut self, section: &str, key: &str, value: Option<toml_edit::Value>) -> bool {
        self.config_watch.ignore_own_save();
        match config::save_setting(&self.config.profile, section, key, value) {
            Ok(()) => {
                self.reload_active_profile();
                true
            },
            Err(err) => {
                self.show_toast(format!("Could not save settings: {err}"));
                false
            },
        }
    }

    /// Set the shell new panes start; empty means the default.
    fn set_shell(&mut self, program: String) {
        if program == self.config.shell.program.clone().unwrap_or_default() {
            return;
        }
        let value = (!program.is_empty()).then(|| toml_edit::Value::from(program.clone()));
        if !self.save_setting("shell", "program", value) {
            return;
        }
        let shell = self.shell();
        if !which(&shell) && !Path::new(&shell).is_file() {
            self.show_toast(format!("Saved, but {shell} was not found"));
        } else {
            self.show_toast(format!("New tabs will start {shell}"));
        }
    }

    pub(super) fn toggle_folder_panel_setting(&mut self) {
        let visible = !self.config.sidebar.visible;
        self.save_setting("sidebar", "visible", Some(visible.into()));
    }

    pub(super) fn start_edit(&mut self, field: Field) {
        if self.settings.editing.as_ref().is_some_and(|e| e.field == field) {
            return;
        }
        self.commit_edit();
        let text = match field {
            Field::ProfileName => self.config.profile.clone(),
            Field::Shell => self.config.shell.program.clone().unwrap_or_default(),
        };
        self.settings.editing = Some(TextEdit { field, cursor: text.len(), text });
        self.blink_epoch = Instant::now();
        self.request_redraw();
    }

    /// Save the field being edited, if any.
    pub(super) fn commit_edit(&mut self) {
        let Some(edit) = self.settings.editing.take() else { return };
        let text = edit.text.trim().to_string();
        match edit.field {
            Field::ProfileName => self.rename_profile(text),
            Field::Shell => self.set_shell(text),
        }
        self.request_redraw();
    }

    /// Keys while a text field has focus: editing, Enter or Tab to save, Escape to cancel.
    pub(super) fn edit_key(&mut self, event: &KeyEvent) {
        let mods = self.modifiers;
        let key = event.key_without_modifiers();
        let ctrl = mods.control_key() || mods.super_key();
        match &key {
            Key::Named(NamedKey::Enter | NamedKey::Tab) => return self.commit_edit(),
            Key::Named(NamedKey::Escape) => {
                self.settings.editing = None;
                return self.request_redraw();
            },
            _ => {},
        }
        let pasted = match &key {
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("v") => Some(self.clipboard_load(ClipboardType::Clipboard)),
            Key::Named(NamedKey::Insert) if mods.shift_key() => Some(self.clipboard_load(ClipboardType::Selection)),
            _ => None,
        };
        let Some(edit) = self.settings.editing.as_mut() else { return };
        if let Some(text) = pasted {
            let line: String = text.lines().next().unwrap_or_default().chars().filter(|c| !c.is_control()).collect();
            edit.insert(&line);
        } else {
            match &key {
                Key::Named(NamedKey::Backspace) => edit.backspace(ctrl),
                Key::Named(NamedKey::Delete) => edit.delete(),
                Key::Named(NamedKey::ArrowLeft) => edit.cursor = edit.prev(),
                Key::Named(NamedKey::ArrowRight) => edit.cursor = edit.next(),
                Key::Named(NamedKey::Home) => edit.cursor = 0,
                Key::Named(NamedKey::End) => edit.cursor = edit.text.len(),
                _ if !ctrl && !mods.alt_key() => {
                    if let Some(text) = event.text.as_deref() {
                        let text: String = text.chars().filter(|c| !c.is_control()).collect();
                        edit.insert(&text);
                    }
                },
                _ => {},
            }
        }
        self.blink_epoch = Instant::now();
        self.request_redraw();
    }

    /// Write the current look to the config file. Shows a toast and returns false when that
    /// fails.
    pub(super) fn save_appearance(&mut self) -> bool {
        self.config_watch.ignore_own_save();
        match config::save_appearance(&self.config) {
            Ok(()) => true,
            Err(err) => {
                self.show_toast(format!("Could not save settings: {err}"));
                false
            },
        }
    }

    pub(super) fn apply_theme(&mut self) {
        self.theme = Theme::from_config(&self.config.colors);
        self.sync_panes();
        self.request_redraw();
    }

    pub(super) fn apply_cursor(&mut self) {
        self.sync_panes();
        self.blink_epoch = Instant::now();
        self.request_redraw();
    }

    /// Reload fonts after the family or size changed. Returns false if the font failed to load.
    pub(super) fn apply_fonts(&mut self) -> bool {
        let scale = self.scale;
        match Fonts::new(&self.config.font.family, self.font_size, self.config.font.ui_size, scale) {
            Ok(fonts) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.fonts = fonts;
                    renderer.clear_glyph_cache();
                }
                self.relayout();
                true
            },
            Err(err) => {
                self.show_toast(format!("Could not load {}: {err}", self.config.font.family));
                false
            },
        }
    }

    pub(super) fn set_slider(&mut self, slider: Slider, x: f32) {
        let Some(track) = self.settings.slider_tracks.iter().find(|(s, _)| *s == slider).map(|(_, r)| *r) else { return };
        let (min, max, step) = slider.range();
        let t = ((x - track.x) / track.w).clamp(0.0, 1.0);
        let value = ((min + t * (max - min)) / step).round() * step;
        match slider {
            Slider::FontSize => {
                if (value - self.font_size).abs() > f32::EPSILON {
                    self.font_size = value;
                    self.config.font.size = value;
                    self.apply_fonts();
                }
            },
            Slider::Opacity => {
                self.config.window.opacity = value;
                self.request_redraw();
            },
            Slider::Padding => {
                if (value - self.config.window.padding).abs() > f32::EPSILON {
                    self.config.window.padding = value;
                    self.relayout();
                }
            },
        }
    }

    pub(super) fn reset_appearance(&mut self) {
        let d = Config::default();
        self.config.font.family = d.font.family;
        self.config.font.size = d.font.size;
        self.font_size = d.font.size;
        self.config.window.opacity = d.window.opacity;
        self.config.window.blur = d.window.blur;
        self.config.window.padding = d.window.padding;
        self.config.cursor.shape = d.cursor.shape;
        self.config.cursor.blink = d.cursor.blink;
        self.config.colors = d.colors;
        if let Some(window) = &self.window {
            crate::platform::set_blur(window, self.config.window.blur);
        }
        self.settings.font_choices = config::monospace_families(&self.config.font.family);
        self.apply_theme();
        self.apply_cursor();
        self.apply_fonts();
        self.save_appearance();
    }
}
