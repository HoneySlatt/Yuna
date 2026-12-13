# 0176. A gone Yuna's folders swept whole; a seat's nested namespaces its own

- Status: Accepted; supersedes in part [0093](0093-a-call-that-waits-for-the-seats-events.md) (how `yuna mcp`'s folders are locked and swept) and [0174](0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md) (which processes are a seat's)
- Date: 2026-12-13

## Context

M2.18a pays the last debts of `yuna mcp`'s folders and closes a gap in
[ADR-0174](0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md)'s membership.

- **The folders.** [ADR-0093](0093-a-call-that-waits-for-the-seats-events.md) has `yuna mcp`
  lock a file in each of its folders, and sweep at start the folders whose lock it can take.
  Three kinds of folder were never swept ([debt](../debt.md#the-mcp-server)):
  - a folder whose making a crash cut, between its `mkdir` and its lock file
    (`.yuna-mcp-<pid>-<n>-starting`);
  - a folder with no lock file;
  - a homes' folder a program made again with `mkdir -p` after a cleaner of the temporary folder
    removed Yuna's.
  Since Claude Code ends its server with SIGKILL after half a second, a killed Yuna is the usual
  end, and each kind piles up.
- **Nested namespaces.** ADR-0174 makes a process a seat's when it is in the seat's PID
  namespace. bwrap, Flatpak, Chromium's sandbox and Steam's pressure-vessel make namespaces
  nested in it: a Wayland client started in one was named by no program once its launcher had
  exited, and was not the seat's by that rule.

## Decision

The owner chose, on 2026-12-13:

- **Each folder is locked on itself, from its `mkdir` to its Yuna's end.**
  - The lock is an `flock` on the folder's own descriptor, kept for Yuna's life; a rename keeps
    it. The lock file stays, locked too, for the builds before this one.
  - A Yuna whose half-made folder another's sweep took in the instant before its lock makes
    another.
- **The sweep removes every folder of its kind that no living Yuna holds**, named or half-made:
  one whose own lock and lock file's lock it can both take, the lock file's when it has one.
  - A folder whose lock file another process holds, a running Yuna of an earlier build, is kept.
  - A link is not followed; a folder another user owns is left.
  - Where a directory's `flock` is refused (NFS), the lock file alone decides, as before.
- **A process is a seat's when it is in the seat's PID namespace, or in one nested in it**: in
  any case, under the seat's init. It is a program's when it is under that program's guardian,
  in whichever namespace. The init's own pids count only while the init lives, so that a pid
  another process took is never claimed.

## Alternatives considered

- **The lock file alone, written before the folder is named**: no lock covers the instant
  between `mkdir` and the file's creation, and a folder that never got one is never swept.
- **Sweeping by the pid in a folder's name**: a pid is reused, and another Yuna's folder would go.
- **Nested namespaces left out**: an agent's sandboxed program would lose its windows' program,
  and a seat's closing would rely on the namespace's kernel teardown alone to end them.

## Consequences

- M2.18a builds both, with their stories: a half-made folder, a lockless one and a homes' folder
  made again are swept at the next start; a held one is kept; a client in a nested namespace is
  its program's.
- Two stories of `tests/mcp.rs` that asserted a lockless folder kept now assert it removed.
- A Yuna older than the lock files (before M1.11) that still runs loses its folder; so does a
  Yuna of the build before this one, caught in the instant between its `mkdir` and its lock
  file. Both are written in the debt.

## Validation and reconsideration

Checked by the stories above, in both of ADR-0174's modes. Proposed again if a platform Yuna
targets refuses directory locks where the lock file alone cannot decide.
