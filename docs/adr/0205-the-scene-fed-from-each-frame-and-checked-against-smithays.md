# 0205. The scene fed from each frame, and checked against Smithay's

- Status: Accepted; supersedes in part 0193 (a node past the device limit)
- Date: 2026-12-24

## Context

`yuna-scene` is built and tested alone
([ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md),
[ADR-0193](0193-the-scene-as-built-a-groups-box-clips-ordered-groups-draw-by-place-lists-name-their-scene.md)).
Before a renderer draws from it, Yuna's real state must feed it, and its lists must be shown right
against what draws today: Smithay's elements and damage tracker, through GLES. A wrong place shows
at once on a screen; damage that is too small leaves old pixels, now and then, and is hard to find
later.

M2.8's first plan asked that the scene's damage cover Smithay's on every scenario. It cannot, and
should not. Smithay draws again a window that only changed its number in the stack, and joins
rectangles that lie near each other; the scene draws neither again.

M2.8 was split in three for its size: the feed (M2.8a, this ADR), the Vulkan renderer alone
(M2.8b), and the two put together behind a switch (M2.8c).

## Decision

Made at M2.8a, within ADR-0133 and
[ADR-0188](0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md):

- **At each refresh, the output's frame is read whole, compared, and fed as one batch.** A reader
  writes what the output shows in plain values, a *picture*: groups, surfaces, places, buffers and
  their damage. A tree compares it with the last picture and gives the scene only what changed.
  The picture is the core's record of the scene: the scene is never read back.
- **Only `read.rs` and `check.rs` name Smithay.** The picture and the tree know Yuna's types
  alone, and stay when Smithay goes. These two files join the map's list of files that name
  Smithay ([ADR-0151](0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)):
  they read what Smithay holds, and go with it: the check at M2.9, the reader when Yuna's own
  store takes Smithay's place, by M2.19.
- **Each output has a root and nodes of its own**, in Yuna's one scene. Only what an output shows
  has nodes. A window on two outputs has two sets, each at its output's scale and moment of
  motion.
- **A popup, or an X11 menu, is a group beside its window's**, in front of it, since a group's box
  cuts what it holds.
- **A refused batch rebuilds that output alone**: its nodes are destroyed and its picture is fed
  whole, in one batch. Refused again, the output keeps no node until its next frame. The names of its surfaces and buffers, and their
  contents' generations, are kept.
- **A client's buffer keeps its name until the client destroys it**, so that a renderer imports it
  once, and a surface's content has a generation that never goes back.
- **It runs in the tests alone for now.** `Config::check_scene` turns it on; the program leaves it
  off and pays nothing. M2.8c feeds the scene in the program, when something draws it.
- **What the check demands**, at each refresh of every headless test and of WLCS's:
  1. every element Smithay drew has its entry, in the same order, on the same pixels, showing the
     same part of its buffer, turned the same way, as opaque; and no entry is left over;
  2. every pixel that changed since the output's last frame, both read back, lies in the scene's
     damage, with no tolerance;
  3. where Smithay finds nothing to draw, neither does the scene, but where a node went behind
     opaque ones.

  A difference panics and says what differs.
- **A node past the device limit is cut with its content.** A node's place is cut to 2³⁰ device
  pixels from its view's corner, so that coordinates fit 32 bits, and the part of its buffer it
  shows is cut with it: what is drawn lies where it would uncut, its opaque region and its damage
  too. ADR-0193 squeezed the whole buffer into the cut place. Only a viewport's destination near
  2³¹ units reaches it: such a node takes a path of its own in the latch, so that no other pays.

## Alternatives considered

- **The scene fed at each event** (a commit, a window moved), not at each frame: less to compare,
  but today's `State` changes in many places, all of which Stage 2 rewrites. ADR-0133 has each
  view see its own moment, which a frame gives.
- **The scene's damage compared with Smithay's, rectangle by rectangle**: the plan's wording. It
  fails where the scene is better, and would make the scene copy Smithay's habits. Pixels tell what
  matters: nothing changed on screen without being drawn again.
- **One tree for all outputs**, a view for each: ADR-0133's aim for a workspace shown twice. Each
  output's motion is sampled at its own time, and its windows are its own workspace's: nothing is
  shared today.
- **The check in a few tests written for it**: faster, but the cases that failed came from random
  requests and from stories about other things.
- **The check always on in debug builds**: it reads back each frame whole, and would slow every
  development run.

## Consequences

- Every test that starts a compositor also tests the scene; so will each new one, through the one
  configuration the tests share (`checked()`).
- The check has four exceptions, each named where it is made (`check.rs`): a surface farther than
  2³⁰ pixels from its window, which Smithay places wrongly; the frame after it, whose damage has
  nothing to be compared with; a pixel's worth of buffer where a subsurface starts off the output
  on an exact half pixel, which Smithay rounds the other way
  ([ADR-0187](0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md)); and
  the damage of a node gone behind opaque ones.
- A popup's place holds its output's scale, and windows are fed one by one, with no group for a
  workspace or its camera: both are [debt](../debt.md#the-scene), for the core that will feed the
  scene without Smithay.
- `check.rs` goes with the GLES path at M2.9; what it guards then rests on the captures held for
  parity and on `yuna-scene`'s own tests.

## Validation and reconsideration

Evidence: the headless tests and WLCS's pass with the check on; four faults put in the feed by hand each
made tests fail; figures in the [measurements](../measurements.md). Not verified: a GPU
client's buffers (llvmpipe alone draws in tests), and what a real session of an hour feeds, which
M2.8c runs. Proposed again if feeding whole frames costs a frame its budget once the program does
it.
