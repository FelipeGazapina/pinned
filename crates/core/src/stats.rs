use crate::usage::{self, MessageId};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;

/// What a thread's work came to, read from its transcript.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default, schemars::JsonSchema)]
pub struct ThreadStats {
    /// How long the agent worked on the thread's turns, unknown when the entrypoint logs no turn durations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_ms: Option<u64>,
    /// Claude Code's own estimate at API prices, subagents included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
}

/// A pull request a conversation opened or worked on.
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug, schemars::JsonSchema)]
pub struct PrLink {
    pub number: u64,
    pub url: String,
}

/// The running totals of a transcript, read up to `offset`.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Tally {
    pub offset: u64,
    /// The last cumulative cost each claude process reported, by the process's `startTime`. A resumed
    /// session counts from zero again, so the thread's cost is their sum.
    pub costs: BTreeMap<u64, f64>,
    pub active_ms: u64,
    pub turns: u32,
    /// Each message's token counts so far, by id and request, so a message counts once however
    /// many lines repeat it (`usage::add_line`).
    seen: HashMap<MessageId, ((), [u64; 5])>,
    /// The tokens of the messages counted: input, cache reads, 5-minute and 1-hour cache writes,
    /// and output. Empty until a message with usage was read.
    tokens: HashMap<(), [u64; 5]>,
    /// The git branch of the conversation's last message.
    pub branch: Option<String>,
    /// The last pull request the conversation opened or worked on.
    pub pr: Option<PrLink>,
    /// The turn, counted as `turns` was while it ran, whose Bash last ran `git push` or `gh pr create`.
    pub pushed_in: Option<u32>,
    /// The turns, counted from the first, whose push the Approver step has taken up.
    judged: u32,
    /// The transcript was written before pinned looked at it: the turns it holds when `advance`
    /// first reads it are over, and their pushes are not news.
    resumed: bool,
    /// The last turn line read is a `turn_duration`: nothing of a turn under way follows it.
    turn_over: bool,
    /// Unix seconds of the conversation's last message.
    pub last_at: Option<u64>,
    /// The first prompt's first line, cut short, which stands in for a title.
    pub prompt_title: Option<String>,
    /// The first prompt went by, so no later line is read for it.
    pub prompted: bool,
}

/// What marks an assistant line as a push of the conversation's own work: a Bash call that runs
/// `git push` or `gh pr create`, as Claude Code writes the call. The line is not parsed for them.
const PUSH_MARKS: [&[u8]; 2] = [b"git push", b"gh pr create"];

/// The fields of a transcript line the tally reads. The rest, such as a message's content, is
/// skipped unread, but for `PUSH_MARKS`.
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: Option<String>,
    subtype: Option<String>,
    #[serde(rename = "isSidechain")]
    sidechain: Option<bool>,
    #[serde(rename = "startTime")]
    start: Option<u64>,
    #[serde(rename = "totalCostUSD")]
    cost: Option<f64>,
    #[serde(rename = "durationMs")]
    duration: Option<u64>,
    #[serde(rename = "gitBranch")]
    branch: Option<String>,
    timestamp: Option<String>,
    #[serde(rename = "prNumber")]
    pr_number: Option<u64>,
    #[serde(rename = "prUrl")]
    pr_url: Option<String>,
}

impl Tally {
    /// Reads the whole lines `file` gained since the last call, starting over when it got shorter.
    pub fn advance(&mut self, file: &Path) -> std::io::Result<()> {
        let mut f = std::fs::File::open(file)?;
        if self.offset > f.metadata()?.len() {
            *self = Tally::default();
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::with_capacity(1 << 20, f);
        let mut line = vec![];
        loop {
            line.clear();
            reader.read_until(b'\n', &mut line)?;
            if line.last() != Some(&b'\n') {
                break;
            }
            self.scan(&line);
        }
        if std::mem::take(&mut self.resumed) {
            self.judged = self.judged.max(self.turns);
        }
        Ok(())
    }

    /// The transcript `advance` reads next was written before pinned looked at it, as after a
    /// restart or a resume: the pushes of the turns it holds already ended are not judged. A push in
    /// a turn still under way when it is read is, at that turn's end.
    pub fn resumed(&mut self) {
        self.resumed = true;
    }

    /// Nothing of the transcript has been read yet.
    pub fn unread(&self) -> bool {
        self.offset == 0
    }

    /// The last turn line read ends a turn, so a turn end told now has its `turn_duration` counted.
    pub fn turn_over(&self) -> bool {
        self.turn_over
    }

    /// Adds the whole lines of `bytes`, which follow `offset`, and moves `offset` past them.
    pub fn scan(&mut self, bytes: &[u8]) {
        let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        for raw in bytes[..whole].split(|b| *b == b'\n') {
            if let Some((id, _, tokens)) = usage::counted_message(raw) {
                usage::add_line(&mut self.seen, &mut self.tokens, id, (), tokens.counts());
            }
            let Ok(line) = serde_json::from_slice::<Line>(raw) else { continue };
            if line.kind.as_deref() == Some("assistant") && pushes(raw) {
                self.pushed_in = Some(self.turns);
            }
            match (line.kind.as_deref(), line.subtype.as_deref()) {
                (Some("cost-state"), _) => {
                    if let (Some(start), Some(usd)) = (line.start, line.cost) {
                        self.costs.insert(start, usd);
                    }
                }
                (Some("system"), Some("turn_duration")) => {
                    if let Some(ms) = line.duration {
                        self.active_ms += ms;
                        self.turns += 1;
                        self.turn_over = true;
                    }
                }
                (Some("pr-link"), _) => {
                    if let Some(number) = line.pr_number {
                        self.pr = Some(PrLink { number, url: line.pr_url.unwrap_or_default() });
                    }
                }
                (Some("user" | "assistant"), _) if line.sidechain != Some(true) => {
                    self.turn_over = false;
                    if let Some(branch) = line.branch.filter(|b| !b.is_empty()) {
                        self.branch = Some(branch);
                    }
                    if let Some(at) = line.timestamp.as_deref().and_then(unix_of) {
                        self.last_at = Some(at);
                    }
                    if !self.prompted && line.kind.as_deref() == Some("user") {
                        if let Some(title) = first_prompt(raw) {
                            (self.prompted, self.prompt_title) = (true, title);
                        }
                    }
                }
                _ => {}
            }
        }
        self.offset += whole as u64;
    }

    /// The turn that pushed last, unless the Approver step took up its push. A turn's lines come
    /// before its `turn_duration` line, so this does not change when that line is read.
    pub fn unjudged_push(&self) -> Option<u32> {
        self.pushed_in.filter(|turn| *turn >= self.judged)
    }

    /// Takes up the unjudged push, once: true for the caller that took it, false when there is none.
    pub fn claim_push(&mut self) -> bool {
        let Some(turn) = self.unjudged_push() else { return false };
        self.judged = turn + 1;
        true
    }

    pub fn stats(&self) -> ThreadStats {
        ThreadStats {
            active_ms: (self.turns > 0).then_some(self.active_ms),
            cost_usd: (!self.costs.is_empty()).then(|| self.costs.values().sum()),
        }
    }

    /// The tokens in and out of the messages counted so far, as `usage::TaskUsage` counts them:
    /// input, cache reads and cache writes in, output out. `None` until a message with usage was read.
    pub fn tokens(&self) -> Option<(u64, u64)> {
        self.tokens.get(&()).map(|[input, cached, five, hour, output]| (input + cached + five + hour, *output))
    }
}

/// Whether the assistant line `raw` holds a Bash call with one of `PUSH_MARKS`.
fn pushes(raw: &[u8]) -> bool {
    let has = |mark: &[u8]| raw.windows(mark.len()).any(|w| w == mark);
    has(br#""name":"Bash""#) && PUSH_MARKS.iter().any(|mark| has(mark))
}

/// The title of the prompt on a user line, as the thread shows that prompt: `None` when the line
/// holds no prompt, such as a tool's output, and `Some(None)` for a prompt that makes no title.
fn first_prompt(line: &[u8]) -> Option<Option<String>> {
    let line: Value = serde_json::from_slice(line).ok()?;
    crate::thread::items_of(&line).into_iter().find_map(|item| match item {
        crate::thread::Item::User { text, .. } => Some(crate::hooks::title_from_prompt(&text)),
        _ => None,
    })
}

fn unix_of(timestamp: &str) -> Option<u64> {
    chrono::DateTime::parse_from_rfc3339(timestamp).ok().and_then(|at| u64::try_from(at.timestamp()).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const COST_A1: &str = r#"{"type":"cost-state","sessionId":"s","startTime":100,"totalCostUSD":0.25,"hasUnknownModelCost":false}"#;
    const COST_A2: &str = r#"{"type":"cost-state","sessionId":"s","startTime":100,"totalCostUSD":0.5,"hasUnknownModelCost":false}"#;
    const COST_B1: &str = r#"{"type":"cost-state","sessionId":"s","startTime":200,"totalCostUSD":2.0,"hasUnknownModelCost":false}"#;
    const COST_A3: &str = r#"{"type":"cost-state","sessionId":"s","startTime":100,"totalCostUSD":1.0,"hasUnknownModelCost":false}"#;
    const TURN_60S: &str = r#"{"type":"system","subtype":"turn_duration","durationMs":60000,"uuid":"t1"}"#;
    const TURN_90S: &str = r#"{"type":"system","subtype":"turn_duration","durationMs":90000,"uuid":"t2"}"#;
    const OPUS: &str = "claude-opus-5-5";
    /// Tokens in of one `reply`: 5 input, 300 cache reads, 40 5-minute and 2 1-hour cache writes.
    const IN: u64 = 347;

    /// An assistant line of message `id` in request `request`, which used `IN` tokens in and `output` out.
    fn reply(id: &str, request: &str, model: &str, output: u64) -> String {
        serde_json::json!({
            "type": "assistant", "isSidechain": false, "requestId": request, "timestamp": "2026-11-09T12:10:00.000Z",
            "message": { "id": id, "model": model, "role": "assistant", "content": [{ "type": "text", "text": "ok" }],
                "usage": { "input_tokens": 5, "cache_read_input_tokens": 300, "cache_creation_input_tokens": 42, "cache_creation": { "ephemeral_5m_input_tokens": 40, "ephemeral_1h_input_tokens": 2 }, "output_tokens": output } },
        })
        .to_string()
    }

    fn tally_of(lines: &[&str]) -> Tally {
        let mut t = Tally::default();
        t.scan(format!("{}\n", lines.join("\n")).as_bytes());
        t
    }

    #[test]
    fn cost_sums_the_last_figure_of_each_claude_process() {
        let t = tally_of(&[COST_A1, COST_A2, COST_B1, COST_A3, TURN_60S, TURN_90S]);
        assert_eq!(t.stats(), ThreadStats { active_ms: Some(150_000), cost_usd: Some(3.0) });
    }

    #[test]
    fn a_transcript_with_cost_but_no_turn_durations_has_no_active_time() {
        assert_eq!(tally_of(&[COST_A1]).stats(), ThreadStats { active_ms: None, cost_usd: Some(0.25) });
        assert_eq!(tally_of(&[TURN_60S]).stats(), ThreadStats { active_ms: Some(60_000), cost_usd: None });
    }

    #[test]
    fn unparseable_lines_and_mentions_in_messages_are_skipped() {
        let quoted = r#"{"type":"user","message":{"content":"a line with \"cost-state\" and turn_duration in it"}}"#;
        let t = tally_of(&[r#"{"type":"cost-state","startTime":1,"#, quoted, "turn_duration", COST_A1]);
        assert_eq!(t.stats(), ThreadStats { active_ms: None, cost_usd: Some(0.25) });
    }

    #[test]
    fn a_partial_last_line_waits_for_its_newline() {
        let mut t = Tally::default();
        t.scan(format!("{COST_A1}\n{}", &COST_B1[..20]).as_bytes());
        assert_eq!(t.offset, COST_A1.len() as u64 + 1);
        assert_eq!(t.stats(), ThreadStats { active_ms: None, cost_usd: Some(0.25) });
    }

    #[test]
    fn advance_reads_only_what_the_file_gained() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        write!(file, "{COST_A1}\n{TURN_60S}\n{}", &COST_B1[..30]).unwrap();
        let mut t = Tally::default();
        t.advance(file.path()).unwrap();
        assert_eq!(t.stats(), ThreadStats { active_ms: Some(60_000), cost_usd: Some(0.25) });

        writeln!(file, "{}", &COST_B1[30..]).unwrap();
        writeln!(file, "{TURN_90S}").unwrap();
        t.advance(file.path()).unwrap();
        assert_eq!(t.stats(), ThreadStats { active_ms: Some(150_000), cost_usd: Some(2.25) });
        t.advance(file.path()).unwrap();
        assert_eq!(t.stats(), ThreadStats { active_ms: Some(150_000), cost_usd: Some(2.25) }, "nothing new adds nothing");
    }

    #[test]
    fn a_file_replaced_by_a_shorter_one_starts_over() {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), format!("{COST_A1}\n{COST_B1}\n{TURN_60S}\n")).unwrap();
        let mut t = Tally::default();
        t.advance(file.path()).unwrap();
        assert_eq!(t.stats(), ThreadStats { active_ms: Some(60_000), cost_usd: Some(2.25) });

        std::fs::write(file.path(), format!("{COST_A2}\n")).unwrap();
        t.advance(file.path()).unwrap();
        assert_eq!(t.stats(), ThreadStats { active_ms: None, cost_usd: Some(0.5) });
    }

    #[test]
    fn a_turn_that_ran_git_push_or_gh_pr_create_pushed_and_one_that_read_did_not() {
        let call = |command: &str| format!(r#"{{"type":"assistant","isSidechain":false,"message":{{"content":[{{"type":"tool_use","id":"t","name":"Bash","input":{{"command":"{command}"}}}}]}},"timestamp":"2026-11-09T12:00:00.000Z"}}"#);
        let said = r#"{"type":"assistant","isSidechain":false,"message":{"content":[{"type":"text","text":"Then run git push and gh pr create yourself."}]},"timestamp":"2026-11-09T12:00:00.000Z"}"#;
        let pr = r#"{"type":"pr-link","prNumber":92,"prUrl":"https://github.com/o/app/pull/92","prRepository":"o/app","timestamp":"2026-11-09T12:05:00.000Z"}"#;
        let (push, create, view) = (call("git add -A && git commit -m fix && git push -u origin fix"), call("gh pr create --fill"), call("gh pr view 92"));
        let (push, create, view) = (push.as_str(), create.as_str(), view.as_str());
        assert_eq!(tally_of(&[push, pr]).unjudged_push(), Some(0), "under way, its turn_duration not written yet");
        assert_eq!(tally_of(&[push, pr, TURN_60S]).unjudged_push(), Some(0), "the same turn once its duration is read");
        assert_eq!(tally_of(&[create, pr, TURN_60S]).unjudged_push(), Some(0));
        let mut later = tally_of(&[push, pr, TURN_60S, view, said, pr, TURN_90S]);
        assert_eq!(later.unjudged_push(), Some(0), "the next turn only read the pull request");
        assert!(later.claim_push());
        assert_eq!((later.unjudged_push(), later.claim_push()), (None, false), "a push is taken up once");
        let mut second = tally_of(&[push, pr, TURN_60S]);
        assert!(second.claim_push());
        second.scan(format!("{push}\n{pr}\n").as_bytes());
        assert_eq!(second.unjudged_push(), Some(1), "a second push is a new turn to judge");
        assert_eq!(tally_of(&[said, pr, TURN_60S]).unjudged_push(), None, "text that names a push is no push");
        assert_eq!((Tally::default().unjudged_push(), Tally::default().claim_push()), (None, false));
    }

    #[test]
    fn a_transcript_read_after_a_restart_judges_only_the_push_of_a_turn_still_under_way() {
        let push = r#"{"type":"assistant","isSidechain":false,"message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"git push"}}]},"timestamp":"2026-11-09T12:00:00.000Z"}"#;
        let write = |lines: &[&str]| {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), format!("{}\n", lines.join("\n"))).unwrap();
            file
        };
        let ended = write(&[push, TURN_60S]);
        let mut t = Tally::default();
        t.resumed();
        t.advance(ended.path()).unwrap();
        assert_eq!((t.turns, t.unjudged_push()), (1, None), "the turn that pushed ended before pinned looked");
        t.scan(format!("{push}\n").as_bytes());
        assert_eq!(t.unjudged_push(), Some(1), "a push after the first read is news");

        let under_way = write(&[TURN_60S, push]);
        let mut t = Tally::default();
        t.resumed();
        t.advance(under_way.path()).unwrap();
        assert_eq!(t.unjudged_push(), Some(1), "the turn under way when pinned looked still ends");

        let mut plain = Tally::default();
        plain.advance(ended.path()).unwrap();
        assert_eq!(plain.unjudged_push(), Some(0), "a tally nobody called resumed judges what it reads");
    }

    #[test]
    fn a_file_replaced_by_a_shorter_one_forgets_what_was_judged() {
        let push = r#"{"type":"assistant","isSidechain":false,"message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"git push"}}]},"timestamp":"2026-11-09T12:00:00.000Z"}"#;
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), format!("{TURN_60S}\n{push}\n{TURN_90S}\n")).unwrap();
        let mut t = Tally::default();
        t.advance(file.path()).unwrap();
        assert!(t.claim_push());
        assert_eq!(t.unjudged_push(), None);
        std::fs::write(file.path(), format!("{push}\n")).unwrap();
        t.advance(file.path()).unwrap();
        assert_eq!(t.unjudged_push(), Some(0), "the new file's first turn pushed");
    }

    #[test]
    fn a_turn_is_over_once_its_duration_is_read_and_until_a_message_follows() {
        let user = r#"{"type":"user","isSidechain":false,"message":{"content":"go"},"timestamp":"2026-11-09T12:00:00.000Z"}"#;
        let side = r#"{"type":"assistant","isSidechain":true,"message":{},"timestamp":"2026-11-09T12:00:00.000Z"}"#;
        assert!(!tally_of(&[user]).turn_over());
        assert!(tally_of(&[user, TURN_60S]).turn_over());
        assert!(tally_of(&[user, TURN_60S, side, COST_A1]).turn_over(), "a subagent's line and a cost figure are not the next turn");
        assert!(!tally_of(&[user, TURN_60S, user]).turn_over());
        assert!(!Tally::default().turn_over());
    }

    #[test]
    fn the_last_message_names_the_branch_and_time_and_the_last_pr_link_the_pr() {
        let user = r#"{"parentUuid":null,"isSidechain":false,"cwd":"/w/app","sessionId":"s","gitBranch":"main","type":"user","message":{"role":"user","content":"ship \"gitBranch\":\"fake\""},"uuid":"u1","timestamp":"2026-11-09T12:00:00.000Z"}"#;
        let pr = r#"{"type":"pr-link","sessionId":"s","prNumber":92,"prUrl":"https://github.com/o/app/pull/92","prRepository":"o/app","timestamp":"2026-11-09T12:05:00.000Z"}"#;
        let side = r#"{"isSidechain":true,"gitBranch":"side","type":"assistant","message":{},"timestamp":"2026-11-09T13:00:00.000Z"}"#;
        let reply = r#"{"isSidechain":false,"gitBranch":"felipe/fix-and-ops","type":"assistant","message":{"content":[{"type":"text","text":"Done."}]},"uuid":"a1","timestamp":"2026-11-09T12:10:00.000Z"}"#;
        let tool_output = r#"{"isSidechain":false,"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"ok"}]},"timestamp":"2026-11-09T11:59:00.000Z"}"#;
        let t = tally_of(&[tool_output, user, pr, side, reply, COST_A1]);
        assert_eq!(t.prompt_title.as_deref(), Some("ship \"gitBranch\":\"fake\""), "the first prompt, not a tool's output");
        assert_eq!(t.branch.as_deref(), Some("felipe/fix-and-ops"));
        assert_eq!(t.pr, Some(PrLink { number: 92, url: "https://github.com/o/app/pull/92".into() }));
        assert_eq!(t.last_at, Some(1794226200));
        assert_eq!(t.stats(), ThreadStats { active_ms: None, cost_usd: Some(0.25) });
    }

    #[test]
    fn tokens_in_are_input_cache_reads_and_cache_writes_and_tokens_out_are_output() {
        let t = tally_of(&[&reply("m1", "r1", OPUS, 7), &reply("m2", "r2", OPUS, 30)]);
        assert_eq!(t.tokens(), Some((2 * IN, 37)));
    }

    #[test]
    fn a_message_repeated_over_several_lines_counts_once_at_its_largest() {
        let t = tally_of(&[&reply("m1", "r1", OPUS, 1), &reply("m1", "r1", OPUS, 40), &reply("m1", "r1", OPUS, 12)]);
        assert_eq!(t.tokens(), Some((IN, 40)));
    }

    #[test]
    fn every_claude_process_in_the_transcript_adds_its_messages_and_a_copied_one_adds_nothing() {
        let t = tally_of(&[COST_A1, &reply("m1", "r1", OPUS, 10), COST_B1, &reply("m1", "r1", OPUS, 10), &reply("m2", "r2", OPUS, 20)]);
        assert_eq!(t.tokens(), Some((2 * IN, 30)));
        assert_eq!(t.stats(), ThreadStats { active_ms: None, cost_usd: Some(2.25) });
    }

    #[test]
    fn synthetic_and_model_less_lines_add_no_tokens() {
        let no_model = r#"{"type":"assistant","requestId":"r4","message":{"id":"m4","usage":{"input_tokens":1,"output_tokens":1}}}"#;
        let user = r#"{"type":"user","requestId":"r6","message":{"id":"m6","model":"claude-opus-5-5","usage":{"input_tokens":1,"output_tokens":1}}}"#;
        let ignored = [reply("m3", "r3", "<synthetic>", 99), reply("m5", "r5", "", 99), no_model.into(), user.into()];
        assert_eq!(tally_of(&ignored.iter().map(String::as_str).collect::<Vec<_>>()).tokens(), None);
        let counted = reply("m1", "r1", OPUS, 10);
        assert_eq!(tally_of(&[&ignored[0], &counted, &ignored[2]]).tokens(), Some((IN, 10)));
    }

    #[test]
    fn turns_count_each_turn_duration() {
        let t = tally_of(&[TURN_60S, &reply("m1", "r1", OPUS, 10), TURN_90S]);
        assert_eq!(t.turns, 2);
    }

    #[test]
    fn a_transcript_with_no_usage_has_no_tokens() {
        assert_eq!(tally_of(&[COST_A1, TURN_60S]).tokens(), None);
        assert_eq!(Tally::default().tokens(), None);
    }

    #[test]
    fn advance_counts_the_tokens_a_file_gained_after_a_partial_line() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let (first, second) = (reply("m1", "r1", OPUS, 10), reply("m2", "r2", OPUS, 20));
        write!(file, "{first}\n{}", &second[..40]).unwrap();
        let mut t = Tally::default();
        t.advance(file.path()).unwrap();
        assert_eq!(t.tokens(), Some((IN, 10)));

        writeln!(file, "{}", &second[40..]).unwrap();
        t.advance(file.path()).unwrap();
        assert_eq!(t.tokens(), Some((2 * IN, 30)));
        t.advance(file.path()).unwrap();
        assert_eq!(t.tokens(), Some((2 * IN, 30)), "nothing new adds nothing");
    }

    #[test]
    fn stats_leave_out_what_is_unknown_on_the_wire() {
        assert_eq!(serde_json::to_string(&ThreadStats { active_ms: None, cost_usd: Some(0.5) }).unwrap(), r#"{"cost_usd":0.5}"#);
        assert_eq!(serde_json::from_str::<ThreadStats>("{}").unwrap(), ThreadStats::default());
    }
}
