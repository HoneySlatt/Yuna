//! A view: one consumer of the scene, its mapping to its pixels, its pool of lists, its record of
//! its last list and its damage by buffer age.

use rustc_hash::FxHashMap;
use yuna_colour::steps::{BlendTarget, FinalSteps};
use yuna_types::{FrameId, Point, Scale, Transform};

use crate::groups::ViewGroups;
use crate::list::{Content, Entry, RenderList};
use crate::nodes::Marks;
use crate::region::{DamageSet, Edges};
use crate::{BUFFER_AGES, DAMAGE_RECTS, NodeId, SceneId, ViewId};

/// What a view leaves out of what it shows: an output's view shows everything; a capture's may
/// blank the windows never captured and leave the cursors out
/// ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
/// The lock applies before it ([`Batch::set_locked`](crate::Batch::set_locked)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filter {
    /// Whether a node marked never captured
    /// ([`Batch::set_never_captured`](crate::Batch::set_never_captured)) shows as an opaque black
    /// fill in its place, nothing below it drawn.
    pub blank_never_captured: bool,
    /// Whether the nodes marked cursors or drag icons
    /// ([`Batch::set_cursor`](crate::Batch::set_cursor)) are drawn.
    pub cursors: bool,
}

impl Filter {
    /// An output's: everything shown.
    pub const OUTPUT: Filter = Filter {
        blank_never_captured: false,
        cursors: true,
    };

    /// The marks it acts on: none for an output's.
    pub(crate) fn marks(self) -> Marks {
        Marks::NONE
            .with(Marks::NEVER_CAPTURED, self.blank_never_captured)
            .with(Marks::CURSOR, !self.cursors)
    }
}

/// What a view shows and how ([`Scene::add_view`](crate::Scene::add_view)): an output, a
/// capture of an output, or a view rooted at one window (a window's capture, picture in picture).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewConfig {
    /// The node the view draws, with everything below it, in the root's own space: the root's
    /// own position is not counted, nor its place in the tree, so that a view rooted at a window
    /// shows it at the same place wherever the window moves, raised or not. The root's size,
    /// opacity and clip count, as for any node; the nodes above it count only by their marks,
    /// which cover what they hold.
    pub root: NodeId,
    /// The logical point, in the root's own space, at the top-left corner of the view's image,
    /// before its transform.
    pub origin: Point,
    /// Its pixels per logical unit.
    pub scale: Scale,
    /// How its image, as logical space shows it, is turned into its pixels: an output's
    /// transform. With a quarter turn, the image is `height` pixels wide.
    pub transform: Transform,
    /// Its pixels' width, after the transform: its buffer's.
    pub width: u32,
    /// Its pixels' height, after the transform.
    pub height: u32,
    /// The frames it may have in flight, 1 or 2 (ADR-0133): it latches no more lists than these
    /// ([`Latch::Busy`](crate::Latch::Busy)). Its pool of lists holds one more.
    pub frames_in_flight: u8,
    /// Its final colour steps, applied after blending.
    pub steps: FinalSteps,
    /// What it blends into.
    pub target: BlendTarget,
    /// What it leaves out.
    pub filter: Filter,
    /// The output view whose image it may copy rather than draw again: a capture of that output.
    /// Its lists name that view's frame to copy ([`RenderList::copy_of`]) when its root, mapping,
    /// final steps and target equal that view's, that view latched since the scene last changed,
    /// and neither view's filter left anything out of what it drew. A view never copies itself.
    pub copies: Option<ViewId>,
}

impl ViewConfig {
    /// The size of its image before the transform: as logical space shows it.
    pub(crate) fn image_size(&self) -> (i64, i64) {
        let (width, height) = (i64::from(self.width), i64::from(self.height));
        if self.transform.swaps_axes() {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// Its pixels, after the transform.
    pub(crate) fn pixels(&self) -> Edges {
        Edges::of_size(self.width, self.height)
    }

    /// Whether a view of `self` draws its root into the same pixels, in the same colours, as a
    /// view of `other`: their filters apart, what each leaves out.
    pub(crate) fn draws_as(&self, other: &ViewConfig) -> bool {
        self.root == other.root && self.origin == other.origin && !self.redraws_from(other)
    }

    /// Whether its next list is to be drawn whole after a change from `old` to it: its pixels or
    /// its colours changed, which no comparison of entries sees.
    fn redraws_from(&self, old: &ViewConfig) -> bool {
        self.scale != old.scale
            || self.transform != old.transform
            || self.width != old.width
            || self.height != old.height
            || self.steps != old.steps
            || self.target != old.target
    }
}

/// A list of a view's pool: at home, ready to fill, or out with the renderer.
#[derive(Debug)]
pub(crate) enum PoolSlot {
    Home(RenderList),
    Out,
}

/// What a view drew of one node, itself or through a snapshot or a preview, at its last list: the
/// entry it gave the renderer, and enough besides to tell, at the next, whether the node changed,
/// moved, or changed its content. The walk writes each entry here once; the list is filled from
/// these records when the latch gives one. An entry's `damage` and `uploads` are its last list's,
/// never compared.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Record {
    pub(crate) entry: Entry,
    /// The latest stamp of the node and its ancestors up to the view's root, the root's own not
    /// counted: when one last moved in the tree. In its bits from [`GROUP_SHIFT`] up, the revision
    /// of the innermost named group that holds it ([`GroupRecord::revision`]), 0 for none. Not in a
    /// field of its own: a longer record costs the walk 2 instructions an entry.
    ///
    /// [`GroupRecord::revision`]: crate::groups::GroupRecord::revision
    pub(crate) stamp: u64,
    /// The generation of its description's index, 0 without one: an index freed and taken by
    /// another description is another colour.
    pub(crate) description_generation: u32,
    /// For an entry opaque in part, its node's count of changes of its opaque region
    /// ([`Drawing::opaque_revision`]); 0 for one opaque whole or below opacity 1, which draws
    /// the same whatever its region; [`COVERED`] for one opaque whole within a named group that
    /// weighs on it, which is not said opaque.
    ///
    /// [`Drawing::opaque_revision`]: crate::nodes::Drawing::opaque_revision
    pub(crate) opaque_revision: u32,
}

/// Where the revision of an entry's group starts in its record's stamp: below it, a scene whose
/// nodes move 10,000 times a second counts for three years, then starts again.
pub(crate) const GROUP_SHIFT: u32 = 40;
/// The highest revision of a group, which then starts again from 1.
pub(crate) const GROUP_REVISIONS: u32 = (1 << (u64::BITS - GROUP_SHIFT)) - 1;

impl Record {
    /// Has it follow the changes of a named group, by the group's `revision`.
    pub(crate) fn follow_group(&mut self, revision: u32) {
        self.stamp ^= u64::from(revision) << GROUP_SHIFT;
    }

    /// Whether neither its node nor one above moved in the tree since `old`, its last record:
    /// what lies in front of it now did then. A change of its group is no such move.
    pub(crate) fn stands_as(&self, old: &Record) -> bool {
        (self.stamp ^ old.stamp) << (u64::BITS - GROUP_SHIFT) == 0
    }

    /// Its content's generation: 0 for a fill.
    pub(crate) fn generation(&self) -> u64 {
        match self.entry.content {
            Content::Buffer { generation, .. } => generation,
            Content::Fill(_) => 0,
        }
    }

    /// Its visible region, as the latch works on it.
    pub(crate) fn visible(&self) -> Edges {
        let rect = self.entry.visible;
        Edges {
            x0: i64::from(rect.x),
            y0: i64::from(rect.y),
            x1: i64::from(rect.x) + i64::from(rect.width),
            y1: i64::from(rect.y) + i64::from(rect.height),
        }
    }

    /// Whether `self` draws what `old` drew, its content's generation apart: the same place,
    /// region, transform, opacity, corners, description, opaqueness and opaque region, and the same
    /// source of a buffer of the same size, or the same fill. Floats are compared by their bits.
    /// The buffer itself is not compared: a new one comes with a new generation, whose damage the
    /// surface gives.
    // Always inlined, whatever its callers: called, it cost the walk 2.5 instructions an entry of
    // `examples/latch.rs`'s `grid-1500/commit`, under callgrind.
    #[inline(always)]
    pub(crate) fn looks_like(&self, old: &Record) -> bool {
        let (new, old_entry) = (&self.entry, &old.entry);
        let same_content = match (new.content, old_entry.content) {
            (
                Content::Buffer { size, source, .. },
                Content::Buffer {
                    size: old_size,
                    source: old_source,
                    ..
                },
            ) => {
                size == old_size
                    && [source.x, source.y, source.w, source.h].map(f64::to_bits)
                        == [old_source.x, old_source.y, old_source.w, old_source.h]
                            .map(f64::to_bits)
            }
            (Content::Fill(colour), Content::Fill(old_colour)) => {
                [colour.red, colour.green, colour.blue, colour.alpha].map(f32::to_bits)
                    == [
                        old_colour.red,
                        old_colour.green,
                        old_colour.blue,
                        old_colour.alpha,
                    ]
                    .map(f32::to_bits)
            }
            _ => false,
        };
        same_content
            && new.destination == old_entry.destination
            && new.visible == old_entry.visible
            && new.transform == old_entry.transform
            && new.opacity.to_bits() == old_entry.opacity.to_bits()
            && new.corner_radius.to_bits() == old_entry.corner_radius.to_bits()
            && new.description == old_entry.description
            && self.description_generation == old.description_generation
            && self.opaque_revision == old.opaque_revision
            && new.opaque == old_entry.opaque
    }
}

/// A view of the scene.
#[derive(Debug)]
pub(crate) struct View {
    pub(crate) config: ViewConfig,
    pub(crate) pool: Vec<PoolSlot>,
    /// The record of the last list, by entry, and where each node's is: by node slot, an index
    /// into `records`, or `NO_RECORD`.
    pub(crate) records: Vec<Record>,
    pub(crate) record_of: Vec<u32>,
    /// Where the record of each entry drawn through a snapshot or a preview is, as `record_of`:
    /// by that snapshot or preview and the node drawn, since a list may draw a node several times.
    pub(crate) through_records: FxHashMap<(NodeId, NodeId), u32>,
    /// The record being written by the latch, swapped with `records` at its end.
    pub(crate) next_records: Vec<Record>,
    /// The groups its lists name, and the latch's work on them.
    pub(crate) groups: ViewGroups,
    /// Which of `records` the latch met.
    pub(crate) matched: Vec<bool>,
    /// The damage of each of the last lists after the first, newest at `ring_head`.
    pub(crate) ring: Vec<DamageSet>,
    pub(crate) ring_head: usize,
    /// The lists latched since the view was added, or since it was last to be drawn whole
    /// ([`View::draw_whole`]): 0 before its first, which is drawn whole.
    pub(crate) lists_since_whole: u64,
    /// The lists it gave since it was added: the last one's number.
    pub(crate) lists: u64,
    /// The scene's revision at the last latch that walked.
    pub(crate) latched_revision: Option<u64>,
    /// The frame of the last list it gave: the image a view that copies it copies.
    pub(crate) last_frame: Option<FrameId>,
    /// Whether its filter left anything out of its last walk: a node never captured blanked, or a
    /// cursor not drawn. Its image is then not another view's to copy.
    pub(crate) left_out: bool,
    /// Its configuration's changes ([`Scene::configure_view`](crate::Scene::configure_view)): a
    /// list takes the view's steps and target again when it holds an older count.
    pub(crate) configured: u64,
}

/// [`Record::opaque_revision`] of an entry opaque whole within its group alone.
pub(crate) const COVERED: u32 = u32::MAX;

/// No record for a node slot.
pub(crate) const NO_RECORD: u32 = u32::MAX;

impl View {
    /// The view `id` of the scene `scene`.
    pub(crate) fn new(scene: SceneId, id: ViewId, config: ViewConfig) -> View {
        let pixels = config.pixels();
        let mut view = View {
            config,
            pool: Vec::new(),
            records: Vec::new(),
            record_of: Vec::new(),
            through_records: FxHashMap::default(),
            next_records: Vec::new(),
            groups: ViewGroups::default(),
            matched: Vec::new(),
            ring: (0..BUFFER_AGES)
                .map(|_| DamageSet::new(pixels, DAMAGE_RECTS))
                .collect(),
            ring_head: 0,
            lists_since_whole: 0,
            lists: 0,
            latched_revision: None,
            last_frame: None,
            configured: 0,
            left_out: false,
        };
        view.fill_pool(scene, id);
        view
    }

    /// The lists its pool holds when every list is home: its frames in flight plus one.
    fn pool_places(&self) -> usize {
        usize::from(self.config.frames_in_flight) + 1
    }

    /// Adds lists to its pool, at home, until it holds its places.
    fn fill_pool(&mut self, scene: SceneId, id: ViewId) {
        while self.pool.len() < self.pool_places() {
            let index = self.pool.len();
            let list = RenderList::new(scene, id, index, self.config.steps, self.config.target);
            self.pool.push(PoolSlot::Home(list));
        }
    }

    /// Drops the lists at home past its places, those at the end of its pool: a list out there
    /// keeps its place until it comes home.
    // Cold, and called by `put_home` only for a list past its places, so that `put_home` stays
    // small enough for the latch to inline and the latch's loops keep their registers. Without
    // the mark, the case `grid-1500/camera` cost 6,200 instructions more a repeat under
    // callgrind, past the parity job's 0.1 %, and `grid-15/camera` 89 more.
    #[cold]
    fn trim_pool(&mut self) {
        while self.pool.len() > self.pool_places()
            && matches!(self.pool.last(), Some(PoolSlot::Home(_)))
        {
            self.pool.pop();
        }
    }

    /// Takes `config`, checked, for the view `id` of the scene `scene`. A change of its pixels or
    /// colours draws its next list whole; any change makes its next latch walk. Its pool takes
    /// its new frames in flight.
    pub(crate) fn configure(&mut self, scene: SceneId, id: ViewId, config: ViewConfig) {
        let old = self.config;
        self.config = config;
        self.configured = self.configured.wrapping_add(1);
        if config.redraws_from(&old) {
            self.draw_whole();
        }
        if config.frames_in_flight != old.frames_in_flight {
            self.fill_pool(scene, id);
            self.trim_pool();
        }
        if config != old {
            self.latched_revision = None;
        }
    }

    /// Has its next latch walk, and give a list drawn whole.
    pub(crate) fn draw_whole(&mut self) {
        // Its ages start again: no later list reads the damage of an older one, of its old size or
        // not.
        self.lists_since_whole = 0;
        self.latched_revision = None;
    }

    /// The lists out with the renderer.
    pub(crate) fn lists_out(&self) -> usize {
        self.pool
            .iter()
            .filter(|slot| matches!(slot, PoolSlot::Out))
            .count()
    }

    /// Takes a list home in the pool, unless as many lists as its frames in flight are out
    /// (ADR-0188).
    pub(crate) fn take_home_list(&mut self) -> Option<RenderList> {
        if self.lists_out() >= usize::from(self.config.frames_in_flight) {
            return None;
        }
        self.pool.iter_mut().find_map(|slot| {
            if matches!(slot, PoolSlot::Home(_)) {
                match std::mem::replace(slot, PoolSlot::Out) {
                    PoolSlot::Home(list) => Some(list),
                    PoolSlot::Out => None,
                }
            } else {
                None
            }
        })
    }

    /// Puts `list` back in its place of the pool; a place past its frames in flight, after they
    /// were lowered, goes with its list.
    pub(crate) fn put_home(&mut self, list: RenderList) {
        // Only a list past its places, its view's frames in flight lowered while it was out,
        // leaves places to drop: the last of them to come home drops them all.
        let past_places = list.data.pool_index >= self.pool_places();
        if let Some(slot) = self.pool.get_mut(list.data.pool_index) {
            *slot = PoolSlot::Home(list);
        }
        if past_places {
            self.trim_pool();
        }
    }

    /// Records this list's damage, newest first, dropping the oldest past `BUFFER_AGES`.
    pub(crate) fn push_damage(&mut self, damage: &DamageSet) {
        self.ring_head = (self.ring_head + BUFFER_AGES - 1) % BUFFER_AGES;
        if let Some(slot) = self.ring.get_mut(self.ring_head) {
            slot.copy_from(damage);
        }
    }

    /// The damage of the list `back` lists before the newest: 0 for the newest.
    pub(crate) fn ring_damage(&self, back: usize) -> Option<&DamageSet> {
        self.ring.get((self.ring_head + back) % BUFFER_AGES)
    }
}
