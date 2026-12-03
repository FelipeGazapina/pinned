//! ElevenLabs text to speech, which reads an Orchestrator's or a Captain's message aloud when the
//! user presses Listen, and speaks the text an agent sends with `elevenlabs_speak`. The key stays
//! where the account keeps its keys: the caller sends the text and gets back the audio, which an
//! agent's machine keeps as a file. The HTTP JSON is parsed here and never leaves the module.

use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::Write;
use std::path::{Path, PathBuf};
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

/// A `Speech` kept as a file, which is all an agent hears of it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    /// How long it plays, to the hundredth.
    pub seconds: f64,
    pub cached: bool,
}

impl Speech {
    /// Writes the MP3 to a new file in `dir`, which only this user may read.
    pub fn save(&self, dir: &Path) -> Result<Saved, String> {
        let audio = base64::engine::general_purpose::STANDARD.decode(&self.audio).map_err(|_| "ElevenLabs audio arrived damaged")?;
        let seconds = mp3_seconds(&audio).ok_or("ElevenLabs sent audio that is not an MP3")?;
        let unsaved = |e: std::io::Error| format!("could not save the audio in {}: {e}", dir.display());
        let mut file = tempfile::Builder::new().prefix("speech-").suffix(".mp3").tempfile_in(dir).map_err(unsaved)?;
        file.write_all(&audio).map_err(unsaved)?;
        let (_, path) = file.keep().map_err(|e| unsaved(e.error))?;
        Ok(Saved { path, seconds: (seconds * 100.0).round() / 100.0, cached: self.cached })
    }
}

/// How long the MP3 `audio` plays, counted over its Layer III frames. None when it holds none.
fn mp3_seconds(audio: &[u8]) -> Option<f64> {
    let mut at = id3_length(audio);
    let mut seconds = 0.0;
    while let Some(header) = audio.get(at..).and_then(|rest| rest.first_chunk::<4>()) {
        match mp3_frame(*header) {
            Some((bytes, plays)) => {
                seconds += plays;
                at += bytes;
            }
            None => at += 1,
        }
    }
    (seconds > 0.0).then_some(seconds)
}

/// The bytes of the ID3v2 tag in front of `audio`, 0 without one. Its own bytes can look like a frame.
fn id3_length(audio: &[u8]) -> usize {
    match audio.first_chunk::<10>() {
        Some([b'I', b'D', b'3', _, _, flags, size @ ..]) => {
            let body = size.iter().fold(0, |length, byte| (length << 7) | usize::from(byte & 0x7f));
            let footer = if flags & 0x10 != 0 { 10 } else { 0 };
            10 + body + footer
        }
        _ => 0,
    }
}

/// The length in bytes of the Layer III frame with this header, and the seconds it plays.
fn mp3_frame([sync, kind, rates, _]: [u8; 4]) -> Option<(usize, f64)> {
    const LAYER_III: u8 = 0b01;
    if sync != 0xff || kind & 0xe0 != 0xe0 || (kind >> 1) & 0b11 != LAYER_III {
        return None;
    }
    // MPEG-1, MPEG-2 and MPEG-2.5: the later two halve and quarter the sample rate.
    let (divisor, samples, kbps): (usize, usize, [usize; 15]) = match (kind >> 3) & 0b11 {
        0b11 => (1, 1152, [0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320]),
        0b10 => (2, 576, [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]),
        0b00 => (4, 576, [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160]),
        _ => return None,
    };
    let rate = [44_100, 48_000, 32_000].get(usize::from((rates >> 2) & 0b11))? / divisor;
    let kbps = *kbps.get(usize::from(rates >> 4)).filter(|kbps| **kbps > 0)?;
    let padding = usize::from((rates >> 1) & 1);
    Some((samples / 8 * kbps * 1000 / rate + padding, samples as f64 / rate as f64))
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

/// `message` read aloud in the voice with id `voice`: its words as `spoken_text` leaves them. The
/// same words in the same voice come from the cache and cost nothing.
pub async fn speak(key: &str, voice: &str, message: &str) -> Result<Speech, String> {
    let text = spoken_text(message);
    if text.is_empty() {
        return Err("This message has nothing to read aloud".into());
    }
    if !plain_id(voice) {
        return Err("That is not an ElevenLabs voice id: take one from elevenlabs_voices, or pick the voice on the ElevenLabs card".into());
    }
    let id = cache_key(key.trim(), voice, &text);
    let encode = |audio: &[u8], cached: bool| Speech { audio: base64::engine::general_purpose::STANDARD.encode(audio), mime: "audio/mpeg".into(), cached };
    if let Some(audio) = cached(&id) {
        return Ok(encode(&audio, true));
    }
    let response = client()?
        .post(format!("{API}/v1/text-to-speech/{voice}?output_format={FORMAT}"))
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

/// How the hub treats an agent's call to ElevenLabs' API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Runs at once: reads, speech and transcription.
    Free,
    /// Generates media: a classifier reads the request first, and holds it for the owner when it looks abusive.
    Checked,
    /// Waits for the owner's approval: deletes, the workspace, billing, phone calls and voice cloning.
    Owner,
    /// Never runs: it would hand the agent a credential, or it is not a path of the API.
    Refused,
}

/// An agent's call to ElevenLabs' API, which the hub makes with the account's key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ApiRequest {
    pub method: String,
    /// `/v1/...` or `/v2/...`.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<serde_json::Map<String, Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub json: Option<Value>,
    /// Multipart text fields, sent with `files`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<serde_json::Map<String, Value>>,
    /// Files on the session's machine, uploaded as multipart fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileArg>,
    /// The file name a binary answer is saved under, in the session's folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct FileArg {
    pub field: String,
    pub path: String,
}

/// `elevenlabs_api` takes free and checked routes.
pub fn api_check(request: &ApiRequest) -> Result<(), String> {
    match route(&request.method, &request.path) {
        Route::Free | Route::Checked => Ok(()),
        Route::Owner => Err(format!("{} {} waits for the owner: call elevenlabs_admin", method_of(request), request.path)),
        Route::Refused => Err(not_api_path(request)),
    }
}

/// `elevenlabs_admin` takes the owner's routes.
pub fn admin_check(request: &ApiRequest) -> Result<(), String> {
    match route(&request.method, &request.path) {
        Route::Owner => Ok(()),
        Route::Free | Route::Checked => Err(format!("{} {} needs no owner: call elevenlabs_api", method_of(request), request.path)),
        Route::Refused => Err(not_api_path(request)),
    }
}

/// The `elevenlabs_api` action's argument check.
pub fn agent_check_api(parsed: &crate::surface::Parsed) -> Result<(), String> {
    let crate::surface::Parsed::Hub(crate::wire::HubCall::ElevenlabsApi { request }) = parsed else { return Ok(()) };
    api_check(request)
}

/// The `elevenlabs_admin` action's argument check.
pub fn agent_check_admin(parsed: &crate::surface::Parsed) -> Result<(), String> {
    let crate::surface::Parsed::Hub(crate::wire::HubCall::ElevenlabsAdmin { request }) = parsed else { return Ok(()) };
    admin_check(request)
}

fn method_of(request: &ApiRequest) -> String {
    request.method.to_ascii_uppercase()
}

fn not_api_path(request: &ApiRequest) -> String {
    format!("{} {} is not an ElevenLabs API path an agent may call", method_of(request), request.path)
}

/// Writes that wait for the owner: the workspace, billing, phone lines, outbound calls and campaigns, WhatsApp,
/// reception and voice cloning. A segment that says `outbound` and a voice's `edit` also wait (see `route`).
const OWNER_WRITES: &[&str] = &[
    "/v1/workspace",
    "/v1/user/subscription",
    "/v1/billing",
    "/v1/convai/batch-calling",
    "/v1/convai/twilio",
    "/v1/convai/sip-trunk",
    "/v1/convai/outbound-campaigns",
    "/v1/convai/whatsapp",
    "/v1/convai/whatsapp-accounts",
    "/v1/convai/phone-numbers",
    "/v1/reception",
    "/v1/voices/add",
    "/v1/voices/pvc",
];
/// Writes that speak, transcribe or tidy the history: they run at once.
const FREE_WRITES: &[&str] = &["/v1/text-to-speech", "/v1/speech-to-text", "/v1/history"];
/// Segments that name a credential. An agent never sees one, so a path with one is refused.
const CREDENTIAL_SEGMENTS: &[&str] = &[
    "api-key",
    "api_key",
    "apikey",
    "service-account",
    "service_account",
    "single-use-token",
    "signed-url",
    "signed_url",
    "client_secret",
    "client-secret",
];

/// How the hub routes an agent's call to ElevenLabs' API, from its HTTP method and path.
pub fn route(method: &str, path: &str) -> Route {
    let method = method.to_ascii_uppercase();
    if !matches!(method.as_str(), "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE") || !is_api_path(path) {
        return Route::Refused;
    }
    match method.as_str() {
        "GET" | "HEAD" => Route::Free,
        "DELETE" => Route::Owner,
        _ if OWNER_WRITES.iter().any(|prefix| under(path, prefix)) || path.split('/').any(is_outbound) || is_voice_edit(path) => Route::Owner,
        _ if FREE_WRITES.iter().any(|prefix| under(path, prefix)) => Route::Free,
        _ => Route::Checked,
    }
}

/// A path of the API: under `/v1/` or `/v2/`, made only of ASCII letters, digits and `. _ / -`, with no empty,
/// `.` or `..` segment and no credential. The allowlist also refuses queries, fragments, escapes and spaces.
fn is_api_path(path: &str) -> bool {
    (path.starts_with("/v1/") || path.starts_with("/v2/"))
        && path.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
        && path.split('/').skip(1).all(|segment| !matches!(segment, "" | "." | "..") && !is_credential(segment))
}

/// Whether a path segment names a credential, or is a token.
fn is_credential(segment: &str) -> bool {
    let segment = segment.to_ascii_lowercase();
    matches!(segment.as_str(), "token" | "tokens") || CREDENTIAL_SEGMENTS.iter().any(|credential| segment.contains(credential))
}

/// Whether `path` is `prefix` or sits under it, matched by whole segments.
fn under(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether a segment says `outbound`, as in an outbound call or message.
fn is_outbound(segment: &str) -> bool {
    segment.to_ascii_lowercase().contains("outbound")
}

/// Whether `path` is `/v1/voices/{id}/edit`, the edit of one voice.
fn is_voice_edit(path: &str) -> bool {
    matches!(path.split('/').collect::<Vec<_>>().as_slice(), ["", "v1", "voices", _, "edit"])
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

    /// An MP3 of `count` frames, each `length` bytes of silence behind `header`.
    fn mp3(header: [u8; 4], length: usize, count: usize) -> Vec<u8> {
        let mut frame = header.to_vec();
        frame.resize(length, 0);
        frame.repeat(count)
    }

    fn speech(audio: &[u8], cached: bool) -> Speech {
        Speech { audio: base64::engine::general_purpose::STANDARD.encode(audio), mime: "audio/mpeg".into(), cached }
    }

    #[test]
    fn saved_speech_is_the_mp3_in_a_file_with_the_seconds_its_frames_play() {
        let dir = tempfile::tempdir().unwrap();
        // MPEG-2 Layer III, 32 kbps, 22,050 Hz, as ElevenLabs sends it: 576 samples in 104 bytes.
        let frames = mp3([0xff, 0xf3, 0x40, 0xc4], 104, 50);
        let saved = speech(&frames, true).save(dir.path()).unwrap();
        assert_eq!((saved.seconds, saved.cached), (1.31, true));
        assert_eq!((saved.path.parent(), saved.path.extension().and_then(|e| e.to_str())), (Some(dir.path()), Some("mp3")));
        assert_eq!(std::fs::read(&saved.path).unwrap(), frames);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&saved.path).unwrap().permissions()) & 0o777, 0o600);

        // An ID3v2 tag of 4 bytes that read as a frame header plays nothing.
        let tagged = [b"ID3\x04\x00\x00\x00\x00\x00\x04".as_slice(), &[0xff, 0xf3, 0x40, 0xc4], &frames].concat();
        let again = speech(&tagged, false).save(dir.path()).unwrap();
        assert_eq!((again.seconds, again.cached), (1.31, false));
        assert_ne!(again.path, saved.path, "an earlier file is never written over");

        // MPEG-1, 128 kbps, 44,100 Hz, padded: 1,152 samples in 418 bytes.
        let padded = mp3([0xff, 0xfb, 0x92, 0x00], 418, 100);
        assert_eq!(speech(&padded, false).save(dir.path()).unwrap().seconds, 2.61);
    }

    #[test]
    fn speech_that_is_no_mp3_is_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(speech(b"<html>busy</html>", false).save(dir.path()), Err("ElevenLabs sent audio that is not an MP3".into()));
        let damaged = Speech { audio: "not base64!".into(), mime: "audio/mpeg".into(), cached: false };
        assert_eq!(damaged.save(dir.path()), Err("ElevenLabs audio arrived damaged".into()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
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

    #[test]
    fn an_agents_call_is_routed_by_method_and_path() {
        use Route::*;
        let cases = [
            ("GET", "/v1/flows/video/abc", Free),
            ("get", "/v2/voices", Free),
            ("HEAD", "/v1/user", Free),
            ("POST", "/v1/text-to-speech/21m00Tcm4TlvDq8ndO7r", Free),
            ("POST", "/v1/speech-to-text", Free),
            ("POST", "/v1/flows/video", Checked),
            ("POST", "/v1/flows/image", Checked),
            ("POST", "/v1/music", Checked),
            ("POST", "/v1/dubbing", Checked),
            ("PATCH", "/v1/convai/agents/a1", Checked),
            ("POST", "/v1/workspaces-x", Checked),
            ("DELETE", "/v1/history/h1", Owner),
            ("POST", "/v1/workspace/invites/add", Owner),
            ("POST", "/v1/voices/add", Owner),
            ("POST", "/v1/convai/twilio/outbound-call", Owner),
            ("POST", "/v1/convai/sip-trunk/outbound-call", Owner),
            ("GET", "/v1/service-accounts/s1/api-keys", Refused),
            ("POST", "/v1/single-use-token/realtime_scribe", Refused),
            ("GET", "/v3/x", Refused),
            ("GET", "v1/voices", Refused),
            ("GET", "/v1/../admin", Refused),
            ("GET", "/v1/voices?x=1", Refused),
            ("GET", "https://evil.example/v1/voices", Refused),
            ("TRACE", "/v1/voices", Refused),
            ("GET", "/v1/voices%2f..", Refused),
            ("POST", "/v1/./voices/add", Refused),
            ("POST", "/v1/user/./subscription", Refused),
            ("POST", "/v1/voices/add\u{1}", Refused),
            ("POST", "/v1/workspace\u{0}", Refused),
            ("GET", "/v1/voices/", Refused),
            ("GET", "/v1//voices", Refused),
            ("GET", "/v1/convai/conversation/get-signed-url", Refused),
            ("GET", "/v1/convai/conversation/get_signed_url", Refused),
            ("GET", "/v1/convai/conversation/token", Refused),
            ("POST", "/v1/convai/realtime/client_secrets", Refused),
            ("POST", "/v1/convai/outbound-campaigns/campaigns/submit", Owner),
            ("POST", "/v1/convai/whatsapp/outbound-message", Owner),
            ("POST", "/v1/convai/phone-numbers", Owner),
            ("PATCH", "/v1/convai/whatsapp-accounts/w1", Owner),
            ("POST", "/v1/reception/team/invites", Owner),
            ("POST", "/v1/voices/v1abc/edit", Owner),
            ("POST", "/v1/voices/v1abc/settings/edit", Checked),
            ("GET", "/v1/convai/phone-numbers", Free),
        ];
        for (method, path, want) in cases {
            assert_eq!(route(method, path), want, "{method} {path}");
        }
    }

    #[test]
    fn api_and_admin_take_their_own_routes() {
        let call = |method: &str, path: &str| ApiRequest {
            method: method.into(),
            path: path.into(),
            query: None,
            json: None,
            form: None,
            files: vec![],
            save: None,
        };
        let video = call("POST", "/v1/flows/video");
        assert_eq!(api_check(&video), Ok(()));
        assert_eq!(admin_check(&video), Err("POST /v1/flows/video needs no owner: call elevenlabs_api".to_string()));
        let invite = call("post", "/v1/workspace/invites/add");
        assert_eq!(api_check(&invite), Err("POST /v1/workspace/invites/add waits for the owner: call elevenlabs_admin".to_string()));
        assert_eq!(admin_check(&invite), Ok(()));
        let key = call("GET", "/v1/service-accounts/s/api-keys");
        let refused = "GET /v1/service-accounts/s/api-keys is not an ElevenLabs API path an agent may call";
        assert_eq!(api_check(&key), Err(refused.to_string()));
        assert_eq!(admin_check(&key), Err(refused.to_string()));
    }
}
