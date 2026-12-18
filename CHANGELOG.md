# Changelog

All notable changes to `jtui` will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-18

Initial release of `jtui`, a standalone terminal UI client for Jira Cloud and Jira Data Center / Server.

### Added

- **Windows build**: release archives and a PowerShell installer for `x86_64-pc-windows-msvc`, Windows in the CI test matrix, and `notepad` as the fallback external editor on Windows when `$VISUAL`/`$EDITOR` are unset.
- **Release packaging**: canonical `cargo-dist` 0.31 release workflow (GitHub Releases + shell and PowerShell installers); Homebrew tap publishing is switched off until the tap repository and its token exist.
- **Live profile switching & in-app "Add profile" form (`P` / `:profile`)**:
  - Added an always-visible active profile chip (`⇄ <profile>`, appending the site host when space permits and truncating/dropping only the host on narrow terminals — never the profile name) and `P profile` hint across List, Detail, Board, and Image Viewer headers, plus `[keys]` override support under `profile_switch` and `?` help entries.
  - Added the `P` Profile Switcher overlay (`src/app/profile.rs`, `src/ui/profile.rs`) listing every `[profiles.*]` entry with `●` active indicator, `default` tag, deployment badge (Cloud/DC), host, and default project; supports `j`/`k`/arrows, type-to-filter, `Enter` to switch, `d` to set `default_profile`, `a` or the `"＋ Add profile…"` row to create a profile, and `Esc` to close.
  - Added the `:profile` / `:profile <name>` command palette command and `"Switch profile…"` palette entry with fuzzy profile-name completion (`Tab` / `Enter`).
  - Implemented live profile switching with full isolation (`RuntimeSession` + `App::profile_gen` generation tagging): resolves the target profile's token first (staying on the current profile with an inline error and `export` guidance if missing, never logging or echoing secrets), re-detects Cloud/DC, opens the target profile's own SQLite cache and attachment cache, hydrates its saved filters, templates, panel layout, and last-seen state, resets navigation to List, cancels/drops any stale in-flight tasks/responses from the previous profile so neither requests nor cache writes ever cross profiles, prompts to discard dirty composer/edit/description drafts first, shows a no-op toast when choosing the already active profile, and logs the switch (`profile` + `deployment`, no secrets).
  - Added an in-app "Add profile" form reusing grapheme-aware `TextInput` controls with validation (`[a-z0-9_-]` unique name, HTTPS base URL, deployment/auth toggles defaulting Cloud→Basic and DC→PAT PAT, `token_env` or `token_command`, optional default project and board ID), live "Test connection" (`serverInfo` + `myself`), format-preserving `toml_edit` appends (with two starter filters) and `default_profile` rewrites leaving existing comments, ordering, and other profiles byte-identical, atomic temp-file + rename writes with a one-time `config.toml.bak` backup, and an offer to switch immediately after saving.
- **Resizable split panels on List and Detail Overview (`<` / `>` / `=` / `z` and `:panels`)**:
  - Added independent split-panel state (`src/app/panels.rs`) for Issue List (`table | preview`, default `58/42`) and Detail Overview (`description | attachments + links`, default `65/35`) with `>` (+5% left), `<` (-5% left), `=` (reset to configured default), and `z` (hide/show right panel so the left panel uses the full width), with no mouse capture so native terminal selection and `Cmd+click` continue to work.
  - Clamped ratios to `30`–`85%` while enforcing a `28`-column minimum usable width on both panels (`>= 56` cols total), showing short toasts with the new ratio (e.g. `"Panels 70 / 30"`) or explaining why a narrow/hidden single-column layout cannot be resized; `z` can also reveal the preview below `preview_min_width` whenever both panels fit (and triggers preview loading automatically).
  - Persisted per-profile panel ratios and right-panel visibility in the local SQLite store via a `v2 → v3` schema migration (`panel_layout` table) without ever rewriting `config.toml`; added optional `[ui]` defaults `list_split = 58` and `detail_split = 65` with validation, clamping, and startup warnings for out-of-range values.
  - Re-wrapped rich text and preserved Detail Overview scroll position near the same text content on panel or terminal resize (`remap_scroll_for_resize`), re-fitted inline image protocols to the updated pane width, and cleared stale Kitty (`a=d,d=A`, tmux-passthrough aware) and Sixel/iTerm2 terminal graphics before redraw.
  - Added `[keys]` action names (`panel_wider`, `panel_narrower`, `panel_reset`, `panel_toggle`), the `:panels <left %>|reset|toggle` command palette action, `?` help entries, and `</>/z panels` footer hints where width permits.
- **New truecolor light theme with automatic colour-depth adaptation**:
  - Replaced the raw ANSI-only `Theme::light()` with a full-frame cool-paper truecolor light palette (`#f5f7fc` canvas, `#ffffff` raised modal surface, `#d9ecfd` selected row, `#1f2540` text, `#565e7d` muted, `#3b4366` table header, `#c3c9dd` border, `#2a56c6` focused border/accent/mention, `#0a6a8f` info/in-progress/link, `#35691c` success/done, `#855000` warning/review, `#b8213f` error, `#7338bd` epic/note, `#943c08` code, `#ffffff` on `#2a56c6` brand badge & chips, `#ffffff` on `#35691c` `NEW` badge, and `#1f2540` on `#ffd479` offline banner) meeting WCAG AA (≥ 4.5:1) for all text-bearing tokens and badges and WCAG AAA (≥ 7:1) for primary text across both RGB and xterm-256 modes.
  - Reused the `ColorDepth` detection and `rgb_to_color_for_depth` mapping for light mode (`Theme::light_for_depth`): RGB and xterm-256 paint full-frame backgrounds and modal surfaces and composite transparent PNGs in half-block mode onto the light canvas, while ANSI-16 keeps the terminal's own background and avoids any bare `Black` or `White` foreground without an explicit background.
  - Added `Theme::text_cursor()`, `Theme::text_selection()`, and shared `render_themed_textarea` (`src/ui/layout.rs`) so cursors and text selections in single-line inputs, the comment/description composer, and dynamic form textareas stay clearly visible on both dark and light themes without leaking `ratatui-textarea`'s default ANSI `LightBlue` selection; preserved selected-row plain-text legibility on List, Attachments, and Links tables and verified live `:theme dark|light|toggle` switching across List, Detail, Board, Image Viewer, and open modals while keeping the dark theme unchanged.
- **Server-side issue list status filter (`s` / `:status`)**:
  - Added the `s` (`filter_status`) shortcut on the Issue List screen and `:status`, `:status <name>` (fuzzy match), and `:status clear` command palette commands, configurable via `[keys]`, listed in `?` help, and shown in the List footer hints when width permits.
  - Added a multi-select workflow status picker modal (`src/app/status_filter.rs`, `src/ui/status_picker.rs`) grouped and colour-coded by `StatusCategory`, with fuzzy typing, `Space` toggle, `Enter` apply, `Ctrl+X` clear all, `Esc` clear/cancel, `Ctrl+R`/`r` retry, loading/error states, and automatic fallback to statuses extracted from loaded issues when offline or when Jira fails.
  - Added `JiraBackend::statuses` across Jira Cloud (`/rest/api/3/project/{key}/statuses` when `default_project` is set, else `/rest/api/3/status`) and Jira Data Center / Server (`/rest/api/2/project/{key}/statuses` or `/rest/api/2/status`), deduplicating statuses by name and caching them for the session only (never written to `config.toml`).
  - Combined active status filters server-side with any active saved filter, `m` Mine toggle, or custom JQL as `(<predicate>) AND status in ("A", "B") <ORDER BY ...>` (handling empty queries, `ORDER BY`-only queries, lowercase `order by`, `ORDER BY` inside quoted strings, and escaping quotes/backslashes in status names), keeping `J` bound to the base query, keeping saved filter / Mine pills highlighted without overwriting their unfiltered counts, displaying active status chips with a clear hint directly beneath the JQL bar, and suggesting `m` for all statuses when an empty result conflicts with a base filter restricting status or resolution.
- **Real cursor, horizontal scrolling, bracketed paste, and rejected-JQL recovery in every single-line input**:
  - Replaced all ad-hoc `String` single-line input buffers (JQL bar, list/board fuzzy filters, command palette, transition/field/issue-type/board/link pickers, create-issue project prompt, upload path, and dynamic form text/number/date/filter/user-picker fields) with one shared grapheme-aware `TextInput` (`src/app/input.rs`) and unified `text_input_spans` renderer (`src/ui/layout.rs`), removing duplicate edit helpers.
  - Added full single-line cursor navigation and editing: `Left`/`Right`, `Home`/`End`, `Ctrl+A`/`Ctrl+E`, `Cmd+Left`/`Cmd+Right`, `Alt+Left`/`Alt+Right` and `Alt+B`/`Alt+F` by word, `Backspace`, `Delete`, `Ctrl+W` and `Alt+Backspace` previous-word delete, `Ctrl+U` delete-to-start, and `Ctrl+K` delete-to-end, while preserving context-specific bindings (`Ctrl+K` previous in palette/pickers/upload, `Ctrl+E` description composer in Create Issue form, `Home`/`End` first/last link in Link Picker, and cursor-aware `Ctrl+W` path-segment deletion in Upload Attachment).
  - Rendered the cursor at its real grapheme position (`Modifier::REVERSED` on the active grapheme cluster, `"█"` at end) with horizontal `"…"` scrolling that always keeps the cursor visible for ASCII, Vietnamese NFC/NFD, CJK, and emoji.
  - Enabled terminal bracketed paste (`EnableBracketedPaste` / `DisableBracketedPaste`) across startup, normal exit, panic restore, and `$EDITOR` suspend, routing `Event::Paste` through `Msg::Paste` to insert at the cursor (with newlines converted to spaces in single-line inputs) without ever triggering key bindings.
  - Preserved rejected JQL drafts when Jira rejects a query: `J` opens at the end of the active JQL normally, or reopens the rejected draft with a persistent inline error banner beneath the JQL bar so the user can fix it in place; updated JQL bar and filter hints to show cursor keys where width permits.
- **Lossless description & comment editing, full description composer, and live field pre-fill**:
  - Routed issue description editing (`e` → Description and `:edit description` from List, Detail, or Board) to the full multi-line `ratatui-textarea` composer with cursor starting at the top, live viewport scrolling, arrows/Home/End/Ctrl+Home/Ctrl+End/PageUp/PageDown, Vietnamese/CJK/emoji word+glyph wrapping at `80x24` and wide sizes, live rendered preview (`Ctrl+P`), `@` mentions, `$EDITOR` handoff (`Ctrl+E`), and dirty-discard confirmation.
  - Upgraded all other multi-line form textareas (`FormTextarea` in `src/ui/form.rs`) to `ratatui-textarea` with a real visible cursor, arrow/Home/End/paging movement, and auto-scrolling following the cursor.
  - Added lossless editing sessions (`src/doc/lossless.rs`) for both descriptions and comments: Data Center edits raw Jira wiki markup directly with zero Markdown conversion; Jira Cloud preserves untouched top-level ADF blocks byte-for-byte (including attrs and unknown nodes) and represents non-Markdown blocks and inline nodes (tables, panels, media, expands, layouts, embeds, task lists, unknown nodes, inline status/date/emoji/cards/unsupported marks) as short collision-free `{{kind#N: label}}` placeholder tokens restored verbatim even when moved or next to edited text, while keeping user-typed token look-alikes as literal text.
  - Added confirmation dialogs naming removed items (`"removes 1 table, 2 images"`) whenever placeholders are deleted, skipped `PUT` when nothing changed, added pre-save server-version conflict verification (fetching fresh descriptions/comments before editing and again before `PUT`, preserving the draft on conflict or `PUT` failure), and blocked lossy fallback with a clear refusal offering `o` to open in the browser.
  - Added fresh field value pre-fill (`GET .../issue/{key}?fields=<field>`) with a loading spinner before opening any single-field edit form (including `duedate` and custom fields), rejecting load failures and unsupported Jira field types cleanly without ever saving a blank over an existing value.
- **Open links from issue description and comments (`f` / `:link`)**:
  - Added a pure backend-neutral `Doc` link extractor (`src/doc/links.rs`) collecting inline links, ADF/wiki smart cards, and bare URLs (stripping trailing sentence punctuation while preserving balanced parentheses) across descriptions, comments, lists, tables, panels, and quotes, deduplicated by resolved URL in reading order while excluding attachments and mentions.
  - Added the `f` (`open_link`) shortcut on the Detail screen, the `:link` command palette entry, `[keys]` override support, `?` help entries, and the Detail footer hint when width permits; opens a fuzzy-filterable Link Picker modal showing link text, URL, and origin (`Description` or `Comment · @handle`), supporting `Enter` to open, `Ctrl+Y` to copy the URL, and `Esc` to clear/close.
  - Shows the picker even when only a single link is present, shows an info toast when no links exist, and keeps selection anchored on the same URL if comments or full issue details finish loading while the picker is open.
  - Hardened untrusted URL handling: resolves relative/site-root links against the profile's `base_url`, escapes all control characters in display and toast output, passes URLs strictly as direct process arguments without a shell (including `rundll32 url.dll,FileProtocolHandler` on Windows), and allows only `http`, `https`, and `mailto` URLs to open while still listing other schemes and refusing them with an error toast.
- **macOS `Cmd+P` & Kitty keyboard protocol support**:
  - Added bounded, non-fatal Kitty keyboard protocol detection (`CSI ? u` + `CSI c` with a 200 ms timeout that drains Primary Device Attributes replies so silent terminals never stall and late replies never leak as typed keys), pushing only `KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES` when supported and popping it on every exit path (normal quit, error, panic hook, and around `$EDITOR` suspend).
  - Normalized `Cmd+P` (`KeyModifiers::SUPER` + `p`) to `Ctrl+P` in one central entry point so `Cmd+P` opens the Command Palette on List/Detail/Board/ImageViewer, toggles preview in the comment/description composer, and moves to the previous item in pickers, while `Ctrl+P` continues working on all platforms.
  - Guarded all text inputs (fuzzy filters, JQL bar, command palette, pickers, dynamic forms, `ratatui-textarea` composer, and attachment upload path) so `Cmd+<letter>` never inserts characters and unbound `Cmd` chords are ignored; normalized `BackTab` `SHIFT` so `Shift+Tab` and shifted symbols (`?`, `:`, `G`, `J`, `+`) behave identically with disambiguation enabled.
  - Extended `[keys]` chord parsing with `cmd+`, `command+`, and `super+` (rendered as `Cmd+` on macOS and `Super+` elsewhere; `meta+` stays an alias of `Alt+`).
  - Updated headers, palette title, composer hints, footer hints, and `?` help to show `Cmd+P` on macOS only when the keyboard enhancement protocol is active (and `Ctrl+P` otherwise), controlled via explicit `App::show_cmd_p_hint` state for cross-platform deterministic snapshots.
- **"Mine · all statuses" quick filter (`m` / `:mine`)**:
  - Added a built-in `m` toggle on the Issue List screen (and `:mine` command palette action from any screen) that queries `assignee = currentUser() ORDER BY updated DESC` (prefixed with `project = <KEY> AND ` when `default_project` is set) without any resolution or status filter, so Done/resolved issues assigned to you are immediately reachable on existing configs without editing `config.toml`.
  - Pressing `m` (or `:mine`) again restores whichever saved filter or custom JQL was active before; switching via `1`–`9`, `:filter`, `J`, or `:jql` leaves the mode cleanly.
  - Configurable via `[keys]` under the `toggle_mine` action name, shown in `?` help, the command palette, and the List footer hints.
  - Appended a fourth default saved filter `"All my issues"` (same JQL) to `default_filters` for newly generated configurations while keeping filters `1`–`3` in their existing order.
- **Refined dark theme with automatic colour-depth adaptation**:
  - Replaced raw ANSI dark theme colours with a calm blue-slate truecolor palette (`#1a1b26` canvas, `#24283b` raised modal surface, `#2b3352` selected row, `#c8d3f5` text, `#969fc7` muted, `#a9b4dd` table header, `#3b4261` border, `#7aa2f7` accent, plus distinct WCAG AA-verified colours for To Do / In Progress / Review / Done, issue types, priorities, panels, status pills, code, links, mentions, and badges).
  - Added pure, injectable terminal colour-depth detection (`COLORTERM` `truecolor`/`24bit` → RGB; `TERM` containing `256color` → nearest fixed xterm-256 palette index in `16..=255`; otherwise ANSI-16) so RGB escape sequences are never emitted to 256-colour or 16-colour terminals.
  - Fixed the dark-theme legibility bug where `muted` text disappeared against the `selected_row` highlight across RGB, xterm-256, and ANSI-16 modes while keeping semantic status, priority, and issue-type colours intact on selected rows.
  - Painted full-frame dark backgrounds and raised modal surfaces in RGB/256 modes (leaving ANSI-16 dark and Light themes on the terminal's own background), kept live `:theme dark|light|toggle` switching free of leftover colours, and preserved blockquote italic rendering when `theme.text` uses explicit RGB/256 foregrounds.
- **Readable half-block image fallback on non-truecolor terminals**:
  - Added encode-time half-block colour-depth quantization (`QuantizedHalfblocks` via `src/media/halfblocks.rs`) reusing the shared `rgb_to_color_for_depth` / `quantize_color_for_depth` conversion (with O(1) exact `rgb_to_xterm256` and nearest `rgb_to_ansi16`) so terminals without truecolor (such as macOS Terminal.app before macOS 26 with `TERM=xterm-256color` and no `COLORTERM`, or ANSI-16 terminals) never receive 24-bit RGB SGR escapes from inline images, comment images, attachment thumbnails, or the full-screen Image Viewer.
  - Composited transparent PNGs onto the active theme's canvas background (`Theme::canvas_bg_rgb()`) in half-block mode and automatically re-encoded cached half-block images when switching `:theme` live, while leaving Kitty, iTerm2, Sixel, and truecolor half-block outputs unchanged.
  - Added concise half-block guidance in inline image captions (`(i, then o to open)`), attachment thumbnail hints (`o open full`), and the Image Viewer footer (`Protocol: Halfblocks · o open full`) pointing users to the OS image viewer.
- **Backends & Authentication**:
  - Automatic Jira Cloud (REST v3 + ADF) and Jira Data Center / Server (REST v2 + Jira wiki markup) detection via `/rest/api/2/serverInfo`.
  - Basic (`email:token` / `username:password`) and personal access token (PAT) authentication via environment variables (`token_env`) or shell commands (`token_command`), with secret redaction in logs.
  - Automatic HTTP `429 Retry-After` and `503` exponential backoff with jitter and bounded request concurrency.
  - Multi-profile TOML configuration (`~/.config/jtui/config.toml`) and an interactive first-run setup prompt.
- **Issue List & Responsive Preview**:
  - Saved numbered JQL filters (`1`–`9`), inline JQL editing (`J`), local Unicode/diacritic-aware fuzzy filtering (`/`), scroll-to-end pagination, and status category badges.
  - Automatic side-by-side preview split when terminal width reaches `preview_min_width` (default `160` cols).
- **Stacked Issue Detail & Rich-Text Rendering**:
  - Breadcrumb navigation stack pushing linked issues and sub-tasks (`Enter` push, `Esc` pop).
  - Tabs for **Overview**, **Comments**, **Attachments**, and **Links & Subtasks**.
  - Unified rich-text `Doc` renderer supporting both Atlassian Document Format (ADF) and Jira wiki markup: headings, lists, task checkboxes, fenced code blocks, quotes, callout panels, proportional wrapped tables, mentions, links, status pills, and UTF-8/CJK/Vietnamese width-safe wrapping.
  - Open in OS browser (`o`) and copy issue key or browse URL (`y` / `Y`).
- **Inline Images, Attachments & Viewer**:
  - Terminal graphics protocol auto-detection (`Kitty`, `iTerm2`, `Sixel`, or Unicode half-blocks fallback) with one-time `tmux` passthrough guidance.
  - Lazy inline image loading in Overview and Comments, Attachments tab thumbnails, LRU disk cache, and full-screen gallery Image Viewer with zoom (`+`/`-`/`z`), OS open (`o`), and Save to Downloads (`s`).
  - Local file attachment uploads (`u` / `:upload`) with shell-style path completion and upload progress toasts.
- **Workflow Transitions, Editing & Creation**:
  - Fuzzy transition picker (`t` / `:move`) with dynamically generated forms for required and optional Jira fields (select, multi-select with tags, text, textarea, number, date/datetime, debounced user picker, optional Markdown note) and inline per-field validation error mapping.
  - Field editing via `editmeta` (`e` picker plus `a` assign, `p` priority, `l` labels, and palette `:edit` / `:assign` / `:priority` / `:label`).
  - Issue and sub-task creation via `createmeta` (`n` / `N` / `:new` / `:subtask`) with profile-configured `[[profiles.<name>.templates]]`.
- **Markdown Comment Composer**:
  - Inline multi-line editing (`c`) and external `$VISUAL` / `$EDITOR` round-trip (`Ctrl+E`), `@` assignable-user mention autocomplete, `Ctrl+V` clipboard image paste + upload, live rendered ADF / Wiki preview (`Ctrl+P`), and edit/delete (`e`/`d`) for your own comments.
- **Kanban / Scrum Board**:
  - Agile board view (`B` / `:board`) backed by `/rest/agile/1.0`, displaying board columns, WIP limits, active sprint remaining time, assignee filter chips (`w`), local fuzzy filter (`/`), board picker (`b`), and `H`/`L` card moves routed through Jira transitions.
- **Offline-First Local Cache & Change Highlights**:
  - Per-profile bundled SQLite cache hydrating List, Detail, Comments, and saved filter counts immediately at startup with background refresh and an `OFFLINE` banner on network failure.
  - "Changed since last seen" indicators (`●` dots on List, status-change banners and `NEW` comment badges on Detail).
- **Command Palette, Help & Themes**:
  - Fuzzy command palette (`:` / `Ctrl+P`) across actions and recent issues, dynamic `?` help overlay generated from the live keymap, configurable `[keys]` overrides with startup validation warnings, and built-in dark and light themes.
- **Packaging & CI**:
  - `cargo-dist` configuration and GitHub Actions release pipeline for macOS (`arm64`, `x86_64`) and Linux (`x86_64`, `arm64`) binaries, shell installer, and automated Homebrew tap publishing.
  - GitHub Actions CI workflow running `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, and release build verification on PRs.
  - Homebrew tap formula template (`packaging/homebrew/Formula/jtui.rb`) and release guide (`docs/RELEASING.md`).

### Fixed

- **Shifted symbol keys with the Kitty keyboard protocol (`>`, `<`, `?`, `:`, `+`, `_`, `@`, etc.)**:
  - Pushed `KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS` alongside `DISAMBIGUATE_ESCAPE_CODES` (same bounded 200 ms startup probe and push/pop lifecycle across normal exit, panic restore, and `$EDITOR` suspend) so terminals report layout-accurate shifted alternate keys (e.g. `CSI 46:62;2u` → `>`).
  - Normalized `Shift` + base printable characters in `normalize_key_event` (and `KeyChord::from_event`/`KeyChord::parse`) using a US-layout shifted symbol/letter fallback (`shift_char_us_fallback`) when a terminal sends Kitty `CSI <code>;2u` without an alternate key (e.g. `CSI 46;2u` → `>`), fixing both screen bindings (`>`, `<`, `?`, `:`, `+`, `_`, `G`, `J`, `H`, `L`) and every text input (JQL, fuzzy filters, palette, dynamic forms, comment/description composer including `@` mentions, upload path, link picker, and status picker).
  - Added a `DEBUG`-level log entry (`--log-level jtui=debug`) recording key code and modifiers (never input text) whenever a key event outside text inputs matches no binding.

### Documentation

- Rewrote `README.md` as a short English introduction with a demo GIF, a 45-second MP4 and screenshots
  (`docs/media/`, recorded against a local mock with fictional data), and moved the full keybinding, configuration,
  terminal-support and troubleshooting reference to `docs/USAGE.md`.

[Unreleased]: https://github.com/hieubh1307/jtui/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/hieubh1307/jtui/releases/tag/v0.1.0
