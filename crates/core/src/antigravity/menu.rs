//! The menus a session waits on, drawn and answered as Claude Code's are. The app reads them off
//! the screen (`menuOn` in ui/terminal-menu.js) and answers with keys.

use super::keys::Key;
use super::screen::{block, Line, ACCENT, BOLD, DIM, TAB};
use super::tools::{self, Call};
use serde_json::{json, Map, Value};
use std::path::Path;

fn choices(labels: &[String], at: usize) -> Vec<Line> {
    let line = |(i, label): (usize, &String)| {
        let (mark, color) = if i == at { ("❯", ACCENT) } else { (" ", "") };
        Line::of(format!(" {mark} {}. ", i + 1), color).and(label.as_str(), color)
    };
    labels.iter().enumerate().map(line).collect()
}

fn stepped(at: usize, len: usize, key: &Key) -> usize {
    match key {
        Key::Up => at.checked_sub(1).unwrap_or(len - 1),
        Key::Down => (at + 1) % len,
        _ => at,
    }
}

/// The option whose number was typed.
fn digit(text: &str, len: usize) -> Option<usize> {
    text.parse::<usize>().ok().filter(|n| text.len() == 1 && (1..=len).contains(n)).map(|n| n - 1)
}

/// `text` between dashed rules, of which `room` rows are shown: its start and its end, so that a long
/// command hides neither what it runs nor what it runs last.
fn boxed(text: &str, cols: usize, room: usize) -> Vec<Line> {
    let dashes = Line::of("╌".repeat(cols), DIM);
    let mut rows: Vec<Line> = text.lines().flat_map(|l| Line::from(format!(" {l}").as_str()).wrapped(cols, 5)).collect();
    let hidden = rows.len().saturating_sub(room);
    if hidden > 0 {
        let from = room - room / 3;
        rows.splice(from..from + hidden, [Line::of(format!(" … {hidden} more lines"), DIM)]);
    }
    std::iter::once(dashes.clone()).chain(rows).chain([dashes]).collect()
}

/// One choice to make before a session starts, under what it is about.
pub struct Pick {
    about: Vec<String>,
    options: Vec<String>,
    at: usize,
}

impl Pick {
    pub fn new(about: Vec<String>, options: &[&str]) -> Pick {
        Pick { about, options: options.iter().map(|label| label.to_string()).collect(), at: 0 }
    }

    pub fn draw(&self, cols: usize) -> Vec<Line> {
        let mut lines = vec![Line::of("─".repeat(cols), ACCENT)];
        lines.extend(self.about.iter().flat_map(|text| block(" ", text, "")));
        lines.extend(choices(&self.options, self.at));
        lines.push(Line::of(" Enter to confirm · Esc to cancel", DIM));
        lines
    }

    /// The option picked, or None inside when the user dismissed the menu.
    pub fn key(&mut self, key: &Key) -> Option<Option<usize>> {
        match key {
            Key::Esc | Key::Ctrl('c') => return Some(None),
            Key::Enter => return Some(Some(self.at)),
            Key::Text(text) => return digit(text, self.options.len()).map(Some),
            _ => self.at = stepped(self.at, self.options.len(), key),
        }
        None
    }
}

/// Whether a call may run.
pub struct Permission {
    title: String,
    about: String,
    detail: String,
    question: String,
    /// What "don't ask again" covers, where that is on offer.
    pub again: Option<Again>,
    at: usize,
    /// The words typed beside Yes or No, once Tab opened a line for them.
    note: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Again {
    /// Every later edit in the project.
    Edits,
    /// The same command.
    Command(String),
    /// Every call of a tool.
    Tool(String),
}

impl Again {
    /// Whether the user already answered for `call`. Edits have a mode of their own.
    pub fn covers(&self, call: &Call) -> bool {
        match self {
            Again::Edits => false,
            Again::Command(command) => call.name == "Bash" && call.input["command"] == command.as_str(),
            Again::Tool(name) => call.name == *name,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Permitted {
    Yes { note: String },
    Always(Again),
    No { note: String },
    Dismissed,
}

impl Permission {
    pub fn new(call: &Call, cwd: &Path) -> Permission {
        let field = |key: &str| call.input[key].as_str().unwrap_or_default().to_owned();
        let near = |file: &str| Path::new(file).strip_prefix(cwd).map_or(file.to_owned(), |f| f.display().to_string());
        let file = near(&field("file_path"));
        let diff = |old: &str, new: &str| old.lines().map(|l| format!("- {l}")).chain(new.lines().map(|l| format!("+ {l}"))).collect::<Vec<_>>().join("\n");
        let same = Again::Tool(call.name.clone());
        let proceed = "Do you want to proceed?".to_owned();
        let (title, about, detail, question, again) = match call.name.as_str() {
            "Bash" => {
                let command = field("command");
                ("Bash command".into(), field("description"), command.clone(), proceed, Again::Command(command))
            }
            "Edit" => ("Edit file".into(), file.clone(), diff(&field("old_string"), &field("new_string")), format!("Do you want to make this edit to {file}?"), Again::Edits),
            "Write" => (if call.input["append"] == true { "Append to file" } else { "Write file" }.into(), file.clone(), field("content"), format!("Do you want to make this edit to {file}?"), Again::Edits),
            "Read" => ("Read file".into(), String::new(), file, proceed, same),
            name => ("Tool use".into(), String::new(), format!("{name} {}", serde_json::to_string_pretty(&call.input).unwrap_or_default()), proceed, same),
        };
        let title = if call.agent.is_some() { format!("{title} · a subagent asks") } else { title };
        Permission { title, about, detail, question, again: Some(again), at: 0, note: None }
    }

    fn choices(&self) -> Vec<String> {
        let noted = |i: usize, label: &str| match &self.note {
            Some(note) if self.at == i => format!("{label}, {note}"),
            _ => label.to_owned(),
        };
        let again = self.again.as_ref().map(|again| match again {
            Again::Edits => "Yes, allow all edits during this session".into(),
            Again::Command(_) => "Yes, and don't ask again for this command during this session".into(),
            Again::Tool(name) => format!("Yes, and don't ask again for {name} during this session"),
        });
        let no = noted(1 + usize::from(again.is_some()), "No");
        [Some(noted(0, "Yes")), again, Some(no)].into_iter().flatten().collect()
    }

    fn at_always(&self) -> bool {
        self.at == 1 && self.again.is_some()
    }

    pub fn draw(&self, cols: usize, rows: usize) -> Vec<Line> {
        let mut lines = vec![Line::of("─".repeat(cols), ACCENT), Line::of(format!(" {}", self.title), BOLD)];
        lines.extend(block(" ", &self.about, DIM));
        lines.extend(boxed(&self.detail, cols, rows.saturating_sub(14).max(3)));
        lines.push(Line::from(format!(" {}", self.question).as_str()));
        lines.extend(choices(&self.choices(), self.at));
        let amend = if self.note.is_none() && !self.at_always() { " · Tab to amend" } else { "" };
        lines.push(Line::of(format!(" Esc to cancel{amend}"), DIM));
        lines
    }

    pub fn key(&mut self, key: &Key) -> Option<Permitted> {
        match key {
            Key::Esc | Key::Ctrl('c') => return Some(Permitted::Dismissed),
            Key::Tab if !self.at_always() => self.note = Some(String::new()),
            Key::Text(text) => match &mut self.note {
                Some(note) => note.push_str(text),
                None => {
                    self.at = digit(text, self.choices().len())?;
                    return self.answer();
                }
            },
            Key::Backspace => drop(self.note.as_mut().and_then(String::pop)),
            Key::Enter => return self.answer(),
            Key::Up | Key::Down => (self.at, self.note) = (stepped(self.at, self.choices().len(), key), None),
            _ => {}
        }
        None
    }

    fn answer(&mut self) -> Option<Permitted> {
        let note = self.note.take().unwrap_or_default().trim().to_owned();
        Some(match (self.at, self.again.take()) {
            (0, _) => Permitted::Yes { note },
            (1, Some(again)) => Permitted::Always(again),
            _ => Permitted::No { note },
        })
    }
}

/// Whether the plan a turn ended with is carried out.
pub struct Plan {
    accept: &'static str,
    at: usize,
    note: String,
}

#[derive(Debug, PartialEq)]
pub enum Planned {
    Accept,
    Manual,
    Keep,
    Change(String),
}

impl Plan {
    pub fn new(bypass: bool) -> Plan {
        Plan { accept: if bypass { "Yes, and bypass permissions" } else { "Yes, and auto-accept edits" }, at: 0, note: String::new() }
    }

    pub fn draw(&self, cols: usize) -> Vec<Line> {
        let change = if self.note.is_empty() { "Tell Antigravity what to change" } else { &self.note };
        let list = [self.accept, "Yes, and manually approve edits", "No, keep planning", change].map(str::to_owned);
        let mut lines = vec![Line::of("─".repeat(cols), ACCENT), " The plan is ready.".into(), " Would you like to proceed?".into()];
        lines.extend(choices(&list, self.at));
        lines.push(Line::of(" Esc to cancel", DIM));
        lines
    }

    pub fn key(&mut self, key: &Key) -> Option<Planned> {
        match key {
            Key::Esc | Key::Ctrl('c') => return Some(Planned::Keep),
            Key::Text(text) if self.at == 3 => self.note.push_str(text),
            Key::Text(text) => {
                self.at = digit(text, 4)?;
                return self.answer();
            }
            Key::Backspace if self.at == 3 => drop(self.note.pop()),
            Key::Enter => return self.answer(),
            _ => self.at = stepped(self.at, 4, key),
        }
        None
    }

    fn answer(&self) -> Option<Planned> {
        match self.at {
            0 => Some(Planned::Accept),
            1 => Some(Planned::Manual),
            2 => Some(Planned::Keep),
            _ => Some(Planned::Change(self.note.trim().to_owned())).filter(|_| !self.note.trim().is_empty()),
        }
    }
}

/// The questions of one form `agy` asks, a tab each, and a last one that reviews the answers.
pub struct Questions {
    asked: Vec<Question>,
    /// The tab shown, one past the last question for the review.
    tab: usize,
    at: usize,
}

struct Choice {
    value: String,
    label: String,
}

struct Question {
    key: String,
    text: String,
    header: String,
    options: Vec<Choice>,
    multi: bool,
    picked: Vec<usize>,
    other: String,
}

impl Question {
    fn answered(&self) -> bool {
        !self.picked.is_empty() || !self.other.trim().is_empty()
    }

    /// The answer in the words the user saw.
    fn said(&self) -> String {
        let other = self.other.trim();
        self.picked.iter().map(|i| self.options[*i].label.as_str()).chain((!other.is_empty()).then_some(other)).collect::<Vec<_>>().join(", ")
    }

    fn choices(&self) -> Vec<String> {
        let tick = |on: bool| match (self.multi, on) {
            (true, true) => "[✔] ",
            (true, false) => "[ ] ",
            _ => "",
        };
        let done = |on: bool| if !self.multi && on { " ✔" } else { "" };
        let other = if self.other.is_empty() { "Type something.".into() } else { self.other.clone() };
        let picked = |i: usize| self.picked.contains(&i);
        let listed = self.options.iter().enumerate().map(|(i, choice)| format!("{}{}{}", tick(picked(i)), choice.label, done(picked(i))));
        listed.chain([format!("{}{other}", tick(!self.other.is_empty()))]).collect()
    }
}

impl Questions {
    /// The form of an `elicitation/create` request: a property per question, with its options under
    /// `oneOf`, or `items.anyOf` when several may be picked, and `<question>_other` for free text.
    pub fn of(schema: &Value) -> Option<Questions> {
        let properties = schema["properties"].as_object()?;
        let asked: Vec<Question> = properties
            .iter()
            .filter(|(key, _)| !key.strip_suffix("_other").is_some_and(|q| properties.contains_key(q)))
            .map(|(key, asked)| {
                let multi = asked["type"] == "array";
                let options = if multi { &asked["items"]["anyOf"] } else { &asked["oneOf"] };
                let text = asked["title"].as_str().or(asked["description"].as_str()).unwrap_or(key).to_owned();
                let option = |o: &Value| Some(Choice { value: o["const"].as_str()?.to_owned(), label: o["title"].as_str().or(o["const"].as_str())?.to_owned() });
                Question {
                    key: key.clone(),
                    header: tools::header(&text),
                    text,
                    options: options.as_array().into_iter().flatten().filter_map(option).collect(),
                    multi,
                    picked: vec![],
                    other: String::new(),
                }
            })
            .collect();
        (!asked.is_empty()).then_some(Questions { asked, tab: 0, at: 0 })
    }

    /// Whether the questions are drawn under a row of tabs, with a review at its end.
    fn tabbed(&self) -> bool {
        self.asked.len() > 1 || self.asked[0].multi
    }

    pub fn draw(&self, cols: usize) -> Vec<Line> {
        let mut lines = vec![Line::of("─".repeat(cols), ACCENT)];
        if self.tabbed() {
            let mut row = Line::from("← ");
            for (i, q) in self.asked.iter().enumerate() {
                let mark = if q.answered() { "☒" } else { "☐" };
                row = row.and(" ", "").and(format!("{mark} {}", q.header), if i == self.tab { TAB } else { "" }).and(" ", "");
            }
            lines.push(row.and(" ", "").and("✔ Submit", if self.tab == self.asked.len() { TAB } else { "" }).and("  →", ""));
        } else {
            lines.push(Line::of(format!(" ☐ {}", self.asked[0].header), BOLD));
        }
        lines.push(Line::default());
        let hint = match self.asked.get(self.tab) {
            Some(q) => {
                lines.extend(block("", &q.text, BOLD));
                lines.push(Line::default());
                lines.extend(choices(&q.choices(), self.at));
                if self.tabbed() { "Enter to select · Tab/Arrow keys to navigate · Esc to cancel" } else { "Enter to select · Esc to cancel" }
            }
            None => {
                lines.push(Line::of("Review your answers", BOLD));
                lines.extend(self.asked.iter().filter(|q| q.answered()).flat_map(|q| [Line::from(format!(" ● {}", q.text).as_str()), Line::of(format!("   → {}", q.said()), ACCENT)]));
                if self.asked.iter().any(|q| !q.answered()) {
                    lines.push(Line::of(" Not every question has an answer.", DIM));
                }
                lines.push("Ready to submit your answers?".into());
                lines.extend(choices(&["Submit answers".into(), "Cancel".into()], self.at));
                "Enter to select · Esc to cancel"
            }
        };
        lines.push(Line::default());
        lines.push(Line::of(hint, DIM));
        lines
    }

    /// The form's answers, or None inside when the user dismissed them.
    pub fn key(&mut self, key: &Key) -> Option<Option<Value>> {
        if matches!(key, Key::Esc | Key::Ctrl('c')) {
            return Some(None);
        }
        match key {
            Key::Right | Key::Tab if self.tabbed() => return self.go((self.tab + 1).min(self.asked.len())),
            Key::Left | Key::BackTab if self.tabbed() => return self.go(self.tab.saturating_sub(1)),
            _ => {}
        }
        let Some(q) = self.asked.get_mut(self.tab) else {
            return match (key, self.at) {
                (Key::Enter, 0) => Some(Some(self.form())),
                (Key::Enter, _) => Some(None),
                _ => {
                    self.at = stepped(self.at, 2, key);
                    None
                }
            };
        };
        let free = q.options.len();
        match key {
            Key::Text(text) if self.at == free => {
                q.other.push_str(&text.replace('\n', " "));
                if !q.multi {
                    q.picked.clear();
                }
            }
            Key::Backspace if self.at == free => drop(q.other.pop()),
            Key::Text(text) if text == " " => return self.pick(),
            Key::Text(text) => {
                self.at = digit(text, free + 1)?;
                return if self.at == free { None } else { self.pick() };
            }
            Key::Enter => return self.pick(),
            _ => self.at = stepped(self.at, free + 1, key),
        }
        None
    }

    fn go(&mut self, tab: usize) -> Option<Option<Value>> {
        (self.tab, self.at) = (tab, 0);
        None
    }

    /// Takes the option the cursor is on. One that answers its question goes on to the next.
    fn pick(&mut self) -> Option<Option<Value>> {
        let (at, tab) = (self.at, self.tab);
        let q = &mut self.asked[tab];
        match (q.multi, at == q.options.len()) {
            (true, false) => {
                match q.picked.iter().position(|p| *p == at) {
                    Some(on) => drop(q.picked.remove(on)),
                    None => q.picked.push(at),
                }
                q.picked.sort_unstable();
                return None;
            }
            (_, true) if q.other.trim().is_empty() => return None,
            (true, true) => {}
            (false, true) => q.picked.clear(),
            (false, false) => (q.picked, q.other) = (vec![at], String::new()),
        }
        if self.tabbed() { self.go(tab + 1) } else { Some(Some(self.form())) }
    }

    fn form(&self) -> Value {
        let mut form = Map::new();
        for q in &self.asked {
            let picked: Vec<&str> = q.picked.iter().map(|i| q.options[*i].value.as_str()).collect();
            match (q.multi, picked.first()) {
                (_, None) => {}
                (true, _) => drop(form.insert(q.key.clone(), json!(picked))),
                (false, Some(one)) => drop(form.insert(q.key.clone(), json!(one))),
            }
            if !q.other.trim().is_empty() {
                form.insert(format!("{}_other", q.key), json!(q.other.trim()));
            }
        }
        Value::Object(form)
    }

    /// The answers as Claude Code words them for the model, which the thread shows.
    pub fn said(&self) -> String {
        let pairs: Vec<String> = self.asked.iter().filter(|q| q.answered()).map(|q| format!("\"{}\"=\"{}\"", q.text, q.said())).collect();
        format!("Your questions have been answered: {}. You can now continue with these answers in mind.", pairs.join(", "))
    }

    /// Renders these questions in Claude Code's `AskUserQuestion` `tool_input` schema.
    pub fn to_claude_input(&self) -> Value {
        let questions: Vec<Value> = self
            .asked
            .iter()
            .map(|q| {
                json!({
                    "question": q.text,
                    "header": q.header,
                    "multiSelect": q.multi,
                    "options": q.options.iter().map(|o| json!({ "label": o.label })).collect::<Vec<_>>(),
                })
            })
            .collect();
        json!({ "questions": questions })
    }
}

#[cfg(test)]
mod tests {
    use super::super::screen::{tests::Term, Screen};
    use super::*;

    /// The lines of a menu on a terminal, with the row the app finds its first option on.
    fn shown(lines: Vec<Line>) -> (Vec<String>, Option<usize>) {
        let term = Term::new(60, 24);
        Screen::new(Box::new(term.clone()), (60, 24)).draw(&[], &lines);
        let lines: Vec<String> = term.lines().iter().map(|l| l.trim_end().to_owned()).collect();
        let top = crate::menu_watch::menu_top(&lines);
        (lines.into_iter().filter(|l| !l.is_empty()).collect(), top)
    }

    fn type_in(text: &str) -> Key {
        Key::Text(text.into())
    }

    fn bash(command: &str) -> Call {
        Call { id: "t".into(), agent: None, name: "Bash".into(), input: json!({ "command": command, "description": "Delete the build" }) }
    }

    #[test]
    fn a_permission_is_drawn_as_the_app_reads_it_and_answered_with_its_keys() {
        let mut ask = Permission::new(&bash("rm -rf build\necho done"), Path::new("/w"));
        let (lines, top) = shown(ask.draw(60, 24));
        let dashes = "╌".repeat(60);
        assert_eq!(
            lines,
            [
                &"─".repeat(60),
                " Bash command",
                " Delete the build",
                &dashes,
                " rm -rf build",
                " echo done",
                &dashes,
                " Do you want to proceed?",
                " ❯ 1. Yes",
                "   2. Yes, and don't ask again for this command during this",
                "     session",
                "   3. No",
                " Esc to cancel · Tab to amend",
            ]
        );
        assert_eq!(top, Some(8));
        assert_eq!([Key::Down, Key::Down, Key::Tab, type_in("use trash")].iter().find_map(|k| ask.key(k)), None);
        let (lines, _) = shown(ask.draw(60, 24));
        assert_eq!(lines[11..], [" ❯ 3. No, use trash", " Esc to cancel"]);
        assert_eq!(ask.key(&Key::Enter), Some(Permitted::No { note: "use trash".into() }));
        assert_eq!(Permission::new(&bash("ls"), Path::new("/w")).key(&Key::Enter), Some(Permitted::Yes { note: String::new() }));
        assert_eq!(Permission::new(&bash("ls"), Path::new("/w")).key(&type_in("2")), Some(Permitted::Always(Again::Command("ls".into()))));
        assert_eq!(Permission::new(&bash("ls"), Path::new("/w")).key(&Key::Esc), Some(Permitted::Dismissed));

        let once = || Permission { again: None, ..Permission::new(&bash("ls"), Path::new("/w")) };
        assert_eq!(shown(once().draw(60, 24)).0[7..], [" ❯ 1. Yes", "   2. No", " Esc to cancel · Tab to amend"]);
        assert_eq!([type_in("3"), type_in("2")].iter().find_map(|k| once().key(k)), Some(Permitted::No { note: String::new() }));
        let mut no = once();
        assert_eq!([Key::Down, Key::Tab, type_in("why?"), Key::Enter].iter().find_map(|k| no.key(k)), Some(Permitted::No { note: "why?".into() }));
    }

    #[test]
    fn an_edit_shows_what_changes_and_a_long_one_is_cut() {
        let edit = Call { id: "t".into(), agent: None, name: "Edit".into(), input: json!({ "file_path": "/w/a.txt", "old_string": "one", "new_string": "two" }) };
        let (lines, _) = shown(Permission::new(&edit, Path::new("/w")).draw(60, 24));
        assert_eq!(lines[1..9], [" Edit file", " a.txt", &"╌".repeat(60), " - one", " + two", &"╌".repeat(60), " Do you want to make this edit to a.txt?", " ❯ 1. Yes"]);
        let long = Call { name: "Write".into(), input: json!({ "file_path": "/w/b.txt", "content": "x\n".repeat(99), "append": true }), ..edit };
        let (lines, top) = shown(Permission::new(&long, Path::new("/w")).draw(60, 24));
        assert!(top.is_some() && lines[1] == " Append to file" && lines.contains(&" … 89 more lines".to_owned()), "{lines:?}");
    }

    #[test]
    fn a_plan_is_accepted_kept_or_changed() {
        let (lines, top) = shown(Plan::new(false).draw(60));
        assert_eq!(lines[1..], [" The plan is ready.", " Would you like to proceed?", " ❯ 1. Yes, and auto-accept edits", "   2. Yes, and manually approve edits", "   3. No, keep planning", "   4. Tell Antigravity what to change", " Esc to cancel"]);
        assert_eq!(top, Some(3));
        let answer = |keys: &[Key]| {
            let mut plan = Plan::new(false);
            keys.iter().find_map(|k| plan.key(k))
        };
        assert_eq!(answer(&[Key::Enter]), Some(Planned::Accept));
        assert_eq!(answer(&[Key::Down, Key::Enter]), Some(Planned::Manual));
        assert_eq!(answer(&[Key::Up, Key::Enter, type_in("smaller"), Key::Enter]), Some(Planned::Change("smaller".into())));
        assert_eq!(answer(&[Key::Esc]), Some(Planned::Keep));
    }

    fn form() -> Questions {
        Questions::of(&json!({ "type": "object", "properties": {
            "q1": { "type": "string", "title": "Which color?", "oneOf": [{ "const": "1", "title": "Blue" }, { "const": "2", "title": "Green" }] },
            "q1_other": { "type": "string", "title": "Other" },
            "q2": { "type": "array", "title": "Which sizes?", "items": { "anyOf": [{ "const": "1", "title": "S" }, { "const": "2", "title": "M" }] } },
            "q2_other": { "type": "string", "title": "Other" },
        } }))
        .unwrap()
    }

    #[test]
    fn a_set_of_questions_is_answered_tab_by_tab_and_reviewed() {
        let mut asked = form();
        let (lines, top) = shown(asked.draw(60));
        assert_eq!(lines[1..], ["←  ☐ Which color  ☐ Which sizes  ✔ Submit  →", "Which color?", " ❯ 1. Blue", "   2. Green", "   3. Type something.", "Enter to select · Tab/Arrow keys to navigate · Esc to cancel"]);
        assert_eq!(top, Some(5));
        assert_eq!([Key::Down, Key::Enter].iter().find_map(|k| asked.key(k)), None);
        assert_eq!([type_in(" "), Key::Down, Key::Down, type_in("XXL")].iter().find_map(|k| asked.key(k)), None);
        let (lines, _) = shown(asked.draw(60));
        assert_eq!(lines[1..6], ["←  ☒ Which color  ☒ Which sizes  ✔ Submit  →", "Which sizes?", "   1. [✔] S", "   2. [ ] M", " ❯ 3. [✔] XXL"]);
        assert_eq!(asked.key(&Key::Right), None);
        let (lines, top) = shown(asked.draw(60));
        assert_eq!(lines[2..8], ["Review your answers", " ● Which color?", "   → Green", " ● Which sizes?", "   → S, XXL", "Ready to submit your answers?"]);
        assert!(top.is_some());
        assert_eq!(asked.key(&Key::Enter), Some(Some(json!({ "q1": "2", "q2": ["1"], "q2_other": "XXL" }))));
        assert_eq!(asked.said(), "Your questions have been answered: \"Which color?\"=\"Green\", \"Which sizes?\"=\"S, XXL\". You can now continue with these answers in mind.");
        assert_eq!(form().key(&Key::Esc), Some(None));
    }

    #[test]
    fn words_of_the_user_s_own_take_the_place_of_the_option_they_picked() {
        let mut asked = form();
        let keys = [Key::Enter, Key::Left, Key::Up, type_in("Red"), Key::Right, Key::Right, Key::Enter];
        assert_eq!(keys.iter().find_map(|k| asked.key(k)), Some(Some(json!({ "q1_other": "Red" }))));
    }

    #[test]
    fn the_tab_shown_is_the_one_on_a_background() {
        let mut asked = form();
        asked.key(&Key::Right);
        let term = Term::new(60, 24);
        Screen::new(Box::new(term.clone()), (60, 24)).draw(&[], &asked.draw(60));
        let parser = term.0.lock().unwrap();
        let marked: Vec<u16> = (0..60).filter(|x| parser.screen().cell(1, *x).is_some_and(|c| matches!(c.contents().as_str(), "☐" | "☒" | "✔") && c.bgcolor() != vt100::Color::Default)).collect();
        assert_eq!(marked, [18]);
    }

    #[test]
    fn one_question_is_answered_in_one_step_or_in_the_users_words() {
        let one = || Questions::of(&json!({ "properties": { "q1": { "type": "string", "title": "Ship it?", "oneOf": [{ "const": "1", "title": "Now" }, { "const": "2", "title": "Later" }] }, "q1_other": {} } })).unwrap();
        let (lines, _) = shown(one().draw(60));
        assert_eq!(lines[1..4], [" ☐ Ship it", "Ship it?", " ❯ 1. Now"]);
        assert_eq!(one().key(&Key::Enter), Some(Some(json!({ "q1": "1" }))));
        let mut asked = one();
        assert_eq!([Key::Up, type_in("after lunch"), Key::Enter].iter().find_map(|k| asked.key(k)), Some(Some(json!({ "q1_other": "after lunch" }))));
    }
}
