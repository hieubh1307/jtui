# Rules for coding agents working on jtui

Read `docs/PLAN.md` (architecture, backends, milestones) before changing anything. Your task for this run
is in `docs/tasks/<milestone>.md`. Implement ONLY that milestone; don't start the next one.

## Hard rules
- Never call a real Jira instance, never read or print `JIRA_API_TOKEN` or any credential. All tests use
  `wiremock` + handcrafted fixtures in `tests/fixtures/{cloud,dc}/` with fake data (`PROJ-123`, Alice/Bob/Minh/Lan).
- No company names, real hostnames, real ticket keys or real people in code, docs, fixtures or commits.
- Don't run `git commit`, `git push`, or change git config — the driver commits after checks pass.
- Don't delete or rewrite `docs/PLAN.md`, `docs/design/`, `docs/tasks/`, `AGENTS.md`. Append progress to `docs/PROGRESS.md`.
- Keep the app usable in any terminal; never assume a specific terminal emulator.

## Definition of done (the driver re-checks these; the run fails if any fails)
```
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
```
Also `cargo build --release` must succeed. Fix warnings, don't `#[allow]` them away without a comment why.

## Code style
- Follow the module layout in PLAN §3. Small files, one concern each. `domain/` types are backend-neutral.
- `view()` is pure: no I/O, no `.await`, no `unwrap()` on data from the network.
- Errors: `color_eyre::Result` at the edges, typed errors (`thiserror`) inside `backend/` and `doc/`.
- Serde structs tolerant to missing/extra fields (`#[serde(default)]`).
- Public items get a one-line doc comment. No commented-out code.
- Tests next to code for pure logic; integration tests in `tests/`. Snapshot tests with `insta`
  (commit the `.snap` files; run with `INSTA_UPDATE=always` once, then review).

## At the end of the run
Append to `docs/PROGRESS.md`: milestone, what was built, files touched, known gaps / TODOs, and anything
the next milestone must know. Then print a short summary.
