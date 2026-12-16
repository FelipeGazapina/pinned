//! What a machine tells the hub about itself every 20 seconds, so a caller can pick a machine on
//! facts: how busy it is, how much disk it has left, which agent accounts it can run a worker
//! with, and how many workers it takes at once. The hub keeps the latest summary of each online
//! machine and shows it in Settings › Machines, in `projects` and in `orchestrator_capabilities`.
//!
//! A summary carries account ids and driver kinds, never a token, an email or a display name.

use crate::delegate::{ListedAccount, Target};
use crate::wire::MachineView;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// How busy a machine is. A field is None where the machine can't read it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
pub struct Load {
    /// Logical cores.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    /// The one-minute load average per core, as a percent capped at 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_total_mb: Option<u64>,
    /// Memory that a new process can take without swapping, as `memory` reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_available_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_total_mb: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk_free_mb: Option<u64>,
}

/// One agent account of a machine, as far as a caller needs to choose it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, schemars::JsonSchema)]
pub struct AccountState {
    /// The `providerInstanceId` of `orchestrator_capabilities`, such as `work` or `personal`.
    pub id: String,
    /// `claude`, `codex` or `cursor`.
    pub driver_kind: String,
    /// Signed in on that machine, with its CLI installed.
    pub can_run_child_task: bool,
    /// A usage limit stopped it.
    #[serde(default)]
    pub limited: bool,
    /// The model ids it offers a worker. Empty when it names none, as Codex does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

/// The summary a machine reports.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq, schemars::JsonSchema)]
pub struct MachineState {
    #[serde(default)]
    pub load: Load,
    #[serde(default)]
    pub accounts: Vec<AccountState>,
    /// Sessions running now, of any role.
    #[serde(default)]
    pub sessions: u32,
    /// Workers running now: worker sessions and delegated tasks.
    #[serde(default)]
    pub workers: u32,
    /// Workers at once that this machine allows a project, from the account's way of working.
    #[serde(default)]
    pub workers_at_once: u32,
    /// Unix seconds when the hub heard it. The hub sets it; a machine's own value is ignored.
    #[serde(default)]
    pub reported_at: i64,
}

impl AccountState {
    pub fn of(account: &ListedAccount) -> Option<Self> {
        let driver_kind = serde_json::to_value(account.provider).ok()?.as_str()?.to_owned();
        Some(Self {
            id: account.id.clone(),
            driver_kind,
            can_run_child_task: account.signed_in && account.bin_found,
            limited: account.limited,
            models: account.models.iter().map(|model| model.id.clone()).collect(),
        })
    }
}

/// Why `machine`, named `name`, can't take a worker with this `target`, from what it last
/// reported. None when it can, or when it reported nothing, so an older machine fails late as it
/// always did. Only a Cursor account's model list is exact: Claude takes aliases and any id its
/// CLI knows, and Codex takes any.
pub fn refusal(name: &str, target: &Target, state: Option<&MachineState>) -> Option<String> {
    let state = state?;
    if let Some(id) = target.account.as_deref().filter(|id| !id.is_empty()) {
        let Some(account) = state.accounts.iter().find(|account| account.id == id) else {
            return Some(format!("{name} has no {id} account; sign in there or pick another machine"));
        };
        if !account.can_run_child_task {
            return Some(format!("{id} on {name} can't run a worker: it is not signed in there, or its program is not installed; sign in there or pick another machine"));
        }
        return unlisted_model(name, target, account);
    }
    let kind = target.driver_kind.as_deref().filter(|kind| !kind.is_empty())?;
    let of_kind: Vec<&AccountState> = state.accounts.iter().filter(|account| account.driver_kind == kind && account.can_run_child_task).collect();
    if of_kind.is_empty() {
        return Some(format!("{name} has no {kind} account that can run a worker; sign in there or pick another machine"));
    }
    match of_kind.iter().find_map(|account| unlisted_model(name, target, account).is_none().then_some(())) {
        Some(()) => None,
        None => unlisted_model(name, target, of_kind[0]),
    }
}

fn unlisted_model(name: &str, target: &Target, account: &AccountState) -> Option<String> {
    let model = target.model.as_deref().filter(|model| !model.is_empty())?;
    let strict = account.driver_kind == "cursor" && !account.models.is_empty();
    let listed = account.models.iter().any(|id| id == model || id.strip_prefix(model).is_some_and(|rest| rest.starts_with('-')));
    (strict && !listed).then(|| format!("{} on {name} does not offer {model}; pick one of its models or another machine", account.id))
}

/// Puts each machine's summary into the overview `projects` shows: the whole of it on the machine,
/// and its load on each of its checkouts, so a caller sees how busy a checkout's machine is.
pub fn attach(overview: &mut crate::global_orchestrator::Overview, views: &[MachineView]) {
    let state_of = |id: &str| views.iter().find(|view| view.id == id).and_then(|view| view.state.clone());
    for machine in &mut overview.machines {
        machine.state = state_of(&machine.id);
    }
    for checkout in overview.projects.iter_mut().flat_map(|project| project.checkouts.iter_mut()) {
        checkout.load = state_of(&checkout.machine).map(|state| state.load);
    }
}

/// A machine's summary as `orchestrator_capabilities` lists it under `machines`.
pub fn machines_json(views: &[MachineView], this: Option<&str>) -> Value {
    Value::Array(
        views
            .iter()
            .map(|view| {
                let state = view.state.as_ref();
                json!({
                    "id": view.id,
                    "name": view.name,
                    "online": view.online,
                    "isThisMachine": this == Some(view.id.as_str()),
                    "reported": state.is_some(),
                    "load": state.map(|state| &state.load),
                    "sessionsRunning": state.map(|state| state.sessions),
                    "workersRunning": state.map(|state| state.workers),
                    "workersAtOnce": state.map(|state| state.workers_at_once),
                    "providers": state.map(|state| state.accounts.iter().map(|account| json!({
                        "providerInstanceId": account.id,
                        "driverKind": account.driver_kind,
                        "canRunChildTask": account.can_run_child_task,
                        "limited": account.limited,
                        "models": account.models,
                    })).collect::<Vec<_>>()),
                })
            })
            .collect(),
    )
}

/// The one-minute load average per core as a percent, capped at 100.
#[cfg(any(not(target_os = "macos"), test))]
fn percent_of(load: f64, cpus: u32) -> u32 {
    if cpus == 0 || !load.is_finite() || load < 0.0 {
        return 0;
    }
    (load / f64::from(cpus) * 100.0).round().min(100.0) as u32
}

/// Reads this machine's load, with `memory` as it reads its memory. `disk` is a folder on the
/// disk that holds the projects.
pub fn sample(disk: &std::path::Path, memory: Memory) -> Load {
    let cpus = std::thread::available_parallelism().ok().and_then(|n| u32::try_from(n.get()).ok());
    #[cfg(target_os = "macos")]
    let cpu_percent = busy_since_last_read();
    #[cfg(not(target_os = "macos"))]
    let cpu_percent = cpus.and_then(|cpus| load_average().map(|load| percent_of(load, cpus)));
    let Memory { total_mb: mem_total_mb, available_mb: mem_available_mb, .. } = memory;
    let (disk_total_mb, disk_free_mb) = disk_of(disk);
    Load { cpus, cpu_percent, mem_total_mb, mem_available_mb, disk_total_mb, disk_free_mb }
}

/// The ticks all cores spent in user, system, idle and nice since boot, as `host_cpu_load_info`
/// counts them at 100 a second per core.
#[cfg(any(target_os = "macos", test))]
type Ticks = [u32; 4];

/// The percent of the ticks between `before` and `after` that the cores spent busy. None when less
/// than a second of one core's ticks passed, too few to tell.
#[cfg(any(target_os = "macos", test))]
fn busy_percent(before: Ticks, after: Ticks) -> Option<u32> {
    let [user, system, idle, nice] = std::array::from_fn(|state| u64::from(after[state].wrapping_sub(before[state])));
    let total = user + system + idle + nice;
    (total >= 100).then(|| (((total - idle) * 100 + total / 2) / total) as u32)
}

/// How busy the CPU was since the last time this process read it. macOS's load average counts
/// threads waiting on the disk and kernel_task, and reads 100% on a Mac that is 40% idle. None on
/// the first reading, and the last answer when the hub asks again within a moment.
#[cfg(target_os = "macos")]
fn busy_since_last_read() -> Option<u32> {
    static LAST: std::sync::Mutex<Option<(Ticks, Option<u32>)>> = std::sync::Mutex::new(None);
    let now = cpu_ticks()?;
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (before, said) = last.unwrap_or((now, None));
    let percent = busy_percent(before, now);
    *last = Some(if percent.is_some() { (now, percent) } else { (before, said) });
    percent.or(said)
}

#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn cpu_ticks() -> Option<Ticks> {
    // libc marks mach_host_self deprecated in favor of the mach2 crate, which this project does not use.
    // Each call to mach_host_self adds a reference to the host port, which overflows if taken per reading.
    static HOST: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
    // SAFETY: mach_host_self takes no arguments.
    let host = *HOST.get_or_init(|| unsafe { libc::mach_host_self() });
    let mut info = libc::host_cpu_load_info { cpu_ticks: [0; libc::CPU_STATE_MAX as usize] };
    let mut count = libc::HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: `info` is the host_cpu_load_info that HOST_CPU_LOAD_INFO fills, and `count` says its size in integers.
    let read = unsafe { libc::host_statistics(host, libc::HOST_CPU_LOAD_INFO, (&raw mut info).cast(), &mut count) } == libc::KERN_SUCCESS;
    read.then_some(info.cpu_ticks)
}

/// How the OS rates memory pressure, from least to worst.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
}

/// This machine's memory as a new session meets it. A field is None where the OS gives no reading.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Memory {
    pub total_mb: Option<u64>,
    /// What a new process can take without swapping.
    pub available_mb: Option<u64>,
    pub pressure: Option<Pressure>,
    /// The OS that rates `pressure`, as a refusal names it.
    pub os: &'static str,
}

/// The pressure `kern.memorystatus_vm_pressure_level` stands for: 1 normal, 2 warn, 4 critical.
#[cfg(any(target_os = "macos", test))]
fn pressure_of(level: u32) -> Option<Pressure> {
    match level {
        1 => Some(Pressure::Normal),
        2 => Some(Pressure::Warn),
        4 => Some(Pressure::Critical),
        _ => None,
    }
}

/// The memory Keep memory free holds back on a machine of `total_mb`: `percent` of it, and never
/// less than `placement::MIN_MEMORY_MB`. None when `percent` is 0, which turns the hold off.
pub fn reserve_mb(total_mb: u64, percent: u32) -> Option<u64> {
    (percent > 0).then(|| (total_mb * u64::from(percent) / 100).max(crate::placement::MIN_MEMORY_MB))
}

/// How long a session counts for the memory it has yet to reach after it starts: its agent CLI and
/// MCP servers take a minute or two to get there, so sessions started together would each still
/// see that memory free.
pub const WARMING: std::time::Duration = std::time::Duration::from_secs(2 * 60);

/// What a session is, as far as the memory it reaches goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warmup {
    /// A Captain, and a session with no worker's role: the user's own, the global orchestrator.
    Captain,
    /// A worker in a worktree of its own, which builds and tests there.
    HeavyWorker,
    /// A worker in its project's folder, and a reviewer.
    LightWorker,
}

impl Warmup {
    /// The resident MB its agent CLI and MCP servers reach once they are up.
    fn peak_mb(self) -> u64 {
        match self {
            Warmup::Captain | Warmup::HeavyWorker => 600,
            Warmup::LightWorker => 300,
        }
    }
}

/// What a session of `kind`, `age` old and holding `rss_mb` now, still takes: the rest of its
/// peak while it warms up, and nothing once `WARMING` has passed.
pub fn warming_mb(kind: Warmup, age: std::time::Duration, rss_mb: u64) -> u64 {
    if age >= WARMING {
        return 0;
    }
    kind.peak_mb().saturating_sub(rss_mb)
}

/// Part of every `memory_short` answer, so the poller of a workflow can tell that its run waits
/// for memory rather than failed.
pub const HELD_FOR_MEMORY: &str = "Keep memory free holds back";

/// Why the machine named `name` starts no session now. Critical pressure always holds it. Otherwise
/// it holds when less memory is free than Keep memory free, `percent` of it, holds back, after the
/// sessions started in the last `WARMING` take what `warming` lists for each. `pinned_mb` is what
/// pinned and its sessions hold, which the answer names. None when it has enough, or when it can't
/// read its memory.
pub fn memory_short(name: &str, memory: &Memory, pinned_mb: Option<u64>, percent: u32, warming: &[u64]) -> Option<String> {
    let gb = |mb: u64| format!("{:.1} GB", mb as f64 / 1024.0);
    let pinned = pinned_mb.map(|mb| format!(", and pinned with its sessions and workers uses {}", gb(mb))).unwrap_or_default();
    if memory.pressure == Some(Pressure::Critical) {
        return Some(format!(
            "{} memory pressure is critical on {name}{pinned}, so no new worker, Captain or workflow run starts there now, whatever {HELD_FOR_MEMORY}. Wait for a session to finish and try again.",
            memory.os
        ));
    }
    let (total, free) = (memory.total_mb?, memory.available_mb?);
    let reserve = reserve_mb(total, percent)?;
    let warming_mb: u64 = warming.iter().sum();
    if free.saturating_sub(warming_mb) >= reserve {
        return None;
    }
    let warming = match warming.iter().filter(|mb| **mb > 0).count() {
        0 => String::new(),
        1 => format!(". 1 session that just started will take about {} more", gb(warming_mb)),
        n => format!(". {n} sessions that just started will take about {} more", gb(warming_mb)),
    };
    Some(format!(
        "{name} has {} of its {} of memory free{pinned}{warming}. {HELD_FOR_MEMORY} {} ({percent}%), so no new worker, Captain or workflow run starts there now. Wait for a session to finish and try again, or lower Keep memory free in Settings › Way of working.",
        gb(free),
        gb(total),
        gb(reserve),
    ))
}

/// Why a Captain starts no more on the machine named `name` while the OS rates memory pressure
/// warn: the sessions started in the last `WARMING` still take more than is free, so a burst of
/// Captains would not all fit. Keep memory free does not hold a Captain, so only that counts.
/// None when what they take fits in what is free, or when the machine can't read its memory.
pub fn warming_short(name: &str, memory: &Memory, warming: &[u64]) -> Option<String> {
    let free = memory.available_mb?;
    let taking: u64 = warming.iter().sum();
    if taking <= free {
        return None;
    }
    let gb = |mb: u64| format!("{:.1} GB", mb as f64 / 1024.0);
    // Under 1 GB free, or within a tenth of a GB of it, GB would read 0.0 or the same twice.
    let (taking, free) = match (gb(taking), gb(free)) {
        (taking_gb, free_gb) if free >= 1024 && taking_gb != free_gb => (taking_gb, free_gb),
        _ => (format!("{taking} MB"), format!("{free} MB")),
    };
    let sessions = match warming.iter().filter(|mb| **mb > 0).count() {
        1 => "1 session that just started".to_owned(),
        n => format!("{n} sessions that just started"),
    };
    Some(format!(
        "{} memory pressure is warn on {name}, and {sessions} will take about {taking} more of the {free} it has free, so no new Captain starts there now. The hold lifts once they have warmed up, within about {} minutes; or send it to another machine or a box.",
        memory.os,
        WARMING.as_secs() / 60,
    ))
}

/// One row of the process table: pid, parent pid, resident KB.
type Process = (u32, u32, u64);

/// The process table, as `ps` lists it.
pub struct Processes(Vec<Process>);

impl Processes {
    /// The table now. None where `ps` can't be read.
    pub fn read() -> Option<Processes> {
        #[cfg(test)]
        TABLE_READS.with(|reads| reads.set(reads.get() + 1));
        processes().map(Processes)
    }

    /// Resident MB of `root` and every process under it.
    pub fn tree_mb(&self, root: u32) -> u64 {
        tree_mb(&self.0, root)
    }

    /// Resident MB of this process and every process under it: pinned's sessions, their workers
    /// and what they run.
    pub fn pinned_mb(&self) -> u64 {
        self.tree_mb(std::process::id())
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread read the process table, so a test sees when `ps` runs.
    pub(crate) static TABLE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
impl Processes {
    /// The table `ps -A -o pid=,ppid=,rss=` printed as `text`.
    pub(crate) fn listed(text: &str) -> Processes {
        Processes(table_of(text))
    }
}

/// Resident MB of `root` and every process under it in `table`.
fn tree_mb(table: &[Process], root: u32) -> u64 {
    let mut seen = vec![root];
    let mut kb = 0;
    let mut at = 0;
    while let Some(&pid) = seen.get(at) {
        at += 1;
        for &(child, parent, rss) in table {
            if child == pid {
                kb += rss;
            } else if parent == pid && !seen.contains(&child) {
                seen.push(child);
            }
        }
    }
    kb / 1024
}

/// Every process with its parent and resident KB, as `ps` lists them.
#[cfg(unix)]
fn processes() -> Option<Vec<Process>> {
    let out = crate::process::command("ps").args(["-A", "-o", "pid=,ppid=,rss="]).output().ok()?;
    out.status.success().then(|| table_of(&String::from_utf8_lossy(&out.stdout)))
}

#[cfg(not(unix))]
fn processes() -> Option<Vec<Process>> {
    None
}

#[cfg(any(unix, test))]
fn table_of(text: &str) -> Vec<Process> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace().map(str::parse::<u64>);
            let (pid, ppid, rss) = (fields.next()?.ok()?, fields.next()?.ok()?, fields.next()?.ok()?);
            Some((u32::try_from(pid).ok()?, u32::try_from(ppid).ok()?, rss))
        })
        .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn load_average() -> Option<f64> {
    let mut average = [0f64; 1];
    // SAFETY: the buffer holds the one sample asked for.
    let got = unsafe { libc::getloadavg(average.as_mut_ptr(), 1) };
    (got == 1).then_some(average[0])
}

#[cfg(not(unix))]
fn load_average() -> Option<f64> {
    None
}

#[cfg(unix)]
#[allow(clippy::unnecessary_cast)]
fn disk_of(folder: &std::path::Path) -> (Option<u64>, Option<u64>) {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = std::ffi::CString::new(folder.as_os_str().as_bytes()) else { return (None, None) };
    // SAFETY: `statvfs` fills the zeroed struct for a valid, NUL-ended path.
    let stats = unsafe {
        let mut stats: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(path.as_ptr(), &mut stats) != 0 {
            return (None, None);
        }
        stats
    };
    let unit = stats.f_frsize as u64;
    let mb = |blocks: u64| blocks.saturating_mul(unit) / (1024 * 1024);
    (Some(mb(stats.f_blocks as u64)), Some(mb(stats.f_bavail as u64)))
}

#[cfg(not(unix))]
fn disk_of(_folder: &std::path::Path) -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// This machine's memory now.
#[cfg(target_os = "linux")]
pub fn memory() -> Memory {
    memory_under("/".as_ref())
}

/// The memory of the Linux whose `/proc` and `/sys` are under `root`. Its pressure is the worse of
/// the cgroup's own and the whole machine's: a box's container stalls on its cap while the host is
/// calm, and a cgroup with no cap, as a systemd slice, stalls whenever the host does.
#[cfg(any(target_os = "linux", test))]
fn memory_under(root: &std::path::Path) -> Memory {
    let read = |path: &str| std::fs::read_to_string(root.join(path)).ok();
    // The cgroup v2 this process runs in, as a box's container caps it.
    let group = read("proc/self/cgroup").and_then(|text| text.lines().find_map(|line| line.strip_prefix("0::").map(|dir| format!("sys/fs/cgroup/{}", dir.trim_start_matches('/')))));
    let in_group = |file: &str| group.as_ref().and_then(|dir| read(&format!("{}/{file}", dir.trim_end_matches('/'))));
    let cgroup = Cgroup { max: in_group("memory.max"), current: in_group("memory.current"), stat: in_group("memory.stat") };
    let psis: Vec<String> = [in_group("memory.pressure"), read("proc/pressure/memory")].into_iter().flatten().collect();
    linux_memory(&read("proc/meminfo").unwrap_or_default(), &cgroup, &psis)
}

/// What a cgroup v2 says of its memory: `memory.max`, `memory.current` and `memory.stat`.
#[cfg(any(target_os = "linux", test))]
#[derive(Default)]
struct Cgroup {
    max: Option<String>,
    current: Option<String>,
    stat: Option<String>,
}

/// `/proc/meminfo`'s total and MemAvailable, each lowered to what the cgroup leaves, with the
/// worst pressure the PSI files `psis` rate.
#[cfg(any(target_os = "linux", test))]
fn linux_memory(meminfo: &str, cgroup: &Cgroup, psis: &[impl AsRef<str>]) -> Memory {
    const MB: u64 = 1024 * 1024;
    let kb = |key: &str| meminfo.lines().find_map(|line| line.strip_prefix(key)?.trim().trim_end_matches("kB").trim().parse::<u64>().ok());
    let bytes = |text: &Option<String>| text.as_deref()?.trim().parse::<u64>().ok();
    // A cgroup with no cap says `max`. Its inactive file cache is reclaimed before it swaps, as MemAvailable counts it.
    let cap = bytes(&cgroup.max);
    let inactive = cgroup.stat.as_deref().and_then(|stat| stat.lines().find_map(|line| line.strip_prefix("inactive_file ")?.trim().parse::<u64>().ok())).unwrap_or(0);
    let left = cap.zip(bytes(&cgroup.current)).map(|(cap, current)| cap.saturating_sub(current.saturating_sub(inactive)) / MB);
    let lowest = |a: Option<u64>, b: Option<u64>| a.into_iter().chain(b).min();
    Memory {
        total_mb: lowest(kb("MemTotal:").map(|kb| kb / 1024), cap.map(|cap| cap / MB)),
        available_mb: lowest(kb("MemAvailable:").map(|kb| kb / 1024), left),
        pressure: psis.iter().filter_map(|psi| pressure_of_psi(psi.as_ref())).max(),
        os: "Linux",
    }
}

/// The pressure a memory PSI file, a cgroup's `memory.pressure` or `/proc/pressure/memory`, rates. Warn once tasks stalled on memory over 10% of the
/// last 10 seconds (`some avg10`). Critical once every task did at the same time over 10% of
/// them (`full avg10`): the machine then does no work at all while it reclaims, well before the
/// 60% at which systemd-oomd starts killing.
#[cfg(any(target_os = "linux", test))]
fn pressure_of_psi(text: &str) -> Option<Pressure> {
    let avg10 = |kind: &str| text.lines().find_map(|line| line.strip_prefix(kind)?.split_whitespace().find_map(|field| field.strip_prefix("avg10="))?.parse::<f64>().ok());
    let some = avg10("some ")?;
    Some(match avg10("full ") {
        Some(full) if full > 10.0 => Pressure::Critical,
        _ if some > 10.0 => Pressure::Warn,
        _ => Pressure::Normal,
    })
}

/// This machine's memory now, from `vm_stat`, its RAM, the swap in use and the pressure macOS rates.
#[cfg(target_os = "macos")]
pub fn memory() -> Memory {
    let vm_stat = crate::process::command("vm_stat").output().ok().and_then(|out| String::from_utf8(out.stdout).ok()).unwrap_or_default();
    let total_mb = sysctl::<u64>(c"hw.memsize").map(|bytes| bytes / (1024 * 1024));
    let swap_mb = sysctl::<libc::xsw_usage>(c"vm.swapusage").map(|swap| swap.xsu_used / (1024 * 1024));
    macos_memory(&vm_stat, total_mb, swap_mb, sysctl::<u32>(c"kern.memorystatus_vm_pressure_level").and_then(pressure_of))
}

/// The value of the sysctl `name`, when it is a `T`, a plain C value.
#[cfg(target_os = "macos")]
fn sysctl<T: Copy>(name: &std::ffi::CStr) -> Option<T> {
    let mut value = std::mem::MaybeUninit::<T>::zeroed();
    let mut len = std::mem::size_of::<T>();
    // SAFETY: the buffer holds one `T`, and `len` says so; a value of another size is refused below.
    let read = unsafe { libc::sysctlbyname(name.as_ptr(), value.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) } == 0;
    // SAFETY: sysctl filled the whole `T`, a C struct or integer that any bytes make.
    (read && len == std::mem::size_of::<T>()).then(|| unsafe { value.assume_init() })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn memory() -> Memory {
    Memory::default()
}

/// A Mac's memory from `vm_stat`'s output, its RAM (`total_mb`), the swap in use (`swap_mb`) and
/// the pressure macOS rates (`os`).
///
/// Free is the free, file-backed and purgeable pages: the kernel drops those without writing
/// anything out. Inactive pages are not free, since on a pressed Mac most are anonymous and only
/// compressing or swapping them frees them. Speculative pages are file-backed read-ahead, counted
/// already.
///
/// macOS stays at normal pressure while the compressor fills and swap grows, so the pressure is
/// at least warn once a quarter of the RAM is compressed or swap is in use with under a tenth of
/// it free, and critical at two fifths compressed or under a twentieth free while swapping.
#[cfg(any(target_os = "macos", test))]
fn macos_memory(vm_stat: &str, total_mb: Option<u64>, swap_mb: Option<u64>, os: Option<Pressure>) -> Memory {
    let page = vm_stat.lines().next().and_then(|line| line.split("page size of ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok());
    let pages = |key: &str| vm_stat.lines().find_map(|line| line.strip_prefix(key)?.trim().trim_end_matches('.').parse::<u64>().ok());
    let mb = |pages: u64| page.map(|size| pages * size / (1024 * 1024));
    let available_mb = pages("Pages free:").zip(pages("File-backed pages:")).and_then(|(free, file)| mb(free + file + pages("Pages purgeable:").unwrap_or(0)));
    let compressed_mb = pages("Pages occupied by compressor:").and_then(mb).unwrap_or(0);
    let read = total_mb.filter(|total| *total > 0).zip(available_mb).map(|(total, free)| {
        let (compressed, free) = (compressed_mb * 100 / total, free * 100 / total);
        let swapping = swap_mb.is_some_and(|mb| mb > 0);
        if compressed >= 40 || swapping && free < 5 {
            Pressure::Critical
        } else if compressed >= 25 || swapping && free < 10 {
            Pressure::Warn
        } else {
            Pressure::Normal
        }
    });
    Memory { total_mb, available_mb, pressure: read.max(os), os: "macOS" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn account(id: &str, kind: &str, can: bool, models: &[&str]) -> AccountState {
        AccountState { id: id.into(), driver_kind: kind.into(), can_run_child_task: can, limited: false, models: models.iter().map(|m| (*m).into()).collect() }
    }

    fn mini() -> MachineState {
        MachineState {
            accounts: vec![account("claude", "claude", true, &["claude-opus-5-5"]), account("cursor", "cursor", true, &["grok-4.7", "composer-2.5"]), account("codex", "codex", false, &[])],
            workers_at_once: 3,
            ..Default::default()
        }
    }

    fn target(account: Option<&str>, model: Option<&str>, kind: Option<&str>) -> Target {
        Target { account: account.map(Into::into), model: model.map(Into::into), effort: None, driver_kind: kind.map(Into::into), machine: Some("mac-mini".into()), boxed: None }
    }

    #[test]
    fn a_machine_without_the_account_is_refused_with_the_reason() {
        assert_eq!(refusal("mac-mini", &target(Some("bloom"), None, None), Some(&mini())), Some("mac-mini has no bloom account; sign in there or pick another machine".into()));
    }

    #[test]
    fn an_account_that_is_there_but_cannot_run_is_refused_and_one_that_can_is_not() {
        let said = refusal("mac-mini", &target(Some("codex"), None, None), Some(&mini())).unwrap();
        assert!(said.starts_with("codex on mac-mini can't run a worker"), "{said}");
        assert_eq!(refusal("mac-mini", &target(Some("claude"), Some("opus"), None), Some(&mini())), None, "Claude takes aliases, so its model is not checked");
    }

    #[test]
    fn a_cursor_model_the_machine_lacks_is_refused_and_an_effort_suffixed_id_is_not() {
        assert_eq!(
            refusal("mac-mini", &target(Some("cursor"), Some("gpt-9"), None), Some(&mini())),
            Some("cursor on mac-mini does not offer gpt-9; pick one of its models or another machine".into())
        );
        assert_eq!(refusal("mac-mini", &target(Some("cursor"), Some("grok-4.7"), None), Some(&mini())), None);
    }

    #[test]
    fn a_driver_kind_needs_an_account_of_that_kind_that_can_run() {
        assert_eq!(refusal("mac-mini", &target(None, None, Some("codex")), Some(&mini())), Some("mac-mini has no codex account that can run a worker; sign in there or pick another machine".into()));
        assert_eq!(refusal("mac-mini", &target(None, None, Some("cursor")), Some(&mini())), None);
    }

    #[test]
    fn a_machine_that_reported_nothing_is_not_refused() {
        assert_eq!(refusal("old", &target(Some("bloom"), None, None), None), None);
        assert_eq!(refusal("mac-mini", &target(None, None, None), Some(&mini())), None, "no account named: the project's account decides there");
    }

    #[test]
    fn a_summary_round_trips_and_an_older_machines_empty_one_reads() {
        let state = MachineState { sessions: 4, workers: 2, load: Load { cpus: Some(8), cpu_percent: Some(37), disk_free_mb: Some(24_000), ..Default::default() }, ..mini() };
        let wire = serde_json::to_value(&state).unwrap();
        assert_eq!(wire["load"], json!({ "cpus": 8, "cpu_percent": 37, "disk_free_mb": 24_000 }));
        assert_eq!(wire["accounts"][2], json!({ "id": "codex", "driver_kind": "codex", "can_run_child_task": false, "limited": false }));
        assert_eq!(serde_json::from_value::<MachineState>(wire).unwrap(), state);
        assert_eq!(serde_json::from_value::<MachineState>(json!({})).unwrap(), MachineState::default());
    }

    #[test]
    fn the_wire_carries_no_credential_field() {
        let text = serde_json::to_string(&mini()).unwrap();
        for word in ["token", "email", "key", "name"] {
            assert!(!text.contains(&format!("\"{word}")), "{word} in {text}");
        }
    }

    #[test]
    fn load_is_a_percent_of_the_cores_capped_at_a_hundred() {
        assert_eq!((percent_of(2.0, 8), percent_of(30.0, 8), percent_of(1.0, 0), percent_of(f64::NAN, 4)), (25, 100, 0, 0));
    }

    /// `vm_stat` built to the figures of a 16 GB MacBook Air that swapped: about 15 GB used, 7.3 GB
    /// of it in the compressor, and the inactive pages mostly anonymous.
    const PRESSED_VM_STAT: &str = "Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                                6100.
Pages active:                            210000.
Pages inactive:                          205000.
Pages speculative:                         2400.
Pages throttled:                              0.
Pages wired down:                        145000.
Pages purgeable:                           1900.
\"Translation faults\":                 912345678.
Pages copy-on-write:                   41234567.
Pages zero filled:                    501234567.
Pages reactivated:                     61234567.
Pages purged:                           2345678.
File-backed pages:                        58000.
Anonymous pages:                         359400.
Pages stored in compressor:             1380000.
Pages occupied by compressor:            478000.
Decompressions:                        81234567.
Compressions:                         112345678.
Pageins:                               21234567.
Pageouts:                                345678.
Swapins:                                1234567.
Swapouts:                               2345678.
";

    fn vm_stat(free: u64, file_backed: u64, purgeable: u64, compressor: u64) -> String {
        format!("Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:      {free}.\nPages purgeable:      {purgeable}.\nFile-backed pages:      {file_backed}.\nPages occupied by compressor:      {compressor}.\n")
    }

    #[test]
    fn a_mac_that_swaps_has_its_file_cache_free_not_its_anonymous_inactive_pages() {
        // kern.memorystatus_level read 72% here, which pinned took for 16_384 * 72 / 100 = 11_796 MB free.
        let memory = macos_memory(PRESSED_VM_STAT, Some(16_384), Some(2_560), Some(Pressure::Normal));
        assert_eq!(memory.available_mb, Some((6_100 + 58_000 + 1_900) / 64), "free, file-backed and purgeable pages of 16 KB, not 11_796 MB");
        assert_eq!(memory.pressure, Some(Pressure::Critical), "the compressor holds 7.3 GB of 16 GB, whatever the OS still says");
        assert_eq!((memory.total_mb, memory.os), (Some(16_384), "macOS"));
    }

    #[test]
    fn a_16_gb_macbook_with_its_compressor_full_is_critical_and_nowhere_near_10_gb_free() {
        // Measured: 115 MB free (7_360 pages), 6.3 GB in the compressor (412_900 pages), 1.13 GB of
        // swap (1_157 MB). The file-backed (20_000) and purgeable (3_000) pages are ASSUMED, not
        // measured. The old reading was 16_384 - (active 3.4 GB + wired 2.6 GB) = about 10_400 MB.
        let memory = macos_memory(&vm_stat(7_360, 20_000, 3_000, 412_900), Some(16_384), Some(1_157), Some(Pressure::Normal));
        // (7_360 + 20_000 + 3_000) pages = 30_360 pages / 64 per MB.
        assert_eq!(memory.available_mb, Some(474));
        assert!(memory.available_mb.unwrap() <= 4_198, "the Orchestrator's 4.1 GB ceiling");
        assert!(memory.available_mb.unwrap().abs_diff(10_400) > 9_000, "not the old 10_400 MB");
        // The compressor is 6_451 MB, 39% of the RAM, under the 40% line; 474 MB is 2% free while swapping.
        assert_eq!(memory.pressure, Some(Pressure::Critical));
    }

    /// `vm_stat`, unedited, from a 16 GB MacBook on 2026-12-16 at 14:59:25 -0300.
    const MACBOOK_VM_STAT: &str = r#"Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                                     6486.
Pages active:                                 306906.
Pages inactive:                               300380.
Pages speculative:                              5714.
Pages throttled:                                   0.
Pages wired down:                             149147.
Pages purgeable:                                2934.
"Translation faults":                      311594912.
Pages copy-on-write:                        13703605.
Pages zero filled:                         195656637.
Pages reactivated:                          47798805.
Pages purged:                                4869972.
File-backed pages:                            163286.
Anonymous pages:                              449714.
Pages stored in compressor:                   579524.
Pages occupied by compressor:                 239542.
Decompressions:                             44122272.
Compressions:                               54755050.
Pageins:                                    13514950.
Pageouts:                                     100099.
Swapins:                                      266777.
Swapouts:                                     417430.
"#;

    #[test]
    fn a_real_macbook_vm_stat_reads_every_field_and_is_normal_with_2_698_mb_free_not_10_gb() {
        // Same moment: hw.memsize 17179869184 = 16_384 MB; vm.swapusage used = 1227.88M, which
        // `xsu_used / (1024 * 1024)` truncates to 1_227 MB; kern.memorystatus_vm_pressure_level 1 is Normal.
        let memory = macos_memory(MACBOOK_VM_STAT, Some(16_384), Some(1_227), pressure_of(1));
        // kern.memorystatus_level read 61% and memory_pressure printed "System-wide memory free
        // percentage: 61%": the same rejected percentage, which counts compressible pages as free.
        // So the free figure here is deliberately NOT close to 61% of 16_384 MB = 9_994 MB.
        // (6_486 free + 163_286 file-backed + 2_934 purgeable) = 172_706 pages / 64 per MB = 2_698.5, floored.
        assert_eq!(memory.available_mb, Some(2_698), "every field was read, not None");
        assert!(memory.available_mb.unwrap() < 3_000, "nowhere near the old 9_994 MB");
        // The compressor holds 239_542 pages / 64 = 3_742 MB, 22% of the RAM (under the 25% warn
        // line); 2_698 MB is 16% free (over the 10% line) although 1_227 MB of swap is in use.
        assert_eq!(memory.pressure, Some(Pressure::Normal));
        assert_eq!((memory.total_mb, memory.os), (Some(16_384), "macOS"));
    }

    #[test]
    fn mac_pressure_rises_with_the_compressor_and_with_swap_once_little_is_free() {
        let pressure = |text: &str, swap_mb, os| macos_memory(text, Some(16_384), Some(swap_mb), Some(os)).pressure;
        let calm = vm_stat(60_000, 300_000, 2_000, 30_000);
        assert_eq!(macos_memory(&calm, Some(16_384), Some(0), Some(Pressure::Normal)), Memory { total_mb: Some(16_384), available_mb: Some(5_656), pressure: Some(Pressure::Normal), os: "macOS" });
        assert_eq!(pressure(&calm, 0, Pressure::Critical), Some(Pressure::Critical), "never calmer than macOS says");
        assert_eq!(pressure(&calm, 4_096, Pressure::Normal), Some(Pressure::Normal), "swap left over from earlier while plenty is free");
        assert_eq!(pressure(&vm_stat(60_000, 300_000, 2_000, 262_144), 0, Pressure::Normal), Some(Pressure::Warn), "a quarter of the RAM compressed");
        assert_eq!(pressure(&vm_stat(60_000, 300_000, 2_000, 425_000), 0, Pressure::Normal), Some(Pressure::Critical), "two fifths of the RAM compressed");
        assert_eq!(pressure(&vm_stat(10_000, 80_000, 0, 30_000), 1_024, Pressure::Normal), Some(Pressure::Warn), "swapping with under a tenth free");
        assert_eq!(pressure(&vm_stat(10_000, 30_000, 0, 30_000), 1_024, Pressure::Normal), Some(Pressure::Critical), "swapping with under a twentieth free");
        assert_eq!(pressure(&vm_stat(10_000, 30_000, 0, 30_000), 0, Pressure::Normal), Some(Pressure::Normal), "little free but no swap: the cache is still the kernel's to drop");
        assert_eq!(macos_memory("", Some(16_384), None, Some(Pressure::Warn)), Memory { total_mb: Some(16_384), available_mb: None, pressure: Some(Pressure::Warn), os: "macOS" }, "no vm_stat leaves the OS's rating");
    }

    #[test]
    fn mac_cpu_is_the_busy_share_of_the_ticks_between_two_readings_not_the_load_average() {
        // user, system, idle, nice over 20 s on 8 cores: 9_600 of 16_000 ticks busy. The load
        // average, which counts threads waiting on disk and kernel_task, read 11.5 there.
        let before = [1_200_000, 800_000, 9_000_000, 20_000];
        let after = [1_206_000, 803_400, 9_006_400, 20_200];
        assert_eq!((busy_percent(before, after), percent_of(11.5, 8)), (Some(60), 100));
        assert_eq!(busy_percent([u32::MAX - 99, 0, u32::MAX - 99, 0], [100, 0, 100, 0]), Some(50), "a counter that wrapped");
        assert_eq!(busy_percent(after, after), None, "no time between them");
        assert_eq!(busy_percent(before, [1_200_010, 800_000, 9_000_010, 20_000]), None, "too little time to tell");
    }

    #[test]
    fn keep_memory_free_holds_a_percent_and_never_less_than_the_floor() {
        assert_eq!((reserve_mb(32_768, 15), reserve_mb(8_192, 15), reserve_mb(32_768, 0)), (Some(4_915), Some(2_048), None));
    }

    #[test]
    fn a_machine_short_of_memory_says_how_short_and_how_much_pinned_holds() {
        let load = Memory { total_mb: Some(32_768), available_mb: Some(1_024), ..Default::default() };
        assert_eq!(
            memory_short("mac", &load, Some(19_340), 15, &[]).as_deref(),
            Some("mac has 1.0 GB of its 32.0 GB of memory free, and pinned with its sessions and workers uses 18.9 GB. Keep memory free holds back 4.8 GB (15%), so no new worker, Captain or workflow run starts there now. Wait for a session to finish and try again, or lower Keep memory free in Settings › Way of working.")
        );
        assert!(memory_short("mac", &load, None, 15, &[]).unwrap().starts_with("mac has 1.0 GB of its 32.0 GB of memory free. Keep"), "without pinned's own use");
        assert!(memory_short("mac", &load, None, 15, &[]).unwrap().contains(HELD_FOR_MEMORY));
        assert_eq!(memory_short("mac", &Memory { available_mb: Some(5_000), ..load }, None, 15, &[]), None, "enough free");
        assert_eq!(memory_short("mac", &load, None, 0, &[600; 3]), None, "0 turns it off");
        assert_eq!(memory_short("mac", &Memory { total_mb: None, ..load }, None, 15, &[]), None, "a machine that can't read its memory is not held");
        assert_eq!(memory_short("mac", &Memory { pressure: Some(Pressure::Warn), ..load }, None, 15, &[]), memory_short("mac", &load, None, 15, &[]), "warn pressure leaves the floor to decide");
    }

    #[test]
    fn sessions_that_just_started_count_before_their_memory_shows() {
        // 4.8 GB held back of 32 GB, 7 GB free: room for three warming sessions, not four.
        let load = Memory { total_mb: Some(32_768), available_mb: Some(7_000), ..Default::default() };
        assert_eq!(memory_short("mac", &load, None, 15, &[600; 3]), None);
        assert_eq!(
            memory_short("mac", &load, None, 15, &[600, 600, 600, 600, 0]).as_deref(),
            Some("mac has 6.8 GB of its 32.0 GB of memory free. 4 sessions that just started will take about 2.3 GB more. Keep memory free holds back 4.8 GB (15%), so no new worker, Captain or workflow run starts there now. Wait for a session to finish and try again, or lower Keep memory free in Settings › Way of working.")
        );
        assert!(memory_short("mac", &load, None, 15, &[600; 20]).unwrap().contains("20 sessions"), "more than memory holds never underflows");
    }

    #[test]
    fn a_light_worker_does_not_reserve_600_mb() {
        let young = Duration::from_secs(30);
        assert_eq!(
            (warming_mb(Warmup::LightWorker, young, 100), warming_mb(Warmup::Captain, young, 0), warming_mb(Warmup::HeavyWorker, young, 700), warming_mb(Warmup::Captain, WARMING, 0)),
            (200, 600, 0, 0)
        );
    }

    #[test]
    fn a_warming_session_still_takes_the_rest_of_its_kinds_peak_over_its_process_tree() {
        let table = Processes::listed("  10     1  102400\n  11    10  204800\n");
        assert_eq!((table.tree_mb(10), table.tree_mb(11), table.tree_mb(u32::MAX)), (300, 200, 0));
        let young = Duration::from_secs(30);
        let each: Vec<u64> = [(Warmup::Captain, 300), (Warmup::LightWorker, 200), (Warmup::HeavyWorker, 0)].iter().map(|(kind, rss)| warming_mb(*kind, young, *rss)).collect();
        assert_eq!(each, [300, 100, 600]);
    }

    #[test]
    fn a_captain_under_warn_pressure_waits_while_the_sessions_warming_up_take_more_than_is_free() {
        let mac = |free| Memory { total_mb: Some(32_768), available_mb: Some(free), pressure: Some(Pressure::Warn), os: "macOS" };
        assert_eq!(warming_short("mac", &mac(1_024), &[600, 600, 0]), Some("macOS memory pressure is warn on mac, and 2 sessions that just started will take about 1.2 GB more of the 1.0 GB it has free, so no new Captain starts there now. The hold lifts once they have warmed up, within about 2 minutes; or send it to another machine or a box.".to_owned()));
        assert_eq!(warming_short("mac", &mac(1_200), &[600, 600]), None, "what they take fits exactly");
        assert_eq!(warming_short("mac", &mac(1_024), &[]), None, "no session is warming, and the floor does not hold a Captain");
        assert_eq!(warming_short("mac", &Memory { available_mb: None, ..mac(0) }, &[600; 3]), None, "a machine that can't read its memory is not held");
    }

    #[test]
    fn a_warn_hold_counts_in_mb_where_gb_would_read_zero_or_the_same_twice() {
        let mac = |free| Memory { total_mb: Some(32_768), available_mb: Some(free), pressure: Some(Pressure::Warn), os: "macOS" };
        let amounts = |free, warming: &[u64]| warming_short("mac", &mac(free), warming).unwrap().split(", so no new Captain").next().unwrap().to_owned();
        assert_eq!(amounts(40, &[50]), "macOS memory pressure is warn on mac, and 1 session that just started will take about 50 MB more of the 40 MB it has free");
        assert_eq!(amounts(200, &[300]), "macOS memory pressure is warn on mac, and 1 session that just started will take about 300 MB more of the 200 MB it has free", "under 1 GB free");
        assert_eq!(amounts(1_100, &[600, 530]), "macOS memory pressure is warn on mac, and 2 sessions that just started will take about 1130 MB more of the 1100 MB it has free", "both read 1.1 GB");
        assert_eq!(amounts(1_024, &[600, 600]), "macOS memory pressure is warn on mac, and 2 sessions that just started will take about 1.2 GB more of the 1.0 GB it has free");
    }

    #[test]
    fn macos_pressure_levels_read_as_pressure() {
        assert_eq!((pressure_of(4), pressure_of(2), pressure_of(1), pressure_of(0)), (Some(Pressure::Critical), Some(Pressure::Warn), Some(Pressure::Normal), None));
    }

    #[test]
    fn critical_pressure_holds_a_machine_with_plenty_free() {
        let mac = Memory { total_mb: Some(32_768), available_mb: Some(10_240), pressure: Some(Pressure::Critical), os: "macOS" };
        assert_eq!(
            memory_short("mac", &mac, Some(3_072), 15, &[]).as_deref(),
            Some("macOS memory pressure is critical on mac, and pinned with its sessions and workers uses 3.0 GB, so no new worker, Captain or workflow run starts there now, whatever Keep memory free holds back. Wait for a session to finish and try again.")
        );
        assert!(memory_short("mac", &mac, None, 0, &[]).unwrap().contains("macOS memory pressure is critical"), "Keep memory free off still holds it");
        assert_eq!(memory_short("mac", &Memory { pressure: Some(Pressure::Normal), ..mac }, None, 15, &[]), None);
    }

    #[test]
    fn linux_pressure_is_warn_past_ten_percent_stalled_and_critical_once_every_task_stalls() {
        let full = |avg10: &str| format!("some avg10=50.00 avg60=3.00 avg300=1.00 total=1\nfull avg10={avg10} avg60=0.00 avg300=0.00 total=1\n");
        assert_eq!(
            (pressure_of_psi("some avg10=12.50 avg60=3.00 avg300=1.00 total=1"), pressure_of_psi("some avg10=0.01 avg60=0.04 avg300=0.01 total=2\nfull avg10=0.01 avg60=0.04 avg300=0.01 total=2\n"), pressure_of_psi(&full("10.50")), pressure_of_psi(&full("2.00")), pressure_of_psi("")),
            (Some(Pressure::Warn), Some(Pressure::Normal), Some(Pressure::Critical), Some(Pressure::Warn), None)
        );
    }

    #[test]
    fn a_box_cgroup_caps_what_linux_says_is_free() {
        let meminfo = "MemTotal:       259072000 kB\nMemFree:        60000000 kB\nMemAvailable:   183500000 kB\n";
        let boxed = Cgroup { max: Some("8589934592\n".into()), current: Some("2883264512\n".into()), stat: Some("anon 400000000\ninactive_file 2379882496\nactive_file 1000\n".into()) };
        assert_eq!(linux_memory(meminfo, &boxed, &["some avg10=0.01 avg60=0.04 avg300=0.01 total=2"]), Memory { total_mb: Some(8_192), available_mb: Some(7_711), pressure: Some(Pressure::Normal), os: "Linux" });
        let uncapped = Cgroup { max: Some("max\n".into()), ..boxed };
        assert_eq!(linux_memory(meminfo, &uncapped, &[] as &[&str]), Memory { total_mb: Some(253_000), available_mb: Some(179_199), pressure: None, os: "Linux" });
        assert_eq!(linux_memory(meminfo, &Cgroup::default(), &[] as &[&str]).available_mb, Some(179_199), "no cgroup files");
    }

    #[test]
    fn a_cgroup_with_no_cap_reads_the_hosts_critical_pressure_over_its_own_calm_one() {
        let root = std::env::temp_dir().join(format!("pinned-load-uncapped-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("proc/meminfo", "MemTotal:       259072000 kB\nMemAvailable:   183500000 kB\n");
        write("proc/self/cgroup", "0::/system.slice/pinned.service\n");
        write("proc/pressure/memory", "some avg10=80.00 avg60=40.00 avg300=9.00 total=99\nfull avg10=55.00 avg60=20.00 avg300=4.00 total=77\n");
        write("sys/fs/cgroup/system.slice/pinned.service/memory.max", "max\n");
        write("sys/fs/cgroup/system.slice/pinned.service/memory.current", "2883264512\n");
        write("sys/fs/cgroup/system.slice/pinned.service/memory.pressure", "some avg10=0.01 avg60=0.04 avg300=0.01 total=2\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=1\n");
        assert_eq!(memory_under(&root).pressure, Some(Pressure::Critical), "the host stalls, so the slice's sessions stall with it");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_box_reads_the_worse_of_its_own_cgroups_memory_pressure_and_the_hosts() {
        let root = std::env::temp_dir().join(format!("pinned-load-psi-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("proc/meminfo", "MemTotal:       259072000 kB\nMemAvailable:   183500000 kB\n");
        write("proc/self/cgroup", "0::/box/agent\n");
        write("proc/pressure/memory", "some avg10=0.01 avg60=0.04 avg300=0.01 total=2\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=1\n");
        write("sys/fs/cgroup/box/agent/memory.max", "8589934592\n");
        write("sys/fs/cgroup/box/agent/memory.current", "2883264512\n");
        write("sys/fs/cgroup/box/agent/memory.pressure", "some avg10=35.00 avg60=9.00 avg300=2.00 total=9\nfull avg10=4.00 avg60=1.00 avg300=0.10 total=3\n");
        assert_eq!(memory_under(&root), Memory { total_mb: Some(8_192), available_mb: Some(5_442), pressure: Some(Pressure::Warn), os: "Linux" }, "the box stalls on its cap while the host is calm");
        std::fs::remove_file(root.join("sys/fs/cgroup/box/agent/memory.pressure")).unwrap();
        assert_eq!(memory_under(&root).pressure, Some(Pressure::Normal), "a cgroup with no memory.pressure reads the host's");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pinned_counts_itself_and_every_process_under_it() {
        let table = table_of("  10     1  2048\n  11    10  4096\n  12    11  1024\n  13     1  8192\nbad line\n");
        assert_eq!((tree_mb(&table, 10), tree_mb(&table, 13), tree_mb(&table, 99)), (7, 8, 0));
    }

    #[test]
    fn this_machines_sample_reads_a_disk() {
        let load = sample(&std::env::temp_dir(), Memory { total_mb: Some(32_768), available_mb: Some(1_024), pressure: None, os: "macOS" });
        assert!(load.cpus.is_some_and(|c| c > 0), "{load:?}");
        assert_eq!((load.mem_total_mb, load.mem_available_mb), (Some(32_768), Some(1_024)), "the memory it is given");
        #[cfg(unix)]
        assert!(load.disk_total_mb.is_some_and(|total| total > 0) && load.disk_free_mb.is_some(), "{load:?}");
        #[cfg(unix)]
        assert!(Processes::read().is_some_and(|table| table.pinned_mb() > 0), "the test process holds memory");
    }
}
