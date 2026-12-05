//! Mouse input: hover, clicks, drags, selection, mouse reporting and the wheel.

use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Direction, Line, Point};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::{ClipboardType, TermMode};
use winit::event::{ElementState, MouseButton as WinitButton, MouseScrollDelta};
use winit::window::{CursorIcon, ResizeDirection, Window};

use super::types::{Drag, DropAction, Hit};
use super::App;
use crate::blocks;
use crate::input::{self, MouseButton};
use crate::layout::{Axis, Divider, Rect};
use crate::links;
use crate::pane::{GridSize, PaneId};

impl App {
    pub(super) fn hit_at(&self, x: f32, y: f32) -> Option<Hit> {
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

    pub(super) fn update_hover(&mut self) {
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

    pub(super) fn on_mouse_move(&mut self, x: f32, y: f32) {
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

    pub(super) fn on_mouse_button(&mut self, button: WinitButton, state: ElementState) {
        let (x, y) = self.mouse.pos;
        let pressed = state == ElementState::Pressed;
        let window = match &self.window {
            Some(w) => w.clone(),
            None => return,
        };

        if !pressed {
            self.on_mouse_release(x, y);
            return;
        }
        if self.press_dismisses_popups(x, y, &window) {
            return;
        }
        let clicks = self.count_clicks(x, y);
        if button == WinitButton::Left && self.press_on_chrome(x, y, clicks, &window) {
            return;
        }
        self.press_in_pane(button, x, y, clicks);
    }

    /// A button was released: finish the drag in progress, if any.
    fn on_mouse_release(&mut self, x: f32, y: f32) {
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
    }

    /// Close the profile menu and panels and end text-field edits that a press outside them
    /// affects. Returns true when the press is used up by that.
    fn press_dismisses_popups(&mut self, x: f32, y: f32, window: &Window) -> bool {
        // The profile menu closes on any click; a click on one of its rows still acts.
        if self.profile_menu.open {
            self.profile_menu.open = false;
            self.request_redraw();
            match self.hit_at(x, y) {
                Some(hit @ (Hit::ProfileMenuOpen(_) | Hit::ProfileMenuEdit)) => {
                    self.activate_hit(hit, window);
                    return true;
                },
                Some(Hit::ProfileMenu) => return true,
                _ => {},
            }
        }

        // A click anywhere but the field being edited saves it, and anywhere but the delete
        // button cancels a pending delete.
        let hit = self.hit_at(x, y);
        if self.settings.editing.as_ref().is_some_and(|e| hit != Some(Hit::SettingsField(e.field))) {
            self.commit_edit();
        }
        if self.settings.confirm_delete && hit != Some(Hit::SettingsDeleteProfile) {
            self.settings.confirm_delete = false;
        }

        // While the appearance panel is open, a click outside it just closes it.
        if self.settings.open {
            match self.hit_at(x, y) {
                Some(Hit::SettingsPanel) => return true,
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
                    return true;
                },
            }
        }

        // While the shortcuts panel is open, a click outside it just closes it.
        if self.shortcuts.open {
            match self.hit_at(x, y) {
                Some(Hit::ShortcutsPanel) => return true,
                Some(Hit::ShortcutsToggle | Hit::ShortcutsClose) => {},
                _ => {
                    self.toggle_shortcuts();
                    return true;
                },
            }
        }
        false
    }

    /// Count a press as a single, double or triple click.
    fn count_clicks(&mut self, x: f32, y: f32) -> u8 {
        let now = Instant::now();
        let count = match self.mouse.last_click {
            Some((t, p, n)) if now - t < Duration::from_millis(400) && (p.0 - x).abs() < 5.0 && (p.1 - y).abs() < 5.0 => {
                n % 3 + 1
            },
            _ => 1,
        };
        self.mouse.last_click = Some((now, (x, y), count));
        count
    }

    /// A left press outside the panes: window edges, clickable things, the tab bar and pane
    /// dividers. Returns true when it was one of those.
    fn press_on_chrome(&mut self, x: f32, y: f32, clicks: u8, window: &Window) -> bool {
        if let Some(dir) = self.edge_at(x, y) {
            let _ = window.drag_resize_window(dir);
            return true;
        }
        if let Some(hit) = self.hit_at(x, y) {
            self.activate_hit(hit, window);
            return true;
        }
        if self.frame.tabbar.contains(x, y) {
            if clicks == 2 {
                window.set_maximized(!window.is_maximized());
            } else {
                let _ = window.drag_window();
            }
            return true;
        }
        if let Some(divider) = self.divider_at(x, y) {
            self.mouse.drag = Some(Drag::Divider { path: divider.path, axis: divider.axis, parent: divider.parent });
            return true;
        }
        false
    }

    /// A press inside a pane: focus it, then open a link, report the button to the program,
    /// select text or paste.
    fn press_in_pane(&mut self, button: WinitButton, x: f32, y: f32, clicks: u8) {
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

    pub(super) fn on_wheel(&mut self, delta: MouseScrollDelta) {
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

        if self.settings.open && self.settings.rect.is_some_and(|r| r.contains(x, y)) {
            self.settings.scroll = (self.settings.scroll - lines as f32 * 12.0 * self.scale).max(0.0);
            self.request_redraw();
            return;
        }

        if self.shortcuts.open && self.shortcuts.rect.is_some_and(|r| r.contains(x, y)) {
            self.shortcuts.scroll = (self.shortcuts.scroll - lines as f32 * 12.0 * self.scale).max(0.0);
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
}
