# 0162. `yuna-surfaces` stores the core's record; the modules keep their copies

- Status: Accepted; supersedes in part
  [0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md) (the
  boundary's calls, and where `DoubleBuffered` goes); superseded in part by
  [0211](0211-a-commit-waits-in-its-queue-until-its-buffer-is-drawn.md) (the boundary's
  calls and the modules' type while Smithay's store runs)
- Date: 2026-12-12

## Context

A commit that waits ([ADR-0161](0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md))
must keep the state it carries until it applies: ADR-0159 says "as numbered copies, never as one
slot". That state has two parts. The core's: the buffer and what must follow it (damage, frame
callbacks, presentation feedback, a syncobj release point, regions, the children's positions and
order). Each protocol module's: colour management's description, the X11 shell's serial, more
later. ADR-0159 places `yuna-surfaces` as the queue and "the surfaces' store", holding "records
whose types the core defines: it names no module's type", and the boundary as two calls per
module, applied and destroyed.

The field: Mutter and KWin keep a buffer and its sync points in one record per update; wlroots
copies each extension's state per update and never merges them. A game's or a video's commit
nearly always waits on a fence, so the waiting path is the common one, and the bar asks that
Yuna's own code allocate nothing a frame.

## Decision

- **The crate holds the graph and the core's record.** `yuna-surfaces` keeps, per surface, the
  core's record pending, one copy per waiting content update, and current. The record's type is
  the core's, a parameter of the crate's types; the crate needs of it a merge of a newer copy onto
  an older one that returns what it displaced (a buffer, a feedback), for the core to release.
- **Each module keeps its own state** in its own records by surface, as ADR-0159 decided, in a
  generic double-buffered type from the crate, `Buffered<T>`: pending, numbered copies, current. A
  module copies its pending state at a commit only when it changed since its last copy, and an
  apply through number n makes its newest copy at or below n current. A module is called only for
  surfaces it holds state of.
- **The boundary, restated whole** (ADR-0159's "the parties", its boundary). The boundary is
  Yuna's handling of commits (`state.rs`); it tells each module of Yuna's own:
  - with Smithay's store, today: that the surface applied, when Smithay applies its state, and that
    it was destroyed: two calls;
  - with Yuna's store, from M2.16: that the surface committed update n, that it applied through n,
    and that it was destroyed: three calls. With Smithay's store from M2.16 on, the boundary tells
    the commit and the apply together, at Smithay's apply, which is Smithay's behaviour, so that a
    module holds one type under both stores.
  Registering a module is one line in each call.
- **`DoubleBuffered`, restated** (ADR-0159's "each module keeps its records", its last sentence).
  The pending and current pair stays `DoubleBuffered`, in `yuna`'s `surfaces.rs`, until M2.16, when
  the modules take the crate's `Buffered<T>` under both stores and `DoubleBuffered` is removed.
- **The crate's contract**, documented in its code: the inputs are a surface made (with its
  client), a commit, the tree's changes (a parent, sync or desync, a detach), a surface destroyed,
  a client gone, a constraint cleared or failed
  ([ADR-0163](0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md)), a
  transaction opened or a member's update tagged
  ([ADR-0165](0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md)),
  and the time passed. Each input returns what it caused: batches of applies, each a surface and
  the number it applied through, a parent before its children and a transaction's members in one;
  transactions done, with the members applied and excluded; the tokens and copies it dropped; the
  refusals of [ADR-0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md);
  the next deadline to arm.

## Alternatives considered

- **The graph alone in the crate, every copy kept by the core and the modules**: the smallest
  crate, but the state that must follow a buffer would be split across modules, and a displaced
  buffer's syncobj release point could be lost, which blocks a Vulkan client. The store would also
  leave the crate ADR-0159 made for it.
- **One record per update naming every module's state**: one place to read, but every module added
  changes it; ADR-0159 rejected it.

## Consequences

- A fence-blocked game's commit copies the core's record and, of the modules, only what changed.
- The boundary has three calls from M2.16; ADR-0159's boundary otherwise holds.
- The crate is generic over the core's record; its tests use a record of their own.

## Validation and reconsideration

The crate's tests at M2.6; allocations and instructions per commit measured on the model at M2.6,
in Yuna at M2.16. Proposed again if a module's state must follow the buffer, which would move it
into the core's record.
