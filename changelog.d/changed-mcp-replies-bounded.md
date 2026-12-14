- `yuna mcp` bounds each reply in bytes, a reply line 7 MiB at most, under the 8 MiB past which
  Codex closes its connection; a reply that would still pass it is replaced by a failure that says
  so (ADR-0179).
- `yuna mcp`'s `windows` stops before the window that would take its reply past 1 MiB, and then
  gives `next`, the last window given, even for a call without `after` or `limit`: read on with
  it as `after` (ADR-0179).
- `yuna mcp`'s `spawn log` stops its text earlier than `max_bytes`, at a character's edge, where
  its reply would pass 1 MiB, a control character taking up to 7 bytes there: `to` says where,
  and a read from it gives the next byte. A read without `from`, of the newest bytes, starts
  later instead, `from` saying where, so that it still ends at the newest byte (ADR-0179).
- `yuna mcp`'s programs give their command's arguments while they take 4 KiB, a NUL counted
  after each, the last one given cut, and `command_bytes`, the command's whole length in bytes
  (ADR-0179).
- `yuna mcp`'s `seat close` gives 4,096 pids at most in `ended` and in `left_running`, and their
  whole counts, `ended_count` and `left_running_count` (ADR-0179).
- `yuna mcp`'s `accessibility` gives its `apps` first, then its `nodes`, and stops before the
  program or the node that would take its reply past 1 MiB, `more` true then, and
  `left_out_apps` counting the programs left out, when some are; `rest` stops its lists of
  programs, clients and X11 clients so, in that order, and counts those left out in
  `left_out_programs`, `left_out_clients` and `left_out_x11_clients` (ADR-0179).
- `yuna mcp`'s `workspaces` stops its list, in its outputs' order, before the workspace that would
  take its reply past 1 MiB, every output still listed, and counts those left out in
  `left_out_workspaces`, so that an action applied is never answered as a failure (ADR-0179).
