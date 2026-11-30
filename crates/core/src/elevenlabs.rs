//! ElevenLabs text to speech, which reads an Orchestrator's or a Captain's message aloud when the
//! user presses Listen. The key stays where the account keeps its keys: the app sends the message's
//! text, and gets back the audio. The HTTP JSON is parsed here and never leaves the module.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

const API: &str = "https://api.elevenlabs.io";
/// Flash v2.5: about 100 ms to the first audio, Portuguese and English, half a credit a character.
pub const MODEL: &str = "eleven_flash_v2_5";
/// Speech is speech: 32 kbps mono MP3 keeps a long answer's audio small on the wire.
const FORMAT: &str = "mp3_22050_32";
/// The most characters one Listen speaks. A longer message is cut at the sentence before it.
pub const SPOKEN_MAX: usize = 5_000;
const CALL_WAIT: Duration = Duration::from_secs(60);
/// The most audio one answer may hold: 5,000 characters at 32 kbps is far less.
const AUDIO_MAX: usize = 8 * 1024 * 1024;
/// How much audio the cache keeps, newest first, so a second Listen costs nothing.
const CACHE_MAX: usize = 32 * 1024 * 1024;
/// The voice a fresh connection speaks with, when the account still has it: Rachel, a premade voice.
const DEFAULT_VOICE: &str = "21m00Tcm4TlvDq8ndO7r";

/// What the Connectors card shows of the ElevenLabs connection. The key is kept apart.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Account {
    /// The voice Listen speaks with.
    pub voice: String,
    pub voice_name: String,
    /// The key's last characters, as `…a1b2`.
    pub key_hint: String,
}

/// A voice of the account, as the card's picker lists it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Voice {
    pub id: String,
    pub name: String,
    /// What ElevenLabs says of it, as `pt, female, warm`. Empty when it says nothing.
    #[serde(default)]
    pub about: String,
}

/// One message read aloud.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Speech {
    /// The MP3, in base64.
    pub audio: String,
    pub mime: String,
    /// It came from the cache, so it cost nothing.
    #[serde(default)]
    pub cached: bool,
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(CALL_WAIT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("ElevenLabs: {e}"))
}

fn refused(status: reqwest::StatusCode, body: &[u8]) -> String {
    let said: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let why = said["detail"]["message"].as_str().or_else(|| said["detail"].as_str()).unwrap_or_default();
    let why = if why.is_empty() { String::new() } else { format!(": {}", why.chars().take(200).collect::<String>()) };
    match status.as_u16() {
        401 => format!("ElevenLabs refused the key{why}"),
        403 => format!("ElevenLabs refused this key's access{why}. A restricted key needs Text to Speech and Voices read access"),
        429 => format!("ElevenLabs is busy or the account ran out of credits{why}"),
        code => format!("ElevenLabs answered {code}{why}"),
    }
}

async fn read_body(mut response: reqwest::Response, max: usize) -> Result<Vec<u8>, String> {
    let mut bytes: Vec<u8> = vec![];
    while let Some(chunk) = response.chunk().await.map_err(|e| format!("ElevenLabs sent a bad response: {}", e.without_url()))? {
        if bytes.len() + chunk.len() > max {
            return Err(format!("ElevenLabs sent more than {} MB, which pinned does not read", max / (1024 * 1024)));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// The account's voices, its own first, as `GET /v2/voices` lists them.
pub async fn voices(key: &str) -> Result<Vec<Voice>, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("ElevenLabs needs an API key".into());
    }
    let response = client()?
        .get(format!("{API}/v2/voices?page_size=100"))
        .header("xi-api-key", key)
        .send()
        .await
        .map_err(|e| format!("ElevenLabs is unreachable: {}", e.without_url()))?;
    let status = response.status();
    let body = read_body(response, 4 * 1024 * 1024).await?;
    if !status.is_success() {
        return Err(refused(status, &body));
    }
    voices_from(&serde_json::from_slice(&body).unwrap_or(Value::Null))
}

/// The voices of a `GET /v2/voices` answer, the account's own before the premade ones.
pub fn voices_from(body: &Value) -> Result<Vec<Voice>, String> {
    let listed = body["voices"].as_array().ok_or("ElevenLabs sent a voice list that isn't one")?;
    let mut voices: Vec<(bool, Voice)> = listed
        .iter()
        .filter_map(|v| {
            let id = v["voice_id"].as_str().filter(|id| plain_id(id))?.to_owned();
            let name = v["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Unnamed voice").to_owned();
            let labels = &v["labels"];
            let about = ["language", "accent", "gender", "descriptive"]
                .iter()
                .filter_map(|k| labels[*k].as_str().map(str::trim).filter(|s| !s.is_empty()))
                .collect::<Vec<_>>()
                .join(", ");
            let premade = v["category"].as_str() == Some("premade");
            Some((premade, Voice { id, name, about }))
        })
        .collect();
    voices.sort_by_key(|(premade, _)| *premade);
    Ok(voices.into_iter().map(|(_, v)| v).collect())
}

/// A voice id as ElevenLabs writes it: letters and digits, so it is safe in a request path.
fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Checks the key by listing its voices before pinned keeps it, and picks the voice Listen starts
/// with: Rachel when the account has her, else its first voice.
pub async fn account(key: &str) -> Result<Account, String> {
    let key = key.trim();
    let voices = voices(key).await?;
    let voice = voices.iter().find(|v| v.id == DEFAULT_VOICE).or(voices.first()).ok_or("This ElevenLabs account has no voices: add one in ElevenLabs first")?;
    Ok(Account { voice: voice.id.clone(), voice_name: voice.name.clone(), key_hint: crate::account_copy::secret_tail(key) })
}

/// The account with `voice` as Listen's voice, once the key's voice list has it.
pub async fn with_voice(key: &str, account: &Account, voice: &str) -> Result<Account, String> {
    let voices = voices(key).await?;
    let picked = voices.iter().find(|v| v.id == voice.trim()).ok_or("That voice is not in this ElevenLabs account")?;
    Ok(Account { voice: picked.id.clone(), voice_name: picked.name.clone(), ..account.clone() })
}

static CACHE: Mutex<VecDeque<(String, Vec<u8>)>> = Mutex::new(VecDeque::new());

fn cache_key(key: &str, voice: &str, text: &str) -> String {
    let mut hash = Sha256::new();
    for part in [key, voice, MODEL, FORMAT, text] {
        hash.update(part.as_bytes());
        hash.update([0]);
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn cached(id: &str) -> Option<Vec<u8>> {
    let mut cache = CACHE.lock().unwrap();
    let at = cache.iter().position(|(k, _)| k == id)?;
    let entry = cache.remove(at)?;
    let audio = entry.1.clone();
    cache.push_front(entry);
    Some(audio)
}

fn remember(id: String, audio: Vec<u8>) {
    let mut cache = CACHE.lock().unwrap();
    cache.retain(|(k, _)| *k != id);
    cache.push_front((id, audio));
    while cache.iter().map(|(_, a)| a.len()).sum::<usize>() > CACHE_MAX {
        cache.pop_back();
    }
}

/// `message` read aloud in `account`'s voice: its words as `spoken_text` leaves them. The same
/// words in the same voice come from the cache and cost nothing.
pub async fn speak(key: &str, account: &Account, message: &str) -> Result<Speech, String> {
    let text = spoken_text(message);
    if text.is_empty() {
        return Err("This message has nothing to read aloud".into());
    }
    if !plain_id(&account.voice) {
        return Err("Pick a voice on the ElevenLabs card".into());
    }
    let id = cache_key(key.trim(), &account.voice, &text);
    let encode = |audio: &[u8], cached: bool| Speech { audio: base64::engine::general_purpose::STANDARD.encode(audio), mime: "audio/mpeg".into(), cached };
    if let Some(audio) = cached(&id) {
        return Ok(encode(&audio, true));
    }
    let response = client()?
        .post(format!("{API}/v1/text-to-speech/{}?output_format={FORMAT}", account.voice))
        .header("xi-api-key", key.trim())
        .json(&json!({ "text": text, "model_id": MODEL }))
        .send()
        .await
        .map_err(|e| format!("ElevenLabs is unreachable: {}", e.without_url()))?;
    let status = response.status();
    let audio = read_body(response, AUDIO_MAX).await?;
    if !status.is_success() {
        return Err(refused(status, &audio));
    }
    if audio.is_empty() {
        return Err("ElevenLabs sent no audio".into());
    }
    let speech = encode(&audio, false);
    remember(id, audio);
    Ok(speech)
}

/// What Listen says of a markdown message: its words, without code blocks, the quick-reply line,
/// link targets, bare addresses, table rules or markdown marks, on one line, cut at the sentence
/// before `SPOKEN_MAX` characters. An unclosed code fence swallows the rest, as it does on screen.
pub fn spoken_text(message: &str) -> String {
    let mut lines = vec![];
    for (i, part) in message.split("```").enumerate() {
        if i % 2 == 1 {
            continue;
        }
        for line in part.lines() {
            let line = line.trim();
            if line.starts_with("Opções: ") || line.starts_with("Options: ") {
                continue;
            }
            if line.starts_with('|') {
                let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).filter(|c| !c.is_empty()).collect();
                if cells.iter().all(|c| c.chars().all(|ch| matches!(ch, '-' | ':' | ' '))) {
                    continue;
                }
                lines.push(format!("{}.", cells.join(", ")));
                continue;
            }
            let line = line.trim_start_matches('#').trim_start_matches('>').trim_start();
            let line = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")).or_else(|| line.strip_prefix("+ ")).unwrap_or(line);
            lines.push(line.to_owned());
        }
    }
    let joined = without_links(&lines.join(" "));
    let words: String = joined.chars().filter(|c| !matches!(c, '*' | '_' | '`' | '~')).collect();
    let words = words.split_whitespace().filter(|w| !w.starts_with("http://") && !w.starts_with("https://")).collect::<Vec<_>>().join(" ");
    cut(&words)
}

/// `[text](target)` and `![text](target)` as their text alone.
fn without_links(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|i| open + i) else { break };
        let Some(end) = rest[close + 2..].find(')').map(|i| close + 2 + i) else { break };
        let before = rest[..open].strip_suffix('!').unwrap_or(&rest[..open]);
        out.push_str(before);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

fn cut(text: &str) -> String {
    if text.chars().count() <= SPOKEN_MAX {
        return text.to_owned();
    }
    let head: String = text.chars().take(SPOKEN_MAX).collect();
    match head.rfind(['.', '!', '?']) {
        Some(at) if at > SPOKEN_MAX / 2 => head[..=at].to_owned(),
        _ => head,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spoken_text_keeps_the_words_and_drops_code_links_tables_and_marks() {
        let message = "## Feito\n\nO **PR #12** está [aberto](https://github.com/a/b/pull/12).\n\n```rust\nfn main() {}\n```\n\n| Item | Estado |\n|---|:-:|\n| build | ok |\n\n- veja https://x.example/log\n> nota\n\nOpções: Mesclar | Esperar";
        assert_eq!(spoken_text(message), "Feito O PR #12 está aberto. Item, Estado. build, ok. veja nota");
        assert_eq!(spoken_text("antes ```\nsem fim"), "antes");
        assert_eq!(spoken_text("![logo](a.png) pronto"), "logo pronto");
        assert_eq!(spoken_text("```\nonly code\n```"), "");
    }

    #[test]
    fn a_long_message_is_cut_at_the_sentence_before_the_limit() {
        let sentence = "Uma frase curta de teste. ";
        let long = sentence.repeat(SPOKEN_MAX / sentence.len() + 10);
        let spoken = spoken_text(&long);
        assert!(spoken.chars().count() <= SPOKEN_MAX && spoken.ends_with('.'), "{}", spoken.len());
    }

    #[test]
    fn voices_from_lists_the_accounts_own_voices_first_and_skips_odd_ids() {
        let body = json!({ "voices": [
            { "voice_id": "21m00Tcm4TlvDq8ndO7r", "name": "Rachel", "category": "premade", "labels": { "accent": "american", "gender": "female" } },
            { "voice_id": "abc123", "name": "Camila", "category": "cloned", "labels": { "language": "pt" } },
            { "voice_id": "../x", "name": "Bad" },
        ] });
        let voices = voices_from(&body).unwrap();
        assert_eq!(
            voices,
            vec![
                Voice { id: "abc123".into(), name: "Camila".into(), about: "pt".into() },
                Voice { id: "21m00Tcm4TlvDq8ndO7r".into(), name: "Rachel".into(), about: "american, female".into() },
            ]
        );
        assert!(voices_from(&json!({ "detail": "nope" })).is_err());
    }

    #[test]
    fn the_cache_keys_on_the_key_voice_and_words_and_keeps_the_newest() {
        let a = cache_key("k1", "v", "olá");
        assert_ne!(a, cache_key("k2", "v", "olá"), "another key's audio is not this one's");
        assert_ne!(a, cache_key("k1", "w", "olá"));
        remember(a.clone(), vec![1, 2, 3]);
        assert_eq!(cached(&a), Some(vec![1, 2, 3]));
        remember("big".into(), vec![0; CACHE_MAX]);
        assert_eq!(cached(&a), None, "the oldest goes once the cache is full");
    }

    #[test]
    fn an_account_shows_the_key_hint_only() {
        let account = Account { voice: "v1".into(), voice_name: "Rachel".into(), key_hint: crate::account_copy::secret_tail("sk_secretkey1234") };
        let shown = serde_json::to_string(&account).unwrap();
        assert!(shown.contains("…1234") && !shown.contains("sk_secretkey1234"), "{shown}");
    }
}
