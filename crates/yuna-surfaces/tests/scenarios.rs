//! The scenarios of ADR-0161 to ADR-0166 on the model, each a named test with the batches it
//! expects: the column of three, the late fence, subsurfaces, the bound, a surface destroyed and a
//! client gone, and the counters of ADR-0164.

mod common;

use std::time::Duration;

use common::{Record, Released};
use yuna_surfaces::{
    Admission, Bound, ClientQuotas, Commit, Constraint, Creation, Effects, ParentError, Quota,
    Refusal, SUBSURFACE_DEPTH, SUBSURFACES_PER_WINDOW, SURFACES_PER_CLIENT, Surfaces, Token,
    TransactionId, UpdateNumber,
};
use yuna_surfaces::{Buffered, POOLS_PER_CLIENT, QUEUE_PER_SURFACE, UNMAPPED_WINDOWS_PER_CLIENT};
use yuna_types::{ClientId, SurfaceId};

/// A batch as the tests write it: its transaction, and each surface with the number it applied
/// through.
type BatchSeen = (Option<TransactionId>, Vec<(u64, u64)>);

/// The store, the effects it writes into, and the time.
struct Harness {
    surfaces: Surfaces<Record>,
    effects: Effects<Released>,
    now: Duration,
    next_buffer: u64,
}

impl Harness {
    fn new() -> Self {
        Harness {
            surfaces: Surfaces::new(),
            effects: Effects::new(),
            now: Duration::ZERO,
            next_buffer: 100,
        }
    }

    /// Surfaces of client 1.
    fn create(&mut self, ids: &[u64]) {
        for &id in ids {
            let created = self
                .surfaces
                .create(SurfaceId(id), ClientId(1), &mut self.effects);
            assert_eq!(created, Creation::Stored);
        }
    }

    fn at(&mut self, ms: u64) {
        self.now = Duration::from_millis(ms);
    }

    /// Attaches a new buffer to the surface's pending record, and returns it.
    fn attach(&mut self, surface: u64) -> u64 {
        self.next_buffer += 1;
        let buffer = self.next_buffer;
        self.surfaces
            .pending_mut(SurfaceId(surface))
            .expect("a surface held")
            .buffer = Some(buffer);
        buffer
    }

    /// Attaches a new buffer and commits it.
    fn commit(
        &mut self,
        surface: u64,
        constraints: &[Constraint],
        transaction: Option<TransactionId>,
    ) -> u64 {
        self.attach(surface);
        self.commit_bare(surface, constraints, transaction)
    }

    /// Commits without attaching a buffer.
    fn commit_bare(
        &mut self,
        surface: u64,
        constraints: &[Constraint],
        transaction: Option<TransactionId>,
    ) -> u64 {
        let number = self
            .surfaces
            .commit(
                SurfaceId(surface),
                Commit {
                    constraints,
                    transaction,
                },
                self.now,
                &mut self.effects,
            )
            .expect("a surface held");
        number.0
    }

    fn parent(&mut self, child: u64, parent: u64) {
        let result =
            self.surfaces
                .set_parent(SurfaceId(child), Some(SurfaceId(parent)), &mut self.effects);
        assert_eq!(result, Ok(()));
    }

    fn detach(&mut self, child: u64) {
        let result = self
            .surfaces
            .set_parent(SurfaceId(child), None, &mut self.effects);
        assert_eq!(result, Ok(()));
    }

    fn clear(&mut self, token: u64) -> bool {
        self.surfaces
            .cleared(Token(token), self.now, &mut self.effects)
    }

    fn open(&mut self, members: &[u64]) -> TransactionId {
        let members: Vec<SurfaceId> = members.iter().map(|&id| SurfaceId(id)).collect();
        self.surfaces
            .open_transaction(&members, self.now, &mut self.effects)
            .expect("no transaction in flight")
    }

    fn advance(&mut self, ms: u64) {
        self.at(ms);
        self.surfaces.advance(self.now, &mut self.effects);
    }

    /// The last input's batches.
    fn batches(&self) -> Vec<BatchSeen> {
        self.effects
            .batches()
            .map(|batch| {
                (
                    batch.transaction,
                    batch
                        .applies
                        .iter()
                        .map(|apply| (apply.surface.0, apply.through.0))
                        .collect(),
                )
            })
            .collect()
    }

    /// The last input's transactions done: each with its members applied and excluded.
    fn done(&self) -> Vec<(TransactionId, Vec<u64>, Vec<u64>)> {
        self.effects
            .transactions_done()
            .map(|done| {
                (
                    done.id,
                    done.applied.iter().map(|s| s.0).collect(),
                    done.excluded.iter().map(|s| s.0).collect(),
                )
            })
            .collect()
    }

    fn dropped_tokens(&self) -> Vec<u64> {
        let mut tokens: Vec<u64> = self.effects.tokens_dropped().iter().map(|t| t.0).collect();
        tokens.sort_unstable();
        tokens
    }

    fn shown(&self, surface: u64) -> Option<u64> {
        self.surfaces
            .current(SurfaceId(surface))
            .expect("a surface held")
            .buffer
    }
}

fn content(token: u64) -> Constraint {
    Constraint::Content(Token(token))
}

/// Three windows, each with a first buffer applied.
fn column_of_three() -> Harness {
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    for window in [1, 2, 3] {
        h.commit(window, &[], None);
        assert_eq!(h.batches(), vec![(None, vec![(window, 1)])]);
    }
    h
}

// ----- The column of three (ADR-0165) -----

#[test]
fn the_column_of_three_applies_in_one_batch_when_its_last_member_commits() {
    let mut h = column_of_three();
    let t = h.open(&[1, 2, 3]);
    assert_eq!(h.surfaces.next_deadline(), Some(Duration::from_millis(200)));
    h.at(5);
    h.commit(1, &[], Some(t));
    assert!(h.effects.is_empty(), "A is held");
    h.at(8);
    h.commit(2, &[], Some(t));
    assert!(h.effects.is_empty(), "B is held");
    h.at(12);
    h.commit(3, &[], Some(t));
    assert_eq!(h.batches(), vec![(Some(t), vec![(1, 2), (2, 2), (3, 2)])]);
    assert_eq!(h.done(), vec![(t, vec![1, 2, 3], vec![])]);
    assert_eq!(h.surfaces.next_deadline(), None);
}

#[test]
fn a_late_member_is_excluded_at_the_deadline_and_its_tagged_update_applies_alone() {
    let mut h = column_of_three();
    let t = h.open(&[1, 2, 3]);
    h.at(5);
    h.commit(1, &[], Some(t));
    h.at(8);
    h.commit(2, &[], Some(t));
    h.advance(199);
    assert!(h.effects.is_empty(), "not yet the deadline");
    h.advance(200);
    assert_eq!(h.batches(), vec![(Some(t), vec![(1, 2), (2, 2)])]);
    assert_eq!(h.done(), vec![(t, vec![1, 2], vec![3])]);
    // C answers the configure late: its tagged update applies alone.
    h.at(250);
    h.commit(3, &[], Some(t));
    assert_eq!(h.batches(), vec![(None, vec![(3, 2)])]);
}

#[test]
fn a_late_members_tagged_update_waiting_on_a_fence_applies_alone_when_it_clears() {
    let mut h = column_of_three();
    let t = h.open(&[1, 2, 3]);
    h.commit(1, &[], Some(t));
    h.commit(2, &[], Some(t));
    h.at(100);
    h.commit(3, &[content(7)], Some(t));
    h.advance(200);
    assert_eq!(h.batches(), vec![(Some(t), vec![(1, 2), (2, 2)])]);
    assert_eq!(h.done(), vec![(t, vec![1, 2], vec![3])]);
    h.at(230);
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(3, 2)])]);
}

#[test]
fn a_late_member_is_left_out_until_a_tagged_commit_and_an_untagged_one_does_not_bring_it_back() {
    let mut h = column_of_three();
    let first = h.open(&[1, 2, 3]);
    h.commit(1, &[], Some(first));
    h.commit(2, &[], Some(first));
    h.advance(200);
    assert_eq!(h.done(), vec![(first, vec![1, 2], vec![3])]);

    // A game's frame that ignored the configure: applies, and C stays late.
    h.at(210);
    h.commit(3, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(3, 2)])]);

    // The next transaction leaves C out at once: it finishes when A and B are ready.
    h.at(300);
    let second = h.open(&[1, 2, 3]);
    h.commit(1, &[], Some(second));
    assert!(h.effects.is_empty());
    h.at(310);
    h.commit(2, &[], Some(second));
    assert_eq!(h.batches(), vec![(Some(second), vec![(1, 3), (2, 3)])]);
    assert_eq!(h.done(), vec![(second, vec![1, 2], vec![3])]);

    // A tagged commit, even for a transaction no longer in flight, brings C back.
    h.at(320);
    h.commit(3, &[], Some(second));
    assert_eq!(h.batches(), vec![(None, vec![(3, 3)])]);
    h.at(400);
    let third = h.open(&[1, 2, 3]);
    h.commit(1, &[], Some(third));
    h.commit(2, &[], Some(third));
    assert!(h.effects.is_empty(), "C is waited for again");
    h.at(420);
    h.commit(3, &[], Some(third));
    assert_eq!(
        h.batches(),
        vec![(Some(third), vec![(1, 4), (2, 4), (3, 4)])]
    );
    assert_eq!(h.done(), vec![(third, vec![1, 2, 3], vec![])]);
}

#[test]
fn a_member_destroyed_mid_transaction_finishes_it_without_waiting() {
    let mut h = column_of_three();
    let t = h.open(&[1, 2, 3]);
    h.commit(1, &[], Some(t));
    h.commit(2, &[], Some(t));
    h.at(50);
    assert!(h.surfaces.destroy(SurfaceId(3), &mut h.effects));
    assert_eq!(h.batches(), vec![(Some(t), vec![(1, 2), (2, 2)])]);
    assert_eq!(h.done(), vec![(t, vec![1, 2], vec![])]);
}

#[test]
fn a_members_sync_child_with_a_held_fence_holds_the_member_then_all_apply_together() {
    let mut h = column_of_three();
    h.create(&[10]);
    h.parent(10, 1);
    let t = h.open(&[1, 2, 3]);
    // The video subsurface's frame waits on its fence; its window acks the configure.
    h.commit(10, &[content(7)], None);
    h.commit(1, &[], Some(t));
    h.commit(2, &[], Some(t));
    h.commit(3, &[], Some(t));
    assert!(h.effects.is_empty(), "A waits on its child's fence");
    h.at(40);
    assert!(h.clear(7));
    assert_eq!(
        h.batches(),
        vec![(Some(t), vec![(1, 2), (2, 2), (3, 2), (10, 1)])]
    );
    assert_eq!(h.done(), vec![(t, vec![1, 2, 3], vec![])]);
}

#[test]
fn a_merge_that_brings_a_fence_into_a_ready_members_graph_makes_it_wait_again() {
    // W (1) holds C (2), a sync child whose queue is full; X (3) is the other member.
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    for _ in 0..QUEUE_PER_SURFACE {
        h.commit(2, &[], None);
    }
    let t = h.open(&[1, 3]);
    // W's tagged update takes C's last one: W is ready, X is not.
    h.commit(1, &[], Some(t));
    assert!(h.effects.is_empty());
    // C's next buffer, fenced, merges into that update: W's graph waits on the fence again.
    assert_eq!(h.commit(2, &[content(9)], None), QUEUE_PER_SURFACE as u64);
    h.commit(3, &[], Some(t));
    assert!(h.batches().is_empty(), "W is not ready");
    assert!(h.done().is_empty());
    assert!(h.clear(9));
    assert_eq!(
        h.batches(),
        vec![(Some(t), vec![(1, 1), (2, QUEUE_PER_SURFACE as u64), (3, 1)])]
    );
    assert_eq!(h.done(), vec![(t, vec![1, 3], vec![])]);
}

#[test]
fn a_tag_on_a_transaction_not_in_flight_holds_nothing() {
    let mut h = column_of_three();
    let first = h.open(&[1]);
    h.commit(1, &[], Some(first));
    assert_eq!(h.done(), vec![(first, vec![1], vec![])]);
    // No transaction in flight: applies at once.
    h.commit(2, &[], Some(first));
    assert_eq!(h.batches(), vec![(None, vec![(2, 2)])]);
    // Another in flight: a tag of the first holds nothing, and B is not ready for the second.
    let second = h.open(&[2, 3]);
    h.commit(2, &[], Some(first));
    assert_eq!(h.batches(), vec![(None, vec![(2, 3)])]);
    assert!(h.done().is_empty());
    h.commit(3, &[], Some(second));
    assert!(h.effects.is_empty());
    h.commit(2, &[], Some(second));
    assert_eq!(h.batches(), vec![(Some(second), vec![(2, 4), (3, 2)])]);
}

#[test]
fn a_tag_on_an_effectively_synchronised_surface_is_ignored() {
    let mut h = column_of_three();
    h.create(&[10]);
    h.parent(10, 1);
    let t = h.open(&[1, 10]);
    h.commit(1, &[], Some(t));
    // The subsurface's tag holds nothing: its update waits for its parent alone.
    h.commit(10, &[], Some(t));
    assert!(h.effects.is_empty());
    h.advance(200);
    assert_eq!(h.batches(), vec![(Some(t), vec![(1, 2)])]);
    assert_eq!(h.done(), vec![(t, vec![1], vec![10])]);
}

#[test]
fn one_transaction_in_flight_unknown_members_skipped_and_one_listed_twice_counted_once() {
    let mut h = column_of_three();
    let t = h.open(&[1, 1, 99, 2]);
    let members: Vec<SurfaceId> = vec![SurfaceId(3)];
    assert_eq!(
        h.surfaces.open_transaction(&members, h.now, &mut h.effects),
        None
    );
    h.commit(1, &[], Some(t));
    h.commit(2, &[], Some(t));
    assert_eq!(h.done(), vec![(t, vec![1, 2], vec![])]);
    // An empty transaction finishes at once.
    let empty = h.open(&[]);
    assert_eq!(h.done(), vec![(empty, vec![], vec![])]);
    assert!(h.batches().is_empty());
}

#[test]
fn a_transaction_of_4000_members_committing_in_order_applies_them_in_one_batch_at_the_last() {
    let mut h = Harness::new();
    let members: Vec<u64> = (1..=4_000).collect();
    h.create(&members);
    let t = h.open(&members);
    for &member in &members {
        h.commit(member, &[], Some(t));
        if member < 4_000 {
            assert!(h.effects.is_empty(), "{member} waits for the others");
        }
    }
    let applies: Vec<(u64, u64)> = members.iter().map(|&member| (member, 1)).collect();
    assert_eq!(h.batches(), vec![(Some(t), applies)]);
    assert_eq!(h.done(), vec![(t, members, vec![])]);
}

#[test]
fn a_deadline_passed_is_handled_before_the_input_that_carries_the_time() {
    let mut h = column_of_three();
    let t = h.open(&[1, 2]);
    h.commit(1, &[], Some(t));
    // B's tagged commit comes after the deadline, unseen by an advance: the deadline first.
    h.at(250);
    h.commit(2, &[], Some(t));
    assert_eq!(
        h.batches(),
        vec![(Some(t), vec![(1, 2)]), (None, vec![(2, 2)])]
    );
    assert_eq!(h.done(), vec![(t, vec![1], vec![2])]);
}

#[test]
fn a_tagged_commit_merged_into_a_sync_update_leaves_the_transaction_and_applies_with_its_parent() {
    // P (1), and C (2) its child, desynchronised, whose queue fills behind a fence.
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    h.commit(2, &[content(1)], None);
    for _ in 1..31 {
        h.commit(2, &[], None);
    }
    // C synchronised commits update 32, which P's fenced update takes; desynchronised again,
    // update 32 stays sync, as P's desync update reaches it.
    assert!(h.surfaces.set_sync(SurfaceId(2), true, &mut h.effects));
    assert_eq!(h.commit(2, &[], None), 32);
    h.commit(1, &[content(2)], None);
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    let t = h.open(&[2]);
    // C's tagged commit merges at the bound into update 32, which stays sync and drops the tag
    // (ADR-0167): C leaves the transaction, superseded, and it finishes with no member.
    assert_eq!(h.commit(2, &[], Some(t)), 32);
    assert_eq!(h.done(), vec![(t, vec![], vec![])]);
    assert!(h.clear(1));
    assert_eq!(h.batches(), vec![(None, vec![(2, 31)])]);
    // P's fence clears: P's graph, C's update 32 in it, applies at once, never held to a deadline.
    assert!(h.clear(2));
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, 32)])]);
}

#[test]
fn a_tagged_commit_merged_into_an_update_made_sync_but_converted_since_keeps_its_hold() {
    // C (2) under P (1), synchronised, fills its queue behind a fence; desynchronised, no desync
    // update reaches its sync updates, so all turn desync. Its tagged commit merges into update
    // 32, desync now though made sync: the tag stays, and C stays in the transaction.
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    h.commit(2, &[content(1)], None);
    for _ in 1..32 {
        h.commit(2, &[], None);
    }
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    assert_eq!(h.batches(), vec![], "C's first update waits on its fence");
    let t = h.open(&[2]);
    assert_eq!(h.commit(2, &[], Some(t)), 32);
    assert_eq!(
        h.done(),
        vec![],
        "C keeps its hold: the transaction waits for it"
    );
    assert!(h.clear(1));
    assert_eq!(h.done(), vec![(t, vec![2], vec![])]);
    assert_eq!(
        h.batches(),
        vec![(None, vec![(2, 31)]), (Some(t), vec![(2, 32)])]
    );
}

#[test]
fn a_member_with_an_earlier_held_update_stays_when_a_merge_drops_a_later_tag() {
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    let t = h.open(&[2]);
    h.commit(2, &[content(1)], None);
    for _ in 2..31 {
        h.commit(2, &[], None);
    }
    assert_eq!(h.commit(2, &[], Some(t)), 31);
    assert!(h.surfaces.set_sync(SurfaceId(2), true, &mut h.effects));
    assert_eq!(h.commit(2, &[], None), 32);
    h.commit(1, &[content(2)], None);
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    // This tagged commit merges into update 32, sync, and drops its tag; C still holds 31.
    assert_eq!(h.commit(2, &[], Some(t)), 32);
    assert_eq!(h.done(), vec![], "C still holds update 31");
    assert!(h.clear(1));
    assert_eq!(h.done(), vec![(t, vec![2], vec![])]);
    assert_eq!(
        h.batches(),
        vec![(None, vec![(2, 30)]), (Some(t), vec![(2, 31)])]
    );
    assert!(h.clear(2));
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, 32)])]);
}

#[test]
fn a_graph_the_transactions_hold_blocked_applies_when_the_hold_ends() {
    // Members M (4) and X (3); M's tagged update held. Then M becomes P (2)'s child, commits a
    // sync update, and P's desync update reaches M's held one through it.
    let mut h = Harness::new();
    h.create(&[4, 3]);
    let t = h.open(&[3, 4]);
    h.commit(4, &[], Some(t));
    h.create(&[2]);
    h.parent(4, 2);
    h.commit(4, &[], None);
    h.commit(2, &[], None);
    assert_eq!(
        h.batches(),
        vec![],
        "P's graph reaches M's held tagged update"
    );
    h.advance(200);
    assert_eq!(h.done(), vec![(t, vec![4], vec![3])]);
    assert_eq!(
        h.batches(),
        vec![(Some(t), vec![(4, 1)]), (None, vec![(2, 1), (4, 2)])]
    );
}

// ----- The late fence (ADR-0163) -----

#[test]
fn the_late_fence_holds_its_update_and_the_ones_behind_it_until_it_clears() {
    let mut h = Harness::new();
    h.create(&[1]);
    let b0 = h.commit(1, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(1, b0)])]);
    let shown = h.shown(1);

    let b1 = h.commit(1, &[content(7)], None);
    assert!(h.effects.is_empty(), "B1 waits on its fence");
    assert_eq!(h.shown(1), shown, "B0 stays current");
    let b2 = h.commit(1, &[], None);
    assert!(h.effects.is_empty(), "B2 waits behind B1");
    assert_eq!((b1, b2), (2, 3));

    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(1, 3)])]);
    // B1 laid over B0 displaced B0's buffer, B2 over B1 displaced B1's.
    assert_eq!(
        h.effects.displaced(),
        &[
            Released::Displaced(Some(101)),
            Released::Displaced(Some(102))
        ]
    );
    assert_eq!(h.shown(1), Some(103));
    assert_eq!(h.surfaces.current(SurfaceId(1)).map(|r| r.commits), Some(3));

    // Cleared twice: nothing.
    assert!(!h.clear(7));
    assert!(h.effects.is_empty());
}

#[test]
fn a_failed_fence_clears_as_satisfied() {
    let mut h = Harness::new();
    h.create(&[1]);
    h.commit(1, &[], None);
    h.commit(1, &[content(7)], None);
    assert!(h.effects.is_empty());
    // The core's wait on the fence failed: it clears the token all the same, and logs it.
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(1, 2)])]);
}

#[test]
fn an_unknown_token_does_nothing() {
    let mut h = Harness::new();
    h.create(&[1]);
    h.commit(1, &[content(7)], None);
    assert!(!h.clear(8));
    assert!(h.effects.is_empty());
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(1, 1)])]);
}

#[test]
fn a_token_given_twice_is_held_once() {
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.commit(1, &[content(7), content(7)], None);
    h.commit(2, &[content(7)], None);
    assert_eq!(
        h.batches(),
        vec![(None, vec![(2, 1)])],
        "B's copy is ignored"
    );
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(1, 1)])]);
}

// ----- Subsurfaces (ADR-0161) -----

#[test]
fn a_sync_childs_state_set_without_a_commit_never_applies_with_its_parent() {
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    h.attach(2);
    h.commit(1, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(1, 1)])]);
    assert_eq!(h.shown(2), None);

    let committed = h.attach(2);
    h.commit_bare(2, &[], None);
    assert!(
        h.effects.is_empty(),
        "a sync child's commit waits for its parent"
    );
    h.attach(2);
    h.commit(1, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(1, 2), (2, 1)])]);
    assert_eq!(h.shown(2), Some(committed));
}

#[test]
fn a_detached_nested_sync_childs_committed_update_applies_and_its_pending_state_does_not() {
    // ADR-0159's case: C a sync child of P, a sync child of W.
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.parent(3, 2);
    let committed = h.attach(3);
    h.commit_bare(3, &[], None);
    h.commit(2, &[], None);
    assert!(h.effects.is_empty());
    let uncommitted = h.attach(3);
    h.detach(3);
    assert_eq!(h.batches(), vec![(None, vec![(3, 1)])]);
    assert_eq!(h.shown(3), Some(committed));
    assert_eq!(
        h.surfaces.pending_mut(SurfaceId(3)).and_then(|r| r.buffer),
        Some(uncommitted)
    );
    // P's update no longer reaches C's: W's commit applies W and P alone.
    h.commit(1, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, 1)])]);
}

#[test]
fn a_detached_nested_sync_childs_update_stays_in_a_graph_a_desync_update_reaches() {
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.parent(3, 2);
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    assert!(h.effects.is_empty());
    h.detach(3);
    assert!(h.effects.is_empty(), "W's update still reaches C's");
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, 1), (3, 1)])]);
}

#[test]
fn set_desync_turns_the_sync_updates_no_desync_update_reaches_into_desync_ones() {
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    // Not reached: applies at once.
    h.commit(2, &[], None);
    assert!(h.effects.is_empty());
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    assert_eq!(h.batches(), vec![(None, vec![(2, 1)])]);

    // Reached by W's held update: stays in its graph; the child's next update waits behind it.
    assert!(h.surfaces.set_sync(SurfaceId(2), true, &mut h.effects));
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    assert!(h.effects.is_empty());
    assert!(!h.surfaces.is_effectively_sync(SurfaceId(2)));
    h.commit(2, &[], None);
    assert!(h.effects.is_empty(), "behind a sync update");
    assert!(h.clear(7));
    assert_eq!(
        h.batches(),
        vec![(None, vec![(1, 1), (2, 2)]), (None, vec![(2, 3)])]
    );
}

#[test]
fn a_desync_childs_descendants_follow_it_a_parent_before_its_children() {
    // W, P a sync child, C a desync child of P: C is synchronised through P.
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.parent(3, 2);
    assert!(h.surfaces.set_sync(SurfaceId(3), false, &mut h.effects));
    assert!(h.surfaces.is_effectively_sync(SurfaceId(3)));
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    assert!(h.effects.is_empty());
    // P stops: its update becomes desync first and still reaches C's, which apply together.
    assert!(h.surfaces.set_sync(SurfaceId(2), false, &mut h.effects));
    assert_eq!(h.batches(), vec![(None, vec![(2, 1), (3, 1)])]);
    assert!(!h.surfaces.is_effectively_sync(SurfaceId(3)));
}

#[test]
fn the_edges_into_sync_updates_turned_desync_are_removed() {
    // X a sync child of P, a sync child of W: X's fenced update, taken by P's, is reached by no
    // desync update when X is detached.
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.parent(3, 2);
    h.commit(3, &[content(7)], None);
    h.commit(2, &[], None);
    h.detach(3);
    assert!(h.effects.is_empty(), "X's update waits on its fence alone");
    // P's update no longer depends on X's: W's commit applies W and P without waiting for it.
    h.commit(1, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, 1)])]);
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(3, 1)])]);
}

#[test]
fn a_parent_takes_only_a_childs_sync_update_that_no_other_update_depends_on() {
    // C's update, taken by P's held one, stays in P's graph when C moves to Q.
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    h.detach(2);
    h.parent(2, 3);
    h.commit(3, &[], None);
    assert_eq!(
        h.batches(),
        vec![(None, vec![(3, 1)])],
        "Q's update takes nothing of C's"
    );
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, 1)])]);
}

#[test]
fn a_sync_update_whose_dependent_is_dropped_is_taken_by_its_new_parent() {
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    h.detach(2);
    h.parent(2, 3);
    // P goes with its held update: C's update, synchronised under Q now, waits for Q's commit.
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert!(h.batches().is_empty());
    h.commit(3, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(3, 1), (2, 1)])]);
}

#[test]
fn a_parent_destroyed_with_its_held_update_frees_a_sync_update_a_desync_one_waits_behind() {
    // C's update stays sync at its detach, reached by P's held one; C's next is desync, behind
    // it. With P gone, nothing reaches the first: it turns desync, and both apply.
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    h.detach(2);
    h.commit(2, &[], None);
    assert!(h.effects.is_empty());
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.batches(), vec![(None, vec![(2, 2)])]);
}

#[test]
fn a_destroyed_parents_children_become_roots_and_their_updates_apply() {
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.batches(), vec![(None, vec![(2, 1)])]);
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert!(!h.surfaces.is_effectively_sync(SurfaceId(2)));
}

#[test]
fn a_sync_update_whose_last_path_from_a_desync_one_is_dropped_two_levels_up_applies() {
    // Q (1) holds P (2), which holds C (3); R (4) apart.
    let mut h = Harness::new();
    h.create(&[1, 2, 3, 4]);
    h.parent(2, 1);
    h.parent(3, 2);
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    assert!(h.effects.is_empty(), "Q's graph waits on its fence");
    // C and P leave: Q's update still reaches their sync updates, which stay in its graph.
    h.detach(3);
    h.detach(2);
    assert!(h.batches().is_empty());
    // P moves under R: synchronised again.
    h.parent(2, 4);
    // Q's update is dropped: nothing desync reaches C's update any more, through P's or otherwise.
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert_eq!(h.batches(), vec![(None, vec![(3, 1)])]);
    // P's update stays sync, and applies with R's next one.
    h.commit(4, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(4, 1), (2, 1)])]);
}

#[test]
fn a_sync_update_in_front_of_a_desync_one_whose_last_path_is_dropped_never_holds_its_queue() {
    // Q (1) holds P (2), which holds C (3); R (4) apart.
    let mut h = Harness::new();
    h.create(&[1, 2, 3, 4]);
    h.parent(2, 1);
    h.parent(3, 2);
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    // P and C leave; Q's update still reaches their sync updates.
    h.detach(2);
    h.detach(3);
    // P commits alone, then moves under R: its queue holds a sync update, then a desync one.
    h.commit(2, &[], None);
    h.parent(2, 4);
    assert!(h.batches().is_empty());
    // Q's update is dropped: no parent's commit can take P's sync update, which is not P's last,
    // and nothing desync reaches it. It becomes desync and applies, with C's and P's desync one.
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert_eq!(h.batches(), vec![(None, vec![(2, 2), (3, 1)])]);
    // R moves under C, P's former child: each surface commits, deepest first, and all apply.
    h.parent(4, 3);
    h.commit(2, &[], None);
    h.commit(4, &[], None);
    assert!(h.batches().is_empty());
    h.commit(3, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(3, 2), (4, 1), (2, 3)])]);
}

#[test]
fn sync_updates_kept_by_desync_ones_waiting_behind_each_other_apply_after_a_drop() {
    // Q (1) holds P (2), which holds C (3).
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.parent(3, 2);
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    // C leaves; P commits alone and leaves: Q's held update keeps C's first update and P's first
    // sync, and P's second turns desync, behind P's first.
    h.detach(3);
    h.commit(2, &[], None);
    h.detach(2);
    // P moves under C, its former child; C's desync update takes P's next sync one. Each sync
    // update is now reached by a desync update of the other surface, waiting behind the other's.
    h.parent(2, 3);
    h.commit(2, &[], None);
    h.commit(3, &[], None);
    assert!(h.batches().is_empty());
    // Q's update is dropped. P's second update reaches C's first only through P's first, and
    // C's second reaches P's first only from behind C's first: neither can ever apply first, so
    // they keep nothing. C's first update turns desync; C's second then applies, P's three with it.
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert_eq!(h.batches(), vec![(None, vec![(3, 2), (2, 3)])]);
    // P commits under C, then C: they apply together.
    h.commit(2, &[], None);
    h.commit(3, &[], None);
    assert_eq!(h.batches(), vec![(None, vec![(3, 3), (2, 4)])]);
}

#[test]
fn a_sync_update_kept_through_a_surface_the_drop_never_reached_applies_after_it() {
    // Q (1) holds A (2); B (3) apart.
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    h.parent(2, 1);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    h.detach(2);
    // B under A: A's desync update, waiting behind A's sync one that Q's update keeps, takes B's
    // sync one.
    h.parent(3, 2);
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    h.detach(3);
    // A under B: B's desync update takes A's next sync one.
    h.parent(2, 3);
    h.commit(2, &[], None);
    h.commit(3, &[], None);
    assert!(h.batches().is_empty());
    // Q's update is dropped; the drop reached A's first update alone. B's desync update reaches
    // it, but waits behind B's sync update, which only A's desync update reaches, behind A's
    // first: A's first update turns desync, A's desync one applies with B's first, and then B's
    // applies with A's last.
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert_eq!(
        h.batches(),
        vec![(None, vec![(2, 2), (3, 1)]), (None, vec![(3, 2), (2, 3)])]
    );
}

#[test]
fn a_sync_update_a_held_desync_one_can_still_reach_stays_sync_after_a_drop() {
    // W (1) holds Y (2); Z (4) holds X (3).
    let mut h = Harness::new();
    h.create(&[1, 2, 3, 4]);
    h.parent(2, 1);
    h.commit(2, &[], None);
    h.commit(1, &[content(7)], None);
    h.detach(2);
    h.parent(3, 4);
    h.commit(3, &[], None);
    h.commit(4, &[content(8)], None);
    h.detach(3);
    // X under Y: Y's desync update takes X's next sync one, behind Y's sync update, which W's
    // held update keeps; X leaves again.
    h.parent(3, 2);
    h.commit(3, &[], None);
    h.commit(2, &[], None);
    h.detach(3);
    assert!(h.batches().is_empty());
    // Z's update is dropped: Y's desync update still reaches X's updates, and can apply once W's
    // fence clears. They stay sync, and apply with it.
    assert!(h.surfaces.destroy(SurfaceId(4), &mut h.effects));
    assert_eq!(h.dropped_tokens(), vec![8]);
    assert!(h.batches().is_empty());
    assert!(h.clear(7));
    assert_eq!(
        h.batches(),
        vec![(None, vec![(1, 1), (2, 1)]), (None, vec![(2, 2), (3, 2)])]
    );
}

#[test]
fn a_cycle_or_a_second_parent_is_refused_changing_nothing() {
    let mut h = Harness::new();
    h.create(&[1, 2, 3]);
    let refused = |h: &mut Harness, child: u64, parent: u64| {
        h.surfaces
            .set_parent(SurfaceId(child), Some(SurfaceId(parent)), &mut h.effects)
    };
    assert_eq!(refused(&mut h, 1, 1), Err(ParentError::Cycle));
    h.parent(2, 1);
    h.parent(3, 2);
    assert_eq!(refused(&mut h, 1, 3), Err(ParentError::Cycle));
    assert_eq!(refused(&mut h, 3, 1), Err(ParentError::AlreadyHasParent));
    assert_eq!(refused(&mut h, 9, 1), Err(ParentError::UnknownSurface));
    h.create(&[4]);
    assert_eq!(refused(&mut h, 4, 9), Err(ParentError::UnknownParent));
    assert!(h.surfaces.is_effectively_sync(SurfaceId(3)));
    assert!(!h.surfaces.is_effectively_sync(SurfaceId(1)));
    // Detaching a root changes nothing.
    h.detach(1);
    assert!(h.effects.is_empty());
}

#[test]
fn a_subsurface_past_the_depth_is_inert_and_removed() {
    let mut h = Harness::new();
    let depth = SUBSURFACE_DEPTH as u64;
    h.create(&(0..=depth + 1).collect::<Vec<_>>());
    for level in 1..=depth {
        h.parent(level, level - 1);
    }
    h.commit(depth + 1, &[content(7)], None);
    h.parent(depth + 1, depth);
    assert_eq!(
        h.effects.refusals(),
        &[Refusal {
            surface: SurfaceId(depth + 1),
            bound: Bound::SubsurfaceDepth,
        }]
    );
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert!(h.surfaces.current(SurfaceId(depth + 1)).is_none());
    assert!(!h.clear(7));
}

#[test]
fn a_subsurface_past_the_windows_count_is_inert_and_its_own_children_become_roots() {
    let mut h = Harness::new();
    let count = SUBSURFACES_PER_WINDOW as u64;
    h.create(&(0..=count + 2).collect::<Vec<_>>());
    for child in 1..count {
        h.parent(child, 0);
    }
    // A child with a child of its own would bring two: one too many.
    h.parent(count + 2, count + 1);
    h.parent(count + 1, 0);
    assert_eq!(
        h.effects.refusals(),
        &[Refusal {
            surface: SurfaceId(count + 1),
            bound: Bound::SubsurfacesPerWindow,
        }]
    );
    assert!(h.surfaces.current(SurfaceId(count + 1)).is_none());
    assert!(!h.surfaces.is_effectively_sync(SurfaceId(count + 2)));
    // The last place is still free, and the next one is past it.
    h.parent(count + 2, 0);
    assert!(h.effects.refusals().is_empty());
    h.create(&[count + 3]);
    h.parent(count + 3, 1);
    assert_eq!(
        h.effects.refusals(),
        &[Refusal {
            surface: SurfaceId(count + 3),
            bound: Bound::SubsurfacesPerWindow,
        }]
    );
}

// ----- The bound (ADR-0164, ADR-0166) -----

/// A surface whose first update holds a fence, and then enough updates to fill its queue.
fn full_queue(last: &[Constraint]) -> Harness {
    let mut h = Harness::new();
    h.create(&[1]);
    h.commit(1, &[content(1)], None);
    for _ in 2..QUEUE_PER_SURFACE {
        h.commit(1, &[], None);
    }
    h.commit(1, last, None);
    assert!(h.effects.is_empty());
    h
}

#[test]
fn forty_commits_under_a_held_fence_keep_thirty_two_waiting() {
    let mut h = Harness::new();
    h.create(&[1]);
    h.commit(1, &[content(1)], None);
    let newest = QUEUE_PER_SURFACE as u64;
    for commit in 2..=40 {
        let number = h.commit(1, &[], None);
        // Past the bound, each commit joins the newest update waiting and takes its number.
        assert_eq!(number, commit.min(newest));
        let merges = usize::from(commit > newest);
        assert_eq!(h.effects.displaced().len(), merges);
    }
    assert!(h.clear(1));
    assert_eq!(h.batches(), vec![(None, vec![(1, newest)])]);
    assert_eq!(h.effects.displaced().len(), QUEUE_PER_SURFACE);
    assert_eq!(
        h.surfaces.current(SurfaceId(1)).map(|r| r.commits),
        Some(40)
    );
}

#[test]
fn a_merge_returns_what_the_newer_displaced() {
    let mut h = full_queue(&[]);
    let older = h.shown(1);
    assert_eq!(older, None);
    h.commit(1, &[], None);
    // The older's buffer, 132, never shown, is released.
    assert_eq!(h.effects.displaced(), &[Released::Displaced(Some(132))]);
    // A merge with no new buffer keeps the older's and displaces nothing.
    h.commit_bare(1, &[], None);
    assert_eq!(h.effects.displaced(), &[Released::Displaced(None)]);
}

/// The number of the newest update of a full queue, which every commit past the bound joins.
const NEWEST: u64 = QUEUE_PER_SURFACE as u64;

#[test]
fn a_merge_with_new_content_replaces_the_olders_content_tokens() {
    let mut h = full_queue(&[content(2)]);
    assert_eq!(h.commit(1, &[content(3)], None), NEWEST);
    assert_eq!(h.dropped_tokens(), vec![2]);
    assert!(!h.clear(2), "dropped");
    assert!(h.clear(1));
    assert_eq!(
        h.batches(),
        vec![(None, vec![(1, NEWEST - 1)])],
        "all but the merged one"
    );
    assert!(h.clear(3));
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST)])]);
}

#[test]
fn a_merge_without_new_content_keeps_the_olders_content_tokens_and_drops_the_newers() {
    let mut h = full_queue(&[content(2)]);
    h.commit_bare(1, &[content(3)], None);
    assert_eq!(h.dropped_tokens(), vec![3]);
    assert!(!h.clear(3), "dropped");
    assert!(h.clear(1));
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST - 1)])]);
    // The older's buffer stays, and its fence with it.
    assert!(h.clear(2));
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST)])]);
    assert_eq!(h.shown(1), Some(100 + NEWEST));
}

#[test]
fn a_flood_of_content_tokens_without_new_content_keeps_one_token_on_the_merged_update() {
    let mut h = Harness::new();
    h.create(&[1]);
    let commits = 100_000;
    for token in 0..commits {
        h.commit_bare(1, &[content(token)], None);
        let merged = token >= NEWEST;
        assert_eq!(
            h.dropped_tokens(),
            if merged { vec![token] } else { vec![] }
        );
    }
    // The 31 updates in front each hold their own token; the merged one holds the older's alone.
    for token in 0..NEWEST - 1 {
        assert!(h.clear(token));
    }
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST - 1)])]);
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert_eq!(h.dropped_tokens(), vec![NEWEST - 1]);
}

#[test]
fn a_merge_keeps_the_olders_order_tokens_and_drops_the_newers() {
    let mut h = full_queue(&[Constraint::Order(Token(2))]);
    h.commit(1, &[Constraint::Order(Token(3))], None);
    assert_eq!(h.dropped_tokens(), vec![3]);
    assert!(h.clear(1));
    assert!(h.clear(2));
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST)])]);
}

#[test]
fn a_merge_replaces_the_olders_own_tokens_with_the_newers() {
    let mut h = full_queue(&[Constraint::Own(Token(2))]);
    h.commit(1, &[Constraint::Own(Token(3))], None);
    assert_eq!(h.dropped_tokens(), vec![2]);
    assert!(h.clear(1));
    assert!(h.clear(3));
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST)])]);
}

#[test]
fn a_merge_that_drops_the_only_held_fence_frees_the_parents_graph() {
    // C, a sync child, fills its queue; W's update took its last one, which holds a fence.
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    for _ in 1..QUEUE_PER_SURFACE {
        h.commit(2, &[], None);
    }
    h.commit(2, &[content(7)], None);
    h.commit(1, &[], None);
    assert!(h.effects.is_empty(), "W's graph waits on C's fence");
    // C's next buffer replaces the fenced one, whose fence goes with it: W's graph is free.
    assert_eq!(h.commit(2, &[], None), NEWEST);
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert_eq!(h.batches(), vec![(None, vec![(1, 1), (2, NEWEST)])]);
    assert_eq!(
        h.surfaces.current(SurfaceId(2)).map(|r| r.commits),
        Some(NEWEST + 1)
    );
}

#[test]
fn a_merge_keeps_the_older_updates_kind_so_that_re_parenting_never_holds_a_queue() {
    // C (1) a sync child of P (3); P's first update takes C's fenced one and its last takes C's
    // second, which leaves the queue full.
    let mut h = Harness::new();
    h.create(&[1, 3]);
    h.parent(1, 3);
    h.commit(1, &[content(7)], None);
    for _ in 1..QUEUE_PER_SURFACE {
        h.commit(3, &[], None);
    }
    h.commit(1, &[], None);
    h.commit(3, &[], None);
    // P moves under its former child, and its next update, sync now, merges into its last one,
    // desync, the only update that reaches C's second.
    h.detach(1);
    h.parent(3, 1);
    h.commit(3, &[], None);
    assert!(h.batches().is_empty());
    // The merged update stays desync: when the fence clears, P's whole queue applies with C's.
    assert!(h.clear(7));
    assert_eq!(h.batches(), vec![(None, vec![(3, NEWEST), (1, 2)])]);
}

#[test]
fn a_flood_of_100000_commits_stays_at_32_waiting() {
    let mut h = Harness::new();
    h.create(&[1]);
    h.commit(1, &[content(1)], None);
    let mut released = 0;
    for _ in 1..100_000 {
        h.commit(1, &[], None);
        released += h.effects.displaced().len();
    }
    assert_eq!(released, 100_000 - QUEUE_PER_SURFACE);
    assert!(h.clear(1));
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST)])]);
    assert_eq!(h.effects.displaced().len(), QUEUE_PER_SURFACE);
    assert_eq!(
        h.surfaces.current(SurfaceId(1)).map(|r| r.commits),
        Some(100_000)
    );
}

#[test]
fn a_tagged_update_merged_into_an_untagged_one_leaves_the_transaction() {
    let mut h = column_of_three();
    let t = h.open(&[1, 2]);
    h.commit(1, &[content(1)], None);
    for _ in 2..QUEUE_PER_SURFACE {
        h.commit(1, &[], None);
    }
    h.commit(1, &[], Some(t));
    h.commit(2, &[], Some(t));
    assert!(h.effects.is_empty(), "A's tagged update waits on its fence");
    // A floods past the bound: its tagged update merges into an untagged one.
    h.commit(1, &[], None);
    assert_eq!(h.batches(), vec![(Some(t), vec![(2, 2)])]);
    assert_eq!(h.done(), vec![(t, vec![2], vec![])]);
}

// ----- A surface destroyed, a client gone -----

#[test]
fn a_destroyed_surface_returns_its_tokens_and_records_and_applies_nothing() {
    let mut h = Harness::new();
    h.create(&[1]);
    h.commit(1, &[], None);
    h.commit(1, &[content(7)], None);
    h.commit(1, &[Constraint::Own(Token(8))], None);
    h.attach(1);
    assert!(h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert!(h.batches().is_empty());
    assert_eq!(h.dropped_tokens(), vec![7, 8]);
    assert_eq!(
        h.effects.displaced(),
        &[
            Released::Dropped {
                buffer: Some(102),
                commits: 1
            },
            Released::Dropped {
                buffer: Some(103),
                commits: 1
            },
            Released::Dropped {
                buffer: Some(104),
                commits: 0
            },
            Released::Dropped {
                buffer: Some(101),
                commits: 1
            },
        ]
    );
    // Every later call on it does nothing and says so.
    assert!(!h.surfaces.destroy(SurfaceId(1), &mut h.effects));
    assert!(!h.clear(7));
    assert!(h.surfaces.pending_mut(SurfaceId(1)).is_none());
    assert_eq!(
        h.surfaces
            .commit(SurfaceId(1), Commit::default(), h.now, &mut h.effects),
        None
    );
    assert!(!h.surfaces.set_sync(SurfaceId(1), false, &mut h.effects));
}

#[test]
fn a_client_gone_drops_its_surfaces_without_applying_and_leaves_its_transaction() {
    let mut h = Harness::new();
    h.create(&[1, 2]);
    h.parent(2, 1);
    assert_eq!(
        h.surfaces.create(SurfaceId(3), ClientId(2), &mut h.effects),
        Creation::Stored
    );
    let t = h.open(&[1, 3]);
    h.commit(2, &[content(7)], None);
    h.commit(1, &[], Some(t));
    h.at(20);
    h.surfaces.client_gone(ClientId(1), &mut h.effects);
    assert!(h.batches().is_empty());
    assert_eq!(h.dropped_tokens(), vec![7]);
    assert!(h.surfaces.current(SurfaceId(1)).is_none());
    assert!(h.surfaces.current(SurfaceId(2)).is_none());
    // The other client's member completes the transaction alone.
    h.commit(3, &[], Some(t));
    assert_eq!(h.batches(), vec![(Some(t), vec![(3, 1)])]);
    assert_eq!(h.done(), vec![(t, vec![3], vec![])]);
}

// ----- The counters (ADR-0164) -----

#[test]
fn a_client_past_its_surfaces_gets_an_inert_one_and_another_client_does_not() {
    let mut surfaces: Surfaces<Record> = Surfaces::new();
    let mut effects = Effects::new();
    for id in 0..SURFACES_PER_CLIENT as u64 {
        assert_eq!(
            surfaces.create(SurfaceId(id), ClientId(1), &mut effects),
            Creation::Stored
        );
    }
    let past = SurfaceId(SURFACES_PER_CLIENT as u64);
    assert_eq!(
        surfaces.create(past, ClientId(1), &mut effects),
        Creation::Inert
    );
    assert_eq!(
        effects.refusals(),
        &[Refusal {
            surface: past,
            bound: Bound::SurfacesPerClient,
        }]
    );
    assert!(surfaces.current(past).is_none());
    assert_eq!(
        surfaces.create(SurfaceId(1_000_000), ClientId(2), &mut effects),
        Creation::Stored
    );
    assert_eq!(
        surfaces.create(SurfaceId(1_000_000), ClientId(2), &mut effects),
        Creation::Duplicate
    );
    assert!(surfaces.destroy(SurfaceId(0), &mut effects));
    assert_eq!(
        surfaces.create(SurfaceId(1_000_001), ClientId(1), &mut effects),
        Creation::Stored
    );
    // A client gone leaves the store with all its surfaces, and only them.
    surfaces.client_gone(ClientId(1), &mut effects);
    assert_eq!(effects.displaced().len(), 2 * SURFACES_PER_CLIENT);
    assert!(surfaces.current(SurfaceId(1)).is_none());
    assert!(surfaces.current(SurfaceId(1_000_001)).is_none());
    assert!(surfaces.current(SurfaceId(1_000_000)).is_some());
    assert_eq!(
        surfaces.create(SurfaceId(1), ClientId(1), &mut effects),
        Creation::Stored
    );
}

#[test]
fn client_quotas_bound_pools_and_windows_not_yet_mapped() {
    let mut quotas = ClientQuotas::new();
    let (one, two) = (ClientId(1), ClientId(2));
    for _ in 0..POOLS_PER_CLIENT {
        assert_eq!(quotas.admit(one, Quota::Pools), Admission::Admitted);
    }
    assert_eq!(quotas.admit(one, Quota::Pools), Admission::Inert);
    assert_eq!(quotas.admit(two, Quota::Pools), Admission::Admitted);
    quotas.gone(one, Quota::Pools);
    assert_eq!(quotas.admit(one, Quota::Pools), Admission::Admitted);

    for _ in 0..UNMAPPED_WINDOWS_PER_CLIENT {
        assert_eq!(
            quotas.admit(one, Quota::UnmappedWindows),
            Admission::Admitted
        );
    }
    assert_eq!(quotas.admit(one, Quota::UnmappedWindows), Admission::Inert);
    quotas.mapped(one);
    assert_eq!(
        quotas.admit(one, Quota::UnmappedWindows),
        Admission::Admitted
    );
    assert_eq!(quotas.admit(one, Quota::UnmappedWindows), Admission::Inert);
    quotas.gone(one, Quota::UnmappedWindows);
    assert_eq!(
        quotas.admit(one, Quota::UnmappedWindows),
        Admission::Admitted
    );

    quotas.client_gone(one);
    assert_eq!(quotas.admit(one, Quota::Pools), Admission::Admitted);
    // A gone with nothing counted does nothing.
    quotas.gone(ClientId(3), Quota::Pools);
    quotas.mapped(ClientId(3));
    assert_eq!(quotas.admit(ClientId(3), Quota::Pools), Admission::Admitted);
}

#[test]
fn client_quotas_keep_no_ids_so_a_second_call_for_one_object_frees_another_slot() {
    let mut quotas = ClientQuotas::new();
    let client = ClientId(1);
    for _ in 0..UNMAPPED_WINDOWS_PER_CLIENT {
        quotas.admit(client, Quota::UnmappedWindows);
    }
    for _ in 0..POOLS_PER_CLIENT {
        quotas.admit(client, Quota::Pools);
    }
    // One window maps, then maps again after an unmap; one pool is gone, and told twice. The core
    // calls each once; a second call frees another object's slot.
    quotas.mapped(client);
    quotas.mapped(client);
    quotas.gone(client, Quota::Pools);
    quotas.gone(client, Quota::Pools);
    for quota in [Quota::UnmappedWindows, Quota::Pools] {
        assert_eq!(quotas.admit(client, quota), Admission::Admitted);
        assert_eq!(quotas.admit(client, quota), Admission::Admitted);
        assert_eq!(quotas.admit(client, quota), Admission::Inert);
    }
}

// ----- A module's copies (ADR-0162) -----

/// Tells the module of surface 1's applies in the last input, as the core does.
fn tell_applies(h: &Harness, module: &mut Buffered<u64>) {
    for batch in h.effects.batches() {
        for apply in batch.applies {
            if apply.surface == SurfaceId(1) {
                module.apply_through(apply.through);
            }
        }
    }
}

/// Commits surface 1 without a buffer, then tells the module of the commit, with the number the
/// store gave, and of the applies, as the core does.
fn commit_with_module(h: &mut Harness, module: &mut Buffered<u64>, constraints: &[Constraint]) {
    let number = h.commit_bare(1, constraints, None);
    module.commit(UpdateNumber(number));
    tell_applies(h, module);
}

#[test]
fn a_modules_copy_follows_the_update_its_commit_merged_into() {
    let mut h = Harness::new();
    h.create(&[1]);
    let mut module: Buffered<u64> = Buffered::default();
    // Updates 1 to 32 leave the module's state as it was; 1 and 31 hold fences.
    for number in 1..=NEWEST {
        let constraints = match number {
            1 => vec![content(1)],
            31 => vec![content(2)],
            _ => vec![],
        };
        commit_with_module(&mut h, &mut module, &constraints);
    }
    // 32 more commits each change it, and each merges into update 32.
    for value in 1..=32 {
        *module.pending_mut() = value;
        commit_with_module(&mut h, &mut module, &[]);
    }
    assert!(h.clear(1));
    tell_applies(&h, &mut module);
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST - 2)])]);
    assert_eq!(*module.current(), 0);
    // A new update, held: the queue holds 31, 32 and 33.
    *module.pending_mut() = 100;
    commit_with_module(&mut h, &mut module, &[content(3)]);
    // Update 32 applies with the last state merged into it.
    assert!(h.clear(2));
    tell_applies(&h, &mut module);
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST)])]);
    assert_eq!(*module.current(), 32);
    assert!(h.clear(3));
    tell_applies(&h, &mut module);
    assert_eq!(h.batches(), vec![(None, vec![(1, NEWEST + 1)])]);
    assert_eq!(*module.current(), 100);
}

#[test]
fn buffered_copies_only_what_changed_and_applies_the_newest_copy_through_a_number() {
    let mut state: Buffered<u32> = Buffered::default();
    *state.pending_mut() = 3;
    state.commit(UpdateNumber(1));
    state.commit(UpdateNumber(2));
    assert_eq!(*state.current(), 0);
    *state.pending_mut() = 4;
    state.commit(UpdateNumber(3));
    state.apply_through(UpdateNumber(2));
    assert_eq!(*state.current(), 3);
    state.apply_through(UpdateNumber(3));
    assert_eq!(*state.current(), 4);
    // Nothing changed up to 5: current stays.
    state.commit(UpdateNumber(4));
    state.apply_through(UpdateNumber(5));
    assert_eq!(*state.current(), 4);
}

#[test]
fn buffered_replaces_the_copy_of_the_update_a_merged_commit_joined() {
    let mut state: Buffered<u64> = Buffered::default();
    *state.pending_mut() = 1;
    state.commit(UpdateNumber(1));
    // Three commits joined update 2: the last one that changed the state sets its copy.
    *state.pending_mut() = 2;
    state.commit(UpdateNumber(2));
    *state.pending_mut() = 3;
    state.commit(UpdateNumber(2));
    state.commit(UpdateNumber(2));
    state.apply_through(UpdateNumber(1));
    assert_eq!(*state.current(), 1);
    state.apply_through(UpdateNumber(2));
    assert_eq!(*state.current(), 3);
}
