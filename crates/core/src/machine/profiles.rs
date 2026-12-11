//! The machine side of worker profiles: U5's signed-out store and `profile_propose`, and U6's
//! `delegate_task` with `profile`.

use super::Machine;
use crate::delegate::{token_ok, Caller, Interaction, Origin, Request};
use crate::history;
use crate::method;
use crate::profiles::{ProfileAccess, WorkerProfile};
use crate::taste::{self, same_name, TasteScope, Tastes};
use crate::team_tools::ProfilePropose;

impl Machine {
    /// `Tastes::set_worker_profiles` on this machine's own tastes, for a signed-out app.
    pub fn set_local_worker_profiles(&self, project: Option<&str>, profiles: Vec<WorkerProfile>) -> Result<Tastes, String> {
        taste::change(self.orchestration_dir.as_deref(), |tastes| tastes.set_worker_profiles(project, profiles))
    }

    /// `delegate_task`'s request as the profile it names sets it up. The name is looked up in the
    /// caller's project's profiles, then the account's, then the method's built-in ones. The profile fills in the model, effort and
    /// tools the call leaves out, makes the worker read-only when it is, and puts its prompt ahead
    /// of the task. One another machine sent, already set up there, passes as it is. A replayed
    /// request answers with the task it started, so it names no profile its record does not have.
    pub(super) fn profile_request(&self, caller: &Caller, mut request: Request) -> Result<Request, String> {
        let Some(asked) = request.profile.clone() else { return Ok(request) };
        if caller.tab.as_deref().is_some_and(|tab| Origin::of_key(tab).is_some()) {
            return Ok(request);
        }
        if self.delegates.requested(&caller.key(), request.client_request_id.as_deref()).is_some() {
            request.profile = None;
            return Ok(request);
        }
        let cwd = match (&caller.tab, &caller.task) {
            (Some(tab), _) => self.tab(tab, |t| t.cwd.clone())?,
            (None, task) => {
                let id = task.as_deref().unwrap_or_default();
                self.delegates.lineage(id).ok_or_else(|| format!("no task {id}"))?.cwd
            }
        };
        let (profile, built_in) = self.worker_profile_resolved(&cwd, &asked)?;
        let name = profile.name.trim();
        // A model or effort the call names wins. One from the profile passes the call's own checks.
        if request.target.model.is_none() {
            if let Some(model_ref) = profile.model.as_ref() {
                if !token_ok(&model_ref.model) {
                    return Err(format!("{name}'s model {:?} is not a model id", model_ref.model));
                }
                let account_asked = request.target.account.is_some() || request.target.driver_kind.is_some();
                if built_in && !account_asked {
                    let caller_account = match &caller.tab {
                        Some(tab) => self.tab(tab, |t| t.account.clone()).ok(),
                        None => None,
                    };
                    let tastes = self.tastes();
                    let taste = tastes.resolve(&super::captain_scope(&history::project_of(&cwd)));
                    let limits = caller.tab.as_deref().and_then(|tab| self.caller_limits_from(&tastes, tab).ok()).unwrap_or_else(|| taste.limits());
                    let claude = self.claude_models();
                    let admits = |account: &crate::accounts::Account, model: &str| {
                        limits.admit(account, Some(model), request.target.effort.as_deref().or(profile.effort.as_deref()), &claude).is_ok()
                            && (!account.provider.spec().harness || limits.budget_cents == 0 || self.unpriced(model).is_none())
                    };
                    if let Some(account) = caller_account.as_ref().filter(|account| self.rung_runs_on(model_ref, account) && admits(account, &model_ref.model)) {
                        request.target.model = Some(model_ref.model.clone());
                        let _ = account;
                    } else if let Some(account) = self.reviewer_account(model_ref).filter(|account| admits(&account, &model_ref.model)) {
                        request.target.account = Some(account.id);
                        request.target.model = Some(model_ref.model.clone());
                    } else {
                        let fallback = taste.ladder.iter().filter(|rung| token_ok(&rung.model)).find_map(|rung| {
                            self.reviewer_account(rung)
                                .filter(|account| admits(&account, &rung.model))
                                .map(|account| (account.id, rung.model.clone()))
                        });
                        if let Some((account, model)) = fallback {
                            request.target.account = Some(account);
                            request.target.model = Some(model);
                        }
                    }
                } else {
                    request.target.model = Some(model_ref.model.clone());
                    if !account_asked && model_ref.provider.is_some() {
                        if let Some(account) = self.reviewer_account(model_ref) {
                            request.target.account = Some(account.id);
                        }
                    }
                }
            }
        }
        if request.target.effort.is_none() {
            request.target.effort.clone_from(&profile.effort);
            if let Some(effort) = request.target.effort.as_deref().filter(|effort| !token_ok(effort)) {
                return Err(format!("{name}'s effort {effort:?} is not an effort"));
            }
        }
        if profile.access == ProfileAccess::ReadOnly {
            request.interaction = Interaction::Plan;
        }
        if !profile.prompt.trim().is_empty() {
            request.task = format!("{}\n\n{}", profile.prompt.trim(), request.task);
        }
        if request.tools.is_empty() {
            request.tools.clone_from(&profile.tools);
        }
        request.profile = Some(profile.name.clone());
        Ok(request)
    }

    /// The worker profile named `asked` for a session in `cwd`: the project's first, then the
    /// account's, then the method's built-in ones.
    pub(super) fn worker_profile(&self, cwd: &std::path::Path, asked: &str) -> Result<WorkerProfile, String> {
        self.worker_profile_resolved(cwd, asked).map(|(profile, _)| profile)
    }

    fn worker_profile_resolved(&self, cwd: &std::path::Path, asked: &str) -> Result<(WorkerProfile, bool), String> {
        let tastes = self.tastes();
        let lists = &tastes.worker_profiles;
        let scope = super::captain_scope(&history::project_of(cwd));
        let built_in = method::profiles(&tastes.resolve(&scope));
        let own = match scope {
            TasteScope::Project { repo } => lists.projects.get(&repo).cloned().unwrap_or_default(),
            _ => vec![],
        };
        if let Some(profile) = own.iter().chain(&lists.account).find(|profile| same_name(&profile.name, asked)) {
            return Ok((profile.clone(), false));
        }
        if let Some(profile) = built_in.iter().find(|profile| same_name(&profile.name, asked)) {
            return Ok((profile.clone(), true));
        }
        let mut names: Vec<&str> = vec![];
        for profile in own.iter().chain(&lists.account).chain(&built_in) {
            if !names.iter().any(|name| same_name(name, &profile.name)) {
                names.push(profile.name.trim());
            }
        }
        Err(format!("no worker profile is named {asked:?}. The profiles here are {}. Nothing started.", names.join(", ")))
    }

    pub(super) fn profile_propose(&self, _tab: Option<&str>, _task: Option<&str>, _call: ProfilePropose) -> Result<String, String> {
        super::team::not_yet("profile_propose")
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::{delegate_task, git, limited_captain, placing_captain, placing_hub, started};
    use super::*;
    use crate::delegate::{parse_request, Access};
    use crate::taste::TastePatch;
    use crate::wire::HubCall;
    use serde_json::{json, Value};

    fn profiles(list: Value) -> Vec<WorkerProfile> {
        serde_json::from_value(list).unwrap()
    }

    fn status(m: &Machine, captain: &str, reply: &Value) -> Value {
        serde_json::from_str(&m.task_status(Some(captain.to_owned()), None, reply["taskId"].as_str().unwrap()).unwrap()).unwrap()
    }

    fn launched(dir: &std::path::Path, reply: &Value) -> Vec<String> {
        started(&dir.join("claude"), reply["tabId"].as_str().unwrap())
    }

    fn has(args: &[String], pair: [&str; 2]) -> bool {
        args.windows(2).any(|w| w == pair)
    }

    /// Gives the Captain's folder `app` the origin `github.com/acme/app`.
    fn in_acme_app(dir: &std::path::Path) {
        git(&dir.join("app"), &["init", "-q"]);
        git(&dir.join("app"), &["remote", "add", "origin", "https://github.com/acme/app.git"]);
    }

    #[test]
    fn a_captains_delegate_task_with_a_profile_runs_the_worker_as_the_profile_sets_it_up() {
        let (m, dir, captain) = limited_captain("profile-account", TastePatch::default());
        let scout = json!({ "name": "Scout", "model": { "model": "claude-haiku-5-5" }, "effort": "high", "prompt": "You map code.\nYou never edit it.", "tools": ["Read", "Grep"] });
        m.set_local_worker_profiles(None, profiles(json!([scout]))).unwrap();
        let reply = delegate_task(&m, &captain, json!({ "task": "Map the parser.", "title": "Parser", "profile": "  scout ", "target": { "providerInstanceId": "work" } }));
        let args = launched(&dir, &reply);
        assert!(has(&args, ["--model", "claude-haiku-5-5"]) && has(&args, ["--effort", "high"]), "{args:?}");
        assert!(args.iter().any(|arg| arg == "Parser\n\nGranted tools: Read, Grep.\n\nYou map code.\nYou never edit it.\n\nMap the parser."), "{args:?}");
        assert_eq!(status(&m, &captain, &reply)["profile"], "Scout", "the name as the profile stores it");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_room_seat_with_a_profile_runs_as_the_profile_and_is_named_after_it() {
        let (m, dir, captain) = limited_captain("profile-room", TastePatch { parallel: Some(2), ..TastePatch::default() });
        let scout = json!({ "name": "Scout", "model": { "model": "claude-haiku-5-5" }, "effort": "high", "prompt": "You map code.", "tools": ["Read", "Grep"] });
        m.set_local_worker_profiles(None, profiles(json!([scout]))).unwrap();
        let open = crate::team_tools::request("room_open", &json!({ "brief": "Fix the parser.", "seats": [{ "profile": "scout" }, { "name": "Beto" }] })).unwrap();
        let body: Value = serde_json::from_str(&m.team_tool(Some(&captain), None, open).unwrap()).unwrap();
        let seat = body["seats"].as_array().unwrap().iter().find(|seat| seat["name"] == "Scout").expect("the seat named after its profile").clone();
        let args = started(&dir.join("claude"), seat["tab"].as_str().unwrap());
        assert!(has(&args, ["--model", "claude-haiku-5-5"]) && has(&args, ["--effort", "high"]), "{args:?}");
        assert!(args.iter().any(|arg| arg.contains("You map code.\n\nYou sit in room")), "{args:?}");
        assert_eq!(m.delegates.get(seat["task"].as_str().unwrap()).unwrap().profile.as_deref(), Some("Scout"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_room_with_an_unknown_profile_opens_nothing() {
        let (m, dir, captain) = limited_captain("profile-room-unknown", TastePatch { parallel: Some(2), ..TastePatch::default() });
        let open = crate::team_tools::request("room_open", &json!({ "brief": "Fix the parser.", "seats": [{ "name": "Ana" }, { "name": "Beto", "profile": "ghost" }] })).unwrap();
        let refused = m.team_tool(Some(&captain), None, open).unwrap_err();
        assert!(refused.contains("no worker profile is named \"ghost\""), "{refused}");
        assert_eq!(m.delegates.working_in(&dir.join("app")), 0, "the seat that started is cancelled");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_room_seat_profile_is_refused_before_anything_starts_and_names_what_the_seat_needs() {
        let (m, dir, captain) = limited_captain("profile-room-names", TastePatch { parallel: Some(2), ..TastePatch::default() });
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "Scout" }, { "name": "a:b" }]))).unwrap();
        let refused = |seats: Value| m.team_tool(Some(&captain), None, crate::team_tools::request("room_open", &json!({ "brief": "Fix the parser.", "seats": seats })).unwrap()).unwrap_err();
        assert_eq!(refused(json!([{ "name": "Ana" }, {}])), "give each seat a name or a profile");
        assert!(refused(json!([{ "profile": "scout" }, { "profile": "Scout" }])).contains("give a name to each seat that shares a profile"));
        assert!(refused(json!([{ "name": "Ana" }, { "profile": "a:b" }])).starts_with("profile a:b's name cannot name a seat"));
        assert!(refused(json!([{ "name": "Ana" }, { "name": "Beto", "profile": "ghost" }])).contains("no worker profile is named \"ghost\""));
        assert_eq!(m.tabs.lock().unwrap().len(), 1, "no room tab and no seat started");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_model_and_effort_the_call_names_win_over_its_profiles() {
        let (m, dir, captain) = limited_captain("profile-call-wins", TastePatch::default());
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "scout", "model": { "model": "claude-haiku-5-5" }, "effort": "high", "tools": ["Read"] }]))).unwrap();
        let call = json!({ "task": "Map the parser.", "title": "Parser", "profile": "scout", "tools": ["Bash"], "target": { "providerInstanceId": "work", "model": "claude-sonnet-5-5", "options": { "effort": "low" } } });
        let reply = delegate_task(&m, &captain, call);
        let args = launched(&dir, &reply);
        assert!(has(&args, ["--model", "claude-sonnet-5-5"]) && has(&args, ["--effort", "low"]), "{args:?}");
        assert!(args.iter().any(|arg| arg == "Parser\n\nGranted tools: Bash.\n\nMap the parser."), "the call's tools too: {args:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_project_profile_wins_over_the_account_profile_of_the_same_name() {
        let (m, dir, captain) = limited_captain("profile-project", TastePatch::default());
        in_acme_app(&dir);
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "scout", "model": { "model": "claude-haiku-5-5" } }]))).unwrap();
        m.set_local_worker_profiles(Some("github.com/acme/app"), profiles(json!([{ "name": "Scout", "model": { "model": "claude-sonnet-5-5" } }]))).unwrap();
        let reply = delegate_task(&m, &captain, json!({ "task": "Map the parser.", "profile": "SCOUT", "target": { "providerInstanceId": "work" } }));
        let args = launched(&dir, &reply);
        assert!(has(&args, ["--model", "claude-sonnet-5-5"]), "{args:?}");
        assert_eq!(status(&m, &captain, &reply)["profile"], "Scout");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_unknown_or_only_proposed_profile_is_refused_with_the_names_and_starts_nothing() {
        let (m, dir, captain) = limited_captain("profile-unknown", TastePatch::default());
        let refused = |name: &str| m.start_delegate(Some(captain.clone()), None, None, parse_request(&json!({ "task": "Map the parser.", "profile": name })).unwrap()).unwrap_err();
        assert_eq!(refused("scout"), "no worker profile is named \"scout\". The profiles here are Explorer, Architect, Verifier. Nothing started.");
        in_acme_app(&dir);
        m.set_local_worker_profiles(Some("github.com/acme/app"), profiles(json!([{ "name": "fixer" }]))).unwrap();
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "scout" }, { "name": "Fixer" }]))).unwrap();
        m.propose_worker_profile(&captain, profiles(json!([{ "name": "tester" }])).remove(0)).unwrap();
        let names = "The profiles here are fixer, scout, Explorer, Architect, Verifier. Nothing started.";
        assert_eq!(refused("ghost"), format!("no worker profile is named \"ghost\". {names}"));
        assert_eq!(refused("tester"), format!("no worker profile is named \"tester\". {names}"), "a proposal is not the user's yet");
        assert!(m.delegates.records().is_empty() && m.delegates.working_for(&format!("tab:{captain}")) == 0 && m.state().workers == 0, "a refused call started a task");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_built_in_profiles_run_read_only_on_the_tastes_models_and_a_users_profile_of_the_same_name_wins() {
        let ladder = ["claude-haiku-5-5", "claude-sonnet-5-5", "claude-opus-5-5"].map(|model| crate::taste::ModelRef { provider: None, model: model.into() }).to_vec();
        let (m, dir, captain) = limited_captain("profile-built-in", TastePatch { ladder: Some(ladder), ..TastePatch::default() });
        let read_only = crate::delegate::claude_read_only_args();
        for (name, stored, model) in [("explorer", "Explorer", "claude-haiku-5-5"), ("Architect", "Architect", "claude-opus-5-5"), ("VERIFIER", "Verifier", "claude-sonnet-5-5")] {
            let reply = delegate_task(&m, &captain, json!({ "task": "Map the parser.", "title": "Parser", "profile": name, "target": { "providerInstanceId": "work" } }));
            let args = launched(&dir, &reply);
            assert!(has(&args, ["--model", model]) && args.windows(read_only.len()).any(|flags| flags == read_only), "{name}: {args:?}");
            assert!(args.iter().any(|arg| arg.starts_with("Parser\n\nGranted tools: Read, Grep, Glob.\n\nYou are ")), "{name}: {args:?}");
            let task = m.delegates.get(reply["taskId"].as_str().unwrap()).unwrap();
            assert_eq!(task.access, Access::ReadOnly, "{name}");
            assert_eq!(status(&m, &captain, &reply)["profile"], stored);
        }
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "explorer", "model": { "model": "claude-sonnet-5-5" }, "prompt": "You explore my way." }]))).unwrap();
        let reply = delegate_task(&m, &captain, json!({ "task": "Map the parser.", "title": "Parser", "profile": "Explorer", "target": { "providerInstanceId": "work" } }));
        let args = launched(&dir, &reply);
        assert!(has(&args, ["--model", "claude-sonnet-5-5"]) && args.iter().any(|arg| arg == "Parser\n\nYou explore my way.\n\nMap the parser."), "{args:?}");
        assert_eq!(status(&m, &captain, &reply)["profile"], "explorer");
        m.quit();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn explorer_on_the_default_ladder_falls_back_off_unrunnable_models_when_target_is_omitted() {
        let (m, dir, captain) = limited_captain("profile-explorer-default", TastePatch::default());
        m.delegates.limits().mark("claude", "You've hit your monthly spend limit", Some(super::super::unix_now() + 7 * 86_400), None);
        let work = m.accounts.get("work").unwrap();
        m.tab(&captain, |t| t.account = work).unwrap();
        let reply = delegate_task(&m, &captain, json!({ "task": "Map the parser.", "title": "Parser", "profile": "Explorer" }));
        let args = launched(&dir, &reply);
        assert!(!has(&args, ["--model", "glm-5.3"]), "must not send glm-5.3 to a Claude login account: {args:?}");
        assert!(has(&args, ["--model", "claude-sonnet-5-5"]), "falls back to the first runnable rung: {args:?}");
        let task = m.delegates.get(reply["taskId"].as_str().unwrap()).unwrap();
        assert_eq!((task.access, task.account.as_str()), (Access::ReadOnly, "work"));
        m.quit();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_read_only_profile_makes_a_read_only_worker_and_an_edit_profile_never_widens_access() {
        let (m, dir, captain) = limited_captain("profile-read-only", TastePatch::default());
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "reader", "access": "read_only" }, { "name": "editor", "access": "edit" }]))).unwrap();
        m.tab(&captain, |t| t.bypass = true).unwrap();
        assert_eq!(m.tab(&captain, |t| t.child_access(true)).unwrap(), Access::Full);
        let reply = delegate_task(&m, &captain, json!({ "task": "Read the parser.", "profile": "reader", "runtimeMode": "full-access", "target": { "providerInstanceId": "work" } }));
        assert_eq!(m.delegates.get(reply["taskId"].as_str().unwrap()).unwrap().access, Access::ReadOnly);
        let read_only = crate::delegate::claude_read_only_args();
        let args = launched(&dir, &reply);
        assert!(args.windows(read_only.len()).any(|flags| flags == read_only), "{args:?}");
        m.tab(&captain, |t| t.permission_mode = Some("plan".into())).unwrap();
        let reply = delegate_task(&m, &captain, json!({ "task": "Fix the parser.", "profile": "editor", "target": { "providerInstanceId": "work" } }));
        assert_eq!(m.delegates.get(reply["taskId"].as_str().unwrap()).unwrap().access, Access::ReadOnly, "an edit profile under a read-only Captain");
        m.quit();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_profile_worker_sent_to_another_machine_carries_what_the_profile_set_and_not_its_name() {
        let (m, dir, captain) = placing_captain("profile-remote");
        let calls = placing_hub(&m, vec![], &[]);
        let reader = json!({ "name": "Reader", "access": "read_only", "model": { "model": "claude-sonnet-5-5" }, "effort": "high", "prompt": "You read.", "tools": ["Read"] });
        m.set_local_worker_profiles(None, profiles(json!([reader]))).unwrap();
        let reply = delegate_task(&m, &captain, json!({ "task": "Map the parser.", "profile": "reader", "target": { "machine": "m-mini", "providerInstanceId": "work" } }));
        let sent = calls.lock().unwrap().iter().find_map(|call| match call {
            HubCall::Delegate { request, .. } => Some(serde_json::to_value(request).unwrap()),
            _ => None,
        });
        let sent = sent.expect("the worker went to the hub");
        assert_eq!(
            (&sent["target"]["model"], &sent["target"]["effort"], &sent["interaction"], &sent["task"], &sent["tools"], sent.get("profile")),
            (&json!("claude-sonnet-5-5"), &json!("high"), &json!("plan"), &json!("You read.\n\nMap the parser."), &json!(["Read"]), None)
        );
        assert_eq!(status(&m, &captain, &reply)["profile"], "Reader", "the machine that asked keeps the name");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_worker_another_machine_sent_with_a_profile_runs_as_sent_and_keeps_the_name() {
        let (m, dir, _captain) = limited_captain("profile-origin", TastePatch::default());
        in_acme_app(&dir);
        let origin = Origin {
            machine: "m-mac".into(),
            machine_name: "mac".into(),
            tab: "tab-7".into(),
            task: "task-mac".into(),
            access: Access::Auto,
            delegator: Default::default(),
            limits: Default::default(),
        };
        let request = parse_request(&json!({ "task": "You read.\n\nMap the parser.", "title": "Parser", "profile": "reader", "target": { "providerInstanceId": "work" } })).unwrap();
        let reply: Value = serde_json::from_str(&m.start_for_origin(origin, request, Some("https://github.com/acme/app.git".into()), None).unwrap()).unwrap();
        let args = launched(&dir, &reply);
        assert!(args.iter().any(|arg| arg == "Parser\n\nYou read.\n\nMap the parser."), "no profile here, and no second prompt: {args:?}");
        assert_eq!(m.delegates.get(reply["taskId"].as_str().unwrap()).unwrap().profile.as_deref(), Some("reader"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_replayed_delegate_task_with_a_profile_answers_its_task_after_the_profile_is_gone() {
        let (m, dir, captain) = limited_captain("profile-replay", TastePatch::default());
        m.set_local_worker_profiles(None, profiles(json!([{ "name": "Scout", "prompt": "You map code." }]))).unwrap();
        let call = json!({ "task": "Map the parser.", "profile": "scout", "clientRequestId": "req-1", "target": { "providerInstanceId": "work" } });
        let first = delegate_task(&m, &captain, call.clone());
        let _ = launched(&dir, &first);
        m.set_local_worker_profiles(None, vec![]).unwrap();
        let again = delegate_task(&m, &captain, call);
        assert_eq!((&again["taskId"], &again["profile"]), (&first["taskId"], &json!("Scout")));
        assert_eq!(m.delegates.working_for(&format!("tab:{captain}")), 1, "the replay started nothing");
        let plain = json!({ "task": "Read the parser.", "clientRequestId": "req-2", "target": { "providerInstanceId": "work" } });
        let first = delegate_task(&m, &captain, plain.clone());
        let _ = launched(&dir, &first);
        let mut named = plain;
        named["profile"] = json!("ghost");
        let again = delegate_task(&m, &captain, named);
        assert_eq!((&again["taskId"], again.get("profile")), (&first["taskId"], None), "a replay names no profile its task did not start with");
        assert_eq!(m.delegates.get(first["taskId"].as_str().unwrap()).unwrap().profile, None);
        let _ = std::fs::remove_dir_all(dir);
    }
}
