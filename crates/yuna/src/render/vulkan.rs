//! Drawing through Vulkan: Yuna's own renderer (`yuna-render`) opened for the session, and what an
//! output is drawn into
//! ([ADR-0208](../../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).
//! What it draws are the scene's render lists: `scene/mod.rs` feeds the scene, latches it and draws
//! ([`SceneFeed::draw_frame`](crate::scene::SceneFeed::draw_frame)).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use smithay::utils::{Physical, Rectangle};
use yuna_colour::steps::BlendFormat;
use yuna_render::{Canvas, DeviceInfo, Frame, QueuePriority, RenderError, Renderer, Vulkan};
use yuna_types::{DeviceId, PixelRect};

use super::{Device, gpu};
use crate::Error;
use crate::output::OutputMode;

/// How long a frame may be drawn before it is overdue (`flights.rs`), and how long the manual clock, or
/// a caller of the library's that reads pixels, waits for one.
pub(crate) const FRAME_BOUND: Duration = Duration::from_secs(5);

/// The format an output is drawn in: 8 bits a colour, red first in memory.
const FORMAT: BlendFormat = BlendFormat::Unorm8;

/// Opens the renderer on `device`, its pipelines compiled: no frame waits for them.
pub(super) fn open(device: &Device) -> Result<Renderer, Error> {
    let failed = |e: RenderError| Error::Renderer(format!("cannot start Vulkan: {e}"));
    let vulkan = Vulkan::load(false).map_err(failed)?;
    let devices = vulkan.devices().map_err(failed)?;
    let device = match device {
        Device::Software => devices
            .iter()
            .find(|device| device.id == DeviceId::Processor)
            .ok_or_else(|| {
                Error::Renderer(
                    "no Vulkan device on the processor: is Mesa's lavapipe installed, and does \
                     VK_DRIVER_FILES, if set, name it?"
                        .to_owned(),
                )
            })?,
        Device::Gpu(asked) => find_gpu(&devices, asked.as_deref())?,
    };
    let renderer =
        Renderer::open(&vulkan, device, &[FORMAT], QueuePriority::Normal).map_err(failed)?;
    if let Some(compiler) = renderer.compiler() {
        compiler.run().map_err(failed)?;
    }
    tracing::info!(device = device.name, "the renderer draws through Vulkan");
    // Yuna asks for a normal one, for agents always (ADR-0135): the one granted, so that a frame's
    // log can be weighed against a game's.
    tracing::info!(priority = ?renderer.priority(), "the renderer's GPU priority");
    Ok(renderer)
}

/// The GPU among `devices` to draw on: the one whose render node is `asked`, or the primary one
/// (ADR-0201). The node and how it was chosen go to the log.
fn find_gpu<'a>(devices: &'a [DeviceInfo], asked: Option<&Path>) -> Result<&'a DeviceInfo, Error> {
    let (gpus, nodes): (Vec<&DeviceInfo>, Vec<PathBuf>) = devices
        .iter()
        .filter_map(|device| match device.id {
            DeviceId::Gpu { major, minor } => Some((device, render_node(major, minor))),
            DeviceId::Processor => None,
        })
        .unzip();
    let (index, chosen) =
        gpu::choose(&nodes, asked, Path::new(gpu::SYS_CLASS_DRM)).map_err(|reason| {
            Error::Renderer(format!(
                "Vulkan: {reason}; does VK_DRIVER_FILES, if set, name the GPU's driver?"
            ))
        })?;
    tracing::info!(node = %nodes[index].display(), ?chosen, "the renderer's GPU");
    Ok(gpus[index])
}

/// The path of the render node of device number `major`, `minor`, as the kernel names it.
fn render_node(major: u32, minor: u32) -> PathBuf {
    let name = fs::read_link(format!("/sys/dev/char/{major}:{minor}"))
        .ok()
        .and_then(|device| device.file_name().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(format!("renderD{minor}")));
    Path::new("/dev/dri").join(name)
}

/// What an output is drawn into: one image, drawn again each frame, since an output has one frame
/// in flight at most.
#[derive(Debug)]
pub(crate) struct VulkanTarget {
    pub(crate) canvas: Canvas,
    /// The output's last frame, which the image holds; none before the first, while one is drawn,
    /// and once one failed.
    pub(crate) frame: Option<Frame>,
    /// Whether the scene must give the next list whole, changed or not: the image does not hold the
    /// last one.
    pub(crate) whole_next: bool,
}

impl VulkanTarget {
    /// Makes one for an output of `mode`.
    pub(super) fn new(renderer: &Renderer, mode: OutputMode) -> Result<VulkanTarget, Error> {
        let canvas = renderer
            .canvas((mode.width(), mode.height()), FORMAT, 1)
            .map_err(|e| Error::Renderer(format!("cannot allocate an output's image: {e}")))?;
        Ok(VulkanTarget {
            canvas,
            frame: None,
            whole_next: true,
        })
    }

    pub(super) fn holds_a_frame(&self) -> bool {
        self.frame.is_some()
    }

    /// The image holds `frame`, done. One that lacked a client's pixels, or the memory to join a
    /// group as one picture, is shown, and the next is drawn whole.
    pub(crate) fn holds(&mut self, frame: Frame) {
        self.frame = Some(frame);
        self.whole_next = frame.missing > 0 || frame.layered;
    }

    /// The image holds no frame any more: the next is drawn whole, unless one in flight takes its
    /// place first ([`VulkanTarget::holds`]).
    pub(crate) fn draw_whole(&mut self) {
        self.frame = None;
        self.whole_next = true;
    }

    /// The pixels of `region` of the last frame of output `id`.
    pub(super) fn read_pixels(
        &mut self,
        renderer: &mut Renderer,
        id: u64,
        region: Rectangle<i32, Physical>,
    ) -> Result<Vec<u8>, Error> {
        let frame = self
            .frame
            .ok_or_else(|| Error::Renderer(format!("output {id} holds no frame to read")))?;
        let side = |value: i32| {
            u32::try_from(value)
                .map_err(|_| Error::Renderer(format!("{region:?} is not a region of output {id}")))
        };
        let part = PixelRect {
            x: side(region.loc.x)?,
            y: side(region.loc.y)?,
            width: side(region.size.w)?,
            height: side(region.size.h)?,
        };
        renderer
            .read(&mut self.canvas, &frame, part)
            .map_err(|e| Error::Renderer(format!("cannot read output {id}: {e}")))
    }
}
