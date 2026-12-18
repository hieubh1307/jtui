#!/usr/bin/env bash
# Drive Antigravity (agy) through one or more task briefs, one headless session per brief.
# After each run the driver re-checks fmt/clippy/test/build; on failure it gives agy up to 2 fix
# attempts, otherwise stops. Passing briefs are committed (one commit each).
#
#   scripts/agy-run.sh path/to/brief.md [other-brief.md ...]
set -uo pipefail

if [ $# -eq 0 ]; then
  echo "Usage: $0 <brief.md> [<brief.md>...]" >&2
  exit 2
fi

CALLER_PWD="$PWD"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

BRIEFS=()
for arg in "$@"; do
  if [ -f "$arg" ]; then
    case "$arg" in
      /*) BRIEFS+=("$arg") ;;
      *)  BRIEFS+=("$CALLER_PWD/$arg") ;;
    esac
  elif [ -f "$ROOT/$arg" ]; then
    BRIEFS+=("$ROOT/$arg")
  else
    BRIEFS+=("$arg")
  fi
done

cd "$ROOT"
LOGS="$ROOT/.agy-logs"; mkdir -p "$LOGS"
STATUS="$LOGS/STATUS"

say() { echo "$(date '+%H:%M:%S') $*" | tee -a "$STATUS"; }

checks() {
  cargo fmt --all -- --check &&
  cargo clippy --all-targets --all-features -- -D warnings &&
  cargo test --all &&
  cargo build --release
}

privacy() {   # forbidden strings (one ERE per line) live in the untracked .privacy-patterns file
  [ -s .privacy-patterns ] || return 0
  ! git grep -niE -f .privacy-patterns -- .
}

run_agy() {   # $1 = log file, $2 = prompt
  agy -p "$2" --dangerously-skip-permissions --add-dir "$ROOT" > "$1" 2>&1
}

already_committed() {
  local prefix="feat($1):"
  git log --format=%s | awk -v p="$prefix" 'index($0, p) == 1 { found=1; exit } END { exit !found }'
}

for brief in "${BRIEFS[@]}"; do
  if [ ! -f "$brief" ]; then
    say "SKIP $brief (file not found)"
    continue
  fi

  base="$(basename "$brief")"
  base="${base%.md}"
  if already_committed "$base"; then
    say "SKIP $base (already committed)"
    continue
  fi

  title="$(grep -m1 '^#' "$brief" | sed 's/^#* *//')"
  if [ -z "$title" ]; then
    title="$(head -1 "$brief" | sed 's/^#* *//')"
  fi
  if [ -z "$title" ]; then
    title="$base"
  fi

  say "START $base — $title"
  run_agy "$LOGS/$base-run.log" "You are a senior Rust engineer working on the jtui repository at $ROOT.
Read AGENTS.md and docs/ARCHITECTURE.md, then implement $brief completely.
Work until the Definition of Done in AGENTS.md passes locally (cargo fmt --all -- --check,
cargo clippy --all-targets --all-features -- -D warnings, cargo test --all, cargo build --release).
Do not commit."

  ok=0
  for attempt in 1 2 3; do
    if checks > "$LOGS/$base-check$attempt.log" 2>&1; then ok=1; break; fi
    [ "$attempt" -eq 3 ] && break
    say "  $base checks failed (attempt $attempt) — asking agy to fix"
    run_agy "$LOGS/$base-fix$attempt.log" "You are working on the jtui repository at $ROOT (read AGENTS.md and docs/ARCHITECTURE.md).
The task in $brief was implemented but the Definition of Done checks fail. Fix the code (not the checks)
until all of these pass: cargo fmt --all -- --check; cargo clippy --all-targets --all-features -- -D warnings;
cargo test --all; cargo build --release. Failing output (tail):
$(tail -c 12000 "$LOGS/$base-check$attempt.log")"
  done
  [ "$ok" -eq 1 ] || { say "STOP $base — checks still failing, see $LOGS/$base-check3.log"; exit 1; }
  privacy || { say "STOP $base — privacy grep hit (company/real refs), fix before committing"; exit 1; }

  grep -qxF '.agy-logs/' .gitignore 2>/dev/null || echo '.agy-logs/' >> .gitignore
  git add -A
  git commit -q -m "feat($base): $title" \
    -m "Implemented by Antigravity per the $base brief; fmt/clippy/test/build verified by scripts/agy-run.sh."
  say "DONE $base — $(git rev-parse --short HEAD)"
done
say "ALL REQUESTED BRIEFS DONE"
