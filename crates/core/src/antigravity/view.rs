//! How a conversation reads on the terminal.

use super::flags::Mode;
use super::screen::{block, Line, BOLD, DIM, ERROR};
use super::tools::{Call, Outcome};

/// The lines of a result that are shown, and the characters of each.
const RESULT_LINES: usize = 4;
const RESULT_CHARS: usize = 400;

pub fn prompt(text: &str) -> Vec<Line> {
    std::iter::once(Line::default()).chain(block("❯ ", text, BOLD)).collect()
}

pub fn message(text: &str) -> Vec<Line> {
    std::iter::once(Line::default()).chain(block("● ", text, "")).collect()
}

pub fn call(call: &Call) -> Vec<Line> {
    let field = ["command", "file_path", "query", "description", "pattern", "url"].iter().find_map(|key| call.input[key].as_str().filter(|v| !v.is_empty()));
    let about = field.unwrap_or_default().lines().next().unwrap_or_default();
    let more = if field.is_some_and(|f| f.lines().nth(1).is_some()) { " …" } else { "" };
    vec![Line::default(), Line::from("● ").and(call.name.as_str(), BOLD).and(if about.is_empty() { String::new() } else { format!("({about}{more})") }, "")]
}

pub fn outcome(outcome: &Outcome) -> Vec<Line> {
    let color = if outcome.error { ERROR } else { DIM };
    let lines: Vec<&str> = outcome.text.lines().collect();
    let shown = lines.len().min(RESULT_LINES);
    let mut out = block("  ⎿  ", if lines.is_empty() { "(no output)" } else { "" }, DIM);
    let cut = |line: &&str| line.char_indices().nth(RESULT_CHARS).map_or(line.to_string(), |(at, _)| format!("{}…", &line[..at]));
    out.extend(block("  ⎿  ", &lines[..shown].iter().map(cut).collect::<Vec<_>>().join("\n"), color));
    out.extend((lines.len() > shown).then(|| Line::of(format!("     … {} more lines", lines.len() - shown), DIM)));
    out
}

pub fn note(text: &str, color: &'static str) -> Vec<Line> {
    block("  ⎿  ", text, color)
}

/// The line under the prompt, which the app reads the mode and the effort from.
pub fn mode(mode: Mode, effort: Option<&str>, cols: usize) -> Line {
    let left = match mode {
        Mode::Manual | Mode::DontAsk => "? for shortcuts",
        Mode::AcceptEdits => "⏵⏵ accept edits on (shift+tab to cycle)",
        Mode::Plan => "⏸ plan mode on (shift+tab to cycle)",
        Mode::Auto => "⏵⏵ auto mode on (shift+tab to cycle)",
        Mode::Bypass => "⏵⏵ bypass permissions on (shift+tab to cycle)",
    };
    let right = effort.map(|effort| {
        let mark = match effort {
            "low" => "○",
            "medium" => "◐",
            "high" => "●",
            "xhigh" => "◉",
            _ => "◈",
        };
        format!("{mark} {effort} · /effort")
    });
    let line = Line::of(format!("  {left}"), DIM);
    let Some(right) = right else { return line };
    match cols.saturating_sub(left.chars().count() + right.chars().count() + 4) {
        0 => line,
        gap => line.and(format!("{}{right}", " ".repeat(gap)), DIM),
    }
}

#[cfg(test)]
mod tests {
    use super::super::screen::{tests::Term, Screen};
    use super::*;
    use serde_json::json;

    fn drawn(lines: &[Line]) -> Vec<String> {
        let term = Term::new(60, 12);
        Screen::new(Box::new(term.clone()), (60, 12)).draw(&[], lines);
        let mut lines = term.lines();
        lines.truncate(lines.iter().rposition(|l| !l.is_empty()).map_or(0, |at| at + 1));
        lines
    }

    #[test]
    fn calls_and_their_results_are_cut_to_what_tells_them_apart() {
        let bash = Call { id: "t".into(), agent: None, name: "Bash".into(), input: json!({ "command": "ls\npwd" }) };
        assert_eq!(drawn(&call(&bash)), ["", "● Bash(ls …)"]);
        assert_eq!(drawn(&outcome(&Outcome { text: "1\n2\n3\n4\n5\n6".into(), error: false })), ["  ⎿  1", "     2", "     3", "     4", "     … 2 more lines"]);
        assert_eq!(drawn(&outcome(&Outcome { text: String::new(), error: false })), ["  ⎿  (no output)"]);
        assert_eq!(drawn(&outcome(&Outcome { text: "é".repeat(9000), error: false })).concat().matches('é').count(), RESULT_CHARS);
    }

    #[test]
    fn the_mode_line_names_the_mode_and_the_effort() {
        assert_eq!(drawn(&[mode(Mode::Plan, Some("high"), 60)]), ["  ⏸ plan mode on (shift+tab to cycle)     ● high · /effort"]);
        assert_eq!(drawn(&[mode(Mode::Manual, None, 60)]), ["  ? for shortcuts"]);
        assert_eq!(drawn(&[mode(Mode::Bypass, Some("high"), 40)]), ["  ⏵⏵ bypass permissions on (shift+tab to cycle)"], "a narrow terminal leaves the effort out");
    }
}
