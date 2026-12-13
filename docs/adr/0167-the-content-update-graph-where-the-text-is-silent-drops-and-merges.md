# 0167. The content-update graph where the text is silent: drops and merges

- Status: Accepted; supersedes in part
  [0166](0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)
  (the merge at the bound)
- Date: 2026-12-13

## Context

[ADR-0161](0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md) makes Yuna's queue of
commits wayland 1.26's content-update graph, as written. The text never drops an update: it says
nothing of a destroyed surface's waiting updates, nor of a client gone, and `wl_subsurface.destroy`
"takes effect immediately"; of a parent destroyed it says only that "the sub-surface is unmapped".
[ADR-0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md) and
[ADR-0166](0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)
add a merge at the bound, which the text does not have either. Building `yuna-surfaces` (M2.6), its
property tests and reviews found sequences where a literal reading, once updates are dropped or
merged, holds a queue for good, freezes a window until a transaction's deadline, or loses a
module's copy. Each rule below is the smallest found that keeps every queue live, and gives the
text's result wherever nothing is dropped or merged. *Live* means here: once every hold clears,
every waiting update can apply without waiting for a commit still to come.

The agent decided these rules while building the crate, after its reviews; the owner approved them
on 2026-12-13.

## Decision

- **What "reachable by a DCU" counts.** When a surface becomes effectively desynchronised, its sync
  updates that no desync update of *another* surface reaches become desync. A desync update of the
  surface's own queue, behind a sync one, never counts: it cannot apply while that sync update is
  in front of it. Without drops, both readings give the same result.
- **A parent destroyed.** Its children become roots, effectively desynchronised, and the rule above
  runs on them: their updates apply on their own. Smithay differs: it orphans the children, but
  a child whose own sync flag is set stays effectively synchronised without a parent
  (`compositor/handlers.rs:549` at `4b54d2f`), and its commits never apply again until it is
  attached anew.
- **The rule runs after a drop too**, in two steps. When updates are dropped (a surface destroyed,
  a client gone, a subsurface made inert):
  - The rule runs on the surfaces the dropped updates' edges led to, walking down from them,
    parents before children, at a cost of the graph reached. On an effectively desynchronised
    surface it applies as the text says. On an effectively synchronised one it covers the sync
    updates in front of its last desync update: such an update stayed sync only because another
    surface's desync update reached it, and no parent's commit can take it now, since a commit
    takes a child's last sync update alone.
  - Then each of those sync updates, the ones the dropped updates reached, that still cannot apply
    once every hold clears becomes desync, one at a time, by its surface's depth, then id, then its place in its queue, each checked after
    the ones before. A desync update can apply once every hold clears when every sync update in
    front of it can; a sync update can when such a desync update reaches it (the least fixed point,
    from the candidates). Re-parenting a surface under its former child can leave two queues each
    holding a sync update that only a desync update waiting behind the other's reaches; once the
    update that reached both is dropped, both would wait for good. Before any drop every desync
    update can apply, and a sync update the drop did not reach keeps what kept it; so this step
    changes nothing where the text gives a result, and checking the updates the drop reached is
    enough. That claim is argued and fuzzed, not proven: the liveness property checks it.
- **The merge at the bound, restated whole** (ADR-0166's). A surface holds at most 32 waiting
  content updates. A 33rd commit merges into the newest one waiting:
  - The newer state is laid over the older's. What it displaces is released as if the client had
    replaced it before committing: a buffer through its reference count, never while shown; a
    presentation feedback `discarded`; a syncobj release point signalled. Past 16 rectangles,
    merged damage is their bounding box; past 16 frame callbacks, the extra ones are answered at
    once.
  - **Its number and kind**: the older's. `Surfaces::commit` returns that number, which the core
    passes to every module's `Buffered::commit`, which replaces its copy at that number, so that a
    module holds at most one copy per waiting update. The merged update stays sync or desync as the
    older was: taking the newer's kind can make re-parenting hold a queue for good. Past the bound
    only, a sync commit merged into a desync update shows before its parent's next commit.
  - **Its constraints**, by class. `Content` tokens: the newer's replace the older's when it brings
    new content; otherwise the older's stay, with its buffer, and the newer's are dropped. `Own`:
    the newer's replace the older's. `Order`: the older's stay, the newer's are dropped. Every
    dropped token is returned to the core.
  - **Its children's dependencies**: the newer's, and the older's on children the newer took
    nothing from; where both took an update of the same child, the newer's alone, as it is later in
    that child's queue. The text gives a child's sync update no other way to apply with its parent.
  - **Its FIFO barrier and transaction**: the newer's `set_barrier`, part of the record and not a
    token (the wait on a barrier is the `Order` token above), and the newer's transaction tag,
    unless the merged update stays sync, which drops the tag: a held sync update would keep its
    parent's graph waiting until the deadline. A member the transaction still waited for, whose
    tag the older update or the commit carried, leaves it when none of its updates holds the tag
    any more: superseded, in neither of its lists.

## Alternatives considered

- **The literal text after a drop**: a sync update whose last path from a desync update was dropped
  stays sync, and its queue waits for ever; the property tests found it.
- **Counting only desync updates that can apply, in the first rule itself**: it changes results the
  text gives, a child's update applying apart from its parent's committed with it.
- **Counting only candidates**: simpler, and it turns desync a sync update that a held desync update
  can still apply.
- **The rule after a drop on every surface of the store**: obviously complete, and a destroy then
  costs the whole store; the tests' reference model does it, and the crate is checked against it.
- **A merged update taking the newer's number**: the modules' copies then need to be told of each
  merge, a fourth call of the boundary, or they drop a copy a waiting update still needs.
- **A tagged commit merged into a sync update keeping its tag**: its member never becomes ready, and
  its parent's window freezes until the transaction's 200 ms deadline.

## Consequences

- The crate's reference model states the same rules, so the property tests compare the crate with
  the text plus these rules; scenarios name each sequence that found one.
- A surface's update numbers advance by one per new update, not per commit.
- The second step after a drop runs only when the dropped updates had taken children's sync
  updates; its cost is the graph reached, not measured.

## Validation and reconsideration

`yuna-surfaces`' scenarios and its three properties, one of them built to cut paths two levels up
and to re-parent a surface under its former child, each run at 400,000 cases
([measurements](../measurements.md)). Proposed again if a
later wayland release says what happens to a destroyed surface's waiting updates.
