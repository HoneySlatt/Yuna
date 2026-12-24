//! The scene: its nodes, tables and views, and the calls that are neither a batch nor a latch.

use yuna_types::BufferId;

use crate::apply::Checking;
use crate::latch::LatchScratch;
use crate::list::RenderList;
use crate::nodes::{NodeStore, Parent, SlotState};
use crate::snapshots::{SnapshotLoad, Snapshots};
use crate::tables::{Buffers, Descriptions};
use crate::view::{PoolSlot, View, ViewConfig};
use crate::{Effects, NodeId, NodeState, Owner, SceneId, UnknownView, VIEWS, ViewId, ViewRefusal};

/// Yuna's retained scene: a tree of nodes changed by batches, drawn by views that each latch a
/// render list per frame (the crate's documentation says what it promises).
#[derive(Debug)]
pub struct Scene {
    /// Its name, which every list it latches carries.
    pub(crate) id: SceneId,
    pub(crate) nodes: NodeStore,
    pub(crate) buffers: Buffers,
    pub(crate) descriptions: Descriptions,
    /// What the snapshots hold, against their bounds.
    pub(crate) snapshots: Snapshots,
    pub(crate) views: Vec<ViewSlot>,
    /// Moves on at every batch that applies: a view latched at the current one has nothing new.
    pub(crate) revision: u64,
    /// Whether the scene is locked: every view draws only what the lock shows
    /// ([`Batch::set_locked`](crate::Batch::set_locked)).
    pub(crate) locked: bool,
    /// The last stamp given to a node moved in the tree.
    pub(crate) stamps: u64,
    pub(crate) checking: Checking,
    pub(crate) scratch: LatchScratch,
}

/// A place for a view: its generation, so that a removed view's id is stale, and the view.
#[derive(Debug)]
pub(crate) struct ViewSlot {
    pub(crate) generation: u32,
    pub(crate) view: Option<View>,
}

impl Scene {
    /// An empty scene, with no node and no view, named `id`: one no other scene of the process
    /// takes, as the caller counts them. Its lists carry it, so that a list returned to a scene it
    /// does not come from ends no use there.
    pub fn new(id: SceneId) -> Scene {
        Scene {
            id,
            nodes: NodeStore::default(),
            buffers: Buffers::default(),
            descriptions: Descriptions::default(),
            snapshots: Snapshots::default(),
            views: Vec::new(),
            revision: 0,
            locked: false,
            stamps: 0,
            checking: Checking::default(),
            scratch: LatchScratch::default(),
        }
    }

    /// A new id for a node of `owner`, for a batch to create. It is counted against its owner's
    /// bounds from now until it is destroyed, created or not. Past [`CLIENT_NODES`](crate::CLIENT_NODES),
    /// the client's [`NODES_PER_CLIENT`](crate::NODES_PER_CLIENT) or [`YUNA_NODES`](crate::YUNA_NODES),
    /// it is inert for its life: it names no slot, every operation on it is accepted and ignored,
    /// and its creation is reported in [`Effects::inert`]. But a node created or moved under it
    /// hangs there, undrawn, and goes when it is destroyed, so that the tree is the one the
    /// batches describe. Within the batch that destroys it, it is unknown after, as any destroyed
    /// node is; holding nothing, it cannot tell it is stale in a later batch, where operations on
    /// it are accepted and ignored again.
    pub fn new_node_id(&mut self, owner: Owner) -> NodeId {
        self.nodes.hand_out(owner)
    }

    /// What `node` names now.
    pub fn node_state(&self, node: NodeId) -> NodeState {
        if node.slotless_bound().is_some() {
            return NodeState::Inert;
        }
        match self.nodes.slot(node).map(|slot| &slot.state) {
            Some(SlotState::Handed(_)) => NodeState::Handed,
            Some(SlotState::Created(created)) if created.inert => NodeState::Inert,
            Some(SlotState::Created(_)) => NodeState::Live,
            _ => NodeState::Unknown,
        }
    }

    /// The parent of `node`, if it is created and has one: a group, or an id handed out past a
    /// bound.
    pub fn parent(&self, node: NodeId) -> Option<NodeId> {
        match self.nodes.node(node)?.parent? {
            Parent::Slot(parent) => Some(self.nodes.id_at(parent)),
            Parent::Slotless(parent) => Some(parent),
        }
    }

    /// The children of `node`, back to front, if it is a group; what hangs under it, in no
    /// order, if it is an id handed out past a bound.
    pub fn children(&self, node: NodeId) -> impl Iterator<Item = NodeId> + '_ {
        let hung = if node.slotless_bound().is_some() {
            self.nodes.hung(node)
        } else {
            &[]
        };
        self.nodes
            .node(node)
            .and_then(|node| node.kind.group())
            .into_iter()
            .flat_map(|group| group.children.iter())
            .chain(hung)
            .map(|&slot| self.nodes.id_at(slot))
    }

    /// The ids of `owner` handed out and not destroyed, created or not.
    pub fn nodes_of(&self, owner: Owner) -> usize {
        self.nodes.count_of(owner)
    }

    /// The ids of every client handed out and not destroyed.
    pub fn client_nodes(&self) -> usize {
        self.nodes.client_total()
    }

    /// Sets the bytes of buffers the clients' snapshots may reference together, one client's at
    /// most a quarter of it ([`SNAPSHOT_CLIENT_SHARE`](crate::SNAPSHOT_CLIENT_SHARE)), and Yuna's
    /// own as many, counted apart: [`snapshot_budget`](crate::snapshot_budget) of every output's
    /// pixels, set again whenever they change. Zero until it is set: every snapshot that
    /// references a buffer is then inert. Lowered below what the snapshots hold, it ends none of
    /// them; a new one is inert until enough have ended.
    pub fn set_snapshot_budget(&mut self, bytes: u64) {
        self.snapshots.budget = bytes;
    }

    /// What every client's snapshots hold together: what their bounds count
    /// ([`SNAPSHOTS`](crate::SNAPSHOTS), [`SNAPSHOT_NODES`](crate::SNAPSHOT_NODES), the budget
    /// of bytes). It is back to nothing once they are all destroyed.
    pub fn client_snapshots(&self) -> SnapshotLoad {
        self.snapshots.clients()
    }

    /// What `owner`'s snapshots hold.
    pub fn snapshots_of(&self, owner: Owner) -> SnapshotLoad {
        self.snapshots.load_of(owner)
    }

    /// The uses the scene holds of `buffer`: one while a surface shows it, one for each surface a
    /// snapshot froze showing it, and one for each entry of a list out that draws it.
    pub fn buffer_uses(&self, buffer: BufferId) -> u32 {
        self.buffers.uses(buffer)
    }

    /// The distinct colour descriptions the nodes use, each held once in the scene's table.
    pub fn descriptions_in_use(&self) -> usize {
        self.descriptions.len()
    }

    /// The views of the scene.
    pub fn view_count(&self) -> usize {
        self.views.iter().filter(|slot| slot.view.is_some()).count()
    }

    /// Adds a view. Its first list draws it whole.
    pub fn add_view(&mut self, config: ViewConfig) -> Result<ViewId, ViewRefusal> {
        if self.view_count() >= VIEWS {
            return Err(ViewRefusal::TooManyViews);
        }
        self.check_view_config(&config)?;
        let slot = match self.views.iter().position(|slot| slot.view.is_none()) {
            Some(slot) => slot,
            None => {
                self.views.push(ViewSlot {
                    generation: 0,
                    view: None,
                });
                self.views.len() - 1
            }
        };
        let Some(place) = self.views.get_mut(slot) else {
            return Err(ViewRefusal::TooManyViews);
        };
        let id = ViewId {
            // At most VIEWS places.
            slot: u32::try_from(slot).unwrap_or(u32::MAX),
            generation: place.generation,
        };
        place.view = Some(View::new(self.id, id, config));
        Ok(id)
    }

    /// Changes a view's configuration, checked as [`Scene::add_view`] checks it; a configuration
    /// refused, or a view not there ([`ViewRefusal::UnknownView`]), leaves every view as it was.
    /// A change of its scale, transform, size, final steps or target draws its next list whole,
    /// as a first list; a change of its root, origin, filter or source to copy is found by
    /// comparison, as any change of what it shows. Either way its next latch walks.
    ///
    /// A change of its frames in flight holds from its next latch, and its lists out stay
    /// counted: it latches once fewer than its new frames in flight are out. Its pool takes the
    /// new count of lists, its frames in flight plus one: a list added at once, or one dropped,
    /// at once if it is at home, else when the renderer returns it, which still ends its uses.
    ///
    /// Its lists out keep what they were latched with: their size, final steps and target.
    pub fn configure_view(&mut self, view: ViewId, config: ViewConfig) -> Result<(), ViewRefusal> {
        if self.view_place(view).is_none() {
            return Err(ViewRefusal::UnknownView);
        }
        self.check_view_config(&config)?;
        let scene = self.id;
        let Some(place) = self.view_place(view).and_then(|place| place.view.as_mut()) else {
            return Err(ViewRefusal::UnknownView);
        };
        place.configure(scene, view, config);
        Ok(())
    }

    /// Checks a view's configuration, as [`Scene::add_view`] and [`Scene::configure_view`] take
    /// it.
    fn check_view_config(&self, config: &ViewConfig) -> Result<(), ViewRefusal> {
        if !matches!(
            self.node_state(config.root),
            NodeState::Live | NodeState::Inert
        ) {
            return Err(ViewRefusal::UnknownRoot);
        }
        if !(config.origin.x.is_finite() && config.origin.y.is_finite()) {
            return Err(ViewRefusal::InvalidOrigin);
        }
        // Device coordinates are cut to the device limit from the view's corner: a view past it
        // would cut entries inside itself (ADR-0193).
        let side_fits = |side: u32| side > 0 && i64::from(side) <= crate::region::DEVICE_LIMIT;
        if !(side_fits(config.width) && side_fits(config.height)) {
            return Err(ViewRefusal::InvalidSize);
        }
        if !(1..=crate::FRAMES_IN_FLIGHT).contains(&config.frames_in_flight) {
            return Err(ViewRefusal::InvalidFramesInFlight);
        }
        Ok(())
    }

    /// Has the next latch of `view` give a list drawn whole, whether what it shows changed or not:
    /// what holds the view's image lost it, a new buffer or a drawing that failed. Its lists' ages
    /// start again from that list, as from a first one.
    pub fn draw_whole(&mut self, view: ViewId) -> Result<(), UnknownView> {
        let place = self.view_place(view).ok_or(UnknownView)?;
        if let Some(view) = &mut place.view {
            view.draw_whole();
        }
        Ok(())
    }

    /// Removes a view: an output turned off. Its lists at home go; those out stay counted until
    /// the renderer returns them, which still releases their buffers.
    pub fn remove_view(&mut self, view: ViewId) -> Result<(), UnknownView> {
        let place = self.view_place(view).ok_or(UnknownView)?;
        place.view = None;
        place.generation = place.generation.wrapping_add(1);
        Ok(())
    }

    /// The view `view` names, if any.
    pub(crate) fn view_place(&mut self, view: ViewId) -> Option<&mut ViewSlot> {
        self.views
            .get_mut(view.slot as usize)
            .filter(|place| place.generation == view.generation && place.view.is_some())
    }

    /// The configuration of `view`, if it exists.
    pub fn view_config(&self, view: ViewId) -> Option<&ViewConfig> {
        let place = self.views.get(view.slot as usize)?;
        if place.generation != view.generation {
            return None;
        }
        place.view.as_ref().map(|view| &view.config)
    }

    /// The lists of `view` out with the renderer.
    pub fn lists_out(&self, view: ViewId) -> Option<usize> {
        let place = self.views.get(view.slot as usize)?;
        if place.generation != view.generation {
            return None;
        }
        place.view.as_ref().map(View::lists_out)
    }

    /// Takes back a list the renderer is done with, once the GPU has read it: each use it held of
    /// a buffer ends, and every buffer whose last use that was is listed in `effects`. The list
    /// goes back to its view's pool; if its view was removed, it is dropped. After a GPU reset,
    /// the renderer returns every list it holds, one call each.
    ///
    /// A list of another scene, which carries another [`SceneId`], is dropped and ends no use
    /// here; its own scene still counts it out, its view busy while it was its last, and its
    /// buffers held: returning a list to the wrong scene is the caller's bug, which nothing
    /// mends. A list is returned once: this call takes it.
    ///
    /// ```compile_fail
    /// # use yuna_scene::{Effects, RenderList, Scene};
    /// fn return_twice(scene: &mut Scene, list: RenderList, effects: &mut Effects) {
    ///     scene.return_list(list, effects);
    ///     scene.return_list(list, effects); // `list` was moved: this does not compile.
    /// }
    /// ```
    pub fn return_list(&mut self, list: RenderList, effects: &mut Effects) {
        effects.clear();
        if list.data.scene != self.id {
            return;
        }
        // A list of this scene comes back once, since this call takes it: its uses end now.
        end_uses(&mut self.buffers, &list);
        let waiting = self
            .views
            .get_mut(list.data.view.slot as usize)
            .filter(|place| place.generation == list.data.view.generation)
            .and_then(|place| place.view.as_mut())
            .filter(|view| matches!(view.pool.get(list.data.pool_index), Some(PoolSlot::Out)));
        if let Some(view) = waiting {
            view.put_home(list);
        }
        self.buffers.flush(effects);
    }
}

/// Ends the uses `list`'s entries hold of their buffers.
fn end_uses(buffers: &mut Buffers, list: &RenderList) {
    for entry in &list.data.entries {
        if let (Some(slot), crate::Content::Buffer { buffer, .. }) =
            (entry.buffer_slot, entry.content)
        {
            buffers.end_use(slot, buffer);
        }
    }
}
