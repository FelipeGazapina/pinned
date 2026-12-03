//! Schedule triggers: each cron time starts one run, once, and a time too old starts none.
use super::change_tests::{on, since_of, Claims};
use super::*;

fn at(time: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(time).unwrap().with_timezone(&Utc)
}

fn cron(expr: &str, tz: &str) -> Value {
    json!({ "kind": "schedule", "schedule": { "kind": "cron", "expr": expr }, "tz": tz })
}

/// Workflow `id`, on since `since`, whose one trigger is `expr` in São Paulo (UTC-3).
fn scheduled(id: &str, expr: &str, since: &str) -> Connector {
    Connector { id: id.into(), name: "Standup notes".into(), since: since.into(), ..connector_with(cron(expr, "America/Sao_Paulo")) }
}

fn check_at(connectors: &Connectors, now: &str) -> (Vec<Run>, Option<String>) {
    let opened = Mutex::new(vec![]);
    let open = |work: Work| {
        if let Work::Run(run) = &work {
            opened.lock().unwrap().push(run.clone());
        }
        async { Ok::<(), String>(()) }
    };
    let check = block_on(connectors.check_once_at(at(now), &open));
    (opened.into_inner().unwrap(), check.error)
}

fn opened(connectors: &Connectors, now: &str) -> Vec<String> {
    let (runs, error) = check_at(connectors, now);
    assert_eq!(error, None);
    runs.into_iter().map(|run| run.input).collect()
}

const NINE: &str = "Scheduled run for 2026-12-03 09:00 -03:00 (cron 0 9 * * 1-5, America/Sao_Paulo).";

#[test]
fn a_cron_time_opens_one_session_when_it_comes() {
    let connectors = on(&Claims::default(), vec![scheduled("c1", "0 9 * * 1-5", "2026-12-02T12:00:00Z")], "lin-sched-one");
    assert_eq!(opened(&connectors, "2026-12-03T11:59:30Z"), Vec::<String>::new(), "a minute early");
    let (runs, error) = check_at(&connectors, "2026-12-03T12:00:20Z");
    assert_eq!(error, None);
    let [run] = &runs[..] else { panic!("{} runs", runs.len()) };
    let (prompt, flags) = run.args.split_last().unwrap();
    assert_eq!(*prompt, format!("Fix it.\n\n{NINE} {RUN_NOW_NOTE}"));
    assert!(flags[6].starts_with("--worktree=cron-202612030900-"), "{flags:?}");
    assert_eq!(flags[7..], ["--name", "Standup notes · 2026-12-03 09:00"]);
    assert!(is_scheduled(&run.subject) && run.connector == "c1");
    assert_eq!(block_on(connectors.stage("c1", &run.subject, Stage::Coding)), Ok("a scheduled run has no Linear issue to move".into()));
    assert_eq!(opened(&connectors, "2026-12-03T12:01:20Z"), Vec::<String>::new(), "the same time again");
    assert_eq!(opened(&connectors, "2026-12-04T12:00:05Z").len(), 1, "the next day's, while the first run is still open");
}

#[test]
fn times_missed_while_pinned_was_away_come_to_one_run_and_old_ones_to_none() {
    let away = on(&Claims::default(), vec![scheduled("c1", "*/10 * * * *", "2026-12-03T10:00:00Z")], "lin-sched-away");
    assert_eq!(opened(&away, "2026-12-03T12:34:00Z"), ["Scheduled run for 2026-12-03 09:30 -03:00 (cron */10 * * * *, America/Sao_Paulo)."]);
    assert_eq!(opened(&away, "2026-12-03T12:35:00Z"), Vec::<String>::new());
    let late = on(&Claims::default(), vec![scheduled("c1", "0 9 * * 1-5", "2026-12-02T12:00:30Z")], "lin-sched-late");
    assert_eq!(opened(&late, "2026-12-03T13:00:01Z"), Vec::<String>::new(), "an hour late");
}

#[test]
fn a_workflow_that_is_off_runs_nothing() {
    let off = Connector { enabled: false, ..scheduled("c1", "0 9 * * 1-5", "2026-12-02T12:00:00Z") };
    assert_eq!(opened(&on(&Claims::default(), vec![off], "lin-sched-off"), "2026-12-03T12:00:20Z"), Vec::<String>::new());
}

#[test]
fn two_pollers_of_one_account_run_a_time_once() {
    let claims = Claims::default();
    let workflow = scheduled("c1", "0 9 * * 1-5", "2026-12-02T12:00:00Z");
    let first = on(&claims, vec![workflow.clone()], "lin-sched-two");
    let second = on(&claims, vec![workflow], "lin-sched-two");
    assert_eq!(opened(&first, "2026-12-03T12:00:20Z"), [NINE]);
    assert_eq!(opened(&second, "2026-12-03T12:00:21Z"), Vec::<String>::new());
}

#[test]
fn a_time_whose_save_failed_runs_at_the_next_check() {
    let claims = Claims::default();
    let connectors = on(&claims, vec![scheduled("c1", "0 9 * * 1-5", "2026-12-02T12:00:00Z")], "lin-sched-save");
    claims.fail_save.store(true, Ordering::SeqCst);
    let (runs, error) = check_at(&connectors, "2026-12-03T12:00:20Z");
    assert_eq!((runs.len(), error.as_deref()), (0, Some("the disk is full")));
    claims.fail_save.store(false, Ordering::SeqCst);
    assert_eq!(opened(&connectors, "2026-12-03T12:01:20Z"), [NINE]);
}

#[test]
fn a_schedule_counts_from_when_it_was_turned_on_or_changed_and_other_edits_keep_it() {
    let long_ago = "2026-01-01T00:00:00Z";
    let connectors = on(&Claims::default(), vec![scheduled("c1", "0 9 * * 1-5", long_ago)], "lin-sched-edit");
    let stored = || connectors.store.lock().unwrap().connectors[0].clone();
    connectors.save_connector(Connector { name: "Renamed".into(), ..stored() }).unwrap();
    assert_eq!(since_of(&connectors, "c1"), at(long_ago), "a new name");
    let before = Utc::now();
    connectors.save_connector(Connector { trigger: connector_with(cron("0 10 * * 1-5", "America/Sao_Paulo")).trigger, ..stored() }).unwrap();
    let changed = since_of(&connectors, "c1");
    assert!(changed >= before, "a new cron");
    connectors.save_connector(Connector { enabled: false, ..stored() }).unwrap();
    assert_eq!(since_of(&connectors, "c1"), changed, "turned off");
    connectors.save_connector(Connector { enabled: true, ..stored() }).unwrap();
    assert!(since_of(&connectors, "c1") > changed, "turned on");
}

/// One check now, where every open answers `answer`: the subjects of the runs it tried to open.
fn check_now(connectors: &Connectors, answer: Result<(), String>) -> (Vec<Subject>, Option<String>) {
    let tried = Mutex::new(vec![]);
    let open = |work: Work| {
        if let Work::Run(run) = &work {
            tried.lock().unwrap().push(run.subject.clone());
        }
        let answer = answer.clone();
        async { answer }
    };
    let check = block_on(connectors.check_once(&open));
    (tried.into_inner().unwrap(), check.error)
}

#[test]
fn a_time_no_machine_could_open_is_tried_again_and_later_times_wait_for_it() {
    let since = (Utc::now() - chrono::Duration::minutes(3)).to_rfc3339();
    for (name, workflow) in [("single", scheduled("c1", "* * * * *", &since)), ("graph", Connector { id: "c1".into(), since: since.clone(), ..every_minute_and_never() })] {
        let connectors = on(&Claims::default(), vec![workflow], &format!("lin-sched-offline-{name}"));
        let (first, error) = check_now(&connectors, Err("no machine of the account is online".into()));
        assert!(error.unwrap().contains("the next check tries again"), "{name}");
        for trigger in ["trigger", "day"] {
            connectors.store.lock().unwrap().connectors[0].set_since_for(trigger, since.clone());
        }
        let (second, error) = check_now(&connectors, Ok(()));
        assert_eq!((second, error), (first, None), "{name}");
        assert_eq!(connectors.store.lock().unwrap().connectors[0].handled, Vec::<String>::new(), "{name}: a time leaves no key behind");
    }
}

#[test]
fn a_time_no_machine_opened_within_an_hour_ends() {
    let connectors = on(&Claims::default(), vec![scheduled("c1", "0 9 * * 1-5", "2025-12-02T12:00:00Z")], "lin-sched-expired");
    let tried = Mutex::new(0);
    let open = |_: Work| {
        *tried.lock().unwrap() += 1;
        async { Err::<(), String>("no machine of the account is online".into()) }
    };
    let check = block_on(connectors.check_once_at(at("2025-12-03T12:00:20Z"), &open));
    assert_eq!(check.error.as_deref(), Some("could not open a session in /repo: no machine of the account is online"));
    block_on(connectors.check_once_at(at("2025-12-03T12:01:20Z"), &open));
    assert_eq!(*tried.lock().unwrap(), 1);
}

#[test]
fn a_start_queued_for_over_an_hour_is_dropped() {
    let mut workflow = scheduled("c1", "0 9 * * 1-5", "2026-12-03T12:00:20Z");
    let subject = Subject::LinearIssue { issue: format!("schedule:c1:trigger:{}", at("2026-12-03T12:00:00Z").timestamp()) };
    workflow.pending_starts.push(PendingStart { id: "waits".into(), subject, input: json!({ "kind": "scheduled", "id": "waits", "at": "", "cron": "", "tz": "" }), entry: NodeId("trigger".into()), issue_seed: None, fire: None, queued_at: "2026-12-03T12:00:20Z".into() });
    let connectors = on(&Claims::default(), vec![workflow], "lin-sched-queued");
    assert_eq!(opened(&connectors, "2026-12-03T13:00:00Z"), Vec::<String>::new());
    assert!(connectors.store.lock().unwrap().connectors[0].pending_starts.is_empty());
}

/// A graph two triggers start: `day` opens "Plan the day.", `night` opens "Close the day.".
fn two_schedules() -> Connector {
    two("0 9 * * *", "0 18 * * *")
}

fn every_minute_and_never() -> Connector {
    two("* * * * *", "0 0 30 2 *")
}

fn two(day: &str, night: &str) -> Connector {
    let watch = |expr: &str| serde_json::from_value::<Watch>(cron(expr, "UTC")).unwrap();
    let session = |prompt: &str| NodeKind::Session(SessionSetup { prompt: prompt.into(), ..SessionSetup::default() });
    let graph = Graph {
        nodes: vec![
            node("day", "Morning", NodeKind::Trigger { watch: watch(day) }),
            node("night", "Evening", NodeKind::Trigger { watch: watch(night) }),
            node("plan", "Plan", session("Plan the day.")),
            node("close", "Close", session("Close the day.")),
        ],
        edges: vec![edge("day", "out", "plan"), edge("night", "out", "close")],
    };
    Connector { graph: Some(graph), since: "2026-12-03T00:00:00Z".into(), ..connector_with(cron("0 9 * * *", "UTC")) }
}

#[test]
fn each_schedule_of_a_workflow_starts_the_steps_after_it() {
    let connectors = on(&Claims::default(), vec![two_schedules()], "lin-sched-graph");
    let prompts = |now: &str| -> Vec<String> { check_at(&connectors, now).0.into_iter().map(|run| run.args.last().unwrap().clone()).collect() };
    let morning = prompts("2026-12-03T09:00:10Z");
    assert!(morning.len() == 1 && morning[0].ends_with("Plan the day."), "{morning:?}");
    let evening = prompts("2026-12-03T18:00:10Z");
    assert!(evening.len() == 1 && evening[0].ends_with("Close the day."), "{evening:?}");
}

#[test]
fn a_save_names_the_schedules_it_would_start() {
    let stored = scheduled("c1", "0 9 * * 1-5", "2026-12-02T12:00:00Z");
    let connectors = on(&Claims::default(), vec![stored.clone(), Connector { id: "c2".into(), enabled: false, ..stored.clone() }], "lin-sched-names");
    let nine = vec!["cron 0 9 * * 1-5 (America/Sao_Paulo)".to_owned()];
    assert_eq!(connectors.schedules_started(&Connector { name: "Renamed".into(), ..stored.clone() }), Vec::<String>::new(), "it runs already");
    assert_eq!(connectors.schedules_started(&Connector { id: String::new(), ..stored.clone() }), nine, "a new workflow");
    assert_eq!(connectors.schedules_started(&Connector { id: "c2".into(), ..stored.clone() }), nine, "turned on");
    assert_eq!(connectors.schedules_started(&Connector { id: String::new(), enabled: false, ..stored }), Vec::<String>::new(), "saved off");
    assert_eq!(connectors.schedules_started(&Connector { id: String::new(), ..two_schedules() }), ["cron 0 9 * * * (UTC)", "cron 0 18 * * * (UTC)"]);
    let one = Connector { id: "c3".into(), ..connector_with(cron("0 9 * * *", "UTC")) };
    let connectors = on(&Claims::default(), vec![one], "lin-sched-twice");
    assert_eq!(connectors.schedules_started(&Connector { id: "c3".into(), ..two("0 9 * * *", "0 9 * * *") }), ["cron 0 9 * * * (UTC)"], "a second start at the same times");
}
