//! The list shown in the shortcuts panel (status bar button or Ctrl+Shift+/).
//! Keep in sync with `App::handle_shortcut` and the README.

pub struct Section {
    pub title: &'static str,
    pub items: &'static [(&'static str, &'static str)],
}

pub const SECTIONS: &[Section] = &[
    Section {
        title: "Tabs",
        items: &[
            ("Ctrl+Shift+T", "New tab"),
            ("Ctrl+Shift+Q", "Close tab"),
            ("Ctrl+Shift+→ / ←", "Next / previous tab"),
            ("Alt+1 … 9", "Go to tab"),
            ("Ctrl+Shift+. / ,", "Move tab right / left"),
        ],
    },
    Section {
        title: "Panes",
        items: &[
            ("Ctrl+Shift+Enter", "Split pane"),
            ("Ctrl+Shift+\\", "Split side by side"),
            ("Ctrl+Shift+] / [", "Next / previous pane"),
            ("Ctrl+Shift+W", "Close pane"),
            ("Drag a divider", "Resize panes"),
        ],
    },
    Section {
        title: "Copy & paste",
        items: &[
            ("Ctrl+Shift+C", "Copy selection"),
            ("Ctrl+Shift+V", "Paste"),
            ("Shift+Insert", "Paste selection"),
            ("Middle-click", "Paste selection"),
            ("Double / triple click", "Select word / line"),
            ("Shift+drag", "Select inside vim, htop…"),
        ],
    },
    Section {
        title: "Scrolling & prompts",
        items: &[
            ("Shift+PgUp / PgDn", "Scroll a page"),
            ("Ctrl+Shift+↑ / ↓", "Scroll a line"),
            ("Ctrl+Shift+Home / End", "Scroll to top / bottom"),
            ("Ctrl+↑ / ↓", "Previous / next prompt"),
            ("Ctrl+Shift+Z / X", "Previous / next prompt"),
        ],
    },
    Section {
        title: "Command blocks & links",
        items: &[
            ("Ctrl+Shift+G", "Copy last command's output"),
            ("Hover a block", "Copy or collapse its output"),
            ("Ctrl+click", "Open link, file or folder"),
            ("Drag from folder panel", "Edit a text file / go to folder"),
        ],
    },
    Section {
        title: "Window & settings",
        items: &[
            ("Ctrl+Shift+B", "Toggle folder panel"),
            ("Ctrl+Shift+= / -", "Bigger / smaller font"),
            ("Ctrl+Shift+Backspace", "Reset font size"),
            ("Ctrl+Shift+N", "New window"),
            ("Ctrl+Shift+P", "Next profile"),
            ("Ctrl+Shift+1 … 9", "New tab with a profile"),
            ("Ctrl+Shift+F2", "Edit config"),
            ("Ctrl+Shift+F5", "Reload config"),
            ("Ctrl+Shift+/", "Show this list"),
        ],
    },
];
