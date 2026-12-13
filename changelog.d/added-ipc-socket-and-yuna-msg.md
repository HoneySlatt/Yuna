- `yuna --headless` listens on an IPC socket of its seat, `yuna-N` beside its `wayland-N` in
  `XDG_RUNTIME_DIR`, the user's alone (mode 0600, another user's connection closed), and prints
  `YUNA_SOCKET=<path>` after the lines it printed before, once it listens; the socket is removed
  when Yuna stops. A program sends it JSON lines: the reads `version`, `outputs`, `workspaces`,
  `windows` (pages of 1,024 windows at most, by `after`, `limit`, `app_id` and `pid`) and
  `focused`, and each command of `yuna-ipc` by its snake-case `kind`. A reply is `{"ok": …}`,
  `{"refused": {"reason", …, "message"}}` or `{"error": {"reason", "message"}}`; windows,
  outputs and workspaces are given in MCP's shapes. A line is 1 MiB at most, and one the input
  ends inside is told `malformed`; 64 connections are served at once, and a connection holds one
  reply beyond what its socket takes. Its contract is `crates/yuna/tests/contracts/socket.json`,
  at protocol revision 1 (ADR-0180, ADR-0181, ADR-0183, ADR-0184).
- `yuna msg [--json] VERB` asks a running Yuna through that socket: `version`, `outputs`,
  `workspaces`, `focused`, `windows [--app-id ID] [--pid PID]`, which pages through every window,
  and `request JSON`, which sends one request as written. It prints text for a person, or with
  `--json` the reply as it came, for `windows` one array of every window. It finds the socket by
  `YUNA_SOCKET`, else beside `WAYLAND_DISPLAY`'s `wayland-N`, and guesses none. It exits 0 when
  Yuna answered, 1 when Yuna refused or could not read the request, 2 on a usage error, no socket,
  a connection that failed or a reply it cannot read; when Yuna does not know a request, or its
  reply cannot be read, it says whose protocol is the older (ADR-0181, ADR-0183).
