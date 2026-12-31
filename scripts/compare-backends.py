#!/usr/bin/env python3
"""Asks pinned's Rust and Blood backends the same calls and exits 1 when an answer differs.

A call moves to Blood (blood/shell/owners.blood) only with a case here. The transcripts are copied
first, as clones where the disk can, so a session writing now does not make the two differ.
"""
import argparse, json, os, shutil, subprocess, sys, tempfile, time, urllib.request
from pathlib import Path

PRICES = "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json"
DAY = 86400


def clone(src, dst):
    if not src.is_dir():
        return dst.mkdir(parents=True)
    dst.parent.mkdir(parents=True, exist_ok=True)
    if sys.platform == "darwin" and subprocess.run(["cp", "-Rc", src, dst], stderr=subprocess.DEVNULL).returncode == 0:
        return
    shutil.copytree(src, dst, dirs_exist_ok=True)


class Backend:
    def __init__(self, argv, env):
        self.child = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env)
        self.id = 0

    def ask(self, call):
        self.id += 1
        started = time.monotonic()
        self.child.stdin.write(json.dumps({"type": "call", "id": self.id, "call": call}) + "\n")
        self.child.stdin.flush()
        for line in self.child.stdout:
            said = json.loads(line)
            if said["type"] == "reply" and said["id"] == self.id:
                return said, time.monotonic() - started
        sys.exit(f"{self.child.args[0]} stopped before it answered {call}")

    def close(self):
        self.child.stdin.close()
        self.child.wait()


def by_row(answer):
    """Rust leaves rows that differ only in speed in any order."""
    return sorted(answer.get("ok", []), key=lambda r: (r["at"], r["model"], r["session"], r["speed"]))


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--rust", required=True)
    args.add_argument("--blood", required=True)
    args = args.parse_args()
    home = Path.home()
    now = int(time.time())
    midnight = now - now % DAY
    failed = 0
    with tempfile.TemporaryDirectory(dir=os.environ.get("XDG_CACHE_HOME", home / ".cache")) as root:
        root = Path(root)
        claude, agy, config = root / "claude", root / "agy", root / "config"
        clone(Path(os.environ.get("CLAUDE_CONFIG_DIR", home / ".claude")) / "projects", claude / "projects")
        clone(Path(os.environ.get("PINNED_ANTIGRAVITY_HOME", home / ".pinned/antigravity")) / "projects", agy / "projects")
        config.mkdir()
        # An account the user added, with one message written twice, so there is always something to count.
        added = config / "accounts/side/projects/p"
        added.mkdir(parents=True)
        (config / "accounts.json").write_text(json.dumps([{"id": "side", "provider": "claude", "name": "Side"}, {"id": "cx", "provider": "codex", "name": "Cx"}]))
        stamp = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(now - 3600))
        line = lambda output: json.dumps({"type": "assistant", "timestamp": stamp, "sessionId": "compare", "requestId": "r", "message": {"id": "m", "model": "claude-haiku-5-5", "usage": {"input_tokens": 1000, "output_tokens": output}}})
        (added / "s.jsonl").write_text(line(3) + "\n" + line(7) + "\n")
        rates, book = config / "usage-model-rates.json", config / "usage-prices.json"
        rates.write_bytes(urllib.request.urlopen(PRICES, timeout=30).read())
        book.write_text(json.dumps({"prices": {"claude-haiku-5-5": {"input": 1, "output": 2.5}}, "aliases": {"claude-sonnet-5-5": "claude-sonnet-5-6"}}))
        env = {**os.environ, "CLAUDE_CONFIG_DIR": str(claude), "PINNED_ANTIGRAVITY_HOME": str(agy)}
        rust = Backend([args.rust, "backend", "--config-dir", str(config)], env)
        blood = Backend([args.blood, "--config-dir", str(config), "--claude-home", str(claude), "--antigravity-home", str(agy)], env)
        for since in [midnight - 90 * DAY, midnight - 90 * DAY, midnight - 30 * DAY, midnight - 7 * DAY + 12345, now - DAY, 0]:
            call = {"cmd": "token_usage", "since": since}
            (theirs, slow), (ours, quick) = rust.ask(call), blood.ask(call)
            counted = [r["output"] for r in ours.get("ok", []) if r.get("session_id") == "compare"]
            same = "ok" in theirs and by_row(theirs) == by_row(ours) and counted == [7]
            failed += not same
            print(f"{'same     ' if same else 'DIFFERENT'} token_usage since {since}: {len(ours.get('ok', []))} rows, Rust {slow:.2f} s, Blood {quick:.2f} s")
        rust.close()
        blood.close()
    sys.exit(failed > 0)


main()
