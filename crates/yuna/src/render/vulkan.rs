//! Drawing through Vulkan: Yuna's own renderer (`yuna-render`) opened for the session, and what an
//! output is drawn into
//! ([ADR-0208](../../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)).
//! What it draws are the scene's render lists: `scene/mod.rs` feeds the scene, latches it and draws
//! ([`SceneFeed::draw_frame`](crate::scene::SceneFeed::draw_frame)).

use std::time::Duration;

use smithay::utils::{Physical, Rectangle};
use yuna_colour::steps::BlendFormat;
use yuna_render::{Canvas, DeviceKind, Frame, RenderError, Renderer, Vulkan};
use yuna_types::PixelRect;

use super::Device;
use crate::Error;
use crate::output::OutputMode;

/// How long Yuna waits for a frame to be drawn. Past it the frame fails, and the output's next ones
/// too until it is done.
pub(crate) const FRAME_BOUND: Duration = Duration::from_secs(5);

/// The format an output is drawn in: 8 bits a colour, red first in memory.
const FORMAT: BlendFormat = BlendFormat::Unorm8;

/// Opens the renderer on the processor, through Mesa's lavapipe, its pipelines compiled: no frame
/// waits for them.
pub(super) fn open(device: &Device) -> Result<Renderer, Error> {
    if *device != Device::Software {
        return Err(Error::Renderer(
            "the Vulkan renderer does not draw on a GPU yet: leave out --gpu, or --renderer=vulkan"
                .to_owned(),
        ));
    }
    let failed = |e: RenderError| Error::Renderer(format!("cannot start Vulkan: {e}"));
    let vulkan = Vulkan::load(false).map_err(failed)?;
    let devices = vulkan.devices().map_err(failed)?;
    let device = devices
        .iter()
        .find(|device| device.kind == DeviceKind::Processor)
        .ok_or_else(|| {
            Error::Renderer(
                "no Vulkan device on the processor: is Mesa's lavapipe installed, and does \
                 VK_DRIVER_FILES, if set, name it?"
                    .to_owned(),
            )
        })?;
    let renderer = Renderer::open(&vulkan, device, &[FORMAT]).map_err(failed)?;
    if let Some(compiler) = renderer.compiler() {
        compiler.run().map_err(failed)?;
    }
    tracing::info!(device = device.name, "the renderer draws through Vulkan");
    Ok(renderer)
}

/// What an output is drawn into: one image, drawn again each frame, since the loop waits for each.
#[derive(Debug)]
pub(crate) struct VulkanTarget {
    pub(crate) canvas: Canvas,
    /// The output's last frame, which the image holds; none before the first, and once one failed.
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

    /// Has the next frame drawn whole.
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
