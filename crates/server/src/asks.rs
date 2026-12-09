//! The Needs you cards the global orchestrator and Captains put up, which the hub keeps per
//! account: who may ask, list, close and answer each, the caps on open cards, the push of the
//! account's cards to its clients, and the prune that closes and drops old ones.
//!
//! A machine holds a lesser credential than a login, so each machine call is held to the scope of
//! a session that machine reports, and only the user's own app answers a card.

use crate::db::{AskedBy, NewAsk, Put, Recall, Save, Untold, UntoldOf};
use crate::hub::{Account, Hub};
use pinned_core::asks::{answer_notice, note_notice, replaced_notice, AskCard, AskReply, CloseHow, NOTE_CHARS};
use pinned_core::machine::repo_key;
use pinned_core::surface::ActorRole;
use pinned_core::wire::{Call, ProjectView, Recalled, ToClient};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How many cards of one scope may wait on the user at once, so one project never fills the
/// account's cap.
pub const OPEN_PER_SCOPE: i64 = 10;

/// How many cards of the account may wait on the user at once, its runs' and team bots' included.
pub const OPEN_PER_ACCOUNT: i64 = 40;

pub const NO_CARD: &str = "this account has no such card";

/// An answer to a version of the card that is no longer its version. The app reads this refusal
/// as its own "The card changed" line.
pub const CHANGED: &str = "the card changed; read it again before you answer";

/// How often the hub closes the cards answered a day ago and drops old closed ones.
const PRUNE_EVERY: Duration = Duration::from_secs(10 * 60);

const NO_SESSION: &str = "this machine runs no session in that tab";

const NOT_ITS_REPO: &str = "the repo is not the remote of this session's project on its machine";

/// How long the hub waits for a machine to list its projects.
const LIST_WAIT: Duration = Duration::from_secs(5);

/// The session in a machine's tab that asks, and the scope its cards live in: the global
/// orchestrator's, or a Captain's project, named by its repo key on every machine and by the
/// machine and folder when it has no remote.
struct Seat {
    scope: String,
    machine: Uuid,
    tab: String,
    session: Option<String>,
    role: ActorRole,
}

/// The seat of the session in `tab` on `machine`, which must be one that machine reports. `repo`
/// is the repo key of a Captain's project, as the node read it from the folder's remote. It must
/// be the remote of the project `machine` lists for the tab's folder, so a session never names
/// another project's scope; the same repo on another machine names the same scope.
async fn seat(hub: &Hub, account: &Account, machine: &str, tab: &str, repo: Option<&str>) -> Result<Seat, String> {
    let view = account.tab(machine, tab).ok_or(NO_SESSION)?;
    let id = Uuid::parse_str(machine).map_err(|_| NO_SESSION)?;
    let role = ActorRole::of(&view);
    let scope = match (role, repo) {
        (ActorRole::GlobalOrchestrator, _) => "orchestrator".to_owned(),
        (ActorRole::Captain, Some(repo)) => {
            let key = repo_key(repo).ok_or("the repo names no repository")?;
            if project_repo(hub, account, machine, &view.cwd).await.as_deref() != Some(key.as_str()) {
                return Err(NOT_ITS_REPO.into());
            }
            format!("captain:{key}")
        }
        (ActorRole::Captain, None) => format!("captain:{machine}:{}", view.cwd),
        _ => return Err("only the global orchestrator or a Captain asks the user with a card".into()),
    };
    Ok(Seat { scope, machine: id, tab: view.id, session: view.session, role })
}

/// The repo key of the project holding folder `cwd` among those `machine` lists, the innermost
/// when projects nest: as it lists them now, or as it last did when it does not answer.
async fn project_repo(hub: &Hub, account: &Account, machine: &str, cwd: &str) -> Option<String> {
    let listed = hub.call_machine(account, machine, Call::ListProjects, LIST_WAIT).await.map_err(String::from);
    let projects = match listed.and_then(|value| serde_json::from_value::<Vec<ProjectView>>(value).map_err(|e| e.to_string())) {
        Ok(projects) => {
            account.listed(machine, projects.clone());
            projects
        }
        Err(_) => account.last_listed(machine),
    };
    let holds = |p: &&ProjectView| cwd == p.path || cwd.strip_prefix(&p.path).is_some_and(|rest| rest.starts_with('/'));
    projects.iter().filter(holds).max_by_key(|p| p.path.len())?.repo.as_deref().and_then(repo_key)
}

/// Whether a stored card belongs to a session other than `seat`'s that still runs: the tab that
/// asked it still runs the same Claude session. A Captain that reopened elsewhere takes over the
/// cards its project's ended or stopped session left.
fn taken<'a>(account: &'a Account, seat: &'a Seat) -> impl Fn(&AskedBy) -> bool + 'a {
    move |asked| {
        let same = asked.session == seat.session && (seat.session.is_some() || (asked.machine == seat.machine && asked.tab == seat.tab));
        !same && account.tab(&asked.machine.to_string(), &asked.tab).is_some_and(|t| t.running && t.session == asked.session)
    }
}

pub fn taken_refusal(key: &str) -> String {
    format!("card {key} belongs to another live session; use a new id")
}

/// From a machine: the session in `tab` puts `card` up, or replaces its open card of the same id.
/// Answers the hub's id for the card and the questions whose answers it kept and dropped. A card
/// another session left names this session now, which is then told the answers the hub held. The
/// answers to the questions it dropped are taken back first, as `take_back` does.
pub async fn ask(hub: &Arc<Hub>, account: &Arc<Account>, machine: &str, tab: &str, card: AskCard, repo: Option<&str>) -> Result<Value, String> {
    let seat = seat(hub, account, machine, tab, repo).await?;
    let card = pinned_core::asks::checked(card)?;
    let new = NewAsk { scope: &seat.scope, machine: seat.machine, tab: &seat.tab, session: seat.session.as_deref(), role: seat.role, card: &card };
    match hub.db.put_ask(account.id, &new, taken(account, &seat)).await? {
        Put::Stored { id, kept, dropped, recall } => {
            if let Some(recall) = recall {
                take_back(hub, account, id, &card.id, &seat, recall).await;
            }
            push(hub, account).await;
            spawn_tell(hub, account, UntoldOf::Card(id));
            Ok(json!({ "id": id.to_string(), "kept": kept, "dropped": dropped }))
        }
        Put::Closed => Err(format!("card {} is closed; use a new id", card.id)),
        Put::Taken => Err(taken_refusal(&card.id)),
        Put::ScopeFull => Err(format!("{OPEN_PER_SCOPE} cards from this project wait on the user; close some first")),
        Put::AccountFull => Err(format!("{OPEN_PER_ACCOUNT} cards wait on the user; close some first")),
    }
}

/// The session a replaced card `id` (`key`) named before takes back, with `Call::RecallNotices`,
/// each answer the replace dropped that the hub told it. Where that session may have read one, or
/// its machine cannot say, as an older one, the session at `now` is told to disregard it. Under the
/// card's `Hub::hold_telling`, so no tell of the card interleaves.
async fn take_back(hub: &Hub, account: &Account, id: Uuid, key: &str, now: &Seat, recall: Recall) {
    let _telling = hub.hold_telling(id).await;
    let told = match hub.db.told_of(id, &recall.dropped).await {
        Ok(told) if told.is_empty() => return,
        Ok(told) => told,
        Err(e) => return eprintln!("pinned-server: could not read which dropped answers of card {id} were told: {e}"),
    };
    let call = Call::RecallNotices { tab: recall.tab, card: id.to_string(), questions: told.iter().map(|(question, _)| question.clone()).collect() };
    let recalled: BTreeMap<String, Recalled> = match hub.call_machine(account, &recall.machine.to_string(), call, crate::surface::NOTICE_WAIT).await {
        Ok(value) => serde_json::from_value(value).unwrap_or_default(),
        Err(_) => BTreeMap::new(),
    };
    for (question, rev) in told.iter().filter(|(question, _)| recalled.get(question) != Some(&Recalled::Removed)) {
        let call = Call::Notice { tab: now.tab.clone(), session: now.session.clone(), text: replaced_notice(key, question), id: format!("replaced:{id}:{question}:{rev}") };
        if !matches!(hub.call_machine(account, &now.machine.to_string(), call, crate::surface::NOTICE_WAIT).await, Ok(Value::Bool(true))) {
            eprintln!("pinned-server: the session that replaced card {id} was not told to disregard an answer it may have read");
        }
    }
}

/// From a machine: the cards of the scope of the session in `tab`, or every card of the account
/// when that machine reports the global orchestrator in `tab`, as its `confirmations` are.
pub async fn scope_cards(hub: &Hub, account: &Account, machine: &str, tab: Option<&str>, repo: Option<&str>) -> Result<Value, String> {
    let tab = tab.ok_or("a machine lists the cards of one of its sessions: name its tab")?;
    let seat = seat(hub, account, machine, tab, repo).await?;
    let scope = (seat.role != ActorRole::GlobalOrchestrator).then_some(seat.scope.as_str());
    json_of(hub.db.asks(account.id, scope).await?)
}

/// From a machine: the session in `tab` closes its scope's cards `ids`, as done or withdrawn. A
/// card already closed stays as it closed.
pub async fn close(hub: &Hub, account: &Account, machine: &str, tab: &str, repo: Option<&str>, ids: &[String], withdraw: bool) -> Result<Value, String> {
    let seat = seat(hub, account, machine, tab, repo).await?;
    let how =if withdraw { CloseHow::Withdrawn } else { CloseHow::Done };
    hub.db.close_asks(account.id, &seat.scope, ids, how, taken(account, &seat)).await??;
    push(hub, account).await;
    Ok(Value::Null)
}

/// From the user's own app: `reply` to card `id`, of the version `read` the user answered, or of the
/// card as it now reads with none. Answers the card as it now reads, then tells the session that
/// asked. A note that looks like a key is refused before anything is stored.
pub async fn answer(hub: &Arc<Hub>, account: &Arc<Account>, id: &str, reply: AskReply, read: Option<u32>) -> Result<Value, String> {
    let id = Uuid::parse_str(id).map_err(|_| NO_CARD)?;
    if let AskReply::Note { text } = &reply {
        if text.chars().count() > NOTE_CHARS {
            return Err(format!("the note is longer than {NOTE_CHARS} characters"));
        }
        if text.lines().any(pinned_core::secrets::secret_line) {
            return Err("the note looks like a password or key; it was not saved or sent".into());
        }
    }
    hub.db.answer_ask(account.id, id, account.id, &reply, read).await??;
    let cards = hub.db.asks(account.id, None).await?;
    let answered = cards.iter().find(|c| c.id == id.to_string()).cloned();
    account.broadcast(&ToClient::Asks { items: cards });
    spawn_tell(hub, account, UntoldOf::Card(id));
    json_of(answered.ok_or(NO_CARD)?)
}

/// From a machine: the notices `ids` (`notice_id`) it queued for a session and dropped untyped
/// once their tab moved to another session. Each answer or note of a card this machine asked is
/// held again while it is still the latest rev, then told to the session the card names whenever
/// it runs. Any other id changes nothing.
pub async fn dropped(hub: &Arc<Hub>, account: &Arc<Account>, machine: &str, ids: &[String]) -> Result<Value, String> {
    let Ok(machine) = Uuid::parse_str(machine) else { return Ok(Value::Null) };
    let mut held = vec![];
    for (card, question, rev) in ids.iter().filter_map(|id| notice_of(id)) {
        let _telling = hub.hold_telling(card).await;
        let untold = match question {
            NOTE => hub.db.untold_note(account.id, machine, card, rev).await?,
            _ => hub.db.untold_answer(account.id, machine, card, question, rev).await?,
        };
        if untold && !held.contains(&card) {
            held.push(card);
        }
    }
    if !held.is_empty() {
        push(hub, account).await;
    }
    for card in held {
        spawn_tell(hub, account, UntoldOf::Card(card));
    }
    Ok(Value::Null)
}

/// `tell`, off the caller's task.
pub fn spawn_tell(hub: &Arc<Hub>, account: &Arc<Account>, of: UntoldOf) {
    let (hub, account) = (hub.clone(), account.clone());
    tokio::spawn(async move {
        match tell(&hub, &account, of).await {
            Ok(true) => {}
            Ok(false) => eprintln!("pinned-server: no tab runs a session that asked a card of account {}; the hub holds its answers for that session or the next of its scope", account.id),
            Err(e) => eprintln!("pinned-server: a session that asked a card of account {} gets its answers once its machine connects: {e}", account.id),
        }
    });
}

/// The answerer a session reads on a personal account.
const YOU: &str = "You";

/// The question part of a note's notice id: no question id holds `_`.
const NOTE: &str = "_note";

/// The id of the notice of rev `rev` of card `card`'s answer to `question`, or of its note.
fn notice_id(card: Uuid, question: &str, rev: i32) -> String {
    format!("ask:{card}:{question}:{rev}")
}

/// The card, question and rev a `notice_id` names.
fn notice_of(id: &str) -> Option<(Uuid, &str, i32)> {
    let (card, rest) = id.strip_prefix("ask:")?.split_once(':')?;
    let (question, rev) = rest.rsplit_once(':')?;
    Some((Uuid::parse_str(card).ok()?, question, rev.parse().ok()?))
}

/// Tells the session that asked each card of `of` every answer and note it has not queued, oldest
/// first, as `Call::Notice` to its machine. The machine types them once the session is idle, drops
/// a notice it already took, and answers false when no tab runs that session: then the hub holds the
/// rest of that card for its session, or for the next session of its scope, which reads them with
/// `Asks`. It never opens a tab, starts a session or enqueues a message to deliver one. True when
/// none is held.
///
/// One card is told at a time, `Hub::hold_telling` held from reading what is untold to marking it
/// queued, so a save never reaches the session before one made earlier. Only the hub process that
/// holds a machine's socket reaches it, so that process's hold is the only one that counts.
pub async fn tell(hub: &Hub, account: &Account, of: UntoldOf) -> Result<bool, String> {
    let cards = match of {
        UntoldOf::Card(id) => vec![id],
        UntoldOf::Machine(_) => hub.db.untold_asks(account.id, of).await?.iter().map(|card| card.id).collect(),
    };
    let mut queued = false;
    let told = tell_each(hub, account, &cards, &mut queued).await;
    if queued {
        push(hub, account).await;
    }
    told
}

/// `tell` of the cards `cards`, which sets `queued` once a notice was queued.
async fn tell_each(hub: &Hub, account: &Account, cards: &[Uuid], queued: &mut bool) -> Result<bool, String> {
    let mut all = true;
    for &id in cards {
        let _telling = hub.hold_telling(id).await;
        for card in hub.db.untold_asks(account.id, UntoldOf::Card(id)).await? {
            all &= tell_card(hub, account, &card, queued).await?;
        }
    }
    Ok(all)
}

/// `tell` of one card's untold answers and note, oldest first: false once its machine holds one.
async fn tell_card(hub: &Hub, account: &Account, card: &Untold, queued: &mut bool) -> Result<bool, String> {
    let (machine, id) = (card.machine.to_string(), card.id);
    let saves = card.saves.iter().filter_map(|save| match save {
        Save::Answer(answer) => {
            let question = card.card.qs.iter().find(|q| q.id == answer.question)?;
            Some((answer_notice(YOU, &card.card, question, answer.was, answer.now), answer.question.as_str(), answer.rev))
        }
        Save::Note { text, rev } => Some((note_notice(&card.card.id, text), NOTE, *rev)),
    });
    for (text, question, rev) in saves {
        let call = Call::Notice { tab: card.tab.clone(), session: card.session.clone(), text, id: notice_id(id, question, rev) };
        if hub.call_machine(account, &machine, call, crate::surface::NOTICE_WAIT).await.map_err(String::from)? != Value::Bool(true) {
            return Ok(false);
        }
        match question {
            NOTE => hub.db.told_note(id, rev).await?,
            _ => hub.db.told_answer(id, question, rev).await?,
        }
        *queued = true;
    }
    Ok(true)
}

/// The account's cards, to every client of the account.
pub async fn push(hub: &Hub, account: &Account) {
    match hub.db.asks(account.id, None).await {
        Ok(items) => account.broadcast(&ToClient::Asks { items }),
        Err(e) => eprintln!("pinned-server: could not read account {}'s cards: {e}", account.id),
    }
}

/// The account's cards, to one client that just signed in.
pub async fn send(hub: &Hub, account: &Account, client: u64) {
    match hub.db.asks(account.id, None).await {
        Ok(items) => account.to_client(client, &ToClient::Asks { items }),
        Err(e) => eprintln!("pinned-server: could not read account {}'s cards for client {client}: {e}", account.id),
    }
}

/// Closes the cards answered a day ago, drops the closed ones past 30 days or the 100 newest, and
/// pushes the changed lists to the accounts that are signed in.
pub async fn prune(hub: &Hub) -> Result<(), String> {
    for id in hub.db.prune_asks().await? {
        if let Some(account) = hub.loaded(id) {
            push(hub, &account).await;
        }
    }
    Ok(())
}

pub fn spawn_prune(hub: &Arc<Hub>) {
    let hub = Arc::downgrade(hub);
    tokio::spawn(async move {
        loop {
            let Some(strong) = hub.upgrade() else { break };
            if let Err(e) = prune(&strong).await {
                eprintln!("pinned-server: the cards' prune failed: {e}");
            }
            drop(strong);
            tokio::time::sleep(PRUNE_EVERY).await;
        }
    });
}

fn json_of<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}
