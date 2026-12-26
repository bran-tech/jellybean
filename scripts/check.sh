#!/usr/bin/env bash
# Runs every linter and test. Exits non-zero on the first failure.
# Agents must run this before checking off a subtask (see CLAUDE.md).
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n\033[1;34m==> %s\033[0m\n' "$*"; }

if [ "$(uname -s)" = Linux ]; then
  # Tauri's system libraries (see README "Building on Linux").
  missing=()
  for pc in webkit2gtk-4.1:libwebkit2gtk-4.1-dev openssl:libssl-dev librsvg-2.0:librsvg2-dev; do
    pkg-config --exists "${pc%%:*}" 2>/dev/null || missing+=("${pc#*:}")
  done
  command -v cc >/dev/null || missing+=(build-essential)
  if [ ${#missing[@]} -gt 0 ]; then
    printf '\033[1;31mMissing build libraries.\033[0m Install them with:\n  sudo apt install %s\n' "${missing[*]}" >&2
    exit 1
  fi
fi

if [ ! -d node_modules ]; then
  step "npm ci"
  npm ci
fi

step "cargo fmt --check"
cargo fmt --all -- --check

step "cargo clippy (deny warnings)"
cargo clippy --workspace --all-targets --locked -- -D warnings

step "cargo test"
cargo test --workspace --locked

step "eslint + prettier"
npm run --silent lint

step "vue-tsc"
npm run --silent typecheck

step "vitest"
npx vitest run

step "playwright (UI end to end, WebKit)"
npx playwright install webkit >/dev/null
npx playwright test

printf '\n\033[1;32mAll checks passed.\033[0m\n'
