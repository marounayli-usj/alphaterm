//! Free functions used across the app: pane sizing, shell commands and quoting, finding and
//! starting programs, and the shell integration files.

use std::path::{Path, PathBuf};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Point};
use alacritty_terminal::vte::ansi::CursorShape;

use crate::blocks;
use crate::config::Config;
use crate::layout::Rect;
use crate::pane::{GridSize, ShellKind};

pub fn grid_size(rect: Rect, pad: f32, cell_width: f32, cell_height: f32) -> GridSize {
    GridSize {
        cols: (((rect.w - 2.0 * pad) / cell_width).floor() as usize).max(2),
        rows: (((rect.h - 2.0 * pad) / cell_height).floor() as usize).max(1),
        cell_width,
        cell_height,
    }
}

/// Quote a single argument for the given shell.
pub(super) fn shell_quote(kind: ShellKind, s: &str) -> String {
    match kind {
        ShellKind::PowerShell => format!("'{}'", s.replace('\'', "''")),
        _ => format!("'{}'", s.replace('\'', r"'\''")),
    }
}

/// Keys that clear a half-typed command line. Bash's Ctrl+E Ctrl+U cuts it into the kill ring
/// (Ctrl+Y restores it); PSReadLine has no binding that is safe to send blind, so nothing.
pub(super) fn clear_line(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::PowerShell => "",
        _ => "\x05\x15",
    }
}

/// Full path of a program on PATH (trying `.exe`, `.cmd` and `.bat` on Windows).
fn find_program(program: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let extensions: &[&str] = if cfg!(windows) { &["", ".exe", ".cmd", ".bat"] } else { &[""] };
    std::env::split_paths(&paths).find_map(|dir| extensions.iter().map(|ext| dir.join(format!("{program}{ext}"))).find(|p| p.is_file()))
}

pub(super) fn which(program: &str) -> bool {
    find_program(program).is_some()
}

/// Start a program without waiting for it, reaping it in the background.
pub(super) fn spawn_detached(program: &str, args: &[&std::ffi::OsStr]) {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Batch wrappers such as VS Code's `code.cmd` only run through cmd.
        let script =
            find_program(program).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat")));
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

pub(super) fn cursor_shape(cfg: &Config) -> CursorShape {
    match cfg.cursor.shape.as_str() {
        "block" => CursorShape::Block,
        "underline" => CursorShape::Underline,
        _ => CursorShape::Beam,
    }
}

/// The program and arguments new panes start with. A configured program that is not a file
/// is split like a command line, so `ssh my-box` works.
pub(super) fn shell_command(cfg: &Config) -> (String, Vec<String>) {
    if let Some(program) = cfg.shell.program.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        if Path::new(program).is_file() {
            return (program.to_string(), Vec::new());
        }
        let mut words = crate::pane::split_command(program);
        if !words.is_empty() {
            let first = user_program(&words.remove(0));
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

/// A command name that is not on `PATH` but is in the user's own program folder (`~/.local/bin`)
/// becomes its full path there. Shells add that folder in their startup files, which a
/// terminal started from the desktop has not read.
fn user_program(program: &str) -> String {
    if program.contains(['/', '\\']) || which(program) {
        return program.to_string();
    }
    let local = dirs::home_dir().map(|home| home.join(".local/bin").join(program));
    match local {
        Some(path) if path.is_file() => path.to_string_lossy().into_owned(),
        _ => program.to_string(),
    }
}

/// Per-user scratch directory, shared with the shell integrations (which use the same paths).
pub(super) fn runtime_dir() -> PathBuf {
    if cfg!(windows) {
        return std::env::temp_dir().join("alphaterm");
    }
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join("alphaterm")
}

/// A file counts as text when its first 8 KiB have no NUL bytes and no control characters
/// other than the ones text uses (tab, line breaks, form feed, backspace, escape). The
/// encoding does not matter, so files in Latin-1 or Windows-1252 are text too.
pub(super) fn is_text_file(path: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else { return false };
    let mut buf = Vec::with_capacity(8192);
    if file.take(8192).read_to_end(&mut buf).is_err() {
        return false;
    }
    buf.iter().all(|&b| b >= 0x20 || matches!(b, 0x08..=0x0d | 0x1b))
}

/// What the user has typed after the waiting prompt.
pub(super) fn typed_input(st: &crate::pane::PaneState) -> String {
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
pub(super) fn write_integration_files() -> (Option<PathBuf>, Option<PathBuf>) {
    let dir = runtime_dir();
    if std::fs::create_dir_all(&dir).is_err() {
        return (None, None);
    }
    let write = |name: &str, contents: &str| {
        let path = dir.join(name);
        std::fs::write(&path, contents).ok().map(|_| path)
    };
    (
        write("bash-integration.bash", include_str!("../shell/bashrc.bash")),
        write("powershell-integration.ps1", include_str!("../shell/integration.ps1")),
    )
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
        // Not UTF-8, but still text an editor can open.
        assert!(is_text_file(&latin1));
        let controls = dir.join("controls.dat");
        std::fs::write(&controls, [b'a', 0x01, b'b', 0x1f, b'\n']).unwrap();
        assert!(!is_text_file(&controls));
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
    fn user_programs_keep_paths_and_unknown_names() {
        assert_eq!(user_program("/opt/tools/my shell"), "/opt/tools/my shell");
        assert_eq!(user_program("alphaterm-no-such-program"), "alphaterm-no-such-program");
    }

    #[test]
    fn shell_quotes_paths() {
        assert_eq!(shell_quote(ShellKind::Bash, "/a b/it's.txt"), "'/a b/it'\\''s.txt'");
        assert_eq!(shell_quote(ShellKind::PowerShell, r"C:\it's dir"), r"'C:\it''s dir'");
    }
}
