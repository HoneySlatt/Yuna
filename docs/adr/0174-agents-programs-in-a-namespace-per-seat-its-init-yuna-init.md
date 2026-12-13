# 0174. An agent's programs in a namespace per seat, its init `yuna-init`

- Status: Accepted; supersedes in part [0117](0117-an-agents-seat-through-mcp-tools-input-keyboard-text-and-closing.md) (which processes a closing seat ends) and [0093](0093-a-call-that-waits-for-the-seats-events.md) (what `spawn freeze`, `thaw` and `slow` stop); superseded in part by [0176](0176-a-gone-yunas-folders-swept-whole-a-seats-nested-namespaces-its-own.md) (which processes are a seat's)
- Date: 2026-12-13

## Context

`yuna mcp` starts an agent's programs through `spawn`, and for each seat a dbus-daemon and an
Xwayland of its own. At `41fdd09`:

- **Each program leads its own process group.** Yuna is the programs' subreaper. It finds their
  processes by walking `/proc`, and signals each one by its pid.
- **A process belongs to a seat** by its lineage, its process group, its Wayland connection or its
  `YUNA_SEAT` variable (`Programs::seat_processes`).
- **`freeze`, `thaw` and `slow` signal the program's process group.**

The [debt](../debt.md#the-mcp-server) this leaves:

- **A `yuna mcp` killed by SIGKILL leaves every program running.** This is the usual end, not a
  rare one:
  - Claude Code stops a stdio MCP server with SIGINT, then SIGTERM 100 ms later, then SIGKILL
    400 ms after that. Yuna's graceful stop takes up to 4 s.
  - Codex sends SIGTERM to the server's process group, then SIGKILL 2 s later. Each program
    leads a group of its own, so the signal misses them.
- **A double fork with `setsid` and `env -i` escapes its seat's closing.**
- **A process that left its program's group runs on** while the program is frozen.
- **The 64 programs are counted by their first process.**
- **A pid may be reused** between the walk and the signal.

The platform, read on 2026-12-13 ([survey](../survey.md#agents-programs-contained)):

- **The kernel's guarantee.** When the init of a PID namespace dies, the kernel kills every
  process in it. Nothing else does this without a live helper:
  - a cgroup's `cgroup.kill` needs a process alive to write it;
  - `PR_SET_PDEATHSIG` reaches only direct children;
  - Sway, KWin, cage and gamescope guarantee nothing once they are SIGKILLed.
- **Making the namespace.** An unprivileged process makes a PID namespace inside a user namespace
  of its own.
  - Debian, Fedora, Arch and NixOS allow it.
  - Ubuntu 24.04 and later refuse it through AppArmor, unless
    `kernel.apparmor_restrict_unprivileged_userns=0`; GitHub's `ubuntu-24.04` runner is one of them.
  - Docker's default seccomp profile and Flatpak refuse it.
- **The MCP clients do not sandbox their servers.** Claude Code and Codex run a local MCP server
  outside their sandbox.
- **What a user namespace changes for its programs:**
  - a setuid binary does not elevate;
  - files of other users show as `nobody`;
  - nested user namespaces work, up to 32 levels (Chromium's and Electron's sandboxes, bwrap,
    Steam's pressure-vessel).
- **What a PID namespace's init is:**
  - It gets only the signals it handles, apart from SIGKILL and SIGSTOP sent from outside.
  - `getppid` gives it 0.
  - Its `PR_SET_PDEATHSIG` fires when the *thread* that made it exits.
- **What `/proc` shows.** A `/proc` shows the pids of the namespace that mounted it.

## Decision

The owner chose, on 2026-12-13:

- **One namespace per seat, made at the seat's first `spawn`.**
  - Yuna starts the seat's init, `yuna-init` ([ADR-0175](0175-yuna-process-and-its-second-executable-yuna-init.md)),
    in new user, PID and mount namespaces.
  - The user namespace maps the user's own uid and gid to themselves.
  - A `/proc` of the namespace's own is mounted, so a program's `getpid` matches its `/proc`.
  - Every program of the seat runs inside, and the programs see one another.
  - Yuna, Xwayland and the seat's dbus-daemon stay outside.
  - Making the namespace at the first `spawn` keeps its cost out of `seat create`'s 100 ms
    ([ADR-0100](0100-the-budgets-of-yuna-mcp-at-their-conditions.md)).
- **The init dies with its Yuna.**
  - It is pid 1 of the namespace, in a session of its own (`setsid`), outside Yuna's process
    group.
  - It ignores SIGINT, SIGTERM, SIGHUP and SIGQUIT, and is never stopped.
  - Its parent-death signal is SIGKILL. It is checked through a pipe whose write end only Yuna
    holds, since `getppid` tells an init nothing.
  - When Yuna ends in any way, the init dies, and the kernel kills the whole namespace.
- **Yuna starts every process from its state thread**, since a parent-death signal follows the
  thread. This is a contract of `yuna-process`, with its test.
- **One guardian per program.**
  - Inside the namespace, a small subreaper (the program's guardian) starts the program and reaps
    every process under it.
  - Orphans stay with the guardian, so a program's processes are exactly the guardian's tree.
  - The guardian reports to Yuna the program's exit status, and the program's pid as Yuna and the
    agent's own shell see it, never the namespace's.
  - The 64 programs are counted by their guardians alive.
- **Signals.**
  - `freeze`, `thaw` and `slow` stop and continue the program's whole tree. The guardian signals
    each process through a pidfd it checked against its tree, again until none is left to stop.
  - Closing a seat sends SIGTERM, then SIGCONT, to every process of its namespace, through
    `kill(-1)` from the init; SIGKILL goes to the init's pidfd 2 s later.
  - Stopping Yuna does the same for every seat.
- **Membership.**
  - A process belongs to a seat when it is in the seat's namespace (`/proc/<pid>/ns/pid`), and to
    a program when it is under the program's guardian.
  - A client that connects from outside a namespace still belongs by its connection
    ([ADR-0156](0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md)).
- **When the kernel refuses the namespaces, the same tree runs without them.**
  - The init and the guardians are subreapers, so a double fork stays in their tree.
  - The init is in a session of its own and ignores the same signals.
  - Its parent-death signal is one it handles: it then SIGKILLs its whole tree, reading `/proc`
    again until none is left, and exits.
  - `kill(-1)` is never sent outside a namespace: the init checks that it is pid 1.
  - What stays open is said: an init that is itself SIGKILLed or ended by the OOM killer at the
    same moment as Yuna leaves its programs. Programs there see the host's `/proc`, and setuid
    binaries elevate.
  - A seat's result names its containment, `namespace` or `tree`.
- **Everything Yuna starts has its ambient capabilities cleared.**
  - This covers the inits, Xwayland and dbus-daemon: whatever Yuna was given (`CAP_SYS_NICE` for
    the session's Yuna, [ADR-0135](0135-priority-against-a-game-amds-master-override-turned-on-at-2b-on-a-measure.md))
    is never passed on.
  - `no_new_privs` is not set: it would only refuse what the user namespace already refuses, and
    it would refuse it on the fallback's path too.
- **What programs lose in the namespace is accepted.**
  - `sudo` and `pkexec` cannot elevate.
  - AppImages cannot mount through `fusermount3`.
  - Rootless podman cannot map users through `newuidmap`.
  - An agent's `kill -9 -1` ends its own seat, never the owner's session.
- **CI runs both paths.** The `check` job lifts the AppArmor restriction, so the namespace path
  runs; tests force the fallback where they test it.

## Alternatives considered

- **A namespace per program**: the finest containment, but the programs of one seat would not see
  one another. `gdb`, `strace` and `pkill` could not reach a sibling, and two Wine programs could
  not share a prefix's `wineserver`.
  [ADR-0105](0105-an-agents-programs-on-a-throwaway-home.md) keeps a seat's programs together.
- **One namespace for the whole `yuna mcp`**, Yuna its init: the least code. But the pids MCP
  gives would be the namespace's, wrong for the agent's own shell, and seats and programs would
  stay contained by guesswork.
- **A cgroup per seat or program** (`cgroup.kill`, `cgroup.freeze`): exact and safe against forks
  while Yuna lives. But a Yuna killed by SIGKILL kills nothing, and CI and containers delegate no
  cgroup.
- **pidfds and parent-death signals alone, no namespace**: the same everywhere, but an init killed
  with Yuna leaves its programs, and `kill -9 -1` reaches the owner's session.
- **bubblewrap as the init**: mature, but a runtime dependency. It always sets `no_new_privs`, and
  gives Yuna no program's exit status.

## Consequences

- M2.18a builds it: `yuna-process`, `yuna-init`, the seats' namespaces, the guardians, the
  fallback, the CI job's setting, and tests in both paths. The tests kill `yuna mcp` by SIGKILL, and kill its
  process group as Codex does, then check that no program is left.
- `Programs::seat_processes`' guesses, and the freezing of process groups, are removed.
- A program's first `spawn` on a seat costs the namespace's making. It is measured at the owner's
  go, on the owner's lowest machine.
- An agent's program behaves differently on Ubuntu, where the fallback runs, and on NixOS: the
  seat's result says which applies.

## Validation and reconsideration

- Evidence:
  - pid_namespaces(7), user_namespaces(7), prctl(2) and the kernel's `kernel/pid_namespace.c` and
    `kernel/exit.c`, read on 2026-12-13;
  - the clients' documentation and sources;
  - a challenge of the first draft, which set the grain at the seat and found the fallback's init
    in Yuna's group.
- Checked by the tests above, in both paths, in CI.
- Proposed again if:
  - a program agents need cannot run in a user namespace;
  - the namespace's making does not fit a `spawn`'s cost on the lowest machine;
  - Stage 2's sibling Yuna per seat ([ADR-0138](0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md))
    makes the seat's Yuna the natural init.
