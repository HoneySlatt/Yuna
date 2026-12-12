# 0163. Constraints: tokens the core gives; the transactions' time, the crate's

- Status: Accepted
- Date: 2026-12-12

## Context

A content update ([ADR-0161](0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md))
may wait on its buffer's GPU work (an implicit dma-buf fence or a `linux-drm-syncobj-v1` acquire
point), a `fifo-v1` barrier, a `commit-timing-v1` target, or a transaction across windows
([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 1).
Blockers are descriptors on the event loop: no thread waits. `yuna-surfaces` is pure: it reads no
clock and no descriptor ([ADR-0151](0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)),
and the clock owns every deadline ([ADR-0118](0118-frames-presentation-times-and-the-clock.md)).
The 1.26 text lets other interfaces add constraints.

The field ([survey](../survey.md#the-queue-of-commits-the-rivals-and-the-protocol)): a fence that
never signals holds its surface for good in wlroots, Mutter, KWin and Hyprland; a wait that cannot
be set up applies the commit at once in KWin, Hyprland and Mutter; wlroots releases a commit on an
eventfd error.

## Decision

- **A constraint is an opaque token the core gives.** The core keeps what it stands for and waits
  on its descriptor: a fence, a syncobj point's eventfd, a FIFO barrier, a commit-timing target
  armed on the clock. It tells the crate when a token clears or fails. The crate knows no
  protocol.
- **The crate keeps only its transactions' time**, as a `Duration` the core passes in, and answers
  the next deadline for the core to arm.
- **Tokens are unique and never reused.** A second clear, or a clear of a token the crate does not
  hold, does nothing. A surface destroyed, a merge and a client gone return the tokens they drop,
  so that the core closes their descriptors.
- **A failed constraint clears as if satisfied**, and the core logs it: a fence signalled with an
  error, a wait that cannot be set up. A surface never freezes on an error. A fence that never
  signals holds its graph alone.
- **A commit-timing target clears at the deadline of the first refresh at or after it**
  (ADR-0118), the core's work, so that a frame never shows a refresh late.
- **`fifo-v1` is ignored for an effectively synchronised surface**, as its text asks; the crate
  answers whether a surface is.

## Alternatives considered

- **Every wait a token, the transactions' timeout too**: a simpler crate, but the timeout would
  leave the model, and the column of three, M2.6's done-when, could not be a scenario on it.
- **Typed blockers in the crate (fence, FIFO, target)**: the crate could order targets itself, but
  it would repeat the clock's deadline rules, and each new protocol would change it.

## Consequences

- PLAN's "blockers as descriptors" holds: the descriptors are the core's, the crate holds tokens.
- A protocol that adds a constraint changes the core, not the crate.
- The core keeps each token's kind, for MCP's `frames` causes.

## Validation and reconsideration

The late-fence scenario, with a failed fence and a token cleared twice, on the model at M2.6.
Proposed again if a constraint needs the crate to know its kind.
