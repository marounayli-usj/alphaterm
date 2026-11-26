//! The right-hand folder panel: a flat listing of the focused pane's working directory.

use std::path::{Path, PathBuf};
use std::time::Instant;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use winit::event_loop::EventLoopProxy;

use crate::config::{rgb, Color};
use crate::pane::UserEvent;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    pub is_parent: bool,
}

pub struct Sidebar {
    pub visible: bool,
    /// Width in logical pixels.
    pub width: f32,
    pub show_hidden: bool,
    pub dir: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub error: Option<String>,
    /// First visible row.
    pub scroll: f32,
    watcher: Option<RecommendedWatcher>,
    pub last_load: Option<Instant>,
    pub reload_pending: bool,
}

impl Sidebar {
    pub fn new(visible: bool, width: f32, show_hidden: bool) -> Sidebar {
        Sidebar {
            visible,
            width,
            show_hidden,
            dir: None,
            entries: Vec::new(),
            error: None,
            scroll: 0.0,
            watcher: None,
            last_load: None,
            reload_pending: false,
        }
    }

    /// Show `dir`, watching it for changes. Does nothing if it is already shown.
    pub fn set_dir(&mut self, dir: PathBuf, proxy: &EventLoopProxy<UserEvent>) {
        if self.dir.as_deref() == Some(dir.as_path()) {
            return;
        }
        self.scroll = 0.0;
        self.watcher = None;
        let watched = dir.clone();
        let proxy = proxy.clone();
        let watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(event) = res {
                if !matches!(event.kind, notify::EventKind::Access(_)) {
                    let _ = proxy.send_event(UserEvent::DirChanged(watched.clone()));
                }
            }
        });
        if let Ok(mut watcher) = watcher {
            if watcher.watch(&dir, RecursiveMode::NonRecursive).is_ok() {
                self.watcher = Some(watcher);
            }
        }
        self.dir = Some(dir);
        self.reload();
    }

    pub fn reload(&mut self) {
        self.last_load = Some(Instant::now());
        self.reload_pending = false;
        let Some(dir) = self.dir.clone() else { return };
        match list_dir(&dir, self.show_hidden) {
            Ok(entries) => {
                self.entries = entries;
                self.error = None;
            },
            Err(err) => {
                self.entries.clear();
                if let Some(parent) = dir.parent() {
                    self.entries.push(parent_entry(parent));
                }
                self.error = Some(err.to_string());
            },
        }
        let max_scroll = self.entries.len().saturating_sub(1) as f32;
        self.scroll = self.scroll.clamp(0.0, max_scroll);
    }
}

fn parent_entry(parent: &Path) -> Entry {
    Entry { name: "..".into(), path: parent.to_path_buf(), is_dir: true, is_link: false, is_parent: true }
}

pub fn list_dir(dir: &Path, show_hidden: bool) -> std::io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let name = item.file_name().to_string_lossy().into_owned();
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let file_type = item.file_type().ok();
        let is_link = file_type.is_some_and(|t| t.is_symlink());
        // Follow symlinks so linked folders behave like folders.
        let is_dir = if is_link { path.is_dir() } else { file_type.is_some_and(|t| t.is_dir()) };
        entries.push(Entry { name, path, is_dir, is_link, is_parent: false });
    }
    entries.sort_by(|a, b| {
        b.is_dir.cmp(&a.is_dir).then_with(|| {
            let (ka, kb) = (a.name.trim_start_matches('.'), b.name.trim_start_matches('.'));
            ka.to_lowercase().cmp(&kb.to_lowercase()).then_with(|| a.name.cmp(&b.name))
        })
    });
    if let Some(parent) = dir.parent() {
        entries.insert(0, parent_entry(parent));
    }
    Ok(entries)
}

/// Nerd Font icon and color for an entry.
pub fn icon(entry: &Entry, dir_color: Color, file_color: Color) -> (char, Color) {
    if entry.is_parent {
        return ('\u{f148}', dir_color);
    }
    if entry.is_dir {
        let c = match entry.name.as_str() {
            ".git" => ('\u{e702}', rgb(0xf7768e)),
            _ => ('\u{f07b}', dir_color),
        };
        return c;
    }
    let name = entry.name.to_lowercase();
    let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match (name.as_str(), ext) {
        ("cargo.toml" | "cargo.lock", _) => ('\u{e7a8}', rgb(0xff9e64)),
        ("makefile" | "justfile", _) => ('\u{f013}', rgb(0x9aa5ce)),
        ("dockerfile", _) => ('\u{e7b0}', rgb(0x7dcfff)),
        (".gitignore" | ".gitmodules" | ".gitattributes", _) => ('\u{e702}', rgb(0xf7768e)),
        (_, "rs") => ('\u{e7a8}', rgb(0xff9e64)),
        (_, "py") => ('\u{e73c}', rgb(0xe0af68)),
        (_, "js" | "mjs" | "cjs" | "jsx") => ('\u{e74e}', rgb(0xe0af68)),
        (_, "ts" | "tsx") => ('\u{e628}', rgb(0x7aa2f7)),
        (_, "md" | "markdown") => ('\u{e73e}', rgb(0x7dcfff)),
        (_, "json") => ('\u{e60b}', rgb(0xe0af68)),
        (_, "toml" | "yaml" | "yml" | "ini" | "conf" | "cfg") => ('\u{e615}', rgb(0x9aa5ce)),
        (_, "html" | "htm") => ('\u{e736}', rgb(0xff9e64)),
        (_, "css" | "scss") => ('\u{e749}', rgb(0x7aa2f7)),
        (_, "sh" | "bash" | "zsh" | "fish") => ('\u{f489}', rgb(0x9ece6a)),
        (_, "c" | "h") => ('\u{e61e}', rgb(0x7aa2f7)),
        (_, "cpp" | "cc" | "hpp" | "cxx") => ('\u{e61d}', rgb(0x7aa2f7)),
        (_, "go") => ('\u{e627}', rgb(0x7dcfff)),
        (_, "java") => ('\u{e738}', rgb(0xf7768e)),
        (_, "lock") => ('\u{f023}', rgb(0x565f89)),
        (_, "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico") => ('\u{f1c5}', rgb(0xbb9af7)),
        (_, "pdf") => ('\u{f1c1}', rgb(0xf7768e)),
        (_, "zip" | "tar" | "gz" | "xz" | "zst" | "7z" | "rar" | "bz2") => ('\u{f1c6}', rgb(0xe0af68)),
        (_, "mp3" | "flac" | "wav" | "ogg" | "m4a") => ('\u{f1c7}', rgb(0xbb9af7)),
        (_, "mp4" | "mkv" | "webm" | "mov" | "avi") => ('\u{f1c8}', rgb(0xbb9af7)),
        (_, "txt" | "log") => ('\u{f0f6}', file_color),
        _ => ('\u{f15b}', file_color),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_dirs_first_with_parent() {
        let dir = std::env::temp_dir().join(format!("myterm-sidebar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("zdir")).unwrap();
        std::fs::create_dir_all(dir.join("Adir")).unwrap();
        std::fs::write(dir.join("b.txt"), "").unwrap();
        std::fs::write(dir.join(".hidden"), "").unwrap();
        let names: Vec<_> = list_dir(&dir, true).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["..", "Adir", "zdir", "b.txt", ".hidden"]);
        let names: Vec<_> = list_dir(&dir, false).unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, vec!["..", "Adir", "zdir", "b.txt"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
