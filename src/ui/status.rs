//! The status bar: git status on the left; the shortcuts button, the active profile, the
//! working directory and the grid size on the right.

use super::painter::Painter;
use super::text::short_path;
use crate::app::{App, Hit};
use crate::config::with_alpha;
use crate::draw::DrawList;
use crate::git::GitInfo;
use crate::layout::Rect;

impl App {
    pub(super) fn draw_status(&mut self, list: &mut DrawList, hovered: &Option<Hit>) {
        let mut p = self.painter(list, hovered.as_ref());
        let s = p.s;
        let st = self.frame.status;
        p.clip = st.clip();
        p.list.rect(st.x, st.y, st.w, 1.0, with_alpha(p.theme.chrome_highlight, 0.7));
        let y = st.y + ((st.h - p.ui.height) / 2.0).round();

        let cwd = self.focused_pane().and_then(|pane| pane.cwd());
        let git = self.git.info.as_ref().filter(|(dir, _)| Some(dir) == cwd.as_ref()).map(|(_, g)| g);
        if let Some(g) = git {
            draw_git(&mut p, st.x + 12.0 * s, y, g);
        }

        // Right side: the shortcuts button, grid size after a resize, then the working directory.
        let label = "\u{f11c}  Shortcuts";
        let bw = p.text_width(label) + 20.0 * s;
        let br = Rect::new(st.right() - bw - 6.0 * s, st.y + 3.0 * s, bw, st.h - 5.0 * s);
        let hover = p.is_hovered(&Hit::ShortcutsToggle);
        let (bg, fg) = if self.shortcuts.open {
            (Some(with_alpha(p.theme.accent, 0.18)), p.theme.accent)
        } else if hover {
            (Some(p.theme.chrome_highlight), p.theme.foreground)
        } else {
            (None, p.theme.chrome_dim)
        };
        p.text_button(br, 5.0 * s, bg, label, y, fg);
        p.hit(br, Hit::ShortcutsToggle);
        let mut right = br.x - 14.0 * s;
        // The active profile; opens the appearance panel, where profiles are switched.
        if !self.config.profile.is_empty() {
            let label = format!("\u{f007}  {}", self.config.profile);
            let pw = p.text_width(&label) + 20.0 * s;
            let pr = Rect::new(right + 8.0 * s - pw, br.y, pw, br.h);
            let hover = p.is_hovered(&Hit::SettingsToggle);
            let bg = if self.settings.open {
                Some(with_alpha(p.theme.accent, 0.18))
            } else if hover {
                Some(p.theme.chrome_highlight)
            } else {
                None
            };
            p.text_button(pr, 5.0 * s, bg, &label, y, p.theme.accent);
            p.hit(pr, Hit::SettingsToggle);
            right = pr.x - 14.0 * s;
        }
        if let Some(path) = &cwd {
            let max_chars = ((st.w * 0.45) / p.ui.width) as usize;
            let text = short_path(path, max_chars);
            let w = p.text_width(&text);
            right -= w;
            p.text(right, y, &text, p.theme.chrome_dim, w + 1.0);
            right -= 16.0 * s;
        }
        if self.resized_at.is_some() {
            if let Some(pane) = self.focused_pane() {
                let text = format!("{}×{}", pane.size.cols, pane.size.rows);
                let w = p.text_width(&text);
                right -= w;
                p.bold(right, y, &text, p.theme.accent, w + 1.0);
            }
        }
        let hits = p.hits;
        self.add_hits(hits);
    }
}

/// Branch, commits ahead and behind, then a check mark or the counts of changed files.
fn draw_git(p: &mut Painter, mut x: f32, y: f32, g: &GitInfo) {
    let s = p.s;
    let max_w = 400.0 * s;
    let theme = p.theme.clone();
    x = p.text(x, y, "\u{e0a0}", theme.accent, max_w);
    x = p.bold(x + 2.0 * s, y, &g.branch, theme.foreground, max_w);
    x += 8.0 * s;
    if g.ahead > 0 {
        x = p.text(x, y, &format!("↑{}", g.ahead), theme.foreground, max_w) + 6.0 * s;
    }
    if g.behind > 0 {
        x = p.text(x, y, &format!("↓{}", g.behind), theme.foreground, max_w) + 6.0 * s;
    }
    if g.is_clean() {
        p.text(x, y, "\u{f00c}", theme.success, max_w);
    } else {
        for (count, label, color) in [
            (g.staged, "+", theme.success),
            (g.modified, "~", theme.palette[3]),
            (g.untracked, "?", theme.chrome_dim),
            (g.conflicts, "!", theme.error),
        ] {
            if count > 0 {
                x = p.text(x, y, &format!("{label}{count}"), color, max_w) + 8.0 * s;
            }
        }
    }
}
