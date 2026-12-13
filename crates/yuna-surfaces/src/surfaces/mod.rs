//! The store and its inputs: each surface's records, its queue of content updates and its place
//! in its tree.
//!
//! The graph's rules live in the child modules: `graph` finds and applies what is free, `sync`
//! keeps each surface's effective sync and turns sync updates into desync ones as the text asks,
//! `merge` merges at the bound, and `transaction` keeps the transaction in flight.
//!
//! # How the graph is held
//!
//! Each surface's queue holds its waiting updates in order. An update knows the updates it
//! depends on in its children's queues (`children`), and the one update of a parent that depends
//! on it, if it is a sync update another took (`dependent`); the dependency on the update in front
//! of it is the queue's order. An update is named by its surface and number, and both ends of an
//! edge stay exact: a merged update keeps its number, and an edge is removed when its target
//! applies in another graph or is dropped, so that it never names an update that no longer waits,
//! nor one a later surface of the same id made. Walks mark the surfaces they meet with an epoch,
//! so that each is linear in what it visits and needs no set of its own.
//!
//! After each input, nothing that could apply waits: the surfaces whose graphs the input may have
//! changed go to a worklist, taken by increasing id, so that the order of batches is the same
//! whatever order the input met them in. The members of the transaction in flight met there are
//! checked again for readiness as the input finishes, and no other member is.

mod graph;
mod merge;
mod sync;
mod transaction;

use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BinaryHeap, VecDeque};
use std::time::Duration;

use rustc_hash::{FxHashMap, FxHashSet};
use yuna_types::{ClientId, SurfaceId};

use crate::{
    Bound, Commit, Constraint, Effects, QUEUE_PER_SURFACE, Refusal, SUBSURFACE_DEPTH,
    SUBSURFACES_PER_WINDOW, SURFACES_PER_CLIENT, SurfaceState, Token, TransactionId, UpdateNumber,
};

use transaction::{Membership, Transaction};

/// Spare lists of updates kept for reuse, at most. Enough for the updates in flight at once on a
/// busy desktop, a few for each of tens of surfaces, to reuse their lists without allocating; past
/// it, the lists a burst freed go back to the allocator.
const SPARE_LISTS: usize = 256;

/// The queue of commits and the surfaces' store: wayland 1.26's content-update graph over every
/// surface, and the core's record `R` of each, pending, one per waiting update, and current. See
/// the crate's documentation for what it promises.
///
/// Every input takes the [`Effects`] the core reuses, clears it, and writes there what it caused.
/// An input naming a surface the store does not hold (never made, inert, or destroyed) changes
/// nothing of that surface and says so by its return value; an input that carries the time
/// still finishes a transaction whose deadline it passed.
#[derive(Debug)]
pub struct Surfaces<R: SurfaceState> {
    surfaces: FxHashMap<SurfaceId, Surface<R>>,
    /// The surfaces each client holds in the store, so that a client gone costs its own surfaces,
    /// never the store. A client holding none has no entry.
    clients: FxHashMap<ClientId, FxHashSet<SurfaceId>>,
    /// The update holding each token not cleared.
    tokens: FxHashMap<Token, UpdateRef>,
    /// The transaction in flight.
    transaction: Option<Transaction>,
    /// Its members, in the order the core listed them, each once.
    members: Vec<SurfaceId>,
    /// How many of its members it waits for are not ready (`Membership::Waiting`): it finishes
    /// when none is left.
    members_not_ready: usize,
    /// The members it waits for whose readiness the input may have changed, each once
    /// (`Surface::listed_for_recheck`): checked again as the input finishes, so that an input
    /// costs the members it touched, never every member. Empty between inputs.
    members_to_recheck: Vec<SurfaceId>,
    /// The next transaction's id.
    next_transaction: u64,
    /// The last walk's mark; each walk takes a new one.
    epoch: u64,
    /// Lists of applied or dropped updates, emptied, for new updates to reuse.
    spare_lists: Vec<UpdateLists>,
    /// The surfaces whose graphs the input may have changed, taken by increasing id. Empty
    /// between inputs.
    worklist: BinaryHeap<Reverse<SurfaceId>>,
    /// The updates of the dropped ones' edges, for the rule after a drop (`follow_drops`) to walk
    /// down from. Empty between inputs.
    dropped_edges: Vec<UpdateRef>,
    // Scratch: each list below is emptied when a function starts using it, holds nothing that
    // matters between calls, and is kept only so that its capacity is reused and an input
    // allocates nothing in a steady state.
    /// A walk's updates still to visit (`walk_down`, `walk_up`).
    walk: Vec<UpdateRef>,
    /// The surfaces a walk down met, in the order it met them; read by the caller after the walk.
    visited: Vec<SurfaceId>,
    /// The order in which an applied graph's surfaces apply (`order_walked`).
    order: Vec<SurfaceId>,
    /// The surfaces of an applied graph free to be ordered next (`order_walked`).
    unblocked: BinaryHeap<Reverse<SurfaceId>>,
    /// A surface's children, or the surfaces its walked updates depend on, for a loop that
    /// changes the store.
    targets: Vec<SurfaceId>,
    /// Edges to remove after an apply: the dependent's, into the update applied.
    cut_edges: Vec<(UpdateRef, UpdateRef)>,
    /// The surfaces of the subtrees whose sync `refresh_sync` recomputes, with their depth.
    subtree: Vec<(SurfaceId, usize)>,
    /// The surfaces that stopped being synchronised in `refresh_sync`, by depth then id.
    stopped: Vec<(usize, SurfaceId)>,
    /// `subtree_height`'s surfaces still to visit, with their depth below its top.
    levels: Vec<(SurfaceId, usize)>,
    /// The surfaces the walk after a drop met, by depth then id, each with the length of the
    /// prefix of its queue the walk covered (`follow_drops`).
    reached: Vec<(usize, SurfaceId, usize)>,
    /// The surfaces whose updates reach those of the surfaces the walk after a drop met, at any
    /// distance, gathered walking up (`follow_drops`).
    upward: Vec<SurfaceId>,
    /// A gone client's surfaces, by increasing id (`client_gone`).
    gone: Vec<SurfaceId>,
    /// The ready members' candidates whose graphs apply as a transaction finishes, with their
    /// index in their queue (`complete`).
    candidates: Vec<(SurfaceId, usize)>,
}

/// One surface in the store.
#[derive(Debug)]
struct Surface<R> {
    client: ClientId,
    pending: R,
    current: R,
    /// Its waiting updates, oldest first, by increasing number.
    queue: VecDeque<Update<R>>,
    /// The number its next new update takes; a commit merged at the bound takes none.
    next_number: u64,
    parent: Option<SurfaceId>,
    children: Vec<SurfaceId>,
    /// Its `wl_subsurface`'s mode: synchronised unless set otherwise.
    sync_mode: bool,
    /// Whether it is effectively synchronised: it has a parent, and its mode or its parent is.
    effectively_sync: bool,
    /// Its descendants, at every depth.
    descendants: usize,
    /// Excluded from a transaction at its deadline, and no tagged commit since.
    late: bool,
    /// Its place in the transaction in flight.
    membership: Membership,
    /// Listed in `Surfaces::members_to_recheck`.
    listed_for_recheck: bool,
    mark: Mark,
}

/// A walk's mark on a surface. `index` is what the walk of `epoch` covered of its queue: through
/// it, walking down; from it, walking up.
#[derive(Debug, Clone, Copy, Default)]
struct Mark {
    epoch: u64,
    index: usize,
    in_degree: u32,
    ordered: bool,
}

/// A content update waiting.
#[derive(Debug)]
struct Update<R> {
    number: UpdateNumber,
    /// A sync update (SCU) rather than a desync one (DCU).
    sync: bool,
    record: R,
    lists: UpdateLists,
    /// The update of a parent that depends on this sync update.
    dependent: Option<UpdateRef>,
    /// The transaction that held it when it was committed, as a member's tagged update.
    held_by: Option<TransactionId>,
}

/// An update's lists, reused from update to update.
#[derive(Debug, Default)]
struct UpdateLists {
    /// The tokens it holds not cleared.
    constraints: Vec<Constraint>,
    /// The children's sync updates it depends on.
    children: Vec<UpdateRef>,
}

/// An update, by its surface and its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct UpdateRef {
    surface: SurfaceId,
    number: UpdateNumber,
}

/// Whether [`Surfaces::create`] stored a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Creation {
    /// Stored.
    Stored,
    /// Past [`SURFACES_PER_CLIENT`]: inert, not stored, and listed in [`Effects::refusals`].
    Inert,
    /// The store already holds a surface of this id; nothing changed.
    Duplicate,
}

/// Why [`Surfaces::set_parent`] refused, changing nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentError {
    /// The store does not hold the child. An inert surface stays inert: never a protocol error.
    UnknownSurface,
    /// The store does not hold the parent: it is inert, or gone. Not the client's error: the core
    /// makes the child inert too, by [`Surfaces::destroy`], rather than end the client.
    UnknownParent,
    /// The child already has a parent: `wl_subcompositor`'s `bad_surface`.
    AlreadyHasParent,
    /// The parent is the child or one of its descendants: `wl_subcompositor`'s `bad_parent`.
    Cycle,
}

impl<R: SurfaceState> Default for Surfaces<R> {
    fn default() -> Self {
        Surfaces::new()
    }
}

impl<R: SurfaceState> Surfaces<R> {
    /// An empty store.
    pub fn new() -> Self {
        Surfaces {
            surfaces: FxHashMap::default(),
            clients: FxHashMap::default(),
            tokens: FxHashMap::default(),
            transaction: None,
            members: Vec::new(),
            members_not_ready: 0,
            members_to_recheck: Vec::new(),
            next_transaction: 1,
            epoch: 0,
            spare_lists: Vec::new(),
            worklist: BinaryHeap::new(),
            dropped_edges: Vec::new(),
            walk: Vec::new(),
            visited: Vec::new(),
            order: Vec::new(),
            unblocked: BinaryHeap::new(),
            targets: Vec::new(),
            cut_edges: Vec::new(),
            subtree: Vec::new(),
            stopped: Vec::new(),
            levels: Vec::new(),
            reached: Vec::new(),
            upward: Vec::new(),
            gone: Vec::new(),
            candidates: Vec::new(),
        }
    }

    /// A client made a surface. Past [`SURFACES_PER_CLIENT`] stored for that client, it is inert:
    /// not stored, and listed in the effects' refusals.
    pub fn create(
        &mut self,
        surface: SurfaceId,
        client: ClientId,
        effects: &mut Effects<R::Displaced>,
    ) -> Creation {
        effects.clear();
        if self.surfaces.contains_key(&surface) {
            return Creation::Duplicate;
        }
        let held = self.clients.entry(client).or_default();
        if held.len() >= SURFACES_PER_CLIENT {
            effects.refusals.push(Refusal {
                surface,
                bound: Bound::SurfacesPerClient,
            });
            return Creation::Inert;
        }
        held.insert(surface);
        self.surfaces.insert(
            surface,
            Surface {
                client,
                pending: R::default(),
                current: R::default(),
                queue: VecDeque::new(),
                next_number: 1,
                parent: None,
                children: Vec::new(),
                sync_mode: true,
                effectively_sync: false,
                descendants: 0,
                late: false,
                membership: Membership::None,
                listed_for_recheck: false,
                mark: Mark::default(),
            },
        );
        Creation::Stored
    }

    /// The surface's pending record, for requests to write.
    pub fn pending_mut(&mut self, surface: SurfaceId) -> Option<&mut R> {
        self.surfaces.get_mut(&surface).map(|s| &mut s.pending)
    }

    /// The surface's current record: what its last apply made.
    pub fn current(&self, surface: SurfaceId) -> Option<&R> {
        self.surfaces.get(&surface).map(|s| &s.current)
    }

    /// Whether the surface is effectively synchronised: it has a parent, and its mode or its
    /// parent is. `fifo-v1`'s wait is ignored for such a surface. False for a surface the store
    /// does not hold.
    pub fn is_effectively_sync(&self, surface: SurfaceId) -> bool {
        self.surfaces
            .get(&surface)
            .is_some_and(|s| s.effectively_sync)
    }

    /// The surface committed: its pending record becomes a content update, numbered in its own
    /// order from 1, which applies when its graph is free, within this call when nothing holds it.
    ///
    /// The update is sync when the surface is effectively synchronised now. It depends on the one
    /// in front of it, and on the last sync update of each direct child that no other update
    /// depends on yet. It holds `commit`'s constraints; a token the crate already holds is
    /// ignored. A tag naming the transaction in flight holds it there while the surface is one of
    /// its members still waited for; any tag clears the surface's lateness; on an effectively
    /// synchronised surface, the tag is ignored. A deadline at or before `now` is handled first, as
    /// [`Surfaces::advance`] does.
    ///
    /// Past [`QUEUE_PER_SURFACE`] waiting, the commit merges into the newest update waiting
    /// (ADR-0167), which keeps its number: the commit's record is laid over the update's, and what
    /// it displaced is returned. The commit's `Content` tokens replace the update's when it brings
    /// new content; otherwise the update's stay and the commit's are dropped. Its `Own` tokens
    /// replace the update's; the update's `Order` tokens stay and the commit's are dropped. The
    /// update takes the commit's transaction tag, unless it stays sync, which drops the tag; the
    /// surface leaves the transaction in flight when no update of its holds a tag of it any more. The update depends on the children's sync
    /// updates that either took, the commit's alone where both took one of the same child, since
    /// the commit's reaches the update's through the child's queue: none of the update's is left
    /// behind. It keeps its kind, sync or desync, and so its place in the graph. Dropped tokens
    /// are returned.
    ///
    /// Returns the number of the update that holds this commit's state: the newest waiting
    /// update's when the commit merged, a new one otherwise. The core passes that number to every
    /// module's [`Buffered::commit`](crate::Buffered::commit), before it tells the modules of this
    /// input's applies. `None` for a surface the store does not hold: then nothing was taken, the
    /// constraints included.
    ///
    /// # Panics
    ///
    /// When the surface's update number overflows `u64`: after 2^64 updates, 584,000 years at a
    /// million a second. A number never wraps, since a reused number would apply the wrong
    /// copies; this is the crate's one panic, fatal by design.
    pub fn commit(
        &mut self,
        surface: SurfaceId,
        commit: Commit<'_>,
        now: Duration,
        effects: &mut Effects<R::Displaced>,
    ) -> Option<UpdateNumber> {
        effects.clear();
        self.expire_if_due(now, effects);
        let in_flight = self.in_flight();
        let s = self.surfaces.get_mut(&surface)?;
        let merging = s.queue.len() >= QUEUE_PER_SURFACE;
        let number = match s.queue.back() {
            Some(newest) if merging => newest.number,
            _ => {
                let number = UpdateNumber(s.next_number);
                s.next_number = s
                    .next_number
                    .checked_add(1)
                    .expect("a surface's update number overflowed u64, which takes 584,000 years");
                number
            }
        };
        let record = R::commit(&mut s.pending);
        let sync = s.effectively_sync;
        let held_by = Self::follow_tag(s, commit.transaction, in_flight);

        let this = UpdateRef { surface, number };
        let mut lists = self.spare_lists.pop().unwrap_or_default();
        for &constraint in commit.constraints {
            if let Entry::Vacant(slot) = self.tokens.entry(constraint.token()) {
                slot.insert(this);
                lists.constraints.push(constraint);
            }
        }
        self.take_children_updates(this, &mut lists.children);
        let update = Update {
            number,
            sync,
            record,
            lists,
            dependent: None,
            held_by,
        };
        if merging {
            self.merge(surface, update, effects);
        } else {
            if let Some(s) = self.surfaces.get_mut(&surface) {
                s.queue.push_back(update);
            }
            self.worklist.push(Reverse(surface));
        }
        self.finish(effects);
        Some(number)
    }

    /// What a commit's tag does to the surface, and the transaction that then holds its update:
    /// any tag clears the surface's lateness, and a tag naming the transaction in flight holds the
    /// update while the surface is a member it waits for. A tag on an effectively synchronised
    /// surface is ignored, as its update applies with its parent's.
    fn follow_tag(
        s: &mut Surface<R>,
        tag: Option<TransactionId>,
        in_flight: Option<TransactionId>,
    ) -> Option<TransactionId> {
        let tag = tag.filter(|_| !s.effectively_sync)?;
        s.late = false;
        (Some(tag) == in_flight && s.membership.is_waited_for()).then_some(tag)
    }

    /// Makes `parent`'s new update depend on the last sync update of each of its direct children
    /// that no other update depends on yet.
    fn take_children_updates(&mut self, parent: UpdateRef, edges: &mut Vec<UpdateRef>) {
        self.targets.clear();
        if let Some(s) = self.surfaces.get(&parent.surface) {
            self.targets.extend_from_slice(&s.children);
        }
        for index in 0..self.targets.len() {
            let child = self.targets[index];
            let Some(last) = self
                .surfaces
                .get_mut(&child)
                .and_then(|c| c.queue.back_mut())
            else {
                continue;
            };
            if last.sync && last.dependent.is_none() {
                last.dependent = Some(parent);
                edges.push(UpdateRef {
                    surface: child,
                    number: last.number,
                });
            }
        }
    }

    /// The surface's `wl_subsurface` gave it a parent (`Some`), or was destroyed (`None`).
    ///
    /// With a parent, the surface becomes a synchronised subsurface, as the protocol makes one.
    /// Refused, changing nothing, when the store does not hold either surface, the child has a
    /// parent already, or the parent is the child or one of its descendants. When the child and
    /// its own descendants would put the window past [`SUBSURFACES_PER_WINDOW`] descendants, or a
    /// surface past [`SUBSURFACE_DEPTH`] levels below the root, the child is removed from the
    /// store as if destroyed ([`Surfaces::destroy`]) and listed in the effects' refusals: it is
    /// inert for its life.
    ///
    /// Without a parent, the surface becomes a root, effectively desynchronised, and so do those
    /// of its descendants whose mode is desynchronised: each turns its waiting sync updates that
    /// no desync update reaches into desync ones, a parent before its children, and those apply
    /// once nothing holds them; those a desync update still reaches stay in that update's graph.
    /// Nothing happens for a surface without a parent.
    pub fn set_parent(
        &mut self,
        child: SurfaceId,
        parent: Option<SurfaceId>,
        effects: &mut Effects<R::Displaced>,
    ) -> Result<(), ParentError> {
        effects.clear();
        let Some(c) = self.surfaces.get(&child) else {
            return Err(ParentError::UnknownSurface);
        };
        let Some(parent) = parent else {
            self.detach(child);
            self.finish(effects);
            return Ok(());
        };
        if c.parent.is_some() {
            return Err(ParentError::AlreadyHasParent);
        }
        if !self.surfaces.contains_key(&parent) {
            return Err(ParentError::UnknownParent);
        }
        let (root, parent_depth) = self.root_and_depth(parent);
        if root == child {
            return Err(ParentError::Cycle);
        }
        let moved = 1 + self.surfaces.get(&child).map_or(0, |c| c.descendants);
        let window = self.surfaces.get(&root).map_or(0, |r| r.descendants);
        let bound = if window + moved > SUBSURFACES_PER_WINDOW {
            Some(Bound::SubsurfacesPerWindow)
        } else if parent_depth + 1 + self.subtree_height(child) > SUBSURFACE_DEPTH {
            Some(Bound::SubsurfaceDepth)
        } else {
            None
        };
        if let Some(bound) = bound {
            self.remove_surface(child, effects);
            effects.refusals.push(Refusal {
                surface: child,
                bound,
            });
            self.follow_drops();
            self.finish(effects);
            return Ok(());
        }
        if let Some(c) = self.surfaces.get_mut(&child) {
            c.parent = Some(parent);
            c.sync_mode = true;
        }
        if let Some(p) = self.surfaces.get_mut(&parent) {
            p.children.push(child);
        }
        self.add_descendants(parent, moved, true);
        self.refresh_sync(&[child]);
        Ok(())
    }

    /// The surface's `wl_subsurface` set its mode: synchronised (`true`) or not. A surface that
    /// stops being effectively synchronised, and those of its descendants that follow it, turn
    /// their waiting sync updates that no desync update reaches into desync ones, as
    /// [`Surfaces::set_parent`] without a parent does. The mode of a surface without a parent is
    /// kept and changes nothing; a parent given later sets it synchronised. Returns whether the
    /// store holds the surface.
    pub fn set_sync(
        &mut self,
        surface: SurfaceId,
        sync: bool,
        effects: &mut Effects<R::Displaced>,
    ) -> bool {
        effects.clear();
        let Some(s) = self.surfaces.get_mut(&surface) else {
            return false;
        };
        s.sync_mode = sync;
        self.refresh_sync(&[surface]);
        self.finish(effects);
        true
    }

    /// The surface was destroyed. Its waiting updates are dropped, never applied: their tokens
    /// are returned, and their records, with its pending and current ones, are returned whole as
    /// displaced. Its children become roots, as [`Surfaces::set_parent`] without a parent makes
    /// them, so that their committed updates apply on their own. A sync update that only a dropped
    /// update reached, and that no parent's next commit can take, becomes desync and applies on
    /// its own, as the text's rule makes it when a surface stops being synchronised; so does one
    /// the dropped updates reached that nothing could apply any more, even once every hold clears
    /// (the `sync` module's rule after a drop). It leaves its parent and any transaction, which may
    /// then finish. Returns whether the store held it.
    pub fn destroy(&mut self, surface: SurfaceId, effects: &mut Effects<R::Displaced>) -> bool {
        effects.clear();
        if !self.surfaces.contains_key(&surface) {
            return false;
        }
        self.remove_surface(surface, effects);
        self.follow_drops();
        self.finish(effects);
        true
    }

    /// The client is gone: each of its surfaces is destroyed, by increasing id, as
    /// [`Surfaces::destroy`] does, and none of them applies anything more. Its cost is the
    /// client's surfaces and what their updates reach, never the store.
    pub fn client_gone(&mut self, client: ClientId, effects: &mut Effects<R::Displaced>) {
        effects.clear();
        self.gone.clear();
        if let Some(held) = self.clients.remove(&client) {
            self.gone.extend(held);
        }
        self.gone.sort_unstable();
        for index in 0..self.gone.len() {
            let surface = self.gone[index];
            self.remove_surface(surface, effects);
        }
        self.follow_drops();
        self.finish(effects);
    }

    /// The token cleared, or failed: a failure clears as if satisfied, so that a surface never
    /// freezes on an error (ADR-0163). What it held applies when nothing else holds it. A deadline
    /// at or before `now` is handled first. Returns whether an update held the token: a second
    /// clear, or a token the crate never held or dropped, does nothing.
    pub fn cleared(
        &mut self,
        token: Token,
        now: Duration,
        effects: &mut Effects<R::Displaced>,
    ) -> bool {
        effects.clear();
        self.expire_if_due(now, effects);
        let Some(holder) = self.tokens.remove(&token) else {
            return false;
        };
        if let Some(update) = self.update_mut(holder)
            && let Some(index) = update
                .lists
                .constraints
                .iter()
                .position(|c| c.token() == token)
        {
            update.lists.constraints.swap_remove(index);
        }
        self.queue_graphs_reaching(holder);
        self.finish(effects);
        true
    }

    /// The time passed: a transaction whose deadline is at or before `now` finishes, its ready
    /// members applied and the others excluded ([`Surfaces::open_transaction`]).
    pub fn advance(&mut self, now: Duration, effects: &mut Effects<R::Displaced>) {
        effects.clear();
        self.expire_if_due(now, effects);
    }

    /// The deadline the core arms on its clock, to call [`Surfaces::advance`] then: the
    /// transaction in flight's.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.transaction.map(|t| t.deadline)
    }

    // ----- The store -----

    /// The index in its surface's queue of the update `at` names, while it waits.
    fn queue_index(&self, at: UpdateRef) -> Option<usize> {
        self.surfaces
            .get(&at.surface)?
            .queue
            .binary_search_by_key(&at.number, |u| u.number)
            .ok()
    }

    /// The update `at` names, while it waits.
    fn update_mut(&mut self, at: UpdateRef) -> Option<&mut Update<R>> {
        let index = self.queue_index(at)?;
        self.surfaces.get_mut(&at.surface)?.queue.get_mut(index)
    }

    /// Removes the edge from the update `dependent` into `target`, if both wait.
    fn remove_edge(&mut self, dependent: UpdateRef, target: UpdateRef) {
        if let Some(update) = self.update_mut(dependent)
            && let Some(edge) = update
                .lists
                .children
                .iter()
                .position(|&child| child == target)
        {
            update.lists.children.swap_remove(edge);
        }
    }

    /// A new walk's mark. Never wraps in practice: 2^64 walks.
    fn next_epoch(&mut self) -> u64 {
        self.epoch = self.epoch.wrapping_add(1);
        self.epoch
    }

    /// Keeps an applied or dropped update's lists for a new update, emptied.
    fn recycle(spare_lists: &mut Vec<UpdateLists>, mut lists: UpdateLists) {
        if spare_lists.len() < SPARE_LISTS
            && (lists.constraints.capacity() > 0 || lists.children.capacity() > 0)
        {
            lists.constraints.clear();
            lists.children.clear();
            spare_lists.push(lists);
        }
    }

    /// Applies what the input freed, then checks again the members of the transaction in flight
    /// it may have made ready or not, and finishes the transaction if every member is ready.
    fn finish(&mut self, effects: &mut Effects<R::Displaced>) {
        self.settle(effects);
        self.complete_if_ready(effects);
    }

    /// The surface's root, and its depth below it.
    fn root_and_depth(&self, surface: SurfaceId) -> (SurfaceId, usize) {
        let mut root = surface;
        let mut depth = 0;
        while let Some(parent) = self.surfaces.get(&root).and_then(|s| s.parent) {
            root = parent;
            depth += 1;
        }
        (root, depth)
    }

    /// The levels of the surface's subtree below it: 0 without children. Linear in the subtree's
    /// size, which is at most [`SUBSURFACES_PER_WINDOW`] since the surface is a root.
    fn subtree_height(&mut self, top: SurfaceId) -> usize {
        self.levels.clear();
        self.levels.push((top, 0));
        let mut height = 0;
        while let Some((id, depth)) = self.levels.pop() {
            height = height.max(depth);
            if let Some(s) = self.surfaces.get(&id) {
                self.levels
                    .extend(s.children.iter().map(|&child| (child, depth + 1)));
            }
        }
        height
    }

    /// Adds `count` descendants to `from` and each of its ancestors, or removes them.
    fn add_descendants(&mut self, from: SurfaceId, count: usize, add: bool) {
        let mut at = Some(from);
        while let Some(id) = at {
            let Some(s) = self.surfaces.get_mut(&id) else {
                return;
            };
            s.descendants = if add {
                s.descendants + count
            } else {
                s.descendants.saturating_sub(count)
            };
            at = s.parent;
        }
    }

    /// The surface leaves its parent and becomes a root.
    fn detach(&mut self, child: SurfaceId) {
        let Some(c) = self.surfaces.get_mut(&child) else {
            return;
        };
        let Some(parent) = c.parent.take() else {
            return;
        };
        let moved = 1 + c.descendants;
        if let Some(p) = self.surfaces.get_mut(&parent)
            && let Some(index) = p.children.iter().position(|&id| id == child)
        {
            p.children.swap_remove(index);
        }
        self.add_descendants(parent, moved, false);
        self.refresh_sync(&[child]);
    }

    /// Removes the surface from the store, as destroyed: drops its waiting updates, makes its
    /// children roots, takes it out of its parent, and returns its records.
    fn remove_surface(&mut self, surface: SurfaceId, effects: &mut Effects<R::Displaced>) {
        self.drop_queue(surface, effects);
        let children = match self.surfaces.get_mut(&surface) {
            Some(s) => std::mem::take(&mut s.children),
            None => return,
        };
        for &child in &children {
            if let Some(c) = self.surfaces.get_mut(&child) {
                c.parent = None;
            }
        }
        self.refresh_sync(&children);
        let Some(s) = self.surfaces.remove(&surface) else {
            return;
        };
        self.stop_waiting_for(s.membership);
        if let Some(parent) = s.parent {
            if let Some(p) = self.surfaces.get_mut(&parent)
                && let Some(index) = p.children.iter().position(|&id| id == surface)
            {
                p.children.swap_remove(index);
            }
            self.add_descendants(parent, 1 + s.descendants, false);
        }
        if let Some(held) = self.clients.get_mut(&s.client) {
            held.remove(&surface);
            if held.is_empty() {
                self.clients.remove(&s.client);
            }
        }
        effects.displaced.push(R::Displaced::from(s.pending));
        effects.displaced.push(R::Displaced::from(s.current));
    }

    /// Drops the surface's waiting updates, never applied: their tokens and records are returned.
    /// The sync updates of children they depended on lose their dependent, and are kept in
    /// `dropped_edges` for the rule after a drop (`follow_drops`); the graphs of parents' updates
    /// that depended on them may be free.
    fn drop_queue(&mut self, surface: SurfaceId, effects: &mut Effects<R::Displaced>) {
        let queue = match self.surfaces.get_mut(&surface) {
            Some(s) => std::mem::take(&mut s.queue),
            None => return,
        };
        for update in queue {
            let this = UpdateRef {
                surface,
                number: update.number,
            };
            for constraint in &update.lists.constraints {
                self.tokens.remove(&constraint.token());
                effects.tokens_dropped.push(constraint.token());
            }
            for &target in &update.lists.children {
                if let Some(child_update) = self.update_mut(target)
                    && child_update.dependent == Some(this)
                {
                    child_update.dependent = None;
                }
                self.dropped_edges.push(target);
            }
            if let Some(dependent) = update.dependent {
                self.remove_edge(dependent, this);
                self.queue_graphs_reaching(dependent);
            }
            effects.displaced.push(R::Displaced::from(update.record));
            Self::recycle(&mut self.spare_lists, update.lists);
        }
    }
}
