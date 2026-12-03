//! What a session draws on its terminal. Finished lines scroll away as in a shell, and a region at
//! the end is drawn over on every change: the running message, then the prompt or a menu.

use std::io::Write;
use unicode_width::UnicodeWidthChar;

pub const DIM: &str = "2";
pub const BOLD: &str = "1";
pub const ACCENT: &str = "36";
pub const ERROR: &str = "31";
/// The background of the question tab that is shown.
pub const TAB: &str = "30;46";

/// A line of text, in parts with a color each.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line(Vec<(String, &'static str)>);

impl From<&str> for Line {
    fn from(text: &str) -> Line {
        Line::of(text, "")
    }
}

impl Line {
    pub fn of(text: impl Into<String>, color: &'static str) -> Line {
        Line::default().and(text, color)
    }

    pub fn and(mut self, text: impl Into<String>, color: &'static str) -> Line {
        // A control character would move the terminal's cursor away from what was counted.
        self.0.push((text.into().replace('\t', "    ").chars().filter(|c| !c.is_control()).collect(), color));
        self
    }

    pub fn then(mut self, other: Line) -> Line {
        self.0.extend(other.0);
        self
    }

    /// The rows it takes in `cols`, broken at spaces where it can, the later ones behind `indent` spaces.
    pub fn wrapped(&self, cols: usize, indent: usize) -> Vec<Line> {
        let indent = indent.min(cols.saturating_sub(2));
        let cells: Vec<(char, &'static str)> = self.0.iter().flat_map(|(text, color)| text.chars().map(|c| (c, *color))).collect();
        let mut rows = vec![];
        let mut rest = &cells[..];
        loop {
            let room = if rows.is_empty() { cols } else { cols.saturating_sub(indent) }.max(2);
            let mut used = 0;
            let fits = rest.iter().position(|(c, _)| {
                used += c.width().unwrap_or(0);
                used > room
            });
            let Some(fits) = fits else { break };
            let cut = rest[..=fits].iter().rposition(|(c, _)| *c == ' ').filter(|at| *at > 0).unwrap_or(fits);
            rows.push(&rest[..cut]);
            rest = &rest[cut..];
            rest = &rest[usize::from(rest.first().is_some_and(|(c, _)| *c == ' '))..];
        }
        rows.push(rest);
        let line = |(i, cells): (usize, &[(char, &'static str)])| {
            let mut line = if i == 0 || indent == 0 { Line::default() } else { Line::from(" ".repeat(indent).as_str()) };
            for (c, color) in cells {
                match line.0.last_mut() {
                    Some((text, last)) if last == color => text.push(*c),
                    _ => line.0.push((c.to_string(), color)),
                }
            }
            line
        };
        rows.into_iter().enumerate().map(line).collect()
    }

    fn ansi(&self) -> String {
        self.0.iter().map(|(text, color)| if color.is_empty() { text.clone() } else { format!("\x1b[{color}m{text}\x1b[0m") }).collect()
    }
}

/// `text` as lines of `color`, the first behind `head` and the others under it.
pub fn block(head: &str, text: &str, color: &'static str) -> Vec<Line> {
    let under = " ".repeat(head.chars().count());
    text.lines().enumerate().map(|(i, l)| Line::of(if i == 0 { head } else { &under }, "").and(l, color)).collect()
}

pub struct Screen {
    out: Box<dyn Write + Send>,
    pub cols: usize,
    pub rows: usize,
    /// The rows of the region on the screen.
    drawn: usize,
}

impl Screen {
    pub fn new(out: Box<dyn Write + Send>, (cols, rows): (usize, usize)) -> Screen {
        let mut screen = Screen { out, cols, rows, drawn: 0 };
        // Pasted text comes in brackets, and no cursor jumps about the region.
        screen.write("\x1b[?2004h\x1b[?25l");
        screen
    }

    fn write(&mut self, text: &str) {
        let _ = self.out.write_all(text.as_bytes()).and_then(|()| self.out.flush());
    }

    /// Prints `done` above the region and draws the region anew. The region never shrinks while the
    /// session runs: blank rows above keep the prompt where it was.
    pub fn draw(&mut self, done: &[Line], region: &[Line]) {
        let row = |text: String| format!("{text}\x1b[K\r\n");
        let wrap = |line: &Line| line.wrapped(self.cols, 2);
        let done: Vec<String> = done.iter().flat_map(wrap).map(|l| row(l.ansi())).collect();
        let mut shown: Vec<String> = region.iter().flat_map(|l| l.wrapped(self.cols, 5)).map(|l| l.ansi()).collect();
        let room = self.rows.saturating_sub(1).max(1);
        shown.drain(..shown.len().saturating_sub(room));
        let blank = self.drawn.min(room).saturating_sub(shown.len() + done.len());
        let up = if self.drawn > 0 { format!("\x1b[{}A", self.drawn) } else { String::new() };
        // One write inside a synchronized update, so no reader of the screen sees half a frame.
        let frame = format!("\x1b[?2026h\r{up}{}{}{}\x1b[J\x1b[?2026l", done.concat(), row(String::new()).repeat(blank), shown.iter().cloned().map(row).collect::<String>());
        self.drawn = blank + shown.len();
        self.write(&frame);
    }

    /// The terminal has another size: what it wrapped is drawn from a clean screen.
    pub fn resize(&mut self, (cols, rows): (usize, usize)) {
        (self.cols, self.rows, self.drawn) = (cols, rows, 0);
        self.write("\x1b[2J\x1b[H");
    }
}

impl Drop for Screen {
    /// Leaves the terminal as a shell expects it.
    fn drop(&mut self) {
        self.write("\x1b[?2004l\x1b[?25h");
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// A terminal the tests read back.
    #[derive(Clone)]
    pub struct Term(pub Arc<Mutex<vt100::Parser>>);

    impl Term {
        pub fn new(cols: u16, rows: u16) -> Term {
            Term(Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 0))))
        }

        pub fn lines(&self) -> Vec<String> {
            let parser = self.0.lock().unwrap();
            let (_, cols) = parser.screen().size();
            parser.screen().rows(0, cols).collect()
        }
    }

    impl Write for Term {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().process(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn lines(text: &[&str]) -> Vec<Line> {
        text.iter().map(|t| Line::from(*t)).collect()
    }

    #[test]
    fn finished_lines_stay_above_a_region_drawn_over() {
        let term = Term::new(12, 8);
        let mut screen = Screen::new(Box::new(term.clone()), (12, 8));
        screen.draw(&[], &lines(&["a", "b", "c"]));
        screen.draw(&lines(&["done"]), &lines(&["p"]));
        assert_eq!(term.lines()[..5], ["done", "", "p", "", ""], "the prompt stays on its row");
        screen.draw(&lines(&["one two three four"]), &lines(&["p"]));
        assert_eq!(term.lines()[..5], ["done", "one two", "  three four", "p", ""]);
        screen.draw(&[], &lines(&["1", "2", "3", "4", "5", "6", "7", "8", "9"]));
        assert_eq!(term.lines(), ["3", "4", "5", "6", "7", "8", "9", ""], "a region taller than the screen shows its end");
    }

    #[test]
    fn wide_and_control_characters_keep_the_rows_counted() {
        let term = Term::new(10, 6);
        let mut screen = Screen::new(Box::new(term.clone()), (10, 6));
        screen.draw(&lines(&["日本語日本語日", "a\x1b[2Jb"]), &lines(&["p"]));
        assert_eq!(term.lines()[..4], ["日本語日本", "  語日", "a[2Jb", "p"]);
        assert_eq!(Line::from("abcdefgh").wrapped(3, 5), lines(&["abc", " de", " fg", " h"]), "a narrow terminal has room for less indent");
    }
}
