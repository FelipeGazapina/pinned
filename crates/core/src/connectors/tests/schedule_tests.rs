//! Schedule triggers, from the connector check at a fixed time to the run it starts.
//! 2026-11-16 is a Monday, and Sao Paulo is UTC-3 all year: 09:00 there is 12:00Z.
use super::multi_trigger_tests::{edge, node, FaultyStorage, RestoreApis};
use super::post_in_channel_tests::{chain, post, two_bots, FakeSlack};
use super::*;

const SP: &str = "America/Sao_Paulo";
const NY: &str = "America/New_York";
const NINE: &str = "0 9 * * 1-5";
const NINE_UTC: &str = "2026-11-16T12:00:00+00:00";

fn utc(at: &str) -> DateTime<Utc> {
    at.parse().unwrap()
}

fn cron(expr: &str, tz: &str) -> Watch {
    Watch::Schedule { schedule: schedule::Schedule::Cron { expr: expr.into() }, tz: tz.into() }
}

fn stop() -> Node {
    node("stop", "Stop", NodeKind::Stop)
}

fn talk() -> Node {
    node("talk", "Digest", NodeKind::Talk { prompt: "Write the digest.".into() })
}

/// "Resolve" (c1) with `graph`, watching since `since`.
fn flow(graph: Graph, since: &str) -> Connector {
    let trigger_since = match graph.is_multi_trigger() {
        true => graph.triggers().iter().map(|t| (t.id.0.clone(), since.to_owned())).collect(),
        false => BTreeMap::new(),
    };
    Connector { trigger: crate::graph::project::project(&graph).trigger, graph: Some(graph), since: since.into(), trigger_since, ..linear_connector() }
}

/// "Resolve" (c1), whose run of `expr` in `tz` ends without a session.
fn ending(expr: &str, tz: &str, since: &str) -> Connector {
    flow(chain(cron(expr, tz), vec![stop()]), since)
}

/// "Resolve" (c1), whose run of `expr` in Sao Paulo opens a session.
fn opening(expr: &str, since: &str) -> Connector {
    flow(chain(cron(expr, SP), vec![talk()]), since)
}

fn check_with<Fut: Future<Output = Result<Option<Placement>, String>>>(connectors: &Connectors, at: DateTime<Utc>, open: impl Fn(Work) -> Fut) -> Option<String> {
    block_on(connectors.check_once_at(at, &open)).error
}

/// One check at `at`: the sessions it opened, and its error.
fn check(connectors: &Connectors, at: &str) -> (Vec<Run>, Option<String>) {
    let opened = Mutex::new(vec![]);
    let error = check_with(connectors, utc(at), |work| {
        if let Work::Run(run) = &work {
            opened.lock().unwrap().push(run.clone());
        }
        placed(work)
    });
    (opened.into_inner().unwrap(), error)
}

/// A check at `at` opens no session and has no error to show.
fn check_opens_none(connectors: &Connectors, at: &str) {
    let (opened, error) = check(connectors, at);
    assert_eq!((opened.len(), error), (0, None), "{at}");
}

/// The time each run was due, oldest run first.
fn dues(connectors: &Connectors) -> Vec<String> {
    connectors.workflow_runs(None, None).iter().rev().map(|run| run.trigger["due_at"].as_str().unwrap().to_owned()).collect()
}

fn issue_of(subject: &Subject) -> &str {
    match subject {
        Subject::LinearIssue { issue } => issue,
        other => panic!("not a schedule's subject: {other:?}"),
    }
}

fn end_turn(connectors: &Connectors) {
    for status in [AgentStatus::Working, AgentStatus::Done] {
        block_on(connectors.on_tabs("m1", unix_millis(), &[tab_at(Some(status), Some(u64::MAX))], &placed)).unwrap();
    }
}

fn flag(run: &Run, name: &str) -> String {
    run.args.windows(2).find(|pair| pair[0] == name).unwrap()[1].clone()
}

#[test]
fn a_schedule_starts_one_run_at_its_time_not_before_and_not_again_after_a_restart() {
    let (connectors, dir) = stored("schedule-once", vec![ending(NINE, SP, "2026-11-16T10:00:00Z")]);
    assert_eq!(check(&connectors, "2026-11-16T11:59:59Z").1, None);
    assert_eq!(dues(&connectors), Vec::<String>::new());
    assert_eq!(check(&connectors, "2026-11-16T12:00:00Z").1, None);
    let runs = connectors.workflow_runs(Some("c1"), None);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].trigger, json!({ "kind": "schedule", "due_at": NINE_UTC, "expr": NINE, "tz": SP }));
    assert_eq!(runs[0].subject, Subject::LinearIssue { issue: format!("schedule:t:{}", utc("2026-11-16T12:00:00Z").timestamp()) });
    assert_eq!(connectors.runs.lock().unwrap()[0].status, Status::Done);

    check(&connectors, "2026-11-16T12:00:00Z");
    check(&connectors, "2026-11-16T12:01:00Z");
    drop(connectors);
    let restarted = Connectors::new(FileStorage::new(dir.clone()), "/bin/pinned".into());
    assert_eq!(check(&restarted, "2026-11-16T12:02:00Z").1, None);
    assert_eq!(dues(&restarted), [NINE_UTC]);
    check(&restarted, "2026-11-17T12:00:05Z");
    assert_eq!(dues(&restarted), [NINE_UTC, "2026-11-17T12:00:00+00:00"], "the next day starts its own");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn many_missed_times_start_one_run_for_the_newest() {
    let (connectors, dir) = stored("schedule-missed", vec![ending("*/10 * * * *", SP, "2026-11-09T12:00:00Z")]);
    assert_eq!(check(&connectors, "2026-11-16T12:04:00Z").1, None);
    check(&connectors, "2026-11-16T12:05:00Z");
    assert_eq!(dues(&connectors), [NINE_UTC]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_time_more_than_an_hour_past_starts_nothing_and_the_next_one_still_does() {
    let (connectors, dir) = stored("schedule-on-the-hour", vec![ending(NINE, SP, "2026-11-16T10:00:00Z")]);
    check(&connectors, "2026-11-16T13:00:00Z");
    assert_eq!(dues(&connectors), [NINE_UTC], "an hour late still starts");
    let _ = std::fs::remove_dir_all(dir);

    for (name, since) in [("long-ago", "2026-06-01T00:00:00Z"), ("never", "")] {
        let (connectors, dir) = stored(&format!("schedule-late-{name}"), vec![ending(NINE, SP, since)]);
        assert_eq!(check(&connectors, "2026-11-16T13:00:01Z").1, None);
        assert_eq!(dues(&connectors), Vec::<String>::new(), "{name}");
        assert_eq!(on_disk(&dir)["connectors"][0]["since"], "2026-11-16T13:00:01+00:00", "{name}: the watermark moved past it");
        check(&connectors, "2026-11-17T12:00:00Z");
        assert_eq!(dues(&connectors), ["2026-11-17T12:00:00+00:00"], "{name}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// How many runs a check just past 09:00 starts once `edit` was saved over a workflow that was due.
fn runs_after_saving(name: &str, stored_as: Connector, edit: impl Fn(&mut Connector)) -> usize {
    let (connectors, dir) = stored(&format!("schedule-save-{name}"), vec![stored_as.clone()]);
    let mut edited = Connector { since: String::new(), trigger_since: BTreeMap::new(), ..stored_as };
    edit(&mut edited);
    connectors.save_connector(edited).unwrap();
    assert_eq!(check(&connectors, "2026-11-16T12:00:30Z").1, None, "{name}");
    let started = dues(&connectors).len();
    let _ = std::fs::remove_dir_all(dir);
    started
}

#[test]
fn turning_a_workflow_on_or_changing_its_schedule_starts_over_and_any_other_edit_does_not() {
    let since = "2026-11-16T10:00:00Z";
    let retime = |watch: Watch| move |c: &mut Connector| c.graph = Some(chain(watch.clone(), vec![talk()]));
    let due = || opening(NINE, since);
    assert_eq!(runs_after_saving("unchanged", due(), |_| ()), 1);
    assert_eq!(runs_after_saving("text", due(), |c| (c.name, c.instructions) = ("Digest".into(), "Read the news.".into())), 1);
    assert_eq!(runs_after_saving("steps", due(), |c| c.graph = Some(chain(cron(NINE, SP), vec![talk(), stop()]))), 1);
    assert_eq!(runs_after_saving("expr", due(), retime(cron("0 9 * * *", SP))), 0);
    assert_eq!(runs_after_saving("tz", due(), retime(cron(NINE, "America/Bahia"))), 0);
    assert_eq!(runs_after_saving("turned-on", Connector { enabled: false, ..due() }, |c| c.enabled = true), 0);
    let label = Connector { since: since.into(), graph: Some(chain(Watch::LinearLabel { label: "claude".into() }, vec![talk()])), ..linear_connector() };
    assert_eq!(runs_after_saving("from-a-label", label, retime(cron(NINE, SP))), 0);
}

#[test]
fn a_new_workflow_waits_for_its_next_time() {
    let (connectors, dir) = stored("schedule-new", vec![]);
    let nine = schedule::Schedule::Cron { expr: "0 9 * * *".into() };
    let id = connectors.save_connector(Connector { id: String::new(), ..opening("0 9 * * *", "2026-01-01T00:00:00Z") }).unwrap().id;
    let next = schedule::next_after(&nine, SP, Utc::now().timestamp()).unwrap().unwrap();
    let at = |seconds: i64| DateTime::from_timestamp(seconds, 0).unwrap().to_rfc3339();
    check(&connectors, &at(next - 1));
    assert_eq!(dues(&connectors), Vec::<String>::new());
    check(&connectors, &at(next));
    assert_eq!(dues(&connectors), [at(next)]);
    assert_eq!(connectors.workflow_runs(Some(&id), None).len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_clock_change_neither_repeats_nor_skips_a_run() {
    let checks = |expr: &str, since: &str, from: &str, hours: i64| {
        let (connectors, dir) = stored("schedule-dst", vec![ending(expr, NY, since)]);
        let from = utc(from);
        for quarter in 0..hours * 4 {
            assert_eq!(check(&connectors, &(from + chrono::Duration::minutes(15 * quarter)).to_rfc3339()).1, None);
        }
        let dues = dues(&connectors);
        let _ = std::fs::remove_dir_all(dir);
        dues
    };
    // 01:30 happens twice on 2026-11-01, at 05:30Z and 06:30Z.
    assert_eq!(checks("30 1 * * *", "2026-11-01T04:00:00Z", "2026-11-01T04:15:00Z", 6), ["2026-11-01T05:30:00+00:00"]);
    // 02:30 never happens on 2027-03-14: the clock goes from 01:59 to 03:00, at 07:00Z.
    assert_eq!(checks("30 2 * * *", "2027-03-14T05:00:00Z", "2027-03-14T05:15:00Z", 6), ["2027-03-14T07:00:00+00:00"]);
}

/// Two triggers into one session step.
fn beside(first: Watch, second: Watch) -> Graph {
    Graph {
        nodes: vec![node("t1", "First", NodeKind::Trigger { watch: first }), node("t2", "Second", NodeKind::Trigger { watch: second }), talk()],
        edges: vec![edge("t1", "out", "talk"), edge("t2", "out", "talk")],
    }
}

#[test]
fn a_schedule_beside_another_trigger_starts_on_its_own() {
    let label = Watch::LinearLabel { label: "claude".into() };
    let (connectors, dir) = stored("schedule-beside", vec![flow(beside(cron(NINE, SP), label), "2026-11-16T10:00:00Z")]);
    let (opened, error) = check(&connectors, "2026-11-16T12:00:00Z");
    assert_eq!((opened.len(), error), (1, None));
    let run = &connectors.workflow_runs(None, None)[0];
    assert_eq!(run.trigger, json!({ "kind": "schedule", "due_at": NINE_UTC, "expr": NINE, "tz": SP }));
    assert!(issue_of(&run.subject).starts_with("schedule:t1:"), "{:?}", run.subject);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn two_schedules_at_one_time_start_a_run_each() {
    let (connectors, dir) = stored("schedule-pair", vec![flow(beside(cron(NINE, SP), cron("0 9 * * *", SP)), "2026-11-16T10:00:00Z")]);
    let (opened, error) = check(&connectors, "2026-11-16T12:00:00Z");
    assert_eq!((opened.len(), error), (2, None), "one per trigger");
    assert_ne!(opened[0].subject, opened[1].subject);
    let worktree = |run: &Run| run.args.iter().find(|arg| arg.starts_with("--worktree=")).unwrap().clone();
    assert_ne!(worktree(&opened[0]), worktree(&opened[1]));
    let _ = std::fs::remove_dir_all(dir);

    let twin = |id: &str| Connector { id: id.into(), ..opening(NINE, "2026-11-16T10:00:00Z") };
    let (connectors, dir) = stored("schedule-twins", vec![twin("c1"), twin("c2")]);
    let (opened, error) = check(&connectors, "2026-11-16T12:00:00Z");
    assert_eq!((opened.len(), error), (2, None), "one per workflow, whose triggers share a node id");
    assert_ne!(worktree(&opened[0]), worktree(&opened[1]));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn each_trigger_of_a_workflow_starts_over_only_for_its_own_change() {
    let since = "2026-11-16T10:00:00Z";
    let mention = || Watch::SlackMention { channel: "#qa".into() };
    let due = || flow(beside(cron(NINE, SP), mention()), since);
    let becomes = |graph: Graph| move |c: &mut Connector| c.graph = Some(graph.clone());
    let runs = |name: &str, stored_as: Connector, edit: &dyn Fn(&mut Connector)| {
        let (connectors, dir) = two_bots(&format!("schedule-multi-{name}"), vec![stored_as.clone()]);
        let mut edited = stored_as;
        edit(&mut edited);
        connectors.save_connector(edited).unwrap();
        let slack = Watch::SlackMention { channel: "#qa".into() };
        // The mention's own channel is not what this checks: only the schedule is left on.
        connectors.store.lock().unwrap().connectors[0].graph.as_mut().unwrap().nodes.retain(|n| !matches!(&n.kind, NodeKind::Trigger { watch } if watch == &slack));
        check(&connectors, "2026-11-16T12:00:30Z");
        let started = dues(&connectors).len();
        let _ = std::fs::remove_dir_all(dir);
        started
    };
    assert_eq!(runs("unchanged", due(), &|_| ()), 1);
    assert_eq!(runs("expr", due(), &becomes(beside(cron("0 9 * * *", SP), mention()))), 0);
    assert_eq!(runs("turned-on", Connector { enabled: false, ..due() }, &|c| c.enabled = true), 0);
    let alone = Graph { nodes: vec![node("t1", "First", NodeKind::Trigger { watch: cron(NINE, SP) }), talk()], edges: vec![edge("t1", "out", "talk")] };
    assert_eq!(runs("other-removed", due(), &becomes(alone.clone())), 1, "its watermark stays when the other trigger goes");
    assert_eq!(runs("other-added", flow(alone, since), &becomes(beside(cron(NINE, SP), mention()))), 1, "and when one is added");
}

#[test]
fn a_schedule_posts_the_digest_its_session_wrote_once_its_turn_ends() {
    let slack = FakeSlack::serve();
    let graph = chain(cron(NINE, SP), vec![talk(), post("engg-chat", "{{vars.digest}}")]);
    let (connectors, dir) = two_bots("schedule-digest", vec![flow(graph, "2026-11-16T10:00:00Z")]);
    let (opened, error) = check(&connectors, "2026-11-16T12:00:00Z");
    assert_eq!((opened.len(), error), (1, None));
    connectors.run_set("c1", &opened[0].subject, "digest", "3 merges, 1 open incident").unwrap();
    assert_eq!(slack.posts().len(), 0, "the session's turn is still open");
    end_turn(&connectors);
    let want = [("xoxb-test-A".to_owned(), json!({ "channel": "C0ENGG0001", "text": "3 merges, 1 open incident" }))];
    assert_eq!(slack.posts(), want);
    assert_eq!(connectors.runs.lock().unwrap()[0].status, Status::Done);
    check(&connectors, "2026-11-16T12:05:00Z");
    assert_eq!(slack.posts(), want);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_account_with_only_schedules_calls_nothing_on_the_network() {
    let slack = FakeSlack::serve();
    let _restore = RestoreApis;
    let nobody = "http://127.0.0.1:1/".to_owned();
    linear::set_api(Some(nobody.clone()));
    let _github = github::TestApiGuard::set(nobody);
    let (connectors, dir) = two_bots("schedule-offline", vec![ending(NINE, SP, "2026-11-16T10:00:00Z")]);
    connectors.storage.write_key(LINEAR_KEY, "lin-test").unwrap();
    for at in ["2026-11-16T11:59:00Z", "2026-11-16T12:00:00Z", "2026-11-16T12:01:00Z"] {
        assert_eq!(check(&connectors, at).1, None, "{at}");
    }
    assert_eq!(dues(&connectors), [NINE_UTC]);
    assert_eq!(slack.heard.lock().unwrap().calls, 0);
    let _ = std::fs::remove_dir_all(dir);
}

/// Every step that acts on a Slack thread or a Linear issue.
fn subject_steps() -> [NodeKind; 6] {
    [
        NodeKind::Reply { text: "hi".into() },
        NodeKind::Page { group: "@oncall".into() },
        NodeKind::FileIssue { team: "Engineering".into(), label: String::new(), assignee: String::new(), title: String::new(), description: String::new() },
        NodeKind::TakeIssue { issue: "ENG-1".into() },
        NodeKind::MoveColumn { column: "Done".into() },
        NodeKind::StagePicked,
    ]
}

const NO_SUBJECT_ON_SCHEDULE: &str = "\"Step\" needs a Slack thread or a Linear issue, which a schedule trigger does not give it";

fn with_step(watch: Watch, step: NodeKind) -> Connector {
    flow(chain(watch, vec![node("step", "Step", step), talk()]), "2026-11-16T12:00:00Z")
}

#[test]
fn a_step_that_needs_a_thread_or_an_issue_is_refused_on_save() {
    for kind in subject_steps() {
        let (connectors, dir) = stored("schedule-refused", vec![opening(NINE, "2026-11-16T12:00:00Z")]);
        assert_eq!(connectors.save_connector(with_step(cron(NINE, SP), kind.clone())).err().as_deref(), Some(NO_SUBJECT_ON_SCHEDULE), "{kind:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_step_stored_before_that_refusal_loads_and_its_workflow_can_be_turned_off_and_imported() {
    for kind in subject_steps() {
        let old = with_step(cron(NINE, SP), kind.clone());
        let (connectors, dir) = stored("schedule-old-step", vec![old.clone()]);
        assert_eq!(connectors.get_settings().connectors[0].graph, old.graph, "{kind:?} loads");
        assert_eq!(check(&connectors, "2026-11-16T12:01:00Z").1, None, "{kind:?} breaks no check");

        let (account, account_dir) = stored("schedule-old-step-import", vec![]);
        let beside = Connector { id: "c2".into(), name: "Beside".into(), ..opening(NINE, "2026-11-16T12:00:00Z") };
        let export = json!(Store { connectors: vec![old.clone(), beside], ..Store::default() });
        assert_eq!(account.import(export, Keys::default()), Ok(true), "{kind:?}");
        assert_eq!(account.get_settings().connectors.len(), 2, "{kind:?}");

        let off = connectors.save_connector(Connector { enabled: false, ..old.clone() }).unwrap();
        assert!(!off.enabled, "{kind:?}");
        let other = if matches!(kind, NodeKind::StagePicked) { NodeKind::MoveColumn { column: "Done".into() } } else { NodeKind::StagePicked };
        assert_eq!(connectors.save_connector(with_step(cron(NINE, SP), other)).err().as_deref(), Some(NO_SUBJECT_ON_SCHEDULE), "another step in the place of {kind:?}");
        let elsewhere = with_step(Watch::Observability { source: ObservabilitySource::Posthog { project: String::new() } }, kind.clone());
        assert_eq!(
            connectors.save_connector(elsewhere).err().as_deref(),
            Some("\"Step\" needs a Slack thread or a Linear issue, which an observability trigger does not give it"),
            "{kind:?} under another trigger"
        );
        for dir in [dir, account_dir] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[test]
fn the_session_is_told_that_a_schedule_started_it_when_and_that_it_has_no_issue_or_thread() {
    let stored_as = Connector { graph: None, trigger: Trigger::Schedule { schedule: schedule::Schedule::Cron { expr: NINE.into() }, tz: SP.into() }, since: "2026-11-16T10:00:00Z".into(), ..linear_connector() };
    let (connectors, dir) = stored("schedule-prompt", vec![stored_as]);
    let (opened, error) = check(&connectors, "2026-11-16T12:03:00Z");
    assert_eq!((opened.len(), error), (1, None));
    let due = utc("2026-11-16T12:00:00Z").timestamp();
    assert_eq!(
        opened[0].args.last().unwrap(),
        "Fix it.\n\nScheduled run of 2026-11-16T12:00:00+00:00 (Mon 16 Nov 09:00 -03), from the schedule `0 9 * * 1-5` in America/Sao_Paulo. \
         No Linear issue or Slack thread started this session, so `pinned stage`, `pinned slack reply` and `pinned linear` have nothing to act on here. Do the work the instructions above describe."
    );
    assert_eq!(flag(&opened[0], "--name"), "Resolve · Mon 16 Nov 09:00 -03");
    let worktree = format!("schedule-{due}-{}", worktree_tag("c1", "trigger"));
    assert!(opened[0].args.contains(&format!("--worktree={worktree}")), "{:?}", opened[0].args);
    assert!(crate::branches::is_workflow_worktree(&std::path::Path::new("/repo/.claude/worktrees").join(&worktree)), "the cleanup knows {worktree}");
    assert_eq!(opened[0].subject, Subject::LinearIssue { issue: format!("schedule:trigger:{due}") });
    assert_eq!(block_on(connectors.stage("c1", &opened[0].subject, Stage::Coding)).as_deref(), Ok("a scheduled run has no Linear issue to move"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_steps_text_reads_when_the_run_was_due() {
    let step = node("talk", "Digest", NodeKind::Talk { prompt: "Cover {{trigger.due_at}} / {{trigger.expr}} / {{trigger.tz}}".into() });
    let (connectors, dir) = stored("schedule-fields", vec![flow(chain(cron(NINE, SP), vec![step]), "2026-11-16T10:00:00Z")]);
    let (opened, _) = check(&connectors, "2026-11-16T12:00:00Z");
    let prompt = opened[0].args.last().unwrap();
    assert!(prompt.contains(&format!("Cover {NINE_UTC} / {NINE} / {SP}")), "{prompt}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_time_that_comes_while_the_last_run_is_still_going_waits_for_it() {
    let (connectors, dir) = stored("schedule-hold", vec![opening("*/10 * * * *", "2026-11-16T11:55:00Z")]);
    check(&connectors, "2026-11-16T12:00:00Z");
    for at in ["2026-11-16T12:10:00Z", "2026-11-16T12:20:00Z", "2026-11-16T12:21:00Z"] {
        check_opens_none(&connectors, at);
    }
    end_turn(&connectors);
    check(&connectors, "2026-11-16T12:22:00Z");
    assert_eq!(dues(&connectors), [NINE_UTC, "2026-11-16T12:20:00+00:00"], "only the newest one missed");
    let _ = std::fs::remove_dir_all(dir);

    let (connectors, dir) = stored("schedule-hold-long", vec![opening("0 9 * * *", "2026-11-16T10:00:00Z")]);
    check(&connectors, "2026-11-16T12:00:00Z");
    check_opens_none(&connectors, "2026-11-17T12:30:00Z");
    end_turn(&connectors);
    check(&connectors, "2026-11-17T13:00:01Z");
    check(&connectors, "2026-11-18T12:00:00Z");
    assert_eq!(dues(&connectors), [NINE_UTC, "2026-11-18T12:00:00+00:00"], "over an hour late by the time that run ended");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_failed_save_or_claim_neither_loses_nor_doubles_a_run() {
    let storage = FaultyStorage::default();
    let save = |workflow: Connector| storage.save(&serde_json::to_vec(&Store { connectors: vec![workflow], ..Store::default() }).unwrap()).unwrap();
    save(ending(NINE, SP, "2026-11-16T10:00:00Z"));
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());
    storage.fail_claim.store(true, Ordering::SeqCst);
    assert_eq!(check(&connectors, "2026-11-16T12:00:00Z").1.as_deref(), Some("could not claim the fire: the database did not answer"));
    storage.fail_claim.store(false, Ordering::SeqCst);
    storage.fail_save.store(true, Ordering::SeqCst);
    let error = check(&connectors, "2026-11-16T12:01:00Z").1;
    assert!(error.as_deref().is_some_and(|e| e.contains("disk full")), "{error:?}");
    assert_eq!(dues(&connectors), Vec::<String>::new());
    assert!(storage.fires.lock().unwrap().is_empty(), "the claim of the failed save went back");
    storage.fail_save.store(false, Ordering::SeqCst);
    assert_eq!(check(&connectors, "2026-11-16T12:02:00Z").1, None);
    check(&connectors, "2026-11-16T12:03:00Z");
    assert_eq!(dues(&connectors), [NINE_UTC]);
    let restarted = Connectors::new(storage.clone(), "/bin/pinned".into());
    check(&restarted, "2026-11-16T12:04:00Z");
    assert_eq!(dues(&restarted), [NINE_UTC]);
}

#[test]
fn a_save_that_lands_while_a_check_claims_a_time_keeps_its_own_word() {
    let edits: [(&str, fn(&mut Connector)); 2] = [("turned off", |c| c.enabled = false), ("moved to ten", |c| c.graph = Some(chain(cron("0 10 * * 1-5", SP), vec![talk()])))];
    for (name, edit) in edits {
        let storage = FaultyStorage::default();
        storage.save(&serde_json::to_vec(&Store { connectors: vec![opening(NINE, "2026-11-16T10:00:00Z")], ..Store::default() }).unwrap()).unwrap();
        let connectors = std::sync::Arc::new(Connectors::new(storage.clone(), "/bin/pinned".into()));
        let app = connectors.clone();
        *storage.on_claim.lock().unwrap() = Some(Box::new(move || {
            let mut edited = opening(NINE, "");
            edit(&mut edited);
            app.save_connector(edited).unwrap();
        }));
        check_opens_none(&connectors, "2026-11-16T12:00:00Z");
        assert_eq!(dues(&connectors), Vec::<String>::new(), "{name}");
        assert!(storage.fires.lock().unwrap().is_empty(), "{name}: the claim went back");
    }
}

/// Runs that fail to save once, behind a saved workflow of `opening`.
fn runs_fail_once(expr: &str) -> (RunsFailOnce, Connectors) {
    let storage = RunsFailOnce::default();
    storage.save(&serde_json::to_vec(&Store { connectors: vec![ending(expr, SP, "2026-11-16T11:55:00Z")], ..Store::default() }).unwrap()).unwrap();
    let connectors = Connectors::new(storage.clone(), "/bin/pinned".into());
    let error = check(&connectors, "2026-11-16T12:00:00Z").1;
    assert!(error.as_deref().is_some_and(|e| e.contains("could not save the runs: disk full")), "{error:?}");
    assert_eq!(dues(&connectors), Vec::<String>::new());
    (storage, connectors)
}

#[test]
fn a_run_that_could_not_be_saved_starts_at_the_next_check_after_an_edit_or_a_restart_too() {
    let (_, connectors) = runs_fail_once(NINE);
    connectors.save_connector(Connector { instructions: "Read the news.".into(), graph: Some(chain(cron(NINE, SP), vec![talk(), stop()])), ..linear_connector() }).unwrap();
    assert_eq!(check(&connectors, "2026-11-16T12:01:00Z").1, None);
    assert_eq!(dues(&connectors), [NINE_UTC]);

    let (storage, _) = runs_fail_once(NINE);
    let restarted = Connectors::new(storage, "/bin/pinned".into());
    assert_eq!(check(&restarted, "2026-11-16T12:01:00Z").1, None);
    check(&restarted, "2026-11-16T12:02:00Z");
    assert_eq!(dues(&restarted), [NINE_UTC]);

    let (_, connectors) = runs_fail_once("*/10 * * * *");
    check(&connectors, "2026-11-16T12:10:00Z");
    assert_eq!(dues(&connectors), ["2026-11-16T12:10:00+00:00"], "a newer time takes the place of one that never started");

    let (_, connectors) = runs_fail_once(NINE);
    assert_eq!(
        check(&connectors, "2026-11-16T13:00:01Z").1.as_deref(),
        Some("workflow \"Resolve\": a scheduled run could not start within an hour of its time, so it was dropped")
    );
    assert_eq!(check(&connectors, "2026-11-16T13:00:02Z").1, None);
    assert_eq!(dues(&connectors), Vec::<String>::new());
}

#[test]
fn a_hub_and_a_runner_of_one_account_start_one_run_between_them() {
    let (hub, mut runner) = (FaultyStorage::default(), FaultyStorage::default());
    runner.fires = hub.fires.clone();
    let store = serde_json::to_vec(&Store { connectors: vec![ending(NINE, SP, "2026-11-16T10:00:00Z")], ..Store::default() }).unwrap();
    let both: Vec<Connectors> = [hub, runner]
        .into_iter()
        .map(|storage| {
            storage.save(&store).unwrap();
            Connectors::new(storage, "/bin/pinned".into())
        })
        .collect();
    for at in ["2026-11-16T12:00:00Z", "2026-11-16T12:01:00Z"] {
        for connectors in &both {
            assert_eq!(check(connectors, at).1, None);
        }
    }
    assert_eq!((dues(&both[0]).len(), dues(&both[1]).len()), (1, 0));
    for connectors in &both {
        check(connectors, "2026-11-17T12:00:00Z");
    }
    assert_eq!((dues(&both[0]).len(), dues(&both[1]).len()), (2, 0), "the one that lost the first moved past it");
}

#[test]
fn a_hubs_team_starts_nothing_on_a_schedule_and_its_settings_say_so() {
    let (connectors, dir) = stored("schedule-team", vec![ending(NINE, SP, "2026-11-16T10:00:00Z")]);
    assert!(connectors.get_settings().schedule_triggers, "a person's do start");
    connectors.set_admission(std::sync::Arc::new(TeamAdmission));
    assert!(!connectors.get_settings().schedule_triggers);
    check_opens_none(&connectors, "2026-11-16T12:00:00Z");
    assert_eq!(dues(&connectors), Vec::<String>::new());
    assert_eq!(on_disk(&dir)["connectors"][0]["since"], "2026-11-16T10:00:00Z");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_session_that_cannot_open_is_tried_again_within_the_hour_and_then_fails_where_the_app_shows_it() {
    let refuse = |_: Work| async { Err::<Option<Placement>, String>("no machine is connected".into()) };
    let (connectors, dir) = stored("schedule-open-late", vec![opening(NINE, "2026-11-16T10:00:00Z")]);
    check_with(&connectors, utc("2026-11-16T12:00:00Z"), refuse);
    let failed = connectors.failed_runs(Utc::now());
    assert_eq!(failed.len(), 1);
    assert_eq!(
        (failed[0].workflow.as_str(), failed[0].why.as_str()),
        ("c1", "could not open a session in /repo: no machine is connected; its scheduled time is more than an hour past, so nothing tries it again")
    );
    check_opens_none(&connectors, "2026-11-16T12:01:00Z");
    let _ = std::fs::remove_dir_all(dir);

    let now = Utc::now();
    let (connectors, dir) = stored("schedule-open-again", vec![opening("* * * * *", &(now - chrono::Duration::minutes(5)).to_rfc3339())]);
    let error = check_with(&connectors, now, refuse);
    assert!(error.as_deref().is_some_and(|e| e.ends_with("no machine is connected; the next check tries again")), "{error:?}");
    assert_eq!(connectors.runs.lock().unwrap()[0].status, Status::Running);
    let (opened, error) = check(&connectors, &(now + chrono::Duration::minutes(2)).to_rfc3339());
    assert_eq!((opened.len(), error), (1, None));
    assert_eq!(dues(&connectors).len(), 1, "the run that waited, and no second one");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_session_held_for_memory_keeps_its_run_until_a_machine_has_room() {
    let (connectors, dir) = stored("schedule-memory", vec![opening(NINE, "2026-11-16T10:00:00Z")]);
    let short = format!("mac has 1.0 GB of its 32.0 GB of memory free. {} 4.8 GB (15%)", crate::load::HELD_FOR_MEMORY);
    let error = check_with(&connectors, utc("2026-11-16T12:00:00Z"), |_| {
        let short = short.clone();
        async move { Err(short) }
    });
    assert!(error.as_deref().is_some_and(|e| e.contains("a session in /repo waits for free memory")), "{error:?}");
    assert_eq!(connectors.runs.lock().unwrap()[0].status, Status::Running);
    let (opened, error) = check(&connectors, "2026-11-16T14:00:00Z");
    assert_eq!((opened.len(), error), (1, None));
    assert_eq!(dues(&connectors), [NINE_UTC]);
    let _ = std::fs::remove_dir_all(dir);
}

const BOX_WAITS: &str = "Upstash Box: waiting for a yes before it opens a box for this";

/// A check at `at` whose sessions open only on a yes to a box, as the hub's do under Ask: how many opened, and the error.
fn check_asking(connectors: &Connectors, at: &str) -> (usize, Option<String>) {
    let opened = Mutex::new(0);
    let error = check_with(connectors, utc(at), |work| {
        let opened = &opened;
        async move {
            let Work::Run(run) = work else { panic!("not a session to open") };
            match connectors.box_grant("c1", &run.subject) {
                Some(true) => {
                    *opened.lock().unwrap() += 1;
                    Ok(Some(Placement { machine: "box".into(), tab: "t1".into() }))
                }
                Some(false) => Err("Upstash Box: you said no to a box for this, so none was opened".into()),
                None => {
                    connectors.ensure_box_ask("c1", &run.subject).await?;
                    Err(BOX_WAITS.into())
                }
            }
        }
    });
    (opened.into_inner().unwrap(), error)
}

fn asked(connectors: &Connectors) -> Vec<String> {
    connectors.get_settings().box_asks.iter().map(|ask| issue_of(&ask.subject).to_owned()).collect()
}

#[test]
fn a_run_that_asks_for_a_box_waits_for_the_answer_past_its_hour_and_a_late_yes_opens_it() {
    let (connectors, dir) = stored("schedule-box-yes", vec![opening(NINE, "2026-11-16T10:00:00Z")]);
    let first = format!("schedule:t:{}", utc("2026-11-16T12:00:00Z").timestamp());
    for at in ["2026-11-16T12:00:00Z", "2026-11-16T15:00:00Z", "2026-11-17T12:00:00Z"] {
        let (opened, error) = check_asking(&connectors, at);
        assert_eq!((opened, error.as_deref()), (0, Some(format!("could not open a session in /repo: {BOX_WAITS}; the next check tries again").as_str())), "{at}");
        assert_eq!(asked(&connectors), [first.as_str()], "{at}: one question, not one per scheduled time");
    }
    assert_eq!(connectors.runs.lock().unwrap()[0].status, Status::Running);
    connectors.answer_box(&connectors.get_settings().box_asks[0].id, true).unwrap();
    assert_eq!(check_asking(&connectors, "2026-11-17T18:00:00Z"), (1, None));
    assert_eq!(dues(&connectors), [NINE_UTC]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_run_that_ends_without_its_box_leaves_no_question_and_no_answer_behind() {
    let (connectors, dir) = stored("schedule-box-no", vec![opening(NINE, "2026-11-16T10:00:00Z")]);
    check_asking(&connectors, "2026-11-16T12:00:00Z");
    connectors.answer_box(&connectors.get_settings().box_asks[0].id, false).unwrap();
    check_asking(&connectors, "2026-11-16T15:00:00Z");
    assert!(connectors.failed_runs(Utc::now())[0].why.contains("you said no to a box for this"));
    let subject = connectors.runs.lock().unwrap()[0].subject.clone();
    assert_eq!(connectors.box_grant("c1", &subject), None);
    let _ = std::fs::remove_dir_all(dir);

    let (connectors, dir) = stored("schedule-box-off", vec![opening(NINE, "2026-11-16T10:00:00Z")]);
    check_asking(&connectors, "2026-11-16T12:00:00Z");
    assert_eq!(asked(&connectors).len(), 1);
    check_with(&connectors, utc("2026-11-16T15:00:00Z"), |_| async { Err("Upstash Box is off for workflows: choose a box permission in Connectors settings".into()) });
    assert!(connectors.failed_runs(Utc::now())[0].why.contains("Upstash Box is off for workflows"));
    assert_eq!(asked(&connectors), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(dir);
}
