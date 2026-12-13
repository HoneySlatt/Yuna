# 0177. A seat's init answered on the state thread, within bounds, until M2.17

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 6
asks that the state thread never wait without need. M2.18a's `yuna-process`
([ADR-0174](0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md),
[ADR-0175](0175-yuna-process-and-its-second-executable-yuna-init.md)) talks to each seat's init
synchronously:

- **Starting a seat's init**, at its first `spawn`, waits for the init's readiness: 5 s at most
  (`START_BOUND`), twice the first time the kernel refuses the namespaces.
- **`spawn start`, `stop`, `freeze`, `thaw`, a seat's closing and Yuna's stop** wait for the
  init's answer: 5 s at most each (`ANSWER_BOUND`). A slowed program's steps do not wait.
- **An answer later than its bound ends the seat**, every program of it: the protocol does not
  track a late answer.

An init answers in milliseconds on a machine that is not starved. On a starved one (a game and a
build at once), an init with no processor time for 5 s would hold the state thread, so every
seat's frames, and then end the agent's programs.

[ADR-0152](0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md) already leaves
two blocking waits of the state thread to M2.17: the X11 manager's shared inbox and its reap.

## Decision

The owner chose, on 2026-12-13:

- **The seats' inits keep their synchronous answers until M2.17**, each wait bounded as above,
  written in the [debt](../debt.md).
- **At M2.17, their answers are read in Yuna's loop**, each MCP call answered when its init's
  answer comes, as the calls that wait already are; a late answer then fails its call alone,
  never its seat.

## Alternatives considered

- **Asynchronous answers at once, in M2.18a**: ADR-0082 met now, but a large step more before
  M2.18a closes, on code M2.17 and M2.19 change again.
- **In M2.18b**, beside the replies bounded in bytes: the same part of the code, but a second
  change of the state thread's waits apart from M2.17's.

## Consequences

- M2.17's milestone names the seats' inits beside the X11 manager.
- Until then, a starved machine can hold the state thread up to 5 s per call, and end a seat's
  programs; the debt and `spawn`'s description say so.

## Validation and reconsideration

Proposed again if an agent's runs show an init's answer near its bound on the owner's machines.
