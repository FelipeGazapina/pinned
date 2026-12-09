//! The hub's Postgres: accounts, logins, machines, pairing codes and the boxes runs live in. Tokens
//! are stored as their sha256, so the database alone can't sign anyone in. A second, optional
//! database keeps what users chose to share to improve the app, such as rated dictations.

use crate::boxes::{BoxRow, BoxWork, Opener, Phase, Remains};
use crate::sync_limits::SyncLimits;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use rand_core::{OsRng, RngCore};
use pinned_core::account::{DictationEngine, DictationFeedback, DictationRating};
use pinned_core::account_copy::{Fire, Item, Recorded};
use pinned_core::agent::Subject;
use pinned_core::asks::{AskAnswer, AskCard, AskQuestion, AskReply, AskState, AskView, Asker, CloseHow};
use pinned_core::connectors::BoxSize;
use pinned_core::delegate::TaskRecord;
use pinned_core::global_orchestrator::{self as global, AccountSave};
use pinned_core::ideas::{Idea, IdeaStatus};
use pinned_core::marks::{self, MarkChange, SessionMarks};
use pinned_core::schedule::{Actor, Task, TaskRun};
use pinned_core::sync;
use pinned_core::taste::Tastes;
use pinned_core::upstash::BoxId;
use pinned_core::surface::{ActorRole, AuditEntry, AuditOutcome, Confirmation, Decision};
use pinned_core::wire::{AccountView, AgentProject, AgentView, InviteView, MachineView, NewInvite, NEVER_EXPIRES};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_postgres::{Client, GenericClient, NoTls};
use uuid::Uuid;

const SCHEMA: &str = "
create table if not exists accounts (id uuid primary key, email text unique not null, password_hash text not null,
  created_at timestamptz not null default now(), store jsonb not null default '{}', secrets jsonb not null default '{}');
create table if not exists logins (token_hash bytea primary key, account uuid not null references accounts on delete cascade,
  created_at timestamptz not null default now(), last_used timestamptz);
create table if not exists machines (id uuid primary key, account uuid not null references accounts on delete cascade,
  name text not null, os text not null, token_hash bytea unique not null,
  created_at timestamptz not null default now(), last_seen timestamptz, version text not null default '');
alter table machines add column if not exists version text not null default '';
-- Set once an app that asks for the password signs in with the login: the login alone then runs
-- no call only the account's owner makes (`surface::owner_only`).
alter table logins add column if not exists locked boolean not null default false;
-- Null until the account first sets or imports its tastes.
alter table accounts add column if not exists tastes jsonb;
create table if not exists pair_codes (code text primary key, account uuid not null references accounts on delete cascade,
  expires_at timestamptz not null);
-- A code one account made that lets one person create their own account, on a hub in invite mode.
-- It lives until it is used or revoked. Rows made before 0.17.22 carried a 7-day date, which
-- nothing reads anymore and this clears.
create table if not exists invites (id uuid primary key, code_hash bytea unique not null,
  account uuid not null references accounts on delete cascade, hint text not null,
  created_at timestamptz not null default now(), expires_at timestamptz,
  used_by uuid references accounts on delete set null, used_at timestamptz);
alter table invites alter column expires_at drop not null;
update invites set expires_at = null where used_at is null and expires_at is not null;
create table if not exists project_files (account uuid not null references accounts on delete cascade, project text not null,
  path text not null, sha text not null, modified bigint not null, data bytea not null, executable boolean not null default false,
  primary key (account, project, path));
alter table project_files add column if not exists executable boolean not null default false;
-- A project's head: the revision its last write to `project_files` took (`SYNC_REVISIONS`).
create table if not exists sync_revs (account uuid not null references accounts on delete cascade,
  project text not null, rev bigint not null, primary key (account, project));
-- The revision a row was last written at. 0 is a row from before revisions: a full read returns
-- it and no delta does.
alter table project_files add column if not exists rev bigint not null default 0;
create table if not exists shared_projects (account uuid not null references accounts on delete cascade, key text not null,
  name text not null, repo text not null, updated timestamptz not null default now(), primary key (account, key));
-- Without a cascade: an account whose boxes still run can't be deleted, which would orphan them.
create table if not exists boxes (id text primary key, account uuid not null references accounts,
  machine uuid not null, upstash text, connector text not null, subject jsonb not null, spec jsonb not null,
  size text not null, phase text not null, reason text, created_at timestamptz not null default now(),
  unique (account, connector, subject));
-- External MCP agents. A client registers itself; the user lets it in through a request, which
-- makes a grant; the grant's codes and tokens are kept as their sha256, as logins are.
create table if not exists agent_clients (id text primary key, name text not null, redirect_uris jsonb not null,
  created_at timestamptz not null default now());
create table if not exists agent_requests (id_hash bytea primary key, client text not null references agent_clients on delete cascade,
  redirect_uri text not null, state text, code_challenge text not null, scopes jsonb not null, resource text not null,
  expires_at timestamptz not null);
create table if not exists agent_grants (id uuid primary key, account uuid not null references accounts on delete cascade,
  client text not null references agent_clients on delete cascade, scopes jsonb not null, projects jsonb not null,
  created_at timestamptz not null default now(), last_used timestamptz, revoked boolean not null default false);
create table if not exists agent_codes (code_hash bytea primary key, grant_id uuid not null references agent_grants on delete cascade,
  redirect_uri text not null, code_challenge text not null, resource text not null, expires_at timestamptz not null,
  used boolean not null default false);
create table if not exists agent_tokens (token_hash bytea primary key, grant_id uuid not null references agent_grants on delete cascade,
  kind text not null, expires_at timestamptz not null, rotated boolean not null default false);
create table if not exists agent_sessions (id uuid primary key, grant_id uuid not null references agent_grants on delete cascade,
  machine uuid not null, project text not null, title text not null, created_at timestamptz not null default now());
create table if not exists agent_calls (grant_id uuid not null references agent_grants on delete cascade, key text not null,
  tool text not null, args_hash bytea not null, state text not null, session uuid, result jsonb,
  created_at timestamptz not null default now(), primary key (grant_id, key));
-- One finished delegated task per row, as the machine that ran it last sent it. `ended` is unix
-- milliseconds. A removed machine's rows stay: they are the account's history.
create table if not exists delegation_tasks (account uuid not null references accounts on delete cascade,
  machine uuid not null, id text not null, ended bigint not null, record jsonb not null,
  primary key (account, machine, id));
create index if not exists delegation_tasks_ended on delegation_tasks (account, ended);
-- One conversation's marks per row, as the `marks::SessionMarks` it holds. A session with no mark has no row.
create table if not exists session_marks (account uuid not null references accounts on delete cascade,
  session text not null, marks jsonb not null, updated timestamptz not null default now(),
  primary key (account, session));
-- What agents did as the user: one row per act, refusal, or decision on a confirmation.
create table if not exists agent_actions (id uuid primary key, account uuid not null references accounts on delete cascade,
  machine uuid not null, tab text not null, role text not null, action text not null, args text not null,
  outcome text not null, detail text not null default '', request_id text, at timestamptz not null default now());
alter table agent_actions add column if not exists task text;
create index if not exists agent_actions_at on agent_actions (account, at desc);
create index if not exists agent_actions_request on agent_actions (account, machine, tab, action, request_id) where request_id is not null;
-- A confirm act that waits on the user's approval in the app, then what they decided and it came to.
-- `notified` turns true once the session that asked has the notice.
create table if not exists agent_confirmations (id uuid primary key, account uuid not null references accounts on delete cascade,
  machine uuid not null, tab text not null, session text, role text not null, title text not null default '',
  action text not null, args jsonb not null, request_id text, created_at timestamptz not null default now(),
  decided_at timestamptz, approved boolean, outcome text, notified boolean not null default false,
  target text, result jsonb, unique (account, machine, tab, action, request_id));
-- Why this act waits, when the hub says more than the action's own text: a schedule act's reason.
alter table agent_confirmations add column if not exists about text;
-- Why the session asks, as it said in `act`: one line, secrets masked, at most 200 characters.
alter table agent_confirmations add column if not exists reason text;
-- A Needs you card: one per agent card id `key` in a `scope` (`orchestrator`, `captain:<repo key>`
-- or `captain:<machine>:<path>`), the session that asked it last, and the user's note. `closed_by`
-- is `done` or `withdrawn`.
create table if not exists asks (id uuid primary key, account uuid not null references accounts on delete cascade,
  scope text not null, key text not null, machine uuid not null, tab text not null, session text, role text not null,
  card jsonb not null, note text not null default '', note_rev int not null default 0,
  created_at timestamptz not null default now(), updated_at timestamptz not null default now(),
  closed_at timestamptz, closed_by text, unique (account, scope, key));
create index if not exists asks_open on asks (account) where closed_at is null;
-- The note's rev the session that asked has queued: its notice is sent while `note_rev` is newer.
alter table asks add column if not exists note_sent_rev int not null default 0;
-- The card's version: one more each time a replace changes it, which an answer names.
alter table asks add column if not exists version int not null default 1;
-- When the note's latest rev was saved, so it is told in its place among the answers. Null before it.
alter table asks add column if not exists note_at timestamptz;
-- Each answer to a question of a card, one more `rev` per change, with the question and its option
-- labels in order as the user read them. `choice` is null once cleared. A replace that changes the
-- question or its labels marks its answers `dropped`, and the next answer takes the next rev.
create table if not exists ask_answers (ask uuid not null references asks on delete cascade,
  question text not null, q text not null, opts jsonb not null, choice smallint, rev int not null,
  answered_by uuid references accounts on delete set null, at timestamptz not null default now(),
  queued_at timestamptz, dropped boolean not null default false, primary key (ask, question, rev));
-- A scheduled task per row, as the `schedule::Task` it is (without its hub-computed last run), and
-- the columns the scheduler reads. `next_at` is unix seconds, computed on every save.
create table if not exists tasks (id uuid primary key, account uuid not null references accounts on delete cascade,
  task jsonb not null, enabled boolean not null, next_at bigint, by_agent boolean not null default false,
  created_at timestamptz not null default now());
create index if not exists tasks_account on tasks (account);
create index if not exists tasks_due on tasks (next_at) where enabled and next_at is not null;
-- One occurrence of a task per row, claimed once: `unique (task, due_at)`. `run` is the `schedule::TaskRun`.
create table if not exists task_runs (task uuid not null references tasks on delete cascade,
  account uuid not null references accounts on delete cascade, due_at bigint not null, state text not null,
  run jsonb not null, unique (task, due_at));
create index if not exists task_runs_account on task_runs (account, task, due_at desc);
-- Whether tag and main protection exist for the account's repos: set only by the user's app, off until then.
alter table accounts add column if not exists release_protection boolean not null default false;
-- Whether the account's apps tell whoever runs the hub how pinned is used and where it breaks.
alter table accounts add column if not exists telemetry boolean not null default true;
-- The version of the store and of the secrets the row holds. A write sets them only above what is
-- stored, so a write that lands late never replaces a newer document. A hub that knows nothing of
-- them writes the documents alone and leaves them as they are.
alter table accounts add column if not exists store_version bigint not null default 0;
alter table accounts add column if not exists secrets_version bigint not null default 0;
-- A box an agent opened through act, until the box ends and is recorded as that session's task.
-- `started` is unix milliseconds.
create table if not exists agent_boxes (box text primary key, account uuid not null references accounts on delete cascade,
  machine uuid not null, tab text not null, role text not null, started bigint not null);
-- The end of a task a worker ran for `origin_machine`, which the hub took while that machine was
-- offline, or a worker box's it-ended notice it could not pass on. The row goes once
-- `origin_machine` took it, or after `HELD_FOR`. `unclaimed_at` is when `origin_machine` answered
-- that it did not take it, as one that restarted and forgot the task does, or was removed: the row
-- then stays for `HELD_FOR`, is not offered again, and `unclaimed_ends` lists it.
-- `read_at` is when `origin_machine`'s own status look of the task was answered from the row: that
-- machine knows the task and settled it then, so a later not-taken is its repeat, not a forgotten task.
create table if not exists held_ends (account uuid not null references accounts on delete cascade,
  origin_machine uuid not null, task text not null, origin_tab text not null, from_machine uuid not null,
  report jsonb not null, held_at timestamptz not null default now(),
  primary key (account, origin_machine, task));
alter table held_ends add column if not exists unclaimed_at timestamptz;
alter table held_ends add column if not exists read_at timestamptz;
-- The expiry deletes by age across every account.
create index if not exists held_ends_by_held_at on held_ends (held_at);
-- What might be done, as opposed to memory: an account's own list with an optional project (a repo key).
-- `created_by` is a `schedule::Actor` as json; `created_at` and `updated_at` are unix seconds.
create table if not exists ideas (id uuid primary key, account uuid not null references accounts on delete cascade,
  title text not null, text text not null default '', project text, status text not null default 'open',
  task text, created_by jsonb not null, created_at bigint not null, updated_at bigint not null);
create index if not exists ideas_by_account on ideas (account, updated_at desc);
-- pinned Teams. A team is an accounts row of kind 'team' with no login and no password ('!'): its
-- members act on it through the hub (`teams::team_scope`), never by signing in or pairing.
alter table accounts add column if not exists kind text not null default 'person';
create table if not exists teams (id uuid primary key references accounts on delete cascade, name text not null,
  owner uuid not null references accounts, created_at timestamptz not null default now());
create table if not exists team_members (team uuid not null references teams on delete cascade,
  member uuid not null references accounts on delete cascade, role text not null,
  joined_at timestamptz not null default now(), primary key (team, member));
create index if not exists team_members_by_member on team_members (member);
create table if not exists team_invites (code_hash bytea primary key, team uuid not null references teams on delete cascade,
  made_by uuid not null references accounts, hint text not null, created_at timestamptz not null default now(),
  used_by uuid references accounts on delete set null, used_at timestamptz, revoked boolean not null default false);
create table if not exists team_projects (team uuid not null references teams on delete cascade, key text not null,
  name text not null, repo text not null, member uuid not null references accounts on delete cascade,
  attached_at timestamptz not null default now(), primary key (team, key));
create table if not exists team_groups (team uuid not null references teams on delete cascade, handle text not null,
  about text not null default '', fallback uuid references accounts on delete set null,
  slack_group text not null default '', primary key (team, handle));
create table if not exists team_group_members (team uuid not null, handle text not null, member uuid not null,
  primary key (team, handle, member), foreign key (team, handle) references team_groups on delete cascade,
  foreign key (team, member) references team_members on delete cascade);
create table if not exists team_bots (team uuid not null references teams on delete cascade, workflow text not null,
  owner uuid references accounts on delete set null, calls jsonb not null, limits jsonb not null,
  on_by uuid references accounts on delete set null, on_at timestamptz, primary key (team, workflow));
create table if not exists team_runs (id uuid primary key, team uuid not null references teams on delete cascade,
  workflow text not null, box text, started_by jsonb not null, state text not null, controller uuid references accounts,
  cost_usd double precision not null default 0, active_secs bigint not null default 0,
  started_at timestamptz not null default now(), ended_at timestamptz, outcome text);
create index if not exists team_runs_live on team_runs (team, started_at desc);
create table if not exists team_calls (id uuid primary key, team uuid not null references teams on delete cascade,
  run uuid not null references team_runs on delete cascade, situation text not null, asked jsonb not null,
  question text not null, choices jsonb not null, created_at timestamptz not null default now(),
  escalated_at timestamptz, answered_by uuid references accounts, answered_at timestamptz, answer jsonb, outcome text);
create index if not exists team_calls_open on team_calls (created_at) where answered_at is null;
-- A team's work board: its setup (`work_board::BoardSetup`) and its cards (`work_board::Card`).
create table if not exists team_board (team uuid primary key references teams on delete cascade, setup jsonb not null);
create table if not exists team_cards (team uuid not null references teams on delete cascade, id uuid not null,
  card jsonb not null, primary key (team, id));
alter table team_bots add column if not exists once boolean not null default false;
alter table team_runs add column if not exists subject jsonb;
alter table team_bots add column if not exists off_note text;
-- The hash of the exact step a team-box hook asked about, and when its Go ahead let that step run
-- (unix seconds): each Go ahead lets its step run once (`teams::db::use_go_ahead`).
alter table team_calls add column if not exists step_hash text;
alter table team_calls add column if not exists released_at bigint;
-- When a run last moved to waiting, so the calls tick tells a run left waiting with no open call
-- from one whose call is being opened (`teams::db::stale_waiting`).
alter table team_runs add column if not exists waiting_since timestamptz;
-- Seconds a run waited on its closed calls; with `waiting_since` it gives the run's waiting
-- and active time (`teams::db::RUN_COLUMNS`), which survive a restart.
alter table team_runs add column if not exists waiting_secs bigint not null default 0;
-- When a reserved run's session opened (`teams::db::open_reserved`): its active time counts from
-- then, not from the place it held. Null for a run that opened with its row.
alter table team_runs add column if not exists opened_at timestamptz;
-- One live run per bot and at most `max_live_runs` per team: the events past that wait in their
-- bot's line (`teams::queue`), and the events that started no run are counted by why.
alter table teams add column if not exists max_live_runs integer not null default 3;
create table if not exists team_run_queue (id bigserial primary key, team uuid not null references teams on delete cascade,
  workflow text not null, start jsonb not null, queued_at timestamptz not null default now());
create index if not exists team_run_queue_line on team_run_queue (team, workflow, id);
create table if not exists team_bot_skips (team uuid not null references teams on delete cascade, workflow text not null,
  reason text not null, count bigint not null default 0, primary key (team, workflow, reason));
-- A run whose place a trigger's event holds before its session opens (`teams::queue::admit`):
-- the team's cap counts it from then, and its session's `open` starts it without deciding again.
alter table team_runs add column if not exists reserved boolean not null default false;
-- A waiting event whose turn came (`teams::queue::take_and_start`) stays in its line, granted, with the
-- reserved run that holds its place, until its team's poller claims it (`teams::db::claim`).
alter table team_run_queue add column if not exists granted_at timestamptz;
alter table team_run_queue add column if not exists run uuid;
-- How many of the team's turns found a waiting row's bot unreadable (`teams::queue::UNREAD_PASSES`).
alter table team_run_queue add column if not exists unread_passes integer not null default 0;
-- Since when, and why, the team's waiting line is held (`teams::queue::take_and_start`): its owner sees it.
alter table teams add column if not exists line_held_at timestamptz;
alter table teams add column if not exists line_held_why text;
alter table team_runs add column if not exists reserved_at timestamptz;
-- The model cost a run's box reported (`teams::db::record_model_cost`), the most it told: the
-- run costs `cost_usd` (its box's time) plus this, which its bot's dollars limit caps. Null
-- until the box first reports, so a run never measured is told apart from one that spent nothing.
alter table team_runs add column if not exists model_usd double precision;
alter table team_runs alter column model_usd drop not null;
alter table team_runs alter column model_usd drop default;
-- A run's limit call the limits tick opened (`teams::calls::tick`): the only call that counts as
-- its limit call (`teams::db::runs_at_limit`). A session's own ask never sets it.
alter table team_calls add column if not exists opened_by_hub boolean not null default false;
-- One fire per trigger event (`Db::claim_fire`): the row of the call that claimed the key, kept
-- `FIRES_FOR_DAYS` (`Db::expire_trigger_fires`).
create table if not exists trigger_fires (account uuid not null references accounts on delete cascade,
  workflow text not null, key text not null, at timestamptz not null default now(),
  primary key (account, workflow, key));
create index if not exists trigger_fires_at on trigger_fires (at);
-- The `Connectors` that claimed the fire: its retry of a claim whose insert timed out wins.
alter table trigger_fires add column if not exists claimer text;
-- The hub's last heartbeat, on the database clock (`Db::beat`, `Db::beat_age`).
create table if not exists hub_beat (one boolean primary key default true check (one), at timestamptz not null);
-- The hash of a version a machine handed back, never the version (`Db::keep_offline_edits`).
create table if not exists offline_edits (account uuid not null references accounts on delete cascade,
  item text not null, recorded jsonb not null, primary key (account, item));
-- The global orchestrator settings page's last save (`global_settings`): the cleaned shared
-- settings, and the machines that have not taken it, which get it when they connect.
create table if not exists global_settings_saves (account uuid primary key references accounts on delete cascade,
  id uuid not null, settings jsonb not null, pending uuid[] not null, saved_at timestamptz not null default now());
-- Pending trigger arrivals for multi-trigger Join nodes (`Db::record_join_arrival`), expired by `Db::expire_join_arrivals`.
create table if not exists join_arrivals (account uuid not null references accounts on delete cascade,
  workflow text not null, join_node text not null, correlation_key text not null, trigger_node text not null,
  payload jsonb not null, at timestamptz not null default now(), expires_at timestamptz not null,
  primary key (account, workflow, join_node, correlation_key, trigger_node));
create index if not exists join_arrivals_expires_idx on join_arrivals (expires_at);
-- Completed cross-source Joins kept durably until enqueued into `Connector.pending_starts` and acknowledged.
create table if not exists completed_joins (account uuid not null references accounts on delete cascade,
  workflow text not null, fire_key text not null, payload jsonb not null,
  at timestamptz not null default now(),
  primary key (account, workflow, fire_key));
";
/// How long the hub keeps a trigger's claimed fire, in days: `connectors::FIRES_KEPT`.
const FIRES_FOR_DAYS: u64 = 7;
const _: () = assert!(FIRES_FOR_DAYS * 24 * 60 * 60 == pinned_core::connectors::FIRES_KEPT.as_secs());
// A change older than the catch-up is never claimed, so a dropped claim never fires again.
const _: () = assert!(pinned_core::connectors::CATCH_UP.as_secs() < FIRES_FOR_DAYS * 24 * 60 * 60);
/// How long the hub keeps an end that its machine never came back for.
const HELD_FOR: &str = "interval '30 days'";
/// The most held ends one hub-wide expiry run deletes.
pub const HELD_EXPIRY_BATCH: i64 = 1000;
/// The most waiting held ends of one machine the hub reads at once when it connects.
pub const HELD_PAGE: i64 = 500;
/// The most unclaimed ends `unclaimed_ends` lists, the newest.
pub const HELD_UNCLAIMED_LIST: i64 = 200;
const LEARNING_SCHEMA: &str = "
create table if not exists dictation_feedback (id uuid primary key, account uuid not null,
  created_at timestamptz not null default now(), rating text not null, raw text not null, cleaned text not null,
  final_text text not null, locale text not null, engine text not null, app_version text not null,
  platform text not null, duration_ms bigint not null);
";
/// An end the hub keeps for the machine whose tab delegated the task, as `held_ends` stores it.
pub struct HeldEnd {
    pub task: String,
    pub tab: String,
    pub from: Uuid,
    /// The `RemoteEnd`.
    pub end: Value,
    /// When `origin` answered it did not take it, unix milliseconds; `None` while it waits to be offered.
    pub unclaimed_at: Option<u64>,
    /// Whether `origin`'s own status look of the task was answered from it.
    pub read: bool,
}

/// A box row of the account, as the Usage page joins it to what Upstash lists.
pub struct OpenedBox {
    pub upstash: String,
    pub folder: Option<String>,
    pub repo: Option<String>,
    pub role: Option<String>,
    pub machine: Option<String>,
}
/// The account `$1`'s boxes its agents have open: its rows not ending that a workflow, a worker or a
/// Captain holds, and the session boxes (connector `$2`) an agent opened, kept in `agent_boxes`. A
/// session box the user opened is none, and neither is a workflow's Run now, the user's own act.
const AGENT_BOXES_OPEN: &str = "select count(*) from boxes b where b.account = $1 and b.phase in ('creating', 'booting', 'running') \
     and not coalesce(b.subject->>'issue' like 'run-now:%', false) \
     and (b.connector <> $2 or exists (select 1 from agent_boxes a where a.box = b.id and a.account = b.account))";

const BOX_COLUMNS: &str = "id, account, machine, upstash, connector, subject, spec, size, phase, reason, extract(epoch from now() - created_at)::float8";
/// How often a push reads again what synced projects take and the database's size.
const SYNC_READ_EVERY: Duration = Duration::from_secs(60);
/// How long after the last read of what synced projects take a push about to be refused for the
/// total reads it again.
const SYNC_FRESH_READ_EVERY: Duration = Duration::from_secs(5);

const CODE_ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZ23456789";
const CODE_LEN: usize = 8;
const INVITE_GROUPS: usize = 4;
/// A login unused this long stops working; every use pushes it back.
const LOGIN_IDLE_DAYS: i32 = 90;

#[derive(Clone)]
pub struct Db {
    sealer: Sealer,
    connection: Connection,
    /// Opened on first use. The shared connection pipelines every caller's statements, so a
    /// transaction there would take in other callers' statements too.
    transactions: Arc<tokio::sync::Mutex<Option<Client>>>,
    sync_space: Arc<SyncSpace>,
}

/// What synced projects may take on the hub, and what this hub counts they take.
struct SyncSpace {
    limits: SyncLimits,
    /// The check of a growing push and its reservation happen under this one lock, so two pushes at
    /// once cannot both take the last of the space. The count is this process's: the hub runs as
    /// one process, and another on the same database would count only its own pushes between reads.
    counted: tokio::sync::Mutex<Counted>,
    /// Held for reading by a growing push while it writes; `Db::pause_sync_writes` holds it for a test.
    writes: Arc<tokio::sync::RwLock<()>>,
}

/// Bytes, as `octet_length` counts the stored files.
#[derive(Default)]
struct Counted {
    /// Every stored file at the last read; none until a read succeeds, and then nothing is refused for the total.
    sum: Option<i64>,
    /// When `sum` was last read, or a read of it failed.
    sum_at: Option<Instant>,
    /// What the pushes taken since that read added.
    grown: i64,
    /// What the pushes still writing their files reserved.
    writing: i64,
    /// `pg_database_size` at the last read.
    db: Option<i64>,
    /// When the sum and the database's size were last read, each on its own, or a read failed.
    read_at: Option<Instant>,
}

impl SyncSpace {
    fn new(limits: SyncLimits) -> Arc<SyncSpace> {
        Arc::new(SyncSpace { limits, counted: Default::default(), writes: Default::default() })
    }
}

impl Counted {
    fn read_sum(&mut self, sum: i64, now: Instant) {
        self.sum = Some(sum);
        self.grown = 0;
        self.sum_at = Some(now);
    }

    /// Whether `growth` more would pass the total, or the database is past its limit.
    fn full(&self, limits: &SyncLimits, growth: i64) -> bool {
        self.sum.is_some_and(|sum| sum + self.grown + self.writing + growth > limits.total) || self.db.is_some_and(|db| db > limits.db)
    }

    fn due(at: Option<Instant>, every: Duration, now: Instant) -> bool {
        at.is_none_or(|at| now.saturating_duration_since(at) >= every)
    }
}

/// The growth a push reserved while it writes its files. Dropped, it gives the reservation back,
/// and counts it as grown if the push was `taken`.
struct SyncReserved {
    space: Arc<SyncSpace>,
    growth: i64,
    taken: bool,
}

impl Drop for SyncReserved {
    fn drop(&mut self) {
        let (growth, taken) = (self.growth, self.taken);
        let settle = move |counted: &mut Counted| {
            counted.writing -= growth;
            if taken {
                counted.grown += growth;
            }
        };
        match self.space.counted.try_lock() {
            Ok(mut counted) => settle(&mut counted),
            Err(_) => {
                let space = self.space.clone();
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    runtime.spawn(async move { settle(&mut *space.counted.lock().await) });
                }
            }
        }
    }
}

/// The refusal of a push that would grow synced projects past what the whole hub may keep, or of
/// any growing push while the database is past its limit.
fn hub_full() -> String {
    format!("{}the space the hub has left; nothing is deleted, the push is refused", sync::LIMIT_REFUSAL)
}

/// The learning database. It holds no accounts, so its rows name the account only by id.
#[derive(Clone)]
pub struct Learning(Connection);

#[derive(Clone)]
struct Connection {
    url: Arc<str>,
    /// Replaced when Postgres drops the connection, as on its restart, so the hub doesn't stay
    /// down, and when a write gave it up (`write`). None until the next `client` opens one.
    client: Arc<tokio::sync::Mutex<Option<Arc<Client>>>>,
    /// `WRITE_WAIT` unless a test shortened it (`Db::shorten_write_wait`); 0 is unset.
    write_wait_ms: Arc<std::sync::atomic::AtomicU64>,
}

/// How long opening a connection to Postgres may take, unless the url says.
const CONNECT_WAIT: Duration = Duration::from_secs(10);
/// Postgres cancels a statement of the hub's that runs longer (`statement_timeout`).
const STATEMENT_LIMIT: Duration = Duration::from_secs(120);
/// How long `Connection::write` waits for a client and its statement together before it gives the
/// connection up. Longer than `STATEMENT_LIMIT`, so Postgres has cancelled a statement it was
/// running by then.
const WRITE_WAIT: Duration = Duration::from_secs(150);
/// Postgres refuses a statement of the hub's that waits longer on a lock (`lock_timeout`): the
/// shared connections pipeline every account's statements, so one waiting stalls them all.
const LOCK_LIMIT: Duration = Duration::from_secs(2);
/// What a statement refused by `LOCK_LIMIT` answers, as an ordinary error. The hub does not
/// repeat the statement itself: the caller hears it and decides. A person's or a bot's call is
/// refused with it and tried again by them, a trigger's check finds its event again on its next
/// pass, and the store writer (`store_writes`) keeps the document and resends it.
pub const BUSY: &str = pinned_core::wire::HUB_BUSY;

impl Connection {
    async fn open(url: &str, schema: &str) -> Result<Connection, String> {
        let client = open(url).await?;
        // The schema waits on locks as long as it must: a hub starting while another still runs
        // must not fail its migration on that hub's short lock waits. Bounded again after it.
        client.batch_execute("set lock_timeout = 0").await.map_err(|e| format!("could not create the tables: {e}"))?;
        create(&client, schema).await.map_err(|e| format!("could not create the tables: {e}"))?;
        bound_lock_waits(&client).await?;
        Ok(Connection { url: url.into(), client: Arc::new(tokio::sync::Mutex::new(Some(Arc::new(client)))), write_wait_ms: Arc::default() })
    }

    async fn client(&self) -> Result<Arc<Client>, String> {
        let mut client = self.client.lock().await;
        match &*client {
            Some(open) if !open.is_closed() => Ok(open.clone()),
            _ => {
                let fresh = Arc::new(open(&self.url).await?);
                *client = Some(fresh.clone());
                eprintln!("pinned-server: reconnected to Postgres");
                Ok(fresh)
            }
        }
    }

    /// Runs one write and answers the rows it changed, waiting at most `write_wait` for the
    /// client and the statement together. A write that gets no answer by then gives its
    /// connection up, and the next `client` opens another. Nothing is cancelled: a cancel reaches
    /// whatever that backend runs then, maybe another caller's statement. The statement may still
    /// run later, which the versions of the row make harmless.
    async fn write(&self, statement: &str, params: &[&(dyn tokio_postgres::types::ToSql + Sync)]) -> Result<u64, WriteFailure> {
        self.bounded(|client| async move { client.execute(statement, params).await }).await
    }

    /// Runs `run` on the client as `write` runs its statement, within the same wait.
    async fn bounded<T, F>(&self, run: impl FnOnce(Arc<Client>) -> F) -> Result<T, WriteFailure>
    where
        F: std::future::Future<Output = Result<T, tokio_postgres::Error>>,
    {
        let mut used = None;
        let attempt = async {
            let client = self.client().await.map_err(WriteFailure::Failed)?;
            used = Some(client.clone());
            run(client).await.map_err(WriteFailure::of)
        };
        let wait = self.write_wait();
        match tokio::time::timeout(wait, attempt).await {
            Ok(done) => done,
            Err(_) => {
                if let Some(client) = used {
                    // Bounded too: another caller may hold the lock while it connects.
                    if let Ok(mut shared) = tokio::time::timeout(CONNECT_WAIT, self.client.lock()).await {
                        if shared.as_ref().is_some_and(|open| Arc::ptr_eq(open, &client)) {
                            *shared = None;
                        }
                    }
                }
                Err(WriteFailure::Failed(format!("Postgres did not answer within {}s; the connection is given up", wait.as_secs())))
            }
        }
    }

    fn write_wait(&self) -> Duration {
        match self.write_wait_ms.load(std::sync::atomic::Ordering::Relaxed) {
            0 => WRITE_WAIT,
            ms => Duration::from_millis(ms),
        }
    }
}

pub struct Token {
    pub text: String,
    pub hash: Vec<u8>,
}

impl Token {
    pub fn new() -> Token {
        let mut bytes = [0u8; 32];
        OsRng.fill_bytes(&mut bytes);
        let text = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        Token { hash: hash(&text), text }
    }
}

pub fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

pub fn pair_code() -> String {
    (0..CODE_LEN).map(|_| CODE_ALPHABET[OsRng.next_u32() as usize % CODE_ALPHABET.len()] as char).collect()
}

/// A fresh invite code, such as `K7QM-2XRP-9HTB-WNCE`.
pub fn invite_code() -> String {
    (0..INVITE_GROUPS).map(|_| pair_code()[..4].to_owned()).collect::<Vec<_>>().join("-")
}

/// The hash an invite code is kept as. Case, spaces and dashes don't matter.
pub fn invite_hash(code: &str) -> Vec<u8> {
    hash(&code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect::<String>())
}

/// What spending an invite code on a new account came to.
pub enum Invited {
    Created(AccountView),
    /// The code is unknown, used, revoked or expired. The account was not made.
    NoInvite,
    /// The code is good but the email is taken. The code stays unused.
    EmailTaken,
}

/// An audit row as an act writes it.
pub struct Audit<'a> {
    pub account: Uuid,
    pub machine: Uuid,
    pub tab: &'a str,
    pub role: ActorRole,
    pub action: &'a str,
    pub args: &'a str,
    pub outcome: AuditOutcome,
    pub detail: &'a str,
    pub request_id: Option<&'a str>,
    /// The scheduled task the act is about.
    pub task: Option<&'a str>,
}

/// A login token's account, and whether an app locked it (`Db::login`).
pub struct Login {
    pub account: Uuid,
    pub locked: bool,
}

/// A card a session puts up, and that session: its scope, machine, tab, Claude session and role.
pub struct NewAsk<'a> {
    pub scope: &'a str,
    pub machine: Uuid,
    pub tab: &'a str,
    pub session: Option<&'a str>,
    pub role: ActorRole,
    pub card: &'a AskCard,
}

/// The session that asked a stored card.
pub struct AskedBy {
    pub machine: Uuid,
    pub tab: String,
    pub session: Option<String>,
}

/// What `put_ask` did with a card.
pub enum Put {
    /// Stored as card `id`, keeping the answers of `kept` and dropping those of `dropped`, which
    /// the session the card named before takes back as `recall` says.
    Stored { id: Uuid, kept: Vec<String>, dropped: Vec<String>, recall: Option<Recall> },
    /// Its id names a closed card of the scope.
    Closed,
    /// Its id names an open card another live session asked.
    Taken,
    ScopeFull,
    AccountFull,
}

/// The machine and tab a replaced card named before, which its answers were told to, and each
/// answer rev, as question and rev, the replace dropped.
pub struct Recall {
    pub machine: Uuid,
    pub tab: String,
    pub dropped: Vec<(String, i32)>,
}

/// A card whose session that asked has not queued every answer and note: where they go, and what.
pub struct Untold {
    pub id: Uuid,
    pub machine: Uuid,
    pub tab: String,
    pub session: Option<String>,
    pub card: AskCard,
    /// Each answer and the note its session has not queued, in the order the user saved them.
    pub saves: Vec<Save>,
}

/// One save of a card that its session has not queued.
pub enum Save {
    Answer(UntoldAnswer),
    /// The note at its latest rev.
    Note { text: String, rev: i32 },
}

/// One rev of the answer to a question: the choice before it, if any, and its own.
pub struct UntoldAnswer {
    pub question: String,
    pub rev: i32,
    pub was: Option<u8>,
    pub now: Option<u8>,
}

/// Which cards' untold answers to read: one card's, or those of every card a machine's session asked.
pub enum UntoldOf {
    Card(Uuid),
    Machine(Uuid),
}

/// A question's option labels in order, as an answer to it keeps them.
fn labels(question: &AskQuestion) -> Value {
    Value::from(question.opts.iter().map(|o| o.label.clone()).collect::<Vec<_>>())
}

fn role_text(role: ActorRole) -> String {
    serde_json::to_value(role).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// A confirmation as the hub keeps it: what the user sees, and the Claude session that asked,
/// which finds its tab after a restart.
pub struct Held {
    pub confirmation: Confirmation,
    pub session: Option<String>,
    /// What running it answered, as the agent may see it.
    pub result: Value,
}

const CONFIRMATION_COLUMNS: &str = "c.id, extract(epoch from c.created_at)::bigint, c.machine, coalesce(m.name, ''), c.tab, c.title, c.role, c.action, c.args,
  c.request_id, c.approved, extract(epoch from c.decided_at)::bigint, c.outcome, c.session, c.target, c.result, c.about, c.reason";

fn held(r: &tokio_postgres::Row) -> Held {
    let role: String = r.get(6);
    let action: String = r.get(7);
    let decided_at: Option<i64> = r.get(11);
    let confirmation = Confirmation {
        id: r.get::<_, Uuid>(0).to_string(),
        at: r.get(1),
        machine: r.get::<_, Uuid>(2).to_string(),
        machine_name: r.get(3),
        tab: r.get(4),
        title: r.get(5),
        role: serde_json::from_value(Value::String(role)).unwrap_or(ActorRole::Session),
        about: r.get::<_, Option<String>>(16).filter(|about| !about.is_empty()).unwrap_or_else(|| pinned_core::surface::find(&action).map_or_else(String::new, |a| a.about.to_owned())),
        action,
        args: r.get(8),
        target: r.get(14),
        request_id: r.get(9),
        decision: decided_at.and(r.get::<_, Option<bool>>(10)).map(|approved| if approved { Decision::Approved } else { Decision::Denied }),
        decided_at,
        outcome: r.get(12),
        reason: r.get(17),
    };
    Held { confirmation, session: r.get(13), result: r.get::<_, Option<Value>>(15).unwrap_or(Value::Null) }
}

pub struct MachineRow {
    pub id: Uuid,
    pub account: Uuid,
    pub name: String,
    /// The machine runs in one of the account's boxes, so it takes only that box's run.
    pub dedicated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineAuth {
    pub machine_id: Uuid,
    pub account_id: Uuid,
    pub team: bool,
    pub dedicated: bool,
}

pub struct Connectors {
    pub store: Value,
    pub secrets: BTreeMap<String, String>,
    /// The newest version the row holds of either document; this process writes above it.
    pub version: i64,
}

/// Why a write of an account's document did not happen.
#[derive(Debug)]
pub enum WriteFailure {
    /// Postgres refused the document (SQLSTATE class 22 or 23): the same document is refused
    /// again however often it is written.
    Refused { sqlstate: String },
    /// The connection or a wait failed, or the statement, the schema or the grants are wrong
    /// (class 42), which a fix or a migration ends; the same write may work later.
    Failed(String),
}

impl WriteFailure {
    fn of(e: tokio_postgres::Error) -> WriteFailure {
        match e.code().map(|code| code.code()) {
            Some(sqlstate) if ["22", "23"].iter().any(|class| sqlstate.starts_with(class)) => WriteFailure::Refused { sqlstate: sqlstate.to_owned() },
            _ => WriteFailure::Failed(err(e)),
        }
    }
}

/// Seals the integrations' keys before they reach Postgres, so a dump or a backup of the
/// database alone doesn't give them away.
#[derive(Clone)]
pub struct Sealer(Arc<ChaCha20Poly1305>);

const SEALED: &str = "sealed:";

impl Sealer {
    /// The key in `file`, made on first use, readable only by the hub's user.
    pub fn load(file: &Path) -> Result<Sealer, String> {
        let key = match std::fs::read(file) {
            Ok(key) => key,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = ChaCha20Poly1305::generate_key(&mut OsRng).to_vec();
                if let Some(dir) = file.parent() {
                    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
                }
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file).map_err(|e| format!("could not create {}: {e}", file.display()))?;
                f.write_all(&key).map_err(|e| format!("could not write {}: {e}", file.display()))?;
                key
            }
            Err(e) => return Err(format!("could not read {}: {e}", file.display())),
        };
        let key = Key::from_exact_iter(key).ok_or_else(|| format!("{} does not hold a 32-byte key", file.display()))?;
        Ok(Sealer(Arc::new(ChaCha20Poly1305::new(&key))))
    }

    fn seal(&self, secret: &str) -> String {
        let nonce = ChaCha20Poly1305::generate_nonce(&mut OsRng);
        let mut sealed = nonce.to_vec();
        sealed.extend(self.0.encrypt(&nonce, secret.as_bytes()).expect("sealing a short secret cannot fail"));
        format!("{SEALED}{}", BASE64.encode(sealed))
    }

    /// A value written before sealing came in reads as it is, and is sealed when it is next saved.
    fn open(&self, value: &str) -> Result<String, String> {
        let Some(sealed) = value.strip_prefix(SEALED) else { return Ok(value.to_owned()) };
        let unreadable = || "a secret can't be opened with this hub's key file".to_owned();
        let sealed = BASE64.decode(sealed).map_err(|_| unreadable())?;
        if sealed.len() < 12 {
            return Err(unreadable());
        }
        let (nonce, ciphertext) = sealed.split_at(12);
        let secret = self.0.decrypt(Nonce::from_slice(nonce), ciphertext).map_err(|_| unreadable())?;
        String::from_utf8(secret).map_err(|_| unreadable())
    }
}

async fn open(url: &str) -> Result<Client, String> {
    let mut config: tokio_postgres::Config = url.parse().map_err(|e| format!("could not connect to Postgres: {e}"))?;
    if config.get_connect_timeout().is_none() {
        config.connect_timeout(CONNECT_WAIT);
    }
    // A peer that went away without closing is noticed in about a minute, not at the kernel's
    // hours, so a statement waiting on it fails and the connection is replaced.
    config.keepalives(true).keepalives_idle(Duration::from_secs(30)).keepalives_interval(Duration::from_secs(10)).keepalives_retries(3);
    config.tcp_user_timeout(Duration::from_secs(60));
    let connecting = tokio::time::timeout(CONNECT_WAIT + Duration::from_secs(5), config.connect(NoTls));
    let (client, connection) = connecting.await.map_err(|_| "could not connect to Postgres: it did not answer".to_string())?.map_err(|e| format!("could not connect to Postgres: {e}"))?;
    tokio::spawn(async move {
        if let Err(e) = connection.await {
            eprintln!("pinned-server: Postgres connection ended: {e}");
        }
    });
    let session = &client;
    session_limits(|sql| async move { session.batch_execute(&sql).await }).await?;
    Ok(client)
}

/// Sets `STATEMENT_LIMIT` and `LOCK_LIMIT` on a session through `run`. Plain statements rather
/// than startup options, which a pooler in front of Postgres may refuse. A session without
/// either is refused: one statement of the hub's that runs or waits too long stalls every
/// account's statements behind it.
async fn session_limits<F: std::future::Future<Output = Result<(), E>>, E: std::fmt::Display>(run: impl Fn(String) -> F) -> Result<(), String> {
    limit("statement timeout", run(format!("set statement_timeout = {}", STATEMENT_LIMIT.as_millis()))).await?;
    limit("lock timeout", run(lock_limit())).await
}

/// Sets `LOCK_LIMIT` on `client` for its session again.
async fn bound_lock_waits(client: &Client) -> Result<(), String> {
    limit("lock timeout", client.batch_execute(&lock_limit())).await
}

pub(crate) fn lock_limit() -> String {
    format!("set lock_timeout = {}", LOCK_LIMIT.as_millis())
}

/// What setting the session limit `what` answered: an error unless Postgres took it. Bounded like
/// the connect: `client` runs this holding the lock every caller waits on.
async fn limit<E: std::fmt::Display>(what: &str, set: impl std::future::Future<Output = Result<(), E>>) -> Result<(), String> {
    match tokio::time::timeout(CONNECT_WAIT, set).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => Err(format!("could not connect to Postgres: it refused the {what}: {e}")),
        Err(_) => Err(format!("could not connect to Postgres: it did not answer the {what}")),
    }
}

/// Runs `schema` one statement at a time, each only when the catalog says it would change
/// something. A statement that changes nothing may still take a lock that waits on another hub's
/// rows (`add column if not exists` takes its table's exclusive lock; `create index if not
/// exists` waits on its table's writes), and while it waits every statement of a hub still
/// running on that table queues behind it. One that is needed waits as long as it must.
async fn create(client: &Client, schema: &str) -> Result<(), tokio_postgres::Error> {
    for statement in statements(schema) {
        if needed(client, &needs(&statement)).await? {
            client.batch_execute(&statement).await?;
        }
    }
    Ok(())
}

/// The statements of `schema`, in order, without its comment lines.
fn statements(schema: &str) -> Vec<String> {
    let text = schema.lines().filter(|line| !line.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
    text.split(';').map(str::trim).filter(|statement| !statement.is_empty()).map(String::from).collect()
}

/// What the catalog must lack for a schema statement to run.
#[derive(Debug, PartialEq)]
enum Needs<'a> {
    /// Nothing: it takes no lock that waits on another hub's rows when it changes nothing
    /// (`create table if not exists` on a table that exists; an `update` that matches no row).
    Nothing,
    /// `alter table <table> add column if not exists <column>, ...`: any of the columns.
    Columns(&'a str, Vec<&'a str>),
    /// `create index if not exists <index> ...`: the index.
    Index(&'a str),
    /// `alter table <table> alter column <column> drop not null`: the column's being nullable.
    Nullable(&'a str, &'a str),
    /// `alter table <table> alter column <column> drop default`: the column's having no default.
    NoDefault(&'a str, &'a str),
}

fn needs(statement: &str) -> Needs<'_> {
    const ADD: [&str; 5] = ["add", "column", "if", "not", "exists"];
    let words: Vec<&str> = statement.split_whitespace().collect();
    match words[..] {
        ["create", "index", "if", "not", "exists", index, ..] => Needs::Index(index),
        ["alter", "table", table, "alter", "column", column, "drop", "not", "null"] => Needs::Nullable(table, column),
        ["alter", "table", table, "alter", "column", column, "drop", "default"] => Needs::NoDefault(table, column),
        ["alter", "table", table, ..] if words[3..].starts_with(&ADD) => {
            Needs::Columns(table, words.windows(ADD.len() + 1).filter(|w| w[..ADD.len()] == ADD).map(|w| w[ADD.len()].trim_end_matches(',')).collect())
        }
        _ => Needs::Nothing,
    }
}

/// Whether the catalog lacks what `needs` names, so its statement would change something.
async fn needed(client: &Client, needs: &Needs<'_>) -> Result<bool, tokio_postgres::Error> {
    const COLUMN: &str = "from pg_attribute where attrelid = to_regclass($1::text) and attnum > 0 and not attisdropped";
    Ok(match needs {
        Needs::Nothing => true,
        Needs::Columns(table, columns) => {
            let found: i64 = client.query_one(&format!("select count(*) {COLUMN} and attname::text = any($2::text[])"), &[table, columns]).await?.get(0);
            found < columns.len() as i64
        }
        Needs::Index(index) => client.query_one("select to_regclass($1::text) is null", &[index]).await?.get(0),
        Needs::Nullable(table, column) => client.query_one(&format!("select coalesce(bool_or(attnotnull), true) {COLUMN} and attname::text = $2::text"), &[table, column]).await?.get(0),
        Needs::NoDefault(table, column) => client.query_one(&format!("select coalesce(bool_or(atthasdef), true) {COLUMN} and attname::text = $2::text"), &[table, column]).await?.get(0),
    })
}

/// Whether Postgres refused `e` for waiting on a lock past `LOCK_LIMIT`.
pub(crate) fn lock_refused(e: &tokio_postgres::Error) -> bool {
    e.code() == Some(&tokio_postgres::error::SqlState::LOCK_NOT_AVAILABLE)
}

pub(crate) fn err(e: tokio_postgres::Error) -> String {
    if lock_refused(&e) {
        return BUSY.into();
    }
    if one_live_run_refused(&e) {
        return ONE_LIVE_RUN.into();
    }
    e.to_string()
}

/// The index that holds, in Postgres too, the rule the team's turn keeps (`teams::queue`): a bot
/// has at most one live run. A write of a second one, by any path, is refused.
const ONE_LIVE_RUN_INDEX: &str = "team_runs_one_live_per_bot";
/// What a write refused by `ONE_LIVE_RUN_INDEX` answers.
pub const ONE_LIVE_RUN: &str = "this bot already has a live run; try again once it ends";

/// Whether Postgres refused `e` for giving a bot a second live run (`ONE_LIVE_RUN_INDEX`).
pub(crate) fn one_live_run_refused(e: &tokio_postgres::Error) -> bool {
    e.code() == Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION) && e.as_db_error().and_then(|d| d.constraint()) == Some(ONE_LIVE_RUN_INDEX)
}

/// Sets `ONE_LIVE_RUN_INDEX` at the hub's start, unless it is there. A database where some bot
/// already has more than one live run (left by an older hub) keeps them as they are: the index is
/// not set, the start says so, and the next start tries again. No failure here stops the start:
/// the team's turn still holds the rule, and the start logs that the index is not set.
async fn one_live_run_per_bot(url: &str) {
    let set = async {
        let client = open(url).await.map_err(|_| "it could not connect".to_owned())?;
        set_one_live_run(&client).await.map_err(|e| format!("Postgres refused it ({})", e.code().map_or("no code", |c| c.code())))
    };
    match set.await {
        Ok(clashing) if clashing.is_empty() => {}
        Ok(clashing) => eprintln!("pinned-server: {}", clashing_line(&clashing)),
        Err(why) => eprintln!("pinned-server: one live run per bot: the rule was not set: {why}; the next start tries again"),
    }
}

/// How many bots of the start's log `clashing_line` names; the rest it counts.
const CLASHING_NAMED: usize = 20;

/// What a start logs when the bots `clashing` (team, workflow) have more than one live run: their
/// count, and the ids of the first `CLASHING_NAMED`. A workflow id that is not a uuid is not shown.
fn clashing_line(clashing: &[(Uuid, String)]) -> String {
    let count = match clashing.len() {
        1 => "1 bot has".to_owned(),
        n => format!("{n} bots have"),
    };
    let named: Vec<String> = clashing
        .iter()
        .take(CLASHING_NAMED)
        .map(|(team, workflow)| format!("({team}, {})", Uuid::parse_str(workflow).map_or_else(|_| "an id that is not a uuid".to_owned(), |w| w.to_string())))
        .collect();
    let more = match clashing.len().saturating_sub(CLASHING_NAMED) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    format!(
        "one live run per bot: {count} more than one live run; the rule starts on the first start after they end; bots (team, workflow): {}{more}",
        named.join(", ")
    )
}

/// The bots (team, workflow) that have more than one live run; when none, the index is set. A start that finds the
/// index takes no lock. Otherwise the count and the index are one transaction holding `share row
/// exclusive` on `team_runs` (it waits as long as it must, as a needed schema statement does): no
/// run is written between the two, and a second hub starting meanwhile waits for it, then finds the
/// index. That lock blocks writes of team runs, not reads, for one scan of the table and the sort
/// of its live rows. Dropping `client` on an error rolls the transaction back.
async fn set_one_live_run(client: &Client) -> Result<Vec<(Uuid, String)>, tokio_postgres::Error> {
    const FOUND: &str = "select to_regclass($1::text) is not null";
    if client.query_one(FOUND, &[&ONE_LIVE_RUN_INDEX]).await?.get(0) {
        return Ok(vec![]);
    }
    let live = crate::teams::db::LIVE;
    client.batch_execute("begin; set local lock_timeout = 0; lock table team_runs in share row exclusive mode").await?;
    let clashing: Vec<(Uuid, String)> = client
        .query(&format!("select team, workflow from team_runs where state in {live} group by team, workflow having count(*) > 1 order by team, workflow"), &[])
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    if clashing.is_empty() {
        client.batch_execute(&format!("create unique index if not exists {ONE_LIVE_RUN_INDEX} on team_runs (team, workflow) where state in {live}")).await?;
    }
    client.batch_execute("commit").await?;
    Ok(clashing)
}

/// Gives every write to a `project_files` row its project's next revision, whichever statement or
/// hub binary writes it, so a delta (`Db::sync_changes`) misses none. An insert that will conflict
/// takes none: the update it turns into takes one if it writes, and a stale deletion skipped by
/// `write_pushed`'s condition writes nothing and moves no head. A push of n files that land moves
/// the head by n. The head's row lock is held to commit, so one project's writes take their
/// revisions in commit order.
const SYNC_REVISIONS: &str = "
create or replace function project_files_rev() returns trigger language plpgsql as $$
begin
  if tg_op = 'INSERT' and exists (select 1 from project_files where account = new.account and project = new.project and path = new.path) then
    return new;
  end if;
  insert into sync_revs as r (account, project, rev) values (new.account, new.project, 1)
    on conflict (account, project) do update set rev = r.rev + 1
    returning r.rev into new.rev;
  return new;
end $$;
create trigger project_files_rev before insert or update on project_files for each row execute procedure project_files_rev()";

/// Sets `SYNC_REVISIONS` unless it is there. A hub starting while another sets it waits on the
/// table's lock and then finds it. Dropping `client` on an error rolls the transaction back.
async fn set_sync_revisions(client: &Client) -> Result<(), tokio_postgres::Error> {
    const FOUND: &str = "select exists (select 1 from pg_trigger where tgname = 'project_files_rev' and tgrelid = 'project_files'::regclass)";
    if client.query_one(FOUND, &[]).await?.get(0) {
        return Ok(());
    }
    client.batch_execute("begin; set local lock_timeout = 0; lock table project_files in share row exclusive mode").await?;
    if !client.query_one(FOUND, &[]).await?.get::<_, bool>(0) {
        client.batch_execute(SYNC_REVISIONS).await?;
    }
    client.batch_execute("commit").await
}

/// The row, or what deleting its box takes when its run is in a shape this hub can't read.
fn box_row(r: &tokio_postgres::Row) -> Result<BoxRow, Remains> {
    let (id, machine, upstash): (String, Uuid, _) = (r.get(0), r.get(2), r.get::<_, Option<String>>(3).map(BoxId));
    let unreadable = |e: serde_json::Error| Remains { id: id.clone(), account: r.get(1), machine, upstash: upstash.clone(), why: format!("its row is unreadable: {e}") };
    Ok(BoxRow {
        account: r.get(1),
        machine,
        connector: r.get(4),
        subject: serde_json::from_value(r.get(5)).map_err(unreadable)?,
        spec: serde_json::from_value(r.get(6)).map_err(unreadable)?,
        work: match r.get::<_, Value>(6).get("work") {
            Some(work) => serde_json::from_value(work.clone()).map_err(unreadable)?,
            None => BoxWork::Run,
        },
        size: serde_json::from_value(Value::String(r.get(7))).map_err(unreadable)?,
        phase: Phase::load(r.get(8), r.get(9)),
        age: std::time::Duration::from_secs_f64(r.get::<_, f64>(10).max(0.0)),
        upstash,
        id,
    })
}

fn readable(row: Result<BoxRow, Remains>) -> Result<BoxRow, String> {
    row.map_err(|r| format!("box {} {}; the next check deletes it", r.id, r.why))
}

/// A fixed message that reaches the agent's answer, the audit detail and the hub log: a serde
/// message can quote a stored value, so it is not kept, and only the ids go to the hub's own log.
fn stored_task(account: Uuid, id: Uuid, value: Value) -> Result<Task, String> {
    serde_json::from_value(value).map_err(|_| {
        eprintln!("pinned-server: account {account}'s task {id} does not read as a task");
        format!("task {id} could not be read")
    })
}

/// A run's `task_runs` columns: its task's id, its state as `RunState` serializes it, and the run.
fn run_row(run: &TaskRun) -> Result<(Uuid, String, Value), String> {
    let task = Uuid::parse_str(&run.task).map_err(|_| format!("{} is not a task id", run.task))?;
    let value = serde_json::to_value(run).map_err(|e| e.to_string())?;
    Ok((task, value["state"].as_str().unwrap_or_default().to_owned(), value))
}

fn stored_marks(account: Uuid, value: Value) -> Result<SessionMarks, String> {
    serde_json::from_value(value).map_err(|e| format!("account {account} has unreadable session marks: {e}"))
}

impl Learning {
    pub async fn connect(url: &str) -> Result<Learning, String> {
        Connection::open(url, LEARNING_SCHEMA).await.map(Learning).map_err(|e| format!("learning database: {e}"))
    }

    pub async fn save_dictation(&self, account: Uuid, feedback: &DictationFeedback) -> Result<(), String> {
        let rating = match feedback.rating {
            DictationRating::Good => "good",
            DictationRating::Bad => "bad",
        };
        let engine = match feedback.engine {
            DictationEngine::Native => "native",
            DictationEngine::Web => "web",
        };
        let duration = i64::try_from(feedback.duration_ms).map_err(|e| e.to_string())?;
        self.0
            .client()
            .await?
            .execute(
                "insert into dictation_feedback (id, account, rating, raw, cleaned, final_text, locale, engine, app_version, platform, duration_ms)
                 values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
                &[
                    &Uuid::new_v4(),
                    &account,
                    &rating,
                    &feedback.raw,
                    &feedback.cleaned,
                    &feedback.final_text,
                    &feedback.locale,
                    &engine,
                    &feedback.app_version,
                    &feedback.platform,
                    &duration,
                ],
            )
            .await
            .map_err(err)
            .map(drop)
    }
}

/// A file a machine pushes: its entry, its stored bytes, the sha a deletion `agreed` on, and the
/// `base` a history was merged with.
pub type PushedFile = (sync::Entry, Vec<u8>, Option<String>, Option<String>);

impl Db {
    pub async fn connect(url: &str, sealer: Sealer) -> Result<Db, String> {
        let connection = Connection::open(url, SCHEMA).await?;
        set_sync_revisions(&open(url).await?).await.map_err(|e| format!("could not create the tables: {e}"))?;
        one_live_run_per_bot(url).await;
        Ok(Db { sealer, connection, transactions: Arc::default(), sync_space: SyncSpace::new(SyncLimits::default()) })
    }

    /// Keeps synced projects within `limits`.
    pub fn limit_sync(self, limits: SyncLimits) -> Db {
        Db { sync_space: SyncSpace::new(limits), ..self }
    }

    /// Moves the times the sync space was last read `by` into the past, as if that long went by, for a test.
    #[doc(hidden)]
    pub async fn age_sync_reads(&self, by: Duration) {
        let counted = &mut *self.sync_space.counted.lock().await;
        for at in [&mut counted.sum_at, &mut counted.read_at] {
            *at = at.and_then(|at| at.checked_sub(by));
        }
    }

    /// Holds every growing push after its check and before its files are written, until the
    /// answer is dropped, for a test.
    #[doc(hidden)]
    pub async fn pause_sync_writes(&self) -> tokio::sync::OwnedRwLockWriteGuard<()> {
        self.sync_space.writes.clone().write_owned().await
    }

    async fn read_sync_sum(&self) -> Result<i64, String> {
        let row = self.client().await?.query_one("select coalesce(sum(octet_length(data)), 0)::bigint from project_files", &[]).await.map_err(err)?;
        Ok(row.get(0))
    }

    async fn read_db_size(&self) -> Result<i64, String> {
        let row = self.client().await?.query_one("select pg_database_size(current_database())", &[]).await.map_err(err)?;
        Ok(row.get(0))
    }

    /// Reserves `growth` bytes for a push about to write its files, or refuses it with `hub_full`.
    /// What synced projects take is read on the first push, again every `SYNC_READ_EVERY`, and
    /// again before a refusal for the total once `SYNC_FRESH_READ_EVERY` passed since the last
    /// read, so deletions that landed open the hub at once. A failed read refuses nothing for its
    /// own limit, and leaves the other read's limit in force.
    async fn reserve_sync(&self, growth: i64) -> Result<SyncReserved, String> {
        let space = &self.sync_space;
        let mut counted = space.counted.lock().await;
        let now = Instant::now();
        if Counted::due(counted.read_at, SYNC_READ_EVERY, now) {
            counted.read_at = Some(now);
            // Read apart, so a failure of one leaves the other's limit in force.
            match self.read_sync_sum().await {
                Ok(sum) => counted.read_sum(sum, now),
                Err(e) => eprintln!("pinned-server: could not read what synced projects take: {e}"),
            }
            match self.read_db_size().await {
                Ok(db) => counted.db = Some(db),
                Err(e) => eprintln!("pinned-server: could not read the database's size: {e}"),
            }
        }
        if counted.full(&space.limits, growth) && Counted::due(counted.sum_at, SYNC_FRESH_READ_EVERY, now) {
            counted.sum_at = Some(now);
            match self.read_sync_sum().await {
                Ok(sum) => counted.read_sum(sum, now),
                Err(e) => eprintln!("pinned-server: could not read what synced projects take: {e}"),
            }
        }
        if counted.full(&space.limits, growth) {
            return Err(hub_full());
        }
        counted.writing += growth;
        Ok(SyncReserved { space: space.clone(), growth, taken: false })
    }

    /// The census lines of what synced projects take (`sync_limits::census`).
    pub async fn sync_census(&self) -> Vec<String> {
        let read = async {
            let client = self.client().await?;
            let row = client
                .query_one("select coalesce(sum(octet_length(data)), 0)::bigint, pg_database_size(current_database()) from project_files", &[])
                .await
                .map_err(err)?;
            let top: Vec<(Uuid, i64)> = client
                .query("select account, sum(octet_length(data))::bigint from project_files group by account order by 2 desc limit 3", &[])
                .await
                .map_err(err)?
                .iter()
                .map(|r| (r.get(0), r.get(1)))
                .collect();
            Ok::<_, String>((row.get(0), row.get(1), top))
        };
        match read.await {
            Ok((total, db, top)) => crate::sync_limits::census(&self.sync_space.limits, total, db, &top),
            Err(e) => vec![format!("pinned-server: census-sync could not read what synced projects take: {e}")],
        }
    }

    pub(crate) async fn client(&self) -> Result<Arc<Client>, String> {
        self.connection.client().await
    }

    /// A connection of its own, for a transaction held while other statements run on the shared
    /// one (a lock). Dropping it ends the transaction and frees what it held.
    pub async fn own_client(&self) -> Result<Client, String> {
        open(&self.connection.url).await
    }

    /// The connection kept for transactions, opened if closed. Hold the guard for the whole
    /// transaction: `held.as_mut().unwrap().transaction()`.
    pub async fn transaction_client(&self) -> Result<tokio::sync::MutexGuard<'_, Option<Client>>, String> {
        let mut held = self.transactions.lock().await;
        if held.as_ref().map_or(true, Client::is_closed) {
            *held = Some(open(&self.connection.url).await?);
        }
        Ok(held)
    }

    /// Runs `sql` (statements that are safe to run again), for a module that keeps its own tables.
    pub async fn run_schema(&self, sql: &str) -> Result<(), String> {
        self.client().await?.batch_execute(sql).await.map_err(|e| format!("could not create the tables: {e}"))
    }

    /// The new account, or None when the email is taken.
    pub async fn create_account(&self, email: &str, password_hash: &str) -> Result<Option<AccountView>, String> {
        let id = Uuid::new_v4();
        let inserted = self
            .client().await?
            .execute("insert into accounts (id, email, password_hash) values ($1, $2, $3) on conflict (email) do nothing", &[&id, &email, &password_hash])
            .await
            .map_err(err)?;
        Ok((inserted == 1).then(|| AccountView { id: id.to_string(), email: email.to_owned() }))
    }

    pub async fn account_by_email(&self, email: &str) -> Result<Option<(AccountView, String)>, String> {
        // A team has no password and never signs in: its email reads as unknown.
        let row = self.client().await?.query_opt("select id, password_hash from accounts where email = $1 and kind = 'person'", &[&email]).await.map_err(err)?;
        Ok(row.map(|r| (AccountView { id: r.get::<_, Uuid>(0).to_string(), email: email.to_owned() }, r.get(1))))
    }

    /// Whether any person has signed up. A team is no one's sign up: `--signup first` looks at people.
    pub async fn has_accounts(&self) -> Result<bool, String> {
        let row = self.client().await?.query_one("select exists (select 1 from accounts where kind = 'person')", &[]).await.map_err(err)?;
        Ok(row.get(0))
    }

    /// The people on the hub, which `--max-accounts` caps. A team is made by a person and is no account of its own.
    pub async fn account_count(&self) -> Result<i64, String> {
        let row = self.client().await?.query_one("select count(*) from accounts where kind = 'person'", &[]).await.map_err(err)?;
        Ok(row.get(0))
    }

    /// A person's email and password hash; None for a team, which has no password to check.
    pub async fn account(&self, account: Uuid) -> Result<Option<(AccountView, String)>, String> {
        let row = self.client().await?.query_opt("select email, password_hash from accounts where id = $1 and kind = 'person'", &[&account]).await.map_err(err)?;
        Ok(row.map(|r| (AccountView { id: account.to_string(), email: r.get(0) }, r.get(1))))
    }

    pub async fn set_password(&self, account: Uuid, password_hash: &str) -> Result<(), String> {
        self.client().await?.execute("update accounts set password_hash = $2 where id = $1 and kind = 'person'", &[&account, &password_hash]).await.map_err(err).map(drop)
    }

    pub async fn sync_list(&self, account: Uuid, project: &str) -> Result<Vec<sync::Entry>, String> {
        let rows = self
            .client().await?
            .query("select path, sha, modified, octet_length(data), executable from project_files where account = $1 and project = $2", &[&account, &project])
            .await
            .map_err(err)?;
        Ok(rows
            .iter()
            .map(|r| sync::Entry { path: r.get(0), sha: r.get(1), modified: r.get::<_, i64>(2) as u64, size: r.get::<_, i32>(3) as u64, executable: Some(r.get(4)) })
            .collect())
    }

    /// The project's head: the revision its last write took, 0 before any.
    pub async fn sync_head(&self, account: Uuid, project: &str) -> Result<u64, String> {
        let row = self
            .client().await?
            .query_one("select coalesce((select rev from sync_revs where account = $1 and project = $2), 0)", &[&account, &project])
            .await
            .map_err(err)?;
        Ok(row.get::<_, i64>(0) as u64)
    }

    /// The project's files written since revision `since`, or every file, `full`, when it names
    /// none or one past the head (a database restored to an older copy).
    ///
    /// A reader that sees head R also sees every row stamped at or below R. The trigger stamps a
    /// row and moves the head in one statement, and holds the head's row to commit (`SYNC_REVISIONS`).
    /// The head is read first, so a row stamped past it may come too; the next read since R
    /// returns it again. A delta can't say a row is gone, so this rests on no row ever being
    /// deleted: a deletion is a row with an empty sha. A change that deletes rows must make the
    /// next read full.
    pub async fn sync_changes(&self, account: Uuid, project: &str, since: Option<u64>) -> Result<sync::Changes, String> {
        let head = self.sync_head(account, project).await?;
        let full = since.is_none_or(|since| since > head);
        let after: i64 = if full { -1 } else { since.unwrap_or_default() as i64 };
        let rows = self
            .client().await?
            .query("select path, sha, modified, octet_length(data), executable from project_files where account = $1 and project = $2 and rev > $3", &[&account, &project, &after])
            .await
            .map_err(err)?;
        let entries = rows
            .iter()
            .map(|r| sync::Entry { path: r.get(0), sha: r.get(1), modified: r.get::<_, i64>(2) as u64, size: r.get::<_, i32>(3) as u64, executable: Some(r.get(4)) })
            .collect();
        Ok(sync::Changes { head, full, entries })
    }

    /// Keeps the files, unless they would take the account past its limit, when one is set, or
    /// every account's synced projects past the hub's total, or the database is past its limit
    /// (`reserve_sync`). A push that does not grow is always kept, even past every limit, so
    /// deleting is a way out. Two pushes at once to one account may pass its limit by a batch,
    /// which is fine for a guard against filling the disk; the total reserves each push's growth.
    ///
    /// A deletion that names the sha its sender `agreed` on is skipped when the hub holds another
    /// sha by then: another machine changed the file after the sender last saw it.
    ///
    /// A file that names the `base` it was merged with, empty for none, is refused with
    /// `sync::STALE_REFUSAL`, the whole push with it, when the hub holds another copy by then.
    pub async fn sync_push(&self, account: Uuid, project: &str, mut files: Vec<PushedFile>) -> Result<(), String> {
        let client = self.client().await?;
        let paths: Vec<&str> = files.iter().map(|(e, _, _, _)| e.path.as_str()).collect();
        let stored: BTreeMap<String, (String, i64)> = client
            .query("select path, sha, octet_length(data)::bigint from project_files where account = $1 and project = $2 and path = any($3)", &[&account, &project, &paths])
            .await
            .map_err(err)?
            .iter()
            .map(|r| (r.get(0), (r.get(1), r.get(2))))
            .collect();
        let held = |path: &str| stored.get(path).map_or("", |(sha, _)| sha.as_str());
        if files.iter().any(|(e, _, _, base)| base.as_ref().is_some_and(|base| base != held(&e.path))) {
            return Err(sync::STALE_REFUSAL.into());
        }
        let kept = |path: &str, agreed: &Option<String>| match (agreed, stored.get(path)) {
            (Some(agreed), Some((sha, _))) => agreed == sha,
            _ => true,
        };
        // The paths this push replaces: a deletion skipped for its stale `agreed` replaces nothing.
        let replacing: BTreeSet<&str> = files.iter().filter(|(e, _, agreed, _)| kept(&e.path, agreed)).map(|(e, _, _, _)| e.path.as_str()).collect();
        let replaced: i64 = stored.iter().filter(|(path, _)| replacing.contains(path.as_str())).map(|(_, (_, size))| size).sum();
        let incoming: i64 = files.iter().map(|(_, data, _, _)| data.len() as i64).sum();
        let growth = incoming - replaced;
        if let Some(limit) = self.sync_space.limits.account.filter(|_| growth > 0) {
            let used: i64 = client
                .query_one("select coalesce(sum(octet_length(data)), 0)::bigint from project_files where account = $1", &[&account])
                .await
                .map_err(err)?
                .get(0);
            if used + growth > limit {
                return Err(format!("{}{} MB; nothing is deleted, the push is refused", sync::LIMIT_REFUSAL, limit >> 20));
            }
        }
        let mut reserved = if growth > 0 { Some(self.reserve_sync(growth).await?) } else { None };
        let _writing = match &reserved {
            Some(_) => Some(self.sync_space.writes.read().await),
            None => None,
        };
        // A file with a base goes first, so another machine's push landing since the check above
        // refuses this push before any of its files is kept.
        files.sort_by_key(|(_, _, _, base)| base.is_none());
        let written = Db::write_pushed(&client, account, project, &files).await;
        if let Some(reserved) = reserved.as_mut() {
            reserved.taken = written.is_ok();
        }
        written
    }

    async fn write_pushed(client: &Client, account: Uuid, project: &str, files: &[PushedFile]) -> Result<(), String> {
        for (entry, data, agreed, base) in files {
            // `known` is false when the sender omitted the mode, so a stored true survives. A null column would be omitted on the way out, and a unix machine would never send the bit.
            let known = entry.executable.is_some();
            let bit = entry.executable.unwrap_or(false);
            let written = client
                .execute(
                    "insert into project_files (account, project, path, sha, modified, data, executable) values ($1, $2, $3, $4, $5, $6, $7) \
                     on conflict (account, project, path) do update set sha = excluded.sha, modified = excluded.modified, data = excluded.data, \
                     executable = case when $8 then excluded.executable else project_files.executable end \
                     where ($9::text is null or project_files.sha = $9) and ($10::text is null or project_files.sha = $10)",
                    &[&account, &project, &entry.path, &entry.sha, &(entry.modified as i64), data, &bit, &known, agreed, base],
                )
                .await
                .map_err(err)?;
            if base.is_some() && written == 0 {
                return Err(sync::STALE_REFUSAL.into());
            }
        }
        Ok(())
    }

    /// Sets the executable bit only while the row still has `sha`. Leaves the bytes and modified time alone.
    pub async fn sync_mark_executable(&self, account: Uuid, project: &str, repairs: &[sync::ModeRepair]) -> Result<(), String> {
        let client = self.client().await?;
        for repair in repairs {
            // A content upsert would store the caller's bytes and mtime, and erase an edit that landed after list.
            client
                .execute(
                    "update project_files set executable = true where account = $1 and project = $2 and path = $3 and sha = $4",
                    &[&account, &project, &repair.path, &repair.sha],
                )
                .await
                .map_err(err)?;
        }
        Ok(())
    }

    pub async fn sync_pull(&self, account: Uuid, project: &str, paths: &[String]) -> Result<Vec<(sync::Entry, Vec<u8>)>, String> {
        let rows = self
            .client().await?
            .query("select path, sha, modified, data, executable from project_files where account = $1 and project = $2 and path = any($3)", &[&account, &project, &paths])
            .await
            .map_err(err)?;
        Ok(rows
            .iter()
            .map(|r| {
                let data: Vec<u8> = r.get(3);
                (sync::Entry { path: r.get(0), sha: r.get(1), modified: r.get::<_, i64>(2) as u64, size: data.len() as u64, executable: Some(r.get(4)) }, data)
            })
            .collect())
    }

    pub async fn share_project(&self, account: Uuid, project: &sync::Project) -> Result<(), String> {
        self.client().await?
            .execute(
                "insert into shared_projects (account, key, name, repo) values ($1, $2, $3, $4) \
                 on conflict (account, key) do update set name = excluded.name, repo = excluded.repo, updated = now()",
                &[&account, &project.key, &project.name, &project.repo],
            )
            .await
            .map_err(err)
            .map(drop)
    }

    pub async fn shared_projects(&self, account: Uuid) -> Result<Vec<sync::Project>, String> {
        let rows = self.client().await?.query("select key, name, repo from shared_projects where account = $1 order by updated desc", &[&account]).await.map_err(err)?;
        Ok(rows.iter().map(|r| sync::Project { key: r.get(0), name: r.get(1), repo: r.get(2) }).collect())
    }

    pub async fn email(&self, account: Uuid) -> Result<Option<String>, String> {
        let row = self.client().await?.query_opt("select email from accounts where id = $1", &[&account]).await.map_err(err)?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn create_login(&self, account: Uuid) -> Result<String, String> {
        let token = Token::new();
        // A team never gets a login.
        let made = self
            .client().await?
            .execute("insert into logins (token_hash, account) select $1, id from accounts where id = $2 and kind = 'person'", &[&token.hash, &account])
            .await
            .map_err(err)?;
        if made != 1 {
            return Err(format!("account {account} cannot sign in"));
        }
        Ok(token.text)
    }

    /// The login `token` opens, marking it used, and locked from now on when `lock`.
    pub async fn login(&self, token: &str, lock: bool) -> Result<Option<Login>, String> {
        let row = self
            .client().await?
            .query_opt(
                "update logins set last_used = now(), locked = locked or $3 where token_hash = $1 \
                 and coalesce(last_used, created_at) > now() - make_interval(days => $2) \
                 and account in (select id from accounts where kind = 'person') returning account, locked",
                &[&hash(token), &LOGIN_IDLE_DAYS, &lock],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| Login { account: r.get(0), locked: r.get(1) }))
    }

    pub async fn logout(&self, token: &str) -> Result<(), String> {
        self.client().await?.execute("delete from logins where token_hash = $1", &[&hash(token)]).await.map_err(err).map(drop)
    }

    pub async fn create_machine(&self, account: Uuid, name: &str, os: &str) -> Result<(MachineView, String), String> {
        let (id, token) = (Uuid::new_v4(), Token::new());
        let row = self
            .client().await?
            .query_one(
                "insert into machines (id, account, name, os, token_hash) values ($1, $2, $3, $4, $5)
                 returning extract(epoch from created_at)::bigint",
                &[&id, &account, &name, &os, &token.hash],
            )
            .await
            .map_err(err)?;
        let view = MachineView { id: id.to_string(), name: name.to_owned(), os: os.to_owned(), online: false, last_seen: row.get(0), upstash_box: None, version: String::new(), update: None, state: None, background: None };
        Ok((view, token.text))
    }

    pub async fn machine_connected(&self, token: &str, os: &str, version: &str) -> Result<Option<MachineRow>, String> {
        let row = self
            .client().await?
            .query_opt(
                "update machines set os = $2, last_seen = now(), version = $3 where token_hash = $1
                 returning id, account, name, exists (select 1 from boxes where boxes.machine = machines.id and boxes.account = machines.account)",
                &[&hash(token), &os, &version],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| MachineRow { id: r.get(0), account: r.get(1), name: r.get(2), dedicated: r.get(3) }))
    }

    /// Authenticates a machine token without mutating `machines` (used by streaming HTTP transfers).
    pub async fn machine_by_token(&self, token: &str) -> Result<Option<MachineAuth>, String> {
        let row = self
            .client().await?
            .query_opt(
                "select m.id, m.account, a.kind = 'team', exists (select 1 from boxes b where b.machine = m.id and b.account = m.account)
                 from machines m
                 join accounts a on a.id = m.account
                 where m.token_hash = $1",
                &[&hash(token)],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| MachineAuth { machine_id: r.get(0), account_id: r.get(1), team: r.get(2), dedicated: r.get(3) }))
    }

    pub async fn machine_seen(&self, account: Uuid, machine: Uuid) -> Result<(), String> {
        self.client().await?.execute("update machines set last_seen = now() where id = $1 and account = $2", &[&machine, &account]).await.map_err(err).map(drop)
    }

    /// The account's machines in the order they joined, all offline: the hub knows which are online.
    pub async fn machines(&self, account: Uuid) -> Result<Vec<MachineView>, String> {
        let rows = self
            .client().await?
            .query(
                "select m.id, m.name, m.os, extract(epoch from coalesce(m.last_seen, m.created_at))::bigint, b.upstash, m.version from machines m
                 left join boxes b on b.machine = m.id and b.account = m.account where m.account = $1 order by m.created_at, m.id",
                &[&account],
            )
            .await
            .map_err(err)?;
        Ok(rows
            .iter()
            .map(|r| MachineView { id: r.get::<_, Uuid>(0).to_string(), name: r.get(1), os: r.get(2), online: false, last_seen: r.get(3), upstash_box: r.get(4), version: r.get(5), update: None, state: None, background: None })
            .collect())
    }

    pub async fn machine_name(&self, account: Uuid, machine: Uuid) -> Result<Option<String>, String> {
        let row = self.client().await?.query_opt("select name from machines where id = $1 and account = $2", &[&machine, &account]).await.map_err(err)?;
        Ok(row.map(|r| r.get(0)))
    }

    pub async fn rename_machine(&self, account: Uuid, machine: Uuid, name: &str) -> Result<bool, String> {
        let n = self.client().await?.execute("update machines set name = $3 where id = $1 and account = $2", &[&machine, &account, &name]).await.map_err(err)?;
        Ok(n == 1)
    }

    /// Deletes the machine. The ends held for it can no longer be delivered, so those still waiting
    /// turn unclaimed in the same statement, and `unclaimed_ends` lists them for their `HELD_FOR`,
    /// as a Captain box's that ended or a machine the user removed.
    pub async fn remove_machine(&self, account: Uuid, machine: Uuid) -> Result<bool, String> {
        let row = self
            .client()
            .await?
            .query_one(
                "with gone as (delete from machines where id = $1 and account = $2 returning id),
                   orphaned as (update held_ends set unclaimed_at = now() where account = $2 and origin_machine = $1 and unclaimed_at is null)
                 select count(*) from gone",
                &[&machine, &account],
            )
            .await
            .map_err(err)?;
        Ok(row.get::<_, i64>(0) == 1)
    }

    /// Keeps the end of task `task` that `from` ran for `origin`'s tab `tab`, unless one is kept for
    /// it already: the first one stays. `unclaimed` keeps it as one `origin` answered it did not
    /// take, and marks one kept already so. Returns whether the row is new, once it is committed.
    pub async fn hold_end(&self, account: Uuid, origin: Uuid, task: &str, tab: &str, from: Uuid, end: &Value, unclaimed: bool) -> Result<bool, String> {
        let row = self
            .client()
            .await?
            .query_one(
                "insert into held_ends (account, origin_machine, task, origin_tab, from_machine, report, unclaimed_at)
                 values ($1, $2, $3, $4, $5, $6, case when $7 then now() end)
                 on conflict (account, origin_machine, task) do update set unclaimed_at = coalesce(held_ends.unclaimed_at, excluded.unclaimed_at)
                 returning xmax = 0",
                &[&account, &origin, &task, &tab, &from, end, &unclaimed],
            )
            .await
            .map_err(err)?;
        Ok(row.get(0))
    }

    /// `origin` answered the held end of `task` and did not take it: it stays, unclaimed, for `HELD_FOR`.
    pub async fn unclaim_held_end(&self, account: Uuid, origin: Uuid, task: &str) -> Result<(), String> {
        self.client()
            .await?
            .execute(
                "update held_ends set unclaimed_at = coalesce(unclaimed_at, now()) where account = $1 and origin_machine = $2 and task = $3",
                &[&account, &origin, &task],
            )
            .await
            .map_err(err)
            .map(drop)
    }

    /// The ends of the account that its machine did not take, younger than `HELD_FOR`, newest first:
    /// at most `HELD_UNCLAIMED_LIST`.
    pub async fn unclaimed_ends(&self, account: Uuid) -> Result<Vec<pinned_core::delegate::UnclaimedEnd>, String> {
        let rows = self
            .client()
            .await?
            .query(
                &format!(
                    "select task, origin_machine, origin_tab, from_machine, report,
                       (extract(epoch from held_at) * 1000)::bigint, (extract(epoch from unclaimed_at) * 1000)::bigint
                     from held_ends where account = $1 and unclaimed_at is not null and held_at > now() - {HELD_FOR}
                     order by unclaimed_at desc, task limit $2"
                ),
                &[&account, &HELD_UNCLAIMED_LIST],
            )
            .await
            .map_err(err)?;
        let mut ends = Vec::new();
        for r in rows {
            let task: String = r.get(0);
            let Ok(end) = serde_json::from_value(r.get(4)) else {
                eprintln!("pinned-server: the unclaimed end of task {task} of account {account} is unreadable; it is left out");
                continue;
            };
            let (origin, from): (Uuid, Uuid) = (r.get(1), r.get(3));
            let (held_at, unclaimed_at): (i64, i64) = (r.get(5), r.get(6));
            ends.push(pinned_core::delegate::UnclaimedEnd {
                task,
                origin_machine: origin.to_string(),
                origin_tab: r.get(2),
                from_machine: from.to_string(),
                end,
                held_at: held_at.max(0) as u64,
                unclaimed_at: unclaimed_at.max(0) as u64,
            });
        }
        Ok(ends)
    }

    /// The ends the account holds for `origin`, or only the one of `task`, younger than `HELD_FOR`.
    pub async fn held_ends(&self, account: Uuid, origin: Uuid, task: Option<&str>) -> Result<Vec<HeldEnd>, String> {
        let rows = self
            .client()
            .await?
            .query(
                &format!(
                    "select task, origin_tab, from_machine, report, (extract(epoch from unclaimed_at) * 1000)::bigint, read_at is not null from held_ends
                     where account = $1 and origin_machine = $2 and ($3::text is null or task = $3) and held_at > now() - {HELD_FOR} order by held_at"
                ),
                &[&account, &origin, &task],
            )
            .await
            .map_err(err)?;
        Ok(rows
            .iter()
            .map(|r| HeldEnd { task: r.get(0), tab: r.get(1), from: r.get(2), end: r.get(3), unclaimed_at: r.get::<_, Option<i64>>(4).map(|ms| ms.max(0) as u64), read: r.get(5) })
            .collect())
    }

    /// One page of the tasks whose ends wait for `origin`, younger than `HELD_FOR`, by `held_at`
    /// and task: up to `HELD_PAGE` after `after`, as the last of the page before gave it. Only the
    /// tasks, not their reports, and none `origin` answered already (unclaimed).
    pub async fn waiting_held_tasks(&self, account: Uuid, origin: Uuid, after: Option<(String, String)>) -> Result<Vec<(String, String)>, String> {
        let (held_at, task) = after.unzip();
        let rows = self
            .client()
            .await?
            .query(
                &format!(
                    "select held_at::text, task from held_ends
                     where account = $1 and origin_machine = $2 and unclaimed_at is null and held_at > now() - {HELD_FOR}
                       and ($3::text is null or (held_at, task) > ($3::text::timestamptz, $4::text))
                     order by held_at, task limit $5"
                ),
                &[&account, &origin, &held_at, &task, &HELD_PAGE],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    /// `origin`'s own status look of `task` was answered from its held end.
    pub async fn read_held_end(&self, account: Uuid, origin: Uuid, task: &str) -> Result<(), String> {
        self.client()
            .await?
            .execute(
                "update held_ends set read_at = coalesce(read_at, now()) where account = $1 and origin_machine = $2 and task = $3",
                &[&account, &origin, &task],
            )
            .await
            .map_err(err)
            .map(drop)
    }

    /// `origin` took the held end of `task`.
    pub async fn drop_held_end(&self, account: Uuid, origin: Uuid, task: &str) -> Result<(), String> {
        self.client()
            .await?
            .execute("delete from held_ends where account = $1 and origin_machine = $2 and task = $3", &[&account, &origin, &task])
            .await
            .map_err(err)
            .map(drop)
    }

    /// Deletes up to `limit` held ends of any account, waiting or unclaimed, whose `held_at` is older
    /// than `HELD_FOR`, and returns how many. Only `held_ends` rows; the rest go on the next run.
    pub async fn expire_all_held_ends(&self, limit: i64) -> Result<u64, String> {
        self.client()
            .await?
            .execute(
                &format!(
                    "delete from held_ends where ctid in (select ctid from held_ends where held_at <= now() - {HELD_FOR} limit $1)
                     and held_at <= now() - {HELD_FOR}"
                ),
                &[&limit],
            )
            .await
            .map_err(err)
    }

    /// Claims the account's one fire of `workflow` for the event `key` for `claimer`: true when
    /// this call stored the claim, false when one is stored already, by this hub or another on the
    /// database. With `retry`, a claim `claimer` stored already answers true: its earlier insert
    /// answered an error, but may have committed.
    pub async fn claim_fire(&self, account: Uuid, workflow: &str, key: &str, claimer: &str, retry: bool) -> Result<bool, String> {
        let client = self.client().await?;
        let stored = client
            .execute(
                "insert into trigger_fires (account, workflow, key, claimer) values ($1, $2, $3, $4) on conflict do nothing",
                &[&account, &workflow, &key, &claimer],
            )
            .await
            .map_err(err)?;
        if stored == 1 || !retry {
            return Ok(stored == 1);
        }
        let mine = client
            .query_opt("select 1 from trigger_fires where account = $1 and workflow = $2 and key = $3 and claimer = $4", &[&account, &workflow, &key, &claimer])
            .await
            .map_err(err)?;
        Ok(mine.is_some())
    }

    /// Drops `claimer`'s claim of the fire `key`, whose run did not start.
    pub async fn release_fire(&self, account: Uuid, workflow: &str, key: &str, claimer: &str) -> Result<(), String> {
        self.client()
            .await?
            .execute("delete from trigger_fires where account = $1 and workflow = $2 and key = $3 and claimer = $4", &[&account, &workflow, &key, &claimer])
            .await
            .map_err(err)?;
        Ok(())
    }

    /// Records that this process is serving, on the database clock.
    pub async fn beat(&self) -> Result<(), String> {
        self.client().await?.execute("insert into hub_beat (one, at) values (true, now()) on conflict (one) do update set at = now()", &[]).await.map_err(err).map(drop)
    }

    /// How long ago `beat` last wrote, or none when this database has no row. A clock step back reads as none waited.
    pub async fn beat_age(&self) -> Result<Option<Duration>, String> {
        let row = self.client().await?.query_opt("select extract(epoch from (now() - at))::bigint from hub_beat", &[]).await.map_err(err)?;
        let Some(row) = row else { return Ok(None) };
        let secs: i64 = row.get(0);
        Ok(Some(Duration::from_secs(secs.max(0) as u64)))
    }

    /// The account's fires claimed within `within`.
    pub async fn recent_fires(&self, account: Uuid, within: Duration) -> Result<Vec<Fire>, String> {
        let secs = within.as_secs_f64();
        let rows = self
            .client().await?
            .query(
                "select workflow, key, extract(epoch from at)::bigint from trigger_fires where account = $1 and at >= now() - make_interval(secs => $2::float8)",
                &[&account, &secs],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|row| Fire { workflow: row.get(0), key: row.get(1), at: row.get(2) }).collect())
    }

    /// Keeps a fire a copy handed back. One stored already stays, including its claimer.
    pub async fn keep_fire(&self, account: Uuid, workflow: &str, key: &str, at: i64) -> Result<(), String> {
        let at = at as f64;
        self.client()
            .await?
            .execute(
                "insert into trigger_fires (account, workflow, key, at, claimer) values ($1, $2, $3, to_timestamp($4), 'copy') on conflict do nothing",
                &[&account, &workflow, &key, &at],
            )
            .await
            .map_err(err)
            .map(drop)
    }

    /// The stamps of versions machines handed back. The version itself stays in the sealed account.
    pub async fn offline_edits(&self, account: Uuid) -> Result<BTreeMap<Item, Recorded>, String> {
        let rows = self.client().await?.query("select item, recorded from offline_edits where account = $1", &[&account]).await.map_err(err)?;
        let mut recorded = BTreeMap::new();
        for row in rows {
            let item = Item::try_from(row.get::<_, String>(0))?;
            let stamp: Recorded = serde_json::from_value(row.get(1)).map_err(|e| format!("account {account} has an unreadable offline edit: {e}"))?;
            recorded.insert(item, stamp);
        }
        Ok(recorded)
    }

    /// Replaces the account's stamps with `recorded`. An empty map deletes them.
    pub async fn keep_offline_edits(&self, account: Uuid, recorded: &BTreeMap<Item, Recorded>) -> Result<(), String> {
        let items: Vec<String> = recorded.keys().map(|item| item.as_str().to_owned()).collect();
        let client = self.client().await?;
        client.execute("delete from offline_edits where account = $1 and not (item = any($2))", &[&account, &items]).await.map_err(err)?;
        for (item, stamp) in recorded {
            let stamp = serde_json::to_value(stamp).map_err(|e| e.to_string())?;
            client
                .execute(
                    "insert into offline_edits (account, item, recorded) values ($1, $2, $3) on conflict (account, item) do update set recorded = excluded.recorded",
                    &[&account, &item.as_str(), &stamp],
                )
                .await
                .map_err(err)?;
        }
        Ok(())
    }

    /// Deletes the claimed fires of any account older than `FIRES_FOR_DAYS`, and returns how many.
    pub async fn expire_trigger_fires(&self) -> Result<u64, String> {
        self.client()
            .await?
            .execute(&format!("delete from trigger_fires where at <= now() - interval '{FIRES_FOR_DAYS} days'"), &[])
            .await
            .map_err(err)
    }

    /// Records one trigger arrival for `(account, workflow, join_node, correlation_key, trigger_node)`
    /// inside a transaction serialized by an advisory lock on that join key. Prunes expired rows for
    /// that key, upserts this arrival with `expires_at = now() + window_secs`, and when every id in
    /// `expected_triggers` is present, atomically claims the join fire key in `trigger_fires`, writes
    /// a durable `completed_joins` row, deletes the consumed `join_arrivals` rows, and returns the
    /// `CompletedJoin` if this call won the claim.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_join_arrival(
        &self,
        account: Uuid,
        workflow: &str,
        join_node: &str,
        correlation_key: &str,
        expected_triggers: &[String],
        trigger_node: &str,
        payload: &Value,
        window_secs: u64,
        claimer: &str,
    ) -> Result<Option<pinned_core::trigger_join::CompletedJoin>, String> {
        if expected_triggers.is_empty() {
            return Ok(None);
        }
        let lock_key = format!("{account}:{workflow}:{join_node}:{correlation_key}");
        let window_secs = window_secs as f64;
        let mut held = self.transaction_client().await?;
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        tx.execute("select pg_advisory_xact_lock(hashtext($1)::bigint)", &[&lock_key]).await.map_err(err)?;
        tx.execute(
            "delete from join_arrivals where account = $1 and workflow = $2 and join_node = $3 and correlation_key = $4 and expires_at <= now()",
            &[&account, &workflow, &join_node, &correlation_key],
        )
        .await
        .map_err(err)?;
        tx.execute(
            "insert into join_arrivals (account, workflow, join_node, correlation_key, trigger_node, payload, at, expires_at)
             values ($1, $2, $3, $4, $5, $6, now(), now() + make_interval(secs => $7::float8))
             on conflict (account, workflow, join_node, correlation_key, trigger_node)
             do update set payload = excluded.payload, at = now(), expires_at = excluded.expires_at",
            &[&account, &workflow, &join_node, &correlation_key, &trigger_node, payload, &window_secs],
        )
        .await
        .map_err(err)?;
        let rows = tx
            .query(
                "select trigger_node, payload from join_arrivals
                 where account = $1 and workflow = $2 and join_node = $3 and correlation_key = $4 and expires_at > now()",
                &[&account, &workflow, &join_node, &correlation_key],
            )
            .await
            .map_err(err)?;
        let mut by_trigger: BTreeMap<String, Value> = BTreeMap::new();
        for row in rows {
            by_trigger.insert(row.get(0), row.get(1));
        }
        let result = if expected_triggers.iter().all(|id| by_trigger.contains_key(id)) {
            let mut arrivals = Vec::with_capacity(expected_triggers.len());
            for id in expected_triggers {
                let value = by_trigger.remove(id).expect("checked above");
                arrivals.push(serde_json::from_value(value).map_err(|e| format!("could not read join arrival: {e}"))?);
            }
            let fire_key = pinned_core::trigger_join::cross_join_fire_key(
                &pinned_core::graph::NodeId(join_node.into()),
                correlation_key,
                &arrivals,
            );
            let inserted = tx
                .execute(
                    "insert into trigger_fires (account, workflow, key, at, claimer) values ($1, $2, $3, now(), $4)
                     on conflict (account, workflow, key) do nothing",
                    &[&account, &workflow, &fire_key, &claimer],
                )
                .await
                .map_err(err)?;
            let completed = if inserted == 1 {
                let item = pinned_core::trigger_join::CompletedJoin {
                    fire_key: fire_key.clone(),
                    join_node: pinned_core::trigger_join::base_join_node(join_node).to_owned(),
                    correlation_key: correlation_key.to_owned(),
                    arrivals,
                };
                let completed_payload = serde_json::to_value(&item).map_err(|e| format!("could not encode completed join: {e}"))?;
                tx.execute(
                    "insert into completed_joins (account, workflow, fire_key, payload, at)
                     values ($1, $2, $3, $4, now())
                     on conflict (account, workflow, fire_key) do nothing",
                    &[&account, &workflow, &fire_key, &completed_payload],
                )
                .await
                .map_err(err)?;
                Some(item)
            } else {
                None
            };
            tx.execute(
                "delete from join_arrivals where account = $1 and workflow = $2 and join_node = $3 and correlation_key = $4",
                &[&account, &workflow, &join_node, &correlation_key],
            )
            .await
            .map_err(err)?;
            completed
        } else {
            None
        };
        tx.commit().await.map_err(err)?;
        Ok(result)
    }

    /// Reads unacknowledged completed cross-source joins for `(account, workflow)`, oldest first.
    pub async fn list_completed_joins(&self, account: Uuid, workflow: &str) -> Result<Vec<pinned_core::trigger_join::CompletedJoin>, String> {
        let rows = self
            .client()
            .await?
            .query(
                "select payload from completed_joins where account = $1 and workflow = $2 order by at asc, fire_key asc",
                &[&account, &workflow],
            )
            .await
            .map_err(err)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let value: Value = row.get(0);
            out.push(serde_json::from_value(value).map_err(|e| format!("could not read completed join: {e}"))?);
        }
        Ok(out)
    }

    /// Acknowledges and deletes one completed cross-source join once it is saved in `pending_starts`.
    pub async fn ack_completed_join(&self, account: Uuid, workflow: &str, fire_key: &str) -> Result<(), String> {
        self.client()
            .await?
            .execute(
                "delete from completed_joins where account = $1 and workflow = $2 and fire_key = $3",
                &[&account, &workflow, &fire_key],
            )
            .await
            .map_err(err)?;
        Ok(())
    }

    /// Deletes all pending join arrivals and unacknowledged completed joins for `(account, workflow)`,
    /// returning the number of pending arrivals removed.
    pub async fn clear_join_arrivals(&self, account: Uuid, workflow: &str) -> Result<u64, String> {
        let client = self.client().await?;
        let removed = client
            .execute("delete from join_arrivals where account = $1 and workflow = $2", &[&account, &workflow])
            .await
            .map_err(err)?;
        client
            .execute("delete from completed_joins where account = $1 and workflow = $2", &[&account, &workflow])
            .await
            .map_err(err)?;
        Ok(removed)
    }

    /// Deletes expired join arrivals and completed joins older than 7 days across every account,
    /// returning the number of expired join arrivals removed.
    pub async fn expire_join_arrivals(&self) -> Result<u64, String> {
        let client = self.client().await?;
        let removed = client.execute("delete from join_arrivals where expires_at <= now()", &[]).await.map_err(err)?;
        let _ = client
            .execute(&format!("delete from completed_joins where at <= now() - interval '{FIRES_FOR_DAYS} days'"), &[])
            .await;
        Ok(removed)
    }

    /// Deletes up to `HELD_EXPIRY_BATCH` of the account's held ends older than `HELD_FOR`, and
    /// returns how many. Bounded, as it runs on every connection of a machine over the hub's one
    /// shared connection; the rest go on the next connection or the hub-wide run.
    pub async fn expire_held_ends(&self, account: Uuid) -> Result<u64, String> {
        self.client()
            .await?
            .execute(
                &format!(
                    "delete from held_ends where ctid in (select ctid from held_ends where account = $1 and held_at <= now() - {HELD_FOR} limit $2)
                     and account = $1 and held_at <= now() - {HELD_FOR}"
                ),
                &[&account, &HELD_EXPIRY_BATCH],
            )
            .await
            .map_err(err)
    }

    /// Gives the machine `id` of the account a fresh token, adding it when it is new. The hub adds a
    /// box's machine itself, under the id its box row holds, so no pairing code is involved.
    pub async fn put_machine(&self, id: Uuid, account: Uuid, name: &str, os: &str) -> Result<String, String> {
        let token = Token::new();
        let row = self
            .client().await?
            .query_opt(
                "insert into machines (id, account, name, os, token_hash) values ($1, $2, $3, $4, $5)
                 on conflict (id) do update set token_hash = excluded.token_hash, name = excluded.name
                 where machines.account = excluded.account returning id",
                &[&id, &account, &name, &os, &token.hash],
            )
            .await
            .map_err(err)?;
        row.map(|_| token.text).ok_or_else(|| format!("machine {id} belongs to another account"))
    }

    /// Writes `row` unless the account has a box for its workflow's subject already: the stored
    /// row, and whether it is the one just written.
    pub async fn reserve_box(&self, row: &BoxRow) -> Result<(BoxRow, bool), String> {
        let client = self.client().await?;
        let (subject, mut spec) = (serde_json::to_value(&row.subject).unwrap(), serde_json::to_value(&row.spec).unwrap());
        if row.work != BoxWork::Run {
            spec["work"] = serde_json::to_value(&row.work).unwrap();
        }
        let (phase, reason) = row.phase.stored();
        let size = serde_json::to_value(row.size).unwrap().as_str().unwrap().to_owned();
        let inserted = client
            .execute(
                "insert into boxes (id, account, machine, connector, subject, spec, size, phase, reason) values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 on conflict (account, connector, subject) do nothing",
                &[&row.id, &row.account, &row.machine, &row.connector, &subject, &spec, &size, &phase, &reason],
            )
            .await
            .map_err(err)?;
        let stored = client
            .query_one(&format!("select {BOX_COLUMNS} from boxes where account = $1 and connector = $2 and subject = $3"), &[&row.account, &row.connector, &subject])
            .await
            .map_err(err)?;
        Ok((readable(box_row(&stored))?, inserted == 1))
    }

    /// `reserve_box` for a box an agent opens, held to `most` of the agents' boxes: how many are
    /// open when that many already are. The agents' boxes are those `AGENT_BOXES_OPEN` counts. The
    /// count and the writes run in one transaction that locks the account's row, so two opens at
    /// once never both pass. A row the subject already has, or gets from an open that wins the
    /// insert, is answered as it is, uncounted.
    pub async fn reserve_agent_box(&self, row: &BoxRow, most: u32, opener: Option<&Opener>, started: u64) -> Result<Result<(BoxRow, bool), u32>, String> {
        let (subject, mut spec) = (serde_json::to_value(&row.subject).unwrap(), serde_json::to_value(&row.spec).unwrap());
        if row.work != BoxWork::Run {
            spec["work"] = serde_json::to_value(&row.work).unwrap();
        }
        let (phase, reason) = row.phase.stored();
        let size = serde_json::to_value(row.size).unwrap().as_str().unwrap().to_owned();
        let started = i64::try_from(started).map_err(|_| format!("box {} started at an impossible time", row.id))?;
        let stored = format!("select {BOX_COLUMNS} from boxes where account = $1 and connector = $2 and subject = $3");
        let mut held = self.transaction_client().await?;
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        // `no key update` serializes the reserves and leaves inserts that reference the account free.
        tx.execute("select 1 from accounts where id = $1 for no key update", &[&row.account]).await.map_err(err)?;
        if let Some(existing) = tx.query_opt(&stored, &[&row.account, &row.connector, &subject]).await.map_err(err)? {
            return Ok(Ok((readable(box_row(&existing))?, false)));
        }
        let open: i64 = tx.query_one(AGENT_BOXES_OPEN, &[&row.account, &pinned_core::agent::INTERACTIVE_CONNECTOR]).await.map_err(err)?.get(0);
        if open >= i64::from(most) {
            return Ok(Err(u32::try_from(open).unwrap_or(u32::MAX)));
        }
        let inserted = tx
            .execute(
                "insert into boxes (id, account, machine, connector, subject, spec, size, phase, reason) values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 on conflict (account, connector, subject) do nothing",
                &[&row.id, &row.account, &row.machine, &row.connector, &subject, &spec, &size, &phase, &reason],
            )
            .await
            .map_err(err)?;
        if let Some(opener) = opener.filter(|_| inserted == 1) {
            tx.execute(
                "insert into agent_boxes (box, account, machine, tab, role, started) values ($1, $2, $3, $4, $5, $6) on conflict (box) do nothing",
                &[&row.id, &row.account, &opener.machine, &opener.tab, &opener.role.name(), &started],
            )
            .await
            .map_err(err)?;
        }
        let written = tx.query_one(&stored, &[&row.account, &row.connector, &subject]).await.map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(Ok((readable(box_row(&written))?, inserted == 1)))
    }

    /// How many boxes the account's agents have open now, as `reserve_agent_box` counts them.
    pub async fn agent_boxes_open(&self, account: Uuid) -> Result<u32, String> {
        let open: i64 = self.client().await?.query_one(AGENT_BOXES_OPEN, &[&account, &pinned_core::agent::INTERACTIVE_CONNECTOR]).await.map_err(err)?.get(0);
        Ok(u32::try_from(open).unwrap_or(u32::MAX))
    }

    pub async fn boxes(&self, account: Uuid) -> Result<Vec<Result<BoxRow, Remains>>, String> {
        let rows = self.client().await?.query(&format!("select {BOX_COLUMNS} from boxes where account = $1 order by created_at"), &[&account]).await.map_err(err)?;
        Ok(rows.iter().map(box_row).collect())
    }

    /// The machines of the account's boxes that have not ended: each is creating, booting or running.
    pub async fn live_boxes(&self, account: Uuid) -> Result<Vec<Uuid>, String> {
        let rows = self.client().await?.query("select machine from boxes where account = $1 and phase in ('creating', 'booting', 'running')", &[&account]).await.map_err(err)?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }

    pub async fn box_of(&self, account: Uuid, machine: Uuid) -> Result<Option<BoxRow>, String> {
        let row = self.client().await?.query_opt(&format!("select {BOX_COLUMNS} from boxes where account = $1 and machine = $2"), &[&account, &machine]).await.map_err(err)?;
        row.as_ref().map(|r| readable(box_row(r))).transpose()
    }

    /// Adds to the row's budget, kept in its spec beside the run. Only a box that still runs takes
    /// it: one that moved to ending since its extend was checked keeps its budget, and reads so.
    /// An id with no row of this account, as another account's, changes nothing.
    pub async fn set_box_budget(&self, account: Uuid, id: &str, budget: f64) -> Result<(), String> {
        let client = self.client().await?;
        let written = client
            .execute(
                "update boxes set spec = spec || jsonb_build_object('budget_usd', $2::float8) where id = $1 and account = $3 and phase in ('creating', 'booting', 'running')",
                &[&id, &budget, &account],
            )
            .await
            .map_err(err)?;
        if written == 0 {
            // The update passed over this account's row only when it no longer runs: it is ending.
            let ending = client.query_opt("select 1 from boxes where id = $1 and account = $2", &[&id, &account]).await.map_err(err)?;
            if ending.is_some() {
                return Err("this box is already ending".into());
            }
        }
        Ok(())
    }

    /// Moves the row from `from` to `to`, and answers false when it was no longer at `from`:
    /// another hub, as during a deploy, moved it first.
    pub async fn set_box_phase(&self, account: Uuid, id: &str, from: &Phase, to: &Phase) -> Result<bool, String> {
        let ((from, _), (to, reason)) = (from.stored(), to.stored());
        let n = self
            .client().await?
            .execute("update boxes set phase = $3, reason = $4 where id = $1 and phase = $2 and account = $5", &[&id, &from, &to, &reason, &account])
            .await
            .map_err(err)?;
        Ok(n == 1)
    }

    /// Records the row's box and moves it on to booting, as `set_box_phase` does.
    pub async fn box_created(&self, account: Uuid, id: &str, upstash: &BoxId) -> Result<bool, String> {
        let (from, _) = Phase::Creating.stored();
        let (to, _) = Phase::Booting.stored();
        let n = self
            .client().await?
            .execute("update boxes set upstash = $3, phase = $4 where id = $1 and phase = $2 and account = $5", &[&id, &from, &upstash.0, &to, &account])
            .await
            .map_err(err)?;
        Ok(n == 1)
    }

    /// The account's row, or what is left of one this hub cannot read. `None` when the account has
    /// no row with this id. The id comes from the account's settings, which its client writes.
    pub async fn box_by_id(&self, account: Uuid, id: &str) -> Result<Option<Result<BoxRow, Remains>>, String> {
        let row = self.client().await?.query_opt(&format!("select {BOX_COLUMNS} from boxes where id = $1 and account = $2"), &[&id, &account]).await.map_err(err)?;
        Ok(row.as_ref().map(box_row))
    }

    /// The id of the account's row for the workflow's subject.
    pub async fn box_for(&self, account: Uuid, connector: &str, subject: &Subject) -> Result<Option<String>, String> {
        let subject = serde_json::to_value(subject).unwrap();
        let row = self
            .client().await?
            .query_opt("select id from boxes where account = $1 and connector = $2 and subject = $3", &[&account, &connector, &subject])
            .await
            .map_err(err)?;
        Ok(row.map(|r| r.get(0)))
    }

    /// The row `subject` has for `connector`, whatever phase it is in.
    pub async fn box_row_for(&self, account: Uuid, connector: &str, subject: &Subject) -> Result<Option<BoxRow>, String> {
        let subject = serde_json::to_value(subject).unwrap();
        let row = self
            .client().await?
            .query_opt(&format!("select {BOX_COLUMNS} from boxes where account = $1 and connector = $2 and subject = $3"), &[&account, &connector, &subject])
            .await
            .map_err(err)?;
        row.as_ref().map(|r| readable(box_row(r))).transpose()
    }

    pub async fn box_exists(&self, id: &str) -> Result<bool, String> {
        let row = self.client().await?.query_one("select exists (select 1 from boxes where id = $1)", &[&id]).await.map_err(err)?;
        Ok(row.get(0))
    }

    /// The agent session that opened the account's box row `id`, and when, while it is not recorded yet.
    pub async fn agent_box(&self, account: Uuid, id: &str) -> Result<Option<(Opener, u64)>, String> {
        let row = self.client().await?.query_opt("select machine, tab, role, started from agent_boxes where box = $1 and account = $2", &[&id, &account]).await.map_err(err)?;
        Ok(row.map(|r| {
            let role = serde_json::from_value(Value::String(r.get(2))).unwrap_or(ActorRole::Session);
            (Opener { machine: r.get(0), tab: r.get(1), role }, u64::try_from(r.get::<_, i64>(3)).unwrap_or(0))
        }))
    }

    /// The `(machine, tab)` of the agent session that opened the box backed by `machine_id`, if any.
    pub async fn agent_box_opener_by_machine(&self, account: Uuid, machine_id: Uuid) -> Result<Option<(Uuid, String)>, String> {
        let row = self
            .client()
            .await?
            .query_opt(
                "select a.machine, a.tab
                 from boxes b
                 join agent_boxes a on a.box = b.id and a.account = b.account
                 where b.account = $1 and b.machine = $2
                 limit 1",
                &[&account, &machine_id],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    /// The account's ideas, newest change first; with `project`, only that project's.
    pub async fn ideas(&self, account: Uuid, project: Option<&str>) -> Result<Vec<Idea>, String> {
        let rows = self
            .client()
            .await?
            .query(
                "select id, title, text, project, status, task, created_by, created_at, updated_at from ideas \
                 where account = $1 and ($2::text is null or project = $2) order by updated_at desc, created_at desc, id",
                &[&account, &project],
            )
            .await
            .map_err(err)?;
        rows.iter().map(idea_of).collect()
    }

    /// Adds an idea made by `by` at unix second `now`.
    pub async fn add_idea(&self, account: Uuid, title: &str, text: &str, project: Option<&str>, status: IdeaStatus, by: &Actor, now: i64) -> Result<Idea, String> {
        let id = Uuid::new_v4();
        let by = serde_json::to_value(by).map_err(|e| e.to_string())?;
        let status = status_name(status);
        let row = self
            .client()
            .await?
            .query_one(
                "insert into ideas (id, account, title, text, project, status, created_by, created_at, updated_at) values ($1, $2, $3, $4, $5, $6, $7, $8, $8) \
                 returning id, title, text, project, status, task, created_by, created_at, updated_at",
                &[&id, &account, &title, &text, &project, &status, &by, &now],
            )
            .await
            .map_err(err)?;
        idea_of(&row)
    }

    /// Changes the account's idea `id`, none when it has no such idea. `status` None keeps the status.
    pub async fn edit_idea(&self, account: Uuid, id: Uuid, title: &str, text: &str, project: Option<&str>, status: Option<IdeaStatus>, now: i64) -> Result<Option<Idea>, String> {
        let status = status.map(status_name);
        let row = self
            .client()
            .await?
            .query_opt(
                "update ideas set title = $3, text = $4, project = $5, status = coalesce($6, status), updated_at = $7 where id = $1 and account = $2 \
                 returning id, title, text, project, status, task, created_by, created_at, updated_at",
                &[&id, &account, &title, &text, &project, &status, &now],
            )
            .await
            .map_err(err)?;
        row.as_ref().map(idea_of).transpose()
    }

    /// Whether the account had idea `id` to delete.
    pub async fn delete_idea(&self, account: Uuid, id: Uuid) -> Result<bool, String> {
        Ok(self.client().await?.execute("delete from ideas where id = $1 and account = $2", &[&id, &account]).await.map_err(err)? > 0)
    }

    pub async fn forget_agent_box(&self, account: Uuid, id: &str) -> Result<(), String> {
        self.client().await?.execute("delete from agent_boxes where box = $1 and account = $2", &[&id, &account]).await.map_err(err).map(drop)
    }

    /// How many rows it deleted: none when the row is gone or is another account's.
    pub async fn delete_box(&self, account: Uuid, id: &str) -> Result<u64, String> {
        self.client().await?.execute("delete from boxes where id = $1 and account = $2", &[&id, &account]).await.map_err(err)
    }

    /// A fresh pairing code for the account and when it expires, in Unix seconds.
    pub async fn create_pair_code(&self, account: Uuid) -> Result<(String, i64), String> {
        self.client().await?.execute("delete from pair_codes where expires_at < now()", &[]).await.map_err(err)?;
        loop {
            let code = pair_code();
            let row = self
                .client().await?
                .query_opt(
                    "insert into pair_codes (code, account, expires_at) values ($1, $2, now() + interval '15 minutes')
                     on conflict do nothing returning extract(epoch from expires_at)::bigint",
                    &[&code, &account],
                )
                .await
                .map_err(err)?;
            if let Some(row) = row {
                return Ok((code, row.get(0)));
            }
        }
    }

    pub async fn create_invite(&self, account: Uuid) -> Result<NewInvite, String> {
        let (id, code) = (Uuid::new_v4(), invite_code());
        self.client()
            .await?
            .execute(
                "insert into invites (id, code_hash, account, hint) values ($1, $2, $3, $4)",
                &[&id, &invite_hash(&code), &account, &code[..4].to_owned()],
            )
            .await
            .map_err(err)?;
        Ok(NewInvite { id: id.to_string(), code, expires_at: NEVER_EXPIRES })
    }

    /// Writes one row of the account's audit trail.
    pub async fn audit(&self, row: &Audit<'_>) -> Result<(), String> {
        self.client()
            .await?
            .execute(
                "insert into agent_actions (id, account, machine, tab, role, action, args, outcome, detail, request_id, task) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
                &[&Uuid::new_v4(), &row.account, &row.machine, &row.tab, &row.role.name(), &row.action, &row.args, &row.outcome.name(), &row.detail, &row.request_id, &row.task],
            )
            .await
            .map_err(err)
            .map(drop)
    }

    /// The account's audit rows, newest first: `limit` of them from unix second `before` and earlier.
    /// A page repeats the rows of its boundary second, which the client drops by id.
    pub async fn audit_rows(&self, account: Uuid, before: Option<i64>, limit: i64) -> Result<Vec<AuditEntry>, String> {
        let rows = self
            .client()
            .await?
            .query(
                "select a.id, extract(epoch from a.at)::bigint, a.machine, coalesce(m.name, ''), a.tab, a.role, a.action, a.args, a.outcome, a.detail, a.request_id, a.task
                 from agent_actions a left join machines m on m.id = a.machine and m.account = a.account
                 where a.account = $1 and ($2::bigint is null or a.at < to_timestamp($2::bigint + 1)) order by a.at desc limit $3",
                &[&account, &before, &limit],
            )
            .await
            .map_err(err)?;
        Ok(rows
            .iter()
            .map(|r| AuditEntry {
                id: r.get::<_, Uuid>(0).to_string(),
                at: r.get(1),
                machine: r.get::<_, Uuid>(2).to_string(),
                machine_name: r.get(3),
                tab: r.get(4),
                role: serde_json::from_value(Value::String(r.get(5))).unwrap_or(ActorRole::Session),
                action: r.get(6),
                args: r.get(7),
                outcome: AuditOutcome::parse(r.get(8)).unwrap_or(AuditOutcome::Failed),
                detail: r.get(9),
                request_id: r.get(10),
                task: r.get(11),
            })
            .collect())
    }

    // ---- Scheduled tasks ----

    /// The account's tasks, soonest first (paused and finished ones last), each with its last run.
    /// A task or run that does not read is skipped and logged by its id, never its text, so one bad
    /// row leaves the others readable.
    pub async fn tasks(&self, account: Uuid) -> Result<Vec<Task>, String> {
        let client = self.client().await?;
        let rows = client.query("select id, task, next_at from tasks where account = $1 order by next_at nulls last, created_at", &[&account]).await.map_err(err)?;
        let runs = client
            .query("select distinct on (task) task, run from task_runs where account = $1 order by task, due_at desc", &[&account])
            .await
            .map_err(err)?;
        let mut last: BTreeMap<String, TaskRun> = BTreeMap::new();
        for row in runs {
            match serde_json::from_value::<TaskRun>(row.get(1)) {
                Ok(run) => drop(last.insert(run.task.clone(), run)),
                Err(_) => eprintln!("pinned-server: account {account}'s task {} has an unreadable last run; it is left out", row.get::<_, Uuid>(0)),
            }
        }
        Ok(rows
            .iter()
            .filter_map(|r| match serde_json::from_value::<Task>(r.get(1)) {
                Ok(task) => Some(Task { next_at: r.get(2), last_run: last.remove(&task.id), ..task }),
                Err(_) => {
                    eprintln!("pinned-server: account {account}'s task {} does not read as a task; it is left out", r.get::<_, Uuid>(0));
                    None
                }
            })
            .collect())
    }

    pub async fn task(&self, account: Uuid, id: Uuid) -> Result<Option<Task>, String> {
        let row = self.client().await?.query_opt("select task, next_at from tasks where account = $1 and id = $2", &[&account, &id]).await.map_err(err)?;
        row.map(|r| stored_task(account, id, r.get(0)).map(|task| Task { next_at: r.get(1), ..task })).transpose()
    }

    /// Stores `task` (id and `next_at` already set) as the account's. False when the id is another account's.
    pub async fn save_task(&self, account: Uuid, task: &Task) -> Result<bool, String> {
        let id = Uuid::parse_str(&task.id).map_err(|_| format!("{} is not a task id", task.id))?;
        let by_agent = matches!(task.created_by, Actor::Agent { .. });
        let stored = Task { next_at: None, last_run: None, ..task.clone() };
        let value = serde_json::to_value(&stored).map_err(|e| e.to_string())?;
        let changed = self
            .client()
            .await?
            .execute(
                "insert into tasks (id, account, task, enabled, next_at, by_agent) values ($1, $2, $3, $4, $5, $6)
                 on conflict (id) do update set task = excluded.task, enabled = excluded.enabled, next_at = excluded.next_at where tasks.account = excluded.account",
                &[&id, &account, &value, &task.enabled, &task.next_at, &by_agent],
            )
            .await
            .map_err(err)?;
        Ok(changed > 0)
    }

    pub async fn delete_task(&self, account: Uuid, id: Uuid) -> Result<bool, String> {
        self.client().await?.execute("delete from tasks where account = $1 and id = $2", &[&account, &id]).await.map(|n| n > 0).map_err(err)
    }

    /// Stores `task`, which an agent creates, unless the tasks agents created (`by_agent`) of the
    /// account already number `cap`: then answers their titles and stores nothing. The count and
    /// the insert run in one transaction that locks the account's row, so two saves at once never
    /// both pass.
    pub async fn add_agent_task(&self, account: Uuid, task: &Task, cap: usize) -> Result<Result<(), Vec<String>>, String> {
        let id = Uuid::parse_str(&task.id).map_err(|_| format!("{} is not a task id", task.id))?;
        let stored = Task { next_at: None, last_run: None, ..task.clone() };
        let value = serde_json::to_value(&stored).map_err(|e| e.to_string())?;
        let mut held = self.transactions.lock().await;
        if held.as_ref().map_or(true, Client::is_closed) {
            *held = Some(open(&self.connection.url).await?);
        }
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        tx.execute("select 1 from accounts where id = $1 for update", &[&account]).await.map_err(err)?;
        let agents = tx.query("select coalesce(task->>'title', '') from tasks where account = $1 and by_agent order by created_at", &[&account]).await.map_err(err)?;
        if agents.len() >= cap {
            return Ok(Err(agents.iter().map(|r| r.get(0)).collect()));
        }
        tx.execute("insert into tasks (id, account, task, enabled, next_at, by_agent) values ($1, $2, $3, $4, $5, true)", &[&id, &account, &value, &task.enabled, &task.next_at])
            .await
            .map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(Ok(()))
    }

    /// The task's runs, newest first.
    pub async fn task_runs(&self, account: Uuid, id: Uuid, limit: i64) -> Result<Vec<TaskRun>, String> {
        let rows = self.client().await?.query("select run, due_at from task_runs where account = $1 and task = $2 order by due_at desc limit $3", &[&account, &id, &limit]).await.map_err(err)?;
        Ok(rows
            .iter()
            .filter_map(|r| {
                let run = serde_json::from_value(r.get(0)).ok();
                if run.is_none() {
                    eprintln!("pinned-server: account {account}'s task {id} has an unreadable run due at {}; it is left out", r.get::<_, i64>(1));
                }
                run
            })
            .collect())
    }

    /// The enabled tasks of every account whose action is a workflow and whose `next_at` is at or
    /// before `now`, soonest first, at most `limit`: each with its account and its stored `next_at`.
    /// A task that does not read is skipped and logged by its ids. Prompt and paused tasks are never read.
    pub async fn due_workflow_tasks(&self, now: i64, limit: i64) -> Result<Vec<(Uuid, Task, i64)>, String> {
        let rows = self
            .client()
            .await?
            .query(
                "select id, account, task, next_at from tasks where enabled and next_at is not null and next_at <= $1
                 and task->'action'->>'kind' = 'workflow' order by next_at limit $2",
                &[&now, &limit],
            )
            .await
            .map_err(err)?;
        Ok(rows.into_iter().filter_map(|r| stored_task(r.get(1), r.get(0), r.get(2)).ok().map(|task| (r.get(1), task, r.get(3)))).collect())
    }

    /// Claims the occurrence `run` (its task, at its `due_at`) for this hub, in one transaction: it
    /// inserts the occurrence's row and moves the task's `next_at` from `due_at` to `next_at`. False
    /// when the row was there already (another pass or another hub claimed it), or the task no longer
    /// waits on that `due_at` (edited or paused meanwhile); then nothing changed. A task deleted
    /// meanwhile fails the insert on its foreign key, and nothing changes either.
    pub async fn claim_task_run(&self, account: Uuid, run: &TaskRun, next_at: Option<i64>) -> Result<bool, String> {
        let (task, state, value) = run_row(run)?;
        let mut held = self.transaction_client().await?;
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        let inserted = tx
            .execute("insert into task_runs (task, account, due_at, state, run) values ($1, $2, $3, $4, $5) on conflict do nothing", &[&task, &account, &run.due_at, &state, &value])
            .await
            .map_err(err)?;
        if inserted == 0 {
            return Ok(false);
        }
        let moved = tx
            .execute("update tasks set next_at = $4 where id = $1 and account = $2 and enabled and next_at = $3", &[&task, &account, &run.due_at, &next_at])
            .await
            .map_err(err)?;
        if moved == 0 {
            return Ok(false);
        }
        tx.commit().await.map_err(err)?;
        Ok(true)
    }

    /// Writes `run`, an occurrence's final run, over the row its claim inserted.
    pub async fn record_task_run(&self, account: Uuid, run: &TaskRun) -> Result<(), String> {
        let (task, state, value) = run_row(run)?;
        self.client()
            .await?
            .execute("update task_runs set state = $4, run = $5 where account = $1 and task = $2 and due_at = $3", &[&account, &task, &run.due_at, &state, &value])
            .await
            .map_err(err)
            .map(drop)
    }

    pub async fn shares_telemetry(&self, account: Uuid) -> Result<bool, String> {
        let row = self.client().await?.query_opt("select telemetry from accounts where id = $1", &[&account]).await.map_err(err)?;
        Ok(row.is_some_and(|r| r.get(0)))
    }

    pub async fn set_shares_telemetry(&self, account: Uuid, on: bool) -> Result<(), String> {
        self.client().await?.execute("update accounts set telemetry = $2 where id = $1", &[&account, &on]).await.map_err(err).map(drop)
    }

    pub async fn release_protection(&self, account: Uuid) -> Result<bool, String> {
        let row = self.client().await?.query_opt("select release_protection from accounts where id = $1", &[&account]).await.map_err(err)?;
        Ok(row.is_some_and(|r| r.get(0)))
    }

    /// Sets the switch and writes its audit row `row` in one transaction, so a change never happens
    /// without its row, nor a row without its change.
    pub async fn set_release_protection(&self, account: Uuid, on: bool, row: &Audit<'_>) -> Result<(), String> {
        let mut held = self.transactions.lock().await;
        if held.as_ref().map_or(true, Client::is_closed) {
            *held = Some(open(&self.connection.url).await?);
        }
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        tx.execute("update accounts set release_protection = $2 where id = $1", &[&account, &on]).await.map_err(err)?;
        tx.execute(
            "insert into agent_actions (id, account, machine, tab, role, action, args, outcome, detail, request_id, task) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            &[&Uuid::new_v4(), &row.account, &row.machine, &row.tab, &row.role.name(), &row.action, &row.args, &row.outcome.name(), &row.detail, &row.request_id, &row.task],
        )
        .await
        .map_err(err)?;
        tx.commit().await.map_err(err)
    }

    /// What the first `action` with `request_id` from the session in `tab` on `machine` came to, and when.
    pub async fn audited(&self, account: Uuid, machine: Uuid, tab: &str, action: &str, request_id: &str) -> Result<Option<(AuditOutcome, i64)>, String> {
        let row = self
            .client()
            .await?
            .query_opt(
                "select outcome, extract(epoch from at)::bigint from agent_actions where account = $1 and machine = $2 and tab = $3 and action = $4 and request_id = $5 order by at limit 1",
                &[&account, &machine, &tab, &action, &request_id],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| (AuditOutcome::parse(r.get(0)).unwrap_or(AuditOutcome::Failed), r.get(1))))
    }

    /// Holds a confirm act for the user and answers its id, or, with false, the id of the one the same
    /// session already asked for with the same action and `request_id`.
    pub async fn hold_confirmation(&self, account: Uuid, machine: Uuid, session: Option<&str>, asked: &Confirmation) -> Result<(Uuid, bool), String> {
        let client = self.client().await?;
        let id = Uuid::new_v4();
        let request_id = asked.request_id.as_deref();
        let inserted = client
            .query_opt(
                "insert into agent_confirmations (id, account, machine, tab, session, role, title, action, args, request_id, target, about, reason) values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
                 on conflict (account, machine, tab, action, request_id) do nothing returning id",
                &[&id, &account, &machine, &asked.tab, &session, &asked.role.name(), &asked.title, &asked.action, &asked.args, &request_id, &asked.target, &Some(asked.about.as_str()).filter(|about| !about.is_empty()), &asked.reason],
            )
            .await
            .map_err(err)?;
        if inserted.is_some() {
            return Ok((id, true));
        }
        let row = client
            .query_one(
                "select id from agent_confirmations where account = $1 and machine = $2 and tab = $3 and action = $4 and request_id = $5",
                &[&account, &machine, &asked.tab, &asked.action, &request_id],
            )
            .await
            .map_err(err)?;
        Ok((row.get(0), false))
    }

    /// The id of the confirmation the session in `tab` on `machine` asked with `action` and `request_id`, if it asked one.
    pub async fn asked_confirmation(&self, account: Uuid, machine: Uuid, tab: &str, action: &str, request_id: &str) -> Result<Option<Uuid>, String> {
        let row = self
            .client()
            .await?
            .query_opt("select id from agent_confirmations where account = $1 and machine = $2 and tab = $3 and action = $4 and request_id = $5", &[&account, &machine, &tab, &action, &request_id])
            .await
            .map_err(err)?;
        Ok(row.map(|r| r.get(0)))
    }

    /// The account's confirmation `id`.
    pub async fn confirmation(&self, account: Uuid, id: Uuid) -> Result<Option<Held>, String> {
        let query = format!("select {CONFIRMATION_COLUMNS} from agent_confirmations c left join machines m on m.id = c.machine and m.account = c.account where c.account = $1 and c.id = $2");
        Ok(self.client().await?.query_opt(&query, &[&account, &id]).await.map_err(err)?.as_ref().map(held))
    }

    /// The account's confirmations that wait, oldest first, then its last 20 decided, newest first.
    pub async fn confirmations(&self, account: Uuid) -> Result<Vec<Confirmation>, String> {
        let query = format!(
            "(select {CONFIRMATION_COLUMNS} from agent_confirmations c left join machines m on m.id = c.machine and m.account = c.account
               where c.account = $1 and c.decided_at is null order by c.created_at)
             union all
             (select {CONFIRMATION_COLUMNS} from agent_confirmations c left join machines m on m.id = c.machine and m.account = c.account
               where c.account = $1 and c.decided_at is not null order by c.decided_at desc limit 20)"
        );
        Ok(self.client().await?.query(&query, &[&account]).await.map_err(err)?.iter().map(|r| held(r).confirmation).collect())
    }

    /// How many of the account's extend_box confirmations wait, each adding an amount above zero to
    /// a box that has not ended, read without listing them. It never counts more than the turn's
    /// count does: an ask that names its box other than as the box's id reads is left to that one.
    pub async fn waiting_extends(&self, account: Uuid) -> Result<i64, String> {
        let query = "select count(*) from agent_confirmations where account = $1 and decided_at is null and action = 'extend_box'
                       and case when jsonb_typeof(args->'extra_usd') = 'number' then (args->>'extra_usd')::float8 > 0 else false end
                       and exists (select 1 from boxes where boxes.account = $1 and boxes.machine::text = lower(agent_confirmations.args->>'machine')
                                   and boxes.phase in ('creating', 'booting', 'running'))";
        Ok(self.client().await?.query_one(query, &[&account]).await.map_err(err)?.get(0))
    }

    /// Closes the account's extend_box asks still waiting for the box on `machine`, which ended. An
    /// ask names its box as its args hold it, in any spelling `Uuid::parse_str` reads, so the asks
    /// are matched by the id they parse to, as the turn count in `surface` matches them. Each reads
    /// denied with `EXTEND_BOX_ENDED`, an outcome the sweep of interrupted decisions leaves as it is.
    /// It runs after the box's move to ending is committed, so an ask stored meanwhile is either
    /// closed here or finds the box ending once stored, and closes itself. Answers the asks it closed.
    pub async fn close_extends(&self, account: Uuid, machine: Uuid) -> Result<Vec<Uuid>, String> {
        let client = self.client().await?;
        let waiting = client
            .query("select id, args->>'machine' from agent_confirmations where account = $1 and action = 'extend_box' and decided_at is null", &[&account])
            .await
            .map_err(err)?;
        let ids: Vec<Uuid> = waiting
            .iter()
            .filter(|row| row.get::<_, Option<String>>(1).and_then(|named| Uuid::parse_str(&named).ok()) == Some(machine))
            .map(|row| row.get(0))
            .collect();
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let rows = client
            .query(
                "update agent_confirmations set decided_at = now(), approved = false, outcome = $3, result = 'null'::jsonb
                 where account = $1 and id = any($2) and decided_at is null returning id",
                &[&account, &ids, &EXTEND_BOX_ENDED],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|row| row.get(0)).collect())
    }

    /// Decides the account's waiting confirmation `id`, once: None when it is unknown, another
    /// account's, or decided already.
    pub async fn decide_confirmation(&self, account: Uuid, id: Uuid, approved: bool) -> Result<Option<Held>, String> {
        let client = self.client().await?;
        let taken = client
            .execute("update agent_confirmations set decided_at = now(), approved = $3 where account = $1 and id = $2 and decided_at is null", &[&account, &id, &approved])
            .await
            .map_err(err)?;
        if taken == 0 {
            return Ok(None);
        }
        self.confirmation(account, id).await
    }

    /// Gives every confirmation decided more than `running` ago and still without an outcome one: a
    /// hub that stopped between the decision and its outcome left it. A denial ran nothing; an
    /// approval may have run, so it reads as failed with `approved_outcome`. Answers each with its account.
    pub async fn finish_interrupted(&self, approved_outcome: &str, running: Duration) -> Result<Vec<(Uuid, Held)>, String> {
        let rows = self
            .client().await?
            .query(
                "update agent_confirmations set outcome = case when approved then $1 else 'denied' end, result = 'null'::jsonb \
                 where decided_at < now() - make_interval(secs => $2) and outcome is null returning account, id",
                &[&approved_outcome, &running.as_secs_f64()],
            )
            .await
            .map_err(err)?;
        let mut finished = vec![];
        for row in &rows {
            let account: Uuid = row.get(0);
            finished.extend(self.confirmation(account, row.get(1)).await?.map(|held| (account, held)));
        }
        Ok(finished)
    }

    /// Puts a decided confirmation back to waiting, as a credential action whose run failed, so the
    /// user can type another key.
    pub async fn reopen_confirmation(&self, account: Uuid, id: Uuid) -> Result<(), String> {
        self.client()
            .await?
            .execute("update agent_confirmations set decided_at = null, approved = null, outcome = null, result = null where id = $1 and account = $2", &[&id, &account])
            .await
            .map_err(err)
            .map(drop)
    }

    pub async fn finish_confirmation(&self, account: Uuid, id: Uuid, outcome: &str, result: &Value) -> Result<(), String> {
        self.client().await?.execute("update agent_confirmations set outcome = $2, result = $3 where id = $1 and account = $4", &[&id, &outcome, result, &account]).await.map_err(err).map(drop)
    }

    /// The account's confirmations decided in the last week whose session on `machine` has no notice yet.
    pub async fn unnotified(&self, account: Uuid, machine: Uuid) -> Result<Vec<Held>, String> {
        let query = format!(
            "select {CONFIRMATION_COLUMNS} from agent_confirmations c left join machines m on m.id = c.machine and m.account = c.account
             where c.account = $1 and c.machine = $2 and c.decided_at > now() - interval '7 days' and c.outcome is not null and not c.notified order by c.decided_at"
        );
        Ok(self.client().await?.query(&query, &[&account, &machine]).await.map_err(err)?.iter().map(held).collect())
    }

    pub async fn notified(&self, account: Uuid, id: Uuid) -> Result<(), String> {
        self.client().await?.execute("update agent_confirmations set notified = true where id = $1 and account = $2", &[&id, &account]).await.map_err(err).map(drop)
    }

    /// Puts `ask.card` up in its scope, or replaces the open card of the same id there. A replace
    /// keeps each answer whose question and option labels, in order, read the same, and drops the
    /// rest, and moves the card's version on when the card reads otherwise. The account's row is
    /// locked while it counts, so two asks never both pass a cap.
    /// `taken` says whether the session that asked a stored card is another one that still runs.
    pub async fn put_ask(&self, account: Uuid, ask: &NewAsk<'_>, taken: impl Fn(&AskedBy) -> bool) -> Result<Put, String> {
        let card = serde_json::to_value(ask.card).map_err(|e| e.to_string())?;
        let role = role_text(ask.role);
        let mut held = self.transaction_client().await?;
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        tx.execute("select 1 from accounts where id = $1 for update", &[&account]).await.map_err(err)?;
        let stored = tx.query_opt("select id, machine, tab, session, closed_at is not null from asks where account = $1 and scope = $2 and key = $3", &[&account, &ask.scope, &ask.card.id]).await.map_err(err)?;
        let before: Option<(Uuid, String)> = stored.as_ref().map(|row| (row.get(1), row.get(2)));
        let id = match stored {
            Some(row) if row.get::<_, bool>(4) => return Ok(Put::Closed),
            Some(row) if taken(&AskedBy { machine: row.get(1), tab: row.get(2), session: row.get(3) }) => return Ok(Put::Taken),
            Some(row) => {
                let id: Uuid = row.get(0);
                tx.execute(
                    "update asks set card = $2, version = version + (card <> $2)::int, machine = $3, tab = $4, session = $5, role = $6, updated_at = now() where id = $1",
                    &[&id, &card, &ask.machine, &ask.tab, &ask.session, &role],
                )
                    .await
                    .map_err(err)?;
                id
            }
            None => {
                let open = tx.query_one("select count(*) filter (where scope = $2), count(*) from asks where account = $1 and closed_at is null", &[&account, &ask.scope]).await.map_err(err)?;
                if open.get::<_, i64>(0) >= crate::asks::OPEN_PER_SCOPE {
                    return Ok(Put::ScopeFull);
                }
                if open.get::<_, i64>(1) >= crate::asks::OPEN_PER_ACCOUNT {
                    return Ok(Put::AccountFull);
                }
                let id = Uuid::new_v4();
                tx.execute(
                    "insert into asks (id, account, scope, key, machine, tab, session, role, card) values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
                    &[&id, &account, &ask.scope, &ask.card.id, &ask.machine, &ask.tab, &ask.session, &role, &card],
                )
                .await
                .map_err(err)?;
                id
            }
        };
        let answered = tx.query("select distinct on (question) question, q, opts from ask_answers where ask = $1 and not dropped order by question, rev desc", &[&id]).await.map_err(err)?;
        let (mut kept, mut dropped) = (vec![], vec![]);
        for row in answered {
            let (question, q, opts): (String, String, Value) = (row.get(0), row.get(1), row.get(2));
            match ask.card.qs.iter().any(|asked| asked.id == question && asked.q == q && labels(asked) == opts) {
                true => kept.push(question),
                false => dropped.push(question),
            }
        }
        let revs = match dropped.is_empty() {
            true => vec![],
            false => tx.query("update ask_answers set dropped = true where ask = $1 and question = any($2) and not dropped returning question, rev", &[&id, &dropped]).await.map_err(err)?,
        };
        tx.commit().await.map_err(err)?;
        let in_card = |question: &String| ask.card.qs.iter().position(|asked| &asked.id == question).unwrap_or(usize::MAX);
        kept.sort_by_key(in_card);
        dropped.sort_by_key(in_card);
        let recall = before.filter(|_| !revs.is_empty()).map(|(machine, tab)| Recall { machine, tab, dropped: revs.iter().map(|r| (r.get(0), r.get(1))).collect() });
        Ok(Put::Stored { id, kept, dropped, recall })
    }

    /// The account's cards, or those of one scope: the open ones oldest first, then the closed
    /// ones newest first, each with the latest answer to each of its questions.
    pub async fn asks(&self, account: Uuid, scope: Option<&str>) -> Result<Vec<AskView>, String> {
        let client = self.client().await?;
        let rows = client
            .query(
                "select a.id, a.scope, a.card, a.note, a.machine, coalesce(m.name, ''), a.tab, a.role, extract(epoch from a.created_at)::bigint,
                        extract(epoch from a.closed_at)::bigint, a.closed_by, a.version
                   from asks a left join machines m on m.id = a.machine and m.account = a.account
                  where a.account = $1 and ($2::text is null or a.scope = $2) order by a.closed_at desc nulls first, a.created_at",
                &[&account, &scope],
            )
            .await
            .map_err(err)?;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.get(0)).collect();
        let answers = client
            .query(
                "select distinct on (ask, question) ask, question, choice, rev, answered_by is null, extract(epoch from at)::bigint, queued_at is not null
                   from ask_answers where ask = any($1) and not dropped order by ask, question, rev desc",
                &[&ids],
            )
            .await
            .map_err(err)?;
        let mut views = vec![];
        for r in rows {
            let id: Uuid = r.get(0);
            let (card, role) = match (serde_json::from_value::<AskCard>(r.get(2)), serde_json::from_value::<ActorRole>(Value::String(r.get(7)))) {
                (Ok(card), Ok(role)) => (card, role),
                _ => {
                    eprintln!("pinned-server: account {account}'s card {id} does not read; it is left out");
                    continue;
                }
            };
            let scope: String = r.get(1);
            let mut answers: Vec<AskAnswer> = answers
                .iter()
                .filter(|a| a.get::<_, Uuid>(0) == id)
                .map(|a| AskAnswer {
                    question: a.get(1),
                    choice: a.get::<_, Option<i16>>(2).and_then(|choice| u8::try_from(choice).ok()),
                    rev: u32::try_from(a.get::<_, i32>(3)).unwrap_or(0),
                    by: match a.get::<_, bool>(4) {
                        true => "a former member".into(),
                        false => "you".into(),
                    },
                    at: a.get(5),
                    queued: a.get(6),
                })
                .collect();
            answers.sort_by_key(|a| card.qs.iter().position(|asked| asked.id == a.question));
            let state = match r.get::<_, Option<i64>>(9) {
                None => AskState::Open,
                Some(at) => AskState::Closed { at, how: if r.get::<_, Option<String>>(10).as_deref() == Some("withdrawn") { CloseHow::Withdrawn } else { CloseHow::Done } },
            };
            let project = scope.strip_prefix("captain:").filter(|rest| !rest.contains(':')).map(str::to_owned);
            let asker = Asker::Session { machine: r.get::<_, Uuid>(4).to_string(), machine_name: r.get(5), tab: r.get(6), role, project };
            let version = u32::try_from(r.get::<_, i32>(11)).unwrap_or(0);
            views.push(AskView { id: id.to_string(), scope, card, version, answers, note: r.get(3), asker, created_at: r.get(8), state });
        }
        Ok(views)
    }

    /// Writes the user's `reply` to the account's card `id`: a new rev of a question's answer, or
    /// a new note. Refused, with the refusal, for a card withdrawn or closed over a day ago, and
    /// for one whose version is no longer `read`, the one the user answered; with no `read`, the
    /// card as it reads now is answered.
    pub async fn answer_ask(&self, account: Uuid, id: Uuid, by: Uuid, reply: &AskReply, read: Option<u32>) -> Result<Result<(), &'static str>, String> {
        let mut held = self.transaction_client().await?;
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        let row = tx
            .query_opt(
                "select card, closed_at is not null and (closed_by = 'withdrawn' or closed_at < now() - interval '24 hours'), version from asks where account = $1 and id = $2 for update",
                &[&account, &id],
            )
            .await
            .map_err(err)?;
        let Some(row) = row else { return Ok(Err(crate::asks::NO_CARD)) };
        if row.get::<_, bool>(1) {
            return Ok(Err("this card is closed; its answers no longer change"));
        }
        if read.is_some_and(|read| i64::from(read) != i64::from(row.get::<_, i32>(2))) {
            return Ok(Err(crate::asks::CHANGED));
        }
        match reply {
            AskReply::Choice { question, option } => {
                let card: AskCard = serde_json::from_value(row.get(0)).map_err(|e| e.to_string())?;
                let Some(asked) = card.qs.iter().find(|asked| &asked.id == question) else { return Ok(Err("this card has no such question")) };
                if option.is_some_and(|option| usize::from(option) >= asked.opts.len()) {
                    return Ok(Err("this question has no such option"));
                }
                tx.execute(
                    "insert into ask_answers (ask, question, q, opts, choice, rev, answered_by)
                     select $1, $2, $3, $4, $5, coalesce(max(rev), 0) + 1, $6 from ask_answers where ask = $1 and question = $2",
                    &[&id, &asked.id, &asked.q, &labels(asked), &option.map(i16::from), &by],
                )
                .await
                .map_err(err)?;
            }
            AskReply::Note { text } => {
                tx.execute("update asks set note = $2, note_rev = note_rev + 1, note_at = now(), updated_at = now() where id = $1", &[&id, text]).await.map_err(err)?;
            }
        }
        tx.commit().await.map_err(err)?;
        Ok(Ok(()))
    }

    /// The account's cards, of `of`, with an answer or a note their session has not queued. A
    /// dropped answer is no answer: it is never told, and the one after it changed from nothing.
    pub async fn untold_asks(&self, account: Uuid, of: UntoldOf) -> Result<Vec<Untold>, String> {
        let (card, machine) = match of {
            UntoldOf::Card(id) => (Some(id), None),
            UntoldOf::Machine(id) => (None, Some(id)),
        };
        let client = self.client().await?;
        let rows = client
            .query(
                "select a.id, a.machine, a.tab, a.session, a.card, a.note, a.note_rev, a.note_rev > a.note_sent_rev, a.note_at from asks a
                  where a.account = $1 and (a.id = $2 or a.machine = $3)
                    and (a.note_rev > a.note_sent_rev or exists (select 1 from ask_answers x where x.ask = a.id and not x.dropped and x.queued_at is null))
                  order by a.created_at",
                &[&account, &card, &machine],
            )
            .await
            .map_err(err)?;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.get(0)).collect();
        let answers = client
            .query("select ask, question, rev, choice, queued_at is null, at from ask_answers where ask = any($1) and not dropped order by ask, question, rev", &[&ids])
            .await
            .map_err(err)?;
        let mut untold = vec![];
        for r in rows {
            let id: Uuid = r.get(0);
            let Ok(card) = serde_json::from_value::<AskCard>(r.get(4)) else {
                eprintln!("pinned-server: account {account}'s card {id} does not read; its answers are not told");
                continue;
            };
            let mut waiting = vec![];
            let mut before: Option<(String, Option<u8>)> = None;
            for a in answers.iter().filter(|a| a.get::<_, Uuid>(0) == id) {
                let (question, rev, now): (String, i32, Option<u8>) = (a.get(1), a.get(2), a.get::<_, Option<i16>>(3).and_then(|c| u8::try_from(c).ok()));
                let was = before.take().filter(|(asked, _)| asked == &question).and_then(|(_, choice)| choice);
                if a.get::<_, bool>(4) {
                    waiting.push((Some(a.get::<_, std::time::SystemTime>(5)), rev, Save::Answer(UntoldAnswer { question: question.clone(), rev, was, now })));
                }
                before = Some((question, now));
            }
            if r.get::<_, bool>(7) {
                waiting.push((r.get(8), r.get(6), Save::Note { text: r.get(5), rev: r.get(6) }));
            }
            // A note saved before its time was kept goes last.
            waiting.sort_by_key(|(at, rev, _)| (at.is_none(), *at, *rev));
            untold.push(Untold { id, machine: r.get(1), tab: r.get(2), session: r.get(3), card, saves: waiting.into_iter().map(|(.., save)| save).collect() });
        }
        Ok(untold)
    }

    /// The session that asked card `ask` queued rev `rev` of the answer to `question`.
    pub async fn told_answer(&self, ask: Uuid, question: &str, rev: i32) -> Result<(), String> {
        self.client().await?.execute("update ask_answers set queued_at = now() where ask = $1 and question = $2 and rev = $3 and queued_at is null", &[&ask, &question, &rev]).await.map_err(err).map(drop)
    }

    /// The session that asked card `ask` queued rev `rev` of its note.
    pub async fn told_note(&self, ask: Uuid, rev: i32) -> Result<(), String> {
        self.client().await?.execute("update asks set note_sent_rev = greatest(note_sent_rev, $2) where id = $1", &[&ask, &rev]).await.map_err(err).map(drop)
    }

    /// Of the answer revs `revs` of card `ask`, as question and rev, the latest rev of each
    /// question that its session was told.
    pub async fn told_of(&self, ask: Uuid, revs: &[(String, i32)]) -> Result<Vec<(String, i32)>, String> {
        let (questions, revs): (Vec<&str>, Vec<i32>) = revs.iter().map(|(question, rev)| (question.as_str(), *rev)).unzip();
        let rows = self
            .client()
            .await?
            .query(
                "select x.question, max(x.rev) from ask_answers x join unnest($2::text[], $3::int[]) as d(question, rev) on d.question = x.question and d.rev = x.rev
                  where x.ask = $1 and x.queued_at is not null group by x.question order by x.question",
                &[&ask, &questions, &revs],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    /// `machine` dropped untyped the queued rev `rev` of the answer to `question` of the account's
    /// card `ask`, which it asked: unqueued while it is the latest rev. Whether it was.
    pub async fn untold_answer(&self, account: Uuid, machine: Uuid, ask: Uuid, question: &str, rev: i32) -> Result<bool, String> {
        let changed = self
            .client()
            .await?
            .execute(
                "update ask_answers x set queued_at = null from asks a
                  where a.id = x.ask and a.id = $1 and a.account = $2 and a.machine = $3 and x.question = $4 and x.rev = $5
                    and x.queued_at is not null and not x.dropped and x.rev = (select max(rev) from ask_answers where ask = $1 and question = $4)",
                &[&ask, &account, &machine, &question, &rev],
            )
            .await
            .map_err(err)?;
        Ok(changed > 0)
    }

    /// `machine` dropped untyped the queued rev `rev` of the note of the account's card `ask`, which
    /// it asked: unqueued while it is the latest rev. Whether it was.
    pub async fn untold_note(&self, account: Uuid, machine: Uuid, ask: Uuid, rev: i32) -> Result<bool, String> {
        let changed = self
            .client()
            .await?
            .execute("update asks set note_sent_rev = $4 - 1 where id = $1 and account = $2 and machine = $3 and note_rev = $4 and note_sent_rev >= $4", &[&ask, &account, &machine, &rev])
            .await
            .map_err(err)?;
        Ok(changed > 0)
    }

    /// Closes the cards `keys` of the account's `scope` that are open, as `how`. Refused, with the
    /// refusal, when a key names no card of the scope, or a card another live session asked.
    pub async fn close_asks(&self, account: Uuid, scope: &str, keys: &[String], how: CloseHow, taken: impl Fn(&AskedBy) -> bool) -> Result<Result<(), String>, String> {
        let mut held = self.transaction_client().await?;
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        let rows = tx.query("select key, machine, tab, session, closed_at is null from asks where account = $1 and scope = $2 and key = any($3) for update", &[&account, &scope, &keys]).await.map_err(err)?;
        for (n, key) in keys.iter().enumerate() {
            let Some(row) = rows.iter().find(|r| r.get::<_, &str>(0) == key.as_str()) else { return Ok(Err(format!("id {} names no card of this session's scope", n + 1))) };
            if row.get::<_, bool>(4) && taken(&AskedBy { machine: row.get(1), tab: row.get(2), session: row.get(3) }) {
                return Ok(Err(crate::asks::taken_refusal(key)));
            }
        }
        let how = match how {
            CloseHow::Done => "done",
            CloseHow::Withdrawn => "withdrawn",
        };
        tx.execute("update asks set closed_at = now(), closed_by = $4, updated_at = now() where account = $1 and scope = $2 and key = any($3) and closed_at is null", &[&account, &scope, &keys, &how])
            .await
            .map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(Ok(()))
    }

    /// Closes each open card whose every question has had an answer for a day, then deletes the
    /// closed cards older than 30 days and those past each account's 100 newest closed. An open card
    /// never goes. The accounts whose cards changed.
    pub async fn prune_asks(&self) -> Result<BTreeSet<Uuid>, String> {
        let client = self.client().await?;
        let mut changed = BTreeSet::new();
        for sql in [
            "update asks a set closed_at = now(), closed_by = 'done', updated_at = now()
              where a.closed_at is null
                and (select max(x.at) from ask_answers x where x.ask = a.id and not x.dropped) < now() - interval '24 hours'
                and not exists (select 1 from jsonb_array_elements(a.card->'qs') q
                                 where (select x.choice from ask_answers x where x.ask = a.id and x.question = q.value->>'id' and not x.dropped order by x.rev desc limit 1) is null)
              returning a.account",
            "delete from asks where closed_at < now() - interval '30 days' returning account",
            "delete from asks where id in (select id from (select id, row_number() over (partition by account order by closed_at desc) as n from asks where closed_at is not null) newest where n > 100)
              returning account",
        ] {
            changed.extend(client.query(sql, &[]).await.map_err(err)?.iter().map(|r| r.get::<_, Uuid>(0)));
        }
        Ok(changed)
    }

    /// The account's codes nobody has used yet, newest first.
    pub async fn invites(&self, account: Uuid) -> Result<Vec<InviteView>, String> {
        let rows = self
            .client().await?
            .query(
                "select id, hint, extract(epoch from created_at)::bigint from invites
                 where account = $1 and used_at is null order by created_at desc",
                &[&account],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|r| InviteView { id: r.get::<_, Uuid>(0).to_string(), hint: r.get(1), created_at: r.get(2), expires_at: NEVER_EXPIRES }).collect())
    }

    /// False when the account has no unused code `id`.
    pub async fn revoke_invite(&self, account: Uuid, id: Uuid) -> Result<bool, String> {
        let deleted = self.client().await?.execute("delete from invites where id = $1 and account = $2 and used_at is null", &[&id, &account]).await.map_err(err)?;
        Ok(deleted == 1)
    }

    /// Whether an unused code has this hash, so a sign up can tell before it counts against the hub's
    /// window. `create_invited_account` still checks it again as it spends it.
    pub async fn invite_open(&self, code_hash: &[u8]) -> Result<bool, String> {
        let row = self.client().await?.query_one("select exists (select 1 from invites where code_hash = $1 and used_at is null)", &[&code_hash]).await.map_err(err)?;
        Ok(row.get(0))
    }

    /// Makes the account and spends the code in one statement, so two sign ups can't share a code
    /// and a taken email leaves the code unused.
    pub async fn create_invited_account(&self, code_hash: &[u8], email: &str, password_hash: &str) -> Result<Invited, String> {
        let id = Uuid::new_v4();
        let row = self
            .client().await?
            .query_one(
                "with invite as (select id from invites where code_hash = $1 and used_at is null for update),
                 made as (insert into accounts (id, email, password_hash) select $2, $3, $4 from invite on conflict (email) do nothing returning id),
                 spent as (update invites set used_by = made.id, used_at = now() from made, invite where invites.id = invite.id returning invites.id)
                 select exists (select 1 from invite), exists (select 1 from made), exists (select 1 from spent)",
                &[&code_hash, &id, &email, &password_hash],
            )
            .await
            .map_err(err)?;
        Ok(match (row.get(0), row.get(1)) {
            (false, _) => Invited::NoInvite,
            (true, false) => Invited::EmailTaken,
            (true, true) => Invited::Created(AccountView { id: id.to_string(), email: email.to_owned() }),
        })
    }

    /// Spends a pairing code: the account it was made for, or None when it is unknown, used or expired.
    pub async fn take_pair_code(&self, code: &str) -> Result<Option<(Uuid, String)>, String> {
        let row = self
            .client().await?
            .query_opt(
                "with taken as (delete from pair_codes where code = $1 returning account, expires_at)
                 select a.id, a.email from taken join accounts a on a.id = taken.account where taken.expires_at > now() and a.kind = 'person'",
                &[&code],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| (r.get(0), r.get(1))))
    }

    pub async fn connectors(&self, account: Uuid) -> Result<Connectors, String> {
        let row = self.client().await?.query_one("select store, secrets, greatest(store_version, secrets_version) from accounts where id = $1", &[&account]).await.map_err(err)?;
        // A row this hub cannot read, such as a number past f64 that jsonb holds, is an error, not a panic.
        let unreadable = |what: &str, e: tokio_postgres::Error| format!("account {account} has an unreadable {what}: {}", err(e));
        let sealed: Value = row.try_get(1).map_err(|e| unreadable("secrets", e))?;
        let sealed: BTreeMap<String, String> = serde_json::from_value(sealed).map_err(|e| format!("account {account} has unreadable secrets: {e}"))?;
        let secrets = sealed.into_iter().map(|(name, value)| Ok((name, self.sealer.open(&value)?))).collect::<Result<_, String>>()?;
        Ok(Connectors { store: row.try_get(0).map_err(|e| unreadable("store", e))?, secrets, version: row.try_get(2).map_err(|e| unreadable("version", e))? })
    }

    pub async fn accounts_with_connectors(&self) -> Result<Vec<Uuid>, String> {
        let rows = self.client().await?.query("select id from accounts where store <> '{}' or secrets <> '{}'", &[]).await.map_err(err)?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    /// Writes the store, an object as JSON text, with `runs` under `runs`, `jobs` under `jobs` and
    /// `lines` under `lines` (none removes them), unless the row holds this version or a newer one.
    /// True when it was written. The text goes to Postgres as it is; the hub never builds the
    /// document.
    pub async fn save_store(&self, account: Uuid, version: i64, store: Option<&str>, runs: Option<&str>, jobs: Option<&str>, lines: Option<&str>) -> Result<bool, WriteFailure> {
        let store = store.unwrap_or("{}");
        let written = self
            .connection
            .write(
                "update accounts set store = ($3::text::jsonb - 'runs' - 'jobs' - 'lines')
                   || (case when $4::text is null then '{}'::jsonb else jsonb_build_object('runs', $4::text::jsonb) end)
                   || (case when $5::text is null then '{}'::jsonb else jsonb_build_object('jobs', $5::text::jsonb) end)
                   || (case when $6::text is null then '{}'::jsonb else jsonb_build_object('lines', $6::text::jsonb) end),
                   store_version = $2
                 where id = $1 and store_version < $2",
                &[&account, &version, &store, &runs, &jobs, &lines],
            )
            .await?;
        Ok(written == 1)
    }

    /// The versions the row holds of the store and of the connector keys, read within the wait
    /// of a write: the writer asks when a write of its found a newer version there. None when the
    /// account has no row any more.
    pub async fn stored_versions(&self, account: Uuid) -> Result<Option<(i64, i64)>, WriteFailure> {
        let row = self
            .connection
            .bounded(|client| async move { client.query_opt("select store_version, secrets_version from accounts where id = $1", &[&account]).await })
            .await?;
        Ok(row.map(|row| (row.get(0), row.get(1))))
    }

    /// Shortens how long a write waits before it gives its connection up, for a test.
    #[doc(hidden)]
    pub fn shorten_write_wait(&self, wait: Duration) {
        self.connection.write_wait_ms.store(wait.as_millis().max(1) as u64, std::sync::atomic::Ordering::Relaxed);
    }

    /// Stores `record` as the machine's latest word on that task.
    pub async fn save_task_record(&self, account: Uuid, machine: Uuid, record: &TaskRecord) -> Result<(), String> {
        let ended = i64::try_from(record.ended).map_err(|_| format!("task {} ended at an impossible time", record.id))?;
        let value = serde_json::to_value(record).map_err(|e| e.to_string())?;
        self.client()
            .await?
            .execute(
                "insert into delegation_tasks (account, machine, id, ended, record) values ($1, $2, $3, $4, $5)
                 on conflict (account, machine, id) do update set ended = excluded.ended, record = excluded.record",
                &[&account, &machine, &record.id, &ended, &value],
            )
            .await
            .map_err(err)
            .map(drop)
    }

    pub async fn task_record(&self, account: Uuid, machine: Uuid, id: &str) -> Result<Option<TaskRecord>, String> {
        let row = self.client().await?.query_opt("select record from delegation_tasks where account = $1 and machine = $2 and id = $3", &[&account, &machine, &id]).await.map_err(err)?;
        row.map(|r| serde_json::from_value(r.get(0)).map_err(|e| format!("task {id} has an unreadable record: {e}"))).transpose()
    }

    /// The account's task records that ended at `since` (unix ms) or later, and how many stored
    /// rows did not read as one. Those are left out of the records and logged once.
    pub async fn task_records(&self, account: Uuid, since: u64) -> Result<(Vec<TaskRecord>, u32), String> {
        let since = i64::try_from(since).unwrap_or(i64::MAX);
        let rows = self.client().await?.query("select id, record from delegation_tasks where account = $1 and ended >= $2", &[&account, &since]).await.map_err(err)?;
        let (mut records, mut unreadable) = (Vec::with_capacity(rows.len()), vec![]);
        for row in &rows {
            match serde_json::from_value::<TaskRecord>(row.get(1)) {
                Ok(record) => records.push(record),
                Err(e) => unreadable.push((row.get::<_, String>(0), e.to_string())),
            }
        }
        if let Some((id, why)) = unreadable.first() {
            eprintln!("pinned-server: {} of account {account}'s stored task records did not read, so delegation_stats leaves them out (first: {id}: {why})", unreadable.len());
        }
        Ok((records, u32::try_from(unreadable.len()).unwrap_or(u32::MAX)))
    }

    /// The box time the account's delegated tasks that ended at `since` (unix ms) or later were
    /// billed, in milliseconds, and how many of them had any.
    pub async fn box_ms_since(&self, account: Uuid, since: u64) -> Result<(u64, u32), String> {
        let since = i64::try_from(since).unwrap_or(i64::MAX);
        let row = self
            .client()
            .await?
            .query_one(
                "select coalesce(sum((record->'usage'->>'box_ms')::bigint), 0)::bigint, count(*) filter (where record->'usage'->>'box_ms' is not null)::bigint from delegation_tasks where account = $1 and ended >= $2",
                &[&account, &since],
            )
            .await
            .map_err(err)?;
        Ok((u64::try_from(row.get::<_, i64>(0)).unwrap_or(0), u32::try_from(row.get::<_, i64>(1)).unwrap_or(u32::MAX)))
    }

    /// What the account's box rows with an Upstash id say of who opened the box, by that id: the
    /// project's folder and repo, and the agent session that opened it, when one did. Never the
    /// run spec's token.
    pub async fn opened_boxes(&self, account: Uuid) -> Result<Vec<OpenedBox>, String> {
        let rows = self
            .client()
            .await?
            .query(
                "select b.upstash, b.spec->>'folder', b.spec->>'repo', a.role, coalesce(m.name, a.machine::text) \
                 from boxes b left join agent_boxes a on a.box = b.id and a.account = b.account \
                 left join machines m on m.id = a.machine and m.account = b.account \
                 where b.account = $1 and b.upstash is not null",
                &[&account],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|r| OpenedBox { upstash: r.get(0), folder: r.get(1), repo: r.get(2), role: r.get(3), machine: r.get(4) }).collect())
    }

    /// The box time already billed to the other tasks of `machine`, in milliseconds.
    pub async fn billed_box_ms(&self, account: Uuid, machine: Uuid, except: &str) -> Result<u64, String> {
        let row = self
            .client()
            .await?
            .query_one(
                "select coalesce(sum((record->'usage'->>'box_ms')::bigint), 0)::bigint from delegation_tasks where account = $1 and machine = $2 and id <> $3",
                &[&account, &machine, &except],
            )
            .await
            .map_err(err)?;
        Ok(u64::try_from(row.get::<_, i64>(0)).unwrap_or(0))
    }

    /// When the box `machine` runs in was made, in unix milliseconds, and its size, while it is one of the account's boxes.
    /// A size this hub can't read comes back as its error, apart from the creation time.
    pub async fn box_made(&self, account: Uuid, machine: Uuid) -> Result<Option<(u64, Result<BoxSize, String>)>, String> {
        let row = self
            .client()
            .await?
            .query_opt("select (extract(epoch from created_at) * 1000)::bigint, size from boxes where account = $1 and machine = $2", &[&account, &machine])
            .await
            .map_err(err)?;
        let Some(row) = row else { return Ok(None) };
        let size = serde_json::from_value(Value::String(row.get(1))).map_err(|e| format!("the size of the box of machine {machine} is unreadable: {e}"));
        Ok(u64::try_from(row.get::<_, i64>(0)).ok().map(|created| (created, size)))
    }

    /// The account's tastes, read as what they were saved as on the current parallel defaults.
    pub async fn tastes(&self, account: Uuid) -> Result<Option<Tastes>, String> {
        let row = self.client().await?.query_one("select tastes from accounts where id = $1", &[&account]).await.map_err(err)?;
        let stored: Option<Value> = row.get(0);
        match stored {
            None => Ok(None),
            Some(tastes) => {
                let mut tastes: Tastes = serde_json::from_value(tastes).map_err(|e| format!("account {account} has unreadable tastes: {e}"))?;
                tastes.take_raised_defaults();
                Ok(Some(tastes))
            }
        }
    }

    pub async fn save_tastes(&self, account: Uuid, tastes: &Tastes) -> Result<(), String> {
        let tastes = serde_json::to_value(tastes).map_err(|e| e.to_string())?;
        self.client().await?.execute("update accounts set tastes = $2 where id = $1", &[&account, &tastes]).await.map_err(err).map(drop)
    }

    /// Makes `settings` the account's last global orchestrator save, `id`, pending on `pending`,
    /// in place of any earlier one.
    pub async fn save_global_settings(&self, account: Uuid, id: Uuid, settings: &global::Settings, pending: &[Uuid]) -> Result<(), String> {
        let settings = serde_json::to_value(settings).map_err(|e| e.to_string())?;
        let sql = "insert into global_settings_saves (account, id, settings, pending) values ($1, $2, $3, $4)
                   on conflict (account) do update set id = excluded.id, settings = excluded.settings, pending = excluded.pending, saved_at = now()";
        self.client().await?.execute(sql, &[&account, &id, &settings, &pending]).await.map_err(err).map(drop)
    }

    /// The account's last global orchestrator save, when it has one.
    pub async fn global_settings(&self, account: Uuid) -> Result<Option<AccountSave>, String> {
        let row = self.client().await?.query_opt("select id, settings, pending from global_settings_saves where account = $1", &[&account]).await.map_err(err)?;
        let Some(row) = row else { return Ok(None) };
        let settings = serde_json::from_value(row.get(1)).map_err(|e| format!("account {account} has an unreadable global orchestrator save: {e}"))?;
        let pending: Vec<Uuid> = row.get(2);
        Ok(Some(AccountSave { id: row.get::<_, Uuid>(0).to_string(), settings, pending: pending.iter().map(Uuid::to_string).collect() }))
    }

    /// Takes `machine` off the pending machines of the account's save `id`, and answers whether
    /// `id` is still the account's save: a newer one leaves its own pending machines alone.
    pub async fn took_global_settings(&self, account: Uuid, id: Uuid, machine: Uuid) -> Result<bool, String> {
        let sql = "update global_settings_saves set pending = array_remove(pending, $3) where account = $1 and id = $2";
        let n = self.client().await?.execute(sql, &[&account, &id, &machine]).await.map_err(err)?;
        Ok(n == 1)
    }

    /// Stores `tastes` only when the account has none, and answers whether it did.
    pub async fn import_tastes(&self, account: Uuid, tastes: &Tastes) -> Result<bool, String> {
        let tastes = serde_json::to_value(tastes).map_err(|e| e.to_string())?;
        let updated = self.client().await?.execute("update accounts set tastes = $2 where id = $1 and tastes is null", &[&account, &tastes]).await.map_err(err)?;
        Ok(updated == 1)
    }

    pub async fn session_marks(&self, account: Uuid) -> Result<Vec<SessionMarks>, String> {
        let rows = self.client().await?.query("select marks from session_marks where account = $1 order by session", &[&account]).await.map_err(err)?;
        rows.iter().map(|r| stored_marks(account, r.get(0))).collect()
    }

    /// The session's marks, empty when it has none.
    pub async fn session_marks_of(&self, account: Uuid, session: &str) -> Result<SessionMarks, String> {
        let row = self.client().await?.query_opt("select marks from session_marks where account = $1 and session = $2", &[&account, &session]).await.map_err(err)?;
        row.map_or_else(|| Ok(SessionMarks::new(session)), |r| stored_marks(account, r.get(0)))
    }

    /// Lands `changes` in order and answers the sessions they named as they are now. A session left
    /// with no mark loses its row.
    pub async fn mark_sessions(&self, account: Uuid, changes: Vec<MarkChange>) -> Result<Vec<SessionMarks>, String> {
        let named: Vec<String> = changes.iter().map(|change| change.session.clone()).collect();
        let mut held = self.transactions.lock().await;
        if held.as_ref().map_or(true, Client::is_closed) {
            *held = Some(open(&self.connection.url).await?);
        }
        let tx = held.as_mut().expect("opened above").transaction().await.map_err(err)?;
        let rows = tx
            .query("select session, marks from session_marks where account = $1 and session = any($2) for update", &[&account, &named])
            .await
            .map_err(err)?;
        let mut current: BTreeMap<String, SessionMarks> = BTreeMap::new();
        for row in rows {
            current.insert(row.get(0), stored_marks(account, row.get(1))?);
        }
        let touched = marks::apply(&mut current, changes);
        let (gone, kept): (Vec<&SessionMarks>, Vec<&SessionMarks>) = touched.iter().partition(|row| row.is_empty());
        let gone: Vec<&str> = gone.iter().map(|row| row.session.as_str()).collect();
        tx.execute("delete from session_marks where account = $1 and session = any($2)", &[&account, &gone]).await.map_err(err)?;
        let kept = serde_json::to_value(kept).map_err(|e| e.to_string())?;
        tx.execute(
            "insert into session_marks (account, session, marks) select $1::uuid, given->>'session', given from jsonb_array_elements($2::jsonb) given \
             on conflict (account, session) do update set marks = excluded.marks, updated = now()",
            &[&account, &kept],
        )
        .await
        .map_err(err)?;
        tx.commit().await.map_err(err)?;
        Ok(touched)
    }

    /// Writes the connector keys sealed, unless the row holds this version or a newer one. True
    /// when they were written.
    pub async fn save_secrets(&self, account: Uuid, version: i64, secrets: &BTreeMap<String, String>) -> Result<bool, WriteFailure> {
        let sealed: BTreeMap<&String, String> = secrets.iter().map(|(name, value)| (name, self.sealer.seal(value))).collect();
        let sealed = serde_json::to_value(sealed).map_err(|e| WriteFailure::Failed(e.to_string()))?;
        let written = self
            .connection
            .write("update accounts set secrets = $3, secrets_version = $2 where id = $1 and secrets_version < $2", &[&account, &version, &sealed])
            .await?;
        Ok(written == 1)
    }
}

/// How long a pending authorization waits for the user, a code for its exchange, and each token.
const AGENT_REQUEST_MINUTES: i32 = 10;
const AGENT_CODE_MINUTES: i32 = 5;
pub const AGENT_ACCESS_SECS: i64 = 3600;
const AGENT_REFRESH_DAYS: i32 = 30;
/// What an extend_box ask still waiting for the owner reads as once its box ends.
pub const EXTEND_BOX_ENDED: &str = "the box ended before the owner answered";

/// A call still pending this long was cut off, as by a hub restart, so its outcome is unknown.
const AGENT_CALL_STALE_SECS: i64 = 600;

/// An external agent's client registration.
pub struct AgentClient {
    pub id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
}

pub struct AgentRequestRow {
    pub client: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub scopes: Vec<String>,
    pub code_challenge: String,
    pub resource: String,
    pub expires_at: i64,
}

/// What an access token lets its agent do: the account it acts in, the scopes and the projects.
#[derive(Clone, Debug)]
pub struct AgentGrant {
    pub id: Uuid,
    pub account: Uuid,
    pub name: String,
    pub scopes: Vec<String>,
    pub projects: Vec<AgentProject>,
}

// An OAuth exchange runs these in one transaction (`oauth::exchange`); `Db`'s methods of the same
// names run each alone.

/// Spends an authorization code. A second use, or a late one, is `Replayed`.
pub(crate) async fn take_agent_code_in(client: &impl GenericClient, code: &str) -> Result<Spent<AgentCode>, String> {
    let row = client
        .query_opt(
            "with old as (select used from agent_codes where code_hash = $1 for update) \
             update agent_codes c set used = true from old where c.code_hash = $1 \
             returning c.grant_id, c.redirect_uri, c.code_challenge, c.resource, c.expires_at > now(), old.used, \
             (select client from agent_grants g where g.id = c.grant_id)",
            &[&hash(code)],
        )
        .await
        .map_err(err)?;
    let Some(r) = row else { return Ok(Spent::Unknown) };
    let (grant, live, used): (Uuid, bool, bool) = (r.get(0), r.get(4), r.get(5));
    if used || !live {
        return Ok(Spent::Replayed(grant));
    }
    Ok(Spent::Fresh(AgentCode { grant, redirect_uri: r.get(1), code_challenge: r.get(2), resource: r.get(3), client: r.get(6) }))
}

/// A fresh access token and refresh token for the grant, unless it was revoked.
pub(crate) async fn issue_agent_tokens_in(client: &impl GenericClient, grant: Uuid) -> Result<Option<(String, String)>, String> {
    let live = client
        .query_opt(
            "select 1 from agent_grants g where g.id = $1 and not g.revoked \
             and exists (select 1 from accounts a where a.id = g.account and a.kind = 'person')",
            &[&grant],
        )
        .await
        .map_err(err)?;
    if live.is_none() {
        return Ok(None);
    }
    // Expired rows go; a rotated refresh token stays until it expires, so its replay is still caught.
    client.execute("delete from agent_tokens where grant_id = $1 and expires_at < now()", &[&grant]).await.map_err(err)?;
    client.execute("delete from agent_codes where grant_id = $1 and expires_at < now()", &[&grant]).await.map_err(err)?;
    let (access, refresh) = (Token::new(), Token::new());
    client
        .execute(
            "insert into agent_tokens (token_hash, grant_id, kind, expires_at) values \
             ($1, $3, 'access', now() + make_interval(secs => $4)), ($2, $3, 'refresh', now() + make_interval(days => $5))",
            &[&access.hash, &refresh.hash, &grant, &(AGENT_ACCESS_SECS as f64), &AGENT_REFRESH_DAYS],
        )
        .await
        .map_err(err)?;
    Ok(Some((access.text, refresh.text)))
}

/// Spends a refresh token: its grant and client. One already rotated is `Replayed`.
pub(crate) async fn take_agent_refresh_in(client: &impl GenericClient, token: &str) -> Result<Spent<(Uuid, String)>, String> {
    let row = client
        .query_opt(
            "with old as (select rotated from agent_tokens where token_hash = $1 and kind = 'refresh' for update) \
             update agent_tokens t set rotated = true from old where t.token_hash = $1 and t.kind = 'refresh' \
             returning t.grant_id, t.expires_at > now(), old.rotated, (select client from agent_grants g where g.id = t.grant_id)",
            &[&hash(token)],
        )
        .await
        .map_err(err)?;
    let Some(r) = row else { return Ok(Spent::Unknown) };
    let (grant, live, rotated): (Uuid, bool, bool) = (r.get(0), r.get(1), r.get(2));
    if rotated {
        return Ok(Spent::Replayed(grant));
    }
    if !live {
        return Ok(Spent::Unknown);
    }
    Ok(Spent::Fresh((grant, r.get(3))))
}

/// The scopes and account of a grant that still stands.
pub(crate) async fn agent_grant_scopes_in(client: &impl GenericClient, grant: Uuid) -> Result<Option<(Vec<String>, Uuid)>, String> {
    let row = client.query_opt("select scopes, account from agent_grants where id = $1 and not revoked", &[&grant]).await.map_err(err)?;
    Ok(row.map(|r| (strings(r.get(0)), r.get(1))))
}

pub struct AgentCode {
    pub grant: Uuid,
    pub client: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub resource: String,
}

/// What spending a one-use secret found.
pub enum Spent<T> {
    Fresh(T),
    /// Spent before, or expired: the secret leaked or was replayed, so its grant should end.
    Replayed(Uuid),
    Unknown,
}

/// A side-effecting tool call, kept so a retry with the same key answers rather than acts twice.
pub enum Reserved {
    New,
    Existing { tool: String, args_hash: Vec<u8>, state: String, session: Option<Uuid>, result: Option<Value>, stale: bool },
}

pub struct AgentSession {
    pub id: Uuid,
    pub machine: Uuid,
    pub project: String,
    pub title: String,
    pub created_at: i64,
}

fn strings(value: Value) -> Vec<String> {
    serde_json::from_value(value).unwrap_or_default()
}

impl Db {
    pub async fn register_agent_client(&self, name: &str, redirect_uris: &[String]) -> Result<String, String> {
        let id = format!("pinned-agent-{}", Token::new().text);
        let uris = serde_json::to_value(redirect_uris).map_err(|e| e.to_string())?;
        self.client().await?.execute("insert into agent_clients (id, name, redirect_uris) values ($1, $2, $3)", &[&id, &name, &uris]).await.map_err(err)?;
        Ok(id)
    }

    pub async fn agent_client(&self, id: &str) -> Result<Option<AgentClient>, String> {
        let row = self.client().await?.query_opt("select name, redirect_uris from agent_clients where id = $1", &[&id]).await.map_err(err)?;
        Ok(row.map(|r| AgentClient { id: id.to_owned(), name: r.get(0), redirect_uris: strings(r.get(1)) }))
    }

    /// A pending authorization for the user to approve, by an id that only its URL carries.
    pub async fn create_agent_request(&self, client: &str, redirect_uri: &str, state: Option<&str>, code_challenge: &str, scopes: &[String], resource: &str) -> Result<String, String> {
        let client_db = self.client().await?;
        client_db.execute("delete from agent_requests where expires_at < now()", &[]).await.map_err(err)?;
        let id = Token::new();
        let scopes = serde_json::to_value(scopes).map_err(|e| e.to_string())?;
        client_db
            .execute(
                "insert into agent_requests (id_hash, client, redirect_uri, state, code_challenge, scopes, resource, expires_at) \
                 values ($1, $2, $3, $4, $5, $6, $7, now() + make_interval(mins => $8))",
                &[&id.hash, &client, &redirect_uri, &state, &code_challenge, &scopes, &resource, &AGENT_REQUEST_MINUTES],
            )
            .await
            .map_err(err)?;
        Ok(id.text)
    }

    fn agent_request_row(r: &tokio_postgres::Row) -> AgentRequestRow {
        AgentRequestRow {
            client: r.get(0),
            client_name: r.get(1),
            redirect_uri: r.get(2),
            state: r.get(3),
            code_challenge: r.get(4),
            scopes: strings(r.get(5)),
            resource: r.get(6),
            expires_at: r.get(7),
        }
    }

    pub async fn agent_request(&self, id: &str) -> Result<Option<AgentRequestRow>, String> {
        let row = self
            .client().await?
            .query_opt(
                "select r.client, c.name, r.redirect_uri, r.state, r.code_challenge, r.scopes, r.resource, extract(epoch from r.expires_at)::bigint \
                 from agent_requests r join agent_clients c on c.id = r.client where r.id_hash = $1 and r.expires_at > now()",
                &[&hash(id)],
            )
            .await
            .map_err(err)?;
        Ok(row.as_ref().map(Self::agent_request_row))
    }

    /// Spends the pending request, so it is approved or refused once.
    pub async fn take_agent_request(&self, id: &str) -> Result<Option<AgentRequestRow>, String> {
        let row = self
            .client().await?
            .query_opt(
                "with taken as (delete from agent_requests where id_hash = $1 returning *) \
                 select t.client, c.name, t.redirect_uri, t.state, t.code_challenge, t.scopes, t.resource, extract(epoch from t.expires_at)::bigint \
                 from taken t join agent_clients c on c.id = t.client where t.expires_at > now()",
                &[&hash(id)],
            )
            .await
            .map_err(err)?;
        Ok(row.as_ref().map(Self::agent_request_row))
    }

    /// Lets the client in to the account, and answers the one-use code its redirect carries.
    pub async fn create_agent_grant(&self, account: Uuid, request: &AgentRequestRow, scopes: &[String], projects: &[AgentProject]) -> Result<String, String> {
        let client = self.client().await?;
        let grant = Uuid::new_v4();
        let (scopes, projects) = (serde_json::to_value(scopes).map_err(|e| e.to_string())?, serde_json::to_value(projects).map_err(|e| e.to_string())?);
        // Only a person lets an agent in: a team's account has no owner of its own to act for.
        let made = client
            .execute(
                "insert into agent_grants (id, account, client, scopes, projects) select $1, $2, $3, $4, $5 \
                 where exists (select 1 from accounts where id = $2 and kind = 'person')",
                &[&grant, &account, &request.client, &scopes, &projects],
            )
            .await
            .map_err(err)?;
        if made != 1 {
            return Err(format!("account {account} cannot let an agent in"));
        }
        let code = Token::new();
        client
            .execute(
                "insert into agent_codes (code_hash, grant_id, redirect_uri, code_challenge, resource, expires_at) \
                 values ($1, $2, $3, $4, $5, now() + make_interval(mins => $6))",
                &[&code.hash, &grant, &request.redirect_uri, &request.code_challenge, &request.resource, &AGENT_CODE_MINUTES],
            )
            .await
            .map_err(err)?;
        Ok(code.text)
    }

    /// Spends an authorization code. A second use, or a late one, is `Replayed`.
    pub async fn take_agent_code(&self, code: &str) -> Result<Spent<AgentCode>, String> {
        take_agent_code_in(&*self.client().await?, code).await
    }

    /// A fresh access token and refresh token for the grant, unless it was revoked.
    pub async fn issue_agent_tokens(&self, grant: Uuid) -> Result<Option<(String, String)>, String> {
        issue_agent_tokens_in(&*self.client().await?, grant).await
    }

    /// Spends a refresh token: its grant and client. One already rotated is `Replayed`.
    pub async fn take_agent_refresh(&self, token: &str) -> Result<Spent<(Uuid, String)>, String> {
        take_agent_refresh_in(&*self.client().await?, token).await
    }

    /// Whether `token` is a live refresh token of `client`'s that was never used, read without spending
    /// or rotating it.
    pub async fn agent_refresh_current(&self, token: &str, client: &str) -> Result<bool, String> {
        let row = self
            .client().await?
            .query_opt(
                "select 1 from agent_tokens t join agent_grants g on g.id = t.grant_id \
                 where t.token_hash = $1 and t.kind = 'refresh' and not t.rotated and t.expires_at > now() and not g.revoked and g.client = $2",
                &[&hash(token), &client],
            )
            .await
            .map_err(err)?;
        Ok(row.is_some())
    }

    /// Ends the grant: its tokens and codes go. With `account`, only that account's grant.
    pub async fn revoke_agent_grant(&self, grant: Uuid, account: Option<Uuid>) -> Result<bool, String> {
        let client = self.client().await?;
        let n = client
            .execute("update agent_grants set revoked = true where id = $1 and ($2::uuid is null or account = $2)", &[&grant, &account])
            .await
            .map_err(err)?;
        if n == 1 {
            client.execute("delete from agent_tokens where grant_id = $1", &[&grant]).await.map_err(err)?;
            client.execute("delete from agent_codes where grant_id = $1", &[&grant]).await.map_err(err)?;
        }
        Ok(n == 1)
    }

    /// The scopes and account of a grant that still stands.
    pub async fn agent_grant_scopes(&self, grant: Uuid) -> Result<Option<(Vec<String>, Uuid)>, String> {
        agent_grant_scopes_in(&*self.client().await?, grant).await
    }

    /// RFC 7009: forgets one token, of whichever kind. Unknown tokens are no error.
    pub async fn revoke_agent_token(&self, token: &str) -> Result<(), String> {
        self.client().await?.execute("delete from agent_tokens where token_hash = $1", &[&hash(token)]).await.map_err(err).map(drop)
    }

    /// The grant a live access token belongs to, marking it used.
    pub async fn agent_by_token(&self, token: &str) -> Result<Option<AgentGrant>, String> {
        let row = self
            .client().await?
            .query_opt(
                "update agent_grants g set last_used = now() from agent_tokens t, agent_clients c \
                 where t.token_hash = $1 and t.kind = 'access' and t.expires_at > now() and t.grant_id = g.id and c.id = g.client and not g.revoked \
                 and exists (select 1 from accounts a where a.id = g.account and a.kind = 'person') \
                 returning g.id, g.account, c.name, g.scopes, g.projects",
                &[&hash(token)],
            )
            .await
            .map_err(err)?;
        Ok(row.map(|r| AgentGrant { id: r.get(0), account: r.get(1), name: r.get(2), scopes: strings(r.get(3)), projects: serde_json::from_value(r.get(4)).unwrap_or_default() }))
    }

    pub async fn agent_grants(&self, account: Uuid) -> Result<Vec<AgentView>, String> {
        let rows = self
            .client().await?
            .query(
                "select g.id, c.name, c.redirect_uris, g.scopes, g.projects, extract(epoch from g.created_at)::bigint, extract(epoch from g.last_used)::bigint \
                 from agent_grants g join agent_clients c on c.id = g.client where g.account = $1 and not g.revoked order by g.created_at",
                &[&account],
            )
            .await
            .map_err(err)?;
        Ok(rows
            .iter()
            .map(|r| AgentView {
                id: r.get::<_, Uuid>(0).to_string(),
                name: r.get(1),
                redirect: strings(r.get(2)).into_iter().next().unwrap_or_default(),
                scopes: strings(r.get(3)),
                projects: serde_json::from_value(r.get(4)).unwrap_or_default(),
                created_at: r.get(5),
                last_used: r.get(6),
            })
            .collect())
    }

    /// Records the call under `key`, or answers what an earlier call with that key did.
    pub async fn reserve_agent_call(&self, grant: Uuid, key: &str, tool: &str, args_hash: &[u8], session: Option<Uuid>) -> Result<Reserved, String> {
        let client = self.client().await?;
        let inserted = client
            .execute(
                "insert into agent_calls (grant_id, key, tool, args_hash, state, session) values ($1, $2, $3, $4, 'pending', $5) on conflict do nothing",
                &[&grant, &key, &tool, &args_hash, &session],
            )
            .await
            .map_err(err)?;
        if inserted == 1 {
            return Ok(Reserved::New);
        }
        let r = client
            .query_one(
                "select tool, args_hash, state, session, result, extract(epoch from now() - created_at)::bigint from agent_calls where grant_id = $1 and key = $2",
                &[&grant, &key],
            )
            .await
            .map_err(err)?;
        Ok(Reserved::Existing { tool: r.get(0), args_hash: r.get(1), state: r.get(2), session: r.get(3), result: r.get(4), stale: r.get::<_, i64>(5) > AGENT_CALL_STALE_SECS })
    }

    pub async fn finish_agent_call(&self, grant: Uuid, key: &str, state: &str, result: &Value) -> Result<(), String> {
        self.client().await?
            .execute("update agent_calls set state = $3, result = $4 where grant_id = $1 and key = $2", &[&grant, &key, &state, result])
            .await
            .map_err(err)
            .map(drop)
    }

    /// Forgets a call that did nothing, so the same key may try again.
    pub async fn drop_agent_call(&self, grant: Uuid, key: &str) -> Result<(), String> {
        self.client().await?.execute("delete from agent_calls where grant_id = $1 and key = $2", &[&grant, &key]).await.map_err(err).map(drop)
    }

    pub async fn add_agent_session(&self, grant: Uuid, id: Uuid, machine: Uuid, project: &str, title: &str) -> Result<(), String> {
        self.client().await?
            .execute("insert into agent_sessions (id, grant_id, machine, project, title) values ($1, $2, $3, $4, $5)", &[&id, &grant, &machine, &project, &title])
            .await
            .map_err(err)
            .map(drop)
    }

    pub async fn drop_agent_session(&self, grant: Uuid, id: Uuid) -> Result<(), String> {
        self.client().await?.execute("delete from agent_sessions where id = $1 and grant_id = $2", &[&id, &grant]).await.map_err(err).map(drop)
    }

    /// The grant's sessions, newest first, or only `id` when given. Another grant's never.
    pub async fn agent_sessions(&self, grant: Uuid, id: Option<Uuid>) -> Result<Vec<AgentSession>, String> {
        let rows = self
            .client().await?
            .query(
                "select id, machine, project, title, extract(epoch from created_at)::bigint from agent_sessions \
                 where grant_id = $1 and ($2::uuid is null or id = $2) order by created_at desc limit 50",
                &[&grant, &id],
            )
            .await
            .map_err(err)?;
        Ok(rows.iter().map(|r| AgentSession { id: r.get(0), machine: r.get(1), project: r.get(2), title: r.get(3), created_at: r.get(4) }).collect())
    }

    /// How many sessions the grant started in the last hour.
    pub async fn agent_recent_starts(&self, grant: Uuid) -> Result<i64, String> {
        let row = self
            .client().await?
            .query_one("select count(*) from agent_sessions where grant_id = $1 and created_at > now() - interval '1 hour'", &[&grant])
            .await
            .map_err(err)?;
        Ok(row.get(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_schema_statement_that_alters_or_indexes_is_checked_first() {
        for statement in statements(SCHEMA).iter().chain(&statements(LEARNING_SCHEMA)) {
            let checked = needs(statement) != Needs::Nothing;
            let plain = statement.starts_with("create table if not exists ") || statement.starts_with("update ");
            assert!(checked != plain, "{statement}");
        }
        assert_eq!(
            needs("alter table team_calls add column if not exists step_hash text, add column if not exists released_at bigint"),
            Needs::Columns("team_calls", vec!["step_hash", "released_at"])
        );
        assert_eq!(needs("alter table invites alter column expires_at drop not null"), Needs::Nullable("invites", "expires_at"));
        assert_eq!(needs("alter table team_runs alter column model_usd drop default"), Needs::NoDefault("team_runs", "model_usd"));
        assert_eq!(needs("create index if not exists tasks_due on tasks (next_at) where enabled and next_at is not null"), Needs::Index("tasks_due"));
    }

    /// Against the test Postgres (`PINNED_TEST_POSTGRES`, as the hub's tests use): a boot whose
    /// column has no default skips `drop default`, so it takes no lock that waits on another
    /// session's, and one whose column has a default runs it.
    #[tokio::test]
    #[ignore = "needs the test Postgres at PINNED_TEST_POSTGRES"]
    async fn a_boot_drops_a_columns_default_only_when_it_has_one() {
        let base = std::env::var("PINNED_TEST_POSTGRES").unwrap_or_else(|_| "postgres://pinned@127.0.0.1:5499".into());
        let connect = || async {
            let (client, connection) = tokio_postgres::connect(&format!("{base}/pinned"), NoTls).await.unwrap();
            tokio::spawn(connection);
            client
        };
        let (boot, other) = (connect().await, connect().await);
        let schema = format!("no_default_{}", uuid::Uuid::new_v4().simple());
        boot.batch_execute(&format!("create schema {schema}; set search_path to {schema}; set lock_timeout = 2000; create table team_runs (id int, model_usd double precision default 0)")).await.unwrap();
        let drop = "alter table team_runs alter column model_usd drop default";
        assert!(needed(&boot, &needs(drop)).await.unwrap(), "a default to drop");
        create(&boot, drop).await.unwrap();
        assert!(!needed(&boot, &needs(drop)).await.unwrap(), "no default left");
        other.batch_execute(&format!("begin; lock table {schema}.team_runs in access share mode")).await.unwrap();
        let skipped = create(&boot, drop).await;
        other.batch_execute("rollback").await.unwrap();
        boot.batch_execute(&format!("drop schema {schema} cascade")).await.unwrap();
        assert!(skipped.is_ok(), "with no default the boot runs no statement that waits on the other session's lock: {skipped:?}");
    }

    #[test]
    fn no_schema_statement_alters_a_table_in_more_than_one_clause() {
        // The boot checks each statement on its own (`needs`): a second clause after a comma
        // would run, and lock its table, whenever the first one's check says it is needed, or
        // would be skipped with it.
        for statement in statements(SCHEMA).iter().chain(&statements(LEARNING_SCHEMA)) {
            let words = statement.split_whitespace().collect::<Vec<_>>().join(" ");
            if words.starts_with("alter table ") {
                assert!(![", add ", ", alter ", ", drop ", ", rename ", ", set "].iter().any(|clause| words.contains(clause)), "one clause per statement: {words}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_session_without_its_statement_timeout_is_refused() {
        let refused = session_limits(|sql| async move { if sql.starts_with("set statement_timeout") { Err("permission denied") } else { Ok(()) } }).await;
        assert_eq!(refused, Err("could not connect to Postgres: it refused the statement timeout: permission denied".to_string()));
        let unanswered = session_limits(|sql| async move { if sql.starts_with("set statement_timeout") { std::future::pending().await } else { Ok::<(), &str>(()) } }).await;
        assert_eq!(unanswered, Err("could not connect to Postgres: it did not answer the statement timeout".to_string()));
        let no_lock_limit = session_limits(|sql| async move { if sql.starts_with("set lock_timeout") { Err("permission denied") } else { Ok(()) } }).await;
        assert_eq!(no_lock_limit, Err("could not connect to Postgres: it refused the lock timeout: permission denied".to_string()));
        assert_eq!(session_limits(|_| async { Ok::<(), &str>(()) }).await, Ok(()));
    }

    #[test]
    fn a_secret_is_sealed_with_the_key_file_made_on_first_start() {
        let dir = std::env::temp_dir().join(format!("pinned-sealer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sealer = Sealer::load(&dir.join("hub.key")).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(dir.join("hub.key")).unwrap().permissions()) & 0o777, 0o600);
        let sealed = sealer.seal("lin_api_secret");
        assert!(sealed.starts_with("sealed:") && !sealed.contains("lin_api_secret"));
        assert_ne!(sealer.seal("lin_api_secret"), sealed, "every seal takes a fresh nonce");
        assert_eq!(Sealer::load(&dir.join("hub.key")).unwrap().open(&sealed), Ok("lin_api_secret".into()), "the key file is reused");
        assert_eq!(sealer.open("xoxb-written-before-sealing"), Ok("xoxb-written-before-sealing".into()));
        let other = Sealer::load(&dir.join("other.key")).unwrap();
        assert_eq!(other.open(&sealed), Err("a secret can't be opened with this hub's key file".into()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pair_codes_use_only_unambiguous_characters() {
        for _ in 0..200 {
            let code = pair_code();
            assert_eq!(code.len(), 8);
            assert!(code.bytes().all(|c| CODE_ALPHABET.contains(&c)), "{code}");
            assert!(!code.contains(['0', 'O', '1', 'I', 'L']), "{code}");
        }
    }

    #[test]
    fn join_arrivals_schema_and_index_are_checked_at_boot() {
        let stmts = statements(SCHEMA);
        assert!(stmts.iter().any(|s| s.starts_with("create table if not exists join_arrivals ")));
        assert!(stmts.iter().any(|s| s.starts_with("create table if not exists completed_joins ")));
        let idx = stmts.iter().find(|s| s.contains("join_arrivals_expires_idx")).expect("join_arrivals_expires_idx");
        assert_eq!(needs(idx), Needs::Index("join_arrivals_expires_idx"));
    }

    #[test]
    fn a_token_is_32_random_bytes_kept_as_their_sha256() {
        let (a, b) = (Token::new(), Token::new());
        assert_eq!(a.text.len(), 43);
        assert_ne!(a.text, b.text);
        assert_eq!(a.hash, hash(&a.text));
        assert_eq!(a.hash.len(), 32);
    }
}

fn status_name(status: IdeaStatus) -> &'static str {
    match status {
        IdeaStatus::Open => "open",
        IdeaStatus::Done => "done",
        IdeaStatus::Dropped => "dropped",
    }
}

fn idea_of(row: &tokio_postgres::Row) -> Result<Idea, String> {
    let status: String = row.get(4);
    Ok(Idea {
        id: row.get::<_, Uuid>(0).to_string(),
        title: row.get(1),
        text: row.get(2),
        project: row.get(3),
        status: serde_json::from_value(Value::String(status.clone())).map_err(|_| format!("an idea has the unknown status {status}"))?,
        task: row.get(5),
        created_by: serde_json::from_value(row.get(6)).map_err(|e| e.to_string())?,
        created_at: row.get(7),
        updated_at: row.get(8),
    })
}

