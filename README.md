# pinned

Claude Code in a small panel that stays on top of everything on macOS, including fullscreen
videos and fullscreen apps. When the agent finishes or needs your approval, the panel tells you
even while you're watching something else. It runs on Windows and Linux too.

pinned hosts the official `claude` CLI in a terminal. It uses your existing Claude Code login,
and it never reads your credentials or calls the Anthropic API. It runs Google's Antigravity the
same way, through its official `agy` CLI.

## Install

### Mac

1. Install [Claude Code](https://docs.anthropic.com/en/docs/claude-code) and log in with `claude`.
2. Download the `.dmg` for your Mac from [Releases](https://github.com/FelipeGazapina/pinned/releases/latest).
   Use `aarch64` for Apple silicon and `x64` for Intel.
3. Drag `pinned.app` to Applications.

The app isn't notarized by Apple, so macOS blocks the first launch of a downloaded copy.
Run this once after you install:

```sh
xattr -dr com.apple.quarantine /Applications/pinned.app
```

### Windows

1. Install [Git for Windows](https://git-scm.com/downloads/win). Claude Code runs pinned's
   statusline in its Git Bash.
2. Install Claude Code with its native installer. In PowerShell:

   ```powershell
   irm https://claude.ai/install.ps1 | iex
   ```

   Then run `claude` once and log in.
3. Download `pinned_<version>_x64-setup.exe` from
   [Releases](https://github.com/FelipeGazapina/pinned/releases/latest) and run it. It installs
   pinned for your user only, so it needs no admin rights.

The installer isn't signed, so SmartScreen warns on its first run. Click **More info**, then
**Run anyway**.

On Windows the tray icon in the taskbar takes the place of the menu-bar icon, and Ctrl takes
the place of ⌘ in every shortcut below.

### Linux

1. Install [Claude Code](https://docs.anthropic.com/en/docs/claude-code) and log in with `claude`.
2. Download one package for your CPU from
   [Releases](https://github.com/FelipeGazapina/pinned/releases/latest). `amd64` and `x86_64` are
   Intel and AMD; `arm64` and `aarch64` are ARM.
   - **AppImage**: `pinned_<version>_amd64.AppImage` or `pinned_<version>_aarch64.AppImage`.
     Make it executable and run it:

     ```sh
     chmod +x pinned_<version>_amd64.AppImage
     ./pinned_<version>_amd64.AppImage
     ```

   - **.deb**: `pinned_<version>_amd64.deb` or `pinned_<version>_arm64.deb`. Install it with apt,
     which also installs its dependencies:

     ```sh
     sudo apt install ./pinned_<version>_amd64.deb
     ```

We build on Ubuntu 22.04, so the packages are expected to work on Ubuntu 22.04 and later and on
Debian 12 and later. Both update from inside pinned. Do not confuse them with
`pinned-server-<target>` on the same release. That is the headless node binary for a server and
has no window.

Ctrl takes the place of ⌘ in every shortcut below.

## Use

- pinned starts in the project you opened most recently. Click 📁 to start `claude` in another folder.
- Drag the header to move the panel. Drag the bottom-right corner to resize it.
- Click `–` to shrink it to a pill. The pill lists your active threads, leaving out settled and
  snoozed ones, and shows what each agent is doing: working, done, or needs you. Swipe, scroll
  or drag the row to move between threads. The pill flashes when an agent finishes or asks for
  permission. Click a thread to open the panel on it.
- The header shows how much of your Claude subscription you have used, for example
  `5h 23%  7d 41%`. Each window has a thin bar: blue below 70%, amber from 70%, red from 90%.
  Hover over it to see the exact figures and when each window resets.
- Quit from the menu-bar icon (the tray icon on Windows).

From a terminal you can open a specific folder:

```sh
/Applications/pinned.app/Contents/MacOS/pinned ~/path/to/project
```

### Project orchestrator

Each project can have one orchestrator: a long-running thread that hands your requests to
workers instead of doing the work itself. Open it from a thread's menu (**Open the … orchestrator**)
or from the robot button next to the project in the project filter. Its row comes first and
says **Orchestrator**.

The orchestrator has no file-editing tools, but it can still change files with a shell command
you approve. For each request it starts a worker, an ordinary thread
marked with a robot that you can open and steer. A worker in a git project gets its own
worktree. The orchestrator talks like a session: it explains how it split the work and what it
asked of each worker, and when a worker finishes or needs input, pinned tells the orchestrator,
which reports what was done or found and what happens next. The news always reaches home:
when the orchestrator has no running session yet, it waits in a queue and is typed once the
session is idle. Any thread in a project can fan out the same way: it keeps its own
file tools and can still start workers with the `delegate_task` tool, and a worker's news goes back
to the thread that started it while no orchestrator runs.

The orchestrator needs a Claude Code or Antigravity account.

### Project memory

Every thread in a project shares a memory: your preferences, decisions, conventions and facts
about the code. Agents save to it and search it with the `memory_save`, `memory_search`,
`memory_forget` and `memory_set_weight` tools. When you send a prompt, pinned also adds the few
memories that match it best. A thread without a project has no memory.

Each memory has a weight, 1 by default, from 0.1 to 10. A heavier memory moves up to 3 places in
search results, and a lighter one down up to 3; a memory recall used in the last 30 days moves up 1 place.
How well it matches the words still decides the rest. Each time pinned adds a memory to a prompt,
that counts as a use. Searching does not count as a use. Agents change a weight with
`memory_set_weight`.

Search matches words and meaning, so a question in Portuguese finds a memory written in
English. Matching by meaning needs a model of about 530 MB. pinned downloads it in the
background after the project's first memory is saved. Until then, search matches words only.
Each project's memories are kept on your machine in pinned's config folder, not in the
repository.

To search, add or delete memories, open the **Memory** tab in the side panel. Each memory there
shows its weight, which you can change, and how many times it was used.

### Memory report

To see how much RAM pinned holds, open **Settings → Memory** in the desktop app. It shows four
groups, each with its total and its number of processes:

- **App**: pinned's own process.
- **Webview helpers**: the processes that draw pinned's window, which macOS lists in Activity
  Monitor as WebKit processes.
- **Threads and terminals**: one row per thread, per delegated task without a thread of its own,
  and per terminal. Each row counts its agent CLI or shell with everything it started, such as
  MCP servers or a dev server, and says whether it is running or idle.
- **Other**: anything else pinned started.

macOS shows the memory footprint, the figure Activity Monitor's Memory column shows. Linux
shows resident memory. A process whose figure can't be read is counted apart and says so.

The page reads the figures when it opens and when you press **Refresh**, never in the
background. **Copy** puts the report on the clipboard as plain text, ready to paste into a
GitHub issue. It holds pinned's version, the OS, the sizes and the thread titles, and no paths.
The report is not available on Windows yet.

## App view and terminal view

pinned opens in the app view, laid out like T3 Code. Press ⌘E, or click the view button, to
switch between it and the terminal view. Both views show the same running `claude` session, so
switching never restarts or interrupts it. A prompt you type in one view shows in the other.

The app view has three columns:

- **Sidebar.** Your threads, one per tab, with the project, the title Claude gave the session, the
  branch and the pull request. A thread that is working, waiting for your approval, or finished
  while you were away says so. Pinned threads (⌘⇧P) stay on top; new threads come next. Search
  matches titles, projects, branches, PR numbers and the messages themselves; ↑ and ↓ pick a
  result and Enter opens it. **All projects** narrows the list to one project. Threads idle for
  3 days move under **Settled**, and **Settle** on a row (or ⌘⇧S) moves one there now; the clock
  snoozes a thread until a time you pick, after which it shows **Woke**. ⌘Z undoes a settle,
  snooze or unpin for 5 seconds. Right-click a row to pin, settle, snooze, rename, mark it
  unread, filter by its project, copy its path, branch or session ID, or close it. Double-click
  a title to rename it. Hold ⌘ to see which row ⌘1–⌘9 opens. Drag the sidebar's edge to resize
  it; double-click the edge to reset it. ⌘B hides the sidebar.
- **Thread.** Your prompts and Claude's answers. The tool calls of a turn fold into one
  **Worked for** row; click it to see each one. A turn that changed files ends with a card of
  those files. **Open diff** shows them in the side panel. A page Claude published with its
  Artifact tool shows as a card; **Open** opens it on claude.ai. Type below and press Enter to send.
  While Claude works, the turn shows its latest thought and tool under the fold; click it to
  see the turn's steps. Enter queues your message and the red button stops the turn.
  Each agent the orchestrator spawns gets a worker card under the turn with its name, its kind,
  what it is doing now and how long it has run; click a card to see its recent steps. While any agent runs after
  Claude's turn ended, the thread and its sidebar row read **N agents working**, and you can still
  send a prompt. The menu under the prompt picks the model.
  A command that opens one of Claude's own screens, such as `/usage`, `/status`, `/mcp` or
  `/model`, shows that screen live at the end of the thread. Keys you press on it reach Claude,
  and on a touch screen its buttons send them; Esc or ✕ closes it. Sending a message closes it
  first, so your words reach the prompt rather than the screen.
  The mic next to the attach button dictates into the prompt: one tap starts a session that
  only ends when you send or tap the mic again, never on a pause. Interim speech shows as
  provisional text; each finished phrase confirms into the prompt, and typing confirms what
  is there. Transcription runs on your Mac (Apple's on-device speech, en-US/pt-BR), and a
  developer glossary steers spelling — kubectl, useState, async/await, utils.ts — the same
  ideas as the speech-to-text app, without its LLM rewrite pass.
- **Side panel.** Each thread keeps its own panel: its tabs, the one shown, its width, and
  whether it is open or maximized. **+** (⌘T while the panel is open) adds a tab, and ⌘W closes
  the shown tab before it ever closes a thread. ⌘D opens the **Diff**: one turn, the latest
  turn, **Uncommitted** changes, or **Changes** since the branch left the default branch, unified
  or split, with syntax colors, a file tree, and whitespace changes hidden by default. Click a line
  number to write a review comment; it goes into the prompt as `path:line: comment`.
  **Browser** (⌘⇧J) previews a page your project serves, such as `localhost:3000`, at a device's
  size if you like, and lists the web servers the session started and the pages you opened
  recently. **Pull request** shows the pull request the session opened: reviewers, labels,
  description, checks, a timeline, and the code with **Viewed** marks. Its menu copies the link
  or number (⌘⇧K), merges, or marks a draft ready, each after you confirm. It uses the GitHub CLI,
  so `gh` must be installed and signed in on the machine the session runs on. Click the PR number
  in the header or under the prompt to open it. **Open** in the header (⌘O) opens the thread's
  folder in an editor installed on that machine; its arrow picks which one.

The composer works like T3 Code's. Its controls pick the model (⌘⇧M), the reasoning effort
(⌘⇧E, set for that session alone through Claude Code's own menus, with Ultrathink put in the
prompt), the access mode (⌘⇧A) and Build or Plan; a narrow composer folds them into **…**. `@`
mentions a file, `$` a skill and `#` a pull request, each as a chip. The ring beside **Send** shows
how full the context window is. Before a thread's first prompt, the strip under the composer can
move it to a new git worktree (⌘⇧X) or the previous one (⌘⇧L), and **Send and new thread** is
⌘⌥Enter. The header's **+** keeps project actions, commands per project that run in a terminal of
the drawer, and the Git action commits (with a message Claude writes), pushes and opens pull
requests itself. ⌘⇧B shows the thread's details in one card.

When Claude asks something in its terminal, such as whether to trust a new folder or to allow a
command, the app view shows the question above the prompt with Claude's own options. Pick one,
or click **Terminal** to answer there. Typing instead answers it too: on a permission it declines
and tells Claude what to do instead, on a question it is your own answer, and on a plan it is
feedback that refines it. A question's options also take the keys 1 to 9. ⌘J opens the terminal
under the thread at any time; drag its top edge to resize it.

The composer keeps a draft per thread, and the sidebar marks threads with one. ⌘S sets a draft
aside in the **Stash** above the prompt. ↑ and ↓ in an empty prompt bring back the thread's
earlier prompts, and `/` lists Claude's commands with your own and your project's commands and
skills, your plugins' and those claude.ai syncs to your account. Attached files show above the prompt and go out with it. Next to the model menu (⌘⇧M),
the mode menu (⌘⇧A, or ⇧Tab in the prompt) switches Claude between Supervised, Auto-accept
edits, Plan and Auto. The branch under the prompt (⌘⇧G) switches or creates branches once Claude
is between turns, and the Git button in the header asks Claude to commit, push or open a pull
request, whichever the branch needs.

Each thread shows how long Claude worked on it and what it cost, such as `1h 12m · $3.42`, on its
row in the sidebar, on the row's hover card and in the header. The time adds up Claude's turns, not
the time the thread sat open, and counts up while a turn runs. The cost is Claude Code's own
estimate at API prices, subagents included, summed over every time the session was resumed.
Claude Code saves that total only from time to time, so it can trail a session that is still
running. Threads started from Claude Desktop or the SDK log no turn times, so they show the cost
alone.

⌘K opens the command palette: new threads, find in the thread, copy the thread ID, settings and
the other actions, then your recent threads. Type to search actions, projects, settings and every
thread; start with `>` for actions only. ⌘[ and ⌘] go back and forward through the threads and
pages you visited. The buttons at the bottom of the sidebar open two pages in place of the thread:

- **Pull requests.** The pull requests of every open project's GitHub repository, grouped into
  yours, those awaiting your review, and others, with their checks, reviews, size and labels.
  Filter by state and involvement, search GitHub, and sort by merge readiness or age. Click one to
  open it in the side panel; hold Shift for Close, Merge, Ready for review or Reopen. It uses `gh`
  on each machine.
- **Usage** (⌘U). What Claude cost and how many tokens it used over the past day or 7, 30 or 90
  days, read from Claude Code's transcripts on each machine and priced with LiteLLM's public
  price list, by model and by day. Click a model for its details, or set your own price for one
  under **Model prices**. **Limits** shows how much of the 5-hour and weekly limits is left. C, T
  and L switch between cost, tokens and limits, and ⌘⇧1 to ⌘⇧4 pick the period.

Other keys in the app view: ⌘N for a new thread (in the current project when only one is open,
otherwise it asks where), ⌘⇧N for a new thread in the current project, ⌘⌥N for one in the home
folder, ⌘⇧T to reopen the last thread you closed, ⌘⇧C to copy `claude --resume <session>`,
⌘⇧[ and ⌘⇧] for the previous or next thread, and ⌘⌥B to show or hide the side panel. On Windows and Linux these keys use Ctrl, they do nothing
while the terminal has the focus, and Ctrl+Shift+E switches views, since a shell needs Ctrl+E.

The app view has T3 Code's light and dark themes and its palettes (T3 Chat, Grove, Ocean, Ember and
Iris). Appearance follows the system until you pick Light or Dark: ⌘⌥⇧A cycles System, Light and
Dark, ⌘⌥A picks a theme, and **Settings > General** shows them all, a palette per appearance if you
like. ⌘⌥⇧T opens the theme editor, which builds a theme from a background and an accent, or color by
color under Advanced, and previews it on the app as you go. The terminal view stays dark.

## Tabs

The **＋** button in the tab bar (or ⌘T) lists your projects, most recent first: every folder
you opened with 📁, ＋, or from a terminal. Pick one (arrow keys and Enter work) to open a tab on
it, or choose **Open folder…** to add another. Esc or a click outside closes the list. Each tab
has its own Claude session and status. Each tab's dot shows its status, and the pill reports the tab that
most needs you. ✕ on a tab (or ⌘W) closes it; signed out, the app quits with the last tab. ⌘1–⌘9 switch
tabs, and ⌘← / ⌘→ move to the previous or next tab (Ctrl on other systems). 📁 changes the folder of the current tab.

Quitting pinned keeps the Claude sessions that were still going. The next launch reopens
each one in its own tab with `claude --resume`, in the same folder or worktree, so you carry
on where you stopped. A session counts as finished when you close its tab or Claude exits
(`/exit`), and pinned forgets it then. A tab where you never sent a prompt has nothing to
resume, so it isn't kept.

Continue where it stopped: if Claude was mid-turn when pinned quit, the next launch asks
whether to continue those sessions. **Continue** reopens them with "Continue from where you
left off."; **Don't continue** leaves them stopped on their conversation until you send
something. Closing the question keeps a banner on each of those threads that asks again. When
a usage limit stops a turn, pinned reads the reset time from the session's transcript, shows
`limit, continues HH:MM` on the tab, and types the prompt once the limit lifts.

Drag a tab to reorder it. Drag the tab bar by its ⠿ handle or empty space to the top, bottom,
left or right side of the panel; left and right stack the tabs vertically. pinned remembers
the side you picked.

Drop files onto the panel to attach them to the current tab (images included), paste an
image from the clipboard, or click **📎** to pick files. A tab on another machine gets each
file sent there first, up to 25 MB, into a private `uploads` folder in that machine's config
folder. Uploads older than a day are deleted.

## Accounts

An account is one login of an agent CLI: a Claude Code subscription, a Google account in
Antigravity or a Codex login. Each project picks the account that runs its sessions, and pays for
them, so a work project and a personal one can use different subscriptions on the same Mac.

Settings → **Accounts** lists them, with the email, organization and plan each CLI reports.
Four are built in and can't be removed: **Claude Code**, the login in `~/.claude`,
**Codex**, the login in `~/.codex`, **Cursor**, the login in Cursor's own home, and
**Antigravity**, the login in `~/.pinned/antigravity`. Without changing anything, every project
runs under the built-in Claude Code account, as before.

To add one, pick the provider, type a name such as `Work` and click **Add account**. Then click
**Sign in**: pinned opens a tab running the CLI's own login (`claude auth login`, `codex login`
or `agy`'s) for that account. Finish it in the browser page it opens and close the tab. **Sign in
again** switches the login of an account that already has one.

Pick **OpenCode Go** to add a Go subscription. Paste the `oc_sk_...` API key from the OpenCode
Console and pinned checks it before keeping it. The account runs the same Claude Code CLI against
Go's Anthropic gateway, so the orchestrator, workflows, memory, delegation, resume and the rest
work as they do for a Claude Code account. Go is an auth mode of Claude Code, not another CLI.
**Replace key** changes the key without losing the account's conversations.

An **Antigravity** account runs Google's official `agy` CLI as its Agent Client Protocol server,
`agy acp`, which Google offers to other apps. Where `agy` isn't installed, **Sign in** offers to
install it from Google. The sign-in, the models and the tools stay with `agy`, on a profile apart
from the one `agy` uses in your own terminal. An Antigravity thread works as a Claude Code one
does: permissions, questions, plans, access modes, models and effort, skills, subagent
workers, MCP servers, project memory, the orchestrator, workflows, resume and fork. In a folder with
hooks, allow rules or MCP servers of its own, its first thread asks whether you trust the folder, and
leaves them off until you do. `agy` reads some files without asking pinned, so a rule that denies
`Read` does not hold for those. Google reports no limits to pinned, so the usage meter stays hidden,
and the global orchestrator still needs a Claude Code account. Antigravity is not available on
Windows yet.

Each added account keeps its credentials in a home of its own, which pinned passes to the CLI
as `CLAUDE_CONFIG_DIR`, `CODEX_HOME` or `PINNED_ANTIGRAVITY_HOME`: on a Mac,
`~/Library/Application Support/dev.personal-harness.pinned/accounts/<id>`, and on a server,
`accounts/<id>` in the node's config directory. pinned never reads a CLI login. An OpenCode Go
key is the one secret pinned reads and passes on, and it lives in that home in a file only its
owner can read, never in `accounts.json`. Removing a Go account deletes its key. Removing a CLI
login leaves its home in place, so adding it again finds it signed in.

Pick a project's account from the menu on its row under Settings → **Projects**. Tabs opened on
the project from then on run under that account, and a resumed session reopens under the
account it started with. A tab that runs under an account other than the built-in Claude Code
one shows that account's name in the tab bar.

A workflow runs under its project's account unless its **Run a session** step picks one
under **Account**. Only Claude Code and Antigravity accounts can run a workflow. A machine where
that account is missing or signed out refuses the run, so it goes to the next online machine where
it is signed in.

The usage meter shows the active tab's account. Each Claude Code account has its own limits. A
Go account reports the rolling 5-hour and weekly allowances, and Usage → **Limits** also shows
its monthly allowance.

A tab that hits its account's usage limit continues by itself when the limit lifts. To go on
sooner, pick **Continue under** another signed-in Claude Code account from the note above the
prompt or the session menu. pinned copies the conversation into that account's home and resumes
it there. The same menu offers **Move to** an account at any time. Only the tab moves: the
project keeps its account.

Codex tabs run the `codex` CLI. pinned asks Codex to report when a turn ends, so a notice
can land after that turn. They still have no usage meter and no resume after a restart.

An OpenCode Go account runs the Claude Code CLI, so it is not a separate provider in the tab
strip and takes part in delegation like any Claude Code account. The model picker's left rail
lists Favorites and every signed-in Claude Code and OpenCode Go account. Pick a model from another
account and the same conversation moves there. pinned copies its transcript into that account's
home and resumes it with `--model`, so the thread continues instead of starting over. A model id
belongs to one auth, so a move without a new pick drops the old model and lets the account choose.
A thread with no conversation yet also lists the Antigravity accounts. A conversation stays with
the provider that started it.

## Delegating to other providers

pinned wires its MCP server into Claude, Antigravity and Codex tabs only, so a Cursor tab cannot
delegate unless you add pinned to Cursor's MCP config. `cursor-agent` only loads MCP
servers from `~/.cursor/mcp.json`, and pinned does not write that file. A Claude, Antigravity or
Codex session can hand a task to another signed-in account. Ask for it in the session.

A child called from a thread is a worker thread nested under it in the sidebar, counted with
the project's workers. A Claude Code, OpenCode Go or Antigravity child runs in that thread, on the
account, model and effort the call names, so you can open it and follow it while it works. The task
ends with the thread's first finished turn, and its summary is that turn's last reply. Cursor and
Codex report no turns to pinned, so their child runs headless: its thread shows the child's
steps while it works, with **Cancel**, and resumes its conversation once it has finished. A
child called outside a thread, as from the CLI, runs headless with no thread.

The child sees only the task you give it. It does not see the session's history. A separate
checkout is `isolation: "worktree"`. The default stays in the session's checkout.

The default returns at once. pinned types a notice into the session when the child finishes
and the session is live, its status is Done, no submit is waiting, and the input line is
empty. Otherwise the card's **Send to session** types that notice now. End the turn instead
of polling. A wait returns the result in that call, including the summary. If the wait times
out, the child keeps running and the notice still comes. A worker thread starts workers of
its own the same way. A headless child's own `delegate_task` calls always wait, so a
grandchild's result goes back to the child and is not typed into the original session.

A child cannot be given a wider mode than the session. A bypassed session can hand a child
`auto`. `plan` is read-only. Omit the model on a different provider to use that provider's
default.

A thread can run a worker elsewhere. `target.machine` names another machine of your account, by
the id or name `projects()` lists. The worker opens there in that machine's checkout of the same
repository, cloned when it has none, and nests under the thread that asked. `target.box` (`true`,
or `{ "size", "repo" }`) runs the worker in a new Upstash Box that the hub opens with your
account's Upstash connection. The **Workers** box permission in Connectors decides whether a box
may open. `providerInstanceId` picks the Claude token the box signs in with: the Upstash card
keeps one token per account name, and the token you connected with is the default. The box is
deleted when the task ends or is cancelled. `task_status`, `task_cancel` and the notice work the
same from the thread that asked. An unknown or offline machine is an error, and the worker never
falls back to this machine.

Codex and Cursor tabs have no transcript. Their children show in a strip under the terminal
note, with the same state, **Cancel**, **Open as thread**, and **Send to session** once the
child has finished and the notice has not been typed.

## Machines

Sign in under **Settings → Account** to use pinned from more than one machine. The hub
(`https://pinned-hub-production.up.railway.app` unless you change it) holds your account. Enter your
email and a password, then click **Sign in**, or **Create account** the first time. This Mac
joins the account under its computer name.

While you are signed in:

- The tab bar shows the tabs of every machine that is online. A tab on another machine
  carries a badge with that machine's initials, and its tooltip names the machine. Typing,
  resizing, closing and restarting (Enter after claude exits) all happen on the tab's machine.
  A tab that opens or closes on one device does the same on every other device.
- **＋** shows a row of your machines above the projects, with this Mac first. Offline machines
  are greyed out. Pick a machine, or press ← and →, to list its projects. On another machine,
  **Browse folders…** replaces **Open folder…**: type a path, or pick folders to step into
  them. If that folder doesn't exist there, the list says so. 📁 on another machine's tab opens the same list, to move the tab to another folder.
- The account holds your workflows, Linear and Slack keys, and the hub runs the workflows
  even when this Mac sleeps. The first time you sign in, pinned moves this Mac's workflows
  and keys into the account, if the account has none yet. A workflow's **Run on** field picks
  the machine its sessions start on; when that machine is offline, another online machine
  takes the run and finds or clones the repository there.
- Closing the last tab leaves pinned running, so your other devices can still open sessions
  on this Mac.

**Settings → Machines** lists every machine in the account. A green dot means online, and an
offline machine shows when it was last seen. Click **Rename** to rename a machine. Click
**Remove** to take a machine out of the account; a second row asks you to confirm.
**Sign out** under Account removes this Mac from the account, and pinned runs its own
workflows again.

### Add a server

A Linux server (x86_64 or arm64) can run sessions too. Under
**Settings → Machines**, click **Get a pairing command** and run the command it shows on the
server:

```sh
curl -fsSL https://pinned-hub-production.up.railway.app/install.sh | sh -s -- K7Q2M9XD
```

The code works once, for 15 minutes. The script installs `pinned-server`, pairs it with your
account, and starts it as a systemd service, so it comes back after a reboot. The server needs
`claude` installed and signed in, the same as this Mac.

### Web app

Open the hub's address in any browser, a phone's included, and sign in with the same email
and password. You get the same tabs and settings as in the app, without the panel controls.
On a phone the tabs sit in one scrolling row on top; hold a tab to drag it to another place.
A row of keys above the terminal gives you Esc, Tab, ⇧Tab, ↑, ↓, Ctrl-C and Enter. **Paste**
types the clipboard's text, and **Select** shows the terminal's text so you can select and
copy it; tap **Select** again to go back. The terminal shrinks to stay above the on-screen
keyboard.

On Android you can install the web app, so it opens from the home screen in its own window
like a native app. Open the hub's address in Chrome, tap the ⋮ menu, then tap **Install app**
(older versions say **Add to Home screen**). Chrome offers this only over https, which is why
the hub runs on Railway at its railway.app address. The installed app opens on the same
sign-in form, and no session can start until you sign in. Without a network it still opens,
but it cannot reach your machines until the network comes back.

**📎** attaches files the same way the app does. On a phone it offers the camera, your photos
and your files. In a desktop browser you can also drop files on the terminal or paste an image.

To hear when a session finishes or needs you, click **Enable** under **Settings → Account →
Notifications on this device**. A notification shows when that happens while the page is in
the background or shows another session, and tapping it opens that session's tab. The page title and the
installed app's icon count the sessions you haven't looked at yet. Notifications arrive only
while the web app is open or in the background. With the app fully closed they would need
Web Push, which pinned does not have yet.

## Connectors and workflows

Click **⋯** in the header (or press ⌘,) to swap the terminal for settings. Click ⋯ again, or
pick a tab, to go back.

**Connectors** connects services. For Linear, click **Open Linear ↗**, create a personal API
key on the page that opens in your browser, and paste it. pinned checks the key with Linear
and keeps it in `~/Library/Application Support/dev.personal-harness.pinned/linear-key`,
readable only by you.

**Workflows** make the agent proactive. A workflow watches Linear for issues created with a
label. For each new issue, it opens a tab in the background on the folder you chose and starts:

```sh
claude --model <model> --effort <effort> --permission-mode <mode> [--worktree=<issue>] \
  --name "<issue> <title>" "<instructions>\n\n<issue title, link and description>"
```

The default instructions ask Claude to implement the issue and open a pull request. Edit them
per workflow.

The Workflows page lists each workflow with its steps and a sentence that says what it does.
The switch on a workflow turns it on or off right away. Click a workflow to open its flow on a
canvas, as in n8n: the trigger on the left, marked ⚡, then each step it runs, joined by the
event that leads to it. Click a step to set it up in the panel beside the canvas, and press
Esc or ✕ to close the panel. A dashed **＋** step is optional and off: click it to add it, and
**Remove step** turns it off again. A **!** marks a step that is missing something, and saving
opens that step. ⌘S saves. Drag the empty canvas to move around it, and zoom with ⌘ and the
wheel, a trackpad pinch, or the buttons in its bottom-left corner, where ⛶ fits the whole flow.
A **＋** at the end of the flow lists the optional steps that are off, and a **＋** after a
category that stops opens what that category does next. **＋ New workflow** asks what starts the agent and opens a flow
filled with defaults: a Linear label, a Slack mention, any message in a Slack channel sorted by
a decision model, another workflow, or a new error in PostHog.

Each workflow has its own column flow. Each **Move the issue** step names the column for a
stage, and a stage without the step leaves the issue where it is:

- **When pinned picks it up.** pinned moves the issue before the session starts.
- **When Claude starts changing code** and **when the pull request is open.** pinned adds a
  step to the prompt that tells Claude to run `pinned stage coding` and `pinned stage review`.
  The command asks the running app to move the issue, so the Linear key never enters the
  session.

Columns are matched by name, ignoring case, within the issue's team. Several workflows can
watch the same repository with different labels and flows.

pinned checks Linear every minute and only for issues created after the workflow was
saved, and it starts each issue once. Pick **Separate git worktree per issue** when several
issues may run at the same time in one repository.

### Slack

A Slack workflow watches one channel for messages that @mention your bot. For each new
thread that mentions it, pinned opens a tab whose prompt holds the whole thread, and the
session answers in that thread by running `pinned slack reply "<text>"`. Replies are kept
short. Before each one, the session runs its draft through the `pinned:bro` skill, which
pinned loads into every session it starts. The bot token stays
in the app, as the Linear key does. The default instructions ask Claude to triage the thread:
analyse a bug and reply with the cause, or reply with an existing solution, without editing
code. Each Slack workflow can also file a Linear issue and fix the bug, as below.

To connect Slack, create an app at api.slack.com/apps and give its bot these scopes:
`channels:history`, `groups:history`, `channels:read`, `groups:read`, `users:read`,
`chat:write` and `reactions:write`. Add `usergroups:read` if a category mentions a user group
by its handle, as in [Sort messages with a decision model](#sort-messages-with-a-decision-model).
Install the app, invite the bot to the channel with
`/invite @your-bot`, and paste the Bot User OAuth Token (`xoxb-…`) under **Connectors**.
pinned keeps it in `slack-key` next to `linear-key`.

pinned checks the channel every minute. A new mention in a thread that already has a session
does not start another one. Mentions that arrive
while pinned is closed start their session at the next launch, and the session opens its first
reply by saying it was offline. Slack rate limits reading history, so a rate-limited check
reports the error and waits for the next minute.

Later messages in a thread go to the session that answers it only when one of them mentions
the bot, so people can talk in the thread without the session answering each message. When a
message mentions the bot, pinned types it into the session's tab with every message written
since the last one the session got, each as a prompt that starts with
`[Slack reply from <name> in the thread]`, and the session answers in the thread. Messages
from the bot and from other bots are skipped. If the thread's tab is closed, or pinned
restarted without resuming it, pinned opens a new session with the whole thread instead.
pinned follows threads that started in the last 7 days.

When a session starts on a message that mentions the bot, the bot reacts to it with
:robot_face:, and it does the same to each later mention the session receives, so people can
tell the mention reached a session.

The **If it reports a bug** step sets how far the session goes:

- **Only analyze and reply.** The session replies with its analysis and never changes code.
  pinned rejects `pinned linear create`.
- **Analyze, then ask me in the thread before filing.** The session replies with its analysis
  and asks whether to file a Linear issue and fix the bug, then waits. When someone answers
  yes in the thread and mentions the bot, the session files the issue and fixes the bug, as
  below. pinned rejects `pinned linear create` until someone has mentioned the bot in the
  thread after the session started.
- **Fix obvious bugs on its own, ask for the rest.** If the bug is obvious and the fix is small
  and low-risk, the session fixes it right away. Otherwise it asks, as above.

The second and third options need Linear connected and a **Team**, by name or key. A
**Label** is optional. To fix a bug, the session replies that it is fixing it and runs
`pinned linear create "<title>" "<description>"`. Then it replies with the issue link, fixes
the bug, opens a pull request and replies with its link. If the thread is not a bug, or it
already has an answer, the session replies and stops.

`pinned linear create` files the issue in the workflow's team with its label, and adds a link
to the Slack thread to the description. pinned files on your behalf, so the issue is assigned to
the owner of the connected Linear account. If the thread names who should own the task, the
session adds `--assignee "<name or email>"`, and pinned matches it against the workspace's
users by name, display name or email, ignoring case. Each thread files one issue. A second call returns the
issue already filed. After filing, `pinned stage coding` and `pinned stage review` move that
issue through the columns you set. A thread has no issue when pinned picks it up, so a Slack
workflow has no first column. The session fixes code under the workflow's **Permissions**,
so pick a mode that lets it run `git` and `gh`.

### Sort messages with a decision model

A **Message in channel** workflow reads every new message that a person starts in a Slack
channel, without waiting for a mention. It skips thread replies and messages from bots. A
decision model on the Vercel AI Gateway puts each message in one of the workflow's categories,
and the category says what happens next. The workflow runs no session of its own.

To connect the gateway, click **Open Vercel ↗** on the **Vercel AI Gateway** card under
**Connectors**, create an AI Gateway API key, and paste it. pinned checks the key, shows the
team's balance, and keeps the key in `vercel-key` next to `slack-key`.

Click the **Decide** step to pick the model, such as `typesafe-ai/jev` or
`openai/gpt-6-luna-decisions`, and to edit the instructions and the categories. The model list
holds only the gateway's decision models. Each category has a name and a description, and the
model judges a message by the descriptions. A new workflow starts with four categories:

| Category   | Default description                                                     | Default action      |
| ---------- | ----------------------------------------------------------------------- | ------------------- |
| error      | Someone reports a bug or an error                                       | Stop                |
| doubt      | Someone asks a question                                                 | Stop                |
| escalation | Production is down or customers are blocked right now and someone on support must act | Mention `prod-engg` |
| ignore     | Anything else                                                           | Stop                |

Each category does one or both of these, or neither, which stops there:

- **Then** hands the thread to another workflow, which answers it as if the bot had been
  mentioned there: it replies in the thread, and files and fixes bugs as its steps say. Pick a
  Slack mention workflow, a **Called by another workflow** workflow, or **＋ New workflow for
  this category**, which saves a new called workflow for it. A called workflow never reads Slack
  on its own. It gets only the threads that other workflows hand it, and its trigger names those
  workflows.
- **Mention** pings a Slack user group, by its handle (`prod-engg`) or its ID (`S0123ABC`), in
  the message's thread. Every member of the group is notified.

A mention reaches a whole team, so pinned sends one only when it is needed:

- The model must be at least 85% sure of a category that mentions a group. Below that, the
  message goes to the likeliest category that mentions no one.
- A thread is mentioned once, however often it is sorted again.
- After a mention in a channel, the same workflow mentions no one there for 30 minutes. A new
  message in that category gets the reply `Already escalated to @prod-engg: <link>`, which
  links the thread that was mentioned and notifies no one. A thread gets that reply once.

**When the model is less than 60% sure**, under the categories, picks where a message goes when
the model is unsure of its own choice. **Use its best guess**, the default, keeps the model's
choice. A category sends unsure messages there instead, and the session it starts is told what
the model guessed and how sure it was. The fallback can't mention a group: give the chosen
category a mention, and saving sets the fallback back to **Use its best guess**.

pinned checks the channel every minute and sorts each message once. A message that also
mentions the bot in a channel that a Slack mention workflow watches starts one session, not
two. If the gateway or Slack fails, the check reports the error and sorts the message at the
next minute. A route to a workflow that is deleted, turned off or of the wrong kind stops the
message and reports the error once.

### PostHog errors

A workflow that starts when **An error shows up in PostHog** (the `observability` trigger)
starts one run for each new error that PostHog error tracking reports, so a session can judge
it and file a Linear ticket for the ones worth fixing.

To connect PostHog, open the **PostHog** card under **Connectors**. Pick where PostHog runs:
**US cloud** (`https://us.posthog.com`), **EU cloud** (`https://eu.posthog.com`) or
**Self-hosted**, which takes the site's `https://` address. Self-hosted must be a public
hostname: pinned refuses `http`, `localhost`, an IP address, a user name or password, a path, a
query and a fragment before it sends anything, and never follows a redirect, so the key only
goes to the host you named. Enter the project id from the project's settings, and paste a
personal API key that can read the project and run queries. pinned checks that the key reads
the project, shows the project's name, and keeps the key in `posthog-key:<project id>` next to
`vercel-key`. The card then shows the host, the project and the key's last characters, never
the key.

The card holds several projects, each with its own key: **Add a project** connects another one,
on the same host or another. Connecting a project id that is already there replaces its key in
place. The first project is the default, marked **Default**, and its key is also kept in
`posthog-key`, which older apps and hubs read. A store from before several projects keeps its
one project as the default. Each row says which workflows read it, and **Disconnect** removes
that project and its key only; the next project becomes the default.

With two projects or more, the trigger's panel has a **Project** list, and the workflow keeps
the project it picks by its id. A workflow that names none, as one saved before several
projects, reads the default project; an older app that saves a workflow naming a project leaves
that project as it was. Disconnecting the default project leaves the workflows that read it
naming it, so they never start reading the next project's errors. When it is the only
project, there is no next one: those workflows keep naming none, and read whichever project is
connected next, from the moment it is connected. A workflow saves,
turned on, only while the project it reads is connected; if that project is disconnected later,
the workflow's check reports it until it is connected again or the workflow picks another.

pinned checks PostHog every minute for active errors first seen after the workflow was saved,
turned on or moved to another project, at most 100 per check. Errors that already existed start nothing, and resolved or
suppressed errors are skipped. Each error starts one run, once: pinned records it under
`posthog:<project>:<error id>` with the workflow, so a later check or a restart never starts it
again.

The run gets the error's title, description, how many times it was seen, when it was first and
last seen, and its PostHog link. That text always reaches a model or the session framed as data
from a PostHog error, outside pinned, and the session's name holds none of it, only
`PostHog error <first characters of its id>`. An **Ask a model** step can classify the error
before the session opens. The default instructions ask the session to judge whether the error
is a real, actionable bug, and to file nothing for noise.

The **File a Linear ticket** step names the Linear **Team** and an optional **Label**. When the
error deserves a ticket, the session runs `pinned linear create "<title>" "<description>"` once.
pinned files it in that team with that label and adds a link back to the PostHog error, which
it builds from the connected project, to the description. A second call answers the ticket
already filed. With no team, the session is told the workflow files no ticket.

A run on a PostHog error has no Slack thread and no Linear issue, so `pinned stage` and
`pinned slack reply` have nothing to act on, and a save refuses its **Reply in thread**, **Page
a group**, **File an issue**, **Work an issue**, **Move issue** and **Stage picked** steps. Team
bots can't use this trigger yet.

**Post in a channel** is the step for these runs. It posts a new message in a Slack channel,
through the workflow's bot, and it is not a thread reply, so it needs no thread and no Linear
issue. The channel comes only from the step, by name or id. The message can fill in values from
the run, such as `{{trigger.title}}` and `{{trigger.url}}`. To post what a session found, the
workflow's own prompt must tell the session to run `pinned run set slack_message "…"`, and the
message then reads `{{vars.slack_message}}`. The post waits for the session's turn to end and
takes the last value the session set. If the variable is empty or was never set, the step posts
nothing and the run fails and says why. A `{{…}}` the run does not have does the same. The bot
must be in the channel: invite it with `/invite @your-bot`. A filled value never mentions anyone,
so only what the step itself says can ping a person or a group. **Run now** and schedules open
only the first session, so this step never posts for them, and a save refuses a workflow whose
triggers are only those two. A pinned version without this step reads a workflow that has it as
empty, so take the step out before you go back to an older app or hub.

### One session per issue

An issue gets one session across all workflows. A Linear workflow does not start a session
for an issue that a Slack thread's session filed or took, even when the issue carries the
workflow's label, and two Linear workflows never both start the same issue.

When a thread asks the session to work on an existing issue, the session runs
`pinned linear take <identifier>`, for example `pinned linear take ENG-123`, before anything
else. If another session already works on the issue, the command says which workflow's
session has it, and the session replies in the thread that the issue is already being worked
on and stops. Otherwise the thread takes the issue: the session replies that it is taking it
and fixes it as above, `pinned stage` moves that issue, and the Linear workflow skips it.
The thread asked for the issue, so taking one does not wait for a reply under **Analyze, then
ask me in the thread before filing**. A workflow set to **Only analyze and reply** never takes
an issue.

### Proof of work

Every workflow session that can open a pull request must prove that the change works. These
are Linear workflow sessions, and Slack workflow sessions whose bug setting is not **Only
analyze and reply**. pinned appends a **Proof of work** block to the prompt, after your
instructions, so editing the instructions does not remove it. The block tells the session to:

1. Write a Playwright script in a temporary directory outside the repository.
2. Start the app the way the project documents, then record the flow that the change affects
   with the `pinned:tutorial-video` skill, which pinned loads into every session it starts
   (`plugin/`, passed with `--plugin-dir`). The video reaches the
   feature by clicking the sidebar, nav bar and tabs with a visible cursor, never by pasting a
   URL, and the helper fails the run if the page changes without a click.
3. After the pull request is open, run
   `pinned evidence <video> --caption "<what the video shows>"`. A Slack session also puts
   the comment link in its last reply in the thread.

The proof is posted as a comment on the pull request. Nothing is committed to the repository:
the session never adds the video or the script to git.

`pinned evidence <video-file> --caption "<text>" [--pr <number>]` runs in the session's
folder with your own `gh` sign-in. It converts a `.webm` to `.mp4` when `ffmpeg` is
installed, and uploads the video as an asset of a release tagged `pinned-evidence`. If the
release does not exist yet, the command creates it as a prerelease on the default branch, and
it appears in the repository's Releases list under that name. Then the command posts a
`## Proof` comment with the caption and the asset link, on the pull request given by `--pr`
or on the current branch's pull request, and prints the comment link. Running the command
again with the same video file does not post a second comment. GitHub has no API that puts a
video inline in a comment, so the link opens or downloads the video. It does not play in the
pull request.

If a browser cannot show the change, because it is a library, a CLI or backend code, or if the
app cannot start in the session, the session records no video. Its `## Proof` comment then
says `No video: <reason>` and holds the test or command output that proves the change.

The **Prove it works** step is on by default. Remove it to leave the block out of a
workflow's sessions. A Slack workflow that only replies never opens a pull request, so its
flow has no such step.

### Convex

A project that keeps its data in [Convex](https://convex.dev) can let its agents read that
data. Convex needs pinned signed in. The hub keeps each deploy key and makes every read, so
a key never reaches a machine, a session or the app.

To connect a deployment, open **Connectors** and find **Convex**:

1. Click **Open Convex ↗** and create a deploy key in the deployment's settings with the
   permissions `deployment:data:view`, `deployment:functions:runInternalQueries`,
   `deployment:functions:runTestQuery` and `deployment:logs:view`.
2. Pick the pinned project whose agents read it, paste the key and click **Connect**. pinned
   reads the deployment from the key. Development, production and preview deployments all
   work.

Connect as many deployments as you need, each with its own key, from any Convex account. A
project reads one deployment at a time. pinned names a project by its git origin, so the
project is connected on every machine, and a folder without an origin cannot be connected.
When a project's `.env.local` or `.env` names a deployment that is not connected, the Convex
card and the project's threads offer to connect it.

A session that pinned starts in a connected project gets four tools:

| Tool | What it does |
|---|---|
| `convex_tables` | Lists the table names. With `table`, shows one table's fields and indexes. |
| `convex_data` | Reads documents of one table, 20 at a time and at most 100. |
| `convex_run` | Runs a deployed query function by path, such as `invoices:byNumber`. |
| `convex_logs` | Shows recent function runs with their log lines and errors. |

No tool writes. Convex refuses a mutation or an action that is run as a query, and pinned
refuses Convex's own system functions. A session that started before its project was
connected gets the tools when it restarts.

A query can read an environment variable of the deployment by name, because Convex gives its
functions `process.env`. Connect a deployment only for agents that may see those values.

A workflow reads Convex only when its flow has the **Read Convex data** step, which no
workflow has until you add it. The step names the connection:

- **All tables** gives the run all five tools.
- **Only these** limits the run to listing and reading the tables you pick. Queries and logs
  are off for that run.

Use a table list for a workflow that outside text starts, such as a Slack message or a
Linear issue. Only you set the step, in the app. pinned refuses an agent's save that adds
the step or widens it, and a model that drafts a workflow for you never adds it.

pinned offers no Convex tools to a session in an Upstash Box that you opened by hand, a
session that an external agent drives, the global orchestrator, the taste chat, or a session
that one of these started. A worker session that outlives the session that started it, for
example across a restart, also loses its Convex tools.

The project binding and the table list decide which tools pinned offers and which calls it
answers. They are not a security boundary:

- A process with your rights on a linked machine can ask the hub as another session or
  another project of that machine.
- A session with no Convex tools can ask a session that has them, such as the project's
  Captain, through pinned's own messaging.

So connect a deployment only when every agent session on your machines may read it, and
limit the deploy key's permissions in Convex.

### Team board: sensitive changes

The Approver scores a card's merge, and at the board's merge bar pinned merges the PR. A
change that touches sensitive data (sign-in, keys, tokens, passwords, personal data) goes to
a person whatever its score, and the Approver caps it at 85. The Approver's seat, under the
board's **Seats**, has the option **Merge sensitive changes on the score**, which only the
team's owner can change. On, the Approver drops that cap, and when sensitive data is the
only hold pinned merges at the bar and first comments on the PR that the sensitive-data rule
was bypassed by the Approver's setting, with the sensitive files and functions the Approver
named. It is off by default. Money, deletes, deploys and pushes to the default branch always
go to a person, and a score below the bar never merges.

## Updates

pinned checks GitHub Releases at launch and installs a newer version right away, then
restarts. It checks again every 6 hours; if a newer version exists by then, an
**Update to vX** button appears in the header (and `↑` on the pill). Click it to download,
install, and restart.

## How it works

- The code is a cargo workspace. `crates/core` (`pinned-core`) holds everything that doesn't
  need a window, and `src/` is the Tauri app built on it.
- `crates/core/src/machine.rs` runs each tab's `claude` in a pseudo-terminal
  (`crates/core/src/pty.rs`) and keeps the last 256 KiB of its output for whoever attaches.
  `ui/` renders it with xterm.js.
- `crates/core/src/antigravity.rs` is what an Antigravity tab runs in that terminal,
  `pinned antigravity <agy> <flags>`. It speaks the Agent Client Protocol with `agy acp` and takes
  Claude Code's flags, keys, hooks and settings, and it writes a transcript in Claude Code's form,
  so the rest of pinned reads both alike.
- `crates/core/src/hooks.rs` passes Claude Code a `--settings` file with `UserPromptSubmit`, `Stop` and
  `Notification` hooks. Each hook runs `pinned hook <status>`, which forwards the event to the
  window over a Unix socket, which Windows has had since Windows 10 version 1803. Your own
  `~/.claude/settings.json` is not modified.
- The usage meter comes from the data Claude Code gives its statusline. The `--settings` file
  sets `pinned statusline` as the statusline, which forwards the 5-hour and 7-day figures to
  the window. Claude Code reports them only for Pro and Max subscriptions, and only after a
  session's first response, so the meter stays hidden until then. A window leaves the meter
  when it resets. An OpenCode Go session's statusline asks the machine to read
  `/zen/go/v1/usage` with the account's key in the background, so the statusline never waits
  on the gateway, and the machine adds the monthly window. If you set a `statusLine` in
  `~/.claude/settings.json`, `pinned statusline` runs it with the same input and prints its
  output, so your statusline still shows.
- Signed in, `crates/core/src/link.rs` keeps one outbound WebSocket from this Mac to the hub,
  which routes calls and terminal output between machines and clients.
  `crates/server` (`pinned-server`) is the hub and the headless node, and the hub serves
  `ui/` as the web app. `crates/core/src/wire.rs` defines every message between them.
- `src/main.rs` turns the window into a non-activating `NSPanel`. macOS only lets that kind
  of window appear inside another app's fullscreen Space.

## Develop

```sh
cargo run -p pinned-dev           # isolated dev app, rebuilds and restarts on changes
cargo run -- ~/path/to/project    # debug build on the normal config
npm run tauri build               # .app and .dmg in target/release/bundle
npm run tauri build -- --bundles nsis   # on Windows: the setup .exe in target/release/bundle/nsis
npm run tauri build -- --bundles appimage,deb   # on Linux: the AppImage and .deb in target/release/bundle
```

On Debian or Ubuntu, a Linux build needs `libwebkit2gtk-4.1-dev libgtk-3-dev
libayatana-appindicator3-dev librsvg2-dev libxdo-dev libssl-dev patchelf build-essential`.

`cargo run -p pinned-dev` keeps the app's config under `.dev/home`, so it never shares accounts,
projects, sessions, history or the hub sign-in with the installed app. It watches `src`, `crates` and
`ui`, then rebuilds and restarts the app after a change. The log is `.dev/dev.log`. Delete
`.dev` to start again with an empty environment.

The `windows` workflow runs the tests on Windows and builds the installer for every
pull request. Download it from the run's `pinned-windows-setup` artifact to try a change on
Windows before a release.

## Release

A release runs in GitHub Actions. Open Actions, choose `release`, click Run workflow on `main`,
enter the version (for example `0.2.0`) and turn `dry_run` off. `dry_run` is on by default and
builds and verifies every leg without a tag or a release. The first job runs
`scripts/release.sh prepare`, which works only from a clean `main` that matches `origin/main`.
It bumps the version in `Cargo.toml`, writes the wire snapshot, and tags `v0.2.0`, and the
workflow pushes `main` and the tag in one atomic push. The same run builds both Mac architectures, the Windows installer, the Linux AppImage and .deb for
x86_64 and arm64 (on `ubuntu-22.04` and `ubuntu-22.04-arm`), and the Linux musl node
binaries. Each desktop job uploads its own updater fragment and does not upload
`latest.json`. One job assembles that file, signs it with the musl binaries, then uploads
`SHA256SUMS`, `SHA256SUMS.minisig`, both binaries, and `latest.json` in one
`gh release upload`. `gh` sends those files in parallel, so they land in no fixed order.
The upload drafts the release first. `publish` downloads the release and clears the draft only when
`SHA256SUMS.minisig` verifies `SHA256SUMS`, each file in the sums matches, and each desktop
bundle matches its signature in `latest.json`. A tag with a suffix such as `-rc.1` publishes
as a prerelease and never takes latest. Hub deploy skips it, and the script writes no wire
snapshot for it. Any other tag takes latest when it is not older than
the current latest, and gets `--latest=false` otherwise. A re-run of one
uploading job drafts the release before it writes a file. Running copies then offer the
update. A Linux node downloads `pinned-server-<target>` from that release.

Update signing needs the `TAURI_SIGNING_PRIVATE_KEY` repository secret. Its public half is
`plugins.updater.pubkey` in `tauri.conf.json`. The same secret signs `SHA256SUMS`. If the
private key is lost, installed copies can't verify new updates and must be reinstalled by hand.
