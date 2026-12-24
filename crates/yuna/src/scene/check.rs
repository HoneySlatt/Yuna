//! Checks the scene's render list against the frame the GLES path drew, in the tests: whatever
//! differs fails the test, with what differs.
//!
//! At each refresh of an output:
//!
//! 1. every element Smithay drew has its entry, in the same order, at the same pixels, showing the
//!    same part of its buffer, turned the same way, at the same opacity, and no entry is left over;
//! 2. every pixel that changed since the output's last frame lies in the list's damage;
//! 3. a frame in which Smithay found nothing to draw gives no list, but where nodes went, slid off
//!    the output or moved in the stack, all behind opaque ones: the scene draws the old place of a
//!    node it no longer draws again without looking whether it showed.
//!
//! The scene's damage is not compared with Smithay's rectangle by rectangle: Smithay also draws
//! again what only slid in the stack, and joins rectangles, where the scene does not.
//!
//! A subsurface whose edge falls on an exact half pixel left of or above the output is a pixel larger
//! in Smithay, which rounds it away from zero, and the scene up (ADR-0187): what it shows of its
//! buffer is then compared to a pixel.
//!
//! One thing is not checked: a surface farther than [`FAR`] from its window's corner, which the
//! GLES path places wrongly, its pixels saturating at 32 bits, and the scene rightly. The frame that
//! shows one is not checked, and the next one's damage is not either: the last frames differed.

use std::collections::HashMap;

use smithay::backend::renderer::element::{Element, Id};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::utils::{Buffer, Physical, Rectangle};
use wayland_server::protocol::wl_surface::WlSurface;
use yuna_scene::{Content, Damage, Entry, Latch, NodeId, Placement, RenderList};
use yuna_types::{OutputId, PixelRect, Transform};

use super::read::onto_surface;
use super::tree::OutputTree;
use crate::Error;
use crate::output::{VirtualOutput, to_i32};
use crate::render::{self, WindowElement};

/// How far apart the same part of a buffer may be, in its pixels: the two paths divide in a
/// different order.
const SOURCE_SLACK: f64 = 1e-3;
/// How far apart the same opacity may be.
const OPACITY_SLACK: f32 = 1e-6;

/// How far from its window's corner a surface may lie, in pixels, for the GLES path to place it.
const FAR: f64 = (1 << 30) as f64;

/// The last frame drawn on each output.
#[derive(Debug, Default)]
pub(super) struct FrameCheck {
    drawn: HashMap<OutputId, Image>,
    /// The nodes of each output's last list.
    listed: HashMap<OutputId, Vec<NodeId>>,
}

/// An output's pixels, 4 bytes each, row by row from the top.
#[derive(Debug)]
struct Image {
    width: usize,
    bytes: Vec<u8>,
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
        self.listed.remove(&output);
    }

    /// Checks `latch`, what `tree`'s view gave, `surfaces` being the surfaces of the picture it
    /// was fed, against `elements`, Smithay's, front to back, and `drawing`, what drawing them
    /// on `output` gave.
    pub(super) fn check(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &mut VirtualOutput,
        (tree, surfaces): (&OutputTree, &[WlSurface]),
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
        if tree.surfaces().any(|(shown, _)| {
            let corner = shown.place.corner;
            corner.x.abs() >= far || corner.y.abs() >= far
        }) {
            self.drawn.remove(&output.id);
            return;
        }
        if let Some(list) = list {
            check_places(output, (tree, surfaces), list, elements);
        }
        match drawing {
            Ok(Some(_)) => self.check_pixels(renderer, output, list),
            Ok(None) => {
                // With no last frame to compare with, what the scene drew in it is not known to be
                // what Smithay did.
                if let Some(list) = list.filter(|_| self.drawn.contains_key(&output.id)) {
                    assert!(
                        (tree.rearranged() || node_left) && is_behind_opaque(list),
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

    /// Checks that every pixel of `output` that changed since its last frame lies in `list`'s
    /// damage, none when the scene found nothing changed.
    fn check_pixels(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &mut VirtualOutput,
        list: Option<&RenderList>,
    ) {
        let whole = Rectangle::from_size(
            (to_i32(output.mode.width()), to_i32(output.mode.height())).into(),
        );
        let bytes = match render::read_pixels(renderer, output, whole) {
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

/// Checks that `list` draws what `elements` do, over the background.
fn check_places(
    output: &VirtualOutput,
    (tree, surfaces): (&OutputTree, &[WlSurface]),
    list: &RenderList,
    elements: &[WindowElement],
) {
    let scale = output.mode.scale().get();
    let whole =
        Rectangle::from_size((to_i32(output.mode.width()), to_i32(output.mode.height())).into());
    let mut entries = list.entries().iter();
    let background = entries.next();
    assert!(
        background.is_some_and(|entry| tree.is_background(entry.node)
            && entry.opaque
            && pixel_rect(entry.visible) == whole),
        "output {}'s background is not whole under its windows: {background:?}",
        output.id.0
    );
    let mut pictured = tree.surfaces().zip(surfaces);
    let in_scene: Vec<(Id, Shown)> = entries
        .map(|entry| {
            // The list draws the picture's surfaces in the picture's order.
            let surface = pictured.by_ref().find_map(|((shown, node), surface)| {
                (node == entry.node).then_some((shown.placement, surface))
            });
            let Some((placement, surface)) = surface else {
                panic!("the list draws a node out of the picture's order: {entry:?}");
            };
            (
                Id::from_wayland_resource(surface),
                entry_shown(entry, placement),
            )
        })
        .collect();
    let drawn: Vec<(Id, Shown)> = elements
        .iter()
        .rev()
        .filter_map(|element| Some((element.id().clone(), element_shown(element, scale, whole)?)))
        .collect();
    let same = in_scene.len() == drawn.len()
        && in_scene
            .iter()
            .zip(&drawn)
            .all(|((scene, entry), (smithay, element))| scene == smithay && entry.is(element));
    assert!(
        same,
        "output {} at scale {scale}: Smithay and the scene draw different things.\n\
         Smithay, back to front: {drawn:#?}\nThe scene: {in_scene:#?}",
        output.id.0
    );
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

/// What `element` shows on an output of `scale` whose pixels are `whole`; none if nothing.
fn element_shown(
    element: &WindowElement,
    scale: f64,
    whole: Rectangle<i32, Physical>,
) -> Option<Shown> {
    let geometry = element.geometry(scale.into());
    let pixels = geometry
        .intersection(whole)
        .filter(|pixels| !pixels.is_empty())?;
    if element.alpha() <= 0.0 {
        return None;
    }
    let transform = onto_surface(element.transform());
    Some(Shown {
        pixels,
        source: source_of(element.src(), transform, geometry, pixels),
        transform,
        opacity: element.alpha(),
        slack: (0.0, 0.0),
    })
}

/// What an entry of the list shows, of a surface placed by `placement`.
fn entry_shown(entry: &Entry, placement: Placement) -> Shown {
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
        opacity: entry.opacity,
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
        Transform::Flipped90 => (1.0 - y, 1.0 - x),
        Transform::Flipped180 => (x, 1.0 - y),
        Transform::Flipped270 => (y, x),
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
        assert_eq!(corner(Transform::Flipped180), (0.0, 20.0));
    }
}
