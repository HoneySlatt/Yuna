//! Tests that need the scene's insides: its invariants under random batches, valid and invalid,
//! and what the walk visits.

use proptest::prelude::*;
use proptest::test_runner::{Config, TestCaseError, TestRunner};
use yuna_colour::description::sdr_description;
use yuna_colour::steps::{BlendFormat, BlendTarget, FinalSteps};
use yuna_types::{
    BufferId, BufferRect, BufferSourceRect, ClientId, FrameId, Point, Rect, Scale, Size, Transform,
};

use crate::nodes::{Kind, Parent, SlotState};
use crate::view::PoolSlot;
use crate::{
    Axis, Batch, BufferSize, Colour, Effects, GROUP_DEPTH, Latch, NewBuffer, NodeId, NodeState,
    Owner, Placement, Scene, SceneId, ViewConfig, ViewId, ZOrder,
};

/// Checks what the snapshot in slot `index`, held by `node`, froze: a tree of its own, each group's
/// children after it, with no snapshot and no preview in it, and its buffers each listed once.
/// Counts its uses of the scene's tables, and what it holds among its owner's in `held`.
fn check_snapshot(
    scene: &Scene,
    index: u32,
    node: &crate::nodes::Node,
    held: &mut std::collections::HashMap<Owner, Held>,
    buffer_uses: &mut std::collections::HashMap<BufferId, u32>,
    description_uses: &mut [u32],
) -> Result<(), String> {
    let Kind::Snapshot(snapshot) = &node.kind else {
        return Ok(());
    };
    if snapshot.is_some() == node.inert {
        return Err(format!(
            "snapshot {index}, inert: {}, holds something: {}",
            node.inert,
            snapshot.is_some()
        ));
    }
    let Some(snapshot) = snapshot else {
        return Ok(());
    };
    let own = held.entry(node.owner).or_default();
    own.snapshots += 1;
    own.nodes += snapshot.nodes.len();
    let mut reached = usize::from(!snapshot.nodes.is_empty());
    let mut slots = Vec::new();
    for (at, frozen) in snapshot.nodes.iter().enumerate() {
        match &frozen.node.kind {
            Kind::Snapshot(_) | Kind::Preview(_) => {
                return Err(format!("snapshot {index} froze a snapshot or a preview"));
            }
            Kind::Group(group) => {
                for &child in &group.children {
                    if child as usize != reached || child as usize <= at {
                        return Err(format!("snapshot {index}'s nodes are out of order"));
                    }
                    reached += 1;
                }
                if let Some(root) = group.root
                    && !group.children.iter().any(|&child| child == root)
                {
                    return Err(format!("snapshot {index}'s group {at} lost its root"));
                }
            }
            Kind::Surface(_) | Kind::Fill(_) => {}
        }
        if let Some(slot) = frozen.node.kind.buffer_slot() {
            let id = scene
                .buffers
                .id(slot)
                .ok_or("a frozen buffer slot past the table")?;
            *buffer_uses.entry(id).or_default() += 1;
            own.buffers.insert(id, scene.buffers.bytes(slot));
            slots.push(slot);
        }
        if let Some(description) = frozen
            .node
            .kind
            .drawing()
            .and_then(|drawing| drawing.description)
        {
            *description_uses
                .get_mut(usize::from(description))
                .ok_or("a frozen description past the table")? += 1;
        }
    }
    slots.sort_unstable();
    slots.dedup();
    if reached != snapshot.nodes.len() || slots != snapshot.buffers {
        return Err(format!("snapshot {index} miscounts what it holds"));
    }
    Ok(())
}

/// What some snapshots hold, counted from the snapshots themselves.
#[derive(Debug, Clone, Default)]
struct Held {
    snapshots: usize,
    nodes: usize,
    buffers: std::collections::HashMap<BufferId, u64>,
}

impl Held {
    fn add(&mut self, other: &Held) {
        self.snapshots += other.snapshots;
        self.nodes += other.nodes;
        self.buffers.extend(&other.buffers);
    }

    /// Checks that the scene counts `counted` for what this is, and that it is within the bounds of
    /// what one part of the clients', or all of them, or Yuna, may hold.
    fn check(
        &self,
        counted: crate::SnapshotLoad,
        snapshots: usize,
        budget: u64,
    ) -> Result<(), String> {
        let load = crate::SnapshotLoad {
            snapshots: self.snapshots,
            nodes: self.nodes,
            bytes: self.buffers.values().sum(),
        };
        if load != counted {
            return Err(format!("snapshots hold {load:?}, counted {counted:?}"));
        }
        if load.snapshots > snapshots || load.nodes > crate::SNAPSHOT_NODES || load.bytes > budget {
            return Err(format!("snapshots hold {load:?}, past a bound"));
        }
        Ok(())
    }
}

/// Checks what the scene counts of its snapshots against `held`, what each owner's hold.
fn check_snapshot_counts(
    scene: &Scene,
    held: &std::collections::HashMap<Owner, Held>,
) -> Result<(), String> {
    let budget = scene.snapshots.budget;
    let mut clients = Held::default();
    for (owner, own) in held {
        let counted = scene.snapshots_of(*owner);
        if *owner == Owner::Yuna {
            own.check(counted, crate::SNAPSHOTS, budget)?;
        } else {
            let share = budget / crate::SNAPSHOT_CLIENT_SHARE;
            own.check(counted, crate::SNAPSHOTS_PER_CLIENT, share)?;
            clients.add(own);
        }
    }
    clients.check(scene.client_snapshots(), crate::SNAPSHOTS, budget)
}

/// Checks every invariant of the scene's tree and tables; `lists_out_uses` counts the buffers'
/// uses by lists out. Returns what broke.
fn check_invariants(
    scene: &Scene,
    lists_out_uses: &std::collections::HashMap<BufferId, u32>,
) -> Result<(), String> {
    let slots = &scene.nodes.slots;
    let mut owners: std::collections::HashMap<Owner, usize> = std::collections::HashMap::new();
    let mut buffer_uses: std::collections::HashMap<BufferId, u32> = lists_out_uses.clone();
    let mut description_uses = vec![0u32; scene.descriptions.entries.len()];
    // What no snapshot holds must be counted as nothing too: every owner of the runs is there.
    let mut held: std::collections::HashMap<Owner, Held> = [
        Owner::Yuna,
        Owner::Client(ClientId(1)),
        Owner::Client(ClientId(2)),
    ]
    .map(|owner| (owner, Held::default()))
    .into();
    for (index, slot) in slots.iter().enumerate() {
        let index = index as u32;
        let node = match &slot.state {
            SlotState::Handed(owner) => {
                *owners.entry(*owner).or_default() += 1;
                continue;
            }
            SlotState::Created(node) => node,
            SlotState::Free | SlotState::Retired => continue,
        };
        *owners.entry(node.owner).or_default() += 1;
        match node.parent {
            Some(Parent::Slotless(parent)) => {
                let times = scene
                    .nodes
                    .hung(parent)
                    .iter()
                    .filter(|&&held| held == index)
                    .count();
                if times != 1 {
                    return Err(format!(
                        "{index} is {times} times in what hangs under {parent:?}"
                    ));
                }
                if node.depth != 1 {
                    return Err(format!(
                        "{index}, under an id past a bound, has depth {}",
                        node.depth
                    ));
                }
            }
            Some(Parent::Slot(parent)) => {
                let parent_node = scene
                    .nodes
                    .at(parent)
                    .ok_or(format!("{index}'s parent {parent} is not created"))?;
                let group = parent_node
                    .kind
                    .group()
                    .ok_or(format!("{index}'s parent is not a group"))?;
                let times = group
                    .children
                    .iter()
                    .filter(|&&child| child == index)
                    .count();
                if times != 1 {
                    return Err(format!(
                        "{index} is {times} times among its parent's children"
                    ));
                }
                if node.depth != parent_node.depth + 1 {
                    return Err(format!(
                        "{index}'s depth {} is not its parent's plus one",
                        node.depth
                    ));
                }
            }
            None => {
                if node.depth != 0 {
                    return Err(format!("root {index} has depth {}", node.depth));
                }
            }
        }
        // No cycle: the walk up ends.
        let mut current = node.parent_slot();
        let mut steps = 0;
        let mut inert_above = node.inert;
        while let Some(at) = current {
            steps += 1;
            if steps > slots.len() {
                return Err(format!("a cycle above {index}"));
            }
            let above = scene.nodes.at(at).ok_or("a missing ancestor")?;
            inert_above |= above.inert;
            current = above.parent_slot();
        }
        if node.depth as usize > GROUP_DEPTH && !inert_above {
            return Err(format!(
                "{index} lies {} deep with nothing inert above",
                node.depth
            ));
        }
        if let Some(group) = node.kind.group() {
            for &child in &group.children {
                let child_node = scene
                    .nodes
                    .at(child)
                    .ok_or(format!("{index}'s child {child} is not created"))?;
                if child_node.parent != Some(Parent::Slot(index)) {
                    return Err(format!("{index}'s child {child} names another parent"));
                }
            }
            let marked_root = |slot: u32| {
                matches!(
                    scene.nodes.at(slot).map(|node| &node.kind),
                    Some(Kind::Surface(surface)) if surface.placement == Placement::Root
                )
            };
            match group.root {
                Some(root) if !group.children.iter().any(|&child| child == root) => {
                    return Err(format!("{index}'s root {root} is not its child"));
                }
                Some(root) if !marked_root(root) => {
                    return Err(format!("{index}'s root {root} is not marked so"));
                }
                None if group.children.iter().any(|&child| marked_root(child)) => {
                    return Err(format!("{index} holds a root it does not name"));
                }
                _ => {}
            }
            if let Some(axis) = group.axis {
                let leads: Vec<f64> = group
                    .children
                    .iter()
                    .filter_map(|&child| scene.nodes.at(child))
                    .map(|child| child.lead(axis))
                    .collect();
                if leads.windows(2).any(|pair| pair[0] > pair[1]) {
                    return Err(format!("ordered group {index} is out of order: {leads:?}"));
                }
                let longest = group
                    .children
                    .iter()
                    .filter_map(|&child| scene.nodes.at(child))
                    .map(|child| child.length(axis))
                    .fold(0.0, f64::max);
                if group.longest < longest {
                    return Err(format!("ordered group {index}'s longest is too short"));
                }
            }
        }
        if let Some(drawing) = node.kind.drawing() {
            if drawing.opaque.len() > crate::OPAQUE_RECTS {
                return Err(format!(
                    "{index} holds {} opaque rectangles",
                    drawing.opaque.len()
                ));
            }
            if let Some(description) = drawing.description {
                if node.inert {
                    return Err(format!("inert {index} holds a description"));
                }
                let uses = description_uses
                    .get_mut(usize::from(description))
                    .ok_or("a description past the table")?;
                *uses += 1;
            }
        }
        check_snapshot(
            scene,
            index,
            node,
            &mut held,
            &mut buffer_uses,
            &mut description_uses,
        )?;
        if let Kind::Surface(surface) = &node.kind
            && let Some(buffer) = surface.buffer
        {
            if node.inert {
                return Err(format!("inert {index} holds a buffer"));
            }
            let id = scene
                .buffers
                .id(buffer.slot)
                .ok_or("a buffer slot past the table")?;
            *buffer_uses.entry(id).or_default() += 1;
        }
    }
    check_snapshot_counts(scene, &held)?;
    let clients: usize = owners
        .iter()
        .filter(|(owner, _)| matches!(owner, Owner::Client(_)))
        .map(|(_, count)| count)
        .sum();
    if clients != scene.nodes.client_total() {
        return Err(format!(
            "{clients} clients' nodes, counted {}",
            scene.nodes.client_total()
        ));
    }
    for (owner, count) in &owners {
        if scene.nodes.count_of(*owner) != *count {
            return Err(format!(
                "{owner:?} holds {count}, counted {}",
                scene.nodes.count_of(*owner)
            ));
        }
    }
    for (parent, hung) in scene.nodes.all_hung() {
        if parent.slotless_bound().is_none() {
            return Err(format!("{parent:?}, with a slot, holds hung nodes"));
        }
        if hung.is_empty() {
            return Err(format!("{parent:?} keeps an empty list"));
        }
        for &child in hung {
            let held = scene
                .nodes
                .at(child)
                .ok_or(format!("{child}, hung under {parent:?}, is not created"))?;
            if held.parent != Some(Parent::Slotless(*parent)) {
                return Err(format!(
                    "{child}, hung under {parent:?}, names another parent"
                ));
            }
        }
    }
    for (id, uses) in &buffer_uses {
        if scene.buffers.uses(*id) != *uses {
            return Err(format!(
                "{id:?} has {uses} uses, counted {}",
                scene.buffers.uses(*id)
            ));
        }
    }
    for record in &scene.buffers.records {
        if record.uses > 0 && buffer_uses.get(&record.id).copied().unwrap_or(0) != record.uses {
            return Err(format!("{:?} counts uses nothing holds", record.id));
        }
    }
    for (index, entry) in scene.descriptions.entries.iter().enumerate() {
        let uses = description_uses[index];
        match entry {
            Some(interned) if interned.uses != uses => {
                return Err(format!(
                    "description {index} has {uses} uses, counted {}",
                    interned.uses
                ));
            }
            None if uses > 0 => return Err(format!("description {index} is used but freed")),
            _ => {}
        }
    }
    Ok(())
}

/// What a refused batch must leave as it was: the tree, the tables, the snapshots' counts and the
/// counters.
fn state(scene: &Scene) -> String {
    format!(
        "{:?}\n{:?}\n{:?}\n{:?}\n{}\n{}",
        scene.nodes.slots,
        scene.buffers.records,
        scene.descriptions.entries,
        scene.snapshots,
        scene.revision,
        scene.stamps
    )
}

// ----- Random batches, valid and invalid -----

#[derive(Debug, Clone)]
enum Raw {
    Hand {
        client: u8,
    },
    Create {
        node: u8,
        parent: Option<u8>,
        kind: u8,
        z: u8,
        /// What a snapshot freezes or a preview draws.
        window: u8,
    },
    Destroy {
        node: u8,
    },
    Move {
        node: u8,
        parent: Option<u8>,
        z: u8,
    },
    Position {
        node: u8,
        x: f64,
        y: f64,
    },
    Size {
        node: u8,
        w: f64,
        h: f64,
    },
    Opacity {
        node: u8,
        opacity: f32,
    },
    Clip {
        node: u8,
        clip: Option<(f64, f64, f64, f64)>,
    },
    Radius {
        node: u8,
        radius: f64,
    },
    Opaque {
        node: u8,
        rects: Vec<(f64, f64, f64, f64)>,
    },
    Description {
        node: u8,
        which: Option<u8>,
    },
    Colour {
        node: u8,
        alpha: f32,
    },
    Axis {
        node: u8,
        axis: u8,
    },
    Snaps {
        node: u8,
    },
    Source {
        node: u8,
        source: Option<(f64, f64, f64, f64)>,
    },
    Transform {
        node: u8,
        transform: u8,
    },
    Placement {
        node: u8,
        which: u8,
    },
    Buffer {
        node: u8,
        buffer: Option<(u8, u32, u32)>,
        generation: u8,
    },
    Damage {
        node: u8,
        generation: u8,
    },
    /// A surface showing a buffer commits new content into part of it, as a client does: the
    /// latch maps that damage into the view.
    Commit {
        node: u8,
    },
    /// A window under the root: a group and two surfaces of `owner`'s, each showing a buffer, one
    /// with a description.
    Window {
        owner: u8,
        buffers: (u8, u8),
        x: f64,
    },
    /// A snapshot of `owner`'s, or a preview, of a group, under the root at a size of its own.
    Freeze {
        owner: u8,
        window: u8,
        preview: bool,
        x: f64,
        length: f64,
    },
    /// A surface or a fill moved under the root and placed far longer than 64 bits of pixels hold
    /// along one axis: from `-offset` for `length` units, its opaque region whole.
    Huge {
        node: u8,
        vertical: bool,
        offset: f64,
        length: f64,
    },
}

/// A position: mostly on and around the view; sometimes huge but finite, up to ±1e19, most often
/// left of or above the view, where a node's edges in device pixels fit 64 bits and their distance
/// may not; sometimes not a number the scene accepts.
fn number() -> impl Strategy<Value = f64> {
    prop_oneof![
        60 => -50.0..200.0f64,
        6 => -1.0e19..0.0f64,
        2 => 0.0..1.0e19f64,
        2 => Just(-5.0e18),
        1 => Just(f64::NAN),
        1 => Just(f64::INFINITY),
        1 => Just(-1.0e300),
        1 => Just(1.0e300),
    ]
}

/// A length: mostly a window's; sometimes huge, up to 1e19; sometimes one the scene refuses.
fn length() -> impl Strategy<Value = f64> {
    prop_oneof![
        60 => 0.0..120.0f64,
        6 => 5.0e18..1.0e19f64,
        2 => Just(1.0e19),
        1 => Just(-1.0),
        1 => Just(f64::NAN),
    ]
}

fn raw() -> impl Strategy<Value = Raw> {
    let rect = || (number(), number(), length(), length());
    prop_oneof![
        6 => any::<u8>().prop_map(|client| Raw::Hand { client: client % 3 }),
        8 => (any::<u8>(), proptest::option::of(any::<u8>()), any::<u8>(), any::<u8>(), any::<u8>())
            .prop_map(|(node, parent, kind, z, window)| {
                Raw::Create { node, parent, kind, z, window }
            }),
        1 => any::<u8>().prop_map(|node| Raw::Destroy { node }),
        2 => (any::<u8>(), proptest::option::of(any::<u8>()), any::<u8>())
            .prop_map(|(node, parent, z)| Raw::Move { node, parent, z }),
        2 => (any::<u8>(), number(), number()).prop_map(|(node, x, y)| Raw::Position { node, x, y }),
        2 => (any::<u8>(), length(), length()).prop_map(|(node, w, h)| Raw::Size { node, w, h }),
        1 => (any::<u8>(), prop_oneof![
                10 => Just(0.0f32), 10 => Just(0.5), 10 => Just(1.0), 1 => Just(1.5), 1 => Just(f32::NAN)
            ])
            .prop_map(|(node, opacity)| Raw::Opacity { node, opacity }),
        1 => (any::<u8>(), proptest::option::of(rect()))
            .prop_map(|(node, clip)| Raw::Clip { node, clip }),
        1 => (any::<u8>(), length()).prop_map(|(node, radius)| Raw::Radius { node, radius }),
        1 => (any::<u8>(), proptest::collection::vec(rect(), 0..11))
            .prop_map(|(node, rects)| Raw::Opaque { node, rects }),
        1 => (any::<u8>(), proptest::option::of(any::<u8>()))
            .prop_map(|(node, which)| Raw::Description { node, which }),
        1 => (any::<u8>(), prop_oneof![10 => Just(1.0f32), 10 => Just(0.5), 1 => Just(2.0)])
            .prop_map(|(node, alpha)| Raw::Colour { node, alpha }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(node, axis)| Raw::Axis { node, axis }),
        1 => any::<u8>().prop_map(|node| Raw::Snaps { node }),
        1 => (any::<u8>(), proptest::option::of(rect()))
            .prop_map(|(node, source)| Raw::Source { node, source }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(node, transform)| Raw::Transform { node, transform }),
        2 => (any::<u8>(), any::<u8>()).prop_map(|(node, which)| Raw::Placement { node, which }),
        3 => (any::<u8>(), proptest::option::of((any::<u8>(), 0u32..20, 1u32..20)), any::<u8>())
            .prop_map(|(node, buffer, generation)| Raw::Buffer { node, buffer, generation }),
        1 => (any::<u8>(), any::<u8>()).prop_map(|(node, generation)| Raw::Damage { node, generation }),
        2 => any::<u8>().prop_map(|node| Raw::Commit { node }),
        2 => (any::<u8>(), any::<(u8, u8)>(), 0.0..30.0f64)
            .prop_map(|(owner, buffers, x)| Raw::Window { owner, buffers, x }),
        4 => (any::<u8>(), any::<u8>(), proptest::bool::weighted(0.3), number(), length())
            .prop_map(|(owner, window, preview, x, length)| {
                Raw::Freeze { owner, window, preview, x, length }
            }),
        1 => (any::<u8>(), any::<bool>(), 0.0..1.0e19f64, 5.0e18..1.0e19f64)
            .prop_map(|(node, vertical, offset, length)| Raw::Huge { node, vertical, offset, length }),
    ]
}

/// The ids a run has seen: handed out, created, destroyed, past a bound.
struct Ids {
    ids: Vec<NodeId>,
    generation: u64,
    /// The root the view shows.
    root: NodeId,
}

impl Ids {
    /// An id, mostly one in `wanted` state, so that most batches apply; sometimes any, so that
    /// stale, uncreated and inert ids come too.
    fn pick(&self, scene: &Scene, index: u8, wanted: NodeState) -> Option<NodeId> {
        self.pick_among(scene, index, &[wanted])
    }

    /// An id, mostly of a created node, live or inert: what the operations that shape the tree
    /// act on and hang from.
    fn pick_created(&self, scene: &Scene, index: u8) -> Option<NodeId> {
        self.pick_among(scene, index, &[NodeState::Live, NodeState::Inert])
    }

    /// An id, mostly of a created group: what a snapshot or a preview takes for its window.
    fn pick_group(&self, scene: &Scene, index: u8) -> Option<NodeId> {
        let groups: Vec<NodeId> = self
            .ids
            .iter()
            .copied()
            .filter(|id| {
                let node = scene.nodes.node(*id);
                node.is_some_and(|node| node.kind.group().is_some())
            })
            .collect();
        if index.is_multiple_of(16) || groups.is_empty() {
            return self.pick_created(scene, index);
        }
        Some(groups[usize::from(index / 16) % groups.len()])
    }

    /// An inert node with a slot, if the run has one: what a move must carry as the check takes
    /// it.
    fn pick_inert(&self, scene: &Scene, index: u8) -> Option<NodeId> {
        let inert: Vec<NodeId> = self
            .ids
            .iter()
            .copied()
            .filter(|id| id.slotless_bound().is_none() && scene.node_state(*id) == NodeState::Inert)
            .collect();
        inert.get(usize::from(index) % inert.len().max(1)).copied()
    }

    fn pick_among(&self, scene: &Scene, index: u8, wanted: &[NodeState]) -> Option<NodeId> {
        let fitting: Vec<NodeId> = self
            .ids
            .iter()
            .copied()
            .filter(|id| wanted.contains(&scene.node_state(*id)))
            .collect();
        let from = if !index.is_multiple_of(16) && !fitting.is_empty() {
            &fitting
        } else {
            &self.ids
        };
        if from.is_empty() {
            return None;
        }
        Some(from[usize::from(index / 16) % from.len()])
    }
}

/// The owner a number names: Yuna, or one of two clients.
fn owner_of(number: u8) -> Owner {
    match number % 3 {
        0 => Owner::Yuna,
        client => Owner::Client(ClientId(u64::from(client))),
    }
}

/// Buffer `id` of the runs' eight, `width` by `height` pixels, of 1 to 8 bytes.
fn new_buffer(id: u8, (width, height): (u32, u32)) -> NewBuffer {
    NewBuffer {
        id: BufferId(u64::from(id % 8)),
        size: BufferSize { width, height },
        bytes: 1 + u64::from(id % 8),
    }
}

fn write(batch: &mut Batch, scene: &mut Scene, ids: &mut Ids, raw: &Raw) {
    let rect = |(x, y, w, h): (f64, f64, f64, f64)| Rect::new(x, y, w, h);
    match raw {
        Raw::Hand { client } => {
            ids.ids.push(scene.new_node_id(owner_of(*client)));
        }
        Raw::Create {
            node,
            parent,
            kind,
            z,
            window,
        } => {
            let Some(node) = ids.pick(scene, *node, NodeState::Handed) else {
                return;
            };
            let parent = parent.and_then(|parent| ids.pick_created(scene, parent));
            let z = ZOrder::At(usize::from(*z % 4));
            match kind % 10 {
                0..3 => batch.create_group(node, parent, z),
                3..6 => batch.create_surface(node, parent, z),
                6..8 => batch.create_fill(node, parent, z),
                kind => {
                    let Some(window) = ids.pick_group(scene, *window) else {
                        return;
                    };
                    if kind == 8 {
                        batch.create_snapshot(node, parent, z, window);
                    } else {
                        batch.create_preview(node, parent, z, window);
                    }
                }
            }
        }
        Raw::Destroy { node } => {
            if let Some(node) = ids.pick_created(scene, *node) {
                batch.destroy(node);
            }
        }
        Raw::Move { node, parent, z } => {
            // Half the moves carry an inert node when there is one.
            let inert = (z & 4 != 0).then(|| ids.pick_inert(scene, *node)).flatten();
            if let Some(node) = inert.or_else(|| ids.pick_created(scene, *node)) {
                let parent = parent.and_then(|parent| ids.pick_created(scene, parent));
                batch.move_node(node, parent, ZOrder::At(usize::from(*z % 4)));
            }
        }
        Raw::Position { node, x, y } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_position(node, Point { x: *x, y: *y });
            }
        }
        Raw::Size { node, w, h } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_size(node, Size { w: *w, h: *h });
            }
        }
        Raw::Opacity { node, opacity } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_opacity(node, *opacity);
            }
        }
        Raw::Clip { node, clip } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_clip(node, clip.map(rect));
            }
        }
        Raw::Radius { node, radius } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_corner_radius(node, *radius);
            }
        }
        Raw::Opaque { node, rects } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                let rects: Vec<Rect> = rects.iter().copied().map(rect).collect();
                batch.set_opaque_region(node, &rects);
            }
        }
        Raw::Description { node, which } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                let description = which.map(|which| description(80 + u32::from(which % 4)));
                batch.set_description(node, description.as_ref());
            }
        }
        Raw::Colour { node, alpha } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_colour(
                    node,
                    Colour {
                        red: 0.5,
                        green: 0.5,
                        blue: 0.5,
                        alpha: *alpha,
                    },
                );
            }
        }
        Raw::Axis { node, axis } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                let axis =
                    [None, Some(Axis::Horizontal), Some(Axis::Vertical)][usize::from(*axis % 3)];
                batch.set_axis(node, axis);
            }
        }
        Raw::Snaps { node } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_snaps_corner(node, true);
            }
        }
        Raw::Source { node, source } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_source(
                    node,
                    source.map(|(x, y, w, h)| BufferSourceRect { x, y, w, h }),
                );
            }
        }
        Raw::Transform { node, transform } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                batch.set_buffer_transform(node, Transform::ALL[usize::from(*transform % 8)]);
            }
        }
        Raw::Placement { node, which } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                let placement =
                    [Placement::Edges, Placement::Root, Placement::X11][usize::from(*which % 3)];
                batch.set_placement(node, placement);
            }
        }
        Raw::Buffer {
            node,
            buffer,
            generation,
        } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                // Mostly growing generations, sometimes one that does not grow.
                let generation = if *generation < 250 {
                    ids.generation += 1;
                    ids.generation
                } else {
                    u64::from(*generation % 3)
                };
                let buffer = buffer.map(|(id, width, height)| new_buffer(id, (width, height)));
                let damage = [BufferRect {
                    x: 1,
                    y: 1,
                    width: 3,
                    height: 2,
                }];
                batch.set_buffer(node, buffer, generation, &damage);
            }
        }
        Raw::Damage { node, generation } => {
            if let Some(node) = ids.pick(scene, *node, NodeState::Live) {
                let generation = if *generation < 250 {
                    ids.generation += 1;
                    ids.generation
                } else {
                    0
                };
                let damage = [BufferRect {
                    x: 2,
                    y: 0,
                    width: 1,
                    height: 3,
                }];
                batch.damage_surface(node, generation, &damage);
            }
        }
        Raw::Commit { node } => {
            let showing: Vec<NodeId> = ids
                .ids
                .iter()
                .copied()
                .filter(|id| {
                    scene.node_state(*id) == NodeState::Live
                        && scene.nodes.node(*id).is_some_and(|held| {
                            matches!(&held.kind, Kind::Surface(surface) if surface.buffer.is_some())
                        })
                })
                .collect();
            if let Some(&node) = showing.get(usize::from(*node) % showing.len().max(1)) {
                ids.generation += 1;
                let damage = [BufferRect {
                    x: 0,
                    y: 1,
                    width: 2,
                    height: 1,
                }];
                batch.damage_surface(node, ids.generation, &damage);
            }
        }
        Raw::Window { owner, buffers, x } => {
            let owner = owner_of(*owner);
            let mut new = || {
                let id = scene.new_node_id(owner);
                ids.ids.push(id);
                id
            };
            let (group, first, second) = (new(), new(), new());
            let size = Size { w: 20.0, h: 10.0 };
            batch.create_group(group, Some(ids.root), ZOrder::Top);
            batch.set_position(group, Point { x: *x, y: 1.0 });
            batch.set_size(group, size);
            batch.set_snaps_corner(group, true);
            for (surface, buffer) in [(first, buffers.0), (second, buffers.1)] {
                batch.create_surface(surface, Some(group), ZOrder::Top);
                batch.set_size(surface, size);
                ids.generation += 1;
                let buffer = new_buffer(buffer, (20, 10));
                batch.set_buffer(surface, Some(buffer), ids.generation, &[]);
            }
            batch.set_description(first, Some(&description(80)));
        }
        Raw::Freeze {
            owner,
            window,
            preview,
            x,
            length,
        } => {
            if let Some(window) = ids.pick_group(scene, *window) {
                let node = scene.new_node_id(owner_of(*owner));
                ids.ids.push(node);
                if *preview {
                    batch.create_preview(node, Some(ids.root), ZOrder::Top, window);
                } else {
                    batch.create_snapshot(node, Some(ids.root), ZOrder::Top, window);
                }
                batch.set_position(node, Point { x: *x, y: 2.0 });
                batch.set_size(node, Size { w: *length, h: 9.0 });
            }
        }
        Raw::Huge {
            node,
            vertical,
            offset,
            length,
        } => {
            // A surface or a fill: what draws, and so reaches the latch's arithmetic on places.
            let drawing: Vec<NodeId> = ids
                .ids
                .iter()
                .copied()
                .filter(|id| {
                    scene.node_state(*id) == NodeState::Live
                        && scene
                            .nodes
                            .node(*id)
                            .is_some_and(|held| held.kind.drawing().is_some())
                })
                .collect();
            if let Some(&node) = drawing.get(usize::from(*node) % drawing.len().max(1)) {
                let (position, size) = if *vertical {
                    (
                        Point { x: 0.0, y: -offset },
                        Size {
                            w: 10.0,
                            h: *length,
                        },
                    )
                } else {
                    (
                        Point { x: -offset, y: 0.0 },
                        Size {
                            w: *length,
                            h: 10.0,
                        },
                    )
                };
                // Under the root, whose box the view shows, so that the latch reaches its place.
                batch.move_node(node, Some(ids.root), ZOrder::Top);
                batch.set_position(node, position);
                batch.set_size(node, size);
                batch.set_opaque_region(node, &[Rect::new(0.0, 0.0, size.w, size.h)]);
            }
        }
    }
}

/// sRGB's description, its peak luminance `peak`: one of its own for each peak.
fn description(peak: u32) -> yuna_colour::description::Description {
    let mut description = sdr_description();
    description.luminances.max = peak;
    description
}

fn target() -> BlendTarget {
    BlendTarget::new(
        yuna_colour::description::NamedPrimaries::Srgb.chromaticities(),
        BlendFormat::Unorm8,
        8,
    )
    .expect("an sRGB target")
}

/// The tree as the batches applied say it is: each created node with a slot, by its parent, and
/// each group's children in their order, back to front. Replaying a batch that applied on it gives
/// the tree the batch's check took, operation by operation; the scene's tree must be that one.
/// An ordered group's children are drawn by their place, not their stacking (ADR-0193): their
/// order is not compared. A parent may be an id handed out past a bound, which names no slot:
/// what hangs under it goes when it is destroyed, and its children are compared as a set, since
/// they are never drawn.
#[derive(Debug, Default)]
struct TreeModel {
    parents: std::collections::HashMap<NodeId, Option<NodeId>>,
    children: std::collections::HashMap<NodeId, Vec<NodeId>>,
    ordered: std::collections::HashSet<NodeId>,
}

impl TreeModel {
    fn replay(&mut self, batch: &Batch) {
        for op in &batch.ops {
            match *op {
                crate::batch::Op::Create {
                    node, parent, z, ..
                } => {
                    if node.slotless_bound().is_none() {
                        self.parents.insert(node, parent);
                        self.insert(parent, node, z);
                    }
                }
                crate::batch::Op::Move { node, parent, z } => {
                    if let Some(&old) = self.parents.get(&node) {
                        self.remove(old, node);
                        self.parents.insert(node, parent);
                        self.insert(parent, node, z);
                    }
                }
                crate::batch::Op::Destroy { node } => {
                    if let Some(&parent) = self.parents.get(&node) {
                        self.remove(parent, node);
                    }
                    let gone: Vec<NodeId> = self
                        .parents
                        .keys()
                        .copied()
                        .filter(|&held| self.is_at_or_below(held, node))
                        .collect();
                    for held in gone {
                        self.parents.remove(&held);
                        self.children.remove(&held);
                        self.ordered.remove(&held);
                    }
                    // An id past a bound holds no place of its own among the parents.
                    self.children.remove(&node);
                }
                crate::batch::Op::Axis {
                    node,
                    axis: Some(_),
                } => {
                    self.ordered.insert(node);
                }
                _ => {}
            }
        }
    }

    /// Puts `node` among `parent`'s children at `z`, as an unordered group stacks it.
    fn insert(&mut self, parent: Option<NodeId>, node: NodeId, z: ZOrder) {
        let Some(parent) = parent else { return };
        let children = self.children.entry(parent).or_default();
        match z {
            ZOrder::Top => children.push(node),
            ZOrder::At(at) => children.insert(at.min(children.len()), node),
        }
    }

    fn remove(&mut self, parent: Option<NodeId>, node: NodeId) {
        if let Some(children) = parent.and_then(|parent| self.children.get_mut(&parent)) {
            children.retain(|&child| child != node);
        }
    }

    fn is_at_or_below(&self, node: NodeId, top: NodeId) -> bool {
        let mut at = Some(node);
        for _ in 0..=self.parents.len() {
            match at {
                Some(held) if held == top => return true,
                Some(held) => at = self.parents.get(&held).copied().flatten(),
                None => return false,
            }
        }
        false
    }

    /// Whether `scene`'s tree is this one: the same nodes created, each under the same parent.
    fn check(&self, scene: &Scene) -> Result<(), String> {
        let created = scene
            .nodes
            .slots
            .iter()
            .filter(|slot| matches!(slot.state, SlotState::Created(_)))
            .count();
        if created != self.parents.len() {
            return Err(format!(
                "the scene holds {created} nodes, the batches made {}",
                self.parents.len()
            ));
        }
        for (&node, &parent) in &self.parents {
            let state = scene.node_state(node);
            if !matches!(state, NodeState::Live | NodeState::Inert) {
                return Err(format!("{node:?} should be created, is {state:?}"));
            }
            if scene.parent(node) != parent {
                return Err(format!(
                    "{node:?} hangs under {:?}, the batches put it under {parent:?}",
                    scene.parent(node)
                ));
            }
        }
        for (&parent, children) in &self.children {
            if parent.slotless_bound().is_some() {
                let mut held: Vec<NodeId> = scene.children(parent).collect();
                let mut stacked = children.clone();
                held.sort_by_key(|id| (id.slot, id.generation));
                stacked.sort_by_key(|id| (id.slot, id.generation));
                if held != stacked {
                    return Err(format!(
                        "{parent:?}, past a bound, holds {held:?}, the batches put {stacked:?}"
                    ));
                }
                continue;
            }
            if self.ordered.contains(&parent) || !self.parents.contains_key(&parent) {
                continue;
            }
            let held: Vec<NodeId> = scene.children(parent).collect();
            if held != *children {
                return Err(format!(
                    "{parent:?} holds {held:?}, the batches stacked {children:?}"
                ));
            }
        }
        Ok(())
    }
}

/// Where a run starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// A root alone.
    Plain,
    /// A root, a chain of groups down to the depth bound whose last two the operations can reach,
    /// and the descriptions' table one short of its bound: nodes become inert past either while
    /// keeping their slots, and the operations then act on them.
    NearTheBounds,
    /// A root, and a client holding every id its bound allows, handed out and not created, the
    /// last few among the run's: its next ids name no slot, and the operations hang nodes under
    /// them, until one of its ids is given back or created and destroyed.
    PastTheNodeBound,
}

/// Random batches, valid and invalid, applied from `start`: none panics, the invariants hold after
/// each, a refused batch changes nothing, and the tree is what the batches that applied say.
fn random_batches(start: Start) {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|cases| cases.parse().ok())
        .unwrap_or(256);
    let mut runner = TestRunner::new(Config {
        cases,
        failure_persistence: None,
        ..Config::default()
    });
    let strategy = proptest::collection::vec(proptest::collection::vec(raw(), 1..5), 1..60);
    // Counted across the runs, to report how often they reach what they are for: the test is a
    // `Fn`.
    let made_inert = std::cell::Cell::new(0usize);
    let inert_moved = std::cell::Cell::new(0usize);
    let hung_under_slotless = std::cell::Cell::new(0usize);
    let slotless_destroyed_holding = std::cell::Cell::new(0usize);
    let huge_drawn = std::cell::Cell::new(0usize);
    let snapshots_past_bytes = std::cell::Cell::new(0usize);
    let snapshot_bytes = std::cell::Cell::new(0u64);
    let drawn_through = std::cell::Cell::new(0usize);
    runner
        .run(&strategy, |batches| {
            let mut scene = Scene::new(SceneId(1));
            // Every buffer of the runs takes 1 to 8 bytes, 36 together: past a client's share, 7,
            // and past Yuna's own, 28.
            scene.set_snapshot_budget(28);
            let mut effects = Effects::new();
            let mut batch = Batch::new();
            let root = scene.new_node_id(Owner::Yuna);
            let mut ids = Ids {
                ids: Vec::new(),
                generation: 0,
                root,
            };
            let mut model = TreeModel::default();
            batch.create_group(root, None, ZOrder::Top);
            batch.set_size(root, Size { w: 500.0, h: 500.0 });
            if start == Start::NearTheBounds {
                let mut parent = root;
                for depth in 1..=GROUP_DEPTH {
                    let group = scene.new_node_id(Owner::Yuna);
                    batch.create_group(group, Some(parent), ZOrder::Top);
                    batch.set_size(group, Size { w: 500.0, h: 500.0 });
                    if depth + 1 >= GROUP_DEPTH {
                        ids.ids.push(group);
                    }
                    parent = group;
                }
                for peak in 0..crate::DESCRIPTIONS as u32 - 1 {
                    let fill = scene.new_node_id(Owner::Yuna);
                    batch.create_fill(fill, Some(root), ZOrder::Top);
                    batch.set_description(fill, Some(&description(1_000 + peak)));
                }
            }
            if start == Start::PastTheNodeBound {
                let full = Owner::Client(ClientId(1));
                let held: Vec<NodeId> = (0..crate::NODES_PER_CLIENT)
                    .map(|_| scene.new_node_id(full))
                    .collect();
                ids.ids.extend_from_slice(&held[held.len() - 8..]);
            }
            scene.apply(&batch, &mut effects).expect("the start");
            model.replay(&batch);
            ids.ids.push(root);
            let view: ViewId = scene
                .add_view(ViewConfig {
                    root,
                    origin: Point { x: 0.0, y: 0.0 },
                    scale: Scale::from_120ths(150).expect("1.25"),
                    transform: Transform::Rotate90,
                    width: 40,
                    height: 30,
                    frames_in_flight: 2,
                    steps: FinalSteps::NONE,
                    target: target(),
                    filter: crate::Filter::OUTPUT,
                    copies: None,
                })
                .expect("a view");
            let mut frame = 0;
            let no_lists = std::collections::HashMap::new();
            for raws in &batches {
                batch.clear();
                for raw in raws {
                    write(&mut batch, &mut scene, &mut ids, raw);
                }
                let before = state(&scene);
                let moves_of_inert = batch
                    .ops
                    .iter()
                    .filter(|op| {
                        matches!(op, crate::batch::Op::Move { node, .. }
                            if node.slotless_bound().is_none()
                                && scene.node_state(*node) == NodeState::Inert)
                    })
                    .count();
                let hung = batch
                    .ops
                    .iter()
                    .filter(|op| {
                        matches!(op, crate::batch::Op::Create { node, parent: Some(parent), .. }
                            | crate::batch::Op::Move { node, parent: Some(parent), .. }
                            if node.slotless_bound().is_none()
                                && parent.slotless_bound().is_some())
                    })
                    .count();
                // Ids past a bound destroyed while nodes hang under them.
                let holding = batch
                    .ops
                    .iter()
                    .filter(|op| {
                        matches!(op, crate::batch::Op::Destroy { node }
                            if node.slotless_bound().is_some()
                                && scene.children(*node).next().is_some())
                    })
                    .count();
                match scene.apply(&batch, &mut effects) {
                    Ok(()) => {
                        model.replay(&batch);
                        made_inert.set(made_inert.get() + effects.inert().len());
                        let past = effects.inert().iter().filter(|inert| {
                            use crate::Bound::{SnapshotBytes, SnapshotBytesPerClient};
                            matches!(inert.bound, SnapshotBytes | SnapshotBytesPerClient)
                        });
                        snapshots_past_bytes.set(snapshots_past_bytes.get() + past.count());
                        inert_moved.set(inert_moved.get() + moves_of_inert);
                        hung_under_slotless.set(hung_under_slotless.get() + hung);
                        slotless_destroyed_holding.set(slotless_destroyed_holding.get() + holding);
                    }
                    Err(refusal) => {
                        prop_assert!(refusal.index() < batch.len());
                        prop_assert_eq!(
                            &before,
                            &state(&scene),
                            "a refused batch changed the scene"
                        );
                        prop_assert!(effects.is_empty());
                    }
                }
                if let Err(broken) = check_invariants(&scene, &no_lists) {
                    return Err(TestCaseError::fail(broken));
                }
                if let Err(broken) = model.check(&scene) {
                    return Err(TestCaseError::fail(broken));
                }
                let most = snapshot_bytes.get().max(scene.client_snapshots().bytes);
                snapshot_bytes.set(most);
                frame += 1;
                if let Ok(Latch::List(list)) = scene.latch(view, FrameId(frame), &mut effects) {
                    // An entry a billion pixels or more across: a place cut to the device limit.
                    let huge = list
                        .entries()
                        .iter()
                        .filter(|entry| {
                            entry.destination.width >= 1 << 30
                                || entry.destination.height >= 1 << 30
                        })
                        .count();
                    huge_drawn.set(huge_drawn.get() + huge);
                    let through: usize = list.throughs().iter().map(|run| run.entries.len()).sum();
                    drawn_through.set(drawn_through.get() + through);
                    scene.return_list(list, &mut effects);
                }
            }
            Ok(())
        })
        .unwrap();
    // How often the runs reached what they are for.
    eprintln!(
        "{start:?}, {cases} runs: {} nodes made inert, {} moves of an inert node with a slot \
         applied, {} nodes hung under an id past a bound, {} such ids destroyed with nodes under \
         them, {} entries drawn a billion pixels or more across, {} snapshots past the budget of \
         bytes, at most {} bytes held by the clients', {} entries drawn through a snapshot or a \
         preview",
        made_inert.get(),
        inert_moved.get(),
        hung_under_slotless.get(),
        slotless_destroyed_holding.get(),
        huge_drawn.get(),
        snapshots_past_bytes.get(),
        snapshot_bytes.get(),
        drawn_through.get()
    );
    assert!(
        snapshots_past_bytes.get() > 0 && drawn_through.get() > 0,
        "no run froze past the budget of bytes, or drew through a snapshot"
    );
    if start == Start::PastTheNodeBound {
        assert!(
            hung_under_slotless.get() > 0,
            "no run hung a node under an id past a bound"
        );
    }
}

#[test]
fn random_batches_never_panic_keep_the_invariants_and_a_refusal_changes_nothing() {
    random_batches(Start::Plain);
}

#[test]
fn random_batches_near_the_bounds_act_on_inert_nodes_as_the_check_takes_them() {
    random_batches(Start::NearTheBounds);
}

#[test]
fn random_batches_past_the_node_bound_keep_what_hangs_under_an_id_without_a_slot() {
    random_batches(Start::PastTheNodeBound);
}

// ----- What the walk visits -----

/// A scene with a root, a view of 100 by 100 pixels at scale 1, and a batch.
struct Small {
    scene: Scene,
    batch: Batch,
    effects: Effects,
    root: NodeId,
    view: ViewId,
    /// The nodes made, spread over clients so that none passes its bound.
    made: u64,
}

impl Small {
    fn new() -> Small {
        let mut scene = Scene::new(SceneId(1));
        let mut batch = Batch::new();
        let mut effects = Effects::new();
        let root = scene.new_node_id(Owner::Yuna);
        batch.create_group(root, None, ZOrder::Top);
        batch.set_size(root, Size { w: 1.0e7, h: 1.0e4 });
        scene.apply(&batch, &mut effects).expect("the root");
        batch.clear();
        let view = scene
            .add_view(ViewConfig {
                root,
                origin: Point { x: 0.0, y: 0.0 },
                scale: Scale::ONE,
                transform: Transform::Normal,
                width: 100,
                height: 100,
                frames_in_flight: 1,
                steps: FinalSteps::NONE,
                target: target(),
                filter: crate::Filter::OUTPUT,
                copies: None,
            })
            .expect("a view");
        Small {
            scene,
            batch,
            effects,
            root,
            view,
            made: 0,
        }
    }

    fn new_id(&mut self) -> NodeId {
        self.made += 1;
        self.scene
            .new_node_id(Owner::Client(ClientId(self.made / 4_000 + 1)))
    }

    fn fill(&mut self, parent: NodeId, x: f64, width: f64) -> NodeId {
        let node = self.new_id();
        self.batch.create_fill(node, Some(parent), ZOrder::Top);
        self.batch.set_position(node, Point { x, y: 0.0 });
        self.batch.set_size(node, Size { w: width, h: 10.0 });
        self.batch.set_colour(
            node,
            Colour {
                red: 1.0,
                green: 1.0,
                blue: 1.0,
                alpha: 1.0,
            },
        );
        node
    }

    fn apply(&mut self) {
        self.scene
            .apply(&self.batch, &mut self.effects)
            .expect("a valid batch");
        self.batch.clear();
    }

    /// Latches, returns the list, and gives the nodes drawn and the nodes the walk visited.
    fn latch(&mut self) -> (Vec<NodeId>, usize) {
        let drawn = match self.scene.latch(self.view, FrameId(1), &mut self.effects) {
            Ok(Latch::List(list)) => {
                let drawn = list.entries().iter().map(|entry| entry.node).collect();
                self.scene.return_list(list, &mut self.effects);
                drawn
            }
            other => panic!("expected a list, got {other:?}"),
        };
        (drawn, self.scene.scratch.visited)
    }
}

#[test]
fn a_group_outside_the_view_is_skipped_whole() {
    let mut small = Small::new();
    let outside = small.new_id();
    let root = small.root;
    small.batch.create_group(outside, Some(root), ZOrder::Top);
    small
        .batch
        .set_position(outside, Point { x: 500.0, y: 0.0 });
    small.batch.set_size(outside, Size { w: 1000.0, h: 10.0 });
    for index in 0..1000 {
        small.fill(outside, f64::from(index) - 450.0, 2.0);
    }
    let inside = small.fill(root, 0.0, 10.0);
    small.apply();
    let (drawn, visited) = small.latch();
    assert_eq!(drawn, vec![inside]);
    // The root, the fill, and the group itself: none of its children.
    assert_eq!(visited, 3);
}

/// A strip of `count` columns, 10 units wide each, the first at 0.
fn strip(small: &mut Small, count: usize) -> (NodeId, Vec<NodeId>) {
    let strip = small.new_id();
    let root = small.root;
    small.batch.create_group(strip, Some(root), ZOrder::Top);
    small.batch.set_axis(strip, Some(Axis::Horizontal));
    small.batch.set_size(strip, Size { w: 1.0e6, h: 10.0 });
    let columns = (0..count)
        .map(|index| small.fill(strip, index as f64 * 10.0, 10.0))
        .collect();
    small.apply();
    (strip, columns)
}

/// The visits a walk of a strip whose view shows about ten columns may make: the root, the strip,
/// what shows, a column each side, and the reach back by the longest.
const STRIP_VISITS: usize = 16;

#[test]
fn an_ordered_strip_finds_its_first_visible_column_by_binary_search() {
    let mut small = Small::new();
    let (strip, columns) = strip(&mut small, 10_000);
    small.batch.set_position(
        strip,
        Point {
            x: -50_000.0,
            y: 0.0,
        },
    );
    small.apply();
    let (drawn, visited) = small.latch();
    let mut drawn = drawn;
    drawn.sort_by_key(|node| columns.iter().position(|column| column == node));
    assert_eq!(drawn, columns[5_000..5_010].to_vec());
    assert!(visited <= STRIP_VISITS, "{visited} nodes visited");
}

#[test]
fn a_column_moved_along_the_strip_is_found_at_its_new_place() {
    let mut small = Small::new();
    let (strip, columns) = strip(&mut small, 2_000);
    small.batch.set_position(
        strip,
        Point {
            x: -10_000.0,
            y: 0.0,
        },
    );
    // Column 3 moves into the view, among columns 1,000 to 1,009.
    small.batch.set_position(
        columns[3],
        Point {
            x: 10_045.0,
            y: 0.0,
        },
    );
    small.apply();
    let (drawn, visited) = small.latch();
    assert!(drawn.contains(&columns[3]));
    assert_eq!(drawn.len(), 11);
    assert!(visited <= STRIP_VISITS + 1, "{visited} nodes visited");
    // It is drawn in order of position: after column 1,004, in front of it.
    let at = |node| drawn.iter().position(|drawn| *drawn == node);
    assert!(at(columns[3]) > at(columns[1_004]));
    assert!(at(columns[3]) < at(columns[1_005]));
}

#[test]
fn a_window_whose_offset_animates_past_its_neighbour_stays_found() {
    let mut small = Small::new();
    let (strip, columns) = strip(&mut small, 1_000);
    small.batch.set_position(
        strip,
        Point {
            x: -5_000.0,
            y: 0.0,
        },
    );
    small.apply();
    for step in 0..=30 {
        // Column 505 slides right, one unit a frame, past 506 and 507.
        small.batch.set_position(
            columns[505],
            Point {
                x: 5_050.0 + f64::from(step),
                y: 0.0,
            },
        );
        small.apply();
        let (drawn, visited) = small.latch();
        for column in &columns[500..510] {
            assert!(
                drawn.contains(column),
                "step {step}: a visible column was not drawn"
            );
        }
        assert!(
            visited <= STRIP_VISITS + 1,
            "step {step}: {visited} nodes visited"
        );
    }
}

#[test]
fn a_column_added_in_the_middle_of_the_strip_is_found() {
    let mut small = Small::new();
    let (strip, columns) = strip(&mut small, 1_000);
    small.batch.set_position(
        strip,
        Point {
            x: -3_000.0,
            y: 0.0,
        },
    );
    small.apply();
    let added = small.fill(strip, 3_045.0, 5.0);
    small.apply();
    let (drawn, visited) = small.latch();
    assert!(drawn.contains(&added));
    assert!(drawn.contains(&columns[304]));
    assert!(visited <= STRIP_VISITS + 1, "{visited} nodes visited");
}

// ----- A view's configuration changed in place, and the lock's mark refused -----

impl Small {
    /// Configures the view with `change` applied to its configuration.
    fn configure(&mut self, change: impl FnOnce(&mut ViewConfig)) {
        let mut config = *self.scene.view_config(self.view).expect("the view");
        change(&mut config);
        self.scene
            .configure_view(self.view, config)
            .expect("a valid configuration");
    }

    /// Moves `fill` to `x` and latches: a list, or `Busy` when the view has its frames out.
    fn move_and_latch(&mut self, fill: NodeId, x: f64) -> Latch {
        self.batch.set_position(fill, Point { x, y: 0.0 });
        self.apply();
        self.scene
            .latch(self.view, FrameId(1), &mut self.effects)
            .expect("the view")
    }

    fn pool_len(&self) -> usize {
        self.scene
            .views
            .get(self.view.slot as usize)
            .and_then(|place| place.view.as_ref())
            .map_or(0, |view| view.pool.len())
    }
}

fn list_of(latch: Latch) -> crate::RenderList {
    match latch {
        Latch::List(list) => list,
        other => panic!("expected a list, got {other:?}"),
    }
}

/// Frames in flight lowered while two lists are out: both stay counted, so the view latches
/// nothing until both are back, and a list out returned still ends its buffers' uses. The pool
/// takes its new count of lists, its frames in flight plus one, at once: its last place, never
/// filled while a list is at home before it (ADR-0193), is at home.
#[test]
fn frames_in_flight_lowered_keep_the_lists_out_counted() {
    let mut small = Small::new();
    small.configure(|config| config.frames_in_flight = 2);
    assert_eq!(small.pool_len(), 3);
    let fill = small.fill(small.root, 0.0, 10.0);
    let surface = small.new_id();
    let root = small.root;
    small.batch.create_surface(surface, Some(root), ZOrder::Top);
    small.batch.set_size(surface, Size { w: 10.0, h: 10.0 });
    small.batch.set_position(surface, Point { x: 50.0, y: 0.0 });
    let buffer = BufferId(7);
    small.batch.set_buffer(
        surface,
        Some(NewBuffer {
            id: buffer,
            size: BufferSize {
                width: 10,
                height: 10,
            },
            bytes: 400,
        }),
        1,
        &[],
    );
    small.apply();
    let first = list_of(small.move_and_latch(fill, 1.0));
    let second = list_of(small.move_and_latch(fill, 2.0));
    small.configure(|config| config.frames_in_flight = 1);
    assert_eq!(small.pool_len(), 2);
    assert!(matches!(small.move_and_latch(fill, 3.0), Latch::Busy));
    small.scene.return_list(first, &mut small.effects);
    assert!(
        matches!(small.move_and_latch(fill, 4.0), Latch::Busy),
        "one list out, at one frame in flight"
    );
    // The surface goes: the list out still holds its buffer, released when it returns.
    small.batch.destroy(surface);
    small.apply();
    assert_eq!(small.scene.buffer_uses(buffer), 1);
    small.scene.return_list(second, &mut small.effects);
    assert_eq!(small.effects.released(), &[buffer]);
    let third = list_of(small.move_and_latch(fill, 5.0));
    small.scene.return_list(third, &mut small.effects);
    assert_eq!(small.pool_len(), 2);
}

/// A list out at a place past lowered frames in flight, which a pool that fills its last place
/// would have: the place stays, the list counted, until the list returns; then it goes.
#[test]
fn a_list_out_past_the_lowered_frames_in_flight_keeps_its_place_until_it_returns() {
    let mut small = Small::new();
    small.configure(|config| config.frames_in_flight = 2);
    let fill = small.fill(small.root, 0.0, 10.0);
    small.apply();
    // The renderer holds the pool's last list, as if the latch had filled it.
    let place = small.scene.view_place(small.view).expect("the view");
    let pool = &mut place.view.as_mut().expect("the view").pool;
    let Some(PoolSlot::Home(last)) = pool
        .get_mut(2)
        .map(|slot| std::mem::replace(slot, PoolSlot::Out))
    else {
        panic!("the pool's last list at home");
    };
    small.configure(|config| config.frames_in_flight = 1);
    assert_eq!(small.pool_len(), 3, "the place of the list out stays");
    assert!(matches!(small.move_and_latch(fill, 1.0), Latch::Busy));
    small.scene.return_list(last, &mut small.effects);
    assert_eq!(small.pool_len(), 2, "and goes with it");
    let list = list_of(small.move_and_latch(fill, 2.0));
    assert!(matches!(small.move_and_latch(fill, 3.0), Latch::Busy));
    small.scene.return_list(list, &mut small.effects);
}

/// Frames in flight raised while a list is out: the view latches one list more at once.
#[test]
fn frames_in_flight_raised_let_the_view_latch_one_list_more_at_once() {
    let mut small = Small::new();
    let fill = small.fill(small.root, 0.0, 10.0);
    small.apply();
    let first = list_of(small.move_and_latch(fill, 1.0));
    assert!(matches!(small.move_and_latch(fill, 2.0), Latch::Busy));
    small.configure(|config| config.frames_in_flight = 2);
    assert_eq!(small.pool_len(), 3);
    let second = list_of(small.move_and_latch(fill, 3.0));
    assert!(matches!(small.move_and_latch(fill, 4.0), Latch::Busy));
    small.scene.return_list(first, &mut small.effects);
    small.scene.return_list(second, &mut small.effects);
}

/// A list out when the view's final steps change keeps its own; it comes back, and latched again
/// takes the new ones.
#[test]
fn a_list_latched_again_after_the_steps_changed_takes_the_new_steps() {
    let mut small = Small::new();
    small.configure(|config| config.frames_in_flight = 2);
    let fill = small.fill(small.root, 0.0, 10.0);
    small.apply();
    let first = list_of(small.move_and_latch(fill, 1.0));
    let warm = FinalSteps {
        night_light: yuna_colour::steps::ChannelGains::new([1.0, 0.8, 0.6]),
        ..FinalSteps::NONE
    };
    small.configure(|config| config.steps = warm);
    assert_eq!(
        *first.steps(),
        FinalSteps::NONE,
        "a list out keeps its steps"
    );
    let second = list_of(small.move_and_latch(fill, 2.0));
    assert_eq!(*second.steps(), warm);
    assert_eq!(second.damage(1), crate::Damage::Whole, "drawn whole");
    small.scene.return_list(first, &mut small.effects);
    small.scene.return_list(second, &mut small.effects);
    // Every list of the pool has been out and back: each latched again takes the new steps.
    for x in 3..6 {
        let list = list_of(small.move_and_latch(fill, f64::from(x)));
        assert_eq!(*list.steps(), warm);
        small.scene.return_list(list, &mut small.effects);
    }
}

/// A view told to copy itself draws itself: its own last frame is not its image now.
#[test]
fn a_view_never_copies_itself() {
    let mut small = Small::new();
    let view = small.view;
    small.configure(|config| config.copies = Some(view));
    let fill = small.fill(small.root, 0.0, 10.0);
    small.apply();
    for x in 1..3 {
        let list = list_of(small.move_and_latch(fill, f64::from(x)));
        assert_eq!(list.copy_of(), None);
        small.scene.return_list(list, &mut small.effects);
    }
}

/// Only Yuna's nodes may be shown while locked, ids past a bound included: an id past Yuna's
/// bound is Yuna's, accepted and ignored; one past a client's is refused.
#[test]
fn an_id_past_a_bound_is_marked_shown_while_locked_only_if_it_is_yunas() {
    let mut scene = Scene::new(SceneId(1));
    let mut batch = Batch::new();
    let mut effects = Effects::new();
    for _ in 0..crate::YUNA_NODES {
        scene.new_node_id(Owner::Yuna);
    }
    let yunas = scene.new_node_id(Owner::Yuna);
    assert_eq!(scene.node_state(yunas), NodeState::Inert);
    batch.set_shown_locked(yunas, true);
    assert_eq!(scene.apply(&batch, &mut effects), Ok(()));
    batch.clear();
    let client = ClientId(9);
    for _ in 0..crate::NODES_PER_CLIENT {
        scene.new_node_id(Owner::Client(client));
    }
    let clients = scene.new_node_id(Owner::Client(client));
    assert_eq!(scene.node_state(clients), NodeState::Inert);
    batch.set_shown_locked(clients, false);
    assert_eq!(
        scene.apply(&batch, &mut effects),
        Err(crate::Refusal::NotYuna {
            index: 0,
            node: clients
        })
    );
}
