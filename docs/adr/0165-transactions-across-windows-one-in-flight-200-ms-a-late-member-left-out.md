# 0165. Transactions across windows: one in flight, 200 ms, a late member left out

- Status: Accepted
- Date: 2026-12-12

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md): "A layout transaction is
one batch: the core holds it until its surfaces have committed or its timeout passes, a late
surface excluded, so that a column's three windows show their new size in one frame". The
ROADMAP's scenario: "A column with three windows changes width | all three show their new size in
one frame, or after the timeout". M2.6's done-when names it. No ADR gave the timeout.

The field ([survey](../survey.md#the-queue-of-commits-the-rivals-and-the-protocol)): niri holds a
transaction up to 300 ms, fixed at its creation, waits again for a late window at each new
transaction, and relies on throttling resizes so that one transaction is in flight; sway holds up
to 200 ms, keeps one transaction in flight and one pending that gathers later changes, and waits
again for a late window whenever the next transaction sends it a new configure.

## Decision

- **A transaction is the core's**, opened for a layout change that resizes windows, with its
  members and its deadline. It is a constraint
  ([ADR-0163](0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md)) on each
  member's tagged content update, kept by `yuna-surfaces` with its time.
- **One in flight, one pending.** Changes made while a transaction is in flight gather into one
  pending transaction, opened when the first completes; a 1,000 Hz resize never opens a thousand.
- **A member's tagged update** is the one that acks the configure of the transaction (xdg-shell),
  or the one that follows the sync counter's value asked (X11).
- **Ready when every member's tagged graph waits on nothing but the transaction**, its subsurfaces
  included: a video subsurface's late fence holds its window. Then every member applies in one
  batch, with the layout's own operations; the core is told which members applied and which were
  excluded, and draws an excluded window at its new place with its old content.
- **Timeout: 200 ms.** At the deadline the ready members apply in one batch and the late ones are
  excluded; a late member's tagged update applies alone when it is ready.
- **A late member is left out until it catches up.** A member excluded at a deadline is not waited
  for by later transactions until it makes a tagged commit; a commit that is not tagged, a game's
  frame that ignored the configure, does not bring it back. A hung client costs the layout one
  timeout, not one per change.
- **A member destroyed, or its client gone, leaves at once**, so that closing a window never makes
  the others wait.

## Alternatives considered

- **300 ms, niri's**: more chance that a slow client (a browser at 4K on the lowest tier) keeps the
  column consistent, but a longer stall of the whole column when a client hangs. 200 ms favours
  fluidity: a slow window shows briefly at its old size rather than the column frozen.
- **Wait again for a late member at each transaction**, niri's and sway's: simpler, and a hung
  client then costs a timeout at every resize.
- **A transaction per change, no pending one**: clients flooded with configures during an
  interactive resize, and transactions piling up.

## Consequences

- The timeout is a named constant; M2.6 tests it on the model, M2.16 in Yuna.
- X11 windows take part through their sync counter, M2.17's manager included.

## Validation and reconsideration

The column of three on the model at M2.6: all three in one batch; a late member excluded at 200 ms
and not waited for at the next; a member destroyed; a sync child with a fence; an X11 member; the
ack of a superseded configure. Proposed again if the owner sees a column freeze or tear on the
desktop.
