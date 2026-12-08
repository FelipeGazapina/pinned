#!/usr/bin/env bash
# Test data for the manual test of PR #676 (a22e7d08): a 6 MB Claude Code session in a throwaway HOME.
#   HOME=~/pinned-teste-a22e7d08/home bash test-data-676.sh
# Writes only under $HOME. Never pushes or fetches. Runs on macOS bash 3.2 and on Linux.
set -eu

# --- 1. Refuse unless $HOME is a throwaway: not the real home, and named pinned-teste-* ---
real_home() {
  if [ "$(uname)" = Darwin ]; then
    dscl . -read "/Users/$(id -un)" NFSHomeDirectory | sed 's/^NFSHomeDirectory: //'
  else
    getent passwd "$(id -un)" | cut -d: -f6
  fi
}
refuse() {
  echo "test-data-676: refusing to run: $1" >&2
  exit 1
}
resolved() { (cd "$1" 2>/dev/null && pwd -P) || printf '%s' "$1"; }

[ -n "${HOME:-}" ] || refuse "HOME is not set"
REAL=$(real_home)
[ -n "$REAL" ] || refuse "could not read the real home of $(id -un) from the system"
[ "$(resolved "$HOME")" != "$(resolved "$REAL")" ] || refuse "HOME is the real home ($REAL); pass HOME=~/pinned-teste-a22e7d08/home"
case "$HOME" in
  *pinned-teste-*) ;;
  *) refuse "HOME ($HOME) does not contain pinned-teste-" ;;
esac
case "$HOME" in
  *[\"\\]*) refuse "HOME has a quote or backslash in it" ;;
esac

# --- 2. A minimal git checkout inside $HOME ---
mkdir -p "$HOME/work/frame-676"
CHECKOUT=$(cd "$HOME/work/frame-676" && pwd -P)
if [ ! -d "$CHECKOUT/.git" ]; then
  git -C "$CHECKOUT" init -q
fi
if ! git -C "$CHECKOUT" rev-parse -q --verify HEAD >/dev/null 2>&1; then
  printf '# frame-676\n' >"$CHECKOUT/README.md"
  git -C "$CHECKOUT" add README.md
  git -C "$CHECKOUT" -c user.name=pinned-teste -c user.email=pinned-teste@example.invalid commit -q -m "Start frame-676"
fi
ORIGIN=https://github.com/pinned-teste/frame-676.git
if git -C "$CHECKOUT" remote get-url origin >/dev/null 2>&1; then
  git -C "$CHECKOUT" remote set-url origin "$ORIGIN"
else
  git -C "$CHECKOUT" remote add origin "$ORIGIN"
fi

# --- 3. A ~6 MB transcript: Claude Code names the folder after the checkout, every non-alphanumeric a dash ---
SESSION=a22e7d08-0676-4676-8676-000000000676
SLUG=$(printf '%s' "$CHECKOUT" | tr -c 'A-Za-z0-9' '-')
PROJECTS="$HOME/.claude/projects/$SLUG"
TRANSCRIPT="$PROJECTS/$SESSION.jsonl"
mkdir -p "$PROJECTS"

NOW=$(date -u +%s)
stamp() { date -u -d "@$1" +%Y-%m-%dT%H:%M:%S.000Z 2>/dev/null || date -u -r "$1" +%Y-%m-%dT%H:%M:%S.000Z; }
line_id() { printf 'a22e7d08-0676-4676-8676-%012d' "$1"; }
# ~200 KB of words: base64 of random bytes, cut into 8-character words.
words() { head -c 133000 /dev/urandom | base64 | tr -d '\n' | fold -w 8 | tr '\n' ' '; }

PARTS=30
TMP="$TRANSCRIPT.tmp"
printf '{"type":"user","uuid":"%s","parentUuid":null,"sessionId":"%s","cwd":"%s","timestamp":"%s","message":{"role":"user","content":"Write me a long report on frame-676."}}\n' \
  "$(line_id 0)" "$SESSION" "$CHECKOUT" "$(stamp $((NOW - PARTS - 1)))" >"$TMP"
i=1
while [ "$i" -le "$PARTS" ]; do
  printf '{"type":"assistant","uuid":"%s","parentUuid":"%s","sessionId":"%s","cwd":"%s","timestamp":"%s","message":{"role":"assistant","model":"claude-sonnet-5-5","content":[{"type":"text","text":"Part %s. %s"}]}}\n' \
    "$(line_id "$i")" "$(line_id $((i - 1)))" "$SESSION" "$CHECKOUT" "$(stamp $((NOW - PARTS - 1 + i)))" "$i" "$(words)" >>"$TMP"
  i=$((i + 1))
done
mv "$TMP" "$TRANSCRIPT"

# --- The app's own files, so it opens the session as a tab and syncs the project, as after a quit that left it idle ---
if [ -n "${PINNED_CONFIG_DIR:-}" ]; then
  CONFIG=$PINNED_CONFIG_DIR
elif [ "$(uname)" = Darwin ]; then
  CONFIG="$HOME/Library/Application Support/dev.personal-harness.pinned"
else
  CONFIG="${XDG_CONFIG_HOME:-$HOME/.config}/dev.personal-harness.pinned"
fi
mkdir -p "$CONFIG"
printf '[{"path":"%s","last_opened":%s}]\n' "$CHECKOUT" "$NOW" >"$CONFIG/projects.json"
printf '[{"cwd":"%s","session":"%s","env":[]}]\n' "$CHECKOUT" "$SESSION" >"$CONFIG/sessions.json"

SIZE=$(wc -c <"$TRANSCRIPT" | tr -d ' ')
echo "transcript: $TRANSCRIPT"
echo "size:       $SIZE bytes"
echo "session:    $SESSION"
echo "checkout:   $CHECKOUT (origin $ORIGIN)"
echo "app config: $CONFIG (projects.json, sessions.json)"
echo
echo "In the app (quit it first if it already runs on this HOME: it reads these files only at launch):"
echo "  1. Start the dev build with HOME=$HOME and sign in to the hub (Settings > Account)."
echo "  2. The app reopens the saved session as a tab at launch: sidebar > frame-676 > a thread named New thread."
echo "     It holds no claude process, so it needs no claude login. The folder is also under Settings > Projects."
echo "  3. Click that thread. The app asks for its newest page ({cmd:\"thread\", from:0, limit:300}): one frame of about 6 MB."
echo "     The thread draws and ends on the message that starts with Part 30."
echo "  4. Sync: within about 25 s of being signed in the app pushes claude/$SESSION.jsonl to the hub (one 6 MB frame)."
echo "     On the hub web UI the same thread is under this machine; opening it reads the same frame through the hub."
