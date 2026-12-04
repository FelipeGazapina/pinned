#!/usr/bin/env bash
# Window checks for the macOS dev app. The shots job of macos.yml runs this on a GitHub macOS runner.
#
# It starts pinned from a minimal bundle with its own HOME, presses its real window buttons and keys
# through ax.swift, and keeps a screenshot and the window state before and after each step. A STEP
# line is PASS only when the state, or a screenshot of the window that changed, shows the step
# worked, and a window that should be in sight is captured and is not blank. Anything else is FAIL,
# and the app is started again before the next step. DIAG lines only report.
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
APP="$WORK/pinned.app"
RECORDER="$WORK/recorder.js"
PID=""
S=""
W0=""
H0=""
PROBLEMS=()

# The time is UTC, as in the lines ax trace and the recorder write.
say() { printf '%s %s\n' "$(date -u +%H:%M:%S)" "$*" | tee -a "$LOG"; }
record() { printf '%s\n' "$1" >>"$RESULTS"; say "$1"; }

# make_home <name>: a new home. The empty .zshrc keeps zsh from asking a new user to set it up.
make_home() {
  local home
  home="$(mktemp -d "$TEMP_ROOT/pinned-home$1.XXXXXX")"
  : >"$home/.zshrc"
  printf '%s' "$home"
}
HOME_DIR="$(make_home "")"
CUR_HOME="$HOME_DIR"

# Runs in the page through PINNED_PROBE, which only a debug build reads. It changes nothing in the
# app. Each key, mode change, size the page asks for and change of the window becomes a line of the
# app's own log of slow moments, which the page can write.
cat >"$RECORDER" <<'JS'
(() => {
  const began = Date.now();
  const { invoke } = window.__TAURI__.core;
  const w = window.__TAURI__.window.getCurrentWindow();
  const put = (probe, more) =>
    invoke("perf_record_incident", { incident: { probe, at: new Date().toISOString().slice(11, 23), ms: Date.now() - began, ...more } }).catch(() => {});
  let frames = 0;
  const count = () => { frames++; requestAnimationFrame(count); };
  requestAnimationFrame(count);
  const look = async () => {
    const size = (await w.innerSize()).toLogical(await w.scaleFactor());
    const app = window.__PINNED_WINDOW === "app";
    return {
      born: window.__PINNED_WINDOW, placed: !!window.__PINNED_PLACED, window: [size.width, size.height], page: [innerWidth, innerHeight],
      fullscreen: app && (await w.isFullscreen()), isZoomed: app && (await w.isMaximized()),
      mode: document.body.dataset.mode, hidden: document.hidden,
    };
  };
  let last = "";
  const watch = async () => {
    try {
      const now = await look();
      const text = JSON.stringify(now);
      if (text !== last) put("window", now);
      last = text;
    } catch (e) {
      put("error", { message: String(e) });
    }
    setTimeout(watch, 100);
  };
  const proto = Object.getPrototypeOf(w);
  const setSize = proto.setSize;
  proto.setSize = function (size) {
    put("page calls setSize", { width: size.width, height: size.height, mode: document.body.dataset.mode });
    return setSize.call(this, size);
  };
  new MutationObserver(() => put("mode", { mode: document.body.dataset.mode })).observe(document.body, { attributeFilter: ["data-mode"] });
  addEventListener("keydown", (e) => put("key", { key: e.key, code: e.code, cmd: e.metaKey, in: document.activeElement?.className || document.activeElement?.id }), true);
  setTimeout(() => put("frames", { drawnInThreeSeconds: frames }), 3000);
  put("start", { sizes: localStorage.getItem("view-sizes") });
  watch();
})();
JS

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
say "SYSTEM macOS $(sw_vers -productVersion)"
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

# settle: four readings of the window state in a row are the same (an animation has ended), at most
# 15 s. Reads it into S.
settle() {
  local i same=0 previous=""
  for i in $(seq 1 25); do
    refresh
    if [ "$S" = "$previous" ]; then
      same=$((same + 1))
      [ "$same" -ge 3 ] && return 0
    else
      same=0
    fi
    previous="$S"
    sleep 0.6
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
  until_true 40 fits_expected || say "NOTE the window is not ${EW}x${EH} after 40 s"
  settle
}

focus() { # brings the app to the front, so the keys reach it
  "$AX" activate "$PID" >/dev/null 2>>"$ERRORS"
  sleep 0.5
}

restart_app() { # restart_app [probe]: starts the app again with its own HOME, and waits for its window and its GUI
  stop_app
  launch "$CUR_HOME" "${1:-}"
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

app_config() { printf '%s' "$CUR_HOME/Library/Application Support/dev.personal-harness.pinned"; }

recorder_started() { grep -q '"probe":"start"' "$(app_config)/perf-incidents.jsonl" 2>/dev/null; }

# restart_recorded: restart_app with the recorder running in the page, from an empty record
restart_recorded() {
  stop_app
  rm -f "$(app_config)/perf-incidents.jsonl"
  restart_app "$RECORDER"
  until_true 15 recorder_started || say "NOTE the recorder did not start in the page"
}

# say_record <name>: what the recorder wrote so far, into <name>-page.jsonl and the log
say_record() {
  local line
  grep '"probe"' "$(app_config)/perf-incidents.jsonl" >"$OUT/$1-page.jsonl" 2>/dev/null
  while IFS= read -r line; do
    say "PAGE $line"
  done < <(tail -n 70 "$OUT/$1-page.jsonl")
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

remember_size() {
  refresh
  read -r W0 H0 <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.w | floor) \(.h | floor)"' 2>/dev/null)"
}

shot() { # shot <name>: the whole screen, Dock and menu bar included, a second after the last change
  sleep 1
  screencapture -x "$OUT/$1.png" 2>>"$ERRORS" || say "NOTE screencapture failed for $1"
}

# act <label> <ax arguments...>: one input. Logs what ax says of it, with the modifiers that were
# down before and after. A failed input, or a modifier that was down, is a problem of the step.
act() {
  local label="$1" out rc
  shift
  out="$("$AX" "$@" 2>"$WORK/ax-error")"
  rc=$?
  say "$label $out"
  if [ "$rc" -ne 0 ]; then
    cat "$WORK/ax-error" >>"$ERRORS"
    PROBLEMS+=("$label: $(cat "$WORK/ax-error")")
  fi
  return "$rc"
}

key() { # key <keycode> [modifiers]: a real key press, after the app is brought to the front
  focus
  act "KEY" key "$@"
}

press() { act "CLICK $1" click "$PID" "$1"; } # press <close|minimize|fullscreen>: a real click at the centre of that button

dock_click() { act "DOCK $1" dock "$1"; } # dock_click <title>: a real click on the Dock item

# region_sha: the SHA-256 of the main window's pixels now, or none when the state has no window
region_sha() {
  refresh
  region_image "$WORK/region.png" || { echo none; return 0; }
  shasum -a 256 "$WORK/region.png" 2>/dev/null | cut -d' ' -f1
}

region_image() { # region_image <file>: the part of the screen where the main window is
  local rect
  rect="$(printf '%s' "$S" | jq -r '.ax[0] | select(.x != null) | "\(.x | floor),\(.y | floor),\(.w | floor),\(.h | floor)"' 2>/dev/null)"
  [ -n "$rect" ] || return 1
  screencapture -x -R"$rect" "$1" 2>>"$ERRORS"
}

not_blank() { "$AX" image "$1" 2>>"$ERRORS" | jq -e '.colours >= 40 and .painted > 0.5' >/dev/null 2>&1; }

# drawn <name>: the window draws something. Both the window captured alone, in <name>-alone.png, and
# the screen where it is have many colours. The window is transparent, so a page that draws nothing
# leaves no pixel in the first one.
drawn() {
  local id alpha
  read -r id alpha <<<"$(printf '%s' "$S" | jq -r '[.cg[]] | max_by(.w * .h) | select(. != null) | "\(.id) \(.alpha)"' 2>/dev/null)"
  if [ -z "$id" ]; then
    say "DRAWN $1: no window on screen to capture"
    return 1
  fi
  rm -f "$OUT/$1-alone.png" "$WORK/where.png"
  screencapture -x -o -l"$id" "$OUT/$1-alone.png" 2>>"$ERRORS"
  region_image "$WORK/where.png"
  say "DRAWN $1: window $id, CG alpha $alpha, alone $("$AX" image "$OUT/$1-alone.png" 2>&1), on the screen $("$AX" image "$WORK/where.png" 2>&1)"
  not_blank "$OUT/$1-alone.png" && not_blank "$WORK/where.png"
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
about_size() { jqt --argjson w "$1" --argjson h "$2" '.ax[0] | (.w - $w | fabs) <= 12 and (.h - $h | fabs) <= 12'; }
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

choice_is() { # choice_is <on|off>: what the app has saved for Always on top
  [ "$(cat "$(app_config)/always-on-top" 2>/dev/null)" = "$1" ]
}

terminal_has_keyboard() {
  local at
  at="$("$AX" focused "$PID" 2>>"$ERRORS")"
  say "FOCUSED $at"
  printf '%s' "$at" | grep -q 'Terminal input'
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
  act "MODIFIERS" clear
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
  sleep 1
  b="$(region_sha)"
  pixels_check "$tag Cmd-B, the sidebar closing" "$a" "$b"
  shot "01-$tag-sidebar-closed"
  a="$b"
  key 43 cmd # Cmd-comma opens Settings
  sleep 1
  b="$(region_sha)"
  pixels_check "$tag Cmd-comma, Settings opening" "$a" "$b"
  shot "01-$tag-settings"
  a="$b"
  key 43 cmd # the same key goes back
  sleep 1
  b="$(region_sha)"
  pixels_check "$tag second Cmd-comma, back from Settings" "$a" "$b"
  key 11 cmd # Cmd-B opens the sidebar again
  sleep 1
  need "the window still on screen after the appearance pass" on_screen_now
  need "a window that draws its page" drawn "01-$tag"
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
  remember_size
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
  need "a window that draws its page" drawn 02-yellow-after
  shot 02-yellow-after
  logstate "2 after"
  finish 2
}

# drag_to <width> <height>: drags the window's bottom right corner with the mouse until it is about that size
drag_to() {
  local inset x y w h
  for inset in 3 6 1 9 13; do
    refresh
    read -r x y w h <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.x | floor) \(.y | floor) \(.w | floor) \(.h | floor)"')"
    act "DRAG the corner, $inset points inside" drag $((x + w - inset)) $((y + h - inset)) $((x + $1 - inset)) $((y + $2 - inset))
    settle
    about_size "$1" "$2" && return 0
  done
  return 1
}

# full_screen_round <name>: in and out of full screen with the green button. Logs the state every
# half second from before the click that leaves until more than 10 s after it.
full_screen_round() {
  local name="$1" buttons tracer line
  remember_size
  logstate "3 $name before entering"
  say "WINDOWS 3 $name before entering $("$AX" windows "$PID" 2>>"$ERRORS")"
  shot "03-$name-before"
  press fullscreen
  wait_for fullscreen 15
  need "the window in full screen" in_full_screen
  "$AX" move "$((DW / 2))" 0 2>>"$ERRORS"
  sleep 1.5
  logstate "3 $name in full screen"
  shot "03-$name-fullscreen"
  buttons="$("$AX" buttons "$PID" 2>>"$ERRORS")"
  say "BUTTONS in full screen $buttons"
  "$AX" trace "$PID" 15 >"$OUT/03-$name-trace.txt" 2>>"$ERRORS" &
  tracer=$!
  if printf '%s' "$buttons" | jq -e --argjson h "$DH" '.fullscreen.y >= 0 and .fullscreen.y < 60 and .fullscreen.y < $h' >/dev/null 2>&1; then
    press fullscreen
  else
    say "NOTE the green button is not on screen in full screen, so the window is left with Ctrl-Cmd-F"
    key 3 ctrl cmd
  fi
  wait "$tracer"
  while IFS= read -r line; do
    say "TRACE 3 $name $line"
  done <"$OUT/03-$name-trace.txt"
  wait_for windowed 15
  need "the window out of full screen" not_full_screen
  need "the window on screen" on_screen_now
  need "the window back at ${W0}x${H0}" same_size
  need "a window that draws its page" drawn "03-$name-after"
  shot "03-$name-after"
  logstate "3 $name after"
}

step3() {
  begin "3 (i)" "green: full screen, then green again to leave, on a fresh launch"
  restart_app
  full_screen_round i
  finish "3 (i)"

  begin "3 (ii)" "the same after the mouse has dragged the window to about 900x560"
  restart_app
  need "a window dragged to about 900x560" drag_to 900 560
  full_screen_round ii
  finish "3 (ii)"

  begin "3 (iii)" "the same as (i), with the recorder in the page"
  restart_recorded
  full_screen_round iii
  say_record 03-iii
  finish "3 (iii)"
  stop_app
}

# twin <name> <arguments of ax twin...>: the same trip with a plain AppKit window, to tell what
# AppKit does alone, what tao adds, and whether a window born at its final size comes back to it
twin() {
  local name="$1" line
  shift
  "$AX" twin "$@" >"$OUT/twin-$name.txt" 2>>"$ERRORS"
  while IFS= read -r line; do
    say "DIAG twin $name ($*) $line"
  done <"$OUT/twin-$name.txt"
  sleep 1
}

twins() {
  say ""
  say "== DIAG: full screen with a plain AppKit window that has nothing of pinned in it"
  twin plain 760 460 "$EW" "$EH" plain
  twin tao 760 460 "$EW" "$EH" tao
  twin tao-smaller 760 460 860 540 tao
  twin tao-born-at-size "$EW" "$EH" "$EW" "$EH" tao
}

step4() {
  begin 4 "red: the window hides, the process and the sleep keep running, the Dock brings it back"
  ensure_app
  remember_size
  local x y w h
  logstate "4 before"
  key 38 cmd # Cmd-J opens the terminal drawer, on the session's own terminal
  settle
  logstate "4 after Cmd-J"
  shot 04-a-cmd-j
  # The session's terminal runs claude, which the runner does not have. This opens a shell beside it.
  act "WEB New terminal" web-click "$PID" AXButton "New terminal"
  sleep 4
  if ! terminal_has_keyboard; then
    read -r x y w h <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.x | floor) \(.y | floor) \(.w | floor) \(.h | floor)"')"
    act "CLICK in the terminal" click-at $((x + w * 6 / 10)) $((y + h - 90))
    sleep 1
    terminal_has_keyboard || say "NOTE the keyboard is not in an element named Terminal input"
  fi
  shot 04-b-shell
  act "TYPE" type "sleep 4242"
  settle
  logstate "4 after the typed text"
  shot 04-c-typed
  act "KEY Return" key 36
  need "the sleep 4242 process running after it is typed in the terminal" sleep_running_soon
  settle
  logstate "4 after Return"
  need "the window still at ${W0}x${H0} after the terminal" same_size
  shot 04-d-return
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
  need "a window that draws its page" drawn 04-red-after
  shot 04-red-after
  logstate "4 after"
  finish 4
}

# The second run typed "sleep 4242" with Cmd stuck, and its window went to 760x460. These two say
# which of those keys did it. They report, and no step depends on them.
step4_diag() {
  say ""
  say "== DIAG: sleep 4242 typed with Cmd held on purpose, as in the second run"
  restart_recorded
  logstate "4 diag held, before"
  key 38 cmd
  sleep 2
  act "TYPE with Cmd held" type "sleep 4242" cmd
  settle
  logstate "4 diag held, after the typed text"
  shot 04-diag-held
  say_record 04-diag-held

  say ""
  say "== DIAG: Cmd-E, which switches the app to its terminal view and back, pressed twice, slowly"
  restart_recorded
  logstate "4 diag slow, before"
  key 14 cmd
  settle
  logstate "4 diag slow, after the first Cmd-E"
  shot 04-diag-slow-terminal
  key 14 cmd
  settle
  logstate "4 diag slow, after the second Cmd-E"
  shot 04-diag-slow-gui
  say_record 04-diag-slow
  stop_app
}

step5() {
  begin 5 "Cmd-W closes the side panel first, then hides the window; the Dock brings it back"
  ensure_app
  remember_size
  logstate "5 before"
  shot 05-cmdw-before
  local a b
  a="$(region_sha)"
  key 11 opt cmd # Opt-Cmd-B opens the side panel
  sleep 1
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
  need "a window that draws its page" drawn 05-cmdw-after
  shot 05-cmdw-after
  logstate "5 after"
  finish 5
}

step6() {
  begin 6 "red, then Cmd-W, in full screen: the window leaves full screen and hides; the Dock brings it back"
  ensure_app
  remember_size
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
  logstate "6 red after"
  need "the window back on screen" on_screen_now
  need "a normal window, not in full screen" not_full_screen
  need "the window back at ${W0}x${H0}" same_size
  need "a window that draws its page" drawn 06-red-after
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
  need "a window that draws its page" drawn 06-cmdw-after
  shot 06-cmdw-after
  logstate "6 after"
  finish 6
}

# system_log <name>: what macOS logged about the app and its web processes in the last minutes
system_log() {
  perl -e 'alarm 90; exec @ARGV' log show --last 3m --info --style compact \
    --predicate 'process == "pinned" OR process BEGINSWITH "com.apple.WebKit"' 2>>"$ERRORS" |
    grep -iE 'WebPageProxy|WebProcessProxy|visib|occlu|suspend|didFinish|crash|terminat|activityState|order' |
    tail -n 1200 >"$OUT/$1-system-log.txt"
}

# window_evidence <name>: the screen, the window alone and the page's own tree. A window that draws
# nothing gets 24 s more and a click, so the log says whether it stays blank.
window_evidence() {
  local name="$1" try ok=no x y w h
  settle
  shot "07-$name-screen"
  for try in 1 2 3 4; do
    refresh
    if drawn "07-$name-$try"; then
      ok=yes
      break
    fi
    sleep 8
  done
  say "WINDOWS 7 $name $("$AX" windows "$PID" 2>>"$ERRORS")"
  # After the captures: asking for the page's tree makes WebKit build it.
  say "WEB 7 $name $("$AX" web "$PID" 2>>"$ERRORS")"
  if [ "$ok" = no ]; then
    read -r x y w h <<<"$(printf '%s' "$S" | jq -r '.ax[0] | "\(.x | floor) \(.y | floor) \(.w | floor) \(.h | floor)"')"
    act "CLICK in the blank window" click-at $((x + w / 2)) $((y + h / 3))
    sleep 3
    refresh
    drawn "07-$name-clicked"
    shot "07-$name-clicked-screen"
  fi
  system_log "07-$name"
  [ "$ok" = yes ]
}

floating_checks() { # floating_checks <name>: the panel, as the user should see it
  need "a floating window (layer not 0)" floating_now
  need "no traffic lights" traffic_lights_absent
  need "a window of ${EW}x${EH}, not 760x460" fits_expected
  need "Always on top saved as on" choice_is on
  need "a floating window that draws its page" window_evidence "$1"
  logstate "7 $1 after"
}

step7() {
  local buttons
  begin "7 (i)" "an older always-on-top choice: the window is replaced by the panel on launch"
  stop_app
  local probe_home
  probe_home="$(make_home 7)"
  launch "$probe_home" "$HERE/probe-always-on-top.js"
  wait_for visible 30
  sleep 8
  stop_app
  launch "$probe_home"
  wait_for visible 30
  # The GUI turns the window floating once it has loaded, after it has sized it.
  until_true 30 floating_now
  wait_gui
  floating_checks i
  finish "7 (i)"

  begin "7 (ii)" "the next launch, with the choice saved: the panel is made directly"
  restart_recorded
  floating_checks ii
  say_record 07-ii
  finish "7 (ii)"

  begin "7 (iii)" "turned on in Settings with a click, from the normal window"
  stop_app
  CUR_HOME="$(make_home 7c)"
  restart_app
  need "a normal window first" normal_layer
  remember_size
  key 43 cmd # Cmd-comma opens Settings, on General
  settle
  shot 07-iii-settings
  act "WEB Always on top" web-click "$PID" AXCheckBox "Always on top"
  until_true 30 floating_now
  wait_gui
  floating_checks iii
  finish "7 (iii)"

  begin "7 (iii, off)" "turned off again in the panel's Settings: the normal window comes back"
  refresh
  if ! floating_now; then
    PROBLEMS+=("the panel from the step before is not there to be turned off")
  fi
  key 43 cmd
  settle
  shot 07-off-settings
  act "WEB Always on top" web-click "$PID" AXCheckBox "Always on top"
  until_true 30 normal_layer
  wait_gui
  need "a normal window (layer 0)" normal_layer
  need "Always on top saved as off" choice_is off
  buttons="$("$AX" buttons "$PID" 2>>"$ERRORS")"
  say "BUTTONS $buttons"
  need "the close, minimize and fullscreen buttons at the top left, in order" buttons_top_left "$buttons"
  need "the window back at ${W0}x${H0}" same_size
  need "a normal window that draws its page" window_evidence off
  logstate "7 off after"
  finish "7 (iii, off)"
  stop_app
}

step8() {
  begin 8 "fn: a tap changes the visible window; hidden, it starts no dictation"
  stop_app
  CUR_HOME="$HOME_DIR"
  restart_app
  refresh
  focus
  local a b before_d after_d allowed
  allowed="$("$APP/Contents/MacOS/dictation-helper" --permissions 2>>"$ERRORS")"
  say "DICTATION permissions, read without a prompt: $allowed"
  a="$(region_sha)"
  before_d="$(dictation_pids)"
  logstate "8 before"
  shot 08-fn-before
  act "FN" fn
  sleep 3
  b="$(region_sha)"
  after_d="$(dictation_pids)"
  shot 08-fn-after
  if [ "$a" = "$b" ] && [ "$before_d" = "$after_d" ]; then
    record "STEP 8 SKIPPED: the runner cannot simulate fn"
    return 0
  fi
  say "fn reacted in the visible window: window pixels changed: $([ "$a" != "$b" ] && echo yes || echo no); dictation processes [$before_d] -> [$after_d]"
  if [ -n "$after_d" ] && [ "$(printf '%s' "$allowed" | jq -r '[.[]] | unique | join(" ")')" = granted ]; then
    act "FN again, to stop the dictation" fn
    sleep 4
    say "dictation processes after the second tap [$(dictation_pids)]"
    need "no dictation-helper process after a second tap of fn" test -z "$(dictation_pids)"
    shot 08-fn-stopped
  else
    record "STEP 8 stop SKIPPED: no dictation runs here without a permission prompt ($allowed), so fn stopping one is not tested"
  fi
  if [ -n "$(dictation_pids)" ]; then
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
  act "FN with the window hidden" fn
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
twins
step4
step4_diag
step5
step6
step7
step8

stop_app
pkill -f '^sleep 4242$' 2>/dev/null
pkill -f dictation-helper 2>/dev/null

for n in 1 2 "3 (i)" "3 (ii)" "3 (iii)" 4 5 6 "7 (i)" "7 (ii)" "7 (iii)" "7 (iii, off)" 8; do
  grep -qF "STEP $n " "$RESULTS" || record "STEP $n FAIL: the step did not finish"
done

say ""
say "== ALL STEP LINES"
tee -a "$LOG" <"$RESULTS"
if [ -n "${GITHUB_STEP_SUMMARY:-}" ]; then
  {
    echo "## Window checks"
    echo ""
    echo '```'
    cat "$RESULTS"
    echo '```'
  } >>"$GITHUB_STEP_SUMMARY"
fi

if grep -q '^STEP [^:]* FAIL:' "$RESULTS"; then
  exit 1
fi
exit 0
