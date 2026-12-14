//! A view: one consumer of the scene, its mapping to its pixels, its pool of lists, its record of
//! its last list and its damage by buffer age.

use yuna_colour::steps::{BlendTarget, FinalSteps};
use yuna_types::{Point, Scale, Transform};

use crate::list::{Content, Entry, RenderList};
use crate::region::{DamageSet, Edges};
use crate::{BUFFER_AGES, DAMAGE_RECTS, NodeId, SceneId, ViewId};

/// What a view shows and how ([`Scene::add_view`](crate::Scene::add_view)). An output's view is
/// the one kind now; a capture's filter comes at M2.7b.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewConfig {
    /// The node the view draws, with everything below it.
    pub root: NodeId,
    /// The logical point at the top-left corner of the view's image, before its transform.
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
}

/// A list of a view's pool: at home, ready to fill, or out with the renderer.
#[derive(Debug)]
pub(crate) enum PoolSlot {
    Home(RenderList),
    Out,
}

/// What a view drew of one node at its last list: the entry it gave the renderer, and enough
/// besides to tell, at the next, whether the node changed, moved, or changed its content. The
/// walk writes each entry here once; the list is filled from these records when the latch gives
/// one. An entry's `damage` and `uploads` are its last list's, never compared.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Record {
    pub(crate) entry: Entry,
    /// The latest stamp of the node and its ancestors: when one last moved in the tree.
    pub(crate) stamp: u64,
    /// The generation of its description's index, 0 without one: an index freed and taken by
    /// another description is another colour.
    pub(crate) description_generation: u32,
}

impl Record {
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
    /// region, transform, opacity, corners, description and opaqueness, and the same source of a
    /// buffer of the same size, or the same fill. Floats are compared by their bits. The buffer
    /// itself is not compared: a new one comes with a new generation, whose damage the surface
    /// gives.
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
    /// The record being written by the latch, swapped with `records` at its end.
    pub(crate) next_records: Vec<Record>,
    /// Which of `records` the latch met.
    pub(crate) matched: Vec<bool>,
    /// The damage of each of the last lists after the first, newest at `ring_head`.
    pub(crate) ring: Vec<DamageSet>,
    pub(crate) ring_head: usize,
    /// The lists latched since the view was added.
    pub(crate) lists_latched: u64,
    /// The scene's revision at the last latch that walked.
    pub(crate) latched_revision: Option<u64>,
}

/// No record for a node slot.
pub(crate) const NO_RECORD: u32 = u32::MAX;

impl View {
    /// The view `id` of the scene `scene`.
    pub(crate) fn new(scene: SceneId, id: ViewId, config: ViewConfig) -> View {
        let lists = usize::from(config.frames_in_flight) + 1;
        let pixels = config.pixels();
        View {
            config,
            pool: (0..lists)
                .map(|index| {
                    PoolSlot::Home(RenderList::new(
                        scene,
                        id,
                        index,
                        config.steps,
                        config.target,
                    ))
                })
                .collect(),
            records: Vec::new(),
            record_of: Vec::new(),
            next_records: Vec::new(),
            matched: Vec::new(),
            ring: (0..BUFFER_AGES)
                .map(|_| DamageSet::new(pixels, DAMAGE_RECTS))
                .collect(),
            ring_head: 0,
            lists_latched: 0,
            latched_revision: None,
        }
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

    /// Puts `list` back in its place of the pool.
    pub(crate) fn put_home(&mut self, list: RenderList) {
        if let Some(slot) = self.pool.get_mut(list.data.pool_index) {
            *slot = PoolSlot::Home(list);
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
