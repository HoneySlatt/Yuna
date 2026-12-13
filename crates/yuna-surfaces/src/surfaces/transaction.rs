//! Transactions across windows
//! ([ADR-0165](../../../docs/adr/0165-transactions-across-windows-one-in-flight-200-ms-a-late-member-left-out.md)):
//! one in flight, a constraint on each member's tagged update, kept with its deadline.
//!
//! A member waited for holds its tagged updates until the transaction finishes. It is ready when
//! its newest tagged update is a candidate whose graph waits on nothing but the transaction. When
//! every member waited for is ready, or at the deadline, the transaction finishes: the hold ends,
//! and the ready members' graphs apply in one batch. A member late at the deadline is excluded and
//! stays late until a tagged commit; a later transaction leaves it out at once.
//!
//! # What readiness costs
//!
//! Each member waited for keeps whether it is ready (`Membership::Ready` or `Waiting`), and the
//! store keeps how many are not, so that the transaction finishes when that count reaches zero.
//! An input checks again only the members whose readiness it may have changed: those on the
//! worklist, the surfaces whose graphs it may have changed (see the store's documentation). A
//! member's commit puts that member there; a token cleared, a merge or a drop puts there every
//! surface whose updates reach the update it touched; the text's rule when a surface stops being
//! synchronised puts that surface there; a graph that applies puts its own surfaces there, since a
//! sync update applied in front of a member's tagged one may make it a candidate. An apply changes
//! no other member's readiness: a graph that applies holds no token, so what it took from another
//! member's graph held none. So a transaction whose m members each commit once costs m walks of a
//! member's graph, and one more each to finish, not m² walks.

use std::cmp::Reverse;
use std::time::Duration;

use yuna_types::SurfaceId;

use super::graph::StopAt;
use super::{Surfaces, UpdateRef};
use crate::effects::DoneRecord;
use crate::{Effects, SurfaceState, TRANSACTION_TIMEOUT, TransactionId};

/// The transaction in flight. Its members are kept beside it, in `Surfaces::members`, so that
/// their list keeps its capacity from one transaction to the next.
#[derive(Debug, Clone, Copy)]
pub(super) struct Transaction {
    pub(super) id: TransactionId,
    pub(super) deadline: Duration,
}

/// A surface's place in the transaction in flight. `None` outside one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Membership {
    /// Not a member.
    None,
    /// A member the transaction waits for, not ready: its tagged updates are held.
    Waiting,
    /// A member the transaction waits for, ready: its tagged updates are held, and its newest
    /// tagged update is a candidate whose graph waits on nothing but the transaction.
    Ready,
    /// A member late at an earlier transaction, left out of this one at once: excluded.
    LeftOut,
    /// A member none of whose updates holds the transaction's tag any more, after a merge at the
    /// bound into an untagged update or into a sync one, which drops the tag: no longer waited
    /// for, and in neither of the transaction's lists.
    Superseded,
}

impl Membership {
    /// Whether the transaction waits for this member, ready or not.
    pub(super) fn is_waited_for(self) -> bool {
        matches!(self, Membership::Waiting | Membership::Ready)
    }
}

impl<R: SurfaceState> Surfaces<R> {
    /// A layout change opened a transaction with these members, its deadline
    /// [`TRANSACTION_TIMEOUT`] after `now`. Each member's update tagged with the returned id
    /// ([`Commit::transaction`](crate::Commit::transaction)) is held until the transaction
    /// finishes: when every member is ready, a member being ready when its tagged update's graph
    /// waits on nothing but the transaction (its subsurfaces' fences included), or at the deadline
    /// ([`Surfaces::advance`]). Then the ready members apply in one batch, and a
    /// [`TransactionDone`](crate::TransactionDone) lists them and those excluded: the late ones,
    /// which a later transaction leaves out at once until they make a tagged commit.
    ///
    /// Members are windows, root surfaces: a member that is an effectively synchronised
    /// subsurface is never ready, its tag ignored, and costs the transaction its timeout.
    /// A member the store does not hold, or listed twice, is skipped. A member late at an earlier
    /// transaction is left out at once, and listed as excluded when this one finishes. A member
    /// destroyed, or whose client is gone, leaves at once, and the transaction may finish then.
    /// A deadline at or before `now` is handled first.
    ///
    /// Its cost: opening it walks each member's graph once; then each input checks again only the
    /// members whose readiness it may have changed, so that m members committing one after the
    /// other cost m walks, not m².
    ///
    /// Returns `None`, changing nothing, while a transaction is in flight: the core gathers the
    /// changes meanwhile into one, opened when this one finishes. Also `None` once 2^64 − 1
    /// transactions have been opened, which no Yuna reaches.
    pub fn open_transaction(
        &mut self,
        members: &[SurfaceId],
        now: Duration,
        effects: &mut Effects<R::Displaced>,
    ) -> Option<TransactionId> {
        effects.clear();
        self.expire_if_due(now, effects);
        if self.transaction.is_some() {
            return None;
        }
        let id = TransactionId(self.next_transaction);
        self.next_transaction = self.next_transaction.checked_add(1)?;
        self.members.clear();
        self.members_not_ready = 0;
        for &member in members {
            let Some(s) = self.surfaces.get_mut(&member) else {
                continue;
            };
            if s.membership != Membership::None {
                continue;
            }
            if s.late {
                s.membership = Membership::LeftOut;
            } else {
                s.membership = Membership::Waiting;
                self.members_not_ready += 1;
            }
            self.members.push(member);
        }
        self.transaction = Some(Transaction {
            id,
            deadline: now
                .checked_add(TRANSACTION_TIMEOUT)
                .unwrap_or(Duration::MAX),
        });
        for index in 0..self.members.len() {
            self.recheck_later(self.members[index]);
        }
        self.complete_if_ready(effects);
        Some(id)
    }

    /// Finishes the transaction in flight if its deadline is at or before `now`.
    pub(super) fn expire_if_due(&mut self, now: Duration, effects: &mut Effects<R::Displaced>) {
        if self.transaction.is_some_and(|t| now >= t.deadline) {
            self.complete(effects);
        }
    }

    /// Lists the surface to be checked again as the input finishes, if it is a member the
    /// transaction in flight waits for: something its readiness depends on may have changed.
    pub(super) fn recheck_later(&mut self, surface: SurfaceId) {
        if let Some(s) = self.surfaces.get_mut(&surface)
            && s.membership.is_waited_for()
            && !s.listed_for_recheck
        {
            s.listed_for_recheck = true;
            self.members_to_recheck.push(surface);
        }
    }

    /// Checks again the members listed for it, then finishes the transaction in flight if every
    /// member it waits for is ready.
    pub(super) fn complete_if_ready(&mut self, effects: &mut Effects<R::Displaced>) {
        let in_flight = self.in_flight();
        while let Some(member) = self.members_to_recheck.pop() {
            let Some(s) = self.surfaces.get_mut(&member) else {
                continue;
            };
            s.listed_for_recheck = false;
            let waited_for = s.membership.is_waited_for();
            if let Some(id) = in_flight
                && waited_for
            {
                let ready = self.member_ready(member, id);
                self.set_readiness(member, ready);
            }
        }
        if in_flight.is_some() && self.members_not_ready == 0 {
            self.complete(effects);
        }
    }

    /// Records whether a member waited for is ready, keeping the count of those that are not.
    fn set_readiness(&mut self, member: SurfaceId, ready: bool) {
        let Some(s) = self.surfaces.get_mut(&member) else {
            return;
        };
        match (s.membership, ready) {
            (Membership::Waiting, true) => {
                s.membership = Membership::Ready;
                self.members_not_ready = self.members_not_ready.saturating_sub(1);
            }
            (Membership::Ready, false) => {
                s.membership = Membership::Waiting;
                self.members_not_ready += 1;
            }
            _ => {}
        }
    }

    /// The surface leaves the transaction's wait, destroyed or superseded: one fewer member to
    /// wait for if it was not ready.
    pub(super) fn stop_waiting_for(&mut self, membership: Membership) {
        if membership == Membership::Waiting {
            self.members_not_ready = self.members_not_ready.saturating_sub(1);
        }
    }

    /// Whether the member's newest update tagged with the transaction is a candidate whose graph
    /// waits on nothing but the transaction. A candidate is desync with no sync update in front of
    /// it; a held update is never sync, as a merge into a sync update drops its tag (ADR-0167), so
    /// the tagged update itself is checked only as a guard.
    fn member_ready(&mut self, member: SurfaceId, id: TransactionId) -> bool {
        let Some(s) = self.surfaces.get(&member) else {
            return false;
        };
        let Some(tagged) = s.queue.iter().rposition(|u| u.held_by == Some(id)) else {
            return false;
        };
        if s.queue.range(..=tagged).any(|u| u.sync) {
            return false;
        }
        let epoch = self.start_walk();
        !self.walk_down(member, tagged, epoch, StopAt::Tokens)
    }

    /// Finishes the transaction in flight: the ready members' graphs apply in one batch, the
    /// members waited for and not ready become late, and the transaction's end is reported.
    pub(super) fn complete(&mut self, effects: &mut Effects<R::Displaced>) {
        // The hold ends here: no update is held by a transaction not in flight.
        let Some(transaction) = self.transaction.take() else {
            return;
        };
        self.members_not_ready = 0;
        // The hold's end may free graphs other than the members': a parent's desync update can
        // reach a member's held update through a sync update of the member's queue. Each such
        // graph goes on the worklist, from the member's first held update up.
        for index in 0..self.members.len() {
            let member = self.members[index];
            let first_held = self.surfaces.get(&member).and_then(|s| {
                s.queue
                    .iter()
                    .find(|u| u.held_by == Some(transaction.id))
                    .map(|u| u.number)
            });
            if let Some(number) = first_held {
                self.queue_graphs_reaching(UpdateRef {
                    surface: member,
                    number,
                });
            }
        }

        let applied_start = effects.members.len();
        for &member in &self.members {
            if self
                .surfaces
                .get(&member)
                .is_some_and(|s| s.membership == Membership::Ready)
            {
                effects.members.push(member);
            }
        }
        let excluded_start = effects.members.len();
        for &member in &self.members {
            let Some(s) = self.surfaces.get_mut(&member) else {
                continue;
            };
            match s.membership {
                Membership::Waiting => {
                    s.late = true;
                    effects.members.push(member);
                }
                Membership::LeftOut => effects.members.push(member),
                Membership::None | Membership::Superseded | Membership::Ready => {}
            }
            s.membership = Membership::None;
        }
        effects.transactions.push(DoneRecord {
            id: transaction.id,
            applied: applied_start..excluded_start,
            excluded: excluded_start..effects.members.len(),
        });

        // The ready members' graphs, each the last free candidate's of its queue, in one batch.
        self.candidates.clear();
        for position in applied_start..excluded_start {
            let Some(&member) = effects.members.get(position) else {
                continue;
            };
            if let Some(index) = self.walk_last_free_candidate(member, StopAt::AnyHold) {
                self.candidates.push((member, index));
            }
        }
        if !self.candidates.is_empty() {
            let epoch = self.start_walk();
            for position in 0..self.candidates.len() {
                let (member, index) = self.candidates[position];
                self.walk_down(member, index, epoch, StopAt::AnyHold);
            }
            self.apply_walked(Some(transaction.id), effects);
        }
        for index in 0..self.members.len() {
            self.worklist.push(Reverse(self.members[index]));
        }
        self.members.clear();
        self.settle(effects);
    }
}
