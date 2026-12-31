#!/usr/bin/env bash
# Runs pinned's Blood shell from this checkout, on a config folder of its own.
#
#   scripts/blood-shell.sh [shell options]     build and run, with PINNED_BLOOD_CONFIG as the config folder if set
#   scripts/blood-shell.sh compare             answer the same calls with both backends and compare
#
# Rust is compiled once per version of its sources and kept in ~/.cache/pinned-backend, so every
# worktree with the same crates/ shares one binary and compiles no Rust.
set -euo pipefail
cd "$(dirname "$0")/.."

cache="${XDG_CACHE_HOME:-$HOME/.cache}/pinned-backend"
out="${XDG_CACHE_HOME:-$HOME/.cache}/pinned-shell"
mkdir -p "$cache" "$out"

# The tree id of the Rust sources as they are now, changed and new files included, from an index of its own.
index=$(mktemp)
trap 'rm -f "$index"' EXIT
cp "$(git rev-parse --git-path index)" "$index"
sources=(Cargo.toml Cargo.lock build.rs crates src plugin)
GIT_INDEX_FILE="$index" git add -A -- "${sources[@]}"
key=$(GIT_INDEX_FILE="$index" git ls-files -s -- "${sources[@]}" | git hash-object --stdin)
rust="$cache/$key"

if [[ ! -x "$rust" ]]; then
  build=$(mktemp -d "$cache/build.XXXXXX")
  trap 'rm -rf "$index" "$build"' EXIT
  echo "compiling the Rust backend once for these sources" >&2
  CARGO_TARGET_DIR="$build" CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}" cargo build --locked -p pinned-server --bin pinned-server
  mv "$build/debug/pinned-server" "$rust"
  rm -rf "$build"
fi
# One that no worktree ran for two weeks goes.
touch "$rust"
find "$cache" -maxdepth 1 -type f -mtime +14 -delete
rm -f "$index"

blood=$(cd blood && blood --version | awk '{print $2}')
id=$(printf '%s' "$PWD" | git hash-object --stdin | cut -c1-12)
backend="$out/$id-backend" shell="$out/$id-shell"
(cd blood && blood build backend.main --opt 3 --lto thin -o "$backend" && blood build shell.main -o "$shell") >&2
echo "blood $blood, backends ready" >&2

if [[ "${1:-}" == compare ]]; then
  exec python3 scripts/compare-backends.py --rust "$rust" --blood "$backend"
fi

config="${PINNED_BLOOD_CONFIG:-$HOME/.config/pinned-blood/$id}"
mkdir -p "$config"
# Blood reads the price list from here. Rust downloads it itself, with the first call that needs it.
prices="$config/usage-model-rates.json"
if [[ -z "$(find "$prices" -mtime -1 2>/dev/null)" ]]; then
  curl -fsSL --max-time 20 https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json -o "$prices.new" && mv "$prices.new" "$prices" || echo "no price list: Usage shows no costs" >&2
fi
exec "$shell" --ui ui --rust "$rust" --blood "$backend" --config-dir "$config" \
  --claude-home "${CLAUDE_CONFIG_DIR:-$HOME/.claude}" \
  --antigravity-home "${PINNED_ANTIGRAVITY_HOME:-$HOME/.pinned/antigravity}" "$@"
