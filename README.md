# jtui

**A fast, keyboard-first terminal client for Jira Cloud and Jira Data Center / Server, written in Rust.**

Browse, filter, read and update Jira issues without leaving your terminal. jtui renders rich descriptions
(tables, code, panels, mentions and inline images), works offline from a local cache, and keeps every action one
key or one command away.

![jtui demo: filters, status picker, issue detail, inline images, Kanban board and command palette](docs/media/demo.gif)

▶ [Watch the 45-second demo in full quality (MP4)](docs/media/demo.mp4)

## Highlights

| | |
|---|---|
| ![Issue list with saved filters and live preview](docs/media/list.png) | ![Issue detail with tables, code, panels and links](docs/media/detail.png) |
| **Saved JQL filters and live preview.** Switch with `1`–`9`, press `m` for everything assigned to you, `/` to fuzzy-filter. | **Rich issue view.** Tables, code blocks, panels, mentions, links and inline images, with linked issues and subtasks one `Enter` away. |
| ![Status filter picker](docs/media/status.png) | ![Kanban board](docs/media/board.png) |
| **Filter by status.** `s` picks one or more statuses and applies them on the server, on top of the active filter. | **Kanban / Scrum boards.** Board columns, WIP limits and sprint time; `H` / `L` move cards through the workflow. |
| ![Command palette](docs/media/palette.png) | ![Light theme](docs/media/light.png) |
| **Command palette.** `Cmd+P` / `Ctrl+P` reaches every action, plus `open PROJ-123` from anywhere. | **Dark and light themes.** Tuned for contrast, with automatic fallback for 256- and 16-colour terminals. |

## Features

- **Jira Cloud and Data Center / Server**, detected automatically: REST v3 + ADF on Cloud, REST v2 + wiki markup on
  Data Center. API tokens or personal access tokens, read from an environment variable or a command — never stored.
- **Edit without losing content**: transitions, fields, assignee, priority and labels; descriptions and comments in a
  Markdown editor that keeps tables, images and panels intact, or in your `$EDITOR`.
- **Create issues and sub-tasks** from forms driven by your Jira configuration, with reusable templates.
- **Comments** with `@mentions`, image paste from the clipboard and a live preview.
- **Images in the terminal** via Kitty, iTerm2 or Sixel graphics, with a portable fallback everywhere else.
- **Offline-first**: a local cache shows your issues instantly, and changes since your last visit are highlighted.
- **Comfortable everywhere**: resizable panels, a real cursor in every input, configurable keys and a help screen
  generated from your keymap.

## Install

Prebuilt binaries for macOS (Apple Silicon and Intel), Linux (x86_64 and arm64) and Windows (x86_64) are on
[GitHub Releases](https://github.com/hieubh1307/jtui/releases).

**macOS / Linux**

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/hieubh1307/jtui/releases/latest/download/jtui-installer.sh | sh
```

**Windows** (PowerShell; best in Windows Terminal)

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/hieubh1307/jtui/releases/latest/download/jtui-installer.ps1 | iex"
```

**From source** (Rust 1.99 or newer)

```sh
cargo install --git https://github.com/hieubh1307/jtui --locked
```

A Homebrew tap (`brew install hieubh1307/tap/jtui`) is planned for a later release. Maintainers: see
[docs/RELEASING.md](docs/RELEASING.md) for cutting a release and enabling the tap.

## Quick start

```sh
export JIRA_API_TOKEN=...   # an Atlassian API token, or a Data Center personal access token
jtui
```

On first run jtui asks for your Jira URL, email and default project, then writes `~/.config/jtui/config.toml`.
Your token is never written to disk.

| Key | Action | Key | Action |
|---|---|---|---|
| `j` / `k` | Move | `Enter` / `Esc` | Open / go back |
| `1`–`9` | Saved filters | `m` | All my issues |
| `/` | Fuzzy filter | `s` | Filter by status |
| `J` | Edit JQL | `B` | Board |
| `t` | Transition | `e` | Edit a field |
| `c` | Comment | `f` | Open a link |
| `<` `>` `z` | Resize / hide panels | `Cmd+P` / `Ctrl+P` | Command palette |
| `P` | Switch / add profile | `?` | Help |
| `q` | Quit | | |

The full list of keys, configuration options, terminal support and troubleshooting tips is in
[docs/USAGE.md](docs/USAGE.md).

## Development

All tests run offline against a mocked Jira and anonymised fixtures; no real Jira instance or credentials are used.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all
cargo build --release
```

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design and module map, and [CHANGELOG.md](CHANGELOG.md)
for release notes.

## License

MIT — see [LICENSE](LICENSE).
