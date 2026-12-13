//! Finding what is free and applying it: the text's candidates and their reachable graphs.
//!
//! "All DCUs which do not have a SCU in front of themselves in their queue, are candidates. If the
//! graph that's reachable by a candidate does not have any unsatisfied constraints, the entire
//! graph must be applied atomically." A later candidate's graph holds every earlier one's in the
//! same queue, so the graph applied is the last candidate's that nothing holds: one batch, never
//! several for what one graph covers.

use std::cmp::Reverse;

use yuna_types::SurfaceId;

use super::{Surfaces, Update, UpdateRef};
use crate::{Apply, Effects, SurfaceState, TransactionId, effects::BatchRecord};

/// What stops a walk down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StopAt {
    /// A token not cleared, or the transaction in flight's hold on a member's tagged update: the
    /// walks that decide what applies.
    AnyHold,
    /// A token not cleared: the walk that decides whether a member waits on nothing but the
    /// transaction.
    Tokens,
    /// Nothing: the walk that finds every surface a graph reaches, after a drop.
    Nothing,
}

/// What a walk up looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Up {
    /// Whether a desync update of a surface other than `except` reaches the start.
    FindDesync { except: SurfaceId },
    /// Every surface whose candidates may reach the start, put on the worklist.
    Collect,
    /// Every surface it meets, added to `upward`, for the rule after a drop.
    Gather,
}

impl<R> Update<R> {
    /// Whether it stops a walk that stops at `stop`.
    fn stops(&self, in_flight: Option<TransactionId>, stop: StopAt) -> bool {
        let tokens = !self.lists.constraints.is_empty();
        let transaction = self.held_by.is_some() && self.held_by == in_flight;
        match stop {
            StopAt::AnyHold => tokens || transaction,
            StopAt::Tokens => tokens,
            StopAt::Nothing => false,
        }
    }
}

impl<R: SurfaceState> Surfaces<R> {
    /// The transaction in flight's id.
    pub(super) fn in_flight(&self) -> Option<TransactionId> {
        self.transaction.map(|t| t.id)
    }

    /// Applies every graph that nothing holds, the worklist's surfaces taken by increasing id,
    /// until none is left. A member of the transaction in flight met there is checked again as the
    /// input finishes, since its graph may have changed.
    pub(super) fn settle(&mut self, effects: &mut Effects<R::Displaced>) {
        while let Some(Reverse(surface)) = self.worklist.pop() {
            self.recheck_later(surface);
            if self
                .walk_last_free_candidate(surface, StopAt::AnyHold)
                .is_some()
            {
                self.apply_walked(None, effects);
            }
        }
    }

    /// Finds the last candidate of the surface's queue whose graph nothing holds, and leaves that
    /// graph walked: its surfaces in `visited`, each marked through the last update it covers.
    /// Returns its index in the queue.
    pub(super) fn walk_last_free_candidate(
        &mut self,
        surface: SurfaceId,
        stop: StopAt,
    ) -> Option<usize> {
        let s = self.surfaces.get(&surface)?;
        let candidates = s.queue.iter().position(|u| u.sync).unwrap_or(s.queue.len());
        if candidates == 0 {
            return None;
        }
        let epoch = self.start_walk();
        let mut last_free = None;
        for index in 0..candidates {
            if self.walk_down(surface, index, epoch, stop) {
                break;
            }
            last_free = Some(index);
        }
        let index = last_free?;
        if index + 1 < candidates {
            // The walk went on into the next candidate's graph: walk the free one alone.
            let epoch = self.start_walk();
            self.walk_down(surface, index, epoch, stop);
        }
        Some(index)
    }

    /// A new walk down: a new mark, and nothing visited.
    pub(super) fn start_walk(&mut self) -> u64 {
        self.visited.clear();
        self.next_epoch()
    }

    /// Extends the walk of `epoch` to the updates of `surface` through `index` and everything
    /// they depend on, adding each surface met to `visited`. Returns whether an update it newly
    /// covers stops it, as `stop` says, and then stops.
    pub(super) fn walk_down(
        &mut self,
        surface: SurfaceId,
        index: usize,
        epoch: u64,
        stop: StopAt,
    ) -> bool {
        let in_flight = self.in_flight();
        let Some(start) = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.queue.get(index))
            .map(|u| UpdateRef {
                surface,
                number: u.number,
            })
        else {
            return false;
        };
        self.walk.clear();
        self.walk.push(start);
        while let Some(at) = self.walk.pop() {
            let Some(s) = self.surfaces.get_mut(&at.surface) else {
                continue;
            };
            let Ok(index) = s.queue.binary_search_by_key(&at.number, |u| u.number) else {
                continue;
            };
            let from = if s.mark.epoch == epoch {
                if index <= s.mark.index {
                    continue;
                }
                s.mark.index + 1
            } else {
                s.mark.epoch = epoch;
                self.visited.push(at.surface);
                0
            };
            s.mark.index = index;
            for update in s.queue.range(from..=index) {
                if update.stops(in_flight, stop) {
                    return true;
                }
                self.walk.extend_from_slice(&update.lists.children);
            }
        }
        false
    }

    /// Applies the graph walked last, as one batch: each surface's updates through its mark laid
    /// in order over its current record, a surface after those whose updates depend on its own.
    pub(super) fn apply_walked(
        &mut self,
        transaction: Option<TransactionId>,
        effects: &mut Effects<R::Displaced>,
    ) {
        self.order_walked();
        let start = effects.applies.len();
        self.cut_edges.clear();
        for position in 0..self.order.len() {
            let surface = self.order[position];
            let Some(s) = self.surfaces.get_mut(&surface) else {
                continue;
            };
            let count = (s.mark.index + 1).min(s.queue.len());
            let mut through = None;
            for update in s.queue.drain(..count) {
                if let Some(dependent) = update.dependent {
                    self.cut_edges.push((
                        dependent,
                        UpdateRef {
                            surface,
                            number: update.number,
                        },
                    ));
                }
                effects.displaced.push(s.current.lay_over(update.record));
                through = Some(update.number);
                Self::recycle(&mut self.spare_lists, update.lists);
            }
            if let Some(through) = through {
                effects.applies.push(Apply { surface, through });
            }
            // Desync updates that waited behind an applied sync one may be candidates now.
            self.worklist.push(Reverse(surface));
        }
        effects.batches.push(BatchRecord {
            applies: start..effects.applies.len(),
            transaction,
        });
        // A dependent still waiting reached this update by another graph: its edge is satisfied.
        // One applied in this batch went first, a parent before its children, and is found no
        // more.
        for index in 0..self.cut_edges.len() {
            let (dependent, applied) = self.cut_edges[index];
            self.remove_edge(dependent, applied);
        }
    }

    /// Orders the surfaces of the walked graph into `order`: a surface after every surface whose
    /// walked updates depend on its own, the smallest id first among those free to go (Kahn's
    /// algorithm). A cycle, which only re-parenting under a former descendant while updates wait
    /// can make, is broken at the smallest id not yet ordered: `visited` is sorted at the first
    /// cycle, and a cursor moves along it, so that every break together costs one sort and one
    /// pass.
    fn order_walked(&mut self) {
        self.order.clear();
        self.unblocked.clear();
        for &surface in &self.visited {
            if let Some(s) = self.surfaces.get_mut(&surface) {
                s.mark.in_degree = 0;
                s.mark.ordered = false;
            }
        }
        for position in 0..self.visited.len() {
            self.collect_targets(self.visited[position]);
            for &target in &self.targets {
                if let Some(t) = self.surfaces.get_mut(&target) {
                    t.mark.in_degree += 1;
                }
            }
        }
        for &surface in &self.visited {
            if self
                .surfaces
                .get(&surface)
                .is_some_and(|s| s.mark.in_degree == 0)
            {
                self.unblocked.push(Reverse(surface));
            }
        }
        let mut sorted = false;
        let mut smallest_unordered = 0;
        while self.order.len() < self.visited.len() {
            let next = match self.unblocked.pop() {
                Some(Reverse(surface)) => surface,
                None => {
                    if !sorted {
                        self.visited.sort_unstable();
                        sorted = true;
                    }
                    while self
                        .visited
                        .get(smallest_unordered)
                        .is_some_and(|id| self.surfaces.get(id).is_none_or(|s| s.mark.ordered))
                    {
                        smallest_unordered += 1;
                    }
                    let Some(&smallest) = self.visited.get(smallest_unordered) else {
                        break;
                    };
                    smallest
                }
            };
            let Some(s) = self.surfaces.get_mut(&next) else {
                continue;
            };
            if s.mark.ordered {
                continue;
            }
            s.mark.ordered = true;
            self.order.push(next);
            self.collect_targets(next);
            for &target in &self.targets {
                if let Some(t) = self.surfaces.get_mut(&target)
                    && !t.mark.ordered
                {
                    t.mark.in_degree = t.mark.in_degree.saturating_sub(1);
                    if t.mark.in_degree == 0 {
                        self.unblocked.push(Reverse(target));
                    }
                }
            }
        }
    }

    /// Fills `targets` with the other surfaces whose waiting updates the surface's walked updates
    /// depend on, once per edge.
    fn collect_targets(&mut self, surface: SurfaceId) {
        self.targets.clear();
        let Some(s) = self.surfaces.get(&surface) else {
            return;
        };
        let walked = (s.mark.index + 1).min(s.queue.len());
        for update in s.queue.range(..walked) {
            for child in &update.lists.children {
                let waiting = self.surfaces.get(&child.surface).is_some_and(|c| {
                    c.queue
                        .binary_search_by_key(&child.number, |u| u.number)
                        .is_ok()
                });
                if child.surface != surface && waiting {
                    self.targets.push(child.surface);
                }
            }
        }
    }

    /// Walks up from `start`: the updates behind it in its queue and the updates that depend on
    /// them, recursively, sharing `epoch`'s marks with earlier walks up. With
    /// [`Up::FindDesync`], returns whether it meets a desync update of another surface than the
    /// one it excepts; with [`Up::Collect`], puts every surface it meets on the worklist; with
    /// [`Up::Gather`], adds every surface it meets to `upward`.
    pub(super) fn walk_up(&mut self, start: UpdateRef, epoch: u64, goal: Up) -> bool {
        self.walk.clear();
        self.walk.push(start);
        while let Some(at) = self.walk.pop() {
            let Some(s) = self.surfaces.get_mut(&at.surface) else {
                continue;
            };
            let Ok(index) = s.queue.binary_search_by_key(&at.number, |u| u.number) else {
                continue;
            };
            let end = if s.mark.epoch == epoch {
                if index >= s.mark.index {
                    continue;
                }
                s.mark.index
            } else {
                s.mark.epoch = epoch;
                match goal {
                    Up::Collect => self.worklist.push(Reverse(at.surface)),
                    Up::Gather => self.upward.push(at.surface),
                    Up::FindDesync { .. } => {}
                }
                s.queue.len()
            };
            s.mark.index = index;
            for update in s.queue.range(index..end) {
                if let Up::FindDesync { except } = goal
                    && !update.sync
                    && at.surface != except
                {
                    return true;
                }
                if let Some(dependent) = update.dependent {
                    self.walk.push(dependent);
                }
            }
        }
        false
    }

    /// Puts on the worklist every surface with a candidate whose graph may hold the update `at`:
    /// its own, and those of the updates that depend on it, recursively.
    pub(super) fn queue_graphs_reaching(&mut self, at: UpdateRef) {
        let epoch = self.next_epoch();
        self.walk_up(at, epoch, Up::Collect);
    }
}
