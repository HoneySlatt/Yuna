# 0208. Vulkan in Yuna behind a switch: one copy a surface, the loop waiting for each frame

- Status: Accepted; supersedes in part 0205 (the name of a buffer in shared memory, and the files
  of the feed that name Smithay) and 0206 (whose generations are unique); superseded in part by 0210
  (no `--gpu` and no `linux-dmabuf` with Vulkan; a buffer's name never used again once let go) and by
  [0226](0226-a-frame-is-given-to-the-gpu-and-ended-when-it-is-done.md)
  (the loop waits for each frame)
- Date: 2026-12-24

## Context

Yuna's own Vulkan renderer
([ADR-0206](0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md))
and the scene it draws
([ADR-0205](0205-the-scene-fed-from-each-frame-and-checked-against-smithays.md)) were each built and
tested alone. The program must now draw with them, while GLES stays the default until M2.9, so that
each can be compared with the other. The whole was too large for one milestone, and the owner agreed
to split it on 2026-12-24: this one draws what clients share through memory (`wl_shm`); the GPU's
buffers come at M2.8d, and drawing on time at M2.8e.

Three choices were open. A client that draws from memory uses two to four buffers in turn: with one
texture a buffer, as ADR-0205 and ADR-0206 have it, Yuna would hold as many copies of each window
where GLES holds one, 32 MiB each at 4K. The renderer hands a frame to the GPU without waiting, and
Yuna's loop had to do something meanwhile. And files had to join the lists of the crate map
([ADR-0151](0151-the-crate-map-checked-by-rustc-and-a-script-yuna-transitional.md)), which only an
ADR may lengthen.

## Decision

- **`--renderer=gles|vulkan` chooses what Yuna draws with**, for `yuna --headless` and `yuna mcp`;
  GLES without it. The switch lives until M2.9 makes Vulkan the default and removes GLES: it is no
  lasting option. With GLES, the program makes no scene and pays nothing.
- **Vulkan draws on the processor alone for now**, through Mesa's lavapipe: `--gpu` beside it is
  refused, and no `linux-dmabuf` is offered, so that clients share memory. Both end at M2.8d.
- **A surface that shows shared memory has one name in the scene, whichever buffer it holds**, and so
  one copy on the renderer's side: only what its client changed is copied, into the one texture. The
  name changes when the size or the format of its buffer does. A dmabuf keeps a name of its own for
  as long as its client keeps it, since the renderer reads it in place.
- **A generation is unique for one name**, not across surfaces: a name in shared memory has one
  surface, which counts its contents. A dmabuf shown by several surfaces is for M2.8d to settle.
- **The loop waits for each frame**, 5 seconds at most, as it does with GLES. An output has one image.
  Past the bound the frame has failed; the output draws no other until the GPU has done with it, and
  its list is kept until then, since the GPU may still read what it names. Drawing off the loop is
  weighed at M2.8e, on figures.
- **After a frame that failed or lacked a client's pixels, the next is drawn whole**, changed or not:
  the scene gives a whole list when asked (`Scene::draw_whole`).
- **The pipelines are made at the start**, before the socket is printed: no frame waits for Vulkan
  to make one. Lavapipe still turns each into machine code when it is first drawn with, unless its
  cache on disk holds it ([debt](../debt.md#the-vulkan-renderer)). What a start may cost with Vulkan
  is held to its budget at M2.9.
- **The headless stories run with each renderer, and so do those of the program**: its command line,
  `yuna mcp`, the real applications and the consumers. It is the step `tests-vulkan` of
  `scripts/check.sh`, a job of its own in CI. Opium's weekly story and WLCS stay with GLES until
  M2.9. Where the two draw differently on purpose, Vulkan has an image of its own
  (`crates/yuna/tests/captures/vulkan/`), each named in this ADR's consequences.
- **The crate map's lists**: `render/gles.rs` takes over `render.rs`'s `unsafe` and its static, and
  goes at M2.9. `scene/copies.rs` holds one `unsafe` block, the copy out of a client's pool, by
  pointer, since the client may write to it meanwhile. `render/gles.rs`, `render/vulkan.rs` and
  `scene/copies.rs` name Smithay; the last two stay until M2.19: they name the shared memory Smithay
  maps, and a rectangle of its geometry.

## Alternatives considered

- **One texture a buffer for shared memory too**: simplest, and right for a client whose buffers all
  stay current; but two to four times the memory of each window, and each buffer brought up to date in
  its turn with the changes of the others.
- **The texture handed from one buffer to the next, inside the renderer**: the same memory, but the
  renderer would have to guess which buffers belong to one surface; the feed knows it.
- **Generations counted for the whole process**: they keep ADR-0206's contract as it was, but each
  surface needs its own count to know what changed since, and two for one fact would drift.
- **Drawing off the loop at once**: the loop stays free for input during a slow frame, but frames,
  captures and the release of buffers would all change with the renderer, and a fault could come from
  either.
- **A renderer chosen by an environment variable**: nothing to keep in `--help`, but a mistake in its
  name would silently draw with GLES.
- **The two renderers in one Yuna, compared at each frame**: closest comparison, at twice the memory
  and time; the images held, and the same stories run on each, find the same faults.

## Consequences

- A window drawn smaller looks sharper with Vulkan than with GLES, as ADR-0206 said: the held scenes
  `buffers_resampled_at_1_5` and `subsurfaces_side_by_side_at_1_5` have an image of Vulkan's own. The
  owner judges the look; if it is refused, the area filter goes back to X11 windows alone.
- A snapshot that freezes a window freezes its buffers' names (ADR-0202). A name in shared memory goes
  on changing: when the first effect uses snapshots, at Stage 6, the feed must give the surface a new
  name once the old one is frozen.
- GPU clients draw in memory with Vulkan until M2.8d.
- After a frame that failed or came late, the output holds no image, where GLES keeps the one
  before: an agent's capture then has the output drawn again.
- A surface that goes from a format without alpha to one with alpha, at one size, shows what is
  behind it; GLES keeps it opaque.
- The staging memory of the largest recent upload stays with the image at rest
  ([debt](../debt.md#the-vulkan-renderer)).

## Validation and reconsideration

Evidence: the stories above pass with both renderers, a late frame among them; the images held for
parity, but for the two above, are GLES's; the hour of a real session that ADR-0205 left to this
milestone was run, 576 programs opened and closed, with no fault, no warning and no growth of its
memory; random stories of the closing review, each frame compared with one drawn afresh, found no
wrong pixel; figures in the [measurements](../measurements.md). What it asks of the driver, on any
maker's GPU: Vulkan 1.3, as ADR-0206; nothing is deduced from the maker. Not verified: any real GPU,
a drawing that hangs, a device lost (M2.10). Proposed again if a client is found whose buffers, in
one name, cost more to copy than a texture each, or if waiting on the loop costs an input its budget
at M2.8e.
