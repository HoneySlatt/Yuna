# 0187. Coordinate spaces: a window's corner snapped once, the scale in 120ths

- Status: Accepted; supersedes in part
  [0157](0157-yuna-types-takes-the-logical-geometry-and-a-windows-shell.md) (what `yuna-types`
  holds)
- Date: 2026-12-14

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md) leaves rounding to pixels
to each view's mapping. [ADR-0157](0157-yuna-types-takes-the-logical-geometry-and-a-windows-shell.md)
let the scene set the coordinate spaces, by a new ADR, and kept `Scale` and its snapping in
`yuna-layout`. The crate map's level 0 lists "coordinate spaces as distinct types, transforms,
scale in 120ths"
([ADR-0159](0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)).

How Yuna places a window today (`crates/yuna/src/render.rs`, Smithay's surface element):

- the window's crop rounds each of its edges to the output's pixels;
- the root surface sits on a whole pixel, at the crop's corner minus its geometry offset rounded
  up, so that the crop takes a sliver of content rather than show a toolkit's shadow;
- Smithay sizes each surface by its edges from its own position, so subsurfaces are placed by
  their edges relative to the root;
- an X11 window keeps the width its rectangle gives it, its far edge rounded once
  (`render/x11_surface.rs`).

The field, read on 2026-12-14 in wlroots 0.20.2, KWin 6.8.2, jay 1.15.0, niri 26.04 and Smithay
`385347e` ([survey](../survey.md#scenes-damage-and-planes)): each snaps a window or item once and
places what is inside relative to it; wlroots and KWin round edges; niri rounds a tile's position
every frame, also while it moves; jay places a root surface by origin and size and a subsurface by
its edges.

An output accepts any scale from 0.25 to 8 as an `f64` (`crates/yuna/src/output.rs`), the layout
any from 0.25 to 10. Clients are told a scale in 120ths (`wp_fractional_scale_v1`): at 1.33 a
client hears 160/120 and draws a window of 1,000 units on 1,333 pixels where Yuna places 1,330,
and the image is resampled.

## Decision

The owner chose, on 2026-12-14:

- **Rounding, as today and as the field does.** Per view, at each latch, a window's corner is
  snapped once to the view's pixels, halves going up, as `yuna-motion` and the layout round. The
  root surface is placed at the corner minus its geometry offset rounded up, at its content's
  size. Subsurfaces are placed by their edges relative to the root. An X11 window keeps its own
  rule for its far edges. A clip rounds by its edges. At rest the layout has already snapped
  every place to the grid; in motion a window moves as one piece, and nothing inside it changes
  size.
- **One exception to today's rounding, named**: today's `f64::round` takes halves away from zero,
  so an exact half at a negative position (a window partly past the output's left or top edge)
  rounds down there and up here. Parity's captures name it if they meet it.
- **Today's placement is pinned before the scene draws**: held captures at scales 1.25 and 1.5 of
  side-by-side subsurfaces at odd offsets, and of a Wayland and an X11 window each with a geometry
  offset, added at M2.7a.
- **The scale in 120ths.** `Scale` moves to `yuna-types` and holds a count of 120ths, from 30
  (0.25) to 960 (8), one bound for the layout, the outputs and the scene. The layout's snapping
  moves with it. A command or a tool that asks for a scale gives a number; Yuna takes the nearest
  120th and reports the scale it took, a change of the IPC's and MCP's contracts in 0.x
  ([ADR-0079](0079-yunas-contracts-in-0-x-changes-announced-never-silent.md)), announced in the
  changelog. Scales 1, 1.25, 1.5 and 2 are exact either way.
- **Distinct types per space**, no generic rectangle over a space marker:
  - logical: `Point`, `Size`, `Rect`, in `f64`, as ADR-0157 has them;
  - a surface's buffer: a rectangle in fractional pixels before the buffer's transform, which a
    viewport's source needs (`wl_fixed`), and integer rectangles for a buffer's damage;
  - a view's device pixels: a signed rectangle for a node's place, which may start left of or
    above the view; `PixelRect`, unsigned, for regions of a buffer, as today.
  Culling is done in `f64` before converting, so that no zoom or position overflows 32 bits.
- **`yuna-types` also takes** `Transform` (the eight of `wl_output.transform`), `FrameId` (from
  `crates/yuna/src/frame_record.rs`) and `BufferId` (a buffer named by the core, never reused):
  the scene, the renderer and the core name them.
- **Each move is a commit of its own**, judged by the parity script, as ADR-0157's move was.

## Alternatives considered

- **Each edge of each surface rounded** (wlroots): simple; a surface whose size is not a whole
  number of pixels changes width by a pixel during a motion, and its text shimmers.
- **Each surface's origin rounded, its size kept**: two subsurfaces of 37 units side by side at
  1.25 leave a pixel between them at rest, and subsurfaces jitter against their window in motion.
- **The scale kept as an `f64`**: nothing changes, and a client and Yuna disagree at scales that
  are not a 120th, its window resampled.
- **A generic `Rect<Space>`** (Smithay's): one type, but every signature carries a marker, and the
  spaces' different units (fractional, signed, unsigned) do not fit one shape.

## Consequences

- `yuna-layout`'s `Scale` and its tests move; `crates/yuna/src/output.rs`'s bounds go.
- `yuna-motion`'s "rounded once" stays true: when the scene draws (M2.8), motion hands unrounded
  values and the view snaps.
- The IPC's examples and MCP's results show the scale taken.

## Validation and reconsideration

Evidence: today's code at `e5c3898`, the rivals' sources read on 2026-12-14
(`.delegation/m2.7-web`'s proofs, summarised in the survey), the challenge of M2.7's draft design
(the seam and jitter arithmetic: computed, not observed). Checked by the held captures at 1.25 and
1.5, the scene's placement tests, and parity's figures on each move. Proposed again if a capture
shows a placement that differs from today's beyond the named exception.
