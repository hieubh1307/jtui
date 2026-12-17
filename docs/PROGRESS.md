# jtui Progress Log

## M0 — Skeleton + image spike

### What was built
- Initialized the `jtui` binary + library crate (`edition = "2024"`, `rust-version = "1.99"`) with pinned M0–M1 dependencies in `Cargo.toml` and `Cargo.lock`.
- Disabled `ratatui-image`'s default `chafa-dyn` feature (`default-features = false, features = ["crossterm", "image-defaults"]`) so builds do not require system `libchafa` / `pkg-config`.
- Created the full module layout from `docs/PLAN.md` §3 (`app`, `backend/{mod,cloud,dc,agile,http}`, `cache`, `config`, `doc/{mod,adf,wiki,render,compose}`, `domain`, `media`, `ui/{mod,list,preview,detail/{mod,overview,comments,attachments,links},image_viewer,board,palette,form,help,footer,theme,layout}`) plus `src/lib.rs` and `src/main.rs` (`clap` CLI flags `--config`, `--profile`, `--log-level`).
- Implemented `examples/image_demo.rs`: loads `docs/design/probe.png`, runs `Picker::from_query_stdio()` before entering the alternate screen with fallback to `Picker::halfblocks()` on query failure or non-TTY stdio, renders the image in a `ratatui` frame with a caption showing detected protocol and font size, exits on `q`/`Esc`/`Ctrl+C`, and always restores the terminal via an RAII guard and panic hook.
- Added `README.md`, `LICENSE` (MIT), and updated `.gitignore` with `target/`, `*.log`, `.env`.

### Files touched
- `Cargo.toml`, `Cargo.lock`
- `src/lib.rs`, `src/main.rs`, `src/config.rs`
- `src/app/mod.rs`, `src/domain/mod.rs`, `src/media/mod.rs`, `src/cache/mod.rs`
- `src/backend/{mod,agile,cloud,dc,http}.rs`
- `src/doc/{mod,adf,compose,render,wiki}.rs`
- `src/ui/{mod,board,footer,form,help,image_viewer,layout,list,palette,preview,theme}.rs`
- `src/ui/detail/{mod,attachments,comments,links,overview}.rs`
- `examples/image_demo.rs`
- `README.md`, `LICENSE`, `.gitignore`, `docs/PROGRESS.md`

### Known gaps / TODOs
- All modules beyond CLI argument parsing and the `image_demo` example are M0 stubs marked with `// TODO(Mx)` comments.
- No Jira HTTP calls, config parsing, or interactive TUI screens yet (scheduled for M1+).

### Notes for M1
- `src/lib.rs` re-exports all top-level modules so integration tests in `tests/` can import `jtui::config`, `jtui::backend`, `jtui::domain`, `jtui::app`, and `jtui::ui` directly.
- `reqwest` is on `0.13.5` (where TLS feature is `rustls`, already enabled along with `json`, `gzip`, `query`, `http2`, `charset`, `system-proxy`).
- `ratatui` is `0.30.2` aligned with `crossterm` `0.29.0` (via `crossterm_0_29` feature) and `ratatui-image` `12.0.0`.
- `BackendError` in `src/backend/mod.rs` already includes `BackendError::NotYet(&'static str)` ready to extend for M1.

## M1 — Config, backends, list screen

### What was built
- **Domain model (`src/domain/mod.rs`)**: backend-neutral `Issue`, `User`, `Comment`, `Attachment`, `Transition`, `FieldMeta`, `ComposedBody`, `Doc` (stub for M2), `ServerInfo`, `DeploymentType`, `StatusCategory` (mapping To Do / In Progress / Review-Staging / Done), `PageCursor` (`Token` + `Offset`), `SearchPage`, `CommentPage`, and pure Jira ISO-8601 timestamp + relative age formatting (`parse_jira_timestamp_unix`, `format_relative_time`).
- **Config & first-run setup (`src/config.rs`)**: TOML schema per `docs/PLAN.md` §7 (`default_profile`, `profiles.*`, `auth = auto|basic|bearer`, `deployment = auto|cloud|datacenter`, `token_env`, `token_command`, `filters`, `[ui]`, `[keys]`), `SecretString` wrapper with `<redacted>` Debug output, XDG `~/.config/jtui/config.toml` resolution, platform state/cache log directory helper, and plain-stdin interactive first-run setup wizard (`run_first_run_setup`).
- **HTTP client & backends (`src/backend/{http,mod,cloud,dc}.rs`)**:
  - `HttpClient`: rustls TLS, gzip, redirects, Basic (`email:token` / `user:pass`) & Bearer PAT auth, `Authorization`/`Cookie` header redaction in tracing logs, retry/backoff on HTTP 429 & 503 honouring `Retry-After` with bounded jitter, and `Semaphore(4)` concurrency cap.
  - Full `trait JiraBackend` signature from `docs/PLAN.md` §4 (M2+ methods return `Err(BackendError::NotYet(...))` without `unimplemented!()`), plus `detect()` via `GET /rest/api/2/serverInfo` and `connect_profile()`.
  - `CloudBackend`: `GET /rest/api/3/myself`, `POST /rest/api/3/search/jql` with `nextPageToken` / `isLast` pagination.
  - `DcBackend`: `GET /rest/api/2/myself`, `POST /rest/api/2/search` with `startAt` / `maxResults` / `total` pagination.
- **TEA app loop & keymap (`src/app/{mod,keymap,runtime}.rs`)**:
  - Pure `update(&mut App, Msg) -> Vec<Effect>` with screen stack (`Screen::List`, placeholder `Screen::Detail { key }`), `ListInputMode` (`Normal`, `FuzzyFilter`, `JqlEdit`), `nucleo-matcher` local fuzzy filtering (with Unicode/diacritic normalization), scroll-to-end pagination trigger, and monotonic `search_seq` stale-response guard.
  - Central `(KeyContext, KeyChord) -> Action` `Keymap` table with `[keys]` config override parsing and dynamic footer hint generation (`hints_for`).
  - Tokio `mpsc` async runtime with `crossterm::event::EventStream`, panic hook + RAII terminal restore, `Ctrl+C` / Unix `SIGTERM` clean shutdown, and file-only daily rolling `tracing` logs in the platform state/cache dir.
- **List UI (`src/ui/{mod,list,footer,theme,layout}.rs`)**:
  - Pure `ui::view(frame, &app)` matching `docs/design/mockup-B.txt` screen B1: breadcrumb header, numbered saved filter pills with counts, JQL bar (`J` inline edit with tail-preserving cursor), `/` quick fuzzy filter box, responsive issue table (`KEY`, `TYPE`, `STATUS` badges: To Do gray / In Progress blue / Review-Staging yellow / Done green, `PRI`, Unicode-safe truncated `SUMMARY`, `ASSIGNEE` & `MEDIA` on wider terminals, `UPDATED`), selected-row metadata bar, and keymap-driven footer hints.
- **CLI entry point (`src/main.rs`)**: loads config or runs first-run setup, initializes file logging, resolves profile and token, connects backend, and starts the TEA loop.
- **Fixtures & tests**: anonymised Cloud & DC fixtures under `tests/fixtures/{cloud,dc}/`, wiremock tests in `tests/backend_wiremock.rs` (auto-detect, Cloud token pagination, DC offset pagination, DC Basic auth fallback, 429 `Retry-After` + 503 retry, rate-limit exhaustion), and `TestBackend` `insta` snapshots in `tests/list_snapshot.rs`.

### Files touched
- `src/domain/mod.rs`
- `src/config.rs`
- `src/backend/{mod,http,cloud,dc}.rs`
- `src/app/{mod,keymap,runtime}.rs`
- `src/ui/{mod,list,footer,theme,layout}.rs`
- `src/main.rs`
- `tests/fixtures/cloud/{server_info,myself,search_page1,search_page2}.json`
- `tests/fixtures/dc/{server_info,myself,search_page1,search_page2}.json`
- `tests/backend_wiremock.rs`
- `tests/list_snapshot.rs`
- `tests/snapshots/list_snapshot__*.snap`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Pressing `Enter` on an issue pushes `Screen::Detail { key }` which currently renders a lightweight M1 placeholder; full Detail view, ADF/wiki parsing, comments/attachments/links tabs, and browser/clipboard actions are scheduled for M2.
- `:` / `Ctrl+P` (palette) and `?` (help) show informational footer toasts; full overlays arrive in M6.
- JQL search is executed on `Enter` in the `J` edit bar (no background debounce needed for explicit submit; live debounced search can be added if needed).

### Notes for M2
- `trait JiraBackend` already defines the full method signatures (`issue`, `comments`, etc.); `CloudBackend` and `DcBackend` only need to implement them and replace the default `BackendError::NotYet` stubs.
- `domain::Doc` and `domain::BlockNode` in `src/domain/mod.rs` are minimal placeholders ready to be expanded with the full rich-text AST from `docs/PLAN.md` §5.
- `Screen::Detail { key }` is already wired into the screen stack (`Enter` push, `Esc` pop) and `ui::view()`.
- `tests/fixtures/{cloud,dc}/` already exists for adding M2 ADF and wiki detail fixtures.
