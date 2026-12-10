/** The app is written in English, so its dates and times are too, whatever the browser's language is. */
const APP_LOCALE = "en-US";

const TAURI = window.__TAURI__ ?? null;
document.documentElement.dataset.shell = TAURI ? "app" : "web";
if (!TAURI && "serviceWorker" in navigator) navigator.serviceWorker.register("sw.js").catch(() => {});

const invoke = TAURI ? TAURI.core.invoke : (cmd) => Promise.reject(`${cmd} only works in the app`);
const listen = (event, handler) => TAURI?.event.listen(event, ({ payload }) => handler(payload));

function load(key) {
  try {
    return localStorage.getItem(key);
  } catch {}
}
function save(key, value) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {}
}

/** The calls `Call::may_wait` lets the hub run off a machine's ordered call queue. */
const MAY_WAIT = new Set(["run", "state", "run_now", "pull_request", "pr_status", "favicon", "regenerate_title", "stop_turn", "pr_list", "pr_action", "thread", "read_session", "repo_look", "workspace", "project_history", "diff", "ports", "editors", "open_in", "commands", "files", "skills", "read_skill", "save_skill", "branches", "checkout", "list_projects", "list_accounts", "account_ids", "add_account", "set_account_key", "remove_account", "sign_in", "switch_account", "set_model", "token_usage", "usage_limits", "pull_requests", "pull_request_stack", "pull_request_filter_options", "pull_request_files", "page_meta", "refs", "checkout_pr", "git", "set_workspace", "read_file", "read_upload", "read_image", "file_url", "watch_pr", "write_file", "search", "pr_edit", "pr_comment", "pr_review", "pr_rerun", "pr_guide", "pr_change", "pr_candidates", "pr_stack", "device_hub", "device", "device_agents", "subagent", "rewind", "fork", "save_file", "create_project", "publish_project", "busy_shells", "search_threads", "memory_search", "memory_save", "memory_forget", "memory_set_weight", "memory_status", "update_self", "project_scripts", "mcp_servers", "mcp_importable", "escalation_request", "escalation_decision", "tabs", "sync_stopped", "sync_limit", "global_orchestrator_settings", "auto_archive_settings", "compaction_settings", "session_costs", "usage_prices", "git_remote", "browse", "clone"]);
/**
 * The calls of `MAY_WAIT` the app keeps in order with keystrokes: Stop types its keys over two
 * seconds, a model change restarts the session typed keys go to, and Run now opens one tab for a
 * run only when its calls come one at a time.
 */
const KEPT_WITH_KEYS = new Set(["stop_turn", "set_model", "run_now"]);
/**
 * The calls the hub keeps in order that the app still runs off its main thread: a start waits on
 * the hub for the account's taste and runs git before claude spawns. The app types into a tab only
 * once its start answers, and the machine holds the keys typed into a tab that wakes from sleep.
 */
const STARTS = new Set(["start_claude", "wake"]);
/** The calls machine_call_slow runs off the app's main thread, where machine_call runs keystrokes in order. */
const WAITING_CALLS = new Set([...[...MAY_WAIT].filter((cmd) => !KEPT_WITH_KEYS.has(cmd)), ...STARTS]);

function rpcDedupKey(call) {
  if (!call || typeof call !== "object") return null;
  return call.tab != null ? `tab:${call.tab}` : null;
}

function measuredInvoke(transport, op, command, args, dedupKey = null) {
  const done = globalThis.pinnedPerf?.startRpc(transport, op, dedupKey);
  return invoke(command, args).then(
    (res) => (done?.(true), res),
    (err) => (done?.(false, err), Promise.reject(err)),
  );
}

const localTransport = {
  call: (call) =>
    WAITING_CALLS.has(call.cmd)
      ? measuredInvoke("local-async", call.cmd, "machine_call_slow", { call }, rpcDedupKey(call))
      : measuredInvoke("local-sync", call.cmd, "machine_call", { call }, rpcDedupKey(call)),
  // The app quits with its last tab while signed out, so this close goes through its own command.
  close: (tab) => measuredInvoke("local-sync", "close_tab", "close_tab", { tab }, tab != null ? `tab:${tab}` : null),
  attach(tab, sink) {
    const output = new TAURI.core.Channel();
    output.onmessage = (bytes) => sink.write(new Uint8Array(bytes));
    return invoke("attach_tab", { tab, output });
  },
  detach: (tab) => invoke("detach_tab", { tab }),
};
globalThis.localTransport = localTransport;
