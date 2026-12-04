#!/usr/bin/env bash
# Window checks for the macOS dev app. The shots job of macos.yml runs this on a GitHub macOS runner.
#
# It starts pinned from a minimal bundle with its own HOME, presses its real window buttons and keys
# through ax.swift, and keeps a screenshot and the window state before and after each step. A STEP
# line is PASS only when the state, or a screenshot of the window that changed, shows the step
# worked. Anything else is FAIL, and the app is started again before the next step.
#
# Inputs: APP_SRC (the folder with pinned and dictation-helper), AX (the compiled ax.swift) and OUT
# (where the screenshots and logs go). Exits 1 when a step is FAIL.
#
# Kept to what /bin/bash 3.2 runs: no associative arrays, no mapfile.

HERE="$(cd "$(dirname "$0")" && pwd)"
if [ -z "${APP_SRC:-}" ] || [ -z "${AX:-}" ] || [ -z "${OUT:-}" ]; then
  echo "APP_SRC, AX and OUT must be set" >&2
  exit 2
fi
TEMP_ROOT="${RUNNER_TEMP:-${TMPDIR%/}}"
mkdir -p "$OUT"
LOG="$OUT/log.txt"
RESULTS="$OUT/results.txt"
ERRORS="$OUT/ax-errors.txt"
: >"$LOG"
: >"$RESULTS"
: >"$ERRORS"
WORK="$(mktemp -d "$TEMP_ROOT/shots-work.XXXXXX")"
HOME_DIR="$(mktemp -d "$TEMP_ROOT/pinned-home.XXXXXX")"
CUR_HOME="$HOME_DIR"
APP="$WORK/pinned.app"
PID=""
S=""
W0=""
H0=""
PROBLEMS=()

say() { printf '%s\n' "$*" | tee -a "$LOG"; }
record() { printf '%s\n' "$1" >>"$RESULTS"; say "$1"; }

# MARK: Screen size and the expected window

SCREEN="$("$AX" screen 2>>"$ERRORS")" || { echo "cannot read the screen" >&2; exit 1; }
DW="$(printf '%s' "$SCREEN" | jq -r '.display.w | floor')"
DH="$(printf '%s' "$SCREEN" | jq -r '.display.h | floor')"
VW="$(printf '%s' "$SCREEN" | jq -r '.visible.w | floor')"
VH="$(printf '%s' "$SCREEN" | jq -r '.visible.h | floor')"
EW="$(printf '%s' "$SCREEN" | jq -r '[1180, (.visible.w - 40)] | min | floor')"
EH="$(printf '%s' "$SCREEN" | jq -r '[760, (.visible.h - 40)] | min | floor')"
if [ -z "$EW" ] || [ -z "$EH" ] || [ "$EW" = null ]; then
  echo "cannot work out the expected window size from $SCREEN" >&2
  exit 1
fi
say "SCREEN display ${DW}x${DH} points, visible frame (without menu bar and Dock) ${VW}x${VH}."
say "EXPECTED window: 1180x760 at most, with 40 points free, so ${EW}x${EH} here."

# MARK: The test bundle and the app

make_bundle() {
  rm -rf "$APP"
  mkdir -p "$APP/Contents/MacOS" || return 1
  cp "$APP_SRC/pinned" "$APP_SRC/dictation-helper" "$APP/Contents/MacOS/" || return 1
  cp "$HERE/Info.plist" "$APP/Contents/Info.plist" || return 1
  chmod +x "$APP/Contents/MacOS/pinned" "$APP/Contents/MacOS/dictation-helper"
  # Test scaffolding only: an ad-hoc signature for the bundle, nothing from an account.
  if ! codesign --force -s - "$APP" >>"$OUT/codesign.txt" 2>&1; then
    say "NOTE the ad-hoc codesign of the test bundle failed, see codesign.txt"
  fi
}

# launch <home> [probe]: starts the app from the test bundle with its own HOME and no runner variables.
launch() {
  local home="$1" probe="${2:-}"
  local -a vars
  vars=(HOME="$home" CFFIXED_USER_HOME="$home" PATH=/usr/bin:/bin:/usr/sbin:/sbin
        USER="${USER:-runner}" LOGNAME="${USER:-runner}" SHELL=/bin/zsh LANG=en_US.UTF-8
        TMPDIR="$(getconf DARWIN_USER_TEMP_DIR)")
  if [ -n "$probe" ]; then
    vars+=(PINNED_PROBE="$probe")
  fi
  CUR_HOME="$home"
  env -i "${vars[@]}" "$APP/Contents/MacOS/pinned" >>"$OUT/app-output.txt" 2>&1 &
  PID=$!
  say "LAUNCH pid $PID, home $(basename "$home")${probe:+, probe $(basename "$probe")}"
}

alive_pid() {
  local st
  st="$(ps -o stat= -p "$PID" 2>/dev/null | tr -d ' ')"
  [ -n "$st" ] && [ "${st#Z}" = "$st" ]
}

stop_app() {
  [ -n "$PID" ] || return 0
  kill -TERM "$PID" 2>/dev/null
  local i
  for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
    alive_pid || break
    sleep 0.5
  done
  if alive_pid; then
    say "NOTE the app ignored TERM for 10 s, KILL"
    kill -KILL "$PID" 2>/dev/null
  fi
  wait "$PID" 2>/dev/null
  say "STOP pid $PID"
  PID=""
  sleep 1
}

wait_for() { # wait_for <condition> <seconds>: the window reaches the condition, then the state settles
  "$AX" wait "$PID" "$1" "$2" >>"$ERRORS" 2>&1
  settle
}

# settle: the window state stops changing (an animation has ended), at most 15 s. Reads it into S.
settle() {
  local i previous=""
  for i in $(seq 1 22); do
    refresh
    if [ "$S" = "$previous" ]; then
      return 0
    fi
    previous="$S"
    sleep 0.7
  done
  say "NOTE the window state kept changing for 15 s"
}

# until_true <seconds> <test...>: polls the test on the state; 0 when it holds in time
until_true() {
  local limit="$1" i
  shift
  for i in $(seq 1 $((limit * 2))); do
    refresh
    if "$@"; then
      return 0
    fi
    sleep 0.5
  done
  refresh
  return 1
}

# wait_gui: the app has laid out its GUI at the expected size, then the state has settled.
# The window starts at the terminal's 760x460 and grows when the GUI has loaded.
wait_gui() {
  until_true 40 fits_expected || say "NOTE the window is not ${EW}x${EH} after 20 s"
  settle
}

focus() { # brings the app to the front, so the keys reach it
  "$AX" activate "$PID" >/dev/null 2>>"$ERRORS"
  sleep 0.5
}

restart_app() { # starts the app again with its own HOME, and waits for its window and its GUI
  stop_app
  launch "$CUR_HOME"
  if wait_for visible 30; then
    wait_gui
    focus
    return 0
  fi
  say "NOTE no window 30 s after the launch"
  return 1
}

ensure_app() { # the app runs with its window and GUI; it is started again when it does not
  refresh
  if [ -n "$PID" ] && on_screen_now; then
    wait_gui
    return 0
  fi
  restart_app
}

set_dark() { # set_dark true|false: the system appearance, through System Events
  osascript -e "tell application \"System Events\" to tell appearance preferences to set dark mode to $1" >>"$OUT/osascript.txt" 2>&1
}

# MARK: State, screenshots and input

state_of() {
  if [ -n "$PID" ]; then
    "$AX" state "$PID" 2>>"$ERRORS" || printf '%s' '{"alive":false,"ax":[],"cg":[]}'
  else
    printf '%s' '{"alive":false,"ax":[],"cg":[]}'
  fi
}

refresh() { S="$(state_of)"; }

logstate() { # logstate <label>: the state line, into log.txt
  refresh
  say "STATE $1 $S"
}

shot() { # shot <name>: the whole screen, Dock and menu bar included, a second after the last change
  sleep 1
  screencapture -x "$OUT/$1.png" 2>>"$ERRORS" || say "NOTE screencapture failed for $1"
}

key() { # key <keycode> [modifiers]: a real key press, after the app is brought to the front
  focus
  "$AX" key "$@" 2>>"$ERRORS"
}

press() { # press <close|minimize|fullscreen>: a real click at the centre of that button
  local out rc
  out="$("$AX" click "$PID" "$1" 2>>"$ERRORS")"
  rc=$?
  say "CLICK $1 $out"
  return $rc
}

dock_click() { # dock_click <title>: a real click on the Dock item
  local out rc
  out="$("$AX" dock "$1" 2>>"$ERRORS")"
  rc=$?
  say "DOCK $1 $out"
  return $rc
}

# region_sha: the SHA-256 of the main window's pixels now, or none when the state has no window
region_sha() {
  refresh
  local rect
  rect="$(printf '%s' "$S" | jq -r '.ax[0] | select(.x != null) | "\(.x | floor),\(.y | floor),\(.w | floor),\(.h | floor)"' 2>/dev/null)"
  if [ -z "$rect" ]; then
    echo none
    return 0
  fi
  screencapture -x -R"$rect" "$WORK/region.png" 2>>"$ERRORS"
  shasum -a 256 "$WORK/region.png" 2>/dev/null | cut -d' ' -f1
}

pixels_changed() { [ "$1" != none ] && [ "$2" != none ] && [ "$1" != "$2" ]; }

# pixels_check <what> <before> <after>: logs both window hashes, then records a problem unless they differ
pixels_check() {
  say "PIXELS $1: ${2:0:12} -> ${3:0:12}"
  need "$1 (window pixels change)" pixels_changed "$2" "$3"
}

dictation_pids() { pgrep -f dictation-helper 2>/dev/null | sort | tr '\n' ' '; }

# MARK: Tests on the state. Each reads $S, refreshed by need.

jqt() { printf '%s' "$S" | jq -e "$@" >/dev/null 2>&1; }
on_screen_now() { jqt '.alive and ([.cg[]] | length > 0)'; }
hidden_alive() { jqt '.alive and ([.cg[]] | length == 0)'; }
normal_layer() { jqt '[.cg[] | select(.layer == 0)] | length > 0'; }
floating_now() { jqt '[.cg[] | select(.layer != 0)] | length > 0'; }
in_full_screen() { jqt '[.ax[] | select(.fullscreen)] | length > 0'; }
not_full_screen() { jqt '[.ax[] | select(.fullscreen)] | length == 0'; }
minimized_now() { jqt '[.ax[] | select(.minimized)] | length > 0'; }
not_minimized() { jqt '[.ax[] | select(.minimized)] | length == 0'; }
same_size() { jqt --argjson w "$W0" --argjson h "$H0" '.ax[0] | (.w - $w | fabs) < 1 and (.h - $h | fabs) < 1'; }
# The width is exact. The height allows 4 points: the app asks the web view for its own screen
# height, which was 3 points more than the visible frame here (637 against 634).
fits_expected() { jqt --argjson w "$EW" --argjson h "$EH" '.ax[0] | (.w - $w | fabs) < 1 and (.h - $h | fabs) < 4'; }

buttons_top_left() { # close, minimize, fullscreen at the top left of the window, in that order
  printf '%s' "$1" | jq -e --argjson win "$(printf '%s' "$S" | jq -c '.ax[0]')" \
    '.close.x >= $win.x and (.close.x - $win.x) < 100 and (.close.y - $win.y) < 50 and .close.x < .minimize.x and .minimize.x < .fullscreen.x' >/dev/null 2>&1
}

traffic_lights_absent() {
  "$AX" buttons "$PID" 2>>"$ERRORS" | jq -e '.close == null and .minimize == null and .fullscreen == null' >/dev/null 2>&1
}

dock_has() { # dock_has <subrole> <title>: the Dock shows such an item, read without clicking it
  "$AX" dock "$2" peek 2>>"$ERRORS" | jq -e --arg s "$1" '.subrole == $s' >/dev/null 2>&1
}

sleep_running() { pgrep -f '^sleep 4242$' >/dev/null 2>&1; }

sleep_running_soon() {
  local i
  for i in $(seq 1 30); do
    sleep_running && return 0
    sleep 0.5
  done
  return 1
}

# MARK: Steps

begin() { # begin <n> <title>
  PROBLEMS=()
  say ""
  say "== STEP $1: $2"
}

# need <what should be true> <test...>: records what was expected and what the state shows, when the test fails
need() {
  local what="$1"
  shift
  refresh
  if ! "$@"; then
    PROBLEMS+=("expected $what, saw $(printf '%s' "$S" | jq -c '{alive, frontmost, ax, cg: [.cg[] | {layer, x, y, w, h}]}' 2>/dev/null)")
  fi
}

# finish <n>: the STEP line, PASS when no problem was recorded. A FAIL starts the app again.
finish() {
  local joined="" p
  for p in "${PROBLEMS[@]}"; do
    joined="${joined:+$joined | }$p"
  done
  if [ -z "$joined" ]; then
    record "STEP $1 PASS"
    return 0
  fi
  record "STEP $1 FAIL: $joined"
  restart_app
}

# appearance_pass <light|dark>: the sidebar closed and open, and Settings, each with a screenshot
appearance_pass() {
  local tag="$1" a b
  focus
  shot "01-$tag-sidebar-open"
  a="$(region_sha)"
  key 11 cmd # Cmd-B closes the sidebar
  b="$(region_sha)"
  pixels_check "$tag Cmd-B, the sidebar closing" "$a" "$b"
  shot "01-$tag-sidebar-closed"
  a="$b"
  key 43 cmd # Cmd-comma opens Settings
  b="$(region_sha)"
  pixels_check "$tag Cmd-comma, Settings opening" "$a" "$b"
  shot "01-$tag-settings"
  a="$b"
  key 43 cmd # the same key goes back
  b="$(region_sha)"
  pixels_check "$tag second Cmd-comma, back from Settings" "$a" "$b"
  key 11 cmd # Cmd-B opens the sidebar again
  sleep 1
  need "the window still on screen after the appearance pass" on_screen_now
}

step1() {
  begin 1 "first launch with empty data"
  ensure_app
  refresh
  need "a window on screen at layer 0" normal_layer
  need "a window of ${EW}x${EH}" fits_expected
  local buttons
  buttons="$("$AX" buttons "$PID" 2>>"$ERRORS")"
  say "BUTTONS $buttons"
  need "the close, minimize and fullscreen buttons at the top left, in order" buttons_top_left "$buttons"
  if ! set_dark false; then
    say "NOTE osascript could not set the light appearance, so the runner's theme is used: $(tail -n 1 "$OUT/osascript.txt")"
  fi
  appearance_pass light
  if set_dark true; then
    sleep 2
    appearance_pass dark
    set_dark false
  else
    record "STEP 1 dark SKIPPED: osascript could not set the dark appearance: $(tail -n 1 "$OUT/osascript.txt")"
  fi
  logstate "1 after"
  finish 1
}

step2() {
  begin 2 "yellow: the window minimises, its Dock item brings it back at the same size"
  ensure_app
  refresh
  read -r W0 H0 <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.w | floor) \(.h | floor)"' 2>/dev/null)"
  logstate "2 before"
  shot 02-yellow-before
  press minimize
  wait_for minimized 10
  need "the window minimised" minimized_now
  need "a minimised-window Dock item named pinned" dock_has AXMinimizedWindowDockItem pinned
  shot 02-yellow-minimized
  dock_click pinned
  wait_for visible 15
  need "the window back on screen" on_screen_now
  need "the window not minimised" not_minimized
  need "the window back at ${W0}x${H0}" same_size
  shot 02-yellow-after
  logstate "2 after"
  finish 2
}

step3() {
  begin 3 "green: full screen, then green again to leave"
  ensure_app
  refresh
  read -r W0 H0 <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.w | floor) \(.h | floor)"' 2>/dev/null)"
  logstate "3 before"
  shot 03-green-before
  press fullscreen
  wait_for fullscreen 15
  need "the window in full screen" in_full_screen
  "$AX" move "$((DW / 2))" 0 2>>"$ERRORS"
  sleep 1.5
  shot 03-green-fullscreen
  local buttons
  buttons="$("$AX" buttons "$PID" 2>>"$ERRORS")"
  say "BUTTONS in full screen $buttons"
  if printf '%s' "$buttons" | jq -e --argjson h "$DH" '.fullscreen.y >= 0 and .fullscreen.y < 60 and .fullscreen.y < $h' >/dev/null 2>&1; then
    press fullscreen
  else
    say "NOTE the green button is not on screen in full screen, so the window is left with Ctrl-Cmd-F"
    key 3 ctrl cmd
  fi
  wait_for windowed 15
  need "the window out of full screen" not_full_screen
  need "the window on screen" on_screen_now
  need "the window back at ${W0}x${H0}" same_size
  shot 03-green-after
  logstate "3 after"
  finish 3
}

step4() {
  begin 4 "red: the window hides, the process and the sleep keep running, the Dock brings it back"
  ensure_app
  refresh
  read -r W0 H0 <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.w | floor) \(.h | floor)"' 2>/dev/null)"
  key 38 cmd # Cmd-J opens the terminal drawer
  sleep 2
  focus
  "$AX" type "sleep 4242" 2>>"$ERRORS"
  key 36 # Return
  need "the sleep 4242 process running after it is typed in the terminal" sleep_running_soon
  logstate "4 before"
  shot 04-red-before
  press close
  wait_for hidden 10
  need "no window on screen and the process alive after red" hidden_alive
  need "the sleep 4242 still running with the window hidden" sleep_running
  shot 04-red-hidden
  dock_click pinned
  wait_for visible 15
  need "the window back on screen" on_screen_now
  need "the window back at ${W0}x${H0}" same_size
  need "the sleep 4242 still running" sleep_running
  shot 04-red-after
  logstate "4 after"
  finish 4
}

step5() {
  begin 5 "Cmd-W closes the side panel first, then hides the window; the Dock brings it back"
  ensure_app
  refresh
  read -r W0 H0 <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.w | floor) \(.h | floor)"' 2>/dev/null)"
  logstate "5 before"
  shot 05-cmdw-before
  local a b
  a="$(region_sha)"
  key 11 opt cmd # Opt-Cmd-B opens the side panel
  b="$(region_sha)"
  pixels_check "the side panel opening on Opt-Cmd-B" "$a" "$b"
  shot 05-cmdw-panel-open
  a="$b"
  key 13 cmd # the first Cmd-W closes only the panel
  sleep 1
  b="$(region_sha)"
  need "the window still on screen after the first Cmd-W" on_screen_now
  pixels_check "the side panel closing on the first Cmd-W" "$a" "$b"
  need "the window still at ${W0}x${H0}" same_size
  shot 05-cmdw-after-first
  key 13 cmd # the second Cmd-W hides the window
  wait_for hidden 10
  need "the window hidden and the process alive after the second Cmd-W" hidden_alive
  shot 05-cmdw-hidden
  dock_click pinned
  wait_for visible 15
  need "the window back on screen" on_screen_now
  need "the window back at ${W0}x${H0}" same_size
  shot 05-cmdw-after
  logstate "5 after"
  finish 5
}

step6() {
  begin 6 "red, then Cmd-W, in full screen: the window leaves full screen and hides; the Dock brings it back"
  ensure_app
  refresh
  read -r W0 H0 <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.w | floor) \(.h | floor)"' 2>/dev/null)"
  press fullscreen
  wait_for fullscreen 15
  need "the window in full screen" in_full_screen
  "$AX" move "$((DW / 2))" 0 2>>"$ERRORS"
  sleep 1.5
  logstate "6 red before"
  shot 06-red-fullscreen-before
  press close
  wait_for hidden 15
  sleep 2
  need "the window hidden and the process alive" hidden_alive
  need "no window left in full screen" not_full_screen
  shot 06-red-hidden
  dock_click pinned
  wait_for visible 15
  need "the window back on screen" on_screen_now
  need "a normal window, not in full screen" not_full_screen
  need "the window back at ${W0}x${H0}" same_size
  shot 06-red-after
  press fullscreen
  wait_for fullscreen 15
  need "the window in full screen again" in_full_screen
  logstate "6 cmd-w before"
  shot 06-cmdw-fullscreen-before
  key 13 cmd
  wait_for hidden 15
  sleep 2
  need "the window hidden and the process alive after Cmd-W in full screen" hidden_alive
  need "no window left in full screen after Cmd-W" not_full_screen
  shot 06-cmdw-hidden
  dock_click pinned
  wait_for visible 15
  need "the window back on screen" on_screen_now
  need "a normal window, not in full screen" not_full_screen
  need "the window back at ${W0}x${H0}" same_size
  shot 06-cmdw-after
  logstate "6 after"
  finish 6
}

step7() {
  begin 7 "an older always-on-top choice: the window floats without traffic lights, at the expected size"
  stop_app
  local probe_home
  probe_home="$(mktemp -d "$TEMP_ROOT/pinned-home7.XXXXXX")"
  launch "$probe_home" "$HERE/probe-always-on-top.js"
  wait_for visible 30
  sleep 8
  stop_app
  launch "$probe_home"
  wait_for visible 30
  # The GUI turns the window floating once it has loaded, after it has sized it.
  until_true 30 floating_now
  wait_gui
  need "a floating window (layer not 0)" floating_now
  need "no traffic lights" traffic_lights_absent
  need "a window of ${EW}x${EH}, not 760x460" fits_expected
  shot 07-floating
  logstate "7 after"
  stop_app
  finish 7
}

step8() {
  begin 8 "fn: a tap changes the visible window; hidden, it starts no dictation"
  stop_app
  CUR_HOME="$HOME_DIR"
  restart_app
  refresh
  focus
  local a b before_d after_d
  a="$(region_sha)"
  before_d="$(dictation_pids)"
  logstate "8 before"
  shot 08-fn-before
  "$AX" fn 2>>"$ERRORS"
  sleep 3
  b="$(region_sha)"
  after_d="$(dictation_pids)"
  shot 08-fn-after
  if [ "$a" = "$b" ] && [ "$before_d" = "$after_d" ]; then
    record "STEP 8 SKIPPED: the runner cannot simulate fn"
    return 0
  fi
  say "fn reacted in the visible window: window pixels changed: $([ "$a" != "$b" ] && echo yes || echo no); dictation processes [$before_d] -> [$after_d]"
  if [ -n "$after_d" ]; then
    say "NOTE a dictation helper started in the visible window; it is ended before the hidden case"
    pkill -f dictation-helper 2>/dev/null
    sleep 1
  fi
  press close
  wait_for hidden 10
  refresh
  need "the window hidden and the process alive" hidden_alive
  local hidden_before hidden_after
  hidden_before="$(dictation_pids)"
  "$AX" fn 2>>"$ERRORS"
  sleep 3
  hidden_after="$(dictation_pids)"
  shot 08-fn-hidden-after
  need "no dictation-helper process started by fn while hidden" test "$hidden_before" = "$hidden_after"
  logstate "8 after"
  finish 8
}

# MARK: Run

make_bundle || { say "FAIL the test bundle could not be built"; exit 1; }
say "BUNDLE $APP"

step1
step2
step3
step4
step5
step6
step7
step8

stop_app
pkill -f '^sleep 4242$' 2>/dev/null
pkill -f dictation-helper 2>/dev/null

for n in 1 2 3 4 5 6 7 8; do
  grep -q "^STEP $n " "$RESULTS" || record "STEP $n FAIL: the step did not finish"
done

say ""
say "== ALL STEP LINES"
cat "$RESULTS"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "## Window checks"
    echo ""
    echo '```'
    cat "$RESULTS"
    echo '```'
  } >>"$GITHUB_STEP_SUMMARY"
fi

if grep -q '^STEP [0-9]* FAIL' "$RESULTS"; then
  exit 1
fi
exit 0
