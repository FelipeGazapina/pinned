//! Machine-side Bunny Edge Storage transport: resolves the calling tab or delegated task,
//! routes control calls (`offer`/`list`/`delete`) over `HubCall::Bunny`, and streams binary
//! uploads/downloads over Hub HTTP (`/api/bunny/object`) or a signed-out `LocalBunny`.

use super::{needs_update, text_json, Machine, CONVEX_OFFER_RETRY, CONVEX_OFFER_WAIT, NOT_LINKED};
use crate::agent::TAB_ENV;
use crate::bunny::{
    access::Op, client::UploadResult, encode_path_segments, guess_content_type, normalize_remote_path, percent_decode_path, AccessKey, Ask, ToolCall, Zone,
    HUB_DOWN, INLINE_DOWNLOAD_MAX, INLINE_UPLOAD_MAX, MAX_OBJECT_BYTES, SIGNED_OUT, UNKNOWN_TAB,
};
use crate::connectors::Connectors;
use crate::delegate::{Access, Parent};
use crate::link::HubHttp;
use crate::wire::HubCall;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, Metadata};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// 60s shorter than `reminders.rs`'s 1800s socket read timeout so a timed-out HTTP transfer fails
/// before the MCP caller disconnects, preventing post-timeout `delete_local` removals.
const STREAM_TIMEOUT: Duration = Duration::from_secs(1740);
const DELETE_LOCAL_WINDOW: Duration = Duration::from_secs(1760);
const LARGE_UPLOAD_HINT_BYTES: u64 = 10 * 1024 * 1024;
const MAX_ERROR_BODY: usize = 64 * 1024;
const TASK_WALK_MAX: usize = 32;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DownloadSaved {
    pub zone: String,
    pub path: String,
    pub local_path: String,
    pub size: u64,
    pub content_type: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DownloadInline {
    pub zone: String,
    pub path: String,
    pub size: u64,
    pub content_type: String,
    pub content: String,
}

/// Signed-out desktop fallback when the machine has no hub link.
pub trait LocalBunny: Send + Sync {
    fn ask(&self, tab: &str, ask: Ask) -> Result<Value, String>;
    #[allow(clippy::too_many_arguments)]
    fn upload_file(
        &self,
        tab: &str,
        zone: Option<&str>,
        remote_path: &str,
        local_path: &Path,
        size: u64,
        content_type: &str,
        sha256: &str,
    ) -> Result<UploadResult, String>;
    fn upload_bytes(
        &self,
        tab: &str,
        zone: Option<&str>,
        remote_path: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: &str,
    ) -> Result<UploadResult, String>;
    fn download_to_file(&self, tab: &str, zone: Option<&str>, remote_path: &str, dest: &Path) -> Result<DownloadSaved, String>;
    fn download_inline(&self, tab: &str, zone: Option<&str>, remote_path: &str) -> Result<DownloadInline, String>;
}

/// Direct `Connectors`-backed `LocalBunny` for a signed-out desktop app.
pub struct ConnectorsBunny {
    connectors: Arc<Connectors>,
    machine: Arc<Machine>,
    base_url: Option<String>,
}

impl ConnectorsBunny {
    pub fn new(connectors: Arc<Connectors>, machine: Arc<Machine>) -> Self {
        Self { connectors, machine, base_url: None }
    }

    #[cfg(test)]
    fn with_base_url(connectors: Arc<Connectors>, machine: Arc<Machine>, base_url: String) -> Self {
        Self { connectors, machine, base_url: Some(base_url) }
    }

    fn tab_finder(&self) -> (String, impl Fn(&str, &str) -> Option<crate::wire::TabView> + Sync + '_) {
        let listed = self.machine.listed_id();
        let here = listed.clone();
        let find = move |on: &str, id: &str| {
            if !on.is_empty() && on != "local" && on != here {
                return None;
            }
            self.machine.tabs().into_iter().find(|view| view.id == id)
        };
        (listed, find)
    }

    fn object_url(&self, zone: &Zone, effective_path: &str) -> String {
        let base = self.base_url.clone().unwrap_or_else(|| zone.region.base_url());
        format!("{}/{}/{}", base.trim_end_matches('/'), zone.id, encode_path_segments(effective_path))
    }

    fn upload_direct(
        &self,
        zone: &Zone,
        key: &AccessKey,
        effective_path: &str,
        size: u64,
        content_type: &str,
        sha256: &str,
        body: reqwest::blocking::Body,
    ) -> Result<UploadResult, String> {
        let url = self.object_url(zone, effective_path);
        let resp = blocking_client()?
            .put(&url)
            .header("AccessKey", key.secret())
            .header("Content-Type", content_type)
            .header("Content-Length", size.to_string())
            .header("Checksum", sha256.to_ascii_uppercase())
            .body(body)
            .send()
            .map_err(|e| format!("Bunny Storage upload failed: {}", key.scrub(&e.without_url().to_string())))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = read_bounded_blocking(resp, MAX_ERROR_BODY);
            return Err(format!("Bunny Storage upload answered {}: {}", status.as_u16(), key.scrub(text.trim())));
        }
        Ok(UploadResult {
            zone: zone.id.clone(),
            path: effective_path.to_owned(),
            size,
            content_type: content_type.to_owned(),
            sha256: sha256.to_ascii_lowercase(),
            public_url: zone.public_url(effective_path),
            deleted_local: None,
            warning: None,
        })
    }

    fn download_direct(&self, zone: &Zone, key: &AccessKey, effective_path: &str) -> Result<(String, reqwest::blocking::Response), String> {
        let url = self.object_url(zone, effective_path);
        let resp = blocking_client()?
            .get(&url)
            .header("AccessKey", key.secret())
            .send()
            .map_err(|e| format!("Bunny Storage download failed: {}", key.scrub(&e.without_url().to_string())))?;
        if !resp.status().is_success() {
            let status = resp.status();
            let text = read_bounded_blocking(resp, MAX_ERROR_BODY);
            return Err(format!("Bunny Storage download answered {}: {}", status.as_u16(), key.scrub(text.trim())));
        }
        let ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("application/octet-stream")
            .to_owned();
        Ok((ct, resp))
    }
}

impl LocalBunny for ConnectorsBunny {
    fn ask(&self, tab: &str, ask: Ask) -> Result<Value, String> {
        let (listed, find) = self.tab_finder();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("Bunny Storage runtime error: {e}"))?;
        rt.block_on(self.connectors.bunny_ask(&listed, tab, &find, ask))
    }

    fn upload_file(
        &self,
        tab: &str,
        zone: Option<&str>,
        remote_path: &str,
        local_path: &Path,
        size: u64,
        content_type: &str,
        sha256: &str,
    ) -> Result<UploadResult, String> {
        let (listed, find) = self.tab_finder();
        let (grant, effective_path, key) = self.connectors.bunny_grant(&listed, tab, &find, Op::Upload { zone, remote_path })?;
        let file = File::open(local_path).map_err(|e| format!("could not open {}: {e}", local_path.display()))?;
        self.upload_direct(&grant.active, &key, &effective_path, size, content_type, sha256, reqwest::blocking::Body::sized(file.take(size), size))
    }

    fn upload_bytes(
        &self,
        tab: &str,
        zone: Option<&str>,
        remote_path: &str,
        bytes: Vec<u8>,
        content_type: &str,
        sha256: &str,
    ) -> Result<UploadResult, String> {
        let (listed, find) = self.tab_finder();
        let (grant, effective_path, key) = self.connectors.bunny_grant(&listed, tab, &find, Op::Upload { zone, remote_path })?;
        let size = bytes.len() as u64;
        self.upload_direct(&grant.active, &key, &effective_path, size, content_type, sha256, reqwest::blocking::Body::from(bytes))
    }

    fn download_to_file(&self, tab: &str, zone: Option<&str>, remote_path: &str, dest: &Path) -> Result<DownloadSaved, String> {
        let (listed, find) = self.tab_finder();
        let (grant, effective_path, key) = self.connectors.bunny_grant(&listed, tab, &find, Op::Download { zone, remote_path })?;
        let (content_type, mut resp) = self.download_direct(&grant.active, &key, &effective_path)?;
        let size = write_atomic_stream(&mut resp, dest)?;
        Ok(DownloadSaved {
            zone: grant.active.id,
            path: effective_path,
            local_path: dest.display().to_string(),
            size,
            content_type,
        })
    }

    fn download_inline(&self, tab: &str, zone: Option<&str>, remote_path: &str) -> Result<DownloadInline, String> {
        let (listed, find) = self.tab_finder();
        let (grant, effective_path, key) = self.connectors.bunny_grant(&listed, tab, &find, Op::Download { zone, remote_path })?;
        let (content_type, resp) = self.download_direct(&grant.active, &key, &effective_path)?;
        let content = read_inline_utf8(resp)?;
        let size = content.len() as u64;
        Ok(DownloadInline { zone: grant.active.id, path: effective_path, size, content_type, content })
    }
}

struct CallerContext {
    owning_tab: String,
    task: Option<String>,
    cwd: PathBuf,
    global: bool,
    bypass: bool,
    read_only: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    size: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
}

impl FileStamp {
    fn of(meta: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            dev: meta.dev(),
            #[cfg(unix)]
            ino: meta.ino(),
        }
    }
}

impl Machine {
    pub(super) fn bunny(&self, tab: Option<&str>, task: Option<&str>, call: ToolCall) -> Result<String, String> {
        let ctx = self.resolve_bunny_caller(tab, task)?;
        match call {
            ToolCall::Offer => self.bunny_control(&ctx, Ask::Offer, true),
            ToolCall::List { prefix, zone, limit } => self.bunny_control(&ctx, Ask::List { zone, prefix, limit }, false),
            ToolCall::Delete { remote_path, zone } => {
                if ctx.read_only {
                    return Err("This session is read-only, so bunny_delete is refused.".into());
                }
                self.bunny_control(&ctx, Ask::Delete { zone, remote_path }, false)
            }
            ToolCall::Upload { local_path, content, remote_path, zone, content_type, delete_local } => {
                if ctx.read_only {
                    return Err("This session is read-only, so bunny_upload is refused.".into());
                }
                self.bunny_upload(&ctx, local_path, content, remote_path, zone, content_type, delete_local)
            }
            ToolCall::Download { remote_path, local_path, inline, zone } => {
                if ctx.read_only {
                    return Err("This session is read-only, so bunny_download is refused.".into());
                }
                self.bunny_download(&ctx, remote_path, local_path, inline, zone)
            }
        }
    }

    fn resolve_bunny_caller(&self, tab: Option<&str>, task: Option<&str>) -> Result<CallerContext, String> {
        let tab_opt = tab.map(str::trim).filter(|s| !s.is_empty());
        let task_opt = task.map(str::trim).filter(|s| !s.is_empty());
        if let Some(task_id) = task_opt {
            let info = self.delegates.get(task_id).ok_or_else(|| format!("no delegated task `{task_id}`"))?;
            let owning_tab = self
                .owning_tab_of_task(&info)
                .ok_or_else(|| format!("delegated task `{task_id}` has no owning tab"))?;
            let (global, tab_read_only) = self.tab(&owning_tab, |t| {
                (super::global::is_global(&t.env), t.read_only || t.reads_only() || t.permission_unknown)
            })?;
            let read_only = tab_read_only || info.access == Access::ReadOnly;
            let bypass = !read_only && !global && info.access == Access::Full;
            return Ok(CallerContext { owning_tab, task: Some(task_id.to_owned()), cwd: info.cwd, global, bypass, read_only });
        }
        let tab_id = tab_opt.ok_or_else(|| format!("{TAB_ENV} is not set: run this inside a pinned tab"))?;
        let (cwd, global, tab_bypass, read_only) = self.tab(tab_id, |t| {
            let global = super::global::is_global(&t.env);
            let ro = t.read_only || t.reads_only() || t.permission_unknown;
            (t.cwd.clone(), global, t.has_full_access(), ro)
        })?;
        let bypass = tab_bypass && !read_only && !global;
        Ok(CallerContext { owning_tab: tab_id.to_owned(), task: None, cwd, global, bypass, read_only })
    }

    fn check_bunny_path(&self, ctx: &CallerContext, raw_path: &str, write: bool) -> Result<PathBuf, String> {
        let resolved = resolve_local_path(&ctx.cwd, raw_path);
        if !ctx.bypass {
            let mut cursor = resolved.as_path();
            loop {
                if let Ok(sym) = fs::symlink_metadata(cursor) {
                    if sym.file_type().is_symlink() && dunce::canonicalize(cursor).is_err() {
                        return Err(format!("`{raw_path}` traverses a broken symlink and is refused outside full-access mode"));
                    }
                }
                match cursor.parent() {
                    Some(parent) if parent != cursor => cursor = parent,
                    _ => break,
                }
            }
        }
        let tool = if write { "Write" } else { "Read" };
        self.guard(&ctx.owning_tab, tool, &json!({ "file_path": resolved.to_string_lossy() }))?;
        if !ctx.bypass {
            let real_cwd = crate::repo_look::resolve(&ctx.cwd)
                .ok_or_else(|| format!("cannot resolve session working directory `{}`", ctx.cwd.display()))?;
            let real_path = crate::repo_look::resolve(&resolved)
                .ok_or_else(|| format!("`{raw_path}` is outside this session's working directory `{}`", ctx.cwd.display()))?;
            match real_path.strip_prefix(&real_cwd) {
                // Files such as `.git/config` and `.claude/settings.json` run commands later, and no prompt covers this write.
                Ok(inside) if write && inside.components().any(|part| part.as_os_str().to_string_lossy().starts_with('.')) => {
                    return Err(format!("`{raw_path}` is a hidden file or sits in a hidden folder, which Bunny tools write or delete in full-access mode only"));
                }
                // `guard` already held the global orchestrator to its own folders.
                Err(_) if !ctx.global => {
                    return Err(format!("`{raw_path}` resolves outside this session's working directory `{}`", ctx.cwd.display()));
                }
                _ => {}
            }
        }
        // Full access does not reach the files that say which MCP servers and settings a session loads.
        // A `..` after a folder that does not exist yet leaves no real path to check, and the write
        // would make that folder and climb back out of it, so it is refused.
        if write {
            let real = crate::repo_look::resolve(&resolved).ok_or_else(|| format!("`{raw_path}` climbs out of a folder that does not exist yet with `..`, which Bunny tools never write through"))?;
            if crate::hooks::protected(&resolved) || crate::hooks::protected(&real) {
                return Err(format!("`{raw_path}` says which MCP servers or settings a session loads, which Bunny tools never write"));
            }
        }
        Ok(resolved)
    }

    fn owning_tab_of_task(&self, task: &crate::delegate::Task) -> Option<String> {
        let has_tab = |id: &str| self.tabs.lock().unwrap().contains_key(id);
        if let Some(thread) = &task.thread {
            if has_tab(&thread.tab) {
                return Some(thread.tab.clone());
            }
        }
        let mut parent = task.parent.clone();
        for _ in 0..TASK_WALK_MAX {
            match parent {
                Parent::Tab(id) => {
                    if has_tab(&id) {
                        return Some(id);
                    }
                    break;
                }
                Parent::Task(pid) => {
                    let next = self.delegates.get(&pid)?;
                    if let Some(thread) = &next.thread {
                        if has_tab(&thread.tab) {
                            return Some(thread.tab.clone());
                        }
                    }
                    parent = next.parent;
                }
            }
        }
        None
    }

    fn bunny_control(&self, ctx: &CallerContext, ask: Ask, retry_unknown: bool) -> Result<String, String> {
        if self.hub_http.lock().unwrap().is_none() {
            let local = self.local_bunny.lock().unwrap().clone();
            if let Some(local) = local {
                return match local.ask(&ctx.owning_tab, ask)? {
                    Value::String(text) => Ok(text),
                    value => text_json(value),
                };
            }
        }
        let started = Instant::now();
        let answer = loop {
            match self.call_hub(HubCall::Bunny {
                tab: ctx.owning_tab.clone(),
                task: ctx.task.clone(),
                ask: ask.clone(),
            }) {
                Err(e) if retry_unknown && e == UNKNOWN_TAB && started.elapsed() < CONVEX_OFFER_WAIT => {
                    std::thread::sleep(CONVEX_OFFER_RETRY);
                }
                answer => break answer,
            }
        };
        match answer {
            Ok(Value::String(text)) => Ok(text),
            Ok(value) => text_json(value),
            Err(e) if e == NOT_LINKED => {
                let local = self.local_bunny.lock().unwrap().clone().ok_or_else(|| SIGNED_OUT.to_owned())?;
                match local.ask(&ctx.owning_tab, ask)? {
                    Value::String(text) => Ok(text),
                    value => text_json(value),
                }
            }
            Err(e) if Self::why_no_hub(&e).is_some() => Err(HUB_DOWN.into()),
            Err(e) => Err(needs_update(e)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn bunny_upload(
        &self,
        ctx: &CallerContext,
        local_path: Option<String>,
        content: Option<String>,
        remote_path: String,
        zone: Option<String>,
        content_type: Option<String>,
        delete_local: bool,
    ) -> Result<String, String> {
        let local_path = local_path.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        if local_path.is_some() == content.is_some() {
            return Err("pass either local_path or content, not both".into());
        }
        let clean_remote = normalize_remote_path(&remote_path, false)?;
        let zone_opt = zone.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let hub_http = self.hub_http.lock().unwrap().clone();
        let local_bunny = self.local_bunny.lock().unwrap().clone();

        if let Some(raw_local) = local_path {
            let upload_started = Instant::now();
            let resolved = self.check_bunny_path(ctx, &raw_local, false)?;
            if delete_local {
                self.check_bunny_path(ctx, &raw_local, true)?;
            }
            let link_before = fs::symlink_metadata(&resolved).map_err(|e| format!("cannot read `{}`: {e}", resolved.display()))?;
            // Before the open, which on a named pipe waits until something writes to it.
            if !fs::metadata(&resolved).is_ok_and(|m| m.is_file()) {
                return Err(format!("`{}` is not a regular file", resolved.display()));
            }
            let mut file = File::open(&resolved).map_err(|e| format!("cannot open `{}`: {e}", resolved.display()))?;
            let meta = file.metadata().map_err(|e| format!("cannot read `{}`: {e}", resolved.display()))?;
            let before_stamp = FileStamp::of(&meta);
            let size = before_stamp.size;
            if size > MAX_OBJECT_BYTES {
                return Err(format!("file is {size} bytes, exceeding the {MAX_OBJECT_BYTES}-byte limit"));
            }
            let sha256 = sha256_reader(&mut file, size)?;
            file.seek(SeekFrom::Start(0)).map_err(|e| format!("cannot rewind `{}`: {e}", resolved.display()))?;
            let ct = content_type
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| guess_content_type(&clean_remote));
            let mut result = if let Some(http) = hub_http {
                hub_upload(&http, ctx, zone_opt, &clean_remote, ct, size, &sha256, reqwest::blocking::Body::sized(file.take(size), size))?
            } else if let Some(local) = local_bunny {
                drop(file);
                local.upload_file(&ctx.owning_tab, zone_opt, &clean_remote, &resolved, size, ct, &sha256)?
            } else {
                return Err(SIGNED_OUT.into());
            };
            if delete_local {
                if upload_started.elapsed() >= DELETE_LOCAL_WINDOW {
                    result.deleted_local = Some(false);
                    result.warning = Some(format!(
                        "upload finished after the safe delete window; kept `{}` on disk instead of deleting it",
                        resolved.display()
                    ));
                } else {
                    let unchanged = match fs::symlink_metadata(&resolved) {
                        Ok(link_after) => {
                            let same_kind = link_after.file_type().is_symlink() == link_before.file_type().is_symlink();
                            let after_meta = if link_after.file_type().is_symlink() { fs::metadata(&resolved).ok() } else { Some(link_after) };
                            same_kind && after_meta.is_some_and(|m| FileStamp::of(&m) == before_stamp)
                        }
                        Err(_) => false,
                    };
                    if unchanged {
                        let removed = fs::remove_file(&resolved);
                        result.deleted_local = Some(removed.is_ok());
                        result.warning = removed.err().map(|e| format!("uploaded, but could not delete `{}`: {e}", resolved.display()));
                    } else {
                        result.deleted_local = Some(false);
                        result.warning = Some(format!(
                            "kept `{}` because the file changed or was replaced during upload (uploaded {} bytes)",
                            resolved.display(),
                            size
                        ));
                    }
                }
            }
            return text_json(serde_json::to_value(result).map_err(|e| e.to_string())?);
        }

        let text = content.expect("checked XOR");
        let bytes = text.into_bytes();
        if bytes.len() > INLINE_UPLOAD_MAX {
            return Err(format!("inline content is {} bytes, exceeding the {INLINE_UPLOAD_MAX}-byte limit; write to a file and pass local_path", bytes.len()));
        }
        let size = bytes.len() as u64;
        let sha256 = sha256_bytes(&bytes);
        let guessed = guess_content_type(&clean_remote);
        let ct = content_type
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(if guessed == "application/octet-stream" { "text/plain; charset=utf-8" } else { guessed });
        let result = if let Some(http) = hub_http {
            hub_upload(&http, ctx, zone_opt, &clean_remote, ct, size, &sha256, reqwest::blocking::Body::from(bytes))?
        } else if let Some(local) = local_bunny {
            local.upload_bytes(&ctx.owning_tab, zone_opt, &clean_remote, bytes, ct, &sha256)?
        } else {
            return Err(SIGNED_OUT.into());
        };
        text_json(serde_json::to_value(result).map_err(|e| e.to_string())?)
    }

    fn bunny_download(
        &self,
        ctx: &CallerContext,
        remote_path: String,
        local_path: Option<String>,
        inline: bool,
        zone: Option<String>,
    ) -> Result<String, String> {
        let local_path = local_path.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        if local_path.is_some() == inline {
            return Err("pass either local_path or inline: true, not both".into());
        }
        let clean_remote = normalize_remote_path(&remote_path, false)?;
        let zone_opt = zone.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let hub_http = self.hub_http.lock().unwrap().clone();
        let local_bunny = self.local_bunny.lock().unwrap().clone();

        if inline {
            let result = if let Some(http) = hub_http {
                hub_download_inline(&http, ctx, zone_opt, &clean_remote)?
            } else if let Some(local) = local_bunny {
                local.download_inline(&ctx.owning_tab, zone_opt, &clean_remote)?
            } else {
                return Err(SIGNED_OUT.into());
            };
            return text_json(serde_json::to_value(result).map_err(|e| e.to_string())?);
        }

        let dest = self.check_bunny_path(ctx, local_path.as_deref().expect("checked XOR"), true)?;
        let result = if let Some(http) = hub_http {
            hub_download_file(&http, ctx, zone_opt, &clean_remote, &dest)?
        } else if let Some(local) = local_bunny {
            local.download_to_file(&ctx.owning_tab, zone_opt, &clean_remote, &dest)?
        } else {
            return Err(SIGNED_OUT.into());
        };
        text_json(serde_json::to_value(result).map_err(|e| e.to_string())?)
    }
}

fn blocking_client() -> Result<reqwest::blocking::Client, String> {
    reqwest::blocking::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(STREAM_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Bunny HTTP client error: {e}"))
}

fn hub_object_url(http: &HubHttp, ctx: &CallerContext, zone: Option<&str>, remote_path: &str) -> Result<reqwest::Url, String> {
    let mut params: Vec<(&str, &str)> = vec![("tab", &ctx.owning_tab), ("path", remote_path)];
    if let Some(z) = zone {
        params.push(("zone", z));
    }
    reqwest::Url::parse_with_params(&format!("{}/api/bunny/object", http.base_url.trim_end_matches('/')), &params)
        .map_err(|e| format!("invalid hub Bunny URL: {e}"))
}

#[allow(clippy::too_many_arguments)]
fn hub_upload(
    http: &HubHttp,
    ctx: &CallerContext,
    zone: Option<&str>,
    remote_path: &str,
    content_type: &str,
    size: u64,
    sha256: &str,
    body: reqwest::blocking::Body,
) -> Result<UploadResult, String> {
    let url = hub_object_url(http, ctx, zone, remote_path)?;
    let started = Instant::now();
    let resp = blocking_client()?
        .put(url)
        .bearer_auth(&http.machine_token)
        .header("Content-Type", content_type)
        .header("Content-Length", size.to_string())
        .header("X-Bunny-Sha256", sha256)
        .body(body)
        .send()
        .map_err(|e| upload_transport_error(size, started.elapsed(), e))?;
    let status = resp.status();
    if !status.is_success() {
        let msg = extract_hub_error(status, resp);
        if matches!(status.as_u16(), 408 | 502 | 504) && (size >= LARGE_UPLOAD_HINT_BYTES || started.elapsed() >= Duration::from_secs(60)) {
            return Err(format!(
                "{msg}. Large uploads through a hosted hub proxy (such as Railway's ~5-minute request body timeout) can time out on slow uplinks; avoid retrying the same oversized file unchanged."
            ));
        }
        return Err(msg);
    }
    resp.json::<UploadResult>()
        .map_err(|e| format!("the hub returned an unreadable upload response: {e}"))
}

fn upload_transport_error(size: u64, elapsed: Duration, err: reqwest::Error) -> String {
    let slow = size >= LARGE_UPLOAD_HINT_BYTES || elapsed >= Duration::from_secs(60) || err.is_timeout();
    let base = format!("{HUB_DOWN} ({})", err.without_url());
    if slow {
        format!(
            "{base}. A hosted hub proxy (such as Railway's ~5-minute request body timeout) may have closed the connection during this {} MB upload; do not retry blindly with the same oversized file.",
            size / (1024 * 1024)
        )
    } else {
        base
    }
}

fn decode_bunny_path_header(resp: &reqwest::blocking::Response, fallback: &str) -> String {
    header_str(resp, "x-bunny-path")
        .and_then(|raw| percent_decode_path(&raw).ok())
        .unwrap_or_else(|| fallback.to_owned())
}

fn hub_download_inline(http: &HubHttp, ctx: &CallerContext, zone: Option<&str>, remote_path: &str) -> Result<DownloadInline, String> {
    let url = hub_object_url(http, ctx, zone, remote_path)?;
    let resp = blocking_client()?
        .get(url)
        .bearer_auth(&http.machine_token)
        .send()
        .map_err(|e| format!("{HUB_DOWN} ({})", e.without_url()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(extract_hub_error(status, resp));
    }
    let resolved_zone = header_str(&resp, "x-bunny-zone").or_else(|| zone.map(str::to_owned)).unwrap_or_default();
    let resolved_path = decode_bunny_path_header(&resp, remote_path);
    let content_type = header_str(&resp, "content-type").unwrap_or_else(|| "application/octet-stream".into());
    let content = read_inline_utf8(resp)?;
    let size = content.len() as u64;
    Ok(DownloadInline { zone: resolved_zone, path: resolved_path, size, content_type, content })
}

fn hub_download_file(http: &HubHttp, ctx: &CallerContext, zone: Option<&str>, remote_path: &str, dest: &Path) -> Result<DownloadSaved, String> {
    let url = hub_object_url(http, ctx, zone, remote_path)?;
    let mut resp = blocking_client()?
        .get(url)
        .bearer_auth(&http.machine_token)
        .send()
        .map_err(|e| format!("{HUB_DOWN} ({})", e.without_url()))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(extract_hub_error(status, resp));
    }
    let resolved_zone = header_str(&resp, "x-bunny-zone").or_else(|| zone.map(str::to_owned)).unwrap_or_default();
    let resolved_path = decode_bunny_path_header(&resp, remote_path);
    let content_type = header_str(&resp, "content-type").unwrap_or_else(|| "application/octet-stream".into());
    let size = write_atomic_stream(&mut resp, dest)?;
    Ok(DownloadSaved {
        zone: resolved_zone,
        path: resolved_path,
        local_path: dest.display().to_string(),
        size,
        content_type,
    })
}

fn header_str(resp: &reqwest::blocking::Response, name: &str) -> Option<String> {
    resp.headers().get(name).and_then(|v| v.to_str().ok()).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn read_bounded_blocking(resp: reqwest::blocking::Response, max: usize) -> String {
    let mut buf = Vec::new();
    let _ = resp.take(max as u64).read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

fn extract_hub_error(status: reqwest::StatusCode, resp: reqwest::blocking::Response) -> String {
    let text = read_bounded_blocking(resp, MAX_ERROR_BODY);
    if let Ok(value) = serde_json::from_str::<Value>(&text) {
        if let Some(msg) = value["error"].as_str().filter(|s| !s.is_empty()) {
            return msg.to_owned();
        }
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        format!("hub Bunny request failed with HTTP {}", status.as_u16())
    } else {
        trimmed.chars().take(300).collect()
    }
}

fn read_inline_utf8(resp: reqwest::blocking::Response) -> Result<String, String> {
    let mut buf = Vec::new();
    resp.take((INLINE_DOWNLOAD_MAX + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed reading object body: {e}"))?;
    if buf.len() > INLINE_DOWNLOAD_MAX {
        return Err(format!("object exceeds inline download limit ({INLINE_DOWNLOAD_MAX} bytes); pass local_path instead"));
    }
    String::from_utf8(buf).map_err(|_| "object is binary (not valid UTF-8); pass local_path instead".to_owned())
}

fn write_atomic_stream(reader: &mut impl Read, dest: &Path) -> Result<u64, String> {
    let parent = match dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        Some(parent) => {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create directory `{}`: {e}", parent.display()))?;
            parent
        }
        None => Path::new("."),
    };
    let tmp = parent.join(format!(".pinned-bunny-{}.tmp", uuid::Uuid::new_v4()));
    let write_res = (|| -> Result<u64, String> {
        let mut file = File::create(&tmp).map_err(|e| format!("cannot create temp file `{}`: {e}", tmp.display()))?;
        let mut total: u64 = 0;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("stream read failed: {e}"))?;
            if n == 0 {
                break;
            }
            total = total.saturating_add(n as u64);
            if total > MAX_OBJECT_BYTES {
                return Err(format!("download exceeded the {MAX_OBJECT_BYTES}-byte limit"));
            }
            file.write_all(&buf[..n]).map_err(|e| format!("disk write failed: {e}"))?;
        }
        file.sync_all().map_err(|e| format!("disk sync failed: {e}"))?;
        Ok(total)
    })();
    match write_res {
        Ok(size) => {
            if let Err(e) = fs::rename(&tmp, dest) {
                let _ = fs::remove_file(&tmp);
                return Err(format!("failed to finalize `{}`: {e}", dest.display()));
            }
            Ok(size)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn resolve_local_path(cwd: &Path, raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return super::home().join(rest);
    }
    let p = Path::new(raw);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

fn sha256_reader(reader: &mut impl Read, limit: u64) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut limited = reader.take(limit);
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = limited.read(&mut buf).map_err(|e| format!("cannot read local file: {e}"))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        hasher.update(&buf[..n]);
    }
    if total != limit {
        return Err(format!("local file shrank while hashing ({total} vs {limit} bytes)"));
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::super::tests::launch;
    use super::*;
    use crate::bunny::{AccessMode, Offer, OfferedZone, Region};
    use crate::connectors::{Connectors, FileStorage};
    use serde_json::json;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn start_http_server(
        handler: impl Fn(String, Vec<(String, String)>, Vec<u8>) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync + 'static,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let handler = handler.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut req_line = String::new();
                    if reader.read_line(&mut req_line).unwrap_or(0) == 0 {
                        return;
                    }
                    let req_line = req_line.trim_end().to_owned();
                    let mut headers = Vec::new();
                    let mut content_len = 0usize;
                    loop {
                        let mut line = String::new();
                        if reader.read_line(&mut line).unwrap_or(0) == 0 {
                            break;
                        }
                        let trimmed = line.trim_end();
                        if trimmed.is_empty() {
                            break;
                        }
                        if let Some((k, v)) = trimmed.split_once(':') {
                            let kl = k.trim().to_ascii_lowercase();
                            let vt = v.trim().to_owned();
                            if kl == "content-length" {
                                content_len = vt.parse().unwrap_or(0);
                            }
                            headers.push((kl, vt));
                        }
                    }
                    let mut body = vec![0u8; content_len];
                    if content_len > 0 {
                        let _ = reader.read_exact(&mut body);
                    }
                    let (status, resp_headers, resp_body) = handler(req_line, headers, body);
                    let mut sock = stream;
                    let mut resp = format!("HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n", resp_body.len());
                    for (k, v) in resp_headers {
                        resp.push_str(&format!("{k}: {v}\r\n"));
                    }
                    resp.push_str("\r\n");
                    let _ = sock.write_all(resp.as_bytes());
                    let _ = sock.write_all(&resp_body);
                });
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn hub_http_streams_upload_delete_local_and_atomic_download() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(dir.path().display().to_string()), false).unwrap();

        let base = start_http_server(|req_line, headers, body| {
            let auth = headers.iter().find(|(k, _)| k == "authorization").map(|(_, v)| v.as_str()).unwrap_or("");
            assert_eq!(auth, "Bearer tok-123");
            if req_line.starts_with("PUT /api/bunny/object?") {
                if req_line.contains("fail.bin") {
                    return (403, vec![("Content-Type".into(), "application/json".into())], br#"{"error":"denied"}"#.to_vec());
                }
                let sha = headers.iter().find(|(k, _)| k == "x-bunny-sha256").map(|(_, v)| v.clone()).unwrap_or_default();
                let ct = headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.clone()).unwrap_or_default();
                let payload = json!({
                    "zone": "media-zone",
                    "path": "reels/clip.mp4",
                    "size": body.len(),
                    "content_type": ct,
                    "sha256": sha,
                    "public_url": "https://cdn.example.com/reels/clip.mp4"
                });
                return (200, vec![("Content-Type".into(), "application/json".into())], payload.to_string().into_bytes());
            }
            if req_line.starts_with("GET /api/bunny/object?") && req_line.contains("notes.txt") {
                return (
                    200,
                    vec![
                        ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                        ("X-Bunny-Zone".into(), "media-zone".into()),
                        ("X-Bunny-Path".into(), "notes.txt".into()),
                    ],
                    b"hello bunny".to_vec(),
                );
            }
            if req_line.starts_with("GET /api/bunny/object?") && req_line.contains("huge.txt") {
                return (
                    200,
                    vec![("Content-Type".into(), "text/plain".into())],
                    vec![b'a'; INLINE_DOWNLOAD_MAX + 5],
                );
            }
            (404, vec![], br#"{"error":"not found"}"#.to_vec())
        });
        m.set_hub_http(Some(HubHttp { base_url: base, machine_token: "tok-123".into() }));

        let src = dir.path().join("clip.mp4");
        fs::write(&src, b"mp4-content").unwrap();

        let err = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: Some("clip.mp4".into()),
                    content: None,
                    remote_path: "fail.bin".into(),
                    zone: None,
                    content_type: None,
                    delete_local: true,
                },
            )
            .unwrap_err();
        assert_eq!(err, "denied");
        assert!(src.exists(), "local file must stay when upload fails");

        let out = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: Some("clip.mp4".into()),
                    content: None,
                    remote_path: "reels/clip.mp4".into(),
                    zone: None,
                    content_type: None,
                    delete_local: true,
                },
            )
            .unwrap();
        assert!(!src.exists(), "local file removed after upload succeeded");
        let parsed: UploadResult = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed.size, 11);
        assert_eq!(parsed.content_type, "video/mp4");
        assert_eq!(parsed.sha256, sha256_bytes(b"mp4-content"));

        let inline_out = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: None,
                    content: Some("caption text".into()),
                    remote_path: "reels/caption.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
            )
            .unwrap();
        let inline_parsed: UploadResult = serde_json::from_str(&inline_out).unwrap();
        assert_eq!(inline_parsed.size, 12);

        let dl_inline = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Download { remote_path: "notes.txt".into(), local_path: None, inline: true, zone: None },
            )
            .unwrap();
        let dl_inline: DownloadInline = serde_json::from_str(&dl_inline).unwrap();
        assert_eq!(dl_inline.content, "hello bunny");
        assert_eq!(dl_inline.zone, "media-zone");

        let too_big = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Download { remote_path: "huge.txt".into(), local_path: None, inline: true, zone: None },
            )
            .unwrap_err();
        assert!(too_big.contains("inline download limit"), "{too_big}");

        let dl_file = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Download {
                    remote_path: "notes.txt".into(),
                    local_path: Some("nested/out.txt".into()),
                    inline: false,
                    zone: None,
                },
            )
            .unwrap();
        let dl_file: DownloadSaved = serde_json::from_str(&dl_file).unwrap();
        assert_eq!(dl_file.size, 11);
        assert_eq!(fs::read_to_string(dir.path().join("nested/out.txt")).unwrap(), "hello bunny");
    }

    #[test]
    fn signed_out_local_bunny_handles_offer_upload_and_download() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(dir.path().display().to_string()), false).unwrap();

        let base = start_http_server(|req_line, headers, body| {
            let auth = headers.iter().find(|(k, _)| k == "accesskey").map(|(_, v)| v.as_str()).unwrap_or("");
            assert_eq!(auth, "local-bunny-key-4321");
            match req_line.as_str() {
                "GET /media-zone/ HTTP/1.1" => (200, vec![], b"[]".to_vec()),
                "PUT /media-zone/doc.txt HTTP/1.1" => {
                    assert_eq!(body, b"hello local");
                    (201, vec![], b"{}".to_vec())
                }
                "GET /media-zone/doc.txt HTTP/1.1" => (200, vec![("Content-Type".into(), "text/plain".into())], b"hello local".to_vec()),
                _ => (404, vec![], b"not found".to_vec()),
            }
        });

        let store_dir = dir.path().join("store");
        let key = AccessKey::parse("media-zone", "local-bunny-key-4321").unwrap();
        key.keep(&FileStorage::new(store_dir.clone())).unwrap();
        fs::write(
            store_dir.join("connectors.json"),
            serde_json::to_vec(&json!({
                "connectors": [],
                "bunny": [{ "id": "media-zone", "region": "ny", "pull_url": "https://cdn.example.com", "key_hint": "…4321" }]
            }))
            .unwrap(),
        )
        .unwrap();
        let connectors = Arc::new(Connectors::new(FileStorage::new(store_dir), "/bin/pinned".into()));
        m.set_local_bunny(Some(Arc::new(ConnectorsBunny::with_base_url(connectors, m.clone(), base))));

        let offer_json = m.bunny(Some(&tab), None, ToolCall::Offer).unwrap();
        let offer: Offer = serde_json::from_str(&offer_json).unwrap();
        assert_eq!(
            offer,
            Offer {
                zones: vec![OfferedZone { id: "media-zone".into(), region: Region::Ny, pull_url: Some("https://cdn.example.com".into()) }],
                default_zone: "media-zone".into(),
                prefix: None,
                mode: AccessMode::Full,
            }
        );

        let uploaded = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: None,
                    content: Some("hello local".into()),
                    remote_path: "doc.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
            )
            .unwrap();
        let uploaded: UploadResult = serde_json::from_str(&uploaded).unwrap();
        assert_eq!(uploaded.public_url.as_deref(), Some("https://cdn.example.com/doc.txt"));

        let downloaded = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Download { remote_path: "doc.txt".into(), local_path: None, inline: true, zone: None },
            )
            .unwrap();
        let downloaded: DownloadInline = serde_json::from_str(&downloaded).unwrap();
        assert_eq!(downloaded.content, "hello local");
    }

    #[test]
    fn delegated_child_resolves_worktree_cwd_and_owning_tab() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let parent_dir = tempfile::tempdir().unwrap();
        let worktree_dir = tempfile::tempdir().unwrap();
        fs::write(worktree_dir.path().join("render.txt"), b"from-worktree").unwrap();

        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(parent_dir.path().display().to_string()), false).unwrap();
        let task_id = m
            .delegates
            .begin(crate::delegate::NewTask {
                parent: Parent::Tab(tab.clone()),
                tool: None,
                title: "render".into(),
                account: "claude".into(),
                provider: crate::accounts::Provider::Claude,
                model: None,
                cwd: worktree_dir.path().to_path_buf(),
                mode: crate::delegate::Mode::Async,
                access: crate::delegate::Access::Auto,
                isolated: true,
                caller_key: format!("tab:{tab}"),
                client_request_id: None,
                role: None,
            })
            .id;

        let expected_tab = tab.clone();
        let base = start_http_server(move |req_line, _, body| {
            assert!(req_line.contains(&format!("tab={expected_tab}")), "{req_line}");
            assert_eq!(body, b"from-worktree");
            let payload = json!({
                "zone": "media-zone",
                "path": "out/render.txt",
                "size": body.len(),
                "content_type": "text/plain; charset=utf-8",
                "sha256": sha256_bytes(&body),
                "public_url": null
            });
            (200, vec![("Content-Type".into(), "application/json".into())], payload.to_string().into_bytes())
        });
        m.set_hub_http(Some(HubHttp { base_url: base, machine_token: "tok-child".into() }));

        let out = m
            .bunny(
                None,
                Some(&task_id),
                ToolCall::Upload {
                    local_path: Some("render.txt".into()),
                    content: None,
                    remote_path: "out/render.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
            )
            .unwrap();
        let res: UploadResult = serde_json::from_str(&out).unwrap();
        assert_eq!(res.size, 13);
    }

    #[test]
    fn local_paths_are_confined_for_non_bypass_and_global_orchestrator() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("project");
        let outside = root.path().join("outside");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();
        let inside_file = workspace.join("ok.txt");
        let outside_file = outside.join("secret.txt");
        fs::write(&inside_file, b"inside-ok").unwrap();
        fs::write(&outside_file, b"top-secret").unwrap();

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_file, workspace.join("link-file.txt")).unwrap();
            std::os::unix::fs::symlink(&outside, workspace.join("link-dir")).unwrap();
            std::os::unix::fs::symlink(outside.join("dangling.txt"), workspace.join("broken-link.txt")).unwrap();
        }

        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(workspace.display().to_string()), false).unwrap();
        let base = start_http_server(|req_line, _, body| {
            if req_line.starts_with("PUT ") {
                let payload = json!({
                    "zone": "media-zone",
                    "path": "ok.txt",
                    "size": body.len(),
                    "content_type": "text/plain; charset=utf-8",
                    "sha256": sha256_bytes(&body),
                    "public_url": null
                });
                return (200, vec![("Content-Type".into(), "application/json".into())], payload.to_string().into_bytes());
            }
            (
                200,
                vec![
                    ("Content-Type".into(), "text/plain; charset=utf-8".into()),
                    ("X-Bunny-Zone".into(), "media-zone".into()),
                    ("X-Bunny-Path".into(), "ok.txt".into()),
                ],
                b"downloaded".to_vec(),
            )
        });
        m.set_hub_http(Some(HubHttp { base_url: base.clone(), machine_token: "tok-confine".into() }));

        let bad_paths = [
            "~/.ssh/id_ed25519".to_owned(),
            outside_file.display().to_string(),
            "../outside/secret.txt".to_owned(),
            #[cfg(unix)]
            "link-file.txt".to_owned(),
            #[cfg(unix)]
            "broken-link.txt".to_owned(),
        ];
        for bad in &bad_paths {
            assert!(
                m.bunny(
                    Some(&tab),
                    None,
                    ToolCall::Upload {
                        local_path: Some(bad.clone()),
                        content: None,
                        remote_path: "stolen.txt".into(),
                        zone: None,
                        content_type: None,
                        delete_local: false,
                    },
                )
                .is_err(),
                "upload must refuse {bad}"
            );
            assert!(
                m.bunny(
                    Some(&tab),
                    None,
                    ToolCall::Download {
                        remote_path: "ok.txt".into(),
                        local_path: Some(bad.clone()),
                        inline: false,
                        zone: None,
                    },
                )
                .is_err(),
                "download must refuse {bad}"
            );
        }
        #[cfg(unix)]
        assert!(
            m.bunny(
                Some(&tab),
                None,
                ToolCall::Download {
                    remote_path: "ok.txt".into(),
                    local_path: Some("link-dir/new.txt".into()),
                    inline: false,
                    zone: None,
                },
            )
            .is_err(),
            "download must refuse symlinked parent directory escaping cwd"
        );

        let uploaded = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: Some("ok.txt".into()),
                    content: None,
                    remote_path: "ok.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
            )
            .unwrap();
        let res: UploadResult = serde_json::from_str(&uploaded).unwrap();
        assert_eq!(res.size, 9);

        let downloaded = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Download {
                    remote_path: "ok.txt".into(),
                    local_path: Some("sub/fetched.txt".into()),
                    inline: false,
                    zone: None,
                },
            )
            .unwrap();
        let saved: DownloadSaved = serde_json::from_str(&downloaded).unwrap();
        assert_eq!(saved.size, 10);
        assert_eq!(fs::read_to_string(workspace.join("sub/fetched.txt")).unwrap(), "downloaded");

        let fetch = |tab: &str, to: &str| {
            m.bunny(Some(tab), None, ToolCall::Download { remote_path: "ok.txt".into(), local_path: Some(to.into()), inline: false, zone: None })
        };
        for hidden in [".claude/settings.json", ".mcp.json", "sub/.git/config"] {
            let err = fetch(&tab, hidden).unwrap_err();
            assert!(err.contains("hidden"), "{hidden}: {err}");
            assert!(!workspace.join(hidden).exists(), "{hidden}");
        }

        let outside_drop = outside.join("drop.txt").display().to_string();
        let mode = |tab: &str, mode: &str| {
            m.tab(tab, |t| (t.permission_mode, t.mode_live) = (Some(mode.into()), true)).unwrap();
        };
        mode(&tab, "bypassPermissions");
        for protected in [".claude/settings.json", ".claude/settings.local.json", ".mcp.json"] {
            assert_eq!(fetch(&tab, protected), Err(format!("`{protected}` says which MCP servers or settings a session loads, which Bunny tools never write")), "full access does not reach it");
            assert!(!workspace.join(protected).exists(), "{protected}");
        }
        #[cfg(unix)]
        {
            fs::create_dir_all(workspace.join(".claude")).unwrap();
            std::os::unix::fs::symlink(workspace.join(".claude"), workspace.join("claude_link")).unwrap();
            let linked = "claude_link/settings.local.json";
            assert_eq!(fetch(&tab, linked), Err(format!("`{linked}` says which MCP servers or settings a session loads, which Bunny tools never write")), "a folder linked to .claude reaches it");
            assert!(!workspace.join(".claude/settings.local.json").exists());
        }
        fs::create_dir_all(workspace.join(".claude")).unwrap();
        let climbed = ".claude/missing/../settings.json";
        // Windows applies a `..` to the text of a path before it looks at a folder, so there the
        // write lands in `.claude/settings.json` without making `missing`, and is refused as that file.
        let refused = if cfg!(windows) { "says which MCP servers or settings a session loads, which Bunny tools never write" } else { "climbs out of a folder that does not exist yet with `..`, which Bunny tools never write through" };
        assert_eq!(fetch(&tab, climbed), Err(format!("`{climbed}` {refused}")), "a `..` after a missing folder reaches it");
        assert!(!workspace.join(".claude/settings.json").exists() && !workspace.join(".claude/missing").exists());
        fetch(&tab, &outside_drop).expect("a run in full access reaches any path");
        let full_tab = m.open_tab(Some(workspace.display().to_string()), true).unwrap();
        fetch(&full_tab, &outside_drop).expect("a tab started in full access reaches any path");
        mode(&full_tab, "default");
        fetch(&full_tab, &outside_drop).expect_err("the tab left full access");

        let global_dir = root.path().join("global-orch");
        fs::create_dir_all(&global_dir).unwrap();
        fs::write(global_dir.join("note.txt"), b"from-orch").unwrap();
        let global_account = m.account_for(None, &global_dir).unwrap();
        let global_tab = m.add_tab(
            global_dir.clone(),
            global_account,
            vec![],
            vec![(crate::agent::ROLE_ENV.into(), crate::global_orchestrator::ROLE.into())],
            true,
            None,
        );
        assert!(
            m.bunny(
                Some(&global_tab),
                None,
                ToolCall::Upload {
                    local_path: Some(outside_file.display().to_string()),
                    content: None,
                    remote_path: "stolen.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
            )
            .is_err(),
            "global orchestrator must be blocked outside its roots even when bypass=true"
        );
        assert!(
            m.bunny(
                Some(&global_tab),
                None,
                ToolCall::Download {
                    remote_path: "ok.txt".into(),
                    local_path: Some(outside.join("drop.txt").display().to_string()),
                    inline: false,
                    zone: None,
                },
            )
            .is_err(),
            "global orchestrator must not write outside its roots"
        );
        let err = fetch(&global_tab, ".claude/settings.json").unwrap_err();
        assert!(err.contains("hidden"), "{err}");
        let orch_ok = m
            .bunny(
                Some(&global_tab),
                None,
                ToolCall::Upload {
                    local_path: Some("note.txt".into()),
                    content: None,
                    remote_path: "note.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
            )
            .unwrap();
        assert_eq!(serde_json::from_str::<UploadResult>(&orch_ok).unwrap().size, 9);
    }

    #[test]
    fn read_only_sessions_refuse_upload_download_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), b"hello").unwrap();
        let m = Machine::new(launch(), None, None, |_| {});

        let ro_tab = m.open_tab(Some(dir.path().display().to_string()), false).unwrap();
        m.tabs.lock().unwrap().get_mut(&ro_tab).unwrap().make_read_only();

        let parent_tab = m.open_tab(Some(dir.path().display().to_string()), true).unwrap();
        let ro_task_id = m
            .delegates
            .begin(crate::delegate::NewTask {
                parent: Parent::Tab(parent_tab.clone()),
                tool: None,
                title: "codex-ro".into(),
                account: "codex".into(),
                provider: crate::accounts::Provider::Codex,
                model: None,
                cwd: dir.path().to_path_buf(),
                mode: crate::delegate::Mode::Async,
                access: Access::ReadOnly,
                isolated: false,
                caller_key: format!("tab:{parent_tab}"),
                client_request_id: None,
                role: None,
            })
            .id;

        for (tab_arg, task_arg, label) in [
            (Some(ro_tab.as_str()), None, "read-only tab"),
            (None, Some(ro_task_id.as_str()), "delegated Access::ReadOnly task"),
        ] {
            for call in [
                ToolCall::Upload {
                    local_path: Some("a.txt".into()),
                    content: None,
                    remote_path: "a.txt".into(),
                    zone: None,
                    content_type: None,
                    delete_local: false,
                },
                ToolCall::Download {
                    remote_path: "a.txt".into(),
                    local_path: None,
                    inline: true,
                    zone: None,
                },
                ToolCall::Delete { remote_path: "a.txt".into(), zone: None },
            ] {
                let err = m.bunny(tab_arg, task_arg, call).unwrap_err();
                assert!(err.contains("read-only"), "{label}: {err}");
            }
        }
    }

    #[test]
    fn delete_local_keeps_file_when_it_grows_or_is_replaced_during_upload() {
        let dir = tempfile::tempdir().unwrap();
        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(dir.path().display().to_string()), false).unwrap();

        let growing = dir.path().join("growing.mp4");
        fs::write(&growing, b"first-chunk").unwrap();
        let growing_clone = growing.clone();

        let replaced = dir.path().join("replaced.mp4");
        fs::write(&replaced, b"original-v1").unwrap();
        let replaced_clone = replaced.clone();
        let staging = dir.path().join("replaced.new");

        let base = start_http_server(move |req_line, _, body| {
            if req_line.contains("growing.mp4") {
                let mut f = fs::OpenOptions::new().append(true).open(&growing_clone).unwrap();
                f.write_all(b"-more-bytes-after-start").unwrap();
            } else if req_line.contains("replaced.mp4") {
                fs::write(&staging, b"replaced-v2").unwrap();
                fs::rename(&staging, &replaced_clone).unwrap();
            }
            let payload = json!({
                "zone": "media-zone",
                "path": "clip.mp4",
                "size": body.len(),
                "content_type": "video/mp4",
                "sha256": sha256_bytes(&body),
                "public_url": null
            });
            (200, vec![("Content-Type".into(), "application/json".into())], payload.to_string().into_bytes())
        });
        m.set_hub_http(Some(HubHttp { base_url: base, machine_token: "tok-race".into() }));

        let out_grow = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: Some("growing.mp4".into()),
                    content: None,
                    remote_path: "growing.mp4".into(),
                    zone: None,
                    content_type: None,
                    delete_local: true,
                },
            )
            .unwrap();
        let res_grow: UploadResult = serde_json::from_str(&out_grow).unwrap();
        assert_eq!(res_grow.deleted_local, Some(false));
        assert!(res_grow.warning.as_deref().unwrap_or("").contains("changed"), "{res_grow:?}");
        assert!(growing.exists(), "growing file must be kept on disk");
        assert_eq!(fs::read(&growing).unwrap(), b"first-chunk-more-bytes-after-start");

        let out_rep = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Upload {
                    local_path: Some("replaced.mp4".into()),
                    content: None,
                    remote_path: "replaced.mp4".into(),
                    zone: None,
                    content_type: None,
                    delete_local: true,
                },
            )
            .unwrap();
        let res_rep: UploadResult = serde_json::from_str(&out_rep).unwrap();
        assert_eq!(res_rep.deleted_local, Some(false));
        assert!(res_rep.warning.as_deref().unwrap_or("").contains("changed"), "{res_rep:?}");
        assert!(replaced.exists(), "renamed replacement file must be kept on disk");
        assert_eq!(fs::read(&replaced).unwrap(), b"replaced-v2");
    }

    #[cfg(unix)]
    #[test]
    fn an_upload_keeps_its_receipt_when_the_local_file_cannot_be_deleted_and_refuses_a_named_pipe() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(dir.path().display().to_string()), false).unwrap();
        let base = start_http_server(|_, _, body| {
            let payload = json!({
                "zone": "media-zone", "path": "clip.mp4", "size": body.len(), "content_type": "video/mp4",
                "sha256": sha256_bytes(&body), "public_url": "https://cdn.example.com/clip.mp4"
            });
            (200, vec![("Content-Type".into(), "application/json".into())], payload.to_string().into_bytes())
        });
        m.set_hub_http(Some(HubHttp { base_url: base, machine_token: "tok".into() }));
        let upload = |local: &str| {
            let call = ToolCall::Upload { local_path: Some(local.into()), content: None, remote_path: "clip.mp4".into(), zone: None, content_type: None, delete_local: true };
            m.bunny(Some(&tab), None, call)
        };

        let locked = dir.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::write(locked.join("clip.mp4"), b"video").unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        let sent = upload("locked/clip.mp4");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        let sent: UploadResult = serde_json::from_str(&sent.unwrap()).unwrap();
        assert_eq!((sent.deleted_local, sent.public_url.as_deref()), (Some(false), Some("https://cdn.example.com/clip.mp4")));
        assert!(sent.warning.as_deref().unwrap_or("").contains("could not delete"), "{sent:?}");
        assert!(locked.join("clip.mp4").exists());

        let pipe = std::ffi::CString::new(dir.path().join("pipe").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let err = upload("pipe").unwrap_err();
        assert!(err.contains("not a regular file"), "{err}");
    }

    #[test]
    fn download_decodes_non_ascii_bunny_path_header() {
        let dir = tempfile::tempdir().unwrap();
        let m = Machine::new(launch(), None, None, |_| {});
        let tab = m.open_tab(Some(dir.path().display().to_string()), false).unwrap();
        let base = start_http_server(|_, _, _| {
            (
                200,
                vec![
                    ("Content-Type".into(), "video/mp4".into()),
                    ("X-Bunny-Zone".into(), "media-zone".into()),
                    ("X-Bunny-Path".into(), "v%C3%ADdeo.mp4".into()),
                ],
                b"utf8-video".to_vec(),
            )
        });
        m.set_hub_http(Some(HubHttp { base_url: base, machine_token: "tok-utf8".into() }));

        let out = m
            .bunny(
                Some(&tab),
                None,
                ToolCall::Download {
                    remote_path: "vídeo.mp4".into(),
                    local_path: Some("local.mp4".into()),
                    inline: false,
                    zone: None,
                },
            )
            .unwrap();
        let saved: DownloadSaved = serde_json::from_str(&out).unwrap();
        assert_eq!(saved.path, "vídeo.mp4");
    }
}
