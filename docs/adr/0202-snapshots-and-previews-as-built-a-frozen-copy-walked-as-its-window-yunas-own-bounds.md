# 0202. Snapshots and previews as built: a frozen copy walked as its window, Yuna's own bounds

- Status: Accepted
- Date: 2026-12-24

## Context

[ADR-0198](0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md) gives the
scene two nodes: a snapshot, which keeps drawing what a window drew, and a preview, which draws a
live window again. It sets the clients' bounds, and leaves to M2.7c the bound of Yuna's own
snapshots, what a snapshot stores, and how a list tells the entries that make one image. Building
them raised questions it does not answer: what may be frozen, what happens to a snapshot inside a
window that is frozen or previewed, and what shows while the scene is locked.

## Decision

Made at M2.7c within ADR-0198:

- **A snapshot is a copy of the window's nodes**, its group and all it holds, drawn by the walk
  that draws the live tree. At its window's place and size it gives the same entries, to the
  pixel, at every scale and output transform. The bound of 65,536 counts every node copied, groups
  included, so that it bounds the memory.
- **Both name a group**, fixed at their creation. A snapshot freezes the group as the batch has
  it at that point: a batch that freezes a window, then destroys it, keeps its image. A group no
  output could draw freezes as nothing.
- **Both stand for the window's group.** They have their own place, size, opacity and clip; the
  window's own opacity and clip count too. The window is stretched from its size to theirs, along
  each axis; round corners take the lesser stretch, and stay round. A snapshot snaps its corner to
  the pixels if its window did, a preview always.
- **The marks are kept.** A snapshot keeps the marks of its window and of the groups above it,
  *never captured* and *cursor* alike, and nothing clears them. A preview reads its window's as
  they are. A capture that blanks the window blanks both, whole, in their own name.
- **Neither draws while the scene is locked**, even marked shown while locked: a window's content
  never passes the lock through another node.
- **One level.** Inside a window drawn through a snapshot or a preview, no other snapshot or
  preview is drawn or copied. A preview in the window it draws therefore ends.
- **A list names the window's own nodes**, and gives the runs of entries drawn through each
  snapshot or preview (`RenderList::throughs`): next to each other, a run is the image ADR-0198
  has the renderer make. The latch finds an entry's record by the pair of the two nodes, in a map
  apart, which a view that draws neither never reads.
- **Yuna's own snapshots have the clients' bounds again, counted apart**: 1,024 snapshots, 65,536
  nodes and the same budget of bytes, with no share per client. The owner of a snapshot is its
  node's.
- **The budget is zero until the core gives it.** Lowered under what the snapshots hold, it ends
  none; a new one is inert until enough have gone.

## Alternatives considered

- **Freezing the last list's entries**: less memory, and the wording of ADR-0133. An entry is in one
  view's pixels: at another scale, or on another output, its edges would be rounded twice.
- **Keeping the window's nodes alive, hidden**: no copy, but the client's bounds would count a
  window it closed, and a resize's crossfade needs the window as it was and as it is.
- **No budget for Yuna's own**: Yuna is trusted, but its bugs are not. A theme's crossfade that
  leaks would grow without a word.
- **A smaller budget for Yuna's own**: a theme's crossfade or an output's transition may freeze
  every window an output shows, as much as the clients' together.
- **Previews inside previews**: a preview of the overview would draw itself without end, or need a
  depth of its own to bound.
- **An index in each entry instead of runs**: it grew every entry and every record, and cost each
  latch about 11 instructions an entry, whether it drew a preview or not.
- **Refusing a batch that freezes what no output draws**: the core would have to know the
  bounds it passed; ADR-0188 has a bound reached be load, never a bug.

## Consequences

- `NewBuffer` gives a buffer's bytes, at least 1. While the scene uses a buffer, the first figure
  given holds.
- Freezing costs its window's nodes once, in the batch. What lies outside the group's box is
  copied too: the core freezes windows, not a workspace's strip.
- A preview costs its window's walk again, and its changed entries. The core draws previews of
  windows, few at once: a preview of 1,500 windows costs what an output of 1,500 does.
- A snapshot of a client's window counts for the client only if its node is the client's: the core
  makes it so. It places a window's snapshot beside the window, not inside, or its preview would
  not show it.
- With both budgets full, snapshots reference 16 screens of each output's pixels: 506 MiB for one
  4K output, 88 MiB for the lowest tier's panel. Most of it is memory the windows hold anyway.
- The limits are listed in [debt](../debt.md#the-scene).

## Validation and reconsideration

Evidence: `crates/yuna-scene/tests/scenes/snapshots.rs`, `previews.rs` and `release.rs`: a test for
each bound on both sides, and for each release. The reference rasteriser's property test puts a
snapshot and a preview at the place of random groups, at 1, 1.25 and 1.5 under the eight
transforms, and compares every entry. Random batches check, after each, that the counts are those
of the snapshots that exist, and within the bounds. Memory and instructions:
[measurements](../measurements.md). Not verified: on a real session, since nothing wires the scene
before M2.8. Reconsidered with ADR-0198, when Stage 6 designs the effects.
