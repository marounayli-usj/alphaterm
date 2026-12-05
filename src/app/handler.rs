//! The winit event handler: window creation, window and user events, timers, and drawing
//! frames.

use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::event::Event as TermEvent;
use alacritty_terminal::grid::Scroll;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
use winit::window::{Window, WindowId};

use super::App;
use crate::font::Fonts;
use crate::input;
use crate::pane::{PaneId, UserEvent};
use crate::renderer::Renderer;

impl App {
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

        if let Some((path, when)) = &self.test.screenshot {
            if Instant::now() >= *when {
                let (w, h, pixels) = renderer.capture(&list);
                match image::RgbaImage::from_raw(w, h, pixels) {
                    Some(img) => match img.save(path) {
                        Ok(()) => log::info!("Saved screenshot to {}", path.display()),
                        Err(e) => log::error!("Screenshot failed: {e}"),
                    },
                    None => log::error!("Screenshot buffer has the wrong size"),
                }
                self.test.screenshot = None;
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
                    self.git.info = info.map(|i| (dir, i));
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
            UserEvent::ConfigChanged => self.on_config_changed(),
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
                if self.settings.editing.is_some() {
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

        self.run_due_test_step(now, &mut soon);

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
            let due = self.git.last_request.map_or(now, |t| t + Duration::from_secs(5));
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
