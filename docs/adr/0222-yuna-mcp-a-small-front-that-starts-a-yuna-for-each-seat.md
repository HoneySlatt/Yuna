# 0222. `yuna mcp`: a small front that starts a Yuna for each seat

- Status: Accepted; supersedes in part
  [0117](0117-an-agents-seat-through-mcp-tools-input-keyboard-text-and-closing.md) (one seat at a
  time on a manual clock, `clock` without a seat),
  [0120](0120-the-mcp-server-a-private-yuna-on-stdio.md) (`yuna mcp` as one Yuna: its clock, its
  load, its crashes) and
  [0184](0184-the-ipcs-socket-one-per-seat-the-users-alone-its-bounds-mcps.md) (the socket of
  `yuna mcp`'s seats, expected at M2.12); superseded in part by
  [0227](0227-the-front-as-built-its-bounds-its-children-and-the-programs-logs.md) (a call's line
  forwarded as it is)
- Date: 2026-12-25

## Context

[ADR-0138](0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md) gives each seat a Yuna of its
own and leaves the design of the front to this milestone: one MCP connection, which an agent's
subagents share, must serve several of them.

Read on 2026-12-25:

- **Idle servers.** Twelve `yuna mcp` ran on the owner's desktop, one for each agent session open.
  One had been used. Each other one held 24.7 MiB of anonymous memory and 34 threads: a whole
  compositor, for nothing. A process of the same binary that loads no Mesa, `yuna msg subscribe`,
  holds 0.5 MiB of anonymous memory and one thread.
- **The start.** `seat create` is answered within 69.6 ms at 1080p and 74.5 ms at 4K at the longest,
  counted from `yuna mcp`'s own start, on llvmpipe
  ([measurements](../measurements.md#the-parity-scripts-timed-tier)), for a budget of 100 ms
  ([ADR-0100](0100-the-budgets-of-yuna-mcp-at-their-conditions.md)).
- **The field** ([survey](../survey.md#one-mcp-connection-several-workers)). MCP 2026-07-28 advises
  that a call against an unknown handle return a tool error that says so. Playwright's and Chrome
  DevTools' servers start their browser at the first call, and start it again after a crash;
  DevTools had a bug filed because old page ids then named other pages.
- **The code.** Every id counter starts at 1. The MCP server and the IPC socket each empty the
  compositor's one stream of events, so that both in one Yuna would share its events between them.

## Decision

The owner chose, on 2026-12-25:

- **`yuna mcp` is a front with no compositor.** It speaks MCP on its standard input and output and
  loads no Mesa. Each `seat create` starts a Yuna for that seat, and nothing starts before.
- **A dead seat is told, never restarted.** The calls in flight fail at once with the cause: the
  signal, the exit status, the panic's message. Its handle stays dead, later calls say so, and the
  agent creates another seat. The other seats go on.
- **The tools stay the same.** `clock` gains an optional `seat`; `rest` has one already. Without it,
  each acts on the only live seat, else is refused with the seats named.
- **16 seats at most** live on one connection.
- **No IPC socket on `yuna mcp`'s seats for now**: no project asks for one.
- **Another seat for a script is another `yuna --headless --agent-seat`.** The IPC gains no command
  for it, and a test of two `wl_seat`s in one compositor stays in a compositor that has them.

Chosen as implementation, after a challenge of the first draft:

- **The child is today's MCP server with one seat**, behind a hidden option of the same binary, run
  from `/proc/self/exe` with the front's environment. It speaks MCP's lines on a socket pair. So the
  tests of one server run on it unchanged, and the front has its own.
- **The front alone speaks MCP's revisions**: it answers `initialize` and `tools/list`, and tells
  the child which revision its client chose. It forwards a call's line to its seat's Yuna as it is.
- **One reply for each request, or none once cancelled, whatever a child does.** The front knows
  every request in flight and its seat. It refuses an id already in flight, reads a dead child's
  socket to its end before it fails the calls left, and drops a line cut short. A property test
  holds this on a model without processes.
- **No seat stalls another.** Each child has a bounded queue of requests; past it, that call alone
  is refused. A call still unanswered after `MAX_WAIT` and a margin is answered that no answer came
  and that the action may still happen, so that an agent does not blindly repeat a click.
  `seat close` always works, by SIGKILL at its bound.
- **Every process ends with the front.** Each child has SIGKILL as its parent-death signal and a
  session of its own, as Xwayland does today; its programs' init dies with it
  ([ADR-0174](0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)). A front that
  stops normally closes its children's sockets and lets them end their programs first.
- **The seat's Yuna is not its programs' init**, which ADR-0174 and
  [ADR-0175](0175-yuna-process-and-its-second-executable-yuna-init.md) left open: it would see and
  give the namespace's pids, not the ones the agent's shell sees.
- **Ids stay distinct between seats.** Each seat counts its outputs, windows, programs and captures
  from a start of its own, a million apart, the first seat's as today: an id given with the wrong
  seat is refused, not taken for another window.
- **Bounds.** Those of one server become each seat's, but the captures encoded at once, which the
  front bounds for all of them, and the programs' logs, whose bound is lowered so that 16 seats fit
  a runtime folder. The milestone writes the totals.
- **Tools that only read** carry `readOnlyHint`, without which Claude Code and Codex send a server's
  calls one at a time. `capture` waits for it until a second capture of a seat waits its turn
  instead of being refused.
- **The front sweeps** the folders that killed servers left, at its start, rather than each child
  inside `seat create`'s 100 ms.

## Alternatives considered

- **The first Yuna serves its siblings**: no process more, but its crash or its stall takes every
  seat, against what ADR-0138 is for.
- **One seat for each `yuna mcp`**: nothing to build, but subagents would share one pointer and one
  keyboard.
- **The tools written over the IPC socket**, each child a plain `yuna --headless --agent-seat`: one
  kind of Yuna, but captures, input, accessibility and programs would all enter the socket's public
  contract.
- **A dead seat restarted under its handle, and said so**: nothing to create again, but the agent
  may act on an empty seat it takes for its own.
- **An IPC socket on each seat now**: scripts could act on an agent's seat, but two readers of the
  events must be made first, and any program of the user could command those seats.
- **A spare Yuna kept ready**: a faster second seat, for a compositor's memory held for nothing.

## Consequences

- An agent session that never uses Yuna costs a small process instead of a compositor.
- Ten seats cost what ADR-0138 accepted, and the front.
- 16 seats at 4K on llvmpipe hold about 1.3 GiB before any program (81 MiB each, measured on
  2026-11-18).
- The measures must follow the seats' Yunas, not the front: `instances.rs` and the parity script
  read the first process they find today. `seat` gives its Yuna's pid for them.
- The clock, the frames and the crashes of one seat are its own; several seats may each step a
  manual clock.
- Vulkan as the default (M2.9) lengthens the start on the processor: the 100 ms are measured again
  then.

## Validation and reconsideration

Checked at M2.12a: a Yuna killed, stopped or stuck fails its own calls alone; a front killed by
SIGKILL leaves no process; ten seats started together meet ADR-0100's budgets, timed on the owner's
go. The front's own memory is an estimate until then. Proposed again if a project needs `yuna msg`
on an agent's seat, or if `seat create` misses its budget.
