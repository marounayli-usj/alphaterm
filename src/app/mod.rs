//! Application state and winit event handling.

mod actions;
mod config_reload;
mod handler;
mod helpers;
mod hits;
mod keyboard;
mod mouse;
mod panes;
mod profiles;
mod settings;
mod state;
mod test_harness;
mod types;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use winit::event_loop::EventLoopProxy;
use winit::keyboard::ModifiersState;
use winit::window::Window;

use crate::blocks;
use crate::config::{Config, Theme};
use crate::font::{FontSize, Fonts, DEFAULT_FONT};
use crate::layout::{Rect, Tab};
use crate::links::Link;
use crate::pane::{Pane, PaneId, UserEvent};
use crate::renderer::Renderer;
use crate::sidebar::Sidebar;

use config_reload::ConfigWatch;
pub use helpers::grid_size;
use helpers::{shell_command, write_integration_files};
pub use state::{GitStatus, ProfileMenu, SettingsPanel, ShortcutsPanel};
use test_harness::TestHarness;
pub use types::{DropAction, Field, FrameLayout, Hit, HitRegion, Mouse, Slider, Toast, CURSOR_SHAPES};

pub struct App {
    pub config: Config,
    pub theme: Theme,
    pub proxy: EventLoopProxy<UserEvent>,
    pub window: Option<Arc<Window>>,
    pub renderer: Option<Renderer>,
    clipboard: Option<crate::clipboard::Clipboard>,
    pub tabs: Vec<Tab>,
    pub active: usize,
    pub panes: HashMap<PaneId, Pane>,
    next_id: u64,
    pub sidebar: Sidebar,
    pub git: GitStatus,
    pub scale: f32,
    pub font_size: f32,
    pub modifiers: ModifiersState,
    pub mouse: Mouse,
    pub hits: Vec<HitRegion>,
    pub frame: FrameLayout,
    /// Screen row to grid line mapping of each visible pane, from the last frame.
    pub row_maps: HashMap<PaneId, Vec<blocks::RowSource>>,
    /// Script given on the command line (e.g. a .sh file opened from the file manager).
    startup_script: Option<PathBuf>,
    /// Command to type once the pane's shell shows its first prompt.
    pending_command: Option<(PaneId, String, Instant)>,
    /// Input that was typed at the prompt before a silent folder change, to restore once the
    /// new prompt is shown.
    retype: Option<(PaneId, String)>,
    pub settings: SettingsPanel,
    /// Watching config.toml for changes made outside the app.
    config_watch: ConfigWatch,
    pub shortcuts: ShortcutsPanel,
    pub blink_epoch: Instant,
    blink_phase: u128,
    pub toast: Option<Toast>,
    /// Shell integration scripts: (bash, PowerShell).
    integration: (Option<PathBuf>, Option<PathBuf>),
    /// Profile given with `--profile`, used on reloads instead of the file's `profile` key
    /// until another profile is picked in this window.
    profile_pin: Option<String>,
    pub profile_menu: ProfileMenu,
    /// Settings and colors of the profiles that tabs were opened with, by name ("" for the
    /// base settings). The window's own profile is not in here: those panes use `config`.
    pinned: HashMap<String, (Config, Theme)>,
    pub hover_link: Option<(PaneId, Link)>,
    pub resized_at: Option<Instant>,
    pub window_focused: bool,
    should_exit: bool,
    /// Automated test steps and screenshot, driven by environment variables.
    test: TestHarness,
    window_title: String,
}

impl App {
    pub fn new(config: Config, proxy: EventLoopProxy<UserEvent>, script: Option<PathBuf>, profile_pin: Option<String>) -> App {
        let theme = Theme::from_config(&config.colors);
        let sidebar = Sidebar::new(config.sidebar.visible, config.sidebar.width, config.sidebar.show_hidden);
        let integration = if config.shell.integration { write_integration_files() } else { (None, None) };
        let now = Instant::now();
        let proxy_for_watch = proxy.clone();
        let test = TestHarness::from_env(now);
        App {
            font_size: config.font.size,
            git: GitStatus::new(proxy.clone()),
            config,
            theme,
            proxy,
            window: None,
            renderer: None,
            clipboard: None,
            tabs: Vec::new(),
            active: 0,
            panes: HashMap::new(),
            next_id: 1,
            sidebar,
            scale: 1.0,
            modifiers: ModifiersState::empty(),
            mouse: Mouse::default(),
            hits: Vec::new(),
            frame: FrameLayout::default(),
            row_maps: HashMap::new(),
            startup_script: script,
            pending_command: None,
            retype: None,
            settings: SettingsPanel::default(),
            shortcuts: ShortcutsPanel::default(),
            blink_epoch: now,
            blink_phase: 0,
            toast: None,
            integration,
            profile_pin,
            profile_menu: ProfileMenu::default(),
            pinned: HashMap::new(),
            hover_link: None,
            resized_at: None,
            window_focused: true,
            should_exit: false,
            config_watch: ConfigWatch::new(&proxy_for_watch),
            window_title: String::new(),
            test,
        }
    }

    // ------------------------------------------------------------------ helpers

    fn request_redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    pub fn fonts(&self) -> &Fonts {
        &self.renderer.as_ref().expect("renderer").fonts
    }

    pub fn focused_pane_id(&self) -> Option<PaneId> {
        self.tabs.get(self.active).map(|t| t.focused)
    }

    pub fn focused_pane(&self) -> Option<&Pane> {
        self.panes.get(&self.focused_pane_id()?)
    }

    pub fn show_toast(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast { text: text.into(), until: Instant::now() + Duration::from_millis(2600) });
        self.request_redraw();
    }

    pub fn padding(&self) -> f32 {
        (self.config.window.padding * self.scale).round()
    }

    pub fn shell(&self) -> String {
        shell_command(&self.config).0
    }

    /// Cell metrics of a pane's font.
    fn pane_metrics(&self, id: PaneId) -> Option<crate::font::CellMetrics> {
        let font = self.panes.get(&id).map_or(DEFAULT_FONT, |p| p.font);
        Some(self.renderer.as_ref()?.fonts.metrics(font))
    }

    // ------------------------------------------------------------------ layout

    /// Recompute the window layout and resize all panes of the active tab to fit.
    pub fn relayout(&mut self) {
        let Some(window) = &self.window else { return };
        let Some(renderer) = &self.renderer else { return };
        let size = window.inner_size();
        let (w, h) = (size.width as f32, size.height as f32);
        let s = self.scale;
        let ui = renderer.fonts.metrics(FontSize::Ui);
        let tabbar_h = (ui.height + 20.0 * s).round();
        let status_h = (ui.height + 10.0 * s).round();
        let tabbar = Rect::new(0.0, 0.0, w, tabbar_h);
        let status = Rect::new(0.0, h - status_h, w, status_h);
        let body = Rect::new(0.0, tabbar_h, w, (h - tabbar_h - status_h).max(1.0));
        let (sidebar, content) = if self.sidebar.visible && w > 500.0 * s {
            let sw = (self.sidebar.width * s).round().clamp(140.0 * s, w * 0.5);
            (
                Some(Rect::new(w - sw, body.y, sw, body.h)),
                Rect::new(0.0, body.y, w - sw, body.h),
            )
        } else {
            (None, body)
        };

        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        if let Some(tab) = self.tabs.get(self.active) {
            tab.root.layout(content, &mut panes, &mut dividers);
        }
        self.frame = FrameLayout { width: w, height: h, tabbar, status, sidebar, content, panes, dividers };

        let pad = self.padding();
        let zoom = self.font_size - self.config.font.size;
        let pane_rects = self.frame.panes.clone();
        let Some(renderer) = &mut self.renderer else { return };
        for (id, rect) in pane_rects {
            let Some(pane) = self.panes.get_mut(&id) else { continue };
            // A pane opened with another profile uses that profile's font, zoomed along.
            let own = pane.profile.as_deref().filter(|n| *n != self.config.profile).and_then(|n| self.pinned.get(n));
            pane.font = match own {
                Some((cfg, _)) => renderer.fonts.terminal_font(&cfg.font.family, cfg.font.size + zoom),
                None => DEFAULT_FONT,
            };
            let term = renderer.fonts.metrics(pane.font);
            let size = grid_size(rect, pad, term.width, term.height);
            {
                let mut st = pane.state.lock();
                st.images.cell_width = term.width;
                st.images.cell_height = term.height;
            }
            if pane.size != size {
                pane.resize(size);
                self.resized_at = Some(Instant::now());
            }
        }
        self.request_redraw();
    }

    fn pane_rect(&self, id: PaneId) -> Option<Rect> {
        self.frame.panes.iter().find(|(p, _)| *p == id).map(|(_, r)| *r)
    }
}
