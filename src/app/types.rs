//! Plain data types shared by the application state, input handling and drawing.

use std::time::Instant;

use crate::input::MouseButton;
use crate::layout::{Axis, Divider, Rect};
use crate::pane::PaneId;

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
    BlockCopy {
        pane: PaneId,
        block: u32,
    },
    BlockToggle {
        pane: PaneId,
        block: u32,
    },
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
    pub(super) fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    pub(super) fn prev(&self) -> usize {
        self.text[..self.cursor].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    pub(super) fn next(&self) -> usize {
        self.text[self.cursor..].chars().next().map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }

    pub(super) fn backspace(&mut self, word: bool) {
        let mut start = self.prev();
        if word {
            let head = self.text[..self.cursor].trim_end();
            start = head.rfind(|c: char| c.is_whitespace() || c == '/').map_or(0, |i| i + 1);
        }
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    pub(super) fn delete(&mut self) {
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
    pub(super) origin: (f32, f32),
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

pub(super) enum Drag {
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
    pub(super) drag: Option<Drag>,
    pub(super) last_click: Option<(Instant, (f32, f32), u8)>,
    pub(super) pixel_scroll: f32,
    /// Last cell reported for mouse motion; xterm only reports when the cell changes.
    pub(super) last_motion: Option<(PaneId, usize, usize)>,
}

pub struct Toast {
    pub text: String,
    pub until: Instant,
}
