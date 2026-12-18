//! The agent team's MCP tools, declared in one place: their arguments (`TeamTool`), their schemas
//! (`definition`) and who is offered each (`offered`). The MCP server lists `offered`'s tools and
//! sends a call of any of them to the machine as `agent::Message::Team`, which
//! `Machine::team_tool` (`machine/team.rs`) hands to the tool's own module.
//!
//! The room tools and the board tools are offered. Each other unit turns its own tools on in its own `*_offered`
//! function below, and fills in its machine side:
//! - `task_fix`: U9 (`machine/send_back.rs`)
//! - `feature_map_read`, `feature_map_set`: U3 (`machine/feature_map.rs`)
//! - `profile_propose`: U5 (`machine/profiles.rs`)
//! - `board_note`, `board_read`: U11 (`machine/board.rs`)
//! - `ask_worker`: U12 (`machine/chain.rs`)
//! - `room_open`, `room_post`, `room_read`, `room_done`, `room_close`: `machine/room.rs`

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// One call of a team tool, tagged by the tool's name.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
#[serde(tag = "name", rename_all = "snake_case")]
pub enum TeamTool {
    TaskFix(TaskFix),
    FeatureMapRead(FeatureMapRead),
    FeatureMapSet(FeatureMapSet),
    ProfilePropose(ProfilePropose),
    BoardNote(BoardNoteArgs),
    BoardRead(BoardRead),
    AskWorker(AskWorker),
    RoomOpen(RoomOpen),
    RoomPost(RoomPost),
    RoomRead(RoomRead),
    RoomDone(RoomDone),
    RoomClose(RoomClose),
}

/// `task_fix`: the Captain sends a finished task's review findings back to its worker for one
/// more round, outside a handoff chain.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct TaskFix {
    #[serde(rename = "taskId")]
    pub task: String,
    /// What the Captain adds to the findings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// `feature_map_read`: the project's features, or only `feature`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct FeatureMapRead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feature: Option<String>,
}

/// `feature_map_set`: the files of one feature, and what it does.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct FeatureMapSet {
    pub feature: String,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
}

/// `profile_propose`: an orchestrator proposes a worker profile, which waits in
/// `WorkerProfiles::proposed` for the user.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct ProfilePropose {
    pub profile: crate::profiles::WorkerProfile,
    /// Why, in a line the user reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

/// `board_note`: a worker's note on its Captain's board, about one file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct BoardNoteArgs {
    pub file: String,
    /// At most `board::NOTE_CHARS` characters.
    pub text: String,
}

/// `board_read`: the board, or one task's part of it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, schemars::JsonSchema)]
pub struct BoardRead {
    #[serde(default, rename = "taskId", skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// `ask_worker`: a question to another worker of the same chain, which it answers in its thread.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct AskWorker {
    #[serde(rename = "taskId")]
    pub task: String,
    pub question: String,
}

/// One worker a `room_open` seats. The name is how the others address them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct RoomSeatSpec {
    /// The profile's name when left out.
    #[serde(default)]
    pub name: String,
    /// The worker profile the seat runs as, as `delegate_task`'s `profile`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub isolation: Option<String>,
}

/// `room_open`: the Captain opens one room and seats workers who must read each other.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct RoomOpen {
    pub brief: String,
    pub seats: Vec<RoomSeatSpec>,
    #[serde(default, rename = "postCap", skip_serializing_if = "Option::is_none")]
    pub post_cap: Option<u32>,
    /// The seats debate in this many rounds, each posting once a round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds: Option<u32>,
    /// The seat that writes the synthesis after the last round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synthesis: Option<String>,
    /// The method's shape for the room, which fills in what the call leaves out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<crate::method::RoomPreset>,
}

/// `room_post`: say something in the room. `to` names seats, `captain`, or `you` for the person. Empty wakes every other seat.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct RoomPost {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<String>,
    /// What the room delivers, such as a decision or a finished result, rather than progress.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolution: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    /// The caller's own id for this post. A repeat under it appends nothing and answers the first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// `room_read`: the room since `since`, or the whole thread.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default, schemars::JsonSchema)]
pub struct RoomRead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

/// `room_done`: a seat finishes with a short summary.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, schemars::JsonSchema)]
pub struct RoomDone {
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

/// `room_close`: the Captain closes the room. Seats still running are stopped.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default, schemars::JsonSchema)]
pub struct RoomClose {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
}

impl TeamTool {
    pub fn name(&self) -> &'static str {
        match self {
            TeamTool::TaskFix(_) => "task_fix",
            TeamTool::FeatureMapRead(_) => "feature_map_read",
            TeamTool::FeatureMapSet(_) => "feature_map_set",
            TeamTool::ProfilePropose(_) => "profile_propose",
            TeamTool::BoardNote(_) => "board_note",
            TeamTool::BoardRead(_) => "board_read",
            TeamTool::AskWorker(_) => "ask_worker",
            TeamTool::RoomOpen(_) => "room_open",
            TeamTool::RoomPost(_) => "room_post",
            TeamTool::RoomRead(_) => "room_read",
            TeamTool::RoomDone(_) => "room_done",
            TeamTool::RoomClose(_) => "room_close",
        }
    }
}

/// The session a tool list is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TeamSeat {
    /// A project's Captain.
    pub captain: bool,
    /// A worker thread, or a delegated headless child.
    pub worker: bool,
    /// A delegated headless child.
    pub child: bool,
}

/// Every team tool's name, in the order `offered` lists them.
pub const NAMES: [&str; 12] = [
    "task_fix",
    "feature_map_read",
    "feature_map_set",
    "profile_propose",
    "board_note",
    "board_read",
    "ask_worker",
    "room_open",
    "room_post",
    "room_read",
    "room_done",
    "room_close",
];

pub fn named(name: &str) -> bool {
    NAMES.contains(&name)
}

/// The call `name` makes with `args`, as the MCP server reads it.
pub fn request(name: &str, args: &Value) -> Result<TeamTool, String> {
    let mut tool = if args.is_object() { args.clone() } else { json!({}) };
    tool["name"] = name.into();
    serde_json::from_value(tool).map_err(|e| format!("{name}: {e}"))
}

/// The tools `seat` is offered, as the MCP server lists them.
pub fn offered(seat: &TeamSeat) -> Vec<Value> {
    let offers: [(&str, fn(&TeamSeat) -> bool); 12] = [
        ("task_fix", task_fix_offered),
        ("feature_map_read", feature_map_read_offered),
        ("feature_map_set", feature_map_set_offered),
        ("profile_propose", profile_propose_offered),
        ("board_note", board_note_offered),
        ("board_read", board_read_offered),
        ("ask_worker", ask_worker_offered),
        ("room_open", room_open_offered),
        ("room_post", room_post_offered),
        ("room_read", room_read_offered),
        ("room_done", room_done_offered),
        ("room_close", room_close_offered),
    ];
    offers.into_iter().filter(|(_, offered)| offered(seat)).filter_map(|(name, _)| definition(name)).collect()
}

/// U9 turns `task_fix` on.
fn task_fix_offered(_seat: &TeamSeat) -> bool {
    false
}

/// U3 turns `feature_map_read` on.
fn feature_map_read_offered(_seat: &TeamSeat) -> bool {
    false
}

/// U3 turns `feature_map_set` on.
fn feature_map_set_offered(_seat: &TeamSeat) -> bool {
    false
}

/// U5 turns `profile_propose` on.
fn profile_propose_offered(_seat: &TeamSeat) -> bool {
    false
}

/// The Captain and a worker share the board, as they share a room. A plain thread does not.
fn board_note_offered(seat: &TeamSeat) -> bool {
    room_post_offered(seat)
}

fn board_read_offered(seat: &TeamSeat) -> bool {
    room_post_offered(seat)
}

/// U12 turns `ask_worker` on.
fn ask_worker_offered(_seat: &TeamSeat) -> bool {
    false
}

/// A project's Captain opens and closes a room. A delegated child does not.
fn room_open_offered(seat: &TeamSeat) -> bool {
    seat.captain && !seat.child
}

/// The Captain and a seated worker speak and read. A plain thread does not.
fn room_post_offered(seat: &TeamSeat) -> bool {
    (seat.captain && !seat.child) || seat.worker
}

fn room_read_offered(seat: &TeamSeat) -> bool {
    room_post_offered(seat)
}

/// A seat finishes. The Captain closes the room instead.
fn room_done_offered(seat: &TeamSeat) -> bool {
    seat.worker && !seat.captain
}

fn room_close_offered(seat: &TeamSeat) -> bool {
    room_open_offered(seat)
}

/// A team tool's MCP definition. Each description says what the tool does, when to call it, when
/// not to, and what to call instead, so the model picks the right one.
pub fn definition(name: &str) -> Option<Value> {
    let task_id = json!({ "type": "string", "description": "The task's id, as delegate_task answered it." });
    let room = json!({ "type": "string", "description": "The room's id. Leave it out when you are in one room. A Captain with more than one room open must name it." });
    let (description, properties, required): (&str, Value, &[&str]) = match name {
        "task_fix" => (
            "Send a finished task's review findings back to the worker that did it, for one more round in the same thread. Use it when a worker's result is close but a review found problems it should fix itself. Not for a result that is wrong at the root: start a new delegate_task with a narrower brief instead.",
            json!({ "taskId": task_id, "note": { "type": "string", "description": "What you add to the findings, such as which one matters most." } }),
            &["taskId"],
        ),
        "feature_map_read" => (
            "Read the project's feature map: each feature with the files that make it and what it does. Use it before you brief a worker, to name the files a feature lives in. Not for searching code: use your own search tools for that.",
            json!({ "feature": { "type": "string", "description": "One feature's name. Leave it out to read them all." } }),
            &[],
        ),
        "feature_map_set" => (
            "Set the files of one feature in the project's feature map, and what it does, replacing what the map held for it. Use it after you learn where a feature lives, so later sessions find it without searching. Not for notes about one task: use board_note for those.",
            json!({
                "feature": { "type": "string", "description": "The feature's name." },
                "files": { "type": "array", "items": { "type": "string" }, "description": "Every file of the feature, as paths in the repository." },
                "about": { "type": "string", "description": "What the feature does, in a sentence." }
            }),
            &["feature", "files"],
        ),
        "profile_propose" => (
            "Propose a worker profile (a named mix of model, effort, tools and prompt) for the user to take or drop in Settings › Way of working. Use it when you keep briefing workers the same way and a profile would save that. It changes nothing until the user takes it. Not for one worker: pass model, options and tools to delegate_task instead.",
            json!({ "profile": { "type": "object", "description": "The profile, as taste_get lists worker profiles." }, "why": { "type": "string", "description": "Why, in a line the user reads." } }),
            &["profile"],
        ),
        "board_note" => (
            "Leave a short note about one file on your Captain's board, which the Captain and every other worker of the team read. Use it for what another worker must know about a file: you changed its API, it is half done, or it breaks when touched. Not for talking to someone or asking a question: use room_post in a room, or say it in your reply. Not for durable project facts: use memory_save.",
            json!({
                "file": { "type": "string", "description": "The file's path in the repository." },
                "text": { "type": "string", "maxLength": crate::board::NOTE_CHARS, "description": "The note." }
            }),
            &["file", "text"],
        ),
        "board_read" => (
            "Read your Captain's board: where each worker's task stands, the notes left on files, hand-offs, blocks and spend. Use it before you touch a file another worker may have changed, or to see what the team did so far. Not for one task's own result: use task_status.",
            json!({ "taskId": { "type": "string", "description": "One task's id, to read only its part. Leave it out for the whole board." } }),
            &[],
        ),
        "ask_worker" => (
            "Ask another worker of your handoff chain a question, which it answers in its own thread. Use it when you need what that worker knows about its own part. Not for a worker outside your chain: use board_note, or a room when workers must talk as they go.",
            json!({ "taskId": task_id, "question": { "type": "string", "description": "The question, written so it stands alone." } }),
            &["taskId", "question"],
        ),
        "room_open" => (
            "Open one room: a shared thread where 2 to 12 workers, called seats, work on one brief and read each other's posts while they work. Use it when the work needs more than one mind talking: a decision with several options to weigh (one seat per option, with rounds and a synthesis seat to compare them); a cross-review (one seat builds, another reviews, and they go back and forth); a task whose parts depend on each other, such as an API and its client or a schema and its migration, so the workers must agree as they go; or a verification sweep or bug bash where one seat's finding changes what the others do, such as a fact about the environment, a way to sign in, or a scope decision. Not for work one worker can finish alone, or for parts that never need to talk: call delegate_task once per part instead. A sweep where no finding changes another seat's work is separate delegate_task calls too. Do not use a room as a board of independent tasks, or with one seat per file. A room costs more than the same work done as separate delegate_task calls: each seat is a worker on its own model, and each post wakes the other seats. Use few seats, and a low postCap or few rounds, unless the work needs more. Each seat counts as a worker. If the last seat does not fit, nothing opens. With rounds, each seat posts once per round, and after the last round the synthesis seat posts once more to close the room. A seat with a profile runs as one of the user's worker profiles. You are not woken on every post: you hear when a seat finishes, when someone addresses captain, when the user writes in the room, and when the room closes.",
            json!({
                "brief": { "type": "string", "description": "What the room must deliver, written so it stands alone: the goal, the options or parts, the files, and how to tell it is done. Every seat reads it." },
                "seats": { "type": "array", "description": "The workers to seat, 2 to 12. Give each a role in its name or in the brief, such as one option each, or builder and reviewer.", "items": { "type": "object", "properties": {
                    "name": { "type": "string", "description": "How the others address this seat, up to 40 characters. captain and you are reserved. The profile's name when left out." },
                    "profile": { "type": "string", "description": "A worker profile from Settings › Way of working, as delegate_task's profile: the seat runs with its model, effort, tools, access and prompt. A model, effort or tools this seat names win over the profile's." },
                    "model": { "type": "string", "description": "A model id, as orchestrator_capabilities lists it. Leave it out for the default." },
                    "effort": { "type": "string", "description": "Reasoning effort. Leave it out for the project's default." },
                    "tools": { "type": "array", "items": { "type": "string" }, "description": "The tools this seat may use, as delegate_task's tools." },
                    "isolation": { "type": "string", "enum": ["shared", "worktree"], "description": "shared, the default, runs in this checkout. worktree gives the seat its own checkout: pass it when seats change files." }
                } } },
                "postCap": { "type": "integer", "minimum": 1, "maximum": 200, "description": "The room closes after this many posts. 40 when left out." },
                "rounds": { "type": "integer", "minimum": 1, "maximum": crate::room::MAX_ROUNDS, "description": "Run the room as a debate of this many rounds, each seat posting once a round. Leave it out for free talk." },
                "synthesis": { "type": "string", "description": "The name of the seat that writes the synthesis after the last round. Needs rounds." },
                "preset": { "type": "string", "enum": ["architect", "arena", "interrogate"], "description": "A shape from pinned's method, which fills in what you leave out. architect: seats sketch competing designs read-only over 2 rounds. arena: seats build competing candidates, each in its own worktree, over 1 round. interrogate: seats review a change read-only from different angles over 2 rounds. Each defaults the synthesis to the last seat, which runs read-only and compares or judges the rest, and gives seats without a model models of different families." }
            }),
            &["brief", "seats"],
        ),
        "room_post" => (
            "Say something in your room, where the seats and the Captain read it. A reply that stays only in this session is invisible to the room, so everything the room must hear goes through this tool. End your turn after posting: the next posts arrive on their own. to names seats, captain, or you for the person; left out, it wakes every other seat. Answering a line the person wrote to you names them by itself. Set resolution when the post is what the room delivers, such as a decision or a finished result, not progress. A retry with the same id posts nothing new. Not for a lasting note about a file: use board_note. Not to finish your part: use room_done.",
            json!({
                "text": { "type": "string", "description": "What you say, up to 8000 characters." },
                "to": { "type": "array", "items": { "type": "string" }, "description": "The seats to wake, by name, or captain, and you to name the person. Leave it out to wake every other seat." },
                "resolution": { "type": "boolean", "description": "True when the post is what the room delivers, such as a decision or a finished result. Leave it out for progress." },
                "room": room,
                "id": { "type": "string", "description": "Your own id for this post, so a retry posts nothing new." }
            }),
            &["text"],
        ),
        "room_read" => (
            "Read your room's posts since a seq, or the whole thread. Use it to catch up on what was said before you answer, or when a notice says the room moved. New posts addressed to you arrive on their own, so do not call it in a loop to wait.",
            json!({ "since": { "type": "integer", "description": "Read the posts after this seq. Leave it out for the whole thread." }, "room": room }),
            &[],
        ),
        "room_done" => (
            "Finish your seat in the room with a short summary of what you did or concluded. Call it once, when your part is done. The Captain hears it. Not to say something mid-work: use room_post.",
            json!({ "summary": { "type": "string", "description": "What you did or concluded, written so it stands alone." }, "room": room }),
            &["summary"],
        ),
        "room_close" => (
            "Close the room. Seats still running are stopped. Use it when the room delivered what its brief asked, or when it is stuck and you take the work back. A room with rounds and a synthesis seat closes by itself after the synthesis, so it needs no call. Not to end one seat: that seat calls room_done.",
            json!({ "reason": { "type": "string", "description": "Why, in a sentence the user reads." }, "room": room }),
            &[],
        ),
        _ => return None,
    };
    Some(json!({ "name": name, "description": description, "inputSchema": { "type": "object", "properties": properties, "required": required } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offered_names(seat: TeamSeat) -> Vec<String> {
        offered(&seat).into_iter().map(|tool| tool["name"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn only_the_board_and_room_tools_are_offered() {
        let names = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(offered_names(TeamSeat::default()), Vec::<String>::new());
        assert_eq!(offered_names(TeamSeat { captain: true, child: true, ..TeamSeat::default() }), Vec::<String>::new());
        assert_eq!(offered_names(TeamSeat { captain: true, ..TeamSeat::default() }), names(&["board_note", "board_read", "room_open", "room_post", "room_read", "room_close"]));
        assert_eq!(offered_names(TeamSeat { worker: true, ..TeamSeat::default() }), names(&["board_note", "board_read", "room_post", "room_read", "room_done"]));
        assert_eq!(offered_names(TeamSeat { worker: true, child: true, ..TeamSeat::default() }), names(&["board_note", "board_read", "room_post", "room_read", "room_done"]));
        let captain = offered_names(TeamSeat { captain: true, ..TeamSeat::default() });
        for name in ["task_fix", "feature_map_read", "feature_map_set", "profile_propose", "ask_worker"] {
            assert!(!captain.iter().any(|offered| offered == name), "{name} is offered");
        }
    }

    #[test]
    fn every_team_tool_has_a_definition_and_parses_by_its_name() {
        for name in NAMES {
            assert_eq!(definition(name).unwrap()["name"], name);
            assert!(named(name));
        }
        assert_eq!(definition("task_cancel"), None);
        let calls = [
            (json!({ "taskId": "t1" }), "task_fix"),
            (json!({}), "feature_map_read"),
            (json!({ "feature": "login", "files": ["src/login.rs"] }), "feature_map_set"),
            (json!({ "profile": { "name": "scout" } }), "profile_propose"),
            (json!({ "file": "src/a.rs", "text": "moved" }), "board_note"),
            (json!({ "taskId": "t1" }), "board_read"),
            (json!({ "taskId": "t1", "question": "which branch?" }), "ask_worker"),
            (json!({ "brief": "Fix it.", "seats": [{ "name": "Ana" }, { "name": "Beto" }] }), "room_open"),
            (json!({ "brief": "Fix it.", "seats": [{ "name": "Ana" }, { "name": "Beto" }], "rounds": 2, "synthesis": "Ana" }), "room_open"),
            (json!({ "text": "hi" }), "room_post"),
            (json!({}), "room_read"),
            (json!({ "summary": "done" }), "room_done"),
            (json!({}), "room_close"),
        ];
        for (args, name) in calls {
            let tool = request(name, &args).unwrap();
            assert_eq!(tool.name(), name);
            let back = serde_json::to_value(&tool).unwrap();
            assert_eq!(back["name"], name);
            assert_eq!(serde_json::from_value::<TeamTool>(back).unwrap(), tool, "{name} round-trips");
        }
        assert_eq!(request("task_fix", &json!({})).unwrap_err(), "task_fix: missing field `taskId`");
        let open = definition("room_open").unwrap();
        assert_eq!(open["inputSchema"]["properties"]["rounds"]["maximum"], 10);
        assert_eq!(open["inputSchema"]["properties"]["synthesis"]["type"], "string");
        let debate = request("room_open", &json!({ "brief": "Fix it.", "seats": [{ "name": "Ana" }, { "name": "Beto" }], "rounds": 2, "synthesis": "Ana" })).unwrap();
        assert!(matches!(debate, TeamTool::RoomOpen(RoomOpen { rounds: Some(2), synthesis: Some(ref seat), .. }) if seat == "Ana"));
        let plain = request("room_open", &json!({ "brief": "Fix it.", "seats": [{ "name": "Ana" }, { "name": "Beto" }] })).unwrap();
        assert!(matches!(plain, TeamTool::RoomOpen(RoomOpen { rounds: None, synthesis: None, preset: None, .. })));
        assert_eq!(open["inputSchema"]["properties"]["preset"]["enum"], json!(["architect", "arena", "interrogate"]));
        let arena = request("room_open", &json!({ "brief": "Build it.", "seats": [{ "name": "Ana" }, { "name": "Beto" }], "preset": "arena" })).unwrap();
        assert!(matches!(arena, TeamTool::RoomOpen(RoomOpen { preset: Some(crate::method::RoomPreset::Arena), .. })));
        assert_eq!(request("room_open", &json!({ "brief": "Build it.", "seats": [{ "name": "Ana" }], "preset": "swarm" })).unwrap_err(), "room_open: unknown variant `swarm`, expected one of `architect`, `arena`, `interrogate`");
    }

    #[test]
    fn room_opens_published_schema_lists_every_field_of_a_room_and_of_a_seat() {
        let keys = |schema: &Value| schema["properties"].as_object().unwrap().keys().cloned().collect::<std::collections::BTreeSet<_>>();
        let open = definition("room_open").unwrap();
        let published = &open["inputSchema"];
        let room = serde_json::to_value(schemars::schema_for!(RoomOpen)).unwrap();
        let seat = serde_json::to_value(schemars::schema_for!(RoomSeatSpec)).unwrap();
        assert_eq!(keys(published), keys(&room));
        assert_eq!(keys(&published["properties"]["seats"]["items"]), keys(&seat));
    }
}
