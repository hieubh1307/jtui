# Jira Cloud TUI (Rust + ratatui) — 3 UI/UX Design Concepts

Three static 140×40 terminal UI/UX design concepts for a Jira Cloud TUI client built with Rust and `ratatui`. Each concept shares a restrained dark 256-color palette (one teal accent `#5fd7d7`, muted borders, and four semantic status colors: To Do gray, In Progress blue, Review/Staging yellow, Done green) and uses fake `PROJ` sprint data with both English and Vietnamese text (including NFC diacritics) to demonstrate Unicode column-width handling.

## Viewing the Mockups

Resize your terminal to at least **140 columns × 40 rows** (dark background recommended):

```bash
# View with full ANSI 256-color styling
cat mockup-A.ans
cat mockup-B.ans
cat mockup-C.ans

# Or page screen-by-screen with colors preserved
less -R mockup-A.ans

# Plain-text fallback (no ANSI escape sequences)
cat mockup-A.txt
```

Each file contains 6 screens (`140×39` frame + 1 title line = `140×40` per screen) covering:
1. Issue list / home screen (saved filters, custom JQL, `/` quick fuzzy filter, status badges)
2. Issue detail (header metadata, rich Markdown/ADF description, inline image preview, attachments, subtasks/links, comments timeline with an image comment)
3. Status transition modal with required fields (`New → Ready for staging` requiring multi-select `Components` + `Fix version`)
4. Writing a comment (inline Markdown / `$EDITOR` workflow + `@mention` autocomplete popup)
5. Full-screen image viewer (`prev`/`next` gallery navigation, zoom/fit, external open/download)
6. Concept-specific signature overlay or secondary view (`?` help overlay in A, `:` / `Ctrl+P` command palette in B, Board ↔ List toggle in C)

---

## Concept A — "Classic 3-pane" (`mutt` / `ranger`-like)

**Files:** [`mockup-A.ans`](mockup-A.ans) · [`mockup-A.txt`](mockup-A.txt)

### Philosophy
Maximum information density with zero page switching: saved filters, the scannable issue table, and a live detail preview (including inline image thumbnails and latest comments) remain visible side-by-side at all times. Power users triage dozens of tickets per minute using single-key actions without ever losing list context.

### Layout
- **Top bar (1 row):** App badge, active project/filter summary, background sync indicator, current user, and `? help` cue.
- **3 vertical panes (default view, `26 + 61 + 53 = 140 cols`):**
  - **Pane 1 — Filters (26 cols):** Built-in saved filters (`My issues`, `In progress`, `Current sprint`, `Recently updated`, `Custom JQL`), saved JQL presets, and compact Sprint Health counts.
  - **Pane 2 — Issue List (61 cols):** Top `/` quick fuzzy filter bar, compact 6-column table (`Key`, `T`, `Status`, `P`, `Summary`, `Upd`) with a subtle secondary metadata sub-row (`@assignee`, `cmt`, `img`), and bottom JQL status strip.
  - **Pane 3 — Live Preview (53 cols):** Instant detail preview of the highlighted issue—header fields, rich description, inline screenshot block (`[image 1/3: screenshot.png 1280x720]`), attachments/subtasks summary, and recent comments.
- **Zoomed detail (`Enter` / `z`):** Collapses the 3-pane overview into a 2-column detail layout (`90 cols` rich description + inline images + comments timeline | `50 cols` fields, attachments, and subtasks/links).
- **Overlays & docks:** Floating transition modal with dimmed backdrop (`A3`), bottom-docked inline Markdown comment composer with floating `@mention` popup and `Ctrl+E` `$EDITOR` handoff (`A4`), full-screen image viewer (`A5`), and 2-column `?` keybindings help overlay (`A6`).
- **Footer bar (1 row):** Context-sensitive keybinding hints + active pane/mode indicator (`[PANE 2: LIST]`).

### Navigation Model
- **Spatial pane focus:** Move focus across panes with `h`/`l` (or `←`/`→`) or jump directly with `1`/`2`/`3`.
- **Instant preview:** Moving `j`/`k` in Pane 2 updates Pane 3 live (debounced/cached) with no Enter keypress required.
- **Zoom toggle:** Press `Enter` or `z` to expand the issue detail to full width; `Esc` or `z` snaps back to the 3-pane split.
- **Inline-first editing:** Short comments are typed inline in a docked bottom composer with `@mention` autocomplete; pressing `Ctrl+E` seamlessly hands the draft off to `$EDITOR`.

### Full Keymap (Concept A)

| Context | Key | Action |
|---|---|---|
| **Global / Panes** | `h` / `l` or `←` / `→` | Focus previous / next pane |
| | `1` / `2` / `3` | Jump directly to Filters / Issue List / Preview |
| | `j` / `k` or `↓` / `↑` | Move selection down / up (or scroll detail) |
| | `g` / `G` | Jump to top / bottom |
| | `Ctrl+d` / `Ctrl+u` | Half-page down / up |
| | `Enter` / `z` | Toggle zoomed detail ↔ 3-pane overview |
| | `Esc` | Close modal / return to 3-pane / clear filter |
| | `r` | Force sync from Jira Cloud |
| | `?` / `q` | Toggle keybindings help overlay / Quit |
| **Filters & Search** | `/` | Focus quick fuzzy filter in current list |
| | `J` | Edit raw JQL query |
| | `Ctrl+l` | Clear active fuzzy filter |
| **Issue Actions** | `t` | Transition status (opens required-fields modal if needed) |
| | `c` | Open bottom inline comment composer |
| | `a` / `p` | Quick assign user / change priority |
| | `e` | Edit summary/description in `$EDITOR` |
| | `o` / `y` | Open in browser / yank key or URL |
| **Transition Modal** | `j` / `k`, `Space` | Navigate options, toggle multi-select (`Components`) |
| | `Tab` / `Shift+Tab` | Next / previous form field (`Fix version`, comment) |
| | `Ctrl+S` / `Esc` | Submit transition / Cancel |
| **Comment Composer** | `@` then `↑`/`↓`, `Tab`/`Enter` | Trigger & insert `@mention` autocomplete |
| | `Ctrl+E` / `Ctrl+P` | Hand off draft to `$EDITOR` / Toggle ADF preview |
| | `Ctrl+S` / `Esc` | Post comment / Discard draft |
| **Image Viewer** | `i` | Open full-screen image viewer for current issue |
| | `h` / `l` or `←` / `→` | Previous / next image attachment |
| | `z`, `+` / `-`, `o`, `d` | Toggle fit/100%, zoom, open external, download |

### Pros & Cons
- **Pros:** Fastest scanning and daily triage (live preview eliminates Enter/Esc ping-pong); saved filters and sprint health are always one glance away; feels immediately native to `mutt`/`ranger`/`tig` veterans.
- **Cons:** Visually busy on first launch; summaries truncate aggressively in the 61-col middle pane; requires a wide terminal (`>= 120 cols`)—becomes cramped on narrow splits unless panes auto-collapse.

### Who It Suits
Tech leads, engineering managers, and power users who live in wide terminals (`140+` cols) and spend significant time triaging backlogs, scanning sprint queues, and hopping rapidly across filters.

---

## Concept B — "Focus / stacked pages" (`lazygit` / `k9s`-like)

**Files:** [`mockup-B.ans`](mockup-B.ans) · [`mockup-B.txt`](mockup-B.txt)

### Philosophy
One uncluttered, full-width view at a time connected by a clean page stack, top breadcrumbs, horizontal detail tabs (`Overview / Comments / Attachments / Links`), and a universal `:` / `Ctrl+P` command palette. Every screen breathes and adapts gracefully even in smaller terminal panes.

### Layout
- **Top breadcrumb bar (1 row):** Navigable page stack (`JIRA ▸ PROJ ▸ Current sprint ▸ PROJ-1042`) on the left, `:cmd  Ctrl+P palette` affordance and user badge on the right.
- **Context strip (1–2 rows):**
  - On **Issue List (`B1`):** Horizontal saved filter pills (`1 My issues` .. `5 Custom JQL`), active JQL line, and a dedicated rounded `/` fuzzy filter input bar.
  - On **Issue Detail (`B2`, `B4`):** Horizontal tab bar (`1 Overview`, `2 Comments (3)`, `3 Attachments (3)`, `4 Links & Subtasks (3)`).
- **Full-width main surface:**
  - **List page (`B1`):** Generous 138-col table showing full untruncated Vietnamese/English summaries, full status pill names (`Ready for staging`), assignee, media counts, and updated time.
  - **Detail page (`B2`):** Top structured metadata card (all 8 header fields across 2 rows), wide description + inline image + recent comments on the left, stacked Attachments & Subtasks/Links cards on the right.
  - **Comments page (`B4`):** Dedicated Comments tab with full-width timeline (including inline comment image) above a `[Write (Markdown) | Preview (ADF)]` composer featuring `@mention` autocomplete and a prominent `Ctrl+G` `$EDITOR` handoff panel.
  - **Transition sheet (`B3`):** Focused 2-column form (`Components` multi-select with inline filter | `Fix version` radio list + transition note) plus a live Jira API payload preview.
  - **Image gallery page (`B5`):** Stacked full-screen image page with breadcrumb (`... ▸ Attachments ▸ screenshot.png (1/3)`) and bottom `◀ h Prev` / `Next l ▶` filmstrip.
  - **Command palette (`B6`):** Floating fuzzy-search command launcher (`:` / `Ctrl+P`) supporting all actions and direct `:jql ...` execution.
- **Footer bar (1 row):** Context key hints + stack page badge (`[PAGE: DETAIL · OVERVIEW]`).

### Navigation Model
- **Page stack (push/pop):** `Enter` pushes a detail page (or a linked issue, or an attachment) onto the stack; `Esc` pops cleanly back one level.
- **Direct tab/filter switching:** `1`–`5` switches saved filters on the list page; `1`–`4` or `Tab` switches detail tabs (`Overview / Comments / Attachments / Links`).
- **Command-first discoverability:** Pressing `:` or `Ctrl+P` from anywhere opens the fuzzy Command Palette—users never have to memorize rare keybindings.

### Full Keymap (Concept B)

| Context | Key | Action |
|---|---|---|
| **Global** | `:` or `Ctrl+P` | Open fuzzy Command Palette (actions & `:jql`) |
| | `Esc` | Pop page stack / close modal / clear filter |
| | `?` / `q` | Toggle help overlay / Quit |
| **Issue List** | `j` / `k` or `↓` / `↑` | Move cursor down / up |
| | `g` / `G`, `Ctrl+d` / `Ctrl+u` | Top / bottom, half-page scroll |
| | `1`–`5` | Switch saved filter (`My issues` .. `Custom JQL`) |
| | `/` / `J` | Quick fuzzy filter / Edit JQL |
| | `Enter` | Push full-screen Issue Detail page |
| | `t` / `c` / `a` | Quick transition / comment / assign on selected row |
| **Issue Detail** | `1`–`4` or `Tab` / `[` `]` | Switch tabs: Overview / Comments / Attachments / Links |
| | `j` / `k` | Scroll active tab content |
| | `Enter` (on link/subtask) | Push linked issue onto page stack |
| | `i` | Push full-screen Image Viewer gallery |
| | `t` / `c` / `e` / `o` | Transition / compose comment / edit / open web |
| **Transition Sheet** | `j` / `k`, `Space`, `/` | Select/toggle `Components` (with inline filter) |
| | `Tab`, `j` / `k` | Move to `Fix version` radio selector & note |
| | `Ctrl+S` / `Esc` | Apply transition / Pop back |
| **Comment Composer** | `@` then `↑`/`↓`, `Enter`/`Tab` | Autocomplete & insert `@mention` |
| | `Ctrl+G` | Suspend TUI & open draft in `$EDITOR` (`nvim`) |
| | `Ctrl+P` | Toggle `[Write (Markdown)]` ↔ `[Preview (ADF)]` |
| | `Ctrl+S` / `Esc` | Post comment / Cancel |
| **Image Gallery** | `h` / `l` or `←` / `→` | Previous / next image |
| | `z`, `o`, `d`, `Esc` | Toggle zoom, open browser, download, pop to detail |

### Pros & Cons
- **Pros:** Easiest to learn (clear breadcrumbs + Command Palette); full-width summaries and code blocks rarely truncate; cleanest reading experience for long descriptions, tables, and inline images; scales gracefully down to 80–100 col tmux splits.
- **Cons:** Browsing 15 issues in a row requires `Enter` → read → `Esc` → `j` → `Enter` (more keystrokes than Concept A's live preview); cannot see saved filter counts and issue detail simultaneously.

### Who It Suits
Individual contributors, `k9s`/`lazygit` fans, and developers working in tmux splits or laptop screens who value focus, readability, and command-palette discoverability over simultaneous multi-pane density.

---

## Concept C — "Kanban-first" (Board + Right Drawer)

**Files:** [`mockup-C.ans`](mockup-C.ans) · [`mockup-C.txt`](mockup-C.txt)

### Philosophy
Your active sprint board is home: work is organized spatially into status columns, moving tickets across workflow stages is a tactile `H`/`L` keystroke (gated by Jira's required-field modals when needed), and inspecting an issue slides open a 60%-width right drawer while keeping board context visible on the left.

### Layout
- **Top chrome (2 rows):**
  - Row 0: `[● Board] [List (v)]` view switcher, Sprint 24 title & countdown, sync status, `@minh`.
  - Row 1: Quick saved-filter pills (`1 My` .. `5 JQL`), `/` inline fuzzy filter box, and one-click assignee chips (`All`, `@alice`, `@bob`, `@minh`, `@lan`).
- **Home screen — 4-column Kanban Board (`C1`, `4 × 35 = 140 cols`):**
  - Columns: `NEW / TO DO`, `IN PROGRESS` (with WIP badge `4/5`), `READY FOR STAGING`, `DONE`, each with its semantic status color bar.
  - Cards display key, type & priority glyphs, 2-line wrapped summary (handling Vietnamese diacritics cleanly), assignee, media counts (`img:2 cmt:3`), and on the selected card an inline `◀ H move  Enter open  move L ▶` action strip.
- **Right Detail Drawer (`C3`, `~60% width = 84 cols`):** Slides over the right side of the board while keeping the left `40%` (`56 cols`) dimly visible with the open card marked `▶ OPEN IN DRAWER`. Contains all header fields, rich description, inline image, compact 2-col attachments/subtasks strip, and comments timeline with inline image.
- **Gated Card-Move Transition Modal (`C4`):** Pressing `L` on `PROJ-1048` (`New → Ready for staging`) shows a drop target in the destination column behind a centered required-fields modal (`Components` + `Fix version`); `Ctrl+S` lands the card, `Esc` snaps it back.
- **Drawer Comment Composer (`C5`):** Opens inline inside the bottom half of the 60% drawer (preserving comments timeline above and dimmed board on the left) with `@mention` autocomplete and `Ctrl+E` `$EDITOR` handoff.
- **Tabular List View (`C2`, toggled via `v`):** Full saved-filters sidebar + 114-col issue table with `/` fuzzy filter and JQL bar for bulk backlog queries that don't fit a sprint board.
- **Full-screen Image Lightbox (`C6`):** Expands over the entire 140×39 viewport (`Esc` returns directly to the right drawer).

### Navigation Model
- **2D spatial board movement:** `h`/`l` moves focus across status columns; `j`/`k` moves up/down cards inside a column.
- **Direct manipulation transitions:** `H`/`L` (Shift+h/l) moves the focused card one column left/right; if Jira requires fields for that transition, the required-fields modal opens automatically before committing the move.
- **Board-preserving drawer:** `Enter` opens/updates the 60% right drawer without abandoning the board; `Esc` closes the drawer.
- **Seamless List fallback:** `v` toggles between Board and List views while keeping the active saved filter or JQL intact.

### Full Keymap (Concept C)

| Context | Key | Action |
|---|---|---|
| **Global / Board** | `h` / `l` or `←` / `→` | Focus previous / next status column |
| | `j` / `k` or `↓` / `↑` | Focus next / previous card in column |
| | `g` / `G` | Top / bottom card in current column |
| | `H` / `L` (Shift+h/l) | Move selected card to left / right status column |
| | `Enter` | Open 60% right detail drawer for selected card |
| | `v` | Toggle Kanban Board ↔ Tabular Issue List |
| | `1`–`5` | Switch saved filter (`My` .. `Custom JQL`) |
| | `/` / `J` | Quick fuzzy filter / Edit JQL |
| | `w` | Cycle quick assignee filter (`All`, `@alice`, `@bob`, `@minh`, `@lan`) |
| | `t` / `c` / `r` | Explicit transition picker / quick comment / refresh |
| | `?` / `q` | Toggle help overlay / Quit |
| **Right Drawer (60%)** | `j` / `k`, `Ctrl+d` / `Ctrl+u` | Scroll drawer content |
| | `H` / `L` | Move currently open issue to adjacent column |
| | `t` / `c` / `e` / `o` | Transition / comment in drawer / edit / open web |
| | `i` | Open full-screen image lightbox |
| | `Esc` | Close right drawer (return to full board) |
| **Card-Move Modal** | `j` / `k`, `Space`, `Tab` | Pick required `Components` & `Fix version` |
| | `Ctrl+S` / `Esc` | Drop card into destination column / Snap card back |
| **Drawer Composer** | `@` then `↑`/`↓`, `Tab`/`Enter` | Autocomplete & insert `@mention` |
| | `Ctrl+E` / `Ctrl+P` | Hand off to `$EDITOR` / Toggle preview |
| | `Ctrl+S` / `Esc` | Post comment / Cancel |
| **Image Lightbox** | `h` / `l` or `←` / `→`, `z`, `o`, `d`, `Esc` | Prev/next image, fit/100%, open, download, back to drawer |

### Pros & Cons
- **Pros:** Instant visual overview of sprint flow, bottlenecks, and WIP limits; moving statuses with `H`/`L` feels fast and intuitive; the 60% right drawer gives rich detail without losing spatial awareness of the sprint; `v` preserves full JQL/table power when needed.
- **Cons:** 4 side-by-side columns need wide terminals (`>= 130 cols`, otherwise horizontal column scrolling is required); long backlogs (50+ items) are awkward on a board and force switching to List view (`v`); cards only fit ~2 lines of summary.

### Who It Suits
Engineers and scrum teams running daily standups or sprint execution directly off a Jira board—especially anyone who prefers spatial visual flow (`Linear` / `Jira Board` / `Trello`) paired with vim-speed keyboard moves.

---

## Comparison Summary

| Dimension | Concept A — Classic 3-pane | Concept B — Focus / Stacked Pages | Concept C — Kanban-first |
|---|---|---|---|
| **Information density** | **Highest** — Filters, list, and live preview visible at once | **Balanced / Spacious** — One full-width view at a time, zero clutter | **High (spatial)** — Entire sprint across 4 status columns at a glance |
| **Learning curve** | **Moderate–High** — Multiple panes, focus rings, and modal shortcuts to learn | **Lowest** — Familiar breadcrumbs, numbered tabs, and `:` / `Ctrl+P` palette | **Low–Moderate** — Intuitive board + `H`/`L` card moves + `v` list mode |
| **Speed for daily triage** | **Fastest** — Live preview on `j`/`k` with zero Enter/Esc round-trips | **Fast** — Quick `1–5` filters & `:` actions, but `Enter`/`Esc` per issue | **Fast for sprint standups** — Instant `H`/`L` moves; slower for large JQL backlogs |
| **Image viewing experience** | **Good** — Small thumbnail in 53-col preview, full view on `z`/`i` | **Best** — Wide inline images in full-width Overview/Comments + full gallery page | **Very good** — Clean inline image in 84-col right drawer + full-screen lightbox |
| **Fit for small terminal windows (<110 cols)** | **Poor** — 3 panes crush quickly; requires auto-hiding sidebar/preview | **Best** — Single-pane layout works cleanly down to ~80×24 | **Poor–Fair** — 4 columns require horizontal scrolling; must rely on `v` List mode |
| **Closest mental model** | `mutt` / `ranger` / `tig` | `k9s` / `lazygit` / VS Code palette | Jira Board / Linear / `kanban-tui` |
