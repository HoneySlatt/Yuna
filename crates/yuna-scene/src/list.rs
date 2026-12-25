//! A render list: what a view latched for one frame, immutable once out, recycled when the
//! renderer returns it
//! ([ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).

use std::ops::Range;

use yuna_colour::description::Description;
use yuna_colour::steps::{BlendTarget, FinalSteps};
use yuna_types::{
    BufferId, BufferRect, BufferSourceRect, DeviceRect, FrameId, PixelRect, Transform,
};

use crate::batch::{BufferSize, Colour};
use crate::groups::JoinedGroup;
use crate::latch::OpaqueRun;
use crate::nodes::{HistoryStep, changed_since};
use crate::region::Edges;
use crate::transform::{apply, inverse};
use crate::{BUFFER_AGES, DescriptionIndex, NodeId, SceneId, ViewId};

/// One frame of one view: its entries in drawing order, back to front, and its damage for each age
/// of the buffer it is drawn into. The latch fills it; it goes to the renderer, which reads it and
/// gives it back ([`Scene::return_list`](crate::Scene::return_list)) once the GPU has read it: the
/// buffers it draws stay in use until then. Its storage is reused for the view's next frames.
///
/// Its entries are drawn over opaque black, the empty background: what no entry covers is black.
/// The lock relies on it: what it hides is drawn by no entry, and shows black.
///
/// It is a handle to storage its view allocated once: moving it moves a pointer.
#[derive(Debug)]
pub struct RenderList {
    pub(crate) data: Box<ListData>,
}

/// What a render list holds.
#[derive(Debug)]
pub(crate) struct ListData {
    /// The scene it belongs to: another scene takes no use back from it.
    pub(crate) scene: SceneId,
    pub(crate) view: ViewId,
    /// Its place in its view's pool.
    pub(crate) pool_index: usize,
    pub(crate) frame: FrameId,
    /// Its place among the lists its view gave, from 1.
    pub(crate) number: u64,
    pub(crate) entries: Vec<Entry>,
    /// The damage of every age, one after the other; `ages` cuts them.
    pub(crate) damage: Vec<PixelRect>,
    pub(crate) ages: [Range<u32>; BUFFER_AGES],
    /// The ages whose damage is known: 1 to `known_ages`; older buffers are drawn whole.
    pub(crate) known_ages: usize,
    /// The upload histories of the entries whose content changed, one after the other.
    pub(crate) uploads: Vec<HistoryStep>,
    /// The entries drawn through snapshots and previews, a run each, in the entries' order.
    pub(crate) throughs: Vec<ThroughRun>,
    /// The groups to join as one picture each, front to back, each before those it holds.
    pub(crate) groups: Vec<JoinedGroup>,
    /// The entries with opaque pieces, front to back, and their pieces, one after the other, as
    /// the latch found them. Read only in a list out: a list at home holds older ones.
    pub(crate) opaque_runs: Vec<OpaqueRun>,
    pub(crate) opaque: Vec<Edges>,
    /// The scene's table of descriptions as it was at the latch, by index.
    pub(crate) descriptions: Vec<Option<Description>>,
    /// The version of the table `descriptions` copies.
    pub(crate) descriptions_version: Option<u64>,
    pub(crate) steps: FinalSteps,
    pub(crate) target: BlendTarget,
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Whether the scene was locked at its latch.
    pub(crate) locked: bool,
    /// The view and frame whose image equals its own, for the renderer to copy.
    pub(crate) copy_of: Option<(ViewId, FrameId)>,
    /// The view's configuration its steps and target were taken from: its count of changes.
    pub(crate) configured: u64,
}

/// What one entry draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Content {
    /// A client's buffer.
    Buffer {
        /// The buffer.
        buffer: BufferId,
        /// Its size in its own pixels.
        size: BufferSize,
        /// The generation of the surface's content: what the renderer's texture must hold.
        generation: u64,
        /// The part of the buffer shown, in buffer pixels before its transform.
        source: BufferSourceRect,
    },
    /// A solid fill.
    Fill(Colour),
}

/// What a run of entries is drawn through ([`ThroughRun`]): a snapshot of the window their nodes
/// were in, or a preview of the window their nodes are in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Through {
    /// This snapshot ([`Batch::create_snapshot`](crate::Batch::create_snapshot)).
    Snapshot(NodeId),
    /// This preview ([`Batch::create_preview`](crate::Batch::create_preview)).
    Preview(NodeId),
}

impl Through {
    /// The snapshot or the preview.
    pub fn node(self) -> NodeId {
        match self {
            Through::Snapshot(node) | Through::Preview(node) => node,
        }
    }
}

/// The entries of a list drawn through one snapshot or preview: next to each other, they are
/// together its image, for an effect that needs one
/// ([ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThroughRun {
    /// The snapshot or the preview.
    pub through: Through,
    /// The entries, by their places in [`RenderList::entries`]: one at least.
    pub entries: Range<usize>,
}

/// One thing a list draws: a node's buffer or fill, where and how.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The node it draws: a surface, a fill, or the node a blank stands for. A preview draws the
    /// live window's nodes, so that a list may hold several entries of one node; an entry of a
    /// snapshot names the node frozen, stale once that node is destroyed
    /// ([`RenderList::throughs`]).
    pub node: NodeId,
    /// What it draws.
    pub content: Content,
    /// Where the content goes, in the view's pixels: the source, turned by `transform`, fills it.
    /// It may start left of or above the view, or pass its far edges, by 2^30 pixels at most from
    /// the view's top-left pixel: a node larger is cut there, the source of its content with it.
    pub destination: DeviceRect,
    /// How the source is turned onto the destination: the buffer's transform, then the view's.
    pub transform: Transform,
    /// Its opacity within the innermost of the list's groups that holds it
    /// ([`RenderList::groups`]), which fade it further: from just above 0 to 1. A blank, what a
    /// capture draws in place of a node never captured, is at 1.
    pub opacity: f32,
    /// The radius of its destination's rounded corners, in the view's pixels; through a snapshot or
    /// a preview stretched more along one axis, the lesser stretch's.
    pub corner_radius: f32,
    /// What its colours mean, in the list's table; none for sRGB.
    pub description: Option<DescriptionIndex>,
    /// Whether it covers its whole visible region opaquely: its opacity is 1, its opaque region
    /// covers it, its rounded corners apart, and no group that holds it weighs on it
    /// ([`JoinedGroup::weighs`]).
    pub opaque: bool,
    /// The part of the view it may draw: its destination cut by its clips and the groups' boxes
    /// above it, and by the view. The renderer draws nothing outside it.
    pub visible: PixelRect,
    /// The box of what changed in it since the view's last list, inside `visible`, less what
    /// opaque entries in front hide; none if nothing did. Each entry carries its own, so that a
    /// change of one node never damages another's
    /// ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
    pub damage: Option<PixelRect>,
    /// The slot of its buffer in the scene's table: what returning the list ends a use of.
    pub(crate) buffer_slot: Option<u32>,
    /// Its upload history in the list's, if its content changed since the view's last list.
    pub(crate) uploads: Range<u32>,
}

impl Entry {
    /// The point of its buffer, in the buffer's pixels before its transform, that it shows at the
    /// point (`x`, `y`) of the view's pixels; none for a fill or an empty destination. A pixel's
    /// centre is half a pixel past its corner. Outside its destination the mapping goes on, past
    /// the source.
    pub fn buffer_point(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let Content::Buffer { source, .. } = self.content else {
            return None;
        };
        if self.destination.is_empty() {
            return None;
        }
        let across = (x - f64::from(self.destination.x)) / f64::from(self.destination.width);
        let down = (y - f64::from(self.destination.y)) / f64::from(self.destination.height);
        let (a, b) = apply(inverse(self.transform), across, down);
        Some((source.x + a * source.w, source.y + b * source.h))
    }
}

/// A view's damage for a buffer of a given age.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Damage<'a> {
    /// Draw the whole view: the buffer's age is unknown, 0, or older than the ages kept.
    Whole,
    /// Draw these rectangles of the view; none if nothing changed since.
    Rects(&'a [PixelRect]),
}

/// What of a buffer the renderer uploads into a texture that holds an older content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Upload {
    /// Nothing: the texture holds the entry's content.
    Nothing,
    /// This rectangle of the buffer, in its pixels: everything that changed since the texture's
    /// content.
    Rect(BufferRect),
    /// The whole buffer: the history does not reach back to the texture's content.
    Whole,
}

impl RenderList {
    pub(crate) fn new(
        scene: SceneId,
        view: ViewId,
        pool_index: usize,
        steps: FinalSteps,
        target: BlendTarget,
    ) -> Self {
        let data = ListData {
            scene,
            view,
            pool_index,
            frame: FrameId(0),
            number: 0,
            entries: Vec::new(),
            damage: Vec::new(),
            ages: std::array::from_fn(|_| 0..0),
            known_ages: 0,
            uploads: Vec::new(),
            throughs: Vec::new(),
            groups: Vec::new(),
            opaque_runs: Vec::new(),
            opaque: Vec::new(),
            descriptions: Vec::new(),
            descriptions_version: None,
            steps,
            target,
            width: 0,
            height: 0,
            locked: false,
            copy_of: None,
            configured: 0,
        };
        RenderList {
            data: Box::new(data),
        }
    }

    /// The frame it was latched for.
    pub fn frame(&self) -> FrameId {
        self.data.frame
    }

    /// Its place among the lists its view gave, from 1: a buffer that holds the image of the list
    /// numbered `n` is as old, for [`damage`](RenderList::damage), as this number less `n`, however
    /// many of the lists between were drawn.
    pub fn number(&self) -> u64 {
        self.data.number
    }

    /// The scene it is of.
    pub fn scene(&self) -> SceneId {
        self.data.scene
    }

    /// The view that latched it.
    pub fn view(&self) -> ViewId {
        self.data.view
    }

    /// The size of the view's pixels: its width and height.
    pub fn size(&self) -> (u32, u32) {
        (self.data.width, self.data.height)
    }

    /// Its entries, back to front.
    pub fn entries(&self) -> &[Entry] {
        &self.data.entries
    }

    /// What to draw again into a buffer that holds the view's image of `age` frames ago: 1 for
    /// the frame before this one. A buffer of age 0, of an unknown age, or older than
    /// [`BUFFER_AGES`] is drawn whole. Every entry draws, within it, what lies under its visible
    /// region.
    pub fn damage(&self, age: usize) -> Damage<'_> {
        if age == 0 || age > self.data.known_ages {
            return Damage::Whole;
        }
        let range = self.data.ages[age - 1].clone();
        Damage::Rects(
            self.data
                .damage
                .get(range.start as usize..range.end as usize)
                .unwrap_or(&[]),
        )
    }

    /// Its runs of entries drawn through snapshots and previews, in the entries' order; the entries
    /// in none are drawn from where their own nodes lie.
    pub fn throughs(&self) -> &[ThroughRun] {
        &self.data.throughs
    }

    /// The groups it draws faded or rounded, each to be joined as one picture, front to back, each
    /// before those it holds; at most [`JOINED_DEPTH`](crate::JOINED_DEPTH) within one another. A
    /// group that neither fades nor rounds what it holds is not named: its entries are drawn as if it
    /// were not there.
    pub fn groups(&self) -> &[JoinedGroup] {
        &self.data.groups
    }

    /// The opacity of the entry at `index` of [`entries`](RenderList::entries), times that of every
    /// group that holds it; 0 past the last.
    pub fn opacity_over_all(&self, index: usize) -> f32 {
        let own = self.data.entries.get(index).map_or(0.0, |e| e.opacity);
        self.data
            .groups
            .iter()
            .filter(|group| group.entries.contains(&index))
            .fold(own, |opacity, group| opacity * group.opacity)
    }

    /// Where the entry at `index` of [`entries`](RenderList::entries) hides what lies behind it:
    /// its node's opaque region in the view's pixels, rounded inward, less its rounded corners'
    /// squares, cut by its clips; none for an entry below opacity 1. The pieces may overlap. They
    /// cover the whole visible region of an entry said [`opaque`](Entry::opaque).
    ///
    /// They hide what lies behind within every group that does not [weigh](JoinedGroup::weighs)
    /// there, and within the innermost that does; past that group, they hide nothing.
    ///
    /// The latch leaves out of the damage what changes behind these pieces, so the renderer must
    /// draw them so that nothing shows through, whatever the buffer's alpha there: a filter may
    /// mix in texels from outside the opaque region.
    pub fn opaque_pieces(&self, index: usize) -> impl Iterator<Item = PixelRect> + '_ {
        // The runs name the entries front to back, the list holds them back to front.
        let from_front = self.data.entries.len().checked_sub(index + 1);
        let runs = &self.data.opaque_runs;
        from_front
            .and_then(|entry| {
                runs.binary_search_by_key(&entry, |run| run.entry as usize)
                    .ok()
            })
            .and_then(|at| self.data.opaque.get(runs.get(at)?.pieces.clone()))
            .unwrap_or(&[])
            .iter()
            .map(|piece| piece.to_pixel_rect())
    }

    /// The colour description at `index` in the scene's table as it was at the latch.
    pub fn description(&self, index: DescriptionIndex) -> Option<&Description> {
        self.data.descriptions.get(index.get())?.as_ref()
    }

    /// What of `entry`'s buffer to upload into a texture that holds the surface's content of
    /// generation `held`. An entry whose content did not change since the view's last list
    /// carries no history: a texture behind it is uploaded whole. A fill uploads nothing.
    pub fn upload(&self, entry: &Entry, held: u64) -> Upload {
        let Content::Buffer { generation, .. } = entry.content else {
            return Upload::Nothing;
        };
        let steps = self
            .data
            .uploads
            .get(entry.uploads.start as usize..entry.uploads.end as usize)
            .unwrap_or(&[]);
        match changed_since(steps, held, generation) {
            Some(None) => Upload::Nothing,
            Some(Some(rect)) => Upload::Rect(rect),
            None => Upload::Whole,
        }
    }

    /// The view's final colour steps, applied after blending.
    pub fn steps(&self) -> &FinalSteps {
        &self.data.steps
    }

    /// What the view blends into.
    pub fn target(&self) -> BlendTarget {
        self.data.target
    }

    /// Whether it was latched while the scene was locked: it then draws only what the lock shows
    /// ([`Batch::set_locked`](crate::Batch::set_locked)). A buffer drawn from it carries the mark,
    /// so that nothing drawn unlocked is shown or restored while the session is locked
    /// ([ADR-0133](../../../docs/adr/0133-yunas-scene-retained-its-damage-found-at-each-latch.md)).
    pub fn locked(&self) -> bool {
        self.data.locked
    }

    /// The output view's frame whose image this list's view may copy rather than draw again: its
    /// image is that frame's ([`ViewConfig::copies`](crate::ViewConfig::copies)); none to draw it.
    /// Its entries and its damage are its own view's either way, its damage counted from its own
    /// view's last list.
    pub fn copy_of(&self) -> Option<(ViewId, FrameId)> {
        self.data.copy_of
    }
}
