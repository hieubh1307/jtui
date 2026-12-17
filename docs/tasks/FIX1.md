# FIX1 — Never crash when the terminal doesn't answer queries
Found in a smoke test: when the terminal does not answer the cursor-position query (CSI 6n) quickly,
jtui exits with `Error: The cursor position could not be read within a normal duration`
(src/app/runtime.rs around TerminalGuard::enter / Terminal::new / terminal.clear). Some terminals,
multiplexers, serial/SSH setups and slow remote links don't answer, or answer late.

- Find every place that issues terminal queries (crossterm cursor::position, ratatui viewport handling,
  ratatui-image Picker::from_query_stdio, background-colour/size queries) and make them non-fatal:
  bounded timeout, then fall back (fullscreen viewport without needing cursor position; image protocol
  falls back to half-blocks; default font size 8x16). Log a warning instead of erroring.
- Startup must reach the first frame even if the terminal answers no queries at all.
- Add a test that exercises the fallback path (e.g. picker/viewport setup functions take an injectable
  query function returning a timeout error).
- Add a short "Troubleshooting" entry to README (no terminal answers → fallbacks; tmux passthrough).
