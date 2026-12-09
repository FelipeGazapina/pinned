//! What looks like a key or a password in a line of text, so it never leaves the machine in a file
//! the orchestrator reads, and never reaches a card on Needs you.

/// The prefixes of tokens: one at the start of a word, then `KEY_CHARS` key characters or more,
/// is a token. `sk-` covers OpenAI's and Anthropic's `sk-ant-`, `oc_sk_` pinned's limited keys.
const TOKEN_PREFIXES: [&str; 8] = ["ghp_", "github_pat_", "sk-", "oc_sk_", "AKIA", "xoxa-", "xoxb-", "xoxp-"];

/// How many key characters follow a prefix at least, so `sk-short` and `task-5052` stay text.
const KEY_CHARS: usize = 16;

/// The labels whose value is a password, in any case: `senha: hunter2`.
const PASSWORD_LABELS: [&str; 2] = ["password", "senha"];

/// Whether a line holds what looks like a token, a key or a password. A heuristic: a password with
/// no label, or a key shorter than `KEY_CHARS`, passes.
pub fn secret_line(line: &str) -> bool {
    line.contains("PRIVATE KEY-----") || word_starts(line).any(|rest| token(rest) || bearer(rest) || password(rest)) || url_password(line)
}

/// The rest of `line` from each start of a word: a character that follows no letter, digit or `_`.
fn word_starts(line: &str) -> impl Iterator<Item = &str> {
    line.char_indices().filter(move |&(i, c)| c.is_alphanumeric() && !line[..i].chars().next_back().is_some_and(|b| b.is_alphanumeric() || b == '_')).map(move |(i, _)| &line[i..])
}

/// How many key characters `text` starts with.
fn key_run(text: &str, key: impl Fn(char) -> bool) -> usize {
    text.chars().take_while(|&c| key(c)).count()
}

fn token(rest: &str) -> bool {
    TOKEN_PREFIXES.iter().any(|p| rest.strip_prefix(p).is_some_and(|key| key_run(key, |c| c.is_ascii_alphanumeric() || c == '_' || c == '-') >= KEY_CHARS))
}

/// `Bearer ` and a token, which may be a JWT or base64.
fn bearer(rest: &str) -> bool {
    let Some(head) = rest.get(..7) else { return false };
    head.eq_ignore_ascii_case("bearer ") && key_run(rest[7..].trim_start(), |c| c.is_ascii_alphanumeric() || "-_.~+/=".contains(c)) >= KEY_CHARS
}

/// A password label, `:` or `=`, and a value.
fn password(rest: &str) -> bool {
    PASSWORD_LABELS.iter().any(|label| {
        let Some(after) = rest.get(..label.len()).filter(|head| head.eq_ignore_ascii_case(label)).map(|_| &rest[label.len()..]) else { return false };
        let after = after.trim_start();
        after.strip_prefix([':', '=']).is_some_and(|value| value.trim_start().chars().next().is_some_and(|c| !c.is_whitespace()))
    })
}

/// A URL with a password: `scheme://user:pass@host`.
fn url_password(line: &str) -> bool {
    line.split("://").skip(1).any(|rest| {
        let auth = rest.split(['/', ' ', '"', '\'']).next().unwrap_or("");
        auth.contains('@') && auth.split('@').next().is_some_and(|cred| cred.contains(':'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shared_case_is_refused_or_passed() {
        let cases: serde_json::Value = serde_json::from_str(include_str!("secrets_cases.json")).unwrap();
        let lines = |key: &str| -> Vec<String> { cases[key].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_owned()).collect() };
        let missed: Vec<String> = lines("refuse").into_iter().filter(|l| !secret_line(l)).collect();
        let flagged: Vec<String> = lines("pass").into_iter().filter(|l| secret_line(l)).collect();
        assert_eq!((missed, flagged), (vec![], vec![]), "(must refuse but passed, must pass but refused)");
    }
}
