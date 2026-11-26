//! Keyboard and mouse encoding into terminal input sequences (xterm legacy encoding).

use alacritty_terminal::term::TermMode;
use winit::keyboard::{Key, ModifiersState, NamedKey};

fn modifier_param(mods: ModifiersState) -> u8 {
    1 + mods.shift_key() as u8 + 2 * mods.alt_key() as u8 + 4 * mods.control_key() as u8 + 8 * mods.super_key() as u8
}

/// Encode a key press. `key_plain` is the key without modifiers applied.
pub fn encode_key(key: &Key, key_plain: &Key, text: Option<&str>, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let m = modifier_param(mods);
    let alt_prefix = |mut bytes: Vec<u8>| {
        if mods.alt_key() {
            bytes.insert(0, 0x1b);
        }
        bytes
    };
    let app_cursor = mode.contains(TermMode::APP_CURSOR);

    let cursor_key = |letter: char| -> Vec<u8> {
        if m > 1 {
            format!("\x1b[1;{m}{letter}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };
    let tilde_key = |n: u8| -> Vec<u8> {
        if m > 1 { format!("\x1b[{n};{m}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() }
    };
    let f1_4 = |letter: char| -> Vec<u8> {
        if m > 1 { format!("\x1b[1;{m}{letter}").into_bytes() } else { format!("\x1bO{letter}").into_bytes() }
    };

    if let Key::Named(named) = key {
        let bytes = match named {
            NamedKey::Enter => alt_prefix(b"\r".to_vec()),
            NamedKey::Tab => {
                if mods.shift_key() {
                    b"\x1b[Z".to_vec()
                } else {
                    alt_prefix(b"\t".to_vec())
                }
            },
            NamedKey::Backspace => alt_prefix(if mods.control_key() { vec![0x08] } else { vec![0x7f] }),
            NamedKey::Escape => alt_prefix(vec![0x1b]),
            NamedKey::Space => alt_prefix(if mods.control_key() { vec![0] } else { b" ".to_vec() }),
            NamedKey::ArrowUp => cursor_key('A'),
            NamedKey::ArrowDown => cursor_key('B'),
            NamedKey::ArrowRight => cursor_key('C'),
            NamedKey::ArrowLeft => cursor_key('D'),
            NamedKey::Home => cursor_key('H'),
            NamedKey::End => cursor_key('F'),
            NamedKey::Insert => tilde_key(2),
            NamedKey::Delete => tilde_key(3),
            NamedKey::PageUp => tilde_key(5),
            NamedKey::PageDown => tilde_key(6),
            NamedKey::F1 => f1_4('P'),
            NamedKey::F2 => f1_4('Q'),
            NamedKey::F3 => f1_4('R'),
            NamedKey::F4 => f1_4('S'),
            NamedKey::F5 => tilde_key(15),
            NamedKey::F6 => tilde_key(17),
            NamedKey::F7 => tilde_key(18),
            NamedKey::F8 => tilde_key(19),
            NamedKey::F9 => tilde_key(20),
            NamedKey::F10 => tilde_key(21),
            NamedKey::F11 => tilde_key(23),
            NamedKey::F12 => tilde_key(24),
            _ => return text.filter(|t| !t.is_empty()).map(|t| alt_prefix(t.as_bytes().to_vec())),
        };
        return Some(bytes);
    }

    // AltGr arrives as Ctrl+Alt on Windows; when it produced a printable character, send that.
    if mods.control_key() && mods.alt_key() {
        if let Some(t) = text.filter(|t| !t.is_empty() && t.chars().all(|c| !c.is_control())) {
            return Some(t.as_bytes().to_vec());
        }
    }

    if mods.control_key() {
        let plain = match key_plain {
            Key::Character(s) => s.chars().next(),
            _ => None,
        };
        if let Some(c) = plain {
            let control = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
                '@' | '2' | ' ' => Some(0),
                '[' | '3' => Some(0x1b),
                '\\' | '4' => Some(0x1c),
                ']' | '5' => Some(0x1d),
                '^' | '6' => Some(0x1e),
                '_' | '-' | '/' | '7' => Some(0x1f),
                '8' | '?' => Some(0x7f),
                _ => None,
            };
            if let Some(byte) = control {
                return Some(alt_prefix(vec![byte]));
            }
        }
    }

    let text = text.filter(|t| !t.is_empty())?;
    Some(alt_prefix(text.as_bytes().to_vec()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left = 0,
    Middle = 1,
    Right = 2,
    WheelUp = 64,
    WheelDown = 65,
}

/// Encode a mouse event for applications that requested mouse reporting.
/// `col` and `line` are 0-based viewport coordinates.
pub fn encode_mouse(
    button: Option<MouseButton>,
    pressed: bool,
    motion: bool,
    col: usize,
    line: usize,
    mods: ModifiersState,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let mut code: u32 = match button {
        Some(b) => b as u32,
        None => 3,
    };
    if mods.shift_key() {
        code += 4;
    }
    if mods.alt_key() {
        code += 8;
    }
    if mods.control_key() {
        code += 16;
    }
    if motion {
        code += 32;
    }

    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if pressed || motion { 'M' } else { 'm' };
        return Some(format!("\x1b[<{};{};{}{}", code, col + 1, line + 1, suffix).into_bytes());
    }

    // Legacy encoding reports releases as button 3.
    if !pressed && !motion && button.is_some_and(|b| (b as u32) < 64) {
        code = (code & !3) | 3;
    }
    let mut out = b"\x1b[M".to_vec();
    out.push((32 + code) as u8);
    for v in [col, line] {
        let v = v as u32 + 33;
        if mode.contains(TermMode::UTF8_MOUSE) {
            let c = char::from_u32(v)?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else if v > 255 {
            return None;
        } else {
            out.push(v as u8);
        }
    }
    Some(out)
}

/// Prepare text for pasting into the terminal.
pub fn paste_bytes(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let clean: String = text.chars().filter(|&c| c != '\x1b').collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Key {
        Key::Character(s.into())
    }

    #[test]
    fn control_letters() {
        let out = encode_key(&key("c"), &key("c"), Some("\x03"), ModifiersState::CONTROL, TermMode::empty());
        assert_eq!(out, Some(vec![3]));
    }

    #[test]
    fn arrows_respect_app_cursor_and_modifiers() {
        let up = Key::Named(NamedKey::ArrowUp);
        assert_eq!(encode_key(&up, &up, None, ModifiersState::empty(), TermMode::empty()), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode_key(&up, &up, None, ModifiersState::empty(), TermMode::APP_CURSOR), Some(b"\x1bOA".to_vec()));
        assert_eq!(encode_key(&up, &up, None, ModifiersState::CONTROL, TermMode::empty()), Some(b"\x1b[1;5A".to_vec()));
    }

    #[test]
    fn alt_prefixes_escape() {
        let out = encode_key(&key("b"), &key("b"), Some("b"), ModifiersState::ALT, TermMode::empty());
        assert_eq!(out, Some(b"\x1bb".to_vec()));
    }

    #[test]
    fn altgr_text_is_sent_as_typed() {
        let mods = ModifiersState::CONTROL | ModifiersState::ALT;
        let out = encode_key(&key("@"), &key("q"), Some("@"), mods, TermMode::empty());
        assert_eq!(out, Some(b"@".to_vec()));
    }

    #[test]
    fn sgr_mouse() {
        let out = encode_mouse(Some(MouseButton::Left), true, false, 4, 2, ModifiersState::empty(), TermMode::SGR_MOUSE);
        assert_eq!(out, Some(b"\x1b[<0;5;3M".to_vec()));
    }
}
