//! Why a turn failed. `agy` ends one whose API call failed as it ends any other, with the error as
//! the model's last message, so the reason is read from the step its session log ends with.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub text: String,
    /// The account's allowance is used up, until `resets` when `agy` says when.
    pub limit: bool,
    pub resets: Option<u64>,
}

/// The step type of an error in `agy`'s session log.
const ERROR_STEP: i64 = 17;
/// The error's text leads the step, and a stack trace follows.
const ERROR_BYTES: i64 = 16 << 10;

/// Where `agy`'s own words about an error start in the last message of a turn.
pub fn said(message: &str) -> Option<usize> {
    if message.starts_with('⚠') { Some(0) } else { message.rfind("\n⚠").map(|at| at + 1) }
}

/// The text of the error that ends the session log `log`.
pub fn logged(log: &Path) -> Option<String> {
    let db = rusqlite::Connection::open_with_flags(log, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let _ = db.busy_timeout(std::time::Duration::from_millis(200));
    let (kind, payload): (i64, Vec<u8>) =
        db.query_row("SELECT step_type, CAST(substr(step_payload, 1, ?1) AS BLOB) FROM steps ORDER BY idx DESC LIMIT 1", [ERROR_BYTES], |row| Ok((row.get(0)?, row.get(1)?))).ok()?;
    (kind == ERROR_STEP).then(|| String::from_utf8_lossy(&payload).into_owned())
}

/// What the error `text` says, at the Unix time `now`. `refused` is `agy`'s own word that the
/// allowance is used up.
pub fn of(text: &str, refused: bool, now: u64) -> Failure {
    let (code, message) = api_error(text).unwrap_or((None, plain(text)));
    let limit = refused || code == Some(429) || text.contains("reason:QUOTA_EXHAUSTED");
    let code = code.map(|c| format!("{c} ")).unwrap_or_default();
    let message = if message.is_empty() { "Antigravity stopped this turn because of an error.".to_owned() } else { message };
    Failure { text: format!("API Error: {code}{message}"), limit, resets: limit.then(|| resets(text, now)).flatten() }
}

/// `Error 429, Message: …, Status: …` or `STATUS (code 429): …`, as its code and message.
fn api_error(text: &str) -> Option<(Option<u32>, String)> {
    if let Some((_, rest)) = text.split_once(", Message: ") {
        let code = text.split_once(", Message: ")?.0.rsplit("Error ").next()?.parse().ok();
        return Some((code, rest.split(", Status: ").next()?.trim().to_owned()));
    }
    let (_, rest) = text.split_once(" (code ")?;
    let (code, message) = rest.split_once("): ")?;
    Some((code.parse().ok(), message.chars().take_while(|c| !c.is_control()).collect::<String>().trim().to_owned()))
}

/// The first line of an error in no known form.
fn plain(text: &str) -> String {
    let line = text.lines().map(|l| l.trim_start_matches('⚠').trim()).find(|l| !l.is_empty()).unwrap_or_default();
    line.chars().filter(|c| !c.is_control() && *c != '\u{fffd}').take(300).collect()
}

fn resets(text: &str, now: u64) -> Option<u64> {
    let after = |mark: &str| Some(text.split_once(mark)?.1.split(|c: char| c == ']' || c.is_whitespace() || c.is_control()).next()?.trim_end_matches('.'));
    let at = after("quotaResetTimeStamp:").and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()).map(|at| at.timestamp() as u64);
    at.or_else(|| ["quotaResetDelay:", "retryDelay:", "Resets in "].iter().find_map(|mark| duration(after(mark)?)).map(|secs| now + secs))
}

/// The seconds in a Go duration, such as `1h4m42.5s`, rounded up.
fn duration(text: &str) -> Option<u64> {
    let (mut secs, mut number) = (0.0, String::new());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '0'..='9' | '.' => number.push(c),
            'h' => secs += number.parse::<f64>().ok()? * 3600.0,
            'm' if chars.next_if_eq(&'s').is_some() => secs += number.parse::<f64>().ok()? / 1000.0,
            'm' => secs += number.parse::<f64>().ok()? * 60.0,
            's' => secs += number.parse::<f64>().ok()?,
            _ => return None,
        }
        if !matches!(c, '0'..='9' | '.') {
            number.clear();
        }
    }
    (secs > 0.0).then(|| secs.ceil() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_says_what_failed_and_when_a_limit_lifts() {
        let now = 1_000_000;
        let rows = [
            ("agent executor error: Error 400, Message: Request contains an invalid argument., Status: INVALID_ARGUMENT, Details: []", "API Error: 400 Request contains an invalid argument.", false, None),
            ("x\u{12}RESOURCE_EXHAUSTED (code 429): Individual quota reached. Resets in 4m42s.\u{1a}HTTP 429", "API Error: 429 Individual quota reached. Resets in 4m42s.", true, Some(now + 282)),
            ("RESOURCE_EXHAUSTED (code 429): Individual quota reached. Resets in 4m42s.", "API Error: 429 Individual quota reached. Resets in 4m42s.", true, Some(now + 282)),
            ("Error 429, Message: Quota exhausted., Status: RESOURCE_EXHAUSTED, Details: [map[quotaResetDelay:3600s quotaResetTimeStamp:2026-11-09T01:05:00Z] reason:QUOTA_EXHAUSTED]", "API Error: 429 Quota exhausted.", true, Some(1_794_186_300)),
            ("Error 429, Message: Slow down., Status: RESOURCE_EXHAUSTED, Details: [map[retryDelay:1h0m42.2s]]", "API Error: 429 Slow down.", true, Some(now + 3643)),
            ("⚠ something broke\nstack", "API Error: something broke", false, None),
            ("", "API Error: Antigravity stopped this turn because of an error.", false, None),
        ];
        for (text, said, limit, resets) in rows {
            assert_eq!(of(text, false, now), Failure { text: said.into(), limit, resets }, "{text}");
        }
        assert!(of("", true, now).limit, "agy refused the turn over its allowance");
    }

    #[test]
    fn the_words_about_an_error_come_after_the_model_s() {
        let cut = |message: &'static str| said(message).map(|at| message.split_at(at));
        assert_eq!([cut("⚠ broke"), cut("Let me look.\n⚠ broke"), cut("\n⚠ broke"), cut("It says ⚠.")], [Some(("", "⚠ broke")), Some(("Let me look.\n", "⚠ broke")), Some(("\n", "⚠ broke")), None]);
    }

    #[test]
    fn only_an_error_that_ends_the_log_counts() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("s.db");
        let db = rusqlite::Connection::open(&file).unwrap();
        db.execute_batch("CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, step_payload BLOB); INSERT INTO steps VALUES (1, 17, 'Error 500');").unwrap();
        assert_eq!(logged(&file).as_deref(), Some("Error 500"));
        db.execute("INSERT INTO steps VALUES (2, 15, 'fine')", []).unwrap();
        assert_eq!(logged(&file), None);
        assert_eq!(logged(&dir.path().join("missing.db")), None);
    }
}
