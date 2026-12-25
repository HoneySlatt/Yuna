//! The clients' buffers as textures, one a buffer: a copy, brought up to date from the client's
//! memory when an entry that shows it is drawn, by the part that changed alone; or a dmabuf, read
//! where it lies, nothing copied (`dmabuf.rs`).

#![expect(unsafe_code, reason = "every call of Vulkan's is unsafe")]

use std::sync::Arc;

use ash::vk;
use drm_fourcc::DrmFourcc;
use rustc_hash::FxHashMap;
use yuna_scene::{Content, Entry, Owner, RenderList, Upload};
use yuna_types::{BufferId, BufferRect};

use crate::dmabuf::Dmabuf;
use crate::error::RenderError;
use crate::gpu::{Gpu, Image, Use};
use crate::pipelines::Pipelines;

/// The bytes of a pixel, in every format a client's buffer is copied in.
pub(crate) const PIXEL: usize = 4;

/// The descriptor sets a pool holds: a pool is made when the last is full.
const SETS_PER_POOL: u32 = 64;

/// What the renderer asks of a client's buffer to make its texture.
#[derive(Debug, Clone)]
pub struct BufferInfo<'a> {
    /// Where its pixels are.
    pub pixels: BufferPixels<'a>,
    /// Whose memory its texture counts as.
    pub owner: Owner,
}

/// Where a client's pixels are. Alpha is premultiplied.
#[derive(Debug, Clone)]
pub enum BufferPixels<'a> {
    /// In the client's memory, which [`ClientBuffers::copy`] copies from, in this format, 32 bits a
    /// pixel: `Argb8888`, `Xrgb8888`, `Abgr8888`, `Xbgr8888`, or one of the four of 10 bits a
    /// colour, `Argb2101010` and the like.
    Copied(DrmFourcc),
    /// In memory the device reads where it lies.
    Dmabuf(Dmabuf<'a>),
}

/// The clients' memory, which the renderer never touches itself: its caller copies from it, and
/// answers for a client that shrinks its file or writes to it meanwhile.
pub trait ClientBuffers {
    /// What `buffer` is; none when it is gone or cannot be read. Asked when its texture is made: at
    /// its first use, and at the first after it was let go ([`Renderer::forget`]).
    ///
    /// [`Renderer::forget`]: crate::Renderer::forget
    fn info(&mut self, buffer: BufferId) -> Option<BufferInfo<'_>>;

    /// Copies the pixels `rect` of `buffer` to `into`, row after row with no gap between them:
    /// `into` holds exactly their bytes, 4 a pixel. `false` when they cannot be read; `into` may
    /// then hold anything. Never asked of a dmabuf.
    fn copy(&mut self, buffer: BufferId, rect: BufferRect, into: &mut [u8]) -> bool;
}

/// Vulkan's name of `format`, and whether it has alpha; none for a format not drawn.
pub(crate) fn texture_format(format: DrmFourcc) -> Option<(vk::Format, bool)> {
    // DRM names a format from its highest bits down, Vulkan's unpacked ones from the first byte up.
    match format {
        DrmFourcc::Argb8888 => Some((vk::Format::B8G8R8A8_UNORM, true)),
        DrmFourcc::Xrgb8888 => Some((vk::Format::B8G8R8A8_UNORM, false)),
        DrmFourcc::Abgr8888 => Some((vk::Format::R8G8B8A8_UNORM, true)),
        DrmFourcc::Xbgr8888 => Some((vk::Format::R8G8B8A8_UNORM, false)),
        DrmFourcc::Argb2101010 => Some((vk::Format::A2R10G10B10_UNORM_PACK32, true)),
        DrmFourcc::Xrgb2101010 => Some((vk::Format::A2R10G10B10_UNORM_PACK32, false)),
        DrmFourcc::Abgr2101010 => Some((vk::Format::A2B10G10R10_UNORM_PACK32, true)),
        DrmFourcc::Xbgr2101010 => Some((vk::Format::A2B10G10R10_UNORM_PACK32, false)),
        DrmFourcc::Abgr16161616f => Some((vk::Format::R16G16B16A16_SFLOAT, true)),
        DrmFourcc::Xbgr16161616f => Some((vk::Format::R16G16B16A16_SFLOAT, false)),
        _ => None,
    }
}

/// A buffer's texture.
struct Texture {
    image: Image,
    set: vk::DescriptorSet,
    owner: Owner,
    pixels: Pixels,
    /// The last submission that uses it.
    used: u64,
}

/// How a texture holds its buffer's pixels.
enum Pixels {
    Copied(Copied),
    /// They are the buffer's own memory. `read` when this frame reads it: it is then in `in_place`.
    InPlace {
        read: bool,
    },
}

/// A copy of a buffer's pixels.
#[derive(Default)]
struct Copied {
    /// The generation of the content it holds; none when it holds nothing whole.
    held: Option<u64>,
    /// Whether anything was ever copied into it: its image is then laid out to be read.
    written: bool,
    /// Its copy in this frame's, if it takes one.
    copy: Option<usize>,
}

impl Texture {
    /// Its copy, unless its pixels are read in place.
    fn copied(&mut self) -> Option<&mut Copied> {
        match &mut self.pixels {
            Pixels::Copied(copied) => Some(copied),
            Pixels::InPlace { .. } => None,
        }
    }
}

/// A part of a buffer on its way to its texture.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Copy {
    buffer: BufferId,
    rect: BufferRect,
    /// Where its pixels start in the staging buffer.
    offset: usize,
}

impl Copy {
    fn bytes(&self) -> usize {
        self.rect.width as usize * self.rect.height as usize * PIXEL
    }
}

/// Every texture, and the descriptor sets that name them.
pub(crate) struct Textures {
    gpu: Arc<Gpu>,
    by_buffer: FxHashMap<BufferId, Texture>,
    /// Textures no buffer has any more, which the GPU may still read.
    retired: Vec<Texture>,
    sets: Sets,
    /// This frame's copies.
    copies: Vec<Copy>,
    /// The buffers this frame reads where they lie, each once.
    in_place: Vec<BufferId>,
}

impl Textures {
    pub(crate) fn new(gpu: &Arc<Gpu>) -> Textures {
        Textures {
            gpu: Arc::clone(gpu),
            by_buffer: FxHashMap::default(),
            retired: Vec::new(),
            sets: Sets::new(gpu, SETS_PER_POOL),
            copies: Vec::new(),
            in_place: Vec::new(),
        }
    }

    /// Begins a frame: nothing to copy nor to read yet, and the textures the GPU is done with, `done`
    /// submissions over, go.
    pub(crate) fn begin(&mut self, done: u64) {
        for copy in self.copies.drain(..) {
            if let Some(copied) = self
                .by_buffer
                .get_mut(&copy.buffer)
                .and_then(Texture::copied)
            {
                copied.copy = None;
            }
        }
        for buffer in self.in_place.drain(..) {
            if let Some(texture) = self.by_buffer.get_mut(&buffer) {
                texture.pixels = Pixels::InPlace { read: false };
            }
        }
        self.free_retired(done);
    }

    fn free_retired(&mut self, done: u64) {
        let free = &mut self.sets.free;
        self.retired.retain(|texture| {
            let over = texture.used <= done;
            if over {
                free.push(texture.set);
            }
            !over
        });
    }

    /// Sees that the texture `entry` shows will hold its content once this frame's copies are
    /// made, or that its dmabuf is imported. `false` when it cannot: its buffer cannot be read, or
    /// there is no memory for it.
    pub(crate) fn want(
        &mut self,
        list: &RenderList,
        entry: &Entry,
        pipelines: &Pipelines,
        buffers: &mut dyn ClientBuffers,
    ) -> bool {
        let Content::Buffer {
            buffer,
            size,
            generation,
            ..
        } = entry.content
        else {
            return true;
        };
        let size = (size.width, size.height);
        // A name's buffer never changes size; one that did is another buffer.
        let same = |texture: &Texture| (texture.image.width, texture.image.height) == size;
        if !self.by_buffer.get(&buffer).is_some_and(same) {
            self.forget(buffer);
            let Some(texture) = buffers
                .info(buffer)
                .and_then(|info| self.make(info, size, pipelines).ok())
            else {
                return false;
            };
            self.by_buffer.insert(buffer, texture);
        }
        let Some(texture) = self.by_buffer.get_mut(&buffer) else {
            return false;
        };
        let copied = match &mut texture.pixels {
            Pixels::InPlace { read } => {
                // Its memory holds what its client drew last, whatever the generation.
                if !std::mem::replace(read, true) {
                    self.in_place.push(buffer);
                }
                return true;
            }
            Pixels::Copied(copied) => copied,
        };
        let whole = BufferRect {
            x: 0,
            y: 0,
            width: size.0,
            height: size.1,
        };
        let changed = match copied.held.map(|held| list.upload(entry, held)) {
            Some(Upload::Nothing) => return true,
            Some(Upload::Rect(rect)) => rect,
            Some(Upload::Whole) | None => whole,
        };
        copied.held = Some(generation);
        if let Some(copy) = copied.copy.and_then(|at| self.copies.get_mut(at)) {
            // Another entry shows the same buffer at another generation: one copy holds both.
            copy.rect = bounding(copy.rect, changed);
        } else {
            copied.copy = Some(self.copies.len());
            self.copies.push(Copy {
                buffer,
                rect: changed,
                offset: 0,
            });
        }
        true
    }

    fn make(
        &mut self,
        info: BufferInfo<'_>,
        size: (u32, u32),
        pipelines: &Pipelines,
    ) -> Result<Texture, RenderError> {
        let (image, pixels) = match info.pixels {
            BufferPixels::Copied(format) => (
                self.image_to_copy_into(format, size)?,
                Pixels::Copied(Copied::default()),
            ),
            BufferPixels::Dmabuf(dmabuf) if dmabuf.size == size => {
                (self.import(&dmabuf)?, Pixels::InPlace { read: false })
            }
            BufferPixels::Dmabuf(_) => {
                return Err(RenderError::Refused("it has another size than its name"));
            }
        };
        let set = self.sets.take(pipelines, &image)?;
        Ok(Texture {
            image,
            set,
            owner: info.owner,
            pixels,
            used: 0,
        })
    }

    fn image_to_copy_into(
        &self,
        format: DrmFourcc,
        size: (u32, u32),
    ) -> Result<Image, RenderError> {
        let (format, has_alpha) = texture_format(format)
            .filter(|&(format, _)| format != vk::Format::R16G16B16A16_SFLOAT)
            .ok_or(RenderError::Refused("its format is not copied"))?;
        let wanted = vk::FormatFeatureFlags::SAMPLED_IMAGE
            | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR
            | vk::FormatFeatureFlags::TRANSFER_DST;
        if !self.gpu.supports(format, wanted) {
            return Err(RenderError::Refused("the device does not read its format"));
        }
        let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
        Image::new(&self.gpu, size, (format, has_alpha), usage, Use::Texture)
    }

    /// Makes `dmabuf` an image, of its own memory.
    pub(crate) fn import(&self, dmabuf: &Dmabuf<'_>) -> Result<Image, RenderError> {
        self.gpu
            .importer
            .as_ref()
            .ok_or(RenderError::Refused("the device imports none"))?
            .import(&self.gpu, dmabuf)
    }

    /// Lays this frame's copies out one after the other, and gives their bytes.
    pub(crate) fn lay_out(&mut self) -> usize {
        let mut offset = 0;
        for copy in &mut self.copies {
            copy.offset = offset;
            offset += copy.bytes();
        }
        offset
    }

    /// Copies the clients' pixels to `staging`, laid out by [`Textures::lay_out`]; one that cannot
    /// be read, or all without a staging buffer, leaves its texture holding nothing.
    pub(crate) fn fill(&mut self, staging: Option<&mut [u8]>, buffers: &mut dyn ClientBuffers) {
        let staging = staging.unwrap_or_default();
        for copy in &self.copies {
            let read = staging
                .get_mut(copy.offset..copy.offset + copy.bytes())
                .is_some_and(|into| buffers.copy(copy.buffer, copy.rect, into));
            if !read
                && let Some(copied) = self
                    .by_buffer
                    .get_mut(&copy.buffer)
                    .and_then(Texture::copied)
            {
                copied.held = None;
            }
        }
    }

    /// The set of the texture that holds `buffer`'s content, for a frame of `submission`; none when
    /// it holds none.
    pub(crate) fn use_set(
        &mut self,
        buffer: BufferId,
        submission: u64,
    ) -> Option<vk::DescriptorSet> {
        let texture = self.by_buffer.get_mut(&buffer)?;
        if let Pixels::Copied(copied) = &texture.pixels {
            copied.held?;
        }
        texture.used = submission;
        Some(texture.set)
    }

    /// Records in `commands`, for `submission`, that the device takes the dmabufs this frame reads
    /// from whoever drew in them.
    pub(crate) fn take_in_place(
        &mut self,
        commands: vk::CommandBuffer,
        submission: u64,
        barriers: &mut Vec<vk::ImageMemoryBarrier2<'static>>,
    ) {
        for buffer in &self.in_place {
            if let Some(texture) = self.by_buffer.get_mut(buffer) {
                texture.used = submission;
            }
        }
        self.hand_over(commands, barriers, |barrier, ours| {
            barrier
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .src_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .dst_queue_family_index(ours)
                .old_layout(vk::ImageLayout::GENERAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
        });
    }

    /// Records that the device gives them back, once `commands` read them.
    pub(crate) fn give_back(
        &self,
        commands: vk::CommandBuffer,
        barriers: &mut Vec<vk::ImageMemoryBarrier2<'static>>,
    ) {
        self.hand_over(commands, barriers, |barrier, ours| {
            barrier
                .src_queue_family_index(ours)
                .dst_queue_family_index(vk::QUEUE_FAMILY_FOREIGN_EXT)
                .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .new_layout(vk::ImageLayout::GENERAL)
        });
    }

    /// Records a change of hands of each dmabuf this frame reads, which `to` completes, given the
    /// device's queue. After what other frames read of them, and before what later ones do.
    fn hand_over(
        &self,
        commands: vk::CommandBuffer,
        barriers: &mut Vec<vk::ImageMemoryBarrier2<'static>>,
        to: impl Fn(vk::ImageMemoryBarrier2<'static>, u32) -> vk::ImageMemoryBarrier2<'static>,
    ) {
        barriers.clear();
        for texture in self
            .in_place
            .iter()
            .filter_map(|buffer| self.by_buffer.get(buffer))
        {
            let barrier = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .image(texture.image.handle)
                .subresource_range(crate::gpu::WHOLE_IMAGE);
            barriers.push(to(barrier, self.gpu.queue_family));
        }
        if barriers.is_empty() {
            return;
        }
        let info = vk::DependencyInfo::default().image_memory_barriers(barriers);
        // SAFETY: `commands` is being recorded, on this device; the images are alive until the
        // submission is done (`used`), and the barriers live for the call.
        unsafe { self.gpu.device.cmd_pipeline_barrier2(commands, &info) };
    }

    /// Records this frame's copies from `staging` into `commands`, for `submission`, and has every
    /// later read wait for them.
    pub(crate) fn record(
        &mut self,
        commands: vk::CommandBuffer,
        staging: vk::Buffer,
        submission: u64,
        barriers: &mut Vec<vk::ImageMemoryBarrier2<'static>>,
    ) {
        let Textures {
            gpu,
            by_buffer,
            copies,
            ..
        } = self;
        let device = &gpu.device;
        // A copy whose pixels could not be read is not made: its texture holds nothing.
        let mut each = |act: &mut dyn FnMut(&Copy, &Image, &mut Copied)| {
            for copy in copies.iter() {
                if let Some(texture) = by_buffer.get_mut(&copy.buffer)
                    && let Pixels::Copied(copied) = &mut texture.pixels
                    && copied.held.is_some()
                {
                    texture.used = submission;
                    act(copy, &texture.image, copied);
                }
            }
        };
        barriers.clear();
        each(&mut |_, image, copied| {
            let from = if copied.written {
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
            } else {
                vk::ImageLayout::UNDEFINED
            };
            // The frames before may still read it: the copy waits for them.
            barriers.push(
                vk::ImageMemoryBarrier2::default()
                    .src_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                    .dst_stage_mask(vk::PipelineStageFlags2::COPY)
                    .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                    .old_layout(from)
                    .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                    .image(image.handle)
                    .subresource_range(crate::gpu::WHOLE_IMAGE),
            );
            copied.written = true;
        });
        if barriers.is_empty() {
            return;
        }
        let info = vk::DependencyInfo::default().image_memory_barriers(barriers);
        // SAFETY: `commands` is being recorded, on this device; the images are alive until the
        // submission is done (`used`), and the barriers live for the call.
        unsafe { device.cmd_pipeline_barrier2(commands, &info) };
        each(&mut |copy, image, _| {
            let region = [vk::BufferImageCopy::default()
                .buffer_offset(copy.offset as u64)
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                })
                .image_offset(vk::Offset3D {
                    // Within the image's sides, far below 31 bits.
                    x: copy.rect.x as i32,
                    y: copy.rect.y as i32,
                    z: 0,
                })
                .image_extent(vk::Extent3D {
                    width: copy.rect.width,
                    height: copy.rect.height,
                    depth: 1,
                })];
            // SAFETY: as above; the staging buffer holds the copy's bytes at its offset, a multiple
            // of 4, and the scene cuts what changed to the buffer, whose size the image has.
            unsafe {
                device.cmd_copy_buffer_to_image(
                    commands,
                    staging,
                    image.handle,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &region,
                );
            }
        });
        for barrier in barriers.iter_mut() {
            *barrier = barrier
                .src_stage_mask(vk::PipelineStageFlags2::COPY)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::FRAGMENT_SHADER)
                .dst_access_mask(vk::AccessFlags2::SHADER_SAMPLED_READ)
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        }
        let info = vk::DependencyInfo::default().image_memory_barriers(barriers);
        // SAFETY: as above.
        unsafe { device.cmd_pipeline_barrier2(commands, &info) };
    }

    /// Takes back this frame's copies, never submitted: their textures hold nothing.
    pub(crate) fn abandon(&mut self) {
        for copy in self.copies.drain(..) {
            // Its image may be laid out either way: started again, it is copied whole.
            if let Some(copied) = self
                .by_buffer
                .get_mut(&copy.buffer)
                .and_then(Texture::copied)
            {
                *copied = Copied::default();
            }
        }
    }

    /// Lets the texture of `buffer` go, once the GPU is done with it.
    pub(crate) fn forget(&mut self, buffer: BufferId) {
        if let Some(mut texture) = self.by_buffer.remove(&buffer) {
            if let Some(at) = texture.copied().and_then(|copied| copied.copy) {
                // Only between two frames, when its copy was made, or within one that finds the
                // buffer changed size, before anything was copied.
                self.copies.swap_remove(at);
                if let Some(moved) = self.copies.get(at)
                    && let Some(moved) = self.by_buffer.get_mut(&moved.buffer)
                    && let Some(moved) = moved.copied()
                {
                    moved.copy = Some(at);
                }
            }
            self.retired.push(texture);
        }
    }

    /// Frees the retired textures the GPU is done with.
    pub(crate) fn collect(&mut self) {
        if !self.retired.is_empty()
            && let Ok(done) = self.gpu.done()
        {
            self.free_retired(done);
        }
    }

    /// The dmabufs imported now, those let go that the GPU may still read included.
    pub(crate) fn imported(&self) -> usize {
        self.by_buffer
            .values()
            .chain(&self.retired)
            .filter(|texture| matches!(texture.pixels, Pixels::InPlace { .. }))
            .count()
    }

    /// The bytes of the textures of `owner`'s buffers, its dmabufs' own memory aside.
    pub(crate) fn bytes_of(&self, owner: Owner) -> u64 {
        self.by_buffer
            .values()
            .chain(&self.retired)
            .filter(|texture| texture.owner == owner && matches!(texture.pixels, Pixels::Copied(_)))
            .map(|texture| texture.image.bytes())
            .sum()
    }
}

/// The box around `a` and `b`, two parts of one buffer.
fn bounding(a: BufferRect, b: BufferRect) -> BufferRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    BufferRect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

/// The descriptor sets, each naming one image: never freed, but taken again.
pub(crate) struct Sets {
    gpu: Arc<Gpu>,
    per_pool: u32,
    pools: Vec<vk::DescriptorPool>,
    /// The sets the last pool still has.
    left: u32,
    free: Vec<vk::DescriptorSet>,
}

impl Sets {
    /// None yet: a pool of `per_pool` is made when one is taken and none is left.
    pub(crate) fn new(gpu: &Arc<Gpu>, per_pool: u32) -> Sets {
        Sets {
            gpu: Arc::clone(gpu),
            per_pool,
            pools: Vec::new(),
            left: 0,
            free: Vec::new(),
        }
    }

    /// A set that names `image`, read by a shader.
    pub(crate) fn take(
        &mut self,
        pipelines: &Pipelines,
        image: &Image,
    ) -> Result<vk::DescriptorSet, RenderError> {
        let set = match self.free.pop() {
            Some(set) => set,
            None => self.allocate(pipelines)?,
        };
        let images = [vk::DescriptorImageInfo::default()
            .image_view(image.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let write = vk::WriteDescriptorSet::default()
            .dst_set(set)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(&images);
        // SAFETY: the set is this device's, and no submission still running names it: it is new, or
        // its image was freed once the GPU was done; the view is alive, `write` lives for the call.
        unsafe { self.gpu.device.update_descriptor_sets(&[write], &[]) };
        Ok(set)
    }

    fn allocate(&mut self, pipelines: &Pipelines) -> Result<vk::DescriptorSet, RenderError> {
        let device = &self.gpu.device;
        if self.left == 0 {
            let sizes = [vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(self.per_pool)];
            let info = vk::DescriptorPoolCreateInfo::default()
                .max_sets(self.per_pool)
                .pool_sizes(&sizes);
            // SAFETY: the device is alive, and `info` lives for the call.
            let pool = unsafe { device.create_descriptor_pool(&info, None) }
                .map_err(RenderError::at("make a pool of descriptors"))?;
            self.pools.push(pool);
            self.left = self.per_pool;
        }
        let pool = self.pools.last().copied().unwrap_or_default();
        let layouts = [pipelines.set_layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(&layouts);
        // SAFETY: the pool has a set left, counted by `left`; the layout is alive.
        let sets = unsafe { device.allocate_descriptor_sets(&info) }
            .map_err(RenderError::at("take a descriptor"))?;
        self.left -= 1;
        sets.first()
            .copied()
            .ok_or(RenderError::Lacking("a descriptor it said it gave"))
    }
}

impl Drop for Sets {
    fn drop(&mut self) {
        for &pool in &self.pools {
            // SAFETY: the owner, a renderer or a canvas, waited for its last frame before it let its
            // sets go: no submission names one.
            unsafe { self.gpu.device.destroy_descriptor_pool(pool, None) };
        }
    }
}
