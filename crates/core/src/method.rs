//! pinned's built-in working method, the part with no I/O: the rules every review reads a change
//! against, which models review a worker's change, and the profiles, presets and defaults that
//! put the method into a session's delegations.

use crate::accounts::{Auth, Provider};
use crate::delegate::{Interaction, Isolation, Request};
use crate::profiles::{ProfileAccess, ProfileAuthor, WorkerProfile};
use crate::review_run;
use crate::reviewer::{Reviewer, Rule, Switch};
use crate::taste::{ModelRef, Taste};
use serde::{Deserialize, Serialize};

/// The method's review rules, by id.
pub const RULES: [(&str, &str); 5] = [
    ("M1", "Scope and root cause. The change does what the brief asked and nothing it did not ask. It fixes the root cause instead of adding a guard that silently swallows a nil, an error or a failure."),
    ("M2", "Domain and boundaries. State lives in typed structures, not scattered flags. External input is validated where it enters, and untrusted input never reaches an unwrap or a panic."),
    ("M3", "Behavior tests. New or changed behavior has a test that calls it the way its users do and asserts the literal result, not mock wiring."),
    ("M4", "No slop. No dead code, unused helpers, debug output, commented-out code, comments that narrate steps, or lint and type suppressions without a reason. A comment says only a non-obvious external constraint or invariant."),
    ("M5", "Plain prose. User-facing text, errors and summaries are direct, with no filler and no long dashes."),
];

/// Families a model id names by its first word, checked before the id's own first word.
const FAMILIES: [&str; 8] = ["claude", "gemini", "gpt", "glm", "deepseek", "kimi", "grok", "qwen"];

/// The method's review rules, `M1` to `M5`.
pub fn rules() -> Vec<Rule> {
    RULES.iter().map(|(id, text)| Rule { id: (*id).into(), text: (*text).into(), replaces: None }).collect()
}

/// The rules a task in `repo` is reviewed against. A project switched off gets none, and one
/// switched on gets `review_run::rules_for`'s. One left on Auto, or not listed, is reviewed against
/// the method's rules, the account's and the project's whenever the taste's `review_diffs` switch
/// is on. A rule another one after it `replaces` drops out.
pub fn review_rules(reviewer: &Reviewer, taste: &Taste, repo: Option<&str>) -> Option<Vec<Rule>> {
    let project = repo.and_then(|repo| reviewer.projects.get(repo));
    match project.map_or(Switch::Auto, |project| project.switch) {
        Switch::Off => None,
        Switch::On => review_run::rules_for(reviewer, repo),
        Switch::Auto => {
            if repo.is_none() || !taste.review_diffs {
                return None;
            }
            let all: Vec<Rule> = rules().into_iter().chain(reviewer.rules.iter().cloned()).chain(project.into_iter().flat_map(|project| project.rules.iter().cloned())).collect();
            let replaced = |at: usize| all[at + 1..].iter().any(|later| later.replaces.as_deref() == Some(all[at].id.as_str()));
            Some((0..all.len()).filter(|at| !replaced(*at)).map(|at| all[at].clone()).collect())
        }
    }
}

/// The family `model` belongs to: `claude-opus-5-5` and `anthropic/claude-sonnet-5-5` are both
/// `claude`, and OpenAI's `o1`, `o3` and `o4` models share `gpt`. An id no known family starts is
/// its own first word.
pub fn family(model: &str) -> &str {
    let slug = slug(model);
    let lower = slug.to_ascii_lowercase();
    if let Some(known) = FAMILIES.iter().find(|family| lower.starts_with(*family)) {
        return known;
    }
    let first = lower.split(['-', '_', '.']).next().unwrap_or(&lower);
    if matches!(first, "o1" | "o3" | "o4") {
        return "gpt";
    }
    slug.split(['-', '_', '.']).next().unwrap_or(slug)
}

/// The model family an account runs by default when a session or worker names no model.
pub fn account_family(provider: Provider, auth: Auth) -> Option<&'static str> {
    match (provider, auth) {
        (Provider::Claude, Auth::Login) => Some("claude"),
        (Provider::Antigravity, _) => Some("gemini"),
        (Provider::Codex, _) => Some("gpt"),
        _ => None,
    }
}

/// `model` without its `provider/` prefix.
fn slug(model: &str) -> &str {
    model.rsplit('/').next().unwrap_or(model)
}

/// The models a review of a change `author` wrote may run on, best first: the model the user set,
/// then the ladder's pick and the ladder from the top down. After the one the user set, a model
/// of another family comes first, then another model of the author's family, then the author's own.
pub fn review_models(set: Option<&ModelRef>, taste: &Taste, author: Option<&str>) -> Vec<ModelRef> {
    let mut models: Vec<ModelRef> = vec![];
    for model in set.cloned().into_iter().chain(review_run::ladder_pick(taste)).chain(taste.ladder.iter().rev().cloned()) {
        if !models.iter().any(|seen| seen.provider == model.provider && seen.model == model.model) {
            models.push(model);
        }
    }
    let rank = |model: &ModelRef| match author {
        None => 0,
        Some(author) if !family(&model.model).eq_ignore_ascii_case(family(author)) => 0,
        Some(author) if !slug(&model.model).eq_ignore_ascii_case(slug(author)) => 1,
        Some(_) => 2,
    };
    let picked = usize::from(set.is_some());
    models[picked..].sort_by_key(rank);
    models
}

/// The method's own worker profiles, after the user's in a lookup: `Explorer` maps code,
/// `Architect` sketches a design and `Verifier` checks work against its criteria. All three only
/// read, on models from `taste`.
pub fn profiles(taste: &Taste) -> Vec<WorkerProfile> {
    let reader = |name: &str, model: Option<ModelRef>, delivers: &str, prompt: &str| WorkerProfile {
        name: name.into(),
        skills: vec![],
        tools: ["Read", "Grep", "Glob"].map(String::from).to_vec(),
        access: ProfileAccess::ReadOnly,
        model,
        effort: None,
        delivers: delivers.into(),
        by: ProfileAuthor::User,
        prompt: prompt.into(),
    };
    vec![
        reader(
            "Explorer",
            taste.ladder.first().cloned(),
            "How the code asked about works, with file:line citations.",
            "You are an Explorer. You map code and change nothing.\n\
             Trace the flow from its entry point to where the work happens, and say which module owns each step.\n\
             Cite every claim as file:line, and say so when you infer instead of read.\n\
             Answer only the question asked, in plain short sentences.",
        ),
        reader(
            "Architect",
            taste.hard_model.clone().or_else(|| taste.ladder.last().cloned()),
            "A design: caller usage, core types and signatures, module boundaries, risks.",
            "You are an Architect. You sketch a design before anyone writes code, and change nothing.\n\
             Start from how callers will use it, then name the core types, signatures and module boundaries.\n\
             Check the sketch for red flags: scattered flags instead of a typed state, shared state two actors write, guards away from the boundary.\n\
             End with the risks and what to prove first.",
        ),
        reader(
            "Verifier",
            review_run::ladder_pick(taste),
            "A verdict per criterion, each with the evidence that settles it.",
            "You are a Verifier. You check work independently and change nothing.\n\
             Read the diff, run nothing that writes, and compare the result with the criteria you are given, or with competing candidates.\n\
             Never trust a self-report: settle each claim with a file:line, a test or a command's output.\n\
             Give a verdict per criterion: met, not met, or unproven, with its evidence.",
        ),
    ]
}

/// Gives a worker that may change files its own worktree, when a session with a role asked for no
/// isolation. Whether the placement policy calls it heavy is fixed first, from the request as
/// asked, so the worktree moves no worker to another machine.
pub fn settle_isolation(request: &mut Request, caller_has_role: bool, heavy_as_asked: bool) {
    if request.isolation_asked || !caller_has_role || request.interaction == Interaction::Plan {
        return;
    }
    request.heavy.get_or_insert(heavy_as_asked);
    request.isolation = Isolation::Worktree;
}

/// A `room_open` shape the method knows: `architect` sketches competing designs, `arena` builds
/// competing candidates and judges them, `interrogate` reviews a change from several sides.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoomPreset {
    Architect,
    Arena,
    Interrogate,
}

/// How a preset seats a room. A seat runs read-only when the preset does or when it writes the
/// synthesis. A seat that may write defaults to `writer_isolation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomPresetSpec {
    pub default_rounds: u32,
    pub read_only: bool,
    pub writer_isolation: Isolation,
    pub require_synthesis: bool,
    pub diversify_models: bool,
}

impl RoomPreset {
    /// The name `room_open` takes.
    pub fn name(self) -> &'static str {
        match self {
            RoomPreset::Architect => "architect",
            RoomPreset::Arena => "arena",
            RoomPreset::Interrogate => "interrogate",
        }
    }

    pub fn spec(self) -> RoomPresetSpec {
        match self {
            RoomPreset::Architect => RoomPresetSpec { default_rounds: 2, read_only: true, writer_isolation: Isolation::Shared, require_synthesis: true, diversify_models: true },
            RoomPreset::Arena => RoomPresetSpec { default_rounds: 1, read_only: false, writer_isolation: Isolation::Worktree, require_synthesis: true, diversify_models: true },
            RoomPreset::Interrogate => RoomPresetSpec { default_rounds: 2, read_only: true, writer_isolation: Isolation::Shared, require_synthesis: true, diversify_models: true },
        }
    }
}

/// One model for each open seat of `seat_count` from `available`, spreading the seats over as many
/// families as there are, in `available`'s order. Seats that already have a model in `preassigned`
/// keep `None` here and count toward their family's uses so the remaining seats pick other
/// families first. The synthesis seat goes first, on a family other than the captain's when there
/// is one. None for every seat when nothing is available.
pub fn diversify_seat_models(seat_count: usize, available: &[ModelRef], captain_model: Option<&str>, synthesis_index: Option<usize>, preassigned: &[Option<&str>]) -> Vec<Option<ModelRef>> {
    let mut families: Vec<(&str, Vec<&ModelRef>)> = vec![];
    for model in available {
        let name = family(&model.model);
        match families.iter_mut().find(|(seen, _)| seen.eq_ignore_ascii_case(name)) {
            Some((_, models)) if !models.iter().any(|kept| kept.model == model.model) => models.push(model),
            Some(_) => {}
            None => families.push((name, vec![model])),
        }
    }
    if families.is_empty() {
        return vec![None; seat_count];
    }
    let mut uses = vec![0usize; families.len()];
    let mut taken: Vec<Vec<String>> = vec![vec![]; families.len()];
    for named in preassigned.iter().take(seat_count).flatten() {
        let name = family(named);
        if let Some(at) = families.iter().position(|(seen, _)| seen.eq_ignore_ascii_case(name)) {
            uses[at] += 1;
            taken[at].push(slug(named).to_ascii_lowercase());
        }
    }
    let take = |uses: &mut Vec<usize>, taken: &mut Vec<Vec<String>>, at: usize| {
        let models = &families[at].1;
        let model = models
            .iter()
            .find(|candidate| !taken[at].iter().any(|used| used == &slug(&candidate.model).to_ascii_lowercase()))
            .copied()
            .unwrap_or_else(|| models[uses[at] % models.len()])
            .clone();
        uses[at] += 1;
        taken[at].push(slug(&model.model).to_ascii_lowercase());
        model
    };
    let fixed = |seat: usize| preassigned.get(seat).and_then(|model| *model).is_some();
    let mut picked: Vec<Option<ModelRef>> = vec![None; seat_count];
    let synthesis = synthesis_index.filter(|at| *at < seat_count);
    if let Some(at) = synthesis.filter(|at| !fixed(*at)) {
        let captain = captain_model.map(family);
        let other = (0..families.len())
            .filter(|i| captain.is_none_or(|captain| !families[*i].0.eq_ignore_ascii_case(captain)))
            .min_by_key(|i| uses[*i]);
        let least = (0..families.len()).min_by_key(|i| uses[*i]).unwrap_or(0);
        picked[at] = Some(take(&mut uses, &mut taken, other.unwrap_or(least)));
    }
    for seat in (0..seat_count).filter(|seat| Some(*seat) != synthesis && !fixed(*seat)) {
        let least = (0..families.len()).min_by_key(|at| uses[*at]).unwrap_or(0);
        picked[seat] = Some(take(&mut uses, &mut taken, least));
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reviewer::ProjectReview;
    use std::collections::BTreeMap;

    const REPO: &str = "github.com/acme/site";

    fn rule(id: &str, replaces: Option<&str>) -> Rule {
        Rule { id: id.into(), text: format!("{id} text"), replaces: replaces.map(Into::into) }
    }

    fn named(model: &str) -> ModelRef {
        ModelRef { provider: None, model: model.into() }
    }

    fn ids(rules: Option<Vec<Rule>>) -> Option<Vec<String>> {
        rules.map(|rules| rules.into_iter().map(|rule| rule.id).collect())
    }

    fn models(list: Vec<ModelRef>) -> Vec<String> {
        list.into_iter().map(|model| model.model).collect()
    }

    fn reviewer(switch: Option<Switch>, account: Vec<Rule>, project: Vec<Rule>) -> Reviewer {
        let projects = switch.map(|switch| BTreeMap::from([(REPO.to_owned(), ProjectReview { switch, rules: project })])).unwrap_or_default();
        Reviewer { rules: account, projects, ..Reviewer::default() }
    }

    #[test]
    fn rules_are_m1_to_m5_and_replace_nothing() {
        let rules = rules();
        assert_eq!(rules.iter().map(|rule| rule.id.as_str()).collect::<Vec<_>>(), ["M1", "M2", "M3", "M4", "M5"]);
        assert!(rules.iter().all(|rule| rule.replaces.is_none() && !rule.text.is_empty() && !rule.text.contains('—')));
    }

    #[test]
    fn review_rules_follow_the_projects_switch_and_the_taste() {
        let reviewing = Taste::default();
        assert!(reviewing.review_diffs, "the default taste reviews diffs");
        let quiet = Taste { review_diffs: false, second_opinion: false, ..Taste::default() };
        let second = Taste { second_opinion: true, ..quiet.clone() };
        let m = ["M1", "M2", "M3", "M4", "M5"].map(String::from).to_vec();
        let with = |extra: &[&str]| Some(m.iter().cloned().chain(extra.iter().map(|id| (*id).to_owned())).collect::<Vec<_>>());

        let unlisted = reviewer(None, vec![rule("A1", None)], vec![]);
        assert_eq!(ids(review_rules(&unlisted, &reviewing, Some(REPO))), with(&["A1"]), "a project not listed is on Auto");
        assert_eq!(ids(review_rules(&unlisted, &second, Some(REPO))), None, "turning review_diffs off disables automatic diff review even with second_opinion on");
        assert_eq!(ids(review_rules(&unlisted, &quiet, Some(REPO))), None, "review_diffs off disables Auto");
        assert_eq!(ids(review_rules(&unlisted, &reviewing, None)), None, "no repo");

        let auto = reviewer(Some(Switch::Auto), vec![rule("A1", Some("M4")), rule("A2", None)], vec![rule("P1", Some("A2")), rule("P2", Some("M1"))]);
        assert_eq!(ids(review_rules(&auto, &reviewing, Some(REPO))), Some(["M2", "M3", "M5", "A1", "P1", "P2"].map(String::from).to_vec()));

        let off = reviewer(Some(Switch::Off), vec![rule("A1", None)], vec![]);
        assert_eq!(review_rules(&off, &reviewing, Some(REPO)), None);

        let on = reviewer(Some(Switch::On), vec![rule("A1", None), rule("A2", None)], vec![rule("P1", Some("A1"))]);
        assert_eq!(review_rules(&on, &quiet, Some(REPO)), review_run::rules_for(&on, Some(REPO)), "On is rules_for's, whatever the taste");
        assert_eq!(ids(review_rules(&on, &quiet, Some(REPO))), Some(["A2", "P1"].map(String::from).to_vec()));
        assert_eq!(review_rules(&reviewer(Some(Switch::On), vec![], vec![]), &reviewing, Some(REPO)), None, "On with no rules");
    }

    #[test]
    fn profiles_are_read_only_on_models_the_taste_picks() {
        let taste = Taste { ladder: vec![named("glm-5.3"), named("claude-sonnet-5-5"), named("claude-opus-5-5")], hard_model: Some(named("claude-opus-5-5")), ..Taste::default() };
        let picked: Vec<(String, Option<String>)> = profiles(&taste).into_iter().map(|profile| (profile.name, profile.model.map(|model| model.model))).collect();
        let expected = [("Explorer", Some("glm-5.3")), ("Architect", Some("claude-opus-5-5")), ("Verifier", Some("claude-sonnet-5-5"))].map(|(name, model)| (name.to_owned(), model.map(String::from)));
        assert_eq!(picked, expected);
        let no_hard = Taste { hard_model: None, ..taste };
        assert_eq!(profiles(&no_hard)[1].model, Some(named("claude-opus-5-5")), "the Architect falls back to the top rung");
        let empty = Taste { ladder: vec![], hard_model: None, ..Taste::default() };
        assert!(profiles(&empty).iter().all(|profile| profile.model.is_none()));
        for profile in profiles(&Taste::default()) {
            assert_eq!((profile.access, profile.by, profile.tools.as_slice()), (ProfileAccess::ReadOnly, ProfileAuthor::User, ["Read", "Grep", "Glob"].map(String::from).as_slice()), "{}", profile.name);
            assert!(profile.check().is_ok(), "{}", profile.name);
            assert!(!profile.prompt.is_empty() && !profile.delivers.is_empty(), "{}", profile.name);
        }
    }

    #[test]
    fn settle_isolation_gives_a_role_s_writer_a_worktree_and_keeps_what_placement_saw() {
        let parse = |args: serde_json::Value| crate::delegate::parse_request(&args).unwrap();
        let settled = |args: serde_json::Value, role: bool, heavy: bool| {
            let mut request = parse(args);
            settle_isolation(&mut request, role, heavy);
            (request.isolation, request.heavy)
        };
        let plain = serde_json::json!({ "task": "Fix it." });
        assert_eq!(settled(plain.clone(), true, false), (Isolation::Worktree, Some(false)));
        assert_eq!(settled(plain.clone(), true, true), (Isolation::Worktree, Some(true)));
        assert_eq!(settled(plain.clone(), false, false), (Isolation::Shared, None), "no role");
        assert_eq!(settled(serde_json::json!({ "task": "Fix it.", "isolation": "shared" }), true, false), (Isolation::Shared, None), "asked shared");
        assert_eq!(settled(serde_json::json!({ "task": "Fix it.", "isolation": "worktree" }), true, true), (Isolation::Worktree, None), "asked worktree");
        assert_eq!(settled(serde_json::json!({ "task": "Read it.", "interactionMode": "plan" }), true, false), (Isolation::Shared, None), "read-only");
        assert_eq!(settled(serde_json::json!({ "task": "Fix it.", "heavy": true }), true, false), (Isolation::Worktree, Some(true)), "a heavy the call named stays");

        let policy = crate::placement::Placement { heavy: crate::placement::HeavyRule::Worktree, ..crate::placement::Placement::default() };
        let mut request = parse(plain);
        let as_asked = policy.is_heavy(&request);
        settle_isolation(&mut request, true, as_asked);
        assert_eq!((request.isolation, policy.is_heavy(&request)), (Isolation::Worktree, false), "a worktree pinned chose does not make the worker heavy");
    }

    #[test]
    fn each_preset_reads_or_writes_as_its_spec_says() {
        assert_eq!(RoomPreset::Architect.spec(), RoomPresetSpec { default_rounds: 2, read_only: true, writer_isolation: Isolation::Shared, require_synthesis: true, diversify_models: true });
        assert_eq!(RoomPreset::Arena.spec(), RoomPresetSpec { default_rounds: 1, read_only: false, writer_isolation: Isolation::Worktree, require_synthesis: true, diversify_models: true });
        assert_eq!(RoomPreset::Interrogate.spec(), RoomPresetSpec { default_rounds: 2, read_only: true, writer_isolation: Isolation::Shared, require_synthesis: true, diversify_models: true });
        let read: Vec<RoomPreset> = ["architect", "arena", "interrogate"].iter().map(|name| serde_json::from_value(serde_json::json!(name)).unwrap()).collect();
        assert_eq!(read, [RoomPreset::Architect, RoomPreset::Arena, RoomPreset::Interrogate]);
        assert_eq!(read.iter().map(|preset| preset.name()).collect::<Vec<_>>(), ["architect", "arena", "interrogate"]);
        assert!(serde_json::from_value::<RoomPreset>(serde_json::json!("swarm")).is_err());
    }

    #[test]
    fn diversify_seat_models_spreads_seats_over_families_and_keeps_the_synthesis_off_the_captains() {
        let available = [named("claude-opus-5-5"), named("claude-sonnet-5-5"), named("gpt-6-luna"), named("glm-5.3"), named("claude-opus-5-5")];
        let seats = |count: usize, captain: Option<&str>, synthesis: Option<usize>, pre: &[Option<&str>]| -> Vec<Option<String>> {
            diversify_seat_models(count, &available, captain, synthesis, pre).into_iter().map(|model| model.map(|model| model.model)).collect()
        };
        let some = |list: &[&str]| list.iter().map(|model| Some((*model).to_owned())).collect::<Vec<_>>();
        assert_eq!(seats(3, None, None, &[]), some(&["claude-opus-5-5", "gpt-6-luna", "glm-5.3"]), "three seats, three families");
        assert_eq!(seats(5, None, None, &[]), some(&["claude-opus-5-5", "gpt-6-luna", "glm-5.3", "claude-sonnet-5-5", "gpt-6-luna"]), "then each family's next model");
        assert_eq!(seats(3, Some("claude-opus-5-5"), Some(2), &[]), some(&["claude-opus-5-5", "glm-5.3", "gpt-6-luna"]), "the synthesis on another family than the captain's");
        assert_eq!(seats(2, Some("gpt-6"), Some(0), &[]), some(&["claude-opus-5-5", "gpt-6-luna"]));
        assert_eq!(seats(3, Some("claude-opus-5-5"), Some(2), &[Some("claude-haiku-5-5"), None, None]), vec![None, Some("glm-5.3".into()), Some("gpt-6-luna".into())], "a preassigned seat keeps None and counts toward its family");
        let one_family = [named("claude-opus-5-5")];
        assert_eq!(diversify_seat_models(2, &one_family, Some("claude-sonnet-5-5"), Some(1), &[]), vec![Some(named("claude-opus-5-5")), Some(named("claude-opus-5-5"))], "the captain's family when it is the only one");
        assert_eq!(diversify_seat_models(2, &[], None, Some(1), &[]), vec![None, None]);
        assert_eq!(seats(2, None, Some(7), &[]), some(&["claude-opus-5-5", "gpt-6-luna"]), "a synthesis past the seats is none");
    }

    #[test]
    fn family_reads_the_models_first_word_and_account_family_maps_defaults() {
        let table = [
            ("claude-opus-5-5", "claude"),
            ("anthropic/Claude-Sonnet-5-5", "claude"),
            ("gemini-4-neon", "gemini"),
            ("gpt-6-luna", "gpt"),
            ("o3-mini", "gpt"),
            ("o4-mini", "gpt"),
            ("o1", "gpt"),
            ("glm-5.3-flash", "glm"),
            ("deepseek-v4.1-flash", "deepseek"),
            ("kimi-k3.1-pro", "kimi"),
            ("grok-4.7", "grok"),
            ("qwen3.8-max", "qwen"),
            ("minimax-m3", "minimax"),
            ("composer_2.5", "composer"),
            ("o9.1", "o9"),
            ("solo", "solo"),
        ];
        for (model, expected) in table {
            assert_eq!(family(model), expected, "{model}");
        }
        assert_eq!(account_family(Provider::Claude, Auth::Login), Some("claude"));
        assert_eq!(account_family(Provider::Claude, Auth::OpenCodeGo), None);
        assert_eq!(account_family(Provider::Antigravity, Auth::Login), Some("gemini"));
        assert_eq!(account_family(Provider::Codex, Auth::Login), Some("gpt"));
        assert_eq!(account_family(Provider::Cursor, Auth::Login), None);
    }

    #[test]
    fn review_models_keep_the_set_model_first_and_put_another_family_ahead() {
        let taste = Taste::default();
        assert_eq!(models(review_models(None, &taste, None)), ["claude-sonnet-5-5", "claude-opus-5-5", "glm-5.3"], "the ladder's pick, then top down");
        assert_eq!(models(review_models(None, &taste, Some("claude-opus-5-5"))), ["glm-5.3", "claude-sonnet-5-5", "claude-opus-5-5"]);
        assert_eq!(models(review_models(None, &taste, Some("glm-5.3"))), ["claude-sonnet-5-5", "claude-opus-5-5", "glm-5.3"]);
        assert_eq!(models(review_models(None, &taste, Some("claude-sonnet-5-5"))), ["glm-5.3", "claude-opus-5-5", "claude-sonnet-5-5"]);
        let set = named("claude-opus-5-5");
        assert_eq!(models(review_models(Some(&set), &taste, Some("claude-opus-5-5"))), ["claude-opus-5-5", "glm-5.3", "claude-sonnet-5-5"], "the user's choice wins");
        let routed = ModelRef { provider: Some("cursor".into()), model: "claude-sonnet-5-5".into() };
        assert_eq!(review_models(Some(&routed), &taste, None).iter().filter(|model| model.model == "claude-sonnet-5-5").count(), 2, "another provider is another candidate");
        assert_eq!(review_models(None, &Taste { ladder: vec![], ..Taste::default() }, Some("gpt-6")), vec![]);
    }

    #[test]
    fn the_orchestrator_prompt_names_every_built_in_profile_and_room_preset() {
        let prompt = crate::agent::Role::Orchestrator.prompt();
        for profile in profiles(&Taste::default()) {
            assert!(prompt.contains(&profile.name), "the Captain's prompt never names {}", profile.name);
        }
        for preset in [RoomPreset::Architect, RoomPreset::Arena, RoomPreset::Interrogate] {
            assert!(prompt.contains(preset.name()), "the Captain's prompt never names the {} preset", preset.name());
        }
        assert!(prompt.contains("pinned:pinned-method"));
    }
}
