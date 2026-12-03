//! The line a prompt is typed on.

use super::keys::Key;
use super::screen::{Line, BOLD};

/// The most lines of a long prompt that are drawn.
const SHOWN: usize = 8;

#[derive(Default)]
pub struct Input {
    text: String,
    /// Where the next character goes, in bytes.
    at: usize,
    sent: Vec<String>,
    /// The sent prompt shown, counted from the last.
    back: usize,
}

impl Input {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn clear(&mut self) {
        self.set(String::new());
        self.back = 0;
    }

    fn set(&mut self, text: String) {
        (self.at, self.text) = (text.len(), text);
    }

    /// The prompt Enter sends, unless nothing was typed.
    pub fn key(&mut self, key: Key) -> Option<String> {
        let before = |text: &str| text.chars().next_back().map_or(0, char::len_utf8);
        let (left, right) = self.text.split_at(self.at);
        match key {
            Key::Text(typed) => {
                self.text.insert_str(self.at, &typed);
                self.at += typed.len();
            }
            Key::Enter if left.ends_with('\\') => {
                self.text.replace_range(self.at - 1..self.at, "\n");
            }
            Key::Enter if !self.text.trim().is_empty() => {
                let text = std::mem::take(&mut self.text);
                self.clear();
                self.sent.push(text.clone());
                return Some(text);
            }
            Key::Backspace => {
                let end = self.at;
                self.at -= before(left);
                self.text.replace_range(self.at..end, "");
            }
            Key::Left => self.at -= before(left),
            Key::Right => self.at += right.chars().next().map_or(0, char::len_utf8),
            Key::Ctrl('a') => self.at = 0,
            Key::Ctrl('e') => self.at = self.text.len(),
            Key::Ctrl('k') => self.text.truncate(self.at),
            Key::Ctrl('u') => {
                self.text = right.to_owned();
                self.at = 0;
            }
            Key::Ctrl('w') => {
                let word = left.trim_end().char_indices().rfind(|(_, c)| c.is_whitespace()).map_or(0, |(at, space)| at + space.len_utf8());
                self.text.replace_range(word..self.at, "");
                self.at = word;
            }
            Key::Up if self.back < self.sent.len() => self.recall(self.back + 1),
            Key::Down if self.back > 0 => self.recall(self.back - 1),
            _ => {}
        }
        None
    }

    fn recall(&mut self, back: usize) {
        self.set(back.checked_sub(1).map(|n| self.sent[self.sent.len() - 1 - n].clone()).unwrap_or_default());
        self.back = back;
    }

    /// The prompt behind its `❯`, with the cursor as a block.
    pub fn draw(&self) -> Vec<Line> {
        let (left, right) = self.text.split_at(self.at);
        let under = right.chars().next().filter(|c| *c != '\n');
        let rest = &right[under.map_or(0, char::len_utf8)..];
        let mut lines = vec![Line::default()];
        let mut put = |text: &str, color| {
            for (i, part) in text.split('\n').enumerate() {
                if i > 0 {
                    lines.push(Line::default());
                }
                let line = lines.pop().unwrap_or_default();
                lines.push(if part.is_empty() { line } else { line.and(part, color) });
            }
        };
        put(left, "");
        put(&under.unwrap_or(' ').to_string(), "7");
        put(rest, "");
        let first = lines.len().saturating_sub(SHOWN).min(left.matches('\n').count());
        let head = |i: usize| if i == 0 { Line::of("❯ ", BOLD) } else { Line::from("  ") };
        lines.into_iter().skip(first).take(SHOWN).enumerate().map(|(i, line)| head(i).then(line)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::screen::{tests::Term, Screen};
    use super::*;

    fn typed(keys: &[Key]) -> Input {
        let mut input = Input::default();
        keys.iter().for_each(|k| drop(input.key(k.clone())));
        input
    }

    fn text(text: &str) -> Key {
        Key::Text(text.into())
    }

    #[test]
    fn a_prompt_is_edited_sent_and_recalled() {
        let mut input = typed(&[text("ação um"), Key::Left, Key::Left, Key::Backspace, text("_"), Key::Ctrl('e'), Key::Ctrl('w'), text("dois")]);
        assert_eq!(input.key(Key::Enter).as_deref(), Some("dois"));
        for (keys, sent) in [
            (vec![text("a b"), Key::Ctrl('w'), text("c")], "a c"),
            (vec![text("a\u{a0}b\u{3000}"), Key::Ctrl('w'), text("c")], "a\u{a0}c"),
            (vec![text("abc"), Key::Left, Key::Ctrl('u'), text("x")], "xc"),
            (vec![text("abc"), Key::Ctrl('a'), Key::Right, Key::Ctrl('k')], "a"),
            (vec![text("one\\"), Key::Enter, text("two")], "one\ntwo"),
        ] {
            assert_eq!(typed(&keys).key(Key::Enter).as_deref(), Some(sent));
        }
        assert_eq!(input.key(Key::Enter), None);
        input.key(Key::Up);
        assert_eq!(input.key(Key::Enter).as_deref(), Some("dois"));
        input.key(Key::Up);
        input.key(Key::Down);
        assert!(input.is_empty());
    }

    #[test]
    fn a_long_prompt_is_drawn_around_the_cursor() {
        let mut input = typed(&[text(&(1..=12).map(|n| n.to_string()).collect::<Vec<_>>().join("\n"))]);
        let drawn = |input: &Input| {
            let term = Term::new(10, 12);
            Screen::new(Box::new(term.clone()), (10, 12)).draw(&[], &input.draw());
            let lines: Vec<String> = term.lines().iter().map(|line| line.trim_end().to_owned()).filter(|line| !line.is_empty()).collect();
            (lines.len(), lines[0].clone(), lines[lines.len() - 1].clone())
        };
        assert_eq!(drawn(&input), (8, "❯ 5".into(), "  12".into()));
        input.key(Key::Ctrl('a'));
        assert_eq!(drawn(&input), (8, "❯ 1".into(), "  8".into()));
    }

    #[test]
    fn a_typed_list_of_options_is_not_a_menu_to_the_app() {
        let term = Term::new(40, 12);
        let mut screen = Screen::new(Box::new(term.clone()), (40, 12));
        let rule = Line::from("─".repeat(40).as_str());
        let mut region = vec![rule.clone()];
        region.extend(typed(&[text("1. fix\n2. ship")]).draw());
        region.extend([rule, "  ⏵⏵ accept edits on (shift+tab to cycle)".into()]);
        screen.draw(&[], &region);
        assert_eq!(term.lines()[1..3], ["❯ 1. fix", "  2. ship "]);
        assert_eq!(crate::menu_watch::menu_top(&term.lines()), None);
    }
}
