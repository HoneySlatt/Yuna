//! Drawing through GLES: Smithay's renderer on an EGL device, the elements it draws of each window,
//! and what an output is drawn into
//! ([ADR-0012](../../../../docs/adr/0012-opengl-first.md),
//! [ADR-0022](../../../../docs/adr/0022-the-headless-backend-in-yuna.md)). It is the default until
//! M2.9, which removes it with `x11_surface.rs`'s element.

#![expect(
    unsafe_code,
    reason = "EGL's display and context, the GLES renderer made on them, and one GL query"
)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use drm_fourcc::DrmFourcc;
use rustc_hash::FxHashMap;
use smithay::backend::egl::{EGLContext, EGLDevice, EGLDisplay};
use smithay::backend::renderer::damage::OutputDamageTracker;
use smithay::backend::renderer::element::surface::{
    WaylandSurfaceRenderElement, render_elements_from_surface_tree,
};
use smithay::backend::renderer::element::utils::CropRenderElement;
use smithay::backend::renderer::element::{Kind, render_elements};
use smithay::backend::renderer::gles::{GlesError, GlesRenderbuffer, GlesRenderer, ffi};
use smithay::backend::renderer::{Bind, ExportMem, Offscreen};
use smithay::desktop::PopupManager;
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size, Transform};
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_motion::Drawn;
use yuna_types::{Rect, WindowId};

use super::x11_surface::X11SurfaceElement;
use super::{
    BACKGROUND, Device, gpu, popup_surface_corner, window_pixels, x11_menu_element, x11_offset_on,
    x11_surface_corner, x11_window_element,
};
use crate::Error;
use crate::output::{OutputMode, VirtualOutput, to_i32};
use crate::shell::Toplevel;
use crate::xwayland::{ShownMenus, X11Windows};

/// What an output is drawn into.
#[derive(Debug)]
pub(crate) struct GlesTarget {
    /// `Abgr8888` at the output's physical size, its format its own, so that an output can later be
    /// HDR (ADR-0022).
    buffer: GlesRenderbuffer,
    damage: OutputDamageTracker,
    /// Whether `buffer` holds the last frame drawn, so that only damage needs drawing.
    drawn_once: bool,
}

impl GlesTarget {
    /// Makes one for an output of `mode`.
    pub(super) fn new(renderer: &mut GlesRenderer, mode: OutputMode) -> Result<GlesTarget, Error> {
        Ok(GlesTarget {
            buffer: create_buffer(renderer, mode.width(), mode.height())?,
            damage: damage_tracker(mode),
            drawn_once: false,
        })
    }

    pub(super) fn holds_a_frame(&self) -> bool {
        self.drawn_once
    }

    /// Has the next frame, of an output of `mode`, drawn whole.
    pub(super) fn draw_whole(&mut self, mode: OutputMode) {
        self.damage = damage_tracker(mode);
        self.drawn_once = false;
    }
}

fn damage_tracker(mode: OutputMode) -> OutputDamageTracker {
    let size = (to_i32(mode.width()), to_i32(mode.height()));
    OutputDamageTracker::new(size, mode.scale().get(), Transform::Normal)
}

/// The windows whose elements a frame is made of.
#[derive(Clone, Copy)]
pub(crate) struct Windows<'a> {
    pub windows: &'a FxHashMap<WindowId, ObjectId>,
    pub toplevels: &'a HashMap<ObjectId, Toplevel>,
    pub x11: &'a X11Windows,
}

/// The elements of a frame of `output`, which shows `shown`, bottom to top, and the X11 menus
/// `menus`: front to back, their clients' buffers imported.
pub(crate) fn frame_elements(
    renderer: &mut GlesRenderer,
    windows: Windows,
    output: &VirtualOutput,
    (shown, menus): (&[Drawn], &ShownMenus),
) -> Vec<WindowElement> {
    let mut elements = Vec::new();
    // Menus over no window are over every window.
    for lone in &menus.lone {
        elements.extend(x11_menu_element(
            renderer,
            &lone.surface,
            lone.corner,
            lone.x11_scale,
            1.0,
            output,
        ));
    }
    // The motion gives windows bottom to top; the renderer takes them front to back.
    for drawn in shown.iter().rev() {
        let Some(toplevel) = windows
            .windows
            .get(&drawn.window)
            .and_then(|id| windows.toplevels.get(id))
        else {
            continue;
        };
        // Within 0 and 1 already; a renderer's alpha is an `f32`.
        let alpha = drawn.alpha as f32;
        if let Some(x11) = toplevel.x11() {
            let geometry_offset = windows.x11.geometry_offset(x11);
            // A window's menus are in front of it, behind the windows over it, and go with it, as
            // popups do.
            let corner = x11_surface_corner(geometry_offset, drawn.rect, x11.scale, output);
            for menu in menus.with(drawn.window) {
                elements.extend(x11_menu_element(
                    renderer,
                    &menu.surface,
                    x11_offset_on(corner, menu.offset, x11.scale, output),
                    x11.scale,
                    alpha,
                    output,
                ));
            }
            elements.extend(x11_window_element(
                renderer,
                &x11.surface,
                geometry_offset,
                drawn.rect,
                x11.scale,
                alpha,
                output,
            ));
            continue;
        }
        // A window's popups are in front of it, behind the windows over it, and go with it.
        elements.extend(popup_elements(
            renderer,
            toplevel.wl_surface(),
            drawn.rect,
            alpha,
            output,
        ));
        elements.extend(window_elements(
            renderer,
            toplevel.wl_surface(),
            toplevel.geometry,
            drawn.rect,
            alpha,
            output,
        ));
    }
    elements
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
pub(super) fn open(device: &Device) -> Result<(GlesRenderer, u32), Error> {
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
fn window_elements(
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

/// The elements of the popups of the window whose toplevel surface is `toplevel` and whose
/// rectangle is `rect`, front to back, at the window's opacity `alpha`. Each popup's window
/// geometry has its top-left corner at its place relative to the window's, rounded to the nearest
/// pixel; its offset in its surface is rounded up, as a window's is. Popups are cut to the output,
/// not to the window: a menu may overflow its window.
fn popup_elements(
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

/// Allocates an output's buffer: `Abgr8888` at its physical size.
fn create_buffer(
    renderer: &mut GlesRenderer,
    width: u32,
    height: u32,
) -> Result<GlesRenderbuffer, Error> {
    let size: Size<i32, Buffer> = (to_i32(width), to_i32(height)).into();
    renderer
        .create_buffer(DrmFourcc::Abgr8888, size)
        .map_err(|e| Error::Renderer(format!("cannot allocate an output's buffer: {e}")))
}

/// Draws what changed of `elements`, given front to back, into output `id`'s `target`, and waits
/// until the drawing is done. Returns how many rectangles were damaged, or `None` when nothing was.
pub(crate) fn draw(
    renderer: &mut GlesRenderer,
    id: u64,
    target: &mut GlesTarget,
    elements: &[WindowElement],
) -> Result<Option<usize>, Error> {
    let mut buffer = renderer
        .bind(&mut target.buffer)
        .map_err(|e| Error::Renderer(format!("cannot bind output {id}'s buffer: {e}")))?;
    // One buffer, drawn again each frame: it holds the last frame, one frame old.
    let age = usize::from(target.drawn_once);
    let result = target
        .damage
        .render_output(renderer, &mut buffer, age, elements, BACKGROUND)
        .map_err(|e| Error::Renderer(format!("cannot draw output {id}: {e}")))?;
    let Some(damage) = result.damage else {
        return Ok(None);
    };
    let damaged = damage.len();
    // The presentation time depends on when the drawing ends, not when it was sent.
    if result.sync.wait().is_err() {
        tracing::warn!(output = id, "waiting for a frame's drawing was interrupted");
    }
    target.drawn_once = true;
    Ok(Some(damaged))
}

/// The pixels of `region` of the last frame of output `id`, drawn into `target`, as bytes R, G, B,
/// A, row by row from the top.
pub(super) fn read_pixels(
    renderer: &mut GlesRenderer,
    id: u64,
    target: &mut GlesTarget,
    region: Rectangle<i32, Physical>,
) -> Result<Vec<u8>, Error> {
    let read = |e: GlesError| Error::Renderer(format!("cannot read output {id}: {e}"));
    let buffer = renderer.bind(&mut target.buffer).map_err(read)?;
    let region: Rectangle<i32, Buffer> = Rectangle::new(
        (region.loc.x, region.loc.y).into(),
        (region.size.w, region.size.h).into(),
    );
    let mapping = renderer
        .copy_framebuffer(&buffer, region, DrmFourcc::Abgr8888)
        .map_err(read)?;
    let pixels = renderer.map_texture(&mapping).map_err(read)?.to_vec();
    Ok(pixels)
}
