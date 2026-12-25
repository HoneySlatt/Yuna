//! Snapshots: what a window drew, frozen, and the count of what all of them hold against their
//! bounds
//! ([ADR-0198](../../../docs/adr/0198-snapshots-and-previews-previews-live-snapshots-bounded-in-screens.md),
//! [ADR-0202](../../../docs/adr/0202-snapshots-and-previews-as-built-a-frozen-copy-walked-as-its-window-yunas-own-bounds.md)).
//!
//! A snapshot is a copy of its window's group and of every node below it, which the latch walks
//! with the arithmetic it walks the live tree with: that is what makes it draw its window exactly
//! at any scale, its corners and edges rounded from one another as the window's were.

use rustc_hash::FxHashMap;
use yuna_types::ClientId;

use crate::nodes::{Children, Group, Kind, Node, NodeStore, UploadHistory};
use crate::{
    Bound, NodeId, Owner, SNAPSHOT_CLIENT_SHARE, SNAPSHOT_NODES, SNAPSHOTS, SNAPSHOTS_PER_CLIENT,
};

/// What a snapshot holds.
#[derive(Debug, Clone, Default)]
pub(crate) struct Snapshot {
    /// The group frozen, then every node below it, each after its parent. In a frozen group, a
    /// child or a root is an index here, not a slot of the store. Empty when no output could draw
    /// the group.
    pub(crate) nodes: Vec<FrozenNode>,
    /// The slots of the buffers it references, each once: what it counts in [`Snapshots`].
    pub(crate) buffers: Vec<u32>,
}

/// A node as a snapshot froze it.
#[derive(Debug, Clone)]
pub(crate) struct FrozenNode {
    /// The node it was: what its entries name, stale once that node is destroyed.
    pub(crate) id: NodeId,
    pub(crate) node: Node,
}

impl Snapshot {
    /// Freezes the group `window` and what lies below it, but for the snapshots and previews
    /// there; `None` if that is more than `room` nodes. The marks above the group go to its own, so
    /// that they cover it still. It takes no use of what the nodes hold.
    pub(crate) fn of(store: &NodeStore, window: NodeId, room: usize) -> Option<Snapshot> {
        let (Some(group), Some(above)) = (store.node(window), store.above(window)) else {
            return Some(Snapshot::default());
        };
        if group.inert {
            return Some(Snapshot::default());
        }
        let mut nodes = vec![FrozenNode {
            id: window,
            node: frozen(group),
        }];
        // Each group reached gives its children to the end of the list, and takes their indices.
        let mut at = 0;
        while let Some(parent) = nodes.get(at).map(|frozen| frozen.id) {
            if nodes.len() > room {
                return None;
            }
            // An inert group's children are never drawn.
            if let Some(live) = store.node(parent).filter(|live| !live.inert)
                && let Some(group) = live.kind.group()
            {
                let mut children = Children::default();
                let mut root = None;
                for &child in &group.children {
                    let Some(live) = store.at(child) else {
                        continue;
                    };
                    if matches!(live.kind, Kind::Snapshot(_) | Kind::Preview(_)) {
                        continue;
                    }
                    // At most SNAPSHOT_NODES and one group's children past it.
                    let index = u32::try_from(nodes.len()).unwrap_or(u32::MAX);
                    children.push(index);
                    if group.root == Some(child) {
                        root = Some(index);
                    }
                    nodes.push(FrozenNode {
                        id: store.id_at(child),
                        node: frozen(live),
                    });
                }
                if let Some(Kind::Group(group)) = nodes.get_mut(at).map(|held| &mut held.node.kind)
                {
                    group.children = children;
                    group.root = root;
                }
            }
            at += 1;
        }
        if let Some(group) = nodes.first_mut() {
            group.node.marks = group.node.marks.with(above, true);
        }
        let mut buffers: Vec<u32> = nodes
            .iter()
            .filter_map(|frozen| frozen.node.kind.buffer_slot())
            .collect();
        buffers.sort_unstable();
        buffers.dedup();
        // Kept as long as an effect lasts, or a window's owner forgets it: no larger than it needs.
        nodes.shrink_to_fit();
        buffers.shrink_to_fit();
        Some(Snapshot { nodes, buffers })
    }
}

/// `node` as a snapshot keeps it: a group without its children yet, a surface without the history
/// of its content, which never changes again.
fn frozen(node: &Node) -> Node {
    let kind = match &node.kind {
        Kind::Group(group) => Kind::Group(Group {
            radius: group.radius,
            children: Children::default(),
            axis: group.axis,
            root: None,
            longest: group.longest,
            at_longest: group.at_longest,
        }),
        Kind::Surface(surface) => Kind::Surface(crate::nodes::Surface {
            drawing: surface.drawing.clone(),
            history: UploadHistory::default(),
            ..*surface
        }),
        other => other.clone(),
    };
    Node {
        parent: None,
        kind,
        ..*node
    }
}

/// What some snapshots hold together: how many they are, the nodes they froze, and the bytes of
/// the distinct buffers they reference
/// ([`Scene::client_snapshots`](crate::Scene::client_snapshots)).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SnapshotLoad {
    /// The snapshots, those inert left out: they hold nothing.
    pub snapshots: usize,
    /// The nodes frozen in them, groups included.
    pub nodes: usize,
    /// The bytes of the buffers they reference, each buffer once, whatever else uses it.
    pub bytes: u64,
}

/// What some snapshots hold together, and each buffer they reference.
#[derive(Debug, Default)]
struct Tally {
    load: SnapshotLoad,
    /// By slot of the scene's table of buffers: how many of the snapshots reference it, and its
    /// bytes.
    buffers: FxHashMap<u32, (u32, u64)>,
}

impl Tally {
    /// Whether `buffers`, each a slot and its bytes, take its bytes past `budget`.
    fn passes(&self, buffers: impl Iterator<Item = (u32, u64)>, budget: u64) -> bool {
        buffers
            .filter(|(slot, _)| !self.buffers.contains_key(slot))
            .try_fold(self.load.bytes, |sum, (_, bytes)| sum.checked_add(bytes))
            .is_none_or(|sum| sum > budget)
    }

    fn add(&mut self, nodes: usize, buffers: impl Iterator<Item = (u32, u64)>) {
        self.load.snapshots += 1;
        self.load.nodes += nodes;
        for (slot, bytes) in buffers {
            let held = self.buffers.entry(slot).or_insert((0, bytes));
            if held.0 == 0 {
                // Within the budget checked before, so without overflow.
                self.load.bytes += bytes;
            }
            held.0 += 1;
        }
    }

    fn remove(&mut self, nodes: usize, buffers: &[u32]) {
        self.load.snapshots = self.load.snapshots.saturating_sub(1);
        self.load.nodes = self.load.nodes.saturating_sub(nodes);
        for slot in buffers {
            if let Some((snapshots, bytes)) = self.buffers.get_mut(slot) {
                *snapshots -= 1;
                if *snapshots == 0 {
                    self.load.bytes = self.load.bytes.saturating_sub(*bytes);
                    self.buffers.remove(slot);
                }
            }
        }
    }
}

/// What the scene's snapshots hold, against their bounds: the clients' together and each client's,
/// and Yuna's own apart.
#[derive(Debug, Default)]
pub(crate) struct Snapshots {
    /// The bytes the clients' may reference together, and Yuna's own; none before the core gives
    /// it.
    pub(crate) budget: u64,
    clients: Tally,
    yuna: Tally,
    per_client: FxHashMap<ClientId, Tally>,
}

impl Snapshots {
    /// How many nodes one snapshot more of `owner` may freeze, or the bound on the count of
    /// snapshots it would pass.
    pub(crate) fn room(&self, owner: Owner) -> Result<usize, Bound> {
        let together = self.together(owner);
        if together.load.snapshots >= SNAPSHOTS {
            return Err(Bound::Snapshots);
        }
        if self.load_of(owner).snapshots >= SNAPSHOTS_PER_CLIENT && owner != Owner::Yuna {
            return Err(Bound::SnapshotsPerClient);
        }
        Ok(SNAPSHOT_NODES.saturating_sub(together.load.nodes))
    }

    /// Counts `snapshot`, of `owner`, whose nodes fit in [`Snapshots::room`], `bytes` giving each
    /// buffer's by its slot; or the bound its bytes would pass, counting nothing.
    pub(crate) fn add(
        &mut self,
        owner: Owner,
        snapshot: &Snapshot,
        bytes: impl Fn(u32) -> u64,
    ) -> Result<(), Bound> {
        let buffers = || snapshot.buffers.iter().map(|&slot| (slot, bytes(slot)));
        if self.together(owner).passes(buffers(), self.budget) {
            return Err(Bound::SnapshotBytes);
        }
        let nodes = snapshot.nodes.len();
        match owner {
            Owner::Yuna => self.yuna.add(nodes, buffers()),
            Owner::Client(client) => {
                let share = self.budget / SNAPSHOT_CLIENT_SHARE;
                let empty = Tally::default();
                let own = self.per_client.get(&client).unwrap_or(&empty);
                if own.passes(buffers(), share) {
                    return Err(Bound::SnapshotBytesPerClient);
                }
                self.clients.add(nodes, buffers());
                self.per_client
                    .entry(client)
                    .or_default()
                    .add(nodes, buffers());
            }
        }
        Ok(())
    }

    /// Uncounts `snapshot`, of `owner`, which ends.
    pub(crate) fn remove(&mut self, owner: Owner, snapshot: &Snapshot) {
        let nodes = snapshot.nodes.len();
        match owner {
            Owner::Yuna => self.yuna.remove(nodes, &snapshot.buffers),
            Owner::Client(client) => {
                self.clients.remove(nodes, &snapshot.buffers);
                if let Some(own) = self.per_client.get_mut(&client) {
                    own.remove(nodes, &snapshot.buffers);
                    if own.load.snapshots == 0 {
                        self.per_client.remove(&client);
                    }
                }
            }
        }
    }

    /// What a snapshot of `owner` counts against with others': every client's, or Yuna's own.
    fn together(&self, owner: Owner) -> &Tally {
        match owner {
            Owner::Yuna => &self.yuna,
            Owner::Client(_) => &self.clients,
        }
    }

    /// What every client's hold together.
    pub(crate) fn clients(&self) -> SnapshotLoad {
        self.clients.load
    }

    /// What `owner`'s hold.
    pub(crate) fn load_of(&self, owner: Owner) -> SnapshotLoad {
        match owner {
            Owner::Yuna => self.yuna.load,
            Owner::Client(client) => self
                .per_client
                .get(&client)
                .map_or(SnapshotLoad::default(), |own| own.load),
        }
    }
}
