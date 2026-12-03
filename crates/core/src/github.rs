//! GitHub, whose token lets any machine of the account clone its private repositories.

use base64::Engine;
use chrono::{DateTime, FixedOffset, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

/// The real GitHub, the default base of a `Client`.
pub const API: &str = "https://api.github.com";
/// A debug build's stand-in for `API`, a loopback http(s) address only (`slack::loopback_root`).
pub const API_ENV: &str = "PINNED_GITHUB_API";
/// Where a signed-in user creates the token pinned asks for, with the `repo` scope picked.
pub const TOKEN_PAGE: &str = "https://github.com/settings/tokens/new?scopes=repo&description=pinned";
/// Claim key and subject prefix for GitHub PR runs.
pub const PR_KEY_PREFIX: &str = "github-pr:";
/// Author associations treated as maintainers or collaborators on a repository.
pub const TRUSTED_ASSOCIATIONS: [&str; 3] = ["OWNER", "MEMBER", "COLLABORATOR"];
/// Most repositories `repos` lists, newest push first.
const REPOS_LIMIT: usize = 500;
const ISSUES_PAGES: usize = 3;
const PR_PAGES: usize = 3;
const DETAIL_BATCH_SIZE: usize = 3;
const DETAIL_POINT_BUDGET: usize = 4;
const SETTLED_REREAD_SECS: i64 = 30 * 60;
const CONTEXT_PAGES_MAX: usize = 15;
const CHECK_SUMMARY_MAX_CHARS: usize = 500;
const REVIEW_COMMENTS_MAX: usize = 20;
const REVIEW_COMMENT_MAX_CHARS: usize = 1000;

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
    /// `isCrossRepository` from GitHub GraphQL (or comparison against `repository.nameWithOwner`),
    /// so renamed repositories do not treat same-repo PRs as forks.
    pub is_cross_repo: Option<bool>,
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
    pub next_cursor: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PrScan {
    pub matches: Vec<PrMatch>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
    /// Retry keys looked up during this scan whose PR was closed/missing or whose review is no
    /// longer current, so callers can drop them instead of re-querying every check.
    pub stale_retry_keys: Vec<String>,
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

impl Client {
    /// The real GitHub (or `API_ENV` in a debug/test build).
    pub fn new(token: &str) -> Client {
        Client { api: api().trim_end_matches('/').to_owned(), token: token.into(), timeout: CALL_TIMEOUT }
    }

    pub async fn get(&self, path: &str) -> Result<Value, Error> {
        self.call("pinned", reqwest::Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value, Error> {
        self.call("pinned", reqwest::Method::POST, path, Some(body)).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Value, Error> {
        self.call("pinned", reqwest::Method::PUT, path, Some(body)).await
    }

    /// Executes a GitHub GraphQL query and fails closed on any top-level `errors` entry or empty `data`.
    pub async fn graphql(&self, query: &str, variables: Value) -> Result<Value, Error> {
        self.graphql_inner(query, variables, false).await
    }

    /// Executes a `nodes(ids: ...)` query, tolerating top-level `NOT_FOUND` errors when `data.nodes`
    /// is still present so one missing node does not discard the valid nodes beside it.
    async fn graphql_nodes(&self, query: &str, variables: Value) -> Result<Value, Error> {
        self.graphql_inner(query, variables, true).await
    }

    async fn graphql_inner(&self, query: &str, variables: Value, allow_partial_not_found: bool) -> Result<Value, Error> {
        let body = self.post("/graphql", &serde_json::json!({ "query": query, "variables": variables })).await?;
        let data = body.get("data").cloned().unwrap_or(Value::Null);
        if let Some(errors) = body.get("errors").and_then(Value::as_array).filter(|e| !e.is_empty()) {
            let all_not_found = errors.iter().all(|e| e["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("NOT_FOUND")));
            if allow_partial_not_found && all_not_found && data.get("nodes").and_then(Value::as_array).is_some() {
                return Ok(data);
            }
            let messages: Vec<&str> = errors.iter().filter_map(|e| e["message"].as_str().filter(|s| !s.is_empty())).collect();
            let msg = if messages.is_empty() { "unknown GraphQL error".to_owned() } else { messages.join("; ") };
            let is_rate_limit = errors.iter().any(|e| {
                e["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("RATE_LIMITED"))
                    || e["message"].as_str().is_some_and(|m| m.to_ascii_lowercase().contains("rate limit"))
            });
            if is_rate_limit {
                return Err(Error::Answered {
                    status: 403,
                    busy: true,
                    text: format!("GitHub rate limit reached, try again later: {msg}"),
                });
            }
            let is_resource_limit = errors.iter().any(|e| {
                e["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("RESOURCE_LIMITS_EXCEEDED"))
                    || e["message"].as_str().is_some_and(|m| m.to_ascii_lowercase().contains("resource limit"))
            });
            if is_resource_limit {
                return Err(Error::Answered {
                    status: 503,
                    busy: true,
                    text: format!("GitHub GraphQL RESOURCE_LIMITS_EXCEEDED: {msg}"),
                });
            }
            if errors.iter().any(|e| e["type"].as_str().is_some_and(|t| t.eq_ignore_ascii_case("NOT_FOUND"))) {
                return Err(Error::Answered { status: 404, busy: false, text: msg });
            }
            return Err(Error::Failed(format!("GitHub GraphQL error: {msg}")));
        }
        if data.is_null() {
            return Err(Error::Failed("GitHub GraphQL returned empty data".into()));
        }
        Ok(data)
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
        let remaining = response.headers().get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()).map(str::to_owned);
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
        read.map_err(|e| match () {
            _ if e.is_timeout() => Error::TimedOut(format!("GitHub did not answer in time: {e}")),
            _ => Error::Failed(format!("GitHub sent a bad response: {e}")),
        })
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

fn split_slug(slug: &str) -> (&str, &str) {
    slug.split_once('/').expect("parse_repo returns owner/name")
}

fn require_repository<'a>(data: &'a Value, slug: &str) -> Result<&'a Value, Error> {
    let repo = &data["repository"];
    if repo.is_null() || !repo.is_object() {
        return Err(Error::Answered { status: 404, busy: false, text: format!("GitHub repository {slug} was not found") });
    }
    Ok(repo)
}

fn is_trusted_association(association: &str) -> bool {
    TRUSTED_ASSOCIATIONS.iter().any(|allowed| allowed.eq_ignore_ascii_case(association))
}

fn is_trusted_reviewer(association: &str, author_can_push: bool, author_is_human: bool) -> bool {
    is_trusted_association(association) || (author_can_push && author_is_human)
}

fn is_detail_overload(err: &Error) -> bool {
    match err {
        Error::Answered { status: 502 | 503 | 504, .. } | Error::TimedOut(_) => true,
        Error::Failed(msg) => {
            let lower = msg.to_ascii_lowercase();
            lower.contains("resource_limits_exceeded") || lower.contains("resource limit")
        }
        _ => false,
    }
}

const ISSUES_QUERY: &str = r#"
query($owner: String!, $name: String!, $labels: [String!], $after: String) {
  repository(owner: $owner, name: $name) {
    issues(first: 50, after: $after, states: [OPEN], labels: $labels, orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo { hasNextPage endCursor }
      nodes {
        databaseId
        number
        title
        body
        url
        createdAt
        updatedAt
        author { login }
        labels(first: 50) { nodes { name } }
        timelineItems(last: 50, itemTypes: [LABELED_EVENT]) {
          nodes {
            ... on LabeledEvent {
              createdAt
              label { name }
            }
          }
        }
      }
    }
  }
}
"#;

fn parse_gql_issue(slug: &str, node: &Value) -> Option<(Issue, String)> {
    let id = node["databaseId"].as_u64()?;
    let number = node["number"].as_u64()?;
    let title = node["title"].as_str()?.to_owned();
    let url = node["url"].as_str()?.to_owned();
    let created_at = node["createdAt"].as_str()?.to_owned();
    let updated_at = node["updatedAt"].as_str()?.to_owned();
    let labels = node["labels"]["nodes"]
        .as_array()
        .map(|arr| arr.iter().filter_map(|l| l["name"].as_str().map(str::to_owned)).collect())
        .unwrap_or_default();
    let body = node["body"].as_str().filter(|b| !b.is_empty()).map(str::to_owned);
    let author = node["author"]["login"].as_str().unwrap_or_default().to_owned();
    Some((Issue { id, number, repo: slug.to_owned(), title, body, url, author, labels, created_at }, updated_at))
}

fn gql_labeled_after(node: &Value, wanted_label: &str, since: DateTime<FixedOffset>) -> bool {
    node["timelineItems"]["nodes"].as_array().is_some_and(|list| {
        list.iter().any(|ev| {
            ev["label"]["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(wanted_label))
                && ev["createdAt"].as_str().and_then(|ts| DateTime::parse_from_rfc3339(ts).ok()).is_some_and(|at| at > since)
        })
    })
}

/// Open issues in `repo` (`owner/name`) matching `label` (case-insensitive; empty matches any newly
/// created issue) that were created after `since` (RFC 3339) or — when `label` is non-empty —
/// received `label` after `since`. `after` resumes a previously truncated scan from its GraphQL cursor.
pub async fn labeled_issues(
    token: &str,
    repo: &str,
    label: &str,
    since: &str,
    after: Option<&str>,
    skip: &(dyn Fn(u64) -> bool + Sync),
) -> Result<IssueScan, String> {
    let slug = parse_repo(repo)?;
    let since_dt = DateTime::parse_from_rfc3339(since).map_err(|e| format!("invalid GitHub watermark {since:?}: {e}"))?;
    let wanted_label = label.trim();
    let (owner, name) = split_slug(&slug);
    let client = Client::new(token);
    let map_err = |e: Error| map_repo_error(&slug, e);
    let mut matched = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = after.map(str::to_owned);
    let mut truncated = false;
    let mut next_cursor = None;

    for page in 1..=ISSUES_PAGES {
        let labels_var = if wanted_label.is_empty() { Value::Null } else { serde_json::json!([wanted_label]) };
        let data = client
            .graphql(ISSUES_QUERY, serde_json::json!({ "owner": owner, "name": name, "labels": labels_var, "after": cursor }))
            .await
            .map_err(&map_err)?;
        let repo_obj = require_repository(&data, &slug).map_err(&map_err)?;
        let conn = &repo_obj["issues"];
        let Some(nodes) = conn["nodes"].as_array() else {
            return Err("GitHub sent a bad issues response".to_owned());
        };

        let mut reached_since = false;
        for node in nodes {
            if node.is_null() {
                continue;
            }
            let Some((issue, updated_at)) = parse_gql_issue(&slug, node) else { continue };
            let Ok(updated_dt) = DateTime::parse_from_rfc3339(&updated_at) else { continue };
            if updated_dt <= since_dt {
                reached_since = true;
                break;
            }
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
            } else {
                gql_labeled_after(node, wanted_label, since_dt)
            };
            if include {
                matched.push(issue);
            }
        }
        if reached_since {
            break;
        }
        let has_next = conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
        let end_cursor = conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        if !has_next || end_cursor.is_none() {
            break;
        }
        if page == ISSUES_PAGES {
            truncated = true;
            next_cursor = end_cursor;
            break;
        }
        cursor = end_cursor;
    }

    matched.sort_by(|a, b| {
        let ta = DateTime::parse_from_rfc3339(&a.created_at).ok();
        let tb = DateTime::parse_from_rfc3339(&b.created_at).ok();
        ta.cmp(&tb).then_with(|| a.number.cmp(&b.number))
    });
    Ok(IssueScan { issues: matched, truncated, next_cursor })
}

fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((idx, _)) => text[..idx].to_owned(),
        None => text.to_owned(),
    }
}

fn parse_gql_pr(slug: &str, repo_nwo: Option<&str>, node: &Value) -> Option<PullRequest> {
    let id = node["databaseId"].as_u64()?;
    let number = node["number"].as_u64()?;
    let title = node["title"].as_str()?.to_owned();
    let url = node["url"].as_str()?.to_owned();
    let head_ref = node["headRefName"].as_str()?.to_owned();
    let head_sha = node["headRefOid"].as_str().unwrap_or_default().to_owned();
    let head_repo = node["headRepository"]["nameWithOwner"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let is_cross_repo = node["isCrossRepository"].as_bool().or_else(|| {
        let canonical = repo_nwo.filter(|s| !s.is_empty())?;
        let head = head_repo.as_deref()?;
        Some(!head.eq_ignore_ascii_case(canonical))
    });
    let base_ref = node["baseRefName"].as_str()?.to_owned();
    let created_at = node["createdAt"].as_str()?.to_owned();
    let updated_at = node["updatedAt"].as_str()?.to_owned();
    let merged_at = node["mergedAt"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let body = node["body"].as_str().filter(|b| !b.is_empty()).map(str::to_owned);
    let author = node["author"]["login"].as_str().unwrap_or_default().to_owned();
    let draft = node["isDraft"].as_bool().unwrap_or(false);
    let labels = node["labels"]["nodes"]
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
        is_cross_repo,
        base_ref,
        labels,
        created_at,
        updated_at,
        merged_at,
    })
}

/// Whether `pr` satisfies a GitHub PR workflow's `base`, `label`, `drafts`, and `forks` filters.
pub fn pr_matches_filters(pr: &PullRequest, base: &str, label: &str, drafts: bool, forks: bool, check_drafts: bool) -> bool {
    if !forks {
        let Some(head_repo) = pr.head_repo.as_deref() else {
            return false;
        };
        let is_fork = match pr.is_cross_repo {
            Some(cross) => cross,
            None => !head_repo.eq_ignore_ascii_case(&pr.repo),
        };
        if is_fork {
            return false;
        }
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

fn gql_pr_open_event_after(node: &Value, drafts: bool, wanted_label: &str, since: DateTime<FixedOffset>) -> Option<String> {
    let list = node["timelineItems"]["nodes"].as_array()?;
    let mut best: Option<(DateTime<FixedOffset>, String)> = None;
    for ev in list {
        if ev.is_null() {
            continue;
        }
        let typename = ev["__typename"].as_str().unwrap_or_default();
        let is_labeled = typename == "LabeledEvent" || (typename.is_empty() && ev.get("label").is_some_and(Value::is_object));
        let is_ready = typename == "ReadyForReviewEvent" || (typename.is_empty() && !is_labeled);
        let matches = (!drafts && is_ready)
            || (!wanted_label.is_empty()
                && is_labeled
                && ev["label"]["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(wanted_label)));
        if !matches {
            continue;
        }
        let Some(ts) = ev["createdAt"].as_str() else { continue };
        let Ok(dt) = DateTime::parse_from_rfc3339(ts) else { continue };
        if dt > since && best.as_ref().is_none_or(|(prev, _)| dt > *prev) {
            best = Some((dt, ts.to_owned()));
        }
    }
    best.map(|(_, ts)| ts)
}

#[derive(Hash, PartialEq, Eq)]
enum CheckKey {
    Workflow(String, String, String),
    App(String, String),
}

fn is_newer_check_run(
    cand_id: u64,
    cand_ts: Option<DateTime<FixedOffset>>,
    prev_id: u64,
    prev_ts: Option<DateTime<FixedOffset>>,
) -> bool {
    if cand_id != prev_id {
        cand_id > prev_id
    } else {
        match (cand_ts, prev_ts) {
            (Some(c), Some(p)) => c >= p,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => true,
        }
    }
}

fn is_newer_status(
    cand_ts: Option<DateTime<FixedOffset>>,
    cand_id: &str,
    prev_ts: Option<DateTime<FixedOffset>>,
    prev_id: &str,
) -> bool {
    match (cand_ts, prev_ts) {
        (Some(c), Some(p)) if c != p => c > p,
        (Some(_), None) => true,
        (None, Some(_)) => false,
        _ => cand_id >= prev_id,
    }
}

/// Evaluates GraphQL `statusCheckRollup.contexts` and `checkSuites` for a commit into a `CheckSummary`.
///
/// Deduplicates `CheckRun`s by `(workflow.id, workflowRun.event, name)`, since two workflow files may share a name, for
/// workflow runs and `(app, name)` for external apps — keeping only the newest run per key, deduplicates
/// `StatusContext`s by `context` keeping the newest `createdAt`, and ignores empty queued `checkSuites`
/// (`workflowRun == null && checkRuns.totalCount == 0`) that never spawn runs.
pub fn evaluate_commit_checks(contexts: &[Value], suites: &[Value]) -> CheckSummary {
    let mut latest_runs: HashMap<CheckKey, (u64, Option<DateTime<FixedOffset>>, &Value)> = HashMap::new();
    let mut latest_statuses: HashMap<String, (Option<DateTime<FixedOffset>>, &str, &Value)> = HashMap::new();

    for node in contexts {
        if node.is_null() || !node.is_object() {
            continue;
        }
        let typename = node["__typename"].as_str().unwrap_or_default();
        let is_status = typename == "StatusContext" || (typename.is_empty() && node.get("context").is_some());
        let is_check_run = typename == "CheckRun" || (typename.is_empty() && !is_status && node.get("name").is_some());

        if is_check_run {
            let name = node["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("check").to_owned();
            let database_id = node["databaseId"].as_u64().unwrap_or(0);
            let ts = node["completedAt"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| node["startedAt"].as_str().filter(|s| !s.is_empty()))
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok());
            let key = if let Some(wf_run) = node.get("checkSuite").and_then(|s| s.get("workflowRun")).filter(|v| v.is_object()) {
                let workflow = &wf_run["workflow"];
                let workflow = workflow["id"].as_str().or_else(|| workflow["name"].as_str()).unwrap_or_default().to_owned();
                let wf_event = wf_run["event"].as_str().unwrap_or_default().to_owned();
                CheckKey::Workflow(workflow, wf_event, name)
            } else {
                let app = node.get("checkSuite").and_then(|s| s.get("app"));
                let app_key = app
                    .and_then(|a| a["databaseId"].as_u64())
                    .map(|id| id.to_string())
                    .or_else(|| app.and_then(|a| a["slug"].as_str()).filter(|s| !s.is_empty()).map(str::to_owned))
                    .unwrap_or_default();
                CheckKey::App(app_key, name)
            };
            match latest_runs.entry(key) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert((database_id, ts, node));
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let (prev_id, prev_ts, _) = *slot.get();
                    if is_newer_check_run(database_id, ts, prev_id, prev_ts) {
                        slot.insert((database_id, ts, node));
                    }
                }
            }
        } else if is_status {
            let context = node["context"].as_str().filter(|s| !s.is_empty()).unwrap_or("status").to_owned();
            let id = node["id"].as_str().unwrap_or_default();
            let ts = node["createdAt"].as_str().filter(|s| !s.is_empty()).and_then(|s| DateTime::parse_from_rfc3339(s).ok());
            match latest_statuses.entry(context) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert((ts, id, node));
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let (prev_ts, prev_id, _) = *slot.get();
                    if is_newer_status(ts, id, prev_ts, prev_id) {
                        slot.insert((ts, id, node));
                    }
                }
            }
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

    for suite in suites {
        if suite.is_null() || !suite.is_object() {
            continue;
        }
        let has_workflow_run = suite.get("workflowRun").is_some_and(|v| !v.is_null());
        let runs_count = suite["checkRuns"]["totalCount"].as_u64().unwrap_or(0);
        let status = suite["status"].as_str().unwrap_or_default().to_ascii_lowercase();
        let conclusion = suite["conclusion"].as_str().unwrap_or_default().to_ascii_lowercase();
        let incomplete = (has_workflow_run || runs_count > 0) && !status.is_empty() && status != "completed";
        let awaiting_approval = has_workflow_run && runs_count == 0 && conclusion == "action_required";
        if incomplete || awaiting_approval {
            pending += 1;
        }
    }

    for (_, _, run) in latest_runs.values() {
        let name = run["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("check").to_owned();
        let status = run["status"].as_str().unwrap_or_default().to_ascii_lowercase();
        let conclusion = run["conclusion"].as_str().unwrap_or_default().to_ascii_lowercase();
        observe_ts(run["completedAt"].as_str().filter(|s| !s.is_empty()).or_else(|| run["startedAt"].as_str()));
        if status != "completed" || conclusion.is_empty() {
            pending += 1;
            continue;
        }
        match conclusion.as_str() {
            "success" | "neutral" | "skipped" => passed += 1,
            "stale" => stale += 1,
            "failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure" => {
                let url = run["detailsUrl"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                let summary = run["summary"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| run["title"].as_str().filter(|s| !s.is_empty()))
                    .map(|s| truncate_chars(s, CHECK_SUMMARY_MAX_CHARS));
                failed.push(FailedCheck { name, conclusion, url, summary });
            }
            _ => pending += 1,
        }
    }

    for (context, (_, _, item)) in latest_statuses {
        let state = item["state"].as_str().unwrap_or_default().to_ascii_lowercase();
        observe_ts(item["createdAt"].as_str());
        match state.as_str() {
            "success" => passed += 1,
            "pending" | "expected" => pending += 1,
            "failure" | "error" => {
                let url = item["targetUrl"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                let summary = item["description"].as_str().filter(|s| !s.is_empty()).map(|s| truncate_chars(s, CHECK_SUMMARY_MAX_CHARS));
                failed.push(FailedCheck { name: context, conclusion: state, url, summary });
            }
            _ => pending += 1,
        }
    }

    failed.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.conclusion.cmp(&b.conclusion)));
    let total = passed + failed.len() + pending + stale;
    let latest_at = latest_dt.map(|(_, ts)| ts).unwrap_or_default();
    CheckSummary { total, passed, failed, pending, stale, latest_at }
}

const PR_OPENED_QUERY: &str = r#"
query($owner: String!, $name: String!, $after: String) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequests(first: 50, after: $after, states: [OPEN], orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo { hasNextPage endCursor }
      nodes {
        databaseId number title body url isDraft isCrossRepository headRefName headRefOid
        headRepository { nameWithOwner }
        baseRefName createdAt updatedAt mergedAt
        author { login }
        labels(first: 50) { nodes { name } }
        timelineItems(last: 25, itemTypes: [READY_FOR_REVIEW_EVENT, LABELED_EVENT]) {
          nodes {
            __typename
            ... on ReadyForReviewEvent { createdAt }
            ... on LabeledEvent { createdAt label { name } }
          }
        }
      }
    }
  }
}
"#;

const PR_CHECKS_LIST_QUERY: &str = r#"
query($owner: String!, $name: String!, $after: String) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequests(first: 50, after: $after, states: [OPEN], orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo { hasNextPage endCursor }
      nodes {
        id databaseId number title body url isDraft isCrossRepository headRefName headRefOid
        headRepository { nameWithOwner }
        baseRefName createdAt updatedAt mergedAt
        author { login }
        labels(first: 50) { nodes { name } }
        commits(last: 1) {
          nodes {
            commit {
              oid
              statusCheckRollup {
                state
                contexts {
                  checkRunCount
                  checkRunCountsByState { state count }
                  statusContextCount
                  statusContextCountsByState { state count }
                }
              }
            }
          }
        }
      }
    }
  }
}
"#;

const PR_CHECKS_DETAIL_QUERY: &str = r#"
query($ids: [ID!]!) {
  nodes(ids: $ids) {
    ... on PullRequest {
      id
      state
      number
      headRefOid
      commits(last: 1) {
        nodes {
          commit {
            oid
            statusCheckRollup {
              contexts(first: 100) {
                pageInfo { hasNextPage endCursor }
                nodes {
                  __typename
                  ... on CheckRun {
                    databaseId name status conclusion startedAt completedAt detailsUrl title summary
                    checkSuite {
                      app { databaseId slug }
                      workflowRun { event workflow { id name } }
                    }
                  }
                  ... on StatusContext {
                    id context state description targetUrl createdAt
                  }
                }
              }
            }
            checkSuites(last: 50) {
              nodes {
                status conclusion
                workflowRun { databaseId }
                checkRuns(first: 0) { totalCount }
              }
            }
          }
        }
      }
    }
  }
}
"#;

const COMMIT_CONTEXTS_QUERY: &str = r#"
query($owner: String!, $name: String!, $oid: GitObjectID!, $after: String) {
  repository(owner: $owner, name: $name) {
    object(oid: $oid) {
      ... on Commit {
        statusCheckRollup {
          contexts(first: 100, after: $after) {
            pageInfo { hasNextPage endCursor }
            nodes {
              __typename
              ... on CheckRun {
                databaseId name status conclusion startedAt completedAt detailsUrl title summary
                checkSuite {
                  app { databaseId slug }
                  workflowRun { event workflow { id name } }
                }
              }
              ... on StatusContext {
                id context state description targetUrl createdAt
              }
            }
          }
        }
      }
    }
  }
}
"#;

const PR_REVIEWS_QUERY: &str = r#"
query($owner: String!, $name: String!, $after: String) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequests(first: 50, after: $after, states: [OPEN], orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo { hasNextPage endCursor }
      nodes {
        databaseId number title body url isDraft isCrossRepository headRefName headRefOid
        headRepository { nameWithOwner }
        baseRefName createdAt updatedAt mergedAt
        author { login }
        labels(first: 50) { nodes { name } }
        reviews(last: 50) {
          nodes {
            databaseId state body url submittedAt authorAssociation authorCanPushToRepository
            author { __typename login }
          }
        }
      }
    }
  }
}
"#;

const PR_MERGED_QUERY: &str = r#"
query($owner: String!, $name: String!, $after: String) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequests(first: 50, after: $after, states: [MERGED], orderBy: { field: UPDATED_AT, direction: DESC }) {
      pageInfo { hasNextPage endCursor }
      nodes {
        databaseId number title body url isDraft isCrossRepository headRefName headRefOid
        headRepository { nameWithOwner }
        baseRefName createdAt updatedAt mergedAt
        author { login }
        labels(first: 50) { nodes { name } }
      }
    }
  }
}
"#;

const PR_SINGLE_QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequest(number: $number) {
      state databaseId number title body url isDraft isCrossRepository headRefName headRefOid
      headRepository { nameWithOwner }
      baseRefName createdAt updatedAt mergedAt
      author { login }
      labels(first: 50) { nodes { name } }
    }
  }
}
"#;

const PR_SINGLE_REVIEWS_QUERY: &str = r#"
query($owner: String!, $name: String!, $number: Int!) {
  repository(owner: $owner, name: $name) {
    nameWithOwner
    pullRequest(number: $number) {
      state databaseId number title body url isDraft isCrossRepository headRefName headRefOid
      headRepository { nameWithOwner }
      baseRefName createdAt updatedAt mergedAt
      author { login }
      labels(first: 50) { nodes { name } }
      reviews(last: 50) {
        nodes {
          databaseId state body url submittedAt authorAssociation authorCanPushToRepository
          author { __typename login }
        }
      }
    }
  }
}
"#;

struct ParsedReview {
    review: Review,
    association: String,
    author_can_push: bool,
    author_is_human: bool,
}

impl ParsedReview {
    fn is_trusted(&self) -> bool {
        is_trusted_reviewer(&self.association, self.author_can_push, self.author_is_human)
    }
}

fn parse_gql_review(item: &Value) -> Option<ParsedReview> {
    let id = item["databaseId"].as_u64()?;
    let state = item["state"].as_str()?.to_ascii_uppercase();
    let submitted_at = item["submittedAt"].as_str()?.to_owned();
    let author = item["author"]["login"].as_str().unwrap_or_default().to_owned();
    let author_typename = item["author"]["__typename"].as_str().unwrap_or_default();
    let author_is_human = if author_typename.is_empty() {
        !author.to_ascii_lowercase().ends_with("[bot]")
    } else {
        (author_typename.eq_ignore_ascii_case("User") || author_typename.eq_ignore_ascii_case("EnterpriseUserAccount"))
            && !author.to_ascii_lowercase().ends_with("[bot]")
    };
    let author_can_push = item["authorCanPushToRepository"].as_bool().unwrap_or(false);
    let body = item["body"].as_str().filter(|b| !b.is_empty()).map(str::to_owned);
    let url = item["url"].as_str().unwrap_or_default().to_owned();
    let association = item["authorAssociation"].as_str().unwrap_or_default().to_ascii_uppercase();
    Some(ParsedReview {
        review: Review { id, author, state, body, url, submitted_at, comments: vec![] },
        association,
        author_can_push,
        author_is_human,
    })
}

fn parse_gql_reviews(node: &Value) -> Vec<ParsedReview> {
    node["reviews"]["nodes"]
        .as_array()
        .map(|list| list.iter().filter(|v| !v.is_null()).filter_map(parse_gql_review).collect())
        .unwrap_or_default()
}

/// Computes each trusted reviewer's latest decisive review state (`CHANGES_REQUESTED` or `APPROVED`)
/// ordered by `(submittedAt, databaseId)`.
fn latest_reviewer_states(reviews: &[ParsedReview]) -> HashMap<String, (&'static str, DateTime<FixedOffset>, u64)> {
    let mut latest: HashMap<String, (&'static str, DateTime<FixedOffset>, u64)> = HashMap::new();
    for item in reviews {
        if !item.is_trusted() {
            continue;
        }
        let review = &item.review;
        let state = match review.state.as_str() {
            "CHANGES_REQUESTED" => "CHANGES_REQUESTED",
            "APPROVED" => "APPROVED",
            _ => continue,
        };
        let Ok(dt) = DateTime::parse_from_rfc3339(&review.submitted_at) else { continue };
        let reviewer = review.author.to_ascii_lowercase();
        if reviewer.is_empty() {
            continue;
        }
        match latest.entry(reviewer) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert((state, dt, review.id));
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                let (_, prev_dt, prev_id) = *slot.get();
                if (dt, review.id) > (prev_dt, prev_id) {
                    slot.insert((state, dt, review.id));
                }
            }
        }
    }
    latest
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

async fn fetch_pr_graphql(
    client: &Client,
    slug: &str,
    number: u64,
    include_reviews: bool,
) -> Result<Option<(PullRequest, String, Vec<ParsedReview>, Option<String>)>, Error> {
    let (owner, name) = split_slug(slug);
    let query = if include_reviews { PR_SINGLE_REVIEWS_QUERY } else { PR_SINGLE_QUERY };
    let data = match client.graphql(query, serde_json::json!({ "owner": owner, "name": name, "number": number })).await {
        Ok(data) => data,
        Err(Error::Answered { status: 404, .. }) => return Ok(None),
        Err(err) => return Err(err),
    };
    let repo_obj = match require_repository(&data, slug) {
        Ok(repo) => repo,
        Err(Error::Answered { status: 404, .. }) => return Ok(None),
        Err(err) => return Err(err),
    };
    let pr_node = &repo_obj["pullRequest"];
    if pr_node.is_null() || !pr_node.is_object() {
        return Ok(None);
    }
    let repo_nwo = repo_obj["nameWithOwner"].as_str().filter(|s| !s.is_empty());
    let state = pr_node["state"].as_str().unwrap_or_default().to_ascii_uppercase();
    let reviews = if include_reviews { parse_gql_reviews(pr_node) } else { vec![] };
    Ok(parse_gql_pr(slug, repo_nwo, pr_node).map(|pr| (pr, state, reviews, repo_nwo.map(str::to_owned))))
}

/// Reads one pull request's current state (`OPEN`, `CLOSED`, `MERGED`) and head commit SHA using
/// `PR_SINGLE_QUERY`. Answers `Ok(None)` when the PR or repository is gone (404), and `Err` on
/// transport, auth, or rate-limit errors.
pub async fn pr_head_state(token: &str, repo: &str, number: u64) -> Result<Option<(String, String)>, String> {
    let slug = parse_repo(repo)?;
    let client = Client::new(token);
    let fetched = fetch_pr_graphql(&client, &slug, number, false).await.map_err(|e| map_repo_error(&slug, e))?;
    Ok(fetched.map(|(pr, state, _, _)| (state, pr.head_sha)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RollupSnapshot {
    state: String,
    pending: u64,
    counts_sig: Vec<(String, u64)>,
}

fn parse_rollup_snapshot(commit: Option<&Value>) -> Option<RollupSnapshot> {
    let rollup = commit?.get("statusCheckRollup").filter(|v| v.is_object())?;
    let state = rollup["state"].as_str().filter(|s| !s.is_empty())?.to_ascii_uppercase();
    let mut pending = 0u64;
    let mut counts_sig: Vec<(String, u64)> = Vec::new();
    if let Some(ctxs) = rollup.get("contexts").filter(|v| v.is_object()) {
        if let Some(n) = ctxs["checkRunCount"].as_u64() {
            counts_sig.push(("cr_total".to_owned(), n));
        }
        if let Some(n) = ctxs["statusContextCount"].as_u64() {
            counts_sig.push(("sc_total".to_owned(), n));
        }
        if let Some(arr) = ctxs["checkRunCountsByState"].as_array() {
            for item in arr {
                let st = item["state"].as_str().unwrap_or_default().to_ascii_uppercase();
                let count = item["count"].as_u64().unwrap_or(0);
                if count == 0 || st.is_empty() {
                    continue;
                }
                if matches!(st.as_str(), "QUEUED" | "IN_PROGRESS" | "WAITING" | "PENDING" | "REQUESTED") {
                    pending = pending.saturating_add(count);
                }
                counts_sig.push((format!("cr:{st}"), count));
            }
        }
        if let Some(arr) = ctxs["statusContextCountsByState"].as_array() {
            for item in arr {
                let st = item["state"].as_str().unwrap_or_default().to_ascii_uppercase();
                let count = item["count"].as_u64().unwrap_or(0);
                if count == 0 || st.is_empty() {
                    continue;
                }
                if matches!(st.as_str(), "PENDING" | "EXPECTED") {
                    pending = pending.saturating_add(count);
                }
                counts_sig.push((format!("sc:{st}"), count));
            }
        }
    }
    counts_sig.sort();
    Some(RollupSnapshot { state, pending, counts_sig })
}

fn suites_have_pending(suites: &[Value]) -> bool {
    suites.iter().any(|suite| {
        if suite.is_null() || !suite.is_object() {
            return false;
        }
        let has_workflow_run = suite.get("workflowRun").is_some_and(|v| !v.is_null());
        let runs_count = suite["checkRuns"]["totalCount"].as_u64().unwrap_or(0);
        let status = suite["status"].as_str().unwrap_or_default().to_ascii_lowercase();
        let conclusion = suite["conclusion"].as_str().unwrap_or_default().to_ascii_lowercase();
        let incomplete = (has_workflow_run || runs_count > 0) && !status.is_empty() && status != "completed";
        let awaiting_approval = has_workflow_run && runs_count == 0 && conclusion == "action_required";
        incomplete || awaiting_approval
    })
}

fn contexts_have_pending(nodes: &[Value]) -> bool {
    nodes.iter().any(|node| {
        if node.is_null() || !node.is_object() {
            return false;
        }
        let typename = node["__typename"].as_str().unwrap_or_default();
        let is_status = typename == "StatusContext" || (typename.is_empty() && node.get("context").is_some());
        let is_check_run = typename == "CheckRun" || (typename.is_empty() && !is_status && node.get("name").is_some());
        if is_check_run {
            let status = node["status"].as_str().unwrap_or_default().to_ascii_lowercase();
            let conclusion = node["conclusion"].as_str().unwrap_or_default().to_ascii_lowercase();
            status != "completed" || conclusion.is_empty()
        } else if is_status {
            let state = node["state"].as_str().unwrap_or_default().to_ascii_lowercase();
            matches!(state.as_str(), "pending" | "expected")
        } else {
            false
        }
    })
}

#[derive(Clone, Debug)]
struct PendingContexts {
    head_sha: String,
    contexts: Vec<Value>,
    suites: Vec<Value>,
    cursor: String,
    pages_fetched: usize,
}

#[derive(Clone, Debug)]
struct ChecksCandidate {
    node_id: String,
    pr: PullRequest,
    rollup: Option<RollupSnapshot>,
    /// 0 means never checked or head_sha/rollup/counts changed since the last detail read.
    last_checked: u64,
    /// Set once a settled non-matching reading (`pending == 0`) finished; unchanged PRs skip normal
    /// rotation until `SETTLED_REREAD_SECS` (30 minutes) passes as a safety net.
    settled_at: Option<DateTime<Utc>>,
    /// Consecutive completed list cycles where this PR was not seen; prunes at 2 so a PR moving
    /// between list pages mid-cycle keeps its candidate entry and green fingerprint.
    missed_cycles: u8,
    /// Unfinished extra context pages carried over when `DETAIL_POINT_BUDGET` ran out mid-PR.
    pending_contexts: Option<PendingContexts>,
}

/// Persistent two-step check polling state for one workflow: list pagination cursor, full-cycle
/// open keys, rotating candidate pool, carried context pagination, and single-PR overload retries.
#[derive(Default, Clone, Debug)]
pub struct ChecksState {
    list_cursor: Option<String>,
    cycle_open_keys: HashSet<String>,
    cycle_node_ids: HashSet<String>,
    candidates: HashMap<String, ChecksCandidate>,
    retry_singles: VecDeque<String>,
    scan_tick: u64,
}

/// Result of one two-step `poll_pr_checks` pass.
#[derive(Clone, Debug, PartialEq)]
pub struct ChecksScan {
    /// PRs whose detail was read in this check and matched `ChecksPassed` or `ChecksFailed`.
    pub matches: Vec<PrMatch>,
    /// Match keys of PRs whose detail was read in this check and did NOT match (so cached green
    /// confirmation can clear immediately without waiting for the list cycle to finish).
    pub evaluated_non_matches: Vec<String>,
    /// Present when a full list cycle across all open PRs completed on this check. Holds every
    /// open PR match key still active across the cycle (including PRs that moved pages mid-cycle).
    pub cycle_open_keys: Option<HashSet<String>>,
    /// Non-overload error encountered on a later detail/context call after earlier PRs already ran;
    /// already-read matches are still returned alongside it.
    pub error: Option<String>,
}

fn rollup_priority(event: PrEvent, rollup_state: Option<&str>) -> u8 {
    let state = rollup_state.unwrap_or_default().to_ascii_uppercase();
    match event {
        PrEvent::ChecksPassed => match state.as_str() {
            "SUCCESS" => 0,
            "FAILURE" | "ERROR" => 1,
            _ => 2,
        },
        PrEvent::ChecksFailed => match state.as_str() {
            "FAILURE" | "ERROR" => 0,
            "SUCCESS" => 1,
            _ => 2,
        },
        _ => 2,
    }
}

/// Two-step GraphQL poller for `ChecksPassed` and `ChecksFailed`:
/// 1. One cheap list page (`first: 50`, 1 pt) collects open PRs, rollup states, and state counts,
///    applying draft, fork, base, label, and rollup filters before any detail query.
/// 2. Detail and extra context page reads share a fixed budget (`DETAIL_POINT_BUDGET = 4`):
///    confirming-green PRs and carried context pages run first, unchanged settled PRs wait 30m
///    before a safety-net re-read, paging stops as soon as a page has a pending check, overloaded
///    batches shrink to 1-PR retries next check, and partial detail errors keep already-read matches.
pub async fn poll_pr_checks(
    token: &str,
    query: &PrQuery<'_>,
    state: &mut ChecksState,
    confirming: &HashSet<String>,
    now: DateTime<Utc>,
    skip: &(dyn Fn(&str) -> bool + Sync),
    retry_keys: &[String],
) -> Result<ChecksScan, String> {
    if !matches!(query.event, PrEvent::ChecksPassed | PrEvent::ChecksFailed) {
        return Err(format!("poll_pr_checks only supports checks events, got {:?}", query.event));
    }
    let slug = parse_repo(query.repo)?;
    let since_dt = DateTime::parse_from_rfc3339(query.since).map_err(|e| format!("invalid GitHub watermark {:?}: {e}", query.since))?;
    let (owner, name) = split_slug(&slug);
    let client = Client::new(token);
    let map_err = |e: Error| map_repo_error(&slug, e);
    let retry_set: HashSet<&str> = retry_keys.iter().map(String::as_str).collect();
    state.scan_tick = state.scan_tick.saturating_add(1);
    let tick = state.scan_tick;
    let reread_cutoff = now - chrono::Duration::seconds(SETTLED_REREAD_SECS);

    // Step 1: one cheap list page (1 GraphQL point).
    let list_data = client
        .graphql(PR_CHECKS_LIST_QUERY, serde_json::json!({ "owner": owner, "name": name, "after": state.list_cursor }))
        .await
        .map_err(&map_err)?;
    let repo_obj = require_repository(&list_data, &slug).map_err(&map_err)?;
    let repo_nwo = repo_obj["nameWithOwner"].as_str();
    let conn = &repo_obj["pullRequests"];
    let Some(list_nodes) = conn["nodes"].as_array() else {
        return Err("GitHub sent a bad pull requests response".to_owned());
    };
    let mut evaluated_non_matches = Vec::new();
    for node in list_nodes {
        if node.is_null() {
            continue;
        }
        let Some(mut pr) = parse_gql_pr(&slug, repo_nwo, node) else { continue };
        let commit = node["commits"]["nodes"]
            .as_array()
            .and_then(|arr| arr.last())
            .and_then(|c| c.get("commit"))
            .filter(|v| v.is_object());
        if pr.head_sha.is_empty() {
            if let Some(oid) = commit.and_then(|c| c["oid"].as_str()).filter(|s| !s.is_empty()) {
                pr.head_sha = oid.to_owned();
            }
        }
        let node_id = node["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("PR_{}", pr.number));
        let rollup = parse_rollup_snapshot(commit);
        state.cycle_node_ids.insert(node_id.clone());
        if !pr.head_sha.is_empty() {
            state.cycle_open_keys.insert(pr_match_key(&slug, pr.number, query.event, &pr.head_sha, None));
        }
        let passes = pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, true)
            && !pr.head_sha.is_empty()
            && rollup.is_some();
        if passes {
            match state.candidates.get_mut(&node_id) {
                Some(existing) if existing.pr.head_sha == pr.head_sha && existing.rollup == rollup => {
                    existing.pr = pr;
                    existing.missed_cycles = 0;
                }
                Some(existing) => {
                    if existing.pr.head_sha != pr.head_sha {
                        evaluated_non_matches.push(pr_match_key(&slug, existing.pr.number, query.event, &existing.pr.head_sha, None));
                    }
                    existing.pr = pr;
                    existing.rollup = rollup;
                    existing.last_checked = 0;
                    existing.settled_at = None;
                    existing.missed_cycles = 0;
                    existing.pending_contexts = None;
                }
                None => {
                    state.candidates.insert(
                        node_id.clone(),
                        ChecksCandidate {
                            node_id,
                            pr,
                            rollup,
                            last_checked: 0,
                            settled_at: None,
                            missed_cycles: 0,
                            pending_contexts: None,
                        },
                    );
                }
            }
        } else if let Some(removed) = state.candidates.remove(&node_id) {
            evaluated_non_matches.push(pr_match_key(&slug, removed.pr.number, query.event, &removed.pr.head_sha, None));
        }
    }
    let has_next = conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
    let end_cursor = conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let mut cycle_open_keys = if has_next && end_cursor.is_some() {
        state.list_cursor = end_cursor;
        None
    } else {
        state.list_cursor = None;
        for (id, cand) in state.candidates.iter_mut() {
            if state.cycle_node_ids.contains(id) {
                cand.missed_cycles = 0;
            } else {
                cand.missed_cycles = cand.missed_cycles.saturating_add(1);
            }
        }
        state.candidates.retain(|_, cand| cand.missed_cycles < 2);
        state.retry_singles.retain(|id| state.candidates.contains_key(id));
        let mut live_keys = std::mem::take(&mut state.cycle_open_keys);
        for cand in state.candidates.values() {
            if !cand.pr.head_sha.is_empty() {
                live_keys.insert(pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None));
            }
        }
        state.cycle_node_ids.clear();
        Some(live_keys)
    };

    // Step 2: detail + extra context reads sharing DETAIL_POINT_BUDGET.
    let mut matched = Vec::new();
    let mut partial_error: Option<String> = None;
    let mut budget_left = DETAIL_POINT_BUDGET;
    let mut checked_this_tick: HashSet<String> = HashSet::new();

    let is_eligible = |cand: &ChecksCandidate| -> bool {
        pr_matches_filters(&cand.pr, query.base, query.label, query.drafts, query.forks, true)
            && !cand.pr.head_sha.is_empty()
            && cand.rollup.is_some()
            && !skip(&pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None))
    };

    let finish_candidate = |cand_id: &str,
                            cand_pr: PullRequest,
                            key: String,
                            contexts: &[Value],
                            suites: &[Value],
                            state: &mut ChecksState,
                            matched: &mut Vec<PrMatch>,
                            evaluated_non_matches: &mut Vec<String>| {
        let summary = evaluate_commit_checks(contexts, suites);
        if summary.total == 0 || summary.pending > 0 {
            if let Some(slot) = state.candidates.get_mut(cand_id) {
                slot.settled_at = None;
                slot.pending_contexts = None;
            }
            evaluated_non_matches.push(key);
            return;
        }
        let is_retry = retry_set.contains(key.as_str());
        let after_since = DateTime::parse_from_rfc3339(&summary.latest_at).is_ok_and(|dt| dt > since_dt);
        let ok = match query.event {
            PrEvent::ChecksPassed => summary.failed.is_empty() && summary.stale == 0 && (after_since || is_retry),
            PrEvent::ChecksFailed => !summary.failed.is_empty() && (after_since || is_retry),
            _ => false,
        };
        if ok {
            if let Some(slot) = state.candidates.get_mut(cand_id) {
                slot.settled_at = None;
                slot.pending_contexts = None;
            }
            let matched_at = if summary.latest_at.is_empty() { cand_pr.updated_at.clone() } else { summary.latest_at.clone() };
            matched.push(PrMatch { event: query.event, pr: cand_pr, checks: Some(summary), review: None, matched_at });
        } else {
            if let Some(slot) = state.candidates.get_mut(cand_id) {
                slot.settled_at = Some(now);
                slot.pending_contexts = None;
            }
            evaluated_non_matches.push(key);
        }
    };

    // Step 2a: Resume unfinished multi-page commit contexts carried from the previous check.
    let mut carried_ids: Vec<(bool, u64, String)> = state
        .candidates
        .values()
        .filter(|cand| cand.pending_contexts.is_some() && is_eligible(cand))
        .map(|cand| {
            let key = pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None);
            (!confirming.contains(&key), cand.pr.number, cand.node_id.clone())
        })
        .collect();
    carried_ids.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    for (_, _, node_id) in carried_ids {
        if budget_left == 0 || partial_error.is_some() {
            break;
        }
        let Some(mut cand) = state.candidates.get(&node_id).cloned() else { continue };
        let Some(mut pending_ctx) = cand.pending_contexts.take() else { continue };
        if pending_ctx.head_sha != cand.pr.head_sha {
            if let Some(slot) = state.candidates.get_mut(&node_id) {
                slot.pending_contexts = None;
            }
            continue;
        }
        checked_this_tick.insert(node_id.clone());
        if let Some(slot) = state.candidates.get_mut(&node_id) {
            slot.last_checked = tick;
        }
        let key = pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None);
        let mut saw_pending = false;
        let mut overloaded = false;
        let mut done = false;
        while pending_ctx.pages_fetched < CONTEXT_PAGES_MAX {
            if budget_left == 0 {
                break;
            }
            budget_left -= 1;
            match client
                .graphql(
                    COMMIT_CONTEXTS_QUERY,
                    serde_json::json!({ "owner": owner, "name": name, "oid": pending_ctx.head_sha, "after": pending_ctx.cursor }),
                )
                .await
            {
                Ok(more_data) => {
                    let more_repo = match require_repository(&more_data, &slug) {
                        Ok(r) => r,
                        Err(err) => {
                            partial_error = Some(map_err(err));
                            break;
                        }
                    };
                    let more_conn = &more_repo["object"]["statusCheckRollup"]["contexts"];
                    let more_nodes = more_conn["nodes"].as_array().cloned().unwrap_or_default();
                    if contexts_have_pending(&more_nodes) {
                        saw_pending = true;
                        break;
                    }
                    pending_ctx.contexts.extend(more_nodes);
                    pending_ctx.pages_fetched += 1;
                    let has_more = more_conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
                    let next_cur = more_conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                    if !has_more || next_cur.is_none() || pending_ctx.pages_fetched >= CONTEXT_PAGES_MAX {
                        done = true;
                        break;
                    }
                    pending_ctx.cursor = next_cur.unwrap();
                }
                Err(err) if is_detail_overload(&err) => {
                    overloaded = true;
                    break;
                }
                Err(err) => {
                    partial_error = Some(map_err(err));
                    break;
                }
            }
        }
        if saw_pending {
            if let Some(slot) = state.candidates.get_mut(&node_id) {
                slot.settled_at = None;
                slot.pending_contexts = None;
            }
            evaluated_non_matches.push(key);
        } else if done {
            finish_candidate(&node_id, cand.pr, key, &pending_ctx.contexts, &pending_ctx.suites, state, &mut matched, &mut evaluated_non_matches);
        } else if !overloaded && partial_error.is_none() {
            if let Some(slot) = state.candidates.get_mut(&node_id) {
                slot.pending_contexts = Some(pending_ctx);
            }
        } else if let Some(slot) = state.candidates.get_mut(&node_id) {
            slot.pending_contexts = None;
        }
    }

    // Step 2b: Detail batches (starting with 1-by-1 retries of overloaded batches, then prioritized rotation).
    while budget_left >= 1 && partial_error.is_none() {
        let (batch_ids, is_single_retry) = {
            let mut single: Option<String> = None;
            let mut idx = 0usize;
            while idx < state.retry_singles.len() {
                let id = &state.retry_singles[idx];
                if checked_this_tick.contains(id) {
                    idx += 1;
                    continue;
                }
                let id = state.retry_singles.remove(idx).unwrap();
                if state.candidates.get(&id).is_some_and(&is_eligible) {
                    single = Some(id);
                    break;
                }
            }
            if let Some(id) = single {
                budget_left -= 1;
                checked_this_tick.insert(id.clone());
                if let Some(cand) = state.candidates.get_mut(&id) {
                    cand.last_checked = tick;
                }
                (vec![id], true)
            } else {
                let queued_singles: HashSet<&str> = state.retry_singles.iter().map(String::as_str).collect();
                let mut eligible_ids: Vec<(u8, bool, u64, u8, u64, String)> = state
                    .candidates
                    .values()
                    .filter(|cand| !checked_this_tick.contains(&cand.node_id) && !queued_singles.contains(cand.node_id.as_str()) && is_eligible(cand))
                    .filter_map(|cand| {
                        let key = pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None);
                        let is_confirming = confirming.contains(&key);
                        let (tier, pending_nonzero, order_key, prio) = if is_confirming {
                            (0u8, false, cand.last_checked, 0u8)
                        } else if cand.last_checked == 0 {
                            (
                                1u8,
                                cand.rollup.as_ref().is_some_and(|r| r.pending > 0),
                                0u64,
                                rollup_priority(query.event, cand.rollup.as_ref().map(|r| r.state.as_str())),
                            )
                        } else if let Some(settled_at) = cand.settled_at {
                            if settled_at > reread_cutoff {
                                return None;
                            }
                            (
                                3u8,
                                cand.rollup.as_ref().is_some_and(|r| r.pending > 0),
                                settled_at.timestamp().max(0) as u64,
                                rollup_priority(query.event, cand.rollup.as_ref().map(|r| r.state.as_str())),
                            )
                        } else {
                            (
                                2u8,
                                cand.rollup.as_ref().is_some_and(|r| r.pending > 0),
                                cand.last_checked,
                                rollup_priority(query.event, cand.rollup.as_ref().map(|r| r.state.as_str())),
                            )
                        };
                        Some((tier, pending_nonzero, order_key, prio, cand.pr.number, cand.node_id.clone()))
                    })
                    .collect();
                if eligible_ids.is_empty() {
                    break;
                }
                eligible_ids.sort_by(|a, b| (a.0, a.1, a.2, a.3, a.4).cmp(&(b.0, b.1, b.2, b.3, b.4)));
                let take = if budget_left == 1 { 1 } else { DETAIL_BATCH_SIZE }.min(eligible_ids.len());
                let cost = if take <= 1 { 1 } else { 2 };
                budget_left -= cost;
                let batch: Vec<String> = eligible_ids.into_iter().take(take).map(|(_, _, _, _, _, id)| id).collect();
                for id in &batch {
                    checked_this_tick.insert(id.clone());
                    if let Some(cand) = state.candidates.get_mut(id) {
                        cand.last_checked = tick;
                    }
                }
                (batch, false)
            }
        };

        let detail_res = client.graphql_nodes(PR_CHECKS_DETAIL_QUERY, serde_json::json!({ "ids": batch_ids })).await;
        let data = match detail_res {
            Ok(data) => data,
            Err(err) if is_detail_overload(&err) => {
                if !is_single_retry && batch_ids.len() > 1 {
                    for id in batch_ids {
                        if !state.retry_singles.iter().any(|existing| existing == &id) {
                            state.retry_singles.push_back(id);
                        }
                    }
                }
                continue;
            }
            Err(err) => {
                partial_error = Some(map_err(err));
                break;
            }
        };
        let Some(nodes) = data["nodes"].as_array() else {
            partial_error = Some("GitHub sent a bad pull request detail response".to_owned());
            break;
        };
        for (idx, node) in nodes.iter().enumerate() {
            if node.is_null() || !node.is_object() {
                if let Some(missing_id) = batch_ids.get(idx) {
                    if let Some(removed) = state.candidates.remove(missing_id) {
                        evaluated_non_matches.push(pr_match_key(&slug, removed.pr.number, query.event, &removed.pr.head_sha, None));
                    }
                }
                continue;
            }
            let node_id = node["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .or_else(|| batch_ids.get(idx).cloned());
            let Some(node_id) = node_id else { continue };
            let Some(mut cand) = state.candidates.get(&node_id).cloned() else { continue };
            let old_key = pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None);

            let pr_state = node["state"].as_str().unwrap_or("OPEN").to_ascii_uppercase();
            if pr_state != "OPEN" {
                evaluated_non_matches.push(old_key);
                state.candidates.remove(&node_id);
                continue;
            }
            // Refresh open presence so a PR that moved between list pages mid-cycle stays live.
            state.cycle_node_ids.insert(node_id.clone());
            if let Some(slot) = state.candidates.get_mut(&node_id) {
                slot.missed_cycles = 0;
            }
            let commit = node["commits"]["nodes"]
                .as_array()
                .and_then(|arr| arr.last())
                .and_then(|c| c.get("commit"))
                .filter(|v| v.is_object());
            let Some(commit) = commit else {
                evaluated_non_matches.push(old_key);
                continue;
            };
            let latest_sha = node["headRefOid"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| commit["oid"].as_str().filter(|s| !s.is_empty()));
            if let Some(new_sha) = latest_sha.filter(|s| *s != cand.pr.head_sha) {
                evaluated_non_matches.push(old_key);
                cand.pr.head_sha = new_sha.to_owned();
                let new_key = pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None);
                if let Some(keys) = cycle_open_keys.as_mut() {
                    keys.insert(new_key.clone());
                } else {
                    state.cycle_open_keys.insert(new_key.clone());
                }
                if let Some(slot) = state.candidates.get_mut(&node_id) {
                    slot.pr.head_sha = cand.pr.head_sha.clone();
                    slot.pending_contexts = None;
                    slot.settled_at = None;
                }
                if skip(&new_key) {
                    continue;
                }
            }
            let key = pr_match_key(&slug, cand.pr.number, query.event, &cand.pr.head_sha, None);
            if let Some(keys) = cycle_open_keys.as_mut() {
                keys.insert(key.clone());
            } else {
                state.cycle_open_keys.insert(key.clone());
            }
            let ctx_conn = &commit["statusCheckRollup"]["contexts"];
            let mut contexts: Vec<Value> = ctx_conn["nodes"].as_array().cloned().unwrap_or_default();
            let suites: Vec<Value> = commit["checkSuites"]["nodes"].as_array().cloned().unwrap_or_default();

            let mut ctx_has_next = ctx_conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
            let mut ctx_cursor = ctx_conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            let mut ctx_pages = 1usize;
            let commit_oid = commit["oid"].as_str().filter(|s| !s.is_empty()).unwrap_or(&cand.pr.head_sha).to_owned();

            // Stop paging immediately if page 1 or suites already show a pending check.
            if ctx_has_next && (suites_have_pending(&suites) || contexts_have_pending(&contexts)) {
                if let Some(slot) = state.candidates.get_mut(&node_id) {
                    slot.settled_at = None;
                    slot.pending_contexts = None;
                }
                evaluated_non_matches.push(key);
                continue;
            }

            let mut saw_pending = false;
            let mut ctx_overloaded = false;
            let mut carried = false;
            while ctx_has_next && ctx_pages < CONTEXT_PAGES_MAX {
                let Some(next_after) = ctx_cursor.take() else { break };
                if budget_left == 0 {
                    if let Some(slot) = state.candidates.get_mut(&node_id) {
                        slot.pending_contexts = Some(PendingContexts {
                            head_sha: cand.pr.head_sha.clone(),
                            contexts: std::mem::take(&mut contexts),
                            suites: suites.clone(),
                            cursor: next_after,
                            pages_fetched: ctx_pages,
                        });
                    }
                    carried = true;
                    break;
                }
                budget_left -= 1;
                match client
                    .graphql(
                        COMMIT_CONTEXTS_QUERY,
                        serde_json::json!({ "owner": owner, "name": name, "oid": commit_oid, "after": next_after }),
                    )
                    .await
                {
                    Ok(more_data) => {
                        let more_repo = match require_repository(&more_data, &slug) {
                            Ok(r) => r,
                            Err(err) => {
                                partial_error = Some(map_err(err));
                                break;
                            }
                        };
                        let more_conn = &more_repo["object"]["statusCheckRollup"]["contexts"];
                        let more_nodes = more_conn["nodes"].as_array().cloned().unwrap_or_default();
                        if contexts_have_pending(&more_nodes) {
                            saw_pending = true;
                            break;
                        }
                        contexts.extend(more_nodes);
                        ctx_has_next = more_conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
                        ctx_cursor = more_conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                        ctx_pages += 1;
                    }
                    Err(err) if is_detail_overload(&err) => {
                        ctx_overloaded = true;
                        break;
                    }
                    Err(err) => {
                        partial_error = Some(map_err(err));
                        break;
                    }
                }
            }
            if carried || ctx_overloaded || partial_error.is_some() {
                if partial_error.is_some() {
                    break;
                }
                continue;
            }
            if saw_pending {
                if let Some(slot) = state.candidates.get_mut(&node_id) {
                    slot.settled_at = None;
                    slot.pending_contexts = None;
                }
                evaluated_non_matches.push(key);
                continue;
            }

            finish_candidate(&node_id, cand.pr, key, &contexts, &suites, state, &mut matched, &mut evaluated_non_matches);
        }
    }

    matched.sort_by(|a, b| {
        let ta = DateTime::parse_from_rfc3339(&a.matched_at).ok();
        let tb = DateTime::parse_from_rfc3339(&b.matched_at).ok();
        ta.cmp(&tb).then_with(|| a.pr.number.cmp(&b.pr.number))
    });
    Ok(ChecksScan { matches: matched, evaluated_non_matches, cycle_open_keys, error: partial_error })
}

/// Polls pull requests in `query.repo` for `query.event` over GitHub GraphQL, applying `base`, `label`,
/// `drafts`, `forks`, and `since` filters, resuming truncated scans from `after`, honoring `skip`, and
/// retrying released keys in `retry_keys`.
pub async fn poll_prs(
    token: &str,
    query: &PrQuery<'_>,
    after: Option<&str>,
    skip: &(dyn Fn(&str) -> bool + Sync),
    retry_keys: &[String],
) -> Result<PrScan, String> {
    let slug = parse_repo(query.repo)?;
    let since_dt = DateTime::parse_from_rfc3339(query.since).map_err(|e| format!("invalid GitHub watermark {:?}: {e}", query.since))?;
    let wanted_label = query.label.trim();
    let (owner, name) = split_slug(&slug);
    let client = Client::new(token);
    let map_err = |e: Error| map_repo_error(&slug, e);
    let key_prefix = format!("{PR_KEY_PREFIX}{}#", slug.to_ascii_lowercase());
    let mut matched = Vec::new();
    let mut stale_retry_keys = Vec::new();
    let mut cursor = after.map(str::to_owned);
    let mut truncated = false;
    let mut next_cursor = None;

    match query.event {
        PrEvent::Opened => {
            let mut seen_numbers = HashSet::new();
            let mut matched_numbers = HashSet::new();
            for page in 1..=PR_PAGES {
                let data = client
                    .graphql(PR_OPENED_QUERY, serde_json::json!({ "owner": owner, "name": name, "after": cursor }))
                    .await
                    .map_err(&map_err)?;
                let repo_obj = require_repository(&data, &slug).map_err(&map_err)?;
                let repo_nwo = repo_obj["nameWithOwner"].as_str();
                let conn = &repo_obj["pullRequests"];
                let Some(nodes) = conn["nodes"].as_array() else {
                    return Err("GitHub sent a bad pull requests response".to_owned());
                };
                let mut reached_since = false;
                for node in nodes {
                    if node.is_null() {
                        continue;
                    }
                    let Some(pr) = parse_gql_pr(&slug, repo_nwo, node) else { continue };
                    let Ok(updated_dt) = DateTime::parse_from_rfc3339(&pr.updated_at) else { continue };
                    if updated_dt <= since_dt {
                        reached_since = true;
                        break;
                    }
                    if !seen_numbers.insert(pr.number) || !pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, true) {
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
                        gql_pr_open_event_after(node, query.drafts, wanted_label, since_dt)
                    } else {
                        None
                    };
                    if let Some(matched_at) = matched_at {
                        matched_numbers.insert(pr.number);
                        matched.push(PrMatch { event: PrEvent::Opened, pr, checks: None, review: None, matched_at });
                    }
                }
                if reached_since {
                    break;
                }
                let has_next = conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
                let end_cursor = conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                if !has_next || end_cursor.is_none() {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                    next_cursor = end_cursor;
                    break;
                }
                cursor = end_cursor;
            }
            for rk in retry_keys {
                let Some(rest) = rk.strip_prefix(&key_prefix) else { continue };
                let Some(num_str) = rest.strip_suffix(":opened") else { continue };
                let Ok(number) = num_str.parse::<u64>() else { continue };
                if matched_numbers.contains(&number) || skip(rk) {
                    continue;
                }
                if let Some((pr, state, _, _)) = fetch_pr_graphql(&client, &slug, number, false).await.map_err(&map_err)? {
                    if state == "OPEN" && pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, true) {
                        matched_numbers.insert(pr.number);
                        let matched_at = pr.created_at.clone();
                        matched.push(PrMatch { event: PrEvent::Opened, pr, checks: None, review: None, matched_at });
                    } else {
                        stale_retry_keys.push(rk.clone());
                    }
                } else {
                    stale_retry_keys.push(rk.clone());
                }
            }
        }
        PrEvent::ChecksPassed | PrEvent::ChecksFailed => {
            return Err("poll_prs does not handle check events; use poll_pr_checks".to_owned());
        }
        PrEvent::ChangesRequested | PrEvent::Approved => {
            let target_state = if query.event == PrEvent::ChangesRequested { "CHANGES_REQUESTED" } else { "APPROVED" };
            let mut seen_numbers = HashSet::new();
            let mut seen_keys = HashSet::new();
            for page in 1..=PR_PAGES {
                let data = client
                    .graphql(PR_REVIEWS_QUERY, serde_json::json!({ "owner": owner, "name": name, "after": cursor }))
                    .await
                    .map_err(&map_err)?;
                let repo_obj = require_repository(&data, &slug).map_err(&map_err)?;
                let repo_nwo = repo_obj["nameWithOwner"].as_str();
                let conn = &repo_obj["pullRequests"];
                let Some(nodes) = conn["nodes"].as_array() else {
                    return Err("GitHub sent a bad pull requests response".to_owned());
                };
                let mut reached_since = false;
                for node in nodes {
                    if node.is_null() {
                        continue;
                    }
                    let Some(pr) = parse_gql_pr(&slug, repo_nwo, node) else { continue };
                    let Ok(updated_dt) = DateTime::parse_from_rfc3339(&pr.updated_at) else { continue };
                    if updated_dt <= since_dt {
                        reached_since = true;
                        break;
                    }
                    if !seen_numbers.insert(pr.number) || !pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, true) {
                        continue;
                    }
                    let reviews = parse_gql_reviews(node);
                    let latest_by_reviewer = latest_reviewer_states(&reviews);
                    let mut seen_reviews = HashSet::new();
                    for parsed in reviews {
                        let trusted = parsed.is_trusted();
                        let mut review = parsed.review;
                        if !seen_reviews.insert(review.id) || review.state != target_state || !trusted {
                            continue;
                        }
                        let reviewer = review.author.to_ascii_lowercase();
                        if !latest_by_reviewer.get(&reviewer).is_some_and(|(st, _, _)| *st == target_state) {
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
                        let rest_repo = repo_nwo.filter(|s| !s.is_empty()).unwrap_or(&slug);
                        review.comments = fetch_review_comments(&client, rest_repo, pr.number, review.id).await.map_err(&map_err)?;
                        let matched_at = review.submitted_at.clone();
                        matched.push(PrMatch { event: query.event, pr: pr.clone(), checks: None, review: Some(review), matched_at });
                    }
                }
                if reached_since {
                    break;
                }
                let has_next = conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
                let end_cursor = conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                if !has_next || end_cursor.is_none() {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                    next_cursor = end_cursor;
                    break;
                }
                cursor = end_cursor;
            }
            for rk in retry_keys {
                let Some(rest) = rk.strip_prefix(&key_prefix) else { continue };
                let Some((num_str, rev_str)) = rest.split_once(":review:") else { continue };
                let (Ok(number), Ok(review_id)) = (num_str.parse::<u64>(), rev_str.parse::<u64>()) else { continue };
                if seen_keys.contains(rk.as_str()) || skip(rk) {
                    continue;
                }
                let Some((pr, state, reviews, repo_nwo)) = fetch_pr_graphql(&client, &slug, number, true).await.map_err(&map_err)? else {
                    stale_retry_keys.push(rk.clone());
                    continue;
                };
                if state != "OPEN" || !pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, true) {
                    stale_retry_keys.push(rk.clone());
                    continue;
                }
                let latest_by_reviewer = latest_reviewer_states(&reviews);
                let Some(parsed) = reviews.into_iter().find(|r| r.review.id == review_id) else {
                    stale_retry_keys.push(rk.clone());
                    continue;
                };
                let trusted = parsed.is_trusted();
                let mut review = parsed.review;
                if review.state != target_state || !trusted {
                    stale_retry_keys.push(rk.clone());
                    continue;
                }
                let reviewer = review.author.to_ascii_lowercase();
                if !latest_by_reviewer.get(&reviewer).is_some_and(|(st, _, _)| *st == target_state) {
                    stale_retry_keys.push(rk.clone());
                    continue;
                }
                review.comments = fetch_review_comments(&client, repo_nwo.as_deref().unwrap_or(&slug), number, review.id).await.map_err(&map_err)?;
                seen_keys.insert(rk.clone());
                let matched_at = review.submitted_at.clone();
                matched.push(PrMatch { event: query.event, pr, checks: None, review: Some(review), matched_at });
            }
        }
        PrEvent::Merged => {
            let mut seen_numbers = HashSet::new();
            let mut matched_numbers = HashSet::new();
            for page in 1..=PR_PAGES {
                let data = client
                    .graphql(PR_MERGED_QUERY, serde_json::json!({ "owner": owner, "name": name, "after": cursor }))
                    .await
                    .map_err(&map_err)?;
                let repo_obj = require_repository(&data, &slug).map_err(&map_err)?;
                let repo_nwo = repo_obj["nameWithOwner"].as_str();
                let conn = &repo_obj["pullRequests"];
                let Some(nodes) = conn["nodes"].as_array() else {
                    return Err("GitHub sent a bad pull requests response".to_owned());
                };
                let mut reached_since = false;
                for node in nodes {
                    if node.is_null() {
                        continue;
                    }
                    let Some(pr) = parse_gql_pr(&slug, repo_nwo, node) else { continue };
                    let Ok(updated_dt) = DateTime::parse_from_rfc3339(&pr.updated_at) else { continue };
                    if updated_dt <= since_dt {
                        reached_since = true;
                        break;
                    }
                    if !seen_numbers.insert(pr.number) {
                        continue;
                    }
                    let Some(merged_at) = pr.merged_at.clone() else { continue };
                    let Ok(merged_dt) = DateTime::parse_from_rfc3339(&merged_at) else { continue };
                    if merged_dt <= since_dt || !pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, false) {
                        continue;
                    }
                    let key = pr_match_key(&slug, pr.number, PrEvent::Merged, "", None);
                    if skip(&key) {
                        continue;
                    }
                    matched_numbers.insert(pr.number);
                    matched.push(PrMatch { event: PrEvent::Merged, pr, checks: None, review: None, matched_at: merged_at });
                }
                if reached_since {
                    break;
                }
                let has_next = conn["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false);
                let end_cursor = conn["pageInfo"]["endCursor"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
                if !has_next || end_cursor.is_none() {
                    break;
                }
                if page == PR_PAGES {
                    truncated = true;
                    next_cursor = end_cursor;
                    break;
                }
                cursor = end_cursor;
            }
            for rk in retry_keys {
                let Some(rest) = rk.strip_prefix(&key_prefix) else { continue };
                let Some(num_str) = rest.strip_suffix(":merged") else { continue };
                let Ok(number) = num_str.parse::<u64>() else { continue };
                if matched_numbers.contains(&number) || skip(rk) {
                    continue;
                }
                if let Some((pr, _, _, _)) = fetch_pr_graphql(&client, &slug, number, false).await.map_err(&map_err)? {
                    if let Some(merged_at) = pr.merged_at.clone() {
                        if pr_matches_filters(&pr, query.base, query.label, query.drafts, query.forks, false) {
                            matched_numbers.insert(pr.number);
                            matched.push(PrMatch { event: PrEvent::Merged, pr, checks: None, review: None, matched_at: merged_at });
                        } else {
                            stale_retry_keys.push(rk.clone());
                        }
                    } else {
                        stale_retry_keys.push(rk.clone());
                    }
                } else {
                    stale_retry_keys.push(rk.clone());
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
    Ok(PrScan { matches: matched, truncated, next_cursor, stale_retry_keys })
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

    fn read_http_request(stream: &mut std::net::TcpStream) -> Option<(String, Value)> {
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = std::io::Read::read(stream, &mut chunk).ok()?;
            if n == 0 {
                return None;
            }
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let header_str = String::from_utf8_lossy(&raw[..header_end]);
        let target = header_str.lines().next().unwrap_or_default().split_whitespace().nth(1).unwrap_or_default().to_owned();
        let content_len = header_str
            .lines()
            .find_map(|line| {
                let (k, v) = line.split_once(':')?;
                k.eq_ignore_ascii_case("content-length").then(|| v.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        while raw.len() < header_end + content_len {
            let n = std::io::Read::read(stream, &mut chunk).ok()?;
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
        }
        let body_bytes = &raw[header_end..raw.len().min(header_end + content_len)];
        let body = if body_bytes.is_empty() { Value::Null } else { serde_json::from_slice(body_bytes).unwrap_or(Value::Null) };
        Some((target, body))
    }

    fn spawn_mock_github<F>(handler: F) -> (String, std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>)
    where
        F: Fn(&str, &Value) -> MockResponse + Send + Sync + 'static,
    {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Value)>::new()));
        let seen_bg = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let Some((target, req_body)) = read_http_request(&mut stream) else { continue };
                seen_bg.lock().unwrap().push((target.clone(), req_body.clone()));
                let resp = handler(&target, &req_body);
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

    fn gh_issue_rest_json(number: u64, title: &str, created_at: &str, labels: &[&str], is_pr: bool) -> Value {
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

    fn gql_issue_node(number: u64, title: &str, created_at: &str, updated_at: &str, labels: &[&str], labeled_events: &[(&str, &str)]) -> Value {
        serde_json::json!({
            "databaseId": 1000 + number,
            "number": number,
            "title": title,
            "body": format!("Body of #{number}"),
            "url": format!("https://github.com/acme/app/issues/{number}"),
            "author": { "login": "alice" },
            "labels": { "nodes": labels.iter().map(|l| serde_json::json!({ "name": l })).collect::<Vec<_>>() },
            "createdAt": created_at,
            "updatedAt": updated_at,
            "timelineItems": {
                "nodes": labeled_events.iter().map(|(label, at)| serde_json::json!({
                    "createdAt": at,
                    "label": { "name": label }
                })).collect::<Vec<_>>()
            }
        })
    }

    fn gql_pr_node(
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
            "id": format!("PR_{number}"),
            "databaseId": 5000 + number,
            "number": number,
            "state": state,
            "title": title,
            "body": format!("PR body #{number}"),
            "url": format!("https://github.com/acme/app/pull/{number}"),
            "author": { "login": "alice" },
            "isDraft": draft,
            "headRefName": head_ref,
            "headRefOid": head_sha,
            "headRepository": { "nameWithOwner": "acme/app" },
            "baseRefName": base_ref,
            "labels": { "nodes": labels.iter().map(|l| serde_json::json!({ "name": l })).collect::<Vec<_>>() },
            "createdAt": created_at,
            "updatedAt": updated_at,
            "mergedAt": merged_at,
        })
    }

    fn gql_workflow_check_run(
        id: u64,
        name: &str,
        wf_name: &str,
        wf_event: &str,
        status: &str,
        conclusion: Option<&str>,
        completed_at: Option<&str>,
        started_at: Option<&str>,
        summary: Option<&str>,
    ) -> Value {
        serde_json::json!({
            "__typename": "CheckRun",
            "databaseId": id,
            "name": name,
            "status": status,
            "conclusion": conclusion,
            "startedAt": started_at,
            "completedAt": completed_at,
            "detailsUrl": format!("https://github.com/acme/app/runs/{id}"),
            "title": summary,
            "summary": summary,
            "checkSuite": {
                "app": { "databaseId": 15368, "slug": "github-actions" },
                "workflowRun": { "event": wf_event, "workflow": { "name": wf_name } }
            }
        })
    }

    fn gql_app_check_run(
        id: u64,
        name: &str,
        app_id: u64,
        app_slug: &str,
        status: &str,
        conclusion: Option<&str>,
        completed_at: Option<&str>,
    ) -> Value {
        serde_json::json!({
            "__typename": "CheckRun",
            "databaseId": id,
            "name": name,
            "status": status,
            "conclusion": conclusion,
            "startedAt": completed_at,
            "completedAt": completed_at,
            "detailsUrl": format!("https://github.com/acme/app/runs/{id}"),
            "title": null,
            "summary": null,
            "checkSuite": {
                "app": { "databaseId": app_id, "slug": app_slug },
                "workflowRun": null
            }
        })
    }

    fn gql_status_context(id: &str, context: &str, state: &str, created_at: &str, description: Option<&str>) -> Value {
        serde_json::json!({
            "__typename": "StatusContext",
            "id": id,
            "context": context,
            "state": state,
            "description": description,
            "targetUrl": format!("https://ci.example/{context}"),
            "createdAt": created_at,
        })
    }

    fn run_async<T>(fut: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(fut)
    }

    #[test]
    fn labeled_issues_handles_new_issues_pagination_timeline_labels_skip_and_cursor() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(move |target, body| {
            assert_eq!(target, "/graphql");
            let vars = &body["variables"];
            assert_eq!(vars["owner"], "acme");
            assert_eq!(vars["name"], "app");
            assert_eq!(vars["labels"], serde_json::json!(["needs triage"]));
            match vars["after"].as_str() {
                None => MockResponse::ok(serde_json::json!({
                    "data": {
                        "repository": {
                            "issues": {
                                "pageInfo": { "hasNextPage": true, "endCursor": "c1" },
                                "nodes": [
                                    // #10: new issue created after since
                                    gql_issue_node(10, "Fresh issue", "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", &["Needs Triage"], &[]),
                                    // #11: old issue labeled after since via inline timelineItems
                                    gql_issue_node(11, "Old newly labeled", "2026-10-01T09:00:00Z", "2026-10-19T10:04:00Z", &["needs triage"], &[("unrelated", "2026-10-01T09:05:00Z"), ("NEEDS TRIAGE", "2026-10-19T10:02:00Z")]),
                                    // #12: old issue labeled BEFORE since -> excluded
                                    gql_issue_node(12, "Old already labeled", "2026-10-01T08:00:00Z", "2026-10-19T10:03:00Z", &["needs triage"], &[("needs triage", "2026-10-01T08:05:00Z")]),
                                    // #13: skipped via callback
                                    gql_issue_node(13, "Already handled", "2026-10-19T10:02:00Z", "2026-10-19T10:02:00Z", &["needs triage"], &[]),
                                    // #14: missing label defensively filtered out
                                    gql_issue_node(14, "Wrong label", "2026-10-19T10:06:00Z", "2026-10-19T10:06:00Z", &["other"], &[]),
                                ]
                            }
                        }
                    }
                })),
                Some("c1") => MockResponse::ok(serde_json::json!({
                    "data": {
                        "repository": {
                            "issues": {
                                "pageInfo": { "hasNextPage": true, "endCursor": "c2" },
                                "nodes": [
                                    // #9: created earlier than #10 -> must appear before #10 in oldest-first output
                                    gql_issue_node(9, "Earlier fresh", "2026-10-19T10:01:00Z", "2026-10-19T10:01:00Z", &["needs triage"], &[]),
                                    // #8: updatedAt <= since -> stops pagination immediately (never fetches c2)
                                    gql_issue_node(8, "Old", "2026-10-01T08:00:00Z", "2026-10-19T09:59:00Z", &["needs triage"], &[]),
                                ]
                            }
                        }
                    }
                })),
                other => MockResponse::err(500, &format!("unexpected cursor {other:?}")),
            }
        });
        let _guard = TestApiGuard::set(addr);

        let scan = run_async(labeled_issues("ghp_test", "https://github.com/acme/app.git", "needs triage", since, None, &|n| n == 13)).unwrap();
        assert!(!scan.truncated);
        assert_eq!(scan.next_cursor, None);
        let numbers: Vec<u64> = scan.issues.iter().map(|i| i.number).collect();
        assert_eq!(numbers, vec![11, 9, 10], "oldest created_at first; wrong-label, old-commented, and skipped excluded");
        assert_eq!(scan.issues[0].repo, "acme/app");
        assert_eq!(scan.issues[0].author, "alice");
        assert_eq!(seen.lock().unwrap().len(), 2, "must stop on updatedAt <= since in 2 GraphQL calls");
    }

    #[test]
    fn labeled_issues_with_empty_label_matches_new_issues_only() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            assert!(body["variables"]["labels"].is_null(), "empty label sends null labels variable");
            MockResponse::ok(serde_json::json!({
                "data": {
                    "repository": {
                        "issues": {
                            "pageInfo": { "hasNextPage": false, "endCursor": null },
                            "nodes": [
                                gql_issue_node(20, "New without labels", "2026-10-19T10:03:00Z", "2026-10-19T10:03:00Z", &[], &[]),
                                gql_issue_node(21, "Old commented issue", "2026-10-10T10:00:00Z", "2026-10-19T10:02:00Z", &["bug"], &[]),
                            ]
                        }
                    }
                }
            }))
        });
        let _guard = TestApiGuard::set(addr);

        let scan = run_async(labeled_issues("ghp_test", "acme/app", "", since, None, &|_| false)).unwrap();
        assert!(!scan.truncated);
        assert_eq!(scan.issues.iter().map(|i| i.number).collect::<Vec<_>>(), vec![20]);
    }

    #[test]
    fn labeled_issues_maps_http_and_graphql_errors_and_detects_rate_limits() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|_, body| {
            let repo_name = body["variables"]["name"].as_str().unwrap_or_default();
            match repo_name {
                "missing" => MockResponse::ok(serde_json::json!({ "data": { "repository": null } })),
                "gql-notfound" => MockResponse::ok(serde_json::json!({
                    "data": { "repository": null },
                    "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve to a Repository with the name 'acme/gql-notfound'." }]
                })),
                "gql-ratelimit" => MockResponse::ok(serde_json::json!({
                    "data": null,
                    "errors": [{ "type": "RATE_LIMITED", "message": "API rate limit already exceeded for user ID 1." }]
                })),
                "gql-partial" => MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "issues": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } },
                    "errors": [{ "type": "INTERNAL", "message": "Something went wrong while executing your query." }]
                })),
                "moved" => MockResponse::err(301, "Moved Permanently"),
                "rl403" => MockResponse::err(403, "API rate limit exceeded").with_header("x-ratelimit-remaining", "0"),
                "rl429" => MockResponse::err(429, "Too Many Requests"),
                "unauth" => MockResponse::err(401, "Bad credentials"),
                _ => MockResponse::err(403, "Resource not accessible by personal access token"),
            }
        });
        let _guard = TestApiGuard::set(addr);

        let e404 = run_async(labeled_issues("t", "acme/missing", "", since, None, &|_| false)).unwrap_err();
        assert_eq!(e404, "GitHub repository acme/missing was not found or this token cannot read it");
        assert!(!is_rate_limited(&e404));

        let egql_404 = run_async(labeled_issues("t", "acme/gql-notfound", "", since, None, &|_| false)).unwrap_err();
        assert_eq!(egql_404, "GitHub repository acme/gql-notfound was not found or this token cannot read it");

        let egql_rl = run_async(labeled_issues("t", "acme/gql-ratelimit", "", since, None, &|_| false)).unwrap_err();
        assert!(is_rate_limited(&egql_rl), "GraphQL RATE_LIMITED must trigger is_rate_limited: {egql_rl}");

        let egql_partial = run_async(labeled_issues("t", "acme/gql-partial", "", since, None, &|_| false)).unwrap_err();
        assert!(egql_partial.contains("GitHub GraphQL error"), "HTTP 200 with errors + partial data must error, never return empty: {egql_partial}");

        let e301 = run_async(labeled_issues("t", "acme/moved", "", since, None, &|_| false)).unwrap_err();
        assert_eq!(e301, "GitHub repository acme/moved moved: update the workflow's repository");

        let e403_rl = run_async(labeled_issues("t", "acme/rl403", "", since, None, &|_| false)).unwrap_err();
        assert!(is_rate_limited(&e403_rl), "{e403_rl}");

        let e429 = run_async(labeled_issues("t", "acme/rl429", "", since, None, &|_| false)).unwrap_err();
        assert_eq!(e429, "GitHub rate limit reached, try again later: Too Many Requests");
        assert!(is_rate_limited(&e429), "{e429}");
        assert!(!is_rate_limited("GitHub answered 429 Too Many Requests: Too Many Requests"));

        let e401 = run_async(labeled_issues("t", "acme/unauth", "", since, None, &|_| false)).unwrap_err();
        assert!(!is_rate_limited(&e401), "{e401}");

        let e403_perm = run_async(labeled_issues("t", "acme/forbidden", "", since, None, &|_| false)).unwrap_err();
        assert!(!is_rate_limited(&e403_perm), "{e403_perm}");
    }

    #[test]
    fn issue_if_matching_filters_closed_prs_301_404_410_and_missing_labels() {
        let (addr, _) = spawn_mock_github(|target, _| match target {
            "/repos/acme/app/issues/1" => {
                let mut v = gh_issue_rest_json(1, "Open bug", "2026-10-01T10:00:00Z", &["Bug"], false);
                v["state"] = serde_json::json!("open");
                MockResponse::ok(v)
            }
            "/repos/acme/app/issues/2" => {
                let mut v = gh_issue_rest_json(2, "Closed bug", "2026-10-01T10:00:00Z", &["bug"], false);
                v["state"] = serde_json::json!("closed");
                MockResponse::ok(v)
            }
            "/repos/acme/app/issues/3" => {
                let mut v = gh_issue_rest_json(3, "Actually PR", "2026-10-01T10:00:00Z", &["bug"], true);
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
        let (addr, seen) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                let mut pr13 = gql_pr_node(13, "Ready now", "OPEN", false, "feat/d", "sha13", "main", &["ready"], "2026-10-10T09:00:00Z", "2026-10-19T10:03:00Z", None);
                pr13["timelineItems"] = serde_json::json!({ "nodes": [{ "__typename": "ReadyForReviewEvent", "createdAt": "2026-10-19T10:03:00Z" }] });
                let mut pr14 = gql_pr_node(14, "Labeled now", "OPEN", false, "feat/e", "sha14", "main", &["ready"], "2026-10-10T08:00:00Z", "2026-10-19T10:02:00Z", None);
                pr14["timelineItems"] = serde_json::json!({ "nodes": [{ "__typename": "LabeledEvent", "createdAt": "2026-10-19T10:02:00Z", "label": { "name": "READY" } }] });
                MockResponse::ok(serde_json::json!({
                    "data": {
                        "repository": {
                            "pullRequests": {
                                "pageInfo": { "hasNextPage": false, "endCursor": null },
                                "nodes": [
                                    gql_pr_node(10, "New PR", "OPEN", false, "feat/a", "sha10", "main", &["Ready"], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", None),
                                    gql_pr_node(11, "Draft PR", "OPEN", true, "feat/b", "sha11", "main", &["ready"], "2026-10-19T10:04:00Z", "2026-10-19T10:04:00Z", None),
                                    gql_pr_node(12, "Wrong base", "OPEN", false, "feat/c", "sha12", "develop", &["ready"], "2026-10-19T10:04:00Z", "2026-10-19T10:04:00Z", None),
                                    pr13,
                                    pr14,
                                    // updatedAt <= since stops scan before #15
                                    gql_pr_node(15, "Old PR", "OPEN", false, "feat/f", "sha15", "main", &["ready"], "2026-10-01T08:00:00Z", "2026-10-19T09:59:00Z", None),
                                ]
                            }
                        }
                    }
                }))
            } else if q.contains("pullRequest(number:") {
                match body["variables"]["number"].as_u64() {
                    Some(15) => MockResponse::ok(serde_json::json!({
                        "data": { "repository": { "pullRequest": gql_pr_node(15, "Old PR", "OPEN", false, "feat/f", "sha15", "main", &["ready"], "2026-10-01T08:00:00Z", "2026-10-19T09:59:00Z", None) } }
                    })),
                    Some(16) => MockResponse::ok(serde_json::json!({
                        "data": { "repository": { "pullRequest": null } },
                        "errors": [{ "type": "NOT_FOUND", "message": "Could not resolve to a PullRequest with the number of 16." }]
                    })),
                    other => MockResponse::err(500, &format!("unexpected PR number {other:?}")),
                }
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let retry = vec![
            pr_match_key("acme/app", 15, PrEvent::Opened, "", None),
            pr_match_key("acme/app", 16, PrEvent::Opened, "", None),
        ];
        let query = PrQuery { repo: "acme/app", event: PrEvent::Opened, base: "main", label: "ready", drafts: false, forks: false, since };
        let scan = run_async(poll_prs("t", &query, None, &|_| false, &retry)).unwrap();
        assert!(!scan.truncated);
        let numbers: Vec<u64> = scan.matches.iter().map(|m| m.pr.number).collect();
        assert_eq!(numbers, vec![15, 14, 13, 10], "oldest matched_at first; retry #15, labeled #14, ready #13, fresh #10");
        assert!(seen.lock().unwrap().iter().all(|(t, _)| t == "/graphql"), "Opened makes 0 REST /events calls");
    }

    #[test]
    fn evaluate_commit_checks_ignores_empty_queued_suites_and_blocks_active_suites() {
        // S1: Vercel/Cursor/Netlify/Blacksmith empty queued suites (workflowRun: null, checkRuns.totalCount: 0)
        // next to green CI must NOT block checks-passed.
        let green_ci = vec![
            gql_workflow_check_run(101, "test", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), Some("2026-10-19T10:01:00Z"), None),
            gql_workflow_check_run(102, "lint", "CI", "pull_request", "COMPLETED", Some("NEUTRAL"), Some("2026-10-19T10:04:00Z"), Some("2026-10-19T10:01:00Z"), None),
            gql_workflow_check_run(103, "docs", "CI", "pull_request", "COMPLETED", Some("SKIPPED"), Some("2026-10-19T10:03:00Z"), Some("2026-10-19T10:01:00Z"), None),
        ];
        let empty_queued_suites = vec![
            serde_json::json!({ "status": "COMPLETED", "conclusion": "SUCCESS", "workflowRun": { "databaseId": 1 }, "checkRuns": { "totalCount": 3 } }),
            serde_json::json!({ "status": "QUEUED", "conclusion": null, "workflowRun": null, "checkRuns": { "totalCount": 0 } }),
            serde_json::json!({ "status": "QUEUED", "conclusion": null, "workflowRun": null, "checkRuns": { "totalCount": 0 } }),
        ];
        let summary = evaluate_commit_checks(&green_ci, &empty_queued_suites);
        assert_eq!((summary.total, summary.passed, summary.failed.len(), summary.pending, summary.stale), (3, 3, 0, 0, 0));
        assert_eq!(summary.latest_at, "2026-10-19T10:05:00Z");

        // A queued suite WITH a workflowRun (real GitHub Actions run waiting to spawn jobs) MUST block.
        let active_wf_suite = vec![
            serde_json::json!({ "status": "QUEUED", "conclusion": null, "workflowRun": { "databaseId": 99 }, "checkRuns": { "totalCount": 0 } }),
        ];
        let pending_wf = evaluate_commit_checks(&green_ci, &active_wf_suite);
        assert_eq!(pending_wf.pending, 1, "queued suite with workflowRun must count as pending");

        // A suite with action_required AND workflowRun (e.g. fork PR awaiting maintainer approval) MUST block.
        let approval_suite = vec![
            serde_json::json!({ "status": "COMPLETED", "conclusion": "ACTION_REQUIRED", "workflowRun": { "databaseId": 100 }, "checkRuns": { "totalCount": 0 } }),
        ];
        let pending_approval = evaluate_commit_checks(&green_ci, &approval_suite);
        assert_eq!(pending_approval.pending, 1, "action_required workflow suite must count as pending");

        // A non-workflow external suite with checkRuns.totalCount > 0 and status IN_PROGRESS MUST block.
        let external_running = vec![
            serde_json::json!({ "status": "IN_PROGRESS", "conclusion": null, "workflowRun": null, "checkRuns": { "totalCount": 1 } }),
        ];
        let pending_ext = evaluate_commit_checks(&green_ci, &external_running);
        assert_eq!(pending_ext.pending, 1, "in-progress suite with check runs must count as pending");
    }

    #[test]
    fn evaluate_commit_checks_keeps_cancelled_ci_workflow_failed_next_to_other_green_workflows() {
        // S2 (withastro/astro#18550): CI fails one job and cancels siblings while Lint and Semgrep OSS scan pass.
        // Because CI has a different workflow name, its failed and cancelled runs are NEVER dropped!
        let contexts = vec![
            gql_workflow_check_run(10, "unit-tests", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:02:00Z"), Some("2026-10-19T10:00:00Z"), Some("2 tests failed")),
            gql_workflow_check_run(11, "e2e-tests", "CI", "pull_request", "COMPLETED", Some("CANCELLED"), Some("2026-10-19T10:02:05Z"), Some("2026-10-19T10:00:00Z"), None),
            gql_workflow_check_run(20, "lint", "Lint", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:03:00Z"), Some("2026-10-19T10:00:00Z"), None),
            gql_workflow_check_run(30, "semgrep", "Semgrep OSS scan", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:04:00Z"), Some("2026-10-19T10:00:00Z"), None),
        ];
        let summary = evaluate_commit_checks(&contexts, &[]);
        assert_eq!((summary.total, summary.passed, summary.failed.len(), summary.pending, summary.stale), (4, 2, 2, 0, 0));
        assert_eq!(summary.failed[0].name, "e2e-tests");
        assert_eq!(summary.failed[0].conclusion, "cancelled");
        assert_eq!(summary.failed[1].name, "unit-tests");
        assert_eq!(summary.failed[1].conclusion, "failure");
        assert_eq!(summary.failed[1].summary.as_deref(), Some("2 tests failed"));

        // Two different workflows with the SAME job name ("test") also never overwrite each other.
        let same_job_diff_wf = vec![
            gql_workflow_check_run(10, "test", "Linux", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:02:00Z"), None, None),
            gql_workflow_check_run(20, "test", "UI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None),
        ];
        let s2 = evaluate_commit_checks(&same_job_diff_wf, &[]);
        assert_eq!((s2.total, s2.passed, s2.failed.len()), (2, 1, 1));
    }

    #[test]
    fn evaluate_commit_checks_dedups_reruns_by_workflow_and_handles_pending_status_context() {
        // S3 (vitejs/vite#24272, #24273, n8n-io/n8n#46132):
        // A later passing run for the same (workflow, event, check name) replaces the earlier failed run.
        let rerun_green = vec![
            gql_workflow_check_run(100, "test", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:01:00Z"), None, Some("flaky")),
            gql_workflow_check_run(200, "test", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None),
            gql_workflow_check_run(101, "check-title", "CI: Check PR Title", "pull_request_target", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:01:30Z"), None, Some("bad title")),
            gql_workflow_check_run(201, "check-title", "CI: Check PR Title", "pull_request_target", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:06:00Z"), None, None),
            gql_app_check_run(300, "CodeRabbit", 4242, "coderabbitai", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:01:00Z")),
            gql_app_check_run(301, "CodeRabbit", 4242, "coderabbitai", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:04:00Z")),
        ];
        let green = evaluate_commit_checks(&rerun_green, &[]);
        assert_eq!((green.total, green.passed, green.failed.len(), green.pending, green.stale), (3, 3, 0, 0, 0));
        assert_eq!(green.latest_at, "2026-10-19T10:06:00Z");

        // With a pending StatusContext ("Required Reviews", like n8n#46132), summary is PENDING (neither green nor red).
        let mut with_pending_status = rerun_green.clone();
        with_pending_status.push(gql_status_context("sc1", "Required Reviews", "PENDING", "2026-10-19T10:06:30Z", Some("Waiting for approval")));
        let pending = evaluate_commit_checks(&with_pending_status, &[]);
        assert_eq!((pending.total, pending.passed, pending.failed.len(), pending.pending), (4, 3, 0, 1));

        // When a newer StatusContext for the same context succeeds, it replaces the older pending one.
        with_pending_status.push(gql_status_context("sc2", "Required Reviews", "SUCCESS", "2026-10-19T10:07:00Z", Some("Approved")));
        let resolved = evaluate_commit_checks(&with_pending_status, &[]);
        assert_eq!((resolved.total, resolved.passed, resolved.failed.len(), resolved.pending), (4, 4, 0, 0));
        assert_eq!(resolved.latest_at, "2026-10-19T10:07:00Z");

        // Two workflow files that share a name, an event and a job name keep one result each.
        let mut one = gql_workflow_check_run(500, "test", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:01:00Z"), None, None);
        one["checkSuite"]["workflowRun"]["workflow"]["id"] = "W_backend".into();
        let mut two = gql_workflow_check_run(501, "test", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:02:00Z"), None, None);
        two["checkSuite"]["workflowRun"]["workflow"]["id"] = "W_frontend".into();
        let both = evaluate_commit_checks(&[one, two], &[]);
        assert_eq!((both.total, both.passed, both.failed.len()), (2, 1, 1));

        // Stale check run counts as stale (blocks ChecksPassed).
        let stale = evaluate_commit_checks(
            &[gql_workflow_check_run(400, "build", "CI", "pull_request", "COMPLETED", Some("STALE"), Some("2026-10-19T10:05:00Z"), None, None)],
            &[],
        );
        assert_eq!((stale.total, stale.passed, stale.failed.len(), stale.pending, stale.stale), (1, 0, 0, 0, 1));
    }

    #[test]
    fn poll_prs_paginates_commit_contexts_past_300_check_runs() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                let mut pr = gql_pr_node(90, "Huge monorepo PR", "OPEN", false, "feat/90", "sha90", "main", &[], "2026-10-18T10:00:00Z", "2026-10-18T10:00:00Z", None);
                pr["commits"] = serde_json::json!({
                    "nodes": [{ "commit": { "oid": "sha90", "statusCheckRollup": { "state": "FAILURE" } } }]
                });
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pr] } } }
                }))
            } else if q.contains("nodes(ids:") {
                let page1: Vec<Value> = (1..=100)
                    .map(|i| gql_workflow_check_run(i, &format!("job-{i}"), "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:02:00Z"), None, None))
                    .collect();
                MockResponse::ok(serde_json::json!({
                    "data": {
                        "nodes": [{
                            "id": "PR_90",
                            "state": "OPEN",
                            "number": 90,
                            "headRefOid": "sha90",
                            "commits": {
                                "nodes": [{
                                    "commit": {
                                        "oid": "sha90",
                                        "statusCheckRollup": {
                                            "contexts": { "pageInfo": { "hasNextPage": true, "endCursor": "ctx-p1" }, "nodes": page1 }
                                        },
                                        "checkSuites": { "nodes": [] }
                                    }
                                }]
                            }
                        }]
                    }
                }))
            } else if q.contains("object(oid:") {
                let after = body["variables"]["after"].as_str().unwrap_or_default();
                let (range, next_cursor, fail_last) = match after {
                    "ctx-p1" => (101u64..=200, Some("ctx-p2"), false),
                    "ctx-p2" => (201u64..=300, Some("ctx-p3"), false),
                    "ctx-p3" => (301u64..=350, None, true),
                    other => return MockResponse::err(500, &format!("unexpected ctx cursor {other}")),
                };
                let mut nodes: Vec<Value> = range
                    .map(|i| gql_workflow_check_run(i, &format!("job-{i}"), "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:03:00Z"), None, None))
                    .collect();
                if fail_last {
                    nodes.push(gql_workflow_check_run(351, "job-351-late-fail", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:05:00Z"), None, Some("boom on page 4")));
                }
                MockResponse::ok(serde_json::json!({
                    "data": {
                        "repository": {
                            "object": {
                                "statusCheckRollup": {
                                    "contexts": {
                                        "pageInfo": { "hasNextPage": next_cursor.is_some(), "endCursor": next_cursor },
                                        "nodes": nodes
                                    }
                                }
                            }
                        }
                    }
                }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let now = Utc::now();
        let empty = HashSet::new();
        let q_pass = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let passed = run_async(poll_pr_checks("t", &q_pass, &mut ChecksState::default(), &empty, now, &|_| false, &[])).unwrap();
        assert!(passed.matches.is_empty(), "failure on page 4 (>300 check runs) must prevent ChecksPassed");

        let q_fail = PrQuery { repo: "acme/app", event: PrEvent::ChecksFailed, base: "", label: "", drafts: false, forks: false, since };
        let failed = run_async(poll_pr_checks("t", &q_fail, &mut ChecksState::default(), &empty, now, &|_| false, &[])).unwrap();
        assert_eq!(failed.matches.len(), 1);
        let checks = failed.matches[0].checks.as_ref().unwrap();
        assert_eq!((checks.total, checks.passed, checks.failed.len()), (351, 350, 1));
        assert_eq!(checks.failed[0].name, "job-351-late-fail");
        assert_eq!(checks.failed[0].summary.as_deref(), Some("boom on page 4"));
        assert_eq!(seen.lock().unwrap().len(), 10, "5 GraphQL calls per poll (1 list + 1 detail + 3 context pages)");
    }

    #[test]
    fn poll_prs_reviews_enforces_trusted_associations_newest_state_comments_and_retry() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, seen) = spawn_mock_github(|target, body| {
            if target == "/graphql" {
                let q = body["query"].as_str().unwrap_or_default();
                if q.contains("pullRequests(") {
                    let mut pr40 = gql_pr_node(40, "Review me", "OPEN", false, "feat/40", "sha40", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:09:00Z", None);
                    pr40["reviews"] = serde_json::json!({
                        "nodes": [
                            // Untrusted associations MUST be rejected (S4)
                            { "databaseId": 10, "state": "CHANGES_REQUESTED", "authorAssociation": "NONE", "author": { "login": "stranger1" }, "body": "evil", "url": "https://github.com/acme/app/pull/40#r10", "submittedAt": "2026-10-19T10:05:00Z" },
                            { "databaseId": 11, "state": "CHANGES_REQUESTED", "authorAssociation": "FIRST_TIME_CONTRIBUTOR", "author": { "login": "stranger2" }, "body": "evil", "url": "https://github.com/acme/app/pull/40#r11", "submittedAt": "2026-10-19T10:05:00Z" },
                            { "databaseId": 12, "state": "APPROVED", "authorAssociation": "CONTRIBUTOR", "author": { "login": "stranger3" }, "body": "lgtm", "url": "https://github.com/acme/app/pull/40#r12", "submittedAt": "2026-10-19T10:05:00Z" },
                            { "databaseId": 13, "state": "CHANGES_REQUESTED", "author": { "login": "missing-assoc" }, "body": "evil", "url": "https://github.com/acme/app/pull/40#r13", "submittedAt": "2026-10-19T10:05:00Z" },
                            // COMMENTED & old review skipped
                            { "databaseId": 1, "state": "COMMENTED", "authorAssociation": "OWNER", "author": { "login": "bob" }, "body": "nit", "url": "https://github.com/acme/app/pull/40#r1", "submittedAt": "2026-10-19T10:01:00Z" },
                            { "databaseId": 2, "state": "CHANGES_REQUESTED", "authorAssociation": "OWNER", "author": { "login": "bob" }, "body": "Old review", "url": "https://github.com/acme/app/pull/40#r2", "submittedAt": "2026-10-19T09:00:00Z" },
                            // Trusted MEMBER requesting changes -> matched
                            { "databaseId": 3, "state": "CHANGES_REQUESTED", "authorAssociation": "MEMBER", "author": { "login": "carol" }, "body": "Please fix error handling", "url": "https://github.com/acme/app/pull/40#r3", "submittedAt": "2026-10-19T10:05:00Z" },
                            // Trusted OWNER approving -> matched for Approved
                            { "databaseId": 4, "state": "APPROVED", "authorAssociation": "OWNER", "author": { "login": "dave" }, "body": "LGTM", "url": "https://github.com/acme/app/pull/40#r4", "submittedAt": "2026-10-19T10:06:00Z" },
                            // Trusted COLLABORATOR requested changes then later approved -> #5 superseded (Small #4), #6 matches Approved!
                            { "databaseId": 5, "state": "CHANGES_REQUESTED", "authorAssociation": "COLLABORATOR", "author": { "login": "frank" }, "body": "Fix typo", "url": "https://github.com/acme/app/pull/40#r5", "submittedAt": "2026-10-19T10:07:00Z" },
                            { "databaseId": 6, "state": "APPROVED", "authorAssociation": "COLLABORATOR", "author": { "login": "frank" }, "body": "Looks good now", "url": "https://github.com/acme/app/pull/40#r6", "submittedAt": "2026-10-19T10:08:00Z" }
                        ]
                    });
                    MockResponse::ok(serde_json::json!({
                        "data": { "repository": { "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pr40] } } }
                    }))
                } else if q.contains("pullRequest(number:") {
                    let mut pr41 = gql_pr_node(41, "Released PR", "OPEN", false, "feat/41", "sha41", "main", &[], "2026-10-10T10:00:00Z", "2026-10-18T10:00:00Z", None);
                    pr41["reviews"] = serde_json::json!({
                        "nodes": [
                            { "databaseId": 98, "state": "CHANGES_REQUESTED", "authorAssociation": "NONE", "author": { "login": "outsider" }, "body": "Untrusted retry", "url": "https://github.com/acme/app/pull/41#r98", "submittedAt": "2026-10-18T10:00:00Z" },
                            { "databaseId": 99, "state": "CHANGES_REQUESTED", "authorAssociation": "COLLABORATOR", "author": { "login": "erin" }, "body": "Retry me", "url": "https://github.com/acme/app/pull/41#r99", "submittedAt": "2026-10-18T10:00:00Z" }
                        ]
                    });
                    MockResponse::ok(serde_json::json!({ "data": { "repository": { "pullRequest": pr41 } } }))
                } else {
                    MockResponse::err(500, &format!("unexpected query {q}"))
                }
            } else if target == "/repos/acme/app/pulls/40/reviews/3/comments?per_page=100" {
                MockResponse::ok(serde_json::json!([{ "path": "src/main.rs", "line": 42, "body": "Handle None here" }]))
            } else if target == "/repos/acme/app/pulls/40/reviews/4/comments?per_page=100" || target == "/repos/acme/app/pulls/40/reviews/6/comments?per_page=100" {
                MockResponse::ok(serde_json::json!([]))
            } else if target == "/repos/acme/app/pulls/41/reviews/99/comments?per_page=100" {
                MockResponse::ok(serde_json::json!([{ "path": "src/lib.rs", "original_line": 12, "body": "Use Result" }]))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let retry = vec![
            pr_match_key("acme/app", 41, PrEvent::ChangesRequested, "", Some(98)),
            pr_match_key("acme/app", 41, PrEvent::ChangesRequested, "", Some(99)),
        ];
        let q_changes = PrQuery { repo: "acme/app", event: PrEvent::ChangesRequested, base: "", label: "", drafts: false, forks: false, since };
        let changes = run_async(poll_prs("t", &q_changes, None, &|_| false, &retry)).unwrap().matches;
        assert_eq!(changes.len(), 2, "must reject NONE/FIRST_TIME_CONTRIBUTOR/missing/superseded reviews and untrusted retry #98");
        assert_eq!(changes[0].pr.number, 41);
        assert_eq!(changes[0].review.as_ref().unwrap().id, 99);
        assert_eq!(changes[0].review.as_ref().unwrap().comments[0].line, Some(12));
        assert_eq!(changes[1].pr.number, 40);
        let rev3 = changes[1].review.as_ref().unwrap();
        assert_eq!((rev3.id, rev3.author.as_str(), rev3.comments.len()), (3, "carol", 1));
        assert_eq!(rev3.comments[0].path, "src/main.rs");
        let reqs = seen.lock().unwrap().clone();
        assert!(!reqs.iter().any(|(t, _)| t.contains("/reviews/1/comments") || t.contains("/reviews/2/comments") || t.contains("/reviews/5/comments") || t.contains("/reviews/10/comments") || t.contains("/reviews/98/comments")));

        let q_approved = PrQuery { repo: "acme/app", event: PrEvent::Approved, base: "", label: "", drafts: false, forks: false, since };
        let approved = run_async(poll_prs("t", &q_approved, None, &|_| false, &[])).unwrap().matches;
        let approved_ids: Vec<u64> = approved.iter().map(|m| m.review.as_ref().unwrap().id).collect();
        assert_eq!(approved_ids, vec![4, 6], "OWNER #4 and COLLABORATOR #6 accepted; CONTRIBUTOR #12 rejected");
    }

    #[test]
    fn poll_prs_merged_filters_base_since_and_retries_released() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("states: [MERGED]") {
                MockResponse::ok(serde_json::json!({
                    "data": {
                        "repository": {
                            "pullRequests": {
                                "pageInfo": { "hasNextPage": false, "endCursor": null },
                                "nodes": [
                                    // #50: missing mergedAt -> defensively skipped
                                    gql_pr_node(50, "No mergedAt", "MERGED", false, "feat/50", "sha50", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:05:00Z", None),
                                    // #51: merged into main after since -> matched
                                    gql_pr_node(51, "Shipped", "MERGED", false, "feat/51", "sha51", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:04:00Z", Some("2026-10-19T10:04:00Z")),
                                    // #52: merged into release branch -> filtered by base="main"
                                    gql_pr_node(52, "Other base", "MERGED", false, "feat/52", "sha52", "release", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:03:00Z", Some("2026-10-19T10:03:00Z")),
                                    // #53: merged before since -> skipped
                                    gql_pr_node(53, "Old merge", "MERGED", false, "feat/53", "sha53", "main", &[], "2026-10-10T10:00:00Z", "2026-10-19T10:02:00Z", Some("2026-10-19T09:00:00Z")),
                                ]
                            }
                        }
                    }
                }))
            } else if q.contains("pullRequest(number:") && body["variables"]["number"].as_u64() == Some(54) {
                MockResponse::ok(serde_json::json!({
                    "data": {
                        "repository": {
                            "pullRequest": gql_pr_node(54, "Released merge", "MERGED", false, "feat/54", "sha54", "main", &[], "2026-10-10T10:00:00Z", "2026-10-18T10:00:00Z", Some("2026-10-18T10:00:00Z"))
                        }
                    }
                }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let retry = vec![pr_match_key("acme/app", 54, PrEvent::Merged, "", None)];
        let query = PrQuery { repo: "acme/app", event: PrEvent::Merged, base: "main", label: "", drafts: false, forks: false, since };
        let found = run_async(poll_prs("t", &query, None, &|_| false, &retry)).unwrap().matches;
        let numbers: Vec<u64> = found.iter().map(|m| m.pr.number).collect();
        assert_eq!(numbers, vec![54, 51]);
    }

    #[test]
    fn poll_prs_skips_fork_and_deleted_fork_prs_unless_forks_enabled() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("nodes(ids:") {
                let ids: Vec<String> = body["variables"]["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                let nodes: Vec<Value> = ids
                    .iter()
                    .map(|id| {
                        let num: u64 = id.strip_prefix("PR_").unwrap().parse().unwrap();
                        let sha = format!("sha{num}");
                        serde_json::json!({
                            "id": id,
                            "state": "OPEN",
                            "number": num,
                            "headRefOid": sha,
                            "commits": {
                                "nodes": [{
                                    "commit": {
                                        "oid": sha,
                                        "statusCheckRollup": {
                                            "contexts": {
                                                "pageInfo": { "hasNextPage": false, "endCursor": null },
                                                "nodes": [gql_workflow_check_run(1, "ci", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None)]
                                            }
                                        },
                                        "checkSuites": { "nodes": [] }
                                    }
                                }]
                            }
                        })
                    })
                    .collect();
                return MockResponse::ok(serde_json::json!({ "data": { "nodes": nodes } }));
            }
            let is_merged = q.contains("states: [MERGED]");
            let is_checks = q.contains("statusCheckRollup");
            let merged_at = is_merged.then_some("2026-10-19T10:06:00Z");
            let state = if is_merged { "MERGED" } else { "OPEN" };
            let mut same = gql_pr_node(80, "Same repo", state, false, "feat/80", "sha80", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", merged_at);
            let mut fork = gql_pr_node(81, "Fork PR", state, false, "feat/81", "sha81", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", merged_at);
            fork["headRepository"] = serde_json::json!({ "nameWithOwner": "stranger/app" });
            let mut deleted = gql_pr_node(82, "Deleted fork", state, false, "feat/82", "sha82", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", merged_at);
            deleted["headRepository"] = Value::Null;
            if is_checks {
                for (pr, sha) in [(&mut same, "sha80"), (&mut fork, "sha81"), (&mut deleted, "sha82")] {
                    pr["commits"] = serde_json::json!({
                        "nodes": [{ "commit": { "oid": sha, "statusCheckRollup": { "state": "SUCCESS" } } }]
                    });
                }
            }
            MockResponse::ok(serde_json::json!({
                "data": { "repository": { "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [same, fork, deleted] } } }
            }))
        });
        let _guard = TestApiGuard::set(addr);

        let now = Utc::now();
        let empty = HashSet::new();
        for event in [PrEvent::Opened, PrEvent::ChecksPassed, PrEvent::Merged] {
            let q_default = PrQuery { repo: "acme/app", event, base: "", label: "", drafts: false, forks: false, since };
            let default_nums: Vec<u64> = if event == PrEvent::ChecksPassed {
                run_async(poll_pr_checks("t", &q_default, &mut ChecksState::default(), &empty, now, &|_| false, &[]))
                    .unwrap()
                    .matches
            } else {
                run_async(poll_prs("t", &q_default, None, &|_| false, &[])).unwrap().matches
            }
            .iter()
            .map(|m| m.pr.number)
            .collect();
            assert_eq!(default_nums, vec![80], "event {event:?}: forks=false must skip fork and deleted-fork PRs");

            let q_forks = PrQuery { repo: "acme/app", event, base: "", label: "", drafts: false, forks: true, since };
            let all_nums: Vec<u64> = if event == PrEvent::ChecksPassed {
                run_async(poll_pr_checks("t", &q_forks, &mut ChecksState::default(), &empty, now, &|_| false, &[]))
                    .unwrap()
                    .matches
            } else {
                run_async(poll_prs("t", &q_forks, None, &|_| false, &[])).unwrap().matches
            }
            .iter()
            .map(|m| m.pr.number)
            .collect();
            assert_eq!(all_nums, vec![80, 81, 82], "event {event:?}: forks=true must include fork and deleted-fork PRs");
        }
    }

    #[test]
    fn poll_prs_returns_next_cursor_when_truncated_and_resumes_from_after() {
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            let after = body["variables"]["after"].as_str();
            let (num, next_cursor, updated_at) = match after {
                None => (1, Some("p1"), "2026-10-19T10:05:00Z"),
                Some("p1") => (2, Some("p2"), "2026-10-19T10:04:00Z"),
                Some("p2") => (3, Some("p3"), "2026-10-19T10:03:00Z"),
                Some("p3") => (4, None, "2026-10-19T10:02:00Z"),
                other => return MockResponse::err(500, &format!("unexpected cursor {other:?}")),
            };
            let pr = gql_pr_node(num, &format!("PR #{num}"), "OPEN", false, &format!("feat/{num}"), &format!("sha{num}"), "main", &[], updated_at, updated_at, None);
            MockResponse::ok(serde_json::json!({
                "data": {
                    "repository": {
                        "pullRequests": {
                            "pageInfo": { "hasNextPage": next_cursor.is_some(), "endCursor": next_cursor },
                            "nodes": [pr]
                        }
                    }
                }
            }))
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::Opened, base: "", label: "", drafts: false, forks: false, since };
        let scan1 = run_async(poll_prs("t", &query, None, &|_| false, &[])).unwrap();
        assert!(scan1.truncated, "hitting PR_PAGES with hasNextPage=true must set truncated=true");
        assert_eq!(scan1.next_cursor.as_deref(), Some("p3"));
        assert_eq!(scan1.matches.iter().map(|m| m.pr.number).collect::<Vec<_>>(), vec![3, 2, 1]);

        let scan2 = run_async(poll_prs("t", &query, scan1.next_cursor.as_deref(), &|_| false, &[])).unwrap();
        assert!(!scan2.truncated, "reaching end of pages must clear truncated");
        assert_eq!(scan2.next_cursor, None);
        assert_eq!(scan2.matches.iter().map(|m| m.pr.number).collect::<Vec<_>>(), vec![4]);
    }

    #[test]
    fn evaluate_commit_checks_treats_app_action_required_as_failed_and_workflow_approval_as_pending() {
        // M3 (meshery#24772, helm#32735, dapr#10411): DCO app suite ends COMPLETED + ACTION_REQUIRED
        // with workflowRun=null and checkRuns.totalCount=1 -> must NOT count as pending, so checks-failed fires.
        let dco_contexts = vec![
            gql_app_check_run(10, "DCO", 1234, "dco", "COMPLETED", Some("ACTION_REQUIRED"), Some("2026-10-19T10:05:00Z")),
            gql_workflow_check_run(11, "unit-tests", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:04:00Z"), None, None),
        ];
        let dco_suites = vec![
            serde_json::json!({ "status": "COMPLETED", "conclusion": "ACTION_REQUIRED", "workflowRun": null, "checkRuns": { "totalCount": 1 } }),
            serde_json::json!({ "status": "COMPLETED", "conclusion": "SUCCESS", "workflowRun": { "databaseId": 1 }, "checkRuns": { "totalCount": 1 } }),
        ];
        let s_dco = evaluate_commit_checks(&dco_contexts, &dco_suites);
        assert_eq!((s_dco.total, s_dco.passed, s_dco.failed.len(), s_dco.pending), (2, 1, 1, 0));
        assert_eq!(s_dco.failed[0].name, "DCO");
        assert_eq!(s_dco.failed[0].conclusion, "action_required");

        // A workflow suite with checkRuns.totalCount > 0 and COMPLETED + ACTION_REQUIRED also goes to failed, not pending.
        let wf_with_runs = vec![
            serde_json::json!({ "status": "COMPLETED", "conclusion": "ACTION_REQUIRED", "workflowRun": { "databaseId": 2 }, "checkRuns": { "totalCount": 1 } }),
        ];
        let s_wf_runs = evaluate_commit_checks(&dco_contexts, &wf_with_runs);
        assert_eq!(s_wf_runs.pending, 0);
        assert_eq!(s_wf_runs.failed.len(), 1);

        // Fork PR awaiting maintainer approval: workflowRun != null AND checkRuns.totalCount == 0 AND ACTION_REQUIRED -> pending!
        let fork_approval = vec![
            serde_json::json!({ "status": "COMPLETED", "conclusion": "ACTION_REQUIRED", "workflowRun": { "databaseId": 3 }, "checkRuns": { "totalCount": 0 } }),
        ];
        let s_fork = evaluate_commit_checks(&dco_contexts[1..], &fork_approval);
        assert_eq!(s_fork.pending, 1, "fork approval workflow with 0 check runs must count as pending");
    }

    #[test]
    fn poll_pr_checks_batches_caps_rotates_and_shrinks_after_overload() {
        // Serious + Small #3:
        // - Cheap list filters drafts, forks, no-rollup, and busy PRs before any detail read.
        // - Detail batches at most 3 PRs, caps at 4 detail points (2 batches of 3) per check, and uses checkSuites(last: 50).
        // - Rotates across all 9 eligible candidates without starvation, reading matching rollup state first while
        //   still judging via evaluate_commit_checks (PR #8 has FAILURE rollup but green rerun -> still matches).
        // - On 502/504/RESOURCE_LIMITS_EXCEEDED for a batch, the poll does NOT fail, remaining batches still run,
        //   and the next check retries the overloaded batch one PR at a time.
        let since = "2026-10-19T10:00:00Z";
        let detail_batches: std::sync::Arc<std::sync::Mutex<Vec<Vec<String>>>> = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let batches_bg = detail_batches.clone();
        let saw_last_50 = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let last_50_bg = saw_last_50.clone();

        let (addr, _) = spawn_mock_github(move |target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                assert!(!q.contains("checkSuites("), "list query must NOT fetch checkSuites or check runs");
                let mut nodes = Vec::new();
                // Filtered out before any detail read: draft (#101), fork (#102), no rollup (#103), skipped/busy (#104).
                let mut draft = gql_pr_node(101, "Draft", "OPEN", true, "feat/101", "sha101", "main", &[], since, "2026-10-19T10:05:00Z", None);
                draft["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha101", "statusCheckRollup": { "state": "SUCCESS" } } }] });
                let mut fork = gql_pr_node(102, "Fork", "OPEN", false, "feat/102", "sha102", "main", &[], since, "2026-10-19T10:05:00Z", None);
                fork["headRepository"] = serde_json::json!({ "nameWithOwner": "stranger/app" });
                fork["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha102", "statusCheckRollup": { "state": "SUCCESS" } } }] });
                let mut no_rollup = gql_pr_node(103, "No rollup", "OPEN", false, "feat/103", "sha103", "main", &[], since, "2026-10-19T10:05:00Z", None);
                no_rollup["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha103", "statusCheckRollup": null } }] });
                let mut busy = gql_pr_node(104, "Busy", "OPEN", false, "feat/104", "sha104", "main", &[], since, "2026-10-19T10:05:00Z", None);
                busy["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha104", "statusCheckRollup": { "state": "SUCCESS" } } }] });
                nodes.extend([draft, fork, no_rollup, busy]);

                // 9 eligible PRs: #1..#6 have SUCCESS rollup; #7..#9 have FAILURE rollup (#8 actually passed on rerun!).
                for n in 1u64..=9 {
                    let mut pr = gql_pr_node(n, &format!("PR #{n}"), "OPEN", false, &format!("feat/{n}"), &format!("sha{n}"), "main", &[], since, "2026-10-19T10:05:00Z", None);
                    let rollup_state = if n <= 6 { "SUCCESS" } else { "FAILURE" };
                    pr["commits"] = serde_json::json!({
                        "nodes": [{ "commit": { "oid": format!("sha{n}"), "statusCheckRollup": { "state": rollup_state } } }]
                    });
                    nodes.push(pr);
                }
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": nodes } } }
                }))
            } else if q.contains("nodes(ids:") {
                if q.contains("checkSuites(last: 50)") {
                    last_50_bg.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                let ids: Vec<String> = body["variables"]["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                assert!(ids.len() <= 3, "detail batch size must be <= 3, got {}", ids.len());
                batches_bg.lock().unwrap().push(ids.clone());
                // PR_2 always causes a 502 (both in its initial batch and when retried alone).
                if ids.iter().any(|id| id == "PR_2") {
                    return MockResponse::err(502, "Bad Gateway");
                }
                // PR_9 causes GraphQL RESOURCE_LIMITS_EXCEEDED when batched, succeeds alone.
                if ids.len() > 1 && ids.iter().any(|id| id == "PR_9") {
                    return MockResponse::ok(serde_json::json!({
                        "data": null,
                        "errors": [{ "type": "RESOURCE_LIMITS_EXCEEDED", "message": "Resource limits exceeded" }]
                    }));
                }
                let nodes: Vec<Value> = ids
                    .iter()
                    .map(|id| {
                        let num: u64 = id.strip_prefix("PR_").unwrap().parse().unwrap();
                        let sha = format!("sha{num}");
                        let contexts = match num {
                            // PR_7 is genuinely failed; PR_8 failed then passed on rerun; others are green!
                            7 => vec![gql_workflow_check_run(70, "ci", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:05:00Z"), None, None)],
                            8 => vec![
                                gql_workflow_check_run(80, "ci", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:02:00Z"), None, None),
                                gql_workflow_check_run(81, "ci", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:06:00Z"), None, None),
                            ],
                            _ => vec![gql_workflow_check_run(num * 10, "ci", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None)],
                        };
                        serde_json::json!({
                            "id": id,
                            "state": "OPEN",
                            "number": num,
                            "headRefOid": sha,
                            "commits": {
                                "nodes": [{
                                    "commit": {
                                        "oid": sha,
                                        "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": contexts } },
                                        "checkSuites": { "nodes": [] }
                                    }
                                }]
                            }
                        })
                    })
                    .collect();
                MockResponse::ok(serde_json::json!({ "data": { "nodes": nodes } }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let busy_key = pr_match_key("acme/app", 104, PrEvent::ChecksPassed, "sha104", None);
        let skip = |k: &str| k == busy_key;
        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let mut state = ChecksState::default();
        let empty = HashSet::new();
        let now = Utc::now();

        // Check 1: SUCCESS-rollup PRs #1..#6 prioritized first in 2 batches of 3.
        // Batch 1 ([PR_1, PR_2, PR_3]) hits 502 -> queued for 1-by-1 retry next check, does NOT fail poll!
        // Batch 2 ([PR_4, PR_5, PR_6]) still runs and matches!
        let scan1 = run_async(poll_pr_checks("t", &query, &mut state, &empty, now, &skip, &[])).unwrap();
        assert!(saw_last_50.load(std::sync::atomic::Ordering::SeqCst), "detail query must use checkSuites(last: 50)");
        let nums1: Vec<u64> = scan1.matches.iter().map(|m| m.pr.number).collect();
        assert_eq!(nums1, vec![4, 5, 6], "batch 2 must still succeed when batch 1 hits 502");
        assert_eq!(
            *detail_batches.lock().unwrap(),
            vec![
                vec!["PR_1".to_owned(), "PR_2".to_owned(), "PR_3".to_owned()],
                vec!["PR_4".to_owned(), "PR_5".to_owned(), "PR_6".to_owned()],
            ],
            "check 1 must cap at 2 batches of 3 and skip filtered/busy PRs 101..104"
        );

        // Check 2: shrinks failed batch to 1-by-1 retries ([PR_1], [PR_2]->502 skipped, [PR_3]) = 3 pts,
        // leaving 1 pt for 1 unchecked PR ([PR_7])! PR_1 and PR_3 recover cleanly!
        detail_batches.lock().unwrap().clear();
        let scan2 = run_async(poll_pr_checks("t", &query, &mut state, &empty, now, &skip, &[])).unwrap();
        let nums2: Vec<u64> = scan2.matches.iter().map(|m| m.pr.number).collect();
        assert_eq!(nums2, vec![1, 3], "1-by-1 retry must recover PR_1 and PR_3 while isolating bad PR_2");
        assert_eq!(
            *detail_batches.lock().unwrap(),
            vec![
                vec!["PR_1".to_owned()],
                vec!["PR_2".to_owned()],
                vec!["PR_3".to_owned()],
                vec!["PR_7".to_owned()],
            ]
        );

        // Check 3: rotates to remaining unchecked FAILURE-rollup PRs [PR_8, PR_9] (plus PR_4 to fill batch of 3 ->
        // hits RESOURCE_LIMITS_EXCEEDED on PR_9!), then next batch checks [PR_5, PR_6, PR_1].
        detail_batches.lock().unwrap().clear();
        let scan3 = run_async(poll_pr_checks("t", &query, &mut state, &empty, now, &skip, &[])).unwrap();
        let nums3: Vec<u64> = scan3.matches.iter().map(|m| m.pr.number).collect();
        assert_eq!(nums3, vec![1, 5, 6]);
        assert_eq!(
            *detail_batches.lock().unwrap(),
            vec![
                vec!["PR_8".to_owned(), "PR_9".to_owned(), "PR_4".to_owned()],
                vec!["PR_5".to_owned(), "PR_6".to_owned(), "PR_1".to_owned()],
            ]
        );

        // Check 4: retries [PR_8], [PR_9], [PR_4] 1-by-1 -> PR_8 (FAILURE rollup but green rerun!) matches ChecksPassed!
        detail_batches.lock().unwrap().clear();
        let scan4 = run_async(poll_pr_checks("t", &query, &mut state, &empty, now, &skip, &[])).unwrap();
        let nums4: Vec<u64> = scan4.matches.iter().map(|m| m.pr.number).collect();
        assert!(nums4.contains(&8), "PR_8 (FAILURE rollup, green rerun) must be reached via rotation and judged green: {nums4:?}");
        assert!(nums4.contains(&9), "PR_9 must succeed when shrunk to a 1-PR retry: {nums4:?}");
        // Verify none of the filtered-out PRs (101..104) ever entered a detail call.
        for batch in detail_batches.lock().unwrap().iter() {
            for id in batch {
                assert!(!matches!(id.as_str(), "PR_101" | "PR_102" | "PR_103" | "PR_104"));
            }
        }
    }

    #[test]
    fn poll_prs_reviews_accepts_human_maintainers_who_can_push_and_rejects_bots() {
        // M4: Maintainers with private org membership have authorAssociation=CONTRIBUTOR + authorCanPushToRepository=true.
        // Human users who can push count; bots with push access stay out unless already allowed by association.
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, body| {
            if target == "/graphql" {
                let mut pr = gql_pr_node(60, "Maintainer review", "OPEN", false, "feat/60", "sha60", "main", &[], "2026-10-18T10:00:00Z", "2026-10-19T10:10:00Z", None);
                pr["reviews"] = serde_json::json!({
                    "nodes": [
                        // Private-membership human maintainer: CONTRIBUTOR + authorCanPushToRepository=true -> ACCEPTED
                        { "databaseId": 1, "state": "CHANGES_REQUESTED", "authorAssociation": "CONTRIBUTOR", "authorCanPushToRepository": true, "author": { "__typename": "User", "login": "private-maint" }, "body": "Fix race", "url": "https://github.com/acme/app/pull/60#r1", "submittedAt": "2026-10-19T10:05:00Z" },
                        // Bot with push access and NONE/CONTRIBUTOR association -> REJECTED
                        { "databaseId": 2, "state": "CHANGES_REQUESTED", "authorAssociation": "CONTRIBUTOR", "authorCanPushToRepository": true, "author": { "__typename": "Bot", "login": "coderabbitai" }, "body": "Nit", "url": "https://github.com/acme/app/pull/60#r2", "submittedAt": "2026-10-19T10:06:00Z" },
                        { "databaseId": 3, "state": "APPROVED", "authorAssociation": "NONE", "authorCanPushToRepository": true, "author": { "__typename": "User", "login": "auto-review[bot]" }, "body": "LGTM", "url": "https://github.com/acme/app/pull/60#r3", "submittedAt": "2026-10-19T10:06:30Z" },
                        // Bot that was already let in by association (COLLABORATOR) -> STILL ACCEPTED
                        { "databaseId": 4, "state": "APPROVED", "authorAssociation": "COLLABORATOR", "authorCanPushToRepository": true, "author": { "__typename": "Bot", "login": "trusted-bot" }, "body": "OK", "url": "https://github.com/acme/app/pull/60#r4", "submittedAt": "2026-10-19T10:07:00Z" },
                        // Outside human contributor who CANNOT push -> REJECTED
                        { "databaseId": 5, "state": "CHANGES_REQUESTED", "authorAssociation": "CONTRIBUTOR", "authorCanPushToRepository": false, "author": { "__typename": "User", "login": "outsider" }, "body": "Nope", "url": "https://github.com/acme/app/pull/60#r5", "submittedAt": "2026-10-19T10:08:00Z" },
                        // Enterprise human user who can push -> ACCEPTED
                        { "databaseId": 6, "state": "APPROVED", "authorAssociation": "NONE", "authorCanPushToRepository": true, "author": { "__typename": "EnterpriseUserAccount", "login": "ent-maint" }, "body": "Ship", "url": "https://github.com/acme/app/pull/60#r6", "submittedAt": "2026-10-19T10:09:00Z" },
                    ]
                });
                let q = body["query"].as_str().unwrap_or_default();
                assert!(q.contains("authorCanPushToRepository"), "review query must fetch authorCanPushToRepository");
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pr] } } }
                }))
            } else if target.starts_with("/repos/acme/app/pulls/60/reviews/") {
                MockResponse::ok(serde_json::json!([]))
            } else {
                MockResponse::err(500, &format!("unexpected {target}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let q_changes = PrQuery { repo: "acme/app", event: PrEvent::ChangesRequested, base: "", label: "", drafts: false, forks: false, since };
        let changes: Vec<u64> = run_async(poll_prs("t", &q_changes, None, &|_| false, &[]))
            .unwrap()
            .matches
            .into_iter()
            .map(|m| m.review.unwrap().id)
            .collect();
        assert_eq!(changes, vec![1], "human maintainer who can push (#1) accepted; bots (#2) and non-push outsider (#5) rejected");

        let q_approved = PrQuery { repo: "acme/app", event: PrEvent::Approved, base: "", label: "", drafts: false, forks: false, since };
        let approved: Vec<u64> = run_async(poll_prs("t", &q_approved, None, &|_| false, &[]))
            .unwrap()
            .matches
            .into_iter()
            .map(|m| m.review.unwrap().id)
            .collect();
        assert_eq!(approved, vec![4, 6], "COLLABORATOR bot (#4) and enterprise human with push (#6) accepted; [bot] (#3) rejected");
    }

    #[test]
    fn poll_prs_and_checks_handle_renamed_repos_while_still_refusing_deleted_forks() {
        // M-C: Querying an old slug ("facebook/jest") returns repository.nameWithOwner = "jestjs/jest"
        // and headRepository.nameWithOwner = "jestjs/jest" with isCrossRepository = false.
        // Same-repo PRs must NOT be treated as forks, while real forks and deleted forks stay refused.
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(|target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("nodes(ids:") {
                let ids: Vec<String> = body["variables"]["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                let nodes: Vec<Value> = ids
                    .iter()
                    .map(|id| {
                        let n: u64 = id.strip_prefix("PR_").unwrap().parse().unwrap();
                        serde_json::json!({
                            "id": id, "state": "OPEN", "number": n, "headRefOid": format!("sha{n}"),
                            "commits": {
                                "nodes": [{
                                    "commit": {
                                        "oid": format!("sha{n}"),
                                        "statusCheckRollup": {
                                            "contexts": {
                                                "pageInfo": { "hasNextPage": false, "endCursor": null },
                                                "nodes": [gql_workflow_check_run(n, "ci", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None)]
                                            }
                                        },
                                        "checkSuites": { "nodes": [] }
                                    }
                                }]
                            }
                        })
                    })
                    .collect();
                return MockResponse::ok(serde_json::json!({ "data": { "nodes": nodes } }));
            }
            // PR #1: same-repo PR after rename (isCrossRepository=false, headRepository=jestjs/jest) -> ACCEPTED
            let mut same = gql_pr_node(1, "Renamed same-repo", "OPEN", false, "feat/1", "sha1", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", None);
            same["headRepository"] = serde_json::json!({ "nameWithOwner": "jestjs/jest" });
            same["isCrossRepository"] = serde_json::json!(false);
            same["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha1", "statusCheckRollup": { "state": "SUCCESS" } } }] });
            // PR #2: real fork (isCrossRepository=true) -> REFUSED
            let mut fork = gql_pr_node(2, "Real fork", "OPEN", false, "feat/2", "sha2", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", None);
            fork["headRepository"] = serde_json::json!({ "nameWithOwner": "stranger/jest" });
            fork["isCrossRepository"] = serde_json::json!(true);
            fork["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha2", "statusCheckRollup": { "state": "SUCCESS" } } }] });
            // PR #3: deleted fork (headRepository=null, even if isCrossRepository=false) -> REFUSED
            let mut deleted = gql_pr_node(3, "Deleted fork", "OPEN", false, "feat/3", "sha3", "main", &[], "2026-10-19T10:05:00Z", "2026-10-19T10:05:00Z", None);
            deleted["headRepository"] = Value::Null;
            deleted["isCrossRepository"] = serde_json::json!(false);
            deleted["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha3", "statusCheckRollup": { "state": "SUCCESS" } } }] });
            MockResponse::ok(serde_json::json!({
                "data": {
                    "repository": {
                        "nameWithOwner": "jestjs/jest",
                        "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [same, fork, deleted] }
                    }
                }
            }))
        });
        let _guard = TestApiGuard::set(addr);

        let q_open = PrQuery { repo: "facebook/jest", event: PrEvent::Opened, base: "", label: "", drafts: false, forks: false, since };
        let opened: Vec<u64> = run_async(poll_prs("t", &q_open, None, &|_| false, &[])).unwrap().matches.into_iter().map(|m| m.pr.number).collect();
        assert_eq!(opened, vec![1], "renamed repo same-repo PR must match while real & deleted forks stay refused");

        let q_pass = PrQuery { repo: "facebook/jest", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let passed: Vec<u64> = run_async(poll_pr_checks("t", &q_pass, &mut ChecksState::default(), &HashSet::new(), Utc::now(), &|_| false, &[]))
            .unwrap()
            .matches
            .into_iter()
            .map(|m| m.pr.number)
            .collect();
        assert_eq!(passed, vec![1]);
    }

    #[test]
    fn poll_pr_checks_budgets_context_pages_stops_early_on_pending_and_carries_remainder() {
        // M-D:
        // 1. A PR with >100 contexts whose page 1 shows a pending check stops paging immediately (0 extra calls).
        // 2. A batched PR with 351 completed contexts charges extra pages against DETAIL_POINT_BUDGET (4),
        //    carries unfinished pages to the next check, and finishes evaluating on check 2.
        let since = "2026-10-19T10:00:00Z";
        let ctx_calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, String)>::new()));
        let ctx_bg = ctx_calls.clone();

        let (addr, _) = spawn_mock_github(move |target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                let mut pr1 = gql_pr_node(1, "Pending huge PR", "OPEN", false, "feat/1", "sha1", "main", &[], since, "2026-10-19T10:05:00Z", None);
                pr1["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha1", "statusCheckRollup": { "state": "FAILURE" } } }] });
                let mut pr2 = gql_pr_node(2, "Settled huge PR", "OPEN", false, "feat/2", "sha2", "main", &[], since, "2026-10-19T10:05:00Z", None);
                pr2["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": "sha2", "statusCheckRollup": { "state": "FAILURE" } } }] });
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "nameWithOwner": "acme/app", "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pr1, pr2] } } }
                }))
            } else if q.contains("nodes(ids:") {
                let ids: Vec<String> = body["variables"]["ids"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                let page1_pending = vec![
                    gql_workflow_check_run(1, "fail-1", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:02:00Z"), None, None),
                    gql_workflow_check_run(2, "still-running", "CI", "pull_request", "IN_PROGRESS", None, None, Some("2026-10-19T10:02:00Z"), None),
                ];
                let page1_done: Vec<Value> = (1..=100)
                    .map(|i| gql_workflow_check_run(i, &format!("job-{i}"), "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:02:00Z"), None, None))
                    .collect();
                let nodes: Vec<Value> = ids
                    .iter()
                    .map(|id| match id.as_str() {
                        "PR_1" => serde_json::json!({
                            "id": "PR_1", "state": "OPEN", "number": 1, "headRefOid": "sha1",
                            "commits": { "nodes": [{ "commit": { "oid": "sha1", "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": true, "endCursor": "p1-should-never-fetch" }, "nodes": page1_pending } }, "checkSuites": { "nodes": [] } } }] }
                        }),
                        "PR_2" => serde_json::json!({
                            "id": "PR_2", "state": "OPEN", "number": 2, "headRefOid": "sha2",
                            "commits": { "nodes": [{ "commit": { "oid": "sha2", "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": true, "endCursor": "ctx-p1" }, "nodes": page1_done } }, "checkSuites": { "nodes": [] } } }] }
                        }),
                        _ => Value::Null,
                    })
                    .collect();
                MockResponse::ok(serde_json::json!({ "data": { "nodes": nodes } }))
            } else if q.contains("object(oid:") {
                let oid = body["variables"]["oid"].as_str().unwrap_or_default().to_owned();
                let after = body["variables"]["after"].as_str().unwrap_or_default().to_owned();
                ctx_bg.lock().unwrap().push((oid.clone(), after.clone()));
                assert_ne!(oid, "sha1", "PR_1 had a pending check on page 1 and must NOT fetch extra pages");
                let (range, next_cursor, fail_last) = match after.as_str() {
                    "ctx-p1" => (101u64..=200, Some("ctx-p2"), false),
                    "ctx-p2" => (201u64..=300, Some("ctx-p3"), false),
                    "ctx-p3" => (301u64..=350, None, true),
                    other => return MockResponse::err(500, &format!("unexpected ctx cursor {other}")),
                };
                let mut nodes: Vec<Value> = range
                    .map(|i| gql_workflow_check_run(i, &format!("job-{i}"), "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:03:00Z"), None, None))
                    .collect();
                if fail_last {
                    nodes.push(gql_workflow_check_run(351, "late-fail", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:05:00Z"), None, None));
                }
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "object": { "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": next_cursor.is_some(), "endCursor": next_cursor }, "nodes": nodes } } } } }
                }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksFailed, base: "", label: "", drafts: false, forks: false, since };
        let mut state = ChecksState::default();
        let empty = HashSet::new();
        let now = Utc::now();

        // Check 1: batch [PR_1, PR_2] costs 2 pts -> budget_left = 2.
        // PR_1 stops at page 1 (0 context calls). PR_2 spends 2 pts on ctx-p1 and ctx-p2, then carries ctx-p3 to Check 2!
        let scan1 = run_async(poll_pr_checks("t", &query, &mut state, &empty, now, &|_| false, &[])).unwrap();
        assert!(scan1.matches.is_empty(), "PR_2 must carry unfinished page 4 instead of evaluating partial checks");
        assert_eq!(
            *ctx_calls.lock().unwrap(),
            vec![("sha2".into(), "ctx-p1".into()), ("sha2".into(), "ctx-p2".into())],
            "check 1 must respect DETAIL_POINT_BUDGET=4 (2 batch + 2 context pages) and skip PR_1 extra pages"
        );

        // Check 2: resumes PR_2 from ctx-p3 (1 pt), finds late-fail, and returns ChecksFailed match!
        ctx_calls.lock().unwrap().clear();
        let scan2 = run_async(poll_pr_checks("t", &query, &mut state, &empty, now, &|_| false, &[])).unwrap();
        assert_eq!(scan2.matches.len(), 1);
        assert_eq!(scan2.matches[0].pr.number, 2);
        assert_eq!(scan2.matches[0].checks.as_ref().unwrap().total, 351);
        assert_eq!(*ctx_calls.lock().unwrap(), vec![("sha2".into(), "ctx-p3".into())]);
    }

    #[test]
    fn poll_pr_checks_preserves_matches_on_partial_error_and_tolerates_not_found_beside_good_node() {
        // Small #2:
        // - Batch 1 ([PR_1, PR_2, PR_3]) has PR_2 missing (NOT_FOUND beside valid nodes) -> PR_1 & PR_3 still match!
        // - Batch 2 ([PR_4, PR_5]) hits 429 rate limit -> poll returns Ok with PR_1 & PR_3 preserved AND error set!
        let since = "2026-10-19T10:00:00Z";
        let (addr, _) = spawn_mock_github(move |target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                let nodes: Vec<Value> = (1u64..=5)
                    .map(|n| {
                        let mut pr = gql_pr_node(n, &format!("PR #{n}"), "OPEN", false, &format!("feat/{n}"), &format!("sha{n}"), "main", &[], since, "2026-10-19T10:05:00Z", None);
                        pr["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": format!("sha{n}"), "statusCheckRollup": { "state": "SUCCESS" } } }] });
                        pr
                    })
                    .collect();
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "nameWithOwner": "acme/app", "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": nodes } } }
                }))
            } else if q.contains("nodes(ids:") {
                let ids: Vec<String> = body["variables"]["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                if ids.iter().any(|id| id == "PR_4") {
                    return MockResponse::err(429, "Too Many Requests");
                }
                let make_ok = |n: u64| serde_json::json!({
                    "id": format!("PR_{n}"), "state": "OPEN", "number": n, "headRefOid": format!("sha{n}"),
                    "commits": { "nodes": [{ "commit": { "oid": format!("sha{n}"), "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [gql_workflow_check_run(n, "ci", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None)] } }, "checkSuites": { "nodes": [] } } }] }
                });
                MockResponse::ok(serde_json::json!({
                    "data": { "nodes": [make_ok(1), Value::Null, make_ok(3)] },
                    "errors": [{ "type": "NOT_FOUND", "path": ["nodes", 1], "message": "Could not resolve to a node with the global id of 'PR_2'." }]
                }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let scan = run_async(poll_pr_checks("t", &query, &mut ChecksState::default(), &HashSet::new(), Utc::now(), &|_| false, &[])).unwrap();
        let nums: Vec<u64> = scan.matches.iter().map(|m| m.pr.number).collect();
        assert_eq!(nums, vec![1, 3], "NOT_FOUND beside valid nodes and later batch 429 must keep PR_1 and PR_3");
        assert!(scan.error.as_deref().is_some_and(is_rate_limited), "later 429 error must still be reported: {:?}", scan.error);
    }

    #[test]
    fn poll_pr_checks_prioritizes_confirming_skips_unchanged_settled_and_resets_on_count_change() {
        // M-A unit proof:
        // - Confirming-green PR is always read FIRST (tier 0).
        // - Settled unchanged non-matching PRs are NOT re-read until 30m pass, then ARE re-read as safety net.
        // - A FAILURE-rollup PR whose pending count drops from 2 -> 0 (while rollup.state stays FAILURE) resets
        //   immediately and is read on that very check.
        let since = "2026-10-19T10:00:00Z";
        let phase = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(1));
        let phase_bg = phase.clone();
        let read_ids = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let read_bg = read_ids.clone();

        let (addr, _) = spawn_mock_github(move |target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            let ph = phase_bg.load(std::sync::atomic::Ordering::SeqCst);
            if q.contains("pullRequests(") {
                // PR #1: settled old failed PR (never changes).
                let mut pr1 = gql_pr_node(1, "Old red", "OPEN", false, "feat/1", "sha1", "main", &[], since, "2026-10-19T10:05:00Z", None);
                pr1["commits"] = serde_json::json!({
                    "nodes": [{ "commit": { "oid": "sha1", "statusCheckRollup": {
                        "state": "FAILURE",
                        "contexts": { "checkRunCount": 1, "checkRunCountsByState": [{ "state": "FAILURE", "count": 1 }], "statusContextCount": 0, "statusContextCountsByState": [] }
                    } } }]
                });
                // PR #2: FAILURE rollup with 2 IN_PROGRESS in phase 1, then drops to 0 pending (all completed) in phase 2!
                let mut pr2 = gql_pr_node(2, "Finishing red", "OPEN", false, "feat/2", "sha2", "main", &[], since, "2026-10-19T10:05:00Z", None);
                let pr2_counts = if ph == 1 {
                    serde_json::json!([{ "state": "FAILURE", "count": 1 }, { "state": "IN_PROGRESS", "count": 2 }])
                } else {
                    serde_json::json!([{ "state": "FAILURE", "count": 1 }, { "state": "SUCCESS", "count": 2 }])
                };
                pr2["commits"] = serde_json::json!({
                    "nodes": [{ "commit": { "oid": "sha2", "statusCheckRollup": {
                        "state": "FAILURE",
                        "contexts": { "checkRunCount": 3, "checkRunCountsByState": pr2_counts, "statusContextCount": 0, "statusContextCountsByState": [] }
                    } } }]
                });
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "nameWithOwner": "acme/app", "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pr1, pr2] } } }
                }))
            } else if q.contains("nodes(ids:") {
                let ids: Vec<String> = body["variables"]["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                read_bg.lock().unwrap().push(ids.clone());
                let nodes: Vec<Value> = ids
                    .iter()
                    .map(|id| {
                        let n: u64 = id.strip_prefix("PR_").unwrap().parse().unwrap();
                        let ctxs = if n == 1 {
                            // Old failure BEFORE since -> settled non-match!
                            vec![gql_workflow_check_run(1, "ci", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T09:00:00Z"), None, None)]
                        } else if ph == 1 {
                            vec![
                                gql_workflow_check_run(20, "lint", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:05:00Z"), None, None),
                                gql_workflow_check_run(21, "test", "CI", "pull_request", "IN_PROGRESS", None, None, Some("2026-10-19T10:05:00Z"), None),
                            ]
                        } else {
                            vec![
                                gql_workflow_check_run(20, "lint", "CI", "pull_request", "COMPLETED", Some("FAILURE"), Some("2026-10-19T10:05:00Z"), None, None),
                                gql_workflow_check_run(21, "test", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:06:00Z"), None, None),
                            ]
                        };
                        serde_json::json!({
                            "id": id, "state": "OPEN", "number": n, "headRefOid": format!("sha{n}"),
                            "commits": { "nodes": [{ "commit": { "oid": format!("sha{n}"), "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": ctxs } }, "checkSuites": { "nodes": [] } } }] }
                        })
                    })
                    .collect();
                MockResponse::ok(serde_json::json!({ "data": { "nodes": nodes } }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksFailed, base: "", label: "", drafts: false, forks: false, since };
        let mut state = ChecksState::default();
        let empty = HashSet::new();
        let t0 = DateTime::parse_from_rfc3339("2026-10-19T10:10:00Z").unwrap().with_timezone(&Utc);

        // Poll 1: PR #1 is settled (old failure <= since), PR #2 is still pending.
        let s1 = run_async(poll_pr_checks("t", &query, &mut state, &empty, t0, &|_| false, &[])).unwrap();
        assert!(s1.matches.is_empty());
        assert_eq!(*read_ids.lock().unwrap(), vec![vec!["PR_1".to_owned(), "PR_2".to_owned()]]);

        // Poll 2 (+1m, phase 2): PR #2 pending drops 2 -> 0 (rollup.state is STILL FAILURE!).
        // PR #1 is settled and unchanged -> SKIPPED! Only PR #2 is read and matches ChecksFailed!
        phase.store(2, std::sync::atomic::Ordering::SeqCst);
        read_ids.lock().unwrap().clear();
        let s2 = run_async(poll_pr_checks("t", &query, &mut state, &empty, t0 + chrono::Duration::minutes(1), &|_| false, &[])).unwrap();
        assert_eq!(s2.matches.iter().map(|m| m.pr.number).collect::<Vec<_>>(), vec![2]);
        assert_eq!(*read_ids.lock().unwrap(), vec![vec!["PR_2".to_owned()]], "settled PR_1 must be skipped while changed PR_2 is read immediately");

        // Poll 3 (+31m): safety-net re-read kicks in for settled PR_1!
        read_ids.lock().unwrap().clear();
        let skip_pr2 = |k: &str| k.contains("#2:");
        let _ = run_async(poll_pr_checks("t", &query, &mut state, &empty, t0 + chrono::Duration::minutes(31), &skip_pr2, &[])).unwrap();
        assert_eq!(*read_ids.lock().unwrap(), vec![vec!["PR_1".to_owned()]], "settled PR_1 must re-read after 30m safety net");
    }

    #[test]
    fn poll_pr_checks_tier_zero_sorts_by_last_checked_then_number_and_drops_carry_on_error() {
        // Item 1 (tier 0 order) + Item 4a (drop pending_contexts on non-overload error).
        let since = "2026-10-19T10:00:00Z";
        let read_ids = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
        let read_bg = read_ids.clone();
        let fail_ctx = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fail_ctx_bg = fail_ctx.clone();

        let (addr, _) = spawn_mock_github(move |target, body| {
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                let nodes: Vec<Value> = (1u64..=9)
                    .map(|n| {
                        let mut pr = gql_pr_node(n, &format!("PR #{n}"), "OPEN", false, &format!("feat/{n}"), &format!("sha{n}"), "main", &[], since, "2026-10-19T10:05:00Z", None);
                        pr["commits"] = serde_json::json!({ "nodes": [{ "commit": { "oid": format!("sha{n}"), "statusCheckRollup": { "state": "SUCCESS" } } }] });
                        pr
                    })
                    .collect();
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "nameWithOwner": "acme/app", "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": nodes } } }
                }))
            } else if q.contains("nodes(ids:") {
                let ids: Vec<String> = body["variables"]["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                read_bg.lock().unwrap().push(ids.clone());
                let nodes: Vec<Value> = ids
                    .iter()
                    .map(|id| {
                        let n: u64 = id.strip_prefix("PR_").unwrap().parse().unwrap();
                        let ctxs = vec![gql_workflow_check_run(n, "ci", "CI", "pull_request", "COMPLETED", Some("SUCCESS"), Some("2026-10-19T10:05:00Z"), None, None)];
                        serde_json::json!({
                            "id": id, "state": "OPEN", "number": n, "headRefOid": format!("sha{n}"),
                            "commits": { "nodes": [{ "commit": { "oid": format!("sha{n}"), "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": ctxs } }, "checkSuites": { "nodes": [] } } }] }
                        })
                    })
                    .collect();
                MockResponse::ok(serde_json::json!({ "data": { "nodes": nodes } }))
            } else if q.contains("object(oid:") {
                if fail_ctx_bg.load(std::sync::atomic::Ordering::SeqCst) {
                    return MockResponse::err(429, "Too Many Requests");
                }
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "object": { "statusCheckRollup": { "contexts": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [] } } } } }
                }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "acme/app", event: PrEvent::ChecksPassed, base: "", label: "", drafts: false, forks: false, since };
        let mut state = ChecksState::default();
        let confirming: HashSet<String> = (1u64..=9)
            .map(|n| pr_match_key("acme/app", n, PrEvent::ChecksPassed, &format!("sha{n}"), None))
            .collect();
        let t0 = DateTime::parse_from_rfc3339("2026-10-19T10:10:00Z").unwrap().with_timezone(&Utc);

        // Check 1: all 9 confirming PRs have last_checked=0, so PRs #1..#6 are read (budget=4 -> 2 batches of 3).
        let _ = run_async(poll_pr_checks("t", &query, &mut state, &confirming, t0, &|_| false, &[])).unwrap();
        assert_eq!(
            *read_ids.lock().unwrap(),
            vec![vec!["PR_1".to_owned(), "PR_2".to_owned(), "PR_3".to_owned()], vec!["PR_4".to_owned(), "PR_5".to_owned(), "PR_6".to_owned()]]
        );

        // Check 2: tier 0 sorts by last_checked then number -> PRs #7..#9 (last_checked=0) MUST be read before #1..#3!
        read_ids.lock().unwrap().clear();
        let _ = run_async(poll_pr_checks("t", &query, &mut state, &confirming, t0 + chrono::Duration::minutes(1), &|_| false, &[])).unwrap();
        assert_eq!(
            *read_ids.lock().unwrap(),
            vec![vec!["PR_7".to_owned(), "PR_8".to_owned(), "PR_9".to_owned()], vec!["PR_1".to_owned(), "PR_2".to_owned(), "PR_3".to_owned()]],
            "tier 0 confirming PRs must rotate by last_checked then number"
        );

        // Item 4a: Seed a carried context page on PR_1 and fail it with a non-overload 429 error.
        // The carry MUST be dropped so PR_1 does not stay stuck ahead of all other detail reads on Check 4.
        state.candidates.get_mut("PR_1").unwrap().pending_contexts = Some(PendingContexts {
            head_sha: "sha1".into(),
            contexts: vec![],
            suites: vec![],
            cursor: "bad-cur".into(),
            pages_fetched: 1,
        });
        fail_ctx.store(true, std::sync::atomic::Ordering::SeqCst);
        read_ids.lock().unwrap().clear();
        let s3 = run_async(poll_pr_checks("t", &query, &mut state, &confirming, t0 + chrono::Duration::minutes(2), &|_| false, &[])).unwrap();
        assert!(s3.error.is_some(), "non-overload carried page error must surface");
        assert!(state.candidates["PR_1"].pending_contexts.is_none(), "non-overload error must drop pending_contexts carry");

        // Check 4: normal detail reads resume without getting stuck on PR_1's failed carry.
        read_ids.lock().unwrap().clear();
        let s4 = run_async(poll_pr_checks("t", &query, &mut state, &confirming, t0 + chrono::Duration::minutes(3), &|_| false, &[])).unwrap();
        assert!(s4.error.is_none());
        assert_eq!(s4.matches.len(), 6, "next check must proceed cleanly with full detail budget");
    }

    #[test]
    fn poll_prs_uses_canonical_name_with_owner_for_review_comments_on_renamed_repo() {
        // Item 4b + Item 3 pr_head_state:
        // Configured repo is oldorg/app; GitHub canonical nameWithOwner is neworg/app.
        // Both list-scan and retry review comment fetches must hit /repos/neworg/app/..., never /repos/oldorg/app/...
        let since = "2026-10-19T10:00:00Z";
        let rest_targets = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let rest_bg = rest_targets.clone();
        let pr_state_mode = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let mode_bg = pr_state_mode.clone();

        let (addr, _) = spawn_mock_github(move |target, body| {
            if target.starts_with("/repos/") {
                rest_bg.lock().unwrap().push(target.to_owned());
                assert!(target.starts_with("/repos/neworg/app/"), "must use canonical nameWithOwner, got {target}");
                return MockResponse::ok(serde_json::json!([{ "path": "src/lib.rs", "line": 12, "body": "Please fix." }]));
            }
            assert_eq!(target, "/graphql");
            let q = body["query"].as_str().unwrap_or_default();
            if q.contains("pullRequests(") {
                let mut pr1 = gql_pr_node(1, "List PR", "OPEN", false, "feat/1", "sha1", "main", &[], since, "2026-10-19T10:05:00Z", None);
                pr1["isCrossRepository"] = serde_json::json!(false);
                pr1["headRepository"] = serde_json::json!({ "nameWithOwner": "neworg/app" });
                pr1["reviews"] = serde_json::json!({
                    "nodes": [{
                        "databaseId": 501,
                        "state": "CHANGES_REQUESTED",
                        "body": "Fix it",
                        "submittedAt": "2026-10-19T10:05:00Z",
                        "authorAssociation": "MEMBER",
                        "authorCanPushToRepository": true,
                        "author": { "__typename": "User", "login": "bob" }
                    }]
                });
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "nameWithOwner": "neworg/app", "pullRequests": { "pageInfo": { "hasNextPage": false, "endCursor": null }, "nodes": [pr1] } } }
                }))
            } else if q.contains("pullRequest(number:") {
                let mode = mode_bg.load(std::sync::atomic::Ordering::SeqCst);
                if mode == 2 {
                    return MockResponse::err(500, "Internal Server Error");
                }
                let state = if mode == 1 { "CLOSED" } else { "OPEN" };
                let num = body["variables"]["number"].as_u64().unwrap();
                let mut pr = gql_pr_node(num, "Retry PR", state, false, "feat/retry", "sha-retry", "main", &[], "2026-10-19T09:00:00Z", "2026-10-19T09:30:00Z", None);
                pr["isCrossRepository"] = serde_json::json!(false);
                pr["headRepository"] = serde_json::json!({ "nameWithOwner": "neworg/app" });
                pr["reviews"] = serde_json::json!({
                    "nodes": [{
                        "databaseId": 502,
                        "state": "CHANGES_REQUESTED",
                        "body": "Retry fix",
                        "submittedAt": "2026-10-19T09:30:00Z",
                        "authorAssociation": "MEMBER",
                        "authorCanPushToRepository": true,
                        "author": { "__typename": "User", "login": "bob" }
                    }]
                });
                MockResponse::ok(serde_json::json!({
                    "data": { "repository": { "nameWithOwner": "neworg/app", "pullRequest": pr } }
                }))
            } else {
                MockResponse::err(500, &format!("unexpected query {q}"))
            }
        });
        let _guard = TestApiGuard::set(addr);

        let query = PrQuery { repo: "oldorg/app", event: PrEvent::ChangesRequested, base: "", label: "", drafts: false, forks: false, since };
        let retry_key = pr_match_key("oldorg/app", 2, PrEvent::ChangesRequested, "", Some(502));
        let scan = run_async(poll_prs("t", &query, None, &|_| false, &[retry_key])).unwrap();
        assert_eq!(scan.matches.len(), 2);
        assert!(scan.stale_retry_keys.is_empty());
        assert_eq!(
            *rest_targets.lock().unwrap(),
            vec![
                "/repos/neworg/app/pulls/1/reviews/501/comments?per_page=100".to_owned(),
                "/repos/neworg/app/pulls/2/reviews/502/comments?per_page=100".to_owned(),
            ]
        );

        // Verify pr_head_state reports OPEN, CLOSED, and Err on 500.
        assert_eq!(run_async(pr_head_state("t", "oldorg/app", 2)).unwrap(), Some(("OPEN".into(), "sha-retry".into())));
        pr_state_mode.store(1, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(run_async(pr_head_state("t", "oldorg/app", 2)).unwrap(), Some(("CLOSED".into(), "sha-retry".into())));
        pr_state_mode.store(2, std::sync::atomic::Ordering::SeqCst);
        assert!(run_async(pr_head_state("t", "oldorg/app", 2)).is_err());
    }
}
