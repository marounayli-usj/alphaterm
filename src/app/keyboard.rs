//! Keyboard shortcuts and the shortcuts panel.

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::{ClipboardType, TermMode};
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use super::helpers::spawn_detached;
use super::App;
use crate::layout::Axis;

impl App {
    /// Returns true when the key was a shortcut.
    pub(super) fn handle_shortcut(&mut self, event: &KeyEvent) -> bool {
        let mods = self.modifiers;
        let key = event.key_without_modifiers();
        let ctrl_shift = mods.control_key() && mods.shift_key() && !mods.alt_key() && !mods.super_key();
        let only_shift = mods.shift_key() && !mods.control_key() && !mods.alt_key() && !mods.super_key();
        let only_ctrl = mods.control_key() && !mods.shift_key() && !mods.alt_key() && !mods.super_key();
        let only_alt = mods.alt_key() && !mods.shift_key() && !mods.control_key() && !mods.super_key();
        let alt_screen = self
            .focused_pane()
            .is_some_and(|p| p.state.lock().term.mode().contains(TermMode::ALT_SCREEN));

        if mods.is_empty() && key == Key::Named(NamedKey::Escape) && self.close_popup_on_escape() {
            return true;
        }

        if ctrl_shift {
            return self.ctrl_shift_shortcut(&key);
        }

        if only_shift && !alt_screen {
            match &key {
                Key::Named(NamedKey::PageUp) => self.scroll_focused(Scroll::PageUp),
                Key::Named(NamedKey::PageDown) => self.scroll_focused(Scroll::PageDown),
                Key::Named(NamedKey::Insert) => self.paste(ClipboardType::Selection),
                _ => return false,
            }
            return true;
        }

        if only_ctrl && !alt_screen {
            match &key {
                Key::Named(NamedKey::ArrowUp) => self.jump_prompt(-1),
                Key::Named(NamedKey::ArrowDown) => self.jump_prompt(1),
                _ => return false,
            }
            return true;
        }

        if only_alt {
            return self.alt_digit_shortcut(&key);
        }
        false
    }

    /// Escape closes the profile menu, else the appearance panel, else the shortcuts panel.
    /// Returns false when none of them was open.
    fn close_popup_on_escape(&mut self) -> bool {
        if self.profile_menu.open {
            self.profile_menu.open = false;
            self.request_redraw();
            return true;
        }
        if self.settings.open {
            self.toggle_settings();
            return true;
        }
        if self.shortcuts.open {
            self.toggle_shortcuts();
            return true;
        }
        false
    }

    /// Ctrl+Shift shortcuts. Returns true when the key was one.
    fn ctrl_shift_shortcut(&mut self, key: &Key) -> bool {
        match key {
            Key::Character(c) => match c.to_lowercase().as_str() {
                "c" => {
                    if self.copy_selection(ClipboardType::Clipboard) {
                        self.show_toast("Copied");
                    }
                },
                "v" => self.paste(ClipboardType::Clipboard),
                "t" => self.new_tab(),
                "q" => self.close_tab(self.active),
                "w" => {
                    if let Some(id) = self.focused_pane_id() {
                        self.close_pane(id);
                    }
                },
                "n" => self.open_new_window(),
                "p" => self.cycle_profile(),
                // Ctrl+Shift+1..9: a new tab with the profile at that place in the menu.
                d @ ("1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9") => {
                    let n = d.parse::<usize>().unwrap_or(1) - 1;
                    match self.menu_profile(n) {
                        Some(name) => self.new_tab_with(Some(name)),
                        None => self.show_toast(format!("No profile {}", n + 1)),
                    }
                },
                "]" => self.cycle_pane(1),
                "[" => self.cycle_pane(-1),
                "." | ">" => self.move_tab(1),
                "," | "<" => self.move_tab(-1),
                "z" => self.jump_prompt(-1),
                "x" => self.jump_prompt(1),
                "g" => {
                    if let Some(id) = self.focused_pane_id() {
                        self.copy_block_output(id, None);
                    }
                },
                "b" => {
                    self.sidebar.visible = !self.sidebar.visible;
                    self.relayout();
                    self.focus_changed();
                },
                "=" | "+" => self.change_font_size(self.font_size + 1.0),
                "-" | "_" => self.change_font_size(self.font_size - 1.0),
                "|" | "\\" => self.split(Some(Axis::Horizontal)),
                "/" | "?" => self.toggle_shortcuts(),
                _ => return false,
            },
            Key::Named(named) => match named {
                NamedKey::Enter => self.split(None),
                NamedKey::ArrowRight => self.activate_tab((self.active + 1) % self.tabs.len().max(1)),
                NamedKey::ArrowLeft => {
                    let n = self.tabs.len().max(1);
                    self.activate_tab((self.active + n - 1) % n);
                },
                NamedKey::ArrowUp => self.scroll_focused(Scroll::Delta(1)),
                NamedKey::ArrowDown => self.scroll_focused(Scroll::Delta(-1)),
                NamedKey::PageUp => self.scroll_focused(Scroll::PageUp),
                NamedKey::PageDown => self.scroll_focused(Scroll::PageDown),
                NamedKey::Home => self.scroll_focused(Scroll::Top),
                NamedKey::End => self.scroll_focused(Scroll::Bottom),
                NamedKey::Backspace => self.change_font_size(self.config.font.size),
                NamedKey::F5 => self.reload_config(),
                NamedKey::F2 => self.edit_config(),
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    /// Alt+1..8 switch to that tab and Alt+9 to the last one. Returns true when it switched.
    fn alt_digit_shortcut(&mut self, key: &Key) -> bool {
        if let Key::Character(c) = key {
            if let Some(d) = c.chars().next().and_then(|c| c.to_digit(10)) {
                let index = if d == 9 { self.tabs.len().saturating_sub(1) } else { (d as usize).wrapping_sub(1) };
                // Leave Alt+digit to the program unless there is a tab to switch to.
                if (1..=9).contains(&d) && self.tabs.len() > 1 && index < self.tabs.len() {
                    self.activate_tab(index);
                    return true;
                }
            }
        }
        false
    }

    /// Start another alphaterm window.
    fn open_new_window(&self) {
        if let Ok(exe) = std::env::current_exe() {
            // A window opened with --profile passes it on; otherwise the new window
            // starts with the default profile, which is this one.
            let args: Vec<&std::ffi::OsStr> = match &self.profile_pin {
                Some(p) => vec!["--profile".as_ref(), p.as_ref()],
                None => Vec::new(),
            };
            spawn_detached(exe.as_os_str().to_str().unwrap_or("alphaterm"), &args);
        }
    }

    pub fn toggle_shortcuts(&mut self) {
        self.shortcuts.open = !self.shortcuts.open;
        if self.shortcuts.open {
            self.settings.open = false;
        }
        self.shortcuts.scroll = 0.0;
        self.request_redraw();
    }
}
