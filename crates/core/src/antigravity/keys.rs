//! The keys a terminal sends, out of the bytes it sends them as.

use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Key {
    Text(String),
    Enter,
    Esc,
    Tab,
    BackTab,
    Up,
    Down,
    Left,
    Right,
    Backspace,
    Ctrl(char),
}

/// How long an Esc may be the start of a longer sequence.
pub const ESC_WAIT: Duration = Duration::from_millis(50);

const PASTE: &[u8] = b"\x1b[200~";
const PASTED: &[u8] = b"\x1b[201~";

/// Keeps what one read ends in the middle of: part of a character, an escape sequence or a paste.
#[derive(Default)]
pub struct Keys {
    rest: Vec<u8>,
    /// When the last bytes came.
    fed: Option<Instant>,
}

impl Keys {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<Key> {
        self.rest.extend_from_slice(bytes);
        self.fed = Some(Instant::now());
        let mut keys = vec![];
        while let Some((key, used)) = next(&self.rest) {
            self.rest.drain(..used);
            match (key, keys.last_mut()) {
                (Some(Key::Text(text)), Some(Key::Text(before))) => before.push_str(&text),
                (Some(key), _) => keys.push(key),
                (None, _) => {}
            }
        }
        keys
    }

    /// Whether the rest waits for more bytes. An Esc alone looks like the start of a sequence.
    pub fn pending(&self) -> bool {
        !self.rest.is_empty()
    }

    /// The key in a rest that nothing has followed by `now`.
    pub fn settle(&mut self, now: Instant) -> Option<Key> {
        if self.rest.starts_with(PASTE) || self.fed.is_none_or(|at| now < at + ESC_WAIT) {
            return None;
        }
        (std::mem::take(&mut self.rest) == [0x1b]).then_some(Key::Esc)
    }
}

/// The first key of `bytes`, None for one that means nothing here, and how many bytes it took.
fn next(bytes: &[u8]) -> Option<(Option<Key>, usize)> {
    let key = |key| Some((Some(key), 1));
    match *bytes.first()? {
        0x1b => escape(bytes),
        b'\r' | b'\n' => key(Key::Enter),
        b'\t' => key(Key::Tab),
        0x7f | 0x08 => key(Key::Backspace),
        c @ 1..=0x1a => key(Key::Ctrl((c + b'a' - 1) as char)),
        0 | 0x1c..=0x1f => Some((None, 1)),
        _ => {
            let end = bytes.iter().position(|b| *b < 0x20 || *b == 0x7f).unwrap_or(bytes.len());
            let (whole, bad) = match std::str::from_utf8(&bytes[..end]) {
                Ok(_) => (end, 0),
                // The rest of a character may still come, unless another key already followed it.
                Err(e) => (e.valid_up_to(), e.error_len().unwrap_or(if end < bytes.len() { end - e.valid_up_to() } else { 0 })),
            };
            match (whole, bad) {
                (0, 0) => None,
                (0, bad) => Some((None, bad)),
                _ => text(&bytes[..whole]),
            }
        }
    }
}

fn text(bytes: &[u8]) -> Option<(Option<Key>, usize)> {
    Some((Some(Key::Text(String::from_utf8_lossy(bytes).into_owned())), bytes.len()))
}

fn escape(bytes: &[u8]) -> Option<(Option<Key>, usize)> {
    if bytes.starts_with(PASTE) {
        let end = bytes.windows(PASTED.len()).position(|w| w == PASTED)?;
        let pasted = String::from_utf8_lossy(&bytes[PASTE.len()..end]).replace("\r\n", "\n").replace('\r', "\n");
        return Some(((!pasted.is_empty()).then_some(Key::Text(pasted)), end + PASTED.len()));
    }
    let (used, arrow) = match bytes.get(1)? {
        b'[' => (2 + bytes[2..].iter().position(|b| (0x40..=0x7e).contains(b))? + 1, true),
        b'O' => (3, true),
        // The terminal's answer to a color or title request.
        b']' => (2 + bytes[2..].iter().position(|b| *b == 0x07 || *b == b'\\')? + 1, false),
        0x1b => return Some((Some(Key::Esc), 1)),
        // Alt and Enter puts a newline in the prompt.
        b'\r' => return Some((Some(Key::Text("\n".into())), 2)),
        _ => (2, false),
    };
    let last = bytes.get(used - 1)?;
    let key = match last {
        b'A' if arrow => Some(Key::Up),
        b'B' if arrow => Some(Key::Down),
        b'C' if arrow => Some(Key::Right),
        b'D' if arrow => Some(Key::Left),
        b'Z' if arrow => Some(Key::BackTab),
        _ => None,
    };
    Some((key, used))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(bytes: &[u8]) -> Vec<Key> {
        Keys::default().feed(bytes)
    }

    #[test]
    fn what_pinned_types_reads_as_the_keys_it_means() {
        let text = |t: &str| Key::Text(t.into());
        assert_eq!(keys(b"\x1b[200~one\ntwo \x1b[201~\r"), [text("one\ntwo "), Key::Enter]);
        assert_eq!(keys("olá\r".as_bytes()), [text("olá"), Key::Enter]);
        assert_eq!(keys(b"\x1b[B\x1b[B\r"), [Key::Down, Key::Down, Key::Enter]);
        assert_eq!(keys(b"\x1b[A\x1bOB \x1b[Z\t"), [Key::Up, Key::Down, text(" "), Key::BackTab, Key::Tab]);
        assert_eq!(keys(b"\x18\x0b\x03\x15\x7f"), [Key::Ctrl('x'), Key::Ctrl('k'), Key::Ctrl('c'), Key::Ctrl('u'), Key::Backspace]);
        assert_eq!(keys(b"\x1b[I\x1b]11;rgb:00/00/00\x07\x1b[?1;2cx"), [text("x")], "the terminal's own reports are no keys");
    }

    #[test]
    fn a_key_cut_by_a_read_waits_for_its_rest() {
        let mut keys = Keys::default();
        assert_eq!(keys.feed(b"\x1b[200~lo"), []);
        let late = || Instant::now() + ESC_WAIT;
        assert!(keys.settle(late()).is_none() && keys.pending(), "a paste still coming is kept");
        assert_eq!(keys.feed(b"ng\x1b[201~"), [Key::Text("long".into())]);
        assert_eq!(keys.feed(&"é".as_bytes()[..1]), []);
        assert_eq!(keys.feed(&"é".as_bytes()[1..]), [Key::Text("é".into())]);
        assert_eq!(keys.feed(b"\x1b"), []);
        assert!(keys.settle(Instant::now()).is_none() && keys.pending(), "an Esc may start a longer sequence");
        assert_eq!(keys.settle(late()), Some(Key::Esc));
        assert!(!keys.pending());
        assert_eq!(keys.feed(b"\x1b["), []);
        assert!(keys.settle(late()).is_none() && !keys.pending(), "the start of a sequence is no Esc");
    }
}
