//! Clipboard access and actions on the focused pane: changing folder, opening links and
//! files, copying command output, jumping between prompts, scrolling and zooming.

use std::path::Path;

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::term::{ClipboardType, TermMode};

use super::helpers::{clear_line, runtime_dir, shell_quote, spawn_detached, typed_input, which};
use super::App;
use crate::blocks;
use crate::input;
use crate::links::{Link, LinkTarget};
use crate::pane::{PaneId, ShellKind};

impl App {
    // ------------------------------------------------------------------ clipboard

    pub(super) fn clipboard_store(&self, ty: ClipboardType, text: &str) {
        if let Some(cb) = &self.clipboard {
            cb.store(ty, text);
        }
    }

    pub(super) fn clipboard_load(&self, ty: ClipboardType) -> String {
        self.clipboard.as_ref().map(|cb| cb.load(ty)).unwrap_or_default()
    }

    pub(super) fn paste(&mut self, ty: ClipboardType) {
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

    pub(super) fn copy_selection(&mut self, ty: ClipboardType) -> bool {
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

    pub(super) fn open_in_file_manager(&mut self, dir: &Path) {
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

    pub(super) fn open_link(&mut self, link: &Link) {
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

    pub(super) fn copy_block_output(&mut self, pane_id: PaneId, block: Option<u32>) {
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

    pub(super) fn jump_prompt(&mut self, direction: i32) {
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

    pub(super) fn change_font_size(&mut self, size: f32) {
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

    pub(super) fn scroll_focused(&mut self, scroll: Scroll) {
        if let Some(pane) = self.focused_pane() {
            pane.state.lock().term.scroll_display(scroll);
            self.request_redraw();
        }
    }
}
