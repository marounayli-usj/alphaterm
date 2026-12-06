//! Inline images: the kitty graphics protocol and iTerm2's `OSC 1337 File=`.
//!
//! An image placement occupies a rectangle of cells. Each of those cells gets an invisible
//! hyperlink `myterm:img:<placement>:<row>:<col>`, so the image scrolls, reflows and gets
//! cleared together with the text around it.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Hyperlink};
use alacritty_terminal::vte::ansi::Processor;
use base64::Engine;

use crate::pane::PaneState;

const IMG_PREFIX: &str = "myterm:img:";
/// Upper bound for decoded image memory per pane.
const MEMORY_BUDGET: usize = 256 * 1024 * 1024;

static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(1);

pub struct ImageData {
    /// Globally unique id, also used as the GPU texture key.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
pub struct Placement {
    pub image: u64,
    /// Size the image is drawn at, in pixels.
    pub width: f32,
    pub height: f32,
}

pub struct Images {
    pub data: HashMap<u64, Arc<ImageData>>,
    pub placements: HashMap<u64, Placement>,
    kitty_ids: HashMap<u32, u64>,
    kitty_numbers: HashMap<u32, u32>,
    next_kitty_id: u32,
    next_placement: u64,
    /// Insertion order, for evicting old images.
    order: Vec<u64>,
    memory: usize,
    pub cell_width: f32,
    pub cell_height: f32,
}

impl Default for Images {
    fn default() -> Self {
        Images {
            data: HashMap::new(),
            placements: HashMap::new(),
            kitty_ids: HashMap::new(),
            kitty_numbers: HashMap::new(),
            next_kitty_id: 1 << 24,
            next_placement: 1,
            order: Vec::new(),
            memory: 0,
            cell_width: 8.0,
            cell_height: 16.0,
        }
    }
}

impl Images {
    fn insert(&mut self, width: u32, height: u32, rgba: Vec<u8>) -> u64 {
        let id = NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed);
        self.memory += rgba.len();
        self.data.insert(id, Arc::new(ImageData { id, width, height, rgba }));
        self.order.push(id);
        while self.memory > MEMORY_BUDGET && self.order.len() > 1 {
            let old = self.order.remove(0);
            if let Some(img) = self.data.remove(&old) {
                self.memory -= img.rgba.len();
            }
            self.placements.retain(|_, p| p.image != old);
            self.kitty_ids.retain(|_, v| *v != old);
        }
        id
    }
}

/// Decode an image-cell tag: `(placement, row, col)`.
pub fn image_cell(cell: &Cell) -> Option<(u64, u32, u32)> {
    cell.extra.as_ref()?;
    let link = cell.hyperlink()?;
    let rest = link.uri().strip_prefix(IMG_PREFIX)?;
    let mut parts = rest.split(':');
    let placement = parts.next()?.parse().ok()?;
    let row = parts.next()?.parse().ok()?;
    let col = parts.next()?.parse().ok()?;
    Some((placement, row, col))
}

/// Reserve cells for an image at the cursor and tag them.
fn place(st: &mut PaneState, processor: &mut Processor, image: u64, cols: Option<u32>, rows: Option<u32>, move_cursor: bool) {
    let Some(data) = st.images.data.get(&image).cloned() else { return };
    let (cw, ch) = (st.images.cell_width, st.images.cell_height);
    let (iw, ih) = (data.width.max(1) as f32, data.height.max(1) as f32);
    let (mut w, mut h) = match (cols, rows) {
        (Some(c), Some(r)) => (c as f32 * cw, r as f32 * ch),
        (Some(c), None) => (c as f32 * cw, c as f32 * cw * ih / iw),
        (None, Some(r)) => (r as f32 * ch * iw / ih, r as f32 * ch),
        (None, None) => (iw, ih),
    };

    let cursor = st.term.grid().cursor.point;
    let start_col = cursor.column.0;
    let available = (st.term.columns() - start_col) as f32 * cw;
    if w > available && w > 0.0 {
        let scale = available / w;
        w *= scale;
        h *= scale;
    }
    let ncols = ((w / cw).ceil() as usize).clamp(1, st.term.columns() - start_col);
    let nrows = ((h / ch).ceil() as usize).clamp(1, 2000);

    let pid = st.images.next_placement;
    st.images.next_placement += 1;
    st.images.placements.insert(pid, Placement { image, width: w, height: h });

    for r in 0..nrows {
        if r > 0 {
            // IND: move down one line, scrolling at the bottom, keeping the column.
            processor.advance(&mut st.term, b"\x1bD");
        }
        let line = st.term.grid().cursor.point.line;
        for c in 0..ncols {
            let cell = &mut st.term.grid_mut()[line][Column(start_col + c)];
            cell.c = ' ';
            let link = Hyperlink::new(Some(format!("img{pid}")), format!("{IMG_PREFIX}{pid}:{r}:{c}"));
            cell.set_hyperlink(Some(link));
        }
    }

    let seq = if move_cursor {
        format!("\x1b[{}G", (start_col + ncols + 1).min(st.term.columns()))
    } else if nrows > 1 {
        format!("\x1b[{}A\x1b[{}G", nrows - 1, start_col + 1)
    } else {
        format!("\x1b[{}G", start_col + 1)
    };
    processor.advance(&mut st.term, seq.as_bytes());
}

/// Remove image tags from the visible screen, for all placements or those of one image.
fn clear_visible(st: &mut PaneState, image: Option<u64>) {
    let lines = st.term.screen_lines() as i32;
    let cols = st.term.columns();
    for line in 0..lines {
        for col in 0..cols {
            let cell = &mut st.term.grid_mut()[Line(line)][Column(col)];
            if let Some((pid, _, _)) = image_cell(cell) {
                let matches = match image {
                    None => true,
                    Some(img) => st.images.placements.get(&pid).is_some_and(|p| p.image == img),
                };
                if matches {
                    cell.set_hyperlink(None);
                }
            }
        }
    }
}

// ------------------------------------------------------------------------------------ kitty

#[derive(Clone, Default, Debug)]
pub struct KittyCommand {
    action: u8,
    format: u32,
    medium: u8,
    width: u32,
    height: u32,
    compressed: bool,
    more: bool,
    id: u32,
    number: u32,
    cols: u32,
    rows: u32,
    quiet: u32,
    no_move: bool,
    delete: u8,
}

fn parse_kitty(control: &str) -> KittyCommand {
    let mut cmd = KittyCommand { action: b't', format: 32, medium: b'd', ..Default::default() };
    for pair in control.split(',') {
        let Some((key, value)) = pair.split_once('=') else { continue };
        let num = || value.parse::<u32>().unwrap_or(0);
        let ch = || value.bytes().next().unwrap_or(0);
        match key {
            "a" => cmd.action = ch(),
            "f" => cmd.format = num(),
            "t" => cmd.medium = ch(),
            "s" => cmd.width = num(),
            "v" => cmd.height = num(),
            "o" => cmd.compressed = value == "z",
            "m" => cmd.more = value == "1",
            "i" => cmd.id = num(),
            "I" => cmd.number = num(),
            "c" => cmd.cols = num(),
            "r" => cmd.rows = num(),
            "q" => cmd.quiet = num(),
            "C" => cmd.no_move = value == "1",
            "d" => cmd.delete = ch(),
            _ => {},
        }
    }
    cmd
}

/// Joins chunked (`m=1`) kitty transmissions. Lives on the reader thread.
#[derive(Default)]
pub struct KittyAssembler {
    pending: Option<(KittyCommand, Vec<u8>)>,
}

impl KittyAssembler {
    /// Feed one `APC G` payload; returns a complete command once the last chunk arrived.
    pub fn receive(&mut self, payload: &[u8]) -> Option<(KittyCommand, Vec<u8>)> {
        let text = &payload[1..];
        let (control, data) = match text.iter().position(|&b| b == b';') {
            Some(p) => (&text[..p], &text[p + 1..]),
            None => (text, &[][..]),
        };
        let chunk = parse_kitty(&String::from_utf8_lossy(control));
        // Continuation chunks only carry `m` (and maybe `q`); the first chunk has the real keys.
        match self.pending.take() {
            Some((first, mut buf)) => {
                if buf.len() < MAX_ENCODED {
                    buf.extend_from_slice(data);
                }
                if chunk.more {
                    self.pending = Some((first, buf));
                    None
                } else {
                    Some((first, buf))
                }
            },
            None if chunk.more => {
                self.pending = Some((chunk, data.to_vec()));
                None
            },
            None => Some((chunk, data.to_vec())),
        }
    }
}

/// Decoded pixels: width, height, RGBA.
type Decoded = (u32, u32, Vec<u8>);

/// An image command whose file I/O and decoding already happened (outside the pane lock).
pub enum Prepared {
    Kitty { cmd: KittyCommand, decoded: Option<Result<Decoded, String>> },
    Iterm { width: Option<String>, height: Option<String>, decoded: Decoded },
}

impl KittyCommand {
    /// Whether preparing this command reads files or decodes image data.
    pub fn is_expensive(&self) -> bool {
        matches!(self.action, b't' | b'T' | b'q')
    }
}

pub fn prepare_kitty(cmd: KittyCommand, data: &[u8]) -> Prepared {
    let decoded = cmd.is_expensive().then(|| decode_kitty(&cmd, data));
    Prepared::Kitty { cmd, decoded }
}

/// `OSC 1337 ; File=[args]:<base64>`.
pub fn prepare_iterm(file: &str) -> Option<Prepared> {
    let (args, data) = file.split_once(':')?;
    let mut inline = false;
    let mut width = None;
    let mut height = None;
    for arg in args.split(';') {
        let Some((key, value)) = arg.split_once('=') else { continue };
        match key {
            "inline" => inline = value == "1",
            "width" => width = Some(value.to_string()),
            "height" => height = Some(value.to_string()),
            _ => {},
        }
    }
    if !inline {
        return None;
    }
    let engine = base64::engine::general_purpose::STANDARD;
    let bytes = engine.decode(strip_whitespace(data.as_bytes())).ok()?;
    let decoded = decode_file(&bytes).ok()?;
    Some(Prepared::Iterm { width, height, decoded })
}

/// Store and place a prepared image. Called with the pane lock held.
pub fn apply(st: &mut PaneState, processor: &mut Processor, prepared: Prepared, tx: &mpsc::Sender<Vec<u8>>) {
    match prepared {
        Prepared::Kitty { cmd, decoded } => apply_kitty(st, processor, cmd, decoded, tx),
        Prepared::Iterm { width, height, decoded: (w, h, rgba) } => {
            let image = st.images.insert(w, h, rgba);
            let (cw, ch) = (st.images.cell_width, st.images.cell_height);
            let term_cols = st.term.columns() as f32;
            let term_rows = st.term.screen_lines() as f32;
            let to_cells = |spec: &Option<String>, cell: f32, total: f32| -> Option<u32> {
                let spec = spec.as_deref()?;
                if spec == "auto" {
                    None
                } else if let Some(px) = spec.strip_suffix("px") {
                    px.parse::<f32>().ok().map(|v| (v / cell).ceil() as u32)
                } else if let Some(pct) = spec.strip_suffix('%') {
                    pct.parse::<f32>().ok().map(|v| (v / 100.0 * total).ceil() as u32)
                } else {
                    spec.parse::<u32>().ok()
                }
            };
            let cols = to_cells(&width, cw, term_cols).filter(|&c| c > 0);
            let rows = to_cells(&height, ch, term_rows).filter(|&r| r > 0);
            place(st, processor, image, cols, rows, true);
            // iTerm2 leaves the cursor on the line after the image.
            processor.advance(&mut st.term, b"\r\n");
        },
    }
}

fn respond(tx: &mpsc::Sender<Vec<u8>>, cmd: &KittyCommand, result: &Result<(), String>) {
    if cmd.id == 0 && cmd.number == 0 {
        return;
    }
    let message = match result {
        Ok(()) if cmd.quiet >= 1 => return,
        Err(_) if cmd.quiet >= 2 => return,
        Ok(()) => "OK".to_string(),
        Err(e) => e.clone(),
    };
    let mut keys = format!("i={}", cmd.id);
    if cmd.number != 0 {
        keys.push_str(&format!(",I={}", cmd.number));
    }
    let _ = tx.send(format!("\x1b_G{keys};{message}\x1b\\").into_bytes());
}

fn apply_kitty(
    st: &mut PaneState,
    processor: &mut Processor,
    mut cmd: KittyCommand,
    decoded: Option<Result<Decoded, String>>,
    tx: &mpsc::Sender<Vec<u8>>,
) {
    match cmd.action {
        b't' | b'T' | b'q' => match decoded {
            Some(Ok((w, h, rgba))) if cmd.action != b'q' => {
                let image = st.images.insert(w, h, rgba);
                if cmd.id == 0 && cmd.number != 0 {
                    st.images.next_kitty_id += 1;
                    cmd.id = st.images.next_kitty_id;
                    st.images.kitty_numbers.insert(cmd.number, cmd.id);
                }
                if cmd.id != 0 {
                    st.images.kitty_ids.insert(cmd.id, image);
                }
                if cmd.action == b'T' {
                    place(st, processor, image, nonzero(cmd.cols), nonzero(cmd.rows), !cmd.no_move);
                }
                respond(tx, &cmd, &Ok(()));
            },
            Some(Ok(_)) => respond(tx, &cmd, &Ok(())),
            Some(Err(e)) => respond(tx, &cmd, &Err(e)),
            None => {},
        },
        b'p' => {
            let id = if cmd.id != 0 { cmd.id } else { st.images.kitty_numbers.get(&cmd.number).copied().unwrap_or(0) };
            match st.images.kitty_ids.get(&id).copied() {
                Some(image) => {
                    place(st, processor, image, nonzero(cmd.cols), nonzero(cmd.rows), !cmd.no_move);
                    respond(tx, &cmd, &Ok(()));
                },
                None => respond(tx, &cmd, &Err("ENOENT:image not found".into())),
            }
        },
        b'd' => match cmd.delete {
            b'i' | b'I' => {
                if let Some(image) = st.images.kitty_ids.get(&cmd.id).copied() {
                    clear_visible(st, Some(image));
                }
            },
            // `d=a` (the default) and everything else: clear all visible placements.
            _ => clear_visible(st, None),
        },
        _ => {},
    }
}

fn nonzero(v: u32) -> Option<u32> {
    (v != 0).then_some(v)
}

/// Largest accepted image file or base64 payload.
const MAX_ENCODED: usize = 64 * 1024 * 1024;
/// Largest accepted decoded size, before downscaling.
const MAX_SIDE: u32 = 16_384;
/// Images are downscaled to fit within this, which every GPU we target can hold as a texture.
const MAX_TEXTURE_SIDE: u32 = 8192;

/// The file to delete after reading a `t=t` (temporary file) image, if any. As in kitty, only a
/// file whose name contains `tty-graphics-protocol`, directly inside a temporary folder, may be
/// deleted. The folder is resolved first, so `..` and symlinked folders cannot point the deletion
/// elsewhere (`/tmp/tty-graphics-protocol/../../home/me/notes` is refused). A symlinked file is
/// unlinked, never its target.
fn deletable_temp_file(path: &Path) -> Option<PathBuf> {
    let name = path.file_name()?;
    if !name.to_string_lossy().contains("tty-graphics-protocol") {
        return None;
    }
    let parent = path.parent()?.canonicalize().ok()?;
    let temp_dirs = [PathBuf::from("/tmp"), PathBuf::from("/dev/shm"), std::env::temp_dir()];
    temp_dirs.iter().filter_map(|d| d.canonicalize().ok()).any(|d| d == parent).then(|| parent.join(name))
}

/// Read an image the program pointed us at with `t=f` or `t=t`.
fn read_image_file(path: &str) -> Result<Vec<u8>, String> {
    if !std::path::Path::new(path).is_absolute() || ["/dev/", "/proc/", "/sys/"].iter().any(|p| path.starts_with(p)) {
        return Err("EINVAL:path not allowed".into());
    }
    // `metadata` follows symlinks, so a link to a device or FIFO is rejected too.
    let meta = std::fs::metadata(path).map_err(|e| format!("EBADF:{e}"))?;
    if !meta.is_file() {
        return Err("EINVAL:not a regular file".into());
    }
    if meta.len() as usize > MAX_ENCODED {
        return Err("EFBIG:file too large".into());
    }
    std::fs::read(path).map_err(|e| format!("EBADF:{e}"))
}

fn decode_kitty(cmd: &KittyCommand, data: &[u8]) -> Result<Decoded, String> {
    let engine = base64::engine::general_purpose::STANDARD;
    let decoded = engine.decode(strip_whitespace(data)).map_err(|_| "EINVAL:bad base64".to_string())?;
    let mut bytes = match cmd.medium {
        b'd' => decoded,
        b'f' | b't' => {
            let path = String::from_utf8(decoded).map_err(|_| "EINVAL:bad path".to_string())?;
            let bytes = read_image_file(&path)?;
            if cmd.medium == b't'
                && let Some(temp_file) = deletable_temp_file(Path::new(&path))
            {
                let _ = std::fs::remove_file(temp_file);
            }
            bytes
        },
        _ => return Err("EINVAL:unsupported transmission medium".into()),
    };
    if cmd.compressed {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&bytes[..])
            .take(4 * MAX_ENCODED as u64)
            .read_to_end(&mut out)
            .map_err(|_| "EINVAL:bad zlib data".to_string())?;
        bytes = out;
    }
    match cmd.format {
        100 => decode_file(&bytes),
        24 | 32 => {
            let (w, h) = (cmd.width, cmd.height);
            if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
                return Err("EINVAL:bad image dimensions".into());
            }
            let bpp = if cmd.format == 24 { 3 } else { 4 };
            let pixels = (w as usize) * (h as usize);
            let needed = pixels.checked_mul(bpp).ok_or("EINVAL:image too large")?;
            if bytes.len() < needed {
                return Err("EINVAL:not enough image data".into());
            }
            let rgba = if bpp == 4 {
                bytes[..needed].to_vec()
            } else {
                bytes[..needed].as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect()
            };
            Ok(fit_texture(w, h, rgba))
        },
        _ => Err("EINVAL:unsupported format".into()),
    }
}

fn strip_whitespace(data: &[u8]) -> Vec<u8> {
    data.iter().copied().filter(|b| !b.is_ascii_whitespace()).collect()
}

fn decode_file(bytes: &[u8]) -> Result<Decoded, String> {
    let img = image::load_from_memory(bytes).map_err(|e| format!("EINVAL:{e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    if w == 0 || h == 0 {
        return Err("EINVAL:empty image".into());
    }
    Ok(fit_texture(w, h, rgba.into_raw()))
}

/// Downscale images that would not fit in a GPU texture.
fn fit_texture(w: u32, h: u32, rgba: Vec<u8>) -> Decoded {
    if w <= MAX_TEXTURE_SIDE && h <= MAX_TEXTURE_SIDE {
        return (w, h, rgba);
    }
    let scale = MAX_TEXTURE_SIDE as f64 / w.max(h) as f64;
    let (nw, nh) = (((w as f64 * scale) as u32).max(1), ((h as f64 * scale) as u32).max(1));
    match image::RgbaImage::from_raw(w, h, rgba) {
        Some(img) => {
            let small = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle);
            (nw, nh, small.into_raw())
        },
        None => (1, 1, vec![0, 0, 0, 0]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deletes_only_marked_files_directly_in_a_temp_folder() {
        let tmp = std::env::temp_dir();
        let marked = tmp.join(format!("alphaterm-{}-tty-graphics-protocol.png", std::process::id()));
        assert_eq!(deletable_temp_file(&marked), Some(tmp.canonicalize().unwrap().join(marked.file_name().unwrap())));

        // Unmarked files, and `..` that walks out of the temp folder, are refused.
        assert_eq!(deletable_temp_file(&tmp.join("notes.txt")), None);
        assert_eq!(deletable_temp_file(Path::new("/tmp/tty-graphics-protocol/../../home/me/notes")), None);

        // A marked file in a subfolder (here reached through `..` from the temp folder) is refused.
        let sub = tmp.join(format!("alphaterm-test-{}", std::process::id()));
        std::fs::create_dir_all(&sub).unwrap();
        let nested = sub.join("tty-graphics-protocol.png");
        assert_eq!(deletable_temp_file(&nested), None);
        let sneaky = tmp.join("..").join(tmp.file_name().unwrap()).join(sub.file_name().unwrap()).join("tty-graphics-protocol.png");
        assert_eq!(deletable_temp_file(&sneaky), None);
        std::fs::remove_dir(&sub).unwrap();
    }

    #[test]
    fn parses_kitty_control() {
        let cmd = parse_kitty("a=T,f=100,i=31,m=1,q=2,c=10");
        assert_eq!(cmd.action, b'T');
        assert_eq!(cmd.format, 100);
        assert_eq!(cmd.id, 31);
        assert!(cmd.more);
        assert_eq!(cmd.quiet, 2);
        assert_eq!(cmd.cols, 10);
    }

    #[test]
    fn decodes_raw_rgb() {
        let cmd = KittyCommand { action: b't', format: 24, medium: b'd', width: 1, height: 1, ..Default::default() };
        let (w, h, rgba) = decode_kitty(&cmd, b"AAAA").unwrap();
        assert_eq!((w, h), (1, 1));
        assert_eq!(rgba, vec![0, 0, 0, 255]);
    }

    #[test]
    fn rejects_huge_and_special_inputs() {
        let cmd = KittyCommand { action: b't', format: 32, medium: b'd', width: 65536, height: 65536, ..Default::default() };
        assert!(decode_kitty(&cmd, b"AAAA").is_err());
        assert!(read_image_file("/dev/zero").is_err());
        assert!(read_image_file("/proc/self/status").is_err());
        assert!(read_image_file("relative/path.png").is_err());
    }

    #[test]
    fn assembles_chunks() {
        let mut asm = KittyAssembler::default();
        assert!(asm.receive(b"Ga=T,f=100,m=1;AAAA").is_none());
        let (cmd, data) = asm.receive(b"Gm=0;BBBB").unwrap();
        assert_eq!(cmd.action, b'T');
        assert_eq!(data, b"AAAABBBB");
    }

    #[test]
    fn downscales_oversized_images() {
        let (w, h, rgba) = fit_texture(1, 20_000, vec![255; 20_000 * 4]);
        assert_eq!(h, MAX_TEXTURE_SIDE);
        assert!(w >= 1);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
    }
}
