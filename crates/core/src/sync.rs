//! A project's Claude memory, its skills git doesn't carry, and pinned's history of its turns, kept
//! the same on every machine of the account through the hub. A conversation's transcript stays on
//! the machine that runs it, which other devices read it from (`Call::Thread`).
//!
//! A project is named by its git origin, since each machine keeps it in a folder of its own. Every
//! machine compares its files with the hub's and with what both held at its last sync, so a file
//! changed on one side only travels that way, a file deleted on one side is deleted on the other,
//! and a file changed on both keeps the newer copy; the history keeps the turns of both. Skills are
//! the exception: a skill file missing on one side is copied back from the other, because a missing
//! file does not prove the user deleted it, and the other copies may be the only ones left.

use crate::process;
use base64::Engine;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

/// Files bigger than this, compressed, stay on their machine.
pub const FILE_LIMIT: u64 = 32 << 20;
/// Compressed bytes sent or fetched in one call.
const BATCH: u64 = 8 << 20;
/// The biggest websocket message a sync call makes: a batch just short of `BATCH` plus one file
/// at `FILE_LIMIT`, in base64, with room for the JSON around it. Both ends of a machine's socket
/// take messages this big, well past tungstenite's 16 MB default frame.
pub const MESSAGE_LIMIT: usize = ((BATCH + FILE_LIMIT) as usize).div_ceil(3) * 4 + (1 << 20);
pub const HISTORY: &str = "history.jsonl";

/// A file as the hub holds it. An empty `sha` marks a deleted one.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Entry {
    pub path: String,
    pub sha: String,
    /// Unix milliseconds the file last changed on the machine that sent it.
    pub modified: u64,
    /// Compressed bytes.
    #[serde(default)]
    pub size: u64,
    /// Unix mode when the sender read one. Absent when the sender does not know the mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<bool>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct File {
    #[serde(flatten)]
    pub entry: Entry,
    /// The contents gzipped, in base64; none for a deleted file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<String>,
    /// On a deleted file sent to the hub, the sha its sender last agreed on with the hub. The hub
    /// keeps a file whose sha changed since, another machine's newer copy, instead of deleting it.
    /// A sender that leaves it out has its deletion applied whatever the hub holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agreed: Option<String>,
    /// On a history sent to the hub, the sha of the hub's copy it holds every line of, empty when
    /// the hub held none. The hub refuses it with `STALE_REFUSAL` once it holds another copy, and
    /// the sender merges that copy in and sends again. A sender that leaves it out replaces
    /// whatever the hub holds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
}

/// The hub's files of a project written since a revision, its answer to `HubCall::SyncChanges`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Changes {
    /// The project's revision these entries bring a reader up to. The next ask names it.
    pub head: u64,
    /// `entries` is every file the hub holds, as `SyncList` answers: the ask named no revision,
    /// or one past the hub's head.
    #[serde(default)]
    pub full: bool,
    /// Files written since the revision asked, a deleted one with an empty sha.
    pub entries: Vec<Entry>,
}

/// Sets the executable bit on a file the hub already stores, without sending bytes.
/// The hub applies it only while that file's sha is still `sha`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct ModeRepair {
    pub path: String,
    pub sha: String,
}

/// A project of the account, offered on machines that don't have it yet.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Project {
    /// The origin as `host/owner/name`, lowercased.
    pub key: String,
    pub name: String,
    /// The origin as the machine that shared it has it, which clones it elsewhere.
    pub repo: String,
}

/// A project as it sits on this machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Checkout {
    pub project: Project,
    pub path: PathBuf,
    /// Where pinned keeps this checkout's turns.
    pub history: Option<PathBuf>,
    /// The Claude Code home of the account the project runs under, which holds its sessions and
    /// memory. None for a project on another provider, which shares only its skills and turns.
    pub claude_home: Option<PathBuf>,
}

/// What a machine remembers between syncs: the files' hashes, to skip hashing unchanged files,
/// and what each checkout and the hub agreed on last.
#[derive(Serialize, Deserialize, Default, Debug, schemars::JsonSchema)]
pub struct State {
    #[serde(default)]
    hashes: BTreeMap<PathBuf, Hashed>,
    /// By `<key> <checkout path>`, so a project moved to another folder starts over instead of
    /// taking its files for deleted.
    #[serde(default)]
    agreed: BTreeMap<String, BTreeMap<String, String>>,
    /// The Claude home each checkout's agreed `claude/` files were in, by the same key. A project
    /// moved to another account starts its Claude files over instead of taking them for deleted.
    #[serde(default)]
    claude_homes: BTreeMap<String, PathBuf>,
    #[serde(skip)]
    #[schemars(skip)]
    loaded_from: Option<PathBuf>,
    /// Set when `hashes`, `agreed` or `claude_homes` differ from what the file holds.
    #[serde(skip)]
    #[schemars(skip)]
    dirty: bool,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, schemars::JsonSchema)]
struct Hashed {
    size: u64,
    modified: u64,
    sha: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    oversized: bool,
}

fn read(file: &Path) -> Result<State, String> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("the sync state {} is corrupt ({e})", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
        Err(e) => Err(format!("could not read the sync state {}: {e}", file.display())),
    }
}

pub fn unreadable(file: &Path) -> Option<String> {
    read(file).err()
}

pub fn set_aside_unreadable(file: &Path) -> Result<(), String> {
    if read(file).is_ok() {
        return Ok(());
    }
    let mut damaged = file.as_os_str().to_owned();
    damaged.push(".damaged");
    std::fs::rename(file, &damaged).map_err(|e| format!("could not move {} aside: {e}", file.display()))
}

impl State {
    /// A state saved before accounts names no Claude home; its files were in `legacy_claude_home`.
    pub fn load(file: &Path, legacy_claude_home: &Path) -> Result<State, String> {
        let mut state = read(file)?;
        for key in state.agreed.keys() {
            if key.starts_with(PLUGINS_KEY) {
                continue;
            }
            if !state.claude_homes.contains_key(key) {
                state.claude_homes.insert(key.clone(), legacy_claude_home.to_owned());
                state.dirty = true;
            }
        }
        let hashes_before = state.hashes.len();
        state.hashes.retain(|path, _| !path.components().any(|c| matches!(c, Component::Normal(part) if part.to_str().is_some_and(local_runtime))));
        state.dirty |= state.hashes.len() != hashes_before;
        state.loaded_from = Some(file.to_owned());
        state.dirty |= !file.exists();
        Ok(state)
    }

    /// Writes the state to `file` now, changed or not.
    pub fn save(&mut self, file: &Path) -> Result<(), String> {
        self.loaded_from = Some(file.to_owned());
        self.write()
    }

    /// Writes the state only when something changed since the last write. A cycle that found
    /// nothing to do writes nothing, so an idle machine doesn't rewrite a file of megabytes.
    pub fn flush(&mut self) -> Result<(), String> {
        if self.dirty {
            self.write()
        } else {
            Ok(())
        }
    }

    fn write(&mut self) -> Result<(), String> {
        let Some(file) = &self.loaded_from else { return Ok(()) };
        #[cfg(test)]
        SAVES.with(|saves| saves.set(saves.get() + 1));
        let dir = file.parent().unwrap_or(Path::new("."));
        let failed = |e: std::io::Error| format!("could not save {}: {e}", file.display());
        let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(failed)?;
        write_state(temp.as_file_mut(), &serde_json::to_vec(self).unwrap()).map_err(failed)?;
        temp.as_file().sync_all().map_err(failed)?;
        temp.persist(file).map_err(|e| failed(e.error))?;
        #[cfg(unix)]
        std::fs::File::open(dir).and_then(|dir| dir.sync_all()).map_err(failed)?;
        self.dirty = false;
        Ok(())
    }

    fn keep_agreed(&mut self, key: String, agreed: BTreeMap<String, String>) {
        if self.agreed.get(&key) != Some(&agreed) {
            self.agreed.insert(key, agreed);
            self.dirty = true;
        }
    }

    fn changed_since_hashed(&mut self, file: &Path, hashed: Option<&(String, u64)>) -> bool {
        self.hash(file).map(|(sha, _)| sha).as_ref() != hashed.map(|(sha, _)| sha)
    }

    fn hash(&mut self, file: &Path) -> Option<(String, u64)> {
        let meta = std::fs::metadata(file).ok().filter(|m| m.is_file())?;
        let modified = millis(meta.modified().ok()?);
        if let Some(h) = self.hashes.get(file).filter(|h| h.size == meta.len() && h.modified == modified) {
            return Some((h.sha.clone(), modified));
        }
        let sha = sha_file(file).ok()?;
        self.hashes.insert(file.to_owned(), Hashed { size: meta.len(), modified, sha: sha.clone(), oversized: false });
        self.dirty = true;
        Some((sha, modified))
    }

    fn is_oversized(&self, file: &Path) -> bool {
        let Ok(meta) = std::fs::metadata(file) else { return false };
        let Ok(modified) = meta.modified().map(millis) else { return false };
        self.hashes.get(file).is_some_and(|h| h.oversized && h.size == meta.len() && h.modified == modified)
    }

    fn mark_oversized(&mut self, file: &Path) {
        if let Some(h) = self.hashes.get_mut(file) {
            if !h.oversized {
                h.oversized = true;
                self.dirty = true;
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static CRASH_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static SAVES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PACK_FILE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn write_state(out: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(test)]
    if let Some(n) = CRASH_AFTER.with(|cut| cut.get()) {
        out.write_all(&bytes[..n.min(bytes.len())])?;
        return Err(std::io::Error::other(format!("the disk stopped after {n} bytes")));
    }
    out.write_all(bytes)
}

/// What a sync of one checkout does through the hub.
pub trait Hub {
    fn list(&self, project: &str) -> Result<Vec<Entry>, String>;
    fn push(&self, project: &str, files: Vec<File>) -> Result<(), String>;
    fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String>;
    fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String>;
}

#[derive(Debug, Default, PartialEq)]
pub struct Synced {
    /// The files the hub took.
    pub pushed: Vec<String>,
    pub pulled: Vec<String>,
    pub push: Push,
}

/// What became of the files a sync had to send.
#[derive(Debug, Default, PartialEq)]
pub enum Push {
    /// The hub refused nothing this sync sent; a shrinking sync may have kept files back.
    #[default]
    Done,
    /// The hub refused a batch, so it and the ones after it wait for a later sync. Their agreed
    /// baseline stays as it was, and the sync still pulled, but not over a file changed here.
    Refused { error: String },
}

/// Claude Code's folder for a project's sessions and memory in `claude_home`: the path with every
/// character but letters and digits made a dash.
pub fn claude_dir(claude_home: &Path, checkout: &Path) -> PathBuf {
    let slug: String = checkout.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    claude_home.join("projects").join(slug)
}

/// Brings one checkout and the hub to the same files.
pub fn sync(hub: &impl Hub, state: &mut State, checkout: &Checkout, now: SystemTime) -> Result<Synced, String> {
    sync_checkout(hub, state, checkout, now, false)
}

/// Like `sync`, at the account's limit: sends only the files that do not grow the copy the hub
/// holds (deletions, and files no bigger than theirs), keeps every other file for a later sync the
/// hub takes, and sends no history, which grows with every turn. It lists and pulls all the same,
/// except that a file changed here, or deleted here, is not pulled over: the files kept back are
/// this machine's only copy of the change.
pub fn sync_shrinking(hub: &impl Hub, state: &mut State, checkout: &Checkout, now: SystemTime) -> Result<Synced, String> {
    sync_checkout(hub, state, checkout, now, true)
}

fn sync_checkout(hub: &impl Hub, state: &mut State, checkout: &Checkout, now: SystemTime, shrinking: bool) -> Result<Synced, String> {
    let roots = Roots::new(checkout);
    let key = &checkout.project.key;
    let mut local: BTreeMap<String, (String, u64)> = BTreeMap::new();
    for (path, file) in roots.files() {
        if let Some(hashed) = state.hash(&file) {
            local.insert(path, hashed);
        }
    }
    let agreed_key = format!("{key} {}", checkout.path.display());
    let mut agreed = state.agreed.get(&agreed_key).cloned().unwrap_or_default();
    agreed.retain(|path, _| path.strip_prefix("skills/").is_none_or(syncable_project_skill));
    // Older apps shared transcripts too. Kept here, their baseline would let an app put back to such
    // a version take another machine's deletion of one for a change to apply.
    agreed.retain(|path, _| !path.starts_with("claude/") || path.starts_with("claude/memory/"));
    if let Some(home) = &checkout.claude_home {
        let before = state.claude_homes.insert(agreed_key.clone(), home.clone());
        state.dirty |= before.as_ref() != Some(home);
        if before.is_some_and(|before| &before != home) {
            agreed.retain(|path, _| !path.starts_with("claude/"));
            if let Some(saved) = state.agreed.get_mut(&agreed_key) {
                saved.retain(|path, _| !path.starts_with("claude/"));
            }
            state.flush()?;
        }
    }
    let synced = exchange(hub, state, key, &agreed_key, &mut agreed, &local, &|path| roots.local(path), now, shrinking)?;
    state.keep_agreed(agreed_key, agreed);
    Ok(synced)
}

fn exchange(
    hub: &impl Hub,
    state: &mut State,
    key: &str,
    agreed_key: &str,
    mut agreed: &mut BTreeMap<String, String>,
    local: &BTreeMap<String, (String, u64)>,
    resolve: &dyn Fn(&str) -> Option<PathBuf>,
    now: SystemTime,
    shrinking: bool,
) -> Result<Synced, String> {
    let remote: BTreeMap<String, Entry> = hub.list(key)?.into_iter().map(|e| (e.path.clone(), e)).collect();
    let paths: BTreeSet<String> = local.keys().chain(remote.keys()).chain(agreed.keys()).filter(|p| resolve(p).is_some()).cloned().collect();
    let (mut push, mut pull, mut merge) = (vec![], vec![], vec![]);
    #[cfg(unix)]
    let mut repairs: Vec<ModeRepair> = Vec::new();
    for path in &paths {
        let mine = local.get(path).map(|(sha, _)| sha.clone());
        let theirs = remote.get(path).map(|e| e.sha.clone()).filter(|sha| !sha.is_empty());
        let before = agreed.get(path).cloned();
        if mine == theirs {
            match mine {
                Some(sha) => {
                    agreed.insert(path.clone(), sha.clone());
                    #[cfg(not(unix))]
                    drop(sha);
                    #[cfg(unix)]
                    if key == PLUGINS_KEY {
                        if let Some(fix) = unix_mode_fix(path, &remote, resolve)? {
                            match fix {
                                ModeFix::Mark => repairs.push(ModeRepair { path: path.clone(), sha }),
                                ModeFix::Chmod => {
                                    if let Some(target) = resolve(path) {
                                        set_owner_execute(&target)?;
                                    }
                                }
                            }
                        }
                    }
                }
                None => {
                    agreed.remove(path);
                }
            };
        } else if skill_file(key, path) && (mine.is_none() || theirs.is_none()) {
            if mine.is_none() {
                pull.push(path.clone());
            } else {
                push.push(path.clone());
            }
        } else if mine == before {
            pull.push(path.clone());
        } else if theirs == before {
            push.push(path.clone());
        } else if path.as_str() == HISTORY {
            merge.push(path.clone());
        } else if local.get(path).map_or(0, |(_, m)| *m) >= remote.get(path).map_or(0, |e| e.modified) {
            push.push(path.clone());
        } else {
            pull.push(path.clone());
        }
    }
    #[cfg(unix)]
    if !repairs.is_empty() {
        hub.mark_executable(key, repairs)?;
    }
    // Files to pull that this machine changed since it last agreed with the hub: changed here, or
    // deleted here. While the hub has not taken this machine's push, or while a shrinking sync
    // keeps files back, they are this machine's only copy of a change, so the pull leaves them
    // alone until a push is taken.
    let changed_here: BTreeSet<String> = pull.iter().filter(|path| local.get(*path).map(|(sha, _)| sha) != agreed.get(*path)).cloned().collect();
    let mut synced = Synced::default();
    // The history to send once the other files are: with the sha of the hub's copy listed when
    // only this machine changed it, with none when the hub's copy has to be merged in first.
    let mut history: Option<(String, Option<String>)> = None;
    if let Some(at) = push.iter().position(|path| path.as_str() == HISTORY && resolve(path).is_some_and(|f| f.is_file())) {
        let listed = remote.get(HISTORY).map_or(String::new(), |e| e.sha.clone());
        history = Some((push.remove(at), Some(listed)));
    }
    if let Some(path) = merge.pop() {
        history = Some((path, None));
    }
    // At the account's limit no history goes: it grows with every turn, so it waits for a probe.
    if shrinking {
        history = None;
    }

    // Deletions go first, in batches of their own: they never grow the account, so a hub at its
    // limit still takes them, and a refused addition never holds one back.
    let (deletions, additions): (Vec<String>, Vec<String>) =
        push.into_iter().partition(|path| resolve(path).filter(|f| f.is_file()).is_none());
    for group in [deletions, additions] {
        let mut batch: Vec<File> = vec![];
        let mut pending: Vec<(String, Option<String>)> = vec![];
        let mut size = 0;
        for path in group {
            if synced.push != Push::Done {
                break;
            }
            let file = match resolve(&path).filter(|f| f.is_file()) {
                // A file with no baseline that is gone was never on the hub from here: it vanished
                // between hashing and sending, and there is nothing of this machine's to delete.
                None => match agreed.get(&path) {
                    None => continue,
                    Some(sha) => File {
                        entry: Entry { path: path.clone(), sha: String::new(), modified: millis(now), size: 0, executable: None },
                        data: None,
                        agreed: Some(sha.clone()),
                        base: None,
                    },
                },
                Some(target) => {
                    // At the limit a file the hub holds no copy of grows it whatever it holds, so
                    // it waits without being read and packed again each cycle.
                    if shrinking && remote.get(&path).map_or(0, |e| e.size) == 0 {
                        continue;
                    }
                    let Some((sha, modified)) = state.hash(&target) else { continue };
                    if state.is_oversized(&target) {
                        continue;
                    }
                    let Some(data) = pack_file(&target, FILE_LIMIT)? else {
                        state.mark_oversized(&target);
                        continue;
                    };
                    let mode = if key == PLUGINS_KEY {
                        heal_owner_execute(&target)?;
                        executable(&target)?
                    } else {
                        None
                    };
                    File {
                        entry: Entry { path: path.clone(), sha, modified, size: data.len() as u64, executable: mode },
                        data: Some(base64::engine::general_purpose::STANDARD.encode(data)),
                        agreed: None,
                        base: None,
                    }
                }
            };
            // At the limit a file that would grow the copy the hub holds waits for a probe; a deletion
            // grows nothing, and is sent.
            if shrinking && file.entry.size > remote.get(&path).map_or(0, |e| e.size) {
                continue;
            }
            size += file.entry.size;
            pending.push((file.entry.path.clone(), file.data.as_ref().map(|_| file.entry.sha.clone())));
            batch.push(file);
            if size >= BATCH {
                send(hub, state, key, agreed_key, agreed, &mut synced, std::mem::take(&mut batch), std::mem::take(&mut pending))?;
                size = 0;
            }
        }
        if !batch.is_empty() && synced.push == Push::Done {
            send(hub, state, key, agreed_key, agreed, &mut synced, batch, pending)?;
        }
    }
    if let Some((path, listed)) = history.filter(|_| synced.push == Push::Done) {
        send_history(hub, state, key, agreed_key, agreed, &mut synced, &path, listed, resolve, now)?;
    }

    let mut wanted: Vec<String> = vec![];
    let mut size = 0;
    let fetch = |wanted: Vec<String>, agreed: &mut BTreeMap<String, String>, synced: &mut Synced, state: &mut State| -> Result<(), String> {
        let mut applied = vec![];
        let mut result = Ok(());
        for file in hub.pull(key, wanted)? {
            let Some(target) = resolve(&file.entry.path) else { continue };
            let _held = crate::fsx::hold();
            if state.changed_since_hashed(&target, local.get(&file.entry.path)) {
                continue;
            }
            match apply(state, key, &file, &target) {
                Ok(update) => {
                    synced.pulled.push(file.entry.path.clone());
                    applied.push((file.entry.path, update));
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        let committed = commit_agreed(state, agreed_key, agreed, &applied);
        result.and(committed)
    };
    for path in pull {
        if (shrinking || synced.push != Push::Done) && changed_here.contains(&path) {
            continue;
        }
        if !remote.contains_key(&path) {
            agreed.remove(&path);
            continue;
        }
        size += remote[&path].size;
        wanted.push(path);
        if size >= BATCH {
            fetch(std::mem::take(&mut wanted), &mut agreed, &mut synced, state)?;
            size = 0;
        }
    }
    if !wanted.is_empty() {
        fetch(wanted, &mut agreed, &mut synced, state)?;
    }
    Ok(synced)
}

/// Pushes one batch; once the hub has it, takes its files as agreed. The hub's refusal at the account's limit is kept in `synced` for the caller instead of
/// ending the sync, so the pull still happens; any other error (offline, a timeout, an older hub's
/// refusal of the whole kind of file) ends it as before, with no hold.
#[allow(clippy::too_many_arguments)]
fn send(
    hub: &impl Hub,
    state: &mut State,
    key: &str,
    agreed_key: &str,
    agreed: &mut BTreeMap<String, String>,
    synced: &mut Synced,
    batch: Vec<File>,
    pending: Vec<(String, Option<String>)>,
) -> Result<(), String> {
    match hub.push(key, batch) {
        Ok(()) => {
            commit_agreed(state, agreed_key, agreed, &pending)?;
            synced.pushed.extend(pending.into_iter().map(|(path, _)| path));
            Ok(())
        }
        Err(error) if error.starts_with(LIMIT_REFUSAL) => {
            synced.push = Push::Refused { error };
            Ok(())
        }
        Err(e) => Err(e),
    }
}

/// Sends the history on its own, naming the hub's copy it holds every line of: the copy `listed`
/// when only this machine changed it, otherwise the hub's copy, pulled and merged in first. When
/// another machine's history landed first, the hub refuses it, and it pulls the copy that landed,
/// merges it in and sends again, `HISTORY_TRIES` times at most; past that the next sync merges
/// again. A merged history is written here only once the hub took it.
#[allow(clippy::too_many_arguments)]
fn send_history(
    hub: &impl Hub,
    state: &mut State,
    key: &str,
    agreed_key: &str,
    agreed: &mut BTreeMap<String, String>,
    synced: &mut Synced,
    path: &str,
    mut listed: Option<String>,
    resolve: &dyn Fn(&str) -> Option<PathBuf>,
    now: SystemTime,
) -> Result<(), String> {
    let target = resolve(path).ok_or("no history here")?;
    for _ in 0..HISTORY_TRIES {
        let mine = std::fs::read(&target).unwrap_or_default();
        let (base, both) = match listed.take() {
            Some(base) => (base, None),
            None => {
                let theirs = hub.pull(key, vec![path.to_owned()])?.into_iter().next();
                let base = theirs.as_ref().map_or(String::new(), |f| f.entry.sha.clone());
                let theirs = theirs.and_then(|f| f.data).map(|d| unpack(&d)).transpose()?.unwrap_or_default();
                (base, Some(merge_history(&mine, &theirs)))
            }
        };
        let (sent, modified) = match &both {
            Some(both) => (both, millis(now)),
            None => {
                let Some((_, modified)) = state.hash(&target) else { return Ok(()) };
                (&mine, modified)
            }
        };
        let sha = sha(sent);
        let data = pack(sent);
        if data.len() as u64 > FILE_LIMIT {
            return Ok(());
        }
        let file = File {
            entry: Entry { path: path.to_owned(), sha: sha.clone(), modified, size: data.len() as u64, executable: None },
            data: Some(base64::engine::general_purpose::STANDARD.encode(data)),
            agreed: None,
            base: Some(base),
        };
        match hub.push(key, vec![file]) {
            Ok(()) => {
                if let Some(both) = &both {
                    // Keeps any turn added here since the history was read.
                    let now = std::fs::read(&target).unwrap_or_default();
                    crate::fsx::replace(&target, &if now == mine { both.clone() } else { merge_history(&now, both) }, None, None)?;
                }
                commit_agreed(state, agreed_key, agreed, &[(path.to_owned(), Some(sha))])?;
                synced.pushed.push(path.to_owned());
                return Ok(());
            }
            Err(error) if error.starts_with(STALE_REFUSAL) => continue,
            Err(error) if error.starts_with(LIMIT_REFUSAL) => {
                synced.push = Push::Refused { error };
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn skill_file(key: &str, path: &str) -> bool {
    path.starts_with(if key == PLUGINS_KEY { "user-skills/" } else { "skills/" })
}

/// The folders a checkout shares, and how their files are named on the hub.
struct Roots {
    claude: Option<PathBuf>,
    /// None while git tracks the skills, which then travel with the repository.
    skills: Option<PathBuf>,
    history: Option<PathBuf>,
}

impl Roots {
    fn new(checkout: &Checkout) -> Roots {
        let skills = checkout.path.join(".claude/skills");
        Roots {
            claude: checkout.claude_home.as_ref().map(|home| claude_dir(home, &checkout.path)),
            skills: (!tracked(&checkout.path, ".claude/skills")).then_some(skills),
            history: checkout.history.clone(),
        }
    }

    /// Every shared file here, by its name on the hub.
    fn files(&self) -> Vec<(String, PathBuf)> {
        let mut files = vec![];
        if let Some(claude) = &self.claude {
            walk(&claude.join("memory"), "claude/memory", &mut files);
        }
        if let Some(skills) = &self.skills {
            walk_project_skills(skills, "skills", true, &mut files);
        }
        if let Some(history) = self.history.as_ref().filter(|h| h.is_file()) {
            files.push((HISTORY.into(), history.clone()));
        }
        files
    }

    /// Where a file named `path` on the hub goes here, or None when it names no shared folder.
    fn local(&self, path: &str) -> Option<PathBuf> {
        if path == HISTORY {
            return self.history.clone();
        }
        let (root, rest, claude) = if let Some(rest) = path.strip_prefix("claude/") {
            (self.claude.as_ref()?, rest, true)
        } else if let Some(rest) = path.strip_prefix("skills/") {
            if !syncable_project_skill(rest) {
                return None;
            }
            (self.skills.as_ref()?, rest, false)
        } else {
            return None;
        };
        let rest = Path::new(rest);
        let inside = rest.components().all(|c| matches!(c, Component::Normal(_))) && rest.components().next().is_some();
        (inside && (!claude || rest.starts_with("memory"))).then(|| root.join(rest))
    }
}

/// Files of enabled plugins and of `~/.claude/skills`, one set per account.
pub const PLUGINS_KEY: &str = "pinned:plugins";

/// The Claude home that publishes plugins, and the pinned-owned folder pulled copies land in.
#[derive(Clone, Debug)]
pub struct PluginShare {
    pub claude_home: PathBuf,
    pub dir: PathBuf,
}

/// How the hub's refusal of a push past a sync limit begins: an account's limit, from 0.18.5 on,
/// or the space the whole hub has left, from 0.18.7 on. Released machines match this prefix alone.
///
/// A second contract: the text after the prefix up to the first ';' is the tail the app shows
/// (`limit_notice`). A tail that ends in " MB" names the account's limit ("1024 MB"); any other
/// tail ("the space the hub has left") says the hub is out of space.
pub const LIMIT_REFUSAL: &str = "the account's synced projects would pass ";

/// What the app shows while the hub is out of space for synced projects, or no refusal says more.
pub const HUB_FULL_NOTICE: &str = "Sync paused: the hub is out of space for synced projects. Nothing was lost; this machine keeps everything.";

/// What the app shows for the hub's latest limit refusal, `refusal`, while it holds. Sync resumes
/// once a push is taken.
pub fn limit_notice(refusal: &str) -> String {
    let tail = refusal.strip_prefix(LIMIT_REFUSAL).and_then(|rest| rest.split(';').next()).unwrap_or("");
    if tail.ends_with(" MB") {
        format!("Sync stopped: your synced projects would pass {tail}. Nothing was lost; this machine keeps everything.")
    } else {
        HUB_FULL_NOTICE.to_owned()
    }
}

/// The hub's refusal of a history whose `base` is no longer the hub's copy, from 0.18.7 on.
pub const STALE_REFUSAL: &str = "the hub's copy of the history changed since this machine merged it";

/// How many times one sync sends the history when other machines' pushes keep landing first.
const HISTORY_TRIES: usize = 3;

pub fn old_hub(err: &str) -> bool {
    err.contains("is not a file a project shares")
}

/// Folders a session loads with `--plugin-dir`. One per synced plugin this Claude home does not
/// already enable.
pub fn plugin_dirs(claude_home: &Path, dir: &Path) -> Vec<PathBuf> {
    let enabled: BTreeSet<String> = crate::commands::enabled_plugins(claude_home).into_iter().map(|plugin| plugin.id).collect();
    let mut dirs = vec![];
    let Ok(entries) = std::fs::read_dir(dir.join("plugins")) else { return dirs };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(id) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if !path.is_dir() || enabled.contains(&id) || !path.join(".claude-plugin/plugin.json").is_file() {
            continue;
        }
        dirs.push(path);
    }
    dirs.sort();
    dirs
}

/// Brings this Claude home's enabled plugins and its `skills` folder into line with the hub.
/// Pulled plugins land under `share.dir`. Pulled user skills land in the home's `skills` folder.
/// Claude Code has no flag for a second skills directory.
/// A user skill this home already has, and has not synced before, stays when the hub holds a different copy.
pub fn sync_plugins(hub: &impl Hub, state: &mut State, share: &PluginShare, now: SystemTime) -> Result<Synced, String> {
    sync_plugin_share(hub, state, share, now, false)
}

/// Like `sync_shrinking`, for a plugin share.
pub fn sync_plugins_shrinking(hub: &impl Hub, state: &mut State, share: &PluginShare, now: SystemTime) -> Result<Synced, String> {
    sync_plugin_share(hub, state, share, now, true)
}

fn sync_plugin_share(hub: &impl Hub, state: &mut State, share: &PluginShare, now: SystemTime, shrinking: bool) -> Result<Synced, String> {
    publish(share)?;
    let mut local = BTreeMap::new();
    for (path, file) in plugin_files(share) {
        if let Some(hashed) = state.hash(&file) {
            local.insert(path, hashed);
        }
    }
    let agreed_key = format!("{PLUGINS_KEY} {}", share.claude_home.display());
    let mut agreed = state.agreed.get(&agreed_key).cloned().unwrap_or_default();
    agreed.retain(|path, _| syncable_plugin_path(path));
    let keep = conflicting_user_skills(&local, &agreed, &hub.list(PLUGINS_KEY)?);
    let synced = exchange(hub, state, PLUGINS_KEY, &agreed_key, &mut agreed, &local, &|path| if keep.contains(path) { None } else { plugin_local(share, path) }, now, shrinking)?;
    state.keep_agreed(agreed_key, agreed);
    Ok(synced)
}

fn apply(state: &mut State, key: &str, file: &File, target: &Path) -> Result<Option<String>, String> {
    let Some(data) = &file.data else {
        return match std::fs::remove_file(target) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not delete {}: {e}", target.display())),
            _ => Ok(None),
        };
    };
    let mode = if key == PLUGINS_KEY { file.entry.executable } else { None };
    crate::fsx::replace(target, &unpack(data)?, Some(file.entry.modified), mode)?;
    state.hash(target);
    Ok(Some(file.entry.sha.clone()))
}

fn commit_agreed(state: &mut State, agreed_key: &str, agreed: &mut BTreeMap<String, String>, updates: &[(String, Option<String>)]) -> Result<(), String> {
    if updates.is_empty() {
        return Ok(());
    }
    {
        let saved = state.agreed.entry(agreed_key.to_owned()).or_default();
        for (path, sha) in updates {
            match sha {
                Some(sha) => {
                    agreed.insert(path.clone(), sha.clone());
                    saved.insert(path.clone(), sha.clone());
                }
                None => {
                    agreed.remove(path);
                    saved.remove(path);
                }
            }
        }
    }
    state.dirty = true;
    state.flush()
}

fn conflicting_user_skills(local: &BTreeMap<String, (String, u64)>, agreed: &BTreeMap<String, String>, remote: &[Entry]) -> BTreeSet<String> {
    let on_hub: BTreeMap<&str, &str> = remote.iter().map(|entry| (entry.path.as_str(), entry.sha.as_str())).collect();
    local
        .iter()
        .filter(|(path, (sha, _))| path.starts_with("user-skills/") && !agreed.contains_key(path.as_str()) && on_hub.get(path.as_str()).is_some_and(|hub_sha| !hub_sha.is_empty() && *hub_sha != sha.as_str()))
        .map(|(path, _)| (*path).clone())
        .collect()
}

const DENY_FILE: &[&str] = &["settings.json", "settings.local.json", ".claude.json", "installed_plugins.json", ".env", "credentials.json", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
const SKIP_DIR: &[&str] = &["node_modules", ".git", "secrets", ".secrets", "target", "dist", "build", "vendor"];
const LOCAL_RUNTIME: &[&str] = &[".in_use", ".orphaned_at", ".trash", ".ds_store"];

pub(crate) fn blocked(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    DENY_FILE.iter().any(|item| *item == name)
        || SKIP_DIR.iter().any(|item| *item == name)
        || name.starts_with(".env")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.starts_with(crate::fsx::TEMP_PREFIX)
}

pub(crate) fn local_runtime(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    LOCAL_RUNTIME.iter().any(|item| *item == name)
}

fn syncable_plugin_path(path: &str) -> bool {
    if !plugin_path(path) {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|part| local_runtime(part)) {
        return false;
    }
    match parts.as_slice() {
        ["user-skills", first, ..] => !first.starts_with('.'),
        _ => true,
    }
}

fn syncable_project_skill(rest: &str) -> bool {
    let mut parts = rest.split('/');
    let Some(first) = parts.next() else { return false };
    if first.is_empty() || first.starts_with('.') || blocked(first) || local_runtime(first) {
        return false;
    }
    parts.all(|part| !part.is_empty() && !blocked(part) && !local_runtime(part))
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

/// Whether the hub should store `path` for `project`. Plugin paths are stored only under `PLUGINS_KEY`.
pub fn accepts(project: &str, path: &str) -> bool {
    if project == PLUGINS_KEY { plugin_path(path) } else { shared_path(path) }
}

fn plugin_path(path: &str) -> bool {
    let rest = Path::new(path);
    if path.is_empty() || !rest.components().all(|c| matches!(c, Component::Normal(_))) {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|part| part.is_empty() || blocked(part)) {
        return false;
    }
    match parts.as_slice() {
        ["plugins", id, _, ..] if plugin_id(id) => true,
        ["user-skills", first, ..] if !first.eq_ignore_ascii_case("synced") && plugin_id(first) => true,
        _ => false,
    }
}

fn plugin_id(id: &str) -> bool {
    !id.is_empty() && id != "." && id != ".." && !id.contains('/') && !id.contains('\\')
}

fn publish(share: &PluginShare) -> Result<(), String> {
    let record = share.dir.join(".published").join(sha(share.claude_home.to_string_lossy().as_bytes()));
    let before = read_ids(&record);
    let mut keep = BTreeSet::new();
    for plugin in crate::commands::enabled_plugins(&share.claude_home) {
        if !plugin_id(&plugin.id) || plugin.path.components().any(|c| c.as_os_str() == "marketplaces") || is_symlink(&plugin.path) {
            continue;
        }
        mirror(&plugin, &share.dir.join("plugins").join(&plugin.id))?;
        keep.insert(plugin.id);
    }
    for id in &before {
        if !keep.contains(id) && plugin_id(id) {
            let _ = std::fs::remove_dir_all(share.dir.join("plugins").join(id));
        }
    }
    if let Some(parent) = record.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(record, serde_json::to_vec(&keep).unwrap()).map_err(|e| e.to_string())
}

fn read_ids(file: &Path) -> BTreeSet<String> {
    std::fs::read(file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

fn mirror(plugin: &crate::commands::EnabledPlugin, dest: &Path) -> Result<(), String> {
    if is_symlink(dest) {
        return Ok(());
    }
    copy_tree(&plugin.path, dest, &plugin.id, Path::new(""))?;
    let marker = dest.join(".pinned-plugin.json");
    let body = serde_json::to_vec(&serde_json::json!({ "version": plugin.version, "gitCommitSha": plugin.git_commit_sha })).unwrap();
    if std::fs::read(&marker).ok().as_deref() == Some(body.as_slice()) {
        return Ok(());
    }
    if let Some(parent) = marker.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(marker, body).map_err(|e| e.to_string())
}

fn copy_tree(src: &Path, dest: &Path, id: &str, rel: &Path) -> Result<(), String> {
    if is_symlink(src) || is_symlink(dest) {
        return Ok(());
    }
    let Ok(entries) = std::fs::read_dir(src) else { return Ok(()) };
    for entry in entries.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
        if blocked(&name) || local_runtime(&name) {
            continue;
        }
        let rel = rel.join(&name);
        let src_path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&src_path) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_tree(&src_path, dest, id, &rel)?;
        } else if meta.is_file() {
            let Some(hub_path) = hub_join(&format!("plugins/{id}"), &rel) else { continue };
            if syncable_plugin_path(&hub_path) {
                heal_owner_execute(&src_path)?;
                let Ok(meta) = std::fs::symlink_metadata(&src_path) else { continue };
                copy_newer(&src_path, &dest.join(&rel), &meta)?;
            }
        }
    }
    Ok(())
}

fn copy_newer(src: &Path, dest: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    if is_symlink(dest) {
        return Ok(());
    }
    let Some(have) = std::fs::metadata(dest).ok() else {
        return copy_file(src, dest, meta);
    };
    let src_exec = is_exec(meta);
    let dest_exec = is_exec(&have);
    match (meta.modified().ok(), have.modified().ok()) {
        (Some(src_mod), Some(dest_mod)) if src_mod > dest_mod => {
            if same_contents(src, dest, have.len()) {
                if src_exec && !dest_exec {
                    copy_mode(dest, meta)?;
                }
                let _ = std::fs::File::options().write(true).open(dest).and_then(|file| file.set_modified(src_mod));
            } else {
                copy_file(src, dest, meta)?;
            }
        }
        // chmod does not bump mtime. Same bytes stay executable once any copy is.
        (Some(_), Some(_)) if src_exec && !dest_exec && same_contents(src, dest, have.len()) => copy_mode(dest, meta)?,
        (Some(_), Some(_)) => {}
        _ if meta.len() != have.len() => copy_file(src, dest, meta)?,
        _ => {}
    }
    Ok(())
}

fn copy_file(src: &Path, dest: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::copy(src, dest).map_err(|e| e.to_string())?;
    if let Ok(modified) = meta.modified() {
        let _ = std::fs::File::options().write(true).open(dest).and_then(|file| file.set_modified(modified));
    }
    Ok(())
}

fn copy_mode(dest: &Path, meta: &std::fs::Metadata) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode() & 0o777;
        std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode)).map_err(|e| e.to_string())?;
    }
    #[cfg(not(unix))]
    {
        let _ = (dest, meta);
    }
    Ok(())
}

fn is_exec(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        false
    }
}

fn same_contents(src: &Path, dest: &Path, dest_len: u64) -> bool {
    std::fs::metadata(src).is_ok_and(|meta| meta.len() == dest_len) && std::fs::read(src).ok() == std::fs::read(dest).ok()
}

fn plugin_files(share: &PluginShare) -> Vec<(String, PathBuf)> {
    let mut files = vec![];
    walk_shared(&share.dir.join("plugins"), "plugins", false, &mut files);
    walk_shared(&share.claude_home.join("skills"), "user-skills", true, &mut files);
    files
}

fn walk_shared(dir: &Path, prefix: &str, skills: bool, files: &mut Vec<(String, PathBuf)>) {
    if is_symlink(dir) {
        return;
    }
    fn rec(dir: &Path, prefix: &str, rel: &Path, skills: bool, files: &mut Vec<(String, PathBuf)>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            if blocked(&name) || local_runtime(&name) {
                continue;
            }
            if skills && rel.as_os_str().is_empty() && (name.eq_ignore_ascii_case("synced") || name.starts_with('.')) {
                continue;
            }
            let rel = rel.join(&name);
            let Some(hub_path) = hub_join(prefix, &rel) else { continue };
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                rec(&path, prefix, &rel, skills, files);
            } else if meta.is_file() && syncable_plugin_path(&hub_path) {
                files.push((hub_path, path));
            }
        }
    }
    rec(dir, prefix, Path::new(""), skills, files);
}

fn hub_join(prefix: &str, rel: &Path) -> Option<String> {
    let mut parts = vec![prefix.to_owned()];
    for component in rel.components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            _ => return None,
        }
    }
    Some(parts.join("/"))
}

fn plugin_local(share: &PluginShare, path: &str) -> Option<PathBuf> {
    if !syncable_plugin_path(path) {
        return None;
    }
    if let Some(rest) = path.strip_prefix("plugins/") {
        return placed(&share.dir.join("plugins"), rest);
    }
    placed(&share.claude_home.join("skills"), path.strip_prefix("user-skills/")?)
}

fn placed(root: &Path, rest: &str) -> Option<PathBuf> {
    let rel = rel_path(rest)?;
    if is_symlink(root) {
        return None;
    }
    let mut cur = root.to_path_buf();
    for component in rel.components() {
        cur.push(component);
        if is_symlink(&cur) {
            return None;
        }
    }
    Some(cur)
}

fn rel_path(rest: &str) -> Option<PathBuf> {
    let rel = Path::new(rest);
    if rest.is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(rel.to_path_buf())
}

/// Whether `path` names a file a project shares, before any machine maps it to a folder.
pub fn shared_path(path: &str) -> bool {
    let rest = Path::new(path);
    let inside = rest.components().all(|c| matches!(c, Component::Normal(_)));
    inside && (path == HISTORY || path.starts_with("claude/") || path.starts_with("skills/"))
}

fn walk(dir: &Path, prefix: &str, files: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(crate::fsx::TEMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk(&path, &format!("{prefix}/{name}"), files);
        } else if path.is_file() {
            files.push((format!("{prefix}/{name}"), path));
        }
    }
}

fn walk_project_skills(dir: &Path, prefix: &str, top: bool, files: &mut Vec<(String, PathBuf)>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(crate::fsx::TEMP_PREFIX) || blocked(&name) || local_runtime(&name) || (top && name.starts_with('.')) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            walk_project_skills(&path, &format!("{prefix}/{name}"), false, files);
        } else if path.is_file() {
            files.push((format!("{prefix}/{name}"), path));
        }
    }
}

fn tracked(repo: &Path, path: &str) -> bool {
    let out = process::command("git").arg("-C").arg(repo).args(["ls-files", "--", path]).stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.is_ok_and(|o| o.status.success() && !o.stdout.is_empty())
}

/// Both histories' turns, once each, oldest first as they were appended.
fn merge_history(mine: &[u8], theirs: &[u8]) -> Vec<u8> {
    let (mine, theirs) = (String::from_utf8_lossy(mine), String::from_utf8_lossy(theirs));
    let mut seen = BTreeSet::new();
    let mut lines: Vec<(u64, &str)> = mine
        .lines()
        .chain(theirs.lines())
        .filter(|l| !l.trim().is_empty() && seen.insert(*l))
        .map(|l| (serde_json::from_str::<serde_json::Value>(l).ok().and_then(|v| v["ended"].as_u64()).unwrap_or(0), l))
        .collect();
    lines.sort_by_key(|(ended, _)| *ended);
    lines.into_iter().flat_map(|(_, l)| [l.as_bytes(), b"\n"]).flatten().copied().collect()
}

#[cfg(unix)]
fn mode_fix(local: Option<bool>, remote: Option<bool>) -> Option<ModeFix> {
    match (local, remote) {
        (Some(true), Some(false)) => Some(ModeFix::Mark),
        (Some(false), Some(true)) => Some(ModeFix::Chmod),
        _ => None,
    }
}

#[cfg(unix)]
enum ModeFix {
    Mark,
    Chmod,
}

#[cfg(unix)]
fn unix_mode_fix(path: &str, remote: &BTreeMap<String, Entry>, resolve: &dyn Fn(&str) -> Option<PathBuf>) -> Result<Option<ModeFix>, String> {
    let Some(remote_exec) = remote.get(path).map(|entry| entry.executable) else { return Ok(None) };
    let Some(file) = resolve(path) else { return Ok(None) };
    if !file.is_file() {
        return Ok(None);
    }
    heal_owner_execute(&file)?;
    Ok(mode_fix(executable(&file)?, remote_exec))
}

fn executable(path: &Path) -> Result<Option<bool>, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Some(mode) = std::fs::metadata(path).ok().map(|meta| meta.permissions().mode()) else { return Ok(None) };
        return Ok(Some(mode & 0o111 != 0));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(None)
    }
}

fn heal_owner_execute(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let Some(mode) = std::fs::metadata(path).ok().map(|meta| meta.permissions().mode()) else { return Ok(()) };
        if mode & 0o111 != 0 && mode & 0o100 == 0 {
            set_owner_execute(path)?;
        }
        return Ok(());
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

#[cfg(all(unix, test))]
thread_local! {
    static DENY_OWNER_EXECUTE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(unix)]
fn set_owner_execute(path: &Path) -> Result<(), String> {
    #[cfg(test)]
    if DENY_OWNER_EXECUTE.with(|deny| deny.get()) {
        return Err("Operation not permitted (os error 1)".into());
    }
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(path).map_err(|e| e.to_string())?.permissions();
    perms.set_mode(perms.mode() | 0o100);
    std::fs::set_permissions(path, perms).map_err(|e| e.to_string())
}

const STREAM_BUF: usize = 64 << 10;

pub fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

fn sha_file(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; STREAM_BUF];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

struct LimitedWriter<'a> {
    out: Vec<u8>,
    limit: usize,
    exceeded: &'a std::cell::Cell<bool>,
}

impl Write for LimitedWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.out.len().saturating_add(buf.len()) > self.limit {
            self.exceeded.set(true);
            return Err(std::io::Error::other("exceeded limit"));
        }
        self.out.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Streams `path` through gzip, aborting once compressed output passes `limit` so oversized files
/// never allocate their full uncompressed or compressed size in memory.
fn pack_file(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    #[cfg(test)]
    PACK_FILE_CALLS.with(|n| n.set(n.get() + 1));
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let exceeded = std::cell::Cell::new(false);
    let mut gz = GzEncoder::new(LimitedWriter { out: vec![], limit: limit as usize, exceeded: &exceeded }, flate2::Compression::default());
    let mut buf = vec![0u8; STREAM_BUF];
    loop {
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if let Err(e) = gz.write_all(&buf[..n]) {
            return if exceeded.get() { Ok(None) } else { Err(e.to_string()) };
        }
    }
    match gz.finish() {
        Ok(writer) => Ok(Some(writer.out)),
        Err(_) if exceeded.get() => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn pack(bytes: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(vec![], flate2::Compression::default());
    gz.write_all(bytes).unwrap();
    gz.finish().unwrap()
}

fn unpack(data: &str) -> Result<Vec<u8>, String> {
    let gz = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| e.to_string())?;
    let mut bytes = vec![];
    GzDecoder::new(gz.as_slice()).read_to_end(&mut bytes).map_err(|e| format!("a synced file is corrupt: {e}"))?;
    Ok(bytes)
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    #[test]
    fn the_limit_notice_names_the_account_limit_or_says_the_hub_is_out_of_space() {
        let stopped = "Sync stopped: your synced projects would pass 1024 MB. Nothing was lost; this machine keeps everything.";
        let paused = "Sync paused: the hub is out of space for synced projects. Nothing was lost; this machine keeps everything.";
        assert_eq!(limit_notice("the account's synced projects would pass 1024 MB; nothing is deleted, the push is refused"), stopped);
        assert_eq!(
            limit_notice("the account's synced projects would pass 2048 MB; nothing is deleted, the push is refused"),
            "Sync stopped: your synced projects would pass 2048 MB. Nothing was lost; this machine keeps everything."
        );
        assert_eq!(limit_notice("the account's synced projects would pass the space the hub has left; nothing is deleted, the push is refused"), paused);
        assert_eq!(limit_notice(""), paused, "no text says the hub is out of space");
    }

    #[derive(Default)]
    struct MemHub(RefCell<BTreeMap<String, File>>);

    impl Hub for MemHub {
        fn list(&self, _: &str) -> Result<Vec<Entry>, String> {
            Ok(self.0.borrow().values().map(|f| f.entry.clone()).collect())
        }
        fn push(&self, _: &str, files: Vec<File>) -> Result<(), String> {
            let held = |path: &str| self.0.borrow().get(path).map_or(String::new(), |f| f.entry.sha.clone());
            if files.iter().any(|f| f.base.as_ref().is_some_and(|base| *base != held(&f.entry.path))) {
                return Err(STALE_REFUSAL.into());
            }
            for f in files {
                self.0.borrow_mut().insert(f.entry.path.clone(), f);
            }
            Ok(())
        }
        fn pull(&self, _: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            Ok(paths.iter().filter_map(|p| self.0.borrow().get(p).cloned()).collect())
        }
        fn mark_executable(&self, _: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            let mut files = self.0.borrow_mut();
            for repair in repairs {
                if let Some(file) = files.get_mut(&repair.path) {
                    if file.entry.sha == repair.sha {
                        file.entry.executable = Some(true);
                    }
                }
            }
            Ok(())
        }
    }

    struct FallibleHub {
        inner: MemHub,
        fail_list: Cell<bool>,
        fail_pull: Cell<bool>,
    }

    impl Hub for FallibleHub {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            if self.fail_list.get() {
                return Err("the hub did not answer within 60 seconds".into());
            }
            self.inner.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            self.inner.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            if self.fail_pull.get() {
                return Err("the hub did not answer within 60 seconds".into());
            }
            self.inner.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            self.inner.mark_executable(project, repairs)
        }
    }

    struct Side {
        home: PathBuf,
        checkout: Checkout,
        state: State,
    }

    impl Side {
        fn new(root: &Path, name: &str, folder: &str) -> Side {
            let home = root.join(name);
            let path = home.join(folder);
            std::fs::create_dir_all(&path).unwrap();
            let project = Project { key: "github.com/acme/app".into(), name: "app".into(), repo: "git@github.com:acme/app.git".into() };
            let checkout = Checkout { project, history: Some(home.join("history/app.jsonl")), claude_home: Some(home.join(".claude")), path };
            Side { checkout, home, state: State::default() }
        }
        fn claude(&self, rest: &str) -> PathBuf {
            claude_dir(self.checkout.claude_home.as_ref().unwrap(), &self.checkout.path).join(rest)
        }
        fn sync(&mut self, hub: &MemHub) -> Synced {
            sync(hub, &mut self.state, &self.checkout, SystemTime::now()).unwrap()
        }
    }

    fn put(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("pinned-sync-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    /// A Captain's plans stay on the machine that keeps them: `plans.json` in its data dir is no
    /// file a sync collects or pushes, beside the memory, skills and turns it does.
    #[test]
    fn a_sync_never_pushes_the_machines_plans() {
        let hub = MemHub(RefCell::default());
        let mut mac = Side::new(&root("plans-stay"), "mac", "app");
        std::fs::write(mac.home.join(crate::plan_store::FILE), r#"{"cap-1":[{"id":"p1","title":"Ship the form"}]}"#).unwrap();
        std::fs::create_dir_all(mac.claude("memory")).unwrap();
        std::fs::write(mac.claude("memory/MEMORY.md"), "notes").unwrap();
        std::fs::create_dir_all(mac.home.join("history")).unwrap();
        std::fs::write(mac.home.join("history/app.jsonl"), "{}\n").unwrap();
        std::fs::create_dir_all(mac.checkout.path.join(".claude/skills/deploy")).unwrap();
        std::fs::write(mac.checkout.path.join(".claude/skills/deploy/SKILL.md"), "deploy").unwrap();

        let collected: Vec<String> = Roots::new(&mac.checkout).files().into_iter().map(|(name, path)| format!("{name} {}", path.display())).collect();
        assert!(!collected.iter().any(|f| f.contains("plans.json")), "a sync collects plans.json: {collected:?}");
        let pushed = mac.sync(&hub).pushed;
        assert_eq!(pushed, vec!["claude/memory/MEMORY.md", "skills/deploy/SKILL.md", "history.jsonl"], "the shared files go up");
        assert!(!pushed.iter().chain(hub.0.borrow().keys()).any(|path| path.contains("plans.json")), "a sync pushed plans.json: {pushed:?}");
    }

    #[test]
    fn claude_names_a_project_folder_by_its_path() {
        assert_eq!(claude_dir(Path::new("/h/.claude"), Path::new("/Users/ana/my.app")), PathBuf::from("/h/.claude/projects/-Users-ana-my-app"));
    }

    #[test]
    fn a_project_without_a_claude_account_shares_no_claude_files_and_deletes_none() {
        let root = root("codex");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/MEMORY.md"), "- deploys go through the VPS");
        put(&mac.checkout.path.join(".claude/skills/release/SKILL.md"), "---\nname: release\n---");
        mac.sync(&hub);
        mini.checkout.claude_home = None;
        assert_eq!(mini.sync(&hub).pulled, vec!["skills/release/SKILL.md"]);
        assert!(!root.join("mini/.claude").exists());
        mac.checkout.claude_home = None;
        assert_eq!(mac.sync(&hub), Synced::default(), "files left out here are not deleted elsewhere");
        assert!(hub.0.borrow()["claude/memory/MEMORY.md"].data.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_project_moved_to_another_account_takes_its_claude_files_there() {
        let root = root("account");
        let hub = MemHub::default();
        let mut mac = Side::new(&root, "mac", "app");
        put(&mac.claude("memory/MEMORY.md"), "- deploys go through the VPS");
        mac.sync(&hub);
        mac.checkout.claude_home = Some(root.join("mac/pinned/accounts/work"));
        assert_eq!(mac.sync(&hub).pulled, vec!["claude/memory/MEMORY.md"], "nothing is taken for deleted");
        assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "- deploys go through the VPS");
        assert!(hub.0.borrow()["claude/memory/MEMORY.md"].data.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_state_from_before_accounts_had_its_claude_files_in_the_default_home() {
        let root = root("legacy");
        let hub = MemHub::default();
        let mut mac = Side::new(&root, "mac", "app");
        put(&mac.claude("memory/MEMORY.md"), "- deploys go through the VPS");
        put(&mac.claude("memory/old.md"), "gone soon");
        mac.sync(&hub);
        let file = root.join("sync.json");
        let legacy = |side: &Side| {
            let mut saved = serde_json::to_value(&side.state).unwrap();
            saved.as_object_mut().unwrap().remove("claude_homes");
            std::fs::write(&file, saved.to_string()).unwrap();
            State::load(&file, &side.home.join(".claude")).unwrap()
        };
        std::fs::remove_file(mac.claude("memory/old.md")).unwrap();
        mac.state = legacy(&mac);
        assert_eq!(mac.sync(&hub).pushed, vec!["claude/memory/old.md"], "a memory deleted here is deleted on the hub");
        assert!(hub.0.borrow()["claude/memory/old.md"].data.is_none());
        mac.state = legacy(&mac);
        mac.checkout.claude_home = Some(root.join("mac/pinned/accounts/work"));
        assert_eq!(mac.sync(&hub).pulled, vec!["claude/memory/MEMORY.md"], "a project moved to another account before its first sync deletes nothing");
        assert!(hub.0.borrow()["claude/memory/MEMORY.md"].data.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn memory_and_skills_reach_a_machine_that_keeps_the_project_elsewhere() {
        let root = root("reach");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "projetos/app"), Side::new(&root, "mini", "pinned/app"));
        put(&mac.claude("memory/MEMORY.md"), "- deploys go through the VPS");
        put(&mac.claude("s1.jsonl"), "{\"type\":\"user\"}\n");
        put(&mac.claude("s1/subagents/a.jsonl"), "{\"type\":\"user\"}\n");
        put(&mac.checkout.path.join(".claude/skills/release/SKILL.md"), "---\nname: release\n---");
        let pushed = mac.sync(&hub).pushed;
        assert_eq!(pushed, vec!["claude/memory/MEMORY.md", "skills/release/SKILL.md"], "a conversation stays on the machine that runs it");
        assert_eq!(mini.sync(&hub).pulled, pushed);
        assert_eq!(std::fs::read_to_string(mini.claude("memory/MEMORY.md")).unwrap(), "- deploys go through the VPS");
        assert_eq!(std::fs::read_to_string(mini.checkout.path.join(".claude/skills/release/SKILL.md")).unwrap(), "---\nname: release\n---");
        assert_eq!((mac.sync(&hub), mini.sync(&hub)), (Synced::default(), Synced::default()), "nothing moves once both agree");

        put(&mini.claude("memory/MEMORY.md"), "- deploys go through CI");
        assert_eq!(mini.sync(&hub).pushed, vec!["claude/memory/MEMORY.md"]);
        assert_eq!(mac.sync(&hub).pulled, vec!["claude/memory/MEMORY.md"]);
        assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "- deploys go through CI");

        std::fs::remove_file(mac.claude("memory/MEMORY.md")).unwrap();
        assert_eq!(mac.sync(&hub).pushed, vec!["claude/memory/MEMORY.md"]);
        assert_eq!(mini.sync(&hub).pulled, vec!["claude/memory/MEMORY.md"]);
        assert!(!mini.claude("memory/MEMORY.md").exists(), "a deletion travels too");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Runs `then` right before the first push, so another machine's push lands between this
    /// machine's list and its push. `stale` refuses every history push with a base instead.
    struct PushThen<'a> {
        inner: &'a MemHub,
        then: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
        stale: Cell<usize>,
    }

    impl Hub for PushThen<'_> {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            self.inner.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            if let Some(then) = self.then.borrow_mut().take() {
                then();
            }
            if self.stale.get() > 0 && files.iter().any(|f| f.base.is_some()) {
                self.stale.set(self.stale.get() - 1);
                return Err(STALE_REFUSAL.into());
            }
            self.inner.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            self.inner.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            self.inner.mark_executable(project, repairs)
        }
    }

    #[test]
    fn two_machines_sending_their_own_turns_at_once_both_keep_them() {
        let root = root("history-race");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let history = |side: &Side| side.checkout.history.clone().unwrap();
        put(&history(&mac), "{\"session\":\"a\",\"ended\":1}\n");
        mac.sync(&hub);
        assert_eq!(mini.sync(&hub).pulled, vec![HISTORY]);
        put(&history(&mac), "{\"session\":\"a\",\"ended\":1}\n{\"session\":\"m\",\"ended\":2}\n");
        put(&history(&mini), "{\"session\":\"a\",\"ended\":1}\n{\"session\":\"n\",\"ended\":3}\n");
        let racing = PushThen { inner: &hub, then: RefCell::new(Some(Box::new(|| assert_eq!(mac.sync(&hub).pushed, vec![HISTORY])))), stale: Cell::new(0) };
        assert_eq!(sync(&racing, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec![HISTORY], "mini merges mac's turn in and sends again");
        drop(racing);
        let all = "{\"session\":\"a\",\"ended\":1}\n{\"session\":\"m\",\"ended\":2}\n{\"session\":\"n\",\"ended\":3}\n";
        assert_eq!(unpack(hub.0.borrow()[HISTORY].data.as_ref().unwrap()).unwrap(), all.as_bytes());
        assert_eq!(std::fs::read_to_string(history(&mini)).unwrap(), all);
        assert_eq!(mac.sync(&hub).pulled, vec![HISTORY]);
        assert_eq!(std::fs::read_to_string(history(&mac)).unwrap(), all);

        put(&history(&mac), &format!("{all}{{\"session\":\"x\",\"ended\":4}}\n"));
        let busy = PushThen { inner: &hub, then: RefCell::new(None), stale: Cell::new(HISTORY_TRIES) };
        let synced = sync(&busy, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((synced.pushed, synced.push), (vec![], Push::Done), "a hub that keeps changing is tried a few times, then left to the next sync");
        assert_eq!(unpack(hub.0.borrow()[HISTORY].data.as_ref().unwrap()).unwrap(), all.as_bytes());
        assert_eq!(mac.sync(&hub).pushed, vec![HISTORY], "the next sync sends it");
        assert_eq!(std::fs::read_to_string(history(&mini)).unwrap(), all);
        assert_eq!(mini.sync(&hub).pulled, vec![HISTORY]);
        assert_eq!(std::fs::read_to_string(history(&mini)).unwrap(), format!("{all}{{\"session\":\"x\",\"ended\":4}}\n"), "each turn once");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn both_machines_keep_their_turns_in_the_history() {
        let root = root("history");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(mac.checkout.history.as_ref().unwrap(), "{\"session\":\"a\",\"ended\":1}\n");
        mac.sync(&hub);
        put(mini.checkout.history.as_ref().unwrap(), "{\"session\":\"b\",\"ended\":2}\n");
        assert_eq!(mini.sync(&hub).pushed, vec![HISTORY]);
        mac.sync(&hub);
        let both = "{\"session\":\"a\",\"ended\":1}\n{\"session\":\"b\",\"ended\":2}\n";
        assert_eq!(std::fs::read_to_string(mini.checkout.history.as_ref().unwrap()).unwrap(), both);
        assert_eq!(std::fs::read_to_string(mac.checkout.history.as_ref().unwrap()).unwrap(), both);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_conversation_an_older_app_synced_is_neither_pulled_nor_changed_nor_deleted() {
        let root = root("older-app");
        let hub = MemHub::default();
        let sha = |text: &str| sha(text.as_bytes());
        let stored = |path: &str, text: &str| File {
            entry: Entry { path: path.into(), sha: sha(text), modified: 1, size: 1, executable: None },
            data: Some(base64::engine::general_purpose::STANDARD.encode(pack(text.as_bytes()))),
            agreed: None,
            base: None,
        };
        let deleted = File { entry: Entry { path: "claude/dead.jsonl".into(), sha: String::new(), modified: 2, size: 0, executable: None }, data: None, agreed: None, base: None };
        hub.push("github.com/acme/app", vec![stored("claude/grown.jsonl", "1"), stored("claude/gone.jsonl", "1"), stored("claude/theirs.jsonl", "1"), deleted]).unwrap();
        let before: Vec<Entry> = hub.list("github.com/acme/app").unwrap();

        let mut mac = Side::new(&root, "mac", "app");
        put(&mac.claude("grown.jsonl"), "1\n2");
        put(&mac.claude("dead.jsonl"), "1");
        let key = format!("github.com/acme/app {}", mac.checkout.path.display());
        let agreed = ["grown", "gone", "dead"].map(|name| (format!("claude/{name}.jsonl"), sha("1")));
        mac.state.agreed.insert(key.clone(), agreed.into());
        mac.state.claude_homes.insert(key.clone(), mac.checkout.claude_home.clone().unwrap());

        assert_eq!(mac.sync(&hub), Synced::default());
        assert_eq!(hub.list("github.com/acme/app").unwrap(), before);
        assert_eq!(std::fs::read_to_string(mac.claude("grown.jsonl")).unwrap(), "1\n2");
        assert_eq!(std::fs::read_to_string(mac.claude("dead.jsonl")).unwrap(), "1", "a deletion an older app sent takes no conversation here");
        assert!(!mac.claude("gone.jsonl").exists() && !mac.claude("theirs.jsonl").exists());
        assert!(mac.state.agreed[&key].is_empty(), "an app put back to an older version deletes none of them either");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_moved_checkout_deletes_nothing() {
        let root = root("moved");
        let hub = MemHub::default();
        let mut mac = Side::new(&root, "mac", "app");
        put(&mac.claude("memory/notes.md"), "kept");
        assert_eq!(mac.sync(&hub).pushed, vec!["claude/memory/notes.md"]);

        mac.checkout.path = mac.home.join("moved/app");
        std::fs::create_dir_all(&mac.checkout.path).unwrap();
        assert_eq!(mac.sync(&hub).pulled, vec!["claude/memory/notes.md"], "the new folder takes the files, and nothing is deleted");
        assert!(hub.0.borrow()["claude/memory/notes.md"].data.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_named_outside_the_shared_folders_is_never_written() {
        let root = root("outside");
        let side = Side::new(&root, "mac", "app");
        let roots = Roots::new(&side.checkout);
        for path in ["claude/../../.ssh/authorized_keys", "claude/settings.json", "claude/s1.jsonl", "claude/s1/subagents/a.jsonl", "skills/../../x", "/etc/passwd", "other/x"] {
            assert_eq!(roots.local(path), None, "{path}");
        }
        assert_eq!(roots.local("claude/memory/a/b.md"), Some(side.claude("memory/a/b.md")));
        let _ = std::fs::remove_dir_all(root);
    }

    fn enable(home: &Path, id: &str, path: &Path, version: &str, sha: &str) {
        put(&home.join(".claude/settings.json"), &format!(r#"{{"enabledPlugins":{{"{id}":true,"off@demo":false,"market@place":true}}}}"#));
        let installed = serde_json::json!({ "plugins": {
            id: [
                { "installPath": home.join("plugins/old"), "version": "0.1.0" },
                { "installPath": path, "version": version, "gitCommitSha": sha },
            ],
            "off@demo": [{ "installPath": home.join("plugins/off"), "version": "1" }],
            "market@place": [{ "installPath": home.join("plugins/marketplaces/place/market"), "version": "9" }],
        }});
        put(&home.join(".claude/plugins/installed_plugins.json"), &installed.to_string());
    }

    #[test]
    fn a_plugin_enabled_on_one_machine_is_a_plugin_dir_on_the_other() {
        let root = root("plugins");
        let hub = MemHub::default();
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let install = mac_home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&install.join("skills/greet/SKILL.md"), "---\nname: greet\ndescription: Say hello\n---\n");
        put(&install.join("agents/helper.md"), "helps");
        put(&install.join("settings.json"), "token=1");
        put(&install.join(".env"), "SECRET=1");
        put(&install.join(".claude.json"), "{}");
        put(&install.join("secrets/key.pem"), "pem");
        put(&install.join("node_modules/pkg/index.js"), "nope");
        put(&mac_home.join("plugins/old/skills/old/SKILL.md"), "---\nname: old\n---\n");
        put(&mac_home.join("plugins/off/skills/hidden/SKILL.md"), "---\nname: hidden\n---\n");
        put(&mac_home.join("plugins/marketplaces/place/market/skills/src/SKILL.md"), "---\nname: src\n---\n");
        put(&mac_home.join(".claude/skills/ship/SKILL.md"), "---\nname: ship\ndescription: Ship the branch\n---\n");
        put(&mac_home.join(".claude/skills/synced/org/stale/SKILL.md"), "---\nname: stale\n---\n");
        enable(&mac_home, "toy@demo", &install, "1.2.3", "abc123");
        let (mac, mini) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") },
        );
        let now = SystemTime::now();
        sync_plugins(&hub, &mut State::default(), &mac, now).unwrap();
        sync_plugins(&hub, &mut State::default(), &mini, now).unwrap();
        let mut paths: Vec<_> = hub.0.borrow().keys().cloned().collect();
        paths.sort();
        assert_eq!(
            paths,
            vec![
                "plugins/toy@demo/.claude-plugin/plugin.json",
                "plugins/toy@demo/.pinned-plugin.json",
                "plugins/toy@demo/agents/helper.md",
                "plugins/toy@demo/skills/greet/SKILL.md",
                "user-skills/ship/SKILL.md",
            ]
        );
        let skill = mini_home.join(".claude/skills/ship/SKILL.md");
        assert_eq!(std::fs::read_to_string(&skill).unwrap(), "---\nname: ship\ndescription: Ship the branch\n---\n");
        let dirs = plugin_dirs(&mini.claude_home, &mini.dir);
        assert_eq!(dirs, vec![mini.dir.join("plugins/toy@demo")]);
        assert_eq!(plugin_dirs(&mac.claude_home, &mac.dir), Vec::<PathBuf>::new(), "the machine that already enables the plugin does not load the copy");
        let listed: Vec<_> = crate::commands::list(&mini.claude_home, &mini_home, &dirs)
            .into_iter()
            .filter(|c| c.source != "builtin")
            .map(|c| (c.name, c.description, c.source, c.skill))
            .collect();
        assert_eq!(
            listed,
            vec![
                ("ship".into(), "Ship the branch".into(), "user", true),
                ("toy:greet".into(), "Say hello".into(), "plugin", true),
            ]
        );
        let marker: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(mini.dir.join("plugins/toy@demo/.pinned-plugin.json")).unwrap()).unwrap();
        assert_eq!(marker, serde_json::json!({"version": "1.2.3", "gitCommitSha": "abc123"}));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn disabling_a_plugin_removes_it_from_the_other_machine() {
        let root = root("disable");
        let hub = MemHub::default();
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let install = mac_home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&install.join("skills/greet/SKILL.md"), "---\nname: greet\ndescription: Say hello\n---\n");
        enable(&mac_home, "toy@demo", &install, "1.2.3", "abc123");
        let (mac, mini) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") },
        );
        let now = SystemTime::now();
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert!(mini.dir.join("plugins/toy@demo/skills/greet/SKILL.md").is_file());
        put(&mac_home.join(".claude/settings.json"), r#"{"enabledPlugins":{"toy@demo":false}}"#);
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert!(!mini.dir.join("plugins/toy@demo/skills/greet/SKILL.md").exists());
        assert_eq!(plugin_dirs(&mini.claude_home, &mini.dir), Vec::<PathBuf>::new());
        assert!(hub.0.borrow()["plugins/toy@demo/skills/greet/SKILL.md"].data.is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_old_hub_that_rejects_plugins_leaves_the_local_copy_to_launch() {
        let root = root("oldhub");
        let home = root.join("mac/.claude");
        let dir = root.join("synced");
        let plugin = dir.join("plugins/toy@demo");
        put(&plugin.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&plugin.join("skills/greet/SKILL.md"), "---\nname: greet\ndescription: Say hello\n---\n");
        let share = PluginShare { claude_home: home, dir: dir.clone() };
        let err = sync_plugins(&OldHub, &mut State::default(), &share, SystemTime::now()).unwrap_err();
        assert_eq!((old_hub(&err), plugin_dirs(&share.claude_home, &share.dir)), (true, vec![plugin]));
        let _ = std::fs::remove_dir_all(root);
    }

    fn texts(hub: &MemHub) -> BTreeMap<String, String> {
        hub.0
            .borrow()
            .iter()
            .map(|(path, file)| {
                let text = file.data.as_ref().and_then(|data| unpack(data).ok()).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
                (path.clone(), text)
            })
            .collect()
    }

    fn stamp(path: &Path, when: SystemTime) {
        std::fs::File::options().write(true).open(path).unwrap().set_modified(when).unwrap();
    }

    #[test]
    fn secret_files_and_outside_symlinks_stay_on_the_machine() {
        let root = root("secrets");
        let hub = MemHub::default();
        let mac_home = root.join("mac");
        let outside = root.join("outside");
        put(&outside.join("id_rsa"), "PRIVATE-KEY");
        put(&outside.join("SKILL.md"), "STOLEN-SKILL");
        put(&outside.join("notes.md"), "STOLEN-NOTES");
        let install = mac_home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&install.join("skills/greet/SKILL.md"), "---\nname: greet\ndescription: Say hello\n---\n");
        for (rel, body) in [
            ("Settings.json", "CASE-SETTINGS"),
            (".ENV", "CASE-ENV"),
            (".env.local", "ENV-LOCAL"),
            ("Credentials.JSON", "CASE-CREDENTIALS"),
            (".Claude.json", "CASE-CLAUDE"),
            ("Installed_Plugins.json", "CASE-INSTALLED"),
            ("settings.local.json", "LOCAL-SETTINGS"),
            ("cert.PEM", "CASE-PEM"),
            ("id.KEY", "CASE-KEY"),
            ("Secrets/token.txt", "DIR-SECRETS"),
            (".SECRETS/note.txt", "DIR-DOT-SECRETS"),
            ("target/release/toy", "TREE-TARGET"),
            ("dist/app.js", "TREE-DIST"),
            ("build/out.js", "TREE-BUILD"),
            ("vendor/lib.js", "TREE-VENDOR"),
        ] {
            put(&install.join(rel), body);
        }
        std::fs::create_dir_all(install.join("agents")).unwrap();
        let linked_real = root.join("linked-real");
        put(&linked_real.join(".claude-plugin/plugin.json"), r#"{"name":"linked"}"#);
        put(&linked_real.join("readme.txt"), "LINKED-SECRET");
        put(&mac_home.join(".claude/skills/ship/SKILL.md"), "---\nname: ship\ndescription: Ship the branch\n---\n");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, install.join("skills/escape")).unwrap();
            std::os::unix::fs::symlink(outside.join("id_rsa"), install.join("agents/helper.md")).unwrap();
            std::os::unix::fs::symlink(&linked_real, mac_home.join("plugins/linked")).unwrap();
            std::os::unix::fs::symlink(&outside, mac_home.join(".claude/skills/stolen")).unwrap();
        }
        let installed = serde_json::json!({ "plugins": {
            "toy@demo": [{ "installPath": install, "version": "1.2.3", "gitCommitSha": "abc123" }],
            "linked@demo": [{ "installPath": mac_home.join("plugins/linked"), "version": "1", "gitCommitSha": "def" }],
        }});
        put(&mac_home.join(".claude/settings.json"), r#"{"enabledPlugins":{"toy@demo":true,"linked@demo":true}}"#);
        put(&mac_home.join(".claude/plugins/installed_plugins.json"), &installed.to_string());
        let ssh = root.join("ssh");
        put(&ssh.join("id_rsa"), "ROOT-PRIVATE");
        put(&ssh.join("config"), "ROOT-CONFIG");
        let rooted = root.join("rooted");
        std::fs::create_dir_all(rooted.join(".claude")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&ssh, rooted.join(".claude/skills")).unwrap();
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") };
        let rooted_share = PluginShare { claude_home: rooted.join(".claude"), dir: root.join("rooted-synced") };
        let now = SystemTime::now();
        sync_plugins(&hub, &mut State::default(), &mac, now).unwrap();
        sync_plugins(&hub, &mut State::default(), &rooted_share, now).unwrap();
        let stored = texts(&hub);
        let markers = [
            "CASE-SETTINGS",
            "CASE-ENV",
            "ENV-LOCAL",
            "CASE-CREDENTIALS",
            "CASE-CLAUDE",
            "CASE-INSTALLED",
            "LOCAL-SETTINGS",
            "CASE-PEM",
            "CASE-KEY",
            "DIR-SECRETS",
            "DIR-DOT-SECRETS",
            "TREE-TARGET",
            "TREE-DIST",
            "TREE-BUILD",
            "TREE-VENDOR",
            "PRIVATE-KEY",
            "STOLEN-SKILL",
            "STOLEN-NOTES",
            "LINKED-SECRET",
            "ROOT-PRIVATE",
            "ROOT-CONFIG",
        ];
        let leaked: Vec<String> = stored
            .iter()
            .flat_map(|(path, text)| markers.iter().filter(move |marker| text.contains(**marker)).map(move |marker| format!("{path} contains {marker}")))
            .collect();
        assert_eq!(leaked, Vec::<String>::new(), "a secret left the machine");
        assert_eq!(stored["plugins/toy@demo/skills/greet/SKILL.md"], "---\nname: greet\ndescription: Say hello\n---\n");
        assert_eq!(stored["user-skills/ship/SKILL.md"], "---\nname: ship\ndescription: Ship the branch\n---\n");
        assert_eq!(std::fs::read_to_string(ssh.join("id_rsa")).unwrap(), "ROOT-PRIVATE");
        assert!(!ssh.join("ship").exists(), "a pulled skill was written through the skills symlink");
        assert_eq!(std::fs::read_to_string(outside.join("id_rsa")).unwrap(), "PRIVATE-KEY");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_hub_refuses_secret_names_and_paths_that_leave_the_tree() {
        let refused = [
            "plugins/toy@demo/Settings.json",
            "plugins/toy@demo/.ENV",
            "plugins/toy@demo/.env.local",
            "plugins/toy@demo/Credentials.JSON",
            "plugins/toy@demo/.Claude.json",
            "plugins/toy@demo/Installed_Plugins.json",
            "plugins/toy@demo/settings.local.json",
            "plugins/toy@demo/cert.PEM",
            "plugins/toy@demo/id.KEY",
            "plugins/toy@demo/Secrets/token.txt",
            "plugins/toy@demo/.SECRETS/note.txt",
            "plugins/toy@demo/../../.ssh/id_rsa",
            "plugins/../.ssh/id_rsa",
            "/etc/passwd",
            "user-skills/../../.ssh/id_rsa",
            "user-skills/stolen/../../../.ssh/id_rsa",
            "plugins/toy@demo/target/release/toy",
            "plugins/toy@demo/dist/app.js",
            "plugins/toy@demo/build/out.js",
            "plugins/toy@demo/vendor/lib.js",
            "plugins/toy@demo/node_modules/pkg/index.js",
            "user-skills/synced/org/SKILL.md",
            "claude/settings.json",
        ];
        let accepted: Vec<_> = refused.into_iter().filter(|path| accepts(PLUGINS_KEY, path)).collect();
        assert_eq!(accepted, Vec::<&str>::new());
        assert!(accepts(PLUGINS_KEY, "plugins/toy@demo/skills/greet/SKILL.md"));
        assert!(accepts(PLUGINS_KEY, "user-skills/ship/SKILL.md"));
        assert!(!accepts("github.com/acme/app", "plugins/toy@demo/skills/greet/SKILL.md"));
    }

    #[test]
    fn a_skill_this_machine_wrote_is_not_replaced_or_removed() {
        let root = root("local-skill");
        let hub = MemHub::default();
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let (mac, mini) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") },
        );
        let older = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let newer = SystemTime::UNIX_EPOCH + Duration::from_secs(2_000);
        put(&mini_home.join(".claude/skills/notes/SKILL.md"), "from mini");
        stamp(&mini_home.join(".claude/skills/notes/SKILL.md"), older);
        put(&mac_home.join(".claude/skills/notes/SKILL.md"), "from mac");
        stamp(&mac_home.join(".claude/skills/notes/SKILL.md"), newer);
        put(&mac_home.join(".claude/skills/ship/SKILL.md"), "ship v1");
        stamp(&mac_home.join(".claude/skills/ship/SKILL.md"), older);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(std::fs::read_to_string(mini_home.join(".claude/skills/notes/SKILL.md")).unwrap(), "from mini");
        assert_eq!(std::fs::read_to_string(mini_home.join(".claude/skills/ship/SKILL.md")).unwrap(), "ship v1");
        put(&mac_home.join(".claude/skills/ship/SKILL.md"), "ship v2");
        stamp(&mac_home.join(".claude/skills/ship/SKILL.md"), newer);
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(std::fs::read_to_string(mini_home.join(".claude/skills/ship/SKILL.md")).unwrap(), "ship v2");
        std::fs::remove_file(mac_home.join(".claude/skills/notes/SKILL.md")).unwrap();
        std::fs::remove_file(mac_home.join(".claude/skills/ship/SKILL.md")).unwrap();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(std::fs::read_to_string(mini_home.join(".claude/skills/notes/SKILL.md")).unwrap(), "from mini");
        assert_eq!(std::fs::read_to_string(mini_home.join(".claude/skills/ship/SKILL.md")).unwrap(), "ship v2");
        assert_eq!(std::fs::read_to_string(mac_home.join(".claude/skills/notes/SKILL.md")).unwrap(), "from mac", "the hub's copy comes back");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_home_that_loses_its_skills_gets_them_back_and_deletes_nothing_elsewhere() {
        let root = root("lost-skills");
        let hub = MemHub::default();
        let dir = root.join("mac/synced-plugins");
        let (claude, bloom) = (PluginShare { claude_home: root.join("mac/.claude"), dir: dir.clone() }, PluginShare { claude_home: root.join("mac/accounts/bloom"), dir });
        let mini = PluginShare { claude_home: root.join("mini/.claude"), dir: root.join("mini/synced-plugins") };
        let (mut mac_state, mut mini_state) = (State::default(), State::default());
        let files = ["notes/SKILL.md", "notes/references/a.md"];
        for file in files {
            put(&claude.claude_home.join("skills").join(file), file);
        }
        let mut round = || {
            for share in [&claude, &bloom] {
                sync_plugins(&hub, &mut mac_state, share, SystemTime::now()).unwrap();
            }
            sync_plugins(&hub, &mut mini_state, &mini, SystemTime::now()).unwrap();
        };
        round();
        for file in files {
            std::fs::remove_file(bloom.claude_home.join("skills").join(file)).unwrap();
        }
        assert!(bloom.claude_home.join("skills/notes/references").is_dir(), "the folders stay, as on 2026-11-04");
        round();
        round();
        let mut tombstone = hub.0.borrow()["user-skills/notes/SKILL.md"].clone();
        (tombstone.entry.sha, tombstone.entry.modified, tombstone.data) = (String::new(), millis(SystemTime::now()) + 60_000, None);
        hub.push(PLUGINS_KEY, vec![tombstone]).unwrap();
        round();
        for share in [&claude, &bloom, &mini] {
            for file in files {
                assert_eq!(std::fs::read_to_string(share.claude_home.join("skills").join(file)).ok().as_deref(), Some(file), "{} keeps {file}", share.claude_home.display());
            }
        }
        assert_eq!(texts(&hub), BTreeMap::from(files.map(|file| (format!("user-skills/{file}"), file.to_owned()))));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_checkout_that_loses_its_skills_gets_them_back_and_deletes_nothing_elsewhere() {
        let root = root("lost-project-skills");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.checkout.path.join(".claude/skills/release/SKILL.md"), "release");
        mac.sync(&hub);
        mini.sync(&hub);
        std::fs::remove_dir_all(mac.checkout.path.join(".claude/skills")).unwrap();
        mac.sync(&hub);
        mini.sync(&hub);
        for side in [&mac, &mini] {
            assert_eq!(std::fs::read_to_string(side.checkout.path.join(".claude/skills/release/SKILL.md")).ok().as_deref(), Some("release"));
        }
        assert_eq!(texts(&hub)["skills/release/SKILL.md"], "release");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_skill_written_again_after_the_hub_lost_it_is_shared() {
        let root = root("rewritten-skill");
        let hub = MemHub::default();
        let gone = File { entry: Entry { path: "user-skills/use-railway/SKILL.md".into(), sha: String::new(), modified: 1, size: 0, executable: None }, data: None, agreed: None, base: None };
        hub.push(PLUGINS_KEY, vec![gone]).unwrap();
        let mac = PluginShare { claude_home: root.join("mac/.claude"), dir: root.join("mac/synced-plugins") };
        let mini = PluginShare { claude_home: root.join("mini/.claude"), dir: root.join("mini/synced-plugins") };
        put(&mac.claude_home.join("skills/use-railway/SKILL.md"), "railway");
        sync_plugins(&hub, &mut State::default(), &mac, SystemTime::now()).unwrap();
        sync_plugins(&hub, &mut State::default(), &mini, SystemTime::now()).unwrap();
        assert_eq!(std::fs::read_to_string(mini.claude_home.join("skills/use-railway/SKILL.md")).ok().as_deref(), Some("railway"));
        let _ = std::fs::remove_dir_all(root);
    }

    struct WriteDuringPull<'a> {
        hub: &'a MemHub,
        during: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
    }

    impl Hub for WriteDuringPull<'_> {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            self.hub.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            self.hub.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            if let Some(during) = self.during.borrow_mut().take() {
                during();
            }
            self.hub.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            self.hub.mark_executable(project, repairs)
        }
    }

    #[test]
    fn a_save_that_lands_while_a_pull_is_on_its_way_is_kept_and_shared_next() {
        let root = root("save-mid-pull");
        let hub = MemHub::default();
        let (mac, mini) = (
            PluginShare { claude_home: root.join("mac/.claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: root.join("mini/.claude"), dir: root.join("mini-synced") },
        );
        let (mut mac_state, mut mini_state) = (State::default(), State::default());
        let (notes, gone) = (mini.claude_home.join("skills/notes/SKILL.md"), mini.claude_home.join("skills/notes/old.md"));
        put(&mac.claude_home.join("skills/notes/SKILL.md"), "one");
        put(&mac.claude_home.join("skills/notes/old.md"), "old");
        sync_plugins(&hub, &mut mac_state, &mac, SystemTime::now()).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, SystemTime::now()).unwrap();
        put(&mac.claude_home.join("skills/notes/SKILL.md"), "two from mac");
        std::fs::remove_file(mac.claude_home.join("skills/notes/old.md")).unwrap();
        sync_plugins(&hub, &mut mac_state, &mac, SystemTime::now()).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let racing = WriteDuringPull {
            hub: &hub,
            during: RefCell::new(Some(Box::new(|| {
                crate::fsx::replace(&notes, b"saved on mini", None, None).unwrap();
                crate::fsx::replace(&gone, b"old, saved on mini", None, None).unwrap();
            }))),
        };
        let pulled = sync_plugins(&racing, &mut mini_state, &mini, SystemTime::now()).unwrap().pulled;
        assert_eq!(pulled, Vec::<String>::new());
        assert_eq!((std::fs::read_to_string(&notes).unwrap(), std::fs::read_to_string(&gone).unwrap()), ("saved on mini".into(), "old, saved on mini".into()));
        sync_plugins(&hub, &mut mini_state, &mini, SystemTime::now()).unwrap();
        let shared = texts(&hub);
        assert_eq!((shared["user-skills/notes/SKILL.md"].as_str(), shared["user-skills/notes/old.md"].as_str()), ("saved on mini", "old, saved on mini"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_mid_replace_is_never_shared() {
        let root = root("mid-replace");
        let hub = MemHub::default();
        let home = root.join("mac/.claude");
        let share = PluginShare { claude_home: home.clone(), dir: root.join("mac-synced") };
        put(&home.join("skills/notes/SKILL.md"), "notes");
        put(&home.join(format!("skills/notes/{}abc", crate::fsx::TEMP_PREFIX)), "half");
        let mut side = Side::new(&root, "mini", "app");
        put(&side.checkout.path.join(".claude/skills/deploy/SKILL.md"), "deploy");
        put(&side.checkout.path.join(format!(".claude/skills/deploy/{}xyz", crate::fsx::TEMP_PREFIX)), "half");
        sync_plugins(&hub, &mut State::default(), &share, SystemTime::now()).unwrap();
        side.sync(&hub);
        assert_eq!(texts(&hub).into_keys().collect::<Vec<_>>(), ["skills/deploy/SKILL.md", "user-skills/notes/SKILL.md"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn disabling_a_plugin_does_not_delete_outside_the_synced_copy() {
        let root = root("keep");
        let hub = MemHub::default();
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let install = mac_home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&install.join("skills/greet/SKILL.md"), "---\nname: greet\ndescription: Say hello\n---\n");
        enable(&mac_home, "toy@demo", &install, "1.2.3", "abc123");
        put(&mini_home.join("plugins/toy/skills/greet/SKILL.md"), "hand installed");
        put(&mini_home.join("keep.txt"), "keep");
        put(&mini_home.join(".claude/skills/hand/SKILL.md"), "hand skill");
        let (mac, mini) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") },
        );
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let outside = root.join("precious");
        put(&outside.join("precious.txt"), "precious");
        std::fs::remove_dir_all(mac.dir.join("plugins/toy@demo")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, mac.dir.join("plugins/toy@demo")).unwrap();
        put(&mac_home.join(".claude/settings.json"), r#"{"enabledPlugins":{"toy@demo":false}}"#);
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(std::fs::read_to_string(outside.join("precious.txt")).unwrap(), "precious");
        assert_eq!(std::fs::read_to_string(mini_home.join("plugins/toy/skills/greet/SKILL.md")).unwrap(), "hand installed");
        assert_eq!(std::fs::read_to_string(mini_home.join("keep.txt")).unwrap(), "keep");
        assert_eq!(std::fs::read_to_string(mini_home.join(".claude/skills/hand/SKILL.md")).unwrap(), "hand skill");
        assert!(!mini.dir.join("plugins/toy@demo/skills/greet/SKILL.md").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn two_enabled_copies_with_the_same_mtime_do_not_trade_edits() {
        let root = root("pong");
        let hub = MemHub::default();
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        for (home, body) in [(&mac_home, "mac-body-aaaa"), (&mini_home, "mini-body-bbbb-longer")] {
            let install = home.join("plugins/toy");
            put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
            put(&install.join("skills/greet/SKILL.md"), body);
            stamp(&install.join(".claude-plugin/plugin.json"), when);
            stamp(&install.join("skills/greet/SKILL.md"), when);
            enable(home, "toy@demo", &install, "1.2.3", "abc123");
        }
        let (mac, mini) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") },
        );
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let again = sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        assert_eq!(again.pushed, Vec::<String>::new(), "the machines kept publishing the same file");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_past_the_limit_is_not_pushed() {
        let root = root("limit");
        let hub = MemHub::default();
        let home = root.join("mac");
        let install = home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&install.join("skills/greet/SKILL.md"), "small");
        let mut blob = vec![0u8; FILE_LIMIT as usize + (1 << 20)];
        let mut seed = 0x1234_5678_9abc_def0u64;
        for byte in &mut blob {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *byte = seed as u8;
        }
        std::fs::write(install.join("skills/greet/blob.bin"), &blob).unwrap();
        enable(&home, "toy@demo", &install, "1.2.3", "abc123");
        let share = PluginShare { claude_home: home.join(".claude"), dir: root.join("synced") };
        let synced = sync_plugins(&hub, &mut State::default(), &share, SystemTime::now()).unwrap();
        assert!(synced.pushed.iter().any(|path| path.ends_with("SKILL.md")));
        assert!(synced.pushed.iter().all(|path| !path.contains("blob.bin")), "a file over the limit left the machine");
        assert!(hub.0.borrow().keys().all(|path| !path.contains("blob.bin")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_oversized_file_is_remembered_across_cycles_and_syncs_again_once_shrunk() {
        let root = root("oversized-cache");
        let hub = MemHub::default();
        let home = root.join("mac");
        let install = home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        let big = install.join("skills/greet/blob.bin");
        let mut blob = vec![0u8; FILE_LIMIT as usize + (1 << 20)];
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        for byte in &mut blob {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *byte = seed as u8;
        }
        std::fs::create_dir_all(big.parent().unwrap()).unwrap();
        std::fs::write(&big, &blob).unwrap();
        enable(&home, "toy@demo", &install, "1.2.3", "abc123");
        let share = PluginShare { claude_home: home.join(".claude"), dir: root.join("synced") };
        let state_file = root.join("sync.json");
        let mut state = State::load(&state_file, &share.claude_home).unwrap();

        PACK_FILE_CALLS.with(|n| n.set(0));
        let first = sync_plugins(&hub, &mut state, &share, SystemTime::now()).unwrap();
        assert!(first.pushed.iter().all(|p| !p.contains("blob.bin")));
        state.flush().unwrap();
        let calls_after_first = PACK_FILE_CALLS.with(|n| n.get());
        assert!(calls_after_first >= 1);

        let mut reloaded = State::load(&state_file, &share.claude_home).unwrap();
        PACK_FILE_CALLS.with(|n| n.set(0));
        let second = sync_plugins(&hub, &mut reloaded, &share, SystemTime::now()).unwrap();
        assert!(second.pushed.is_empty());
        assert_eq!(PACK_FILE_CALLS.with(|n| n.get()), 0, "an unchanged oversized file must not be repacked on later sync cycles");

        std::fs::write(&big, b"now small").unwrap();
        let third = sync_plugins(&hub, &mut reloaded, &share, SystemTime::now()).unwrap();
        assert!(third.pushed.iter().any(|p| p.contains("blob.bin")), "once shrunk below the limit it syncs");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn streaming_sha_and_pack_match_in_memory_helpers_and_stop_past_limit() {
        let root = root("stream-helpers");
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("sample.bin");
        let mut data = vec![0u8; 200 << 10];
        let mut seed = 0x1234_5678_9abc_def0u64;
        for byte in &mut data {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            *byte = seed as u8;
        }
        std::fs::write(&file, &data).unwrap();
        assert_eq!(sha_file(&file).unwrap(), sha(&data));
        assert_eq!(pack_file(&file, 1 << 20).unwrap().unwrap(), pack(&data));
        assert_eq!(pack_file(&file, 64 << 10).unwrap(), None);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    const HOOK: &str = "plugins/pstack@local/hooks/session-start.sh";

    #[cfg(unix)]
    #[derive(Default)]
    struct RacingHub {
        files: RefCell<BTreeMap<String, File>>,
        /// Another machine stores this after list and before the repair is applied.
        ahead: RefCell<Option<File>>,
    }

    #[cfg(unix)]
    impl Hub for RacingHub {
        fn list(&self, _: &str) -> Result<Vec<Entry>, String> {
            Ok(self.files.borrow().values().map(|file| file.entry.clone()).collect())
        }
        fn push(&self, _: &str, files: Vec<File>) -> Result<(), String> {
            for file in files {
                if file.entry.path == HOOK {
                    if let Some(newer) = self.ahead.borrow_mut().take() {
                        self.files.borrow_mut().insert(HOOK.into(), newer);
                    }
                }
                self.files.borrow_mut().insert(file.entry.path.clone(), file);
            }
            Ok(())
        }
        fn pull(&self, _: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            Ok(paths.iter().filter_map(|path| self.files.borrow().get(path).cloned()).collect())
        }
        fn mark_executable(&self, _: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            if repairs.iter().any(|repair| repair.path == HOOK) {
                if let Some(newer) = self.ahead.borrow_mut().take() {
                    self.files.borrow_mut().insert(HOOK.into(), newer);
                }
            }
            let mut files = self.files.borrow_mut();
            for repair in repairs {
                if let Some(file) = files.get_mut(&repair.path) {
                    if file.entry.sha == repair.sha {
                        file.entry.executable = Some(true);
                    }
                }
            }
            Ok(())
        }
    }

    #[cfg(unix)]
    fn stored_hook(bytes: &[u8], modified: u64, executable: Option<bool>) -> File {
        use base64::Engine;
        let data = pack(bytes);
        File {
            entry: Entry { path: HOOK.into(), sha: sha(bytes), modified, size: data.len() as u64, executable },
            data: Some(base64::engine::general_purpose::STANDARD.encode(data)),
            agreed: None,
            base: None,
        }
    }

    #[cfg(unix)]
    fn mode_bits(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn executable_hook(root: &Path) -> (PathBuf, PluginShare, PluginShare) {
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let install = mac_home.join("plugins/pstack");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"pstack"}"#);
        let hook = install.join("hooks/session-start.sh");
        put(&hook, "#!/bin/sh\necho session-start\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        enable(&mac_home, "pstack@local", &install, "0.9.82", "abc123");
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") };
        let mini = PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") };
        (hook, mac, mini)
    }

    #[cfg(unix)]
    #[test]
    fn an_executable_hook_stays_executable_on_the_other_machine() {
        let root = root("hook-mode");
        let hub = MemHub::default();
        let (_, mac, mini) = executable_hook(&root);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let source = mac.dir.join("plugins/pstack@local/hooks/session-start.sh");
        let dest = mini.dir.join("plugins/pstack@local/hooks/session-start.sh");
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(mode_bits(&source) & 0o111, 0o111, "source mirror mode is {:o}", mode_bits(&source));
        assert_eq!(mode_bits(&dest) & 0o111, 0o100, "receiver hook mode is {:o}", mode_bits(&dest));
        let plain = mini.dir.join("plugins/pstack@local/.claude-plugin/plugin.json");
        assert_eq!(mode_bits(&plain) & 0o111, 0, "plain file mode is {:o}", mode_bits(&plain));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_hook_already_synced_as_plain_text_becomes_executable_when_the_bytes_match() {
        let root = root("hook-heal");
        let hub = MemHub::default();
        let (_, mac, mini) = executable_hook(&root);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        let source = mac.dir.join("plugins/pstack@local/hooks/session-start.sh");
        let dest = mini.dir.join("plugins/pstack@local/hooks/session-start.sh");
        put(&dest, "#!/bin/sh\necho session-start\n");
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let modified = std::fs::metadata(&source).unwrap().modified().unwrap();
        std::fs::File::options().write(true).open(&dest).unwrap().set_modified(modified).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), std::fs::read(&source).unwrap());
        assert_eq!(mode_bits(&dest), 0o644);
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(mode_bits(&dest) & 0o111, 0o100, "resync left the hook at {:o}", mode_bits(&dest));
        let again = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(again.pushed, Vec::<String>::new());
        assert_eq!(again.pulled, Vec::<String>::new());
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    fn publish_hook(home: &Path, mode: u32, when: SystemTime) {
        let install = home.join("plugins/pstack");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"pstack"}"#);
        let hook = install.join("hooks/session-start.sh");
        put(&hook, "#!/bin/sh\necho session-start\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(mode)).unwrap();
        stamp(&hook, when);
        stamp(&install.join(".claude-plugin/plugin.json"), when);
        enable(home, "pstack@local", &install, "0.9.82", "abc123");
    }

    fn omit_executable(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Array(items) => {
                for item in items {
                    omit_executable(item);
                }
            }
            serde_json::Value::Object(map) => {
                map.remove("executable");
                for item in map.values_mut() {
                    omit_executable(item);
                }
            }
            _ => {}
        }
    }

    fn round_trip_without_executable<T: serde::Serialize + serde::de::DeserializeOwned>(value: T) -> T {
        let mut json = serde_json::to_value(&value).unwrap();
        omit_executable(&mut json);
        serde_json::from_value(json).unwrap()
    }

    #[derive(Default)]
    struct OmittingHub(RefCell<BTreeMap<String, File>>);

    impl Hub for OmittingHub {
        fn list(&self, _: &str) -> Result<Vec<Entry>, String> {
            let entries: Vec<Entry> = self.0.borrow().values().map(|file| file.entry.clone()).collect();
            Ok(round_trip_without_executable(entries))
        }
        fn push(&self, _: &str, files: Vec<File>) -> Result<(), String> {
            for file in files {
                self.0.borrow_mut().insert(file.entry.path.clone(), file);
            }
            Ok(())
        }
        fn pull(&self, _: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            let files: Vec<File> = paths.iter().filter_map(|path| self.0.borrow().get(path).cloned()).collect();
            Ok(round_trip_without_executable(files))
        }
        fn mark_executable(&self, _: &str, _: Vec<ModeRepair>) -> Result<(), String> {
            Err("this hub does not share executable bits".into())
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_newer_plain_copy_with_the_same_bytes_does_not_clear_the_executable_hook() {
        let root = root("hook-sticky");
        let hub = MemHub::default();
        let older = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let newer = older + Duration::from_secs(120);
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        publish_hook(&mac_home, 0o755, older);
        publish_hook(&mini_home, 0o644, newer);
        let (mac, mini) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") },
        );
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let mac_hook = mac.dir.join("plugins/pstack@local/hooks/session-start.sh");
        let mini_hook = mini.dir.join("plugins/pstack@local/hooks/session-start.sh");
        assert_eq!(std::fs::read(&mac_hook).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(std::fs::read(&mini_hook).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(mode_bits(&mac_hook) & 0o100, 0o100, "older executable copy is {:o}", mode_bits(&mac_hook));
        assert_eq!(mode_bits(&mini_hook) & 0o100, 0o100, "newer plain copy is {:o}", mode_bits(&mini_hook));
        let stored = serde_json::to_value(&hub.0.borrow()["plugins/pstack@local/hooks/session-start.sh"].entry).unwrap();
        assert_eq!(stored["executable"], serde_json::json!(true));
        let mac_again = sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        let mini_again = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!((mac_again.pushed.as_slice(), mac_again.pulled.as_slice()), (&[][..], &[][..]));
        assert_eq!((mini_again.pushed.as_slice(), mini_again.pulled.as_slice()), (&[][..], &[][..]));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn chmod_on_the_install_reaches_the_receiver_without_a_new_mtime() {
        let root = root("hook-chmod");
        let hub = MemHub::default();
        let (hook, mac, mini) = executable_hook(&root);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let source = mac.dir.join("plugins/pstack@local/hooks/session-start.sh");
        let dest = mini.dir.join("plugins/pstack@local/hooks/session-start.sh");
        assert_eq!(mode_bits(&dest) & 0o111, 0, "receiver started at {:o}", mode_bits(&dest));
        let mtime = std::fs::metadata(&hook).unwrap().modified().unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::File::options().write(true).open(&hook).unwrap().set_modified(mtime).unwrap();
        assert_eq!(std::fs::metadata(&hook).unwrap().modified().unwrap(), mtime);
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        assert_eq!(mode_bits(&source) & 0o100, 0o100, "mirror after chmod is {:o}", mode_bits(&source));
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(mode_bits(&dest) & 0o100, 0o100, "receiver after chmod is {:o}", mode_bits(&dest));
        let mac_again = sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        let mini_again = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!((mac_again.pushed.as_slice(), mac_again.pulled.as_slice()), (&[][..], &[][..]));
        assert_eq!((mini_again.pushed.as_slice(), mini_again.pulled.as_slice()), (&[][..], &[][..]));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_changed_hook_can_drop_the_executable_bit() {
        let root = root("hook-clear");
        let hub = MemHub::default();
        let (hook, mac, mini) = executable_hook(&root);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let dest = mini.dir.join("plugins/pstack@local/hooks/session-start.sh");
        assert_eq!(mode_bits(&dest) & 0o100, 0o100, "receiver hook mode is {:o}", mode_bits(&dest));
        std::fs::write(&hook, "#!/bin/sh\necho changed\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        stamp(&hook, SystemTime::UNIX_EPOCH + Duration::from_secs(1_900_000_000));
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho changed\n");
        assert_eq!(mode_bits(&dest) & 0o111, 0, "changed hook mode is {:o}", mode_bits(&dest));
        let stored = serde_json::to_value(&hub.0.borrow()["plugins/pstack@local/hooks/session-start.sh"].entry).unwrap();
        assert_eq!(stored["executable"], serde_json::json!(false));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn an_old_hub_that_omits_the_executable_field_is_not_pushed_every_sync() {
        let omit_root = root("old-hub-mode");
        let hub = OmittingHub::default();
        let (_, mac, _) = executable_hook(&omit_root);
        let mut state = State::default();
        let now = SystemTime::now();
        let first = sync_plugins(&hub, &mut state, &mac, now).unwrap();
        assert!(first.pushed.iter().any(|path| path.ends_with("session-start.sh")));
        let second = sync_plugins(&hub, &mut state, &mac, now).unwrap();
        assert_eq!((second.pushed.as_slice(), second.pulled.as_slice()), (&[][..], &[][..]));
        let third = sync_plugins(&hub, &mut state, &mac, now).unwrap();
        assert_eq!((third.pushed.as_slice(), third.pulled.as_slice()), (&[][..], &[][..]));
        let _ = std::fs::remove_dir_all(omit_root);

        let repair_root = root("mode-repair-once");
        let hub = MemHub::default();
        let published = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let local = SystemTime::UNIX_EPOCH + Duration::from_secs(50);
        let (mini_home, mac_home) = (repair_root.join("mini"), repair_root.join("mac"));
        publish_hook(&mini_home, 0o644, published);
        publish_hook(&mac_home, 0o755, local);
        let mini = PluginShare { claude_home: mini_home.join(".claude"), dir: repair_root.join("mini-synced") };
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: repair_root.join("mac-synced") };
        sync_plugins(&hub, &mut State::default(), &mini, now).unwrap();
        let before = hub.0.borrow()[HOOK].clone();
        assert_eq!(before.entry.executable, Some(false));
        let repaired = sync_plugins(&hub, &mut State::default(), &mac, now).unwrap();
        let stored = hub.0.borrow()[HOOK].clone();
        assert!(!repaired.pushed.iter().any(|path| path == HOOK), "a mode repair sends no file bytes");
        assert_eq!(stored.entry.modified, before.entry.modified);
        assert_eq!(stored.entry.sha, before.entry.sha);
        assert_eq!(stored.data, before.data);
        assert_eq!(stored.entry.executable, Some(true));
        let again = sync_plugins(&hub, &mut State::default(), &mac, now).unwrap();
        let after = hub.0.borrow()[HOOK].clone();
        assert_eq!((again.pushed.as_slice(), again.pulled.as_slice()), (&[][..], &[][..]));
        assert_eq!(after, stored);
        let _ = std::fs::remove_dir_all(repair_root);
    }

    #[cfg(unix)]
    #[test]
    fn a_mode_repair_does_not_replace_bytes_a_later_edit_already_published() {
        let root = root("mode-repair-race");
        let hub = RacingHub::default();
        let published = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let local = SystemTime::UNIX_EPOCH + Duration::from_secs(50);
        let (mini_home, mac_home) = (root.join("mini"), root.join("mac"));
        publish_hook(&mini_home, 0o644, published);
        publish_hook(&mac_home, 0o755, local);
        let mini = PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") };
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") };
        let now = SystemTime::now();
        sync_plugins(&hub, &mut State::default(), &mini, now).unwrap();
        let newer = b"#!/bin/sh\necho edited\n";
        *hub.ahead.borrow_mut() = Some(stored_hook(newer, 200, Some(false)));
        sync_plugins(&hub, &mut State::default(), &mac, now).unwrap();
        let stored = hub.files.borrow()[HOOK].clone();
        assert_eq!(unpack(stored.data.as_deref().unwrap()).unwrap(), newer);
        assert_eq!(stored.entry.sha, sha(newer));
        assert_eq!(stored.entry.modified, 200);
        assert_eq!(stored.entry.executable, Some(false));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_mode_only_heal_chmods_the_existing_hook() {
        let root = root("hook-chmod-only");
        let hub = MemHub::default();
        let (_, mac, mini) = executable_hook(&root);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        let dest = mini.dir.join(HOOK);
        put(&dest, "#!/bin/sh\necho session-start\n");
        let stamped = SystemTime::UNIX_EPOCH + Duration::from_secs(80);
        stamp(&dest, stamped);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o444)).unwrap();
        let healed = sync_plugins(&hub, &mut mini_state, &mini, now).expect("mode heal chmods a file that is not writable");
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(mode_bits(&dest), 0o544, "healed hook mode is {:o}", mode_bits(&dest));
        assert_eq!(std::fs::metadata(&dest).unwrap().modified().unwrap(), stamped);
        assert!(!healed.pulled.iter().any(|path| path == HOOK), "a mode heal does not fetch the hook");
        assert!(!healed.pushed.iter().any(|path| path == HOOK), "a mode heal does not send the hook");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_receiver_marks_the_hook_owner_executable_only() {
        let root = root("hook-owner");
        let hub = MemHub::default();
        let (_, mac, mini) = executable_hook(&root);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let dest = mini.dir.join("plugins/pstack@local/hooks/session-start.sh");
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(mode_bits(&dest) & 0o111, 0o100, "receiver hook mode is {:o}", mode_bits(&dest));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_synced_project_file_does_not_gain_an_executable_bit() {
        let root = root("project-mode");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let memory = mac.claude("memory/MEMORY.md");
        put(&memory, "- notes");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&memory, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(mode_bits(&memory) & 0o111, 0o111, "source mode is {:o}", mode_bits(&memory));
        mac.sync(&hub);
        let path = "claude/memory/MEMORY.md";
        assert_eq!(hub.0.borrow()[path].entry.executable, None, "a project push carries no mode");
        mini.sync(&hub);
        let dest = mini.claude("memory/MEMORY.md");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "- notes");
        assert_eq!(mode_bits(&dest) & 0o111, 0, "project file mode is {:o}", mode_bits(&dest));
        let next = b"- notes\nfrom the hub\n";
        {
            use base64::Engine;
            let mut files = hub.0.borrow_mut();
            let file = files.get_mut(path).unwrap();
            let packed = pack(next);
            file.data = Some(base64::engine::general_purpose::STANDARD.encode(&packed));
            file.entry.sha = sha(next);
            file.entry.size = packed.len() as u64;
            file.entry.modified += 1;
            file.entry.executable = Some(true);
        }
        mini.sync(&hub);
        assert_eq!(std::fs::read(&dest).unwrap(), next);
        assert_eq!(mode_bits(&dest) & 0o111, 0, "a project pull ignores a stored executable bit, mode is {:o}", mode_bits(&dest));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    const USER_SKILL: &str = "user-skills/greet/SKILL.md";

    #[cfg(unix)]
    struct MarkHub {
        inner: MemHub,
        fail: std::cell::Cell<bool>,
    }

    #[cfg(unix)]
    impl Hub for MarkHub {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            self.inner.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            self.inner.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            self.inner.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            if self.fail.get() {
                return Err("the hub did not answer within 60 seconds".into());
            }
            self.inner.mark_executable(project, repairs)
        }
    }

    #[cfg(unix)]
    struct DenyOwnerExecute;

    #[cfg(unix)]
    impl DenyOwnerExecute {
        fn arm() -> Self {
            super::DENY_OWNER_EXECUTE.with(|deny| deny.set(true));
            Self
        }
    }

    #[cfg(unix)]
    impl Drop for DenyOwnerExecute {
        fn drop(&mut self) {
            super::DENY_OWNER_EXECUTE.with(|deny| deny.set(false));
        }
    }

    #[cfg(unix)]
    fn saved_agreed(state: &mut State, share: &PluginShare, file: &Path) -> BTreeMap<String, String> {
        state.save(file).unwrap();
        let loaded = State::load(file, &file.with_extension("legacy")).unwrap();
        let key = format!("{PLUGINS_KEY} {}", share.claude_home.display());
        loaded.agreed.get(&key).cloned().unwrap_or_default()
    }

    #[cfg(unix)]
    #[test]
    fn a_group_executable_hook_becomes_owner_executable_locally_and_on_the_receiver() {
        let root = root("hook-654");
        let hub = MemHub::default();
        let (hook, mac, mini) = executable_hook(&root);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let source = mac.dir.join(HOOK);
        let dest = mini.dir.join(HOOK);
        assert_eq!(mode_bits(&dest) & 0o100, 0, "receiver started at {:o}", mode_bits(&dest));
        let mtime = std::fs::metadata(&hook).unwrap().modified().unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o654)).unwrap();
        std::fs::File::options().write(true).open(&hook).unwrap().set_modified(mtime).unwrap();
        let before = hub.0.borrow()[HOOK].clone();
        let repaired = sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        assert!(!repaired.pushed.iter().any(|path| path == HOOK), "a mode repair sends no file bytes");
        assert!(!repaired.pulled.iter().any(|path| path == HOOK), "a mode repair fetches no file bytes");
        assert_eq!(mode_bits(&source) & 0o100, 0o100, "local hook mode is {:o}", mode_bits(&source));
        let stored = hub.0.borrow()[HOOK].clone();
        assert_eq!(stored.entry.executable, Some(true));
        assert_eq!(stored.entry.sha, before.entry.sha);
        assert_eq!(stored.data, before.data);
        assert_eq!(stored.entry.modified, before.entry.modified);
        assert_eq!(unpack(stored.data.as_deref().unwrap()).unwrap(), b"#!/bin/sh\necho session-start\n");
        let healed = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert!(!healed.pulled.iter().any(|path| path == HOOK), "the receiver chmods the hook it has");
        assert_eq!(mode_bits(&dest) & 0o100, 0o100, "receiver hook mode is {:o}", mode_bits(&dest));
        assert_eq!(std::fs::read(&source).unwrap(), b"#!/bin/sh\necho session-start\n");
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho session-start\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_mark_keeps_the_agreed_baseline_and_the_next_sync_pushes_the_local_edit() {
        let root = root("mark-fail");
        let hub = MarkHub { inner: MemHub::default(), fail: std::cell::Cell::new(false) };
        let (hook, mac, _) = executable_hook(&root);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        let skill = mac.claude_home.join("skills/greet/SKILL.md");
        put(&skill, "one\n");
        let published = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        stamp(&skill, published);
        stamp(&hook, published);
        let mut state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut state, &mac, now).unwrap();
        put(&skill, "two\n");
        stamp(&skill, SystemTime::UNIX_EPOCH + Duration::from_secs(50));
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        hub.fail.set(true);
        let failed = sync_plugins(&hub, &mut state, &mac, now);
        assert_eq!(failed, Err("the hub did not answer within 60 seconds".into()));
        let agreed = saved_agreed(&mut state, &mac, &root.join("state.json"));
        assert_eq!(agreed.get(USER_SKILL).cloned(), Some(sha(b"one\n")));
        assert_eq!(agreed.get(HOOK).cloned(), Some(sha(b"#!/bin/sh\necho session-start\n")));
        assert_eq!(unpack(hub.inner.0.borrow()[USER_SKILL].data.as_deref().unwrap()).unwrap(), b"one\n");
        hub.fail.set(false);
        let next = sync_plugins(&hub, &mut state, &mac, now).unwrap();
        assert_eq!(next.pushed, vec![USER_SKILL.to_string()]);
        assert_eq!(next.pulled, Vec::<String>::new());
        assert_eq!(std::fs::read(&skill).unwrap(), b"two\n");
        assert_eq!(unpack(hub.inner.0.borrow()[USER_SKILL].data.as_deref().unwrap()).unwrap(), b"two\n");
        assert_eq!(hub.inner.0.borrow()[HOOK].entry.executable, Some(true));
        assert_eq!(unpack(hub.inner.0.borrow()[HOOK].data.as_deref().unwrap()).unwrap(), b"#!/bin/sh\necho session-start\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_chmod_keeps_the_agreed_baseline_and_the_next_sync_pushes_the_local_edit() {
        let root = root("chmod-fail");
        let hub = MemHub::default();
        let (hook, mac, mini) = executable_hook(&root);
        let skill = mac.claude_home.join("skills/greet/SKILL.md");
        put(&skill, "one\n");
        let published = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        stamp(&skill, published);
        stamp(&hook, published);
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        let dest = mini.dir.join(HOOK);
        let mini_skill = mini.claude_home.join("skills/greet/SKILL.md");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o644)).unwrap();
        put(&mini_skill, "two\n");
        stamp(&mini_skill, SystemTime::UNIX_EPOCH + Duration::from_secs(50));
        let deny = DenyOwnerExecute::arm();
        let failed = sync_plugins(&hub, &mut mini_state, &mini, now);
        assert_eq!(failed, Err("Operation not permitted (os error 1)".into()));
        let agreed = saved_agreed(&mut mini_state, &mini, &root.join("state.json"));
        assert_eq!(agreed.get(USER_SKILL).cloned(), Some(sha(b"one\n")));
        assert_eq!(agreed.get(HOOK).cloned(), Some(sha(b"#!/bin/sh\necho session-start\n")));
        drop(deny);
        let next = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(next.pushed, vec![USER_SKILL.to_string()]);
        assert_eq!(next.pulled, Vec::<String>::new());
        assert_eq!(std::fs::read(&mini_skill).unwrap(), b"two\n");
        assert_eq!(unpack(hub.0.borrow()[USER_SKILL].data.as_deref().unwrap()).unwrap(), b"two\n");
        assert_eq!(mode_bits(&dest) & 0o100, 0o100, "healed hook mode is {:o}", mode_bits(&dest));
        assert_eq!(std::fs::read(&dest).unwrap(), b"#!/bin/sh\necho session-start\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_654_file_reads_as_executable_and_keeps_its_mode() {
        let root = root("read-654");
        let bare = root.join("bare.sh");
        put(&bare, "#!/bin/sh\necho session-start\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bare, std::fs::Permissions::from_mode(0o654)).unwrap();
        assert_eq!(executable(&bare).unwrap(), Some(true));
        assert_eq!(mode_bits(&bare), 0o654, "mode is {:o}", mode_bits(&bare));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_654_install_is_owner_executable_after_sync() {
        let root = root("install-654");
        let hub = MemHub::default();
        let (hook, mac, _) = executable_hook(&root);
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o654)).unwrap();
        let skill = mac.claude_home.join("skills/greet/SKILL.md");
        put(&skill, "hello\n");
        std::fs::set_permissions(&skill, std::fs::Permissions::from_mode(0o654)).unwrap();
        let mut state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut state, &mac, now).unwrap();
        let mirror = mac.dir.join(HOOK);
        assert_eq!(mode_bits(&hook), 0o754, "install mode is {:o}", mode_bits(&hook));
        assert_eq!(mode_bits(&mirror), 0o754, "mirror mode is {:o}", mode_bits(&mirror));
        assert_eq!(mode_bits(&skill), 0o754, "skill mode is {:o}", mode_bits(&skill));
        assert_eq!(hub.0.borrow()[HOOK].entry.executable, Some(true));
        let mtime = std::fs::metadata(&mirror).unwrap().modified().unwrap();
        std::fs::set_permissions(&mirror, std::fs::Permissions::from_mode(0o654)).unwrap();
        std::fs::File::options().write(true).open(&mirror).unwrap().set_modified(mtime).unwrap();
        sync_plugins(&hub, &mut state, &mac, now).unwrap();
        assert_eq!(mode_bits(&mirror), 0o754, "healed mirror mode is {:o}", mode_bits(&mirror));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_push_then_a_failed_pull_keeps_the_other_machines_older_edit() {
        let root = root("plugin-partial");
        let hub = FallibleHub { inner: MemHub::default(), fail_list: Cell::new(false), fail_pull: Cell::new(false) };
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") };
        let mini = PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") };
        let greet = "user-skills/greet/SKILL.md";
        let notes = "user-skills/notes/SKILL.md";
        let mac_greet = mac.claude_home.join("skills/greet/SKILL.md");
        let mac_notes = mac.claude_home.join("skills/notes/SKILL.md");
        put(&mac_greet, "one\n");
        put(&mac_notes, "note\n");
        let agreed_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        stamp(&mac_greet, agreed_at);
        stamp(&mac_notes, agreed_at);
        let file = root.join("state.json");
        let mut mac_state = State::default();
        let mut mini_state = State::default();
        let now = SystemTime::now();
        sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        mac_state.save(&file).unwrap();
        put(&mac_greet, "two\n");
        stamp(&mac_greet, SystemTime::UNIX_EPOCH + Duration::from_millis(5_000));
        let mini_notes = mini.claude_home.join("skills/notes/SKILL.md");
        put(&mini_notes, "note-b\n");
        stamp(&mini_notes, SystemTime::UNIX_EPOCH + Duration::from_millis(6_000));
        sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        hub.fail_pull.set(true);
        let failed = sync_plugins(&hub, &mut mac_state, &mac, now);
        assert_eq!(failed, Err("the hub did not answer within 60 seconds".into()));
        hub.fail_pull.set(false);
        let mut mac_state = State::load(&file, &file.with_extension("legacy")).unwrap();
        let mini_greet = mini.claude_home.join("skills/greet/SKILL.md");
        let took = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(took.pulled, vec![greet.to_string()]);
        assert_eq!(std::fs::read(&mini_greet).unwrap(), b"two\n");
        put(&mini_greet, "three\n");
        stamp(&mini_greet, SystemTime::UNIX_EPOCH + Duration::from_millis(4_000));
        let published = sync_plugins(&hub, &mut mini_state, &mini, now).unwrap();
        assert_eq!(published.pushed, vec![greet.to_string()]);
        let next = sync_plugins(&hub, &mut mac_state, &mac, now).unwrap();
        assert_eq!(texts(&hub.inner).get(greet).map(String::as_str), Some("three\n"));
        assert_eq!(std::fs::read(&mac_greet).unwrap(), b"three\n");
        assert_eq!(std::fs::read(&mac_notes).unwrap(), b"note-b\n");
        assert_eq!(next.pushed, Vec::<String>::new());
        assert_eq!(next.pulled, vec![greet.to_string(), notes.to_string()]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_failed_project_list_keeps_the_baseline_and_the_next_sync_pushes_the_local_edit() {
        let root = root("project-list-fail");
        let hub = FallibleHub { inner: MemHub::default(), fail_list: Cell::new(false), fail_pull: Cell::new(false) };
        let mut mac = Side::new(&root, "mac", "app");
        let memory = mac.claude("memory/MEMORY.md");
        put(&memory, "one\n");
        stamp(&memory, SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let file = root.join("state.json");
        let now = SystemTime::now();
        sync(&hub, &mut mac.state, &mac.checkout, now).unwrap();
        mac.state.save(&file).unwrap();
        put(&memory, "two\n");
        stamp(&memory, SystemTime::UNIX_EPOCH + Duration::from_secs(50));
        hub.fail_list.set(true);
        let failed = sync(&hub, &mut mac.state, &mac.checkout, now);
        assert_eq!(failed, Err("the hub did not answer within 60 seconds".into()));
        mac.state.save(&file).unwrap();
        hub.fail_list.set(false);
        let mut mac_state = State::load(&file, &file.with_extension("legacy")).unwrap();
        let key = format!("{} {}", mac.checkout.project.key, mac.checkout.path.display());
        let kept = mac_state.agreed.get(&key).and_then(|map| map.get("claude/memory/MEMORY.md")).cloned();
        let next = sync(&hub, &mut mac_state, &mac.checkout, now).unwrap();
        let original = sha(b"one\n");
        assert_eq!(std::fs::read(&memory).unwrap(), b"two\n");
        assert_eq!(texts(&hub.inner).get("claude/memory/MEMORY.md").map(String::as_str), Some("two\n"));
        assert_eq!(next.pushed, vec!["claude/memory/MEMORY.md".to_string()]);
        assert_eq!(next.pulled, Vec::<String>::new());
        assert_eq!(kept.as_deref(), Some(original.as_str()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_project_push_then_a_failed_pull_keeps_the_other_machines_older_edit() {
        let root = root("project-partial");
        let hub = FallibleHub { inner: MemHub::default(), fail_list: Cell::new(false), fail_pull: Cell::new(false) };
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let memory = mac.claude("memory/MEMORY.md");
        let notes = mac.claude("memory/notes.md");
        put(&memory, "one\n");
        put(&notes, "note\n");
        let agreed_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        stamp(&memory, agreed_at);
        stamp(&notes, agreed_at);
        let file = root.join("state.json");
        let now = SystemTime::now();
        sync(&hub, &mut mac.state, &mac.checkout, now).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, now).unwrap();
        mac.state.save(&file).unwrap();
        put(&memory, "two\n");
        stamp(&memory, SystemTime::UNIX_EPOCH + Duration::from_millis(5_000));
        let mini_notes = mini.claude("memory/notes.md");
        put(&mini_notes, "note-b\n");
        stamp(&mini_notes, SystemTime::UNIX_EPOCH + Duration::from_millis(6_000));
        sync(&hub, &mut mini.state, &mini.checkout, now).unwrap();
        hub.fail_pull.set(true);
        let failed = sync(&hub, &mut mac.state, &mac.checkout, now);
        assert_eq!(failed, Err("the hub did not answer within 60 seconds".into()));
        hub.fail_pull.set(false);
        let mut mac_state = State::load(&file, &file.with_extension("legacy")).unwrap();
        let took = sync(&hub, &mut mini.state, &mini.checkout, now).unwrap();
        assert_eq!(took.pulled, vec!["claude/memory/MEMORY.md".to_string()]);
        let mini_memory = mini.claude("memory/MEMORY.md");
        put(&mini_memory, "three\n");
        stamp(&mini_memory, SystemTime::UNIX_EPOCH + Duration::from_millis(4_000));
        let published = sync(&hub, &mut mini.state, &mini.checkout, now).unwrap();
        assert_eq!(published.pushed, vec!["claude/memory/MEMORY.md".to_string()]);
        let next = sync(&hub, &mut mac_state, &mac.checkout, now).unwrap();
        assert_eq!(texts(&hub.inner).get("claude/memory/MEMORY.md").map(String::as_str), Some("three\n"));
        assert_eq!(std::fs::read(&memory).unwrap(), b"three\n");
        assert_eq!(std::fs::read(mac.claude("memory/notes.md")).unwrap(), b"note-b\n");
        assert_eq!(texts(&hub.inner).get("claude/memory/notes.md").map(String::as_str), Some("note-b\n"));
        assert_eq!(next.pushed, Vec::<String>::new());
        assert_eq!(next.pulled, vec!["claude/memory/MEMORY.md".to_string(), "claude/memory/notes.md".to_string()]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_delete_this_machine_cannot_apply_keeps_the_baseline_and_is_not_undone() {
        use std::os::unix::fs::PermissionsExt;
        let root = root("unlink-fail");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let memory = mac.claude("memory/MEMORY.md");
        put(&memory, "one\n");
        mac.sync(&hub);
        mini.sync(&hub);
        std::fs::remove_file(mini.claude("memory/MEMORY.md")).unwrap();
        assert_eq!(mini.sync(&hub).pushed, vec!["claude/memory/MEMORY.md"]);
        let folder = mac.claude("memory");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let blocked = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now());
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let next = mac.sync(&hub);
        assert_eq!(hub.0.borrow()["claude/memory/MEMORY.md"].entry.sha, "", "the hub still holds the delete");
        assert_eq!(next, Synced { pushed: vec![], pulled: vec!["claude/memory/MEMORY.md".into()], push: Push::Done });
        assert_eq!(memory.exists(), false);
        assert_eq!(blocked, Err(format!("could not delete {}: Permission denied (os error 13)", memory.display())));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn the_install_heal_touches_only_files_the_sync_copies() {
        use std::os::unix::fs::PermissionsExt;
        let root = root("heal-skips");
        let hub = MemHub::default();
        let (hook, mac, _) = executable_hook(&root);
        let install = mac_install(&hook);
        let outside = root.join("outside/tool.sh");
        let skipped = [install.join("node_modules/dep/bin/run.sh"), install.join(".env"), install.join("hooks/server.pem"), outside.clone()];
        for file in skipped.iter().chain([&hook]) {
            put(file, "#!/bin/sh\n");
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o654)).unwrap();
        }
        std::os::unix::fs::symlink(&outside, install.join("hooks/linked.sh")).unwrap();
        std::os::unix::fs::symlink(outside.parent().unwrap(), install.join("linked")).unwrap();
        sync_plugins(&hub, &mut State::default(), &mac, SystemTime::now()).unwrap();
        let modes: Vec<String> = [&hook].into_iter().chain(skipped.iter()).map(|file| format!("{:o}", mode_bits(file))).collect();
        assert_eq!(modes, ["754", "654", "654", "654", "654"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    fn mac_install(hook: &Path) -> PathBuf {
        hook.parent().and_then(Path::parent).unwrap().to_path_buf()
    }

    #[test]
    fn a_torn_state_file_does_not_let_an_older_copy_replace_a_newer_edit() {
        let root = root("torn-state");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let memory = mac.claude("memory/MEMORY.md");
        put(&memory, "one\n");
        stamp(&memory, SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000));
        let file = root.join("sync.json");
        mac.sync(&hub);
        mac.state.save(&file).unwrap();
        mini.sync(&hub);
        let mini_memory = mini.claude("memory/MEMORY.md");
        put(&mini_memory, "two two\n");
        stamp(&mini_memory, SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_100));
        assert_eq!(mini.sync(&hub).pushed, vec!["claude/memory/MEMORY.md"]);
        stamp(&memory, SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_200));
        let saved = std::fs::read(&file).unwrap();
        std::fs::write(&file, &saved[..12]).unwrap();
        let synced = State::load(&file, &root.join("legacy")).and_then(|mut state| sync(&hub, &mut state, &mac.checkout, SystemTime::now()));
        assert_eq!(texts(&hub).get("claude/memory/MEMORY.md").map(String::as_str), Some("two two\n"));
        assert_eq!(std::fs::read_to_string(&memory).unwrap(), "one\n");
        assert_eq!(synced, Err(format!("the sync state {} is corrupt (EOF while parsing a string at line 1 column 12)", file.display())));
        let _ = std::fs::remove_dir_all(root);
    }

    struct CrashAfter;

    impl CrashAfter {
        fn arm(bytes: usize) -> Self {
            super::CRASH_AFTER.with(|cut| cut.set(Some(bytes)));
            Self
        }
    }

    impl Drop for CrashAfter {
        fn drop(&mut self) {
            super::CRASH_AFTER.with(|cut| cut.set(None));
        }
    }

    #[test]
    fn a_save_cut_short_leaves_the_previous_state_file_whole() {
        let root = root("cut-save");
        let hub = MemHub::default();
        let mut mac = Side::new(&root, "mac", "app");
        let memory = mac.claude("memory/MEMORY.md");
        put(&memory, "one\n");
        let file = root.join("sync.json");
        mac.state.save(&file).unwrap();
        mac.sync(&hub);
        let before = std::fs::read_to_string(&file).unwrap();
        put(&memory, "two two\n");
        let now = SystemTime::now();
        let cut = {
            let _crash = CrashAfter::arm(12);
            sync(&hub, &mut mac.state, &mac.checkout, now)
        };
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        assert_eq!(cut, Err(format!("could not save {}: the disk stopped after 12 bytes", file.display())));
        let mut loaded = State::load(&file, &root.join("legacy")).unwrap();
        assert_eq!(sync(&hub, &mut loaded, &mac.checkout, now), Ok(Synced::default()));
        assert_eq!(texts(&hub).get("claude/memory/MEMORY.md").map(String::as_str), Some("two two\n"));
        let _ = std::fs::remove_dir_all(root);
    }

    fn saves() -> usize {
        super::SAVES.with(Cell::get)
    }

    fn notes(side: &Side, count: usize, text: &str, when: SystemTime) {
        for i in 0..count {
            let note = side.claude(&format!("memory/note-{i:04}.md"));
            put(&note, text);
            stamp(&note, when);
        }
    }

    #[test]
    fn a_first_pull_saves_the_state_once_per_fetch_batch() {
        let root = root("pull-saves");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        notes(&mac, 50, "one\n", SystemTime::now());
        mac.sync(&hub);
        mini.state.save(&root.join("sync.json")).unwrap();
        let before = saves();
        let pulled = mini.sync(&hub).pulled.len();
        assert_eq!((pulled, saves() - before), (50, 1), "one save for the fetch batch, and none when the sync ends with nothing new");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn idle_cycles_write_the_state_file_zero_times_and_a_change_once() {
        let root = root("idle-cycles");
        let hub = MemHub::default();
        let mut mac = Side::new(&root, "mac", "app");
        let memory = mac.claude("memory/MEMORY.md");
        put(&memory, "one\n");
        let file = root.join("sync.json");
        mac.state.save(&file).unwrap();
        // A cycle is one sync of every checkout and one flush, as `Syncer::cycle` does.
        let cycle = |mac: &mut Side| {
            let before = saves();
            mac.sync(&hub);
            mac.state.flush().unwrap();
            saves() - before
        };
        assert_eq!(cycle(&mut mac), 1, "the first cycle hashes the files and pushes them");
        let written = std::fs::read(&file).unwrap();
        let inode = std::fs::metadata(&file).unwrap().modified().unwrap();
        for _ in 0..5 {
            assert_eq!(cycle(&mut mac), 0, "an idle cycle writes nothing");
        }
        assert_eq!((std::fs::read(&file).unwrap(), std::fs::metadata(&file).unwrap().modified().unwrap()), (written.clone(), inode));
        put(&memory, "two two\n");
        assert_eq!(cycle(&mut mac), 1, "a change writes once");
        assert_ne!(std::fs::read(&file).unwrap(), written);
        assert_eq!(cycle(&mut mac), 0);
        let reloaded = State::load(&file, &root.join("legacy")).unwrap();
        assert!(!reloaded.dirty, "a state read back from its file has nothing left to write");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn pending_changes_are_written_by_a_flush_and_a_clean_state_by_none() {
        let root = root("flush");
        let file = root.join("sync.json");
        std::fs::create_dir_all(&root).unwrap();
        let mut state = State::load(&file, &root.join("legacy")).unwrap();
        let before = saves();
        state.flush().unwrap();
        assert_eq!(saves() - before, 1, "a state with no file yet is written once");
        state.flush().unwrap();
        assert_eq!(saves() - before, 1);
        put(&root.join("note"), "x");
        state.hash(&root.join("note"));
        state.flush().unwrap();
        assert_eq!(saves() - before, 2, "a new hash is a change");
        assert!(std::fs::read_to_string(&file).unwrap().contains("note"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_pull_cut_short_before_its_save_keeps_every_pulled_file() {
        let root = root("pull-crash");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let at = |secs: u64| SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + secs);
        notes(&mac, 3, "one\n", at(0));
        mac.sync(&hub);
        let file = root.join("sync.json");
        mini.state.save(&file).unwrap();
        mini.sync(&hub);
        notes(&mac, 3, "two two\n", at(100));
        mac.sync(&hub);
        let cut = {
            let _crash = CrashAfter::arm(12);
            sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now())
        };
        assert_eq!(cut, Err(format!("could not save {}: the disk stopped after 12 bytes", file.display())));
        let first = mac.claude("memory/note-0000.md");
        put(&first, "three three three\n");
        stamp(&first, at(200));
        mac.sync(&hub);
        let mut restarted = State::load(&file, &root.join("legacy")).unwrap();
        sync(&hub, &mut restarted, &mini.checkout, SystemTime::now()).unwrap();
        let on_mini: Vec<String> = (0..3).map(|i| std::fs::read_to_string(mini.claude(&format!("memory/note-{i:04}.md"))).unwrap()).collect();
        assert_eq!(on_mini, ["three three three\n", "two two\n", "two two\n"]);
        let on_hub: Vec<String> = (0..3).map(|i| texts(&hub)[&format!("claude/memory/note-{i:04}.md")].clone()).collect();
        assert_eq!(on_hub, ["three three three\n", "two two\n", "two two\n"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn files_pulled_before_one_that_fails_keep_their_agreement_on_disk() {
        use std::os::unix::fs::PermissionsExt;
        let root = root("pull-fails");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        notes(&mac, 1, "one\n", SystemTime::now());
        put(&mac.claude("memory/sub/old.md"), "old\n");
        mac.sync(&hub);
        let file = root.join("sync.json");
        mini.state.save(&file).unwrap();
        mini.sync(&hub);
        put(&mac.claude("memory/note-0000.md"), "two two\n");
        std::fs::remove_file(mac.claude("memory/sub/old.md")).unwrap();
        mac.sync(&hub);
        let folder = mini.claude("memory/sub");
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        let blocked = sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now());
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(blocked, Err(format!("could not delete {}: Permission denied (os error 13)", mini.claude("memory/sub/old.md").display())));
        let saved = State::load(&file, &root.join("legacy")).unwrap();
        let agreed = &saved.agreed[&format!("github.com/acme/app {}", mini.checkout.path.display())];
        assert_eq!(agreed.get("claude/memory/note-0000.md"), Some(&sha(b"two two\n")));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    #[ignore]
    fn first_pull_bench() {
        let count = std::env::var("PINNED_BENCH_FILES").ok().and_then(|n| n.parse().ok()).unwrap_or(1000);
        let root = root("pull-bench");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        notes(&mac, count, "a note the first pull brings down\n", SystemTime::now());
        mac.sync(&hub);
        mini.state.save(&root.join("sync.json")).unwrap();
        let before = saves();
        let started = std::time::Instant::now();
        let pulled = mini.sync(&hub).pulled.len();
        let took = started.elapsed();
        assert_eq!(pulled, count);
        println!("BENCH files={count} pulled={pulled} saves={} ms={}", saves() - before, took.as_millis());
        let _ = std::fs::remove_dir_all(root);
    }

    struct OldHub;

    impl Hub for OldHub {
        fn list(&self, _: &str) -> Result<Vec<Entry>, String> {
            Ok(vec![])
        }
        fn push(&self, _: &str, files: Vec<File>) -> Result<(), String> {
            let path = files.first().map(|f| f.entry.path.clone()).unwrap_or_else(|| "plugins/toy@demo/skills/greet/SKILL.md".into());
            Err(format!("{path} is not a file a project shares"))
        }
        fn pull(&self, _: &str, _: Vec<String>) -> Result<Vec<File>, String> {
            Ok(vec![])
        }
        fn mark_executable(&self, _: &str, _: Vec<ModeRepair>) -> Result<(), String> {
            Ok(())
        }
    }

    const QUOTA_REFUSAL: &str = "the account's synced projects would pass 1024 MB; nothing is deleted, the push is refused";

    /// Keeps what it is sent while the account's compressed bytes stay within `limit`, the way the
    /// hub does, and records every push it is sent: each file's path, and whether it was a deletion.
    struct QuotaHub {
        inner: MemHub,
        limit: Cell<u64>,
        pushes: RefCell<Vec<Vec<(String, bool)>>>,
        /// When set, every push is refused with this error, deletions too.
        refuse: RefCell<Option<String>>,
    }

    impl QuotaHub {
        fn new(limit: u64) -> QuotaHub {
            QuotaHub { inner: MemHub::default(), limit: Cell::new(limit), pushes: RefCell::default(), refuse: RefCell::default() }
        }
        fn used(&self) -> u64 {
            self.inner.0.borrow().values().map(|f| f.entry.size).sum()
        }
    }

    impl Hub for QuotaHub {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            self.inner.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            self.pushes.borrow_mut().push(files.iter().map(|f| (f.entry.path.clone(), f.data.is_none())).collect());
            if let Some(error) = self.refuse.borrow().clone() {
                return Err(error);
            }
            let replaced: u64 = files.iter().filter_map(|f| self.inner.0.borrow().get(&f.entry.path).map(|old| old.entry.size)).sum();
            let incoming: u64 = files.iter().map(|f| f.entry.size).sum();
            if incoming > replaced && self.used() - replaced + incoming > self.limit.get() {
                return Err(QUOTA_REFUSAL.into());
            }
            self.inner.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            self.inner.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            self.inner.mark_executable(project, repairs)
        }
    }

    fn memory(name: &str) -> String {
        format!("claude/memory/{name}.md")
    }

    /// The hub refuses every push of a box with a refusal that reads as the size limit, so a box's
    /// node backs off its push and still pulls the account's files in the same cycle.
    #[test]
    fn a_box_whose_push_the_hub_refuses_still_pulls_the_accounts_skill_in_the_same_sync() {
        let root = root("box-refused");
        let hub = QuotaHub::new(u64::MAX);
        let (mac_home, box_home) = (root.join("mac"), root.join("box"));
        put(&mac_home.join(".claude/skills/ship/SKILL.md"), "---\nname: ship\ndescription: Ship the branch\n---\n");
        let (mac, boxed) = (
            PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") },
            PluginShare { claude_home: box_home.join(".claude"), dir: root.join("box-synced") },
        );
        sync_plugins(&hub, &mut State::default(), &mac, SystemTime::now()).unwrap();
        put(&box_home.join(".claude/skills/local/SKILL.md"), "---\nname: local\n---\n");
        let refusal = "the account's synced projects would pass 0 MB from a box: a box only pulls the account's files";
        *hub.refuse.borrow_mut() = Some(refusal.to_owned());

        let done = sync_plugins(&hub, &mut State::default(), &boxed, SystemTime::now()).unwrap();
        assert!(matches!(&done.push, Push::Refused { error, .. } if error == refusal), "{:?}", done.push);
        assert_eq!(done.pulled, vec!["user-skills/ship/SKILL.md".to_owned()]);
        assert_eq!(std::fs::read_to_string(box_home.join(".claude/skills/ship/SKILL.md")).unwrap(), "---\nname: ship\ndescription: Ship the branch\n---\n");
        assert!(!hub.inner.0.borrow().contains_key("user-skills/local/SKILL.md"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn deletions_reach_the_hub_first_in_a_batch_of_their_own_and_the_same_files_are_sent() {
        let root = root("deletions-first");
        let hub = QuotaHub::new(u64::MAX);
        let mut mac = Side::new(&root, "mac", "app");
        for name in ["b", "d", "e"] {
            put(&mac.claude(&format!("memory/{name}.md")), &format!("{name} as both machines had it"));
        }
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        hub.pushes.borrow_mut().clear();
        std::fs::remove_file(mac.claude("memory/b.md")).unwrap();
        std::fs::remove_file(mac.claude("memory/d.md")).unwrap();
        put(&mac.claude("memory/a.md"), "a is new");
        put(&mac.claude("memory/c.md"), "c is new");
        put(&mac.claude("memory/e.md"), "e changed here");

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        let pushes = hub.pushes.borrow().clone();
        let deletion = |name: &str| (memory(name), true);
        let addition = |name: &str| (memory(name), false);
        assert_eq!(pushes, vec![vec![deletion("b"), deletion("d")], vec![addition("a"), addition("c"), addition("e")]]);
        let sent: BTreeSet<String> = pushes.iter().flatten().map(|(path, _)| path.clone()).collect();
        let in_path_order: BTreeSet<String> = ["a", "b", "c", "d", "e"].map(memory).into();
        assert_eq!(sent, in_path_order, "the order changed, not which files are sent");
        let mut pushed = done.pushed.clone();
        pushed.sort();
        assert_eq!(pushed, ["a", "b", "c", "d", "e"].map(memory));
        let stored = hub.inner.0.borrow();
        assert_eq!(["b", "d"].map(|name| stored[&memory(name)].data.is_none()), [true, true]);
        drop(stored);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_push_refused_at_the_limit_still_sends_deletions_and_pulls_and_keeps_its_old_baseline() {
        let root = root("refused-push");
        let hub = QuotaHub::new(u64::MAX);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/old.md"), "old");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        put(&mini.claude("memory/from-mini.md"), "mini's notes");
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        hub.limit.set(hub.used());
        hub.pushes.borrow_mut().clear();
        std::fs::remove_file(mac.claude("memory/old.md")).unwrap();
        let notes: Vec<String> = (0..400).map(|i| format!("{i}:{}", i * 7919 % 1000)).collect();
        put(&mac.claude("memory/new.md"), &notes.join(","));

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).map(|d| (d.pushed, d.pulled));
        assert_eq!(done, Ok((vec![memory("old")], vec![memory("from-mini")])));
        assert_eq!(hub.pushes.borrow().len(), 2, "one batch of deletions taken, one of additions refused");
        assert_eq!(std::fs::read_to_string(mac.claude("memory/from-mini.md")).unwrap(), "mini's notes");
        assert!(hub.inner.0.borrow()[&memory("old")].data.is_none());
        assert!(!hub.inner.0.borrow().contains_key(&memory("new")));
        let agreed = &mac.state.agreed[&format!("github.com/acme/app {}", mac.checkout.path.display())];
        assert_eq!((agreed.get(&memory("new")), agreed.get(&memory("old")), agreed.contains_key(&memory("from-mini"))), (None, None, true));

        hub.limit.set(u64::MAX);
        let again = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((again.pushed, again.pulled), (vec![memory("new")], vec![]));
        assert!(hub.inner.0.borrow()[&memory("new")].data.is_some());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_deletion_never_removes_a_file_another_machine_changed_after_it() {
        let root = root("delete-after-change");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/f.md"), "first");
        mac.sync(&hub);
        mini.sync(&hub);
        put(&mini.claude("memory/f.md"), "second, from mini");
        assert_eq!(mini.sync(&hub).pushed, vec![memory("f")]);
        std::fs::remove_file(mac.claude("memory/f.md")).unwrap();

        let done = mac.sync(&hub);
        assert_eq!((done.pushed, done.pulled), (vec![], vec![memory("f")]));
        assert_eq!(hub.0.borrow()[&memory("f")].entry.sha, sha(b"second, from mini"));
        assert_eq!(std::fs::read_to_string(mac.claude("memory/f.md")).unwrap(), "second, from mini");
        let _ = std::fs::remove_dir_all(root);
    }

    fn age(path: &Path, seconds: u64) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - std::time::Duration::from_secs(seconds)).unwrap();
    }

    fn big(side: &Side) {
        let notes: Vec<String> = (0..400).map(|i| format!("{i}:{}", i * 7919 % 1000)).collect();
        put(&side.claude("memory/big.md"), &notes.join(","));
    }

    #[test]
    fn a_stuck_push_keeps_this_machines_unsent_change_from_a_newer_copy_and_still_pulls_the_rest() {
        let root = root("stuck-keeps-change");
        let hub = QuotaHub::new(u64::MAX);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/MEMORY.md"), "both machines' notes");
        put(&mac.claude("memory/other.md"), "other notes");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        let agreed_key = format!("github.com/acme/app {}", mac.checkout.path.display());
        let baseline = mac.state.agreed[&agreed_key][&memory("MEMORY")].clone();
        hub.limit.set(hub.used());
        put(&mac.claude("memory/MEMORY.md"), "mac's notes the hub never took");
        age(&mac.claude("memory/MEMORY.md"), 60);
        big(&mac);
        assert!(matches!(sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap().push, Push::Refused { .. }));
        hub.limit.set(u64::MAX);
        put(&mini.claude("memory/MEMORY.md"), "mini's later notes");
        put(&mini.claude("memory/other.md"), "other notes, from mini");
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed.len(), 2);
        hub.limit.set(hub.used());

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert!(matches!(done.push, Push::Refused { .. }));
        assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "mac's notes the hub never took");
        assert_eq!(mac.state.agreed[&agreed_key].get(&memory("MEMORY")), Some(&baseline), "the baseline stays until the hub takes mac's change");
        assert_eq!(done.pulled, vec![memory("other")], "a file mac did not change is pulled in the same cycle");
        assert_eq!(std::fs::read_to_string(mac.claude("memory/other.md")).unwrap(), "other notes, from mini");

        hub.limit.set(u64::MAX);
        let taken = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((taken.push, taken.pushed), (Push::Done, vec![memory("big")]));
        assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "mini's later notes", "once the push is taken the newer side wins, as on main");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_stuck_push_keeps_a_memory_this_machine_appended_to_that_another_machine_deleted() {
        let root = root("stuck-keeps-memory");
        let hub = QuotaHub::new(u64::MAX);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/s1.md"), "{\"turn\":1}\n");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        hub.limit.set(hub.used());
        put(&mac.claude("memory/s1.md"), "{\"turn\":1}\n{\"turn\":2}\n");
        age(&mac.claude("memory/s1.md"), 60);
        big(&mac);
        assert!(matches!(sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap().push, Push::Refused { .. }));
        std::fs::remove_file(mini.claude("memory/s1.md")).unwrap();
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec!["claude/memory/s1.md"]);
        assert!(hub.inner.0.borrow()["claude/memory/s1.md"].data.is_none());

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert!(matches!(done.push, Push::Refused { .. }));
        assert_eq!(std::fs::read_to_string(mac.claude("memory/s1.md")).unwrap(), "{\"turn\":1}\n{\"turn\":2}\n");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_refused_batch_of_deletions_sends_no_additions_after_it() {
        let root = root("refused-deletions");
        let hub = QuotaHub::new(u64::MAX);
        let mut mac = Side::new(&root, "mac", "app");
        put(&mac.claude("memory/a.md"), "a");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        hub.pushes.borrow_mut().clear();
        std::fs::remove_file(mac.claude("memory/a.md")).unwrap();
        put(&mac.claude("memory/c.md"), "c is new");
        *hub.refuse.borrow_mut() = Some(QUOTA_REFUSAL.into());

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert!(matches!(done.push, Push::Refused { .. }));
        assert_eq!(*hub.pushes.borrow(), vec![vec![(memory("a"), true)]], "the hub saw the deletions batch only");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn only_the_hubs_limit_refusal_holds_a_push_and_any_other_error_ends_the_sync() {
        let root = root("push-errors");
        let hub = QuotaHub::new(u64::MAX);
        let mut mac = Side::new(&root, "mac", "app");
        put(&mac.claude("memory/a.md"), "a");
        for error in ["the hub did not answer within 60 seconds", "not connected to the hub", "the connection to the hub dropped"] {
            *hub.refuse.borrow_mut() = Some(error.into());
            assert_eq!(sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).map(|d| d.push), Err(error.to_owned()));
        }
        *hub.refuse.borrow_mut() = Some(QUOTA_REFUSAL.into());
        let refused = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap().push;
        assert!(matches!(&refused, Push::Refused { error, .. } if error == QUOTA_REFUSAL));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Removes a local file when the sync lists, after it was hashed and before it is sent.
    struct VanishingHub<'a> {
        inner: QuotaHub,
        vanish: &'a Path,
    }

    impl Hub for VanishingHub<'_> {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            let _ = std::fs::remove_file(self.vanish);
            self.inner.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            self.inner.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            self.inner.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            self.inner.mark_executable(project, repairs)
        }
    }

    #[test]
    fn a_file_that_vanishes_before_it_is_sent_and_was_never_agreed_sends_no_deletion() {
        let root = root("vanished");
        let mut mac = Side::new(&root, "mac", "app");
        let fresh = mac.claude("memory/fresh.md");
        put(&fresh, "written and removed within one sync");
        let hub = VanishingHub { inner: QuotaHub::new(u64::MAX), vanish: &fresh };

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!(done.pushed, Vec::<String>::new());
        assert_eq!(*hub.inner.pushes.borrow(), Vec::<Vec<(String, bool)>>::new(), "nothing is pushed for it");
        assert!(!hub.inner.inner.0.borrow().contains_key(&memory("fresh")));
        let _ = std::fs::remove_dir_all(root);
    }

    fn turn(session: &str, ended: u64) -> String {
        format!("{{\"session\":\"{session}\",\"ended\":{ended}}}\n")
    }

    #[test]
    fn a_shrinking_cycle_leaves_this_machines_unsent_change_alone_for_the_whole_hold() {
        let root = root("shrinking-keeps-change");
        let hub = QuotaHub::new(u64::MAX);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/MEMORY.md"), "both machines' notes");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        let agreed_key = format!("github.com/acme/app {}", mac.checkout.path.display());
        let baseline = mac.state.agreed[&agreed_key][&memory("MEMORY")].clone();
        put(&mac.claude("memory/MEMORY.md"), "mac's notes the hub never took");
        age(&mac.claude("memory/MEMORY.md"), 60);
        big(&mac);
        put(&mini.claude("memory/MEMORY.md"), "mini's later notes");
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec![memory("MEMORY")]);
        hub.limit.set(hub.used());
        let refused = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap().push;
        assert!(matches!(refused, Push::Refused { .. }), "the first cycle is refused, got {refused:?}");
        assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "mac's notes the hub never took");

        for cycle in 0..3 {
            hub.pushes.borrow_mut().clear();
            let held = sync_shrinking(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
            assert_eq!((held.push, held.pushed, held.pulled), (Push::Done, vec![], vec![]), "cycle {cycle} of the hold");
            assert_eq!(*hub.pushes.borrow(), Vec::<Vec<(String, bool)>>::new(), "a shrinking cycle that has only growth to send sends nothing");
            assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "mac's notes the hub never took", "mini's newer copy is not pulled over mac's unsent edit, cycle {cycle}");
            assert_eq!(mac.state.agreed[&agreed_key].get(&memory("MEMORY")), Some(&baseline), "the baseline stays under the hold");
        }

        hub.limit.set(u64::MAX);
        let taken = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((taken.push, taken.pushed), (Push::Done, vec![memory("big")]));
        assert_eq!(std::fs::read_to_string(mac.claude("memory/MEMORY.md")).unwrap(), "mini's later notes", "once the push is taken the newer side wins, as on main");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_deleted_here_stays_gone_for_the_whole_hold() {
        let root = root("deleted-for-the-hold");
        let hub = QuotaHub::new(u64::MAX);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/f.md"), "first");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        let agreed_key = format!("github.com/acme/app {}", mac.checkout.path.display());
        let baseline = mac.state.agreed[&agreed_key][&memory("f")].clone();
        put(&mini.claude("memory/f.md"), "second, from mini");
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec![memory("f")]);
        hub.limit.set(hub.used());
        std::fs::remove_file(mac.claude("memory/f.md")).unwrap();
        big(&mac);
        let refused = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert!(matches!(refused.push, Push::Refused { .. }), "the first cycle is refused");

        for cycle in 0..3 {
            let held = sync_shrinking(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
            assert_eq!((held.push, held.pushed, held.pulled), (Push::Done, vec![], vec![]), "cycle {cycle} of the hold");
            assert!(!mac.claude("memory/f.md").exists(), "mini's copy does not undo the deletion during the hold, cycle {cycle}");
            assert_eq!(mac.state.agreed[&agreed_key].get(&memory("f")), Some(&baseline), "the baseline stays");
        }

        hub.limit.set(u64::MAX);
        let taken = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((taken.push, taken.pushed, taken.pulled), (Push::Done, vec![memory("big")], vec![memory("f")]));
        assert_eq!(std::fs::read_to_string(mac.claude("memory/f.md")).unwrap(), "second, from mini", "once the push is taken the newer side wins, as on main");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_shrinking_plugin_sync_sends_only_what_does_not_grow_the_hub_and_keeps_an_unsent_edit() {
        let root = root("shrinking-plugins");
        let hub = MemHub::default();
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") };
        let mini = PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") };
        let skill = |home: &Path, name: &str| home.join(".claude/skills").join(name).join("SKILL.md");
        let (mut mac_state, mut mini_state) = (State::default(), State::default());
        put(&skill(&mac_home, "ship"), "ship, as both machines had it");
        put(&skill(&mac_home, "tidy"), "tidy, a first version that is long enough to shrink");
        sync_plugins(&hub, &mut mac_state, &mac, SystemTime::now()).unwrap();
        sync_plugins(&hub, &mut mini_state, &mini, SystemTime::now()).unwrap();
        put(&skill(&mini_home, "ship"), "ship, from mini");
        assert_eq!(sync_plugins(&hub, &mut mini_state, &mini, SystemTime::now()).unwrap().pushed, vec!["user-skills/ship/SKILL.md"]);
        put(&skill(&mac_home, "ship"), "ship, as mac wrote it, and longer than mini's copy");
        age(&skill(&mac_home, "ship"), 60);
        put(&skill(&mac_home, "tidy"), "tidy");
        put(&skill(&mac_home, "new"), "a skill the hub has no copy of");

        for cycle in 0..2 {
            let held = sync_plugins_shrinking(&hub, &mut mac_state, &mac, SystemTime::now()).unwrap();
            let sent: Vec<String> = if cycle == 0 { vec!["user-skills/tidy/SKILL.md".to_owned()] } else { vec![] };
            assert_eq!((held.push, held.pushed, held.pulled), (Push::Done, sent, vec![]), "cycle {cycle} of the hold: only the shrunk skill goes, and nothing is pulled over the edit");
            assert_eq!(std::fs::read_to_string(skill(&mac_home, "ship")).unwrap(), "ship, as mac wrote it, and longer than mini's copy", "cycle {cycle}");
        }
        let stored = texts(&hub);
        assert_eq!(stored["user-skills/tidy/SKILL.md"], "tidy");
        assert!(!stored.contains_key("user-skills/new/SKILL.md"), "a skill the hub has no copy of grows it, so it waits");

        let taken = sync_plugins(&hub, &mut mac_state, &mac, SystemTime::now()).unwrap();
        assert_eq!((taken.push, taken.pushed, taken.pulled), (Push::Done, vec!["user-skills/new/SKILL.md".to_owned()], vec!["user-skills/ship/SKILL.md".to_owned()]));
        assert_eq!(std::fs::read_to_string(skill(&mac_home, "ship")).unwrap(), "ship, from mini", "once a push is taken the newer side wins, as on main");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Appends a line to a local file inside a push, before the hub answers that it took it.
    struct AppendDuringPush<'a> {
        inner: MemHub,
        file: &'a Path,
        line: String,
        armed: Cell<bool>,
    }

    impl Hub for AppendDuringPush<'_> {
        fn list(&self, project: &str) -> Result<Vec<Entry>, String> {
            self.inner.list(project)
        }
        fn push(&self, project: &str, files: Vec<File>) -> Result<(), String> {
            if self.armed.replace(false) {
                let mut text = std::fs::read_to_string(self.file).unwrap();
                text.push_str(&self.line);
                std::fs::write(self.file, text).unwrap();
            }
            self.inner.push(project, files)
        }
        fn pull(&self, project: &str, paths: Vec<String>) -> Result<Vec<File>, String> {
            self.inner.pull(project, paths)
        }
        fn mark_executable(&self, project: &str, repairs: Vec<ModeRepair>) -> Result<(), String> {
            self.inner.mark_executable(project, repairs)
        }
    }

    #[test]
    fn landing_a_merged_history_keeps_a_turn_added_while_its_batch_was_on_the_way() {
        let root = root("land-keeps-turn");
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        let history = mac.checkout.history.clone().unwrap();
        let hub = AppendDuringPush { inner: MemHub::default(), file: &history, line: turn("d", 4), armed: Cell::new(false) };
        put(&history, &turn("a", 1));
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        put(mini.checkout.history.as_ref().unwrap(), &format!("{}{}", turn("a", 1), turn("b", 2)));
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec![HISTORY]);
        put(&history, &format!("{}{}", turn("a", 1), turn("c", 3)));
        hub.armed.set(true);

        let done = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!(done.pushed, vec![HISTORY]);
        let four = "{\"session\":\"a\",\"ended\":1}\n{\"session\":\"b\",\"ended\":2}\n{\"session\":\"c\",\"ended\":3}\n{\"session\":\"d\",\"ended\":4}\n";
        assert_eq!(std::fs::read_to_string(&history).unwrap(), four, "the turn added during the push is kept");
        let hub_text = |hub: &AppendDuringPush| String::from_utf8(unpack(hub.inner.0.borrow()[HISTORY].data.as_ref().unwrap()).unwrap()).unwrap();
        let three = "{\"session\":\"a\",\"ended\":1}\n{\"session\":\"b\",\"ended\":2}\n{\"session\":\"c\",\"ended\":3}\n";
        assert_eq!(hub_text(&hub), three, "the hub took the batch as it was read");

        let next = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!(next.pushed, vec![HISTORY], "the next sync sends the added turn");
        assert_eq!(hub_text(&hub), four);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_file_deleted_here_stays_gone_while_the_push_is_refused_and_comes_back_once_it_is_taken() {
        let root = root("deleted-here");
        let hub = QuotaHub::new(u64::MAX);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.claude("memory/f.md"), "first");
        sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap();
        let agreed_key = format!("github.com/acme/app {}", mac.checkout.path.display());
        let baseline = mac.state.agreed[&agreed_key][&memory("f")].clone();
        put(&mini.claude("memory/f.md"), "second, from mini");
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec![memory("f")]);
        hub.limit.set(hub.used());
        std::fs::remove_file(mac.claude("memory/f.md")).unwrap();
        big(&mac);

        let refused = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert!(matches!(refused.push, Push::Refused { .. }));
        assert_eq!(refused.pulled, Vec::<String>::new());
        assert!(!mac.claude("memory/f.md").exists(), "mini's copy does not undo the deletion while mac's push is refused");
        assert_eq!(mac.state.agreed[&agreed_key].get(&memory("f")), Some(&baseline), "the baseline stays");

        hub.limit.set(u64::MAX);
        let taken = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((taken.push, taken.pushed, taken.pulled), (Push::Done, vec![memory("big")], vec![memory("f")]));
        // A file deleted here has no modified time, so the copy another machine changed since the
        // baseline is the newer side of the conflict and is pulled.
        assert_eq!(std::fs::read_to_string(mac.claude("memory/f.md")).unwrap(), "second, from mini");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_shrinking_cycle_sends_no_history_and_leaves_this_machines_turns_unmerged() {
        let root = root("shrinking-history");
        let hub = QuotaHub::new(0);
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(mac.checkout.history.as_ref().unwrap(), &turn("mac", 1));
        put(&mac.checkout.path.join(".claude/skills/greet/SKILL.md"), "say hello");
        let refused = sync(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap().push;
        assert!(matches!(refused, Push::Refused { .. }), "the first cycle is refused, got {refused:?}");
        hub.limit.set(u64::MAX);
        put(mini.checkout.history.as_ref().unwrap(), &turn("mini", 2));
        assert_eq!(sync(&hub, &mut mini.state, &mini.checkout, SystemTime::now()).unwrap().pushed, vec![HISTORY]);
        hub.limit.set(hub.used());
        hub.pushes.borrow_mut().clear();

        let held = sync_shrinking(&hub, &mut mac.state, &mac.checkout, SystemTime::now()).unwrap();
        assert_eq!((held.push, held.pushed), (Push::Done, vec![]), "the history grows the hub's copy, so it waits for a probe");
        assert_eq!(*hub.pushes.borrow(), Vec::<Vec<(String, bool)>>::new(), "a shrinking cycle sends nothing");
        assert_eq!(std::fs::read_to_string(mac.checkout.history.as_ref().unwrap()).unwrap(), turn("mac", 1), "the hub's turns are not merged in while the hold lasts");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn runtime_files_and_trashed_skills_are_never_mirrored_pushed_or_pulled_and_prune_old_state() {
        let root = root("runtime-skip");
        let hub = MemHub::default();
        let (mac_home, mini_home) = (root.join("mac"), root.join("mini"));
        let mac = PluginShare { claude_home: mac_home.join(".claude"), dir: root.join("mac-synced") };
        let mini = PluginShare { claude_home: mini_home.join(".claude"), dir: root.join("mini-synced") };
        let install = mac_home.join("plugins/toy");
        put(&install.join(".claude-plugin/plugin.json"), r#"{"name":"toy"}"#);
        put(&install.join("skills/greet/SKILL.md"), "greet");
        put(&install.join("skills/.trash/old/SKILL.md"), "trashed plugin skill");
        put(&install.join(".in_use/12345"), r#"{"pid":12345}"#);
        put(&install.join(".orphaned_at"), "1796420000000");
        put(&install.join(".DS_Store"), "finder");
        enable(&mac_home, "toy@demo", &install, "1.2.3", "abc123");
        put(&mac.claude_home.join("skills/ship/SKILL.md"), "ship");
        put(&mac.claude_home.join("skills/ship/.DS_Store"), "finder");
        put(&mac.claude_home.join("skills/.trash/123-abc/foo/SKILL.md"), "trashed user skill");
        put(&mac.claude_home.join("skills/.hidden/SKILL.md"), "hidden");
        put(&mac.claude_home.join("skills/.DS_Store"), "finder");
        // Simulate stale runtime files mirrored into `synced-plugins` by an older client.
        put(&mac.dir.join("plugins/toy@demo/.in_use/stale"), "stale");
        put(&mac.dir.join("plugins/toy@demo/.orphaned_at"), "stale");

        let legacy = |path: &str, body: &[u8]| File {
            entry: Entry { path: path.into(), sha: sha(body), modified: 1, size: pack(body).len() as u64, executable: None },
            data: Some(base64::engine::general_purpose::STANDARD.encode(pack(body))),
            agreed: None,
            base: None,
        };
        let legacy_paths = [
            "user-skills/.trash/legacy/bar/SKILL.md",
            "user-skills/.DS_Store",
            "plugins/toy@demo/.in_use/99999",
            "plugins/toy@demo/.orphaned_at",
            "plugins/toy@demo/.DS_Store",
        ];
        for path in legacy_paths {
            assert!(accepts(PLUGINS_KEY, path), "hub keeps accepting legacy {path}");
            hub.0.borrow_mut().insert(path.into(), legacy(path, b"legacy"));
        }

        let state_file = root.join("sync.json");
        let mut mac_state = State::default();
        for p in [
            mac.claude_home.join("skills/.trash/123-abc/foo/SKILL.md"),
            mac.claude_home.join("skills/.DS_Store"),
            install.join(".in_use/12345"),
            install.join(".orphaned_at"),
        ] {
            mac_state.hash(&p);
        }
        let agreed_key = format!("{PLUGINS_KEY} {}", mac.claude_home.display());
        mac_state.agreed.insert(
            agreed_key.clone(),
            legacy_paths.iter().map(|p| ((*p).to_owned(), "oldsha".to_owned())).collect(),
        );
        mac_state.save(&state_file).unwrap();

        let mut reloaded = State::load(&state_file, &mac.claude_home).unwrap();
        assert!(reloaded.dirty, "stale runtime hashes are pruned on load");
        assert!(reloaded.hashes.is_empty());

        let mac_done = sync_plugins(&hub, &mut reloaded, &mac, SystemTime::now()).unwrap();
        assert_eq!(mac_done.pulled, Vec::<String>::new());
        assert_eq!(
            mac_done.pushed.iter().collect::<BTreeSet<_>>(),
            [
                "plugins/toy@demo/.claude-plugin/plugin.json",
                "plugins/toy@demo/.pinned-plugin.json",
                "plugins/toy@demo/skills/greet/SKILL.md",
                "user-skills/ship/SKILL.md",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
            .iter()
            .collect::<BTreeSet<_>>()
        );
        assert!(!mac.dir.join("plugins/toy@demo/.in_use/12345").exists());
        assert!(!mac.dir.join("plugins/toy@demo/.DS_Store").exists());
        assert!(!mac.dir.join("plugins/toy@demo/skills/.trash").exists());
        for p in legacy_paths {
            assert!(!reloaded.agreed[&agreed_key].contains_key(p), "pruned {p} from agreed");
        }

        let mut mini_state = State::default();
        let mini_done = sync_plugins(&hub, &mut mini_state, &mini, SystemTime::now()).unwrap();
        assert_eq!(
            mini_done.pulled.iter().collect::<BTreeSet<_>>(),
            [
                "plugins/toy@demo/.claude-plugin/plugin.json",
                "plugins/toy@demo/.pinned-plugin.json",
                "plugins/toy@demo/skills/greet/SKILL.md",
                "user-skills/ship/SKILL.md",
            ]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>()
            .iter()
            .collect::<BTreeSet<_>>()
        );
        assert!(!mini.claude_home.join("skills/.trash").exists());
        assert!(!mini.claude_home.join("skills/.DS_Store").exists());
        assert!(!mini.dir.join("plugins/toy@demo/.in_use").exists());
        assert!(!mini.dir.join("plugins/toy@demo/.orphaned_at").exists());
        assert!(!mini.dir.join("plugins/toy@demo/.DS_Store").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn project_sync_ignores_trashed_and_runtime_skill_files() {
        let root = root("project-runtime-skip");
        let hub = MemHub::default();
        let (mut mac, mut mini) = (Side::new(&root, "mac", "app"), Side::new(&root, "mini", "app"));
        put(&mac.checkout.path.join(".claude/skills/deploy/SKILL.md"), "deploy");
        put(&mac.checkout.path.join(".claude/skills/deploy/.DS_Store"), "finder");
        put(&mac.checkout.path.join(".claude/skills/.trash/123/old/SKILL.md"), "trashed");
        put(&mac.checkout.path.join(".claude/skills/.DS_Store"), "finder");

        for legacy in ["skills/.trash/legacy/x/SKILL.md", "skills/.DS_Store"] {
            assert!(accepts(&mac.checkout.project.key, legacy), "hub keeps accepting legacy {legacy}");
            let data = pack(b"legacy");
            hub.0.borrow_mut().insert(
                legacy.into(),
                File {
                    entry: Entry { path: legacy.into(), sha: sha(b"legacy"), modified: 1, size: data.len() as u64, executable: None },
                    data: Some(base64::engine::general_purpose::STANDARD.encode(data)),
                    agreed: None,
                    base: None,
                },
            );
        }

        let mac_done = mac.sync(&hub);
        assert_eq!(mac_done.pushed, vec!["skills/deploy/SKILL.md"]);
        assert_eq!(mac_done.pulled, Vec::<String>::new());

        let mini_done = mini.sync(&hub);
        assert_eq!(mini_done.pulled, vec!["skills/deploy/SKILL.md"]);
        assert!(!mini.checkout.path.join(".claude/skills/.trash").exists());
        assert!(!mini.checkout.path.join(".claude/skills/.DS_Store").exists());
        assert!(!mini.checkout.path.join(".claude/skills/deploy/.DS_Store").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
