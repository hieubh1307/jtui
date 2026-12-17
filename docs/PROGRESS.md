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


## M2 — Detail screen + Doc model

### What was built
- **Rich-text domain AST (`src/domain/doc.rs`, `src/domain/mod.rs`)**: backend-neutral `Doc`, `BlockNode` (`Paragraph`, `Heading`, `List`, `Code`, `Quote`, `Panel`, `Table`, `Rule`, `Image`, `Unsupported`), `Inline` (`Text` with `TextMarks`, `Mention`, `Link`, `Emoji`, `Status`, `Date`, `HardBreak`), `ListItem` (with optional task checkbox), `PanelKind`, `TableRow`/`TableCell`, plus `Issue::parent: Option<IssueStub>` and `format_bytes`.
- **ADF & Jira wiki markup parsers (`src/doc/{adf,wiki}.rs`)**:
  - `doc::adf::parse_adf`: converts all PLAN §5 ADF nodes + marks (`strong`, `em`, `code`, `strike`, `underline`, `subsup`, `textColor`, `link`), `taskList`/`expand`/`inlineCard`, `mediaSingle`/`mediaGroup`/`media` (preferring `attrs.alt` / `__fileName` over Media-Services UUID), epoch-ms date formatting, recursion depth guard (`MAX_DEPTH = 64`), and graceful `BlockNode::Unsupported` fallback that never panics on arbitrary/malformed JSON.
  - `doc::wiki::parse_wiki`: converts Jira DC/Server wiki markup (`h1.`–`h6.`, `*bold*`, `_italic_`, `{{mono}}`, `-strike-`, `+underline+`, `^sup^`/`~sub~`, `{color:...}`, nested `*`/`#`/`-` lists, `{code}`/`{noformat}`, `{quote}`/`bq.`, `{panel}`/`{info}`/`{note}`/`{warning}`/`{tip}`, bracket-aware `||`/`|` tables, `[label|url]`/`[url]`/bare URLs, `[~user]`, `!img.png|...!`, `----`, and unknown macros).
- **Width-aware Doc renderer (`src/doc/render.rs`)**: `render_doc(doc, width, theme) -> Vec<RenderedBlock>` (`Text`, `Image` with `[image: name WxH]` placeholder, `Table`, `Rule`) plus `flatten_blocks` and `render_doc_plain`; grapheme-cluster & `unicode-width` aware wrapping preserving inline styles across line breaks (Vietnamese diacritics, CJK, emoji) and proportional column-fitting/wrapping tables.
- **Backends (`src/backend/{mod,cloud,dc}.rs`)**: implemented `issue(key)` (requesting `DEFAULT_DETAIL_FIELDS`: summary, description, issuetype, status, priority, assignee, reporter, updated, created, labels, components, parent, subtasks, issuelinks, comment, attachment) and paginated `comments(key, page)` on both `CloudBackend` (`/rest/api/3/issue/{key}`, ADF) and `DcBackend` (`/rest/api/2/issue/{key}`, wiki markup).
- **Detail TEA state, keymap & effects (`src/app/{detail,mod,keymap,runtime}.rs`)**:
  - `DetailState` + `DetailTab` (`Overview`, `Comments`, `Attachments`, `Links`) boxed in `Screen::Detail(Box<DetailState>)`, in-memory `App::issue_cache` for preview & revisits, and stacked detail breadcrumbs.
  - Keybindings & footer hints for `KeyContext::Detail`: `1`–`4` / `Tab` / `Shift+Tab` / `[` / `]` tabs, `j`/`k`/`Ctrl+d`/`Ctrl+u`/`g`/`G` scroll & selection, `Enter` on Links tab pushes target issue onto screen stack, `o` open in OS browser, `y` copy key & `Y` copy URL via `arboard`, `r` refresh, `Esc` pop.
- **Detail UI & responsive List preview (`src/ui/detail/{mod,overview,comments,attachments,links}.rs`, `src/ui/{preview,list,mod,footer}.rs`)**:
  - Full screen B2 layout: stacked breadcrumb, tab strip with counts, rounded metadata header card, two-column Overview (`Description & Activity` + `Attachments`/`Subtasks & Linked Issues` sidebar when width ≥ 115, single-column when narrow), full Comments timeline, selectable Attachments table, and selectable Links & Subtasks table.
  - Responsive List preview pane when width ≥ `config.ui.preview_min_width` (default 160), reusing `ui::detail::overview::build_overview_lines` and background-fetching full details on selection change.
- **Fixtures & tests**: anonymised Cloud ADF & DC wiki detail/comment fixtures under `tests/fixtures/{cloud,dc}/`, wiremock tests for `issue()` and paginated `comments()` in `tests/backend_wiremock.rs`, `insta` snapshots of ADF & wiki fixtures at 60/100/140 cols plus 400-case random/garbage ADF JSON non-panic test in `tests/doc_snapshot.rs`, and `TestBackend` `insta` snapshots + TEA navigation tests in `tests/detail_snapshot.rs`.

### Files touched
- `Cargo.toml`, `Cargo.lock`
- `src/domain/{doc,mod}.rs`
- `src/doc/{mod,adf,wiki,render}.rs`
- `src/backend/{mod,cloud,dc}.rs`
- `src/app/{detail,mod,keymap,runtime}.rs`
- `src/ui/{mod,footer,list,preview}.rs`
- `src/ui/detail/{mod,overview,comments,attachments,links}.rs`
- `tests/fixtures/cloud/{issue_detail,comments_page1,comments_page2}.json`
- `tests/fixtures/dc/{issue_detail,comments_page1,comments_page2}.json`
- `tests/backend_wiremock.rs`, `tests/doc_snapshot.rs`, `tests/detail_snapshot.rs`
- `tests/snapshots/doc_snapshot__*.snap`, `tests/snapshots/detail_snapshot__*.snap`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Image blocks in Overview/Comments render bordered `[image: name WxH]` placeholders and Attachments lists metadata only; real inline protocol rendering (`ratatui-image`), `AttachmentIndex`, disk cache, and full-screen Image Viewer arrive in M3.
- Pressing `G` (jump to bottom) uses a `usize::MAX` sentinel clamped cleanly in `view()`, and stepping back up with `k` jumps to top until viewport-aware scroll tracking or M3 block-based virtual scrolling refines it.
- Comment composer (`c`) and workflow transitions (`t`) arrive in M4/M5; palette (`:`/`Ctrl+P`) and help overlay (`?`) arrive in M6.

### Notes for M3
- `doc::render::RenderedBlock::Image` already carries `filename`, `alt`, `width`, `height`, `height_rows`, and `placeholder` so M3 can swap in lazy `ratatui-image` rendering via `AttachmentIndex { by_filename }` without changing the `Doc` AST or parsers.
- `Attachment` on `Issue` already contains `id`, `filename`, `mime_type`, `size_bytes`, `content_url`, `author`, `created`, and `Attachment::is_image()`.
- `JiraBackend::attachment_bytes(&self, attachment: &Attachment)` is already declared on the trait and ready to implement in `CloudBackend` / `DcBackend`.


## M3 — Images

### What was built
- **Backend attachment downloads (`src/backend/{http,cloud,dc}.rs`, `src/config.rs`)**:
  - Updated `HttpClient::get_bytes` to send `Accept: */*` while following redirects (`Policy::limited(10)`) and honouring retry/backoff + concurrency caps.
  - Implemented `JiraBackend::attachment_bytes(&self, attachment)` on both `CloudBackend` and `DcBackend`.
  - Added `UiConfig::image_cache_max_mb` (default `500` MB) to `src/config.rs`.
- **Media pipeline (`src/media/{mod,index,cache,protocol}.rs`)**:
  - `AttachmentIndex`: resolves rich-text image references from both Cloud ADF (`media.attrs.alt` / `__fileName`) and Data Center wiki markup (`!name.png|...!`) via exact filename, case-insensitive filename, URL/path basename, attachment ID, and image appearance-order fallback for Media-Services UUIDs.
  - `DiskCache`: LRU disk cache at `<platform cache dir>/jtui/attachments/{site-hash}/{id}` (deterministic 16-hex FNV-1a site hash, sanitized attachment IDs, atomic temp-file writes, mtime touch on read, oldest-mtime LRU eviction under the byte cap).
  - `protocol`: `ImageProtocolConfig` (`auto`, `kitty`, `iterm2`, `sixel`, `halfblocks`, `off`), `Picker::from_query_stdio()` probed before entering the alternate screen in `run_tui`, explicit protocol overrides, headless-safe initialization for tests, and one-time tmux passthrough hint toast (`set -g allow-passthrough on`) on auto halfblocks fallback.
  - Off-thread decode & encode (`decode_image_bytes`, `encode_inline_sliced` via `ratatui_image::sliced::SlicedProtocol`, `encode_thumbnail`, `encode_viewer` supporting `Fit` and center-cropped `%` zoom), plus `save_bytes_to_downloads` (with filename sanitization & collision deduplication) and `open_path_with_os`.
- **TEA lazy media state & Image Viewer (`src/app/{media_state,image_viewer,keymap,mod,runtime}.rs`)**:
  - Added `MediaState`, `ImageViewerState` + `ZoomMode` (`Fit`, `50%`–`400%`), `Screen::ImageViewer`, `KeyContext::ImageViewer`, and `plan_visible_media_effects` so inline images in Overview/Comments only trigger downloads & protocol encoding when scrolled into view (with `LAZY_LOOKAHEAD_ROWS` prefetch) and stay 100% pure in `view(&App)`.
  - Wired `LoadAttachmentImage`, `EncodeImage`, `OpenAttachmentFile`, and `SaveAttachmentToDownloads` in `src/app/runtime.rs` using `tokio::task::spawn_blocking` and disk-cache hits before hitting the network.
- **UI rendering (`src/ui/detail/{inline_media,overview,comments,attachments,mod}.rs`, `src/ui/{image_viewer,footer,mod}.rs`)**:
  - Fixed-height inline image boxes in Overview and Comments with loading/decoding/error/protocol-off placeholders and `SlicedImage` overlays that clip smoothly during vertical scrolling across Kitty, iTerm2, Sixel, and Halfblocks.
  - Attachments tab displays `#`, filename, type, size, author, uploaded date, and a side Thumbnail / File Info pane when terminal space allows (`Enter`/`i` viewer, `o` open with OS app, `s` save to Downloads).
  - Full-screen `ui/image_viewer.rs` matching `docs/design/mockup-B.txt` screen B5 (`h`/`l` or `←`/`→` prev/next, `+`/`-` zoom, `z`/`f`/`0` toggle fit, `o` open with OS app, `s` save to Downloads, `Esc`/`q` back, gallery strip, protocol indicator, `[PAGE: IMAGE x/y]` footer badge).
- **Tests & snapshots**:
  - Wiremock multi-hop redirect attachment download tests for Cloud and Data Center in `tests/backend_wiremock.rs`.
  - Unit tests in `src/media/{index,cache,protocol,mod}.rs` and `src/app/image_viewer.rs`.
  - Integration & `TestBackend` snapshot tests in `tests/media_images.rs` covering Cloud ADF + DC wiki `AttachmentIndex` resolution, disk cache reopen hits & LRU eviction, lazy inline image loading on scroll, loading/error states, Attachments thumbnail preview, Image Viewer navigation/zoom/open/save, and one-time tmux passthrough toast.

### Files touched
- `src/config.rs`
- `src/backend/{http,cloud,dc}.rs`
- `src/media/{mod,index,cache,protocol}.rs`
- `src/app/{mod,keymap,runtime,media_state,image_viewer}.rs`
- `src/ui/{mod,footer,image_viewer}.rs`
- `src/ui/detail/{mod,inline_media,overview,comments,attachments}.rs`
- `tests/backend_wiremock.rs`, `tests/media_images.rs`
- `tests/snapshots/detail_snapshot__*.snap`, `tests/snapshots/media_images__*.snap`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Image Viewer zoom currently centers the magnified crop; interactive pan (`hjkl` when zoomed) is optional polish beyond M3 scope.
- Workflow transitions (`t`) and dynamic required-field forms arrive in M4; comment composer (`c`) arrives in M5; command palette & help overlay arrive in M6.

### Notes for M4
- `Screen` currently holds `List`, `Detail(Box<DetailState>)`, and `ImageViewer(Box<ImageViewerState>)`; M4 can introduce `App::overlay: Option<Overlay>` (per PLAN §2) for the `Transition(Form)` modal without disturbing the screen stack or `MediaState`.
- `trait JiraBackend` already declares `transitions(&self, key)` and `transition(&self, key, transition_id, fields, comment)` ready for Cloud & DC implementation in M4.


## M4 — Transitions with required fields

### What was built
- **Domain & structured Jira validation errors (`src/domain/mod.rs`, `src/backend/{mod,http}.rs`)**:
  - Extended `FieldMeta` (`schema_items`, `schema_system`, `schema_custom`, `operations`, `has_default_value`, `default_value`) and `Transition` (`has_screen`), plus `ComposedBody::from_plain_text` and `plain_text_to_adf` helpers for backend-aware optional transition comments.
  - Added `HttpClient::send_empty` for HTTP 204 No Content endpoints and `BackendError::JiraValidation { status, error_messages, field_errors, summary }` parsing Jira's `errorMessages` and per-field `errors` JSON responses on 4xx rejections.
- **Cloud & Data Center transition & user-search endpoints (`src/backend/{mod,cloud,dc}.rs`)**:
  - Implemented `transitions(key)` (`GET /rest/api/{3|2}/issue/{key}/transitions?expand=transitions.fields`) sorting required fields first with deterministic key ordering.
  - Implemented `transition(key, id, fields, comment)` (`POST /rest/api/{3|2}/issue/{key}/transitions`) sending `fields` only when non-empty and optional `update.comment[0].add.body` (ADF on Cloud, plain/wiki string on DC).
  - Implemented `assignable_users(key, query)` on both Cloud (`?issueKey=&query=`) and Data Center (`?issueKey=&username=`) for user-picker fields.
- **Generic dynamic form & mockup B3 modal (`src/ui/form.rs`, `src/ui/{mod,footer}.rs`)**:
  - Built `FormState` / `FormField` / `FieldControl` dynamically generated from `FieldMeta`: `SingleSelect`, `MultiSelect` (fixed options with inline `/ filter` + free-entry tag support for `labels`), `Text`, `Textarea`, `Number`, `Date`/`DateTime`, `UserPicker` (with debounced assignable-user search), plus optional `Transition note`.
  - Added client-side required/number/calendar-date validation before submit, structured `FormSubmitError` per-field error mapping (`errors`/`errorMessages`) with auto-focus on the first failing field, and deployment-aware Jira JSON serialization (`accountId` on Cloud vs `name` on DC).
  - Rendered the centered transition overlay (fuzzy picker, loading/error states, and two-column / responsive single-column B3 form with live `API Payload Preview`, validation status bar, and `[MODAL: TRANSITION · KEY]` footer badge).
- **TEA overlay flow & keymap (`src/app/{overlay,mod,keymap,runtime}.rs`)**:
  - Added `App::overlay: Option<Overlay>`, `Action::Transition` (`t` on List & Detail), `KeyContext::TransitionPicker`, `KeyContext::TransitionForm`, and `App::open_transition_modal(target_status)` supporting both `t` and palette `move <status>` (exact, unique substring, or unique fuzzy match).
  - Field-less transitions submit immediately without opening a form; transitions with fields open the dynamic form; successful submission closes the overlay, invalidates issue cache, refreshes open Detail screens and List, and emits a confirmation toast.
  - Added 300 ms debounced assignable-user search in `src/app/runtime.rs` with per-field sequence cancellation so superseded keystrokes never hit Jira.
- **Fixtures & tests**:
  - Anonymised Cloud & DC fixtures under `tests/fixtures/{cloud,dc}/{transitions,assignable_users}.json`.
  - Wiremock tests in `tests/backend_wiremock.rs` for Cloud & DC transitions requiring Components (multi) + Fix version (single) + optional comment, HTTP 400 per-field validation parsing, and assignable-user search.
  - Unit tests in `src/ui/form.rs` for all field types, required/number/date validation, Cloud/DC payload serialization, per-field server errors, and user picker search.
  - TEA integration & `TestBackend` `insta` snapshot tests in `tests/transition_form.rs` (fuzzy picker, mockup B3 two-column form, narrow single-column form, and server validation errors).

### Files touched
- `src/domain/mod.rs`
- `src/backend/{mod,http,cloud,dc}.rs`
- `src/app/{overlay,mod,keymap,runtime}.rs`
- `src/ui/{form,mod,footer}.rs`
- `tests/fixtures/cloud/{transitions,assignable_users}.json`
- `tests/fixtures/dc/{transitions,assignable_users}.json`
- `tests/backend_wiremock.rs`, `tests/transition_form.rs`
- `tests/snapshots/transition_form__*.snap`
- `tests/snapshots/{detail_snapshot,list_snapshot,media_images}__*.snap` (updated footer hint for `t transition`)
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Transition comments currently compose plain text into minimal ADF (Cloud) or plain text (DC); full Markdown + `@mention` composition arrives in M5 and can be plugged directly into `ComposedBody`.
- Palette `move <status>` routing is ready via `App::open_transition_modal(Some(status))`; the interactive `:` / `Ctrl+P` command palette UI arrives in M6.

### Notes for M5
- `JiraBackend::assignable_users(&self, key, query)` is already implemented on both `CloudBackend` and `DcBackend` and can be reused directly for M5's `@` mention autocomplete popup.
- `App::overlay` and `Overlay` enum in `src/app/overlay.rs` are ready for adding `MentionPopup` (M5) and `Palette` / `Help` (M6).
- `FormState` in `src/ui/form.rs` is backend-neutral and reusable for P1a (`edit_meta`) and P1b (`create_meta`).


## M5 — Comment composer

### What was built
- **Markdown composer (`src/doc/compose.rs`, `Cargo.toml`)**:
  - Added `pulldown-cmark = "0.13.6"` and `ratatui-textarea = "0.9.5"` (official `ratatui 0.30` continuation of `tui-textarea`, sharing `ratatui-core`/`ratatui-crossterm` cleanly).
  - Implemented `markdown_to_doc`, `markdown_to_adf` (Jira Cloud ADF JSON), `markdown_to_wiki` (Jira Data Center / Server wiki markup), `compose_body`, `preview_doc` (true ADF / wiki round-trip through `adf::parse_adf` and `wiki::parse_wiki`), and `doc_to_markdown` (for editing existing comments).
  - Supports paragraphs, headings (`h1`–`h6`), bold/italic/inline code/strikethrough, ordered/unordered/nested/task lists, fenced code blocks with language hints, links, blockquotes, horizontal rules, hard line breaks, Vietnamese/UTF-8 text, and `@[Display Name](id)` mention tokens (mapped to ADF `mention` nodes on Cloud and `[~username]` on DC while leaving emails, inline code, and code blocks untouched).
  - Upgraded backend comment payload resolution and M4 transition notes to compose Markdown via `doc::compose`.
- **Backend comment endpoints (`src/backend/{mod,cloud,dc}.rs`)**:
  - Implemented `add_comment` (`POST /rest/api/{3|2}/issue/{key}/comment`), `update_comment` (`PUT .../comment/{id}`), and `delete_comment` (`DELETE .../comment/{id}`) on both `CloudBackend` and `DcBackend`.
- **Composer TEA state, `@` mention popup, `$EDITOR`, and mockup B4 UI (`src/app/{composer,overlay,keymap,mod,runtime}.rs`, `src/ui/{mod,footer,detail/{mod,comments,composer}}.rs`)**:
  - Added `Overlay::Composer(Box<ComposerOverlay>)` and reusable `Overlay::Confirm(ConfirmOverlay)`.
  - Pressing `c` opens the composer (switching to the Comments tab on Detail so the Comments Timeline stays visible above `Compose Comment`, matching `docs/design/mockup-B.txt` screen B4); pressing `e` or `d` on the Comments tab edits or confirms deletion of the current user's latest comment.
  - Inline multi-line editing via `ratatui-textarea`, `Ctrl+E` (and `Ctrl+G`) suspends `EventStream` & terminal raw/alt screen to edit a temp `.md` file in `$VISUAL`/`$EDITOR`/`vi` and restores cleanly, `@` triggers the floating `Mention User` popup using debounced `assignable_users` (300 ms) inserting `@[Display Name](id) `, `Ctrl+P` toggles live `Preview (ADF)` / `Preview (Wiki)` via `doc::render`, `Ctrl+S` submits, and `Esc` prompts `Discard Comment Draft?` when dirty.
- **Fixtures & tests**:
  - Anonymised fixtures `tests/fixtures/{cloud,dc}/comment_created.json`.
  - `insta` snapshots for Cloud ADF, DC wiki markup, and live round-trip previews in `tests/compose_snapshot.rs`.
  - Wiremock tests for Cloud & DC `add_comment`, `update_comment`, and `delete_comment` in `tests/backend_wiremock.rs`.
  - Full TEA & `TestBackend` UI snapshots (`composer_b4_mention_140x36`, `composer_b4_preview_adf_140x36`, `composer_discard_confirm_140x36`), own-comment edit/delete flows, and temp-file `$EDITOR` helper round-trip tests in `tests/composer_snapshot.rs`.

### Files touched
- `Cargo.toml`, `Cargo.lock`
- `src/doc/{mod,compose}.rs`
- `src/backend/{mod,cloud,dc}.rs`
- `src/app/{composer,overlay,keymap,mod,runtime}.rs`
- `src/ui/{mod,footer}.rs`, `src/ui/detail/{mod,comments,composer}.rs`
- `tests/fixtures/{cloud,dc}/comment_created.json`
- `tests/backend_wiremock.rs`, `tests/compose_snapshot.rs`, `tests/composer_snapshot.rs`
- `tests/snapshots/compose_snapshot__*.snap`, `tests/snapshots/composer_snapshot__*.snap`
- `tests/snapshots/{detail_snapshot,list_snapshot,media_images}__*.snap` (updated footer/header hints for `c comment`)
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Editing (`e`) and deleting (`d`) own comments currently target the current user's most recent comment on the Comments tab (per-comment selection cursor can be added later if needed).
- Command palette (`:` / `Ctrl+P`), help overlay (`?`), theme switching, and README polish arrive in M6.

### Notes for M6
- `Overlay` in `src/app/overlay.rs` now has `Transition`, `Composer`, and `Confirm`; M6 can add `Palette` and `Help` directly alongside them.
- `App::open_transition_modal(target_status)` and `App::open_comment_composer()` are ready to be invoked directly from the M6 command palette (`move <status>`, `comment`, etc.).


## M6 — Palette, help, polish (MVP complete)

### What was built
- **Command palette (`src/app/palette.rs`, `src/ui/palette.rs`, `src/app/{overlay,mod}.rs`)**:
  - Implemented `Overlay::Palette(Box<PaletteOverlay>)` triggered by `:` or `Ctrl+P` from every screen (List, Detail, and Image Viewer), matching `docs/design/mockup-B.txt` screen B6 (`Command Palette (Ctrl+P / :)`, `Command Palette Active` top-right header indicator, context-aware action descriptions, right-aligned live keycaps / issue status badges, `[COMMAND PALETTE]` footer badge).
  - Supports fuzzy matching over both commands and recently viewed/loaded issues (`App::recent_issues`, capped at 20, cleanly separated under `MATCHING ACTIONS` and `RECENT ISSUES` headings), `Tab` autocomplete, and direct command parsing (`open KEY` / bare `PROJ-123` from anywhere, `move <status>` / `transition`, `comment`, `jql <query>`, `filter <name|number>`, `browser`, `copy key`, `copy url`, `image`, `theme dark|light|toggle`, `refresh`, `help`, `quit`, plus honest P1a/P1d notices for `assign` and `board`).
- **Keymap-driven `?` help overlay & validated `[keys]` overrides (`src/app/keymap.rs`, `src/ui/help.rs`, `src/main.rs`)**:
  - Upgraded `Keymap::from_config_overrides_checked` to support both unscoped (`"ctrl+k" = "palette"`) and scope-prefixed (`"global."`, `"list."`, `"detail."`, `"image_viewer."`) overrides, prioritize user overrides in footer hints and help output, and collect structured `KeymapOverrideError` validation errors.
  - Validation errors for `[keys]` and unknown `[ui].theme` values are surfaced at startup via `stderr`, a startup `ToastLevel::Error` toast, tracing warnings, and a dedicated `Config Validation Warnings` section inside the `?` Help modal.
  - Built scrollable `Overlay::Help(HelpOverlay)` and `src/ui/help.rs` generated directly from `Keymap::help_sections(...)`, placing the active screen's section first.
- **Centralised Dark & Light themes (`src/ui/theme.rs`, `src/doc/render.rs`, `src/ui/form.rs`, `src/ui/mod.rs`)**:
  - Added `ThemeKind::{Dark, Light}`, `Theme::dark()`, `Theme::light()`, and `Theme::from_name(...)` wired to `config.ui.theme` and live `:theme` switching.
  - Centralised all remaining hardcoded `Color::` tokens from `src/doc/render.rs` and `src/ui/form.rs` into `Theme` (`success`, `code`, `quote_bar`, `link`, `mention`, `date`, `chip`, `panel_border_style`, `status_pill_style`).
- **Toasts, spinners, empty/error states & resize polish (`src/app/{mod,detail,runtime}.rs`, `src/ui/{list,preview,footer,image_viewer,detail/*}.rs`)**:
  - Added toast auto-expiry (`TOAST_TTL_SECS = 6`) driven by a guarded 1 s tick and animated braille loading spinners driven by a 120 ms `Msg::SpinnerTick` only while `app.is_loading()` is true.
  - Added explicit loading/empty/error states with actionable retry hints across List, Preview (`preview_error`), Detail header, Overview, Comments (`comments_error`), Attachments, Links, and Image Viewer, plus small-viewport resize guards across screens and overlays.
- **MVP README (`README.md`)**:
  - Documented features, asciinema-free text UI preview, `cargo install --path .` installation, full Cloud & Data Center `config.toml` example, complete keybindings and palette command tables, terminal image protocol support matrix (including `tmux` passthrough), and Cloud vs Data Center notes.
- **Tests & snapshots (`tests/palette_help_snapshot.rs`, `src/app/{keymap,palette}.rs`, `src/ui/theme.rs`)**:
  - Added unit tests for palette command parsing, issue key detection, scoped/invalid keymap overrides, help section generation, and dark/light theme parsing.
  - Added integration tests for end-to-end palette dispatch across List/Detail/ImageViewer, Tab autocomplete, recent issue fuzzy search, startup validation error toasts, toast auto-expiry, spinner cycling, extreme resize safety across all screens/overlays/error states, and `insta` `TestBackend` snapshots (`palette_b6_default_140x36`, `palette_b6_fuzzy_trans_140x36`, `help_overlay_custom_keymap_140x36`, `list_light_theme_140x28`).

### Files touched
- `src/app/{palette,keymap,overlay,detail,mod,runtime}.rs`
- `src/ui/{theme,palette,help,mod,footer,form,list,preview,image_viewer}.rs`
- `src/ui/detail/{mod,overview,inline_media,attachments,links}.rs`
- `src/doc/render.rs`
- `src/main.rs`
- `README.md`
- `tests/palette_help_snapshot.rs`
- `tests/snapshots/palette_help_snapshot__*.snap`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Palette `assign` and `board` commands parse cleanly and show informational notices pointing to P1a (`edit_meta` / assign) and P1d (Kanban board), matching the PLAN §8 milestone boundaries.
- Live `:theme` switches update the running session's `App::theme_kind` and `config.ui.theme` in memory without rewriting `config.toml` on disk.

### Notes for P1a
- MVP (M0–M6) is complete.
- `PaletteCommand::Assign` is already parsed and routed in `App::execute_palette_command`; P1a can replace the notice with the real assign picker / `edit_meta` flow and reuse `FormState` from `src/ui/form.rs`.
- All UI colour styling now flows through `app.theme()` (`src/ui/theme.rs`); new P1 screens/modals should use `Theme` tokens exclusively so both dark and light themes stay consistent.


## P1a — Edit fields

### What was built
- **Cloud & Data Center edit backends (`src/backend/{mod,cloud,dc}.rs`)**:
  - Added `RawEditMetaResponse` and `build_edit_payload` in `src/backend/mod.rs` (wrapping non-empty field updates into `{ "fields": ... }` and sorting editable fields deterministically by name and key).
  - Implemented `JiraBackend::edit_meta(key)` (`GET /rest/api/{3|2}/issue/{key}/editmeta`) and `JiraBackend::edit(key, fields)` (`PUT /rest/api/{3|2}/issue/{key}`) on both `CloudBackend` and `DcBackend`, reusing `HttpClient::send_empty` for HTTP 204 success and structured `BackendError::JiraValidation` parsing on HTTP 400 rejections.
- **Reusable edit form extensions (`src/ui/form.rs`)**:
  - Extended `FormField` / `FormState` with `from_meta_for_edit` and `from_edit_fields` to pre-populate current issue values (`summary`, `description` via `doc_to_markdown`, `priority`, `assignee`, `reporter`, `labels`, `components`), `build_edit_fields_payload` / `to_jira_edit_value` preserving explicit clears (`[]` for array fields, `null` for scalar/user fields), rich-text Markdown → ADF (Cloud) / wiki (DC) serialization for `description`/`environment`, and `UserPicker` `"me"` / `"none"` (`unassigned`) quick-submit shortcuts.
  - Added `render_edit_field_overlay` (loading/error states, fuzzy editable-field picker with current values & schema badges, and single-field form reusing `render_form_fields` with live `PUT /issue/{key}` payload preview).
- **Edit-field overlay, shortcuts, keymap & command palette (`src/app/{overlay,keymap,palette,mod,runtime}.rs`, `src/ui/{mod,footer}.rs`)**:
  - Added `Overlay::EditField(Box<EditFieldOverlay>)`, `FieldPickerState`, `EditFieldStep`, `resolve_target_field`, `KeyContext::{EditFieldPicker, EditFieldForm}`, and `Action::{EditField, Assign, EditPriority, EditLabels}`.
  - Wired `e` on Detail (`e` on Overview/Attachments/Links opens fuzzy edit-field picker; `e` on Comments tab preserves M5 own-comment editing when present, falling back to edit-field picker otherwise), plus shortcuts `a` (assign — typing `me` or `none` + `Enter`, or debounced assignable-user search), `p` (priority), and `l` (labels) on Detail and List.
  - Added palette commands `:edit [field]`, `:assign [me|none|<user>]`, `:priority [value]`, and `:label [tag]` (with direct one-shot submission for `:assign me`, `:assign none`, and unique `:priority <name>` matches) and updated `?` Help and footer hints.
  - Added `Effect::{FetchEditMeta, EditIssue}` and `Msg::{EditMetaLoaded, IssueEdited}` in TEA state & runtime, refreshing open Detail screens and List on successful edits and mapping per-field Jira 400 validation errors inline on failure.
- **Fixtures & tests**:
  - Handcrafted anonymised Cloud & DC fixtures `tests/fixtures/{cloud,dc}/editmeta.json`.
  - Wiremock tests `cloud_edit_meta_and_put_edit_fields` and `dc_edit_meta_and_put_edit_fields` in `tests/backend_wiremock.rs` covering `/editmeta`, `PUT /issue/{key}`, explicit `null`/`[]` clears, and HTTP 400 `JiraValidation` errors.
  - Unit tests in `src/ui/form.rs` and `src/app/palette.rs`, plus full TEA integration & `TestBackend` `insta` snapshot tests in `tests/edit_fields.rs` (`edit_field_picker_140x32`, `edit_assignee_me_140x28`, `edit_labels_form_140x28`).

### Files touched
- `src/backend/{mod,cloud,dc}.rs`
- `src/ui/{form,mod,footer}.rs`
- `src/app/{overlay,keymap,palette,mod,runtime}.rs`
- `tests/fixtures/{cloud,dc}/editmeta.json`
- `tests/backend_wiremock.rs`, `tests/edit_fields.rs`
- `tests/snapshots/edit_fields__*.snap`
- `tests/snapshots/{detail_snapshot,media_images,palette_help_snapshot}__*.snap` (updated Detail footer hint `e edit` and Palette/Help entries)
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Custom fields not fetched in `DEFAULT_DETAIL_FIELDS` (e.g. `duedate`, `customfield_10010`) open blank in the edit form rather than pre-filled with their current Jira value; `PUT` updates them cleanly.
- Issue creation (`create_meta` / `create`) is scheduled for P1b; attachment upload for P1c; Kanban board for P1d.

### Notes for P1b
- `FormState` in `src/ui/form.rs` now supports both transition forms (`from_fields`) and edit forms (`from_edit_fields`, `build_edit_fields_payload`, `UserPicker` `me`/`none` shortcuts) and is ready to be reused directly for `create_meta` / `create` in P1b.
- `tests/backend_wiremock.rs` currently asserts `BackendError::NotYet("create_meta")` on `CloudBackend`; P1b should update that assertion once `create_meta` is implemented.


## P1b — Create issue / sub-task

### What was built
- **Domain & template config (`src/domain/mod.rs`, `src/config.rs`)**:
  - Added backend-neutral `IssueTypeMeta` (`id`, `name`, `description`, `subtask`) for project creatable issue types.
  - Added optional `IssueTemplate` (`name`, `issuetype`, `summary_prefix`, `description`) parsed from `[[profiles.<name>.templates]]` on `ProfileConfig`.
- **Cloud & Data Center createmeta and create backends (`src/backend/{mod,cloud,dc}.rs`)**:
  - Added `JiraBackend::create_issue_types(project)` (`GET /rest/api/{3|2}/issue/createmeta/{project}/issuetypes`) and implemented `create_meta(project, issue_type)` (`GET /rest/api/{3|2}/issue/createmeta/{project}/issuetypes/{id}`) and `create(fields)` (`POST /rest/api/{3|2}/issue`) on both `CloudBackend` and `DcBackend`.
  - Handled Cloud (`issueTypes` / `fields`) and Data Center (`values` / `isLast`) response shapes and multi-page pagination cleanly via shared tolerant helpers, returning `BackendError::JiraValidation` on HTTP 400 validation rejections.
  - Extended `assignable_users(key, query)` on both backends to send `project=<KEY>` when `key` is a project key (no `-`) so user pickers and `@` mentions work during issue creation before an issue key exists.
- **Create issue / sub-task TEA flow, templates & description composer (`src/app/{overlay,composer,keymap,palette,mod,runtime}.rs`, `src/ui/{form,mod,footer,detail/composer}.rs`)**:
  - Added `Overlay::CreateIssue(Box<CreateIssueOverlay>)`, `CreateIssueStep` (`EnterProject`, `LoadingIssueTypes`, `LoadIssueTypesError`, `PickIssueType`, `LoadingFields`, `LoadFieldsError`, `Form`, `ComposeDescription`), `CreatePickerItem`, and `CreateIssueTypePickerState` with fuzzy filtering over configured templates and project issue types.
  - Wired `n` (`Action::NewIssue` on List & Detail) using `default_project` (or inferred issue key prefix, falling back to a project-key prompt), `N` (`Action::NewSubtask` on Detail) creating a sub-task parented to the current issue (auto-selecting when a project has a single sub-task type and no sub-task templates), plus palette commands `:new [type|template]` and `:subtask [template]`.
  - Extended `FormState` with `from_create_fields` (filtering out `project`/`issuetype`/`attachment` and fixed `parent`, ordering `summary` then `description` then required fields, applying template `summary_prefix` & `description`, serializing manual `parent` keys as `{ "key": ... }`, and converting Markdown descriptions to Cloud ADF or DC wiki markup).
  - Integrated `ComposerTarget::IssueDescription` (`Ctrl+E` from the create form) so issue descriptions can be authored with the full M5 Markdown composer (`ratatui-textarea`, project-scoped `@` mention autocomplete, live ADF/Wiki preview, and `$VISUAL`/`$EDITOR` round-trip) and applied back via `Ctrl+S`.
  - On successful creation, closes the overlay, pushes `Screen::Detail` for the newly created issue (fetching full details immediately), refreshes any open parent Detail screen (for sub-tasks) and the List screen, and displays a confirmation toast.
- **Fixtures & tests**:
  - Handcrafted anonymised fixtures under `tests/fixtures/cloud/{createmeta_issuetypes,createmeta_fields_bug,createmeta_fields_subtask,issue_created}.json` and `tests/fixtures/dc/{createmeta_issuetypes,createmeta_fields_bug,issue_created}.json`.
  - Added wiremock integration tests for both Cloud and Data Center (`createmeta` issue types, multi-page pagination, `createmeta` fields, project-scoped `assignable_users`, issue & sub-task `POST /issue`, and HTTP 400 `JiraValidation` errors) in `tests/backend_wiremock.rs`.
  - Added TEA integration & `TestBackend` `insta` snapshot tests in `tests/create_issue.rs` (`create_issue_type_picker_140x32`, `create_issue_form_template_140x34`, `create_issue_description_composer_140x34`, `create_subtask_form_140x30`) plus unit tests in `src/config.rs`, `src/app/palette.rs`, and `src/ui/form.rs`.

### Files touched
- `src/domain/mod.rs`, `src/config.rs`
- `src/backend/{mod,cloud,dc}.rs`
- `src/app/{overlay,composer,keymap,palette,mod,runtime}.rs`
- `src/ui/{form,mod,footer}.rs`, `src/ui/detail/composer.rs`
- `tests/fixtures/cloud/{createmeta_issuetypes,createmeta_fields_bug,createmeta_fields_subtask,issue_created}.json`
- `tests/fixtures/dc/{createmeta_issuetypes,createmeta_fields_bug,issue_created}.json`
- `tests/backend_wiremock.rs`, `tests/create_issue.rs`
- `tests/snapshots/create_issue__*.snap`
- `tests/snapshots/palette_help_snapshot__*.snap` (updated Palette/Help entries for `:new` / `:subtask` / `n` / `N`)
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Issue templates currently pre-fill `issuetype`, `summary_prefix`, and `description`; pre-filling arbitrary custom fields from templates is optional polish if needed later.
- Attachment upload (`upload`) and clipboard image paste into the composer are scheduled for P1c; Kanban board for P1d.

### Notes for P1c
- `tests/backend_wiremock.rs` now asserts `BackendError::NotYet("upload")` on `CloudBackend`; P1c should update that assertion once `upload` is implemented.
- `ComposerOverlay` now supports `ComposerTarget::{New, Edit, IssueDescription}` so clipboard image paste in P1c will naturally work for both comments and issue descriptions.


## P1c — Upload + paste image

### What was built
- **Multipart attachment upload backends (`src/backend/{http,mod,cloud,dc}.rs`)**:
  - Added `HttpClient::post_multipart_file` and RFC 7578 `build_multipart_file_body` (collision-free boundary generation, filename header escaping, `X-Atlassian-Token: no-check`, and full 429/503 retry + concurrency-semaphore reuse without extra crate dependencies).
  - Added `BackendError::Io`, `guess_mime_type`, tolerant `RawUploadedAttachments` (supporting Jira's array response `[RawAttachment]` and single-object fallback), and `upload_attachment_file` reading local files via `spawn_blocking`.
  - Implemented `JiraBackend::upload(key, path)` on both `CloudBackend` (`POST /rest/api/3/issue/{key}/attachments`) and `DcBackend` (`POST /rest/api/2/issue/{key}/attachments`).
- **Attachments tab `u` upload modal with path completion & progress toast (`src/app/upload.rs`, `src/ui/upload.rs`, `src/app/{overlay,keymap,palette,mod,runtime}.rs`, `src/ui/{mod,footer,detail/attachments}.rs`)**:
  - Added `Overlay::UploadAttachment`, `UploadAttachmentOverlay`, `Action::UploadAttachment` (`u` on Detail / Attachments tab), `KeyContext::UploadAttachment`, and palette command `:upload [path]` (uploading immediately if `<path>` points to an existing local regular file, or opening the completion modal pre-filled).
  - Implemented live filesystem path completion: directories sorted before files, hidden dotfiles skipped unless `.` typed, `~`/`~/` home expansion, drag-and-drop quote/backslash-space unwrapping, shell-style `Tab` longest-common-prefix completion, `Ctrl+W` segment delete, and `Enter` directory traversal / file validation.
  - Added persistent upload progress toasts with animated spinner (`App::active_uploads`, `App::set_persistent_toast`) while uploads are in flight, optimistic attachment insertion + selection on completion, background `FetchIssue` refresh, and immediate thumbnail planning via `plan_visible_media_effects`.
- **Composer `Ctrl+V` clipboard image paste & Markdown image composition (`src/media/clipboard.rs`, `src/doc/compose.rs`, `src/app/composer.rs`, `src/ui/detail/composer.rs`, `README.md`)**:
  - Added `src/media/clipboard.rs` (`read_clipboard_for_composer` via `arboard`, `save_rgba_as_temp_png` encoding RGBA pixels to PNG inside a per-paste temp directory with clean `pasted-YYYYMMDD-HHMMSS.png` filenames, and automatic temp cleanup after upload).
  - Wired `Ctrl+V` in `ComposerOverlay` (`ComposerKeyOutcome::PasteClipboard`) with two-step TEA flow (`ReadClipboardForComposer` → `ComposerClipboardRead` → `UploadAttachment` → `AttachmentUploaded`), uploading clipboard images as attachments and inserting `![filename](filename)`, falling back to plain-text paste when no image is on the clipboard, and guarding `ComposerTarget::IssueDescription` (where no issue key exists yet) with temp-file cleanup and an informative toast.
  - Extended `src/doc/compose.rs` to parse Markdown `![alt](filename)` into `BlockNode::Image`: Data Center composes to native `!filename|thumbnail!` wiki markup, while Cloud composes to a clean ADF paragraph text reference (`[Attachment: `filename`]`) because Jira Cloud's public REST attachment upload endpoint does not return the internal Media-Services UUID required by ADF `mediaSingle`/`media` nodes. Documented this Cloud REST limitation in code comments and `README.md`.
- **Fixtures & tests**:
  - Handcrafted anonymised fixtures `tests/fixtures/{cloud,dc}/attachment_uploaded.json`.
  - Added wiremock multipart upload tests for both Cloud (Basic auth, `X-Atlassian-Token: no-check`, exact multipart framing & PNG payload bytes, HTTP 403, local missing-file/dir `BackendError::Io`) and Data Center (Bearer PAT, `X-Atlassian-Token: no-check`, HTTP 503 retry preserving full multipart bytes) in `tests/backend_wiremock.rs`, removing the obsolete `BackendError::NotYet("upload")` assertion.
  - Added unit tests in `src/backend/http.rs`, `src/media/clipboard.rs`, `src/app/upload.rs`, `src/app/composer.rs`, and `src/doc/compose.rs`, plus end-to-end TEA & `TestBackend` `insta` snapshot tests in `tests/upload_and_paste.rs` (`upload_attachment_modal_140x26`, `upload_progress_toast_140x20`, `composer_pasted_image_cloud_preview_140x32`).

### Files touched
- `src/backend/{http,mod,cloud,dc}.rs`
- `src/media/{clipboard,mod}.rs`
- `src/doc/compose.rs`
- `src/app/{upload,composer,overlay,keymap,palette,mod,runtime}.rs`
- `src/ui/{upload,mod,footer}.rs`, `src/ui/detail/{attachments,composer}.rs`
- `README.md`
- `tests/fixtures/{cloud,dc}/attachment_uploaded.json`
- `tests/backend_wiremock.rs`, `tests/upload_and_paste.rs`
- `tests/snapshots/upload_and_paste__*.snap`
- `tests/snapshots/{composer_snapshot,detail_snapshot,media_images,palette_help_snapshot}__*.snap` (updated hints/palette/help for `u upload`, `:upload`, and `Ctrl+V paste img`)
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Jira Cloud's public REST v3 attachment upload API (`POST /rest/api/3/issue/{key}/attachments`) does not expose Atlassian Media-Services UUIDs needed for inline ADF `mediaSingle` embedding, so Cloud `Ctrl+V` paste attaches the PNG and inserts a `[Attachment: filename]` text reference (documented in `README.md` and `src/doc/compose.rs`).
- Pasting clipboard images inside the create-issue description composer (`ComposerTarget::IssueDescription`) is intentionally deferred until after issue creation because Jira requires an existing issue key before uploading attachments.
- Kanban board (`P1d`), SQLite offline cache (`P1e`), and packaging (`P1f`) remain for subsequent milestones.

### Notes for P1d
- All `JiraBackend` trait methods from PLAN §4 are now implemented across both `CloudBackend` and `DcBackend`.
- `src/backend/agile.rs` and `src/ui/board.rs` remain M0 stubs ready for the P1d Kanban board implementation, and `PaletteCommand::Board` is already parsed and routed in `App::execute_palette_command`.


## P1d — Kanban board

### What was built
- **Agile domain model & profile config (`src/domain/mod.rs`, `src/config.rs`)**:
  - Added backend-neutral Agile types `Board`, `BoardPage`, `BoardStatus`, `BoardColumn` (with `matches_status` and `inferred_category`, plus `min`/`max` WIP constraints), `BoardConfig`, and `Sprint` (with `remaining_label` e.g. `"5d left"`).
  - Added `Issue::status_id` and `Transition::to_status_id` (populated from Jira `status.id` across both REST v2/v3 and Agile endpoints) so board columns map accurately even when `/board/{id}/configuration` returns status IDs without names.
  - Added optional `ProfileConfig::board_id: Option<u64>` so each profile can open a default Kanban/Scrum board immediately (falling back to the interactive board picker when absent).
- **Shared Jira Agile REST backend (`src/backend/agile.rs`, `src/backend/{mod,cloud,dc}.rs`)**:
  - Implemented `/rest/agile/1.0` endpoints shared across Cloud and Data Center: `list_boards` (`GET /board`), `fetch_board_configuration` (`GET /board/{id}/configuration`), `fetch_active_sprint` (`GET /board/{id}/sprint?state=active`, cleanly mapping Kanban HTTP 400 `"does not support sprints"` to `Ok(None)`), `fetch_board_issues` (`GET /board/{id}/issue`), and `fetch_sprint_issues` (`GET /sprint/{id}/issue`), all with tolerant offset pagination.
  - Exposed `boards`, `board_configuration`, `board_active_sprint`, `board_issues`, and `sprint_issues` on `trait JiraBackend` and implemented them on both `CloudBackend` and `DcBackend`.
- **Board TEA state, card-move transition resolution & board picker (`src/app/{board,overlay,keymap,palette,mod,runtime}.rs`)**:
  - Built `BoardState`, `Screen::Board`, `Overlay::BoardPicker` (`BoardPickerOverlay` / `BoardPickerState`), and `resolve_board_column_transitions` (`Single` / `Multiple` / `None`, matching by status ID in column order, status name, and column-name fallback).
  - Wired `B` (from List/Detail) and palette `:board` / `:board pick` / `:board <id|query>` / `:boards`: opens configured `board_id` directly or launches the fuzzy board picker modal when absent; loads Scrum active sprint issues or Kanban board issues with automatic multi-page fetch (up to `MAX_BOARD_AUTO_PAGES`).
  - Wired board navigation & actions (`KeyContext::{Board, BoardFilter, BoardPicker}`): `h`/`l` (column focus with horizontal scroll tracking), `j`/`k` and `g`/`G` (card navigation), `H`/`L` (move card left/right → resolves target column transition, submitting immediately when field-less, opening M4 `TransitionStep::Form` when fields are required, opening a scoped picker when multiple statuses match, or showing an error toast if no transition exists, with optimistic card move + board refresh), `Enter` (push `Screen::Detail`), `v` / `Esc` (return to List), `/` (local fuzzy filter), `w` (cycle `Who:` assignee filter), `b` (switch board), `r` (refresh), plus `t`/`c`/`e`/`a`/`p`/`n`/`o`/`y`/`Y`/:`/`?`.
- **Kanban Board UI (`src/ui/{board,mod,footer}.rs`)**:
  - Rendered `Screen::Board` matching `docs/design/mockup-C.txt` screen C1: `JIRA-BOARD` header with active sprint + remaining days, quick fuzzy filter + `Who:` assignee chips + horizontal scroll indicator (`◀ cols X-Y/N ▶`), status-colored column headers with card counts / WIP `count/max` badges, rounded cards (type glyph, key, priority arrow, relative age, Unicode/Vietnamese-safe 2-line wrapped summary, `@assignee`, `img`/`cmt` counts, and focused action bar `◀ H move  Enter open  move L ▶`), vertical per-column scroll indicators, `[KANBAN · <COL> x/y]` footer badge, and centered `Select Jira Agile Board` picker modal.
- **Fixtures & tests**:
  - Handcrafted anonymised Cloud & Data Center Agile fixtures under `tests/fixtures/{cloud,dc}/agile_*.json`.
  - Added Cloud & DC wiremock tests for `/board`, `/board/{id}/configuration`, `/board/{id}/sprint?state=active` (including Kanban HTTP 400 fallback), paginated `/sprint/{id}/issue`, and `/board/{id}/issue` in `tests/backend_wiremock.rs`.
  - Added unit tests for `resolve_board_column_transitions`, horizontal scroll offset tracking, `BoardColumn::matches_status`, `Sprint::remaining_label`, `config.toml` `board_id`, and `:board` palette parsing.
  - Added end-to-end TEA & `TestBackend` `insta` snapshot tests in `tests/kanban_board.rs` (`kanban_board_c1_140x36`, `kanban_board_narrow_hscroll_72x28`, `board_picker_modal_120x26`) covering `H`/`L` direct & M4-form moves, picker flow, Detail/List navigation, `/` & `w` filters, and extreme resizes.

### Files touched
- `src/domain/mod.rs`, `src/config.rs`
- `src/backend/{agile,mod,cloud,dc}.rs`
- `src/app/{board,overlay,keymap,palette,mod,runtime}.rs`
- `src/ui/{board,mod,footer}.rs`
- `tests/fixtures/cloud/{agile_boards,agile_board_config,agile_active_sprint,agile_sprint_issues_page1,agile_sprint_issues_page2}.json`
- `tests/fixtures/dc/{agile_boards,agile_board_config,agile_board_issues}.json`
- `tests/backend_wiremock.rs`, `tests/kanban_board.rs`, `tests/detail_snapshot.rs`, `tests/transition_form.rs`
- `tests/snapshots/kanban_board__*.snap`
- `tests/snapshots/palette_help_snapshot__*.snap` (updated `:board` palette entry and `?` help)
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Board view is swimlane-free per PLAN §8 P1d MVP scope.
- Selecting a board in the interactive picker activates it for the running session without rewriting `config.toml` on disk (a tip inside the modal shows how to persist `board_id = <id>`).
- SQLite offline cache (`P1e`) and release packaging (`P1f`) remain for subsequent milestones.

### Notes for P1e
- `App` now keeps both `app.list` and `app.board` in memory alongside `app.issue_cache`; P1e's SQLite cache can hydrate both list and detail views offline-first and compute "changed since last seen" highlights cleanly.


## P1e — Local cache + change highlights

### What was built
- **Per-profile SQLite cache & versioned migrations (`Cargo.toml`, `src/cache/{mod,migrations,changes}.rs`)**:
  - Added `rusqlite = { version = "0.44.0", features = ["bundled"] }` so release binaries bundle SQLite without external system library dependencies.
  - Implemented `CacheStore` backed by `<platform cache dir>/jtui/cache/<profile>-<site-hash>.sqlite` (WAL mode, `busy_timeout`, typed `CacheError` via `thiserror`, thread-safe `Mutex<Connection>` for off-UI `spawn_blocking` writes) storing:
    - `profile_meta` (`deployment_type`, `current_user`, `last_synced_at`),
    - `issues` (`issue_json`, `updated`, `is_full`, `cached_at` — smart `merge_summary_into_full` ensures list search summaries never wipe cached full descriptions/attachments/subtasks/links),
    - `search_results` per normalized JQL/filter (page 1 save + pagination append),
    - `comments` + `comment_meta` per issue (ordered replace + paginated append),
    - `last_seen` per issue (`seen_at`, `last_updated`, `last_status`, `last_comment_count`, `seen_comment_ids_json`).
  - Implemented `PRAGMA user_version`-driven forward migrations (`SCHEMA_VERSION = 2`: `v0 → v1` base tables, `v1 → v2` adding `seen_comment_ids_json`, `comment_meta`, and lookup indices, plus typed `CacheError::UnsupportedSchemaVersion` rejection on future schema versions).
  - Implemented pure change detection (`src/cache/changes.rs`): `LastSeenRecord`, `DetailChangeHighlight`, `is_issue_changed_since_seen` (comparing Jira timestamps across timezones, status changes, and comment counts/IDs), and `detect_detail_changes` (exact comment-ID diffing with timestamp/count fallback for migrated v1 records).
- **Offline-first startup, background refresh, and connectivity banner (`src/backend/mod.rs`, `src/main.rs`, `src/app/{mod,detail,runtime}.rs`, `src/ui/{mod,theme}.rs`)**:
  - Added `BackendError::is_network_error()` and `connect_profile_with_cache()` / `connect_with_http_config_and_cache()` so `deployment = "auto"` falls back cleanly to the cached `DeploymentType` when `/rest/api/2/serverInfo` is unreachable at startup.
  - Wired `main.rs` to open the profile's `CacheStore`, hydrate `App` synchronously (`App::hydrate_from_cache`) before the first frame (populating cached active filter rows, all saved filter counts, `current_user`, cached full issues/comments, and `last_seen`), kick off background network refresh (`[⠋ refreshing…]`), and persist subsequent `FetchMyself`, `Search`, `FetchIssue`, `FetchPreview`, `FetchComments`, and `PersistLastSeen` updates asynchronously in `src/app/runtime.rs`.
  - Added `OfflineState` (`App::mark_offline` / `App::mark_online`), instant cached filter switching (`1`–`9` / `:filter` / `:jql`), and a full-width top `⚠ OFFLINE · Showing cached data (last sync …) · r retry` banner in `src/ui/mod.rs` whenever network requests fail, clearing with a `"Back online — synced with Jira."` toast upon recovery.
- **"Changed since last seen" UI highlights (`src/ui/{list,theme}.rs`, `src/ui/detail/{mod,inline_media,overview}.rs`)**:
  - List screen marks issues updated since last seen with a highlighted `●` dot (` ●` / `●▶`), highlights their `UPDATED` age, appends `· ● N updated` to the table header when updates exist, and shows the change summary (`● Status: … · +N new comment`) in the selected-row metadata bar.
  - Detail screen captures `DetailState::previous_seen` on open so highlights remain visible while reading while `App::last_seen` updates and persists: header card shows `● <PrevStatus> →  <CurrentStatus> ` and `● +N new comment(s)`, the Comments tab pill shows `2 Comments (total · +N new)`, and both Overview `RECENT COMMENTS` and Comments Timeline mark unread comments with a `NEW` badge. Closing back to List immediately clears the updated dot.
- **Tests & snapshots (`tests/local_cache.rs`, `tests/backend_wiremock.rs`, `src/cache/{mod,changes}.rs`)**:
  - Unit tests in `src/cache/{mod,changes}.rs` covering profile path isolation, summary-over-full preservation, timezone-aware timestamp diffs, status & comment-ID change detection, v1 timestamp fallback, and first-open non-highlighting.
  - Integration & `TestBackend` `insta` snapshot tests in `tests/local_cache.rs` covering full on-disk SQLite round-trip across reopen, genuine `v1 → v2` schema migration & future-version rejection, startup hydration + background refresh + offline filter switching + offline banner, and full changed-since-last-seen List & Detail lifecycle (`list_offline_cached_updated_dots_140x28`, `detail_changed_overview_140x32`, `detail_changed_comments_140x26`).
  - Wiremock test `auto_detect_falls_back_to_cached_deployment_when_network_fails` in `tests/backend_wiremock.rs`.

### Files touched
- `Cargo.toml`, `Cargo.lock`
- `src/cache/{mod,migrations,changes}.rs`
- `src/backend/mod.rs`
- `src/app/{mod,detail,runtime}.rs`
- `src/main.rs`
- `src/ui/{mod,theme,list}.rs`, `src/ui/detail/{mod,inline_media,overview}.rs`
- `tests/local_cache.rs`, `tests/backend_wiremock.rs`
- `tests/snapshots/local_cache__*.snap`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Board configuration/sprint issues are still fetched live on `B` / `:board` (List, Detail, Comments, and `last_seen` are fully SQLite-cached offline-first).
- Packaging (`cargo install`, cargo-dist release binaries, Homebrew tap) remains for the final milestone `P1f`.

### Notes for P1f
- `rusqlite` is configured with the `bundled` feature so release artifacts built via `cargo-dist` across macOS/Linux targets do not require a preinstalled system `libsqlite3`.
- All Definition of Done checks (`cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test --all`, `cargo build --release`) pass cleanly.


## P1f — Packaging

### What was built
- **Crate packaging metadata & `cargo-dist` build profile (`Cargo.toml`, `dist-workspace.toml`)**:
  - Completed `Cargo.toml` publish metadata (`readme`, `repository`, `homepage`, `keywords`, `categories`) and a lean `exclude` list (retaining `docs/design/probe.png` required by tests and `examples/image_demo.rs`, while excluding repo/CI/internal docs) so `cargo package` and `cargo install` produce a clean crate with zero warnings.
  - Added `[profile.dist]` (`inherits = "release"`, `lto = "thin"`) and `dist-workspace.toml` targeting `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, and `aarch64-unknown-linux-gnu` with `ci = "github"`, `installers = ["shell", "homebrew"]`, `tap = "your-org/homebrew-tap"`, `formula = "jtui"`, `publish-jobs = ["homebrew"]`, `pr-run-mode = "plan"`, `.tar.xz` archives, and GitHub artifact build provenance attestations.
- **GitHub Actions CI & release pipelines (`.github/workflows/ci.yml`, `.github/workflows/release.yml`)**:
  - Added `.github/workflows/ci.yml` running `cargo fmt --all -- --check`, `cargo clippy --all-targets --all-features --locked -- -D warnings` (Ubuntu & macOS), `cargo test --all --locked` (Ubuntu & macOS), `cargo build --release --locked` with `--version` smoke test, and `cargo package --list --locked` on PRs and pushes to `main`.
  - Added `.github/workflows/release.yml` implementing the tag-driven `cargo-dist` pipeline (`plan` on PRs and `v*.*.*` tags, `build-local-artifacts` across the 4 macOS/Linux targets with provenance attestations, `build-global-artifacts` generating `jtui-installer.sh` + `jtui.rb` + checksums, `host` creating the draft GitHub Release, `publish-homebrew-formula` pushing `Formula/jtui.rb` to `your-org/homebrew-tap` via `HOMEBREW_TAP_TOKEN`, and `announce`).
- **Homebrew tap formula template & release documentation (`packaging/homebrew/Formula/jtui.rb`, `docs/RELEASING.md`)**:
  - Added a syntactically validated (`ruby -c`) Homebrew tap formula template (`class Jtui < Formula`) covering macOS ARM64/Intel and Linux ARM64/Intel `.tar.xz` archives, installing `jtui` + docs, and testing `jtui --version`.
  - Added `docs/RELEASING.md` documenting one-time placeholder replacement (`your-org`), creating the external `homebrew-tap` repository and `HOMEBREW_TAP_TOKEN` secret, automated tag releases via `cargo-dist`, crates.io publishing for `cargo install`, manual Homebrew formula updates, and the pre-release terminal matrix check.
- **Documentation & Changelog (`README.md`, `CHANGELOG.md`)**:
  - Updated `README.md` with complete installation instructions (Homebrew tap, shell installer / GitHub Releases, `cargo install jtui --locked`, local checkout/source build) and refreshed feature, configuration, keybinding, and command-palette summaries for the `0.1.0` release.
  - Started `CHANGELOG.md` at `0.1.0` following Keep a Changelog + SemVer.
- **Packaging verification tests (`tests/packaging.rs`)**:
  - Added integration tests validating `Cargo.toml` metadata and `[profile.dist]`, `dist-workspace.toml` targets/installers/Homebrew tap settings, `.github/workflows/{ci,release}.yml` coverage, Homebrew formula version/target alignment, and `CHANGELOG.md` / `README.md` release documentation.

### Files touched
- `Cargo.toml`
- `dist-workspace.toml`
- `.github/workflows/ci.yml`
- `.github/workflows/release.yml`
- `packaging/homebrew/Formula/jtui.rb`
- `docs/RELEASING.md`
- `CHANGELOG.md`
- `README.md`
- `tests/packaging.rs`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- Placeholder GitHub organization `your-org` is used across `Cargo.toml`, `dist-workspace.toml`, `.github/workflows/release.yml`, `packaging/homebrew/Formula/jtui.rb`, `README.md`, and `CHANGELOG.md` per repository anonymisation rules; replace `your-org` and create the external `<org>/homebrew-tap` repository + `HOMEBREW_TAP_TOKEN` secret before tagging `v0.1.0`.
- `cargo-dist` CLI (`dist`) was not installed in the local build environment, so `.github/workflows/release.yml` was authored to match `cargo-dist` v0.31.0; run `dist plan` (and optionally `dist generate`) after substituting the real GitHub owner.

### Notes for next steps
- All planned milestones (`M0`–`M6`, `P1a`–`P1f`) from `docs/PLAN.md` are now complete.
- Pre-release manual verification against the terminal matrix (`iTerm2`, `Kitty`/`Ghostty`, `WezTerm`, `Terminal.app`, `tmux`) is tracked in `docs/RELEASING.md`.


## FIX1 — Never crash when the terminal doesn't answer queries

### What was built
- **Resilient terminal backend & fullscreen viewport setup (`src/app/terminal.rs`, `src/app/mod.rs`)**:
  - Identified the root cause of `Error: The cursor position could not be read within a normal duration`: `ratatui 0.30`'s `Terminal::clear()` unconditionally invokes `Backend::get_cursor_position()` (`crossterm::cursor::position()` → `CSI 6n`), which times out and errors when a terminal, multiplexer, serial console, or slow SSH link does not answer.
  - Added `ResilientBackend<B>` (`DEFAULT_TERMINAL_SIZE = 80x24`), `ViewportInit`, `resolve_fullscreen_viewport`, `resolve_cursor_position`, and `init_fullscreen_terminal`:
    - Always initializes `Terminal::with_options(..., TerminalOptions { viewport: Viewport::Fullscreen })` without requiring cursor-position queries.
    - In fullscreen mode (`ResilientBackend::fullscreen`), `get_cursor_position()` returns `Position::ORIGIN` directly without emitting `CSI 6n`, so `terminal.clear()` (both at startup and after returning from `$EDITOR`) never stalls or fails.
    - In cursor-fallback mode (`ResilientBackend::with_cursor_fallback`), cursor-position errors/timeouts are caught, logged with `tracing::warn!`, and replaced with `Position::ORIGIN`.
    - `size()` and `window_size()` cache the last valid non-zero dimensions and fall back to `80x24` with a warning log on errors or `0x0` dimensions.
- **Bounded image capability probing with `8x16` half-blocks fallback (`src/media/{protocol,mod}.rs`, `src/app/media_state.rs`)**:
  - Replaced default 2000 ms `Picker::from_query_stdio()` with bounded `Picker::from_query_stdio_with_options(picker_query_options())` (`PICKER_QUERY_TIMEOUT_MS = 400`, explicitly keeping `text_sizing_protocol = false` and `terminal_background_color_osc = false` so no extra `CSI 6n` or `OSC 11` queries are emitted).
  - Added `DEFAULT_FALLBACK_FONT_SIZE = 8x16`, `fallback_halfblocks_picker()`, and `detect_picker_with_result` (injectable fallible query hook) that logs a `tracing::warn!` and falls back to Halfblocks (`8x16`) on timeout/error/non-TTY/silent responses while preserving tmux passthrough hints.
- **Safe startup termios ordering (`src/app/runtime.rs`, `examples/image_demo.rs`)**:
  - Updated `TerminalGuard` (`enter_raw()` before `detect_picker()`, then `enter_alternate_screen()`) so `crossterm` captures the true original shell termios before `ratatui-image` runs its stdio probe (preventing termios `~ICANON & ~ECHO` leaks when `ratatui-image` returns early on query timeout), wired `init_fullscreen_terminal` and resize fallback tracking into `run_tui_with_cache`, `run_external_editor_suspended`, and `examples/image_demo.rs`.
- **Fallback tests & Troubleshooting docs (`tests/terminal_fallback.rs`, `README.md`)**:
  - Added unit tests in `src/app/terminal.rs` and `src/media/protocol.rs`, plus end-to-end integration tests in `tests/terminal_fallback.rs` exercising timing-out cursor, size, window-size, and image-capability queries through to the first rendered `jtui` frame (`ui::view`).
  - Added a `## Troubleshooting` section to `README.md` covering non-answering terminals / fallbacks and `tmux` `allow-passthrough`.

### Files touched
- `src/app/terminal.rs`
- `src/app/mod.rs`
- `src/app/runtime.rs`
- `src/app/media_state.rs`
- `src/media/{protocol,mod}.rs`
- `examples/image_demo.rs`
- `tests/terminal_fallback.rs`
- `README.md`
- `docs/PROGRESS.md`

### Known gaps / TODOs
- `ratatui-image` 12.0 only exposes custom fallback font sizes via the deprecated `Picker::from_fontsize` constructor (`Picker::halfblocks` hardcodes `10x20`), so `fallback_halfblocks_picker()` uses a locally documented `#[allow(deprecated)]` and forces `ProtocolType::Halfblocks` immediately; revisit if a future `ratatui-image` release adds a non-deprecated font-size setter.

### Notes for next milestone
- All startup terminal queries (`CSI 6n`, size/window-size, image capability/font-size) are now non-fatal and tested via injectable query hooks (`detect_picker_with_result`, `resolve_fullscreen_viewport`, `resolve_cursor_position`, `ResilientBackend`).
