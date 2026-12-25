# 0188. The scene's contract: recycled lists, two releases, refusal, and its bounds

- Status: Accepted; superseded in part by 0205 (what a refused batch rebuilds)
  and [0217](0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)
  (what a faded group hides)
- Date: 2026-12-14

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md) has each view latch an
immutable render list that goes to the renderer by message, with counted references to its
buffers "released by the renderer's reply and by KMS at the flip", and every damaged region
knowing its node. [ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md)
asks bounded queues and owned state, and items 1 and 21 a buffer released by its last user and
uploads of the damaged region alone. M2.9 asks that Yuna's own code allocate nothing a frame.
[ADR-0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)'s rule:
over a bound, leave the one thing undrawn, never end the client.

The field, read on 2026-12-14 ([survey](../survey.md#scenes-damage-and-planes)): wlroots, KWin,
jay, Smithay and Mutter count references to a buffer and release it at the last; a buffer drawn
from is released once the GPU is done, one shown directly on a plane at the flip that replaces it.
None reuses its render lists (jay builds its pass afresh each frame). Damage bounds: wlroots 20
rectangles, jay 32, Mutter drops its opaque optimisation past 16; KWin keeps 10 frames of
damage, Mutter 16, Smithay 4.

## Decision

The owner chose, on 2026-12-14:

- **Lists are recycled; buffers are released in two steps.** A view owns a pool of lists, its
  frames in flight plus one. The latch fills one; it goes to the renderer by message; the renderer
  returns it once the GPU has read it, and the buffers it drew from are released then. KMS holds
  only what it shows directly (its composed image; from Stage 2b, a buffer scanned out on a
  plane), each until the flip that replaces it. The scene counts each buffer's uses (the live
  tree, the lists out) and reports, in an effects buffer the caller owns and reuses
  ([ADR-0166](0166-yuna-surfaces-interface-effects-in-the-callers-buffer-three-classes-of-constraints.md)'s
  pattern), each buffer whose count fell to zero. A view latches no more lists than its frames in
  flight.
- **A view keeps its own record of its last list** to diff against: what each slot drew, its
  content's generation and its place, never the list that is out.
- **Damage stays per entry.** Each entry carries its damage, bounded inside itself; a view's
  damage is the union of the entries it composites; its ring keeps that union per buffer age.
- **Uploads.** An entry carries its content's generation; each surface keeps a short history of
  its buffer damage per generation, so that the renderer uploads only what changed since the
  generation its texture holds.
- **Motion through batches.** The core applies the motion sampled for a view's time as a batch
  before that view's latch: the scene holds one value per group, and each view diffs against its
  own last list, so each sees its own time.
- **Nothing changed, nothing done.** A latch with no batch applied since the view's last, and no
  surface damaged in it, returns at once.
- **Occlusion bounded.** The latch builds, front to back, the region opaque nodes cover, clipped
  by their corner radius; a group whose opacity is below 1 hides nothing. It stops subtracting
  once the damage covers the view.
- **A batch with an invalid operation is refused whole.** A node unknown or stale, a cycle, a
  child under a node that is not a group: a bug of the core. Nothing applies; a typed refusal is
  returned and logged; the last good lists stay. The core then rebuilds the scene from its own
  state in one batch, and every view draws whole. Bad input never panics, as in `yuna-surfaces`.
- **A bound reached is load, not a bug.** The one node over it is left out and undrawn, its id
  valid and inert for its life; the rest of the batch applies.
- **The bounds**, each a named constant whose documentation says why its figure:

  | Bound | Figure | Past it |
  |---|---|---|
  | Clients' nodes in a scene | 65,536 | the node is inert |
  | Nodes reserved for Yuna's own (the lock, cursors, drag icons, uwui) | 4,096 more | never taken by a client |
  | Nodes a client | 4,096 (ADR-0164's surfaces a client) | the node is inert |
  | Depth of groups | 128 (64 subsurfaces and the core's groups) | the node is inert |
  | Entries a list | 16,384 | the bottom entries are left out, never a cursor or the lock |
  | Lists a view | its frames in flight plus one, 3 at most | the view does not latch |
  | Views a scene | 16 | the view is refused |
  | Buffer ages a view keeps | 16 | an older buffer is drawn whole |
  | Rectangles of one age's damage | 32 | the pair whose union adds least is merged |
  | Rectangles of a node's opaque region | 8 | the smallest are dropped (less is hidden, never more) |
  | Rectangles of the region hidden at a latch | 64 | the largest are kept |
  | Generations of a surface's upload history | 8, a box each | the whole buffer is uploaded |
  | Colour descriptions a scene | 256 ([ADR-0186](0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)) | the node is inert |

  Snapshots' bounds, in count and in bytes, are set at M2.7b's start, with snapshots.

## Alternatives considered

- **One return point, the list held until the flip**: every buffer a frame drew from comes back a
  refresh later than any rival's, against a client of three buffers, a game first.
- **Counted handles (`Arc`) released on drop** (the rivals'): simple, but the release is implicit,
  a drop on the KMS thread would run the core's code there, and a list allocates unless pooled.
- **Release by a frame's id done**: lighter messages, but nothing returns the lists to reuse.
- **One merged damage per view**: a cursor or a video on a plane would damage the primary layer,
  against ADR-0133.
- **A panic on an invalid operation**: the simplest; a bug of the scene's caller ends the
  session.
- **Invalid operations skipped, the rest applied**: a half-applied layout transaction, against
  ADR-0133's one batch, one frame.
- **A view's damage past 16 rectangles as one box** (ADR-0164's figure for one surface): seventeen
  small changes far apart would redraw the whole output, which costs lavapipe 10 to 12 ms at 4K.
- **No bound on lists or entries**: at 128 bytes an entry, an unbounded list of a full scene is
  tens of MiB, kept at its largest capacity, against the lowest tier's 4 GiB.

## Consequences

- At the bounds, estimated, not measured: nodes about 11 MiB; a full list about 2 MiB; 16 views
  of 3 full lists about 96 MiB; a usual desktop, a few hundred KiB. M2.7a measures them with DHAT.
- The core owns a rebuild path, tested at M2.8 when it feeds the scene.
- Each release is tested: every buffer released exactly once, a view removed with lists out, a GPU
  reset (every list returned at once), an output turned off, a session paused.
- M2.8's renderer returns lists when its GPU work ends; the KMS crate holds per plane.

## Validation and reconsideration

Evidence: ADR-0133, ADR-0164, ADR-0166, the rivals' sources read on 2026-12-14, the challenge of
M2.7's draft design. Checked by the scene's tests, a property test against a reference rasteriser
of the lists (`yuna-scene`'s tests), and the counts of
[ADR-0189](0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md).
Proposed again if a real client reaches a bound in normal use, or if DHAT's figures at the bounds
pass the lowest tier's memory budget.
