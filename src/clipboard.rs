//! System clipboard and primary selection on Wayland, X11 and Windows.

use std::cell::RefCell;

use alacritty_terminal::term::ClipboardType;
use copypasta::ClipboardProvider;
use raw_window_handle::RawDisplayHandle;

pub struct Clipboard {
    clipboard: RefCell<Box<dyn ClipboardProvider>>,
    /// The X11/Wayland primary selection (select to copy, middle-click to paste). Windows has none.
    selection: Option<RefCell<Box<dyn ClipboardProvider>>>,
}

impl Clipboard {
    /// `display` must stay valid for as long as the clipboard lives.
    pub fn new(display: Option<RawDisplayHandle>) -> Option<Clipboard> {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Some(RawDisplayHandle::Wayland(wl)) = display {
                // SAFETY: the caller keeps the Wayland display alive; see `App::exiting`.
                let (selection, clipboard) =
                    unsafe { copypasta::wayland_clipboard::create_clipboards_from_external(wl.display.as_ptr()) };
                return Some(Clipboard::from_parts(Box::new(clipboard), Some(Box::new(selection))));
            }
            use copypasta::x11_clipboard::{Primary, X11ClipboardContext};
            let clipboard = X11ClipboardContext::<copypasta::x11_clipboard::Clipboard>::new().ok()?;
            let selection = X11ClipboardContext::<Primary>::new().ok().map(|s| Box::new(s) as Box<dyn ClipboardProvider>);
            Some(Clipboard::from_parts(Box::new(clipboard), selection))
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            let _ = display;
            let clipboard = copypasta::ClipboardContext::new().ok()?;
            Some(Clipboard::from_parts(Box::new(clipboard), None))
        }
    }

    fn from_parts(clipboard: Box<dyn ClipboardProvider>, selection: Option<Box<dyn ClipboardProvider>>) -> Clipboard {
        Clipboard { clipboard: RefCell::new(clipboard), selection: selection.map(RefCell::new) }
    }

    fn target(&self, ty: ClipboardType) -> &RefCell<Box<dyn ClipboardProvider>> {
        match (ty, &self.selection) {
            (ClipboardType::Selection, Some(selection)) => selection,
            _ => &self.clipboard,
        }
    }

    pub fn store(&self, ty: ClipboardType, text: &str) {
        // Without a primary selection (Windows), selecting text must not overwrite the clipboard.
        if ty == ClipboardType::Selection && self.selection.is_none() {
            return;
        }
        if let Err(err) = self.target(ty).borrow_mut().set_contents(text.to_string()) {
            log::warn!("Clipboard write failed: {err}");
        }
    }

    pub fn load(&self, ty: ClipboardType) -> String {
        self.target(ty).borrow_mut().get_contents().unwrap_or_default()
    }
}
