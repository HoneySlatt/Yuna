- A clipboard cleared on Wayland's side, by MCP's `clipboard clear`, a client with the keyboard or
  data control, is cleared in X11 too: the X11 program that had copied no longer keeps it
  (ADR-0221).
- MCP's `clipboard get` fails, and says why, when the X11 program or Yuna's bridge refuses the
  data, where it answered an empty copy (ADR-0221).
