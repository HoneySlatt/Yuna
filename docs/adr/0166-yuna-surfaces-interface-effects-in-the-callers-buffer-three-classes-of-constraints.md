# 0166. `yuna-surfaces`' interface: effects in the caller's buffer, three classes of constraints

- Status: Accepted; supersedes in part
  [0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md) (the merge
  at the bound); superseded in part by
  [0167](0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md) (the merge at
  the bound)
- Date: 2026-12-12

## Context

[ADR-0161](0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md) to
[ADR-0165](0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md) decide
what `yuna-surfaces` does; M2.16 wires it, so its interface is a contract, put to the owner before
it is built. The bar asks that Yuna's own code allocate nothing a frame. ADR-0164's merge says the
merged update "takes the newer's fence": when the newer update attaches no buffer, the older's
buffer stays, and its fence must stay with it, or the buffer would show before its GPU work ends.
The crate knows no protocol
([ADR-0163](0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md)), so the
core must say how each token behaves in a merge.

## Decision

- **One type, generic over the core's record**: `Surfaces<R: SurfaceState>` holds the graph and
  the store. Its methods are the inputs of ADR-0162: a surface made, the pending record to write,
  the current record to read, a commit, a parent set or removed, sync set, a surface destroyed, a
  client gone, a token cleared (or failed), a transaction opened, the time advanced, the next
  deadline, and whether a surface is effectively synchronised.
- **Effects in a buffer the caller owns.** Each input writes what it caused into an `Effects`
  value the core passes and reuses: the batches of applies (a surface and the number it applied
  through), the transactions done (members applied and excluded), the tokens dropped, the
  displaced parts of records, the refusals. In a steady state an input allocates nothing.
- **What the crate asks of the core's record**, a trait `SurfaceState`: make a content update from
  the pending record, leaving it as the protocols say after a commit; lay a newer update over an
  older one or over the current record, returning what it displaced; say whether an update
  brings new content (a buffer attached).
- **The crate applies updates itself**, laying each over the current record, and returns what was
  displaced; the core then tells the modules the surface applied through its number. Merging and
  applying are one operation.
- **Three classes of constraints**, given by the core with each token:
  - `Content`: waits on the update's content, its buffer's fence or acquire point;
  - `Order`: waits on what came before, a FIFO barrier;
  - `Own`: belongs to this update alone, a commit-timing target.
- **The merge at the bound, restated whole** (ADR-0164's). A surface holds at most 32 waiting
  content updates. A 33rd merges into the newest one waiting: the newer is laid over the older's
  state. Its `Content` tokens replace the older's when it brings new content; otherwise the
  older's stay, with its buffer. Its `Own` tokens replace the older's. The older's `Order` tokens
  stay and the newer's are dropped. It takes the newer's FIFO barrier set, transaction tag and
  children's dependencies; the older's place in a transaction is dropped as superseded. What the
  newer displaces is released as if the client had replaced it before committing: a buffer
  through its reference count, never while shown; a presentation feedback `discarded`; a syncobj
  release point signalled. Past 16 rectangles, merged damage is their bounding box; past 16 frame
  callbacks, the extra ones are answered at once. Dropped tokens are returned to the core.
- **One transaction in flight**, kept by the crate: opening one while one is in flight is refused,
  and the core gathers the changes meanwhile (ADR-0165).
- **The modules' copies**: `Buffered<T>`, pending, numbered copies taken only when pending changed,
  and current.
- **The counters of ADR-0164 that are not the graph's** (shared-memory pools, windows not yet
  mapped, buffers' memory, by client) are a type of their own in the crate, `ClientQuotas`.
- **`SurfaceId` and `ClientId`** come to `yuna-types`, `u64`s never reused within a Yuna.

## Alternatives considered

- **A new `Vec` of effects returned by each input**: plainer signatures, and an allocation at
  every commit.
- **The core applying updates itself**: the crate would hand back copies to apply, and merging and
  applying would be two codes to keep alike.
- **Tokens without classes**: the crate would have to know which token is a fence and which a
  barrier, against ADR-0163.

## Consequences

- The exact signatures live in the crate's documentation, its contract.
- The core classes each token it gives; a new protocol's constraint picks one of the three.

## Validation and reconsideration

The crate's tests at M2.6: the merges of each class, allocations counted on the model. Proposed
again if a protocol's constraint fits none of the three classes.
