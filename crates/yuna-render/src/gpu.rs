//! The device the renderer draws on: its queue, its one timeline, and the memory, images and
//! buffers made on it, each destroyed with its owner and counted while it lives.

#![expect(
    unsafe_code,
    reason = "every call of Vulkan's is unsafe, and a mapped buffer is written through its address"
)]

use std::ffi::CStr;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use ash::{khr, vk};
use yuna_types::DeviceId;

use crate::clock::DeviceClock;
use crate::dmabuf::{self, Importer};
use crate::error::RenderError;
use crate::vulkan::{DeviceInfo, Instance, has_extension};

/// How long dropping something the GPU may still use waits for it. Past it the GPU hangs, and what
/// it uses is left allocated rather than freed under it.
pub(crate) const LAST_WAIT: Duration = Duration::from_secs(5);

/// The device, its queue and its timeline, alive while anything made on it is.
pub(crate) struct Gpu {
    pub(crate) vulkan: Arc<Instance>,
    pub(crate) id: DeviceId,
    pub(crate) device: ash::Device,
    pub(crate) queue: vk::Queue,
    pub(crate) queue_family: u32,
    /// Counts the submissions done: the n-th sets it to n.
    pub(crate) timeline: vk::Semaphore,
    pub(crate) longest_side: u32,
    /// The queue's clock; none when it tells no time.
    pub(crate) clock: Option<DeviceClock>,
    /// The queue's priority, as the driver granted it.
    pub(crate) priority: QueuePriority,
    /// What imports clients' dmabufs; none on a device that cannot.
    pub(crate) importer: Option<Importer>,
    physical: vk::PhysicalDevice,
    memory_types: vk::PhysicalDeviceMemoryProperties,
    counted: [AtomicU64; 4],
    /// The pieces of memory held.
    pieces: AtomicU32,
    /// The most pieces the device allows at once.
    most_pieces: u32,
    /// The bytes of the largest buffer the device makes.
    largest_buffer: u64,
}

/// How the GPU weighs a queue's work against what every other program gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuePriority {
    /// As any program's.
    Normal,
    /// Ahead of the others' where the hardware can. A driver may refuse it: Mesa's for AMD asks for
    /// the right to raise a process's priority, `CAP_SYS_NICE`.
    High,
}

/// What a piece of memory holds: how it is counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    /// A copy of a client's buffer, as a texture.
    Texture,
    /// A client's dmabuf, read where it lies: its client's memory, not the renderer's.
    Imported,
    /// An image drawn into.
    Target,
    /// What goes to the GPU, or comes back.
    Transfer,
}

impl Gpu {
    /// Opens `device`, on its first queue that draws, of `priority` if the driver grants it, else
    /// a normal one.
    pub(crate) fn open(
        vulkan: Arc<Instance>,
        device: &DeviceInfo,
        priority: QueuePriority,
    ) -> Result<Gpu, RenderError> {
        let id = device.id;
        let physical = *vulkan
            .physical_devices()?
            .get(device.index)
            .ok_or(RenderError::Lacking("a place in Vulkan's list any more"))?;
        let instance = &vulkan.instance;
        let mut features12 = vk::PhysicalDeviceVulkan12Features::default();
        let mut features13 = vk::PhysicalDeviceVulkan13Features::default();
        let mut features = vk::PhysicalDeviceFeatures2::default()
            .push_next(&mut features12)
            .push_next(&mut features13);
        let mut properties13 = vk::PhysicalDeviceVulkan13Properties::default();
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut properties13);
        // SAFETY: `physical` comes from this instance, alive; the calls fill structures and a vector
        // they size, those of Vulkan 1.3, which `Vulkan::devices` checked it speaks.
        let (memory_types, families) = unsafe {
            instance.get_physical_device_features2(physical, &mut features);
            instance.get_physical_device_properties2(physical, &mut properties);
            (
                instance.get_physical_device_memory_properties(physical),
                instance.get_physical_device_queue_family_properties(physical),
            )
        };
        let limits = properties.properties.limits;
        if features12.timeline_semaphore == vk::FALSE {
            return Err(RenderError::Lacking("timeline semaphores"));
        }
        if features13.dynamic_rendering == vk::FALSE || features13.synchronization2 == vk::FALSE {
            return Err(RenderError::Lacking(
                "dynamic rendering or synchronisation 2",
            ));
        }
        let (queue_family, family) = (0u32..)
            .zip(&families)
            .find(|(_, family)| family.queue_flags.contains(vk::QueueFlags::GRAPHICS))
            .ok_or(RenderError::Lacking("a queue that draws"))?;

        let available = vulkan.extensions(physical)?;
        let imports = Importer::is_possible(&available);
        let calibrated = has_extension(&available, DeviceClock::EXTENSION);
        let mut extensions = Vec::new();
        if imports {
            extensions.extend(dmabuf::EXTENSIONS);
        }
        if calibrated {
            extensions.push(DeviceClock::EXTENSION);
        }
        let ranked = priority == QueuePriority::High
            && has_extension(&available, khr::global_priority::NAME);
        let asked = if ranked {
            priority
        } else {
            QueuePriority::Normal
        };
        let (device, priority) =
            match create_device(instance, physical, queue_family, &extensions, asked) {
                // A right the process lacks, or a rank the hardware does.
                Err(
                    vk::Result::ERROR_NOT_PERMITTED_KHR | vk::Result::ERROR_INITIALIZATION_FAILED,
                ) if ranked => {
                    let normal = QueuePriority::Normal;
                    let made = create_device(instance, physical, queue_family, &extensions, normal);
                    (made, normal)
                }
                made => (made, asked),
            };
        let device = device.map_err(RenderError::at("open the device"))?;
        // SAFETY: the family and its queue 0 are those the device was made with.
        let queue = unsafe { device.get_device_queue(queue_family, 0) };
        let mut kind = vk::SemaphoreTypeCreateInfo::default()
            .semaphore_type(vk::SemaphoreType::TIMELINE)
            .initial_value(0);
        let info = vk::SemaphoreCreateInfo::default().push_next(&mut kind);
        // SAFETY: the device is alive, its timeline semaphores on; `info` lives for the call.
        let timeline = match unsafe { device.create_semaphore(&info, None) } {
            Ok(timeline) => timeline,
            Err(result) => {
                // SAFETY: nothing else was made on the device, which nothing uses after.
                unsafe { device.destroy_device(None) };
                return Err(RenderError::at("make the timeline")(result));
            }
        };
        let ticks = (family.timestamp_valid_bits, limits.timestamp_period);
        let clock = DeviceClock::new(&vulkan, physical, &device, ticks, calibrated);
        let importer = imports.then(|| Importer::new(&vulkan, physical, &device));
        Ok(Gpu {
            id,
            importer,
            device,
            queue,
            queue_family,
            timeline,
            longest_side: limits
                .max_image_dimension2_d
                .min(limits.max_framebuffer_width)
                .min(limits.max_framebuffer_height)
                .min(u32::from(u16::MAX)),
            clock,
            priority,
            physical,
            memory_types,
            counted: Default::default(),
            pieces: AtomicU32::new(0),
            most_pieces: limits.max_memory_allocation_count,
            largest_buffer: properties13.max_buffer_size,
            vulkan,
        })
    }

    /// Whether the device reads (`SAMPLED_IMAGE`, …) images of `format` in every way of `wanted`.
    pub(crate) fn supports(&self, format: vk::Format, wanted: vk::FormatFeatureFlags) -> bool {
        // SAFETY: `physical` comes from the instance, alive; the call fills a structure.
        let properties = unsafe {
            self.vulkan
                .instance
                .get_physical_device_format_properties(self.physical, format)
        };
        properties.optimal_tiling_features.contains(wanted)
    }

    /// The submissions done.
    pub(crate) fn done(&self) -> Result<u64, RenderError> {
        // SAFETY: the timeline is the device's, both alive.
        unsafe { self.device.get_semaphore_counter_value(self.timeline) }
            .map_err(RenderError::at("read the timeline"))
    }

    /// Waits until submission `number` is done, `timeout` at most.
    pub(crate) fn wait(&self, number: u64, timeout: Duration) -> Result<(), RenderError> {
        let (semaphores, values) = ([self.timeline], [number]);
        let info = vk::SemaphoreWaitInfo::default()
            .semaphores(&semaphores)
            .values(&values);
        let timeout = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
        // SAFETY: the timeline is the device's, both alive; `info` lives for the call.
        unsafe { self.device.wait_semaphores(&info, timeout) }
            .map_err(RenderError::at("wait for the GPU"))
    }

    /// Whether what submission `number` uses may be destroyed: it is done, waited for if needed,
    /// or the device is lost, which ends its work. `false` when the GPU hangs, or cannot tell.
    pub(crate) fn finished_with(&self, number: u64) -> bool {
        matches!(
            self.wait(number, LAST_WAIT),
            Ok(()) | Err(RenderError::DeviceLost)
        )
    }

    /// The bytes held for `held`.
    pub(crate) fn counted(&self, held: Use) -> u64 {
        self.counted[held as usize].load(Ordering::Relaxed)
    }

    /// Takes a piece of memory of the first kind of `wanted` that `needs` allows, by `info`, whose
    /// size and kind are set here.
    pub(crate) fn allocate(
        self: &Arc<Gpu>,
        needs: vk::MemoryRequirements,
        wanted: &[vk::MemoryPropertyFlags],
        held: Use,
        info: vk::MemoryAllocateInfo<'_>,
    ) -> Result<Memory, RenderError> {
        let types = self.memory_types.memory_types_as_slice();
        let fits = |flags: vk::MemoryPropertyFlags| {
            (0u32..).zip(types).find(|(index, kind)| {
                needs.memory_type_bits & (1 << index) != 0 && kind.property_flags.contains(flags)
            })
        };
        let (index, kind) = wanted
            .iter()
            .find_map(|&flags| fits(flags))
            .ok_or(RenderError::Lacking("a kind of memory Yuna needs"))?;
        let heaps = self.memory_types.memory_heaps_as_slice();
        let heap = heaps.get(kind.heap_index as usize);
        // Past either limit Vulkan promises no error: the program may do anything.
        if heap.is_none_or(|heap| needs.size > heap.size)
            || !take_one(&self.pieces, self.most_pieces)
        {
            return Err(RenderError::OutOfMemory);
        }
        let info = info.allocation_size(needs.size).memory_type_index(index);
        // SAFETY: the device is alive; the type is one of its own, whose heap is as large as asked
        // for, and the device allows one more piece; `info` lives for the call, and what an
        // import chained to it names is open and the caller's own (`Importer::import`).
        let handle = unsafe { self.device.allocate_memory(&info, None) }.map_err(|result| {
            self.pieces.fetch_sub(1, Ordering::Relaxed);
            RenderError::at("allocate memory")(result)
        })?;
        self.counted[held as usize].fetch_add(needs.size, Ordering::Relaxed);
        Ok(Memory {
            gpu: Arc::clone(self),
            handle,
            bytes: needs.size,
            held,
        })
    }
}

/// Makes the device, with `extensions` and one queue of `queue_family`, of `priority`: `High` only
/// where the device has the extension that ranks queues.
fn create_device(
    instance: &ash::Instance,
    physical: vk::PhysicalDevice,
    queue_family: u32,
    extensions: &[&CStr],
    priority: QueuePriority,
) -> Result<ash::Device, vk::Result> {
    let mut extensions: Vec<_> = extensions.iter().map(|name| name.as_ptr()).collect();
    let mut rank = vk::DeviceQueueGlobalPriorityCreateInfoKHR::default()
        .global_priority(vk::QueueGlobalPriorityKHR::HIGH);
    let mut queue = vk::DeviceQueueCreateInfo::default()
        .queue_family_index(queue_family)
        .queue_priorities(&[1.0]);
    if priority == QueuePriority::High {
        extensions.push(khr::global_priority::NAME.as_ptr());
        queue = queue.push_next(&mut rank);
    }
    let queues = [queue];
    let mut wanted12 = vk::PhysicalDeviceVulkan12Features::default().timeline_semaphore(true);
    let mut wanted13 = vk::PhysicalDeviceVulkan13Features::default()
        .dynamic_rendering(true)
        .synchronization2(true);
    let info = vk::DeviceCreateInfo::default()
        .queue_create_infos(&queues)
        .enabled_extension_names(&extensions)
        .push_next(&mut wanted12)
        .push_next(&mut wanted13);
    // SAFETY: `physical` comes from this instance; `info` and all it points at live for the call,
    // and asks for the queue, the features and the extensions `Gpu::open` read the device has.
    unsafe { instance.create_device(physical, &info, None) }
}

/// Counts one more in `held`, unless it holds `most` already.
fn take_one(held: &AtomicU32, most: u32) -> bool {
    held.try_update(Ordering::Relaxed, Ordering::Relaxed, |held| {
        (held < most).then_some(held + 1)
    })
    .is_ok()
}

impl Drop for Gpu {
    fn drop(&mut self) {
        // SAFETY: everything made on the device holds it through an `Arc`, and waited for the GPU
        // before it went: nothing of the device is left in use but its timeline.
        unsafe {
            self.device.destroy_semaphore(self.timeline, None);
            self.device.destroy_device(None);
        }
    }
}

/// A piece of the device's memory, counted while it lives.
pub(crate) struct Memory {
    gpu: Arc<Gpu>,
    handle: vk::DeviceMemory,
    bytes: u64,
    held: Use,
}

impl Drop for Memory {
    fn drop(&mut self) {
        self.gpu.counted[self.held as usize].fetch_sub(self.bytes, Ordering::Relaxed);
        // SAFETY: the image or buffer bound to it was destroyed just before (`Image`, `HostBuffer`),
        // once the GPU was done with it; freeing mapped memory unmaps it.
        unsafe { self.gpu.device.free_memory(self.handle, None) };
        self.gpu.pieces.fetch_sub(1, Ordering::Relaxed);
    }
}

/// An image of the device's, with its view, on memory of its own. Its owner drops it once the GPU
/// is done with it.
pub(crate) struct Image {
    pub(crate) handle: vk::Image,
    pub(crate) view: vk::ImageView,
    pub(crate) width: u32,
    pub(crate) height: u32,
    memory: Memory,
}

impl Image {
    /// An image of `width` by `height` pixels of `format`, for `usage`, its content undefined. Read
    /// without alpha, it is opaque.
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        (width, height): (u32, u32),
        (format, has_alpha): (vk::Format, bool),
        usage: vk::ImageUsageFlags,
        held: Use,
    ) -> Result<Image, RenderError> {
        let longest = gpu.longest_side;
        if width == 0 || height == 0 || width > longest || height > longest {
            return Err(RenderError::BadSize {
                width,
                height,
                longest,
            });
        }
        let wanted = [
            vk::MemoryPropertyFlags::DEVICE_LOCAL,
            vk::MemoryPropertyFlags::empty(),
        ];
        let info = Image::info((width, height), format, usage);
        Image::make(
            gpu,
            (width, height),
            (format, has_alpha),
            &info,
            |_, needs| gpu.allocate(needs, &wanted, held, vk::MemoryAllocateInfo::default()),
        )
    }

    /// What Vulkan is told of an image of one level and layer.
    pub(crate) fn info(
        (width, height): (u32, u32),
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> vk::ImageCreateInfo<'static> {
        vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(format)
            .extent(vk::Extent3D {
                width,
                height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(usage)
    }

    /// Makes the image `info` describes, of `size` and `format`, on the memory `memory` gives for
    /// it and what it needs.
    pub(crate) fn make(
        gpu: &Arc<Gpu>,
        (width, height): (u32, u32),
        (format, has_alpha): (vk::Format, bool),
        info: &vk::ImageCreateInfo<'_>,
        memory: impl FnOnce(vk::Image, vk::MemoryRequirements) -> Result<Memory, RenderError>,
    ) -> Result<Image, RenderError> {
        let device = &gpu.device;
        // SAFETY: the device is alive, `info` lives for the call, the format and its uses were
        // checked supported (`Gpu::supports`, `Importer`) and the size is within the device's
        // limits.
        let handle =
            unsafe { device.create_image(info, None) }.map_err(RenderError::at("make an image"))?;
        // SAFETY: the image was just made on this device.
        let needs = unsafe { device.get_image_memory_requirements(handle) };
        let memory = match memory(handle, needs) {
            Ok(memory) => memory,
            Err(error) => {
                // SAFETY: the image was just made, and nothing uses it.
                unsafe { device.destroy_image(handle, None) };
                return Err(error);
            }
        };
        let info = vk::ImageViewCreateInfo::default()
            .image(handle)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .components(vk::ComponentMapping {
                a: if has_alpha {
                    vk::ComponentSwizzle::IDENTITY
                } else {
                    vk::ComponentSwizzle::ONE
                },
                ..Default::default()
            })
            .subresource_range(WHOLE_IMAGE);
        // SAFETY: the memory is new, of the size and a type the image asked for, and made for this
        // image alone where it is a client's; the view is of the
        // image, once bound, in its own format, and `info` lives for the call.
        let view = unsafe {
            device
                .bind_image_memory(handle, memory.handle, 0)
                .and_then(|()| device.create_image_view(&info, None))
        };
        match view {
            Ok(view) => Ok(Image {
                handle,
                view,
                width,
                height,
                memory,
            }),
            Err(result) => {
                // SAFETY: nothing uses the image; its memory goes after it.
                unsafe { device.destroy_image(handle, None) };
                Err(RenderError::at("make an image")(result))
            }
        }
    }

    /// The bytes of memory it takes.
    pub(crate) fn bytes(&self) -> u64 {
        self.memory.bytes
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let device = &self.memory.gpu.device;
        // SAFETY: the owner drops an image once the GPU is done with it; the view goes before its
        // image, the image before its memory, a field dropped after this.
        unsafe {
            device.destroy_image_view(self.view, None);
            device.destroy_image(self.handle, None);
        }
    }
}

/// The one level and layer of every image here.
pub(crate) const WHOLE_IMAGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// A buffer the processor reads and writes at an address, on memory of its own. Its owner writes,
/// reads and drops it only while the GPU does not use it.
pub(crate) struct HostBuffer {
    pub(crate) handle: vk::Buffer,
    pub(crate) size: usize,
    address: NonNull<u8>,
    memory: Memory,
}

// SAFETY: the address is of memory this value alone holds, mapped until it drops, on any thread;
// reading and writing it takes the value by reference as any owned memory does.
unsafe impl Send for HostBuffer {}

impl HostBuffer {
    /// A buffer of `size` bytes for `usage`, which the processor writes; or, with `read`, reads.
    pub(crate) fn new(
        gpu: &Arc<Gpu>,
        size: usize,
        usage: vk::BufferUsageFlags,
        read: bool,
    ) -> Result<HostBuffer, RenderError> {
        if size as u64 > gpu.largest_buffer {
            return Err(RenderError::OutOfMemory);
        }
        let device = &gpu.device;
        let info = vk::BufferCreateInfo::default()
            .size(size as u64)
            .usage(usage);
        // SAFETY: the device is alive, `info` lives for the call, the size is within the device's
        // limit, and none here is 0.
        let handle = unsafe { device.create_buffer(&info, None) }
            .map_err(RenderError::at("make a buffer"))?;
        // SAFETY: the buffer was just made on this device.
        let needs = unsafe { device.get_buffer_memory_requirements(handle) };
        let shared = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        // Read by the processor, memory it does not cache is very slow.
        let wanted = [shared | vk::MemoryPropertyFlags::HOST_CACHED, shared];
        let wanted = if read { &wanted[..] } else { &wanted[1..] };
        let made = gpu
            .allocate(
                needs,
                wanted,
                Use::Transfer,
                vk::MemoryAllocateInfo::default(),
            )
            .and_then(|memory| {
                // SAFETY: the memory is new, of the size and a type the buffer asked for, visible
                // to the processor, mapped once and whole.
                let address = unsafe {
                    device
                        .bind_buffer_memory(handle, memory.handle, 0)
                        .and_then(|()| {
                            device.map_memory(
                                memory.handle,
                                0,
                                vk::WHOLE_SIZE,
                                vk::MemoryMapFlags::empty(),
                            )
                        })
                }
                .map_err(RenderError::at("map a buffer"))?;
                let address = NonNull::new(address.cast())
                    .ok_or(RenderError::Lacking("an address for a mapped buffer"))?;
                Ok((memory, address))
            });
        match made {
            Ok((memory, address)) => Ok(HostBuffer {
                handle,
                size,
                address,
                memory,
            }),
            Err(error) => {
                // SAFETY: nothing uses the buffer; its memory, if any, went already, which Vulkan
                // allows: a buffer whose memory was freed may only be destroyed.
                unsafe { device.destroy_buffer(handle, None) };
                Err(error)
            }
        }
    }

    /// Its bytes, to write: the caller knows the GPU does not use it.
    pub(crate) fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: `address` is mapped for `size` bytes at least, coherent, until this value drops;
        // `&mut self` makes this the processor's one access, and the GPU's are over, or come after
        // a submission, by this type's contract.
        unsafe { std::slice::from_raw_parts_mut(self.address.as_ptr(), self.size) }
    }

    /// Its bytes, to read: the caller knows the GPU wrote them and does not use it any more.
    pub(crate) fn bytes(&self) -> &[u8] {
        // SAFETY: as for `bytes_mut`, shared.
        unsafe { std::slice::from_raw_parts(self.address.as_ptr(), self.size) }
    }
}

impl Drop for HostBuffer {
    fn drop(&mut self) {
        // SAFETY: the owner drops a buffer once the GPU is done with it; its memory, a field, is
        // freed after this.
        unsafe { self.memory.gpu.device.destroy_buffer(self.handle, None) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_more_pieces_of_memory_are_taken_than_the_device_allows() {
        let held = AtomicU32::new(0);
        assert!(take_one(&held, 2));
        assert!(take_one(&held, 2));
        assert!(!take_one(&held, 2));
        assert_eq!(held.load(Ordering::Relaxed), 2);
        held.fetch_sub(1, Ordering::Relaxed);
        assert!(take_one(&held, 2));
    }
}
