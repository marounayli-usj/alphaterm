//! Detects URLs, OSC 8 hyperlinks and existing file paths (with optional `:line:col`) under the mouse.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Point};
use alacritty_terminal::term::cell::Flags;
use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Url(String),
    File { path: PathBuf, line: Option<u32>, column: Option<u32> },
    Dir(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub target: LinkTarget,
    /// Cells covered by the link, in order.
    pub cells: Vec<Point>,
}

fn url_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?:https?|ftp|file)://[^\s<>"'`\x00-\x1f\x7f]+"#).unwrap())
}

const WORD_DELIMITERS: &[char] = &['"', '\'', '`', '<', '>', '(', ')', '[', ']', '{', '}', '|', ',', ';', '='];

pub fn link_at<T>(term: &Term<T>, point: Point, cwd: Option<&Path>) -> Option<Link> {
    let grid = term.grid();
    if point.line < grid.topmost_line() || point.line > grid.bottommost_line() || point.column.0 >= term.columns() {
        return None;
    }

    // OSC 8 hyperlinks set by programs.
    if let Some(link) = grid[point].hyperlink().filter(|h| !h.uri().starts_with("myterm:")) {
        let (chars, points) = logical_line(term, point);
        let idx = points.iter().position(|p| *p == point)?;
        let same = |p: &Point| grid[*p].hyperlink().as_ref() == Some(&link);
        let mut start = idx;
        while start > 0 && same(&points[start - 1]) {
            start -= 1;
        }
        let mut end = idx;
        while end + 1 < points.len() && same(&points[end + 1]) {
            end += 1;
        }
        let _ = chars;
        let uri = link.uri().to_string();
        let target = match uri.strip_prefix("file://") {
            Some(rest) => {
                let path = PathBuf::from(&rest[rest.find('/').unwrap_or(0)..]);
                if path.is_dir() { LinkTarget::Dir(path) } else { LinkTarget::File { path, line: None, column: None } }
            },
            None => LinkTarget::Url(uri),
        };
        return Some(Link { target, cells: points[start..=end].to_vec() });
    }

    let (chars, points) = logical_line(term, point);
    let idx = points.iter().position(|p| *p == point)?;
    if chars[idx].is_whitespace() {
        return None;
    }
    let text: String = chars.iter().collect();

    // URLs.
    for m in url_regex().find_iter(&text) {
        let start = text[..m.start()].chars().count();
        let mut url = m.as_str().to_string();
        trim_url(&mut url);
        let end = start + url.chars().count();
        if idx >= start && idx < end {
            return Some(Link { target: LinkTarget::Url(url), cells: points[start..end].to_vec() });
        }
    }

    // A path-like word, which must exist on disk.
    let is_delim = |c: char| c.is_whitespace() || WORD_DELIMITERS.contains(&c);
    let mut start = idx;
    while start > 0 && !is_delim(chars[start - 1]) {
        start -= 1;
    }
    let mut end = idx + 1;
    while end < chars.len() && !is_delim(chars[end]) {
        end += 1;
    }
    while end > start && matches!(chars[end - 1], '.' | ':' | '!' | '?') {
        end -= 1;
    }
    if idx >= end {
        return None;
    }
    let word: String = chars[start..end].iter().collect();
    let (target, used) = resolve_path(&word, cwd)?;
    let used_chars = word[..used].chars().count();
    Some(Link { target, cells: points[start..start + used_chars].to_vec() })
}

fn trim_url(url: &mut String) {
    loop {
        let Some(last) = url.chars().last() else { return };
        let unbalanced_paren = last == ')' && url.matches('(').count() < url.matches(')').count();
        if matches!(last, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"') || unbalanced_paren {
            url.pop();
        } else {
            return;
        }
    }
}

/// Resolve `path[:line[:col]]`. Returns the target and how many bytes of `word` it used.
fn resolve_path(word: &str, cwd: Option<&Path>) -> Option<(LinkTarget, usize)> {
    let parts: Vec<&str> = word.split(':').collect();
    // Try the longest prefix of ':'-separated parts that exists (paths may contain ':').
    for n in (1..=parts.len()).rev() {
        let candidate = parts[..n].join(":");
        if candidate.is_empty() {
            continue;
        }
        let Some(path) = existing_path(&candidate, cwd) else { continue };
        let mut used = candidate.len();
        let mut numbers = Vec::new();
        for part in &parts[n..] {
            match part.parse::<u32>() {
                Ok(v) if numbers.len() < 2 => {
                    numbers.push(v);
                    used += 1 + part.len();
                },
                _ => break,
            }
        }
        let target = if path.is_dir() {
            LinkTarget::Dir(path)
        } else {
            LinkTarget::File { path, line: numbers.first().copied(), column: numbers.get(1).copied() }
        };
        return Some((target, used));
    }
    None
}

fn existing_path(candidate: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    // Bare words without a slash or a dot are almost never meant as paths.
    if !candidate.contains('/') && !candidate.contains('\\') && !candidate.contains('.') {
        return None;
    }
    if candidate == "." || candidate == ".." || candidate.chars().all(|c| c == '/' || c == '.') {
        return None;
    }
    let expand = |s: &str| -> Option<PathBuf> {
        if let Some(rest) = s.strip_prefix("~/") {
            Some(dirs::home_dir()?.join(rest))
        } else if Path::new(s).is_absolute() {
            Some(PathBuf::from(s))
        } else {
            Some(cwd?.join(s))
        }
    };
    let direct = expand(candidate)?;
    if direct.exists() {
        return Some(direct);
    }
    // `git diff` prints a/ and b/ prefixes.
    for prefix in ["a/", "b/"] {
        if let Some(rest) = candidate.strip_prefix(prefix) {
            let p = expand(rest)?;
            if p.exists() {
                return Some(p);
            }
        }
    }
    None
}

/// Characters and their grid points for the soft-wrapped line containing `point`.
fn logical_line<T>(term: &Term<T>, point: Point) -> (Vec<char>, Vec<Point>) {
    let grid = term.grid();
    let last = Column(term.columns() - 1);
    let mut start = point.line;
    while start > grid.topmost_line() && grid[start - 1i32][last].flags.contains(Flags::WRAPLINE) {
        start -= 1;
    }
    let mut end = point.line;
    while end < grid.bottommost_line() && grid[end][last].flags.contains(Flags::WRAPLINE) {
        end += 1;
    }
    let mut chars = Vec::new();
    let mut points = Vec::new();
    let mut line = start;
    while line <= end {
        for col in 0..term.columns() {
            let cell = &grid[line][Column(col)];
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            chars.push(if cell.c == '\0' { ' ' } else { cell.c });
            points.push(Point::new(line, Column(col)));
        }
        line += 1;
    }
    (chars, points)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trims_url_punctuation() {
        let mut url = "https://example.com/a_(b).".to_string();
        trim_url(&mut url);
        assert_eq!(url, "https://example.com/a_(b)");
        let mut url = "https://example.com/x)".to_string();
        trim_url(&mut url);
        assert_eq!(url, "https://example.com/x");
    }

    #[test]
    fn resolves_paths_with_line_numbers() {
        let cwd = Path::new(env!("CARGO_MANIFEST_DIR"));
        let (target, used) = resolve_path("src/main.rs:10:5:", Some(cwd)).unwrap();
        assert_eq!(used, "src/main.rs:10:5".len());
        assert_eq!(target, LinkTarget::File { path: cwd.join("src/main.rs"), line: Some(10), column: Some(5) });
        let (target, _) = resolve_path("b/src/main.rs", Some(cwd)).unwrap();
        assert!(matches!(target, LinkTarget::File { .. }));
        assert!(resolve_path("nonexistent/file.rs", Some(cwd)).is_none());
        assert!(resolve_path("hello", Some(cwd)).is_none());
    }
}
