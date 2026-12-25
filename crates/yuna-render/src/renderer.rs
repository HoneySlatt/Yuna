//! The renderer: a render list drawn into a canvas, and its pixels read back.

#![expect(unsafe_code, reason = "every call of Vulkan's is unsafe")]

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use ash::vk;
use drm_fourcc::DrmFormat;
use yuna_colour::description::TransferFunction;
use yuna_colour::steps::{AffineFilter, BlendFormat, BlendTarget, FinalSteps};
use yuna_scene::{Content, Owner, RenderList};
use yuna_types::{BufferId, DeviceId, FrameId, PixelRect};

use crate::canvas::{Blended, Canvas, Commands, TIMES};
use crate::dmabuf::Dmabuf;
use crate::error::RenderError;
use crate::gpu::{Gpu, HostBuffer, LAST_WAIT, Use, WHOLE_IMAGE};
use crate::pipelines::{PipelineCompiler, Pipelines, STAGES, Set, target_format};
use crate::plan::{Constants, Contents, Join, Plan, constants, shown, to_clip};
use crate::region::intersection;
use crate::textures::{ClientBuffers, PIXEL, Textures};
use crate::vulkan::{DeviceInfo, Vulkan};

/// Draws render lists on one device, on the thread that holds it.
pub struct Renderer {
    gpu: Arc<Gpu>,
    /// What the GPU may still use; none once let go.
    held: Option<Held>,
    plan: Plan,
    barriers: Vec<vk::ImageMemoryBarrier2<'static>>,
    /// The submissions made.
    submitted: u64,
}

/// What the renderer's frames read, let go together once the last is done.
struct Held {
    pipelines: Arc<Pipelines>,
    textures: Textures,
}

/// A frame given to the GPU ([`Renderer::draw`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// The list's.
    pub id: FrameId,
    /// Which image of its canvas it is drawn into, from 0.
    pub image: usize,
    /// Whether its list was latched while the scene was locked ([`RenderList::locked`]): what shows
    /// or keeps the image keeps the mark with it.
    pub locked: bool,
    /// The draws that lacked their buffer, which could not be read or had no memory for its
    /// texture: black where they are opaque, nothing elsewhere. An entry's opaque pieces and the
    /// rest of it are two draws. The canvas's next frame is then drawn whole.
    pub missing: usize,
    /// The dmabufs imported when it was given to the GPU, those it does not read included: a driver
    /// may have it wait for what clients draw in each ([`Renderer::forget`]).
    pub imported: usize,
    submission: u64,
}

/// How long the GPU took for a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuTimes {
    /// The clients' pixels copied to their textures.
    pub copies: Duration,
    /// The entries, and the final steps.
    pub drawing: Duration,
}

/// The bytes of memory the renderer holds on its device, by what they are for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuMemory {
    /// The copies of the clients' buffers ([`Renderer::memory_of`] by client).
    pub textures: u64,
    /// The clients' dmabufs imported now: their clients' memory, read where it lies.
    pub imported: u64,
    /// The canvases' images.
    pub targets: u64,
    /// What goes to the GPU and back.
    pub transfers: u64,
}

impl GpuMemory {
    /// All the renderer took itself: what is imported is its clients'.
    pub fn total(&self) -> u64 {
        self.textures + self.targets + self.transfers
    }
}

impl fmt::Debug for Renderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Renderer")
            .field("submitted", &self.submitted)
            .finish_non_exhaustive()
    }
}

impl Renderer {
    /// Opens `device`, to blend and to draw into images of `formats`: `Unorm8`, `Unorm10` or both.
    /// Its pipelines are not compiled yet ([`Renderer::compiler`]).
    pub fn open(
        vulkan: &Vulkan,
        device: &DeviceInfo,
        formats: &[BlendFormat],
    ) -> Result<Renderer, RenderError> {
        if formats
            .iter()
            .any(|&format| target_format(format).is_none())
        {
            return Err(RenderError::Unsupported("16-bit floats"));
        }
        let gpu = Arc::new(Gpu::open(Arc::clone(&vulkan.shared), device)?);
        Ok(Renderer {
            held: Some(Held {
                pipelines: Arc::new(Pipelines::new(&gpu, formats)?),
                textures: Textures::new(&gpu),
            }),
            gpu,
            plan: Plan::default(),
            barriers: Vec::new(),
            submitted: 0,
        })
    }

    /// What compiles its pipelines, for the caller to run on a thread of its own before the first
    /// frame: a frame drawn before then compiles them itself, or waits for that thread.
    pub fn compiler(&self) -> Option<PipelineCompiler> {
        self.held.as_ref().map(|held| PipelineCompiler {
            pipelines: Arc::clone(&held.pipelines),
        })
    }

    /// Whether its pipelines are compiled, so that a frame waits for none; or failed to, which
    /// every frame then says.
    pub fn is_ready(&self) -> bool {
        self.held
            .as_ref()
            .is_some_and(|held| held.pipelines.ready())
    }

    /// The device it draws on.
    pub fn device(&self) -> DeviceId {
        self.gpu.id
    }

    /// The formats and modifiers of the dmabufs it imports; none on a device that cannot. All are
    /// as good: a pixel is read whole from each.
    pub fn dmabuf_formats(&self) -> Vec<DrmFormat> {
        let importer = self.gpu.importer.as_ref();
        importer.map_or_else(Vec::new, |importer| importer.formats().collect())
    }

    /// Whether it can read `dmabuf`, found by importing it, and letting it go at once: its client
    /// can then be told before it shows it.
    ///
    /// Its caller answers for the file: the device, or a driver on the processor, reads it each
    /// time it draws with it, so it never shrinks and always maps.
    pub fn check_dmabuf(&self, dmabuf: &Dmabuf<'_>) -> Result<(), RenderError> {
        let held = self.held.as_ref().ok_or(RenderError::DeviceLost)?;
        held.textures.import(dmabuf).map(drop)
    }

    /// The longest side of an image it draws, in pixels.
    pub fn longest_side(&self) -> u32 {
        self.gpu.longest_side
    }

    /// Makes a canvas of `images` images, held between 1 and
    /// [`CANVAS_IMAGES`](crate::CANVAS_IMAGES), of `size` pixels, as width and height, in `format`.
    pub fn canvas(
        &self,
        size: (u32, u32),
        format: BlendFormat,
        images: usize,
    ) -> Result<Canvas, RenderError> {
        Canvas::new(&self.gpu, size, format, images)
    }

    /// Draws `list` into the image of `canvas` drawn the longest ago, and gives it to the GPU,
    /// without waiting for it. `buffers` gives the clients' pixels, copied before this returns.
    ///
    /// Only what changed since the image was last drawn is drawn again, by the lists' numbers: a
    /// list refused, or never given, is made up for by the next. A list of another view, or an
    /// older one than the image holds, draws it whole.
    ///
    /// [`RenderError::Busy`] when no image is free, or when the view blends in another format than
    /// the frames still being drawn: asked again once one is done, it is drawn.
    pub fn draw(
        &mut self,
        list: &RenderList,
        canvas: &mut Canvas,
        buffers: &mut dyn ClientBuffers,
    ) -> Result<Frame, RenderError> {
        if !Arc::ptr_eq(&self.gpu, &canvas.gpu) {
            return Err(RenderError::Foreign);
        }
        if list.size() != canvas.size {
            return Err(RenderError::WrongSize {
                list: list.size(),
                canvas: canvas.size,
            });
        }
        check_steps(list.steps())?;
        check_target(list.target())?;
        let view = Some((list.scene(), list.view()));
        if canvas.view != view {
            canvas.invalidate();
            canvas.view = view;
        }
        let done = self.gpu.done()?;
        let (at, _) = canvas
            .images
            .iter()
            .enumerate()
            .filter(|(_, image)| image.used <= done)
            .min_by_key(|(_, image)| image.used)
            .ok_or(RenderError::Busy)?;
        let drawn = self.draw_into(list, canvas, at, done, buffers);
        // What was being drawn into holds part of a frame, or lacks a client's pixels.
        if !matches!(drawn, Ok(Frame { missing: 0, .. })) {
            canvas.invalidate();
        }
        drawn
    }

    fn draw_into(
        &mut self,
        list: &RenderList,
        canvas: &mut Canvas,
        at: usize,
        done: u64,
        buffers: &mut dyn ClientBuffers,
    ) -> Result<Frame, RenderError> {
        let Renderer {
            gpu,
            held,
            plan,
            barriers,
            submitted,
        } = self;
        let Held {
            pipelines,
            textures,
        } = held.as_mut().ok_or(RenderError::DeviceLost)?;
        let blend_format = list.target().format();
        let output_set = pipelines.set(canvas.format)?;
        let blend_set = pipelines.set(blend_format)?;
        let stepped = *list.steps() != FinalSteps::NONE || blend_format != canvas.format;
        // 0, drawn whole, for an image of no known list, or of one that is not older.
        let age = |drawn: Option<u64>| {
            drawn
                .and_then(|drawn| list.number().checked_sub(drawn))
                .map_or(0, |age| usize::try_from(age).unwrap_or(usize::MAX))
        };
        let wanted = stepped.then_some(blend_format);
        let held = canvas.blended.as_ref().map(|blended| blended.format);
        if held.is_some() && held != wanted {
            // Only when a view's steps or target change. The frames that read it end first; without
            // steps it can wait for a later frame to let it go.
            if canvas.last_used() <= done {
                canvas.blended = None;
            } else if stepped {
                return Err(RenderError::Busy);
            }
        }
        if stepped && canvas.blended.is_none() {
            canvas.blended = Some(Blended::new(gpu, pipelines, canvas.size, blend_format)?);
        }
        let (size, canvas_format) = (canvas.size, canvas.format);
        let Canvas {
            images, blended, ..
        } = canvas;
        let image = images.get_mut(at).ok_or(RenderError::Busy)?;
        let blended = blended.as_mut().filter(|_| stepped);

        // What to draw, and the clients' pixels it needs.
        let output_damage = list.damage(age(image.drawn));
        let blend_damage = match &blended {
            Some(blended) => list.damage(age(blended.drawn)),
            None => output_damage,
        };
        plan.make(list, blend_damage);
        let last_rects = plan.push_region(list, output_damage);
        textures.begin(done);
        for draw in &plan.draws {
            if let Some(entry) = list.entries().get(draw.entry) {
                textures.want(list, entry, pipelines, buffers);
            }
        }
        let submission = *submitted + 1;
        let copied = textures.lay_out();
        // Without a buffer for them, the textures hold nothing, and their entries are missing.
        let staging = image.staging.of_size(gpu, copied).unwrap_or_default();
        let staging = staging.map(|staging| {
            textures.fill(Some(staging.bytes_mut()), buffers);
            staging.handle
        });
        if staging.is_none() {
            textures.fill(None, buffers);
        }

        let mut record = || -> Result<usize, RenderError> {
            let bytes = plan.rects.len() * size_of_val(&[0u16; 4]);
            let rects = image.rects.of_size(gpu, bytes)?.map(|buffer| {
                write_rects(buffer, &plan.rects);
                buffer.handle
            });
            let recorder = Recorder {
                gpu,
                commands: image.commands.begin()?,
                times: image.commands.times,
                layout: pipelines.layout,
                rects: rects.unwrap_or_default(),
                size,
            };
            recorder.start();
            if let Some(staging) = staging {
                textures.record(recorder.commands, staging, submission, barriers);
            }
            textures.take_in_place(recorder.commands, submission, barriers);
            recorder.time(1);
            let missing = match &blended {
                Some(blended) => {
                    let into = &blended.image;
                    recorder.begin(into.handle, into.view, Before::Read(blended.drawn));
                    let missing = recorder.entries(list, plan, blend_set, textures, submission);
                    recorder.end();
                    recorder.to_read(into.handle, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                    let into = &image.image;
                    recorder.begin(into.handle, into.view, Before::Copied(image.drawn));
                    let steps = step_constants(list.steps(), canvas_format, size);
                    recorder.draw(
                        output_set.last,
                        Some(blended.set),
                        &steps,
                        last_rects.clone(),
                    );
                    recorder.end();
                    missing
                }
                None => {
                    let into = &image.image;
                    recorder.begin(into.handle, into.view, Before::Copied(image.drawn));
                    let missing = recorder.entries(list, plan, blend_set, textures, submission);
                    recorder.end();
                    missing
                }
            };
            textures.give_back(recorder.commands, barriers);
            recorder.to_read(image.image.handle, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
            recorder.time(2);
            image.commands.submit(submission)?;
            Ok(missing)
        };
        let missing = record().inspect_err(|_| textures.abandon())?;
        *submitted = submission;
        image.used = submission;
        image.drawn = Some(list.number());
        if let Some(blended) = blended {
            blended.drawn = Some(list.number());
        }
        Ok(Frame {
            id: list.frame(),
            image: at,
            locked: list.locked(),
            missing,
            imported: textures.imported(),
            submission,
        })
    }

    /// Whether the GPU is done with `frame`, one of this renderer's: its list may go back to its
    /// scene, its image shows it whole.
    pub fn is_done(&self, frame: &Frame) -> Result<bool, RenderError> {
        Ok(self.gpu.done()? >= frame.submission)
    }

    /// Waits until the GPU is done with `frame`, one of this renderer's, `timeout` at most.
    pub fn wait(&self, frame: &Frame, timeout: Duration) -> Result<(), RenderError> {
        self.gpu.wait(frame.submission, timeout)
    }

    /// How long the GPU took for `frame`, drawn into `canvas`; none before it is done, once its
    /// image was used again, or on a device that tells no time.
    pub fn gpu_times(
        &self,
        canvas: &Canvas,
        frame: &Frame,
    ) -> Result<Option<GpuTimes>, RenderError> {
        if !Arc::ptr_eq(&self.gpu, &canvas.gpu) {
            return Err(RenderError::Foreign);
        }
        let Some((period, mask)) = self.gpu.clock else {
            return Ok(None);
        };
        let image = match canvas.images.get(frame.image) {
            Some(image) if image.used == frame.submission && self.is_done(frame)? => image,
            _ => return Ok(None),
        };
        let mut ticks = [0u64; TIMES as usize];
        // SAFETY: the pool is this canvas's, on this device, of `TIMES` times, all written by the
        // frame, which is done; each is read as one 64-bit number.
        unsafe {
            self.gpu.device.get_query_pool_results(
                image.commands.times,
                0,
                &mut ticks,
                vk::QueryResultFlags::TYPE_64,
            )
        }
        .map_err(RenderError::at("read a frame's times"))?;
        let [start, copied, drawn] = ticks;
        let between = |from: u64, to: u64| {
            let ticks = to.wrapping_sub(from) & mask;
            Duration::from_nanos((ticks as f64 * period) as u64)
        };
        Ok(Some(GpuTimes {
            copies: between(start, copied),
            drawing: between(copied, drawn),
        }))
    }

    /// Reads back the pixels `part` of `frame`, drawn into `canvas`: row after row from the top, 4
    /// bytes a pixel, red first in 8 bits, and in 10 a 32-bit number with red lowest. Waits for the
    /// frame, then for the copy.
    pub fn read(
        &mut self,
        canvas: &mut Canvas,
        frame: &Frame,
        part: PixelRect,
    ) -> Result<Vec<u8>, RenderError> {
        if !Arc::ptr_eq(&self.gpu, &canvas.gpu) {
            return Err(RenderError::Foreign);
        }
        let (width, height) = canvas.size;
        let whole = PixelRect {
            x: 0,
            y: 0,
            width,
            height,
        };
        if intersection(part, whole) != Some(part) {
            return Err(RenderError::BadSize {
                width: part.width,
                height: part.height,
                longest: width.max(height),
            });
        }
        let image = canvas
            .images
            .get_mut(frame.image)
            .filter(|image| image.used == frame.submission)
            .ok_or(RenderError::Redrawn)?;
        self.gpu.wait(frame.submission, LAST_WAIT)?;
        let bytes = part.width as usize * part.height as usize * PIXEL;
        let usage = vk::BufferUsageFlags::TRANSFER_DST;
        let buffer = HostBuffer::new(&self.gpu, bytes, usage, true)?;
        let commands = Commands::new(&self.gpu)?;
        let recording = commands.begin()?;
        let region = [vk::BufferImageCopy::default()
            .image_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            // Within the image's sides, far below 31 bits.
            .image_offset(vk::Offset3D {
                x: part.x as i32,
                y: part.y as i32,
                z: 0,
            })
            .image_extent(vk::Extent3D {
                width: part.width,
                height: part.height,
                depth: 1,
            })];
        let to_host = [vk::BufferMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::COPY)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ)
            .buffer(buffer.handle)
            .size(vk::WHOLE_SIZE)];
        let to_host = vk::DependencyInfo::default().buffer_memory_barriers(&to_host);
        // SAFETY: the commands are being recorded; the image, left laid out to be copied from by its
        // frame, holds `part`, and the buffer its bytes; both live until the wait below is over, or
        // are left allocated.
        unsafe {
            self.gpu.device.cmd_copy_image_to_buffer(
                recording,
                image.image.handle,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                buffer.handle,
                &region,
            );
            self.gpu.device.cmd_pipeline_barrier2(recording, &to_host);
        }
        let submission = self.submitted + 1;
        commands.submit(submission)?;
        self.submitted = submission;
        if let Err(error) = self.gpu.wait(submission, LAST_WAIT) {
            if error != RenderError::DeviceLost {
                // The GPU hangs with them: left allocated, never freed under it, and the canvas
                // waits for it before it goes.
                image.used = submission;
                std::mem::forget((buffer, commands));
            }
            return Err(error);
        }
        Ok(buffer.bytes().to_vec())
    }

    /// Lets the texture of `buffer` go: at once if the GPU is done with it, else at a later call of
    /// this or of [`draw`](Renderer::draw). Drawn again, it is made again.
    ///
    /// Its caller lets a copy go once nothing names it any more and the scene released its last
    /// use: a client that destroys a buffer does not change what a surface shows. It lets a dmabuf
    /// go as soon as nothing shows it, before the next frame: a driver may have a frame wait for
    /// what clients draw in every dmabuf imported, those it does not read included (ADR-0210).
    pub fn forget(&mut self, buffer: BufferId) {
        if let Some(held) = &mut self.held {
            held.textures.forget(buffer);
            held.textures.collect();
        }
    }

    /// The memory it holds on its device.
    pub fn memory(&self) -> GpuMemory {
        GpuMemory {
            textures: self.gpu.counted(Use::Texture),
            imported: self.gpu.counted(Use::Imported),
            targets: self.gpu.counted(Use::Target),
            transfers: self.gpu.counted(Use::Transfer),
        }
    }

    /// The bytes of the copies of `owner`'s buffers.
    pub fn memory_of(&self, owner: Owner) -> u64 {
        self.held
            .as_ref()
            .map_or(0, |held| held.textures.bytes_of(owner))
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        if !self.gpu.finished_with(self.submitted) {
            // The GPU hangs with them: left allocated, never freed under it.
            std::mem::forget(self.held.take());
        }
    }
}

/// Refuses the final steps Stage 5 brings.
fn check_steps(steps: &FinalSteps) -> Result<(), RenderError> {
    if steps.display_profile.is_some() {
        return Err(RenderError::Unsupported("display profiles"));
    }
    // Yuna blends in gamma 2.2, which is then the output's encoding too.
    match steps.encoding {
        None | Some(TransferFunction::Gamma22) => Ok(()),
        Some(_) => Err(RenderError::Unsupported("an encoding but gamma 2.2")),
    }
}

/// Refuses to blend otherwise than an SDR view does, in gamma 2.2 with sRGB's primaries and white:
/// every colour is taken as it is encoded, and would show wrong in another target.
fn check_target(target: BlendTarget) -> Result<(), RenderError> {
    let sdr = BlendTarget::sdr(target.format());
    let same = (target.primaries(), target.curve(), target.white())
        == (sdr.primaries(), sdr.curve(), sdr.white());
    same.then_some(()).ok_or(RenderError::Unsupported(
        "blending in other colours than sRGB's in gamma 2.2",
    ))
}

/// The constants of `shaders/final.frag` for `steps`, into an output of `format` and `size`.
fn step_constants(steps: &FinalSteps, format: BlendFormat, size: (u32, u32)) -> Constants {
    let highest = match format {
        BlendFormat::Unorm8 => 255.0,
        BlendFormat::Unorm10 | BlendFormat::Float16 => 1_023.0,
    };
    let [red, green, blue] = steps.night_light.map_or([1.0; 3], |gains| gains.get());
    let dimming = steps.dimming.map_or(1.0, |gain| gain.get());
    let [x, y] = to_clip(size);
    // `filtered` is an integer, 0 or 1: a float of the same bits.
    let filtered = f32::from_bits(u32::from(steps.filter.is_some()));
    let mut values = vec![x, y, highest, filtered, red, green, blue, dimming];
    let filter = steps.filter.unwrap_or(AffineFilter::IDENTITY);
    values.extend(filter.rows().iter().flatten());
    constants(&values)
}

fn write_rects(buffer: &mut HostBuffer, rects: &[[u16; 4]]) {
    let into = buffer.bytes_mut().as_chunks_mut::<2>().0;
    for (two, side) in into.iter_mut().zip(rects.as_flattened()) {
        *two = side.to_ne_bytes();
    }
}

/// What an image was used for before it is drawn into again, and the list it holds, if known: its
/// pixels are then kept.
enum Before {
    /// Read by the last pass's shader.
    Read(Option<u64>),
    /// Copied from, by a capture.
    Copied(Option<u64>),
}

/// Records one frame's commands.
struct Recorder<'a> {
    gpu: &'a Gpu,
    commands: vk::CommandBuffer,
    times: vk::QueryPool,
    layout: vk::PipelineLayout,
    rects: vk::Buffer,
    size: (u32, u32),
}

/// What each of `Recorder`'s calls relies on: its commands are being recorded, on its device, and
/// everything they name lives until their submission is done, which its owner waits for before it
/// lets it go. What a call points at lives for the call.
impl Recorder<'_> {
    fn start(&self) {
        // SAFETY: as `Recorder` says; the pool holds `TIMES` times, read before the frame began.
        unsafe {
            self.gpu
                .device
                .cmd_reset_query_pool(self.commands, self.times, 0, TIMES);
        }
        self.time(0);
    }

    /// Notes when all that was recorded so far is done.
    fn time(&self, index: u32) {
        if self.gpu.clock.is_none() {
            return;
        }
        // SAFETY: as `Recorder` says; the queue tells the time, and `index` is one of `TIMES`,
        // written once a frame.
        unsafe {
            self.gpu.device.cmd_write_timestamp2(
                self.commands,
                vk::PipelineStageFlags2::ALL_COMMANDS,
                self.times,
                index,
            );
        }
    }

    fn barrier(&self, barrier: vk::ImageMemoryBarrier2<'_>) {
        let barriers = [barrier.subresource_range(WHOLE_IMAGE)];
        let info = vk::DependencyInfo::default().image_memory_barriers(&barriers);
        // SAFETY: as `Recorder` says.
        unsafe { self.gpu.device.cmd_pipeline_barrier2(self.commands, &info) };
    }

    /// Starts drawing into `image`, seen through `view`, over what it holds if that is known.
    fn begin(&self, image: vk::Image, view: vk::ImageView, before: Before) {
        let (stage, layout, drawn) = match before {
            Before::Read(drawn) => (
                vk::PipelineStageFlags2::FRAGMENT_SHADER,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                drawn,
            ),
            Before::Copied(drawn) => (
                vk::PipelineStageFlags2::COPY,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                drawn,
            ),
        };
        let (layout, load) = match drawn {
            Some(_) => (layout, vk::AttachmentLoadOp::LOAD),
            // Every pixel is drawn: nothing to keep.
            None => (vk::ImageLayout::UNDEFINED, vk::AttachmentLoadOp::DONT_CARE),
        };
        self.barrier(
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(stage | vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(
                    vk::AccessFlags2::COLOR_ATTACHMENT_READ
                        | vk::AccessFlags2::COLOR_ATTACHMENT_WRITE,
                )
                .old_layout(layout)
                .new_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .image(image),
        );
        let targets = [vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(load)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let (width, height) = self.size;
        let area = vk::Rect2D::default().extent(vk::Extent2D { width, height });
        let info = vk::RenderingInfo::default()
            .render_area(area)
            .layer_count(1)
            .color_attachments(&targets);
        let viewport = [vk::Viewport::default()
            .width(width as f32)
            .height(height as f32)
            .max_depth(1.0)];
        let device = &self.gpu.device;
        // SAFETY: as `Recorder` says; the canvas is within the device's sides, the image just laid
        // out to be drawn into.
        unsafe {
            device.cmd_begin_rendering(self.commands, &info);
            device.cmd_set_viewport(self.commands, 0, &viewport);
            device.cmd_set_scissor(self.commands, 0, &[area]);
            // A frame of no rectangle draws nothing, and has no buffer of them.
            if self.rects != vk::Buffer::null() {
                device.cmd_bind_vertex_buffers(self.commands, 0, &[self.rects], &[0]);
            }
        }
    }

    fn end(&self) {
        // SAFETY: as `Recorder` says; `begin` began the rendering this ends.
        unsafe { self.gpu.device.cmd_end_rendering(self.commands) };
    }

    /// Has what reads `image` next, laid out as `layout`, wait for what was drawn into it.
    fn to_read(&self, image: vk::Image, layout: vk::ImageLayout) {
        let (stage, access) = if layout == vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL {
            (
                vk::PipelineStageFlags2::FRAGMENT_SHADER,
                vk::AccessFlags2::SHADER_SAMPLED_READ,
            )
        } else {
            (
                vk::PipelineStageFlags2::COPY,
                vk::AccessFlags2::TRANSFER_READ,
            )
        };
        self.barrier(
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COLOR_ATTACHMENT_OUTPUT)
                .src_access_mask(vk::AccessFlags2::COLOR_ATTACHMENT_WRITE)
                .dst_stage_mask(stage)
                .dst_access_mask(access)
                .old_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                .new_layout(layout)
                .image(image),
        );
    }

    /// Draws `plan`'s entries of `list`, back to front over black, and gives how many lacked their
    /// buffer.
    fn entries(
        &self,
        list: &RenderList,
        plan: &Plan,
        set: &Set,
        textures: &mut Textures,
        submission: u64,
    ) -> usize {
        let [x, y] = to_clip(self.size);
        let black = constants(&[x, y]);
        let replace = set.entry(Contents::Fill, Join::Replace);
        self.draw(replace, None, &black, plan.black.clone());
        let mut missing = 0;
        for draw in plan.draws.iter().rev() {
            let Some(entry) = list.entries().get(draw.entry) else {
                continue;
            };
            let texture = match entry.content {
                Content::Fill(_) => Some(None),
                Content::Buffer { buffer, .. } => textures.use_set(buffer, submission).map(Some),
            };
            match (shown(entry, self.size), texture) {
                (Some((contents, constants)), Some(texture)) => {
                    let pipeline = set.entry(contents, draw.join);
                    self.draw(pipeline, texture, &constants, draw.rects.clone());
                }
                // The scene counts on what lies behind its opaque pieces not to show.
                _ => {
                    missing += 1;
                    if draw.join == Join::Replace {
                        self.draw(replace, None, &black, draw.rects.clone());
                    }
                }
            }
        }
        missing
    }

    /// Draws `rects` through `pipeline`.
    fn draw(
        &self,
        pipeline: vk::Pipeline,
        texture: Option<vk::DescriptorSet>,
        constants: &Constants,
        rects: std::ops::Range<u32>,
    ) {
        if rects.is_empty() {
            return;
        }
        let device = &self.gpu.device;
        let graphics = vk::PipelineBindPoint::GRAPHICS;
        // SAFETY: as `Recorder` says; the pipeline is compiled for the target's format and for this
        // layout, whose set and constants are bound before it draws; the rectangles are in the
        // buffer bound.
        unsafe {
            device.cmd_bind_pipeline(self.commands, graphics, pipeline);
            if let Some(texture) = texture {
                device.cmd_bind_descriptor_sets(
                    self.commands,
                    graphics,
                    self.layout,
                    0,
                    &[texture],
                    &[],
                );
            }
            device.cmd_push_constants(self.commands, self.layout, STAGES, 0, constants);
            device.cmd_draw(self.commands, 4, rects.end - rects.start, 0, rects.start);
        }
    }
}
