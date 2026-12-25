//! What a frame draws, decided before any call of Vulkan's: for each entry of a render list, the
//! rectangles where it shows, less what opaque entries in front hide, how the groups around it
//! weigh on it, and the numbers its shader takes
//! ([ADR-0217](../../../docs/adr/0217-a-group-faded-or-rounded-one-picture-an-image-only-where-its-layers-overlap.md)).

use std::ops::Range;

use yuna_scene::{Content, Damage, Entry, JOINED_DEPTH, JoinedGroup, RenderList};
use yuna_types::{BufferSourceRect, DeviceRect, PixelRect};

use crate::region::{REGION_RECTS, Region, bounding, intersection};

/// What an entry's pixels show: `CONTENTS` in `shaders/entry.frag`, by value, but for a fill,
/// which has a shader of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Contents {
    /// One colour.
    Fill = 0,
    /// A buffer, a texel a pixel.
    Copy = 1,
    /// A buffer drawn larger, on one axis at least: the bilinear filter.
    Linear = 2,
    /// A buffer drawn smaller: the area filter
    /// ([ADR-0124](../../../docs/adr/0124-x11-windows-across-outputs-of-different-scales.md)).
    Area = 3,
}

impl Contents {
    pub(crate) const ALL: [Contents; 4] = [
        Contents::Fill,
        Contents::Copy,
        Contents::Linear,
        Contents::Area,
    ];
}

/// How an entry's pixels join what is behind them: `JOIN` in `shaders/entry.frag`, by value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Join {
    /// They replace it, at alpha 1 whatever the buffer's.
    Replace = 0,
    /// They are blended over it.
    Blend = 1,
    /// They are blended over it, inside the entry's rounded corners.
    Rounded = 2,
}

impl Join {
    pub(crate) const ALL: [Join; 3] = [Join::Replace, Join::Blend, Join::Rounded];
}

/// The bytes of a pipeline's constants: those of `shaders/entry.frag`, the larger of the two. Every
/// device has 128.
pub(crate) const CONSTANTS: usize = 120;

/// A shader's constants, as its `push_constant` block lays them out.
pub(crate) type Constants = [u8; CONSTANTS];

/// Lays `values` out one after the other, the rest 0.
pub(crate) fn constants(values: &[f32]) -> Constants {
    let mut bytes = [0; CONSTANTS];
    for (four, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *four = value.to_ne_bytes();
    }
    bytes
}

/// A rectangle as the vertex shader takes it: x, y, width and height. No canvas is wider or higher
/// than 65,535 pixels.
pub(crate) type RectInstance = [u16; 4];

fn instance(rect: &PixelRect) -> RectInstance {
    [rect.x, rect.y, rect.width, rect.height].map(|side| u16::try_from(side).unwrap_or(u16::MAX))
}

/// A box whose corners are rounded, in the view's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Corners {
    /// Its left, top, right and bottom edges.
    edges: [f64; 4],
    /// Half a side at most.
    radius: f64,
}

impl Corners {
    /// Of `place` rounded by `radius` pixels; none if every pixel's centre lies inside.
    fn of(place: DeviceRect, radius: f32) -> Option<Corners> {
        let edges = edges_of(place);
        let radius = f64::from(radius)
            .min((edges[2] - edges[0]) / 2.0)
            .min((edges[3] - edges[1]) / 2.0);
        (radius > 0.5).then_some(Corners { edges, radius })
    }

    /// A box so large that it cuts no pixel.
    const NONE: Corners = Corners {
        edges: [-1e9, -1e9, 1e9, 1e9],
        radius: 1.0,
    };
}

/// The left, top, right and bottom edges of `place`.
fn edges_of(place: DeviceRect) -> [f64; 4] {
    [
        f64::from(place.x),
        f64::from(place.y),
        place.right() as f64,
        place.bottom() as f64,
    ]
}

/// How the groups around a draw weigh on it, where it is drawn: at most one's corners cut a pixel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Weight {
    opacity: f32,
    corners: Option<Corners>,
}

impl Weight {
    /// Outside every group faded or rounded.
    const NONE: Weight = Weight {
        opacity: 1.0,
        corners: None,
    };

    fn is_none(&self) -> bool {
        *self == Weight::NONE
    }
}

/// Where in the image drawn into lies the view's top-left pixel: at 0 in the view's own, elsewhere
/// in a picture's.
type Origin = [i64; 2];

/// What a draw shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source {
    /// The entry at this place in the list.
    Entry(usize),
    /// What a picture's image holds.
    Picture {
        /// The image's.
        depth: usize,
        /// Where in it the view's top-left pixel would lie.
        origin: Origin,
    },
}

/// Something drawn in some rectangles, one way.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Draw {
    pub(crate) source: Source,
    pub(crate) join: Join,
    /// Whether it is opaque, whatever its texels' alpha.
    pub(crate) solid: bool,
    weight: Weight,
    /// Where the view lies in the image it is drawn into.
    origin: Origin,
    /// Its rectangles, in [`Plan::rects`]: they never overlap.
    pub(crate) rects: Range<u32>,
}

/// A group's entries drawn apart into an image, which its own draws then join to what lies behind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picture {
    /// Its entries' steps: they end where the steps that join it begin.
    pub(crate) content: Range<usize>,
    /// Which image: the pictures it is within.
    pub(crate) depth: usize,
    /// What of the image is drawn into and read, cleared first.
    pub(crate) area: PixelRect,
}

/// One step of a plan.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Step {
    Draw(Draw),
    /// The picture that the draws just before it join, its content before them.
    Picture(Picture),
}

/// The sizes an image holds the pictures of one depth at, each whole, whatever the damage; 0 by 0 for
/// no picture.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct PictureSizes {
    /// Large enough for each group the list has drawn apart there, shown or hidden.
    pub(crate) listed: (u32, u32),
    /// Large enough for each this frame draws.
    pub(crate) drawn: (u32, u32),
}

/// The smallest size that holds `a` and `b`.
pub(crate) fn larger(a: (u32, u32), b: (u32, u32)) -> (u32, u32) {
    (a.0.max(b.0), a.1.max(b.1))
}

/// What a frame draws. Its storage is reused from frame to frame.
#[derive(Debug, Default)]
pub(crate) struct Plan {
    /// Front to back: to be taken from the last to the first.
    pub(crate) steps: Vec<Step>,
    /// Every rectangle, the steps' and those asked for since ([`Plan::push_region`]).
    pub(crate) rects: Vec<RectInstance>,
    /// The rectangles no opaque entry covers: black, before anything else.
    pub(crate) black: Range<u32>,
    /// What the image of each depth is for.
    pub(crate) pictures: [PictureSizes; JOINED_DEPTH],
    /// Whether groups may be drawn apart.
    apart: bool,
    /// Regions to work in.
    spare: Vec<Region>,
}

/// What a level of the plan draws: some entries of a list and the groups they hold, joined as
/// `weight` says, into the image `depth` pictures deep, or the view's at 0, at `origin`.
#[derive(Clone)]
struct Level<'a> {
    list: &'a RenderList,
    entries: Range<usize>,
    groups: &'a [JoinedGroup],
    weight: Weight,
    origin: Origin,
    depth: usize,
}

impl Plan {
    /// Decides what to draw of `list` into an image that is right but for `damage`.
    ///
    /// Front to back, each entry's opaque pieces ([`RenderList::opaque_pieces`]) replace what is
    /// behind, and are taken from what is left to draw: nothing is drawn behind them. The rest of
    /// the entry is blended. The scene leaves out of the damage what changes behind these pieces,
    /// so a pixel there must show nothing of it, even where a filter mixed in texels from outside
    /// the client's opaque region.
    ///
    /// A group the list names ([`RenderList::groups`]) is cut in two: where it does not weigh, its
    /// entries are drawn as any other; where it does, either each pixel shows one of them, drawn as
    /// the group weighs, or they are drawn apart, into a picture that is then joined so. What it
    /// weighs on hides nothing behind it. Without `apart`, no memory for a picture's image, every
    /// group is drawn the first way: where layers overlap, they show through one another.
    pub(crate) fn make(&mut self, list: &RenderList, damage: Damage<'_>, apart: bool) {
        self.steps.clear();
        self.rects.clear();
        self.apart = apart;
        self.pictures = [PictureSizes::default(); JOINED_DEPTH];
        if apart {
            self.size_pictures(list.groups(), 0);
        }
        let mut left = self.spare.pop().unwrap_or_default();
        fill_region(&mut left, list, damage);
        let all = Level {
            list,
            entries: 0..list.entries().len(),
            groups: list.groups(),
            weight: Weight::NONE,
            origin: [0; 2],
            depth: 0,
        };
        self.level(&all, &mut left);
        let start = self.next_rect();
        self.rects.extend(left.rects().iter().map(instance));
        self.black = start..self.next_rect();
        self.spare.push(left);
    }

    /// The places in the list of the entries drawn.
    pub(crate) fn entries(&self) -> impl Iterator<Item = usize> + use<'_> {
        self.steps.iter().filter_map(|step| match step {
            Step::Draw(Draw {
                source: Source::Entry(entry),
                ..
            }) => Some(*entry),
            Step::Draw(_) | Step::Picture(_) => None,
        })
    }

    /// Adds the rectangles of `damage`, none overlapping another, and gives their places.
    pub(crate) fn push_region(&mut self, list: &RenderList, damage: Damage<'_>) -> Range<u32> {
        let start = self.next_rect();
        let mut region = self.spare.pop().unwrap_or_default();
        fill_region(&mut region, list, damage);
        self.rects.extend(region.rects().iter().map(instance));
        self.spare.push(region);
        start..self.next_rect()
    }

    /// Counts each of `groups` drawn apart, at `depth` and below, in the sizes listed.
    fn size_pictures(&mut self, mut groups: &[JoinedGroup], depth: usize) {
        while let Some((group, held, rest)) = JoinedGroup::split_first(groups) {
            if group.apart
                && let Some(sizes) = self.pictures.get_mut(depth)
            {
                sizes.listed = larger(sizes.listed, Slots::of(group).size);
            }
            self.size_pictures(held, depth + usize::from(group.apart));
            groups = rest;
        }
    }

    /// Plans `level` in `left`, and takes from it what its entries hide.
    fn level(&mut self, level: &Level<'_>, left: &mut Region) {
        let mut end = level.entries.end;
        let mut next = JoinedGroup::split_first(level.groups);
        while end > level.entries.start && !left.is_empty() {
            match next.filter(|(group, _, _)| group.entries.end == end) {
                Some((group, held, rest)) => {
                    end = group.entries.start;
                    next = JoinedGroup::split_first(rest);
                    self.group(level, group, held, left);
                }
                None => {
                    end -= 1;
                    self.entry(level, end, left);
                }
            }
        }
    }

    /// Plans the entry at `index` in `left`, and takes from it what it hides.
    fn entry(&mut self, level: &Level<'_>, index: usize, left: &mut Region) {
        let Some(entry) = level.list.entries().get(index) else {
            return;
        };
        let weighed = !level.weight.is_none();
        let start = self.next_rect();
        for piece in level.list.opaque_pieces(index) {
            let Some(piece) = intersection(piece, entry.visible) else {
                continue;
            };
            self.push_inside(left, piece, level.origin);
            if weighed {
                // What is drawn behind it would show through.
                left.subtract_exactly(piece);
            } else {
                left.subtract(piece);
            }
        }
        let source = Source::Entry(index);
        let join = match level.weight.corners {
            _ if !weighed => Join::Replace,
            None => Join::Blend,
            Some(_) => Join::Rounded,
        };
        self.push_draw(level, source, (join, true), start);
        let start = self.next_rect();
        self.push_inside(left, entry.visible, level.origin);
        let rounded = level.weight.corners.is_some()
            || Corners::of(entry.destination, entry.corner_radius).is_some();
        let join = if rounded { Join::Rounded } else { Join::Blend };
        self.push_draw(level, source, (join, false), start);
    }

    /// Plans `group`, one of `level`'s, and the groups it holds, `held`, in `left`, and takes from
    /// it what they hide.
    fn group(
        &mut self,
        level: &Level<'_>,
        group: &JoinedGroup,
        held: &[JoinedGroup],
        left: &mut Region,
    ) {
        // What of it is to draw, then less its corners' squares.
        let mut rest = self.spare.pop().unwrap_or_default();
        rest.set_inside(left, group.visible);
        if rest.is_empty() {
            self.spare.push(rest);
            return;
        }
        let faded = group.opacity < 1.0;
        let inside = Level {
            entries: group.entries.clone(),
            groups: held,
            ..level.clone()
        };
        let weight = Weight {
            opacity: level.weight.opacity * group.opacity,
            corners: level.weight.corners,
        };
        // Its corners never lie where another's cut too: the scene has such a group drawn apart.
        // Without memory for its image, its own alone cut there.
        let at_corners = Weight {
            corners: Corners::of(group.destination, group.corner_radius),
            ..weight
        };
        let apart = group.apart && self.apart;
        let picture = apart.then(|| self.picture(&inside, group, &rest)).flatten();
        let mut corner = self.spare.pop().unwrap_or_default();
        let mut corners = self.spare.pop().unwrap_or_default();
        corners.clear();
        let cut = Level {
            weight: at_corners,
            ..inside.clone()
        };
        for (square, slot) in Slots::of(group).corners() {
            corner.set_inside(&rest, square);
            if corner.is_empty() {
                continue;
            }
            corners.append(&corner);
            rest.subtract_exactly(square);
            if apart {
                self.push_picture(&cut, slot, &corner);
            }
        }
        if !apart {
            corner.clear();
            corner.append(&corners);
            self.level(&cut, &mut corner);
        }
        if faded {
            let level = Level {
                weight,
                ..inside.clone()
            };
            if apart {
                self.push_picture(&level, Slots::of(group).origin, &rest);
            } else {
                self.level(&level, &mut rest);
            }
        }
        if let Some(picture) = picture {
            self.steps.push(Step::Picture(picture));
        }
        if !faded {
            // As if it were not there: what lies behind is hidden as anywhere else.
            let before = rest.area();
            self.level(&inside, &mut rest);
            if rest.area() < before {
                self.keep(
                    left,
                    group.visible,
                    [&rest, &corners],
                    !level.weight.is_none(),
                );
            }
        }
        self.spare.extend([rest, corner, corners]);
    }

    /// Plans what `group` shows of `left` apart, `inside` it, into the image of its depth.
    fn picture(
        &mut self,
        inside: &Level<'_>,
        group: &JoinedGroup,
        left: &Region,
    ) -> Option<Picture> {
        let start = self.steps.len();
        let slots = Slots::of(group);
        let whole = (group.opacity < 1.0).then_some((group.visible, slots.origin));
        let corners = whole.is_none().then(|| slots.corners());
        let mut part = self.spare.pop().unwrap_or_default();
        let mut area = None;
        for (zone, origin) in whole.into_iter().chain(corners.into_iter().flatten()) {
            part.set_inside(left, zone);
            let Some(bounds) = part.bounds() else {
                continue;
            };
            let bounds = moved(bounds, origin);
            area = Some(area.map_or(bounds, |area| bounding(area, bounds)));
            let level = Level {
                weight: Weight::NONE,
                origin,
                depth: inside.depth + 1,
                ..inside.clone()
            };
            self.level(&level, &mut part);
        }
        self.spare.push(part);
        let area = area?;
        if let Some(sizes) = self.pictures.get_mut(inside.depth) {
            sizes.drawn = larger(sizes.drawn, slots.size);
        }
        Some(Picture {
            content: start..self.steps.len(),
            depth: inside.depth,
            area,
        })
    }

    /// Joins the picture `level` drew, at `origin` in its image, in `region`.
    fn push_picture(&mut self, level: &Level<'_>, origin: Origin, region: &Region) {
        let start = self.next_rect();
        let rects = region.rects().iter();
        self.rects
            .extend(rects.map(|&rect| instance(&moved(rect, level.origin))));
        let source = Source::Picture {
            depth: level.depth,
            origin,
        };
        let join = match level.weight.corners {
            Some(_) => Join::Rounded,
            None => Join::Blend,
        };
        self.push_draw(level, source, (join, false), start);
    }

    /// Makes `left`, in `place`, the rectangles `parts` hold, none sharing a pixel: unless that cuts
    /// it into more than [`REGION_RECTS`], when what is hidden may be drawn too, not `exactly`.
    fn keep(&mut self, left: &mut Region, place: PixelRect, parts: [&Region; 2], exactly: bool) {
        let mut kept = self.spare.pop().unwrap_or_default();
        kept.clear();
        kept.append(left);
        kept.subtract_exactly(place);
        for part in parts {
            kept.append(part);
        }
        if exactly || kept.rects().len() <= REGION_RECTS.max(left.rects().len()) {
            std::mem::swap(left, &mut kept);
        }
        self.spare.push(kept);
    }

    /// Pushes what of `rect` lies in `region`, in an image where the view lies at `origin`.
    fn push_inside(&mut self, region: &Region, rect: PixelRect, origin: Origin) {
        let parts = region.rects().iter();
        self.rects.extend(
            parts
                .filter_map(|&held| intersection(held, rect))
                .map(|part| instance(&moved(part, origin))),
        );
    }

    /// Pushes the draw of `source` at `level`, joined as said and solid or not, in the rectangles
    /// from `start`.
    fn push_draw(
        &mut self,
        level: &Level<'_>,
        source: Source,
        (join, solid): (Join, bool),
        start: u32,
    ) {
        let rects = start..self.next_rect();
        if !rects.is_empty() {
            self.steps.push(Step::Draw(Draw {
                source,
                join,
                solid,
                weight: level.weight,
                origin: level.origin,
                rects,
            }));
        }
    }

    /// The place of the next rectangle: a list's entries times a region's rectangles stay far
    /// below 32 bits.
    fn next_rect(&self) -> u32 {
        u32::try_from(self.rects.len()).unwrap_or(u32::MAX)
    }
}

/// `rect` of the view, in an image where the view lies at `origin`, which holds it.
fn moved(rect: PixelRect, [x, y]: Origin) -> PixelRect {
    let along = |at: u32, by: i64| u32::try_from(i64::from(at) + by).unwrap_or(0);
    PixelRect {
        x: along(rect.x, x),
        y: along(rect.y, y),
        ..rect
    }
}

/// Where what a group shows apart goes in its image: all of it from the image's corner if it is
/// faded, else its corners' squares alone, side by side.
struct Slots {
    /// The squares, and where the view lies in the image for each.
    squares: [Option<(PixelRect, Origin)>; 4],
    /// Where it lies for all the group shows, when that is in the image.
    origin: Origin,
    /// What of the image they take.
    size: (u32, u32),
}

impl Slots {
    fn of(group: &JoinedGroup) -> Slots {
        let origin_at = |rect: PixelRect, slot: (u32, u32)| {
            [
                i64::from(slot.0) - i64::from(rect.x),
                i64::from(slot.1) - i64::from(rect.y),
            ]
        };
        let origin = origin_at(group.visible, (0, 0));
        let mut squares = [None; 4];
        let faded = group.opacity < 1.0;
        let first = group.corners().next();
        let mut size = (0, 0);
        for (place, square) in squares.iter_mut().zip(group.corners()) {
            let past = |at: u32, first: u32, side: u32| if at == first { 0 } else { side };
            let slot = first.map_or((0, 0), |first| {
                // Each column is as wide in both rows, each row as high in both columns: side by
                // side they take no more than what the group shows.
                (
                    past(square.x, first.x, first.width),
                    past(square.y, first.y, first.height),
                )
            });
            size = (
                size.0.max(slot.0 + square.width),
                size.1.max(slot.1 + square.height),
            );
            let origin = if faded {
                origin
            } else {
                origin_at(square, slot)
            };
            *place = Some((square, origin));
        }
        if faded {
            size = (group.visible.width, group.visible.height);
        }
        Slots {
            squares,
            origin,
            size,
        }
    }

    fn corners(&self) -> impl Iterator<Item = (PixelRect, Origin)> + use<> {
        self.squares.into_iter().flatten()
    }
}

/// Makes `region` what `damage` says of `list`'s view, cut to it.
fn fill_region(region: &mut Region, list: &RenderList, damage: Damage<'_>) {
    let (width, height) = list.size();
    let whole = PixelRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    region.clear();
    match damage {
        Damage::Whole => region.add(whole),
        Damage::Rects(rects) => {
            for &rect in rects {
                if let Some(rect) = intersection(rect, whole) {
                    region.add(rect);
                }
            }
        }
    }
}

/// What a pixel shows: the numbers `shaders/entry.frag` takes for it, but how it joins what is
/// behind.
struct Shown {
    contents: Contents,
    /// Its own opacity and corners.
    opacity: f32,
    corners: Corners,
    /// The pixel of the view whose corner shows `texel`.
    pixel: [f64; 2],
    colour: [f32; 4],
    stride: [f64; 4],
    bounds: [f64; 4],
    texel: [f64; 2],
}

impl Shown {
    /// An opaque black, in place of what lacks its buffer.
    const BLACK: Shown = Shown {
        contents: Contents::Fill,
        opacity: 1.0,
        corners: Corners::NONE,
        pixel: [0.0; 2],
        colour: [0.0, 0.0, 0.0, 1.0],
        stride: [0.0; 4],
        bounds: [0.0; 4],
        texel: [0.0; 2],
    };

    /// A picture, a texel a pixel, the view lying at `origin` in its image.
    fn picture(origin: Origin, at: Origin) -> Shown {
        // Counted from a pixel of the image drawn into, so that no number is far from the pixels
        // drawn.
        let pixel = at.map(|at| (-at) as f64);
        Shown {
            contents: Contents::Copy,
            pixel,
            stride: [1.0, 0.0, 0.0, 1.0],
            texel: [pixel[0] + origin[0] as f64, pixel[1] + origin[1] as f64],
            ..Shown::BLACK
        }
    }
}

impl Draw {
    /// How it is drawn into an image of `size` pixels, and its shader's constants; `entry` is its
    /// own. None when the part of its buffer the entry names is empty or outside the buffer.
    pub(crate) fn shown(
        &self,
        entry: Option<&Entry>,
        size: (u32, u32),
    ) -> Option<(Contents, Constants)> {
        let shown = match self.source {
            Source::Entry(_) => shown(entry?)?,
            Source::Picture { origin, .. } => Shown::picture(origin, self.origin),
        };
        Some((shown.contents, self.constants(&shown, size)))
    }

    /// The constants of a black fill in its place, for an entry that lacks its buffer.
    pub(crate) fn black(&self, size: (u32, u32)) -> Constants {
        self.constants(&Shown::BLACK, size)
    }

    fn constants(&self, shown: &Shown, size: (u32, u32)) -> Constants {
        let origin = self.origin.map(|at| at as f64);
        let single = |values: [f64; 4]| values.map(|value| value as f32);
        // From the view's pixels to the image's: whole numbers, so that what the shader counts from
        // them does not depend on the image.
        let edges = |corners: &Corners| {
            let [left, top, right, bottom] = corners.edges;
            single([
                left + origin[0],
                top + origin[1],
                right + origin[0],
                bottom + origin[1],
            ])
        };
        let [to_clip_x, to_clip_y] = to_clip(size);
        let [left, top, right, bottom] = edges(&shown.corners);
        let around = self.weight.corners.unwrap_or(Corners::NONE);
        let [group_left, group_top, group_right, group_bottom] = edges(&around);
        let [red, green, blue, alpha] = shown.colour;
        let [u_x, v_x, u_y, v_y] = single(shown.stride);
        let [near_u, near_v, far_u, far_v] = single(shown.bounds);
        // In the order of `shaders/entry.frag`'s block.
        constants(&[
            to_clip_x,
            to_clip_y,
            (shown.pixel[0] + origin[0]) as f32,
            (shown.pixel[1] + origin[1]) as f32,
            left,
            top,
            right,
            bottom,
            red,
            green,
            blue,
            alpha,
            u_x,
            v_x,
            u_y,
            v_y,
            near_u,
            near_v,
            far_u,
            far_v,
            shown.texel[0] as f32,
            shown.texel[1] as f32,
            shown.opacity * self.weight.opacity,
            shown.corners.radius as f32,
            group_left,
            group_top,
            group_right,
            group_bottom,
            around.radius as f32,
            if self.solid { 1.0 } else { 0.0 },
        ])
    }
}

/// What `entry` shows; none when the part of its buffer it names is empty or outside the buffer.
fn shown(entry: &Entry) -> Option<Shown> {
    let destination = entry.destination;
    let (width, height) = (f64::from(destination.width), f64::from(destination.height));
    let edges = edges_of(destination);
    let pixel = [entry.visible.x, entry.visible.y].map(f64::from);
    let mut colour = [0.0; 4];
    let mut stride = [0.0; 4];
    let mut bounds = [0.0; 4];
    let mut texel = [0.0; 2];
    let contents = match entry.content {
        Content::Fill(fill) => {
            colour = [
                fill.red * fill.alpha,
                fill.green * fill.alpha,
                fill.blue * fill.alpha,
                fill.alpha,
            ];
            Contents::Fill
        }
        Content::Buffer {
            size: buffer,
            source,
            ..
        } => {
            let (left, top) = (edges[0], edges[1]);
            let (u, v) = entry.buffer_point(left, top)?;
            let (u_right, v_right) = entry.buffer_point(edges[2], top)?;
            let (u_below, v_below) = entry.buffer_point(left, edges[3])?;
            stride = [
                (u_right - u) / width,
                (v_right - v) / width,
                (u_below - u) / height,
                (v_below - v) / height,
            ];
            let at = entry.buffer_point(pixel[0], pixel[1])?;
            texel = [at.0, at.1];
            // Never a texel outside the source, nor outside the buffer.
            let far = |start: f64, length: f64, side: u32| (start + length).min(f64::from(side));
            let near = [source.x.max(0.0), source.y.max(0.0)];
            let far = [
                far(source.x, source.w, buffer.width),
                far(source.y, source.h, buffer.height),
            ];
            if near[0] >= far[0] || near[1] >= far[1] {
                return None;
            }
            bounds = [near[0], near[1], far[0], far[1]];
            let inside =
                near == [source.x, source.y] && far == [source.x + source.w, source.y + source.h];
            let turned = if entry.transform.swaps_axes() {
                (height, width)
            } else {
                (width, height)
            };
            let contents = contents(source, turned, inside);
            if contents == Contents::Linear {
                // The centres of the outermost texels the source touches, where the filter reads
                // each of them alone: past them it would mix in one outside the source.
                for axis in 0..2 {
                    bounds[axis] = bounds[axis].floor() + 0.5;
                    bounds[axis + 2] = bounds[axis + 2].ceil() - 0.5;
                }
            }
            contents
        }
    };
    Some(Shown {
        contents,
        opacity: entry.opacity,
        corners: Corners::of(destination, entry.corner_radius).unwrap_or(Corners::NONE),
        pixel,
        colour,
        stride,
        bounds,
        texel,
    })
}

/// 2 over each side of `size`: what takes a pixel to Vulkan's clip space, from -1 to 1.
pub(crate) fn to_clip(size: (u32, u32)) -> [f32; 2] {
    [2.0 / size.0 as f32, 2.0 / size.1 as f32]
}

/// How `source`, wholly inside its buffer or not, is drawn on `pixels`, its size as the buffer
/// lies: copied where each texel falls on a pixel; averaged where it shrinks; else the bilinear
/// filter, a buffer stretched to another aspect included.
fn contents(source: BufferSourceRect, pixels: (f64, f64), inside: bool) -> Contents {
    let whole = |value: f64| value.fract() == 0.0;
    if source.w == pixels.0 && source.h == pixels.1 && whole(source.x) && whole(source.y) && inside
    {
        Contents::Copy
    } else if source.w >= pixels.0 && source.h >= pixels.1 && (source.w, source.h) != pixels {
        Contents::Area
    } else {
        Contents::Linear
    }
}

#[cfg(test)]
mod tests {
    use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps};
    use yuna_scene::{
        Batch, Colour, Effects, Filter, Latch, NodeId, Owner, Scene, SceneId, ViewConfig, ZOrder,
    };
    use yuna_types::{FrameId, Point, Scale, Size, Transform};

    use super::*;

    /// The list of a view of 100 by 100 pixels: an opaque wallpaper, on it a group of 80 by 80 faded
    /// or rounded, of an opaque fill under another half as wide, which says it is opaque or not.
    fn list(opacity: f32, radius: f64, told: bool) -> RenderList {
        let mut scene = Scene::new(SceneId(1));
        let mut batch = Batch::new();
        let mut effects = Effects::new();
        let mut node = || scene.new_node_id(Owner::Yuna);
        let [root, wallpaper, group, below, above]: [NodeId; 5] = std::array::from_fn(|_| node());
        let all = Size { w: 80.0, h: 80.0 };
        let view = Size { w: 100.0, h: 100.0 };
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, view);
        batch.create_group(group, Some(root), ZOrder::Top);
        batch.set_position(group, Point { x: 10.0, y: 10.0 });
        batch.set_size(group, all);
        batch.set_opacity(group, opacity);
        batch.set_corner_radius(group, radius);
        let half = Size { w: 40.0, ..all };
        for (fill, under, size, told) in [
            (wallpaper, root, view, true),
            (below, group, all, true),
            (above, group, half, told),
        ] {
            batch.create_fill(fill, Some(under), ZOrder::Top);
            let colour = Colour {
                red: 1.0,
                green: 0.0,
                blue: 0.0,
                alpha: 1.0,
            };
            batch.set_colour(fill, colour);
            batch.set_size(fill, size);
            if told {
                batch.set_opaque_region(fill, &[yuna_types::Rect::new(0.0, 0.0, size.w, size.h)]);
            }
        }
        // Over the wallpaper.
        batch.move_node(group, Some(root), ZOrder::Top);
        scene.apply(&batch, &mut effects).expect("a scene");
        let config = ViewConfig {
            root,
            origin: Point::default(),
            scale: Scale::ONE,
            transform: Transform::Normal,
            width: 100,
            height: 100,
            frames_in_flight: 1,
            steps: FinalSteps::NONE,
            target: BlendTarget::sdr(BlendFormat::Unorm8),
            filter: Filter::OUTPUT,
            copies: None,
        };
        let view = scene.add_view(config).expect("a view");
        match scene.latch(view, FrameId(1), &mut effects) {
            Ok(Latch::List(list)) => list,
            other => panic!("a list: {other:?}"),
        }
    }

    /// The draws and the pictures of `list`'s group, drawn whole.
    fn steps(list: &RenderList, apart: bool) -> (usize, usize) {
        let mut plan = Plan::default();
        plan.make(list, Damage::Whole, apart);
        let pictures = plan
            .steps
            .iter()
            .filter(|step| matches!(step, Step::Picture(_)));
        let pictures = pictures.count();
        let behind = plan.steps.iter().filter(|step| draws(step, 0)).count();
        (plan.steps.len() - pictures - behind, pictures)
    }

    fn draws(step: &Step, entry: usize) -> bool {
        matches!(step, Step::Draw(draw) if draw.source == Source::Entry(entry))
    }

    /// The pixels of the entry at `index` that `plan` draws.
    fn drawn(plan: &Plan, index: usize) -> u64 {
        let draws = plan.steps.iter().filter(|step| draws(step, index));
        let rects = draws.flat_map(|step| match step {
            Step::Draw(draw) => &plan.rects[draw.rects.start as usize..draw.rects.end as usize],
            Step::Picture(_) => &[],
        });
        rects
            .map(|&[_, _, width, height]| u64::from(width) * u64::from(height))
            .sum()
    }

    #[test]
    fn a_group_is_drawn_apart_only_where_there_is_memory_for_its_image() {
        let list = list(0.5, 0.0, false);
        // Its two fills into the image, then the image.
        assert_eq!(steps(&list, true), (3, 1));
        // The two fills, each at the group's opacity.
        assert_eq!(steps(&list, false), (2, 0));
        let mut plan = Plan::default();
        plan.make(&list, Damage::Whole, false);
        assert_eq!(plan.pictures, [PictureSizes::default(); JOINED_DEPTH]);
    }

    #[test]
    fn the_four_corners_of_a_group_are_drawn_at_once() {
        // Each fill at the corners, then elsewhere.
        assert_eq!(steps(&list(1.0, 9.0, true), true), (4, 0));
    }

    #[test]
    fn what_a_rounded_group_hides_in_its_middle_is_not_drawn() {
        for told in [true, false] {
            let mut plan = Plan::default();
            plan.make(&list(1.0, 9.0, told), Damage::Whole, true);
            // The wallpaper shows around the group's box, and in its corners' four squares.
            assert_eq!(drawn(&plan, 0), 100 * 100 - 80 * 80 + 4 * 9 * 9);
        }
    }
}
