// Fake hub for the Needs you proof (#723 U6/U9). Loaded before the app's scripts: it signs the web
// page in and replaces WebSocket with one that answers `auth` with hello, pushes the account's cards,
// and replies to calls. `answer_ask` needs the unlock (password "proof"), as the real hub's
// owner_only does. Every frame the app sends is kept in window.__sent.
localStorage.setItem("hub-token", "proof-token");
(() => {
  const now = Math.floor(Date.now() / 1000);
  const M = "11111111-1111-4111-8111-111111111111";
  const machine = { id: M, name: "mac-mini", os: "macos", online: true, last_seen: now };
  const questionnaire = {
    id: "q-7",
    title: "Checkout redesign",
    at: now - 600,
    questions: [
      { header: "Branch", question: "Base the fix on main or on release/0.18?", changes: "which branch the PR targets", options: [{ label: "main", recommended: true, description: "Ships with 0.19" }, { label: "release/0.18", description: "Ships as 0.18.9" }] },
      { header: "Screens", question: "Which screens get the new layout?", options: [{ label: "Phone" }, { label: "Desktop" }, { label: "Tablet" }], multi_select: true },
    ],
  };
  const tab = { id: "tab-4", cwd: "/w/site", bypass: true, running: true, status: "needs-input", interrupted: true, message: "Claude has questions", ask_detail: "Base the fix on main or on release/0.18?", title: "Fix the checkout", opened: 1, updated: now - 90, questions: questionnaire };
  const asker = (role, project) => ({ kind: "session", machine: M, machine_name: "mac-mini", tab: "tab-9", role, ...(project ? { project } : {}) });
  const captain = asker("captain", "github.com/acme/site");
  const orchestrator = asker("global_orchestrator");
  const answer = (question, choice, at, queued = true) => ({ question, choice, rev: 1, by: "you", at, queued });
  let asks = [
    {
      id: "6f1c0000-0000-4000-8000-000000000001",
      scope: "captain:github.com/acme/site",
      card: {
        id: "r5-aviso",
        group: "site",
        tag: "#123",
        title: "Send the fix notice to the client?",
        ctx: ["The login fix shipped in `v0.18.8` and the suite passed.", "Diff: https://github.com/acme/site/pull/123"],
        more: ["The notice goes out from `support@acme.example`."],
        qs: [{ id: "send", q: "Send the notice now?", opts: [{ label: "Send" }, { label: "Not yet", description: "Wait for the client's reply" }], rec: 0 }],
      },
      answers: [],
      note: "",
      asker: captain,
      created_at: now - 300,
      state: { kind: "open" },
    },
    {
      id: "6f1c0000-0000-4000-8000-000000000002",
      scope: "orchestrator",
      card: {
        id: "r5-deploy",
        group: "pinned",
        tag: "PR #731",
        title: "Deploy 0.18.9 to the hub today?",
        ctx: ["Agent text stays text: <img src=x onerror=alert(1)> and javascript:alert(1) are not markup.", "Release notes: https://github.com/acme/pinned/pull/731"],
        qs: [
          { id: "deploy", q: "Deploy today?", opts: [{ label: "Today" }, { label: "Tomorrow morning" }], rec: 0 },
          { id: "tell", q: "Tell the team in #releases?", opts: [{ label: "Yes" }, { label: "No" }] },
        ],
      },
      answers: [],
      note: "",
      asker: orchestrator,
      created_at: now - 900,
      state: { kind: "open" },
    },
    {
      id: "6f1c0000-0000-4000-8000-000000000003",
      scope: "captain:github.com/acme/site",
      card: { id: "r4-copy", group: "site", title: "Use the new hero copy?", ctx: ["Marketing sent two versions."], qs: [{ id: "copy", q: "Which copy?", opts: [{ label: "Version A" }, { label: "Version B" }] }] },
      answers: [answer("copy", 0, now - 120)],
      note: "",
      asker: captain,
      created_at: now - 1800,
      state: { kind: "open" },
    },
    {
      id: "6f1c0000-0000-4000-8000-000000000004",
      scope: "captain:github.com/acme/site",
      card: { id: "r3-merge", group: "site", tag: "#118", title: "Merge the login fix?", ctx: ["Review passed."], qs: [{ id: "merge", q: "Merge PR #118?", opts: [{ label: "Merge" }, { label: "I review first" }] }] },
      answers: [answer("merge", 0, now - 4 * 3600)],
      note: "Merge after lunch.",
      asker: captain,
      created_at: now - 5 * 3600,
      state: { kind: "closed", at: now - 3 * 3600, how: "done" },
    },
    {
      id: "6f1c0000-0000-4000-8000-000000000005",
      scope: "orchestrator",
      card: { id: "r2-release", group: "pinned", title: "Cut 0.18.8 on Friday?", ctx: ["CI was red."], qs: [{ id: "cut", q: "Cut it Friday?", opts: [{ label: "Yes" }, { label: "No" }] }] },
      answers: [],
      note: "",
      asker: orchestrator,
      created_at: now - 3 * 86400,
      state: { kind: "closed", at: now - 2 * 86400, how: "withdrawn" },
    },
  ];
  const LOCKED = "unlock with your password in the app to do this";
  let unlocked = false;
  window.__sent = [];
  window.__fakeAsks = () => asks;

  class FakeSocket {
    static OPEN = 1;
    constructor(url) {
      this.url = url;
      this.readyState = 0;
      setTimeout(() => {
        this.readyState = 1;
        this.onopen?.();
      }, 20);
    }
    push(frame) {
      setTimeout(() => this.onmessage?.({ data: JSON.stringify(frame) }), 5);
    }
    reply(id, result) {
      this.push("err" in result ? { type: "reply", id, err: result.err } : { type: "reply", id, ok: result.ok });
    }
    close() {
      this.readyState = 3;
    }
    send(text) {
      const frame = JSON.parse(text);
      window.__sent.push(frame);
      if (frame.type === "auth") {
        this.push({ type: "hello", account: { id: "acct-1", email: "owner@example.test" }, machines: [machine], tabs: { [M]: [tab] } });
        this.push({ type: "asks", items: asks });
        return;
      }
      if (frame.type === "hub") return this.reply(frame.id, this.hub(frame.call));
      if (frame.type === "call") return this.reply(frame.id, frame.call.cmd === "answer_questions" ? { ok: null } : { err: "the fake hub has no such call" });
    }
    hub(call) {
      switch (call.cmd) {
        case "confirmations":
          return { ok: [] };
        case "unlock":
          if (call.password !== "proof") return { err: "wrong password" };
          unlocked = true;
          return { ok: { token: "unlock-token", until: now + 3600 } };
        case "answer_ask": {
          if (!unlocked) return { err: LOCKED };
          const view = asks.find((v) => v.id === call.id);
          if (!view) return { err: "this account has no such card" };
          const reply = call.reply;
          if (reply.kind === "note") view.note = reply.text;
          else {
            const before = view.answers.find((a) => a.question === reply.question);
            view.answers = [...view.answers.filter((a) => a !== before), { question: reply.question, choice: reply.option, rev: (before?.rev ?? 0) + 1, by: "you", at: Math.floor(Date.now() / 1000), queued: true }];
          }
          asks = asks.map((v) => (v.id === view.id ? structuredClone(view) : v));
          this.push({ type: "asks", items: asks });
          return { ok: view };
        }
        default:
          return { err: "the fake hub has no such call" };
      }
    }
  }
  window.WebSocket = FakeSocket;
})();
