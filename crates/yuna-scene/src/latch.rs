//! The latch: a view walks its visible nodes into a render list, compares it with its record of
//! its last, and finds its damage
//! ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md),
//! [ADR-0187](../../../docs/adr/0187-coordinate-spaces-a-windows-corner-snapped-once-the-scale-in-120ths.md),
//! [ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md),
//! [ADR-0189](../../../docs/adr/0189-the-latch-measured-ordered-groups-counts-at-each-push-timed-on-the-owners-go.md)).
//!
//! It works in two passes, both front to back. The walk places each node, writes the entry for
//! what is drawn into the view's next record, and compares it with the last record: what changed
//! of it is its own damage, and a node changed or moved also damages where it was. The walk keeps
//! aside the changed entries and every entry's opaque pieces. The second pass reads the changed
//! entries alone: in front of each, it adds to the region opaque entries hide the pieces that
//! overlap some damage behind them, and takes that region from the entry's damage; the part of a
//! moved node's old place is taken too, unless its order changed, since what was in front of it
//! may now be behind. Nodes in the record and no longer drawn damage their old place whole. When
//! the latch gives a list, it fills it from the record, back to front.
//!
//! The lock and the view's filter act in the walk, so that what they hide is found by the same
//! comparison: at the root, the lock keeps only what it shows; at each node, the filter leaves a
//! cursor out or draws a node never captured as a blank, an opaque black fill, and walks nothing
//! below it.
//!
//! A snapshot and a preview stand for the group of the window they draw: the walk goes on into
//! that group from their place, by the same code, `THROUGH` saying so. A preview's nodes are the
//! store's; a snapshot's its own frozen copies. What is drawn through them is stretched, and
//! recorded by the snapshot or preview and the node together, since a view may draw a window
//! several times. The walk goes through one at a time: it draws neither inside another.
//!
//! A group faded or rounded weighs on what it holds, which the renderer joins as one picture
//! (`latch/groups.rs`): the walk names it in the list, and its entries' opaque pieces hide nothing
//! behind it where it weighs. A change of it is a change of each of its entries.
//!
//! The walk costs every node the view shows whatever changed, about 1,100 instructions an entry
//! counted with its case's batch and the list's return (the crate's documentation, *Its costs*);
//! the second pass costs the changed entries and the opaque pieces in front of them.

mod groups;

use std::ops::Range;

use rustc_hash::FxHashMap;
use yuna_types::{BufferRect, BufferSourceRect, FrameId, Point, Rect, Size, Transform};

use crate::groups::{GroupRecord, JoinedGroup};
use crate::list::{Content, Entry, RenderList, Through, ThroughRun};
use crate::nodes::{Drawing, Group, Kind, Marks, Node, NodeStore, changed_since};
use crate::region::{Coalescer, DamageSet, Edges, Hidden, bounding_all, subtract_all};
use crate::scene::ViewSlot;
use crate::snapshots::FrozenNode;
use crate::tables::{Buffers, Descriptions};
use crate::transform::{apply_to_box, compose, inverse, map_rect};
use crate::view::{NO_RECORD, Record, View, ViewConfig};
use crate::{
    BUFFER_AGES, Colour, DAMAGE_RECTS, DescriptionIndex, ENTRIES_PER_LIST, Effects, NodeId,
    Placement, Scene, UnknownView, ViewId,
};

/// What a capture draws in place of a node never captured: opaque black.
const BLANK: Colour = Colour {
    red: 0.0,
    green: 0.0,
    blue: 0.0,
    alpha: 1.0,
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
    /// The entries the walk found changed, moved or new, in the walk's order.
    changed: Vec<ChangedEntry>,
    /// The entries with opaque pieces, in the walk's order.
    opaque_runs: Vec<OpaqueRun>,
    /// Each entry's opaque pieces, one after the other.
    opaque: Vec<Edges>,
    /// Each entry's content damage, one after the other.
    content: Vec<Edges>,
    /// Where groups are drawn another way than in the last list, though nothing of them changed.
    reweighed: Vec<Edges>,
    /// For each of `changed`, a box holding what it and the changed entries behind it may lose
    /// to an opaque entry in front: an opaque piece outside it hides nothing that changed.
    behind: Vec<Edges>,
    pieces: Vec<Edges>,
    spare: Vec<Edges>,
    hidden: Hidden,
    coalescer: Coalescer,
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
            changed: Vec::new(),
            opaque_runs: Vec::new(),
            opaque: Vec::new(),
            content: Vec::new(),
            reweighed: Vec::new(),
            behind: Vec::new(),
            pieces: Vec::new(),
            spare: Vec::new(),
            hidden: Hidden::new(),
            coalescer: Coalescer::new(),
            damage: DamageSet::new(Edges::default(), DAMAGE_RECTS),
            ages: DamageSet::new(Edges::default(), DAMAGE_RECTS),
            #[cfg(test)]
            visited: 0,
        }
    }
}

/// An entry the walk found changed, moved or new.
#[derive(Debug, Clone)]
struct ChangedEntry {
    /// Its index in the walk's order.
    entry: u32,
    visible: Edges,
    own: Own,
    /// The place it had in the last list, when it changed or moved, and whether what is in front
    /// of it now also was then, so that what hides it now hid it then.
    old: Option<(Edges, bool)>,
}

/// An entry's opaque pieces: its index in the walk's order, front to back, and where its pieces lie
/// among all the entries'; then those that hide what lies behind every group left since, the same
/// ones for an entry in no named group.
#[derive(Debug, Clone)]
pub(crate) struct OpaqueRun {
    pub(crate) entry: u32,
    pub(crate) pieces: Range<usize>,
    pub(crate) hiding: Range<usize>,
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
    /// window's root surface's, a window's, or the view's origin.
    anchor: (i64, i64),
    /// The node's origin relative to that corner, in logical units, summed down from it: through a
    /// snapshot or a preview, in its window's units.
    rel: (f64, f64),
    /// The node's origin in the view's logical units, summed down from the root.
    abs: (f64, f64),
    /// What it may draw: its box cut by every box and clip above, and by the view.
    clip: Edges,
    /// Its opacity within the innermost named group.
    opacity: f32,
    /// The latest stamp of it and its ancestors up to the view's root, whose own is not counted.
    stamp: u64,
}

/// The nearest whole number, halves going up, as `yuna-motion`, the layout and the scene round
/// (ADR-0187): an exact half at a negative position rounds up too. Saturates far off the view.
fn round_half_up(value: f64) -> i64 {
    floor_to_i64(value + 0.5)
}

/// The largest whole number not above `value`, as `value.floor() as i64` gives it: saturated past
/// `i64`'s range, 0 for NaN. Written out because `f64::floor` is a call into libm on the baseline
/// x86-64, which has no rounding instruction, and the walk rounds every edge it places.
fn floor_to_i64(value: f64) -> i64 {
    // `as` cuts towards zero and saturates. A value with a fraction below zero lies under its cut;
    // past 2^53 every float is whole, and the cut is exact.
    let whole = value as i64;
    if (whole as f64) > value {
        whole.saturating_sub(1)
    } else {
        whole
    }
}

/// The smallest whole number not below `value`, as `value.ceil() as i64` gives it, written out
/// as [`floor_to_i64`] is.
fn ceil_to_i64(value: f64) -> i64 {
    let whole = value as i64;
    if (whole as f64) < value {
        whole.saturating_add(1)
    } else {
        whole
    }
}

/// A tolerance, in device pixels: a mapped edge this close to a whole pixel is taken as on it, the
/// error of the few divisions that map it. A sliver this thin holds no pixel's centre.
const ROUNDING_SLACK: f64 = 1e-6;

/// `value` rounded down, a value within [`ROUNDING_SLACK`] below a whole number taken as it: a
/// window's offset rounded up, which an X11 window gives in its own pixels divided by XWayland's
/// scale, a division `f64` does not hold exactly (13 / 1.5 × 1.5 may fall short of 13).
fn floor_settled(value: f64) -> i64 {
    floor_to_i64(value + ROUNDING_SLACK)
}

/// `value` rounded to the nearest, halves up, a value within [`ROUNDING_SLACK`] below a half taken
/// as it, for the same reason as [`floor_settled`]: an X11 window's far edge at 192.5 pixels.
fn round_half_up_settled(value: f64) -> i64 {
    floor_to_i64(value + 0.5 + ROUNDING_SLACK)
}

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
    /// list draws it whole, as does the one after [`Scene::draw_whole`], given though nothing
    /// changed.
    ///
    /// While the scene is locked, the view draws only its root, if it is marked shown while
    /// locked, or else its root's children so marked; then its filter leaves out what it acts on
    /// ([`Filter`](crate::Filter)). Its list names the frame of the view it copies when it would
    /// draw that frame's image ([`RenderList::copy_of`]).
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
            locked,
            ..
        } = self;
        let id = view;
        let view = views
            .get_mut(id.slot as usize)
            .filter(|place| place.generation == id.generation)
            .and_then(|place| place.view.as_mut())
            .ok_or(UnknownView)?;
        if view.latched_revision == Some(revision) {
            return Ok(Latch::Unchanged);
        }
        let Some(mut list) = view.take_home_list() else {
            return Ok(Latch::Busy);
        };
        let locked = *locked;
        prepare(
            &mut list,
            frame,
            &view.config,
            view.configured,
            descriptions,
            locked,
        );
        // The few values the walk reads, not the whole configuration: copying its final steps at
        // every latch cost the small scenes more than the parity job's floor.
        let ViewConfig {
            root,
            origin,
            scale,
            transform,
            filter,
            ..
        } = view.config;
        let (image, pixels) = (view.config.image_size(), view.config.pixels());
        // A mark covers what its node holds, in a view rooted below it too: the root's ancestors'
        // marks, read once a latch. None when no output could draw the root, under an inert node
        // or an id past a bound: the view then draws nothing either.
        let filtered = filter.marks();
        let above = nodes.above(root);
        let marks_above = above.unwrap_or(Marks::NONE);
        if view.record_of.len() < nodes.slots.len() {
            view.record_of.resize(nodes.slots.len(), NO_RECORD);
        }
        view.matched.clear();
        view.matched.resize(view.records.len(), false);
        view.next_records.clear();
        scratch.changed.clear();
        scratch.opaque_runs.clear();
        scratch.opaque.clear();
        scratch.content.clear();
        scratch.reweighed.clear();
        view.next_groups.clear();

        let mut walk = Walk {
            nodes,
            buffers,
            descriptions,
            origin,
            scale: scale.get(),
            image,
            transform,
            pixels,
            list: &mut list,
            changed: &mut scratch.changed,
            opaque_runs: &mut scratch.opaque_runs,
            opaque: &mut scratch.opaque,
            content: &mut scratch.content,
            pieces: &mut scratch.pieces,
            spare: &mut scratch.spare,
            records: &view.records,
            record_of: &view.record_of,
            through_records: &view.through_records,
            matched: &mut view.matched,
            next: &mut view.next_records,
            last_groups: &view.groups,
            group_of: &view.group_of,
            groups: &mut view.next_groups,
            group_revisions: &mut view.group_revisions,
            reweighed: &mut scratch.reweighed,
            open: groups::OpenGroups::default(),
            through: None,
            radius_scale: scale.get(),
            full: false,
            filtered,
            marks_above,
            locked,
            left_out: false,
            #[cfg(test)]
            visited: 0,
        };
        if above.is_some() {
            // The root's own space: its corner at the origin, from which the view's origin is
            // counted.
            let start = Frame {
                anchor: (0, 0),
                rel: (-origin.x, -origin.y),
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
            if walk.filtered == Marks::NONE {
                walk.visit_root::<false>(root.slot, &start);
            } else {
                walk.visit_root::<true>(root.slot, &start);
            }
        }
        effects.list_full = walk.full;
        view.left_out = walk.left_out;
        #[cfg(test)]
        {
            scratch.visited = walk.visited;
        }

        scratch.damage.reset(pixels);
        hide_and_gather(scratch, &mut view.next_records);
        retire_records(
            view,
            &list.data.throughs,
            &mut scratch.coalescer,
            &mut scratch.damage,
        );
        for rect in &scratch.reweighed {
            scratch.coalescer.push(*rect, &mut scratch.damage);
        }
        scratch.coalescer.flush(&mut scratch.damage);
        view.latched_revision = Some(revision);
        let first = view.lists_since_whole == 0;
        if !first && scratch.damage.is_empty() {
            view.put_home(list);
            return Ok(Latch::Unchanged);
        }
        if !first {
            view.push_damage(&scratch.damage);
        }
        write_ages(view, &mut scratch.ages, &mut list);
        // The records are this walk's now, front to back; the list draws back to front.
        list.data
            .entries
            .extend(view.records.iter().rev().map(|record| record.entry.clone()));
        turn_runs(&mut list.data.throughs, view.records.len());
        let entries = view.records.len();
        list.data
            .groups
            .extend(view.groups.iter().map(|record| JoinedGroup {
                entries: turn(&record.group.entries, entries),
                ..record.group.clone()
            }));
        // Taken, not copied: the scratch gets the list's old storage, emptied at the next latch.
        std::mem::swap(&mut list.data.opaque_runs, &mut scratch.opaque_runs);
        std::mem::swap(&mut list.data.opaque, &mut scratch.opaque);
        for record in &view.records {
            if let Some(slot) = record.entry.buffer_slot {
                buffers.use_slot(slot);
            }
        }
        view.lists_since_whole += 1;
        view.lists += 1;
        list.data.number = view.lists;
        view.last_frame = Some(list.data.frame);
        if view.config.copies.is_some() && !view.left_out {
            list.data.copy_of = copy_source(views, id, revision);
        }
        Ok(Latch::List(list))
    }
}

/// Turns `runs`, found front to back among `entries` of them, to the list's order, back to front.
fn turn_runs(runs: &mut [ThroughRun], entries: usize) {
    runs.reverse();
    for run in runs {
        run.entries = turn(&run.entries, entries);
    }
}

/// The places `range`, front to back among `entries`, in the list's order.
fn turn(range: &Range<usize>, entries: usize) -> Range<usize> {
    entries - range.end..entries - range.start
}

/// The view and frame whose image the view `id` may copy, having left nothing out of
/// its walk at `revision`: the last list of the view it copies, when that view walked at
/// `revision` too, left nothing out, and draws its root as this one does (ADR-0133). The same
/// scene in the same pixels and colours, at the same revision, nothing left out of either: the
/// same image, even when that view found nothing changed and kept its last list.
fn copy_source(views: &[ViewSlot], id: ViewId, revision: u64) -> Option<(ViewId, FrameId)> {
    let config = &views.get(id.slot as usize)?.view.as_ref()?.config;
    let source = config.copies.filter(|&source| source != id)?;
    let copied = views
        .get(source.slot as usize)
        .filter(|place| place.generation == source.generation)?
        .view
        .as_ref()?;
    let same = copied.latched_revision == Some(revision)
        && !copied.left_out
        && copied.config.draws_as(config);
    same.then_some((source, copied.last_frame?))
}

/// Readies `list` for `frame` of a view of `config`, the scene `locked` or not: emptied, its
/// view's size, final steps and target taken, its copy of the colour descriptions taken again if
/// the table changed since.
fn prepare(
    list: &mut RenderList,
    frame: FrameId,
    config: &ViewConfig,
    configured: u64,
    descriptions: &Descriptions,
    locked: bool,
) {
    let data = &mut list.data;
    data.frame = frame;
    data.entries.clear();
    data.damage.clear();
    data.uploads.clear();
    data.throughs.clear();
    data.groups.clear();
    data.known_ages = 0;
    data.width = config.width;
    data.height = config.height;
    // Taken only after a change: a list's every latch copying them cost the small scenes more
    // than the parity job's floor.
    if data.configured != configured {
        data.steps = config.steps;
        data.target = config.target;
        data.configured = configured;
    }
    data.locked = locked;
    data.copy_of = None;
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

/// The second pass, front to back over the changed entries: builds the region opaque entries in
/// front of each hide, takes it from its damage, and gathers the view's damage into the scratch's
/// `damage`, through its coalescer, which the caller flushes. Only the opaque pieces that overlap
/// some damage behind them enter the region: the others hide nothing that changed, and the
/// region's bound is kept for those that do. Once the damage covers the view, nothing more is
/// taken from it, and the region is no longer built.
fn hide_and_gather(scratch: &mut LatchScratch, records: &mut [Record]) {
    let LatchScratch {
        changed,
        opaque_runs,
        opaque,
        content,
        behind,
        pieces,
        spare,
        hidden,
        coalescer,
        damage,
        ..
    } = scratch;
    hidden.clear();
    // Back to front, what each changed entry and those behind it may lose to what hides them.
    behind.clear();
    behind.resize(changed.len(), Edges::default());
    let mut reach = Edges::default();
    for (work, held) in changed.iter().zip(behind.iter_mut()).rev() {
        reach = reach.bounding(&bounding_all(work.own_pieces(content)));
        if let Some((old, true)) = work.old {
            reach = reach.bounding(&old);
        }
        *held = reach;
    }
    let mut runs = opaque_runs.iter().peekable();
    for (work, reach) in changed.iter().zip(behind.iter()) {
        // The opaque pieces of the entries in front of this one, as far as they may hide some of
        // what changed here or behind.
        while let Some(run) = runs.next_if(|run| run.entry < work.entry) {
            if damage.is_whole() {
                continue;
            }
            for rect in opaque.get(run.hiding.clone()).unwrap_or(&[]) {
                if !rect.intersection(reach).is_empty() {
                    hidden.add(*rect);
                }
            }
        }
        pieces.clear();
        pieces.extend_from_slice(work.own_pieces(content));
        if !pieces.is_empty() {
            if may_be_hidden(pieces, hidden, damage) {
                subtract_all(pieces, hidden.rects(), spare);
            }
            let bounds = bounding_all(pieces);
            for piece in pieces.iter() {
                coalescer.push(*piece, damage);
            }
            let bounds = bounds.intersection(&work.visible);
            if let Some(record) = records.get_mut(work.entry as usize) {
                record.entry.damage = (!bounds.is_empty()).then(|| bounds.to_pixel_rect());
            }
        }
        if let Some((old, occludable)) = work.old {
            pieces.clear();
            pieces.push(old);
            if occludable && may_be_hidden(pieces, hidden, damage) {
                subtract_all(pieces, hidden.rects(), spare);
            }
            for piece in pieces.iter() {
                coalescer.push(*piece, damage);
            }
        }
    }
}

/// Whether some of `pieces` may lie under the `hidden` region and is to be taken from it: not
/// once `damage` covers the view.
fn may_be_hidden(pieces: &[Edges], hidden: &Hidden, damage: &DamageSet) -> bool {
    !damage.is_whole() && hidden.may_hide(&bounding_all(pieces))
}

impl ChangedEntry {
    /// The pieces of its own damage, before what hides them: its visible region whole, or its
    /// content's damage, a range of `content`.
    fn own_pieces<'a>(&'a self, content: &'a [Edges]) -> &'a [Edges] {
        match &self.own {
            Own::Nothing => &[],
            Own::Whole => std::slice::from_ref(&self.visible),
            Own::Content(range) => content.get(range.clone()).unwrap_or(&[]),
        }
    }
}

/// Damages the old place of every node the view drew last time and not now, whole, and makes the
/// record of this walk the view's. `throughs` is this walk's, in its order.
fn retire_records(
    view: &mut View,
    throughs: &[ThroughRun],
    coalescer: &mut Coalescer,
    damage: &mut DamageSet,
) {
    for (record, matched) in view.records.iter().zip(&view.matched) {
        if !matched {
            coalescer.push(record.visible(), damage);
            // A node drawn through a snapshot or a preview may still be drawn itself: the walk's
            // own record of it is then written below.
            if let Some(at) = view.record_of.get_mut(record.entry.node.slot as usize) {
                *at = NO_RECORD;
            }
        }
    }
    // Told apart once a latch, not at each record: most views draw no snapshot and no preview.
    if throughs.is_empty() && view.through_records.is_empty() {
        for (index, record) in view.next_records.iter().enumerate() {
            if let Some(at) = view.record_of.get_mut(record.entry.node.slot as usize) {
                // At most ENTRIES_PER_LIST records.
                *at = u32::try_from(index).unwrap_or(NO_RECORD);
            }
        }
    } else {
        index_through(view, throughs);
    }
    std::mem::swap(&mut view.records, &mut view.next_records);
    view.next_records.clear();
    // Most views show no group faded nor rounded.
    if !(view.groups.is_empty() && view.next_groups.is_empty()) {
        std::mem::swap(&mut view.groups, &mut view.next_groups);
        view.group_of.clear();
        for (index, record) in view.groups.iter().enumerate() {
            // At most JOINED_DEPTH × ENTRIES_PER_LIST groups.
            let at = u32::try_from(index).unwrap_or(u32::MAX);
            view.group_of.insert(record.key, at);
        }
    }
}

/// The rest of [`retire_records`], for a view that draws, or drew last time, through snapshots or
/// previews: the records drawn through one are found by it and their node.
#[cold]
fn index_through(view: &mut View, throughs: &[ThroughRun]) {
    view.through_records.clear();
    let mut runs = throughs.iter().peekable();
    for (index, record) in view.next_records.iter().enumerate() {
        while runs.next_if(|run| run.entries.end <= index).is_some() {}
        let node = record.entry.node;
        // At most ENTRIES_PER_LIST records.
        let at = u32::try_from(index).unwrap_or(NO_RECORD);
        match runs.peek() {
            Some(run) if run.entries.start <= index => {
                view.through_records.insert((run.through.node(), node), at);
            }
            _ => {
                if let Some(record_of) = view.record_of.get_mut(node.slot as usize) {
                    *record_of = at;
                }
            }
        }
    }
}

/// Writes into `list` the damage of each age its view knows: the union of the damage of that
/// many last lists, gathered in `ages`.
fn write_ages(view: &View, ages: &mut DamageSet, list: &mut RenderList) {
    // The first list knows no age; each after it knows one more, up to BUFFER_AGES.
    let known = usize::try_from(view.lists_since_whole)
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

/// What the walk knows of the snapshot or preview it is drawing through.
#[derive(Debug, Clone, Copy)]
struct Passage<'a> {
    /// A snapshot's nodes; none for a preview, whose nodes are the store's.
    frozen: Option<&'a [FrozenNode]>,
    /// The snapshot or preview.
    node: NodeId,
    /// How much larger it draws its window, along each axis.
    stretch: (f64, f64),
    /// The view's pixels per logical unit of the window, along each axis: the view's scale,
    /// stretched.
    scale: (f64, f64),
}

/// One walk of a view's tree. Its functions take `THROUGH`, whether they draw through a snapshot
/// or a preview: decided once where the walk enters one, so that the rest of the walk, the usual
/// one, asks nothing of it.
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
    changed: &'a mut Vec<ChangedEntry>,
    opaque_runs: &'a mut Vec<OpaqueRun>,
    opaque: &'a mut Vec<Edges>,
    content: &'a mut Vec<Edges>,
    pieces: &'a mut Vec<Edges>,
    spare: &'a mut Vec<Edges>,
    records: &'a [Record],
    record_of: &'a [u32],
    through_records: &'a FxHashMap<(NodeId, NodeId), u32>,
    matched: &'a mut [bool],
    next: &'a mut Vec<Record>,
    last_groups: &'a [GroupRecord],
    group_of: &'a FxHashMap<(NodeId, NodeId), u32>,
    /// The groups named so far, each before those it holds.
    groups: &'a mut Vec<GroupRecord>,
    group_revisions: &'a mut u32,
    reweighed: &'a mut Vec<Edges>,
    /// The named groups the walk is in.
    open: groups::OpenGroups,
    /// The snapshot or preview the walk is drawing through.
    through: Option<Passage<'a>>,
    /// Device pixels per logical unit of a corner's radius, where the walk stands.
    radius_scale: f64,
    /// Whether the list reached `ENTRIES_PER_LIST`: the walk stops.
    full: bool,
    /// The marks the view's filter acts on: none for an output, whose walk then reads no mark.
    filtered: Marks,
    /// The marks of the root's ancestors, which cover it: read only when `filtered` holds some.
    marks_above: Marks,
    /// Whether the scene is locked.
    locked: bool,
    /// Whether the filter left anything out: a blank drawn, or a cursor left out.
    left_out: bool,
    #[cfg(test)]
    visited: usize,
}

impl<'a> Walk<'a> {
    /// The node at `slot`: of the store, or of the snapshot the walk draws through.
    #[inline(always)]
    fn node_at<const THROUGH: bool>(&self, slot: u32) -> Option<&'a Node> {
        if THROUGH && let Some(frozen) = self.through.and_then(|through| through.frozen) {
            return frozen.get(slot as usize).map(|frozen| &frozen.node);
        }
        let nodes = self.nodes;
        nodes.at(slot)
    }

    /// The id of the node at `slot`: what its entries name.
    #[inline(always)]
    fn id_of<const THROUGH: bool>(&self, slot: u32) -> NodeId {
        if THROUGH
            && let Some(frozen) = self
                .through
                .and_then(|through| through.frozen?.get(slot as usize))
        {
            return frozen.id;
        }
        self.nodes.id_at(slot)
    }

    /// Pixels per logical unit along each axis, where the walk stands.
    #[inline(always)]
    fn scales<const THROUGH: bool>(&self) -> (f64, f64) {
        match self.through {
            Some(through) if THROUGH => through.scale,
            _ => (self.scale, self.scale),
        }
    }

    /// The corner from which a group at `rel` from `anchor` places what it holds when the node at
    /// `root` is its root surface ([`Placement::Root`](crate::Placement::Root)), and where the
    /// group's origin lies from it: the group's corner plus the root surface's position rounded
    /// down, the window's corner less its geometry's offset rounded up. The root surface lands
    /// there, at its own size.
    fn root_corner<const THROUGH: bool>(
        &self,
        anchor: (i64, i64),
        rel: (f64, f64),
        root: u32,
    ) -> ((i64, i64), (f64, f64)) {
        let Some(root) = self.node_at::<THROUGH>(root) else {
            return (anchor, rel);
        };
        let at = root.position;
        let (sx, sy) = self.scales::<THROUGH>();
        // A root surface at its window's corner, a window with no margin, starts there: what the
        // rounding gives, 0, without it.
        let offset = |at: f64, s: f64| {
            if at == 0.0 { 0 } else { floor_settled(at * s) }
        };
        (
            (
                anchor.0.saturating_add(offset(rel.0 + at.x, sx)),
                anchor.1.saturating_add(offset(rel.1 + at.y, sy)),
            ),
            (-at.x, -at.y),
        )
    }

    /// An X11 window's surface at `rel` from the anchor, its window's corner, `width` by `height`
    /// logical units, in device pixels before the view's transform: its corner the anchor less
    /// its offset rounded up, each far edge rounded once from the anchor
    /// ([`Placement::X11`](crate::Placement::X11)).
    fn place_x11<const THROUGH: bool>(
        &self,
        anchor: (i64, i64),
        rel: (f64, f64),
        width: f64,
        height: f64,
    ) -> Edges {
        let (sx, sy) = self.scales::<THROUGH>();
        Edges {
            x0: anchor.0.saturating_add(floor_settled(rel.0 * sx)),
            y0: anchor.1.saturating_add(floor_settled(rel.1 * sy)),
            x1: anchor
                .0
                .saturating_add(round_half_up_settled((rel.0 + width) * sx)),
            y1: anchor
                .1
                .saturating_add(round_half_up_settled((rel.1 + height) * sy)),
        }
    }

    /// A box at `rel` from the anchor, `width` by `height` logical units, in device pixels before
    /// the view's transform: each edge rounded relative to the anchor, so that two boxes sharing an
    /// edge share it in pixels, and a box keeps its size in pixels wherever its anchor goes.
    fn place<const THROUGH: bool>(
        &self,
        anchor: (i64, i64),
        rel: (f64, f64),
        width: f64,
        height: f64,
    ) -> Edges {
        let (sx, sy) = self.scales::<THROUGH>();
        // A node at its anchor, a window's group or its main surface, starts there: what the
        // rounding gives, 0, without it.
        let offset = |at: f64, s: f64| {
            if at == 0.0 { 0 } else { round_half_up(at * s) }
        };
        Edges {
            x0: anchor.0.saturating_add(offset(rel.0, sx)),
            y0: anchor.1.saturating_add(offset(rel.1, sy)),
            x1: anchor.0.saturating_add(round_half_up((rel.0 + width) * sx)),
            y1: anchor
                .1
                .saturating_add(round_half_up((rel.1 + height) * sy)),
        }
    }

    /// Visits the node at `slot` in its parent's `frame`, and what it holds.
    fn visit<const FILTERED: bool, const THROUGH: bool>(&mut self, slot: u32, parent: &Frame) {
        if self.full {
            return;
        }
        self.visit_node::<FILTERED, false, THROUGH>(slot, parent);
    }

    /// Visits the view's root, from the frame at its space's origin.
    fn visit_root<const FILTERED: bool>(&mut self, slot: u32, start: &Frame) {
        self.visit_node::<FILTERED, true, false>(slot, start);
    }

    /// The walk's work at a node: places it, skips it whole if nothing of it shows, then draws
    /// what it holds or its content, as the lock and the view's filter leave it.
    ///
    /// `ROOT` is the view's root, seen in its own space: neither its own position nor its stamp
    /// counts, so that a view rooted at a window shows it in the same place wherever it lies, and
    /// a raise or a move of it in the tree changes nothing there. The marks of its ancestors count,
    /// since a mark covers what its node holds. While the scene is locked, a root not marked shown
    /// while locked is not drawn: only its children so marked are, if it is a group, each whole
    /// and as the filter leaves it; the rest of the view is black, the empty background.
    ///
    /// `FILTERED` says whether the view's filter acts on any mark; `THROUGH`, whether the node is
    /// drawn through a snapshot or a preview. Each is decided once, so that an output's walk below
    /// its root, the usual one, reads no mark and no lock, and asks nothing of a snapshot: it costs
    /// what it cost before them, which the parity job checks to 0.1 %. Inlined into
    /// `visit`, as one function: split, its frame handed back through memory, it cost more
    /// instructions a node in `examples/latch.rs`, counted under callgrind.
    #[inline(always)]
    fn visit_node<const FILTERED: bool, const ROOT: bool, const THROUGH: bool>(
        &mut self,
        slot: u32,
        parent: &Frame,
    ) {
        let nodes = self.nodes;
        let Some(node) = self.node_at::<THROUGH>(slot) else {
            return;
        };
        #[cfg(test)]
        {
            self.visited += 1;
        }
        if node.inert {
            return;
        }
        let position = if ROOT {
            Point::default()
        } else {
            node.position
        };
        let abs = match self.through {
            Some(through) if THROUGH => (
                parent.abs.0 + position.x * through.stretch.0,
                parent.abs.1 + position.y * through.stretch.1,
            ),
            _ => (parent.abs.0 + position.x, parent.abs.1 + position.y),
        };
        let (anchor, rel) = if node.snaps_corner {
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
                (parent.rel.0 + position.x, parent.rel.1 + position.y),
            )
        };
        // Its place, and the corner what it holds is placed from: a group's root surface's, when
        // it holds one.
        let (place, inner) = match &node.kind {
            Kind::Surface(surface) if surface.placement == Placement::X11 => (
                self.place_x11::<THROUGH>(anchor, rel, node.size.w, node.size.h),
                (anchor, rel),
            ),
            Kind::Group(Group {
                root: Some(root), ..
            }) => (
                self.place::<THROUGH>(anchor, rel, node.size.w, node.size.h),
                self.root_corner::<THROUGH>(anchor, rel, *root),
            ),
            _ => (
                self.place::<THROUGH>(anchor, rel, node.size.w, node.size.h),
                (anchor, rel),
            ),
        };
        let mut clip = parent.clip.intersection(&place);
        if let Some(own) = node.clip {
            let own = self.place::<THROUGH>(anchor, (rel.0 + own.x, rel.1 + own.y), own.w, own.h);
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
            anchor: inner.0,
            rel: inner.1,
            abs,
            clip,
            opacity,
            // The root's own stamp, when it last moved among its siblings or to another parent,
            // changes nothing in its own space.
            stamp: if ROOT {
                parent.stamp
            } else {
                parent.stamp.max(node.stamp)
            },
        };
        let marks = if ROOT {
            node.marks.with(self.marks_above, true)
        } else {
            node.marks
        };
        if ROOT && self.locked && !node.marks.any(Marks::SHOWN_LOCKED) {
            // The lock first: a root it hides is never named in the list. A mark of the filter on
            // that root covers the children the lock would show, so nothing of them is drawn,
            // which is black, as a blank of the root would be; the walk still left something out.
            if FILTERED && marks.any(self.filtered) {
                self.left_out = true;
                return;
            }
            if let Kind::Group(group) = &node.kind {
                self.visit_group::<FILTERED, THROUGH>(slot, group, place, &frame, |child| {
                    nodes
                        .at(child)
                        .is_some_and(|child| child.marks.any(Marks::SHOWN_LOCKED))
                });
            }
            return;
        }
        if FILTERED && marks.any(self.filtered) {
            self.filter_out(self.id_of::<THROUGH>(slot), marks, place, &frame);
            return;
        }
        match &node.kind {
            Kind::Group(group) => {
                self.visit_group::<FILTERED, THROUGH>(slot, group, place, &frame, |_| true);
            }
            Kind::Surface(surface) => {
                if surface.buffer.is_some() {
                    let id = self.id_of::<THROUGH>(slot);
                    self.emit(id, node, &surface.drawing, place, &frame);
                }
            }
            Kind::Fill(fill) => {
                let id = self.id_of::<THROUGH>(slot);
                self.emit(id, node, &fill.drawing, place, &frame);
            }
            Kind::Snapshot(_) | Kind::Preview(_) => {
                if !THROUGH {
                    self.enter::<FILTERED>(slot, node, place, &frame);
                }
            }
        }
    }

    /// Draws the window that `node`, a snapshot or a preview at `slot`, stands for: what its
    /// group holds, from the node's own `place` and `frame`, stretched from the group's size to
    /// the node's. The group's own size, opacity and clip count, its place does not, as for a
    /// view's root.
    ///
    /// Its marks cover it, and those above it: a filter that acts on one leaves out or blanks the
    /// whole node, in its own name. Nothing is drawn while the scene is locked: a window's content
    /// never shows then through another node than its own.
    // Never inlined into the walk, which most nodes go through without it.
    #[inline(never)]
    fn enter<const FILTERED: bool>(
        &mut self,
        slot: u32,
        node: &'a Node,
        place: Edges,
        frame: &Frame,
    ) {
        if self.locked {
            return;
        }
        let nodes = self.nodes;
        let id = nodes.id_at(slot);
        let (window, frozen, marks, through) = match &node.kind {
            Kind::Snapshot(Some(snapshot)) => {
                let Some(window) = snapshot.nodes.first() else {
                    return;
                };
                let through = Through::Snapshot(id);
                let window = &window.node;
                (window, Some(&snapshot.nodes[..]), window.marks, through)
            }
            Kind::Preview(window) => {
                let (Some(node), Some(above)) = (nodes.node(*window), nodes.above(*window)) else {
                    return;
                };
                let marks = node.marks.with(above, true);
                (node, None, marks, Through::Preview(id))
            }
            _ => return,
        };
        if window.inert {
            return;
        }
        let Kind::Group(group) = &window.kind else {
            return;
        };
        let stretch = (node.size.w / window.size.w, node.size.h / window.size.h);
        let scale = (self.scale * stretch.0, self.scale * stretch.1);
        let opacity = frame.opacity * window.opacity;
        // A window of no size draws nothing; nor does one so small that its stretch has no figure.
        if !(scale.0.is_finite() && scale.1.is_finite()) || opacity <= 0.0 {
            return;
        }
        self.through = Some(Passage {
            frozen,
            node: id,
            stretch,
            scale,
        });
        // Stretched, round corners stay round, by the lesser stretch: they fit their box still.
        self.radius_scale = scale.0.min(scale.1);
        let rel = (frame.rel.0 / stretch.0, frame.rel.1 / stretch.1);
        let mut clip = frame.clip;
        if let Some(own) = window.clip {
            let own = (rel.0 + own.x, rel.1 + own.y, own.w, own.h);
            let own = self.place::<true>(frame.anchor, (own.0, own.1), own.2, own.3);
            clip = clip.intersection(&own);
        }
        let (anchor, rel) = match group.root {
            Some(root) => self.root_corner::<true>(frame.anchor, rel, root),
            None => (frame.anchor, rel),
        };
        let frame = Frame {
            anchor,
            rel,
            abs: frame.abs,
            clip,
            opacity,
            stamp: frame.stamp,
        };
        let start = self.next.len();
        let left_out = FILTERED && marks.any(self.filtered);
        if !clip.is_empty() && !left_out {
            self.visit_joined::<FILTERED, true>(id, group, place, &frame, |_| true);
        }
        self.through = None;
        self.radius_scale = self.scale;
        let entries = start..self.next.len();
        if !clip.is_empty() && left_out {
            // Where the window would have shown, as its own blank is.
            self.filter_out(id, marks, place, &frame);
        } else if !entries.is_empty() {
            // In the walk's order: turned to the list's when the latch gives it.
            let throughs = &mut self.list.data.throughs;
            throughs.push(ThroughRun { through, entries });
        }
    }

    /// Draws a node the view's filter acts on, of `marks`, its own and those that cover it: a
    /// cursor, left out whole, or a node never captured, drawn as a blank in its place.
    fn filter_out(&mut self, id: NodeId, marks: Marks, place: Edges, frame: &Frame) {
        self.left_out = true;
        let cursor_left_out = self.filtered.any(Marks::CURSOR) && marks.any(Marks::CURSOR);
        if !cursor_left_out {
            self.blank(id, place, frame);
        }
    }

    /// Visits what the group at `slot`, of box `place`, holds and `chosen` keeps, naming it in the
    /// list if it fades or rounds it.
    #[inline(always)]
    fn visit_group<const FILTERED: bool, const THROUGH: bool>(
        &mut self,
        slot: u32,
        group: &Group,
        place: Edges,
        frame: &Frame,
        chosen: impl Fn(u32) -> bool,
    ) {
        if frame.opacity < 1.0 || group.radius > 0.0 {
            let id = self.id_of::<THROUGH>(slot);
            self.visit_joined::<FILTERED, THROUGH>(id, group, place, frame, chosen);
        } else {
            self.visit_children::<FILTERED, THROUGH>(group, frame, chosen);
        }
    }

    /// As [`visit_group`](Walk::visit_group), for a group faded or rounded, `id` in the list; or for
    /// a window drawn through a snapshot or a preview.
    // Apart: inlined, it cost every other group a few instructions.
    #[inline(never)]
    fn visit_joined<const FILTERED: bool, const THROUGH: bool>(
        &mut self,
        id: NodeId,
        group: &Group,
        place: Edges,
        frame: &Frame,
        chosen: impl Fn(u32) -> bool,
    ) {
        match self.name(id, group.radius, place, frame) {
            Some((entered, inside)) => {
                self.visit_children::<FILTERED, THROUGH>(group, &inside, chosen);
                self.leave(entered);
            }
            None => self.visit_children::<FILTERED, THROUGH>(group, frame, chosen),
        }
    }

    /// Visits, front to back, the children of `group` that may show and that `chosen` keeps.
    #[inline(always)]
    fn visit_children<const FILTERED: bool, const THROUGH: bool>(
        &mut self,
        group: &Group,
        frame: &Frame,
        chosen: impl Fn(u32) -> bool,
    ) {
        match group.axis {
            None => {
                for &child in group.children.iter().rev() {
                    if chosen(child) {
                        self.visit::<FILTERED, THROUGH>(child, frame);
                    }
                }
            }
            Some(axis) => {
                // The children lie in order of position: those that may show are found by two
                // binary searches, reaching back by the longest child.
                let (low, high) = self.range_along::<THROUGH>(axis, frame);
                let lead = |child: &u32| {
                    self.node_at::<THROUGH>(*child)
                        .map_or(f64::MAX, |n| n.lead(axis))
                };
                let start = group
                    .children
                    .partition_point(|child| lead(child) + group.longest <= low);
                let end = group.children.partition_point(|child| lead(child) < high);
                for &child in group.children.range(start, end).rev() {
                    if chosen(child) {
                        self.visit::<FILTERED, THROUGH>(child, frame);
                    }
                }
            }
        }
    }

    /// The range along `axis`, in the group's own logical units, that its clip may show, widened
    /// by a device pixel each way so that rounding never hides a child that shows.
    fn range_along<const THROUGH: bool>(&self, axis: crate::Axis, frame: &Frame) -> (f64, f64) {
        let (sx, sy) = self.scales::<THROUGH>();
        let (low, high, anchor, rel, s) = match axis {
            crate::Axis::Horizontal => (
                frame.clip.x0,
                frame.clip.x1,
                frame.anchor.0,
                frame.rel.0,
                sx,
            ),
            crate::Axis::Vertical => (
                frame.clip.y0,
                frame.clip.y1,
                frame.anchor.1,
                frame.rel.1,
                sy,
            ),
        };
        let local = |device: i64| (device as f64 - anchor as f64) / s - rel;
        (local(low) - 1.0 / s, local(high) + 1.0 / s)
    }

    /// Writes the entry of `node`, named `id`, a surface or a fill of `drawing`, into the record,
    /// and what changed of it since the last list.
    fn emit(&mut self, id: NodeId, node: &Node, drawing: &Drawing, place: Edges, frame: &Frame) {
        if self.next.len() >= ENTRIES_PER_LIST {
            self.full = true;
            return;
        }
        // What `in_view` gives `blank`, written out: through it, even inlined, `emit` spilled more
        // and cost 11 to 19 instructions an entry more, 33,000 to 57,000 a repeat of the case
        // `grid-1500/commit` under callgrind, far past the parity job's 0.1 %.
        let (width, height) = self.image;
        // An output as it is, the usual view, maps nothing.
        let normal = self.transform == Transform::Normal;
        let destination = if normal {
            place
        } else {
            map_rect(self.transform, place, width, height)
        };
        if !destination.is_within_device_limit() {
            self.emit_cut(id, node, place, destination, frame);
            return;
        }
        let clip = if normal {
            frame.clip
        } else {
            map_rect(self.transform, frame.clip, width, height)
        };
        let visible = clip.intersection(&self.pixels);
        let (content, transform, generation, buffer_slot) = match &node.kind {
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
                )
            }
            Kind::Fill(fill) => (Content::Fill(fill.colour), Transform::Normal, 0, None),
            Kind::Group(_) | Kind::Snapshot(_) | Kind::Preview(_) => return,
        };
        // As the entry says it, so that equal entries have equal pieces.
        let radius = (drawing.radius * self.radius_scale) as f32;
        let (description, description_generation) = match drawing.description {
            Some(index) => (
                Some(DescriptionIndex(index)),
                self.descriptions.generation(index),
            ),
            None => (None, 0),
        };

        let opaque_start = self.opaque.len();
        if frame.opacity >= 1.0 {
            self.opaque_pieces(node, drawing, place, frame.clip, f64::from(radius));
        }
        let opaque_range = opaque_start..self.opaque.len();
        let opaque = !opaque_range.is_empty() && self.covers(visible, opaque_range.clone());

        // Written once, in the record the next latch compares with; the list is filled from the
        // records when the latch gives one.
        let index = self.next.len();
        self.next.push(Record {
            entry: Entry {
                node: id,
                content,
                destination: destination.to_device_rect(),
                transform,
                opacity: frame.opacity,
                corner_radius: radius,
                description,
                opaque,
                visible: visible.to_pixel_rect(),
                damage: None,
                buffer_slot,
                uploads: 0..0,
            },
            stamp: frame.stamp,
            description_generation,
            // Drawn over nothing in its pieces and blended elsewhere, an entry opaque in part shows
            // a change of its region where a filter mixes in texels from outside it. One opaque
            // whole or seen through does not. Written here: in a variable above, `emit` spilled
            // more and cost 7 instructions an entry more under callgrind.
            opaque_revision: if opaque || frame.opacity < 1.0 {
                0
            } else {
                drawing.opaque_revision
            },
            group: 0,
        });
        if self.open.revision != 0 {
            self.weigh_last(&visible);
        }
        let (own, old, content_changed) = match (self.previous(id), self.next.get(index)) {
            (Some((at, record)), Some(new)) => {
                if let Some(matched) = self.matched.get_mut(at) {
                    *matched = true;
                }
                let since = record.generation();
                if record.stamp != frame.stamp || !new.looks_like(record) {
                    let old = Some((record.visible(), record.stamp == frame.stamp));
                    (Own::Whole, old, since != generation)
                } else if since != generation {
                    let own =
                        self.content_damage(node, since, &content, transform, destination, visible);
                    (own, None, true)
                } else {
                    (Own::Nothing, None, false)
                }
            }
            _ => (Own::Whole, None, true),
        };
        if let Kind::Surface(surface) = &node.kind
            && content_changed
        {
            let start = self.list.data.uploads.len();
            self.list
                .data
                .uploads
                .extend_from_slice(surface.history.steps());
            if let Some(record) = self.next.get_mut(index) {
                // At most ENTRIES_PER_LIST × UPLOAD_HISTORY steps.
                record.entry.uploads = u32::try_from(start).unwrap_or(0)
                    ..u32::try_from(self.list.data.uploads.len()).unwrap_or(0);
            }
        }
        self.note(index, visible, own, old, opaque_range);
    }

    /// [`Walk::emit`] for a node whose `destination` passes the device limit: writes the entry of
    /// the part of it within the limit, as a node of its own that shows what the whole shows there.
    // Only a node a billion pixels across comes here: apart, so that no other pays for it. It
    // copies the node, and may allocate.
    #[cold]
    #[inline(never)]
    fn emit_cut(
        &mut self,
        id: NodeId,
        node: &Node,
        place: Edges,
        destination: Edges,
        frame: &Frame,
    ) {
        // The part kept, before the view's transform, as `place` is.
        let kept = map_rect(
            inverse(self.transform),
            destination.cut_to_device_limit(),
            self.pixels.x1,
            self.pixels.y1,
        );
        let part = Part::of(kept, place);
        // It stands for no node of the store: its place is `kept`, and its size serves its opaque
        // region alone.
        let mut cut = node.clone();
        cut.size = Size { w: 1.0, h: 1.0 };
        if let Kind::Surface(surface) = &mut cut.kind
            && let Some(shown) = surface.buffer
        {
            let whole = surface.source.unwrap_or(BufferSourceRect {
                x: 0.0,
                y: 0.0,
                w: f64::from(shown.size.width),
                h: f64::from(shown.size.height),
            });
            surface.source = Some(part.source(whole, surface.transform));
        }
        if let Some(drawing) = cut.kind.drawing_mut() {
            for rect in &mut drawing.opaque {
                *rect = part.opaque(*rect, node.size);
            }
        }
        if let Some(drawing) = cut.kind.drawing() {
            self.emit(id, &cut, drawing, kept, frame);
        }
    }

    /// Writes, in place of the node `id` and everything it holds, an opaque black fill at
    /// its `place`, cut as any entry is: what a capture draws of a node never captured. It is
    /// compared with its record as a fill is: a change inside the node damages nothing, a move or
    /// a new size of the node does.
    fn blank(&mut self, id: NodeId, place: Edges, frame: &Frame) {
        if self.next.len() >= ENTRIES_PER_LIST {
            self.full = true;
            return;
        }
        let (drawn, visible) = self.in_view(place, frame.clip);
        // Drawn at opacity 1 within its group: it hides what lies behind its visible region, as an
        // opaque entry does.
        let opaque_start = self.opaque.len();
        if !visible.is_empty() {
            self.opaque.push(visible);
        }
        let opaque_range = opaque_start..self.opaque.len();
        let index = self.next.len();
        self.next.push(Record {
            entry: Entry {
                node: id,
                content: Content::Fill(BLANK),
                destination: drawn.to_device_rect(),
                transform: Transform::Normal,
                opacity: 1.0,
                corner_radius: 0.0,
                description: None,
                opaque: true,
                visible: visible.to_pixel_rect(),
                damage: None,
                buffer_slot: None,
                uploads: 0..0,
            },
            stamp: frame.stamp,
            description_generation: 0,
            opaque_revision: 0,
            group: 0,
        });
        if self.open.revision != 0 {
            self.weigh_last(&visible);
        }
        let (own, old) = match (self.previous(id), self.next.get(index)) {
            (Some((at, record)), Some(new)) => {
                if let Some(matched) = self.matched.get_mut(at) {
                    *matched = true;
                }
                // Its content, opacity and corners never change: it looks the same while it lies
                // in the same place and shows the same part.
                let same = record.stamp == frame.stamp && new.looks_like(record);
                if same {
                    (Own::Nothing, None)
                } else {
                    let old = Some((record.visible(), record.stamp == frame.stamp));
                    (Own::Whole, old)
                }
            }
            _ => (Own::Whole, None),
        };
        self.note(index, visible, own, old, opaque_range);
    }

    /// A node's `place` and the `clip` it is drawn within, both in device pixels before the
    /// view's transform, in the view's pixels: where the renderer draws it, its destination cut
    /// to what 32 bits hold, on which what depends on where its content lands, its opaque region
    /// and its changes, is worked out; and the part of the view it may draw.
    fn in_view(&self, place: Edges, clip: Edges) -> (Edges, Edges) {
        // An output as it is, the usual view, maps nothing.
        let (destination, clip) = if self.transform == Transform::Normal {
            (place, clip)
        } else {
            let (width, height) = self.image;
            (
                map_rect(self.transform, place, width, height),
                map_rect(self.transform, clip, width, height),
            )
        };
        (
            destination.cut_to_device_limit(),
            clip.intersection(&self.pixels),
        )
    }

    /// The record of the view's last list for the node `id`, drawn through what the walk draws
    /// through now, and its index, if it drew one.
    // Inlined into `emit`, as `note` is: called, the two cost `emit` 2.5 instructions an entry,
    // 7,500 a repeat of the case `grid-1500/commit` under callgrind, past the parity job's 0.1 %.
    #[inline(always)]
    fn previous(&self, id: NodeId) -> Option<(usize, &'a Record)> {
        if let Some(through) = &self.through {
            return self.previous_through(through.node, id);
        }
        let records = self.records;
        self.record_of
            .get(id.slot as usize)
            .filter(|&&at| at != NO_RECORD)
            .and_then(|&at| Some((at as usize, records.get(at as usize)?)))
            .filter(|(_, record)| record.entry.node == id)
    }

    /// [`previous`](Walk::previous), for a node drawn through the snapshot or preview `through`.
    #[cold]
    fn previous_through(&self, through: NodeId, id: NodeId) -> Option<(usize, &'a Record)> {
        let at = *self.through_records.get(&(through, id))? as usize;
        Some((at, self.records.get(at)?))
    }

    /// Notes, for the second pass, the entry at `index` of the walk: its opaque pieces, the
    /// `opaque` range of the scratch's, and what changed in it, if anything did.
    // Inlined into `emit`: see `previous`.
    #[inline(always)]
    fn note(
        &mut self,
        index: usize,
        visible: Edges,
        own: Own,
        old: Option<(Edges, bool)>,
        opaque: Range<usize>,
    ) {
        // At most ENTRIES_PER_LIST entries.
        let entry = u32::try_from(index).unwrap_or(u32::MAX);
        if !opaque.is_empty() {
            self.opaque_runs.push(OpaqueRun {
                entry,
                pieces: opaque.clone(),
                hiding: opaque,
            });
        }
        if !matches!(own, Own::Nothing) || old.is_some() {
            self.changed.push(ChangedEntry {
                entry,
                visible,
                own,
                old,
            });
        }
    }

    /// Pushes to `opaque` the pieces of the node's opaque region, in the view's pixels: each
    /// rectangle placed as a fraction of `place`, the box its content is drawn into, rounded
    /// inward; cut by its rounded corners' squares, `radius` device pixels, and by its clip.
    /// `place` is within the device limit, so that its sides are subtracted without overflow.
    fn opaque_pieces(
        &mut self,
        node: &Node,
        drawing: &Drawing,
        place: Edges,
        clip: Edges,
        radius: f64,
    ) {
        if drawing.opaque.is_empty() || node.size.w <= 0.0 || node.size.h <= 0.0 {
            return;
        }
        let corner = if radius == 0.0 {
            0
        } else {
            ceil_to_i64(radius)
        };
        let (bands, band_count) = if corner > 0 {
            (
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
                ],
                2,
            )
        } else {
            ([place, Edges::default()], 1)
        };
        let width = (place.x1 - place.x0) as f64;
        let height = (place.y1 - place.y0) as f64;
        let (image_width, image_height) = self.image;
        for rect in &drawing.opaque {
            let whole =
                rect.x == 0.0 && rect.y == 0.0 && rect.w == node.size.w && rect.h == node.size.h;
            // The node's whole box, most opaque regions, takes each band whole: what the fractions
            // below give, `place` exactly (0 and w / w are exact), without their divisions.
            let part = (!whole).then(|| Edges {
                x0: place
                    .x0
                    .saturating_add(ceil_to_i64(rect.x / node.size.w * width)),
                y0: place
                    .y0
                    .saturating_add(ceil_to_i64(rect.y / node.size.h * height)),
                x1: place
                    .x0
                    .saturating_add(floor_to_i64((rect.x + rect.w) / node.size.w * width)),
                y1: place
                    .y0
                    .saturating_add(floor_to_i64((rect.y + rect.h) / node.size.h * height)),
            });
            for band in bands.iter().take(band_count) {
                let band = match &part {
                    None => *band,
                    Some(part) => part.intersection(band),
                };
                let piece = band.intersection(&clip);
                if !piece.is_empty() {
                    self.opaque
                        .push(map_rect(self.transform, piece, image_width, image_height));
                }
            }
        }
    }

    /// Whether the pieces `range` of `opaque` cover `visible` whole.
    fn covers(&mut self, visible: Edges, range: Range<usize>) -> bool {
        // Most often one piece covers it: a window's opaque region is its whole box.
        let pieces = self.opaque.get(range.clone()).unwrap_or(&[]);
        if !visible.is_empty() && pieces.iter().any(|piece| piece.contains(&visible)) {
            return true;
        }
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
    /// through `destination`, pushed to `content`; or the whole entry when its history does not reach
    /// back that far.
    fn content_damage(
        &mut self,
        node: &Node,
        since: u64,
        content: &Content,
        transform: Transform,
        destination: Edges,
        visible: Edges,
    ) -> Own {
        let (Kind::Surface(surface), Content::Buffer { source, .. }) = (&node.kind, content) else {
            return Own::Whole;
        };
        match changed_since(surface.history.steps(), since, surface.generation) {
            Some(None) => Own::Nothing,
            Some(Some(rect)) => {
                let start = self.content.len();
                let mapped =
                    map_damage(rect, source, transform, destination).intersection(&visible);
                if !mapped.is_empty() {
                    self.content.push(mapped);
                }
                Own::Content(start..self.content.len())
            }
            None => Own::Whole,
        }
    }
}

/// A part of a node's box, its edges as fractions of the box's sides.
struct Part {
    x0: f64,
    x1: f64,
    y0: f64,
    y1: f64,
}

impl Part {
    /// `kept` in `whole`, which holds it. All of it when `whole` has a side of no length: its sides
    /// both lie past what 64 bits hold.
    fn of(kept: Edges, whole: Edges) -> Part {
        // In floats, since a side may pass 64 bits.
        let along = |kept: (i64, i64), whole: (i64, i64)| {
            let start = whole.0 as f64;
            let length = whole.1 as f64 - start;
            if length > 0.0 {
                let fraction = |edge: i64| (edge as f64 - start) / length;
                (fraction(kept.0), fraction(kept.1))
            } else {
                (0.0, 1.0)
            }
        };
        let (x0, x1) = along((kept.x0, kept.x1), (whole.x0, whole.x1));
        let (y0, y1) = along((kept.y0, kept.y1), (whole.y0, whole.y1));
        Part { x0, x1, y0, y1 }
    }

    /// What it shows of a buffer whose `source`, turned by `transform`, fills the box.
    fn source(&self, source: BufferSourceRect, transform: Transform) -> BufferSourceRect {
        let (x0, x1, y0, y1) =
            apply_to_box(inverse(transform), (self.x0, self.x1, self.y0, self.y1));
        BufferSourceRect {
            x: source.x + x0 * source.w,
            y: source.y + y0 * source.h,
            w: (x1 - x0) * source.w,
            h: (y1 - y0) * source.h,
        }
    }

    /// What it holds of `rect`, a rectangle of the box of `size`, the part's own box being 1 by 1.
    fn opaque(&self, rect: Rect, size: Size) -> Rect {
        let along = |start: f64, length: f64, side: f64, (from, to): (f64, f64)| {
            let within = |at: f64| ((at / side - from) / (to - from)).clamp(0.0, 1.0);
            let (start, end) = (within(start), within(start + length));
            (start, end - start)
        };
        let (x, w) = along(rect.x, rect.w, size.w, (self.x0, self.x1));
        let (y, h) = along(rect.y, rect.h, size.h, (self.y0, self.y1));
        Rect { x, y, w, h }
    }
}

/// Where a change `rect` of a buffer shows in the view's pixels, through the source, the
/// transform and the destination, for a renderer that samples the buffer with a linear filter:
/// every pixel whose centre lies less than a texel's spacing from a changed texel's centre, along
/// each axis. Shown k times larger, a texel's centre lies k pixels from its neighbours': the
/// pixels whose centre lies within k / 2 of the change move, up to k / 2 + 1 / 2 pixels past its
/// edges, more than a pixel once k passes 3. The pixels on the source's edges read a texel past
/// it, so a change there counts. Where the mapping is not pixel for pixel, the damage is never
/// less than the change rounded outward and a pixel wider each way, which also covers a reduction
/// filtered by area. The destination is cut to the device limit, so that its sides, at most 2^31,
/// are subtracted without overflow.
fn map_damage(
    rect: BufferRect,
    source: &BufferSourceRect,
    transform: Transform,
    destination: Edges,
) -> Edges {
    // A linear filter reads at most one texel past the source on each side.
    let x0 = f64::from(rect.x).max(source.x - 1.0);
    let y0 = f64::from(rect.y).max(source.y - 1.0);
    let x1 = (f64::from(rect.x) + f64::from(rect.width)).min(source.x + source.w + 1.0);
    let y1 = (f64::from(rect.y) + f64::from(rect.height)).min(source.y + source.h + 1.0);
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
    // From the change's edges in the destination, `low` and `high` pixels from its corner, where
    // a texel spans `k` pixels: its edges rounded outward, a pixel wider unless pixel for pixel,
    // and the pixels whose centre lies within k / 2 of the change's edges, past its edge texels'
    // centres by less than k, which a linear filter reads.
    let low = |low: f64, k: f64| {
        let outward = floor_to_i64(settle(low)).saturating_sub(margin);
        let filtered = floor_to_i64(settle(low - k / 2.0 - 0.5)).saturating_add(1);
        outward.min(filtered)
    };
    let high = |high: f64, k: f64| {
        let outward = ceil_to_i64(settle(high)).saturating_add(margin);
        let filtered = ceil_to_i64(settle(high + k / 2.0 - 0.5));
        outward.max(filtered)
    };
    let (across, down) = (width / shown_width, height / shown_height);
    Edges {
        x0: destination.x0.saturating_add(low(first0 * width, across)),
        y0: destination.y0.saturating_add(low(second0 * height, down)),
        x1: destination.x0.saturating_add(high(first1 * width, across)),
        y1: destination.y0.saturating_add(high(second1 * height, down)),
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

    /// Four times larger, a texel's change reaches the pixels whose centre lies within four
    /// pixels of its centre, those that read it with a neighbour: two pixels past each of its
    /// edges, where a pixel's margin would miss one on each side.
    #[test]
    fn a_change_shown_four_times_larger_widens_by_what_a_linear_filter_reaches() {
        let source = BufferSourceRect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        };
        let destination = Edges {
            x0: 0,
            y0: 0,
            x1: 40,
            y1: 40,
        };
        let rect = BufferRect {
            x: 5,
            y: 5,
            width: 1,
            height: 1,
        };
        assert_eq!(
            map_damage(rect, &source, Transform::Normal, destination),
            Edges {
                x0: 18,
                y0: 18,
                x1: 26,
                y1: 26
            }
        );
    }

    /// A change of the texel just past a source's edge shows on the edge's pixels, which a
    /// linear filter reads it into; shown pixel for pixel, it does not.
    #[test]
    fn a_change_just_past_the_source_shows_on_its_edge_unless_pixel_for_pixel() {
        let source = BufferSourceRect {
            x: 4.0,
            y: 0.0,
            w: 8.0,
            h: 8.0,
        };
        let rect = BufferRect {
            x: 3,
            y: 2,
            width: 1,
            height: 1,
        };
        let doubled = Edges {
            x0: 0,
            y0: 0,
            x1: 16,
            y1: 16,
        };
        let damage = map_damage(rect, &source, Transform::Normal, doubled);
        assert!(damage.x0 < 0 && damage.x1 >= 1, "{damage:?}");
        let pixel_for_pixel = Edges {
            x0: 0,
            y0: 0,
            x1: 8,
            y1: 8,
        };
        let damage = map_damage(rect, &source, Transform::Normal, pixel_for_pixel);
        assert!(damage.x1 <= 0, "{damage:?}");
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
