//! Automated test runs driven by environment variables, read only in builds with the
//! `test-harness` feature (`cargo run --features test-harness`), since they type into the shell:
//!
//! - ALPHATERM_TEST_SCRIPT: steps separated by " ;; ", run one by one (see `run_test_step`).
//! - ALPHATERM_TEST_INPUT: text to type, run after the script's steps.
//! - ALPHATERM_SCREENSHOT: save a screenshot of the window to this path, then exit.
//! - ALPHATERM_SCREENSHOT_DELAY: milliseconds before the screenshot (3000 by default).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use alacritty_terminal::term::ClipboardType;
use winit::event::{ElementState, MouseButton as WinitButton, MouseScrollDelta};
use winit::keyboard::ModifiersState;

use super::App;
use super::types::Field;
use crate::blocks;
use crate::layout::Axis;

pub(super) struct TestHarness {
    /// Automated test steps from ALPHATERM_TEST_SCRIPT (or ALPHATERM_TEST_INPUT), run one by one.
    steps: VecDeque<String>,
    next_step: Instant,
    pub(super) screenshot: Option<(PathBuf, Instant)>,
}

impl TestHarness {
    /// Read the environment. The first step runs 1.2 s after `now`.
    pub(super) fn from_env(now: Instant) -> TestHarness {
        if !cfg!(feature = "test-harness") {
            return TestHarness { steps: VecDeque::new(), next_step: now, screenshot: None };
        }
        let mut steps: VecDeque<String> =
            std::env::var("ALPHATERM_TEST_SCRIPT").map(|s| s.split(" ;; ").map(str::to_string).collect()).unwrap_or_default();
        if let Ok(text) = std::env::var("ALPHATERM_TEST_INPUT") {
            steps.push_back(format!("type {text}"));
        }
        let screenshot = std::env::var("ALPHATERM_SCREENSHOT").ok().map(|p| {
            let delay = std::env::var("ALPHATERM_SCREENSHOT_DELAY").ok().and_then(|d| d.parse().ok()).unwrap_or(3000);
            (PathBuf::from(p), now + Duration::from_millis(delay))
        });
        TestHarness { steps, next_step: now + Duration::from_millis(1200), screenshot }
    }
}

impl App {
    /// Run the next test step when it is due (one every 700 ms) and redraw once the screenshot
    /// is due. `soon` is told when to wake up next.
    pub(super) fn run_due_test_step(&mut self, now: Instant, soon: &mut impl FnMut(Instant)) {
        if !self.test.steps.is_empty() {
            if now >= self.test.next_step {
                if let Some(step) = self.test.steps.pop_front() {
                    self.run_test_step(&step);
                }
                self.test.next_step = now + Duration::from_millis(700);
            }
            soon(self.test.next_step);
        }
        if let Some((_, when)) = &self.test.screenshot {
            if now >= *when {
                self.request_redraw();
            } else {
                soon(*when);
            }
        }
    }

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
                if let Some(edit) = self.settings.editing.as_mut() {
                    edit.insert(arg);
                    self.request_redraw();
                }
            },
            "fieldclear" => {
                if let Some(edit) = self.settings.editing.as_mut() {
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
