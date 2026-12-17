#!/usr/bin/env bash
# Drive Antigravity (agy) through the milestones in docs/tasks/, one headless session per milestone.
# After each run the driver re-checks fmt/clippy/test/build; on failure it gives agy up to 2 fix
# attempts, otherwise stops. Passing milestones are committed (one commit each).
#
#   scripts/run-milestones.sh                 # all remaining milestones
#   scripts/run-milestones.sh M3 M4           # only these
set -uo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"
LOGS="$ROOT/.agy-logs"; mkdir -p "$LOGS"
STATUS="$LOGS/STATUS"
ALL=(M0 M1 M2 M3 M4 M5 M6 P1a P1b P1c P1d P1e P1f)
if [ $# -gt 0 ]; then MS=("$@"); else MS=("${ALL[@]}"); fi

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

for m in "${MS[@]}"; do
  task="docs/tasks/$m.md"
  [ -f "$task" ] || { say "SKIP $m (no $task)"; continue; }
  if git log --format=%s | grep -q "^feat($m):"; then say "SKIP $m (already committed)"; continue; fi

  title="$(head -1 "$task" | sed 's/^# *//')"
  say "START $m — $title"
  run_agy "$LOGS/$m-run.log" "You are a senior Rust engineer working on the jtui repository at $ROOT.
Read AGENTS.md first and follow it strictly, then docs/PLAN.md, docs/PROGRESS.md (if it exists) and $task.
Implement milestone $m completely and only that milestone. Work until the Definition of Done in AGENTS.md
passes locally (cargo fmt --check, clippy -D warnings, test, build --release). Do not commit."

  ok=0
  for attempt in 1 2 3; do
    if checks > "$LOGS/$m-check$attempt.log" 2>&1; then ok=1; break; fi
    [ $attempt -eq 3 ] && break
    say "  $m checks failed (attempt $attempt) — asking agy to fix"
    run_agy "$LOGS/$m-fix$attempt.log" "You are working on the jtui repository at $ROOT (read AGENTS.md).
Milestone $m ($task) is implemented but the Definition of Done checks fail. Fix the code (not the checks)
until all of these pass: cargo fmt --all -- --check; cargo clippy --all-targets --all-features -- -D warnings;
cargo test --all; cargo build --release. Failing output (tail):
$(tail -c 12000 "$LOGS/$m-check$attempt.log")"
  done
  [ $ok -eq 1 ] || { say "STOP $m — checks still failing, see $LOGS/$m-check3.log"; exit 1; }
  privacy || { say "STOP $m — privacy grep hit (company/real refs), fix before committing"; exit 1; }

  grep -qxF '.agy-logs/' .gitignore 2>/dev/null || echo '.agy-logs/' >> .gitignore
  git add -A
  git commit -q -m "feat($m): $title" -m "Implemented by Antigravity per $task; fmt/clippy/test/build verified by scripts/run-milestones.sh." \
    -m "Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>"
  say "DONE $m — $(git rev-parse --short HEAD)"
done
say "ALL REQUESTED MILESTONES DONE"
