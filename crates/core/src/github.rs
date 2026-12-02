//! GitHub, whose token lets any machine of the account clone its private repositories.

use base64::Engine;
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

/// The real GitHub, the default base of a `Client`.
pub const API: &str = "https://api.github.com";
/// A debug build's stand-in for `API`, a loopback http(s) address only (`slack::loopback_root`).
pub const API_ENV: &str = "PINNED_GITHUB_API";
/// Where a signed-in user creates the token pinned asks for, with the `repo` scope picked.
pub const TOKEN_PAGE: &str = "https://github.com/settings/tokens/new?scopes=repo&description=pinned";
/// Most repositories `repos` lists, newest push first.
const REPOS_LIMIT: usize = 500;
const ISSUES_PAGES: usize = 3;
const EVENTS_LOOKUPS_MAX: usize = 25;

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

    async fn get_with_link(&self, path: &str) -> Result<(Value, Option<String>), Error> {
        self.call_with_link("pinned", reqwest::Method::GET, path, None).await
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
        let link = response.headers().get("link").and_then(|v| v.to_str().ok()).map(str::to_owned);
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
        Ok((body, link))
    }
}

/// Whether a 403 means "too many requests" (a temporary failure) rather than "this token may not": GitHub sends
/// `x-ratelimit-remaining: 0`, or says so in the message.
pub fn rate_limited(remaining_header: Option<&str>, message: &str) -> bool {
    remaining_header.is_some_and(|v| v.trim() == "0") || message.to_lowercase().contains("rate limit")
}

/// Whether a formatted GitHub error string reports a rate limit (403 rate limit or 429).
pub fn is_rate_limited(error: &str) -> bool {
    error.starts_with("GitHub rate limit reached") || error.starts_with("GitHub answered 429")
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
/// and still carries `label` (case-insensitive) when `label` is non-empty. A 404 returns `Ok(None)`.
pub async fn issue_if_matching(token: &str, repo: &str, number: u64, label: &str) -> Result<Option<Issue>, String> {
    let slug = parse_repo(repo)?;
    let wanted_label = label.trim();
    let client = Client::new(token);
    let item = match client.get(&format!("/repos/{slug}/issues/{number}")).await {
        Ok(item) => item,
        Err(Error::Answered { status: 404, .. }) => return Ok(None),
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
) -> Result<Vec<Issue>, String> {
    let slug = parse_repo(repo)?;
    let since_dt = DateTime::parse_from_rfc3339(since).map_err(|e| format!("invalid GitHub watermark {since:?}: {e}"))?;
    let wanted_label = label.trim();
    let client = Client::new(token);
    let map_err = |e: Error| map_repo_error(&slug, e);
    let mut matched = Vec::new();
    let mut seen = HashSet::new();
    let mut events_lookups = 0;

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
                false
            };
            if include {
                matched.push(issue);
            }
        }
        if last {
            break;
        }
    }

    matched.sort_by(|a, b| {
        let ta = DateTime::parse_from_rfc3339(&a.created_at).ok();
        let tb = DateTime::parse_from_rfc3339(&b.created_at).ok();
        ta.cmp(&tb).then_with(|| a.number.cmp(&b.number))
    });
    Ok(matched)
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
    let base = reqwest::Url::parse(api_base).ok()?;
    let base_path = base.path().trim_end_matches('/');
    let expected_suffix = format!("/issues/{number}/events");
    let expected_repos = format!("{base_path}/repos/{slug}/issues/{number}/events");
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
            .and_then(|rest| rest.strip_suffix(&expected_suffix))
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

        let found = run_async(labeled_issues("ghp_test", "https://github.com/acme/app.git", "needs triage", since, &|n| n == 13)).unwrap();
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

        let found = run_async(labeled_issues("ghp_test", "acme/app", "", since, &|_| false)).unwrap();
        assert_eq!(found.iter().map(|i| i.number).collect::<Vec<_>>(), vec![20]);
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
        assert!(is_rate_limited(&e429), "{e429}");

        let e401 = run_async(labeled_issues("t", "acme/unauth", "", since, &|_| false)).unwrap_err();
        assert!(!is_rate_limited(&e401), "{e401}");

        let e403_perm = run_async(labeled_issues("t", "acme/forbidden", "", since, &|_| false)).unwrap_err();
        assert!(!is_rate_limited(&e403_perm), "{e403_perm}");
    }
}
