# 0184. The IPC's socket: one per seat, the user's alone, its bounds MCP's

- Status: Accepted; superseded in part by
  [0222](0222-yuna-mcp-a-small-front-that-starts-a-yuna-for-each-seat.md) (the socket of
  `yuna mcp`'s seats, expected at M2.12)
- Date: 2026-12-13

## Context

[ADR-0170](0170-a-command-interface-for-programs-an-ipc-socket-and-yuna-msg.md) puts the socket
in Yuna's runtime folder and, on an agent's seat, lets it reach that seat alone
([ADR-0138](0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md)). In greeter mode Yuna
offers no command socket ([ADR-0107](0107-what-yuna-does-itself-and-what-it-leaves-to-the-shell.md)).
From M2.12 each seat is a Yuna of its own.

At `ebcfd8f`:

- Each seat with a socket listens on `wayland-N` in `XDG_RUNTIME_DIR`, `N` from 1 to 32; Yuna
  prints `WAYLAND_DISPLAY=`, then `DISPLAY=` and `XAUTHORITY=` when Xwayland is found, in an
  order its help promises.
- MCP's server bounds its lines to 1 MiB, and while 16 MiB of replies wait it reads no further
  request ([ADR-0120](0120-the-mcp-server-a-private-yuna-on-stdio.md)). It answers through the
  `Compositor` interface between the loop's rounds; `yuna --headless` loops in `run_until`, which
  has no such step.
- Nothing new may be built on today's shared `State`
  ([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)).

The field, read on 2026-12-13: niri, sway, Hyprland, Wayfire and mango put their sockets in the
runtime folder with no check of the peer; Hyprland reads the peer's pid; niri names its socket
`niri.<wayland display>.<pid>.sock`; none scopes commands per client or has a seat in its IPC.

## Decision

The owner chose, on 2026-12-13:

- **One socket per seat that has a Wayland socket**, `yuna-N` beside its `wayland-N`, in
  `XDG_RUNTIME_DIR`:
  - outside the `wayland-*` names that scripts glob, and no longer than the Wayland socket's path;
  - no pid in the name, so that it keeps its name when the keeper starts Yuna again;
  - mode 0600;
  - a file left by a killed Yuna is removed at start only by the Yuna that holds `wayland-N.lock`;
  - removed at exit.
- **Yuna prints `YUNA_SOCKET=<path>`** after the lines it prints today, once the socket listens.
- **`yuna msg` finds the socket** by `YUNA_SOCKET`, else from `XDG_RUNTIME_DIR` and
  `WAYLAND_DISPLAY`, else refuses: it never guesses a default, which could reach the owner's
  desktop.
- **The peer's user is checked** (`SO_PEERCRED`): another user is refused. **Its pid is recorded**
  at connection, the start of a client's identity
  ([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 15).
- **Each connection is a caller of its socket's seat.** On an agent's seat it reaches that seat
  alone.
- **Every command is open to every connection of the user**, as in every rival. On the desktop,
  from Stage 2b, any process of the owner's user could then move or close the owner's windows
  through it, agents' programs too if they reach the owner's runtime folder: the rule that an
  agent never reaches the owner's seat would rest on the agents' isolation, not on Yuna. **Stage 2b
  decides the desktop's restriction**, such as roles in `Caller` (ADR-0146) or commands kept from
  some callers.
- **No socket in greeter mode, none in `yuna mcp` before M2.12**, which makes each seat a Yuna.
- **MCP's framing and backpressure**: a line is 1 MiB at most, else the connection is told why and
  closed; a connection holds at most one reply beyond what its socket takes, and no further request
  is read meanwhile. One way for both.
- **The server answers through the `Compositor` interface between rounds**, as MCP does; each
  connection is a loop source that notes it is ready. Nothing runs at rest.

## Alternatives considered

- **Commands kept from some callers now** (reads for all, commands reserved): safer at once, but a
  policy invented with no use to shape it, and scripts written meanwhile break when it changes.
- **`<wayland display>.yuna.sock`**: among the `wayland-*` names, and longer than the Wayland
  socket's path, which must fit in `sun_path` too.
- **A pid in the name**, as niri: two Yunas never meet, but the name changes when the keeper starts
  Yuna again, and a client must find it again.
- **No check of the peer**, as every rival: the runtime folder is the user's already; the check
  costs one call and refuses a folder made too open.
- **A bound and a rule for slow clients of the socket's own** (64 KiB lines, closing at 4 MiB as
  sway): two ways beside MCP's.

## Consequences

- `YUNA_SOCKET=` joins the start lines' contract and `--help`.
- `yuna --headless` gains a step between rounds that answers the socket, as MCP's server has.
- Stage 2b's design takes the desktop's restriction as a question.

## Validation and reconsideration

Checked by stories: another user refused (where the test can make one; else the check's unit
test), a line past the bound told and closed, a socket file left by a killed Yuna, `yuna msg`
refusing with neither variable set, a client of an agent's seat reaching no other seat. Proposed
again at Stage 2b for the desktop, and at M2.12 for `yuna mcp`.
