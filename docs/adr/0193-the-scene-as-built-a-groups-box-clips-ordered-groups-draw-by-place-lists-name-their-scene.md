# 0193. The scene as built: a group's box clips, ordered groups draw by place, lists name their scene

- Status: Accepted; superseded in part by 0205 (a node past the device limit)
- Date: 2026-12-14

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md),
[ADR-0187](0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md),
[ADR-0188](0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md) and
[ADR-0189](0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)
shape `yuna-scene`. Building it at M2.7a met questions they leave open: whether a group's size
cuts what it holds, which child of an ordered group is in front, what an inert node does with an
operation that moves it, how a list returned to the wrong scene is told apart, and when a view is
busy. M2.7a's closing review found three more: the scene placed a window's root surface by its
edges, a pixel off ADR-0187's rule and today's captures at 1.25 and 1.5; a node put under an id
past a bound outlived that id's destruction, its buffer never released; and a surface's damage,
widened by one pixel, missed what a linear filter reaches past three times upscaled. Two reviews of the crate found the bugs that the last three answers close: a move of an
inert node accepted by the batch's check but ignored when applied, which left a parent pointing
at a freed slot; and a list of another scene ending a buffer's use here.

## Decision

The owner chose, on 2026-12-14, that **a group's box clips what it holds**; the other rules were
made at M2.7a within the ADRs above.

- **A group's box clips.** A group's position and size are its box. The latch skips a group
  whose box misses the view, and draws nothing of what lies outside its box. A window's
  subsurfaces are cut to its window, as today; a popup or a menu that overflows its window is put
  by the core in a group of its own, not under its window's. A group of no size draws nothing.
- **A window's corner is a group's; its root surface is marked.** A group that snaps its corner
  (a window's) is snapped once per view, from its position summed down the tree in `f64`, halves
  going up. The core marks the window's root surface (`Placement::Root`): its corner is the
  window's corner less its geometry offset in device pixels rounded up, its size its own, and the
  nodes below it are placed by their edges from its corner (ADR-0187). An X11 window's root
  (`Placement::X11`) takes the same corner and rounds each far edge once from the window's
  corner, as today. Other nodes are placed by their edges from their group's corner, or the
  view's origin under no snapping group. The group keeps which child is its root.
- **A node under an id past a bound goes with it.** A node created or moved under an id handed
  out past a node bound, which names no slot, is recorded under that id, so that destroying the
  id destroys it; within the batch that destroys such an id, the id is unknown after.
- **Damage covers what a linear filter reaches.** A surface's damage is mapped through its source
  and its size, widened by a texel past the source and by half the scale on each axis, at least a
  pixel where the mapping is not pixel for pixel, so that a renderer filtering linearly at any
  scale from 0.5 to 8 changes nothing outside it.
- **An ordered group draws its children by their place along its axis**, the last in front; the
  stacking a batch gives a child of an ordered group is ignored. A strip's columns do not overlap,
  so this costs nothing, and it keeps the order the binary search needs (ADR-0189).
- **What the batch's check accepts, applying does.** An inert node is still never drawn, and its
  other operations are ignored, but it is created, destroyed, re-parented and restacked like any
  node, so that the scene's tree is always the tree the core's batches describe. A surface's
  content generation must grow, inert or not; a batch that gives one that does not is refused.
- **Lists name their scene.** The caller numbers its scenes (`SceneId`); each list carries its
  scene's number. A list returned to another scene is dropped there and ends no use; a list of
  this scene ends its uses once, its view still there or not.
- **Busy at the frames in flight.** A view with `n` frames in flight latches nothing while `n` of
  its lists are out, as ADR-0188 says. Its pool keeps `n + 1` lists, as ADR-0188 has it; since a
  list returns to its pool within `return_list`, the last is never filled, and costs one empty
  list.
- **Nothing changed, found by the walk too.** Besides the early return when no batch applied and
  no surface was damaged, a latch whose walk finds no damage returns that nothing changed and
  keeps its list.

## Alternatives considered

- **A group's box used for culling alone, only a node's clip cutting**: more freedom for the core,
  but a box the core gets wrong shows what overflows while the box is in view and hides it once
  the box leaves the view, though it is still on screen: a bug the core alone would have to avoid.
- **A group's box computed by the scene, the union of its children**: nothing for the core to keep
  right, nothing cut unasked; but each change of a child climbs to the root, up to 128 levels, at
  every motion, and the crate built would be rewritten in part.
- **Inert nodes ignoring moves too**: the simplest; the check and the apply then disagree, and the
  review's three cases follow: a surface silently destroyed with its old parent, a parent naming
  a freed slot, a cycle accepted.
- **A window's direct surface children all taken as its roots**: no mark to set; but a
  subsurface placed above or left of the root, as libdecor's title bar is, would need a group of
  its own, whose box would clip it.
- **A node under an id past a bound made inert and slotless at once**: no record to keep; but a
  live node moved there would lose its slot and its client's state with it.
- **A list told apart by its view's place alone**: no number to keep; a list of another scene at
  the same place ends uses here.
- **A pool of `n` lists**: one list less a view; ADR-0188's figure kept instead until M2.8's
  renderer returns lists from its own task, where the extra list may let a latch overlap a return.

## Consequences

- The core gives every group a size, a window's its window's rectangle, and keeps a window's
  popups out of its window's group.
- A view's sides and a node's place are bounded so that device coordinates fit 32 bits: a node is
  cut to the device limit before its edges are subtracted, and its damage and opaque region follow
  what is drawn. A buffer stretched over more than 2³⁰ pixels shows cut ([debt](../debt.md)).
- `Scene::new` takes the scene's number.

## Validation and reconsideration

Evidence: the crate's tests (`crates/yuna-scene/tests/`), its property tests against a model of
the tree and against a reference rasteriser, and the two reviews of 2026-12-14 whose cases are
tests. Proposed again if a real layout needs content outside its group's box that a group of its
own cannot hold, or if M2.8's renderer shows the pool's extra list unused or needed.
