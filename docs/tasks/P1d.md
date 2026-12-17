# P1d — Kanban board
- `backend/agile.rs`: boards list, board configuration (columns → statuses), active sprint, sprint/board issues (paginated).
- `ui/board.rs` screen (palette `board`, key `B`): columns from board config, cards (key, summary, assignee, priority, type), `h`/`l` column focus, `j`/`k` card, `H`/`L` move card = find transition to a status of the target column (if fields required → M4 form), Enter → Detail. Horizontal scroll when columns don't fit; `v` back to list. Match `docs/design/mockup-C.txt` C1.
- Default board per profile in config (`board_id`), picker if absent.
- Tests: wiremock agile endpoints; card-move transition resolution unit tests; board snapshot.
