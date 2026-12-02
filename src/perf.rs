//! Desktop backend performance observability: measures `machine_call` (sync main thread) and
//! `machine_call_slow` (blocking pool) execution latency, and persists a bounded, rotated local
//! JSONL log of auto-captured lag incidents so issues users never report stay inspectable across
//! restarts.

use pinned_core::wire::Call;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const MAX_SAMPLES: usize = 64;
const MAX_SLOW_CALLS: usize = 50;
const SYNC_SLOW_MS: u64 = 50;
const SLOW_POOL_WARN_MS: u64 = 250;
const LOG_MAX_BYTES: u64 = 256 * 1024;
const LOG_KEEP_LINES: usize = 120;
const LOG_LINE_MAX_BYTES: usize = 8 * 1024;
const LOG_FILE: &str = "perf-incidents.jsonl";

static STARTED: OnceLock<Instant> = OnceLock::new();
static STATE: OnceLock<Mutex<State>> = OnceLock::new();

pub fn started() {
    STARTED.get_or_init(Instant::now);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lane {
    Sync,
    Slow,
}

impl Lane {
    fn slow_threshold_ms(self) -> u64 {
        match self {
            Lane::Sync => SYNC_SLOW_MS,
            Lane::Slow => SLOW_POOL_WARN_MS,
        }
    }
}

#[derive(Default)]
struct CommandStat {
    count: u64,
    errors: u64,
    slow: u64,
    total_ms: u64,
    max_ms: u64,
    samples: VecDeque<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SlowCall {
    pub at: u64,
    pub cmd: String,
    pub lane: Lane,
    pub ms: u64,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CommandReport {
    pub cmd: String,
    pub lane: Lane,
    pub count: u64,
    pub errors: u64,
    pub slow: u64,
    pub total_ms: u64,
    pub p50_ms: u64,
    pub p95_ms: u64,
    pub max_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BackendReport {
    pub uptime_secs: u64,
    pub log_ready: bool,
    pub commands: Vec<CommandReport>,
    pub slow_calls: Vec<SlowCall>,
    pub persisted_incidents: Vec<Value>,
}

#[derive(Default)]
struct State {
    commands: HashMap<(Lane, String), CommandStat>,
    slow_calls: VecDeque<SlowCall>,
}

fn state() -> &'static Mutex<State> {
    STATE.get_or_init(|| Mutex::new(State::default()))
}

fn now_unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Fast command label for `Call`: matches the hot keystroke variant directly without allocating.
pub fn call_label(call: &Call) -> String {
    match call {
        Call::WriteInput { .. } => "write_input".into(),
        Call::ResizePty { .. } => "resize_pty".into(),
        Call::Wake { .. } => "wake".into(),
        other => {
            let cmd = pinned_core::surface::cmd_of(other);
            if cmd.is_empty() { "unknown".into() } else { cmd }
        }
    }
}

fn percentile(samples: &VecDeque<u64>, p: usize) -> u64 {
    if samples.is_empty() {
        return 0;
    }
    let mut sorted: Vec<u64> = samples.iter().copied().collect();
    sorted.sort_unstable();
    let idx = ((p * sorted.len()).div_ceil(100)).saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

impl State {
    fn record(&mut self, lane: Lane, cmd: String, ms: u64, ok: bool, at: u64) {
        let stat = self.commands.entry((lane, cmd.clone())).or_default();
        stat.count += 1;
        stat.total_ms += ms;
        if !ok {
            stat.errors += 1;
        }
        if ms > stat.max_ms {
            stat.max_ms = ms;
        }
        if stat.samples.len() >= MAX_SAMPLES {
            stat.samples.pop_front();
        }
        stat.samples.push_back(ms);
        if ms >= lane.slow_threshold_ms() {
            stat.slow += 1;
            if self.slow_calls.len() >= MAX_SLOW_CALLS {
                self.slow_calls.pop_front();
            }
            self.slow_calls.push_back(SlowCall { at, cmd, lane, ms, ok });
        }
    }

    fn report(&self, uptime_secs: u64, log_ready: bool, persisted_incidents: Vec<Value>) -> BackendReport {
        let mut commands: Vec<CommandReport> = self
            .commands
            .iter()
            .map(|((lane, cmd), stat)| CommandReport {
                cmd: cmd.clone(),
                lane: *lane,
                count: stat.count,
                errors: stat.errors,
                slow: stat.slow,
                total_ms: stat.total_ms,
                p50_ms: percentile(&stat.samples, 50),
                p95_ms: percentile(&stat.samples, 95),
                max_ms: stat.max_ms,
            })
            .collect();
        commands.sort_by(|a, b| b.p95_ms.cmp(&a.p95_ms).then(b.max_ms.cmp(&a.max_ms)).then(a.cmd.cmp(&b.cmd)));
        let slow_calls: Vec<SlowCall> = self.slow_calls.iter().rev().cloned().collect();
        BackendReport { uptime_secs, log_ready, commands, slow_calls, persisted_incidents }
    }
}

pub fn record_call(lane: Lane, cmd: String, ms: u64, ok: bool) {
    if let Ok(mut guard) = state().lock() {
        guard.record(lane, cmd, ms, ok, now_unix_ms());
    }
}

pub fn reset_memory() {
    if let Ok(mut guard) = state().lock() {
        guard.commands.clear();
        guard.slow_calls.clear();
    }
}

pub fn log_path(config_dir: Option<&Path>) -> Option<PathBuf> {
    config_dir.map(|dir| dir.join(LOG_FILE))
}

/// Appends one compact JSON incident line to `path`, rotating it when it grows past `LOG_MAX_BYTES`.
pub fn append_incident(path: &Path, incident: &Value) -> Result<(), String> {
    let mut line = serde_json::to_string(incident).map_err(|e| format!("encode incident: {e}"))?;
    if line.len() > LOG_LINE_MAX_BYTES {
        return Err("incident payload exceeds limit".into());
    }
    line.push('\n');
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create perf log dir: {e}"))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("open perf log: {e}"))?;
    file.write_all(line.as_bytes()).map_err(|e| format!("write perf log: {e}"))?;
    drop(file);
    if fs::metadata(path).is_ok_and(|m| m.len() > LOG_MAX_BYTES) {
        rotate_log(path, LOG_KEEP_LINES)?;
    }
    Ok(())
}

fn rotate_log(path: &Path, keep_lines: usize) -> Result<(), String> {
    let text = fs::read_to_string(path).map_err(|e| format!("read perf log: {e}"))?;
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(keep_lines);
    let mut kept = lines[start..].join("\n");
    if !kept.is_empty() {
        kept.push('\n');
    }
    fs::write(path, kept).map_err(|e| format!("rotate perf log: {e}"))
}

/// Reads the newest `limit` persisted incidents from `path`, newest first.
pub fn read_incidents(path: &Path, limit: usize) -> Vec<Value> {
    let Ok(text) = fs::read_to_string(path) else {
        return vec![];
    };
    text.lines()
        .rev()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .take(limit)
        .collect()
}

pub fn clear_log(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("remove perf log: {e}")),
    }
}

pub fn read_report(config_dir: Option<&Path>) -> BackendReport {
    let path = log_path(config_dir);
    let persisted = path.as_deref().map_or_else(Vec::new, |p| read_incidents(p, 50));
    let uptime = STARTED.get().map_or(0, |at| at.elapsed().as_secs());
    state()
        .lock()
        .map(|g| g.report(uptime, path.is_some(), persisted))
        .unwrap_or_else(|_| BackendReport { uptime_secs: uptime, log_ready: path.is_some(), commands: vec![], slow_calls: vec![], persisted_incidents: vec![] })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn state_tracks_percentiles_and_flags_slow_sync_calls() {
        let mut s = State::default();
        for ms in [2, 5, 10, 15, 65] {
            s.record(Lane::Sync, "tabs".into(), ms, true, 1000 + ms);
        }
        s.record(Lane::Slow, "diff".into(), 320, false, 2000);
        let report = s.report(42, true, vec![]);
        assert_eq!(report.uptime_secs, 42);
        assert_eq!(report.commands.len(), 2);
        assert_eq!(report.commands[0].cmd, "diff");
        assert_eq!(report.commands[0].errors, 1);
        assert_eq!(report.commands[0].slow, 1);
        let tabs = report.commands.iter().find(|c| c.cmd == "tabs").unwrap();
        assert_eq!((tabs.count, tabs.slow, tabs.p50_ms, tabs.p95_ms, tabs.max_ms), (5, 1, 10, 65, 65));
        assert_eq!(report.slow_calls.len(), 2);
        assert_eq!(report.slow_calls[0].cmd, "diff");
        assert_eq!(report.slow_calls[1].cmd, "tabs");
    }

    #[test]
    fn incident_log_appends_reads_newest_first_and_rotates() {
        let dir = std::env::temp_dir().join(format!("pinned-perf-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = log_path(Some(&dir)).unwrap();
        for i in 0..5 {
            append_incident(&path, &json!({ "id": i, "kind": "stall", "ms": 200 + i })).unwrap();
        }
        let rows = read_incidents(&path, 3);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["id"], 4);
        assert_eq!(rows[2]["id"], 2);
        rotate_log(&path, 2).unwrap();
        let after = read_incidents(&path, 10);
        assert_eq!(after.len(), 2);
        assert_eq!(after[0]["id"], 4);
        assert_eq!(after[1]["id"], 3);
        clear_log(&path).unwrap();
        assert!(read_incidents(&path, 10).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_incident_is_refused() {
        let dir = std::env::temp_dir().join(format!("pinned-perf-big-{}", std::process::id()));
        let path = log_path(Some(&dir)).unwrap();
        let big = json!({ "kind": "stall", "pad": "x".repeat(LOG_LINE_MAX_BYTES + 10) });
        assert!(append_incident(&path, &big).is_err());
    }
}
