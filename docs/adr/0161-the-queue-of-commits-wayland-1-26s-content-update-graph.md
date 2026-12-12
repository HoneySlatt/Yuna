# 0161. The queue of commits: wayland 1.26's content-update graph

- Status: Accepted
- Date: 2026-12-12

## Context

[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 1
asks for a queue of pending commits per surface: a commit applies only when what blocks it
clears, a synchronised subsurface's parent among them. M2.6 builds it alone, in the pure crate
`yuna-surfaces` that [ADR-0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)
placed, and M2.16 wires it. Which commits wait for which is the queue's first rule.

wayland 1.26.0's `wl_surface.commit` now states it as a graph (`wayland.xml`, read 2026-12-12):
"A commit request atomically creates a Content Update (CU) from the pending state"; a CU is sync
(SCU) when the surface is effectively synchronised at the commit, desync (DCU) otherwise; "the CU
has a dependency on the CU in front of it and to the SCU at end of the queue of every direct child
surface if that SCU exists and does not have another dependent"; "Other interfaces may add CU
constraints"; "All DCUs which do not have a SCU in front of themselves in their queue, are
candidates. If the graph that's reachable by a candidate does not have any unsatisfied
constraints, the entire graph must be applied atomically"; and when a surface becomes effectively
desynchronised, "all SCUs in its queue which are not reachable by any DCU become DCUs and
dependency edges from outside the queue to these CUs are removed".

The field ([survey](../survey.md#the-queue-of-commits-the-rivals-and-the-protocol)): Mutter and
KWin tie a synchronised child's committed state to its parent's commit, and hold the whole group
while any part waits on a fence; wlroots ties it at the parent's apply; Smithay, at a desynchronised
parent's commit, caches and applies each synchronised child's *pending* state, committed or not
(`src/wayland/compositor/tree.rs:257-279` at `4b54d2f`). Yuna's protocol modules match Smithay
today (ADR-0159), and ADR-0159 kept the one case where that differs, a detached nested synchronised
subsurface, for M2.6 to close.

## Decision

- **The queue is the content-update graph, as wayland 1.26 writes it.** Each commit of a surface
  makes a content update numbered in that surface's own order, from 1. It is sync or desync by the
  surface's effective sync at the commit. It depends on the update in front of it in its
  surface's queue, and on the last sync update of each direct child that no other update depends
  on yet. A desync update with no sync update in front of it is a candidate; when nothing in the
  graph it reaches is still constrained, that whole graph applies at once, in one batch, a parent
  before its children.
- **A surface that becomes effectively desynchronised**, by `set_desync`, by its parent becoming
  so, or by its `wl_subsurface` destroyed, turns its sync updates that no desync update reaches into
  desync ones, and drops the edges into them from outside its queue, as the text says. A detached
  child's committed updates then apply once their own constraints clear; those an update of a
  parent still reaches stay in that parent's graph.
- **A child's state that was set but not committed never applies with its parent.** That is the
  protocol's and Mutter's, KWin's and wlroots' behaviour, and closes ADR-0159's detached nested
  case.
- **A constraint on any update of a graph holds the whole graph**: a late fence on a video
  subsurface holds its window's update, so the window never shows half its new state.
- **Checked against the text.** The crate's tests hold a plain reference model of the 1.26 text,
  slow and obvious, and property tests compare the crate with it on random sequences.

## Alternatives considered

- **Smithay's behaviour**, a synchronised child's pending state applied at its desynchronised
  parent's commit: M2.16's comparison of recorded streams would match exactly, but it is against
  the protocol, Smithay alone does it, and it leaves with Smithay at M2.19.
- **wlroots' behaviour**, a child tied at its parent's apply rather than its commit: simpler, but a
  child and its parent can then show at different times, which the 1.26 text rules out.

## Consequences

- The queue's behaviour differs from Smithay's in that one case. M2.16 compares recorded request
  streams without blockers, where both stores apply within the commit, and lists that difference
  with the story that shows it.
- A sync child's fence holding its parent is part of the late-fence scenario.
- Walking a tree is linear in its depth, where Smithay's is about cubic ([debt](../debt.md));
  depth is bounded by [ADR-0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md).

## Validation and reconsideration

The reference model and the property tests at M2.6; the subsurface stories of WLCS and the parity
script at M2.16. Proposed again if a later wayland release changes the text of `wl_surface.commit`
or `wl_subsurface`.
