# 0206. The Vulkan renderer as built: opaque pieces, an area filter and a closed set of pipelines

- Status: Accepted; superseded in part by 0208 (whose generations are unique) and [0213](0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md) (the filter of a photo or a film drawn smaller)
  and [0217](0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)
  (the pipelines of the groups' images)
- Date: 2026-12-24

## Context

`yuna-render` draws the scene's render lists with Vulkan, alone, before Yuna draws with it
([ADR-0106](0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md),
[ADR-0133](0133-yunas-scene-retained-its-damage-found-at-each-latch.md),
[ADR-0134](0134-blending-gamma-2-2-everywhere-its-precision-set-by-the-content.md)). Building it
left choices that those ADRs do not make, and one question of M2.8a: what an entry called opaque
hides.

The scene leaves out of the damage what changes behind an entry's opaque region. A window whose
buffer holds its translucent shadow tells its content opaque. At a fractional scale, a filter mixes
the shadow's texels into the content's outermost pixels, which are then a little see-through. What
changes behind them is not in the damage: it would stay there, stale.

## Decision

- **The list carries each entry's opaque pieces, and the renderer draws them opaque.** A piece is a
  rectangle of the view's pixels in which the scene hides what lies behind. There, the renderer
  forces alpha to 1 and draws nothing behind; the rest of the entry is blended. An edge that mixed
  in a shadow is thus drawn over black: at most a little darker, never stale. The damage and the
  drawing follow the same rectangles.
- **A change of the opaque region of an entry opaque in part is a change of the entry**, since it
  is drawn otherwise. Each node counts the changes of its region, and the latch compares the counts:
  the whole entry is then damaged. One opaque whole before and after, or below opacity 1, draws the
  same and is not.
- **How a buffer is read depends on its size on screen, not on whose it is.** Copied, texel for
  texel, when it is shown at its size on whole pixels; averaged by the area filter of
  [ADR-0124](0124-x11-windows-across-outputs-of-different-scales.md) when it is drawn smaller on
  both axes, or on one and at its size on the other; the bilinear filter else. The list does not say
  which window is X11's, and a Wayland window drawn smaller gains the same sharpness. The filter
  reads texels by their number, where a sampler's place loses its fractions past 8,000 texels. None
  reads a texel its source does not touch.
- **One texture a buffer**, holding a generation of its content; the list says what changed since.
  Generations are unique across surfaces, which the caller sees to.
- **The renderer never touches a client's memory.** Its caller copies what changed into the staging
  buffer it is handed (`ClientBuffers`), and answers there for a client that shrinks its file.
- **A canvas owns its images and knows their ages**: the scene numbers the lists a view gives, and
  an image's age is the difference. A list skipped or refused leaves nothing stale, and a caller has
  no age to get wrong.
- **The final pass alone is dithered**, by an ordered dither whose threshold depends on the pixel's
  place, and rounds to the output's codes itself: Vulkan lets a device round to either neighbour.
- **The pipelines are a closed set**, 13 for each output format (four ways to fill a pixel, three to
  join what is behind, the last pass), compiled together before the first frame, on a thread the
  caller gives: the crate starts none
  ([ADR-0152](0152-the-table-of-tasks-one-spawner-the-x11-manager-inline-at-m2-17.md)).
- **A buffer whose pixels are missing is drawn black where it is opaque**, and nothing elsewhere;
  the frame says how many, and the next is drawn whole.
- **Memory is counted, never thrown out**: by use, and by client. Past a limit of the device's, it
  is refused.
- **The tests draw on lavapipe with the validation layer**, and fail on any message. The layer misses
  some waits: between two frames that use one image, before a frame is read back, and memory freed
  while a frame reads it. Those are checked by reading.

## Alternatives considered

- **The latch comparing the pieces themselves**: damages nothing when a region changes by less than
  a pixel, at five times the instructions, and a copy of every piece at each latch.
- **The region's change stamped on the node as a move is**: 1.5 instructions an entry instead of 12,
  but what does not show, a window opaque whole that grows by less than a pixel, would be drawn again.
- **The canvas counting the lists it is given**: nothing to add to the scene, but a list the caller
  forgets to give leaves stale pixels, and nothing says so.
- **Only entries opaque whole are drawn opaque**, the others blended: simplest, but leaves the stale
  edges above.
- **The scene's opaque pieces shrunk by what the filter reaches**: no darker edge, but more drawn
  behind each window at a fractional scale, and the scene would have to know the renderer's filters.
- **The colour divided by its alpha in the pieces**: no darker edge either, at the cost of a division
  a pixel for every window, for a line one pixel wide.
- **The area filter for X11 windows alone**, as ADR-0124 has it: the list would need to say so, and
  two windows drawn smaller by as much would look different.
- **The dither as noise that changes at each frame**: hides better, but every frame would differ and
  nothing could rest.
- **Pipelines compiled when first needed**: a faster start, and a late frame the first time each is
  used.

## Consequences

- The scene's latch costs about 1 % more instructions than before, 12 an entry drawn, still less
  than the parity baseline's ([measurements](../measurements.md)). It allocates nothing.
- Two debts are paid: the area filter past 8,000 texels, for the Vulkan path, and the see-through
  edges.
- lavapipe compiles a pipeline to machine code only when it is first drawn with, whatever was
  compiled before, and keeps the result on disk: the first frame of a new machine, or of a program
  given an empty cache, is late there. Drawing once with every pipeline ahead would cost each start
  that time for pipelines most never use; M2.9, which holds the processor tier to its budget, decides
  ([debt](../debt.md#the-vulkan-renderer)).
- Yuna counts generations a surface today: M2.8c makes them unique before it draws with this crate
  ([debt](../debt.md#the-vulkan-renderer)).
- A Wayland window drawn smaller will look sharper than through GLES once Vulkan draws: the captures
  held for parity move there at M2.8c, on the owner's eye.

## Validation and reconsideration

Evidence: over random sequences of changes, at scales 1, 1.25 and 1.5, in 8 bits and 10, with and
without final steps, a frame drawn from its damage equals the frame drawn whole; both follow a model
in 64-bit floats; a ramp keeps each code of its source in each band of luminance. Faults put in by
hand made these tests fail, but for the waits said above. Figures in the [measurements](../measurements.md). Not verified: what
the edges look like on a real screen, a GPU's pixels against lavapipe's, and what happens when a device is lost, hangs or
runs out of memory. Proposed again if the
darker edge shows to the eye, or if one texture a buffer costs a client with several buffers too
much memory at M2.8c.
