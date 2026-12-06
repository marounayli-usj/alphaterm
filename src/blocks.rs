//! Command blocks from OSC 133 shell integration.
//!
//! Each command gets an id. When the prompt finishes drawing (`133;B`) we tag the first cell of
//! the prompt's last logical line with an invisible hyperlink `myterm:block:<id>`. The tag moves
//! with the text as it scrolls, and because it sits at the start of a logical (unwrapped) line
//! it stays in column 0 when lines are re-wrapped on resize. Line counts are also kept in
//! logical lines for the same reason.

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, Flags, Hyperlink};

const MARK_PREFIX: &str = "myterm:block:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockState {
    /// Prompt shown, waiting for input.
    Prompt,
    Running,
    Done,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub id: u32,
    pub state: BlockState,
    /// Logical lines of prompt above the tagged line.
    pub prompt_lines: usize,
    /// Text of the tagged line up to where input starts (the last line of the prompt).
    pub prompt_tail: String,
    /// Logical lines from the tagged line to the first output line.
    pub command_lines: Option<usize>,
    pub command: String,
    pub exit_code: Option<i32>,
    pub started: Option<Instant>,
    pub finished: Option<Instant>,
}

#[derive(Default)]
pub struct Blocks {
    pub map: HashMap<u32, Block>,
    next_id: u32,
    pub current: Option<u32>,
    in_prompt: bool,
    newlines_in_prompt: usize,
    /// Set once any OSC 133 mark was seen, i.e. the shell is integrated.
    pub active: bool,
    /// Blocks whose output is folded away.
    pub collapsed: HashSet<u32>,
}

pub fn block_mark(cell: &Cell) -> Option<u32> {
    cell.extra.as_ref()?;
    let link = cell.hyperlink()?;
    link.uri().strip_prefix(MARK_PREFIX)?.parse().ok()
}

fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    term.grid()[line][Column(term.columns() - 1)].flags.contains(Flags::WRAPLINE)
}

/// First row of the logical line containing `line`.
pub fn logical_start<T>(term: &Term<T>, mut line: Line) -> Line {
    let top = term.grid().topmost_line();
    while line > top && wraps(term, line - 1i32) {
        line -= 1;
    }
    line
}

/// Last row of the logical line containing `line`.
pub fn logical_end<T>(term: &Term<T>, mut line: Line) -> Line {
    let bottom = term.grid().bottommost_line();
    while line < bottom && wraps(term, line) {
        line += 1;
    }
    line
}

/// Start of the logical line `n` logical lines above the one containing `line`.
pub fn logical_up<T>(term: &Term<T>, line: Line, n: usize) -> Line {
    let top = term.grid().topmost_line();
    let mut start = logical_start(term, line);
    for _ in 0..n {
        if start <= top {
            break;
        }
        start = logical_start(term, start - 1i32);
    }
    start
}

/// Start of the logical line `n` logical lines below the one containing `line`.
pub fn logical_down<T>(term: &Term<T>, line: Line, n: usize) -> Line {
    let mut line = logical_start(term, line);
    for _ in 0..n {
        line = logical_end(term, line) + 1i32;
    }
    line
}

/// Search column 0 upward from `from` for the tag of block `id`.
pub fn find_mark<T>(term: &Term<T>, id: u32, from: Line, max_lines: usize) -> Option<Line> {
    let top = term.grid().topmost_line();
    let mut line = from.min(term.grid().bottommost_line());
    let mut n = 0;
    while line >= top && n < max_lines {
        if block_mark(&term.grid()[line][Column(0)]) == Some(id) {
            return Some(line);
        }
        line -= 1;
        n += 1;
    }
    None
}

fn line_text<T>(term: &Term<T>, from: Point, to: Point) -> String {
    if from > to {
        return String::new();
    }
    term.bounds_to_string(from, to)
}

impl Blocks {
    /// Called while data between `133;A` and `133;B` is processed.
    pub fn observe_data(&mut self, data: &[u8]) {
        if self.in_prompt {
            self.newlines_in_prompt += data.iter().filter(|&&b| b == b'\n').count();
        }
    }

    /// The block whose prompt is on screen and waiting for input.
    pub fn waiting_prompt(&self) -> Option<&Block> {
        self.current.and_then(|id| self.map.get(&id)).filter(|b| b.state == BlockState::Prompt)
    }

    /// `133;A`: a prompt is about to be drawn.
    pub fn prompt_start<T>(&mut self, term: &mut Term<T>) {
        self.active = true;
        let reuse = self.waiting_prompt().map(|b| b.id);
        let id = match reuse {
            Some(id) => {
                // The prompt is being redrawn (Ctrl+L, empty Enter, resize): drop the old tag.
                let cursor = term.grid().cursor.point.line;
                if let Some(line) = find_mark(term, id, cursor, 500) {
                    term.grid_mut()[line][Column(0)].set_hyperlink(None);
                }
                id
            },
            None => {
                self.next_id += 1;
                self.next_id
            },
        };
        self.map.insert(
            id,
            Block {
                id,
                state: BlockState::Prompt,
                prompt_lines: 0,
                prompt_tail: String::new(),
                command_lines: None,
                command: String::new(),
                exit_code: None,
                started: None,
                finished: None,
            },
        );
        self.current = Some(id);
        self.in_prompt = true;
        self.newlines_in_prompt = 0;

        // Keep memory bounded: forget blocks that have long scrolled away.
        if self.map.len() > 2000 {
            let min = id.saturating_sub(1500);
            self.map.retain(|&k, _| k >= min);
        }
    }

    /// `133;B`: prompt drawn, command input starts at the cursor.
    pub fn prompt_end<T>(&mut self, term: &mut Term<T>) {
        self.in_prompt = false;
        let Some(id) = self.current else { return };
        let cursor = term.grid().cursor.point;
        let mark = logical_start(term, cursor.line);
        // Readline redraws (Ctrl+L, resize) re-emit B without A: move the tag instead of duplicating it.
        if let Some(old) = find_mark(term, id, term.grid().bottommost_line(), 1000) {
            term.grid_mut()[old][Column(0)].set_hyperlink(None);
        }
        let link = Hyperlink::new(Some(format!("myterm-block-{id}")), format!("{MARK_PREFIX}{id}"));
        term.grid_mut()[mark][Column(0)].set_hyperlink(Some(link));
        let tail = if cursor.column.0 > 0 {
            line_text(term, Point::new(mark, Column(0)), Point::new(cursor.line, cursor.column - 1))
        } else {
            String::new()
        };
        if let Some(block) = self.map.get_mut(&id) {
            block.prompt_lines = self.newlines_in_prompt;
            block.prompt_tail = tail;
        }
    }

    /// `133;C`: the command was submitted and starts running.
    pub fn command_start<T>(&mut self, term: &Term<T>) {
        let Some(id) = self.current else { return };
        let cursor = term.grid().cursor.point;
        let Some(block) = self.map.get_mut(&id) else { return };
        if block.state != BlockState::Prompt {
            return;
        }
        block.state = BlockState::Running;
        block.started = Some(Instant::now());
        let Some(mark) = find_mark(term, id, cursor.line, 500) else { return };

        let mut lines = 0;
        let mut line = mark;
        while line < cursor.line && lines < 1000 {
            line = logical_end(term, line) + 1i32;
            lines += 1;
        }
        block.command_lines = Some(lines);

        if cursor.line > mark {
            let end = Point::new(cursor.line - 1i32, Column(term.columns() - 1));
            let text = line_text(term, Point::new(mark, Column(0)), end);
            let text = text.strip_prefix(block.prompt_tail.as_str()).unwrap_or(&text);
            block.command = text.trim().to_string();
        }
    }

    /// `133;D;<exit>`: the command finished.
    pub fn command_end(&mut self, exit_code: Option<i32>) -> Option<Block> {
        let id = self.current?;
        let block = self.map.get_mut(&id)?;
        if block.state != BlockState::Running {
            return None;
        }
        block.state = BlockState::Done;
        block.exit_code = exit_code;
        block.finished = Some(Instant::now());
        Some(block.clone())
    }
}

/// Before a resize: if the shell sits at a prompt, blank the prompt area and keep the cursor
/// where readline thinks it is, so readline's redraw after SIGWINCH lands on clean lines
/// instead of on top of re-wrapped ones.
pub fn prepare_resize<T>(term: &mut Term<T>, blocks: &Blocks) {
    let Some(block) = blocks.waiting_prompt() else { return };
    let cursor = term.grid().cursor.point;
    let Some(mark) = find_mark(term, block.id, cursor.line, 200) else { return };
    if mark < Line(0) || mark > cursor.line {
        // Tagged line scrolled into history; leave it alone.
        return;
    }
    let cols = term.columns();
    let bottom = term.grid().bottommost_line();
    let mut line = mark;
    while line <= bottom {
        let row = &mut term.grid_mut()[line];
        for col in 0..cols {
            row[Column(col)] = Cell::default();
        }
        line += 1;
    }
}

/// A block's extent in grid lines, as currently laid out.
#[derive(Debug, Clone)]
pub struct BlockSpan {
    pub id: u32,
    pub prompt_start: Line,
    pub output_start: Option<Line>,
    /// Inclusive last line of the block.
    pub end: Line,
}

/// Find all blocks overlapping the lines `from..=to`.
pub fn spans_in_range<T>(term: &Term<T>, blocks: &Blocks, from: Line, to: Line) -> Vec<BlockSpan> {
    let grid = term.grid();
    let top = grid.topmost_line();
    let bottom = grid.bottommost_line();

    // Tags in the range, plus the nearest one above it and below it.
    let mut marks: Vec<(Line, u32)> = Vec::new();
    let mut line = from;
    let mut scanned = 0;
    while line > top && scanned < 20_000 {
        line -= 1;
        scanned += 1;
        if let Some(id) = block_mark(&grid[line][Column(0)]) {
            marks.push((line, id));
            break;
        }
    }
    let mut line = from.max(top);
    while line <= bottom {
        if let Some(id) = block_mark(&grid[line][Column(0)]) {
            marks.push((line, id));
            if line > to {
                break;
            }
        }
        line += 1;
    }
    marks.sort_by_key(|(line, _)| *line);

    let cursor_line = grid.cursor.point.line;
    let prompt_start = |mark: Line, id: u32| {
        let n = blocks.map.get(&id).map_or(0, |b| b.prompt_lines);
        logical_up(term, mark, n)
    };
    let mut spans = Vec::new();
    for (i, &(mark, id)) in marks.iter().enumerate() {
        let Some(block) = blocks.map.get(&id) else { continue };
        let start = prompt_start(mark, id);
        let output_start = block.command_lines.map(|n| logical_down(term, mark, n));
        let end = match marks.get(i + 1) {
            Some(&(next_mark, next_id)) => Line(prompt_start(next_mark, next_id).0 - 1).max(mark),
            None => cursor_line.max(mark),
        };
        if end < from || start > to {
            continue;
        }
        spans.push(BlockSpan { id, prompt_start: start, output_start, end });
    }
    spans
}

/// Prompt start lines of all blocks, oldest first.
pub fn all_prompt_lines<T>(term: &Term<T>, blocks: &Blocks) -> Vec<Line> {
    let grid = term.grid();
    let mut out = Vec::new();
    let mut line = grid.topmost_line();
    while line <= grid.bottommost_line() {
        if let Some(id) = block_mark(&grid[line][Column(0)]) {
            let n = blocks.map.get(&id).map_or(0, |b| b.prompt_lines);
            out.push(logical_up(term, line, n));
        }
        line += 1;
    }
    out
}

/// Text of a block's output, without trailing blank lines.
pub fn output_text<T>(term: &Term<T>, span: &BlockSpan) -> Option<String> {
    let start = span.output_start?;
    if start > span.end {
        return Some(String::new());
    }
    let text = term.bounds_to_string(Point::new(start, Column(0)), Point::new(span.end, Column(term.columns() - 1)));
    Some(text.trim_end().to_string())
}

/// What a screen row of a pane shows once collapsed blocks are taken into account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowSource {
    Line(Line),
    /// Placeholder for a collapsed block's output.
    Collapsed {
        block: u32,
        hidden: usize,
        line: Line,
    },
    Empty,
}

/// Map the viewport's rows to grid lines, folding collapsed blocks into one row each.
pub fn visible_rows<T>(term: &Term<T>, blocks: &Blocks, alt_screen: bool) -> Vec<RowSource> {
    let rows = term.screen_lines();
    let offset = term.grid().display_offset() as i32;
    let identity = || (0..rows as i32).map(|r| RowSource::Line(Line(r - offset))).collect();
    if alt_screen || blocks.collapsed.is_empty() {
        return identity();
    }

    let bottom = term.grid().bottommost_line();
    let mut ranges: Vec<(Line, Line, u32)> = Vec::new();
    for &id in &blocks.collapsed {
        let Some(mark) = find_mark(term, id, bottom, usize::MAX) else { continue };
        let Some(span) = spans_in_range(term, blocks, mark, mark).into_iter().find(|s| s.id == id) else { continue };
        if let Some(start) = span.output_start {
            if start <= span.end {
                ranges.push((start, span.end, id));
            }
        }
    }
    if ranges.is_empty() {
        return identity();
    }

    let top = term.grid().topmost_line();
    let mut out = Vec::with_capacity(rows);
    let mut line = Line(rows as i32 - 1 - offset);
    while out.len() < rows && line >= top {
        match ranges.iter().find(|(s, e, _)| line >= *s && line <= *e) {
            Some(&(start, end, block)) => {
                let hidden = (end.0 - start.0 + 1) as usize;
                out.push(RowSource::Collapsed { block, hidden, line: start });
                line = start - 1i32;
            },
            None => {
                out.push(RowSource::Line(line));
                line -= 1;
            },
        }
    }
    out.reverse();
    out.resize(rows, RowSource::Empty);
    out
}
