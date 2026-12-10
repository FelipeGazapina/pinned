/** The Accounts page: the agent accounts of one machine, each signed in to its CLI in a home of its own. */
const PROVIDERS = { claude: "Claude Code", antigravity: "Antigravity", codex: "Codex", cursor: "Cursor", "opencode-go": "OpenCode Go" };
/** The built-in accounts in the order a machine lists them, `Provider::ALL`. */
const BUILTIN_ORDER = ["claude", "codex", "cursor", "antigravity"];

/** The Accounts page on `machine` as it opens. `tokenKept` is the account the hub removed there
 * while it kept its box Claude token, and `retryingToken` that the user asked to delete it again. */
const accountsUiOn = (machine) => ({ machine, removing: null, sending: false, replacing: null, error: "", tokenKept: null, retryingToken: false });
let accountsUi = accountsUiOn(LOCAL);

/** The selected machine as a sentence names it. */
const accountsWhere = () => (accountsUi.machine === LOCAL ? "this computer" : machineName(accountsUi.machine));

/** The hub checks the workflows that run on an account and deletes its box Claude token, so a
 * signed-in app removes even this computer's accounts through it. With the hub away, the machine
 * refuses and says why. */
const removeAccountOn = (machine, call) => (machine === LOCAL && account?.machine_id && hubUp() ? hub.transport(account.machine_id).call(call) : callOn(machine, call));

/** `list` with `added` where the machine lists it: the built-in accounts first, in their order, then the added ones. */
function withAccount(list, added) {
  const rest = list.filter((a) => a.id !== added.id);
  const rank = (a) => (a.builtin ? BUILTIN_ORDER.indexOf(a.id) : BUILTIN_ORDER.length);
  const at = rest.findIndex((a) => rank(a) > rank(added));
  return at < 0 ? [...rest, added] : [...rest.slice(0, at), added, ...rest.slice(at)];
}

function showAccountsPage() {
  if (!machines.get(accountsUi.machine)?.view.online) accountsUi = accountsUiOn(onlineMachines()[0]);
  const asked = agentAsking("add_account")?.args;
  const choice = !asked ? "claude" : asked.auth === "opencode-go" ? "opencode-go" : asked.provider;
  settingsPage.innerHTML = `<h2>Accounts</h2>
    ${machineChipsHtml(accountsUi.machine, "accounts-machine")}
    <p class="hint">Each project runs and pays for its sessions with the account you pick for it under Projects. Accounts are kept per machine.</p>
    <div id="account-list"></div>
    <form class="card add-account">
      <div class="card-head"><div><b>Add an account</b><div class="hint">Another subscription or login, kept apart from the others on ${esc(machineName(accountsUi.machine))}</div></div></div>
      ${agentAskingHtml("add_account")}
      <div class="row"><select name="provider"${asked ? " disabled" : ""}>${options(Object.keys(PROVIDERS), (p) => PROVIDERS[p], choice)}</select>
        <input name="name" placeholder="Work" autocomplete="off" spellcheck="false"${asked ? ` value="${esc(asked.name)}" readonly` : ""}>
        <input name="key" type="password" placeholder="OpenCode Go API key (oc_sk_...)" autocomplete="off" spellcheck="false" hidden>
        <button class="primary">Add account</button></div>
      <p class="error" id="add-account-error"></p>
    </form>`;
  const form = settingsPage.querySelector(".add-account");
  const toggleKey = () => {
    const go = form.provider.value === "opencode-go";
    form.key.hidden = !go;
    form.key.required = go;
    if (go) form.key.focus();
  };
  form.provider.onchange = toggleKey;
  if (asked) toggleKey();
  form.onsubmit = (e) => {
    e.preventDefault();
    addAccount(form);
  };
  loadAccountList();
}

async function loadAccountList() {
  const { machine } = accountsUi;
  const list = document.getElementById("account-list");
  if (!machine) return (list.innerHTML = `<p class="empty">No machine is online.</p>`);
  list.innerHTML = `<p class="hint">Loading the accounts…</p>`;
  try {
    await accountsOf(machine, true);
  } catch (e) {
    accountsUi.error = String(e);
  }
  if (accountsUi.machine !== machine) return;
  const kept = accountsUi.tokenKept;
  if (kept && (machines.get(machine).accounts ?? []).some((a) => a.id === kept.id)) accountsUi = { ...accountsUi, tokenKept: null, retryingToken: false };
  if (page === "accounts") drawAccountList();
}

/** An account's CLI on `machine` answered who is signed in otherwise than the list showed: list
 * again, and redraw the page while it shows that machine. */
function accountsChanged(machine) {
  accountsOf(machine, true).then(() => accountsUi.machine === machine && page === "accounts" && drawAccountList(), console.warn);
}

function drawAccountList() {
  const list = document.getElementById("account-list");
  if (!list) return;
  const accounts = machines.get(accountsUi.machine)?.accounts ?? [];
  list.innerHTML = `${accounts.map(accountCardHtml).join("")}${tokenKeptHtml(accounts)}${removedBuiltinsHtml(accounts)}<p class="error">${esc(accountsUi.error)}</p>`;
  const input = list.querySelector(`[data-account="${accountsUi.replacing}"] [name=key]`);
  input?.focus();
}

/** What stopped a limited account, and when it lifts when the provider said. */
function limitText(a) {
  const when = a.limit_resume_at ? new Date(a.limit_resume_at * 1000).toLocaleString([], { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" }) : "";
  const next = a.limit_plan ? ". Sign in again after upgrading the plan." : when ? `. Resumes ${when}.` : ". pinned tries it again soon.";
  return `Limited: ${a.limit_reason || "a usage limit stopped this account"}${next} Delegated tasks go to the next model on the ladder.`;
}

/** The built-in accounts the user removed from this machine, each a provider's own id, to add back. */
function removedBuiltinsHtml(accounts) {
  if (!accounts.length) return "";
  const removed = BUILTIN_ORDER.filter((p) => !accounts.some((a) => a.id === p));
  return removed.length
    ? `<div class="card removed-accounts"><div class="hint">Removed from ${esc(accountsWhere())}. Add one back to use it there again.</div>
        <div class="actions start">${removed.map((p) => `<button class="secondary" data-action="add-back-account" data-provider="${p}">Add back ${esc(PROVIDERS[p])}</button>`).join("")}</div></div>`
    : "";
}

/** `machines` as a sentence lists them. */
const listed = (machines) => (machines.length < 2 ? machines.join("") : `${machines.slice(0, -1).join(", ")} and ${machines.at(-1)}`);

/** The box Claude token notice for the account `id`, named `name`, from what the hub answered its
 * removal. A hub before `have` and `unanswered` counts every machine it names as having it. */
function tokenKeptOf(id, name, answer) {
  const have = answer.have ?? answer.machines ?? [];
  return { id, name, why: answer.box_claude_token_kept, have, unanswered: answer.have ? (answer.unanswered ?? []) : [], boxes: answer.boxes ?? [] };
}

/** The account the hub removed while its box Claude token stayed: kept for the machines that have
 * the account, else with a way to delete the token again, which asks first and which the hub
 * checks again, as when it was kept only for machines that did not answer. Gone once the machine
 * lists the account again. */
function tokenKeptHtml(accounts) {
  const kept = accountsUi.tokenKept;
  if (!kept || accounts.some((a) => a.id === kept.id)) return "";
  const where = esc(accountsWhere());
  if (kept.have.length) return `<div class="card token-kept" data-account="${esc(kept.id)}"><p>${esc(kept.name)} is removed from ${where}. The hub keeps its box Claude token: ${esc(kept.why)}.</p></div>`;
  const one = kept.unanswered.length === 1;
  const why = kept.boxes?.length
    ? `${esc(kept.name)} is removed from ${where}. The hub keeps its box Claude token for now: ${esc(kept.why)}.`
    : kept.unanswered.length
      ? `${esc(kept.name)} is removed from ${where}. The hub keeps its box Claude token for now: ${esc(listed(kept.unanswered))} did not answer, so it cannot tell whether ${one ? "it still has" : "they still have"} ${esc(kept.name)}. Delete the token again once ${one ? "it is" : "they are"} online.`
      : `${esc(kept.name)} is removed from ${where}, but the hub could not delete its box Claude token: ${esc(kept.why)}`;
  const { sending, retryingToken } = accountsUi;
  const ask = retryingToken
    ? `<div class="confirm">Delete the box Claude token kept for ${esc(kept.name)}? Boxes can no longer sign in as ${esc(kept.name)}.
         <span class="actions start"><button class="secondary danger" data-action="confirm-remove-account-token"${sending ? " disabled" : ""}>${sending ? "Deleting…" : "Delete token"}</button>
         <button class="secondary" data-action="cancel-remove-account-token"${sending ? " disabled" : ""}>Cancel</button></span></div>`
    : `<div class="actions start"><button class="secondary danger" data-action="retry-remove-account-token">Delete the token again</button></div>`;
  return `<div class="card token-kept" data-account="${esc(kept.id)}"><p>${why}</p>${ask}</div>`;
}

/** The accounts of `machine` with `added`, which takes back a box Claude token notice for it. */
function accountAdded(machine, added) {
  setAccounts(machine, withAccount(machines.get(machine).accounts ?? [], added));
  if (accountsUi.machine === machine && accountsUi.tokenKept?.id === added.id) accountsUi = { ...accountsUi, tokenKept: null, retryingToken: false };
}

function accountCardHtml(a) {
  const go = a.auth === "opencode-go";
  const status = !a.signed_in ? "Not signed in" : a.email ? `Signed in as ${[a.email, a.org, a.plan].filter(Boolean).join(" · ")}` : "Signed in";
  const where = esc(accountsWhere());
  const token = settings.box_claude_tokens?.[a.id] ? "The box Claude token kept for it is deleted once no other computer has it. " : "";
  const kept = go
    ? `${token}Its API key is deleted from ${where}.`
    : `${token}The ${esc(a.provider_name)} CLI's own login stays on ${where}, so adding it again finds it signed in.`;
  const confirm =
    accountsUi.removing === a.id
      ? `<div class="confirm" data-account="${esc(a.id)}">Remove ${esc(a.name)} on ${where}? Boxes and your other computers keep their own accounts.
           Running workers and Captains are not stopped: removal is refused while a tab, task, project, workflow or worker profile uses it. ${kept}
           <span class="actions start"><button class="secondary danger" data-action="confirm-remove-account"${accountsUi.sending ? " disabled" : ""}>${accountsUi.sending ? "Removing…" : "Remove"}</button>
           <button class="secondary" data-action="cancel-remove-account"${accountsUi.sending ? " disabled" : ""}>Cancel</button></span></div>`
      : "";
  const replace =
    go && accountsUi.replacing === a.id
      ? `<div class="replace-key">${agentAsking("set_account_key")?.args.account === a.id ? agentAskingHtml("set_account_key") : ""}<input name="key" type="password" placeholder="oc_sk_..." autocomplete="off" spellcheck="false">
           <button class="primary" data-action="save-account-key">Save key</button>
           <button class="secondary" data-action="cancel-account-key">Cancel</button>
           <p class="error" data-key-error></p></div>`
      : "";
  const action = go
    ? `<button class="secondary" data-action="replace-account-key">Replace key</button>`
    : `<button class="${a.signed_in ? "secondary" : "primary"}" data-action="sign-in-account">${a.signed_in ? "Sign in again" : "Sign in"}</button>`;
  const limit = a.limited ? `<p class="limit-note" data-limit>${esc(limitText(a))}</p>` : "";
  return `<div class="card" data-account="${esc(a.id)}">
      <div class="card-head"><span class="logo ${go ? "opencode" : esc(a.provider)}">${go || a.provider === "antigravity" ? icon(go ? "opencode" : "antigravity") : a.provider === "codex" ? "◎" : a.provider === "cursor" ? "▸" : "✳"}</span>
        <div><b>${esc(a.name)}</b><div class="hint">${esc(a.provider_name)}${a.builtin ? " · built in" : ""}</div></div>${a.limited ? `<span class="pill limited">Limited</span>` : ""}</div>
      <p>${esc(status)}</p>
      ${limit}
      <div class="actions start">${action}
        ${a.id === DEFAULT_ACCOUNT ? "" : `<button class="secondary danger" data-action="remove-account">Remove</button>`}</div>
      ${replace}
    </div>${confirm}`;
}

async function addAccount(form) {
  const error = document.getElementById("add-account-error");
  const choice = form.provider.value;
  const go = choice === "opencode-go";
  const name = form.name.value.trim();
  const key = form.key.value.trim();
  if (!name) return (error.textContent = "Name the account.");
  if (go && !key) return (error.textContent = "Paste the OpenCode Go API key.");
  error.textContent = "";
  form.querySelector("button").disabled = true;
  const { machine } = accountsUi;
  try {
    const call = { cmd: "add_account", provider: go ? "claude" : choice, name, auth: go ? "opencode-go" : undefined, key: go ? key : undefined };
    const added = await (agentApproval(call) ?? callOn(machine, call));
    accountAdded(machine, added);
    form.name.value = "";
    form.key.value = "";
    form.provider.value = "claude";
    form.key.hidden = true;
    form.key.required = false;
    drawAccountList();
  } catch (e) {
    error.textContent = String(e);
  }
  form.querySelector("button").disabled = false;
}

const cardAccount = (button) => button.closest("[data-account]").dataset.account;

Object.assign(actions, {
  "accounts-machine"(button) {
    accountsUi = accountsUiOn(button.dataset.machine);
    showAccountsPage();
  },
  async "sign-in-account"(button) {
    button.disabled = true;
    accountsUi.error = "";
    try {
      await signIn(accountsUi.machine, cardAccount(button));
    } catch (e) {
      accountsUi.error = String(e);
      drawAccountList();
    }
  },
  "replace-account-key"(button) {
    accountsUi = { ...accountsUi, replacing: cardAccount(button), removing: null, error: "" };
    drawAccountList();
  },
  "cancel-account-key"() {
    if (agentAsking("set_account_key")) forgetAgentApproval();
    accountsUi = { ...accountsUi, replacing: null };
    drawAccountList();
  },
  async "save-account-key"(button) {
    const card = button.closest("[data-account]");
    const account = card.dataset.account;
    const input = card.querySelector("[name=key]");
    const error = card.querySelector("[data-key-error]");
    const key = input.value.trim();
    if (!key) return (error.textContent = "Paste the OpenCode Go API key.");
    button.disabled = true;
    error.textContent = "";
    try {
      const call = { cmd: "set_account_key", account, key };
      const saved = await (agentApproval(call) ?? callOn(accountsUi.machine, call));
      setAccounts(accountsUi.machine, (machines.get(accountsUi.machine).accounts ?? []).map((a) => (a.id === account ? saved : a)));
      accountsUi.replacing = null;
      drawAccountList();
    } catch (e) {
      error.textContent = String(e);
      button.disabled = false;
    }
  },
  async "add-back-account"(button) {
    const { machine } = accountsUi;
    const { provider } = button.dataset;
    button.disabled = true;
    accountsUi.error = "";
    let error = "";
    try {
      accountAdded(machine, await callOn(machine, { cmd: "add_account", provider, name: PROVIDERS[provider] }));
    } catch (e) {
      error = String(e);
    }
    if (accountsUi.machine !== machine) return;
    accountsUi.error = error;
    drawAccountList();
  },
  "remove-account"(button) {
    accountsUi = { ...accountsUi, removing: cardAccount(button), replacing: null };
    drawAccountList();
  },
  "cancel-remove-account"() {
    accountsUi = { ...accountsUi, removing: null };
    drawAccountList();
  },
  "confirm-remove-account"() {
    return accountsUi.removing && removeAccount(accountsUi.removing);
  },
  "retry-remove-account-token"() {
    accountsUi = { ...accountsUi, retryingToken: true };
    drawAccountList();
  },
  "cancel-remove-account-token"() {
    accountsUi = { ...accountsUi, retryingToken: false };
    drawAccountList();
  },
  "confirm-remove-account-token"() {
    const kept = accountsUi.tokenKept;
    if (!accountsUi.retryingToken || !kept || kept.have.length) return;
    if ((machines.get(accountsUi.machine).accounts ?? []).some((a) => a.id === kept.id)) {
      accountsUi = { ...accountsUi, tokenKept: null, retryingToken: false };
      return drawAccountList();
    }
    return removeAccount(kept.id, true);
  },
});

/** Removes the account `id`, once however often it is asked, or with `tokenOnly` deletes only the
 * box Claude token the hub kept for it, which never removes the account. A removal whose token the
 * hub kept still takes the account off the list, and keeps the token's account to try again. A
 * refused token deletion lists the machine's accounts again, since `id` may be back there, and
 * then drops the token's notice with it. */
async function removeAccount(id, tokenOnly = false) {
  const { machine, sending } = accountsUi;
  if (sending) return;
  const name = (machines.get(machine).accounts ?? []).find((a) => a.id === id)?.name ?? accountsUi.tokenKept?.name ?? id;
  accountsUi = { ...accountsUi, sending: true, error: "" };
  drawAccountList();
  let error = "";
  let tokenKept = accountsUi.tokenKept;
  try {
    const answer = await removeAccountOn(machine, tokenOnly ? { cmd: "remove_account", account: id, token_only: true } : { cmd: "remove_account", account: id });
    if (!tokenOnly) setAccounts(machine, (machines.get(machine).accounts ?? []).filter((a) => a.id !== id));
    if (answer?.box_claude_token_kept) tokenKept = tokenKeptOf(id, name, answer);
    else if (tokenKept?.id === id) tokenKept = null;
  } catch (e) {
    error = String(e);
    if (tokenOnly) {
      await accountsOf(machine, true).catch(() => {});
      if ((machines.get(machine).accounts ?? []).some((a) => a.id === id)) tokenKept = null;
    }
  }
  if (accountsUi.machine !== machine) return;
  accountsUi = { ...accountsUi, removing: null, sending: false, error, tokenKept, retryingToken: false };
  drawAccountList();
}
settingsSection({ page: "accounts", label: "Accounts", icon: "users", show: () => showAccountsPage(), search: [{ title: "Accounts", terms: ["claude code antigravity google gemini codex cursor opencode go api key sign in login add remove agent account home"] }] });
