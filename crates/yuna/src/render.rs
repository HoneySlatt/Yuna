//! Drawing: the session's one renderer, Smithay's GLES on an EGL device, and what each output
//! draws ([ADR-0012](../../../docs/adr/0012-opengl-first.md),
//! [ADR-0022](../../../docs/adr/0022-the-headless-backend-in-yuna.md)).
//!
//! This module draws. GLES reaches three others: `state.rs` holds the renderer, `output.rs` each
//! output's buffer and damage tracker, `dmabuf.rs` imports clients' dmabufs into it; the frame
//! loop builds this module's elements without naming GLES, and the layout knows none of it. X11
//! windows' surfaces have an element of Yuna's own, in `render/x11_surface.rs`.

#![expect(
    unsafe_code,
    reason = "EGL's display and context, the GLES renderer made on them, and one GL query"
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use drm_fourcc::DrmFourcc;
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::renderer::element::surface::{
    WaylandSurfaceRenderElement, render_elements_from_surface_tree,
};
use smithay::backend::renderer::element::utils::CropRenderElement;
use smithay::backend::renderer::element::{Kind, render_elements};
use smithay::backend::renderer::gles::{GlesError, GlesRenderbuffer, GlesRenderer, ffi};
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Offscreen};
use smithay::desktop::PopupManager;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size};
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_types::Rect;

use crate::Error;
use crate::output::{VirtualOutput, to_i32};

mod gpu;
mod x11_surface;

use x11_surface::X11SurfaceElement;
pub(crate) use x11_surface::{
    x11_menu_element, x11_menu_origin, x11_menu_rect, x11_offset_on, x11_surface_corner,
    x11_surface_origin, x11_surface_size, x11_view, x11_window_element,
};

/// The EGL device the renderer draws on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Device {
    /// Mesa's software device, llvmpipe: the same result on every machine and in CI, and no time
    /// taken from the GPU's games.
    #[default]
    Software,
    /// A GPU: the one whose render node is given, such as `/dev/dri/renderD128` or a link to it,
    /// or with none the primary one, which the firmware showed the boot on, else the first EGL
    /// lists (ADR-0201).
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

render_elements! {
    /// An element of a frame: part of a Wayland client's surface, cut to its window's rectangle,
    /// or to the output for a popup; or an X11 window's surface (`render/x11_surface.rs`).
    pub(crate) WindowElement<=GlesRenderer>;
    Wayland=CropRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    X11=X11SurfaceElement,
}

/// Every EGL display Yuna opened, one per device, kept until the process ends. Smithay shares one
/// display handle among the `EGLDisplay`s of a device and terminates it when the last one is
/// dropped, without a lock against another thread that is initialising the same handle for a new
/// renderer: that renderer then fails to start, or Smithay panics. Tests start and drop
/// compositors on several threads at once; the program has one, and loses nothing by keeping its
/// display.
static OPENED_DISPLAYS: Mutex<Vec<EGLDisplay>> = Mutex::new(Vec::new());

/// Opens the renderer on `device`, and reads the largest renderbuffer it allocates.
pub(crate) fn open_renderer(device: &Device) -> Result<(GlesRenderer, u32), Error> {
    let egl_device = find_device(device)?;
    // SAFETY: Smithay keeps a registry of the EGL displays it opens, so that two `EGLDisplay`s
    // on one device share one handle, and the last one dropped terminates it; Yuna keeps one of
    // them for ever (`OPENED_DISPLAYS`). That holds as long as no code outside Smithay opens EGL
    // displays in this process, and Yuna has no other EGL user.
    let display = unsafe { EGLDisplay::new(egl_device) }
        .map_err(|e| Error::Renderer(format!("cannot open the EGL display: {e}")))?;
    keep_display(&display);
    let context = EGLContext::new(&display)
        .map_err(|e| Error::Renderer(format!("cannot create an EGL context: {e}")))?;
    // SAFETY: the context was created just above on this thread and is current on no other. The
    // renderer never leaves this thread: the `Compositor` that owns it holds calloop's event loop,
    // which is not `Send`.
    let mut renderer = unsafe { GlesRenderer::new(context) }
        .map_err(|e| Error::Renderer(format!("cannot start the GLES renderer: {e}")))?;
    // Yuna asks for none: the driver's default, read so that a frame's log can be weighed
    // against a game's (ADR-0135, ADR-0155). None when EGL cannot tell.
    let priority = renderer.egl_context().get_context_priority();
    tracing::info!(?priority, "the renderer's GPU priority");
    let max_size = max_renderbuffer_size(&mut renderer)?;
    Ok((renderer, max_size))
}

/// Keeps `display` until the process ends, unless a display kept already shares its handle: a
/// device's later displays get the kept one's handle from Smithay, so the list holds one per
/// device.
fn keep_display(display: &EGLDisplay) {
    let mut kept = OPENED_DISPLAYS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let handle = display.get_display_handle();
    if !kept
        .iter()
        .any(|other| Arc::ptr_eq(&other.get_display_handle(), &handle))
    {
        kept.push(display.clone());
    }
}

fn find_device(device: &Device) -> Result<EGLDevice, Error> {
    let devices = EGLDevice::enumerate()
        .map_err(|e| Error::Renderer(format!("cannot list the EGL devices: {e}")))?;
    match device {
        Device::Software => devices
            .into_iter()
            .find(EGLDevice::is_software)
            .ok_or_else(|| {
                Error::Renderer(
                    "no software EGL device: is Mesa's llvmpipe installed, and \
                 __EGL_VENDOR_LIBRARY_FILENAMES pointing at Mesa?"
                        .to_owned(),
                )
            }),
        Device::Gpu(asked) => find_gpu(devices, asked.as_deref()),
    }
}

/// The GPU among `devices` to draw on: the one whose render node is `asked`, or the primary one
/// (ADR-0201). The node and how it was chosen go to the log.
fn find_gpu(
    devices: impl Iterator<Item = EGLDevice>,
    asked: Option<&Path>,
) -> Result<EGLDevice, Error> {
    let mut gpus: Vec<(EGLDevice, PathBuf)> = devices
        .filter(|device| !device.is_software())
        .filter_map(|device| {
            let node = device.render_device_path().ok()?;
            Some((device, node))
        })
        .collect();
    let nodes: Vec<PathBuf> = gpus.iter().map(|(_, node)| node.clone()).collect();
    let (index, chosen) =
        gpu::choose(&nodes, asked, Path::new(gpu::SYS_CLASS_DRM)).map_err(Error::Renderer)?;
    let (device, node) = gpus.swap_remove(index);
    tracing::info!(node = %node.display(), ?chosen, "the renderer's GPU");
    Ok(device)
}

/// The render node of the device `renderer` draws on, such as `/dev/dri/renderD128`; refused for
/// the software device, which has none.
pub(crate) fn render_node(renderer: &GlesRenderer) -> Result<PathBuf, Error> {
    EGLDevice::device_for_display(renderer.egl_context().display())
        .and_then(|device| device.render_device_path())
        .map_err(|e| Error::Renderer(format!("no render node: {e}")))
}

/// `GL_MAX_RENDERBUFFER_SIZE`: the widest and tallest output the renderer can draw.
fn max_renderbuffer_size(renderer: &mut GlesRenderer) -> Result<u32, Error> {
    let size = renderer
        .with_context(|gl| {
            let mut size: ffi::types::GLint = 0;
            // SAFETY: `with_context` made the renderer's context current; `GetIntegerv` with this
            // name writes one integer to the pointer, which points at `size`, alive for the call.
            unsafe { gl.GetIntegerv(ffi::MAX_RENDERBUFFER_SIZE, &mut size) };
            size
        })
        .map_err(|e| Error::Renderer(format!("cannot query the renderer: {e}")))?;
    u32::try_from(size)
        .ok()
        .filter(|&size| size > 0)
        .ok_or_else(|| Error::Renderer(format!("the renderer reports a size limit of {size}")))
}

/// Allocates an output's buffer: `Abgr8888` at its physical size.
pub(crate) fn create_buffer(
    renderer: &mut GlesRenderer,
    width: u32,
    height: u32,
) -> Result<GlesRenderbuffer, Error> {
    let size: Size<i32, Buffer> = (to_i32(width), to_i32(height)).into();
    renderer
        .create_buffer(DrmFourcc::Abgr8888, size)
        .map_err(|e| Error::Renderer(format!("cannot allocate an output's buffer: {e}")))
}

/// A window's elements on an output, front to back: its surface tree with the window
/// geometry's top-left corner at `rect`'s, cut to `rect`, drawn at opacity `alpha`, from 0 to 1.
///
/// The surface is placed on whole pixels. Where the geometry's offset in its surface is not a
/// whole number of pixels (13 logical units at scale 1.5 are 19.5 pixels), the offset is rounded
/// up: the geometry's corner lands on the rectangle's corner or up to a pixel before it, so that
/// the crop takes a sliver of content rather than show the margin, a toolkit's shadow. The far
/// edges may then show up to a pixel of margin, cut by the crop at the rectangle.
///
/// A surface whose buffer, through its viewport, maps one buffer pixel to one physical pixel, as
/// a client following its fractional scale draws it (`scale.rs`), is then copied pixel for pixel:
/// no edge blends.
pub(crate) fn window_elements(
    renderer: &mut GlesRenderer,
    surface: &WlSurface,
    geometry: Rectangle<i32, Logical>,
    rect: Rect,
    alpha: f32,
    output: &VirtualOutput,
) -> Vec<WindowElement> {
    let scale = output.mode.scale().get();
    let crop = window_pixels(rect, output);
    let offset: Point<i32, Physical> = (
        (f64::from(geometry.loc.x) * scale).ceil() as i32,
        (f64::from(geometry.loc.y) * scale).ceil() as i32,
    )
        .into();
    render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
        renderer,
        surface,
        crop.loc - offset,
        scale,
        alpha,
        Kind::Unspecified,
    )
    .into_iter()
    .filter_map(|element| CropRenderElement::from_element(element, scale, crop))
    .map(WindowElement::Wayland)
    .collect()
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

/// The elements of the popups of the window whose toplevel surface is `toplevel` and whose
/// rectangle is `rect`, front to back, at the window's opacity `alpha`. Each popup's window
/// geometry has its top-left corner at its place relative to the window's, rounded to the nearest
/// pixel; its offset in its surface is rounded up, as a window's is. Popups are cut to the output,
/// not to the window: a menu may overflow its window.
pub(crate) fn popup_elements(
    renderer: &mut GlesRenderer,
    toplevel: &WlSurface,
    rect: Rect,
    alpha: f32,
    output: &VirtualOutput,
) -> Vec<WindowElement> {
    let scale = output.mode.scale().get();
    let crop =
        Rectangle::from_size((to_i32(output.mode.width()), to_i32(output.mode.height())).into());
    let mut elements = Vec::new();
    for (popup, at) in PopupManager::popups_for_surface(toplevel) {
        elements.extend(
            render_elements_from_surface_tree::<_, WaylandSurfaceRenderElement<GlesRenderer>>(
                renderer,
                popup.wl_surface(),
                popup_surface_corner(rect, at, popup.geometry(), output),
                scale,
                alpha,
                Kind::Unspecified,
            )
            .into_iter()
            .filter_map(|element| CropRenderElement::from_element(element, scale, crop))
            .map(WindowElement::Wayland),
        );
    }
    elements
}

/// Where on `output`, in its pixels, a popup's surface has its corner: the popup's window geometry,
/// `geometry` in its surface, is `at` from the corner of its window, whose rectangle is `rect`
/// ([`popup_elements`]).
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

/// Draws what changed of `output`'s elements, given front to back, and waits until the drawing
/// is done. Returns how many rectangles were damaged, or `None` when nothing was.
pub(crate) fn draw(
    renderer: &mut GlesRenderer,
    output: &mut VirtualOutput,
    elements: &[WindowElement],
) -> Result<Option<usize>, Error> {
    let id = output.id.0;
    let mut target = renderer
        .bind(&mut output.buffer)
        .map_err(|e| Error::Renderer(format!("cannot bind output {id}'s buffer: {e}")))?;
    // One buffer, drawn again each frame: it holds the last frame, one frame old.
    let age = usize::from(output.drawn_once);
    let result = output
        .damage
        .render_output(renderer, &mut target, age, elements, BACKGROUND)
        .map_err(|e| Error::Renderer(format!("cannot draw output {id}: {e}")))?;
    let Some(damage) = result.damage else {
        return Ok(None);
    };
    let damaged = damage.len();
    // The presentation time depends on when the drawing ends, not when it was sent.
    if result.sync.wait().is_err() {
        tracing::warn!(output = id, "waiting for a frame's drawing was interrupted");
    }
    output.drawn_once = true;
    Ok(Some(damaged))
}

/// The pixels of `region` of `output`'s last frame, as bytes R, G, B, A, row by row from the top.
pub(crate) fn read_pixels(
    renderer: &mut GlesRenderer,
    output: &mut VirtualOutput,
    region: Rectangle<i32, Physical>,
) -> Result<Vec<u8>, Error> {
    let read = |e: GlesError| Error::Renderer(format!("cannot read output {}: {e}", output.id.0));
    let target = renderer.bind(&mut output.buffer).map_err(read)?;
    let region: Rectangle<i32, Buffer> = Rectangle::new(
        (region.loc.x, region.loc.y).into(),
        (region.size.w, region.size.h).into(),
    );
    let mapping = renderer
        .copy_framebuffer(&target, region, DrmFourcc::Abgr8888)
        .map_err(read)?;
    let pixels = renderer.map_texture(&mapping).map_err(read)?.to_vec();
    Ok(pixels)
}
