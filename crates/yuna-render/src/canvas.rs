//! What one view is drawn into: its images, each with what a frame needs of its own, and the
//! intermediate image its final steps read.

#![expect(unsafe_code, reason = "every call of Vulkan's is unsafe")]

use std::fmt;
use std::sync::Arc;

use ash::vk;
use yuna_colour::steps::BlendFormat;
use yuna_scene::{JOINED_DEPTH, SceneId, ViewId};
use yuna_types::DeviceId;

use crate::error::RenderError;
use crate::gpu::{Gpu, HostBuffer, Image, Use};
use crate::pipelines::{Pipelines, picture_format, target_format};
use crate::plan::{PictureSizes, larger};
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
    pub(crate) pictures: Pictures,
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
        let image = target(
            gpu,
            size,
            target_format(format),
            vk::ImageUsageFlags::SAMPLED,
        )?;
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

/// The images groups are drawn apart into before each is joined as one picture (ADR-0217): one for
/// each depth of such groups within one another, drawn into by each of a frame's in turn, and by the
/// frames in turn.
#[derive(Default)]
pub(crate) struct Pictures {
    /// By depth.
    images: [Option<PictureImage>; JOINED_DEPTH],
    /// Those let go, each with the last submission that may read it.
    retired: Vec<(u64, PictureImage)>,
}

pub(crate) struct PictureImage {
    pub(crate) image: Image,
    size: (u32, u32),
    format: BlendFormat,
    /// The set its pixels are read through, and the pool it is of.
    pub(crate) set: vk::DescriptorSet,
    _sets: Sets,
}

/// What a picture image's sides are rounded up to, in pixels, so that a window growing does not make
/// it anew each frame.
const PICTURE_GRAIN: u32 = 256;

/// How many times larger than its groups need, in pixels, an image may be before it is let go: so far
/// that groups that come and go do not have it made anew each time.
const PICTURE_EXCESS: u64 = 4;

/// The size of the image to hold for `wanted` in a view of `view` pixels, where one of `held` is; none
/// to hold none. An image is made for what is drawn, kept for what is listed: groups wholly hidden
/// get none. One that must grow keeps no more of its sides than what is listed needs, or a wide
/// group then a high one would leave an image as wide as the first and as high as the second.
fn picture_size(
    held: Option<(u32, u32)>,
    wanted: &PictureSizes,
    view: (u32, u32),
) -> Option<(u32, u32)> {
    let area = |(width, height): (u32, u32)| u64::from(width) * u64::from(height);
    // No group shows more than the view.
    let side = |side: u32, view: u32| side.next_multiple_of(PICTURE_GRAIN).min(view);
    let rounded = |(width, height)| (side(width, view.0), side(height, view.1));
    let most = PICTURE_EXCESS * area(rounded(wanted.listed));
    // 0 for no group listed: nothing is kept.
    let kept = held.filter(|&held| area(held) <= most).unwrap_or_default();
    let (listed, drawn) = (rounded(wanted.listed), rounded(wanted.drawn));
    let size = if larger(kept, drawn) == kept {
        kept
    } else {
        larger((kept.0.min(listed.0), kept.1.min(listed.1)), drawn)
    };
    (area(size) > 0).then_some(size)
}

impl Pictures {
    /// Readies the images for a frame that needs `wanted`, by depth, for a view of `view` pixels
    /// blended in `format`: makes those missing or too small, and lets go those no group needs any
    /// more, or not nearly as large, once the GPU is `done` with `last`, the last submission.
    ///
    /// [`RenderError::OutOfMemory`] when one cannot be made: the frame does without them all.
    pub(crate) fn ready(
        &mut self,
        gpu: &Arc<Gpu>,
        pipelines: &Pipelines,
        wanted: &[PictureSizes; JOINED_DEPTH],
        (view, format): ((u32, u32), BlendFormat),
        (done, last): (u64, u64),
    ) -> Result<(), RenderError> {
        let mut sizes = [None; JOINED_DEPTH];
        for ((image, wanted), size) in self.images.iter_mut().zip(wanted).zip(&mut sizes) {
            let held = image.as_ref().map(|held| held.size);
            let suited = image.as_ref().is_some_and(|held| held.format == format);
            *size = picture_size(held.filter(|_| suited), wanted, view);
            if held.is_some() && (!suited || *size != held) {
                self.retired.extend(image.take().map(|held| (last, held)));
            }
        }
        // Before any is made: the old and the new may not fit together.
        self.retired.retain(|(used, _)| *used > done);
        for (image, size) in self.images.iter_mut().zip(sizes) {
            if let (None, Some(size)) = (&image, size) {
                *image = Some(PictureImage::new(gpu, pipelines, size, format)?);
            }
        }
        Ok(())
    }

    /// The image of `depth`, if a frame needed it.
    pub(crate) fn image(&self, depth: usize) -> Option<&PictureImage> {
        self.images.get(depth)?.as_ref()
    }
}

impl PictureImage {
    fn new(
        gpu: &Arc<Gpu>,
        pipelines: &Pipelines,
        size: (u32, u32),
        format: BlendFormat,
    ) -> Result<PictureImage, RenderError> {
        let image = target(
            gpu,
            size,
            picture_format(format),
            vk::ImageUsageFlags::SAMPLED,
        )?;
        let mut sets = Sets::new(gpu, 1);
        Ok(PictureImage {
            set: sets.take(pipelines, &image)?,
            image,
            size,
            format,
            _sets: sets,
        })
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        self.size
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
                    image: target(
                        gpu,
                        size,
                        target_format(format),
                        vk::ImageUsageFlags::TRANSFER_SRC,
                    )?,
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
            pictures: Pictures::default(),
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
    format: Option<vk::Format>,
    also: vk::ImageUsageFlags,
) -> Result<Image, RenderError> {
    let format = format.ok_or(RenderError::Unsupported("16-bit floats"))?;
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
            std::mem::forget(std::mem::take(&mut self.pictures));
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

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: (u32, u32) = (3_840, 2_160);

    /// The image to hold after `held` for groups that need `listed`, of which `drawn` are drawn.
    fn size(held: Option<(u32, u32)>, listed: (u32, u32), drawn: (u32, u32)) -> Option<(u32, u32)> {
        picture_size(held, &PictureSizes { listed, drawn }, VIEW)
    }

    #[test]
    fn a_pictures_image_is_made_for_what_is_drawn_alone() {
        assert_eq!(size(None, (0, 0), (0, 0)), None);
        assert_eq!(size(None, VIEW, (0, 0)), None, "a group wholly hidden");
        assert_eq!(size(None, VIEW, (300, 20)), Some((512, 256)));
        assert_eq!(size(None, VIEW, VIEW), Some(VIEW), "never past the view");
    }

    #[test]
    fn a_pictures_image_is_kept_while_groups_near_its_size_are_listed() {
        let held = Some((1_024, 1_024));
        // Hidden, or outside the damage.
        assert_eq!(size(held, (900, 900), (0, 0)), held);
        assert_eq!(size(held, (512, 512), (512, 512)), held);
        assert_eq!(size(held, (512, 500), (0, 0)), held);
        assert_eq!(size(held, (300, 200), (300, 200)), Some((512, 256)));
        assert_eq!(size(held, (300, 200), (0, 0)), None);
        assert_eq!(size(held, (0, 0), (0, 0)), None);
    }

    /// Of two groups drawn in turn, one wide and one high: made once more, then for both.
    #[test]
    fn a_pictures_image_grows_to_hold_each_group_drawn_in_turn() {
        let both = (2_000, 2_000);
        let wide = size(None, both, (2_000, 100));
        assert_eq!(wide, Some((2_048, 256)));
        let grown = size(wide, both, (100, 2_000));
        assert_eq!(grown, Some((2_048, 2_048)));
        assert_eq!(size(grown, both, (2_000, 100)), grown);
    }

    /// One gone when the other comes: the image of the second is none of the first's.
    #[test]
    fn a_pictures_image_keeps_nothing_of_a_group_no_longer_listed() {
        let wide = size(None, (2_000, 100), (2_000, 100));
        assert_eq!(size(wide, (100, 2_000), (100, 2_000)), Some((256, 2_048)));
    }
}
