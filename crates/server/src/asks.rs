//! The Needs you cards the global orchestrator and Captains put up, which the hub keeps per
//! account: who may ask, list, close and answer each, the caps on open cards, the push of the
//! account's cards to its clients, and the prune that closes and drops old ones.
//!
//! A machine holds a lesser credential than a login, so each machine call is held to the scope of
//! a session that machine reports, and only the user's own app answers a card.

use crate::db::{AskedBy, NewAsk, Put};
use crate::hub::{Account, Hub};
use pinned_core::asks::{AskCard, AskReply, CloseHow};
use pinned_core::surface::ActorRole;
use pinned_core::wire::ToClient;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

/// How many cards of one scope may wait on the user at once, so one project never fills the
/// account's cap.
pub const OPEN_PER_SCOPE: i64 = 10;

/// How many cards of the account may wait on the user at once, its runs' and team bots' included.
pub const OPEN_PER_ACCOUNT: i64 = 40;

pub const NO_CARD: &str = "this account has no such card";

/// The longest note the user may write on a card.
const NOTE_CHARS: usize = 2000;

/// How often the hub closes the cards answered a day ago and drops old closed ones.
const PRUNE_EVERY: Duration = Duration::from_secs(10 * 60);

const NO_SESSION: &str = "this machine runs no session in that tab";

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
/// is the repo key of a Captain's project, as the node read it from the folder's remote.
fn seat(account: &Account, machine: &str, tab: &str, repo: Option<&str>) -> Result<Seat, String> {
    let view = account.tab(machine, tab).ok_or(NO_SESSION)?;
    let id = Uuid::parse_str(machine).map_err(|_| NO_SESSION)?;
    let role = ActorRole::of(&view);
    let scope = match (role, repo) {
        (ActorRole::GlobalOrchestrator, _) => "orchestrator".to_owned(),
        (ActorRole::Captain, Some(repo)) => format!("captain:{}", pinned_core::machine::repo_key(repo).ok_or("the repo names no repository")?),
        (ActorRole::Captain, None) => format!("captain:{machine}:{}", view.cwd),
        _ => return Err("only the global orchestrator or a Captain asks the user with a card".into()),
    };
    Ok(Seat { scope, machine: id, tab: view.id, session: view.session, role })
}

/// Whether a stored card belongs to a session other than `seat`'s that still runs: the tab that
/// asked it still reports the same Claude session. A Captain that reopened elsewhere takes over
/// the cards its project's ended session left.
fn taken<'a>(account: &'a Account, seat: &'a Seat) -> impl Fn(&AskedBy) -> bool + 'a {
    move |asked| {
        let same = asked.session == seat.session && (seat.session.is_some() || (asked.machine == seat.machine && asked.tab == seat.tab));
        !same && account.tab(&asked.machine.to_string(), &asked.tab).is_some_and(|t| t.session == asked.session)
    }
}

pub fn taken_refusal(key: &str) -> String {
    format!("card {key} belongs to another live session; use a new id")
}

/// From a machine: the session in `tab` puts `card` up, or replaces its open card of the same id.
/// Answers the hub's id for the card and the questions whose answers it kept and dropped.
pub async fn ask(hub: &Hub, account: &Account, machine: &str, tab: &str, card: AskCard, repo: Option<&str>) -> Result<Value, String> {
    let seat = seat(account, machine, tab, repo)?;
    let card = pinned_core::asks::checked(card)?;
    let new = NewAsk { scope: &seat.scope, machine: seat.machine, tab: &seat.tab, session: seat.session.as_deref(), role: seat.role, card: &card };
    match hub.db.put_ask(account.id, &new, taken(account, &seat)).await? {
        Put::Stored { id, kept, dropped } => {
            push(hub, account).await;
            Ok(json!({ "id": id.to_string(), "kept": kept, "dropped": dropped }))
        }
        Put::Closed => Err(format!("card {} is closed; use a new id", card.id)),
        Put::Taken => Err(taken_refusal(&card.id)),
        Put::ScopeFull => Err(format!("{OPEN_PER_SCOPE} cards from this project wait on the user; close some first")),
        Put::AccountFull => Err(format!("{OPEN_PER_ACCOUNT} cards wait on the user; close some first")),
    }
}

/// From a machine: the cards of the scope of the session in `tab`.
pub async fn scope_cards(hub: &Hub, account: &Account, machine: &str, tab: Option<&str>, repo: Option<&str>) -> Result<Value, String> {
    let tab = tab.ok_or("a machine lists the cards of one of its sessions: name its tab")?;
    let seat = seat(account, machine, tab, repo)?;
    json_of(hub.db.asks(account.id, Some(&seat.scope)).await?)
}

/// From a machine: the session in `tab` closes its scope's cards `ids`, as done or withdrawn. A
/// card already closed stays as it closed.
pub async fn close(hub: &Hub, account: &Account, machine: &str, tab: &str, repo: Option<&str>, ids: &[String], withdraw: bool) -> Result<Value, String> {
    let seat = seat(account, machine, tab, repo)?;
    let how = if withdraw { CloseHow::Withdrawn } else { CloseHow::Done };
    hub.db.close_asks(account.id, &seat.scope, ids, how, taken(account, &seat)).await??;
    push(hub, account).await;
    Ok(Value::Null)
}

/// From the user's own app: `reply` to card `id`. Answers the card as it now reads. A note that
/// looks like a key is refused before anything is stored.
pub async fn answer(hub: &Hub, account: &Account, id: &str, reply: AskReply) -> Result<Value, String> {
    let id = Uuid::parse_str(id).map_err(|_| NO_CARD)?;
    if let AskReply::Note { text } = &reply {
        if text.chars().count() > NOTE_CHARS {
            return Err(format!("the note is longer than {NOTE_CHARS} characters"));
        }
        if text.lines().any(pinned_core::secrets::secret_line) {
            return Err("the note looks like a password or key; it was not saved or sent".into());
        }
    }
    hub.db.answer_ask(account.id, id, account.id, &reply).await??;
    let cards = hub.db.asks(account.id, None).await?;
    let answered = cards.iter().find(|c| c.id == id.to_string()).cloned();
    account.broadcast(&ToClient::Asks { items: cards });
    json_of(answered.ok_or(NO_CARD)?)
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
