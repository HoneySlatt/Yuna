//! What the scene refuses, and the bounds it reached
//! ([ADR-0188](../../../docs/adr/0188-the-scenes-contract-recycled-lists-two-releases-refusal-and-its-bounds.md)).
//!
//! A refusal is a bug of the caller's: a batch with an invalid operation is refused whole and
//! nothing applies. A bound reached is load: the one node over it is inert and the rest applies.

use crate::NodeId;

/// Why a batch was refused, naming its first invalid operation by its index in the batch and the
/// node it acts on. Nothing of the batch applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The node, or another the operation names, was never handed out, or is stale: destroyed,
    /// before or earlier in the batch, itself or with a node above it. The other is the parent, or
    /// the window a snapshot freezes or a preview draws; `node` is then that one.
    UnknownNode {
        /// The operation's index.
        index: usize,
        /// The node unknown.
        node: NodeId,
    },
    /// The node, or another the operation names, as for [`Refusal::UnknownNode`], was handed out
    /// but not created yet.
    NotCreated {
        /// The operation's index.
        index: usize,
        /// The node not created.
        node: NodeId,
    },
    /// A creation names a node already created.
    AlreadyCreated {
        /// The operation's index.
        index: usize,
        /// The node.
        node: NodeId,
    },
    /// A move would put a node under itself or one of its descendants.
    Cycle {
        /// The operation's index.
        index: usize,
        /// The node moved.
        node: NodeId,
    },
    /// A node was put under a node that is not a group, or a snapshot or a preview names one as
    /// the window it draws.
    NotAGroup {
        /// The operation's index.
        index: usize,
        /// The node created or moved.
        node: NodeId,
        /// The node named that is not a group.
        named: NodeId,
    },
    /// The operation does not apply to the node's kind: a buffer on a fill, an axis on a surface.
    WrongKind {
        /// The operation's index.
        index: usize,
        /// The node.
        node: NodeId,
    },
    /// A value not finite, negative where it must not be, or out of its range: a position, a size,
    /// an opacity outside 0 to 1, a radius, a clip, an opaque rectangle, a colour, a source, a
    /// buffer's size or bytes.
    InvalidValue {
        /// The operation's index.
        index: usize,
        /// The node.
        node: NodeId,
    },
    /// A surface's new content does not have a generation greater than its last.
    StaleGeneration {
        /// The operation's index.
        index: usize,
        /// The surface.
        node: NodeId,
    },
    /// A client's node marked shown while the scene is locked: only Yuna's own nodes may be
    /// ([`Batch::set_shown_locked`](crate::Batch::set_shown_locked)).
    NotYuna {
        /// The operation's index.
        index: usize,
        /// The node.
        node: NodeId,
    },
}

impl Refusal {
    /// The index of the operation refused.
    pub fn index(&self) -> usize {
        match *self {
            Refusal::UnknownNode { index, .. }
            | Refusal::NotCreated { index, .. }
            | Refusal::AlreadyCreated { index, .. }
            | Refusal::Cycle { index, .. }
            | Refusal::NotAGroup { index, .. }
            | Refusal::WrongKind { index, .. }
            | Refusal::InvalidValue { index, .. }
            | Refusal::StaleGeneration { index, .. }
            | Refusal::NotYuna { index, .. } => index,
        }
    }
}

/// Why a view, or a view's new configuration, was refused
/// ([`Scene::add_view`](crate::Scene::add_view), [`Scene::configure_view`](crate::Scene::configure_view)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewRefusal {
    /// The scene holds [`VIEWS`](crate::VIEWS) views already.
    TooManyViews,
    /// Its root was never handed out, is stale, or is not created yet.
    UnknownRoot,
    /// Its origin is not finite.
    InvalidOrigin,
    /// A side of its size is 0, or past 2³⁰ pixels, the device limit: no output is that wide.
    InvalidSize,
    /// Its frames in flight are neither 1 nor 2.
    InvalidFramesInFlight,
    /// The view to configure is not there: never added, or removed
    /// ([`Scene::configure_view`](crate::Scene::configure_view)).
    UnknownView,
}

/// A view id that names no view: never given, or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownView;

/// A bound of the scene's, reached: each names its constant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Bound {
    /// [`CLIENT_NODES`](crate::CLIENT_NODES).
    ClientNodes,
    /// [`YUNA_NODES`](crate::YUNA_NODES).
    YunaNodes,
    /// [`NODES_PER_CLIENT`](crate::NODES_PER_CLIENT).
    NodesPerClient,
    /// [`GROUP_DEPTH`](crate::GROUP_DEPTH).
    GroupDepth,
    /// [`DESCRIPTIONS`](crate::DESCRIPTIONS).
    Descriptions,
    /// [`SNAPSHOTS`](crate::SNAPSHOTS), the clients' together or Yuna's own.
    Snapshots,
    /// [`SNAPSHOTS_PER_CLIENT`](crate::SNAPSHOTS_PER_CLIENT).
    SnapshotsPerClient,
    /// [`SNAPSHOT_NODES`](crate::SNAPSHOT_NODES), the clients' together or Yuna's own.
    SnapshotNodes,
    /// The budget the core gave
    /// ([`Scene::set_snapshot_budget`](crate::Scene::set_snapshot_budget)), the clients' together
    /// or Yuna's own.
    SnapshotBytes,
    /// One client's share of that budget, one part in
    /// [`SNAPSHOT_CLIENT_SHARE`](crate::SNAPSHOT_CLIENT_SHARE).
    SnapshotBytesPerClient,
}

/// A node made inert past a bound: its id stays valid, it is never drawn, and every later
/// operation on it is accepted and ignored until it is destroyed
/// ([ADR-0164](../../../docs/adr/0164-the-bounds-of-the-queue-and-the-surfaces-a-merge-at-32-inert-objects.md)),
/// but for those that shape the tree (its moves, a child created under it, its destruction) and
/// its content's generation, which apply as to any node, so that the tree is the one the batches
/// describe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inert {
    /// The node.
    pub node: NodeId,
    /// The bound it was past.
    pub bound: Bound,
}

/// What a node id names now ([`Scene::node_state`](crate::Scene::node_state)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeState {
    /// Nothing: never handed out, or destroyed.
    Unknown,
    /// Handed out, not created yet.
    Handed,
    /// A node of the tree.
    Live,
    /// A node made inert past a bound, or an id handed out past one, which names no slot. Never
    /// drawn; operations on it are accepted and ignored, but for a node's moves in the tree and
    /// its content's generation ([`Inert`]), and for the nodes created or moved under it, which
    /// hang there undrawn and go when it is destroyed.
    Inert,
}
