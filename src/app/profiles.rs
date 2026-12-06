//! Profiles: switching, creating, renaming and deleting them, and the profile menu.

use super::App;
use crate::config::{self, Theme};

impl App {
    /// Switch this window to profile `name` ("" for none) and make it the one new windows
    /// start with.
    pub(super) fn switch_profile(&mut self, name: String) {
        self.settings.editing = None;
        self.settings.confirm_delete = false;
        self.config_watch.ignore_own_save();
        self.profile_pin = match config::save_default_profile(&name) {
            Ok(()) => None,
            Err(err) => {
                log::error!("Could not save the profile choice: {err}");
                Some(name.clone())
            },
        };
        let config = config::load(Some(&name));
        let label = if config.profile.is_empty() { "Default".to_string() } else { config.profile.clone() };
        self.apply_config(config);
        self.show_toast(format!("Profile: {label}"));
    }

    /// Ctrl+Shift+P: Default, then each profile in file order.
    pub(super) fn cycle_profile(&mut self) {
        if self.config.profile_names.is_empty() {
            self.show_toast("No profiles yet: create one in the appearance panel");
            return;
        }
        let order: Vec<String> = std::iter::once(String::new()).chain(self.config.profile_names.iter().cloned()).collect();
        let current = order.iter().position(|n| *n == self.config.profile).unwrap_or(0);
        let next = order[(current + 1) % order.len()].clone();
        self.switch_profile(next);
    }

    /// Re-read the config for the active profile after writing one of its settings.
    pub(super) fn reload_active_profile(&mut self) {
        let name = self.config.profile.clone();
        self.apply_config(config::load(Some(&name)));
    }

    pub(super) fn rename_profile(&mut self, new: String) {
        let old = self.config.profile.clone();
        if old.is_empty() || new == old {
            return;
        }
        if new.is_empty() {
            self.show_toast("A profile needs a name");
            return;
        }
        let taken =
            new.eq_ignore_ascii_case("default") || self.config.profile_names.iter().any(|n| *n != old && n.eq_ignore_ascii_case(&new));
        if taken {
            self.show_toast(format!("There is already a profile named \u{201c}{new}\u{201d}"));
            return;
        }
        self.config_watch.ignore_own_save();
        if let Err(err) = config::rename_profile(&old, &new) {
            self.show_toast(format!("Could not rename the profile: {err}"));
            return;
        }
        if self.profile_pin.as_deref() == Some(old.as_str()) {
            self.profile_pin = Some(new.clone());
        }
        for pane in self.panes.values_mut() {
            if pane.profile.as_deref() == Some(old.as_str()) {
                pane.profile = Some(new.clone());
            }
        }
        self.apply_config(config::load(Some(&new)));
        self.show_toast(format!("Renamed to \u{201c}{new}\u{201d}"));
    }

    /// The first click asks for confirmation, the second deletes the active profile.
    pub(super) fn delete_profile(&mut self) {
        let name = self.config.profile.clone();
        if name.is_empty() {
            return;
        }
        if !self.settings.confirm_delete {
            self.settings.confirm_delete = true;
            self.request_redraw();
            return;
        }
        self.settings.confirm_delete = false;
        self.config_watch.ignore_own_save();
        if let Err(err) = config::delete_profile(&name) {
            self.show_toast(format!("Could not delete the profile: {err}"));
            return;
        }
        if self.profile_pin.is_some() {
            self.profile_pin = Some(String::new());
        }
        self.apply_config(config::load(Some("")));
        self.show_toast(format!("Deleted \u{201c}{name}\u{201d}"));
    }

    /// Save the current look as a new profile and switch to it.
    pub(super) fn new_profile(&mut self) {
        let name = config::new_profile_name(&self.config.profile_names);
        let previous = std::mem::replace(&mut self.config.profile, name.clone());
        // Without its section in the file there is no profile to switch to.
        if !self.save_appearance() {
            self.config.profile = previous;
            return;
        }
        self.switch_profile(name.clone());
        if self.config.profile == name {
            self.show_toast(format!("Created \u{201c}{name}\u{201d}. Rename it in config.toml (Ctrl+Shift+F2)"));
        }
    }

    /// The profile at row `n` of the profile menu: 0 is "Default", then each profile.
    pub fn menu_profile(&self, n: usize) -> Option<String> {
        if n == 0 { Some(String::new()) } else { self.config.profile_names.get(n - 1).cloned() }
    }

    /// Open or close the profile menu. Opening reads each profile's colors for its rows.
    pub(super) fn toggle_profile_menu(&mut self) {
        self.profile_menu.open = !self.profile_menu.open;
        if self.profile_menu.open {
            let names: Vec<String> = std::iter::once(String::new()).chain(self.config.profile_names.iter().cloned()).collect();
            self.profile_menu.looks = names
                .into_iter()
                .map(|name| {
                    let theme = if name == self.config.profile {
                        self.theme.clone()
                    } else {
                        Theme::from_config(&config::load(Some(&name)).colors)
                    };
                    (name, theme)
                })
                .collect();
        }
        self.request_redraw();
    }
}
