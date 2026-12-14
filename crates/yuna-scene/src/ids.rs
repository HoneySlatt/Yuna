//! The names the scene hands out (its nodes', its views', and its colour descriptions' indices),
//! and the scene's own, which its caller gives it.

use yuna_types::ClientId;

/// A node of the scene: a slot of the scene's store and the slot's generation, so that the id of
/// a destroyed node is stale and never names another.
///
/// The scene hands ids out ([`Scene::new_node_id`](crate::Scene::new_node_id)) before a batch
/// creates the nodes, so that one batch can create a group and its children. An id handed out
/// while its owner's bound was reached names no slot: it is inert for its life
/// ([`NodeState::Inert`](crate::NodeState::Inert)), and what a batch hangs under it goes when it
/// is destroyed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId {
    pub(crate) slot: u32,
    pub(crate) generation: u32,
}

/// The first of the slot numbers that name no slot: an id handed out past a bound. The three
/// values from it tell which bound it was past. A real slot never reaches them: the store holds
/// at most `CLIENT_NODES + YUNA_NODES` slots, and as many more as it has retired.
const SLOTLESS: u32 = u32::MAX - 2;

impl NodeId {
    /// An id handed out past `bound`, numbered by `sequence`: it names no slot.
    pub(crate) fn slotless(bound: crate::Bound, sequence: u32) -> NodeId {
        let code = match bound {
            crate::Bound::YunaNodes => 1,
            crate::Bound::NodesPerClient => 2,
            _ => 0,
        };
        NodeId {
            slot: SLOTLESS + code,
            generation: sequence,
        }
    }

    /// The bound an id that names no slot was handed out past, or `None` for an id with a slot.
    pub(crate) fn slotless_bound(self) -> Option<crate::Bound> {
        match self.slot.checked_sub(SLOTLESS)? {
            0 => Some(crate::Bound::ClientNodes),
            1 => Some(crate::Bound::YunaNodes),
            _ => Some(crate::Bound::NodesPerClient),
        }
    }

    /// The slot it names, as an index, if it names one.
    pub(crate) fn index(self) -> Option<usize> {
        (self.slot < SLOTLESS).then_some(self.slot as usize)
    }
}

/// Who a node belongs to: what its bound counts against.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Owner {
    /// A client's: counted in [`CLIENT_NODES`](crate::CLIENT_NODES) and its own
    /// [`NODES_PER_CLIENT`](crate::NODES_PER_CLIENT).
    Client(ClientId),
    /// Yuna's own, the lock, the cursors, drag icons and uwui: counted in
    /// [`YUNA_NODES`](crate::YUNA_NODES), which no client takes.
    Yuna,
}

/// A scene's name among the scenes of a process, which the caller gives it
/// ([`Scene::new`](crate::Scene::new)): no two scenes of a process take the same. Each render list
/// carries its scene's, so that a list returned to another scene ends no use there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SceneId(pub u64);

/// A view of the scene: a slot and its generation, so that a removed view's id is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId {
    pub(crate) slot: u32,
    pub(crate) generation: u32,
}

/// A colour description's place in the scene's interned table
/// ([ADR-0186](../../../docs/adr/0186-yuna-colour-made-at-m2-7a-descriptions-and-the-final-steps-shape.md)).
/// A render list carries the table as it was at its latch: the renderer reads a description by
/// its index there ([`RenderList::description`](crate::RenderList::description)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DescriptionIndex(pub(crate) u16);

impl DescriptionIndex {
    /// The index, from 0 to [`DESCRIPTIONS`](crate::DESCRIPTIONS) − 1.
    pub fn get(self) -> usize {
        usize::from(self.0)
    }
}
