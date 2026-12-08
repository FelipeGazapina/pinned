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

/** The calls `Call::may_wait` lets run out of order, which machine_call would run on the app's main thread. */
const WAITING_CALLS = new Set(["run", "pull_request", "pr_status", "favicon", "regenerate_title", "pr_action", "thread", "workspace", "project_history", "diff", "ports", "editors", "open_in", "commands", "files", "skills", "read_skill", "save_skill", "branches", "checkout", "token_usage", "pull_requests", "page_meta", "refs", "read_file", "write_file", "search", "pr_edit", "pr_comment", "pr_review", "pr_rerun", "pr_guide", "pr_change", "pr_candidates", "pr_stack", "device_hub", "subagent", "rewind", "fork", "save_file", "pr_list", "checkout_pr", "set_workspace", "git", "create_project", "publish_project", "pull_request_stack", "usage_limits", "busy_shells", "search_threads", "pull_request_filter_options", "pull_request_files", "file_url", "watch_pr", "device", "device_agents", "list_projects", "list_accounts", "add_account", "set_account_key", "remove_account", "sign_in", "switch_account", "update_self"]);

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
