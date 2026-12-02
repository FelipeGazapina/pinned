//! GitHub, whose token lets any machine of the account clone its private repositories.

use base64::Engine;
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

/// The real GitHub, the default base of a `Client`.
pub const API: &str = "https://api.github.com";
/// A debug build's stand-in for `API`, a loopback http(s) address only (`slack::loopback_root`).
pub const API_ENV: &str = "PINNED_GITHUB_API";
/// Where a signed-in user creates the token pinned asks for, with the `repo` scope picked.
pub const TOKEN_PAGE: &str = "https://github.com/settings/tokens/new?scopes=repo&description=pinned";
/// Claim key and subject prefix for GitHub PR runs.
pub const PR_KEY_PREFIX: &str = "github-pr:";
/// Most repositories `repos` lists, newest push first.
const REPOS_LIMIT: usize = 500;
const ISSUES_PAGES: usize = 3;
const EVENTS_LOOKUPS_MAX: usize = 25;
const PR_PAGES: usize = 2;
const PR_DETAIL_LOOKUPS_MAX: usize = 25;
const CHECK_SUITES_PAGES: usize = 2;
const CHECK_RUNS_PAGES: usize = 3;
const STATUS_PAGES: usize = 3;
const CHECK_SUMMARY_MAX_CHARS: usize = 500;
const REVIEW_COMMENTS_MAX: usize = 20;
const REVIEW_COMMENT_MAX_CHARS: usize = 1000;
const ETAG_CACHE_MAX: usize = 500;
const ETAG_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Bounded conditional-GET cache storing `(etag, body, last_used)` per URL so `304 Not Modified`
/// responses reuse the last payload without consuming GitHub rate-limit quota.
#[derive(Default)]
pub struct EtagCache {
    entries: Mutex<HashMap<String, (String, Value, std::time::Instant)>>,
}

impl EtagCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, key: &str) -> Option<(String, Value)> {
        self.get_at(key, std::time::Instant::now())
    }

    fn get_at(&self, key: &str, now: std::time::Instant) -> Option<(String, Value)> {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        let expired = entries.get(key).is_some_and(|(_, _, used)| now.saturating_duration_since(*used) >= ETAG_CACHE_TTL);
        if expired {
            entries.remove(key);
            return None;
        }
        let (etag, value, used) = entries.get_mut(key)?;
        *used = now;
        Some((etag.clone(), value.clone()))
    }

    fn put(&self, key: String, etag: String, value: Value) {
        self.put_at(key, etag, value, std::time::Instant::now());
    }

    fn put_at(&self, key: String, etag: String, value: Value, now: std::time::Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        entries.retain(|_, (_, _, used)| now.saturating_duration_since(*used) < ETAG_CACHE_TTL);
        if !entries.contains_key(&key) && entries.len() >= ETAG_CACHE_MAX {
            let evict_count = (entries.len() / 2).max(1);
            let mut by_age: Vec<(String, std::time::Instant)> = entries.iter().map(|(k, (_, _, used))| (k.clone(), *used)).collect();
            by_age.sort_by_key(|(_, used)| *used);
            for (old_key, _) in by_age.into_iter().take(evict_count) {
                entries.remove(&old_key);
            }
        }
        entries.insert(key, (etag, value, now));
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum PrEvent {
    /// PR opened, converted from draft to ready-for-review (when `drafts == false`), or labeled (when `label` is set).
    Opened,
    /// All check runs and commit statuses on `head_sha` completed and passed (`total > 0`, 0 pending, 0 failed, 0 stale).
    ChecksPassed,
    /// Checks on `head_sha` completed (`pending == 0`) with at least one failure.
    ChecksFailed,
    /// A review with state `CHANGES_REQUESTED` was submitted after `since`.
    ChangesRequested,
    /// A review with state `APPROVED` was submitted after `since`.
    Approved,
    /// PR was merged (`merged_at > since`).
    Merged,
}

impl PrEvent {
    pub fn as_str(self) -> &'static str {
        match self {
            PrEvent::Opened => "opened",
            PrEvent::ChecksPassed => "checks-passed",
            PrEvent::ChecksFailed => "checks-failed",
            PrEvent::ChangesRequested => "changes-requested",
            PrEvent::Approved => "approved",
            PrEvent::Merged => "merged",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PullRequest {
    pub id: u64,
    pub number: u64,
    pub repo: String,
    pub title: String,
    pub body: Option<String>,
    pub url: String,
    pub author: String,
    pub draft: bool,
    pub head_ref: String,
    pub head_sha: String,
    pub head_repo: Option<String>,
    pub base_ref: String,
    pub labels: Vec<String>,
    pub created_at: String,
    pub updated_at: String,
    pub merged_at: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FailedCheck {
    pub name: String,
    pub conclusion: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CheckSummary {
    pub total: usize,
    pub passed: usize,
    pub failed: Vec<FailedCheck>,
    pub pending: usize,
    pub stale: usize,
    pub latest_at: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ReviewComment {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub body: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Review {
    pub id: u64,
    pub author: String,
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub url: String,
    pub submitted_at: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub comments: Vec<ReviewComment>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrMatch {
    pub event: PrEvent,
    pub pr: PullRequest,
    pub checks: Option<CheckSummary>,
    pub review: Option<Review>,
    pub matched_at: String,
}

#[derive(Clone, Debug)]
pub struct PrQuery<'a> {
    pub repo: &'a str,
    pub event: PrEvent,
    pub base: &'a str,
    pub label: &'a str,
    pub drafts: bool,
    pub forks: bool,
    pub since: &'a str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IssueScan {
    pub issues: Vec<Issue>,
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrScan {
    pub matches: Vec<PrMatch>,
    pub truncated: bool,
}

pub fn pr_match_key(slug: &str, number: u64, event: PrEvent, head_sha: &str, review_id: Option<u64>) -> String {
    let repo = slug.to_ascii_lowercase();
    match event {
        PrEvent::Opened => format!("{PR_KEY_PREFIX}{repo}#{number}:opened"),
        PrEvent::ChecksPassed => format!("{PR_KEY_PREFIX}{repo}#{number}:ci-pass:{head_sha}"),
        PrEvent::ChecksFailed => format!("{PR_KEY_PREFIX}{repo}#{number}:ci-fail:{head_sha}"),
        PrEvent::ChangesRequested | PrEvent::Approved => {
            format!("{PR_KEY_PREFIX}{repo}#{number}:review:{}", review_id.unwrap_or(0))
        }
        PrEvent::Merged => format!("{PR_KEY_PREFIX}{repo}#{number}:merged"),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Account {
    pub login: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct Repo {
    /// `owner/name`.
    pub full_name: String,
    pub clone_url: String,
    pub private: bool,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub id: u64,
    pub number: u64,
    pub repo: String,
    pub title: String,
    pub body: Option<String>,
    pub url: String,
    pub author: String,
    pub labels: Vec<String>,
    pub created_at: String,
}

fn api() -> String {
    #[cfg(test)]
    if let Some(root) = API_ROOT.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return root;
    }
    crate::slack::loopback_root(API_ENV, API)
}

/// Points GitHub calls at `url` for a test. `None` restores the real API.
#[cfg(test)]
pub fn set_api(url: Option<String>) {
    *API_ROOT.lock().unwrap_or_else(|e| e.into_inner()) = url;
}

#[cfg(test)]
static API_ROOT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

#[cfg(test)]
static API_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) struct TestApiGuard(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

#[cfg(test)]
impl TestApiGuard {
    pub(crate) fn set(url: String) -> Self {
        let guard = API_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_api(Some(url));
        Self(guard)
    }
}

#[cfg(test)]
impl Drop for TestApiGuard {
    fn drop(&mut self) {
        set_api(None);
    }
}

/// Why a GitHub call failed; `Display` is the text `account` and `repos` have always returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// GitHub answered 401, or 403 for a reason other than a rate limit: the token is refused or may not do this.
    Unauthorized(String),
    /// The outcome is unknown: the connection broke once the request was out, or the answer did not read. GitHub may
    /// have done what was asked.
    Failed(String),
    /// GitHub answered `status`, which is not a success, a 401 or a token's 403, so it did nothing. `busy` for a rate
    /// limit (a 403 that says so, or a 429) and for a 5xx.
    Answered { status: u16, busy: bool, text: String },
    /// The request never left: the name did not resolve or the connection was refused.
    Unreachable(String),
    /// No answer in time: GitHub may have done what was asked.
    TimedOut(String),
}

impl Error {
    /// Whether GitHub may have done what was asked: the request went out and no answer said it did not.
    pub fn may_have_reached(&self) -> bool {
        matches!(self, Error::Failed(_) | Error::TimedOut(_))
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Error::Unauthorized(text) | Error::Failed(text) | Error::Answered { text, .. } | Error::Unreachable(text) | Error::TimedOut(text)) = self;
        f.write_str(text)
    }
}

impl std::error::Error for Error {}

impl From<Error> for String {
    fn from(error: Error) -> String {
        error.to_string()
    }
}

/// How long one GitHub call may take.
pub const CALL_TIMEOUT: std::time::Duration = crate::connectors::CALL_TIMEOUT;

/// A GitHub API at `api` that `token` signs in to.
#[derive(Clone)]
pub struct Client {
    pub api: String,
    pub token: String,
    /// How long one call may take; `CALL_TIMEOUT` unless a caller asks for another.
    pub timeout: std::time::Duration,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("api", &self.api).finish_non_exhaustive()
    }
}

enum RawResponse {
    Modified { body: Value, link: Option<String>, etag: Option<String> },
    NotModified,
}

impl Client {
    /// The real GitHub (or `API_ENV` in a debug/test build).
    pub fn new(token: &str) -> Client {
        Client { api: api().trim_end_matches('/').to_owned(), token: token.into(), timeout: CALL_TIMEOUT }
    }

    pub async fn get(&self, path: &str) -> Result<Value, Error> {
        self.call("pinned", reqwest::Method::GET, path, None).await
    }

    async fn get_with_link(&self, path: &str) -> Result<(Value, Option<String>), Error> {
        self.call_with_link("pinned", reqwest::Method::GET, path, None).await
    }

    pub async fn get_cached(&self, path: &str, cache: Option<&EtagCache>) -> Result<(Value, Option<String>, bool), Error> {
        let cache_key = format!("{}{path}", self.api);
        let cached = cache.and_then(|c| c.get(&cache_key));
        let if_none_match = cached.as_ref().map(|(etag, _)| etag.as_str());
        match self.call_raw("pinned", reqwest::Method::GET, path, None, if_none_match).await? {
            RawResponse::NotModified => match cached {
                Some((_, body)) => Ok((body, None, true)),
                None => Err(Error::Failed("GitHub answered 304 without a cached response".into())),
            },
            RawResponse::Modified { body, link, etag } => {
                if let (Some(c), Some(etag)) = (cache, etag) {
                    c.put(cache_key, etag, body.clone());
                }
                Ok((body, link, false))
            }
        }
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, Error> {
        self.call("pinned", reqwest::Method::POST, path, Some(body)).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Value, Error> {
        self.call("pinned", reqwest::Method::PUT, path, Some(body)).await
    }

    /// `get` that names itself `agent` in the `User-Agent` header.
    pub async fn get_as(&self, agent: &str, path: &str) -> Result<Value, Error> {
        self.call(agent, reqwest::Method::GET, path, None).await
    }

    /// `post` that names itself `agent` in the `User-Agent` header.
    pub async fn post_as(&self, agent: &str, path: &str, body: &Value) -> Result<Value, Error> {
        self.call(agent, reqwest::Method::POST, path, Some(body)).await
    }

    async fn call(&self, agent: &str, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<Value, Error> {
        self.call_with_link(agent, method, path, body).await.map(|(value, _)| value)
    }

    async fn call_with_link(&self, agent: &str, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<(Value, Option<String>), Error> {
        match self.call_raw(agent, method, path, body, None).await? {
            RawResponse::Modified { body, link, .. } => Ok((body, link)),
            RawResponse::NotModified => Err(Error::Failed("GitHub answered 304 unexpectedly".into())),
        }
    }

    async fn call_raw(
        &self,
        agent: &str,
        method: reqwest::Method,
        path: &str,
        body: Option<&Value>,
        if_none_match: Option<&str>,
    ) -> Result<RawResponse, Error> {
        // No redirect is followed: a 307 would resend the token and the body to wherever it points.
        let mut http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
        // A proxy variable applies to the real GitHub only: a call to any other API goes straight to it.
        if self.api != API {
            http = http.no_proxy();
        }
        let http = http.build().map_err(|e| Error::Unreachable(format!("GitHub unreachable: {e}")))?;
        let mut request = http
            .request(method, format!("{}{path}", self.api))
            .timeout(self.timeout)
            .bearer_auth(&self.token)
            .header("User-Agent", agent)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(etag) = if_none_match {
            request = request.header("If-None-Match", etag);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        // reqwest's error names the URL, never a header, so the token stays out of it.
        let response = request.send().await.map_err(|e| match () {
            _ if e.is_timeout() => Error::TimedOut(format!("GitHub did not answer in time: {e}")),
            _ if e.is_connect() => Error::Unreachable(format!("GitHub unreachable: {e}")),
            _ => Error::Failed(format!("GitHub unreachable: {e}")),
        })?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(RawResponse::NotModified);
        }
        let remaining = response.headers().get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let link = response.headers().get("link").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let etag = response.headers().get("etag").and_then(|v| v.to_str().ok()).map(str::to_owned);
        let read = response.json::<Value>().await;
        if status.as_u16() == 401 {
            return Err(Error::Unauthorized("GitHub refused the token".into()));
        }
        if !status.is_success() {
            // An answer that is not a success did nothing, whatever its body holds.
            let message = read.as_ref().ok().and_then(|body| body["message"].as_str()).unwrap_or_default().to_owned();
            return Err(match status.as_u16() {
                403 if rate_limited(remaining.as_deref(), &message) => Error::Answered { status: 403, busy: true, text: format!("GitHub rate limit reached, try again later: {message}") },
                403 => Error::Unauthorized(format!("GitHub answered {status}: {message}")),
                429 => Error::Answered { status: 429, busy: true, text: format!("GitHub rate limit reached, try again later: {message}") },
                code => Error::Answered { status: code, busy: code >= 500, text: format!("GitHub answered {status}: {message}") },
            });
        }
        let body = read.map_err(|e| match () {
            _ if e.is_timeout() => Error::TimedOut(format!("GitHub did not answer in time: {e}")),
            _ => Error::Failed(format!("GitHub sent a bad response: {e}")),
        })?;
        Ok(RawResponse::Modified { body, link, etag })
    }
}

/// Whether a 403 means "too many requests" (a temporary failure) rather than "this token may not": GitHub sends
/// `x-ratelimit-remaining: 0`, or says so in the message.
pub fn rate_limited(remaining_header: Option<&str>, message: &str) -> bool {
    remaining_header.is_some_and(|v| v.trim() == "0") || message.to_lowercase().contains("rate limit")
}

/// Whether a formatted GitHub error string reports a rate limit (403 rate limit or 429).
pub fn is_rate_limited(error: &str) -> bool {
    error.starts_with("GitHub rate limit reached")
}

/// Normalizes `"owner/name"`, `"github.com/owner/name[.git]"`, `"https://github.com/owner/name[.git]"`,
/// or `"git@github.com:owner/name[.git]"` into `"owner/name"`.
/// Rejects empty parts, `.`, `..`, query/fragment, non-GitHub hosts, or invalid characters.
pub fn parse_repo(repo: &str) -> Result<String, String> {
    let raw = repo.trim();
    if raw.is_empty() {
        return Err("GitHub repository is empty: expected owner/name".into());
    }
    if raw.contains('?') || raw.contains('#') {
        return Err(format!("invalid GitHub repository {raw:?}: query and fragment are not allowed"));
    }
    let (rest, strip_git) = if let Some(after) = raw.strip_prefix("git@") {
        let Some((host, path)) = after.split_once(':') else {
            return Err(format!("invalid GitHub repository {raw:?}: expected owner/name"));
        };
        if !host.eq_ignore_ascii_case("github.com") {
            return Err(format!("invalid GitHub repository {raw:?}: only github.com is supported"));
        }
        (path, true)
    } else if raw.contains("://") {
        let url = reqwest::Url::parse(raw).map_err(|_| format!("invalid GitHub repository {raw:?}: expected owner/name"))?;
        if url.scheme() != "https" {
            return Err(format!("invalid GitHub repository {raw:?}: only https://github.com URLs are supported"));
        }
        if !url.username().is_empty() || url.password().is_some() || url.port().is_some() {
            return Err(format!("invalid GitHub repository {raw:?}: unexpected credentials or port"));
        }
        if !url.host_str().is_some_and(|h| h.eq_ignore_ascii_case("github.com") || h.eq_ignore_ascii_case("www.github.com")) {
            return Err(format!("invalid GitHub repository {raw:?}: only github.com is supported"));
        }
        let path = url.path().strip_prefix('/').unwrap_or(url.path());
        let path = path.strip_suffix('/').unwrap_or(path);
        return validate_slug(raw, path, true);
    } else if raw.get(.."github.com/".len()).is_some_and(|p| p.eq_ignore_ascii_case("github.com/")) {
        (&raw["github.com/".len()..], true)
    } else if raw.contains(':') {
        return Err(format!("invalid GitHub repository {raw:?}: expected owner/name"));
    } else {
        (raw, false)
    };
    validate_slug(raw, rest, strip_git)
}

fn validate_slug(raw: &str, path: &str, strip_git: bool) -> Result<String, String> {
    let Some((owner, name)) = path.split_once('/') else {
        return Err(format!("invalid GitHub repository {raw:?}: expected owner/name"));
    };
    if name.contains('/') {
        return Err(format!("invalid GitHub repository {raw:?}: expected owner/name"));
    }
    let name = if strip_git { name.strip_suffix(".git").unwrap_or(name) } else { name };
    let valid = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    if !valid(owner) || !valid(name) {
        return Err(format!("invalid GitHub repository {raw:?}: expected owner/name"));
    }
    Ok(format!("{owner}/{name}"))
}

fn parse_issue(slug: &str, item: &Value) -> Option<Issue> {
    if !item["pull_request"].is_null() {
        return None;
    }
    let id = item["id"].as_u64()?;
    let number = item["number"].as_u64()?;
    let title = item["title"].as_str()?.to_owned();
    let url = item["html_url"].as_str()?.to_owned();
    let created_at = item["created_at"].as_str()?.to_owned();
    let labels = item["labels"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|l| l["name"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let body = item["body"].as_str().filter(|b| !b.is_empty()).map(str::to_owned);
    let author = item["user"]["login"].as_str().unwrap_or_default().to_owned();
    Some(Issue { id, number, repo: slug.to_owned(), title, body, url, author, labels, created_at })
}

fn map_repo_error(slug: &str, err: Error) -> String {
    match err {
        Error::Answered { status: 404, .. } => format!("GitHub repository {slug} was not found or this token cannot read it"),
        Error::Answered { status: 301 | 302, .. } => format!("GitHub repository {slug} moved: update the workflow's repository"),
        other => other.to_string(),
    }
}

/// Fetches a single issue by number and returns it only if it is still open, is not a pull request,
/// and still carries `label` (case-insensitive) when `label` is non-empty. A 301, 404, or 410 returns `Ok(None)`.
pub async fn issue_if_matching(token: &str, repo: &str, number: u64, label: &str) -> Result<Option<Issue>, String> {
    let slug = parse_repo(repo)?;
    let wanted_label = label.trim();
    let client = Client::new(token);
    let item = match client.get(&format!("/repos/{slug}/issues/{number}")).await {
        Ok(item) => item,
        Err(Error::Answered { status: 301 | 404 | 410, .. }) => return Ok(None),
        Err(err) => return Err(map_repo_error(&slug, err)),
    };
    if item["state"].as_str() != Some("open") {
        return Ok(None);
    }
    let Some(issue) = parse_issue(&slug, &item) else { return Ok(None) };
    if !wanted_label.is_empty() && !issue.labels.iter().any(|l| l.eq_ignore_ascii_case(wanted_label)) {
        return Ok(None);
    }
    Ok(Some(issue))
}

/// Open issues (PRs excluded) in `repo` (`owner/name`) matching `label` (case-insensitive; empty matches
/// any newly created issue) that were created after `since` (RFC 3339) or — when `label` is non-empty —
/// received `label` after `since`. `skip` lets callers omit already-handled issue numbers before any `/events` lookup.
pub async fn labeled_issues(
    token: &str,
    repo: &str,
    label: &str,
    since: &str,
    skip: &(dyn Fn(u64) -> bool + Sync),
) -> Result<IssueScan, String> {
    let slug = parse_repo(repo)?;
    let since_dt = DateTime::parse_from_rfc3339(since).map_err(|e| format!("invalid GitHub watermark {since:?}: {e}"))?;
    let wanted_label = label.trim();
    let client = Client::new(token);
    let map_err = |e: Error| map_repo_error(&slug, e);
    let mut matched = Vec::new();
    let mut seen = HashSet::new();
    let mut events_lookups = 0;
    let mut truncated = false;

    for page in 1..=ISSUES_PAGES {
        let mut params = vec![
            ("state", "open".to_owned()),
            ("sort", "updated".to_owned()),
            ("direction", "desc".to_owned()),
            ("per_page", "100".to_owned()),
            ("since", since.to_owned()),
            ("page", page.to_string()),
        ];
        if !wanted_label.is_empty() {
            params.push(("labels", wanted_label.to_owned()));
        }
        let url = reqwest::Url::parse_with_params(&format!("https://api.github.com/repos/{slug}/issues"), &params)
            .map_err(|e| format!("invalid GitHub issues URL: {e}"))?;
        let path = match url.query() {
            Some(q) => format!("{}?{q}", url.path()),
            None => url.path().to_owned(),
        };
        let raw = client.get(&path).await.map_err(&map_err)?;
        let raw_items = raw.as_array().ok_or_else(|| "GitHub sent a bad issues response".to_owned())?;
        let last = raw_items.len() < 100;

        for item in raw_items {
            let Some(issue) = parse_issue(&slug, item) else { continue };
            if !seen.insert(issue.number) {
                continue;
            }
            if !wanted_label.is_empty() && !issue.labels.iter().any(|l| l.eq_ignore_ascii_case(wanted_label)) {
                continue;
            }
            if skip(issue.number) {
                continue;
            }
            let Ok(created_dt) = DateTime::parse_from_rfc3339(&issue.created_at) else { continue };
            let include = if created_dt > since_dt {
                true
            } else if wanted_label.is_empty() {
                false
            } else if events_lookups < EVENTS_LOOKUPS_MAX {
                events_lookups += 1;
                labeled_after(&client, &slug, issue.number, wanted_label, since_dt).await.map_err(&map_err)?
            } else {
                truncated = true;
                false
            };
            if include {
                matched.push(issue);
            }
        }
        if last {
            break;
        }
        if page == ISSUES_PAGES {
            truncated = true;
        }
    }

    matched.sort_by(|a, b| {
        let ta = DateTime::parse_from_rfc3339(&a.created_at).ok();
        let tb = DateTime::parse_from_rfc3339(&b.created_at).ok();
        ta.cmp(&tb).then_with(|| a.number.cmp(&b.number))
    });
    Ok(IssueScan { issues: matched, truncated })
}

async fn labeled_after(client: &Client, slug: &str, number: u64, label: &str, since: DateTime<FixedOffset>) -> Result<bool, Error> {
    let path = format!("/repos/{slug}/issues/{number}/events?per_page=100");
    let (first, link) = client.get_with_link(&path).await?;
    if has_recent_label(&first, label, since) {
        return Ok(true);
    }
    if let Some(last_path) = link.as_deref().and_then(|header| last_events_path(&client.api, slug, number, header)) {
        let last = client.get(&last_path).await?;
        return Ok(has_recent_label(&last, label, since));
    }
    Ok(false)
}

fn has_recent_label(events: &Value, wanted_label: &str, since: DateTime<FixedOffset>) -> bool {
    events.as_array().is_some_and(|list| {
        list.iter().any(|ev| {
            ev["event"].as_str() == Some("labeled")
                && ev["label"]["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(wanted_label))
                && ev["created_at"].as_str().and_then(|ts| DateTime::parse_from_rfc3339(ts).ok()).is_some_and(|at| at > since)
        })
    })
}

fn last_events_path(api_base: &str, slug: &str, number: u64, link_header: &str) -> Option<String> {
    last_page_path(api_base, slug, &format!("/issues/{number}/events"), link_header)
}

fn last_page_path(api_base: &str, slug: &str, suffix: &str, link_header: &str) -> Option<String> {
    let base = reqwest::Url::parse(api_base).ok()?;
    let base_path = base.path().trim_end_matches('/');
    let expected_repos = format!("{base_path}/repos/{slug}{suffix}");
    for part in link_header.split(',') {
        let mut pieces = part.split(';');
        let target = pieces.next()?.trim();
        let is_last = pieces.any(|param| {
            let param = param.trim();
            param.eq_ignore_ascii_case("rel=\"last\"") || param.eq_ignore_ascii_case("rel=last")
        });
        if !is_last {
            continue;
        }
        let raw_url = target.strip_prefix('<')?.strip_suffix('>')?;
        let url = reqwest::Url::parse(raw_url).ok()?;
        if url.scheme() != base.scheme() || url.host() != base.host() || url.port_or_known_default() != base.port_or_known_default() {
            return None;
        }
        let path = url.path();
        let same_repo_path = path.eq_ignore_ascii_case(&expected_repos);
        let canonical_repo_path = path
            .strip_prefix(&format!("{base_path}/repositories/"))
            .and_then(|rest| rest.strip_suffix(suffix))
            .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        if !same_repo_path && !canonical_repo_path {
            return None;
        }
        let page = url.query_pairs().find(|(k, _)| k == "page").and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(1);
        if page <= 1 {
            return None;
        }
        let rel_path = path.strip_prefix(base_path).unwrap_or(path);
        return Some(match url.query() {
            Some(q) => format!("{rel_path}?{q}"),
            None => rel_path.to_owned(),
        });
    }
    None
}

fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((idx, _)) => text[..idx].to_owned(),
        None => text.to_owned(),
    }
}

fn parse_pr(slug: &str, item: &Value) -> Option<PullRequest> {
    let id = item["id"].as_u64()?;
    let number = item["number"].as_u64()?;
    let title = item["title"].as_str()?.to_owned();
    let url = item["html_url"].as_str()?.to_owned();
    let head_ref = item["head"]["ref"].as_str()?.to_owned();
    let head_sha = item["head"]["sha"].as_str().unwrap_or_default().to_owned();
    let head_repo = item["head"]["repo"]["full_name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let base_ref = item["base"]["ref"].as_str()?.to_owned();
    let created_at = item["created_at"].as_str()?.to_owned();
    let updated_at = item["updated_at"].as_str()?.to_owned();
    let merged_at = item["merged_at"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let body = item["body"].as_str().filter(|b| !b.is_empty()).map(str::to_owned);
    let author = item["user"]["login"].as_str().unwrap_or_default().to_owned();
    let draft = item["draft"].as_bool().unwrap_or(false);
    let labels = item["labels"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|l| l["name"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    Some(PullRequest {
        id,
        number,
        repo: slug.to_owned(),
        title,
        body,
        url,
        author,
        draft,
        head_ref,
        head_sha,
        head_repo,
        base_ref,
        labels,
        created_at,
        updated_at,
        merged_at,
    })
}

fn matches_pr(pr: &PullRequest, base: &str, label: &str, drafts: bool, forks: bool, check_drafts: bool) -> bool {
    if !forks && !pr.head_repo.as_deref().is_some_and(|h| h.eq_ignore_ascii_case(&pr.repo)) {
        return false;
    }
    if check_drafts && !drafts && pr.draft {
        return false;
    }
    let wanted_base = base.trim();
    if !wanted_base.is_empty() && pr.base_ref != wanted_base {
        return false;
    }
    let wanted_label = label.trim();
    if !wanted_label.is_empty() && !pr.labels.iter().any(|l| l.eq_ignore_ascii_case(wanted_label)) {
        return false;
    }
    true
}

fn recent_pr_open_event(events: &Value, drafts: bool, wanted_label: &str, since: DateTime<FixedOffset>) -> Option<String> {
    let list = events.as_array()?;
    let mut best: Option<(DateTime<FixedOffset>, String)> = None;
    for ev in list {
        let kind = ev["event"].as_str().unwrap_or_default();
        let matches = (!drafts && kind == "ready_for_review")
            || (!wanted_label.is_empty()
                && kind == "labeled"
                && ev["label"]["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(wanted_label)));
        if !matches {
            continue;
        }
        let Some(ts) = ev["created_at"].as_str() else { continue };
        let Ok(dt) = DateTime::parse_from_rfc3339(ts) else { continue };
        if dt > since && best.as_ref().is_none_or(|(prev, _)| dt > *prev) {
            best = Some((dt, ts.to_owned()));
        }
    }
    best.map(|(_, ts)| ts)
}

async fn pr_open_event_after(
    client: &Client,
    slug: &str,
    number: u64,
    drafts: bool,
    wanted_label: &str,
    since: DateTime<FixedOffset>,
) -> Result<Option<String>, Error> {
    let path = format!("/repos/{slug}/issues/{number}/events?per_page=100");
    let (first, link) = client.get_with_link(&path).await?;
    if let Some(ts) = recent_pr_open_event(&first, drafts, wanted_label, since) {
        return Ok(Some(ts));
    }
    if let Some(last_path) = link.as_deref().and_then(|header| last_events_path(&client.api, slug, number, header)) {
        let last = client.get(&last_path).await?;
        return Ok(recent_pr_open_event(&last, drafts, wanted_label, since));
    }
    Ok(None)
}

async fn evaluate_checks(client: &Client, slug: &str, sha: &str, cache: Option<&EtagCache>) -> Result<(CheckSummary, bool), Error> {
    let mut all_cached = true;
    let mut suites: Vec<Value> = Vec::new();
    for page in 1..=CHECK_SUITES_PAGES {
        let path = format!("/repos/{slug}/commits/{sha}/check-suites?per_page=100&page={page}");
        let (raw, _, not_modified) = client.get_cached(&path, cache).await?;
        all_cached &= not_modified;
        let Some(list) = raw["check_suites"].as_array() else {
            return Err(Error::Failed("GitHub sent a bad check-suites response".into()));
        };
        let last = list.len() < 100;
        suites.extend(list.iter().cloned());
        if last {
            break;
        }
    }

    let known_suites: HashSet<u64> = suites.iter().filter_map(|s| s["id"].as_u64().filter(|&id| id != 0)).collect();
    let superseded_cancelled_suites: HashSet<u64> = suites
        .iter()
        .filter_map(|s| {
            let id = s["id"].as_u64().filter(|&id| id != 0)?;
            if s["conclusion"].as_str() != Some("cancelled") {
                return None;
            }
            let app_id = s["app"]["id"].as_u64().unwrap_or(0);
            let superseded = suites.iter().any(|other| {
                other["app"]["id"].as_u64().unwrap_or(0) == app_id
                    && other["id"].as_u64().unwrap_or(0) > id
                    && other["conclusion"].as_str() != Some("cancelled")
            });
            superseded.then_some(id)
        })
        .collect();

    let mut latest_runs: HashMap<(u64, u64, String), (u64, Value)> = HashMap::new();
    for page in 1..=CHECK_RUNS_PAGES {
        let path = format!("/repos/{slug}/commits/{sha}/check-runs?filter=latest&per_page=100&page={page}");
        let (raw, _, not_modified) = client.get_cached(&path, cache).await?;
        all_cached &= not_modified;
        let Some(runs) = raw["check_runs"].as_array() else {
            return Err(Error::Failed("GitHub sent a bad check-runs response".into()));
        };
        let last = runs.len() < 100;
        for run in runs {
            let id = run["id"].as_u64().unwrap_or(0);
            let suite_id = run["check_suite"]["id"].as_u64().unwrap_or(0);
            let app_id = run["app"]["id"].as_u64().unwrap_or(0);
            let name = run["name"].as_str().unwrap_or_default().to_owned();
            let entry = latest_runs.entry((suite_id, app_id, name));
            match entry {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert((id, run.clone()));
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    if id >= slot.get().0 {
                        slot.insert((id, run.clone()));
                    }
                }
            }
        }
        if last {
            break;
        }
    }

    let mut passed = 0usize;
    let mut failed = Vec::new();
    let mut pending = 0usize;
    let mut stale = 0usize;
    let mut latest_dt: Option<(DateTime<FixedOffset>, String)> = None;
    let mut observe_ts = |ts: Option<&str>| {
        if let Some(ts) = ts.filter(|s| !s.is_empty()) {
            if let Ok(dt) = DateTime::parse_from_rfc3339(ts) {
                if latest_dt.as_ref().is_none_or(|(prev, _)| dt > *prev) {
                    latest_dt = Some((dt, ts.to_owned()));
                }
            }
        }
    };

    for suite in &suites {
        let suite_id = suite["id"].as_u64().unwrap_or(0);
        if suite_id != 0 && superseded_cancelled_suites.contains(&suite_id) {
            continue;
        }
        let status = suite["status"].as_str().unwrap_or_default();
        let conclusion = suite["conclusion"].as_str().filter(|s| !s.is_empty());
        if (!status.is_empty() && status != "completed") || conclusion == Some("action_required") {
            pending += 1;
        } else if status == "completed" && (suite["latest_check_runs_count"].as_u64().unwrap_or(0) > 0 || conclusion.is_some()) {
            observe_ts(suite["updated_at"].as_str());
        }
    }

    for ((suite_id, app_id, run_name), (_, run)) in &latest_runs {
        if *suite_id != 0 && superseded_cancelled_suites.contains(suite_id) {
            continue;
        }
        let status = run["status"].as_str().unwrap_or_default();
        let conclusion = run["conclusion"].as_str().unwrap_or_default();
        if status == "completed"
            && conclusion == "cancelled"
            && (*suite_id == 0 || !known_suites.contains(suite_id))
            && latest_runs.iter().any(|((other_suite, other_app, other_name), (_, other_run))| {
                *other_app == *app_id
                    && other_name == run_name
                    && *other_suite > *suite_id
                    && other_run["conclusion"].as_str() != Some("cancelled")
            })
        {
            continue;
        }
        let name = run["name"].as_str().unwrap_or("check").to_owned();
        observe_ts(run["completed_at"].as_str().filter(|s| !s.is_empty()).or_else(|| run["started_at"].as_str()));
        if status != "completed" || conclusion.is_empty() {
            pending += 1;
            continue;
        }
        match conclusion {
            "success" | "neutral" | "skipped" => passed += 1,
            "stale" => stale += 1,
            "failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure" => {
                let url = run["html_url"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                let summary = run["output"]["summary"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| run["output"]["title"].as_str().filter(|s| !s.is_empty()))
                    .map(|s| truncate_chars(s, CHECK_SUMMARY_MAX_CHARS));
                failed.push(FailedCheck { name, conclusion: conclusion.to_owned(), url, summary });
            }
            _ => pending += 1,
        }
    }

    let mut seen_contexts: HashSet<String> = HashSet::new();
    for page in 1..=STATUS_PAGES {
        let status_path = format!("/repos/{slug}/commits/{sha}/status?per_page=100&page={page}");
        let (status_raw, _, not_modified) = client.get_cached(&status_path, cache).await?;
        all_cached &= not_modified;
        let Some(statuses) = status_raw["statuses"].as_array() else {
            break;
        };
        let last = statuses.len() < 100;
        for item in statuses {
            let context = item["context"].as_str().filter(|s| !s.is_empty()).unwrap_or("status");
            if !seen_contexts.insert(context.to_owned()) {
                continue;
            }
            let state = item["state"].as_str().unwrap_or_default();
            observe_ts(item["updated_at"].as_str().filter(|s| !s.is_empty()).or_else(|| item["created_at"].as_str()));
            match state {
                "pending" => pending += 1,
                "success" => passed += 1,
                "failure" | "error" => {
                    let url = item["target_url"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                    let summary = item["description"].as_str().filter(|s| !s.is_empty()).map(|s| truncate_chars(s, CHECK_SUMMARY_MAX_CHARS));
                    failed.push(FailedCheck { name: context.to_owned(), conclusion: state.to_owned(), url, summary });
                }
                _ => pending += 1,
            }
        }
        if last {
            break;
        }
    }

    failed.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.conclusion.cmp(&b.conclusion)));
    let total = passed + failed.len() + pending + stale;
    let latest_at = latest_dt.map(|(_, ts)| ts).unwrap_or_default();
    Ok((CheckSummary { total, passed, failed, pending, stale, latest_at }, all_cached))
}

fn parse_review(item: &Value) -> Option<Review> {
    let id = item["id"].as_u64()?;
    let state = item["state"].as_str()?.to_owned();
    let submitted_at = item["submitted_at"].as_str()?.to_owned();
    let author = item["user"]["login"].as_str().unwrap_or_default().to_owned();
    let body = item["body"].as_str().filter(|b| !b.is_empty()).map(str::to_owned);
    let url = item["html_url"].as_str().unwrap_or_default().to_owned();
    Some(Review { id, author, state, body, url, submitted_at, comments: vec![] })
}

async fn fetch_review_comments(client: &Client, slug: &str, number: u64, review_id: u64) -> Result<Vec<ReviewComment>, Error> {
    let path = format!("/repos/{slug}/pulls/{number}/reviews/{review_id}/comments?per_page=100");
    let raw = client.get(&path).await?;
    let Some(items) = raw.as_array() else { return Ok(vec![]) };
    Ok(items
        .iter()
        .take(REVIEW_COMMENTS_MAX)
        .filter_map(|item| {
            let path = item["path"].as_str()?.to_owned();
            let body = item["body"].as_str().filter(|b| !b.is_empty())?;
            let line = item["line"].as_u64().or_else(|| item["original_line"].as_u64());
            Some(ReviewComment { path, line, body: truncate_chars(body, REVIEW_COMMENT_MAX_CHARS) })
        })
        .collect())
}

async fn fetch_pr_by_number(client: &Client, slug: &str, number: u64) -> Result<Option<(PullRequest, String)>, Error> {
    let item = match client.get(&format!("/repos/{slug}/pulls/{number}")).await {
        Ok(item) => item,
        Err(Error::Answered { status: 404 | 410, .. }) => return Ok(None),
        Err(err) => return Err(err),
    };
    let state = item["state"].as_str().unwrap_or_default().to_owned();
    Ok(parse_pr(slug, &item).map(|pr| (pr, state)))
}

/// Polls pull requests in `query.repo` for `query.event`, applying `base`, `label`, `drafts`, `forks`,
/// and `since` filters, honoring `skip` before detail lookups, retrying released keys in `retry_keys`,
/// using `cache` for conditional GETs on CI-poll endpoints, and rotating across open PRs with `cursor`.
pub async fn poll_prs(
    token: &str,
    query: &PrQuery<'_>,
    skip: &(dyn Fn(&str) -> bool + Sync),
    retry_keys: &[String],
    cache: Option<&EtagCache>,
    cursor: Option<&mut usize>,
) -> Result<PrScan, String> {
    let slug = parse_repo(query.repo)?;
    let since_dt = DateTime::parse_from_rfc3339(query.since).map_err(|e| format!("invalid GitHub watermark {:?}: {e}", query.since))?;
    let wanted_label = query.label.trim();
    let client = Client::new(token);
    let map_err = |e: Error| map_repo_error(&slug, e);
    let key_prefix = format!("{PR_KEY_PREFIX}{}#", slug.to_ascii_lowercase());
    let retry_set: HashSet<&str> = retry_keys.iter().map(String::as_str).collect();
    let mut matched = Vec::new();
    let mut truncated = false;

    match query.event {
        PrEvent::Opened => {
            let mut seen_numbers = HashSet::new();
            let mut matched_numbers = HashSet::new();
            let mut events_lookups = 0usize;
            'pages: for page in 1..=PR_PAGES {
                let path = format!("/repos/{slug}/pulls?state=open&sort=updated&direction=desc&per_page=100&page={page}");
                let raw = client.get(&path).await.map_err(&map_err)?;
                let items = raw.as_array().ok_or_else(|| "GitHub sent a bad pull requests response".to_owned())?;
                let last = items.len() < 100;
                for item in items {
                    let Some(pr) = parse_pr(&slug, item) else { continue };
                    let Ok(updated_dt) = DateTime::parse_from_rfc3339(&pr.updated_at) else { continue };
                    if updated_dt <= since_dt {
                        break 'pages;
                    }
                    if !seen_numbers.insert(pr.number) || !matches_pr(&pr, query.base, query.label, query.drafts, query.forks, true) {
                        continue;
                    }
                    let key = pr_match_key(&slug, pr.number, PrEvent::Opened, &pr.head_sha, None);
                    if skip(&key) {
                        continue;
                    }
                    let Ok(created_dt) = DateTime::parse_from_rfc3339(&pr.created_at) else { continue };
                    let matched_at = if created_dt > since_dt {
                        Some(pr.created_at.clone())
                    } else if !query.drafts || !wanted_label.is_empty() {
                        if events_lookups < EVENTS_LOOKUPS_MAX {
                            events_lookups += 1;
                            pr_open_event_after(&client, &slug, pr.number, query.drafts, wanted_label, since_dt).await.map_err(&map_err)?
                        } else {
                            truncated = true;
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(matched_at) = matched_at {
                        matched_numbers.insert(pr.number);
                        matched.push(PrMatch { event: PrEvent::Opened, pr, checks: None, review: None, matched_at });
                    }
                }
                if last {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                }
            }
            for rk in retry_keys {
                let Some(rest) = rk.strip_prefix(&key_prefix) else { continue };
                let Some(num_str) = rest.strip_suffix(":opened") else { continue };
                let Ok(number) = num_str.parse::<u64>() else { continue };
                if matched_numbers.contains(&number) || skip(rk) {
                    continue;
                }
                if let Some((pr, state)) = fetch_pr_by_number(&client, &slug, number).await.map_err(&map_err)? {
                    if state == "open" && matches_pr(&pr, query.base, query.label, query.drafts, query.forks, true) {
                        matched_numbers.insert(pr.number);
                        let matched_at = pr.created_at.clone();
                        matched.push(PrMatch { event: PrEvent::Opened, pr, checks: None, review: None, matched_at });
                    }
                }
            }
        }
        PrEvent::ChecksPassed | PrEvent::ChecksFailed => {
            let mut seen_numbers = HashSet::new();
            let mut candidates = Vec::new();
            for page in 1..=PR_PAGES {
                let path = format!("/repos/{slug}/pulls?state=open&sort=updated&direction=desc&per_page=100&page={page}");
                let (raw, _, _) = client.get_cached(&path, cache).await.map_err(&map_err)?;
                let items = raw.as_array().ok_or_else(|| "GitHub sent a bad pull requests response".to_owned())?;
                let last = items.len() < 100;
                for item in items {
                    let Some(pr) = parse_pr(&slug, item) else { continue };
                    if !seen_numbers.insert(pr.number)
                        || !matches_pr(&pr, query.base, query.label, query.drafts, query.forks, true)
                        || pr.head_sha.is_empty()
                    {
                        continue;
                    }
                    let key = pr_match_key(&slug, pr.number, query.event, &pr.head_sha, None);
                    if skip(&key) {
                        continue;
                    }
                    candidates.push((pr, key));
                }
                if last {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                }
            }
            let total_candidates = candidates.len();
            if total_candidates > 0 {
                let start = cursor.as_deref().copied().unwrap_or(0) % total_candidates;
                let mut detail_lookups = 0usize;
                let mut visited = 0usize;
                for offset in 0..total_candidates {
                    if detail_lookups >= PR_DETAIL_LOOKUPS_MAX {
                        truncated = true;
                        break;
                    }
                    let idx = (start + offset) % total_candidates;
                    visited += 1;
                    let (pr, key) = &candidates[idx];
                    let (summary, all_cached) = evaluate_checks(&client, &slug, &pr.head_sha, cache).await.map_err(&map_err)?;
                    if !all_cached {
                        detail_lookups += 1;
                    }
                    if summary.total == 0 || summary.pending > 0 {
                        continue;
                    }
                    let is_retry = retry_set.contains(key.as_str());
                    let after_since = DateTime::parse_from_rfc3339(&summary.latest_at).is_ok_and(|dt| dt > since_dt);
                    let ok = match query.event {
                        PrEvent::ChecksPassed => summary.failed.is_empty() && summary.stale == 0 && (after_since || is_retry),
                        PrEvent::ChecksFailed => !summary.failed.is_empty() && (after_since || is_retry),
                        _ => false,
                    };
                    if ok {
                        let matched_at = if summary.latest_at.is_empty() { pr.updated_at.clone() } else { summary.latest_at.clone() };
                        matched.push(PrMatch { event: query.event, pr: pr.clone(), checks: Some(summary), review: None, matched_at });
                    }
                }
                if let Some(cur) = cursor {
                    *cur = (start + visited) % total_candidates;
                }
            } else if let Some(cur) = cursor {
                *cur = 0;
            }
        }
        PrEvent::ChangesRequested | PrEvent::Approved => {
            let target_state = if query.event == PrEvent::ChangesRequested { "CHANGES_REQUESTED" } else { "APPROVED" };
            let mut seen_numbers = HashSet::new();
            let mut seen_keys = HashSet::new();
            let mut detail_lookups = 0usize;
            'pages: for page in 1..=PR_PAGES {
                let path = format!("/repos/{slug}/pulls?state=open&sort=updated&direction=desc&per_page=100&page={page}");
                let raw = client.get(&path).await.map_err(&map_err)?;
                let items = raw.as_array().ok_or_else(|| "GitHub sent a bad pull requests response".to_owned())?;
                let last = items.len() < 100;
                for item in items {
                    let Some(pr) = parse_pr(&slug, item) else { continue };
                    let Ok(updated_dt) = DateTime::parse_from_rfc3339(&pr.updated_at) else { continue };
                    if updated_dt <= since_dt {
                        break 'pages;
                    }
                    if !seen_numbers.insert(pr.number) || !matches_pr(&pr, query.base, query.label, query.drafts, query.forks, true) {
                        continue;
                    }
                    if detail_lookups >= PR_DETAIL_LOOKUPS_MAX {
                        truncated = true;
                        break 'pages;
                    }
                    detail_lookups += 1;
                    let reviews_path = format!("/repos/{slug}/pulls/{}/reviews?per_page=100", pr.number);
                    let (first, link) = client.get_with_link(&reviews_path).await.map_err(&map_err)?;
                    let mut review_items = first.as_array().cloned().unwrap_or_default();
                    if let Some(last_path) = link.as_deref().and_then(|header| last_page_path(&client.api, &slug, &format!("/pulls/{}/reviews", pr.number), header)) {
                        let tail = client.get(&last_path).await.map_err(&map_err)?;
                        if let Some(more) = tail.as_array() {
                            review_items.extend(more.iter().cloned());
                        }
                    }
                    let mut seen_reviews = HashSet::new();
                    for raw_review in review_items {
                        let Some(mut review) = parse_review(&raw_review) else { continue };
                        if !seen_reviews.insert(review.id) || review.state != target_state {
                            continue;
                        }
                        let Ok(sub_dt) = DateTime::parse_from_rfc3339(&review.submitted_at) else { continue };
                        if sub_dt <= since_dt {
                            continue;
                        }
                        let key = pr_match_key(&slug, pr.number, query.event, &pr.head_sha, Some(review.id));
                        if skip(&key) || !seen_keys.insert(key) {
                            continue;
                        }
                        review.comments = fetch_review_comments(&client, &slug, pr.number, review.id).await.map_err(&map_err)?;
                        let matched_at = review.submitted_at.clone();
                        matched.push(PrMatch { event: query.event, pr: pr.clone(), checks: None, review: Some(review), matched_at });
                    }
                }
                if last {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                }
            }
            for rk in retry_keys {
                let Some(rest) = rk.strip_prefix(&key_prefix) else { continue };
                let Some((num_str, rev_str)) = rest.split_once(":review:") else { continue };
                let (Ok(number), Ok(review_id)) = (num_str.parse::<u64>(), rev_str.parse::<u64>()) else { continue };
                if seen_keys.contains(rk.as_str()) || skip(rk) {
                    continue;
                }
                let Some((pr, state)) = fetch_pr_by_number(&client, &slug, number).await.map_err(&map_err)? else { continue };
                if state != "open" || !matches_pr(&pr, query.base, query.label, query.drafts, query.forks, true) {
                    continue;
                }
                let raw_review = match client.get(&format!("/repos/{slug}/pulls/{number}/reviews/{review_id}")).await {
                    Ok(v) => v,
                    Err(Error::Answered { status: 404 | 410, .. }) => continue,
                    Err(err) => return Err(map_err(err)),
                };
                let Some(mut review) = parse_review(&raw_review) else { continue };
                if review.state != target_state {
                    continue;
                }
                review.comments = fetch_review_comments(&client, &slug, number, review.id).await.map_err(&map_err)?;
                seen_keys.insert(rk.clone());
                let matched_at = review.submitted_at.clone();
                matched.push(PrMatch { event: query.event, pr, checks: None, review: Some(review), matched_at });
            }
        }
        PrEvent::Merged => {
            let mut seen_numbers = HashSet::new();
            let mut matched_numbers = HashSet::new();
            'pages: for page in 1..=PR_PAGES {
                let path = format!("/repos/{slug}/pulls?state=closed&sort=updated&direction=desc&per_page=100&page={page}");
                let raw = client.get(&path).await.map_err(&map_err)?;
                let items = raw.as_array().ok_or_else(|| "GitHub sent a bad pull requests response".to_owned())?;
                let last = items.len() < 100;
                for item in items {
                    let Some(pr) = parse_pr(&slug, item) else { continue };
                    let Ok(updated_dt) = DateTime::parse_from_rfc3339(&pr.updated_at) else { continue };
                    if updated_dt <= since_dt {
                        break 'pages;
                    }
                    if !seen_numbers.insert(pr.number) {
                        continue;
                    }
                    let Some(merged_at) = pr.merged_at.clone() else { continue };
                    let Ok(merged_dt) = DateTime::parse_from_rfc3339(&merged_at) else { continue };
                    if merged_dt <= since_dt || !matches_pr(&pr, query.base, query.label, query.drafts, query.forks, false) {
                        continue;
                    }
                    let key = pr_match_key(&slug, pr.number, PrEvent::Merged, "", None);
                    if skip(&key) {
                        continue;
                    }
                    matched_numbers.insert(pr.number);
                    matched.push(PrMatch { event: PrEvent::Merged, pr, checks: None, review: None, matched_at: merged_at });
                }
                if last {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                }
            }
            for rk in retry_keys {
                let Some(rest) = rk.strip_prefix(&key_prefix) else { continue };
                let Some(num_str) = rest.strip_suffix(":merged") else { continue };
                let Ok(number) = num_str.parse::<u64>() else { continue };
                if matched_numbers.contains(&number) || skip(rk) {
                    continue;
                }
                if let Some((pr, _)) = fetch_pr_by_number(&client, &slug, number).await.map_err(&map_err)? {
                    if let Some(merged_at) = pr.merged_at.clone() {
                        if matches_pr(&pr, query.base, query.label, query.drafts, query.forks, false) {
                            matched_numbers.insert(pr.number);
                            matched.push(PrMatch { event: PrEvent::Merged, pr, checks: None, review: None, matched_at: merged_at });
                        }
                    }
                }
            }
        }
    }

    matched.sort_by(|a, b| {
        let ta = DateTime::parse_from_rfc3339(&a.matched_at).ok();
        let tb = DateTime::parse_from_rfc3339(&b.matched_at).ok();
        ta.cmp(&tb)
            .then_with(|| a.pr.number.cmp(&b.pr.number))
            .then_with(|| a.review.as_ref().map(|r| r.id).cmp(&b.review.as_ref().map(|r| r.id)))
    });
    Ok(PrScan { matches: matched, truncated })
}

async fn get(token: &str, path: &str) -> Result<Value, String> {
    Ok(Client::new(token).get(path).await?)
}

pub async fn account(token: &str) -> Result<Account, String> {
    let user = get(token, "/user").await?;
    let field = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    Ok(Account { login: field(&user["login"]), name: field(&user["name"]) })
}

/// The repositories the token can reach, most recently pushed first.
pub async fn repos(token: &str) -> Result<Vec<Repo>, String> {
    let mut repos = vec![];
    for page in 1.. {
        let found = get(token, &format!("/user/repos?per_page=100&sort=pushed&affiliation=owner,collaborator,organization_member&page={page}")).await?;
        let found: Vec<Value> = found.as_array().cloned().unwrap_or_default();
        let last = found.len() < 100;
        repos.extend(found.into_iter().filter_map(|r| {
            Some(Repo {
                full_name: r["full_name"].as_str()?.to_owned(),
                clone_url: r["clone_url"].as_str()?.to_owned(),
                private: r["private"].as_bool().unwrap_or_default(),
                description: r["description"].as_str().unwrap_or_default().to_owned(),
            })
        }));
        if last || repos.len() >= REPOS_LIMIT {
            break;
        }
    }
    repos.truncate(REPOS_LIMIT);
    Ok(repos)
}

/// The git config that sends `token` to github.com over https, as actions/checkout sets it.
pub fn auth_config(token: &str) -> (&'static str, String) {
    let basic = base64::engine::general_purpose::STANDARD.encode(format!("x-access-token:{token}"));
    ("http.https://github.com/.extraheader", format!("AUTHORIZATION: basic {basic}"))
}

/// Whether `repo` lives on GitHub, so the account's token may go with it.
pub fn hosts(repo: &str) -> bool {
    clone_url(repo).contains("github.com")
}

/// `owner/name` as a clone URL; any other text is taken as a URL already.
pub fn clone_url(repo: &str) -> String {
    let repo = repo.trim();
    let shorthand = repo.split('/').count() == 2
        && !repo.contains(':')
        && repo.split('/').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)));
    if shorthand {
        format!("https://github.com/{repo}.git")
    } else {
        repo.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shorthand_names_a_github_repository_and_urls_stay_as_they_are() {
        assert_eq!(clone_url(" acme/app "), "https://github.com/acme/app.git");
        assert_eq!(clone_url("git@github.com:acme/app.git"), "git@github.com:acme/app.git");
        assert_eq!(clone_url("https://gitlab.com/acme/app.git"), "https://gitlab.com/acme/app.git");
        assert_eq!(clone_url("acme/app/extra"), "acme/app/extra");
    }

    #[test]
    fn a_403_is_a_rate_limit_by_its_header_or_its_message() {
        assert!(rate_limited(Some("0"), "Forbidden"));
        assert!(rate_limited(Some(" 0 "), ""));
        assert!(rate_limited(None, "API rate limit exceeded for 203.0.113.9."));
        assert!(rate_limited(None, "You have exceeded a secondary Rate Limit"));
        assert!(!rate_limited(Some("4999"), "Resource not accessible by personal access token"));
        assert!(!rate_limited(None, "Forbidden"));
    }

    #[test]
    fn the_token_goes_in_a_basic_header_for_github_only() {
        assert_eq!(
            auth_config("ghp_1"),
            ("http.https://github.com/.extraheader", format!("AUTHORIZATION: basic {}", base64::engine::general_purpose::STANDARD.encode("x-access-token:ghp_1")))
        );
    }

    #[test]
    fn parse_repo_normalizes_valid_forms_and_rejects_invalid_or_injected_ones() {
        for (input, want) in [
            ("acme/app", "acme/app"),
            ("  Acme/My.App-1_2  ", "Acme/My.App-1_2"),
            ("github.com/acme/app", "acme/app"),
            ("github.com/acme/app.git", "acme/app"),
            ("GITHUB.COM/acme/app.git", "acme/app"),
            ("https://github.com/acme/app", "acme/app"),
            ("https://github.com/acme/app/", "acme/app"),
            ("https://github.com/acme/app.git", "acme/app"),
            ("https://www.github.com/acme/app.git", "acme/app"),
            ("git@github.com:acme/app", "acme/app"),
            ("git@github.com:acme/app.git", "acme/app"),
        ] {
            assert_eq!(parse_repo(input).as_deref(), Ok(want), "{input:?}");
        }
        for bad in [
            "",
            "   ",
            "onlyowner",
            "owner/",
            "/repo",
            "../evil",
            "owner/..",
            "./repo",
            "owner/.",
            "owner/repo?foo=1",
            "owner/repo#frag",
            "https://github.com/owner/repo?foo=1",
            "https://github.com/owner/repo#frag",
            "https://gitlab.com/a/b",
            "git@gitlab.com:a/b.git",
            "http://github.com/a/b",
            "https://user:pass@github.com/a/b",
            "https://github.com:8443/a/b",
            "https://github.com/a/b/issues/1",
            "https://github.com/owner/.git",
            "https://github.com/owner/..git",
            "a/b/c",
            "owner/re po",
            "owner/repo%2fother",
        ] {
            assert!(parse_repo(bad).is_err(), "should reject {bad:?}");
        }
    }

    struct MockResponse {
        status: u16,
        headers: Vec<(String, String)>,
        body: Value,
    }

    impl MockResponse {
        fn ok(body: Value) -> Self {
            Self { status: 200, headers: vec![], body }
        }
        fn with_header(mut self, k: &str, v: &str) -> Self {
            self.headers.push((k.into(), v.into()));
            self
        }
        fn err(status: u16, message: &str) -> Self {
            Self { status, headers: vec![], body: serde_json::json!({ "message": message }) }
        }
    }

    fn spawn_mock_github<F>(handler: F) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>)
    where
        F: Fn(&str, &str) -> MockResponse + Send + Sync + 'static,
    {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen_bg = seen.clone();
        let addr_bg = addr.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 8192];
                let Ok(n) = std::io::Read::read(&mut stream, &mut buf) else { continue };
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or_default();
                let target = first_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                seen_bg.lock().unwrap().push(target.clone());
                let resp = handler(&target, &addr_bg);
                let body = resp.body.to_string();
                let mut extra = String::new();
                for (k, v) in resp.headers {
                    extra.push_str(&format!("{k}: {v}\r\n"));
                }
                let head = format!(
                    "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    resp.status,
                    body.len()
                );
                let _ = std::io::Write::write_all(&mut stream, head.as_bytes());
                let _ = std::io::Write::write_all(&mut stream, body.as_bytes());
            }
        });
        (addr, seen)
    }

    fn gh_issue_json(number: u64, title: &str, created_at: &str, labels: &[&str], is_pr: bool) -> Value {
        let mut v = serde_json::json!({
            "id": 1000 + number,
            "number": number,
            "title": title,
            "body": format!("Body of #{number}"),
            "html_url": format!("https://github.com/acme/app/issues/{number}"),
            "user": { "login": "alice" },
            "labels": labels.iter().map(|l| serde_json::json!({ "name": l })).collect::<Vec<_>>(),
            "created_at": created_at,
        });
        if is_pr {
            v["pull_request"] = serde_json::json!({ "url": "https://api.github.com/repos/acme/app/pulls/1" });
        }
        v
    }

    fn run_async<T>(fut: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(fut)
    }

    #[test]
    fn labeled_issues_handles_new_issues_prs_pagination_events_link_last_skip_and_encoding() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(move |target, base| {
            if target.starts_with("/repos/acme/app/issues?") && target.contains("&page=1") {
                let mut page1 = Vec::new();
                // 95 PRs + 5 real issues = 100 raw items so pagination MUST continue to page 2.
                for i in 1..=95 {
                    page1.push(gh_issue_json(500 + i, "PR", "2026-10-19T10:05:00Z", &["needs triage"], true));
                }
                // #10: new issue created after since -> fast path, 0 /events calls.
                page1.push(gh_issue_json(10, "Fresh issue", "2026-10-19T10:05:00Z", &["Needs Triage"], false));
                // #11: old issue labeled after since, found on /events page 3 via Link rel="last".
                page1.push(gh_issue_json(11, "Old newly labeled", "2026-10-01T09:00:00Z", &["needs triage"], false));
                // #12: old issue labeled BEFORE since (only commented later) -> excluded.
                page1.push(gh_issue_json(12, "Old already labeled", "2026-10-01T08:00:00Z", &["needs triage"], false));
                // #13: old issue already handled (`skip(13) == true`) -> 0 /events calls.
                page1.push(gh_issue_json(13, "Already handled", "2026-10-01T07:00:00Z", &["needs triage"], false));
                // #14: missing label defensively filtered out.
                page1.push(gh_issue_json(14, "Wrong label", "2026-10-19T10:06:00Z", &["other"], false));
                MockResponse::ok(Value::Array(page1))
            } else if target.starts_with("/repos/acme/app/issues?") && target.contains("&page=2") {
                // #9: created earlier than #10, must appear before #10 in oldest-first output.
                MockResponse::ok(Value::Array(vec![gh_issue_json(9, "Earlier fresh", "2026-10-19T10:01:00Z", &["needs triage"], false)]))
            } else if target == "/repos/acme/app/issues/11/events?per_page=100" {
                let link = format!("<{base}/repos/acme/app/issues/11/events?per_page=100&page=2>; rel=\"next\", <{base}/repos/acme/app/issues/11/events?per_page=100&page=3>; rel=\"last\"");
                MockResponse::ok(serde_json::json!([
                    { "event": "labeled", "label": { "name": "unrelated" }, "created_at": "2026-10-01T09:05:00Z" }
                ]))
                .with_header("Link", &link)
            } else if target == "/repos/acme/app/issues/11/events?per_page=100&page=3" {
                MockResponse::ok(serde_json::json!([
                    { "event": "labeled", "label": { "name": "NEEDS TRIAGE" }, "created_at": "2026-10-19T10:02:00Z" }
                ]))
            } else if target == "/repos/acme/app/issues/12/events?per_page=100" {
                // Foreign-host Link header must be ignored.
                MockResponse::ok(serde_json::json!([
                    { "event": "labeled", "label": { "name": "needs triage" }, "created_at": "2026-10-01T08:05:00Z" }
                ]))
                .with_header("Link", "<https://evil.example/repos/acme/app/issues/12/events?per_page=100&page=2>; rel=\"last\"")
            } else {
                MockResponse::err(500, &format!("unexpected target {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let scan = run_async(labeled_issues("ghp_test", "https://github.com/acme/app.git", "needs triage", since, &|n| n == 13)).unwrap();
        assert!(!scan.truncated);
        let found = scan.issues;
        let numbers: Vec<u64> = found.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![11, 9, 10], "oldest created_at first; PRs, wrong-label, old-commented, and skipped excluded");
        assert_eq!(found[0].repo, "acme/app");
        assert_eq!(found[0].author, "alice");

        let requests = seen.lock().unwrap().clone();
        assert!(
            requests[0].contains("labels=needs+triage") || requests[0].contains("labels=needs%20triage"),
            "label with space must be URL-encoded: {}",
            requests[0]
        );
        assert!(requests.iter().any(|r| r.contains("page=2")), "must paginate past 100 raw items even when 95 are PRs");
        assert!(!requests.iter().any(|r| r.contains("/issues/10/events")), "fresh issue skips /events");
        assert!(!requests.iter().any(|r| r.contains("/issues/13/events")), "skipped issue never calls /events");
        assert!(requests.iter().any(|r| r.ends_with("/issues/11/events?per_page=100&page=3")), "follows rel=last");
    }

    #[test]
    fn labeled_issues_with_empty_label_matches_new_issues_only_and_makes_no_events_calls() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(|target, _| {
            if target.starts_with("/repos/acme/app/issues?") {
                assert!(!target.contains("labels="), "empty label omits labels param: {target}");
                MockResponse::ok(Value::Array(vec![
                    gh_issue_json(20, "New without labels", "2026-10-19T10:03:00Z", &[], false),
                    gh_issue_json(21, "Old commented issue", "2026-10-10T10:00:00Z", &["bug"], false),
                ]))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let scan = run_async(labeled_issues("ghp_test", "acme/app", "", since, &|_| false)).unwrap();
        assert!(!scan.truncated);
        assert_eq!(scan.issues.iter().map(|i| i.number).collect::<Vec<_>>(), vec![20]);
        assert!(seen.lock().unwrap().iter().all(|r| !r.contains("/events")));
    }

    #[test]
    fn labeled_issues_maps_http_errors_and_detects_rate_limits() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, _| {
            if target.contains("/repos/acme/missing/") {
                MockResponse::err(404, "Not Found")
            } else if target.contains("/repos/acme/moved/") {
                MockResponse::err(301, "Moved Permanently")
            } else if target.contains("/repos/acme/rl403/") {
                MockResponse::err(403, "API rate limit exceeded").with_header("x-ratelimit-remaining", "0")
            } else if target.contains("/repos/acme/rl429/") {
                MockResponse::err(429, "Too Many Requests")
            } else if target.contains("/repos/acme/unauth/") {
                MockResponse::err(401, "Bad credentials")
            } else {
                MockResponse::err(403, "Resource not accessible by personal access token")
            }
        });
        let _guard = TestApiGuard::set(addr);

        let e404 = run_async(labeled_issues("t", "acme/missing", "", since, &|_| false)).unwrap_err();
        assert_eq!(e404, "GitHub repository acme/missing was not found or this token cannot read it");
        assert!(!is_rate_limited(&e404));

        let e301 = run_async(labeled_issues("t", "acme/moved", "", since, &|_| false)).unwrap_err();
        assert_eq!(e301, "GitHub repository acme/moved moved: update the workflow's repository");
        assert!(!is_rate_limited(&e301));

        let e403_rl = run_async(labeled_issues("t", "acme/rl403", "", since, &|_| false)).unwrap_err();
        assert!(is_rate_limited(&e403_rl), "{e403_rl}");

        let e429 = run_async(labeled_issues("t", "acme/rl429", "", since, &|_| false)).unwrap_err();
        assert_eq!(e429, "GitHub rate limit reached, try again later: Too Many Requests");
        assert!(is_rate_limited(&e429), "{e429}");
        assert!(!is_rate_limited("GitHub answered 429 Too Many Requests: Too Many Requests"));

        let e401 = run_async(labeled_issues("t", "acme/unauth", "", since, &|_| false)).unwrap_err();
        assert!(!is_rate_limited(&e401), "{e401}");

        let e403_perm = run_async(labeled_issues("t", "acme/forbidden", "", since, &|_| false)).unwrap_err();
        assert!(!is_rate_limited(&e403_perm), "{e403_perm}");
    }

    fn spawn_mock_github_req<F>(handler: F) -> (String, std::sync::Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>)
    where
        F: Fn(&str, Option<&str>, &str) -> MockResponse + Send + Sync + 'static,
    {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Option<String>)>::new()));
        let seen_bg = seen.clone();
        let addr_bg = addr.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buf = [0u8; 8192];
                let Ok(n) = std::io::Read::read(&mut stream, &mut buf) else { continue };
                let req = String::from_utf8_lossy(&buf[..n]);
                let mut lines = req.lines();
                let first_line = lines.next().unwrap_or_default();
                let target = first_line.split_whitespace().nth(1).unwrap_or_default().to_owned();
                let if_none_match = lines
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("if-none-match").then(|| v.trim().to_owned())
                    });
                seen_bg.lock().unwrap().push((target.clone(), if_none_match.clone()));
                let resp = handler(&target, if_none_match.as_deref(), &addr_bg);
                let mut extra = String::new();
                for (k, v) in resp.headers {
                    extra.push_str(&format!("{k}: {v}\r\n"));
                }
                if resp.status == 304 {
                    let head = format!("HTTP/1.1 304 Not Modified\r\n{extra}Connection: close\r\n\r\n");
                    let _ = std::io::Write::write_all(&mut stream, head.as_bytes());
                } else {
                    let body = resp.body.to_string();
                    let head = format!(
                        "HTTP/1.1 {} OK\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                        resp.status,
                        body.len()
                    );
                    let _ = std::io::Write::write_all(&mut stream, head.as_bytes());
                    let _ = std::io::Write::write_all(&mut stream, body.as_bytes());
                }
            }
        });
        (addr, seen)
    }

    fn gh_pr_json(
        number: u64,
        title: &str,
        state: &str,
        draft: bool,
        head_ref: &str,
        head_sha: &str,
        base_ref: &str,
        labels: &[&str],
        created_at: &str,
        updated_at: &str,
        merged_at: Option<&str>,
    ) -> Value {
        serde_json::json!({
            "id": 5000 + number,
            "number": number,
            "state": state,
            "title": title,
            "body": format!("PR body #{number}"),
            "html_url": format!("https://github.com/acme/app/pull/{number}"),
            "user": { "login": "alice" },
            "draft": draft,
            "head": { "ref": head_ref, "sha": head_sha, "repo": { "full_name": "acme/app" } },
            "base": { "ref": base_ref },
            "labels": labels.iter().map(|l| serde_json::json!({ "name": l })).collect::<Vec<_>>(),
            "created_at": created_at,
            "updated_at": updated_at,
            "merged_at": merged_at,
        })
    }

    #[test]
    fn issue_if_matching_filters_closed_prs_301_404_410_and_missing_labels() {
        let (addr, _) = spawn_mock_github(|target, _| match target {
            "/repos/acme/app/issues/1" => {
                let mut v = gh_issue_json(1, "Open bug", "2026-10-01T10:00:00Z", &["Bug"], false);
                v["state"] = serde_json::json!("open");
                MockResponse::ok(v)
            }
            "/repos/acme/app/issues/2" => {
                let mut v = gh_issue_json(2, "Closed bug", "2026-10-01T10:00:00Z", &["bug"], false);
                v["state"] = serde_json::json!("closed");
                MockResponse::ok(v)
            }
            "/repos/acme/app/issues/3" => {
                let mut v = gh_issue_json(3, "Actually PR", "2026-10-01T10:00:00Z", &["bug"], true);
                v["state"] = serde_json::json!("open");
                MockResponse::ok(v)
            }
            "/repos/acme/app/issues/4" => MockResponse::err(404, "Not Found"),
            "/repos/acme/app/issues/5" => MockResponse::err(301, "Moved Permanently"),
            "/repos/acme/app/issues/6" => MockResponse::err(410, "Gone"),
            _ => MockResponse::err(500, "unexpected"),
        });
        let _guard = TestApiGuard::set(addr);

        assert_eq!(run_async(issue_if_matching("t", "acme/app", 1, "bug")).unwrap().unwrap().number, 1);
        assert!(run_async(issue_if_matching("t", "acme/app", 1, "other")).unwrap().is_none());
        assert!(run_async(issue_if_matching("t", "acme/app", 2, "bug")).unwrap().is_none());
        assert!(run_async(issue_if_matching("t", "acme/app", 3, "bug")).unwrap().is_none());
        assert!(run_async(issue_if_matching("t", "acme/app", 4, "bug")).unwrap().is_none());
        assert!(run_async(issue_if_matching("t", "acme/app", 5, "bug")).unwrap().is_none());
        assert!(run_async(issue_if_matching("t", "acme/app", 6, "bug")).unwrap().is_none());
    }

    #[test]
    fn poll_prs_opened_handles_drafts_ready_for_review_labels_base_and_retry() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(|target, base| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    // #10: new non-draft targeting main with label -> fast path, 0 events calls
                    gh_pr_json(10, "New PR", "open", false, "feat/a", "sha10", "main", &["Ready"], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", None),
                    // #11: draft PR -> excluded when drafts=false
                    gh_pr_json(11, "Draft PR", "open", true, "feat/b", "sha11", "main", &["ready"], "2026-10-19T10:04:00Z", "2026-10-19T10:04:00Z", None),
                    // #12: wrong base branch -> excluded
                    gh_pr_json(12, "Wrong base", "open", false, "feat/c", "sha12", "develop", &["ready"], "2026-10-19T10:04:00Z", "2026-10-19T10:04:00Z", None),
                    // #13: old PR converted from draft via ready_for_review after since -> included
                    gh_pr_json(13, "Ready now", "open", false, "feat/d", "sha13", "main", &["ready"], "2026-10-10T09:00:00Z", "2026-10-19T10:03:00Z", None),
                    // #14: old PR labeled after since on events page 2 -> included
                    gh_pr_json(14, "Labeled now", "open", false, "feat/e", "sha14", "main", &["ready"], "2026-10-10T08:00:00Z", "2026-10-19T10:02:00Z", None),
                    // #15: updated_at <= since -> stops listing immediately
                    gh_pr_json(15, "Old PR", "open", false, "feat/f", "sha15", "main", &["ready"], "2026-10-01T08:00:00Z", "2026-10-19T09:59:00Z", None),
                ]))
            } else if target == "/repos/acme/app/issues/13/events?per_page=100" {
                MockResponse::ok(serde_json::json!([
                    { "event": "ready_for_review", "created_at": "2026-10-19T10:03:00Z" }
                ]))
            } else if target == "/repos/acme/app/issues/14/events?per_page=100" {
                let link = format!("<{base}/repos/acme/app/issues/14/events?per_page=100&page=2>; rel=\"last\"");
                MockResponse::ok(serde_json::json!([])).with_header("Link", &link)
            } else if target == "/repos/acme/app/issues/14/events?per_page=100&page=2" {
                MockResponse::ok(serde_json::json!([
                    { "event": "labeled", "label": { "name": "READY" }, "created_at": "2026-10-19T10:02:00Z" }
                ]))
            } else if target == "/repos/acme/app/pulls/15" {
                // Retry of released #15 whose updated_at is before since -> fetched by number and included
                MockResponse::ok(gh_pr_json(15, "Old PR", "open", false, "feat/f", "sha15", "main", &["ready"], "2026-10-01T08:00:00Z", "2026-10-19T09:59:00Z", None))
            } else if target == "/repos/acme/app/pulls/16" {
                MockResponse::err(410, "Gone")
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let retry = vec![
            pr_match_key("acme/app", 15, PrEvent::Opened, "", None),
            pr_match_key("acme/app", 16, PrEvent::Opened, "", None),
        ];
        let query = PrQuery { repo: "acme/app", event: PrEvent::Opened, base: "main", label: "ready", drafts: false, forks: false, since };
        let scan = run_async(poll_prs("t", &query, &|_| false, &retry, None, None)).unwrap();
        assert!(!scan.truncated);
        let numbers: Vec<u64> = scan.matches.iter().map(|m| m.pr.number).collect();
        assert_eq!(numbers, vec![15, 14, 13, 10], "oldest matched_at first; retry #15, labeled #14, ready #13, fresh #10");
        assert!(!seen.lock().unwrap().iter().any(|r| r.contains("/issues/10/events")), "fresh PR skips /events");
        assert!(!seen.lock().unwrap().iter().any(|r| r.contains("/issues/11/events")), "draft PR skipped");
    }

    #[test]
    fn poll_prs_checks_passed_dedups_reruns_handles_empty_statuses_stale_pending_and_new_sha() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, _| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    // #20: passes (rerun dedup keeps newer success over older failure; empty statuses[] with state="pending" does NOT block!)
                    gh_pr_json(20, "Passing PR", "open", false, "feat/20", "sha20", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    // #21: total == 0 -> must NOT fire
                    gh_pr_json(21, "No checks", "open", false, "feat/21", "sha21", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    // #22: pending check -> waits
                    gh_pr_json(22, "Pending", "open", false, "feat/22", "sha22", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    // #23: stale check -> blocks ChecksPassed
                    gh_pr_json(23, "Stale", "open", false, "feat/23", "sha23", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    // #24: passed BEFORE since -> excluded
                    gh_pr_json(24, "Old pass", "open", false, "feat/24", "sha24", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                ]))
            } else if target.contains("/check-suites?per_page=100&page=1") {
                MockResponse::ok(serde_json::json!({ "check_suites": [] }))
            } else if target == "/repos/acme/app/commits/sha20/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 100, "name": "test", "app": { "id": 1 }, "status": "completed", "conclusion": "failure", "completed_at": "2026-10-19T10:01:00Z" },
                        { "id": 200, "name": "test", "app": { "id": 1 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" },
                        { "id": 201, "name": "lint", "app": { "id": 1 }, "status": "completed", "conclusion": "neutral", "completed_at": "2026-10-19T10:04:00Z" },
                        { "id": 202, "name": "docs", "app": { "id": 1 }, "status": "completed", "conclusion": "skipped", "completed_at": "2026-10-19T10:03:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha20/status?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else if target == "/repos/acme/app/commits/sha21/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "check_runs": [] }))
            } else if target == "/repos/acme/app/commits/sha21/status?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else if target == "/repos/acme/app/commits/sha22/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 300, "name": "build", "app": { "id": 1 }, "status": "in_progress", "conclusion": null, "started_at": "2026-10-19T10:02:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha22/status?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "state": "success", "statuses": [{ "context": "ci", "state": "success", "updated_at": "2026-10-19T10:03:00Z" }] }))
            } else if target == "/repos/acme/app/commits/sha23/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 400, "name": "build", "app": { "id": 1 }, "status": "completed", "conclusion": "stale", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha23/status?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else if target == "/repos/acme/app/commits/sha24/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 500, "name": "test", "app": { "id": 1 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T09:50:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha24/status?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let scan = run_async(poll_prs("t", &query, &|_| false, &[], None, None)).unwrap();
        assert!(!scan.truncated);
        let found = scan.matches;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].pr.number, 20);
        let checks = found[0].checks.as_ref().unwrap();
        assert_eq!((checks.total, checks.passed, checks.failed.len(), checks.pending, checks.stale), (3, 3, 0, 0, 0));
        assert_eq!(checks.latest_at, "2026-10-19T10:05:00Z");

        // Skipping sha20 skips #20; a different SHA (e.g. sha20_v2) produces a distinct key and would not be skipped.
        let key_v1 = pr_match_key("acme/app", 20, PrEvent::ChecksPassed, "sha20", None);
        let key_v2 = pr_match_key("acme/app", 20, PrEvent::ChecksPassed, "sha20_v2", None);
        assert_ne!(key_v1, key_v2);
        let skipped = run_async(poll_prs("t", &query, &|k| k == key_v1, &[], None, None)).unwrap();
        assert!(skipped.matches.is_empty());
    }

    #[test]
    fn poll_prs_checks_failed_waits_for_settlement_and_uses_etag_304_cache() {
        let since = "2026-10-19T10:00:00Z";
        let settled_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let settled_bg = settled_flag.clone();
        let (addr, seen) = spawn_mock_github_req(move |target, if_none_match, _| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                if if_none_match == Some("\"etag-pulls-1\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(Value::Array(vec![
                    gh_pr_json(30, "Broken CI", "open", false, "feat/30", "sha30", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                ]))
                .with_header("ETag", "\"etag-pulls-1\"")
            } else if target == "/repos/acme/app/commits/sha30/check-suites?per_page=100&page=1" {
                if if_none_match == Some("\"etag-suites-1\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(serde_json::json!({ "check_suites": [] })).with_header("ETag", "\"etag-suites-1\"")
            } else if target == "/repos/acme/app/commits/sha30/check-runs?filter=latest&per_page=100&page=1" {
                if !settled_bg.load(std::sync::atomic::Ordering::SeqCst) {
                    return MockResponse::ok(serde_json::json!({
                        "check_runs": [
                            { "id": 1, "name": "unit", "app": { "id": 1 }, "status": "completed", "conclusion": "failure", "html_url": "https://github.com/acme/app/runs/1", "output": { "summary": "2 failed" }, "completed_at": "2026-10-19T10:02:00Z" },
                            { "id": 2, "name": "e2e", "app": { "id": 1 }, "status": "in_progress", "conclusion": null, "started_at": "2026-10-19T10:01:00Z" }
                        ]
                    }));
                }
                if if_none_match == Some("\"etag-runs-2\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 1, "name": "unit", "app": { "id": 1 }, "status": "completed", "conclusion": "failure", "html_url": "https://github.com/acme/app/runs/1", "output": { "summary": "2 failed" }, "completed_at": "2026-10-19T10:02:00Z" },
                        { "id": 2, "name": "e2e", "app": { "id": 1 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
                .with_header("ETag", "\"etag-runs-2\"")
            } else if target == "/repos/acme/app/commits/sha30/status?per_page=100&page=1" {
                if if_none_match == Some("\"etag-status-1\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(serde_json::json!({
                    "state": "failure",
                    "statuses": [
                        { "context": "vercel", "state": "error", "target_url": "https://vercel.com/build/1", "description": "Build errored", "updated_at": "2026-10-19T10:04:00Z" }
                    ]
                }))
                .with_header("ETag", "\"etag-status-1\"")
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);
        let cache = EtagCache::new();
        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksFailed, base: "", label: "", drafts: false, forks: false, since };

        // First poll: e2e still pending -> waits.
        let first = run_async(poll_prs("t", &query, &|_| false, &[], Some(&cache), None)).unwrap();
        assert!(first.matches.is_empty(), "must wait while pending > 0");

        // Second poll: e2e settled -> pulls list, suites & status answer 304 from cache, check-runs returns 200 with ETag.
        settled_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        let second = run_async(poll_prs("t", &query, &|_| false, &[], Some(&cache), None)).unwrap();
        assert_eq!(second.matches.len(), 1);
        let checks = second.matches[0].checks.as_ref().unwrap();
        assert_eq!((checks.total, checks.passed, checks.failed.len(), checks.pending), (3, 1, 2, 0));
        assert_eq!(checks.failed[0].name, "unit");
        assert_eq!(checks.failed[0].conclusion, "failure");
        assert_eq!(checks.failed[0].summary.as_deref(), Some("2 failed"));
        assert_eq!(checks.failed[1].name, "vercel");
        assert_eq!(checks.failed[1].conclusion, "error");

        // Third poll (unskipped): all four endpoints hit 304 Not Modified and still return the same match!
        let third = run_async(poll_prs("t", &query, &|_| false, &[], Some(&cache), None)).unwrap();
        assert_eq!(third.matches.len(), 1);
        let reqs = seen.lock().unwrap().clone();
        assert!(reqs.iter().any(|(t, hdr)| t.starts_with("/repos/acme/app/pulls?") && hdr.as_deref() == Some("\"etag-pulls-1\"")));
        assert!(reqs.iter().any(|(t, hdr)| t.contains("/check-suites?") && hdr.as_deref() == Some("\"etag-suites-1\"")));
        assert!(reqs.iter().any(|(t, hdr)| t.contains("/check-runs?") && hdr.as_deref() == Some("\"etag-runs-2\"")));
        assert!(reqs.iter().any(|(t, hdr)| t.contains("/status?") && hdr.as_deref() == Some("\"etag-status-1\"")));
    }

    #[test]
    fn poll_prs_reviews_fetches_inline_comments_filters_states_and_retries_released_review() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(|target, _| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    gh_pr_json(40, "Review me", "open", false, "feat/40", "sha40", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:05:00Z", None),
                ]))
            } else if target == "/repos/acme/app/pulls/40/reviews?per_page=100" {
                MockResponse::ok(serde_json::json!([
                    { "id": 1, "state": "COMMENTED", "user": { "login": "bob" }, "body": "nit", "html_url": "https://github.com/acme/app/pull/40#r1", "submitted_at": "2026-10-19T10:01:00Z" },
                    { "id": 2, "state": "CHANGES_REQUESTED", "user": { "login": "bob" }, "body": "Old review", "html_url": "https://github.com/acme/app/pull/40#r2", "submitted_at": "2026-10-19T09:00:00Z" },
                    { "id": 3, "state": "CHANGES_REQUESTED", "user": { "login": "carol" }, "body": "Please fix error handling", "html_url": "https://github.com/acme/app/pull/40#r3", "submitted_at": "2026-10-19T10:05:00Z" },
                    { "id": 4, "state": "APPROVED", "user": { "login": "dave" }, "body": "LGTM", "html_url": "https://github.com/acme/app/pull/40#r4", "submitted_at": "2026-10-19T10:06:00Z" }
                ]))
            } else if target == "/repos/acme/app/pulls/40/reviews/3/comments?per_page=100" {
                MockResponse::ok(serde_json::json!([
                    { "path": "src/main.rs", "line": 42, "body": "Handle None here" }
                ]))
            } else if target == "/repos/acme/app/pulls/40/reviews/4/comments?per_page=100" {
                MockResponse::ok(serde_json::json!([]))
            } else if target == "/repos/acme/app/pulls/41" {
                MockResponse::ok(gh_pr_json(41, "Released PR", "open", false, "feat/41", "sha41", "main", &[], "2026-10-10T10:00:00Z", "2026-10-18T10:00:00Z", None))
            } else if target == "/repos/acme/app/pulls/41/reviews/99" {
                MockResponse::ok(serde_json::json!({
                    "id": 99, "state": "CHANGES_REQUESTED", "user": { "login": "erin" }, "body": "Retry me", "html_url": "https://github.com/acme/app/pull/41#r99", "submitted_at": "2026-10-18T10:00:00Z"
                }))
            } else if target == "/repos/acme/app/pulls/41/reviews/99/comments?per_page=100" {
                MockResponse::ok(serde_json::json!([
                    { "path": "src/lib.rs", "original_line": 12, "body": "Use Result" }
                ]))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let retry = vec![pr_match_key("acme/app", 41, PrEvent::ChangesRequested, "", Some(99))];
        let q_changes = PrQuery { repo: "acme/app", event: PrEvent::ChangesRequested, base: "", label: "", drafts: false, forks: false, since };
        let changes = run_async(poll_prs("t", &q_changes, &|_| false, &retry, None, None)).unwrap().matches;
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].pr.number, 41);
        assert_eq!(changes[0].review.as_ref().unwrap().comments[0].line, Some(12));
        assert_eq!(changes[1].pr.number, 40);
        let rev3 = changes[1].review.as_ref().unwrap();
        assert_eq!((rev3.id, rev3.author.as_str(), rev3.comments.len()), (3, "carol", 1));
        assert_eq!(rev3.comments[0].path, "src/main.rs");
        assert!(!seen.lock().unwrap().iter().any(|r| r.contains("/reviews/1/comments")), "unmatched review skips /comments");
        assert!(!seen.lock().unwrap().iter().any(|r| r.contains("/reviews/2/comments")), "old review skips /comments");

        let q_approved = PrQuery { repo: "acme/app", event: PrEvent::Approved, base: "", label: "", drafts: false, forks: false, since };
        let approved = run_async(poll_prs("t", &q_approved, &|_| false, &[], None, None)).unwrap().matches;
        assert_eq!(approved.len(), 1);
        assert_eq!(approved[0].review.as_ref().unwrap().id, 4);
    }

    #[test]
    fn poll_prs_merged_skips_closed_unmerged_filters_base_and_retries_released() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, _| {
            if target == "/repos/acme/app/pulls?state=closed&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    // #50: closed without merge -> skipped
                    gh_pr_json(50, "Closed unmerged", "closed", false, "feat/50", "sha50", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:05:00Z", None),
                    // #51: merged into main after since -> matched
                    gh_pr_json(51, "Shipped", "closed", false, "feat/51", "sha51", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:04:00Z", Some("2026-10-19T10:04:00Z")),
                    // #52: merged into release branch -> filtered by base="main"
                    gh_pr_json(52, "Other base", "closed", false, "feat/52", "sha52", "release", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:03:00Z", Some("2026-10-19T10:03:00Z")),
                    // #53: merged before since -> skipped
                    gh_pr_json(53, "Old merge", "closed", false, "feat/53", "sha53", "main", &[], "2026-10-10T10:00:00Z", "2026-10-19T10:02:00Z", Some("2026-10-19T09:00:00Z")),
                ]))
            } else if target == "/repos/acme/app/pulls/54" {
                MockResponse::ok(gh_pr_json(54, "Released merge", "closed", false, "feat/54", "sha54", "main", &[], "2026-10-10T10:00:00Z", "2026-10-18T10:00:00Z", Some("2026-10-18T10:00:00Z")))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let retry = vec![pr_match_key("acme/app", 54, PrEvent::Merged, "", None)];
        let query = PrQuery { repo: "acme/app", event: PrEvent::Merged, base: "main", label: "", drafts: false, forks: false, since };
        let found = run_async(poll_prs("t", &query, &|_| false, &retry, None, None)).unwrap().matches;
        let numbers: Vec<u64> = found.iter().map(|m| m.pr.number).collect();
        assert_eq!(numbers, vec![54, 51]);
    }

    #[test]
    fn evaluate_checks_keeps_same_name_checks_across_suites_and_ignores_superseded_cancelled_suites() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, _| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    // #60: two active suites (linux.yml + ui.yml) both have job "test" — one fails, one passes -> MUST fail, never pass
                    gh_pr_json(60, "Same job name", "open", false, "feat/60", "sha60", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    // #61: older cancelled suite superseded by newer passing suite from same app -> passes
                    gh_pr_json(61, "Superseded cancelled", "open", false, "feat/61", "sha61", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    // #62: cancelled run without /check-suites entry superseded by higher suite_id passing run -> passes
                    gh_pr_json(62, "Fallback cancelled", "open", false, "feat/62", "sha62", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                ]))
            } else if target == "/repos/acme/app/commits/sha60/check-suites?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_suites": [
                        { "id": 1001, "app": { "id": 15368 }, "status": "completed", "conclusion": "failure", "latest_check_runs_count": 1, "updated_at": "2026-10-19T10:02:00Z" },
                        { "id": 1002, "app": { "id": 15368 }, "status": "completed", "conclusion": "success", "latest_check_runs_count": 1, "updated_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha60/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 10, "name": "test", "app": { "id": 15368 }, "check_suite": { "id": 1001 }, "status": "completed", "conclusion": "failure", "completed_at": "2026-10-19T10:02:00Z" },
                        { "id": 20, "name": "test", "app": { "id": 15368 }, "check_suite": { "id": 1002 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha61/check-suites?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_suites": [
                        { "id": 2001, "app": { "id": 15368 }, "status": "completed", "conclusion": "cancelled", "latest_check_runs_count": 1, "updated_at": "2026-10-19T10:01:00Z" },
                        { "id": 2002, "app": { "id": 15368 }, "status": "completed", "conclusion": "success", "latest_check_runs_count": 1, "updated_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha61/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 30, "name": "test", "app": { "id": 15368 }, "check_suite": { "id": 2001 }, "status": "completed", "conclusion": "cancelled", "completed_at": "2026-10-19T10:01:00Z" },
                        { "id": 40, "name": "test", "app": { "id": 15368 }, "check_suite": { "id": 2002 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha62/check-suites?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "check_suites": [] }))
            } else if target == "/repos/acme/app/commits/sha62/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 50, "name": "test", "app": { "id": 15368 }, "check_suite": { "id": 3001 }, "status": "completed", "conclusion": "cancelled", "completed_at": "2026-10-19T10:01:00Z" },
                        { "id": 60, "name": "test", "app": { "id": 15368 }, "check_suite": { "id": 3002 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target.ends_with("/status?per_page=100&page=1") {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let q_pass = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let passed = run_async(poll_prs("t", &q_pass, &|_| false, &[], None, None)).unwrap().matches;
        let passed_nums: Vec<u64> = passed.iter().map(|m| m.pr.number).collect();
        assert_eq!(passed_nums, vec![61, 62], "#60 must never pass when one suite's 'test' failed; #61 and #62 supersede old cancelled runs");

        let q_fail = PrQuery { repo: "acme/app", event: PrEvent::ChecksFailed, base: "", label: "", drafts: false, forks: false, since };
        let failed = run_async(poll_prs("t", &q_fail, &|_| false, &[], None, None)).unwrap().matches;
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].pr.number, 60);
        let checks = failed[0].checks.as_ref().unwrap();
        assert_eq!((checks.total, checks.passed, checks.failed.len()), (2, 1, 1));
    }

    #[test]
    fn evaluate_checks_blocks_on_queued_or_action_required_check_suites() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, _| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    gh_pr_json(70, "Queued suite", "open", false, "feat/70", "sha70", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                    gh_pr_json(71, "Approval needed", "open", false, "feat/71", "sha71", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                ]))
            } else if target == "/repos/acme/app/commits/sha70/check-suites?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_suites": [
                        { "id": 1, "app": { "id": 1 }, "status": "completed", "conclusion": "success", "latest_check_runs_count": 1, "updated_at": "2026-10-19T10:05:00Z" },
                        { "id": 2, "app": { "id": 2 }, "status": "queued", "conclusion": null, "latest_check_runs_count": 0, "updated_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target == "/repos/acme/app/commits/sha71/check-suites?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({
                    "check_suites": [
                        { "id": 3, "app": { "id": 1 }, "status": "completed", "conclusion": "action_required", "latest_check_runs_count": 0, "updated_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target.contains("/check-runs?") {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 1, "name": "fast-lint", "app": { "id": 1 }, "check_suite": { "id": 1 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target.ends_with("/status?per_page=100&page=1") {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let scan = run_async(poll_prs("t", &query, &|_| false, &[], None, None)).unwrap();
        assert!(scan.matches.is_empty(), "queued and action_required check-suites must block checks-passed");
    }

    #[test]
    fn poll_prs_skips_fork_and_deleted_fork_prs_unless_forks_enabled() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, _| {
            let mut same = gh_pr_json(80, "Same repo", "open", false, "feat/80", "sha80", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", Some("2026-10-19T10:06:00Z"));
            let mut fork = gh_pr_json(81, "Fork PR", "open", false, "feat/81", "sha81", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", Some("2026-10-19T10:06:00Z"));
            fork["head"]["repo"] = serde_json::json!({ "full_name": "stranger/app" });
            let mut deleted = gh_pr_json(82, "Deleted fork", "open", false, "feat/82", "sha82", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", Some("2026-10-19T10:06:00Z"));
            deleted["head"]["repo"] = Value::Null;

            if target.starts_with("/repos/acme/app/pulls?state=open") {
                same["merged_at"] = Value::Null;
                fork["merged_at"] = Value::Null;
                deleted["merged_at"] = Value::Null;
                MockResponse::ok(Value::Array(vec![same, fork, deleted]))
            } else if target.starts_with("/repos/acme/app/pulls?state=closed") {
                same["state"] = serde_json::json!("closed");
                fork["state"] = serde_json::json!("closed");
                deleted["state"] = serde_json::json!("closed");
                MockResponse::ok(Value::Array(vec![same, fork, deleted]))
            } else if target.contains("/check-suites?") {
                MockResponse::ok(serde_json::json!({ "check_suites": [] }))
            } else if target.contains("/check-runs?") {
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 1, "name": "ci", "app": { "id": 1 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else if target.contains("/status?") {
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] }))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        for event in [PrEvent::Opened, PrEvent::ChecksPassed, PrEvent::Merged] {
            let q_default = PrQuery { repo: "acme/app", event, base: "", label: "", drafts: false, forks: false, since };
            let default_nums: Vec<u64> = run_async(poll_prs("t", &q_default, &|_| false, &[], None, None))
                .unwrap()
                .matches
                .iter()
                .map(|m| m.pr.number)
                .collect();
            assert_eq!(default_nums, vec![80], "event {event:?}: forks=false must skip fork and deleted-fork PRs");

            let q_forks = PrQuery { repo: "acme/app", event, base: "", label: "", drafts: false, forks: true, since };
            let all_nums: Vec<u64> = run_async(poll_prs("t", &q_forks, &|_| false, &[], None, None))
                .unwrap()
                .matches
                .iter()
                .map(|m| m.pr.number)
                .collect();
            assert_eq!(all_nums, vec![80, 81, 82], "event {event:?}: forks=true must include fork and deleted-fork PRs");
        }
    }

    #[test]
    fn lookup_caps_set_truncated_and_checks_rotation_with_304_cache_avoids_starvation() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github_req(|target, if_none_match, _| {
            if target.starts_with("/repos/acme/app/issues?") {
                // 27 old labeled issues -> exceeds EVENTS_LOOKUPS_MAX (25) -> truncated=true
                let items: Vec<Value> = (1..=27)
                    .map(|n| gh_issue_json(n, &format!("Old #{n}"), "2026-10-01T10:00:00Z", &["bug"], false))
                    .collect();
                MockResponse::ok(Value::Array(items))
            } else if target.contains("/issues/") && target.ends_with("/events?per_page=100") {
                MockResponse::ok(serde_json::json!([]))
            } else if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                let prs: Vec<Value> = (1..=30)
                    .map(|n| {
                        gh_pr_json(
                            n,
                            &format!("PR #{n}"),
                            "open",
                            false,
                            &format!("feat/{n}"),
                            &format!("sha{n}"),
                            "main",
                            &["ready"],
                            "2026-10-01T10:00:00Z",
                            "2026-10-19T10:05:00Z",
                            None,
                        )
                    })
                    .collect();
                MockResponse::ok(Value::Array(prs))
            } else if target.contains("/reviews?per_page=100") {
                MockResponse::ok(serde_json::json!([]))
            } else if target.contains("/check-suites?per_page=100&page=1") {
                if if_none_match == Some("\"etag-s\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(serde_json::json!({ "check_suites": [] })).with_header("ETag", "\"etag-s\"")
            } else if target.contains("/check-runs?filter=latest&per_page=100&page=1") {
                if if_none_match == Some("\"etag-r\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(serde_json::json!({
                    "check_runs": [
                        { "id": 1, "name": "ci", "app": { "id": 1 }, "status": "completed", "conclusion": "success", "completed_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
                .with_header("ETag", "\"etag-r\"")
            } else if target.contains("/status?per_page=100&page=1") {
                if if_none_match == Some("\"etag-st\"") {
                    return MockResponse { status: 304, headers: vec![], body: Value::Null };
                }
                MockResponse::ok(serde_json::json!({ "state": "pending", "statuses": [] })).with_header("ETag", "\"etag-st\"")
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        // 1. labeled_issues hits EVENTS_LOOKUPS_MAX -> truncated=true
        let issue_scan = run_async(labeled_issues("t", "acme/app", "bug", since, &|_| false)).unwrap();
        assert!(issue_scan.truncated, "hitting EVENTS_LOOKUPS_MAX must report truncated=true");

        // 2. poll_prs(Opened) hits EVENTS_LOOKUPS_MAX -> truncated=true
        let q_open = PrQuery { repo: "acme/app", event: PrEvent::Opened, base: "", label: "ready", drafts: false, forks: false, since };
        let open_scan = run_async(poll_prs("t", &q_open, &|_| false, &[], None, None)).unwrap();
        assert!(open_scan.truncated, "Opened hitting EVENTS_LOOKUPS_MAX must report truncated=true");

        // 3. poll_prs(ChangesRequested) hits PR_DETAIL_LOOKUPS_MAX -> truncated=true
        let q_rev = PrQuery { repo: "acme/app", event: PrEvent::ChangesRequested, base: "", label: "", drafts: false, forks: false, since };
        let rev_scan = run_async(poll_prs("t", &q_rev, &|_| false, &[], None, None)).unwrap();
        assert!(rev_scan.truncated, "ChangesRequested hitting PR_DETAIL_LOOKUPS_MAX must report truncated=true");

        // 4. Uncached rotation visits 1..=25 on poll 1 and reaches 26..=30 on poll 2.
        let q_ci = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let mut cursor = 0usize;
        let poll1 = run_async(poll_prs("t", &q_ci, &|_| false, &[], None, Some(&mut cursor))).unwrap();
        assert!(poll1.truncated);
        assert_eq!(poll1.matches.len(), 25);
        assert_eq!(cursor, 25);
        let poll2 = run_async(poll_prs("t", &q_ci, &|_| false, &[], None, Some(&mut cursor))).unwrap();
        assert!(poll2.truncated);
        let poll2_nums: HashSet<u64> = poll2.matches.iter().map(|m| m.pr.number).collect();
        for n in 26..=30 {
            assert!(poll2_nums.contains(&n), "rotation must reach PR #{n} on poll 2");
        }

        // 5. With ETag cache: poll 1 caches 1..=25 (truncated), poll 2 gets 200 on 26..=30 and 304 on 1..=25 -> all 30 visited with truncated=false!
        let cache = EtagCache::new();
        let mut cached_cursor = 0usize;
        let c1 = run_async(poll_prs("t", &q_ci, &|_| false, &[], Some(&cache), Some(&mut cached_cursor))).unwrap();
        assert!(c1.truncated);
        assert_eq!(c1.matches.len(), 25);
        let c2 = run_async(poll_prs("t", &q_ci, &|_| false, &[], Some(&cache), Some(&mut cached_cursor))).unwrap();
        assert!(!c2.truncated, "304 Not Modified responses must not consume the 25-lookup cap");
        assert_eq!(c2.matches.len(), 30);
    }

    #[test]
    fn evaluate_checks_paginates_commit_statuses_past_first_page() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(|target, _| {
            if target == "/repos/acme/app/pulls?state=open&sort=updated&direction=desc&per_page=100&page=1" {
                MockResponse::ok(Value::Array(vec![
                    gh_pr_json(90, "Many statuses", "open", false, "feat/90", "sha90", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None),
                ]))
            } else if target == "/repos/acme/app/commits/sha90/check-suites?per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "check_suites": [] }))
            } else if target == "/repos/acme/app/commits/sha90/check-runs?filter=latest&per_page=100&page=1" {
                MockResponse::ok(serde_json::json!({ "check_runs": [] }))
            } else if target == "/repos/acme/app/commits/sha90/status?per_page=100&page=1" {
                let page1: Vec<Value> = (1..=100)
                    .map(|i| serde_json::json!({ "context": format!("ctx-{i}"), "state": "success", "updated_at": "2026-10-19T10:02:00Z" }))
                    .collect();
                MockResponse::ok(serde_json::json!({ "state": "failure", "statuses": page1 }))
            } else if target == "/repos/acme/app/commits/sha90/status?per_page=100&page=2" {
                MockResponse::ok(serde_json::json!({
                    "state": "failure",
                    "statuses": [
                        { "context": "ctx-101", "state": "failure", "description": "late failure", "updated_at": "2026-10-19T10:05:00Z" }
                    ]
                }))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let q_fail = PrQuery { repo: "acme/app", event: PrEvent::ChecksFailed, base: "", label: "", drafts: false, forks: false, since };
        let scan = run_async(poll_prs("t", &q_fail, &|_| false, &[], None, None)).unwrap();
        assert_eq!(scan.matches.len(), 1);
        let checks = scan.matches[0].checks.as_ref().unwrap();
        assert_eq!((checks.total, checks.passed, checks.failed.len()), (101, 100, 1));
        assert_eq!(checks.failed[0].name, "ctx-101");
        assert!(seen.lock().unwrap().iter().any(|r| r.ends_with("/status?per_page=100&page=2")));
    }

    #[test]
    fn etag_cache_expires_stale_entries_and_evicts_oldest_half_keeping_hot_entries() {
        let cache = EtagCache::new();
        let t0 = std::time::Instant::now();
        for i in 0..ETAG_CACHE_MAX {
            cache.put_at(format!("k{i}"), format!("e{i}"), serde_json::json!(i), t0 + std::time::Duration::from_secs(i as u64));
        }
        // Touch k0 so it becomes hot (most recently used).
        let touch_time = t0 + std::time::Duration::from_secs((ETAG_CACHE_MAX + 10) as u64);
        assert!(cache.get_at("k0", touch_time).is_some());

        // Inserting one more evicts the oldest half, NOT k0 or the newest entries.
        let insert_time = touch_time + std::time::Duration::from_secs(1);
        cache.put_at("k_new".into(), "e_new".into(), serde_json::json!("new"), insert_time);
        assert!(cache.get_at("k0", insert_time).is_some(), "hot entry must survive LRU eviction");
        assert!(cache.get_at(&format!("k{}", ETAG_CACHE_MAX - 1), insert_time).is_some(), "newest entry must survive LRU eviction");
        assert!(cache.get_at("k1", insert_time).is_none(), "oldest cold entry must be evicted");
        assert!(cache.get_at("k_new", insert_time).is_some());

        // Past TTL, entries expire on get.
        let after_ttl = insert_time + ETAG_CACHE_TTL + std::time::Duration::from_secs(1);
        assert!(cache.get_at("k0", after_ttl).is_none(), "expired entry must return None");
    }
}
