# 0217. A group faded or rounded: one picture, an image only where its layers overlap

- Status: Accepted; supersedes in part
  [0188](0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md) (what a faded
  group hides),
  [0199](0199-captures-and-the-lock-in-the-scene-marks-a-filter-a-copy-and-the-roots-own-space.md)
  (a blank inside a faded or rounded group),
  [0206](0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md)
  (the pipelines of the groups' images) and
  [0213](0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md)
  (when a group takes an image, and of what size)
- Date: 2026-12-25

## Context

[ADR-0213](0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md)
decides that a window with its subsurfaces, faded or rounded as a whole, is one picture, joined
once to what lies behind it. The scene multiplied a group's opacity into each of its entries, and
rounded each surface apart: a half-opaque window showed the parent its subsurface hides, and two
surfaces rounded at one corner showed each other at its edge. A window fades today with its special
workspace; none is rounded yet.

The plain answer, an image for each such group, costs an image of the window's size, 32 MiB for a
4K one, and one more pass over it, at each fade and, for rounded windows, at all times. Browsers and
video players show several surfaces a window; most other windows show one. ADR-0213 left open what a
group costs, how damage and captures go through it, and what bounds it.

## Decision

- **A group has a corner radius**, as it has an opacity: they round and fade everything it holds, as
  one. A surface's or a fill's own radius and opacity stay its own. A snapshot and a preview take
  the group they draw's, their own opacity with it.
- **The list names the groups to join** ([`RenderList::groups`]): those below opacity 1 or rounded,
  each with the entries it holds, its opacity, its rounded box, and where it *weighs*: all of what it
  shows if it is faded, else its four corners' squares. An entry's opacity no longer counts its
  groups'. A group at opacity 1 with square corners is not named.
- **A group is flat or drawn apart, and the scene says which.** It is flat when, wherever it weighs,
  a pixel shows one of its entries alone: its others there lie behind that one's opaque region. The
  renderer then draws that entry with the group's opacity and corners, and nothing of the group
  behind it: the group's picture exactly, with no image. Otherwise the group is drawn apart: its
  entries into an image, cleared, then that image joined once. So is a group rounded where one it
  holds is, both cutting a same square, since a pixel is cut by one rounded box at most.
- **Where a group does not weigh, it is not there.** The middle of a rounded window is drawn as if it
  had no group: opaque where it is opaque, hiding what lies behind. A group drawn apart for its
  corners alone takes one image of their four squares, side by side.
- **The choice depends on the scene alone, never on the damage**, so that a frame drawn from its
  damage equals the frame drawn whole. A group that goes from flat to apart, or back, is damaged
  where it weighs. One new, gone or changed damages its entries whole. A pixel comes out the same
  wherever the group's image starts: the shader counts from whole pixels, so an image that grows
  damages nothing.
- **An opaque region hides what lies behind it within the groups that weigh there**; past them, it
  hides nothing. The list's opaque pieces are those of the entry in its innermost group.
- **The images.** One for each level of groups drawn apart within groups drawn apart, as large as the
  largest such group drawn, its sides rounded up to 256 pixels, reused by each in turn within a
  frame. 8 bits a channel where the view blends in 8; 16-bit floats where it blends in 10, whose
  format has 2 bits of alpha: a set of 12 pipelines more, those that draw an entry. A group wholly hidden, behind a fullscreen game for instance, has none
  made. Held while the view's list has such a group, let go when a frame is drawn without one, or
  when four times larger than those listed need, at the next frame if the GPU still reads it.
- **With no memory for an image, the frame is drawn without**: each entry at the group's opacity and
  within its corners, its layers showing through one another, and the canvas's next frame whole. A
  game may hold the memory, and an output must not stay still for as long as a window fades.
- **Three levels of named groups at most** (a workspace, a column, a window). A deeper group's
  opacity is multiplied into its entries, but not into a blank, and its corners stay square. A group with more than 16
  entries where it weighs is drawn apart without looking further.
- **A blank fades and rounds with the group that holds it.** A node never captured, itself marked,
  still shows as an opaque black rectangle whatever its own opacity. Inside a faded workspace, its
  blank now fades with the workspace: nothing of the window is drawn in either case.
- **GLES gains nothing.** It draws no list of the scene's, and M2.9 removes it: with it, a special
  workspace's window still shows through its subsurface while it fades.
- **A view blends in sRGB's primaries, in gamma 2.2, 1.0 being 80 cd/m²**, sRGB's own white. The
  blend target says so, and the renderer refuses any other until Stage 5 converts to it.

## Alternatives considered

- **An image for every group faded or rounded**: the simplest. A browser's fade takes a window-sized
  image and a pass, and each rounded window several passes a frame for its corners, for a result
  equal but for rounding.
- **An image for each group, all kept in one frame**: no pass broken in two; but the memory grows
  with the number of windows, where one image reused is bounded by the screen.
- **The image only for the pixels where layers overlap**: fewer pixels; but where they overlap
  changes with each commit of an opaque region, and each change moves pixels from one path to the
  other, a level apart.
- **No image: layers weighed so that they add up to the group** (each layer behind divided by what
  the one in front lets through): each needs the alpha of what lies in front at each pixel, so a
  shader that reads every layer.
- **Rounding each surface by its window's box**, as today: the corner's edge shows both surfaces.

- **The images of a frame side by side in one**, all drawn before the output's pass: no pass broken in
  two, and many windows' corners would fit in one small image. It needs a packing, and still breaks
  the pass when full. Left for when several windows fade or round at once
  ([debt](../debt.md)).

## Consequences

- Most fades and all usual rounded windows take no image and no pass more than a surface faded or
  rounded alone. That lasts until a window has a shadow or a border of Yuna's, at Stage 6: they show
  with it at its corners, so it is drawn apart there. A group drawn apart costs one pass over its own
  pixels, within the damage, and breaks the output's pass in two past the first.
- The latch compares the entries of a named group two by two, 16 at most. Where no
  group is faded or rounded it costs 0.3 to 1.4 % more instructions than before, to look
  ([measurements](../measurements.md)). With every window rounded and drawn, a latch costs about twice as much.
- An entry in a faded group is never said opaque, nor one that reaches the corners of a rounded one:
  no plane may take it. A fullscreen window needs square corners to be shown by a plane.
- A pixel drawn apart rounds twice: it may lie a level from the same pixel drawn straight. The two
  never meet in one group but at the edge of its corners' squares.
- The groups are the scene's: each window of a special workspace that fades, and each popup, is one
  picture; the workspace is not ([debt](../debt.md)).

## Validation and reconsideration

Evidence: the scene's and the renderer's tests, among them the property tests over groups faded,
rounded and nested, against a model in 64-bit floats. Proposed again if a real scene nests more than
three such groups, or if the breaks of the output's pass show in a timed frame.
