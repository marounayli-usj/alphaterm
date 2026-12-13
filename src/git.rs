//! Background `git status` for the status bar.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;

use winit::event_loop::EventLoopProxy;

use crate::pane::UserEvent;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitInfo {
    pub branch: String,
    pub detached: bool,
    pub has_upstream: bool,
    pub ahead: u32,
    pub behind: u32,
    pub staged: u32,
    pub modified: u32,
    pub untracked: u32,
    pub conflicts: u32,
}

impl GitInfo {
    pub fn is_clean(&self) -> bool {
        self.staged + self.modified + self.untracked + self.conflicts == 0
    }
}

pub struct GitWorker {
    tx: mpsc::Sender<PathBuf>,
}

impl GitWorker {
    pub fn new(proxy: EventLoopProxy<UserEvent>) -> GitWorker {
        let (tx, rx) = mpsc::channel::<PathBuf>();
        std::thread::Builder::new()
            .name("git-status".into())
            .spawn(move || {
                while let Ok(mut dir) = rx.recv() {
                    // Only the latest request matters.
                    while let Ok(newer) = rx.try_recv() {
                        dir = newer;
                    }
                    let info = status(&dir);
                    if proxy.send_event(UserEvent::Git(dir, info)).is_err() {
                        break;
                    }
                }
            })
            .expect("spawn git thread");
        GitWorker { tx }
    }

    pub fn request(&self, dir: PathBuf) {
        let _ = self.tx.send(dir);
    }
}

fn status(dir: &PathBuf) -> Option<GitInfo> {
    // A repository's own config can name programs for `git status` to run (core.fsmonitor), and
    // the status bar runs it in whatever folder the shell visits, so turn that off.
    let mut command = Command::new("git");
    // Without this, Windows opens a console window for every status check.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .args(["-c", "core.fsmonitor=false"])
        .arg("--no-optional-locks")
        .arg("-C")
        .arg(dir)
        .args(["status", "--porcelain=v2", "--branch"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(parse(&String::from_utf8_lossy(&output.stdout)))
}

pub fn parse(text: &str) -> GitInfo {
    let mut info = GitInfo::default();
    let mut oid = String::new();
    for line in text.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            info.detached = head == "(detached)";
            info.branch = head.to_string();
        } else if let Some(o) = line.strip_prefix("# branch.oid ") {
            oid = o.chars().take(7).collect();
        } else if line.starts_with("# branch.upstream ") {
            info.has_upstream = true;
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    info.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    info.behind = n.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") {
            let xy = line.as_bytes().get(2..4).unwrap_or(b"..");
            if xy[0] != b'.' {
                info.staged += 1;
            }
            if xy[1] != b'.' {
                info.modified += 1;
            }
        } else if line.starts_with("u ") {
            info.conflicts += 1;
        } else if line.starts_with("? ") {
            info.untracked += 1;
        }
    }
    if info.detached && !oid.is_empty() {
        info.branch = oid;
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_v2() {
        let text = "# branch.oid 1234567890abcdef\n# branch.head main\n# branch.upstream origin/main\n# branch.ab +2 -1\n1 .M N... 100644 100644 100644 a b src/x.rs\n1 M. N... 100644 100644 100644 a b src/y.rs\n1 MM N... 100644 100644 100644 a b src/z.rs\n? new.txt\nu UU N... 1 2 3 4 a b c conflict.rs\n";
        let info = parse(text);
        assert_eq!(info.branch, "main");
        assert_eq!((info.ahead, info.behind), (2, 1));
        assert_eq!((info.staged, info.modified, info.untracked, info.conflicts), (2, 2, 1, 1));
        assert!(info.has_upstream);
    }

    #[test]
    fn detached_head_shows_short_oid() {
        let info = parse("# branch.oid 1234567890abcdef\n# branch.head (detached)\n");
        assert!(info.detached);
        assert_eq!(info.branch, "1234567");
    }
}
