# 0211. A commit waits in its queue until its buffer is drawn

- Status: Accepted; supersedes in part
  [0162](0162-yuna-surfaces-stores-the-cores-record-the-modules-keep-their-copies.md) (the boundary's
  calls and the modules' type while Smithay's store runs)
- Date: 2026-12-25

## Context

A client that draws on a GPU commits its buffer before the GPU has drawn it. Yuna drew each buffer as
soon as it was committed: its own frame then waited for the client's drawing, which held every
window. On the owner's machine, with a program that takes tens of milliseconds an image, frames took
up to 162 ms ([issue #25](https://github.com/HoneySlatt/Yuna/issues/25)). On a driver that waits for
nothing, the window would show an image half drawn.

The kernel knows when the drawing ends: each dma-buf carries *fences*, which programs may wait for.
KWin, Mutter, Hyprland and niri hold the client's commit until then. A crate of Yuna's own,
`yuna-surfaces`, will hold commits so
([ADR-0161](0161-the-queue-of-commits-wayland-1-26s-content-update-graph.md) to
[ADR-0167](0167-the-content-update-graph-where-the-text-is-silent-drops-and-merges.md)), but it is
wired at M2.16 only; until then Smithay's queue holds them.

## Decision

- **The whole commit waits, in Smithay's queue.** Its buffer, its size, its frame callbacks and its
  presentation feedback apply together, once its buffer is drawn. What the surface showed stays shown.
  The commits that follow on that surface wait behind it, and a synchronised subsurface's wait holds
  its parent's commit: a window and its parts always show one moment of the client's.
- **The fence is taken once, at the commit**: `poll` says whether the dma-buf is still being drawn in,
  and if so `DMA_BUF_IOCTL_EXPORT_SYNC_FILE` gives a file that is readable once what was asked so far
  is done. Work asked later cannot put it off. A buffer gives one for
  each of its planes, in the same file or not. A kernel before Linux 6.0 gives none: the commit then applies at once, as before.
- **Nothing polls.** The fences waited for are in one epoll, one source of the event loop
  (`client_fence`): with none waited for, nothing wakes.
- **With both renderers.** The wait is before the renderer, and GLES is the default until M2.9.
- **No time limit**, as
  [ADR-0163](0163-constraints-tokens-the-core-gives-the-transactions-time-the-crates.md) has it: a
  drawing that never ends holds its own window alone, and the kernel ends one that hangs its GPU.
- **A wait is let go early when what follows needs the commit applied**: the surface's buffer is
  removed, its window or popup goes, its window not shown yet is asked to minimise, a popup or a
  dialog (Wayland's or X11's) opens on a window or a popup not shown yet. The commit
  then applies at once, and a frame may wait for the drawing, as if nothing had held it. A wait whose
  image can never show is dropped: its surface is destroyed, or it is a synchronised subsurface that
  commits another image, or removes it, before its parent commits. One that commits again without an
  image keeps its wait: the image not drawn is still what it will show.
- **Bounds.** A surface whose commit would be the 33rd to wait
  ([ADR-0164](0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)'s 32), or
  its client's 257th, lets its own waits go. If its client's still pass 512, all of them go. A client
  so holds 512 of Yuna's descriptors at most, 514 for an instant with images of three planes, and takes no other client's room. It is named in
  the log once.
- **What follows a commit is done once a transaction**: the surfaces whose state applied together are
  read as one tree, from the highest that waits for no parent. A commit that waited applies inside
  the request of another surface, or of none, so "the surface being committed" no longer says which.
  Smithay's fork tells when a transaction is applied
  ([its patches](../smithay-patches.md)).
- **The boundary with the protocol modules, restated whole**, in place of ADR-0162's while Smithay's
  store runs. Each module of Yuna's own keeps its double-buffered state in `yuna-surfaces`'
  `Buffered<T>`. What a request writes belongs to the surface's next commit, by its number; when
  Smithay applies a commit, the boundary (`state.rs`) tells each module that number, and the module's
  state of it becomes current. The number is counted by Smithay itself, in its cached state, each time
  it takes a surface's pending state: a module's applies exactly when Smithay's does. The boundary
  also tells that a surface is destroyed: two calls. `DoubleBuffered` and `surfaces.rs` are removed.
  From M2.16, with Yuna's store, ADR-0162's three calls stand.
- **A client that draws again in the image it shows is counted, not held.** Its new work comes after
  the commit, so no commit is there to hold: Yuna's frame still waits for it. With Vulkan, Yuna asks
  at each frame whether a buffer it shows is being drawn in, counts it, and names the program in the
  log once. The owner chose this on 2026-12-25; copying such a client's image is to be decided on
  what is counted, after M2.8e.

## Alternatives considered

- **Only the buffer held, the rest of the commit applied at once**: the client's callback would come
  sooner, and a client that needs more than a refresh an image would show more of them. But a
  window's new size would show with its old image, and Yuna would keep a second state beside
  Smithay's. wlroots applies the commit at once and waits for no fence; the four others hold it whole.
- **The import held, in the renderer**: the scene would draw two images of one surface, for Vulkan
  alone.
- **The dma-buf itself in the epoll**: no file to export, but it is readable only once nothing at all
  is asked of it: a client that draws in it again puts it off without end.
- **A time limit**: an image half drawn, or a frame held, at the moment the machine is the slowest.
- **`yuna-surfaces` wired now**: it is M2.16, with its own comparison against Smithay's store.
- **The image copied for a client that draws in what it shows**: 32 MiB a frame for a 4K window, for
  every client, since which ones do is known too late.
- **When the client asked for each commit, given by MCP's `frames`**: its reply would pass the size it
  promises. An agent sees the waits in `rest`, by its source `client_fence`.

## Consequences

- A client whose image takes longer than a refresh gets its frame callback later than before. One
  that starts its next image at that callback then shows an image every second refresh, where it
  could show more (reasoned, not measured).
- **Yuna's frame can still be held**: by a client that draws in the image it shows; by one GPU's queue,
  when the client's work is before Yuna's in it (M2.8e); by a wait let go early
  ([debt](../debt.md#the-vulkan-renderer)).
- For each plane of a GPU buffer committed, one system call if it is drawn already; else four at the
  commit, three once it is drawn, and one wake for the image.
- `unsafe` code comes to `crates/yuna/src/fences.rs` (2): rustix has no function for the kernel's
  call. `waits.rs` names Smithay; `surfaces.rs`, which did, is gone (`crates/map.toml`).
- Smithay's fork gets four patches: the end of a transaction; how many wait; the buffers a destroyed
  surface had committed and not applied, given back; a subsurface's destruction.
- M2.15's explicit fences (`linux-drm-syncobj`) give the same kind of file, for the same wait.
- uwui (M2.11) is not concerned: what it draws is no client's commit.

## Validation and reconsideration

- **Tested without a GPU**, the test saying which buffers are not drawn: no frame held, Yuna at rest
  while it waits; each case above that lets a wait go; the bounds; sequences drawn at random, whose end
  is compared with the same sequence drawn at once.
- **Run on two GPUs** by `scripts/slow-client.py`, with real fences
  ([measurements](../measurements.md)).
- **Read in their sources alone**: i915's kernel driver, NVK and Xe. NVK marks every reading as a
  drawing, so a commit may wait for unrelated work; Xe gives a fence only through Mesa's Vulkan
  swapchain; NVIDIA's own driver may give none. Without a fence, all is as before.
- **To look at again** at M2.8e, with drawing off the loop; at M2.15; at M2.16, where `yuna-surfaces`
  takes the queue.
