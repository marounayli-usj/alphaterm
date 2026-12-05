//! Watching config.toml and applying changed settings to the window and its panes.

use std::time::{Duration, Instant};

use winit::event_loop::EventLoopProxy;

use super::helpers::{cursor_shape, spawn_detached, write_integration_files};
use super::App;
use crate::config::{self, Config, Theme};
use crate::font::Fonts;
use crate::pane::UserEvent;

/// Watches the config file and filters the change events it sends.
pub(super) struct ConfigWatch {
    _watcher: Option<notify::RecommendedWatcher>,
    /// Config-file change events caused by our own saves are ignored until then.
    ignore_until: Option<Instant>,
    last_reload: Option<Instant>,
}

impl ConfigWatch {
    pub(super) fn new(proxy: &EventLoopProxy<UserEvent>) -> ConfigWatch {
        ConfigWatch { _watcher: watch_config(proxy), ignore_until: None, last_reload: None }
    }

    /// Ignore change events for a moment, because we are about to write the file ourselves.
    pub(super) fn ignore_own_save(&mut self) {
        self.ignore_until = Some(Instant::now() + Duration::from_millis(1500));
    }
}

impl App {
    /// The config file changed on disk.
    pub(super) fn on_config_changed(&mut self) {
        if self.config_watch.ignore_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let recent = self.config_watch.last_reload.is_some_and(|t| t.elapsed() < Duration::from_millis(300));
        if !recent {
            self.config_watch.last_reload = Some(Instant::now());
            self.reload_config();
        }
    }

    pub(super) fn reload_config(&mut self) {
        let config = config::load(self.profile_pin.as_deref());
        self.apply_config(config);
        self.show_toast("Config reloaded");
    }

    /// Switch to new settings. Colors, fonts, cursor, blur and the folder panel change right
    /// away; the shell and scrollback apply to panes opened afterwards.
    pub(super) fn apply_config(&mut self, config: Config) {
        self.theme = Theme::from_config(&config.colors);
        let font_changed = config.font.family != self.config.font.family
            || config.font.size != self.config.font.size
            || config.font.ui_size != self.config.font.ui_size;
        let old = std::mem::replace(&mut self.config, config);
        if font_changed {
            let scale = self.scale;
            if let Ok(fonts) = Fonts::new(&self.config.font.family, self.config.font.size, self.config.font.ui_size, scale) {
                if let Some(renderer) = &mut self.renderer {
                    renderer.fonts = fonts;
                    renderer.clear_glyph_cache();
                }
            }
            self.font_size = self.config.font.size;
        }
        // Only follow folder-panel settings that changed, so a reload keeps a Ctrl+Shift+B toggle.
        let (new, old) = (&self.config.sidebar, &old.sidebar);
        let sidebar_shown = new.visible != old.visible && new.visible;
        if new.visible != old.visible {
            self.sidebar.visible = new.visible;
        }
        if new.width != old.width {
            self.sidebar.width = new.width;
        }
        if new.show_hidden != old.show_hidden {
            self.sidebar.show_hidden = new.show_hidden;
            self.sidebar.reload();
        }
        if self.config.shell.integration && self.integration == (None, None) {
            self.integration = write_integration_files();
        }
        if self.settings.open {
            self.settings.font_choices = config::monospace_families(&self.config.font.family);
        }
        if let Some(window) = &self.window {
            crate::platform::set_blur(window, self.config.window.blur);
        }
        self.refresh_pinned();
        self.apply_cursor();
        self.relayout();
        if sidebar_shown {
            self.focus_changed();
        }
    }

    /// Re-read the profiles that tabs were opened with, after the config changed. Panes whose
    /// profile is gone follow the window's again.
    fn refresh_pinned(&mut self) {
        let names: std::collections::BTreeSet<String> = self.panes.values().filter_map(|p| p.profile.clone()).collect();
        self.pinned.clear();
        let mut gone = Vec::new();
        for name in names {
            if name == self.config.profile {
                continue;
            }
            let cfg = config::load(Some(&name));
            if cfg.profile != name {
                gone.push(name);
                continue;
            }
            let theme = Theme::from_config(&cfg.colors);
            self.pinned.insert(name, (cfg, theme));
        }
        for pane in self.panes.values_mut() {
            if pane.profile.as_ref().is_some_and(|n| gone.contains(n)) {
                pane.profile = None;
            }
        }
        self.sync_panes();
    }

    /// Give every pane the colors and cursor of its profile (or the window's).
    pub(super) fn sync_panes(&mut self) {
        let base = crate::pane::term_config(self.config.scrollback, cursor_shape(&self.config), self.config.cursor.blink);
        for pane in self.panes.values_mut() {
            let own = pane.profile.as_deref().filter(|n| *n != self.config.profile).and_then(|n| self.pinned.get(n));
            let (theme, term_config) = match own {
                Some((cfg, theme)) => {
                    (Some(theme.clone()), crate::pane::term_config(cfg.scrollback, cursor_shape(cfg), cfg.cursor.blink))
                },
                None => (None, base.clone()),
            };
            {
                let mut st = pane.state.lock();
                st.theme = theme.clone().unwrap_or_else(|| self.theme.clone());
                st.term.set_options(term_config);
            }
            pane.theme = theme;
        }
    }

    /// Open config.toml in the system's editor, creating it from the defaults if needed.
    pub(super) fn edit_config(&mut self) {
        let path = config::config_path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, config::DEFAULT_CONFIG);
        }
        spawn_detached(crate::platform::opener(), &[path.as_os_str()]);
    }
}

fn watch_config(proxy: &EventLoopProxy<UserEvent>) -> Option<notify::RecommendedWatcher> {
    use notify::Watcher;
    let path = config::config_path();
    let dir = path.parent()?.to_path_buf();
    std::fs::create_dir_all(&dir).ok()?;
    let proxy = proxy.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else { return };
        let modified = matches!(event.kind, notify::EventKind::Create(_) | notify::EventKind::Modify(_));
        if modified && event.paths.iter().any(|p| p == &path) {
            let _ = proxy.send_event(UserEvent::ConfigChanged);
        }
    })
    .ok()?;
    watcher.watch(&dir, notify::RecursiveMode::NonRecursive).ok()?;
    Some(watcher)
}
