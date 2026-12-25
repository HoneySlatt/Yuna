//! The groups a list names for the renderer to join as one picture each: those faded, or rounded at
//! their corners
//! ([ADR-0217](../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).

use std::ops::Range;

use rustc_hash::FxHashMap;
use yuna_types::{DeviceRect, PixelRect};

use crate::NodeId;
use crate::latch::OpaqueRun;
use crate::region::{Edges, bounding_all};

/// A group of a render list, below opacity 1 or rounded: its entries are together one picture, which
/// joins what lies behind it once ([`RenderList::groups`](crate::RenderList::groups)).
#[derive(Debug, Clone, PartialEq)]
pub struct JoinedGroup {
    /// The group; or the snapshot or the preview, for the window it draws.
    pub node: NodeId,
    /// The entries it holds, those of the groups below it included, by their places in
    /// [`RenderList::entries`](crate::RenderList::entries): one at least.
    pub entries: Range<usize>,
    /// Its opacity, above 0, within the named group that holds it, if one does.
    pub opacity: f32,
    /// The radius of its box's rounded corners, in the view's pixels, longer than half a side at
    /// times ([`rounding`](JoinedGroup::rounding)).
    pub corner_radius: f32,
    /// Its box in the view's pixels, whose corners are rounded; past the view at times, as an
    /// entry's destination.
    pub destination: DeviceRect,
    /// The box of what its entries may draw.
    pub visible: PixelRect,
    /// Whether, somewhere it [weighs](JoinedGroup::weighs), a pixel shows several of its entries:
    /// they must be drawn apart, into an image, and that image joined. Otherwise each pixel there
    /// shows the first of its entries alone, those behind it hidden by its opaque pieces: drawn at
    /// the group's opacity and within its corners, that entry is the picture. It never depends on
    /// the damage, and a change of it is in the damage.
    pub apart: bool,
}

impl JoinedGroup {
    /// The radius its corners are drawn with, in the view's pixels: half a side at most. A pixel
    /// lies wholly inside a corner of half a pixel or less.
    pub fn rounding(&self) -> f32 {
        rounding(&edges(self.destination), self.corner_radius)
    }

    /// Where its opacity or its corners weigh on what it shows, none overlapping: all of it, or the
    /// [squares of its corners](JoinedGroup::corners) when its opacity is 1. Elsewhere its entries
    /// are drawn as if it were not there.
    pub fn weighs(&self) -> impl Iterator<Item = PixelRect> + use<> {
        let weight = Weight::of(edges(self.destination), self.corner_radius, self.opacity);
        self.shown_of(weight)
    }

    /// The squares of its rounded corners in what it shows, none overlapping: outside them, a pixel
    /// lies wholly inside its rounded box. One, of the whole box, where two would overlap; none for
    /// square corners.
    pub fn corners(&self) -> impl Iterator<Item = PixelRect> + use<> {
        self.shown_of(Weight::of(edges(self.destination), self.corner_radius, 1.0))
    }

    fn shown_of(&self, weight: Weight) -> impl Iterator<Item = PixelRect> + use<> {
        let visible = self.visible;
        let visible = Edges {
            x0: i64::from(visible.x),
            y0: i64::from(visible.y),
            x1: i64::from(visible.x) + i64::from(visible.width),
            y1: i64::from(visible.y) + i64::from(visible.height),
        };
        weight.within(&visible).map(Edges::to_pixel_rect)
    }

    /// The first of `groups`, as [`RenderList::groups`](crate::RenderList::groups) orders them, then
    /// those it holds, then the rest.
    pub fn split_first(
        groups: &[JoinedGroup],
    ) -> Option<(&JoinedGroup, &[JoinedGroup], &[JoinedGroup])> {
        let (first, others) = groups.split_first()?;
        let holds = |group: &JoinedGroup| group.entries.start >= first.entries.start;
        let held = others.partition_point(holds);
        let (held, rest) = others.split_at(held);
        Some((first, held, rest))
    }
}

fn edges(rect: DeviceRect) -> Edges {
    Edges {
        x0: i64::from(rect.x),
        y0: i64::from(rect.y),
        x1: rect.right(),
        y1: rect.bottom(),
    }
}

/// The radius the corners of `place` are drawn with, asked `radius`.
fn rounding(place: &Edges, radius: f32) -> f32 {
    let half = |low: i64, high: i64| (high.saturating_sub(low)) as f32 / 2.0;
    radius
        .min(half(place.x0, place.x1))
        .min(half(place.y0, place.y1))
}

/// The pixels a group weighs on, wherever its content lies: all, or its corners' squares.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Weight {
    /// Those not empty, none overlapping another.
    zones: [Edges; 4],
}

/// Every pixel of any view.
const EVERYWHERE: Edges = Edges {
    x0: i64::MIN,
    y0: i64::MIN,
    x1: i64::MAX,
    y1: i64::MAX,
};

impl Weight {
    /// Of a group whose box is `place`, its corners rounded by `radius` pixels, at `opacity`.
    pub(crate) fn of(place: Edges, radius: f32, opacity: f32) -> Weight {
        let mut zones = [Edges::default(); 4];
        if opacity < 1.0 {
            zones[0] = EVERYWHERE;
        } else {
            zones = corners(&place, radius);
        }
        Weight { zones }
    }

    /// Its zones inside `visible`.
    pub(crate) fn within(self, visible: &Edges) -> impl Iterator<Item = Edges> + use<> {
        let visible = *visible;
        self.zones
            .into_iter()
            .map(move |zone| zone.intersection(&visible))
            .filter(|zone| !zone.is_empty())
    }

    /// Whether it weighs on a pixel of `rect`.
    pub(crate) fn meets(self, rect: &Edges) -> bool {
        self.within(rect).next().is_some()
    }
}

/// The squares of the corners of `place` rounded by `radius` pixels, outside which every pixel lies
/// wholly inside the rounded box; the whole box where two would overlap; none for corners that cut
/// no pixel.
pub(crate) fn corners(place: &Edges, radius: f32) -> [Edges; 4] {
    let mut squares = [Edges::default(); 4];
    let radius = rounding(place, radius);
    if radius <= 0.5 {
        return squares;
    }
    // At most half of 2^31.
    let side = radius.ceil() as i64;
    if 2 * side > place.x1 - place.x0 || 2 * side > place.y1 - place.y0 {
        squares[0] = *place;
        return squares;
    }
    let (left, right) = ((place.x0, place.x0 + side), (place.x1 - side, place.x1));
    let (top, bottom) = ((place.y0, place.y0 + side), (place.y1 - side, place.y1));
    for (square, ((x0, x1), (y0, y1))) in
        squares
            .iter_mut()
            .zip([(left, top), (right, top), (left, bottom), (right, bottom)])
    {
        *square = Edges { x0, y0, x1, y1 };
    }
    squares
}

/// A group a view's last list named, and what tells whether the next changed it.
#[derive(Debug, Clone)]
pub(crate) struct GroupRecord {
    /// What the walk found it by: the snapshot or preview it was drawn through, or itself, then
    /// itself.
    pub(crate) key: (NodeId, NodeId),
    pub(crate) group: JoinedGroup,
    /// The revision of the named group that holds it, 0 for none.
    pub(crate) outer: u32,
    /// The view's count of changes of its groups when it last changed, 1 at least: what its
    /// entries' records keep of it, so that a change of the group is a change of each.
    pub(crate) revision: u32,
}

/// The groups faded or rounded that a view's lists name. In one place, that a latch leaves alone
/// while the view shows none: its fields then stay empty.
#[derive(Debug, Default)]
pub(crate) struct ViewGroups {
    /// Those the last list named, each before those it holds, front to back, and where each is, by
    /// its key.
    pub(crate) last: Vec<GroupRecord>,
    pub(crate) place_of: FxHashMap<(NodeId, NodeId), u32>,
    /// The changes of the view's groups since it was added ([`GroupRecord::revision`]).
    pub(crate) revisions: u32,
    /// Those the walk under way named, as `last`; empty between two latches, as all below.
    pub(crate) next: Vec<GroupRecord>,
    /// What those the walk is in weigh on, outermost first.
    pub(crate) open: Vec<Weight>,
    /// The first of the walk's opaque runs, or all once it is done, with the pieces that hide what
    /// lies behind every group left; empty if it named none, since none then weighs on them.
    pub(crate) hiding_runs: Vec<OpaqueRun>,
    /// Where they are drawn another way than in the last list, though nothing of them changed.
    pub(crate) reweighed: Vec<Edges>,
}

impl ViewGroups {
    /// Whether the last list named none, nor did the walk just done.
    pub(crate) fn is_empty(&self) -> bool {
        self.last.is_empty() && self.next.is_empty()
    }

    /// Ends a latch: makes the walk's groups the last list's.
    pub(crate) fn turn_over(&mut self) {
        std::mem::swap(&mut self.last, &mut self.next);
        self.next.clear();
        self.hiding_runs.clear();
        self.reweighed.clear();
        self.place_of.clear();
        for (index, record) in self.last.iter().enumerate() {
            // At most JOINED_DEPTH × ENTRIES_PER_LIST groups.
            let at = u32::try_from(index).unwrap_or(u32::MAX);
            self.place_of.insert(record.key, at);
        }
    }
}

/// Adds to the runs that hide what lies behind them those of `opaque_runs` no group has weighed on,
/// as they are.
pub(crate) fn fill_hiding_runs(hiding_runs: &mut Vec<OpaqueRun>, opaque_runs: &[OpaqueRun]) {
    let rest = opaque_runs.get(hiding_runs.len()..);
    hiding_runs.extend_from_slice(rest.unwrap_or(&[]));
}

/// Takes what `weight` weighs on in `reach` away from `rect`, and pushes what is left to `out`.
pub(crate) fn push_unweighed(
    rect: Edges,
    weight: Weight,
    reach: &Edges,
    out: &mut Vec<Edges>,
    spare: &mut Vec<Edges>,
) {
    let start = out.len();
    out.push(rect);
    for zone in weight.within(reach) {
        // At most four zones, each cutting a rectangle into four.
        spare.clear();
        for piece in out.drain(start..) {
            piece.subtract_into(&zone, spare);
        }
        out.append(spare);
    }
}

/// The box of `rects`.
pub(crate) fn bounding_of(rects: impl Iterator<Item = Edges>) -> Edges {
    rects.fold(Edges::default(), |held, rect| bounding_all(&[held, rect]))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOX: Edges = Edges {
        x0: 10,
        y0: 20,
        x1: 50,
        y1: 40,
    };

    #[test]
    fn corners_are_squares_of_the_radius_rounded_up() {
        let squares = corners(&BOX, 3.2);
        assert_eq!(
            squares[3],
            Edges {
                x0: 46,
                y0: 36,
                ..BOX
            }
        );
        assert_eq!(squares.map(|square| square.area()), [16; 4]);
    }

    #[test]
    fn a_radius_past_half_a_side_rounds_by_that_half_and_one_that_cuts_no_pixel_is_none() {
        // Half of 20 a square: two of them, one above the other, on each side.
        let squares = corners(&BOX, 1e9);
        assert_eq!(squares.map(|square| square.area()), [100; 4]);
        assert_eq!(corners(&BOX, 0.5), [Edges::default(); 4]);
        // An odd side: its squares would share a row.
        let odd = Edges { y1: 41, ..BOX };
        let squares = corners(&odd, 11.0);
        assert_eq!((squares[0], squares[1]), (odd, Edges::default()));
    }

    #[test]
    fn a_faded_group_weighs_on_all_it_shows_and_a_rounded_one_on_its_corners() {
        let shown = Edges { x0: 40, ..BOX };
        let faded: Vec<_> = Weight::of(BOX, 5.0, 0.5).within(&shown).collect();
        assert_eq!(faded, [shown]);
        let rounded: Vec<_> = Weight::of(BOX, 5.0, 1.0).within(&shown).collect();
        assert_eq!(rounded.len(), 2, "its right corners alone: {rounded:?}");
        assert!(!Weight::of(BOX, 0.0, 1.0).meets(&BOX));
    }
}
