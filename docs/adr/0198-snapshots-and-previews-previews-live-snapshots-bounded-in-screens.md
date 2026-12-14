# 0198. Snapshots and previews: previews live, snapshots bounded in screens, images the renderer's

- Status: Accepted; supersedes in part
  [0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) (item 4's
  snapshots and previews) and [0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md)
  (snapshots, and previews as views)
- Date: 2026-12-14

## Context

[ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 4 has
the scene keep snapshots for three uses: a closed window's last image, a resize's crossfade, and
previews for the overview, Alt-Tab and Hollow.
[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md) has a snapshot hold "the
frozen part of a list with references to its buffers, an image drawn only when an effect needs
one, and the never-captured mark of the window they froze", but lists previews among the live
views rooted at one window. The two disagree. Neither fits a desktop of 1,500 windows: a scene
holds 16 views ([ADR-0188](0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)),
and a frozen preview stops a playing video. ADR-0188 left snapshots' bounds, in count and in bytes,
to M2.7b's start.

The field, read in its sources on 2026-12-14 ([survey](../survey.md#snapshots-and-previews)): no
compositor bounds its snapshots in count, bytes or age, except sway (one per window, 200 ms) and
gamescope (two held commits). KWin, sway, wlroots and gamescope keep the client's buffers alive;
niri, Hyprland, KWin's crossfades and GNOME Shell's resize draw an image. niri, Mutter and KWin
keep previews live: the window itself, drawn small.

Every user of snapshots and previews comes with the effects at Stage 6
([ADR-0109](0109-animations-and-effects-what-moves-reduced-motion-and-games.md)): opening, closing
and resizing, the overview, Alt-Tab with previews. ADR-0082 still wants their shape in the core
from the start, since it costs little now and much later.

## Decision

The owner chose, on 2026-12-14:

- **Previews are live, never snapshots.** A preview in the overview or Alt-Tab is a node of the
  scene that draws a live window again, small: it holds no buffer of its own, so it costs no bytes,
  and a video plays in it. Hollow, another process, takes its previews as captures of a window,
  views rooted at it, as many at once as M2.10's captures allow within the scene's 16 views.
  Snapshots serve a closed window's last image and a resize's crossfade alone.
- **A snapshot holds references and the never-captured mark.** It freezes what a window draws
  (its surfaces and fills, where and how), with a use of each buffer it shows, so that a closed
  window's last buffers outlive its surfaces, and the window's never-captured mark, so that a
  capture blanks it as it blanked the window. It draws in its own logical space, scaled to its
  node's size.
- **Bytes are counted at creation, each buffer once, at the size the core gives.** The scene sums
  the bytes of every distinct buffer any snapshot references, whatever else uses it; the core gives
  each buffer's size in bytes (a dmabuf's planes, or Yuna's own copy of a shared-memory buffer). A
  snapshot that would take the sum past the budget is inert, never drawn: its window closes at
  once. The sum depends only on which snapshots exist, so it holds after every call.
- **The budget follows the outputs.** The core gives it: eight screens of every output's pixels,
  at 4 bytes a pixel, set again when an output comes or goes. One 4K output gets 253 MiB; the
  lowest tier's 1600 × 900 panel, 44 MiB, 1.3 % of the 3.2 GiB its system sees. One client takes
  a quarter of it at most; Yuna's own snapshots (a theme's crossfade, an output's transition) are
  counted apart, never refused to make room for a client's, their bound set with them at M2.7c.
- **Images are the renderer's.** An image an effect asks of a snapshot (a window that morphs as it
  closes) is GPU memory, counted by the renderer within its budget per tier
  ([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md) item 21),
  from M2.8: a first figure of four screens of each output at the image's precision. Past it, the
  renderer refuses the image and the effect plays its plain form, a fade and a scale, or its form
  for reduced motion. The scene only marks the entries of a snapshot that make one image.
- **The counts**, each a named constant whose documentation says why its figure, provisional until
  Stage 6 designs the effects that use them:

  | Bound | Figure | Past it |
  |---|---|---|
  | Snapshots a scene | 1,024 | the snapshot is inert |
  | Snapshots a client | 256 | the snapshot is inert |
  | Entries frozen in a scene's snapshots | 65,536, the clients' nodes | the snapshot is inert |
  | Bytes snapshots reference | the core's budget: 8 screens at 4 bytes a pixel | the snapshot is inert |
  | A client's share of those bytes | a quarter | the snapshot is inert |

## Alternatives considered

- **Previews as snapshots** (ADR-0082's text): a preview freezes, a video stops, keeping it current
  takes a snapshot at each commit, and at 1,500 windows previews run out of the count and the bytes.
- **Previews as views** (ADR-0133's text): a scene holds 16 views.
- **Deciding previews at Stage 6**: simpler now, but the two ADRs would stay in contradiction and
  the scene's shape might change after it is built.
- **Bytes of the buffers held by snapshots alone**: checked when a snapshot is made, while its
  buffers are still the window's, it refuses almost nothing; the sum then crosses the bound later,
  with no refusal, in an order that depends on the batch and on the renderer's returns.
- **A fixed byte budget, 256 MiB**: the same everywhere, but six times what the lowest tier needs,
  against ADR-0082 item 21's budget per tier, and short for an 8K output.
- **Bytes estimated as width × height × 4**: the scene knows no format; a buffer of one pixel
  holds a page, and a shared-memory buffer keeps its client's whole pool mapped.
- **Images bounded by the scene, estimated**: a second count of the renderer's memory, which drifts
  from what it allocates.
- **The oldest snapshot ended for a new one**: ends an animation half-way; ADR-0188's rule leaves
  the one over the bound out. Its cost: a window past the bound vanishes at full opacity.
- **No bound** (the field): a client that opens and closes windows fast holds memory without end,
  against ADR-0082.

## Consequences

- The scene gains a snapshot node and a node that draws a live subtree again; its latch keys its
  records by what each entry draws, not by its node alone.
- `NewBuffer` carries the buffer's size in bytes; `Scene` takes the snapshots' budget from the core
  and reports their count and bytes, so that a soak test checks they return to zero.
- The core snapshots only a window a view drew in its last list: the others close at once and hold
  nothing. It gives each snapshot an end, its effect's plus the layout transaction's timeout, and
  ends a late one itself, logged as its own bug; the scene reads no clock.
- X11 programs share Xwayland's client, so their snapshots share one client's quarter, as the
  scene's node bounds do ([debt](../debt.md#the-scene)).
- M2.8's renderer counts snapshots' images in its GPU budget per tier; a GPU reset ends the images
  and keeps the snapshots, whose buffers are imported again.

## Validation and reconsideration

Evidence: the rivals' sources read on 2026-12-14 ([survey](../survey.md#snapshots-and-previews)),
and the challenge of the first draft, whose two blocking findings this decision answers: bytes
held by snapshots alone bound nothing, and the two ADRs disagreed on previews. Checked
by the scene's tests: each bound, the budget's sum after every call, a client's share, Yuna's
own counted apart, the mark in a capture. Not measured: the memory of a frozen entry, measured
with DHAT at M2.7c. Proposed again when Stage 6 designs the effects that use snapshots, or if a
real session reaches a bound.
