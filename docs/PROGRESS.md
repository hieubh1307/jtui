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
