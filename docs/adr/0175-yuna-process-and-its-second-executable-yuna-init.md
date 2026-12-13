# 0175. `yuna-process`, and its second executable `yuna-init`

- Status: Accepted
- Date: 2026-12-13

## Context

[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) lists
`yuna-process` among the crates of level 2, and [the map](../../crates/map.toml) lists it, not
yet made. [ADR-0152](0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md) and
[ADR-0156](0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md) left the spawner of programs
and the `SO_PEERPIDFD` declaration to it.

At `41fdd09`, the process code sits in the transitional crate `yuna`:

- **`process.rs`**: descriptors, the limit of open files, the peer's pidfd, `/proc`'s readers,
  reaping.
- **`mcp/programs/`**: the programs, their environment, folders and homes.
- **Xwayland's `server.rs`**: a second list of the environment's variables
  ([debt](../debt.md)).
- **The random numbers of the programs' folders** are read from `/dev/urandom`, which a sandbox
  may lack.

[ADR-0174](0174-agents-programs-in-a-namespace-per-seat-its-init-yuna-init.md) puts each seat's
programs under an init of Yuna's own, the pid 1 of a namespace:

- **It must be a program that is executed.** A process that Yuna forks and that never execs keeps
  a frozen copy of Yuna's memory: what Yuna frees after the fork stays held. Being forked from a
  process with threads, it may also call only async-signal-safe functions.
- **The map.** After M2.19 `yuna` is of level 4, and may depend only on level 3 and the crates of
  `level-4-edges`.

## Decision

The owner chose, on 2026-12-13:

- **`yuna-process` is made at M2.18a, of level 2, with `unsafe` code, each module listed.**
  - **It holds:**
    - the spawner of everything Yuna starts: descriptors, the limit of open files, ambient
      capabilities cleared, the parent-death signal and its check, the process group, the pidfd;
    - the seats' namespaces and the requests to their inits;
    - `/proc`'s readers;
    - reaping and ending;
    - the peer's pidfd;
    - the list of variables Yuna passes on, shared by Xwayland and MCP's programs;
    - random numbers, read through rustix's `getrandom`.
  - **It owns no event loop:** it gives descriptors to watch (pidfds, pipes, the inits' sockets),
    and `yuna` registers them in its loop.
  - **It adds no outside library:** rustix, already of level 2, gains its `thread`, `rand` and
    `mount` features.
- **`yuna-init` is a second executable of `yuna-process`.**
  - The same binary is the seat's init or a program's guardian, as its arguments say.
  - Yuna finds it beside its own executable. A library caller that starts programs names its
    path. A Yuna that cannot find it starts no agent's program and says why.
  - The Nix package builds and installs both.
- **Yuna and `yuna-init` speak a private protocol** over a socket pair, descriptors passed beside
  each message:
  - each message is bounded in bytes;
  - the protocol is no public contract: the two binaries are built and installed together, and an
    init of another build is refused at its start.

## Alternatives considered

- **A hidden subcommand of `yuna`** (`yuna __init`): one binary to install. But each seat would
  execute the whole of Yuna's binary for a tiny role, the library's tests would have to name
  `yuna`'s path, and after M2.19 the `yuna` binary, of level 4, would call a crate of level 2
  directly, which the map refuses.
- **An init that never execs**, running in Yuna's forked child: nothing to find or install. But it
  holds a frozen copy of Yuna's memory, and it would be code written without a single allocation,
  hard to read and to change.
- **The init as a binary of `yuna`**: `cargo build -p yuna` would build it. But it breaks the map
  after M2.19, as above.

## Consequences

- M2.18a makes the crate, moves `process.rs` and the spawner into it, and removes Xwayland's
  second list and the `/dev/urandom` read.
- The map gains the crate's entry, its modules with `unsafe` code and their counts. `yuna`'s
  entries for `process.rs` leave it, and `yuna` names `SO_PEERPIDFD` no more
  ([ADR-0156](0156-a-clients-pidfd-at-accept-its-life-read-by-poll.md)'s declaration moves with
  it).
- `yuna`'s tests that start programs need `yuna-init` built. A workspace's build makes it; the
  tests find it as Yuna does.
- A `yuna` binary copied alone runs, but starts no agent's program.

## Validation and reconsideration

- Checked by:
  - the map's script;
  - a test that a missing or mismatched `yuna-init` is refused with its reason;
  - the package job in CI, which runs the installed `yuna` with a program.
- Proposed again if:
  - Stage 2's sibling Yuna per seat ([ADR-0138](0138-agents-seats-one-seat-per-yuna-from-stage-2s-core.md))
    makes the seat's own Yuna the init;
  - installing a second binary proves a burden for a platform Yuna targets.
