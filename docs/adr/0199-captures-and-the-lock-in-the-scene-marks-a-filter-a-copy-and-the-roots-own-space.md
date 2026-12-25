# 0199. Captures and the lock in the scene: marks, a filter, a copy and the root's own space

- Status: Accepted; superseded in part by
  [0217](0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)
  (a blank inside a faded or rounded group) and
  [0218](0218-a-captured-window-shows-neither-its-fade-nor-its-rounded-corners.md)
  (the root's own opacity)
- Date: 2026-12-14

## Context

[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md) asks the scene for a
target per consumer: an output, a capture with never-captured windows blanked and colour filters
kept out, an SDR capture of HDR, a live view rooted at one window. A capture whose mapping, filter
and colour equal its output's copies that output's image. The lock is a state of the scene: every
latch applies it before the view's filter, black on every output from the first instant, new ones
included, then the locker's surfaces alone, or Yuna's dead-locker screen
([ADR-0108](0108-the-lock-begun-by-yuna-a-dead-or-frozen-locker-relieved.md)); every list drawn
while locked says so. The cursors and drag icons go through the scene, for frames and captures.
[ADR-0061](0061-yunas-uses.md) has every capture show a flat area in a never-captured window's
place.

None of them says how the scene knows which nodes are the lock's, the cursors' or never captured,
what a blank looks like, how a view follows a window that moves, or when a capture may copy. The
rivals, read on 2026-11-19 and 2026-12-14 ([survey](../survey.md#scenes-damage-and-planes)): sway
puts a black rectangle and the locker's surface in a topmost tree per output; KWin shows only the
lock screen's windows while locked and hides a window excluded from capture in a screencast's
scene; niri and jay draw the lock at render time.

## Decision

Made at M2.7b within ADR-0133 and ADR-0108:

- **Marks on nodes.** A batch marks a node, with all it holds, never captured, a cursor (or a drag
  icon), or shown while locked. Only Yuna's own nodes may be marked shown while locked: a batch
  that marks a client's node so is refused whole, a bug of the core.
- **The lock.** A batch locks or unlocks the scene. While locked, a view draws only the marked
  nodes directly under its root, or its whole root if the root is marked; the rest is black. The
  core keeps the output's lock group and the cursors' group there. A view rooted at a window shows
  black. A view added while locked is locked from its first list, and every list latched while
  locked carries `locked`. A lock or an unlock draws every view's next list whole, so that no
  buffer mixes pixels drawn locked and unlocked, and the first frame after a lock is always a
  locked list, even where nothing shown changed. A root the lock hides is never named in a list.
- **A view's filter, after the lock.** An output shows everything. A capture may blank the nodes
  never captured: one opaque black fill in each one's place, cut as it is, nothing below drawn, so
  that a change inside it damages nothing the capture shows. It may leave the cursors and drag
  icons out. A blank is drawn at full opacity, whatever lies above it, for every never-captured
  node that shows, even one that draws nothing itself. A capture's final steps and target are its
  own: an SDR capture of an HDR output, or one without the output's night light.
- **A capture copies its output** when it names that output, their root, mapping, steps and target
  are equal, the output latched at the scene's current state, and neither walk left anything out
  through its filter (a mark counts only where its node shows): its list then names the output's
  frame to copy. A view never copies itself. Its entries and its damage
  stay its own, so that a renderer without that frame's image draws it.
- **A view sees its root in the root's own space**: a view rooted at a window shows it at the same
  place wherever the window moves, and a move, a raise or a new parent damages nothing in it. The
  root's own size, opacity and clip count; the nodes above it count only by their marks of the
  filter, so that a window inside a group never captured is blanked in its own capture too; a
  root no output could draw (under an inert node) draws nothing in its own view either. The
  lock reads the root and its children alone: a view rooted inside the lock group, unmarked
  itself, shows black while locked. A view is reconfigured in
  place: a new scale, transform, size, steps or target draws it whole; a new origin, root, filter
  or copy is found by comparison. New frames in flight hold from the next latch; the lists out stay
  counted until they return.

## Alternatives considered

- **A lock root per view**, named in its configuration: no marks to keep, but the cursors would
  need a second root, and a view's configuration would carry what is the scene's state.
- **Marked nodes shown while locked wherever they lie**: any depth, but each locked latch would
  walk the whole tree to find them, or each batch keep counts up the tree.
- **A never-captured window left out of a capture**, what lies beneath showing: no flat area, but
  ADR-0061 asks one, and the window's place and size would show only through what it hid.
- **A blank drawn with the window's rounded corners**: closer to the window's shape; the window's
  radius is on its surfaces, not its group, and a rectangle hides as much.
- **The capture finding by itself that it equals an output**: no name to give, but every latch
  would compare a view with every other.
- **A capture copying without its own entries and damage**: a lighter list, but a capture latched
  less often than its output would need the output's damage summed since its own last frame.
- **The root's position counted, the core moving the view's origin with its window**: no change
  of meaning, but each move of a window costs a reconfiguration, and a view's origin would be in
  its root's parent's space.

## Consequences

- The core places the output's lock group and the cursors' group directly under each output
  view's root, marks them, and puts the locker's surfaces and the dead-locker screen in the lock
  group. A client's node under a marked group shows while locked: the locker's surfaces must;
  the core keeps every other client's nodes out of it.
- A window's popups lie in groups of their own (ADR-0193): a view rooted at the window shows none,
  and one rooted at a group holding the window and its popups shows them. Which a window's capture
  shows is decided with M2.10, which wires captures, and put to the owner then.
- Every capture blanks the windows never captured
  ([ADR-0061](0061-yunas-uses.md)): only a view whose image stays on Yuna's own outputs, an
  output or a picture in picture, may show them. The core sets the filter by that rule; the scene
  draws what the filter says.
- From Stage 2b, the cursor on its own plane
  ([ADR-0137](0137-planes-yunas-own-allocator-scanout-and-the-cursor-plane-at-2b.md)) leaves the
  output's list without it: a capture that shows cursors then draws itself rather than copy. A
  drag icon the core puts in the cursors' group shows while locked; the core keeps drag icons out
  of it while the session is locked.
- A view holds no rate or priority yet, which ADR-0133 gives it: nothing reads them before M2.10,
  where the core latches captures at their consumer's rate and skips them when the renderer is
  behind ([debt](../debt.md#the-scene)); the scene keeps no clock.
- The KMS crate, at M2.8 and Stage 2b, reads `locked` to never show a buffer drawn unlocked while
  the session is locked.
- Snapshots carry their window's never-captured mark at M2.7c
  ([ADR-0198](0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)).

## Validation and reconsideration

Evidence: `crates/yuna-scene/tests/scenes/captures.rs`, `lock.rs` and `views.rs`, one test per
requirement, and the reference rasteriser's property test with marks and the lock. Proposed again
if a real shell needs content shown while locked deeper than an output's root, or if M2.10's
captures need a copy the rules above refuse.
