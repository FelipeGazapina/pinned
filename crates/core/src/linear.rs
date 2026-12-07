use chrono::{DateTime, FixedOffset, SecondsFormat, TimeDelta};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const API: &str = "https://api.linear.app/graphql";
/// A debug build's stand-in for `API`, a loopback http(s) address only (`slack::loopback_root`).
pub const API_ENV: &str = "PINNED_LINEAR_API";
/// Where a signed-in user creates the personal API key pinned asks for.
pub const KEY_PAGE: &str = "https://linear.app/settings/account/security";

#[derive(Serialize, Deserialize, Clone, Debug, schemars::JsonSchema)]
pub struct Account {
    pub name: String,
    pub email: String,
    pub organization: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct LinearUser {
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct StatusTransition {
    pub from: Option<String>,
    pub to: Option<String>,
    pub actor: Person,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AssigneeTransition {
    pub from: Option<Person>,
    pub to: Option<Person>,
    pub actor: Person,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default, PartialEq)]
pub struct IssueSnapshot {
    pub state: Option<String>,
    pub assignee: Option<Person>,
    pub labels: Vec<String>,
    pub team_key: String,
    pub team_name: String,
    pub project: Option<String>,
    #[serde(default)]
    pub last_status: Option<StatusTransition>,
    #[serde(default)]
    pub last_assignee: Option<AssigneeTransition>,
}

#[derive(Deserialize, Debug, PartialEq)]
pub struct Issue {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    #[serde(default)]
    pub history_id: Option<String>,
}

/// How urgent an issue pinned files is, as Linear ranks it.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Priority {
    None,
    Urgent,
    High,
    Medium,
    Low,
}

impl Priority {
    /// Linear's number for it: 0 for none, then 1 (urgent) to 4 (low).
    fn number(self) -> u8 {
        match self {
            Priority::None => 0,
            Priority::Urgent => 1,
            Priority::High => 2,
            Priority::Medium => 3,
            Priority::Low => 4,
        }
    }
}

/// One open issue's identity, for the decision model that decides whether a report already
/// exists as an issue.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct OpenIssue {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub url: String,
}

fn api() -> String {
    #[cfg(test)]
    if let Some(root) = API_ROOT.lock().unwrap().clone() {
        return root;
    }
    crate::slack::loopback_root(API_ENV, API)
}

/// Points Linear calls at `url` for a test. `None` restores the real API.
#[cfg(test)]
pub fn set_api(url: Option<String>) {
    *API_ROOT.lock().unwrap() = url;
}

#[cfg(test)]
static API_ROOT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

async fn send(key: &str, query: &str, variables: Value) -> Result<reqwest::Response, reqwest::Error> {
    reqwest::Client::new()
        .post(api())
        .timeout(crate::connectors::CALL_TIMEOUT)
        .header("Authorization", key)
        .json(&json!({ "query": query, "variables": variables }))
        .send()
        .await
}

async fn query(key: &str, query: &str, variables: Value) -> Result<Value, String> {
    let response = send(key, query, variables).await.map_err(|e| format!("Linear unreachable: {e}"))?;
    let status = response.status();
    let body: Value = response.json().await.map_err(|e| format!("Linear sent a bad response: {e}"))?;
    if let Some(message) = body["errors"][0]["message"].as_str() {
        return Err(format!("Linear: {message}"));
    }
    if !status.is_success() {
        return Err(format!("Linear answered {status}"));
    }
    Ok(body["data"].clone())
}

pub async fn account(key: &str) -> Result<Account, String> {
    let data = query(key, "{ viewer { name email organization { name } } }", json!({})).await?;
    let viewer = &data["viewer"];
    let field = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    Ok(Account {
        name: field(&viewer["name"]),
        email: field(&viewer["email"]),
        organization: field(&viewer["organization"]["name"]),
    })
}

pub async fn label_names(key: &str) -> Result<Vec<String>, String> {
    let data = query(key, "{ issueLabels(first: 250) { nodes { name } } }", json!({})).await?;
    let mut names: Vec<String> = data["issueLabels"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["name"].as_str().map(str::to_owned))
        .collect();
    names.sort_unstable_by_key(|n| n.to_lowercase());
    names.dedup();
    Ok(names)
}

/// Column names across every team, for suggesting a connector's columns.
pub async fn state_names(key: &str) -> Result<Vec<String>, String> {
    let data = query(key, "{ workflowStates(first: 250) { nodes { name } } }", json!({})).await?;
    let mut names: Vec<String> = data["workflowStates"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["name"].as_str().map(str::to_owned))
        .collect();
    names.sort_unstable_by_key(|n| n.to_lowercase());
    names.dedup_by_key(|n| n.to_lowercase());
    Ok(names)
}

/// Moves the issue to its team's column called `column`, ignoring case.
pub async fn move_issue(key: &str, issue: &str, column: &str) -> Result<(), String> {
    let data = query(
        key,
        "query($id: String!) { issue(id: $id) { identifier team { name states { nodes { id name } } } } }",
        json!({ "id": issue }),
    )
    .await?;
    let identifier = data["issue"]["identifier"].as_str().unwrap_or(issue).to_owned();
    let team = &data["issue"]["team"];
    let state = team["states"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(column)))
        .and_then(|s| s["id"].as_str())
        .ok_or_else(|| format!("team {} has no column named {column:?}", team["name"].as_str().unwrap_or("?")))?;
    let updated = query(
        key,
        "mutation($id: String!, $state: String!) { issueUpdate(id: $id, input: { stateId: $state }) { success } }",
        json!({ "id": issue, "state": state }),
    )
    .await?;
    match updated["issueUpdate"]["success"].as_bool() {
        Some(true) => Ok(()),
        _ => Err(format!("Linear refused to move {identifier} to {column:?}")),
    }
}

/// Team names, for suggesting the team a Slack connector files issues in.
pub async fn team_names(key: &str) -> Result<Vec<String>, String> {
    let data = query(key, "{ teams(first: 250) { nodes { name } } }", json!({})).await?;
    let mut names: Vec<String> = nodes(&data["teams"]).filter_map(|n| n["name"].as_str().map(str::to_owned)).collect();
    names.sort_unstable_by_key(|n| n.to_lowercase());
    Ok(names)
}

/// Active users in the Linear workspace, sorted case-insensitively by name and deduped by id.
pub async fn users(key: &str) -> Result<Vec<LinearUser>, String> {
    let data = query(key, "{ users(first: 250, filter: { active: { eq: true } }) { nodes { id name } } }", json!({})).await?;
    let mut seen = std::collections::BTreeSet::new();
    let mut users: Vec<LinearUser> = nodes(&data["users"])
        .filter_map(|n| {
            let id = n["id"].as_str()?.trim();
            let name = n["name"].as_str()?.trim();
            if id.is_empty() || !seen.insert(id.to_owned()) {
                return None;
            }
            Some(LinearUser { id: id.to_owned(), name: name.to_owned() })
        })
        .collect();
    users.sort_unstable_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then_with(|| a.id.cmp(&b.id)));
    Ok(users)
}

fn nodes(connection: &Value) -> impl Iterator<Item = &Value> {
    connection["nodes"].as_array().into_iter().flatten()
}

/// The ids of the team called `team`, by name or key, and of the label called `label`, which
/// may belong to the workspace or to that team. Both ignore case; an empty label resolves to none.
fn resolve(data: &Value, team: &str, label: &str) -> Result<(String, Option<String>), String> {
    let field = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_owned();
    let found = nodes(&data["teams"])
        .find(|t| [&t["name"], &t["key"]].iter().any(|v| v.as_str().is_some_and(|n| n.eq_ignore_ascii_case(team.trim()))))
        .ok_or_else(|| {
            let teams: Vec<String> = nodes(&data["teams"]).map(|t| format!("{} ({})", field(t, "name"), field(t, "key"))).collect();
            format!("Linear has no team named {team:?}; its teams are {}", teams.join(", "))
        })?;
    let team_id = field(found, "id");
    if label.trim().is_empty() {
        return Ok((team_id, None));
    }
    let label_id = nodes(&data["issueLabels"])
        .filter(|l| l["team"].is_null() || l["team"]["id"].as_str() == Some(&team_id))
        .find(|l| l["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(label.trim())))
        .map(|l| field(l, "id"))
        .ok_or_else(|| format!("team {} has no label named {label:?}", field(found, "name")))?;
    Ok((team_id, Some(label_id)))
}

/// The id of the user an issue pinned files is assigned to: `who`, by name, display name or email
/// ignoring case, or the owner of the API key when `who` is empty, since pinned files on their behalf.
fn assignee(data: &Value, who: &str) -> Result<String, String> {
    let who = who.trim();
    let id = if who.is_empty() {
        data["viewer"]["id"].as_str()
    } else {
        nodes(&data["users"])
            .find(|u| ["name", "displayName", "email"].iter().any(|k| u[k].as_str().is_some_and(|v| v.eq_ignore_ascii_case(who))))
            .and_then(|u| u["id"].as_str())
    };
    id.map(str::to_owned).ok_or_else(|| if who.is_empty() { "Linear did not say who owns the API key".into() } else { format!("Linear has no user named {who:?}") })
}

fn create_input(team: &str, assignee: &str, title: &str, description: &str, label: Option<&str>, priority: Option<Priority>) -> Value {
    let mut input = json!({ "teamId": team, "assigneeId": assignee, "title": title, "description": description });
    if let Some(label) = label {
        input["labelIds"] = json!([label]);
    }
    if let Some(priority) = priority {
        input["priority"] = json!(priority.number());
    }
    input
}

fn created(data: &Value) -> Result<Issue, String> {
    let result = &data["issueCreate"];
    if result["success"].as_bool() != Some(true) {
        return Err("Linear refused to create the issue".into());
    }
    serde_json::from_value(result["issue"].clone()).map_err(|e| format!("Linear sent a bad issue: {e}"))
}

/// Creates an issue in `team`, a team name or key, with the label called `label` unless it is empty,
/// assigned to the user `assignee` names, or to the owner of the API key when it is empty, at
/// `priority` when there is one, else at Linear's default.
pub async fn create_issue(
    key: &str,
    team: &str,
    title: &str,
    description: &str,
    label: &str,
    assignee: &str,
    priority: Option<Priority>,
) -> Result<Issue, String> {
    let data = query(
        key,
        "{ viewer { id } users(first: 250) { nodes { id name displayName email } } \
           teams(first: 250) { nodes { id key name } } issueLabels(first: 250) { nodes { id name team { id } } } }",
        json!({}),
    )
    .await?;
    let (team, label) = resolve(&data, team, label)?;
    let assignee = self::assignee(&data, assignee)?;
    let data = query(
        key,
        "mutation($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { id identifier title description url } } }",
        json!({ "input": create_input(&team, &assignee, title, description, label.as_deref(), priority) }),
    )
    .await?;
    created(&data)
}

/// The issue `id` names, either Linear's id or an identifier such as ENG-123.
pub async fn issue(key: &str, id: &str) -> Result<Issue, String> {
    let data = query(key, "query($id: String!) { issue(id: $id) { id identifier title description url } }", json!({ "id": id })).await?;
    if data["issue"].is_null() {
        return Err(format!("Linear has no issue {id}"));
    }
    serde_json::from_value(data["issue"].clone()).map_err(|e| format!("Linear sent a bad issue: {e}"))
}

/// The issues in `data` that were created after `since`, or had `label` added after it.
fn labeled(data: &Value, label: &str, since: &str) -> Result<Vec<Issue>, String> {
    let since = DateTime::parse_from_rfc3339(since).map_err(|e| format!("bad time {since:?}: {e}"))?;
    let parse_time = |v: &Value| v.as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok());
    let after = |v: &Value| parse_time(v).is_some_and(|t| t > since);
    let adds_label = |h: &Value| h["addedLabels"].as_array().into_iter().flatten().any(|l| l["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(label)));
    let mut out = Vec::new();
    for i in nodes(&data["issues"]) {
        let added = nodes(&i["history"])
            .filter(|h| after(&h["createdAt"]) && adds_label(h))
            .max_by_key(|h| parse_time(&h["createdAt"]));
        if !after(&i["createdAt"]) && added.is_none() {
            continue;
        }
        let mut issue: Issue = serde_json::from_value(i.clone()).map_err(|e| format!("Linear sent a bad issue: {e}"))?;
        issue.history_id = added.and_then(|h| h["id"].as_str()).filter(|id| !id.is_empty()).map(str::to_owned);
        out.push(issue);
    }
    Ok(out)
}

fn labeled_issues_query() -> &'static str {
    "query($label: String!, $since: DateTimeOrDuration!) {
       issues(first: 50, orderBy: updatedAt, filter: { updatedAt: { gt: $since }, labels: { some: { name: { eqIgnoreCase: $label } } } }) {
         nodes {
           id identifier title description url createdAt
           history(first: 50) { nodes { id createdAt addedLabels { name } } }
         }
       }
     }"
}

/// Issues carrying `label` that were created after `since` (RFC 3339), or that had `label` added
/// after it. Adding a label bumps `updatedAt`, so filtering on that finds both kinds.
pub async fn labeled_issues(key: &str, label: &str, since: &str) -> Result<Vec<Issue>, String> {
    let data = query(key, labeled_issues_query(), json!({ "label": label, "since": since })).await?;
    labeled(&data, label, since)
}

const SNAPSHOT_HISTORY_PAGES: usize = 5;

fn issue_snapshot_query() -> &'static str {
    "query($id: String!) {
       issue(id: $id) {
         state { name }
         assignee { id name }
         team { key name }
         project { name }
         labels(first: 100) { nodes { name } pageInfo { hasNextPage endCursor } }
         history(first: 50) { nodes { id createdAt actor { id name } fromState { name } toState { name } fromAssignee { id name } toAssignee { id name } } pageInfo { hasNextPage endCursor } }
       }
     }"
}

fn issue_labels_page_query() -> &'static str {
    "query($id: String!, $after: String!) {
       issue(id: $id) {
         labels(first: 100, after: $after) { nodes { name } pageInfo { hasNextPage endCursor } }
       }
     }"
}

fn issue_history_page_query() -> &'static str {
    "query($id: String!, $after: String!) {
       issue(id: $id) {
         history(first: 50, after: $after) { nodes { id createdAt actor { id name } fromState { name } toState { name } fromAssignee { id name } toAssignee { id name } } pageInfo { hasNextPage endCursor } }
       }
     }"
}

/// Reads the live state, assignee, team, project, full label list (paginating past 100 labels),
/// and most recent status/assignee transitions (paginating up to 5 pages of 50 history entries)
/// for a single Linear issue.
pub async fn issue_snapshot(key: &str, issue_id: &str) -> Result<IssueSnapshot, String> {
    let data = query(key, issue_snapshot_query(), json!({ "id": issue_id })).await?;
    let issue = &data["issue"];
    if issue.is_null() {
        return Err(format!("Linear has no issue {issue_id}"));
    }
    let (mut snapshot, mut status_at, mut assignee_at) = snapshot_with_times(issue);
    let mut label_page = issue["labels"]["pageInfo"].clone();
    loop {
        let Some(cursor) = (label_page["hasNextPage"].as_bool() == Some(true))
            .then(|| label_page["endCursor"].as_str())
            .flatten()
            .filter(|c| !c.is_empty())
        else {
            break;
        };
        let next = query(key, issue_labels_page_query(), json!({ "id": issue_id, "after": cursor })).await?;
        let labels = &next["issue"]["labels"];
        snapshot.labels.extend(nodes(labels).filter_map(|l| l["name"].as_str().map(str::to_owned)));
        label_page = labels["pageInfo"].clone();
    }
    let mut history_page = issue["history"]["pageInfo"].clone();
    for _ in 1..SNAPSHOT_HISTORY_PAGES {
        if snapshot.last_status.is_some() && snapshot.last_assignee.is_some() {
            break;
        }
        let Some(cursor) = (history_page["hasNextPage"].as_bool() == Some(true))
            .then(|| history_page["endCursor"].as_str())
            .flatten()
            .filter(|c| !c.is_empty())
        else {
            break;
        };
        let next = query(key, issue_history_page_query(), json!({ "id": issue_id, "after": cursor })).await?;
        let history = &next["issue"]["history"];
        merge_history_transitions(history, &mut snapshot.last_status, &mut status_at, &mut snapshot.last_assignee, &mut assignee_at);
        history_page = history["pageInfo"].clone();
    }
    Ok(snapshot)
}

/// Every open issue in `team`, a team name or key: id, identifier, title and url. Reads every
/// page Linear sends, however many issues there are, so a decision about an existing issue
/// sees all of them. An issue counts as open while its column is none of completed, canceled
/// or duplicate.
pub async fn open_issues(key: &str, team: &str) -> Result<Vec<OpenIssue>, String> {
    let data = query(key, "{ teams(first: 250) { nodes { id key name } } }", json!({})).await?;
    let names: Vec<String> = nodes(&data["teams"])
        .map(|t| format!("{} ({})", t["name"].as_str().unwrap_or("?"), t["key"].as_str().unwrap_or("?")))
        .collect();
    let team_id = nodes(&data["teams"])
        .find(|t| [&t["name"], &t["key"]].iter().any(|v| v.as_str().is_some_and(|n| n.eq_ignore_ascii_case(team.trim()))))
        .and_then(|t| t["id"].as_str())
        .map(str::to_owned)
        .ok_or_else(|| format!("Linear has no team named {team:?}; its teams are {}", names.join(", ")))?;
    let mut issues = vec![];
    let mut after: Option<String> = None;
    loop {
        let data = query(
            key,
            "query($team: ID!, $after: String) { issues(first: 100, after: $after, \
             filter: { team: { id: { eq: $team } }, state: { type: { nin: [\"completed\", \"canceled\", \"duplicate\"] } } }) { \
             nodes { id identifier title url } pageInfo { hasNextPage endCursor } } }",
            json!({ "team": team_id, "after": after }),
        )
        .await?;
        for node in nodes(&data["issues"]) {
            issues.push(serde_json::from_value(node.clone()).map_err(|e| format!("Linear sent a bad issue: {e}"))?);
        }
        match (data["issues"]["pageInfo"]["hasNextPage"].as_bool(), data["issues"]["pageInfo"]["endCursor"].as_str()) {
            (Some(true), Some(cursor)) => after = Some(cursor.to_owned()),
            _ => return Ok(issues),
        }
    }
}

/// A person in Linear: who made a change, or who an issue is assigned to.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Person {
    pub id: String,
    pub name: String,
}

/// What a `Change` changed: the issue's status, or its assignee.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChangeKind {
    Status,
    Assignee,
}

/// One change to an issue, read from its history: a status move, or an assignee change (an unassign too).
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub issue_id: String,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    /// Linear's id for the history entry. An entry that changes both status and assignee gives two changes with this id.
    pub history_id: String,
    /// When the change happened, as Linear sent it (RFC 3339).
    pub at: String,
    pub actor: Person,
    pub kind: ChangeKind,
    pub from_state: Option<String>,
    pub to_state: Option<String>,
    pub from_assignee: Option<Person>,
    pub to_assignee: Option<Person>,
    pub team_key: String,
    pub team_name: String,
    pub project: Option<String>,
}

/// Which issues a read covers: a team and a project, each by name or key. Empty means any.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    pub team: String,
    pub project: String,
}

/// The changes one read found. `read_to` is set only when the read stopped at its page cap: it is the newest
/// `updatedAt` among the issues read, and every issue updated before it was read. When `read_to` is Some, the caller
/// keeps its `since` and passes `read_to` as `from` to the next read. When it is None the read was complete, and the
/// caller may move `since` on and drop `from`.
#[derive(Debug, PartialEq)]
pub struct Changes {
    pub changes: Vec<Change>,
    pub read_to: Option<String>,
}

const CHANGES_PAGES: usize = 4;

/// The issues in a page of a changes read. A read is complete when a page holds fewer than this many, not when
/// Linear's page flags say so: the flags for the older pages of `last` are not checked against the live API, and a
/// read that trusted the wrong flag would stop at its first page and skip the rest. A full page asks for the next one.
const CHANGES_PAGE: usize = 50;

/// `last` with `before` reads from the oldest update forward: Linear sends each page oldest first, and the
/// `endCursor` of a page, its newest issue, is the `before` of the page after it.
fn changes_query(page: usize) -> String {
    format!(
        "query($filter: IssueFilter, $before: String) {{
  issues(last: {page}, before: $before, orderBy: updatedAt, filter: $filter) {{
    nodes {{ id identifier title description url updatedAt team {{ key name }} project {{ name }}
      history(first: 20) {{ nodes {{ id createdAt actor {{ id name }} fromState {{ name }} toState {{ name }}
        fromAssignee {{ id name }} toAssignee {{ id name }} }} }} }}
    pageInfo {{ endCursor }}
  }}
}}"
    )
}

/// The API's answer to a `viewer` query, by a hash of the API key: the map holds no key.
static VIEWERS: std::sync::Mutex<BTreeMap<[u8; 32], String>> = std::sync::Mutex::new(BTreeMap::new());

/// The changes to issues in `scope`, read from the oldest update up, four pages of `CHANGES_PAGE` issues at most.
/// `since` (RFC 3339) is the history floor: a change counts when it was made after `since`, whichever issue it is on.
/// `from` is the issue cursor. With None, the read takes the issues updated after `since`. With `Some(read_to)`
/// it takes the issues updated at or after `read_to`, so a read that resumes a capped one reads the issues at its
/// watermark again. Those come back with the same `history_id` and kind, so a caller drops a repeat by them.
/// When the cap stops the read, `read_to` is the newest `updatedAt` among the issues read. If that is `from`
/// itself, more issues than the cap share that millisecond and the read cannot get past it, so `read_to` is one
/// millisecond later instead, and the caller's loop ends. The one known skip is a tie beyond the cap at a single
/// millisecond: those issues are not read.
pub async fn changes(key: &str, since: &str, from: Option<&str>, scope: &Scope) -> Result<Changes, String> {
    read_changes(key, since, from, scope, CHANGES_PAGE).await
}

/// `changes` with `page` issues to a page. The tests read with a small page, so the four-page cap is reached with a
/// few issues.
async fn read_changes(key: &str, since: &str, from: Option<&str>, scope: &Scope, page: usize) -> Result<Changes, String> {
    since_time(since)?;
    let mut filter = match from {
        Some(from) => {
            since_time(from)?;
            json!({ "updatedAt": { "gte": from } })
        }
        None => json!({ "updatedAt": { "gt": since } }),
    };
    let team = scope.team.trim();
    if !team.is_empty() {
        filter["team"] = json!({ "or": [{ "key": { "eqIgnoreCase": team } }, { "name": { "eqIgnoreCase": team } }] });
    }
    let project = scope.project.trim();
    if !project.is_empty() {
        filter["project"] = json!({ "name": { "eqIgnoreCase": project } });
    }
    let mut changes = Vec::new();
    let mut read_to = None;
    let mut before: Option<String> = None;
    let query = changes_query(page);
    for _ in 0..CHANGES_PAGES {
        let data = strict_query(key, &query, json!({ "filter": filter.clone(), "before": before })).await?;
        let issues = nodes(&data["issues"]).count();
        changes.extend(changes_in(&data, since)?);
        read_to = later_update(&data, read_to);
        if issues < page {
            return Ok(Changes { changes, read_to: None });
        }
        let end = data["issues"]["pageInfo"]["endCursor"].as_str().ok_or("Linear sent a page with no cursor")?;
        before = Some(end.to_owned());
    }
    let read_to = read_to.ok_or("Linear sent a full read with no issues")?;
    let read_to = match from {
        Some(from) if since_time(from)? == since_time(&read_to)? => {
            (since_time(from)? + TimeDelta::milliseconds(1)).to_rfc3339_opts(SecondsFormat::Millis, true)
        }
        _ => read_to,
    };
    Ok(Changes { changes, read_to: Some(read_to) })
}

/// `query`, but a failure is named by its class only. Linear's message and its response body are text
/// from issues and people, so neither reaches the error.
async fn strict_query(key: &str, query: &str, variables: Value) -> Result<Value, String> {
    let response = send(key, query, variables).await.map_err(|_| "Linear did not answer".to_owned())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Linear answered {}", status.as_u16()));
    }
    let body: Value = response.json().await.map_err(|_| "Linear sent a bad response".to_owned())?;
    if !body["errors"].is_null() {
        return Err("Linear answered with a GraphQL error".into());
    }
    Ok(body["data"].clone())
}

fn since_time(since: &str) -> Result<DateTime<FixedOffset>, String> {
    DateTime::parse_from_rfc3339(since).map_err(|e| format!("bad time {since:?}: {e}"))
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn merge_history_transitions(
    history: &Value,
    last_status: &mut Option<StatusTransition>,
    status_at: &mut Option<DateTime<FixedOffset>>,
    last_assignee: &mut Option<AssigneeTransition>,
    assignee_at: &mut Option<DateTime<FixedOffset>>,
) {
    let person = |v: &Value| (!v.is_null()).then(|| Person { id: text(v, "id"), name: text(v, "name") });
    let name = |v: &Value| v["name"].as_str().map(str::to_owned);
    let parse_time = |v: &Value| v.as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok());
    for entry in nodes(history) {
        let at = parse_time(&entry["createdAt"]);
        if !entry["fromState"].is_null() || !entry["toState"].is_null() {
            let take = match (&*last_status, *status_at, at) {
                (None, _, _) => true,
                (Some(_), Some(prev), Some(curr)) => curr > prev,
                (Some(_), None, Some(_)) => true,
                _ => false,
            };
            if take {
                *status_at = at;
                *last_status = Some(StatusTransition {
                    from: name(&entry["fromState"]),
                    to: name(&entry["toState"]),
                    actor: person(&entry["actor"]).unwrap_or(Person { id: String::new(), name: String::new() }),
                });
            }
        }
        if !entry["fromAssignee"].is_null() || !entry["toAssignee"].is_null() {
            let take = match (&*last_assignee, *assignee_at, at) {
                (None, _, _) => true,
                (Some(_), Some(prev), Some(curr)) => curr > prev,
                (Some(_), None, Some(_)) => true,
                _ => false,
            };
            if take {
                *assignee_at = at;
                *last_assignee = Some(AssigneeTransition {
                    from: person(&entry["fromAssignee"]),
                    to: person(&entry["toAssignee"]),
                    actor: person(&entry["actor"]).unwrap_or(Person { id: String::new(), name: String::new() }),
                });
            }
        }
    }
}

fn snapshot_with_times(issue: &Value) -> (IssueSnapshot, Option<DateTime<FixedOffset>>, Option<DateTime<FixedOffset>>) {
    let person = |v: &Value| (!v.is_null()).then(|| Person { id: text(v, "id"), name: text(v, "name") });
    let name = |v: &Value| v["name"].as_str().map(str::to_owned);
    let state = name(&issue["state"]);
    let assignee = person(&issue["assignee"]);
    let labels = nodes(&issue["labels"])
        .filter_map(|l| l["name"].as_str().map(str::to_owned))
        .collect();
    let mut last_status = None;
    let mut status_at = None;
    let mut last_assignee = None;
    let mut assignee_at = None;
    merge_history_transitions(&issue["history"], &mut last_status, &mut status_at, &mut last_assignee, &mut assignee_at);
    (
        IssueSnapshot {
            state,
            assignee,
            labels,
            team_key: text(&issue["team"], "key"),
            team_name: text(&issue["team"], "name"),
            project: name(&issue["project"]),
            last_status,
            last_assignee,
        },
        status_at,
        assignee_at,
    )
}

/// The changes in the issues of `data` made after `since`: each history entry that moves the status or
/// changes the assignee, an unassign included. An entry that does both gives a status change and an assignee change.
fn changes_in(data: &Value, since: &str) -> Result<Vec<Change>, String> {
    let since = since_time(since)?;
    let person = |v: &Value| (!v.is_null()).then(|| Person { id: text(v, "id"), name: text(v, "name") });
    let name = |v: &Value| v["name"].as_str().map(str::to_owned);
    let mut changes = Vec::new();
    for issue in nodes(&data["issues"]) {
        for entry in nodes(&issue["history"]) {
            let after = entry["createdAt"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).is_some_and(|t| t > since);
            if !after {
                continue;
            }
            // An entry Linear sends without an actor, such as an automation's, has an empty one.
            let base = Change {
                issue_id: text(issue, "id"),
                identifier: text(issue, "identifier"),
                title: text(issue, "title"),
                description: issue["description"].as_str().map(str::to_owned),
                url: text(issue, "url"),
                history_id: text(entry, "id"),
                at: text(entry, "createdAt"),
                actor: person(&entry["actor"]).unwrap_or(Person { id: String::new(), name: String::new() }),
                kind: ChangeKind::Status,
                from_state: None,
                to_state: None,
                from_assignee: None,
                to_assignee: None,
                team_key: text(&issue["team"], "key"),
                team_name: text(&issue["team"], "name"),
                project: issue["project"]["name"].as_str().map(str::to_owned),
            };
            if !entry["fromState"].is_null() || !entry["toState"].is_null() {
                changes.push(Change { from_state: name(&entry["fromState"]), to_state: name(&entry["toState"]), ..base.clone() });
            }
            if !entry["fromAssignee"].is_null() || !entry["toAssignee"].is_null() {
                let (from_assignee, to_assignee) = (person(&entry["fromAssignee"]), person(&entry["toAssignee"]));
                changes.push(Change { kind: ChangeKind::Assignee, from_assignee, to_assignee, ..base.clone() });
            }
        }
    }
    Ok(changes)
}

/// The later of `read_to` and the newest `updatedAt` among the issues in `data`, as Linear sent it. It takes the
/// maximum over every issue, so it does not depend on the order the issues come in.
fn later_update(data: &Value, read_to: Option<String>) -> Option<String> {
    nodes(&data["issues"])
        .filter_map(|i| i["updatedAt"].as_str())
        .chain(read_to.as_deref())
        .filter_map(|t| DateTime::parse_from_rfc3339(t).ok().map(|at| (at, t)))
        .max_by_key(|(at, _)| *at)
        .map(|(_, t)| t.to_owned())
}

/// The id of the user the API key `key` belongs to. Read once per key, then kept in memory.
pub async fn viewer_id(key: &str) -> Result<String, String> {
    let digest: [u8; 32] = Sha256::digest(key.as_bytes()).into();
    let cached = VIEWERS.lock().unwrap().get(&digest).cloned();
    if let Some(id) = cached {
        return Ok(id);
    }
    let data = query(key, "{ viewer { id } }", json!({})).await?;
    let id = data["viewer"]["id"].as_str().filter(|id| !id.is_empty()).ok_or("Linear did not say who owns the API key")?;
    VIEWERS.lock().unwrap().insert(digest, id.to_owned());
    Ok(id.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    fn workspace() -> Value {
        json!({
            "teams": { "nodes": [
                { "id": "t-eng", "key": "ENG", "name": "Engineering" },
                { "id": "t-des", "key": "DES", "name": "Design" },
            ] },
            "issueLabels": { "nodes": [
                { "id": "l-bug-des", "name": "Bug", "team": { "id": "t-des" } },
                { "id": "l-bug", "name": "Bug", "team": null },
                { "id": "l-slack", "name": "from-slack", "team": { "id": "t-eng" } },
            ] },
        })
    }

    #[test]
    fn teams_resolve_by_name_or_key_ignoring_case() {
        assert_eq!(resolve(&workspace(), "engineering", ""), Ok(("t-eng".into(), None)));
        assert_eq!(resolve(&workspace(), " des ", ""), Ok(("t-des".into(), None)));
        assert_eq!(
            resolve(&workspace(), "Platform", "bug"),
            Err("Linear has no team named \"Platform\"; its teams are Engineering (ENG), Design (DES)".into())
        );
    }

    #[test]
    fn labels_resolve_within_the_workspace_or_the_team() {
        assert_eq!(resolve(&workspace(), "ENG", "bug"), Ok(("t-eng".into(), Some("l-bug".into()))));
        assert_eq!(resolve(&workspace(), "ENG", "From-Slack"), Ok(("t-eng".into(), Some("l-slack".into()))));
        assert_eq!(resolve(&workspace(), "Design", "from-slack"), Err("team Design has no label named \"from-slack\"".into()));
    }

    #[test]
    fn create_sends_the_label_only_when_there_is_one() {
        assert_eq!(
            create_input("t-eng", "u-me", "Export 500s", "From Slack", Some("l-bug"), None),
            json!({ "teamId": "t-eng", "assigneeId": "u-me", "title": "Export 500s", "description": "From Slack", "labelIds": ["l-bug"] })
        );
        assert_eq!(
            create_input("t-eng", "u-me", "Export 500s", "", None, None),
            json!({ "teamId": "t-eng", "assigneeId": "u-me", "title": "Export 500s", "description": "" })
        );
    }

    #[test]
    fn create_sends_the_priority_only_when_there_is_one() {
        assert_eq!(
            create_input("t-eng", "u-me", "Export 500s", "From PostHog", None, Some(Priority::High)),
            json!({ "teamId": "t-eng", "assigneeId": "u-me", "title": "Export 500s", "description": "From PostHog", "priority": 2 })
        );
        let numbers = [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low]
            .map(|priority| create_input("t", "u", "x", "", None, Some(priority))["priority"].clone());
        assert_eq!(numbers, [json!(0), json!(1), json!(2), json!(3), json!(4)]);
        assert!(create_input("t-eng", "u-me", "Export 500s", "", None, None).get("priority").is_none());
        let names = [Priority::None, Priority::Urgent, Priority::High, Priority::Medium, Priority::Low].map(|priority| serde_json::to_value(priority).unwrap());
        assert_eq!(names, [json!("none"), json!("urgent"), json!("high"), json!("medium"), json!("low")]);
    }

    #[test]
    fn an_issue_goes_to_the_key_owner_unless_someone_is_named() {
        let data = json!({
            "viewer": { "id": "u-me" },
            "users": { "nodes": [
                { "id": "u-me", "name": "Felipe Gazapina", "displayName": "felipe", "email": "felipe@example.com" },
                { "id": "u-ana", "name": "Ana Souza", "displayName": "ana", "email": "ana@example.com" },
            ] },
        });
        assert_eq!(assignee(&data, ""), Ok("u-me".into()));
        assert_eq!(assignee(&data, "  "), Ok("u-me".into()));
        assert_eq!(assignee(&data, "Ana"), Ok("u-ana".into()));
        assert_eq!(assignee(&data, "ana souza"), Ok("u-ana".into()));
        assert_eq!(assignee(&data, "ANA@example.com"), Ok("u-ana".into()));
        assert_eq!(assignee(&data, "bruno"), Err("Linear has no user named \"bruno\"".into()));
        assert_eq!(assignee(&json!({}), ""), Err("Linear did not say who owns the API key".into()));
    }

    #[test]
    fn a_created_issue_is_read_from_the_mutation() {
        let data = json!({ "issueCreate": { "success": true, "issue": {
            "id": "uuid", "identifier": "ENG-12", "title": "Export 500s", "description": "From Slack", "url": "https://linear.app/x/issue/ENG-12",
        } } });
        assert_eq!(
            created(&data),
            Ok(Issue {
                id: "uuid".into(),
                identifier: "ENG-12".into(),
                title: "Export 500s".into(),
                description: Some("From Slack".into()),
                url: "https://linear.app/x/issue/ENG-12".into(),
                history_id: None,
            })
        );
        assert_eq!(created(&json!({ "issueCreate": { "success": false } })), Err("Linear refused to create the issue".into()));
    }

    fn issue_node(identifier: &str, created_at: &str, history: Value) -> Value {
        json!({
            "id": identifier, "identifier": identifier, "title": "t", "description": null, "url": "u",
            "createdAt": created_at, "history": { "nodes": history },
        })
    }

    #[test]
    fn an_issue_counts_when_created_or_given_the_label_after_since() {
        let data = json!({ "issues": { "nodes": [
            issue_node("NEW-1", "2026-10-22T10:00:00.000Z", json!([
                { "createdAt": "2026-10-22T10:00:00.000Z", "addedLabels": [{ "name": "AGENTIC" }] },
            ])),
            issue_node("OLD-1", "2026-10-08T10:00:00.000Z", json!([
                { "createdAt": "2026-10-22T20:42:30.126Z", "addedLabels": [{ "name": "agentic" }] },
                { "createdAt": "2026-10-08T10:00:00.000Z", "addedLabels": null },
            ])),
            issue_node("OLD-2", "2026-10-08T10:00:00.000Z", json!([
                { "createdAt": "2026-10-23T09:00:00.000Z", "addedLabels": null },
                { "createdAt": "2026-10-09T10:00:00.000Z", "addedLabels": [{ "name": "AGENTIC" }] },
            ])),
            issue_node("OLD-3", "2026-10-08T10:00:00.000Z", json!([
                { "createdAt": "2026-10-23T09:00:00.000Z", "addedLabels": [{ "name": "Bug" }] },
                { "createdAt": "2026-10-09T10:00:00.000Z", "addedLabels": [{ "name": "AGENTIC" }] },
            ])),
        ] } });
        let found = labeled(&data, "AGENTIC", "2026-10-21T17:52:43.772566+00:00").unwrap();
        assert_eq!(found.iter().map(|i| i.identifier.as_str()).collect::<Vec<_>>(), ["NEW-1", "OLD-1"]);
        assert_eq!(
            found[1],
            Issue {
                id: "OLD-1".into(),
                identifier: "OLD-1".into(),
                title: "t".into(),
                description: None,
                url: "u".into(),
                history_id: None,
            }
        );
    }

    #[test]
    fn a_bad_since_is_an_error() {
        assert_eq!(
            labeled(&json!({ "issues": { "nodes": [] } }), "AGENTIC", "yesterday"),
            Err("bad time \"yesterday\": premature end of input".into())
        );
    }

    #[test]
    fn open_issues_reads_every_page_of_a_teams_open_issues() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(|body| {
            if body["query"].as_str().is_some_and(|q| q.contains("teams")) {
                (200, r#"{"data":{"teams":{"nodes":[{"id":"t-eng","key":"ENG","name":"Engineering"}]}}}"#.into())
            } else if body["variables"]["after"].is_null() {
                (
                    200,
                    r#"{"data":{"issues":{"nodes":[
                        {"id":"i-1","identifier":"ENG-1","title":"a","url":"u1"},
                        {"id":"i-2","identifier":"ENG-2","title":"b","url":"u2"}],
                        "pageInfo":{"hasNextPage":true,"endCursor":"c1"}}}}"#.into(),
                )
            } else {
                (
                    200,
                    r#"{"data":{"issues":{"nodes":[
                        {"id":"i-3","identifier":"ENG-3","title":"c","url":"u3"}],
                        "pageInfo":{"hasNextPage":false,"endCursor":"c2"}}}}"#.into(),
                )
            }
        });
        set_api(Some(root));
        let issues = block_on(open_issues("lin-cap", "eng")).unwrap();
        assert_eq!(
            issues,
            vec![
                OpenIssue { id: "i-1".into(), identifier: "ENG-1".into(), title: "a".into(), url: "u1".into() },
                OpenIssue { id: "i-2".into(), identifier: "ENG-2".into(), title: "b".into(), url: "u2".into() },
                OpenIssue { id: "i-3".into(), identifier: "ENG-3".into(), title: "c".into(), url: "u3".into() },
            ]
        );
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 3);
        assert!(requests[1]["variables"]["after"].is_null());
        assert_eq!(requests[2]["variables"]["after"], "c1");
        let read = requests[1]["query"].as_str().unwrap();
        assert!(read.contains("nin"), "{read}");
    }

    #[test]
    fn open_issues_names_the_teams_when_none_matches() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, _seen) = stand_in(|_| {
            (
                200,
                r#"{"data":{"teams":{"nodes":[{"id":"t-des","key":"DES","name":"Design"}]}}}"#.into(),
            )
        });
        set_api(Some(root));
        assert_eq!(
            block_on(open_issues("lin-cap", "ENG")),
            Err("Linear has no team named \"ENG\"; its teams are Design (DES)".into())
        );
    }

    const SINCE: &str = "2026-11-09T18:00:00.000Z";
    const WATERMARK: &str = "2026-11-10T08:00:00.000Z";

    fn person(id: &str, name: &str) -> Person {
        Person { id: id.into(), name: name.into() }
    }

    /// ENG-1 with the given history entries, oldest first.
    fn issue_with(history: Value) -> Value {
        json!({ "issues": { "nodes": [{
            "id": "i-1", "identifier": "ENG-1", "title": "Export 500s", "description": null,
            "url": "https://linear.app/x/issue/ENG-1", "updatedAt": "2026-11-10T13:00:00.000Z",
            "team": { "key": "ENG", "name": "Engineering" }, "project": { "name": "Exports" },
            "history": { "nodes": history },
        }] } })
    }

    /// The change to ENG-1 that `history_id` is, with no from or to fields set.
    fn change(history_id: &str, at: &str, actor: Person, kind: ChangeKind) -> Change {
        Change {
            issue_id: "i-1".into(),
            identifier: "ENG-1".into(),
            title: "Export 500s".into(),
            description: None,
            url: "https://linear.app/x/issue/ENG-1".into(),
            history_id: history_id.into(),
            at: at.into(),
            actor,
            kind,
            from_state: None,
            to_state: None,
            from_assignee: None,
            to_assignee: None,
            team_key: "ENG".into(),
            team_name: "Engineering".into(),
            project: Some("Exports".into()),
        }
    }

    /// A history entry that changes nothing but a label: all four change fields are null, as Linear sends them.
    fn label_only() -> Value {
        json!({ "id": "h-label", "createdAt": "2026-11-10T13:00:00.000Z", "actor": { "id": "u-ana", "name": "Ana Souza" },
            "fromState": null, "toState": null, "fromAssignee": null, "toAssignee": null })
    }

    #[test]
    fn a_status_move_and_assignee_changes_after_since_are_reported_and_nothing_else() {
        let found = changes_in(
            &issue_with(json!([
                { "id": "h-state", "createdAt": "2026-11-10T10:00:00.000Z", "actor": { "id": "u-ana", "name": "Ana Souza" },
                  "fromState": { "name": "Todo" }, "toState": { "name": "Ready to Dev" }, "fromAssignee": null, "toAssignee": null },
                { "id": "h-assign", "createdAt": "2026-11-10T11:00:00.000Z", "actor": { "id": "u-ana", "name": "Ana Souza" },
                  "fromState": null, "toState": null, "fromAssignee": null, "toAssignee": { "id": "u-bruno", "name": "Bruno Lima" } },
                { "id": "h-unassign", "createdAt": "2026-11-10T12:00:00.000Z", "actor": { "id": "u-bruno", "name": "Bruno Lima" },
                  "fromState": null, "toState": null, "fromAssignee": { "id": "u-bruno", "name": "Bruno Lima" }, "toAssignee": null },
                label_only(),
                { "id": "h-old", "createdAt": "2026-11-09T10:00:00.000Z", "actor": { "id": "u-ana", "name": "Ana Souza" },
                  "fromState": { "name": "Backlog" }, "toState": { "name": "Todo" }, "fromAssignee": null, "toAssignee": null },
            ])),
            SINCE,
        );
        assert_eq!(
            found,
            Ok(vec![
                Change {
                    from_state: Some("Todo".into()),
                    to_state: Some("Ready to Dev".into()),
                    ..change("h-state", "2026-11-10T10:00:00.000Z", person("u-ana", "Ana Souza"), ChangeKind::Status)
                },
                Change {
                    to_assignee: Some(person("u-bruno", "Bruno Lima")),
                    ..change("h-assign", "2026-11-10T11:00:00.000Z", person("u-ana", "Ana Souza"), ChangeKind::Assignee)
                },
                Change {
                    from_assignee: Some(person("u-bruno", "Bruno Lima")),
                    ..change("h-unassign", "2026-11-10T12:00:00.000Z", person("u-bruno", "Bruno Lima"), ChangeKind::Assignee)
                },
            ])
        );
    }

    #[test]
    fn an_entry_that_moves_status_and_changes_assignee_gives_two_changes() {
        let found = changes_in(
            &issue_with(json!([
                { "id": "h-both", "createdAt": "2026-11-10T10:00:00.000Z", "actor": { "id": "u-bruno", "name": "Bruno Lima" },
                  "fromState": { "name": "Ready to Dev" }, "toState": { "name": "In Progress" },
                  "fromAssignee": null, "toAssignee": { "id": "u-ana", "name": "Ana Souza" } },
            ])),
            SINCE,
        );
        assert_eq!(
            found,
            Ok(vec![
                Change {
                    from_state: Some("Ready to Dev".into()),
                    to_state: Some("In Progress".into()),
                    ..change("h-both", "2026-11-10T10:00:00.000Z", person("u-bruno", "Bruno Lima"), ChangeKind::Status)
                },
                Change {
                    to_assignee: Some(person("u-ana", "Ana Souza")),
                    ..change("h-both", "2026-11-10T10:00:00.000Z", person("u-bruno", "Bruno Lima"), ChangeKind::Assignee)
                },
            ])
        );
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(future)
    }

    /// Points Linear back at the real API when a test ends.
    struct RestoreLinear;

    impl Drop for RestoreLinear {
        fn drop(&mut self) {
            set_api(None);
        }
    }

    /// The body of the one HTTP request on `stream`, read up to its Content-Length.
    fn read_body(stream: &mut std::net::TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = std::io::Read::read(stream, &mut chunk) {
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
            let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let length = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            if buf.len() >= end + 4 + length {
                return String::from_utf8_lossy(&buf[end + 4..]).into_owned();
            }
        }
        String::new()
    }

    /// A loopback Linear for one test. `answer` gets each request's JSON body and returns the status and body
    /// to send back. Every request body is kept in order, for the test to read.
    fn stand_in(answer: impl Fn(&Value) -> (u16, String) + Send + 'static) -> (String, Arc<Mutex<Vec<Value>>>) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let root = format!("http://{}/graphql", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let body: Value = serde_json::from_str(&read_body(&mut stream)).unwrap_or(Value::Null);
                kept.lock().unwrap().push(body.clone());
                let (status, reply) = answer(&body);
                let head = format!("HTTP/1.1 {status} stand-in\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
                let _ = std::io::Write::write_all(&mut stream, format!("{head}{reply}").as_bytes());
            }
        });
        (root, seen)
    }

    /// ENG-`k` updated at `at`, whose one history entry is a status move made then: Todo to In Progress by Ana.
    fn moved_issue(k: u32, at: &str) -> Value {
        json!({
            "id": format!("i-{k}"), "identifier": format!("ENG-{k}"), "title": "t", "description": null, "url": "u",
            "updatedAt": at, "team": { "key": "ENG", "name": "Engineering" }, "project": null,
            "history": { "nodes": [{ "id": format!("h-{k}"), "createdAt": at, "actor": { "id": "u-ana", "name": "Ana Souza" },
                "fromState": { "name": "Todo" }, "toState": { "name": "In Progress" }, "fromAssignee": null, "toAssignee": null }] },
        })
    }

    /// Issues ENG-1 to ENG-`count`, newest updated first, as Linear sends them. ENG-k was updated at
    /// 2026-11-10 k:00 UTC by one status move, which is its only history entry.
    fn fixture(count: u32) -> Vec<Value> {
        (1..=count).rev().map(|k| moved_issue(k, &format!("2026-11-10T{k:02}:00:00.000Z"))).collect()
    }

    /// Minute `k` after midnight UTC on 2026-11-10, when ENG-`k` is updated by `busy_fixture`. Hours would run out at 24.
    fn minute_at(k: u32) -> String {
        format!("2026-11-10T{:02}:{:02}:00.000Z", k / 60, k % 60)
    }

    /// Issues ENG-1 to ENG-`count`, newest updated first, each updated at its `minute_at` by one status move.
    fn busy_fixture(count: u32) -> Vec<Value> {
        (1..=count).rev().map(|k| moved_issue(k, &minute_at(k))).collect()
    }

    /// `answer`, with the page flags replaced by `false`: the stand-in never says a page has another one.
    fn without_page_flags(answer: impl Fn(&Value) -> (u16, String) + Send + 'static) -> impl Fn(&Value) -> (u16, String) + Send + 'static {
        move |request| {
            let (status, body) = answer(request);
            let Ok(mut reply) = serde_json::from_str::<Value>(&body) else { return (status, body) };
            if let Some(info) = reply["data"]["issues"]["pageInfo"].as_object_mut() {
                info.insert("hasPreviousPage".into(), json!(false));
                info.insert("hasNextPage".into(), json!(false));
            }
            (status, reply.to_string())
        }
    }

    /// The change `fixture` makes to ENG-`k`: its one status move.
    fn moved(k: u32) -> Change {
        moved_at(k, &format!("2026-11-10T{k:02}:00:00.000Z"))
    }

    /// The change `moved_issue(k, at)` holds.
    fn moved_at(k: u32, at: &str) -> Change {
        Change {
            issue_id: format!("i-{k}"),
            identifier: format!("ENG-{k}"),
            title: "t".into(),
            description: None,
            url: "u".into(),
            history_id: format!("h-{k}"),
            at: at.into(),
            actor: person("u-ana", "Ana Souza"),
            kind: ChangeKind::Status,
            from_state: Some("Todo".into()),
            to_state: Some("In Progress".into()),
            from_assignee: None,
            to_assignee: None,
            team_key: "ENG".into(),
            team_name: "Engineering".into(),
            project: None,
        }
    }

    /// The changes of several reads, each once. A read from a watermark returns the issues at it again, so a
    /// change is kept by its `history_id` and kind, the way a caller drops a repeat.
    fn union(reads: Vec<Vec<Change>>) -> Vec<Change> {
        let mut out: Vec<Change> = Vec::new();
        for change in reads.into_iter().flatten() {
            if !out.iter().any(|c| c.history_id == change.history_id && c.kind == change.kind) {
                out.push(change);
            }
        }
        out
    }

    /// Two issues to a page, the most a stand-in page holds.
    const PAGE: usize = 2;

    /// Linear's `issues` over `issues` (newest updated first), read as Relay pages. The `updatedAt` filter is `gte` or
    /// `gt`, compared as text, which holds for the fixtures' UTC times with milliseconds. `last` with `before` reads
    /// the issues just before the `before` cursor, a cursor being an issue's identifier; with no `before` the
    /// read starts at the oldest update. A page holds its issues oldest first, with `endCursor` its newest one,
    /// which is the `before` of the next page. `hasPreviousPage` says the newer side has more issues.
    fn linear_pages(issues: Vec<Value>, served: usize) -> impl Fn(&Value) -> (u16, String) + Send + 'static {
        move |request| {
            let bound = &request["variables"]["filter"]["updatedAt"];
            let live: Vec<&Value> = issues
                .iter()
                .filter(|i| {
                    let at = i["updatedAt"].as_str().unwrap_or_default();
                    match (bound["gte"].as_str(), bound["gt"].as_str()) {
                        (Some(from), _) => at >= from,
                        (None, Some(since)) => at > since,
                        (None, None) => true,
                    }
                })
                .collect();
            let asked = request["query"]
                .as_str()
                .and_then(|q| q.split("last: ").nth(1))
                .and_then(|t| t.split(|c: char| !c.is_ascii_digit()).next())
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(50);
            let end = match request["variables"]["before"].as_str() {
                None => live.len(),
                Some(cursor) => match live.iter().position(|i| i["identifier"] == cursor) {
                    Some(at) => at,
                    None => return (200, json!({ "errors": [{ "message": "no such cursor" }] }).to_string()),
                },
            };
            let start = end.saturating_sub(asked.min(served));
            let nodes: Vec<&Value> = live[start..end].iter().rev().copied().collect();
            let info = json!({
                "hasPreviousPage": start > 0,
                "startCursor": nodes.first().map(|i| i["identifier"].clone()),
                "endCursor": nodes.last().map(|i| i["identifier"].clone()),
            });
            (200, json!({ "data": { "issues": { "nodes": nodes, "pageInfo": info } } }).to_string())
        }
    }

    #[test]
    fn a_read_stops_at_four_pages_and_names_the_newest_update_it_read() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(linear_pages(fixture(12), PAGE));
        set_api(Some(root));
        let read = block_on(read_changes("lin-cap", SINCE, None, &Scope::default(), PAGE)).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 4, "the read asks for four pages and no more");
        assert_eq!(read.read_to.as_deref(), Some("2026-11-10T08:00:00.000Z"), "the newest updatedAt read is the watermark");
        assert_eq!(read.changes, (1..=8).map(moved).collect::<Vec<_>>(), "the four oldest pages, oldest first");
    }

    #[test]
    fn the_read_from_the_watermark_takes_the_rest_and_no_change_is_missing() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(linear_pages(fixture(12), PAGE));
        set_api(Some(root));
        let first = block_on(read_changes("lin-union-1", SINCE, None, &Scope::default(), PAGE)).unwrap();
        let watermark = first.read_to.clone().expect("a capped read names its watermark");
        let second = block_on(read_changes("lin-union-2", SINCE, Some(&watermark), &Scope::default(), PAGE)).unwrap();
        assert_eq!(second.read_to, None, "the three pages left fit under the cap");
        assert_eq!(seen.lock().unwrap().len(), 7, "four requests for the capped read, then three");
        let again: Vec<&str> = second.changes.iter().map(|c| c.identifier.as_str()).collect();
        assert_eq!(again, ["ENG-8", "ENG-9", "ENG-10", "ENG-11", "ENG-12"], "ENG-8 is at the watermark, so it comes again");
        assert_eq!(union(vec![first.changes, second.changes]), (1..=12).map(moved).collect::<Vec<_>>(), "every change once, oldest first");
    }

    #[test]
    fn a_read_of_120_issues_in_pages_of_50_is_complete_though_no_page_flag_says_so() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        // Pages of 50, 50 and 20. Every page says there is no previous and no next page: only the page size says more follow.
        let (root, seen) = stand_in(without_page_flags(linear_pages(busy_fixture(120), 50)));
        set_api(Some(root));
        let read = block_on(changes("lin-120", SINCE, None, &Scope::default())).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 3, "a full page asks for the next one: 50, then 50, then 20, which is short");
        assert_eq!(read.read_to, None, "the short last page makes the read complete");
        assert_eq!(read.changes.len(), 120, "the changes of all 120 issues are read");
        assert_eq!(read.changes, (1..=120).map(|k| moved_at(k, &minute_at(k))).collect::<Vec<_>>(), "oldest first, none skipped");
    }

    #[test]
    fn a_read_of_exactly_50_issues_asks_once_more_and_is_complete() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(without_page_flags(linear_pages(busy_fixture(50), 50)));
        set_api(Some(root));
        let read = block_on(changes("lin-50", SINCE, None, &Scope::default())).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 2, "the first page is full, so the read asks again and gets an empty page");
        assert_eq!(read.read_to, None, "an empty page after a full one makes the read complete");
        assert_eq!(read.changes, (1..=50).map(|k| moved_at(k, &minute_at(k))).collect::<Vec<_>>());
    }

    #[test]
    fn a_read_that_ends_before_the_cap_names_no_watermark() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(linear_pages(fixture(4), PAGE));
        set_api(Some(root));
        let read = block_on(read_changes("lin-short", SINCE, None, &Scope::default(), PAGE)).unwrap();
        assert_eq!(seen.lock().unwrap().len(), 3, "a full page asks for the next one, and the third page is empty, so the read is complete");
        assert_eq!(read.read_to, None);
    }

    #[test]
    fn a_429_a_500_and_a_graphql_error_are_named_by_class_only() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, _) = stand_in(|_| (429, json!({ "errors": [{ "message": "slow down for Export 500s" } ] }).to_string()));
        set_api(Some(root));
        assert_eq!(block_on(read_changes("lin-429", SINCE, None, &Scope::default(), PAGE)), Err("Linear answered 429".into()));

        let pages = linear_pages(fixture(12), PAGE);
        let (root, _) = stand_in(move |request| if request["variables"]["before"].is_null() { pages(request) } else { (500, "upstream text".into()) });
        set_api(Some(root));
        assert_eq!(block_on(read_changes("lin-500", SINCE, None, &Scope::default(), PAGE)), Err("Linear answered 500".into()), "a failed later page is an error, not a partial read");

        let (root, _) = stand_in(|_| (200, json!({ "errors": [{ "message": "invalid filter for Ana Souza" }] }).to_string()));
        set_api(Some(root));
        assert_eq!(block_on(read_changes("lin-gql", SINCE, None, &Scope::default(), PAGE)), Err("Linear answered with a GraphQL error".into()));
    }

    #[test]
    fn the_scope_and_the_watermark_go_into_the_filter() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(linear_pages(fixture(2), PAGE));
        set_api(Some(root));
        let scope = Scope { team: " ENG ".into(), project: "Exports".into() };
        block_on(read_changes("lin-scope", SINCE, None, &scope, PAGE)).unwrap();
        block_on(read_changes("lin-scope", SINCE, None, &Scope::default(), PAGE)).unwrap();
        block_on(read_changes("lin-scope", SINCE, Some(WATERMARK), &Scope::default(), PAGE)).unwrap();
        // Each read here is two requests, a full page of two issues and then an empty one, so the reads' first requests are 0, 2 and 4.
        let sent = seen.lock().unwrap().clone();
        assert_eq!(
            sent[0]["variables"]["filter"],
            json!({
                "updatedAt": { "gt": SINCE },
                "team": { "or": [{ "key": { "eqIgnoreCase": "ENG" } }, { "name": { "eqIgnoreCase": "ENG" } }] },
                "project": { "name": { "eqIgnoreCase": "Exports" } },
            })
        );
        assert_eq!(sent[2]["variables"]["filter"], json!({ "updatedAt": { "gt": SINCE } }), "an empty scope filters by time alone");
        assert_eq!(sent[4]["variables"]["filter"], json!({ "updatedAt": { "gte": WATERMARK } }), "a read from a watermark takes the issues at it, too");
    }

    #[test]
    fn a_bad_since_is_an_error_before_any_request() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(linear_pages(fixture(2), PAGE));
        set_api(Some(root));
        assert_eq!(
            block_on(read_changes("lin-since", "yesterday", None, &Scope::default(), PAGE)),
            Err("bad time \"yesterday\": premature end of input".into())
        );
        assert!(block_on(read_changes("lin-from", SINCE, Some("soon"), &Scope::default(), PAGE)).is_err(), "a bad watermark is an error too");
        assert_eq!(seen.lock().unwrap().len(), 0);
    }

    #[test]
    fn a_change_before_the_watermark_is_read_from_the_issue_that_holds_it() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        // ENG-9 is unread by the capped read: its last update, a label edit at 09:00, is after the watermark at 08:00.
        // Its status move at 05:30 is before the watermark, so a read whose history floor is the watermark loses it.
        let held = json!({
            "id": "i-9", "identifier": "ENG-9", "title": "t", "description": null, "url": "u",
            "updatedAt": "2026-11-10T09:00:00.000Z", "team": { "key": "ENG", "name": "Engineering" }, "project": null,
            "history": { "nodes": [
                { "id": "h-9", "createdAt": "2026-11-10T05:30:00.000Z", "actor": { "id": "u-ana", "name": "Ana Souza" },
                  "fromState": { "name": "Todo" }, "toState": { "name": "In Progress" }, "fromAssignee": null, "toAssignee": null },
                { "id": "h-9-label", "createdAt": "2026-11-10T09:00:00.000Z", "actor": { "id": "u-ana", "name": "Ana Souza" },
                  "fromState": null, "toState": null, "fromAssignee": null, "toAssignee": null },
            ] },
        });
        let mut issues = vec![held];
        issues.extend(fixture(8));
        let (root, seen) = stand_in(linear_pages(issues, PAGE));
        set_api(Some(root));
        let first = block_on(read_changes("lin-held-1", SINCE, None, &Scope::default(), PAGE)).unwrap();
        assert_eq!(first.read_to.as_deref(), Some(WATERMARK), "the cap reads ENG-1 to ENG-8 and names their newest update");
        assert_eq!(first.changes, (1..=8).map(moved).collect::<Vec<_>>());

        let second = block_on(read_changes("lin-held-2", SINCE, first.read_to.as_deref(), &Scope::default(), PAGE)).unwrap();
        assert_eq!(second.read_to, None, "ENG-8 and ENG-9 fit under the cap");
        let again: Vec<&str> = second.changes.iter().map(|c| c.history_id.as_str()).collect();
        assert_eq!(again, ["h-8", "h-9"], "ENG-8 comes again at the watermark; ENG-9's status move is read though it is before it");
        let status = &second.changes[1];
        assert_eq!(status.identifier, "ENG-9");
        assert_eq!(status.from_state.as_deref(), Some("Todo"));
        assert_eq!(status.to_state.as_deref(), Some("In Progress"));
        assert_eq!(status.actor, person("u-ana", "Ana Souza"));
        assert_eq!(status.at, "2026-11-10T05:30:00.000Z");
        assert_eq!(
            union(vec![first.changes, second.changes]),
            (1..=8).map(moved).chain([moved_at(9, "2026-11-10T05:30:00.000Z")]).collect::<Vec<_>>(),
            "every change in the fixture, once, oldest first"
        );
        assert_eq!(seen.lock().unwrap().len(), 6, "four requests for the capped read, then two for the next: a full page, then an empty one");
    }

    #[test]
    fn an_issue_updated_at_the_watermark_is_read_by_the_next_read() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        // ENG-9 and ENG-8 are both updated at the watermark. The cap reads ENG-8 and leaves ENG-9 for the next read.
        let mut issues = vec![moved_issue(9, WATERMARK)];
        issues.extend(fixture(8));
        let (root, seen) = stand_in(linear_pages(issues, PAGE));
        set_api(Some(root));
        let first = block_on(read_changes("lin-tie-1", SINCE, None, &Scope::default(), PAGE)).unwrap();
        assert_eq!(first.read_to.as_deref(), Some(WATERMARK));
        assert_eq!(first.changes, (1..=8).map(moved).collect::<Vec<_>>());

        let second = block_on(read_changes("lin-tie-2", SINCE, first.read_to.as_deref(), &Scope::default(), PAGE)).unwrap();
        assert_eq!(second.read_to, None);
        assert_eq!(
            second.changes,
            vec![moved(8), moved_at(9, WATERMARK)],
            "ENG-9, updated at exactly the watermark and unread by the cap, is in the next read"
        );
        assert_eq!(seen.lock().unwrap().len(), 6, "four requests for the capped read, then two for the next: a full page, then an empty one");
    }

    #[test]
    fn a_watermark_that_more_issues_share_moves_one_millisecond_on() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        // Ten issues share the watermark, more than the cap reads. Without the step past it the caller would read
        // the same watermark forever, so the caller's loop here is bounded: it fails rather than hangs.
        let issues: Vec<Value> = (1..=10).rev().map(|k| moved_issue(k, WATERMARK)).collect();
        let (root, seen) = stand_in(linear_pages(issues, PAGE));
        set_api(Some(root));
        let mut from = Some(WATERMARK.to_owned());
        let mut found = Vec::new();
        let mut reads = 0;
        while let Some(watermark) = from.take() {
            reads += 1;
            assert!(reads <= 3, "the reads must end; this one is read number {reads} from the same watermark");
            let read = block_on(read_changes("lin-stall", SINCE, Some(&watermark), &Scope::default(), PAGE)).unwrap();
            found.extend(read.changes);
            from = read.read_to;
            if reads == 1 {
                assert_eq!(from.as_deref(), Some("2026-11-10T08:00:00.001Z"), "the first read steps one millisecond past the shared update");
            }
        }
        assert_eq!(reads, 2, "the second read starts past the shared millisecond and finds nothing");
        assert_eq!(
            found,
            (1..=8).map(|k| moved_at(k, WATERMARK)).collect::<Vec<_>>(),
            "ENG-9 and ENG-10 share the millisecond beyond the cap: the one known skip"
        );
        assert_eq!(seen.lock().unwrap().len(), 5, "four requests for the capped read, one for the next");
    }

    #[test]
    fn the_viewer_is_read_once_per_key() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(|_| (200, json!({ "data": { "viewer": { "id": "u-viewer" } } }).to_string()));
        set_api(Some(root));
        assert_eq!(block_on(viewer_id("lin-viewer-once")), Ok("u-viewer".into()));
        assert_eq!(block_on(viewer_id("lin-viewer-once")), Ok("u-viewer".into()));
        assert_eq!(seen.lock().unwrap().len(), 1, "a second call with the same key is answered from memory");
        assert_eq!(block_on(viewer_id("lin-viewer-other")), Ok("u-viewer".into()));
        assert_eq!(seen.lock().unwrap().len(), 2, "a new key is read");
    }

    #[test]
    fn users_returns_active_users_sorted_and_deduped() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(|_| {
            (
                200,
                json!({ "data": { "users": { "nodes": [
                    { "id": "u-2", "name": "Carlos" },
                    { "id": "u-1", "name": "ana" },
                    { "id": "u-2", "name": "Carlos duplicate" },
                    { "id": "u-3", "name": "Bruno" },
                ] } } }).to_string(),
            )
        });
        set_api(Some(root));
        let found = block_on(users("lin-users")).unwrap();
        assert_eq!(
            found,
            vec![
                LinearUser { id: "u-1".into(), name: "ana".into() },
                LinearUser { id: "u-3".into(), name: "Bruno".into() },
                LinearUser { id: "u-2".into(), name: "Carlos".into() },
            ]
        );
        let q = seen.lock().unwrap()[0]["query"].as_str().unwrap().to_owned();
        assert!(q.contains("active: { eq: true }"), "{q}");
    }

    #[test]
    fn labeled_populates_newest_history_id() {
        let labeled_data = json!({ "issues": { "nodes": [{
            "id": "i-1", "identifier": "ENG-42", "title": "Fix bug", "description": null, "url": "https://linear.app/x/issue/ENG-42",
            "createdAt": "2026-10-08T10:00:00.000Z",
            "history": { "nodes": [
                { "id": "h-old", "createdAt": "2026-10-22T10:00:00.000Z", "addedLabels": [{ "name": "urgent" }] },
                { "id": "h-new", "createdAt": "2026-10-22T12:00:00.000Z", "addedLabels": [{ "name": "URGENT" }] },
            ] },
        }] } });
        let found = labeled(&labeled_data, "urgent", "2026-10-21T00:00:00Z").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].history_id.as_deref(), Some("h-new"));
    }

    fn graphql_complexity(query: &str) -> f64 {
        let bytes = query.as_bytes();
        let len = bytes.len();
        let mut pos = 0;

        fn skip_ws(b: &[u8], pos: &mut usize) {
            while *pos < b.len() && (b[*pos].is_ascii_whitespace() || b[*pos] == b',') {
                *pos += 1;
            }
        }

        fn read_ident<'a>(b: &'a [u8], pos: &mut usize) -> &'a str {
            let start = *pos;
            while *pos < b.len() && (b[*pos].is_ascii_alphanumeric() || b[*pos] == b'_') {
                *pos += 1;
            }
            std::str::from_utf8(&b[start..*pos]).unwrap_or("")
        }

        fn parse_args_limit(b: &[u8], pos: &mut usize) -> f64 {
            let mut limit = 1.0_f64;
            if *pos >= b.len() || b[*pos] != b'(' {
                return limit;
            }
            *pos += 1;
            let mut depth = 1usize;
            while *pos < b.len() && depth > 0 {
                skip_ws(b, pos);
                if *pos >= b.len() {
                    break;
                }
                match b[*pos] {
                    b'(' | b'{' | b'[' => {
                        depth += 1;
                        *pos += 1;
                    }
                    b')' | b'}' | b']' => {
                        depth -= 1;
                        *pos += 1;
                    }
                    b'"' => {
                        *pos += 1;
                        while *pos < b.len() && b[*pos] != b'"' {
                            if b[*pos] == b'\\' {
                                *pos += 1;
                            }
                            *pos += 1;
                        }
                        if *pos < b.len() {
                            *pos += 1;
                        }
                    }
                    c if depth == 1 && (c.is_ascii_alphabetic() || c == b'_') => {
                        let key = read_ident(b, pos);
                        skip_ws(b, pos);
                        if *pos < b.len() && b[*pos] == b':' {
                            *pos += 1;
                            skip_ws(b, pos);
                            if key == "first" || key == "last" {
                                let start = *pos;
                                while *pos < b.len() && b[*pos].is_ascii_digit() {
                                    *pos += 1;
                                }
                                if let Ok(n) = std::str::from_utf8(&b[start..*pos]).unwrap_or("").parse::<f64>() {
                                    limit = n;
                                }
                            }
                        }
                    }
                    _ => *pos += 1,
                }
            }
            limit
        }

        fn parse_selection_set(b: &[u8], pos: &mut usize) -> f64 {
            skip_ws(b, pos);
            assert!(*pos < b.len() && b[*pos] == b'{', "expected selection set");
            *pos += 1;
            let mut total = 0.0_f64;
            loop {
                skip_ws(b, pos);
                if *pos >= b.len() || b[*pos] == b'}' {
                    if *pos < b.len() {
                        *pos += 1;
                    }
                    break;
                }
                let _name = read_ident(b, pos);
                skip_ws(b, pos);
                let mult = if *pos < b.len() && b[*pos] == b'(' { parse_args_limit(b, pos) } else { 1.0 };
                skip_ws(b, pos);
                if *pos < b.len() && b[*pos] == b'{' {
                    let children = parse_selection_set(b, pos);
                    total += 1.0 + mult * children;
                } else {
                    total += 0.1;
                }
            }
            total
        }

        while pos < len && bytes[pos] != b'{' {
            if bytes[pos] == b'(' {
                parse_args_limit(bytes, &mut pos);
            } else {
                pos += 1;
            }
        }
        parse_selection_set(bytes, &mut pos)
    }

    #[test]
    fn graphql_query_complexity_stays_below_linear_limit() {
        let changes_cost = graphql_complexity(&changes_query(CHANGES_PAGE));
        let labeled_cost = graphql_complexity(labeled_issues_query());
        let snapshot_cost = graphql_complexity(issue_snapshot_query());
        let labels_page_cost = graphql_complexity(issue_labels_page_query());
        let history_page_cost = graphql_complexity(issue_history_page_query());

        assert!(changes_cost < 8_000.0, "changes_query({CHANGES_PAGE}) complexity {changes_cost} must stay below 8000");
        assert!(labeled_cost < 8_000.0, "labeled_issues_query complexity {labeled_cost} must stay below 8000");
        assert!(snapshot_cost < 8_000.0, "issue_snapshot_query complexity {snapshot_cost} must stay below 8000");
        assert!(labels_page_cost < 8_000.0, "issue_labels_page_query complexity {labels_page_cost} must stay below 8000");
        assert!(history_page_cost < 8_000.0, "issue_history_page_query complexity {history_page_cost} must stay below 8000");

        let bloated = "query($filter: IssueFilter, $before: String) {
          issues(last: 50, before: $before, orderBy: updatedAt, filter: $filter) {
            nodes { id identifier title description url updatedAt team { key name } project { name }
              state { name } assignee { id name } labels(first: 50) { nodes { name } }
              history(first: 20) { nodes { id createdAt actor { id name } fromState { name } toState { name }
                fromAssignee { id name } toAssignee { id name } } } }
            pageInfo { endCursor }
          }
        }";
        assert!(graphql_complexity(bloated) > 10_000.0, "calculator must catch queries exceeding Linear's 10,000 limit");
    }

    #[test]
    fn issue_snapshot_paginates_labels_and_extracts_latest_transitions() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(|body| {
            let after = body["variables"]["after"].as_str();
            if after.is_none() {
                (
                    200,
                    json!({ "data": { "issue": {
                        "state": { "name": "In Progress" },
                        "assignee": { "id": "u-ana", "name": "Ana Souza" },
                        "team": { "key": "ENG", "name": "Engineering" },
                        "project": { "name": "Core" },
                        "labels": {
                            "nodes": [{ "name": "Bug" }, { "name": "Backend" }],
                            "pageInfo": { "hasNextPage": true, "endCursor": "lbl-p1" }
                        },
                        "history": { "nodes": [
                            {
                                "id": "h-old-state",
                                "createdAt": "2026-11-10T09:00:00.000Z",
                                "actor": { "id": "u-old", "name": "Old" },
                                "fromState": { "name": "Backlog" },
                                "toState": { "name": "Todo" },
                                "fromAssignee": null,
                                "toAssignee": null
                            },
                            {
                                "id": "h-new-state",
                                "createdAt": "2026-11-10T11:00:00.000Z",
                                "actor": { "id": "u-bruno", "name": "Bruno" },
                                "fromState": { "name": "Todo" },
                                "toState": { "name": "In Progress" },
                                "fromAssignee": null,
                                "toAssignee": null
                            },
                            {
                                "id": "h-assign",
                                "createdAt": "2026-11-10T10:30:00.000Z",
                                "actor": { "id": "u-me", "name": "Me" },
                                "fromState": null,
                                "toState": null,
                                "fromAssignee": null,
                                "toAssignee": { "id": "u-ana", "name": "Ana Souza" }
                            }
                        ] }
                    } } }).to_string(),
                )
            } else if after == Some("lbl-p1") {
                (
                    200,
                    json!({ "data": { "issue": {
                        "labels": {
                            "nodes": [{ "name": "Urgent" }, { "name": "Page2" }],
                            "pageInfo": { "hasNextPage": true, "endCursor": "lbl-p2" }
                        }
                    } } }).to_string(),
                )
            } else {
                (
                    200,
                    json!({ "data": { "issue": {
                        "labels": {
                            "nodes": [{ "name": "Page3" }],
                            "pageInfo": { "hasNextPage": false, "endCursor": null }
                        }
                    } } }).to_string(),
                )
            }
        });
        set_api(Some(root));
        let snap = block_on(issue_snapshot("lin-snap", "i-42")).unwrap();
        assert_eq!(snap.labels, vec!["Bug", "Backend", "Urgent", "Page2", "Page3"]);
        assert_eq!(snap.state.as_deref(), Some("In Progress"));
        assert_eq!(snap.assignee, Some(person("u-ana", "Ana Souza")));
        assert_eq!(snap.team_key, "ENG");
        assert_eq!(snap.project.as_deref(), Some("Core"));
        assert_eq!(
            snap.last_status,
            Some(StatusTransition {
                from: Some("Todo".into()),
                to: Some("In Progress".into()),
                actor: person("u-bruno", "Bruno"),
            })
        );
        assert_eq!(
            snap.last_assignee,
            Some(AssigneeTransition {
                from: None,
                to: Some(person("u-ana", "Ana Souza")),
                actor: person("u-me", "Me"),
            })
        );
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 3, "initial snapshot plus two label pages");
        assert_eq!(requests[1]["variables"]["after"], "lbl-p1");
        assert_eq!(requests[2]["variables"]["after"], "lbl-p2");
    }

    #[test]
    fn issue_snapshot_paginates_history_past_label_only_pages_and_stops_early() {
        let _api = crate::slack::lock_api();
        let _restore = RestoreLinear;
        let (root, seen) = stand_in(|body| {
            let after = body["variables"]["after"].as_str();
            if after.is_none() {
                let page1: Vec<Value> = (0..50)
                    .map(|i| json!({
                        "id": format!("hl-{i}"),
                        "createdAt": format!("2026-11-10T12:{:02}:00.000Z", i % 60),
                        "actor": { "id": "u-ana", "name": "Ana" },
                        "fromState": null, "toState": null, "fromAssignee": null, "toAssignee": null,
                    }))
                    .collect();
                (
                    200,
                    json!({ "data": { "issue": {
                        "state": { "name": "In Progress" },
                        "assignee": { "id": "u-ana", "name": "Ana" },
                        "team": { "key": "ENG", "name": "Engineering" },
                        "project": null,
                        "labels": { "nodes": [{ "name": "Bug" }], "pageInfo": { "hasNextPage": false, "endCursor": null } },
                        "history": { "nodes": page1, "pageInfo": { "hasNextPage": true, "endCursor": "hist-p1" } }
                    } } }).to_string(),
                )
            } else if after == Some("hist-p1") {
                (
                    200,
                    json!({ "data": { "issue": {
                        "history": {
                            "nodes": [
                                {
                                    "id": "h-st",
                                    "createdAt": "2026-11-10T09:00:00.000Z",
                                    "actor": { "id": "u-bruno", "name": "Bruno" },
                                    "fromState": { "name": "Todo" },
                                    "toState": { "name": "In Progress" },
                                    "fromAssignee": null,
                                    "toAssignee": null
                                }
                            ],
                            "pageInfo": { "hasNextPage": true, "endCursor": "hist-p2" }
                        }
                    } } }).to_string(),
                )
            } else if after == Some("hist-p2") {
                (
                    200,
                    json!({ "data": { "issue": {
                        "history": {
                            "nodes": [
                                {
                                    "id": "h-asg",
                                    "createdAt": "2026-11-10T08:00:00.000Z",
                                    "actor": { "id": "u-me", "name": "Me" },
                                    "fromState": null,
                                    "toState": null,
                                    "fromAssignee": null,
                                    "toAssignee": { "id": "u-ana", "name": "Ana" }
                                }
                            ],
                            "pageInfo": { "hasNextPage": true, "endCursor": "hist-p3" }
                        }
                    } } }).to_string(),
                )
            } else {
                panic!("must stop paginating once both last_status and last_assignee are found; got after={after:?}");
            }
        });
        set_api(Some(root));
        let snap = block_on(issue_snapshot("lin-hist-page", "i-99")).unwrap();
        assert_eq!(
            snap.last_status,
            Some(StatusTransition {
                from: Some("Todo".into()),
                to: Some("In Progress".into()),
                actor: person("u-bruno", "Bruno"),
            })
        );
        assert_eq!(
            snap.last_assignee,
            Some(AssigneeTransition {
                from: None,
                to: Some(person("u-ana", "Ana")),
                actor: person("u-me", "Me"),
            })
        );
        let requests = seen.lock().unwrap().clone();
        assert_eq!(requests.len(), 3, "initial snapshot + 2 history pages, stopping before hist-p3");
        assert_eq!(requests[1]["variables"]["after"], "hist-p1");
        assert_eq!(requests[2]["variables"]["after"], "hist-p2");
    }
}
