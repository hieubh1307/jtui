# jtui Architecture

`jtui` is a standalone, keyboard-first terminal UI client for **Jira Cloud** and **Jira Data Center / Server**, written in Rust (`edition = "2024"`, MSRV `1.99`). It runs across modern terminal emulators on macOS and Linux (with best-effort Windows support) without requiring system `libsqlite3`, `OpenSSL`, or `libchafa` libraries.

---

## 1. Overview & Stack

`jtui` uses a **stacked-page navigation model** (breadcrumb = navigation stack) with a responsive side-by-side preview pane on wide terminals (`width >= preview_min_width`, default `160` cols) and a secondary **Kanban / Scrum board** view.

| Concern | Crate | Notes |
|---|---|---|
| TUI & events | `ratatui` + `crossterm` (`event-stream`) | Pure `view()` rendering; `ResilientBackend` fullscreen wrapper |
| Async runtime | `tokio` (`rt-multi-thread`, `macros`, `sync`, `time`, `signal`, `process`) | All HTTP, disk cache, and image decode/encode off UI thread |
| HTTP | `reqwest` (`rustls`, `json`, `gzip`, `http2`, `system-proxy`, `query`) | Follows up to 10 redirects for attachment downloads |
| Serialization | `serde`, `serde_json` | Tolerant structs (`#[serde(default)]`, no `deny_unknown_fields`) |
| Images | `ratatui-image` (`crossterm`, `image-defaults`; `chafa-dyn` disabled) + `image` | Kitty / iTerm2 / Sixel / half-blocks (`SlicedImage` for scrolling) |
| Fuzzy matching | `nucleo-matcher` | Unicode/diacritic-aware local `/` filter, palette, and pickers |
| Text editor | `ratatui-textarea` | Multi-line comment and description composer |
| Markdown | `pulldown-cmark` | Composer Markdown → Cloud ADF JSON or DC wiki markup |
| Clipboard | `arboard` | Copy issue key/URL (`y`/`Y`) and paste clipboard images (`Ctrl+V`) |
| Config & paths | `toml`, `toml_edit`, `directories`, `clap` | XDG `~/.config/jtui/config.toml` honoured on Linux and macOS; format-preserving atomic edits with `.bak` backup |
| Local cache | `rusqlite` (`bundled`) | Per-profile SQLite cache (WAL mode, versioned migrations) |
| Unicode width | `unicode-width`, `unicode-segmentation` | Grapheme-safe wrapping/truncation for Vietnamese, CJK, and emoji |
| Errors & logs | `color-eyre`, `thiserror`, `tracing`, `tracing-appender` | Rolling daily file log only; `Authorization`/`Cookie` redacted |
| Tests | `insta`, `wiremock`, `pretty_assertions` | Offline unit, HTTP mock, and `TestBackend` snapshot suites |

---

## 2. Architecture — TEA Loop & Terminal Lifecycle

`jtui` follows The Elm Architecture (TEA):

```text
crossterm EventStream ──Event──▶ update(&mut App, Msg) ──Vec<Effect>──▶ tokio tasks / spawn_blocking
       ▲                                  │      ▲                                   │
       │                                  │      └──────── mpsc Msg::* ──────────────┘
       └──────── ui::view(frame, &App) ◀──┘  (pure rendering, no I/O)
```

- **Pure state transitions**: `app::update(&mut App, Msg) -> Vec<Effect>` mutates `App` synchronously and returns declarative `Effect` values (HTTP calls, SQLite persistence, image downloads/encoding, clipboard operations, browser launch, `$EDITOR` handoff).
- **Pure rendering**: `ui::view(frame, &App)` performs no I/O, no `.await`, and never panics on network data.
- **Event loop (`src/app/runtime.rs`)**:
  - Uses `crossterm::event::EventStream`, an unbounded `tokio::sync::mpsc` channel for async `Msg` replies, a 30 s tick (relative-time redraw), a 1 s toast-expiry tick (`TOAST_TTL_SECS = 6`), and a 120 ms spinner tick (dispatched only while `app.is_loading()` is true).
  - Debounces assignable-user searches (300 ms) with per-field monotonic sequence cancellation so superseded keystrokes never hit Jira.
  - Suspends `EventStream`, bracketed paste mode (`CSI ? 2004 l/h`), Kitty keyboard enhancement flags (popped before leaving the alternate screen and re-pushed after re-entering), raw mode, and the alternate screen cleanly when launching `$VISUAL` / `$EDITOR` (`Ctrl+E` / `Ctrl+G`), then re-enters and clears via `ResilientBackend`.
- **Resilient terminal startup & restore (`src/app/terminal.rs`, `src/app/runtime.rs`)**:
  - Installs a panic hook and handles `Ctrl+C` and Unix `SIGTERM` so bracketed paste mode, Kitty keyboard enhancement flags, alternate screen, cursor visibility, and raw mode are always restored.
  - Enables bracketed paste (`EnableBracketedPaste`) on the alternate screen and routes `Event::Paste(String)` to `Msg::Paste(String)` so pasted text inserts at the cursor in active text inputs (newlines converted to spaces in single-line inputs) and never triggers key bindings.
  - Enters raw mode (`TerminalGuard::enter_raw`) *before* probing image or keyboard capabilities so `crossterm` snapshots the original shell termios before any startup stdio query runs.
  - Probes Kitty keyboard protocol support (`CSI ? u` + `CSI c`) using a bounded 200 ms poll loop (`KEYBOARD_ENHANCEMENT_QUERY_TIMEOUT`, `detect_keyboard_enhancement_with`) that drains the full Primary Device Attributes reply (never leaking partial replies into `EventStream` and avoiding crossterm's ~2 s stall on silent terminals). When supported, pushes `KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS` on the alternate screen and pops them on every exit path and around `$EDITOR` suspend.
  - Wraps `CrosstermBackend` in `ResilientBackend::fullscreen`, initializing `TerminalOptions { viewport: Viewport::Fullscreen }`. `get_cursor_position()` returns `Position::ORIGIN` without emitting `CSI 6n`, and `size()`/`window_size()` fall back to `80x24` with a warning log if terminal queries fail or report `0x0`.
- **Theme & colour-depth adaptation (`src/ui/theme.rs`, `src/ui/mod.rs`, `src/ui/layout.rs`)**:
  - `detect_color_depth` / `detect_color_depth_from_env` selects `ColorDepth::Rgb` when `COLORTERM` advertises `truecolor`/`24bit`, `ColorDepth::Indexed256` when `TERM` contains `256color`, and `ColorDepth::Ansi16` otherwise — never emitting RGB sequences to terminals that did not advertise truecolor.
  - One shared conversion function (`rgb_to_color_for_depth` / `quantize_color_for_depth`, backed by O(1) `rgb_to_xterm256` for fixed indices `16..=255` and `rgb_to_ansi16` for named ANSI-16 colours) drives both the dark and light UI palettes and non-truecolor half-block image quantization.
  - The dark theme uses a calm blue-slate truecolor palette (`#1a1b26` canvas, `#24283b` raised modal surface, `#2b3352` selected row, `#c8d3f5` primary text, `#969fc7` muted text, `#7aa2f7` accent, distinct semantic hues for To Do / In Progress / Review / Done and priorities/types/panels) meeting WCAG AA/AAA contrast ratios.
  - The light theme uses a crisp cool-paper truecolor palette (`#f5f7fc` canvas, `#ffffff` raised modal surface, `#d9ecfd` selected row, `#1f2540` primary text, `#565e7d` muted text, `#3b4366` table header, `#c3c9dd` border, `#2a56c6` accent/focused border, distinct semantic hues for To Do / In Progress / Review / Done, priorities/types/panels, and `#1f2540` on `#ffd479` offline banner) meeting WCAG AA/AAA contrast ratios across both RGB and xterm-256.
  - On `Rgb` and `Indexed256`, `ui::view` paints the full frame with `theme.bg` and modals clear via `clear_modal_area` onto `theme.surface` for both dark and light themes, avoiding patches of the terminal's own background; `Ansi16` dark (with `Gray` muted text on `DarkGray` selected rows) and `Ansi16` light (keeping every text token without its own background free of fixed `Black`/`White` foregrounds, using `Black` on `Gray` for selected rows and text selections) keep the terminal's own background (`Color::Reset`) so live `:theme dark|light|toggle` switches cleanly in both directions without leftover colours across List, Detail, Board, Image Viewer, and open modals.
  - Multi-line `ratatui-textarea` editors (`render_themed_textarea` in `src/ui/layout.rs`) apply `theme.text`, `theme.muted` placeholders, `theme.text_cursor()`, and `theme.text_selection()` so cursors and text selections remain legible on both dark and light surfaces without leaking raw ANSI defaults.
- **Logging**: Structured daily rolling logs (`jtui.log`) are written exclusively to the platform state/cache directory (`default_log_dir()`), never to stdout/stderr.

---

## 3. Screen Stack & Modal Overlays

### Screen stack (`App::screens: Vec<Screen>`)

The root screen is always `Screen::List`. Pushing onto the stack updates the top breadcrumb; `Esc` pops the topmost screen (or clears active fuzzy filter on `List`); `q` quits from `List` and pops on child screens.

- **`Screen::List`**: Numbered saved JQL filter pills (`1`–`9`) with cached/live counts, built-in `m` (`:mine`) toggle for `"Mine · all statuses"` (every issue assigned to the current user regardless of status, restoring the prior saved filter or custom JQL on toggle-off), session-only server-side workflow status filtering (`s` / `:status`) combined cleanly with the active base query (`(<query without ORDER BY>) AND status in (...) <ORDER BY ...>`) with an active status chip bar beneath the JQL bar while keeping `J` bound to the base query and preserving unfiltered saved-filter / Mine pill counts, inline JQL bar (`J`) backed by the shared grapheme-aware `TextInput` (starting with cursor at end, horizontal scrolling, bracketed paste, and rejected-JQL draft recovery with a persistent inline error banner), local fuzzy filter (`/`, `nucleo-matcher`), lazy scroll-to-end pagination, status category badges, "changed since last seen" `●` indicators, and a resizable live Preview pane (`<`/`>`/`=`/`z` or `:panels`, defaulting to `58/42` when width ≥ `config.ui.preview_min_width` and toggleable below it whenever both panels fit ≥ 28 cols).
- **`Screen::Detail(Box<DetailState>)`**: Stacked issue detail view with four tabs:
  1. `Overview` — metadata header card (with status-change / new-comment badges), scrollable rich-text description + recent comments, plus resizable Attachments and Subtasks/Links sidebars (`<`/`>`/`=`/`z` or `:panels`, defaulting to `65/35` when width ≥ `115` cols and toggleable down to `56` cols) with content-anchored scroll preservation and inline image re-fitting/clearing on resize.
  2. `Comments` — paginated comments timeline with `NEW` unread badges, lazy inline images, and own-comment edit/delete (`e`/`d`).
  3. `Attachments` — selectable metadata table, side thumbnail preview pane, upload (`u`), OS open (`o`), and Save to Downloads (`s`).
  4. `Links` — parent, subtasks, and issue links; pressing `Enter` pushes the target issue onto `App::screens`.
- **`Screen::Board`**: Kanban / Scrum Agile board (`B` / `:board`) displaying board-configured columns, WIP `count/max` badges, active sprint remaining time, horizontal column scrolling on narrow terminals, `/` local fuzzy filter, `w` assignee filter chips, `b` board switcher, and `H`/`L` card moves routed through Jira transitions.
- **`Screen::ImageViewer(Box<ImageViewerState>)`**: Full-screen gallery viewer for image attachments with `h`/`l` prev/next, `+`/`-` zoom (`50%`–`400%`), `z`/`f`/`0` Fit/100% toggle, `o` OS open, and `s` Save to Downloads.

### Modal overlays (`App::overlay: Option<Overlay>`)

Overlays render above the topmost screen and capture input until dismissed or submitted:

- `Overlay::Transition(Box<TransitionOverlay>)` — fuzzy transition picker (`t` / `:move <status>` / board `H`/`L`) and dynamic required/optional field form (`FormState`) + optional Markdown note. Field-less transitions submit immediately.
- `Overlay::EditField(Box<EditFieldOverlay>)` — `/editmeta`-driven fuzzy field picker (`e` / `:edit`) and single-field form (`a` assign with `me`/`none`, `p` priority, `l` labels). Loads the chosen field's fresh raw value from Jira (with a loading spinner) before opening the form, refuses to open blank forms on load failure or unsupported field types (`o` opens in browser), and routes `description` to the full lossless `Overlay::Composer`.
- `Overlay::CreateIssue(Box<CreateIssueOverlay>)` — `/createmeta`-driven issue (`n`) and sub-task (`N`) wizard with project prompt, template/issue-type picker, dynamic form, and embedded Markdown description composer (`Ctrl+E`).
- `Overlay::Composer(Box<ComposerOverlay>)` — full-height inline `ratatui-textarea` editor (`c` new comment, `e` own comment edit, `e`/`edit description` existing issue description edit, `Ctrl+E` in Create Issue) with visible cursor starting at the top, scrolling, arrows/Home/End/PageUp/PageDown, floating `@` mention autocomplete popup, `Ctrl+V` clipboard image paste/upload, `Ctrl+E`/`Ctrl+G` external `$EDITOR` handoff, `Ctrl+P` live rendered ADF/Wiki preview, lossless ADF/Wiki editing (`RichTextEditSession`), placeholder-deletion confirmation, pre-save server-conflict verification, and dirty-draft discard confirmation.
- `Overlay::UploadAttachment(Box<UploadAttachmentOverlay>)` — local file path modal (`u` / `:upload`) with `~` expansion, drag-and-drop quote unwrapping, and shell-style `Tab` path completion.
- `Overlay::BoardPicker(Box<BoardPickerOverlay>)` — fuzzy picker over `/rest/agile/1.0/board` (`b` on Board or `:board pick`).
- `Overlay::LinkPicker(Box<LinkPickerOverlay>)` — fuzzy hyperlink picker (`f` on Detail / `:link`) listing deduplicated URLs from description and loaded comments in reading order (`Enter` opens allowed `http`/`https`/`mailto` URLs, `Ctrl+Y` copies URL, selection stays anchored if comments finish loading while open).
- `Overlay::StatusPicker(Box<StatusPickerOverlay>)` — multi-select workflow status filter picker (`s` on List / `:status`) fetched from `/rest/api/{3|2}/project/{key}/statuses` (when `default_project` is set) or `/rest/api/{3|2}/status`, deduplicated by name and cached for the session, grouped/coloured by `StatusCategory`, with fuzzy typing, `Space` toggle, `Ctrl+X` clear all, `Enter` apply, `Esc` cancel, `Ctrl+R`/`r` retry, and automatic fallback to statuses present in loaded issues when Jira is unreachable or offline.
- `Overlay::Profile(Box<ProfileOverlay>)` — live profile switcher picker (`P` / `:profile`) and in-app "Add profile" form (`a` / `"＋ Add profile…"`). Lists every `[profiles.*]` entry with `●` active indicator, `default` tag, deployment badge, host, and default project; supports `j/k`/arrows, type-to-filter, `Enter` live switch (resolving token first, re-detecting Cloud/DC, opening the target profile's own SQLite & attachment caches, isolating in-flight work via `App::profile_gen`, and prompting before discarding dirty drafts), `d` to rewrite `default_profile`, and an "Add profile" form with live "Test connection" (`serverInfo` + `myself`) and format-preserving `toml_edit` atomic writes (keeping a one-time `config.toml.bak`).
- `Overlay::Palette(Box<PaletteOverlay>)` — fuzzy command palette (`:` / `Ctrl+P`).
- `Overlay::Help(HelpOverlay)` — scrollable shortcut reference generated live from `Keymap` (`?`), including any startup config validation warnings.
- `Overlay::Confirm(ConfirmOverlay)` — reusable confirmation prompt (`y`/`Enter` confirm, `n`/`Esc` cancel), used for comment deletion and dirty-draft discard.

---

## 4. Keymap & Command Palette

- **Keymap (`src/app/keymap.rs`)**: Single `(Option<KeyContext>, KeyChord) -> Action` binding table with 25 `KeyContext` variants (screens + modal states).
  - User overrides under `[keys]` in `config.toml` may be unscoped (`"ctrl+k" = "palette"`) or scope-prefixed (`global.`, `list.`, `detail.`, `board.`, `image_viewer.`), and accept `cmd+`, `command+`, and `super+` modifiers (displayed as `Cmd+` on macOS and `Super+` elsewhere; `meta+` remains an alias of `Alt+`).
  - `normalize_key_event` runs once at `handle_key` (after checking explicit `[keys]` overrides for `SUPER` bindings): it maps `Cmd+P` (`KeyModifiers::SUPER` + `p`) to `Ctrl+P` across screens, composer preview, and pickers, and normalizes printable `Char` events carrying `KeyModifiers::SHIFT` without command modifiers via `shift_char_us_fallback` (while clearing `SHIFT`), so terminals reporting Kitty `CSI <code>;2u` without an alternate key still resolve shifted symbols (`>`, `<`, `?`, `:`, `+`, `_`, `@`, etc.) and letters in both keybindings and every text input, while terminals honouring `REPORT_ALTERNATE_KEYS` (`CSI 46:62;2u`) already have their layout-accurate shifted character substituted by `crossterm`. `has_non_text_modifier` guards all text inputs (including `ratatui-textarea`) so unbound `Cmd+<letter>` chords are ignored and never insert characters. `KeyChord::from_event` mirrors `shift_char_us_fallback` and strips `SHIFT` from `BackTab` and printable chars so disambiguated keys (`Shift+Tab`, `>`, `<`, `?`, `:`, `G`, `J`, `+`, `_`) match identically. Unmatched key events outside text inputs emit a `tracing::debug!` entry containing only the context, key code, and modifiers (never input text) for diagnostics with `--log-level jtui=debug`.
  - User overrides are inserted ahead of defaults so footer hints (`Keymap::hints_for_with_cmd`) and `?` help sections (`Keymap::help_sections_with_cmd`) reflect active user bindings automatically; `App::show_cmd_p_hint` controls `Cmd+P` vs `Ctrl+P` hint labels as explicit state (set at runtime on macOS only when keyboard enhancement is active, defaulting to `false` for platform-deterministic tests and snapshots).
  - Invalid scopes, chords, or action names (and invalid `[ui].theme`, `[ui].list_split`, or `[ui].detail_split` values) produce structured startup warnings written to `stderr`, surfaced in a startup error toast, logged via `tracing::warn!`, and listed in the `?` Help overlay.
- **Shared Single-Line Input (`src/app/input.rs`, `src/ui/layout.rs`)**:
  - `TextInput` provides one grapheme-aware (`unicode-segmentation` + `unicode-width`) single-line text + cursor model shared across every single-line input (JQL bar, list/board fuzzy filters, command palette, transition/field/type/board/link pickers, project prompt, upload path, and dynamic form text/number/date/filter/user-picker fields).
  - Supports `Left`/`Right`, `Home`/`End`, `Ctrl+A`/`Ctrl+E`, `Cmd+Left`/`Cmd+Right`, `Alt+Left`/`Alt+Right` & `Alt+B`/`Alt+F` word motion, `Backspace`/`Delete`, `Ctrl+W`/`Alt+Backspace` previous-word delete, `Ctrl+U` delete-to-start, `Ctrl+K` delete-to-end, and single-line bracketed paste (`\r\n`/`\n`/`\r`/`\t` normalized to spaces). Context-specific bindings always take precedence: `Ctrl+K` (previous item in palette, pickers, and upload modal), `Ctrl+E` (description composer in Create Issue form), `Home`/`End` (first/last link in Link Picker), and `Ctrl+W` (path-segment deletion before cursor in Upload Attachment).
  - `TextInput::window(max_cols)` and `ui::layout::text_input_spans` render the cursor at its real grapheme position (`Modifier::REVERSED` on the active grapheme cluster, `"█"` at end) and scroll horizontally with `"…"` indicators for ASCII, Vietnamese NFC/NFD, CJK, and emoji without ever splitting grapheme clusters.
- **Command Palette (`src/app/palette.rs`, `src/ui/palette.rs`)**:
  - Accessible from all screens via `:` or `Ctrl+P`.
  - Fuzzy-searches both context-aware commands (`MATCHING ACTIONS`) and up to 20 recently viewed/loaded issues (`RECENT ISSUES`) via `nucleo-matcher`, with `Tab` prefix autocomplete.
  - Parses explicit commands (leading `:` optional): `open <KEY>` (or bare `PROJ-123`), `move <status>` / `transition`, `edit [field]`, `assign [me|none|<user>]`, `priority [value]`, `label [tag]`, `new [type|template]`, `subtask [template]`, `comment`, `upload [path]`, `jql [query]`, `filter <name|number>`, `mine`, `status [<name>|clear]`, `browser`, `link`, `copy key`, `copy url`, `image`, `board [id|pick|query]` / `boards`, `profile [<name>]` (with fuzzy profile-name completion), `theme dark|light|toggle`, `panels <left %>|reset|toggle`, `refresh`, `help`, `quit`.

---

## 5. Module Map

```text
src/
├─ main.rs                       # CLI args (clap: --config, --profile, --log-level), startup hydration, TUI entry
├─ lib.rs                        # Crate root re-exporting all top-level modules for library/integration tests
├─ config.rs                     # TOML config schema, profiles, SecretString, token lookup, XDG paths, first-run wizard
├─ domain/
│  ├─ mod.rs                     # Backend-neutral Jira entities (Issue, User, Comment, Attachment, Transition, WorkflowStatus, Board, Sprint, PageCursor)
│  └─ doc.rs                     # Rich-text AST (Doc, BlockNode, Inline, TextMarks, PanelKind, TableRow/Cell)
├─ backend/
│  ├─ mod.rs                     # JiraBackend trait, serverInfo detect(), tolerant DTOs, BackendError (thiserror)
│  ├─ http.rs                    # Shared reqwest client: Basic/Bearer auth, header redaction, 429/503 retry, Semaphore(4), multipart
│  ├─ cloud.rs                   # Jira Cloud backend (REST v3, /search/jql token pagination, ADF)
│  ├─ dc.rs                      # Jira Data Center / Server backend (REST v2, /search offset pagination, wiki markup)
│  └─ agile.rs                   # Shared Jira Agile REST API (/rest/agile/1.0 boards, config, active sprints, issues)
├─ doc/
│  ├─ mod.rs                     # Rich-text subsystem module exports
│  ├─ adf.rs                     # Atlassian Document Format (ADF JSON) -> Doc parser (depth-guarded, non-panicking)
│  ├─ wiki.rs                    # Jira wiki markup -> Doc parser (headings, marks, lists, tables, panels, macros, !img!)
│  ├─ links.rs                   # Pure Doc link extraction, relative URL resolution, scheme validation, control-char escaping
│  ├─ lossless.rs                # Lossless Cloud ADF (block preservation + placeholder tokens) & DC raw wiki edit sessions
│  ├─ render.rs                  # Width-aware Doc -> Vec<RenderedBlock> & ratatui Lines (grapheme/unicode-width wrapping)
│  └─ compose.rs                 # Markdown (pulldown-cmark) + @[Name](id) -> ADF / wiki, preview round-trip, doc_to_markdown
├─ media/
│  ├─ mod.rs                     # Off-thread image decode/resize/encode (inline, thumb, viewer), OS open, Save to Downloads
│  ├─ halfblocks.rs              # Half-block colour-depth quantization, alpha compositing onto theme bg, unified image widgets
│  ├─ protocol.rs                # Bounded 400 ms stdio capability probe, protocol config overrides, 8x16 halfblocks fallback, tmux hint
│  ├─ index.rs                   # AttachmentIndex mapping ADF media & wiki !name! references to Issue attachments
│  ├─ cache.rs                   # On-disk LRU attachment cache (<cache_dir>/jtui/attachments/{site-hash}/{id})
│  └─ clipboard.rs               # Clipboard image extraction via arboard, temporary PNG encoding, and cleanup after upload
├─ cache/
│  ├─ mod.rs                     # Per-profile bundled SQLite CacheStore (WAL mode, startup hydration, summary-over-full merge)
│  ├─ migrations.rs              # PRAGMA user_version forward migrations (v0 -> v1 -> v2 -> v3) and future-version rejection
│  └─ changes.rs                 # Pure "changed since last seen" diff logic (timezone-aware timestamps, status, comment IDs)
├─ app/
│  ├─ mod.rs                     # App state, Screen, ListState, Msg, Effect, pure update(), and action/overlay dispatch
│  ├─ runtime.rs                 # TerminalGuard, panic/signal hooks, file logging, async TEA event loop, $EDITOR suspension
│  ├─ terminal.rs                # ResilientBackend fullscreen wrapper, bounded Kitty keyboard probe, and $EDITOR suspend lifecycle
│  ├─ input.rs                   # Shared grapheme-aware TextInput (cursor, word ops, horizontal scroll window, paste)
│  ├─ keymap.rs                  # Context-aware Keymap table, [keys] override parser/validator, footer hints & help generator
│  ├─ detail.rs                  # Stacked DetailState, DetailTab, link navigation items, change highlight computation
│  ├─ board.rs                   # BoardState, column mapping, fuzzy/assignee filters, H/L card-move transition resolution
│  ├─ image_viewer.rs            # ImageViewerState and ZoomMode (Fit / 50%..400% zoom steps)
│  ├─ media_state.rs             # In-memory decoded image store and encoded protocol caches for inline/thumb/viewer targets
│  ├─ overlay.rs                 # Overlay enum and picker/step state models (Transition, EditField, CreateIssue, BoardPicker, Help, Confirm)
│  ├─ composer.rs                # ComposerOverlay state (ratatui-textarea, @ mention popup, preview toggle, dirty check, $EDITOR cmd)
│  ├─ palette.rs                 # PaletteOverlay state, command parser, issue-key detector, and fuzzy action/recent matcher
│  ├─ panels.rs                  # Resizable split-panel state (List & Detail Overview), ratio/min-width clamping, visibility toggles, and scroll remapping
│  ├─ profile.rs                 # ProfilePickerState, AddProfileFormState, field validation, and fuzzy profile matching
│  ├─ status_filter.rs           # StatusPickerOverlay state, quote-aware JQL status combination/escaping, and base-query restriction check
│  └─ upload.rs                  # UploadAttachmentOverlay state and live filesystem Tab path completion
└─ ui/
   ├─ mod.rs                     # Top-level pure ui::view() dispatcher (offline banner, active screen, overlay, footer)
   ├─ theme.rs                   # Dark & Light (RGB/xterm-256/ANSI-16) Theme tokens, ColorDepth detection, xterm-256 mapper
   ├─ layout.rs                  # Grapheme/unicode-width-safe truncation, wrapping, text_input_spans, themed textarea & modal clear helpers
   ├─ link_picker.rs             # Rich-text hyperlink picker modal overlay (`f` / `:link`) with control-char escaping
   ├─ footer.rs                  # Footer status bar, keymap hints, active mode badges, and auto-expiring toasts
   ├─ list.rs                    # Issue list screen (breadcrumbs, filter pills, JQL bar, fuzzy input, responsive table)
   ├─ preview.rs                 # Responsive List | Preview split pane rendered when width >= preview_min_width
   ├─ board.rs                   # Kanban / Scrum board columns, cards, WIP badges, h-scroll, and board picker modal
   ├─ form.rs                    # Generic dynamic FormState + widgets for transitions, editmeta, and createmeta modals
   ├─ palette.rs                 # Command palette modal renderer (MATCHING ACTIONS + RECENT ISSUES)
   ├─ profile.rs                 # Shared header profile chip helper, Profile Picker modal, and Add Profile form renderer
   ├─ status_picker.rs           # Multi-select workflow status filter modal renderer (`s` / `:status`)
   ├─ help.rs                    # Scrollable ? keyboard help overlay and config validation warnings renderer
   ├─ image_viewer.rs            # Full-screen attachment Image Viewer screen with gallery strip and zoom indicator
   ├─ upload.rs                  # Local file upload modal renderer with completion candidates
   └─ detail/
      ├─ mod.rs                  # Stacked Detail screen shell (breadcrumb, tab strip, metadata card, tab dispatch)
      ├─ overview.rs             # Overview tab (rich description, recent comments, wide-mode sidebars) shared with preview
      ├─ comments.rs             # Paginated Comments timeline tab with NEW badges and lazy inline image slots
      ├─ attachments.rs          # Attachments metadata table and side thumbnail preview pane
      ├─ links.rs                # Parent, subtasks, and issue links table
      ├─ composer.rs             # Comment/description composer panel, @ mention popup, live preview, and confirm modal
      └─ inline_media.rs         # Shared scrollable rich-text layout and fixed-height inline SlicedImage geometry
```

---

## 6. Backends — Jira Cloud vs Data Center / Server

Both backends implement `#[async_trait] pub trait JiraBackend: Send + Sync` (`src/backend/mod.rs`) on top of `HttpClient` (`src/backend/http.rs`):

- **HTTP transport**: rustls TLS, gzip, 30 s default timeout, up to 10 redirects for attachment bytes, `Semaphore(4)` max in-flight concurrency, and exponential backoff with jitter on HTTP `429` (honouring numeric or HTTP-date `Retry-After`) and `503` (up to 4 retries). `Authorization` and `Cookie` headers are always redacted in tracing logs; `SecretString` prints `<redacted>` in `Debug`.
- **Auto-detection**: `deployment = "auto"` calls `GET /rest/api/2/serverInfo` and checks `deploymentType == "Cloud"`. If `serverInfo` fails due to a network error and the local SQLite cache holds a previous `DeploymentType`, startup falls back to the cached deployment and enters offline mode.
- **Validation errors**: HTTP 4xx JSON responses with `errorMessages` / `errors` map to `BackendError::JiraValidation` so forms display server errors inline against the offending field.

| Concern | Jira Cloud (`CloudBackend`) | Jira Data Center / Server (`DcBackend`) |
|---|---|---|
| Detection | `GET /rest/api/2/serverInfo` → `deploymentType == "Cloud"` | Any non-Cloud `deploymentType` (`Server`, `DataCenter`, etc.) |
| Auth (`auth = auto\|basic\|bearer`) | HTTP Basic `email:token` (`auto` selects Basic when `email`/`username` set) | Bearer PAT (`Authorization: Bearer <pat>`) or Basic `username:password` |
| Core REST prefix | `/rest/api/3` | `/rest/api/2` |
| Current user | `GET /rest/api/3/myself` | `GET /rest/api/2/myself` |
| JQL search & pagination | `POST /rest/api/3/search/jql` (`nextPageToken` / `isLast` → `PageCursor::Token`) | `POST /rest/api/2/search` (`startAt` / `maxResults` / `total` → `PageCursor::Offset`) |
| Issue detail & fields | `GET /rest/api/3/issue/{key}?fields=…` (`issue` + targeted `issue_fields`) | `GET /rest/api/2/issue/{key}?fields=…` (`issue` + targeted `issue_fields`) |
| Comments CRUD | `GET/POST /rest/api/3/issue/{key}/comment`, `GET/PUT/DELETE …/{id}` (offset pagination) | `GET/POST /rest/api/2/issue/{key}/comment`, `GET/PUT/DELETE …/{id}` (offset pagination) |
| Rich text (read) | ADF JSON parsed via `doc::adf::parse_adf` | Wiki markup string parsed via `doc::wiki::parse_wiki` |
| Rich text (write) | Markdown → ADF JSON (`doc::compose::markdown_to_adf`) | Markdown → wiki markup (`doc::compose::markdown_to_wiki`) |
| User identifier | `accountId` | `name` (username) / `key` |
| Mentions | ADF `mention` node `{ id: accountId, text: "@Name" }` | Wiki `[~username]` token |
| Assignable users | `GET /rest/api/3/user/assignable/search?issueKey=\|project=&query=` | `GET /rest/api/2/user/assignable/search?issueKey=\|project=&username=` |
| Transitions | `GET/POST /rest/api/3/issue/{key}/transitions?expand=transitions.fields` | `GET/POST /rest/api/2/issue/{key}/transitions?expand=transitions.fields` |
| Workflow statuses | `GET /rest/api/3/project/{key}/statuses` or `GET /rest/api/3/status` | `GET /rest/api/2/project/{key}/statuses` or `GET /rest/api/2/status` |
| Edit metadata & update | `GET /rest/api/3/issue/{key}/editmeta`, `PUT /rest/api/3/issue/{key}` | `GET /rest/api/2/issue/{key}/editmeta`, `PUT /rest/api/2/issue/{key}` |
| Create metadata & issue | `GET /rest/api/3/issue/createmeta/{proj}/issuetypes[/{id}]`, `POST /rest/api/3/issue` | `GET /rest/api/2/issue/createmeta/{proj}/issuetypes[/{id}]`, `POST /rest/api/2/issue` |
| Attachments download | `GET <attachment.content_url>` following redirects | Same (`/secure/attachment/{id}/{name}`) |
| Attachments upload | `POST /rest/api/3/issue/{key}/attachments` (RFC 7578 multipart, `X-Atlassian-Token: no-check`) | `POST /rest/api/2/issue/{key}/attachments` (same framing & header) |
| Agile board API | `/rest/agile/1.0/board`, `/board/{id}/configuration`, `/board/{id}/sprint?state=active`, `/board/{id}/issue`, `/sprint/{id}/issue` | Identical (`/rest/agile/1.0`, Kanban HTTP 400 on `/sprint` maps cleanly to `Ok(None)`) |

---

## 7. Rich-Text Doc Model, Parsers, Renderer & Composer

- **Backend-neutral AST (`src/domain/doc.rs`)**:
  - `Doc { blocks: Vec<BlockNode> }`.
  - `BlockNode`: `Paragraph`, `Heading { level, content }`, `List { ordered, start, items }` (with optional `ListItem::checked` for task lists), `Code { lang, text }`, `Quote`, `Panel { kind, title, blocks }`, `Table { rows }`, `Rule`, `Image { filename, alt, width, height }`, `Unsupported { name, text }`.
  - `Inline`: `Text { text, marks }` (`strong`, `em`, `code`, `strike`, `underline`, `sup`, `sub`, `text_color`), `Mention { id, display }`, `Link { text, url, marks }`, `Emoji { short_name, text }`, `Status { text, color }`, `Date { timestamp }`, `HardBreak`.
- **ADF parser (`src/doc/adf.rs`)**: Converts Jira Cloud ADF JSON into `Doc` with recursion depth capped at 64. Handles `mediaSingle`/`mediaGroup`/`media` (preferring `attrs.alt` or `__fileName` over Media-Services UUIDs), `taskList`, `expand`, `inlineCard`, and epoch-ms dates. Unknown or malformed nodes degrade to `BlockNode::Unsupported` (preserving child text) and never panic.
- **Wiki parser (`src/doc/wiki.rs`)**: Converts Jira Data Center / Server wiki markup (`h1.`–`h6.`, `*bold*`, `_italic_`, `{{mono}}`, `-strike-`, `+underline+`, `^sup^`/`~sub~`, `{color:...}`, nested `*`/`#`/`-` lists, `{code}`/`{noformat}`, `{quote}`/`bq.`, `{panel}`/`{info}`/`{note}`/`{warning}`/`{tip}`, `||`/`|` tables, `[label|url]`, `[~user]`, `!image.png|...!`, `----`, and unknown macros) into the same `Doc` AST.
- **Renderer (`src/doc/render.rs`)**: `render_doc(doc, width, theme) -> Vec<RenderedBlock>` produces styled ratatui lines, bordered code/quote/panel blocks, proportional column-wrapped tables, horizontal rules, and fixed-height image slots. Wrapping uses `unicode-segmentation` grapheme clusters and `unicode-width` so Vietnamese diacritics, CJK characters, and emoji never break layout alignment.
- **Composer & lossless editing (`src/doc/compose.rs`, `src/doc/lossless.rs`)**: Uses `pulldown-cmark` to convert user Markdown + `@[Display Name](id)` tokens into Cloud ADF JSON or DC wiki markup (leaving emails, inline code, and fenced code blocks untouched). For editing existing descriptions and comments, `RichTextEditSession` retains the freshly fetched raw Jira payload: Data Center edits the raw wiki string directly with no Markdown round-trip, while Cloud preserves untouched top-level ADF blocks byte-for-byte, projects unrepresentable blocks and inline nodes (tables, panels, media, expands, layouts, embeds, task lists, unknown nodes, inline status/date/emoji/cards/unsupported marks) into short collision-free `{{kind#N: label}}` placeholder tokens restored verbatim even when moved or next to edited text, keeps user-typed look-alikes as literal text, asks for confirmation naming removed items when placeholders are deleted, skips `PUT` when unchanged, verifies the server version before saving to prevent overwriting concurrent edits, and refuses to fall back to lossy conversion (offering `o` to open in browser). `preview_doc` renders the true lossless ADF or raw wiki preview.
- **Link extraction & safety (`src/doc/links.rs`, `src/app/runtime.rs`)**: `extract_issue_links` walks the backend-neutral `Doc` AST (paragraphs, headings, nested lists, tables, panels, quotes) across description and loaded comments in reading order, collecting inline links, smart/inline/block cards, and bare URLs (stripping trailing punctuation while preserving balanced parentheses), excluding attachments (`BlockNode::Image`, wiki `^file`) and mentions (`Inline::Mention`, wiki `~user`), resolving relative/site-root URLs against the profile's `base_url`, and deduplicating by resolved URL. Untrusted text is escaped via `escape_control_chars`, and `validate_openable_url` / `open_url_in_browser_with` only launch `http`, `https`, and `mailto` URLs passed directly as process arguments (never through a shell), refusing all other schemes or control characters with an error toast.

---

## 8. Images & Media Pipeline

- **Startup protocol detection (`src/media/protocol.rs`)**:
  - Runs `Picker::from_query_stdio_with_options` after entering raw mode and before entering the alternate screen, bounded by a **400 ms** timeout (`PICKER_QUERY_TIMEOUT_MS`) with `text_sizing_protocol = false` and `terminal_background_color_osc = false` so no extra `CSI 6n` or `OSC 11` queries are emitted.
  - Supports `[ui].image_protocol = "auto" | "kitty" | "iterm2" | "sixel" | "halfblocks" | "off"`.
  - On timeout, error, silent default response, `0x0` cell size, or non-TTY stdio, logs a warning and falls back to Unicode half-blocks with a `8x16` default cell font size (`fallback_halfblocks_picker()`).
  - Detects `$TMUX` (and `picker.tmux_detected()`); when `auto` falls back to half-blocks inside tmux, shows a one-time toast recommending `set -g allow-passthrough on`.
- **Filename mapping (`src/media/index.rs`)**:
  - Cloud ADF `media.attrs.id` is an internal Media-Services UUID rather than the REST attachment ID, while DC wiki uses `!filename.png|...!`. `AttachmentIndex` unifies both by resolving references in order: exact filename → case-insensitive filename → URL/path basename → attachment ID → image appearance-order fallback.
- **Lazy loading, colour-depth quantization & off-thread encoding (`src/app/media_state.rs`, `src/ui/detail/inline_media.rs`, `src/media/mod.rs`, `src/media/halfblocks.rs`)**:
  - `plan_visible_media_effects` inspects the active viewport (plus `LAZY_LOOKAHEAD_ROWS` prefetch) during `update()` so only visible inline images, thumbnails, or viewer images trigger downloads and `spawn_blocking` decode/encode jobs.
  - Native graphics protocols (`Kitty`, `iTerm2`, `Sixel`) and truecolor half-blocks use `ratatui-image` directly (`InlineImageProtocol::Native` / `FixedImageProtocol::Native`, using `SlicedProtocol` for inline scroll clipping). On Detail Overview panel or terminal resize, encoded protocols are evicted and re-planned for the new canvas dimensions, and native graphics emit a Kitty delete-all (`a=d,d=A`, tmux-wrapped when inside tmux) plus `terminal.clear()` before redraw so no stale Kitty/Sixel images linger.
  - For half-blocks, transparent PNGs are alpha-composited onto the active theme's `canvas_bg_rgb()` (and live `:theme` switches re-encode visible half-block images). On non-truecolor terminals (`ColorDepth::Indexed256` or `ColorDepth::Ansi16`), every half-block cell is pre-quantized at encode time into a cached `QuantizedHalfblocks` cell grid via `quantize_color_for_depth` so inline, comment, thumbnail, and viewer renders emit zero 24-bit RGB escapes while keeping scrolling smooth. Half-block captions and the viewer footer surface short `o` open hints for viewing the full-resolution image in the OS app.
- **On-disk LRU cache (`src/media/cache.rs`)**:
  - Stored at `<platform cache dir>/jtui/attachments/{site-hash}/{id}` (16-hex FNV-1a site hash, sanitized attachment ID, atomic temp-file write, mtime touch on hit).
  - Evicts least-recently-used files by mtime to stay within `[ui].image_cache_max_mb` (default `500` MB).
- **Clipboard image paste (`src/media/clipboard.rs`)**:
  - In the composer, `Ctrl+V` reads raster image data via `arboard`, encodes a PNG in a private temporary directory (`pasted-YYYYMMDD-HHMMSS.png`), uploads it via `JiraBackend::upload`, cleans up the temp file, and inserts `![filename](filename)`.

---

## 9. Configuration Schema

Location: `--config <PATH>`, otherwise `$XDG_CONFIG_HOME/jtui/config.toml`, otherwise `~/.config/jtui/config.toml` (honoured on both Linux and macOS). If missing at startup, `run_first_run_setup` writes a starter file via plain stdin prompts without ever storing secrets.

```toml
default_profile = "work"

[profiles.work]
base_url = "https://your-site.atlassian.net"   # required
email = "alice@example.com"                    # Cloud Basic auth identity
username = "alice"                             # optional DC Basic auth identity
auth = "auto"                                  # auto | basic | bearer
token_env = "JIRA_API_TOKEN"                   # env var holding API token / PAT
token_command = "security find-generic-password -s jtui -w"  # fallback shell command
default_project = "PROJ"                       # optional default project key
board_id = 42                                  # optional default Agile board ID
deployment = "auto"                            # auto | cloud | datacenter (aliases: dc, server)

[[profiles.work.filters]]
name = "My issues"
jql = "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"

[[profiles.work.templates]]
name = "Bug report"
issuetype = "Bug"                              # alias: issue_type
summary_prefix = "[Bug] "                      # alias: summary
description = "## Steps to reproduce\n..."

[ui]
image_protocol = "auto"                        # auto | kitty | iterm2 | sixel | halfblocks | off
image_cache_max_mb = 500                       # LRU disk cache cap in MB
preview_min_width = 160                        # min columns for List | Preview split
list_split = 58                                # default List left-panel width % (30..=85)
detail_split = 65                              # default Detail Overview left-panel width % (30..=85)
theme = "dark"                                 # dark | light

[keys]
"ctrl+k" = "palette"                           # unscoped override
"list.r" = "refresh"                           # scoped: global.|list.|detail.|board.|image_viewer.
```

---

## 10. Local SQLite Cache & Change Highlights

- **Storage (`src/cache/mod.rs`)**: One bundled SQLite database per profile/site at `<platform cache dir>/jtui/cache/<profile>-<site-hash>.sqlite` configured with WAL mode and `busy_timeout`, wrapped in `Mutex<Connection>` and persisted off the UI thread via `spawn_blocking`.
- **Schema (`src/cache/migrations.rs`, `SCHEMA_VERSION = 3`)**:
  - `profile_meta`: `deployment_type`, `current_user`, `last_synced_at`.
  - `issues`: serialized `Issue` JSON, `updated`, `is_full`, `cached_at`. `merge_summary_into_full` guarantees list search summaries never overwrite cached full descriptions, attachments, subtasks, or links.
  - `search_results`: ordered issue key lists per normalized JQL query (`normalize_jql_key`), plus `total` and `is_last`.
  - `comments` + `comment_meta`: ordered per-issue comments and total counts.
  - `last_seen`: per-issue `seen_at`, `last_updated`, `last_status`, `last_comment_count`, `seen_comment_ids_json`.
  - `panel_layout`: single-row per-profile persisted split ratios (`list_split`, `detail_split`) and right-panel visibility overrides (`list_visible`, `detail_visible`), hydrated at startup without touching `config.toml`.
  - Forward migrations run automatically via `PRAGMA user_version` (`v0 → v1 → v2 → v3`); opening a database with a newer schema version returns `CacheError::UnsupportedSchemaVersion`.
- **Offline-first startup & refresh**: `main.rs` hydrates `App` synchronously from SQLite before drawing frame 1 (active filter rows, saved filter counts plus the built-in `"Mine · all statuses"` query, `current_user`, up to 500 cached full issues, comments, and `last_seen`), then refreshes in the background. On connectivity errors (`BackendError::is_network_error()`), `ui::view` displays a top `OFFLINE` banner while allowing cached browsing and filter switching.
- **Change highlights (`src/cache/changes.rs`)**: Compares current issue timestamps (timezone-aware), status, and comment IDs against `last_seen`. Unread changes show `●` dots on List and status-transition banners + `NEW` comment badges on Detail; opening an issue snapshots `previous_seen` for the session while updating `last_seen` so returning to List clears the dot.

---

## 11. Testing Strategy

All automated tests run strictly offline — no test or example ever contacts a live Jira instance or reads real credentials.

- **Fixtures (`tests/fixtures/`)**: Handcrafted, anonymised JSON fixtures under `tests/fixtures/cloud/` and `tests/fixtures/dc/` (fake keys `PROJ-1042`, fake users Alice/Bob/Minh/Lan), plus `tests/fixtures/probe.png` used by media, upload, and `examples/image_demo.rs` tests.
- **Unit tests**: Co-located in `src/` modules for config, parsers (`adf`, `wiki`, `compose`, `render`), keymap/palette, form validation/serialization, `AttachmentIndex`, LRU disk cache, protocol fallback, terminal resilience, and SQLite change detection.
- **HTTP integration tests (`tests/backend_wiremock.rs`)**: `wiremock` suites exercising both Cloud and Data Center endpoints, auth headers, `429 Retry-After` / `503` retries, redirects, multipart upload framing, Agile board APIs, validation errors, and offline startup fallback.
- **UI & Doc snapshot tests (`tests/*_snapshot.rs`, `tests/*.rs`, `tests/snapshots/*.snap`)**: `insta` snapshots rendered via `ratatui::backend::TestBackend` across screens, overlays, dark/light themes, responsive splits, and ADF/wiki fixtures at 60/100/140 columns, plus a 400-case fuzz-like random JSON non-panic test for `parse_adf`.
- **Packaging verification (`tests/packaging.rs`)**: Validates `Cargo.toml` metadata, `dist-workspace.toml`, `.github/workflows/{ci,release}.yml`, Homebrew formula alignment, and release docs.
- **Manual terminal matrix (pre-release)**: Smoke-test the release binary (and `cargo run --example image_demo`) across:
  - iTerm2 (native iTerm2 image protocol)
  - Kitty / Ghostty (native Kitty graphics protocol)
  - WezTerm (auto-detected graphics protocol)
  - macOS Terminal.app / Alacritty (Unicode half-blocks fallback)
  - `tmux` (both default half-blocks fallback hint and `set -g allow-passthrough on`)

---

## 12. Known Limitations

- **Jira Cloud inline pasted images (`Ctrl+V`)**: Jira Cloud's public REST attachment upload endpoint (`POST /rest/api/3/issue/{key}/attachments`) returns a numeric attachment ID rather than the internal Media-Services UUID required by ADF `mediaSingle` nodes. On Cloud, `Ctrl+V` uploads the PNG attachment and inserts a `[Attachment: filename]` text reference; Jira Data Center / Server inserts native `!filename|thumbnail!` wiki markup.
- **Image paste during issue creation**: Pasting clipboard images inside the create-issue description composer (`ComposerTarget::IssueDescription`) is disabled until after creation because Jira requires an existing issue key before uploading attachments.
- **Kanban / Scrum board**: Board view is swimlane-free, and board configuration / sprint issues are fetched live on `B` / `:board` (not SQLite-cached offline like List, Detail, and Comments). Selecting a board in the interactive picker applies only to the running session (persist via `board_id = <id>` in `config.toml`).
- **Live session overrides**: `:theme dark|light|toggle` updates the active session in memory without rewriting `config.toml` on disk.
- **Issue templates**: `[[profiles.<name>.templates]]` pre-fills `issuetype`, `summary_prefix`, and `description`; arbitrary custom fields are not pre-filled by templates.
- **Own-comment edit/delete targeting**: On the Detail Comments tab, `e` (edit) and `d` (delete) target the current user's most recent comment rather than an arbitrary selected comment.
- **Detail bottom-jump scroll (`G`)**: Jumping to the bottom of Overview/Comments uses a `usize::MAX` sentinel clamped during `view()`; pressing `k` immediately afterward resets scroll to the top (`0`).
- **Image Viewer zoom panning**: Zoomed views (`50%`–`400%`) center the magnified crop without interactive `hjkl` panning.
- **`ratatui-image` fallback font sizing**: `ratatui-image` 12.0 only exposes custom fallback cell sizing via the deprecated `Picker::from_fontsize` constructor (`Picker::halfblocks` hardcodes `10x20`), so `fallback_halfblocks_picker()` carries a documented `#[allow(deprecated)]` while immediately forcing `ProtocolType::Halfblocks`.
