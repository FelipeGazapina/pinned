//! Hub-side automatic performance observability triage: reads the JEV decision-model credentials
//! from environment variables, classifies scrubbed lag incidents with `typesafe-ai/jev` (via Vercel
//! AI Gateway), and opens deduplicated GitHub issues tagged `observability` when JEV classifies an
//! incident as a bug.

use crate::hub::Account;
use crate::reports::github::Github;
use pinned_core::classify::DEFAULT_MODEL;
use pinned_core::observability::{self, Incident, TriageResult, CHOICES, INSTRUCTIONS};
use pinned_core::reports::Context;
use pinned_core::vercel::{self, Chosen};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// Primary env var for the Vercel AI Gateway API key (`AI_GATEWAY_API_KEY`).
pub const JEV_KEY_ENV: &str = "AI_GATEWAY_API_KEY";
/// Alternate env vars accepted for the Vercel AI Gateway API key, checked in order.
const KEY_FALLBACKS: &[&str] = &["PINNED_VERCEL_API_KEY", "VERCEL_AI_GATEWAY_API_KEY", "PINNED_JEV_API_KEY", "JEV_API_KEY"];
/// Plain `JEV` env var: accepted as API key unless it looks like `<provider>/<model>`.
const JEV_SHORTHAND_ENV: &str = "JEV";
/// Optional model override env vars (defaults to Vercel AI Gateway's `typesafe-ai/jev`).
const MODEL_ENVS: &[&str] = &["PINNED_JEV_MODEL", "JEV_MODEL"];

/// Max JEV classifications per account per rolling hour.
const CLASSIFY_PER_HOUR: usize = 10;
/// Max observability GitHub issues opened per account per rolling 24 hours.
const ISSUES_PER_DAY: usize = 5;
/// Deduplication cooldown per `(account, signature)` so repeated hits skip JEV and GitHub.
const SIGNATURE_COOLDOWN: Duration = Duration::from_secs(30 * 60);
/// Cooldown before adding another occurrence comment to an already-open GitHub issue.
const COMMENT_COOLDOWN: Duration = Duration::from_secs(6 * 60 * 60);

const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// JEV gateway configuration loaded from environment variables.
#[derive(Clone, PartialEq, Eq)]
pub struct JevConfig {
    pub api_key: String,
    pub model: String,
    pub source_env: &'static str,
}

// Never derived, so the API key never reaches logs.
impl std::fmt::Debug for JevConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JevConfig").field("model", &self.model).field("source_env", &self.source_env).finish_non_exhaustive()
    }
}

fn looks_like_model_id(value: &str) -> bool {
    let part = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    matches!(value.split_once('/'), Some((provider, name)) if part(provider) && part(name))
}

impl JevConfig {
    /// Reads the Vercel AI Gateway API key and decision model from `env`.
    ///
    /// Key lookup order: `AI_GATEWAY_API_KEY`, `PINNED_VERCEL_API_KEY`,
    /// `VERCEL_AI_GATEWAY_API_KEY`, `PINNED_JEV_API_KEY`, `JEV_API_KEY`, then `JEV` (if not
    /// formatted as `<provider>/<model>`).
    /// Model lookup order: `PINNED_JEV_MODEL`, `JEV_MODEL`, `JEV` (if `<provider>/<model>`),
    /// else Vercel AI Gateway's `typesafe-ai/jev`.
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Option<JevConfig> {
        let given = |name: &str| env(name).map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        let jev_raw = given(JEV_SHORTHAND_ENV);
        let jev_is_model = jev_raw.as_deref().is_some_and(looks_like_model_id);

        let (api_key, source_env) = if let Some(k) = given(JEV_KEY_ENV) {
            (k, JEV_KEY_ENV)
        } else if let Some((k, name)) = KEY_FALLBACKS.iter().find_map(|name| given(name).map(|k| (k, *name))) {
            (k, name)
        } else if let Some(k) = jev_raw.as_ref().filter(|_| !jev_is_model) {
            (k.clone(), JEV_SHORTHAND_ENV)
        } else {
            return None;
        };

        let model = MODEL_ENVS
            .iter()
            .find_map(|name| given(name))
            .or_else(|| jev_is_model.then(|| jev_raw.clone()).flatten())
            .unwrap_or_else(|| DEFAULT_MODEL.to_owned());

        Some(JevConfig { api_key, model, source_env })
    }
}

/// Abstracts the JEV gateway call so tests can verify classification and GitHub filing offline.
pub trait Classifier: Send + Sync {
    fn classify<'a>(&'a self, config: &'a JevConfig, state: &'a Value) -> Pin<Box<dyn Future<Output = Result<Chosen, String>> + Send + 'a>>;
}

struct VercelJev;

impl Classifier for VercelJev {
    fn classify<'a>(&'a self, config: &'a JevConfig, state: &'a Value) -> Pin<Box<dyn Future<Output = Result<Chosen, String>> + Send + 'a>> {
        Box::pin(async move { vercel::choose(&config.api_key, &config.model, INSTRUCTIONS, &CHOICES, state).await })
    }
}

#[derive(Default)]
struct Guard {
    classify_times: HashMap<Uuid, VecDeque<Instant>>,
    filed_times: HashMap<Uuid, VecDeque<Instant>>,
    cooldowns: HashMap<(Uuid, String), (Instant, TriageResult)>,
    commented: HashMap<String, Instant>,
    /// The issue a signature was filed as, from any account, as `(filed at, number, url)`. GitHub's search
    /// finds a new issue only once it has indexed it, so the next account would file it again. A comment
    /// never renews it: once the cooldown ends, search decides, and it finds open issues only.
    issues: HashMap<String, (Instant, u64, String)>,
    /// Signatures a triage is running for, from any account.
    triaging: HashSet<String>,
}

/// A signature held while its triage runs, so a second triage of it cannot file the same issue.
/// Dropping it frees the signature, however the triage ends.
struct Reservation<'a> {
    guard: &'a Mutex<Guard>,
    sig: String,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.guard.lock().unwrap().triaging.remove(&self.sig);
    }
}

fn prune(queue: &mut VecDeque<Instant>, now: Instant, window: Duration) {
    while queue.front().is_some_and(|at| now.saturating_duration_since(*at) >= window) {
        queue.pop_front();
    }
}

/// Hub-side observability triage service.
pub struct Observability {
    jev: Option<JevConfig>,
    classifier: Arc<dyn Classifier>,
    guard: Mutex<Guard>,
}

impl Observability {
    pub fn from_process_env() -> Observability {
        let jev = JevConfig::from_env(&|name| std::env::var(name).ok());
        match &jev {
            Some(cfg) => eprintln!("pinned-server: observability JEV triage enabled (model={} via {})", cfg.model, cfg.source_env),
            None => eprintln!("pinned-server: observability JEV triage disabled (set {JEV_KEY_ENV} or JEV to enable)"),
        }
        Observability { jev, classifier: Arc::new(VercelJev), guard: Mutex::default() }
    }

    pub fn with_classifier(jev: Option<JevConfig>, classifier: Arc<dyn Classifier>) -> Observability {
        Observability { jev, classifier, guard: Mutex::default() }
    }

    /// Classifies `incident` via JEV and files (or comments on) a GitHub issue labeled
    /// `observability` when JEV classifies it as a bug.
    pub async fn triage(&self, account: &Account, incident: Incident, github: Option<&Github>, hub_version: &str) -> Result<TriageResult, String> {
        let ctx = Context { names: account_names(account), ..Context::default() };
        self.triage_with_context(account.id, &ctx, incident, github, hub_version, Instant::now()).await
    }

    pub async fn triage_with_context(&self, account_id: Uuid, ctx: &Context, incident: Incident, github: Option<&Github>, hub_version: &str, now: Instant) -> Result<TriageResult, String> {
        observability::validate(&incident)?;
        let sig = observability::signature(&incident);

        // 1. Per-account signature cooldown avoids duplicate JEV calls during a lag burst. The
        // signature stays held until this triage returns, so a concurrent one cannot file it again.
        let _reservation = match self.reserve(account_id, &sig, now) {
            Ok(reservation) => reservation,
            Err(deduplicated) => return Ok(deduplicated),
        };

        let Some(jev) = &self.jev else {
            return Ok(TriageResult {
                status: "unavailable".into(),
                signature: Some(sig),
                classification: None,
                probability: None,
                confidence: None,
                issue_number: None,
                issue_url: None,
                reason: Some(format!("Vercel AI Gateway key is not configured on this hub (set {JEV_KEY_ENV} to classify with {DEFAULT_MODEL})")),
            });
        };

        // 2. Enforce per-account hourly JEV budget.
        if !self.take_classify_slot(account_id, now) {
            return Ok(TriageResult {
                status: "rate_limited".into(),
                signature: Some(sig),
                classification: None,
                probability: None,
                confidence: None,
                issue_number: None,
                issue_url: None,
                reason: Some("Hourly JEV classification limit reached for this account".into()),
            });
        }

        // 3. Scrub incident and ask JEV (`typesafe-ai/jev`) to classify it.
        let state = observability::classify_state(&incident, ctx)?;
        let chosen = self.classifier.classify(jev, &state).await?;
        let decision = observability::decide(&chosen);

        if !decision.is_bug {
            let result = TriageResult {
                status: "ignored".into(),
                signature: Some(sig.clone()),
                classification: Some(decision.classification.into()),
                probability: Some(decision.probability),
                confidence: Some(decision.confidence),
                issue_number: None,
                issue_url: None,
                reason: Some(format!("JEV classified as {} ({:.0}%)", decision.classification, decision.probability * 100.0)),
            };
            self.remember_cooldown(account_id, sig, now, result.clone());
            return Ok(result);
        }

        // 4. JEV classified this as a bug -> file (or update) a GitHub issue labeled `observability`.
        let Some(github) = github else {
            return Ok(TriageResult {
                status: "unavailable".into(),
                signature: Some(sig),
                classification: Some(decision.classification.into()),
                probability: Some(decision.probability),
                confidence: Some(decision.confidence),
                issue_number: None,
                issue_url: None,
                reason: Some("Classified as bug by JEV, but GitHub reporting is not configured on this hub (PINNED_REPORTS_GITHUB_TOKEN)".into()),
            });
        };

        if !self.has_daily_issue_slot(account_id, now) {
            return Ok(TriageResult {
                status: "rate_limited".into(),
                signature: Some(sig),
                classification: Some(decision.classification.into()),
                probability: Some(decision.probability),
                confidence: Some(decision.confidence),
                issue_number: None,
                issue_url: None,
                reason: Some("Daily observability GitHub issue limit reached".into()),
            });
        }

        let hub_label = format!("hub {hub_version}");
        let existing = match self.known_issue(&sig, now) {
            Some(known) => Some(known),
            None => match github.search_open(&sig).await {
                Ok(hits) => hits.into_iter().next().map(|hit| (hit.number, hit.html_url)),
                Err(e) => {
                    eprintln!("pinned-server: observability search for {sig} failed: {e}");
                    None
                }
            },
        };

        let result = if let Some((number, html_url)) = existing {
            if self.take_comment_slot(&sig, now) {
                let comment = observability::render_comment(&incident, &decision, ctx, Some(&hub_label))?;
                if let Err(e) = github.add_comment(number, &comment).await {
                    eprintln!("pinned-server: observability comment on #{number} failed: {e}");
                }
                TriageResult {
                    status: "commented".into(),
                    signature: Some(sig.clone()),
                    classification: Some(decision.classification.into()),
                    probability: Some(decision.probability),
                    confidence: Some(decision.confidence),
                    issue_number: Some(number),
                    issue_url: Some(html_url),
                    reason: None,
                }
            } else {
                TriageResult {
                    status: "deduplicated".into(),
                    signature: Some(sig.clone()),
                    classification: Some(decision.classification.into()),
                    probability: Some(decision.probability),
                    confidence: Some(decision.confidence),
                    issue_number: Some(number),
                    issue_url: Some(html_url),
                    reason: Some(format!("Open issue #{number} already tracks {sig}")),
                }
            }
        } else {
            let (title, body, labels) = observability::render_issue(&incident, &decision, ctx, Some(&hub_label))?;
            let issue = github.create_issue(&title, &body, &labels).await.map_err(|e| {
                eprintln!("pinned-server: observability create_issue for {sig} failed: {e}");
                format!("GitHub observability issue failed: {}", e.public())
            })?;
            self.record_issue_filed(account_id, now);
            eprintln!("pinned-server: observability filed GitHub issue #{} ({sig}, JEV {:.0}%)", issue.number, decision.probability * 100.0);
            let reason = issue.labels_failed.as_ref().map(|why| format!("Filed without its labels {}: {why}", labels.join(", ")));
            TriageResult {
                status: "filed".into(),
                signature: Some(sig.clone()),
                classification: Some(decision.classification.into()),
                probability: Some(decision.probability),
                confidence: Some(decision.confidence),
                issue_number: Some(issue.number),
                issue_url: Some(issue.html_url),
                reason,
            }
        };

        self.remember_cooldown(account_id, sig, now, result.clone());
        Ok(result)
    }

    /// Holds `sig` for this triage, or answers "deduplicated": with what `account` triaged it to within
    /// the cooldown, or with nothing yet while another triage holds it.
    fn reserve(&self, account: Uuid, sig: &str, now: Instant) -> Result<Reservation<'_>, TriageResult> {
        let mut g = self.guard.lock().unwrap();
        g.cooldowns.retain(|_, (at, _)| now.saturating_duration_since(*at) < SIGNATURE_COOLDOWN);
        if let Some((_, prev)) = g.cooldowns.get(&(account, sig.to_owned())) {
            return Err(TriageResult { status: "deduplicated".into(), signature: Some(sig.to_owned()), reason: Some("Already triaged recently for this signature".into()), ..prev.clone() });
        }
        if !g.triaging.insert(sig.to_owned()) {
            return Err(TriageResult {
                status: "deduplicated".into(),
                signature: Some(sig.to_owned()),
                classification: None,
                probability: None,
                confidence: None,
                issue_number: None,
                issue_url: None,
                reason: Some("Another triage of this signature is running".into()),
            });
        }
        Ok(Reservation { guard: &self.guard, sig: sig.to_owned() })
    }

    fn remember_cooldown(&self, account: Uuid, sig: String, now: Instant, result: TriageResult) {
        let mut g = self.guard.lock().unwrap();
        if let ("filed", Some(number), Some(url)) = (result.status.as_str(), result.issue_number, &result.issue_url) {
            g.issues.insert(sig.clone(), (now, number, url.clone()));
        }
        g.cooldowns.insert((account, sig), (now, result));
    }

    fn known_issue(&self, sig: &str, now: Instant) -> Option<(u64, String)> {
        let mut g = self.guard.lock().unwrap();
        g.issues.retain(|_, (at, _, _)| now.saturating_duration_since(*at) < SIGNATURE_COOLDOWN);
        g.issues.get(sig).map(|(_, number, url)| (*number, url.clone()))
    }

    fn take_classify_slot(&self, account: Uuid, now: Instant) -> bool {
        let mut g = self.guard.lock().unwrap();
        let q = g.classify_times.entry(account).or_default();
        prune(q, now, HOUR);
        if q.len() >= CLASSIFY_PER_HOUR {
            return false;
        }
        q.push_back(now);
        true
    }

    fn has_daily_issue_slot(&self, account: Uuid, now: Instant) -> bool {
        let mut g = self.guard.lock().unwrap();
        let q = g.filed_times.entry(account).or_default();
        prune(q, now, DAY);
        q.len() < ISSUES_PER_DAY
    }

    fn record_issue_filed(&self, account: Uuid, now: Instant) {
        let mut g = self.guard.lock().unwrap();
        let q = g.filed_times.entry(account).or_default();
        prune(q, now, DAY);
        q.push_back(now);
    }

    fn take_comment_slot(&self, sig: &str, now: Instant) -> bool {
        let mut g = self.guard.lock().unwrap();
        g.commented.retain(|_, at| now.saturating_duration_since(*at) < COMMENT_COOLDOWN);
        if g.commented.contains_key(sig) {
            return false;
        }
        g.commented.insert(sig.to_owned(), now);
        true
    }
}

fn account_names(account: &Account) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(local) = account.email.split('@').next().filter(|s| s.len() >= 2) {
        names.push(local.to_owned());
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reports::fake_github;
    use pinned_core::observability::Summary;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn env_map<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| pairs.iter().find(|(k, _)| *k == name).map(|(_, v)| (*v).to_owned())
    }

    struct StubClassifier {
        answer: Chosen,
        calls: AtomicUsize,
    }

    impl StubClassifier {
        fn new(index: usize, probabilities: Vec<f64>) -> Arc<Self> {
            Arc::new(Self { answer: Chosen { index, probabilities }, calls: AtomicUsize::new(0) })
        }
    }

    impl Classifier for StubClassifier {
        fn classify<'a>(&'a self, _config: &'a JevConfig, _state: &'a Value) -> Pin<Box<dyn Future<Output = Result<Chosen, String>> + Send + 'a>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            let answer = Chosen { index: self.answer.index, probabilities: self.answer.probabilities.clone() };
            Box::pin(async move { Ok(answer) })
        }
    }

    struct FailingClassifier;

    impl Classifier for FailingClassifier {
        fn classify<'a>(&'a self, _config: &'a JevConfig, _state: &'a Value) -> Pin<Box<dyn Future<Output = Result<Chosen, String>> + Send + 'a>> {
            Box::pin(async { Err("the gateway did not answer".to_owned()) })
        }
    }

    fn sample_incident() -> Incident {
        Incident {
            severity: "critical".into(),
            kind: "navigation".into(),
            label: "workspace:personal->team (settled)".into(),
            ms: 2300.0,
            workspace: "team".into(),
            page: "page:team-calls".into(),
            app_version: "0.18.11".into(),
            shell: "desktop".into(),
            dom_nodes: 900,
            tabs: 4,
            in_flight: vec!["team:calls×2".into()],
            trail: vec![],
            summary: Some(Summary { health: "laggy".into(), active_ms: 90_000, team_inp_p95_ms: 280.0, personal_inp_p95_ms: 40.0, dup_rpcs: 3, ..Summary::default() }),
        }
    }

    #[test]
    fn jev_config_reads_pinned_jev_and_fallback_env_vars() {
        assert_eq!(JevConfig::from_env(&env_map(&[])), None);

        let from_shorthand = JevConfig::from_env(&env_map(&[("JEV", "vck_live_key")])).unwrap();
        assert_eq!((from_shorthand.api_key.as_str(), from_shorthand.model.as_str(), from_shorthand.source_env), ("vck_live_key", "typesafe-ai/jev", "JEV"));

        let model_and_gateway = JevConfig::from_env(&env_map(&[("JEV", "typesafe-ai/jev-1.14.0"), ("AI_GATEWAY_API_KEY", "vck_gw")])).unwrap();
        assert_eq!((model_and_gateway.api_key.as_str(), model_and_gateway.model.as_str(), model_and_gateway.source_env), ("vck_gw", "typesafe-ai/jev-1.14.0", "AI_GATEWAY_API_KEY"));

        let primary = JevConfig::from_env(&env_map(&[("AI_GATEWAY_API_KEY", "vck_primary"), ("JEV", "vck_ignored")])).unwrap();
        assert_eq!((primary.api_key.as_str(), primary.model.as_str(), primary.source_env), ("vck_primary", "typesafe-ai/jev", "AI_GATEWAY_API_KEY"));
        assert!(!format!("{primary:?}").contains("vck_primary"), "Debug never prints the key");
    }

    #[tokio::test]
    async fn bug_classification_files_github_issue_with_observability_tag_and_deduplicates() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let stub = StubClassifier::new(0, vec![0.92, 0.05, 0.03]);
        let obs = Observability::with_classifier(Some(jev), stub.clone());

        let alice = Uuid::new_v4();
        let first = obs.triage_with_context(alice, &Context::default(), sample_incident(), Some(&github), "0.18.11", Instant::now()).await.unwrap();
        assert_eq!(first.status, "filed");
        assert_eq!(first.classification.as_deref(), Some("bug"));
        assert_eq!(first.issue_number, Some(1));
        assert_eq!(stub.calls.load(Ordering::Relaxed), 1);

        // Check the issue on fake GitHub has the `observability` label.
        assert_eq!(fake.issue_count(), 1);
        let labels = fake.labels(1);
        assert!(labels.iter().any(|l| l == "observability"), "labels: {labels:?}");
        assert!(labels.iter().any(|l| l == "bug"), "labels: {labels:?}");

        // Repeating from the same account within cooldown skips JEV and GitHub.
        let dup = obs.triage_with_context(alice, &Context::default(), sample_incident(), Some(&github), "0.18.11", Instant::now()).await.unwrap();
        assert_eq!(dup.status, "deduplicated");
        assert_eq!(dup.issue_number, Some(1));
        assert_eq!(stub.calls.load(Ordering::Relaxed), 1);

        // Another account hitting the same bug adds a comment on issue #1 instead of filing #2.
        let bob = Uuid::new_v4();
        let second = obs.triage_with_context(bob, &Context::default(), sample_incident(), Some(&github), "0.18.11", Instant::now()).await.unwrap();
        assert_eq!(second.status, "commented");
        assert_eq!(second.issue_number, Some(1));
        assert_eq!(fake.issue_count(), 1, "no duplicate issue opened");
        assert_eq!(fake.comment_bodies(1).len(), 1);
    }

    #[tokio::test]
    async fn two_triages_of_one_signature_at_once_file_one_issue() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let stub = StubClassifier::new(0, vec![0.92, 0.05, 0.03]);
        let obs = Observability::with_classifier(Some(jev), stub.clone());

        let (alice, bob, ctx) = (Uuid::new_v4(), Uuid::new_v4(), Context::default());
        let (first, second) = tokio::join!(
            obs.triage_with_context(alice, &ctx, sample_incident(), Some(&github), "0.18.20", Instant::now()),
            obs.triage_with_context(bob, &ctx, sample_incident(), Some(&github), "0.18.20", Instant::now()),
        );
        assert_eq!((first.unwrap().status.as_str(), second.unwrap().status.as_str()), ("filed", "deduplicated"));
        assert_eq!(fake.issue_count(), 1);
        assert_eq!(stub.calls.load(Ordering::Relaxed), 1);

        // The signature is free again once the triage is done: the next account comments on the issue.
        let later = obs.triage_with_context(Uuid::new_v4(), &Context::default(), sample_incident(), Some(&github), "0.18.20", Instant::now()).await.unwrap();
        assert_eq!((later.status.as_str(), later.issue_number), ("commented", Some(1)));
    }

    #[tokio::test]
    async fn the_next_account_comments_on_a_filed_issue_github_search_has_not_indexed_yet() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        fake.set_search_blind(true);
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let obs = Observability::with_classifier(Some(jev), StubClassifier::new(0, vec![0.92, 0.05, 0.03]));

        let first = obs.triage_with_context(Uuid::new_v4(), &Context::default(), sample_incident(), Some(&github), "0.18.20", Instant::now()).await.unwrap();
        let second = obs.triage_with_context(Uuid::new_v4(), &Context::default(), sample_incident(), Some(&github), "0.18.20", Instant::now()).await.unwrap();
        assert_eq!((first.status.as_str(), first.issue_number), ("filed", Some(1)));
        assert_eq!((second.status.as_str(), second.issue_number), ("commented", Some(1)));
        assert_eq!((fake.issue_count(), fake.comment_bodies(1).len()), (1, 1));
    }

    #[tokio::test]
    async fn triages_after_a_filed_issue_ask_search_again_once_it_has_indexed_it() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let obs = Observability::with_classifier(Some(jev), StubClassifier::new(0, vec![0.92, 0.05, 0.03]));
        let searches = || fake.requests().iter().filter(|r| r.path.starts_with("/search/issues")).count();
        let (start, minutes) = (Instant::now(), |m: u64| Duration::from_secs(m * 60));
        let (bob, carol, ctx) = (Uuid::new_v4(), Uuid::new_v4(), Context::default());
        let triage = |account, at| obs.triage_with_context(account, &ctx, sample_incident(), Some(&github), "0.18.20", at);

        let filed = triage(Uuid::new_v4(), start).await.unwrap();
        assert_eq!((filed.status.as_str(), filed.issue_number), ("filed", Some(1)));
        let mut seen = vec![];
        for (account, at) in [(bob, 20), (carol, 40), (bob, 60)] {
            let result = triage(account, start + minutes(at)).await.unwrap();
            seen.push((result.status, result.issue_number));
        }
        assert_eq!(seen, [("commented".to_owned(), Some(1)), ("deduplicated".to_owned(), Some(1)), ("deduplicated".to_owned(), Some(1))]);

        fake.close(1, "completed", None);
        let before = searches();
        let next = triage(carol, start + minutes(80)).await.unwrap();
        assert_eq!(searches() - before, 1, "the next triage asks GitHub's search");
        assert_eq!((next.status.as_str(), next.issue_number), ("filed", Some(2)), "a closed issue is replaced, not commented on");
    }

    #[tokio::test]
    async fn a_triage_that_fails_lets_the_next_one_try() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let failing = Observability::with_classifier(Some(jev.clone()), Arc::new(FailingClassifier));
        let alice = Uuid::new_v4();
        assert!(failing.triage_with_context(alice, &Context::default(), sample_incident(), Some(&github), "0.18.20", Instant::now()).await.is_err());
        assert!(failing.triage_with_context(alice, &Context::default(), sample_incident(), Some(&github), "0.18.20", Instant::now()).await.is_err(), "the failed triage released its signature");
    }

    #[tokio::test]
    async fn an_issue_github_would_not_label_is_filed_and_says_so() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        fake.refuse_labels(403);
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let obs = Observability::with_classifier(Some(jev), StubClassifier::new(0, vec![0.92, 0.05, 0.03]));
        let filed = obs.triage_with_context(Uuid::new_v4(), &Context::default(), sample_incident(), Some(&github), "0.18.11", Instant::now()).await.unwrap();
        assert_eq!((filed.status.as_str(), filed.issue_number), ("filed", Some(1)));
        assert!(fake.labels(1).is_empty());
        let reason = filed.reason.unwrap_or_default();
        assert!(reason.starts_with("Filed without its labels ") && reason.contains("observability") && reason.contains("refused"), "{reason}");
    }

    #[tokio::test]
    async fn transient_classification_or_missing_jev_files_no_github_issue() {
        let fake = fake_github::serve("127.0.0.1:0").await.unwrap();
        let github = Github::with_api(&fake.url, "FelipeGazapina/pinned", "fake-token");
        let jev = JevConfig { api_key: "fake-jev".into(), model: "typesafe-ai/jev".into(), source_env: "JEV" };
        let stub = StubClassifier::new(1, vec![0.12, 0.81, 0.07]);
        let obs = Observability::with_classifier(Some(jev), stub);

        let res = obs.triage_with_context(Uuid::new_v4(), &Context::default(), sample_incident(), Some(&github), "0.18.11", Instant::now()).await.unwrap();
        assert_eq!(res.status, "ignored");
        assert_eq!(res.classification.as_deref(), Some("transient"));
        assert!(res.issue_number.is_none());
        assert_eq!(fake.issue_count(), 0);

        let disabled = Observability::with_classifier(None, StubClassifier::new(0, vec![0.95, 0.03, 0.02]));
        let unavail = disabled.triage_with_context(Uuid::new_v4(), &Context::default(), sample_incident(), Some(&github), "0.18.11", Instant::now()).await.unwrap();
        assert_eq!(unavail.status, "unavailable");
        assert_eq!(fake.issue_count(), 0);
    }
}
