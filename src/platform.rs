//! Small platform-specific helpers.

use winit::window::Window;

/// Ask the compositor to blur what is behind the window.
///
/// winit handles Wayland itself, but its X11 backend ignores blur requests, so on X11 this sets
/// KDE's `_KDE_NET_WM_BLUR_BEHIND_REGION` property (an empty region means the whole window).
pub fn set_blur(window: &Window, enabled: bool) {
    window.set_blur(enabled);
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Err(err) = x11_blur(window, enabled) {
        log::debug!("X11 blur not applied: {err}");
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn x11_blur(window: &Window, enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    let id = match window.window_handle()?.as_raw() {
        RawWindowHandle::Xlib(h) => h.window as u32,
        RawWindowHandle::Xcb(h) => h.window.get(),
        _ => return Ok(()),
    };
    let (conn, _) = x11rb::connect(None)?;
    let atom = conn.intern_atom(false, b"_KDE_NET_WM_BLUR_BEHIND_REGION")?.reply()?.atom;
    if enabled {
        conn.change_property32(PropMode::REPLACE, id, atom, AtomEnum::CARDINAL, &[])?;
    } else {
        conn.delete_property(id, atom)?;
    }
    conn.flush()?;
    Ok(())
}

/// Program that opens files, folders and URLs with their default application.
pub fn opener() -> &'static str {
    if cfg!(windows) { "explorer" } else { "xdg-open" }
}
