//! What one view is drawn into: its images, each with what a frame needs of its own, and the
//! intermediate image its final steps read.

#![expect(unsafe_code, reason = "every call of Vulkan's is unsafe")]

use std::fmt;
use std::sync::Arc;

use ash::vk;
use yuna_colour::steps::BlendFormat;
use yuna_scene::{SceneId, ViewId};
use yuna_types::DeviceId;

use crate::error::RenderError;
use crate::gpu::{Gpu, HostBuffer, Image, Use};
use crate::pipelines::{Pipelines, target_format};
use crate::textures::Sets;

/// The most images of a canvas: two frames in flight, one shown and one to spare.
pub const CANVAS_IMAGES: usize = 4;

/// The frames in a row that leave three quarters of a buffer unused before it is made smaller: one
/// large upload must not hold its memory for ever, nor two sizes in turn make it anew each frame.
const IDLE_FRAMES: u32 = 8;

/// What a frame's buffers are rounded up to, in bytes, so that one a little larger than the last
/// does not make them anew.
const GRAIN: usize = 64 * 1_024;

/// The images one view is drawn into in turn ([`Renderer::draw`](crate::Renderer::draw)). It knows
/// how many of the view's lists ago each was drawn, so that only what changed since is drawn again.
pub struct Canvas {
    pub(crate) gpu: Arc<Gpu>,
    pub(crate) size: (u32, u32),
    pub(crate) format: BlendFormat,
    pub(crate) images: Vec<CanvasImage>,
    /// Where the view is blended when its final steps need a pass of their own.
    pub(crate) blended: Option<Blended>,
    /// The view whose lists it holds.
    pub(crate) view: Option<(SceneId, ViewId)>,
}

/// One image of a canvas, and what the frame drawn into it holds until it is done.
pub(crate) struct CanvasImage {
    pub(crate) image: Image,
    /// The number of the list it holds; none when its pixels are not known.
    pub(crate) drawn: Option<u64>,
    /// The last submission that draws or reads it.
    pub(crate) used: u64,
    pub(crate) commands: Commands,
    /// The frame's rectangles.
    pub(crate) rects: FrameBuffer,
    /// The clients' pixels on their way to their textures.
    pub(crate) staging: FrameBuffer,
}

/// The intermediate image: blended into at each frame, whichever image the last pass writes.
pub(crate) struct Blended {
    pub(crate) image: Image,
    pub(crate) format: BlendFormat,
    /// The set the last pass reads it through, and the pool it is of.
    pub(crate) set: vk::DescriptorSet,
    _sets: Sets,
    pub(crate) drawn: Option<u64>,
}

impl Blended {
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        pipelines: &Pipelines,
        size: (u32, u32),
        format: BlendFormat,
    ) -> Result<Blended, RenderError> {
        let image = target(gpu, size, format, vk::ImageUsageFlags::SAMPLED)?;
        let mut sets = Sets::new(gpu, 1);
        Ok(Blended {
            set: sets.take(pipelines, &image)?,
            image,
            format,
            _sets: sets,
            drawn: None,
        })
    }
}

impl fmt::Debug for Canvas {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Canvas")
            .field("size", &self.size)
            .field("format", &self.format)
            .field("images", &self.images.len())
            .finish_non_exhaustive()
    }
}

impl Canvas {
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        size: (u32, u32),
        format: BlendFormat,
        images: usize,
    ) -> Result<Canvas, RenderError> {
        let images = (0..images.clamp(1, CANVAS_IMAGES))
            .map(|_| {
                Ok(CanvasImage {
                    image: target(gpu, size, format, vk::ImageUsageFlags::TRANSFER_SRC)?,
                    drawn: None,
                    used: 0,
                    commands: Commands::new(gpu)?,
                    rects: FrameBuffer::new(vk::BufferUsageFlags::VERTEX_BUFFER),
                    staging: FrameBuffer::new(vk::BufferUsageFlags::TRANSFER_SRC),
                })
            })
            .collect::<Result<_, RenderError>>()?;
        Ok(Canvas {
            gpu: Arc::clone(gpu),
            size,
            format,
            images,
            blended: None,
            view: None,
        })
    }

    /// Its size, as width and height.
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The device its images are on: the one renderer that draws into it draws there.
    pub fn device(&self) -> DeviceId {
        self.gpu.id
    }

    /// Its images' format.
    pub fn format(&self) -> BlendFormat {
        self.format
    }

    /// Forgets what its images hold: the next frame of each is drawn whole.
    pub fn invalidate(&mut self) {
        for image in &mut self.images {
            image.drawn = None;
        }
        if let Some(blended) = &mut self.blended {
            blended.drawn = None;
        }
    }
}

/// An image to blend into.
fn target(
    gpu: &Arc<Gpu>,
    size: (u32, u32),
    format: BlendFormat,
    also: vk::ImageUsageFlags,
) -> Result<Image, RenderError> {
    let format = target_format(format).ok_or(RenderError::Unsupported("16-bit floats"))?;
    let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | also;
    let wanted = vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND
        | vk::FormatFeatureFlags::SAMPLED_IMAGE
        | vk::FormatFeatureFlags::TRANSFER_SRC;
    if !gpu.supports(format, wanted) {
        return Err(RenderError::Lacking("blending in the format asked for"));
    }
    Image::new(gpu, size, (format, true), usage, Use::Target)
}

impl Canvas {
    /// The last submission that uses anything of it.
    pub(crate) fn last_used(&self) -> u64 {
        self.images
            .iter()
            .map(|image| image.used)
            .max()
            .unwrap_or(0)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        if !self.gpu.finished_with(self.last_used()) {
            // The GPU hangs with them: left allocated, never freed under it.
            std::mem::forget(std::mem::take(&mut self.images));
            std::mem::forget(self.blended.take());
        }
    }
}

/// A frame's command buffer, and the three times the GPU notes in it.
pub(crate) struct Commands {
    gpu: Arc<Gpu>,
    pool: vk::CommandPool,
    pub(crate) buffer: vk::CommandBuffer,
    pub(crate) times: vk::QueryPool,
}

/// The times a frame notes: its start, its copies done, its drawing done.
pub(crate) const TIMES: u32 = 3;

impl Commands {
    pub(crate) fn new(gpu: &Arc<Gpu>) -> Result<Commands, RenderError> {
        let mut commands = Commands {
            gpu: Arc::clone(gpu),
            pool: vk::CommandPool::null(),
            buffer: vk::CommandBuffer::null(),
            times: vk::QueryPool::null(),
        };
        let device = &gpu.device;
        let info = vk::CommandPoolCreateInfo::default()
            .flags(vk::CommandPoolCreateFlags::TRANSIENT)
            .queue_family_index(gpu.queue_family);
        // SAFETY: the device is alive, the infos live for their calls; each thing made goes into
        // `commands` at once, which destroys it.
        commands.pool = unsafe { device.create_command_pool(&info, None) }
            .map_err(RenderError::at("make a pool of commands"))?;
        let info = vk::CommandBufferAllocateInfo::default()
            .command_pool(commands.pool)
            .command_buffer_count(1);
        // SAFETY: as above.
        let buffers = unsafe { device.allocate_command_buffers(&info) }
            .map_err(RenderError::at("make a command buffer"))?;
        commands.buffer = buffers.first().copied().unwrap_or_default();
        let info = vk::QueryPoolCreateInfo::default()
            .query_type(vk::QueryType::TIMESTAMP)
            .query_count(TIMES);
        // SAFETY: as above.
        commands.times = unsafe { device.create_query_pool(&info, None) }
            .map_err(RenderError::at("make a pool of times"))?;
        Ok(commands)
    }

    /// Starts recording: the last submission of these commands is done.
    pub(crate) fn begin(&self) -> Result<vk::CommandBuffer, RenderError> {
        let device = &self.gpu.device;
        let info = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: by the caller's word the GPU is done with the pool's one buffer, which the reset
        // empties; `info` lives for the call.
        unsafe {
            device
                .reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())
                .and_then(|()| device.begin_command_buffer(self.buffer, &info))
        }
        .map_err(RenderError::at("start recording"))?;
        Ok(self.buffer)
    }

    /// Ends the recording and submits it as the timeline's `number`.
    pub(crate) fn submit(&self, number: u64) -> Result<(), RenderError> {
        let device = &self.gpu.device;
        let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(self.buffer)];
        let signals = [vk::SemaphoreSubmitInfo::default()
            .semaphore(self.gpu.timeline)
            .value(number)
            .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)];
        let info = [vk::SubmitInfo2::default()
            .command_buffer_infos(&buffers)
            .signal_semaphore_infos(&signals)];
        // SAFETY: the buffer is being recorded, and is submitted once; the queue is used by the one
        // renderer of the device, borrowed `&mut` whenever it submits; numbers only grow, each
        // given to one submission.
        unsafe {
            device
                .end_command_buffer(self.buffer)
                .and_then(|()| device.queue_submit2(self.gpu.queue, &info, vk::Fence::null()))
        }
        .map_err(RenderError::at("submit a frame"))
    }
}

impl Drop for Commands {
    fn drop(&mut self) {
        // SAFETY: the owner drops them once the GPU is done with them; the pool frees its buffer,
        // and a handle never made is null, which Vulkan ignores.
        unsafe {
            self.gpu.device.destroy_query_pool(self.times, None);
            self.gpu.device.destroy_command_pool(self.pool, None);
        }
    }
}

/// A buffer a frame fills, kept for the next while its size suits.
pub(crate) struct FrameBuffer {
    usage: vk::BufferUsageFlags,
    buffer: Option<HostBuffer>,
    /// The frames in a row that used less than a quarter of it.
    idle: u32,
}

impl FrameBuffer {
    fn new(usage: vk::BufferUsageFlags) -> FrameBuffer {
        FrameBuffer {
            usage,
            buffer: None,
            idle: 0,
        }
    }

    /// A buffer of `size` bytes at least, the last one if it suits; none for no byte. The GPU is
    /// done with the last one.
    pub(crate) fn of_size(
        &mut self,
        gpu: &Arc<Gpu>,
        size: usize,
    ) -> Result<Option<&mut HostBuffer>, RenderError> {
        let held = self.buffer.as_ref().map_or(0, |buffer| buffer.size);
        // Never smaller than a grain: a small frame does not make its buffer anew.
        let least = size.max(1).next_multiple_of(GRAIN);
        self.idle = if least < held / 4 { self.idle + 1 } else { 0 };
        if size > held || self.idle > IDLE_FRAMES {
            self.idle = 0;
            // Freed first: the two together may not fit.
            self.buffer = None;
            if size > 0 {
                let size = size.next_multiple_of(GRAIN);
                self.buffer = Some(HostBuffer::new(gpu, size, self.usage, false)?);
            }
        }
        Ok(self.buffer.as_mut().filter(|_| size > 0))
    }
}
