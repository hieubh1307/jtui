# jtui — Jira TUI (Rust) — Technical plan

> UI direction: **Concept B (focus / stacked pages)** + responsive preview pane (from concept A) when
> width ≥ 160 cols; **Kanban board** (concept C) as a secondary view. Mockups: `docs/design/`.
> Supports **Jira Cloud** and **Jira Data Center / Server**.

Standalone terminal app — must run in any modern terminal (iTerm2, Kitty, WezTerm, Ghostty,
Alacritty, Terminal.app, inside tmux/zellij), on macOS and Linux (Windows: best effort).

---

## 1. Stack

| Concern | Crate | Notes |
|---|---|---|
| TUI | `ratatui` + `crossterm` | |
| Async | `tokio` (rt-multi-thread, macros, sync, time) | API calls off the UI thread |
| HTTP | `reqwest` (rustls-tls, json, gzip) | redirects followed (attachments) |
| Serde | `serde`, `serde_json` | tolerant structs (`#[serde(default)]`, no `deny_unknown_fields`) |
| Images | `ratatui-image` + `image` | Kitty / iTerm2 / Sixel / half-blocks |
| Fuzzy | `nucleo-matcher` | local `/` filter |
| Text input | `tui-textarea` | composer, JQL, form fields |
| Markdown | `pulldown-cmark` | composer markdown → ADF (Cloud) / wiki markup (DC) |
| Config | `toml`, `directories` | |
| Errors / logs | `color-eyre`, `tracing`, `tracing-appender` | log file only; secrets redacted |
| Cache (P1) | `rusqlite` (bundled) | |
| Width | `unicode-width`, `unicode-segmentation` | Vietnamese diacritics, CJK, emoji |
| Tests | `insta`, `wiremock`, `pretty_assertions` | |

Pin versions in `Cargo.toml`; MSRV = current stable at project start. `cargo fmt`, `cargo clippy -- -D warnings` clean.

## 2. Architecture — Elm-style (TEA)

```
 crossterm EventStream ──Event──▶ update(&mut State, Msg) ──Action──▶ tokio task (API / IO)
        ▲                               │      ▲                           │
        │                               │      └──── mpsc Msg::Loaded ─────┘
        └─────── view(&State) ◀─────────┘   (pure render, no I/O)
```

- **State**: `App { screens: Vec<Screen>, overlay: Option<Overlay>, toasts, cache, config, backend }`.
- **Screen stack** (breadcrumb = stack): `List`, `Detail { key, tab }`, `ImageViewer`, `Board` (P1).
  `Enter` push, `Esc` pop, `q` quit from root.
- **Overlay**: `Palette`, `Transition(Form)`, `EditField(Form)`, `Help`, `Confirm`, `MentionPopup`.
- **Responsive**: List renders `list | preview` when `width >= preview_min_width` (default 160).
- **Keymap**: single table `(Context, KeyEvent) -> Action`; defaults + `config.toml` overrides;
  footer hints and `?` help are generated from it.
- **Palette** (`:` / `Ctrl+P`): same `Action`s as keys — `open KEY`, `move <status>`, `assign me|<user>`,
  `jql <query>`, `filter <name>`, `browser`, `copy key|url`, `board`, `refresh`, `quit`.
- Terminal restore on panic (panic hook) and on SIGINT/SIGTERM.

## 3. Module layout

```
src/
├─ main.rs           # CLI args (clap): --config, --profile, --log-level; init/restore terminal
├─ app/              # State, Msg, Action, update(), screens, overlays, keymap dispatch
├─ ui/               # list, preview, detail/{overview,comments,attachments,links}, image_viewer,
│                    #   board, palette, form, help, footer, theme, layout
├─ domain/           # backend-neutral model: Issue, User, Comment, Attachment, Transition,
│                    #   FieldMeta, Doc (rich text tree), SearchPage
├─ backend/
│  ├─ mod.rs         # trait JiraBackend + detect()
│  ├─ cloud.rs       # REST v3 + ADF
│  ├─ dc.rs          # REST v2 + wiki markup
│  ├─ agile.rs       # /rest/agile/1.0 (same on both)
│  └─ http.rs        # client, auth, retry/backoff on 429/503, concurrency semaphore
├─ doc/
│  ├─ adf.rs         # ADF JSON  -> Doc
│  ├─ wiki.rs        # Jira wiki markup -> Doc
│  ├─ render.rs      # Doc -> Vec<Block> (ratatui Text / Image / Table / Rule) at a given width
│  └─ compose.rs     # markdown -> ADF (Cloud) | markdown -> wiki markup (DC)
├─ media/            # download, disk cache (LRU), decode/resize in spawn_blocking, protocol picker
├─ cache/            # (P1) SQLite
└─ config.rs
```

## 4. Backends — Cloud vs Data Center

`trait JiraBackend: Send + Sync` (async-trait or native async fn in trait) with:
`myself, search(jql, fields, page), issue(key), comments(key, page), add_comment(key, Composed),
transitions(key), transition(key, id, fields, comment), edit_meta(key), edit(key, fields),
create_meta(project, issuetype), create(fields), attachment_bytes(&Attachment), upload(key, file),
assignable_users(key, query), server_info()`.

| Concern | Cloud | Data Center / Server |
|---|---|---|
| Detect | `GET /rest/api/2/serverInfo` → `deploymentType == "Cloud"` | anything else |
| Auth | Basic `email:token` | Bearer PAT (`Authorization: Bearer <pat>`); fallback Basic `user:password` |
| API | `/rest/api/3` | `/rest/api/2` |
| Rich text | ADF JSON | wiki markup string (`h1.`, `*bold*`, `{code}`, `||th||`, `!image.png|thumbnail!`, `[~username]`) |
| Search | `GET/POST /rest/api/3/search/jql` — `nextPageToken` / `isLast` (old `/search` deprecated) | `POST /rest/api/2/search` — `startAt` / `maxResults` / `total` |
| User id | `accountId` | `name` (username) / `key` |
| Mentions | ADF `mention { id: accountId }` | wiki `[~username]` |
| User search | `/rest/api/3/user/assignable/search?issueKey=&query=` | `/rest/api/2/user/assignable/search?issueKey=&username=` |
| Attachments | use attachment JSON `content` URL (follow redirects) | same (`/secure/attachment/{id}/{name}`) |
| Transitions | `GET .../transitions?expand=transitions.fields` (same shape on both) | same |
| Agile | `/rest/agile/1.0/board`, `/board/{id}/configuration`, `/board/{id}/sprint`, `/sprint/{id}/issue` | same |

`SearchPage` abstracts both pagination styles (`next: Option<PageCursor>`).

**Images inside rich text** (verified on a real Cloud issue): ADF `media.attrs.id` is a Media-Services
UUID, **not** the attachment id → map by `attrs.alt == attachment.filename` (fallback: appearance order).
DC wiki `!name.png|...!` → map by filename too. One `AttachmentIndex { by_filename }` for both.

Rate limits: honour `429` + `Retry-After`, exponential backoff with jitter, max 4 concurrent requests;
debounce JQL search (300 ms).

## 5. Doc model & renderer (core)

`Doc = Vec<BlockNode>`; `BlockNode = Paragraph(Vec<Inline>) | Heading(level, ..) | List{ordered, items}
| Code{lang, text} | Quote | Panel{kind} | Table{rows} | Rule | Image{filename, w, h} | Unsupported(name, text)`;
`Inline = Text{text, marks} | Mention{display} | Link{text, url} | Emoji | Status{text, color} | Date | HardBreak`.

- ADF and wiki parsers both produce `Doc`; one renderer → ratatui.
- Unknown node/macro → children text + dim `[unsupported: x]`; never panic (fuzz-ish tests with random JSON).
- Detail view = scrollable list of rendered Blocks; images are fixed-height rows, rendered lazily when visible.

Composer (comment / text fields): user writes markdown (inline `tui-textarea` or `$EDITOR`);
`@` opens mention popup → inserts `@[Display Name](id)` token → compose to ADF mention / `[~username]`.

## 6. Images

- `Picker::from_query_stdio()` at startup (before entering alt screen) → protocol + cell size; fallback half-blocks.
- Config `image_protocol = "auto" | "kitty" | "iterm2" | "sixel" | "halfblocks" | "off"`.
- tmux: detect `$TMUX`; if images fall back, one-time toast: "set -g allow-passthrough on".
- Disk cache: platform cache dir `jtui/attachments/{site-hash}/{id}`; LRU cap (default 500 MB).
- Viewer: fit, `+`/`-` zoom, `h`/`l` prev/next, `o` open with OS app, `s` save to Downloads.
- Non-image attachments: list with size/type; `o` open, `s` save.

## 7. Config — `~/.config/jtui/config.toml` (XDG on Linux, also honoured on macOS)

```toml
default_profile = "work"

[profiles.work]
base_url = "https://your-site.atlassian.net"   # or https://jira.company.internal
email = "you@example.com"                       # Cloud only
auth = "auto"                                   # auto | basic | bearer
token_env = "JIRA_API_TOKEN"                    # env var holding API token / PAT
# token_command = "security find-generic-password -s jtui -w"
default_project = "PROJ"
deployment = "auto"                             # auto | cloud | datacenter

[[profiles.work.filters]]
name = "My issues"
jql = "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"

[ui]
image_protocol = "auto"
preview_min_width = 160
theme = "dark"

[keys]
"ctrl+p" = "palette"
```
First run without config → interactive setup prompt (base URL, email, token env name) writes the file.
The app never stores or prints the token; logs redact `Authorization`.

## 8. Milestones (all in scope)

| # | Scope | Acceptance |
|---|---|---|
| M0 | Cargo workspace skeleton, CI-ready (`fmt`, `clippy -D warnings`, `test`), `examples/image_demo.rs` rendering `docs/design/probe.png` via ratatui-image with protocol auto-detect | `cargo run --example image_demo` shows the image or half-blocks |
| M1 | config + profiles + first-run setup, http client/auth, backend detect, Cloud+DC `search`, TEA loop, List screen (saved filters, JQL input, pagination, `/` fuzzy, status badges), panic-safe restore | browse issues on both backends (wiremock tests) |
| M2 | Detail screen: header fields, Doc model, ADF + wiki parsers, renderer (text/table/code/panel), tabs Overview/Comments/Attachments/Links, jump to links/subtasks (stack), open browser, copy key/URL | snapshot tests for ADF + wiki fixtures at 60/100/140 cols |
| M3 | Images: AttachmentIndex, lazy inline images in description/comments, attachments tab thumbnails, image viewer, disk cache | image rows render; cache hit on reopen |
| M4 | Transitions: list, dynamic required-field form (select, multi-select, text, user picker, version, components), optional comment | wiremock test: transition requiring Components + Fix version |
| M5 | Comment composer: inline + `$EDITOR`, markdown → ADF / wiki, mention autocomplete | compose snapshots for both backends |
| M6 | Palette, help overlay from keymap, responsive preview split, themes, keymap overrides | MVP complete; README with screenshots/asciinema-free text demo |
| P1a | Edit fields (editmeta-driven form), assign, labels, priority | |
| P1b | Create issue / sub-task (createmeta-driven), templates | |
| P1c | Attachments upload + paste image from clipboard (`arboard`) into composer | |
| P1d | Kanban board (agile API): columns from board config, `H`/`L` move = transition, swimlane-free MVP | |
| P1e | SQLite cache (offline-first list/detail, background refresh), "changed since last seen" highlights | |
| P1f | Packaging: `cargo install`, release binaries via cargo-dist, Homebrew tap | |

## 9. Testing rules

- No test or example may call a real Jira instance or read real tokens. Use `wiremock` + handcrafted,
  anonymised fixtures under `tests/fixtures/{cloud,dc}/` (fake keys `PROJ-123`, names Alice/Bob/Minh/Lan).
- Snapshot tests (`insta`) for Doc parsing + rendering and for each screen via `TestBackend`.
- Manual matrix per release: iTerm2, Kitty/Ghostty, WezTerm, Terminal.app (half-blocks), tmux.
- DC manual testing: Atlassian `atlassian/jira-software` Docker image with a trial licence (optional).
