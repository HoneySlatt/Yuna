//! Checks the scene's render list against the frame the GLES path drew, in the tests: whatever
//! differs fails the test, with what differs.
//!
//! At each refresh of an output:
//!
//! 1. every element Smithay drew has its entry, in the same order, at the same pixels, showing the
//!    same part of its buffer, turned the same way, at the same opacity, as opaque, and no entry is
//!    left over; each entry names what its surface holds, at its size: Yuna's copy of its shared
//!    memory by a name no other surface has, a dmabuf by a name no other buffer has; and its
//!    content's generation grows with each change; where the scene found
//!    nothing changed, what shows of Smithay's elements is what showed at the last frame;
//! 2. every pixel that changed since the output's last frame lies in the list's damage;
//! 3. a frame in which Smithay found nothing to draw gives no list, but where nodes went, slid off
//!    the output or moved in the stack, all behind opaque ones: the scene draws the old place of a
//!    node it no longer draws again without looking whether it showed.
//!
//! The scene's damage is not compared with Smithay's rectangle by rectangle: Smithay also draws
//! again what only slid in the stack, and joins rectangles, where the scene does not. So damage that
//! is too large passes: drawn for nothing, never wrong.
//!
//! Smithay and the scene differ in four places, where the scene is right:
//!
//! - a subsurface whose edge falls, on the output, on an exact half pixel left of or above its
//!   corner is a pixel larger in Smithay, which rounds away from zero, and the scene up (ADR-0187):
//!   what a subsurface that starts on the output's edge or before it shows of its buffer is
//!   compared to a pixel;
//! - an opaque region whose edges fall between pixels: the scene rounds it inward and keeps eight
//!   rectangles, Smithay rounds it to the nearest and keeps all. What the scene calls opaque must
//!   be so for Smithay; the reverse is asked only where the client tells its whole surface opaque;
//! - an opaque region that changed without damage: nothing changes on screen, and the scene may
//!   draw its box again, or find nothing changed where Smithay hides more or less behind it. What
//!   shows, and what the scene draws where Smithay draws nothing, are not compared then;
//! - a buffer turned by a quarter, flipped or not, and shown in part: Smithay takes the turn the
//!   other way round to find the part, and shows the opposite one, turned by half in the buffer.
//!   It is compared so.
//!
//! A frame is not checked, nor the next one's damage, the last frames differing, when it shows:
//!
//! - a surface farther than [`FAR`] from its window's corner, which the GLES path places wrongly,
//!   its pixels saturating at 32 bits, and the scene rightly;
//! - a node past one of the scene's bounds, which Smithay draws and the scene does not.

use std::collections::HashMap;

use smithay::backend::renderer::element::{Element, Id};
use smithay::backend::renderer::utils::{CommitCounter, with_renderer_surface_state};
use smithay::backend::renderer::{buffer_dimensions, buffer_has_alpha};
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle};
use smithay::wayland::dmabuf::get_dmabuf;
use wayland_server::Resource;
use wayland_server::backend::ObjectId;
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_scene::{Content, Damage, Entry, Latch, NodeId, Placement, RenderList};
use yuna_types::{BufferId, OutputId, PixelRect, Transform};

use super::read::onto_surface;
use super::tree::OutputTree;
use crate::Error;
use crate::output::{VirtualOutput, to_i32};
use crate::render::SessionRenderer;
use crate::render::gles::WindowElement;

/// How far apart the same part of a buffer may be, in its pixels: the two paths divide in a
/// different order.
const SOURCE_SLACK: f64 = 1e-3;
/// How far apart the same opacity may be.
const OPACITY_SLACK: f32 = 1e-6;

/// How far from its window's corner a surface may lie, in pixels, for the GLES path to place it.
const FAR: f64 = (1 << 30) as f64;

/// The last frame drawn on each output, and what the lists named.
#[derive(Debug, Default)]
pub(super) struct FrameCheck {
    drawn: HashMap<OutputId, Image>,
    /// What showed of Smithay's elements at each output's last frame.
    showing: HashMap<OutputId, Vec<Showing>>,
    /// The nodes of each output's last list.
    listed: HashMap<OutputId, Vec<NodeId>>,
    /// What the client of each surface told opaque, at each output's last frame.
    told_opaque: HashMap<OutputId, HashMap<Id, ToldOpaque>>,
    contents: Contents,
}

/// What a frame shows, and what the check needs of the feed that wrote its list.
pub(super) struct Checked<'a> {
    pub tree: &'a OutputTree,
    /// The surfaces of the picture fed, in its order.
    pub surfaces: &'a [WlSurface],
    /// Whether a node of it is past one of the scene's bounds.
    pub past_bounds: bool,
}

/// An output's pixels, 4 bytes each, row by row from the top.
#[derive(Debug)]
struct Image {
    width: usize,
    bytes: Vec<u8>,
}

/// An element of Smithay's on an output.
#[derive(Debug)]
struct Drawn {
    surface: Id,
    shown: Shown,
    /// Its opaque pixels.
    opaque: Vec<Rectangle<i32, Physical>>,
    told_opaque: ToldOpaque,
}

/// What a client tells of its surface.
#[derive(Debug, Clone, Default, PartialEq)]
struct ToldOpaque {
    /// Its opaque rectangles, in logical units from its corner.
    regions: Vec<Rectangle<i32, Logical>>,
    /// Whether one of them is all of it.
    whole: bool,
}

/// What shows of an element: the pixels no opaque one in front covers.
#[derive(Debug)]
struct Showing {
    surface: Id,
    pixels: Vec<Rectangle<i32, Physical>>,
    /// The box that holds them, and what it shows.
    shown: Shown,
}

/// What a surface shows on an output.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    /// Its pixels there.
    pixels: Rectangle<i32, Physical>,
    /// The part of its buffer over them.
    source: Rectangle<f64, Buffer>,
    transform: Transform,
    opacity: f32,
    /// How far from `source` Smithay's may be, in the buffer's pixels along each axis.
    slack: (f64, f64),
}

impl FrameCheck {
    pub(super) fn output_removed(&mut self, output: OutputId) {
        self.drawn.remove(&output);
        self.showing.remove(&output);
        self.listed.remove(&output);
        self.told_opaque.remove(&output);
    }

    /// Checks `latch`, what the view of `checked`'s tree gave, against `elements`, Smithay's, front
    /// to back, and `drawing`, what drawing them on `output` gave.
    pub(super) fn check(
        &mut self,
        renderer: &mut SessionRenderer,
        output: &mut VirtualOutput,
        checked: &Checked,
        latch: &Latch,
        elements: &[WindowElement],
        drawing: &Result<Option<usize>, Error>,
    ) {
        let list = match latch {
            Latch::List(list) => Some(list),
            Latch::Unchanged => None,
            Latch::Busy => panic!("a list of output {} never came back", output.id.0),
        };
        let node_left = list.is_some_and(|list| self.node_left(output.id, list));
        let far = FAR / output.mode.scale().get();
        let is_far = checked.tree.surfaces().any(|(shown, _)| {
            let corner = shown.place.corner;
            corner.x.abs() >= far || corner.y.abs() >= far
        });
        if is_far || checked.past_bounds {
            self.drawn.remove(&output.id);
            self.showing.remove(&output.id);
            self.told_opaque.remove(&output.id);
            return;
        }
        let elements = drawn_on(output, checked, elements);
        let showing = showing(&elements);
        let told_anew = self.told_anew(output.id, &elements);
        match list {
            Some(list) => check_places(output, checked, list, &elements, &mut self.contents),
            None => {
                if let Some(last) = self.showing.get(&output.id).filter(|_| !told_anew) {
                    assert!(
                        same_showing(last, &showing),
                        "output {}: the scene found nothing changed, but what showed was {last:#?} \
                         and is {showing:#?}",
                        output.id.0
                    );
                }
            }
        }
        self.showing.insert(output.id, showing);
        match drawing {
            Ok(Some(_)) => self.check_pixels(renderer, output, list),
            Ok(None) => {
                // With no last frame to compare with, what the scene drew in it is not known to be
                // what Smithay did.
                let compared = self.drawn.contains_key(&output.id) && !told_anew;
                if let Some(list) = list.filter(|_| compared) {
                    assert!(
                        (checked.tree.rearranged() || node_left) && is_behind_opaque(list),
                        "output {}: Smithay found nothing to draw, the scene {:?} of {:#?}",
                        output.id.0,
                        list.damage(1),
                        list.entries()
                    );
                }
            }
            // The buffer may hold part of the frame: the next one has nothing to be compared with.
            Err(_) => {
                self.drawn.remove(&output.id);
            }
        }
    }

    /// Whether `list`, the new list of `output`, lacks a node its last one drew. It is the last one
    /// from now on.
    fn node_left(&mut self, output: OutputId, list: &RenderList) -> bool {
        let nodes: Vec<NodeId> = list.entries().iter().map(|entry| entry.node).collect();
        let last = self.listed.insert(output, nodes.clone());
        last.is_some_and(|last| last.iter().any(|node| !nodes.contains(node)))
    }

    /// Whether the client of one of `elements`, drawn at the last frame too, tells another opaque
    /// region than then. What it tells is the last from now on.
    fn told_anew(&mut self, output: OutputId, elements: &[Drawn]) -> bool {
        let told: HashMap<Id, ToldOpaque> = elements
            .iter()
            .map(|element| (element.surface.clone(), element.told_opaque.clone()))
            .collect();
        let last = self.told_opaque.insert(output, told);
        last.is_some_and(|last| {
            elements.iter().any(|element| {
                last.get(&element.surface)
                    .is_some_and(|told| *told != element.told_opaque)
            })
        })
    }

    /// Checks that every pixel of `output` that changed since its last frame lies in `list`'s
    /// damage, none when the scene found nothing changed.
    fn check_pixels(
        &mut self,
        renderer: &mut SessionRenderer,
        output: &mut VirtualOutput,
        list: Option<&RenderList>,
    ) {
        let whole = Rectangle::from_size(
            (to_i32(output.mode.width()), to_i32(output.mode.height())).into(),
        );
        let bytes = match renderer.read_pixels(output, whole) {
            Ok(bytes) => bytes,
            Err(error) => panic!("output {}'s frame cannot be read: {error}", output.id.0),
        };
        let image = Image {
            width: output.mode.width() as usize,
            bytes,
        };
        let damage = match list.map(|list| list.damage(1)) {
            None => Damage::Rects(&[]),
            Some(damage) => damage,
        };
        if let Damage::Rects(damage) = damage {
            let Some(last) = self.drawn.get(&output.id) else {
                self.drawn.insert(output.id, image);
                return;
            };
            if let Some((x, y)) = changed_outside(last, &image, damage) {
                panic!(
                    "output {}: pixel ({x}, {y}) went from {:?} to {:?} outside the scene's \
                     damage {damage:?}; the scene's list: {:#?}",
                    output.id.0,
                    last.pixel(x, y),
                    image.pixel(x, y),
                    list.map(RenderList::entries)
                );
            }
        }
        self.drawn.insert(output.id, image);
    }
}

impl Image {
    fn row(&self, y: usize) -> &[u8] {
        &self.bytes[y * self.width * 4..(y + 1) * self.width * 4]
    }

    fn pixel(&self, x: usize, y: usize) -> &[u8] {
        &self.row(y)[x * 4..x * 4 + 4]
    }
}

/// The first pixel that differs between two images and lies in no rectangle of `damage`. Whole
/// runs of a row are compared at once: a frame of 3840 × 2160 holds 33 MB.
fn changed_outside(last: &Image, now: &Image, damage: &[PixelRect]) -> Option<(usize, usize)> {
    if last.width != now.width || last.bytes.len() != now.bytes.len() {
        return Some((0, 0));
    }
    let width = now.width;
    let mut damage: Vec<&PixelRect> = damage.iter().collect();
    damage.sort_unstable_by_key(|rect| rect.x);
    for y in 0..now.bytes.len() / (width * 4) {
        let (old, new) = (last.row(y), now.row(y));
        let mut from = 0;
        let in_row = damage.iter().filter(|rect| {
            let top = rect.y as usize;
            (top..top + rect.height as usize).contains(&y)
        });
        // Between the rectangles on this row, left to right, then past the last.
        let runs = in_row
            .map(|rect| (rect.x as usize, rect.x as usize + rect.width as usize))
            .chain([(width, width)]);
        for (start, end) in runs {
            if start > from && old[from * 4..start * 4] != new[from * 4..start * 4] {
                let x = (from..start).find(|x| old[x * 4..x * 4 + 4] != new[x * 4..x * 4 + 4]);
                return x.map(|x| (x, y));
            }
            from = from.max(end);
        }
    }
    None
}

/// Whether everything `list` draws again since the last frame lies under its opaque entries.
fn is_behind_opaque(list: &RenderList) -> bool {
    let Damage::Rects(damage) = list.damage(1) else {
        return false;
    };
    let opaque = list.entries().iter().skip(1).filter(|entry| entry.opaque);
    let left = Rectangle::subtract_rects_many(
        damage.iter().map(|&rect| pixel_rect(rect)),
        opaque.map(|entry| pixel_rect(entry.visible)),
    );
    left.iter().all(Rectangle::is_empty)
}

/// Checks that `list` draws what `elements` do, over the background, `contents` being what the
/// lists before it named.
fn check_places(
    output: &VirtualOutput,
    checked: &Checked,
    list: &RenderList,
    elements: &[Drawn],
    contents: &mut Contents,
) {
    let mut entries = list.entries().iter().enumerate();
    let background = entries.next();
    assert!(
        background.is_some_and(|(_, entry)| checked.tree.is_background(entry.node)
            && entry.opaque
            && pixel_rect(entry.visible) == pixels_of(output)),
        "output {}'s background is not whole under its windows: {background:?}",
        output.id.0
    );
    let mut pictured = checked.tree.surfaces().zip(checked.surfaces);
    let in_scene: Vec<(Id, Shown, bool)> = entries
        .map(|(index, entry)| {
            // The list draws the picture's surfaces in the picture's order.
            let surface = pictured.by_ref().find_map(|((shown, node), surface)| {
                (node == entry.node).then_some((shown.placement, surface))
            });
            let Some((placement, surface)) = surface else {
                panic!("the list draws a node out of the picture's order: {entry:?}");
            };
            contents.check(entry, surface);
            (
                Id::from_wayland_resource(surface),
                entry_shown(entry, placement, list.opacity_over_all(index)),
                entry.opaque,
            )
        })
        .collect();
    let same = in_scene.len() == elements.len()
        && in_scene
            .iter()
            .zip(elements)
            .all(|((surface, shown, opaque), element)| {
                *surface == element.surface
                    && shown.is(&element.shown)
                    && if *opaque {
                        covers(&element.opaque, element.shown.pixels)
                    } else {
                        !element.told_opaque.whole
                    }
            });
    assert!(
        same,
        "output {} at scale {}: Smithay and the scene draw different things.\n\
         Smithay, back to front: {elements:#?}\nThe scene, and whether opaque: {in_scene:#?}",
        output.id.0,
        output.mode.scale().get()
    );
}

/// The buffers and generations the lists named, and the clients' objects they stand for.
#[derive(Debug, Default)]
struct Contents {
    /// The name of each dmabuf.
    names: HashMap<ObjectId, BufferId>,
    /// What each name was given to: a dmabuf, or the surface whose shared memory Yuna copies.
    named: HashMap<BufferId, ObjectId>,
    /// What each surface held when a list last drew it: its buffer, Smithay's count of its
    /// changes, and the generation the list gave.
    surfaces: HashMap<ObjectId, (ObjectId, CommitCounter, u64)>,
}

impl Contents {
    /// Checks that `entry` draws the buffer `surface` holds, by a name that is its own, or the
    /// surface's for shared memory, at a generation that grew if its content changed since a list last drew it.
    fn check(&mut self, entry: &Entry, surface: &WlSurface) {
        let Content::Buffer {
            buffer: name,
            size,
            generation,
            ..
        } = entry.content
        else {
            panic!("an entry of a surface draws no buffer: {entry:?}");
        };
        let held = with_renderer_surface_state(surface, |data| {
            let buffer = data.buffer()?;
            let size = buffer_dimensions(buffer)?;
            Some((buffer.clone(), size, data.current_commit()))
        });
        let Some((held, held_size, commit)) = held.flatten() else {
            panic!("{surface:?} holds no buffer, and the scene draws one: {entry:?}");
        };
        let buffer = held.id();
        assert_eq!(
            (to_i32(size.width), to_i32(size.height)),
            (held_size.w, held_size.h),
            "the size of {buffer:?}, which {surface:?} holds"
        );
        let is_dmabuf = get_dmabuf(&held).is_ok();
        let object = if is_dmabuf {
            buffer.clone()
        } else {
            surface.id()
        };
        let first = self.named.entry(name).or_insert_with(|| object.clone());
        assert_eq!(
            *first, object,
            "{name:?} names the first, and is drawn for {surface:?}, which holds {buffer:?}"
        );
        // One destroyed and still shown has lost its name: another surface gives it a new one.
        if is_dmabuf && held.is_alive() {
            let known = *self.names.entry(buffer.clone()).or_insert(name);
            assert_eq!(known, name, "{buffer:?} changed its name");
        }
        let now = (buffer, commit, generation);
        if let Some(last) = self.surfaces.insert(surface.id(), now.clone()) {
            let changed = (&last.0, last.1) != (&now.0, now.1);
            assert!(
                now.2 > last.2 || (now.2 == last.2 && !changed),
                "{surface:?}'s content went from {last:?} to {now:?}"
            );
        }
    }
}

/// The pixels of `output`.
fn pixels_of(output: &VirtualOutput) -> Rectangle<i32, Physical> {
    Rectangle::from_size((to_i32(output.mode.width()), to_i32(output.mode.height())).into())
}

/// Whether `rects` cover `pixels` whole.
fn covers(rects: &[Rectangle<i32, Physical>], pixels: Rectangle<i32, Physical>) -> bool {
    pixels.subtract_rects(rects.iter().copied()).is_empty()
}

/// What shows of `elements`, given back to front.
fn showing(elements: &[Drawn]) -> Vec<Showing> {
    let mut in_front: Vec<Rectangle<i32, Physical>> = Vec::new();
    let mut showing = Vec::new();
    for element in elements.iter().rev() {
        let pixels = element
            .shown
            .pixels
            .subtract_rects(in_front.iter().copied());
        if let Some(bounds) = pixels.iter().copied().reduce(Rectangle::merge) {
            let whole = &element.shown;
            showing.push(Showing {
                surface: element.surface.clone(),
                pixels,
                shown: Shown {
                    pixels: bounds,
                    source: source_of(whole.source, whole.transform, whole.pixels, bounds),
                    slack: (SOURCE_SLACK, SOURCE_SLACK),
                    ..whole.clone()
                },
            });
        }
        in_front.extend_from_slice(&element.opaque);
    }
    showing
}

/// Whether the same shows of the same surfaces, in whatever order: two that lie apart may change
/// places in the stack.
fn same_showing(last: &[Showing], now: &[Showing]) -> bool {
    last.len() == now.len()
        && now.iter().all(|now| {
            last.iter().any(|last| {
                last.surface == now.surface
                    && last.shown.is(&now.shown)
                    && last.pixels.iter().all(|&rect| covers(&now.pixels, rect))
                    && now.pixels.iter().all(|&rect| covers(&last.pixels, rect))
            })
        })
}

impl Shown {
    /// Whether `element`, Smithay's, shows what `self`, the scene's, does.
    fn is(&self, element: &Shown) -> bool {
        let near = |a: f64, b: f64, slack: f64| (a - b).abs() < slack;
        let (ours, theirs) = (self.source, element.source);
        self.pixels == element.pixels
            && self.transform == element.transform
            && (self.opacity - element.opacity).abs() < OPACITY_SLACK
            && near(ours.loc.x, theirs.loc.x, self.slack.0)
            && near(ours.loc.y, theirs.loc.y, self.slack.1)
            && near(ours.size.w, theirs.size.w, self.slack.0)
            && near(ours.size.h, theirs.size.h, self.slack.1)
    }
}

/// What `elements`, Smithay's, front to back, show on `output`: back to front, without those that
/// show nothing.
fn drawn_on(output: &VirtualOutput, checked: &Checked, elements: &[WindowElement]) -> Vec<Drawn> {
    let pictured: HashMap<Id, (Placement, &WlSurface)> = checked
        .tree
        .surfaces()
        .zip(checked.surfaces)
        .map(|((shown, _), surface)| {
            (
                Id::from_wayland_resource(surface),
                (shown.placement, surface),
            )
        })
        .collect();
    let scale = output.mode.scale().get();
    elements
        .iter()
        .rev()
        .filter_map(|element| {
            let pictured = pictured.get(element.id());
            let surface = pictured.map(|&(_, surface)| surface);
            let shown = element_shown(element, scale, pixels_of(output), surface)?;
            let is_x11 = pictured.is_some_and(|(placement, _)| *placement == Placement::X11);
            let mut told_opaque = surface.map(told_opaque).unwrap_or_default();
            // An X11 surface's buffer alone tells, and Yuna's X11 elements tell GLES nothing, which
            // costs it a little drawing.
            let opaque = if is_x11 {
                told_opaque.whole = surface.is_some_and(holds_no_alpha);
                let opaque = told_opaque.whole && shown.opacity >= 1.0;
                opaque.then_some(shown.pixels).into_iter().collect()
            } else {
                opaque_on(element, scale)
            };
            // Translucent, it is opaque nowhere.
            told_opaque.whole &= shown.opacity >= 1.0;
            Some(Drawn {
                surface: element.id().clone(),
                shown,
                opaque,
                told_opaque,
            })
        })
        .collect()
}

/// The opaque pixels of `element` on an output of `scale`.
fn opaque_on(element: &WindowElement, scale: f64) -> Vec<Rectangle<i32, Physical>> {
    let corner = element.geometry(scale.into()).loc;
    let regions = element.opaque_regions(scale.into());
    regions
        .into_iter()
        .map(|region| Rectangle::new(region.loc + corner, region.size))
        .collect()
}

/// What `surface`'s client tells opaque: all of it, for a buffer without alpha.
fn told_opaque(surface: &WlSurface) -> ToldOpaque {
    let told = with_renderer_surface_state(surface, |data| {
        let whole = Rectangle::from_size(data.view()?.dst);
        let regions = data.opaque_regions().unwrap_or(&[]).to_vec();
        Some(ToldOpaque {
            whole: regions.iter().any(|region| region.contains_rect(whole)),
            regions,
        })
    });
    told.flatten().unwrap_or_default()
}

/// Whether the buffer `surface` holds has a format without alpha.
fn holds_no_alpha(surface: &WlSurface) -> bool {
    let alpha = with_renderer_surface_state(surface, |data| {
        data.buffer().and_then(|buffer| buffer_has_alpha(buffer))
    });
    alpha.flatten() == Some(false)
}

/// What `element`, `surface`'s if known, shows on an output of `scale` whose pixels are `whole`;
/// none if nothing.
fn element_shown(
    element: &WindowElement,
    scale: f64,
    whole: Rectangle<i32, Physical>,
    surface: Option<&WlSurface>,
) -> Option<Shown> {
    let geometry = element.geometry(scale.into());
    let pixels = geometry
        .intersection(whole)
        .filter(|pixels| !pixels.is_empty())?;
    if element.alpha() <= 0.0 {
        return None;
    }
    let transform = onto_surface(element.transform());
    let mut source = element.src();
    if let Some(corner) = surface
        .filter(|_| transform.swaps_axes())
        .and_then(far_corner)
    {
        // Smithay's part is the opposite one: turned by half in the buffer, it is the right one.
        source.loc = (
            corner.x - source.loc.x - source.size.w,
            corner.y - source.loc.y - source.size.h,
        )
            .into();
    }
    Some(Shown {
        pixels,
        source: source_of(source, transform, geometry, pixels),
        transform,
        opacity: element.alpha(),
        slack: (0.0, 0.0),
    })
}

/// Where the buffer of `surface` ends, for a surface turned by a quarter: its size in whole logical
/// units, at its scale. A buffer whose sides are no multiple of its scale, a client's fault, ends a
/// little farther.
fn far_corner(surface: &WlSurface) -> Option<Point<f64, Buffer>> {
    let corner = with_renderer_surface_state(surface, |data| {
        let size = data.buffer_size()?;
        let scale = data.buffer_scale();
        // The surface's height runs along the buffer's rows.
        Some((f64::from(size.h * scale), f64::from(size.w * scale)).into())
    });
    corner.flatten()
}

/// What an entry of the list shows, of a surface placed by `placement`, at `opacity`, its groups'
/// included: GLES fades each surface alone, by what all of them come to.
fn entry_shown(entry: &Entry, placement: Placement, opacity: f32) -> Shown {
    let Content::Buffer { source, .. } = entry.content else {
        panic!("an entry of a surface draws no buffer: {entry:?}");
    };
    let destination = Rectangle::new(
        (entry.destination.x, entry.destination.y).into(),
        (
            to_i32(entry.destination.width),
            to_i32(entry.destination.height),
        )
            .into(),
    );
    let pixels = pixel_rect(entry.visible);
    // A pixel's worth of the buffer for a subsurface that starts off the output.
    let slack = |start: i32, length: i32, source: f64| {
        if placement == Placement::Edges && start <= 0 {
            SOURCE_SLACK + source / f64::from(length)
        } else {
            SOURCE_SLACK
        }
    };
    let (corner, size) = (destination.loc, destination.size);
    let slack = if entry.transform.swaps_axes() {
        // The buffer's width runs down the surface.
        (
            slack(corner.y, size.h, source.w),
            slack(corner.x, size.w, source.h),
        )
    } else {
        (
            slack(corner.x, size.w, source.w),
            slack(corner.y, size.h, source.h),
        )
    };
    let source = Rectangle::new((source.x, source.y).into(), (source.w, source.h).into());
    Shown {
        pixels,
        source: source_of(source, entry.transform, destination, pixels),
        transform: entry.transform,
        opacity,
        slack,
    }
}

fn pixel_rect(rect: PixelRect) -> Rectangle<i32, Physical> {
    Rectangle::new(
        (to_i32(rect.x), to_i32(rect.y)).into(),
        (to_i32(rect.width), to_i32(rect.height)).into(),
    )
}

/// The part of `source` over `pixels`, when `transform` turns it to fill `destination`.
fn source_of(
    source: Rectangle<f64, Buffer>,
    transform: Transform,
    destination: Rectangle<i32, Physical>,
    pixels: Rectangle<i32, Physical>,
) -> Rectangle<f64, Buffer> {
    // The pixels' edges as fractions of the destination, each taken back to the source.
    let across = |x: i32| f64::from(x - destination.loc.x) / f64::from(destination.size.w);
    let down = |y: i32| f64::from(y - destination.loc.y) / f64::from(destination.size.h);
    let corner = |x: f64, y: f64| {
        let (a, b) = back(transform, x, y);
        (
            source.loc.x + a * source.size.w,
            source.loc.y + b * source.size.h,
        )
    };
    let one = corner(across(pixels.loc.x), down(pixels.loc.y));
    let other = corner(
        across(pixels.loc.x + pixels.size.w),
        down(pixels.loc.y + pixels.size.h),
    );
    Rectangle::from_extremities(
        (one.0.min(other.0), one.1.min(other.1)),
        (one.0.max(other.0), one.1.max(other.1)),
    )
}

/// Where in a buffer, from 0 to 1 along each axis, lies what `transform` puts at `(x, y)` of its
/// surface: the inverse of the turns of [`yuna_scene`]'s documentation, *Transforms*.
fn back(transform: Transform, x: f64, y: f64) -> (f64, f64) {
    match transform {
        Transform::Normal => (x, y),
        Transform::Rotate90 => (1.0 - y, x),
        Transform::Rotate180 => (1.0 - x, 1.0 - y),
        Transform::Rotate270 => (y, 1.0 - x),
        Transform::Flipped => (1.0 - x, y),
        Transform::Flipped90 => (y, x),
        Transform::Flipped180 => (x, 1.0 - y),
        Transform::Flipped270 => (1.0 - y, 1.0 - x),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(width: usize, height: usize) -> Image {
        Image {
            width,
            bytes: vec![0; width * height * 4],
        }
    }

    fn rect(x: u32, y: u32, width: u32, height: u32) -> PixelRect {
        PixelRect {
            x,
            y,
            width,
            height,
        }
    }

    #[test]
    fn a_pixel_changed_outside_the_damage_is_found() {
        let last = image(8, 4);
        let mut now = image(8, 4);
        now.bytes[(2 * 8 + 5) * 4] = 1;
        assert_eq!(changed_outside(&last, &now, &[]), Some((5, 2)));
        assert_eq!(changed_outside(&last, &now, &[rect(5, 2, 1, 1)]), None);
        // Two rectangles that overlap, in no order; the pixel is in neither, then in one.
        let around = [rect(6, 0, 2, 4), rect(0, 0, 5, 4), rect(1, 1, 2, 2)];
        assert_eq!(changed_outside(&last, &now, &around), Some((5, 2)));
        assert_eq!(changed_outside(&last, &now, &[rect(3, 2, 5, 1)]), None);
        assert_eq!(
            changed_outside(&last, &now, &[rect(5, 1, 1, 1)]),
            Some((5, 2))
        );
        assert_eq!(changed_outside(&last, &image(4, 8), &[]), Some((0, 0)));
    }

    /// The top-left quarter of a surface, taken back to its buffer through each transform.
    #[test]
    fn a_corner_of_a_surface_goes_back_to_its_corner_of_the_buffer() {
        let source = Rectangle::from_size((100.0, 40.0).into());
        let corner = |transform: Transform| {
            let size = if transform.swaps_axes() {
                (40, 100)
            } else {
                (100, 40)
            };
            let quarter = Rectangle::from_size((size.0 / 2, size.1 / 2).into());
            let part = source_of(
                source,
                transform,
                Rectangle::from_size(size.into()),
                quarter,
            );
            assert_eq!((part.size.w, part.size.h), (50.0, 20.0));
            (part.loc.x, part.loc.y)
        };
        assert_eq!(corner(Transform::Normal), (0.0, 0.0));
        // Turned a quarter counter-clockwise, the buffer's top-right corner is at the top left.
        assert_eq!(corner(Transform::Rotate90), (50.0, 0.0));
        assert_eq!(corner(Transform::Rotate180), (50.0, 20.0));
        assert_eq!(corner(Transform::Rotate270), (0.0, 20.0));
        assert_eq!(corner(Transform::Flipped), (50.0, 0.0));
        // Flipped, then turned: its top-left corner stays where it was.
        assert_eq!(corner(Transform::Flipped90), (0.0, 0.0));
        assert_eq!(corner(Transform::Flipped180), (0.0, 20.0));
        assert_eq!(corner(Transform::Flipped270), (50.0, 20.0));
    }

    /// An element 100 pixels wide and tall at `(x, y)`, one pixel of its buffer to one of the output.
    fn element(surface: &Id, (x, y): (i32, i32), is_opaque: bool) -> Drawn {
        let pixels = Rectangle::new((x, y).into(), (100, 100).into());
        Drawn {
            surface: surface.clone(),
            shown: Shown {
                pixels,
                source: Rectangle::from_size((100.0, 100.0).into()),
                transform: Transform::Normal,
                opacity: 1.0,
                slack: (0.0, 0.0),
            },
            opaque: is_opaque.then_some(pixels).into_iter().collect(),
            told_opaque: ToldOpaque::default(),
        }
    }

    #[test]
    fn what_shows_is_what_no_opaque_element_in_front_covers() {
        let (back, front) = (Id::new(), Id::new());
        let half = [element(&back, (0, 0), true), element(&front, (50, 0), true)];
        let half = showing(&half);
        assert_eq!(half.len(), 2);
        let of_back = half
            .iter()
            .find(|showing| showing.surface == back)
            .expect("the one behind shows");
        assert_eq!(
            of_back.shown.pixels,
            Rectangle::from_size((50, 100).into()),
            "its left half"
        );
        assert_eq!(
            of_back.shown.source,
            Rectangle::from_size((50.0, 100.0).into())
        );
        // Behind a translucent one it shows whole; behind an opaque one as large, not at all.
        let whole = [element(&back, (0, 0), true), element(&front, (0, 0), false)];
        assert_eq!(showing(&whole).len(), 2);
        let hidden = [element(&back, (0, 0), true), element(&front, (0, 0), true)];
        assert_eq!(showing(&hidden).len(), 1);
    }

    #[test]
    fn a_change_of_what_shows_is_seen_and_one_behind_an_opaque_element_is_not() {
        let (back, front) = (Id::new(), Id::new());
        let at = |back_at: (i32, i32), front_at: (i32, i32)| {
            showing(&[
                element(&back, back_at, true),
                element(&front, front_at, true),
            ])
        };
        let last = at((0, 0), (50, 0));
        assert!(same_showing(&last, &at((0, 0), (50, 0))));
        assert!(!same_showing(&last, &at((0, 0), (51, 0))), "one moved");
        assert!(!same_showing(&last, &at((0, 0), (0, 0))), "one is hidden");
        assert!(!same_showing(&last, &[]), "nothing shows");
        // Hidden, it may move behind the one in front.
        let hidden = at((200, 0), (200, 0));
        let mut small = element(&back, (210, 10), true);
        small.shown.pixels.size = (20, 20).into();
        let moved = showing(&[small, element(&front, (200, 0), true)]);
        assert!(same_showing(&hidden, &moved));
        // Another part of its buffer, at the same place.
        let mut elements = [element(&back, (0, 0), true), element(&front, (50, 0), true)];
        elements[0].shown.source.loc.x = 1.0;
        assert!(!same_showing(&last, &showing(&elements)));
        // Apart, two change places in the stack.
        let apart = at((0, 0), (300, 0));
        let mut swapped = [
            element(&front, (300, 0), true),
            element(&back, (0, 0), true),
        ];
        assert!(same_showing(&apart, &showing(&swapped)));
        swapped[0].shown.opacity = 0.5;
        assert!(!same_showing(&apart, &showing(&swapped)));
    }
}
