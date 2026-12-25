//! Yuna's Vulkan renderer, alone: it draws the scene's render lists
//! ([`yuna_scene::RenderList`]) into images, and reads them back
//! ([ADR-0106](../../../docs/adr/0106-vulkan-alone-and-uwui-hosted-for-what-yuna-draws.md),
//! [ADR-0213](../../../docs/adr/0213-colours-joined-as-applications-author-them-computed-in-light-the-panel-once-at-the-end.md),
//! [ADR-0206](../../../docs/adr/0206-the-vulkan-renderer-as-built-opaque-pieces-an-area-filter-and-a-closed-set-of-pipelines.md),
//! [ADR-0208](../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md),
//! [ADR-0210](../../../docs/adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md),
//! [ADR-0217](../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).
//!
//! This crate is level 2 of the crate map
//! ([ADR-0159](../../../docs/adr/0159-the-boundary-each-modules-surface-state-applied-as-smithay-applies-it.md)):
//! it owns `ash`, Vulkan's binding, and no type of it crosses this interface
//! ([ADR-0203](../../../docs/adr/0203-the-vulkan-binding-ash.md)). It knows no Wayland object, no
//! compositor and no display. Yuna draws with it when asked, `--renderer=vulkan`.
//!
//! # The parts
//!
//! - [`Vulkan`]: the loader, the devices it lists, and in the tests the validation layer.
//! - [`Renderer`]: one device opened. [`Renderer::draw`] draws a list and gives it to the GPU
//!   without waiting; [`Renderer::read`] reads a frame's pixels.
//! - [`Canvas`]: the images one view is drawn into in turn, at most [`CANVAS_IMAGES`]. It knows how
//!   old each is, so that only the list's damage is drawn again.
//! - [`ClientBuffers`]: what the caller gives of the clients' memory: pixels to copy, or a dmabuf
//!   ([`Dmabuf`]) read where it lies.
//! - [`PipelineCompiler`]: the pipelines, compiled on a thread of the caller's.
//! - [`FrameWaiter`]: what waits for frames on a thread of the caller's, while the renderer's draws.
//!
//! # A frame
//!
//! ```text
//! let list = scene.latch(view, frame, &mut effects)?;       // yuna-scene
//! let frame = renderer.draw(&list, &mut canvas, &mut buffers)?;
//! // … once renderer.is_done(&frame)?:
//! scene.return_list(list, &mut effects);
//! ```
//!
//! What to draw is decided first, front to back, on the processor (`plan.rs`): inside the damage of
//! the image's age, each entry takes the rectangles where it shows, less what the opaque pieces in
//! front hide. The clients' pixels it needs and lacks are copied to a staging buffer, then to the
//! buffers' textures; a dmabuf is imported once, taken from its client before the drawing and given
//! back after. The rectangles are drawn back to front. A group the list says is drawn apart is first drawn into
//! an image of its own, which is then drawn as one entry is. A view with final steps is drawn into
//! an intermediate image, which one more pass takes through them to the canvas.
//!
//! # What it promises
//!
//! - **A frame drawn from its damage is the frame drawn whole**, bit for bit, unless it lacked a
//!   client's pixels ([`Frame::missing`]): a pixel's colour depends on its place alone, never on
//!   the rectangle it is drawn in.
//! - **What the list says is opaque hides what is behind it.** An entry's opaque pieces
//!   ([`RenderList::opaque_pieces`](yuna_scene::RenderList::opaque_pieces)) are drawn at alpha 1,
//!   whatever their texels', and nothing is drawn, nor copied, behind them.
//! - **A group faded or rounded is one picture** ([`RenderList::groups`](yuna_scene::RenderList::groups)):
//!   what one of its entries hides of another never shows. Where each pixel shows one of its entries
//!   alone, that entry is drawn with the group's opacity and corners, and takes no image; elsewhere
//!   its entries are drawn apart, where they show inside the damage.
//! - **Every pixel is opaque**: what no entry covers is black.
//! - **Blended in gamma 2.2 as it is encoded**, in 8 bits or 10, with no conversion (ADR-0213). A
//!   buffer shown pixel for pixel keeps its exact codes when its bits, the blend's and the output's
//!   are as many; blended in 10 bits for an output of 8, a pixel may move by one level.
//! - **Three ways to read a buffer**: copied, when each texel falls on a pixel; averaged over what
//!   each pixel covers, when it is drawn smaller; the bilinear filter, when it is drawn larger. No
//!   texel its source does not touch is read.
//! - **The final steps**, in their order: night light, a filter on decoded light, dimming; then an
//!   ordered dither to the output's codes.
//! - **No pipeline is made inside a frame** once [`PipelineCompiler::run`] has: they are a closed
//!   set, 13 for each output format, and 12 for the images of groups blended in 10 bits. lavapipe
//!   alone still turns one into machine code when it is first drawn with, unless its cache on disk
//!   holds it.
//! - **What it asks of the driver without a promise is told.** A queue ahead of other programs'
//!   ([`QueuePriority::High`]) is a driver's to refuse; the renderer then opens on a normal one,
//!   and says which it has ([`Renderer::priority`]).
//! - **A frame's times are the GPU's own** ([`Renderer::gpu_times`]), told on the system's
//!   `CLOCK_MONOTONIC` where the driver reads both clocks together, as Mesa's do.
//! - **Its memory on the device is counted** ([`Renderer::memory`]), and each client's
//!   ([`Renderer::memory_of`]).
//!
//! # What the caller answers for
//!
//! - No two scenes share a [`SceneId`](yuna_scene::SceneId): a canvas knows a list by its scene,
//!   its view and its number. Lists may be skipped.
//! - A name of copied pixels keeps one size and one format, and is never used again once
//!   [`Renderer::forget`] was told it. That is called once the caller names nothing by it any more
//!   *and* the scene released its last use: until then it still shows. The client's buffer behind a
//!   name may change: the list says what changed with it, as for any new content.
//! - A dmabuf's name is that of one dmabuf for good. It may be forgotten and drawn again, which
//!   imports it again. **It is forgotten before the first frame that no longer shows it is drawn**:
//!   a driver may have every frame wait for what a client draws in any buffer still imported.
//! - A dmabuf's file never shrinks, and its client is not told to draw in it again before the
//!   frames that read it are done.
//! - A [`Frame`] is asked about to the renderer that drew it, no other.
//! - **No two contents of one name of copied pixels share a generation**: a texture is found by the
//!   name and tells by the generation alone whether it is up to date. A dmabuf's means nothing here.
//! - A list goes back to its scene only once its frame is done, or the device lost, which reads
//!   nothing more.
//! - An image being shown is not known here: nothing keeps `draw` from taking it again. Yuna shows
//!   none before Stage 2b.
//!
//! # When something fails
//!
//! Each failure is a [`RenderError`], never a panic. A frame that failed, or lacked a client's
//! pixels ([`Frame::missing`]), leaves nothing stale: the canvas's next frame is drawn whole. An
//! entry without its pixels is black where it is opaque, and nothing elsewhere. Where there is no
//! memory for the image of a group drawn apart, its layers show through one another
//! ([`Frame::layered`]). After
//! [`RenderError::DeviceLost`] the renderer draws nothing more, and no frame still out ends: its
//! caller gives their lists back and opens another. When the
//! GPU hangs, what it may still read is left allocated, never freed under it, and a renderer or a
//! canvas dropped then waits 5 seconds at most.
//!
//! # Its bounds
//!
//! - A canvas: 1 to [`CANVAS_IMAGES`] images, each side at most [`Renderer::longest_side`]. With
//!   every image being drawn, `draw` refuses the frame ([`RenderError::Busy`]); it never waits for
//!   the GPU.
//! - What is left to draw is no longer cut past 128 rectangles, those of the damage aside: what an
//!   opaque piece hides is then drawn too, and covered.
//! - A pixel of a buffer drawn smaller averages 4 texels a side at most, its middle ones.
//! - An image for each level of groups drawn apart within one another, at most
//!   [`JOINED_DEPTH`](yuna_scene::JOINED_DEPTH), each as large as the largest such group drawn and
//!   never larger than the view, 4 bytes a pixel, or 8 for a view blended in 10 bits. A canvas holds
//!   them while its lists name such a group, and lets go one when it draws a list that names none, or
//!   whose groups need less than a quarter of it.
//!   Each such group past the first breaks the view's pass in two.
//! - One texture a buffer, as large as it: what bounds a client's buffers bounds its textures. A
//!   dmabuf takes none of the renderer's memory; it is counted apart ([`GpuMemory::imported`]).
//!   Nothing is thrown out to make room; a texture there is no memory for is a missing buffer.
//!   Each image and buffer is a piece of memory of its own; past the pieces the device allows, or a
//!   heap's size, it is refused ([`RenderError::OutOfMemory`]).
//!
//! # What it does not do yet
//!
//! It does not wait for a client that still draws in its dmabuf, which its caller should not show
//! yet: the driver may, and holds the frame, or may not, and the frame shows it unfinished. It reads no YUV dmabuf, nor one whose
//! planes lie in several files, and shows nothing (Stage 2b). Float images to draw into,
//! display profiles, colour descriptions and encodings other than gamma 2.2 are Stage 5's: a view
//! that asks for one is refused ([`RenderError::Unsupported`]); an entry's colour description is
//! not read. A list that names an image to copy is drawn all the same.
//!
//! # Its costs
//!
//! `examples/compose.rs` times them; the figures are in
//! [the measurements](../../../docs/measurements.md).

mod canvas;
mod clock;
mod dmabuf;
mod error;
mod gpu;
mod pipelines;
mod plan;
mod region;
mod renderer;
mod textures;
mod vulkan;

pub use canvas::{CANVAS_IMAGES, Canvas};
pub use dmabuf::{Dmabuf, DmabufPlane};
pub use error::RenderError;
pub use gpu::QueuePriority;
pub use pipelines::PipelineCompiler;
pub use renderer::{Frame, FrameWaiter, GpuMemory, GpuTimes, Renderer};
pub use textures::{BufferInfo, BufferPixels, ClientBuffers};
pub use vulkan::{DeviceInfo, DeviceKind, Vulkan};
