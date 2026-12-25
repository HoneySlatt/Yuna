# 0210. Clients' dmabufs with Vulkan: imported while shown, let go before the frame that no longer shows them

- Status: Accepted; supersedes in part 0208 (no `--gpu` and no `linux-dmabuf` with Vulkan; a buffer's
  name never used again once let go)
- Date: 2026-12-25

## Context

With `--renderer=vulkan`, Yuna drew on the processor alone, what clients share through memory
([ADR-0208](0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).
A GPU's clients share dmabufs: files that name memory a GPU reads where it lies. Vulkan reads one by
*importing* it, and a new question comes with that: how long to keep it imported.

A client draws in two to four buffers in turn. The usual answer, Smithay's GLES's and wlroots', is to
import each once and keep it as long as its client keeps the buffer. With Vulkan it costs more than
memory. RADV, AMD's driver in Mesa, gives the kernel every buffer it has imported with every
submission, whatever the submission reads; and the kernel has a submission wait for what other
programs still draw in the buffers given with it, unless they were made for explicit
synchronisation. Yuna's frame then waits for a client that draws in a buffer **no one sees yet**.
Measured on the owner's machine, with a client busy for 330 to 380 ms in its next buffer: a
submission that reads nothing takes 0.3 to 7 ms when that buffer is not imported, 313 to 365 ms when
it is, and 0.8 to 3.5 ms once it is let go again. This is one cause of the frames held by a slow client
([issue #25](https://github.com/HoneySlatt/Yuna/issues/25)).

The milestone was cut in two with the owner's agreement on 2026-12-25: this decision covers importing;
showing the previous image while a client's drawing is not ready is M2.8d2's.

## Decision

- **A dmabuf is imported only while a surface that Yuna draws shows it, and never once its client has
  it back.** A commit that puts another in its place gives it back: Yuna lets go of the import in the
  same round, before the client is told, even if no frame shows the new one yet. Else a frame of
  another output, or a capture, would wait for what the client draws there. What no output shows any
  more is let go before the next frame is given to the GPU. The rule is the same on every device: it
  is deduced from no maker
  ([ADR-0207](0207-intel-and-nvidia-supported-by-design-said-unverified-until-they-run.md)).
  Shown again, it is imported again, under the same name.
- **It is imported once more when its client creates it, and let go at once**: the client learns then
  whether Yuna can read it, as `linux-dmabuf` asks, rather than find its window empty.
- **Nothing of it is copied, and its generation means nothing to the renderer**: several surfaces may
  show one dmabuf, each with its own count of its contents. This settles what ADR-0208 left open. A
  name in shared memory keeps ADR-0208's rule.
- **Each frame takes the buffers it reads from their clients, and gives them back**, by Vulkan's
  transfers from and to a foreign queue, each image in the layout `GENERAL` and read by shaders
  alone: from `UNDEFINED`, RADV would reset the client's compressed pixels, and an image that may be
  written would have it rewrite them.
- **Each import is dedicated to its image**, as wlroots makes them: Intel's driver, on i915, has a
  frame wait for a client's drawing only then.
- **What Yuna offers is what the driver answers**: for each pixel format Yuna draws, the modifiers the
  driver says it imports, reads and filters, up to the size it gives. Ten formats: ARGB, XRGB, ABGR
  and XBGR in 8 bits, in 10 bits, and ABGR and XBGR in 16-bit floats. A device without the four
  extensions this takes gets no `linux-dmabuf`: its clients share memory, those that can. A program
  that draws through Mesa's Vulkan on a GPU cannot, and shows nothing.
- **What a client says of its buffer is checked before the driver sees it**: planes in one file, as
  many as the modifier has, no flags, the image the driver lays out within the file's end, rows laid
  out one by one within it, which lavapipe does not check, and the checks of
  [ADR-0123](0123-the-headless-backend-virtual-outputs-llvmpipe-and-dmabufs.md) on the file itself.
- **Each buffer, each output and each renderer names its device** (`DeviceId`: the processor, or a
  GPU by its render node), and the renderer refuses a buffer of another. There is one device a Yuna
  today; copies between two wait for a machine that has them
  ([ADR-0082](0082-the-requirements-of-stage-2s-core-its-bets-made-rules-or-deferred.md), item 20).
- **`--gpu` and `--gpu=NODE` choose the GPU for Vulkan as for GLES**
  ([ADR-0201](0201-the-gpu-that-gpu-draws-on-the-one-named-else-the-primary.md)).
- **A buffer read by a frame that is late is not released to its client** until the GPU is done with
  the frame. Yuna then asks the GPU ten times a second, and draws the output again once it is done: a
  client that waits for that buffer need not ask for anything. An output removed gives them back at
  once: what its last frame shows, nobody sees.

## Alternatives considered

- **Kept imported as long as the client keeps the buffer**: one import a buffer, but the wait above,
  on the GPU Yuna's owner has.
- **Imported for the one frame that reads it**: no other window's buffer is ever given with a frame;
  but a window at rest would be imported again at each frame that something else moves, and what is
  shown is drawn already, once M2.8d2 waits for it.
- **The clients' fences taken off the shared buffers, or ignored**: `amdgpu` has a flag for it, set by
  whoever makes the buffer: its client, not Yuna.
- **A rule for AMD, another for the rest**: the cheaper import where the driver would not wait; but
  nothing tells Yuna which driver does, and ADR-0207 forbids to guess.
- **Copied into a texture of Yuna's when committed**: the client gets its buffer back at once; but it
  is a copy of the whole window at each frame, 32 MiB at 4K, and the copy waits all the same.

## Consequences

- A client that swaps buffers costs an import and a release at each of its frames: 20 to 35 µs of the
  state thread, measured on a loaded machine ([measurements](../measurements.md)). That is 13 to 22 %
  of the 157 µs a frame has beside a fullscreen game. `amdgpu` also has an unmapping wait for the
  process's own work, and the next submission for the unmapping: free while the loop waits for each
  frame, not once uwui draws on Yuna's device (M2.11).
- lavapipe imports only where it may open `/dev/udmabuf`: CI gives it that device, and the tests of
  imports with Vulkan fail there rather than skip.
- `unsafe` code comes to one more module of `yuna-render`, `src/dmabuf.rs` (3), and to
  `src/textures.rs`, 8 in place of 7 (`crates/map.toml`).
- A client that draws again in the buffer it shows, before Yuna gave it back, still holds Yuna's
  frames; so does one whose drawing is not done when it commits, until M2.8d2
  ([debt](../debt.md#the-vulkan-renderer)).
- Until M2.8d2, on a driver that does not have a submission wait for the client's drawing, a window
  may show an image not finished: by their sources, Intel's on Xe, NVK and turnip.
- An implicit modifier, `DRM_FORMAT_MOD_INVALID`, is not offered: Vulkan has no word for it. A client
  that knows no other shares memory.

## Validation and reconsideration

- **Tested on lavapipe, in CI**: a dmabuf drawn as a copy of it is, in each format; refused past its
  file's end, or of another device; two surfaces that show one; imported only while it shows; kept
  from its client while a late frame reads it.
- **Compared by an agent**, `scripts/compare-devices.py`: the renderer's tests on the machine's two
  GPUs, and GTK 4's and mpv's windows drawn alike by lavapipe and by each GPU, to the bit, from
  linear buffers and from each GPU's own layouts ([measurements](../measurements.md)). By hand, on both,
  buffers said in a GPU's own layout and shorter than their image were refused.
- **Asked of the driver**, and not checked by Yuna: that it answers truly which modifiers it imports;
  that it refuses planes that do not fit the modifier; that giving a buffer back to the foreign queue
  leaves it readable by its client. The wait for a client's drawing is asked of none.
- **Not verified**: Intel, NVK and turnip, whose sources alone were read, and NVIDIA's own driver,
  not even read; the wait a frame of a second output is spared, tested by what stays imported, not
  by a wait; a client that shares planes in several files; how often a frame waits in a real
  session, which M2.8d2 measures.
- **To look at again** at M2.8d2, which takes each buffer's fence itself, and at M2.11, the cost timed
  on a quiet machine beside uwui. Explicit synchronisation (M2.15) does not end the wait for every
  client: the kernel reads a flag of the buffer, not the protocol, and in Mesa RADV alone sets it.
  At M2.8e, with frames in flight, and at Stage 2b, with buffers on planes, what a frame or a plane
  reads must hold its buffer from its client, as a late frame does here
  ([ADR-0188](0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).
