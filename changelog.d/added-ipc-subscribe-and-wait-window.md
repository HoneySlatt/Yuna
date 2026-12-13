- The IPC socket's `subscribe` request, with an optional `kinds` list (refused `invalid_value` for
  a kind Yuna does not know, none, or `program_exited`), turns the connection into a stream: one
  message a line, each with its `kind`. First `state`: the seat's outputs and workspaces, the
  window it focuses, the first page of its windows with the next page's cursor, and `seq`, the
  position in the seat's log of events, the last 1,024; then the further pages, `windows`; then
  `synced`; then each event after `seq` of the kinds asked, in MCP's `events` shape. A window of
  the state is never told opened. A subscriber whose events the log dropped is told `missed` with
  their exact count, then the state again; it is never closed for being slow. Nothing more is read
  of a connection that subscribed: a request sent on it gets no answer. Events are built only
  while a connection subscribes. Its messages are in `crates/yuna/tests/contracts/socket.json`,
  at protocol revision 1 (ADR-0182).
- `yuna msg subscribe [KIND]...` prints a subscription's messages, a line each, as text or with
  `--json` as they came, until Yuna stops or the reader leaves. `yuna msg wait-window (--app-id
  ID | --pid PID) [--timeout SECONDS]`, one or both of `--app-id` and `--pid`, prints the id of a
  window of that application id and process, at once if there is one, else once one opens, or
  with `--json` the window as `windows` gives it; it exits 0 once found, 1 when its time runs
  out, and has no timeout by default; the time bounds the whole wait (ADR-0182, ADR-0183).
