- `wp-security-context-v1`: a sandbox engine such as Flatpak gives Yuna a socket for the programs it
  isolates, which then see neither data control, screen capture, virtual input nor this protocol
  (ADR-0220). A seat has 128 sandboxes at once.
- `ext-data-control-v1` on agents' seats too, `yuna --headless --agent-seat` and `yuna mcp`: a
  program there reads and sets its own seat's clipboard and primary selection without the keyboard
  (ADR-0220).
