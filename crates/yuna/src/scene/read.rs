//! Reads what an output shows into a [`Picture`]: the windows of its frame, their surfaces'
//! buffers as Smithay holds them, their popups and their X11 menus, each where `render.rs` says;
//! and names their buffers, as the renderer finds its textures by them:
//!
//! - **a surface's shared memory** is copied by Yuna: the name is of that copy, one a surface, kept
//!   while the surface has shared memory of the same size and format, whichever `wl_buffer` its
//!   client draws in. One texture a surface then, and only what changed copied to it (ADR-0208);
//! - **a dmabuf** is read where it lies: the name is of the `wl_buffer`, for its life, whichever
//!   surfaces show it. The renderer holds it imported only while one does (ADR-0210).

use std::collections::HashMap;
use std::sync::PoisonError;

use drm_fourcc::DrmFourcc;
use smithay::backend::renderer::gles::GlesTexture;
use smithay::backend::renderer::utils::{
    Buffer as HeldBuffer, CommitCounter, RendererSurfaceState, RendererSurfaceStateUserData,
    with_renderer_surface_state,
};
use smithay::backend::renderer::{ContextId, Renderer, buffer_dimensions, buffer_has_alpha};
use smithay::desktop::PopupManager;
use smithay::utils::{Buffer, Logical, Rectangle, Transform as ClientTransform};
use smithay::wayland::compositor::{
    SurfaceData, TraversalAction, with_states, with_surface_tree_downward,
};
use smithay::wayland::dmabuf::get_dmabuf;
use smithay::wayland::shm::{shm_format_to_fourcc, with_buffer_contents};
use wayland_server::Resource;
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_buffer::WlBuffer;
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_motion::Drawn;
use yuna_scene::{BufferSize, NewBuffer, Owner, Placement};
use yuna_types::{
    BufferId, BufferRect, BufferSourceRect, ClientId, DeviceId, Point, Rect, Size, SurfaceId,
    Transform,
};

use super::copies::{Copies, SharedMemory, ShownDmabuf};
use super::picture::{
    Bounds, GroupKey, Picture, Place, ShownGroup, ShownSurface, popup_place, whole_of,
};
use crate::output::VirtualOutput;
use crate::render::{self, SessionRenderer};
use crate::state::{State, client_number};
use crate::xwayland::ShownMenus;

/// What names surfaces and buffers for the scene, and follows their contents.
#[derive(Debug, Default)]
pub(super) struct Reader {
    /// Each surface read and not destroyed.
    surfaces: HashMap<ObjectId, ReadSurface>,
    /// Each dmabuf read and not destroyed: it keeps its name for its life, so that the surfaces
    /// that show one share its import.
    dmabufs: HashMap<ObjectId, ReadBuffer>,
    /// What the renderer reads for each name, until nothing draws it.
    copies: Copies,
    /// The names of shared memory that no surface has any more, which the scene may still draw.
    ended: Vec<BufferId>,
    /// The last names given: they grow and are never reused.
    last_surface: u64,
    last_buffer: u64,
    /// Which buffers the renderer draws.
    drawable: Drawable,
    /// The size of a buffer the last frame read shows without, larger than the renderer draws.
    too_large: Option<BufferSize>,
}

/// Which clients' buffers a renderer draws: a surface that holds another shows nothing.
#[derive(Debug, Default)]
enum Drawable {
    #[default]
    None,
    /// Those GLES imported, in this context.
    Imported(ContextId<GlesTexture>),
    /// Any whose sides are no longer than this, with Vulkan; dmabufs are for `device`.
    UpTo { longest_side: u32, device: DeviceId },
}

/// A surface as last read.
#[derive(Debug)]
struct ReadSurface {
    id: SurfaceId,
    /// Its content's generation, 0 before its first: it never goes back, whatever nodes show it.
    generation: u64,
    /// The buffer of that content, by its client's object, and Smithay's count of its damage.
    content: Option<(ObjectId, ReadBuffer, CommitCounter)>,
    /// Its shared memory, as Yuna's copy of it is named, since it last had none.
    shared: Option<ReadBuffer>,
}

/// A client's buffer.
#[derive(Debug, Clone, Copy)]
struct ReadBuffer {
    new: NewBuffer,
    /// Whether its format has alpha.
    alpha: bool,
    /// Its format, for shared memory.
    shm_format: Option<DrmFourcc>,
}

/// A surface's content at this frame.
struct ReadContent {
    id: SurfaceId,
    buffer: ReadBuffer,
    generation: u64,
    damaged_since: u64,
    damage: std::ops::Range<usize>,
}

impl Reader {
    /// Whether every surface and dmabuf it names still exists, `is_alive` telling whether an object
    /// does: a name kept past its object's life would be kept for ever.
    pub(super) fn names_only_live(&self, is_alive: impl Fn(&ObjectId) -> bool) -> bool {
        self.surfaces
            .keys()
            .chain(self.dmabufs.keys())
            .all(is_alive)
    }

    pub(super) fn surface_destroyed(&mut self, surface: &WlSurface) {
        if let Some(read) = self.surfaces.remove(&surface.id()) {
            self.ended.extend(read.shared.map(|shared| shared.new.id));
        }
    }

    /// Forgets the content of `surface`, whose client took its buffer away: Yuna's copy of it goes.
    /// Its generation stays, which a later content grows from.
    pub(super) fn surface_emptied(&mut self, surface: &WlSurface) {
        if let Some(read) = self.surfaces.get_mut(&surface.id()) {
            read.content = None;
            let shared = read.shared.take();
            self.ended.extend(shared.map(|shared| shared.new.id));
        }
    }

    pub(super) fn buffer_destroyed(&mut self, buffer: &WlBuffer) {
        self.dmabufs.remove(&buffer.id());
    }

    /// The size of a buffer the last frame read shows without, larger than the renderer draws.
    pub(super) fn too_large(&self) -> Option<BufferSize> {
        self.too_large
    }

    /// What the renderer reads the clients' buffers from.
    pub(super) fn copies(&mut self) -> &mut Copies {
        &mut self.copies
    }

    /// Forgets the names of shared memory that ended and that nothing draws, `is_drawn` says, and
    /// the dmabufs nothing shows or whose clients got them back, and gives each to `forget`. A
    /// dmabuf alone may come back.
    pub(super) fn forget_ended(
        &mut self,
        is_drawn: impl Fn(BufferId) -> bool,
        mut forget: impl FnMut(BufferId),
    ) {
        let copies = &mut self.copies;
        copies.forget_hidden(&is_drawn, holds, &mut forget);
        self.ended.retain(|&name| {
            let drawn = is_drawn(name);
            if !drawn {
                copies.forget(name);
                forget(name);
            }
            drawn
        });
    }

    /// Writes in `picture`, empty, what `output` shows: `shown`, its frame's windows, bottom to
    /// top, and its X11 menus. `surfaces` gets the surface of each of the picture's, in order.
    pub(super) fn read(
        &mut self,
        state: &State,
        output: &VirtualOutput,
        (shown, menus): (&[Drawn], &ShownMenus),
        picture: &mut Picture,
        surfaces: &mut Vec<WlSurface>,
    ) {
        self.drawable = match &state.renderer {
            SessionRenderer::Gles(renderer) => Drawable::Imported(renderer.context_id()),
            SessionRenderer::Vulkan(renderer) => Drawable::UpTo {
                longest_side: renderer.longest_side(),
                device: state.dmabuf_offer.device,
            },
        };
        self.too_large = None;
        for drawn in shown {
            let Some(toplevel) = state
                .windows
                .get(&drawn.window)
                .and_then(|id| state.toplevels.get(id))
            else {
                continue;
            };
            let opacity = drawn.alpha as f32;
            let window = GroupKey::Window(drawn.window);
            let place = window_place(drawn.rect, output);
            let start = picture.surfaces.len();
            if let Some(x11) = toplevel.x11() {
                let offset = state.x11.geometry_offset(x11);
                let at = Point {
                    x: -f64::from(offset.x) / x11.scale,
                    y: -f64::from(offset.y) / x11.scale,
                };
                self.read_x11(&x11.surface, at, x11.scale, picture, surfaces);
                push_group(picture, start, window, &x11.surface, place, opacity);
                let corner = render::x11_surface_corner(offset, drawn.rect, x11.scale, output);
                for menu in menus.with(drawn.window).iter().rev() {
                    let corner = render::x11_offset_on(corner, menu.offset, x11.scale, output);
                    let corner = (corner.x, corner.y);
                    self.read_menu(
                        &menu.surface,
                        (corner, x11.scale, opacity),
                        output,
                        picture,
                        surfaces,
                    );
                }
                continue;
            }
            let root = toplevel.wl_surface();
            let geometry = toplevel.geometry.loc;
            self.read_tree(root, picture, surfaces);
            // In floats: a client may put a subsurface, and so its geometry, at `i32::MIN`.
            let margin = Point {
                x: -f64::from(geometry.x),
                y: -f64::from(geometry.y),
            };
            move_by(picture, start, margin);
            push_group(picture, start, window, root, place, opacity);
            // Smithay gives them front to back.
            let popups: Vec<_> = PopupManager::popups_for_surface(root).collect();
            for (popup, at) in popups.iter().rev() {
                let start = picture.surfaces.len();
                let surface = popup.wl_surface();
                let bounds = self.read_tree(surface, picture, surfaces);
                let corner =
                    render::popup_surface_corner(drawn.rect, *at, popup.geometry(), output);
                let (place, at) = popup_place((corner.x, corner.y), bounds, output.mode.scale());
                move_by(picture, start, at);
                self.push_popup(picture, start, surface, place, opacity);
            }
        }
        for lone in menus.lone.iter().rev() {
            let corner = (lone.corner.x, lone.corner.y);
            self.read_menu(
                &lone.surface,
                (corner, lone.x11_scale, 1.0),
                output,
                picture,
                surfaces,
            );
        }
    }

    /// Adds an X11 menu, its surface's corner on the output's pixel `corner`, at XWayland's scale
    /// and its opacity.
    fn read_menu(
        &mut self,
        surface: &WlSurface,
        (corner, x11_scale, opacity): ((i32, i32), f64, f32),
        output: &VirtualOutput,
        picture: &mut Picture,
        surfaces: &mut Vec<WlSurface>,
    ) {
        let start = picture.surfaces.len();
        self.read_x11(surface, Point::default(), x11_scale, picture, surfaces);
        let Some(size) = picture.surfaces.get(start).map(|shown| shown.place.size) else {
            return;
        };
        let bounds = Bounds::default().and((0, 0), (size.w.ceil() as i32, size.h.ceil() as i32));
        let (place, _) = popup_place(corner, bounds, output.mode.scale());
        self.push_popup(picture, start, surface, place, opacity);
    }

    /// Makes a popup's group of the surfaces from `start`, those of `root`'s tree.
    fn push_popup(
        &self,
        picture: &mut Picture,
        start: usize,
        root: &WlSurface,
        place: Place,
        opacity: f32,
    ) {
        if let Some(read) = self.surfaces.get(&root.id()) {
            push_group(
                picture,
                start,
                GroupKey::Popup(read.id),
                root,
                place,
                opacity,
            );
        }
    }

    /// Adds the surfaces of `root`'s tree, back to front, each at its offset from the root
    /// surface's corner, and returns the box that holds them.
    fn read_tree(
        &mut self,
        root: &WlSurface,
        picture: &mut Picture,
        surfaces: &mut Vec<WlSurface>,
    ) -> Bounds {
        let start = picture.surfaces.len();
        let mut bounds = Bounds::default();
        // The tree Smithay's elements are made from: a surface without a buffer hides its children.
        with_surface_tree_downward(
            root,
            (0, 0),
            |_, states, at| match offset_in(states, *at) {
                Some(at) => TraversalAction::DoChildren(at),
                None => TraversalAction::SkipChildren,
            },
            |surface, states, at| {
                let Some(at) = offset_in(states, *at) else {
                    return;
                };
                if let Some(shown) = self.read_surface(surface, states, at, picture) {
                    let size = (shown.place.size.w as i32, shown.place.size.h as i32);
                    bounds = bounds.and(at, size);
                    let placement = if surface == root {
                        Placement::Root
                    } else {
                        Placement::Edges
                    };
                    picture.surfaces.push(ShownSurface { placement, ..shown });
                    surfaces.push(surface.clone());
                }
            },
            |_, _, _| true,
        );
        // Smithay walks front to back.
        picture.surfaces[start..].reverse();
        surfaces[start..].reverse();
        bounds
    }

    /// A Wayland surface at `at`, if it has a buffer.
    fn read_surface(
        &mut self,
        surface: &WlSurface,
        states: &SurfaceData,
        at: (i32, i32),
        picture: &mut Picture,
    ) -> Option<ShownSurface> {
        let data = states
            .data_map
            .get::<RendererSurfaceStateUserData>()?
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let view = data.view()?;
        let content = self.read_content(surface, &data, picture)?;
        let size = content.buffer.new.size;
        // The way back from the surface to the buffer. Smithay's own elements take a quarter turn
        // the other way round, and show another part of the buffer (`check.rs`).
        let source = view.src.to_buffer(
            f64::from(data.buffer_scale()),
            data.buffer_transform().invert(),
            &data.buffer_size()?.to_f64(),
        );
        let opaque = picture.opaque.len();
        picture.opaque.extend(
            data.opaque_regions()
                .unwrap_or(&[])
                .iter()
                .map(logical_rect),
        );
        Some(ShownSurface {
            id: content.id,
            place: Place {
                corner: Point {
                    x: f64::from(at.0),
                    y: f64::from(at.1),
                },
                size: Size {
                    w: f64::from(view.dst.w),
                    h: f64::from(view.dst.h),
                },
            },
            placement: Placement::Edges,
            source: part_of(source, size)?,
            transform: onto_surface(data.buffer_transform()),
            opaque: opaque..picture.opaque.len(),
            buffer: content.buffer.new,
            generation: content.generation,
            damaged_since: content.damaged_since,
            damage: content.damage,
        })
    }

    /// Adds an X11 window's surface at `at`, if it has a buffer: its size in X11 pixels, which
    /// `x11_scale` divides, its buffer's scale and transform ignored, as the GLES path draws it
    /// (`render/x11_surface.rs`).
    fn read_x11(
        &mut self,
        surface: &WlSurface,
        at: Point,
        x11_scale: f64,
        picture: &mut Picture,
        surfaces: &mut Vec<WlSurface>,
    ) {
        let shown = with_states(surface, |states| {
            let content = {
                let data = states
                    .data_map
                    .get::<RendererSurfaceStateUserData>()?
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                self.read_content(surface, &data, picture)?
            };
            let buffer = content.buffer.new.size;
            let texels = (
                i32::try_from(buffer.width).ok()?,
                i32::try_from(buffer.height).ok()?,
            );
            let (source, pixels) = render::x11_view(states, texels.into(), x11_scale);
            let size = Size {
                w: f64::from(pixels.w.max(0)) / x11_scale,
                h: f64::from(pixels.h.max(0)) / x11_scale,
            };
            let opaque = picture.opaque.len();
            if !content.buffer.alpha {
                picture.opaque.push(Rect::new(0.0, 0.0, size.w, size.h));
            }
            Some(ShownSurface {
                id: content.id,
                place: Place { corner: at, size },
                placement: Placement::X11,
                source: part_of(source, buffer)?,
                transform: Transform::Normal,
                opaque: opaque..picture.opaque.len(),
                buffer: content.buffer.new,
                generation: content.generation,
                damaged_since: content.damaged_since,
                damage: content.damage,
            })
        });
        if let Some(shown) = shown {
            picture.surfaces.push(shown);
            surfaces.push(surface.clone());
        }
    }

    /// `surface`'s buffer and content, and what changed in it since it was last read. None without
    /// a buffer, or for one the renderer does not draw.
    fn read_content(
        &mut self,
        surface: &WlSurface,
        data: &RendererSurfaceState,
        picture: &mut Picture,
    ) -> Option<ReadContent> {
        if let Drawable::Imported(context) = &self.drawable {
            data.texture::<GlesTexture>(context.clone())?;
        }
        let held = data.buffer()?;
        let now = data.current_commit();
        let object = held.id();
        let read = self.surfaces.entry(surface.id()).or_insert_with(|| {
            self.last_surface += 1;
            ReadSurface {
                id: SurfaceId(self.last_surface),
                generation: 0,
                content: None,
                shared: None,
            }
        });
        let (last_buffer, seen) = match &read.content {
            Some((last, buffer, seen)) => ((*last == object).then_some(*buffer), Some(*seen)),
            None => (None, None),
        };
        let buffer = match last_buffer {
            Some(buffer) => buffer,
            None => {
                let shared = read.shared;
                self.read_buffer(surface, held, shared)?
            }
        };
        if let Drawable::UpTo { device, .. } = self.drawable
            && buffer.shm_format.is_none()
        {
            self.copies.show(buffer.new.id, surface, || {
                Some(ShownDmabuf {
                    dmabuf: get_dmabuf(held).ok()?.clone(),
                    device,
                    owner: owner_of(surface),
                    // The protocol's object alone: Smithay's `Buffer` held would keep it from its
                    // client.
                    buffer: WlBuffer::clone(held),
                    surfaces: HashMap::from([(surface.id(), surface.clone())]),
                })
            });
        }
        let read = self.surfaces.get_mut(&surface.id())?;
        let damage = picture.damage.len();
        let damaged_since = read.generation;
        if last_buffer.is_none() || seen != Some(now) {
            read.generation += 1;
            let size = buffer.new.size;
            let changed = data.damage_since(seen);
            if onto_surface(data.buffer_transform()).swaps_axes() && !changed.is_empty() {
                // Smithay turns the damage a client gives on its surface the wrong way round, and
                // mixes it with what it gives on its buffer: where it lies is not known.
                picture.damage.push(whole_of(size));
            } else {
                picture.damage.extend(
                    changed
                        .into_iter()
                        .filter_map(|rect| changed_in(rect, size)),
                );
            }
            read.content = Some((object, buffer, now));
        }
        Some(ReadContent {
            id: read.id,
            buffer,
            generation: read.generation,
            damaged_since,
            damage: damage..picture.damage.len(),
        })
    }

    /// The buffer `held`, newly `surface`'s, whose shared memory was `shared` until then: named as
    /// this module says. None if its size is not known, or if the renderer does not draw it.
    fn read_buffer(
        &mut self,
        surface: &WlSurface,
        held: &WlBuffer,
        shared: Option<ReadBuffer>,
    ) -> Option<ReadBuffer> {
        let known = self.dmabufs.get(&held.id()).copied();
        let size = buffer_dimensions(held)?;
        let size = BufferSize {
            width: u32::try_from(size.w).ok().filter(|&side| side > 0)?,
            height: u32::try_from(size.h).ok().filter(|&side| side > 0)?,
        };
        let format = with_buffer_contents(held, |_, _, data| shm_format_to_fourcc(data.format))
            .ok()
            .flatten();
        if let Drawable::UpTo { longest_side, .. } = self.drawable
            && size.width.max(size.height) > longest_side
        {
            self.too_large = Some(size);
            return None;
        }
        let same = |last: &ReadBuffer| last.new.size == size && last.shm_format == format;
        let buffer = match known.or(shared.filter(|last| format.is_some() && same(last))) {
            Some(named) => named,
            None => {
                self.last_buffer += 1;
                ReadBuffer {
                    new: NewBuffer {
                        id: BufferId(self.last_buffer),
                        size,
                        bytes: crate::dmabuf::plane_bytes(held).unwrap_or_else(|| {
                            // Yuna's own copy of shared memory, 4 bytes a pixel.
                            u64::from(size.width) * u64::from(size.height) * 4
                        }),
                    },
                    alpha: buffer_has_alpha(held).unwrap_or(true),
                    shm_format: format,
                }
            }
        };
        let name = buffer.new.id;
        self.ended
            .extend(shared.map(|last| last.new.id).filter(|&last| last != name));
        if let Some(read) = self.surfaces.get_mut(&surface.id()) {
            read.shared = format.map(|_| buffer);
        }
        if let Some(format) = format {
            let content = SharedMemory {
                buffer: held.clone(),
                format,
                owner: owner_of(surface),
            };
            self.copies.set(name, content);
        } else if held.is_alive() {
            // One its client destroyed while its surface shows it is never told destroyed again:
            // its name is kept by the surface alone.
            self.dmabufs.insert(held.id(), buffer);
        }
        Some(buffer)
    }
}

/// Whether `buffer` is the one `surface` shows now, not given back to its client.
fn holds(surface: &WlSurface, buffer: &WlBuffer) -> bool {
    with_renderer_surface_state(surface, |state| {
        state.buffer().is_some_and(|held| **held == *buffer)
    })
    .unwrap_or(false)
}

/// Clients' buffers held: none is released to its client before this is dropped.
#[derive(Debug)]
pub(super) struct HeldBuffers {
    _buffers: Vec<HeldBuffer>,
}

impl HeldBuffers {
    /// The dmabufs `surfaces` show now.
    pub(super) fn dmabufs_of(surfaces: &[WlSurface]) -> HeldBuffers {
        HeldBuffers {
            _buffers: surfaces
                .iter()
                .filter_map(|surface| {
                    with_renderer_surface_state(surface, |state| state.buffer().cloned()).flatten()
                })
                .filter(|buffer| get_dmabuf(buffer).is_ok())
                .collect(),
        }
    }
}

/// Whom `root`'s surfaces count against. A client that left has no number: its surfaces go in this
/// round.
fn owner_of(root: &WlSurface) -> Owner {
    client_number(root).map_or(Owner::Yuna, |client| Owner::Client(ClientId(client)))
}

/// Makes a group of the surfaces from `start`, unless there is none.
fn push_group(
    picture: &mut Picture,
    start: usize,
    key: GroupKey,
    root: &WlSurface,
    place: Place,
    opacity: f32,
) {
    let end = picture.surfaces.len();
    if end > start {
        picture.groups.push(ShownGroup {
            key,
            owner: owner_of(root),
            place,
            opacity,
            surfaces: start..end,
        });
    }
}

/// Moves the surfaces from `start` by whole logical units: their places stay exact.
fn move_by(picture: &mut Picture, start: usize, by: Point) {
    for surface in &mut picture.surfaces[start..] {
        surface.place.corner.x += by.x;
        surface.place.corner.y += by.y;
    }
}

/// A window's rectangle, in the layout's coordinates, on `output`.
fn window_place(rect: Rect, output: &VirtualOutput) -> Place {
    Place {
        corner: Point {
            x: rect.x - output.rect.x,
            y: rect.y - output.rect.y,
        },
        size: rect.size(),
    }
}

/// Where a surface lies whose parent lies at `parent`, from the root surface's corner; none
/// without a buffer.
fn offset_in(states: &SurfaceData, parent: (i32, i32)) -> Option<(i32, i32)> {
    let view = states
        .data_map
        .get::<RendererSurfaceStateUserData>()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .view()?;
    Some((
        parent.0.saturating_add(view.offset.x),
        parent.1.saturating_add(view.offset.y),
    ))
}

fn logical_rect(rect: &Rectangle<i32, Logical>) -> Rect {
    Rect::new(
        f64::from(rect.loc.x),
        f64::from(rect.loc.y),
        f64::from(rect.size.w.max(0)),
        f64::from(rect.size.h.max(0)),
    )
}

/// The part `source` of a buffer of `size`, cut to it, as the scene takes it: `Some(None)` for
/// the whole buffer; `None` when nothing of the buffer is left, in the round where a client is
/// ended for it.
fn part_of(source: Rectangle<f64, Buffer>, size: BufferSize) -> Option<Option<BufferSourceRect>> {
    let whole = Rectangle::from_size((f64::from(size.width), f64::from(size.height)).into());
    if source == whole {
        return Some(None);
    }
    let cut = source
        .intersection(whole)
        .filter(|cut| cut.size.w > 0.0 && cut.size.h > 0.0)?;
    Some(Some(BufferSourceRect {
        x: cut.loc.x,
        y: cut.loc.y,
        w: cut.size.w,
        h: cut.size.h,
    }))
}

/// How a buffer whose client turned its content by `transform` is turned onto its surface: the
/// inverse ([`yuna_scene::Batch::set_buffer_transform`]).
pub(super) fn onto_surface(transform: ClientTransform) -> Transform {
    match transform {
        ClientTransform::Normal => Transform::Normal,
        ClientTransform::_90 => Transform::Rotate270,
        ClientTransform::_180 => Transform::Rotate180,
        ClientTransform::_270 => Transform::Rotate90,
        ClientTransform::Flipped => Transform::Flipped,
        ClientTransform::Flipped90 => Transform::Flipped90,
        ClientTransform::Flipped180 => Transform::Flipped180,
        ClientTransform::Flipped270 => Transform::Flipped270,
    }
}

/// A change of a buffer of `size`, cut to it; none if nothing is left.
fn changed_in(rect: Rectangle<i32, Buffer>, size: BufferSize) -> Option<BufferRect> {
    let cut = |at: i32, length: i32, side: u32| {
        let side = i64::from(side);
        let start = i64::from(at).clamp(0, side);
        let end = (i64::from(at) + i64::from(length)).clamp(start, side);
        Some((u32::try_from(start).ok()?, u32::try_from(end - start).ok()?))
    };
    let (x, width) = cut(rect.loc.x, rect.size.w, size.width)?;
    let (y, height) = cut(rect.loc.y, rect.size.h, size.height)?;
    (width > 0 && height > 0).then_some(BufferRect {
        x,
        y,
        width,
        height,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `wl_surface.set_buffer_transform` names the turn a client gave its content. Put back on its
    /// surface, each corner of the content is where it was.
    #[test]
    fn a_buffer_turned_by_its_client_is_turned_back() {
        // The turns as `yuna_scene`'s documentation gives them, on coordinates from 0 to 1.
        let turn = |transform: Transform, (a, b): (i32, i32)| match transform {
            Transform::Normal => (a, b),
            Transform::Rotate90 => (b, 1 - a),
            Transform::Rotate180 => (1 - a, 1 - b),
            Transform::Rotate270 => (1 - b, a),
            Transform::Flipped => (1 - a, b),
            Transform::Flipped90 => (b, a),
            Transform::Flipped180 => (a, 1 - b),
            Transform::Flipped270 => (1 - b, 1 - a),
        };
        for (client, same) in [
            (ClientTransform::Normal, Transform::Normal),
            (ClientTransform::_90, Transform::Rotate90),
            (ClientTransform::_180, Transform::Rotate180),
            (ClientTransform::_270, Transform::Rotate270),
            (ClientTransform::Flipped, Transform::Flipped),
            (ClientTransform::Flipped90, Transform::Flipped90),
            (ClientTransform::Flipped180, Transform::Flipped180),
            (ClientTransform::Flipped270, Transform::Flipped270),
        ] {
            for corner in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let in_buffer = turn(same, corner);
                assert_eq!(turn(onto_surface(client), in_buffer), corner, "{client:?}");
            }
        }
    }
}
