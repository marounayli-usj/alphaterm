//! A pane: one shell process in a PTY, its terminal state, and the reader thread feeding it.

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config as TermConfig, Term};
use alacritty_terminal::vte::ansi::{CursorShape, CursorStyle, Processor, Rgb};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use winit::event_loop::EventLoopProxy;

use crate::blocks::{Block, Blocks};
use crate::config::Theme;
use crate::graphics::{self, Images, KittyAssembler};
use crate::scanner::{Scanner, Segment};

pub type PaneId = u64;

/// Shells alphaterm has integration scripts for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    PowerShell,
    Other,
}

impl ShellKind {
    pub fn of(program: &str) -> ShellKind {
        let name = Path::new(program).file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        match name.as_str() {
            "bash" => ShellKind::Bash,
            "pwsh" | "powershell" => ShellKind::PowerShell,
            _ => ShellKind::Other,
        }
    }
}

#[derive(Debug)]
pub enum UserEvent {
    /// New output was processed for a pane.
    Wakeup(PaneId),
    Term(PaneId, TermEvent),
    Exited(PaneId),
    CwdChanged(PaneId),
    /// A prompt finished drawing and readline is waiting for input.
    PromptShown(PaneId),
    CommandFinished(PaneId, Block),
    Git(PathBuf, Option<crate::git::GitInfo>),
    DirChanged(PathBuf),
    ConfigChanged,
}

type ColorFormatter = Arc<dyn Fn(Rgb) -> String + Sync + Send + 'static>;
type SizeFormatter = Arc<dyn Fn(WindowSize) -> String + Sync + Send + 'static>;

/// Replies to terminal queries. They are queued and written by the reader thread in order,
/// because programs often send several queries followed by a DA1 request as a sentinel.
enum Reply {
    Bytes(Vec<u8>),
    Color(usize, ColorFormatter),
    Size(SizeFormatter),
}

#[derive(Clone)]
pub struct Listener {
    pane: PaneId,
    proxy: EventLoopProxy<UserEvent>,
    replies: Arc<Mutex<Vec<Reply>>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let reply = match event {
            TermEvent::PtyWrite(text) => Reply::Bytes(text.into_bytes()),
            TermEvent::ColorRequest(index, format) => Reply::Color(index, format),
            TermEvent::TextAreaSizeRequest(format) => Reply::Size(format),
            TermEvent::Wakeup | TermEvent::MouseCursorDirty => return,
            other => {
                let _ = self.proxy.send_event(UserEvent::Term(self.pane, other));
                return;
            },
        };
        if let Ok(mut queue) = self.replies.lock() {
            queue.push(reply);
        }
    }
}

/// Terminal state shared between the reader thread and the UI.
pub struct PaneState {
    pub term: Term<Listener>,
    pub blocks: Blocks,
    pub images: Images,
    /// Working directory reported by the shell through OSC 7.
    pub cwd: Option<PathBuf>,
    /// Default colors, for answering color queries.
    pub theme: Theme,
    /// A silent folder change is in flight: when the next prompt starts, erase the previous
    /// one so the new prompt replaces it in place.
    pub replace_prompt: bool,
}

impl PaneState {
    fn default_color(&self, index: usize) -> Rgb {
        let c = match index {
            0..=15 => self.theme.palette[index],
            16..=255 => crate::ui::indexed_color(index as u8, &self.theme),
            257 => self.theme.background,
            258 => self.theme.cursor,
            _ => self.theme.foreground,
        };
        Rgb { r: (c[0] * 255.0).round() as u8, g: (c[1] * 255.0).round() as u8, b: (c[2] * 255.0).round() as u8 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
    pub cell_width: f32,
    pub cell_height: f32,
}

pub struct Pane {
    pub state: Arc<FairMutex<PaneState>>,
    tx: mpsc::Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pub shell_pid: Option<u32>,
    pub size: GridSize,
    pending_wakeup: Arc<AtomicBool>,
    pub kind: ShellKind,
    /// Profile the pane was opened with ("" for the base settings). `None` follows the
    /// window's profile.
    pub profile: Option<String>,
    /// The profile's own colors, when it has a theme.
    pub theme: Option<Theme>,
    /// Font the pane is drawn with, resolved during layout.
    pub font: crate::font::FontSize,
    /// Dropping this wakes the reader thread up and makes it exit. (On Windows, closing the
    /// pseudo console when `master` drops ends the read instead.)
    #[cfg(unix)]
    _shutdown: OwnedFd,
}

pub struct SpawnOptions<'a> {
    pub shell: &'a str,
    /// Extra arguments, from a profile's command.
    pub args: &'a [String],
    /// Integration script matching the shell's kind.
    pub integration: Option<&'a Path>,
    pub cwd: Option<&'a Path>,
    pub scrollback: usize,
    pub cursor_shape: CursorShape,
    pub cursor_blink: bool,
    pub theme: Theme,
}

impl Pane {
    pub fn spawn(id: PaneId, opts: &SpawnOptions<'_>, size: GridSize, proxy: EventLoopProxy<UserEvent>) -> Result<Pane, String> {
        let pty = native_pty_system().openpty(pty_size(&size)).map_err(|e| format!("openpty failed: {e}"))?;

        let mut cmd = CommandBuilder::new(opts.shell);
        let kind = ShellKind::of(opts.shell);
        match (kind, opts.integration) {
            (ShellKind::Bash, Some(rc)) => {
                cmd.arg("--rcfile");
                cmd.arg(rc);
            },
            (ShellKind::PowerShell, Some(script)) => {
                // The profile still loads first; the script then wraps the prompt.
                cmd.args(["-NoLogo", "-NoExit", "-Command", &powershell_load_command(script)]);
            },
            (ShellKind::PowerShell, None) => cmd.arg("-NoLogo"),
            _ => {},
        }
        cmd.args(opts.args);
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
        let cwd = opts.cwd.filter(|p| p.is_dir()).unwrap_or(&home);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("TERM_PROGRAM", "alphaterm");
        cmd.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
        for var in ["KITTY_WINDOW_ID", "KITTY_PID", "KITTY_PUBLIC_KEY", "KITTY_INSTALLATION_DIR", "WINDOWID"] {
            cmd.env_remove(var);
        }

        let mut child = pty.slave.spawn_command(cmd).map_err(|e| format!("failed to start {}: {e}", opts.shell))?;
        drop(pty.slave);
        let shell_pid = child.process_id();
        let killer = child.clone_killer();

        let reader = pty.master.try_clone_reader().map_err(|e| e.to_string())?;
        let mut writer = pty.master.take_writer().map_err(|e| e.to_string())?;

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name(format!("pty-writer-{id}"))
            .spawn(move || {
                while let Ok(bytes) = rx.recv() {
                    if writer.write_all(&bytes).is_err() {
                        break;
                    }
                    let _ = writer.flush();
                }
            })
            .map_err(|e| e.to_string())?;

        // The pane closes when the shell exits, even if a background job keeps the PTY open.
        {
            let proxy = proxy.clone();
            std::thread::Builder::new()
                .name(format!("pty-wait-{id}"))
                .spawn(move || {
                    let _ = child.wait();
                    let _ = proxy.send_event(UserEvent::Exited(id));
                })
                .map_err(|e| e.to_string())?;
        }

        let replies = Arc::new(Mutex::new(Vec::new()));
        let listener = Listener { pane: id, proxy: proxy.clone(), replies: replies.clone() };
        let config = term_config(opts.scrollback, opts.cursor_shape, opts.cursor_blink);
        let term = Term::new(config, &TermSize::new(size.cols, size.rows), listener);
        let state = Arc::new(FairMutex::new(PaneState {
            term,
            blocks: Blocks::default(),
            images: Images::default(),
            cwd: None,
            theme: opts.theme.clone(),
            replace_prompt: false,
        }));

        // A small thread reads raw output; the processing thread parses it.
        let (input_tx, input_rx) = mpsc::sync_channel::<Vec<u8>>(64);
        #[cfg(unix)]
        let shutdown_write = {
            let pty_fd = pty.master.as_raw_fd().ok_or("PTY has no file descriptor")?;
            let (shutdown_read, shutdown_write) = pipe()?;
            std::thread::Builder::new()
                .name(format!("pty-read-{id}"))
                .spawn(move || read_pty(reader, pty_fd, shutdown_read, input_tx))
                .map_err(|e| e.to_string())?;
            shutdown_write
        };
        #[cfg(not(unix))]
        std::thread::Builder::new().name(format!("pty-read-{id}")).spawn(move || read_pty(reader, input_tx)).map_err(|e| e.to_string())?;

        let pending_wakeup = Arc::new(AtomicBool::new(false));
        {
            let ctx = ReaderContext {
                id,
                input: input_rx,
                state: state.clone(),
                proxy: proxy.clone(),
                tx: tx.clone(),
                replies,
                pending_wakeup: pending_wakeup.clone(),
            };
            std::thread::Builder::new()
                .name(format!("pty-parse-{id}"))
                .spawn(move || {
                    let proxy = ctx.proxy.clone();
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| process_loop(ctx)));
                    if result.is_err() {
                        log::error!("Reader thread of pane {id} panicked");
                    }
                    let _ = proxy.send_event(UserEvent::Exited(id));
                })
                .map_err(|e| e.to_string())?;
        }

        Ok(Pane {
            state,
            tx,
            master: pty.master,
            killer,
            shell_pid,
            size,
            pending_wakeup,
            kind,
            profile: None,
            theme: None,
            font: crate::font::DEFAULT_FONT,
            #[cfg(unix)]
            _shutdown: shutdown_write,
        })
    }

    pub fn write(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.tx.send(bytes.into());
    }

    /// Mark the pending wakeup as handled so the reader thread sends the next one.
    pub fn take_wakeup(&self) {
        self.pending_wakeup.store(false, Ordering::Release);
    }

    pub fn resize(&mut self, size: GridSize) {
        if size == self.size {
            return;
        }
        let width_changed = size.cols != self.size.cols;
        self.size = size;
        {
            let mut guard = self.state.lock();
            let st = &mut *guard;
            if width_changed {
                crate::blocks::prepare_resize(&mut st.term, &st.blocks);
            }
            st.term.resize(TermSize::new(size.cols, size.rows));
        }
        let _ = self.master.resize(pty_size(&size));
    }

    /// The shell's working directory: OSC 7 if reported, else (Linux) `/proc/<pid>/cwd`.
    pub fn cwd(&self) -> Option<PathBuf> {
        if let Some(cwd) = self.state.lock().cwd.clone() {
            return Some(cwd);
        }
        #[cfg(target_os = "linux")]
        if let Some(pid) = self.shell_pid {
            return std::fs::read_link(format!("/proc/{pid}/cwd")).ok();
        }
        None
    }

    /// Pid of the foreground process group leader of the PTY.
    #[cfg(unix)]
    fn foreground_pid(&self) -> Option<i32> {
        self.master.process_group_leader()
    }

    /// True when the shell itself is in the foreground (no command running).
    pub fn shell_is_idle(&self) -> bool {
        #[cfg(unix)]
        if let (Some(fg), Some(shell)) = (self.foreground_pid(), self.shell_pid) {
            return fg as u32 == shell;
        }
        // Without process groups (Windows), rely on the shell integration's prompt marks.
        let st = self.state.lock();
        !st.blocks.active || st.blocks.waiting_prompt().is_some()
    }

    /// Name of the program running in the foreground, if it is not the shell.
    pub fn foreground_program(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            let fg = self.foreground_pid()?;
            if Some(fg as u32) == self.shell_pid {
                return None;
            }
            let comm = std::fs::read_to_string(format!("/proc/{fg}/comm")).ok()?;
            Some(comm.trim().to_string())
        }
        #[cfg(not(target_os = "linux"))]
        {
            // The first word of the command the shell integration saw start.
            let st = self.state.lock();
            let block = st.blocks.current.and_then(|id| st.blocks.map.get(&id))?;
            if block.state != crate::blocks::BlockState::Running {
                return None;
            }
            let word = block.command.split_whitespace().next()?;
            let name = Path::new(word.trim_matches(['&', '.', ' ', '\'', '"'])).file_stem()?;
            Some(name.to_string_lossy().into_owned())
        }
    }
}

/// The PowerShell command that loads the integration script. The file is read as text and run
/// as a script block: Windows' default execution policy refuses to run `.ps1` files, and it
/// does not apply to code that is not a script file.
fn powershell_load_command(script: &Path) -> String {
    let quoted = script.to_string_lossy().replace('\'', "''");
    format!(". ([scriptblock]::Create((Get-Content -Raw -Encoding UTF8 -LiteralPath '{quoted}')))")
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.killer.kill();
    }
}

/// Split a command line into words, honoring single and double quotes and backslash escapes.
pub fn split_command(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') if matches!(chars.peek(), Some('"' | '\\')) => word.push(chars.next().unwrap()),
            (Some(_), c) => word.push(c),
            (None, '\'' | '"') => {
                quote = Some(c);
                in_word = true;
            },
            // Backslashes are path separators on Windows, so only treat them as escapes elsewhere.
            (None, '\\') if !cfg!(windows) => {
                if let Some(next) = chars.next() {
                    word.push(next);
                }
                in_word = true;
            },
            (None, c) if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            },
            (None, c) => {
                word.push(c);
                in_word = true;
            },
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

pub fn term_config(scrollback: usize, shape: CursorShape, blink: bool) -> TermConfig {
    TermConfig { scrolling_history: scrollback, default_cursor_style: CursorStyle { shape, blinking: blink }, ..TermConfig::default() }
}

fn pty_size(size: &GridSize) -> PtySize {
    PtySize {
        rows: size.rows as u16,
        cols: size.cols as u16,
        pixel_width: (size.cols as f32 * size.cell_width) as u16,
        pixel_height: (size.rows as f32 * size.cell_height) as u16,
    }
}

#[cfg(unix)]
fn pipe() -> Result<(OwnedFd, OwnedFd), String> {
    let mut fds = [0; 2];
    // SAFETY: `fds` is a valid two-element array for pipe2 to fill.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return Err(format!("pipe failed: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: pipe2 succeeded, so both descriptors are open and owned by us.
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

struct ReaderContext {
    id: PaneId,
    input: mpsc::Receiver<Vec<u8>>,
    state: Arc<FairMutex<PaneState>>,
    proxy: EventLoopProxy<UserEvent>,
    tx: mpsc::Sender<Vec<u8>>,
    replies: Arc<Mutex<Vec<Reply>>>,
    pending_wakeup: Arc<AtomicBool>,
}

/// Segments of one read, copied out of the scanner so the lock can be dropped mid-way.
enum Owned {
    Data(std::ops::Range<usize>),
    Osc(Vec<u8>),
    Kitty(Vec<u8>),
}

/// Read raw PTY output and hand it to the processing thread. Returns on EOF or shutdown.
#[cfg(unix)]
fn read_pty(mut reader: Box<dyn Read + Send>, pty_fd: i32, shutdown: OwnedFd, tx: mpsc::SyncSender<Vec<u8>>) {
    let mut buf = vec![0u8; 64 * 1024];
    let mut fds = [
        libc::pollfd { fd: pty_fd, events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: shutdown.as_raw_fd(), events: libc::POLLIN, revents: 0 },
    ];
    loop {
        // SAFETY: `fds` holds two valid pollfd entries for the duration of the call.
        let ret = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        if ret < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return;
        }
        if fds[1].revents != 0 {
            return;
        }
        match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if tx.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {},
            Err(_) => return,
        }
    }
}

/// Read raw PTY output and hand it to the processing thread. Returns on EOF.
#[cfg(not(unix))]
fn read_pty(mut reader: Box<dyn Read + Send>, tx: mpsc::SyncSender<Vec<u8>>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if tx.send(buf[..n].to_vec()).is_err() {
                    return;
                }
            },
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {},
            Err(_) => return,
        }
    }
}

fn process_loop(ctx: ReaderContext) {
    let id = ctx.id;
    let mut processor: Processor = Processor::new();
    let mut scanner = Scanner::new();
    let mut kitty = KittyAssembler::default();
    let mut arena: Vec<u8> = Vec::with_capacity(64 * 1024);
    let mut segments: Vec<Owned> = Vec::new();

    let wake = |ctx: &ReaderContext| {
        if !ctx.pending_wakeup.swap(true, Ordering::AcqRel) {
            let _ = ctx.proxy.send_event(UserEvent::Wakeup(id));
        }
    };

    loop {
        // A synchronized update (DEC 2026) must be flushed when it times out without an end mark.
        let chunk = match processor.sync_timeout().sync_timeout() {
            Some(deadline) => match ctx.input.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(chunk) => chunk,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    processor.stop_sync(&mut ctx.state.lock().term);
                    wake(&ctx);
                    continue;
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
            None => match ctx.input.recv() {
                Ok(chunk) => chunk,
                Err(_) => return,
            },
        };
        let n = chunk.len();
        let buf = chunk;

        arena.clear();
        segments.clear();
        scanner.feed(&buf, |segment| match segment {
            Segment::Data(data) => {
                let start = arena.len();
                arena.extend_from_slice(data);
                match segments.last_mut() {
                    Some(Owned::Data(range)) if range.end == start => range.end = arena.len(),
                    _ => segments.push(Owned::Data(start..arena.len())),
                }
            },
            Segment::Osc(payload) => segments.push(Owned::Osc(payload)),
            Segment::KittyGraphics(payload) => segments.push(Owned::Kitty(payload)),
        });

        let mut events = Vec::new();
        let mut guard = ctx.state.lock();
        for segment in segments.drain(..) {
            match segment {
                Owned::Data(range) => {
                    let data = &arena[range];
                    guard.blocks.observe_data(data);
                    processor.advance(&mut guard.term, data);
                },
                Owned::Osc(payload) => {
                    // Marks refer to the cursor position, so buffered sync output must land first.
                    if processor.sync_timeout().sync_timeout().is_some() {
                        processor.stop_sync(&mut guard.term);
                    }
                    if let Some(file) = payload.strip_prefix(b"1337;File=") {
                        // Decoding can be slow; don't block the UI meanwhile.
                        drop(guard);
                        let prepared = graphics::prepare_iterm(&String::from_utf8_lossy(file));
                        guard = ctx.state.lock();
                        if let Some(prepared) = prepared {
                            graphics::apply(&mut guard, &mut processor, prepared, &ctx.tx);
                        }
                    } else {
                        handle_osc(&mut guard, &mut processor, &payload, &mut events);
                    }
                },
                Owned::Kitty(payload) => {
                    if processor.sync_timeout().sync_timeout().is_some() {
                        processor.stop_sync(&mut guard.term);
                    }
                    let Some((cmd, data)) = kitty.receive(&payload) else { continue };
                    let prepared = if cmd.is_expensive() {
                        drop(guard);
                        let prepared = graphics::prepare_kitty(cmd, &data);
                        guard = ctx.state.lock();
                        prepared
                    } else {
                        graphics::prepare_kitty(cmd, &data)
                    };
                    graphics::apply(&mut guard, &mut processor, prepared, &ctx.tx);
                },
            }
            send_replies(&guard, &ctx.replies, &ctx.tx);
        }
        drop(guard);

        for event in events {
            let _ = ctx.proxy.send_event(match event {
                OscEvent::Cwd => UserEvent::CwdChanged(id),
                OscEvent::PromptShown => UserEvent::PromptShown(id),
                OscEvent::Finished(block) => UserEvent::CommandFinished(id, block),
            });
        }
        if processor.sync_bytes_count() < n {
            wake(&ctx);
        }
    }
}

fn send_replies(st: &PaneState, replies: &Mutex<Vec<Reply>>, tx: &mpsc::Sender<Vec<u8>>) {
    let queued = match replies.lock() {
        Ok(mut queue) if !queue.is_empty() => std::mem::take(&mut *queue),
        _ => return,
    };
    for reply in queued {
        let bytes = match reply {
            Reply::Bytes(bytes) => bytes,
            Reply::Color(index, format) => {
                let color = st.term.colors()[index].unwrap_or_else(|| st.default_color(index));
                format(color).into_bytes()
            },
            Reply::Size(format) => format(WindowSize {
                num_lines: st.term.screen_lines() as u16,
                num_cols: st.term.columns() as u16,
                cell_width: st.images.cell_width as u16,
                cell_height: st.images.cell_height as u16,
            })
            .into_bytes(),
        };
        let _ = tx.send(bytes);
    }
}

enum OscEvent {
    Cwd,
    PromptShown,
    Finished(Block),
}

fn handle_osc(st: &mut PaneState, processor: &mut Processor, payload: &[u8], events: &mut Vec<OscEvent>) {
    let text = String::from_utf8_lossy(payload);
    let mut parts = text.splitn(2, ';');
    let command = parts.next().unwrap_or("");
    let rest = parts.next().unwrap_or("");
    match command {
        "133" => {
            let mut fields = rest.split(';');
            match fields.next() {
                Some(kind) if kind.starts_with('A') => {
                    let column = st.term.grid().cursor.point.column.0;
                    processor.advance(&mut st.term, prompt_line_start(column, fields));
                    // If the click came in between commands, there is no prompt to replace yet; the
                    // flag then waits for the prompt that follows the queued Enter.
                    if st.replace_prompt && st.blocks.waiting_prompt().is_some() {
                        st.replace_prompt = false;
                        erase_previous_prompt(st, processor);
                    }
                    st.blocks.prompt_start(&mut st.term);
                },
                Some(kind) if kind.starts_with('B') => {
                    st.blocks.prompt_end(&mut st.term);
                    events.push(OscEvent::PromptShown);
                },
                Some(kind) if kind.starts_with('C') => st.blocks.command_start(&st.term),
                Some(kind) if kind.starts_with('D') => {
                    let code = fields.next().and_then(|c| c.trim().parse().ok());
                    if let Some(block) = st.blocks.command_end(code) {
                        events.push(OscEvent::Finished(block));
                    }
                },
                _ => {},
            }
        },
        "7" | "9" => {
            // OSC 7 is `file://host/path`; ConEmu's OSC 9;9 (passed through by Windows' ConPTY) is
            // `9;"C:\path"`. Other OSC 9 messages are notifications and are ignored.
            let path = match command {
                "7" => parse_file_url(rest),
                _ => rest.strip_prefix("9;").map(|p| PathBuf::from(p.trim_matches('"'))),
            };
            if let Some(path) = path.filter(|p| !p.as_os_str().is_empty())
                && st.cwd.as_deref() != Some(path.as_path())
            {
                st.cwd = Some(path);
                events.push(OscEvent::Cwd);
            }
        },
        _ => {},
    }
}

/// What to print before a prompt, given the cursor's column and the options of its `133;A` mark.
///
/// Prompts start on a fresh line even if the last output had no newline. PowerShell redraws one in
/// place (`inplace=1`) after blanking its line with spaces, and ConPTY can pass the mark on while
/// the cursor is still at the end of those, so then only return to the start of the line.
fn prompt_line_start<'a>(column: usize, mut options: impl Iterator<Item = &'a str>) -> &'static [u8] {
    if column == 0 {
        b""
    } else if options.any(|o| o == "inplace=1") {
        b"\r"
    } else {
        b"\r\n"
    }
}

/// Move the cursor back to where the waiting prompt started and clear from there down, so the
/// prompt about to be drawn takes its place.
fn erase_previous_prompt(st: &mut PaneState, processor: &mut Processor) {
    let Some(block) = st.blocks.waiting_prompt() else { return };
    let cursor = st.term.grid().cursor.point.line;
    let Some(mark) = crate::blocks::find_mark(&st.term, block.id, cursor, 200) else { return };
    let start = crate::blocks::logical_up(&st.term, mark, block.prompt_lines);
    // Only lines still on screen can be cleared; leave anything in scrollback alone.
    if start.0 >= 0 && start < cursor {
        let seq = format!("\x1b[{};1H\x1b[J", start.0 + 1);
        processor.advance(&mut st.term, seq.as_bytes());
    }
}

/// Parse `file://host/path` with percent-encoding.
fn parse_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let bytes = &rest.as_bytes()[rest.find('/')?..];
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
            if let Some(v) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(std::ffi::OsString::from_vec(out)))
    }
    #[cfg(not(unix))]
    {
        // `file:///C:/Users/me` carries the path as `/C:/Users/me`.
        let path = String::from_utf8_lossy(&out).into_owned();
        let bytes = path.as_bytes();
        let drive = bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':';
        Some(PathBuf::from(if drive { &path[1..] } else { &path }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_commands() {
        assert_eq!(split_command("ssh  my-box -p 2222"), ["ssh", "my-box", "-p", "2222"]);
        assert_eq!(split_command(r#"bash -c "echo 'hi there'""#), ["bash", "-c", "echo 'hi there'"]);
        assert_eq!(split_command("pwsh -NoLogo ''"), ["pwsh", "-NoLogo", ""]);
        assert!(split_command("   ").is_empty());
    }

    #[test]
    fn powershell_loads_the_integration_as_text() {
        let cmd = powershell_load_command(Path::new(r"C:\Users\it's me\alphaterm\powershell-integration.ps1"));
        assert_eq!(
            cmd,
            r". ([scriptblock]::Create((Get-Content -Raw -Encoding UTF8 -LiteralPath 'C:\Users\it''s me\alphaterm\powershell-integration.ps1')))"
        );
    }

    #[test]
    fn prompts_start_on_their_own_line() {
        assert_eq!(prompt_line_start(0, "".split(';')), b"");
        assert_eq!(prompt_line_start(7, "".split(';')), b"\r\n");
        assert_eq!(prompt_line_start(7, "aid=1;inplace=1".split(';')), b"\r");
    }

    #[test]
    fn file_urls() {
        assert_eq!(parse_file_url("file://host/home/a%20b"), Some(PathBuf::from("/home/a b")));
        assert_eq!(parse_file_url("file:///tmp"), Some(PathBuf::from("/tmp")));
        assert_eq!(parse_file_url("file://host/x%2"), Some(PathBuf::from("/x%2")));
        // Multi-byte characters right after '%' must not panic.
        assert_eq!(parse_file_url("file://h/%aé"), Some(PathBuf::from("/%aé")));
    }
}
