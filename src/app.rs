//! Application state and winit event handling.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{ClipboardType, TermMode};
use alacritty_terminal::vte::ansi::CursorShape;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton as WinitButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{CursorIcon, ResizeDirection, Window, WindowId};

use crate::blocks;
use crate::config::{self, Config, Theme};
use crate::font::{FontSize, Fonts, DEFAULT_FONT};
use crate::git::{GitInfo, GitWorker};
use crate::input::{self, MouseButton};
use crate::layout::{Axis, Divider, Node, Rect, Tab};
use crate::links::{self, Link, LinkTarget};
use crate::pane::{GridSize, Pane, PaneId, ShellKind, SpawnOptions, UserEvent};
use crate::renderer::Renderer;
use crate::sidebar::Sidebar;

/// Clickable things registered while drawing a frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Hit {
    Tab(usize),
    TabClose(usize),
    NewTab,
    SidebarToggle,
    Minimize,
    Maximize,
    Close,
    SidebarRow(usize),
    SidebarHandle,
    /// Open the panel's folder in the file manager.
    SidebarOpenDir,
    BlockCopy { pane: PaneId, block: u32 },
    BlockToggle { pane: PaneId, block: u32 },
    ShortcutsToggle,
    ShortcutsClose,
    SettingsToggle,
    SettingsClose,
    /// The open appearance panel; swallows clicks.
    SettingsPanel,
    SettingsTheme(usize),
    SettingsFont(usize),
    SettingsSlider(Slider),
    SettingsBlur,
    SettingsBlink,
    SettingsCursor(usize),
    SettingsAccent(usize),
    SettingsReset,
    /// A profile chip: 0 is "Default" (no profile), then `config.profile_names` in order.
    SettingsProfile(usize),
    SettingsNewProfile,
    SettingsDeleteProfile,
    SettingsField(Field),
    SettingsFolderPanel,
    /// The open shortcuts panel; swallows clicks.
    ShortcutsPanel,
    /// The arrow next to the new-tab button.
    ProfileMenu,
    /// A row of the profile menu: 0 is "Default" (no profile), then `config.profile_names`.
    ProfileMenuOpen(usize),
    ProfileMenuEdit,
}

#[derive(Debug, Clone)]
pub struct HitRegion {
    pub rect: Rect,
    pub hit: Hit,
}

#[derive(Debug, Clone, Default)]
pub struct FrameLayout {
    pub width: f32,
    pub height: f32,
    pub tabbar: Rect,
    pub status: Rect,
    pub sidebar: Option<Rect>,
    pub content: Rect,
    pub panes: Vec<(PaneId, Rect)>,
    pub dividers: Vec<Divider>,
}

/// Sliders in the appearance panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slider {
    FontSize,
    Opacity,
    Padding,
}

impl Slider {
    /// Minimum, maximum and step.
    pub fn range(self) -> (f32, f32, f32) {
        match self {
            Slider::FontSize => (7.0, 20.0, 0.5),
            Slider::Opacity => (0.4, 1.0, 0.01),
            Slider::Padding => (0.0, 32.0, 1.0),
        }
    }
}

/// Text fields in the appearance panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    ProfileName,
    Shell,
}

/// The text field being typed in. `cursor` is a byte offset on a char boundary.
#[derive(Debug, Clone)]
pub struct TextEdit {
    pub field: Field,
    pub text: String,
    pub cursor: usize,
}

impl TextEdit {
    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    fn prev(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self) -> usize {
        self.text[self.cursor..].chars().next().map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    fn backspace(&mut self, word: bool) {
        let mut start = self.prev();
        if word {
            let head = self.text[..self.cursor].trim_end();
            start = head.rfind(|c: char| c.is_whitespace() || c == '/').map_or(0, |i| i + 1);
        }
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    fn delete(&mut self) {
        let end = self.next();
        self.text.replace_range(self.cursor..end, "");
    }

    /// Put the cursor before the `n`th character.
    pub fn set_cursor_char(&mut self, n: usize) {
        self.cursor = self.text.char_indices().nth(n).map_or(self.text.len(), |(i, _)| i);
    }
}

pub const CURSOR_SHAPES: [(&str, &str); 3] = [("beam", "Beam"), ("block", "Block"), ("underline", "Underline")];

/// A folder-panel entry being dragged toward a pane.
#[derive(Debug, Clone)]
pub struct EntryDrag {
    pub entry: crate::sidebar::Entry,
    /// Whether the entry is a text file (checked once when the drag starts).
    pub text: bool,
    origin: (f32, f32),
    /// Becomes true once the mouse moved far enough; until then a release is a click.
    pub moving: bool,
}

/// What dropping the dragged entry on a pane would do.
#[derive(Debug, Clone, PartialEq)]
pub enum DropAction {
    Edit(String),
    Cd,
    NotText,
}

enum Drag {
    Entry(EntryDrag),
    Slider(Slider),
    Selection(PaneId),
    Divider { path: Vec<u8>, axis: Axis, parent: Rect },
    Sidebar,
    Report(PaneId, MouseButton),
}

#[derive(Default)]
pub struct Mouse {
    pub pos: (f32, f32),
    pub inside: bool,
    drag: Option<Drag>,
    last_click: Option<(Instant, (f32, f32), u8)>,
    pixel_scroll: f32,
    /// Last cell reported for mouse motion; xterm only reports when the cell changes.
    last_motion: Option<(PaneId, usize, usize)>,
}

pub struct Toast {
    pub text: String,
    pub until: Instant,
}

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
    git: GitWorker,
    pub git_info: Option<(PathBuf, GitInfo)>,
    last_git_request: Option<Instant>,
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
    pub show_settings: bool,
    pub settings_rect: Option<Rect>,
    pub settings_scroll: f32,
    /// Font families offered in the appearance panel, detected when it opens.
    pub font_choices: Vec<String>,
    /// The appearance-panel text field being edited; it takes all keyboard input.
    pub editing: Option<TextEdit>,
    /// Where each text field's text started last frame, for placing the cursor on a click.
    pub field_origins: Vec<(Field, f32)>,
    /// "Delete profile" was clicked once; the next click deletes.
    pub confirm_delete: bool,
    /// Slider tracks drawn last frame, for mapping clicks and drags to values.
    pub slider_tracks: Vec<(Slider, Rect)>,
    /// Config-file change events caused by our own saves are ignored until then.
    ignore_config_until: Option<Instant>,
    pub show_shortcuts: bool,
    pub shortcuts_scroll: f32,
    /// Where the shortcuts panel was drawn last frame.
    pub shortcuts_rect: Option<Rect>,
    pub blink_epoch: Instant,
    blink_phase: u128,
    pub toast: Option<Toast>,
    /// Shell integration scripts: (bash, PowerShell).
    integration: (Option<PathBuf>, Option<PathBuf>),
    /// Profile given with `--profile`, used on reloads instead of the file's `profile` key
    /// until another profile is picked in this window.
    profile_pin: Option<String>,
    /// The profile menu under the new-tab arrow is open.
    pub profile_menu: bool,
    /// The menu's rows ("" for Default) with each profile's colors, read when it opens.
    pub menu_looks: Vec<(String, Theme)>,
    /// Settings and colors of the profiles that tabs were opened with, by name ("" for the
    /// base settings). The window's own profile is not in here: those panes use `config`.
    pinned: HashMap<String, (Config, Theme)>,
    pub hover_link: Option<(PaneId, Link)>,
    pub resized_at: Option<Instant>,
    pub window_focused: bool,
    should_exit: bool,
    /// Automated test steps from ALPHATERM_TEST_SCRIPT (or ALPHATERM_TEST_INPUT), run one by one.
    test_steps: std::collections::VecDeque<String>,
    _config_watcher: Option<notify::RecommendedWatcher>,
    window_title: String,
    last_config_reload: Option<Instant>,
    next_test_step: Instant,
    screenshot: Option<(PathBuf, Instant)>,
}

impl App {
    pub fn new(config: Config, proxy: EventLoopProxy<UserEvent>, script: Option<PathBuf>, profile_pin: Option<String>) -> App {
        let theme = Theme::from_config(&config.colors);
        let sidebar = Sidebar::new(config.sidebar.visible, config.sidebar.width, config.sidebar.show_hidden);
        let integration = if config.shell.integration { write_integration_files() } else { (None, None) };
        let now = Instant::now();
        let proxy_for_watch = proxy.clone();
        let mut test_steps: std::collections::VecDeque<String> = std::env::var("ALPHATERM_TEST_SCRIPT")
            .map(|s| s.split(" ;; ").map(str::to_string).collect())
            .unwrap_or_default();
        if let Ok(text) = std::env::var("ALPHATERM_TEST_INPUT") {
            test_steps.push_back(format!("type {text}"));
        }
        let screenshot = std::env::var("ALPHATERM_SCREENSHOT").ok().map(|p| {
            let delay = std::env::var("ALPHATERM_SCREENSHOT_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(3000);
            (PathBuf::from(p), now + Duration::from_millis(delay))
        });
        App {
            font_size: config.font.size,
            git: GitWorker::new(proxy.clone()),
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
            git_info: None,
            last_git_request: None,
            scale: 1.0,
            modifiers: ModifiersState::empty(),
            mouse: Mouse::default(),
            hits: Vec::new(),
            frame: FrameLayout::default(),
            row_maps: HashMap::new(),
            startup_script: script,
            pending_command: None,
            retype: None,
            show_settings: false,
            settings_rect: None,
            settings_scroll: 0.0,
            font_choices: Vec::new(),
            editing: None,
            field_origins: Vec::new(),
            confirm_delete: false,
            slider_tracks: Vec::new(),
            ignore_config_until: None,
            show_shortcuts: false,
            shortcuts_scroll: 0.0,
            shortcuts_rect: None,
            blink_epoch: now,
            blink_phase: 0,
            toast: None,
            integration,
            profile_pin,
            profile_menu: false,
            menu_looks: Vec::new(),
            pinned: HashMap::new(),
            hover_link: None,
            resized_at: None,
            window_focused: true,
            should_exit: false,
            test_steps,
            _config_watcher: watch_config(&proxy_for_watch),
            window_title: String::new(),
            last_config_reload: None,
            next_test_step: now + Duration::from_millis(1200),
            screenshot,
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

    // ------------------------------------------------------------------ panes & tabs

    /// Start a pane. `profile` is the profile it is opened with ("" for the base settings), or
    /// `None` to follow the window's profile.
    fn spawn_pane(&mut self, cwd: Option<PathBuf>, estimate: Rect, profile: Option<String>) -> Option<PaneId> {
        self.renderer.as_ref()?;
        if let Some(name) = profile.as_deref().filter(|n| *n != self.config.profile) {
            if !self.pinned.contains_key(name) {
                let cfg = config::load(Some(name));
                if cfg.profile != name {
                    self.show_toast(format!("Unknown profile \u{201c}{name}\u{201d}"));
                    return None;
                }
                if cfg.shell.integration && self.integration == (None, None) {
                    self.integration = write_integration_files();
                }
                let theme = Theme::from_config(&cfg.colors);
                self.pinned.insert(name.to_string(), (cfg, theme));
            }
        }
        let own = profile.as_deref().filter(|n| *n != self.config.profile).and_then(|n| self.pinned.get(n)).cloned();
        let (cfg, theme) = own.clone().unwrap_or_else(|| (self.config.clone(), self.theme.clone()));
        let zoom = self.font_size - self.config.font.size;
        let pad = self.padding();
        let renderer = self.renderer.as_mut()?;
        let font = if own.is_some() { renderer.fonts.terminal_font(&cfg.font.family, cfg.font.size + zoom) } else { DEFAULT_FONT };
        let term = renderer.fonts.metrics(font);
        let size = grid_size(estimate, pad, term.width, term.height);
        let id = self.next_id;
        self.next_id += 1;
        let (shell, args) = shell_command(&cfg);
        let opts = SpawnOptions {
            shell: &shell,
            args: &args,
            integration: match ShellKind::of(&shell) {
                _ if !cfg.shell.integration => None,
                ShellKind::Bash => self.integration.0.as_deref(),
                ShellKind::PowerShell => self.integration.1.as_deref(),
                ShellKind::Other => None,
            },
            cwd: cwd.as_deref(),
            scrollback: cfg.scrollback,
            cursor_shape: cursor_shape(&cfg),
            cursor_blink: cfg.cursor.blink,
            theme,
        };
        match Pane::spawn(id, &opts, size, self.proxy.clone()) {
            Ok(mut pane) => {
                pane.profile = profile;
                pane.theme = own.map(|(_, theme)| theme);
                pane.font = font;
                {
                    let mut st = pane.state.lock();
                    st.images.cell_width = term.width;
                    st.images.cell_height = term.height;
                }
                self.panes.insert(id, pane);
                Some(id)
            },
            Err(err) => {
                log::error!("{err}");
                self.show_toast(err);
                None
            },
        }
    }

    /// Open a tab in the script's folder and run it there. The shell stays open afterwards so
    /// the output can be read.
    fn run_script(&mut self, script: &Path) {
        let Some(id) = self.spawn_pane(script.parent().map(Path::to_path_buf), self.frame.content, None) else { return };
        self.tabs.push(Tab { root: Node::Leaf(id), focused: id, attention: None });
        self.active = self.tabs.len() - 1;
        self.relayout();
        self.focus_changed();

        let kind = self.panes.get(&id).map_or(ShellKind::Other, |p| p.kind);
        let quoted = shell_quote(kind, &script.to_string_lossy());
        let command = if kind == ShellKind::PowerShell {
            format!("& {quoted}")
        } else {
            // Executable scripts run through their shebang; others through bash.
            #[cfg(unix)]
            let executable = {
                use std::os::unix::fs::PermissionsExt;
                std::fs::metadata(script).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
            };
            #[cfg(not(unix))]
            let executable = false;
            if executable { quoted } else { format!("bash {quoted}") }
        };
        // Typed once the first prompt appears, so the tty doesn't echo it ahead of the prompt.
        self.pending_command = Some((id, format!("{command}\r"), Instant::now()));
    }

    /// The entry being dragged, once the mouse has actually moved.
    pub fn entry_drag(&self) -> Option<&EntryDrag> {
        match &self.mouse.drag {
            Some(Drag::Entry(drag)) if drag.moving => Some(drag),
            _ => None,
        }
    }

    pub fn entry_drop_action(&self) -> Option<DropAction> {
        let drag = self.entry_drag()?;
        Some(if drag.entry.is_dir {
            DropAction::Cd
        } else if drag.text {
            DropAction::Edit(self.editor())
        } else {
            DropAction::NotText
        })
    }

    /// Terminal editor for dropped files.
    pub fn editor(&self) -> String {
        let configured = self.config.sidebar.editor.trim();
        if !configured.is_empty() {
            return configured.to_string();
        }
        for var in ["VISUAL", "EDITOR"] {
            if let Some(v) = std::env::var(var).ok().filter(|v| !v.trim().is_empty()) {
                return v;
            }
        }
        // `edit` is Microsoft's terminal editor, shipped with recent Windows 11.
        let candidates: &[&str] = if cfg!(windows) { &["edit", "nano", "vim", "notepad"] } else { &["nano", "vim", "vi"] };
        candidates.iter().copied().find(|e| which(e)).unwrap_or(candidates[candidates.len() - 1]).to_string()
    }

    /// Drop a folder-panel entry on a pane: edit text files, `cd` into folders.
    fn drop_entry(&mut self, id: PaneId, drag: &EntryDrag) {
        self.focus_pane(id);
        let name = drag.entry.name.clone();
        if drag.entry.is_dir {
            let path = drag.entry.path.clone();
            self.cd_focused(&path);
            return;
        }
        if !drag.text {
            self.show_toast(format!("{name} isn't a text file"));
            return;
        }
        let Some(pane) = self.panes.get(&id) else { return };
        let command = format!("{} {}", self.editor(), shell_quote(pane.kind, &drag.entry.path.to_string_lossy()));
        if pane.shell_is_idle() {
            let typed = typed_input(&pane.state.lock());
            pane.state.lock().term.scroll_display(Scroll::Bottom);
            pane.write(format!("{}{command}\r", clear_line(pane.kind)));
            if !typed.is_empty() {
                // Put back what was typed once the editor exits and the prompt returns.
                self.retype = Some((id, typed));
            }
        } else {
            // The pane is busy: open the file in a new tab in its folder instead.
            let dir = drag.entry.path.parent().map(Path::to_path_buf);
            // Keep the pane's profile, so the editor looks like the pane it was dropped on.
            let profile = self.panes.get(&id).and_then(|p| p.profile.clone());
            let Some(new) = self.spawn_pane(dir, self.frame.content, profile) else { return };
            self.tabs.push(Tab { root: Node::Leaf(new), focused: new, attention: None });
            self.active = self.tabs.len() - 1;
            self.relayout();
            self.focus_changed();
            self.pending_command = Some((new, format!("{command}\r"), Instant::now()));
        }
    }

    fn send_pending_command(&mut self) {
        if let Some((id, command, _)) = self.pending_command.take() {
            if let Some(pane) = self.panes.get(&id) {
                pane.write(command);
            }
        }
    }

    pub fn new_tab(&mut self) {
        self.new_tab_with(None);
    }

    /// Open a tab with a profile ("" for the base settings), or `None` for the window's.
    pub fn new_tab_with(&mut self, profile: Option<String>) {
        let cwd = self.focused_pane().and_then(|p| p.cwd());
        let estimate = self.frame.content;
        let Some(id) = self.spawn_pane(cwd, estimate, profile) else { return };
        self.tabs.push(Tab { root: Node::Leaf(id), focused: id, attention: None });
        self.active = self.tabs.len() - 1;
        self.relayout();
        self.focus_changed();
    }

    pub fn split(&mut self, axis: Option<Axis>) {
        let Some(focused) = self.focused_pane_id() else { return };
        let rect = self.pane_rect(focused).unwrap_or(self.frame.content);
        let axis = axis.unwrap_or(if rect.w > rect.h * 1.6 { Axis::Horizontal } else { Axis::Vertical });
        let cwd = self.focused_pane().and_then(|p| p.cwd());
        let half = match axis {
            Axis::Horizontal => Rect::new(rect.x, rect.y, rect.w / 2.0, rect.h),
            Axis::Vertical => Rect::new(rect.x, rect.y, rect.w, rect.h / 2.0),
        };
        // The new pane keeps the profile of the one it splits.
        let profile = self.focused_pane().and_then(|p| p.profile.clone());
        let Some(id) = self.spawn_pane(cwd, half, profile) else { return };
        let tab = &mut self.tabs[self.active];
        tab.root.split(focused, id, axis);
        tab.focused = id;
        self.relayout();
        self.focus_changed();
    }

    pub fn close_pane(&mut self, id: PaneId) {
        let Some(tab_index) = self.tabs.iter().position(|t| t.root.leaves().contains(&id)) else {
            self.panes.remove(&id);
            return;
        };
        let tab = &mut self.tabs[tab_index];
        if matches!(tab.root, Node::Leaf(_)) {
            self.tabs.remove(tab_index);
            if self.active >= tab_index && self.active > 0 {
                self.active -= 1;
            }
        } else {
            tab.root.remove(id);
            if tab.focused == id {
                tab.focused = tab.root.leaves()[0];
            }
        }
        self.panes.remove(&id);
        if self.tabs.is_empty() {
            self.should_exit = true;
            return;
        }
        self.active = self.active.min(self.tabs.len() - 1);
        self.relayout();
        self.focus_changed();
    }

    pub fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let tab = self.tabs.remove(index);
        for id in tab.root.leaves() {
            self.panes.remove(&id);
        }
        if self.tabs.is_empty() {
            self.should_exit = true;
            return;
        }
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.relayout();
        self.focus_changed();
    }

    pub fn activate_tab(&mut self, index: usize) {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            self.tabs[index].attention = None;
            self.relayout();
            self.focus_changed();
        }
    }

    fn move_tab(&mut self, delta: i32) {
        let n = self.tabs.len() as i32;
        if n < 2 {
            return;
        }
        let to = (self.active as i32 + delta).rem_euclid(n) as usize;
        let tab = self.tabs.remove(self.active);
        self.tabs.insert(to, tab);
        self.active = to;
        self.request_redraw();
    }

    fn focus_pane(&mut self, id: PaneId) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if tab.focused != id && tab.root.leaves().contains(&id) {
            let old = tab.focused;
            tab.focused = id;
            self.report_focus(old, false);
            self.report_focus(id, true);
            self.focus_changed();
        }
    }

    fn cycle_pane(&mut self, delta: i32) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let leaves = tab.root.leaves();
        let Some(pos) = leaves.iter().position(|&id| id == tab.focused) else { return };
        let next = leaves[(pos as i32 + delta).rem_euclid(leaves.len() as i32) as usize];
        self.focus_pane(next);
    }

    fn report_focus(&self, id: PaneId, focused: bool) {
        if let Some(pane) = self.panes.get(&id) {
            if pane.state.lock().term.mode().contains(TermMode::FOCUS_IN_OUT) {
                pane.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
            }
        }
    }

    /// The focused pane changed or its directory changed: update the sidebar and git status.
    pub fn focus_changed(&mut self) {
        self.blink_epoch = Instant::now();
        if let Some(cwd) = self.focused_pane().and_then(|p| p.cwd()) {
            self.sidebar.set_dir(cwd.clone(), &self.proxy);
            self.request_git(cwd);
        }
        self.request_redraw();
    }

    fn request_git(&mut self, dir: PathBuf) {
        self.last_git_request = Some(Instant::now());
        self.git.request(dir);
    }

    // ------------------------------------------------------------------ clipboard

    fn clipboard_store(&self, ty: ClipboardType, text: &str) {
        if let Some(cb) = &self.clipboard {
            cb.store(ty, text);
        }
    }

    fn clipboard_load(&self, ty: ClipboardType) -> String {
        self.clipboard.as_ref().map(|cb| cb.load(ty)).unwrap_or_default()
    }

    fn paste(&mut self, ty: ClipboardType) {
        let text = self.clipboard_load(ty);
        if text.is_empty() {
            return;
        }
        let Some(pane) = self.focused_pane() else { return };
        let mode = {
            let mut st = pane.state.lock();
            st.term.scroll_display(Scroll::Bottom);
            *st.term.mode()
        };
        pane.write(input::paste_bytes(&text, mode));
    }

    fn copy_selection(&mut self, ty: ClipboardType) -> bool {
        let Some(pane) = self.focused_pane() else { return false };
        let text = pane.state.lock().term.selection_to_string();
        match text {
            Some(text) if !text.is_empty() => {
                self.clipboard_store(ty, &text);
                true
            },
            _ => false,
        }
    }

    // ------------------------------------------------------------------ actions

    /// `cd` the focused shell into `dir`, if it is sitting at a prompt.
    pub fn cd_focused(&mut self, dir: &Path) {
        let Some(pane) = self.focused_pane() else { return };
        if !pane.shell_is_idle() {
            let prog = pane.foreground_program().unwrap_or_else(|| "a program".into());
            self.show_toast(format!("Can't change folder while {prog} is running"));
            return;
        }
        // With the shell integration, change folder through a hidden key binding so no `cd`
        // command shows up in the terminal; otherwise type the command.
        let kind = pane.kind;
        let silent = {
            let mut st = pane.state.lock();
            st.term.scroll_display(Scroll::Bottom);
            kind != ShellKind::Other && self.config.shell.integration && st.blocks.active
        };
        let target_file = pane.shell_pid.map(|pid| runtime_dir().join(format!("cd-{pid}")));
        match target_file {
            Some(file) if silent && kind == ShellKind::PowerShell && std::fs::write(&file, dir.as_os_str().as_encoded_bytes()).is_ok() => {
                // PSReadLine changes folder and redraws the prompt in place, keeping typed input.
                // The key is Ctrl+Alt+Shift+F12.
                pane.write(b"\x1b[24;8~".to_vec());
            },
            Some(file) if silent && std::fs::write(&file, dir.as_os_str().as_encoded_bytes()).is_ok() => {
                let typed = {
                    let mut st = pane.state.lock();
                    st.replace_prompt = true;
                    typed_input(&st)
                };
                let id = self.focused_pane_id().unwrap_or_default();
                if !typed.is_empty() {
                    self.retype = Some((id, typed));
                }
                // Clear the line, run the hidden binding, then submit the empty line for a new prompt.
                if let Some(pane) = self.focused_pane() {
                    pane.write(b"\x05\x15\x1b[9999~\r".to_vec());
                }
            },
            _ => {
                let quoted = shell_quote(kind, &dir.to_string_lossy());
                let command = if kind == ShellKind::PowerShell { format!("Set-Location -LiteralPath {quoted}") } else { format!(" cd -- {quoted}") };
                pane.write(format!("{}{command}\r", clear_line(kind)));
            },
        }
    }

    fn open_in_file_manager(&mut self, dir: &Path) {
        let program = self.config.sidebar.file_manager.clone();
        if !program.is_empty() && which(&program) {
            spawn_detached(&program, &[dir.as_os_str()]);
        } else {
            spawn_detached(crate::platform::opener(), &[dir.as_os_str()]);
        }
    }

    pub fn open_path(&mut self, path: &Path) {
        spawn_detached(crate::platform::opener(), &[path.as_os_str()]);
    }

    fn open_link(&mut self, link: &Link) {
        match &link.target {
            LinkTarget::Url(url) => spawn_detached(crate::platform::opener(), &[std::ffi::OsStr::new(url)]),
            LinkTarget::Dir(dir) => {
                let idle = self.focused_pane().is_some_and(|p| p.shell_is_idle());
                if idle {
                    let dir = dir.clone();
                    self.cd_focused(&dir);
                } else {
                    spawn_detached(crate::platform::opener(), &[dir.as_os_str()]);
                }
            },
            LinkTarget::File { path, line, column } => match line {
                Some(line) if which("code") => {
                    let target = match column {
                        Some(col) => format!("{}:{line}:{col}", path.display()),
                        None => format!("{}:{line}", path.display()),
                    };
                    spawn_detached("code", &[std::ffi::OsStr::new("-g"), std::ffi::OsStr::new(&target)]);
                },
                _ => spawn_detached(crate::platform::opener(), &[path.as_os_str()]),
            },
        }
    }

    fn copy_block_output(&mut self, pane_id: PaneId, block: Option<u32>) {
        let Some(pane) = self.panes.get(&pane_id) else { return };
        let text = {
            let st = pane.state.lock();
            let term = &st.term;
            let bottom = term.grid().bottommost_line();
            let id = match block {
                Some(id) => Some(id),
                // The most recent finished block.
                None => st
                    .blocks
                    .map
                    .values()
                    .filter(|b| b.state == blocks::BlockState::Done)
                    .map(|b| b.id)
                    .max(),
            };
            id.and_then(|id| {
                let mark = blocks::find_mark(term, id, bottom, usize::MAX)?;
                let spans = blocks::spans_in_range(term, &st.blocks, mark, mark);
                let span = spans.into_iter().find(|s| s.id == id)?;
                blocks::output_text(term, &span)
            })
        };
        match text {
            Some(text) if !text.is_empty() => {
                let lines = text.lines().count();
                self.clipboard_store(ClipboardType::Clipboard, &text);
                self.show_toast(format!("Copied {lines} line{} of output", if lines == 1 { "" } else { "s" }));
            },
            Some(_) => self.show_toast("That command printed nothing"),
            None => self.show_toast("No command output to copy"),
        }
    }

    fn jump_prompt(&mut self, direction: i32) {
        let Some(pane) = self.focused_pane() else { return };
        let mut guard = pane.state.lock();
        let st = &mut *guard;
        if st.term.mode().contains(TermMode::ALT_SCREEN) {
            return;
        }
        let prompts = blocks::all_prompt_lines(&st.term, &st.blocks);
        let offset = st.term.grid().display_offset() as i32;
        let top = -offset;
        let target = if direction < 0 {
            prompts.iter().rev().find(|l| l.0 < top).copied()
        } else {
            prompts.iter().find(|l| l.0 > top).copied()
        };
        match target {
            Some(line) => {
                let new_offset = (-line.0).max(0);
                st.term.scroll_display(Scroll::Delta(new_offset - offset));
            },
            None if direction > 0 => st.term.scroll_display(Scroll::Bottom),
            None => {},
        }
        drop(guard);
        self.request_redraw();
    }

    fn change_font_size(&mut self, size: f32) {
        let size = size.clamp(5.0, 40.0);
        self.font_size = size;
        let ui = self.config.font.ui_size + (size - self.config.font.size);
        let scale = self.scale;
        if let Some(renderer) = &mut self.renderer {
            if let Err(err) = renderer.fonts.resize(size, ui.max(5.0), scale) {
                log::error!("Font resize failed: {err}");
            }
            renderer.clear_glyph_cache();
        }
        self.relayout();
    }

    fn reload_config(&mut self) {
        let config = config::load(self.profile_pin.as_deref());
        self.apply_config(config);
        self.show_toast("Config reloaded");
    }

    /// Switch to new settings. Colors, fonts, cursor, blur and the folder panel change right
    /// away; the shell and scrollback apply to panes opened afterwards.
    fn apply_config(&mut self, config: Config) {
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
        if self.show_settings {
            self.font_choices = config::monospace_families(&self.config.font.family);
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

    /// Switch this window to profile `name` ("" for none) and make it the one new windows
    /// start with.
    fn switch_profile(&mut self, name: String) {
        self.editing = None;
        self.confirm_delete = false;
        self.ignore_config_until = Some(Instant::now() + Duration::from_millis(1500));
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
    fn cycle_profile(&mut self) {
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
    fn reload_active_profile(&mut self) {
        let name = self.config.profile.clone();
        self.apply_config(config::load(Some(&name)));
    }

    fn rename_profile(&mut self, new: String) {
        let old = self.config.profile.clone();
        if old.is_empty() || new == old {
            return;
        }
        if new.is_empty() {
            self.show_toast("A profile needs a name");
            return;
        }
        let taken = new.eq_ignore_ascii_case("default")
            || self.config.profile_names.iter().any(|n| *n != old && n.eq_ignore_ascii_case(&new));
        if taken {
            self.show_toast(format!("There is already a profile named \u{201c}{new}\u{201d}"));
            return;
        }
        self.ignore_config_until = Some(Instant::now() + Duration::from_millis(1500));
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
    fn delete_profile(&mut self) {
        let name = self.config.profile.clone();
        if name.is_empty() {
            return;
        }
        if !self.confirm_delete {
            self.confirm_delete = true;
            self.request_redraw();
            return;
        }
        self.confirm_delete = false;
        self.ignore_config_until = Some(Instant::now() + Duration::from_millis(1500));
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

    /// Write one `[section] key` setting into the active profile (or the base config).
    fn save_setting(&mut self, section: &str, key: &str, value: Option<toml_edit::Value>) -> bool {
        self.ignore_config_until = Some(Instant::now() + Duration::from_millis(1500));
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

    fn toggle_folder_panel_setting(&mut self) {
        let visible = !self.config.sidebar.visible;
        self.save_setting("sidebar", "visible", Some(visible.into()));
    }

    fn start_edit(&mut self, field: Field) {
        if self.editing.as_ref().is_some_and(|e| e.field == field) {
            return;
        }
        self.commit_edit();
        let text = match field {
            Field::ProfileName => self.config.profile.clone(),
            Field::Shell => self.config.shell.program.clone().unwrap_or_default(),
        };
        self.editing = Some(TextEdit { field, cursor: text.len(), text });
        self.blink_epoch = Instant::now();
        self.request_redraw();
    }

    /// Save the field being edited, if any.
    fn commit_edit(&mut self) {
        let Some(edit) = self.editing.take() else { return };
        let text = edit.text.trim().to_string();
        match edit.field {
            Field::ProfileName => self.rename_profile(text),
            Field::Shell => self.set_shell(text),
        }
        self.request_redraw();
    }

    /// Keys while a text field has focus: editing, Enter or Tab to save, Escape to cancel.
    fn edit_key(&mut self, event: &KeyEvent) {
        let mods = self.modifiers;
        let key = event.key_without_modifiers();
        let ctrl = mods.control_key() || mods.super_key();
        match &key {
            Key::Named(NamedKey::Enter | NamedKey::Tab) => return self.commit_edit(),
            Key::Named(NamedKey::Escape) => {
                self.editing = None;
                return self.request_redraw();
            },
            _ => {},
        }
        let pasted = match &key {
            Key::Character(c) if ctrl && c.eq_ignore_ascii_case("v") => Some(self.clipboard_load(ClipboardType::Clipboard)),
            Key::Named(NamedKey::Insert) if mods.shift_key() => Some(self.clipboard_load(ClipboardType::Selection)),
            _ => None,
        };
        let Some(edit) = self.editing.as_mut() else { return };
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

    /// Save the current look as a new profile and switch to it.
    fn new_profile(&mut self) {
        let name = config::new_profile_name(&self.config.profile_names);
        self.config.profile = name.clone();
        self.save_appearance();
        self.switch_profile(name.clone());
        if self.config.profile == name {
            self.show_toast(format!("Created \u{201c}{name}\u{201d}. Rename it in config.toml (Ctrl+Shift+F2)"));
        }
    }

    fn edit_config(&mut self) {
        let path = config::config_path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, config::DEFAULT_CONFIG);
        }
        spawn_detached(crate::platform::opener(), &[path.as_os_str()]);
    }

    /// Returns true when the key was a shortcut.
    fn handle_shortcut(&mut self, event: &KeyEvent) -> bool {
        let mods = self.modifiers;
        let key = event.key_without_modifiers();
        let ctrl_shift = mods.control_key() && mods.shift_key() && !mods.alt_key() && !mods.super_key();
        let only_shift = mods.shift_key() && !mods.control_key() && !mods.alt_key() && !mods.super_key();
        let only_ctrl = mods.control_key() && !mods.shift_key() && !mods.alt_key() && !mods.super_key();
        let only_alt = mods.alt_key() && !mods.shift_key() && !mods.control_key() && !mods.super_key();
        let alt_screen = self
            .focused_pane()
            .is_some_and(|p| p.state.lock().term.mode().contains(TermMode::ALT_SCREEN));

        if self.profile_menu && mods.is_empty() && key == Key::Named(NamedKey::Escape) {
            self.profile_menu = false;
            self.request_redraw();
            return true;
        }
        if self.show_settings && mods.is_empty() && key == Key::Named(NamedKey::Escape) {
            self.toggle_settings();
            return true;
        }
        if self.show_shortcuts && mods.is_empty() && key == Key::Named(NamedKey::Escape) {
            self.toggle_shortcuts();
            return true;
        }

        if ctrl_shift {
            match &key {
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
                    "n" => {
                        if let Ok(exe) = std::env::current_exe() {
                            // A window opened with --profile passes it on; otherwise the new window
                            // starts with the default profile, which is this one.
                            let args: Vec<&std::ffi::OsStr> = match &self.profile_pin {
                                Some(p) => vec!["--profile".as_ref(), p.as_ref()],
                                None => Vec::new(),
                            };
                            spawn_detached(exe.as_os_str().to_str().unwrap_or("alphaterm"), &args);
                        }
                    },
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
            return true;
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
            if let Key::Character(c) = &key {
                if let Some(d) = c.chars().next().and_then(|c| c.to_digit(10)) {
                    let index = if d == 9 { self.tabs.len().saturating_sub(1) } else { (d as usize).wrapping_sub(1) };
                    // Leave Alt+digit to the program unless there is a tab to switch to.
                    if (1..=9).contains(&d) && self.tabs.len() > 1 && index < self.tabs.len() {
                        self.activate_tab(index);
                        return true;
                    }
                }
            }
        }
        false
    }

    /// The profile at row `n` of the profile menu: 0 is "Default", then each profile.
    pub fn menu_profile(&self, n: usize) -> Option<String> {
        if n == 0 { Some(String::new()) } else { self.config.profile_names.get(n - 1).cloned() }
    }

    pub fn toggle_settings(&mut self) {
        self.commit_edit();
        self.confirm_delete = false;
        self.show_settings = !self.show_settings;
        self.settings_scroll = 0.0;
        if self.show_settings {
            self.show_shortcuts = false;
            self.font_choices = config::monospace_families(&self.config.font.family);
        }
        self.request_redraw();
    }

    fn save_appearance(&mut self) {
        self.ignore_config_until = Some(Instant::now() + Duration::from_millis(1500));
        if let Err(err) = config::save_appearance(&self.config) {
            self.show_toast(format!("Could not save settings: {err}"));
        }
    }

    fn apply_theme(&mut self) {
        self.theme = Theme::from_config(&self.config.colors);
        self.sync_panes();
        self.request_redraw();
    }

    fn apply_cursor(&mut self) {
        self.sync_panes();
        self.blink_epoch = Instant::now();
        self.request_redraw();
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
    fn sync_panes(&mut self) {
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

    /// Reload fonts after the family or size changed. Returns false if the font failed to load.
    fn apply_fonts(&mut self) -> bool {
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

    fn set_slider(&mut self, slider: Slider, x: f32) {
        let Some(track) = self.slider_tracks.iter().find(|(s, _)| *s == slider).map(|(_, r)| *r) else { return };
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

    fn reset_appearance(&mut self) {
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
        self.font_choices = config::monospace_families(&self.config.font.family);
        self.apply_theme();
        self.apply_cursor();
        self.apply_fonts();
        self.save_appearance();
    }

    pub fn toggle_shortcuts(&mut self) {
        self.show_shortcuts = !self.show_shortcuts;
        if self.show_shortcuts {
            self.show_settings = false;
        }
        self.shortcuts_scroll = 0.0;
        self.request_redraw();
    }

    fn scroll_focused(&mut self, scroll: Scroll) {
        if let Some(pane) = self.focused_pane() {
            pane.state.lock().term.scroll_display(scroll);
            self.request_redraw();
        }
    }

    // ------------------------------------------------------------------ mouse

    fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().rev().find(|h| h.rect.contains(x, y)).map(|h| h.hit.clone())
    }

    fn edge_at(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        let window = self.window.as_ref()?;
        if window.is_maximized() {
            return None;
        }
        let m = 5.0 * self.scale;
        let (w, h) = (self.frame.width, self.frame.height);
        let (left, right, top, bottom) = (x < m, x > w - m, y < m, y > h - m);
        Some(match (left, right, top, bottom) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (_, true, true, _) => ResizeDirection::NorthEast,
            (true, _, _, true) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, _, _, _) => ResizeDirection::West,
            (_, true, _, _) => ResizeDirection::East,
            (_, _, true, _) => ResizeDirection::North,
            (_, _, _, true) => ResizeDirection::South,
            _ => return None,
        })
    }

    fn divider_at(&self, x: f32, y: f32) -> Option<Divider> {
        let tol = 4.0 * self.scale;
        self.frame
            .dividers
            .iter()
            .find(|d| {
                let r = d.line;
                Rect::new(r.x - tol, r.y - tol, r.w + 2.0 * tol, r.h + 2.0 * tol).contains(x, y)
            })
            .cloned()
    }

    pub fn pane_at(&self, x: f32, y: f32) -> Option<(PaneId, Rect)> {
        self.frame.panes.iter().find(|(_, r)| r.contains(x, y)).copied()
    }

    /// Grid point under a pixel position, clamped to the pane.
    fn point_in_pane(&self, id: PaneId, x: f32, y: f32) -> Option<(Point, Direction, usize, usize)> {
        let rect = self.pane_rect(id)?;
        let pane = self.panes.get(&id)?;
        let pad = self.padding();
        let GridSize { cols, rows, cell_width: cw, cell_height: ch } = pane.size;
        let fx = (x - rect.x - pad) / cw;
        let fy = (y - rect.y - pad) / ch;
        let col = (fx.floor().max(0.0) as usize).min(cols.saturating_sub(1));
        let row = (fy.floor().max(0.0) as usize).min(rows.saturating_sub(1));
        let side = if fx - fx.floor() > 0.5 { Direction::Right } else { Direction::Left };
        let offset = pane.state.lock().term.grid().display_offset() as i32;
        // Rows may not map 1:1 to lines when blocks are collapsed.
        let line = match self.row_maps.get(&id).and_then(|m| m.get(row)) {
            Some(blocks::RowSource::Line(line)) => *line,
            Some(blocks::RowSource::Collapsed { line, .. }) => *line,
            _ => Line(row as i32 - offset),
        };
        Some((Point::new(line, Column(col)), side, col, row))
    }

    fn update_hover(&mut self) {
        let (x, y) = self.mouse.pos;
        let window = match &self.window {
            Some(w) => w.clone(),
            None => return,
        };

        let mut link = None;
        let mut icon = CursorIcon::Default;
        if let Some(dir) = self.edge_at(x, y) {
            icon = dir.into();
        } else if let Some(hit) = self.hit_at(x, y) {
            icon = match hit {
                Hit::SidebarHandle => CursorIcon::EwResize,
                Hit::ShortcutsPanel | Hit::SettingsPanel => CursorIcon::Default,
                Hit::SettingsField(_) => CursorIcon::Text,
                _ => CursorIcon::Pointer,
            };
        } else if let Some(divider) = self.divider_at(x, y) {
            icon = match divider.axis {
                Axis::Horizontal => CursorIcon::EwResize,
                Axis::Vertical => CursorIcon::NsResize,
            };
        } else if let Some((id, _)) = self.pane_at(x, y) {
            icon = CursorIcon::Text;
            if self.modifiers.control_key() {
                if let Some((point, _, _, _)) = self.point_in_pane(id, x, y) {
                    let pane = &self.panes[&id];
                    let cwd = pane.cwd();
                    let found = links::link_at(&pane.state.lock().term, point, cwd.as_deref());
                    if let Some(found) = found {
                        icon = CursorIcon::Pointer;
                        link = Some((id, found));
                    }
                }
            } else if let Some(pane) = self.panes.get(&id) {
                let mode = *pane.state.lock().term.mode();
                if mode.intersects(TermMode::MOUSE_MODE) && !self.modifiers.shift_key() {
                    icon = CursorIcon::Default;
                }
            }
        }
        if link != self.hover_link {
            self.hover_link = link;
        }
        window.set_cursor(icon);
        // Hover highlights depend on the mouse position.
        self.request_redraw();
    }

    fn on_mouse_move(&mut self, x: f32, y: f32) {
        self.mouse.pos = (x, y);
        self.mouse.inside = true;
        match &self.mouse.drag {
            Some(Drag::Selection(id)) => {
                let id = *id;
                let rect = self.pane_rect(id);
                if let Some((point, side, _, _)) = self.point_in_pane(id, x, y) {
                    if let Some(pane) = self.panes.get(&id) {
                        let mut st = pane.state.lock();
                        if let Some(rect) = rect {
                            if y < rect.y {
                                st.term.scroll_display(Scroll::Delta(1));
                            } else if y > rect.bottom() {
                                st.term.scroll_display(Scroll::Delta(-1));
                            }
                        }
                        if let Some(sel) = st.term.selection.as_mut() {
                            sel.update(point, side);
                        }
                    }
                }
                self.request_redraw();
            },
            Some(Drag::Divider { path, axis, parent }) => {
                let ratio = match axis {
                    Axis::Horizontal => (x - parent.x) / parent.w,
                    Axis::Vertical => (y - parent.y) / parent.h,
                };
                let path = path.clone();
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.root.set_ratio(&path, ratio);
                }
                self.relayout();
            },
            Some(Drag::Slider(slider)) => {
                let slider = *slider;
                self.set_slider(slider, x);
            },
            Some(Drag::Entry(drag)) => {
                let (ox, oy) = drag.origin;
                if !drag.moving && ((x - ox).powi(2) + (y - oy).powi(2)).sqrt() > 6.0 * self.scale {
                    if let Some(Drag::Entry(drag)) = &mut self.mouse.drag {
                        drag.moving = true;
                    }
                }
                let icon = match self.pane_at(x, y).and(self.entry_drop_action()) {
                    Some(DropAction::NotText) | None => CursorIcon::NotAllowed,
                    Some(_) => CursorIcon::Copy,
                };
                if let Some(window) = &self.window {
                    window.set_cursor(icon);
                }
                self.request_redraw();
            },
            Some(Drag::Sidebar) => {
                let width = (self.frame.width - x) / self.scale;
                self.sidebar.width = width.clamp(140.0, self.frame.width / self.scale * 0.5);
                self.relayout();
            },
            Some(Drag::Report(id, button)) => {
                let (id, button) = (*id, *button);
                self.report_mouse(id, Some(button), true, true, x, y);
            },
            None => {
                // Motion reporting (mode 1003) without buttons.
                if let Some((id, _)) = self.pane_at(x, y) {
                    let report = self
                        .panes
                        .get(&id)
                        .is_some_and(|p| p.state.lock().term.mode().contains(TermMode::MOUSE_MOTION));
                    if report && !self.modifiers.shift_key() {
                        self.report_mouse(id, None, false, true, x, y);
                    }
                }
                self.update_hover();
            },
        }
    }

    fn report_mouse(&mut self, id: PaneId, button: Option<MouseButton>, pressed: bool, motion: bool, x: f32, y: f32) {
        let Some((_, _, col, row)) = self.point_in_pane(id, x, y) else { return };
        let Some(pane) = self.panes.get(&id) else { return };
        let mode = *pane.state.lock().term.mode();
        if motion {
            if !mode.intersects(TermMode::MOUSE_MOTION | TermMode::MOUSE_DRAG)
                || self.mouse.last_motion == Some((id, col, row))
            {
                return;
            }
            self.mouse.last_motion = Some((id, col, row));
        } else {
            self.mouse.last_motion = None;
        }
        if let Some(bytes) = input::encode_mouse(button, pressed, motion, col, row, self.modifiers, mode) {
            pane.write(bytes);
        }
    }

    fn on_mouse_button(&mut self, button: WinitButton, state: ElementState) {
        let (x, y) = self.mouse.pos;
        let pressed = state == ElementState::Pressed;
        let window = match &self.window {
            Some(w) => w.clone(),
            None => return,
        };

        if !pressed {
            match self.mouse.drag.take() {
                Some(Drag::Selection(id)) => {
                    if let Some(pane) = self.panes.get(&id) {
                        let text = pane.state.lock().term.selection_to_string();
                        if let Some(text) = text.filter(|t| !t.is_empty()) {
                            self.clipboard_store(ClipboardType::Selection, &text);
                        }
                    }
                },
                Some(Drag::Report(id, b)) => self.report_mouse(id, Some(b), false, false, x, y),
                Some(Drag::Slider(_)) => self.save_appearance(),
                Some(Drag::Entry(drag)) => {
                    self.request_redraw();
                    if !drag.moving {
                        if drag.entry.is_dir {
                            self.cd_focused(&drag.entry.path);
                        } else {
                            self.open_path(&drag.entry.path);
                        }
                    } else if let Some((id, _)) = self.pane_at(x, y) {
                        self.drop_entry(id, &drag);
                    }
                    self.update_hover();
                },
                _ => {},
            }
            return;
        }

        // The profile menu closes on any click; a click on one of its rows still acts.
        if self.profile_menu {
            self.profile_menu = false;
            self.request_redraw();
            match self.hit_at(x, y) {
                Some(hit @ (Hit::ProfileMenuOpen(_) | Hit::ProfileMenuEdit)) => {
                    self.activate_hit(hit, &window);
                    return;
                },
                Some(Hit::ProfileMenu) => return,
                _ => {},
            }
        }

        // A click anywhere but the field being edited saves it, and anywhere but the delete
        // button cancels a pending delete.
        let hit = self.hit_at(x, y);
        if self.editing.as_ref().is_some_and(|e| hit != Some(Hit::SettingsField(e.field))) {
            self.commit_edit();
        }
        if self.confirm_delete && hit != Some(Hit::SettingsDeleteProfile) {
            self.confirm_delete = false;
        }

        // While the appearance panel is open, a click outside it just closes it.
        if self.show_settings {
            match self.hit_at(x, y) {
                Some(Hit::SettingsPanel) => return,
                Some(
                    Hit::SettingsToggle
                    | Hit::SettingsClose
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
                    | Hit::SettingsFolderPanel,
                ) => {},
                _ => {
                    self.toggle_settings();
                    return;
                },
            }
        }

        // While the shortcuts panel is open, a click outside it just closes it.
        if self.show_shortcuts {
            match self.hit_at(x, y) {
                Some(Hit::ShortcutsPanel) => return,
                Some(Hit::ShortcutsToggle | Hit::ShortcutsClose) => {},
                _ => {
                    self.toggle_shortcuts();
                    return;
                },
            }
        }

        let clicks = {
            let now = Instant::now();
            let count = match self.mouse.last_click {
                Some((t, p, n)) if now - t < Duration::from_millis(400) && (p.0 - x).abs() < 5.0 && (p.1 - y).abs() < 5.0 => {
                    n % 3 + 1
                },
                _ => 1,
            };
            self.mouse.last_click = Some((now, (x, y), count));
            count
        };

        if button == WinitButton::Left {
            if let Some(dir) = self.edge_at(x, y) {
                let _ = window.drag_resize_window(dir);
                return;
            }
            if let Some(hit) = self.hit_at(x, y) {
                self.activate_hit(hit, &window);
                return;
            }
            if self.frame.tabbar.contains(x, y) {
                if clicks == 2 {
                    window.set_maximized(!window.is_maximized());
                } else {
                    let _ = window.drag_window();
                }
                return;
            }
            if let Some(divider) = self.divider_at(x, y) {
                self.mouse.drag = Some(Drag::Divider { path: divider.path, axis: divider.axis, parent: divider.parent });
                return;
            }
        }

        let Some((id, _)) = self.pane_at(x, y) else { return };
        self.focus_pane(id);
        let Some((point, side, _, _)) = self.point_in_pane(id, x, y) else { return };
        let mode = *self.panes[&id].state.lock().term.mode();
        let mouse_mode = mode.intersects(TermMode::MOUSE_MODE) && !self.modifiers.shift_key();

        match button {
            WinitButton::Left => {
                if self.modifiers.control_key() {
                    if let Some((pid, link)) = self.hover_link.clone() {
                        if pid == id {
                            self.open_link(&link);
                            return;
                        }
                    }
                }
                if mouse_mode {
                    self.report_mouse(id, Some(MouseButton::Left), true, false, x, y);
                    self.mouse.drag = Some(Drag::Report(id, MouseButton::Left));
                    return;
                }
                let ty = match clicks {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                let pane = &self.panes[&id];
                let mut st = pane.state.lock();
                let selection = Selection::new(ty, point, side);
                st.term.selection = Some(selection);
                if ty == SelectionType::Simple {
                    // A plain click clears; the selection only appears once the mouse drags.
                    if let Some(sel) = st.term.selection.as_mut() {
                        sel.update(point, side);
                    }
                }
                drop(st);
                if ty != SelectionType::Simple {
                    let text = pane.state.lock().term.selection_to_string();
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        self.clipboard_store(ClipboardType::Selection, &text);
                    }
                }
                self.mouse.drag = Some(Drag::Selection(id));
                self.request_redraw();
            },
            WinitButton::Middle => {
                if mouse_mode {
                    self.report_mouse(id, Some(MouseButton::Middle), true, false, x, y);
                    self.mouse.drag = Some(Drag::Report(id, MouseButton::Middle));
                } else {
                    self.paste(ClipboardType::Selection);
                }
            },
            WinitButton::Right => {
                if mouse_mode {
                    self.report_mouse(id, Some(MouseButton::Right), true, false, x, y);
                    self.mouse.drag = Some(Drag::Report(id, MouseButton::Right));
                } else {
                    let pane = &self.panes[&id];
                    let mut st = pane.state.lock();
                    if let Some(sel) = st.term.selection.as_mut() {
                        sel.update(point, side);
                    }
                    let text = st.term.selection_to_string();
                    drop(st);
                    if let Some(text) = text.filter(|t| !t.is_empty()) {
                        self.clipboard_store(ClipboardType::Selection, &text);
                    }
                    self.request_redraw();
                }
            },
            _ => {},
        }
    }

    fn activate_hit(&mut self, hit: Hit, window: &Window) {
        match hit {
            Hit::Tab(i) => self.activate_tab(i),
            Hit::TabClose(i) => self.close_tab(i),
            Hit::NewTab => self.new_tab(),
            Hit::ProfileMenu => {
                self.profile_menu = !self.profile_menu;
                if self.profile_menu {
                    let names: Vec<String> = std::iter::once(String::new()).chain(self.config.profile_names.iter().cloned()).collect();
                    self.menu_looks = names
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
            },
            Hit::ProfileMenuOpen(n) => {
                if let Some(name) = self.menu_profile(n) {
                    self.new_tab_with(Some(name));
                }
            },
            Hit::ProfileMenuEdit => {
                if !self.show_settings {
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
            Hit::SidebarRow(i) => {
                // Acts on release: a click opens or enters the entry, a drag drops it on a pane.
                let Some(entry) = self.sidebar.entries.get(i).cloned() else { return };
                let text = !entry.is_dir && is_text_file(&entry.path);
                self.mouse.drag = Some(Drag::Entry(EntryDrag { entry, text, origin: self.mouse.pos, moving: false }));
            },
            Hit::SidebarHandle => self.mouse.drag = Some(Drag::Sidebar),
            Hit::SidebarOpenDir => {
                if let Some(dir) = self.sidebar.dir.clone() {
                    self.open_in_file_manager(&dir);
                }
            },
            Hit::BlockCopy { pane, block } => self.copy_block_output(pane, Some(block)),
            Hit::ShortcutsToggle | Hit::ShortcutsClose => self.toggle_shortcuts(),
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
                if let Some(family) = self.font_choices.get(i).cloned() {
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
                let origin = self.field_origins.iter().find(|(f, _)| *f == field).map(|(_, x)| *x);
                if let (Some(edit), Some(origin)) = (self.editing.as_mut(), origin) {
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
            Hit::ShortcutsPanel => {},
            Hit::BlockToggle { pane, block } => {
                if let Some(p) = self.panes.get(&pane) {
                    let mut st = p.state.lock();
                    if !st.blocks.collapsed.remove(&block) {
                        st.blocks.collapsed.insert(block);
                    }
                }
                self.request_redraw();
            },
        }
    }

    fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let (x, y) = self.mouse.pos;
        let target = self.pane_at(x, y).map(|(id, _)| id).or(self.focused_pane_id());
        let cell_h = target.and_then(|id| self.pane_metrics(id)).map_or(16.0, |m| m.height);
        let lines = match delta {
            MouseScrollDelta::LineDelta(_, dy) => (dy * 3.0).round() as i32,
            MouseScrollDelta::PixelDelta(p) => {
                self.mouse.pixel_scroll += p.y as f32;
                let lines = (self.mouse.pixel_scroll / cell_h).trunc();
                self.mouse.pixel_scroll -= lines * cell_h;
                lines as i32
            },
        };
        if lines == 0 {
            return;
        }

        if self.show_settings && self.settings_rect.is_some_and(|r| r.contains(x, y)) {
            self.settings_scroll = (self.settings_scroll - lines as f32 * 12.0 * self.scale).max(0.0);
            self.request_redraw();
            return;
        }

        if self.show_shortcuts && self.shortcuts_rect.is_some_and(|r| r.contains(x, y)) {
            self.shortcuts_scroll = (self.shortcuts_scroll - lines as f32 * 12.0 * self.scale).max(0.0);
            self.request_redraw();
            return;
        }

        if self.frame.sidebar.is_some_and(|r| r.contains(x, y)) {
            let max = self.sidebar.entries.len().saturating_sub(1) as f32;
            self.sidebar.scroll = (self.sidebar.scroll - lines as f32).clamp(0.0, max);
            self.request_redraw();
            return;
        }

        let Some((id, _)) = self.pane_at(x, y) else { return };
        let Some(pane) = self.panes.get(&id) else { return };
        let mode = *pane.state.lock().term.mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !self.modifiers.shift_key() {
            let button = if lines > 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
            for _ in 0..lines.unsigned_abs().min(10) {
                self.report_mouse(id, Some(button), true, false, x, y);
            }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let seq: &[u8] = match (lines > 0, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let bytes: Vec<u8> = seq.repeat(lines.unsigned_abs().min(30) as usize);
            pane.write(bytes);
        } else {
            pane.state.lock().term.scroll_display(Scroll::Delta(lines));
            self.request_redraw();
        }
    }

    // ------------------------------------------------------------------ terminal events

    fn on_term_event(&mut self, id: PaneId, event: TermEvent) {
        match event {
            TermEvent::ClipboardStore(ty, text) => self.clipboard_store(ty, &text),
            TermEvent::ClipboardLoad(ty, format) => {
                let text = self.clipboard_load(ty);
                if let Some(pane) = self.panes.get(&id) {
                    pane.write(format(&text));
                }
            },
            TermEvent::Bell => {
                if let Some(tab) = self.tabs.iter_mut().enumerate().find(|(_, t)| t.root.leaves().contains(&id)) {
                    if tab.0 != self.active {
                        tab.1.attention = Some(self.theme.accent);
                        self.request_redraw();
                    }
                }
            },
            TermEvent::CursorBlinkingChange => self.request_redraw(),
            TermEvent::Exit | TermEvent::ChildExit(_) => self.close_pane(id),
            _ => {},
        }
    }

    fn render(&mut self) {
        if self.renderer.is_none() {
            return;
        }
        let (list, uploads) = self.build_frame();
        if let Some(title) = self.tabs.get(self.active).map(|_| self.window_title_text()) {
            if title != self.window_title {
                if let Some(window) = &self.window {
                    window.set_title(&title);
                }
                self.window_title = title;
            }
        }
        let Some(renderer) = self.renderer.as_mut() else { return };
        for image in uploads {
            if !renderer.has_image(image.id) {
                renderer.upload_image(image.id, image.width, image.height, &image.rgba);
            }
        }

        if let Some((path, when)) = &self.screenshot {
            if Instant::now() >= *when {
                let (w, h, pixels) = renderer.capture(&list);
                match image::RgbaImage::from_raw(w, h, pixels) {
                    Some(img) => match img.save(path) {
                        Ok(()) => log::info!("Saved screenshot to {}", path.display()),
                        Err(e) => log::error!("Screenshot failed: {e}"),
                    },
                    None => log::error!("Screenshot buffer has the wrong size"),
                }
                self.screenshot = None;
                self.should_exit = true;
                return;
            }
        }
        renderer.render(&list);
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("alphaterm")
            .with_inner_size(LogicalSize::new(self.config.window.width, self.config.window.height))
            .with_min_inner_size(LogicalSize::new(360, 200))
            .with_decorations(false)
            .with_transparent(true)
            .with_blur(self.config.window.blur);
        // App id on Wayland and WM_CLASS on X11, which the taskbar uses to find the icon.
        #[cfg(all(unix, not(target_os = "macos")))]
        let attrs = {
            let attrs = winit::platform::wayland::WindowAttributesExtWayland::with_name(attrs, "alphaterm", "alphaterm");
            winit::platform::x11::WindowAttributesExtX11::with_name(attrs, "alphaterm", "alphaterm")
        };
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                log::error!("Failed to create window: {err}");
                event_loop.exit();
                return;
            },
        };
        self.scale = window.scale_factor() as f32;

        let fonts = match Fonts::new(&self.config.font.family, self.config.font.size, self.config.font.ui_size, self.scale) {
            Ok(f) => f,
            Err(err) => {
                log::error!("Failed to load font {:?}: {err}", self.config.font.family);
                // Fall back to a monospace font every system has.
                let fallbacks: &[&str] = if cfg!(windows) { &["Cascadia Mono", "Consolas", "Courier New"] } else { &["monospace"] };
                let loaded = fallbacks
                    .iter()
                    .find_map(|family| Fonts::new(family, self.config.font.size, self.config.font.ui_size, self.scale).ok());
                match loaded {
                    Some(f) => f,
                    None => {
                        event_loop.exit();
                        return;
                    },
                }
            },
        };
        let renderer = match Renderer::new(window.clone(), event_loop.owned_display_handle(), fonts, &self.config.gpu_backend) {
            Ok(r) => r,
            Err(err) => {
                log::error!("Failed to initialize the GPU renderer: {err}");
                event_loop.exit();
                return;
            },
        };
        if !renderer.transparent {
            log::warn!("Window transparency is not available with this GPU surface");
        }

        use raw_window_handle::HasDisplayHandle;
        // The Wayland display pointer stays valid until `exiting` drops the clipboard.
        self.clipboard = crate::clipboard::Clipboard::new(window.display_handle().ok().map(|h| h.as_raw()));
        if self.clipboard.is_none() {
            log::warn!("No clipboard available");
        }
        crate::platform::set_blur(&window, self.config.window.blur);

        self.window = Some(window);
        self.renderer = Some(renderer);
        self.relayout();
        match self.startup_script.take() {
            Some(script) => self.run_script(&script),
            None => self.new_tab(),
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::Wakeup(id) => {
                if let Some(pane) = self.panes.get(&id) {
                    pane.take_wakeup();
                }
                if self.frame.panes.iter().any(|(p, _)| *p == id) {
                    self.request_redraw();
                }
            },
            UserEvent::Term(id, event) => self.on_term_event(id, event),
            UserEvent::Exited(id) => self.close_pane(id),
            UserEvent::PromptShown(id) => {
                if self.pending_command.as_ref().is_some_and(|(p, _, _)| *p == id) {
                    self.send_pending_command();
                }
                if self.retype.as_ref().is_some_and(|(p, _)| *p == id) {
                    if let (Some((_, text)), Some(pane)) = (self.retype.take(), self.panes.get(&id)) {
                        pane.write(text.into_bytes());
                    }
                }
            },
            UserEvent::CwdChanged(id) => {
                if Some(id) == self.focused_pane_id() {
                    self.focus_changed();
                } else {
                    self.request_redraw();
                }
            },
            UserEvent::CommandFinished(id, block) => {
                if Some(id) == self.focused_pane_id() {
                    if let Some(cwd) = self.focused_pane().and_then(|p| p.cwd()) {
                        self.request_git(cwd);
                    }
                    self.sidebar.reload();
                }
                let color = if block.exit_code.unwrap_or(0) == 0 { self.theme.success } else { self.theme.error };
                let active = self.active;
                for (i, tab) in self.tabs.iter_mut().enumerate() {
                    if i != active && tab.root.leaves().contains(&id) {
                        tab.attention = Some(color);
                    }
                }
                self.request_redraw();
            },
            UserEvent::Git(dir, info) => {
                let current = self.focused_pane().and_then(|p| p.cwd());
                if current.as_deref() == Some(dir.as_path()) {
                    self.git_info = info.map(|i| (dir, i));
                    self.request_redraw();
                }
            },
            UserEvent::DirChanged(dir) => {
                if self.sidebar.dir.as_deref() == Some(dir.as_path()) {
                    let recent = self.sidebar.last_load.is_some_and(|t| t.elapsed() < Duration::from_millis(300));
                    if recent {
                        self.sidebar.reload_pending = true;
                    } else {
                        self.sidebar.reload();
                        self.request_redraw();
                    }
                }
            },
            UserEvent::ConfigChanged => {
                if self.ignore_config_until.is_some_and(|t| Instant::now() < t) {
                    return;
                }
                let recent = self.last_config_reload.is_some_and(|t| t.elapsed() < Duration::from_millis(300));
                if !recent {
                    self.last_config_reload = Some(Instant::now());
                    self.reload_config();
                }
            },
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(size.width, size.height);
                }
                self.relayout();
            },
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale = scale_factor as f32;
                let (size, ui) = (self.font_size, self.config.font.ui_size);
                if let Some(renderer) = &mut self.renderer {
                    let _ = renderer.fonts.resize(size, ui, scale_factor as f32);
                    renderer.clear_glyph_cache();
                }
                self.relayout();
            },
            WindowEvent::Focused(focused) => {
                self.window_focused = focused;
                if let Some(id) = self.focused_pane_id() {
                    self.report_focus(id, focused);
                }
                if focused {
                    self.blink_epoch = Instant::now();
                    if let Some(cwd) = self.focused_pane().and_then(|p| p.cwd()) {
                        self.request_git(cwd);
                    }
                    self.sidebar.reload();
                }
                self.request_redraw();
            },
            WindowEvent::ModifiersChanged(mods) => {
                let had_ctrl = self.modifiers.control_key();
                self.modifiers = mods.state();
                if had_ctrl != self.modifiers.control_key() {
                    self.update_hover();
                }
            },
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                if self.editing.is_some() {
                    self.edit_key(&event);
                    return;
                }
                if self.handle_shortcut(&event) {
                    return;
                }
                let Some(pane) = self.focused_pane() else { return };
                let mode = *pane.state.lock().term.mode();
                let plain = event.key_without_modifiers();
                let text = event.text_with_all_modifiers().or(event.text.as_deref());
                if let Some(bytes) = input::encode_key(&event.logical_key, &plain, text, self.modifiers, mode) {
                    {
                        let mut st = pane.state.lock();
                        st.term.scroll_display(Scroll::Bottom);
                        st.term.selection = None;
                    }
                    pane.write(bytes);
                    self.blink_epoch = Instant::now();
                    self.request_redraw();
                }
            },
            WindowEvent::CursorMoved { position, .. } => {
                self.on_mouse_move(position.x as f32, position.y as f32);
            },
            WindowEvent::CursorLeft { .. } => {
                self.mouse.inside = false;
                self.hover_link = None;
                self.request_redraw();
            },
            WindowEvent::MouseInput { state, button, .. } => self.on_mouse_button(button, state),
            WindowEvent::MouseWheel { delta, .. } => self.on_wheel(delta),
            WindowEvent::RedrawRequested => self.render(),
            _ => {},
        }
        if self.should_exit {
            event_loop.exit();
        }
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // The clipboard and GPU surface reference the Wayland connection, which is torn down
        // together with the event loop, so release them first.
        self.clipboard = None;
        self.panes.clear();
        self.renderer = None;
        self.window = None;
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.should_exit {
            event_loop.exit();
            return;
        }
        let now = Instant::now();
        let mut wake: Option<Instant> = None;
        let mut soon = |t: Instant| wake = Some(wake.map_or(t, |w: Instant| w.min(t)));

        // Fallback for shells without the integration, which never report a prompt.
        if let Some((_, _, since)) = &self.pending_command {
            let due = *since + Duration::from_secs(5);
            if now >= due {
                self.send_pending_command();
            } else {
                soon(due);
            }
        }

        if !self.test_steps.is_empty() {
            if now >= self.next_test_step {
                if let Some(step) = self.test_steps.pop_front() {
                    self.run_test_step(&step);
                }
                self.next_test_step = now + Duration::from_millis(700);
            }
            soon(self.next_test_step);
        }
        if let Some((_, when)) = &self.screenshot {
            if now >= *when {
                self.request_redraw();
            } else {
                soon(*when);
            }
        }

        if let Some(toast) = &self.toast {
            if now >= toast.until {
                self.toast = None;
                self.request_redraw();
            } else {
                soon(toast.until);
            }
        }

        if self.sidebar.reload_pending {
            let due = self.sidebar.last_load.map_or(now, |t| t + Duration::from_millis(300));
            if now >= due {
                self.sidebar.reload();
                self.request_redraw();
            } else {
                soon(due);
            }
        }

        // Cursor blinking: redraw at every phase change, then once more when blinking stops.
        if self.window_focused && self.config.cursor.blink {
            let idle = now - self.blink_epoch;
            let limit = self.config.cursor.stop_blinking_after;
            let period = crate::ui::BLINK_MS as u128;
            let phase = if limit <= 0.0 || idle.as_secs_f32() < limit { idle.as_millis() / period } else { u128::MAX };
            if phase != self.blink_phase {
                self.blink_phase = phase;
                self.request_redraw();
            }
            if phase != u128::MAX {
                soon(self.blink_epoch + Duration::from_millis(((phase + 1) * period) as u64));
            }
        }

        // Keep the git status fresh while the window is focused.
        if self.window_focused {
            let due = self.last_git_request.map_or(now, |t| t + Duration::from_secs(5));
            if now >= due {
                if let Some(cwd) = self.focused_pane().and_then(|p| p.cwd()) {
                    self.request_git(cwd);
                }
            } else {
                soon(due);
            }
        }

        // Clear the grid-size indicator after a resize.
        if let Some(at) = self.resized_at {
            let until = at + Duration::from_millis(1200);
            if now >= until {
                self.resized_at = None;
                self.request_redraw();
            } else {
                soon(until);
            }
        }

        match wake {
            Some(t) => event_loop.set_control_flow(ControlFlow::WaitUntil(t)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }
}

impl App {
    fn run_test_step(&mut self, step: &str) {
        let (cmd, arg) = step.split_once(' ').unwrap_or((step, ""));
        match cmd {
            "type" => {
                if let Some(pane) = self.focused_pane() {
                    pane.write(unescape(arg).into_bytes());
                }
            },
            "split" => self.split(None),
            "splith" => self.split(Some(Axis::Horizontal)),
            "splitv" => self.split(Some(Axis::Vertical)),
            "tab" => self.new_tab(),
            "ptab" => self.new_tab_with(Some(arg.to_string())),
            "settings" => self.toggle_settings(),
            "profile" => self.switch_profile(arg.to_string()),
            "edit" => self.start_edit(if arg == "shell" { Field::Shell } else { Field::ProfileName }),
            "fieldtype" => {
                if let Some(edit) = self.editing.as_mut() {
                    edit.insert(arg);
                    self.request_redraw();
                }
            },
            "fieldclear" => {
                if let Some(edit) = self.editing.as_mut() {
                    edit.text.clear();
                    edit.cursor = 0;
                    self.request_redraw();
                }
            },
            "commit" => self.commit_edit(),
            "sidebar" => {
                self.sidebar.visible = !self.sidebar.visible;
                self.relayout();
            },
            "mouse" => {
                let mut it = arg.split_whitespace().filter_map(|v| v.parse::<f32>().ok());
                if let (Some(x), Some(y)) = (it.next(), it.next()) {
                    self.on_mouse_move(x, y);
                }
            },
            "click" => {
                let mut it = arg.split_whitespace().filter_map(|v| v.parse::<f32>().ok());
                if let (Some(x), Some(y)) = (it.next(), it.next()) {
                    self.on_mouse_move(x, y);
                    self.on_mouse_button(WinitButton::Left, ElementState::Pressed);
                    self.on_mouse_button(WinitButton::Left, ElementState::Released);
                }
            },
            "down" | "up" => {
                let mut it = arg.split_whitespace().filter_map(|v| v.parse::<f32>().ok());
                if let (Some(x), Some(y)) = (it.next(), it.next()) {
                    self.on_mouse_move(x, y);
                    let state = if cmd == "down" { ElementState::Pressed } else { ElementState::Released };
                    self.on_mouse_button(WinitButton::Left, state);
                }
            },
            "copy" => self.clipboard_store(ClipboardType::Clipboard, arg),
            "paste" => self.paste(ClipboardType::Clipboard),
            "wheel" => {
                if let Ok(lines) = arg.parse::<f32>() {
                    self.on_wheel(MouseScrollDelta::LineDelta(0.0, lines));
                }
            },
            "collapse" => {
                if let Some(pane) = self.focused_pane() {
                    let mut st = pane.state.lock();
                    let last = st.blocks.map.values().filter(|b| b.state == blocks::BlockState::Done).map(|b| b.id).max();
                    if let Some(id) = last {
                        st.blocks.collapsed.insert(id);
                    }
                }
            },
            "ctrl" => {
                self.modifiers = if arg == "on" { ModifiersState::CONTROL } else { ModifiersState::empty() };
                self.update_hover();
            },
            "font" => {
                if let Ok(size) = arg.parse::<f32>() {
                    self.change_font_size(size);
                }
            },
            _ => {},
        }
        self.request_redraw();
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

pub fn grid_size(rect: Rect, pad: f32, cell_width: f32, cell_height: f32) -> GridSize {
    GridSize {
        cols: (((rect.w - 2.0 * pad) / cell_width).floor() as usize).max(2),
        rows: (((rect.h - 2.0 * pad) / cell_height).floor() as usize).max(1),
        cell_width,
        cell_height,
    }
}

/// Quote a single argument for the given shell.
fn shell_quote(kind: ShellKind, s: &str) -> String {
    match kind {
        ShellKind::PowerShell => format!("'{}'", s.replace('\'', "''")),
        _ => format!("'{}'", s.replace('\'', r"'\''")),
    }
}

/// Keys that clear a half-typed command line. Bash's Ctrl+E Ctrl+U cuts it into the kill ring
/// (Ctrl+Y restores it); PSReadLine has no binding that is safe to send blind, so nothing.
fn clear_line(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::PowerShell => "",
        _ => "\x05\x15",
    }
}

/// Full path of a program on PATH (trying `.exe`, `.cmd` and `.bat` on Windows).
fn find_program(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let extensions: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd", ".bat"] } else { &[""] };
    std::env::split_paths(&paths).find_map(|dir| {
        extensions.iter().map(|ext| dir.join(format!("{program}{ext}"))).find(|p| p.is_file())
    })
}

fn which(program: &str) -> bool {
    find_program(program).is_some()
}

/// Start a program without waiting for it, reaping it in the background.
pub fn spawn_detached(program: &str, args: &[&std::ffi::OsStr]) {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Batch wrappers such as VS Code's `code.cmd` only run through cmd.
        let script = find_program(program).filter(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"))
        });
        if let Some(script) = script {
            command = std::process::Command::new("cmd");
            command.arg("/C").arg(script);
        }
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let child = command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        },
        Err(err) => log::error!("Failed to run {program}: {err}"),
    }
}

/// Per-user scratch directory, shared with the shell integrations (which use the same paths).
fn cursor_shape(cfg: &Config) -> CursorShape {
    match cfg.cursor.shape.as_str() {
        "block" => CursorShape::Block,
        "underline" => CursorShape::Underline,
        _ => CursorShape::Beam,
    }
}

/// The program and arguments new panes start with. A configured program that is not a file
/// is split like a command line, so `ssh my-box` works.
fn shell_command(cfg: &Config) -> (String, Vec<String>) {
    if let Some(program) = cfg.shell.program.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        if Path::new(program).is_file() {
            return (program.to_string(), Vec::new());
        }
        let mut words = crate::pane::split_command(program);
        if !words.is_empty() {
            let first = words.remove(0);
            return (first, words);
        }
    }
    let shell = if cfg!(windows) {
        // Prefer PowerShell 7 and fall back to the built-in Windows PowerShell.
        if which("pwsh") { "pwsh.exe" } else { "powershell.exe" }.to_string()
    } else {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
    };
    (shell, Vec::new())
}

fn runtime_dir() -> PathBuf {
    if cfg!(windows) {
        return std::env::temp_dir().join("alphaterm");
    }
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join("alphaterm")
}

/// A file counts as text when its start has no NUL bytes and is valid UTF-8.
fn is_text_file(path: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut buf = Vec::with_capacity(8192);
    if file.take(8192).read_to_end(&mut buf).is_err() || buf.contains(&0) {
        return false;
    }
    match std::str::from_utf8(&buf) {
        Ok(_) => true,
        // A multi-byte character cut off at the 8 KiB boundary is fine.
        Err(e) => e.error_len().is_none(),
    }
}

/// What the user has typed after the waiting prompt.
fn typed_input(st: &crate::pane::PaneState) -> String {
    let Some(block) = st.blocks.waiting_prompt() else { return String::new() };
    let term = &st.term;
    let cursor = term.grid().cursor.point.line;
    let Some(mark) = blocks::find_mark(term, block.id, cursor, 200) else { return String::new() };
    let end = blocks::logical_end(term, cursor.max(mark));
    let text = term.bounds_to_string(Point::new(mark, Column(0)), Point::new(end, Column(term.columns() - 1)));
    let text = text.strip_prefix(block.prompt_tail.as_str()).unwrap_or("");
    text.trim().to_string()
}

/// Write the shell integration scripts: (bash, PowerShell).
fn write_integration_files() -> (Option<PathBuf>, Option<PathBuf>) {
    let dir = runtime_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return (None, None);
    }
    let write = |name: &str, contents: &str| {
        let path = dir.join(name);
        std::fs::write(&path, contents).ok().map(|_| path)
    };
    (
        write("bash-integration.bash", include_str!("shell/bashrc.bash")),
        write("powershell-integration.ps1", include_str!("shell/integration.ps1")),
    )
}

/// Interpret `\r`, `\n`, `\t` and `\e` escapes (for ALPHATERM_TEST_INPUT).
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('r') => out.push('\r'),
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('e') => out.push('\x1b'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_text_files() {
        let dir = std::env::temp_dir().join(format!("alphaterm-text-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("notes.md");
        std::fs::write(&text, "# hello\nsome text, été\n").unwrap();
        let empty = dir.join("empty.txt");
        std::fs::write(&empty, "").unwrap();
        let binary = dir.join("blob.bin");
        std::fs::write(&binary, [0x7f, b'E', b'L', b'F', 0, 1, 2]).unwrap();
        let latin1 = dir.join("latin1.txt");
        std::fs::write(&latin1, [b'c', b'a', b'f', 0xe9, b'!']).unwrap();
        assert!(is_text_file(&text));
        assert!(is_text_file(&empty));
        assert!(!is_text_file(&binary));
        assert!(!is_text_file(&latin1));
        assert!(!is_text_file(&dir.join("missing")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn shell_commands_from_config() {
        let mut cfg = Config::default();
        cfg.shell.program = Some("ssh my-box -p 2222".into());
        assert_eq!(shell_command(&cfg), ("ssh".to_string(), vec!["my-box".to_string(), "-p".into(), "2222".into()]));
        cfg.shell.program = Some("  ".into());
        assert!(shell_command(&cfg).1.is_empty());
        // An existing file is taken as is, even with spaces in its path.
        let dir = std::env::temp_dir().join("alphaterm test shell");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("my shell");
        std::fs::write(&file, "").unwrap();
        cfg.shell.program = Some(file.to_string_lossy().into_owned());
        assert_eq!(shell_command(&cfg), (file.to_string_lossy().into_owned(), Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shell_quotes_paths() {
        assert_eq!(shell_quote(ShellKind::Bash, "/a b/it's.txt"), "'/a b/it'\\''s.txt'");
        assert_eq!(shell_quote(ShellKind::PowerShell, r"C:\it's dir"), r"'C:\it''s dir'");
    }
}
