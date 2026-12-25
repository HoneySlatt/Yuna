//! Clients' buffers in memory the device reads where it lies: which a device imports, and how one is
//! made an image of
//! ([ADR-0210](../../../docs/adr/0210-clients-dmabufs-with-vulkan-imported-while-shown-and-let-go-before-the-frame-that-no-longer-shows-them.md)).

#![expect(unsafe_code, reason = "every call of Vulkan's is unsafe")]

use std::ffi::CStr;
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd, BorrowedFd, IntoRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;

use ash::{ext, khr, vk};
use drm_fourcc::{DrmFormat, DrmFourcc, DrmModifier};
use yuna_types::DeviceId;

use crate::error::RenderError;
use crate::gpu::{Gpu, Image, Use};
use crate::textures::{PIXEL, texture_format};
use crate::vulkan::{Instance, has_extension};

/// The most planes of memory a buffer has, in `linux-dmabuf` and in Vulkan alike.
const MOST_PLANES: usize = 4;

/// What a device needs to import a dmabuf: all of them, or it imports none.
pub(crate) const EXTENSIONS: [&CStr; 4] = [
    khr::external_memory_fd::NAME,
    ext::external_memory_dma_buf::NAME,
    ext::image_drm_format_modifier::NAME,
    ext::queue_family_foreign::NAME,
];

/// The pixel formats imported, those whose every pixel a texture of the same format would hold.
const FORMATS: [DrmFourcc; 10] = [
    DrmFourcc::Argb8888,
    DrmFourcc::Xrgb8888,
    DrmFourcc::Abgr8888,
    DrmFourcc::Xbgr8888,
    DrmFourcc::Argb2101010,
    DrmFourcc::Xrgb2101010,
    DrmFourcc::Abgr2101010,
    DrmFourcc::Xbgr2101010,
    DrmFourcc::Abgr16161616f,
    DrmFourcc::Xbgr16161616f,
];

const DMA_BUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

/// A client's image in memory a device reads where it lies, as its client describes it: nothing of
/// it is trusted.
#[derive(Debug, Clone)]
pub struct Dmabuf<'a> {
    /// The device that is to read it.
    pub device: DeviceId,
    /// Its width and height, in pixels.
    pub size: (u32, u32),
    /// Its pixels' format, and the modifier that says how they lie in memory.
    pub format: DrmFormat,
    /// Its planes of memory, in order: those of the modifier.
    pub planes: Vec<DmabufPlane<'a>>,
}

/// A plane of a dmabuf.
#[derive(Debug, Clone, Copy)]
pub struct DmabufPlane<'a> {
    /// The file that names its memory. The renderer keeps the memory, never this descriptor.
    pub file: BorrowedFd<'a>,
    /// Where it starts in the file, in bytes.
    pub offset: u32,
    /// From one row to the next, in bytes.
    pub stride: u32,
}

/// What a device imports, and the calls it takes.
pub(crate) struct Importer {
    calls: khr::external_memory_fd::Device,
    formats: Vec<Importable>,
}

/// A format and a modifier a device imports.
#[derive(Debug, Clone, Copy)]
struct Importable {
    format: DrmFormat,
    planes: u32,
    /// The widest and the tallest image it may have.
    longest: (u32, u32),
}

impl Importer {
    /// Whether a device that has `extensions` can import dmabufs.
    pub(crate) fn is_possible(extensions: &[vk::ExtensionProperties]) -> bool {
        EXTENSIONS
            .iter()
            .all(|name| has_extension(extensions, name))
    }

    /// What `device`, `physical` opened with [`EXTENSIONS`], imports.
    pub(crate) fn new(
        vulkan: &Instance,
        physical: vk::PhysicalDevice,
        device: &ash::Device,
    ) -> Importer {
        let mut formats = Vec::new();
        for code in FORMATS {
            let Some((format, _)) = texture_format(code) else {
                continue;
            };
            for modifier in modifiers(vulkan, physical, format) {
                let wanted = vk::FormatFeatureFlags::SAMPLED_IMAGE
                    | vk::FormatFeatureFlags::SAMPLED_IMAGE_FILTER_LINEAR;
                if !modifier
                    .drm_format_modifier_tiling_features
                    .contains(wanted)
                {
                    continue;
                }
                let modifier_code = modifier.drm_format_modifier;
                if let Some(longest) = longest_sides(vulkan, physical, format, modifier_code) {
                    formats.push(Importable {
                        format: DrmFormat {
                            code,
                            modifier: DrmModifier::from(modifier_code),
                        },
                        planes: modifier.drm_format_modifier_plane_count,
                        longest,
                    });
                }
            }
        }
        Importer {
            calls: khr::external_memory_fd::Device::new(&vulkan.instance, device),
            formats,
        }
    }

    pub(crate) fn formats(&self) -> impl Iterator<Item = DrmFormat> + '_ {
        self.formats.iter().map(|importable| importable.format)
    }

    /// Makes an image of `buffer`'s own memory on `gpu`, for shaders to read.
    pub(crate) fn import(&self, gpu: &Arc<Gpu>, buffer: &Dmabuf<'_>) -> Result<Image, RenderError> {
        let refused = |why| Err(RenderError::Refused(why));
        if buffer.device != gpu.id {
            return refused("it is for another device");
        }
        let known = |known: &&Importable| known.format == buffer.format;
        let Some(importable) = self.formats.iter().find(known) else {
            return refused("the device does not import its format and modifier");
        };
        let Some((format, has_alpha)) = texture_format(buffer.format.code) else {
            return refused("its format is not drawn");
        };
        if buffer.planes.len() != importable.planes as usize || buffer.planes.len() > MOST_PLANES {
            return refused("its modifier has another number of planes");
        }
        let (width, height) = buffer.size;
        if width == 0 || height == 0 {
            return refused("it has no pixel");
        }
        if width > importable.longest.0 || height > importable.longest.1 {
            return refused("it is larger than the device imports");
        }
        let (file, bytes) = the_one_file(&buffer.planes)?;
        if buffer.format.modifier == DrmModifier::Linear && !rows_lie_within(buffer, bytes) {
            return refused("its rows overlap, or end past its file's end");
        }

        let layouts: Vec<_> = buffer
            .planes
            .iter()
            .map(|plane| {
                vk::SubresourceLayout::default()
                    .offset(u64::from(plane.offset))
                    .row_pitch(u64::from(plane.stride))
            })
            .collect();
        let mut modifier = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(buffer.format.modifier.into())
            .plane_layouts(&layouts);
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMA_BUF);
        let info = Image::info(buffer.size, format, vk::ImageUsageFlags::SAMPLED)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .push_next(&mut modifier)
            .push_next(&mut external);
        Image::make(
            gpu,
            buffer.size,
            (format, has_alpha),
            &info,
            |image, needs| {
                // The image the driver laid out as the client says must lie whole in the client's file;
                // lavapipe leaves out where a plane starts, which the check of rows above does not.
                if needs.size > bytes {
                    return Err(RenderError::Refused("its file is too short for it"));
                }
                let mut of_file = vk::MemoryFdPropertiesKHR::default();
                // SAFETY: the device is alive and has the extension; the descriptor is open for the
                // call, and the structure is filled by it.
                unsafe {
                    self.calls
                        .get_memory_fd_properties(DMA_BUF, file.as_raw_fd(), &mut of_file)
                }
                .map_err(RenderError::at("read a dmabuf's kinds of memory"))?;
                let needs =
                    needs.memory_type_bits(needs.memory_type_bits & of_file.memory_type_bits);
                let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
                let own = file
                    .try_clone_to_owned()
                    .map_err(|_| RenderError::Refused("its file cannot be opened again"))?;
                let mut import = vk::ImportMemoryFdInfoKHR::default()
                    .handle_type(DMA_BUF)
                    .fd(own.as_raw_fd());
                let info = vk::MemoryAllocateInfo::default()
                    .push_next(&mut dedicated)
                    .push_next(&mut import);
                let memory = gpu.allocate(
                    needs,
                    &[vk::MemoryPropertyFlags::empty()],
                    Use::Imported,
                    info,
                )?;
                // Vulkan owns the descriptor once it has imported it, and closes it.
                let _ = OwnedFd::into_raw_fd(own);
                Ok(memory)
            },
        )
    }
}

/// The modifiers `physical` knows for `format`.
fn modifiers(
    vulkan: &Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
) -> Vec<vk::DrmFormatModifierPropertiesEXT> {
    let read = |list: &mut vk::DrmFormatModifierPropertiesListEXT<'_>| {
        let mut properties = vk::FormatProperties2::default().push_next(list);
        // SAFETY: `physical` comes from the instance, alive, and has the extension that defines the
        // structure chained; it is given no place to write to, or as many places as it says.
        unsafe {
            vulkan.instance.get_physical_device_format_properties2(
                physical,
                format,
                &mut properties,
            );
        }
    };
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    read(&mut list);
    let mut found = vec![
        vk::DrmFormatModifierPropertiesEXT::default();
        list.drm_format_modifier_count as usize
    ];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
        .drm_format_modifier_properties(&mut found);
    read(&mut list);
    let count = list.drm_format_modifier_count as usize;
    found.truncate(count);
    found
}

/// The widest and tallest image of `format` and `modifier` that `physical` imports to be read by
/// shaders; none if it imports none.
fn longest_sides(
    vulkan: &Instance,
    physical: vk::PhysicalDevice,
    format: vk::Format,
    modifier: u64,
) -> Option<(u32, u32)> {
    let mut of_modifier = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(DMA_BUF);
    let info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::SAMPLED)
        .push_next(&mut of_modifier)
        .push_next(&mut external);
    let mut shared = vk::ExternalImageFormatProperties::default();
    let mut properties = vk::ImageFormatProperties2::default().push_next(&mut shared);
    // SAFETY: as in `modifiers`; `info` and what it points at live for the call.
    let answer = unsafe {
        vulkan
            .instance
            .get_physical_device_image_format_properties2(physical, &info, &mut properties)
    };
    let longest = properties.image_format_properties.max_extent;
    let importable = shared
        .external_memory_properties
        .external_memory_features
        .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE);
    (answer.is_ok() && importable).then_some((longest.width, longest.height))
}

/// Whether the rows of `buffer`, linear and of one plane, each lie apart, and all within a file of
/// `bytes`.
fn rows_lie_within(buffer: &Dmabuf<'_>, bytes: u64) -> bool {
    let pixel = match buffer.format.code {
        DrmFourcc::Abgr16161616f | DrmFourcc::Xbgr16161616f => 8,
        _ => PIXEL as u64,
    };
    let row = u64::from(buffer.size.0) * pixel;
    let Some((plane, last)) = buffer.planes.first().zip(buffer.size.1.checked_sub(1)) else {
        return false;
    };
    let stride = u64::from(plane.stride);
    // 32-bit numbers: the product and its two terms hold in 64 bits but for the very largest.
    let end = (stride * u64::from(last)).checked_add(u64::from(plane.offset) + row);
    stride >= row && end.is_some_and(|end| end <= bytes)
}

/// The one file every one of `planes` lies in, and its bytes: a driver binds one memory to an image
/// of one pixel format, and Mesa's drivers share a buffer's planes so.
fn the_one_file<'a>(planes: &[DmabufPlane<'a>]) -> Result<(BorrowedFd<'a>, u64), RenderError> {
    let unread = |_| RenderError::Refused("its file cannot be read");
    let first = planes
        .first()
        .ok_or(RenderError::Refused("it has no plane"))?
        .file;
    let mut file = File::from(first.try_clone_to_owned().map_err(unread)?);
    let metadata = file.metadata().map_err(unread)?;
    for plane in &planes[1..] {
        let other = File::from(plane.file.try_clone_to_owned().map_err(unread)?);
        let other = other.metadata().map_err(unread)?;
        if (other.dev(), other.ino()) != (metadata.dev(), metadata.ino()) {
            return Err(RenderError::Refused("its planes lie in several files"));
        }
    }
    // A dma-buf tells its size by its end alone.
    let bytes = file.seek(SeekFrom::End(0)).map_err(unread)?;
    file.rewind().map_err(unread)?;
    if planes.iter().any(|plane| u64::from(plane.offset) >= bytes) {
        return Err(RenderError::Refused("a plane starts past its file's end"));
    }
    Ok((first, bytes))
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsFd;

    use super::*;

    /// A modifier of several planes is on no device the tests draw on: this alone checks them.
    #[test]
    fn planes_in_several_files_are_refused() {
        let folder = std::env::temp_dir();
        let [one, other] = ["one", "other"].map(|name| {
            let path = folder.join(format!("yuna-planes-{}-{name}", std::process::id()));
            std::fs::write(&path, [0; 16]).expect("a file");
            let file = File::open(&path).expect("it opens");
            std::fs::remove_file(&path).expect("it goes");
            file
        });
        let again = one.try_clone().expect("the same file");
        fn plane(file: &File) -> DmabufPlane<'_> {
            DmabufPlane {
                file: file.as_fd(),
                offset: 0,
                stride: 4,
            }
        }
        assert_eq!(
            the_one_file(&[plane(&one), plane(&again)]).map(|(_, bytes)| bytes),
            Ok(16)
        );
        assert!(the_one_file(&[plane(&one), plane(&other)]).is_err());
    }

    #[test]
    fn rows_lie_apart_and_within_the_file_or_are_refused() {
        let file = File::open("/dev/null").expect("a file");
        let fits = |size, offset, stride, bytes, code| {
            let buffer = Dmabuf {
                device: DeviceId::Processor,
                size,
                format: DrmFormat {
                    code,
                    modifier: DrmModifier::Linear,
                },
                planes: vec![DmabufPlane {
                    file: file.as_fd(),
                    offset,
                    stride,
                }],
            };
            rows_lie_within(&buffer, bytes)
        };
        let argb = DrmFourcc::Argb8888;
        assert!(fits((10, 4), 0, 40, 160, argb));
        assert!(!fits((10, 4), 0, 40, 159, argb));
        assert!(!fits((10, 4), 0, 39, 1_000, argb), "rows that overlap");
        // The last row needs nothing after it.
        assert!(fits((10, 4), 8, 64, 8 + 3 * 64 + 40, argb));
        assert!(!fits((10, 4), 9, 64, 8 + 3 * 64 + 40, argb));
        assert!(!fits((10, 4), 0, 40, 160, DrmFourcc::Abgr16161616f));
        assert!(fits((10, 4), 0, 80, 320, DrmFourcc::Abgr16161616f));
        let most = u32::MAX;
        assert!(!fits((most, most), most, most, u64::MAX, argb));
        assert!(fits((1, most), most, most, u64::MAX, argb));
    }
}
