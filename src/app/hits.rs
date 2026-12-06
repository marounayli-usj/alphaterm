//! What clicking each clickable thing (`Hit`) does.

use winit::window::Window;

use super::App;
use super::helpers::is_text_file;
use super::types::{CURSOR_SHAPES, Drag, EntryDrag, Hit};
use crate::config;
use crate::font::FontSize;
use crate::pane::PaneId;

impl App {
    pub(super) fn activate_hit(&mut self, hit: Hit, window: &Window) {
        match hit {
            Hit::Tab(i) => self.activate_tab(i),
            Hit::TabClose(i) => self.close_tab(i),
            Hit::NewTab => self.new_tab(),
            Hit::ProfileMenu => self.toggle_profile_menu(),
            Hit::ProfileMenuOpen(n) => {
                if let Some(name) = self.menu_profile(n) {
                    self.new_tab_with(Some(name));
                }
            },
            Hit::ProfileMenuEdit => {
                if !self.settings.open {
                    self.toggle_settings();
                }
            },
            Hit::SidebarToggle => {
                self.sidebar.visible = !self.sidebar.visible;
                self.relayout();
                self.focus_changed();
            },
            Hit::Minimize => window.set_minimized(true),
            Hit::Maximize => window.set_maximized(!window.is_maximized()),
            Hit::Close => self.should_exit = true,
            Hit::SidebarRow(i) => self.start_entry_drag(i),
            Hit::SidebarHandle => self.mouse.drag = Some(Drag::Sidebar),
            Hit::SidebarOpenDir => {
                if let Some(dir) = self.sidebar.dir.clone() {
                    self.open_in_file_manager(&dir);
                }
            },
            Hit::BlockCopy { pane, block } => self.copy_block_output(pane, Some(block)),
            Hit::BlockToggle { pane, block } => self.toggle_block(pane, block),
            Hit::ShortcutsToggle | Hit::ShortcutsClose => self.toggle_shortcuts(),
            Hit::ShortcutsPanel => {},
            hit @ (Hit::SettingsToggle
            | Hit::SettingsClose
            | Hit::SettingsPanel
            | Hit::SettingsTheme(_)
            | Hit::SettingsFont(_)
            | Hit::SettingsSlider(_)
            | Hit::SettingsBlur
            | Hit::SettingsBlink
            | Hit::SettingsCursor(_)
            | Hit::SettingsAccent(_)
            | Hit::SettingsReset
            | Hit::SettingsProfile(_)
            | Hit::SettingsNewProfile
            | Hit::SettingsDeleteProfile
            | Hit::SettingsField(_)
            | Hit::SettingsFolderPanel) => self.activate_settings_hit(hit, window),
        }
    }

    /// Clicks in the appearance panel.
    fn activate_settings_hit(&mut self, hit: Hit, window: &Window) {
        match hit {
            Hit::SettingsToggle | Hit::SettingsClose => self.toggle_settings(),
            Hit::SettingsPanel => {},
            Hit::SettingsTheme(i) => {
                if let Some(preset) = config::PRESETS.get(i) {
                    self.config.colors = preset.colors();
                    self.apply_theme();
                    self.save_appearance();
                }
            },
            Hit::SettingsFont(i) => {
                if let Some(family) = self.settings.font_choices.get(i).cloned() {
                    let previous = std::mem::replace(&mut self.config.font.family, family);
                    if self.apply_fonts() {
                        self.save_appearance();
                    } else {
                        self.config.font.family = previous;
                    }
                }
            },
            Hit::SettingsSlider(slider) => {
                self.mouse.drag = Some(Drag::Slider(slider));
                self.set_slider(slider, self.mouse.pos.0);
            },
            Hit::SettingsBlur => {
                self.config.window.blur = !self.config.window.blur;
                crate::platform::set_blur(window, self.config.window.blur);
                self.save_appearance();
                self.request_redraw();
            },
            Hit::SettingsBlink => {
                self.config.cursor.blink = !self.config.cursor.blink;
                self.apply_cursor();
                self.save_appearance();
            },
            Hit::SettingsCursor(i) => {
                if let Some((name, _)) = CURSOR_SHAPES.get(i) {
                    self.config.cursor.shape = name.to_string();
                    self.apply_cursor();
                    self.save_appearance();
                }
            },
            Hit::SettingsReset => self.reset_appearance(),
            Hit::SettingsProfile(i) => {
                let name = match i.checked_sub(1) {
                    None => Some(String::new()),
                    Some(j) => self.config.profile_names.get(j).cloned(),
                };
                if let Some(name) = name.filter(|n| *n != self.config.profile) {
                    self.switch_profile(name);
                }
            },
            Hit::SettingsNewProfile => self.new_profile(),
            Hit::SettingsDeleteProfile => self.delete_profile(),
            Hit::SettingsFolderPanel => self.toggle_folder_panel_setting(),
            Hit::SettingsField(field) => {
                self.start_edit(field);
                let cell = self.fonts().metrics(FontSize::Ui).width;
                let origin = self.settings.field_origins.iter().find(|(f, _)| *f == field).map(|(_, x)| *x);
                if let (Some(edit), Some(origin)) = (self.settings.editing.as_mut(), origin) {
                    edit.set_cursor_char(((self.mouse.pos.0 - origin) / cell).round().max(0.0) as usize);
                }
            },
            Hit::SettingsAccent(i) => {
                if let Some(hex) = config::ACCENTS.get(i) {
                    self.config.colors.accent = hex.to_string();
                    self.apply_theme();
                    self.save_appearance();
                }
            },
            // `activate_hit` only routes appearance panel hits here.
            other => debug_assert!(false, "not an appearance panel hit: {other:?}"),
        }
    }

    /// Press on a folder-panel row. It acts on release: a click opens or enters the entry, a
    /// drag drops it on a pane.
    fn start_entry_drag(&mut self, i: usize) {
        let Some(entry) = self.sidebar.entries.get(i).cloned() else { return };
        let text = !entry.is_dir && is_text_file(&entry.path);
        self.mouse.drag = Some(Drag::Entry(EntryDrag { entry, text, origin: self.mouse.pos, moving: false }));
    }

    /// Collapse or expand a command block.
    fn toggle_block(&mut self, pane: PaneId, block: u32) {
        if let Some(p) = self.panes.get(&pane) {
            let mut st = p.state.lock();
            if !st.blocks.collapsed.remove(&block) {
                st.blocks.collapsed.insert(block);
            }
        }
        self.request_redraw();
    }
}
