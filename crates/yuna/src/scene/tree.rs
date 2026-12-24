//! One output's part of the scene: its root, its background and its groups, changed from one
//! frame's picture to the next by one batch that holds only what changed.
//!
//! The picture last fed is the record: the scene is never read back. A batch the scene refuses, a
//! bug of Yuna's, costs the output its nodes: they are destroyed, and the whole picture is fed
//! again in one batch
//! ([ADR-0188](../../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).

use std::collections::HashMap;

use yuna_colour::steps::{BlendTarget, FinalSteps};
use yuna_scene::{
    Batch, Colour, Effects, Filter, NodeId, NodeState, Owner, Refusal, Scene, ViewConfig, ViewId,
    ViewRefusal, ZOrder,
};
use yuna_types::{Point, Rect, Scale, Size, SurfaceId, Transform};

use super::picture::{GroupKey, Picture, Place, ShownSurface, whole_of};

/// An output's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Shape {
    pub width: u32,
    pub height: u32,
    pub scale: Scale,
}

impl Shape {
    /// Its size in logical units.
    fn size(self) -> Size {
        Size {
            w: f64::from(self.width) / self.scale.get(),
            h: f64::from(self.height) / self.scale.get(),
        }
    }
}

/// One output's nodes and view.
#[derive(Debug)]
pub(super) struct OutputTree {
    shape: Shape,
    background_colour: Colour,
    /// Its nodes and what they show; none before its first frame, and after a rebuild was refused
    /// too: the next frame builds it whole.
    built: Option<Built>,
    /// Its view, added at its first frame.
    view: Option<ViewId>,
    /// The picture its nodes show.
    last: Picture,
    /// The picture being written.
    next: Picture,
    matching: Matching,
    restacking: Restacking,
    /// What its view blends into.
    target: BlendTarget,
    /// Whether the last feed created or destroyed nodes, or moved some in the stack.
    rearranged: bool,
}

/// An output's nodes.
#[derive(Debug)]
struct Built {
    root: NodeId,
    background: NodeId,
    shape: Shape,
    /// The node of each group of the picture shown.
    groups: Vec<NodeId>,
    /// The node of each surface of the picture shown.
    surfaces: Vec<NodeId>,
    /// The two lists the next picture's nodes are written in.
    next_groups: Vec<NodeId>,
    next_surfaces: Vec<NodeId>,
}

impl Built {
    /// Writes in `batch` the end of every node of it the scene knows: created, or handed out for a
    /// batch it refused. A node the refused batch would have destroyed goes with the root.
    fn give_back(&self, scene: &Scene, batch: &mut Batch) {
        // The root last: what it holds is unknown once it is destroyed.
        let nodes = self.surfaces.iter().chain(&self.groups);
        for &node in nodes.chain([&self.background, &self.root]) {
            if scene.node_state(node) != NodeState::Unknown {
                batch.destroy(node);
            }
        }
    }
}

/// How a feed went.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fed {
    /// The scene took what changed.
    Applied,
    /// The scene refused it, and the output was fed whole again, or not if that was refused too.
    Rebuilt {
        refusal: Refusal,
        again: Option<Refusal>,
    },
}

/// The nodes below the groups, back to front: the background.
const BELOW_GROUPS: usize = 1;

impl OutputTree {
    pub(super) fn new(shape: Shape, background_colour: Colour, target: BlendTarget) -> OutputTree {
        OutputTree {
            shape,
            background_colour,
            built: None,
            view: None,
            last: Picture::default(),
            next: Picture::default(),
            matching: Matching::default(),
            restacking: Restacking::default(),
            target,
            rearranged: false,
        }
    }

    /// The picture of its next frame, empty, for the caller to write before
    /// [`OutputTree::feed`].
    pub(super) fn next_picture(&mut self) -> &mut Picture {
        self.next.clear();
        &mut self.next
    }

    /// Its view, once fed.
    pub(super) fn view(&self) -> Option<ViewId> {
        self.view
    }

    /// The surfaces of the picture last fed and their nodes, back to front.
    pub(super) fn surfaces(&self) -> impl Iterator<Item = (&ShownSurface, NodeId)> {
        let nodes = self.built.iter().flat_map(|built| &built.surfaces);
        self.last.surfaces.iter().zip(nodes.copied())
    }

    /// Every node of it, once fed.
    pub(super) fn nodes(&self) -> impl Iterator<Item = NodeId> {
        self.built.iter().flat_map(|built| {
            let shown = built.groups.iter().chain(&built.surfaces);
            [built.root, built.background]
                .into_iter()
                .chain(shown.copied())
        })
    }

    /// Whether the last feed created or destroyed nodes, or moved some in the stack.
    pub(super) fn rearranged(&self) -> bool {
        self.rearranged
    }

    /// Whether `node` is its background.
    pub(super) fn is_background(&self, node: NodeId) -> bool {
        self.built
            .as_ref()
            .is_some_and(|built| built.background == node)
    }

    /// Makes the scene show the picture written since [`OutputTree::next_picture`], on an output
    /// of `shape`. `batch` and `effects` are cleared first; `effects` then holds what the last
    /// batch caused.
    pub(super) fn feed(
        &mut self,
        shape: Shape,
        scene: &mut Scene,
        batch: &mut Batch,
        effects: &mut Effects,
    ) -> Result<Fed, ViewRefusal> {
        self.shape = shape;
        batch.clear();
        let mut built = match self.built.take() {
            Some(built) => built,
            None => self.begin(scene, batch),
        };
        self.write(&mut built, scene, batch);
        let fed = match scene.apply(batch, effects) {
            Ok(()) => {
                self.built = Some(built);
                Fed::Applied
            }
            Err(refusal) => {
                let again = self.rebuild(built, scene, batch, effects).err();
                Fed::Rebuilt { refusal, again }
            }
        };
        std::mem::swap(&mut self.last, &mut self.next);
        self.configure_view(scene)?;
        Ok(fed)
    }

    /// Takes the output out of the scene: its view, and its nodes in one batch.
    pub(super) fn remove(self, scene: &mut Scene, batch: &mut Batch, effects: &mut Effects) {
        if let Some(view) = self.view
            && scene.remove_view(view).is_err()
        {
            tracing::error!("the scene has no such view to remove");
        }
        let Some(built) = self.built else {
            return;
        };
        batch.clear();
        batch.destroy(built.root);
        if let Err(refusal) = scene.apply(batch, effects) {
            tracing::error!(?refusal, "the scene refused to remove an output's nodes");
        }
    }

    /// Creates the output's root and background, holding nothing: what the record says from then
    /// on is an empty picture.
    fn begin(&mut self, scene: &mut Scene, batch: &mut Batch) -> Built {
        self.last.clear();
        let root = scene.new_node_id(Owner::Yuna);
        let background = scene.new_node_id(Owner::Yuna);
        let size = self.shape.size();
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, size);
        batch.create_fill(background, Some(root), ZOrder::Top);
        batch.set_colour(background, self.background_colour);
        cover(batch, background, size);
        Built {
            root,
            background,
            shape: self.shape,
            groups: Vec::new(),
            surfaces: Vec::new(),
            next_groups: Vec::new(),
            next_surfaces: Vec::new(),
        }
    }

    /// Destroys the nodes of `refused`, those the refused batch would have created included, and
    /// feeds the picture whole, in one batch. Refused too, it leaves the output no node.
    fn rebuild(
        &mut self,
        refused: Built,
        scene: &mut Scene,
        batch: &mut Batch,
        effects: &mut Effects,
    ) -> Result<(), Refusal> {
        batch.clear();
        refused.give_back(scene, batch);
        let mut built = self.begin(scene, batch);
        self.write(&mut built, scene, batch);
        let Err(refusal) = scene.apply(batch, effects) else {
            self.built = Some(built);
            return Ok(());
        };
        batch.clear();
        refused.give_back(scene, batch);
        built.give_back(scene, batch);
        if let Err(refusal) = scene.apply(batch, effects) {
            tracing::error!(?refusal, "the scene refused to remove an output's nodes");
        }
        Err(refusal)
    }

    /// Adds the output's view, or gives it its new root or shape.
    fn configure_view(&mut self, scene: &mut Scene) -> Result<(), ViewRefusal> {
        let Some(built) = &self.built else {
            return Ok(());
        };
        let config = view_of(built.root, self.shape, self.target);
        match self.view {
            Some(view) if scene.view_config(view) == Some(&config) => Ok(()),
            Some(view) => scene.configure_view(view, config),
            None => {
                self.view = Some(scene.add_view(config)?);
                Ok(())
            }
        }
    }

    /// Writes in `batch` what takes the scene from the last picture, which `built`'s nodes show,
    /// to the next, and gives `built` the next one's nodes.
    fn write(&mut self, built: &mut Built, scene: &mut Scene, batch: &mut Batch) {
        if built.shape != self.shape {
            built.shape = self.shape;
            let size = self.shape.size();
            batch.set_size(built.root, size);
            cover(batch, built.background, size);
        }
        let (last, next) = (&self.last, &self.next);
        self.matching.find(last, next);
        let matching = &self.matching;
        self.rearranged = matching.rearranged;
        for (index, group) in last.groups.iter().enumerate() {
            if matching.group_gone(index) {
                // With its surfaces.
                batch.destroy(built.groups[index]);
                continue;
            }
            for surface in group.surfaces.clone() {
                if matching.surface_gone(surface) {
                    batch.destroy(built.surfaces[surface]);
                }
            }
        }
        let mut groups = std::mem::take(&mut built.next_groups);
        let mut surfaces = std::mem::take(&mut built.next_surfaces);
        groups.clear();
        surfaces.clear();
        for (index, group) in next.groups.iter().enumerate() {
            let was = matching.group(index);
            let node = match was {
                Some(was) => built.groups[was],
                None => {
                    let node = scene.new_node_id(group.owner);
                    batch.create_group(node, Some(built.root), ZOrder::Top);
                    batch.set_snaps_corner(node, true);
                    node
                }
            };
            groups.push(node);
            let old = was.map(|was| &last.groups[was]);
            set_place(batch, node, group.place, old.map(|old| old.place));
            if old.map_or(1.0, |old| old.opacity) != group.opacity {
                batch.set_opacity(node, group.opacity);
            }
            for index in group.surfaces.clone() {
                let was = matching.surface(index);
                let child = match was {
                    Some(was) => built.surfaces[was],
                    None => {
                        let child = scene.new_node_id(group.owner);
                        batch.create_surface(child, Some(node), ZOrder::Top);
                        child
                    }
                };
                surfaces.push(child);
                write_surface(batch, child, (last, was), (next, index));
            }
            self.restacking.restack(
                batch,
                node,
                0,
                &surfaces[group.surfaces.clone()],
                &matching.surfaces[group.surfaces.clone()],
            );
        }
        self.restacking
            .restack(batch, built.root, BELOW_GROUPS, &groups, &matching.groups);
        built.next_groups = std::mem::replace(&mut built.groups, groups);
        built.next_surfaces = std::mem::replace(&mut built.surfaces, surfaces);
    }
}

/// What an output's view is: `root` on pixels of `shape`, blended into `target`, with no final step.
fn view_of(root: NodeId, shape: Shape, target: BlendTarget) -> ViewConfig {
    ViewConfig {
        root,
        origin: Point::default(),
        scale: shape.scale,
        transform: Transform::Normal,
        width: shape.width,
        height: shape.height,
        frames_in_flight: 1,
        steps: FinalSteps::NONE,
        target,
        filter: Filter::OUTPUT,
        copies: None,
    }
}

/// Makes a fill opaque and as large as `size`.
fn cover(batch: &mut Batch, fill: NodeId, size: Size) {
    batch.set_size(fill, size);
    batch.set_opaque_region(fill, &[Rect::new(0.0, 0.0, size.w, size.h)]);
}

/// Puts `node` at `place`, if it was not there.
fn set_place(batch: &mut Batch, node: NodeId, place: Place, was: Option<Place>) {
    if was.map_or(Point::default(), |was| was.corner) != place.corner {
        batch.set_position(node, place.corner);
    }
    if was.is_none_or(|was| was.size != place.size) {
        batch.set_size(node, place.size);
    }
}

/// Writes what changed of the surface `node` shows, from the one at `last.1` in `last.0`, none
/// for a node just created, to the one at `next.1` in `next.0`.
fn write_surface(
    batch: &mut Batch,
    node: NodeId,
    last: (&Picture, Option<usize>),
    next: (&Picture, usize),
) {
    let (picture, surface) = (next.0, &next.0.surfaces[next.1]);
    let old = last.1.map(|index| &last.0.surfaces[index]);
    set_place(batch, node, surface.place, old.map(|old| old.place));
    if old.map_or_else(Default::default, |old| old.placement) != surface.placement {
        batch.set_placement(node, surface.placement);
    }
    if old.and_then(|old| old.source) != surface.source {
        batch.set_source(node, surface.source);
    }
    if old.map_or(Transform::Normal, |old| old.transform) != surface.transform {
        batch.set_buffer_transform(node, surface.transform);
    }
    let opaque = picture.opaque_of(surface);
    if old.map_or(&[][..], |old| last.0.opaque_of(old)) != opaque {
        batch.set_opaque_region(node, opaque);
    }
    let Some(old) = old else {
        // The first content of a node is new whole, whatever its damage.
        batch.set_buffer(node, Some(surface.buffer), surface.generation, &[]);
        return;
    };
    if old.generation == surface.generation {
        return;
    }
    let whole = [whole_of(surface.buffer.size)];
    let damage = picture
        .damage_since(surface, old.generation)
        .unwrap_or(&whole);
    if old.buffer == surface.buffer {
        batch.damage_surface(node, surface.generation, damage);
    } else {
        batch.set_buffer(node, Some(surface.buffer), surface.generation, damage);
    }
}

/// Which groups and surfaces of the last picture the next one shows again.
#[derive(Debug, Default)]
struct Matching {
    /// Whether the two pictures show other things, or the same in another order.
    rearranged: bool,
    /// Where each group of the next picture was in the last.
    groups: Vec<Option<usize>>,
    /// Where each surface of the next picture was in the last, in the same group.
    surfaces: Vec<Option<usize>>,
    groups_kept: Vec<bool>,
    surfaces_kept: Vec<bool>,
    groups_at: HashMap<GroupKey, usize>,
    /// Each surface of the last picture: its group's place and its own.
    surfaces_at: HashMap<SurfaceId, (usize, usize)>,
}

impl Matching {
    fn find(&mut self, last: &Picture, next: &Picture) {
        self.groups.clear();
        self.surfaces.clear();
        self.groups_kept.clear();
        self.surfaces_kept.clear();
        self.rearranged = !same_things(last, next);
        if !self.rearranged {
            // Most frames: what is shown is what was, in the same order.
            self.groups.extend((0..next.groups.len()).map(Some));
            self.surfaces.extend((0..next.surfaces.len()).map(Some));
            self.groups_kept.resize(last.groups.len(), true);
            self.surfaces_kept.resize(last.surfaces.len(), true);
            return;
        }
        self.groups_kept.resize(last.groups.len(), false);
        self.surfaces_kept.resize(last.surfaces.len(), false);
        self.groups_at.clear();
        self.surfaces_at.clear();
        for (at, group) in last.groups.iter().enumerate() {
            self.groups_at.insert(group.key, at);
            for surface in group.surfaces.clone() {
                self.surfaces_at
                    .insert(last.surfaces[surface].id, (at, surface));
            }
        }
        for group in &next.groups {
            // Taken out, so that a picture that named one thing twice would give the second a
            // node of its own.
            let was = self.groups_at.remove(&group.key);
            self.groups.push(was);
            if let Some(was) = was {
                self.groups_kept[was] = true;
            }
            for surface in &next.surfaces[group.surfaces.clone()] {
                let at = self
                    .surfaces_at
                    .get(&surface.id)
                    .filter(|(group, _)| Some(*group) == was)
                    .map(|&(_, at)| at);
                if let Some(at) = at {
                    self.surfaces_at.remove(&surface.id);
                    self.surfaces_kept[at] = true;
                }
                self.surfaces.push(at);
            }
        }
    }

    fn group(&self, index: usize) -> Option<usize> {
        self.groups[index]
    }

    fn surface(&self, index: usize) -> Option<usize> {
        self.surfaces[index]
    }

    /// Whether the last picture's group at `index` is not in the next.
    fn group_gone(&self, index: usize) -> bool {
        !self.groups_kept[index]
    }

    /// Whether the last picture's surface at `index` is not in the next, in the same group.
    fn surface_gone(&self, index: usize) -> bool {
        !self.surfaces_kept[index]
    }
}

/// Whether two pictures show the same groups and surfaces, in the same order.
fn same_things(last: &Picture, next: &Picture) -> bool {
    last.groups.len() == next.groups.len()
        && last.surfaces.len() == next.surfaces.len()
        && last
            .groups
            .iter()
            .zip(&next.groups)
            .all(|(old, new)| old.key == new.key && old.surfaces == new.surfaces)
        && last
            .surfaces
            .iter()
            .zip(&next.surfaces)
            .all(|(old, new)| old.id == new.id)
}

/// Puts siblings in their new order by moving as few as can be: the latch draws again whole every
/// node moved in the tree, so that raising one window must move that one alone.
#[derive(Debug, Default)]
struct Restacking {
    /// Each sibling's place in the order before.
    places: Vec<usize>,
    /// The siblings in the order the scene has them, as the moves written so far leave them.
    current: Vec<NodeId>,
    by_place: Vec<usize>,
    /// Whether each sibling stays where it is: one of a longest run already in order.
    stays: Vec<bool>,
    /// For each length, the sibling that ends the run of that length ending lowest.
    ends: Vec<usize>,
    /// The sibling before each in its run.
    before: Vec<Option<usize>>,
}

impl Restacking {
    /// Writes the moves that put `wanted`, children of `parent` above `below` others, in order,
    /// back to front. `was` gives each its place among them before; those with none were created
    /// just now, on top, in order.
    fn restack(
        &mut self,
        batch: &mut Batch,
        parent: NodeId,
        below: usize,
        wanted: &[NodeId],
        was: &[Option<usize>],
    ) {
        self.places.clear();
        // Created ones stand past every other.
        self.places.extend(
            was.iter()
                .enumerate()
                .map(|(index, was)| was.unwrap_or(usize::MAX / 2 + index)),
        );
        if self.places.is_sorted() {
            return;
        }
        self.find_those_that_stay();
        self.by_place.clear();
        self.by_place.extend(0..wanted.len());
        let places = &self.places;
        self.by_place.sort_unstable_by_key(|&index| places[index]);
        self.current.clear();
        self.current
            .extend(self.by_place.iter().map(|&index| wanted[index]));
        // Each is put just after the one before it in the new order; those that stay are already
        // after it, those to be moved yet standing between.
        let mut at = 0;
        for (&node, &stays) in wanted.iter().zip(&self.stays) {
            let Some(from) = self.current.iter().position(|&other| other == node) else {
                continue;
            };
            if stays {
                at = from + 1;
                continue;
            }
            self.current.remove(from);
            if from < at {
                at -= 1;
            }
            self.current.insert(at, node);
            batch.move_node(node, Some(parent), ZOrder::At(below + at));
            at += 1;
        }
    }

    /// Marks a longest run of siblings whose places grow: a longest increasing subsequence.
    fn find_those_that_stay(&mut self) {
        let places = &self.places;
        self.ends.clear();
        self.before.clear();
        for (index, &place) in places.iter().enumerate() {
            let length = self.ends.partition_point(|&end| places[end] < place);
            self.before
                .push(length.checked_sub(1).map(|shorter| self.ends[shorter]));
            match self.ends.get_mut(length) {
                Some(end) => *end = index,
                None => self.ends.push(index),
            }
        }
        self.stays.clear();
        self.stays.resize(places.len(), false);
        let mut next = self.ends.last().copied();
        while let Some(index) = next {
            self.stays[index] = true;
            next = self.before[index];
        }
    }
}

#[cfg(test)]
#[path = "tree_tests.rs"]
mod tests;
