//! Each surface's effective sync, and the text's rule when a surface stops being synchronised:
//! "all SCUs in its queue which are not reachable by any DCU become DCUs and dependency edges from
//! outside the queue to these CUs are removed".
//!
//! When a surface and some of its descendants stop together (`set_desync` on a surface whose
//! descendants follow it, a detach), the rule runs on a parent before its children, by depth and
//! then by id: the parent's sync updates that become desync then still reach the child's, which
//! stay in their graph, so that what the client committed together applies together. The text
//! does not say which comes first; the order is fixed so that the result never depends on how a
//! tree lists its children.
//!
//! # After a drop
//!
//! The text gives no rule for updates dropped unapplied (a surface destroyed or made inert, a
//! client gone): a sync update that only a dropped update's graph reached would then wait for good,
//! and so would every update behind it in its queue. The crate's rule has two steps, which the
//! tests' model states the same way, once the input's drops and the stops they cause are done:
//!
//! 1. **Each surface follows the text's rule, by depth and then by id, on the sync updates no
//!    desync update reaches any more: all of them on an effectively desynchronised surface; on an
//!    effectively synchronised one, those in front of its last desync update.**
//! 2. **Then each of those sync updates that the dropped updates reached, and that still cannot
//!    apply once every hold clears, becomes desync: one at a time, by its surface's depth, then
//!    id, then its place in the queue.** A desync update can apply once every hold clears when
//!    each sync update in front of it can; a sync update can when such a desync update reaches it.
//!
//! A sync update in front of a desync update of its own queue waited only because, when its
//! surface last stopped being synchronised, a desync update of another surface reached it: the
//! text's rule kept it then. Once that reach is dropped, no parent's commit takes it, since a
//! commit takes a child's last sync update alone; it waits, with the desync updates behind it,
//! until a parent takes a later sync update of its queue, and for good when that parent's graph
//! itself waits on the surface, as re-parenting can make it. The rule turns it into a desync
//! update, as the text's rule would have had the dropped update never reached it. The sync updates
//! behind a surface's last desync update wait for its parent's next commit, as the text makes them.
//!
//! Only the surfaces below a dropped update can have lost a path. Each sync update of an
//! effectively desynchronised surface, and each one in front of a desync update of its own queue,
//! is reached by a desync update of another surface: the text's rule makes it so when the surface
//! stops being synchronised, and a desync update keeps reaching what it reached, through a merge at
//! the bound too, until it applies, with its whole graph, or is dropped. So the crate walks down
//! from the updates the dropped ones depended on, through every edge and every queue in front,
//! whatever the sync of the surfaces it crosses, and runs the rule on the surfaces it meets; the
//! model runs it on every surface, where it changes nothing elsewhere. The walk costs the graph it
//! reaches, never the store.
//!
//! ## Desync updates that cannot apply
//!
//! The first step counts every desync update of another surface, as the text's rule does. Before
//! anything is dropped, each desync update can apply once every hold clears: the sync updates in
//! front of it were kept, when their surface stopped being synchronised, because a desync update
//! reached them, and it reaches them until it applies or is dropped. A drop breaks that. A desync
//! update waiting behind a sync update cannot apply before it, and re-parenting a surface under
//! its former child can leave two queues each holding a sync update that only the other's desync
//! update reaches, each of those behind the other's sync update; the dropped update was the one
//! that would have applied both. The first step keeps both, and both queues wait for good. The
//! scenarios name such sequences. The first step's own exception, a surface's desync updates
//! behind its sync one not counted (`convert_unreachable`), breaks the shortest such loop, one
//! surface long; the second step breaks the longer ones.
//!
//! The second step changes the first step's result only where such a loop remains. It covers the
//! sync updates the dropped updates reached, those of the walk down: they lost what kept them,
//! and every other sync update could apply before the drop and can again once they can. It
//! converts one at a time, each checked after the conversions before it, so that a sync update
//! an earlier conversion lets apply stays sync, in the graph that reaches it.
//!
//! What can apply is a least fixed point: from the candidates, through what their graphs reach,
//! to the desync updates that this leaves with nothing in front of them that cannot apply, and so
//! on. The crate gathers, walking up, the surfaces whose updates reach the walk's surfaces, at any
//! distance, then marks from their candidates down (`spread`): on each surface, the prefix of its
//! queue that can apply. A conversion extends the marks from the converted update. This costs the
//! graph reached, up and down, never the store.

use std::cmp::Reverse;

use yuna_types::SurfaceId;

use super::graph::{StopAt, Up};
use super::{Surfaces, UpdateRef};
use crate::SurfaceState;

impl<R: SurfaceState> Surfaces<R> {
    /// Recomputes whether each surface of the subtrees of `tops` is effectively synchronised,
    /// after their parent or mode changed; a surface whose answer did not change keeps its
    /// subtree's. Those that stopped being synchronised then follow the text's rule, by depth
    /// below their top and then by id, so that a parent comes before its children whatever order
    /// the tree lists them in.
    pub(super) fn refresh_sync(&mut self, tops: &[SurfaceId]) {
        self.subtree.clear();
        self.subtree.extend(tops.iter().map(|&top| (top, 0)));
        self.stopped.clear();
        while let Some((surface, depth)) = self.subtree.pop() {
            let parent_sync = self
                .surfaces
                .get(&surface)
                .and_then(|s| s.parent)
                .and_then(|parent| self.surfaces.get(&parent))
                .is_some_and(|p| p.effectively_sync);
            let Some(s) = self.surfaces.get_mut(&surface) else {
                continue;
            };
            let sync = s.parent.is_some() && (s.sync_mode || parent_sync);
            if sync == s.effectively_sync {
                continue;
            }
            s.effectively_sync = sync;
            self.subtree
                .extend(s.children.iter().map(|&child| (child, depth + 1)));
            if !sync {
                self.stopped.push((depth, surface));
            }
        }
        self.stopped.sort_unstable();
        for index in 0..self.stopped.len() {
            let (_, surface) = self.stopped[index];
            self.convert_unreachable(surface, usize::MAX);
        }
    }

    /// The text's rule for a surface that stopped being synchronised, on its waiting sync updates
    /// in front of index `end` of its queue (`usize::MAX`: all of them): those that no desync
    /// update reaches become desync, and the edges into them from its parents' updates are
    /// removed.
    ///
    /// A desync update of the surface's own queue is not counted as reaching the sync updates in
    /// front of it: it is no candidate while they wait, so it could never apply them, and counting
    /// it would hold the queue for good once the update of another surface that reached them is
    /// dropped. Before anything is dropped the two readings agree: such a desync update follows a
    /// sync one only when a desync update of another surface reached that one at the last
    /// transition, and still does. Those that are reached are a prefix of the queue: what
    /// reaches an update reaches everything in front of it.
    pub(super) fn convert_unreachable(&mut self, surface: SurfaceId, end: usize) {
        let Some(len) = self.surfaces.get(&surface).map(|s| s.queue.len()) else {
            return;
        };
        let end = end.min(len);
        if end == 0 {
            return;
        }
        let epoch = self.next_epoch();
        let mut reached = len;
        while reached > 0 {
            let Some(dependent) = self
                .surfaces
                .get(&surface)
                .and_then(|s| s.queue.get(reached - 1))
                .map(|update| update.dependent)
            else {
                break;
            };
            if let Some(dependent) = dependent
                && self.walk_up(dependent, epoch, Up::FindDesync { except: surface })
            {
                break;
            }
            reached -= 1;
        }
        let mut converted = false;
        for index in reached..end {
            converted |= self.convert(surface, index);
        }
        if converted {
            self.worklist.push(Reverse(surface));
        }
    }

    /// Turns the update at `index` of the surface's queue, if it is a sync one, into a desync
    /// one, and removes the edge into it from the parent's update that took it, as the text's rule
    /// does. Returns whether it did.
    fn convert(&mut self, surface: SurfaceId, index: usize) -> bool {
        let Some(update) = self
            .surfaces
            .get_mut(&surface)
            .and_then(|s| s.queue.get_mut(index))
        else {
            return false;
        };
        if !update.sync {
            return false;
        }
        update.sync = false;
        let this = UpdateRef {
            surface,
            number: update.number,
        };
        if let Some(dependent) = update.dependent.take() {
            self.remove_edge(dependent, this);
        }
        true
    }

    /// The rule after a drop (see the module's documentation): walks down from the updates the
    /// dropped ones depended on, `dropped_edges`, and follows the text's rule on each surface it
    /// meets, by depth and then by id: on all the sync updates of an effectively desynchronised
    /// one, on those in front of its last desync update for an effectively synchronised one.
    /// Then each of those sync updates the walk covered that still cannot apply, in the same
    /// order and then by its place in the queue, becomes desync.
    pub(super) fn follow_drops(&mut self) {
        let epoch = self.start_walk();
        for index in 0..self.dropped_edges.len() {
            let target = self.dropped_edges[index];
            if let Some(at) = self.queue_index(target) {
                self.walk_down(target.surface, at, epoch, StopAt::Nothing);
            }
        }
        self.dropped_edges.clear();
        self.reached.clear();
        for index in 0..self.visited.len() {
            let surface = self.visited[index];
            let walked = self.surfaces.get(&surface).map_or(0, |s| s.mark.index + 1);
            let (_, depth) = self.root_and_depth(surface);
            self.reached.push((depth, surface, walked));
        }
        if self.reached.is_empty() {
            return;
        }
        self.reached.sort_unstable();
        for index in 0..self.reached.len() {
            let (_, surface, _) = self.reached[index];
            let end = self.drop_rule_end(surface);
            self.convert_unreachable(surface, end);
        }
        let can_apply = self.mark_what_can_apply();
        for index in 0..self.reached.len() {
            let (_, surface, walked) = self.reached[index];
            let end = walked.min(self.drop_rule_end(surface));
            let mut converted = false;
            for at in 0..end {
                if !self.covered(surface, at, can_apply) && self.convert(surface, at) {
                    converted = true;
                    // It can apply now, and so can the desync updates right behind it.
                    self.spread(surface, at, can_apply);
                }
            }
            if converted {
                self.worklist.push(Reverse(surface));
            }
        }
    }

    /// Marks, in a new walk whose epoch it returns, what can apply once every hold clears, as far
    /// as the queues of the surfaces in `reached` depend on it. It gathers, walking up, the
    /// surfaces whose updates reach those queues, and the surfaces whose updates reach the
    /// gathered ones' queues, and so on: whether a desync update can apply depends on what
    /// reaches the sync updates in front of it. It then spreads from each gathered surface's
    /// candidates (`spread`).
    fn mark_what_can_apply(&mut self) -> u64 {
        let up = self.next_epoch();
        self.upward.clear();
        for index in 0..self.reached.len() {
            let (_, surface, _) = self.reached[index];
            self.gather_up_from_front(surface, up);
        }
        let mut next = 0;
        while let Some(&surface) = self.upward.get(next) {
            self.gather_up_from_front(surface, up);
            next += 1;
        }
        let epoch = self.next_epoch();
        for index in 0..self.upward.len() {
            let surface = self.upward[index];
            let has_candidate = self
                .surfaces
                .get(&surface)
                .and_then(|s| s.queue.front())
                .is_some_and(|u| !u.sync);
            if has_candidate {
                self.spread(surface, 0, epoch);
            }
        }
        epoch
    }

    /// Walks up from the front of the surface's queue, so from its whole queue, adding the
    /// surfaces met to `upward`.
    fn gather_up_from_front(&mut self, surface: SurfaceId, epoch: u64) {
        let Some(number) = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.queue.front())
            .map(|u| u.number)
        else {
            return;
        };
        self.walk_up(UpdateRef { surface, number }, epoch, Up::Gather);
    }

    /// Extends the walk of `epoch` over what can apply once every hold clears: to the update at
    /// `index` of `surface`, which can, and everything it depends on, as `walk_down` does; and,
    /// on each surface it covers, to the desync updates right behind what it covered, which have
    /// nothing in front of them that cannot apply, and to everything they depend on, and so on.
    /// On each surface it covers a prefix of the queue, through its mark.
    fn spread(&mut self, surface: SurfaceId, index: usize, epoch: u64) {
        let Some(start) = self
            .surfaces
            .get(&surface)
            .and_then(|s| s.queue.get(index))
            .map(|u| UpdateRef {
                surface,
                number: u.number,
            })
        else {
            return;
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
                0
            };
            let mut through = index;
            while s.queue.get(through + 1).is_some_and(|u| !u.sync) {
                through += 1;
            }
            s.mark.index = through;
            for update in s.queue.range(from..=through) {
                self.walk.extend_from_slice(&update.lists.children);
            }
        }
    }

    /// Whether the walk of `epoch` (`spread`) covered the update at `index` of the surface.
    fn covered(&self, surface: SurfaceId, index: usize, epoch: u64) -> bool {
        self.surfaces
            .get(&surface)
            .is_some_and(|s| s.mark.epoch == epoch && index <= s.mark.index)
    }

    /// The end, in the surface's queue, of the sync updates the rule after a drop applies to: all
    /// of them on an effectively desynchronised surface; on an effectively synchronised one, those
    /// in front of its last desync update.
    fn drop_rule_end(&self, surface: SurfaceId) -> usize {
        let Some(s) = self.surfaces.get(&surface) else {
            return 0;
        };
        if s.effectively_sync {
            s.queue.iter().rposition(|u| !u.sync).unwrap_or(0)
        } else {
            s.queue.len()
        }
    }
}
