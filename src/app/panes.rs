//! Opening, closing, splitting and focusing panes and tabs.

use std::path::{Path, PathBuf};
use std::time::Instant;

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;

use super::App;
use super::helpers::{clear_line, cursor_shape, grid_size, shell_command, shell_quote, typed_input, which, write_integration_files};
use super::types::{Drag, DropAction, EntryDrag};
use crate::config::{self, Theme};
use crate::font::DEFAULT_FONT;
use crate::layout::{Axis, Node, Rect, Tab};
use crate::pane::{Pane, PaneId, ShellKind, SpawnOptions};

impl App {
    /// Start a pane. `profile` is the profile it is opened with ("" for the base settings), or
    /// `None` to follow the window's profile.
    fn spawn_pane(&mut self, cwd: Option<PathBuf>, estimate: Rect, profile: Option<String>) -> Option<PaneId> {
        self.renderer.as_ref()?;
        if let Some(name) = profile.as_deref().filter(|n| *n != self.config.profile)
            && !self.pinned.contains_key(name)
        {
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
        // The configured shell first, then the default one: a shell setting that cannot start
        // must not leave the window without a pane, which would close it.
        let configured = shell_command(&cfg);
        let mut without_program = cfg.clone();
        without_program.shell.program = None;
        let default = shell_command(&without_program);
        let mut attempts = vec![configured];
        if attempts[0] != default {
            attempts.push(default);
        }
        let mut failure: Option<String> = None;
        for (shell, args) in &attempts {
            let opts = SpawnOptions {
                shell,
                args,
                integration: match ShellKind::of(shell) {
                    _ if !cfg.shell.integration => None,
                    ShellKind::Bash => self.integration.0.as_deref(),
                    ShellKind::PowerShell => self.integration.1.as_deref(),
                    ShellKind::Other => None,
                },
                cwd: cwd.as_deref(),
                scrollback: cfg.scrollback,
                cursor_shape: cursor_shape(&cfg),
                cursor_blink: cfg.cursor.blink,
                theme: theme.clone(),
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
                    if failure.is_some() {
                        self.show_toast(format!("Could not start \u{201c}{}\u{201d}, using {shell}", attempts[0].0));
                    }
                    return Some(id);
                },
                Err(err) => {
                    log::error!("{err}");
                    failure.get_or_insert(err);
                },
            }
        }
        self.show_toast(failure?);
        None
    }

    /// Open a tab in the script's folder and run it there. The shell stays open afterwards so
    /// the output can be read.
    pub(super) fn run_script(&mut self, script: &Path) {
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
    pub(super) fn drop_entry(&mut self, id: PaneId, drag: &EntryDrag) {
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

    pub(super) fn send_pending_command(&mut self) {
        if let Some((id, command, _)) = self.pending_command.take()
            && let Some(pane) = self.panes.get(&id)
        {
            pane.write(command);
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

    pub(super) fn move_tab(&mut self, delta: i32) {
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

    pub(super) fn focus_pane(&mut self, id: PaneId) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        if tab.focused != id && tab.root.leaves().contains(&id) {
            let old = tab.focused;
            tab.focused = id;
            self.report_focus(old, false);
            self.report_focus(id, true);
            self.focus_changed();
        }
    }

    pub(super) fn cycle_pane(&mut self, delta: i32) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let leaves = tab.root.leaves();
        let Some(pos) = leaves.iter().position(|&id| id == tab.focused) else { return };
        let next = leaves[(pos as i32 + delta).rem_euclid(leaves.len() as i32) as usize];
        self.focus_pane(next);
    }

    pub(super) fn report_focus(&self, id: PaneId, focused: bool) {
        if let Some(pane) = self.panes.get(&id)
            && pane.state.lock().term.mode().contains(TermMode::FOCUS_IN_OUT)
        {
            pane.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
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

    pub(super) fn request_git(&mut self, dir: PathBuf) {
        self.git.last_request = Some(Instant::now());
        self.git.worker.request(dir);
    }
}
