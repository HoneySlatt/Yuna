//! Drawing: the session's one renderer, GLES or Vulkan, chosen when Yuna starts
//! ([`RendererKind`], [ADR-0208](../../../docs/adr/0208-vulkan-in-yuna-behind-a-switch-one-copy-a-surface-the-loop-waiting-for-each-frame.md)),
//! what each output is drawn into, and where each surface lies on an output, which both share.
//!
//! - `render/gles.rs`: Smithay's GLES on EGL, the default until M2.9, and its elements; an X11
//!   window's is Yuna's own, in `render/x11_surface.rs`;
//! - `render/vulkan.rs`: `yuna-render`, which draws the render lists of Yuna's scene, fed by
//!   `scene/`.
//!
//! The rest of Yuna holds a [`SessionRenderer`] and each output's [`Target`], and names neither
//! but in `scene/`.

use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use drm_fourcc::DrmFormat;
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::renderer::Color32F;
use smithay::backend::renderer::ImportDma;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Logical, Physical, Point, Rectangle};
use yuna_types::{DeviceId, Rect};

use crate::Error;
use crate::output::{OutputMode, VirtualOutput};

pub(crate) mod gles;
mod gpu;
pub(crate) mod vulkan;
pub(crate) mod watch;
mod x11_surface;

use x11_surface::{x11_menu_element, x11_window_element};
pub(crate) use x11_surface::{
    x11_menu_origin, x11_menu_rect, x11_offset_on, x11_surface_corner, x11_surface_origin,
    x11_surface_size, x11_view,
};

/// What draws.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RendererKind {
    /// Smithay's GLES, on EGL.
    #[default]
    Gles,
    /// Yuna's own, on Vulkan.
    Vulkan,
}

/// The device the renderer draws on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Device {
    /// Mesa's software device, llvmpipe, or lavapipe for Vulkan: the same result on every machine
    /// and in CI, and no time taken from the GPU's games.
    #[default]
    Software,
    /// A GPU: the one whose render node is given, such as `/dev/dri/renderD128` or a link to it,
    /// or with none the primary one, which the firmware showed the boot on, else the first the
    /// driver lists (ADR-0201).
    Gpu(Option<PathBuf>),
}

/// What an output shows where no window is: (20, 20, 26) in 8 bits, each channel a whole 8-bit
/// level, so that no driver rounds it otherwise (a blue of 0.1, 25.5 levels, gave llvmpipe 26
/// and radeonsi 25).
const BACKGROUND: Color32F = Color32F::new(20.0 / 255.0, 20.0 / 255.0, 26.0 / 255.0, 1.0);

/// [`BACKGROUND`], as the scene takes it.
pub(crate) fn background() -> yuna_scene::Colour {
    let [red, green, blue, alpha] = BACKGROUND.components();
    yuna_scene::Colour {
        red,
        green,
        blue,
        alpha,
    }
}

/// A window's rectangle `rect`, in the layout's logical coordinates, in `output`'s physical
/// pixels, each edge rounded to the nearest: a window's rectangle lies on its output's pixel
/// grid, its edges whole pixels up to rounding. Wayland and X11 windows are cut to it.
fn window_pixels(rect: Rect, output: &VirtualOutput) -> Rectangle<i32, Physical> {
    let scale = output.mode.scale().get();
    let to_physical = |x: f64, y: f64| -> Point<i32, Physical> {
        (
            ((x - output.rect.x) * scale).round() as i32,
            ((y - output.rect.y) * scale).round() as i32,
        )
            .into()
    };
    Rectangle::from_extremities(
        to_physical(rect.x, rect.y),
        to_physical(rect.right(), rect.bottom()),
    )
}

/// Where on `output`, in its pixels, a popup's surface has its corner: the popup's window geometry,
/// `geometry` in its surface, is `at` from the corner of its window, whose rectangle is `rect`
/// (`popup_elements` in `gles.rs`).
pub(crate) fn popup_surface_corner(
    rect: Rect,
    at: Point<i32, Logical>,
    geometry: Rectangle<i32, Logical>,
    output: &VirtualOutput,
) -> Point<i32, Physical> {
    let scale = output.mode.scale().get();
    let corner: Point<i32, Physical> = (
        ((rect.x - output.rect.x + f64::from(at.x)) * scale).round() as i32,
        ((rect.y - output.rect.y + f64::from(at.y)) * scale).round() as i32,
    )
        .into();
    let offset: Point<i32, Physical> = (
        (f64::from(geometry.loc.x) * scale).ceil() as i32,
        (f64::from(geometry.loc.y) * scale).ceil() as i32,
    )
        .into();
    corner - offset
}

/// The session's renderer.
pub(crate) enum SessionRenderer {
    Gles(Box<GlesRenderer>),
    Vulkan(Box<yuna_render::Renderer>),
}

/// What an output is drawn into, by the session's renderer.
#[derive(Debug)]
pub(crate) enum Target {
    Gles(Box<gles::GlesTarget>),
    Vulkan(Box<vulkan::VulkanTarget>),
}

impl SessionRenderer {
    /// Opens the renderer `kind` on `device`, and reads the longest side of an output it draws.
    pub(crate) fn open(
        kind: RendererKind,
        device: &Device,
    ) -> Result<(SessionRenderer, u32), Error> {
        match kind {
            RendererKind::Gles => {
                let (renderer, longest_side) = gles::open(device)?;
                Ok((SessionRenderer::Gles(Box::new(renderer)), longest_side))
            }
            RendererKind::Vulkan => {
                let renderer = vulkan::open(device)?;
                let longest_side = renderer.longest_side();
                Ok((SessionRenderer::Vulkan(Box::new(renderer)), longest_side))
            }
        }
    }

    /// The device it draws on, `asked` when it was opened.
    pub(crate) fn device(&self, asked: &Device) -> Result<DeviceId, Error> {
        match (self, asked) {
            (SessionRenderer::Vulkan(renderer), _) => Ok(renderer.device()),
            (SessionRenderer::Gles(_), Device::Software) => Ok(DeviceId::Processor),
            (SessionRenderer::Gles(renderer), Device::Gpu(_)) => {
                let node = gles::render_node(renderer)?;
                let number = std::fs::metadata(&node)
                    .map_err(|e| Error::Renderer(format!("cannot read {}: {e}", node.display())))?
                    .rdev();
                Ok(DeviceId::Gpu {
                    major: rustix::fs::major(number),
                    minor: rustix::fs::minor(number),
                })
            }
        }
    }

    /// The formats and modifiers of the dmabufs it imports.
    pub(crate) fn dmabuf_formats(&self) -> Vec<DrmFormat> {
        match self {
            SessionRenderer::Gles(renderer) => renderer.dmabuf_formats().iter().copied().collect(),
            SessionRenderer::Vulkan(renderer) => renderer.dmabuf_formats(),
        }
    }

    /// Has it import `dmabuf`, new and for `device`, or says why it cannot. GLES keeps it
    /// imported for as long as it lives; Vulkan lets it go at once, and imports it again while it
    /// is shown (ADR-0210).
    pub(crate) fn try_dmabuf(&mut self, dmabuf: &Dmabuf, device: DeviceId) -> Result<(), String> {
        match self {
            SessionRenderer::Gles(renderer) => renderer
                .import_dmabuf(dmabuf, None)
                .map(drop)
                .map_err(|error| error.to_string()),
            // A flag asks for an image turned upside down or interlaced, which it does not draw.
            SessionRenderer::Vulkan(_) if !dmabuf.flags().is_empty() => {
                Err("the renderer draws no turned nor interlaced dmabuf".to_owned())
            }
            SessionRenderer::Vulkan(renderer) => renderer
                .check_dmabuf(&crate::dmabuf::described(dmabuf, device))
                .map_err(|error| error.to_string()),
        }
    }

    /// Makes what an output of `mode` is drawn into. Its first frame is drawn whole.
    pub(crate) fn target(&mut self, mode: OutputMode) -> Result<Target, Error> {
        match self {
            SessionRenderer::Gles(renderer) => {
                gles::GlesTarget::new(renderer, mode).map(|target| Target::Gles(Box::new(target)))
            }
            SessionRenderer::Vulkan(renderer) => vulkan::VulkanTarget::new(renderer, mode)
                .map(|target| Target::Vulkan(Box::new(target))),
        }
    }

    /// The pixels of `region` of `output`'s last frame, as bytes R, G, B, A, row by row from the
    /// top.
    pub(crate) fn read_pixels(
        &mut self,
        output: &mut VirtualOutput,
        region: Rectangle<i32, Physical>,
    ) -> Result<Vec<u8>, Error> {
        let id = output.id.0;
        match (self, &mut output.target) {
            (SessionRenderer::Gles(renderer), Target::Gles(target)) => {
                gles::read_pixels(renderer, id, target, region)
            }
            (SessionRenderer::Vulkan(renderer), Target::Vulkan(target)) => {
                target.read_pixels(renderer, id, region)
            }
            _ => Err(foreign_target(id)),
        }
    }
}

impl Target {
    /// Whether it holds its output's last frame: `false` before its first, and once it is to be
    /// drawn whole.
    pub(crate) fn holds_a_frame(&self) -> bool {
        match self {
            Target::Gles(target) => target.holds_a_frame(),
            Target::Vulkan(target) => target.holds_a_frame(),
        }
    }

    /// Has the next frame of its output, now of `mode` and of the same size, drawn whole.
    pub(crate) fn draw_whole(&mut self, mode: OutputMode) {
        match self {
            Target::Gles(target) => target.draw_whole(mode),
            Target::Vulkan(target) => target.draw_whole(),
        }
    }
}

/// Output `id`'s target was made by another renderer than the session's: a bug of Yuna's.
pub(crate) fn foreign_target(id: u64) -> Error {
    Error::Renderer(format!("output {id}'s target is another renderer's"))
}
