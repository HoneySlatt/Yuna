//! Applying a batch: every operation checked first against the scene as the batch would leave it,
//! then all applied, or none
//! ([ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).
//!
//! The check needs the tree as earlier operations of the batch leave it: a group created and its
//! children, a node moved then moved again, a node destroyed with everything below it. It keeps,
//! for each node the batch touches, what the batch changed of it (`Sim`), and reads the scene for
//! the rest. Applying then cannot fail; a bound reached makes the one node inert.
//!
//! What the check follows of a node, applying does to every node, inert ones included: its
//! creation, its destruction, its moves in the tree (re-parenting, restacking) and its content's
//! generation. The check's picture of the tree is so always the tree applying leaves. An inert
//! node's other operations are ignored.
//!
//! An id handed out past a bound names no slot, but a node may hang under it: the store records
//! what does, and destroying that id destroys it. Within the batch that destroys such an id, the
//! id is unknown after, as any destroyed node's is, so that nothing the check takes as hung under
//! it then is left over.

use rustc_hash::{FxHashMap, FxHashSet};
use yuna_types::Rect;

use crate::batch::{Axis, NewKind, Op, Placement, ZOrder};
use crate::nodes::{
    Changed, Children, Fill, Group, HistoryStep, Kind, Marks, Parent, ShownBuffer, SlotState,
    damage_box, new_node, new_surface,
};
use crate::snapshots::Snapshot;
use crate::{
    Batch, Bound, Effects, GROUP_DEPTH, Inert, NodeId, OPAQUE_RECTS, Owner, Refusal, Scene,
};

/// The kinds of node, as the check tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindTag {
    Group,
    Surface,
    Fill,
    Snapshot,
    Preview,
}

impl KindTag {
    fn of(kind: &Kind) -> KindTag {
        match kind {
            Kind::Group(_) => KindTag::Group,
            Kind::Surface(_) => KindTag::Surface,
            Kind::Fill(_) => KindTag::Fill,
            Kind::Snapshot(_) => KindTag::Snapshot,
            Kind::Preview(_) => KindTag::Preview,
        }
    }

    fn of_new(kind: NewKind) -> KindTag {
        match kind {
            NewKind::Group => KindTag::Group,
            NewKind::Surface => KindTag::Surface,
            NewKind::Fill => KindTag::Fill,
            NewKind::Snapshot(_) => KindTag::Snapshot,
            NewKind::Preview(_) => KindTag::Preview,
        }
    }
}

/// What the batch changed of one node, as far as the check has read it.
#[derive(Debug, Clone, Copy, Default)]
struct Sim {
    created: Option<KindTag>,
    destroyed: bool,
    /// Its parent as the batch left it: `Some(None)` made a root.
    parent: Option<Option<Parent>>,
    /// Its content's last generation in the batch.
    generation: Option<u64>,
}

/// What an id names, as the batch so far leaves it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Resolved {
    /// Handed out past a bound: accepted and ignored.
    Slotless,
    Unknown,
    Handed,
    Live(KindTag),
}

/// The capacity of the check's map that a batch always keeps for the next. Clearing a map costs its
/// capacity, not what it holds: a map grown by one large batch (a scene built in one) would cost
/// every later batch that much. So a map is dropped only when it is past this and more than
/// [`SIMS_SHRINK`] times what the last batch put in it: steady batches of any size reuse theirs,
/// allocating nothing, and one far larger batch costs the next ones nothing.
const SIMS_KEPT: usize = 256;

/// How many times what the last batch held the check's map may be before it is dropped.
const SIMS_SHRINK: usize = 4;

/// The check's scratch, kept by the scene so that its capacity is reused.
#[derive(Debug, Default)]
pub(crate) struct Checking {
    sims: FxHashMap<u32, Sim>,
    /// How many nodes the last batch put in `sims`.
    sims_used: usize,
    /// The ids past a bound the batch destroyed so far: unknown for the rest of it.
    destroyed_slotless: FxHashSet<NodeId>,
    /// How many ids past a bound the last batch destroyed.
    destroyed_slotless_used: usize,
    /// Whether the batch destroyed a node so far: until it does, no ancestor needs reading.
    destroyed_any: bool,
    /// A walk of a subtree when applying.
    stack: Vec<u32>,
}

impl Scene {
    /// Applies `batch`, whole or not at all. A batch with an invalid operation is refused: nothing
    /// of it applies, and the refusal names the first invalid operation. A bound reached is not
    /// a refusal: the one node over it is made inert, listed in `effects`, and the rest applies.
    /// The buffers whose last use the batch ended are listed in `effects`. A lock or an unlock the
    /// batch holds ([`Batch::set_locked`]) applies after its operations, and only if it applies;
    /// one that changes the lock's state draws every view's next list whole.
    pub fn apply(&mut self, batch: &Batch, effects: &mut Effects) -> Result<(), Refusal> {
        effects.clear();
        self.check(batch)?;
        if batch.is_empty() {
            return Ok(());
        }
        for op in &batch.ops {
            self.apply_op(op, batch, effects);
        }
        if let Some(locked) = batch.locked
            && locked != self.locked
        {
            self.locked = locked;
            // The first list after a lock or an unlock is drawn whole, so that a buffer drawn
            // while locked never holds pixels drawn unlocked, nor the reverse (ADR-0133).
            for view in self.views.iter_mut().filter_map(|slot| slot.view.as_mut()) {
                view.lists_since_whole = 0;
            }
        }
        self.buffers.flush(effects);
        // Every view's next latch walks, a change of the lock included.
        self.revision += 1;
        Ok(())
    }

    // ----- The check -----

    fn check(&mut self, batch: &Batch) -> Result<(), Refusal> {
        let checking = &mut self.checking;
        let capacity = checking.sims.capacity();
        if capacity > SIMS_KEPT && capacity > SIMS_SHRINK * checking.sims_used.max(1) {
            checking.sims = FxHashMap::default();
        } else {
            checking.sims.clear();
        }
        let capacity = checking.destroyed_slotless.capacity();
        if capacity > SIMS_KEPT && capacity > SIMS_SHRINK * checking.destroyed_slotless_used.max(1)
        {
            checking.destroyed_slotless = FxHashSet::default();
        } else {
            checking.destroyed_slotless.clear();
        }
        checking.destroyed_any = false;
        let checked = batch
            .ops
            .iter()
            .enumerate()
            .try_for_each(|(index, op)| self.check_op(index, op, batch));
        self.checking.sims_used = self.checking.sims.len();
        self.checking.destroyed_slotless_used = self.checking.destroyed_slotless.len();
        checked
    }

    fn check_op(&mut self, index: usize, op: &Op, batch: &Batch) -> Result<(), Refusal> {
        let node = op.node();
        let invalid = Refusal::InvalidValue { index, node };
        match *op {
            Op::Create {
                parent, kind: new, ..
            } => {
                match self.resolve(node) {
                    Resolved::Slotless => {}
                    Resolved::Handed => {}
                    Resolved::Live(_) => return Err(Refusal::AlreadyCreated { index, node }),
                    Resolved::Unknown => return Err(Refusal::UnknownNode { index, node }),
                }
                let parent_ref = self.check_group(index, node, parent)?;
                if let NewKind::Snapshot(window) | NewKind::Preview(window) = new {
                    self.check_group(index, node, Some(window))?;
                }
                if node.slotless_bound().is_none() {
                    let sim = self.checking.sims.entry(node.slot).or_default();
                    sim.created = Some(KindTag::of_new(new));
                    sim.parent = Some(parent_ref);
                }
            }
            Op::Destroy { .. } => match self.resolve(node) {
                Resolved::Slotless => {
                    self.checking.destroyed_slotless.insert(node);
                    self.checking.destroyed_any = true;
                }
                Resolved::Unknown => return Err(Refusal::UnknownNode { index, node }),
                Resolved::Handed | Resolved::Live(_) => {
                    self.checking.sims.entry(node.slot).or_default().destroyed = true;
                    self.checking.destroyed_any = true;
                }
            },
            Op::Move { parent, .. } => {
                match self.resolve(node) {
                    Resolved::Slotless | Resolved::Live(_) => {}
                    Resolved::Handed => return Err(Refusal::NotCreated { index, node }),
                    Resolved::Unknown => return Err(Refusal::UnknownNode { index, node }),
                }
                let parent_ref = self.check_group(index, node, parent)?;
                if node.slotless_bound().is_none() {
                    if let Some(Parent::Slot(parent)) = parent_ref
                        && self.is_at_or_below(parent, node.slot)
                    {
                        return Err(Refusal::Cycle { index, node });
                    }
                    self.checking.sims.entry(node.slot).or_default().parent = Some(parent_ref);
                }
            }
            Op::Position { position, .. } => {
                self.check_kind(index, node, &[])?;
                if !(position.x.is_finite() && position.y.is_finite()) {
                    return Err(invalid);
                }
            }
            Op::Size { size, .. } => {
                self.check_kind(index, node, &[])?;
                if !(is_length(size.w) && is_length(size.h)) {
                    return Err(invalid);
                }
            }
            Op::Opacity { opacity, .. } => {
                self.check_kind(index, node, &[])?;
                if !(0.0..=1.0).contains(&opacity) {
                    return Err(invalid);
                }
            }
            Op::Clip { clip, .. } => {
                self.check_kind(index, node, &[])?;
                if clip.is_some_and(|clip| !is_rect(&clip)) {
                    return Err(invalid);
                }
            }
            Op::Radius { radius, .. } => {
                let kinds = [KindTag::Surface, KindTag::Fill, KindTag::Group];
                self.check_kind(index, node, &kinds)?;
                if !is_length(radius) {
                    return Err(invalid);
                }
            }
            Op::Opaque { ref rects, .. } => {
                self.check_kind(index, node, &[KindTag::Surface, KindTag::Fill])?;
                let rects = batch.opaque.get(rects.clone()).unwrap_or(&[]);
                if !rects.iter().all(is_rect) {
                    return Err(invalid);
                }
            }
            Op::Description { .. } => {
                self.check_kind(index, node, &[KindTag::Surface, KindTag::Fill])?;
            }
            Op::Colour { colour, .. } => {
                self.check_kind(index, node, &[KindTag::Fill])?;
                let channels = [colour.red, colour.green, colour.blue];
                if !(channels.iter().all(|channel| channel.is_finite())
                    && (0.0..=1.0).contains(&colour.alpha))
                {
                    return Err(invalid);
                }
            }
            Op::Axis { .. } | Op::SnapsCorner { .. } => {
                self.check_kind(index, node, &[KindTag::Group])?;
            }
            Op::Source { source, .. } => {
                self.check_kind(index, node, &[KindTag::Surface])?;
                if let Some(source) = source {
                    let finite = [source.x, source.y, source.w, source.h]
                        .iter()
                        .all(|value| value.is_finite());
                    if !(finite
                        && source.x >= 0.0
                        && source.y >= 0.0
                        && source.w > 0.0
                        && source.h > 0.0)
                    {
                        return Err(invalid);
                    }
                }
            }
            Op::Transform { .. } | Op::Placement { .. } => {
                self.check_kind(index, node, &[KindTag::Surface])?;
            }
            Op::Buffer {
                buffer, generation, ..
            } => {
                self.check_kind(index, node, &[KindTag::Surface])?;
                if buffer.is_some_and(|buffer| {
                    buffer.size.width == 0 || buffer.size.height == 0 || buffer.bytes == 0
                }) {
                    return Err(invalid);
                }
                self.check_generation(index, node, generation)?;
            }
            Op::Damage { generation, .. } => {
                self.check_kind(index, node, &[KindTag::Surface])?;
                self.check_generation(index, node, generation)?;
            }
            Op::NeverCaptured { .. } | Op::Cursor { .. } => {
                self.check_kind(index, node, &[])?;
            }
            Op::ShownLocked { .. } => {
                self.check_kind(index, node, &[])?;
                if !self.is_yunas(node) {
                    return Err(Refusal::NotYuna { index, node });
                }
            }
        }
        Ok(())
    }

    /// Whether `node`, created or created earlier in the batch, is one of Yuna's own. An id past
    /// a bound names no slot, but says which bound it was past: Yuna's, or a client's.
    fn is_yunas(&self, node: NodeId) -> bool {
        if let Some(bound) = node.slotless_bound() {
            return bound == Bound::YunaNodes;
        }
        match self.nodes.slot(node).map(|slot| &slot.state) {
            Some(SlotState::Handed(owner)) => *owner == Owner::Yuna,
            Some(SlotState::Created(created)) => created.owner == Owner::Yuna,
            _ => false,
        }
    }

    /// What `id` names, as the batch so far leaves it.
    fn resolve(&self, id: NodeId) -> Resolved {
        if id.slotless_bound().is_some() {
            if self.checking.destroyed_slotless.contains(&id) {
                return Resolved::Unknown;
            }
            return Resolved::Slotless;
        }
        let Some(slot) = self.nodes.slot(id) else {
            return Resolved::Unknown;
        };
        let sim = self.checking.sims.get(&id.slot);
        if sim.is_some_and(|sim| sim.destroyed) {
            return Resolved::Unknown;
        }
        let resolved = match &slot.state {
            SlotState::Handed(_) => match sim.and_then(|sim| sim.created) {
                Some(kind) => Resolved::Live(kind),
                None => Resolved::Handed,
            },
            SlotState::Created(node) => Resolved::Live(KindTag::of(&node.kind)),
            SlotState::Free | SlotState::Retired => Resolved::Unknown,
        };
        if self.checking.destroyed_any && self.has_destroyed_ancestor(id.slot) {
            return Resolved::Unknown;
        }
        resolved
    }

    /// The parent of `slot` as the batch so far leaves it.
    fn sim_parent(&self, slot: u32) -> Option<Parent> {
        match self.checking.sims.get(&slot).and_then(|sim| sim.parent) {
            Some(parent) => parent,
            None => self.nodes.at(slot).and_then(|node| node.parent),
        }
    }

    /// Whether a node above `slot` was destroyed in the batch so far: a node, or an id past a
    /// bound it hangs under.
    fn has_destroyed_ancestor(&self, slot: u32) -> bool {
        let mut current = self.sim_parent(slot);
        // The tree has no cycle; the count only guards the walk against a broken invariant.
        for _ in 0..=self.nodes.slots.len() {
            let above = match current {
                None => return false,
                Some(Parent::Slotless(id)) => {
                    return self.checking.destroyed_slotless.contains(&id);
                }
                Some(Parent::Slot(above)) => above,
            };
            if self
                .checking
                .sims
                .get(&above)
                .is_some_and(|sim| sim.destroyed)
            {
                return true;
            }
            current = self.sim_parent(above);
        }
        false
    }

    /// Whether `slot` is `top` or lies below it, as the batch so far leaves the tree. An id past
    /// a bound holds no slot, and hangs from nothing: a walk that meets one ends there.
    fn is_at_or_below(&self, slot: u32, top: u32) -> bool {
        let mut current = Some(slot);
        for _ in 0..=self.nodes.slots.len() {
            let Some(at) = current else {
                return false;
            };
            if at == top {
                return true;
            }
            current = match self.sim_parent(at) {
                Some(Parent::Slot(above)) => Some(above),
                Some(Parent::Slotless(_)) | None => None,
            };
        }
        true
    }

    /// Checks the group an operation on `node` names, its parent or the window it draws: a group,
    /// created, or an id past a bound. Returns what a node put under it hangs from: none for a
    /// root.
    fn check_group(
        &self,
        index: usize,
        node: NodeId,
        named: Option<NodeId>,
    ) -> Result<Option<Parent>, Refusal> {
        let Some(named) = named else {
            return Ok(None);
        };
        match self.resolve(named) {
            Resolved::Slotless => Ok(Some(Parent::Slotless(named))),
            Resolved::Live(KindTag::Group) => Ok(Some(Parent::Slot(named.slot))),
            Resolved::Live(_) => Err(Refusal::NotAGroup { index, node, named }),
            Resolved::Handed => Err(Refusal::NotCreated { index, node: named }),
            Resolved::Unknown => Err(Refusal::UnknownNode { index, node: named }),
        }
    }

    /// Checks that `node` is created and of one of `kinds` (any, if empty).
    fn check_kind(&self, index: usize, node: NodeId, kinds: &[KindTag]) -> Result<(), Refusal> {
        match self.resolve(node) {
            Resolved::Slotless => Ok(()),
            Resolved::Live(kind) if kinds.is_empty() || kinds.contains(&kind) => Ok(()),
            Resolved::Live(_) => Err(Refusal::WrongKind { index, node }),
            Resolved::Handed => Err(Refusal::NotCreated { index, node }),
            Resolved::Unknown => Err(Refusal::UnknownNode { index, node }),
        }
    }

    /// Checks that `generation` is past the surface's last, and records it as its last.
    fn check_generation(
        &mut self,
        index: usize,
        node: NodeId,
        generation: u64,
    ) -> Result<(), Refusal> {
        if node.slotless_bound().is_some() {
            return Ok(());
        }
        let current = self
            .checking
            .sims
            .get(&node.slot)
            .and_then(|sim| sim.generation)
            .or_else(|| match &self.nodes.node(node)?.kind {
                Kind::Surface(surface) => Some(surface.generation),
                _ => None,
            })
            .unwrap_or(0);
        if generation <= current {
            return Err(Refusal::StaleGeneration { index, node });
        }
        self.checking.sims.entry(node.slot).or_default().generation = Some(generation);
        Ok(())
    }

    // ----- Applying -----

    fn next_stamp(&mut self) -> u64 {
        self.stamps += 1;
        self.stamps
    }

    fn apply_op(&mut self, op: &Op, batch: &Batch, effects: &mut Effects) {
        let node = op.node();
        if let Some(bound) = node.slotless_bound() {
            match op {
                Op::Create { .. } => effects.inert.push(Inert { node, bound }),
                Op::Destroy { .. } => self.destroy_slotless(node),
                Op::Buffer {
                    buffer: Some(buffer),
                    ..
                } => self.buffers.release_unused(buffer.id),
                _ => {}
            }
            return;
        }
        let slot = node.slot;
        // What shapes the tree applies to every node, inert or not: the check took it so.
        match *op {
            Op::Create {
                parent, z, kind, ..
            } => {
                self.create(node, parent, z, kind, effects);
                return;
            }
            Op::Destroy { .. } => {
                self.destroy(slot);
                return;
            }
            Op::Move { parent, z, .. } => {
                if self.nodes.node(node).is_some() {
                    self.move_node(slot, parent, z, effects);
                }
                return;
            }
            _ => {}
        }
        let Some(target) = self.nodes.node(node) else {
            return;
        };
        if target.inert {
            self.apply_to_inert(slot, op);
            return;
        }
        match *op {
            Op::Create { .. } | Op::Destroy { .. } | Op::Move { .. } => {}
            Op::Position { position, .. } => self.set_position(slot, position),
            Op::Size { size, .. } => self.set_size(slot, size),
            Op::Opacity { opacity, .. } => self.with_node(slot, |node| node.opacity = opacity),
            Op::Clip { clip, .. } => self.with_node(slot, |node| node.clip = clip),
            Op::Radius { radius, .. } => self.with_node(slot, |node| {
                if let Some(group) = node.kind.group_mut() {
                    group.radius = radius;
                } else if let Some(drawing) = node.kind.drawing_mut() {
                    drawing.radius = radius;
                }
            }),
            Op::Opaque { ref rects, .. } => {
                let rects = batch.opaque.get(rects.clone()).unwrap_or(&[]);
                self.set_opaque(slot, rects);
            }
            Op::Description { description, .. } => {
                let description = description.and_then(|index| batch.descriptions.get(index));
                self.set_description(slot, description, effects);
            }
            Op::Colour { colour, .. } => self.with_node(slot, |node| {
                if let Kind::Fill(fill) = &mut node.kind {
                    fill.colour = colour;
                }
            }),
            Op::Axis { axis, .. } => self.set_axis(slot, axis),
            Op::SnapsCorner { snaps, .. } => {
                self.with_node(slot, |node| node.snaps_corner = snaps);
            }
            Op::Source { source, .. } => self.with_node(slot, |node| {
                if let Kind::Surface(surface) = &mut node.kind {
                    surface.source = source;
                }
            }),
            Op::Transform { transform, .. } => self.with_node(slot, |node| {
                if let Kind::Surface(surface) = &mut node.kind {
                    surface.transform = transform;
                }
            }),
            Op::Placement { placement, .. } => self.set_placement(slot, placement),
            Op::Buffer {
                buffer,
                generation,
                ref damage,
                ..
            } => {
                let damage = batch.damage.get(damage.clone()).unwrap_or(&[]);
                self.set_buffer(slot, buffer, generation, damage);
            }
            Op::Damage {
                generation,
                ref damage,
                ..
            } => {
                let damage = batch.damage.get(damage.clone()).unwrap_or(&[]);
                self.damage_surface(slot, generation, damage);
            }
            Op::NeverCaptured { never, .. } => self.set_mark(slot, Marks::NEVER_CAPTURED, never),
            Op::Cursor { cursor, .. } => self.set_mark(slot, Marks::CURSOR, cursor),
            Op::ShownLocked { shown, .. } => self.set_mark(slot, Marks::SHOWN_LOCKED, shown),
        }
    }

    fn set_mark(&mut self, slot: u32, mark: Marks, on: bool) {
        self.with_node(slot, |node| node.marks = node.marks.with(mark, on));
    }

    /// What an operation on the inert node at `slot` still does, its moves apart: a buffer it is
    /// given is released, since the scene never takes it; its content's generation is kept, so
    /// that the next one is checked against it as for any surface. The rest is ignored.
    fn apply_to_inert(&mut self, slot: u32, op: &Op) {
        let generation = match *op {
            Op::Buffer {
                buffer, generation, ..
            } => {
                if let Some(buffer) = buffer {
                    self.buffers.release_unused(buffer.id);
                }
                generation
            }
            Op::Damage { generation, .. } => generation,
            _ => return,
        };
        if let Some(Kind::Surface(surface)) = self.nodes.at_mut(slot).map(|node| &mut node.kind) {
            surface.generation = generation;
        }
    }

    fn with_node(&mut self, slot: u32, change: impl FnOnce(&mut crate::nodes::Node)) {
        if let Some(node) = self.nodes.at_mut(slot) {
            change(node);
        }
    }

    fn create(
        &mut self,
        id: NodeId,
        parent: Option<NodeId>,
        z: ZOrder,
        kind: NewKind,
        effects: &mut Effects,
    ) {
        let Some(owner) = self.nodes.slot(id).and_then(|slot| match &slot.state {
            SlotState::Handed(owner) => Some(*owner),
            _ => None,
        }) else {
            return;
        };
        let parent = parent.map(parent_of);
        let depth = self.depth_under(parent);
        let new = match kind {
            NewKind::Group => Kind::Group(Group::default()),
            NewKind::Surface => Kind::Surface(new_surface()),
            NewKind::Fill => Kind::Fill(Fill::default()),
            NewKind::Snapshot(_) => Kind::Snapshot(None),
            NewKind::Preview(window) => Kind::Preview(window),
        };
        let stamp = self.next_stamp();
        let mut node = new_node(owner, parent, depth, stamp, new);
        node.snaps_corner = matches!(kind, NewKind::Preview(_));
        if depth as usize > GROUP_DEPTH {
            node.inert = true;
            effects.inert.push(Inert {
                node: id,
                bound: Bound::GroupDepth,
            });
        }
        let inert = node.inert;
        self.nodes.create(id, node);
        self.hang_under(parent, id.slot, z);
        if let NewKind::Snapshot(window) = kind
            && !inert
            && let Err(bound) = self.freeze(id.slot, owner, window)
        {
            self.make_inert(id.slot, bound, effects);
        }
    }

    /// Freezes the group `window` into the snapshot at `slot`, of `owner`, with a use of each
    /// buffer and description its nodes hold; or the bound it would pass, having taken nothing.
    fn freeze(&mut self, slot: u32, owner: Owner, window: NodeId) -> Result<(), Bound> {
        let room = self.snapshots.room(owner)?;
        let snapshot = Snapshot::of(&self.nodes, window, room).ok_or(Bound::SnapshotNodes)?;
        self.snapshots
            .add(owner, &snapshot, |buffer| self.buffers.bytes(buffer))?;
        for frozen in &snapshot.nodes {
            if let Some(buffer) = frozen.node.kind.buffer_slot() {
                self.buffers.use_slot(buffer);
            }
            if let Some(index) = frozen
                .node
                .kind
                .drawing()
                .and_then(|drawing| drawing.description)
            {
                self.descriptions.use_index(index);
            }
        }
        let snaps = snapshot
            .nodes
            .first()
            .is_some_and(|window| window.node.snaps_corner);
        self.with_node(slot, |node| {
            node.snaps_corner = snaps;
            node.kind = Kind::Snapshot(Some(Box::new(snapshot)));
        });
        Ok(())
    }

    /// Ends `snapshot`, of `owner`: its count against the bounds, and its uses of the buffers and
    /// descriptions its nodes hold.
    fn end_snapshot(&mut self, owner: Owner, snapshot: &Snapshot) {
        self.snapshots.remove(owner, snapshot);
        for frozen in &snapshot.nodes {
            self.end_uses_of(
                frozen.node.kind.buffer_slot(),
                frozen
                    .node
                    .kind
                    .drawing()
                    .and_then(|drawing| drawing.description),
            );
        }
    }

    /// The depth of a node hung from `parent`.
    fn depth_under(&self, parent: Option<Parent>) -> u32 {
        match parent {
            None => 0,
            // An id past a bound is taken as a root.
            Some(Parent::Slotless(_)) => 1,
            Some(Parent::Slot(parent)) => self
                .nodes
                .at(parent)
                .map_or(0, |parent| parent.depth.saturating_add(1)),
        }
    }

    /// Puts the node at `slot` among `parent`'s children, or in the record of what hangs under an
    /// id past a bound.
    fn hang_under(&mut self, parent: Option<Parent>, slot: u32, z: ZOrder) {
        match parent {
            None => {}
            Some(Parent::Slot(parent)) => self.insert_child(parent, slot, z),
            Some(Parent::Slotless(parent)) => self.nodes.hang(parent, slot),
        }
    }

    /// Takes the node at `slot` from what it hangs under.
    fn take_from_parent(&mut self, slot: u32) {
        match self.nodes.at(slot).and_then(|node| node.parent) {
            None => {}
            Some(Parent::Slot(parent)) => self.remove_child(parent, slot),
            Some(Parent::Slotless(parent)) => self.nodes.unhang(parent, slot),
        }
    }

    /// Destroys what hangs under `id`, an id past a bound: the id itself holds nothing.
    fn destroy_slotless(&mut self, id: NodeId) {
        for slot in self.nodes.take_hung(id) {
            self.destroy(slot);
        }
    }

    /// Destroys the node at `slot` and everything below it, or gives back an id not created.
    fn destroy(&mut self, slot: u32) {
        self.take_from_parent(slot);
        let mut stack = std::mem::take(&mut self.checking.stack);
        stack.clear();
        stack.push(slot);
        while let Some(at) = stack.pop() {
            if let Some(node) = self.nodes.at(at) {
                if let Some(group) = node.kind.group() {
                    stack.extend(group.children.iter().copied());
                }
                self.drop_resources(at);
            }
            self.nodes.free(at);
        }
        self.checking.stack = stack;
    }

    /// Ends what the node at `slot` holds of the scene's tables: its buffer's use and its
    /// description's, or what it froze.
    fn drop_resources(&mut self, slot: u32) {
        let Some(node) = self.nodes.at_mut(slot) else {
            return;
        };
        if let Kind::Snapshot(held) = &mut node.kind {
            let owner = node.owner;
            if let Some(snapshot) = held.take() {
                self.end_snapshot(owner, &snapshot);
            }
            return;
        }
        let description = node
            .kind
            .drawing_mut()
            .and_then(|drawing| drawing.description.take());
        let buffer = match &mut node.kind {
            Kind::Surface(surface) => surface.buffer.take(),
            _ => None,
        };
        self.end_uses_of(buffer.map(|buffer| buffer.slot), description);
    }

    /// Ends one use of the buffer in slot `buffer` and one of the description at `description`.
    fn end_uses_of(&mut self, buffer: Option<u32>, description: Option<u16>) {
        if let Some(index) = description {
            self.descriptions.release(index);
        }
        if let Some(slot) = buffer
            && let Some(id) = self.buffers.id(slot)
        {
            self.buffers.end_use(slot, id);
        }
    }

    /// Makes the node at `slot` inert past `bound`: never drawn, its buffer and description, or
    /// what it froze, given up at once.
    fn make_inert(&mut self, slot: u32, bound: Bound, effects: &mut Effects) {
        self.drop_resources(slot);
        if let Some(node) = self.nodes.at_mut(slot) {
            node.inert = true;
        }
        effects.inert.push(Inert {
            node: self.nodes.id_at(slot),
            bound,
        });
    }

    fn move_node(&mut self, slot: u32, parent: Option<NodeId>, z: ZOrder, effects: &mut Effects) {
        self.take_from_parent(slot);
        let parent = parent.map(parent_of);
        let depth = self.depth_under(parent);
        let stamp = self.next_stamp();
        if let Some(node) = self.nodes.at_mut(slot) {
            node.parent = parent;
            node.stamp = stamp;
        }
        let deepest = self.set_depths(slot, depth);
        self.hang_under(parent, slot, z);
        // A node already inert stays so, reported once.
        let inert = self.nodes.at(slot).is_some_and(|node| node.inert);
        if deepest as usize > GROUP_DEPTH && !inert {
            self.make_inert(slot, Bound::GroupDepth, effects);
        }
    }

    /// Gives the node at `slot` depth `depth` and its descendants theirs; returns the deepest.
    fn set_depths(&mut self, slot: u32, depth: u32) -> u32 {
        let mut stack = std::mem::take(&mut self.checking.stack);
        stack.clear();
        let mut deepest = depth;
        if let Some(node) = self.nodes.at_mut(slot) {
            node.depth = depth;
            stack.push(slot);
        }
        while let Some(at) = stack.pop() {
            let Some(node) = self.nodes.at(at) else {
                continue;
            };
            let child_depth = node.depth.saturating_add(1);
            let Some(group) = node.kind.group() else {
                continue;
            };
            // The children go on the stack, then each takes its depth; one not created is
            // skipped when popped.
            let from = stack.len();
            stack.extend(group.children.iter().copied());
            for &child in stack.get(from..).unwrap_or(&[]) {
                if let Some(node) = self.nodes.at_mut(child) {
                    node.depth = child_depth;
                    deepest = deepest.max(child_depth);
                }
            }
        }
        self.checking.stack = stack;
        deepest
    }

    /// Puts `child` among `parent`'s children: at `z`, or, in an ordered group, by its position.
    fn insert_child(&mut self, parent: u32, child: u32, z: ZOrder) {
        let Some((mut children, axis)) = self.take_children(parent) else {
            return;
        };
        match axis {
            Some(axis) => {
                let lead = self.nodes.at(child).map_or(0.0, |node| node.lead(axis));
                let at = children.partition_point(|&sibling| self.lead_of(sibling, axis) <= lead);
                children.insert(at, child);
            }
            None => match z {
                ZOrder::Top => children.push(child),
                ZOrder::At(at) => children.insert(at.min(children.len()), child),
            },
        }
        self.put_children(parent, children);
        if let Some(axis) = axis {
            let length = self.nodes.at(child).map_or(0.0, |node| node.length(axis));
            if let Some(group) = self
                .nodes
                .at_mut(parent)
                .and_then(|node| node.kind.group_mut())
            {
                group.count_length(length);
            }
        }
        if self.is_marked_root(child) {
            self.set_root(parent, Some(child));
        }
    }

    /// Takes `child` out of `parent`'s children. In an ordered group, it is found by binary
    /// search on its position, which has not changed since it was put in order.
    fn remove_child(&mut self, parent: u32, child: u32) {
        let Some((mut children, axis)) = self.take_children(parent) else {
            return;
        };
        match axis {
            Some(axis) => {
                let lead = self.lead_of(child, axis);
                if let Some(index) = self.ordered_index(&children, child, lead, axis) {
                    children.remove(index);
                }
            }
            None => {
                if let Some(index) = children.position(child) {
                    children.remove(index);
                }
            }
        }
        self.put_children(parent, children);
        if let Some(axis) = axis {
            let length = self.nodes.at(child).map_or(0.0, |node| node.length(axis));
            let stale = self
                .nodes
                .at_mut(parent)
                .and_then(|node| node.kind.group_mut())
                .is_some_and(|group| group.uncount_length(length));
            if stale {
                self.recompute_longest(parent);
            }
        }
        if self.root_of(parent) == Some(child) {
            let next = self.backmost_root(parent);
            self.set_root(parent, next);
        }
    }

    /// The index of `child` among the `children` of a group ordered along `axis`, `lead` its
    /// place along it: the run of children at that place, found by binary search, holds it.
    fn ordered_index(
        &self,
        children: &Children,
        child: u32,
        lead: f64,
        axis: Axis,
    ) -> Option<usize> {
        let start = children.partition_point(|&sibling| self.lead_of(sibling, axis) < lead);
        children
            .range(start, children.len())
            .position(|&sibling| sibling == child)
            .map(|offset| start + offset)
            // The order is an invariant; were it broken, the child is still found.
            .or_else(|| children.position(child))
    }

    /// Takes a group's children out of it, so that its siblings can be read while they are
    /// reordered; `put_children` puts them back.
    fn take_children(&mut self, parent: u32) -> Option<(Children, Option<Axis>)> {
        let group = self.nodes.at_mut(parent)?.kind.group_mut()?;
        Some((std::mem::take(&mut group.children), group.axis))
    }

    fn put_children(&mut self, parent: u32, children: Children) {
        if let Some(group) = self
            .nodes
            .at_mut(parent)
            .and_then(|node| node.kind.group_mut())
        {
            group.children = children;
        }
    }

    fn lead_of(&self, slot: u32, axis: Axis) -> f64 {
        self.nodes.at(slot).map_or(f64::MAX, |node| node.lead(axis))
    }

    /// Finds again the longest child of the ordered group at `parent`, and how many children
    /// are that long.
    fn recompute_longest(&mut self, parent: u32) {
        let Some(group) = self.nodes.at(parent).and_then(|node| node.kind.group()) else {
            return;
        };
        let Some(axis) = group.axis else {
            return;
        };
        let mut longest = 0.0;
        let mut at_longest = 0;
        for child in group
            .children
            .iter()
            .filter_map(|&child| self.nodes.at(child))
        {
            let length = child.length(axis);
            if length > longest {
                (longest, at_longest) = (length, 1);
            } else if length == longest {
                at_longest += 1;
            }
        }
        if let Some(group) = self
            .nodes
            .at_mut(parent)
            .and_then(|node| node.kind.group_mut())
        {
            group.longest = longest;
            group.at_longest = at_longest;
        }
    }

    fn set_position(&mut self, slot: u32, position: yuna_types::Point) {
        let Some(node) = self.nodes.at_mut(slot) else {
            return;
        };
        let old = node.position;
        let parent = node.parent_slot();
        let axis = parent
            .and_then(|parent| self.nodes.at(parent))
            .and_then(|node| node.kind.group())
            .and_then(|group| group.axis);
        let lead_moves = axis.map(|axis| match axis {
            Axis::Horizontal => (old.x, position.x),
            Axis::Vertical => (old.y, position.y),
        });
        let (Some(parent), Some(axis), Some((old_lead, lead))) = (parent, axis, lead_moves) else {
            self.with_node(slot, |node| node.position = position);
            return;
        };
        let taken = (lead != old_lead)
            .then(|| self.take_children(parent))
            .flatten();
        let Some((mut children, _)) = taken else {
            self.with_node(slot, |node| node.position = position);
            return;
        };
        // Found at its old place, where the order holds it, then put in order at its new one.
        let from = self.ordered_index(&children, slot, old_lead, axis);
        if let Some(from) = from {
            children.remove(from);
        }
        self.with_node(slot, |node| node.position = position);
        if let Some(from) = from {
            let to = children.partition_point(|&sibling| self.lead_of(sibling, axis) <= lead);
            children.insert(to, slot);
            if to != from {
                // It passed a neighbour: their order, and so what shows where they overlap,
                // changed.
                let stamp = self.next_stamp();
                self.with_node(slot, |node| node.stamp = stamp);
            }
        }
        self.put_children(parent, children);
    }

    fn set_size(&mut self, slot: u32, size: yuna_types::Size) {
        let Some(node) = self.nodes.at_mut(slot) else {
            return;
        };
        let old = node.size;
        node.size = size;
        if size != old
            && let Some(drawing) = node.kind.drawing_mut()
            && !drawing.opaque.is_empty()
        {
            // The region stays, and covers another part of the box.
            drawing.opaque_revision = drawing.opaque_revision.wrapping_add(1);
        }
        let Some(parent) = node.parent_slot() else {
            return;
        };
        let Some(group) = self
            .nodes
            .at_mut(parent)
            .and_then(|node| node.kind.group_mut())
        else {
            return;
        };
        let Some(axis) = group.axis else {
            return;
        };
        let (old_length, length) = match axis {
            Axis::Horizontal => (old.w, size.w),
            Axis::Vertical => (old.h, size.h),
        };
        if length == old_length {
            return;
        }
        let stale = group.uncount_length(old_length);
        group.count_length(length);
        if stale && group.at_longest == 0 {
            self.recompute_longest(parent);
        }
    }

    fn set_axis(&mut self, slot: u32, axis: Option<Axis>) {
        let Some((mut children, old)) = self.take_children(slot) else {
            return;
        };
        if let Some(axis) = axis {
            children.sort_by(|&a, &b| self.lead_of(a, axis).total_cmp(&self.lead_of(b, axis)));
        }
        if axis != old {
            // The children's order may have changed: everything inside is drawn again. The
            // children take the stamp, not the group, so that a view rooted at the group, which
            // ignores its root's own stamp, sees the new order too.
            let stamp = self.next_stamp();
            for &child in children.iter() {
                self.with_node(child, |node| node.stamp = stamp);
            }
        }
        self.put_children(slot, children);
        if let Some(group) = self
            .nodes
            .at_mut(slot)
            .and_then(|node| node.kind.group_mut())
        {
            group.axis = axis;
        }
        self.recompute_longest(slot);
    }

    /// Sets a surface's placement, and keeps its group's root: the surface, if marked so, or else
    /// another child marked so, if it was the root.
    fn set_placement(&mut self, slot: u32, placement: Placement) {
        self.with_node(slot, |node| {
            if let Kind::Surface(surface) = &mut node.kind {
                surface.placement = placement;
            }
        });
        let Some(parent) = self.nodes.at(slot).and_then(|node| node.parent_slot()) else {
            return;
        };
        if placement == Placement::Root {
            self.set_root(parent, Some(slot));
        } else if self.root_of(parent) == Some(slot) {
            let next = self.backmost_root(parent);
            self.set_root(parent, next);
        }
    }

    /// Whether the node at `slot` is a surface marked as a window's root.
    fn is_marked_root(&self, slot: u32) -> bool {
        matches!(
            self.nodes.at(slot).map(|node| &node.kind),
            Some(Kind::Surface(surface)) if surface.placement == Placement::Root
        )
    }

    /// The root of the group at `group`.
    fn root_of(&self, group: u32) -> Option<u32> {
        self.nodes
            .at(group)
            .and_then(|node| node.kind.group())
            .and_then(|group| group.root)
    }

    fn set_root(&mut self, group: u32, root: Option<u32>) {
        if let Some(group) = self
            .nodes
            .at_mut(group)
            .and_then(|node| node.kind.group_mut())
        {
            group.root = root;
        }
    }

    /// The backmost of the group's children marked as a window's root, if any: read only when its
    /// root leaves or stops being one.
    fn backmost_root(&self, group: u32) -> Option<u32> {
        self.nodes
            .at(group)
            .and_then(|node| node.kind.group())?
            .children
            .iter()
            .copied()
            .find(|&child| self.is_marked_root(child))
    }

    fn set_opaque(&mut self, slot: u32, rects: &[Rect]) {
        let Some(drawing) = self
            .nodes
            .at_mut(slot)
            .and_then(|node| node.kind.drawing_mut())
        else {
            return;
        };
        // Behind the old ones, to compare them without storage of its own.
        let old = drawing.opaque.len();
        drawing.opaque.extend(
            rects
                .iter()
                .filter(|rect| rect.w > 0.0 && rect.h > 0.0)
                .copied(),
        );
        let (_, new) = drawing.opaque.split_at_mut(old);
        if new.len() > OPAQUE_RECTS {
            // The smallest go: less is hidden, never more. Stable, so that equal ones keep their
            // order.
            new.sort_by(|a, b| (b.w * b.h).total_cmp(&(a.w * a.h)));
            drawing.opaque.truncate(old + OPAQUE_RECTS);
        }
        let (before, after) = drawing.opaque.split_at(old);
        if before != after {
            drawing.opaque_revision = drawing.opaque_revision.wrapping_add(1);
        }
        drawing.opaque.drain(..old);
    }

    fn set_description(
        &mut self,
        slot: u32,
        description: Option<&yuna_colour::description::Description>,
        effects: &mut Effects,
    ) {
        let old = self
            .nodes
            .at_mut(slot)
            .and_then(|node| node.kind.drawing_mut())
            .and_then(|drawing| drawing.description.take());
        // The old one goes first, so that a node that changes the table's only description for a
        // new one fits in a full table.
        if let Some(index) = old {
            self.descriptions.release(index);
        }
        let Some(description) = description else {
            return;
        };
        match self.descriptions.intern(description) {
            Some(index) => {
                if let Some(drawing) = self
                    .nodes
                    .at_mut(slot)
                    .and_then(|node| node.kind.drawing_mut())
                {
                    drawing.description = Some(index);
                }
            }
            None => self.make_inert(slot, Bound::Descriptions, effects),
        }
    }

    fn set_buffer(
        &mut self,
        slot: u32,
        buffer: Option<crate::batch::NewBuffer>,
        generation: u64,
        damage: &[yuna_types::BufferRect],
    ) {
        if !matches!(
            self.nodes.at(slot).map(|node| &node.kind),
            Some(Kind::Surface(_))
        ) {
            return;
        }
        let taken = buffer.map(|buffer| ShownBuffer {
            slot: self.buffers.take(buffer.id, buffer.bytes),
            size: buffer.size,
        });
        let Some(Kind::Surface(surface)) = self.nodes.at_mut(slot).map(|node| &mut node.kind)
        else {
            return;
        };
        let old = std::mem::replace(&mut surface.buffer, taken);
        let changed = match (old, taken) {
            (Some(old), Some(new)) if old.size == new.size => {
                damage_box(damage, new.size.width, new.size.height)
            }
            _ => Changed::Whole,
        };
        surface.history.push(HistoryStep {
            from: surface.generation,
            to: generation,
            changed,
        });
        surface.generation = generation;
        if let Some(old) = old
            && let Some(id) = self.buffers.id(old.slot)
        {
            self.buffers.end_use(old.slot, id);
        }
    }

    fn damage_surface(&mut self, slot: u32, generation: u64, damage: &[yuna_types::BufferRect]) {
        let Some(Kind::Surface(surface)) = self.nodes.at_mut(slot).map(|node| &mut node.kind)
        else {
            return;
        };
        let changed = match surface.buffer {
            Some(buffer) => damage_box(damage, buffer.size.width, buffer.size.height),
            None => Changed::Whole,
        };
        surface.history.push(HistoryStep {
            from: surface.generation,
            to: generation,
            changed,
        });
        surface.generation = generation;
    }
}

/// What a node put under `parent` hangs from: its slot, or the id itself when it names none.
fn parent_of(parent: NodeId) -> Parent {
    match parent.index() {
        Some(_) => Parent::Slot(parent.slot),
        None => Parent::Slotless(parent),
    }
}

/// Whether `value` is a length: finite and not negative.
fn is_length(value: f64) -> bool {
    value.is_finite() && value >= 0.0
}

/// Whether `rect` is finite with no negative side.
fn is_rect(rect: &Rect) -> bool {
    rect.x.is_finite() && rect.y.is_finite() && is_length(rect.w) && is_length(rect.h)
}
