# jtui

> **Status: WIP** — Currently at Milestone M0 (project skeleton and terminal image protocol spike).

`jtui` is a standalone Rust terminal UI client for **Jira Cloud** and **Jira Data Center / Server**.
It is designed to run in any modern terminal (iTerm2, Kitty, WezTerm, Ghostty, Alacritty,
Terminal.app, tmux, zellij) on macOS and Linux.

## Build

Requires a recent stable Rust toolchain (MSRV 1.99).

```sh
cargo build
```

## Run the image protocol demo

Render `docs/design/probe.png` using automatic terminal graphics protocol detection
(Kitty, iTerm2, Sixel, or Unicode half-block fallback):

```sh
cargo run --example image_demo
```

Press `q` or `Esc` to exit.

## Development checks

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
cargo build --release
```

## License

MIT — see [LICENSE](LICENSE).
