//! Groups of related state owned by `App`.

use std::path::PathBuf;
use std::time::Instant;

use winit::event_loop::EventLoopProxy;

use super::types::{Field, Slider, TextEdit};
use crate::config::Theme;
use crate::git::{GitInfo, GitWorker};
use crate::layout::Rect;
use crate::pane::UserEvent;

/// The appearance panel.
#[derive(Default)]
pub struct SettingsPanel {
    pub open: bool,
    pub rect: Option<Rect>,
    pub scroll: f32,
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
}

/// The keyboard shortcuts panel.
#[derive(Default)]
pub struct ShortcutsPanel {
    pub open: bool,
    pub scroll: f32,
    /// Where the shortcuts panel was drawn last frame.
    pub rect: Option<Rect>,
}

/// The profile menu under the new-tab arrow.
#[derive(Default)]
pub struct ProfileMenu {
    /// The profile menu under the new-tab arrow is open.
    pub open: bool,
    /// The menu's rows ("" for Default) with each profile's colors, read when it opens.
    pub looks: Vec<(String, Theme)>,
}

/// Git status of the focused pane's folder, fetched in the background.
pub struct GitStatus {
    pub(super) worker: GitWorker,
    pub info: Option<(PathBuf, GitInfo)>,
    pub(super) last_request: Option<Instant>,
}

impl GitStatus {
    pub fn new(proxy: EventLoopProxy<UserEvent>) -> GitStatus {
        GitStatus { worker: GitWorker::new(proxy), info: None, last_request: None }
    }
}
