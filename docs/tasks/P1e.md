# P1e — Local cache + change highlights
- `cache/` SQLite (rusqlite bundled) per profile: issues (json + updated), search results per filter, comments, last_seen per issue.
- Startup shows cached data immediately, refreshes in background; offline banner when network fails.
- "Changed since last seen": list marks updated issues (dot), detail highlights new comments / changed status since last open.
- Tests: cache round-trip, migration, change detection.
