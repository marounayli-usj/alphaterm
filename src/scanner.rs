//! Splits PTY output into plain data (for the VT parser) and the escape sequences the
//! emulator core ignores but we care about:
//!
//! - `OSC 133` shell integration marks (command blocks)
//! - `OSC 7` current working directory
//! - `OSC 1337 ; File=` iTerm2 inline images
//! - `APC G` kitty graphics protocol
//!
//! Sequences may be split across reads, so the scanner keeps state between calls.

const MAX_CAPTURE: usize = 64 * 1024 * 1024;
const MAX_PREFIX: usize = 12;

#[derive(Debug)]
pub enum Segment<'a> {
    Data(&'a [u8]),
    /// Payload of an intercepted OSC, without the `ESC ]` introducer and terminator.
    Osc(Vec<u8>),
    /// Payload of an APC starting with `G`, without `ESC _`.
    KittyGraphics(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    /// Saw ESC at the end of the previous chunk.
    Escape,
    /// Inside `ESC ]`, reading the numeric prefix to decide whether to intercept.
    OscPrefix,
    /// Capturing an intercepted OSC.
    OscCapture,
    OscCaptureEscape,
    /// Capturing an APC.
    Apc,
    ApcEscape,
}

pub struct Scanner {
    state: State,
    buf: Vec<u8>,
}

fn intercept_osc(prefix: &[u8]) -> bool {
    matches!(prefix, b"133" | b"7" | b"9" | b"1337")
}

impl Scanner {
    pub fn new() -> Scanner {
        Scanner { state: State::Ground, buf: Vec::new() }
    }

    pub fn feed(&mut self, input: &[u8], mut out: impl FnMut(Segment<'_>)) {
        let mut i = 0;
        let mut data_start = 0;
        let len = input.len();

        macro_rules! flush {
            ($end:expr) => {
                if $end > data_start {
                    out(Segment::Data(&input[data_start..$end]));
                }
            };
        }

        while i < len {
            match self.state {
                State::Ground => match input[i..].iter().position(|&b| b == 0x1b) {
                    None => {
                        i = len;
                    },
                    Some(offset) => {
                        let esc = i + offset;
                        if esc + 1 >= len {
                            flush!(esc);
                            self.state = State::Escape;
                            i = len;
                            data_start = len;
                        } else {
                            match input[esc + 1] {
                                b']' => {
                                    flush!(esc);
                                    self.buf.clear();
                                    self.state = State::OscPrefix;
                                    i = esc + 2;
                                    data_start = i;
                                },
                                b'_' => {
                                    flush!(esc);
                                    self.buf.clear();
                                    self.state = State::Apc;
                                    i = esc + 2;
                                    data_start = i;
                                },
                                _ => i = esc + 1,
                            }
                        }
                    },
                },
                State::Escape => {
                    // The ESC came from the previous chunk and was not forwarded yet.
                    match input[i] {
                        b']' => {
                            self.buf.clear();
                            self.state = State::OscPrefix;
                            i += 1;
                            data_start = i;
                        },
                        b'_' => {
                            self.buf.clear();
                            self.state = State::Apc;
                            i += 1;
                            data_start = i;
                        },
                        _ => {
                            out(Segment::Data(b"\x1b"));
                            self.state = State::Ground;
                            data_start = i;
                        },
                    }
                },
                State::OscPrefix => {
                    let b = input[i];
                    if b.is_ascii_digit() && self.buf.len() < MAX_PREFIX {
                        self.buf.push(b);
                        i += 1;
                        data_start = i;
                        continue;
                    }
                    if b == b';' && intercept_osc(&self.buf) {
                        self.buf.push(b';');
                        self.state = State::OscCapture;
                        i += 1;
                        data_start = i;
                        continue;
                    }
                    // Not ours: replay the introducer and prefix, then continue in ground state.
                    let mut replay = b"\x1b]".to_vec();
                    replay.extend_from_slice(&self.buf);
                    out(Segment::Data(&replay));
                    self.buf.clear();
                    self.state = State::Ground;
                    data_start = i;
                },
                State::OscCapture | State::OscCaptureEscape => {
                    let b = input[i];
                    i += 1;
                    data_start = i;
                    if self.state == State::OscCaptureEscape {
                        // ESC \ (ST) terminates. Like vte, any other ESC also ends the OSC and
                        // then starts a new escape sequence.
                        self.finish_osc(&mut out);
                        if b != b'\\' {
                            self.state = State::Escape;
                            i -= 1;
                            data_start = i;
                        }
                        continue;
                    }
                    match b {
                        0x07 => self.finish_osc(&mut out),
                        0x1b => self.state = State::OscCaptureEscape,
                        0x18 | 0x1a => {
                            self.buf.clear();
                            self.state = State::Ground;
                        },
                        _ => {
                            // Copy a run of payload bytes at once.
                            let run_end = input[i..]
                                .iter()
                                .position(|&c| matches!(c, 0x07 | 0x1b | 0x18 | 0x1a))
                                .map_or(len, |p| i + p);
                            if self.buf.len() < MAX_CAPTURE {
                                self.buf.push(b);
                                self.buf.extend_from_slice(&input[i..run_end]);
                            }
                            i = run_end;
                            data_start = i;
                        },
                    }
                },
                State::Apc | State::ApcEscape => {
                    let b = input[i];
                    i += 1;
                    data_start = i;
                    if self.state == State::ApcEscape {
                        if b == b'\\' {
                            self.finish_apc(&mut out);
                        } else {
                            // An unterminated APC ends at the next ESC, which starts a new sequence.
                            self.buf.clear();
                            self.state = State::Escape;
                            i -= 1;
                            data_start = i;
                        }
                        continue;
                    }
                    match b {
                        0x1b => self.state = State::ApcEscape,
                        0x18 | 0x1a => {
                            self.buf.clear();
                            self.state = State::Ground;
                        },
                        _ => {
                            let run_end = input[i..]
                                .iter()
                                .position(|&c| matches!(c, 0x1b | 0x18 | 0x1a))
                                .map_or(len, |p| i + p);
                            if self.buf.len() < MAX_CAPTURE {
                                self.buf.push(b);
                                self.buf.extend_from_slice(&input[i..run_end]);
                            }
                            i = run_end;
                            data_start = i;
                        },
                    }
                },
            }
        }

        if self.state == State::Ground {
            flush!(len);
        }
    }

    fn finish_osc(&mut self, out: &mut impl FnMut(Segment<'_>)) {
        let payload = std::mem::take(&mut self.buf);
        self.state = State::Ground;
        out(Segment::Osc(payload));
    }

    fn finish_apc(&mut self, out: &mut impl FnMut(Segment<'_>)) {
        let payload = std::mem::take(&mut self.buf);
        self.state = State::Ground;
        if payload.first() == Some(&b'G') {
            out(Segment::KittyGraphics(payload));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(chunks: &[&[u8]]) -> (Vec<u8>, Vec<String>) {
        let mut scanner = Scanner::new();
        let mut data = Vec::new();
        let mut events = Vec::new();
        for chunk in chunks {
            scanner.feed(chunk, |seg| match seg {
                Segment::Data(d) => data.extend_from_slice(d),
                Segment::Osc(p) => events.push(format!("osc:{}", String::from_utf8_lossy(&p))),
                Segment::KittyGraphics(p) => events.push(format!("apc:{}", String::from_utf8_lossy(&p))),
            });
        }
        (data, events)
    }

    #[test]
    fn passes_through_plain_text_and_foreign_osc() {
        let (data, events) = run(&[b"hello \x1b]0;title\x07world \x1b[31mred"]);
        assert_eq!(data, b"hello \x1b]0;title\x07world \x1b[31mred");
        assert!(events.is_empty());
    }

    #[test]
    fn intercepts_osc_133_and_7() {
        let (data, events) = run(&[b"a\x1b]133;A\x07b\x1b]7;file://h/tmp\x1b\\c"]);
        assert_eq!(data, b"abc");
        assert_eq!(events, vec!["osc:133;A", "osc:7;file://h/tmp"]);
    }

    #[test]
    fn handles_split_sequences() {
        let (data, events) = run(&[b"x\x1b", b"]13", b"3;D;0", b"\x1b", b"\\y\x1b", b"[0m"]);
        assert_eq!(data, b"xy\x1b[0m");
        assert_eq!(events, vec!["osc:133;D;0"]);
    }

    #[test]
    fn intercepts_kitty_graphics() {
        let (data, events) = run(&[b"1\x1b_Ga=T,f=100;QUJD\x1b\\2"]);
        assert_eq!(data, b"12");
        assert_eq!(events, vec!["apc:Ga=T,f=100;QUJD"]);
    }

    #[test]
    fn unterminated_apc_does_not_swallow_output() {
        let (data, events) = run(&[b"a\x1b_junk", b"\x1b[31mred\x1b]133;A\x07"]);
        assert_eq!(data, b"a\x1b[31mred");
        assert_eq!(events, vec!["osc:133;A"]);
    }

    #[test]
    fn osc_ended_by_other_escape_keeps_it() {
        let (data, events) = run(&[b"\x1b]7;file://h/x\x1b[31mred"]);
        assert_eq!(data, b"\x1b[31mred");
        assert_eq!(events, vec!["osc:7;file://h/x"]);
    }

    #[test]
    fn split_foreign_osc_prefix() {
        let (data, events) = run(&[b"\x1b]", b"8;;http://x\x1b\\link"]);
        assert_eq!(data, b"\x1b]8;;http://x\x1b\\link");
        assert!(events.is_empty());
    }
}
