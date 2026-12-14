//! The latch: a view walks its visible nodes into a render list, compares it with its record of
//! its last, and finds its damage
//! ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md),
//! [ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md),
//! [ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md),
//! [ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
//!
//! It works in two passes over the entries, both front to back. The walk places each node, emits
//! an entry for what is drawn, and compares it with the view's record: what changed of it is its
//! own damage, and a node changed or moved also damages where it was. The second pass, run only as
//! far back as the last entry with damage, builds the region opaque entries hide and takes it from
//! each entry's damage behind them; the part of a moved node's old place is taken too, unless its
//! order changed, since what was in front of it may now be behind. Nodes in the record and no
//! longer drawn damage their old place whole.

use std::ops::Range;

use yuna_types::{BufferRect, BufferSourceRect, FrameId, Point, Transform};

use crate::list::{Content, Entry, RenderList};
use crate::nodes::{Kind, Node, NodeStore, changed_since};
use crate::region::{DamageSet, Edges, Hidden, subtract_all};
use crate::tables::{Buffers, Descriptions};
use crate::transform::{apply_to_box, compose, inverse, map_rect};
use crate::view::{Look, LookContent, NO_RECORD, Record, View, ViewConfig};
use crate::{
    BUFFER_AGES, DAMAGE_RECTS, DescriptionIndex, ENTRIES_PER_LIST, Effects, Scene, UnknownView,
    ViewId,
};

/// What a latch gave.
#[derive(Debug)]
pub enum Latch {
    /// Nothing to draw: no batch applied since the view's last latch, or none that changed what it
    /// shows. No list is out.
    Unchanged,
    /// As many of the view's lists as its frames in flight are out: the view does not latch until
    /// the renderer returns one
    /// ([ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).
    Busy,
    /// The frame's list, for the renderer, which returns it
    /// ([`Scene::return_list`]) once the GPU has read it.
    List(RenderList),
}

/// The latch's scratch, kept by the scene so that its capacity is reused.
#[derive(Debug)]
pub(crate) struct LatchScratch {
    /// What the walk found of each entry, in the walk's order.
    work: Vec<EntryWork>,
    /// Each entry's opaque pieces, one after the other.
    opaque: Vec<Edges>,
    /// Each entry's content damage, one after the other.
    content: Vec<Edges>,
    pieces: Vec<Edges>,
    spare: Vec<Edges>,
    hidden: Hidden,
    /// This latch's damage, against the last list.
    damage: DamageSet,
    /// The damage of the ages, gathered.
    ages: DamageSet,
    /// The nodes the last walk visited, for the tests of what it skips.
    #[cfg(test)]
    pub(crate) visited: usize,
}

impl Default for LatchScratch {
    fn default() -> Self {
        LatchScratch {
            work: Vec::new(),
            opaque: Vec::new(),
            content: Vec::new(),
            pieces: Vec::new(),
            spare: Vec::new(),
            hidden: Hidden::new(),
            damage: DamageSet::new(Edges::default(), DAMAGE_RECTS),
            ages: DamageSet::new(Edges::default(), DAMAGE_RECTS),
            #[cfg(test)]
            visited: 0,
        }
    }
}

/// What the walk found of one entry.
#[derive(Debug, Clone)]
struct EntryWork {
    visible: Edges,
    own: Own,
    /// The place it had in the last list, when it changed or moved, and whether what is in front
    /// of it now also was then, so that what hides it now hid it then.
    old: Option<(Edges, bool)>,
    opaque: Range<usize>,
}

/// What changed in an entry.
#[derive(Debug, Clone)]
enum Own {
    Nothing,
    /// The whole of its visible region: new, moved, or changed in how it is drawn.
    Whole,
    /// Its content, in these rectangles of the scratch's `content`.
    Content(Range<usize>),
}

/// Where the walk stands at a node: the frame of its parent, passed down.
#[derive(Debug, Clone, Copy)]
struct Frame {
    /// The device pixel, before the view's transform, of the nearest corner snapped above: a
    /// window's, or the view's origin.
    anchor: (i64, i64),
    /// The node's origin relative to that corner, in logical units, summed down from it.
    rel: (f64, f64),
    /// The node's origin in logical units, summed down from the root.
    abs: (f64, f64),
    /// What it may draw: its box cut by every box and clip above, and by the view.
    clip: Edges,
    opacity: f32,
    /// The latest stamp of it and its ancestors.
    stamp: u64,
}

/// The nearest whole number, halves going up, as `yuna-motion`, the layout and the scene round
/// (ADR-0187): an exact half at a negative position rounds up too. Saturates far off the view.
fn round_half_up(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

/// A tolerance, in device pixels: a mapped edge this close to a whole pixel is taken as on it, the
/// error of the few divisions that map it. A sliver this thin holds no pixel's centre.
const ROUNDING_SLACK: f64 = 1e-6;

/// `value`, taken as the whole number it lies within [`ROUNDING_SLACK`] of, if it does.
fn settle(value: f64) -> f64 {
    let whole = value.round();
    if (value - whole).abs() < ROUNDING_SLACK {
        whole
    } else {
        value
    }
}

impl Scene {
    /// Latches `view` for `frame`: walks what it shows into a list from its pool, with each
    /// entry's damage and the view's for each buffer age. Returns [`Latch::Unchanged`] at once
    /// when no batch applied since its last latch, and after the walk when nothing it shows
    /// changed; [`Latch::Busy`] when as many lists as its frames in flight are out. A view's first
    /// list draws it whole.
    pub fn latch(
        &mut self,
        view: ViewId,
        frame: FrameId,
        effects: &mut Effects,
    ) -> Result<Latch, UnknownView> {
        effects.clear();
        let revision = self.revision;
        let Scene {
            nodes,
            buffers,
            descriptions,
            views,
            scratch,
            ..
        } = self;
        let view = views
            .get_mut(view.slot as usize)
            .filter(|place| place.generation == view.generation)
            .and_then(|place| place.view.as_mut())
            .ok_or(UnknownView)?;
        if view.latched_revision == Some(revision) {
            return Ok(Latch::Unchanged);
        }
        let Some(mut list) = view.take_home_list() else {
            return Ok(Latch::Busy);
        };
        let config = view.config;
        prepare(&mut list, frame, &config, descriptions);
        if view.record_of.len() < nodes.slots.len() {
            view.record_of.resize(nodes.slots.len(), NO_RECORD);
        }
        view.matched.clear();
        view.matched.resize(view.records.len(), false);
        view.next_records.clear();
        scratch.work.clear();
        scratch.opaque.clear();
        scratch.content.clear();

        let image = config.image_size();
        let mut walk = Walk {
            nodes,
            buffers,
            descriptions,
            origin: config.origin,
            scale: config.scale.get(),
            image,
            transform: config.transform,
            pixels: config.pixels(),
            list: &mut list,
            work: &mut scratch.work,
            opaque: &mut scratch.opaque,
            content: &mut scratch.content,
            pieces: &mut scratch.pieces,
            spare: &mut scratch.spare,
            records: &view.records,
            record_of: &view.record_of,
            matched: &mut view.matched,
            next: &mut view.next_records,
            full: false,
            #[cfg(test)]
            visited: 0,
        };
        if nodes.node(config.root).is_some() {
            let root = Frame {
                anchor: (0, 0),
                rel: (-config.origin.x, -config.origin.y),
                abs: (0.0, 0.0),
                clip: Edges {
                    x0: 0,
                    y0: 0,
                    x1: image.0,
                    y1: image.1,
                },
                opacity: 1.0,
                stamp: 0,
            };
            walk.visit(config.root.slot, &root);
        }
        effects.list_full = walk.full;
        #[cfg(test)]
        {
            scratch.visited = walk.visited;
        }

        scratch.damage.reset(config.pixels());
        hide_and_gather(scratch, &mut list);
        retire_records(view, &mut scratch.damage);
        view.latched_revision = Some(revision);
        let first = view.lists_latched == 0;
        if !first && scratch.damage.is_empty() {
            view.put_home(list);
            return Ok(Latch::Unchanged);
        }
        if !first {
            view.push_damage(&scratch.damage);
        }
        write_ages(view, &mut scratch.ages, &mut list);
        list.data.entries.reverse();
        for entry in &list.data.entries {
            if let Some(slot) = entry.buffer_slot {
                buffers.use_slot(slot);
            }
        }
        view.lists_latched += 1;
        Ok(Latch::List(list))
    }
}

/// Readies `list` for `frame` of a view of `config`: emptied, its copy of the colour descriptions
/// taken again if the table changed since.
fn prepare(
    list: &mut RenderList,
    frame: FrameId,
    config: &ViewConfig,
    descriptions: &Descriptions,
) {
    let data = &mut list.data;
    data.frame = frame;
    data.entries.clear();
    data.damage.clear();
    data.uploads.clear();
    data.known_ages = 0;
    data.width = config.width;
    data.height = config.height;
    if data.descriptions_version != Some(descriptions.version) {
        data.descriptions.clear();
        data.descriptions.extend(
            descriptions
                .entries
                .iter()
                .map(|entry| entry.as_ref().map(|interned| interned.description.clone())),
        );
        data.descriptions_version = Some(descriptions.version);
    }
}

/// The second pass, front to back, as far back as the last entry with damage: builds the region
/// opaque entries hide, takes it from the damage of each entry behind them, and gathers the
/// view's damage into the scratch's `damage`.
fn hide_and_gather(scratch: &mut LatchScratch, list: &mut RenderList) {
    let damage = &mut scratch.damage;
    scratch.hidden.clear();
    let last = scratch
        .work
        .iter()
        .rposition(|work| !matches!(work.own, Own::Nothing) || work.old.is_some());
    let through = last.map_or(0, |last| last + 1);
    for (work, entry) in scratch
        .work
        .iter()
        .zip(list.data.entries.iter_mut())
        .take(through)
    {
        let pieces = &mut scratch.pieces;
        pieces.clear();
        match &work.own {
            Own::Nothing => {}
            Own::Whole => pieces.push(work.visible),
            Own::Content(range) => {
                pieces.extend_from_slice(scratch.content.get(range.clone()).unwrap_or(&[]));
            }
        }
        if !pieces.is_empty() {
            // Once the damage covers the view, nothing more is taken from it.
            if !damage.is_whole() {
                subtract_all(pieces, scratch.hidden.rects(), &mut scratch.spare);
            }
            let mut bounds = Edges::default();
            for piece in pieces.iter() {
                damage.add(*piece);
                bounds = bounds.bounding(piece);
            }
            let bounds = bounds.intersection(&work.visible);
            entry.damage = (!bounds.is_empty()).then(|| bounds.to_pixel_rect());
        }
        if let Some((old, occludable)) = work.old {
            pieces.clear();
            pieces.push(old);
            if occludable && !damage.is_whole() {
                subtract_all(pieces, scratch.hidden.rects(), &mut scratch.spare);
            }
            for piece in pieces.iter() {
                damage.add(*piece);
            }
        }
        for rect in scratch.opaque.get(work.opaque.clone()).unwrap_or(&[]) {
            scratch.hidden.add(*rect);
        }
    }
}

/// Damages the old place of every node the view drew last time and not now, whole, and makes the
/// record of this walk the view's.
fn retire_records(view: &mut View, damage: &mut DamageSet) {
    for (record, matched) in view.records.iter().zip(&view.matched) {
        if !matched {
            damage.add(record.look.visible);
            if let Some(at) = view.record_of.get_mut(record.node.slot as usize) {
                *at = NO_RECORD;
            }
        }
    }
    for (index, record) in view.next_records.iter().enumerate() {
        if let Some(at) = view.record_of.get_mut(record.node.slot as usize) {
            // At most ENTRIES_PER_LIST records.
            *at = u32::try_from(index).unwrap_or(NO_RECORD);
        }
    }
    std::mem::swap(&mut view.records, &mut view.next_records);
    view.next_records.clear();
}

/// Writes into `list` the damage of each age its view knows: the union of the damage of that
/// many last lists, gathered in `ages`.
fn write_ages(view: &View, ages: &mut DamageSet, list: &mut RenderList) {
    // The first list knows no age; each after it knows one more, up to BUFFER_AGES.
    let known = usize::try_from(view.lists_latched)
        .unwrap_or(BUFFER_AGES)
        .min(BUFFER_AGES);
    ages.reset(view.config.pixels());
    let data = &mut list.data;
    for age in 1..=known {
        if let Some(damage) = view.ring_damage(age - 1) {
            ages.add_all(damage);
        }
        let start = data.damage.len();
        data.damage
            .extend(ages.rects().iter().map(|rect| rect.to_pixel_rect()));
        if let Some(range) = data.ages.get_mut(age - 1) {
            // At most BUFFER_AGES × (DAMAGE_RECTS + 1) rectangles.
            *range =
                u32::try_from(start).unwrap_or(0)..u32::try_from(data.damage.len()).unwrap_or(0);
        }
    }
    data.known_ages = known;
}

/// One walk of a view's tree.
struct Walk<'a> {
    nodes: &'a NodeStore,
    buffers: &'a Buffers,
    descriptions: &'a Descriptions,
    origin: Point,
    scale: f64,
    /// The view's image before its transform.
    image: (i64, i64),
    transform: Transform,
    pixels: Edges,
    list: &'a mut RenderList,
    work: &'a mut Vec<EntryWork>,
    opaque: &'a mut Vec<Edges>,
    content: &'a mut Vec<Edges>,
    pieces: &'a mut Vec<Edges>,
    spare: &'a mut Vec<Edges>,
    records: &'a [Record],
    record_of: &'a [u32],
    matched: &'a mut [bool],
    next: &'a mut Vec<Record>,
    /// Whether the list reached `ENTRIES_PER_LIST`: the walk stops.
    full: bool,
    #[cfg(test)]
    visited: usize,
}

impl Walk<'_> {
    /// A box at `rel` from the anchor, `width` by `height` logical units, in device pixels before
    /// the view's transform: each edge rounded relative to the anchor, so that two boxes sharing an
    /// edge share it in pixels, and a box keeps its size in pixels wherever its anchor goes.
    fn place(&self, anchor: (i64, i64), rel: (f64, f64), width: f64, height: f64) -> Edges {
        let s = self.scale;
        Edges {
            x0: anchor.0.saturating_add(round_half_up(rel.0 * s)),
            y0: anchor.1.saturating_add(round_half_up(rel.1 * s)),
            x1: anchor.0.saturating_add(round_half_up((rel.0 + width) * s)),
            y1: anchor.1.saturating_add(round_half_up((rel.1 + height) * s)),
        }
    }

    fn visit(&mut self, slot: u32, parent: &Frame) {
        if self.full {
            return;
        }
        let nodes = self.nodes;
        let Some(node) = nodes.at(slot) else {
            return;
        };
        #[cfg(test)]
        {
            self.visited += 1;
        }
        if node.inert {
            return;
        }
        let abs = (
            parent.abs.0 + node.position.x,
            parent.abs.1 + node.position.y,
        );
        let snaps = node.kind.group().is_some_and(|group| group.snaps_corner);
        let (anchor, rel) = if snaps {
            // A window's corner, snapped once from its position summed down the tree.
            (
                (
                    round_half_up((abs.0 - self.origin.x) * self.scale),
                    round_half_up((abs.1 - self.origin.y) * self.scale),
                ),
                (0.0, 0.0),
            )
        } else {
            (
                parent.anchor,
                (
                    parent.rel.0 + node.position.x,
                    parent.rel.1 + node.position.y,
                ),
            )
        };
        let place = self.place(anchor, rel, node.size.w, node.size.h);
        let mut clip = parent.clip.intersection(&place);
        if let Some(own) = node.clip {
            let own = self.place(anchor, (rel.0 + own.x, rel.1 + own.y), own.w, own.h);
            clip = clip.intersection(&own);
        }
        if clip.is_empty() {
            return;
        }
        let opacity = parent.opacity * node.opacity;
        if opacity <= 0.0 {
            return;
        }
        let frame = Frame {
            anchor,
            rel,
            abs,
            clip,
            opacity,
            stamp: parent.stamp.max(node.stamp),
        };
        match &node.kind {
            Kind::Group(group) => match group.axis {
                None => {
                    for &child in group.children.iter().rev() {
                        self.visit(child, &frame);
                    }
                }
                Some(axis) => {
                    // The children lie in order of position: those that may show are found by
                    // two binary searches, reaching back by the longest child.
                    let (low, high) = self.range_along(axis, &frame);
                    let lead = |child: &u32| nodes.at(*child).map_or(f64::MAX, |n| n.lead(axis));
                    let start = group
                        .children
                        .partition_point(|child| lead(child) + group.longest <= low);
                    let end = group.children.partition_point(|child| lead(child) < high);
                    for &child in group.children.get(start..end).unwrap_or(&[]).iter().rev() {
                        self.visit(child, &frame);
                    }
                }
            },
            Kind::Surface(surface) => {
                if surface.buffer.is_some() {
                    self.emit(slot, node, place, &frame);
                }
            }
            Kind::Fill(_) => self.emit(slot, node, place, &frame),
        }
    }

    /// The range along `axis`, in the group's own logical units, that its clip may show, widened
    /// by a device pixel each way so that rounding never hides a child that shows.
    fn range_along(&self, axis: crate::Axis, frame: &Frame) -> (f64, f64) {
        let s = self.scale;
        let (low, high, anchor, rel) = match axis {
            crate::Axis::Horizontal => (frame.clip.x0, frame.clip.x1, frame.anchor.0, frame.rel.0),
            crate::Axis::Vertical => (frame.clip.y0, frame.clip.y1, frame.anchor.1, frame.rel.1),
        };
        let local = |device: i64| (device as f64 - anchor as f64) / s - rel;
        (local(low) - 1.0 / s, local(high) + 1.0 / s)
    }

    fn emit(&mut self, slot: u32, node: &Node, place: Edges, frame: &Frame) {
        if self.list.data.entries.len() >= ENTRIES_PER_LIST {
            self.full = true;
            return;
        }
        let Some(drawing) = node.kind.drawing() else {
            return;
        };
        let id = self.nodes.id_at(slot);
        let (width, height) = self.image;
        let destination = map_rect(self.transform, place, width, height);
        // Where the renderer draws the node: its destination as the list gives it, cut to what 32
        // bits hold. What depends on where its content lands, its opaque region and its changes,
        // is worked out on it.
        let drawn = destination.cut_to_device_limit();
        let visible =
            map_rect(self.transform, frame.clip, width, height).intersection(&self.pixels);
        let (content, transform, generation, buffer_slot, look_content) = match &node.kind {
            Kind::Surface(surface) => {
                let Some(shown) = surface.buffer else {
                    return;
                };
                let Some(buffer) = self.buffers.id(shown.slot) else {
                    return;
                };
                let source = surface.source.unwrap_or(BufferSourceRect {
                    x: 0.0,
                    y: 0.0,
                    w: f64::from(shown.size.width),
                    h: f64::from(shown.size.height),
                });
                (
                    Content::Buffer {
                        buffer,
                        size: shown.size,
                        generation: surface.generation,
                        source,
                    },
                    compose(self.transform, surface.transform),
                    surface.generation,
                    Some(shown.slot),
                    LookContent::Buffer {
                        source: [source.x, source.y, source.w, source.h].map(f64::to_bits),
                        size: (shown.size.width, shown.size.height),
                    },
                )
            }
            Kind::Fill(fill) => {
                let colour = fill.colour;
                (
                    Content::Fill(colour),
                    Transform::Normal,
                    0,
                    None,
                    LookContent::Fill(
                        [colour.red, colour.green, colour.blue, colour.alpha].map(f32::to_bits),
                    ),
                )
            }
            Kind::Group(_) => return,
        };
        let radius = (drawing.radius * self.scale) as f32;
        let description = drawing
            .description
            .map(|index| (index, self.descriptions.generation(index)));

        let opaque_start = self.opaque.len();
        if frame.opacity >= 1.0 {
            // The place drawn, back in the view's image, before its transform.
            let drawn_place = map_rect(
                inverse(self.transform),
                drawn,
                self.pixels.x1,
                self.pixels.y1,
            );
            self.opaque_pieces(node, drawn_place, frame.clip, drawing.radius);
        }
        let opaque_range = opaque_start..self.opaque.len();
        let opaque = !opaque_range.is_empty() && self.covers(visible, opaque_range.clone());

        let look = Look {
            destination,
            visible,
            transform,
            opacity: frame.opacity.to_bits(),
            radius: radius.to_bits(),
            description,
            content: look_content,
            opaque,
        };
        let previous = self
            .record_of
            .get(slot as usize)
            .filter(|&&index| index != NO_RECORD)
            .and_then(|&index| Some((index as usize, self.records.get(index as usize)?)))
            .filter(|(_, record)| record.node == id);
        let (own, old, content_changed) = match previous {
            None => (Own::Whole, None, true),
            Some((index, record)) => {
                if let Some(matched) = self.matched.get_mut(index) {
                    *matched = true;
                }
                if record.look != look || record.stamp != frame.stamp {
                    let old = Some((record.look.visible, record.stamp == frame.stamp));
                    (Own::Whole, old, record.generation != generation)
                } else if record.generation != generation {
                    (
                        self.content_damage(
                            node,
                            record.generation,
                            &content,
                            transform,
                            drawn,
                            visible,
                        ),
                        None,
                        true,
                    )
                } else {
                    (Own::Nothing, None, false)
                }
            }
        };
        let uploads = match &node.kind {
            Kind::Surface(surface) if content_changed => {
                let start = self.list.data.uploads.len();
                self.list
                    .data
                    .uploads
                    .extend_from_slice(surface.history.steps());
                // At most ENTRIES_PER_LIST × UPLOAD_HISTORY steps.
                u32::try_from(start).unwrap_or(0)
                    ..u32::try_from(self.list.data.uploads.len()).unwrap_or(0)
            }
            _ => 0..0,
        };
        self.next.push(Record {
            node: id,
            stamp: frame.stamp,
            generation,
            look,
        });
        self.work.push(EntryWork {
            visible,
            own,
            old,
            opaque: opaque_range,
        });
        self.list.data.entries.push(Entry {
            node: id,
            content,
            destination: drawn.to_device_rect(),
            transform,
            opacity: frame.opacity,
            corner_radius: radius,
            description: description.map(|(index, _)| DescriptionIndex(index)),
            opaque,
            visible: visible.to_pixel_rect(),
            damage: None,
            buffer_slot,
            uploads,
        });
    }

    /// Pushes to `opaque` the pieces of the node's opaque region, in the view's pixels: each
    /// rectangle placed as a fraction of `place`, the box its content is drawn into, rounded
    /// inward; cut by its rounded corners' squares and by its clip. `place` is cut to the device
    /// limit, so that its sides, at most 2^31, are subtracted without overflow.
    fn opaque_pieces(&mut self, node: &Node, place: Edges, clip: Edges, radius: f64) {
        let Some(drawing) = node.kind.drawing() else {
            return;
        };
        if drawing.opaque.is_empty() || node.size.w <= 0.0 || node.size.h <= 0.0 {
            return;
        }
        let corner = (radius * self.scale).ceil() as i64;
        let bands = if corner > 0 {
            [
                Edges {
                    y0: place.y0.saturating_add(corner),
                    y1: place.y1.saturating_sub(corner),
                    ..place
                },
                Edges {
                    x0: place.x0.saturating_add(corner),
                    x1: place.x1.saturating_sub(corner),
                    ..place
                },
            ]
        } else {
            [place, Edges::default()]
        };
        let width = (place.x1 - place.x0) as f64;
        let height = (place.y1 - place.y0) as f64;
        let (image_width, image_height) = self.image;
        for rect in &drawing.opaque {
            let inner = Edges {
                x0: place
                    .x0
                    .saturating_add((rect.x / node.size.w * width).ceil() as i64),
                y0: place
                    .y0
                    .saturating_add((rect.y / node.size.h * height).ceil() as i64),
                x1: place
                    .x0
                    .saturating_add(((rect.x + rect.w) / node.size.w * width).floor() as i64),
                y1: place
                    .y0
                    .saturating_add(((rect.y + rect.h) / node.size.h * height).floor() as i64),
            };
            for band in &bands {
                let piece = inner.intersection(band).intersection(&clip);
                if !piece.is_empty() {
                    self.opaque
                        .push(map_rect(self.transform, piece, image_width, image_height));
                }
            }
        }
    }

    /// Whether the pieces `range` of `opaque` cover `visible` whole.
    fn covers(&mut self, visible: Edges, range: Range<usize>) -> bool {
        self.pieces.clear();
        self.pieces.push(visible);
        subtract_all(
            self.pieces,
            self.opaque.get(range).unwrap_or(&[]),
            self.spare,
        );
        self.pieces.is_empty()
    }

    /// A surface's damage since the content of generation `since`, mapped to the view's pixels
    /// through `drawn`, its destination cut to the device limit, pushed to `content`; or the whole
    /// entry when its history does not reach back that far.
    fn content_damage(
        &mut self,
        node: &Node,
        since: u64,
        content: &Content,
        transform: Transform,
        drawn: Edges,
        visible: Edges,
    ) -> Own {
        let (Kind::Surface(surface), Content::Buffer { source, .. }) = (&node.kind, content) else {
            return Own::Whole;
        };
        match changed_since(surface.history.steps(), since, surface.generation) {
            Some(None) => Own::Nothing,
            Some(Some(rect)) => {
                let start = self.content.len();
                let mapped = map_damage(rect, source, transform, drawn).intersection(&visible);
                if !mapped.is_empty() {
                    self.content.push(mapped);
                }
                Own::Content(start..self.content.len())
            }
            None => Own::Whole,
        }
    }
}

/// Where a change `rect` of a buffer shows in the view's pixels: through the source, the
/// transform and the destination, rounded outward, and one pixel wider on each side unless the
/// mapping is pixel for pixel, for a renderer that filters linearly. The destination is cut to the
/// device limit, so that its sides, at most 2^31, are subtracted without overflow.
fn map_damage(
    rect: BufferRect,
    source: &BufferSourceRect,
    transform: Transform,
    destination: Edges,
) -> Edges {
    let x0 = f64::from(rect.x).max(source.x);
    let y0 = f64::from(rect.y).max(source.y);
    let x1 = (f64::from(rect.x) + f64::from(rect.width)).min(source.x + source.w);
    let y1 = (f64::from(rect.y) + f64::from(rect.height)).min(source.y + source.h);
    if x1 <= x0 || y1 <= y0 || source.w <= 0.0 || source.h <= 0.0 {
        return Edges::default();
    }
    let normalised = (
        (x0 - source.x) / source.w,
        (x1 - source.x) / source.w,
        (y0 - source.y) / source.h,
        (y1 - source.y) / source.h,
    );
    let (first0, first1, second0, second1) = apply_to_box(transform, normalised);
    let width = (destination.x1 - destination.x0) as f64;
    let height = (destination.y1 - destination.y0) as f64;
    let (shown_width, shown_height) = if transform.swaps_axes() {
        (source.h, source.w)
    } else {
        (source.w, source.h)
    };
    let whole = |value: f64| value.fract() == 0.0;
    let exact = [source.x, source.y, source.w, source.h]
        .into_iter()
        .all(whole)
        && shown_width == width
        && shown_height == height;
    let margin = i64::from(!exact);
    let outward_low = |value: f64| settle(value).floor() as i64;
    let outward_high = |value: f64| settle(value).ceil() as i64;
    Edges {
        x0: destination
            .x0
            .saturating_add(outward_low(first0 * width))
            .saturating_sub(margin),
        y0: destination
            .y0
            .saturating_add(outward_low(second0 * height))
            .saturating_sub(margin),
        x1: destination
            .x0
            .saturating_add(outward_high(first1 * width))
            .saturating_add(margin),
        y1: destination
            .y0
            .saturating_add(outward_high(second1 * height))
            .saturating_add(margin),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_go_up_at_negative_positions_too() {
        assert_eq!(round_half_up(2.5), 3);
        assert_eq!(round_half_up(-2.5), -2);
        assert_eq!(round_half_up(-2.6), -3);
        assert_eq!(round_half_up(-0.5), 0);
        assert_eq!(
            (-2.5f64).round(),
            -3.0,
            "f64::round takes halves away from zero"
        );
    }

    #[test]
    fn a_change_maps_pixel_for_pixel_when_the_buffer_is_shown_as_it_is() {
        let source = BufferSourceRect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 50.0,
        };
        let destination = Edges {
            x0: 10,
            y0: 20,
            x1: 110,
            y1: 70,
        };
        let rect = BufferRect {
            x: 5,
            y: 6,
            width: 7,
            height: 8,
        };
        assert_eq!(
            map_damage(rect, &source, Transform::Normal, destination),
            Edges {
                x0: 15,
                y0: 26,
                x1: 22,
                y1: 34
            }
        );
        // Turned a half: the change shows mirrored on both axes.
        assert_eq!(
            map_damage(rect, &source, Transform::Rotate180, destination),
            Edges {
                x0: 10 + 100 - 12,
                y0: 20 + 50 - 14,
                x1: 10 + 100 - 5,
                y1: 20 + 50 - 6
            }
        );
    }

    #[test]
    fn a_change_of_a_scaled_buffer_widens_by_a_pixel() {
        let source = BufferSourceRect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        };
        let destination = Edges {
            x0: 0,
            y0: 0,
            x1: 150,
            y1: 150,
        };
        let rect = BufferRect {
            x: 10,
            y: 10,
            width: 10,
            height: 10,
        };
        assert_eq!(
            map_damage(rect, &source, Transform::Normal, destination),
            Edges {
                x0: 14,
                y0: 14,
                x1: 31,
                y1: 31
            }
        );
    }
}
