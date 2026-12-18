# jtui usage reference

Full reference for configuration, keybindings and terminal support. For an overview, see the [README](../README.md).

## First Run & CLI Flags

```sh
jtui [--config PATH] [--profile NAME] [--log-level info|debug|jtui=trace]
jtui --version
```

On first run without an existing config file, `jtui` launches an interactive setup prompt to create `~/.config/jtui/config.toml`. Tokens are never written to disk or printed to logs (`Authorization` and `Cookie` headers are redacted).

## Configuration

Default location: `$XDG_CONFIG_HOME/jtui/config.toml` or `~/.config/jtui/config.toml` (honoured on both Linux and macOS).

```toml
default_profile = "cloud"

# Jira Cloud profile (REST v3 + ADF, Basic auth with email + API token)
[profiles.cloud]
base_url = "https://your-site.atlassian.net"
email = "alice@example.com"
auth = "auto"                    # auto | basic | bearer
token_env = "JIRA_API_TOKEN"     # env var holding your API token
# token_command = "security find-generic-password -s jtui -w"
default_project = "PROJ"
deployment = "auto"              # auto | cloud | datacenter
# board_id = 42                  # optional default Agile board for `B` / `:board`

[[profiles.cloud.templates]]
name = "Bug report"
issuetype = "Bug"
summary_prefix = "[Bug] "
description = "## Steps to reproduce\n\n1. \n\n## Expected\n\n## Actual\n"

[[profiles.cloud.filters]]
name = "My issues"
jql = "assignee = currentUser() AND resolution = Unresolved ORDER BY updated DESC"

[[profiles.cloud.filters]]
name = "In progress"
jql = "project = PROJ AND statusCategory = \"In Progress\" ORDER BY updated DESC"

[[profiles.cloud.filters]]
name = "Recently updated"
jql = "project = PROJ ORDER BY updated DESC"

[[profiles.cloud.filters]]
name = "All my issues"
jql = "project = PROJ AND assignee = currentUser() ORDER BY updated DESC"

# Jira Data Center / Server profile (REST v2 + wiki markup, Bearer PAT)
[profiles.dc]
base_url = "https://jira.example.internal"
auth = "bearer"                  # or "basic" with `username = "alice"`
token_env = "JIRA_DC_PAT"
default_project = "PROJ"
deployment = "datacenter"

[ui]
image_protocol = "auto"          # auto | kitty | iterm2 | sixel | halfblocks | off
image_cache_max_mb = 500         # LRU disk cache cap in MB
preview_min_width = 160          # min columns for List | Preview split
list_split = 58                  # default List left-panel width % (30..=85)
detail_split = 65                # default Detail Overview left-panel width % (30..=85)
theme = "dark"                   # dark | light

[keys]
# Unscoped overrides apply to all relevant screens; optional scope prefixes:
# `global.`, `list.`, `detail.`, `board.`, `image_viewer.`
"ctrl+k" = "palette"
"list.r" = "refresh"
```

Invalid `[keys]` chords, scopes, or action names (and invalid `[ui].theme`, `[ui].list_split`, or `[ui].detail_split` values) are reported as startup validation warnings on stderr, in the startup footer toast, and inside the `?` help modal. Panel proportions and hidden states adjusted with `<`/`>`/`=`/`z` or `:panels` persist per profile in the local SQLite store without rewriting `config.toml`. The built-in **dark** theme automatically adapts to your terminal's advertised colour depth: 24-bit truecolor when `COLORTERM` contains `truecolor` or `24bit`, nearest fixed xterm-256 indices when `TERM` contains `256color` (e.g. older macOS Terminal.app), and an ANSI-16 fallback otherwise.

## Keybindings

Footer hints and the `?` help overlay are generated directly from the active keymap (including any `[keys]` overrides).

### Global & Screens

| Context | Key | Action |
|---|---|---|
| Global | `Ctrl+C` | Quit immediately |
| List / Detail / Board / Viewer | `:` or `Ctrl+P` (`Cmd+P` on macOS) | Open Command Palette |
| List / Detail / Board / Viewer | `P` | Open Profile Switcher (`profile_switch`; switch profile, set default, or add new profile) |
| List / Detail / Board / Viewer | `?` | Open keyboard shortcuts help overlay |
| List | `j` / `k`, `↓` / `↑` | Move issue selection |
| List | `Ctrl+D` / `Ctrl+U`, `PgDn` / `PgUp` | Page down / page up |
| List | `g` / `G`, `Home` / `End` | Jump to top / bottom |
| List | `Enter` | Open selected issue Detail screen |
| List | `1`–`9` | Switch saved JQL filter |
| List | `m` | Toggle built-in "Mine · all statuses" quick filter (assigned to you, every status; press again to restore previous filter/JQL) |
| List | `s` | Open multi-select workflow status filter picker (`filter_status`; session-only, combines server-side with active filter/`m`/JQL) |
| List | `/` | Quick local fuzzy filter (`←`/`→`, `Alt+←`/`→`, `Enter` apply, `Esc` clear) |
| List | `J` | Edit custom JQL bar (`←`/`→`, `Alt+←`/`→`, `Home`/`End`, `Ctrl+U`/`K`, `Enter` run, `Esc` cancel; reopens rejected draft on Jira error) |
| List | `t` | Open workflow transition modal |
| List | `e` | Open edit-fields fuzzy picker |
| List | `a` / `p` / `l` | Quick-edit assignee / priority / labels |
| List | `n` | Create new issue (supports configured templates) |
| List | `B` | Open Kanban / Scrum board |
| List | `c` | Open comment composer |
| List | `o` | Open selected issue in web browser |
| List | `y` / `Y` | Copy issue key / issue browse URL |
| List | `r` | Refresh active JQL search |
| List | `<` / `>` / `=` / `z` | Narrow/widen left panel (±5%), reset split to `list_split`, or hide/show preview (`panel_narrower` / `panel_wider` / `panel_reset` / `panel_toggle`) |
| List | `q` | Quit application |
| Detail | `1`–`4`, `Tab` / `Shift+Tab`, `[` / `]` | Switch Overview / Comments / Attachments / Links tabs |
| Detail | `j` / `k`, `Ctrl+D` / `Ctrl+U`, `g` / `G` | Scroll content or move attachment/link selection |
| Detail | `Enter` | Open selected link (pushes Detail stack), attachment, or inline image |
| Detail | `i` | Open full-screen Image Viewer |
| Detail | `t` | Open workflow transition modal |
| Detail | `c` | Write new comment (switches to Comments tab) |
| Detail | `e` / `d` | Edit field (or edit/delete your latest comment on Comments tab) |
| Detail | `a` / `p` / `l` | Quick-edit assignee / priority / labels |
| Detail | `n` / `N` | Create new issue / create sub-task under current issue |
| Detail | `B` | Open Kanban / Scrum board |
| Detail | `o` | Open issue in browser (or open attachment with OS app on Attachments tab) |
| Detail | `f` | Open link picker for URLs in the description and loaded comments (`open_link`) |
| Detail | `s` | Save selected attachment to Downloads (on Attachments tab) |
| Detail | `u` | Upload a local file attachment (path input with Tab completion) |
| Detail | `y` / `Y` | Copy issue key / issue browse URL |
| Detail | `r` | Reload issue from Jira |
| Detail | `<` / `>` / `=` / `z` | Narrow/widen Overview left panel (±5%), reset split to `detail_split`, or hide/show right sidebar (`panel_narrower` / `panel_wider` / `panel_reset` / `panel_toggle`) |
| Detail | `Esc` / `q` | Pop back to previous screen |
| Board | `h` / `l`, `←` / `→` | Focus previous / next column |
| Board | `j` / `k`, `↑` / `↓`, `g` / `G` | Move card selection within column |
| Board | `H` / `L` | Move focused card left / right (triggers Jira transition) |
| Board | `Enter` | Open focused card in Detail screen |
| Board | `/` / `w` / `b` | Local fuzzy filter / cycle assignee filter / switch board |
| Board | `t` / `c` / `e` / `a` / `p` / `n` | Transition / comment / edit / assign / priority / new issue |
| Board | `o` / `y` / `Y` / `r` | Open in browser / copy key / copy URL / refresh board |
| Board | `v` / `Esc` / `q` | Return to List screen |
| Image Viewer | `h` / `l`, `←` / `→` | Previous / next image attachment |
| Image Viewer | `+` (`=`) / `-` (`_`) | Zoom in / zoom out (`50%`–`400%`) |
| Image Viewer | `z` / `f` / `0` | Toggle Fit / 100% zoom |
| Image Viewer | `o` / `s` | Open with OS app / Save to Downloads |
| Image Viewer | `Esc` / `q` | Return to Detail screen |

### Modals & Command Palette

| Modal | Key | Action |
|---|---|---|
| Transition / Field / Board Picker | `Type`, `↑`/`↓`, `Enter`, `Esc` | Fuzzy-filter, select, or cancel |
| Link Picker | `Type`, `↑`/`↓`, `Enter`, `Ctrl+Y`, `Esc` | Fuzzy-filter, open URL in browser (`http`/`https`/`mailto`), copy URL, or close |
| Status Filter Picker | `Type`, `↑`/`↓`, `Space`, `Enter`, `Ctrl+X`, `Ctrl+R`, `Esc` | Fuzzy-filter, move, toggle status, apply, clear all, retry Jira fetch, or cancel |
| Profile Switcher | `j`/`k` (`↑`/`↓`), `/`, `Enter`, `d`, `a`, `Esc` | Move, filter profiles, switch active profile, set `default_profile`, open "Add profile" form, or close |
| Add Profile Form | `Tab`/`Shift+Tab`, `Space`, `Ctrl+T`, `Ctrl+S`, `Esc` | Move fields, toggle Cloud/DC / Auth / Token source, test connection, save to `config.toml` (with `.bak`), or go back |
| Dynamic Forms (Transition / Edit / Create) | `Tab` / `Shift+Tab`, `j`/`k`, `Space`, `/` | Navigate fields, toggle options, filter multi-select |
| Dynamic Forms | `Ctrl+E` (Create) / `Ctrl+S` / `Esc` | Open Markdown description composer / submit / back |
| Comment Composer | `@` | Trigger assignable-user mention autocomplete |
| Comment Composer | `Ctrl+V` | Paste clipboard image (uploads PNG attachment & inserts reference) or text |
| Comment Composer | `Ctrl+E` (or `Ctrl+G`) | Suspend TUI and edit draft in `$VISUAL` / `$EDITOR` |
| Comment Composer | `Ctrl+P` (`Cmd+P` on macOS) | Toggle live rendered ADF / Wiki preview |
| Comment Composer | `Ctrl+S` / `Esc` | Post comment / close (prompts if draft is dirty) |
| Upload Attachment | `Type`, `Tab`, `↑`/`↓`, `Ctrl+W`, `Enter`, `Esc` | Path input, shell-style completion, upload, or cancel |
| Command Palette | `↑`/`↓`, `Ctrl+J`/`Ctrl+K`, `Tab`, `Enter`, `Esc` | Navigate, autocomplete, execute, or close |

### Single-Line Input Editing & Context Precedence

All single-line inputs (JQL bar, list/board fuzzy filters, command palette, transition/field/type/board/link pickers, project prompt, upload path, and dynamic form text/number/date/filter/user-picker inputs) share a grapheme-aware cursor with horizontal scrolling (Vietnamese NFC/NFD, CJK, and emoji safe) and bracketed paste (newlines converted to spaces; never triggers key bindings):

| Key | Action |
|---|---|
| `←` / `→` | Move cursor by one grapheme cluster |
| `Home` / `End`, `Ctrl+A` / `Ctrl+E`, `Cmd+←` / `Cmd+→` | Jump to start / end of input |
| `Alt+←` / `Alt+→`, `Alt+B` / `Alt+F` | Move cursor left / right by word |
| `Backspace` / `Delete` | Delete grapheme cluster before / at cursor |
| `Ctrl+W`, `Alt+Backspace` | Delete previous word before cursor |
| `Ctrl+U` / `Ctrl+K` | Delete from start to cursor / from cursor to end |
| Bracketed paste | Insert text at cursor with newlines converted to spaces |

Where a key already has a context-specific meaning, the existing binding takes precedence:

- **`Ctrl+K`**: moves selection to the previous item (instead of deleting to end) in the Command Palette, Transition Picker, Edit Field Picker, Create Issue Type Picker, Board Picker, Link Picker, Status Filter Picker, and Upload Attachment modal.
- **`Ctrl+E`**: opens the full Markdown description composer (instead of jumping to end-of-line) in the Create Issue form whenever a `description` field is present (`End` and `Cmd+→` still jump to end-of-line).
- **`Home` / `End`**: jumps to the first / last link (instead of moving the filter cursor) in the Link Picker (`Ctrl+A`/`Ctrl+E` and `Cmd+←`/`Cmd+→` still jump to start/end of the filter text).
- **`Ctrl+W`**: deletes the previous path segment before the cursor (instead of a generic word) in the Upload Attachment modal (`Alt+Backspace` still deletes by word).
- **`Left` / `Right` / `j` / `k` / `Space` / `Backspace` / `Delete` in unfocused form selectors**: keep selector list behavior on `SingleSelect` and `MultiSelect` until inline `/` filtering is active.

Supported palette commands (leading `:` optional):

- `open <KEY>` or bare `<KEY>` (e.g. `PROJ-1042`) — jump directly to any issue from any screen
- `move <status>` / `transition [status]` — open workflow transition modal (auto-matching `<status>`)
- `edit [field]` / `assign [me|none|<user>]` / `priority [value]` / `label [tag]` — edit issue fields
- `new [type|template]` / `subtask [template]` — create a new issue or sub-task
- `board [id|pick|query]` / `boards` — open or switch Kanban / Scrum board
- `profile` / `profile <name>` — open the profile switcher or switch directly to a configured profile (with fuzzy completion of profile names in the palette)
- `comment` — open Markdown comment composer
- `jql [query]` — run an arbitrary JQL query from any page (or `jql` to edit in List)
- `filter <name|number>` — switch saved JQL filter
- `mine` — toggle built-in "Mine · all statuses" quick filter from any screen (shows all issues assigned to you across every status, including Done/resolved)
- `status` / `status <name>` / `status clear` — open the multi-select workflow status filter picker, apply one status by fuzzy match, or clear the session status filter
- `browser` — open active issue in web browser
- `link` — open fuzzy link picker for URLs in the issue description and loaded comments
- `copy key` / `copy url` — copy issue key or browse URL to clipboard
- `image` — open full-screen Image Viewer
- `upload [path]` / `attach [path]` — upload a local file attachment (opens path-completion modal or uploads immediately)
- `theme dark|light|toggle` — switch colour theme live
- `panels <left %>|reset|toggle` — set left-panel width percentage (`30`–`85`), reset to `[ui]` default, or hide/show the right panel on List or Detail Overview
- `refresh` / `help` / `quit`

### macOS `Cmd+P` & Terminal Compatibility

On macOS, `Cmd+P` acts identically to `Ctrl+P` in every context (opening the Command Palette on List/Detail/Board/Viewer, toggling rendered preview in the composer, and moving to the previous item in pickers). `Ctrl+P` always continues to work everywhere on every platform.

`jtui` enables the Kitty keyboard protocol (`DISAMBIGUATE_ESCAPE_CODES` + `REPORT_ALTERNATE_KEYS`) when a terminal reports support within a bounded 200 ms startup probe, and pops it on every exit path (normal quit, errors, panics, and around `$EDITOR` suspend). Hints and `?` help display `Cmd+P` on macOS only when the protocol is active; otherwise they show `Ctrl+P`. `[keys]` overrides also accept `cmd+`, `command+`, and `super+` (displayed as `Cmd+` on macOS and `Super+` elsewhere; `meta+` remains an alias of `Alt+`).

| macOS Terminal | `Cmd+P` Support | Notes |
|---|---|---|
| Kitty | Native (Kitty keyboard protocol) | Forwards `Cmd+P` unless bound in `kitty.conf` |
| Ghostty | Native (Kitty keyboard protocol) | Forwards `Cmd+P` unless bound in your Ghostty config |
| Alacritty | Native (Kitty keyboard protocol) | Forwards `Cmd+P` unless mapped in `alacritty.toml` |
| WezTerm | Opt-in (`enable_kitty_keyboard = true`) | Enable Kitty keyboard protocol in `wezterm.lua`, or remap `Cmd+P` to send `\x10` |
| iTerm2 | Remap required | Reserves `Cmd+P` for Print by default; remap `Cmd+P` to send hex code `0x10` |
| macOS Terminal.app | Not supported | Does not implement the Kitty keyboard protocol and reserves `Cmd+P` for Print — use `Ctrl+P` or `:` |

**Workaround for terminals that let you remap keys** (for example iTerm2 Preferences → Keys → Key Bindings, WezTerm `SendString("\x10")`, or similar): bind `Cmd+P` to send byte **`0x10`** (`Ctrl+P`). Because `Ctrl+P` works in every terminal without protocol negotiation, sending `0x10` gives identical `Cmd+P` behaviour in every context.

## Terminal Image Support Matrix

`jtui` probes terminal graphics capabilities at startup (with a bounded 400 ms timeout) before entering the alternate screen and falls back cleanly when native graphics are unavailable.

| Terminal | Native Protocol | Notes |
|---|---|---|
| Kitty | Kitty graphics | Full-resolution inline images & viewer |
| Ghostty | Kitty graphics | Full-resolution inline images & viewer |
| WezTerm | Kitty / iTerm2 / Sixel | Auto-detected; override with `image_protocol` if desired |
| iTerm2 | iTerm2 inline images | Full-resolution inline images & viewer |
| Foot / XTerm (vt340) / mlterm | Sixel | Full-resolution Sixel graphics |
| Alacritty | Half-blocks fallback | Portable Unicode `▀`/`▄` truecolor half-blocks preview |
| macOS Terminal.app (before macOS 26) | Half-blocks (256-colour) | No graphics protocol and no truecolor — images render as a coarse 256-colour preview (press `o` in the viewer to open in the OS app); for real images use Ghostty, kitty, WezTerm, or iTerm2 |
| `tmux` | Passthrough or half-blocks | Add `set -g allow-passthrough on` in `~/.tmux.conf` to enable native protocols; `jtui` displays a one-time hint if it falls back |
| `zellij` | Kitty / Sixel / half-blocks | Works with supported outer terminals |

Set `[ui] image_protocol = "off"` to disable image downloads and show lightweight text placeholders only. You can also test your terminal's graphics detection offline with:

```sh
cargo run --example image_demo
```

## Jira Cloud vs Data Center / Server Notes

| Feature | Jira Cloud | Jira Data Center / Server |
|---|---|---|
| Auto-detection | `GET /rest/api/2/serverInfo` → `deploymentType == "Cloud"` | Any non-Cloud `deploymentType` |
| REST API | `/rest/api/3` | `/rest/api/2` |
| Authentication | HTTP Basic (`email` + Atlassian API token) | Bearer PAT (`Authorization: Bearer <pat>`) or Basic (`username` + password) |
| Issue search pagination | `POST /rest/api/3/search/jql` (`nextPageToken` / `isLast`) | `POST /rest/api/2/search` (`startAt` / `maxResults` / `total`) |
| Rich text & composer | Atlassian Document Format (ADF JSON) | Jira wiki markup (`h1.`, `*bold*`, `{code}`, `||table||`, `!img.png!`) |
| Mentions | ADF `mention` node with `accountId` | Wiki `[~username]` token |
| Assignable users | `/rest/api/3/user/assignable/search?issueKey=\|project=&query=` | `/rest/api/2/user/assignable/search?issueKey=\|project=&username=` |
| Attachments | Authenticated fetch following redirects (`content` URL); multipart upload (`X-Atlassian-Token: no-check`) to `/rest/api/3/issue/{key}/attachments` | Same download (`/secure/attachment/{id}/{name}`); multipart upload (`X-Atlassian-Token: no-check`) to `/rest/api/2/issue/{key}/attachments` |
| Agile board API | `/rest/agile/1.0` | Same (`/rest/agile/1.0`) |
| Composer `Ctrl+V` pasted images | Uploads PNG attachment and inserts `[Attachment: name.png]` text reference | Uploads PNG attachment and inserts `!name.png\|thumbnail!` for native inline rendering |

## Troubleshooting

- **Terminal does not answer startup queries (slow SSH, serial consoles, minimal terminals, multiplexers):** `jtui` never crashes if a terminal ignores control-sequence queries (such as `CSI 6n` cursor-position reports or graphics capability probes). Startup uses a fullscreen viewport that does not require cursor-position replies, bounds the image capability query timeout (400 ms), logs a warning to the rolling log file, and falls back automatically to Unicode half-blocks (`8x16` default cell size) and `80x24` if terminal size queries fail. To skip startup graphics probing entirely on slow links, set `image_protocol = "halfblocks"` (or `"off"`) under `[ui]` in `config.toml`.
- **Images look blocky or coarse in macOS Terminal.app (before macOS 26):** macOS Terminal.app before macOS 26 has no terminal graphics protocol and no 24-bit truecolor support (`TERM=xterm-256color`, no `COLORTERM`), so `jtui` quantizes half-block previews to the 256-colour palette (and ANSI-16 on 16-colour terminals) and composites transparent PNGs onto the active theme background. Press `i` then `o` (or `o` directly on the Attachments tab / Image Viewer) to open the full-resolution image in your OS viewer. For real inline images inside the terminal, use a terminal with a graphics protocol such as **Ghostty**, **kitty**, **WezTerm**, or **iTerm2**.
- **Images render as half-blocks inside `tmux`:** `tmux` blocks terminal capability queries and native graphics escape sequences by default. Add `set -g allow-passthrough on` to `~/.tmux.conf`, reload your tmux config (`tmux source-file ~/.tmux.conf`), and restart `jtui` (or set `[ui] image_protocol = "halfblocks"` to silence the one-time tmux hint).
- **A shortcut does not respond in your terminal:** Run `jtui --log-level jtui=debug` and inspect `jtui.log` in the state/cache directory. Unmatched key events outside text inputs are logged at `DEBUG` level with their key code and modifiers (text typed into inputs is never logged).

## Known Limitations

- **Jira Cloud inline pasted images (`Ctrl+V`)**: Jira Cloud's public REST attachment upload endpoint does not return the internal Media-Services UUID required for ADF `mediaSingle` nodes, so Cloud pastes attach the PNG and insert a `[Attachment: filename]` text reference (Data Center inserts native `!filename|thumbnail!` wiki markup). Clipboard image paste is also unavailable inside the create-issue description composer until the issue exists.
- **Kanban / Scrum board**: Board view is swimlane-free and fetched live (not SQLite-cached offline). Picking a board or toggling `:theme` updates the running session without rewriting `config.toml` on disk.
- **Editing & comments**: `e`/`d` on the Comments tab target your most recent comment; unsupported complex custom field types refuse editing and offer `o` to open the issue in your browser rather than overwriting existing values.

See [docs/ARCHITECTURE.md](ARCHITECTURE.md#12-known-limitations) for the complete technical list.

